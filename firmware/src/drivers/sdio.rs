// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Portions (the PIO programs) are ported from SDIO_RP2350, Copyright (c) 2022-2025 Rabbit Hole Computing,
// MIT licence; its notice is kept below. See THIRD_PARTY.md.
//! The microSD card over the native 4-bit SD bus (PLAN M8.21, D-22, SPEC §14.11): [`PioSdBus`] implements
//! synth-core's [`SdBus`] with PIO2 and DMA; `synth_core::fs::sdio` does everything else (commands, CRCs,
//! start-up, retries). Core 0 only.
//!
//! The PIO programs are ported from Rabbit Hole Computing's SDIO_RP2350
//! (<https://github.com/rabbitholecomputing/SDIO_RP2350>, `src/sdio_rp2350.pio`, commit 7946074),
//! reworked for 4 PIO cycles per SD clock, two state machines and sampling one PIO cycle after the rising edge
//! (see "Timing" below). Its notice:
//!
//! > SDIO_RP2350 - Copyright (c) 2022-2025 Rabbit Hole Computing™
//! >
//! > MIT License
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
//! > documentation files (the "Software"), to deal in the Software without restriction, including without
//! > limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the
//! > Software, and to permit persons to whom the Software is furnished to do so, subject to the following
//! > conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all copies or substantial
//! > portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
//! > TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
//! > THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
//! > CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! > DEALINGS IN THE SOFTWARE.
//!
//! # Resources (SPEC §14.11.1)
//!
//! - Pins: CLK 34, CMD 35, DAT0–3 36–39 (FUNCSEL PIO2, pull-ups on CMD and DAT, input synchronisers bypassed on
//!   35–39), card detect 33 ([`CardDetect`], pull-up). PIO2's GPIOBASE is 16 (the NeoPixels already need it), so
//!   every pin index the state machines see is GPIO − 16 (CLK 18, CMD 19, DAT0 20).
//! - PIO2 **SM1** runs the command program and makes the clock while it waits for a command; **SM2** runs the
//!   data programs (receive, or transmit swapped in for a write). Both side-set CLK, so they take turns: one is
//!   always stopped, and the hand-over happens with the clock stopped (SD spec §4.4 allows stopping it).
//! - Instruction memory: NeoPixels 5, command 15, receive 10 (30 of 32); for a write, transmit (11) replaces
//!   receive (31 of 32), and receive comes back at the next read.
//! - DMA **channel 4** moves data between SM2's FIFOs and the SRAM ring ([`RING`], 4 × 528 bytes). **Channel 5**
//!   is taken (D-22) but not used yet: the next block is armed by the **DMA_IRQ_2** handler (see below), which
//!   is simpler to get right first. If the measured gap between blocks matters, channel 5 can re-arm channel 4
//!   from a descriptor list instead.
//! - **DMA_IRQ_2** (not DMA_IRQ_1, the display's at P0, nor DMA_IRQ_0, embassy's for channels 0/1): embassy-rp
//!   has no type-level binding for it, so the handler is the `DMA_IRQ_2` symbol defined below (it overrides the
//!   vector table's default); [`PioSdBus::new`] sets its priority (P1) and unmasks it, `Drop` masks it.
//!
//! # Timing
//!
//! Every SD clock is 4 PIO cycles (2 low, 2 high); dividers 120 (400 kHz), 2 (24 MHz) and 1 (48 MHz) at
//! 192 MHz. The host drives CMD and DAT with the falling edge (2 cycles before the card samples at the rising
//! edge). It samples the card's CMD and DAT **one PIO cycle after it raises CLK**: at 48 MHz in high-speed mode
//! the card changes its outputs ≤ 14 ns after a rising edge and holds them ≥ 2.5 ns after the next, so the bit
//! from edge k is read just after edge k + 1 goes out (5.2 ns at divider 1, plus the pad delays); at 24 MHz and
//! 400 kHz (card output after the falling edge) the same point is mid-way through the high half. **This is the
//! first thing to check on the board at 48 MHz**; if it fails there, run at 24 MHz (`InitConfig::max_hz`).
//!
//! # Wiring (as built)
//!
//! `main.rs` hands PIO2's `common`, SM1, SM2 and DMA channels 4 and 5 to [`PioSdBus::new`]; SPI0 keeps pins 34–39
//! (SCK, MOSI, MISO; CS on 39 as an `Output`) and [`PioSdBus::open`]/[`PioSdBus::close`] switch their FUNCSEL
//! between PIO2 and SPI0/SIO, so the fallback to SPI needs no re-made peripherals. `sd.rs` owns an [`SdioCard`]
//! inside its block device and tries the SD bus first at every start (a card answers on it only if it has not been
//! put into SPI mode since it was powered: SPI mode is left only by a power cycle, i.e. pulling the card).
//! No `bind_interrupts!` line: DMA_IRQ_2 is bound by its symbol here.

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering, compiler_fence};

use embassy_futures::{block_on, yield_now};
use embassy_rp::Peri;
use embassy_rp::gpio::{Input, Level, Pull};
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::pac;
use embassy_rp::peripherals::{DMA_CH4, DMA_CH5, PIN_33, PIO2};
use embassy_rp::pio::program::{
    Instruction, InstructionOperands, JmpCondition, OutDestination, SetDestination, SideSet, pio_asm,
};
use embassy_rp::pio::{Common, LoadedProgram, StateMachine};
use embassy_time::{Duration, Instant};
use synth_core::fs::sdio::{
    BLOCK_LEN, BusError, BusWidth, Card, CardInfo, DEFAULT_SPEED_HZ, DataPhase, InitConfig, ReadStream, ResponseKind,
    SdBus, SdioError, WriteStream, init,
};

/// Card detect (GPIO 33, pull-up): the level that means "a card is in the slot". Measured: **high**
/// with a card in (HARDWARE.md); low without one is assumed (the owner to confirm).
pub const CARD_PRESENT_LEVEL: Level = Level::High;

/// GPIO numbers (HARDWARE.md) and PIO2's GPIO window.
const GPIO_CLK: u8 = 34;
const GPIO_CMD: u8 = 35;
const GPIO_D0: u8 = 36;
const GPIO_DETECT: u8 = 33;
const GPIOBASE: u8 = 16;
/// The same pins as PIO2 sees them.
const PIO_CLK: u8 = GPIO_CLK - GPIOBASE;
const PIO_CMD: u8 = GPIO_CMD - GPIOBASE;
const PIO_D0: u8 = GPIO_D0 - GPIOBASE;

const SM_CMD: usize = 1;
const SM_DAT: usize = 2;
const DMA_DATA: usize = 4;
/// DMA_IRQ_2's enable and status registers (INTE2/INTS2).
const DMA_IRQ_INDEX: usize = 2;

/// PIO cycles per SD clock (both programs).
const CYCLES_PER_CLOCK: u32 = 4;

/// The receive ring: blocks in flight (SPEC §14.11.6), and words per slot: the largest is a 4-bit block, 128 data
/// words + 2 CRC words + the end marker (131), or for a write the start token + 128 + 2 + end token (132).
const SLOTS: usize = 4;
const SLOT_WORDS: usize = BLOCK_LEN / 4 + 4;

/// Gap allowed between a command and its response, and the margin added to every computed transfer time.
const RESPONSE_CLOCKS: u32 = 64;
const MARGIN_US: u64 = 1_000;

// ---------------------------------------------------------------------------------------------------------------
// Shared with the interrupt

/// A static the DMA and the interrupt write: accessed through raw pointers only.
struct Shared<T>(UnsafeCell<T>);

// SAFETY: core 0 only. The task touches the ring only in slots the DMA is not writing (below `RX_DONE`, or all of
// them once channel 4 is stopped); the counters are atomics.
unsafe impl<T> Sync for Shared<T> {}

/// The DMA ring in SRAM (never `.psram_bss`: the DMA writes it and the CPU checks it): 4 × 132 words = 2,112 bytes.
/// Slot 0 doubles as the transmit buffer (reads and writes never overlap). In the Fruit Jam's board-only SRAM
/// (`board_ram`, memory.x `.board_fj`): only a [`PioSdBus`] uses it (DMA_IRQ_2 arms it only during the bus's
/// reads), and one is built only with a `FruitJamRam`.
static RING: Shared<[[u32; SLOT_WORDS]; SLOTS]> = Shared(UnsafeCell::new([[0; SLOT_WORDS]; SLOTS]));

/// The running read: blocks in the command, blocks armed (given to channel 4), blocks complete, blocks taken by
/// `read_data`, and words per block. Written by the task with the interrupt masked, and by the interrupt.
static RX_TOTAL: AtomicU32 = AtomicU32::new(0);
static RX_ARMED: AtomicU32 = AtomicU32::new(0);
static RX_DONE: AtomicU32 = AtomicU32::new(0);
static RX_TAKEN: AtomicU32 = AtomicU32::new(0);
static RX_WORDS: AtomicU32 = AtomicU32::new(0);
/// Samples per block (data and CRC nibbles or bits): the "go" word [`arm_block`] gives SM2 for each block.
static RX_SAMPLES: AtomicU32 = AtomicU32::new(0);

/// The last bus events, for `sd trace` (bring-up and card trouble): each word is the command index (bit 7: a read
/// follows; 127: a data block) in bits 31–24, what happened in 23–16 (0 answered, 1 no answer, 2 the first data
/// block of a command, 3 no data), and the first two bytes of the response or block in 15–0.
static TRACE: [AtomicU32; 16] = [const { AtomicU32::new(0) }; 16];
static TRACE_N: AtomicU32 = AtomicU32::new(0);

fn trace(cmd: u8, what: u8, b0: u8, b1: u8) {
    let n = TRACE_N.fetch_add(1, Ordering::Relaxed);
    let v = (u32::from(cmd) << 24) | (u32::from(what) << 16) | (u32::from(b0) << 8) | u32::from(b1);
    if let Some(t) = TRACE.get(n as usize % TRACE.len()) {
        t.store(v, Ordering::Relaxed);
    }
}

/// The trace, oldest first, as `cmd:what:bytes` words (see [`TRACE`]).
pub fn write_trace(w: &mut impl Write) -> core::fmt::Result {
    let n = TRACE_N.load(Ordering::Relaxed);
    let len = TRACE.len() as u32;
    for i in n.saturating_sub(len)..n {
        let v = TRACE.get((i % len) as usize).map_or(0, |t| t.load(Ordering::Relaxed));
        let cmd = v >> 24;
        write!(
            w,
            " {}{}:{}:{:04x}",
            if cmd & 0x80 != 0 { "r" } else { "" },
            cmd & 0x7F,
            (v >> 16) & 0xFF,
            v & 0xFFFF
        )?;
    }
    write!(w, " ({n} events)")
}

/// The USB keyboard's keep-alive (D-19: card work blocks the executor, and without SOFs for 3 ms the hub suspends
/// the keyboard), at most once a millisecond: called per command and per block, and each call sends a frame.
pub fn keep_alive() {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let now = Instant::now().as_micros() as u32;
    if now.wrapping_sub(LAST.load(Ordering::Relaxed)) >= 1_000 {
        LAST.store(now, Ordering::Relaxed);
        #[cfg(feature = "usb-host")]
        crate::drivers::usb_keyboard::keep_alive();
    }
}

/// Waits `us` microseconds by polling the clock (yielding between looks). No `embassy_time::Timer` anywhere here:
/// the bus runs inside `embassy_futures::block_on` (`SdioCard`), and a Timer polled from a waker that isn't the
/// executor's panics (found on the board: a boot loop before USB came up).
async fn pause_us(us: u64) {
    let until = Instant::now() + Duration::from_micros(us);
    while Instant::now() < until {
        crate::crash::alive();
        yield_now().await;
    }
}

fn slot_ptr(k: u32) -> *mut u32 {
    let base = RING.0.get().cast::<[u32; SLOT_WORDS]>();
    // `k % SLOTS` is in range.
    base.wrapping_add(k as usize % SLOTS).cast::<u32>()
}

fn dma_busy() -> bool {
    pac::DMA.ch(DMA_DATA).ctrl_trig().read().busy()
}

/// Starts channel 4 on block `k` (SM2's RX FIFO → slot `k % 4`, bytes swapped so the slot holds the bus's bytes
/// in order).
fn arm_block(k: u32) {
    let ch = pac::DMA.ch(DMA_DATA);
    ch.read_addr().write_value(pac::PIO2.rxf(SM_DAT).as_ptr() as u32);
    ch.write_addr().write_value(slot_ptr(k) as u32);
    ch.trans_count()
        .write(|w| w.set_count(RX_WORDS.load(Ordering::Relaxed)));
    compiler_fence(Ordering::SeqCst);
    ch.ctrl_trig().write(|w| {
        w.set_en(true);
        w.set_data_size(pac::dma::vals::DataSize::SIZE_WORD);
        w.set_incr_read(false);
        w.set_incr_write(true);
        w.set_treq_sel(pac::dma::vals::TreqSel::PIO2_RX2);
        w.set_chain_to(DMA_DATA as u8);
        w.set_bswap(true);
        w.set_irq_quiet(false);
    });
    // The go for this block: SM2 waits for it (clock low) before looking for the block's start bit.
    pac::PIO2
        .txf(SM_DAT)
        .write_value(RX_SAMPLES.load(Ordering::Relaxed).saturating_sub(1));
    RX_ARMED.store(k + 1, Ordering::Release);
}

/// Arms the next block if channel 4 is idle and its slot has been taken. Call with DMA_IRQ_2 unable to run
/// (inside it, or in a critical section).
fn arm_next() {
    let armed = RX_ARMED.load(Ordering::Acquire);
    if dma_busy() || armed >= RX_TOTAL.load(Ordering::Acquire) {
        return;
    }
    if armed.wrapping_sub(RX_TAKEN.load(Ordering::Acquire)) < SLOTS as u32 {
        arm_block(armed);
    }
}

/// DMA_IRQ_2: channel 4 finished a block. Counts it, arms the next if its slot is free (else the PIO stops the
/// clock until `read_data` frees one), and wakes `read_data`. Raised only during SD transfers, which never overlap
/// a flash write (both on core 0).
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
#[unsafe(link_section = ".ram_text.sdio_irq")]
extern "C" fn DMA_IRQ_2() {
    let ints = pac::DMA.ints(DMA_IRQ_INDEX).read();
    pac::DMA.ints(DMA_IRQ_INDEX).write_value(ints & (1 << DMA_DATA));
    if !dma_busy() && RX_TOTAL.load(Ordering::Relaxed) > 0 {
        RX_DONE.store(RX_ARMED.load(Ordering::Acquire), Ordering::Release);
        arm_next();
    }
}

// ---------------------------------------------------------------------------------------------------------------
// PIO programs (ported from SDIO_RP2350, see the header)

/// Side-set: 1 bit (CLK), not optional; for instructions executed from the CPU.
const SIDE_SET: SideSet = SideSet::new(false, 1, false);

/// Command and clock (SM1). Pins: side-set CLK; OUT, SET, IN and JMP pin CMD. OUT shifts left, autopull at 32;
/// IN shifts left, autopush at 32; STATUS = TX FIFO empty. (Not "fewer than 2 words": autopull moves word 0 into the
/// OSR as soon as it arrives, so the FIFO never holds both and SM1 waited for ever; found on the board.
/// If word 1 comes late, the `out` that needs it stalls with the clock low, which the SD bus allows.)
///
/// TX FIFO, two words per command: word 0 = bits − 1 (47) in bits 31–24, then the token's first 24 bits; word 1 =
/// the token's last 24 bits, then response bits − 2 in bits 7–0 (0: no response). The response arrives without
/// its start bit, MSB first, autopushed in whole words, then one `push` with the rest in the low bits (an empty
/// word when there is no response). Between commands it makes the clock continuously (`wait_cmd`). For a read the
/// CPU narrows the wrap to `resp_done`, so the clock stops low after the response, before the card can send data.
fn cmd_program() -> (embassy_rp::pio::program::Program<32>, u8, u8) {
    let p = pio_asm!(
        ".side_set 1",
        ".wrap_target",
        "public wait_cmd:",
        "    mov y, !status      side 0 [1]", // idle clock while no command waits
        "    jmp !y wait_cmd     side 1 [1]",
        "    out x, 8            side 0 [1]", // bits to send − 1 (autopulls word 0)
        "    set pindirs, 1      side 1 [1]",
        "send_cmd:",
        "    out pins, 1         side 0 [1]", // change CMD with the falling edge
        "    jmp x-- send_cmd    side 1 [1]",
        "    set pindirs, 0      side 0 [0]",
        "    out x, 8            side 0 [0]", // response bits − 2
        "wait_resp:",
        "    jmp !x resp_done    side 1 [0]", // no response expected
        "    mov y, pins         side 1 [0]", // sample CMD one cycle after the rising edge
        "    jmp y-- wait_resp   side 0 [1]", // still high: no start bit yet
        "read_resp:",
        "    nop                 side 1 [0]",
        "    in pins, 1          side 1 [0]",
        "    jmp x-- read_resp   side 0 [1]",
        "public resp_done:",
        "    push                side 0 [1]",
        ".wrap",
    );
    (
        p.program,
        p.public_defines.wait_cmd as u8,
        p.public_defines.resp_done as u8,
    )
}

/// Data receive (SM2). Pins: side-set CLK; IN DAT0–3 (or DAT0), JMP pin DAT0. IN shifts left, autopush at 32;
/// RX FIFO not joined (the TX FIFO carries the go words).
///
/// For each block it waits (clock low) for a go word from the CPU, samples per block − 1, which [`arm_block`] writes
/// once channel 4 is armed for the block; then waits for the start bit on DAT0, samples data and CRC (not the end
/// bit) and pushes the rest (an empty end marker in 4-bit mode). So the clock only ever stops between blocks: a
/// stall inside a block (a full FIFO with no DMA behind it) left CLK high, and in high-speed mode the card has moved
/// on to the next bit by the time the stalled `in` samples (CRC errors at 48 MHz, found on the board).
fn rx_program() -> (embassy_rp::pio::program::Program<32>, u8) {
    let p = pio_asm!(
        ".side_set 1",
        ".wrap_target",
        "    pull                side 0 [0]", // the go word: samples − 1 (channel 4 is armed)
        "    out y, 32           side 0 [0]",
        "wait_start:",
        "    mov x, y            side 1 [0]",
        "    jmp pin ws_fall     side 1 [0]", // DAT0 high: no start bit yet
        "    nop                 side 0 [1]",
        "rx_data:",
        "    nop                 side 1 [0]",
        "public rx_in:",
        "    in pins, 4          side 1 [0]", // patched to `in pins, 1` for the 1-bit bus
        "    jmp x-- rx_data     side 0 [1]",
        "    push                side 0 [0]",
        ".wrap",
        "ws_fall:",
        "    jmp wait_start      side 0 [1]",
    );
    (p.program, p.public_defines.rx_in as u8)
}

/// Data transmit (SM2, loaded in place of [`rx_program`] for writes). Pins: side-set CLK; OUT and SET DAT0–3,
/// IN and JMP pin DAT0. OUT shifts left, autopull at 32; IN shifts left, no autopush. X = samples to send − 1,
/// Y = 31, data lines set high and to outputs by the CPU.
///
/// Sends the block (start token word, data, CRC, end bit), releases the lines, reads 32 bits of DAT0 (the CRC
/// status token and the start of busy) and pushes them, keeps clocking until the card releases busy, then stops
/// the clock (`pull` waits for nothing).
fn tx_program() -> (embassy_rp::pio::program::Program<32>, u8) {
    let p = pio_asm!(
        ".side_set 1",
        ".wrap_target",
        "public tx_out:",
        "    out pins, 4         side 0 [1]", // patched to `out pins, 1` for the 1-bit bus
        "    jmp x-- tx_out      side 1 [1]",
        "    set pindirs, 0      side 0 [1]",
        "rsp:",
        "    nop                 side 1 [0]",
        "    in pins, 1          side 1 [0]",
        "    jmp y-- rsp         side 0 [1]",
        "    push                side 0 [1]",
        "idle:",
        "    nop                 side 1 [0]",
        "    jmp pin done        side 1 [0]", // busy released
        "    jmp idle            side 0 [1]",
        "done:",
        "    pull                side 0 [0]",
        ".wrap",
    );
    (p.program, p.public_defines.tx_out as u8)
}

fn encode(operands: InstructionOperands, side: u8) -> u16 {
    Instruction {
        operands,
        delay: 0,
        side_set: Some(side),
    }
    .encode(SIDE_SET)
}

/// Replaces the bit count of the IN/OUT instruction at `addr` (4 data lines or 1).
fn patch_bit_count(addr: u8, original: u16, bits: u16) {
    pac::PIO2
        .instr_mem(addr as usize % 32)
        .write(|w| w.set_instr_mem((original & !0x1F) | (bits & 0x1F)));
}

// ---------------------------------------------------------------------------------------------------------------
// Pins and card detect

/// GPIO 33, the slot's card-detect switch, with the pull-up (RP2350 A2 erratum E9: no pull-downs).
pub struct CardDetect<'a>(Input<'a>);

impl<'a> CardDetect<'a> {
    pub fn new(pin: Peri<'a, PIN_33>) -> Self {
        CardDetect(Input::new(pin, Pull::Up))
    }

    /// True if a card is in the slot (see [`CARD_PRESENT_LEVEL`]).
    pub fn card_present(&self) -> bool {
        self.0.get_level() == CARD_PRESENT_LEVEL
    }
}

/// The card-detect level read straight from the SIO (cheap enough before every block); valid once a
/// [`CardDetect`] has set the pin up.
pub fn card_in_slot() -> bool {
    let high = pac::SIO.gpio_in(1).read() & (1 << (GPIO_DETECT - 32)) != 0;
    high == (CARD_PRESENT_LEVEL == Level::High)
}

/// FUNCSEL values (RP2350 datasheet, GPIO functions): SPI F1, SIO F5, PIO2 F8, "no function" 31.
const FUNCSEL_SPI: u8 = 1;
const FUNCSEL_SIO: u8 = 5;
const FUNCSEL_PIO2: u8 = 8;
const FUNCSEL_NULL: u8 = 31;

fn pins_to_pio() {
    for gpio in GPIO_CLK..GPIO_CLK + 6 {
        let pull = gpio != GPIO_CLK;
        pac::PADS_BANK0.gpio(gpio as usize).write(|w| {
            w.set_iso(false);
            w.set_ie(true);
            w.set_od(false);
            w.set_schmitt(true);
            w.set_slewfast(true);
            w.set_drive(pac::pads::vals::Drive::_8M_A);
            w.set_pue(pull);
            w.set_pde(false);
        });
        pac::IO_BANK0
            .gpio(gpio as usize)
            .ctrl()
            .write(|w| w.set_funcsel(FUNCSEL_PIO2));
    }
    // Bits of INPUT_SYNC_BYPASS count from GPIOBASE: CMD and DAT0–3 (GPIO 35–39).
    let mask = 0b1_1111 << PIO_CMD;
    pac::PIO2.input_sync_bypass().modify(|v| *v |= mask);
}

/// Gives the pins back to SPI mode: SCK, MOSI and MISO (34–36) to SPI0, CS (39) to the SIO (an `Output`, still
/// high), DAT1–2 to nothing. SPI0 and the CS output keep their settings while the SD bus has the pins.
fn pins_release() {
    let mask = 0b1_1111 << PIO_CMD;
    pac::PIO2.input_sync_bypass().modify(|v| *v &= !mask);
    for gpio in GPIO_CLK..GPIO_CLK + 6 {
        let f = match gpio {
            34..=36 => FUNCSEL_SPI,
            39 => FUNCSEL_SIO,
            _ => FUNCSEL_NULL,
        };
        pac::IO_BANK0.gpio(gpio as usize).ctrl().write(|w| w.set_funcsel(f));
    }
}

/// DAT0's level (high: the card is not busy).
fn dat0_high() -> bool {
    pac::SIO.gpio_in(1).read() & (1 << (GPIO_D0 - 32)) != 0
}

// ---------------------------------------------------------------------------------------------------------------
// State machine helpers (PIO2 registers; embassy's `Config` can't name pins above 31 without owning them)

fn sm_enable(sm: usize, on: bool) {
    let bit = 1u8 << sm;
    cortex_m::interrupt::free(|_| {
        pac::PIO2.ctrl().modify(|w| {
            let v = w.sm_enable();
            w.set_sm_enable(if on { v | bit } else { v & !bit });
        });
    });
}

fn sm_restart(sm: usize) {
    let bit = 1u8 << sm;
    cortex_m::interrupt::free(|_| {
        pac::PIO2.ctrl().modify(|w| {
            w.set_sm_restart(bit);
            w.set_clkdiv_restart(bit);
        });
    });
}

fn sm_exec(sm: usize, instr: u16) {
    pac::PIO2.sm(sm).instr().write(|w| w.set_instr(instr));
}

/// Empties both FIFOs (changing FJOIN clears them).
fn sm_clear_fifos(sm: usize) {
    let r = pac::PIO2.sm(sm).shiftctrl();
    let join = r.read().fjoin_rx();
    r.modify(|w| w.set_fjoin_rx(!join));
    r.modify(|w| w.set_fjoin_rx(join));
}

fn rx_empty(sm: usize) -> bool {
    pac::PIO2.fstat().read().rxempty() & (1 << sm) != 0
}

fn set_clkdiv(sm: usize, div: u16) {
    pac::PIO2.sm(sm).clkdiv().write(|w| {
        w.set_int(div);
        w.set_frac(0);
    });
}

/// Which data program is in SM2's instruction memory.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DataProgram {
    Rx,
    Tx,
}

// ---------------------------------------------------------------------------------------------------------------
// The bus

/// The SD bus on PIO2 SM1/SM2 and DMA channel 4 (see the module header). Dropping it stops both state machines,
/// frees their instruction memory and gives the pins back (no function), ready for SPI.
pub struct PioSdBus {
    common: Common<'static, PIO2>,
    _sm_cmd: StateMachine<'static, PIO2, 1>,
    _sm_dat: StateMachine<'static, PIO2, 2>,
    _dma_data: Peri<'static, DMA_CH4>,
    _dma_ctrl: Peri<'static, DMA_CH5>,
    cmd: Option<LoadedProgram<'static, PIO2>>,
    data: Option<(DataProgram, LoadedProgram<'static, PIO2>)>,
    /// `wait_cmd` and `resp_done` (absolute addresses).
    wait_cmd: u8,
    resp_done: u8,
    width: BusWidth,
    hz: u32,
    div: u16,
    started: bool,
}

impl PioSdBus {
    /// Takes PIO2's SM1 and SM2 and DMA channels 4 and 5; nothing happens until [`PioSdBus::open`]. The pins stay
    /// SPI0's (`sd.rs`): `open` switches them to PIO2 and `close` back. `_ram`: its DMA ring is in the Fruit Jam's
    /// board-only SRAM (`board_ram`).
    pub fn new(
        common: Common<'static, PIO2>,
        sm_cmd: StateMachine<'static, PIO2, 1>,
        sm_dat: StateMachine<'static, PIO2, 2>,
        dma_data: Peri<'static, DMA_CH4>,
        dma_ctrl: Peri<'static, DMA_CH5>,
        _ram: crate::board_ram::FruitJamRam,
    ) -> Self {
        PioSdBus {
            common,
            _sm_cmd: sm_cmd,
            _sm_dat: sm_dat,
            _dma_data: dma_data,
            _dma_ctrl: dma_ctrl,
            cmd: None,
            data: None,
            wait_cmd: 0,
            resp_done: 0,
            width: BusWidth::One,
            hz: 0,
            div: u16::MAX,
            started: false,
        }
    }

    /// Whether the bus has the pins.
    pub fn is_open(&self) -> bool {
        self.cmd.is_some()
    }

    /// Loads the command and receive programs (`Hardware` if PIO2's instruction memory is too full), takes the
    /// pins from SPI0 and unmasks DMA_IRQ_2. The clock starts at the first `set_bus`.
    pub fn open(&mut self) -> Result<(), BusError> {
        self.close();
        sm_enable(SM_CMD, false);
        sm_enable(SM_DAT, false);
        self.width = BusWidth::One;
        self.hz = 0;
        self.div = u16::MAX;
        self.started = false;
        let bus = self;
        let (prog, wait_cmd, resp_done) = cmd_program();
        let loaded = bus.common.try_load_program(&prog).map_err(|_| BusError::Hardware)?;
        bus.wait_cmd = loaded.origin.wrapping_add(wait_cmd) % 32;
        bus.resp_done = loaded.origin.wrapping_add(resp_done) % 32;
        bus.cmd = Some(loaded);
        if let Err(e) = bus.load_data(DataProgram::Rx) {
            bus.close();
            return Err(e);
        }

        pins_to_pio();
        // GPIOBASE 16 is already set for the NeoPixels; set it anyway (every pin here is ≥ 32).
        pac::PIO2.gpiobase().write(|w| w.set_gpiobase(true));
        bus.configure_cmd();
        // CLK an output (low), CMD high and an input, through SM1 with SET pointed at each pin in turn.
        let set_pins = |base: u8| {
            pac::PIO2.sm(SM_CMD).pinctrl().modify(|w| {
                w.set_set_base(base);
                w.set_set_count(1);
            })
        };
        set_pins(PIO_CLK);
        sm_exec(SM_CMD, encode(set_op(SetDestination::PINDIRS, 1), 0));
        set_pins(PIO_CMD);
        sm_exec(SM_CMD, encode(set_op(SetDestination::PINS, 1), 0));
        sm_exec(SM_CMD, encode(set_op(SetDestination::PINDIRS, 0), 0));

        // DMA_IRQ_2 for channel 4 only.
        pac::DMA.inte(DMA_IRQ_INDEX).write_value(1 << DMA_DATA);
        let irq = pac::Interrupt::DMA_IRQ_2;
        irq.set_priority(Priority::P1);
        irq.unpend();
        // SAFETY: the handler (`DMA_IRQ_2` above) only touches this module's statics and channel 4.
        unsafe { irq.enable() };
        Ok(())
    }

    /// Stops both state machines and channel 4, frees their instruction memory and gives the pins back to SPI0.
    pub fn close(&mut self) {
        if self.cmd.is_none() && self.data.is_none() {
            return;
        }
        pac::Interrupt::DMA_IRQ_2.disable();
        pac::DMA.inte(DMA_IRQ_INDEX).write_value(0);
        self.stop_data();
        sm_enable(SM_CMD, false);
        if let Some((_, p)) = self.data.take() {
            // SAFETY: SM2 is stopped.
            unsafe { self.common.free_instr(p.used_memory) };
        }
        if let Some(p) = self.cmd.take() {
            // SAFETY: SM1 is stopped.
            unsafe { self.common.free_instr(p.used_memory) };
        }
        pins_release();
        self.started = false;
    }

    /// Clock divider for `hz` (at most), 4 PIO cycles per SD clock: 120, 2 and 1 at 192 MHz.
    fn divider(hz: u32) -> u16 {
        let per_clock = u64::from(hz.max(1)) * u64::from(CYCLES_PER_CLOCK);
        let div = u64::from(embassy_rp::clocks::clk_sys_freq()).div_ceil(per_clock);
        div.clamp(1, u64::from(u16::MAX)) as u16
    }

    /// The SD clock actually made.
    pub fn clock_hz(&self) -> u32 {
        embassy_rp::clocks::clk_sys_freq() / (u32::from(self.div.max(1)) * CYCLES_PER_CLOCK)
    }

    /// Microseconds for `clocks` SD clocks, plus the margin.
    fn clocks_us(&self, clocks: u32) -> u64 {
        u64::from(clocks) * 1_000_000 / u64::from(self.clock_hz().max(1)) + MARGIN_US
    }

    fn load_data(&mut self, want: DataProgram) -> Result<(), BusError> {
        if let Some((have, _)) = &self.data
            && *have == want
        {
            return Ok(());
        }
        sm_enable(SM_DAT, false);
        if let Some((_, old)) = self.data.take() {
            // SAFETY: SM2, the only user of this program, is stopped.
            unsafe { self.common.free_instr(old.used_memory) };
        }
        let prog = match want {
            DataProgram::Rx => rx_program().0,
            DataProgram::Tx => tx_program().0,
        };
        let loaded = self.common.try_load_program(&prog).map_err(|_| BusError::Hardware)?;
        self.data = Some((want, loaded));
        Ok(())
    }

    /// SM1's registers: pins, shifts, STATUS (TX level < 2), divider, normal wrap.
    fn configure_cmd(&mut self) {
        let Some(prog) = &self.cmd else { return };
        let sm = pac::PIO2.sm(SM_CMD);
        set_clkdiv(SM_CMD, self.div);
        sm.execctrl().write(|w| {
            w.set_side_en(false);
            w.set_side_pindir(false);
            w.set_jmp_pin(PIO_CMD);
            w.set_wrap_bottom(prog.wrap.target);
            w.set_wrap_top(prog.wrap.source);
            w.set_status_sel(pac::pio::vals::ExecctrlStatusSel::TXLEVEL);
            w.set_status_n(pac::pio::vals::ExecctrlStatusN(1));
        });
        sm.shiftctrl().write(|w| {
            w.set_autopull(true);
            w.set_autopush(true);
            w.set_pull_thresh(0); // 32
            w.set_push_thresh(0);
            w.set_out_shiftdir(false); // left: MSB first
            w.set_in_shiftdir(false);
            w.set_in_count(1);
        });
        sm.pinctrl().write(|w| {
            w.set_sideset_count(1);
            w.set_sideset_base(PIO_CLK);
            w.set_set_base(PIO_CMD);
            w.set_set_count(1);
            w.set_out_base(PIO_CMD);
            w.set_out_count(1);
            w.set_in_base(PIO_CMD);
        });
    }

    /// Restarts SM1 at `wait_cmd` with empty FIFOs; `stop_after_response` narrows the wrap so the clock stops
    /// after the response.
    fn restart_cmd(&mut self, stop_after_response: bool) {
        sm_enable(SM_CMD, false);
        self.configure_cmd();
        if stop_after_response {
            let r = self.resp_done;
            pac::PIO2.sm(SM_CMD).execctrl().modify(|w| {
                w.set_wrap_bottom(r);
                w.set_wrap_top(r);
            });
        }
        sm_clear_fifos(SM_CMD);
        sm_restart(SM_CMD);
        sm_exec(
            SM_CMD,
            encode(
                InstructionOperands::JMP {
                    condition: jmp_always(),
                    address: self.wait_cmd,
                },
                0,
            ),
        );
        sm_enable(SM_CMD, true);
    }

    /// SM2's registers for `program` at the current width.
    fn configure_data(&mut self, program: DataProgram) -> Result<(), BusError> {
        self.load_data(program)?;
        let Some((_, prog)) = &self.data else {
            return Err(BusError::Hardware);
        };
        let lines: u8 = if self.width == BusWidth::Four { 4 } else { 1 };
        let sm = pac::PIO2.sm(SM_DAT);
        set_clkdiv(SM_DAT, self.div);
        sm.execctrl().write(|w| {
            w.set_side_en(false);
            w.set_side_pindir(false);
            w.set_jmp_pin(PIO_D0);
            w.set_wrap_bottom(prog.wrap.target);
            w.set_wrap_top(prog.wrap.source);
            w.set_status_sel(pac::pio::vals::ExecctrlStatusSel::RXLEVEL);
            w.set_status_n(pac::pio::vals::ExecctrlStatusN(1));
        });
        sm.shiftctrl().write(|w| {
            w.set_out_shiftdir(false);
            w.set_in_shiftdir(false);
            w.set_pull_thresh(0);
            w.set_push_thresh(0);
            match program {
                DataProgram::Rx => {
                    w.set_autopush(true);
                    w.set_autopull(false);
                    // Joined in `start_read`, after Y has come through the TX FIFO.
                    w.set_in_count(lines);
                }
                DataProgram::Tx => {
                    w.set_autopush(false);
                    w.set_autopull(true);
                    w.set_in_count(1);
                }
            }
        });
        sm.pinctrl().write(|w| {
            w.set_sideset_count(1);
            w.set_sideset_base(PIO_CLK);
            w.set_set_base(PIO_D0);
            w.set_set_count(4);
            w.set_out_base(PIO_D0);
            w.set_out_count(4);
            w.set_in_base(PIO_D0);
        });
        // The IN/OUT instruction's bit count follows the bus width.
        let origin = prog.origin;
        match program {
            DataProgram::Rx => {
                let (code, at) = rx_program();
                let original = code.code.get(at as usize).copied().unwrap_or(0);
                patch_bit_count(origin.wrapping_add(at), original, u16::from(lines));
            }
            DataProgram::Tx => {
                let (code, at) = tx_program();
                let original = code.code.get(at as usize).copied().unwrap_or(0);
                patch_bit_count(origin.wrapping_add(at), original, u16::from(lines));
            }
        }
        sm_clear_fifos(SM_DAT);
        sm_restart(SM_DAT);
        Ok(())
    }

    /// Stops SM2 and channel 4 and releases the data lines.
    fn stop_data(&mut self) {
        sm_enable(SM_DAT, false);
        RX_TOTAL.store(0, Ordering::Release);
        pac::DMA.chan_abort().write(|w| w.0 = 1 << DMA_DATA);
        let mut spins = 0u32;
        while pac::DMA.chan_abort().read().0 & (1 << DMA_DATA) != 0 && spins < 10_000 {
            spins += 1;
        }
        pac::DMA.ints(DMA_IRQ_INDEX).write_value(1 << DMA_DATA);
        if self.data.is_some() {
            sm_exec(SM_DAT, encode(set_op(SetDestination::PINDIRS, 0), 0));
        }
    }

    /// Starts receiving `blocks` blocks of `len` bytes into the ring (after a read command's response).
    fn start_read(&mut self, len: u16, blocks: u32) -> Result<(), BusError> {
        let len = u32::from(len);
        if len == 0 || len % 4 != 0 || len as usize > BLOCK_LEN || blocks == 0 {
            return Err(BusError::Hardware);
        }
        self.stop_data();
        self.configure_data(DataProgram::Rx)?;
        let (samples, words) = match self.width {
            // Nibbles: data and the 16 CRC nibbles; words: data, 2 CRC words, the empty end marker.
            BusWidth::Four => (len * 2 + 16, len / 4 + 3),
            // Bits: data and CRC16; words: data, then the CRC in the low half of the last push.
            BusWidth::One => (len * 8 + 16, len / 4 + 1),
        };
        sm_exec(SM_DAT, encode(set_op(SetDestination::PINDIRS, 0), 0));
        let origin = self.data.as_ref().map_or(0, |(_, p)| p.origin);
        sm_exec(
            SM_DAT,
            encode(
                InstructionOperands::JMP {
                    condition: jmp_always(),
                    address: origin,
                },
                0,
            ),
        );

        cortex_m::interrupt::free(|_| {
            RX_WORDS.store(words, Ordering::Relaxed);
            RX_SAMPLES.store(samples, Ordering::Relaxed);
            RX_ARMED.store(0, Ordering::Relaxed);
            RX_DONE.store(0, Ordering::Relaxed);
            RX_TAKEN.store(0, Ordering::Relaxed);
            RX_TOTAL.store(blocks, Ordering::Release);
            arm_block(0);
        });
        sm_enable(SM_DAT, true);
        Ok(())
    }
}

fn set_op(destination: SetDestination, data: u8) -> InstructionOperands {
    InstructionOperands::SET { destination, data }
}

fn out_op(destination: OutDestination, bit_count: u8) -> InstructionOperands {
    InstructionOperands::OUT { destination, bit_count }
}

fn jmp_always() -> JmpCondition {
    JmpCondition::Always
}

/// Rebuilds a raw response (start bit 0, then the `bits − 1` bits SM1 received) into `out`, MSB first.
fn assemble_response(words: &[u32], bits: usize, out: &mut [u8]) {
    out.iter_mut().for_each(|b| *b = 0);
    let received = bits.saturating_sub(1);
    let full = received / 32;
    let rest = received % 32;
    for i in 0..received {
        let (w, pos) = if i / 32 < full {
            (i / 32, 31 - i % 32)
        } else {
            (full, rest - 1 - i % 32)
        };
        let bit = words.get(w).map_or(0, |v| (v >> pos) & 1);
        let n = i + 1; // bit 0 is the start bit
        if let Some(b) = out.get_mut(n / 8) {
            *b |= (bit as u8) << (7 - n % 8);
        }
    }
}

/// The CRC status in the 32 DAT0 samples after a written block: skip the leading 1s, then start bit 0 and three
/// status bits (0b010 accepted). `None` if no start bit came.
fn write_status(samples: u32) -> Option<u8> {
    let lead = samples.leading_ones();
    if lead > 28 {
        return None;
    }
    Some(((samples << lead) >> 28) as u8 & 0b111)
}

impl Drop for PioSdBus {
    fn drop(&mut self) {
        self.close();
    }
}

impl SdBus for PioSdBus {
    async fn set_bus(&mut self, width: BusWidth, hz: u32) -> Result<(), BusError> {
        self.width = width;
        self.hz = hz;
        self.div = Self::divider(hz);
        if self.started {
            set_clkdiv(SM_CMD, self.div);
            set_clkdiv(SM_DAT, self.div);
        } else {
            // The clock runs while SM1 waits for a command: 1 ms is ≥ 74 clocks at 400 kHz, CMD high.
            self.restart_cmd(false);
            self.started = true;
            pause_us(1_000).await;
        }
        Ok(())
    }

    async fn command(
        &mut self,
        token: &[u8; 6],
        kind: ResponseKind,
        data: DataPhase,
        resp: &mut [u8; 17],
    ) -> Result<(), BusError> {
        keep_alive();
        if !self.started {
            return Err(BusError::Hardware);
        }
        self.stop_data();
        let read = match data {
            DataPhase::Read { len, blocks } => Some((len, blocks)),
            _ => None,
        };
        self.restart_cmd(read.is_some());

        let bits = kind.bytes() * 8;
        let words = if bits == 0 { 1 } else { (bits - 1) / 32 + 1 };
        let resp_field = if bits == 0 { 0 } else { (bits - 2) as u32 };
        let t = token;
        let word0 = (47 << 24) | (u32::from(t[0]) << 16) | (u32::from(t[1]) << 8) | u32::from(t[2]);
        let word1 = (u32::from(t[3]) << 24) | (u32::from(t[4]) << 16) | (u32::from(t[5]) << 8) | resp_field;
        pac::PIO2.txf(SM_CMD).write_value(word0);
        pac::PIO2.txf(SM_CMD).write_value(word1);

        let deadline = Instant::now() + Duration::from_micros(self.clocks_us(48 + RESPONSE_CLOCKS + bits as u32));
        let mut got = [0u32; 5];
        let mut n = 0;
        while n < words {
            if !rx_empty(SM_CMD) {
                if let Some(slot) = got.get_mut(n) {
                    *slot = pac::PIO2.rxf(SM_CMD).read();
                }
                n += 1;
            } else if Instant::now() >= deadline {
                // Back to the idle clock for the next command.
                self.restart_cmd(false);
                trace(t[0] & 0x3F | if read.is_some() { 0x80 } else { 0 }, 1, 0, 0);
                return Err(BusError::Timeout);
            } else {
                yield_now().await;
            }
        }
        if bits > 0 {
            assemble_response(&got, bits, resp.get_mut(..kind.bytes()).unwrap_or(&mut []));
        }
        trace(t[0] & 0x3F | if read.is_some() { 0x80 } else { 0 }, 0, resp[0], resp[1]);
        if let Some((len, blocks)) = read {
            // SM1 has stopped the clock after the response; SM2 takes over.
            sm_enable(SM_CMD, false);
            self.start_read(len, blocks)?;
        }
        Ok(())
    }

    async fn read_data(&mut self, data: &mut [u8], crc: &mut [u8; 8], timeout_ms: u32) -> Result<(), BusError> {
        let k = RX_TAKEN.load(Ordering::Acquire);
        let words = RX_WORDS.load(Ordering::Relaxed) as usize;
        if k >= RX_TOTAL.load(Ordering::Acquire) || !data.len().is_multiple_of(4) || data.len() / 4 + 1 > words {
            return Err(BusError::Hardware);
        }
        let samples = match self.width {
            BusWidth::Four => data.len() as u32 * 2 + 16,
            BusWidth::One => data.len() as u32 * 8 + 16,
        };
        let deadline = Instant::now()
            + Duration::from_millis(u64::from(timeout_ms))
            + Duration::from_micros(self.clocks_us(samples));
        while RX_DONE.load(Ordering::Acquire) <= k {
            let now = Instant::now();
            if now >= deadline {
                self.stop_data();
                trace(0x7F, 3, 0, 0);
                return Err(BusError::Timeout);
            }
            yield_now().await;
        }
        compiler_fence(Ordering::SeqCst);
        let slot = slot_ptr(k);
        let word = |i: usize| -> u32 {
            if i < SLOT_WORDS {
                // SAFETY: `i` is inside slot `k`, which the DMA has finished (RX_DONE > k) and won't write again
                // until RX_TAKEN passes k.
                unsafe { slot.add(i).read_volatile() }
            } else {
                0
            }
        };
        for (i, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            chunk.copy_from_slice(&word(i).to_le_bytes());
        }
        let n = data.len() / 4;
        *crc = [0; 8];
        match self.width {
            BusWidth::Four => {
                crc[..4].copy_from_slice(&word(n).to_le_bytes());
                crc[4..].copy_from_slice(&word(n + 1).to_le_bytes());
            }
            BusWidth::One => {
                let w = word(n).swap_bytes();
                crc[0] = (w >> 8) as u8;
                crc[1] = w as u8;
            }
        }
        cortex_m::interrupt::free(|_| {
            RX_TAKEN.store(k + 1, Ordering::Release);
            arm_next();
        });
        if k == 0 {
            trace(
                0x7F,
                2,
                data.first().copied().unwrap_or(0),
                data.get(1).copied().unwrap_or(0),
            );
        }
        Ok(())
    }

    async fn write_data(&mut self, data: &[u8], crc: &[u8], timeout_ms: u32) -> Result<u8, BusError> {
        keep_alive();
        if !data.len().is_multiple_of(4) || data.len() > BLOCK_LEN || !self.started {
            return Err(BusError::Hardware);
        }
        sm_enable(SM_CMD, false);
        self.stop_data();
        self.configure_data(DataProgram::Tx)?;

        // The block in slot 0, as SM2 shifts it out (MSB first).
        let buf = slot_ptr(0);
        let mut n = 0usize;
        let mut put = |v: u32| {
            if n < SLOT_WORDS {
                // SAFETY: slot 0, with channel 4 stopped (stop_data); `n` is in range.
                unsafe { buf.add(n).write_volatile(v) };
                n += 1;
            }
        };
        let byte = |i: usize| u32::from(crc.get(i).copied().unwrap_or(0));
        let (samples, lines_mask) = match self.width {
            BusWidth::Four => {
                put(0xFFFF_FFF0); // seven idle nibbles, then the start nibble
                for c in data.as_chunks::<4>().0 {
                    put(u32::from_be_bytes(*c));
                }
                put((byte(0) << 24) | (byte(1) << 16) | (byte(2) << 8) | byte(3));
                put((byte(4) << 24) | (byte(5) << 16) | (byte(6) << 8) | byte(7));
                put(0xFFFF_FFFF); // end nibble
                (8 + data.len() as u32 * 2 + 16 + 1, 0b1111)
            }
            BusWidth::One => {
                put(0xFFFF_FFFE);
                for c in data.as_chunks::<4>().0 {
                    put(u32::from_be_bytes(*c));
                }
                put((byte(0) << 24) | (byte(1) << 16) | 0xFFFF); // CRC16, end bit
                (32 + data.len() as u32 * 8 + 16 + 1, 0b0001)
            }
        };
        compiler_fence(Ordering::SeqCst);

        sm_exec(SM_DAT, encode(set_op(SetDestination::PINS, 0b1111), 0));
        sm_exec(SM_DAT, encode(set_op(SetDestination::PINDIRS, lines_mask), 0));
        pac::PIO2.txf(SM_DAT).write_value(samples - 1);
        sm_exec(SM_DAT, encode(out_op(OutDestination::X, 32), 0));
        sm_exec(SM_DAT, encode(set_op(SetDestination::Y, 31), 0));
        let origin = self.data.as_ref().map_or(0, |(_, p)| p.origin);
        sm_exec(
            SM_DAT,
            encode(
                InstructionOperands::JMP {
                    condition: jmp_always(),
                    address: origin,
                },
                0,
            ),
        );

        let ch = pac::DMA.ch(DMA_DATA);
        ch.read_addr().write_value(buf as u32);
        ch.write_addr().write_value(pac::PIO2.txf(SM_DAT).as_ptr() as u32);
        ch.trans_count().write(|w| w.set_count(n as u32));
        ch.ctrl_trig().write(|w| {
            w.set_en(true);
            w.set_data_size(pac::dma::vals::DataSize::SIZE_WORD);
            w.set_incr_read(true);
            w.set_incr_write(false);
            w.set_treq_sel(pac::dma::vals::TreqSel::PIO2_TX2);
            w.set_chain_to(DMA_DATA as u8);
            w.set_irq_quiet(true);
        });
        sm_enable(SM_DAT, true);

        let deadline = Instant::now()
            + Duration::from_millis(u64::from(timeout_ms))
            + Duration::from_micros(self.clocks_us(samples + 40));
        loop {
            if !rx_empty(SM_DAT) {
                let samples = pac::PIO2.rxf(SM_DAT).read();
                return write_status(samples).ok_or(BusError::Timeout);
            }
            if Instant::now() >= deadline {
                self.stop_data();
                return Err(BusError::Timeout);
            }
            yield_now().await;
        }
    }

    async fn wait_busy(&mut self, timeout_ms: u32) -> Result<(), BusError> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            if dat0_high() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(BusError::Timeout);
            }
            yield_now().await;
        }
    }

    async fn delay_ms(&mut self, ms: u32) {
        pause_us(u64::from(ms) * 1_000).await;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Start-up with the fallback policy

/// The start-up attempts (SPEC §14.11.5): twice at full speed, then 25 MHz, then 1 bit. After the last, `sd.rs`
/// gives the pins back to SPI0.
pub const PROBE_STEPS: [InitConfig; 4] = [
    InitConfig::DEFAULT,
    InitConfig::DEFAULT,
    InitConfig {
        four_bit: true,
        max_hz: DEFAULT_SPEED_HZ,
    },
    InitConfig {
        four_bit: false,
        max_hz: DEFAULT_SPEED_HZ,
    },
];

/// Starts the card on the SD bus, trying [`PROBE_STEPS`] in turn. `NoCard` stops at once (nothing answered at
/// 400 kHz, which no slower setting changes). On `Err` the caller drops the bus and falls back to SPI.
pub async fn probe(bus: &mut PioSdBus, first: usize) -> Result<Card, SdioError> {
    let mut last = SdioError::NoCard;
    for config in PROBE_STEPS.iter().skip(first) {
        match init(bus, config).await {
            Ok(card) => return Ok(card),
            Err(SdioError::NoCard) => return Err(SdioError::NoCard),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// "SD bus 4-bit 48 MHz high speed": the mode, for the console's `sd` command.
pub fn mode_text(w: &mut impl Write, info: &CardInfo, bus_hz: u32) -> core::fmt::Result {
    let bits = if info.width == BusWidth::Four { 4 } else { 1 };
    write!(w, "SD bus {bits}-bit {} MHz", bus_hz / 1_000_000)?;
    if info.high_speed {
        w.write_str(" high speed")?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Blocking adapter for the file systems (SPEC §14.11.2)

/// An [`SdioError`] as `embedded-sdmmc` wants its errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SdBlockError(pub SdioError);

impl core::fmt::Display for SdBlockError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0.message())
    }
}

impl core::error::Error for SdBlockError {}

/// The card on the SD bus, blocking (SPEC §14.11.2): `sd.rs` calls it from inside `embedded-sdmmc` and exFAT, which
/// are synchronous, through `embassy_futures::block_on`; core 0's interrupts keep running, and the USB keyboard's
/// keep-alive goes out before each command. Sequential reads share one open CMD18 ([`ReadStream`]); a run of writes
/// announced with [`SdioCard::write_begin`] shares one CMD25 ([`WriteStream`]) until [`SdioCard::write_end`].
///
/// Writes over the SD bus are allowed from the start (PLAN M8.8; before, only after `sd writetest`
/// passed): every block's CRC status and the card's status after each run are checked, busy is waited out, and an
/// error fails the write (the PC gets a failed command, never a silent loss).
pub struct SdioCard {
    bus: PioSdBus,
    card: Option<Card>,
    stream: ReadStream,
    wstream: WriteStream,
    /// Blocks read and written, and reads and writes that failed after all retries (for the console's `sd`).
    pub blocks_read: u32,
    pub errors: u32,
    pub blocks_written: u32,
    pub write_errors: u32,
    /// Why the last start on the SD bus failed.
    pub last_error: Option<SdioError>,
    last_read_error: Option<SdioError>,
    last_write_error: Option<SdioError>,
}

impl SdioCard {
    pub fn new(bus: PioSdBus) -> Self {
        SdioCard {
            bus,
            card: None,
            stream: ReadStream::new(),
            wstream: WriteStream::new(),
            blocks_read: 0,
            errors: 0,
            blocks_written: 0,
            write_errors: 0,
            last_error: None,
            last_read_error: None,
            last_write_error: None,
        }
    }

    /// Starts the card on the SD bus from [`PROBE_STEPS`]`[first..]`; on an error the pins are back with SPI0.
    pub fn start(&mut self, first: usize) -> Result<CardInfo, SdioError> {
        self.stop();
        self.bus.open().map_err(SdioError::Bus)?;
        match block_on(probe(&mut self.bus, first)) {
            Ok(card) => {
                let info = card.info;
                self.card = Some(card);
                Ok(info)
            }
            Err(e) => {
                self.last_error = Some(e);
                self.bus.close();
                Err(e)
            }
        }
    }

    /// Ends any open read or write and gives the pins back to SPI0 (the card stays in SD mode, deselected).
    pub fn stop(&mut self) {
        if let Some(card) = &self.card {
            if self.stream.is_open() {
                let _ = block_on(self.stream.close(card, &mut self.bus));
            }
            if self.wstream.is_open() {
                let _ = block_on(self.wstream.close(card, &mut self.bus));
            }
        }
        self.stream.forget();
        self.wstream.forget();
        self.card = None;
        self.bus.close();
    }

    /// The started card's registers and the clock actually made.
    pub fn info(&self) -> Option<(CardInfo, u32)> {
        self.card.as_ref().map(|c| (c.info, self.bus.clock_hz()))
    }

    pub fn read(&mut self, lba: u32, out: &mut [u8; BLOCK_LEN]) -> Result<(), SdioError> {
        // The open read sends no command per block: the keyboard's keep-alive goes out here (D-19).
        keep_alive();
        let card = &self.card.ok_or(SdioError::NoCard)?;
        let mut r = Ok(());
        if self.wstream.is_open() {
            r = block_on(self.wstream.close(card, &mut self.bus));
            self.wrote(r);
        }
        let r = r.and_then(|()| block_on(self.stream.read(card, &mut self.bus, lba, out)));
        match r {
            Ok(()) => self.blocks_read = self.blocks_read.wrapping_add(1),
            Err(_) => self.errors = self.errors.wrapping_add(1),
        }
        r
    }

    /// Counts a write's result.
    fn wrote(&mut self, r: Result<(), SdioError>) {
        if let Err(e) = r {
            self.write_errors = self.write_errors.wrapping_add(1);
            self.last_write_error = Some(e);
        }
    }

    /// Writes one block on its own (CMD24; ends any open read or write first).
    pub fn write(&mut self, lba: u32, data: &[u8; BLOCK_LEN]) -> Result<(), SdioError> {
        keep_alive();
        let card = &self.card.ok_or(SdioError::NoCard)?;
        let r = block_on(self.stream.close(card, &mut self.bus))
            .and_then(|()| block_on(self.wstream.close(card, &mut self.bus)))
            .and_then(|()| block_on(card.write_blocks(&mut self.bus, lba, core::array::from_ref(data))));
        if r.is_ok() {
            self.blocks_written = self.blocks_written.wrapping_add(1);
        }
        self.wrote(r);
        r
    }

    /// Announces a run of `n` blocks from `lba`, written with [`write_next`](Self::write_next) and ended with
    /// [`write_end`](Self::write_end) (ends any open read; an open write's result comes back here).
    pub fn write_begin(&mut self, lba: u32, n: u32) -> Result<(), SdioError> {
        let card = &self.card.ok_or(SdioError::NoCard)?;
        let mut r = block_on(self.stream.close(card, &mut self.bus));
        if self.wstream.is_open() {
            r = r.and(block_on(self.wstream.close(card, &mut self.bus)));
        }
        let r = r.and_then(|()| self.wstream.begin(card, lba, n));
        self.wrote(r);
        r
    }

    /// Writes block `lba` of the run (into the open CMD25 when it follows on).
    pub fn write_next(&mut self, lba: u32, data: &[u8; BLOCK_LEN]) -> Result<(), SdioError> {
        // As in `read`: no command per block, so the keep-alive goes out here.
        keep_alive();
        let card = &self.card.ok_or(SdioError::NoCard)?;
        let mut r = Ok(());
        if self.stream.is_open() {
            r = block_on(self.stream.close(card, &mut self.bus));
        }
        let r = r.and_then(|()| block_on(self.wstream.write(card, &mut self.bus, lba, data)));
        if r.is_ok() {
            self.blocks_written = self.blocks_written.wrapping_add(1);
        }
        self.wrote(r);
        r
    }

    /// Ends the run (CMD12, CMD13): only now are its blocks known to be written.
    pub fn write_end(&mut self) -> Result<(), SdioError> {
        let card = &self.card.ok_or(SdioError::NoCard)?;
        let r = block_on(self.wstream.close(card, &mut self.bus));
        self.wrote(r);
        r
    }

    /// Reads `out.len()` blocks with one CMD18 (the speed test; ends any open read first).
    pub fn read_many(&mut self, lba: u32, out: &mut [[u8; BLOCK_LEN]]) -> Result<(), SdioError> {
        let card = &self.card.ok_or(SdioError::NoCard)?;
        block_on(self.stream.close(card, &mut self.bus))?;
        block_on(self.wstream.close(card, &mut self.bus))?;
        let r = block_on(card.read_blocks(&mut self.bus, lba, out));
        if let Err(e) = r {
            self.last_read_error = Some(e);
        }
        r
    }

    /// Errors the open read recovered from, and the last of them (its own or `read_many`'s).
    pub fn recovered(&self) -> (u32, Option<SdioError>) {
        (self.stream.recovered, self.last_read_error.or(self.stream.last_error))
    }

    /// Blocks written, writes that failed, errors the open write recovered from, and the last error.
    pub fn write_counts(&self) -> (u32, u32, u32, Option<SdioError>) {
        (
            self.blocks_written,
            self.write_errors,
            self.wstream.recovered,
            self.last_write_error.or(self.wstream.last_error),
        )
    }
}

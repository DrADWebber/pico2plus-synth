// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The probes of the one image for every board (PLAN M10.6, SPEC §15.9, BRD-1): the readings `synth_core::board`
//! decides from, taken at start-up before any board's `Board::new` has a pin. Only in the `auto` build.
//!
//! Why each step is safe on every board it can reach (the order and `ask_codec`/`ask_cyw43` decide which):
//!
//! 1. **Pulls on GPIO45, GPIO1, GPIO2** (every board): each pin is pulled down by a 2 mA drive for ~2 µs, released
//!    and read `PULL_SETTLE_US` later; then pulled up by the pad's own pull-up (never driven high, so a held button
//!    or a line someone holds low is never shorted), the pull-up switched off and the pin read again; pad pulls are
//!    off for both reads (erratum E9). Fruit Jam: GPIO45 is header pin A5, GPIO1/2 the hub's upstream D+/D− (a few
//!    µs of SE0 and idle, far below a USB reset's 10 ms; the hub is reset by the USB host later anyway). Plus 2 (W):
//!    GPIO45 is the BOOT/USER button with a 10 k pull-up, **and pulls the flash's chip select through a diode**:
//!    driving it low may select the flash, so the low pulse runs from SRAM with interrupts off (core 1 not started,
//!    no DMA running): no flash access while it lasts, and a chip select without clocks does nothing. GPIO1/2 are
//!    header pins no pack uses.
//! 2. **Codec ACK** (`ask_codec`: unless the pulls say Plus 2; always when the settings set `board`, for the
//!    override guard, `ask_codec_for`): I2C0 on GPIO20/21, the pad's weak pull-ups, first a bus recovery
//!    (`free_i2c`: if SDA is held low, up to 9 SCL clocks open drain, then a STOP), then a one-byte read from 0x18
//!    (a read changes nothing in any device, unlike a write), tried once more if not acknowledged. Fruit Jam: the TLV320DAC3100
//!    and the STEMMA QT port; GPIO22 (the codec's and the ESP32-C6's shared reset) is not touched by this step (the
//!    codec answers only if it came out of reset at power-on, and it sometimes doesn't, hence 2b).
//!    A Pico reaching this step: GP20/21 are the GFX Pack's LCD DC and RESET inputs (the LCD is
//!    reset again by its driver) or free header pins.
//!    **2b. Codec reset** (owner; `ask_codec_reset_for`: `auto` only, GPIO1 **and** GPIO2 both pulled
//!    down, the codec silent): the Fruit Jam's own start-up sequence, GPIO46 (ESP32-C6 chip select) high, then
//!    GPIO22 low 10 ms, high 10 ms, then the codec asked again (`codec_after_reset`). A codec held in reset at
//!    power-on made the board unknown. Both pulls down is the Fruit Jam's sign alone (a Pico's
//!    GP1/GP2 float), so GPIO22 (a Pico's Audio Pack MUTE, GFX Pack button E) is never driven on a Pico.
//! 3. **CYW43** (`ask_cyw43`: GPIO45 pulled up, GPIO1/2 both floating, no codec; with `board` set only if the guard
//!    refused it, `ask_cyw43_for`): WL_ON GPIO23 low 20 ms, high,
//!    250 ms, then the test register read over gSPI (PIO1 SM0, DMA 1, DATA 24, CS 25, CLK 29) as the `cyw43`
//!    driver's bus init reads it, through `SpiBusCyw43::cmd_read` (which lowers CS), until it answers, at most
//!    `CYW43_TEST_READS` times 1 ms apart (the driver retries without a bound), then WL_ON low. On a plain Plus 2 those pins are free, the VBUS-sense divider
//!    and the LED. Never on a Fruit Jam (GPIO23 is the codec's and ESP32-C6's interrupt, 24/25/29 its I2S and LED):
//!    its hub's D+ pull-up, or its codec, keeps `ask_cyw43` false (`synth_core::board` tests).
//! 4. **Packs** (only once the board is a Pico): GP22 as step 1 (the Audio Pack's MUTE with a 10 k pull-up and the
//!    GFX Pack's button E to ground: pulled low for ~2 µs, which only mutes the silent DAC, then the pad's pull-up;
//!    never driven high, never left driven); GP6–8 (the GFX Pack's backlight enables, 10 nF each) driven low 1 ms,
//!    released with the pad's pull-up and timed until they read high (at most `GFX_TIMEOUT_US`).
//!
//! Every pin probed ends as an input with no pull, its pad no longer isolated and its function `NULL` (`release`),
//! before any `Board::new` takes it, except GPIO22 and GPIO46 after a codec reset the codec answered (2b: left driven
//! high, as the Fruit Jam's start-up has them, until its `Board::new` takes them); PIO1 and DMA 1 are dropped (their state machine stopped) before the Pico W's
//! driver takes them again.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use embassy_rp::Peripherals;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::pac;
use embassy_rp::pio::Pio;
use embassy_time::{Duration, Instant, Timer, block_for};
use synth_core::board::{
    BoardSetting, CYW43_TEST, CYW43_TEST_READS, CYW43_TEST_SWAPPED, Detection, GFX_TIMEOUT_US, I2C_STUCK,
    PULL_SETTLE_US, PacksSetting, Probes, Pull, Rise, ask_codec_for, ask_codec_reset_for, ask_cyw43_for, decide,
    decide_board,
};

use super::fruitjam::Irqs;

/// The Fruit Jam's codec's 7-bit I2C address (HARDWARE.md).
const CODEC_ADDR: u8 = 0x18;
/// How long the low pulse drives a pin (µs): enough to empty a pin and a button's capacitance through 2 mA.
const LOW_US: u32 = 2;
/// How long the pad's pull-up charges a pin before it is switched off (µs; ~50 kΩ × 100 pF is 5 µs).
const PULL_UP_US: u64 = 20;
/// The GFX Pack probe: how long GP6–8 are held low (empties 10 nF).
const GFX_LOW_MS: u64 = 1;
/// The CYW43439's gSPI test register (`REG_BUS_TEST_RO`), function 0 (bus).
const CYW43_REG_BUS_TEST_RO: u32 = 0x14;

/// Takes every reading `synth_core::board::decide` uses, in SPEC §15.9's order, and decides. The pulls are read
/// and the codec asked with `board` set too (`ask_codec_for`: the override guard, `synth_core::board::refusal`,
/// needs them; both steps are safe on every board); the CYW43 only when the probes choose the board
/// (`ask_cyw43_for`: `auto`, or an override the guard refused). With `packs` set (or a board that isn't a Pico) the
/// pack probes are skipped. Returns the raw readings too (`version` prints them).
pub async fn detect(p: &mut Peripherals, board: BoardSetting, packs: PacksSetting) -> (Detection, Probes) {
    let mut probes = Probes::NONE;
    [probes.gpio45, probes.usb_dp, probes.usb_dm] = pulls([45, 1, 2]);
    if ask_codec_for(board, &probes) {
        (probes.codec_ack, probes.i2c_freed, probes.codec_reads) = codec_acks(p);
    }
    if ask_codec_reset_for(board, &probes) {
        let answered = codec_after_reset(p).await;
        probes.codec_after_reset = Some(answered);
        probes.codec_ack = Some(answered);
    }
    if ask_cyw43_for(board, &probes) {
        let (value, reads) = cyw43_test(p).await;
        probes.cyw43_test = Some(value);
        probes.cyw43_reads = reads;
    }
    if decide_board(board, &probes).value.is_pico() && packs == PacksSetting::Auto {
        [probes.gp22] = pulls([22]);
        probes.gfx_rise = gfx_rises([6, 7, 8]);
    }
    (decide(board, packs, &probes), probes)
}

/// SIO and timer registers for the SRAM-only low pulse (its addresses worked out before interrupts go off).
struct Regs {
    oe_set: [*mut u32; 2],
    oe_clr: [*mut u32; 2],
    input: [*mut u32; 2],
    timer_us: *mut u32,
}

/// The pins as SIO bit masks: [GPIO 0–31, GPIO 32–47].
fn masks(pins: &[u8]) -> [u32; 2] {
    let mut m = [0u32; 2];
    for &n in pins {
        m[usize::from(n / 32) & 1] |= 1 << (n % 32);
    }
    m
}

/// Whether `n` reads high in the two input words.
fn bit(words: [u32; 2], n: u8) -> bool {
    words[usize::from(n / 32) & 1] & (1 << (n % 32)) != 0
}

/// A pin as a SIO input/output with no pull, not driven, output level low, pad not isolated.
fn take(n: u8, drive_2ma: bool) {
    let bank = usize::from(n / 32);
    pac::SIO.gpio_oe(bank).value_clr().write_value(1 << (n % 32));
    pac::SIO.gpio_out(bank).value_clr().write_value(1 << (n % 32));
    pac::PADS_BANK0.gpio(usize::from(n)).write(|w| {
        w.set_iso(false);
        w.set_ie(true);
        w.set_od(false);
        w.set_pue(false);
        w.set_pde(false);
        w.set_schmitt(true);
        w.set_drive(if drive_2ma {
            pac::pads::vals::Drive::_2M_A
        } else {
            pac::pads::vals::Drive::_4M_A
        });
    });
    pac::IO_BANK0
        .gpio(usize::from(n))
        .ctrl()
        .write(|w| w.set_funcsel(pac::io::vals::Gpio0ctrlFuncsel::SIOB_PROC_0 as _));
}

/// A probed pin back to a safe state for its board's driver: not driven, an input with no pull, function `NULL`.
fn release(n: u8) {
    pac::SIO
        .gpio_oe(usize::from(n / 32))
        .value_clr()
        .write_value(1 << (n % 32));
    pac::IO_BANK0
        .gpio(usize::from(n))
        .ctrl()
        .write(|w| w.set_funcsel(pac::io::vals::Gpio0ctrlFuncsel::NULL as _));
    pac::PADS_BANK0.gpio(usize::from(n)).write(|w| {
        w.set_iso(false);
        w.set_ie(true);
        w.set_od(true);
        w.set_pue(false);
        w.set_pde(false);
        w.set_schmitt(true);
    });
}

/// The pad pull-ups of `pins` on or off.
fn pull_ups(pins: &[u8], on: bool) {
    for &n in pins {
        pac::PADS_BANK0.gpio(usize::from(n)).modify(|w| w.set_pue(on));
    }
}

fn read_inputs() -> [u32; 2] {
    [pac::SIO.gpio_in(0).read(), pac::SIO.gpio_in(1).read()]
}

/// Step 1 (and GP22): `Pull::from_reads` for each pin, as the module's notes say.
fn pulls<const N: usize>(pins: [u8; N]) -> [Pull; N] {
    for n in pins {
        take(n, true);
    }
    let m = masks(&pins);
    let regs = Regs {
        oe_set: [0, 1].map(|b| pac::SIO.gpio_oe(b).value_set().as_ptr()),
        oe_clr: [0, 1].map(|b| pac::SIO.gpio_oe(b).value_clr().as_ptr()),
        input: [0, 1].map(|b| pac::SIO.gpio_in(b).as_ptr()),
        timer_us: pac::TIMER0.timerawl().as_ptr(),
    };
    // SAFETY: the registers are the SIO's and the timer's; the pins are ours (taken above, `&mut Peripherals` held
    // by the caller); core 1 isn't running.
    let after_low = unsafe { low_pulse(&regs, m) };
    pull_ups(&pins, true);
    block_for(Duration::from_micros(PULL_UP_US));
    pull_ups(&pins, false);
    block_for(Duration::from_micros(u64::from(PULL_SETTLE_US)));
    let after_high = read_inputs();
    for n in pins {
        release(n);
    }
    pins.map(|n| Pull::from_reads(bit(after_low, n), bit(after_high, n)))
}

/// Drives the pins in `m` low for `LOW_US`, releases them and reads the inputs `PULL_SETTLE_US` later, from SRAM
/// with interrupts off: on a Plus 2, GPIO45 low may pull the flash's chip select (its BOOT button's diode), so no
/// flash may be read meanwhile. Only volatile accesses to `regs` and `asm!`: nothing here calls into flash.
///
/// # Safety
/// `regs` must hold the SIO's `GPIO_OE_SET`/`_CLR`/`GPIO_IN` (both banks) and `TIMER0.TIMERAWL`; the pins in `m` must
/// be the caller's, as SIO outputs at level low.
#[unsafe(link_section = ".ram_text.board_probe_low_pulse")]
#[inline(never)]
unsafe fn low_pulse(regs: &Regs, m: [u32; 2]) -> [u32; 2] {
    let primask: u32;
    // SAFETY: reads PRIMASK, then masks interrupts (restored below as found).
    unsafe {
        asm!("mrs {}, PRIMASK", out(reg) primask, options(nomem, nostack, preserves_flags));
        asm!("cpsid i", options(nomem, nostack, preserves_flags));
    }
    // SAFETY: the caller's registers (see the function's contract).
    let words = unsafe {
        write_volatile(regs.oe_set[0], m[0]);
        write_volatile(regs.oe_set[1], m[1]);
        let t0 = read_volatile(regs.timer_us);
        while read_volatile(regs.timer_us).wrapping_sub(t0) <= LOW_US {}
        write_volatile(regs.oe_clr[0], m[0]);
        write_volatile(regs.oe_clr[1], m[1]);
        let t0 = read_volatile(regs.timer_us);
        while read_volatile(regs.timer_us).wrapping_sub(t0) <= PULL_SETTLE_US {}
        [read_volatile(regs.input[0]), read_volatile(regs.input[1])]
    };
    if primask & 1 == 0 {
        // SAFETY: interrupts were on when this started.
        unsafe { asm!("cpsie i", options(nomem, nostack, preserves_flags)) };
    }
    words
}

/// Step 2: whether something acknowledges a one-byte read at 0x18 on I2C0 (GPIO20 SDA, GPIO21 SCL), the bus
/// recovery's SCL clocks (`Probes::i2c_freed`) and how many reads that took (`Probes::codec_reads`). Each read
/// follows a bus recovery ([`free_i2c`]); a read that isn't acknowledged is tried once more.
fn codec_acks(p: &mut Peripherals) -> (Option<bool>, u8, u8) {
    let mut config = i2c::Config::default();
    config.frequency = 100_000;
    config.sda_pullup = true;
    config.scl_pullup = true;
    let mut freed = 0;
    let mut reads = 0;
    let mut acked = false;
    while !acked && reads < 2 {
        let clocks = free_i2c();
        if reads == 0 {
            freed = clocks;
        }
        reads += 1;
        acked = {
            let mut bus = I2c::new_blocking(p.I2C0.reborrow(), p.PIN_21.reborrow(), p.PIN_20.reborrow(), config);
            let mut byte = [0u8; 1];
            bus.blocking_read(CODEC_ADDR, &mut byte).is_ok()
        };
        // I2C0 itself off again (its pins are released below, or taken by the next recovery).
        pac::RESETS.reset().modify(|w| w.set_i2c0(true));
    }
    release(20);
    release(21);
    (Some(acked), freed, reads)
}

/// The Fruit Jam's ESP32-C6 chip select (`NetPins::hold_cs`) and the codec's and ESP32-C6's shared reset
/// (`ResetPin::release`).
const ESP_CS: u8 = 46;
const CODEC_RESET: u8 = 22;
/// The reset pulse's low time and the wait after it (ms), as `fruitjam::ResetPin::release`.
const RESET_MS: u64 = 10;

/// Step 2b (`ask_codec_reset`: GPIO1/2 both pulled down, the codec silent): the Fruit Jam's own
/// codec/ESP32-C6 reset, then the codec asked again (`codec_acks`, with the bus recovery). As the Fruit Jam's start-up
/// (`main`: `NetPins::hold_cs`, then `ResetPin::release`): GPIO46 (the ESP32-C6's chip select) driven high first, so
/// nina-fw starts Wi-Fi and not Bluetooth, then GPIO22 low `RESET_MS`, high, `RESET_MS` (the codec needs 1 ms after
/// its reset). If the codec answers, both pins are left driven high (SIO): the codec and the ESP32-C6 stay out of
/// reset in Wi-Fi mode until the Fruit Jam's bring-up takes the pins (`Output::new`), which pulses the reset again
/// (harmless: nothing has set the codec up yet). If not, both are released (inputs, as before the step).
async fn codec_after_reset(p: &mut Peripherals) -> bool {
    let drive = |n: u8, high: bool| {
        let bank = usize::from(n / 32);
        let m = 1 << (n % 32);
        if high {
            pac::SIO.gpio_out(bank).value_set().write_value(m);
        } else {
            pac::SIO.gpio_out(bank).value_clr().write_value(m);
        }
        pac::SIO.gpio_oe(bank).value_set().write_value(m);
    };
    take(ESP_CS, false);
    drive(ESP_CS, true);
    take(CODEC_RESET, false);
    drive(CODEC_RESET, false);
    Timer::after_millis(RESET_MS).await;
    drive(CODEC_RESET, true);
    Timer::after_millis(RESET_MS).await;
    let answered = codec_acks(p).0 == Some(true);
    if !answered {
        release(CODEC_RESET);
        release(ESP_CS);
    }
    answered
}

/// I2C's half clock period for the bus recovery (µs): 20 kHz, slow enough for the pads' weak pull-ups alone.
const I2C_HALF_US: u64 = 25;
/// How long SCL may be held low by a device stretching the clock during the recovery (µs).
const I2C_STRETCH_US: u64 = 1_000;

/// The standard I2C bus recovery (NXP UM10204 §3.1.16), before the codec read: a device reset in
/// the middle of a read (the board restarted while the jack task polled the codec) can still be sending and hold
/// SDA low, and then every read fails until it is reset. If SDA reads low, SCL is clocked up to 9 times until SDA is
/// let go, then a STOP; open drain only (a line is driven low or released to the pads' pull-ups, never driven
/// high), so nothing is shorted on any board: on the Fruit Jam GPIO20/21 are the codec's and STEMMA QT's I2C (with
/// their own pull-ups); on a Pico that reaches this step, the GFX Pack's LCD DC and RESET inputs (the LCD is reset
/// again by its driver) or free header pins. GPIO22 (the Fruit Jam's codec/ESP32-C6 reset) is not touched here (see `codec_after_reset`). Returns
/// 0 if SDA was high, the clocks it took, or `I2C_STUCK`. Leaves both pins as SIO inputs with pull-ups.
fn free_i2c() -> u8 {
    const SDA: u8 = 20;
    const SCL: u8 = 21;
    let low = |n: u8, on: bool| {
        let bank = usize::from(n / 32);
        let m = 1 << (n % 32);
        if on {
            pac::SIO.gpio_oe(bank).value_set().write_value(m);
        } else {
            pac::SIO.gpio_oe(bank).value_clr().write_value(m);
        }
    };
    let high = |n: u8| bit(read_inputs(), n);
    // SCL released: wait while a device stretches the clock (bounded).
    let release_scl = || {
        low(SCL, false);
        let t0 = Instant::now();
        while !high(SCL) && t0.elapsed() < Duration::from_micros(I2C_STRETCH_US) {}
        block_for(Duration::from_micros(I2C_HALF_US));
    };
    take(SDA, false);
    take(SCL, false);
    pull_ups(&[SDA, SCL], true);
    block_for(Duration::from_micros(PULL_UP_US));
    if high(SDA) {
        return 0;
    }
    let mut clocks = 0;
    while clocks < 9 && !high(SDA) {
        low(SCL, true);
        block_for(Duration::from_micros(I2C_HALF_US));
        release_scl();
        clocks += 1;
    }
    let freed = high(SDA);
    // STOP: SDA low while SCL is low, SCL up, then SDA up (a rising SDA with SCL high).
    low(SCL, true);
    block_for(Duration::from_micros(I2C_HALF_US));
    low(SDA, true);
    block_for(Duration::from_micros(I2C_HALF_US));
    release_scl();
    low(SDA, false);
    block_for(Duration::from_micros(I2C_HALF_US));
    if freed { clocks } else { I2C_STUCK }
}

/// Step 3: the CYW43439's test register, as the `cyw43` driver's `read32_swapped` gives it, and how many reads that
/// took. As the driver's bus init (cyw43 0.7 `spi.rs`, `SpiBus::init`): WL_ON low 20 ms, high 250 ms, then the read
/// repeated until it gives 0xFEEDBEAD (here also its 16-bit-swapped form), here at most `CYW43_TEST_READS` times.
///
/// The read goes through the trait method `SpiBusCyw43::cmd_read`, which lowers CS around the transfer. `PioSpi` also
/// has an inherent `cmd_read` with the same signature that **doesn't** touch CS (cyw43-pio 0.10 `lib.rs`: its
/// `self.cs.set_low()` is commented out); a plain `spi.cmd_read(…)` calls that one (inherent methods win), so the probe
/// first clocked its command with CS high and the chip never answered (PLAN M10.6: a Plus 2 W found as
/// a Plus 2 on 4 boots of 4).
async fn cyw43_test(p: &mut Peripherals) -> (u32, u8) {
    let value = {
        let mut power = Output::new(p.PIN_23.reborrow(), Level::Low);
        let cs = Output::new(p.PIN_25.reborrow(), Level::High);
        let mut pio = Pio::new(p.PIO1.reborrow(), Irqs);
        let mut spi = cyw43_pio::PioSpi::new(
            &mut pio.common,
            pio.sm0,
            cyw43_pio::RM2_CLOCK_DIVIDER,
            pio.irq0,
            cs,
            p.PIN_24.reborrow(),
            p.PIN_29.reborrow(),
            embassy_rp::dma::Channel::new(p.DMA_CH1.reborrow(), Irqs),
        );
        Timer::after_millis(20).await;
        power.set_high();
        Timer::after_millis(250).await;
        // A read (not write), incrementing, function 0, the register, 4 bytes; the chip starts in 16-bit word mode,
        // so the command and the answer are 16-bit swapped (as `cyw43`'s `read32_swapped`).
        let cmd = (1u32 << 30) | (CYW43_REG_BUS_TEST_RO << 11) | 4;
        let mut value = 0;
        let mut reads = 0;
        while reads < CYW43_TEST_READS {
            let mut buf = [0u32; 1];
            // The trait's `cmd_read` (CS low around it), not `PioSpi`'s inherent one: see above.
            let _status = cyw43::SpiBusCyw43::cmd_read(&mut spi, cmd.rotate_left(16), &mut buf).await;
            reads += 1;
            value = buf[0].rotate_left(16);
            if matches!(value, CYW43_TEST | CYW43_TEST_SWAPPED) {
                break;
            }
            Timer::after_millis(1).await;
        }
        power.set_low();
        (value, reads)
    };
    // PIO1's state machines off (dropping the parts doesn't stop them), then the pins released.
    pac::PIO1.ctrl().write(|w| w.set_sm_enable(0));
    for n in [23, 24, 25, 29] {
        release(n);
    }
    value
}

/// Step 4's GFX Pack probe: GP6–8 low for `GFX_LOW_MS`, then released with the pad's pull-up and timed until each
/// reads high, at most `GFX_TIMEOUT_US`.
fn gfx_rises(pins: [u8; 3]) -> [Rise; 3] {
    for n in pins {
        take(n, false);
    }
    let m = masks(&pins);
    pac::SIO.gpio_oe(0).value_set().write_value(m[0]);
    block_for(Duration::from_millis(GFX_LOW_MS));
    pull_ups(&pins, true);
    pac::SIO.gpio_oe(0).value_clr().write_value(m[0]);
    let t0 = Instant::now();
    let mut rises = [Rise::Timeout; 3];
    let mut done = [false; 3];
    loop {
        let words = read_inputs();
        let us = t0.elapsed().as_micros().min(u64::from(u32::MAX)) as u32;
        for (i, &n) in pins.iter().enumerate() {
            if !done[i] && bit(words, n) {
                rises[i] = Rise::Us(us);
                done[i] = true;
            }
        }
        if done.iter().all(|&d| d) || us > GFX_TIMEOUT_US {
            break;
        }
    }
    pull_ups(&pins, false);
    for n in pins {
        release(n);
    }
    rises
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The 8 MB PSRAM (PLAN M8.3; HARDWARE.md: QSPI chip select 1, GPIO 47): an APS6404L on the QMI's second chip
//! select, set up as the Pico SDK and CircuitPython do (quad mode, 0xEB reads with 6 dummy clocks, 0x38 writes), then
//! memory-mapped at [`BASE`] (cached) and [`BASE_UNCACHED`]. SPEC §3.6: core 1 never touches it.
//!
//! Register addresses and fields from the RP2350 datasheet (QMI, XIP_CTRL, IO_BANK0, PADS_BANK0); there is no HAL
//! for this in embassy-rp.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering};

/// The PSRAM through the XIP cache, and without it.
pub const BASE: usize = 0x1100_0000;
pub const BASE_UNCACHED: usize = 0x1500_0000;
pub const SIZE: usize = 8 * 1024 * 1024;

/// The PSRAM's map (offsets from [`BASE`]): files and the players' regions below [`BSS_AT`] (laid out in app/layout.rs,
/// from the top down: the MP3 decoder, the players' audio ring, the MP3 stream, listing text, a player's state, the
/// mass-storage buffer, the generator's SoundFont sequencer, then everything below for loaded files, a SID's C64 at
/// 4 MB), and the top 64 KB for `.psram_bss` (memory.x: core 0's statics, zeroed by [`init`]).
pub const BSS_AT: usize = SIZE - BSS_LEN;
pub const BSS_LEN: usize = 64 * 1024;

/// Set by [`init`] once the PSRAM answered and `.psram_bss` was zeroed.
static READY: AtomicBool = AtomicBool::new(false);

/// Whether the PSRAM is up and `.psram_bss` zeroed: nothing in `.psram_bss` may be touched before (or without) it.
pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

unsafe extern "C" {
    /// `.psram_bss`'s start and end (memory.x).
    static __spsram_bss: u8;
    static __epsram_bss: u8;
}

/// Zeroes `.psram_bss`; `false` if memory.x put it somewhere else than [`BSS_AT`] or it is too big.
///
/// # Safety
/// The PSRAM is set up; nothing uses `.psram_bss` yet.
unsafe fn zero_bss() -> bool {
    let (start, end) = (&raw const __spsram_bss as usize, &raw const __epsram_bss as usize);
    if start != BASE + BSS_AT || end < start || end > BASE + SIZE {
        return false;
    }
    // SAFETY: [start, end) is `.psram_bss`, inside the mapped PSRAM (checked above); the caller's.
    unsafe { core::ptr::write_bytes(start as *mut u8, 0, end - start) };
    true
}

const QMI: usize = 0x400D_0000;
const DIRECT_CSR: usize = QMI;
const DIRECT_TX: usize = QMI + 0x04;
const DIRECT_RX: usize = QMI + 0x08;
const M1_TIMING: usize = QMI + 0x20;
const M1_RFMT: usize = QMI + 0x24;
const M1_RCMD: usize = QMI + 0x28;
const M1_WFMT: usize = QMI + 0x2C;
const M1_WCMD: usize = QMI + 0x30;

const CSR_EN: u32 = 1 << 0;
const CSR_BUSY: u32 = 1 << 1;
const CSR_ASSERT_CS1N: u32 = 1 << 3;
const CSR_RXEMPTY: u32 = 1 << 16;
const CSR_CLKDIV_LSB: u32 = 22;
const TX_NOPUSH: u32 = 1 << 20;
const TX_OE: u32 = 1 << 19;
const TX_IWIDTH_QUAD: u32 = 2 << 16;

const XIP_CTRL: usize = 0x400C_8000;
const XIP_WRITABLE_M1: u32 = 1 << 11;

const IO_BANK0_GPIO47_CTRL: usize = 0x4002_8000 + 0x004 + 8 * 47;
const FUNC_XIP_CS1: u32 = 9;
const PADS_BANK0_GPIO47: usize = 0x4003_8000 + 0x04 + 4 * 47;
const PAD_ISO: u32 = 1 << 8;

/// What the chip said in SPI mode (read ID, 0x9F): manufacturer (0x0D for AP Memory) and "known good die" (0x5D).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id {
    pub manufacturer: u8,
    pub kgd: u8,
}

/// # Safety
/// `addr` is a QMI/XIP/IO register.
#[inline(always)]
unsafe fn wr(addr: usize, v: u32) {
    // SAFETY: the caller's.
    unsafe { write_volatile(addr as *mut u32, v) }
}

/// # Safety
/// As [`wr`].
#[inline(always)]
unsafe fn rd(addr: usize) -> u32 {
    // SAFETY: the caller's.
    unsafe { read_volatile(addr as *const u32) }
}

/// Spins until the QMI is idle; `false` if it never was (bounded: a wrong register must not hang the boot).
///
/// # Safety
/// The QMI is in direct mode.
#[inline(always)]
unsafe fn wait_idle() -> bool {
    let mut n = 0u32;
    // SAFETY: the caller's.
    while unsafe { rd(DIRECT_CSR) } & CSR_BUSY != 0 {
        n += 1;
        if n > 1_000_000 {
            return false;
        }
    }
    true
}

/// One byte out and one back, in direct mode with CS1 asserted; `None` if the QMI never answered.
///
/// # Safety
/// The QMI is in direct mode.
#[inline(always)]
unsafe fn xfer(b: u8) -> Option<u8> {
    // SAFETY: the caller's.
    unsafe {
        wr(DIRECT_TX, u32::from(b));
        if !wait_idle() {
            return None;
        }
        let mut n = 0u32;
        while rd(DIRECT_CSR) & CSR_RXEMPTY != 0 {
            n += 1;
            if n > 1_000_000 {
                return None;
            }
        }
        Some(rd(DIRECT_RX) as u8)
    }
}

/// The M1 timing word for clock `sys_hz`: at most 133 MHz (and 100 MHz without an extra RX delay); select at most
/// 8 µs (the chip's refresh); deselect at least 18 ns.
pub fn timing(sys_hz: u32) -> u32 {
    let max_hz = 133_000_000u32;
    let mut div = sys_hz.div_ceil(max_hz).max(1);
    if div == 1 && sys_hz > 100_000_000 {
        div = 2;
    }
    let mut rxdelay = div;
    if sys_hz / div > 100_000_000 {
        rxdelay += 1;
    }
    let period_fs = 1_000_000_000_000_000u64 / u64::from(sys_hz.max(1));
    let max_select = (125u64 * 1_000_000 / period_fs) as u32; // 8 µs in units of 64 clocks
    let min_deselect = ((18u64 * 1_000_000).div_ceil(period_fs) as u32).saturating_sub(div.div_ceil(2));
    (1 << 30) // cooldown 1
        | (2 << 28) // page break at 1024 bytes
        | ((max_select & 0x3F) << 17)
        | ((min_deselect & 0x1F) << 12)
        | ((rxdelay & 0x7) << 8)
        | (div & 0xFF)
}

/// Sets the PSRAM up for clock `sys_hz`, zeroes `.psram_bss` and returns its ID (`None` if nothing answered like an
/// AP Memory PSRAM, in which case it is left alone; [`ready`] then stays `false`).
///
/// # Safety
/// Call once, from core 0, before core 1 starts and before anything uses the PSRAM's addresses.
pub unsafe fn init(sys_hz: u32) -> Option<Id> {
    let t = timing(sys_hz);
    // The code that runs in direct mode is an overlay member (PLAN M8.26, pass 3): copied into SRAM now, before any
    // player claims the overlay; the claim ends before this returns. Refused only by a linker script mistake (or a
    // call outside core 0's thread mode): then the PSRAM is left alone, as when it doesn't answer.
    let Ok(_claim) = crate::overlay::claim(crate::overlay::Member::Psram) else {
        return None;
    };
    cortex_m::interrupt::disable();
    // SAFETY: interrupts are off and core 1 isn't running (the caller's), so nothing runs from flash meanwhile; the
    // member is loaded and claimed.
    let id = unsafe { crate::overlay::call::psram_init(t) };
    // SAFETY: interrupts were on before (start-up code runs with them on).
    unsafe { cortex_m::interrupt::enable() };
    // SAFETY: the PSRAM answered, and nothing uses `.psram_bss` before READY (the caller's: nothing uses the PSRAM).
    if id.is_some() && unsafe { zero_bss() } {
        READY.store(true, Ordering::Release);
    }
    id
}

/// The part that runs with the QMI in direct mode, when it can't serve flash: in SRAM, register writes only (no
/// calls into flash: no division, no closures, no panics).
///
/// # Safety
/// Interrupts off, core 1 not running.
#[inline(never)]
#[unsafe(link_section = ".ovl_psram.in_ram")]
pub(crate) unsafe fn init_in_ram(timing: u32) -> Option<Id> {
    // SAFETY: the registers are the QMI's, the XIP control and GPIO 47's (the caller keeps flash idle).
    unsafe {
        // GPIO 47 to the QMI's CS1, pad isolation off.
        wr(PADS_BANK0_GPIO47, rd(PADS_BANK0_GPIO47) & !PAD_ISO);
        wr(IO_BANK0_GPIO47_CTRL, FUNC_XIP_CS1);
        // Direct mode at sys/30 (≤ 10 MHz for the SPI commands); let a last XIP transfer's cooldown pass.
        wr(DIRECT_CSR, (30 << CSR_CLKDIV_LSB) | CSR_EN);
        let mut ok = wait_idle();
        // Leave quad mode in case an earlier boot entered it (0xF5 sent in quad), then drain its RX entry.
        wr(DIRECT_CSR, rd(DIRECT_CSR) | CSR_ASSERT_CS1N);
        wr(DIRECT_TX, TX_OE | TX_IWIDTH_QUAD | 0xF5);
        ok &= wait_idle();
        let _ = rd(DIRECT_RX);
        wr(DIRECT_CSR, rd(DIRECT_CSR) & !CSR_ASSERT_CS1N);
        // Reset enable, reset (SPI), then read the ID.
        for cmd in [0x66u32, 0x99] {
            wr(DIRECT_CSR, rd(DIRECT_CSR) | CSR_ASSERT_CS1N);
            wr(DIRECT_TX, TX_NOPUSH | cmd);
            ok &= wait_idle();
            wr(DIRECT_CSR, rd(DIRECT_CSR) & !CSR_ASSERT_CS1N);
        }
        for _ in 0..2000 {
            core::hint::spin_loop();
        }
        wr(DIRECT_CSR, rd(DIRECT_CSR) | CSR_ASSERT_CS1N);
        // 0x9F, three address bytes, then manufacturer and KGD.
        let mut manufacturer = 0u8;
        let mut kgd = 0u8;
        let mut i = 0;
        while i < 6 {
            let b = match xfer(if i == 0 { 0x9F } else { 0xFF }) {
                Some(b) => b,
                None => {
                    ok = false;
                    0
                }
            };
            if i == 4 {
                manufacturer = b;
            } else if i == 5 {
                kgd = b;
            }
            i += 1;
        }
        wr(DIRECT_CSR, rd(DIRECT_CSR) & !CSR_ASSERT_CS1N);
        if !ok || kgd != 0x5D {
            wr(DIRECT_CSR, rd(DIRECT_CSR) & !CSR_EN);
            return None;
        }
        // Quad mode (QPI enable, 0x35), then back to XIP.
        wr(DIRECT_CSR, rd(DIRECT_CSR) | CSR_ASSERT_CS1N);
        wr(DIRECT_TX, TX_NOPUSH | 0x35);
        let _ = wait_idle();
        wr(DIRECT_CSR, rd(DIRECT_CSR) & !(CSR_ASSERT_CS1N | CSR_EN));
        wr(M1_TIMING, timing);
        // Read: quad everywhere, 8-bit command, 6 dummy nibbles (24 bits); write: quad, no dummy.
        let quad = 2u32;
        let fmt = quad | (quad << 2) | (quad << 4) | (quad << 6) | (quad << 8) | (1 << 12);
        wr(M1_RFMT, fmt | (6 << 16));
        wr(M1_RCMD, 0xEB);
        wr(M1_WFMT, fmt);
        wr(M1_WCMD, 0x38);
        // Writes through the XIP window to CS1.
        wr(XIP_CTRL, rd(XIP_CTRL) | XIP_WRITABLE_M1);
        Some(Id { manufacturer, kgd })
    }
}

/// The PSRAM below `.psram_bss` as bytes, through the cache (for data core 0 loads and reads: a MIDI file).
///
/// # Safety
/// [`init`] returned `Some`; nothing else holds a reference into the PSRAM.
pub unsafe fn bytes() -> &'static mut [u8] {
    // SAFETY: the caller's; the window is SIZE bytes of mapped memory once `init` has run, `.psram_bss` above BSS_AT.
    unsafe { core::slice::from_raw_parts_mut(BASE as *mut u8, BSS_AT) }
}

/// The PSRAM below `.psram_bss` as bytes (uncached: what a test writes goes straight to the chip).
///
/// # Safety
/// [`init`] returned `Some`; nothing else holds a reference into the PSRAM.
pub unsafe fn bytes_uncached() -> &'static mut [u8] {
    // SAFETY: as `bytes`.
    unsafe { core::slice::from_raw_parts_mut(BASE_UNCACHED as *mut u8, BSS_AT) }
}

/// A word that depends on its address and a seed: a pattern for the memory test.
pub fn pattern(i: usize, seed: u32) -> u32 {
    let x = (i as u32).wrapping_mul(0x9E37_79B9) ^ seed;
    x ^ (x >> 15)
}

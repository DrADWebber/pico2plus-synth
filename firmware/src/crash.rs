// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Crashes made visible (PLAN M8.12): a stack limit on core 0, a crash record that survives the reset, a watchdog.
//!
//! - **Stack limits.** Core 0's MSPLIM sits [`GUARD`] bytes above the statics ([`limit_core0_stack`]); core 1's is set by
//!   embassy's `spawn_core1` at the bottom of its stack. Going past either raises a fault (STKOF) instead of silently
//!   overwriting the statics.
//! - **Faults and panics** ([`hard_fault`], [`record_panic`]) write a [`Record`] into `.uninit` RAM (not cleared at
//!   start-up, and kept by a watchdog reset) and reset the chip through the watchdog. The HardFault entry
//!   ([`install_hard_fault!`]) first moves to a small stack of its own, so a fault from an overflowed stack can still
//!   be recorded.
//! - **The watchdog** ([`start_watchdog`], [`WatchdogTick`]) is fed from an interrupt every [`TICK_MS`] only while
//!   core 1 renders blocks and core 0's thread mode is alive ([`alive`]: a task, and the SD card's transfers): a
//!   hang (deadlock, a loop in thread mode, an interrupt storm, a locked-up core) resets the board, and the boot
//!   records it as a watchdog crash.
//! - **At boot** [`boot`] checks the record; the firmware prints it (`crash`) and shows it on the screen.
//! - **Early crashes** (within [`EARLY_MS`] of boot) are counted in a watchdog scratch register, which survives
//!   every reset but power-on (and the boot ROM's own restarts). After [`EARLY_LIMIT`] in a row, [`boot`] doesn't
//!   start the firmware but restarts into the USB bootloader, so a firmware that crashes before USB comes up can
//!   still be replaced without pressing BOOT. Running [`EARLY_MS`] with the watchdog fed clears the count. From
//!   [`boot`] to [`start_watchdog`] the watchdog runs with its longest timeout, so a hang during start-up counts too.
//! - **An unrecognised board** (the `auto` image's USB-only mode, PLAN M10.6) has no core 1 to watch, but reaching
//!   it is a successful start: [`start_watchdog_core0_only`] ends the start-up watchdog and feeds the watchdog on
//!   core 0's heartbeat alone (and the USB guard). That path once never started the tick, so the
//!   start-up watchdog reset it every ~16.8 s and after [`EARLY_LIMIT`] of those the board sat in the USB
//!   bootloader instead of on its console. A real hang before either start still counts as an early crash.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

use embassy_rp::pac;
use synth_core::usb_guard;

/// Bytes between the end of the statics and core 0's stack limit: what's left below the limit when it trips.
pub const GUARD: usize = 256;
/// The watchdog's timeout (µs) and how often the tick feeds it.
pub const WATCHDOG_US: u32 = 3_000_000;
pub const TICK_MS: u32 = 50;
/// Core 1 must have rendered a block within this time (ms), and core 0's thread mode must have called [`alive`]
/// within [`CORE0_GRACE_MS`]: else the tick stops feeding and the watchdog resets the board [`WATCHDOG_US`] later.
/// Core 0's allowance covers its long blocking work (the composer at a track change, SoundFont planning).
pub const CORE1_GRACE_MS: u32 = 1_000;
pub const CORE0_GRACE_MS: u32 = 8_000;

/// A crash this soon after boot (ms) is an early crash; [`EARLY_LIMIT`] of them in a row start the USB bootloader.
pub const EARLY_MS: u32 = 15_000;
pub const EARLY_LIMIT: u32 = 3;
/// The watchdog's timeout from [`boot`] until [`start_watchdog`] (µs): its longest (24-bit counter).
const STARTUP_WATCHDOG_US: u32 = 0x00FF_FFFF;
/// `why` for a watchdog crash before the tick started (start-up hung).
const WHY_STARTUP: u32 = 4;
/// `why` bit for the USB guard ([`watch_usb`]); bits 4–6 hold its condition (`usb_guard::NO_ENUM` …), 8–15 the bus
/// resets since the board was last addressed.
const WHY_USB: u32 = 8;

/// The early-crash state in WATCHDOG SCRATCH0 (not used by the boot ROM, which uses 2–7 for its reboots; cleared
/// only at power-on). Bits 31–20 [`EARLY_TAG`] (else unset), 19–18 the `crash test early` mode, 15–8 how often
/// the bootloader was started for early crashes, 7–0 the early crashes in a row.
const EARLY_TAG: u32 = 0xEA7;

#[inline(always)]
fn early_word() -> u32 {
    let w = pac::WATCHDOG.scratch0().read();
    if w >> 20 == EARLY_TAG { w & 0x000F_FFFF } else { 0 }
}

#[inline(always)]
fn set_early_word(w: u32) {
    pac::WATCHDOG
        .scratch0()
        .write_value(EARLY_TAG << 20 | (w & 0x000F_FFFF));
}

/// One more early crash, if `uptime_ms` is early, and its summary in SCRATCH1 ([`Early::last`]): the record in
/// SRAM doesn't survive the USB bootloader. `detail`: a panic's line, a HardFault's code address, a watchdog's `why`.
#[inline(always)]
fn count_early(cause: Cause, uptime_ms: u32, detail: u32) {
    if uptime_ms < EARLY_MS {
        let w = early_word();
        set_early_word((w & !0xFF) | ((w & 0xFF) + 1).min(0xFF));
        let detail = if cause == Cause::HardFault {
            u32::from(detail >= 0x2000_0000) << 23 | (detail & 0x00FF_FFFF) >> 1
        } else {
            detail.min(0x00FF_FFFF)
        };
        let summary = (cause as u32) << 30 | (core_id() & 1) << 29 | (uptime_ms / 500).min(31) << 24 | detail;
        pac::WATCHDOG.scratch1().write_value(summary);
    }
}

/// The last early crash, from SCRATCH1 (see [`count_early`]).
#[derive(Clone, Copy, Debug)]
pub struct EarlySummary(u32);

impl core::fmt::Display for EarlySummary {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let w = self.0;
        let detail = w & 0x00FF_FFFF;
        write!(out, "core {} ", w >> 29 & 1)?;
        match w >> 30 {
            1 => write!(out, "panic at line {detail}")?,
            2 => {
                let base = if detail & (1 << 23) != 0 {
                    0x2000_0000
                } else {
                    0x1000_0000
                };
                write!(out, "HardFault near {:08x}", base | (detail & 0x007F_FFFF) << 1)?;
            }
            _ if detail == WHY_STARTUP => write!(out, "watchdog (start-up hung)")?,
            _ if detail & WHY_USB != 0 => write!(out, "watchdog (USB: {})", usb_guard::describe(detail >> 4 & 7))?,
            _ => write!(out, "watchdog (why {detail})")?,
        }
        let half_s = w >> 24 & 31;
        write!(out, ", {}.{} s after boot", half_s / 2, half_s % 2 * 5)
    }
}

/// The early-crash state: crashes in a row within [`EARLY_MS`] of boot, and how often [`boot`] started the USB
/// bootloader because of them (since power-on).
#[derive(Clone, Copy, Debug)]
pub struct Early {
    pub in_a_row: u32,
    pub bootloader: u32,
    /// The last early crash since power-on.
    pub last: Option<EarlySummary>,
}

/// See [`Early`].
pub fn early() -> Early {
    let w = early_word();
    Early {
        in_a_row: w & 0xFF,
        bootloader: w >> 8 & 0xFF,
        last: {
            let s = pac::WATCHDOG.scratch1().read();
            (w != 0 && s >> 30 != 0).then_some(EarlySummary(s))
        },
    }
}

/// `crash test early` modes: every start-up panics (1) or hangs (2) until the bootloader is started for it.
/// `crash test usb` (3): every start-up leaves the USB task idle, so a host's bus reset stays unhandled and the USB
/// guard trips (with a host only).
pub const EARLY_TEST_PANIC: u32 = 1;
pub const EARLY_TEST_HANG: u32 = 2;
pub const EARLY_TEST_USB: u32 = 3;

/// The `crash test early` mode (0: none).
pub fn early_test() -> u32 {
    early_word() >> 18 & 0b11
}

/// `crash clear`: the early-crash counts too.
pub fn clear_early() {
    set_early_word(early_word() & !0xFFFF);
    pac::WATCHDOG.scratch1().write_value(0);
}

/// `crash test early [hang]`: sets the mode, then restarts (not counted as a crash).
pub fn start_early_test(mode: u32) -> ! {
    set_early_word((early_word() & !(0b11 << 18)) | (mode & 0b11) << 18);
    disarm();
    reset()
}

const MAGIC: u32 = 0xC0A5_7ED0;
const FILE_MAX: usize = 48;
const MSG_MAX: usize = 96;
const VERSION_MAX: usize = 32;
const TRACE_MAX: usize = 8;

/// What a crash was.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Cause {
    None = 0,
    Panic = 1,
    HardFault = 2,
    Watchdog = 3,
}

/// The crash record, in `.uninit` RAM. Valid when `magic == MAGIC` and `magic_end == !MAGIC` (else garbage from
/// power-on, and [`boot`] starts a fresh one).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Record {
    magic: u32,
    /// Crashes since power-on.
    pub crashes: u32,
    /// The watchdog runs: a watchdog reset at boot is then a hang (cleared before deliberate restarts).
    armed: u32,
    /// A crash is recorded and not yet cleared (`crash clear`).
    pub present: u32,
    pub cause: u32,
    pub core: u32,
    /// Milliseconds since boot at the crash (for the watchdog: when it was last fed).
    pub uptime_ms: u32,
    /// HardFault: the stacked PC and LR (0 when the frame wasn't trustworthy: a stack overflow), the stack pointer
    /// and the fault status registers.
    pub pc: u32,
    pub lr: u32,
    pub sp: u32,
    pub cfsr: u32,
    pub hfsr: u32,
    pub mmfar: u32,
    pub bfar: u32,
    /// Panic: its location and message (truncated).
    pub line: u32,
    file_len: u32,
    file: [u8; FILE_MAX],
    msg_len: u32,
    msg: [u8; MSG_MAX],
    /// The firmware that crashed ([`crate::VERSION`]), and the one running (copied into `version` when a watchdog
    /// reset is found at boot).
    version: [u8; VERSION_MAX],
    running: [u8; VERSION_MAX],
    /// The watchdog tick: the last feed (ms since boot), and why it stopped feeding (bit 0: core 1 rendered no
    /// block for `CORE1_GRACE_MS`; bit 1: core 0's thread mode silent for `CORE0_GRACE_MS`).
    fed_ms: u32,
    starving: u32,
    /// A watchdog crash: `starving` when it happened (copied at boot; the new tick writes `starving` again).
    why: u32,
    /// The USB guard's trip: SIE_STATUS when it tripped (shown when `why` has [`WHY_USB`]).
    usb_sie: u32,
    /// HardFault: words above the stack pointer that look like return addresses (odd, in flash or SRAM code), the
    /// nearest first: a rough call stack where the frame is missing (a stack overflow). Zero-padded.
    pub trace: [u32; TRACE_MAX],
    magic_end: u32,
}

#[unsafe(link_section = ".uninit.crash_record")]
static mut RECORD: MaybeUninit<Record> = MaybeUninit::uninit();

fn rec() -> *mut Record {
    (&raw mut RECORD).cast()
}

/// Milliseconds since boot (TIMER0, 64-bit µs).
pub fn now_ms() -> u32 {
    let t = pac::TIMER0;
    loop {
        let hi = t.timerawh().read();
        let lo = t.timerawl().read();
        if t.timerawh().read() == hi {
            return ((u64::from(hi) << 32 | u64::from(lo)) / 1000) as u32;
        }
    }
}

/// 0 or 1.
pub fn core_id() -> u32 {
    pac::SIO.cpuid().read()
}

impl Record {
    fn cause(&self) -> Cause {
        match self.cause {
            1 => Cause::Panic,
            2 => Cause::HardFault,
            3 => Cause::Watchdog,
            _ => Cause::None,
        }
    }

    fn file(&self) -> &str {
        let n = (self.file_len as usize).min(FILE_MAX);
        core::str::from_utf8(&self.file[..n]).unwrap_or("?")
    }

    fn msg(&self) -> &str {
        let n = (self.msg_len as usize).min(MSG_MAX);
        match core::str::from_utf8(&self.msg[..n]) {
            Ok(s) => s,
            // Cut in the middle of a character: up to it.
            Err(e) => core::str::from_utf8(&self.msg[..e.valid_up_to()]).unwrap_or(""),
        }
    }
}

/// One line (no line end): `core 0 panic at src/main.rs:123: message, 12.3 s after boot`.
impl core::fmt::Display for Record {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let up = self.uptime_ms;
        match self.cause() {
            Cause::Panic => write!(
                out,
                "core {} panic at {}:{}: {}",
                self.core,
                self.file(),
                self.line,
                self.msg()
            )?,
            Cause::HardFault => {
                write!(out, "core {} HardFault", self.core)?;
                if self.cfsr & (1 << 20) != 0 {
                    write!(out, " (stack overflow)")?;
                }
                write!(
                    out,
                    ": pc {:08x} lr {:08x} sp {:08x} cfsr {:08x} hfsr {:08x}",
                    self.pc, self.lr, self.sp, self.cfsr, self.hfsr
                )?;
                // A jump into the players' code overlay where no (or another) member was loaded lands on `udf`
                // (PLAN M8.22).
                if crate::overlay::holds(self.pc).is_some() {
                    write!(out, " (in the players' code overlay)")?;
                }
                // The fault addresses, where valid (CFSR MMARVALID, BFARVALID).
                if self.cfsr & (1 << 7) != 0 {
                    write!(out, " mmfar {:08x}", self.mmfar)?;
                }
                if self.cfsr & (1 << 15) != 0 {
                    write!(out, " bfar {:08x}", self.bfar)?;
                }
                if self.trace[0] != 0 {
                    write!(out, ", stack")?;
                    for &w in self.trace.iter().take_while(|&&w| w != 0) {
                        write!(out, " {w:08x}")?;
                    }
                }
            }
            Cause::Watchdog => {
                write!(out, "watchdog (")?;
                match self.why {
                    0 => write!(out, "no interrupts: a fault loop, a lock-up or an interrupt storm")?,
                    1 => write!(out, "core 1 stopped rendering")?,
                    2 => write!(out, "core 0's thread mode stuck")?,
                    WHY_STARTUP => write!(out, "start-up hung before the watchdog tick started")?,
                    w if w & WHY_USB != 0 => write!(
                        out,
                        "USB: {}; sie_status {:08x}, {} bus resets since addressed",
                        usb_guard::describe(w >> 4 & 7),
                        self.usb_sie,
                        w >> 8 & 0xFF
                    )?,
                    _ => write!(out, "core 1 stopped and core 0's thread mode stuck")?,
                }
                write!(out, "), last fed")?;
            }
            Cause::None => return write!(out, "none"),
        }
        write!(out, ", {}.{} s after boot", up / 1000, up % 1000 / 100)?;
        let v = &self.version;
        let n = v.iter().position(|&b| b == 0).unwrap_or(VERSION_MAX);
        write!(out, " (firmware {})", core::str::from_utf8(&v[..n]).unwrap_or("?"))
    }
}

/// Core 0, first thing at start-up (before the watchdog starts): validates the record and turns a watchdog reset
/// while armed into a watchdog crash. After [`EARLY_LIMIT`] early crashes in a row it restarts into the USB
/// bootloader instead of returning. Else it starts the watchdog with its longest timeout (until [`start_watchdog`])
/// and returns the crash count since power-on and the record if a crash is present.
pub fn boot() -> (u32, Option<Record>) {
    let reason = pac::WATCHDOG.reason().read();
    // SAFETY: core 0 at start-up, core 1 not running, no interrupt touches the record yet; all-bit patterns are
    // valid for the record's integers and byte arrays, and the lengths are clamped where they are used.
    unsafe {
        let r = rec();
        let valid = (*r).magic == MAGIC && (*r).magic_end == !MAGIC;
        if !valid {
            core::ptr::write_bytes(r, 0, 1);
            (*r).magic = MAGIC;
            (*r).magic_end = !MAGIC;
        }
        // A watchdog timeout (not one forced by `reset`) while the firmware ran it: a hang. Not without a valid,
        // armed record: the boot ROM's own restarts (after a UF2 copy) also show as watchdog timeouts.
        if reason.timer() && valid && (*r).armed != 0 {
            (*r).crashes += 1;
            (*r).present = 1;
            (*r).cause = Cause::Watchdog as u32;
            (*r).core = 0;
            (*r).uptime_ms = (*r).fed_ms;
            (*r).version = (*r).running;
            (*r).why = (*r).starving;
            (*r).pc = 0;
            (*r).lr = 0;
            count_early(Cause::Watchdog, (*r).fed_ms, (*r).why);
        }
        (*r).armed = 0;
        let w = early_word();
        if w & 0xFF >= EARLY_LIMIT {
            // Crash-looping before anything could help: wait in the USB bootloader for a new firmware. The count
            // starts again and `crash test early` ends; how often this happened stays for `crash`.
            set_early_word(((w >> 8 & 0xFF) + 1).min(0xFF) << 8);
            pac::WATCHDOG.ctrl().modify(|c| c.set_enable(false));
            embassy_rp::rom_data::reset_to_usb_boot(0, 0);
            reset();
        }
        // The start-up watchdog: a hang before `start_watchdog` resets too (and counts as an early crash).
        (*r).fed_ms = 0;
        (*r).starving = WHY_STARTUP;
        stamp(&raw mut (*r).running);
        let rec = *r;
        arm_watchdog(STARTUP_WATCHDOG_US);
        (rec.crashes, (rec.present != 0).then_some(rec))
    }
}

/// Loads the watchdog with `us`, arms the record and enables it, resetting the processors too (see [`reset`]).
fn arm_watchdog(us: u32) {
    let w = pac::WATCHDOG;
    w.ctrl().modify(|c| c.set_enable(false));
    w.load().write_value(pac::watchdog::regs::Load(us));
    // SAFETY: a single word in the record.
    unsafe { (*rec()).armed = 1 };
    // What a timeout resets (see `reset`): the processors too.
    pac::PSM.wdsel().write_value(pac::psm::regs::Wdsel(WDSEL));
    w.ctrl().modify(|c| {
        c.set_pause_dbg0(true);
        c.set_pause_dbg1(true);
        c.set_pause_jtag(true);
        c.set_enable(true);
    });
}

/// The last crash, if not cleared, and the count since power-on.
pub fn last() -> (u32, Option<Record>) {
    // SAFETY: a copy; written by `boot` before anything reads it (racy only against a crash, which resets).
    let r = unsafe { *rec() };
    (r.crashes, (r.present != 0).then_some(r))
}

/// `crash clear`.
pub fn clear() {
    // SAFETY: a single word in the record (see `last`).
    unsafe { (*rec()).present = 0 };
}

/// Core 0, first thing in `main`: the stack limit [`GUARD`] bytes above the end of the statics (`__euninit`).
pub fn limit_core0_stack() {
    unsafe extern "C" {
        static __euninit: u8;
    }
    let limit = (&raw const __euninit as usize + GUARD).next_multiple_of(8);
    // SAFETY: the stack pointer is far above (the stack is at its top), so nothing faults now; from here on going
    // below the limit raises a fault (handled by `hard_fault`) instead of corrupting the statics.
    unsafe { cortex_m::register::msplim::write(limit as u32) };
}

/// `crash stack-limit N` (a diagnostic): core 0's stack limit `bytes` below its top, so the first path deeper than
/// that faults and its record shows where (`trace`). Back to normal at the next start. Never below the normal limit.
pub fn set_core0_stack_room(bytes: usize) {
    unsafe extern "C" {
        static __euninit: u8;
        static _stack_start: u8;
    }
    let low = (&raw const __euninit as usize + GUARD).next_multiple_of(8);
    let limit = (&raw const _stack_start as usize).saturating_sub(bytes) & !7;
    // SAFETY: if the stack is already below the new limit the next push faults, which is what was asked for.
    unsafe { cortex_m::register::msplim::write(limit.max(low) as u32) };
}

/// The lowest address core 0's stack may use.
pub fn core0_stack_limit() -> usize {
    cortex_m::register::msplim::read() as usize
}

/// What a watchdog reset resets. Bits: 0 PROC_COLD, 1 OTP, 2 ROSC, 3 XOSC, 4 RESETS, ... 10–19 SRAM0–9, 20 XIP,
/// 21 SIO, 22 ACCESSCTRL, 23 PROC0, 24 PROC1 (RP2350 datasheet, PSM): all but the oscillators and the SRAM.
/// (embassy's `Watchdog` writes the RP2040 mask, which leaves the processors out.)
const WDSEL: u32 = 0x01FF_FFFF & !(0b11 << 2) & !(0x3FF << 10);

/// Resets the chip through the watchdog (everything but the oscillators and the SRAM, which keeps the record).
pub fn reset() -> ! {
    core::sync::atomic::compiler_fence(Ordering::SeqCst);
    cortex_m::asm::dsb();
    pac::PSM.wdsel().write_value(pac::psm::regs::Wdsel(WDSEL));
    pac::WATCHDOG.ctrl().write(|w| w.set_trigger(true));
    loop {
        cortex_m::asm::nop();
    }
}

/// Before a deliberate restart (`b`): the watchdog off and disarmed, so the next boot isn't counted as a crash.
pub fn disarm() {
    pac::WATCHDOG.ctrl().modify(|w| w.set_enable(false));
    // SAFETY: a single word in the record.
    unsafe { (*rec()).armed = 0 };
}

/// Writes [`crate::VERSION`] (zero-padded, cut to fit) into a record field.
///
/// # Safety
/// `to` points into the record.
unsafe fn stamp(to: *mut [u8; VERSION_MAX]) {
    let v = crate::VERSION.as_bytes();
    let mut buf = [0u8; VERSION_MAX];
    let n = v.len().min(VERSION_MAX);
    buf[..n].copy_from_slice(&v[..n]);
    // SAFETY: see the function's contract.
    unsafe { to.write(buf) };
}

/// Byte writer into the record's message.
struct MsgWriter;

impl core::fmt::Write for MsgWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // SAFETY: only the crashing core writes the record now (interrupts off; see `record_panic`).
        unsafe {
            let r = rec();
            for &b in s.as_bytes() {
                let n = (*r).msg_len as usize;
                if n >= MSG_MAX {
                    return Err(core::fmt::Error);
                }
                (*r).msg[n] = b;
                (*r).msg_len += 1;
            }
        }
        Ok(())
    }
}

/// The panic handler's body (interrupts off on this core): record and reset.
pub fn record_panic(info: &core::panic::PanicInfo) -> ! {
    // SAFETY: the record was validated by `boot`; another core crashing at the same moment could interleave
    // writes, which only garbles the text (the lengths are clamped where read).
    unsafe {
        let r = rec();
        (*r).crashes += 1;
        (*r).present = 1;
        (*r).cause = Cause::Panic as u32;
        (*r).core = core_id();
        (*r).uptime_ms = now_ms();
        (*r).pc = 0;
        (*r).lr = 0;
        let (file, line) = info.location().map_or(("?", 0), |l| (l.file(), l.line()));
        count_early(Cause::Panic, (*r).uptime_ms, line);
        // The end of the path is the useful part.
        let file = file.as_bytes();
        let file = &file[file.len().saturating_sub(FILE_MAX)..];
        core::ptr::copy_nonoverlapping(file.as_ptr(), (&raw mut (*r).file).cast::<u8>(), file.len());
        (*r).file_len = file.len() as u32;
        (*r).line = line;
        (*r).msg_len = 0;
        stamp(&raw mut (*r).version);
    }
    let _ = write!(MsgWriter, "{}", info.message());
    reset()
}

/// The HardFault handler's body, on its own stack (see [`install_hard_fault!`]): `sp` is the stack pointer at entry
/// (the exception frame, if the fault was on the main stack), `exc_return` the LR at entry.
///
/// # Safety
/// Only from the HardFault entry.
#[unsafe(link_section = ".ram_text.crash_hard_fault")]
pub unsafe extern "C" fn hard_fault(sp: u32, exc_return: u32) -> ! {
    // SAFETY: SCB fault registers (read-only here); the record (see `record_panic`); the frame is read only when it
    // lies inside SRAM and the fault wasn't a stack overflow (whose frame may be missing).
    unsafe {
        let scb = &*cortex_m::peripheral::SCB::PTR;
        let cfsr = scb.cfsr.read();
        let frame = if exc_return & 0b100 != 0 {
            cortex_m::register::psp::read()
        } else {
            sp
        };
        let r = rec();
        (*r).crashes += 1;
        (*r).present = 1;
        (*r).cause = Cause::HardFault as u32;
        (*r).core = core_id();
        (*r).uptime_ms = now_ms();
        (*r).sp = frame;
        (*r).cfsr = cfsr;
        (*r).hfsr = scb.hfsr.read();
        (*r).mmfar = scb.mmfar.read();
        (*r).bfar = scb.bfar.read();
        stamp(&raw mut (*r).version);
        let stkof = cfsr & (1 << 20) != 0;
        if !stkof && (0x2000_0000..0x2008_2000 - 32).contains(&frame) && frame % 4 == 0 {
            let f = frame as *const u32;
            (*r).lr = f.add(5).read_volatile();
            (*r).pc = f.add(6).read_volatile();
        } else {
            (*r).lr = 0;
            (*r).pc = 0;
        }
        // Return addresses above the stack pointer (512 bytes, inside SRAM): Thumb addresses are odd.
        (*r).trace = [0; TRACE_MAX];
        let mut n = 0;
        let mut a = frame & !3;
        while n < TRACE_MAX && a < (frame & !3).saturating_add(512) && (0x2000_0000..0x2008_2000).contains(&a) {
            let w = (a as *const u32).read_volatile();
            let code = (0x1000_0000..0x1100_0000).contains(&w) || (0x2000_0000..0x2008_0000).contains(&w);
            if code && w & 1 == 1 {
                (*r).trace[n] = w;
                n += 1;
            }
            a += 4;
        }
        let at = if (*r).pc != 0 { (*r).pc } else { (*r).trace[0] };
        count_early(Cause::HardFault, (*r).uptime_ms, at);
    }
    reset()
}

/// The fault handler's stacks, 512 bytes per core (the faulting core's stack may be the problem).
#[unsafe(no_mangle)]
static mut CRASH_FAULT_STACKS: [[u64; 64]; 2] = [[0; 64]; 2];

/// Defines the `HardFault` vector (replacing cortex-m-rt's): lifts the stack limit, moves to this core's fault
/// stack and calls [`hard_fault`]. Invoke once, in the main firmware binary.
#[macro_export]
macro_rules! install_hard_fault {
    () => {
        core::arch::global_asm!(
            ".section .ram_text.crash_hard_fault_entry,\"ax\",%progbits",
            ".global HardFault",
            ".type HardFault,%function",
            ".thumb_func",
            "HardFault:",
            "    movs r2, #0",
            "    msr msplim, r2",
            "    mov r0, sp",
            "    mov r1, lr",
            // SIO CPUID: 0 or 1.
            "    ldr r2, =0xd0000000",
            "    ldr r2, [r2]",
            "    ldr r3, =CRASH_FAULT_STACKS",
            "    adds r2, r2, #1",
            "    lsls r2, r2, #9",
            "    add r3, r3, r2",
            "    mov sp, r3",
            "    b {handler}",
            ".ltorg",
            ".size HardFault, . - HardFault",
            handler = sym $crate::crash::hard_fault,
        );
    };
}

/// Core 0 thread mode is alive: called by a task every 100 ms and by long blocking work (the SD card's transfers).
pub fn alive() {
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
}

static HEARTBEAT: AtomicU32 = AtomicU32::new(0);
static CORE1_BLOCKS: AtomicPtr<AtomicU32> = AtomicPtr::new(core::ptr::null_mut());
/// The tick's own state (only it touches these): the last values seen and when they changed.
static SEEN: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// Set by [`start_watchdog_core0_only`]: the tick doesn't ask for core 1's blocks (it isn't running).
static NO_CORE1: AtomicBool = AtomicBool::new(false);

/// Starts the watchdog and its tick (TIMER0 alarm 2, interrupt TIMER0_IRQ_2 at P2: bind [`WatchdogTick`] to it).
/// `core1_blocks` must advance while core 1 renders. After `embassy_rp::init` (its time driver writes TIMER0's
/// interrupt enables), with core 1 started.
pub fn start_watchdog(core1_blocks: &'static AtomicU32) {
    use embassy_rp::interrupt::InterruptExt as _;
    CORE1_BLOCKS.store(core::ptr::from_ref(core1_blocks).cast_mut(), Ordering::Release);
    let now = now_ms();
    SEEN[0].store(core1_blocks.load(Ordering::Relaxed), Ordering::Relaxed);
    SEEN[1].store(now, Ordering::Relaxed);
    SEEN[2].store(HEARTBEAT.load(Ordering::Relaxed), Ordering::Relaxed);
    SEEN[3].store(now, Ordering::Relaxed);
    // SAFETY: a single word in the record.
    unsafe { stamp(&raw mut (*rec()).running) };
    arm_watchdog(WATCHDOG_US);
    let t = pac::TIMER0;
    t.inte().modify(|w| w.set_alarm(2, true));
    t.alarm(2).write_value(t.timerawl().read().wrapping_add(TICK_MS * 1000));
    embassy_rp::interrupt::TIMER0_IRQ_2.set_priority(embassy_rp::interrupt::Priority::P2);
    // SAFETY: the handler (WatchdogTick) only reads atomics and writes the watchdog, TIMER0's alarm 2 and the record.
    unsafe { embassy_rp::interrupt::TIMER0_IRQ_2.enable() };
}

/// The `auto` image on an unrecognised board (USB console only, no core 1): starting it is a successful start, so
/// this replaces the start-up watchdog with the normal one fed by the tick while core 0's thread mode calls
/// [`alive`] (within [`CORE0_GRACE_MS`]); core 1 isn't asked for. The board then stays on its console for good, and
/// after [`EARLY_MS`] fed the early-crash count clears as on a working board. Call it instead of [`start_watchdog`].
pub fn start_watchdog_core0_only() {
    static NONE: AtomicU32 = AtomicU32::new(0);
    NO_CORE1.store(true, Ordering::Relaxed);
    start_watchdog(&NONE);
}

/// Starts the USB guard (`synth_core::usb_guard`): after the USB driver is built (its pull-up is on from then).
/// The guard's conditions all need a host (a bus reset or a SETUP packet), so a board on a charger never trips.
pub fn watch_usb() {
    USB_WATCH.store(true, Ordering::Release);
}

/// The USB task handled a bus reset (`embassy_usb::Handler::reset`).
pub fn usb_reset() {
    USB_RESETS.fetch_add(1, Ordering::Relaxed);
}

/// The host addressed the board (`embassy_usb::Handler::addressed`).
pub fn usb_addressed() {
    USB_RESETS_AT_ADDRESS.store(USB_RESETS.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The host configured the board (`embassy_usb::Handler::configured`).
pub fn usb_configured(configured: bool) {
    if configured {
        USB_CONFIGURED_EVER.store(true, Ordering::Relaxed);
    }
}

static USB_WATCH: AtomicBool = AtomicBool::new(false);
static USB_RESETS: AtomicU32 = AtomicU32::new(0);
static USB_RESETS_AT_ADDRESS: AtomicU32 = AtomicU32::new(0);
static USB_CONFIGURED_EVER: AtomicBool = AtomicBool::new(false);
/// The guard's state: only the tick touches it.
static mut USB_GUARD: usb_guard::Guard = usb_guard::Guard::new();

/// The USB guard's step, from the tick: its `starving` bits ([`WHY_USB`] and the detail), 0 while USB is fine. On
/// the trip, SIE_STATUS goes into the record. In SRAM, like the tick (it runs whatever the flash is doing).
#[unsafe(link_section = ".ram_text.crash_usb_tick")]
fn usb_tick(now: u32) -> u32 {
    let usb = pac::USB;
    let sie = usb.sie_status().read();
    let resets = USB_RESETS
        .load(Ordering::Relaxed)
        .wrapping_sub(USB_RESETS_AT_ADDRESS.load(Ordering::Relaxed));
    let sample = usb_guard::Sample {
        now_ms: now,
        bus_reset: sie.bus_reset(),
        setup: sie.setup_rec(),
        address: usb.addr_endp().read().address(),
        resets_since_address: resets,
        configured_ever: USB_CONFIGURED_EVER.load(Ordering::Relaxed),
    };
    // SAFETY: only the tick (one interrupt, not re-entered) touches the guard.
    let guard = &raw mut USB_GUARD;
    let trip = unsafe { (*guard).step(&sample) };
    if trip == 0 {
        return 0;
    }
    // SAFETY: a single word in the record (see `last`).
    unsafe {
        let r = rec();
        if (*r).starving & WHY_USB == 0 {
            (*r).usb_sie = sie.0;
        }
    }
    WHY_USB | (trip & 7) << 4 | resets.min(0xFF) << 8
}

/// The watchdog's feeder (see the module docs). In SRAM (memory.x: `.text.TIMER0_IRQ_2`).
pub struct WatchdogTick;

impl embassy_rp::interrupt::typelevel::Handler<embassy_rp::interrupt::typelevel::TIMER0_IRQ_2> for WatchdogTick {
    unsafe fn on_interrupt() {
        let t = pac::TIMER0;
        t.intr().write(|w| w.set_alarm(2, true));
        t.alarm(2).write_value(t.timerawl().read().wrapping_add(TICK_MS * 1000));
        let now = now_ms();
        let blocks = CORE1_BLOCKS.load(Ordering::Acquire);
        if blocks.is_null() {
            return;
        }
        // SAFETY: set from a `&'static AtomicU32` in `start_watchdog`.
        let blocks = unsafe { &*blocks }.load(Ordering::Relaxed);
        let beat = HEARTBEAT.load(Ordering::Relaxed);
        let since = |i: usize, v: u32| {
            if SEEN[i].load(Ordering::Relaxed) != v {
                SEEN[i].store(v, Ordering::Relaxed);
                SEEN[i + 1].store(now, Ordering::Relaxed);
            }
            now.wrapping_sub(SEEN[i + 1].load(Ordering::Relaxed))
        };
        let core1_stuck = since(0, blocks) > CORE1_GRACE_MS && !NO_CORE1.load(Ordering::Relaxed);
        let mut starving = u32::from(core1_stuck) | u32::from(since(2, beat) > CORE0_GRACE_MS) << 1;
        if USB_WATCH.load(Ordering::Relaxed) {
            starving |= usb_tick(now);
        }
        // SAFETY: two words in the record (see `last`).
        unsafe {
            (*rec()).starving = starving;
            if starving == 0 {
                (*rec()).fed_ms = now;
            }
        }
        if starving == 0 {
            pac::WATCHDOG.load().write_value(pac::watchdog::regs::Load(WATCHDOG_US));
            // Healthy for `EARLY_MS`: the early crashes in a row end.
            if now >= EARLY_MS {
                let w = early_word();
                if w & 0xFF != 0 {
                    set_early_word(w & !0xFF);
                }
            }
        }
    }
}

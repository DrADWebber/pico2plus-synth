// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The patch store's flash (PLAN M6.3, SPEC §9.3, §3.6; REQ PAT-3, PAT-6, PAT-8): `storage::slots::Flash` for the
//! board's 16 MiB QSPI chip, whose last 2 MiB hold the user patches, multis and the power-up record
//! (`storage::library`). The slot logic (two copies per sector, CRC, sequence numbers) is synth-core's, tested on
//! the PC; this file only erases and programs, without stopping the audio.
//!
//! Erasing or programming takes the QSPI interface away from XIP for up to a few hundred milliseconds, and the
//! PSRAM (chip select 1) shares it. While that happens nothing may read flash or PSRAM, on either core:
//!
//! - **Core 1** renders the audio from SRAM: on [`REQUEST`] it leaves its executor for `flash_hold` (app/audio.rs, in
//!   `.ram_text`), with its interrupts off and wavetable copies held (`Synth::set_table_hold`), and says so in
//!   [`HOLDING`]. There it renders ahead into a wavetable slot the synth lends (`Synth::lend_table`, 32 KB = 170 ms)
//!   while it drives the I2S DMA by register writes. Before each operation core 0 asks for enough audio ahead
//!   ([`OP_WANT`]: 64 ms before an erase, which takes ~45 ms); once core 1 has it, it renders nothing and only feeds
//!   the DMA from SRAM ([`OP_READY`]) until the operation is over. Its voice code reads tables in flash (the
//!   parameter index, switch tables, libm's), so it must not run while XIP is off: a miss there hung core 1 (the
//!   watchdog reset the board in the first tests). Core 0 asks only once `Synth::table_loading` is false (a table
//!   being copied reads flash every block), published by core 1 in [`TABLES_LOADING`].
//! - **Core 0** runs each erase or 256-byte program in [`op_in_ram`] (SRAM) with every interrupt masked except the
//!   two whose handlers are in SRAM and read nothing from flash (memory.x; checked in the ELF): the display
//!   (`DMA_IRQ_1`) and the watchdog's feeder (`TIMER0_IRQ_2`), through a copy of the vector table on the stack
//!   (VTOR moved for the operation: flash reads return garbage while XIP is off, and one such vector fetch
//!   crashed the board). Core 0's share of the voices (its
//!   doorbell, D-16) is masked too: core 1 isn't rendering then, and that voice code reads flash (a miss in an
//!   interrupt over the ROM routine that turned XIP off never finishes: a deadlock, also seen on the board).
//! - **The XIP cache** holds PSRAM writes (write-back): they are committed first (clean, as the Pico SDK does;
//!   with RP2350-E11 that also empties the cache). Afterwards the boot ROM's flush invalidates it (the new flash
//!   contents are read), the XIP set-up code the boot ROM left in boot RAM puts the flash back in its fast read
//!   mode, and the PSRAM's QMI window (M1), which the ROM resets, is restored, with its write enable in XIP_CTRL.
//! - The players' code overlay is never copied while flash is written ([`crate::overlay::flash_lock`]).
//!
//! The pieces between operations (reading the newest copy, the CRC) run normally, so [`session`] holds core 1 in
//! its loop for the whole save (a few hundred milliseconds): incoming events wait in their queue meanwhile. While
//! core 1 renders ahead the audio is that much later than the events that reach it afterwards.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_time::{Duration, Instant, Timer};
use synth_core::storage::library::{STORAGE_BASE, STORAGE_END};
use synth_core::storage::slots::{Flash, FlashError, SECTOR};

/// Core 0 → core 1: go to the flash-safe loop (`flash_hold`) and stay there until this is cleared.
pub static REQUEST: AtomicBool = AtomicBool::new(false);
/// Core 1 → core 0: in the flash-safe loop (SRAM code only, interrupts off, tables held).
pub static HOLDING: AtomicBool = AtomicBool::new(false);
/// Core 1: audio buffers sent from the flash-safe loop.
pub static HOLD_BUFFERS: AtomicU32 = AtomicU32::new(0);
/// Core 1: buffers of the flash-safe loop that were late (the codec ran dry: an underrun while flash was written).
pub static HOLD_LATE: AtomicU32 = AtomicU32::new(0);
/// Core 0 → core 1: the next flash operation needs this many audio frames rendered ahead (0: none wanted; core 1
/// rounds it up to whole buffers).
pub static OP_WANT: AtomicU32 = AtomicU32::new(0);
/// Core 1 → core 0: it has them and renders nothing until `OP_WANT` is 0 again (it only feeds the I2S DMA from
/// SRAM: nothing on core 1 reads flash).
pub static OP_READY: AtomicBool = AtomicBool::new(false);
/// Core 0 → core 1: memory core 1 may use for its audio ahead when the synth has no wavetable slot to lend (the
/// players' overlay region, `overlay::lend_region`): address and length in bytes (0: none). Set for a session.
pub static SPARE_AT: AtomicU32 = AtomicU32::new(0);
pub static SPARE_LEN: AtomicU32 = AtomicU32::new(0);
/// Core 1 → core 0: no wavetable slot could be lent for the audio rendered ahead (every slot holds a table a part
/// uses), so nothing can be written now.
pub static NO_RING: AtomicBool = AtomicBool::new(false);
/// Core 1: `Synth::table_loading` after its last buffer.
pub static TABLES_LOADING: AtomicBool = AtomicBool::new(false);
/// A session has ended (set here, cleared by the USB keyboard's silence watch): its erases may have held the USB
/// bus's keep-alive long enough for the hub to suspend the keyboard (`Silence::flash_ended`, PLAN M8.26).
pub static ENDED: AtomicBool = AtomicBool::new(false);

/// Saves (sessions that wrote), failures, and the last and longest session (µs), for `multi list`.
pub static SAVES: AtomicU32 = AtomicU32::new(0);
pub static FAILURES: AtomicU32 = AtomicU32::new(0);
pub static LAST_US: AtomicU32 = AtomicU32::new(0);
pub static MAX_US: AtomicU32 = AtomicU32::new(0);
/// Erases and page programs since start-up, and the longest single operation with interrupts masked (µs).
pub static ERASES: AtomicU32 = AtomicU32::new(0);
pub static PAGES: AtomicU32 = AtomicU32::new(0);
pub static OP_MAX_US: AtomicU32 = AtomicU32::new(0);

const FLASH_SIZE: u32 = 16 * 1024 * 1024;
/// Audio frames core 1 renders ahead of an erase (typically 45 ms on the board; 64 ms) and of a page (5.3 ms), in
/// frames so they don't depend on the DMA buffers' size (`BLOCKS` in app/audio.rs).
const ERASE_AHEAD: u32 = 3_072;
const PROGRAM_AHEAD: u32 = 256;
const XIP_BASE: usize = 0x1000_0000;
const PAGE: usize = 256;

// The store is the last 2 MiB (memory.x: FLASH and the overlays' bytes end at 14 MiB).
const _: () = assert!(STORAGE_BASE == 14 * 1024 * 1024 && STORAGE_END <= FLASH_SIZE);
const _: () = assert!(SECTOR.is_multiple_of(PAGE));

/// Why a session didn't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    /// The players' overlay was being copied for too long.
    Overlay,
    /// A wavetable was still being copied from flash.
    TableLoading,
    /// Core 1 didn't enter its flash-safe loop.
    Core1,
    /// Every wavetable slot holds a table a part uses: no room for the audio rendered ahead.
    NoRoom,
}

/// The QSPI flash. Reads work any time; erase and program only inside [`session`] (else they fail).
pub struct QspiFlash(());

impl QspiFlash {
    /// A reader (erase and program fail outside [`session`]).
    pub const fn reader() -> Self {
        QspiFlash(())
    }
}

/// `f` with flash bytes `[addr, addr + len)` read in place through XIP (an empty slice if they aren't all in the
/// 16 MiB): the settings' JSON is parsed where it is (PLAN M10.3), no copy. Nothing writes flash while `f` runs:
/// writes happen only inside [`session`]'s synchronous closure, on this core's thread mode, as `f` does.
pub fn with_mapped<R>(addr: u32, len: usize, f: impl FnOnce(&[u8]) -> R) -> R {
    let inside = (addr as usize)
        .checked_add(len)
        .is_some_and(|end| end <= FLASH_SIZE as usize);
    if !inside || len == 0 {
        return f(&[]);
    }
    // SAFETY: inside the 16 MiB XIP window (checked above), read-only, and the flash isn't written while the slice
    // lives (above).
    f(unsafe { core::slice::from_raw_parts((XIP_BASE + addr as usize) as *const u8, len) })
}

/// `[addr, addr + len)` lies in the store (never the firmware or the overlays).
fn in_store(addr: u32, len: usize) -> bool {
    addr >= STORAGE_BASE
        && (addr as usize)
            .checked_add(len)
            .is_some_and(|end| end <= STORAGE_END as usize)
}

impl Flash for QspiFlash {
    fn read(&self, addr: u32, buf: &mut [u8]) {
        if (addr as usize).saturating_add(buf.len()) > FLASH_SIZE as usize {
            buf.fill(0xFF);
            return;
        }
        // SAFETY: inside the 16 MiB XIP window (checked above), read-only; never called while flash is written
        // (only `op` writes, synchronously, in the caller's own thread).
        unsafe { core::ptr::copy_nonoverlapping((XIP_BASE + addr as usize) as *const u8, buf.as_mut_ptr(), buf.len()) };
    }

    fn erase_sector(&mut self, addr: u32) -> Result<(), FlashError> {
        if !in_store(addr, SECTOR) || !(addr as usize).is_multiple_of(SECTOR) {
            return Err(FlashError::Failed);
        }
        op(addr, None)?;
        ERASES.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn program(&mut self, addr: u32, data: &[u8]) -> Result<(), FlashError> {
        if !in_store(addr, data.len()) {
            return Err(FlashError::Failed);
        }
        // Page by page through an SRAM buffer: `data` may be in the PSRAM, which can't be read meanwhile. Bytes
        // outside `data` are 0xFF (programming leaves them as they are).
        let mut at = addr as usize & !(PAGE - 1);
        let end = addr as usize + data.len();
        while at < end {
            let mut page = [0xFFu8; PAGE];
            for (i, b) in page.iter_mut().enumerate() {
                if let Some(&d) = (at + i).checked_sub(addr as usize).and_then(|k| data.get(k)) {
                    *b = d;
                }
            }
            op(at as u32, Some(&page))?;
            PAGES.fetch_add(1, Ordering::Relaxed);
            at += PAGE;
        }
        Ok(())
    }
}

/// Runs `f` (which may erase and program through its [`QspiFlash`]) with core 1 in its flash-safe loop and the
/// overlay locked. Core 0's thread mode only (the console task). Waits up to ~2 s for the overlay and a wavetable
/// load to finish.
pub async fn session<R>(f: impl FnOnce(&mut QspiFlash) -> R) -> Result<R, Busy> {
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_millis(2000);
    while !crate::overlay::flash_lock() {
        if Instant::now() > deadline {
            FAILURES.fetch_add(1, Ordering::Relaxed);
            return Err(Busy::Overlay);
        }
        Timer::after_millis(1).await;
    }
    let r = held(f, deadline).await;
    crate::overlay::flash_unlock();
    ENDED.store(true, Ordering::Relaxed);
    match r {
        Ok(_) => {
            let us = t0.elapsed().as_micros() as u32;
            SAVES.fetch_add(1, Ordering::Relaxed);
            LAST_US.store(us, Ordering::Relaxed);
            MAX_US.fetch_max(us, Ordering::Relaxed);
        }
        Err(_) => {
            FAILURES.fetch_add(1, Ordering::Relaxed);
        }
    }
    r
}

/// [`session`] with the overlay locked.
async fn held<R>(f: impl FnOnce(&mut QspiFlash) -> R, deadline: Instant) -> Result<R, Busy> {
    // PLAN M6.3: no write while core 1 copies a wavetable from flash (it would wait for the flash, a whole erase).
    while TABLES_LOADING.load(Ordering::Acquire) {
        if Instant::now() > deadline {
            return Err(Busy::TableLoading);
        }
        Timer::after_millis(1).await;
    }
    NO_RING.store(false, Ordering::Release);
    let (at, len) = crate::overlay::lend_region().unwrap_or((0, 0));
    SPARE_AT.store(at as u32, Ordering::Relaxed);
    SPARE_LEN.store(len as u32, Ordering::Release);
    REQUEST.store(true, Ordering::Release);
    let asked = Instant::now();
    while !HOLDING.load(Ordering::Acquire) {
        let no_room = NO_RING.load(Ordering::Acquire);
        if no_room || asked.elapsed() > Duration::from_millis(200) {
            REQUEST.store(false, Ordering::Release);
            return Err(if no_room { Busy::NoRoom } else { Busy::Core1 });
        }
        Timer::after_micros(200).await;
    }
    let r = f(&mut QspiFlash(()));
    REQUEST.store(false, Ordering::Release);
    // Core 1 plays out what it rendered ahead (up to 170 ms), then leaves.
    let left = Instant::now();
    while HOLDING.load(Ordering::Acquire) && left.elapsed() < Duration::from_millis(500) {
        Timer::after_micros(500).await;
    }
    SPARE_LEN.store(0, Ordering::Release);
    Ok(r)
}

/// The boot ROM's flash functions (looked up from flash code, called from SRAM).
struct Rom {
    connect: unsafe extern "C" fn(),
    exit_xip: unsafe extern "C" fn(),
    erase: unsafe extern "C" fn(u32, usize, u32, u8),
    program: unsafe extern "C" fn(u32, *const u8, usize),
    flush: unsafe extern "C" fn(),
}

/// Interrupts left on while flash is written: their handlers are in SRAM (memory.x).
fn keep_mask() -> [u32; 2] {
    use cortex_m::interrupt::InterruptNumber;
    use embassy_rp::pac::Interrupt;
    let mut m = [0u32; 2];
    for irq in [Interrupt::DMA_IRQ_1, Interrupt::TIMER0_IRQ_2] {
        let n = usize::from(irq.number());
        if let Some(w) = m.get_mut(n / 32) {
            *w |= 1 << (n % 32);
        }
    }
    m
}

/// One erase (`page` none: the 4 KB sector at `addr`) or one 256-byte program.
fn op(addr: u32, page: Option<&[u8; PAGE]>) -> Result<(), FlashError> {
    if !HOLDING.load(Ordering::Acquire) || crate::crash::core_id() != 0 {
        return Err(FlashError::Failed);
    }
    let rom = Rom {
        connect: embassy_rp::rom_data::connect_internal_flash::ptr(),
        exit_xip: embassy_rp::rom_data::flash_exit_xip::ptr(),
        erase: embassy_rp::rom_data::flash_range_erase::ptr(),
        program: embassy_rp::rom_data::flash_range_program::ptr(),
        flush: embassy_rp::rom_data::flash_flush_cache::ptr(),
    };
    // One buffer on the stack for the vector table's copy (below) at the first 512-byte boundary in it, as VTOR needs,
    // and the XIP set-up code beside it, before or after (PLAN M8.26: an aligned table of its own made this frame
    // ~1.5 KB, its padding included). `vec_at` is at most 127 words in, so either side has room for the 64 words.
    let mut ram = [0u32; RAM_WORDS];
    let vec_at = (VECTOR_ALIGN - (ram.as_ptr() as usize % VECTOR_ALIGN)) % VECTOR_ALIGN / 4;
    let setup_at = if vec_at >= SETUP_WORDS {
        0
    } else {
        vec_at + VECTOR_WORDS
    };
    // The XIP set-up code the boot ROM left in boot RAM (256 bytes), copied to the stack to be called from there
    // (as embassy-rp and the Pico SDK do).
    let Some(setup) = ram.get_mut(setup_at..setup_at + SETUP_WORDS) else {
        return Err(FlashError::Failed);
    };
    // SAFETY: boot RAM is 1 KB of plain memory at 0x400e0000; reading it has no side effects.
    unsafe { core::ptr::copy_nonoverlapping(BOOTRAM as *const u32, setup.as_mut_ptr(), SETUP_WORDS) };
    // No DMA may be reading flash (none does today; bounded wait, as embassy-rp's `in_ram`).
    for ch in 0..16 {
        let base = DMA_BASE + ch * 0x40;
        let mut n = 0u32;
        // SAFETY: DMA channel registers (RP2350 datasheet §12.6): READ_ADDR at +0, CTRL_TRIG at +0xc; reads only.
        while unsafe { rd(base) } < 0x2000_0000 && unsafe { rd(base + 0xc) } & (1 << 26) != 0 && n < 1_000_000 {
            n += 1;
        }
    }
    // Core 1 renders ahead, then stops touching anything but SRAM (an erase takes ~45 ms, a page under 1 ms).
    OP_WANT.store(
        if page.is_none() { ERASE_AHEAD } else { PROGRAM_AHEAD },
        Ordering::Release,
    );
    let asked = Instant::now();
    while !OP_READY.load(Ordering::Acquire) {
        if asked.elapsed() > Duration::from_millis(1500) {
            // Too busy to get ahead (core 1 over 100 %): take what there is (the audio may then run dry).
            OP_WANT.store(1, Ordering::Release);
        }
        if asked.elapsed() > Duration::from_millis(1600) {
            OP_WANT.store(0, Ordering::Release);
            return Err(FlashError::Failed);
        }
    }
    // The vector table in SRAM meanwhile: the flash's can't be read while XIP is off (a read returned garbage and
    // the interrupt jumped there: a HardFault at a random address in a board test).
    let Some(vectors) = ram.get_mut(vec_at..vec_at + VECTOR_WORDS) else {
        return Err(FlashError::Failed);
    };
    // SAFETY: the vector table is VECTOR_WORDS words at the start of flash (XIP is on here).
    unsafe { core::ptr::copy_nonoverlapping(XIP_BASE as *const u32, vectors.as_mut_ptr(), VECTOR_WORDS) };
    let vectors = vectors.as_ptr() as u32;
    let Some(Ok(setup)) = ram
        .get(setup_at..setup_at + SETUP_WORDS)
        .map(<&[u32; SETUP_WORDS]>::try_from)
    else {
        return Err(FlashError::Failed);
    };
    let t = Instant::now();
    let data = page.map_or(core::ptr::null(), |p| p.as_ptr());
    // SAFETY: core 1 is in its flash-safe loop (HOLDING) and stays there until REQUEST is cleared, which only this
    // thread does after the session; no other code of core 0 runs meanwhile except the SRAM interrupts kept by
    // the mask; `addr` is a sector (erase) or page (program) inside the store; `data` is a 256-byte SRAM buffer.
    unsafe {
        let old = rd(SCB_VTOR);
        wr(SCB_VTOR, vectors);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        op_in_ram(&rom, setup, addr, data, keep_mask());
        wr(SCB_VTOR, old);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
    }
    OP_MAX_US.fetch_max(t.elapsed().as_micros() as u32, Ordering::Relaxed);
    OP_WANT.store(0, Ordering::Release);
    // Core 1 renders again; wait until it has seen that, so the next operation's READY is a new one.
    let done = Instant::now();
    while OP_READY.load(Ordering::Acquire) && done.elapsed() < Duration::from_millis(100) {
        core::hint::spin_loop();
    }
    Ok(())
}

const BOOTRAM: usize = 0x400e_0000;
const DMA_BASE: usize = 0x5000_0000;
const NVIC_ISER: usize = 0xE000_E100;
const NVIC_ICER: usize = 0xE000_E180;
const QMI: usize = 0x400D_0000;
const QMI_M0_TIMING: usize = QMI + 0x0C;
const QMI_M1: usize = QMI + 0x20;
const XIP_CTRL: usize = 0x400C_8000;
const PADS_QSPI: usize = 0x4004_0000;
/// Cache maintenance: a byte write at XIP_MAINTENANCE + offset + op. Clean by set/way (op 1) over the last 16 KB
/// of the 64 MB cached window's offsets (outside the QMI's range: the RP2350-E11 workaround, Pico SDK
/// `xip_cache_clean_all`).
const XIP_MAINTENANCE: usize = 0x1800_0000;
const XIP_SPAN: usize = 0x0400_0000;
const XIP_CACHE: usize = 16 * 1024;
const CLEAN_BY_SET_WAY: usize = 1;
/// The vector table (`.vector_table` in the ELF: 0x114 bytes).
const VECTOR_WORDS: usize = 69;
const SCB_VTOR: usize = 0xE000_ED08;

/// VTOR needs the vector table aligned to the power of two above its size; the XIP set-up code's words; `op`'s buffer
/// for both (the table at a boundary, the code beside it).
const VECTOR_ALIGN: usize = 512;
const SETUP_WORDS: usize = 64;
const RAM_WORDS: usize = VECTOR_WORDS + VECTOR_ALIGN / 4 - 1;
const _: () = assert!(VECTOR_WORDS * 4 <= VECTOR_ALIGN && VECTOR_ALIGN / 4 > SETUP_WORDS);

/// # Safety
/// A device register address.
#[inline(always)]
unsafe fn rd(addr: usize) -> u32 {
    // SAFETY: the caller's.
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}

/// # Safety
/// A device register address.
#[inline(always)]
unsafe fn wr(addr: usize, v: u32) {
    // SAFETY: the caller's.
    unsafe { core::ptr::write_volatile(addr as *mut u32, v) }
}

/// The part that runs with XIP off: SRAM code, register accesses and calls into the boot ROM only (no calls into
/// flash: no panics, no bounds checks, no division, nothing out of line).
///
/// # Safety
/// See [`op`]'s call.
#[inline(never)]
#[unsafe(link_section = ".ram_text.flash_op")]
unsafe fn op_in_ram(rom: &Rom, setup: &[u32; 64], addr: u32, data: *const u8, keep: [u32; 2]) {
    // SAFETY: the registers are the NVIC's, the cache maintenance window, the QMI's, XIP_CTRL, the QSPI pads and
    // the DWT's; the ROM functions are called as the Pico SDK does (connect, exit XIP, erase/program, flush, XIP
    // set-up); the caller holds core 1 in SRAM.
    unsafe {
        // 1. Only the SRAM interrupts from here on.
        let enabled = [rd(NVIC_ISER), rd(NVIC_ISER + 4)];
        wr(NVIC_ICER, enabled[0] & !keep[0]);
        wr(NVIC_ICER + 4, enabled[1] & !keep[1]);
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        // 2. Commit the PSRAM's writes waiting in the cache (the flush below would drop them).
        let mut off = XIP_SPAN - XIP_CACHE;
        while off < XIP_SPAN {
            core::ptr::write_volatile((XIP_MAINTENANCE + off + CLEAN_BY_SET_WAY) as *mut u8, 0);
            off += 8;
        }
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        // 3. What the ROM changes: the PSRAM's window (M1), the flash's clock, XIP_CTRL, the QSPI pads.
        let m0_timing = rd(QMI_M0_TIMING);
        let m1 = [
            rd(QMI_M1),
            rd(QMI_M1 + 4),
            rd(QMI_M1 + 8),
            rd(QMI_M1 + 12),
            rd(QMI_M1 + 16),
        ];
        let xip_ctrl = rd(XIP_CTRL);
        let pads = [
            rd(PADS_QSPI),
            rd(PADS_QSPI + 4),
            rd(PADS_QSPI + 8),
            rd(PADS_QSPI + 12),
            rd(PADS_QSPI + 16),
            rd(PADS_QSPI + 20),
            rd(PADS_QSPI + 24),
        ];
        // 4. The write.
        (rom.connect)();
        (rom.exit_xip)();
        if data.is_null() {
            (rom.erase)(addr, SECTOR, 1 << 16, 0xD8);
        } else {
            (rom.program)(addr, data, PAGE);
        }
        (rom.flush)();
        let setup_fn: unsafe extern "C" fn() = core::mem::transmute((setup.as_ptr() as usize + 1) as *const ());
        setup_fn();
        // 5. Back as it was.
        wr(QMI_M0_TIMING, m0_timing);
        wr(QMI_M1, m1[0]);
        wr(QMI_M1 + 4, m1[1]);
        wr(QMI_M1 + 8, m1[2]);
        wr(QMI_M1 + 12, m1[3]);
        wr(QMI_M1 + 16, m1[4]);
        wr(XIP_CTRL, xip_ctrl);
        let mut p = 0;
        while p < pads.len() {
            wr(PADS_QSPI + 4 * p, pads[p]);
            p += 1;
        }
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        // 6. Every interrupt that was on.
        wr(NVIC_ISER, enabled[0]);
        wr(NVIC_ISER + 4, enabled[1]);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file players' code overlay (PLAN M8.22, DECISIONS D-26, `memory.x`; idea from fruitjam-emu's D-13).
//!
//! The players on core 0 (the SoundFont synth, the SID synth, the C64 tune player, the MP3 player, the trackers)
//! never run at the same time. Their hot code is linked to run at one SRAM address, each player's [`Member`] with
//! its bytes in flash, and [`claim`] copies the next player's member in between players. Rules:
//!
//! - **Only between players.** A member is replaced only while no [`Claim`] is held: the previous player has
//!   returned from its last call into the overlay (its task waits in resident code: `midi_file_task` for its next
//!   `PlayCmd`, the SD task for its next command), so no frame of member code is on any stack.
//! - **Core 0, thread mode, never while flash is written.** [`claim`] refuses in an interrupt, on core 1, and while
//!   [`flash_lock`] is held (M6.3's flash writes stop XIP, where the bytes come from).
//! - **Entry points only.** Resident code (tasks, interrupts, core 1) calls a member only through the functions in
//!   [`entry`] (`#[inline(never)]`, in the member's `.ovl_<member>.*` sections), each behind a [`check`] of the
//!   loaded member, so a call into a member that isn't loaded panics (a crash record with this file's line). The
//!   rest of the region past the loaded member is filled with `udf` instructions: a stray jump there faults (a
//!   HardFault record whose pc is in the overlay; `crash` names it). `dev/check-overlays.sh` proves from the linked
//!   ELF that nothing outside a member calls into it except through these entry points.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

/// One player's code in the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Member {
    /// The SoundFont synth's block (`Sf2Synth::render_fx` with `control` and `samples`).
    Sf2 = 1,
    /// The SID synth's block (`SidSynth::render`, the chips' sample loop inlined): `sid gen`, `sid live`, `sid midi`.
    Sid = 2,
    /// A C64 tune's block (`SidPlayer::render`: the 6502's frames and the chip).
    C64 = 3,
    /// An MP3's block: the resampler's loop (the decoder itself, ~35 KB, is too big for the region and stays in
    /// flash).
    Mp3 = 4,
    /// A ProTracker module's block.
    Mod = 5,
    /// A Scream Tracker 3 module's block.
    S3m = 6,
    /// The PSRAM's set-up (`psram::init`, once at start-up, before any player): it runs with the flash interface in
    /// direct mode, so from SRAM, and has no other use for SRAM (PLAN M8.26, pass 3).
    Psram = 7,
    /// AAC's transforms (`codec::Kernels`): the cosine transform and HE-AAC's filter banks. The rest of the decoder stays
    /// in flash.
    Aac = 8,
}

impl Member {
    pub const ALL: [Member; 8] = [
        Member::Sf2,
        Member::Sid,
        Member::C64,
        Member::Mp3,
        Member::Mod,
        Member::S3m,
        Member::Psram,
        Member::Aac,
    ];

    fn from_u8(v: u8) -> Option<Member> {
        Self::ALL.into_iter().find(|&m| m as u8 == v)
    }
}

unsafe extern "C" {
    static __ovl_start: u8;
    static __ovl_end: u8;
    static __ovl_sf2_start: u8;
    static __ovl_sf2_end: u8;
    static __ovl_sf2_load: u8;
    static __ovl_sid_start: u8;
    static __ovl_sid_end: u8;
    static __ovl_sid_load: u8;
    static __ovl_c64_start: u8;
    static __ovl_c64_end: u8;
    static __ovl_c64_load: u8;
    static __ovl_mp3_start: u8;
    static __ovl_mp3_end: u8;
    static __ovl_mp3_load: u8;
    static __ovl_mod_start: u8;
    static __ovl_mod_end: u8;
    static __ovl_mod_load: u8;
    static __ovl_s3m_start: u8;
    static __ovl_s3m_end: u8;
    static __ovl_s3m_load: u8;
    static __ovl_aac_start: u8;
    static __ovl_aac_end: u8;
    static __ovl_aac_load: u8;
    static __ovl_psram_start: u8;
    static __ovl_psram_end: u8;
    static __ovl_psram_load: u8;
}

/// (run start, run end, load address) of a member, from the linker's symbols (only their addresses are taken).
fn section(m: Member) -> (usize, usize, usize) {
    macro_rules! s {
        ($start:ident, $end:ident, $load:ident) => {
            (
                (&raw const $start) as usize,
                (&raw const $end) as usize,
                (&raw const $load) as usize,
            )
        };
    }
    match m {
        Member::Sf2 => s!(__ovl_sf2_start, __ovl_sf2_end, __ovl_sf2_load),
        Member::Sid => s!(__ovl_sid_start, __ovl_sid_end, __ovl_sid_load),
        Member::C64 => s!(__ovl_c64_start, __ovl_c64_end, __ovl_c64_load),
        Member::Mp3 => s!(__ovl_mp3_start, __ovl_mp3_end, __ovl_mp3_load),
        Member::Mod => s!(__ovl_mod_start, __ovl_mod_end, __ovl_mod_load),
        Member::S3m => s!(__ovl_s3m_start, __ovl_s3m_end, __ovl_s3m_load),
        Member::Aac => s!(__ovl_aac_start, __ovl_aac_end, __ovl_aac_load),
        Member::Psram => s!(__ovl_psram_start, __ovl_psram_end, __ovl_psram_load),
    }
}

/// The overlay region in SRAM: (start, length). Empty if the linker's symbols aren't in SRAM (memory.x asserts that).
pub fn region() -> (usize, usize) {
    let (start, end) = ((&raw const __ovl_start) as usize, (&raw const __ovl_end) as usize);
    if start < 0x2000_0000 || end > 0x2008_0000 {
        return (start, 0);
    }
    (start, end.saturating_sub(start))
}

/// A member's size in bytes.
pub fn size(m: Member) -> usize {
    let (start, end, _) = section(m);
    end.saturating_sub(start)
}

/// The member in the overlay (0: none, else `Member as u8`), whether a player holds it, flash being written, and
/// how many times a member was copied in.
static LOADED: AtomicU8 = AtomicU8::new(0);
static HELD: AtomicBool = AtomicBool::new(false);
static FLASH: AtomicBool = AtomicBool::new(false);
static LOADS: AtomicU32 = AtomicU32::new(0);

/// Two `udf #0xDE` instructions: what the region holds where no member is.
const UDF: u8 = 0xDE;

/// Core 0, at start-up (before any player): fills the region with `udf`, so nothing is loaded.
pub fn init() {
    let (start, len) = region();
    // SAFETY: the linker reserved [start, start + len) in SRAM for the overlay; nothing runs from it yet.
    unsafe { core::ptr::write_bytes(start as *mut u8, UDF, len) };
    LOADED.store(0, Ordering::Release);
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// The member in the overlay, if any.
pub fn loaded() -> Option<Member> {
    Member::from_u8(LOADED.load(Ordering::Acquire))
}

/// Times a member was copied in since start-up.
pub fn loads() -> u32 {
    LOADS.load(Ordering::Relaxed)
}

/// Why [`claim`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another player holds the overlay (it hasn't stopped yet).
    Busy(Option<Member>),
    /// Flash is being written ([`flash_lock`]).
    Flash,
    /// Not core 0's thread mode.
    NotThread,
    /// The member isn't inside the region (a linker script mistake; memory.x asserts against it).
    Layout,
}

/// A player's hold on the overlay: its member stays loaded until this is dropped.
pub struct Claim(Member);

impl Claim {
    pub fn member(&self) -> Member {
        self.0
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        HELD.store(false, Ordering::Release);
    }
}

/// Core 0 thread mode: no exception active.
fn thread_mode() -> bool {
    cortex_m::peripheral::SCB::vect_active() == cortex_m::peripheral::scb::VectActive::ThreadMode
        && crate::crash::core_id() == 0
}

/// Claims the overlay for `m`, copying `m` in if another member (or none) is there. Core 0's thread mode only, by a
/// player before its first call into `m`; held until the [`Claim`] is dropped. Refused while another player holds
/// it, while flash is written, and outside core 0's thread mode.
pub fn claim(m: Member) -> Result<Claim, Refused> {
    if !thread_mode() {
        return Err(Refused::NotThread);
    }
    // Core 0's thread mode is the only place that sets these (no interrupt claims or locks), so checking and then
    // setting can't race.
    if HELD.load(Ordering::Acquire) {
        return Err(Refused::Busy(loaded()));
    }
    if FLASH.load(Ordering::Acquire) {
        return Err(Refused::Flash);
    }
    if LOADED.load(Ordering::Acquire) != m as u8 {
        let (start, end, load) = section(m);
        let (region_start, region_len) = region();
        let len = end.saturating_sub(start);
        if start < region_start || start + len > region_start + region_len {
            return Err(Refused::Layout);
        }
        LOADED.store(0, Ordering::Release);
        // SAFETY: no claim is held, so no player is between calls into the overlay and none of its code is on a
        // stack (the players hold a claim across all their calls; interrupts and core 1 never call it, which
        // check-overlays proves from the ELF); flash isn't being written, so XIP reads the member's bytes. The
        // linker put `len` bytes at `load` in flash for [start, end), which lies in the region.
        unsafe {
            core::ptr::copy_nonoverlapping(load as *const u8, start as *mut u8, len);
            let rest = (start + len).max(region_start);
            core::ptr::write_bytes(rest as *mut u8, UDF, (region_start + region_len).saturating_sub(rest));
        }
        // The bytes just written are code: finish the writes before any instruction is fetched from there.
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        LOADED.store(m as u8, Ordering::Release);
        LOADS.fetch_add(1, Ordering::Relaxed);
    }
    HELD.store(true, Ordering::Release);
    Ok(Claim(m))
}

/// Before each call into `m` (the entry points' callers): panics unless `m` is loaded and claimed, and this is core
/// 0's thread mode. A few cycles a block.
#[inline(always)]
pub fn check(m: Member) {
    if LOADED.load(Ordering::Relaxed) != m as u8 || !HELD.load(Ordering::Relaxed) || !thread_mode() {
        not_loaded(m);
    }
}

/// [`check`] for code in a core 0 interrupt that runs only while a player holds `m` (the drum machine's pads,
/// `drums::pads_irq`): `m` loaded and held is enough there. A member is copied in only from thread mode and only
/// while no claim is held, so while one is, nothing can replace it under the interrupt.
pub fn check_held(m: Member) {
    if LOADED.load(Ordering::Relaxed) != m as u8 || !HELD.load(Ordering::Relaxed) || crate::crash::core_id() != 0 {
        not_loaded(m);
    }
}

#[cold]
#[inline(never)]
fn not_loaded(m: Member) -> ! {
    panic!("overlay: {:?} called while {:?} is loaded", m, loaded());
}

/// Flash writes (M6.3) take this first, so no member is copied in meanwhile (XIP is off). False if a load is going
/// on (never, as both run in core 0's thread mode, but checked) or it is already taken.
pub fn flash_lock() -> bool {
    !FLASH.swap(true, Ordering::AcqRel)
}

/// Ends [`flash_lock`].
pub fn flash_unlock() {
    FLASH.store(false, Ordering::Release);
}

/// The overlay region as plain memory while [`flash_lock`] is held and no player holds a claim (M6.3: core 1 keeps
/// audio there while flash is written, when the synth has no wavetable slot to lend). The member that was loaded
/// is forgotten, so the next [`claim`] copies it in again. Core 0's thread mode only.
pub fn lend_region() -> Option<(usize, usize)> {
    if !thread_mode() || HELD.load(Ordering::Acquire) || !FLASH.load(Ordering::Acquire) {
        return None;
    }
    LOADED.store(0, Ordering::Release);
    Some(region())
}

/// The member whose run range holds `pc`, if `pc` is in the overlay (for crash reports): the loaded one.
pub fn holds(pc: u32) -> Option<Option<Member>> {
    let (start, len) = region();
    (start..start + len).contains(&(pc as usize)).then(loaded)
}

/// The entry points: the only functions outside a member that call into it, each in its member's sections and
/// never inlined (so LTO keeps member code out of resident callers and the other way round). Call them only behind
/// [`check`] (the `call_*` wrappers do).
pub mod entry {
    use synth_core::BLOCK;
    use synth_core::codec::fft::C;
    use synth_core::codec::sbr::{JoinJob, SplitJob};

    /// [`super::Member::Sf2`]: one block of the SoundFont synth with its reverb and chorus sends.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_sf2.render_fx")]
    pub fn sf2_render_fx(
        s: &mut synth_core::sf2::synth::Sf2Synth<'_>,
        l: &mut [f32; BLOCK],
        r: &mut [f32; BLOCK],
        sends: &mut [[f32; BLOCK]; 2],
    ) {
        s.render_fx(l, r, sends);
    }

    /// [`super::Member::Sid`]: one block of the SID synth, the chips' sample loop inlined.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_sid.render")]
    pub fn sid_render(s: &mut synth_core::sid::synth::SidSynth, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        s.render(l, r);
    }

    /// [`super::Member::C64`]: one block of a C64 tune.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_c64.render")]
    pub fn c64_render(p: &mut synth_core::sid::SidPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK], gain: f32) {
        p.render(l, r, gain);
    }

    /// [`super::Member::Mp3`]: one block of an MP3 (decoding frames as needed).
    #[inline(never)]
    #[unsafe(link_section = ".ovl_mp3.render")]
    pub fn mp3_render(p: &mut synth_core::mp3::Mp3Player<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK], gain: f32) {
        p.render(l, r, gain);
    }

    /// [`super::Member::Mod`]: one block of a ProTracker module.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_mod.render")]
    pub fn mod_render(p: &mut synth_core::tracker::ModPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        p.render(l, r);
    }

    /// [`super::Member::S3m`]: one block of a Scream Tracker 3 module.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_s3m.render")]
    pub fn s3m_render(p: &mut synth_core::s3m::S3mPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        p.render(l, r);
    }

    /// [`super::Member::Aac`]: the three of `codec::Kernels`.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_aac.cosine")]
    pub fn aac_cosine(x: &mut [f32], buf: &mut [C], steps: &[C], roots: &[C]) {
        synth_core::codec::fft::cosine_4(x, buf, steps, roots);
    }

    #[inline(never)]
    #[unsafe(link_section = ".ovl_aac.split")]
    pub fn aac_split(job: SplitJob<'_>) {
        synth_core::codec::sbr::split(job);
    }

    #[inline(never)]
    #[unsafe(link_section = ".ovl_aac.join")]
    pub fn aac_join(job: JoinJob<'_>) {
        synth_core::codec::sbr::join(job);
    }

    /// [`super::Member::Psram`]: the PSRAM's set-up with the flash interface in direct mode.
    ///
    /// # Safety
    /// As `psram::init_in_ram`: interrupts off, core 1 not running.
    #[inline(never)]
    #[unsafe(link_section = ".ovl_psram.init")]
    pub unsafe fn psram_init(timing: u32) -> Option<crate::psram::Id> {
        // SAFETY: the caller's.
        unsafe { crate::psram::init_in_ram(timing) }
    }
}

/// The entry points behind their [`check`]: what the players call.
pub mod call {
    use super::{Member, check, check_held, entry};
    use synth_core::BLOCK;
    use synth_core::codec::fft::C;
    use synth_core::codec::sbr::{JoinJob, SplitJob};

    /// [`sf2_render_fx`] from a core 0 interrupt while a player holds the SoundFont member ([`check_held`]).
    #[inline(always)]
    pub fn sf2_render_fx_held(
        s: &mut synth_core::sf2::synth::Sf2Synth<'_>,
        l: &mut [f32; BLOCK],
        r: &mut [f32; BLOCK],
        sends: &mut [[f32; BLOCK]; 2],
    ) {
        check_held(Member::Sf2);
        entry::sf2_render_fx(s, l, r, sends);
    }

    #[inline(always)]
    pub fn sf2_render_fx(
        s: &mut synth_core::sf2::synth::Sf2Synth<'_>,
        l: &mut [f32; BLOCK],
        r: &mut [f32; BLOCK],
        sends: &mut [[f32; BLOCK]; 2],
    ) {
        check(Member::Sf2);
        entry::sf2_render_fx(s, l, r, sends);
    }

    #[inline(always)]
    pub fn sid_render(s: &mut synth_core::sid::synth::SidSynth, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        check(Member::Sid);
        entry::sid_render(s, l, r);
    }

    #[inline(always)]
    pub fn c64_render(p: &mut synth_core::sid::SidPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK], gain: f32) {
        check(Member::C64);
        entry::c64_render(p, l, r, gain);
    }

    #[inline(always)]
    pub fn mp3_render(p: &mut synth_core::mp3::Mp3Player<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK], gain: f32) {
        check(Member::Mp3);
        entry::mp3_render(p, l, r, gain);
    }

    #[inline(always)]
    pub fn mod_render(p: &mut synth_core::tracker::ModPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        check(Member::Mod);
        entry::mod_render(p, l, r);
    }

    #[inline(always)]
    pub fn s3m_render(p: &mut synth_core::s3m::S3mPlayer<'_>, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        check(Member::S3m);
        entry::s3m_render(p, l, r);
    }

    fn aac_cosine(x: &mut [f32], buf: &mut [C], steps: &[C], roots: &[C]) {
        check(Member::Aac);
        entry::aac_cosine(x, buf, steps, roots);
    }

    fn aac_split(job: SplitJob<'_>) {
        check(Member::Aac);
        entry::aac_split(job);
    }

    fn aac_join(job: JoinJob<'_>) {
        check(Member::Aac);
        entry::aac_join(job);
    }

    /// AAC's inner loops from the overlay: for a player that holds [`Member::Aac`].
    pub const AAC: synth_core::codec::Kernels = synth_core::codec::Kernels {
        cosine: aac_cosine,
        split: aac_split,
        join: aac_join,
    };

    /// # Safety
    /// As [`entry::psram_init`].
    #[inline(always)]
    pub unsafe fn psram_init(timing: u32) -> Option<crate::psram::Id> {
        check(Member::Psram);
        // SAFETY: the caller's.
        unsafe { entry::psram_init(timing) }
    }
}

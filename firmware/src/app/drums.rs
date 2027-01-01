// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The drum machine on the board (SPEC §16.8, PLAN M8.30, D-27, REQ DRM-1, DRM-3, DRM-4).
//!
//! **Kits** come from the card: `/synth/kits/maps/<kit>.json` (written by `synth-host kits`), whose WAVs are read
//! from the zip it names (in `/synth/kits/`, through `fs/archive.rs`) or from a folder there; a folder of WAVs with
//! no map is mapped on the board by name (`KitMap::map_by_name`). The SD task streams each WAV through `kit::wav` and
//! `kit::load::Shaper` into a `KitImage` in the PSRAM (the loading area's top, below the card bank's text): a
//! one-preset percussion SoundFont. Over the 2 MB room long samples are cut, then rates halved (`kit::load`).
//!
//! **Patterns** come from the factory bank (built in: `assets/drums.json`), the User bank (the grid editor's saves,
//! in the board's flash: `storage::library::DRUM_BANK_STORE`) or a bank on the card (`/synth/patterns/*.json`), the
//! latter two's text kept in the PSRAM, read one at a time into a `Pattern` as they are needed (`kit::play::Cue`
//! says which: the picked one, a chain, a fill).
//!
//! **Playback** is the *Generator (SoundFont)* path (PLAN M8.11): a player in the file-player task runs a sequencer
//! of its own (in the PSRAM) whose drum notes go to the SF2 synth on channel 10, rendered on core 0 into the PCM ring
//! and mixed by core 1 into the last part's bus. The next pattern goes to the sequencer just before the playing one
//! ends, so changes are heard from the next pattern on. MIDI clock goes out (and is followed) by this sequencer as
//! `clock on` / `follow on` say (core 1 publishes them); channel-10 notes from USB MIDI play the kit live.
//!
//! Memory: the player's sequencer, its block list and the state below in the generator's sequencer area
//! (`SF_SEQ_AT`: the generator through a font never plays at the same time); the SD task's working memory (the kit
//! map, its files, the image writer) in the MP3 decoder's region (`MP3_DEC_AT`: the MP3 player and the kit loader
//! are both the SD task's, never at once). Core 0 only (core 1 never reads the PSRAM, SPEC §3.6).

use core::fmt::Write as _;
#[cfg(feature = "storage-sd")]
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::Channel;
#[cfg(feature = "storage-sd")]
use embassy_time::Timer;
use heapless::String;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::drivers::sd;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::flash_store;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::flash_store::QspiFlash;
use synth_core::BLOCK;
use synth_core::config::ErrorKind;
use synth_core::event::ClockEvent;
#[cfg(feature = "storage-sd")]
use synth_core::event::EventKind;
#[cfg(feature = "storage-sd")]
use synth_core::event::Target;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::Archive;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::Location;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::ReadAt;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::ReadError;
#[cfg(feature = "storage-sd")]
use synth_core::kit::ROLES;
use synth_core::kit::Role;
use synth_core::kit::bank::{self, BankErrorKind, Chain, PatternInfo};
#[cfg(feature = "storage-sd")]
use synth_core::kit::image::ImageError;
#[cfg(feature = "storage-sd")]
use synth_core::kit::image::KitImage;
#[cfg(feature = "storage-sd")]
use synth_core::kit::load;
#[cfg(feature = "storage-sd")]
use synth_core::kit::load::Fit;
#[cfg(feature = "storage-sd")]
use synth_core::kit::load::Shaper;
use synth_core::kit::load::Step;
#[cfg(feature = "storage-sd")]
use synth_core::kit::load::Stepper;
#[cfg(feature = "storage-sd")]
use synth_core::kit::map::KitMap;
#[cfg(feature = "storage-sd")]
use synth_core::kit::play::Feed;
use synth_core::kit::play::{self, Cue, KitHits, LiveCursor};
#[cfg(feature = "storage-sd")]
use synth_core::kit::wav::WavReader;
#[cfg(feature = "storage-sd")]
use synth_core::params::ParamId;
#[cfg(feature = "storage-sd")]
use synth_core::params::ids;
#[cfg(feature = "storage-sd")]
use synth_core::seq::SeqEvent;
#[cfg(feature = "storage-sd")]
use synth_core::seq::SeqOut;
use synth_core::seq::pattern::Pattern;
use synth_core::seq::{Scratch, Sequencer};
use synth_core::sf2::Font;
use synth_core::sf2::synth::Sf2Synth;
use synth_core::storage::library::DRUM_BANK_STORE;
#[cfg(feature = "storage-sd")]
use synth_core::storage::slots::StoreError;
use synth_core::ui::drumgrid::{self, Action, Grid, Status as GridStatus, Tap};
use synth_core::ui::keys::{Key, Mods};
use synth_core::ui::menu::{DrumAction, DrumInfo, NAME_MAX};
use synth_core::ui::text::{COLS, TextScreen, WARN};

use synth_core::synth::{OUTSIDE_MAX, OutsideNote};

#[cfg(feature = "storage-sd")]
use crate::Member;
#[cfg(feature = "storage-sd")]
use crate::audio::NO_PART;
#[cfg(feature = "storage-sd")]
use crate::audio::PCM_ON;
#[cfg(feature = "storage-sd")]
use crate::audio::PCM_PART;
#[cfg(feature = "storage-sd")]
use crate::console::say;
#[cfg(feature = "storage-sd")]
use crate::generator::GEN_ON;
#[cfg(feature = "storage-sd")]
use crate::generator::stop_generator;
#[cfg(feature = "storage-sd")]
use crate::layout::MP3_DEC_AT;
#[cfg(feature = "storage-sd")]
use crate::library::send;
#[cfg(feature = "storage-sd")]
use crate::loader::ArcFail;
#[cfg(feature = "storage-sd")]
use crate::loader::archive_ws;
#[cfg(feature = "storage-sd")]
use crate::pcm::BIG_BLOCKS;
#[cfg(feature = "storage-sd")]
use crate::pcm::PCM_START;
#[cfg(feature = "storage-sd")]
use crate::pcm::feed_pcm_fx;
#[cfg(feature = "storage-sd")]
use crate::pcm::report_pcm;
#[cfg(feature = "storage-sd")]
use crate::player::MIDI_PLAYING;
#[cfg(feature = "storage-sd")]
use crate::player::claim_overlay;
#[cfg(feature = "storage-sd")]
use crate::player::stop_files;
#[cfg(feature = "storage-sd")]
use crate::sd::ArchiveSlot;
#[cfg(feature = "storage-sd")]
use crate::sd::PsramText;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_LIVE_IN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_PART;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_VOICES;
use crate::{
    PSRAM_ID, audio::pack, audio::unpack, console::Out, layout::DM_LIVE_AT, layout::DM_LIVE_LEN, layout::PLAYER_AT,
    layout::SF_SEQ_AT, layout::SF_SEQ_LEN, on_big_stack, ovl, pcm::BIG_HEAD, pcm::BIG_TAIL, pcm::big_slot,
    player::MP3_STREAMING, player::PLAY_CMD, player::PlayCmd, player::STOP_FILE, sd::Path, sd::SD_CMD, sd::SdCmd,
    sf2_player::SF_GEN, sf2_player::SF_LIVE_AHEAD, ui_screen,
};

/// The factory bank (SPEC §16.6): `patterns/factory/factory.json`, copied by `synth-host make-assets`.
static FACTORY_BANK: &[u8] = include_bytes!("../../assets/drums.json");

/// The built-in kits (PLAN M10.7, feature `sounds`).
#[cfg(feature = "sounds")]
mod builtin;
#[cfg(all(feature = "sounds", feature = "auto"))]
pub use builtin::nocard_command;

/// Card folders (no `/` at the start, as the SD task's paths).
#[cfg(feature = "storage-sd")]
const KITS: &str = "synth/kits";
#[cfg(feature = "storage-sd")]
const MAPS: &str = "synth/kits/maps";
const BANKS: &str = "synth/patterns";

/// A card bank's text: the top 64 KB of the loading area (`layout::BANK_AT`). Kit images end at or below
/// `layout::kit_top()` (below the bank, or below the Wi-Fi buffers on a Pico).
#[cfg(feature = "storage-sd")]
use crate::layout::kit_top;
use crate::layout::{BANK_AT, BANK_LEN};
/// The bank's text takes at most the room's first 48 KB; the grid editor's state (`Editor`) is above it.
const BANK_TEXT_MAX: usize = 0xC000;
// The User bank in flash holds the largest text.
const _: () = assert!(DRUM_BANK_STORE.capacity() >= BANK_TEXT_MAX);
const EDIT_AT: usize = BANK_AT + BANK_TEXT_MAX;
const _: () = assert!(EDIT_AT + core::mem::size_of::<Editor>() <= BANK_AT + BANK_LEN);
const _: () = assert!(EDIT_AT.is_multiple_of(16) && core::mem::align_of::<Editor>() <= 16);

/// The PCM ring while the drum machine plays (blocks of 0.67 ms; 85 ms, as the font generator's): the pattern is
/// rendered this far ahead. On the board 32 blocks gave 2 late blocks in 10 minutes of a chain, 64 gave 1, 128 none
/// (a pattern read takes up to ~5 ms; other core 0 work adds the rest). While a kit loads during playback:
/// `AHEAD_LOADING` (the SD task holds core 0 for a piece of a WAV at a time).
#[cfg(feature = "storage-sd")]
const AHEAD: u32 = 128;
#[cfg(feature = "storage-sd")]
const AHEAD_LOADING: u32 = 384;

/// The live pads (channel 10 from USB MIDI): a second SF2 synth on the same kit, rendered in a software interrupt
/// (`pads_irq`) that core 0's doorbell raises each time it moves a block into `PCM`, its blocks added into the ring
/// `PADS_MIN`..`PADS_AHEAD` blocks past its read point (`BIG_TAIL`: the next block `PCM` takes). So they are heard
/// as soon as through `sf live` (its ring is as short), while the pattern keeps its deep ring. In thread mode (the
/// first try) the pads fell behind the read point for a block or more ~1.2 times a second even with nothing else
/// playing, and for up to 6 blocks at a pattern read: each a gap in a sounding pad. Above thread mode nothing but
/// the interrupts holds them.
const PADS_AHEAD: u32 = SF_LIVE_AHEAD;
/// Where the pads start again after `PCM` passed them (they were held up): not the block `PCM` takes next, nor the
/// one after, which it may take while they are being rendered (core 1 empties `PCM` a DMA buffer, 4 blocks, at a
/// time). Short of that they carry on block by block (`LiveCursor`).
const PADS_MIN: u32 = 2;
/// The pads' voices (a hand on pads rarely holds more; the pattern has its own `sf voices`).
const PADS_VOICES: usize = 8;

/// The pads' interrupt works for the player (set once the pads' synth and work area are ready, cleared before the
/// player ends; thread mode, which the interrupt preempts, so it is never in the middle of its work when either
/// happens).
pub static PADS_ON: AtomicBool = AtomicBool::new(false);
/// USB MIDI in → the pads (notes, controllers on channel 10): read in the interrupt, hence a critical-section channel.
pub static PADS_IN: Channel<CriticalSectionRawMutex, (u8, u8, u8), 64> = Channel::new();
/// The player swapped the kit (now `KIT_AT`): the pads take it too.
static PADS_KIT: AtomicBool = AtomicBool::new(false);

/// The Pads mode (SPEC §16.13, DRM-8): letter keys play the kit (`pads_key`), its screen is up (`pads_draw`). Only
/// while the player is up.
static PADS_MODE: AtomicBool = AtomicBool::new(false);
/// Open the Pads mode as soon as the player is up, with the patterns stopped (the Pads row or `dm pads` with the
/// drum machine off).
static PADS_WANT: AtomicBool = AtomicBool::new(false);
/// The role the Pads mode hit last (`Role::index()`; `u8::MAX`: none), and the kit's missing roles (bits).
static PADS_LAST: AtomicU8 = AtomicU8::new(u8::MAX);
static PADS_MISSING: AtomicU32 = AtomicU32::new(0);

/// Where the patterns were, for record in the grid editor (SPEC §16.9): at the start of ring block `REC_RING` (the
/// block the player rendered last) pattern `REC_IDX` was `REC_POS` ticks in; the clock moves `REC_TPB` / 256 ticks a
/// block. `REC_ON`: the patterns run (else nothing is recorded). Written by the player, read by the screen task,
/// both core 0's thread mode (never at the same time).
static REC_ON: AtomicBool = AtomicBool::new(false);
static REC_RING: AtomicU32 = AtomicU32::new(0);
static REC_IDX: AtomicU8 = AtomicU8::new(0);
static REC_POS: AtomicU32 = AtomicU32::new(0);
static REC_TPB: AtomicU32 = AtomicU32::new(0);

/// The player is up (the file-player task; `ui_screen::playing` shows *Drum machine*): its patterns play
/// (`RUNNING`), or they are stopped and the pads still play the kit.
pub static PLAYING: AtomicBool = AtomicBool::new(false);
/// The player's sequencer runs (patterns play).
pub static RUNNING: AtomicBool = AtomicBool::new(false);
/// `dm start` / `dm stop` (and the menu and button 1) for the player that is up: stop or start its patterns.
static SEQ_CMD: AtomicU8 = AtomicU8::new(SEQ_NONE);
const SEQ_NONE: u8 = 0;
const SEQ_STOP: u8 = 1;
const SEQ_START: u8 = 2;
/// A kit or bank is loading (the menu says so).
static LOADING: AtomicBool = AtomicBool::new(false);
/// Core 1, once a buffer: `master.clock_out` and `master.clock_source` (the console's `clock`, `follow`), so this
/// sequencer sends and follows MIDI clock as core 1's would.
pub static CLOCK_OUT: AtomicBool = AtomicBool::new(false);
pub static CLOCK_FOLLOW: AtomicBool = AtomicBool::new(false);
/// USB MIDI in → the player: clock messages while it plays (core 1 doesn't get them meanwhile).
pub static CLOCK_IN: Channel<ThreadModeRawMutex, ClockEvent, 32> = Channel::new();
/// The player → USB MIDI out: clock, start, stop (the `midi_out` task sends them).
pub static MIDI_OUT: Channel<ThreadModeRawMutex, u8, 32> = Channel::new();
/// The ring's target while the player plays (`feed_pcm_fx` reads it; 0 when nothing plays).
pub static PCM_AHEAD: AtomicU32 = AtomicU32::new(0);

/// The kit image (start in the PSRAM, length, checksum; length 0: none), and the next one, loaded while the player
/// plays, which it takes at the next downbeat (`SWAP`).
static KIT_AT: AtomicU32 = AtomicU32::new(0);
static KIT_LEN: AtomicU32 = AtomicU32::new(0);
static KIT_SUM: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "storage-sd")]
static NEXT_AT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "storage-sd")]
static NEXT_LEN: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "storage-sd")]
static SWAP: AtomicBool = AtomicBool::new(false);
/// The card bank's text (length 0: the factory bank) and its checksum.
static BANK_TEXT_LEN: AtomicU32 = AtomicU32::new(0);
static BANK_SUM: AtomicU32 = AtomicU32::new(0);
/// The pattern playing (0-based; the picked one when stopped).
static PLAYING_IDX: AtomicU8 = AtomicU8::new(0);
/// The tempo (1/100 BPM) the sequencer plays at.
static BPM_NOW: AtomicU32 = AtomicU32::new(12_000);
/// The menu's tempo (BPM) and swing (%) over the patterns' own (0: the pattern's), and a count bumped on each change
/// (the player sends it to the sequencer at once).
static TEMPO: AtomicU32 = AtomicU32::new(0);
static SWING: AtomicU8 = AtomicU8::new(0);
static TEMPO_GEN: AtomicU32 = AtomicU32::new(0);

/// What the console, the menu and the buttons share with the player and the SD task. Core 0's thread mode only,
/// each use a synchronous borrow (`with_state`), never across an `await`.
struct State {
    /// The pattern going to the sequencer next (read from the bank), and its extras.
    staged: Pattern,
    info: PatternInfo,
    cue: Cue,
    /// The kit loaded, the one the Kit row shows, the one to load at the first start (`/synth.json`).
    kit: String<NAME_MAX>,
    kit_pick: String<NAME_MAX>,
    #[cfg(feature = "storage-sd")]
    kit_want: String<NAME_MAX>,
    /// The card bank's path (empty: the factory bank), the one the Bank row shows (`FACTORY` for the factory's).
    bank: Path,
    bank_pick: Path,
    /// The chain's name, the pattern name shown and whose it is.
    chain_name: String<{ bank::NAME_MAX }>,
    name_of: u8,
    name: String<{ bank::NAME_MAX }>,
    chains: u8,
}

/// The Bank row's name for the factory bank.
const FACTORY: &str = "Factory";
/// The User bank's name (on the Bank row, in `State::bank`, `dm bank user`, `/synth.json`'s `"bank": "User"`): the
/// bank the grid editor saves, in the board's flash (PLAN M8.32; card paths always have a `/`).
const USER: &str = "User";

/// The state, in the generator's sequencer area after the sequencer and its block list (`play_gen_sf2` and
/// `play_gen_sid` use only those): it stays there between plays.
const STATE_AT: usize = (SF_SEQ_AT + SF_SEQ_LEN - core::mem::size_of::<State>()) & !15;
const SCRATCH_AT: usize = SF_SEQ_AT + ((core::mem::size_of::<Sequencer>() + 15) & !15);
/// The pads' interrupt's own memory ([`PadsWork`]: its buffers, ~3 KB, off core 0's stack), between the block list and
/// the state.
const PADS_WORK_AT: usize = (SCRATCH_AT + core::mem::size_of::<Scratch>() + 15) & !15;
const _: () = assert!(PADS_WORK_AT + core::mem::size_of::<PadsWork>() <= STATE_AT);
const _: () = assert!(core::mem::align_of::<PadsWork>() <= 16);
const _: () = assert!(core::mem::align_of::<State>() <= 16 && core::mem::align_of::<Sequencer>() <= 16);
const _: () = assert!(STATE_AT + core::mem::size_of::<State>() <= SF_SEQ_AT + SF_SEQ_LEN);
static STATE_SET: AtomicBool = AtomicBool::new(false);

/// The state at power-up (copied into place from flash: no 7 KB value on the stack).
static STATE_INIT: State = State {
    staged: Pattern::new(),
    info: PatternInfo::new(),
    cue: Cue::new(),
    kit: String::new(),
    kit_pick: String::new(),
    #[cfg(feature = "storage-sd")]
    kit_want: String::new(),
    bank: String::new(),
    bank_pick: String::new(),
    chain_name: String::new(),
    name_of: u8::MAX,
    name: String::new(),
    chains: 0,
};

/// Runs `f` on the state (made on first use; `None` without PSRAM).
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let p = (pico2plus_synth_firmware::psram::BASE + STATE_AT) as *mut State;
    let fresh = !STATE_SET.swap(true, Ordering::AcqRel);
    if fresh {
        // SAFETY: the area is the PSRAM's (up: PSRAM_ID), 16-byte aligned (STATE_AT), inside the sequencer area
        // after what the generator's players use (the asserts); written once from a valid value, before any use.
        unsafe { core::ptr::copy_nonoverlapping(&STATE_INIT, p, 1) };
    }
    // SAFETY: written above (or before); core 0's thread mode only, one synchronous borrow at a time (`State`).
    let s = unsafe { &mut *p };
    if fresh && let Some(src) = bank_src() {
        // The factory bank's patterns and fills.
        set_bank(s, src);
    }
    Some(f(s))
}

/// A checksum of PSRAM bytes (a kit image or a bank's text: they are in the loading area, which other players load
/// files into: checked before they are used again).
fn checksum(b: &[u8]) -> u32 {
    let (words, rest) = b.as_chunks::<4>();
    let h = words.iter().fold(0x811C_9DC5_u32, |h, w| {
        (h ^ u32::from_le_bytes(*w)).wrapping_mul(0x0100_0193)
    });
    rest.iter()
        .fold(h, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

fn psram() -> &'static mut [u8] {
    // SAFETY: callers use only the drum machine's regions (the bank text, the kit images, the SD task's working
    // memory), each from one task at a time (see the module header).
    unsafe { pico2plus_synth_firmware::psram::bytes() }
}

/// The bank playing: the card bank's text if one is loaded (and still intact), else the factory bank.
fn bank_src() -> Option<&'static str> {
    let len = BANK_TEXT_LEN.load(Ordering::Acquire) as usize;
    if len == 0 {
        return core::str::from_utf8(FACTORY_BANK).ok();
    }
    let b = psram().get(BANK_AT..BANK_AT + len)?;
    core::str::from_utf8(b).ok()
}

/// The card bank's text is still what was loaded (or the factory bank plays).
fn bank_intact() -> bool {
    let len = BANK_TEXT_LEN.load(Ordering::Acquire) as usize;
    len == 0
        || psram()
            .get(BANK_AT..BANK_AT + len)
            .is_some_and(|b| checksum(b) == BANK_SUM.load(Ordering::Acquire))
}

/// The cue for a new bank: its patterns and fills (the first 64), chains counted.
fn set_bank(s: &mut State, src: &str) {
    let n = bank::pattern_count(src).unwrap_or(0).min(255);
    let mut fills = 0u64;
    let mut name = String::new();
    for i in 0..n.min(64) {
        if bank::pattern_name(src, i, &mut name).is_ok() && play::is_fill(&name) {
            fills |= 1 << i;
        }
    }
    s.cue.set_bank(n, fills);
    s.chains = bank::chain_count(src).unwrap_or(0).min(255) as u8;
    s.chain_name.clear();
    s.name_of = u8::MAX;
    PLAYING_IDX.store(0, Ordering::Relaxed);
}

/// The kit image as a font, if it is there and intact (`check`: its checksum too, ~50 ms for 2 MB).
fn kit_font(check: bool) -> Option<Font<'static>> {
    let (at, len) = (
        KIT_AT.load(Ordering::Acquire) as usize,
        KIT_LEN.load(Ordering::Acquire) as usize,
    );
    if len == 0 {
        return None;
    }
    let b: &'static [u8] = psram().get(at..at + len)?;
    if check && checksum(b) != KIT_SUM.load(Ordering::Acquire) {
        return None;
    }
    Font::parse(b).ok()
}

/// `/synth.json`'s `drums` (start-up): the kit to load and the bank to use at the first start.
#[cfg(feature = "storage-sd")]
pub fn settings(d: Option<&synth_core::config::Drums>) {
    let Some(d) = d else {
        return;
    };
    with_state(|s| {
        s.kit_want = synth_core::kit::load::kit_key(&d.kit);
        s.bank_pick.clear();
        let bank = d.bank.trim_start_matches('/');
        // "factory" (any case) is the factory bank, as an empty entry is; "user" the User bank in flash.
        let bank = if bank.eq_ignore_ascii_case(FACTORY) {
            ""
        } else if bank.eq_ignore_ascii_case(USER) {
            USER
        } else {
            bank
        };
        let _ = s.bank_pick.push_str(bank);
    });
}

// ---------------------------------------------------------------------------------------------------------------
// The player.

/// The file-player task (`PlayCmd::Drums`): plays the cue's patterns through the kit until stopped.
#[cfg(feature = "storage-sd")]
pub async fn play() {
    let Some(_overlay) = claim_overlay(Member::Sf2).await else {
        return;
    };
    let Some(font) = kit_font(false) else {
        let _ = write!(Out, "dm: no kit loaded (dm kit <name>)\r\n");
        return;
    };
    if bank_src().is_none() {
        let _ = write!(Out, "dm: the bank is not text\r\n");
        return;
    }
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    /// The empty synth, sequencer and block list in flash (see `play_sf2`).
    static EMPTY: Sf2Synth<'static> = Sf2Synth::EMPTY;
    static EMPTY_SEQ: Sequencer = Sequencer::new();
    static EMPTY_SCRATCH: Scratch = Scratch::new();
    // SAFETY: the player area as in `play_sf2`; the sequencer and its block list at the start of the generator's
    // sequencer area, as `play_gen_sf2` has them (it doesn't play now: one player at a time); plain data copied from
    // valid values.
    let (synth, seq, scratch) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE;
        let p = (base + PLAYER_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        let q = (base + SF_SEQ_AT) as *mut Sequencer;
        core::ptr::copy_nonoverlapping(&EMPTY_SEQ, q, 1);
        let t = (base + SCRATCH_AT) as *mut Scratch;
        core::ptr::copy_nonoverlapping(&EMPTY_SCRATCH, t, 1);
        (&mut *p, &mut *q, &mut *t)
    };
    synth.reset(font);
    synth.voice_limit = usize::from(SF_VOICES.load(Ordering::Relaxed));
    const _: () = assert!(core::mem::size_of::<Sf2Synth<'static>>() <= DM_LIVE_LEN);
    // SAFETY: the pads' area (`DM_LIVE_AT`: the stream window's top, above the archive workspace, which no MP3 uses
    // while a player is up; 16-byte aligned, big enough: the asserts), only this player's; copied from a valid value.
    let pads = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + DM_LIVE_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        &mut *p
    };
    pads.reset(font);
    pads.voice_limit = PADS_VOICES;
    static WORK_INIT: PadsWork = PadsWork::new();
    // SAFETY: the pads' work area (`PADS_WORK_AT`, in the drum machine's part of the sequencer area: the asserts),
    // used only by the pads' interrupt while PADS_ON is set (clear now) and by this player otherwise.
    unsafe {
        let w = (pico2plus_synth_firmware::psram::BASE + PADS_WORK_AT) as *mut PadsWork;
        core::ptr::copy_nonoverlapping(&WORK_INIT, w, 1);
    }
    PADS_IN.clear();
    PADS_KIT.store(false, Ordering::Relaxed);
    let part_set = |id, value| {
        send(EventKind::SetParam {
            part: SF_PART,
            id,
            value,
        })
    };
    part_set(ids::PART_VOLUME, 1.0);
    part_set(ids::PART_SEND_REVERB, 0.0);
    part_set(ids::PART_SEND_CHORUS, 0.0);
    PCM_PART.store(SF_PART, Ordering::Relaxed);
    seq.set_clock_out(CLOCK_OUT.load(Ordering::Relaxed));
    seq.set_follow(CLOCK_FOLLOW.load(Ordering::Relaxed));
    CLOCK_IN.clear();
    SF_LIVE_IN.clear();
    // The first pattern, then Start.
    let mut feed = Feed::new();
    if !feed.first(seq, submit_next) {
        let _ = write!(Out, "dm: the bank has no patterns\r\n");
        MIDI_PLAYING.store(false, Ordering::Release);
        PCM_PART.store(NO_PART, Ordering::Relaxed);
        return;
    }
    PLAYING_IDX.store(feed.playing(), Ordering::Relaxed);
    seq.handle(SeqEvent::Start);
    SEQ_CMD.store(SEQ_NONE, Ordering::Relaxed);
    RUNNING.store(true, Ordering::Release);
    PLAYING.store(true, Ordering::Release);
    PCM_AHEAD.store(0, Ordering::Relaxed);
    let mut tempo_gen = TEMPO_GEN.load(Ordering::Relaxed);
    if EDIT_WANT.swap(false, Ordering::Relaxed) {
        open_editor();
        ui_screen::redraw_soon();
    }
    // The Pads row with the drum machine off: the kit only, the patterns stopped before their first block.
    if PADS_WANT.swap(false, Ordering::Relaxed) {
        SEQ_CMD.store(SEQ_STOP, Ordering::Relaxed);
        open_pads();
    }
    let mut edit_gen = EDIT_GEN.load(Ordering::Relaxed);
    let mut most = 0usize;
    let _ = write!(Out, "dm: playing\r\n");
    PADS_ON.store(true, Ordering::Release);
    let report = feed_pcm_fx::<true>(true, AHEAD, false, PCM_START, |l, r, sends| {
        let Some(sends) = sends else {
            return false;
        };
        // `dm stop` / `dm start`: the patterns stop (the player stays up for the pads) or start again. A stop puts the
        // cue's next pattern in at once (`Feed::before_block`), for the next start.
        match SEQ_CMD.swap(SEQ_NONE, Ordering::Relaxed) {
            SEQ_STOP if seq.running() => {
                seq.handle(SeqEvent::Stop);
                let _ = write!(Out, "dm: stopped; the pads play the kit (dm stop again: off)\r\n");
            }
            SEQ_START if !seq.running() => {
                seq.handle(SeqEvent::Start);
                let _ = write!(Out, "dm: playing\r\n");
            }
            _ => {}
        }
        seq.set_clock_out(CLOCK_OUT.load(Ordering::Relaxed));
        seq.set_follow(CLOCK_FOLLOW.load(Ordering::Relaxed));
        while let Ok(c) = CLOCK_IN.try_receive() {
            seq.midi_clock(c);
        }
        // The menu's tempo and swing, at once (the sequencer takes the tempo at the next step).
        let g = TEMPO_GEN.load(Ordering::Relaxed);
        if g != tempo_gen {
            tempo_gen = g;
            match TEMPO.load(Ordering::Relaxed) {
                0 => {}
                bpm => seq.handle(SeqEvent::Tempo(bpm * 100)),
            }
            match SWING.load(Ordering::Relaxed) {
                0 => {}
                s => seq.handle(SeqEvent::Swing(u16::from(s) * 10)),
            }
        }
        // The grid editor's edits: from the next step on.
        let g = EDIT_GEN.load(Ordering::Relaxed);
        if g != edit_gen {
            edit_gen = g;
            hand_over(seq, &mut feed);
        }
        feed.before_block(seq, submit_next);
        publish_position(seq, feed.playing());
        seq.run_block_in(scratch);
        feed.after_block(seq);
        PLAYING_IDX.store(feed.playing(), Ordering::Relaxed);
        // Clock out, and the downbeat (a new kit is taken there).
        let mut downbeat = !seq.running();
        while let Some(o) = seq.take_out() {
            let byte = match o {
                SeqOut::MidiClock(_) => 0xF8,
                SeqOut::MidiStart => 0xFA,
                SeqOut::MidiContinue => 0xFB,
                SeqOut::MidiStop => 0xFC,
                SeqOut::Beat { beat, .. } => {
                    downbeat |= beat == 0;
                    crate::generator::show_beat(beat == 0);
                    continue;
                }
                SeqOut::NeedPattern => continue,
            };
            let _ = MIDI_OUT.try_send(byte);
        }
        if downbeat && SWAP.load(Ordering::Acquire) {
            swap_kit(synth);
        }
        for &(_, kind) in seq.last_events() {
            match kind {
                EventKind::NoteOn {
                    to: Target::Part(_),
                    note,
                    velocity,
                } => synth.handle(0x99, note, velocity),
                EventKind::NoteOff {
                    to: Target::Part(_),
                    note,
                    ..
                } => synth.handle(0x89, note, 0),
                _ => {}
            }
        }
        // Channel-10 controllers, pressure and pitch bend from USB MIDI (`drums_midi`: notes go to the pads only).
        while let Ok((status, d1, d2)) = SF_LIVE_IN.try_receive() {
            synth.handle(status, d1, d2);
        }
        RUNNING.store(seq.running(), Ordering::Relaxed);
        BPM_NOW.store(seq.clock().bpm_centi(), Ordering::Relaxed);
        ovl::sf2_render_fx(synth, l, r, sends);
        most = most.max(synth.active());
        true
    })
    .await;
    PADS_ON.store(false, Ordering::Release);
    REC_ON.store(false, Ordering::Relaxed);
    if PADS_MODE.swap(false, Ordering::Relaxed) {
        ui_screen::redraw_soon();
    }
    // The editor closes with the player (its state is in the loading area, which other players may now load into);
    // its last edits go into the bank's text first.
    if EDITING.load(Ordering::Acquire) {
        close_editor();
        ui_screen::redraw_soon();
    }
    // MIDI stop for whoever follows us.
    seq.handle(SeqEvent::Stop);
    while let Some(o) = seq.take_out() {
        if o == SeqOut::MidiStop {
            let _ = MIDI_OUT.try_send(0xFC);
        }
    }
    PLAYING.store(false, Ordering::Release);
    RUNNING.store(false, Ordering::Release);
    PCM_AHEAD.store(0, Ordering::Relaxed);
    // A kit loaded meanwhile and not yet taken: it is the kit now.
    if SWAP.load(Ordering::Acquire) {
        take_next();
    }
    PCM_PART.store(NO_PART, Ordering::Relaxed);
    let default = |id: ParamId| synth_core::params::def(id).map_or(0.0, |d| d.default);
    for id in [ids::PART_VOLUME, ids::PART_SEND_REVERB, ids::PART_SEND_CHORUS] {
        part_set(id, default(id));
    }
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("dm", report);
    let _ = write!(Out, "dm: up to {most} voices at once\r\n");
    // SAFETY: as above; the interrupt no longer uses it (PADS_ON is clear: cleared when the player ended, below
    // `feed_pcm_fx`).
    let work = unsafe { &*((pico2plus_synth_firmware::psram::BASE + PADS_WORK_AT) as *const PadsWork) };
    work.stats.report(work.cursor.skipped());
}

/// The pads while the player is up: notes, the blocks they rendered, the cycles that took, and how far ahead of the
/// ring's read point their notes went in (blocks; then `PCM`'s 8 and core 1's block).
struct PadStats {
    notes: u32,
    lead_min: u32,
    lead_max: u32,
    blocks: u32,
    cycles: u64,
    worst: u32,
    /// Blocks rendered too late to mix (the reader had passed them): should stay 0.
    missed: u32,
    /// The longest mix with the doorbell interrupt held off (cycles).
    held: u32,
    /// Times the cursor fell behind while a pad voice sounded (a gap in the pads), and the longest (blocks).
    gaps: u32,
    gap_most: u32,
    /// The most pad voices at once.
    voices: u32,
    /// The longest run of the interrupt (cycles; the doorbell cuts into it, so it may be longer than a block).
    run_most: u32,
}

impl PadStats {
    #[cfg(feature = "storage-sd")]
    const fn new() -> Self {
        PadStats {
            notes: 0,
            lead_min: 0,
            lead_max: 0,
            blocks: 0,
            cycles: 0,
            worst: 0,
            missed: 0,
            held: 0,
            gaps: 0,
            gap_most: 0,
            voices: 0,
            run_most: 0,
        }
    }

    #[cfg(feature = "storage-sd")]
    fn report(&self, skipped: u32) {
        if self.notes == 0 {
            return;
        }
        let pct = |c: u64| {
            c * 100 * u64::from(synth_core::SAMPLE_RATE as u32) / (BLOCK as u64 * u64::from(crate::SYS_CLOCK_HZ))
        };
        let _ = write!(
            Out,
            "dm: pads: {} notes, each into the block {} to {} past the ring's read point (+{} queued for core 1); {} \
             blocks rendered, {} % of their time on average, the worst {} %; {} skipped, {} missed; interrupts held \
             off {} us at most; {} gaps while pads sounded, the longest {} blocks; up to {} pad voices; the \
             interrupt's longest run {} us\r\n",
            self.notes,
            self.lead_min,
            self.lead_max,
            crate::audio::PCM_DEPTH,
            self.blocks,
            pct(self.cycles.checked_div(u64::from(self.blocks)).unwrap_or(0)),
            pct(u64::from(self.worst)),
            skipped,
            self.missed,
            u64::from(self.held) * 1_000_000 / u64::from(crate::SYS_CLOCK_HZ),
            self.gaps,
            self.gap_most,
            self.voices,
            u64::from(self.run_most) * 1_000_000 / u64::from(crate::SYS_CLOCK_HZ)
        );
    }
}

/// The pads' interrupt's memory: where its cursor is, its statistics, and its buffers (a block of audio and sends,
/// and the ring block with them added).
struct PadsWork {
    cursor: LiveCursor,
    stats: PadStats,
    l: [f32; BLOCK],
    r: [f32; BLOCK],
    sends: [[f32; BLOCK]; 2],
    sum: crate::audio::PcmBlock,
}

impl PadsWork {
    #[cfg(feature = "storage-sd")]
    const fn new() -> Self {
        PadsWork {
            cursor: LiveCursor::new(),
            stats: PadStats::new(),
            l: [0.0; BLOCK],
            r: [0.0; BLOCK],
            sends: [[0.0; BLOCK]; 2],
            sum: [[0; BLOCK]; 2],
        }
    }
}

/// Core 0's software interrupt for the pads (below the doorbell, above thread mode; raised by the doorbell after it
/// moved blocks into `PCM`, while `PADS_ON` is set). For every ring block from the pads' cursor up to `PADS_AHEAD`
/// past the read point: the pads' messages taken, a block rendered (only while a pad voice sounds) and added into
/// the ring's block, which `PCM` takes later. Not while flash is written (the PSRAM stops with XIP; flash operations
/// mask this interrupt, and between them `REQUEST` is checked here as the doorbell does).
pub fn pads_irq() {
    if !PADS_ON.load(Ordering::Acquire) || pico2plus_synth_firmware::flash_store::REQUEST.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: while PADS_ON is set the pads' synth (`DM_LIVE_AT`) and work area (`PADS_WORK_AT`) are this
    // interrupt's alone: the player set them up before setting it and reads them only after clearing it, from thread
    // mode, which never runs while this interrupt does (on core 0, the only core that takes it).
    let (pads, w) = unsafe {
        (
            &mut *((pico2plus_synth_firmware::psram::BASE + DM_LIVE_AT) as *mut Sf2Synth<'static>),
            &mut *((pico2plus_synth_firmware::psram::BASE + PADS_WORK_AT) as *mut PadsWork),
        )
    };
    if PADS_KIT.swap(false, Ordering::AcqRel)
        && let Some(f) = kit_font(false)
    {
        pads.reset(f);
        pads.voice_limit = PADS_VOICES;
    }
    let t0 = cortex_m::peripheral::DWT::cycle_count();
    pads_blocks(pads, w);
    let st = &mut w.stats;
    st.run_most = st
        .run_most
        .max(cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0));
}

/// [`pads_irq`]'s work: the pads' messages and blocks up to `PADS_AHEAD` past the read point.
fn pads_blocks(pads: &mut Sf2Synth<'static>, w: &mut PadsWork) {
    let st = &mut w.stats;
    let mut before = w.cursor.skipped();
    while let Some(slot) = w.cursor.next(
        BIG_TAIL.load(Ordering::Acquire),
        BIG_HEAD.load(Ordering::Acquire),
        PADS_MIN,
        PADS_AHEAD,
    ) {
        let passed = w.cursor.skipped().wrapping_sub(before);
        before = w.cursor.skipped();
        if passed > 0 && pads.active() > 0 {
            st.gaps += 1;
            st.gap_most = st.gap_most.max(passed);
        }
        while let Ok((status, d1, d2)) = PADS_IN.try_receive() {
            if status & 0xF0 == 0x90 && d2 > 0 {
                let lead = slot.wrapping_sub(BIG_TAIL.load(Ordering::Relaxed));
                st.lead_min = if st.notes == 0 { lead } else { st.lead_min.min(lead) };
                st.lead_max = st.lead_max.max(lead);
                st.notes += 1;
            }
            pads.handle(status, d1, d2);
        }
        if pads.active() == 0 {
            continue;
        }
        st.voices = st.voices.max(pads.active() as u32);
        let t = cortex_m::peripheral::DWT::cycle_count();
        ovl::sf2_render_fx_held(pads, &mut w.l, &mut w.r, &mut w.sends);
        // The sum is made from the block as it is in the ring (nothing else writes it: the player writes only the
        // block at BIG_HEAD), then written back with the doorbell held off, so `PCM` takes either the block without
        // the pads or with them, never half of it.
        // SAFETY: the block is written (`cursor` gives only blocks before BIG_HEAD) and only read here; the doorbell
        // may read it at the same time (both read).
        let block = unsafe { &*big_slot(slot) };
        for (o, (&x, (&a, &b))) in w.sum[0].iter_mut().zip(block[0].iter().zip(w.l.iter().zip(w.r.iter()))) {
            let (p, q) = unpack(x);
            *o = pack(p + a, q + b);
        }
        let [s0, s1] = &w.sends;
        for (o, (&x, (&a, &b))) in w.sum[1].iter_mut().zip(block[1].iter().zip(s0.iter().zip(s1.iter()))) {
            let (p, q) = unpack(x);
            *o = pack(p + a, q + b);
        }
        let sum = &w.sum;
        let mixed = cortex_m::interrupt::free(|_| {
            let h = cortex_m::peripheral::DWT::cycle_count();
            if slot.wrapping_sub(BIG_TAIL.load(Ordering::Relaxed)) >= PADS_AHEAD {
                return false;
            }
            // SAFETY: the block is written and not yet taken (checked just now, with the doorbell, which takes
            // blocks, held off); nothing else writes it (above).
            unsafe { core::ptr::copy_nonoverlapping(sum, big_slot(slot), 1) };
            st.held = st.held.max(cortex_m::peripheral::DWT::cycle_count().wrapping_sub(h));
            true
        });
        w.l.fill(0.0);
        w.r.fill(0.0);
        w.sends[0].fill(0.0);
        w.sends[1].fill(0.0);
        let took = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t);
        st.blocks += 1;
        st.cycles += u64::from(took);
        st.worst = st.worst.max(took);
        st.missed += u32::from(!mixed);
    }
}

/// The kit loaded during playback becomes the kit (its image's place and checksum).
#[cfg(feature = "storage-sd")]
fn take_next() {
    KIT_AT.store(NEXT_AT.load(Ordering::Acquire), Ordering::Release);
    KIT_LEN.store(NEXT_LEN.load(Ordering::Acquire), Ordering::Release);
    SWAP.store(false, Ordering::Release);
}

/// The player, at a downbeat: the kit loaded meanwhile replaces the one playing (its voices stop: the old image will
/// be written over).
#[cfg(feature = "storage-sd")]
fn swap_kit(synth: &mut Sf2Synth<'static>) {
    let (at, len) = (
        NEXT_AT.load(Ordering::Acquire) as usize,
        NEXT_LEN.load(Ordering::Acquire) as usize,
    );
    if let Some(f) = psram().get(at..at + len).and_then(|b| Font::parse(b).ok()) {
        synth.reset(f);
    }
    take_next();
    PADS_KIT.store(true, Ordering::Release);
}

/// [`Feed`]'s `next`: reads the cue's next pattern from the bank into the state (with the menu's tempo and swing)
/// and submits it; its index and length. A pattern that doesn't read plays as an empty bar (with a console line).
#[cfg(feature = "storage-sd")]
fn submit_next(seq: &mut Sequencer) -> Option<(u8, u64)> {
    let src = bank_src()?;
    with_state(|s| {
        let idx = s.cue.take_next()?;
        let mut res = Ok(());
        // The pattern the grid editor has open comes from the editor (its edits may not be in the bank's text yet).
        let edited = with_editor(|e| (e.index == idx).then(|| s.staged.copy_from(e.grid.pattern())))
            .flatten()
            .is_some();
        let (staged, info) = (&mut s.staged, &mut s.info);
        if !edited {
            on_big_stack(&mut || res = bank::read_pattern(src, usize::from(idx), staged, info));
        }
        if let Err(e) = res {
            let _ = write!(
                Out,
                "dm: pattern {}: {:?} at line {}, column {}\r\n",
                u16::from(idx) + 1,
                e.kind,
                e.line,
                e.column
            );
            s.staged.clear();
        }
        play::apply(
            &mut s.staged,
            TEMPO.load(Ordering::Relaxed) as u16,
            SWING.load(Ordering::Relaxed),
        );
        seq.submit(&s.staged);
        Some((idx, s.staged.length_ticks()))
    })
    .flatten()
}

// ---------------------------------------------------------------------------------------------------------------
// The generator's drums on the kit (SPEC §16.12, PLAN M8.33, DRM-6).
//
// *Generator (synth engines)* with `gen kit`: core 1 plays the drum part outside its voices
// (`Synth::set_outside_part`) and hands the part's notes, each block, to core 0's doorbell (`render_into` →
// `GEN_KIT_NOTES`). The doorbell, after its share of the voices, plays them on the drum machine's kit through an SF2
// synth (in the player area) into the drum part's bus (`gen_kit_job`), which core 1 mixes as the part's: its volume,
// sends and the master apply, and the hits land in the block the sequencer put them in (no ring, no lead: tempo
// changes, MIDI clock and the buttons stay in time with the other parts). The file-player task holds the SF2
// overlay and the synth for it (`gen_kit_play`) while the generator plays.

/// The generator plays its drums on the kit (`gen kit on|<name>`, the menu's Drums row, `/synth.json`
/// `start.drums = "kit"`): wanted. It plays so while `GEN_KIT_ON` is set.
pub static GEN_KIT_WANT: AtomicBool = AtomicBool::new(false);
/// Core 1 plays the drum part outside and hands its notes to core 0 (`render_into`); core 0's doorbell plays them
/// on the kit (`gen_kit_job`). Set by `gen_kit_play` once the kit's synth is ready; cleared (thread mode, which the
/// doorbell interrupt preempts) before the synth is touched again.
pub static GEN_KIT_ON: AtomicBool = AtomicBool::new(false);
/// Core 1 → core 0's doorbell, each block while `GEN_KIT_ON`: the drum part's notes ([`pack_note`]) and how many.
/// Written before `JOB` is published, read after it is taken (its Release/Acquire orders them).
pub static GEN_KIT_NOTES: [AtomicU32; OUTSIDE_MAX] = [const { AtomicU32::new(0) }; OUTSIDE_MAX];
pub static GEN_KIT_COUNT: AtomicU8 = AtomicU8::new(0);
/// Core 0 → core 1: the kit's voices sounding after the last block (the voice split gives core 1 as many 16ths more
/// of the synth's voices, so the cores stay about even).
pub static GEN_KIT_VOICES: AtomicU8 = AtomicU8::new(0);
/// The kit's roles (`kit::image::roles_of`) for the stand-ins (`kit::play::gen_key`).
static GEN_KIT_HAS: AtomicU32 = AtomicU32::new(0);
/// The doorbell's kit work: blocks, the most cycles one took, cycles in all (/64), notes, the most voices.
static GK_BLOCKS: AtomicU32 = AtomicU32::new(0);
static GK_MOST: AtomicU32 = AtomicU32::new(0);
static GK_SUM64: AtomicU32 = AtomicU32::new(0);
static GK_NOTES: AtomicU32 = AtomicU32::new(0);
static GK_VOICES: AtomicU8 = AtomicU8::new(0);
/// The most cycles one block's notes took (the hits' start, before the block's render).
static GK_NOTES_MOST: AtomicU32 = AtomicU32::new(0);

/// The kit's hits made ready (`KitHits`, ~5 KB): in the pads' area (`DM_LIVE_AT`), which only the drum machine's
/// player uses otherwise. The generator's kit plays in the same task (one player at a time), and no MP3 streams
/// while it does (the stream window's top is the pads' area; the kit loader's workspace is below it).
const HITS_AT: usize = DM_LIVE_AT;
const _: () = assert!(core::mem::size_of::<KitHits>() <= DM_LIVE_LEN && HITS_AT.is_multiple_of(16));

/// An outside note in one word (core 1 → core 0).
#[inline(always)]
pub fn pack_note(n: &OutsideNote) -> u32 {
    u32::from_le_bytes([n.frame, n.status, n.data1, n.data2])
}

/// Core 0's doorbell, after its voices (`VoiceJob`): the drum part's notes of this block played on the kit and a
/// block rendered into the part's bus (`l`, `r`, silent until here). True if it holds sound. Not while flash is
/// written (the PSRAM stops with XIP; as `pads_irq`).
pub fn gen_kit_job(l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) -> bool {
    if !GEN_KIT_ON.load(Ordering::Acquire) || pico2plus_synth_firmware::flash_store::REQUEST.load(Ordering::Acquire) {
        return false;
    }
    let t0 = cortex_m::peripheral::DWT::cycle_count();
    // SAFETY: while GEN_KIT_ON is set the synth in the player area is this interrupt's alone: `gen_kit_play` set it
    // up before setting the flag and touches it again only after clearing it, from thread mode, which never runs
    // while this interrupt does (core 0's, the only core that takes it).
    let kit = unsafe { &mut *((pico2plus_synth_firmware::psram::BASE + PLAYER_AT) as *mut Sf2Synth<'static>) };
    // SAFETY: as the synth: `gen_kit_play` made the hits ready before setting GEN_KIT_ON; only read here.
    let hits = unsafe { &*((pico2plus_synth_firmware::psram::BASE + HITS_AT) as *const KitHits) };
    let has = GEN_KIT_HAS.load(Ordering::Relaxed);
    let n = usize::from(GEN_KIT_COUNT.load(Ordering::Relaxed)).min(OUTSIDE_MAX);
    for slot in GEN_KIT_NOTES.iter().take(n) {
        let [frame, status, data1, data2] = slot.load(Ordering::Relaxed).to_le_bytes();
        hits.play(
            kit,
            &OutsideNote {
                frame,
                status,
                data1,
                data2,
            },
            has,
        );
    }
    GK_NOTES_MOST.fetch_max(
        cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0),
        Ordering::Relaxed,
    );
    let voices = kit.active();
    if voices > 0 {
        // No per-channel sends (`prepare_kit`): the part's own apply.
        let mut sends = [[0.0_f32; BLOCK]; 2];
        ovl::sf2_render_fx_held(kit, l, r, &mut sends);
    }
    GEN_KIT_VOICES.store(voices as u8, Ordering::Relaxed);
    let t = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0);
    GK_BLOCKS.fetch_add(1, Ordering::Relaxed);
    GK_MOST.fetch_max(t, Ordering::Relaxed);
    GK_SUM64.fetch_add(t / 64, Ordering::Relaxed);
    GK_NOTES.fetch_add(n as u32, Ordering::Relaxed);
    GK_VOICES.fetch_max(voices as u8, Ordering::Relaxed);
    voices > 0
}

/// The file-player task (`PlayCmd::GenKit`): the kit's synth ready and the route on while the generator plays on the
/// synth engines with its drums on the kit; then off, with a console line of what it took.
#[cfg(feature = "storage-sd")]
pub async fn gen_kit_play() {
    let Some(_overlay) = claim_overlay(Member::Sf2).await else {
        return;
    };
    if !GEN_ON.load(Ordering::Relaxed) || SF_GEN.load(Ordering::Acquire) || !GEN_KIT_WANT.load(Ordering::Relaxed) {
        return;
    }
    let Some(font) = kit_font(true) else {
        let _ = write!(
            Out,
            "gen: the kit isn't loaded (gen kit <name>): the generator's own drums\r\n"
        );
        return;
    };
    STOP_FILE.store(false, Ordering::Relaxed);
    MIDI_PLAYING.store(true, Ordering::Release);
    static EMPTY: Sf2Synth<'static> = Sf2Synth::EMPTY;
    // SAFETY: the player area as in `play_sf2` (one player at a time: this one now); copied from a valid value.
    let kit = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + PLAYER_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        &mut *p
    };
    kit.reset(font);
    kit.voice_limit = play::GEN_KIT_VOICES;
    kit.gain = play::GEN_KIT_GAIN;
    play::prepare_kit(kit);
    let has = synth_core::kit::image::roles_of(&font);
    static NO_HITS: KitHits = KitHits::EMPTY;
    // SAFETY: the pads' area (HITS_AT: aligned, big enough, the asserts), this player's while it plays (see
    // HITS_AT); copied from a valid value.
    let hits = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + HITS_AT) as *mut KitHits;
        core::ptr::copy_nonoverlapping(&NO_HITS, p, 1);
        &mut *p
    };
    // Each role's voice worked out now, so a hit in core 0's doorbell only copies it (PLAN M8.33: a hit through the
    // font took up to ~90,000 cycles there).
    on_big_stack(&mut || hits.prepare(kit, has));
    GEN_KIT_HAS.store(has, Ordering::Relaxed);
    for a in [&GK_BLOCKS, &GK_MOST, &GK_SUM64, &GK_NOTES, &GK_NOTES_MOST] {
        a.store(0, Ordering::Relaxed);
    }
    GK_VOICES.store(0, Ordering::Relaxed);
    GEN_KIT_COUNT.store(0, Ordering::Relaxed);
    GEN_KIT_ON.store(true, Ordering::Release);
    let name = with_state(|s| s.kit.clone()).unwrap_or_default();
    let name = synth_core::kit::load::kit_shown(&name, false);
    let _ = write!(Out, "gen: the drums play on {name} ({} hits ready)\r\n", hits.count());
    ui_screen::redraw_soon();
    while GEN_ON.load(Ordering::Relaxed)
        && !SF_GEN.load(Ordering::Acquire)
        && !STOP_FILE.load(Ordering::Relaxed)
        && GEN_KIT_WANT.load(Ordering::Relaxed)
    {
        Timer::after_millis(20).await;
    }
    GEN_KIT_ON.store(false, Ordering::Release);
    GEN_KIT_VOICES.store(0, Ordering::Relaxed);
    MIDI_PLAYING.store(false, Ordering::Release);
    let blocks = GK_BLOCKS.load(Ordering::Relaxed).max(1);
    let _ = write!(
        Out,
        "gen: the kit off ({} notes, up to {} voices; core 0 {} cycles a block on average, {} at most, its notes {} at most)\r\n",
        GK_NOTES.load(Ordering::Relaxed),
        GK_VOICES.load(Ordering::Relaxed),
        u64::from(GK_SUM64.load(Ordering::Relaxed)) * 64 / u64::from(blocks),
        GK_MOST.load(Ordering::Relaxed),
        GK_NOTES_MOST.load(Ordering::Relaxed)
    );
    ui_screen::redraw_soon();
}

#[cfg(feature = "storage-sd")]
/// The SD task (`Card::GenKit`): the kit named (or the drum machine's) loaded unless it is, then the route started
/// if the generator plays on the synth engines.
async fn gen_kit_here(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, ws: &mut ArchiveSlot, name: &str) {
    let name = if name.is_empty() {
        with_state(|s| {
            if s.kit.is_empty() {
                s.kit_want.clone()
            } else {
                s.kit.clone()
            }
        })
        .unwrap_or_default()
    } else {
        load::kit_key(name)
    };
    if name.is_empty() {
        let _ = write!(Out, "gen: no kit: gen kit <name> (dm kits lists them)\r\n");
        ui_screen::menu_error(format_args!("no kit: pick one (gen kit <name>)"));
        GEN_KIT_WANT.store(false, Ordering::Relaxed);
        return;
    }
    let loaded = with_state(|s| s.kit == name).unwrap_or(false) && kit_font(true).is_some();
    if !loaded && !crate::sd::Apart(load_kit(bus, vm, ws, &name)).await {
        GEN_KIT_WANT.store(false, Ordering::Relaxed);
        return;
    }
    if GEN_ON.load(Ordering::Relaxed) && !SF_GEN.load(Ordering::Acquire) && GEN_KIT_WANT.load(Ordering::Relaxed) {
        PLAY_CMD.signal(PlayCmd::GenKit);
    }
}

/// The generator's drums on the kit (`kit`: `name`, or the drum machine's when empty) or its own. With the
/// generator on the synth engines playing, at once.
pub fn gen_kit_set(kit: bool, name: &str) {
    GEN_KIT_WANT.store(kit, Ordering::Relaxed);
    if kit && SF_GEN.load(Ordering::Acquire) {
        // Loading would stop the font's or SID's generator (its font areas): the kit waits for the engines'.
        gen_started(false);
    } else if kit {
        card(Card::GenKit(short_name(name)));
    } else if GEN_KIT_ON.load(Ordering::Relaxed) {
        let _ = write!(Out, "gen: the generator's own drums\r\n");
    }
    ui_screen::redraw_soon();
}

/// The generator started on the synth engines (`GenCmd::Play`): its drums on the kit if wanted. Through a font or
/// the SID the kit isn't played (SPEC §16.12: after 1.0).
pub fn gen_started(engines: bool) {
    if !GEN_KIT_WANT.load(Ordering::Relaxed) {
        return;
    }
    if engines {
        card(Card::GenKit(String::new()));
    } else {
        let _ = write!(
            Out,
            "gen: the kit plays the drums of the synth engines' generator only: the font's or SID's own drums\r\n"
        );
    }
}

/// `/synth.json` (start-up): `start.drums = "kit"`.
#[cfg(feature = "storage-sd")]
pub fn gen_kit_settings(kit: bool) {
    GEN_KIT_WANT.store(kit, Ordering::Relaxed);
}

/// Console `gen kit [on|off|<name>]`.
pub fn gen_kit_command(arg: &str) {
    match arg.trim() {
        "" => {
            let name = with_state(|s| s.kit.clone()).unwrap_or_default();
            let _ = write!(
                Out,
                "gen kit: {} ({}; kit loaded: {})\r\n",
                if GEN_KIT_WANT.load(Ordering::Relaxed) {
                    "on"
                } else {
                    "off"
                },
                if GEN_KIT_ON.load(Ordering::Relaxed) {
                    "playing"
                } else {
                    "not playing"
                },
                synth_core::kit::load::kit_shown(if name.is_empty() { "none" } else { name.as_str() }, false)
            );
        }
        "on" => gen_kit_set(true, ""),
        "off" => gen_kit_set(false, ""),
        name => gen_kit_set(true, name),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The console, the menu and the buttons.

/// What the SD task does for the drum machine (card work).
// Without a card (`storage-sd` off) the no-card task refuses these without reading them (`sd::nocard_task`).
#[cfg_attr(not(feature = "storage-sd"), allow(dead_code))]
pub enum Card {
    /// Load this kit (a map's name, or a folder in `/synth/kits/`).
    Kit(String<NAME_MAX>),
    /// Load this bank (a path on the card; empty: the factory bank; `USER`: the User bank in flash).
    Bank(Path),
    /// The Kit row's next, previous or by-letter kit; the Bank row's next or previous bank.
    StepKit(Step),
    StepBank(Step),
    /// List the card's kits on the console.
    Kits,
    /// Show a kit's roles.
    Map(String<NAME_MAX>),
    /// Load what is missing (the kit, the bank), then play.
    Start,
    /// Save the bank's text as the User bank (in the board's flash, not the card).
    Save,
    /// The generator's drums on this kit (empty: the drum machine's): loaded if it isn't, then played
    /// (`gen_kit_here`, SPEC §16.12).
    GenKit(String<NAME_MAX>),
}

/// Asks the SD task (a streaming MP3 or Ogg file, or a network stream, holds it: stopped first). The font's or SID's
/// generator player doesn't hold it (it runs in the player task): left alone here, as `STOP_FILE` would end it and
/// the generator then took over on the synth engines; what needs it stopped stops the generator itself.
fn card(c: Card) {
    if MP3_STREAMING.load(Ordering::Relaxed) || crate::netaudio::PLAYING.load(Ordering::Relaxed) {
        STOP_FILE.store(true, Ordering::Relaxed);
    }
    SD_CMD.signal(SdCmd::Drum(c));
}

/// `start` asked for the player (`Card::Start`): done before the SD task's next drum command if that one took
/// `SD_CMD` first (a signal keeps only the last: a Kit step right after *Drums* would have lost the start).
static START_PENDING: AtomicBool = AtomicBool::new(false);

/// A kit's name as the screens show it: "(built in)" for one from flash (`small`: the LCD's `+`; owner).
fn kit_shown_text(kit: &str, small: bool) -> String<{ NAME_MAX + 12 }> {
    let mut t = String::new();
    let _ = write!(t, "{}", synth_core::kit::load::kit_shown(kit, small));
    t
}

fn short_name(s: &str) -> String<NAME_MAX> {
    let mut n = String::new();
    for c in s.trim().chars() {
        if n.push(c).is_err() {
            break;
        }
    }
    n
}

/// `dm start`, the menu's *Drum machine*, `start.source = drums`: starts the player, or its patterns again if it
/// is up with them stopped.
pub fn start() {
    if !PLAYING.load(Ordering::Relaxed) {
        // The drum machine and the generator never play together: any generator (engines, font, SID)
        // stops now, without the engines taking over (`GenCmd::Stop`; a big font's sample load in the SD task is
        // cut short with it), even if no kit is loaded yet; `start_here` waits for it.
        if crate::generator::GEN_ON.load(Ordering::Relaxed) {
            crate::generator::GEN_CMD.signal(crate::generator::GenCmd::Stop);
        }
        START_PENDING.store(true, Ordering::Relaxed);
        card(Card::Start);
    } else if !RUNNING.load(Ordering::Relaxed) {
        SEQ_CMD.store(SEQ_START, Ordering::Relaxed);
    }
}

/// `dm stop`, button 1 long: the patterns stop and the player stays up for the pads; again (patterns stopped), the
/// player stops.
pub fn stop() {
    if !PLAYING.load(Ordering::Relaxed) {
        return;
    }
    if RUNNING.load(Ordering::Relaxed) {
        SEQ_CMD.store(SEQ_STOP, Ordering::Relaxed);
    } else {
        STOP_FILE.store(true, Ordering::Relaxed);
        PLAY_CMD.signal(PlayCmd::Stop);
    }
}

/// Button: the pattern after the one playing, from the next pattern on.
pub fn next_pattern() {
    let playing = PLAYING_IDX.load(Ordering::Relaxed);
    with_state(|s| s.cue.step(playing));
    let _ = write!(Out, "dm: next pattern\r\n");
}

/// Button: the bank's next fill, once, at the next pattern.
pub fn fill() {
    let playing = PLAYING_IDX.load(Ordering::Relaxed);
    match with_state(|s| s.cue.fill(playing)).flatten() {
        Some(f) => {
            let _ = write!(Out, "dm: fill (pattern {})\r\n", u16::from(f) + 1);
        }
        None => {
            let _ = write!(Out, "dm: the bank has no fill\r\n");
        }
    }
}

/// Picks pattern `index` (0-based).
fn pick_pattern(index: u8) {
    with_state(|s| s.cue.select(index));
    if !PLAYING.load(Ordering::Relaxed) {
        PLAYING_IDX.store(with_state(|s| s.cue.selected()).unwrap_or(0), Ordering::Relaxed);
    }
}

/// Picks chain `number` (1-based; 0: none); false if the bank has no such chain.
fn pick_chain(number: u8) -> bool {
    if number == 0 {
        with_state(|s| {
            let sel = s.cue.selected();
            s.cue.select(sel);
            s.chain_name.clear();
        });
        return true;
    }
    let Some(src) = bank_src() else {
        return false;
    };
    let mut chain = Chain::default();
    if bank::read_chain(src, usize::from(number - 1), &mut chain).is_err() {
        return false;
    }
    with_state(|s| {
        s.cue.set_chain(number, &chain.seq);
        s.chain_name = chain.name.clone();
    });
    true
}

fn set_tempo(bpm: u16) {
    TEMPO.store(u32::from(bpm), Ordering::Relaxed);
    TEMPO_GEN.fetch_add(1, Ordering::Relaxed);
}

fn set_swing(pct: u8) {
    SWING.store(pct, Ordering::Relaxed);
    TEMPO_GEN.fetch_add(1, Ordering::Relaxed);
}

/// A menu row (SPEC §16.8).
pub fn menu_action(a: DrumAction) {
    match a {
        DrumAction::KitStep(d) => card(Card::StepKit(if d < 0 { Step::Previous } else { Step::Next })),
        DrumAction::KitJump(c) => card(Card::StepKit(Step::Letter(c))),
        DrumAction::LoadKit => {
            let name = with_state(|s| {
                if s.kit_pick.is_empty() {
                    s.kit.clone()
                } else {
                    s.kit_pick.clone()
                }
            })
            .unwrap_or_default();
            if name.is_empty() {
                ui_screen::menu_error(format_args!("no kit on the card's list yet: Left/Right picks one"));
            } else {
                card(Card::Kit(name));
            }
        }
        DrumAction::BankStep(d) => card(Card::StepBank(if d < 0 { Step::Previous } else { Step::Next })),
        DrumAction::LoadBank => {
            let path = with_state(|s| {
                if s.bank_pick.is_empty() {
                    s.bank.clone()
                } else {
                    s.bank_pick.clone()
                }
            })
            .unwrap_or_default();
            card(Card::Bank(if path.as_str() == FACTORY { Path::new() } else { path }));
        }
        DrumAction::Pattern(i) => pick_pattern(i),
        DrumAction::Chain(n) => {
            if !pick_chain(n) {
                ui_screen::menu_error(format_args!("no chain {n} in this bank"));
            }
        }
        DrumAction::Tempo(bpm) => set_tempo(bpm.clamp(play::TEMPO_MIN, play::TEMPO_MAX)),
        DrumAction::Swing(s) => set_swing(s.clamp(play::SWING_MIN, play::SWING_MAX)),
        DrumAction::Edit => edit(),
        DrumAction::Pads => pads(),
        DrumAction::GenKit => gen_kit_set(!GEN_KIT_WANT.load(Ordering::Relaxed), ""),
    }
}

/// The menu's snapshot of the drum machine.
pub fn info(d: &mut DrumInfo) {
    let playing_idx = PLAYING_IDX.load(Ordering::Relaxed);
    with_state(|s| {
        d.kit = s.kit.clone();
        d.kit_pick = s.kit_pick.clone();
        let file = |p: &Path, out: &mut String<NAME_MAX>| {
            out.clear();
            let name = if p.is_empty() {
                FACTORY
            } else {
                p.rsplit('/').next().unwrap_or(p)
            };
            for c in name.chars() {
                if out.push(c).is_err() {
                    break;
                }
            }
        };
        file(&s.bank, &mut d.bank);
        if s.bank_pick.is_empty() {
            d.bank_pick.clear();
        } else {
            file(&s.bank_pick, &mut d.bank_pick);
        }
        let idx = if PLAYING.load(Ordering::Relaxed) {
            playing_idx
        } else {
            s.cue.selected()
        };
        if s.name_of != idx && bank_intact() {
            s.name_of = idx;
            let mut n = String::new();
            if let Some(src) = bank_src() {
                let _ = bank::pattern_name(src, usize::from(idx), &mut n);
            }
            s.name = n;
        }
        d.pattern = idx;
        d.patterns = s.cue.patterns();
        d.pattern_name.clear();
        let _ = d.pattern_name.push_str(&s.name);
        d.chain = s.cue.chain();
        d.chains = s.chains;
        d.chain_name.clear();
        let _ = d.chain_name.push_str(&s.chain_name);
    });
    d.bpm = match TEMPO.load(Ordering::Relaxed) {
        0 => (BPM_NOW.load(Ordering::Relaxed) / 100) as u16,
        t => t as u16,
    };
    d.swing = match SWING.load(Ordering::Relaxed) {
        0 => with_state(|s| (s.staged.swing_permille / 10) as u8)
            .unwrap_or(50)
            .max(50),
        s => s,
    };
    d.loading = LOADING.load(Ordering::Relaxed);
    d.gen_kit = GEN_KIT_WANT.load(Ordering::Relaxed);
}

/// Console `dm …` (SPEC §16.8).
pub fn command(rest: &str) {
    let rest = rest.trim();
    let (word, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    let arg = arg.trim();
    match word {
        "" | "status" => status(),
        // `builtin:<name>` or `<name> (built in)`: the built-in kit, whatever the card has (owner).
        "kit" if !arg.is_empty() => card(Card::Kit(synth_core::kit::load::kit_key(arg))),
        "kits" => card(Card::Kits),
        "map" if !arg.is_empty() => card(Card::Map(short_name(arg))),
        "bank" if !arg.is_empty() => {
            if arg.eq_ignore_ascii_case("factory") {
                card(Card::Bank(Path::new()));
            } else if arg.eq_ignore_ascii_case(USER) {
                let mut p = Path::new();
                let _ = p.push_str(USER);
                card(Card::Bank(p));
            } else {
                let mut p = Path::new();
                let ok = if arg.contains('/') {
                    p.push_str(arg.trim_start_matches('/')).is_ok()
                } else {
                    p.push_str(BANKS).is_ok() && p.push('/').is_ok() && p.push_str(arg).is_ok()
                };
                if ok {
                    card(Card::Bank(p));
                } else {
                    let _ = write!(Out, "err dm bank: path too long\r\n");
                }
            }
        }
        "pat" | "pattern" => match arg.parse::<u16>() {
            Ok(n) if (1..=u16::from(with_state(|s| s.cue.patterns()).unwrap_or(0))).contains(&n) => {
                pick_pattern((n - 1) as u8);
                let _ = write!(Out, "dm: pattern {n}\r\n");
            }
            _ => {
                let _ = write!(
                    Out,
                    "err dm pat 1..{}\r\n",
                    with_state(|s| s.cue.patterns()).unwrap_or(0)
                );
            }
        },
        "chain" => {
            let n = if arg == "off" { Some(0) } else { arg.parse::<u8>().ok() };
            match n {
                Some(n) if pick_chain(n) => {
                    let _ = write!(Out, "dm: chain {}\r\n", if n == 0 { "off" } else { arg });
                }
                _ => {
                    let _ = write!(Out, "err dm chain 1..{}|off\r\n", with_state(|s| s.chains).unwrap_or(0));
                }
            }
        }
        "tempo" => match arg.parse::<u16>() {
            _ if arg == "off" => set_tempo(0),
            Ok(b) if (play::TEMPO_MIN..=play::TEMPO_MAX).contains(&b) => set_tempo(b),
            _ => {
                let _ = write!(Out, "err dm tempo 60..200|off\r\n");
            }
        },
        "swing" => match arg.parse::<u8>() {
            _ if arg == "off" => set_swing(0),
            Ok(s) if (play::SWING_MIN..=play::SWING_MAX).contains(&s) => set_swing(s),
            _ => {
                let _ = write!(Out, "err dm swing 50..75|off\r\n");
            }
        },
        "start" => start(),
        "stop" => stop(),
        "next" => next_pattern(),
        "fill" => fill(),
        "edit" => edit(),
        "pads" => pads(),
        "save" => save(),
        _ => {
            let _ = write!(
                Out,
                "err dm [status|kit <name>|kits|map <kit>|bank <file>|factory|user|pat <n>|chain <n>|off|tempo <bpm>|off|\
                 swing <%>|off|start|stop|next|fill|edit|pads|save]\r\n"
            );
        }
    }
}

/// `dm`: what the drum machine has and does.
fn status() {
    let mut d = DrumInfo::default();
    info(&mut d);
    let _ = write!(
        Out,
        "dm: {}; kit {}; bank {}; pattern {}/{} {}; chain {}; {} BPM{}, swing {} %{}\r\n",
        if RUNNING.load(Ordering::Relaxed) {
            "playing"
        } else if PLAYING.load(Ordering::Relaxed) {
            "stopped, the pads play the kit"
        } else {
            "stopped"
        },
        synth_core::kit::load::kit_shown(if d.kit.is_empty() { "(none)" } else { d.kit.as_str() }, false),
        d.bank,
        u16::from(d.pattern) + 1,
        d.patterns,
        d.pattern_name,
        if d.chain == 0 { "off" } else { d.chain_name.as_str() },
        d.bpm,
        if TEMPO.load(Ordering::Relaxed) == 0 {
            " (the pattern's)"
        } else {
            ""
        },
        d.swing,
        if SWING.load(Ordering::Relaxed) == 0 {
            " (the pattern's)"
        } else {
            ""
        },
    );
}

// ---------------------------------------------------------------------------------------------------------------
// The SD task.

/// The SD task's working memory for a kit (in the MP3 decoder's region, see the module header).
#[cfg(feature = "storage-sd")]
struct Work {
    map: KitMap,
    /// Each role's WAV: in the zip (`loc`) or its file's size.
    files: [File; ROLES],
    image: MaybeUninit<KitImage<'static>>,
    /// A map's text, a listing's text.
    text: [u8; TEXT],
    /// A folder's WAV names for `map_by_name`: the names one after another, and where each is.
    names: [(u16, u8); load_names::MAX],
    pool: [u8; POOL],
    /// The zip's directory, read ahead (`Cached`).
    cache: [u8; CACHE],
}

#[cfg(feature = "storage-sd")]
const CACHE: usize = 8192;
/// A WAV inflated this much at a time while the player plays (~16 ms of core 0 at the board's ~1 MB/s).
#[cfg(feature = "storage-sd")]
const PIECE: usize = 16 * 1024;

#[cfg(feature = "storage-sd")]
/// An archive on the card read through a read-ahead buffer: `Archive::list` reads the zip's directory in pieces of 46
/// bytes and a name, each a card call otherwise (the IV zip's directory is ~0.8 MB); an entry's local header and its
/// first deflate input come from one read, so the card seeks once per WAV. Reads over half the buffer go straight to
/// the card.
struct Cached<'r, 'a, 'b> {
    rd: sd::ArchiveReader<'a, 'b>,
    buf: &'r mut [u8],
    at: u64,
    len: usize,
}

#[cfg(feature = "storage-sd")]
impl ReadAt for Cached<'_, '_, '_> {
    fn size(&self) -> u64 {
        self.rd.size()
    }

    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<usize, ReadError> {
        if out.len() > self.buf.len() / 2 {
            return self.rd.read_at(offset, out);
        }
        if offset < self.at || offset >= self.at + self.len as u64 {
            let mut n = 0;
            while n < self.buf.len() {
                let k = self
                    .rd
                    .read_at(offset + n as u64, self.buf.get_mut(n..).unwrap_or(&mut []))?;
                if k == 0 {
                    break;
                }
                n += k;
            }
            (self.at, self.len) = (offset, n);
        }
        let from = (offset - self.at) as usize;
        let piece = self.buf.get(from..self.len).unwrap_or(&[]);
        let k = piece.len().min(out.len());
        out.get_mut(..k)
            .unwrap_or(&mut [])
            .copy_from_slice(piece.get(..k).unwrap_or(&[]));
        Ok(k)
    }
}

#[cfg(feature = "storage-sd")]
/// Opens the archive file `path` on the card and calls `f` with a read-ahead reader of it.
fn with_zip<R>(
    bus: &sd::Bus,
    vm: &sd::Volumes<'_>,
    path: &str,
    buf: &mut [u8],
    f: impl FnOnce(&mut Cached<'_, '_, '_>) -> Result<R, synth_core::fs::archive::ArchiveError>,
) -> Result<R, ArcFail> {
    let file = sd::OpenFile::open(bus, vm, path).map_err(ArcFail::Sd)?;
    let mut c = Cached {
        rd: sd::ArchiveReader::new(vm, &file),
        buf,
        at: 0,
        len: 0,
    };
    let r = f(&mut c).map_err(ArcFail::from);
    file.close(vm);
    r
}

mod load_names {
    /// The most WAVs of a folder kit looked at (`kit::map::FILES_MAX` is 640; a drum machine has far fewer).
    #[cfg(feature = "storage-sd")]
    pub const MAX: usize = 400;
}

#[cfg(feature = "storage-sd")]
const TEXT: usize = 0x3000;
#[cfg(feature = "storage-sd")]
const POOL: usize = 0x5800;

#[derive(Clone, Copy)]
#[cfg(feature = "storage-sd")]
struct File {
    loc: Location,
    found: bool,
    size: u32,
}

#[cfg(feature = "storage-sd")]
const WORK_LEN: usize = pico2plus_synth_firmware::psram::BSS_AT - MP3_DEC_AT;
#[cfg(feature = "storage-sd")]
const _: () = assert!(core::mem::size_of::<Work>() <= WORK_LEN && core::mem::align_of::<Work>() <= 16);

/// The working memory, zeroed (every field is valid all-zero but `image`, which is written before it is read).
#[cfg(feature = "storage-sd")]
fn work() -> &'static mut Work {
    let p = (pico2plus_synth_firmware::psram::BASE + MP3_DEC_AT) as *mut Work;
    // SAFETY: the MP3 decoder's region (its own, above the loading area: the assert above), which only the SD task
    // uses (the MP3 player or this, one command at a time); all-zero bytes are a valid `Work` but for `image`
    // (MaybeUninit); the PSRAM is up (the SD task runs only then).
    unsafe {
        core::ptr::write_bytes(p.cast::<u8>(), 0, core::mem::size_of::<Work>());
        &mut *p
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task: one of `Card`'s commands.
pub async fn sd_command(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, c: &Card, ws: &mut ArchiveSlot) {
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "dm: no PSRAM\r\n");
        return;
    }
    // A start that a later command took the place of (`START_PENDING`): first.
    if START_PENDING.swap(false, Ordering::Relaxed) && !matches!(c, Card::Start) {
        crate::sd::Apart(start_here(bus, vm, ws)).await;
    }
    match c {
        Card::Kit(name) => {
            if crate::sd::Apart(load_kit(bus, vm, ws, name)).await {
                with_state(|s| s.kit_pick.clear());
            }
            // The generator's drums were on the kit (loading ended them): on the new one.
            if GEN_KIT_WANT.load(Ordering::Relaxed) && GEN_ON.load(Ordering::Relaxed) && !SF_GEN.load(Ordering::Acquire)
            {
                PLAY_CMD.signal(PlayCmd::GenKit);
            }
        }
        Card::Bank(path) => {
            load_bank(bus, vm, path).await;
        }
        Card::StepKit(step) => step_kit(bus, vm, *step),
        Card::StepBank(step) => step_bank(bus, vm, *step),
        Card::Kits => crate::sd::Apart(list_kits(bus, vm)).await,
        Card::Map(name) => crate::sd::Apart(show_map(bus, vm, load::builtin_kit(name).1)).await,
        Card::Start => crate::sd::Apart(start_here(bus, vm, ws)).await,
        Card::Save => crate::sd::Apart(save_bank()).await,
        Card::GenKit(name) => crate::sd::Apart(gen_kit_here(bus, vm, ws, name)).await,
    }
    ui_screen::redraw_soon();
}

#[cfg(feature = "storage-sd")]
/// `Card::Start`: the bank and the kit made ready (loaded again if a file was loaded over them), then play.
async fn start_here(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, ws: &mut ArchiveSlot) {
    START_PENDING.store(false, Ordering::Relaxed);
    if PLAYING.load(Ordering::Relaxed) {
        return;
    }
    // One player at a time: any generator first (as `GenCmd::Stop`: no takeover by the synth engines, which
    // `stop_files` alone caused when it ended the font's player), then any file.
    stop_generator().await;
    stop_files().await;
    // The bank: the card's again if its text was written over; the one `/synth.json` names at the first start.
    let (bank, want) = with_state(|s| (s.bank.clone(), s.bank_pick.clone())).unwrap_or_default();
    if !bank.is_empty() && !bank_intact() {
        let _ = write!(Out, "dm: reading the bank again\r\n");
        load_bank(bus, vm, &bank).await;
    } else if bank.is_empty() && !bank_intact() {
        // The factory bank, edited in the PSRAM and written over since: the factory's own again.
        let _ = write!(
            Out,
            "dm: the edited factory bank was written over: the factory bank again\r\n"
        );
        load_bank(bus, vm, &bank).await;
    } else if bank.is_empty() && BANK_TEXT_LEN.load(Ordering::Relaxed) == 0 && !want.is_empty() && want != FACTORY {
        load_bank(bus, vm, &want).await;
    }
    if kit_font(true).is_none() {
        let name = with_state(|s| {
            if s.kit.is_empty() {
                s.kit_want.clone()
            } else {
                s.kit.clone()
            }
        })
        .unwrap_or_default();
        if name.is_empty() {
            let _ = write!(Out, "dm: no kit: pick one (dm kit <name>, dm kits lists them)\r\n");
            ui_screen::menu_error(format_args!("no kit: pick one on the Kit row"));
            EDIT_WANT.store(false, Ordering::Relaxed);
            return;
        }
        if KIT_LEN.load(Ordering::Relaxed) != 0 {
            let _ = write!(Out, "dm: the kit's image was written over: loading it again\r\n");
        }
        if !crate::sd::Apart(load_kit(bus, vm, ws, &name)).await {
            EDIT_WANT.store(false, Ordering::Relaxed);
            return;
        }
    }
    PLAY_CMD.signal(PlayCmd::Drums);
}

/// `/synth/kits/<rest>` as a card path (false: too long).
#[cfg(feature = "storage-sd")]
fn kits_path(p: &mut Path, parts: &[&str]) -> bool {
    p.clear();
    if p.push_str(KITS).is_err() {
        return false;
    }
    parts.iter().all(|s| p.push('/').is_ok() && p.push_str(s).is_ok())
}

/// The map's file name for a kit: `<kit>.json`.
#[cfg(feature = "storage-sd")]
fn map_path(p: &mut Path, kit: &str) -> bool {
    let mut file: String<{ NAME_MAX + 5 }> = String::new();
    file.push_str(kit).is_ok() && file.push_str(".json").is_ok() && kits_path(p, &["maps", &file])
}

/// A WAV file's name (any case), and not a hidden or system one (`._x.wav`, `__MACOSX`).
#[cfg(feature = "storage-sd")]
fn is_wav(name: &str) -> bool {
    !name.starts_with('.')
        && !name.starts_with('_')
        && name.len() > 4
        && name
            .get(name.len() - 4..)
            .is_some_and(|e| e.eq_ignore_ascii_case(".wav"))
}

#[cfg(feature = "storage-sd")]
/// Reads kit `name`'s map into `w.map`: its map file, or its folder mapped by name. Not inlined (its frames stay out of
/// the loader's); the parsing and mapping on the PSRAM stack (`map_by_name` takes ~5 KB).
#[inline(never)]
fn read_map(bus: &sd::Bus, vm: &sd::Volumes<'_>, name: &str, w: &mut Work) -> Result<(), &'static str> {
    let mut path = Path::new();
    if !map_path(&mut path, name) {
        return Err("the name is too long");
    }
    w.map.clear();
    match sd::read_into(bus, vm, &path, &mut w.text) {
        Ok((len, got)) if len as usize <= TEXT => {
            let (map, text) = (&mut w.map, &w.text);
            let mut r = Ok(());
            on_big_stack(&mut || r = map.parse_into(text.get(..got).unwrap_or(&[])));
            return r.map_err(|e| {
                let _ = write!(Out, "dm: /{path}: {e}\r\n");
                "its map has an error (the console says where)"
            });
        }
        Ok(_) => return Err("its map is too long"),
        Err(sd::SdError::NotFound) => {}
        Err(e) => {
            let _ = write!(Out, "dm: /{path}: {e:?}\r\n");
            return Err("its map can't be read");
        }
    }
    // No map: the folder `/synth/kits/<name>`, its WAVs and those of its subfolders (categories), mapped by name.
    if !kits_path(&mut path, &[name]) {
        return Err("the name is too long");
    }
    let (names, pool) = (&mut w.names, &mut w.pool);
    let mut n = 0usize;
    let mut used = 0usize;
    let mut add = |prefix: &str, file: &str| {
        let len = prefix.len() + usize::from(!prefix.is_empty()) + file.len();
        if n >= names.len() || used + len > pool.len() || len > usize::from(u8::MAX) {
            return;
        }
        let at = used;
        for part in [prefix, if prefix.is_empty() { "" } else { "/" }, file] {
            if let Some(d) = pool.get_mut(used..used + part.len()) {
                d.copy_from_slice(part.as_bytes());
            }
            used += part.len();
        }
        if let Some(slot) = names.get_mut(n) {
            *slot = (at as u16, len as u8);
            n += 1;
        }
    };
    let mut subs: heapless::Vec<String<NAME_MAX>, 16> = heapless::Vec::new();
    let listed = sd::list(bus, vm, &path, |entry, _, dir| {
        let mut e: String<NAME_MAX> = String::new();
        if write!(e, "{entry}").is_err() {
            return;
        }
        if dir {
            let hidden = e.starts_with('.') || e.starts_with('_');
            if !hidden && !contains_ignore_case(&e, "loop") {
                let _ = subs.push(e);
            }
        } else if is_wav(&e) {
            add("", &e);
        }
    });
    if let Err(e) = listed {
        let _ = write!(Out, "dm: /{path}: {e:?}\r\n");
        return Err(if matches!(e, sd::SdError::NotFound) {
            "no such kit (no map, no folder)"
        } else {
            "its folder can't be read"
        });
    }
    let mut sub_path = Path::new();
    for sub in &subs {
        if kits_path(&mut sub_path, &[name, sub]) {
            let _ = sd::list(bus, vm, &sub_path, |entry, _, dir| {
                let mut e: String<NAME_MAX> = String::new();
                if !dir && write!(e, "{entry}").is_ok() && is_wav(&e) {
                    add(sub, &e);
                }
            });
        }
    }
    if n == 0 {
        return Err("no WAVs in its folder");
    }
    // The names as `&str`s, in the text area (8 bytes each).
    const _: () = assert!(load_names::MAX * 8 <= TEXT);
    let strs = w.text.as_mut_ptr().cast::<&str>();
    for (i, &(at, len)) in w.names.iter().take(n).enumerate() {
        let s = w
            .pool
            .get(usize::from(at)..usize::from(at) + usize::from(len))
            .and_then(|b| core::str::from_utf8(b).ok())
            .unwrap_or("");
        // SAFETY: `text` holds `MAX` of them (the assert), 4-byte aligned (`Work` is), written before they are read.
        unsafe { strs.add(i).write_unaligned(s) };
    }
    // SAFETY: the first `n` were written just above; `pool` isn't changed while they are used.
    let files: &[&str] = unsafe { core::slice::from_raw_parts(strs, n) };
    let map = &mut w.map;
    on_big_stack(&mut || map.map_by_name(name, files));
    map.name.clear();
    let _ = map.name.push_str(name);
    map.source.clear();
    map.folder.clear();
    let _ = map.folder.push_str(name);
    let _ = write!(Out, "dm: {name}: no map, mapped by name from {n} WAVs\r\n");
    Ok(())
}

/// Whether `name` contains `word` in any case (ASCII).
#[cfg(feature = "storage-sd")]
fn contains_ignore_case(name: &str, word: &str) -> bool {
    name.as_bytes()
        .windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

/// A map file's kit name: `name` without `.json` (any case), or `None`.
#[cfg(feature = "storage-sd")]
fn json_stem(name: &str) -> Option<&str> {
    let at = name.len().checked_sub(5)?;
    let ext = name.get(at..)?;
    (ext.eq_ignore_ascii_case(".json") && !name.starts_with('.') && at > 0)
        .then(|| name.get(..at))
        .flatten()
}

/// The zip's or folder's path for the map's files (`/synth/kits/<source>` or `/synth/kits/<folder>/…`).
#[cfg(feature = "storage-sd")]
fn source_path(map: &KitMap, p: &mut Path) -> bool {
    if map.source.is_empty() {
        kits_path(p, &[&map.folder])
    } else {
        kits_path(p, &[&map.source])
    }
}

#[cfg(feature = "storage-sd")]
/// Finds each mapped role's WAV: in the zip (one pass over its directory) or as a file (its size). Returns how many
/// were found; a missing one gets a console line and is left out.
#[inline(never)]
fn find_files(bus: &sd::Bus, vm: &sd::Volumes<'_>, ws: &mut ArchiveSlot, w: &mut Work) -> Result<usize, &'static str> {
    let mut path = Path::new();
    if !source_path(&w.map, &mut path) {
        return Err("its path is too long");
    }
    let (map, files) = (&w.map, &mut w.files);
    if map.source.is_empty() {
        let mut file_path = Path::new();
        for r in Role::ALL {
            let f = map.file(r);
            if f.is_empty() {
                continue;
            }
            if !kits_path(&mut file_path, &[&map.folder, f]) {
                continue;
            }
            match sd::OpenFile::open(bus, vm, &file_path) {
                Ok(file) => {
                    if let Some(e) = files.get_mut(r.index()) {
                        e.size = file.len;
                        e.found = true;
                    }
                    file.close(vm);
                }
                Err(e) => {
                    let _ = write!(Out, "dm: {}: /{file_path}: {e:?}\r\n", r.name());
                }
            }
        }
    } else {
        let Some(aws) = archive_ws(ws) else {
            return Err("no PSRAM");
        };
        let folder = map.folder.as_bytes();
        let wanted = Role::ALL.iter().filter(|r| !map.file(**r).is_empty()).count();
        let mut got = 0usize;
        let cache = &mut w.cache;
        let r = with_zip(bus, vm, &path, cache, |rd| {
            let name = path.rsplit('/').next().unwrap_or(&path).as_bytes();
            Archive::open(rd, aws, name)?.list(rd, aws, |e| {
                let n = e.name;
                if e.name_truncated || !n.starts_with(folder) || n.get(folder.len()) != Some(&b'/') {
                    return true;
                }
                let rest = n.get(folder.len() + 1..).unwrap_or(&[]);
                for r in Role::ALL {
                    if map.file(r).as_bytes() == rest
                        && let Some(f) = files.get_mut(r.index())
                        && !f.found
                    {
                        *f = File {
                            loc: e.location,
                            found: true,
                            size: u32::try_from(e.location.size).unwrap_or(u32::MAX),
                        };
                        got += 1;
                    }
                }
                got < wanted
            })
        });
        if let Err(e) = r {
            let _ = write!(Out, "dm: /{path}: {e}\r\n");
            return Err("its zip can't be read");
        }
        for r in Role::ALL {
            if !map.file(r).is_empty() && !files.get(r.index()).is_some_and(|f| f.found) {
                let _ = write!(Out, "dm: {}: {} is not in /{path}\r\n", r.name(), map.file(r));
            }
        }
    }
    Ok(files.iter().filter(|f| f.found).count())
}

/// How putting a sample into the image went.
#[cfg(feature = "storage-sd")]
enum Put {
    Ok,
    /// The image is full: start again with a stronger fit.
    Full,
    /// This WAV can't be used (the role is left out).
    Bad(&'static str),
}

/// One WAV (its bytes in `raw`) into the image as `role`, shaped by `fit`. On core 0's own stack (~1.5 KB: the shaper,
/// the reader and two pieces of samples): on the PSRAM stack its buffers made decoding ~40 % slower.
#[inline(never)]
#[cfg(feature = "storage-sd")]
fn put_sample(img: &mut KitImage<'static>, role: Role, raw: &[u8], fit: Fit, map: &KitMap) -> Put {
    put_here(img, role, raw, fit, map)
}

#[cfg(feature = "storage-sd")]
fn put_here(img: &mut KitImage<'static>, role: Role, raw: &[u8], fit: Fit, map: &KitMap) -> Put {
    let image_err = |e: ImageError| match e {
        ImageError::TooSmall => Put::Full,
        ImageError::BadRate => Put::Bad("its rate is outside 8-96 kHz"),
        ImageError::EmptySample => Put::Bad("no samples"),
        _ => Put::Bad("the image refused it"),
    };
    let mut rd = WavReader::new();
    let mut buf = [0i16; 256];
    let mut out = [0i16; 256 + 64];
    let head = match rd.feed(raw, &mut []) {
        Ok(p) => p.consumed,
        Err(_) => return Put::Bad("not a WAV it reads"),
    };
    let Some(f) = rd.format() else {
        return Put::Bad("not a WAV it reads");
    };
    let mut sh = Shaper::new(fit, f.rate, f.frames);
    let i = role.index();
    let (level, pan, tune) = (
        map.level.get(i).copied().unwrap_or(0.0),
        map.pan.get(i).copied().unwrap_or(0.0),
        map.tune.get(i).copied().unwrap_or(0),
    );
    if let Err(e) = img.start_sample(role, sh.rate(), level, pan, tune) {
        return image_err(e);
    }
    let mut input = raw.get(head..).unwrap_or(&[]);
    let result = loop {
        let q = match rd.feed(input, &mut buf) {
            Ok(q) => q,
            Err(_) => break Put::Bad("a broken WAV"),
        };
        input = input.get(q.consumed..).unwrap_or(&[]);
        let n = sh.push(buf.get(..q.written).unwrap_or(&[]), &mut out);
        if let Err(e) = img.push(out.get(..n).unwrap_or(&[])) {
            break image_err(e);
        }
        if q.consumed == 0 && q.written == 0 {
            break if rd.finish().is_ok() {
                Put::Ok
            } else {
                Put::Bad("a WAV cut short")
            };
        }
    };
    if !matches!(result, Put::Ok) {
        let _ = img.cancel_sample();
        return result;
    }
    let n = sh.finish(&mut out);
    if let Err(e) = img.push(out.get(..n).unwrap_or(&[])) {
        let _ = img.cancel_sample();
        return image_err(e);
    }
    match img.end_sample() {
        Ok(()) => Put::Ok,
        Err(e) => {
            let _ = img.cancel_sample();
            image_err(e)
        }
    }
}

/// While the player plays: waits (≤ 300 ms) until its ring is nearly full again before the next WAV.
#[cfg(feature = "storage-sd")]
async fn ring_full() {
    if !PLAYING.load(Ordering::Relaxed) {
        embassy_futures::yield_now().await;
        return;
    }
    for _ in 0..600 {
        let ahead = BIG_HEAD
            .load(Ordering::Acquire)
            .wrapping_sub(BIG_TAIL.load(Ordering::Acquire));
        if !PCM_ON.load(Ordering::Relaxed) || ahead + 16 >= AHEAD_LOADING.min(BIG_BLOCKS) {
            return;
        }
        Timer::after_micros(500).await;
    }
}

#[cfg(feature = "storage-sd")]
/// `Card::Kit`: loads a kit (see the module header). While the player plays, the new image goes beside the playing
/// one and the player takes it at a downbeat. Returns whether it loaded.
async fn load_kit(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, ws: &mut ArchiveSlot, name: &str) -> bool {
    let t0 = embassy_time::Instant::now();
    let playing = PLAYING.load(Ordering::Relaxed);
    if !playing {
        // Nothing else may read the loading area meanwhile (a file player, the generator's font areas; the
        // generator on the synth engines reads none, and plays on: with its drums on the kit, `stop_files` ended that).
        // The generator through the font or the SID first: `stop_files` alone ended its player, and the generator
        // then went on on the synth engines.
        if SF_GEN.load(Ordering::Acquire) {
            stop_generator().await;
        }
        stop_files().await;
    } else {
        // A kit loaded but not yet taken: wait for the player to take it (at its next downbeat).
        for _ in 0..500 {
            if !SWAP.load(Ordering::Acquire) {
                break;
            }
            Timer::after_millis(10).await;
        }
        if SWAP.load(Ordering::Acquire) {
            let _ = write!(Out, "dm: the last kit isn't taken yet: try again\r\n");
            return false;
        }
        // A longer ring first: the map and the zip's directory are read in one go.
        PCM_AHEAD.store(AHEAD_LOADING, Ordering::Relaxed);
        ring_full().await;
    }
    LOADING.store(true, Ordering::Relaxed);
    ui_screen::redraw_soon();
    #[cfg(feature = "sounds")]
    builtin::FROM_FLASH.store(false, Ordering::Relaxed);
    let r = load_kit_here(bus, vm, ws, name, playing).await;
    LOADING.store(false, Ordering::Relaxed);
    PCM_AHEAD.store(0, Ordering::Relaxed);
    match r {
        Ok((at, len, fit, roles)) => {
            let b = psram().get(at..at + len).unwrap_or(&[]);
            let sum = checksum(b);
            if playing && PLAYING.load(Ordering::Acquire) {
                NEXT_AT.store(at as u32, Ordering::Release);
                NEXT_LEN.store(len as u32, Ordering::Release);
                KIT_SUM.store(sum, Ordering::Release);
                SWAP.store(true, Ordering::Release);
            } else {
                KIT_AT.store(at as u32, Ordering::Release);
                KIT_LEN.store(len as u32, Ordering::Release);
                KIT_SUM.store(sum, Ordering::Release);
            }
            // A kit from flash is kept marked (`builtin:`; shown "(built in)"), by its own name (owner).
            #[cfg(feature = "sounds")]
            let key: String<NAME_MAX> = match builtin::FROM_FLASH.swap(false, Ordering::Relaxed) {
                true => load::builtin_key(crate::sounds::kit(load::builtin_kit(name).1).map_or(name, |e| e.name)),
                false => short_name(name),
            };
            #[cfg(not(feature = "sounds"))]
            let key = short_name(name);
            let name = load::kit_shown(&key, false);
            with_state(|s| s.kit = key.clone());
            let how = match (fit.cut, fit.halvings) {
                (false, _) => "",
                (true, 0) => ", long samples cut at 2 s",
                (true, 1) => ", long samples cut at 2 s, rates halved",
                (true, _) => ", long samples cut at 2 s, rates quartered",
            };
            let _ = write!(
                Out,
                "dm: kit {name}: {roles} roles, {} KB{how}, loaded in {} ms (map and files {} ms, reading {} ms, \
                 decoding {} ms)\r\n",
                len / 1024,
                t0.elapsed().as_millis(),
                TIMES[0].load(Ordering::Relaxed),
                TIMES[1].load(Ordering::Relaxed),
                TIMES[2].load(Ordering::Relaxed)
            );
            true
        }
        Err(e) => {
            let name = load::kit_shown(name, false);
            let _ = write!(Out, "dm: kit {name}: {e}\r\n");
            ui_screen::menu_error(format_args!("{name}: {e}"));
            false
        }
    }
}

#[cfg(feature = "storage-sd")]
/// [`load_kit`]'s work: the image's place, length, fit and roles.
async fn load_kit_here(
    bus: &'static sd::Bus,
    vm: &'static sd::Volumes<'static>,
    ws: &mut ArchiveSlot,
    name: &str,
    playing: bool,
) -> Result<(usize, usize, Fit, usize), &'static str> {
    let t0 = embassy_time::Instant::now();
    let w = work();
    // A marked name (`builtin:`, the Kit row's built-in entries): the built-in kit, whatever the card has (owner).
    // Else the card wins; a kit it doesn't have may be a built-in one (PLAN M10.7).
    #[cfg(feature = "sounds")]
    {
        let (marked, own) = load::builtin_kit(name);
        if marked {
            return builtin::here(own, playing).await;
        }
        if let Err(e) = read_map(bus, vm, name, w) {
            return match crate::sounds::kit(name) {
                Some(_) => builtin::here(name, playing).await,
                None => Err(e),
            };
        }
    }
    #[cfg(not(feature = "sounds"))]
    read_map(bus, vm, name, w)?;
    if find_files(bus, vm, ws, w)? == 0 {
        return Err("none of its WAVs was found");
    }
    TIMES[0].store(t0.elapsed().as_millis() as u32, Ordering::Relaxed);
    let mut sizes = [0u32; ROLES];
    for (s, f) in sizes.iter_mut().zip(w.files.iter()) {
        *s = if f.found { f.size } else { 0 };
    }
    let largest = sizes.iter().copied().max().unwrap_or(0) as usize;
    let scratch = (largest + 0xFFF) & !0xFFF;
    let mut fit = load::plan(&sizes, Fit::default()).ok_or("too big for the 2 MB kit room, even cut down")?;
    loop {
        let need = load::estimate(&sizes, fit) + load::HEADER;
        let keep = playing.then(|| {
            let at = KIT_AT.load(Ordering::Acquire) as usize;
            (at, at + KIT_LEN.load(Ordering::Acquire) as usize)
        });
        let start = load::place(kit_top(), need, scratch, keep, 0).ok_or("no room in the PSRAM")?;
        let low = start - scratch;
        // A SoundFont loaded whole reaching here goes (as the Ogg player's room does).
        if SF_LEN.load(Ordering::Acquire) as usize > low {
            SF_LEN.store(0, Ordering::Release);
            let _ = write!(Out, "sf: the SoundFont is unloaded (the drum kit takes its place)\r\n");
        }
        match write_image(bus, vm, ws, w, start, low, fit).await? {
            Some((len, roles)) => return Ok((start, len, fit, roles)),
            None => {
                fit = fit.stronger().ok_or("too big for the 2 MB kit room, even cut down")?;
                let _ = write!(Out, "dm: {name}: over its room: cutting it down further\r\n");
            }
        }
    }
}

/// What [`write_image`] has done: roles put in, the image full, times (ms).
#[derive(Default)]
#[cfg(feature = "storage-sd")]
struct Done {
    roles: usize,
    full: bool,
    read_ms: u64,
    decode_ms: u64,
}

#[cfg(feature = "storage-sd")]
impl Done {
    /// One WAV's bytes into the image; false once the image is full (stop: it is written again, cut down more).
    fn put(&mut self, img: &mut KitImage<'static>, r: Role, raw: &[u8], fit: Fit, map: &KitMap) -> bool {
        let t = embassy_time::Instant::now();
        let put = put_sample(img, r, raw, fit, map);
        self.decode_ms += t.elapsed().as_millis();
        match put {
            Put::Ok => self.roles += 1,
            Put::Full => {
                self.full = true;
                return false;
            }
            Put::Bad(e) => {
                let _ = write!(Out, "dm: {}: {}: {e}\r\n", r.name(), map.file(r));
            }
        }
        true
    }
}

/// A kit load's times (ms): the map and finding the files, reading the WAVs, decoding them (the console's line).
#[cfg(feature = "storage-sd")]
static TIMES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

#[cfg(feature = "storage-sd")]
/// Writes the image at `start` (to `kit_top()`), each WAV read into the room at `low..start` first. `None`: the image
/// turned out too small for `fit`.
async fn write_image(
    bus: &'static sd::Bus,
    vm: &'static sd::Volumes<'static>,
    ws: &mut ArchiveSlot,
    w: &mut Work,
    start: usize,
    low: usize,
    fit: Fit,
) -> Result<Option<(usize, usize)>, &'static str> {
    let out: &'static mut [u8] = psram().get_mut(start..kit_top()).ok_or("no room in the PSRAM")?;
    let img = KitImage::begin(out, &w.map.name).map_err(|_| "no room in the PSRAM")?;
    let img = w.image.write(img);
    let mut path = Path::new();
    if !source_path(&w.map, &mut path) {
        return Err("its path is too long");
    }
    // In the zip's order (the card reads forward), all from one opening of the zip while nothing plays; while the
    // player plays, one WAV at a time with its ring refilled between.
    let mut order = [Role::Kick; ROLES];
    let mut n = 0usize;
    for r in Role::ALL {
        if w.files.get(r.index()).is_some_and(|f| f.found)
            && let Some(slot) = order.get_mut(n)
        {
            *slot = r;
            n += 1;
        }
    }
    let order = order.get_mut(..n).unwrap_or(&mut []);
    order.sort_unstable_by_key(|r| w.files.get(r.index()).map_or(0, |f| f.loc.offset));
    let mut done = Done::default();
    let scratch: &'static mut [u8] = psram().get_mut(low..start).unwrap_or(&mut []);
    if !w.map.source.is_empty() && !PLAYING.load(Ordering::Relaxed) {
        let Some(aws) = archive_ws(ws) else {
            return Err("no PSRAM");
        };
        let (map, files, cache) = (&w.map, &w.files, &mut w.cache);
        let r = with_zip(bus, vm, &path, cache, |rd| {
            let name = path.rsplit('/').next().unwrap_or(&path).as_bytes();
            let a = Archive::open(rd, aws, name)?;
            for &r in order.iter() {
                let t = embassy_time::Instant::now();
                let Some(f) = files.get(r.index()) else {
                    continue;
                };
                let got = a.extract(rd, aws, &f.loc, scratch);
                done.read_ms += t.elapsed().as_millis();
                match got {
                    Ok(len) => {
                        if !done.put(img, r, scratch.get(..len).unwrap_or(&[]), fit, map) {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = write!(Out, "dm: {}: {}: {}\r\n", r.name(), map.file(r), e.message());
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = r {
            let _ = write!(Out, "dm: /{path}: {e}\r\n");
            return Err("its zip can't be read");
        }
    } else if w.map.source.is_empty() {
        // A folder: each WAV read whole (a few ms), the ring refilled between.
        for &r in order.iter() {
            ring_full().await;
            let t = embassy_time::Instant::now();
            let mut file = Path::new();
            if !kits_path(&mut file, &[&w.map.folder, w.map.file(r)]) {
                continue;
            }
            let got = match sd::read_into(bus, vm, &file, scratch) {
                Ok((len, got)) if len as usize == got => Ok(got),
                Ok(_) => Err("too long for its room"),
                Err(_) => Err("can't be read"),
            };
            done.read_ms += t.elapsed().as_millis();
            match got {
                Ok(len) => {
                    if !done.put(img, r, scratch.get(..len).unwrap_or(&[]), fit, &w.map) {
                        break;
                    }
                }
                Err(e) => {
                    let _ = write!(Out, "dm: {}: {}: {e}\r\n", r.name(), w.map.file(r));
                }
            }
        }
    } else {
        // The zip while the player plays: opened once, each WAV inflated `PIECE` bytes at a time with the ring
        // refilled between (a long cymbal inflated in one go held core 0 for longer than the ring lasts).
        let Some(aws) = archive_ws(ws) else {
            return Err("no PSRAM");
        };
        let file = sd::OpenFile::open(bus, vm, &path).map_err(|e| {
            let _ = write!(Out, "dm: /{path}: {e:?}\r\n");
            "its zip can't be read"
        })?;
        let mut rd = Cached {
            rd: sd::ArchiveReader::new(vm, &file),
            buf: &mut w.cache,
            at: 0,
            len: 0,
        };
        let name = path.rsplit('/').next().unwrap_or(&path).as_bytes();
        match Archive::open(&mut rd, aws, name) {
            Ok(a) => {
                for &r in order.iter() {
                    let Some(f) = w.files.get(r.index()).copied() else {
                        continue;
                    };
                    ring_full().await;
                    let t = embassy_time::Instant::now();
                    let got = match a.extract_begin(&mut rd, aws, &f.loc, scratch.len()) {
                        Ok(mut piece) => loop {
                            match a.extract_more(&mut rd, aws, &mut piece, scratch, PIECE) {
                                Ok(true) => break Ok(piece.progress().1),
                                Ok(false) => ring_full().await,
                                Err(e) => break Err(e),
                            }
                        },
                        Err(e) => Err(e),
                    };
                    done.read_ms += t.elapsed().as_millis();
                    match got {
                        Ok(len) => {
                            if !done.put(img, r, scratch.get(..len).unwrap_or(&[]), fit, &w.map) {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = write!(Out, "dm: {}: {}: {}\r\n", r.name(), w.map.file(r), e.message());
                        }
                    }
                }
            }
            Err(e) => {
                let _ = write!(Out, "dm: /{path}: {}\r\n", e.message());
            }
        }
        file.close(vm);
    }
    TIMES[1].store(done.read_ms as u32, Ordering::Relaxed);
    TIMES[2].store(done.decode_ms as u32, Ordering::Relaxed);
    if done.full {
        return Ok(None);
    }
    let roles = done.roles;
    // SAFETY: written above; `finish` takes it by value and nothing reads it after.
    let img = unsafe { w.image.assume_init_read() };
    match img.finish() {
        Ok(len) => Ok(Some((len, roles))),
        Err(ImageError::TooSmall) => Ok(None),
        Err(_) => Err("none of its WAVs could be used"),
    }
}

#[cfg(feature = "storage-sd")]
/// `Card::Bank`: reads a bank into the PSRAM (empty path: the factory bank; `USER`: the User bank, from flash), checks
/// it, and plays it from the next pattern (pattern 1, no chain).
async fn load_bank(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, path: &Path) {
    // The editor's pattern numbers are the old bank's: it closes, and edits not saved are dropped.
    EDITING.store(false, Ordering::Release);
    if BANK_DIRTY.swap(false, Ordering::Relaxed) {
        let _ = write!(Out, "dm: the edits to the bank were not saved: dropped\r\n");
    }
    if path.is_empty() {
        BANK_TEXT_LEN.store(0, Ordering::Release);
    } else {
        // A file playing from the loading area stops first, and the generator (a big font's preset data is kept
        // at the top of the loading area); the drum machine itself goes on.
        if !PLAYING.load(Ordering::Relaxed) {
            // The generator first (`stop_files` would end a font's player and the synth engines take over).
            stop_generator().await;
            stop_files().await;
        }
        let buf = psram().get_mut(BANK_AT..BANK_AT + BANK_TEXT_MAX).unwrap_or(&mut []);
        let r = if path.as_str() == USER {
            // The newest whole copy in flash, through XIP (flash is written only by `save_bank`, in this task).
            match DRUM_BANK_STORE.read(&QspiFlash::reader(), buf) {
                Ok(Some(n)) => Ok((n as u32, n)),
                Ok(None) => {
                    let _ = write!(
                        Out,
                        "dm: no User bank saved yet (Ctrl+S in the grid editor saves one)\r\n"
                    );
                    ui_screen::menu_error(format_args!("no User bank saved yet"));
                    return;
                }
                // Longer than the bank's room (never saved by this firmware).
                Err(_) => Ok((DRUM_BANK_STORE.capacity() as u32, 0)),
            }
        } else {
            sd::read_into(bus, vm, path, buf)
        };
        let len = match r {
            Ok((len, got)) if len as usize == got => got,
            Ok((len, _)) => {
                let _ = write!(
                    Out,
                    "dm: /{path}: {} KB, more than {} KB\r\n",
                    len / 1024,
                    BANK_TEXT_MAX / 1024
                );
                ui_screen::menu_error(format_args!("{path}: too long"));
                return;
            }
            Err(e) => {
                let _ = write!(Out, "dm: /{path}: {e:?}\r\n");
                ui_screen::menu_error(format_args!("{path}: {e:?}"));
                return;
            }
        };
        let text = buf.get(..len).unwrap_or(&[]);
        let check = core::str::from_utf8(text)
            .map_err(|_| None)
            .and_then(|src| match bank::pattern_count(src) {
                Ok(0) => Err(None),
                Ok(_) => bank::chain_count(src).map(|_| ()).map_err(Some),
                Err(e) => Err(Some(e)),
            });
        if let Err(e) = check {
            match e {
                Some(e) => {
                    let _ = write!(
                        Out,
                        "dm: /{path}: {:?} at line {}, column {}\r\n",
                        e.kind, e.line, e.column
                    );
                }
                None => {
                    let _ = write!(Out, "dm: /{path}: not a bank (no patterns, or not UTF-8)\r\n");
                }
            }
            ui_screen::menu_error(format_args!("{path}: not a bank (the console says why)"));
            return;
        }
        BANK_SUM.store(checksum(text), Ordering::Release);
        BANK_TEXT_LEN.store(len as u32, Ordering::Release);
    }
    let Some(src) = bank_src() else {
        return;
    };
    with_state(|s| {
        set_bank(s, src);
        s.bank = path.clone();
        s.bank_pick.clear();
    });
    let n = bank::pattern_count(src).unwrap_or(0);
    let c = bank::chain_count(src).unwrap_or(0);
    let _ = write!(
        Out,
        "dm: bank {}: {n} patterns, {c} chains\r\n",
        if path.is_empty() { FACTORY } else { path.as_str() }
    );
}

#[cfg(feature = "storage-sd")]
/// `Card::StepKit`: the Kit row's next kit (`kit::load::step_kit_row`, owner): the built-in kits first
/// (with the feature `sounds`), marked, then the card's by name (the maps, then folders without one).
fn step_kit(bus: &sd::Bus, vm: &sd::Volumes<'_>, step: Step) {
    let from = with_state(|s| {
        if s.kit_pick.is_empty() {
            s.kit.clone()
        } else {
            s.kit_pick.clone()
        }
    })
    .unwrap_or_default();
    #[cfg(feature = "sounds")]
    let builtin = crate::sounds::kit_names;
    #[cfg(not(feature = "sounds"))]
    let builtin = core::iter::empty::<&'static str>;
    let pick = load::step_kit_row::<_, NAME_MAX>(&from, step, builtin, |st: &mut Stepper<NAME_MAX>| {
        let r = sd::list(bus, vm, MAPS, |entry, _, dir| {
            let mut e: String<{ NAME_MAX + 5 }> = String::new();
            if !dir
                && write!(e, "{entry}").is_ok()
                && let Some(stem) = json_stem(&e)
            {
                st.offer(stem);
            }
        });
        if let Err(e) = r {
            let _ = write!(Out, "dm: /{MAPS}: {e:?}\r\n");
        }
        let _ = sd::list(bus, vm, KITS, |entry, _, dir| {
            let mut e: String<NAME_MAX> = String::new();
            if dir && write!(e, "{entry}").is_ok() && !e.eq_ignore_ascii_case("maps") && !e.starts_with('.') {
                st.offer(&e);
            }
        });
    });
    match pick {
        Some(k) => {
            with_state(|s| s.kit_pick = k);
        }
        None => ui_screen::menu_error(format_args!("no kits in /{KITS}")),
    }
}

#[cfg(feature = "storage-sd")]
/// `Card::StepBank`: the next bank for the Bank row: the factory bank, the User bank (if one is saved), then
/// `/synth/patterns/*.json` by name, round.
fn step_bank(bus: &sd::Bus, vm: &sd::Volumes<'_>, step: Step) {
    let from = with_state(|s| {
        if s.bank_pick.is_empty() {
            s.bank.clone()
        } else {
            s.bank_pick.clone()
        }
    })
    .unwrap_or_default();
    let user = from.as_str() == USER;
    let factory = from.is_empty() || from.as_str() == FACTORY;
    let saved = DRUM_BANK_STORE.newest(&QspiFlash::reader()).is_some();
    let file = from.rsplit('/').next().unwrap_or("");
    let mut st = Stepper::<NAME_MAX>::new(if factory || user { "" } else { file }, step);
    let _ = sd::list(bus, vm, BANKS, |entry, _, dir| {
        let mut e: String<NAME_MAX> = String::new();
        if !dir && write!(e, "{entry}").is_ok() && json_stem(&e).is_some() {
            st.offer(&e);
        }
    });
    // Factory and User sit before the first file: stepping past either end of the files lands on them.
    let back = matches!(step, Step::Previous);
    let next = match (back, factory, user) {
        (false, true, _) if saved => Some(USER),
        (false, true, _) => st.found(),
        (true, true, _) => st.result().or(saved.then_some(USER)),
        (false, _, true) => st.found(),
        (true, _, true) => None,
        (false, false, false) => st.found(),
        (true, false, false) => st.found().or(saved.then_some(USER)),
    };
    let mut pick = Path::new();
    match next {
        Some(USER) => {
            let _ = pick.push_str(USER);
        }
        Some(f) => {
            let _ = pick.push_str(BANKS);
            let _ = pick.push('/');
            let _ = pick.push_str(f);
        }
        None => {
            let _ = pick.push_str(FACTORY);
        }
    }
    with_state(|s| s.bank_pick = pick);
}

#[cfg(feature = "storage-sd")]
/// `Card::Kits`: the card's kits on the console.
async fn list_kits(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>) {
    let w = work();
    let mut text = PsramText {
        buf: &mut w.pool,
        len: 0,
    };
    let mut n = 0u32;
    let r = sd::list(bus, vm, MAPS, |entry, size, dir| {
        let mut e: String<{ NAME_MAX + 5 }> = String::new();
        if !dir
            && write!(e, "{entry}").is_ok()
            && let Some(stem) = json_stem(&e)
        {
            n += 1;
            let _ = write!(text, "  {stem}  ({size} B map)\r\n");
        }
    });
    if let Err(e) = r {
        let _ = write!(text, "  /{MAPS}: {e:?}\r\n");
    }
    let _ = sd::list(bus, vm, KITS, |entry, size, dir| {
        let mut e: String<NAME_MAX> = String::new();
        if write!(e, "{entry}").is_err() || e.starts_with('.') {
            return;
        }
        if dir && !e.eq_ignore_ascii_case("maps") {
            let _ = write!(text, "  {e}/  (folder)\r\n");
        } else if !dir {
            let _ = write!(text, "  {e}  ({} MB)\r\n", size / 1_048_576);
        }
    });
    #[cfg(feature = "sounds")]
    builtin::list(&mut text);
    let mut line: String<96> = String::new();
    let _ = write!(line, "dm: {n} kit maps in /{MAPS}; /{KITS} holds:\r\n");
    say(&line).await;
    say(text.as_str()).await;
}

#[cfg(feature = "storage-sd")]
/// `Card::Map`: a kit's roles on the console.
async fn show_map(bus: &'static sd::Bus, vm: &'static sd::Volumes<'static>, name: &str) {
    let w = work();
    if let Err(e) = read_map(bus, vm, name, w) {
        let _ = write!(Out, "dm: {name}: {e}\r\n");
        return;
    }
    let (map, pool) = (&w.map, &mut w.pool);
    let mut text = PsramText { buf: pool, len: 0 };
    let _ = write!(
        text,
        "dm: {}: {} /{}\r\n",
        map.name,
        if map.source.is_empty() {
            "folder"
        } else {
            map.source.as_str()
        },
        map.folder
    );
    for r in Role::ALL {
        let f = map.file(r);
        if f.is_empty() {
            continue;
        }
        let i = r.index();
        let _ = write!(text, "  {:<8} {f}", r.name());
        let level = map.level.get(i).copied().unwrap_or(0.0);
        if level != 0.0 {
            let _ = write!(text, "  level {level} dB");
        }
        let pan = map.pan.get(i).copied().unwrap_or(0.0);
        if pan != 0.0 {
            let _ = write!(text, "  pan {pan}");
        }
        let tune = map.tune.get(i).copied().unwrap_or(0);
        if tune != 0 {
            let _ = write!(text, "  tune {tune}");
        }
        let alts = map.alts.get(i).map_or(0, |a| a.len());
        if alts > 0 {
            let _ = write!(text, "  (+{alts} alternates)");
        }
        let _ = write!(text, "\r\n");
    }
    if !map.unmapped.is_empty() {
        let _ = write!(text, "  {} files unmapped\r\n", map.unmapped.len());
    }
    say(text.as_str()).await;
}

// ---------------------------------------------------------------------------------------------------------------
// The grid editor (SPEC §16.9, PLAN M8.32).
//
// Open only while the player is up (`EDITING` is cleared when it ends, before any other player can load a file over
// the bank's room). Its state is in the bank's room above the text (`EDIT_AT`): while the player is up nothing but
// the drum machine writes there. Edits reach the sequencer from the player's loop (`EDIT_GEN`): the pattern playing
// is replaced from its next tick (`Sequencer::edit`), and while the editor is open the pattern it edits is taken
// from the editor, not the bank, each time it comes round. Leaving a pattern (PageUp/PageDown, Ctrl+N, Ctrl+C,
// Ctrl+S, Escape) writes it into the bank's text (`bank::put_pattern`); Ctrl+S then saves the text as the User bank
// in the board's flash (`save_bank`; the card is never written: the owner's is exFAT).

/// The grid editor's state (~8.7 KB, in the PSRAM at `EDIT_AT`).
struct Editor {
    grid: Grid,
    tap: Tap,
    /// The pattern edited (0-based) and the one copied (Ctrl+C; `u8::MAX`: none).
    index: u8,
    clip: u8,
    /// Bit `Role::index()`: the kit has no sample for the role (its row is grey).
    missing: u32,
    /// Escape with unsaved edits: the next key answers "save?".
    asking: bool,
    /// A line under the grid (saved, refused, …) until the next key.
    note: String<{ COLS }>,
}

static EDITOR_INIT: Editor = Editor {
    grid: Grid::new(),
    tap: Tap::new(),
    index: 0,
    clip: u8::MAX,
    missing: 0,
    asking: false,
    note: String::new(),
};

/// The editor is open: its state at `EDIT_AT` is valid (set only while the player is up, cleared as it ends).
static EDITING: AtomicBool = AtomicBool::new(false);
/// Open the editor as soon as the player is up (`dm edit` or the Edit row with the drum machine stopped).
static EDIT_WANT: AtomicBool = AtomicBool::new(false);
/// Bumped at each edit: the player hands the editor's pattern to the sequencer (`hand_over`).
static EDIT_GEN: AtomicU32 = AtomicU32::new(0);
/// The bank's text in the PSRAM has edits not saved.
static BANK_DIRTY: AtomicBool = AtomicBool::new(false);

/// Runs `f` on the editor's state while it is open.
fn with_editor<R>(f: impl FnOnce(&mut Editor) -> R) -> Option<R> {
    if !EDITING.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: the bank's room above its text (`EDIT_AT`, the asserts: inside the room, 16-byte aligned, big enough),
    // written from `EDITOR_INIT` before `EDITING` was set and valid while it is (only while the player is up, when no
    // other player loads a file into the loading area); core 0's thread mode only, one synchronous borrow at a time.
    Some(f(unsafe {
        &mut *((pico2plus_synth_firmware::psram::BASE + EDIT_AT) as *mut Editor)
    }))
}

/// The grid editor has the screen and the keys (`ui_screen`).
pub fn editing() -> bool {
    EDITING.load(Ordering::Relaxed)
}

/// `dm edit`, the Edit row (SPEC §16.9): the editor on the pattern playing; the drum machine is started first if it
/// isn't up (the editor opens once it is).
pub fn edit() {
    if PLAYING.load(Ordering::Acquire) {
        open_editor();
    } else {
        EDIT_WANT.store(true, Ordering::Relaxed);
        let _ = write!(Out, "dm: starting the drum machine for the editor\r\n");
        start();
    }
    ui_screen::redraw_soon();
}

/// Opens the editor (the player is up) on the pattern playing. The factory bank's text goes into the bank's room
/// first, to be edited there.
fn open_editor() {
    if EDITING.load(Ordering::Acquire) || !PLAYING.load(Ordering::Acquire) {
        return;
    }
    if !bank_intact() {
        let _ = write!(Out, "dm: the bank's text was written over (dm bank loads it again)\r\n");
        return;
    }
    if BANK_TEXT_LEN.load(Ordering::Acquire) == 0 {
        let n = FACTORY_BANK.len();
        let Some(room) = psram().get_mut(BANK_AT..BANK_AT + n).filter(|_| n <= BANK_TEXT_MAX) else {
            return;
        };
        room.copy_from_slice(FACTORY_BANK);
        BANK_SUM.store(checksum(room), Ordering::Release);
        BANK_TEXT_LEN.store(n as u32, Ordering::Release);
    }
    let p = (pico2plus_synth_firmware::psram::BASE + EDIT_AT) as *mut Editor;
    // SAFETY: as in `with_editor`; not borrowed (EDITING is clear); copied from a valid value (no 8.7 KB temporary
    // on the stack).
    unsafe { core::ptr::copy_nonoverlapping(&EDITOR_INIT, p, 1) };
    EDITING.store(true, Ordering::Release);
    let missing = kit_font(false).map_or(0, |f| missing_roles(&f));
    with_editor(|e| e.missing = missing);
    if !edit_pattern(PLAYING_IDX.load(Ordering::Relaxed)) {
        EDITING.store(false, Ordering::Release);
        let _ = write!(Out, "dm: the pattern doesn't read: no editor\r\n");
        return;
    }
    let _ = write!(Out, "dm: grid editor (Escape: back, Ctrl+S: save)\r\n");
}

/// The roles the kit has no sample for (bit `Role::index()`).
fn missing_roles(f: &Font) -> u32 {
    let mut m = 0;
    for r in Role::ALL {
        let mut found = false;
        f.each_zone_of(0, r.key(), 100, true, |_| found = true);
        if !found {
            m |= 1 << r.index();
        }
    }
    m
}

/// Pattern `index` of the bank into the editor (its undo starts afresh).
fn edit_pattern(index: u8) -> bool {
    let Some(src) = bank_src() else {
        return false;
    };
    with_state(|s| {
        let mut res = Ok(());
        let (staged, info) = (&mut s.staged, &mut s.info);
        on_big_stack(&mut || res = bank::read_pattern(src, usize::from(index), staged, info));
        res.is_ok()
            && with_editor(|e| {
                e.index = index;
                let (p, i) = (&s.staged, &s.info);
                on_big_stack(&mut || e.grid.load(p, i));
            })
            .is_some()
    })
    .unwrap_or(false)
}

/// Puts `p` as pattern `index` of the bank's text (in place of it; after the last one for the pattern count).
fn put(index: u8, p: &Pattern, info: &PatternInfo) -> Result<(), &'static str> {
    if !bank_intact() {
        return Err("the bank's text was written over");
    }
    let len = BANK_TEXT_LEN.load(Ordering::Acquire) as usize;
    let Some(room) = psram().get_mut(BANK_AT..BANK_AT + BANK_TEXT_MAX) else {
        return Err("no PSRAM");
    };
    let mut res = Ok(0);
    on_big_stack(&mut || res = bank::put_pattern(room, len, usize::from(index), p, info));
    match res {
        Ok(n) => {
            BANK_SUM.store(checksum(room.get(..n).unwrap_or(&[])), Ordering::Release);
            BANK_TEXT_LEN.store(n as u32, Ordering::Release);
            BANK_DIRTY.store(true, Ordering::Relaxed);
            Ok(())
        }
        Err(e) if e.kind == BankErrorKind::Json(ErrorKind::TooLong) => Err("no room: a bank is at most 48 KB"),
        Err(_) => Err("the bank's text doesn't read"),
    }
}

/// The editor's pattern into the bank's text, if it changed since it was loaded (or last put there).
fn flush(e: &mut Editor) -> Result<(), &'static str> {
    if !e.grid.changed() {
        return Ok(());
    }
    put(e.index, e.grid.pattern(), e.grid.info())?;
    e.grid.saved();
    Ok(())
}

/// A note under the grid (and on the console).
fn note(e: &mut Editor, args: core::fmt::Arguments) {
    e.note.clear();
    let _ = e.note.write_fmt(args);
    let _ = write!(Out, "dm: {}\r\n", e.note);
}

/// What a key in the editor asks for.
enum Do {
    Grid(Action),
    SaveAndClose,
    Close,
    Nothing,
}

/// A key while the editor is open (`ui_screen`).
pub fn edit_key(key: Key, mods: Mods) {
    let d = with_editor(|e| {
        e.note.clear();
        if e.asking {
            e.asking = false;
            return match key {
                Key::Char(b'y' | b'Y') => Do::SaveAndClose,
                Key::Char(b'n' | b'N') => Do::Close,
                _ => Do::Nothing,
            };
        }
        e.grid.key(key, mods).map_or(Do::Nothing, Do::Grid)
    })
    .unwrap_or(Do::Nothing);
    match d {
        Do::Grid(a) => grid_action(a),
        Do::SaveAndClose => {
            save();
            close_editor();
        }
        Do::Close => close_editor(),
        Do::Nothing => {}
    }
    ui_screen::redraw_soon();
}

/// Does what the grid asked for (SPEC §16.9).
fn grid_action(a: Action) {
    match a {
        Action::Edited => {
            EDIT_GEN.fetch_add(1, Ordering::Relaxed);
        }
        Action::StartStop => SEQ_CMD.store(
            if RUNNING.load(Ordering::Relaxed) {
                SEQ_STOP
            } else {
                SEQ_START
            },
            Ordering::Relaxed,
        ),
        Action::PrevPattern => switch_pattern(-1),
        Action::NextPattern => switch_pattern(1),
        Action::NewPattern => new_pattern(),
        Action::CopyPattern => {
            with_editor(|e| match flush(e) {
                Ok(()) => {
                    e.clip = e.index;
                    note(
                        e,
                        format_args!(
                            "pattern {} copied (Ctrl+V pastes it over another)",
                            u16::from(e.index) + 1
                        ),
                    );
                }
                Err(m) => note(e, format_args!("{m}")),
            });
        }
        Action::PastePattern => paste(),
        Action::Save => save(),
        Action::Back => {
            let ask = with_editor(|e| {
                let ask = e.grid.changed() || BANK_DIRTY.load(Ordering::Relaxed);
                if ask {
                    e.asking = true;
                    note(
                        e,
                        format_args!("save the bank as the User bank? y: save, n: not now, other keys: stay"),
                    );
                }
                ask
            });
            if ask == Some(false) {
                close_editor();
            }
        }
        Action::Tempo(d) => {
            let now = match TEMPO.load(Ordering::Relaxed) {
                0 => BPM_NOW.load(Ordering::Relaxed).div_ceil(100) as i32,
                t => t as i32,
            };
            edit_tempo(now + i32::from(d));
        }
        Action::Swing(d) => {
            let now = match SWING.load(Ordering::Relaxed) {
                0 => with_editor(|e| (e.grid.pattern().swing_permille / 10) as i32)
                    .unwrap_or(50)
                    .max(50),
                s => i32::from(s),
            };
            let s = (now + i32::from(d)).clamp(i32::from(play::SWING_MIN), i32::from(play::SWING_MAX)) as u8;
            set_swing(s);
            with_editor(|e| e.grid.set_swing(u16::from(s) * 10));
        }
        Action::Tap => {
            let now = embassy_time::Instant::now().as_millis() as u32;
            if let Some(bpm) = with_editor(|e| e.tap.tap(now)).flatten() {
                edit_tempo(i32::from(bpm));
            }
        }
        Action::Hit { role, accent } => {
            pad_hit(role, accent);
            record_hit(role, accent);
        }
        Action::Record(on) => {
            with_editor(|e| {
                if on {
                    note(
                        e,
                        format_args!("record on: F1-F12 write their hits to the nearest step (R: off)"),
                    );
                } else {
                    note(e, format_args!("record off"));
                }
            });
        }
    }
}

/// A live hit (the grid's F1–F12, the Pads mode's keys) on the pads' synth: heard in ~11 ms (SPEC §16.8's live
/// pads), not through the pattern's ring. No note-off: a key gives no release, and a kit's one-shots end by
/// themselves (as a pad's hit with a long gate).
fn pad_hit(role: Role, accent: bool) {
    if PADS_ON.load(Ordering::Acquire) {
        let _ = PADS_IN.try_send((0x99, role.key(), drumgrid::live_velocity(accent)));
    }
}

/// The player, before each block: where the pattern playing is at the block's start (for record).
#[cfg(feature = "storage-sd")]
fn publish_position(seq: &Sequencer, playing: u8) {
    let span = seq.pattern_span().filter(|_| seq.running());
    REC_ON.store(span.is_some(), Ordering::Relaxed);
    let Some((start, len)) = span else {
        return;
    };
    let tick = seq.clock().tick_at(seq.now());
    let pos = (tick as i64 - start as i64).rem_euclid(len.max(1) as i64);
    // Ticks per block × 256: bpm/100 × PPQN / 60 s × BLOCK / 48 kHz.
    let tpb =
        u64::from(seq.clock().bpm_centi()) * u64::from(synth_core::seq::clock::PPQN) * BLOCK as u64 * 256 / 288_000_000;
    REC_RING.store(BIG_HEAD.load(Ordering::Relaxed), Ordering::Relaxed);
    REC_IDX.store(playing, Ordering::Relaxed);
    REC_POS.store(pos.min(i64::from(u32::MAX)) as u32, Ordering::Relaxed);
    REC_TPB.store(tpb.min(u64::from(u32::MAX)) as u32, Ordering::Relaxed);
}

/// The pattern heard with a pad hit made now (its index and ticks from its start): the pads mix the hit into the
/// ring block `PADS_MIN` past the one `PCM` takes next, so the pattern's tick at that block, worked back from the
/// block the player rendered last at the clock's tempo. `None` when the patterns don't run.
fn heard_position() -> Option<(u8, i64)> {
    if !REC_ON.load(Ordering::Relaxed) {
        return None;
    }
    let at = BIG_TAIL.load(Ordering::Acquire).wrapping_add(PADS_MIN);
    let back = i64::from(REC_RING.load(Ordering::Relaxed).wrapping_sub(at).cast_signed());
    let tpb = i64::from(REC_TPB.load(Ordering::Relaxed));
    let pos = i64::from(REC_POS.load(Ordering::Relaxed)) - back * tpb / 256;
    Some((REC_IDX.load(Ordering::Relaxed), pos))
}

/// With record on: the hit into the editor's pattern at the nearest step (if it is the pattern heard).
fn record_hit(role: Role, accent: bool) {
    if with_editor(|e| e.grid.recording()) != Some(true) {
        return;
    }
    let Some((idx, pos)) = heard_position() else {
        with_editor(|e| note(e, format_args!("record: the patterns are stopped (Space starts them)")));
        return;
    };
    let edited = with_editor(|e| {
        if e.index != idx {
            note(
                e,
                format_args!("record: pattern {} plays, not this one", u16::from(idx) + 1),
            );
            return false;
        }
        e.grid.record(role, pos, accent).is_some()
    });
    if edited == Some(true) {
        EDIT_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// The Pads row, `dm pads` (SPEC §16.13): the keyboard plays the kit. With the drum machine off it is started with
/// its patterns stopped (Space starts them).
pub fn pads() {
    if PLAYING.load(Ordering::Acquire) {
        open_pads();
    } else {
        PADS_WANT.store(true, Ordering::Relaxed);
        let _ = write!(Out, "dm: starting the drum machine (patterns stopped) for the pads\r\n");
        start();
    }
    ui_screen::redraw_soon();
}

/// Opens the Pads mode (the player is up; not over the grid editor).
fn open_pads() {
    if editing() || !PLAYING.load(Ordering::Acquire) {
        return;
    }
    PADS_MISSING.store(kit_font(false).map_or(0, |f| missing_roles(&f)), Ordering::Relaxed);
    PADS_LAST.store(u8::MAX, Ordering::Relaxed);
    PADS_MODE.store(true, Ordering::Relaxed);
    let _ = write!(
        Out,
        "dm: pads: zxcvbnm,./ and asdfghjkl;' play the kit (Shift: accent, Esc: back)\r\n"
    );
    ui_screen::redraw_soon();
}

/// The Pads mode has the screen and the keys (`ui_screen`).
pub fn pads_mode() -> bool {
    PADS_MODE.load(Ordering::Relaxed)
}

/// A key in the Pads mode: a pad, Space (the patterns start or stop) or Escape (back to the menu).
pub fn pads_key(key: Key) {
    match key {
        Key::Escape => {
            PADS_MODE.store(false, Ordering::Relaxed);
            ui_screen::redraw_soon();
        }
        Key::Char(b' ') => {
            if RUNNING.load(Ordering::Relaxed) {
                SEQ_CMD.store(SEQ_STOP, Ordering::Relaxed);
            } else {
                start();
            }
            ui_screen::redraw_soon();
        }
        _ => {
            if let Some((role, accent)) = drumgrid::pad_of(key) {
                pad_hit(role, accent);
                PADS_LAST.store(role.index() as u8, Ordering::Relaxed);
                ui_screen::redraw_soon();
            }
        }
    }
}

/// Draws the Pads mode (the UI task; `small`: the 21 × 8 layout, `drumgrid::draw_pads_small`); false if it isn't on.
pub fn pads_draw(screen: &mut TextScreen, small: bool) -> bool {
    if !pads_mode() {
        return false;
    }
    let (kit, own_swing) = with_state(|s| (s.kit.clone(), s.staged.swing_permille / 10)).unwrap_or_default();
    let shown = kit_shown_text(&kit, small);
    let bpm = match TEMPO.load(Ordering::Relaxed) {
        0 => BPM_NOW.load(Ordering::Relaxed).div_ceil(100) as u16,
        t => t as u16,
    };
    let status = GridStatus {
        kit: if kit.is_empty() { "(no kit)" } else { shown.as_str() },
        number: 0,
        count: 0,
        bpm,
        swing: match SWING.load(Ordering::Relaxed) {
            0 => own_swing.clamp(50, 75) as u8,
            s => s,
        },
        playing: RUNNING.load(Ordering::Relaxed),
        missing: PADS_MISSING.load(Ordering::Relaxed),
    };
    let last = Role::ALL.get(usize::from(PADS_LAST.load(Ordering::Relaxed))).copied();
    if small {
        drumgrid::draw_pads_small(screen, &status, last);
    } else {
        drumgrid::draw_pads(screen, &status, last);
    }
    true
}

/// Tempo from the editor: heard at once (as the menu's), and the pattern's own (saved with it).
fn edit_tempo(bpm: i32) {
    let bpm = bpm.clamp(i32::from(play::TEMPO_MIN), i32::from(play::TEMPO_MAX)) as u16;
    set_tempo(bpm);
    with_editor(|e| e.grid.set_tempo(u32::from(bpm) * 100));
}

/// PageUp / PageDown: the pattern before or after (wrapping) into the editor, and picked to play from the next
/// pattern on; the one left is put into the bank's text.
fn switch_pattern(step: i16) {
    let count = i16::from(with_state(|s| s.cue.patterns()).unwrap_or(0));
    let Some(Ok(index)) = with_editor(|e| match flush(e) {
        Ok(()) => Ok(e.index),
        Err(m) => {
            note(e, format_args!("{m}"));
            Err(())
        }
    }) else {
        return;
    };
    if count == 0 {
        return;
    }
    let next = (i16::from(index) + step).rem_euclid(count) as u8;
    if edit_pattern(next) {
        pick_pattern(next);
    }
}

/// Ctrl+N: a copy of this pattern after the bank's last one, edited from now on and picked to play.
fn new_pattern() {
    let count = with_state(|s| s.cue.patterns()).unwrap_or(0);
    let r = with_editor(|e| {
        if count == u8::MAX {
            return Err("a bank has at most 255 patterns here");
        }
        flush(e)?;
        let mut info = e.grid.info().clone();
        let mut name: String<{ bank::NAME_MAX }> = String::new();
        for c in info.name.chars().chain(" +".chars()) {
            if name.push(c).is_err() {
                break;
            }
        }
        info.name = name;
        put(count, e.grid.pattern(), &info)
    });
    match r {
        Some(Ok(())) => {
            if let Some(src) = bank_src() {
                with_state(|s| set_bank(s, src));
            }
            if edit_pattern(count) {
                pick_pattern(count);
                with_editor(|e| note(e, format_args!("new pattern {}", u16::from(count) + 1)));
            }
        }
        Some(Err(m)) => {
            with_editor(|e| note(e, format_args!("{m}")));
        }
        None => {}
    }
}

/// Ctrl+V: the pattern copied (as the bank has it now) in place of this one, keeping this one's name. Not undone.
fn paste() {
    let Some(clip) = with_editor(|e| e.clip) else {
        return;
    };
    if clip == u8::MAX {
        with_editor(|e| note(e, format_args!("nothing copied: Ctrl+C copies a pattern")));
        return;
    }
    let Some(src) = bank_src() else {
        return;
    };
    let r = with_state(|s| {
        let mut res = Ok(());
        let (staged, info) = (&mut s.staged, &mut s.info);
        on_big_stack(&mut || res = bank::read_pattern(src, usize::from(clip), staged, info));
        if res.is_err() {
            return Err("the copied pattern doesn't read");
        }
        with_editor(|e| {
            s.info.name = e.grid.info().name.clone();
            put(e.index, &s.staged, &s.info)?;
            let (p, i) = (&s.staged, &s.info);
            on_big_stack(&mut || e.grid.load(p, i));
            Ok(())
        })
        .unwrap_or(Ok(()))
    });
    match r {
        Some(Ok(())) => {
            EDIT_GEN.fetch_add(1, Ordering::Relaxed);
            with_editor(|e| note(e, format_args!("pattern {} pasted", u16::from(clip) + 1)));
        }
        Some(Err(m)) => {
            with_editor(|e| note(e, format_args!("{m}")));
        }
        None => {}
    }
}

/// Ctrl+S, `dm save`: the bank's text (with the editor's pattern) saved as the User bank (in flash, by the SD task).
pub fn save() {
    if let Some(Err(m)) = with_editor(flush) {
        with_editor(|e| note(e, format_args!("{m}")));
        return;
    }
    if BANK_TEXT_LEN.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "dm: nothing edited to save\r\n");
        return;
    }
    with_editor(|e| note(e, format_args!("saving as the User bank...")));
    card(Card::Save);
}

/// Escape: back to the menu; the edits stay in the bank's text (until it is saved, another bank is loaded, or a file
/// is loaded over it once the drum machine stops).
fn close_editor() {
    if let Some(Err(m)) = with_editor(flush) {
        let _ = write!(Out, "dm: {m}: the last edits are lost\r\n");
    }
    EDITING.store(false, Ordering::Release);
    if BANK_DIRTY.load(Ordering::Relaxed) {
        let _ = write!(
            Out,
            "dm: the bank has edits not saved (dm save, or Ctrl+S in the editor)\r\n"
        );
    }
}

/// The player, after an edit: the editor's pattern in place of the pattern playing if it is the one edited (from
/// its next tick: nothing played twice or lost), and of the one waiting after it (or for the next start) if that is.
#[cfg(feature = "storage-sd")]
fn hand_over(seq: &mut Sequencer, feed: &mut Feed) {
    let Some(index) = with_editor(|e| e.index) else {
        return;
    };
    let (playing, queued) = (feed.playing() == index, feed.queued() == Some(index));
    if !playing && !queued {
        return;
    }
    with_state(|s| {
        with_editor(|e| s.staged.copy_from(e.grid.pattern()));
        play::apply(
            &mut s.staged,
            TEMPO.load(Ordering::Relaxed) as u16,
            SWING.load(Ordering::Relaxed),
        );
        if (playing && !seq.edit(&s.staged)) || queued {
            seq.edit_next(&s.staged);
        }
        feed.edited(seq);
    });
}

/// Draws the editor (the UI task, while `editing()`; `small`: the 21 × 8 layout, `Grid::draw_small`, with the note on
/// its detail row); false if it isn't open.
pub fn edit_draw(screen: &mut TextScreen, small: bool) -> bool {
    if !editing() {
        return false;
    }
    let (kit, count) = with_state(|s| (s.kit.clone(), s.cue.patterns())).unwrap_or_default();
    let shown = kit_shown_text(&kit, small);
    let bpm = match TEMPO.load(Ordering::Relaxed) {
        0 => BPM_NOW.load(Ordering::Relaxed).div_ceil(100) as u16,
        t => t as u16,
    };
    let playing = RUNNING.load(Ordering::Relaxed);
    with_editor(|e| {
        let swing = match SWING.load(Ordering::Relaxed) {
            0 => (e.grid.pattern().swing_permille / 10).max(50) as u8,
            s => s,
        };
        let status = GridStatus {
            kit: if kit.is_empty() { "(no kit)" } else { shown.as_str() },
            number: u16::from(e.index) + 1,
            count: u16::from(count),
            bpm,
            swing,
            playing,
            missing: e.missing,
        };
        if small {
            e.grid.draw_small(screen, &status, e.note.as_str());
            return;
        }
        e.grid.draw(screen, &status);
        let row = drumgrid::DETAIL_ROW - 1;
        if e.note.is_empty() {
            screen.put(row, 1, HINT.as_bytes());
        } else {
            screen.set_colour(row, WARN);
            screen.put(row, 1, e.note.as_bytes());
        }
    })
    .is_some()
}

/// The editor's reminder line.
const HINT: &str = "Esc back  Ctrl+S save  Space start/stop  z undo  PgUp/PgDn pattern  Ctrl+N new";

/// `Card::Save`: the bank's text as the User bank, in the board's flash (`DRUM_BANK_STORE`: two copies, the older
/// one written, so a failure or power cut keeps the User bank saved before). Saving the User bank replaces it; any
/// other bank (Factory, a card's) becomes the User bank, its own source unchanged. Core 1 holds in its flash-safe
/// loop meanwhile (`flash_store::session`): the drum machine's sound pauses for the save (~50 ms a 4 KB sector).
#[cfg(feature = "storage-sd")]
async fn save_bank() {
    let len = BANK_TEXT_LEN.load(Ordering::Acquire) as usize;
    let was_user = with_state(|s| s.bank.as_str() == USER).unwrap_or(false);
    let res = if len == 0 {
        Err("nothing edited to save")
    } else if !bank_intact() {
        Err("the bank's text was written over: not saved")
    } else {
        // `QspiFlash::program` copies the text a page at a time into SRAM before each write (the PSRAM can't be read
        // while one runs).
        let text = psram().get(BANK_AT..BANK_AT + len).unwrap_or(&[]);
        match flash_store::session(|f| DRUM_BANK_STORE.write(f, text)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(StoreError::TooLong)) => Err("the bank is too long for the flash: not saved"),
            Ok(Err(_)) => Err("the flash write failed: not saved (the User bank before it is kept)"),
            Err(busy) => {
                let _ = write!(Out, "dm: flash not written ({busy:?})\r\n");
                Err("the flash is busy: not saved (the console says why)")
            }
        }
    };
    match res {
        Ok(()) => {
            BANK_DIRTY.store(false, Ordering::Relaxed);
            with_state(|s| {
                s.bank.clear();
                let _ = s.bank.push_str(USER);
                s.bank_pick.clear();
            });
            let what = if was_user {
                "saved: User bank"
            } else {
                "saved as User bank"
            };
            let shown = with_editor(|e| {
                e.grid.saved();
                note(e, format_args!("{what} ({len} bytes, in flash)"));
            });
            if shown.is_none() {
                let _ = write!(Out, "dm: {what} ({len} bytes, in flash)\r\n");
                ui_screen::menu_error(format_args!("{what}"));
            }
        }
        Err(m) => {
            if with_editor(|e| note(e, format_args!("{m}"))).is_none() {
                let _ = write!(Out, "dm: {m}\r\n");
                ui_screen::menu_error(format_args!("{m}"));
            }
        }
    }
}

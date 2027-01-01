// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SoundFont player (PLAN M8.9, M8.11): MIDI files through a font, generated tracks with a font and live play, and
//! the PSRAM areas they use.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use pico2plus_synth_firmware::overlay::{Member, call as ovl};
use synth_core::event::{EventKind, Target};
use synth_core::generative::compose::PART_DRUMS;
use synth_core::params::{ParamId, ids};
use synth_core::seq::clock::STEP_TICKS;
use synth_core::seq::pattern::Pattern;
use synth_core::seq::{SeqEvent, SeqOut};
use synth_core::{BLOCK, NUM_PARTS, SAMPLE_RATE};

use crate::console::Out;
#[cfg(feature = "storage-sd")]
use crate::layout::TEXT_LEN;
use crate::layout::{LOAD_MAX, PLAYER_AT, PLAYER_LEN, SF_SEQ_AT, SF_SEQ_LEN, TEXT_AT};
use crate::pcm::{BIG_BLOCKS, BIG_HEAD, BIG_TAIL, PCM_START, SF_FILE_START, feed_pcm_fx, report_pcm};
use crate::player::{MIDI_PLAYING, claim_overlay};
use crate::{
    arena, audio::NO_PART, audio::PCM_PART, generator::GEN_CHANGES, generator::KIT_PENDING, generator::KIT_STEP,
    generator::MAILBOX_FULL, generator::mailbox, generator::show_beat, generator::stop_generator, library::send,
};

/// The SoundFont at the start of the PSRAM (PLAN M8.9): its length in bytes, 0 for none (MIDI files then play
/// through the factory patches). Cleared before any other file is loaded over it; a MIDI file goes after it.
pub(crate) static SF_LEN: AtomicU32 = AtomicU32::new(0);

/// What `sf` with no path loads, for messages: the font start-up would choose (`FONT_DIR`, SPEC §15.7), asked for
/// as `SdCmd::Font` with an empty path.
pub(crate) const SF_DEFAULT: &str = "the first suitable font in /synth/soundfonts";

/// Voices the SoundFont synth may use (`sf voices N`); the CPU's limit on core 0 is found on the board.
pub(crate) static SF_VOICES: AtomicU8 = AtomicU8::new(12);

/// The part whose bus a SoundFont's audio goes through on core 1 (its volume and effect sends, then the master):
/// the last, which a MIDI file played through a font leaves silent.
pub(crate) const SF_PART: u8 = (NUM_PARTS - 1) as u8;

/// Seconds rendered at most after a MIDI file's last event, while voices still sound (release tails).
pub(crate) const SF_TAIL_S: f32 = 3.0;

/// `sf gen on`: the generator plays through the loaded SoundFont (PLAN M8.11) from its next start.
pub(crate) static SF_GEN_WANT: AtomicBool = AtomicBool::new(false);

/// The generator is playing through the font: core 0's `play_gen_sf2` takes the patterns from the mailbox (core 1
/// leaves them, and the next track's kit, alone) and the patch loads become GM programs.
pub(crate) static SF_GEN: AtomicBool = AtomicBool::new(false);

/// A font is asked for (`sf`, the start-up: set with the request, before `STOP_FILE` ends the font's or SID's
/// player) or the built-in font is being copied from flash into the PSRAM. The generator's takeover waits while it is
/// set: its engine set-up (patch loads, wavetables copied from flash on core 1) over the ~2 s copy, both
/// on the flash/PSRAM bus, made a block of core 1 run over (97 %, an underrun at each `sf builtin`). The SD task (or
/// the no-card task) sets it as it takes a font command and clears it before it waits for the next command, so a
/// request replaced by another command doesn't leave it set; `sd_font` clears it before a card font's load (~650 KB/s
/// in 4 KB reads, not the flash copy: the generator would otherwise stay silent for seconds).
pub(crate) static FONT_LOADING: AtomicBool = AtomicBool::new(false);

/// Per part, the GM program of the patch loaded last (`factory_program`), and a bit per part not yet applied.
pub(crate) static SF_GEN_PROG: [AtomicU8; NUM_PARTS] = [const { AtomicU8::new(0) }; NUM_PARTS];

pub(crate) static SF_GEN_PENDING: AtomicU8 = AtomicU8::new(0);

/// Blocks the generator's font audio runs ahead of core 1 (85 ms: the buttons still feel quick).
pub(crate) const SF_GEN_AHEAD: u32 = 128;

/// Through a big font (PLAN M8.11): 384 blocks (256 ms), as the next track's samples load (and SF3 ones decode, in
/// bursts of 20 ms and more) on the same core. Buttons act at the next bar anyway; a stop empties the ring at once.
const SF_GEN_AHEAD_BIG: u32 = 384;
/// The ring's target while the generator plays through a font (`ring_first` reads it).
pub(crate) static SF_GEN_RING: AtomicU32 = AtomicU32::new(SF_GEN_AHEAD);

/// The font `sf` named is too big for the PSRAM (PLAN M8.10): it stays on the card, and each MIDI file played gets
/// a font cut down to what it needs (`synth_core::sf2::subset`), built in the PSRAM as it starts.
pub(crate) static SF_BIG: AtomicBool = AtomicBool::new(false);

/// Room kept at the top of the loading area for a MIDI file (big fonts), and after a whole font.
#[cfg(feature = "storage-sd")]
pub(crate) const SF_MIDI_ROOM: usize = 256 * 1024;

/// The only heap: the SF3 decoder's, over PSRAM while one sample is decoded (`decode_sf3`), else none.
#[global_allocator]
pub(crate) static ARENA: arena::Arena = arena::Arena::new();

/// An SF3 font's decoding room (PLAN M8.10), at the top of the area its subset is built in (which shrinks by as
/// much): each sample's Ogg Vorbis stream, then the decoder's heap (`ARENA`), at least `SF3_HEAP_MIN` of it
/// (measured on the PC: 280–310 KB for a mono stream, most of it the setup header's codebooks). A stream longer
/// than `SF3_ROOM − SF3_HEAP_MIN` (512 KB: ~30 s of a mono sample) is refused.
pub(crate) const SF3_ROOM: usize = 1024 * 1024;

#[cfg(feature = "storage-sd")]
pub(crate) const SF3_HEAP_MIN: usize = 512 * 1024;

/// Heap left over the decoder's setup budget: its state (per channel, up to ~110 KB for stereo with 8192-sample
/// blocks), its scratch and the output buffer (not counted in the budget).
#[cfg(feature = "storage-sd")]
pub(crate) const SF3_HEAP_SPARE: usize = 192 * 1024;

/// The text area while a big font's subset is built: the file's needs, a piece of the font being halved, and a
/// mark per sample header.
pub(crate) const SF_NEEDS_AT: usize = TEXT_AT;

pub(crate) const SF_TMP_AT: usize = TEXT_AT + 0x1200;

#[cfg(feature = "storage-sd")]
pub(crate) const SF_TMP_LEN: usize = 0x800;

#[cfg(feature = "storage-sd")]
pub(crate) const SF_MARK_AT: usize = SF_TMP_AT + SF_TMP_LEN;

#[cfg(feature = "storage-sd")]
pub(crate) const SF_MARK_MAX: usize = (TEXT_AT + TEXT_LEN - SF_MARK_AT) / 4;

const _: () = assert!(core::mem::size_of::<synth_core::sf2::subset::Needs>() <= SF_TMP_AT - SF_NEEDS_AT);

/// The generator through a big font (PLAN M8.11): each track gets a font cut down to what it plays, built by the SD
/// task in one of two areas at the start of the PSRAM (the playing track's and the next one's), from a copy of the
/// font's preset data made once at the first track (`GEN_PDTA_AT`; reading it from the card again would block core 0
/// for ~0.4 s, longer than the ring lasts); an SF3 font's decoding room after it. `synth-host gen --sf` cuts the same
/// rooms (`board_track_room`).
pub(crate) const GEN_PDTA_LEN: usize = 256 * 1024;

pub(crate) const fn gen_area_len(sf3: bool) -> usize {
    ((LOAD_MAX - GEN_PDTA_LEN - if sf3 { SF3_ROOM } else { 0 }) / 2) & !0xFFF
}

// `synth-host gen --sf` cuts the same rooms (its BOARD_LOAD_MAX, BOARD_PDTA_LEN): change both together.
const _: () = assert!(LOAD_MAX == 0x78_E000 && GEN_PDTA_LEN == 256 * 1024);
/// Where the preset data's copy and the SF3 decoding room are (after both areas).
#[cfg(feature = "storage-sd")]
pub(crate) const fn gen_pdta_at(sf3: bool) -> usize {
    2 * gen_area_len(sf3)
}

/// The font is an SF3 (set by the SD task at the first track; the areas' size follows).
pub(crate) static GEN_SF3: AtomicBool = AtomicBool::new(false);

/// Each area's image length (0: none).
pub(crate) static GEN_AREA_LEN: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// The area `play_gen_sf2` starts with (`NO_AREA`: a small font, whole at the start, `SF_LEN`).
pub(crate) static GEN_AREA_START: AtomicU8 = AtomicU8::new(NO_AREA);

pub(crate) const NO_AREA: u8 = 0xFF;

/// The generator → `play_gen_sf2`: change to this area + 1 at the next track's bar 0 (`KIT_STEP`); 0 once done.
pub(crate) static GEN_SWAP: AtomicU8 = AtomicU8::new(0);

/// A track's load (generator ↔ SD task): the generator writes `GEN_NEEDS`, sets `REQUESTED` and signals `SD_GEN`
/// (the area, +`GEN_FIRST` for a session's first: the preset data copied first); the SD task answers with the result.
/// `GEN_ABORT` stops a load between pieces.
pub(crate) static GEN_LOAD: AtomicU8 = AtomicU8::new(LOAD_IDLE);

pub(crate) const LOAD_IDLE: u8 = 0;

pub(crate) const LOAD_REQUESTED: u8 = 1;

pub(crate) const LOAD_BUSY: u8 = 2;

pub(crate) const LOAD_DONE: u8 = 3;

pub(crate) const LOAD_TOO_BIG: u8 = 4;

pub(crate) const LOAD_FAILED: u8 = 5;

pub(crate) const LOAD_ABORTED: u8 = 6;

pub(crate) static GEN_ABORT: AtomicBool = AtomicBool::new(false);

pub(crate) static SD_GEN: Signal<ThreadModeRawMutex, u8> = Signal::new();

pub(crate) const GEN_FIRST: u8 = 0x80;

/// A track whose samples don't fit even at half rate is replaced by the next one in the endless chain, at most this
/// many times in a row (`synth-host gen --sf` does the same: `SKIPS_MAX`).
pub(crate) const GEN_SKIPS_MAX: u32 = 4;

/// What the track being loaded plays (`Needs::bar` over its bars), the bar the composer writes meanwhile, and the
/// preset data's `Subset` (the image's layout, the same for each copy). Plain data in the PSRAM.
#[unsafe(link_section = ".psram_bss")]
pub(crate) static mut GEN_NEEDS: MaybeUninit<synth_core::sf2::subset::Needs> = MaybeUninit::uninit();

#[unsafe(link_section = ".psram_bss")]
pub(crate) static mut GEN_PATTERN: MaybeUninit<Pattern> = MaybeUninit::uninit();

#[unsafe(link_section = ".psram_bss")]
#[cfg(feature = "storage-sd")]
pub(crate) static mut GEN_SUBSET: MaybeUninit<synth_core::sf2::subset::Subset> = MaybeUninit::uninit();

/// Area `i`'s image as a font, if it holds one.
fn gen_area_font(i: u8) -> Option<synth_core::sf2::Font<'static>> {
    let len = GEN_AREA_LEN.get(usize::from(i))?.load(Ordering::Acquire) as usize;
    let at = usize::from(i) * gen_area_len(GEN_SF3.load(Ordering::Acquire));
    // SAFETY: the SD task wrote the image there before setting its length, and writes that area again only after
    // the generator has asked for it, which it does once `play_gen_sf2` has moved to the other one (`GEN_SWAP`).
    let mem: &'static [u8] = unsafe { pico2plus_synth_firmware::psram::bytes() };
    synth_core::sf2::Font::parse(mem.get(at..at + len)?).ok()
}

/// USB MIDI in goes to the SoundFont (`sf live`, PLAN M8.9) rather than to the synth while this is set.
pub(crate) static SF_LIVE: AtomicBool = AtomicBool::new(false);

/// USB MIDI in → the live SoundFont player: (status, data 1, data 2). Both ends are core 0 tasks.
pub(crate) static SF_LIVE_IN: embassy_sync::channel::Channel<ThreadModeRawMutex, (u8, u8, u8), 64> =
    embassy_sync::channel::Channel::new();

/// Blocks the live SoundFont player renders ahead of core 1 (0.67 ms each), on top of `PCM`'s 8.
pub(crate) const SF_LIVE_AHEAD: u32 = 4;

/// Where a MIDI file is loaded while a font of `font_len` bytes is in the PSRAM: after it, 4 KB aligned.
#[cfg(feature = "storage-sd")]
pub(crate) const fn sf_midi_at(font_len: usize) -> usize {
    (font_len + 0xFFF) & !0xFFF
}

/// Core 0: plays a MIDI file through the SoundFont in the PSRAM (PLAN M8.9). `synth_core::sf2` renders the voices
/// here, from the PSRAM, into the file players' ring (core 1 never reads the PSRAM, SPEC §3.6); MIDI events are
/// timed by the audio rendered (to the block), not by the clock, as the ring runs ahead. Core 1 mixes the ring into
/// `SF_PART`'s bus, so the reverb and chorus get it. The synth (~16 KB with its zone lists) lives in the PSRAM player area.
pub(crate) async fn play_sf2(midi: &'static [u8]) {
    let Some(_overlay) = claim_overlay(Member::Sf2).await else {
        return;
    };
    use synth_core::midi::smf::{Smf, SmfPlayer};
    use synth_core::sf2::Font;
    use synth_core::sf2::synth::Sf2Synth;
    const _: () = assert!(core::mem::size_of::<Sf2Synth<'static>>() <= PLAYER_LEN);
    const _: () = assert!(core::mem::align_of::<Sf2Synth<'static>>() <= 16);
    let len = SF_LEN.load(Ordering::Acquire) as usize;
    // SAFETY: the SD task loaded the font there (below LOAD_MAX) and clears SF_LEN before writing over it, which it
    // does only once no file is playing (MIDI_PLAYING, set below for as long as the font is read).
    let data: &'static [u8] = unsafe { pico2plus_synth_firmware::psram::bytes() }
        .get(..len)
        .unwrap_or(&[]);
    let font = match Font::parse(data) {
        Ok(f) => f,
        Err(e) => {
            let _ = write!(Out, "sf2: the font in the PSRAM is not a SoundFont ({e:?})\r\n");
            return;
        }
    };
    let smf = match Smf::parse(midi) {
        Ok(smf) => smf,
        Err(e) => {
            let _ = write!(Out, "sf2: not a playable MIDI file ({e:?})\r\n");
            return;
        }
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let voices = SF_VOICES.load(Ordering::Relaxed);
    let _ = write!(
        Out,
        "sf2: playing ({} tracks, {} ticks per quarter) through the font, up to {voices} voices\r\n",
        smf.tracks(),
        smf.division
    );
    /// The empty synth in flash: copied from here straight into the PSRAM (a `write` of the constant could build the
    /// ~16 KB value on core 0's stack first).
    static EMPTY: Sf2Synth<'static> = Sf2Synth::EMPTY;
    // SAFETY: the player area is above LOAD_MAX and below the text area, 16 KB aligned and big enough (the asserts
    // above); only one player uses it at a time, while MIDI_PLAYING keeps the SD task from loading another file. The
    // copy is a valid synth (a bitwise copy of a plain-data value: no Drop, its font a `'static` slice) and drops
    // nothing that was there (an earlier player: plain data).
    let synth = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + PLAYER_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        &mut *p
    };
    synth.reset(font);
    synth.voice_limit = usize::from(voices);
    // Its part: full volume, the sends on (nothing else plays in it).
    let part_set = |id, value| {
        send(EventKind::SetParam {
            part: SF_PART,
            id,
            value,
        })
    };
    part_set(ids::PART_VOLUME, 1.0);
    // The font's own per-channel sends (CC 91/93, `render_fx`) reach the effects; the part sends none of its own.
    part_set(ids::PART_SEND_REVERB, 0.0);
    part_set(ids::PART_SEND_CHORUS, 0.0);
    PCM_PART.store(SF_PART, Ordering::Relaxed);
    let mut player = SmfPlayer::new(smf);
    let (mut now, mut tail, mut most) = (0u64, 0u32, 0usize);
    let tail_max = (SF_TAIL_S * SAMPLE_RATE) as u32 / BLOCK as u32;
    let report = feed_pcm_fx::<true>(true, BIG_BLOCKS, true, SF_FILE_START, |l, r, sends| {
        // Always there with `FX`.
        let Some(sends) = sends else {
            return false;
        };
        player.take_until(now + BLOCK as u64, |_, status, d1, d2| synth.handle(status, d1, d2));
        ovl::sf2_render_fx(synth, l, r, sends);
        most = most.max(synth.active());
        now += BLOCK as u64;
        if player.finished() {
            tail += 1;
        }
        !(player.finished() && (synth.active() == 0 || tail > tail_max))
    })
    .await;
    // Let the ring play out through the part before it goes back (a stop has emptied it already).
    while BIG_HEAD.load(Ordering::Acquire) != BIG_TAIL.load(Ordering::Acquire) {
        Timer::after_millis(2).await;
    }
    PCM_PART.store(NO_PART, Ordering::Relaxed);
    let default = |id: ParamId| synth_core::params::def(id).map_or(0.0, |d| d.default);
    for id in [ids::PART_VOLUME, ids::PART_SEND_REVERB, ids::PART_SEND_CHORUS] {
        part_set(id, default(id));
    }
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sf2", report);
    let _ = write!(Out, "sf2: up to {most} voices at once\r\n");
}

/// Core 0: the generator through the SoundFont (PLAN M8.11, `sf gen on`). The generator task fills the mailbox as
/// ever; here a sequencer of our own (in the PSRAM) takes the bars from it, and its notes and controller lanes go to
/// the SF2 synth as MIDI (part p on channel p + 1, drums on 10), timed by the audio rendered. Each part's patch load
/// becomes its GM program at the bar it was loaded for; the next track's kit point is passed as core 1 would. Runs
/// until the generator stops (`SF_GEN` cleared, then `stop_files`).
pub(crate) async fn play_gen_sf2() {
    let Some(_overlay) = claim_overlay(Member::Sf2).await else {
        SF_GEN.store(false, Ordering::Release);
        return;
    };
    use synth_core::seq::{Scratch, Sequencer};
    use synth_core::sf2::Font;
    use synth_core::sf2::synth::Sf2Synth;
    /// The sequencer's block list (~4 KB) after it, in the PSRAM too: core 0's stack has no room for it.
    const SCRATCH: usize = (core::mem::size_of::<Sequencer>() + 15) & !15;
    const _: () = assert!(SCRATCH + core::mem::size_of::<Scratch>() <= SF_SEQ_LEN);
    const _: () = assert!(core::mem::align_of::<Scratch>() <= 16);
    const _: () = assert!(core::mem::align_of::<Sequencer>() <= 16);
    let len = SF_LEN.load(Ordering::Acquire) as usize;
    // SAFETY: as in `play_sf2`.
    let data: &'static [u8] = unsafe { pico2plus_synth_firmware::psram::bytes() }
        .get(..len)
        .unwrap_or(&[]);
    // A big font: the first track's area (PLAN M8.11).
    let font = match GEN_AREA_START.load(Ordering::Acquire) {
        NO_AREA => Font::parse(data).ok(),
        area => gen_area_font(area),
    };
    let Some(font) = font else {
        let _ = write!(Out, "sf2: no SoundFont loaded for the generator\r\n");
        SF_GEN.store(false, Ordering::Release);
        return;
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    /// The empty synth and sequencer in flash (see `play_sf2`).
    static EMPTY: Sf2Synth<'static> = Sf2Synth::EMPTY;
    static EMPTY_SEQ: Sequencer = Sequencer::new();
    static EMPTY_SCRATCH: Scratch = Scratch::new();
    // SAFETY: the player area as in `play_sf2`; the sequencer area is its own (`SF_SEQ_AT`, below the mass-storage
    // buffer, above LOAD_MAX, 4 KB aligned, big enough: the asserts), used only here, one player at a time. Both are
    // plain data copied from valid values; nothing there is dropped.
    let (synth, seq, scratch) = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + PLAYER_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        let q = (pico2plus_synth_firmware::psram::BASE + SF_SEQ_AT) as *mut Sequencer;
        core::ptr::copy_nonoverlapping(&EMPTY_SEQ, q, 1);
        let t = (pico2plus_synth_firmware::psram::BASE + SF_SEQ_AT + SCRATCH) as *mut Scratch;
        core::ptr::copy_nonoverlapping(&EMPTY_SCRATCH, t, 1);
        (&mut *p, &mut *q, &mut *t)
    };
    synth.reset(font);
    synth.voice_limit = usize::from(SF_VOICES.load(Ordering::Relaxed));
    let part_set = |id, value| {
        send(EventKind::SetParam {
            part: SF_PART,
            id,
            value,
        })
    };
    part_set(ids::PART_VOLUME, 1.0);
    // The font's own per-channel sends (CC 91/93, `render_fx`) reach the effects; the part sends none of its own.
    part_set(ids::PART_SEND_REVERB, 0.0);
    part_set(ids::PART_SEND_CHORUS, 0.0);
    PCM_PART.store(SF_PART, Ordering::Relaxed);
    seq.handle(SeqEvent::Start);
    let _ = write!(Out, "sf2: the generator plays through the font\r\n");
    let channel = |part: u8| if part == PART_DRUMS { 9 } else { part & 15 };
    // Bars taken so far, and the programs waiting for the bar they were loaded for: (bar, a bit per part).
    let mut taken = 0u32;
    let mut waiting: heapless::Deque<(u32, u8, [u8; NUM_PARTS]), 4> = heapless::Deque::new();
    let mut most = 0usize;
    // Each channel's program, sent again after a change of font.
    let mut programs = [None::<u8>; NUM_PARTS];
    let ahead = if GEN_AREA_START.load(Ordering::Acquire) == NO_AREA {
        SF_GEN_AHEAD
    } else {
        SF_GEN_AHEAD_BIG
    };
    SF_GEN_RING.store(ahead, Ordering::Relaxed);
    let report = feed_pcm_fx::<true>(true, ahead, false, PCM_START, |l, r, sends| {
        // Always there with `FX`.
        let Some(sends) = sends else {
            return false;
        };
        if !SF_GEN.load(Ordering::Acquire) {
            return false;
        }
        if seq.wants_pattern() && MAILBOX_FULL.load(Ordering::Acquire) {
            // SAFETY: the flag is set, so the generator has finished writing the mailbox and won't touch it until
            // we clear the flag (core 1 leaves it alone while SF_GEN is set).
            seq.submit(unsafe { &*mailbox() });
            MAILBOX_FULL.store(false, Ordering::Release);
            let mask = SF_GEN_PENDING.swap(0, Ordering::AcqRel);
            if mask != 0 {
                let programs = core::array::from_fn(|p| SF_GEN_PROG[p].load(Ordering::Relaxed));
                let _ = waiting.push_back((taken, mask, programs));
            }
            taken += 1;
        }
        // The next track's kit point, then programs, in the block their bar starts in.
        let block_end = seq.now() + BLOCK as u64;
        let bar_at = |step: u32| seq.clock().sample_of(u64::from(step) * u64::from(STEP_TICKS));
        if KIT_PENDING.load(Ordering::Acquire) && bar_at(KIT_STEP.load(Ordering::Relaxed)) < block_end {
            // A big font: the next track's samples (PLAN M8.11). The voices still sounding (the last outro bar's
            // drums) read the old area, so they stop here; the channels keep their programs.
            let swap = GEN_SWAP.load(Ordering::Acquire);
            if swap != 0 {
                if let Some(f) = gen_area_font(swap - 1) {
                    synth.reset(f);
                    for (p, program) in programs.iter().enumerate() {
                        if let Some(program) = *program {
                            synth.handle(0xC0 | channel(p as u8), program, 0);
                        }
                    }
                }
                GEN_SWAP.store(0, Ordering::Release);
            }
            KIT_PENDING.store(false, Ordering::Release);
            GEN_CHANGES.fetch_add(1, Ordering::Release);
        }
        while let Some(&(bar, mask, progs)) = waiting.front() {
            if bar_at(bar) >= block_end {
                break;
            }
            for (p, &program) in progs.iter().enumerate().filter(|&(p, _)| mask & (1 << p) != 0) {
                synth.handle(0xC0 | channel(p as u8), program, 0);
                if let Some(slot) = programs.get_mut(p) {
                    *slot = Some(program);
                }
            }
            waiting.pop_front();
        }
        seq.run_block_in(scratch);
        for &(_, kind) in seq.last_events() {
            match kind {
                EventKind::NoteOn {
                    to: Target::Part(p),
                    note,
                    velocity,
                } => synth.handle(0x90 | channel(p), note, velocity),
                EventKind::NoteOff {
                    to: Target::Part(p),
                    note,
                    ..
                } => synth.handle(0x80 | channel(p), note, 0),
                // A lane on a parameter with a MIDI CC (part volume → 7 …): the SF2 synth takes what it knows.
                EventKind::SetParam { part, id, value } => {
                    if let Some(d) = synth_core::params::def(id)
                        && let Some(cc) = d.cc
                    {
                        let v = synth_core::dsp::fastmath::clamp(
                            synth_core::params::to_normalised(d, value) * 127.0,
                            0.0,
                            127.0,
                        ) as u8;
                        synth.handle(0xB0 | channel(part), cc, v);
                    }
                }
                _ => {}
            }
        }
        while let Some(o) = seq.take_out() {
            if let SeqOut::Beat { beat, .. } = o {
                show_beat(beat == 0);
            }
        }
        ovl::sf2_render_fx(synth, l, r, sends);
        most = most.max(synth.active());
        true
    })
    .await;
    SF_GEN.store(false, Ordering::Release);
    PCM_PART.store(NO_PART, Ordering::Relaxed);
    let default = |id: ParamId| synth_core::params::def(id).map_or(0.0, |d| d.default);
    for id in [ids::PART_VOLUME, ids::PART_SEND_REVERB, ids::PART_SEND_CHORUS] {
        part_set(id, default(id));
    }
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sf2 gen", report);
    let _ = write!(Out, "sf2: up to {most} voices at once\r\n");
}

/// Core 0: USB MIDI in through the SoundFont in the PSRAM (PLAN M8.9, `sf live`) until stopped (`stop`, another
/// file). As `play_sf2`, but the ring is kept `SF_LIVE_AHEAD` blocks ahead of core 1 (a few ms from key to sound).
pub(crate) async fn play_sf2_live() {
    let Some(_overlay) = claim_overlay(Member::Sf2).await else {
        return;
    };
    use synth_core::sf2::Font;
    use synth_core::sf2::synth::Sf2Synth;
    let len = SF_LEN.load(Ordering::Acquire) as usize;
    // SAFETY: as in `play_sf2`.
    let data: &'static [u8] = unsafe { pico2plus_synth_firmware::psram::bytes() }
        .get(..len)
        .unwrap_or(&[]);
    let Ok(font) = Font::parse(data) else {
        let _ = write!(Out, "sf: no SoundFont loaded (`sf` loads {SF_DEFAULT})\r\n");
        return;
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let voices = SF_VOICES.load(Ordering::Relaxed);
    let _ = write!(
        Out,
        "sf2: live: USB MIDI in plays through the font, up to {voices} voices (`stop` ends it)\r\n"
    );
    /// The empty synth in flash (see `play_sf2`).
    static EMPTY: Sf2Synth<'static> = Sf2Synth::EMPTY;
    // SAFETY: as in `play_sf2`.
    let synth = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + PLAYER_AT) as *mut Sf2Synth<'static>;
        core::ptr::copy_nonoverlapping(&EMPTY, p, 1);
        &mut *p
    };
    synth.reset(font);
    synth.voice_limit = usize::from(voices);
    let part_set = |id, value| {
        send(EventKind::SetParam {
            part: SF_PART,
            id,
            value,
        })
    };
    part_set(ids::PART_VOLUME, 1.0);
    // The font's own per-channel sends (CC 91/93, `render_fx`) reach the effects; the part sends none of its own.
    part_set(ids::PART_SEND_REVERB, 0.0);
    part_set(ids::PART_SEND_CHORUS, 0.0);
    PCM_PART.store(SF_PART, Ordering::Relaxed);
    SF_LIVE_IN.clear();
    SF_LIVE.store(true, Ordering::Release);
    let mut most = 0usize;
    let report = feed_pcm_fx::<true>(true, SF_LIVE_AHEAD, false, PCM_START, |l, r, sends| {
        // Always there with `FX`.
        let Some(sends) = sends else {
            return false;
        };
        while let Ok((status, d1, d2)) = SF_LIVE_IN.try_receive() {
            synth.handle(status, d1, d2);
        }
        ovl::sf2_render_fx(synth, l, r, sends);
        most = most.max(synth.active());
        true
    })
    .await;
    SF_LIVE.store(false, Ordering::Release);
    PCM_PART.store(NO_PART, Ordering::Relaxed);
    let default = |id: ParamId| synth_core::params::def(id).map_or(0.0, |d| d.default);
    for id in [ids::PART_VOLUME, ids::PART_SEND_REVERB, ids::PART_SEND_CHORUS] {
        part_set(id, default(id));
    }
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sf2 live", report);
    let _ = write!(Out, "sf2: up to {most} voices at once\r\n");
}

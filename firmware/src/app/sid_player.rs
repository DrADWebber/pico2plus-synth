// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The C64 players (PLAN M8.7, M8.10): SID files, generated tracks and MIDI through the SID synth.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_time::Timer;
use pico2plus_synth_firmware::overlay::{Member, call as ovl};
use synth_core::event::EventKind;
use synth_core::generative::compose::{Composer, PART_DRUMS};
use synth_core::params::{ParamId, ids};
use synth_core::seq::clock::STEP_TICKS;
use synth_core::seq::hash::EventHash;
use synth_core::seq::{SeqEvent, SeqOut};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::console::Out;
use crate::layout::{SF_SEQ_AT, SF_SEQ_LEN};
#[cfg(feature = "storage-sd")]
use crate::layout::{SID_RAM_AT, SID_WRITES_AT};
use crate::pcm::{BIG_HEAD, BIG_TAIL, PCM_START, feed_pcm, feed_pcm_fx, report_pcm};
use crate::player::{MIDI_PLAYING, claim_overlay};
use crate::sf2_player::{
    SF_GEN, SF_GEN_AHEAD, SF_GEN_PENDING, SF_GEN_RING, SF_LIVE, SF_LIVE_AHEAD, SF_LIVE_IN, SF_PART, SF_TAIL_S,
};
use crate::{
    audio::NO_PART, audio::PCM_PART, generator::GEN_BAR, generator::GEN_CHANGES, generator::GEN_HASH,
    generator::GEN_KIT_HASH, generator::GEN_LAST_HASH, generator::KIT_PENDING, generator::KIT_STEP,
    generator::MAILBOX_FULL, generator::NEXT_KIT, generator::SECTION, generator::mailbox, generator::show_beat,
    generator::stop_generator, library::send,
};

/// The SID set (PLAN M9.3, SPEC §13.16): how many chips (1 or 2) and which model; the owner's defaults
/// are 2 and the 6581. `sid chips`, `sid model` and the menu's settings; used from the next start of a SID player.
pub(crate) static SID_CHIPS: AtomicU8 = AtomicU8::new(2);

pub(crate) static SID_8580: AtomicBool = AtomicBool::new(false);

/// `sid gen on`: the generator plays through the SID from its next start.
pub(crate) static SID_GEN_WANT: AtomicBool = AtomicBool::new(false);

/// The generator plays through the SID (`play_gen_sid`; `SF_GEN` is set too: core 0 takes the mailbox).
pub(crate) static SID_GEN: AtomicBool = AtomicBool::new(false);

/// `sid midi on`: MIDI files play on the SID.
pub(crate) static SID_MIDI: AtomicBool = AtomicBool::new(false);

/// USB MIDI in plays the SID (`sid live`; `SF_LIVE` is set too: the live channel to core 0).
pub(crate) static SID_LIVE: AtomicBool = AtomicBool::new(false);

/// The SID patches (bass, lead, pad, arp; a byte each) and whether drumless, of the track whose bar 0 comes next:
/// written by the generator before `KIT_PENDING` (or before the first track's Start), read by `play_gen_sid`.
static SID_NEXT: AtomicU32 = AtomicU32::new(0);
static SID_NEXT_DRUMLESS: AtomicBool = AtomicBool::new(false);
/// The SID synth (~1.2 KB): core 0's, one SID player at a time. In SRAM: it is read every sample. In SRAM8–9 beside
/// the mailbox (NOLOAD; written whole by `sid_synth` before use), where it costs core 0's stack nothing (PLAN M8.22).
#[unsafe(link_section = ".sram89")]
static mut SID_SYNTH: MaybeUninit<synth_core::sid::synth::SidSynth> = MaybeUninit::uninit();

/// The model `sid model` set.
pub(crate) fn sid_model() -> synth_core::sid::chip::Model {
    if SID_8580.load(Ordering::Relaxed) {
        synth_core::sid::chip::Model::Mos8580
    } else {
        synth_core::sid::chip::Model::Mos6581
    }
}

/// The SID synth, reset for `mode` with the chips and model set. Only the SID players call it, one at a time.
fn sid_synth(mode: synth_core::sid::synth::Mode) -> &'static mut synth_core::sid::synth::SidSynth {
    let s = synth_core::sid::synth::SidSynth::new(SID_CHIPS.load(Ordering::Relaxed), sid_model(), mode);
    // SAFETY: only the player task (one SID player at a time) uses it; it is written whole before use.
    unsafe { (*addr_of_mut!(SID_SYNTH)).write(s) }
}

/// The SID set's part bus: full volume (the effects at the part's own sends).
fn sid_part(on: bool) {
    let default = |id: ParamId| synth_core::params::def(id).map_or(0.0, |d| d.default);
    send(EventKind::SetParam {
        part: SF_PART,
        id: ids::PART_VOLUME,
        value: if on { 1.0 } else { default(ids::PART_VOLUME) },
    });
    PCM_PART.store(if on { SF_PART } else { NO_PART }, Ordering::Relaxed);
}

/// The track `c` starts next in the SID set: its patches and whether it is drumless (`play_gen_sid` takes them at
/// its bar 0).
pub(crate) fn publish_sid(c: &Composer) {
    SID_NEXT.store(u32::from_le_bytes(c.sid_patches()), Ordering::Relaxed);
    SID_NEXT_DRUMLESS.store(c.drumless(), Ordering::Release);
}

/// Core 0: the generator through the SID (PLAN M9.3, `sid gen on`, SPEC §13.16): as `play_gen_sf2`, a sequencer of
/// our own (in the PSRAM) takes the bars from the mailbox and its events go to `SidSynth` at their sample; each
/// track's SID patches and kit apply at its bar 0. It hashes the events as core 1 does, so `hash` prints the same
/// as with the engines. Runs until the generator stops (`SF_GEN` cleared).
pub(crate) async fn play_gen_sid() {
    let Some(_overlay) = claim_overlay(Member::Sid).await else {
        SF_GEN.store(false, Ordering::Release);
        SID_GEN.store(false, Ordering::Release);
        return;
    };
    use synth_core::seq::{Scratch, Sequencer};
    use synth_core::sid::synth::Mode;
    const SCRATCH: usize = (core::mem::size_of::<Sequencer>() + 15) & !15;
    const _: () = assert!(SCRATCH + core::mem::size_of::<Scratch>() <= SF_SEQ_LEN);
    MIDI_PLAYING.store(true, Ordering::Release);
    static EMPTY_SEQ: Sequencer = Sequencer::new();
    static EMPTY_SCRATCH: Scratch = Scratch::new();
    // SAFETY: the sequencer area as in `play_gen_sf2` (one player at a time, plain data copied from valid values).
    let (seq, scratch) = unsafe {
        let q = (pico2plus_synth_firmware::psram::BASE + SF_SEQ_AT) as *mut Sequencer;
        core::ptr::copy_nonoverlapping(&EMPTY_SEQ, q, 1);
        let t = (pico2plus_synth_firmware::psram::BASE + SF_SEQ_AT + SCRATCH) as *mut Scratch;
        core::ptr::copy_nonoverlapping(&EMPTY_SCRATCH, t, 1);
        (&mut *q, &mut *t)
    };
    let synth = sid_synth(Mode::Gen);
    sid_part(true);
    seq.handle(SeqEvent::Start);
    let start = seq.now();
    let mut hash = EventHash::from_value(GEN_KIT_HASH.load(Ordering::Acquire));
    // The first track: its patches, and its kit (written by `start_track`, already hashed).
    let track = |synth: &mut synth_core::sid::synth::SidSynth, at: u32| {
        let p = SID_NEXT.load(Ordering::Relaxed).to_le_bytes();
        synth.set_track(at, p, SID_NEXT_DRUMLESS.load(Ordering::Acquire));
        // SAFETY: written by the generator before KIT_PENDING (or the first Start) and not again until it is clear.
        for &(id, value) in unsafe { &*addr_of!(NEXT_KIT) } {
            synth.event(
                at,
                &EventKind::SetParam {
                    part: PART_DRUMS,
                    id,
                    value,
                },
            );
        }
    };
    track(synth, 0);
    let chips = synth.chips();
    let _ = write!(
        Out,
        "sid: the generator plays through {chips} chip(s), {:?}\r\n",
        sid_model()
    );
    SF_GEN_RING.store(SF_GEN_AHEAD, Ordering::Relaxed);
    let report = feed_pcm_fx::<false>(true, SF_GEN_AHEAD, false, PCM_START, |l, r, _| {
        if !SF_GEN.load(Ordering::Acquire) {
            return false;
        }
        if seq.wants_pattern() && MAILBOX_FULL.load(Ordering::Acquire) {
            // SAFETY: as in `play_gen_sf2`.
            seq.submit(unsafe { &*mailbox() });
            MAILBOX_FULL.store(false, Ordering::Release);
            SF_GEN_PENDING.store(0, Ordering::Relaxed);
        }
        // The next track's patches and kit in the block its bar 0 starts in (hashed at that bar's sample).
        let block_end = seq.now() + BLOCK as u64;
        let at = seq
            .clock()
            .sample_of(u64::from(KIT_STEP.load(Ordering::Relaxed)) * u64::from(STEP_TICKS));
        if KIT_PENDING.load(Ordering::Acquire) && at < block_end {
            GEN_LAST_HASH.store(hash.value(), Ordering::Relaxed);
            let offset = at.saturating_sub(seq.now()) as u32;
            track(synth, offset);
            // SAFETY: as above.
            for &(id, value) in unsafe { &*addr_of!(NEXT_KIT) } {
                hash.event(
                    at.saturating_sub(start),
                    &EventKind::SetParam {
                        part: PART_DRUMS,
                        id,
                        value,
                    },
                );
            }
            KIT_PENDING.store(false, Ordering::Release);
            GEN_CHANGES.fetch_add(1, Ordering::Release);
        }
        seq.run_block_in(scratch);
        let pos = seq.now() - BLOCK as u64 - start;
        for &(frame, kind) in seq.last_events() {
            hash.event(pos + u64::from(frame), &kind);
            synth.event(u32::from(frame), &kind);
        }
        GEN_HASH.store(hash.value(), Ordering::Relaxed);
        if let Some(m) = seq.marker() {
            SECTION.store(m.section, Ordering::Relaxed);
            GEN_BAR.store(m.bar, Ordering::Relaxed);
        }
        while let Some(o) = seq.take_out() {
            if let SeqOut::Beat { beat, .. } = o {
                show_beat(beat == 0);
            }
        }
        ovl::sid_render(synth, l, r);
        true
    })
    .await;
    SF_GEN.store(false, Ordering::Release);
    SID_GEN.store(false, Ordering::Release);
    sid_part(false);
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sid gen", report);
    let _ = write!(
        Out,
        "sid: {} parameter changes not played, {} events dropped\r\n",
        synth.ignored, synth.dropped
    );
}

/// Core 0: USB MIDI in on the SID (PLAN M9.3, `sid live`, SPEC §13.16.4) until stopped: channels 1–5 on the
/// melodic voices, 10 on the drums; the small ring (`SF_LIVE_AHEAD`), played at once (no lookahead).
pub(crate) async fn play_sid_live() {
    let Some(_overlay) = claim_overlay(Member::Sid).await else {
        return;
    };
    use synth_core::sid::synth::Mode;
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let synth = sid_synth(Mode::Live);
    sid_part(true);
    let _ = write!(
        Out,
        "sid: live: USB MIDI in plays {} chip(s), {:?} (channels 1-{}, drums on 10; `stop` ends it)\r\n",
        synth.chips(),
        sid_model(),
        if synth.chips() == 2 { 5 } else { 2 }
    );
    SF_LIVE_IN.clear();
    SID_LIVE.store(true, Ordering::Release);
    SF_LIVE.store(true, Ordering::Release);
    let report = feed_pcm_fx::<false>(true, SF_LIVE_AHEAD, false, PCM_START, |l, r, _| {
        while let Ok((status, d1, d2)) = SF_LIVE_IN.try_receive() {
            synth.midi(0, status, d1, d2);
        }
        ovl::sid_render(synth, l, r);
        true
    })
    .await;
    SF_LIVE.store(false, Ordering::Release);
    SID_LIVE.store(false, Ordering::Release);
    sid_part(false);
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sid live", report);
}

/// Core 0: a MIDI file on the SID (PLAN M9.3, `sid midi on`, SPEC §13.16.4): its channels folded onto the 5 melodic
/// voices in order of first note, channel 10 on the drums, timed by the audio rendered (as `play_sf2`).
pub(crate) async fn play_sid_midi(midi: &'static [u8]) {
    let Some(_overlay) = claim_overlay(Member::Sid).await else {
        return;
    };
    use synth_core::midi::smf::{Smf, SmfPlayer};
    use synth_core::sid::synth::{LOOKAHEAD, Mode};
    let smf = match Smf::parse(midi) {
        Ok(smf) => smf,
        Err(e) => {
            let _ = write!(Out, "sid: not a playable MIDI file ({e:?})\r\n");
            return;
        }
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let synth = sid_synth(Mode::File);
    sid_part(true);
    let _ = write!(
        Out,
        "sid: playing a MIDI file ({} tracks) on {} chip(s), {:?}\r\n",
        smf.tracks(),
        synth.chips(),
        sid_model()
    );
    let mut player = SmfPlayer::new(smf);
    let (mut now, mut tail) = (0u64, 0u32);
    let tail_max = (LOOKAHEAD + (SF_TAIL_S * SAMPLE_RATE) as u32) / BLOCK as u32;
    let report = feed_pcm(true, |l, r| {
        player.take_until(now + BLOCK as u64, |at, status, d1, d2| {
            synth.midi(at.saturating_sub(now) as u32, status, d1, d2);
        });
        ovl::sid_render(synth, l, r);
        now += BLOCK as u64;
        if player.finished() {
            tail += 1;
        }
        tail <= tail_max
    })
    .await;
    while BIG_HEAD.load(Ordering::Acquire) != BIG_TAIL.load(Ordering::Acquire) {
        Timer::after_millis(2).await;
    }
    sid_part(false);
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("sid midi", report);
    let _ = write!(Out, "sid: {} channels past the fifth dropped\r\n", synth.extra_channels);
}

/// Core 0: plays a C64 SID tune (PLAN M8.6), its start song, until stopped: `synth_core::sid` emulates the 6502 and
/// the chip here, the C64's RAM and the write buffer in the PSRAM, into `PCM` (as `play_mod`).
#[cfg(feature = "storage-sd")]
pub(crate) async fn play_sid(len: usize) {
    let Some(_overlay) = claim_overlay(Member::C64).await else {
        return;
    };
    use synth_core::sid::{MAX_WRITES, SidFile, SidPlayer, Write};
    if len > SID_RAM_AT {
        let _ = write!(Out, "sid: file too big\r\n");
        return;
    }
    // SAFETY: the SD task wrote `len` bytes at the start and leaves the PSRAM alone until MIDI_PLAYING is cleared
    // (it waits for the player to stop before loading); the three regions don't overlap (`len` ≤ SID_RAM_AT).
    // The write buffer is 4-byte aligned (SID_WRITES_AT is) and filled with valid values before it is borrowed.
    let (data, ram, writes) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE;
        let data = core::slice::from_raw_parts(base as *const u8, len);
        let ram = core::slice::from_raw_parts_mut((base + SID_RAM_AT) as *mut u8, 0x1_0000);
        let w = (base + SID_WRITES_AT) as *mut Write;
        for i in 0..MAX_WRITES {
            w.add(i).write((0, 0, 0));
        }
        (data, ram, core::slice::from_raw_parts_mut(w, MAX_WRITES))
    };
    let file = match SidFile::parse(data) {
        Ok(f) => f,
        Err(e) => {
            let _ = write!(Out, "sid: not a SID tune ({e:?})\r\n");
            return;
        }
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let mut player = match SidPlayer::new(&file, ram, writes, 0) {
        Ok(p) => p,
        Err(e) => {
            MIDI_PLAYING.store(false, Ordering::Release);
            let _ = write!(Out, "sid: cannot load ({e:?})\r\n");
            return;
        }
    };
    fn text(t: &[u8]) -> &str {
        let t = t.split(|&b| b == 0).next().unwrap_or(&[]);
        core::str::from_utf8(t).unwrap_or("?")
    }
    let _ = write!(
        Out,
        "sid: playing \"{}\" by {} ({}), song {} of {}, {} {:?}, {} Hz frames\r\n",
        text(&file.name),
        text(&file.author),
        text(&file.released),
        file.start_song,
        file.songs,
        if file.rsid { "RSID" } else { "PSID" },
        file.model,
        player.frame_hz() as u32
    );
    let report = feed_pcm(true, |l, r| {
        ovl::c64_render(&mut player, l, r, synth_core::sid::PLAY_GAIN);
        true
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    if player.stuck > 0 {
        let _ = write!(Out, "sid: the tune's code overran its time {} times\r\n", player.stuck);
    }
    report_pcm("sid", report);
}

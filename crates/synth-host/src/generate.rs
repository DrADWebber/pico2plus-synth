// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host gen`: a generated track to WAV, with its event hash (SPEC §13.11.3, REQ GEN-9).

use std::fs::File;
use std::io::{BufWriter, Write};

use synth_core::engine::EngineKind;
use synth_core::event::{Event, EventKind, Target};
use synth_core::generative::arrange::SectionKind;
use synth_core::generative::compose::{Composer, PART_DRUMS};
use synth_core::generative::endless::Endless;
use synth_core::generative::{GEN_VERSION, TrackId};
use synth_core::seq::SeqEvent;
use synth_core::seq::hash::EventHash;
use synth_core::seq::pattern::Pattern;
use synth_core::sid::chip::Model;
use synth_core::sid::synth::{LOOKAHEAD, Mode, SidSynth};
use synth_core::storage::library::factory_patch;
use synth_core::synth::Synth;
use synth_core::{BLOCK, NUM_PARTS, SAMPLE_RATE};

use crate::{assets, sf2_play, smf, wav};
use synth_core::sf2::subset::Needs;

/// Seconds rendered after the last bar (release and effect tails).
pub const TAIL_S: f32 = 2.0;

pub const USAGE: &str = "synth-host gen \"<id>\" [-o out.wav] [--midi out.mid] [--sf font.sf2|.sf3] [--room MB] [--needs [--no-drums]] [--sid] [--chips 1|2] [--model 6581|8580] [--kit map.json [--kits DIR] [--kit-gain G]] [--bars N] [--tracks N] [--hash] [--events out.txt]";

/// The board's room for one track's font subset (PLAN M8.11, two areas: the playing track's and the next one's), as
/// firmware/src/app/sf2_player.rs lays out the PSRAM (`gen_area_len`, which asserts these numbers): half of the
/// loading area (`LOAD_MAX`) less the font's preset data copy and, for an SF3 font, its decoding room (1 MB).
pub const BOARD_LOAD_MAX: usize = 0x78_E000;
pub const BOARD_PDTA_LEN: usize = 256 * 1024;
pub const BOARD_SF3_ROOM: usize = 1024 * 1024;
pub fn board_track_room(sf3: bool) -> usize {
    ((BOARD_LOAD_MAX - BOARD_PDTA_LEN - if sf3 { BOARD_SF3_ROOM } else { 0 }) / 2) & !0xFFF
}
/// A font bigger than this is not loaded whole on the board (`LOAD_MAX` less room for a MIDI file).
pub const BOARD_WHOLE_MAX: usize = BOARD_LOAD_MAX - 256 * 1024;

/// What a generated track needs of a font (PLAN M8.11): its composer run to its end, as the board does it.
pub fn track_needs(id: &TrackId, bars: Option<u32>, factory: &[u8]) -> Box<Needs> {
    let mut needs = Box::new(Needs::NONE);
    let mut c = composer(id, bars, factory);
    needs.from_composer(&mut c, &mut Pattern::new());
    // Each program's keys and velocities widened to their span: room for what an energy change adds (~0.1 %
    // more samples for GeneralUser GS).
    needs.widen();
    needs
}

/// One track of a run.
pub struct TrackOut {
    pub id: TrackId,
    pub bars: u32,
    pub bpm: u32,
    /// One bar's ticks (its meter, SPEC §13.15.3) and the meter's MIDI time signature (FF 58).
    pub bar_ticks: u64,
    pub time_signature: [u8; 4],
    /// Its bar 0, in sequencer ticks since Start.
    pub start_tick: u64,
    /// The event hash at the end of this track: just before the next track's kit (as the board prints it), or at
    /// the end of the run for the last track.
    pub hash: u32,
    /// The sections' starts, in ticks since the track's bar 0.
    pub markers: Vec<(u64, &'static str)>,
    /// Its bar 0's sample (where the next track's kit applies).
    pub start_sample: u64,
}

/// What a run produced.
pub struct Generated {
    pub audio: Vec<(f32, f32)>,
    /// One line per event: absolute sample, then the event.
    pub events: Vec<String>,
    /// The events at their sequencer ticks since Start (for the MIDI file).
    pub ticks: Vec<(u64, EventKind)>,
    /// The events at their samples (for the SID set).
    pub timed: Vec<(u64, EventKind)>,
    pub tracks: Vec<TrackOut>,
    /// The drum part's bus (before the mix): its RMS over the run, and what playing it cost (`DrumCost`).
    pub drum_rms: f32,
    pub drum_cost: DrumCost,
}

/// What the drum part took on the PC (SPEC §16.12's measurement): voice-blocks (a voice sounding for a block) of
/// the drum part and of the other parts, and the time spent on each. With a kit the drum part's are the kit's SF2
/// voices (its notes and render), else the drum engine's voices (their share of the synth's voice time).
#[derive(Clone, Copy, Debug, Default)]
pub struct DrumCost {
    pub drum_voice_blocks: u64,
    pub drum_ns: u128,
    pub other_voice_blocks: u64,
    pub other_ns: u128,
    /// The most drum voices at once.
    pub drum_peak: usize,
}

/// The generator's drum part on a sample kit (SPEC §16.12, DRM-6): the kit's SF2 image, its synth's gain and voices.
pub struct KitDrums<'a> {
    pub image: &'a [u8],
    pub gain: f32,
    pub voices: usize,
}

/// The kit synth's gain: brings a kit near the drum engine's level on the drum part's bus (measured with
/// `gen --kit`, SPEC §16.12; the board uses the same).
pub const KIT_GAIN: f32 = synth_core::kit::play::GEN_KIT_GAIN;
/// The kit synth's voices (the board's `GEN_KIT_VOICES`).
pub const KIT_VOICES: usize = synth_core::kit::play::GEN_KIT_VOICES;

/// A composer for `id` that knows the factory patches, ending after `bars` bars if given.
fn composer(id: &TrackId, bars: Option<u32>, factory: &[u8]) -> Composer {
    let mut c = Composer::new(id);
    c.learn(|i| {
        factory_patch(factory, usize::from(i))
            .map(|p| (EngineKind::of(&p), p.get(synth_core::params::ids::FILTER_CUTOFF)))
    });
    if let Some(b) = bars {
        c.end_after(b.max(1));
    }
    c
}

/// Renders `tracks` tracks of an endless session from `id` (SPEC §13.11.1: each next id from `Endless`, no gaps,
/// the tempo gliding into the next track, its kit at its bar 0), each at most `bars` bars, then stops and renders a
/// short tail. The board plays the same chain, so its per-track hashes match.
#[cfg(test)]
pub fn generate(id: &TrackId, bars: Option<u32>, tracks: u32) -> Result<Generated, String> {
    generate_with(id, bars, tracks, &mut |_| true)
}

/// Tries to replace a refused track by the ones after it in the endless chain (the board's rule for a track whose
/// samples don't fit, PLAN M8.11).
const SKIPS_MAX: u32 = 4;

/// [`generate`], where a track `accept` refuses (its samples don't fit the board's PSRAM) is replaced by the next
/// one in the endless chain, as the board does (PLAN M8.11), up to [`SKIPS_MAX`] times.
pub fn generate_with(
    id: &TrackId,
    bars: Option<u32>,
    tracks: u32,
    accept: &mut dyn FnMut(&TrackId) -> bool,
) -> Result<Generated, String> {
    generate_kit(id, bars, tracks, accept, None)
}

/// [`generate_with`], the drum part played on a sample kit when `kit` is given (SPEC §16.12, DRM-6), as the board
/// does it: the synth plays part 0 outside (`Synth::set_outside_part`), its notes go to the kit's SF2 synth
/// (`kit::play::play_outside`), which renders into part 0's bus in the same block, before the mix.
pub fn generate_kit(
    id: &TrackId,
    bars: Option<u32>,
    tracks: u32,
    accept: &mut dyn FnMut(&TrackId) -> bool,
    kit: Option<&KitDrums>,
) -> Result<Generated, String> {
    generate_kit_with_factory(id, bars, tracks, accept, kit, &assets::factory_image()?)
}

/// [`generate_kit`] with the factory patch bank supplied by the caller instead of read from the host's asset tree
/// (`assets::factory_image`). Lets an embedded host (e.g. the game) carry `firmware/assets/factory.bin` and render
/// without the source tree. Pass the same JSF1 image `factory_image` builds.
pub fn generate_kit_with_factory(
    id: &TrackId,
    bars: Option<u32>,
    tracks: u32,
    accept: &mut dyn FnMut(&TrackId) -> bool,
    kit: Option<&KitDrums>,
    factory: &[u8],
) -> Result<Generated, String> {
    use synth_core::sf2::Font;
    use synth_core::sf2::synth::Sf2Synth;
    use synth_core::synth::PartBuses;
    let kit_font = match kit {
        Some(k) => Some(Font::parse(k.image).map_err(|e| format!("the kit image doesn't parse: {e:?}"))?),
        None => None,
    };
    let mut kit_synth = kit_font.map(|f| {
        let mut s = Box::new(Sf2Synth::new(f));
        s.gain = kit.map_or(KIT_GAIN, |k| k.gain);
        s.voice_limit = kit.map_or(KIT_VOICES, |k| k.voices);
        synth_core::kit::play::prepare_kit(&mut s);
        s
    });
    let has = kit_font.map_or(0, |f| synth_core::kit::image::roles_of(&f));
    let mut cost = DrumCost::default();
    let mut drum_sq = 0.0_f64;
    let mut buses = Box::new(PartBuses::new());
    if id.version != GEN_VERSION {
        return Err(format!("version {} not supported (this is G{GEN_VERSION})", id.version));
    }
    let mut endless = Endless::new(id.mood);
    let mut pick = |endless: &mut Endless, mut n: TrackId| -> Result<TrackId, String> {
        for _ in 0..SKIPS_MAX {
            if accept(&n) {
                return Ok(n);
            }
            n = endless.next(&n);
        }
        if accept(&n) {
            Ok(n)
        } else {
            Err("no track in the chain fits".into())
        }
    };
    let first = pick(&mut endless, *id)?;
    let id = &first;
    let mut cur = composer(id, bars, factory);
    let mut ids = vec![*id];
    let mut next = None;
    if tracks > 1 {
        let n = endless.next(id);
        let n = pick(&mut endless, n)?;
        cur.glide_to(composer(&n, bars, factory).bpm());
        next = Some(n);
    }
    let mut synth = Box::new(Synth::new());
    if kit.is_some() {
        synth.set_outside_part(Some(PART_DRUMS));
    }
    for (part, id, value) in cur.setup() {
        synth.handle_event(&Event::now(EventKind::SetParam { part, id, value }));
    }
    synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Start)));
    let (mut pattern, mut loads) = (Box::new(Pattern::new()), [None; NUM_PARTS]);
    let mut loaded: [Option<u8>; NUM_PARTS] = [None; NUM_PARTS];
    let mut hash = EventHash::new();
    let (mut events, mut ticks, mut audio) = (Vec::new(), Vec::new(), Vec::new());
    let mut timed: Vec<(u64, EventKind)> = Vec::new();
    let mut out: Vec<TrackOut> = Vec::new();
    let new_track = |id: &TrackId, c: &Composer, start_tick: u64| TrackOut {
        id: *id,
        bars: 0,
        bpm: c.bpm(),
        bar_ticks: c.bar_ticks(),
        time_signature: c.meter().time_signature(),
        start_tick,
        hash: 0,
        markers: Vec::new(),
        start_sample: 0,
    };
    out.push(new_track(id, &cur, 0));
    let mut done = false;
    // The next track's kit and the tick of its bar 0, applied (and hashed) at that bar.
    let mut pending_kit: Option<u64> = None;
    let mut end: Option<u64> = None;
    let mut stopped = false;
    let mut block: u64 = 0;
    loop {
        let now = block * BLOCK as u64;
        // One bar ahead: the composer's next bar goes in as soon as the sequencer has room.
        if !done && synth.sequencer().wants_pattern() {
            let mut first_bar = out.len() == 1 && out[0].bars == 0;
            let mut ok = cur.next_bar(&mut pattern, &mut loads);
            if !ok && let Some(nid) = next.take() {
                // The next track: its bar 0 follows this track's last bar.
                let start_tick = out.iter().map(|t| u64::from(t.bars) * t.bar_ticks).sum::<u64>();
                cur = composer(&nid, bars, factory);
                ids.push(nid);
                if ids.len() < tracks as usize {
                    let n = endless.next(&nid);
                    let n = pick(&mut endless, n)?;
                    cur.glide_to(composer(&n, bars, factory).bpm());
                    next = Some(n);
                }
                for (part, id, value) in cur.setup() {
                    synth.handle_event(&Event::now(EventKind::SetParam { part, id, value }));
                }
                out.push(new_track(&nid, &cur, start_tick));
                pending_kit = Some(start_tick);
                first_bar = false;
                ok = cur.next_bar(&mut pattern, &mut loads);
            }
            if ok {
                // Patches load as soon as their bar is queued (a bar early: in the outro's drums-only bars); a part
                // keeps its patch if it's the same one (the drum kit, the riser).
                // For the MIDI file, each load is also that part's GM program at the bar's start (PLAN M8.11; the
                // patch loads themselves aren't events): the style's choice for the font set (SPEC §13.15.1,
                // `Composer::program`), as the board sends it. The sort keeps it before the bar's notes.
                let bar_tick = out.last().map_or(0, |t| t.start_tick + u64::from(t.bars) * t.bar_ticks);
                for (part, load) in loads.iter().enumerate() {
                    if let Some(index) = *load {
                        let program = EventKind::Program {
                            to: Target::Part(part as u8),
                            bank: 0,
                            program: cur.program(part as u8, index),
                        };
                        ticks.push((bar_tick, program));
                    }
                    if let Some(index) = *load
                        && loaded[part] != Some(index)
                    {
                        let patch = factory_patch(factory, usize::from(index))
                            .ok_or_else(|| format!("no factory patch {}", index + 1))?;
                        synth.load_patch(part, &patch);
                        loaded[part] = Some(index);
                    }
                }
                // The first track's kit: now, before anything plays (part of the event stream, so in the hash).
                if first_bar {
                    for &(id, value) in cur.kit() {
                        let kind = EventKind::SetParam {
                            part: PART_DRUMS,
                            id,
                            value,
                        };
                        synth.handle_event(&Event::now(kind));
                        hash.event(now, &kind);
                        events.push(format!("{now} {kind:?}"));
                        timed.push((now, kind));
                    }
                }
                synth.sequencer().submit(&pattern);
                if let Some(t) = out.last_mut() {
                    t.bars += 1;
                }
            } else {
                done = true;
            }
        }
        // The next track's kit, in the block its bar 0 falls in (hashed at that bar's sample).
        if let Some(tick) = pending_kit {
            let at = synth.sequencer().clock().sample_of(tick);
            if at < now + BLOCK as u64 {
                let k = out.len() - 2;
                out[k].hash = hash.value();
                out[k + 1].start_sample = at;
                for &(id, value) in cur.kit() {
                    let kind = EventKind::SetParam {
                        part: PART_DRUMS,
                        id,
                        value,
                    };
                    synth.handle_event(&Event::now(kind));
                    hash.event(at, &kind);
                    events.push(format!("{at} {kind:?}"));
                    timed.push((at, kind));
                }
                pending_kit = None;
            }
        }
        // The end of the last bar (known once the last track's first bar has set its tempo): stop there.
        if end.is_none() && done && pending_kit.is_none() && block > 0 {
            let total = out.iter().map(|t| u64::from(t.bars) * t.bar_ticks).sum::<u64>();
            end = Some(synth.sequencer().clock().sample_of(total));
        }
        if !stopped && end.is_some_and(|e| now + BLOCK as u64 > e) {
            synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Stop)));
            stopped = true;
        }
        if end.is_some_and(|e| now >= e + (TAIL_S * SAMPLE_RATE) as u64) {
            break;
        }
        // The synth's block in its steps (as `process_block`), the kit into the drum part's bus between.
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.begin_block();
        buses.clear();
        let mut sounding;
        {
            let (mut all, _) = synth.split_voices(synth_core::MAX_VOICES);
            let drums = all.part_voices(PART_DRUMS);
            let others = all.active() - drums;
            let t = std::time::Instant::now();
            all.control();
            sounding = all.render(&mut buses);
            let ns = t.elapsed().as_nanos();
            cost.other_voice_blocks += others as u64;
            if kit.is_none() {
                // The drum engine's share of the voices' time.
                let n = (drums + others).max(1) as u128;
                cost.drum_ns += ns * drums as u128 / n;
                cost.other_ns += ns * others as u128 / n;
                cost.drum_voice_blocks += drums as u64;
                cost.drum_peak = cost.drum_peak.max(drums);
            } else {
                cost.other_ns += ns;
            }
        }
        if let Some(k) = kit_synth.as_mut() {
            let t = std::time::Instant::now();
            for o in synth.outside_notes() {
                synth_core::kit::play::play_outside(k, o, has);
            }
            let d = usize::from(PART_DRUMS);
            k.render(&mut buses.left[d], &mut buses.right[d]);
            cost.drum_ns += t.elapsed().as_nanos();
            cost.drum_voice_blocks += k.active() as u64;
            cost.drum_peak = cost.drum_peak.max(k.active());
            sounding |= 1 << PART_DRUMS;
        }
        let d = usize::from(PART_DRUMS);
        drum_sq += buses.left[d]
            .iter()
            .chain(buses.right[d].iter())
            .map(|&x| f64::from(x) * f64::from(x))
            .sum::<f64>();
        synth.clear_outside();
        synth.finish_block(&buses, sounding, &mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        let clock = *synth.sequencer().clock();
        for &(frame, kind) in synth.sequencer().last_events() {
            let sample = now + u64::from(frame);
            hash.event(sample, &kind);
            events.push(format!("{sample} {kind:?}"));
            ticks.push((clock.tick_at(sample), kind));
            timed.push((sample, kind));
        }
        block += 1;
    }
    if let Some(t) = out.last_mut() {
        t.hash = hash.value();
    }
    // Section markers: each section's first bar (a bar is the track's `bar_ticks`).
    for t in &mut out {
        let plan = *Composer::new(&t.id).plan();
        t.markers = (0..t.bars)
            .filter(|&b| plan.at(b).pos == 0)
            .map(|b| (u64::from(b) * t.bar_ticks, section_name(plan.at(b).kind)))
            .collect();
    }
    let drum_rms = (drum_sq / (2 * audio.len()).max(1) as f64).sqrt() as f32;
    Ok(Generated {
        audio,
        events,
        ticks,
        timed,
        tracks: out,
        drum_rms,
        drum_cost: cost,
    })
}

/// The SID set (SPEC §13.16): a run's events through `SidSynth` with `chips` chips of `model`, each track's SID
/// patches from its composer at its bar 0, and `tail_s` seconds after the last event.
pub fn render_sid(g: &Generated, chips: u8, model: Model, tail_s: f32) -> Vec<(f32, f32)> {
    let mut sid = Box::new(SidSynth::new(chips, model, Mode::Gen));
    let last = g.timed.last().map_or(0, |e| e.0);
    let end = last + u64::from(LOOKAHEAD) + (tail_s * SAMPLE_RATE) as u64;
    let mut audio = Vec::with_capacity(end as usize);
    let (mut next_event, mut next_track) = (0usize, 0usize);
    let mut now = 0u64;
    while now < end {
        while let Some(t) = g.tracks.get(next_track)
            && t.start_sample < now + BLOCK as u64
        {
            let c = Composer::new(&t.id);
            sid.set_track((t.start_sample.max(now) - now) as u32, c.sid_patches(), c.drumless());
            next_track += 1;
        }
        while let Some(&(at, kind)) = g.timed.get(next_event)
            && at < now + BLOCK as u64
        {
            sid.event((at.max(now) - now) as u32, &kind);
            next_event += 1;
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        sid.render(&mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        now += BLOCK as u64;
    }
    audio
}

/// A track's subset of the font at `path` in `room` bytes, with a line about it (`None` if it doesn't fit even
/// halved: the board refuses it too, and the track is then silent here).
fn print_subset(text: &str, path: &str, needs: &Needs, room: usize) -> Option<Vec<u8>> {
    let progs = needs.keys.iter().filter(|&&k| k != 0).count();
    let t0 = std::time::Instant::now();
    match sf2_play::subset_of_file(path, needs, room) {
        Ok((img, s)) => {
            println!(
                "{text}: {progs} programs + {} drum keys: {} samples ({} halved), {:.2} MB of samples, image {:.2} of {:.2} MB, {} ms",
                needs.drum_keys.count_ones(),
                s.kept,
                s.halved,
                s.sample_bytes as f32 / 1_048_576.0,
                img.len() as f32 / 1_048_576.0,
                room as f32 / 1_048_576.0,
                t0.elapsed().as_millis()
            );
            Some(img)
        }
        Err(e) => {
            println!("{text}: refused: {e}");
            None
        }
    }
}

fn section_name(k: SectionKind) -> &'static str {
    match k {
        SectionKind::Intro => "Intro",
        SectionKind::Build => "Build",
        SectionKind::Drop => "Drop",
        SectionKind::Breakdown => "Breakdown",
        SectionKind::Groove => "Groove",
        SectionKind::Outro => "Outro",
        SectionKind::Rise => "Rise",
        SectionKind::Float => "Float",
        SectionKind::Ebb => "Ebb",
        SectionKind::Verse => "Verse",
        SectionKind::PreChorus => "Pre-chorus",
        SectionKind::Chorus => "Chorus",
        SectionKind::Bridge => "Bridge",
        SectionKind::Solo => "Solo",
        SectionKind::Add => "Add",
        SectionKind::Cycle => "Cycle",
        SectionKind::Phase => "Phase",
        SectionKind::Thin => "Thin",
        SectionKind::Stop => "Stop",
        SectionKind::Head => "Head",
        SectionKind::Trade => "Trading fours",
    }
}

/// `synth-host gen …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let id_text = args.first().ok_or_else(usage)?;
    let id = TrackId::parse(id_text).ok_or_else(|| format!("not a track id: {id_text:?} (e.g. \"g3 s=2a e=70\")"))?;
    let (mut out, mut midi, mut bars, mut want_hash, mut events_path, mut tracks) = (None, None, None, false, None, 1);
    let mut font: Option<String> = None;
    let (mut room, mut needs_only, mut no_drums) = (None, false, false);
    let (mut sid, mut chips, mut model) = (false, 2u8, Model::Mos6581);
    let (mut kit_map, mut kits_dir, mut kit_gain): (Option<String>, Option<String>, f32) = (None, None, KIT_GAIN);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out = Some(it.next().ok_or_else(usage)?.clone()),
            "--midi" => midi = Some(it.next().ok_or_else(usage)?.clone()),
            "--sf" => font = Some(it.next().ok_or_else(usage)?.clone()),
            "--bars" => bars = Some(it.next().and_then(|b| b.parse().ok()).ok_or_else(usage)?),
            "--tracks" => {
                tracks = it
                    .next()
                    .and_then(|b| b.parse::<u32>().ok())
                    .ok_or_else(usage)?
                    .clamp(1, 100)
            }
            "--room" => {
                let mb: f32 = it.next().and_then(|v| v.parse().ok()).ok_or_else(usage)?;
                room = Some((mb * 1_048_576.0) as usize);
            }
            "--needs" => needs_only = true,
            // SPEC §16.12's measurement: each track's subset without the font's drum kit (a sample kit's place).
            "--no-drums" => no_drums = true,
            "--sid" => sid = true,
            "--chips" => {
                chips = match it.next().map(String::as_str) {
                    Some("1") => 1,
                    Some("2") => 2,
                    _ => return Err(usage()),
                }
            }
            "--model" => model = crate::sid_play::parse_model(it.next().ok_or_else(usage)?)?,
            "--hash" => want_hash = true,
            "--events" => events_path = Some(it.next().ok_or_else(usage)?.clone()),
            "--kit" => kit_map = Some(it.next().ok_or_else(usage)?.clone()),
            "--kits" => kits_dir = Some(it.next().ok_or_else(usage)?.clone()),
            "--kit-gain" => kit_gain = it.next().and_then(|g| g.parse().ok()).ok_or_else(usage)?,
            _ => return Err(usage()),
        }
    }
    if sid && font.is_some() {
        return Err("--sid and --sf are two sound sets: one at a time".into());
    }
    if kit_map.is_some() && (sid || font.is_some()) {
        return Err("--kit plays the engines' drum part on a kit (SPEC §16.12): not with --sf or --sid".into());
    }
    // The drum part on a sample kit (SPEC §16.12, DRM-6): the kit's image as the board builds it.
    let kit_image = match &kit_map {
        Some(path) => {
            let (map, image, notes) = crate::kit_play::load_kit(path, kits_dir.as_deref())?;
            for n in &notes {
                println!("kit: {n}");
            }
            println!(
                "kit {}: {} KB image (the board's 2 MB kit room)",
                map.name.as_str(),
                image.len() / 1024
            );
            Some(image)
        }
        None => None,
    };
    let kit = kit_image.as_deref().map(|image| KitDrums {
        image,
        gain: kit_gain,
        voices: KIT_VOICES,
    });
    // A style written for a SoundFont (SPEC §13.15.1: its first set) plays through the engines without one.
    if font.is_none() && !sid && id.style.style().first == synth_core::generative::style::SoundSet::Font {
        println!(
            "note: {} is written for a SoundFont (--sf font.sf2); the engines play it here",
            id.style.key()
        );
    }
    // With --tracks N: an endless session, one track straight after another, as the board plays it (GEN-8).
    let numbered = |path: &str, k: usize| match path.rsplit_once('.') {
        Some((stem, ext)) if tracks > 1 => format!("{stem}-{}.{ext}", k + 1),
        _ => path.to_string(),
    };
    // A font too big for the board's PSRAM, or an SF3, or `--room`: each track through a subset of what it needs,
    // built in the room the board has for it (PLAN M8.11).
    let factory = assets::factory_image()?;
    let per_track = match &font {
        Some(path) => {
            let len = std::fs::metadata(path)
                .map_err(|e| format!("cannot read {path}: {e}"))?
                .len() as usize;
            let sf3 = path.to_ascii_lowercase().ends_with(".sf3");
            room.or((sf3 || len > BOARD_WHOLE_MAX || needs_only).then(|| board_track_room(sf3)))
        }
        None => None,
    };
    let id_text = |t: &TrackId| {
        let mut text = String::new();
        let _ = t.write(&mut text);
        text
    };
    if needs_only {
        let (Some(path), Some(room)) = (&font, per_track) else {
            return Err("--needs wants --sf".into());
        };
        // The chain as the board walks it: a track that doesn't fit is replaced by the next one.
        let mut endless = Endless::new(id.mood);
        let (mut t, mut skips) = (id, 0);
        let mut played = 0;
        while played < tracks {
            let mut needs = track_needs(&t, bars, &factory);
            if no_drums {
                needs.drum_keys = 0;
            }
            let fits = print_subset(&id_text(&t), path, &needs, room).is_some();
            if fits || skips >= SKIPS_MAX {
                played += 1;
                skips = 0;
            } else {
                skips += 1;
            }
            t = endless.next(&t);
        }
        return Ok(());
    }
    // Each track's subset, made when the chain reaches it (a track that doesn't fit is skipped, as on the board).
    let mut images: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    let g = match (&font, per_track) {
        (Some(path), Some(room)) => generate_with(&id, bars, tracks, &mut |t| {
            let text = id_text(t);
            if images.contains_key(&text) {
                return true;
            }
            match print_subset(&text, path, &track_needs(t, bars, &factory), room) {
                Some(img) => {
                    images.insert(text, img);
                    true
                }
                None => false,
            }
        })?,
        _ => generate_kit(&id, bars, tracks, &mut |_| true, kit.as_ref())?,
    };
    if font.is_none() && !sid {
        let c = g.drum_cost;
        let per = |ns: u128, vb: u64| ns as f64 / vb.max(1) as f64;
        println!(
            "drum part: {} (bus RMS {:.4}, up to {} voices); {} drum voice-blocks at {:.0} ns, {} other voice-blocks \
             at {:.0} ns (PC)",
            if kit.is_some() { "the kit" } else { "the drum engine" },
            g.drum_rms,
            c.drum_peak,
            c.drum_voice_blocks,
            per(c.drum_ns, c.drum_voice_blocks),
            c.other_voice_blocks,
            per(c.other_ns, c.other_voice_blocks)
        );
    }
    let font = match (&font, per_track) {
        (Some(path), None) => Some(std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?),
        _ => None,
    };
    let subsets = font.is_none() && per_track.is_some();
    // Through a SoundFont (PLAN M8.11): each track's MIDI file rendered through it, one after another.
    let mut sf_audio: Vec<(f32, f32)> = Vec::new();
    for (k, t) in g.tracks.iter().enumerate() {
        let mut text = String::new();
        t.id.write(&mut text).map_err(|e| e.to_string())?;
        println!("{text}: {} bars at {} BPM", t.bars, t.bpm);
        if want_hash {
            println!("hash {:08x}", t.hash);
        }
        if midi.is_some() || font.is_some() || subsets {
            // This track's events, from its bar 0 to the next track's.
            let end = g.tracks.get(k + 1).map_or(u64::MAX, |n| n.start_tick);
            let mine: Vec<(u64, EventKind)> = g
                .ticks
                .iter()
                .filter(|(tick, _)| (t.start_tick..end).contains(tick))
                .map(|&(tick, kind)| (tick - t.start_tick, kind))
                .collect();
            let (bytes, skipped) = smf::write(&text, t.bpm * 100, t.time_signature, &t.markers, &mine);
            if let Some(path) = &midi {
                let path = numbered(path, k);
                std::fs::write(&path, &bytes).map_err(|e| format!("cannot write {path}: {e}"))?;
                println!("wrote {path} ({skipped} parameter changes without a CC left out)");
            }
            let last = k + 1 == g.tracks.len();
            if let Some(font) = font.as_ref().or(images.get(&text)) {
                // Through the engines' effects as on the board (the font's per-channel reverb and chorus sends).
                let r = sf2_play::render_tail_fx(font, &bytes, if last { 2.0 } else { 0.0 })?;
                println!("  through the font: up to {} voices", r.peak_voices);
                sf_audio.extend(r.audio);
            }
        }
    }
    println!("{} events", g.events.len());
    if let Some(path) = &events_path {
        std::fs::write(path, g.events.join("\n") + "\n").map_err(|e| format!("cannot write {path}: {e}"))?;
    }
    let audio = if sid {
        // The SID set (SPEC §13.16): the same events, played by one or two chips.
        let a = render_sid(&g, chips, model, TAIL_S);
        println!("through the SID: {chips} chip(s), {model:?}");
        a
    } else if font.is_some() || subsets {
        sf_audio
    } else {
        g.audio
    };
    if let Some(path) = out {
        let file = File::create(&path).map_err(|e| format!("cannot create {path}: {e}"))?;
        let mut w = BufWriter::new(file);
        wav::write_stereo_i16(&mut w, SAMPLE_RATE as u32, &audio).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        println!("wrote {path}: {:.1} s", audio.len() as f32 / SAMPLE_RATE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-13
    #[test]
    fn a_3_4_or_6_8_track_has_12_step_bars_and_its_time_signature_in_the_midi_file() {
        use synth_core::generative::style::Meter;
        // SPEC §13.15.3: an endless chain of two 4-bar 3/4 tracks: the second starts after 4 bars of 2,880 ticks, keeps
        // the meter, and the run is 8 such bars plus the tail.
        let id = TrackId::parse("g3 st=minimal s=3 m=34").unwrap();
        let g = generate(&id, Some(4), 2).unwrap();
        assert_eq!(g.tracks[1].start_tick, 4 * 2_880);
        assert_eq!(g.tracks[1].id.meter, Meter::Three4);
        assert_eq!(g.tracks[0].time_signature, [3, 2, 24, 8]);
        let bpm = |k: usize| g.tracks[k].bpm as f32;
        let want = 4.0 * 180.0 / bpm(0) + 4.0 * 180.0 / bpm(1) + TAIL_S;
        let len_s = g.audio.len() as f32 / SAMPLE_RATE;
        assert!((len_s - want).abs() < 0.3, "{len_s:.2} s, want {want:.2}");
        let (bytes, _) = smf::write("t", 12_000, g.tracks[0].time_signature, &g.tracks[0].markers, &g.ticks);
        assert!(
            bytes.windows(7).any(|w| w == [0xFF, 0x58, 0x04, 3, 2, 24, 8]),
            "FF 58 3/4"
        );
        let g = generate(&TrackId::parse("g3 st=minimal s=3 m=68").unwrap(), Some(2), 1).unwrap();
        assert_eq!(g.tracks[0].time_signature, [6, 3, 24, 8]);
        let g = generate(&TrackId::parse("g3 st=minimal s=3").unwrap(), Some(2), 1).unwrap();
        assert_eq!(g.tracks[0].time_signature, [4, 2, 24, 8]);
    }

    // REQ: GEN-11, ENG-13
    #[test]
    fn the_parts_patches_become_general_midi_program_changes() {
        let id = TrackId::parse("g3 s=1").unwrap();
        let g = generate(&id, Some(2), 1).unwrap();
        // Each melodic part's first patch load is followed by its program, at the same tick.
        let programs: Vec<(u64, u8, u8)> = g
            .ticks
            .iter()
            .filter_map(|&(t, k)| match k {
                EventKind::Program {
                    to: Target::Part(p),
                    program,
                    ..
                } => Some((t, p, program)),
                _ => None,
            })
            .collect();
        for part in [1u8, 2, 3, 4] {
            assert!(
                programs.iter().any(|&(t, p, _)| p == part && t == 0),
                "part {part}: {programs:?}"
            );
        }
        // The bass plays a GM bass program; the file carries it on the bass channel (2: 0xC1).
        let bass = programs.iter().find(|p| p.1 == 1).unwrap().2;
        assert!((32..40).contains(&bass), "bass program {bass}");
        let (bytes, _) = smf::write("t", 12_000, [4, 2, 24, 8], &[], &g.ticks);
        assert!(
            bytes.windows(2).any(|w| w == [0xC1, bass]),
            "program change in the file"
        );
    }

    // REQ: GEN-14
    #[test]
    fn the_midi_files_programs_are_the_styles_font_choices_and_the_events_dont_move() {
        // SPEC §13.15.1: the MIDI export (and so `gen --sf`) sends each part the program `Composer::program` chose
        // from the style's lists; the event hash is the headless composer's whatever the set.
        let factory = assets::factory_image().unwrap();
        let info = |i: u8| {
            factory_patch(&factory, usize::from(i))
                .map(|p| (EngineKind::of(&p), p.get(synth_core::params::ids::FILTER_CUTOFF)))
        };
        for text in ["g3 st=minimal s=4", "g3 st=eurodance s=4", "g3 st=ambient s=4"] {
            let id = TrackId::parse(text).unwrap();
            let g = generate(&id, Some(4), 1).unwrap();
            let c = Composer::new(&id);
            let gm = &id.style.style().gm;
            let mut parts = 0;
            for &(_, k) in &g.ticks {
                if let EventKind::Program {
                    to: Target::Part(p),
                    program,
                    ..
                } = k
                {
                    let list = [gm.kit, gm.bass, gm.lead, gm.pad, gm.arp, gm.fx][usize::from(p)];
                    // An empty list (minimal's kit): the patch's own program, as before.
                    if !list.is_empty() {
                        assert_eq!(program, c.program(p, 0), "{text}: part {p}");
                        assert!(list.contains(&program), "{text}: part {p}: {program}");
                    }
                    parts += 1;
                }
            }
            assert_eq!(parts, 6, "{text}");
            assert_eq!(
                g.tracks[0].hash,
                synth_core::generative::event_hash(&id, 4, info),
                "{text}"
            );
        }
    }

    // REQ: GEN-9

    // REQ: GEN-9, ENG-14
    #[test]
    fn the_sid_set_plays_the_same_events_bit_identically() {
        // The set is not part of the id: the SID render reads the run's events and changes nothing in them; its audio
        // is bit-identical between runs, and audible.
        let id = TrackId::parse("g3 st=chiptune s=1").unwrap();
        let (a, b) = (generate(&id, Some(8), 1).unwrap(), generate(&id, Some(8), 1).unwrap());
        let before = a.events.clone();
        let sa = render_sid(&a, 2, Model::Mos6581, 0.5);
        let sb = render_sid(&b, 2, Model::Mos6581, 0.5);
        assert!(sa == sb, "SID audio bit-identical between runs");
        assert_eq!(a.events, before);
        assert_eq!(a.tracks[0].hash, b.tracks[0].hash);
        assert!(!a.timed.is_empty() && a.timed.len() >= a.ticks.len());
        let rms = crate::sid_play::tests::ac_rms(&sa);
        assert!(
            sa.iter()
                .all(|(l, r)| l.is_finite() && r.is_finite() && l.abs() <= 1.0 && r.abs() <= 1.0)
        );
        assert!(rms > 0.03, "{rms}");
        // Two chips are stereo (A left, B right); one chip is centred.
        assert!(sa.iter().any(|(l, r)| (l - r).abs() > 1e-3));
        let one = render_sid(&a, 1, Model::Mos8580, 0.5);
        assert!(one.iter().all(|(l, r)| l == r));
    }

    #[test]
    fn the_same_id_renders_the_same_events_and_audio() {
        let id = TrackId::parse("g3 s=1").unwrap();
        let (a, b) = (generate(&id, Some(4), 1).unwrap(), generate(&id, Some(4), 1).unwrap());
        assert_eq!(a.tracks[0].hash, b.tracks[0].hash);
        assert_eq!(a.events, b.events);
        assert!(a.audio == b.audio, "audio bit-identical between runs");
        let c = generate(&TrackId::parse("g3 s=2").unwrap(), Some(4), 1).unwrap();
        assert_ne!(a.tracks[0].hash, c.tracks[0].hash, "another seed, another track");
    }

    // REQ: GEN-9
    #[test]
    fn the_renderer_hashes_like_the_headless_composer() {
        // What the board compares with: the synth's own sequencer gives the same events as a bare one.
        let factory = assets::factory_image().unwrap();
        let info = |i: u8| {
            factory_patch(&factory, usize::from(i))
                .map(|p| (EngineKind::of(&p), p.get(synth_core::params::ids::FILTER_CUTOFF)))
        };
        for id in ["g3 s=5 e=80", "g3 st=techno s=6 c=70"] {
            let id = TrackId::parse(id).unwrap();
            assert_eq!(
                generate(&id, Some(8), 1).unwrap().tracks[0].hash,
                synth_core::generative::event_hash(&id, 8, info)
            );
        }
    }

    // REQ: GEN-8
    #[test]
    fn an_endless_chain_has_no_gaps_and_its_kits_change_at_bar_0() {
        let first = TrackId::parse("g3 s=11 e=75").unwrap();
        let g = generate(&first, Some(3), 3).unwrap();
        assert_eq!(g.tracks.len(), 3);
        // The ids follow the endless rule.
        let mut e = Endless::new(first.mood);
        assert_eq!(g.tracks[1].id, e.next(&first));
        assert_eq!(g.tracks[2].id, e.next(&g.tracks[1].id));
        // Each track starts where the last one's bars end, and the whole run is the bars plus one tail: no gaps.
        for (k, t) in g.tracks.iter().enumerate() {
            assert_eq!(
                t.start_tick,
                (3 * k) as u64 * u64::from(synth_core::seq::clock::BAR_TICKS)
            );
        }
        let len_s = g.audio.len() as f32 / SAMPLE_RATE;
        let bar_max = 240.0 / g.tracks.iter().map(|t| t.bpm).min().unwrap() as f32;
        let bar_min = 240.0 / g.tracks.iter().map(|t| t.bpm).max().unwrap() as f32;
        assert!(
            len_s >= 9.0 * bar_min + TAIL_S - 0.05 && len_s <= 9.0 * bar_max + TAIL_S + 0.05,
            "{len_s:.2} s for 9 bars of {bar_min:.3}..{bar_max:.3} s"
        );
        // Notes in every track, and each later track's kit at the sample of its bar 0 (and nowhere else).
        let sample = |line: &String| line.split(' ').next().unwrap().parse::<u64>().unwrap();
        let kit_samples: Vec<u64> = g
            .events
            .iter()
            .filter(|l| l.contains("SetParam") && l.contains("id: ParamId(600)"))
            .map(sample)
            .collect();
        assert_eq!(kit_samples.len(), 3, "{kit_samples:?}");
        let starts = kit_samples;
        for k in 0..3 {
            let end = starts.get(k + 1).copied().unwrap_or(u64::MAX);
            let notes = g
                .events
                .iter()
                .filter(|l| l.contains("NoteOn") && (starts[k]..end).contains(&sample(l)))
                .count();
            assert!(notes > 0, "track {k}");
        }
        assert!(starts[0] == 0 && starts[1] > 0 && starts[2] > starts[1]);
        // Reproducible, and the track hashes differ.
        let again = generate(&first, Some(3), 3).unwrap();
        assert_eq!(g.tracks[2].hash, again.tracks[2].hash);
        assert!(g.tracks[0].hash != g.tracks[1].hash && g.tracks[1].hash != g.tracks[2].hash);
    }

    // REQ: GEN-4, GEN-5
    #[test]
    fn a_generated_loop_is_audible_finite_and_the_right_length() {
        let g = generate(&TrackId::parse("g3 s=3").unwrap(), Some(4), 1).unwrap();
        let bar_s = 240.0 / g.tracks[0].bpm as f32;
        let len_s = g.audio.len() as f32 / SAMPLE_RATE;
        assert!((len_s - (4.0 * bar_s + TAIL_S)).abs() < 0.01, "{len_s:.2} s");
        assert!(g.audio.iter().all(|f| f.0.is_finite() && f.1.is_finite()));
        let rms = (g.audio.iter().map(|f| f.0 * f.0).sum::<f32>() / g.audio.len() as f32).sqrt();
        assert!(rms > 0.02, "rms {rms}");
        // Every note-on has a note-off by the end.
        let ons = g.events.iter().filter(|e| e.contains("NoteOn")).count();
        let offs = g.events.iter().filter(|e| e.contains("NoteOff")).count();
        assert_eq!(ons, offs);
    }

    // REQ: GEN-8, ENG-13
    #[test]
    fn a_track_whose_samples_dont_fit_is_replaced_by_the_next_in_the_chain() {
        // As the board does with a big font (PLAN M8.11): the refused track never plays, the chain goes on from it.
        let first = TrackId::parse("g3 s=11 e=75").unwrap();
        let mut e = Endless::new(first.mood);
        let refused = e.next(&first);
        let instead = e.next(&refused);
        let after = e.next(&instead);
        let mut asked = Vec::new();
        let g = generate_with(&first, Some(2), 3, &mut |t| {
            asked.push(*t);
            *t != refused
        })
        .unwrap();
        let ids: Vec<TrackId> = g.tracks.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![first, instead, after]);
        assert!(asked.contains(&refused));
        // Nothing fits: an error, not an endless loop.
        assert!(generate_with(&first, Some(2), 2, &mut |_| false).is_err());
    }

    // REQ: ENG-13
    #[test]
    fn a_generated_tracks_needs_are_its_programs_in_bank_0_and_the_rooms_fit_the_psram() {
        let id = TrackId::parse("g3 s=3").unwrap();
        let factory = assets::factory_image().unwrap();
        let needs = track_needs(&id, None, &factory);
        assert!(needs.bank0);
        assert!(needs.keys.iter().filter(|&&k| k != 0).count() >= 2);
        assert!(needs.drum_keys != 0);
        assert!(board_track_room(true) < board_track_room(false));
        assert!(board_track_room(false) * 2 + BOARD_PDTA_LEN <= BOARD_LOAD_MAX);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host render --kit <map.json> | --patch <factory drum patch>` (SPEC §16.10, PLAN M8.28/M8.29, REQ DRM-1,
//! DRM-3): drum machine patterns from a bank, played by the step sequencer through a kit, to a WAV.
//!
//! A sample kit goes the board's way (SPEC §16.1): its map is read, each mapped WAV is decoded by `kit::wav` (from the
//! zip in place through `fs::archive`, or from a folder), `KitImage` writes the kit's one-preset SoundFont, and
//! `Font::parse` + the SF2 synth play it; the pattern runs on a `Sequencer` whose drum-part notes go to channel 10,
//! and the font's audio goes through the engines' effects and master as in `sf2_play::render_tail_fx` (the
//! *Generator (SoundFont)* path). A modelled kit (`--patch`, factory patches 034–037) plays on the engines' part 1
//! (the drum part) with the synth's own sequencer. Events land on the 32-sample block they fall in (as `sf2`).

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use synth_core::event::{Event, EventKind, Target};
use synth_core::kit::bank::{self, Chain, PatternInfo};
use synth_core::kit::image::KitImage;
use synth_core::kit::map::KitMap;
use synth_core::kit::{ROLES, Role};
use synth_core::patch::Patch;
use synth_core::seq::clock::STEP_TICKS;
use synth_core::seq::pattern::Pattern;
use synth_core::seq::{SeqEvent, Sequencer};
use synth_core::sf2::Font;
use synth_core::sf2::synth::Sf2Synth;
use synth_core::storage::library::factory_patch;
use synth_core::synth::{PartBuses, Synth};
use synth_core::{BLOCK, NUM_PARTS, SAMPLE_RATE};

use crate::kits::{Store, decode_wav, join};
use crate::{analysis, assets, wav};

pub const USAGE: &str = "synth-host render (--kit <map.json> [--kits DIR] | --patch <factory drum patch>) --bank <bank.json> \
[--pattern N | --chain N] [--bars B] [--bpm X] [--swing %] -o <out.wav>";

/// Seconds rendered after the last bar.
pub const TAIL_S: f32 = 1.5;

/// The board's room for one kit's samples (SPEC §16.5).
pub const KIT_ROOM: usize = 2 << 20;

/// The SF2 image of a kit: each mapped role's WAV, read by `read` (a path relative to the map's folder), decoded and
/// written with the map's level, pan and tune. Roles whose WAV can't be read are left out, with a line in the
/// returned notes; no role at all is an error.
pub fn kit_image(
    map: &KitMap,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut notes = Vec::new();
    let mut samples = Vec::new();
    for r in Role::ALL {
        let file = map.file(r);
        if file.is_empty() {
            continue;
        }
        match read(file).and_then(|b| decode_wav(&b).map_err(|e| format!("{e:?}"))) {
            Ok((f, s)) if !s.is_empty() => samples.push((r, f.rate, s)),
            Ok(_) => notes.push(format!("{}: {file}: no samples", r.name())),
            Err(e) => notes.push(format!("{}: {file}: {e}", r.name())),
        }
    }
    let frames: usize = samples.iter().map(|(_, _, s)| s.len() + 46).sum();
    let mut buf = vec![0u8; 2 * frames + 1024 + 256 * ROLES];
    let mut img = KitImage::begin(&mut buf, &map.name).map_err(|e| format!("kit image: {e:?}"))?;
    for (r, rate, s) in &samples {
        let i = r.index();
        let res = img
            .start_sample(*r, *rate, map.level[i], map.pan[i], map.tune[i])
            .and_then(|()| img.push(s))
            .and_then(|()| img.end_sample());
        if let Err(e) = res {
            let _ = img.cancel_sample();
            notes.push(format!("{}: {e:?}", r.name()));
        }
    }
    let len = img.finish().map_err(|e| format!("kit image: {e:?}"))?;
    buf.truncate(len);
    Ok((buf, notes))
}

/// The patterns a render plays, in order, looped until the bars are done.
pub struct Feeder<'a> {
    src: &'a str,
    order: Vec<usize>,
    next: usize,
    bars_left: u32,
    /// Ticks from the start to the end of the last bar fed (the render's end once everything is fed).
    pub end_tick: u64,
    bpm_centi: Option<u32>,
    swing_permille: Option<u16>,
    pattern: Box<Pattern>,
}

impl<'a> Feeder<'a> {
    /// `order`: 0-based pattern numbers of the bank `src`; `bars`: how many bars to play in all (≥ 1).
    pub fn new(src: &'a str, order: Vec<usize>, bars: u32, bpm: Option<f32>, swing: Option<u16>) -> Self {
        Feeder {
            src,
            order,
            next: 0,
            bars_left: bars.max(1),
            end_tick: 0,
            bpm_centi: bpm.map(|b| (b * 100.0).round() as u32),
            swing_permille: swing.map(|s| s * 10),
            pattern: Box::new(Pattern::new()),
        }
    }

    /// The next pattern to queue, or `None` when the bars are done.
    pub fn next(&mut self) -> Result<Option<&Pattern>, String> {
        if self.bars_left == 0 || self.order.is_empty() {
            return Ok(None);
        }
        let index = self.order[self.next % self.order.len()];
        self.next += 1;
        let mut info = PatternInfo::new();
        bank::read_pattern(self.src, index, &mut self.pattern, &mut info).map_err(|e| {
            format!(
                "pattern {}: {:?} at line {}, column {}",
                index + 1,
                e.kind,
                e.line,
                e.column
            )
        })?;
        let p = &mut self.pattern;
        if let Some(b) = self.bpm_centi {
            p.bpm_centi = b;
        }
        if let Some(s) = self.swing_permille {
            p.swing_permille = s;
        }
        let bars = u32::from(p.bars).min(self.bars_left);
        self.bars_left -= bars;
        self.end_tick += u64::from(bars) * u64::from(p.steps_per_bar) * u64::from(STEP_TICKS);
        Ok(Some(&self.pattern))
    }
}

/// What plays the kit.
pub enum Sound<'a> {
    /// A kit's SF2 image, through the SF2 synth.
    Font(&'a [u8]),
    /// A drum patch on the engines' drum part.
    Patch(&'a Patch),
}

/// The bank's patterns of `feeder` through `sound`, until the end of its bars and `TAIL_S` after.
pub fn render(sound: Sound, feeder: &mut Feeder) -> Result<Vec<(f32, f32)>, String> {
    match sound {
        Sound::Font(image) => render_font(image, feeder),
        Sound::Patch(p) => render_patch(p, feeder),
    }
}

/// The end of the feeder's bars as a sample, once everything is queued and the last pattern is playing.
fn end_sample(seq: &Sequencer, feeder: &Feeder, fed_all: bool) -> Option<u64> {
    (fed_all && seq.wants_pattern()).then(|| seq.clock().sample_of(feeder.end_tick))
}

fn render_font(image: &[u8], feeder: &mut Feeder) -> Result<Vec<(f32, f32)>, String> {
    use synth_core::params::ids;
    let font = Font::parse(image).map_err(|e| format!("kit image doesn't parse: {e:?}"))?;
    let mut synth = Box::new(Sf2Synth::new(font));
    // The engines' effects and master, as `sf2_play::render_tail_fx`: the font on the last part's bus.
    let mut engines = Box::new(Synth::new());
    let part = NUM_PARTS - 1;
    for (id, value) in [
        (ids::PART_VOLUME, 1.0),
        (ids::PART_SEND_REVERB, 0.0),
        (ids::PART_SEND_CHORUS, 0.0),
        (ids::PART_SEND_DELAY, 0.0),
    ] {
        engines.multi_mut().parts[part].set(id, value);
    }
    let mut buses = Box::new(PartBuses::new());
    let mut seq = Box::new(Sequencer::new());
    let mut fed_all = false;
    if let Some(p) = feeder.next()? {
        seq.submit(p);
    }
    seq.handle(SeqEvent::Start);
    let (mut audio, mut stop_at, mut stopped, mut now) = (Vec::new(), None, false, 0u64);
    loop {
        if !fed_all && seq.wants_pattern() {
            match feeder.next()? {
                Some(p) => {
                    seq.submit(p);
                }
                None => fed_all = true,
            }
        }
        // Recomputed until it stops: the last pattern's tempo applies from its first step.
        if !stopped && now > 0 {
            stop_at = end_sample(&seq, feeder, fed_all);
        }
        if !stopped && stop_at.is_some_and(|e| now + BLOCK as u64 > e) {
            seq.handle(SeqEvent::Stop);
            stopped = true;
        }
        if stop_at.is_some_and(|e| now >= e + (TAIL_S * SAMPLE_RATE) as u64) {
            break;
        }
        seq.run_block();
        for &(_, kind) in seq.last_events() {
            match kind {
                EventKind::NoteOn { to, note, velocity } if is_drums(to) => synth.handle(0x99, note, velocity),
                EventKind::NoteOff { to, note, .. } if is_drums(to) => synth.handle(0x89, note, 0),
                _ => {}
            }
        }
        buses.clear();
        let mut sends = [[0.0; BLOCK]; 2];
        synth.render_fx(&mut buses.left[part], &mut buses.right[part], &mut sends);
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        engines.finish_block_sends(&buses, 1 << part, Some(&sends), &mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        now += BLOCK as u64;
    }
    Ok(audio)
}

/// The drum part (bank rows play on part 0, SPEC §16.6) or channel 10.
fn is_drums(to: Target) -> bool {
    matches!(to, Target::Part(bank::DRUM_PART) | Target::Channel(9))
}

fn render_patch(patch: &Patch, feeder: &mut Feeder) -> Result<Vec<(f32, f32)>, String> {
    let mut synth = Box::new(Synth::new());
    synth.load_patch(usize::from(bank::DRUM_PART), patch);
    let mut fed_all = false;
    if let Some(p) = feeder.next()? {
        synth.sequencer().submit(p);
    }
    synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Start)));
    let (mut audio, mut stop_at, mut stopped, mut now) = (Vec::new(), None, false, 0u64);
    loop {
        if !fed_all && synth.sequencer().wants_pattern() {
            match feeder.next()? {
                Some(p) => {
                    synth.sequencer().submit(p);
                }
                None => fed_all = true,
            }
        }
        if !stopped && now > 0 {
            stop_at = end_sample(synth.sequencer(), feeder, fed_all);
        }
        if !stopped && stop_at.is_some_and(|e| now + BLOCK as u64 > e) {
            synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Stop)));
            stopped = true;
        }
        if stop_at.is_some_and(|e| now >= e + (TAIL_S * SAMPLE_RATE) as u64) {
            break;
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.process_block(&mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        now += BLOCK as u64;
    }
    Ok(audio)
}

/// A factory patch by its file name (`034-drum-808-style`), its number's prefix (`034`) or its 1-based number.
pub fn factory_drum_patch(name: &str) -> Result<Patch, String> {
    let files = assets::factory_files()?;
    let index = files
        .iter()
        .position(|f| {
            f.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s == name || s.split('-').next() == Some(name))
        })
        .ok_or_else(|| format!("no factory patch {name}"))?;
    let image = assets::factory_image()?;
    factory_patch(&image, index).ok_or_else(|| format!("factory patch {name} doesn't load"))
}

/// A kit map, its SF2 image, and notes about roles left out.
pub type LoadedKit = (Box<KitMap>, Vec<u8>, Vec<String>);

/// Reads a kit map and builds its image: the WAVs come from `kits` (the folder holding the map's source zip or
/// its folder; by default the map file's folder's parent, as `/synth/kits/maps/` sits in `/synth/kits/`).
pub fn load_kit(map_path: &str, kits: Option<&str>) -> Result<LoadedKit, String> {
    let bytes = std::fs::read(map_path).map_err(|e| format!("cannot read {map_path}: {e}"))?;
    let mut map = Box::new(KitMap::new());
    map.parse_into(&bytes).map_err(|e| format!("{map_path}: {e}"))?;
    let root = match kits {
        Some(k) => Path::new(k).to_path_buf(),
        None => Path::new(map_path)
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| Path::new(".").to_path_buf(), Path::to_path_buf),
    };
    let folder = map.folder.as_str().to_string();
    let (image, notes) = if map.source.is_empty() {
        kit_image(&map, &mut |f| {
            let p = root.join(join(&folder, f));
            std::fs::read(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
        })?
    } else {
        let zip = root.join(map.source.as_str());
        let (mut store, _) = Store::open(&zip.to_string_lossy())?;
        kit_image(&map, &mut |f| store.read(&join(&folder, f)))?
    };
    Ok((map, image, notes))
}

/// `synth-host render --kit … | --patch …` (see `USAGE`).
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || USAGE.to_string();
    let (mut kit, mut kits, mut patch, mut bank_path, mut out) = (None, None, None, None, None);
    let (mut pattern, mut chain, mut bars, mut bpm, mut swing) = (None, None, 4u32, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(usage);
        match a.as_str() {
            "--kit" => kit = Some(val()?),
            "--kits" => kits = Some(val()?),
            "--patch" => patch = Some(val()?),
            "--bank" => bank_path = Some(val()?),
            "--pattern" => pattern = Some(number(&val()?)?),
            "--chain" => chain = Some(number(&val()?)?),
            "--bars" => bars = number(&val()?)? as u32,
            "--bpm" => bpm = Some(val()?.parse::<f32>().map_err(|_| "--bpm: a number".to_string())?),
            "--swing" => swing = Some(number(&val()?)? as u16),
            "-o" => out = Some(val()?),
            _ => return Err(usage()),
        }
    }
    let (Some(bank_path), Some(out)) = (bank_path, out) else {
        return Err(usage());
    };
    let src = std::fs::read_to_string(&bank_path).map_err(|e| format!("cannot read {bank_path}: {e}"))?;
    let count = bank::pattern_count(&src).map_err(|e| format!("{bank_path}: {:?} at line {}", e.kind, e.line))?;
    let order: Vec<usize> = match (pattern, chain) {
        (_, Some(c)) => {
            let mut ch = Chain::default();
            bank::read_chain(&src, c.saturating_sub(1), &mut ch)
                .map_err(|e| format!("chain {c}: {:?} at line {}", e.kind, e.line))?;
            println!("chain {c}: {}", ch.name.as_str());
            ch.seq.iter().map(|&i| usize::from(i)).collect()
        }
        (p, None) => {
            let p = p.unwrap_or(1);
            if !(1..=count).contains(&p) {
                return Err(format!("{bank_path} has patterns 1..={count}"));
            }
            vec![p - 1]
        }
    };
    let mut feeder = Feeder::new(&src, order, bars, bpm, swing);
    let audio = match (kit, patch) {
        (Some(k), None) => {
            let (map, image, notes) = load_kit(&k, kits.as_deref())?;
            for n in &notes {
                println!("  {n}");
            }
            let (filled, _, _) = crate::kits::counts(&map);
            println!(
                "kit {}: {filled} roles, image {} KB",
                map.name.as_str(),
                image.len() / 1024
            );
            if image.len() > KIT_ROOM {
                println!("  note: over the board's {} MB kit room (SPEC §16.5)", KIT_ROOM >> 20);
            }
            render(Sound::Font(&image), &mut feeder)?
        }
        (None, Some(p)) => render(Sound::Patch(&factory_drum_patch(&p)?), &mut feeder)?,
        _ => return Err(usage()),
    };
    if let Some(i) = audio.iter().position(|(l, r)| !l.is_finite() || !r.is_finite()) {
        return Err(format!("frame {i} is not finite; no WAV written"));
    }
    let file = File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?;
    wav::write_stereo_i16(&mut BufWriter::new(file), SAMPLE_RATE as u32, &audio)
        .map_err(|e| format!("cannot write {out}: {e}"))?;
    let samples: Vec<f32> = audio.iter().flat_map(|&(l, r)| [l, r]).collect();
    println!(
        "wrote {out}: {:.2} s, peak {} dBFS, RMS {} dBFS",
        audio.len() as f32 / SAMPLE_RATE,
        analysis::dbfs(analysis::peak(&samples)),
        analysis::dbfs(analysis::rms(&samples))
    );
    Ok(())
}

fn number(s: &str) -> Result<usize, String> {
    s.parse().map_err(|_| format!("not a number: {s}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A mono 16-bit WAV file.
    pub fn wav_bytes(rate: u32, samples: &[i16]) -> Vec<u8> {
        let data = samples.len() as u32 * 2;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2).to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        b.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        b
    }

    /// A decaying sine burst: `hz` at `rate`, `ms` long.
    fn burst(rate: u32, hz: f32, ms: f32) -> Vec<i16> {
        let n = (rate as f32 * ms / 1000.0) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                (20_000.0 * (core::f32::consts::TAU * hz * t).sin() * (-t * 30.0).exp()) as i16
            })
            .collect()
    }

    /// The RMS of the left channel from `from` for `len` samples.
    fn rms(a: &[(f32, f32)], from: usize, len: usize) -> f32 {
        let s = &a[from.min(a.len())..(from + len).min(a.len())];
        (s.iter().map(|x| x.0 * x.0).sum::<f32>() / s.len().max(1) as f32).sqrt()
    }

    fn sample_kit() -> (KitMap, std::collections::HashMap<String, Vec<u8>>) {
        let mut map = KitMap::new();
        let mut files = std::collections::HashMap::new();
        for (role, name, rate, hz) in [
            (Role::Kick, "k.wav", 44_100, 60.0),
            (Role::Snare, "s.wav", 22_050, 400.0),
            (Role::HatC, "h.wav", 48_000, 3000.0),
        ] {
            map.roles[role.index()].push_str(name).unwrap();
            files.insert(name.to_string(), wav_bytes(rate, &burst(rate, hz, 120.0)));
        }
        map.name.push_str("Test kit").unwrap();
        (map, files)
    }

    const BANK: &str = r#"{ "name": "T", "patterns": [
        { "name": "A", "bpm": 120, "steps": 16,
          "rows": { "kick": "x...x...x...x...", "snare": "....x.......x...", "hat_c": "..x...x...x...x." } },
        { "name": "Quiet", "bpm": 120, "steps": 16, "rows": { "kick": "x..............." } } ],
      "chains": [ { "name": "AB", "seq": "1 2" } ] }"#;

    // REQ: DRM-1, DRM-3
    #[test]
    fn a_wav_kit_plays_a_bank_pattern_through_its_font_in_time() {
        let (map, files) = sample_kit();
        let (image, notes) = kit_image(&map, &mut |f| files.get(f).cloned().ok_or_else(|| f.to_string())).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let mut feeder = Feeder::new(BANK, vec![0], 2, None, None);
        let a = render(Sound::Font(&image), &mut feeder).unwrap();
        assert!(a.iter().all(|(l, r)| l.is_finite() && r.is_finite()));
        // 2 bars at 120 BPM (4 s) and the tail.
        let step = (SAMPLE_RATE * 0.125) as usize;
        let want = 32 * step + (TAIL_S * SAMPLE_RATE) as usize;
        assert!(a.len().abs_diff(want) <= 2 * BLOCK, "{} frames, want {want}", a.len());
        // A hit (kick, then hat) in the first 30 ms of steps 0, 2, 4, 6 …; nothing just before them.
        for s in (0..32).step_by(2) {
            let on = rms(&a, s * step, step / 4);
            let before = rms(&a, (s * step).saturating_sub(BLOCK * 3), BLOCK * 2);
            assert!(on > 0.01, "step {s}: rms {on}");
            assert!(on > 4.0 * before, "step {s}: {on} after {before}");
        }
    }

    // REQ: DRM-3
    #[test]
    fn a_chain_plays_its_patterns_in_turn_and_bpm_overrides() {
        let (map, files) = sample_kit();
        let (image, _) = kit_image(&map, &mut |f| files.get(f).cloned().ok_or_else(|| f.to_string())).unwrap();
        // Chain "1 2" at 150 BPM for 2 bars: bar 1 has hits at every other step, bar 2 only on its step 0.
        let mut feeder = Feeder::new(BANK, vec![0, 1], 2, Some(150.0), None);
        let a = render(Sound::Font(&image), &mut feeder).unwrap();
        let step = (SAMPLE_RATE * 60.0 / 150.0 / 4.0) as usize;
        let want = 32 * step + (TAIL_S * SAMPLE_RATE) as usize;
        assert!(a.len().abs_diff(want) <= 2 * BLOCK, "{} frames, want {want}", a.len());
        assert!(rms(&a, 18 * step, step / 4) > 0.01, "bar 1, step 2 plays");
        assert!(rms(&a, 16 * step, step / 4) > 0.01, "bar 2, step 0 plays");
        // Bar 2's step 8 has only the effects' tail of what came before (the font's channel reverb send).
        let (hit, quiet) = (rms(&a, 8 * step, step / 4), rms(&a, 24 * step, step / 4));
        assert!(quiet < 0.1 * hit, "bar 2, step 8: {quiet} against bar 1's {hit}");
    }

    // REQ: DRM-1
    #[test]
    fn a_role_whose_wav_is_bad_is_left_out_with_a_note() {
        let (mut map, mut files) = sample_kit();
        files.insert("bad.wav".to_string(), b"RIFF....WAVEjunk".to_vec());
        map.roles[Role::Clap.index()].push_str("bad.wav").unwrap();
        map.roles[Role::Crash.index()].push_str("missing.wav").unwrap();
        let (image, notes) = kit_image(&map, &mut |f| files.get(f).cloned().ok_or_else(|| f.to_string())).unwrap();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(Font::parse(&image).is_ok());
        let mut empty = KitMap::new();
        empty.roles[0].push_str("missing.wav").unwrap();
        assert!(kit_image(&empty, &mut |f| Err(f.to_string())).is_err());
    }

    // REQ: DRM-1
    #[test]
    fn a_kit_map_reads_its_wavs_from_a_folder_beside_the_maps() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../out/test-kit-play");
        let kit = root.join("Kit A");
        std::fs::create_dir_all(kit.join("Bassdrums")).unwrap();
        std::fs::create_dir_all(root.join("maps")).unwrap();
        std::fs::write(
            kit.join("Bassdrums/BD 01.wav"),
            wav_bytes(44_100, &burst(44_100, 60.0, 100.0)),
        )
        .unwrap();
        std::fs::write(kit.join("Snare.wav"), wav_bytes(44_100, &burst(44_100, 300.0, 100.0))).unwrap();
        let (_, files) = Store::open(&kit.to_string_lossy()).unwrap();
        let found = crate::kits::find_kits(&files);
        assert_eq!(found.len(), 1);
        let map = crate::kits::map_kit(&found[0], "").unwrap();
        let mut buf = vec![0u8; 16 * 1024];
        let n = map.write_json(&mut buf).unwrap();
        let map_path = root.join("maps/Kit A.json");
        std::fs::write(&map_path, &buf[..n]).unwrap();
        let (back, image, notes) = load_kit(&map_path.to_string_lossy(), None).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(back.file(Role::Kick), "Bassdrums/BD 01.wav");
        assert_eq!(crate::kits::counts(&back).0, 2);
        assert!(Font::parse(&image).is_ok());
    }

    /// The factory bank files (`patterns/factory/*.json`), in name order.
    pub fn factory_banks() -> Vec<std::path::PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../patterns/factory");
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        v.sort();
        v
    }

    // REQ: DRM-3
    #[test]
    fn every_factory_pattern_loads_round_trips_and_renders_with_its_kick_first() {
        use synth_core::seq::pattern::MAX_STEPS;
        let patches: Vec<Patch> = ["034", "035", "036", "037"]
            .iter()
            .map(|n| factory_drum_patch(n).unwrap())
            .collect();
        let mut total = 0;
        for path in factory_banks() {
            let src = std::fs::read_to_string(&path).unwrap();
            let count = bank::pattern_count(&src).unwrap();
            assert!(count >= 1, "{}", path.display());
            for c in 0..bank::chain_count(&src).unwrap() {
                let mut ch = Chain::default();
                bank::read_chain(&src, c, &mut ch).unwrap();
                assert!(!ch.seq.is_empty());
            }
            for i in 0..count {
                let (mut p, mut info) = (Box::new(Pattern::new()), PatternInfo::new());
                bank::read_pattern(&src, i, &mut p, &mut info).unwrap_or_else(|e| panic!("pattern {}: {e:?}", i + 1));
                let name = info.name.as_str().to_string();
                assert!(!name.is_empty(), "pattern {} has a name", i + 1);
                // Round trip through the writer.
                let mut buf = vec![0u8; 8192];
                let n = bank::write_pattern(&p, &info, &mut buf).unwrap();
                let text = format!("{{\"patterns\": [{}]}}", std::str::from_utf8(&buf[..n]).unwrap());
                let (mut q, mut back) = (Box::new(Pattern::new()), PatternInfo::new());
                bank::read_pattern(&text, 0, &mut q, &mut back).unwrap();
                assert_eq!(back, info, "{name}");
                assert_eq!(
                    (q.bars, q.steps_per_bar, q.bpm_centi, q.swing_permille),
                    (p.bars, p.steps_per_bar, p.bpm_centi, p.swing_permille),
                    "{name}"
                );
                assert_eq!(q.n_tracks, p.n_tracks, "{name}");
                for (a, b) in p.tracks.iter().zip(q.tracks.iter()).take(usize::from(p.n_tracks)) {
                    assert_eq!((a.len, a.div), (b.len, b.div), "{name}");
                    assert_eq!(a.steps[..MAX_STEPS], b.steps[..MAX_STEPS], "{name}");
                }
                // The first step with a hit has a kick.
                let kick = info
                    .roles
                    .iter()
                    .position(|&r| r == Role::Kick)
                    .unwrap_or_else(|| panic!("{name}: no kick row"));
                let first = |t: usize| {
                    p.tracks[t].steps[..usize::from(info.steps)]
                        .iter()
                        .position(|s| !s.is_rest())
                };
                let first_hit = (0..usize::from(p.n_tracks)).filter_map(first).min().unwrap();
                assert_eq!(first(kick), Some(first_hit), "{name}: the first hit has a kick");
                // One bar through a modelled kit: finite, and the kick's first hit is heard at its step.
                let patch = &patches[total % patches.len()];
                let mut feeder = Feeder::new(&src, vec![i], 1, None, None);
                let a = render(Sound::Patch(patch), &mut feeder).unwrap();
                assert!(a.iter().all(|(l, r)| l.is_finite() && r.is_finite()), "{name}: NaN");
                let bpm = if p.bpm_centi == 0 {
                    120.0
                } else {
                    p.bpm_centi as f32 / 100.0
                };
                let step = SAMPLE_RATE * 60.0 / bpm / 4.0 * info.div.ticks() as f32 / STEP_TICKS as f32;
                let at = (first_hit as f32 * step) as usize;
                let on = rms(&a, at, 1200);
                let before = if at >= 600 { rms(&a, at - 600, 480) } else { 0.0 };
                assert!(
                    on > 0.02 && on > 4.0 * before,
                    "{name}: kick at {at}: {on} after {before}"
                );
                total += 1;
            }
        }
        assert!((30..=40).contains(&total), "{total} factory patterns");
    }
}

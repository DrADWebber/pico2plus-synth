// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host sf2`: a Standard MIDI File through a SoundFont to WAV (PLAN M8.9, REQ ENG-13), with the font reader
//! and synth the board uses (`synth_core::sf2`). Events land on the 32-sample block they fall in. SF3 fonts (Ogg
//! Vorbis samples, PLAN M8.10) go through a subset with their needed samples decoded, as on the board.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};

use synth_core::midi::smf::{Smf, SmfPlayer};
use synth_core::sf2::Font;
use synth_core::sf2::subset::{Decoder, Needs, Source, Subset, decode_into, halve_into};
use synth_core::sf2::synth::Sf2Synth;
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::wav;

pub const USAGE: &str = "synth-host sf2 <font.sf2|font.sf3> <file.mid> [-o out.wav] [--subset MB]";

/// Seconds rendered after the last event (release tails).
const TAIL_S: f32 = 2.0;

/// What a render gives: the audio and the most voices that sounded at once.
pub struct Render {
    pub audio: Vec<(f32, f32)>,
    pub peak_voices: usize,
}

/// Renders a MIDI file (its bytes) through a font (its bytes) to stereo audio.
pub fn render(font: &[u8], midi: &[u8]) -> Result<Render, String> {
    render_tail(font, midi, TAIL_S)
}

/// [`render`] with `tail_s` seconds after the last event (0: stop there, for files played back to back). An SF3
/// font is first cut down to what the file needs, its samples decoded (none halved).
pub fn render_tail(font: &[u8], midi: &[u8], tail_s: f32) -> Result<Render, String> {
    let parsed = Font::parse(font).map_err(|e| format!("not a SoundFont: {e:?}"))?;
    if parsed.compressed() {
        let img = decoded(font, midi)?;
        return render_tail(&img, midi, tail_s);
    }
    let font = parsed;
    let smf = Smf::parse(midi).map_err(|e| format!("not a playable MIDI file: {e:?}"))?;
    let mut player = SmfPlayer::new(smf);
    let mut synth = Box::new(Sf2Synth::new(font));
    let mut audio = Vec::new();
    let mut peak_voices = 0;
    let mut tail_blocks = 0u32;
    let mut block: u64 = 0;
    while tail_blocks <= (tail_s * SAMPLE_RATE) as u32 / BLOCK as u32 {
        let now = block * BLOCK as u64;
        player.take_until(now + BLOCK as u64, |_, status, d1, d2| synth.handle(status, d1, d2));
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.render(&mut l, &mut r);
        peak_voices = peak_voices.max(synth.active());
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if player.finished() {
            tail_blocks += 1;
        }
        block += 1;
    }
    Ok(Render { audio, peak_voices })
}

/// [`render_tail`] through the engines' effects, as the board plays a font: the font's audio into the last part's
/// bus (volume 1, no part sends) and its per-channel reverb and chorus sends (CC 91/93, `Sf2Synth::render_fx`,
/// SPEC §13.15.1) into the reverb and chorus, then the master (EQ, limiter) with the effects' default settings.
pub fn render_tail_fx(font: &[u8], midi: &[u8], tail_s: f32) -> Result<Render, String> {
    use synth_core::params::ids;
    use synth_core::synth::{PartBuses, Synth};
    let parsed = Font::parse(font).map_err(|e| format!("not a SoundFont: {e:?}"))?;
    if parsed.compressed() {
        let img = decoded(font, midi)?;
        return render_tail_fx(&img, midi, tail_s);
    }
    let smf = Smf::parse(midi).map_err(|e| format!("not a playable MIDI file: {e:?}"))?;
    let mut player = SmfPlayer::new(smf);
    let mut synth = Box::new(Sf2Synth::new(parsed));
    let mut engines = Box::new(Synth::new());
    let part = synth_core::NUM_PARTS - 1;
    for (id, value) in [
        (ids::PART_VOLUME, 1.0),
        (ids::PART_SEND_REVERB, 0.0),
        (ids::PART_SEND_CHORUS, 0.0),
        (ids::PART_SEND_DELAY, 0.0),
    ] {
        engines.multi_mut().parts[part].set(id, value);
    }
    let mut buses = Box::new(PartBuses::new());
    let (mut audio, mut peak_voices, mut tail_blocks, mut block) = (Vec::new(), 0, 0u32, 0u64);
    while tail_blocks <= (tail_s * SAMPLE_RATE) as u32 / BLOCK as u32 {
        let now = block * BLOCK as u64;
        player.take_until(now + BLOCK as u64, |_, status, d1, d2| synth.handle(status, d1, d2));
        buses.clear();
        let mut sends = [[0.0; BLOCK]; 2];
        synth.render_fx(&mut buses.left[part], &mut buses.right[part], &mut sends);
        peak_voices = peak_voices.max(synth.active());
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        engines.finish_block_sends(&buses, 1 << part, Some(&sends), &mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if player.finished() {
            tail_blocks += 1;
        }
        block += 1;
    }
    Ok(Render { audio, peak_voices })
}

/// An SF3 font (its bytes) as an SF2 image of what `midi` needs, at full rate: built in more room until nothing
/// needs halving.
fn decoded(font: &[u8], midi: &[u8]) -> Result<Vec<u8>, String> {
    let mut room = (font.len() * 8).max(16 << 20);
    loop {
        let (img, s) = subset_from(&mut Bytes(font), "the SF3 font", midi, room)?;
        if s.halved == 0 {
            return Ok(img);
        }
        room *= 2;
    }
}

/// A font in memory, read as a [`Source`].
struct Bytes<'a>(&'a [u8]);

impl Source for Bytes<'_> {
    fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool {
        self.0
            .get(at as usize..at as usize + buf.len())
            .map(|d| buf.copy_from_slice(d))
            .is_some()
    }
}

/// SF3 samples decoded by `rustb-vorbis` (stb_vorbis in Rust; the board uses the same crate without `std`).
pub struct VorbisDecoder;

impl Decoder for VorbisDecoder {
    fn decode(&mut self, ogg: &[u8], out: &mut dyn FnMut(&[i16])) -> bool {
        let Ok(mut v) = rustb_vorbis::Vorbis::open(ogg) else {
            return false;
        };
        let mut buf = [0i16; 1024];
        loop {
            let n = v.get_samples_short(&mut [&mut buf[..]]);
            if n == 0 {
                break;
            }
            out(&buf[..n]);
        }
        true
    }
}

/// A font file read in place (seek and read), as the board reads the card.
struct FileSource(File);

impl Source for FileSource {
    fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool {
        self.0.seek(SeekFrom::Start(u64::from(at))).is_ok() && self.0.read_exact(buf).is_ok()
    }
}

/// A font cut down to what `midi` needs (PLAN M8.10), built as the board builds it, in at most `room` bytes.
pub fn subset(font_path: &str, midi: &[u8], room: usize) -> Result<(Vec<u8>, Subset), String> {
    let file = File::open(font_path).map_err(|e| format!("cannot read {font_path}: {e}"))?;
    subset_from(&mut FileSource(file), font_path, midi, room)
}

/// [`subset`] from any [`Source`] (`name` for messages).
fn subset_from<S: Source>(src: &mut S, font_path: &str, midi: &[u8], room: usize) -> Result<(Vec<u8>, Subset), String> {
    let mut needs = Box::new(Needs::NONE);
    needs.from_smf(Smf::parse(midi).map_err(|e| format!("not a playable MIDI file: {e:?}"))?);
    subset_for(src, font_path, &needs, room)
}

/// A font file cut down to `needs` in at most `room` bytes (a generated track's, PLAN M8.11, as the board builds it).
pub fn subset_of_file(font_path: &str, needs: &Needs, room: usize) -> Result<(Vec<u8>, Subset), String> {
    let file = File::open(font_path).map_err(|e| format!("cannot read {font_path}: {e}"))?;
    subset_for(&mut FileSource(file), font_path, needs, room)
}

/// [`subset_from`] for given needs.
fn subset_for<S: Source>(
    src: &mut S,
    font_path: &str,
    needs: &Needs,
    room: usize,
) -> Result<(Vec<u8>, Subset), String> {
    let mut out = vec![0u8; room];
    let mut s = Subset::begin(src, &mut out).map_err(|e| format!("{font_path}: {e:?}"))?;
    let mut mark = vec![0u32; s.samples()];
    s.plan(src, &mut [0; 4096], &mut out, needs, &mut mark)
        .map_err(|e| format!("{font_path}: the samples needed don't fit ({e:?})"))?;
    out[s.sample_range()].fill(0);
    for i in 0..s.samples() {
        if let Some(c) = s.copy(&out, &mark, i) {
            let mut buf = vec![0u8; c.len];
            if !src.read_at(c.from, &mut buf) {
                return Err(format!("{font_path}: cannot read sample {i}"));
            }
            if c.vorbis {
                decode_into(&mut VorbisDecoder, &buf, &c, &mut out)
                    .map_err(|e| format!("{font_path}: sample {i} ({} bytes of Ogg Vorbis): {e:?}", c.len))?;
            } else if c.halve {
                halve_into(&buf, &mut out[c.to..c.to + c.len.div_ceil(4) * 2]);
            } else {
                out[c.to..c.to + c.len].copy_from_slice(&buf);
            }
        }
    }
    out.truncate(s.len());
    Ok((out, s))
}

/// `synth-host sf2 …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let (font_path, midi_path) = match args {
        [f, m, ..] => (f, m),
        _ => return Err(usage()),
    };
    let (mut out, mut room) = (None, None);
    let mut it = args[2..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out = Some(it.next().ok_or_else(usage)?.clone()),
            "--subset" => {
                let mb: f32 = it.next().and_then(|v| v.parse().ok()).ok_or_else(usage)?;
                room = Some((mb * 1_048_576.0) as usize);
            }
            _ => return Err(usage()),
        }
    }
    let midi = std::fs::read(midi_path).map_err(|e| format!("cannot read {midi_path}: {e}"))?;
    let font = match room {
        Some(room) => {
            let t0 = std::time::Instant::now();
            let (img, s) = subset(font_path, &midi, room)?;
            println!(
                "subset: {} of {} samples ({} at half rate), {:.2} MB of samples, image {:.2} MB, {} ms",
                s.kept,
                s.samples().saturating_sub(1),
                s.halved,
                s.sample_bytes as f32 / 1_048_576.0,
                img.len() as f32 / 1_048_576.0,
                t0.elapsed().as_millis()
            );
            img
        }
        None => std::fs::read(font_path).map_err(|e| format!("cannot read {font_path}: {e}"))?,
    };
    let r = render(&font, &midi)?;
    println!(
        "{midi_path} through {font_path}: {:.1} s, up to {} voices",
        r.audio.len() as f32 / SAMPLE_RATE,
        r.peak_voices
    );
    if let Some(out) = out {
        let file = File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?;
        let mut w = BufWriter::new(file);
        wav::write_stereo_i16(&mut w, SAMPLE_RATE as u32, &r.audio).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        println!("wrote {out}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis;
    use crate::midi_play::tests::file;

    /// The smallest font: preset 0 (bank 0) → one instrument → one zone looping a 100-frame square wave at 32 kHz,
    /// root key 60 (320 Hz there).
    fn font() -> Vec<u8> {
        let mut smpl: Vec<u8> = (0..100)
            .flat_map(|i: i16| (if i < 50 { 16_000_i16 } else { -16_000 }).to_le_bytes())
            .collect();
        smpl.extend([0; 92]);
        font_of(smpl, (0, 100, 0, 100, 32_000, 60, 1), [2, 0, 1, 0])
    }

    /// An SF3 font as MuseScore's: the same layout, its one sample a real Ogg Vorbis stream (11 000 frames of a 441 Hz sine
    /// at 22 050 Hz, made with GStreamer's `vorbisenc`), start and end in bytes, the loop (frames 1 000–10 000, 180
    /// whole cycles) counted from the sample's start; root key 69.
    fn sf3_font() -> Vec<u8> {
        let mut ogg = include_bytes!("../testdata/sine441.ogg").to_vec();
        let len = ogg.len() as u32;
        ogg.resize(ogg.len().next_multiple_of(2), 0);
        font_of(ogg, (0, len, 1_000, 10_000, 22_050, 69, 1 | 0x10), [3, 0, 1, 0])
    }

    /// A one-sample font: its `smpl` bytes, the sample header (start, end, loop start, loop end, rate, root key,
    /// type) and the `ifil` version.
    fn font_of(smpl: Vec<u8>, sample: (u32, u32, u32, u32, u32, u8, u16), ifil: [u8; 4]) -> Vec<u8> {
        fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut c = id.to_vec();
            c.extend((body.len() as u32).to_le_bytes());
            c.extend(body);
            c
        }
        fn named(name: &[u8], len: usize, tail: &[u8]) -> Vec<u8> {
            let mut v = name.to_vec();
            v.resize(len, 0);
            v.extend(tail);
            v
        }
        fn gens(list: &[(u16, i16)]) -> Vec<u8> {
            list.iter()
                .flat_map(|(op, a)| [op.to_le_bytes(), a.to_le_bytes()].concat())
                .collect()
        }
        let header = |start: u32, end: u32, ls: u32, le: u32, rate: u32, root: u8, kind: u16| {
            let mut t: Vec<u8> = [start, end, ls, le, rate]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            t.extend([root, 0, 0, 0]);
            t.extend(kind.to_le_bytes());
            t
        };
        let shdr = [
            named(b"sq", 20, &{
                let (start, end, ls, le, rate, root, kind) = sample;
                header(start, end, ls, le, rate, root, kind)
            }),
            named(b"EOS", 20, &header(0, 0, 0, 0, 0, 0, 0)),
        ]
        .concat();
        let inst = [
            named(b"i0", 20, &0u16.to_le_bytes()),
            named(b"EOI", 20, &1u16.to_le_bytes()),
        ]
        .concat();
        let bags = [0u16, 0, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>();
        let ibag = [&bags[..4], &[2, 0, 0, 0]].concat();
        let pbag = [&bags[..4], &[1, 0, 0, 0]].concat();
        let igen = gens(&[(54, 1), (53, 0), (0, 0)]);
        let pgen = gens(&[(41, 0), (0, 0)]);
        let phdr = [
            named(b"sq", 20, &[0; 6]),
            vec![0; 12],
            named(b"EOP", 24, &1u16.to_le_bytes()),
            vec![0; 12],
        ]
        .concat();
        let mods = [0u8; 10];
        let list = |kind: &[u8], parts: &[Vec<u8>]| chunk(b"LIST", &[kind.to_vec(), parts.concat()].concat());
        let body = [
            b"sfbk".to_vec(),
            list(b"INFO", &[chunk(b"ifil", &ifil)]),
            list(b"sdta", &[chunk(b"smpl", &smpl)]),
            list(
                b"pdta",
                &[
                    chunk(b"phdr", &phdr),
                    chunk(b"pbag", &pbag),
                    chunk(b"pmod", &mods),
                    chunk(b"pgen", &pgen),
                    chunk(b"inst", &inst),
                    chunk(b"ibag", &ibag),
                    chunk(b"imod", &mods),
                    chunk(b"igen", &igen),
                    chunk(b"shdr", &shdr),
                ],
            ),
        ]
        .concat();
        chunk(b"RIFF", &body)
    }

    // REQ: ENG-13
    #[test]
    fn a_midi_file_plays_through_the_font_at_pitch_and_time() {
        // 60 BPM, 480 PPQN (a tick is 100 samples): A4 from 1 s to 2 s.
        let midi = file(480, 1_000_000, &[(480, vec![0x90, 69, 100]), (480, vec![0x80, 69, 0])]);
        let r = render(&font(), &midi).unwrap();
        assert_eq!(r.peak_voices, 1);
        let x: Vec<f32> = r.audio.iter().map(|f| f.0).collect();
        assert!(x.iter().all(|v| v.is_finite()));
        // Silent before the note; it starts within two blocks after 1 s (the block it falls in, then the attack,
        // whose level is worked out once a block, rises from zero).
        let onset = x.iter().position(|v| v.abs() > 0.001).unwrap();
        let at = SAMPLE_RATE as usize;
        assert!((at..=at + 2 * BLOCK).contains(&onset), "onset at {onset}");
        // Its pitch: 320 Hz at the root key 60, so 9 semitones up.
        let held = &x[60_000..90_000];
        assert!(analysis::rms(held) > 0.01, "audible");
        let want = 320.0 * 2f32.powf(9.0 / 12.0);
        let (hz, _) = analysis::top_peaks(held, SAMPLE_RATE, 1)[0];
        assert!((hz / want - 1.0).abs() < 0.01, "{hz} Hz, want {want}");
        // Released after 2 s: quiet by the end of the tail.
        let end = &x[x.len() - 4_800..];
        assert!(analysis::peak(end) < 0.001, "tail {}", analysis::peak(end));
    }

    // REQ: GEN-14, ENG-13
    #[test]
    fn through_the_effects_a_channels_reverb_send_leaves_a_tail() {
        // As on the board (SPEC §13.15.1): CC 91 per channel feeds the reverb. A4 from 1 s to 2 s, then the tail.
        let midi = |reverb: u8| {
            file(
                480,
                1_000_000,
                &[
                    (0, vec![0xB0, 91, reverb]),
                    (0, vec![0xB0, 93, 0]),
                    (480, vec![0x90, 69, 100]),
                    (480, vec![0x80, 69, 0]),
                ],
            )
        };
        let after = |reverb: u8| {
            let r = render_tail_fx(&font(), &midi(reverb), 2.0).unwrap();
            assert!(r.audio.iter().all(|f| f.0.is_finite() && f.1.is_finite()));
            let x: Vec<f32> = r.audio.iter().map(|f| f.0).collect();
            let s = SAMPLE_RATE as usize;
            (
                analysis::rms(&x[s + s / 2..2 * s]),
                analysis::rms(&x[2 * s + s / 4..2 * s + s]),
            )
        };
        let (dry_note, dry_tail) = after(0);
        let (wet_note, wet_tail) = after(127);
        assert!(dry_note > 0.01 && wet_note > 0.01, "{dry_note} {wet_note}");
        assert!(dry_tail < 1e-3, "no send, no tail: {dry_tail}");
        assert!(
            wet_tail > 5.0 * dry_tail.max(1e-4),
            "reverb tail {wet_tail} (dry {dry_tail})"
        );
    }

    // REQ: ENG-13
    #[test]
    fn a_font_cut_down_to_a_files_needs_renders_the_same() {
        let midi = file(480, 1_000_000, &[(480, vec![0x90, 69, 100]), (480, vec![0x80, 69, 0])]);
        let (img, s) = subset_from(&mut Bytes(&font()), "test", &midi, 64 * 1024).unwrap();
        assert_eq!(s.kept, 1);
        assert_eq!(
            render(&img, &midi).unwrap().audio,
            render(&font(), &midi).unwrap().audio
        );
        // A byte too little room: the (32 kHz) sample at half rate, the note at the same pitch; far too little: an
        // error, not a broken font.
        let (half, s) = subset_from(&mut Bytes(&font()), "test", &midi, img.len() - 1).unwrap();
        assert_eq!(s.halved, 1);
        let x: Vec<f32> = render(&half, &midi).unwrap().audio[60_000..90_000]
            .iter()
            .map(|f| f.0)
            .collect();
        let (hz, _) = analysis::top_peaks(&x, SAMPLE_RATE, 1)[0];
        let want = 320.0 * 2f32.powf(9.0 / 12.0);
        assert!((hz / want - 1.0).abs() < 0.01, "{hz} Hz, want {want}");
        assert!(subset_from(&mut Bytes(&font()), "test", &midi, img.len() / 2).is_err());
    }

    // REQ: ENG-13
    #[test]
    fn not_a_font_or_not_a_midi_file_is_an_error() {
        let midi = file(480, 500_000, &[(0, vec![0x90, 60, 100])]);
        assert!(render(b"RIFF0000WAVE", &midi).is_err());
        assert!(render(&font(), b"RIFF0000WAVE").is_err());
    }

    // REQ: ENG-13
    #[test]
    fn an_sf3_font_plays_its_decoded_samples_at_pitch() {
        // 60 BPM, 480 PPQN: A4 (the root key) from 1 s to 2 s, then A5 from 2 s to 3 s.
        let midi = file(
            480,
            1_000_000,
            &[
                (480, vec![0x90, 69, 100]),
                (480, vec![0x80, 69, 0]),
                (0, vec![0x90, 81, 100]),
                (480, vec![0x80, 81, 0]),
            ],
        );
        let r = render(&sf3_font(), &midi).unwrap();
        let x: Vec<f32> = r.audio.iter().map(|f| f.0).collect();
        assert!(x.iter().all(|v| v.is_finite()));
        // Each note held past the sample's 0.5 s: its loop keeps it going.
        for (from, want) in [(60_000, 441.0), (108_000, 882.0)] {
            let held = &x[from..from + 30_000];
            assert!(analysis::rms(held) > 0.01, "audible at {from}: {}", analysis::rms(held));
            let (hz, _) = analysis::top_peaks(held, SAMPLE_RATE, 1)[0];
            assert!((hz / want - 1.0).abs() < 0.01, "{hz} Hz, want {want}");
        }
        // Through a subset of the right size the same (the board's way).
        let (img, s) = subset_from(&mut Bytes(&sf3_font()), "test", &midi, 64 * 1024).unwrap();
        assert_eq!((s.kept, s.halved, s.sample_bytes), (1, 0, 2 * (11_000 + 46)));
        assert_eq!(render(&img, &midi).unwrap().audio, r.audio);
    }

    // REQ: ENG-13
    #[test]
    fn the_vorbis_decoder_gives_the_streams_frames() {
        let ogg = include_bytes!("../testdata/sine441.ogg");
        let mut x = Vec::new();
        assert!(VorbisDecoder.decode(ogg, &mut |f| x.extend_from_slice(f)));
        assert_eq!(x.len(), 11_000);
        // A 441 Hz sine at half scale: 50 frames a cycle.
        let peak = x[1_000..2_000].iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((15_000..17_500).contains(&peak), "peak {peak}");
        let crossings = x[1_000..6_000].windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert_eq!(crossings, 100);
        assert!(
            !VorbisDecoder.decode(&ogg[..20], &mut |_| {}),
            "not a whole Ogg Vorbis header"
        );
    }
}

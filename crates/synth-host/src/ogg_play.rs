// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host ogg` (or `audio`): an Ogg Vorbis, AAC, FLAC, WAV or AIFF file to WAV at the synth's rate (PLAN M8.27), with the player and resampler the
//! board uses (`synth_core::ogg`) over the decoder the board uses (`rustb-vorbis`'s push API).

use std::fs::File;
use std::io::{BufWriter, Write};

use rustb_vorbis::{VorbisError, VorbisPush};
use synth_core::ogg::{OggPlayer, PushDecoder, comment};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::wav;

pub const USAGE: &str = "synth-host ogg <file.ogg|.m4a|.flac|.wav|.aif> [-o out.wav]";

/// `rustb-vorbis`'s push decoder as the player's [`PushDecoder`] (as the firmware's).
pub struct Push(pub VorbisPush);

impl PushDecoder for Push {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        let f = self.0.decode_frame(data);
        (f.bytes_used, f.samples)
    }
    fn frame(&self, channel: usize) -> &[f32] {
        self.0.frame(channel)
    }
    fn channels(&self) -> usize {
        self.0.info().channels
    }
    fn rate(&self) -> u32 {
        self.0.info().sample_rate
    }
}

/// The decoder for the stream at the start of `data` (its three headers all there), and the bytes they took.
pub fn open(data: &[u8]) -> Result<(Push, usize), String> {
    match VorbisPush::open(data) {
        Ok((v, used)) => Ok((Push(v), used)),
        Err(VorbisError::NeedMoreData) => Err("the Ogg Vorbis headers are cut off".into()),
        Err(e) => Err(format!("not an Ogg Vorbis stream ({e:?})")),
    }
}

/// The comment `key` (`TITLE`, `ARTIST`) as text.
pub fn tag(dec: &Push, key: &str) -> Option<String> {
    comment(dec.0.comments().iter().map(Vec::as_slice), key).map(|v| String::from_utf8_lossy(v).into_owned())
}

/// A file `synth_core::audio` decodes (REQ ENG-12), as [`render`].
fn render_audio(data: &[u8]) -> Result<(Vec<(f32, f32)>, String), String> {
    use synth_core::audio::{AudioDecoder, Space, comment};
    let mut space = Box::new(Space::new());
    let (dec, start) = AudioDecoder::open(data, &mut space)?;
    let text = |key| comment(data, key).map(|v| String::from_utf8_lossy(v).into_owned());
    let about = format!(
        "{}, \"{}\" by {}, {} Hz, {} channel(s), {} bits",
        dec.format(),
        text("TITLE").unwrap_or_default(),
        text("ARTIST").unwrap_or_else(|| "?".into()),
        dec.rate(),
        dec.channels(),
        dec.bits()
    );
    let mut buf = data.to_vec();
    let len = buf.len();
    let mut p = OggPlayer::new(&mut buf, start, len, true, dec);
    let audio = play(&mut p);
    Ok((
        audio,
        format!("{about}; {} blocks, {} damaged", p.frames, p.decoder().damaged()),
    ))
}

/// Everything `p` plays (at most an hour).
fn play<D: PushDecoder>(p: &mut OggPlayer<'_, D>) -> Vec<(f32, f32)> {
    let mut audio = Vec::new();
    for _ in 0..(3_600.0 * SAMPLE_RATE) as usize / BLOCK {
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        p.render(&mut l, &mut r, 1.0);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if p.ended() {
            break;
        }
    }
    audio
}

/// The whole file (its bytes) as stereo audio at `SAMPLE_RATE`, and a description.
pub fn render(data: &[u8]) -> Result<(Vec<(f32, f32)>, String), String> {
    if synth_core::audio::AudioDecoder::knows(data) {
        return render_audio(data);
    }
    let (dec, start) = open(data)?;
    let about = format!(
        "\"{}\" by {}, {} Hz, {} channel(s)",
        tag(&dec, "TITLE").unwrap_or_default(),
        tag(&dec, "ARTIST").unwrap_or_else(|| "?".into()),
        dec.rate(),
        dec.channels()
    );
    let mut buf = data.to_vec();
    let len = buf.len();
    let mut p = OggPlayer::new(&mut buf, start, len, true, dec);
    let audio = play(&mut p);
    Ok((audio, format!("{about}; {} frames", p.frames)))
}

/// `synth-host ogg …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let path = args.first().ok_or_else(usage)?;
    let out = match &args[1..] {
        [] => None,
        [flag, out] if flag == "-o" => Some(out.clone()),
        _ => return Err(usage()),
    };
    let data = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let (audio, about) = render(&data)?;
    println!("{path}: {about}; {:.1} s", audio.len() as f32 / SAMPLE_RATE);
    if let Some(out) = out {
        let file = File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?;
        let mut w = BufWriter::new(file);
        wav::write_stereo_i16(&mut w, SAMPLE_RATE as u32, &audio).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        println!("wrote {out}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use synth_core::mp3::Resampler;

    /// 1.5 s at 44.1 kHz, stereo: a 440 Hz sine at −6 dB left, 660 Hz at −12 dB right; TITLE "Two Tones", ARTIST
    /// "fruitjam-synth" (the project's old name, in the test file's tags; GStreamer's `vorbisenc` quality 0.2, from a WAV with those INFO tags).
    const TONES: &[u8] = include_bytes!("../testdata/tones441.ogg");
    /// 11 000 frames of a 441 Hz sine at 22.05 kHz, mono (sf2_play's SF3 test).
    const SINE: &[u8] = include_bytes!("../testdata/sine441.ogg");

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        (ups.len() - 1) as f32 * SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    /// The PC decoder's way: the whole file through `Vorbis` (pull API), resampled by the same resampler.
    fn reference(data: &[u8], n: usize) -> Vec<(f32, f32)> {
        let mut v = rustb_vorbis::Vorbis::open(data).unwrap();
        let ch = v.info().channels;
        let mut src = Vec::new();
        let mut buf = vec![0.0f32; 4_096 * ch];
        loop {
            let got = v.get_samples_float_interleaved(ch, &mut buf);
            if got == 0 {
                break;
            }
            src.extend((0..got).map(|i| (buf[i * ch], buf[i * ch + (ch - 1).min(1)])));
        }
        let mut it = src.into_iter();
        let mut r = Resampler::new(v.info().sample_rate);
        (0..n).map(|_| r.tick(|| it.next())).collect()
    }

    // REQ: ENG-12
    #[test]
    fn a_stereo_file_plays_as_the_pc_decoder_decodes_it() {
        let (dec, start) = open(TONES).unwrap();
        assert_eq!((dec.rate(), dec.channels()), (44_100, 2));
        assert_eq!(tag(&dec, "title").as_deref(), Some("Two Tones"));
        assert_eq!(tag(&dec, "ARTIST").as_deref(), Some("fruitjam-synth"));
        assert!(start > 0 && start < TONES.len());
        let (audio, _) = render(TONES).unwrap();
        assert!(audio.iter().all(|s| s.0.is_finite() && s.1.is_finite()));
        // 1.5 s (to within the last block), left 440 Hz at −6 dB, right 660 Hz at −12 dB.
        let secs = audio.len() as f32 / SAMPLE_RATE;
        assert!((secs - 1.5).abs() < 0.01, "{secs} s");
        let l: Vec<f32> = audio.iter().map(|s| s.0).collect();
        let r: Vec<f32> = audio.iter().map(|s| s.1).collect();
        let mid = 4_800..67_200;
        assert!(
            (freq(&l[mid.clone()]) / 440.0 - 1.0).abs() < 0.002,
            "{}",
            freq(&l[mid.clone()])
        );
        assert!(
            (freq(&r[mid.clone()]) / 660.0 - 1.0).abs() < 0.002,
            "{}",
            freq(&r[mid.clone()])
        );
        let peak = |x: &[f32]| x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak(&l[mid.clone()]) - 0.5).abs() < 0.03, "{}", peak(&l[mid.clone()]));
        assert!((peak(&r[mid.clone()]) - 0.25).abs() < 0.03, "{}", peak(&r[mid.clone()]));
        // Sample for sample what the whole-file (pull) decoder gives.
        let want = reference(TONES, audio.len());
        let err = audio
            .iter()
            .zip(&want)
            .map(|(a, b)| (a.0 - b.0).abs().max((a.1 - b.1).abs()))
            .fold(0f32, f32::max);
        assert!(err < 1e-6, "{err}");
    }

    // REQ: ENG-12
    #[test]
    fn a_mono_file_plays_on_both_sides() {
        let (audio, _) = render(SINE).unwrap();
        let secs = audio.len() as f32 / SAMPLE_RATE;
        assert!((secs - 11_000.0 / 22_050.0).abs() < 0.01, "{secs} s");
        assert!(audio.iter().all(|s| s.0 == s.1));
        let l: Vec<f32> = audio.iter().map(|s| s.0).collect();
        assert!((freq(&l[2_400..21_600]) / 441.0 - 1.0).abs() < 0.002);
        let want = reference(SINE, audio.len());
        assert!(audio.iter().zip(&want).all(|(a, b)| (a.0 - b.0).abs() < 1e-6));
    }

    /// The board's way: a window of `window` bytes, first filled as far as it goes, then refilled in `chunk`-byte
    /// reads whenever 4 KB is free.
    fn stream(data: &[u8], window: usize, chunk: usize) -> (Vec<(f32, f32)>, u32, u32) {
        let mut buf = vec![0u8; window];
        let first = window.min(data.len());
        buf[..first].copy_from_slice(&data[..first]);
        let (dec, start) = open(&buf[..first]).unwrap();
        let mut at = first;
        let mut p = OggPlayer::new(&mut buf, start, first, first == data.len(), dec);
        let mut out = Vec::new();
        while !p.ended() && out.len() < 10 * 48_000 {
            while p.space() >= 4_096 {
                p.fill(|dst| {
                    let n = dst.len().min(chunk).min(data.len() - at);
                    dst[..n].copy_from_slice(&data[at..at + n]);
                    at += n;
                    n
                });
            }
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut l, &mut r, 1.0);
            out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        }
        (out, p.frames, p.starved)
    }

    // REQ: ENG-12
    #[test]
    fn streamed_through_a_window_it_gives_the_same_samples() {
        let (whole, _) = render(TONES).unwrap();
        let frames = {
            let (dec, start) = open(TONES).unwrap();
            let mut buf = TONES.to_vec();
            let len = buf.len();
            let mut p = OggPlayer::new(&mut buf, start, len, true, dec);
            while !p.ended() {
                let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
                p.render(&mut l, &mut r, 1.0);
            }
            p.frames
        };
        // The file is 9 KB: a 6 KB window holds the headers and a few packets.
        for chunk in [97usize, 1_000, 4_096] {
            let (streamed, f, starved) = stream(TONES, 6 * 1_024, chunk);
            assert_eq!((f, starved), (frames, 0), "chunk {chunk}");
            assert!(streamed == whole, "chunk {chunk}: the stream differs");
        }
    }

    // REQ: ENG-12
    #[test]
    fn a_stream_left_unfilled_starves_and_carries_on_losing_nothing() {
        let (whole, _) = render(TONES).unwrap();
        let mut buf = vec![0u8; 8 * 1_024];
        let first = 6 * 1_024;
        buf[..first].copy_from_slice(&TONES[..first]);
        let (dec, start) = open(&buf[..first]).unwrap();
        let mut p = OggPlayer::new(&mut buf, start, first, false, dec);
        let mut out = Vec::new();
        // About half the file is there: render 1.5 s without filling.
        for _ in 0..72_000 / BLOCK {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut l, &mut r, 1.0);
            out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        }
        assert!(p.starved > 0 && !p.ended(), "{} starved", p.starved);
        let before = p.frames;
        let mut at = first;
        while !p.ended() {
            p.fill(|dst| {
                let n = dst.len().min(TONES.len() - at);
                dst[..n].copy_from_slice(&TONES[at..at + n]);
                at += n;
                n
            });
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut l, &mut r, 1.0);
        }
        let (_, frames, _) = stream(TONES, 6 * 1_024, 4_096);
        assert!(before > 0 && p.frames == frames, "{before} then {}", p.frames);
        // What played before it starved is the file's start (its first 0.2 s, well inside the bytes it had).
        assert!(out[..9_600] == whole[..9_600]);
    }

    // REQ: ENG-12
    #[test]
    fn not_ogg_vorbis_is_an_error() {
        assert!(render(&[0u8; 3_000]).is_err());
        assert!(render(b"MThd\0\0\0\x06 a MIDI file").is_err());
        // The headers cut off.
        assert!(render(&TONES[..200]).is_err());
    }
}

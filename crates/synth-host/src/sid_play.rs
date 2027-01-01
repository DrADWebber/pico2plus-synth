// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host sid`: a C64 SID tune to WAV (PLAN M8.6, REQ ENG-11), with the player the board uses
//! (`synth_core::sid`). Tunes loop, so it renders a set length.

use std::fs::File;
use std::io::{BufWriter, Write};

use synth_core::sid::chip::Model;
use synth_core::sid::{MAX_WRITES, PLAY_GAIN, SidFile, SidPlayer};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::wav;

pub const USAGE: &str = "synth-host sid <file.sid> [--song N] [--seconds S] [--model 6581|8580] [--mute 1,2,3] [--gain G]\n     [--writes log.txt] [-o out.wav]";

/// How to play: the song (0: the file's start song), the length, the chip model (`None`: the file's), voices muted
/// (bit n: voice n+1) and the gain.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub song: u16,
    pub seconds: f32,
    pub model: Option<Model>,
    pub mute: u8,
    pub gain: f32,
    /// Collect the SID writes as text lines "frame cycle register value" (for diffing against another player).
    pub log_writes: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            song: 0,
            seconds: 180.0,
            model: None,
            mute: 0,
            gain: PLAY_GAIN,
            log_writes: false,
        }
    }
}

fn text(t: &[u8; 32]) -> String {
    t.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect()
}

/// What [`render_logged`] returns: the audio, a description of the tune, the SID writes (empty unless asked).
pub type Rendered = (Vec<(f32, f32)>, String, String);

/// A .sid file (its bytes) played as `opt` says, a description, and the SID writes as text when `opt.log_writes`.
pub fn render_logged(data: &[u8], opt: &Options) -> Result<Rendered, String> {
    let file = SidFile::parse(data).map_err(|e| format!("not a SID tune: {e:?}"))?;
    let mut ram = vec![0u8; 0x10000];
    let mut writes = vec![(0, 0, 0); MAX_WRITES];
    let mut p = SidPlayer::new(&file, &mut ram, &mut writes, opt.song).map_err(|e| format!("cannot load: {e:?}"))?;
    if let Some(model) = opt.model {
        p.sid.set_model(model);
    }
    p.sid.mute = opt.mute;
    let about = format!(
        "\"{}\" by {} ({}), {} song(s), {} {:?}, {:.1} Hz",
        text(&file.name),
        text(&file.author),
        text(&file.released),
        file.songs,
        if file.rsid { "RSID" } else { "PSID" },
        p.sid.model(),
        p.frame_hz()
    );
    let mut audio = Vec::new();
    let mut log = String::new();
    let mut frame = p.frames;
    for _ in 0..(opt.seconds * SAMPLE_RATE) as usize / BLOCK {
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        p.render(&mut l, &mut r, opt.gain);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if opt.log_writes && p.frames != frame {
            frame = p.frames;
            for &(cycle, reg, value) in p.c64.writes.iter().take(p.c64.n_writes) {
                log.push_str(&format!("{frame} {cycle} {reg} {value}\n"));
            }
        }
    }
    let about = if p.stuck > 0 {
        format!(
            "{about}; the tune overran its time {} times (not fully supported)",
            p.stuck
        )
    } else {
        about
    };
    Ok((audio, about, log))
}

/// `1,3` → voices 1 and 3 (bits 0 and 2).
fn parse_mute(list: &str) -> Option<u8> {
    let mut mask = 0u8;
    for v in list.split(',') {
        match v.trim() {
            "1" => mask |= 1,
            "2" => mask |= 2,
            "3" => mask |= 4,
            _ => return None,
        }
    }
    Some(mask)
}

/// A chip model by its number.
pub fn parse_model(s: &str) -> Result<Model, String> {
    match s {
        "6581" => Ok(Model::Mos6581),
        "8580" => Ok(Model::Mos8580),
        _ => Err(format!("not a SID model: {s} (6581 or 8580)")),
    }
}

pub const MIDI_USAGE: &str = "synth-host sid-midi <file.mid> [--chips 1|2] [--model 6581|8580] [-o out.wav]";

/// A MIDI file through the SID set (SPEC §13.16.4): its channels folded onto the 5 melodic voices in order of first
/// note, channel 10 on the drum voice, then `tail_s` seconds. Returns the audio and the channels dropped.
pub fn render_midi(data: &[u8], chips: u8, model: Model, tail_s: f32) -> Result<(Vec<(f32, f32)>, u32), String> {
    use synth_core::midi::smf::{Smf, SmfPlayer};
    use synth_core::sid::synth::{LOOKAHEAD, Mode, SidSynth};
    let smf = Smf::parse(data).map_err(|e| format!("not a playable MIDI file: {e:?}"))?;
    let mut player = SmfPlayer::new(smf);
    let mut sid = Box::new(SidSynth::new(chips, model, Mode::File));
    let mut audio = Vec::new();
    let mut now = 0u64;
    let mut tail = 0u64;
    let tail_len = u64::from(LOOKAHEAD) + (tail_s * SAMPLE_RATE) as u64;
    while tail < tail_len {
        player.take_until(now + BLOCK as u64, |at, status, d1, d2| {
            sid.midi((at.max(now) - now) as u32, status, d1, d2);
        });
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        sid.render(&mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        now += BLOCK as u64;
        if player.finished() {
            tail += BLOCK as u64;
        }
        if now > 3_600 * SAMPLE_RATE as u64 {
            break;
        }
    }
    Ok((audio, sid.extra_channels))
}

/// `synth-host sid-midi …`
pub fn run_midi(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {MIDI_USAGE}");
    let path = args.first().ok_or_else(usage)?;
    let (mut chips, mut model, mut out) = (2u8, Model::Mos6581, None::<String>);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--chips" => {
                chips = match it.next().map(String::as_str) {
                    Some("1") => 1,
                    Some("2") => 2,
                    _ => return Err(usage()),
                }
            }
            "--model" => model = parse_model(it.next().ok_or_else(usage)?)?,
            "-o" => out = Some(it.next().ok_or_else(usage)?.clone()),
            _ => return Err(usage()),
        }
    }
    let data = crate::archive::read_input(path)?;
    let (audio, dropped) = render_midi(&data, chips, model, 2.0)?;
    println!("{path}: {chips} chip(s), {model:?}; {dropped} channels past the fifth dropped");
    if let Some(out) = out {
        let file = File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?;
        let mut w = BufWriter::new(file);
        wav::write_stereo_i16(&mut w, SAMPLE_RATE as u32, &audio).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        println!("wrote {out}: {:.1} s", audio.len() as f32 / SAMPLE_RATE);
    }
    Ok(())
}

/// `synth-host sid …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let path = args.first().ok_or_else(usage)?;
    let (mut opt, mut out, mut writes) = (Options::default(), None, None::<String>);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--song" => opt.song = it.next().and_then(|v| v.parse().ok()).ok_or_else(usage)?,
            "--seconds" => opt.seconds = it.next().and_then(|v| v.parse().ok()).ok_or_else(usage)?,
            "--gain" => opt.gain = it.next().and_then(|v| v.parse().ok()).ok_or_else(usage)?,
            "--model" => {
                opt.model = Some(match it.next().map(String::as_str) {
                    Some("6581") => Model::Mos6581,
                    Some("8580") => Model::Mos8580,
                    _ => return Err(usage()),
                })
            }
            "--writes" => writes = Some(it.next().ok_or_else(usage)?.clone()),
            "--mute" => opt.mute = parse_mute(it.next().ok_or_else(usage)?).ok_or_else(usage)?,
            "-o" => out = Some(it.next().ok_or_else(usage)?.clone()),
            _ => return Err(usage()),
        }
    }
    let data = crate::archive::read_input(path)?;
    opt.seconds = opt.seconds.clamp(1.0, 3_600.0);
    opt.log_writes = writes.is_some();
    let (audio, about, log) = render_logged(&data, &opt)?;
    if let Some(path) = writes {
        std::fs::write(&path, log).map_err(|e| format!("cannot write {path}: {e}"))?;
    }
    println!("{path}: {about}");
    if let Some(out) = out {
        let file = File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?;
        let mut w = BufWriter::new(file);
        wav::write_stereo_i16(&mut w, SAMPLE_RATE as u32, &audio).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        println!("wrote {out}: {:.1} s", audio.len() as f32 / SAMPLE_RATE);
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    // REQ: ENG-11
    #[test]
    fn not_a_sid_file_is_an_error() {
        assert!(render_logged(b"MThd0000", &Options::default()).is_err());
    }

    /// The RMS of the left channel after its first second, less its mean (the chip's DC bias, blocked by its ~1.2 Hz
    /// high pass, takes that long to settle: it would pass for sound).
    pub fn ac_rms(audio: &[(f32, f32)]) -> f32 {
        let x: Vec<f32> = audio.iter().skip(SAMPLE_RATE as usize).map(|f| f.0).collect();
        let mean = x.iter().sum::<f32>() / x.len().max(1) as f32;
        (x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    // REQ: ENG-14
    #[test]
    fn a_midi_file_plays_on_the_sid() {
        // A generated track's MIDI file (channels 1–6 and 10) through two chips.
        let id = synth_core::generative::TrackId::parse("g3 st=chiptune s=2").unwrap();
        let g = crate::generate::generate(&id, Some(4), 1).unwrap();
        let t = &g.tracks[0];
        let (bytes, _) = crate::smf::write("chiptune", t.bpm * 100, t.time_signature, &t.markers, &g.ticks);
        let (audio, dropped) = render_midi(&bytes, 2, Model::Mos6581, 0.5).unwrap();
        assert_eq!(dropped, 0);
        assert!(audio.iter().all(|(l, _)| l.is_finite()));
        let rms = ac_rms(&audio);
        assert!(rms > 0.03, "{rms}");
        assert!(render_midi(b"MThd", 2, Model::Mos6581, 0.5).is_err());
        assert!(parse_model("6582").is_err());
    }

    // REQ: ENG-11
    #[test]
    fn mute_lists_parse() {
        assert_eq!(parse_mute("1,3"), Some(5));
        assert_eq!(parse_mute("2"), Some(2));
        assert_eq!(parse_mute("4"), None);
        assert_eq!(parse_mute(""), None);
    }
}

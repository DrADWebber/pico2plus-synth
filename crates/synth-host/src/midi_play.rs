// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host midi`: a Standard MIDI File through the synth to WAV (PLAN M8.2, REQ MID-9), with the reader, player
//! and General MIDI mapping the board uses (`synth_core::midi::smf`).

use std::fs::File;
use std::io::{BufWriter, Write};

use synth_core::event::Event;
use synth_core::midi::smf::{GmMap, Mapped, Smf, SmfPlayer};
use synth_core::storage::library::factory_patch;
use synth_core::synth::Synth;
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::{assets, wav};

pub const USAGE: &str = "synth-host midi <file.mid> [-o out.wav]";

/// Seconds rendered after the last event (release and effect tails).
const TAIL_S: f32 = 2.0;

/// Renders a MIDI file (its bytes) to stereo audio.
pub fn render(data: &[u8]) -> Result<Vec<(f32, f32)>, String> {
    let smf = Smf::parse(data).map_err(|e| format!("not a playable MIDI file: {e:?}"))?;
    let mut player = SmfPlayer::new(smf);
    let mut map = GmMap::new();
    let factory = assets::factory_image()?;
    let mut synth = Box::new(Synth::new());
    let load = |synth: &mut Synth, part: u8, index: u8| {
        if let Some(p) = factory_patch(&factory, usize::from(index)) {
            synth.load_patch(usize::from(part), &p);
        }
    };
    for (part, index) in GmMap::start_patches() {
        load(&mut synth, part, index);
    }
    let mut audio = Vec::new();
    let mut tail_blocks = 0u32;
    let mut block: u64 = 0;
    while tail_blocks < (TAIL_S * SAMPLE_RATE) as u32 / BLOCK as u32 {
        let now = block * BLOCK as u64;
        let mut events = Vec::new();
        player.take_until(now + BLOCK as u64, |at, status, d1, d2| {
            events.push((at, status, d1, d2))
        });
        for (at, status, d1, d2) in events {
            match map.map(status, d1, d2) {
                Some(Mapped::Event(kind)) => synth.handle_event(&Event {
                    frame: (at.saturating_sub(now)) as u8,
                    kind,
                }),
                Some(Mapped::Patch { part, index }) => load(&mut synth, part, index),
                None => {}
            }
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.process_block(&mut l, &mut r);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if player.finished() {
            tail_blocks += 1;
        }
        block += 1;
    }
    Ok(audio)
}

/// `synth-host midi …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let path = args.first().ok_or_else(usage)?;
    let out = match &args[1..] {
        [] => None,
        [flag, out] if flag == "-o" => Some(out.clone()),
        _ => return Err(usage()),
    };
    let data = crate::archive::read_input(path)?;
    let audio = render(&data)?;
    println!("{path}: {:.1} s", audio.len() as f32 / SAMPLE_RATE);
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
pub(crate) mod tests {
    use super::*;
    use crate::analysis;

    /// A type 1 file: a tempo track, then one track of (delta, bytes).
    pub(crate) fn file(division: u16, tempo_us: u32, events: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend(2u16.to_be_bytes());
        out.extend(division.to_be_bytes());
        let chunk = |body: Vec<u8>| {
            let mut c = b"MTrk".to_vec();
            c.extend((body.len() as u32).to_be_bytes());
            c.extend(body);
            c
        };
        let t = tempo_us.to_be_bytes();
        out.extend(chunk(vec![0, 0xFF, 0x51, 3, t[1], t[2], t[3], 0, 0xFF, 0x2F, 0]));
        let mut body = Vec::new();
        for (delta, bytes) in events {
            let mut v = vec![(delta & 0x7F) as u8];
            let mut d = delta >> 7;
            while d > 0 {
                v.insert(0, (d & 0x7F) as u8 | 0x80);
                d >>= 7;
            }
            body.extend(v);
            body.extend(bytes);
        }
        body.extend([0, 0xFF, 0x2F, 0]);
        out.extend(chunk(body));
        out
    }

    // REQ: MID-9
    #[test]
    fn drum_hits_sound_at_their_times_through_the_tempo_map() {
        // 60 BPM, 480 PPQN (a tick is 100 samples): a kick on channel 10 each second, 5 ticks (500 samples) after
        // the beat, so off the 32-sample block grid (frame 20 of its block).
        let mut ev = Vec::new();
        for k in 0..3 {
            ev.push((if k == 0 { 5 } else { 360 }, vec![0x99, 36, 110]));
            ev.push((120, vec![0x89, 36, 0]));
        }
        let audio = render(&file(480, 1_000_000, &ev)).unwrap();
        let x: Vec<f32> = audio.iter().map(|f| f.0).collect();
        assert!(x.iter().all(|v| v.is_finite()));
        // Onsets: the first sample over −40 dB after at least 0.1 s under it.
        let (thr, quiet) = (0.01, 4_800);
        let mut onsets = Vec::new();
        let mut under = quiet;
        for (i, v) in x.iter().enumerate() {
            if v.abs() > thr {
                if under >= quiet {
                    onsets.push(i);
                }
                under = 0;
            } else {
                under += 1;
            }
        }
        assert_eq!(onsets.len(), 3, "{onsets:?}");
        // To the sample (a drum's attack is instant), not just to the block.
        for (k, &o) in onsets.iter().enumerate() {
            let want = k * SAMPLE_RATE as usize + 500;
            assert!(o.abs_diff(want) <= 2, "hit {k} at {o}, want {want}");
        }
    }

    // REQ: MID-9
    #[test]
    fn a_program_change_and_note_play_at_pitch() {
        // Channel 1: program 72 (piccolo → factory 002 Sub Lead, a plain oscillator: its pitch is the note's), A4.
        let ev = vec![(0, vec![0xC0, 72]), (0, vec![0x90, 69, 100]), (960, vec![0x80, 69, 0])];
        let audio = render(&file(480, 500_000, &ev)).unwrap();
        let x: Vec<f32> = audio[12_000..36_000].iter().map(|f| f.0).collect();
        assert!(analysis::rms(&x) > 0.01, "audible");
        // The strongest spectral peak (the patch's two detuned saws beat, which confuses a time-domain detector).
        let (hz, _) = analysis::top_peaks(&x, SAMPLE_RATE, 1)[0];
        assert!((hz / 440.0 - 1.0).abs() < 0.01, "{hz} Hz");
        // The program change took: the same note without it (the part's start patch) sounds different.
        let plain = render(&file(480, 500_000, &ev[1..])).unwrap();
        let y: Vec<f32> = plain[12_000..36_000].iter().map(|f| f.0).collect();
        let diff: Vec<f32> = x.iter().zip(&y).map(|(a, b)| a - b).collect();
        assert!(analysis::rms(&diff) > 0.5 * analysis::rms(&x), "another patch");
    }

    // REQ: MID-9
    #[test]
    fn not_a_midi_file_is_an_error() {
        assert!(render(b"RIFF0000WAVE").is_err());
    }
}

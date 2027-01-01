// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host mod`: a ProTracker, Scream Tracker 3, FastTracker 2 or Impulse Tracker module to WAV (PLAN M8.4, M8.5, REQ ENG-10),
//! with the players the board uses (`synth_core::tracker`, `synth_core::s3m`, `synth_core::xm`, `synth_core::it`). One pass of the song (until it comes back to a position it played), at most 15 minutes.

use std::fs::File;
use std::io::{BufWriter, Write};

use synth_core::it::{It, ItPlayer, ItState};
use synth_core::s3m::{S3m, S3mChannel, S3mPlayer};
use synth_core::tracker::{ModPlayer, Module};
use synth_core::xm::{MAX_CHANNELS, Xm, XmChannel, XmIndex, XmPlayer};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::wav;

pub const USAGE: &str = "synth-host mod <file.mod|file.s3m|file.xm|file.it> [-o out.wav]";

const MAX_S: f32 = 900.0;

/// One pass of a module (its bytes: XM, S3M and IT by their signatures, else ProTracker) as stereo audio.
pub fn render(data: &[u8]) -> Result<Vec<(f32, f32)>, String> {
    let max_blocks = (MAX_S * SAMPLE_RATE) as usize / BLOCK;
    let mut audio = Vec::new();
    let mut run = |block: &mut dyn FnMut(&mut [f32; BLOCK], &mut [f32; BLOCK]) -> bool| {
        for _ in 0..max_blocks {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            let ended = block(&mut l, &mut r);
            audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
            if ended {
                break;
            }
        }
    };
    let mut xm_data = data.to_vec();
    let mut index = XmIndex::new();
    if It::knows(data) {
        let mut mem = data.to_vec();
        // Room for the samples unpacked.
        mem.resize(data.len() + 32 * 1024 * 1024, 0);
        let mut state = Box::new(ItState::new());
        let mut p = ItPlayer::new(&mut mem, data.len(), &mut state).map_err(|e| format!("not a module: {e:?}"))?;
        run(&mut |l, r| {
            p.render(l, r);
            p.ended()
        });
    } else if let Ok(m) = Xm::parse(&mut xm_data, &mut index) {
        let mut ch = vec![XmChannel::default(); MAX_CHANNELS];
        let mut p = XmPlayer::new(m, &mut ch);
        run(&mut |l, r| {
            p.render(l, r);
            p.ended()
        });
    } else if let Ok(m) = S3m::parse(data) {
        let mut ch = [S3mChannel::default(); synth_core::s3m::MAX_CHANNELS];
        let mut p = S3mPlayer::new(m, &mut ch);
        run(&mut |l, r| {
            p.render(l, r);
            p.ended()
        });
    } else {
        let m = Module::parse(data).map_err(|e| format!("not a module: {e:?}"))?;
        let mut p = ModPlayer::new(m);
        run(&mut |l, r| {
            p.render(l, r);
            p.ended()
        });
    }
    Ok(audio)
}

/// `synth-host mod …`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = || format!("usage: {USAGE}");
    let path = args.first().ok_or_else(usage)?;
    let out = match &args[1..] {
        [] => None,
        [flag, out] if flag == "-o" => Some(out.clone()),
        _ => return Err(usage()),
    };
    let data = crate::archive::read_input(path)?;
    // The title: XM after its 17-byte signature, S3M its first 28 bytes, ProTracker its first 20.
    let (from, len) = if data.starts_with(b"Extended Module: ") {
        (17, 20)
    } else if data.get(0x2C..0x30) == Some(b"SCRM") {
        (0, 28)
    } else {
        (0, 20)
    };
    let title: String = data
        .iter()
        .skip(from)
        .take(len)
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect();
    let audio = render(&data)?;
    println!("{path} \"{}\": {:.1} s", title.trim(), audio.len() as f32 / SAMPLE_RATE);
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

    // REQ: ENG-10
    #[test]
    fn not_a_module_is_an_error() {
        assert!(render(&[0u8; 2000]).is_err());
    }

    // REQ: ENG-10
    #[test]
    fn an_s3m_plays_through_the_s3m_player() {
        // An empty S3M (no orders, no patterns): one pass of 64 empty rows at speed 6, tempo 125 (960 samples a
        // tick); it ends in the block where it comes back to the start. ProTracker's parser would refuse it.
        let mut d = vec![0u8; 0x60];
        d[0x2C..0x30].copy_from_slice(b"SCRM");
        d[0x31] = 6;
        d[0x32] = 125;
        assert!(Module::parse(&d).is_err());
        let audio = render(&d).unwrap();
        assert_eq!(audio.len(), 64 * 6 * 960 + BLOCK);
    }
}

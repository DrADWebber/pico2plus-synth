// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host mp3`: an MP3 file to WAV at the synth's rate (PLAN M8.7, REQ ENG-12), with the decoder and resampler
//! the board uses (`synth_core::mp3`).

use std::fs::File;
use std::io::{BufWriter, Write};

use synth_core::mp3::{Decoder, MAX_SAMPLES_PER_FRAME, Mp3Player};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::wav;

pub const USAGE: &str = "synth-host mp3 <file.mp3> [-o out.wav]";

/// The whole file (its bytes) as stereo audio at `SAMPLE_RATE`, and a description.
pub fn render(data: &[u8]) -> Result<(Vec<(f32, f32)>, String), String> {
    let mut dec = Box::new(Decoder::new());
    let mut pcm = vec![0i16; MAX_SAMPLES_PER_FRAME];
    let mut p = Mp3Player::new(data, &mut dec, &mut pcm).ok_or("no MP3 frames in the file")?;
    let mut audio = Vec::new();
    // At most an hour.
    for _ in 0..(3_600.0 * SAMPLE_RATE) as usize / BLOCK {
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        p.render(&mut l, &mut r, 1.0);
        audio.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        if p.ended() {
            break;
        }
    }
    let about = format!(
        "{} Hz, {} channel(s), {} kbps (first frame); {} frames, {} skipped",
        p.rate, p.channels, p.bitrate, p.frames, p.skipped
    );
    Ok((audio, about))
}

/// `synth-host mp3 …`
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

    // REQ: ENG-12
    #[test]
    fn not_an_mp3_is_an_error() {
        assert!(render(&[0u8; 3_000]).is_err());
    }
}

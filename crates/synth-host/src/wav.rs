// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Minimal WAV writer: 16-bit PCM, stereo, little-endian. (Reading WAVs comes with `analyze` in PLAN M1.5.)

use std::io::{self, Write};

/// Convert one `f32` sample (nominal range -1..1) to `i16`, rounding and saturating.
pub fn to_i16(x: f32) -> i16 {
    let scaled = (x * 32767.0).round();
    if scaled.is_nan() {
        0
    } else {
        scaled.clamp(-32768.0, 32767.0) as i16
    }
}

/// Write interleaved stereo frames as a 16-bit WAV file.
pub fn write_stereo_i16<W: Write>(out: &mut W, sample_rate: u32, frames: &[(f32, f32)]) -> io::Result<()> {
    let channels: u16 = 2;
    let bits: u16 = 16;
    let block_align = channels * bits / 8;
    let data_len = u32::try_from(frames.len() * usize::from(block_align))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many frames for a WAV file"))?;
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data_len).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?; // PCM
    out.write_all(&channels.to_le_bytes())?;
    out.write_all(&sample_rate.to_le_bytes())?;
    out.write_all(&(sample_rate * u32::from(block_align)).to_le_bytes())?;
    out.write_all(&block_align.to_le_bytes())?;
    out.write_all(&bits.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&data_len.to_le_bytes())?;
    for &(l, r) in frames {
        out.write_all(&to_i16(l).to_le_bytes())?;
        out.write_all(&to_i16(r).to_le_bytes())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_saturate_and_nan_is_silence() {
        assert_eq!(to_i16(0.0), 0);
        assert_eq!(to_i16(1.0), 32767);
        assert_eq!(to_i16(2.0), 32767);
        assert_eq!(to_i16(-2.0), -32768);
        assert_eq!(to_i16(f32::NAN), 0);
    }

    #[test]
    fn header_and_length_are_right() {
        let mut bytes = Vec::new();
        write_stereo_i16(&mut bytes, 48_000, &[(0.0, 0.0), (1.0, -1.0)]).unwrap();
        assert_eq!(bytes.len(), 44 + 2 * 4);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 8);
        assert_eq!(i16::from_le_bytes([bytes[48], bytes[49]]), 32767);
    }
}

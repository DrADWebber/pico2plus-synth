// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! WAV and AIFF music files (REQ ENG-12), played as Ogg Vorbis files are: [`Wav`] is a [`PushDecoder`] for
//! `ogg::OggPlayer`, which reads the file through a window and resamples it. (The drum kits' WAVs are read by
//! `kit::`, not here.)
//!
//! Read: WAV with 8, 16, 24 or 32-bit integers, 32-bit floats, A-law and µ-law, plain or `WAVE_FORMAT_EXTENSIBLE`;
//! AIFF and AIFF-C with the same (`NONE`, `twos`, `sowt`, `raw `, `fl32`, `alaw`, `ulaw`). Any rate and number of
//! channels; the first two channels are heard.

use crate::ogg::PushDecoder;

/// Frames given at a time.
pub const FRAMES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavError {
    /// Neither `RIFF….WAVE` nor `FORM….AIFF`/`AIFC`.
    NotWav,
    /// A coding this player doesn't read (the WAV format tag, or 0 for an AIFF-C one), or an odd sample size.
    Unsupported(u16),
    /// No samples in the part of the file given (the chunks before them are too long, or the file is cut short).
    NoData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Unsigned8,
    /// Signed integers of this many bytes (1–4).
    Int(u8),
    Float32,
    ALaw,
    MuLaw,
}

impl Coding {
    fn bytes(self) -> usize {
        match self {
            Coding::Unsigned8 | Coding::ALaw | Coding::MuLaw => 1,
            Coding::Int(n) => usize::from(n),
            Coding::Float32 => 4,
        }
    }
}

/// What the header says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Format {
    coding: Coding,
    big_endian: bool,
    channels: u16,
    rate: u32,
    /// Bytes from one frame to the next (all channels).
    stride: usize,
}

/// A WAV or AIFF file's samples.
pub struct Wav<'a> {
    format: Format,
    /// Bytes of samples still to come; `None`: to the file's end (a header written before the length was known).
    left: Option<usize>,
    out: &'a mut [[f32; FRAMES]; 2],
}

fn bytes<const N: usize>(d: &[u8], at: usize) -> Option<[u8; N]> {
    d.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn le16(d: &[u8], at: usize) -> Option<u16> {
    bytes(d, at).map(u16::from_le_bytes)
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    bytes(d, at).map(u16::from_be_bytes)
}

impl<'a> Wav<'a> {
    /// Opens the file whose first bytes are `head` (up to its samples at least), with `out` as the space for decoded
    /// frames. Also returns where in `head` the samples start.
    pub fn open(head: &[u8], out: &'a mut [[f32; FRAMES]; 2]) -> Result<(Wav<'a>, usize), WavError> {
        let (format, start, left) = match (bytes::<4>(head, 0), bytes::<4>(head, 8)) {
            (Some(id), Some(kind)) if (&id == b"RIFF" || &id == b"RF64") && &kind == b"WAVE" => riff(head)?,
            (Some(id), Some(kind)) if &id == b"FORM" && (&kind == b"AIFF" || &kind == b"AIFC") => {
                aiff(head, &kind == b"AIFC")?
            }
            _ => return Err(WavError::NotWav),
        };
        Ok((Wav { format, left, out }, start))
    }

    /// Bits in a sample.
    pub fn bits(&self) -> usize {
        self.format.coding.bytes() * 8
    }
}

/// The chunks of a WAV file: its format, where its samples start, and their length.
fn riff(d: &[u8]) -> Result<(Format, usize, Option<usize>), WavError> {
    let mut at = 12usize;
    let mut format = None;
    loop {
        let (Some(id), Some(len)) = (bytes::<4>(d, at), bytes(d, at + 4).map(u32::from_le_bytes)) else {
            return Err(WavError::NoData);
        };
        let body = at + 8;
        if &id == b"fmt " {
            format = Some(riff_format(d, body, len)?);
        } else if &id == b"data" {
            let format = format.ok_or(WavError::NoData)?;
            // Programs that write to a pipe leave 0 or all ones here (and RF64 always all ones).
            let left = (len != 0 && len != u32::MAX).then_some(len as usize);
            return Ok((format, body, left));
        }
        // Chunks start at even places.
        at = body.saturating_add(len as usize).saturating_add(len as usize & 1);
    }
}

fn riff_format(d: &[u8], at: usize, len: u32) -> Result<Format, WavError> {
    let short = WavError::NoData;
    let mut tag = le16(d, at).ok_or(short)?;
    let channels = le16(d, at + 2).ok_or(short)?;
    let rate = bytes(d, at + 4).map(u32::from_le_bytes).ok_or(short)?;
    let stride = usize::from(le16(d, at + 12).ok_or(short)?);
    let bits = le16(d, at + 14).ok_or(short)?;
    if tag == 0xFFFE && len >= 26 {
        // WAVE_FORMAT_EXTENSIBLE: the real tag starts the sub-format's GUID.
        tag = le16(d, at + 24).ok_or(short)?;
    }
    let coding = match (tag, bits) {
        (1, 1..=8) => Coding::Unsigned8,
        (1, 9..=32) => Coding::Int(bits.div_ceil(8) as u8),
        (3, 32) => Coding::Float32,
        (6, 8) => Coding::ALaw,
        (7, 8) => Coding::MuLaw,
        _ => return Err(WavError::Unsupported(tag)),
    };
    if channels == 0 || rate == 0 {
        return Err(WavError::Unsupported(tag));
    }
    Ok(Format {
        coding,
        big_endian: false,
        channels,
        rate,
        stride: stride.max(coding.bytes() * usize::from(channels)),
    })
}

fn aiff(d: &[u8], compressed: bool) -> Result<(Format, usize, Option<usize>), WavError> {
    let mut at = 12usize;
    let mut format = None;
    loop {
        let (Some(id), Some(len)) = (bytes::<4>(d, at), bytes(d, at + 4).map(u32::from_be_bytes)) else {
            return Err(WavError::NoData);
        };
        let body = at + 8;
        if &id == b"COMM" {
            format = Some(aiff_format(d, body, compressed)?);
        } else if &id == b"SSND" {
            let format: Format = format.ok_or(WavError::NoData)?;
            let offset = bytes(d, body).map(u32::from_be_bytes).ok_or(WavError::NoData)? as usize;
            let start = body.saturating_add(8).saturating_add(offset);
            let left = (len as usize).checked_sub(offset.saturating_add(8)).filter(|&n| n > 0);
            return Ok((format, start, left));
        }
        at = body.saturating_add(len as usize).saturating_add(len as usize & 1);
    }
}

fn aiff_format(d: &[u8], at: usize, compressed: bool) -> Result<Format, WavError> {
    let short = WavError::NoData;
    let channels = be16(d, at).ok_or(short)?;
    let bits = be16(d, at + 6).ok_or(short)?;
    // The rate is an 80-bit float: an exponent, then a 64-bit mantissa with its top bit set. Its top 32 bits do.
    let exponent = i32::from(be16(d, at + 8).ok_or(short)? & 0x7FFF) - 16_383;
    let mantissa = bytes(d, at + 10).map(u32::from_be_bytes).ok_or(short)?;
    let rate = match u32::try_from(31 - exponent) {
        Ok(shift @ 0..=31) => mantissa >> shift,
        _ => 0,
    };
    let int = match bits {
        1..=32 => Coding::Int(bits.div_ceil(8) as u8),
        _ => return Err(WavError::Unsupported(0)),
    };
    let kind = if compressed {
        bytes::<4>(d, at + 18).ok_or(short)?
    } else {
        *b"NONE"
    };
    let (coding, big_endian) = match &kind {
        b"NONE" | b"twos" => (int, true),
        b"sowt" => (int, false),
        b"raw " => (Coding::Unsigned8, true),
        b"fl32" | b"FL32" => (Coding::Float32, true),
        b"alaw" | b"ALAW" => (Coding::ALaw, true),
        b"ulaw" | b"ULAW" => (Coding::MuLaw, true),
        _ => return Err(WavError::Unsupported(0)),
    };
    if channels == 0 || rate == 0 {
        return Err(WavError::Unsupported(0));
    }
    Ok(Format {
        coding,
        big_endian,
        channels,
        rate,
        stride: coding.bytes() * usize::from(channels),
    })
}

/// G.711 A-law, as a 16-bit value.
fn a_law(b: u8) -> i16 {
    let b = b ^ 0x55;
    let (exponent, low) = ((b >> 4) & 7, i16::from(b & 15) << 4);
    let v = match exponent {
        0 => low + 8,
        e => (low + 0x108) << (e - 1),
    };
    if b & 0x80 != 0 { v } else { -v }
}

/// G.711 µ-law, as a 16-bit value.
fn mu_law(b: u8) -> i16 {
    let b = !b;
    let v = (((i16::from(b & 15) << 3) + 0x84) << ((b >> 4) & 7)) - 0x84;
    if b & 0x80 != 0 { -v } else { v }
}

/// The sample at the start of `s` (at least the coding's size), −1..1.
#[inline(always)]
fn sample(s: &[u8], coding: Coding, big_endian: bool) -> f32 {
    let mut b = [0u8; 4];
    let n = coding.bytes();
    for (i, &x) in s.iter().take(n).enumerate() {
        // Most significant first.
        b[if big_endian { i } else { n - 1 - i } & 3] = x;
    }
    const INT: f32 = 1.0 / 2_147_483_648.0;
    match coding {
        Coding::Int(_) => i32::from_be_bytes(b) as f32 * INT,
        Coding::Unsigned8 => (f32::from(b[0]) - 128.0) / 128.0,
        // A float file can hold anything: nothing not finite goes on, and nothing absurdly loud.
        Coding::Float32 => crate::dsp::fastmath::clamp(f32::from_be_bytes(b), -4.0, 4.0),
        Coding::ALaw => f32::from(a_law(b[0])) / 32_768.0,
        Coding::MuLaw => f32::from(mu_law(b[0])) / 32_768.0,
    }
}

impl PushDecoder for Wav<'_> {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        let Format {
            coding,
            big_endian,
            channels,
            stride,
            ..
        } = self.format;
        let left = self.left.unwrap_or(usize::MAX);
        if left < stride {
            // What follows the samples (tags) isn't sound.
            return (data.len(), 0);
        }
        let frames = (data.len().min(left) / stride).min(FRAMES);
        let second = if channels > 1 { coding.bytes() } else { 0 };
        let [l, r] = &mut *self.out;
        for ((f, l), r) in data
            .chunks_exact(stride)
            .take(frames)
            .zip(l.iter_mut())
            .zip(r.iter_mut())
        {
            *l = sample(f, coding, big_endian);
            *r = sample(f.get(second..).unwrap_or(&[]), coding, big_endian);
        }
        let used = frames * stride;
        if let Some(left) = &mut self.left {
            *left -= used;
        }
        (used, frames)
    }

    fn frame(&self, channel: usize) -> &[f32] {
        self.out.get(channel).map_or(&[], |c| &c[..])
    }

    fn channels(&self) -> usize {
        usize::from(self.format.channels)
    }

    fn rate(&self) -> u32 {
        self.format.rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg::OggPlayer;

    fn chunk(id: &[u8; 4], body: &[u8], big: bool) -> Vec<u8> {
        let len = body.len() as u32;
        let mut v = id.to_vec();
        v.extend(if big { len.to_be_bytes() } else { len.to_le_bytes() });
        v.extend(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, extra: &[u8], samples: &[u8]) -> Vec<u8> {
        let align = channels * bits.div_ceil(8);
        let mut f = Vec::new();
        f.extend(tag.to_le_bytes());
        f.extend(channels.to_le_bytes());
        f.extend(rate.to_le_bytes());
        f.extend((rate * u32::from(align)).to_le_bytes());
        f.extend(align.to_le_bytes());
        f.extend(bits.to_le_bytes());
        f.extend(extra);
        let mut v = b"RIFF\0\0\0\0WAVE".to_vec();
        v.extend(chunk(b"LIST", b"odd", false)); // padded to an even place
        v.extend(chunk(b"fmt ", &f, false));
        v.extend(chunk(b"data", samples, false));
        v.extend(chunk(b"id3 ", &[0x7F; 40], false)); // after the samples: not sound
        v
    }

    fn aiff(kind: Option<&[u8; 4]>, channels: u16, bits: u16, samples: &[u8]) -> Vec<u8> {
        let mut c = Vec::new();
        c.extend(channels.to_be_bytes());
        c.extend(0u32.to_be_bytes());
        c.extend(bits.to_be_bytes());
        c.extend([0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0]); // 48 000
        if let Some(k) = kind {
            c.extend(k);
            c.extend([0, 0]);
        }
        let mut s = vec![0, 0, 0, 2, 0, 0, 0, 0, 9, 9]; // an offset of 2 bytes
        s.extend(samples);
        let mut v = b"FORM\0\0\0\0".to_vec();
        v.extend(if kind.is_some() { b"AIFC" } else { b"AIFF" });
        v.extend(chunk(b"COMM", &c, true));
        v.extend(chunk(b"SSND", &s, true));
        v
    }

    /// Every frame of a file, through the decoder alone.
    fn frames(file: &[u8]) -> Vec<(f32, f32)> {
        let mut out = [[0.0; FRAMES]; 2];
        let (mut w, mut at) = Wav::open(file, &mut out).expect("open");
        let mut got = Vec::new();
        while at < file.len() {
            let (used, n) = w.decode(&file[at..]);
            if used == 0 {
                break;
            }
            got.extend((0..n).map(|i| (w.frame(0)[i], w.frame(1)[i])));
            at += used;
        }
        got
    }

    fn close(got: &[(f32, f32)], want: &[(f32, f32)], within: f32) {
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g.0 - w.0).abs() <= within && (g.1 - w.1).abs() <= within,
                "{g:?} for {w:?}"
            );
        }
    }

    const WANT: [(f32, f32); 3] = [(0.5, -0.5), (-1.0, 0.25), (0.0, 0.75)];

    fn ints(bytes: usize, big: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for x in WANT.iter().flat_map(|p| [p.0, p.1]) {
            let i = ((x * 2_147_483_648.0) as i32).to_be_bytes();
            let mut s = i[..bytes].to_vec();
            if !big {
                s.reverse();
            }
            v.extend(s);
        }
        v
    }

    // REQ: ENG-12
    #[test]
    fn every_integer_size_reads_the_same_samples() {
        for bytes in 2..=4usize {
            close(
                &frames(&wav(1, 2, 48_000, bytes as u16 * 8, &[], &ints(bytes, false))),
                &WANT,
                1e-6,
            );
            close(
                &frames(&aiff(None, 2, bytes as u16 * 8, &ints(bytes, true))),
                &WANT,
                1e-6,
            );
            close(
                &frames(&aiff(Some(b"sowt"), 2, bytes as u16 * 8, &ints(bytes, false))),
                &WANT,
                1e-6,
            );
        }
        // 8 bits: unsigned in a WAV, signed in an AIFF.
        close(
            &frames(&wav(1, 2, 48_000, 8, &[], &[192, 64, 0, 160, 128, 224])),
            &WANT,
            1e-6,
        );
        close(&frames(&aiff(None, 2, 8, &ints(1, true))), &WANT, 1e-6);
    }

    // REQ: ENG-12
    #[test]
    fn floats_extensible_headers_and_mono() {
        let f: Vec<u8> = WANT
            .iter()
            .flat_map(|p| [p.0, p.1])
            .flat_map(f32::to_le_bytes)
            .collect();
        close(&frames(&wav(3, 2, 48_000, 32, &[], &f)), &WANT, 0.0);
        // WAVE_FORMAT_EXTENSIBLE: cbSize, valid bits, channel mask, then the sub-format's tag.
        let mut ext = vec![22, 0, 16, 0, 3, 0, 0, 0, 1, 0];
        ext.extend([0; 14]);
        close(&frames(&wav(0xFFFE, 2, 48_000, 16, &ext, &ints(2, false))), &WANT, 1e-6);
        // Mono: the same on both sides.
        let mono = wav(1, 1, 48_000, 16, &[], &[0x00, 0x40, 0x00, 0xC0]);
        close(&frames(&mono), &[(0.5, 0.5), (-0.5, -0.5)], 1e-6);
        // Values that aren't finite never come out.
        let bad: Vec<u8> = [f32::NAN, f32::INFINITY].iter().flat_map(|x| x.to_le_bytes()).collect();
        assert!(
            frames(&wav(3, 2, 48_000, 32, &[], &bad))
                .iter()
                .all(|s| s.0.is_finite() && s.1.is_finite())
        );
    }

    // REQ: ENG-12
    #[test]
    fn a_law_and_mu_law_follow_g711() {
        // The standard's end points and the smallest steps.
        assert_eq!(
            [a_law(0xAA), a_law(0x2A), a_law(0xD5), a_law(0x55)],
            [32_256, -32_256, 8, -8]
        );
        assert_eq!(
            [mu_law(0x80), mu_law(0x00), mu_law(0xFF), mu_law(0x7F)],
            [32_124, -32_124, 0, 0]
        );
        let got = frames(&wav(7, 1, 8_000, 8, &[], &[0x80, 0x00]));
        close(&got, &[(0.980_35, 0.980_35), (-0.980_35, -0.980_35)], 1e-4);
    }

    // REQ: ENG-12
    #[test]
    fn a_file_of_unknown_length_plays_to_its_end() {
        for len in [0u32, u32::MAX] {
            let mut f = wav(1, 2, 48_000, 16, &[], &[]);
            let at = f.windows(4).position(|w| w == b"data").unwrap();
            f.truncate(at + 4);
            f.extend(len.to_le_bytes());
            f.extend(ints(2, false));
            close(&frames(&f), &WANT, 1e-6);
        }
    }

    // REQ: ENG-12
    #[test]
    fn other_files_are_refused_with_the_reason() {
        let mut out = [[0.0; FRAMES]; 2];
        let mut why = |d: &[u8]| Wav::open(d, &mut out).err();
        assert_eq!(why(b"fLaC\0\0\0\x22 and more"), Some(WavError::NotWav));
        assert_eq!(why(b""), Some(WavError::NotWav));
        assert_eq!(
            why(&wav(0x55, 2, 48_000, 0, &[], &[0; 8])),
            Some(WavError::Unsupported(0x55))
        );
        assert_eq!(
            why(&wav(1, 0, 48_000, 16, &[], &[0; 8])),
            Some(WavError::Unsupported(1))
        );
        assert_eq!(
            why(&aiff(Some(b"ima4"), 2, 16, &[0; 8])),
            Some(WavError::Unsupported(0))
        );
        // Cut short anywhere in the header: never a panic.
        for f in [wav(1, 2, 48_000, 16, &[], &[1; 8]), aiff(Some(b"NONE"), 2, 16, &[1; 8])] {
            for n in 0..f.len() {
                let _ = why(&f[..n]);
            }
        }
    }

    // REQ: ENG-12
    #[test]
    fn it_streams_through_a_window_smaller_than_the_file() {
        // 10 000 frames of a ramp at 48 kHz, through a 1 KB window.
        let samples: Vec<u8> = (0..10_000i16)
            .flat_map(|i| [i, -i])
            .flat_map(i16::to_le_bytes)
            .collect();
        let file = wav(1, 2, 48_000, 16, &[], &samples);
        let mut out = [[0.0; FRAMES]; 2];
        let mut window = vec![0u8; 1024];
        window.copy_from_slice(&file[..1024]);
        let (dec, start) = Wav::open(&window, &mut out).expect("open");
        let mut p = OggPlayer::new(&mut window, start, 1024, false, dec);
        let mut at = 1024;
        let mut got = Vec::new();
        while !p.ended() && got.len() < 20_000 {
            while p.space() > 0 {
                p.fill(|dst| {
                    let n = dst.len().min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            p.render(&mut l, &mut r, 1.0);
            got.extend(l.iter().zip(&r).map(|(&a, &b)| (a, b)));
        }
        assert_eq!(p.starved, 0);
        for (i, s) in got.iter().take(10_000).enumerate() {
            assert!(
                (s.0 * 32_768.0 - i as f32).abs() < 0.51 && (s.1 + s.0).abs() < 1e-6,
                "{i}: {s:?}"
            );
        }
        assert!(
            got[10_008..].iter().all(|&s| s == (0.0, 0.0)),
            "the tags after the samples are not played"
        );
    }
}

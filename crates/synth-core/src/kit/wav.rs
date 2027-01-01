// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Streaming WAV reader for drum kits (SPEC §16.5, PLAN M8.28, REQ DRM-1). Takes a RIFF/WAVE file in pieces of any
//! size (as a zip's inflater hands them out) and gives its samples as mono `i16`. PCM 8 (unsigned), 16 and 24 bits,
//! IEEE float 32 bits, mono or stereo, also inside `WAVE_FORMAT_EXTENSIBLE`; any rate from 8,000 to 96,000 Hz. Other
//! chunks are skipped. Anything else is an error, never a panic. No heap: one fixed buffer of 40 bytes.

/// The lowest sample rate accepted, in Hz.
pub const MIN_RATE: u32 = 8_000;
/// The highest sample rate accepted, in Hz.
pub const MAX_RATE: u32 = 96_000;
/// −3 dB as a fraction of 32768: a stereo frame becomes (L + R) · 23170 / 32768 (0.7071 per side).
pub const HALF_POWER: i32 = 23_170;
/// Bytes 26..40 of an extensible `fmt ` chunk: the sub-format GUID after its first two bytes (which hold the format,
/// 1 = PCM or 3 = float). The same for both: `xxxxxxxx-0000-0010-8000-00AA00389B71`.
const GUID_TAIL: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];

/// Why a file can't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavError {
    /// The file doesn't start with `RIFF`, 4 size bytes, `WAVE`.
    NotWav,
    /// The `fmt ` chunk is shorter than 16 bytes (or than 40 when it says `WAVE_FORMAT_EXTENSIBLE`).
    BadFmt,
    /// The `data` chunk came before any `fmt ` chunk.
    NoFmt,
    /// A format, sample size, channel count or rate this reader doesn't play, or a `data` size of 0xFFFFFFFF.
    Unsupported,
    /// The input ended before the end of the `data` chunk (reported by `finish`).
    Truncated,
}

/// What the `fmt ` and `data` chunks say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavFormat {
    /// Frames per second (Hz).
    pub rate: u32,
    /// 1 or 2.
    pub channels: u16,
    /// Bits per sample: 8, 16, 24 (PCM) or 32 (float).
    pub bits: u16,
    /// IEEE float samples.
    pub float: bool,
    /// Whole frames in the `data` chunk (its size / (channels × bits / 8)); a part frame at its end is dropped.
    pub frames: u32,
}

/// What one `feed` call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Input bytes used; the rest is for the next call.
    pub consumed: usize,
    /// Samples written to the start of `out`.
    pub written: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Collecting `RIFF`, size, `WAVE` (12 bytes).
    Riff,
    /// Collecting a chunk's id and size (8 bytes).
    Chunk,
    /// Collecting the first `need` bytes of the `fmt ` chunk; `left` counts the chunk's bytes and pad byte.
    Fmt,
    /// Skipping `left` bytes (possibly 0), then the next chunk.
    Skip,
    /// `left` bytes of samples to go; collecting one frame of `need` bytes.
    Data,
    /// The data chunk has ended: everything after it is consumed and ignored.
    Done,
}

/// Reads one WAV file, fed in pieces. Make a new one per file.
pub struct WavReader {
    state: State,
    buf: [u8; 40],
    have: usize,
    need: usize,
    left: u32,
    fmt: Option<WavFormat>,
    error: Option<WavError>,
}

impl Default for WavReader {
    fn default() -> Self {
        Self::new()
    }
}

impl WavReader {
    pub const fn new() -> Self {
        WavReader {
            state: State::Riff,
            buf: [0; 40],
            have: 0,
            need: 12,
            left: 0,
            fmt: None,
            error: None,
        }
    }

    /// The format, once the `data` chunk's header has been read (`None` before).
    pub fn format(&self) -> Option<WavFormat> {
        match self.state {
            State::Data | State::Done => self.fmt,
            _ => None,
        }
    }

    /// Reads `input` and writes the samples it completes to the start of `out`. Stops when the input is used up, or
    /// at a byte of the samples when `out` is full (headers and other chunks are consumed even when it is full). After
    /// an error, every call returns that error and consumes nothing.
    pub fn feed(&mut self, input: &[u8], out: &mut [i16]) -> Result<Progress, WavError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        let (mut i, mut w) = (0, 0);
        while i < input.len() {
            match self.state {
                State::Done => i = input.len(),
                State::Skip => {
                    let n = (self.left as usize).min(input.len() - i);
                    i += n;
                    self.left -= n as u32;
                    if self.left == 0 {
                        self.collect(State::Chunk, 8);
                    }
                }
                State::Data => {
                    if w == out.len() {
                        break;
                    }
                    // Whole frames straight from the input (the board loads kits of ~1 MB: a byte at a time took
                    // ~0.3 s a kit); the byte-wise path below for a frame split between pieces and the tail.
                    let frame = self.need;
                    if self.have == 0 && frame > 0 {
                        let n = ((input.len() - i) / frame)
                            .min(out.len() - w)
                            .min(self.left as usize / frame);
                        if n > 0 {
                            for (o, f) in out[w..w + n]
                                .iter_mut()
                                .zip(input[i..i + n * frame].chunks_exact(frame))
                            {
                                *o = self.frame_of(f);
                            }
                            i += n * frame;
                            w += n;
                            self.left -= (n * frame) as u32;
                            if self.left == 0 {
                                self.state = State::Done;
                            }
                            continue;
                        }
                    }
                    self.take(input[i]);
                    i += 1;
                    self.left -= 1;
                    if self.have == self.need {
                        out[w] = self.frame();
                        w += 1;
                        self.have = 0;
                    }
                    if self.left == 0 {
                        self.state = State::Done;
                    }
                }
                State::Riff | State::Chunk | State::Fmt => {
                    self.take(input[i]);
                    i += 1;
                    if self.state == State::Fmt {
                        self.left -= 1;
                    }
                    if self.have == self.need
                        && let Err(e) = self.header()
                    {
                        self.error = Some(e);
                        return Err(e);
                    }
                }
            }
        }
        Ok(Progress {
            consumed: i,
            written: w,
        })
    }

    /// Call when the input has ended: `Ok` if the whole `data` chunk was read, else the error.
    pub fn finish(&self) -> Result<(), WavError> {
        match (self.error, self.state) {
            (Some(e), _) => Err(e),
            (None, State::Done) => Ok(()),
            _ => Err(WavError::Truncated),
        }
    }

    fn collect(&mut self, state: State, need: usize) {
        self.state = state;
        self.have = 0;
        self.need = need;
    }

    fn take(&mut self, b: u8) {
        if let Some(slot) = self.buf.get_mut(self.have) {
            *slot = b;
            self.have += 1;
        }
    }

    /// `buf` holds a complete header (`have == need`): act on it.
    fn header(&mut self) -> Result<(), WavError> {
        match self.state {
            State::Riff => {
                if self.buf[..4] != *b"RIFF" || self.buf[8..12] != *b"WAVE" {
                    return Err(WavError::NotWav);
                }
                self.collect(State::Chunk, 8);
            }
            State::Chunk => {
                let size = le32(&self.buf, 4);
                let pad = size & 1;
                if self.buf[..4] == *b"fmt " {
                    if size < 16 {
                        return Err(WavError::BadFmt);
                    }
                    self.collect(State::Fmt, (size as usize).min(40));
                    self.left = size.saturating_add(pad);
                } else if self.buf[..4] == *b"data" {
                    let Some(fmt) = self.fmt.as_mut() else {
                        return Err(WavError::NoFmt);
                    };
                    if size == u32::MAX {
                        return Err(WavError::Unsupported);
                    }
                    let frame = usize::from(fmt.channels) * usize::from(fmt.bits / 8);
                    fmt.frames = size / frame as u32;
                    self.collect(State::Data, frame);
                    self.left = size;
                    if size == 0 {
                        self.state = State::Done;
                    }
                } else {
                    self.state = State::Skip;
                    self.left = size.saturating_add(pad);
                }
            }
            State::Fmt => {
                self.fmt = Some(parse_fmt(&self.buf[..self.need])?);
                self.state = State::Skip;
            }
            State::Skip | State::Data | State::Done => {}
        }
        Ok(())
    }

    /// The mono sample of the frame in `buf`.
    fn frame(&self) -> i16 {
        self.frame_of(&self.buf)
    }

    /// The mono sample of the frame at the start of `b`.
    fn frame_of(&self, b: &[u8]) -> i16 {
        let Some(fmt) = self.fmt else {
            return 0;
        };
        let bytes = usize::from(fmt.bits / 8);
        let l = i32::from(sample(b, fmt.bits, fmt.float));
        if fmt.channels == 1 {
            return l as i16;
        }
        let r = i32::from(sample(b.get(bytes..).unwrap_or(&[]), fmt.bits, fmt.float));
        (((l + r) * HALF_POWER) >> 15).clamp(-32_768, 32_767) as i16
    }
}

/// One sample at the start of `b`, as `i16`. 8-bit is unsigned (128 is silence); 24-bit keeps its top 16 bits;
/// float is clipped to ±1 and scaled by 32767 (NaN gives 0).
fn sample(b: &[u8], bits: u16, float: bool) -> i16 {
    match (bits, float, b) {
        (8, false, &[x, ..]) => (i16::from(x) - 128) << 8,
        (16, false, &[lo, hi, ..]) => i16::from_le_bytes([lo, hi]),
        (24, false, &[_, lo, hi, ..]) => i16::from_le_bytes([lo, hi]),
        (32, true, &[a, b, c, d, ..]) => (f32::from_le_bytes([a, b, c, d]).clamp(-1.0, 1.0) * 32_767.0) as i16,
        _ => 0,
    }
}

/// The `fmt ` chunk's first 16..=40 bytes → the format (`frames` 0 until the `data` chunk).
fn parse_fmt(f: &[u8]) -> Result<WavFormat, WavError> {
    let mut tag = le16(f, 0);
    let channels = le16(f, 2);
    let rate = le32(f, 4);
    let bits = le16(f, 14);
    if tag == 0xFFFE {
        if f.len() < 40 {
            return Err(WavError::BadFmt);
        }
        if f.get(26..40) != Some(&GUID_TAIL[..]) {
            return Err(WavError::Unsupported);
        }
        tag = le16(f, 24);
    }
    let float = match (tag, bits) {
        (1, 8 | 16 | 24) => false,
        (3, 32) => true,
        _ => return Err(WavError::Unsupported),
    };
    if !(1..=2).contains(&channels) || !(MIN_RATE..=MAX_RATE).contains(&rate) {
        return Err(WavError::Unsupported);
    }
    Ok(WavFormat {
        rate,
        channels,
        bits,
        float,
        frames: 0,
    })
}

fn le16(b: &[u8], at: usize) -> u16 {
    match b.get(at..at + 2) {
        Some(&[x, y]) => u16::from_le_bytes([x, y]),
        _ => 0,
    }
}

fn le32(b: &[u8], at: usize) -> u32 {
    match b.get(at..at + 4) {
        Some(&[x, y, z, w]) => u32::from_le_bytes([x, y, z, w]),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk: its id, its size (little-endian), its body, and a pad byte when the size is odd.
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(body.len() as u32).to_le_bytes());
        v.extend_from_slice(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    /// A 16-byte `fmt ` body.
    fn fmt(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let align = channels * bits / 8;
        [
            &tag.to_le_bytes()[..],
            &channels.to_le_bytes(),
            &rate.to_le_bytes(),
            &(rate * u32::from(align)).to_le_bytes(),
            &align.to_le_bytes(),
            &bits.to_le_bytes(),
        ]
        .concat()
    }

    /// A 40-byte `WAVE_FORMAT_EXTENSIBLE` body with the sub-format `sub` (1 PCM, 3 float).
    fn fmt_ext(sub: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        [
            &fmt(0xFFFE, channels, rate, bits)[..],
            &22u16.to_le_bytes(),
            &bits.to_le_bytes(),
            &0u32.to_le_bytes(),
            &sub.to_le_bytes(),
            &[0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71],
        ]
        .concat()
    }

    /// `RIFF`, the size, `WAVE`, then the chunks.
    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        [&b"RIFF"[..], &(body.len() as u32 + 4).to_le_bytes(), b"WAVE", &body].concat()
    }

    /// A WAV of a 16-byte `fmt ` chunk and a `data` chunk.
    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        riff(&[chunk(b"fmt ", &fmt(tag, channels, rate, bits)), chunk(b"data", data)])
    }

    /// 16-bit samples as little-endian bytes.
    fn le16s(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    /// 32-bit floats as little-endian bytes.
    fn le_f32s(samples: &[f32]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    /// The format with these values.
    fn format(rate: u32, channels: u16, bits: u16, float: bool, frames: u32) -> Option<WavFormat> {
        Some(WavFormat {
            rate,
            channels,
            bits,
            float,
            frames,
        })
    }

    /// Feeds `parts` in order to a new reader through an `out` of `out_len` samples, then calls `finish`. Returns
    /// the samples and the format, or the first error.
    fn run(parts: &[&[u8]], out_len: usize) -> Result<(Vec<i16>, Option<WavFormat>), WavError> {
        let mut r = WavReader::new();
        let mut samples = Vec::new();
        let mut out = vec![0i16; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..100_000 {
                if rest.is_empty() {
                    break;
                }
                let p = r.feed(rest, &mut out)?;
                samples.extend_from_slice(&out[..p.written]);
                rest = &rest[p.consumed..];
            }
        }
        r.finish()?;
        Ok((samples, r.format()))
    }

    // REQ: DRM-1
    #[test]
    fn pcm16_mono_is_read_as_is() {
        let s = wav(1, 1, 44_100, 16, &le16s(&[0, 1, -1, 32_767, -32_768, 1234]));
        assert_eq!(s.len(), 56);
        assert_eq!(
            run(&[&s], 64),
            Ok((vec![0, 1, -1, 32_767, -32_768, 1234], format(44_100, 1, 16, false, 6)))
        );
    }

    // REQ: DRM-1
    #[test]
    fn eight_and_24_bit_samples() {
        let s = wav(1, 1, 8_000, 8, &[0, 128, 255, 1, 127]);
        assert_eq!(
            run(&[&s], 64),
            Ok((vec![-32_768, 0, 32_512, -32_512, -256], format(8_000, 1, 8, false, 5)))
        );
        let data = [
            0x00, 0x00, 0x80, 0xFF, 0xFF, 0x7F, 0xFF, 0x34, 0x12, 0x00, 0xFF, 0xFF, 0x80, 0x00, 0x00,
        ];
        let s = wav(1, 1, 96_000, 24, &data);
        assert_eq!(
            run(&[&s], 64),
            Ok((vec![-32_768, 32_767, 4660, -1, 0], format(96_000, 1, 24, false, 5)))
        );
    }

    // REQ: DRM-1
    #[test]
    fn float_is_clipped() {
        let s = wav(
            3,
            1,
            48_000,
            32,
            &le_f32s(&[0.0, 0.5, -0.5, 1.0, -1.0, 2.0, -3.0, f32::NAN, 0.25]),
        );
        assert_eq!(
            run(&[&s], 64),
            Ok((
                vec![0, 16_383, -16_383, 32_767, -32_767, 32_767, -32_767, 0, 8191],
                format(48_000, 1, 32, true, 9)
            ))
        );
    }

    // REQ: DRM-1
    #[test]
    fn stereo_is_summed_at_minus_3_db() {
        let frames = [
            1000, 1000, 32_767, 32_767, -32_768, -32_768, 1000, -1000, -1, 0, 100, 0, 0, 23_170,
        ];
        let s = wav(1, 2, 44_100, 16, &le16s(&frames));
        assert_eq!(
            run(&[&s], 64),
            Ok((
                vec![1414, 32_767, -32_768, 0, -1, 70, 16_383],
                format(44_100, 2, 16, false, 7)
            ))
        );
        let s = wav(1, 2, 11_025, 8, &[255, 255, 128, 0]);
        assert_eq!(
            run(&[&s], 64),
            Ok((vec![32_767, -23_170], format(11_025, 2, 8, false, 2)))
        );
    }

    // REQ: DRM-1
    #[test]
    fn extensible_pcm_and_float() {
        let s = riff(&[
            chunk(b"fmt ", &fmt_ext(1, 2, 39_063, 16)),
            chunk(b"data", &le16s(&[1000, 1000])),
        ]);
        assert_eq!(run(&[&s], 64), Ok((vec![1414], format(39_063, 2, 16, false, 1))));

        let s = riff(&[
            chunk(b"fmt ", &fmt_ext(3, 1, 22_050, 32)),
            chunk(b"data", &le_f32s(&[0.5])),
        ]);
        assert_eq!(run(&[&s], 64), Ok((vec![16_383], format(22_050, 1, 32, true, 1))));

        let data = chunk(b"data", &[0; 4]);
        let s = riff(&[chunk(b"fmt ", &fmt_ext(2, 1, 44_100, 16)), data.clone()]);
        assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
        let s = riff(&[chunk(b"fmt ", &fmt_ext(1, 1, 44_100, 32)), data.clone()]);
        assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
        let mut body = fmt_ext(1, 1, 44_100, 16);
        body[39] = 0x70;
        let s = riff(&[chunk(b"fmt ", &body), data.clone()]);
        assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
        let mut body = fmt_ext(1, 1, 44_100, 16);
        body[26] = 1;
        let s = riff(&[chunk(b"fmt ", &body), data.clone()]);
        assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
        let body = fmt_ext(1, 1, 44_100, 16);
        let s = riff(&[chunk(b"fmt ", &body[..39]), data]);
        assert_eq!(run(&[&s], 64), Err(WavError::BadFmt));
    }

    // REQ: DRM-1
    #[test]
    fn other_chunks_are_skipped_and_padded() {
        let mut f19 = fmt(1, 1, 44_100, 16);
        f19.extend_from_slice(&[1, 0, 7]);
        let mut data = le16s(&[5, -5]);
        data.push(0x77);
        let s = riff(&[
            chunk(b"LIST", b"abc"),
            chunk(b"fmt ", &f19),
            chunk(b"fact", &[2, 0, 0, 0]),
            chunk(b"junk", b""),
            chunk(b"PAD ", b"z"),
            chunk(b"data", &data),
            chunk(b"LIST", b"xyz"),
        ]);
        assert_eq!(s.len(), 108);
        assert_eq!(run(&[&s], 64), Ok((vec![5, -5], format(44_100, 1, 16, false, 2))));

        let mut f50 = fmt(1, 1, 44_100, 16);
        f50.extend_from_slice(&[0xFF; 34]);
        let s = riff(&[chunk(b"fmt ", &f50), chunk(b"data", &le16s(&[9]))]);
        assert_eq!(run(&[&s], 64), Ok((vec![9], format(44_100, 1, 16, false, 1))));
    }

    // REQ: DRM-1
    #[test]
    fn unsupported_formats_are_errors() {
        for (tag, channels, rate, bits) in [
            (2u16, 1, 44_100u32, 16u16),
            (1, 1, 44_100, 32),
            (3, 1, 44_100, 64),
            (3, 1, 44_100, 16),
            (1, 1, 44_100, 12),
            (1, 3, 44_100, 16),
            (1, 0, 44_100, 16),
            (1, 1, 7_999, 16),
            (1, 1, 96_001, 16),
        ] {
            let s = wav(tag, channels, rate, bits, &[0; 8]);
            assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
        }
        for (rate, channels, n) in [(8_000u32, 1u16, 4u32), (96_000, 1, 4), (39_063, 2, 2)] {
            let s = wav(1, channels, rate, 16, &[0; 8]);
            assert_eq!(
                run(&[&s], 64),
                Ok((vec![0; n as usize], format(rate, channels, 16, false, n)))
            );
        }
        let s = wav(1, 3, 44_100, 16, &[0; 8]);
        let mut r = WavReader::new();
        let mut out = [0i16; 4];
        assert_eq!(
            r.feed(&s[..35], &mut out),
            Ok(Progress {
                consumed: 35,
                written: 0
            })
        );
        assert_eq!(r.feed(&s[35..36], &mut out), Err(WavError::Unsupported));
        assert_eq!(r.feed(&s[36..], &mut out), Err(WavError::Unsupported));
        assert_eq!(r.finish(), Err(WavError::Unsupported));
        assert_eq!(r.format(), None);
    }

    // REQ: DRM-1
    #[test]
    fn not_a_wav_and_missing_fmt() {
        let good = wav(1, 1, 44_100, 16, &[0; 4]);
        let mut s = good.clone();
        s[3] = b'X';
        assert_eq!(run(&[&s], 64), Err(WavError::NotWav));
        let mut s = good.clone();
        s[8..12].copy_from_slice(b"AVI ");
        assert_eq!(run(&[&s], 64), Err(WavError::NotWav));
        let mut r = WavReader::new();
        assert_eq!(
            r.feed(&s[..11], &mut []),
            Ok(Progress {
                consumed: 11,
                written: 0
            })
        );
        assert_eq!(r.feed(&s[11..], &mut []), Err(WavError::NotWav));

        let s = riff(&[chunk(b"data", &[0; 4]), chunk(b"fmt ", &fmt(1, 1, 44_100, 16))]);
        assert_eq!(run(&[&s], 64), Err(WavError::NoFmt));
        let f = fmt(1, 1, 44_100, 16);
        let s = riff(&[chunk(b"fmt ", &f[..14]), chunk(b"data", &[0; 4])]);
        assert_eq!(run(&[&s], 64), Err(WavError::BadFmt));
        assert_eq!(run(&[], 64), Err(WavError::Truncated));
        assert_eq!(run(&[&riff(&[])], 64), Err(WavError::Truncated));
        let s = riff(&[chunk(b"fmt ", &fmt(1, 1, 44_100, 16))]);
        assert_eq!(run(&[&s], 64), Err(WavError::Truncated));
    }

    // REQ: DRM-1
    #[test]
    fn cut_files_are_truncated() {
        let s = wav(1, 1, 44_100, 16, &le16s(&[1, 2, 3, 4]));
        assert_eq!(s.len(), 52);
        for k in 0..=52_usize {
            let mut r = WavReader::new();
            let mut out = [0i16; 8];
            let n = k.saturating_sub(44) / 2;
            assert_eq!(
                r.feed(&s[..k], &mut out),
                Ok(Progress {
                    consumed: k,
                    written: n
                })
            );
            assert_eq!(&out[..n], &[1, 2, 3, 4][..n]);
            assert_eq!(r.finish(), if k == 52 { Ok(()) } else { Err(WavError::Truncated) });
        }
    }

    // REQ: DRM-1
    #[test]
    fn data_sizes_zero_and_unknown() {
        let s = riff(&[
            chunk(b"fmt ", &fmt(1, 1, 44_100, 16)),
            chunk(b"data", b""),
            chunk(b"LIST", b"abcd"),
        ]);
        assert_eq!(run(&[&s], 64), Ok((vec![], format(44_100, 1, 16, false, 0))));

        let mut s = riff(&[chunk(b"fmt ", &fmt(1, 1, 44_100, 16))]);
        s.extend_from_slice(b"data");
        s.extend_from_slice(&[0xFF; 4]);
        s.extend_from_slice(&[0; 4]);
        assert_eq!(run(&[&s], 64), Err(WavError::Unsupported));
    }

    // REQ: DRM-1
    #[test]
    fn every_split_gives_the_same_samples() {
        let data = [
            0x00, 0xE8, 0x03, 0x00, 0xE8, 0x03, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0x7F, 0x00, 0x18, 0xFC, 0x00, 0x00, 0x00,
            0x55,
        ];
        let s = riff(&[
            chunk(b"LIST", b"abc"),
            chunk(b"fmt ", &fmt(1, 2, 44_100, 24)),
            chunk(b"data", &data),
            chunk(b"LIST", b"xyz"),
        ]);
        assert_eq!(s.len(), 88);
        let want = Ok((vec![1414, 32_767, -708], format(44_100, 2, 24, false, 3)));
        for k in 0..=88 {
            for out_len in [1, 3, 64] {
                assert_eq!(run(&[&s[..k], &s[k..]], out_len), want);
            }
        }
        let parts: Vec<&[u8]> = s.chunks(1).collect();
        assert_eq!(run(&parts, 1), want);
    }

    // REQ: DRM-1
    #[test]
    fn a_full_out_stops_at_the_samples() {
        let s = wav(1, 1, 44_100, 16, &le16s(&[7, 8, 9]));
        assert_eq!(s.len(), 50);
        let mut r = WavReader::new();
        let mut out = [0i16; 4];
        assert_eq!(
            r.feed(&s[..43], &mut out[..0]),
            Ok(Progress {
                consumed: 43,
                written: 0
            })
        );
        assert_eq!(r.format(), None);
        assert_eq!(
            r.feed(&s[43..], &mut out[..0]),
            Ok(Progress {
                consumed: 1,
                written: 0
            })
        );
        assert_eq!(r.format(), format(44_100, 1, 16, false, 3));
        assert_eq!(
            r.feed(&s[44..], &mut out[..2]),
            Ok(Progress {
                consumed: 4,
                written: 2
            })
        );
        assert_eq!(&out[..2], &[7, 8]);
        assert_eq!(
            r.feed(&s[48..49], &mut out),
            Ok(Progress {
                consumed: 1,
                written: 0
            })
        );
        assert_eq!(r.finish(), Err(WavError::Truncated));
        assert_eq!(
            r.feed(&s[49..], &mut out),
            Ok(Progress {
                consumed: 1,
                written: 1
            })
        );
        assert_eq!(out[0], 9);
        assert_eq!(r.finish(), Ok(()));
        assert_eq!(
            r.feed(b"more", &mut out[..0]),
            Ok(Progress {
                consumed: 4,
                written: 0
            })
        );
        assert_eq!(r.finish(), Ok(()));
    }
}

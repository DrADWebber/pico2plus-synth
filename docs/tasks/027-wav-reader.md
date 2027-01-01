## Task 027: Streaming WAV reader  (PLAN M8.28, REQ DRM-1)

### Goal
The first piece of the drum machine's sample kits: in `synth-core` (no_std, no heap), a **streaming** reader for WAV
files. The board unpacks each drum sample from a zip on the card a piece at a time; this reader takes those pieces (of
any size, down to one byte), checks the header and gives the samples as mono `i16`, ready for the kit's SoundFont
image (a later task). **All the code is given below; your work is the tests**, and a script plants 25 small bugs in
the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 027` in your copy of the tree.

### Read first
- SPEC §16.5 "WAVs and the kit image", only its first bullet (**WAV reader**).
- `crates/synth-core/src/kit/mod.rs` (the module you add one line to).
- Nothing else.

### Files
- Create: `crates/synth-core/src/kit/wav.rs` (the code below, then your tests at its end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/kit/mod.rs`: add the line `pub mod wav;` (followed by an empty line) directly after
  the file's `//!` comment lines and the empty line after them, before `/// The number of roles`. Leave every other
  line as it is; other `pub mod` lines may already be there (then put `wav` in alphabetical order among them).
- Your report: `docs/tasks/027-wav-reader-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/027-wav.tsv`.

### The file (what the reader understands)
All numbers are little-endian. A WAV is `RIFF`, a 4-byte size, `WAVE`, then chunks one after another:

| Bytes | What |
|---|---|
| 4 | chunk id (`fmt `, `data`, or anything else: `LIST`, `fact`, `junk`, … are skipped) |
| 4 | chunk size S (u32), not counting these 8 bytes |
| S | chunk body |
| 0 or 1 | **a pad byte (0) when S is odd**, not counted in S |

The `fmt ` body (16 bytes, or more):

| Offset | Size | What |
|---|---|---|
| 0 | 2 | format: 1 = PCM, 3 = IEEE float, 0xFFFE = `WAVE_FORMAT_EXTENSIBLE` |
| 2 | 2 | channels (1 or 2) |
| 4 | 4 | sample rate (Hz) |
| 8 | 4 | bytes per second (ignored) |
| 12 | 2 | bytes per frame (ignored: the reader uses channels × bits / 8) |
| 14 | 2 | bits per sample: PCM 8 (unsigned, 128 = silence), 16, 24; float 32 |
| 16 | 2 | (extensible only, as do the rest) size of the extension, 22 |
| 18 | 2 | valid bits (ignored) |
| 20 | 4 | channel mask (ignored) |
| 24 | 16 | sub-format GUID: 2 bytes format (1 or 3) then the 14 bytes `00 00 00 00 10 00 80 00 00 AA 00 38 9B 71` |

The `data` body is the frames: each frame holds one sample per channel (left first), each sample `bits / 8` bytes.

### Behaviour (what the given code does; your tests check it)
1. `WavReader::new()` reads one file. `feed(input, out)` returns `Ok(Progress { consumed, written })`: samples go
   to the start of `out`. It stops when the input is used up, or **at a byte of the `data` chunk when `out` is full**.
   Header bytes and skipped chunks are consumed even when `out` is full (so with an empty `out` it reads up to the
   first byte of the samples and stops there). A byte that doesn't complete a frame is consumed without writing.
2. Accepted: format 1 with 8, 16 or 24 bits; format 3 with 32 bits; channels 1 or 2; rate `MIN_RATE` (8,000) to
   `MAX_RATE` (96,000) inclusive; format 0xFFFE when its body is at least 40 bytes and its GUID's last 14 bytes are
   the ones in the table, with the format taken from the GUID's first 2 bytes (then the same rules). Anything else
   is `WavError::Unsupported`, returned by the `feed` that reads the **last kept byte of the `fmt ` chunk**.
3. Errors: not `RIFF`…`WAVE` → `NotWav` (from the `feed` that reads byte 12); a `fmt ` chunk with S < 16, or an
   extensible one with S < 40 → `BadFmt`; a `data` chunk before any `fmt ` → `NoFmt`; a `data` size of 0xFFFFFFFF
   (a "streamed" WAV of unknown length) → `Unsupported`. **After an error every `feed` returns that error** (and
   consumes nothing), and so does `finish`.
4. Chunks other than `fmt ` and `data` are skipped, with their pad byte. A `fmt ` longer than 40 bytes: its first
   40 are read, the rest (and the pad) skipped. Only the first `data` chunk is read: **everything after it is
   consumed and ignored** (also with a full `out`).
5. `format()` is `None` until the `data` chunk's 8-byte header has been read, then `Some(WavFormat { rate, channels,
   bits, float, frames })` with `frames = S / (channels × bits / 8)`. A part frame at the end of `data` is
   consumed and dropped. A `data` size of 0 is a valid empty file (0 frames, `finish` is `Ok`).
6. `finish()` is `Ok(())` when the whole `data` chunk has been read; `Err(WavError::Truncated)` when the input
   ended before that (anywhere: in the header, before `data`, or in the samples).
7. Samples: 16-bit as they are; 8-bit `(x − 128) · 256`; 24-bit its top two bytes (the low byte dropped, no
   rounding); float clipped to ±1, times 32767, cut towards zero (`as i16`; NaN gives 0).
8. Stereo: both channels as in 7, then `((L + R) · HALF_POWER) >> 15` (HALF_POWER = 23170, so 0.7071 per side, −3 dB;
   `>>` rounds towards minus infinity), clamped to −32768..=32767.

### The code (use it as given: `dev/mutations/027-wav.tsv` finds its lines by their exact text)
Copy each block into its file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/kit/wav.rs` (then your `mod tests` after it)

```rust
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
        let Some(fmt) = self.fmt else {
            return 0;
        };
        let bytes = usize::from(fmt.bits / 8);
        let l = i32::from(sample(&self.buf, fmt.bits, fmt.float));
        if fmt.channels == 1 {
            return l as i16;
        }
        let r = i32::from(sample(self.buf.get(bytes..).unwrap_or(&[]), fmt.bits, fmt.float));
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
```

#### `crates/synth-core/src/kit/mod.rs`
After the `//!` lines and the empty line after them, add:

```rust
pub mod wav;

```

### Tests to add
Every test has `// REQ: DRM-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test with the helpers below; no files. Exact values everywhere: these are bytes and
integer samples, not measurements. Compare whole results with `assert_eq!` against the values given (`run(..)`
returns a `Result`, so write `assert_eq!(run(&[&s], 64), Ok((vec![...], format(...))))` or
`assert_eq!(run(&[&s], 64), Err(WavError::...))`).

**At the end of `wav.rs`, `#[cfg(test)] mod tests`**: start with these helpers, as given (the GUID is written out on
purpose, not taken from the code, so a wrong `GUID_TAIL` is caught):

```rust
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
```

`wav(tag, channels, rate, bits, data)` below means that helper; `fmt`, `fmt_ext`, `chunk`, `riff`, `le16s`, `le_f32s`
and `format` too.

1. `pcm16_mono_is_read_as_is`: `s = wav(1, 1, 44_100, 16, &le16s(&[0, 1, -1, 32_767, -32_768, 1234]))`;
   `s.len() == 56`; `run(&[&s], 64)` → `Ok((vec![0, 1, -1, 32_767, -32_768, 1234], format(44_100, 1, 16, false, 6)))`.
2. `eight_and_24_bit_samples`: `wav(1, 1, 8_000, 8, &[0, 128, 255, 1, 127])` → samples
   `[-32_768, 0, 32_512, -32_512, -256]`, `format(8_000, 1, 8, false, 5)`. Then `wav(1, 1, 96_000, 24, &data)` with
   `data = [0x00, 0x00, 0x80, 0xFF, 0xFF, 0x7F, 0xFF, 0x34, 0x12, 0x00, 0xFF, 0xFF, 0x80, 0x00, 0x00]` → samples
   `[-32_768, 32_767, 4660, -1, 0]`, `format(96_000, 1, 24, false, 5)`. (Both with `run(&[&s], 64)`.)
3. `float_is_clipped`: `wav(3, 1, 48_000, 32, &le_f32s(&[0.0, 0.5, -0.5, 1.0, -1.0, 2.0, -3.0, f32::NAN, 0.25]))`
   → samples `[0, 16_383, -16_383, 32_767, -32_767, 32_767, -32_767, 0, 8191]`, `format(48_000, 1, 32, true, 9)`.
4. `stereo_is_summed_at_minus_3_db`: `wav(1, 2, 44_100, 16, &le16s(&frames))` with frames (L, R) =
   (1000, 1000), (32_767, 32_767), (−32_768, −32_768), (1000, −1000), (−1, 0), (100, 0), (0, 23_170), written as one
   flat array of 14 values → samples `[1414, 32_767, -32_768, 0, -1, 70, 16_383]`, `format(44_100, 2, 16, false, 7)`.
   Then `wav(1, 2, 11_025, 8, &[255, 255, 128, 0])` → `[32_767, -23_170]`, `format(11_025, 2, 8, false, 2)`.
5. `extensible_pcm_and_float`, each with `run(&[&s], 64)`:
   - `riff(&[chunk(b"fmt ", &fmt_ext(1, 2, 39_063, 16)), chunk(b"data", &le16s(&[1000, 1000]))])` →
     `Ok((vec![1414], format(39_063, 2, 16, false, 1)))`;
   - `riff(&[chunk(b"fmt ", &fmt_ext(3, 1, 22_050, 32)), chunk(b"data", &le_f32s(&[0.5]))])` →
     `Ok((vec![16_383], format(22_050, 1, 32, true, 1)))`;
   - with `data = chunk(b"data", &[0; 4])` after the `fmt ` chunk: `fmt_ext(2, 1, 44_100, 16)` → `Err(Unsupported)`;
     `fmt_ext(1, 1, 44_100, 32)` → `Err(Unsupported)`; `fmt_ext(1, 1, 44_100, 16)` with byte `[39]` set to `0x70`
     → `Err(Unsupported)`; the same with byte `[26]` set to `1` → `Err(Unsupported)`; only the first 39 bytes of
     `fmt_ext(1, 1, 44_100, 16)` → `Err(BadFmt)`.
6. `other_chunks_are_skipped_and_padded`: `f19` = `fmt(1, 1, 44_100, 16)` followed by `[1, 0, 7]` (19 bytes, odd);
   `data` = `le16s(&[5, -5])` followed by `[0x77]` (a part frame);
   `s = riff(&[chunk(b"LIST", b"abc"), chunk(b"fmt ", &f19), chunk(b"fact", &[2, 0, 0, 0]), chunk(b"junk", b""),
   chunk(b"PAD ", b"z"), chunk(b"data", &data), chunk(b"LIST", b"xyz")])`: `s.len() == 108`, →
   `Ok((vec![5, -5], format(44_100, 1, 16, false, 2)))`. Then `f50` = `fmt(1, 1, 44_100, 16)` followed by 34 bytes
   `0xFF`, `riff(&[chunk(b"fmt ", &f50), chunk(b"data", &le16s(&[9]))])` → `Ok((vec![9], format(44_100, 1, 16, false, 1)))`.
7. `unsupported_formats_are_errors`: each `(tag, channels, rate, bits)` of `(2, 1, 44_100, 16)`,
   `(1, 1, 44_100, 32)`, `(3, 1, 44_100, 64)`, `(3, 1, 44_100, 16)`, `(1, 1, 44_100, 12)`, `(1, 3, 44_100, 16)`,
   `(1, 0, 44_100, 16)`, `(1, 1, 7_999, 16)`, `(1, 1, 96_001, 16)` as `wav(tag, channels, rate, bits, &[0; 8])` →
   `Err(Unsupported)`. Accepted, as `wav(1, channels, rate, 16, &[0; 8])` with (rate, channels) → n samples of 0:
   (8_000, 1) → 4, (96_000, 1) → 4, (39_063, 2) → 2, each `Ok((vec![0; n], format(rate, channels, 16, false, n)))`.
   Then, by hand, `s = wav(1, 3, 44_100, 16, &[0; 8])`, a new reader, `out = [0i16; 4]`: `feed(&s[..35], &mut out)`
   → `Ok(Progress { consumed: 35, written: 0 })`; `feed(&s[35..36], ..)` → `Err(Unsupported)`; `feed(&s[36..], ..)`
   → `Err(Unsupported)`; `finish()` → `Err(Unsupported)`; `format()` → `None`.
8. `not_a_wav_and_missing_fmt`: `good = wav(1, 1, 44_100, 16, &[0; 4])`. A copy with byte `[3]` set to `b'X'` →
   `Err(NotWav)`; a copy with bytes `[8..12]` set to `b"AVI "` → `Err(NotWav)`; with that second copy and a new
   reader: `feed(&s[..11], &mut [])` → `Ok(Progress { consumed: 11, written: 0 })`, then `feed(&s[11..], &mut [])` →
   `Err(NotWav)`. `riff(&[chunk(b"data", &[0; 4]), chunk(b"fmt ", &fmt(1, 1, 44_100, 16))])` → `Err(NoFmt)`;
   `riff(&[chunk(b"fmt ", &fmt(1, 1, 44_100, 16)[..14]), chunk(b"data", &[0; 4])])` → `Err(BadFmt)`;
   `run(&[], 64)` → `Err(Truncated)`; `riff(&[])` → `Err(Truncated)`; `riff(&[chunk(b"fmt ", &fmt(1, 1, 44_100, 16))])`
   → `Err(Truncated)`.
9. `cut_files_are_truncated`: `s = wav(1, 1, 44_100, 16, &le16s(&[1, 2, 3, 4]))`, `s.len() == 52`. For every `k` in
   `0..=52_usize`, a new reader and `out = [0i16; 8]`, with `n = k.saturating_sub(44) / 2`: `feed(&s[..k], &mut out)`
   → `Ok(Progress { consumed: k, written: n })`; `out[..n] == [1, 2, 3, 4][..n]`; `finish()` → `Ok(())` when
   `k == 52`, else `Err(Truncated)`.
10. `data_sizes_zero_and_unknown`: `riff(&[chunk(b"fmt ", &fmt(1, 1, 44_100, 16)), chunk(b"data", b""),
    chunk(b"LIST", b"abcd")])` → `Ok((vec![], format(44_100, 1, 16, false, 0)))`. Then `riff(&[chunk(b"fmt ",
    &fmt(1, 1, 44_100, 16))])` followed by `b"data"`, `[0xFF; 4]` and `[0; 4]` (one `concat()`) → `Err(Unsupported)`.
11. `every_split_gives_the_same_samples`: `data` = the 24-bit stereo frames (1000, 1000), (32_767, 32_767),
    (−1000, 0) as bytes `0x00, 0xE8, 0x03, 0x00, 0xE8, 0x03, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0x7F, 0x00, 0x18, 0xFC,
    0x00, 0x00, 0x00`, then one more byte `0x55` (a part frame); `s = riff(&[chunk(b"LIST", b"abc"), chunk(b"fmt ",
    &fmt(1, 2, 44_100, 24)), chunk(b"data", &data), chunk(b"LIST", b"xyz")])`, `s.len() == 88`. `want` =
    `Ok((vec![1414, 32_767, -708], format(44_100, 2, 24, false, 3)))`. For every `k` in `0..=88` and every `out_len`
    in `[1, 3, 64]`: `run(&[&s[..k], &s[k..]], out_len) == want`. Then the file one byte per part
    (`let parts: Vec<&[u8]> = s.chunks(1).collect();`) with `out_len` 1: `run(&parts, 1) == want`.
12. `a_full_out_stops_at_the_samples`: `s = wav(1, 1, 44_100, 16, &le16s(&[7, 8, 9]))`, `s.len() == 50`, a new reader,
    `out = [0i16; 4]`. In order:
    `feed(&s[..43], &mut out[..0])` → `{ consumed: 43, written: 0 }` and `format()` → `None`;
    `feed(&s[43..], &mut out[..0])` → `{ 1, 0 }` (the last header byte, then the samples wait) and `format()` →
    `format(44_100, 1, 16, false, 3)`;
    `feed(&s[44..], &mut out[..2])` → `{ 4, 2 }`, `out[..2] == [7, 8]`;
    `feed(&s[48..49], &mut out)` → `{ 1, 0 }` (half a sample) and `finish()` → `Err(Truncated)`;
    `feed(&s[49..], &mut out)` → `{ 1, 1 }`, `out[0] == 9`, `finish()` → `Ok(())`;
    `feed(b"more", &mut out[..0])` → `{ 4, 0 }` (after the data everything is consumed) and `finish()` → `Ok(())`.
    (Each `{ a, b }` is `Ok(Progress { consumed: a, written: b })`.)

### How you are checked
`dev/mutations/027-wav.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`kit::wav` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it as
often as you like: `dev/mutate.sh dev/mutations/027-wav.tsv 2>&1 | tail -29` (it takes a few minutes). A line
`SURVIVED` names a bug your tests miss: read that line of the `.tsv` (the text before and after), find which numbered
test above should notice it, and compare your test with the list (a value or an input is probably missing). If a
test fails on the given code, your expected value or input differs from the list above: re-read the item. Three
attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
Reading from the card or the zip, the kit image, resampling, other formats (ADPCM, 32-bit PCM, 64-bit float, more
than 2 channels), `smpl`/`cue ` loop points, `LIST`/`INFO` names, the RIFF size field (it is ignored). Don't tick
anything in PLAN.md: M8.28's first item also wants the rest of the milestone's pieces checked together.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 027` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/mod.rs crates/synth-core/src/kit/wav.rs
new-tests: 12
tests: pcm16_mono_is_read_as_is eight_and_24_bit_samples float_is_clipped stereo_is_summed_at_minus_3_db extensible_pcm_and_float other_chunks_are_skipped_and_padded unsupported_formats_are_errors not_a_wav_and_missing_fmt cut_files_are_truncated data_sizes_zero_and_unknown every_split_gives_the_same_samples a_full_out_stops_at_the_samples
expect: cargo test -q -p synth-core --lib kit::wav 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 12 passed; 0 failed
expect: dev/mutate.sh dev/mutations/027-wav.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A font too big for the PSRAM, cut down to what one MIDI file needs (PLAN M8.10). The font stays on the card;
//! this builds a small font image in memory that [`Font::parse`] reads as usual: a RIFF header, the font's whole
//! `pdta` list (presets, instruments, zones, sample headers: small), then a `smpl` chunk holding only the samples
//! the file's notes can reach (by program, key and velocity), packed one after another, with the sample headers
//! rewritten to their new places. Samples nothing reaches get empty headers (a zone on one is silent).
//!
//! Steps (the caller does the reading, so a board can give its other tasks a turn between pieces):
//! 1. [`Subset::begin`]: reads the font's RIFF chunk list through a [`Source`], copies the `pdta` list.
//! 2. [`Needs::from_smf`]: the programs, keys and velocities a MIDI file plays.
//! 3. [`Subset::plan`]: marks the samples, lays them out, rewrites their headers, writes the `smpl` header.
//! 4. [`Subset::copy`] for each sample: where to read it and where it goes; the caller copies the bytes.
//!
//! SF3 fonts (Ogg Vorbis samples, [`SAMPLE_VORBIS`]) work the same way: `plan` reads each needed stream's length
//! in frames from its last Ogg page (its granule position), and step 4 reads the stream and decodes it into the
//! image with [`decode_into`] through a [`Decoder`] the caller brings (host and board each have one), halved on the
//! way like the rest where it must be. The image is then a plain SF2.

use super::{Font, SAMPLE_VORBIS, Sf2Error, le16, le32};
use crate::NUM_PARTS;
use crate::dsp::fastmath::clamp;
use crate::generative::compose::{Composer, PART_DRUMS};
use crate::midi::smf::{Smf, SmfPlayer, factory_program};
use crate::seq::pattern::{ACCENT, MAX_STEPS, NO_INTERVAL, NO_NOTE, Pattern};

/// Reads the font file: `buf.len()` bytes from byte `at`. `false` on a read error or past the end.
pub trait Source {
    fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool;
}

/// Zero frames after each sample (the specification's 46: interpolation and loops read past the end).
pub const PAD_FRAMES: u32 = 46;

/// Decodes an SF3 sample: one whole Ogg Vorbis stream. The host and the board each implement it (the board with an
/// allocator over a PSRAM arena, at load time only).
pub trait Decoder {
    /// Decodes `ogg`, handing its frames (the first channel, 16-bit) to `out` in order, any number at a time.
    /// `false` if the stream can't be decoded (what was handed over before stays).
    fn decode(&mut self, ogg: &[u8], out: &mut dyn FnMut(&[i16])) -> bool;
}

/// How far back from a stream's end its last Ogg page header is looked for: an Ogg page is at most 65 307 bytes.
const LAST_PAGE_MAX: u32 = 65_307 + 27;

/// The frames in the Ogg stream of `len` bytes at `at`: the granule position of its last page. `buf` is scratch
/// (at least 32 bytes; a few KB saves reads). `None` if no page header is found.
fn ogg_frames<S: Source>(src: &mut S, at: u32, len: u32, buf: &mut [u8]) -> Option<u32> {
    let n = buf.len().min(len as usize) as u32;
    if n < 14 {
        return None;
    }
    let mut hi = len;
    loop {
        let lo = hi.saturating_sub(n);
        let piece = buf.get_mut(..(hi - lo) as usize)?;
        if !src.read_at(at + lo, piece) {
            return None;
        }
        // The last "OggS" with a whole granule position after it, version 0.
        let found = (0..piece.len().saturating_sub(13))
            .rev()
            .find(|&j| piece.get(j..j + 5) == Some(b"OggS\0"));
        if let Some(j) = found {
            let g = u64::from(le32(piece, j + 6)) | u64::from(le32(piece, j + 10)) << 32;
            return u32::try_from(g).ok();
        }
        if lo == 0 || len - lo >= LAST_PAGE_MAX {
            return None;
        }
        // Back, overlapping by a header's first 13 bytes.
        hi = lo + 13;
    }
}

/// What a MIDI file plays: per program (channels other than 10), the keys and velocities as 128-bit masks; on
/// channel 10, the drum kits (programs) and their keys and velocities.
#[derive(Clone, Debug)]
pub struct Needs {
    pub keys: [u128; 128],
    pub vels: [u128; 128],
    pub drum_kits: u128,
    pub drum_keys: u128,
    pub drum_vels: u128,
    /// Only bank 0's presets play (no bank select ever comes: the generator, PLAN M8.11), so the variation banks'
    /// presets for the same programs are left out.
    pub bank0: bool,
}

impl Needs {
    pub const NONE: Needs = Needs {
        keys: [0; 128],
        vels: [0; 128],
        drum_kits: 0,
        drum_keys: 0,
        drum_vels: 0,
        bank0: false,
    };

    /// Every program, key and velocity, every drum kit: the whole font (an SF3 decoded whole into the PSRAM, the
    /// built-in font of PLAN M10.7).
    pub const ALL: Needs = Needs {
        keys: [u128::MAX; 128],
        vels: [u128::MAX; 128],
        drum_kits: u128::MAX,
        drum_keys: u128::MAX,
        drum_vels: u128::MAX,
        bank0: false,
    };

    /// Adds a note: channel 0–15 (9: drums), the channel's program, key and velocity.
    pub fn note(&mut self, channel: u8, program: u8, key: u8, velocity: u8) {
        let (k, v) = (1u128 << (key & 127), 1u128 << (velocity & 127));
        if channel & 15 == 9 {
            self.drum_kits |= 1 << (program & 127);
            self.drum_keys |= k;
            self.drum_vels |= v;
        } else {
            let p = usize::from(program & 127);
            if let (Some(keys), Some(vels)) = (self.keys.get_mut(p), self.vels.get_mut(p)) {
                *keys |= k;
                *vels |= v;
            }
        }
    }

    /// Every note of a MIDI file, with the program each channel had when it played (0 until a program change).
    pub fn from_smf(&mut self, smf: Smf<'_>) {
        let mut player = SmfPlayer::new(smf);
        let mut program = [0u8; 16];
        while let Some((_, status, d1, d2)) = player.next_due(u64::MAX) {
            let c = usize::from(status & 15);
            match status & 0xF0 {
                0xC0 => program[c] = d1 & 127,
                0x90 if d2 > 0 => self.note(status & 15, program[c], d1, d2),
                _ => {}
            }
        }
    }
}

impl Needs {
    /// A generated bar's notes (PLAN M8.11, the generator through a big font): what the sequencer can play from
    /// `bar` (each step's note and its chord's notes, at each ratchet hit's velocity, as `Sequencer` works them out;
    /// steps that may play by probability count too), part `p` on its channel as the board sends it (the drums on
    /// 10). `loads` (from `Composer::next_bar`) changes the parts' programs first: `programs[p]` is part `p`'s GM
    /// program (`factory_program` of its patch), kept from bar to bar by the caller.
    pub fn bar(&mut self, bar: &Pattern, loads: &[Option<u8>; NUM_PARTS], programs: &mut [u8; NUM_PARTS]) {
        self.bar_with(bar, loads, programs, |_, index| factory_program(index));
    }

    /// [`Needs::bar`] with the programs a load gives from `program(part, patch index)` (a generated track's:
    /// `Composer::program`, its style's General MIDI lists, SPEC §13.15.1).
    pub fn bar_with(
        &mut self,
        bar: &Pattern,
        loads: &[Option<u8>; NUM_PARTS],
        programs: &mut [u8; NUM_PARTS],
        program: impl Fn(u8, u8) -> u8,
    ) {
        for (part, (prog, load)) in programs.iter_mut().zip(loads.iter()).enumerate() {
            if let Some(index) = *load {
                *prog = program(part as u8, index);
            }
        }
        for track in bar.tracks.iter().take(usize::from(bar.n_tracks)) {
            let part = track.part;
            let channel = if part == PART_DRUMS { 9 } else { part & 15 };
            let program = programs.get(usize::from(part)).copied().unwrap_or(0);
            let len = usize::from(track.len).min(MAX_STEPS);
            for step in track.steps.iter().take(len).filter(|s| !s.is_rest() && s.prob > 0) {
                let mut notes = [NO_NOTE; 4];
                notes[0] = step.note;
                let chord = usize::from(step.chord);
                if chord > 0
                    && let Some(c) = bar.chords.get(chord - 1)
                {
                    for (n, &iv) in notes.iter_mut().zip(c.iter()) {
                        if iv != NO_INTERVAL {
                            *n = (i16::from(step.note) + i16::from(iv)).clamp(0, 127) as u8;
                        }
                    }
                }
                let velocity = u16::from(step.velocity) + if step.flags & ACCENT != 0 { 20 } else { 0 };
                let hits = step.ratchet();
                for h in 0..hits {
                    let v = (velocity * (10 - h.min(9) as u16) / 10).clamp(1, 127) as u8;
                    for &note in notes.iter().filter(|&&n| n != NO_NOTE) {
                        self.note(channel, program, note, v);
                    }
                }
            }
        }
    }

    /// Everything a generated track plays (`c`, freshly made for it: it is run to its end), bar by bar into
    /// `scratch`; bank 0 only (`bank0`). On the board the caller runs [`Needs::bar`] itself, to give other tasks a turn between bars.
    pub fn from_composer(&mut self, c: &mut Composer, scratch: &mut Pattern) {
        self.bank0 = true;
        let mut loads = [None; NUM_PARTS];
        let mut programs = [0u8; NUM_PARTS];
        while c.next_bar(scratch, &mut loads) {
            self.bar_with(scratch, &loads, &mut programs, |p, i| c.program(p, i));
        }
    }

    /// Widens each program's keys and velocities to the span between its lowest and highest, and the drums'
    /// velocities likewise (their keys are separate instruments): room for notes a live change (energy) may add.
    pub fn widen(&mut self) {
        let span = |m: u128| {
            if m == 0 {
                0
            } else {
                let (lo, hi) = (m.trailing_zeros(), 127 - m.leading_zeros());
                (u128::MAX >> (127 - (hi - lo))) << lo
            }
        };
        for (k, v) in self.keys.iter_mut().zip(self.vels.iter_mut()) {
            *k = span(*k);
            *v = span(*v);
        }
        self.drum_vels = span(self.drum_vels);
    }
}

/// Where one needed sample is read from (bytes into the font file) and goes to (bytes into the image), and its
/// length in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleCopy {
    pub from: u32,
    pub to: usize,
    pub len: usize,
    /// Halve it on the way ([`Halver`]): `len / 2` bytes (rounded up to whole frames) land at `to`.
    pub halve: bool,
    /// An SF3 sample: `from` and `len` are its Ogg Vorbis stream's bytes; decode it with [`decode_into`].
    pub vorbis: bool,
    /// The sample's frames before halving (for an SF3 sample, as many as `plan` found in its stream).
    pub frames: u32,
}

/// Decodes SF3 sample `c` (`ogg`: the `c.len` bytes read from `c.from`) into the image `out` where `copy` says,
/// halved if it says so, its padding zero. Frames past what `plan` found are dropped, missing ones are zero.
pub fn decode_into<D: Decoder + ?Sized>(
    dec: &mut D,
    ogg: &[u8],
    c: &SampleCopy,
    out: &mut [u8],
) -> Result<(), Sf2Error> {
    let mut w = SampleWriter::new(c, out)?;
    let ok = dec.decode(ogg, &mut |xs: &[i16]| w.push(out, xs));
    w.finish(out);
    if ok { Ok(()) } else { Err(Sf2Error::Decode) }
}

/// Puts a decoded SF3 sample's frames into the image where `copy` says, halving them if it says so, as they come:
/// what [`decode_into`] does, for a caller that runs the decoder in a loop of its own (the board gives its other
/// tasks a turn between pieces). Frames past what `plan` found are dropped, missing ones are zero.
pub struct SampleWriter {
    /// The sample's bytes in the image, and how many of them are written.
    to: usize,
    bytes: usize,
    written: usize,
    /// Source frames: how many `plan` found, and how many came.
    frames: usize,
    taken: usize,
    halver: Option<Halver>,
}

impl SampleWriter {
    /// Clears the sample's place in `out` and its padding. `TooBig` if that isn't inside `out`.
    pub fn new(c: &SampleCopy, out: &mut [u8]) -> Result<SampleWriter, Sf2Error> {
        let frames = c.frames as usize;
        let out_frames = if c.halve { frames.div_ceil(2) } else { frames };
        out.get_mut(c.to..c.to + 2 * (out_frames + PAD_FRAMES as usize))
            .ok_or(Sf2Error::TooBig)?
            .fill(0);
        Ok(SampleWriter {
            to: c.to,
            bytes: 2 * out_frames,
            written: 0,
            frames,
            taken: 0,
            halver: c.halve.then(Halver::new),
        })
    }

    fn put(&mut self, out: &mut [u8], y: i16) {
        if self.written + 2 <= self.bytes
            && let Some(d) = out.get_mut(self.to + self.written..self.to + self.written + 2)
        {
            d.copy_from_slice(&y.to_le_bytes());
        }
        self.written += 2;
    }

    /// The next decoded frames.
    pub fn push(&mut self, out: &mut [u8], xs: &[i16]) {
        for &x in xs.iter().take(self.frames.saturating_sub(self.taken)) {
            self.taken += 1;
            match self.halver.as_mut().map(|h| h.push(x)) {
                None => self.put(out, x),
                Some(Some(y)) => self.put(out, y),
                Some(None) => {}
            }
        }
    }

    /// After the last frames: a halved sample's filter emptied (its missing frames as zeros).
    pub fn finish(mut self, out: &mut [u8]) {
        if let Some(mut h) = self.halver.take() {
            for _ in self.taken..self.frames + Halver::DELAY {
                if let Some(y) = h.push(0) {
                    self.put(out, y);
                }
            }
        }
    }
}

/// A whole sample halved at once (16-bit little-endian frames in, half as many, rounded up, out).
pub fn halve_into(src: &[u8], dst: &mut [u8]) {
    let mut h = Halver::new();
    let frames = src.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b));
    let mut o = 0;
    for x in frames.chain(core::iter::repeat_n(0, Halver::DELAY)) {
        if let Some(y) = h.push(x) {
            if let Some(d) = dst.get_mut(o..o + 2) {
                d.copy_from_slice(&y.to_le_bytes());
            }
            o += 2;
        }
    }
}

/// `plan`'s marks: the sample is halved, its original length was odd, it is an SF3 (Ogg Vorbis) sample.
const HALVED: u32 = 1 << 31;
const ODD: u32 = 1 << 30;
const VORBIS: u32 = 1 << 29;
/// While planning, a mark is 0 (left out), 1 (kept) or 2 (halved) in its low 2 bits, and an SF3 sample's frames
/// above them.
const STATE: u32 = 3;

/// The half-band low-pass (31 taps, Kaiser β 7: −0.3 dB at 0.2, −6 dB at 0.25, −73 dB at 0.35 of the old rate)
/// before dropping every other frame: its non-zero taps either side of the centre (odd offsets 1, 3 … 15).
const HALF_BAND: [f32; 8] = [
    0.313_737_5,
    -0.093_090_5,
    0.043_989,
    -0.021_591_9,
    0.009_804_1,
    -0.003_772_5,
    0.001_064_5,
    -0.000_125_9,
];
const HALF_CENTRE: f32 = 0.499_971_5;

/// Halves a sample's rate as its frames stream in (a board reads the card a piece at a time). Output frame `m` is
/// the filter centred on input frame `2m`; push the frames, then [`Halver::DELAY`] zeros, taking every output.
pub struct Halver {
    hist: [f32; 32],
    n: usize,
}

impl Default for Halver {
    fn default() -> Self {
        Self::new()
    }
}

impl Halver {
    /// Frames the output lags the input by.
    pub const DELAY: usize = 15;

    pub const fn new() -> Self {
        Halver { hist: [0.0; 32], n: 0 }
    }

    /// One input frame; an output frame every other call once the filter is full.
    pub fn push(&mut self, x: i16) -> Option<i16> {
        self.hist[self.n & 31] = f32::from(x);
        let i = self.n;
        self.n += 1;
        if i < Self::DELAY || !(i - Self::DELAY).is_multiple_of(2) {
            return None;
        }
        // Centred on frame c = i − 15 (earlier frames before the start count as 0).
        let c = i - Self::DELAY;
        let at = |k: usize| if k <= i { self.hist[k & 31] } else { 0.0 };
        let mut y = HALF_CENTRE * at(c);
        for (j, &h) in HALF_BAND.iter().enumerate() {
            let off = 2 * j + 1;
            let before = if c >= off { at(c - off) } else { 0.0 };
            y += h * (before + at(c + off));
        }
        Some(libm::roundf(clamp(y, -32_768.0, 32_767.0)) as i16)
    }
}

/// A font image being built.
#[derive(Clone, Copy, Debug)]
pub struct Subset {
    /// Image bytes so far (after `plan`: all of it, once the samples are copied).
    len: usize,
    /// The sample data's start in the font file.
    src_smpl: u32,
    /// The `smpl` data's start in the image.
    smpl_at: usize,
    /// The sample headers' start in the image, and how many there are (with the terminal one).
    shdr_at: usize,
    samples: usize,
    /// After `plan`: samples kept and their bytes.
    pub kept: usize,
    pub sample_bytes: usize,
    /// After `plan`: samples halved to fit.
    pub halved: usize,
}

fn put32(out: &mut [u8], at: usize, v: u32) {
    if let Some(d) = out.get_mut(at..at + 4) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}

fn put(out: &mut [u8], at: usize, bytes: &[u8]) -> Result<(), Sf2Error> {
    out.get_mut(at..at + bytes.len())
        .ok_or(Sf2Error::TooBig)?
        .copy_from_slice(bytes);
    Ok(())
}

impl Subset {
    /// Reads the font's chunk list and copies its `pdta` list into `out`, after a RIFF header and a minimal `INFO`;
    /// an empty `smpl` (2 bytes) follows for now, so the image already parses.
    pub fn begin<S: Source>(src: &mut S, out: &mut [u8]) -> Result<Subset, Sf2Error> {
        let mut head = [0u8; 12];
        if !src.read_at(0, &mut head) || &head[..4] != b"RIFF" || &head[8..12] != b"sfbk" {
            return Err(Sf2Error::NotSf2);
        }
        let end = 8 + le32(&head, 4);
        // RIFF sfbk, LIST INFO { ifil 2.01 }.
        put(out, 0, b"RIFF\0\0\0\0sfbkLIST\x10\0\0\0INFOifil\x04\0\0\0\x02\0\x01\0")?;
        let mut len = 36;
        let (mut src_smpl, mut found_pdta) = (None, false);
        let mut at = 12u32;
        while at + 12 <= end {
            if !src.read_at(at, &mut head) {
                return Err(Sf2Error::NotSf2);
            }
            let size = le32(&head, 4);
            if &head[..4] == b"LIST" && &head[8..12] == b"sdta" {
                // Its sub-chunks: find `smpl`.
                let mut c = at + 12;
                let mut sub = [0u8; 8];
                while c + 8 <= at + 8 + size {
                    if !src.read_at(c, &mut sub) {
                        return Err(Sf2Error::NotSf2);
                    }
                    let n = le32(&sub, 4);
                    if &sub[..4] == b"smpl" {
                        src_smpl = Some(c + 8);
                    }
                    c += 8 + n + (n & 1);
                }
            } else if &head[..4] == b"LIST" && &head[8..12] == b"pdta" {
                let total = 8 + size as usize;
                let dst = out.get_mut(len..len + total).ok_or(Sf2Error::TooBig)?;
                if !src.read_at(at, dst) {
                    return Err(Sf2Error::NotSf2);
                }
                len += total + (total & 1);
                found_pdta = true;
            }
            at += 8 + size + (size & 1);
        }
        let (Some(src_smpl), true) = (src_smpl, found_pdta) else {
            return Err(Sf2Error::NotSf2);
        };
        let mut s = Subset {
            len,
            src_smpl,
            smpl_at: 0,
            shdr_at: 0,
            samples: 0,
            kept: 0,
            sample_bytes: 0,
            halved: 0,
        };
        s.write_sdta(out, 2)?;
        let font = Font::parse(out.get(..s.len).unwrap_or(&[]))?;
        s.shdr_at = font.shdr.at;
        s.samples = font.shdr.len / 46;
        Ok(s)
    }

    /// The `sdta` list with a `smpl` chunk of `bytes` (contents not written), after the `pdta`; sets the image size.
    fn write_sdta(&mut self, out: &mut [u8], bytes: usize) -> Result<(), Sf2Error> {
        let at = if self.smpl_at == 0 { self.len } else { self.smpl_at - 20 };
        put(out, at, b"LIST\0\0\0\0sdtasmpl\0\0\0\0")?;
        put32(out, at + 4, (12 + bytes) as u32);
        put32(out, at + 16, bytes as u32);
        self.smpl_at = at + 20;
        self.len = self.smpl_at + bytes;
        if out.len() < self.len {
            return Err(Sf2Error::TooBig);
        }
        put32(out, 4, (self.len - 8) as u32);
        Ok(())
    }

    /// The image's bytes so far.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Marks the samples `needs` can reach (`mark` has room for a flag per sample header: `samples()`), lays them
    /// out one after another (each with `PAD_FRAMES` zero frames after it), rewrites the sample headers and writes
    /// the `smpl` header. Fails with `TooBig` if they don't fit in `out`; then nothing is rewritten. Afterwards
    /// `mark[i]` is sample `i`'s original start (in frames; an SF3 sample's in bytes) plus 1, or 0 for a sample
    /// left out.
    ///
    /// An SF3 sample's length in frames is read from the end of its stream in the font (`src`, with `scratch` to
    /// read into: a few KB); fails with `Decode` if that can't be found. Its rewritten header is a plain 16-bit
    /// sample's, but for the stream's length in bytes in the last 4 bytes of its name (`copy` reads it there).
    pub fn plan<S: Source>(
        &mut self,
        src: &mut S,
        scratch: &mut [u8],
        out: &mut [u8],
        needs: &Needs,
        mark: &mut [u32],
    ) -> Result<(), Sf2Error> {
        self.mark_needed(out, needs, mark)?;
        for i in 0..self.samples.saturating_sub(1) {
            self.stream_frames(src, scratch, out, mark, i)?;
        }
        self.layout(out, mark)
    }

    /// [`Subset::plan`]'s first step: marks the samples `needs` reaches (`mark[i]` 1, else 0).
    pub fn mark_needed(&self, out: &[u8], needs: &Needs, mark: &mut [u32]) -> Result<(), Sf2Error> {
        let n = self.samples.saturating_sub(1);
        let mark = mark.get_mut(..n).ok_or(Sf2Error::TooBig)?;
        mark.fill(0);
        let font = Font::parse(out.get(..self.len).unwrap_or(&[]))?;
        let reach = |p: usize, keys: u128, vels: u128, mark: &mut [u32]| {
            font.reach(p, keys, vels, |i| {
                if let Some(m) = mark.get_mut(i) {
                    *m = 1;
                }
            });
        };
        for prog in 0..128u8 {
            let (keys, vels) = (needs.keys[usize::from(prog)], needs.vels[usize::from(prog)]);
            if keys == 0 {
                continue;
            }
            // Every bank's preset for the program (a bank select picks among them), or bank 0's only; none: the
            // synth's fallback, preset 0 of bank 0.
            let mut any = false;
            let bank_ok = |b: u16| if needs.bank0 { b == 0 } else { b < 128 };
            for p in
                (0..font.presets()).filter(|&i| matches!(font.preset_info(i), (_, pr, b) if pr == prog && bank_ok(b)))
            {
                reach(p, keys, vels, mark);
                any = true;
            }
            if !any && let Some(p) = font.preset(0, prog) {
                reach(p, keys, vels, mark);
            }
        }
        if needs.drum_keys != 0 {
            for kit in (0..128u8).filter(|&k| needs.drum_kits & (1 << k) != 0) {
                if let Some(p) = font.preset(128, kit) {
                    reach(p, needs.drum_keys, needs.drum_vels, mark);
                }
            }
        }
        Ok(())
    }

    /// [`Subset::plan`]'s second step, for each sample `i` in turn (a board gives other tasks a turn between): an
    /// SF3 sample that is marked gets its length in frames, read from the end of its stream. Nothing for the rest.
    pub fn stream_frames<S: Source>(
        &self,
        src: &mut S,
        scratch: &mut [u8],
        out: &[u8],
        mark: &mut [u32],
        i: usize,
    ) -> Result<(), Sf2Error> {
        let h = self.shdr_at + 46 * i;
        let Some(m) = mark.get_mut(i) else {
            return Ok(());
        };
        if *m & STATE == 1 && *m >> 2 == 0 && le16(out, h + 44) & SAMPLE_VORBIS != 0 {
            let (start, end) = (le32(out, h + 20), le32(out, h + 24));
            let frames = ogg_frames(src, self.src_smpl + start, end.saturating_sub(start), scratch)
                .filter(|&f| f < 1 << 28)
                .ok_or(Sf2Error::Decode)?;
            *m |= frames << 2;
        }
        Ok(())
    }

    /// [`Subset::plan`]'s last step: lays the marked samples out (halving the longest until they fit), rewrites
    /// their headers and writes the `smpl` header.
    pub fn layout(&mut self, out: &mut [u8], mark: &mut [u32]) -> Result<(), Sf2Error> {
        let n = self.samples.saturating_sub(1);
        let mark = mark.get_mut(..n).ok_or(Sf2Error::TooBig)?;
        let shdr_at = self.shdr_at;
        let header = |i: usize| shdr_at + 46 * i;
        let vorbis = |d: &[u8], i: usize| le16(d, header(i) + 44) & SAMPLE_VORBIS != 0;
        // SF3 samples: their frames, from their streams' ends, are in the marks (`stream_frames`) until the headers
        // are rewritten. One without (`stream_frames` not run) can't be laid out.
        if mark
            .iter()
            .enumerate()
            .any(|(i, &m)| m & STATE != 0 && vorbis(out, i) && m >> 2 == 0)
        {
            return Err(Sf2Error::Decode);
        }
        // Lay them out: each needed sample's frames (halved where marked 2), then the padding.
        let frames_of = |d: &[u8], i: usize, m: u32| {
            let len = if vorbis(d, i) {
                m >> 2
            } else {
                le32(d, header(i) + 24).saturating_sub(le32(d, header(i) + 20))
            };
            if m & STATE == 2 { len.div_ceil(2) } else { len }
        };
        let total = |d: &[u8], mark: &[u32]| {
            mark.iter()
                .enumerate()
                .filter(|(_, m)| **m & STATE != 0)
                .fold(0usize, |t, (i, &m)| t + 2 * (frames_of(d, i, m) + PAD_FRAMES) as usize)
        };
        let room = out.len().saturating_sub(self.smpl_at);
        // Too big: the longest samples at 32 kHz or more go to half their rate, one at a time, until it fits.
        let mut bytes = total(out, mark);
        while bytes > room {
            let pick = mark
                .iter()
                .enumerate()
                .filter(|&(i, &m)| m & STATE == 1 && Self::halvable(out, header(i)))
                .max_by_key(|&(i, &m)| frames_of(out, i, m))
                .map(|(i, m)| (i, *m));
            let Some((i, m)) = pick else {
                return Err(Sf2Error::TooBig);
            };
            let len = frames_of(out, i, m);
            if let Some(m) = mark.get_mut(i) {
                *m = (*m & !STATE) | 2;
            }
            bytes -= 2 * (len - len.div_ceil(2)) as usize;
        }
        let kept = mark.iter().filter(|&&m| m & STATE != 0).count();
        let halved = mark.iter().filter(|&&m| m & STATE == 2).count();
        self.write_sdta(out, bytes)?;
        let mut pos = 0u32;
        for (i, m) in mark.iter_mut().enumerate() {
            let h = header(i);
            let (mut start, mut end) = (le32(out, h + 20), le32(out, h + 24));
            let (mut ls, mut le, rate) = (le32(out, h + 28), le32(out, h + 32), le32(out, h + 36));
            // Every header's type becomes a plain sample's (an SF3 one is decoded or left out).
            let is_vorbis = vorbis(out, i);
            let kind = le16(out, h + 44) & !SAMPLE_VORBIS;
            if let Some(d) = out.get_mut(h + 44..h + 46) {
                d.copy_from_slice(&kind.to_le_bytes());
            }
            if *m & STATE == 0 {
                for k in 0..4 {
                    put32(out, h + 20 + 4 * k, 0);
                }
                continue;
            }
            let half = *m & STATE == 2;
            // An SF3 sample: its bytes' start goes in the mark, their length in the name; in frames it starts at
            // 0 and its loop is already counted from there.
            let from = if is_vorbis {
                put32(out, h + 16, end.saturating_sub(start));
                let bytes_at = start;
                (start, end) = (0, *m >> 2);
                (ls, le) = (ls.min(end), le.min(end));
                bytes_at | VORBIS
            } else {
                start
            };
            let len = end.saturating_sub(start);
            let new_len = if half { len.div_ceil(2) } else { len };
            let shift = |x: u32| {
                let r = x.saturating_sub(start).min(len);
                (if half { r / 2 } else { r }) + pos
            };
            put32(out, h + 20, pos);
            put32(out, h + 24, pos + new_len);
            put32(out, h + 28, shift(ls));
            put32(out, h + 32, shift(le));
            if half {
                put32(out, h + 36, rate / 2);
            }
            let half_bits = if half {
                HALVED | if len & 1 == 1 { ODD } else { 0 }
            } else {
                0
            };
            *m = (from + 1) | half_bits;
            pos += new_len + PAD_FRAMES;
        }
        self.halved = halved;
        self.kept = kept;
        self.sample_bytes = bytes;
        Ok(())
    }

    /// Sample headers (with the terminal one): the room `plan`'s `mark` needs, less one.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// Sample `i`'s copy after `plan` (`mark` as `plan` left it), or `None` if it was left out. The bytes after
    /// it (its padding) must be zero: the caller clears the image's sample data first, or after each copy.
    pub fn copy(&self, out: &[u8], mark: &[u32], i: usize) -> Option<SampleCopy> {
        // The terminal header (and anything after it) is never a sample, whatever `mark` holds there.
        if i + 1 >= self.samples {
            return None;
        }
        let m = *mark.get(i)?;
        if m == 0 {
            return None;
        }
        let h = self.shdr_at + 46 * i;
        let (start, end) = (le32(out, h + 20), le32(out, h + 24));
        let halve = m & HALVED != 0;
        let frames = end - start;
        let src_frames = if halve {
            2 * frames - u32::from(m & ODD != 0)
        } else {
            frames
        };
        let at = (m & !(HALVED | ODD | VORBIS)) - 1;
        let vorbis = m & VORBIS != 0;
        Some(SampleCopy {
            from: self.src_smpl + if vorbis { at } else { 2 * at },
            to: self.smpl_at + 2 * start as usize,
            len: if vorbis {
                le32(out, h + 16) as usize
            } else {
                2 * src_frames as usize
            },
            halve,
            vorbis,
            frames: src_frames,
        })
    }

    /// Where sample `i`'s data, as planned in `out`, already is in `other`: another image of the same font from the
    /// same preset data (the playing track's, PLAN M8.11), which kept that sample at the same rate (both halved or
    /// neither) and length. Its bytes there, to copy rather than read (or decode) again; `None` otherwise.
    pub fn reuse(&self, out: &[u8], other: &[u8], i: usize) -> Option<core::ops::Range<usize>> {
        if i + 1 >= self.samples || other.get(self.smpl_at - 8..self.smpl_at - 4) != Some(b"smpl") {
            return None;
        }
        let h = self.shdr_at + 46 * i;
        let field = |d: &[u8], k: usize| d.get(h + k..h + k + 4).map(|_| le32(d, h + k));
        let (start, end, rate) = (field(out, 20)?, field(out, 24)?, field(out, 36)?);
        let (o_start, o_end, o_rate) = (field(other, 20)?, field(other, 24)?, field(other, 36)?);
        if end <= start || o_end <= o_start || o_end - o_start != end - start || o_rate != rate {
            return None;
        }
        let from = self.smpl_at + 2 * o_start as usize;
        let to = from + 2 * (o_end - o_start) as usize;
        other.get(from..to).map(|_| from..to)
    }

    /// Whether the sample at header `h` may be halved: at 32 kHz or more, and its loop (if any) keeps its length
    /// exactly (even) or is long enough that half a frame is under 2 cents (2048 frames or more).
    fn halvable(d: &[u8], h: usize) -> bool {
        let (ls, le, rate) = (le32(d, h + 28), le32(d, h + 32), le32(d, h + 36));
        let looped = le > ls + 1;
        rate >= 32_000 && (!looped || (le - ls).is_multiple_of(2) || le - ls >= 2048)
    }

    /// The image's sample data (to clear before copying): its byte range.
    pub fn sample_range(&self) -> core::ops::Range<usize> {
        self.smpl_at..self.len
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestFont, build, build_sf3, range};
    use super::super::{MAX_ZONES, Zone, op};
    use super::*;

    impl Source for &[u8] {
        fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool {
            match self.get(at as usize..at as usize + buf.len()) {
                Some(d) => {
                    buf.copy_from_slice(d);
                    true
                }
                None => false,
            }
        }
    }

    /// A ramp of `n` frames starting at `v0` (each sample recognisable by its values).
    fn ramp(v0: i16, n: usize, root: u8) -> (Vec<i16>, u32, u32, u32, u8, i8) {
        (
            (0..n).map(|i| v0 + i as i16).collect(),
            2,
            n as u32 - 2,
            32_000,
            root,
            0,
        )
    }

    /// Program 0: low keys → sample 0, high keys → sample 1; program 5: sample 2; drum kit: key 36 → sample 3, key
    /// 38 → sample 4.
    fn font() -> Vec<u8> {
        build(&TestFont {
            samples: vec![
                ramp(1000, 200, 48),
                ramp(2000, 300, 72),
                ramp(3000, 100, 60),
                ramp(4000, 50, 36),
                ramp(5000, 60, 38),
            ],
            instruments: vec![
                (
                    vec![],
                    vec![
                        (vec![(op::KEY_RANGE as u16, range(0, 59))], 0),
                        (vec![(op::KEY_RANGE as u16, range(60, 127))], 1),
                    ],
                ),
                (vec![], vec![(vec![], 2)]),
                (
                    vec![],
                    vec![
                        (vec![(op::KEY_RANGE as u16, range(36, 36))], 3),
                        (vec![(op::KEY_RANGE as u16, range(38, 38))], 4),
                    ],
                ),
            ],
            presets: vec![
                ("Piano", 0, 0, vec![], vec![(vec![], 0)]),
                ("Five", 5, 0, vec![], vec![(vec![], 1)]),
                ("Kit", 0, 128, vec![], vec![(vec![], 2)]),
            ],
        })
    }

    /// Decodes [`fake_ogg`] streams, handing the frames over 7 at a time; `extra` frames more than it holds
    /// (negative: fewer), or fails if `fail`.
    struct FakeDecoder {
        extra: i32,
        fail: bool,
        streams: usize,
    }

    const FAKE: FakeDecoder = FakeDecoder {
        extra: 0,
        fail: false,
        streams: 0,
    };

    fn fake() -> FakeDecoder {
        FAKE
    }

    impl Decoder for FakeDecoder {
        fn decode(&mut self, ogg: &[u8], out: &mut dyn FnMut(&[i16])) -> bool {
            self.streams += 1;
            if self.fail || ogg.get(..4) != Some(b"OggS") {
                return false;
            }
            let mut x: Vec<i16> = ogg[27..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| i16::from_le_bytes(b))
                .collect();
            x.resize((x.len() as i32 + self.extra).max(0) as usize, 777);
            for piece in x.chunks(7) {
                out(piece);
            }
            true
        }
    }

    /// Builds the subset of `font` for `needs` into a fresh buffer, copying as a board would.
    fn subset(font: &[u8], needs: &Needs) -> (Vec<u8>, Subset) {
        subset_in(font, needs, 64 * 1024, &mut fake()).unwrap()
    }

    /// [`subset`] in `room` bytes, SF3 samples through `dec`.
    fn subset_in(
        font: &[u8],
        needs: &Needs,
        room: usize,
        dec: &mut FakeDecoder,
    ) -> Result<(Vec<u8>, Subset), Sf2Error> {
        let mut out = vec![0xAA; 64 * 1024];
        let mut src = font;
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        let mut mark = vec![0u32; s.samples()];
        s.plan(&mut src, &mut [0; 40], &mut out[..room], needs, &mut mark)?;
        out[s.sample_range()].fill(0);
        for i in 0..s.samples() {
            if let Some(c) = s.copy(&out, &mark, i) {
                let mut buf = vec![0u8; c.len];
                assert!(src.read_at(c.from, &mut buf));
                if c.vorbis {
                    decode_into(dec, &buf, &c, &mut out)?;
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

    /// The frames sample `i`'s header points at, in an image.
    fn frames(img: &[u8], i: usize) -> Vec<i16> {
        let f = Font::parse(img).unwrap();
        let h = f.sample_header(i, false).unwrap();
        let d = f.samples();
        (h.start..h.end)
            .map(|k| i16::from_le_bytes([d[2 * k as usize], d[2 * k as usize + 1]]))
            .collect()
    }

    // REQ: ENG-13
    #[test]
    fn only_the_samples_a_file_reaches_are_kept_with_their_headers_moved() {
        let f = font();
        let mut needs = Needs::NONE;
        needs.note(0, 0, 40, 100); // program 0, low key: sample 0
        needs.note(9, 0, 38, 90); // drums: sample 4
        let (img, s) = subset(&f, &needs);
        assert_eq!(s.kept, 2);
        assert_eq!(s.sample_bytes, 2 * (200 + 60 + 2 * PAD_FRAMES as usize));
        let font = Font::parse(&img).unwrap();
        assert_eq!(font.presets(), 3);
        // The kept samples' frames are the original ones, at their new places; loops moved with them.
        assert_eq!(frames(&img, 0), (1000..1200).collect::<Vec<i16>>());
        assert_eq!(frames(&img, 4), (5000..5060).collect::<Vec<i16>>());
        let h = font.sample_header(4, false).unwrap();
        assert_eq!((h.loop_start - h.start, h.loop_end - h.start), (2, 58));
        assert_eq!((h.pitch, h.rate), (38, 32_000));
        // The rest are empty.
        for i in [1, 2, 3] {
            assert!(frames(&img, i).is_empty(), "sample {i}");
        }
        // A note plays the same zones (and frames) as through the whole font.
        let whole = Font::parse(&f).unwrap();
        let mut a = [Zone {
            gens: [0; op::COUNT],
            sample: Default::default(),
        }; MAX_ZONES];
        let mut b = a;
        assert_eq!(font.zones(0, 40, 100, &mut a), whole.zones(0, 40, 100, &mut b));
        assert_eq!(a[0].gens, b[0].gens);
    }

    // REQ: ENG-13
    #[test]
    fn needs_come_from_a_midi_files_programs_keys_and_velocities() {
        // A type 0 file: program 5 on channel 1, a note; a drum hit; a note off and a zero-velocity note on.
        let body: Vec<u8> = vec![
            0, 0xC0, 5, 0, 0x90, 64, 80, 10, 0x99, 36, 120, 10, 0x80, 64, 0, 0, 0x90, 70, 0, 0, 0xFF, 0x2F, 0,
        ];
        let mut smf = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk".to_vec();
        smf.extend((body.len() as u32).to_be_bytes());
        smf.extend(body);
        let mut needs = Needs::NONE;
        needs.from_smf(Smf::parse(&smf).unwrap());
        assert_eq!(needs.keys[5], 1 << 64);
        assert_eq!(needs.vels[5], 1 << 80);
        assert_eq!(needs.keys[0], 0, "nothing on program 0 (velocity 0 is a note off)");
        assert_eq!(
            (needs.drum_kits, needs.drum_keys, needs.drum_vels),
            (1, 1 << 36, 1 << 120)
        );
        // Through the test font: program 5 keeps sample 2 only (both its bank's presets would count); the kick 3.
        let (img, s) = subset(&font(), &needs);
        assert_eq!(s.kept, 2);
        assert_eq!(frames(&img, 2), (3000..3100).collect::<Vec<i16>>());
        assert_eq!(frames(&img, 3), (4000..4050).collect::<Vec<i16>>());
    }

    // REQ: ENG-13
    #[test]
    fn a_subset_that_does_not_fit_is_refused() {
        let f = font();
        let mut needs = Needs::NONE;
        needs.note(0, 0, 40, 100);
        needs.note(0, 0, 80, 100);
        let mut src: &[u8] = &f;
        let mut out = vec![0u8; 64 * 1024];
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        let room = s.len() + 20 + 100; // the headers and 50 frames: not the 500 + padding needed
        let mut mark = vec![0u32; s.samples()];
        assert_eq!(
            s.plan(&mut &[0u8; 0][..], &mut [], &mut out[..room], &needs, &mut mark),
            Err(Sf2Error::TooBig)
        );
        assert!(Subset::begin(&mut &b"RIFF\0\0\0\0WAVE"[..], &mut out).is_err());
    }

    /// A sine of `hz` at `rate`, `n` frames, amplitude 10 000.
    fn sine(hz: f32, rate: f32, n: usize) -> Vec<u8> {
        (0..n)
            .flat_map(|i| ((10_000.0 * (core::f32::consts::TAU * hz * i as f32 / rate).sin()) as i16).to_le_bytes())
            .collect()
    }

    fn peak(b: &[u8]) -> f32 {
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|&c| f32::from(i16::from_le_bytes(c)).abs())
            .fold(0.0, f32::max)
    }

    // REQ: ENG-13
    #[test]
    fn halving_keeps_the_low_band_and_removes_what_would_alias() {
        let n = 4_410;
        let mut out = vec![0u8; n];
        // 1 kHz at 44.1 kHz: through at full level, half the frames (the middle away from the ends).
        halve_into(&sine(1_000.0, 44_100.0, n), &mut out);
        assert!(
            (peak(&out[400..n - 400]) / 10_000.0 - 1.0).abs() < 0.02,
            "{}",
            peak(&out)
        );
        // 15 kHz, above the new Nyquist (11 kHz): gone (it would alias to 7 kHz).
        halve_into(&sine(15_000.0, 44_100.0, n), &mut out);
        assert!(
            peak(&out[400..n - 400]) < 10_000.0 * 0.002,
            "{}",
            peak(&out[400..n - 400])
        );
        // Output frame m is centred on input frame 2m: a lone impulse at 40 lands at 20.
        let mut imp = vec![0u8; 200];
        imp[80..82].copy_from_slice(&20_000i16.to_le_bytes());
        let mut out = vec![0u8; 100];
        halve_into(&imp, &mut out);
        let at = |k: usize| i16::from_le_bytes([out[2 * k], out[2 * k + 1]]);
        assert!((0..50).all(|k| at(k).abs() <= at(20)), "peak at 20");
        assert!((f32::from(at(20)) / 10_000.0 - 1.0).abs() < 0.01);
    }

    // REQ: ENG-13
    #[test]
    fn a_song_too_big_halves_its_longest_samples_until_it_fits() {
        let f = font();
        let mut needs = Needs::NONE;
        needs.note(0, 0, 40, 100); // sample 0: 200 frames
        needs.note(0, 0, 80, 100); // sample 1: 300 frames
        let mut src: &[u8] = &f;
        let mut out = vec![0u8; 64 * 1024];
        let s0 = Subset::begin(&mut src, &mut out).unwrap();
        // Room for 200 + 150 frames and the padding: sample 1 (the longest) at half rate is enough.
        let room = s0.len() - 2 + 2 * (200 + 150 + 2 * PAD_FRAMES as usize);
        let mut s = s0;
        let mut mark = vec![0u32; s.samples()];
        s.plan(&mut &[0u8; 0][..], &mut [], &mut out[..room], &needs, &mut mark)
            .unwrap();
        assert_eq!((s.kept, s.halved), (2, 1));
        let font = Font::parse(&out[..s.len()]).unwrap();
        let (h0, h1) = (
            font.sample_header(0, false).unwrap(),
            font.sample_header(1, false).unwrap(),
        );
        assert_eq!((h0.end - h0.start, h0.rate), (200, 32_000));
        assert_eq!((h1.end - h1.start, h1.rate), (150, 16_000));
        assert_eq!((h1.loop_start - h1.start, h1.loop_end - h1.start), (1, 149));
        let c = s.copy(&out, &mark, 1).unwrap();
        assert!(c.halve);
        assert_eq!(c.len, 600, "the whole source sample is read");
        // Room for both halved (100 + 150 frames): both are; a frame less, refused.
        // (A fresh image each time: `plan` rewrites the headers.)
        let both = s0.len() - 2 + 2 * (100 + 150 + 2 * PAD_FRAMES as usize);
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        s.plan(&mut &[0u8; 0][..], &mut [], &mut out[..both], &needs, &mut mark)
            .unwrap();
        assert_eq!(s.halved, 2);
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        assert_eq!(
            s.plan(&mut &[0u8; 0][..], &mut [], &mut out[..both - 2], &needs, &mut mark),
            Err(Sf2Error::TooBig)
        );
    }

    // REQ: ENG-13
    #[test]
    fn a_halved_sample_plays_at_the_same_pitch() {
        use super::super::synth::Sf2Synth;
        use crate::BLOCK;
        // A 32 kHz sine sample, 1 000 frames, looped over 800 (320 Hz at its root key 60).
        let wave: Vec<i16> = (0..1_000)
            .map(|i| (10_000.0 * (core::f32::consts::TAU * 320.0 * i as f32 / 32_000.0).sin()) as i16)
            .collect();
        let f = build(&TestFont {
            samples: vec![(wave, 100, 900, 32_000, 60, 0)],
            instruments: vec![(vec![], vec![(vec![(op::SAMPLE_MODES as u16, 1)], 0)])],
            presets: vec![("P", 0, 0, vec![], vec![(vec![], 0)])],
        });
        let mut needs = Needs::NONE;
        needs.note(0, 0, 67, 100);
        let mut src: &[u8] = &f;
        let mut out = vec![0u8; 64 * 1024];
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        let room = s.len() - 2 + 2 * (500 + PAD_FRAMES as usize);
        let mut mark = vec![0u32; s.samples()];
        s.plan(&mut &[0u8; 0][..], &mut [], &mut out[..room], &needs, &mut mark)
            .unwrap();
        assert_eq!(s.halved, 1);
        let c = s.copy(&out, &mark, 0).unwrap();
        let mut buf = vec![0u8; c.len];
        assert!(src.read_at(c.from, &mut buf));
        halve_into(&buf, &mut out[c.to..c.to + c.len.div_ceil(4) * 2]);
        let img = out[..s.len()].to_vec();
        // The same note through both: G4 (7 semitones up), measured by rising zero crossings over 1 s.
        let pitch = |font: &[u8]| {
            let mut syn = Sf2Synth::new(Font::parse(font).unwrap());
            syn.handle(0x90, 67, 100);
            let mut x = Vec::new();
            for _ in 0..(48_000 / BLOCK) * 2 {
                let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
                syn.render(&mut l, &mut r);
                x.extend_from_slice(&l);
            }
            let x = &x[48_000..];
            let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
            (ups.len() - 1) as f32 * 48_000.0 / (ups[ups.len() - 1] - ups[0]) as f32
        };
        let (a, b) = (pitch(&f), pitch(&img));
        let want = 320.0 * 2f32.powf(7.0 / 12.0);
        assert!((a / want - 1.0).abs() < 0.002, "whole font {a}, want {want}");
        assert!((b / a - 1.0).abs() < 0.001, "halved {b}, whole {a}");
    }

    // REQ: ENG-13
    #[test]
    fn an_sf3_font_is_decoded_into_the_same_image_as_its_sf2() {
        let mut needs = Needs::NONE;
        needs.note(0, 0, 40, 100); // sample 0, 200 frames
        needs.note(0, 0, 80, 100); // sample 1, 300 frames
        needs.note(0, 5, 60, 100); // sample 2
        needs.note(9, 0, 38, 90); // sample 4
        let (sf2, sf3) = (font(), sf3_font());
        assert!(!Font::parse(&sf2).unwrap().compressed());
        assert!(Font::parse(&sf3).unwrap().compressed());
        let (a, _) = subset(&sf2, &needs);
        // Enough room, then so little that the two longest are halved.
        let tight = a.len() - 2 * (150 + 100);
        for room in [64 * 1024, tight] {
            let (a, sa) = subset_in(&sf2, &needs, room, &mut fake()).unwrap();
            let mut dec = FAKE;
            let (b, sb) = subset_in(&sf3, &needs, room, &mut dec).unwrap();
            assert_eq!(dec.streams, 4, "only the needed streams are decoded");
            assert_eq!(
                (sa.kept, sa.halved, sa.sample_bytes),
                (sb.kept, sb.halved, sb.sample_bytes)
            );
            assert_eq!(sb.halved, if room == tight { 2 } else { 0 });
            let (fa, fb) = (Font::parse(&a).unwrap(), Font::parse(&b).unwrap());
            assert!(!fb.compressed(), "the image is a plain SF2");
            for i in 0..5 {
                assert_eq!(
                    fa.sample_header(i, false),
                    fb.sample_header(i, false),
                    "header {i}, room {room}"
                );
                assert_eq!(frames(&a, i), frames(&b, i), "sample {i}, room {room}");
            }
            assert_eq!(a.len(), b.len());
            // Its padding is zero (the image was 0xAA).
            let h = fb.sample_header(4, false).unwrap();
            let pad = &fb.samples()[2 * h.end as usize..2 * (h.end + PAD_FRAMES) as usize];
            assert!(pad.iter().all(|&x| x == 0));
        }
    }

    // REQ: BRD-1, ENG-13
    #[test]
    fn needs_all_decodes_a_whole_sf3_into_its_sf2() {
        // An SF3 decoded whole (`synth-host sounds check`): every sample of every preset, drum kits too.
        let mut dec = FAKE;
        let (b, sb) = subset_in(&sf3_font(), &Needs::ALL, 64 * 1024, &mut dec).unwrap();
        assert_eq!((dec.streams, sb.kept, sb.halved), (5, 5, 0));
        let fb = Font::parse(&b).unwrap();
        assert!(!fb.compressed());
        assert_eq!(fb.presets(), 3);
        let a = font();
        for i in 0..5 {
            assert_eq!(frames(&a, i), frames(&b, i), "sample {i}");
        }
    }

    /// The test font as an SF3.
    fn sf3_font() -> Vec<u8> {
        build_sf3(&TestFont {
            samples: vec![
                ramp(1000, 200, 48),
                ramp(2000, 300, 72),
                ramp(3000, 100, 60),
                ramp(4000, 50, 36),
                ramp(5000, 60, 38),
            ],
            instruments: vec![
                (
                    vec![],
                    vec![
                        (vec![(op::KEY_RANGE as u16, range(0, 59))], 0),
                        (vec![(op::KEY_RANGE as u16, range(60, 127))], 1),
                    ],
                ),
                (vec![], vec![(vec![], 2)]),
                (
                    vec![],
                    vec![
                        (vec![(op::KEY_RANGE as u16, range(36, 36))], 3),
                        (vec![(op::KEY_RANGE as u16, range(38, 38))], 4),
                    ],
                ),
            ],
            presets: vec![
                ("Piano", 0, 0, vec![], vec![(vec![], 0)]),
                ("Five", 5, 0, vec![], vec![(vec![], 1)]),
                ("Kit", 0, 128, vec![], vec![(vec![], 2)]),
            ],
        })
    }

    // REQ: ENG-13
    #[test]
    fn an_sf3_fonts_own_zones_are_silent_until_decoded() {
        let f = sf3_font();
        let font = Font::parse(&f).unwrap();
        let mut z = [Zone {
            gens: [0; op::COUNT],
            sample: Default::default(),
        }; MAX_ZONES];
        assert_eq!(
            font.zones(0, 40, 100, &mut z),
            0,
            "Ogg bytes are never played as samples"
        );
        assert_eq!(font.zones_of(0, 40, 100, &mut z, true), 1);
    }

    // REQ: ENG-13
    #[test]
    fn a_stream_that_fails_or_comes_out_short_or_long_is_an_error_or_fits() {
        let f = sf3_font();
        let mut needs = Needs::NONE;
        needs.note(9, 0, 38, 90); // sample 4: 60 frames
        let mut fail = FakeDecoder { fail: true, ..FAKE };
        assert_eq!(
            subset_in(&f, &needs, 64 * 1024, &mut fail).err(),
            Some(Sf2Error::Decode)
        );
        // Short: the missing frames are zero; long: the extra ones are dropped (the padding stays zero).
        let mut short = FakeDecoder { extra: -10, ..FAKE };
        let (img, _) = subset_in(&f, &needs, 64 * 1024, &mut short).unwrap();
        let x = frames(&img, 4);
        assert_eq!(x.len(), 60);
        assert_eq!(x[..50], (5000..5050).collect::<Vec<i16>>()[..]);
        assert!(x[50..].iter().all(|&v| v == 0));
        let mut long = FakeDecoder { extra: 10, ..FAKE };
        let (img, _) = subset_in(&f, &needs, 64 * 1024, &mut long).unwrap();
        assert_eq!(frames(&img, 4), (5000..5060).collect::<Vec<i16>>());
        let font = Font::parse(&img).unwrap();
        let h = font.sample_header(4, false).unwrap();
        assert!(
            font.samples()[2 * h.end as usize..]
                .iter()
                .take(2 * PAD_FRAMES as usize)
                .all(|&x| x == 0)
        );
        // A stream without an Ogg page in it: its length can't be known, so `plan` refuses.
        let mut broken = f.clone();
        let at = broken.windows(4).rposition(|w| w == b"OggS").unwrap();
        broken[at] = b'X';
        assert_eq!(
            subset_in(&broken, &needs, 64 * 1024, &mut fake()).err(),
            Some(Sf2Error::Decode)
        );
    }

    // REQ: ENG-13
    #[test]
    fn a_streams_length_is_its_last_pages_granule_position() {
        // Three pages (granules 100, 250, 400), 300 bytes each; scratch smaller than a page.
        let mut ogg = Vec::new();
        for g in [100u64, 250, 400] {
            let mut p = b"OggS\0\0".to_vec();
            p.extend_from_slice(&g.to_le_bytes());
            p.resize(300, 0x55);
            ogg.extend(p);
        }
        let mut file = vec![0u8; 1000];
        file.extend(&ogg);
        for scratch in [16usize, 40, 299, 4096] {
            let mut buf = vec![0u8; scratch];
            assert_eq!(
                ogg_frames(&mut &file[..], 1000, ogg.len() as u32, &mut buf),
                Some(400),
                "scratch {scratch}"
            );
        }
        // Only the stream's own bytes count: the last page's header cut off is the one before.
        assert_eq!(ogg_frames(&mut &file[..], 1000, 600 + 10, &mut [0; 64]), Some(250));
        assert_eq!(ogg_frames(&mut &file[..], 0, 1000, &mut [0; 64]), None, "no page");
        assert_eq!(
            ogg_frames(&mut &file[..], 0, 1000, &mut [0; 8]),
            None,
            "no room to look"
        );
    }

    /// Every note-on a headless sequencer plays from `c`'s bars (all of them): (channel, program, key, velocity),
    /// channels and programs as the board sends them (drums on 10, each part's patch as its GM program, changed where
    /// the bar that loads it starts, as the board's font player does).
    fn played(mut c: Composer) -> Vec<(u8, u8, u8, u8)> {
        use crate::event::{EventKind, Target};
        use crate::seq::clock::STEP_TICKS;
        use crate::seq::{SeqEvent, Sequencer};
        let mut seq = Box::new(Sequencer::new());
        seq.handle(SeqEvent::Start);
        let (mut pattern, mut loads) = (Box::new(Pattern::new()), [None; NUM_PARTS]);
        let (mut programs, mut next) = ([0u8; NUM_PARTS], [0u8; NUM_PARTS]);
        // Each bar's programs from its start tick on.
        let (mut queue, mut bar_tick) = (std::collections::VecDeque::new(), 0u64);
        let (mut out, mut done, mut idle) = (Vec::new(), false, 0);
        while idle < 2000 {
            if !done && seq.wants_pattern() {
                if c.next_bar(&mut pattern, &mut loads) {
                    // As the board: each load's program from the composer (the style's lists, SPEC §13.15.1).
                    for (part, (p, l)) in next.iter_mut().zip(loads.iter()).enumerate() {
                        if let Some(i) = *l {
                            *p = c.program(part as u8, i);
                        }
                    }
                    queue.push_back((bar_tick, next));
                    bar_tick += u64::from(pattern.steps_per_bar) * u64::from(STEP_TICKS);
                    seq.submit(&pattern);
                } else {
                    done = true;
                }
            }
            if done {
                idle += 1;
            }
            let block = seq.now();
            seq.run_block();
            for &(at, kind) in seq.last_events() {
                while let Some(&(tick, p)) = queue.front()
                    && seq.clock().sample_of(tick) <= block + u64::from(at)
                {
                    programs = p;
                    queue.pop_front();
                }
                if let EventKind::NoteOn {
                    to: Target::Part(p),
                    note,
                    velocity,
                } = kind
                {
                    let ch = if p == PART_DRUMS { 9 } else { p };
                    out.push((ch, programs[usize::from(p)], note, velocity));
                }
            }
        }
        out
    }

    fn holds(n: &Needs, (ch, prog, key, vel): (u8, u8, u8, u8)) -> bool {
        let (k, v) = (1u128 << key, 1u128 << vel);
        if ch == 9 {
            n.drum_kits & (1 << prog) != 0 && n.drum_keys & k != 0 && n.drum_vels & v != 0
        } else {
            n.keys[usize::from(prog)] & k != 0 && n.vels[usize::from(prog)] & v != 0
        }
    }

    // REQ: ENG-13, GEN-8
    #[test]
    fn a_generated_tracks_needs_hold_every_note_it_plays_and_little_more() {
        use crate::generative::TrackId;
        for id in [
            "g3 s=1",
            "g3 st=trance s=7 e=90",
            "g3 st=dnb s=3 c=90",
            "g3 st=acid s=4 d=80",
        ] {
            let id = TrackId::parse(id).unwrap();
            let make = || {
                let mut c = Composer::new(&id);
                c.end_after(24);
                c
            };
            let mut needs = Box::new(Needs::NONE);
            needs.from_composer(&mut make(), &mut Pattern::new());
            let notes = played(make());
            assert!(notes.len() > 100, "{id:?}: {} notes", notes.len());
            for n in &notes {
                assert!(holds(&needs, *n), "{id:?}: {n:?} not in the needs");
            }
            // Only the programs and kit the track uses, each with only its notes' keys.
            for prog in 0..128u8 {
                let used: u128 = notes
                    .iter()
                    .filter(|n| n.0 != 9 && n.1 == prog)
                    .fold(0, |m, n| m | 1 << n.2);
                assert_eq!(needs.keys[usize::from(prog)], used, "{id:?}: program {prog}");
            }
            let kits = notes.iter().filter(|n| n.0 == 9).fold(0u128, |m, n| m | 1 << n.1);
            assert_eq!(needs.drum_kits, kits);
            let programs = needs.keys.iter().filter(|&&k| k != 0).count();
            assert!((2..=5).contains(&programs), "{id:?}: {programs} programs");
        }
    }

    // REQ: ENG-13
    #[test]
    fn a_bars_needs_follow_its_chords_ratchets_accents_and_loads() {
        use crate::seq::pattern::{Step, StepDiv, Track};
        let mut bar = Box::new(Pattern::new());
        bar.chords[0] = [0, 4, 7, NO_INTERVAL];
        let mut lead = Track::EMPTY;
        lead.part = 2;
        lead.len = 16;
        lead.div = StepDiv::Sixteenth;
        lead.steps[0] = Step {
            chord: 1,
            ..Step::note(60, 100, 2)
        };
        // Two hits (velocity 90, then 81), accented (+20: 110, 99).
        lead.steps[4] = Step {
            flags: ACCENT | 1,
            ..Step::note(72, 90, 2)
        };
        // Never plays.
        lead.steps[8] = Step {
            prob: 0,
            ..Step::note(80, 90, 2)
        };
        let mut drums = Track::EMPTY;
        drums.part = PART_DRUMS;
        drums.len = 16;
        drums.steps[0] = Step::note(36, 127, 2);
        bar.tracks[0] = lead;
        bar.tracks[1] = drums;
        bar.n_tracks = 2;
        let mut loads = [None; NUM_PARTS];
        loads[2] = Some(1);
        loads[usize::from(PART_DRUMS)] = Some(32);
        let mut programs = [0u8; NUM_PARTS];
        let mut n = Box::new(Needs::NONE);
        n.bar(&bar, &loads, &mut programs);
        let lead_prog = factory_program(1);
        assert_eq!(programs[2], lead_prog);
        let bits = |xs: &[u8]| xs.iter().fold(0u128, |m, &x| m | 1 << x);
        assert_eq!(n.keys[usize::from(lead_prog)], bits(&[60, 64, 67, 72]));
        assert_eq!(n.vels[usize::from(lead_prog)], bits(&[100, 110, 99]));
        assert_eq!(n.drum_kits, 1 << factory_program(32));
        assert_eq!((n.drum_keys, n.drum_vels), (bits(&[36]), bits(&[127])));
        // The next bar loads nothing: the programs stay.
        n.bar(&bar, &[None; NUM_PARTS], &mut programs);
        assert_eq!(programs[2], lead_prog);
        // Widened: every key and velocity between the lowest and highest.
        n.widen();
        assert_eq!(n.keys[usize::from(lead_prog)], bits(&(60..=72).collect::<Vec<_>>()));
        assert_eq!(n.vels[usize::from(lead_prog)], bits(&(99..=110).collect::<Vec<_>>()));
        assert_eq!(n.drum_keys, bits(&[36]), "drum keys stay apart");
    }

    // REQ: ENG-13
    #[test]
    fn the_plan_in_steps_is_the_plan_at_once() {
        let font = sf3_font();
        let mut needs = Needs::NONE;
        needs.note(0, 0, 50, 100);
        needs.note(9, 0, 36, 100);
        let (whole, s) = subset_in(&font, &needs, 64 * 1024, &mut fake()).unwrap();
        let mut out = vec![0u8; 64 * 1024];
        let mut src: &[u8] = &font;
        let mut t = Subset::begin(&mut src, &mut out).unwrap();
        let mut mark = vec![0u32; t.samples()];
        t.mark_needed(&out, &needs, &mut mark).unwrap();
        // Not laid out before the SF3 streams' lengths are known.
        assert_eq!(
            t.clone().layout(&mut out.clone(), &mut mark.clone()),
            Err(Sf2Error::Decode)
        );
        for i in 0..t.samples() {
            t.stream_frames(&mut src, &mut [0; 256], &out, &mut mark, i).unwrap();
        }
        t.layout(&mut out, &mut mark).unwrap();
        assert_eq!((t.kept, t.sample_bytes), (s.kept, s.sample_bytes));
        // A mark left over past the last sample (the board reuses its buffer) copies nothing.
        mark[t.samples() - 1] = 0x1234;
        assert_eq!(t.copy(&out, &mark, t.samples() - 1), None);
        assert_eq!(&out[..t.sample_range().start], &whole[..s.sample_range().start]);
    }

    // REQ: ENG-13
    #[test]
    fn bank_0_only_leaves_the_variation_banks_out() {
        // Program 5 has a variation in bank 8 (another sample), as GM fonts have.
        let f = build(&TestFont {
            samples: vec![ramp(1000, 200, 60), ramp(2000, 300, 60)],
            instruments: vec![(vec![], vec![(vec![], 0)]), (vec![], vec![(vec![], 1)])],
            presets: vec![
                ("Five", 5, 0, vec![], vec![(vec![], 0)]),
                ("Five var", 5, 8, vec![], vec![(vec![], 1)]),
            ],
        });
        let mut needs = Needs::NONE;
        needs.note(1, 5, 60, 100);
        assert_eq!(subset(&f, &needs).1.kept, 2, "a MIDI file may select bank 8");
        needs.bank0 = true;
        let (img, s) = subset(&f, &needs);
        assert_eq!(s.kept, 1);
        assert_eq!(frames(&img, 0), (1000..1200).collect::<Vec<i16>>());
        // A generated track's needs are bank 0's.
        let mut n = Box::new(Needs::NONE);
        let id = crate::generative::TrackId::parse("g3 s=1").unwrap();
        let mut c = Composer::new(&id);
        c.end_after(1);
        n.from_composer(&mut c, &mut Pattern::new());
        assert!(n.bank0);
    }

    // REQ: GEN-14
    #[test]
    fn a_font_first_styles_needs_hold_its_programs_and_kits() {
        use crate::generative::TrackId;
        use crate::generative::style::StyleId;
        // SPEC §13.15.8: what a track needs holds every program and kit that plays (the programs the board and the
        // MIDI export send, `Composer::program`: the style's lists), and nothing from another program.
        let mut kits = 0u128;
        for (k, id) in [
            "g3 st=minimal s=5",
            "g3 st=ambient s=6 d=20",
            "g3 st=eurodance s=7",
            "g3 st=eurodance s=8",
            "g3 st=ambient s=2",
        ]
        .iter()
        .enumerate()
        {
            let id = TrackId::parse(id).unwrap();
            let make = || {
                let mut c = Composer::new(&id);
                c.end_after(if id.style == StyleId::Ambient { 72 } else { 40 });
                c
            };
            let mut needs = Box::new(Needs::NONE);
            needs.from_composer(&mut make(), &mut Pattern::new());
            let notes = played(make());
            assert!(notes.len() > 40, "{id:?}: {} notes", notes.len());
            let c = make();
            let gm = &id.style.style().gm;
            for n in &notes {
                assert!(holds(&needs, *n), "{id:?}: {n:?} not in the needs");
                let list = match n.0 {
                    9 => gm.kit,
                    1 => gm.bass,
                    2 => gm.lead,
                    3 => gm.pad,
                    4 => gm.arp,
                    _ => gm.fx,
                };
                assert!(
                    list.contains(&n.1),
                    "{id:?}: program {} of channel {} not the style's",
                    n.1,
                    n.0
                );
                assert_eq!(n.1, c.program(if n.0 == 9 { 0 } else { n.0 }, 0), "{id:?}");
            }
            for prog in 0..128u8 {
                let used = notes
                    .iter()
                    .filter(|n| n.0 != 9 && n.1 == prog)
                    .fold(0u128, |m, n| m | 1 << n.2);
                assert_eq!(needs.keys[usize::from(prog)], used, "{id:?}: program {prog}");
            }
            assert_eq!(
                needs.drum_kits,
                notes.iter().filter(|n| n.0 == 9).fold(0, |m, n| m | 1 << n.1)
            );
            if k >= 2 {
                kits |= needs.drum_kits;
            }
        }
        // Eurodance's kits are the electronic (24) and TR-808 (25) ones, bank 128.
        assert!(kits != 0 && kits & !(1 << 24 | 1 << 25) == 0, "{kits:x}");
    }

    // REQ: GEN-14, GEN-13
    #[test]
    fn a_cutups_needs_hold_every_programme_of_its_part_6() {
        use crate::generative::TrackId;
        use crate::generative::style::CUTUP_FX;
        // Cut-up changes part 6's program per section (SPEC §13.15.4): the needs follow each change.
        for seed in [3u32, 4, 5] {
            let mut fx = 0u128;
            let id = TrackId::parse(&format!("g3 st=cutup s={seed}")).unwrap();
            let mut needs = Box::new(Needs::NONE);
            needs.from_composer(&mut Composer::new(&id), &mut Pattern::new());
            let notes = played(Composer::new(&id));
            for n in &notes {
                assert!(holds(&needs, *n), "{id:?}: {n:?} not in the needs");
                if n.0 == 5 {
                    assert!(CUTUP_FX.contains(&n.1), "{id:?}: {n:?}");
                    fx |= 1 << n.1;
                }
            }
            assert!(fx.count_ones() >= 2, "{id:?}: part 6 plays several programs: {fx:x}");
        }
    }

    // REQ: GEN-15, GEN-14
    #[test]
    fn a_jazz_tracks_needs_hold_its_kit_and_every_note() {
        use crate::generative::TrackId;
        // The GS jazz kit (32), the brush kit (40) in a ballad: bank 128 (SPEC §13.15.9).
        let mut kits = 0u128;
        for seed in [1u32, 2, 3, 4, 5, 6, 7, 8] {
            let id = TrackId::parse(&format!("g3 st=jazz s={seed}")).unwrap();
            let mut needs = Box::new(Needs::NONE);
            needs.from_composer(&mut Composer::new(&id), &mut Pattern::new());
            for n in played(Composer::new(&id)) {
                assert!(holds(&needs, n), "{id:?}: {n:?} not in the needs");
            }
            // A ballad (56–80 BPM; the other variants 110 or more) the brush kit, the others the jazz kit.
            let kit = if Composer::tempo_of(&id) <= 80 { 40 } else { 32 };
            assert_eq!(needs.drum_kits, 1 << kit, "{id:?}");
            kits |= needs.drum_kits;
        }
        assert_eq!(kits, 1 << 32 | 1 << 40, "both kits among 8 tracks: {kits:x}");
    }

    // REQ: GEN-14
    #[test]
    fn a_kit_the_font_lacks_plays_and_keeps_kit_0() {
        // Kits 0 and 25 (bank 128), each with its own sample.
        let f = build(&TestFont {
            samples: vec![ramp(1000, 200, 60), ramp(2000, 300, 60), ramp(3000, 400, 60)],
            instruments: vec![
                (vec![], vec![(vec![], 0)]),
                (vec![], vec![(vec![], 1)]),
                (vec![], vec![(vec![], 2)]),
            ],
            presets: vec![
                ("Piano", 0, 0, vec![], vec![(vec![], 0)]),
                ("Standard", 0, 128, vec![], vec![(vec![], 1)]),
                ("TR-808", 25, 128, vec![], vec![(vec![], 2)]),
            ],
        });
        let mut needs = Needs::NONE;
        needs.bank0 = true;
        needs.note(9, 25, 36, 100);
        let (img, s) = subset(&f, &needs);
        assert_eq!(
            s.kept, 1,
            "kit 25's sample only (bank 128 is kept although bank0 is set)"
        );
        assert!(frames(&img, 2) == (3000..3400).collect::<Vec<i16>>(), "kit 25's frames");
        // A kit the font hasn't: kit 0's sample, as the synth plays it.
        let mut needs = Needs::NONE;
        needs.note(9, 16, 36, 100);
        let (img, s) = subset(&f, &needs);
        assert_eq!(s.kept, 1);
        assert!(frames(&img, 1) == (2000..2300).collect::<Vec<i16>>(), "kit 0's frames");
        let font = super::super::Font::parse(&f).unwrap();
        assert_eq!(font.preset(128, 16), font.preset(128, 0));
    }

    // REQ: ENG-13
    #[test]
    fn a_sample_the_other_image_holds_is_found_there() {
        let f = font();
        // Image A: program 0 low and high keys and the snare; image B: program 0 low keys and program 5.
        let mut a_needs = Needs::NONE;
        a_needs.note(0, 0, 40, 100);
        a_needs.note(0, 0, 70, 100);
        a_needs.note(9, 0, 38, 100);
        let (a, _) = subset(&f, &a_needs);
        let mut b_needs = Needs::NONE;
        b_needs.note(0, 0, 40, 100);
        b_needs.note(0, 0, 70, 100);
        b_needs.note(1, 5, 60, 100);
        let mut out = vec![0u8; 64 * 1024];
        let mut src: &[u8] = &f;
        let mut s = Subset::begin(&mut src, &mut out).unwrap();
        let mut mark = vec![0u32; s.samples()];
        s.plan(&mut src, &mut [0; 64], &mut out, &b_needs, &mut mark).unwrap();
        // Sample 0 is in both: A's copy has its frames.
        let r = s.reuse(&out, &a, 0).unwrap();
        let frames: Vec<i16> = a[r].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        assert_eq!(frames, (1000..1200).collect::<Vec<i16>>());
        // Sample 2 (program 5) isn't in A; sample 4 (the snare) isn't in B; the terminal header never.
        assert_eq!(s.reuse(&out, &a, 2), None);
        assert_eq!(s.reuse(&out, &a, 4), None);
        assert_eq!(s.reuse(&out, &a, s.samples() - 1), None);
        // Not an image of this font's preset data (no `smpl` where B has it): nothing.
        assert_eq!(s.reuse(&out, &[0u8; 1024], 0), None);
        // Halved in one and not the other: not the same data.
        let (half, hs) = subset_in(&f, &a_needs, a.len() - 1, &mut fake()).unwrap();
        assert!(hs.halved > 0);
        assert_eq!(le32(&half, s.shdr_at + 46 + 36), 16_000, "sample 1 halved in that one");
        assert!(s.reuse(&out, &a, 1).is_some());
        assert_eq!(s.reuse(&out, &half, 1), None);
        assert!(s.reuse(&out, &half, 0).is_some());
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! FLAC files (REQ ENG-12), played as Ogg Vorbis files are: [`Flac`] is a [`PushDecoder`] for `ogg::OggPlayer`, which
//! reads the file through a window and resamples it. Written from RFC 9639.
//!
//! Read: native FLAC (not in an Ogg container) of 4 to 24 bits and 1 to 8 channels, any rate, blocks up to the size
//! of the buffers given ([`Buffers`]); the first two channels are heard. Both checksums of every frame are checked:
//! a damaged frame is left out and the next good one found.
//!
//! **Speed.** Samples are `i32` and the bit reader looks at 32 bits at a time, so a residual usually takes one look.
//! The predictor adds up in 32 bits when the sum can't be bigger (nearly all 16-bit files), in 64 otherwise.

use crate::ogg::PushDecoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlacError {
    /// No `fLaC` and stream information at the start.
    NotFlac,
    /// More than 24 bits a sample, or blocks longer than the buffers.
    Unsupported,
}

/// The stream information block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// The longest block (samples per channel).
    pub max_block: usize,
    pub rate: u32,
    pub channels: usize,
    pub bits: u32,
    /// Samples per channel in the file (0: not known).
    pub total: u64,
}

/// The decoder's working space, for blocks up to the shortest of them: two channels as they are decoded, and the two
/// given to the player.
pub struct Buffers<'a> {
    pub work: [&'a mut [i32]; 2],
    pub out: [&'a mut [f32]; 2],
}

impl Buffers<'_> {
    /// The longest block that fits.
    pub fn block(&self) -> usize {
        let [a, b] = &self.work;
        let [l, r] = &self.out;
        a.len().min(b.len()).min(l.len()).min(r.len())
    }
}

/// Most residuals' parameters, partitions and predictor orders the format allows.
const MAX_ORDER: usize = 32;

pub struct Flac<'a> {
    pub info: Info,
    buf: Buffers<'a>,
    /// Bytes of the metadata block being passed over, and whether blocks follow it.
    skip: usize,
    meta: bool,
    /// Frames left out because they were damaged.
    pub damaged: u32,
}

const fn crc8_table() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x80 != 0 { c << 1 ^ 0x07 } else { c << 1 };
            b += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

const fn crc16_table() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x8000 != 0 { c << 1 ^ 0x8005 } else { c << 1 };
            b += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC8: [u8; 256] = crc8_table();
static CRC16: [u16; 256] = crc16_table();

fn crc8(d: &[u8]) -> u8 {
    d.iter().fold(0, |c, &b| CRC8[usize::from(c ^ b)])
}

fn crc16(d: &[u8]) -> u16 {
    d.iter()
        .fold(0, |c, &b| c << 8 ^ CRC16[usize::from((c >> 8) as u8 ^ b)])
}

/// Reads bits, most significant first. Past the end it reads zeros; `over` says so.
pub(crate) struct Bits<'d> {
    pub(crate) data: &'d [u8],
    /// The next bit.
    pub(crate) at: usize,
}

impl Bits<'_> {
    /// The next 32 bits (not taken).
    #[inline(always)]
    pub(crate) fn peek(&self) -> u32 {
        let (byte, bit) = (self.at >> 3, (self.at & 7) as u32);
        match self.data.get(byte..byte + 5) {
            Some(&[a, b, c, d, e]) => u32::from_be_bytes([a, b, c, d]) << bit | u32::from(e) >> (8 - bit),
            _ => {
                let b = |i: usize| self.data.get(byte + i).copied().unwrap_or(0);
                u32::from_be_bytes([b(0), b(1), b(2), b(3)]) << bit | u32::from(b(4)) >> (8 - bit)
            }
        }
    }

    /// The next `n` bits (0–32).
    #[inline(always)]
    pub(crate) fn take(&mut self, n: u32) -> u32 {
        let v = if n == 0 { 0 } else { self.peek() >> (32 - n.min(32)) };
        self.at += n as usize;
        v
    }

    /// The next `n` bits (0–32) as a signed number.
    #[inline(always)]
    pub(crate) fn signed(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek() as i32 >> (32 - n.min(32));
        self.at += n as usize;
        v
    }

    /// The zeros before the next 1 (both taken).
    #[inline(always)]
    pub(crate) fn unary(&mut self) -> u32 {
        let mut n = 0;
        loop {
            let z = self.peek().leading_zeros();
            n += z;
            if z < 32 {
                self.at += z as usize + 1;
                return n;
            }
            self.at += 32;
            if self.over() {
                return n;
            }
        }
    }

    /// A Rice-coded residual with parameter `k`.
    #[inline(always)]
    fn rice(&mut self, k: u32) -> i32 {
        let p = self.peek();
        let z = p.leading_zeros();
        let v = if z + 1 + k <= 32 {
            // All in this look.
            self.at += (z + 1 + k) as usize;
            let low = if k == 0 { 0 } else { p << z << 1 >> (32 - k) };
            z << k | low
        } else {
            let high = self.unary();
            high.wrapping_shl(k) | self.take(k)
        };
        (v >> 1) as i32 ^ -((v & 1) as i32)
    }

    pub(crate) fn over(&self) -> bool {
        self.at > self.data.len() * 8
    }
}

/// A frame's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    /// Bytes it takes, with its checksum.
    len: usize,
    block: usize,
    /// The channel assignment: 0–7 that many channels + 1; 8 left/side, 9 side/right, 10 mid/side.
    assignment: u8,
    bits: u32,
}

/// Why a frame can't be read at some place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bad {
    /// The data ends in it.
    Short,
    /// It isn't a frame, or a damaged one.
    Damaged,
}

impl Info {
    /// The stream information of the file whose first bytes are `head`.
    fn read(head: &[u8]) -> Option<Info> {
        // `fLaC`, a block header (type 0, 34 bytes), then the block.
        let s = head.get(8..42)?;
        if head.get(..4)? != b"fLaC" || head.get(4)? & 0x7F != 0 || head.get(5..8)? != [0, 0, 34] {
            return None;
        }
        let mut b = Bits { data: s, at: 16 };
        let max_block = b.take(16) as usize;
        b.at += 48; // frame sizes
        let rate = b.take(20);
        let channels = b.take(3) as usize + 1;
        let bits = b.take(5) + 1;
        let total = u64::from(b.take(4)) << 32 | u64::from(b.take(32));
        (rate > 0).then_some(Info {
            max_block,
            rate,
            channels,
            bits,
            total,
        })
    }
}

/// The `key=value` comment of a FLAC file whose first bytes are `head` (`TITLE`, `ARTIST`; any case), if its
/// comments are in `head`.
pub fn comment<'h>(head: &'h [u8], key: &str) -> Option<&'h [u8]> {
    let mut at = 4;
    loop {
        let h = head.get(at..at + 4)?;
        let len = usize::from(h[1]) << 16 | usize::from(h[2]) << 8 | usize::from(h[3]);
        let body = head.get(at + 4..)?;
        if h[0] & 0x7F == 4 {
            // The encoder's name, the number of comments, then the comments.
            let (_, rest) = counted(body.get(..len).unwrap_or(body))?;
            let mut rest = rest.get(4..)?;
            let comments = core::iter::from_fn(|| {
                let (c, r) = counted(rest)?;
                rest = r;
                Some(c)
            });
            return crate::ogg::comment(comments, key);
        }
        if h[0] & 0x80 != 0 {
            return None;
        }
        at += 4 + len;
    }
}

/// The bytes after their (little-endian) length, and the rest.
fn counted(d: &[u8]) -> Option<(&[u8], &[u8])> {
    let (n, rest) = d.split_first_chunk::<4>()?;
    rest.split_at_checked(u32::from_le_bytes(*n) as usize)
}

impl<'a> Flac<'a> {
    /// Opens the file whose first bytes are `head` (42 or more), its blocks decoded in `buf`. Also returns where in
    /// `head` to go on from. (Metadata blocks, cover art among them, are passed over as they come, however long.)
    pub fn open(head: &[u8], buf: Buffers<'a>) -> Result<(Flac<'a>, usize), FlacError> {
        let info = Info::read(head).ok_or(FlacError::NotFlac)?;
        if info.bits > 24 || info.bits < 4 || info.max_block > buf.block() {
            return Err(FlacError::Unsupported);
        }
        let flac = Flac {
            info,
            buf,
            skip: 0,
            meta: head.get(4).is_some_and(|b| b & 0x80 == 0),
            damaged: 0,
        };
        Ok((flac, 42))
    }

    /// The frame header at the start of `d`.
    fn header(&self, d: &[u8]) -> Result<Header, Bad> {
        let Some(&[s0, s1, sizes, kind]) = d.first_chunk::<4>() else {
            return Err(Bad::Short);
        };
        if s0 != 0xFF || s1 & 0xFE != 0xF8 || kind & 1 != 0 {
            return Err(Bad::Damaged);
        }
        let (block, rate, assignment) = (sizes >> 4, sizes & 15, kind >> 4);
        let bits = match (kind >> 1) & 7 {
            0 => self.info.bits,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            _ => return Err(Bad::Damaged),
        };
        let channels = if assignment < 8 { usize::from(assignment) + 1 } else { 2 };
        if block == 0 || rate == 15 || assignment > 10 || channels != self.info.channels || bits != self.info.bits {
            return Err(Bad::Damaged);
        }
        // The frame's or sample's number, as UTF-8 codes a character: its first byte's top bits give its length.
        let first = *d.get(4).ok_or(Bad::Short)?;
        let mut at = 4 + match first.leading_ones() {
            0 => 1,
            n @ 2..=7 => n as usize,
            _ => return Err(Bad::Damaged),
        };
        let mut more = |n: usize| {
            let v = d
                .get(at..at + n)
                .map(|b| b.iter().fold(0, |v, &x| v << 8 | usize::from(x)));
            at += n;
            v.ok_or(Bad::Short)
        };
        let block = match block {
            1 => 192,
            2..=5 => 576 << (block - 2),
            6 => more(1)? + 1,
            7 => more(2)? + 1,
            n => 256 << (n - 8),
        };
        match rate {
            12 => more(1)?,
            13 | 14 => more(2)?,
            _ => 0,
        };
        let crc = *d.get(at).ok_or(Bad::Short)?;
        if crc8(d.get(..at).unwrap_or(&[])) != crc || block > self.buf.block() {
            return Err(Bad::Damaged);
        }
        Ok(Header {
            len: at + 1,
            block,
            assignment,
            bits,
        })
    }

    /// Decodes the frame at the start of `d` into `buf.out`: the bytes it took and its samples.
    fn frame_at(&mut self, d: &[u8]) -> Result<(usize, usize), Bad> {
        let h = self.header(d)?;
        // A frame is never longer than its samples written out, a bit more each for a side channel, and a little.
        let channels = self.info.channels;
        let longest = h.len + (h.block * channels * (h.bits as usize + 1)).div_ceil(8) + 16 * channels + 2;
        let ran_out = if d.len() >= longest { Bad::Damaged } else { Bad::Short };
        let mut b = Bits { data: d, at: h.len * 8 };
        let scale = 1.0 / (1u32 << (h.bits - 1)) as f32;
        let [a, s] = &mut self.buf.work;
        let (Some(a), Some(s)) = (a.get_mut(..h.block), s.get_mut(..h.block)) else {
            return Err(Bad::Damaged);
        };
        let [l, r] = &mut self.buf.out;
        let side = |c: usize| (h.assignment == 9 && c == 0) || (matches!(h.assignment, 8 | 10) && c == 1);
        for c in 0..channels {
            // The third channel on is read to find the frame's end, not heard.
            let out: &mut [i32] = if c == 0 { &mut *a } else { &mut *s };
            let read = subframe(&mut b, h.bits + u32::from(side(c)), out);
            if b.over() {
                return Err(ran_out);
            }
            read?;
            if c == 1 || channels == 1 {
                stereo(h.assignment, a, s, channels == 1, scale, l, r);
            }
        }
        let end = b.at.div_ceil(8);
        let Some(&[c0, c1]) = d.get(end..).and_then(|d| d.first_chunk::<2>()) else {
            return Err(ran_out);
        };
        if crc16(d.get(..end).unwrap_or(&[])) != u16::from_be_bytes([c0, c1]) {
            return Err(Bad::Damaged);
        }
        Ok((end + 2, h.block))
    }
}

/// Two decoded channels to left and right, −1..1.
fn stereo(assignment: u8, a: &[i32], s: &[i32], mono: bool, scale: f32, l: &mut [f32], r: &mut [f32]) {
    let all = a.iter().zip(s).zip(l.iter_mut().zip(r.iter_mut()));
    // One loop for each, so the loop has no choice in it.
    macro_rules! each {
        ($a:ident, $s:ident, $left:expr, $right:expr) => {
            for ((&$a, &$s), (l, r)) in all {
                *l = $left as f32 * scale;
                *r = $right as f32 * scale;
            }
        };
    }
    match assignment {
        _ if mono => each!(a, _s, a, a),
        8 => each!(a, s, a, a.wrapping_sub(s)),
        9 => each!(a, s, a.wrapping_add(s), s),
        10 => each!(
            a,
            s,
            (a << 1 | (s & 1)).wrapping_add(s) >> 1,
            (a << 1 | (s & 1)).wrapping_sub(s) >> 1
        ),
        _ => each!(a, s, a, s),
    }
}

/// One channel of a frame, `bits` a sample.
fn subframe(b: &mut Bits<'_>, bits: u32, out: &mut [i32]) -> Result<(), Bad> {
    if b.take(1) != 0 {
        return Err(Bad::Damaged);
    }
    let kind = b.take(6);
    let wasted = if b.take(1) == 1 { b.unary() + 1 } else { 0 };
    if wasted >= bits {
        return Err(Bad::Damaged);
    }
    let bits = bits - wasted;
    match kind {
        0 => out.fill(b.signed(bits)),
        1 => {
            for v in out.iter_mut() {
                *v = b.signed(bits);
            }
        }
        8..=12 => {
            let order = kind as usize - 8;
            warm_up(b, bits, order, out)?;
            residual(b, order, out)?;
            fixed(order, out);
        }
        32.. => {
            let order = kind as usize - 31;
            warm_up(b, bits, order, out)?;
            let precision = b.take(4) + 1;
            let shift = b.signed(5);
            if precision == 16 || shift < 0 {
                return Err(Bad::Damaged);
            }
            let mut coefs = [0i32; MAX_ORDER];
            // Kept in the order of the samples they go with: oldest first.
            let used = coefs.get_mut(..order).unwrap_or(&mut []);
            for c in used.iter_mut().rev() {
                *c = b.signed(precision);
            }
            residual(b, order, out)?;
            // The biggest sum there can be, from the coefficients' sizes.
            let most = used.iter().map(|c| u64::from(c.unsigned_abs())).sum::<u64>() << (bits - 1);
            if most < 1 << 31 {
                predict_32(used, shift as u32, out);
            } else {
                predict_64(used, shift as u32, out);
            }
        }
        _ => return Err(Bad::Damaged),
    }
    if wasted > 0 {
        for v in out.iter_mut() {
            *v <<= wasted;
        }
    }
    Ok(())
}

/// The samples before the predictor can start.
fn warm_up(b: &mut Bits<'_>, bits: u32, order: usize, out: &mut [i32]) -> Result<(), Bad> {
    for v in out.get_mut(..order).ok_or(Bad::Damaged)? {
        *v = b.signed(bits);
    }
    Ok(())
}

/// The residuals into `out[order..]`.
fn residual(b: &mut Bits<'_>, order: usize, out: &mut [i32]) -> Result<(), Bad> {
    let (param_bits, escape) = match b.take(2) {
        0 => (4, 15),
        1 => (5, 31),
        _ => return Err(Bad::Damaged),
    };
    let partitions = 1usize << b.take(4);
    let len = out.len() / partitions;
    if len * partitions != out.len() || len < order {
        return Err(Bad::Damaged);
    }
    for (p, part) in out.chunks_exact_mut(len).enumerate() {
        let part = if p == 0 {
            part.get_mut(order..).unwrap_or(&mut [])
        } else {
            part
        };
        let k = b.take(param_bits);
        if k == escape {
            let n = b.take(5);
            for v in part.iter_mut() {
                *v = b.signed(n);
            }
        } else {
            for v in part.iter_mut() {
                *v = b.rice(k);
            }
        }
        if b.over() {
            return Err(Bad::Short);
        }
    }
    Ok(())
}

/// The fixed predictors: each the residual plus a line or curve through the samples before.
fn fixed(order: usize, out: &mut [i32]) {
    let (mut p1, mut p2, mut p3, mut p4) = (0i32, 0i32, 0i32, 0i32);
    for (i, v) in out.iter_mut().enumerate() {
        if i >= order {
            let guess = match order {
                0 => 0,
                1 => p1,
                2 => p1.wrapping_mul(2).wrapping_sub(p2),
                3 => p1.wrapping_sub(p2).wrapping_mul(3).wrapping_add(p3),
                _ => (p1.wrapping_add(p3).wrapping_mul(4))
                    .wrapping_sub(p2.wrapping_mul(6))
                    .wrapping_sub(p4),
            };
            *v = v.wrapping_add(guess);
        }
        (p1, p2, p3, p4) = (*v, p1, p2, p3);
    }
}

/// Linear prediction: each sample the residual plus the weighted sum of the ones before it. One compiled loop for the
/// orders encoders use most.
fn predict_32(coefs: &[i32], shift: u32, out: &mut [i32]) {
    #[inline(always)]
    fn run(coefs: &[i32], shift: u32, out: &mut [i32]) {
        let order = coefs.len();
        for i in order..out.len() {
            let (before, rest) = out.split_at_mut(i);
            let before = before.get(i - order..).unwrap_or(&[]);
            let sum = coefs
                .iter()
                .zip(before)
                .fold(0i32, |sum, (&c, &x)| sum.wrapping_add(c.wrapping_mul(x)));
            if let Some(v) = rest.first_mut() {
                *v = v.wrapping_add(sum >> shift);
            }
        }
    }
    #[inline(always)]
    fn known<const N: usize>(coefs: &[i32], shift: u32, out: &mut [i32]) {
        if let Some(c) = coefs.first_chunk::<N>() {
            run(c, shift, out);
        }
    }
    match coefs.len() {
        8 => known::<8>(coefs, shift, out),
        12 => known::<12>(coefs, shift, out),
        _ => run(coefs, shift, out),
    }
}

fn predict_64(coefs: &[i32], shift: u32, out: &mut [i32]) {
    let order = coefs.len();
    for i in order..out.len() {
        let (before, rest) = out.split_at_mut(i);
        let before = before.get(i - order..).unwrap_or(&[]);
        let sum = coefs
            .iter()
            .zip(before)
            .fold(0i64, |sum, (&c, &x)| sum.wrapping_add(i64::from(c) * i64::from(x)));
        if let Some(v) = rest.first_mut() {
            *v = v.wrapping_add((sum >> shift) as i32);
        }
    }
}

impl PushDecoder for Flac<'_> {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        if self.skip > 0 {
            let n = self.skip.min(data.len());
            self.skip -= n;
            return (n, 0);
        }
        if self.meta {
            let Some(h) = data.first_chunk::<4>() else {
                return (0, 0);
            };
            self.meta = h[0] & 0x80 == 0;
            self.skip = usize::from(h[1]) << 16 | usize::from(h[2]) << 8 | usize::from(h[3]);
            return (4, 0);
        }
        match self.frame_at(data) {
            Ok(done) => done,
            Err(Bad::Short) => (0, 0),
            Err(Bad::Damaged) => {
                self.damaged += 1;
                // The next place that reads as a frame's header; none here: all but what could be the start of one.
                let next = (1..data.len()).find(|&i| {
                    data.get(i) == Some(&0xFF) && self.header(data.get(i..).unwrap_or(&[])) != Err(Bad::Damaged)
                });
                (next.unwrap_or(data.len()), 0)
            }
        }
    }

    fn frame(&self, channel: usize) -> &[f32] {
        self.buf.out.get(channel).map_or(&[], |c| &c[..])
    }

    fn channels(&self) -> usize {
        self.info.channels
    }

    fn rate(&self) -> u32 {
        self.info.rate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg::OggPlayer;

    /// Files a standard encoder made from a made-up signal, with the format's features between them, and the
    /// FNV-1a hash of the first two channels as that encoder's library decodes them.
    /// What is in it, the file, channels, bits, samples, hash.
    type File = (&'static str, &'static [u8], usize, u32, usize, u64);
    const FILES: [File; 8] = [
        (
            "orders to 12, 4-bit parameters",
            include_bytes!("../testdata/stereo16.flac"),
            2,
            16,
            12_000,
            0x4035_0248_6ac5_bc88,
        ),
        (
            "fixed, constant, wasted bits, mono",
            include_bytes!("../testdata/fixed_mono.flac"),
            1,
            16,
            6_000,
            0x1aa2_bf68_352f_f3c2,
        ),
        (
            "24 bits, 96 kHz",
            include_bytes!("../testdata/hires24.flac"),
            2,
            24,
            9_000,
            0xf7fa_7b85_5003_0b49,
        ),
        (
            "six channels",
            include_bytes!("../testdata/six16.flac"),
            6,
            16,
            5_000,
            0x556d_63d7_8f74_bf8b,
        ),
        (
            "left/side",
            include_bytes!("../testdata/left_side.flac"),
            2,
            16,
            4_700,
            0x1501_6957_d8b9_954a,
        ),
        (
            "side/right",
            include_bytes!("../testdata/right_side.flac"),
            2,
            16,
            4_700,
            0xd320_1ed0_4bae_b993,
        ),
        (
            "mid/side",
            include_bytes!("../testdata/mid_side.flac"),
            2,
            16,
            4_700,
            0xdd4d_6c78_0721_4901,
        ),
        (
            "left/right",
            include_bytes!("../testdata/indep.flac"),
            2,
            16,
            4_700,
            0x86ff_9f6d_d7b1_5b17,
        ),
    ];
    const STEREO: &[u8] = FILES[0].1;

    struct Space([Vec<i32>; 2], [Vec<f32>; 2]);
    impl Space {
        fn new(block: usize) -> Self {
            Space([vec![0; block], vec![0; block]], [vec![0.0; block], vec![0.0; block]])
        }
        fn buffers(&mut self) -> Buffers<'_> {
            let ([a, b], [l, r]) = (&mut self.0, &mut self.1);
            Buffers {
                work: [a, b],
                out: [l, r],
            }
        }
    }

    /// Every sample of the file (left, right), as integers, and the frames left out.
    fn samples(file: &[u8]) -> (Vec<(i32, i32)>, u32) {
        let mut space = Space::new(16_384);
        let (mut f, mut at) = Flac::open(file, space.buffers()).expect("open");
        let scale = (1u32 << (f.info.bits - 1)) as f32;
        let mut got = Vec::new();
        while at < file.len() {
            let (used, n) = f.decode(&file[at..]);
            if used == 0 {
                break;
            }
            got.extend((0..n).map(|i| ((f.frame(0)[i] * scale) as i32, (f.frame(1)[i] * scale) as i32)));
            at += used;
        }
        (got, f.damaged)
    }

    // REQ: ENG-12
    #[test]
    fn every_kind_of_file_decodes_to_the_exact_samples() {
        for (what, file, channels, bits, len, want) in FILES {
            let info = Info::read(file).expect(what);
            assert_eq!((info.channels, info.bits), (channels, bits), "{what}");
            let (got, damaged) = samples(file);
            assert_eq!((got.len(), damaged), (len, 0), "{what}");
            let all = got
                .iter()
                .flat_map(|&(l, r)| if channels == 1 { vec![l] } else { vec![l, r] });
            let hash = all.flat_map(i32::to_le_bytes).fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            });
            assert_eq!(hash, want, "{what}");
        }
    }

    // REQ: ENG-12
    #[test]
    fn a_damaged_frame_is_left_out_and_the_rest_plays() {
        let (whole, _) = samples(STEREO);
        let mut file = STEREO.to_vec();
        let middle = file.len() / 2;
        file[middle] ^= 0x10;
        let (got, damaged) = samples(&file);
        assert!(damaged >= 1);
        let lost = whole.len() - got.len();
        assert!(lost > 0 && lost <= 4_608, "{lost} samples lost");
        assert_eq!(got[got.len() - 1_000..], whole[whole.len() - 1_000..]);
        // Junk of any kind: never a panic, never for ever.
        for seed in 0..40usize {
            let mut file = STEREO.to_vec();
            for i in 0..60 {
                let at = 42 + (seed * 7_919 + i * 5_153) % (file.len() - 42);
                file[at] = (seed * 31 + i * 17) as u8;
            }
            samples(&file);
            samples(&file[..file.len() * seed / 40 + 42]);
        }
    }

    // REQ: ENG-12
    #[test]
    fn it_streams_through_a_window_with_long_metadata() {
        // A picture longer than the window, between the stream information and the rest.
        let mut file = STEREO[..42].to_vec();
        let art = 100_000usize;
        file.extend([6, (art >> 16) as u8, (art >> 8) as u8, art as u8]);
        file.extend(core::iter::repeat_n(0xFF, art));
        file.extend(&STEREO[42..]);
        let mut space = Space::new(4_608);
        let mut window = file[..20_000].to_vec();
        let (dec, start) = Flac::open(&window, space.buffers()).expect("open");
        let mut p = OggPlayer::new(&mut window, start, 20_000, false, dec);
        let (mut at, mut sum, mut blocks) = (20_000, 0.0f32, 0);
        while !p.ended() && blocks < 2_000 {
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
            sum += l.iter().map(|x| x * x).sum::<f32>();
            blocks += 1;
        }
        // 12 000 samples at 44.1 kHz are 408 blocks at 48 kHz, after one for each window of picture passed over; the
        // signal's RMS is 0.32.
        assert!((408..=416).contains(&blocks), "{blocks} blocks");
        let rms = libm::sqrtf(sum / (408.0 * 32.0));
        assert!((0.29..0.35).contains(&rms), "{rms}");
        assert_eq!(p.decoder().damaged, 0);
    }

    // REQ: ENG-12
    #[test]
    fn titles_are_read_and_other_files_refused() {
        assert_eq!(comment(STEREO, "title"), Some(&b"A Test"[..]));
        assert_eq!(comment(STEREO, "ARTIST"), Some(&b"Nobody"[..]));
        assert_eq!(comment(STEREO, "ALBUM"), None);
        let mut space = Space::new(1_024);
        assert_eq!(
            Flac::open(b"OggS\x7fFLAC", space.buffers()).err(),
            Some(FlacError::NotFlac)
        );
        assert_eq!(
            Flac::open(STEREO, space.buffers()).err(),
            Some(FlacError::Unsupported),
            "blocks too long"
        );
        for n in 0..200 {
            let _ = (comment(&STEREO[..n], "title"), Info::read(&STEREO[..n]));
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! AAC and Apple Lossless files (REQ ENG-12): MP4 (`.m4a`, `.mp4`) and plain AAC streams (`.aac`, internet radio).
//! [`M4a`] is a `PushDecoder`, so `ogg::OggPlayer` plays it through a window, from a card or the network.
//!
//! An MP4 file is boxes in boxes. Its index (`moov`) says how the sound is coded and where its chunks lie in the file;
//! within a chunk each packet shows its own length, so the table of the packets' sizes isn't needed. A file written in
//! one pass has its index at the end: [`locate`] says where, for a caller that can go there.

use super::Kernels;
use super::aac::{self, Aac};
use super::alac;
use crate::ogg::PushDecoder;

/// The most chunks the index may list (a chunk is usually half a second or more: over an hour).
pub const CHUNKS: usize = 8192;
/// The most samples in a packet.
pub const MAX_PACKET: usize = alac::MAX_PACKET;

/// The working space. All zeros is a good one.
pub struct Space {
    offsets: [u32; CHUNKS],
    counts: [u16; CHUNKS],
    aac: aac::Space,
}

impl Space {
    pub const fn new() -> Self {
        Space {
            offsets: [0; CHUNKS],
            counts: [0; CHUNKS],
            aac: aac::Space::new(),
        }
    }
}

impl Default for Space {
    fn default() -> Self {
        Self::new()
    }
}

/// Two channels being mixed from however many the file has.
pub struct Mixer<'a> {
    pub out: [&'a mut [f32]; 2],
}

impl Mixer<'_> {
    /// Adds a channel, at its loudness on the left and right.
    pub fn add(&mut self, values: impl Iterator<Item = f32> + Clone, gain: [f32; 2]) {
        for (out, g) in self.out.iter_mut().zip(gain) {
            if g > 0.0 {
                for (o, v) in out.iter_mut().zip(values.clone()) {
                    *o += v * g;
                }
            }
        }
    }

    /// Silence, for a packet of `samples` (not all the room: it is in slow memory).
    pub fn clear(&mut self, samples: usize) {
        for o in &mut self.out {
            o.iter_mut().take(samples).for_each(|v| *v = 0.0);
        }
    }
}

/// Where the next element's channels are heard. Surround sound comes in the order centre, front pair, then the rest.
pub struct Place {
    channels: usize,
    singles: u32,
    pairs: u32,
}

impl Place {
    pub fn new(channels: usize) -> Self {
        Place {
            channels,
            singles: 0,
            pairs: 0,
        }
    }

    /// The left and right gains of the next element's channel or two.
    pub fn next(&mut self, pair: bool, bass: bool) -> [[f32; 2]; 2] {
        // A third channel on is turned down with the rest, so that their sum stays in range.
        let all = if self.channels > 2 { 0.5 } else { 1.0 };
        let behind = all * core::f32::consts::FRAC_1_SQRT_2;
        let none = [0.0; 2];
        if bass {
            [none, none]
        } else if pair {
            self.pairs += 1;
            let g = if self.pairs == 1 { all } else { behind };
            [[g, 0.0], [0.0, g]]
        } else {
            self.singles += 1;
            match self.channels {
                // Two channels apart: left, then right.
                2 => [if self.singles == 1 { [1.0, 0.0] } else { [0.0, 1.0] }, none],
                1 => [[1.0, 1.0], none],
                _ => [[behind, behind], none],
            }
        }
    }

    /// Only a left channel came, of the two there should be: it is heard on both sides.
    pub fn one_sided(&self) -> bool {
        self.channels == 2 && self.singles == 1 && self.pairs == 0
    }
}

/// The box at the start of `d`: its name, its length with its header, and the header's.
fn header(d: &[u8]) -> Option<([u8; 4], u64, usize)> {
    let h = d.first_chunk::<8>()?;
    let name = [h[4], h[5], h[6], h[7]];
    let (len, head) = match u32::from_be_bytes([h[0], h[1], h[2], h[3]]) {
        0 => (u64::MAX, 8),
        1 => (u64::from_be_bytes(*d.get(8..)?.first_chunk()?), 16),
        n => (u64::from(n), 8),
    };
    (len >= head as u64).then_some((name, len, head))
}

/// The boxes of `d`, names and contents; the last may be cut off.
fn boxes(mut d: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    core::iter::from_fn(move || {
        let (name, len, head) = header(d)?;
        let len = usize::try_from(len).unwrap_or(usize::MAX).min(d.len());
        let (this, rest) = d.split_at(len);
        d = rest;
        Some((name, this.get(head..)?))
    })
}

fn find<'d>(d: &'d [u8], name: &[u8; 4]) -> Option<&'d [u8]> {
    boxes(d).find(|b| b.0 == *name).map(|b| b.1)
}

/// The box down a path of names.
fn dig<'d>(d: &'d [u8], path: &[&[u8; 4]]) -> Option<&'d [u8]> {
    path.iter().try_fold(d, |d, name| find(d, name))
}

/// Is this the start of an MP4 file?
fn is_mp4(head: &[u8]) -> bool {
    matches!(
        head.get(4..8),
        Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip")
    )
}

/// Where the index of the MP4 file that starts `head` is: its first byte and the one after its last, if that can be
/// told yet. `None`: not an MP4 file, or none found in what is there.
pub fn locate(head: &[u8]) -> Option<(u64, u64)> {
    if !is_mp4(head) {
        return None;
    }
    let mut at = 0u64;
    loop {
        match header(head.get(usize::try_from(at).ok()?..).unwrap_or(&[])) {
            Some((name, len, _)) if &name == b"moov" => return Some((at, at.saturating_add(len))),
            Some((_, len, _)) => at = at.checked_add(len).filter(|&a| a < u64::MAX)?,
            // Past what is there: the index follows the sound.
            None => return (at > head.len() as u64).then_some((at, u64::MAX)),
        }
    }
}

/// A number of `N` bytes, biggest first.
fn number<const N: usize>(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at + N)?;
    Some(b.iter().fold(0, |v, &b| v << 8 | u32::from(b)))
}

/// What a stream is coded with.
// (One decoder at a time, made once.)
#[allow(clippy::large_enum_variant)]
enum Coding<'a> {
    Aac(Aac<'a>),
    Alac(alac::Config, alac::Work<'a>),
}

enum Description {
    Aac(aac::Config),
    Alac(alac::Config),
}

const PROTECTED: &str = "copy-protected";
const UNKNOWN: &str = "not AAC or Apple Lossless sound";

/// How the sound track described by `stsd` is coded.
fn describe(stsd: &[u8]) -> Result<Description, &'static str> {
    let (name, entry) = stsd.get(8..).and_then(|d| boxes(d).next()).ok_or(UNKNOWN)?;
    // QuickTime's versions 1 and 2 have more before the boxes.
    let more = match number::<2>(entry, 8) {
        Some(1) => 16,
        Some(2) => 36,
        _ => 0,
    };
    let inner = entry.get(28 + more..).unwrap_or(&[]);
    let inner = |name| find(inner, name).or_else(|| dig(inner, &[b"wave", name]));
    match &name {
        b"mp4a" => {
            let d = inner(b"esds").and_then(|d| d.get(4..)).ok_or(UNKNOWN)?;
            let specific = audio_specific(d).ok_or(UNKNOWN)?;
            aac::Config::read(specific).map(Description::Aac)
        }
        b"alac" => inner(b"alac")
            .and_then(|d| alac::Config::read(d.get(4..)?))
            .map(Description::Alac)
            .ok_or("Apple Lossless of a kind this player doesn't read"),
        b"drms" | b"enca" => Err(PROTECTED),
        _ => Err(UNKNOWN),
    }
}

/// The decoder's settings out of an elementary stream's description: tag 5, in tag 4, in tag 3.
fn audio_specific(mut d: &[u8]) -> Option<&[u8]> {
    loop {
        let (&tag, rest) = d.split_first()?;
        let (mut len, mut at) = (0, 0);
        loop {
            let b = *rest.get(at)?;
            at += 1;
            len = len << 7 | usize::from(b & 0x7F);
            if b & 0x80 == 0 || at == 4 {
                break;
            }
        }
        let body = rest.get(at..)?;
        d = match tag {
            3 => {
                let flags = *body.get(2)?;
                let url = if flags & 0x40 != 0 {
                    1 + usize::from(*body.get(3)?)
                } else {
                    0
                };
                body.get(3 + usize::from(flags >> 7) * 2 + url + usize::from(flags >> 5 & 1) * 2..)?
            }
            // MPEG-4 AAC, and MPEG-2's, which is the same to us.
            4 if matches!(body.first()?, 0x40 | 0x66..=0x68) => body.get(13..)?,
            4 => return None,
            5 => return Some(body.get(..len).unwrap_or(body)),
            _ => body.get(len..)?,
        };
    }
}

/// The chunks' places and packets into `s`: how many.
fn chunks(stbl: &[u8], offsets: &mut [u32; CHUNKS], counts: &mut [u16; CHUNKS]) -> Option<usize> {
    let (table, wide) = match find(stbl, b"stco") {
        Some(t) => (t, false),
        None => (find(stbl, b"co64")?, true),
    };
    let runs = find(stbl, b"stsc")?;
    let n = number::<4>(table, 4)? as usize;
    let mut run = 0;
    let mut done = 0;
    for (i, (offset, count)) in offsets.iter_mut().zip(counts.iter_mut()).take(n).enumerate() {
        let at = if wide {
            if number::<4>(table, 8 + 8 * i) != Some(0) {
                break;
            }
            number::<4>(table, 12 + 8 * i)
        } else {
            number::<4>(table, 8 + 4 * i)
        };
        // A run of chunks alike goes on until the next one's first chunk (counted from 1).
        while number::<4>(runs, 8 + 12 * (run + 1)).is_some_and(|first| first as usize <= i + 1)
            && run + 1 < number::<4>(runs, 4)? as usize
        {
            run += 1;
        }
        let (Some(at), Some(packets)) = (at, number::<4>(runs, 12 + 12 * run)) else {
            break;
        };
        (*offset, *count) = (at, packets.min(0xFFFF) as u16);
        done = i + 1;
    }
    // With a table cut short it is better to go through the file as it lies.
    (done == n && n > 0).then_some(done)
}

/// Where the next packet is.
enum Source<'a> {
    /// An AAC stream: each packet has a header.
    Stream,
    /// The chunks of the index: the one being played, and its packets left.
    Chunks {
        offsets: &'a [u32],
        counts: &'a [u16],
        next: usize,
        left: u16,
    },
    /// No list of chunks: packets one after the other in each `mdat` box (bytes left in this one).
    Boxes { left: u64 },
}

/// A file's decoder.
pub struct M4a<'a> {
    coding: Coding<'a>,
    source: Source<'a>,
    out: [&'a mut [f32]; 2],
    /// Where in the file the next byte given to `decode` is.
    at: u64,
    pub damaged: u32,
}

/// Why a packet can't be read.
pub enum Bad {
    /// It goes on past the data there is.
    Short,
    Damaged,
}

impl<'a> M4a<'a> {
    /// Do these first bytes start such a file?
    pub fn knows(head: &[u8]) -> bool {
        is_mp4(head) || aac::Header::find(head, false).is_some()
    }

    /// The decoder for the file with `head` in it: its start, or its index alone if that is further on ([`locate`]).
    /// Decoding starts at the file's first byte. `work` holds a packet's samples twice, `out` the two channels.
    pub fn open(
        head: &[u8],
        space: &'a mut Space,
        work: [&'a mut [i32]; 2],
        out: [&'a mut [f32]; 2],
        kernels: Kernels,
    ) -> Result<Self, &'static str> {
        let Space { offsets, counts, aac } = space;
        let (what, source) = if is_mp4(head) {
            let moov = find(head, b"moov").ok_or("its index is at its end: it plays from a card only")?;
            let mut found = Err(UNKNOWN);
            let mut source = Source::Boxes { left: 0 };
            for (_, trak) in boxes(moov).filter(|b| &b.0 == b"trak") {
                let Some(stbl) = dig(trak, &[b"mdia", b"minf", b"stbl"]) else {
                    continue;
                };
                let this = find(stbl, b"stsd").ok_or(UNKNOWN).and_then(describe);
                if this.is_ok() {
                    if let Some(n) = chunks(stbl, offsets, counts) {
                        source = Source::Chunks {
                            offsets: offsets.get(..n).unwrap_or(&[]),
                            counts: counts.get(..n).unwrap_or(&[]),
                            next: 0,
                            left: 0,
                        };
                    }
                    found = this;
                    break;
                }
                if this.as_ref().err() != Some(&UNKNOWN) {
                    found = this;
                }
            }
            (found?, source)
        } else {
            let (_, h) = aac::Header::find(head, false)
                .or_else(|| aac::Header::find(head, true))
                .ok_or(UNKNOWN)?;
            (Description::Aac(h.config), Source::Stream)
        };
        let coding = match what {
            Description::Aac(c) => Coding::Aac(Aac::new(c, aac, kernels)),
            Description::Alac(c) => {
                let [a, b] = work;
                Coding::Alac(c, alac::Work { a, b })
            }
        };
        Ok(M4a {
            coding,
            source,
            out,
            at: 0,
            damaged: 0,
        })
    }

    pub fn format(&self) -> &'static str {
        match &self.coding {
            Coding::Aac(a) => a.format(),
            Coding::Alac(..) => "Apple Lossless",
        }
    }

    /// AAC, a tenth of what lossless sound takes.
    pub fn is_small(&self) -> bool {
        matches!(self.coding, Coding::Aac(_))
    }

    pub fn bits(&self) -> usize {
        match &self.coding {
            Coding::Aac(_) => 16,
            Coding::Alac(c, _) => c.bits as usize,
        }
    }

    /// The packet at the start of `d`: its bytes and samples.
    fn packet(&mut self, d: &[u8]) -> Result<(usize, usize), Bad> {
        let [l, r] = &mut self.out;
        let mut mixer = Mixer { out: [l, r] };
        let (done, longest) = match &mut self.coding {
            Coding::Aac(a) => (a.packet(d, &mut mixer), aac::LONGEST),
            Coding::Alac(c, work) => {
                mixer.clear(c.packet);
                let longest = (c.packet * c.channels * (c.bits as usize + 1)).div_ceil(8) + 256;
                (alac::packet(c, d, work, &mut mixer), longest)
            }
        };
        done.ok_or(if d.len() < longest { Bad::Short } else { Bad::Damaged })
    }

    /// A packet of an AAC stream.
    fn stream(&mut self, d: &[u8]) -> (usize, usize) {
        let Some((at, h)) = aac::Header::find(d, true) else {
            // All but what may be the start of a header.
            return (d.len().saturating_sub(aac::Header::MOST), 0);
        };
        if at > 0 {
            return (at, 0);
        }
        let Some(body) = d.get(h.head..h.len) else {
            return (0, 0);
        };
        match self.packet(body) {
            Ok((_, samples)) => (h.len, samples),
            Err(_) => {
                self.damaged += 1;
                (h.len, 0)
            }
        }
    }

    fn step(&mut self, data: &[u8]) -> (usize, usize) {
        let all = data.len();
        // How far `to` is, in what there is.
        let skip = |to: u64, from: u64| usize::try_from(to - from).unwrap_or(usize::MAX).min(all);
        loop {
            match &mut self.source {
                Source::Stream => return self.stream(data),
                Source::Chunks {
                    offsets,
                    counts,
                    next,
                    left,
                } => {
                    if *left == 0 {
                        let (Some(&to), Some(&count)) = (offsets.get(*next), counts.get(*next)) else {
                            return (all, 0);
                        };
                        let to = u64::from(to);
                        if to > self.at {
                            return (skip(to, self.at), 0);
                        }
                        *next += 1;
                        // (One that lies before the last can't be gone back to.)
                        if to == self.at {
                            *left = count;
                        }
                        continue;
                    }
                }
                Source::Boxes { left } => {
                    if *left == 0 {
                        let Some((name, len, head)) = header(data) else {
                            // The end, or the box's start isn't all there.
                            return (if all >= 16 { all } else { 0 }, 0);
                        };
                        if &name == b"mdat" {
                            *left = len - head as u64;
                            return (head, 0);
                        }
                        return (skip(len, 0), 0);
                    }
                }
            }
            return match self.packet(data) {
                Ok((used, samples)) => {
                    match &mut self.source {
                        Source::Chunks { left, .. } => *left -= 1,
                        Source::Boxes { left } => *left = left.saturating_sub(used as u64),
                        Source::Stream => {}
                    }
                    (used, samples)
                }
                Err(Bad::Short) => (0, 0),
                Err(Bad::Damaged) => {
                    self.damaged += 1;
                    match &mut self.source {
                        // On from the next chunk.
                        Source::Chunks { left, .. } => {
                            *left = 0;
                            continue;
                        }
                        Source::Boxes { left } => {
                            let n = usize::try_from(*left).unwrap_or(usize::MAX).min(all);
                            *left -= n as u64;
                            (n, 0)
                        }
                        Source::Stream => (all, 0),
                    }
                }
            };
        }
    }
}

impl PushDecoder for M4a<'_> {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        let (used, samples) = self.step(data);
        self.at += used as u64;
        (used, samples)
    }

    #[inline]
    fn frame(&self, channel: usize) -> &[f32] {
        self.out.get(channel).map_or(&[], |c| &c[..])
    }

    fn channels(&self) -> usize {
        match &self.coding {
            Coding::Aac(a) => a.config.channels,
            Coding::Alac(c, _) => c.channels,
        }
    }

    fn rate(&self) -> u32 {
        match &self.coding {
            Coding::Aac(a) => a.rate(),
            Coding::Alac(c, _) => c.rate,
        }
    }
}

/// The title (`TITLE`) or the artist (`ARTIST`) of the MP4 file with `head` in it, as `M4a::open` takes it.
pub fn comment<'h>(head: &'h [u8], key: &str) -> Option<&'h [u8]> {
    let name = match key {
        "TITLE" => b"\xA9nam",
        "ARTIST" => b"\xA9ART",
        _ => return None,
    };
    if !is_mp4(head) {
        return None;
    }
    // `meta` has four bytes before its boxes.
    let meta = dig(head, &[b"moov", b"udta", b"meta"])?.get(4..)?;
    dig(meta, &[b"ilst", name, b"data"])?.get(8..)
}

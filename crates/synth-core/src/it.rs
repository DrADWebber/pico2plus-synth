// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Impulse Tracker modules (.it, REQ ENG-10), played in place (no heap): 64 channels, instruments with their three
//! envelopes (volume, panning, pitch or filter), new-note actions (a note can ring on behind the next), the resonant
//! filter, sustain and ping-pong loops, compressed samples (IT 2.14 and 2.15), linear or Amiga slides, and the
//! effects A–Z with their memories. Written from the published format description (ITTECH.TXT) and the tracker's
//! documented behaviour.
//!
//! Not played: MIDI instruments and plug-ins; `Zxx` follows the tracker's default macros (filter cutoff and
//! resonance); surround (`S91`) is centred; glissando (`S1x`) slides smoothly.
//!
//! The caller gives the space: the file with room after it (compressed samples are unpacked there) and an
//! [`ItState`] (~20 KB). The board keeps both in the PSRAM.

use crate::dsp::fastmath::exp2;
use crate::{BLOCK, SAMPLE_RATE};

pub const CHANNELS: usize = 64;
/// Voices: the channels' notes and those ringing on behind them.
pub const VOICES: usize = 64;
const MAX_SAMPLES: usize = 256;
const MAX_ROWS: u16 = 256;

const NOTE_NONE: u8 = 253;
const NOTE_CUT: u8 = 254;
const NOTE_OFF: u8 = 255;
const VOL_NONE: u8 = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItError {
    /// Too short, or no "IMPM" at the start.
    NotIt,
}

fn byte(d: &[u8], at: usize) -> u8 {
    d.get(at).copied().unwrap_or(0)
}

fn le16(d: &[u8], at: usize) -> u32 {
    u32::from(byte(d, at)) | u32::from(byte(d, at + 1)) << 8
}

fn le32(d: &[u8], at: usize) -> u32 {
    le16(d, at) | le16(d, at + 2) << 16
}

/// Where each sample's data is, as the mixer reads it (signed, little-endian, unpacked), and its frames.
#[derive(Clone, Copy, Debug, Default)]
struct Data {
    at: u32,
    len: u32,
}

/// One cell of a pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// 0–119, 253 none, 254 cut, 255 off, anything else fade.
    pub note: u8,
    pub instrument: u8,
    /// The volume column (255: empty).
    pub volume: u8,
    pub effect: u8,
    pub param: u8,
}

impl Cell {
    pub const EMPTY: Cell = Cell {
        note: NOTE_NONE,
        instrument: 0,
        volume: VOL_NONE,
        effect: 0,
        param: 0,
    };
}

/// A parsed module.
#[derive(Clone, Copy)]
pub struct It<'a> {
    d: &'a [u8],
    samples: &'a [Data; MAX_SAMPLES],
    pub title: &'a [u8],
    pub orders: u16,
    pub instruments: u16,
    pub sample_count: u16,
    pub patterns: u16,
    use_instruments: bool,
    linear: bool,
    old_effects: bool,
    link_g: bool,
    old_instruments: bool,
}

impl<'a> It<'a> {
    /// Is this the start of an Impulse Tracker module?
    pub fn knows(data: &[u8]) -> bool {
        data.starts_with(b"IMPM")
    }

    /// Parses the module in `mem[..len]`; compressed samples are unpacked into the rest of `mem` (those that don't
    /// fit are silent), others made signed in place.
    fn parse(mem: &'a mut [u8], len: usize, samples: &'a mut [Data; MAX_SAMPLES]) -> Result<It<'a>, ItError> {
        let len = len.min(mem.len());
        if len < 0xC0 || !Self::knows(mem) {
            return Err(ItError::NotIt);
        }
        let (orders, instruments) = (le16(mem, 0x20) as u16, le16(mem, 0x22) as u16);
        let (sample_count, patterns) = (le16(mem, 0x24) as u16, le16(mem, 0x26) as u16);
        let flags = le16(mem, 0x2C);
        // Unpacked samples start at an even place after the file.
        let mut free = len.next_multiple_of(2);
        *samples = [Data::default(); MAX_SAMPLES];
        let pointers = 0xC0 + usize::from(orders) + 4 * usize::from(instruments);
        for (i, s) in samples.iter_mut().take(usize::from(sample_count)).enumerate() {
            let h = le32(mem, pointers + 4 * i) as usize;
            if h == 0 || h + 80 > len {
                continue;
            }
            *s = place(mem, len, h, &mut free);
        }
        let d: &'a [u8] = mem;
        let title = d.get(4..30).unwrap_or(&[]);
        Ok(It {
            d,
            samples,
            title: title.split(|&b| b == 0).next().unwrap_or(&[]),
            orders,
            instruments,
            sample_count,
            patterns,
            use_instruments: flags & 4 != 0,
            linear: flags & 8 != 0,
            old_effects: flags & 16 != 0,
            link_g: flags & 32 != 0,
            old_instruments: le16(d, 0x2A) < 0x200,
        })
    }

    /// Order `o`'s pattern (254: skip, 255: the end).
    fn order(&self, o: usize) -> u8 {
        if o < usize::from(self.orders) {
            byte(self.d, 0xC0 + o)
        } else {
            255
        }
    }

    /// Where instrument `n` (1-based) is.
    fn instrument_at(&self, n: u8) -> Option<usize> {
        if n == 0 || u16::from(n) > self.instruments {
            return None;
        }
        let at = le32(self.d, 0xC0 + usize::from(self.orders) + 4 * usize::from(n - 1)) as usize;
        (at > 0 && at + 554 <= self.d.len()).then_some(at)
    }

    fn sample_at(&self, n: u8) -> Option<usize> {
        if n == 0 || u16::from(n) > self.sample_count {
            return None;
        }
        let table = 0xC0 + usize::from(self.orders) + 4 * usize::from(self.instruments);
        let at = le32(self.d, table + 4 * usize::from(n - 1)) as usize;
        (at > 0 && at + 80 <= self.d.len()).then_some(at)
    }

    /// Pattern `p`'s rows, and where its packed data starts and ends (an empty one: 64 rows of nothing).
    fn pattern(&self, p: u8) -> (u16, usize, usize) {
        if u16::from(p) < self.patterns {
            let table = 0xC0
                + usize::from(self.orders)
                + 4 * (usize::from(self.instruments) + usize::from(self.sample_count) + usize::from(p));
            let at = le32(self.d, table) as usize;
            if at > 0 && at + 8 <= self.d.len() {
                let end = (at + 8 + le16(self.d, at) as usize).min(self.d.len());
                return ((le16(self.d, at + 2) as u16).clamp(1, MAX_ROWS), at + 8, end);
            }
        }
        (64, 0, 0)
    }

    /// The frequency `f` (Hz) moved by `by` sixty-fourths of a semitone (linear slides) or by `by` of the Amiga
    /// period's units the other way.
    fn slide(&self, f: f32, by: f32) -> f32 {
        let f = f.max(1.0);
        let f = if self.linear {
            f * exp2(by / 768.0)
        } else {
            const CLOCK: f32 = 14_317_056.0;
            CLOCK / (CLOCK / f - by).max(1.0)
        };
        f.clamp(1.0, 1_000_000.0)
    }
}

/// Makes the sample whose header is at `h` ready for the mixer; unpacked data goes to `mem[*free..]`.
fn place(mem: &mut [u8], file: usize, h: usize, free: &mut usize) -> Data {
    let (flags, convert) = (byte(mem, h + 0x12), byte(mem, h + 0x2E));
    let (frames, at) = (le32(mem, h + 0x30) as usize, le32(mem, h + 0x48) as usize);
    if flags & 1 == 0 || at >= file {
        return Data::default();
    }
    let wide = flags & 2 != 0;
    let (width, sides) = (if wide { 2 } else { 1 }, if flags & 4 != 0 { 2 } else { 1 });
    let (at, len) = if flags & 8 != 0 {
        let need = frames.saturating_mul(width * sides);
        let to = *free;
        if to.saturating_add(need) > mem.len() {
            return Data::default();
        }
        let (from, out) = mem.split_at_mut(to);
        let mut packed = from.get(at..file).unwrap_or(&[]);
        let out = out.get_mut(..need).unwrap_or(&mut []);
        for side in out.chunks_exact_mut((frames * width).max(1)) {
            packed = unpack(packed, side, wide, convert & 4 != 0);
        }
        *free = (to + need).next_multiple_of(2);
        (to, frames)
    } else {
        let len = frames.min((file - at) / (width * sides));
        let d = mem.get_mut(at..at + len * width * sides).unwrap_or(&mut []);
        if wide {
            let mut sum = 0u16;
            for p in d.as_chunks_mut::<2>().0 {
                let v = if convert & 2 != 0 {
                    u16::from_be_bytes(*p)
                } else {
                    u16::from_le_bytes(*p)
                };
                sum = if convert & 4 != 0 { sum.wrapping_add(v) } else { v };
                *p = (if convert & 1 == 0 { sum ^ 0x8000 } else { sum }).to_le_bytes();
            }
        } else {
            let mut sum = 0u8;
            for b in d.iter_mut() {
                sum = if convert & 4 != 0 { sum.wrapping_add(*b) } else { *b };
                *b = if convert & 1 == 0 { sum ^ 0x80 } else { sum };
            }
        }
        (at, len)
    };
    if sides == 2 {
        // Stereo (some later trackers write it), one side after the other: heard as their mean.
        let d = mem.get_mut(at..at + 2 * len * width).unwrap_or(&mut []);
        let (l, r) = d.split_at_mut(len * width);
        if wide {
            for (l, r) in l.as_chunks_mut::<2>().0.iter_mut().zip(r.as_chunks::<2>().0) {
                let sum = i32::from(i16::from_le_bytes(*l)) + i32::from(i16::from_le_bytes(*r));
                *l = ((sum >> 1) as i16).to_le_bytes();
            }
        } else {
            for (l, r) in l.iter_mut().zip(r.iter()) {
                *l = ((i16::from(*l as i8) + i16::from(*r as i8)) >> 1) as u8;
            }
        }
    }
    Data {
        at: at as u32,
        len: len as u32,
    }
}

/// Unpacks one side of a compressed sample into `out`; returns the packed data after it. Each block holds 32 KB of
/// samples as differences of a varying number of bits; `twice` (IT 2.15): differences of differences.
fn unpack<'d>(mut d: &'d [u8], out: &mut [u8], wide: bool, twice: bool) -> &'d [u8] {
    // The widest code, the bits of a "new width" after a short code, and the values set apart for it in a longer one.
    let (top, short, apart) = if wide { (17u32, 4u32, 16u32) } else { (9, 3, 8) };
    for block in out.chunks_mut(0x8000) {
        let len = le16(d, 0) as usize;
        let packed = d.get(2..).unwrap_or(&[]);
        let packed = packed.get(..len).unwrap_or(packed);
        d = d.get(2 + len..).unwrap_or(&[]);
        let mut at = 0usize;
        let mut take = |n: u32| {
            // Least significant bit first; at most 17 bits.
            let b = at >> 3;
            let v = (le32(packed, b) >> (at & 7)) & ((1 << n) - 1);
            at += n as usize;
            (v, at <= packed.len() * 8)
        };
        let (mut width, mut once, mut again) = (top, 0i32, 0i32);
        let mut frames = block.chunks_exact_mut(if wide { 2 } else { 1 });
        let mut frame = frames.next();
        while let Some(f) = frame.take() {
            let (v, ok) = take(width);
            if !ok {
                // Cut short: silence for the rest.
                f.fill(0);
                for f in frames.by_ref() {
                    f.fill(0);
                }
                break;
            }
            let new = if width < 7 {
                (v == 1 << (width - 1)).then(|| take(short).0 + 1)
            } else if width < top {
                let border = (((1 << (top - 1)) - 1) >> (top - width)) - apart / 2;
                (v > border && v <= border + apart).then(|| v - border)
            } else {
                if v >> (top - 1) != 0 {
                    width = ((v + 1) & 0xFF).clamp(1, top);
                    frame = Some(f);
                    continue;
                }
                None
            };
            if let Some(new) = new {
                width = (if new < width { new } else { new + 1 }).clamp(1, top);
                frame = Some(f);
                continue;
            }
            let bits = width.min(top - 1);
            let v = ((v << (32 - bits)) as i32) >> (32 - bits);
            once = once.wrapping_add(v);
            again = again.wrapping_add(once);
            let s = if twice { again } else { once };
            match f {
                [a, b] => [*a, *b] = (s as i16).to_le_bytes(),
                [a] => *a = s as u8,
                _ => {}
            }
            frame = frames.next();
        }
    }
    d
}

/// Reads a pattern's rows in order (from its start again to go back).
#[derive(Clone, Copy)]
struct Rows {
    pattern: u16,
    /// The next row, and where it starts.
    row: u16,
    at: usize,
    /// Each channel's last cell and mask: a packed row refers to them.
    last: [Cell; CHANNELS],
    mask: [u8; CHANNELS],
}

impl Rows {
    const NEW: Rows = Rows {
        pattern: u16::MAX,
        row: 0,
        at: 0,
        last: [Cell::EMPTY; CHANNELS],
        mask: [0; CHANNELS],
    };

    fn read(&mut self, m: &It<'_>, p: u8, row: u16, cells: &mut [Cell; CHANNELS]) {
        let (_, start, end) = m.pattern(p);
        if self.pattern != u16::from(p) || self.row > row {
            *self = Rows::NEW;
            self.pattern = u16::from(p);
            self.at = start;
        }
        while self.row <= row {
            *cells = [Cell::EMPTY; CHANNELS];
            self.next(m.d, end, cells);
            self.row += 1;
        }
    }

    fn next(&mut self, d: &[u8], end: usize, cells: &mut [Cell; CHANNELS]) {
        while self.at < end {
            let mut take = || {
                self.at += 1;
                byte(d, self.at - 1)
            };
            let head = take();
            if head == 0 {
                return;
            }
            let c = usize::from(head.wrapping_sub(1)) & (CHANNELS - 1);
            if head & 0x80 != 0 {
                self.mask[c] = take();
            }
            let (mask, last, cell) = (self.mask[c], &mut self.last[c], &mut cells[c]);
            if mask & 1 != 0 {
                last.note = take();
            }
            if mask & 2 != 0 {
                last.instrument = take();
            }
            if mask & 4 != 0 {
                last.volume = take();
            }
            if mask & 8 != 0 {
                last.effect = take();
                last.param = take();
            }
            if mask & 0x11 != 0 {
                cell.note = last.note;
            }
            if mask & 0x22 != 0 {
                cell.instrument = last.instrument;
            }
            if mask & 0x44 != 0 {
                cell.volume = last.volume;
            }
            if mask & 0x88 != 0 {
                (cell.effect, cell.param) = (last.effect, last.param);
            }
        }
    }
}

/// One of an instrument's envelopes, in the file: its flags and nodes.
#[derive(Clone, Copy)]
struct Envelope<'a>(&'a [u8]);

impl Envelope<'_> {
    const ON: u8 = 1;
    const LOOP: u8 = 2;
    const SUSTAIN: u8 = 4;
    const FILTER: u8 = 0x80;

    fn flags(&self) -> u8 {
        byte(self.0, 0)
    }

    fn nodes(&self) -> usize {
        usize::from(byte(self.0, 1)).clamp(1, 25)
    }

    /// Node `i`: its tick and value.
    fn node(&self, i: usize) -> (u16, i8) {
        let at = 6 + 3 * i.min(self.nodes() - 1);
        (le16(self.0, at + 1) as u16, byte(self.0, at) as i8)
    }

    /// The value at `tick`, between nodes.
    fn value(&self, tick: u16) -> f32 {
        let mut prev = self.node(0);
        for i in 0..self.nodes() {
            let n = self.node(i);
            if n.0 >= tick {
                if n.0 <= prev.0 {
                    return f32::from(n.1);
                }
                let t = f32::from(tick.saturating_sub(prev.0)) / f32::from(n.0 - prev.0);
                return f32::from(prev.1) + (f32::from(n.1) - f32::from(prev.1)) * t;
            }
            prev = n;
        }
        f32::from(prev.1)
    }

    /// The tick after `tick`, through the sustain loop while the key is down, else the loop; and whether the
    /// envelope is past its end.
    fn advance(&self, tick: u16, key_on: bool) -> (u16, bool) {
        let f = self.flags();
        let at = |i: usize| self.node(usize::from(byte(self.0, i))).0;
        let (from, to) = if f & Self::SUSTAIN != 0 && key_on {
            (at(4), at(5))
        } else if f & Self::LOOP != 0 {
            (at(2), at(3))
        } else {
            let last = self.node(self.nodes() - 1).0;
            return (tick.saturating_add(1).min(last), tick >= last);
        };
        (if tick >= to { from } else { tick + 1 }, false)
    }
}

/// A note sounding.
#[derive(Clone, Copy)]
struct Voice {
    active: bool,
    /// Its channel has gone on to another note (or stopped it).
    behind: bool,
    /// Fades out in the next few samples, then ends (no click).
    ending: bool,
    channel: u8,
    ins: u8,
    sample: u8,
    /// As written, and as the instrument's keyboard maps it.
    note: u8,
    key_on: bool,
    fading: bool,
    /// 0–1024.
    fade: i32,
    envelopes: [u16; 3],
    /// The volume, panning and pitch envelopes that are on.
    env_on: [bool; 3],
    nna: u8,
    // The sample.
    data: Data,
    wide: bool,
    /// Start and end of the loop and the sustain loop; which there are, and which turn back.
    loops: [(u32, u32); 2],
    looped: [bool; 2],
    ping_pong: [bool; 2],
    /// 32.32 fixed point, frames.
    pos: u64,
    backwards: bool,
    // Volumes: the note's (0–64), its channel's (0–64), and the sample's and instrument's (0–1).
    volume: i32,
    channel_volume: i32,
    fixed_volume: f32,
    /// 0–64.
    pan: i32,
    /// Hz of the sample (its frames a second).
    freq: f32,
    vib_pos: u8,
    vib_depth: u32,
    // The filter.
    cutoff: u8,
    resonance: u8,
    filtered: bool,
    coefs: [f32; 3],
    y: [f32; 2],
    // This tick's step and gains, and the gains now (they move there over a few samples).
    step: u64,
    gains: [f32; 2],
    now: [f32; 2],
    fresh: bool,
}

/// A channel's settings and effect memories.
#[derive(Clone, Copy)]
struct Channel {
    voice: Option<u8>,
    muted: bool,
    ins: u8,
    note: u8,
    pan: i32,
    volume: i32,
    cell: CellNow,
    delayed: Option<Cell>,
    target: f32,
    nna: Option<u8>,
    d: u8,
    ef: u8,
    g: u8,
    vib_speed: u8,
    vib_depth: u8,
    vib_fine: bool,
    vib_pos: u8,
    vib_wave: u8,
    trem: u8,
    trem_pos: u8,
    trem_wave: u8,
    panb: u8,
    panb_pos: u8,
    panb_wave: u8,
    tremor: u8,
    tremor_count: u8,
    arp: u8,
    n: u8,
    o: u8,
    o_high: u8,
    p: u8,
    q: u8,
    q_count: u8,
    s: u8,
    t: u8,
    w: u8,
    vol_slide: u8,
    macro_n: u8,
    cutoff: Option<u8>,
    resonance: Option<u8>,
    loop_row: u16,
    loop_count: u8,
    // This tick's.
    vibrato: f32,
    arpeggio: f32,
    tremolo: i32,
    panbrello: i32,
    silent: bool,
}

/// The row's effect and volume column, as the ticks need them.
#[derive(Clone, Copy)]
struct CellNow {
    effect: u8,
    param: u8,
    volume: u8,
}

/// A voice that isn't sounding, and a channel before its first note.
const VOICE: Voice = Voice {
    active: false,
    behind: false,
    ending: false,
    channel: 0,
    ins: 0,
    sample: 0,
    note: 0,
    key_on: false,
    fading: false,
    fade: 0,
    envelopes: [0; 3],
    env_on: [false; 3],
    nna: 0,
    data: Data { at: 0, len: 0 },
    wide: false,
    loops: [(0, 0); 2],
    looped: [false; 2],
    ping_pong: [false; 2],
    pos: 0,
    backwards: false,
    volume: 0,
    channel_volume: 0,
    fixed_volume: 0.0,
    pan: 0,
    freq: 0.0,
    vib_pos: 0,
    vib_depth: 0,
    cutoff: 0,
    resonance: 0,
    filtered: false,
    coefs: [0.0; 3],
    y: [0.0; 2],
    step: 0,
    gains: [0.0; 2],
    now: [0.0; 2],
    fresh: false,
};

const CHANNEL: Channel = Channel {
    voice: None,
    muted: false,
    ins: 0,
    note: NOTE_NONE,
    pan: 0,
    volume: 0,
    cell: CellNow {
        effect: 0,
        param: 0,
        volume: VOL_NONE,
    },
    delayed: None,
    target: 0.0,
    nna: None,
    d: 0,
    ef: 0,
    g: 0,
    vib_speed: 0,
    vib_depth: 0,
    vib_fine: false,
    vib_pos: 0,
    vib_wave: 0,
    trem: 0,
    trem_pos: 0,
    trem_wave: 0,
    panb: 0,
    panb_pos: 0,
    panb_wave: 0,
    tremor: 0,
    tremor_count: 0,
    arp: 0,
    n: 0,
    o: 0,
    o_high: 0,
    p: 0,
    q: 0,
    q_count: 0,
    s: 0,
    t: 0,
    w: 0,
    vol_slide: 0,
    macro_n: 0,
    cutoff: None,
    resonance: None,
    loop_row: 0,
    loop_count: 0,
    vibrato: 0.0,
    arpeggio: 0.0,
    tremolo: 0,
    panbrello: 0,
    silent: false,
};

/// The player's working space (the caller's: ~20 KB).
pub struct ItState {
    samples: [Data; MAX_SAMPLES],
    voices: [Voice; VOICES],
    channels: [Channel; CHANNELS],
    cells: [Cell; CHANNELS],
    rows: Rows,
}

impl ItState {
    pub const fn new() -> Self {
        ItState {
            samples: [Data { at: 0, len: 0 }; MAX_SAMPLES],
            voices: [VOICE; VOICES],
            channels: [CHANNEL; CHANNELS],
            cells: [Cell::EMPTY; CHANNELS],
            rows: Rows::NEW,
        }
    }
}

impl Default for ItState {
    fn default() -> Self {
        Self::new()
    }
}

/// Plays an Impulse Tracker module once through (then loops; `ended` says when a pass is over).
pub struct ItPlayer<'a> {
    pub m: It<'a>,
    voices: &'a mut [Voice; VOICES],
    ch: &'a mut [Channel; CHANNELS],
    cells: &'a mut [Cell; CHANNELS],
    rows: &'a mut Rows,
    speed: u8,
    tempo: u8,
    global: i32,
    tick: u8,
    /// Ticks added to this row (`S6x`).
    extra: u8,
    row: u16,
    order: usize,
    left: u32,
    rem: u32,
    row_delay: u8,
    fresh: bool,
    /// The next row: a jump or break (to an order: a visit) or a pattern loop (the same order).
    next: Option<(usize, u16, bool)>,
    visited: [u32; 8],
    ended: bool,
    noise: u32,
    /// The most voices that sounded at once.
    pub peak_voices: u8,
    pub gain: f32,
}

/// −1..1, for a position in a cycle of 256: sine, ramp down, square, random (the tracker's four waveforms).
fn wave(kind: u8, pos: u8, noise: &mut u32) -> f32 {
    match kind & 3 {
        0 => crate::dsp::fastmath::sin_cycles(f32::from(pos) / 256.0),
        1 => 1.0 - f32::from(pos) / 128.0,
        2 => f32::from(u8::from(pos < 128)),
        _ => {
            *noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (*noise >> 16) as f32 / 32_768.0 - 1.0
        }
    }
}

/// A slide's parameter as the volume, channel volume and global volume slides read it: what to add now.
fn slide_by(param: u8, tick0: bool) -> i32 {
    let (x, y) = (i32::from(param >> 4), i32::from(param & 15));
    match (x, y, tick0) {
        (x, 15, true) if x > 0 => x,
        (15, y, true) if y > 0 => -y,
        (_, 15, _) if x > 0 => 0,
        (15, _, _) if y > 0 => 0,
        (x, 0, false) => x,
        (0, y, false) => -y,
        _ => 0,
    }
}

/// Keeps `v` in `memory` unless it is 0, and returns what is there.
fn keep(memory: &mut u8, v: u8) -> u8 {
    if v != 0 {
        *memory = v;
    }
    *memory
}

/// As [`keep`], each half for itself.
fn keep_halves(memory: &mut u8, v: u8) {
    if v >> 4 != 0 {
        *memory = (v & 0xF0) | (*memory & 15);
    }
    if v & 15 != 0 {
        *memory = (*memory & 0xF0) | (v & 15);
    }
}

// Effects, by letter.
const fn fx(letter: u8) -> u8 {
    letter - b'A' + 1
}
const A: u8 = fx(b'A');
const B: u8 = fx(b'B');
const C: u8 = fx(b'C');
const D: u8 = fx(b'D');
const E: u8 = fx(b'E');
const F: u8 = fx(b'F');
const G: u8 = fx(b'G');
const H: u8 = fx(b'H');
const I: u8 = fx(b'I');
const J: u8 = fx(b'J');
const K: u8 = fx(b'K');
const L: u8 = fx(b'L');
const M: u8 = fx(b'M');
const N: u8 = fx(b'N');
const O: u8 = fx(b'O');
const P: u8 = fx(b'P');
const Q: u8 = fx(b'Q');
const R: u8 = fx(b'R');
const S: u8 = fx(b'S');
const T: u8 = fx(b'T');
const U: u8 = fx(b'U');
const V: u8 = fx(b'V');
const W: u8 = fx(b'W');
const X: u8 = fx(b'X');
const Y: u8 = fx(b'Y');
const Z: u8 = fx(b'Z');

impl<'a> ItPlayer<'a> {
    /// A player for the module in `mem[..len]` (see [`It::parse`]: `mem`'s rest is for unpacked samples).
    pub fn new(mem: &'a mut [u8], len: usize, state: &'a mut ItState) -> Result<Self, ItError> {
        let ItState {
            samples,
            voices,
            channels,
            cells,
            rows,
        } = state;
        let m = It::parse(mem, len, samples)?;
        for v in voices.iter_mut() {
            *v = VOICE;
        }
        for (c, ch) in channels.iter_mut().enumerate() {
            let pan = byte(m.d, 0x40 + c);
            *ch = CHANNEL;
            ch.muted = pan & 0x80 != 0;
            ch.pan = if pan & 0x7F > 64 { 32 } else { i32::from(pan & 0x7F) };
            ch.volume = i32::from(byte(m.d, 0x80 + c)).min(64);
        }
        *rows = Rows::NEW;
        let mut p = ItPlayer {
            m,
            voices,
            ch: channels,
            cells,
            rows,
            speed: byte(m.d, 0x32).max(1),
            tempo: byte(m.d, 0x33).max(32),
            global: i32::from(byte(m.d, 0x30)).min(128),
            tick: 0,
            extra: 0,
            row: 0,
            order: 0,
            left: 0,
            rem: 0,
            row_delay: 0,
            fresh: true,
            next: None,
            visited: [0; 8],
            ended: false,
            noise: 1,
            peak_voices: 0,
            gain: 0.7 * f32::from(byte(m.d, 0x31).clamp(1, 128)) / 128.0,
        };
        p.go_to(0);
        Ok(p)
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// (order, row, speed, tempo).
    pub fn position(&self) -> (usize, u16, u8, u8) {
        (self.order, self.row, self.speed, self.tempo)
    }

    /// Goes to order `o`, or the next that is a pattern (past the end: the first).
    fn go_to(&mut self, mut o: usize) {
        for _ in 0..512 {
            match self.m.order(o) {
                254 => o += 1,
                255 => {
                    // The end: a pass is over (a module without a single pattern ends here too).
                    self.ended = true;
                    o = 0;
                    if self.m.order(0) == 255 {
                        break;
                    }
                }
                _ => break,
            }
        }
        self.order = o;
        let (w, b) = (o / 32 % 8, o % 32);
        if self.visited[w] & (1 << b) != 0 {
            self.ended = true;
        }
        self.visited[w] |= 1 << b;
    }

    /// Renders a block (added to `left` and `right`): between ticks, each voice mixes its run in one go.
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let mut i = 0;
        while i < BLOCK {
            if self.left == 0 {
                self.process_tick();
                let num = (SAMPLE_RATE as u32) * 5 / 2 + self.rem;
                let tempo = u32::from(self.tempo.max(32));
                self.rem = num % tempo;
                self.left = num / tempo;
            }
            let n = (BLOCK - i).min(self.left as usize);
            for v in self.voices.iter_mut().filter(|v| v.active) {
                mix(self.m.d, v, &mut left[i..i + n], &mut right[i..i + n]);
            }
            self.left -= n as u32;
            i += n;
        }
    }

    fn process_tick(&mut self) {
        if self.tick >= self.speed.saturating_add(self.extra) {
            self.tick = 0;
            if self.row_delay > 0 {
                self.row_delay -= 1;
                self.fresh = false;
            } else {
                self.advance_row();
                self.extra = 0;
                self.fresh = true;
            }
        }
        if self.tick == 0 && self.fresh {
            let p = self.m.order(self.order);
            self.rows.read(&self.m, p, self.row, self.cells);
            for c in 0..CHANNELS {
                self.row_start(c);
            }
        }
        for c in 0..CHANNELS {
            self.channel_tick(c);
        }
        let mut sounding = 0;
        for v in 0..VOICES {
            if self.voices[v].active {
                sounding += 1;
                self.voice_tick(v);
            }
        }
        self.peak_voices = self.peak_voices.max(sounding);
        self.tick = self.tick.saturating_add(1);
    }

    fn advance_row(&mut self) {
        let rows = self.m.pattern(self.m.order(self.order)).0;
        let (order, row, new) = match self.next.take() {
            Some(j) => j,
            None if self.row + 1 >= rows => (self.order + 1, 0, true),
            None => (self.order, self.row + 1, false),
        };
        if new {
            self.go_to(order);
            for ch in self.ch.iter_mut() {
                (ch.loop_row, ch.loop_count) = (0, 0);
            }
        }
        let rows = self.m.pattern(self.m.order(self.order)).0;
        self.row = if row < rows { row } else { 0 };
    }

    /// The voice channel `c`'s effects act on.
    fn voice(&mut self, c: usize) -> Option<&mut Voice> {
        let v = self.ch[c].voice?;
        self.voices.get_mut(usize::from(v)).filter(|v| v.active)
    }

    /// The key goes up: the sustain loops let go, and the fade starts unless a volume envelope goes on by itself.
    fn key_off(m: &It<'_>, v: &mut Voice) {
        v.key_on = false;
        if let Some(i) = m.instrument_at(v.ins)
            && (!v.env_on[0] || envelope(m, i, 0).flags() & Envelope::LOOP != 0)
        {
            v.fading = true;
        }
    }

    /// What becomes of a note: 0 cut, 1 nothing, 2 key off, 3 fade.
    fn act(m: &It<'_>, v: &mut Voice, action: u8) {
        match action {
            0 => v.ending = true,
            2 => Self::key_off(m, v),
            3 => v.fading = true,
            _ => {}
        }
    }

    /// A voice for a new note: one free, or else the quietest of those behind.
    fn free_voice(&self) -> Option<usize> {
        self.voices.iter().position(|v| !v.active).or_else(|| {
            let loud = |v: &Voice| v.gains[0] + v.gains[1];
            (0..VOICES)
                .filter(|&i| self.voices[i].behind)
                .min_by(|&a, &b| loud(&self.voices[a]).total_cmp(&loud(&self.voices[b])))
        })
    }

    /// The sample and the note it plays at for `note` with instrument `n` (a sample number in sample mode).
    fn sample_for(&self, n: u8, note: u8) -> Option<(u8, u8)> {
        if !self.m.use_instruments {
            return Some((n, note));
        }
        let at = self.m.instrument_at(n)? + 0x40 + 2 * usize::from(note.min(119));
        Some((byte(self.m.d, at + 1), byte(self.m.d, at).min(119)))
    }

    /// Starts `note` on channel `c`. `offset`: the frame to start at.
    fn start(&mut self, c: usize, note: u8, offset: u32) {
        let m = self.m;
        let n = self.ch[c].ins;
        // What the channel's earlier notes do: the one playing by its new-note action, and duplicates of this one.
        let found = self.sample_for(n, note);
        let (sample, _) = found.unwrap_or((0, 0));
        let nna = self.ch[c].nna.take();
        for (i, v) in self.voices.iter_mut().enumerate() {
            if !v.active || usize::from(v.channel) != c {
                continue;
            }
            let current = self.ch[c].voice == Some(i as u8) && !v.behind;
            if let Some(at) = m
                .instrument_at(v.ins)
                .filter(|_| m.use_instruments && !m.old_instruments)
            {
                let same = match byte(m.d, at + 0x12) {
                    1 => v.note == note && v.ins == n,
                    2 => v.sample == sample && v.ins == n,
                    3 => v.ins == n,
                    _ => false,
                };
                if same {
                    Self::act(&m, v, [0, 2, 3][usize::from(byte(m.d, at + 0x13).min(2))]);
                }
            }
            if current {
                Self::act(&m, v, if m.use_instruments { nna.unwrap_or(v.nna) } else { 0 });
                v.behind = true;
            }
        }
        self.ch[c].voice = None;
        let Some((sample, plays)) = found else { return };
        let (Some(h), Some(&data)) = (m.sample_at(sample), m.samples.get(usize::from(sample).wrapping_sub(1))) else {
            return;
        };
        let Some(slot) = self.free_voice().filter(|_| data.len > 0) else {
            return;
        };
        let d = m.d;
        let flags = byte(d, h + 0x12);
        let span = |at: usize, on: u8| {
            let end = le32(d, at + 4).min(data.len);
            let start = le32(d, at).min(end);
            ((start, end), flags & on != 0 && end > start)
        };
        let ((l, lo), (s, so)) = (span(h + 0x34, 16), span(h + 0x40, 32));
        let ch = &mut self.ch[c];
        let mut v = Voice {
            active: true,
            channel: c as u8,
            ins: if m.use_instruments { n } else { 0 },
            sample,
            note,
            key_on: true,
            fade: 1_024,
            data,
            wide: flags & 2 != 0,
            loops: [l, s],
            looped: [lo, so],
            ping_pong: [flags & 64 != 0, flags & 128 != 0],
            pos: u64::from(if offset < data.len { offset } else { 0 }) << 32,
            volume: i32::from(byte(d, h + 0x13)).min(64),
            fixed_volume: f32::from(byte(d, h + 0x11).min(64)) / 64.0,
            freq: (le32(d, h + 0x3C).max(256) as f32 * exp2((f32::from(plays) - 60.0) / 12.0)).min(1_000_000.0),
            cutoff: 127,
            fresh: true,
            ..VOICE
        };
        if let Some(i) = m.instrument_at(v.ins) {
            if m.old_instruments {
                v.nna = byte(d, i + 0x1A);
                v.env_on = [byte(d, i + 0x11) & 1 != 0, false, false];
            } else {
                v.nna = byte(d, i + 0x11);
                v.fixed_volume *= f32::from(byte(d, i + 0x18).min(128)) / 128.0;
                for (e, on) in v.env_on.iter_mut().enumerate() {
                    *on = envelope(&m, i, e).flags() & Envelope::ON != 0;
                }
                let pan = byte(d, i + 0x19);
                if pan & 0x80 == 0 {
                    ch.pan = i32::from(pan).min(64);
                }
                for (at, kept) in [(0x3A, &mut ch.cutoff), (0x3B, &mut ch.resonance)] {
                    let f = byte(d, i + at);
                    if f & 0x80 != 0 {
                        *kept = Some(f & 0x7F);
                    }
                }
            }
        }
        let pan = byte(d, h + 0x2F);
        if pan & 0x80 != 0 {
            ch.pan = i32::from(pan & 0x7F).min(64);
        }
        v.pan = ch.pan;
        if let Some(i) = m.instrument_at(v.ins).filter(|_| !m.old_instruments) {
            // Higher notes further to one side.
            let (by, centre) = (byte(d, i + 0x16) as i8, byte(d, i + 0x17));
            v.pan = (v.pan + (i32::from(note) - i32::from(centre)) * i32::from(by) / 8).clamp(0, 64);
        }
        v.cutoff = ch.cutoff.unwrap_or(127);
        v.resonance = ch.resonance.unwrap_or(0);
        v.channel_volume = ch.volume;
        ch.voice = Some(slot as u8);
        ch.target = v.freq;
        ch.q_count = 0;
        if ch.vib_wave & 4 == 0 {
            ch.vib_pos = 0;
        }
        if ch.trem_wave & 4 == 0 {
            ch.trem_pos = 0;
        }
        self.voices[slot] = v;
    }

    /// The note, instrument and volume column of `cell`.
    fn trigger(&mut self, c: usize, cell: Cell) {
        let m = self.m;
        let slides = matches!(cell.effect, G | L) || (193..=202).contains(&cell.volume);
        let playing = self.voice(c).is_some();
        let other = cell.instrument != 0 && cell.instrument != self.ch[c].ins;
        if cell.instrument != 0 {
            self.ch[c].ins = cell.instrument;
        }
        let mut note = cell.note;
        if note == NOTE_NONE && other && self.ch[c].note != NOTE_NONE {
            // Another instrument alone plays the last note again.
            note = self.ch[c].note;
        }
        match note {
            0..=119 => {
                self.ch[c].note = note;
                let found = self.sample_for(self.ch[c].ins, note);
                if slides && playing {
                    // Slide there from where it is.
                    if let Some((h, plays)) = found.and_then(|(s, p)| Some((m.sample_at(s)?, p))) {
                        self.ch[c].target =
                            le32(m.d, h + 0x3C).max(256) as f32 * exp2((f32::from(plays) - 60.0) / 12.0);
                    }
                } else {
                    let offset = if cell.effect == O {
                        let ch = &mut self.ch[c];
                        u32::from(keep(&mut ch.o, cell.param)) << 8 | u32::from(ch.o_high) << 16
                    } else {
                        0
                    };
                    let kept = self.voice(c).map(|v| v.volume);
                    self.start(c, note, offset);
                    if cell.instrument == 0
                        && let (Some(volume), Some(v)) = (kept, self.voice(c))
                    {
                        // No instrument beside the note: the volume stays.
                        v.volume = volume;
                    }
                }
            }
            NOTE_NONE => {}
            NOTE_OFF => {
                if let Some(v) = self.voice(c) {
                    Self::key_off(&m, v);
                }
            }
            NOTE_CUT => {
                if let Some(v) = self.voice(c) {
                    v.ending = true;
                }
            }
            _ => {
                if let Some(v) = self.voice(c) {
                    v.fading = true;
                }
            }
        }
        if cell.instrument != 0
            && let Some(v) = self.voice(c)
            && let Some(h) = m.sample_at(v.sample)
        {
            v.volume = i32::from(byte(m.d, h + 0x13)).min(64);
            if slides && note < 120 {
                v.envelopes = [0; 3];
                (v.key_on, v.fading, v.fade) = (true, false, 1_024);
            }
        }
        match cell.volume {
            0..=64 => {
                if let Some(v) = self.voice(c) {
                    v.volume = i32::from(cell.volume);
                }
            }
            128..=192 => self.set_pan(c, i32::from(cell.volume) - 128),
            _ => {}
        }
    }

    fn set_pan(&mut self, c: usize, pan: i32) {
        let pan = pan.clamp(0, 64);
        self.ch[c].pan = pan;
        if let Some(v) = self.voice(c) {
            v.pan = pan;
        }
    }

    /// The volume column's sliding part: what it does to the volume (a–d), and the pitch (e, f), porta (g) and
    /// vibrato (h) done as the effects of that name.
    fn volume_column(&mut self, c: usize, tick0: bool) {
        let v = self.ch[c].cell.volume;
        let group = match v {
            65..=124 => (v - 65) / 10,
            193..=212 => 6 + (v - 193) / 10,
            _ => return,
        };
        let x = if v < 128 { (v - 65) % 10 } else { (v - 193) % 10 };
        match (group, tick0) {
            (0, true) | (1, true) | (2, false) | (3, false) => {
                let x = i32::from(keep(&mut self.ch[c].vol_slide, x));
                if let Some(v) = self.voice(c) {
                    v.volume = (v.volume + if group % 2 == 0 { x } else { -x }).clamp(0, 64);
                }
            }
            (4 | 5, false) => {
                let by = f32::from(keep(&mut self.ch[c].ef, x * 4)) * 4.0;
                self.bend(c, if group == 4 { -by } else { by });
            }
            (6, true) if x > 0 => {
                const SPEEDS: [u8; 10] = [0, 1, 4, 8, 16, 32, 64, 96, 128, 255];
                self.ch[c].g = SPEEDS[usize::from(x) % 10];
            }
            (6, false) => self.porta(c),
            (7, true) if x > 0 => (self.ch[c].vib_depth, self.ch[c].vib_fine) = (x, false),
            _ => {}
        }
    }

    fn bend(&mut self, c: usize, by: f32) {
        let m = self.m;
        if let Some(v) = self.voice(c) {
            v.freq = m.slide(v.freq, by);
        }
    }

    fn porta(&mut self, c: usize) {
        let (m, target) = (self.m, self.ch[c].target);
        let speed = if m.link_g { self.ch[c].ef } else { self.ch[c].g };
        if let Some(v) = self.voice(c).filter(|_| target > 0.0) {
            let by = f32::from(speed) * 4.0;
            v.freq = if v.freq < target {
                m.slide(v.freq, by).min(target)
            } else {
                m.slide(v.freq, -by).max(target)
            };
        }
    }

    /// E or F with its memory: on a row's first tick the fine ones (`Fx`, `Ex` quarter steps), after it the others.
    fn slide_pitch(&mut self, c: usize, down: bool, tick0: bool) {
        let p = self.ch[c].ef;
        let by = match (p >> 4, tick0) {
            (15, true) => f32::from(p & 15) * 4.0,
            (14, true) => f32::from(p & 15),
            (0..=13, false) => f32::from(p) * 4.0,
            _ => return,
        };
        self.bend(c, if down { -by } else { by });
    }

    fn slide_volume(&mut self, c: usize, tick0: bool) {
        let by = slide_by(self.ch[c].d, tick0);
        if let Some(v) = self.voice(c) {
            v.volume = (v.volume + by).clamp(0, 64);
        }
    }

    fn row_start(&mut self, c: usize) {
        let mut cell = self.cells[c];
        let ch = &mut self.ch[c];
        if cell.effect == S {
            cell.param = keep(&mut ch.s, cell.param);
        }
        ch.cell = CellNow {
            effect: cell.effect,
            param: cell.param,
            volume: cell.volume,
        };
        ch.delayed = None;
        let p = cell.param;
        if ch.muted {
            // Only what moves the whole song counts.
            if !matches!(cell.effect, A | B | C | T | V | W | S) {
                return;
            }
        } else if cell.effect == S && p >> 4 == 0xD {
            ch.delayed = Some(cell);
        } else {
            self.trigger(c, cell);
            self.volume_column(c, true);
        }
        let ch = &mut self.ch[c];
        match cell.effect {
            A if p > 0 => self.speed = p,
            B => self.next = Some((usize::from(p), self.next.filter(|n| n.2).map_or(0, |n| n.1), true)),
            C => {
                let order = self.next.filter(|n| n.2).map_or(self.order + 1, |n| n.0);
                self.next = Some((order, u16::from(p), true));
            }
            D | K | L => {
                keep(&mut ch.d, p);
                self.slide_volume(c, true);
            }
            E | F => {
                keep(&mut ch.ef, p);
                self.slide_pitch(c, cell.effect == E, true);
            }
            G => {
                let memory = if self.m.link_g { &mut ch.ef } else { &mut ch.g };
                keep(memory, p);
            }
            H | U => {
                if p >> 4 != 0 {
                    ch.vib_speed = p >> 4;
                }
                if p & 15 != 0 {
                    (ch.vib_depth, ch.vib_fine) = (p & 15, cell.effect == U);
                }
            }
            I => {
                keep(&mut ch.tremor, p);
            }
            J => {
                keep(&mut ch.arp, p);
            }
            M if p <= 64 => ch.volume = i32::from(p),
            N => {
                let by = slide_by(keep(&mut ch.n, p), true);
                ch.volume = (ch.volume + by).clamp(0, 64);
            }
            P => {
                keep(&mut ch.p, p);
                self.slide_pan(c, true);
            }
            Q => {
                keep(&mut ch.q, p);
            }
            R => keep_halves(&mut ch.trem, p),
            S => self.special(c, p),
            T => {
                if keep(&mut ch.t, p) >= 0x20 {
                    self.tempo = ch.t;
                }
            }
            V if p <= 128 => self.global = i32::from(p),
            W => {
                let by = slide_by(keep(&mut ch.w, p), true);
                self.global = (self.global + by).clamp(0, 128);
            }
            X => self.set_pan(c, (i32::from(p) * 64 + 127) / 255),
            Y => keep_halves(&mut ch.panb, p),
            Z => {
                // The tracker's default macros: 00–7F the filter's cutoff (or its resonance, `SF1`), 80–8F resonance.
                let cutoff = p < 0x80 && ch.macro_n == 0;
                match p {
                    0..0x80 if ch.macro_n == 0 => ch.cutoff = Some(p),
                    0..0x80 if ch.macro_n == 1 => ch.resonance = Some(p),
                    0x80..0x90 => ch.resonance = Some((p & 15) * 8),
                    _ => {}
                }
                let (cut, res) = (ch.cutoff, ch.resonance);
                if let Some(v) = self.voice(c) {
                    if cutoff {
                        v.cutoff = cut.unwrap_or(127);
                    }
                    v.resonance = res.unwrap_or(v.resonance);
                }
            }
            _ => {}
        }
    }

    /// `Sxy`.
    fn special(&mut self, c: usize, p: u8) {
        let m = self.m;
        let (x, y) = (p >> 4, p & 15);
        let ch = &mut self.ch[c];
        match x {
            3 => ch.vib_wave = y,
            4 => ch.trem_wave = y,
            5 => ch.panb_wave = y,
            6 => self.extra = self.extra.saturating_add(y),
            7 => match y {
                0..=2 => {
                    for v in self.voices.iter_mut() {
                        if v.active && v.behind && usize::from(v.channel) == c {
                            Self::act(&m, v, [0, 2, 3][usize::from(y)]);
                        }
                    }
                }
                3..=6 => {
                    if let Some(v) = self.voice(c) {
                        v.nna = y - 3;
                    } else {
                        self.ch[c].nna = Some(y - 3);
                    }
                }
                7..=12 => {
                    if let Some(v) = self.voice(c) {
                        v.env_on[usize::from((y - 7) / 2)] = y % 2 == 0;
                    }
                }
                _ => {}
            },
            8 if !ch.muted => self.set_pan(c, (i32::from(y) * 64 + 7) / 15),
            9 if y == 1 && !ch.muted => self.set_pan(c, 32),
            0xA => ch.o_high = y,
            0xB if y == 0 => ch.loop_row = self.row,
            0xB => {
                if ch.loop_count == 0 {
                    ch.loop_count = y;
                    self.next = Some((self.order, ch.loop_row, false));
                } else {
                    ch.loop_count -= 1;
                    if ch.loop_count > 0 {
                        self.next = Some((self.order, ch.loop_row, false));
                    } else {
                        // The next loop without its own start begins after this one.
                        ch.loop_row = self.row + 1;
                    }
                }
            }
            0xE if self.row_delay == 0 => self.row_delay = y,
            0xF => ch.macro_n = y,
            _ => {}
        }
    }

    /// `Pxy`: right by y, left by x; with an F beside it, at once.
    fn slide_pan(&mut self, c: usize, tick0: bool) {
        let by = -slide_by(self.ch[c].p, tick0);
        if by != 0 {
            let pan = self.voice(c).map(|v| v.pan).unwrap_or(self.ch[c].pan);
            self.set_pan(c, pan + by);
        }
    }

    /// A channel's effects for this tick (the row's own start was done by `row_start`).
    fn channel_tick(&mut self, c: usize) {
        let tick = self.tick;
        let later = tick > 0;
        if let Some(cell) = self.ch[c].delayed
            && tick == (cell.param & 15).max(1)
        {
            self.ch[c].delayed = None;
            self.trigger(c, cell);
            self.volume_column(c, true);
        }
        let old = self.m.old_effects;
        {
            let ch = &mut self.ch[c];
            (ch.vibrato, ch.arpeggio, ch.tremolo, ch.panbrello, ch.silent) = (0.0, 0.0, 0, 0, false);
        }
        let CellNow { effect, param, volume } = self.ch[c].cell;
        if effect == 0 && volume == VOL_NONE {
            return;
        }
        if later && !self.ch[c].muted {
            self.volume_column(c, false);
        }
        if matches!(effect, H | U | K) || (203..=212).contains(&volume) {
            let ch = &mut self.ch[c];
            // Old effects: twice as deep, and still on a row's first tick.
            let depth = f32::from(ch.vib_depth) * if ch.vib_fine { 1.0 } else { 4.0 } * if old { 2.0 } else { 1.0 };
            if later || !old {
                ch.vib_pos = ch.vib_pos.wrapping_add(ch.vib_speed * 4);
            }
            ch.vibrato = wave(ch.vib_wave, ch.vib_pos, &mut self.noise) * depth;
        }
        let ch = &mut self.ch[c];
        match effect {
            D | K if later => self.slide_volume(c, false),
            L if later => {
                self.porta(c);
                self.slide_volume(c, false);
            }
            G if later => self.porta(c),
            E | F if later => self.slide_pitch(c, effect == E, false),
            I => {
                let (mut on, mut off) = (ch.tremor >> 4, ch.tremor & 15);
                if old {
                    (on, off) = (on + 1, off + 1);
                }
                let (on, off) = (on.max(1), off.max(1));
                ch.silent = ch.tremor_count % (on + off) >= on;
                ch.tremor_count = (ch.tremor_count + 1) % (on + off);
            }
            J => {
                let by = [0, ch.arp >> 4, ch.arp & 15][usize::from(tick % 3)];
                ch.arpeggio = f32::from(by) / 12.0;
            }
            N if later => ch.volume = (ch.volume + slide_by(ch.n, false)).clamp(0, 64),
            P if later => self.slide_pan(c, false),
            Q => self.retrigger(c),
            R => {
                let depth = f32::from(ch.trem & 15) * 2.0;
                ch.tremolo = (wave(ch.trem_wave, ch.trem_pos, &mut self.noise) * depth) as i32;
                ch.trem_pos = ch.trem_pos.wrapping_add((ch.trem >> 4) * 4);
            }
            S if param >> 4 == 0xC && tick == (param & 15).max(1) => {
                if let Some(v) = self.voice(c) {
                    v.ending = true;
                }
            }
            T if later && ch.t < 0x20 => {
                let by = ch.t & 15;
                self.tempo = if ch.t < 0x10 {
                    self.tempo.saturating_sub(by).max(32)
                } else {
                    self.tempo.saturating_add(by)
                };
            }
            W if later => self.global = (self.global + slide_by(ch.w, false)).clamp(0, 128),
            Y => {
                let depth = f32::from(ch.panb & 15) * 2.0;
                ch.panbrello = (wave(ch.panb_wave, ch.panb_pos, &mut self.noise) * depth) as i32;
                ch.panb_pos = ch.panb_pos.wrapping_add(ch.panb >> 4);
            }
            _ => {}
        }
    }

    /// `Qxy`: the sample again every y ticks, louder or softer by x.
    fn retrigger(&mut self, c: usize) {
        let ch = &mut self.ch[c];
        let (x, y) = (ch.q >> 4, (ch.q & 15).max(1));
        let due = ch.q_count >= y;
        ch.q_count = if due { 1 } else { ch.q_count + 1 };
        if !due {
            return;
        }
        // As in the tracker, a sample that has played to its end stays silent.
        if let Some(v) = self.voice(c) {
            (v.pos, v.backwards) = (0, false);
            let now = v.volume;
            v.volume = match x {
                1..=5 => now - (1 << (x - 1)),
                6 => now * 2 / 3,
                7 => now / 2,
                9..=0xD => now + (1 << (x - 9)),
                0xE => now * 3 / 2,
                0xF => now * 2,
                _ => now,
            }
            .clamp(0, 64);
        }
    }

    /// A voice's envelopes, fade, vibrato and filter for this tick, as its step and gains.
    fn voice_tick(&mut self, i: usize) {
        let m = self.m;
        let v = &mut self.voices[i];
        let ch = &self.ch[usize::from(v.channel) & (CHANNELS - 1)];
        let mut semis = 0.0f32;
        let (mut tremolo, mut panbrello, mut silent) = (0, 0, false);
        if !v.behind {
            v.channel_volume = ch.volume;
            (tremolo, panbrello, silent) = (ch.tremolo, ch.panbrello, ch.silent);
            // In octaves × 768 until the last line.
            semis = ch.vibrato + ch.arpeggio * 768.0;
        }
        let mut level = 1.0f32;
        let mut pan = v.pan + panbrello;
        let mut cutoff = f32::from(v.cutoff);
        if let Some(at) = m.instrument_at(v.ins) {
            if v.env_on[0] {
                let (value, next, over) = if m.old_instruments {
                    old_envelope(m.d, at, v.envelopes[0], v.key_on)
                } else {
                    let e = envelope(&m, at, 0);
                    let (next, over) = e.advance(v.envelopes[0], v.key_on);
                    (e.value(v.envelopes[0]), next, over)
                };
                level = value.max(0.0) / 64.0;
                v.envelopes[0] = next;
                if over {
                    // The end: silence ends the note, anything else starts its fade.
                    v.fading = true;
                    v.ending |= value <= 0.0;
                }
            }
            if v.env_on[1] {
                let e = envelope(&m, at, 1);
                let by = e.value(v.envelopes[1]) as i32;
                pan += by * (32 - (pan - 32).abs()).max(0) / 32;
                v.envelopes[1] = e.advance(v.envelopes[1], v.key_on).0;
            }
            if v.env_on[2] {
                let e = envelope(&m, at, 2);
                let value = e.value(v.envelopes[2]);
                if e.flags() & Envelope::FILTER != 0 {
                    cutoff *= (value + 32.0) / 64.0;
                    v.filtered = true;
                } else {
                    // Half semitones.
                    semis += value * 32.0;
                }
                v.envelopes[2] = e.advance(v.envelopes[2], v.key_on).0;
            }
            if v.fading {
                let by = if m.old_instruments {
                    2 * le16(m.d, at + 0x18)
                } else {
                    le16(m.d, at + 0x14)
                };
                v.fade = (v.fade - by.min(1_024) as i32).max(0);
                v.ending |= v.fade == 0;
            }
        }
        // The sample's own vibrato.
        if let Some(h) = m.sample_at(v.sample) {
            let (speed, depth, rate) = (byte(m.d, h + 0x4C), byte(m.d, h + 0x4D), byte(m.d, h + 0x4E));
            if depth > 0 {
                v.vib_depth = (v.vib_depth + u32::from(rate)).min(u32::from(depth) << 8);
                let kind = byte(m.d, h + 0x4F);
                semis += wave(kind, v.vib_pos, &mut self.noise) * (v.vib_depth >> 8) as f32;
                v.vib_pos = v.vib_pos.wrapping_add(speed);
            }
        }
        let freq = if semis == 0.0 {
            v.freq
        } else {
            v.freq * exp2(semis / 768.0)
        };
        v.step = ((freq / SAMPLE_RATE).min(4_096.0) * 4_294_967_296.0) as u64;
        v.filtered |= v.cutoff < 127 || v.resonance > 0;
        if v.filtered {
            v.coefs = filter(cutoff, v.resonance);
        }
        let volume = (v.volume + tremolo).clamp(0, 64);
        let gain = if silent || v.ending {
            0.0
        } else {
            self.gain * level * v.fixed_volume * (volume * v.channel_volume) as f32 / 4_096.0 * v.fade as f32 / 1_024.0
                * self.global as f32
                / 128.0
        };
        let pan = pan.clamp(0, 64) as f32 / 64.0;
        v.gains = [gain * (1.0 - pan), gain * pan];
        if v.fresh {
            // An attack isn't softened.
            (v.now, v.fresh) = (v.gains, false);
        }
    }
}

/// Envelope `n` (volume, panning, pitch) of the instrument at `at`.
fn envelope<'a>(m: &It<'a>, at: usize, n: usize) -> Envelope<'a> {
    let from = at + 0x130 + 82 * n;
    Envelope(m.d.get(from..from + 82).unwrap_or(&[]))
}

/// The volume envelope of an instrument of before version 2, a value a tick: the one now, the next tick, and whether
/// it is past its end.
fn old_envelope(d: &[u8], at: usize, tick: u16, key_on: bool) -> (f32, u16, bool) {
    let flags = byte(d, at + 0x11);
    let node = |i: usize| u16::from(byte(d, at + 0x1F8 + 2 * usize::from(byte(d, at + i)).min(24)));
    let value = f32::from(byte(d, at + 0x130 + usize::from(tick.min(199))).min(64));
    let (from, to) = if flags & 4 != 0 && key_on {
        (node(0x14), node(0x15))
    } else if flags & 2 != 0 {
        (node(0x12), node(0x13))
    } else {
        let over = tick >= 199 || byte(d, at + 0x130 + usize::from(tick) + 1) == 0xFF;
        return (value, if over { tick } else { tick + 1 }, over);
    };
    (value, if tick >= to { from } else { tick + 1 }, false)
}

/// The resonant low-pass filter's three factors for a cutoff and resonance of 0–127.
fn filter(cutoff: f32, resonance: u8) -> [f32; 3] {
    let hz = (110.0 * exp2(0.25 + cutoff / 24.0)).clamp(20.0, 0.45 * SAMPLE_RATE);
    let r = SAMPLE_RATE / (core::f32::consts::TAU * hz);
    // 24 dB of resonance over the range, as a factor of 2's powers.
    let damp = exp2(-f32::from(resonance) * (24.0 / 128.0) / 6.020_6);
    let (d, e) = (damp * r + damp - 1.0, r * r);
    let all = 1.0 / (1.0 + d + e);
    [all, (d + e + e) * all, -e * all]
}

/// Mixes voice `v` into `l` and `r`, with a loop for its sample's width.
fn mix(d: &[u8], v: &mut Voice, l: &mut [f32], r: &mut [f32]) {
    let from = v.data.at as usize;
    let data = |bytes: usize| d.get(from..from + v.data.len as usize * bytes).unwrap_or(&[]);
    if v.wide {
        let data = data(2).as_chunks::<2>().0;
        run(v, l, r, |i| {
            data.get(i as usize)
                .map_or(0.0, |&s| f32::from(i16::from_le_bytes(s)) * (1.0 / 32_768.0))
        });
    } else {
        let data = data(1);
        run(v, l, r, |i| {
            data.get(i as usize)
                .map_or(0.0, |&s| f32::from(s as i8) * (1.0 / 128.0))
        });
    }
    if v.ending {
        v.active = false;
    }
}

#[inline(always)]
fn run(v: &mut Voice, l: &mut [f32], r: &mut [f32], fetch: impl Fn(u32) -> f32) {
    // The loop in force: the sustain loop while the key is down.
    let which = usize::from(v.looped[1] && v.key_on);
    let (looped, back) = (v.looped[which], v.ping_pong[which]);
    let (start, end) = if looped { v.loops[which] } else { (0, v.data.len) };
    let per = 1.0 / l.len().max(1) as f32;
    let [mut gl, mut gr] = v.now;
    let (dl, dr) = ((v.gains[0] - gl) * per, (v.gains[1] - gr) * per);
    let silent = v.now == [0.0; 2] && v.gains == [0.0; 2];
    let (mut pos, step) = (v.pos, v.step);
    let [a0, b1, b2] = v.coefs;
    let [mut y1, mut y2] = v.y;
    for (lo, ro) in l.iter_mut().zip(r.iter_mut()) {
        let i = (pos >> 32) as u32;
        if !silent {
            let t = (pos as u32) as f32 * (1.0 / 4_294_967_296.0);
            let next = if i + 1 < end {
                i + 1
            } else if looped && !back {
                start
            } else {
                i
            };
            let a = fetch(i);
            let mut x = a + (fetch(next) - a) * t;
            if v.filtered {
                x = x * a0 + y1 * b1 + y2 * b2;
                // A resonance can't run away.
                x = crate::dsp::fastmath::clamp(x, -4.0, 4.0);
                (y2, y1) = (y1, x);
            }
            *lo += x * gl;
            *ro += x * gr;
            gl += dl;
            gr += dr;
        }
        if v.backwards {
            let first = u64::from(start) << 32;
            pos = pos.saturating_sub(step);
            if pos <= first {
                (pos, v.backwards) = (first, false);
            }
        } else {
            pos += step;
            let i = (pos >> 32) as u32;
            if i >= end {
                if !looped {
                    v.active = false;
                    break;
                } else if back {
                    (pos, v.backwards) = (u64::from(end - 1) << 32, true);
                } else {
                    pos = u64::from(start + (i - end) % (end - start)) << 32 | (pos & 0xFFFF_FFFF);
                }
            }
        }
    }
    v.pos = pos;
    v.y = [y1, y2];
    v.now = v.gains;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// A sample for the test builder.
    #[derive(Clone)]
    struct Smp {
        frames: Vec<i16>,
        wide: bool,
        /// Compressed: `Some(twice)`.
        packed: Option<bool>,
        convert: u8,
        flags: u8,
        looped: (u32, u32),
        sustain: (u32, u32),
        volume: u8,
        rate: u32,
        /// Speed, depth, rate.
        vibrato: [u8; 3],
    }

    /// A square wave of 32 frames, looped: 261.6 Hz at C-5.
    fn square() -> Smp {
        Smp {
            frames: (0..32).map(|i| if i < 16 { 16_384 } else { -16_384 }).collect(),
            wide: true,
            packed: None,
            convert: 1,
            flags: 16,
            looped: (0, 32),
            sustain: (0, 0),
            volume: 64,
            rate: 8_372,
            vibrato: [0; 3],
        }
    }

    /// An envelope: flags, nodes (tick, value), loop and sustain loop (nodes).
    type Env = (u8, Vec<(u16, i8)>, [u8; 4]);

    #[derive(Clone, Default)]
    struct Ins {
        nna: u8,
        duplicate: [u8; 2],
        fade: u16,
        envelopes: [Env; 3],
        cutoff: u8,
        resonance: u8,
        sample: u8,
    }

    fn ins() -> Ins {
        Ins {
            sample: 1,
            ..Ins::default()
        }
    }

    const C5: u8 = 60;

    fn note(note: u8, instrument: u8) -> Cell {
        Cell {
            note,
            instrument,
            ..Cell::EMPTY
        }
    }

    fn with(cell: Cell, effect: u8, param: u8) -> Cell {
        Cell { effect, param, ..cell }
    }

    /// Writes codes of a compressed sample (the reverse of `unpack`), always in the fewest bits.
    fn pack(frames: &[i16], wide: bool, twice: bool) -> Vec<u8> {
        let (top, short, apart) = if wide { (17u32, 4u32, 16i64) } else { (9, 3, 8) };
        let mut out = Vec::new();
        for block in frames.chunks(if wide { 0x4000 } else { 0x8000 }) {
            let mut bits: Vec<bool> = Vec::new();
            let mut put = |v: i64, n: u32| bits.extend((0..n).map(|i| v >> i & 1 != 0));
            let border = |w: u32| (((1i64 << (top - 1)) - 1) >> (top - w)) - apart / 2;
            let (mut width, mut last, mut last_diff) = (top, 0i64, 0i64);
            for &f in block {
                let f = if wide { i64::from(f) } else { i64::from(f >> 8) };
                let half = 1i64 << (top - 2);
                let wrap = |v: i64| (v + half).rem_euclid(2 * half) - half;
                let diff = wrap(f - last);
                let v = if twice { wrap(diff - last_diff) } else { diff };
                (last, last_diff) = (f, diff);
                let fits = |w: u32| {
                    let h = 1i64 << (w.min(top - 1) - 1);
                    let code = v & ((1 << w) - 1);
                    (-h..h).contains(&v)
                        && match w {
                            w if w < 7 => v != -h,
                            w if w < top => !(border(w) + 1..=border(w) + apart).contains(&code),
                            _ => true,
                        }
                };
                let need = (1..=top).find(|&w| fits(w)).unwrap();
                if need != width {
                    let n = i64::from(if need < width { need } else { need - 1 });
                    if width < 7 {
                        put(1 << (width - 1), width);
                        put(n - 1, short);
                    } else if width < top {
                        put(border(width) + n, width);
                    } else {
                        put(1 << (top - 1) | i64::from(need - 1), width);
                    }
                    width = need;
                }
                put(v & ((1 << width.min(top - 1)) - 1), width);
            }
            let bytes: Vec<u8> = bits
                .chunks(8)
                .map(|c| c.iter().enumerate().fold(0, |b, (i, &x)| b | u8::from(x) << i))
                .collect();
            out.extend((bytes.len() as u16).to_le_bytes());
            out.extend(bytes);
        }
        out
    }

    const INSTRUMENTS: u16 = 4;
    const LINEAR: u16 = 8;

    /// Patterns: their rows, and cells as (row, channel, cell).
    type Pattern = (u16, Vec<(u16, u8, Cell)>);

    fn module(flags: u16, instruments: &[Ins], samples: &[Smp], patterns: &[Pattern], orders: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 0xC0];
        d[..4].copy_from_slice(b"IMPM");
        d[4..8].copy_from_slice(b"Test");
        let counts = [orders.len(), instruments.len(), samples.len(), patterns.len()];
        for (i, n) in counts.iter().enumerate() {
            d[0x20 + 2 * i] = *n as u8;
        }
        d[0x28..0x2C].copy_from_slice(&[0x14, 0x02, 0x14, 0x02]);
        d[0x2C..0x2E].copy_from_slice(&(flags | 1).to_le_bytes());
        d[0x30..0x34].copy_from_slice(&[128, 128, 6, 125]);
        d[0x40..0x80].fill(32);
        d[0x80..0xC0].fill(64);
        d.extend(orders);
        let mut pointer = d.len();
        d.resize(pointer + 4 * (counts[1] + counts[2] + counts[3]), 0);
        let mut place = |d: &mut Vec<u8>, what: Vec<u8>| {
            let at = d.len() as u32;
            d[pointer..pointer + 4].copy_from_slice(&at.to_le_bytes());
            pointer += 4;
            d.extend(what);
        };
        for i in instruments {
            let mut b = vec![0u8; 554];
            b[..4].copy_from_slice(b"IMPI");
            b[0x11..0x14].copy_from_slice(&[i.nna, i.duplicate[0], i.duplicate[1]]);
            b[0x14..0x16].copy_from_slice(&i.fade.to_le_bytes());
            b[0x17..0x1A].copy_from_slice(&[60, 128, 0x80 | 32]);
            b[0x3A..0x3C].copy_from_slice(&[i.cutoff, i.resonance]);
            for n in 0..120 {
                b[0x40 + 2 * n..0x42 + 2 * n].copy_from_slice(&[n as u8, i.sample]);
            }
            for (e, (flags, nodes, loops)) in i.envelopes.iter().enumerate() {
                let at = 0x130 + 82 * e;
                b[at..at + 2].copy_from_slice(&[*flags, nodes.len() as u8]);
                b[at + 2..at + 6].copy_from_slice(loops);
                for (n, (tick, v)) in nodes.iter().enumerate() {
                    b[at + 6 + 3 * n] = *v as u8;
                    b[at + 7 + 3 * n..at + 9 + 3 * n].copy_from_slice(&tick.to_le_bytes());
                }
            }
            place(&mut d, b);
        }
        let mut headers = Vec::new();
        for s in samples {
            headers.push(d.len());
            let mut b = vec![0u8; 80];
            b[..4].copy_from_slice(b"IMPS");
            let packed = if s.packed.is_some() { 8 } else { 0 };
            b[0x11..0x14].copy_from_slice(&[64, s.flags | 1 | (u8::from(s.wide) * 2) | packed, s.volume]);
            b[0x2E] = s.convert | if s.packed == Some(true) { 4 } else { 0 };
            let sides = if s.flags & 4 != 0 { 2 } else { 1 };
            let numbers = [
                (s.frames.len() / sides) as u32,
                s.looped.0,
                s.looped.1,
                s.rate,
                s.sustain.0,
                s.sustain.1,
            ];
            for (i, n) in numbers.iter().enumerate() {
                b[0x30 + 4 * i..0x34 + 4 * i].copy_from_slice(&n.to_le_bytes());
            }
            b[0x4C..0x4F].copy_from_slice(&s.vibrato);
            place(&mut d, b);
        }
        for (rows, cells) in patterns {
            let mut p = Vec::new();
            for r in 0..*rows {
                for (_, c, cell) in cells.iter().filter(|x| x.0 == r) {
                    p.extend([0x80 | (c + 1), 15, cell.note, cell.instrument, cell.volume]);
                    p.extend([cell.effect, cell.param]);
                }
                p.push(0);
            }
            let mut b = (p.len() as u16).to_le_bytes().to_vec();
            b.extend(rows.to_le_bytes());
            b.extend([0; 4]);
            b.extend(p);
            place(&mut d, b);
        }
        for (s, h) in samples.iter().zip(headers) {
            let at = d.len() as u32;
            d[h + 0x48..h + 0x4C].copy_from_slice(&at.to_le_bytes());
            if let Some(twice) = s.packed {
                d.extend(pack(&s.frames, s.wide, twice));
            } else if s.wide {
                d.extend(s.frames.iter().flat_map(|f| f.to_le_bytes()));
            } else {
                d.extend(
                    s.frames
                        .iter()
                        .map(|&f| (f >> 8) as u8 ^ if s.convert & 1 == 0 { 0x80 } else { 0 }),
                );
            }
        }
        d
    }

    /// The module's sound (left, right), `seconds` long or to its end.
    fn play(file: &[u8], seconds: f32) -> (Vec<(f32, f32)>, usize) {
        let mut mem = file.to_vec();
        mem.resize(file.len() + 400_000, 0);
        let mut state = Box::new(ItState::new());
        let mut p = ItPlayer::new(&mut mem, file.len(), &mut state).expect("a module");
        let mut out = Vec::new();
        while out.len() < (seconds * SAMPLE_RATE) as usize && !p.ended() {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut l, &mut r);
            out.extend(l.iter().zip(&r).map(|(&a, &b)| (a, b)));
        }
        (out, usize::from(p.peak_voices))
    }

    fn rms(x: &[(f32, f32)]) -> f32 {
        libm::sqrtf(x.iter().map(|s| s.0 * s.0 + s.1 * s.1).sum::<f32>() / x.len() as f32)
    }

    /// The pitch, by its rises through zero.
    fn hz(x: &[(f32, f32)]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1].0 <= 0.0 && x[i].0 > 0.0).collect();
        (ups.len() - 1) as f32 * SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    /// Samples of tick `t` (at tempo 125: 960 each).
    fn ticks(x: &[(f32, f32)], from: usize, to: usize) -> &[(f32, f32)] {
        &x[from * 960..to * 960]
    }

    /// One pattern of 16 rows, played once.
    fn song(flags: u16, i: &[Ins], s: &[Smp], cells: &[(u16, u8, Cell)]) -> Vec<u8> {
        module(flags, i, s, &[(16, cells.to_vec())], &[0, 255])
    }

    // REQ: ENG-10
    #[test]
    fn notes_sound_at_their_pitch_for_the_length_of_the_song() {
        for (n, want) in [(C5, 261.6), (C5 + 12, 523.25), (C5 - 5, 196.0)] {
            let file = song(LINEAR, &[], &[square()], &[(0, 0, note(n, 1))]);
            assert_eq!(play(&file, 1.5).1, 1);
            let x = play(&file, 9.0).0;
            // 16 rows of 6 ticks of 20 ms.
            assert!((x.len() as f32 / SAMPLE_RATE - 1.92).abs() < 0.03, "{}", x.len());
            assert!((hz(&x) - want).abs() < want * 0.005, "{} for {want}", hz(&x));
            // Half scale, in the middle, times the gain.
            assert!((rms(&x) - 0.5 * 0.5 * 0.7 * 1.414).abs() < 0.02, "{}", rms(&x));
        }
    }

    // REQ: ENG-10
    #[test]
    fn compressed_samples_are_the_same_as_plain_ones() {
        // Loud noise, a quiet part and a ramp: codes of every width, over more than one block.
        let mut noise = 1u32;
        let frames: Vec<i16> = (0..40_000i32)
            .map(|i| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let r = (noise >> 16) as i16;
                match i / 3_000 % 4 {
                    0 => r,
                    1 => r >> 6,
                    2 => (i * 8) as i16,
                    _ => r >> (i % 16),
                }
            })
            .collect();
        for wide in [false, true] {
            for twice in [false, true] {
                let mut mem = pack(&frames, wide, twice);
                let len = mem.len();
                mem.push(0xAA);
                let mut out = vec![0u8; frames.len() * if wide { 2 } else { 1 }];
                assert_eq!(unpack(&mem, &mut out, wide, twice), [0xAA], "the data after it");
                for (i, &f) in frames.iter().enumerate() {
                    if wide {
                        assert_eq!(i16::from_le_bytes([out[2 * i], out[2 * i + 1]]), f, "{i} {twice}");
                    } else {
                        assert_eq!(out[i] as i8, (f >> 8) as i8, "{i} {twice}");
                    }
                }
                // Cut short: no panic, and silence where there is nothing.
                unpack(&mem[..len / 3], &mut out, wide, twice);
                assert!(out[out.len() - 100..].iter().all(|&b| b == 0));
            }
        }
        let plain = play(&song(LINEAR, &[], &[square()], &[(0, 0, note(C5, 1))]), 0.5).0;
        for twice in [false, true] {
            let s = Smp {
                packed: Some(twice),
                ..square()
            };
            assert_eq!(play(&song(LINEAR, &[], &[s], &[(0, 0, note(C5, 1))]), 0.5).0, plain);
        }
    }

    // REQ: ENG-10
    #[test]
    fn eight_bit_unsigned_and_stereo_samples() {
        let plain = play(&song(LINEAR, &[], &[square()], &[(0, 0, note(C5, 1))]), 0.5).0;
        let stereo = |l: i16, r: i16| {
            let side = |g: i16| square().frames.iter().map(move |&f| f / 4 * g).collect::<Vec<_>>();
            [side(l), side(r)].concat()
        };
        let kinds = [
            Smp {
                wide: false,
                ..square()
            },
            Smp {
                wide: false,
                convert: 0,
                ..square()
            },
            Smp {
                frames: stereo(6, 2),
                flags: 16 | 4,
                ..square()
            },
            Smp {
                frames: stereo(6, 2),
                flags: 16 | 4,
                wide: false,
                ..square()
            },
        ];
        for (i, s) in kinds.iter().enumerate() {
            let x = play(&song(LINEAR, &[], std::slice::from_ref(s), &[(0, 0, note(C5, 1))]), 0.5).0;
            let far = x.iter().zip(&plain).map(|(a, b)| (a.0 - b.0).abs()).fold(0.0, f32::max);
            assert!(far < 1e-3, "kind {i}: {far}");
        }
    }

    // REQ: ENG-10
    #[test]
    fn a_new_note_acts_on_the_one_before_as_the_instrument_says() {
        let second = |nna, fade, duplicate| {
            let i = Ins {
                nna,
                fade,
                duplicate,
                ..ins()
            };
            let cells = [(0, 0, note(C5, 1)), (4, 0, note(C5 + 7, 1))];
            play(&song(LINEAR | INSTRUMENTS, &[i], &[square()], &cells), 1.8)
        };
        let alone = rms(ticks(&second(0, 0, [0, 0]).0, 60, 80));
        // Cut: one voice's sound. Continue: two.
        assert!((alone - 0.247).abs() < 0.01, "{alone}");
        let (x, voices) = second(1, 0, [0, 0]);
        assert_eq!(voices, 2);
        assert!((rms(ticks(&x, 60, 80)) / alone - 1.414).abs() < 0.1);
        // Fade: both at first, one after 1024 / 32 ticks.
        let x = second(3, 32, [0, 0]).0;
        assert!(rms(ticks(&x, 25, 28)) > 1.25 * alone);
        assert!((rms(ticks(&x, 60, 80)) / alone - 1.0).abs() < 0.02);
        // Key off without an envelope fades too.
        assert!((rms(ticks(&second(2, 32, [0, 0]).0, 60, 80)) / alone - 1.0).abs() < 0.02);
        // Continue, but a duplicate (of the instrument) is cut.
        assert!((rms(ticks(&second(1, 0, [3, 0]).0, 60, 80)) / alone - 1.0).abs() < 0.02);
    }

    // REQ: ENG-10
    #[test]
    fn notes_behind_can_be_stopped_and_voices_never_run_out() {
        let i = Ins { nna: 1, ..ins() };
        let stop = with(Cell::EMPTY, S, 0x70);
        let cells = [(0, 0, note(C5, 1)), (2, 0, note(C5 + 7, 1)), (4, 0, stop)];
        let x = play(
            &song(LINEAR | INSTRUMENTS, std::slice::from_ref(&i), &[square()], &cells),
            1.8,
        )
        .0;
        assert!(rms(ticks(&x, 14, 22)) > 1.3 * rms(ticks(&x, 40, 60)));
        // 16 channels, a note on every row, none ever ending: 256 notes for 64 voices.
        let many: Vec<_> = (0..16u16)
            .flat_map(|r| (0..16u8).map(move |c| (r, c, note(40 + c + r as u8, 1))))
            .collect();
        let (x, voices) = play(&song(LINEAR | INSTRUMENTS, &[i], &[square()], &many), 3.0);
        assert_eq!(voices, VOICES);
        assert!(x.iter().all(|s| s.0.is_finite()));
    }

    // REQ: ENG-10
    #[test]
    fn envelopes_hold_at_their_sustain_and_fade_after_it() {
        // Up over 10 ticks, held there, then down to a quarter over 20.
        let volume = (1 | 4, vec![(0, 0), (10, 64), (30, 16)], [0, 0, 1, 1]);
        let i = Ins {
            envelopes: [volume, Env::default(), Env::default()],
            ..ins()
        };
        let cells = [(0, 0, note(C5, 1)), (8, 0, note(NOTE_OFF, 0))];
        let x = play(&song(LINEAR | INSTRUMENTS, &[i], &[square()], &cells), 1.9).0;
        let level = |a, b| rms(ticks(&x, a, b)) / 0.247;
        assert!((level(4, 6) - 0.45).abs() < 0.07, "{}", level(4, 6));
        assert!((level(15, 45) - 1.0).abs() < 0.02, "{}", level(15, 45));
        assert!((level(57, 60) - 0.6).abs() < 0.1, "{}", level(57, 60));
        assert!((level(75, 90) - 0.25).abs() < 0.02, "{}", level(75, 90));
        // Panning to one side, and the pitch up an octave (values are half semitones).
        let i = Ins {
            envelopes: [Env::default(), (1, vec![(0, -32)], [0; 4]), (1, vec![(0, 24)], [0; 4])],
            ..ins()
        };
        let x = play(
            &song(LINEAR | INSTRUMENTS, &[i], &[square()], &[(0, 0, note(C5, 1))]),
            1.0,
        )
        .0;
        assert!(x.iter().all(|s| s.1.abs() < 1e-6) && rms(&x) > 0.3);
        assert!((hz(&x) - 523.25).abs() < 3.0, "{}", hz(&x));
    }

    // REQ: ENG-10
    #[test]
    fn the_filter_takes_the_top_off_and_resonates() {
        let play_with = |cutoff, resonance| {
            let i = Ins {
                cutoff,
                resonance,
                ..ins()
            };
            play(
                &song(LINEAR | INSTRUMENTS, &[i], &[square()], &[(0, 0, note(C5, 1))]),
                1.0,
            )
            .0
        };
        // The largest step in the waveform: the square's edge, rounded off by the filter.
        let edge = |x: &[(f32, f32)]| x.windows(2).map(|w| (w[1].0 - w[0].0).abs()).fold(0.0, f32::max);
        let (open, shut) = (play_with(0, 0), play_with(0x80 | 40, 0));
        assert!(edge(&shut) < 0.2 * edge(&open), "{} {}", edge(&shut), edge(&open));
        let ringing = play_with(0x80 | 60, 0x80 | 110);
        let top = |x: &[(f32, f32)]| x.iter().map(|s| s.0).fold(0.0, f32::max);
        assert!(top(&ringing) > 1.3 * top(&open), "{} {}", top(&ringing), top(&open));
        // Z00–Z7F is the cutoff.
        let cells = [(0, 0, with(note(C5, 1), Z, 40))];
        let z = play(&song(LINEAR, &[], &[square()], &cells), 1.0).0;
        assert!((rms(&z) / rms(&shut) - 1.0).abs() < 0.05);
    }

    // REQ: ENG-10
    #[test]
    fn pitch_slides_follow_the_linear_and_the_amiga_rules() {
        let after = |flags, effect, param| {
            let cells = [(0, 0, note(C5, 1)), (1, 0, with(Cell::EMPTY, effect, param))];
            hz(ticks(&play(&song(flags, &[], &[square()], &cells), 1.9).0, 30, 90)) / 261.6
        };
        let near = |got: f32, want: f32| assert!((got / want - 1.0).abs() < 0.006, "{got} for {want}");
        // 5 ticks of 16/16 semitone; a fine slide once; an extra fine one.
        near(after(LINEAR, F, 0x10), exp2(5.0 / 12.0));
        near(after(LINEAR, E, 0x10), exp2(-5.0 / 12.0));
        near(after(LINEAR, F, 0xF8), exp2(0.5 / 12.0));
        near(after(LINEAR, F, 0xEF), exp2(15.0 / 768.0));
        // The Amiga way: the period (14 317 056 / Hz of the sample) less 5 × 4 × 16.
        let period = 14_317_056.0 / 8_372.0;
        near(after(0, F, 0x10), period / (period - 320.0));
        // Porta stops at its note.
        let cells = [
            (0, 0, note(C5, 1)),
            (1, 0, with(note(C5 + 3, 0), G, 0x20)),
            (2, 0, with(Cell::EMPTY, G, 0)),
        ];
        let x = play(&song(LINEAR, &[], &[square()], &cells), 1.9).0;
        near(hz(ticks(&x, 30, 90)) / 261.6, exp2(3.0 / 12.0));
    }

    // REQ: ENG-10
    #[test]
    fn vibrato_tremolo_and_arpeggio_move_around_the_note() {
        let run = |effect, param| {
            let cells: Vec<_> = (0..16)
                .map(|r| {
                    (
                        r,
                        0,
                        with(if r == 0 { note(C5, 1) } else { Cell::EMPTY }, effect, param),
                    )
                })
                .collect();
            play(&song(LINEAR, &[], &[square()], &cells), 1.9).0
        };
        let pitches = |x: &[(f32, f32)]| {
            let each: Vec<f32> = (1..90).map(|t| hz(ticks(x, t, t + 1)) / 261.6).collect();
            (
                each.iter().copied().fold(9.0, f32::min),
                each.iter().copied().fold(0.0, f32::max),
            )
        };
        // Depth 15: 15/16 of a semitone each way.
        let (low, high) = pitches(&run(H, 0x4F));
        assert!((high / exp2(0.94 / 12.0) - 1.0).abs() < 0.012 && (low / exp2(-0.94 / 12.0) - 1.0).abs() < 0.012);
        let (_, high) = pitches(&run(J, 0x0C));
        assert!((high - 2.0).abs() < 0.05, "{high}");
        let x = run(R, 0x4F);
        let levels: Vec<f32> = (6..90).map(|t| rms(ticks(&x, t, t + 1))).collect();
        assert!(levels.iter().copied().fold(9.0, f32::min) < 0.6 * 0.247);
    }

    // REQ: ENG-10
    #[test]
    fn volume_slides_cuts_delays_and_retriggers() {
        let level = |cell: Cell, from, to| {
            let cells = [(0, 0, note(C5, 1)), (1, 0, cell)];
            rms(ticks(&play(&song(LINEAR, &[], &[square()], &cells), 1.9).0, from, to)) / 0.247
        };
        let near = |got: f32, want: f32| assert!((got - want).abs() < 0.02, "{got} for {want}");
        near(level(with(Cell::EMPTY, D, 0x04), 20, 90), 44.0 / 64.0); // 5 ticks of 4
        near(level(with(Cell::EMPTY, D, 0xF8), 20, 90), 56.0 / 64.0); // once, fine
        near(
            level(
                Cell {
                    volume: 32,
                    ..Cell::EMPTY
                },
                20,
                90,
            ),
            0.5,
        );
        near(
            level(
                Cell {
                    volume: 95 + 4,
                    ..Cell::EMPTY
                },
                20,
                90,
            ),
            44.0 / 64.0,
        ); // the column's slide down
        near(level(with(Cell::EMPTY, M, 16), 20, 90), 0.25);
        near(level(with(Cell::EMPTY, V, 32), 20, 90), 0.25);
        near(level(with(Cell::EMPTY, S, 0xC3), 10, 90), 0.0);
        near(level(note(NOTE_CUT, 0), 8, 90), 0.0);
        // Delayed by 3 ticks: silence, then the note.
        let x = play(
            &song(LINEAR, &[], &[square()], &[(0, 0, with(note(C5, 1), S, 0xD3))]),
            0.5,
        )
        .0;
        assert!(rms(ticks(&x, 0, 3)) == 0.0 && rms(ticks(&x, 3, 6)) > 0.2);
        // A sample that dies away in 3 ticks, started again every 2.
        let pluck = Smp {
            frames: (0..500).map(|i| (500 - i) * 60).collect(),
            flags: 0,
            ..square()
        };
        let cells = [(0, 0, with(note(C5, 1), Q, 2))];
        let x = play(&song(LINEAR, &[], &[pluck], &cells), 0.5).0;
        let level: Vec<f32> = (0..7).map(|t| rms(ticks(&x, t, t + 1))).collect();
        let louder: Vec<usize> = (1..7).filter(|&t| level[t] > level[t - 1]).collect();
        assert_eq!(louder, [2, 4], "{level:?}");
    }

    // REQ: ENG-10
    #[test]
    fn the_song_goes_where_its_effects_say() {
        let seconds = |cells: &[(u16, u8, Cell)], orders: &[u8]| {
            let file = module(LINEAR, &[], &[square()], &[(16, cells.to_vec()), (8, vec![])], orders);
            play(&file, 20.0).0.len() as f32 / SAMPLE_RATE
        };
        let on = |r, e, p| (r, 0, with(Cell::EMPTY, e, p));
        let near = |got: f32, rows: f32| assert!((got - rows * 0.12).abs() < 0.04, "{got} s for {rows} rows");
        near(seconds(&[], &[0, 1, 255]), 24.0);
        near(seconds(&[], &[0, 254, 1, 255]), 24.0); // a marker is passed over
        near(seconds(&[on(3, C, 4)], &[0, 1, 255]), 8.0); // a break to row 4 of the next
        near(seconds(&[on(7, B, 2)], &[0, 1, 1, 255]), 16.0); // a jump
        near(seconds(&[on(3, B, 0)], &[0, 1, 255]), 4.0); // back to where it was: the end
        near(seconds(&[on(0, S, 0xB0), on(3, S, 0xB2)], &[0, 255]), 24.0); // 4 rows twice more
        near(seconds(&[on(5, S, 0xE4)], &[0, 255]), 20.0);
        near(seconds(&[on(0, A, 3)], &[0, 255]), 8.0);
        near(seconds(&[on(0, T, 250)], &[0, 255]), 8.0);
    }

    // REQ: ENG-10
    #[test]
    fn loops_turn_back_and_sustain_loops_let_go() {
        // A ramp up and back down again: half the pitch of the same ramp round and round.
        let ramp = Smp {
            frames: (0..32).map(|i| (i * 1_000 - 16_000) as i16).collect(),
            ..square()
        };
        let there_and_back = Smp {
            flags: 16 | 64,
            ..ramp.clone()
        };
        let pitch = |s: &Smp| {
            let x = play(&song(LINEAR, &[], std::slice::from_ref(s), &[(0, 0, note(C5, 1))]), 1.0).0;
            hz(&x)
        };
        assert!((pitch(&there_and_back) / pitch(&ramp) - 0.5).abs() < 0.03);
        // The sustain loop holds the start; key off plays on to the sample's end.
        let s = Smp {
            frames: [square().frames, vec![0; 2_000]].concat(),
            flags: 32,
            sustain: (0, 32),
            ..square()
        };
        let cells = [(0, 0, note(C5, 1)), (4, 0, note(NOTE_OFF, 0))];
        let x = play(&song(LINEAR | INSTRUMENTS, &[ins()], &[s], &cells), 1.9).0;
        assert!((rms(ticks(&x, 5, 24)) - 0.247).abs() < 0.01 && rms(ticks(&x, 26, 60)) < 1e-4);
    }

    // REQ: ENG-10
    #[test]
    fn damaged_modules_never_panic() {
        assert_eq!(
            It::parse(&mut [0; 300], 300, &mut [Data::default(); MAX_SAMPLES]).err(),
            Some(ItError::NotIt)
        );
        let i = Ins {
            nna: 1,
            envelopes: [
                (7, vec![(0, 64), (9, 20), (12, 0)], [0, 1, 1, 2]),
                (1, vec![(0, 5)], [0; 4]),
                (0x81, vec![(0, 5)], [0; 4]),
            ],
            ..ins()
        };
        let packed = Smp {
            packed: Some(true),
            vibrato: [9, 9, 9],
            ..square()
        };
        let cells: Vec<_> = (0..16u16)
            .map(|r| {
                (
                    r,
                    (r % 4) as u8,
                    with(note(50 + r as u8, 1 + (r % 2) as u8), 1 + r as u8 * 3 / 2, 0x3F),
                )
            })
            .collect();
        let whole = song(LINEAR | INSTRUMENTS, &[i.clone(), i], &[square(), packed], &cells);
        play(&whole, 2.0);
        let mut x = 7u32;
        for round in 0..150usize {
            let mut f = whole.clone();
            for _ in 0..1 + round % 12 {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = 4 + (x >> 8) as usize % (f.len() - 4);
                f[at] = (x & 0xFF) as u8;
            }
            let sound = play(&f, 0.4).0;
            assert!(
                sound.iter().all(|s| s.0.is_finite() && s.1.is_finite()),
                "round {round}"
            );
            if round % 5 == 0 {
                f.truncate(0xC0 + (f.len() - 0xC0) * round / 150);
                play(&f, 0.2);
            }
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! FastTracker 2 modules (.xm, PLAN M8.5, REQ ENG-10), played in place (no heap): up to 32 channels, 128 instruments
//! of up to 16 samples (8 or 16 bit, delta-coded in the file: decoded in place by [`Xm::parse`]), keymaps, volume
//! and panning envelopes (sustain, loop), fadeout, auto-vibrato, forward and ping-pong loops, linear or Amiga
//! frequencies, the volume column, and the effects 0–F, G, H, K, L, P, R, T, X. Written from the published format
//! description (Mr.H's "XM file format" text and FT2's documented behaviour). The caller gives the space for the
//! index of instruments and patterns and for the channels ([`XmIndex`], [`XmChannel`]), so nothing big sits on the
//! caller's stack (the board keeps them in the PSRAM).

use crate::dsp::fastmath::exp2;
use crate::{BLOCK, SAMPLE_RATE};

pub const MAX_CHANNELS: usize = 32;
const MAX_INSTRUMENTS: usize = 128;
const MAX_PATTERNS: usize = 256;
const KEY_OFF: u8 = 97;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmError {
    /// Too short, or no "Extended Module: " at the start.
    NotXm,
}

fn le16(d: &[u8], at: usize) -> u32 {
    match (d.get(at), d.get(at + 1)) {
        (Some(&a), Some(&b)) => u32::from(a) | u32::from(b) << 8,
        _ => 0,
    }
}

fn le32(d: &[u8], at: usize) -> u32 {
    le16(d, at) | le16(d, at + 2) << 16
}

const SINE: [u8; 32] = [
    0, 24, 49, 74, 97, 120, 141, 161, 180, 197, 212, 224, 235, 244, 250, 253, 255, 253, 250, 244, 235, 224, 212, 197,
    180, 161, 141, 120, 97, 74, 49, 24,
];

/// Where each instrument and pattern starts in the file (the caller's space: ~1.5 KB).
#[derive(Clone, Copy, Debug)]
pub struct XmIndex {
    instruments: [u32; MAX_INSTRUMENTS],
    patterns: [u32; MAX_PATTERNS],
}

impl XmIndex {
    pub const fn new() -> Self {
        XmIndex {
            instruments: [0; MAX_INSTRUMENTS],
            patterns: [0; MAX_PATTERNS],
        }
    }
}

impl Default for XmIndex {
    fn default() -> Self {
        Self::new()
    }
}

/// An envelope: up to 12 points (tick, value 0–64), its sustain point and loop, and whether it is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Envelope {
    points: [(u16, u8); 12],
    n: u8,
    sustain: u8,
    loop_start: u8,
    loop_end: u8,
    on: bool,
    sustain_on: bool,
    loop_on: bool,
}

impl Envelope {
    fn read(h: &[u8], at: usize, n_at: usize, sus_at: usize, type_at: usize) -> Envelope {
        let mut e = Envelope::default();
        for (i, p) in e.points.iter_mut().enumerate() {
            *p = (le16(h, at + 4 * i) as u16, le16(h, at + 4 * i + 2).min(64) as u8);
        }
        let byte = |i: usize| h.get(i).copied().unwrap_or(0);
        e.n = byte(n_at).min(12);
        e.sustain = byte(sus_at);
        e.loop_start = byte(sus_at + 1);
        e.loop_end = byte(sus_at + 2);
        let t = byte(type_at);
        e.on = t & 1 != 0 && e.n > 0;
        e.sustain_on = t & 2 != 0;
        e.loop_on = t & 4 != 0;
        e
    }

    /// The value at `tick` (0–64), between points.
    fn value(&self, tick: u16) -> u8 {
        let pts = &self.points[..usize::from(self.n.clamp(1, 12))];
        let mut prev = pts[0];
        for &p in pts {
            if p.0 >= tick {
                if p.0 == prev.0 {
                    return p.1;
                }
                let t = f32::from(tick - prev.0) / f32::from(p.0 - prev.0);
                return (f32::from(prev.1) + (f32::from(p.1) - f32::from(prev.1)) * t) as u8;
            }
            prev = p;
        }
        prev.1
    }

    /// The tick after `tick`: held at the sustain point while the key is down, back to the loop's start at its end.
    fn advance(&self, tick: u16, key_on: bool) -> u16 {
        let at = |i: u8| self.points.get(usize::from(i)).map_or(0, |p| p.0);
        if self.sustain_on && key_on && tick == at(self.sustain) {
            return tick;
        }
        let next = tick.saturating_add(1);
        if self.loop_on && next > at(self.loop_end) && at(self.loop_end) >= at(self.loop_start) {
            return at(self.loop_start);
        }
        next
    }
}

/// A sample as the player needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sample {
    /// Where its (decoded) data starts; its length, loop start and loop end in frames.
    start: u32,
    len: u32,
    loop_start: u32,
    loop_end: u32,
    /// 0 none, 1 forward, 2 ping-pong.
    looped: u8,
    bits16: bool,
    volume: u8,
    finetune: i8,
    pan: u8,
    relative: i8,
}

/// An instrument's playing settings (read when a note starts).
#[derive(Clone, Copy, Debug, Default)]
struct Instrument {
    volume: Envelope,
    panning: Envelope,
    fadeout: u16,
    vib_type: u8,
    vib_sweep: u8,
    vib_depth: u8,
    vib_rate: u8,
}

/// One cell of a pattern (note 0 = none, 97 = key off; volume 0 = none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub note: u8,
    pub instrument: u8,
    pub volume: u8,
    pub effect: u8,
    pub param: u8,
}

/// A parsed module (the file's samples decoded in place).
#[derive(Clone, Copy, Debug)]
pub struct Xm<'a> {
    data: &'a [u8],
    index: &'a XmIndex,
    pub title: &'a [u8],
    pub song_len: u16,
    pub restart: u16,
    pub channels: u8,
    pub patterns: u16,
    pub instruments: u16,
    linear: bool,
    pub speed: u8,
    pub bpm: u8,
    orders: &'a [u8],
}

impl<'a> Xm<'a> {
    /// Parses `data`, decoding its samples (delta-coded in the file) in place, and fills `index`.
    pub fn parse(data: &'a mut [u8], index: &'a mut XmIndex) -> Result<Xm<'a>, XmError> {
        if data.len() < 80 || data.get(..17) != Some(b"Extended Module: ") {
            return Err(XmError::NotXm);
        }
        let header = le32(data, 60) as usize;
        let song_len = (le16(data, 64) as u16).min(256);
        let channels = (le16(data, 68) as usize).min(MAX_CHANNELS) as u8;
        let patterns = (le16(data, 70) as usize).min(MAX_PATTERNS) as u16;
        let instruments = (le16(data, 72) as usize).min(MAX_INSTRUMENTS) as u16;
        // Patterns: a header (its length, packing, rows, data size), then the packed data.
        let mut at = 60 + header;
        for p in index.patterns.iter_mut().take(usize::from(patterns)) {
            *p = at as u32;
            let len = le32(data, at) as usize;
            at = at
                .saturating_add(len.max(9))
                .saturating_add(le16(data, at + 7) as usize);
        }
        // Instruments: a header (with the sample header size, if any samples), the sample headers, the data.
        for ins in index.instruments.iter_mut().take(usize::from(instruments)) {
            *ins = at as u32;
            let size = le32(data, at) as usize;
            let n = le16(data, at + 27) as usize;
            let sh = le32(data, at + 29) as usize;
            let mut data_at = at.saturating_add(size.max(29));
            let headers = data_at;
            data_at = data_at.saturating_add(n.min(16) * sh.max(40));
            for s in 0..n.min(16) {
                let h = headers + s * sh.max(40);
                let bytes = le32(data, h) as usize;
                let bits16 = data.get(h + 14).copied().unwrap_or(0) & 16 != 0;
                let end = data_at.saturating_add(bytes).min(data.len());
                if let Some(d) = data.get_mut(data_at..end) {
                    undelta(d, bits16);
                }
                data_at = data_at.saturating_add(bytes);
            }
            at = data_at;
        }
        let title = data.get(17..37).unwrap_or(&[]);
        let title = title.split(|&b| b == 0).next().unwrap_or(&[]);
        let data: &'a [u8] = data;
        let index: &'a XmIndex = index;
        Ok(Xm {
            data,
            index,
            title,
            song_len,
            restart: le16(data, 66) as u16,
            channels,
            patterns,
            instruments,
            linear: le16(data, 74) & 1 != 0,
            speed: (le16(data, 76) as u8).max(1),
            bpm: (le16(data, 78) as u8).max(32),
            orders: data.get(80..80 + usize::from(song_len)).unwrap_or(&[]),
        })
    }

    fn order(&self, o: usize) -> u8 {
        self.orders.get(o).copied().unwrap_or(0)
    }

    /// Pattern `p`'s rows and where its packed data starts.
    fn pattern(&self, p: u8) -> (u16, usize, usize) {
        if u16::from(p) >= self.patterns {
            return (64, 0, 0);
        }
        let at = self.index.patterns[usize::from(p)] as usize;
        let rows = (le16(self.data, at + 5) as u16).clamp(1, 256);
        let len = le32(self.data, at) as usize;
        let size = le16(self.data, at + 7) as usize;
        (rows, at + len.max(9), size)
    }

    /// Reads row `row` of pattern `p` into `cells` (empty pattern data: empty cells).
    pub fn read_row(&self, p: u8, row: u16, cells: &mut [Cell; MAX_CHANNELS]) {
        *cells = [Cell::default(); MAX_CHANNELS];
        let (_, start, size) = self.pattern(p);
        if size == 0 {
            return;
        }
        let end = (start + size).min(self.data.len());
        let byte = |at: usize| if at < end { self.data[at] } else { 0 };
        let mut at = start;
        for r in 0..=row {
            for slot in cells.iter_mut().take(usize::from(self.channels)) {
                if at >= end {
                    return;
                }
                let first = byte(at);
                let mut cell = Cell::default();
                if first & 0x80 != 0 {
                    at += 1;
                    let mut take = |bit: u8| {
                        if first & bit != 0 {
                            at += 1;
                            byte(at - 1)
                        } else {
                            0
                        }
                    };
                    cell.note = take(1);
                    cell.instrument = take(2);
                    cell.volume = take(4);
                    cell.effect = take(8);
                    cell.param = take(16);
                } else {
                    cell = Cell {
                        note: first,
                        instrument: byte(at + 1),
                        volume: byte(at + 2),
                        effect: byte(at + 3),
                        param: byte(at + 4),
                    };
                    at += 5;
                }
                if r == row {
                    *slot = cell;
                }
            }
        }
    }

    /// Instrument `n` (1-based) and its sample for `note` (1–96), if it has one.
    fn instrument(&self, n: u8, note: u8) -> Option<(Instrument, Sample)> {
        if n == 0 || u16::from(n) > self.instruments {
            return None;
        }
        let at = self.index.instruments[usize::from(n - 1)] as usize;
        let d = self.data;
        let count = le16(d, at + 27) as usize;
        if count == 0 {
            return None;
        }
        let size = le32(d, at) as usize;
        let sh = (le32(d, at + 29) as usize).max(40);
        let h = d.get(at..at + 243).unwrap_or(&[]);
        let byte = |i: usize| h.get(i).copied().unwrap_or(0);
        let which = usize::from(byte(33 + usize::from(note.clamp(1, 96) - 1))).min(count - 1);
        let ins = Instrument {
            volume: Envelope::read(h, 129, 225, 227, 233),
            panning: Envelope::read(h, 177, 226, 230, 234),
            fadeout: le16(h, 239) as u16,
            vib_type: byte(235),
            vib_sweep: byte(236),
            vib_depth: byte(237),
            vib_rate: byte(238),
        };
        let headers = at + size.max(29);
        let mut data_at = headers + count.min(16) * sh;
        for s in 0..count.min(16) {
            let h = headers + s * sh;
            let bytes = le32(d, h);
            if s == which {
                let t = d.get(h + 14).copied().unwrap_or(0);
                let bits16 = t & 16 != 0;
                let w = if bits16 { 2 } else { 1 };
                let room = (d.len() as u32).saturating_sub(data_at as u32);
                let len = bytes.min(room) / w;
                let ls = (le32(d, h + 4) / w).min(len);
                let ll = le32(d, h + 8) / w;
                let le = (ls + ll).min(len);
                let sample = Sample {
                    start: data_at as u32,
                    len,
                    loop_start: ls,
                    loop_end: le,
                    looped: if le > ls + 1 { t & 3 } else { 0 },
                    bits16,
                    volume: d.get(h + 12).copied().unwrap_or(0).min(64),
                    finetune: d.get(h + 13).copied().unwrap_or(0) as i8,
                    pan: d.get(h + 15).copied().unwrap_or(128),
                    relative: d.get(h + 16).copied().unwrap_or(0) as i8,
                };
                return Some((ins, sample));
            }
            data_at += bytes as usize;
        }
        None
    }

    /// Sample `s`'s (decoded) data.
    fn sample_data(&self, s: &Sample) -> &'a [u8] {
        let width = if s.bits16 { 2 } else { 1 };
        let start = s.start as usize;
        self.data.get(start..start + s.len as usize * width).unwrap_or(&[])
    }

    /// Frame `i` of `s` as −1..1 (as the mixer reads it).
    #[cfg(test)]
    fn frame(&self, s: &Sample, i: u32) -> f32 {
        let data = self.sample_data(s);
        if s.bits16 { fetch16(data, i) } else { fetch8(data, i) }
    }

    /// The period of `note` (0 = C-0) with a finetune of `ft` (1/128 semitones), in XM units: 1/64 semitone
    /// (linear) or 4 × the Amiga period.
    fn period(&self, note: i32, ft: i32) -> u32 {
        if self.linear {
            (7680 - note * 64 - ft / 2).max(1) as u32
        } else {
            let semis = (note - 48) as f32 + ft as f32 / 128.0;
            (1712.0 * 4.0 * exp2(-semis / 12.0)).max(1.0) as u32
        }
    }

    /// The playback rate (Hz) of a period.
    fn hz(&self, period: u32) -> f32 {
        if self.linear {
            8363.0 * exp2((4608.0 - period as f32) / 768.0)
        } else {
            8363.0 * 1712.0 * 4.0 / period.max(1) as f32
        }
    }
}

/// Undoes the file's delta coding: each value was stored as the difference from the one before.
fn undelta(d: &mut [u8], bits16: bool) {
    if bits16 {
        let mut acc = 0u16;
        for pair in d.as_chunks_mut::<2>().0 {
            acc = acc.wrapping_add(u16::from(pair[0]) | u16::from(pair[1]) << 8);
            pair.copy_from_slice(&acc.to_le_bytes());
        }
    } else {
        let mut acc = 0u8;
        for b in d.iter_mut() {
            acc = acc.wrapping_add(*b);
            *b = acc;
        }
    }
}

/// One channel's state (the caller's space: [`MAX_CHANNELS`] of them).
#[derive(Clone, Copy, Debug, Default)]
pub struct XmChannel {
    ins: Instrument,
    sample: Sample,
    ins_n: u8,
    note: u8,
    playing: bool,
    /// 32.32 fixed point, frames; ping-pong direction.
    pos: u64,
    backwards: bool,
    period: u32,
    target: u32,
    volume: i32,
    pan: i32,
    key_on: bool,
    fade: i32,
    env_vol: u16,
    env_pan: u16,
    auto_vib_pos: u8,
    auto_vib_tick: u16,
    out_period: u32,
    out_volume: f32,
    out_pan: f32,
    /// This tick's step (32.32 frames a sample; 0: not moving) and gains to the left and right: worked out once a
    /// tick, not per sample (the per-sample `exp2` was far too slow on the board).
    step: u64,
    gain_l: f32,
    gain_r: f32,
    effect: u8,
    param: u8,
    volcol: u8,
    /// Memories.
    porta_up: u8,
    porta_down: u8,
    porta_speed: u8,
    vib: u8,
    trem: u8,
    vol_slide: u8,
    fine_up: u8,
    fine_down: u8,
    xfine_up: u8,
    xfine_down: u8,
    offset: u8,
    retrig: u8,
    global_slide: u8,
    pan_slide: u8,
    tremor: u8,
    vib_pos: u8,
    trem_pos: u8,
    retrig_count: u8,
    tremor_count: u8,
    delayed: Option<Cell>,
    loop_row: u16,
    loop_count: u8,
}

/// Plays an [`Xm`] once through (then loops; `ended` says when a pass is over).
pub struct XmPlayer<'a> {
    m: Xm<'a>,
    ch: &'a mut [XmChannel],
    cells: [Cell; MAX_CHANNELS],
    speed: u8,
    bpm: u8,
    global: i32,
    tick: u8,
    row: u16,
    order: usize,
    left: u32,
    rem: u32,
    pattern_delay: u8,
    fresh: bool,
    /// The next row: a jump or break (to an order: a visit) or a pattern loop (the same order).
    next: Option<(usize, u16, bool)>,
    visited: [u32; 8],
    ended: bool,
    pub gain: f32,
}

impl<'a> XmPlayer<'a> {
    /// A player for `m`, its channels in `ch` (at least `m.channels` of them; set to their defaults here).
    pub fn new(m: Xm<'a>, ch: &'a mut [XmChannel]) -> Self {
        for c in ch.iter_mut() {
            *c = XmChannel {
                pan: 128,
                fade: 32_768,
                ..XmChannel::default()
            };
        }
        let n = f32::from(m.channels.max(1));
        let mut p = XmPlayer {
            m,
            ch,
            cells: [Cell::default(); MAX_CHANNELS],
            speed: m.speed,
            bpm: m.bpm,
            global: 64,
            tick: 0,
            row: 0,
            order: 0,
            left: 0,
            rem: 0,
            pattern_delay: 0,
            fresh: true,
            next: None,
            visited: [0; 8],
            ended: false,
            gain: 0.7 / libm::sqrtf(n),
        };
        p.visit(0);
        p
    }

    fn visit(&mut self, o: usize) {
        let (w, b) = (o / 32 % 8, o % 32);
        if self.visited[w] & (1 << b) != 0 {
            self.ended = true;
        }
        self.visited[w] |= 1 << b;
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// (order, row, speed, bpm).
    pub fn position(&self) -> (usize, u16, u8, u8) {
        (self.order, self.row, self.speed, self.bpm)
    }

    fn channels(&self) -> usize {
        usize::from(self.m.channels).min(self.ch.len())
    }

    fn samples_per_tick(&mut self) -> u32 {
        let num = (SAMPLE_RATE as u32) * 5 / 2 + self.rem;
        let bpm = u32::from(self.bpm.max(32));
        self.rem = num % bpm;
        num / bpm
    }

    /// Renders a block (added to `left` and `right`): between ticks, each channel mixes its run in one go.
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let mut i = 0;
        while i < BLOCK {
            if self.left == 0 {
                self.process_tick();
                self.left = self.samples_per_tick();
                self.set_gains();
            }
            let n = (BLOCK - i).min(self.left as usize);
            let (m, channels) = (self.m, self.channels());
            for ch in self.ch.iter_mut().take(channels) {
                mix(&m, ch, &mut left[i..i + n], &mut right[i..i + n]);
            }
            self.left -= n as u32;
            i += n;
        }
    }

    /// Each channel's step and gains for this tick.
    fn set_gains(&mut self) {
        let m = self.m;
        let gain = self.gain;
        for ch in self.ch.iter_mut() {
            ch.step = if ch.playing && ch.out_period != 0 {
                (m.hz(ch.out_period) / SAMPLE_RATE * 4_294_967_296.0) as u64
            } else {
                0
            };
            let v = ch.out_volume.max(0.0) * gain;
            ch.gain_l = v * (1.0 - ch.out_pan);
            ch.gain_r = v * ch.out_pan;
        }
    }

    /// Moves a channel's position by `d` (32.32 frames), through its loop (forward or ping-pong).
    #[inline(always)]
    fn advance(ch: &mut XmChannel, d: u64) {
        let s = ch.sample;
        if ch.backwards {
            ch.pos = ch.pos.saturating_sub(d);
            if (ch.pos >> 32) as u32 <= s.loop_start {
                ch.pos = u64::from(s.loop_start) << 32;
                ch.backwards = false;
            }
            return;
        }
        ch.pos = ch.pos.wrapping_add(d);
        let idx = (ch.pos >> 32) as u32;
        match s.looped {
            1 if idx >= s.loop_end => {
                let len = (s.loop_end - s.loop_start).max(1);
                ch.pos = (u64::from(s.loop_start + (idx - s.loop_start) % len) << 32) | (ch.pos & 0xFFFF_FFFF);
            }
            2 if idx >= s.loop_end => {
                ch.pos = u64::from(s.loop_end.saturating_sub(1)) << 32;
                ch.backwards = true;
            }
            _ if idx >= s.len => ch.playing = false,
            _ => {}
        }
    }

    fn process_tick(&mut self) {
        if self.tick >= self.speed {
            self.tick = 0;
            if self.pattern_delay > 0 {
                self.pattern_delay -= 1;
                self.fresh = false;
            } else {
                self.advance_row();
                self.fresh = true;
            }
        }
        if self.tick == 0 && self.fresh {
            let p = self.m.order(self.order);
            self.m.read_row(p, self.row, &mut self.cells);
            for c in 0..self.channels() {
                self.row_start(c);
            }
        }
        for c in 0..self.channels() {
            self.tick_effects(c);
        }
        self.tick += 1;
    }

    fn advance_row(&mut self) {
        let rows = self.m.pattern(self.m.order(self.order)).0;
        let (mut order, row, new) = match self.next.take() {
            Some(j) => j,
            None if self.row + 1 >= rows => (self.order + 1, 0, true),
            None => (self.order, self.row + 1, false),
        };
        if new {
            if order >= usize::from(self.m.song_len) {
                order = usize::from(self.m.restart).min(usize::from(self.m.song_len.max(1)) - 1);
            }
            self.order = order;
            self.visit(order);
            for ch in self.ch.iter_mut() {
                ch.loop_row = 0;
                ch.loop_count = 0;
            }
        }
        let rows = self.m.pattern(self.m.order(self.order)).0;
        self.row = row.min(rows - 1);
    }

    /// Key off: the envelopes leave their sustain and the fadeout starts (no volume envelope: silence).
    fn key_off(ch: &mut XmChannel) {
        ch.key_on = false;
        if !ch.ins.volume.on {
            ch.volume = 0;
        }
    }

    fn trigger(&mut self, c: usize, cell: Cell) {
        let porta = cell.effect == 3 || cell.effect == 5 || cell.volume >> 4 == 0xF;
        let m = self.m;
        let ch = &mut self.ch[c];
        if cell.instrument != 0 {
            ch.ins_n = cell.instrument;
        }
        if cell.note == KEY_OFF {
            Self::key_off(ch);
        } else if cell.note > 0 && cell.note < KEY_OFF {
            if let Some((ins, s)) = m.instrument(ch.ins_n, cell.note) {
                let note = i32::from(cell.note) - 1 + i32::from(s.relative);
                let p = m.period(note, i32::from(s.finetune));
                if porta && ch.playing {
                    ch.target = p;
                } else {
                    ch.ins = ins;
                    ch.sample = s;
                    ch.note = cell.note;
                    ch.period = p;
                    ch.target = p;
                    ch.pos = 0;
                    ch.backwards = false;
                    ch.playing = s.len > 0;
                    ch.vib_pos = 0;
                    ch.trem_pos = 0;
                    if cell.effect == 9 {
                        if cell.param != 0 {
                            ch.offset = cell.param;
                        }
                        let o = u32::from(ch.offset) * 256;
                        if o < s.len {
                            ch.pos = u64::from(o) << 32;
                        } else {
                            ch.playing = false;
                        }
                    }
                }
            } else {
                ch.playing = false;
            }
        }
        // An instrument number resets the volume, panning and envelopes (the note's sample's settings).
        if cell.instrument != 0 && cell.note != KEY_OFF {
            ch.volume = i32::from(ch.sample.volume);
            ch.pan = i32::from(ch.sample.pan);
            ch.key_on = true;
            ch.fade = 32_768;
            ch.env_vol = 0;
            ch.env_pan = 0;
            ch.auto_vib_tick = 0;
            ch.tremor_count = 0;
        }
    }

    fn row_start(&mut self, c: usize) {
        let cell = self.cells[c];
        {
            let ch = &mut self.ch[c];
            ch.effect = cell.effect;
            ch.param = cell.param;
            ch.volcol = cell.volume;
            ch.delayed = None;
        }
        let (fx, prm) = (cell.effect, cell.param);
        let (x, y) = (prm >> 4, prm & 15);
        if fx == 0xE && x == 0xD && y > 0 {
            self.ch[c].delayed = Some(cell);
        } else {
            self.trigger(c, cell);
            self.volume_column(c, true);
        }
        let ch = &mut self.ch[c];
        let mem = |m: &mut u8, v: u8| {
            if v != 0 {
                *m = v;
            }
            *m
        };
        match fx {
            1 => {
                mem(&mut ch.porta_up, prm);
            }
            2 => {
                mem(&mut ch.porta_down, prm);
            }
            3 => {
                mem(&mut ch.porta_speed, prm);
            }
            4 => {
                let (mx, my) = (ch.vib >> 4, ch.vib & 15);
                ch.vib = (if x != 0 { x } else { mx }) << 4 | if y != 0 { y } else { my };
            }
            5 | 6 | 0xA => {
                mem(&mut ch.vol_slide, prm);
            }
            7 => {
                let (mx, my) = (ch.trem >> 4, ch.trem & 15);
                ch.trem = (if x != 0 { x } else { mx }) << 4 | if y != 0 { y } else { my };
            }
            8 => ch.pan = i32::from(prm),
            0xB => self.next = Some((usize::from(prm), 0, true)),
            0xC => ch.volume = i32::from(prm.min(64)),
            0xD => {
                let order = self.next.filter(|n| n.2).map_or(self.order + 1, |(o, _, _)| o);
                self.next = Some((order, u16::from(x * 10 + y), true));
            }
            0xE => match x {
                1 => {
                    let v = mem(&mut ch.fine_up, y);
                    ch.period = ch.period.saturating_sub(u32::from(v) * 4).max(1);
                }
                2 => {
                    let v = mem(&mut ch.fine_down, y);
                    ch.period += u32::from(v) * 4;
                }
                6 if y == 0 => ch.loop_row = self.row,
                6 => {
                    if ch.loop_count == 0 {
                        ch.loop_count = y;
                        self.next = Some((self.order, ch.loop_row, false));
                    } else {
                        ch.loop_count -= 1;
                        if ch.loop_count > 0 {
                            self.next = Some((self.order, ch.loop_row, false));
                        }
                    }
                }
                0xA => ch.volume = (ch.volume + i32::from(y)).min(64),
                0xB => ch.volume = (ch.volume - i32::from(y)).max(0),
                0xE => self.pattern_delay = y,
                _ => {}
            },
            0xF if prm > 0 && prm < 32 => self.speed = prm,
            0xF if prm >= 32 => self.bpm = prm,
            // G: global volume; H: its slide (memory).
            16 => self.global = i32::from(prm.min(64)),
            17 => {
                mem(&mut ch.global_slide, prm);
            }
            // L: the envelopes' position.
            21 => {
                ch.env_vol = u16::from(prm);
                ch.env_pan = u16::from(prm);
            }
            25 => {
                mem(&mut ch.pan_slide, prm);
            }
            27 => {
                if x != 0 {
                    ch.retrig = (x << 4) | (ch.retrig & 15);
                }
                if y != 0 {
                    ch.retrig = (ch.retrig & 0xF0) | y;
                }
            }
            29 => {
                mem(&mut ch.tremor, prm);
            }
            // X1y, X2y: extra fine portamento.
            33 if x == 1 => {
                let v = mem(&mut ch.xfine_up, y);
                ch.period = ch.period.saturating_sub(u32::from(v)).max(1);
            }
            33 if x == 2 => {
                let v = mem(&mut ch.xfine_down, y);
                ch.period += u32::from(v);
            }
            _ => {}
        }
    }

    /// The volume column (tick 0: set, fine slides, panning, vibrato settings; other ticks: slides, porta).
    fn volume_column(&mut self, c: usize, tick0: bool) {
        let ch = &mut self.ch[c];
        let v = ch.volcol;
        let (hi, lo) = (v >> 4, v & 15);
        match (hi, tick0) {
            (1..=5, true) => ch.volume = i32::from(v - 0x10).min(64),
            (6, false) => ch.volume = (ch.volume - i32::from(lo)).max(0),
            (7, false) => ch.volume = (ch.volume + i32::from(lo)).min(64),
            (8, true) => ch.volume = (ch.volume - i32::from(lo)).max(0),
            (9, true) => ch.volume = (ch.volume + i32::from(lo)).min(64),
            (0xA, true) if lo > 0 => ch.vib = (lo << 4) | (ch.vib & 15),
            (0xB, true) if lo > 0 => ch.vib = (ch.vib & 0xF0) | lo,
            (0xC, true) => ch.pan = i32::from(lo) * 17,
            (0xD, false) => ch.pan = (ch.pan - i32::from(lo)).max(0),
            (0xE, false) => ch.pan = (ch.pan + i32::from(lo)).min(255),
            (0xF, true) if lo > 0 => ch.porta_speed = lo << 4,
            (0xF, false) => Self::porta_to(ch),
            _ => {}
        }
    }

    fn porta_to(ch: &mut XmChannel) {
        if ch.target == 0 {
            return;
        }
        let speed = u32::from(ch.porta_speed) * 4;
        ch.period = if ch.period < ch.target {
            (ch.period + speed).min(ch.target)
        } else {
            ch.period.saturating_sub(speed).max(ch.target)
        };
    }

    fn tick_effects(&mut self, c: usize) {
        let tick = self.tick;
        if let Some(cell) = self.ch[c].delayed
            && tick == cell.param & 15
        {
            self.ch[c].delayed = None;
            self.trigger(c, cell);
            self.volume_column(c, true);
        }
        if tick > 0 {
            self.volume_column(c, false);
        }
        let ch = &mut self.ch[c];
        let (fx, prm) = (ch.effect, ch.param);
        let (x, y) = (prm >> 4, prm & 15);
        let slide = |ch: &mut XmChannel| {
            let (sx, sy) = (ch.vol_slide >> 4, ch.vol_slide & 15);
            if sx != 0 {
                ch.volume = (ch.volume + i32::from(sx)).min(64);
            } else {
                ch.volume = (ch.volume - i32::from(sy)).max(0);
            }
        };
        let mut vib_delta = 0i32;
        let mut trem_delta = 0i32;
        let mut silent = false;
        let mut arp = 0i32;
        let vibrato = |ch: &mut XmChannel, tick: u8| {
            let (speed, depth) = (ch.vib >> 4, ch.vib & 15);
            let d = i32::from(SINE[usize::from(ch.vib_pos & 31)]) * i32::from(depth) * 4 / 128;
            if tick > 0 {
                ch.vib_pos = (ch.vib_pos + speed) & 63;
            }
            if ch.vib_pos & 32 != 0 { -d } else { d }
        };
        match fx {
            0 if prm != 0 => arp = i32::from([0, x, y][usize::from(tick % 3)]),
            1 if tick > 0 => ch.period = ch.period.saturating_sub(u32::from(ch.porta_up) * 4).max(1),
            2 if tick > 0 => ch.period += u32::from(ch.porta_down) * 4,
            3 if tick > 0 => Self::porta_to(ch),
            4 => vib_delta = vibrato(ch, tick),
            5 if tick > 0 => {
                Self::porta_to(ch);
                slide(ch);
            }
            6 => {
                vib_delta = vibrato(ch, tick);
                if tick > 0 {
                    slide(ch);
                }
            }
            7 => {
                let (speed, depth) = (ch.trem >> 4, ch.trem & 15);
                let d = i32::from(SINE[usize::from(ch.trem_pos & 31)]) * i32::from(depth) / 64;
                trem_delta = if ch.trem_pos & 32 != 0 { -d } else { d };
                if tick > 0 {
                    ch.trem_pos = (ch.trem_pos + speed) & 63;
                }
            }
            0xA if tick > 0 => slide(ch),
            0xE => match x {
                9 if y > 0 && tick > 0 && tick.is_multiple_of(y) => {
                    ch.pos = 0;
                    ch.backwards = false;
                    ch.playing = ch.sample.len > 0;
                }
                0xC if tick == y => ch.volume = 0,
                _ => {}
            },
            17 if tick > 0 => {
                let (gx, gy) = (ch.global_slide >> 4, ch.global_slide & 15);
                self.global = if gx != 0 {
                    self.global + i32::from(gx)
                } else {
                    self.global - i32::from(gy)
                };
                self.global = self.global.clamp(0, 64);
            }
            // K: key off at tick x.
            20 if tick == prm => Self::key_off(ch),
            25 if tick > 0 => {
                let (px, py) = (ch.pan_slide >> 4, ch.pan_slide & 15);
                ch.pan = if px != 0 {
                    ch.pan + i32::from(px)
                } else {
                    ch.pan - i32::from(py)
                }
                .clamp(0, 255);
            }
            // R: retrigger every y ticks, changing the volume by x (as S3M's Q).
            27 => {
                let (rx, ry) = (ch.retrig >> 4, ch.retrig & 15);
                if ry > 0 {
                    ch.retrig_count += 1;
                    if ch.retrig_count >= ry {
                        ch.retrig_count = 0;
                        ch.pos = 0;
                        ch.backwards = false;
                        ch.playing = ch.sample.len > 0;
                        let v = ch.volume;
                        ch.volume = match rx {
                            1..=5 => v - (1 << (rx - 1)),
                            6 => v * 2 / 3,
                            7 => v / 2,
                            9..=0xD => v + (1 << (rx - 9)),
                            0xE => v * 3 / 2,
                            0xF => v * 2,
                            _ => v,
                        }
                        .clamp(0, 64);
                    }
                }
            }
            // T: tremor.
            29 => {
                let (on, off) = ((ch.tremor >> 4) + 1, (ch.tremor & 15) + 1);
                silent = ch.tremor_count % (on + off) >= on;
                ch.tremor_count = ch.tremor_count.wrapping_add(1);
            }
            _ => {}
        }
        // Envelopes, fadeout and auto-vibrato.
        let env = if ch.ins.volume.on {
            f32::from(ch.ins.volume.value(ch.env_vol)) / 64.0
        } else {
            1.0
        };
        if ch.ins.volume.on {
            ch.env_vol = ch.ins.volume.advance(ch.env_vol, ch.key_on);
        }
        if !ch.key_on {
            ch.fade = (ch.fade - i32::from(ch.ins.fadeout)).max(0);
        }
        let mut pan = ch.pan;
        if ch.ins.panning.on {
            let e = i32::from(ch.ins.panning.value(ch.env_pan)) - 32;
            pan += e * (128 - (pan - 128).abs()) / 32;
            ch.env_pan = ch.ins.panning.advance(ch.env_pan, ch.key_on);
        }
        let mut auto = 0i32;
        if ch.ins.vib_depth > 0 {
            let ramp = if ch.ins.vib_sweep == 0 {
                256
            } else {
                (i32::from(ch.auto_vib_tick) * 256 / i32::from(ch.ins.vib_sweep)).min(256)
            };
            // The instrument's waveform: sine, square, ramp down, ramp up (a cycle is 256 steps of the position).
            let pos = i32::from(ch.auto_vib_pos);
            let s = match ch.ins.vib_type {
                1 => {
                    if pos < 128 {
                        255
                    } else {
                        -255
                    }
                }
                2 => 255 - pos * 2,
                3 => pos * 2 - 255,
                _ => {
                    let s = i32::from(SINE[usize::from(ch.auto_vib_pos >> 2 & 31)]);
                    if ch.auto_vib_pos >> 2 & 32 != 0 { -s } else { s }
                }
            };
            auto = s * i32::from(ch.ins.vib_depth) * ramp / (64 * 256);
            ch.auto_vib_pos = ch.auto_vib_pos.wrapping_add(ch.ins.vib_rate);
            ch.auto_vib_tick = ch.auto_vib_tick.saturating_add(1);
        }
        let period = (ch.period as i32 + vib_delta + auto).max(1) as u32;
        ch.out_period = if arp != 0 {
            if self.m.linear {
                period.saturating_sub(arp as u32 * 64).max(1)
            } else {
                (period as f32 / exp2(arp as f32 / 12.0)) as u32
            }
        } else {
            period
        };
        let volume = (ch.volume + trem_delta).clamp(0, 64);
        ch.out_volume = if silent || !ch.playing {
            0.0
        } else {
            volume as f32 / 64.0 * env * ch.fade as f32 / 32_768.0 * self.global as f32 / 64.0
        };
        ch.out_pan = pan.clamp(0, 255) as f32 / 255.0;
    }
}

/// Mixes channel `ch` into `l` and `r` (as many samples as they are long), with a fetch for its sample's width.
fn mix(m: &Xm<'_>, ch: &mut XmChannel, l: &mut [f32], r: &mut [f32]) {
    if !ch.playing || ch.step == 0 {
        return;
    }
    let data = m.sample_data(&ch.sample);
    if ch.sample.bits16 {
        run(ch, l, r, |i| fetch16(data, i));
    } else {
        run(ch, l, r, |i| fetch8(data, i));
    }
}

/// The mixing loop: linear interpolation through the sample at the channel's step and gains; a silent channel
/// still moves through its sample (it may become audible again within the note).
#[inline(always)]
fn run(ch: &mut XmChannel, l: &mut [f32], r: &mut [f32], fetch: impl Fn(u32) -> f32) {
    let s = ch.sample;
    let (gl, gr, step) = (ch.gain_l, ch.gain_r, ch.step);
    let silent = gl == 0.0 && gr == 0.0;
    for (lo, ro) in l.iter_mut().zip(r.iter_mut()) {
        let idx = (ch.pos >> 32) as u32;
        if idx >= s.len {
            ch.playing = false;
            return;
        }
        if !silent {
            let frac = (ch.pos & 0xFFFF_FFFF) as f32 * (1.0 / 4_294_967_296.0);
            let next = match (s.looped, ch.backwards) {
                (_, true) => idx.saturating_sub(1).max(s.loop_start),
                (1, _) if idx + 1 >= s.loop_end => s.loop_start,
                (2, _) if idx + 1 >= s.loop_end => idx,
                _ => (idx + 1).min(s.len - 1),
            };
            let (a, b) = (fetch(idx), fetch(next));
            let v = a + (b - a) * frac;
            *lo += v * gl;
            *ro += v * gr;
        }
        XmPlayer::advance(ch, step);
        if !ch.playing {
            return;
        }
    }
}

/// Frame `i` of 8-bit (signed, decoded) sample data as −1..1; past the end, silence.
#[inline(always)]
fn fetch8(data: &[u8], i: u32) -> f32 {
    f32::from(data.get(i as usize).copied().unwrap_or(0) as i8) * (1.0 / 128.0)
}

/// Frame `i` of 16-bit (signed, little-endian, decoded) sample data as −1..1; past the end, silence.
#[inline(always)]
fn fetch16(data: &[u8], i: u32) -> f32 {
    let at = 2 * i as usize;
    match (data.get(at), data.get(at + 1)) {
        (Some(&a), Some(&b)) => f32::from(i16::from_le_bytes([a, b])) * (1.0 / 32_768.0),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An instrument for the test builder: frames (8-bit signed), loop kind and end (frames; 0 none), volume,
    /// relative note, finetune, and a volume envelope (points, sustain point), fadeout.
    #[derive(Clone)]
    struct Ins {
        frames: Vec<i8>,
        looped: u8,
        loop_end: u32,
        volume: u8,
        relative: i8,
        finetune: i8,
        env: Vec<(u16, u8)>,
        sustain: Option<u8>,
        fadeout: u16,
    }

    fn square() -> Ins {
        Ins {
            frames: (0..32).map(|i| if i < 16 { 64 } else { -64 }).collect(),
            looped: 1,
            loop_end: 32,
            volume: 64,
            relative: 0,
            finetune: 0,
            env: vec![],
            sustain: None,
            fadeout: 0,
        }
    }

    type Row = Vec<(usize, Cell)>;

    /// A module: channels, linear frequencies or not, instruments, patterns (rows of cells), orders.
    fn module(channels: u8, linear: bool, instruments: &[Ins], patterns: &[(u16, Vec<Row>)], orders: &[u8]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(b"Extended Module: ");
        d.extend_from_slice(&[b'x'; 20]);
        d.push(0x1A);
        d.extend_from_slice(&[b' '; 20]);
        d.extend_from_slice(&0x0104u16.to_le_bytes());
        d.extend_from_slice(&276u32.to_le_bytes());
        for v in [
            orders.len() as u16,
            0,
            u16::from(channels),
            patterns.len() as u16,
            instruments.len() as u16,
        ] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&u16::from(linear).to_le_bytes());
        d.extend_from_slice(&6u16.to_le_bytes());
        d.extend_from_slice(&125u16.to_le_bytes());
        let mut ord = [0u8; 256];
        ord[..orders.len()].copy_from_slice(orders);
        d.extend_from_slice(&ord);
        assert_eq!(d.len(), 60 + 276);
        for (rows, cells) in patterns {
            let mut p = Vec::new();
            for r in 0..usize::from(*rows) {
                for c in 0..usize::from(channels) {
                    let cell = cells
                        .get(r)
                        .and_then(|row| row.iter().find(|(ch, _)| *ch == c))
                        .map(|(_, cell)| *cell)
                        .unwrap_or_default();
                    // Packed, every field present (simple, and it tests the packing).
                    p.push(0x80 | 31);
                    p.extend([cell.note, cell.instrument, cell.volume, cell.effect, cell.param]);
                }
            }
            d.extend_from_slice(&9u32.to_le_bytes());
            d.push(0);
            d.extend_from_slice(&rows.to_le_bytes());
            d.extend_from_slice(&(p.len() as u16).to_le_bytes());
            d.extend(p);
        }
        for ins in instruments {
            let start = d.len();
            d.extend_from_slice(&263u32.to_le_bytes());
            d.extend_from_slice(&[0; 22]);
            d.push(0);
            d.extend_from_slice(&1u16.to_le_bytes());
            d.extend_from_slice(&40u32.to_le_bytes());
            d.extend_from_slice(&[0; 96]); // keymap: sample 0 everywhere
            let mut env = [0u8; 48];
            for (i, (x, y)) in ins.env.iter().enumerate() {
                env[4 * i..4 * i + 2].copy_from_slice(&x.to_le_bytes());
                env[4 * i + 2] = *y;
            }
            d.extend_from_slice(&env);
            d.extend_from_slice(&[0; 48]);
            d.push(ins.env.len() as u8);
            d.push(0);
            d.extend([ins.sustain.unwrap_or(0), 0, 0, 0, 0, 0]);
            let t = u8::from(!ins.env.is_empty()) | if ins.sustain.is_some() { 2 } else { 0 };
            d.extend([t, 0, 0, 0, 0, 0]);
            d.extend_from_slice(&ins.fadeout.to_le_bytes());
            d.resize(start + 263, 0);
            // The sample header, then its data delta-coded.
            d.extend_from_slice(&(ins.frames.len() as u32).to_le_bytes());
            d.extend_from_slice(&0u32.to_le_bytes());
            d.extend_from_slice(&ins.loop_end.to_le_bytes());
            d.push(ins.volume);
            d.push(ins.finetune as u8);
            d.push(if ins.loop_end > 0 { ins.looped } else { 0 });
            d.push(128);
            d.push(ins.relative as u8);
            d.push(0);
            d.extend_from_slice(&[0; 22]);
            let mut prev = 0i8;
            for &f in &ins.frames {
                d.push(f.wrapping_sub(prev) as u8);
                prev = f;
            }
        }
        d
    }

    fn cell(note: u8, instrument: u8, volume: u8, effect: u8, param: u8) -> Cell {
        Cell {
            note,
            instrument,
            volume,
            effect,
            param,
        }
    }

    /// C-4 (note 49: 1 = C-0).
    const C4: u8 = 49;

    fn play(data: &[u8], seconds: f32) -> (Vec<f32>, Vec<f32>, (usize, u16, u8, u8)) {
        let mut d = data.to_vec();
        let mut index = XmIndex::new();
        let m = Xm::parse(&mut d, &mut index).unwrap();
        let mut ch = [XmChannel::default(); MAX_CHANNELS];
        let mut p = XmPlayer::new(m, &mut ch);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for _ in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            l.extend(a);
            r.extend(b);
        }
        let pos = p.position();
        (l, r, pos)
    }

    fn one(c: Vec<(usize, Cell)>) -> Vec<Row> {
        let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        for (r, cell) in c {
            rows[r].push((0, cell));
        }
        rows
    }

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        if ups.len() < 2 {
            return 0.0;
        }
        (ups.len() - 1) as f32 * SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    // REQ: ENG-10
    #[test]
    fn delta_coded_samples_decode_and_notes_play_at_pitch_in_both_tables() {
        // C-4 plays the sample at 8363 Hz (a 32-frame wave: 261.3 Hz), linear or Amiga; relative note +12 and
        // finetune +64 (half a semitone) move it.
        let base = 8363.0 / 32.0;
        for linear in [true, false] {
            for (rel, ft, want) in [(0, 0, base), (12, 0, 2.0 * base), (0, 64, base * 2f32.powf(0.5 / 12.0))] {
                let ins = Ins {
                    relative: rel,
                    finetune: ft,
                    ..square()
                };
                let d = module(1, linear, &[ins], &[(64, one(vec![(0, cell(C4, 1, 0, 0, 0))]))], &[0]);
                let (l, _, _) = play(&d, 0.5);
                let f = freq(&l[4_800..]);
                assert!(
                    (f / want - 1.0).abs() < 0.003,
                    "linear {linear} rel {rel} ft {ft}: {f}, want {want}"
                );
            }
        }
        // The decoded data is the original wave.
        let mut d = module(1, true, &[square()], &[(64, one(vec![]))], &[0]);
        let mut index = XmIndex::new();
        let m = Xm::parse(&mut d, &mut index).unwrap();
        let (_, s) = m.instrument(1, C4).unwrap();
        let wave: Vec<f32> = (0..32).map(|i| m.frame(&s, i)).collect();
        assert!(
            wave[..16].iter().all(|&v| v == 0.5) && wave[16..].iter().all(|&v| v == -0.5),
            "{wave:?}"
        );
    }

    // REQ: ENG-10
    #[test]
    fn envelopes_sustain_until_key_off_then_fade() {
        // Volume envelope 0 → 64 over 4 ticks, sustain there, then down to 0 at tick 20; fadeout 4096 a tick
        // (8 ticks to silence).
        let ins = Ins {
            env: vec![(0, 0), (4, 64), (20, 0)],
            sustain: Some(1),
            fadeout: 4_096,
            ..square()
        };
        let d = module(
            1,
            true,
            &[ins],
            &[(64, one(vec![(0, cell(C4, 1, 0, 0, 0)), (4, cell(KEY_OFF, 0, 0, 0, 0))]))],
            &[0],
        );
        let (l, _, _) = play(&d, 0.9);
        // A tick is 960 samples; a row 6 ticks.
        let t = |k: usize| rms(&l[k * 960..(k + 1) * 960]);
        assert!(t(0) < t(2) && t(2) < t(4), "attack {} {} {}", t(0), t(2), t(4));
        assert!((t(10) / t(20) - 1.0).abs() < 0.01, "sustained {} {}", t(10), t(20));
        // Key off at row 4 (tick 24): the envelope goes on down and the fade takes it to silence in 8 ticks.
        assert!(t(27) < t(23) * 0.8, "released {} {}", t(23), t(27));
        assert!(t(34) < 1e-6, "faded {}", t(34));
    }

    // REQ: ENG-10
    #[test]
    fn effects_volume_column_porta_arpeggio_and_flow() {
        let base = 8363.0 / 32.0;
        let pitch = |cells: Vec<(usize, Cell)>, from: f32, to: f32| {
            let d = module(1, true, &[square()], &[(64, one(cells))], &[0]);
            let (l, _, _) = play(&d, to + 0.05);
            freq(&l[(from * SAMPLE_RATE) as usize..(to * SAMPLE_RATE) as usize])
        };
        // 1xx up 8 for 5 ticks: 4608 − 160 (linear units: 1/64 semitone): 2.5 semitones up.
        let up = pitch(vec![(0, cell(C4, 1, 0, 1, 8)), (1, cell(0, 0, 0, 0, 0))], 0.13, 0.5);
        assert!((up / (base * 2f32.powf(160.0 / 768.0)) - 1.0).abs() < 0.005, "1xx {up}");
        // 3xx slides to the next note and stops there.
        let porta = pitch(
            vec![
                (0, cell(C4, 1, 0, 0, 0)),
                (1, cell(C4 + 12, 0, 0, 3, 40)),
                (2, cell(0, 0, 0, 3, 0)),
                (3, cell(0, 0, 0, 3, 0)),
            ],
            0.5,
            0.8,
        );
        assert!((porta / (2.0 * base) - 1.0).abs() < 0.005, "3xx {porta}");
        // 0xy arpeggio raises the average.
        let mut arp = vec![(0, cell(C4, 1, 0, 0, 0x47))];
        arp.extend((1..8).map(|r| (r, cell(0, 0, 0, 0, 0x47))));
        let a = pitch(arp, 0.05, 0.5);
        assert!(a > base * 1.15 && a < base * 1.4, "arpeggio {a}");
        // Volume column: 0x30 is volume 32 (half); 0xC0 pans hard left.
        let d = module(
            1,
            true,
            &[square()],
            &[(64, one(vec![(0, cell(C4, 1, 0x10 + 32, 0, 0))]))],
            &[0],
        );
        let (half, _, _) = play(&d, 0.2);
        let d = module(
            1,
            true,
            &[square()],
            &[(64, one(vec![(0, cell(C4, 1, 0, 0, 0))]))],
            &[0],
        );
        let (full, fr, _) = play(&d, 0.2);
        assert!((rms(&half[960..]) / rms(&full[960..]) - 0.5).abs() < 0.02);
        assert!(
            (rms(&fr[960..]) / rms(&full[960..]) - 1.0).abs() < 0.02,
            "the middle: both sides alike"
        );
        let d = module(
            1,
            true,
            &[square()],
            &[(64, one(vec![(0, cell(C4, 1, 0xC0, 0, 0))]))],
            &[0],
        );
        let (l, r, _) = play(&d, 0.2);
        assert!(rms(&r[960..]) < 1e-6 && rms(&l[960..]) > 0.1, "hard left");
        // Flow: Dxx breaks to row 2 of the next order, Bxx jumps; patterns of 16 rows; speed and BPM from Fxx.
        let p0 = vec![vec![(0, cell(0, 0, 0, 0xF, 3))], vec![(0, cell(0, 0, 0, 0xD, 0x02))]];
        let mut p1: Vec<Row> = (0..16).map(|_| Vec::new()).collect();
        p1[3].push((0, cell(0, 0, 0, 0xF, 150)));
        let d = module(1, true, &[square()], &[(64, p0), (16, p1)], &[0, 1]);
        // Rows of 3 ticks: order 0 rows 0–1, then order 1 from row 2: 14 rows, the last ones at BPM 150.
        let (_, _, pos) = play(&d, 0.6);
        assert_eq!((pos.0, pos.2, pos.3), (1, 3, 150), "{pos:?}");
        // K at tick 2 without a volume envelope: silent from there.
        let d = module(
            1,
            true,
            &[square()],
            &[(64, one(vec![(0, cell(C4, 1, 0, 20, 2))]))],
            &[0],
        );
        let (l, _, _) = play(&d, 0.1);
        assert!(
            rms(&l[..1_920]) > 0.1 && rms(&l[2_000..4_000]) < 1e-6,
            "key off at tick 2"
        );
    }

    // REQ: ENG-10
    #[test]
    fn ping_pong_loops_and_16_bit_samples_and_broken_files() {
        // A ramp looped ping-pong goes up and down instead of jumping back.
        let ins = Ins {
            frames: (0..64).map(|i| (i * 4 - 128) as i8).collect(),
            looped: 2,
            loop_end: 64,
            ..square()
        };
        let d = module(1, true, &[ins], &[(64, one(vec![(0, cell(C4, 1, 0, 0, 0))]))], &[0]);
        let (l, _, _) = play(&d, 0.2);
        let jumps = l[2_000..9_000].windows(2).filter(|w| (w[1] - w[0]).abs() > 0.1).count();
        assert_eq!(jumps, 0, "no saw-tooth jumps");
        assert!(rms(&l[2_000..9_000]) > 0.05);
        // 16-bit delta decoding.
        let mut d16 = [0u8; 6];
        d16[..2].copy_from_slice(&1000u16.to_le_bytes());
        d16[2..4].copy_from_slice(&(-2000i16 as u16).to_le_bytes());
        d16[4..].copy_from_slice(&500u16.to_le_bytes());
        undelta(&mut d16, true);
        let v: Vec<i16> = d16.chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(v, [1000, -1000, -500]);
        // Not an XM; cut short anywhere: refused or plays silence, never panics.
        let mut junk = vec![0u8; 400];
        assert_eq!(Xm::parse(&mut junk, &mut XmIndex::new()).err(), Some(XmError::NotXm));
        let full = module(
            2,
            false,
            &[square(), square()],
            &[(64, one(vec![(0, cell(C4, 2, 0, 0, 0x47))]))],
            &[0, 0],
        );
        for cut in [80, 300, 340, full.len() / 2, full.len() - 3] {
            let mut d = full[..cut].to_vec();
            let mut index = XmIndex::new();
            if let Ok(m) = Xm::parse(&mut d, &mut index) {
                let mut ch = [XmChannel::default(); MAX_CHANNELS];
                let mut p = XmPlayer::new(m, &mut ch);
                for _ in 0..300 {
                    let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
                    p.render(&mut a, &mut b);
                    assert!(a.iter().chain(&b).all(|v| v.is_finite()));
                }
            }
        }
    }
}

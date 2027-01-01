// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scream Tracker 3 modules (.s3m, PLAN M8.5, REQ ENG-10), read in place from a byte slice (no heap): up to 32 PCM
//! channels (AdLib channels are skipped), up to 99 samples (8 or 16 bit, signed or unsigned, looped or not, read
//! from the file as they play), packed patterns. Pitch as ST3 works it out (periods from the note and the sample's
//! C4 speed); speed and tempo; the volume column; the effects A–X: speed, jump, break, volume slides (fine too),
//! portamento (fine and extra fine), tone portamento, vibrato (and fine), tremor, arpeggio, the combined slides,
//! sample offset, retrigger with a volume change, tremolo, the S effects (panning, pattern loop, note cut, note
//! delay, pattern delay), tempo, global volume, panning. Written from the published format description (FireLight's
//! "S3M format" text); effect memory as ST3 keeps it (most effects share one per channel). Linear interpolation;
//! the channels' panning from the header or the default left/right split.

use crate::dsp::fastmath::exp2;
use crate::{BLOCK, SAMPLE_RATE};

pub const MAX_CHANNELS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum S3mError {
    /// Too short, or no `SCRM` signature at offset 0x2C.
    NotS3m,
}

/// ST3's clock: a period's playback rate is this / period (Hz).
const CLOCK: f32 = 14_317_456.0;
/// Periods of the 12 notes of octave 0 (C … B), for a C4 speed of 8363 Hz; each octave up halves them.
const PERIODS: [u32; 12] = [1712, 1616, 1524, 1440, 1356, 1280, 1208, 1140, 1076, 1016, 960, 907];
/// Retrigger's volume changes (`Qxy`, x): `(add, multiply ×16)`.
const RETRIG: [(i8, u8); 16] = [
    (0, 16),
    (-1, 16),
    (-2, 16),
    (-4, 16),
    (-8, 16),
    (-16, 16),
    (0, 11),
    (0, 8),
    (0, 16),
    (1, 16),
    (2, 16),
    (4, 16),
    (8, 16),
    (16, 16),
    (0, 24),
    (0, 32),
];
const SINE: [u8; 32] = [
    0, 24, 49, 74, 97, 120, 141, 161, 180, 197, 212, 224, 235, 244, 250, 253, 255, 253, 250, 244, 235, 224, 212, 197,
    180, 161, 141, 120, 97, 74, 49, 24,
];

fn le16(d: &[u8], at: usize) -> u32 {
    match (d.get(at), d.get(at + 1)) {
        (Some(&a), Some(&b)) => u32::from(a) | u32::from(b) << 8,
        _ => 0,
    }
}

fn le32(d: &[u8], at: usize) -> u32 {
    le16(d, at) | le16(d, at + 2) << 16
}

/// A sample as the player needs it (read from its header when an instrument is set).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sample {
    /// Where its data starts in the file, and its length, loop start and loop end in sample frames.
    start: u32,
    len: u32,
    loop_start: u32,
    loop_end: u32,
    looped: bool,
    bits16: bool,
    volume: u8,
    c4speed: u32,
}

/// One cell of a pattern (255 = nothing for note, volume; 0 = no instrument, no command).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub note: u8,
    pub instrument: u8,
    pub volume: u8,
    pub command: u8,
    pub info: u8,
}

impl Cell {
    pub const EMPTY: Cell = Cell {
        note: 255,
        instrument: 0,
        volume: 255,
        command: 0,
        info: 0,
    };
}

/// A parsed module: its header and where things are in `data`.
#[derive(Clone, Copy, Debug)]
pub struct S3m<'a> {
    data: &'a [u8],
    pub title: &'a [u8],
    orders: &'a [u8],
    ins_ptrs: usize,
    instruments: u16,
    pat_ptrs: usize,
    pub patterns: u16,
    unsigned: bool,
    pub speed: u8,
    pub tempo: u8,
    pub global_volume: u8,
    /// Per channel: its panning 0–15, or `None` when it is off (or an AdLib channel).
    pan: [Option<u8>; MAX_CHANNELS],
}

impl<'a> S3m<'a> {
    pub fn parse(data: &'a [u8]) -> Result<S3m<'a>, S3mError> {
        if data.len() < 0x60 || data.get(0x2C..0x30) != Some(b"SCRM") {
            return Err(S3mError::NotS3m);
        }
        let byte = |at: usize| data.get(at).copied().unwrap_or(0);
        let orders_n = le16(data, 0x20) as usize;
        let instruments = le16(data, 0x22) as u16;
        let patterns = le16(data, 0x24) as u16;
        let orders = data.get(0x60..0x60 + orders_n).unwrap_or(&[]);
        let ins_ptrs = 0x60 + orders_n;
        let pat_ptrs = ins_ptrs + 2 * usize::from(instruments);
        let pans_at = pat_ptrs + 2 * usize::from(patterns);
        let stereo = byte(0x33) & 0x80 != 0;
        let pan_table = byte(0x35) == 252;
        let mut pan = [None; MAX_CHANNELS];
        for (c, p) in pan.iter_mut().enumerate() {
            let setting = byte(0x40 + c);
            if setting >= 16 {
                continue;
            }
            // 0–7 left, 8–15 right (a mono module: the middle).
            let mut v = match (stereo, setting < 8) {
                (false, _) => 8,
                (true, true) => 3,
                (true, false) => 12,
            };
            let t = byte(pans_at + c);
            if pan_table && t & 0x20 != 0 {
                v = t & 0x0F;
            }
            *p = Some(v);
        }
        let title = data.get(..28).unwrap_or(&[]);
        let title = title.split(|&b| b == 0).next().unwrap_or(&[]);
        Ok(S3m {
            data,
            title,
            orders,
            ins_ptrs,
            instruments,
            pat_ptrs,
            patterns,
            unsigned: le16(data, 0x2A) != 1,
            speed: byte(0x31),
            tempo: byte(0x32),
            global_volume: byte(0x30),
            pan,
        })
    }

    /// The channels that play.
    pub fn channels(&self) -> usize {
        self.pan.iter().filter(|p| p.is_some()).count()
    }

    /// Entries in the order list (with the markers).
    pub fn song_len(&self) -> usize {
        self.orders.len()
    }

    /// Sample `n` (1-based); `None` if there is none (or it is an AdLib instrument or empty).
    fn sample(&self, n: u8) -> Option<Sample> {
        if n == 0 || u16::from(n) > self.instruments {
            return None;
        }
        let at = le16(self.data, self.ins_ptrs + 2 * usize::from(n - 1)) as usize * 16;
        let h = self.data.get(at..at + 0x50)?;
        if h[0] != 1 || h.get(0x4C..0x50) != Some(b"SCRS") {
            return None;
        }
        let flags = h[0x1F];
        let bits16 = flags & 4 != 0;
        let start = ((u32::from(h[0x0D]) << 16) | le16(h, 0x0E)) * 16;
        let width = if bits16 { 2 } else { 1 };
        // Clamp to the data the file has.
        let room = (self.data.len() as u32).saturating_sub(start) / width;
        let len = le32(h, 0x10).min(room);
        let loop_end = le32(h, 0x18).min(len);
        let loop_start = le32(h, 0x14).min(loop_end);
        Some(Sample {
            start,
            len,
            loop_start,
            loop_end,
            looped: flags & 1 != 0 && loop_end > loop_start + 1,
            bits16,
            volume: h[0x1C].min(64),
            c4speed: le32(h, 0x20),
        })
    }

    /// Frame `i` of `s` as −1..1 (as the mixer reads it: `fetch8`, `fetch16`).
    #[cfg(test)]
    fn frame(&self, s: &Sample, i: u32) -> f32 {
        let width = if s.bits16 { 2 } else { 1 };
        let start = s.start as usize;
        let data = self.data.get(start..start + s.len as usize * width).unwrap_or(&[]);
        if s.bits16 {
            fetch16(data, i, if self.unsigned { 0x8000 } else { 0 })
        } else {
            fetch8(data, i, if self.unsigned { 0x80 } else { 0 })
        }
    }

    /// Where pattern `p`'s rows start in `data` (after its length word); `None` if it has none.
    fn pattern(&self, p: u8) -> Option<usize> {
        if u16::from(p) >= self.patterns {
            return None;
        }
        let at = le16(self.data, self.pat_ptrs + 2 * usize::from(p)) as usize * 16;
        (at != 0 && at + 2 <= self.data.len()).then_some(at + 2)
    }

    /// Reads row `row` of pattern `p` into `cells` (one per channel; the rest empty).
    pub fn read_row(&self, p: u8, row: u8, cells: &mut [Cell; MAX_CHANNELS]) {
        *cells = [Cell::EMPTY; MAX_CHANNELS];
        let Some(mut at) = self.pattern(p) else { return };
        let byte = |at: usize| self.data.get(at).copied();
        let mut r = 0;
        // Rows are packed: per channel with something, a byte saying what follows; 0 ends the row.
        while r <= row {
            let Some(what) = byte(at) else { return };
            at += 1;
            if what == 0 {
                r += 1;
                continue;
            }
            let mut cell = Cell::EMPTY;
            if what & 32 != 0 {
                cell.note = byte(at).unwrap_or(255);
                cell.instrument = byte(at + 1).unwrap_or(0);
                at += 2;
            }
            if what & 64 != 0 {
                cell.volume = byte(at).unwrap_or(255);
                at += 1;
            }
            if what & 128 != 0 {
                cell.command = byte(at).unwrap_or(0);
                cell.info = byte(at + 1).unwrap_or(0);
                at += 2;
            }
            if r == row
                && let Some(c) = cells.get_mut(usize::from(what & 31))
            {
                *c = cell;
            }
        }
    }
}

/// One channel's state (the caller's space: [`MAX_CHANNELS`] of them, ~2.6 KB, so it needn't sit on the stack).
#[derive(Clone, Copy, Debug, Default)]
pub struct S3mChannel {
    sample: Sample,
    playing: bool,
    /// 32.32 fixed point, in sample frames.
    pos: u64,
    /// ST3 period (0: none), and its target (tone portamento).
    period: u32,
    target: u32,
    volume: i32,
    pan: u8,
    /// This tick's period and volume after vibrato, arpeggio, tremolo, tremor.
    out_period: u32,
    out_volume: i32,
    /// This tick's step through the sample (32.32 frames a sample) and its gains to the left and right (volume,
    /// panning, global volume and the player's gain): worked out once a tick, not per sample.
    step: u64,
    gain_l: f32,
    gain_r: f32,
    /// The row's command and its parameter (after memory).
    command: u8,
    info: u8,
    /// Effect memory: the one most effects share, tone portamento's, vibrato's, the offset's.
    mem: u8,
    porta_mem: u8,
    vib_mem: u8,
    offset_mem: u8,
    vib_pos: u8,
    trem_pos: u8,
    tremor: u8,
    retrig: u8,
    /// Note delay: the cell to play at tick `delay`.
    delayed: Option<Cell>,
    delay: u8,
    loop_row: u8,
    loop_count: u8,
}

/// Plays an [`S3m`] once through (then loops, as trackers do; `ended` says when a pass is over).
pub struct S3mPlayer<'a> {
    m: S3m<'a>,
    ch: &'a mut [S3mChannel; MAX_CHANNELS],
    cells: [Cell; MAX_CHANNELS],
    speed: u8,
    tempo: u8,
    global: i32,
    tick: u8,
    row: u8,
    order: usize,
    pattern: u8,
    left: u32,
    rem: u32,
    pattern_delay: u8,
    /// Tick 0 reads the row (not when a pattern delay repeats it).
    fresh: bool,
    /// Where the next row comes from: a jump or break (`true`: to an order, which counts as visiting it) or a
    /// pattern loop (`false`: the same order).
    next: Option<(usize, u8, bool)>,
    visited: [u32; 8],
    ended: bool,
    /// Output gain (all channels together).
    pub gain: f32,
}

impl<'a> S3mPlayer<'a> {
    /// A player for `m`, its channels in `ch` (set to their starting state here).
    pub fn new(m: S3m<'a>, ch: &'a mut [S3mChannel; MAX_CHANNELS]) -> Self {
        for (c, p) in ch.iter_mut().zip(m.pan.iter()) {
            *c = S3mChannel {
                pan: p.unwrap_or(8),
                ..S3mChannel::default()
            };
        }
        let n = m.channels().max(1) as f32;
        let mut p = S3mPlayer {
            m,
            ch,
            cells: [Cell::EMPTY; MAX_CHANNELS],
            speed: if m.speed == 0 { 6 } else { m.speed },
            tempo: if m.tempo < 32 { 125 } else { m.tempo },
            global: i32::from(m.global_volume.min(64)),
            tick: 0,
            row: 0,
            order: 0,
            pattern: 0,
            left: 0,
            rem: 0,
            pattern_delay: 0,
            fresh: true,
            next: None,
            visited: [0; 8],
            ended: false,
            gain: 0.7 / libm::sqrtf(n),
        };
        p.order = p.playable(0);
        p.visit(p.order);
        p
    }

    /// The first order at or after `o` that names a pattern (254 markers are skipped; 255 or the end wraps to 0).
    fn playable(&self, mut o: usize) -> usize {
        for _ in 0..=self.m.orders.len() {
            match self.m.orders.get(o) {
                Some(&p) if p < 254 => return o,
                Some(&254) => o += 1,
                _ => o = 0,
            }
        }
        0
    }

    fn visit(&mut self, o: usize) {
        let (w, b) = (o / 32 % 8, o % 32);
        if self.visited[w] & (1 << b) != 0 {
            self.ended = true;
        }
        self.visited[w] |= 1 << b;
        self.pattern = self.m.orders.get(o).copied().unwrap_or(0);
    }

    /// One pass of the song is over (it came back to an order it played).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// (order, row, speed, tempo).
    pub fn position(&self) -> (usize, u8, u8, u8) {
        (self.order, self.row, self.speed, self.tempo)
    }

    fn samples_per_tick(&mut self) -> u32 {
        let num = (SAMPLE_RATE as u32) * 5 / 2 + self.rem;
        let bpm = u32::from(self.tempo.max(32));
        self.rem = num % bpm;
        num / bpm
    }

    /// Renders a block (added to `left` and `right`): between ticks, each channel mixes its run of samples in one
    /// go (on the board the per-sample work was what made 15 channels too slow).
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let mut i = 0;
        while i < BLOCK {
            if self.left == 0 {
                self.process_tick();
                self.left = self.samples_per_tick();
                self.set_gains();
            }
            let n = (BLOCK - i).min(self.left as usize);
            let (l, r) = (&mut left[i..i + n], &mut right[i..i + n]);
            for (ch, pan) in self.ch.iter_mut().zip(self.m.pan.iter()) {
                if pan.is_some() {
                    mix(&self.m, ch, l, r);
                }
            }
            self.left -= n as u32;
            i += n;
        }
    }

    /// Each channel's step and gains for this tick.
    fn set_gains(&mut self) {
        let g = self.global as f32 / 64.0 * self.gain;
        for ch in self.ch.iter_mut() {
            let vol = ch.out_volume.clamp(0, 64) as f32 / 64.0 * g;
            let p = f32::from(ch.pan.min(15)) / 15.0;
            ch.gain_l = vol * (1.0 - p);
            ch.gain_r = vol * p;
            ch.step = if ch.out_period == 0 {
                0
            } else {
                (CLOCK / ch.out_period as f32 / SAMPLE_RATE * 4_294_967_296.0) as u64
            };
        }
    }

    /// The period of `note` (octave in the high nibble) for a sample of `c4speed` Hz. ST3 shifts the table's
    /// period by the octave first (`1712 >> 5` = 53: notes up to 1 % sharp high up); here the octave comes last.
    fn period(note: u8, c4speed: u32) -> u32 {
        let (oct, semi) = (u64::from(note >> 4).min(9), usize::from(note & 15).min(11));
        let p = (8363 * 16 * u64::from(PERIODS[semi]) * 16 / u64::from(c4speed.max(1))) >> oct;
        ((p + 8) / 16).clamp(1, u64::from(u32::MAX)) as u32
    }

    /// One tick. A row's ticks run 0..speed; the next row starts (and `position` moves) on the tick after the last
    /// one, or the row plays again while a pattern delay lasts (without reading it again).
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
            self.m.read_row(self.pattern, self.row, &mut self.cells);
            for c in 0..MAX_CHANNELS {
                self.row_start(c);
            }
        }
        for c in 0..MAX_CHANNELS {
            self.tick_effects(c);
        }
        self.tick += 1;
    }

    fn advance_row(&mut self) {
        let (order, row, new_order) = match self.next.take() {
            Some(j) => j,
            None if self.row >= 63 => (self.order + 1, 0, true),
            None => (self.order, self.row + 1, false),
        };
        if new_order {
            let o = self.playable(order);
            self.order = o;
            self.visit(o);
            for ch in self.ch.iter_mut() {
                ch.loop_row = 0;
                ch.loop_count = 0;
            }
        }
        self.row = row.min(63);
    }

    /// Plays a cell's note, instrument and volume on channel `c` (at tick 0, or at a note delay's tick).
    fn trigger(&mut self, c: usize, cell: Cell) {
        let porta = matches!(self.ch[c].command, 7 | 12);
        let m = self.m;
        let ch = &mut self.ch[c];
        if cell.instrument != 0
            && let Some(s) = m.sample(cell.instrument)
        {
            if s != ch.sample || !ch.playing || !porta {
                ch.sample = s;
            }
            ch.volume = i32::from(s.volume);
        }
        match cell.note {
            254 => {
                ch.playing = false;
                ch.period = 0;
            }
            n if n < 254 => {
                let p = Self::period(n, ch.sample.c4speed);
                if porta && ch.playing && ch.period != 0 {
                    ch.target = p;
                } else {
                    ch.period = p;
                    ch.target = p;
                    ch.pos = 0;
                    ch.playing = ch.sample.len > 0;
                    ch.vib_pos = 0;
                    if ch.command == 15 {
                        let o = if ch.info != 0 { ch.info } else { ch.offset_mem };
                        ch.offset_mem = o;
                        ch.pos = u64::from(u32::from(o) * 256) << 32;
                    }
                }
            }
            _ => {}
        }
        if cell.volume <= 64 {
            ch.volume = i32::from(cell.volume);
        }
    }

    /// Tick 0 of a row on channel `c`: the cell (unless delayed) and the effects that act once.
    fn row_start(&mut self, c: usize) {
        let cell = self.cells[c];
        {
            let ch = &mut self.ch[c];
            ch.command = cell.command;
            // Memory: most effects share one; G, H/U and O keep their own.
            ch.info = match cell.command {
                7 => {
                    if cell.info != 0 {
                        ch.porta_mem = cell.info;
                    }
                    ch.porta_mem
                }
                8 | 21 => {
                    let (x, y) = (cell.info >> 4, cell.info & 15);
                    let (mx, my) = (ch.vib_mem >> 4, ch.vib_mem & 15);
                    ch.vib_mem = (if x != 0 { x } else { mx }) << 4 | if y != 0 { y } else { my };
                    ch.vib_mem
                }
                4..=6 | 9..=12 | 17..=19 => {
                    if cell.info != 0 {
                        ch.mem = cell.info;
                    }
                    ch.mem
                }
                _ => cell.info,
            };
            ch.delayed = None;
        }
        let (cmd, info) = (self.ch[c].command, self.ch[c].info);
        let (x, y) = (info >> 4, info & 15);
        if cmd == 19 && x == 0xD && y > 0 {
            self.ch[c].delayed = Some(cell);
            self.ch[c].delay = y;
        } else {
            self.trigger(c, cell);
        }
        let ch = &mut self.ch[c];
        match cmd {
            // A: speed.
            1 if info > 0 => self.speed = info,
            // B: jump to an order.
            2 => self.next = Some((usize::from(info), 0, true)),
            // C: break to a row (decimal digits) of the next order.
            3 => {
                let order = self.next.filter(|n| n.2).map_or(self.order + 1, |(o, _, _)| o);
                self.next = Some((order, (x * 10 + y).min(63), true));
            }
            // D: fine volume slides happen here (DxF up, DFy down).
            4 if y == 15 && x != 0 => ch.volume = (ch.volume + i32::from(x)).min(64),
            4 if x == 15 && y != 0 => ch.volume = (ch.volume - i32::from(y)).max(0),
            // E, F: fine (Fx) and extra fine (Ex) portamento happen here.
            5 if x == 15 => ch.period += u32::from(y) * 4,
            5 if x == 14 => ch.period += u32::from(y),
            6 if x == 15 => ch.period = ch.period.saturating_sub(u32::from(y) * 4).max(1),
            6 if x == 14 => ch.period = ch.period.saturating_sub(u32::from(y)).max(1),
            // Q: the retrigger counter starts.
            17 => ch.retrig = 0,
            19 => match x {
                // S8x: panning.
                8 => ch.pan = y,
                // SBx: pattern loop (x = 0 marks its start).
                0xB if y == 0 => ch.loop_row = self.row,
                0xB => {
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
                // SEx: the row plays x more times.
                0xE => self.pattern_delay = y,
                _ => {}
            },
            // T: tempo.
            20 if info >= 32 => self.tempo = info,
            // V: global volume.
            22 => self.global = i32::from(info.min(64)),
            // X: panning 0–0x80 (0xA4, surround: the middle).
            24 => {
                ch.pan = if info <= 0x80 {
                    ((u32::from(info) * 15 + 64) / 128) as u8
                } else {
                    8
                }
            }
            _ => {}
        }
    }

    /// Every tick on channel `c`: slides and modulations (`out_period`, `out_volume` for this tick).
    fn tick_effects(&mut self, c: usize) {
        let tick = self.tick;
        if let Some(cell) = self.ch[c].delayed
            && tick == self.ch[c].delay
        {
            self.ch[c].delayed = None;
            self.trigger(c, cell);
        }
        let ch = &mut self.ch[c];
        let (cmd, info) = (ch.command, ch.info);
        let (x, y) = (info >> 4, info & 15);
        ch.out_period = ch.period;
        let slide = |ch: &mut S3mChannel| {
            if tick > 0 {
                if y == 0 {
                    ch.volume = (ch.volume + i32::from(x)).min(64);
                } else if x == 0 {
                    ch.volume = (ch.volume - i32::from(y)).max(0);
                }
            }
        };
        let porta = |ch: &mut S3mChannel| {
            if tick > 0 && ch.target != 0 {
                let speed = u32::from(ch.porta_mem) * 4;
                ch.period = if ch.period < ch.target {
                    (ch.period + speed).min(ch.target)
                } else {
                    ch.period.saturating_sub(speed).max(ch.target)
                };
            }
        };
        let vibrato = |ch: &mut S3mChannel, scale: u32| {
            let (speed, depth) = (ch.vib_mem >> 4, ch.vib_mem & 15);
            let d = u32::from(SINE[usize::from(ch.vib_pos & 31)]) * u32::from(depth) * scale / 128;
            ch.out_period = if ch.vib_pos & 32 != 0 {
                ch.period + d
            } else {
                ch.period.saturating_sub(d).max(1)
            };
            if tick > 0 {
                ch.vib_pos = (ch.vib_pos + speed) & 63;
            }
        };
        let mut out_volume = ch.volume;
        match cmd {
            4 => slide(ch),
            5 if tick > 0 && x < 14 => ch.period += u32::from(info) * 4,
            6 if tick > 0 && x < 14 => ch.period = ch.period.saturating_sub(u32::from(info) * 4).max(1),
            7 => porta(ch),
            8 => vibrato(ch, 4),
            21 => vibrato(ch, 1),
            // I: tremor, on x+1 ticks, off y+1.
            9 => {
                let (on, off) = (x + 1, y + 1);
                if ch.tremor % (on + off) >= on {
                    out_volume = 0;
                }
                ch.tremor = ch.tremor.wrapping_add(1);
            }
            // J: arpeggio, the note, +x, +y semitones in turn.
            10 => {
                let semis = [0, x, y][usize::from(tick % 3)];
                ch.out_period = (ch.period as f32 / exp2(f32::from(semis) / 12.0)).max(1.0) as u32;
            }
            11 => {
                vibrato(ch, 4);
                slide(ch);
            }
            12 => {
                porta(ch);
                slide(ch);
            }
            // Q: retrigger every y ticks, changing the volume by x.
            17 => {
                if y > 0 && tick > 0 {
                    ch.retrig += 1;
                    if ch.retrig >= y {
                        ch.retrig = 0;
                        ch.pos = 0;
                        ch.playing = ch.sample.len > 0 && ch.period != 0;
                        let (add, mul) = RETRIG[usize::from(x)];
                        ch.volume = ((ch.volume * i32::from(mul)) / 16 + i32::from(add)).clamp(0, 64);
                    }
                }
            }
            // R: tremolo.
            18 => {
                let (speed, depth) = (x, y);
                let d = i32::from(SINE[usize::from(ch.trem_pos & 31)]) * i32::from(depth) / 64;
                out_volume = if ch.trem_pos & 32 != 0 {
                    ch.volume - d
                } else {
                    ch.volume + d
                };
                if tick > 0 {
                    ch.trem_pos = (ch.trem_pos + speed) & 63;
                }
            }
            // SCx: cut at tick x.
            19 if x == 0xC && tick == y => ch.volume = 0,
            _ => {}
        }
        if !matches!(cmd, 8 | 11 | 21) && cmd != 10 {
            ch.out_period = ch.period;
        }
        ch.out_volume = if matches!(cmd, 9 | 18) {
            out_volume.clamp(0, 64)
        } else {
            ch.volume
        };
    }
}

/// Mixes channel `ch` into `l` and `r` (as many samples as they are long), with a fetch for its sample's format.
fn mix(m: &S3m<'_>, ch: &mut S3mChannel, l: &mut [f32], r: &mut [f32]) {
    if !ch.playing || ch.step == 0 {
        return;
    }
    let s = ch.sample;
    let width = if s.bits16 { 2 } else { 1 };
    let start = s.start as usize;
    let data = m.data.get(start..start + s.len as usize * width).unwrap_or(&[]);
    match (s.bits16, m.unsigned) {
        (false, true) => run(ch, l, r, |i| fetch8(data, i, 0x80)),
        (false, false) => run(ch, l, r, |i| fetch8(data, i, 0)),
        (true, true) => run(ch, l, r, |i| fetch16(data, i, 0x8000)),
        (true, false) => run(ch, l, r, |i| fetch16(data, i, 0)),
    }
}

/// Frame `i` of 8-bit sample data as −1..1 (`flip` 0x80: unsigned data); past the end, silence.
#[inline(always)]
fn fetch8(data: &[u8], i: u32, flip: u8) -> f32 {
    f32::from((data.get(i as usize).copied().unwrap_or(flip) ^ flip) as i8) * (1.0 / 128.0)
}

/// Frame `i` of 16-bit little-endian sample data as −1..1 (`flip` 0x8000: unsigned data); past the end, silence.
#[inline(always)]
fn fetch16(data: &[u8], i: u32, flip: u16) -> f32 {
    let at = 2 * i as usize;
    let v = match (data.get(at), data.get(at + 1)) {
        (Some(&a), Some(&b)) => u16::from_le_bytes([a, b]) ^ flip,
        _ => flip,
    };
    f32::from(v as i16) * (1.0 / 32_768.0)
}

/// The mixing loop: linear interpolation through the sample and its loop at the channel's step and gains.
#[inline(always)]
fn run(ch: &mut S3mChannel, l: &mut [f32], r: &mut [f32], fetch: impl Fn(u32) -> f32) {
    let s = ch.sample;
    let end = if s.looped { s.loop_end } else { s.len };
    let (gl, gr, step) = (ch.gain_l, ch.gain_r, ch.step);
    let mut pos = ch.pos;
    for (lo, ro) in l.iter_mut().zip(r.iter_mut()) {
        let mut idx = (pos >> 32) as u32;
        if idx >= end {
            if s.looped {
                idx = s.loop_start + (idx - s.loop_start) % (s.loop_end - s.loop_start);
                pos = (u64::from(idx) << 32) | (pos & 0xFFFF_FFFF);
            } else {
                ch.playing = false;
                break;
            }
        }
        let frac = (pos & 0xFFFF_FFFF) as f32 * (1.0 / 4_294_967_296.0);
        let next = if idx + 1 < end {
            idx + 1
        } else if s.looped {
            s.loop_start
        } else {
            idx
        };
        let (a, b) = (fetch(idx), fetch(next));
        let v = a + (b - a) * frac;
        *lo += v * gl;
        *ro += v * gr;
        pos = pos.wrapping_add(step);
    }
    ch.pos = pos;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row's cells: (channel, cell).
    type Row = Vec<(u8, Cell)>;

    /// A module: channel settings, samples (8-bit unsigned frames, loop end or 0, C4 speed, volume), patterns of 64
    /// rows (missing rows empty), orders.
    fn module(channels: &[u8], samples: &[(Vec<u8>, u32, u32, u8)], patterns: &[Vec<Row>], orders: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 0x60];
        d[..4].copy_from_slice(b"test");
        d[0x1C] = 0x1A;
        d[0x1D] = 16;
        let set16 = |d: &mut Vec<u8>, at: usize, v: u32| {
            d[at] = v as u8;
            d[at + 1] = (v >> 8) as u8;
        };
        set16(&mut d, 0x20, orders.len() as u32);
        set16(&mut d, 0x22, samples.len() as u32);
        set16(&mut d, 0x24, patterns.len() as u32);
        set16(&mut d, 0x2A, 2); // unsigned samples
        d[0x2C..0x30].copy_from_slice(b"SCRM");
        d[0x30] = 64;
        d[0x31] = 6;
        d[0x32] = 125;
        d[0x33] = 0x80 | 48; // stereo
        for c in 0..32 {
            d[0x40 + c] = channels.get(c).copied().unwrap_or(255);
        }
        d.extend_from_slice(orders);
        let ins_ptrs = d.len();
        d.resize(ins_ptrs + 2 * samples.len() + 2 * patterns.len(), 0);
        let pad = |d: &mut Vec<u8>| d.resize(d.len().div_ceil(16) * 16, 0);
        for (i, (frames, loop_end, c4, vol)) in samples.iter().enumerate() {
            pad(&mut d);
            let at = d.len();
            set16(&mut d, ins_ptrs + 2 * i, (at / 16) as u32);
            d.resize(at + 0x50, 0);
            d[at] = 1;
            let data_at = (at + 0x50).div_ceil(16) * 16;
            d[at + 0x0D] = ((data_at / 16) >> 16) as u8;
            set16(&mut d, at + 0x0E, ((data_at / 16) & 0xFFFF) as u32);
            let set32 = |d: &mut Vec<u8>, a: usize, v: u32| d[a..a + 4].copy_from_slice(&v.to_le_bytes());
            set32(&mut d, at + 0x10, frames.len() as u32);
            set32(&mut d, at + 0x14, 0);
            set32(&mut d, at + 0x18, *loop_end);
            d[at + 0x1C] = *vol;
            d[at + 0x1F] = u8::from(*loop_end > 0);
            set32(&mut d, at + 0x20, *c4);
            d[at + 0x4C..at + 0x50].copy_from_slice(b"SCRS");
            d.resize(data_at, 0);
            d.extend_from_slice(frames);
        }
        for (i, rows) in patterns.iter().enumerate() {
            pad(&mut d);
            let at = d.len();
            set16(&mut d, ins_ptrs + 2 * samples.len() + 2 * i, (at / 16) as u32);
            let mut p = vec![0u8, 0];
            for r in 0..64 {
                for (c, cell) in rows.get(r).map(|r| r.as_slice()).unwrap_or(&[]) {
                    let mut what = *c;
                    let mut body = Vec::new();
                    if cell.note != 255 || cell.instrument != 0 {
                        what |= 32;
                        body.extend([cell.note, cell.instrument]);
                    }
                    if cell.volume != 255 {
                        what |= 64;
                        body.push(cell.volume);
                    }
                    if cell.command != 0 {
                        what |= 128;
                        body.extend([cell.command, cell.info]);
                    }
                    p.push(what);
                    p.extend(body);
                }
                p.push(0);
            }
            let len = p.len() as u32 - 2;
            p[0] = len as u8;
            p[1] = (len >> 8) as u8;
            d.extend(p);
        }
        d
    }

    fn cell(note: u8, instrument: u8, volume: u8, command: char, info: u8) -> Cell {
        Cell {
            note,
            instrument,
            volume,
            command: if command == '-' { 0 } else { command as u8 - b'A' + 1 },
            info,
        }
    }

    /// A 32-frame square wave (unsigned 8-bit), looped.
    fn square() -> (Vec<u8>, u32, u32, u8) {
        (
            (0..32).map(|i| if i < 16 { 0xC0 } else { 0x40 }).collect(),
            32,
            8363,
            64,
        )
    }

    const C4: u8 = 0x40;

    fn render(data: &[u8], blocks: usize) -> (Vec<f32>, Vec<f32>) {
        let mut ch = [S3mChannel::default(); MAX_CHANNELS];

        let mut p = S3mPlayer::new(S3m::parse(data).unwrap(), &mut ch);
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for _ in 0..blocks {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            l.extend(a);
            r.extend(b);
        }
        (l, r)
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

    /// Blocks in `s` seconds.
    fn blocks(s: f32) -> usize {
        (s * SAMPLE_RATE) as usize / BLOCK
    }

    // REQ: ENG-10
    #[test]
    fn notes_play_at_st3_pitch_by_octave_and_c4_speed_and_pan() {
        // C-4 at C4 speed 8363 plays the sample at 8363 Hz: a 32-frame wave is 261.3 Hz. C-5 doubles; so does a C4
        // speed of 16726. Channel 0 is a left channel, 8 a right one.
        let (sq, le, _, v) = square();
        let samples = vec![(sq.clone(), le, 8363, v), (sq, le, 16_726, v)];
        for (note, ins, want) in [
            (C4, 1, 8363.0 / 32.0),
            (0x50, 1, 2.0 * 8363.0 / 32.0),
            (C4, 2, 2.0 * 8363.0 / 32.0),
        ] {
            for (chan, left) in [(0u8, true), (8u8, false)] {
                let pat = vec![vec![(0, cell(note, ins, 255, '-', 0))]];
                let d = module(&[chan], &samples, &[pat], &[0]);
                let (l, r) = render(&d, blocks(0.5));
                let (on, off) = if left { (&l, &r) } else { (&r, &l) };
                let f = freq(&on[4_800..]);
                assert!(
                    (f / want - 1.0).abs() < 0.005,
                    "note {note:x} ins {ins}: {f} Hz, want {want}"
                );
                // ST3's default separation: the other side gets a fifth (pan 3 of 15).
                let ratio = rms(&off[4_800..]) / rms(&on[4_800..]);
                assert!((ratio - 3.0 / 12.0).abs() < 0.02, "chan {chan}: {ratio}");
            }
        }
    }

    // REQ: ENG-10
    #[test]
    fn s8x_and_x_move_a_channel_across() {
        // Channel 0 is a left one; S8F puts it hard right, X40 (0x40 of 0x80) in the middle.
        let sq = square();
        let sides = |c: Cell| {
            let d = module(&[0], std::slice::from_ref(&sq), &[vec![vec![(0, c)]]], &[0]);
            let (l, r) = render(&d, blocks(0.1));
            (rms(&l[960..]), rms(&r[960..]))
        };
        let (l, r) = sides(cell(C4, 1, 255, 'S', 0x8F));
        assert!(l < 1e-6 && r > 0.1, "S8F: {l} {r}");
        let (l, r) = sides(cell(C4, 1, 255, 'X', 0x40));
        assert!((l / r - 7.0 / 8.0).abs() < 0.02, "X40: pan 8 of 15: {l} {r}");
    }

    // REQ: ENG-10
    #[test]
    fn rows_follow_speed_and_tempo_and_the_order_list_skips_markers() {
        // A note every 4 rows, at speed 3 and tempo 150: a row is 3 · 2.5/150 s = 50 ms, so notes come 200 ms apart.
        let sq = square();
        let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        for r in (0..64).step_by(4) {
            rows[r].push((0, cell(C4, 1, 255, '-', 0)));
            rows[r + 1].push((0, cell(255, 0, 255, 'S', 0xC0)));
        }
        rows[0].push((1, cell(255, 0, 255, 'A', 3)));
        rows[0].push((2, cell(255, 0, 255, 'T', 150)));
        let d = module(&[0, 1, 2], &[sq], &[rows], &[254, 0, 255]);
        let m = S3m::parse(&d).unwrap();
        assert_eq!((m.channels(), m.song_len()), (3, 3));
        let (l, _) = render(&d, blocks(1.0));
        let onsets: Vec<usize> = (1..l.len()).filter(|&i| l[i - 1] == 0.0 && l[i] != 0.0).collect();
        assert!(onsets.len() >= 4, "{onsets:?}");
        for w in onsets.windows(2) {
            assert!((w[1] - w[0]).abs_diff(9_600) <= BLOCK, "{onsets:?}");
        }
    }

    // REQ: ENG-10
    #[test]
    fn volume_column_slides_cut_and_global_volume() {
        let sq = square();
        let level = |cells: Vec<(usize, Cell)>, t: f32| {
            let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
            for (r, c) in cells {
                rows[r].push((0, c));
            }
            let d = module(&[0], std::slice::from_ref(&sq), &[rows], &[0]);
            let (l, _) = render(&d, blocks(t + 0.05));
            let at = (t * SAMPLE_RATE) as usize;
            rms(&l[at - 1_000..at])
        };
        let full = level(vec![(0, cell(C4, 1, 255, '-', 0))], 0.3);
        let half = level(vec![(0, cell(C4, 1, 32, '-', 0))], 0.3);
        assert!((half / full - 0.5).abs() < 0.02, "volume column: {}", half / full);
        // D0F... D04 slides down 4 a tick for 5 ticks a row: 64 → 44 after one row (120 ms at speed 6, tempo 125).
        let slid = level(vec![(0, cell(C4, 1, 255, 'D', 0x04))], 0.115);
        assert!((slid / full - 44.0 / 64.0).abs() < 0.03, "slide: {}", slid / full);
        // DF8: fine, 8 down once.
        let fine = level(vec![(0, cell(C4, 1, 255, 'D', 0xF8))], 0.1);
        assert!((fine / full - 56.0 / 64.0).abs() < 0.02, "fine slide: {}", fine / full);
        // SC2 cuts at tick 2; V20 halves everything.
        assert!(level(vec![(0, cell(C4, 1, 255, 'S', 0xC2))], 0.1) < 1e-6, "cut");
        let g = level(vec![(0, cell(C4, 1, 255, 'V', 32))], 0.1);
        assert!((g / full - 0.5).abs() < 0.02, "global: {}", g / full);
    }

    // REQ: ENG-10
    #[test]
    fn pitch_effects_slide_porta_vibrato_and_arpeggio() {
        let sq = square();
        let base = 8363.0 / 32.0;
        let pitch = |cells: Vec<(usize, Cell)>, from: f32, to: f32| {
            let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
            for (r, c) in cells {
                rows[r].push((0, c));
            }
            let d = module(&[0], std::slice::from_ref(&sq), &[rows], &[0]);
            let (l, _) = render(&d, blocks(to + 0.05));
            freq(&l[(from * SAMPLE_RATE) as usize..(to * SAMPLE_RATE) as usize])
        };
        // F (up) 10 for 5 ticks a row: the period 1712 → 1512; E (down) the other way: 1912.
        let up = pitch(
            vec![(0, cell(C4, 1, 255, 'F', 10)), (1, cell(255, 0, 255, '-', 0))],
            0.13,
            0.4,
        );
        assert!((up / (CLOCK / 1512.0 / 32.0) - 1.0).abs() < 0.01, "up {up}");
        let down = pitch(
            vec![(0, cell(C4, 1, 255, 'E', 10)), (1, cell(255, 0, 255, '-', 0))],
            0.13,
            0.4,
        );
        assert!((down / (CLOCK / 1912.0 / 32.0) - 1.0).abs() < 0.01, "down {down}");
        // Extra fine (EE4) moves the period 4 once: 1716.
        let xf = pitch(
            vec![(0, cell(C4, 1, 255, 'E', 0xE4)), (1, cell(255, 0, 255, '-', 0))],
            0.13,
            0.5,
        );
        // (4 of 1712 is 0.23 %; the measure is good to a sample in 17,760.)
        assert!((xf / (CLOCK / 1716.0 / 32.0) - 1.0).abs() < 0.0008, "extra fine {xf}");
        // G slides to the next note and stops there: C-4 → C-5 (period 856) at 40 a tick.
        let g = pitch(
            vec![
                (0, cell(C4, 1, 255, '-', 0)),
                (1, cell(0x50, 0, 255, 'G', 40)),
                (2, cell(255, 0, 255, 'G', 0)),
            ],
            0.4,
            0.7,
        );
        assert!((g / (2.0 * base) - 1.0).abs() < 0.005, "porta {g}");
        // J47: the note, a major third, a fifth: on average about a third above.
        // (On every row: an effect lasts its row.)
        let every = |c: char, info: u8| -> Vec<(usize, Cell)> {
            let mut v = vec![(0, cell(C4, 1, 255, c, info))];
            v.extend((1..8).map(|r| (r, cell(255, 0, 255, c, info))));
            v
        };
        let j = pitch(every('J', 0x47), 0.05, 0.5);
        assert!(j > base * 1.15 && j < base * 1.4, "arpeggio {j}");
        // H vibrato keeps the mean pitch.
        let h = pitch(every('H', 0x48), 0.05, 0.5);
        assert!((h / base - 1.0).abs() < 0.02, "vibrato {h}");
        // … and swings it: 40 ms windows differ by over 2 % (depth 8: 32 period units, ~1.9 % each way).
        let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        for (r, c) in every('H', 0x48) {
            rows[r].push((0, c));
        }
        let d = module(&[0], std::slice::from_ref(&sq), &[rows], &[0]);
        let (l, _) = render(&d, blocks(0.6));
        let f: Vec<f32> = l[2_400..28_800].chunks(1_920).map(freq).collect();
        let (lo, hi) = f.iter().fold((f32::MAX, 0f32), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(hi / lo > 1.02, "vibrato range {lo}–{hi}");
    }

    // REQ: ENG-10
    #[test]
    fn breaks_jumps_loops_and_delays_change_the_way_through() {
        let sq = square();
        // Pattern 0 breaks at row 1 to pattern 1's row 2; pattern 1 jumps back to order 0: a pass is over quickly.
        let mut p0: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        p0[0].push((0, cell(C4, 1, 255, '-', 0)));
        p0[1].push((0, cell(255, 0, 255, 'C', 0x02)));
        let mut p1: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        p1[3].push((0, cell(255, 0, 255, 'B', 0)));
        let d = module(&[0], std::slice::from_ref(&sq), &[p0, p1], &[0, 1]);
        let mut ch = [S3mChannel::default(); MAX_CHANNELS];

        let mut p = S3mPlayer::new(S3m::parse(&d).unwrap(), &mut ch);
        let mut seen = Vec::new();
        for _ in 0..blocks(2.0) {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            let (o, r, _, _) = p.position();
            if seen.last() != Some(&(o, r)) {
                seen.push((o, r));
            }
            if p.ended() {
                break;
            }
        }
        assert!(p.ended(), "{seen:?}");
        assert_eq!(&seen[..4], &[(0, 0), (0, 1), (1, 2), (1, 3)], "{seen:?}");
        // SB0 / SB2 plays rows 0–1 three times; SE1 doubles a row; SD3 delays a note by 3 ticks.
        let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
        rows[0].push((0, cell(255, 0, 255, 'S', 0xB0)));
        rows[1].push((0, cell(255, 0, 255, 'S', 0xB2)));
        let d = module(&[0], std::slice::from_ref(&sq), &[rows], &[0]);
        let mut ch = [S3mChannel::default(); MAX_CHANNELS];

        let mut p = S3mPlayer::new(S3m::parse(&d).unwrap(), &mut ch);
        let mut rows_seen = Vec::new();
        while rows_seen.len() < 8 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            let r = p.position().1;
            if rows_seen.last() != Some(&r) {
                rows_seen.push(r);
            }
        }
        assert_eq!(rows_seen, [0, 1, 0, 1, 0, 1, 2, 3]);
        let onset = |cells: Vec<(usize, Cell)>| {
            let mut rows: Vec<Row> = (0..64).map(|_| Vec::new()).collect();
            for (r, c) in cells {
                rows[r].push((0, c));
            }
            let d = module(&[0], std::slice::from_ref(&sq), &[rows], &[0]);
            let (l, _) = render(&d, blocks(0.6));
            l.iter().position(|&v| v != 0.0).unwrap_or(usize::MAX)
        };
        // A tick at tempo 125 is 20 ms (960 samples).
        assert_eq!(onset(vec![(0, cell(C4, 1, 255, 'S', 0xD3))]).abs_diff(3 * 960), 0);
        // SE1 on row 0: row 1's note comes after two rows' time.
        assert_eq!(
            onset(vec![(0, cell(255, 0, 255, 'S', 0xE1)), (1, cell(C4, 1, 255, '-', 0))]),
            12 * 960
        );
    }

    // REQ: ENG-10
    #[test]
    fn retrigger_offset_tremor_and_samples_of_every_kind() {
        // O: a 512-frame ramp started at offset 1 (256 frames) begins halfway up.
        let ramp: Vec<u8> = (0..512).map(|i| (i / 2) as u8).collect();
        let first = |c: Cell| {
            let d = module(&[0], &[(ramp.clone(), 0, 8363, 64)], &[vec![vec![(0, c)]]], &[0]);
            let (l, _) = render(&d, 4);
            l.iter().copied().find(|&v| v != 0.0).unwrap_or(0.0)
        };
        // (Its first frame is −1, times the gain and the left channel's share.)
        let bottom = first(cell(C4, 1, 255, '-', 0));
        assert!(bottom < -0.5, "from the bottom: {bottom}");
        assert!(first(cell(C4, 1, 255, 'O', 1)).abs() < 0.02, "from the middle");
        // Q: a one-shot ramp retriggered every 2 ticks keeps sounding; without, it ends.
        let shot: Vec<u8> = (0..400).map(|i| if i % 32 < 16 { 0xC0 } else { 0x40 }).collect();
        let tail = |c: Cell| {
            let d = module(&[0], &[(shot.clone(), 0, 8363, 64)], &[vec![vec![(0, c)]]], &[0]);
            let (l, _) = render(&d, blocks(0.1));
            rms(&l[3_000..])
        };
        assert!(tail(cell(C4, 1, 255, '-', 0)) < 1e-6);
        assert!(tail(cell(C4, 1, 255, 'Q', 0x02)) > 0.1);
        // I: tremor 2 on, 2 off: about half the ticks are silent.
        let sq = square();
        let d = module(
            &[0],
            std::slice::from_ref(&sq),
            &[vec![vec![(0, cell(C4, 1, 255, 'I', 0x11))]]],
            &[0],
        );
        let (l, _) = render(&d, blocks(0.12));
        let silent = l.chunks(960).filter(|t| rms(t) < 1e-6).count();
        assert!((2..=4).contains(&silent), "{silent} silent ticks of 6");
        // 16-bit and signed samples play at the same level and pitch as unsigned 8-bit ones.
        let file = module(&[0], &[sq], &[vec![vec![(0, cell(C4, 1, 255, '-', 0))]]], &[0]);
        let m = S3m::parse(&file).unwrap();
        let s8 = m.sample(1).unwrap();
        let mut signed = m;
        signed.unsigned = false;
        assert!((m.frame(&s8, 0) - 0.5).abs() < 1e-6 && (signed.frame(&s8, 0) + 0.5).abs() < 1e-6);
        let data16: Vec<u8> = [0x4000u16, 0xC000].iter().flat_map(|v| v.to_le_bytes()).collect();
        let s16 = Sample {
            start: 0,
            len: 2,
            bits16: true,
            ..s8
        };
        let m16 = S3m { data: &data16, ..m };
        assert!((m16.frame(&s16, 0) + 0.5).abs() < 1e-6 && (m16.frame(&s16, 1) - 0.5).abs() < 1e-6);
    }

    // REQ: ENG-10
    #[test]
    fn broken_files_are_refused_or_play_without_panicking() {
        assert_eq!(S3m::parse(b"too short").err(), Some(S3mError::NotS3m));
        assert_eq!(S3m::parse(&[0u8; 200]).err(), Some(S3mError::NotS3m));
        let sq = square();
        let pat = vec![vec![(0, cell(C4, 1, 255, 'J', 0x47))]];
        let d = module(&[0, 8], &[sq], &[pat], &[0]);
        // Cut short anywhere after the header: still plays (silence where data is missing), never panics.
        for cut in [0x60, 0x70, 0x90, d.len() / 2, d.len() - 5] {
            if let Ok(m) = S3m::parse(&d[..cut]) {
                let mut ch = [S3mChannel::default(); MAX_CHANNELS];

                let mut p = S3mPlayer::new(m, &mut ch);
                for _ in 0..200 {
                    let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
                    p.render(&mut a, &mut b);
                    assert!(a.iter().chain(&b).all(|v| v.is_finite()));
                }
            }
        }
        // Garbage pattern pointers and an order list of markers only.
        let mut bad = d.clone();
        bad[0x60 + 1 + 2] = 0xFF;
        bad[0x60 + 1 + 3] = 0xFF;
        let mut ch = [S3mChannel::default(); MAX_CHANNELS];

        let mut p = S3mPlayer::new(S3m::parse(&bad).unwrap(), &mut ch);
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        for _ in 0..100 {
            p.render(&mut a, &mut b);
        }
        let markers = module(&[0], &[square()], &[vec![]], &[254, 254]);
        let mut ch = [S3mChannel::default(); MAX_CHANNELS];

        let mut p = S3mPlayer::new(S3m::parse(&markers).unwrap(), &mut ch);
        p.render(&mut a, &mut b);
    }
}

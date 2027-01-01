// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! ProTracker module player (PLAN M8.4, REQ ENG-10): .mod files with 4–8 channels (`M.K.`, `M!K!`, `FLT4`, `4CHN`,
//! `6CHN`, `8CHN`, `OCTA`, `CD81`, `xxCH`), 31 samples, read in place from a byte slice (no heap). Paula pitch
//! (PAL clock), speed and tempo (`F`), and the ProTracker effects: arpeggio, portamento, tone portamento, vibrato,
//! tremolo, sample offset, volume slide, position jump, set volume, pattern break, the `E` effects (fine slides, loop,
//! retrigger, note cut and delay, pattern delay). Linear interpolation; Amiga panning (L R R L) with partial
//! separation.

use crate::BLOCK;

pub const MAX_CHANNELS: usize = 8;
const SAMPLES: usize = 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModError {
    /// Too short, or no known 4–8 channel signature at offset 1080 (old 15-sample modules aren't played).
    NotAModule,
}

#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    /// Where its data starts in the file.
    start: usize,
    /// Bytes.
    len: u32,
    /// −8..=7, eighths of a semitone.
    finetune: i8,
    volume: u8,
    loop_start: u32,
    /// Bytes; a loop plays when it is longer than 2.
    loop_len: u32,
}

/// One cell of a pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub sample: u8,
    pub period: u16,
    pub effect: u8,
    pub param: u8,
}

/// A parsed module: header fields and where things are in `data`.
#[derive(Clone, Copy, Debug)]
pub struct Module<'a> {
    data: &'a [u8],
    samples: [Sample; SAMPLES],
    pub song_len: u8,
    orders: [u8; 128],
    pub channels: u8,
    patterns_at: usize,
}

fn be16(d: &[u8], at: usize) -> u32 {
    match (d.get(at), d.get(at + 1)) {
        (Some(&a), Some(&b)) => u32::from(a) << 8 | u32::from(b),
        _ => 0,
    }
}

impl<'a> Module<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Module<'a>, ModError> {
        let sig = data.get(1080..1084).ok_or(ModError::NotAModule)?;
        let channels = match sig {
            b"M.K." | b"M!K!" | b"FLT4" | b"4CHN" => 4,
            b"6CHN" => 6,
            b"8CHN" | b"OCTA" | b"CD81" | b"FLT8" => 8,
            [a, b, b'C', b'H'] if a.is_ascii_digit() && b.is_ascii_digit() => (a - b'0') * 10 + (b - b'0'),
            [a, b'C', b'H', b'N'] if a.is_ascii_digit() => a - b'0',
            _ => return Err(ModError::NotAModule),
        };
        if !(1..=MAX_CHANNELS as u8).contains(&channels) {
            return Err(ModError::NotAModule);
        }
        let song_len = data.get(950).copied().unwrap_or(0).clamp(1, 128);
        let mut orders = [0u8; 128];
        if let Some(o) = data.get(952..1080) {
            orders.copy_from_slice(o);
        }
        let n_patterns = orders.iter().take(usize::from(song_len)).max().copied().unwrap_or(0) as usize + 1;
        let patterns_at = 1084;
        let pattern_bytes = 64 * 4 * usize::from(channels);
        let mut at = patterns_at + n_patterns * pattern_bytes;
        let mut samples = [Sample::default(); SAMPLES];
        for (i, s) in samples.iter_mut().enumerate() {
            let h = 20 + 30 * i;
            let len = be16(data, h + 22) * 2;
            let ft = data.get(h + 24).copied().unwrap_or(0) & 0x0F;
            let loop_start = be16(data, h + 26) * 2;
            let loop_len = be16(data, h + 28) * 2;
            // Clamp to the file (truncated modules are common) and the loop to the sample.
            let avail = data.len().saturating_sub(at) as u32;
            let len = len.min(avail);
            let loop_start = loop_start.min(len);
            *s = Sample {
                start: at,
                len,
                finetune: if ft >= 8 { ft as i8 - 16 } else { ft as i8 },
                volume: data.get(h + 25).copied().unwrap_or(0).min(64),
                loop_start,
                loop_len: loop_len.min(len - loop_start),
            };
            at += len as usize;
        }
        Ok(Module {
            data,
            samples,
            song_len,
            orders,
            channels,
            patterns_at,
        })
    }

    /// The pattern played at song position `order`.
    pub fn pattern_at(&self, order: u8) -> u8 {
        self.orders.get(usize::from(order)).copied().unwrap_or(0)
    }

    pub fn note(&self, pattern: u8, row: u8, ch: u8) -> Note {
        let at = self.patterns_at
            + (usize::from(pattern) * 64 + usize::from(row)) * 4 * usize::from(self.channels)
            + 4 * usize::from(ch);
        match self.data.get(at..at + 4) {
            Some(&[a, b, c, d]) => Note {
                sample: (a & 0xF0) | (c >> 4),
                period: u16::from(a & 0x0F) << 8 | u16::from(b),
                effect: c & 0x0F,
                param: d,
            },
            _ => Note::default(),
        }
    }

    /// A byte of sample `s` (1-based), as −1..1.
    fn byte(&self, s: &Sample, i: u32) -> f32 {
        let v = self.data.get(s.start + i as usize).copied().unwrap_or(0) as i8;
        f32::from(v) / 128.0
    }
}

/// Half a sine, 32 steps (ProTracker's vibrato and tremolo table).
const SINE: [u8; 32] = [
    0, 24, 49, 74, 97, 120, 141, 161, 180, 197, 212, 224, 235, 244, 250, 253, 255, 253, 250, 244, 235, 224, 212, 197,
    180, 161, 141, 120, 97, 74, 49, 24,
];

/// Paula's clock (PAL) over 2: a period's playback rate is this / period.
pub const PAULA_HZ: f32 = 3_546_895.0;

/// 2^(x/12) for a few semitones (no `powf` per tick on the board).
fn semitones(x: i32) -> f32 {
    crate::dsp::fastmath::exp2(x as f32 / 12.0)
}

#[derive(Clone, Copy, Debug, Default)]
struct Channel {
    sample: u8,
    /// 32.32 fixed point, in bytes.
    pos: u64,
    playing: bool,
    period: u16,
    /// Arpeggio and vibrato move the played period from `period` (this tick only).
    out_period: u16,
    finetune: i8,
    volume: i16,
    out_volume: i16,
    target: u16,
    porta_speed: u8,
    vib_pos: u8,
    vib_speed: u8,
    vib_depth: u8,
    trem_pos: u8,
    trem_speed: u8,
    trem_depth: u8,
    offset_mem: u8,
    loop_row: u8,
    loop_count: u8,
    /// The row's note waits for this tick (`ED`).
    delay: u8,
    note: Note,
}

/// A module playing.
#[derive(Clone, Copy, Debug)]
pub struct ModPlayer<'a> {
    m: Module<'a>,
    ch: [Channel; MAX_CHANNELS],
    speed: u8,
    bpm: u8,
    tick: u8,
    row: u8,
    order: u8,
    /// Samples left in this tick, and the remainder of the tick length (exact over time).
    left: u32,
    rem: u32,
    pattern_delay: u8,
    /// The current row is still to be read (its tick 0).
    row_pending: bool,
    next_order: Option<u8>,
    next_row: Option<u8>,
    visited: [u32; 4],
    ended: bool,
    /// Gain per channel, and how much of each channel goes to the other side (0 hard Amiga panning, 0.5 mono).
    pub gain: f32,
    pub cross: f32,
}

impl<'a> ModPlayer<'a> {
    pub fn new(m: Module<'a>) -> Self {
        let mut p = ModPlayer {
            m,
            ch: [Channel::default(); MAX_CHANNELS],
            speed: 6,
            bpm: 125,
            tick: 0,
            row: 0,
            order: 0,
            left: 0,
            rem: 0,
            pattern_delay: 0,
            row_pending: true,
            next_order: None,
            next_row: None,
            visited: [0; 4],
            ended: false,
            gain: 0.3,
            cross: 0.25,
        };
        p.visit(0);
        p
    }

    /// The song has come back to a position it played (or ran out): one pass is over. It keeps playing (looping).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Position, for tests and display: (order, row, tick).
    pub fn position(&self) -> (u8, u8, u8) {
        (self.order, self.row, self.tick)
    }

    pub fn tempo(&self) -> (u8, u8) {
        (self.speed, self.bpm)
    }

    fn visit(&mut self, order: u8) {
        let (w, b) = (usize::from(order / 32), order % 32);
        if let Some(word) = self.visited.get_mut(w) {
            if *word & (1 << b) != 0 {
                self.ended = true;
            }
            *word |= 1 << b;
        }
    }

    fn samples_per_tick(&mut self) -> u32 {
        // 2.5 / BPM seconds: SAMPLE_RATE · 2.5 / bpm, with the remainder carried.
        let num = (crate::SAMPLE_RATE as u32) * 5 / 2 + self.rem;
        let bpm = u32::from(self.bpm.max(32));
        self.rem = num % bpm;
        num / bpm
    }

    /// Renders a block (added to `left` and `right`).
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        for i in 0..BLOCK {
            if self.left == 0 {
                self.process_tick();
                self.left = self.samples_per_tick();
            }
            self.left -= 1;
            let (mut l, mut r) = (0.0, 0.0);
            for c in 0..usize::from(self.m.channels) {
                let v = self.voice(c);
                // Amiga panning: channels 0 and 3 left, 1 and 2 right (repeating for more channels).
                if matches!(c % 4, 0 | 3) {
                    l += v * (1.0 - self.cross);
                    r += v * self.cross;
                } else {
                    r += v * (1.0 - self.cross);
                    l += v * self.cross;
                }
            }
            left[i] += l * self.gain;
            right[i] += r * self.gain;
        }
    }

    /// One sample of channel `c`, advancing it.
    fn voice(&mut self, c: usize) -> f32 {
        let Some(ch) = self.ch.get_mut(c) else { return 0.0 };
        if !ch.playing || ch.sample == 0 || ch.out_period == 0 {
            return 0.0;
        }
        let Some(s) = self.m.samples.get(usize::from(ch.sample - 1)).copied() else {
            return 0.0;
        };
        let looped = s.loop_len > 2;
        let end = if looped { s.loop_start + s.loop_len } else { s.len };
        let mut idx = (ch.pos >> 32) as u32;
        if idx >= end {
            if looped {
                idx = s.loop_start + (idx - s.loop_start) % s.loop_len;
                ch.pos = (u64::from(idx) << 32) | (ch.pos & 0xFFFF_FFFF);
            } else {
                ch.playing = false;
                return 0.0;
            }
        }
        let frac = (ch.pos & 0xFFFF_FFFF) as f32 / 4_294_967_296.0;
        let next = if idx + 1 < end {
            idx + 1
        } else if looped {
            s.loop_start
        } else {
            idx
        };
        let (a, b) = (self.m.byte(&s, idx), self.m.byte(&s, next));
        let step = PAULA_HZ / f32::from(ch.out_period) / crate::SAMPLE_RATE;
        ch.pos = ch.pos.wrapping_add((step * 4_294_967_296.0) as u64);
        (a + (b - a) * frac) * f32::from(ch.out_volume.clamp(0, 64)) / 64.0
    }

    /// The period of `period` moved by `ft` eighths of a semitone (finetune) and `semis` semitones.
    fn tune(period: u16, ft: i8, semis: i32) -> u16 {
        if period == 0 {
            return 0;
        }
        let f = crate::dsp::fastmath::exp2(-(f32::from(ft) / 96.0)) / semitones(semis);
        (f32::from(period) * f).clamp(28.0, 4000.0) as u16
    }

    /// One tick. A row's ticks run 0..speed; the next row starts (and `position` moves) on the tick after the
    /// last. `EEx` plays the row's ticks x more times without reading it again.
    fn process_tick(&mut self) {
        if self.tick >= self.speed {
            self.tick = 0;
            self.pattern_delay = self.pattern_delay.saturating_sub(1);
            if self.pattern_delay == 0 {
                self.advance_row();
                self.row_pending = true;
            }
        }
        if self.tick == 0 && self.row_pending {
            self.row_pending = false;
            self.read_row();
        } else {
            for c in 0..usize::from(self.m.channels) {
                self.tick_effects(c);
            }
        }
        self.tick += 1;
    }

    fn advance_row(&mut self) {
        let (order, row) = match (self.next_order.take(), self.next_row.take()) {
            (Some(o), r) => (o, r.unwrap_or(0)),
            (None, Some(r)) => (self.order.wrapping_add(1), r),
            (None, None) if self.row >= 63 => (self.order.wrapping_add(1), 0),
            (None, None) => (self.order, self.row + 1),
        };
        let order = if order >= self.m.song_len { 0 } else { order };
        if order != self.order {
            self.visit(order);
            for ch in &mut self.ch {
                ch.loop_row = 0;
            }
        }
        self.order = order;
        self.row = row.min(63);
    }

    fn read_row(&mut self) {
        let pattern = self.m.pattern_at(self.order);
        for c in 0..usize::from(self.m.channels) {
            let n = self.m.note(pattern, self.row, c as u8);
            let Some(ch) = self.ch.get_mut(c) else { continue };
            ch.note = n;
            ch.out_volume = ch.volume;
            ch.delay = if n.effect == 0xE && n.param >> 4 == 0xD {
                n.param & 0xF
            } else {
                0
            };
            if ch.delay == 0 {
                Self::trigger(&self.m, ch);
            }
            self.row_effects(c);
            // Tick 0 plays the note as it is (arpeggio's root, vibrato's centre).
            if let Some(ch) = self.ch.get_mut(c) {
                ch.out_volume = ch.volume;
                ch.out_period = ch.period;
            }
        }
    }

    /// The row's instrument and note (now, or at its delay tick).
    fn trigger(m: &Module<'_>, ch: &mut Channel) {
        let n = ch.note;
        if n.sample != 0
            && let Some(s) = m.samples.get(usize::from(n.sample - 1))
        {
            ch.sample = n.sample;
            ch.volume = i16::from(s.volume);
            ch.finetune = s.finetune;
        }
        if n.period != 0 {
            let p = Self::tune(n.period, ch.finetune, 0);
            if matches!(n.effect, 3 | 5) {
                ch.target = p;
            } else {
                ch.period = p;
                ch.out_period = p;
                ch.pos = 0;
                ch.playing = true;
                ch.vib_pos = 0;
                ch.trem_pos = 0;
                if n.effect == 9 {
                    if n.param != 0 {
                        ch.offset_mem = n.param;
                    }
                    ch.pos = u64::from(u32::from(ch.offset_mem) * 256) << 32;
                }
            }
        }
    }

    /// Effects on tick 0.
    fn row_effects(&mut self, c: usize) {
        let Some(ch) = self.ch.get_mut(c) else { return };
        let (e, p) = (ch.note.effect, ch.note.param);
        let (x, y) = (p >> 4, p & 0x0F);
        match e {
            3 if p != 0 => ch.porta_speed = p,
            4 => {
                if x != 0 {
                    ch.vib_speed = x;
                }
                if y != 0 {
                    ch.vib_depth = y;
                }
            }
            7 => {
                if x != 0 {
                    ch.trem_speed = x;
                }
                if y != 0 {
                    ch.trem_depth = y;
                }
            }
            0xB => {
                self.next_order = Some(p);
                self.next_row.get_or_insert(0);
            }
            0xC => ch.volume = i16::from(p.min(64)),
            0xD => self.next_row = Some((x * 10 + y).min(63)),
            0xE => match x {
                1 => ch.period = ch.period.saturating_sub(u16::from(y)).max(113),
                2 => ch.period = (ch.period + u16::from(y)).min(856),
                5 => ch.finetune = if y >= 8 { y as i8 - 16 } else { y as i8 },
                6 => {
                    if y == 0 {
                        ch.loop_row = self.row;
                    } else if ch.loop_count == 0 {
                        ch.loop_count = y;
                        self.next_row = Some(ch.loop_row);
                        self.next_order = Some(self.order);
                    } else {
                        ch.loop_count -= 1;
                        if ch.loop_count > 0 {
                            self.next_row = Some(ch.loop_row);
                            self.next_order = Some(self.order);
                        }
                    }
                }
                0xA => ch.volume = (ch.volume + i16::from(y)).min(64),
                0xB => ch.volume = (ch.volume - i16::from(y)).max(0),
                0xC if y == 0 => ch.volume = 0,
                0xE => self.pattern_delay = y + 1,
                _ => {}
            },
            0xF if p != 0 => {
                if p < 32 {
                    self.speed = p;
                } else {
                    self.bpm = p;
                }
            }
            _ => {}
        }
    }

    /// Effects on ticks after the first.
    fn tick_effects(&mut self, c: usize) {
        let tick = self.tick;
        let m = self.m;
        let Some(ch) = self.ch.get_mut(c) else { return };
        let (e, p) = (ch.note.effect, ch.note.param);
        let (x, y) = (p >> 4, p & 0x0F);
        ch.out_period = ch.period;
        let slide = |ch: &mut Channel| {
            if x > 0 {
                ch.volume = (ch.volume + i16::from(x)).min(64);
            } else {
                ch.volume = (ch.volume - i16::from(y)).max(0);
            }
        };
        let porta = |ch: &mut Channel| {
            if ch.target != 0 {
                let s = u16::from(ch.porta_speed);
                ch.period = if ch.period < ch.target {
                    (ch.period + s).min(ch.target)
                } else {
                    ch.period.saturating_sub(s).max(ch.target)
                };
                ch.out_period = ch.period;
            }
        };
        let vibrato = |ch: &mut Channel| {
            let d = i32::from(SINE[usize::from(ch.vib_pos & 31)]) * i32::from(ch.vib_depth) / 128;
            let d = if ch.vib_pos & 32 != 0 { -d } else { d };
            ch.out_period = (i32::from(ch.period) + d).clamp(28, 4000) as u16;
            ch.vib_pos = (ch.vib_pos + ch.vib_speed) & 63;
        };
        match e {
            0 if p != 0 => {
                let semis = match tick % 3 {
                    1 => i32::from(x),
                    2 => i32::from(y),
                    _ => 0,
                };
                ch.out_period = Self::tune(ch.period, 0, semis);
            }
            1 => {
                ch.period = ch.period.saturating_sub(u16::from(p)).max(113);
                ch.out_period = ch.period;
            }
            2 => {
                ch.period = (ch.period + u16::from(p)).min(856);
                ch.out_period = ch.period;
            }
            3 => porta(ch),
            4 => vibrato(ch),
            5 => {
                porta(ch);
                slide(ch);
            }
            6 => {
                vibrato(ch);
                slide(ch);
            }
            7 => {
                let d = i16::from(SINE[usize::from(ch.trem_pos & 31)]) * i16::from(ch.trem_depth) / 64;
                let d = if ch.trem_pos & 32 != 0 { -d } else { d };
                ch.out_volume = (ch.volume + d).clamp(0, 64);
                ch.trem_pos = (ch.trem_pos + ch.trem_speed) & 63;
                return;
            }
            0xA => slide(ch),
            0xE => match x {
                9 if y != 0 && tick.is_multiple_of(y) => {
                    ch.pos = 0;
                    ch.playing = true;
                }
                0xC if tick == y => ch.volume = 0,
                0xD if tick == y => Self::trigger(&m, ch),
                _ => {}
            },
            _ => {}
        }
        ch.out_volume = ch.volume;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module: `channels`, one 32-byte looped square-ish sample (sample 1), `rows[pattern][row][ch]` notes, the
    /// order list.
    fn module(channels: u8, patterns: &[Vec<Vec<Note>>], orders: &[u8]) -> Vec<u8> {
        let mut d = vec![0u8; 1084];
        d[..4].copy_from_slice(b"test");
        // Sample 1: 32 bytes (16 words), volume 64, loop over all of it.
        let h = 20;
        d[h + 22..h + 24].copy_from_slice(&16u16.to_be_bytes());
        d[h + 25] = 64;
        d[h + 26..h + 28].copy_from_slice(&0u16.to_be_bytes());
        d[h + 28..h + 30].copy_from_slice(&16u16.to_be_bytes());
        // Sample 2: 64 bytes, not looped (a one-shot), volume 32.
        let h = 50;
        d[h + 22..h + 24].copy_from_slice(&32u16.to_be_bytes());
        d[h + 25] = 32;
        d[h + 28..h + 30].copy_from_slice(&1u16.to_be_bytes());
        d[950] = orders.len() as u8;
        d[952..952 + orders.len()].copy_from_slice(orders);
        d[1080..1084].copy_from_slice(match channels {
            4 => b"M.K.",
            6 => b"6CHN",
            _ => b"8CHN",
        });
        for pat in patterns {
            for r in 0..64 {
                for c in 0..usize::from(channels) {
                    let n = pat.get(r).and_then(|row| row.get(c)).copied().unwrap_or_default();
                    d.push((n.sample & 0xF0) | (n.period >> 8) as u8);
                    d.push(n.period as u8);
                    d.push((n.sample << 4) | (n.effect & 0x0F));
                    d.push(n.param);
                }
            }
        }
        // Sample data: a 32-byte square (one cycle), then a 64-byte ramp.
        d.extend((0..32).map(|i| if i < 16 { 100u8 } else { (-100i8) as u8 }));
        d.extend((0..64).map(|i| (i as i8 * 2) as u8));
        d
    }

    fn n(sample: u8, period: u16, effect: u8, param: u8) -> Note {
        Note {
            sample,
            period,
            effect,
            param,
        }
    }

    fn render(data: &[u8], blocks: usize) -> (Vec<f32>, Vec<f32>) {
        let mut p = ModPlayer::new(Module::parse(data).unwrap());
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for _ in 0..blocks {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            l.extend(a);
            r.extend(b);
        }
        (l, r)
    }

    /// Cycles per second from rising zero crossings.
    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        let (a, b) = (ups[0], *ups.last().unwrap());
        (ups.len() - 1) as f32 * crate::SAMPLE_RATE / (b - a) as f32
    }

    // REQ: ENG-10
    #[test]
    fn a_note_plays_at_paulas_pitch_and_pans_amiga_style() {
        // C-3 (period 214) on channel 0: a 32-byte cycle at 3,546,895 / 214 bytes/s = 518.0 Hz.
        let data = module(4, &[vec![vec![n(1, 214, 0, 0)]]], &[0]);
        let (l, r) = render(&data, 300);
        let f = freq(&l[2_000..9_000]);
        assert!((f / (PAULA_HZ / 214.0 / 32.0) - 1.0).abs() < 0.005, "{f} Hz");
        // Channel 0 is a left channel.
        let e = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>();
        assert!(e(&l) > 4.0 * e(&r), "left {} right {}", e(&l), e(&r));
        // A finetune +7 sample plays 7/8 of a semitone higher.
        let mut data = data;
        data[20 + 24] = 7;
        let f2 = freq(&render(&data, 300).0[2_000..9_000]);
        let want = f * 2f32.powf(7.0 / 96.0);
        assert!((f2 / want - 1.0).abs() < 0.005, "{f2} vs {want}");
    }

    // REQ: ENG-10
    #[test]
    fn rows_follow_speed_and_tempo_and_the_order_list() {
        // Speed 6 at 125 BPM: a tick is 960 samples, a row 5,760. F03 then F8C (140 BPM): a row is 3 · 857.14.
        let rows = vec![
            vec![n(1, 214, 0xF, 6)],
            vec![],
            vec![n(0, 0, 0xF, 3)],
            vec![n(0, 0, 0xF, 140)],
        ];
        let data = module(4, &[rows, vec![]], &[0, 1, 0]);
        let mut p = ModPlayer::new(Module::parse(&data).unwrap());
        let mut at = Vec::new();
        let mut last = p.position();
        // Pattern 0 runs 64 rows (about 165,000 samples at speed 3 and 140 BPM), then pattern 1 (as long), then
        // pattern 0 again (order 2, from about 330,000).
        for block in 0..12_000 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            let pos = p.position();
            if (pos.0, pos.1) != (last.0, last.1) {
                at.push((block * BLOCK, pos.0, pos.1));
            }
            last = pos;
        }
        // Rows 1 and 2 start 5,760 samples apart (to the block: 32 samples).
        let r1 = at.iter().find(|a| (a.1, a.2) == (0, 1)).unwrap().0;
        let r2 = at.iter().find(|a| (a.1, a.2) == (0, 2)).unwrap().0;
        assert!((r2 - r1).abs_diff(5_760) <= BLOCK, "{r1} {r2}");
        // After F03 a row is 3 ticks (2,880); after F8C (140 BPM) 3 · 857 = 2,571.
        let r3 = at.iter().find(|a| (a.1, a.2) == (0, 3)).unwrap().0;
        let r4 = at.iter().find(|a| (a.1, a.2) == (0, 4)).unwrap().0;
        assert!((r3 - r2).abs_diff(2_880) <= BLOCK, "{}", r3 - r2);
        assert!((r4 - r3).abs_diff(2_571) <= BLOCK, "{}", r4 - r3);
        assert_eq!(p.tempo(), (3, 140));
        // The order list: pattern 0, 1, then 0 again (the song has come round: ended).
        assert!(at.iter().any(|a| (a.1, a.2) == (1, 0)));
        assert!(at.iter().any(|a| (a.1, a.2) == (2, 0)));
        assert!(!p.ended());
        // Order 2 ends near 495,000 samples and the song wraps to order 0, played before.
        for _ in 0..6_000 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
        }
        assert!(p.ended(), "back at the start");
    }

    // REQ: ENG-10
    #[test]
    fn pattern_break_position_jump_and_loop_change_the_way_through() {
        // Row 0: D10 (break to row 10 of the next pattern). Pattern 1 row 10: B02 (jump to order 2).
        let mut p1 = vec![vec![]; 11];
        p1[10] = vec![n(0, 0, 0xB, 2)];
        let data = module(4, &[vec![vec![n(1, 214, 0xD, 0x10)]], p1, vec![]], &[0, 1, 2]);
        let mut p = ModPlayer::new(Module::parse(&data).unwrap());
        let mut seen = Vec::new();
        for _ in 0..1_000 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            let (o, r, _) = p.position();
            if seen.last() != Some(&(o, r)) {
                seen.push((o, r));
            }
        }
        assert_eq!(&seen[..4], &[(0, 0), (1, 10), (2, 0), (2, 1)], "{seen:?}");
        // E60 at row 0, E62 at row 2: rows 0–2 play three times, then row 3.
        let rows = vec![vec![n(1, 214, 0xE, 0x60)], vec![], vec![n(0, 0, 0xE, 0x62)]];
        let data = module(4, &[rows], &[0]);
        let mut p = ModPlayer::new(Module::parse(&data).unwrap());
        let mut seen = Vec::new();
        for _ in 0..1_800 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            p.render(&mut a, &mut b);
            let r = p.position().1;
            if seen.last() != Some(&r) {
                seen.push(r);
            }
        }
        assert_eq!(&seen[..10], &[0, 1, 2, 0, 1, 2, 0, 1, 2, 3], "{seen:?}");
    }

    // REQ: ENG-10
    #[test]
    fn volume_effects_set_slide_and_cut() {
        let level = |rows: Vec<Vec<Note>>, from: usize, to: usize| {
            let (l, _) = render(&module(4, &[rows], &[0]), 200);
            let x = &l[from..to];
            (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
        };
        let full = level(vec![vec![n(1, 214, 0, 0)]], 1_000, 5_000);
        // C20: half volume.
        let half = level(vec![vec![n(1, 214, 0xC, 0x20)]], 1_000, 5_000);
        assert!((half / full - 0.5).abs() < 0.02, "{half} vs {full}");
        // A04: down 4 per tick after the first: by the row's end (5 ticks) 64 → 44.
        let slid = level(vec![vec![n(1, 214, 0xA, 0x04)]], 4_900, 5_700);
        assert!((slid / full - 44.0 / 64.0).abs() < 0.03, "{slid}");
        // EC2: silent from tick 2 (1,920 samples).
        let cut = level(vec![vec![n(1, 214, 0xE, 0xC2)]], 2_000, 5_000);
        assert!(cut < 1e-4, "{cut}");
        // A sample's own volume (sample 2: 32) is used when the note names it.
        let two = level(vec![vec![n(2, 214, 0, 0)]], 10, 200);
        assert!(two > 0.0 && two < full, "{two}");
    }

    // REQ: ENG-10
    #[test]
    fn pitch_effects_slide_arpeggiate_and_vibrate() {
        let f_at =
            |rows: Vec<Vec<Note>>, from: usize, to: usize| freq(&render(&module(4, &[rows], &[0]), 800).0[from..to]);
        let base = PAULA_HZ / 214.0 / 32.0;
        // 1xx: period down 4 per tick for 5 ticks → 194 by the row's end; next row holds it.
        let up = f_at(vec![vec![n(1, 214, 1, 4)], vec![]], 6_000, 11_000);
        assert!((up / (PAULA_HZ / 194.0 / 32.0) - 1.0).abs() < 0.01, "{up}");
        // 3xx: tone portamento from C-3 to C-2 (428) at 64 a tick: there after 4 ticks.
        let rows = vec![vec![n(1, 214, 0, 0)], vec![n(0, 428, 3, 64)], vec![]];
        let down = f_at(rows, 12_000, 17_000);
        assert!((down / (base / 2.0) - 1.0).abs() < 0.01, "{down}");
        // 047: arpeggio root, +4, +7 each tick: tick 1 plays 4 semitones up.
        let (l, _) = render(&module(4, &[vec![vec![n(1, 214, 0, 0x47)]]], &[0]), 200);
        let t1 = freq(&l[1_000..1_900]);
        assert!((t1 / (base * 2f32.powf(4.0 / 12.0)) - 1.0).abs() < 0.02, "{t1}");
        let t2 = freq(&l[1_970..2_860]);
        assert!((t2 / (base * 2f32.powf(7.0 / 12.0)) - 1.0).abs() < 0.02, "{t2}");
        // 4xy: vibrato moves the pitch both ways around the note (the note on the first row only: a new note
        // restarts the vibrato, as in ProTracker).
        let mut rows = vec![vec![n(0, 0, 4, 0x8F)]; 8];
        rows[0] = vec![n(1, 214, 4, 0x8F)];
        let (l, _) = render(&module(4, &[rows], &[0]), 1_500);
        let fs: Vec<f32> = (0..20)
            .map(|k| freq(&l[5_000 + k * 960..5_000 + k * 960 + 900]))
            .collect();
        let (lo, hi) = fs.iter().fold((f32::MAX, 0f32), |(a, b), &f| (a.min(f), b.max(f)));
        assert!(lo < base * 0.98 && hi > base * 1.02, "{lo}..{hi}");
    }

    // REQ: ENG-10
    #[test]
    fn one_shots_stop_offsets_skip_and_delays_wait() {
        // Sample 2 (64 bytes, no loop) at C-3: over in 64 / 16,574 s ≈ 3.9 ms (185 samples).
        let (l, _) = render(&module(4, &[vec![vec![n(2, 214, 0, 0)]]], &[0]), 100);
        assert!(l[10..150].iter().any(|v| v.abs() > 0.01));
        assert!(l[300..3_000].iter().all(|v| *v == 0.0), "stopped");
        // ED3: the note starts on tick 3 (2,880 samples).
        let (l, _) = render(&module(4, &[vec![vec![n(1, 214, 0xE, 0xD3)]]], &[0]), 200);
        let first = l.iter().position(|v| v.abs() > 0.01).unwrap();
        assert!((2_880..2_880 + 40).contains(&first), "{first}");
        // E92: retrigger every 2 ticks: the one-shot sounds again at tick 2.
        let (l, _) = render(&module(4, &[vec![vec![n(2, 214, 0xE, 0x92)]]], &[0]), 200);
        assert!(l[1_930..2_100].iter().any(|v| v.abs() > 0.01), "retriggered");
        // 9xx: an offset past the sample's end is silence (64 bytes, offset 256).
        let (l, _) = render(&module(4, &[vec![vec![n(2, 214, 9, 1)]]], &[0]), 50);
        assert!(l.iter().all(|v| *v == 0.0));
    }

    // REQ: ENG-10
    #[test]
    fn modules_parse_by_signature_and_broken_ones_do_not_panic() {
        let data = module(8, &[vec![vec![n(1, 214, 0, 0)]]], &[0]);
        assert_eq!(Module::parse(&data).unwrap().channels, 8);
        let data = module(6, &[vec![]], &[0]);
        assert_eq!(Module::parse(&data).unwrap().channels, 6);
        assert_eq!(Module::parse(&[0u8; 1000]).err(), Some(ModError::NotAModule));
        let mut bad = module(4, &[vec![]], &[0]);
        bad[1080..1084].copy_from_slice(b"????");
        assert_eq!(Module::parse(&bad).err(), Some(ModError::NotAModule));
        // Truncated anywhere after the header: plays without a panic.
        let data = module(4, &[vec![vec![n(1, 214, 0, 0)], vec![n(2, 300, 9, 1)]]], &[0, 0]);
        for cut in (1084..data.len()).step_by(97) {
            let mut p = ModPlayer::new(Module::parse(&data[..cut]).unwrap());
            for _ in 0..50 {
                let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
                p.render(&mut a, &mut b);
                assert!(a.iter().chain(b.iter()).all(|v| v.is_finite()));
            }
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! AAC's spectral band replication ("HE-AAC"; REQ ENG-12), from ISO/IEC 14496-3, 4.6.18. The core sound has half the
//! sample rate; its upper bands are copied up into the missing octave and shaped to the loudness the stream gives.
//!
//! Everything happens in a filter bank: 32 bands in (a slot for every 32 samples), 64 out. A packet is 32 slots.

use super::Kernels;
use super::aac::FRAME;
use super::aac_tables::{Book, symbol};
use super::fft::{C, cos_sin, cosine_4, half_steps, roots};
use super::sbr_tables::*;
use crate::flac::Bits;

/// Slots in a packet, and those kept from the one before.
const SLOTS: usize = 32;
const BEFORE: usize = 8;
/// Slots an envelope may reach past its packet.
const PAST: usize = 6;
/// Envelopes in a packet; bands of an envelope, and of noise.
const ENVELOPES: usize = 8;
const BANDS: usize = 49;
const NOISES: usize = 5;

/// An element of a table, or nought.
#[inline(always)]
fn at<T: Copy + Default>(t: &[T], i: usize) -> T {
    t.get(i).copied().unwrap_or_default()
}

/// To the nearest whole number.
fn round(x: f32) -> usize {
    (x + 0.5) as usize
}

/// How the replicated part is laid out, as the stream's header says.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Header {
    start: u8,
    stop: u8,
    from: u8,
    scale: u8,
    alter: bool,
    noise: u8,
    /// What can change without a new start.
    coarse: bool,
    limit_bands: u8,
    limit: u8,
    single: bool,
    sudden: bool,
}

impl Header {
    fn read(b: &mut Bits<'_>) -> Header {
        let coarse = b.take(1) == 1;
        let (start, stop, from) = (b.take(4) as u8, b.take(4) as u8, b.take(3) as u8);
        b.at += 2;
        let (more, limits) = (b.take(1) == 1, b.take(1) == 1);
        let mut h = Header {
            start,
            stop,
            from,
            scale: 2,
            alter: true,
            noise: 2,
            coarse,
            limit_bands: 2,
            limit: 2,
            single: true,
            sudden: true,
        };
        if more {
            (h.scale, h.alter, h.noise) = (b.take(2) as u8, b.take(1) == 1, b.take(2) as u8);
        }
        if limits {
            (h.limit_bands, h.limit) = (b.take(2) as u8, b.take(2) as u8);
            (h.single, h.sudden) = (b.take(1) == 1, b.take(1) == 1);
        }
        h
    }

    fn same_bands(&self, o: &Header) -> bool {
        (self.start, self.stop, self.from, self.scale, self.alter, self.noise)
            == (o.start, o.stop, o.from, o.scale, o.alter, o.noise)
    }
}

/// The bands' edges.
struct Layout {
    /// The envelopes' bands, fine and coarse, and the noise's.
    high: [u8; BANDS],
    highs: usize,
    low: [u8; BANDS],
    lows: usize,
    noise: [u8; NOISES + 1],
    noises: usize,
    /// The copies: the first band copied, and how many.
    patches: [(u8, u8); 6],
    patch_count: usize,
    limits: [u8; 40],
    limit_count: usize,
    /// The first replicated band, and how many there are.
    first: usize,
    count: usize,
    /// The first band of the main table.
    base: usize,
}

impl Layout {
    const NONE: Layout = Layout {
        high: [0; BANDS],
        highs: 0,
        low: [0; BANDS],
        lows: 0,
        noise: [0; NOISES + 1],
        noises: 0,
        patches: [(0, 0); 6],
        patch_count: 0,
        limits: [0; 40],
        limit_count: 0,
        first: 32,
        count: 0,
        base: 0,
    };

    /// `rate`: of the sound that comes out.
    fn new(h: &Header, rate: u32) -> Option<Layout> {
        let hz = rate as f32;
        let (least, most) = match rate {
            0..32_000 => (3000.0, 6000.0),
            32_000..64_000 => (4000.0, 8000.0),
            _ => (5000.0, 10_000.0),
        };
        let row = match rate {
            0..=16_000 => 0,
            16_001..=22_050 => 1,
            22_051..=24_000 => 2,
            24_001..=32_000 => 3,
            32_001..=64_000 => 4,
            _ => 5,
        };
        let offset = STARTS.get(row)?.get(usize::from(h.start))?;
        let base = usize::try_from(round(least * 128.0 / hz) as i32 + i32::from(*offset)).ok()?;
        let top = match h.stop {
            14 => 2 * base,
            15 => 3 * base,
            n => {
                let low = round(most * 128.0 / hz);
                let mut steps = [0u8; 13];
                widths(low, 64, &mut steps);
                low + steps
                    .iter()
                    .take(usize::from(n))
                    .map(|&s| usize::from(s))
                    .sum::<usize>()
            }
        }
        .min(64);
        let widest = match rate {
            0..=32_000 => 48,
            32_001..=44_100 => 35,
            _ => 32,
        };
        if base == 0 || top <= base || top - base > widest {
            return None;
        }
        let mut master = [0u8; 64];
        let bands = master_table(h, base, top, &mut master)?;
        let master = master.get(..=bands)?;

        let mut l = Layout { base, ..Layout::NONE };
        let high = master.get(usize::from(h.from)..).filter(|t| t.len() >= 2)?;
        l.highs = high.len() - 1;
        l.high.get_mut(..high.len())?.copy_from_slice(high);
        l.first = usize::from(*high.first()?);
        l.count = usize::from(*high.last()?) - l.first;
        if l.first > 32 {
            return None;
        }
        let odd = l.highs & 1;
        l.lows = l.highs / 2 + odd;
        for (k, v) in l.low.iter_mut().enumerate().take(l.lows + 1) {
            *v = at(&l.high, if k == 0 { 0 } else { 2 * k - odd });
        }
        let octaves = libm::log2f(top as f32 / l.first as f32);
        l.noises = round(f32::from(h.noise) * octaves).clamp(1, NOISES);
        let mut i = 0;
        for k in 0..=l.noises {
            if k > 0 {
                i += (l.lows - i) / (l.noises + 1 - k);
            }
            *l.noise.get_mut(k)? = at(&l.low, i);
        }
        l.patch(master, rate)?;
        l.limiter(h.limit_bands);
        Some(l)
    }

    /// Which bands are copied where.
    fn patch(&mut self, master: &[u8], rate: u32) -> Option<()> {
        let bands = master.len() - 1;
        let end = self.first + self.count;
        let goal = round(2_048_000.0 / rate as f32);
        let mut k = if goal < end {
            master.iter().position(|&m| usize::from(m) >= goal)?
        } else {
            bands
        };
        let (mut from, mut to) = (self.base, self.first);
        loop {
            let mut j = k + 1;
            let (mut top, mut odd);
            loop {
                j = j.checked_sub(1)?;
                top = usize::from(at(master, j));
                odd = (top + self.base) & 1;
                if top + 1 + odd <= self.base + from {
                    break;
                }
            }
            let n = top.saturating_sub(to);
            if n > 0 {
                let start = self.base.checked_sub(odd + n)?;
                *self.patches.get_mut(self.patch_count)? = (start as u8, n as u8);
                self.patch_count += 1;
                (to, from) = (top, top);
            } else {
                // (Nothing more fits: a damaged header.)
                if from == self.first {
                    return None;
                }
                from = self.first;
            }
            if usize::from(at(master, k)) < top + 3 {
                k = bands;
            }
            if top == end {
                break;
            }
        }
        if self.patch_count > 1 && at(&self.patches, self.patch_count - 1).1 < 3 {
            self.patch_count -= 1;
        }
        Some(())
    }

    /// The bands within which no part may be turned up much more than the rest.
    fn limiter(&mut self, kind: u8) {
        let end = (self.first + self.count) as u8;
        let t = &mut self.limits;
        (t[0], t[1]) = (self.first as u8, end);
        self.limit_count = 1;
        let Some(per_octave) = [1.2, 2.0, 3.0_f32].get(usize::from(kind).wrapping_sub(1)) else {
            return;
        };
        let mut edges = [0u8; 7];
        let mut sum = self.first as u8;
        for (e, p) in edges
            .iter_mut()
            .zip([0].into_iter().chain(self.patches.iter().map(|p| p.1)))
        {
            sum += p;
            *e = sum;
        }
        let edges = edges.get(..=self.patch_count).unwrap_or(&[]);
        let inner = edges.get(1..self.patch_count).unwrap_or(&[]);
        let mut n = 0;
        for &v in self.low.iter().take(self.lows + 1).chain(inner) {
            if let Some(t) = t.get_mut(n) {
                *t = v;
                n += 1;
            }
        }
        sort(t.get_mut(..n).unwrap_or(&mut []));
        let mut k = 1;
        while k < n {
            let (a, b) = (at(t, k - 1), at(t, k));
            if libm::log2f(f32::from(b) / f32::from(a)) * per_octave >= 0.49 {
                k += 1;
                continue;
            }
            let out = if a == b || !edges.contains(&b) {
                k
            } else if !edges.contains(&a) {
                k - 1
            } else {
                k += 1;
                continue;
            };
            t.copy_within(out + 1..n, out);
            n -= 1;
        }
        self.limit_count = n - 1;
    }

    fn bands(&self, fine: bool) -> &[u8] {
        let (t, n) = if fine {
            (&self.high, self.highs)
        } else {
            (&self.low, self.lows)
        };
        t.get(..=n).unwrap_or(&[])
    }
}

/// Into rising order. (The library's sort is 3 KB of code, in the SRAM.)
fn sort(t: &mut [u8]) {
    for i in 1..t.len() {
        for j in (1..=i).rev() {
            if at(t, j - 1) > at(t, j) {
                t.swap(j - 1, j);
            }
        }
    }
}

/// Divides `from..to` into bands of equal ratio, their widths in rising order.
fn widths(from: usize, to: usize, out: &mut [u8]) {
    let n = out.len() as f32;
    let ratio = to as f32 / from as f32;
    let edge = |k: usize| round(from as f32 * libm::powf(ratio, k as f32 / n));
    for (k, w) in out.iter_mut().enumerate() {
        *w = edge(k + 1).saturating_sub(edge(k)) as u8;
    }
    sort(out);
}

/// The table all bands come from: its bands, one fewer than its edges.
fn master_table(h: &Header, base: usize, top: usize, out: &mut [u8; 64]) -> Option<usize> {
    let mut steps = [0u8; 63];
    let n = if h.scale == 0 {
        let step = 1 + usize::from(h.alter);
        let n = if h.alter {
            2 * ((top - base + 2) / 4)
        } else {
            (top - base) / 2 * 2
        };
        let steps = steps.get_mut(..n)?;
        steps.fill(step as u8);
        // What is left over or too much goes to the last or comes off the first.
        let mut left = (top - base) as i32 - (n * step) as i32;
        if left < 0 {
            for s in steps.iter_mut() {
                if left < 0 {
                    *s -= 1;
                    left += 1;
                }
            }
        } else {
            for s in steps.iter_mut().rev() {
                if left > 0 {
                    *s += 1;
                    left -= 1;
                }
            }
        }
        n
    } else {
        let per_octave = [12.0, 10.0, 8.0_f32].get(usize::from(h.scale) - 1)?;
        let two = top as f32 / base as f32 > 2.2449;
        let middle = if two { 2 * base } else { top };
        let count = |from: usize, to: usize, warp: f32| {
            2 * round(per_octave * libm::log2f(to as f32 / from as f32) / (2.0 * warp))
        };
        let n = count(base, middle, 1.0);
        widths(base, middle, steps.get_mut(..n).filter(|s| !s.is_empty())?);
        if two {
            let more = count(middle, top, if h.alter { 1.3 } else { 1.0 });
            let (low, high) = steps.split_at_mut(n);
            let high = high.get_mut(..more).filter(|s| !s.is_empty())?;
            widths(middle, top, high);
            let (widest, narrow) = (low.last()?, *high.first()?);
            if narrow < *widest {
                let last = high.last_mut()?;
                let change = (widest - narrow).min((*last - narrow) / 2);
                *last -= change;
                *high.first_mut()? += change;
                sort(high);
            }
            n + more
        } else {
            n
        }
    };
    let mut sum = base;
    *out.first_mut()? = base as u8;
    for (o, &s) in out.get_mut(1..=n)?.iter_mut().zip(&steps) {
        if s == 0 {
            return None;
        }
        sum += usize::from(s);
        *o = sum as u8;
    }
    (n > 0).then_some(n)
}

/// When a packet's envelopes start and end, in pairs of slots.
#[derive(Clone, Copy)]
struct Grid {
    count: usize,
    edges: [u8; ENVELOPES + 1],
    fine: [bool; ENVELOPES],
    noises: usize,
    noise_edges: [u8; 3],
    /// The envelope a sudden sound starts with.
    sudden: Option<usize>,
    coarse: bool,
}

impl Grid {
    const NONE: Grid = Grid {
        count: 1,
        edges: [0; ENVELOPES + 1],
        fine: [false; ENVELOPES],
        noises: 1,
        noise_edges: [0; 3],
        sudden: None,
        coarse: false,
    };

    fn read(b: &mut Bits<'_>, coarse: bool) -> Option<Grid> {
        let mut g = Grid { coarse, ..Grid::NONE };
        let kind = b.take(2);
        let mut pointer = 0;
        if kind == 0 {
            g.count = 1 << b.take(2);
            if g.count == 1 {
                g.coarse = false;
            }
            let fine = b.take(1) == 1;
            g.fine = [fine; ENVELOPES];
            for (i, e) in g.edges.iter_mut().enumerate().take(g.count + 1) {
                *e = (16 * i / g.count) as u8;
            }
        } else {
            // 1: the end may move; 2: the start; 3: both.
            let start = if kind & 2 != 0 { b.take(2) as u8 } else { 0 };
            let end = 16 + if kind & 1 != 0 { b.take(2) as u8 } else { 0 };
            let after = if kind & 2 != 0 { b.take(2) as usize } else { 0 };
            let before = if kind & 1 != 0 { b.take(2) as usize } else { 0 };
            g.count = after + before + 1;
            g.edges[0] = start;
            let mut e = start;
            for i in 1..=after {
                e += 2 * b.take(2) as u8 + 2;
                *g.edges.get_mut(i)? = e;
            }
            let mut e = end;
            *g.edges.get_mut(g.count)? = e;
            for i in 1..=before {
                e = e.checked_sub(2 * b.take(2) as u8 + 2)?;
                *g.edges.get_mut(g.count - i)? = e;
            }
            pointer = b.take(usize::BITS - g.count.leading_zeros()) as usize;
            let fine = g.fine.get_mut(..g.count)?;
            if kind == 1 {
                fine.iter_mut().rev().for_each(|f| *f = b.take(1) == 1);
            } else {
                fine.iter_mut().for_each(|f| *f = b.take(1) == 1);
            }
        }
        let n = g.count;
        if pointer > n + 1 || !g.edges.get(..=n)?.is_sorted_by(|a, b| a < b) {
            return None;
        }
        g.sudden = match kind {
            2 if pointer > 1 => Some(pointer - 1),
            1 | 3 if pointer > 0 => Some(n + 1 - pointer),
            _ => None,
        };
        let middle = match (kind, pointer) {
            (0, _) => n / 2,
            (2, 0) => 1,
            (2, 1) => n - 1,
            (2, p) => p - 1,
            (_, 0 | 1) => n - 1,
            (_, p) => n + 1 - p,
        };
        g.noises = if n > 1 { 2 } else { 1 };
        g.noise_edges = if n > 1 {
            [g.edges[0], at(&g.edges, middle), at(&g.edges, n)]
        } else {
            [g.edges[0], g.edges[1], 0]
        };
        Some(g)
    }
}

/// A channel.
struct Channel {
    grid: Grid,
    /// The loudness of each band of each envelope: as coded (the last packet's last one kept), and as energy.
    coded: [u8; BANDS],
    coded_fine: bool,
    energy: [[f32; BANDS]; ENVELOPES],
    noise_coded: [u8; NOISES],
    noise: [[f32; NOISES]; 2],
    /// How the copies' tones are flattened.
    flatten: [u8; NOISES],
    flat: [f32; NOISES],
    tones: [bool; BANDS],
    tones_before: [bool; 64],
    /// The last packet's end, and whether a sudden sound started right there.
    end: usize,
    sudden_at_end: bool,
    gains: [[[f32; 2]; 64]; 4],
    gain_at: usize,
    gains_known: bool,
    random: u32,
    turn: usize,
    /// The filter banks' memories.
    input: [[f32; 32]; 10],
    input_at: usize,
    output: [[f32; 128]; 10],
    output_at: usize,
    low: [[C; 32]; BEFORE + SLOTS],
    late: [[C; 64]; PAST],
}

impl Channel {
    const fn new() -> Self {
        Channel {
            grid: Grid::NONE,
            coded: [0; BANDS],
            coded_fine: false,
            energy: [[0.0; BANDS]; ENVELOPES],
            noise_coded: [0; NOISES],
            noise: [[0.0; NOISES]; 2],
            flatten: [0; NOISES],
            flat: [0.0; NOISES],
            tones: [false; BANDS],
            tones_before: [false; 64],
            end: 0,
            sudden_at_end: false,
            gains: [[[0.0; 2]; 64]; 4],
            gain_at: 0,
            gains_known: false,
            random: 1,
            turn: 0,
            input: [[0.0; 32]; 10],
            input_at: 0,
            output: [[0.0; 128]; 10],
            output_at: 0,
            low: [[[0.0; 2]; 32]; BEFORE + SLOTS],
            late: [[[0.0; 2]; 64]; PAST],
        }
    }

    /// A new layout: what was kept is of no use.
    fn restart(&mut self) {
        self.coded = [0; BANDS];
        self.noise_coded = [0; NOISES];
        self.flat = [0.0; NOISES];
        self.flatten = [0; NOISES];
        self.tones = [false; BANDS];
        self.tones_before = [false; 64];
        self.sudden_at_end = false;
        self.gains_known = false;
    }

    /// `side`: the pair's second channel, coded as a balance. The numbers stay as coded in `energy` and `noise`.
    fn read_energy(&mut self, b: &mut Bits<'_>, l: &Layout, over_time: u32, side: bool) -> Option<()> {
        let coarse = self.grid.coarse;
        let (time, freq, bits): (&Book, &Book, u32) = match (side, coarse) {
            (false, false) => (&TIME_FINE, &FREQ_FINE, 7),
            (false, true) => (&TIME, &FREQ, 6),
            (true, false) => (&TIME_FINE_SIDE, &FREQ_FINE_SIDE, 6),
            (true, true) => (&TIME_SIDE, &FREQ_SIDE, 5),
        };
        let step = 1 + i32::from(side);
        let middle = |book: &Book| book.words.len() as i32 / 2;
        for e in 0..self.grid.count {
            let fine = at(&self.grid.fine, e);
            let (bands, before) = (l.bands(fine), l.bands(self.coded_fine));
            let old = self.coded;
            let mut last = 0;
            for k in 0..bands.len().saturating_sub(1) {
                let v = if over_time >> e & 1 == 1 {
                    // The band of the envelope before that this one starts in.
                    let from = at(bands, k);
                    let i = if fine == self.coded_fine {
                        k
                    } else {
                        before.iter().rposition(|&b| b <= from)?
                    };
                    i32::from(at(&old, i)) + step * (symbol(b, time) as i32 - middle(time))
                } else if k == 0 {
                    step * b.take(bits) as i32
                } else {
                    last + step * (symbol(b, freq) as i32 - middle(freq))
                };
                last = v;
                // (A damaged packet.)
                let v = u8::try_from(v).ok().filter(|&v| v <= if coarse { 63 } else { 127 })?;
                *self.coded.get_mut(k)? = v;
                *self.energy.get_mut(e)?.get_mut(k)? = f32::from(v);
            }
            self.coded_fine = fine;
        }
        (!b.over()).then_some(())
    }

    fn read_noise(&mut self, b: &mut Bits<'_>, l: &Layout, over_time: u32, side: bool) -> Option<()> {
        let (time, freq): (&Book, &Book) = if side {
            (&TIME_NOISE_SIDE, &FREQ_SIDE)
        } else {
            (&TIME_NOISE, &FREQ)
        };
        let step = 1 + i32::from(side);
        let middle = |book: &Book| book.words.len() as i32 / 2;
        for e in 0..self.grid.noises {
            let mut last = 0;
            for k in 0..l.noises {
                let v = if over_time >> e & 1 == 1 {
                    i32::from(at(&self.noise_coded, k)) + step * (symbol(b, time) as i32 - middle(time))
                } else if k == 0 {
                    step * b.take(5) as i32
                } else {
                    last + step * (symbol(b, freq) as i32 - middle(freq))
                };
                last = v;
                let v = u8::try_from(v).ok().filter(|&v| v <= 60)?;
                *self.noise_coded.get_mut(k)? = v;
                *self.noise.get_mut(e)?.get_mut(k)? = f32::from(v);
            }
        }
        (!b.over()).then_some(())
    }

    fn read_tones(&mut self, b: &mut Bits<'_>, l: &Layout) {
        self.tones = [false; BANDS];
        if b.take(1) == 1 {
            self.tones.iter_mut().take(l.highs).for_each(|t| *t = b.take(1) == 1);
        }
    }

    /// The time differences' flags: the envelopes' and the noise's.
    fn read_over_time(&self, b: &mut Bits<'_>) -> [u32; 2] {
        [self.grid.count, self.grid.noises].map(|n| (0..n).fold(0, |f, i| f | b.take(1) << i))
    }

    fn read_flatten(&mut self, b: &mut Bits<'_>, l: &Layout) {
        for f in self.flatten.iter_mut().take(l.noises) {
            // What it was stays in the upper half, for the step from one to the other.
            *f = *f << 4 | b.take(2) as u8;
        }
    }

    /// The coded loudness as energy.
    fn scale(&mut self) {
        let a = if self.grid.coarse { 1.0 } else { 0.5 };
        for e in self.energy.iter_mut().take(self.grid.count).flatten() {
            *e = 64.0 * power(*e * a);
        }
        for n in self.noise.iter_mut().take(self.grid.noises).flatten() {
            *n = power(6.0 - *n);
        }
    }
}

/// 2^x.
fn power(x: f32) -> f32 {
    crate::dsp::fastmath::exp2(x)
}

/// A pair coded as loudness and balance, to two channels.
fn unpair(a: &mut Channel, b: &mut Channel) {
    let split = |x: &mut f32, y: &mut f32, sum: f32, balance: f32| {
        (*x, *y) = (sum / (1.0 + power(-balance)), sum / (1.0 + power(balance)));
    };
    let step = if a.grid.coarse { 1.0 } else { 0.5 };
    for (x, y) in (a.energy.iter_mut().zip(&mut b.energy)).take(a.grid.count) {
        for (x, y) in x.iter_mut().zip(y) {
            let balance = *y * step - 12.0;
            split(x, y, 64.0 * power(*x * step + 1.0), balance);
        }
    }
    for (x, y) in a.noise.iter_mut().zip(&mut b.noise).take(a.grid.noises) {
        for (x, y) in x.iter_mut().zip(y) {
            let balance = *y - 12.0;
            split(x, y, power(7.0 - *x), balance);
        }
    }
}

/// The filter banks' tables: their cosine transforms' (of 32 and 64 values), and the turn after the bank in.
#[derive(Clone, Copy)]
struct Turns {
    roots: [C; 32],
    steps_in: [C; 16],
    steps_out: [C; 32],
    phase_in: [C; 32],
}

/// What the replicated bands of a channel's packet are made of. They are worked out slot by slot where they are used
/// ([`Plan::slot`]), not kept: on the board going through them four times in the PSRAM took longer than the sums.
struct Plan {
    /// Each band's copied band, and the weights of its two slots before (what flattens tones).
    from: [u8; 64],
    weights: [[C; 2]; 64],
    /// What each envelope's copies are as they are, before they are turned up.
    heard: [[f32; 64]; ENVELOPES],
    levels: [[Level; 64]; ENVELOPES],
    /// Envelopes that start with a sudden sound, and those whose gains glide.
    sudden: [bool; ENVELOPES],
    smooth: [bool; ENVELOPES],
    /// The replicated bands.
    first: usize,
    count: usize,
}

/// What a band is turned up by, the noise and the tone added to it.
#[derive(Clone, Copy, Default)]
struct Level {
    gain: f32,
    noise: f32,
    tone: f32,
}

impl Plan {
    const NONE: Plan = Plan {
        from: [0; 64],
        weights: [[[0.0; 2]; 2]; 64],
        heard: [[0.0; 64]; ENVELOPES],
        levels: [[Level {
            gain: 0.0,
            noise: 0.0,
            tone: 0.0,
        }; 64]; ENVELOPES],
        sudden: [false; ENVELOPES],
        smooth: [false; ENVELOPES],
        first: 0,
        count: 0,
    };

    /// The replicated bands of slot `slot`, to be asked for once each, in order: `put` gets a band and its value.
    #[inline(never)]
    fn slot(&self, ch: &mut Channel, slot: usize, put: &mut dyn FnMut(&[C; 64])) {
        /// The weights of this slot's gain and the four before.
        const SMOOTH: [f32; 5] = [0.333_333_34, 0.301_502_84, 0.218_169_5, 0.115_163_83, 0.031_830_5];
        let mut x = [[0.0_f32; 2]; 64];
        let edges = &ch.grid.edges;
        let within = |e: usize| 2 * usize::from(at(edges, e)) <= slot && slot < 2 * usize::from(at(edges, e + 1));
        if let Some(e) = (0..ch.grid.count.min(ENVELOPES)).find(|&e| within(e))
            && let (Some(levels), Some([two, one, now])) = (
                self.levels.get(e),
                ch.low.get(slot..slot + 3).and_then(|l| l.first_chunk::<3>()),
            )
        {
            let (sudden, smooth) = (at(&self.sudden, e), at(&self.smooth, e));
            // Where the tone is in its turn of four slots.
            let (tone_re, tone_im) = at(&[(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0_f32)], ch.turn & 3);
            let sources = self.from.iter().zip(&self.weights);
            for (k, ((x, g), (p, [a, b]))) in (x.iter_mut().zip(levels).zip(sources).enumerate())
                .skip(self.first)
                .take(self.count)
            {
                let p = usize::from(*p);
                let (v, v1, v2) = (at2(now, p), mul(*a, at2(one, p)), mul(*b, at2(two, p)));
                let v = [v[0] + v1[0] + v2[0], v[1] + v1[1] + v2[1]];
                let (mut gain, mut noise) = (g.gain, g.noise);
                if smooth {
                    (gain, noise) = (gain * SMOOTH[0], noise * SMOOTH[0]);
                    for (n, w) in SMOOTH.iter().enumerate().skip(1) {
                        let [a, b] = ch.gains[(ch.gain_at + 4 - n) & 3].get(k).copied().unwrap_or([0.0; 2]);
                        gain += a * w;
                        noise += b * w;
                    }
                }
                *x = v.map(|v| v * gain);
                if g.tone > 0.0 {
                    x[0] += g.tone * tone_re;
                    x[1] += if k & 1 == 0 {
                        g.tone * tone_im
                    } else {
                        -g.tone * tone_im
                    };
                } else if !sudden {
                    for v in x.iter_mut() {
                        ch.random = ch.random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *v += noise * (ch.random as i32 as f32 / 2_147_483_648.0);
                    }
                }
                if let Some(r) = ch.gains[ch.gain_at & 3].get_mut(k) {
                    *r = [g.gain, g.noise];
                }
            }
            ch.gain_at = (ch.gain_at + 1) & 3;
            ch.turn = (ch.turn + 1) & 3;
        }
        put(&x);
    }
}

/// The tables, the channels and the buffers.
pub struct Space {
    turns: Turns,
    window: [f32; 640],
    channels: [Channel; 2],
    plan: Plan,
}

impl Space {
    pub const fn new() -> Self {
        Space {
            turns: Turns {
                roots: [[0.0; 2]; 32],
                steps_in: [[0.0; 2]; 16],
                steps_out: [[0.0; 2]; 32],
                phase_in: [[0.0; 2]; 32],
            },
            window: [0.0; 640],
            channels: [const { Channel::new() }; 2],
            plan: Plan::NONE,
        }
    }

    pub fn set_up(&mut self) {
        let t = &mut self.turns;
        roots(&mut t.roots);
        half_steps(&mut t.steps_in);
        half_steps(&mut t.steps_out);
        for (k, t) in t.phase_in.iter_mut().enumerate() {
            // −3(2k + 1)/512 of a turn, twice as loud.
            *t = cos_sin(512 - 3 * (2 * k + 1), 512).map(|v| 2.0 * v);
        }
        for (i, w) in self.window.iter_mut().enumerate() {
            let v = at(&WINDOW, i.min(640 - i));
            *w = if i == 384 || i == 512 { -v } else { v };
        }
        for c in &mut self.channels {
            *c = const { Channel::new() };
        }
    }
}

impl Default for Space {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(always)]
fn mul(a: C, b: C) -> C {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

/// `a` times the conjugate of `b`.
#[inline(always)]
fn mul_conj(a: C, b: C) -> C {
    [a[0] * b[0] + a[1] * b[1], a[1] * b[0] - a[0] * b[1]]
}

pub struct Sbr {
    kernels: Kernels,
    rate: u32,
    header: Option<Header>,
    layout: Layout,
    /// The layout's first band and count in the packet before.
    before: (usize, usize),
    /// This packet has envelopes.
    ready: bool,
    pub seen: bool,
}

impl Sbr {
    /// `rate`: of the sound that comes out.
    pub fn new(rate: u32, kernels: Kernels) -> Self {
        Sbr {
            kernels,
            rate,
            header: None,
            layout: Layout::NONE,
            before: (32, 0),
            ready: false,
            seen: false,
        }
    }

    /// The fine bands' edges and the number of noise bands for two codes of the header.
    #[cfg(test)]
    pub fn bands_of(start: u8, stop: u8, rate: u32) -> Option<(Vec<u8>, usize)> {
        let h = Header {
            start,
            stop,
            from: 0,
            scale: 2,
            alter: true,
            noise: 2,
            coarse: true,
            limit_bands: 2,
            limit: 2,
            single: true,
            sudden: true,
        };
        Layout::new(&h, rate).map(|l| (l.bands(true).to_vec(), l.noises))
    }

    /// Reads a packet's data (after the type of the extension); `pair`: for two channels.
    pub(crate) fn read(&mut self, b: &mut Bits<'_>, checked: bool, pair: bool, s: &mut Space) {
        if checked {
            b.at += 10;
        }
        if b.take(1) == 1 {
            let h = Header::read(b);
            if self
                .header
                .is_none_or(|o| !o.same_bands(&h) || o.limit_bands != h.limit_bands)
            {
                let again = self.header.is_some_and(|o| o.same_bands(&h));
                match Layout::new(&h, self.rate) {
                    Some(l) => self.layout = l,
                    None => {
                        self.header = None;
                        return;
                    }
                }
                if !again {
                    s.channels.iter_mut().for_each(Channel::restart);
                }
            }
            self.header = Some(h);
        }
        let Some(h) = self.header else { return };
        self.ready = self.envelopes(b, &h, pair, s).is_some();
        self.seen |= self.ready;
    }

    fn envelopes(&mut self, b: &mut Bits<'_>, h: &Header, pair: bool, s: &mut Space) -> Option<()> {
        let l = &self.layout;
        let [x, y] = &mut s.channels;
        if b.take(1) == 1 {
            b.at += if pair { 8 } else { 4 };
        }
        if !pair {
            x.grid = Grid::read(b, h.coarse)?;
            let [e, n] = x.read_over_time(b);
            x.read_flatten(b, l);
            x.read_energy(b, l, e, false)?;
            x.read_noise(b, l, n, false)?;
            x.read_tones(b, l);
            x.scale();
        } else if b.take(1) == 1 {
            x.grid = Grid::read(b, h.coarse)?;
            y.grid = x.grid;
            let (tx, ty) = (x.read_over_time(b), y.read_over_time(b));
            x.read_flatten(b, l);
            for (a, b) in x.flatten.iter().zip(&mut y.flatten) {
                *b = *b << 4 | a & 15;
            }
            x.read_energy(b, l, tx[0], false)?;
            x.read_noise(b, l, tx[1], false)?;
            y.read_energy(b, l, ty[0], true)?;
            y.read_noise(b, l, ty[1], true)?;
            x.read_tones(b, l);
            y.read_tones(b, l);
            unpair(x, y);
        } else {
            x.grid = Grid::read(b, h.coarse)?;
            y.grid = Grid::read(b, h.coarse)?;
            let (tx, ty) = (x.read_over_time(b), y.read_over_time(b));
            x.read_flatten(b, l);
            y.read_flatten(b, l);
            x.read_energy(b, l, tx[0], false)?;
            y.read_energy(b, l, ty[0], false)?;
            x.read_noise(b, l, tx[1], false)?;
            y.read_noise(b, l, ty[1], false)?;
            x.read_tones(b, l);
            y.read_tones(b, l);
            x.scale();
            y.scale();
        }
        (!b.over()).then_some(())
    }

    /// Turns the core's packet in `sound[..1024]` (−1..1) into twice as many samples, in place, for each channel.
    pub fn extend(&mut self, sound: &mut [&mut [f32]], s: &mut Space) {
        for (c, sound) in sound.iter_mut().enumerate().take(2) {
            if let Some(out) = sound.first_chunk_mut::<{ 2 * FRAME }>() {
                self.channel(c, out, s);
            }
        }
        self.before = if self.ready {
            (self.layout.first, self.layout.count)
        } else {
            (32, 0)
        };
        self.ready = false;
    }

    fn channel(&mut self, c: usize, out: &mut [f32; 2 * FRAME], s: &mut Space) {
        let (Some(ch), Some(input)) = (s.channels.get_mut(c), out.first_chunk::<FRAME>()) else {
            return;
        };
        ch.low.copy_within(SLOTS.., 0);
        (self.kernels.split)(SplitJob {
            input,
            ch,
            window: &s.window,
            turns: &s.turns,
        });
        let h = self.header.filter(|_| self.ready);
        let begin = match &h {
            Some(h) => {
                copy_up(ch, &self.layout, &mut s.plan);
                adjust(ch, &self.layout, h, &mut s.plan);
                2 * usize::from(ch.grid.edges[0])
            }
            None => 0,
        };
        let now = if h.is_some() {
            (self.layout.first, self.layout.count)
        } else {
            (32, 0)
        };
        let from = Ranges {
            begin: begin.min(ch.end),
            before: self.before,
            now,
        };
        (self.kernels.join)(JoinJob {
            out,
            ch,
            plan: h.is_some().then_some(&s.plan),
            from,
            window: &s.window,
            turns: &s.turns,
        });
        if h.is_some() {
            let end = (2 * usize::from(at(&ch.grid.edges, ch.grid.count))).saturating_sub(SLOTS);
            for slot in 0..end.min(PAST) {
                let mut x = [[0.0; 2]; 64];
                s.plan.slot(ch, SLOTS + slot, &mut |v| x = *v);
                if let Some(late) = ch.late.get_mut(slot) {
                    *late = x;
                }
            }
            ch.end = end;
        } else {
            ch.end = 0;
            ch.gains_known = false;
        }
    }
}

/// Which bands of a packet are copies (the first, how many): in the slots before `begin`, and from there.
struct Ranges {
    begin: usize,
    before: (usize, usize),
    now: (usize, usize),
}

/// Adds `x` times `window` to `sum`. (One copy for both banks: their code has to fit in the firmware's overlay.)
#[inline(never)]
fn add_windowed(sum: &mut [f32], x: &[f32], window: &[f32]) {
    for ((s, x), w) in sum.iter_mut().zip(x).zip(window) {
        *s += x * w;
    }
}

/// What [`split`] works on.
pub struct SplitJob<'a> {
    input: &'a [f32; FRAME],
    ch: &'a mut Channel,
    window: &'a [f32; 640],
    turns: &'a Turns,
}

/// What [`join`] works on.
pub struct JoinJob<'a> {
    out: &'a mut [f32; 2 * FRAME],
    ch: &'a mut Channel,
    plan: Option<&'a Plan>,
    from: Ranges,
    window: &'a [f32; 640],
    turns: &'a Turns,
}

/// Each 32 samples into 32 bands (`ch.low`, from slot `BEFORE`).
///
/// This and [`join`] work on copies of their memories and tables on the stack: on the board the space is in the PSRAM,
/// and every slot goes through all of them.
#[inline(never)]
pub fn split(job: SplitJob<'_>) {
    let SplitJob {
        input,
        ch,
        window,
        turns,
    } = job;
    // (It uses every other value of the window.)
    let window: [[f32; 32]; 10] = core::array::from_fn(|i| core::array::from_fn(|k| at(window, 64 * i + 2 * k)));
    let (turns, mut past) = (*turns, ch.input);
    let mut buf = [[0.0_f32; 2]; 16];
    for (x, low) in input.as_chunks::<32>().0.iter().zip(ch.low.iter_mut().skip(BEFORE)) {
        // The newest block is the first, its samples newest first.
        ch.input_at = (ch.input_at + 9) % 10;
        if let Some(block) = past.get_mut(ch.input_at) {
            for (b, x) in block.iter_mut().zip(x.iter().rev()) {
                *b = x * 32_768.0;
            }
        }
        let mut u = [[0.0_f32; 32]; 2];
        for (i, w) in window.iter().enumerate() {
            let (Some(block), Some(u)) = (past.get((ch.input_at + i) % 10), u.get_mut(i & 1)) else {
                continue;
            };
            add_windowed(u, block, w);
        }
        // Σ u[n]·e^(πi/32·(k + ½)(n + ½)) over 64 values: their halves' difference by a cosine transform, their sum by
        // a sine transform (a cosine transform of the values backwards, every other result negated).
        let [a, b] = &u;
        let (mut re, mut im) = ([0.0_f32; 32], [0.0_f32; 32]);
        for ((a, b), (re, im)) in a.iter().zip(b.iter().rev()).zip(re.iter_mut().zip(im.iter_mut().rev())) {
            (*re, *im) = (a - b, a + b);
        }
        cosine_4(&mut re, &mut buf, &turns.steps_in, &turns.roots);
        cosine_4(&mut im, &mut buf, &turns.steps_in, &turns.roots);
        for (k, ((o, p), (re, im))) in low.iter_mut().zip(&turns.phase_in).zip(re.iter().zip(&im)).enumerate() {
            *o = mul([*re, if k & 1 == 0 { *im } else { -im }], *p);
        }
    }
    ch.input = past;
}

/// The bands of each slot, 64 at most, into 64 samples.
#[inline(never)]
pub fn join(job: JoinJob<'_>) {
    let JoinJob {
        out,
        ch,
        plan,
        from,
        window,
        turns,
    } = job;
    let (window, turns, mut past) = (*window, *turns, ch.output);
    let mut buf = [[0.0_f32; 2]; 32];
    for (slot, out) in out.as_chunks_mut::<64>().0.iter_mut().enumerate() {
        let late = slot < from.begin;
        let (first, count) = if late { from.before } else { from.now };
        // The real parts, and the imaginary ones backwards.
        let (mut re, mut im) = ([0.0_f32; 64], [0.0_f32; 64]);
        let low = ch.low.get(slot + 2).map_or(&[][..], |l| l);
        for ((re, im), x) in re.iter_mut().zip(im.iter_mut().rev()).zip(low).take(first) {
            [*re, *im] = *x;
        }
        let mut put = |x: &[C; 64]| {
            for ((re, im), x) in (re.iter_mut().zip(im.iter_mut().rev()).zip(x)).skip(first).take(count) {
                [*re, *im] = *x;
            }
        };
        if late {
            ch.late.get(slot).map(&mut put);
        } else if let Some(plan) = plan {
            plan.slot(ch, slot, &mut put);
        }
        // −Σ Re(x[k]·e^(πi/64·(k + ½)(n + ½))) over 64 bands, for 128 values: the second 64 are the first's cosine
        // part negated, backwards. The sine transform is a cosine transform backwards, as in `split`.
        cosine_4(&mut re, &mut buf, &turns.steps_out, &turns.roots);
        cosine_4(&mut im, &mut buf, &turns.steps_out, &turns.roots);
        ch.output_at = (ch.output_at + 9) % 10;
        if let Some(block) = past.get_mut(ch.output_at) {
            let (a, b) = block.split_at_mut(64);
            for (n, ((a, b), (c, s))) in (a.iter_mut().zip(b.iter_mut().rev()).zip(re.iter().zip(&im))).enumerate() {
                let s = if n & 1 == 0 { *s } else { -s };
                // 64 bands make the sum 64 times too big; and 16-bit samples to −1..1.
                const SCALE: f32 = 1.0 / (64.0 * 32_768.0);
                (*a, *b) = ((s - c) * SCALE, (s + c) * SCALE);
            }
        }
        let mut sum = [0.0_f32; 64];
        for (i, w) in window.as_chunks::<64>().0.iter().enumerate() {
            let half = past
                .get((ch.output_at + i) % 10)
                .and_then(|b| b.as_chunks::<64>().0.get(i & 1));
            add_windowed(&mut sum, half.unwrap_or(&[0.0; 64]), w);
        }
        *out = sum;
    }
    ch.output = past;
}

/// Copies the low bands up, their tones flattened as the stream asks.
#[inline(never)]
fn copy_up(ch: &mut Channel, l: &Layout, plan: &mut Plan) {
    for (flat, kind) in ch.flat.iter_mut().zip(&ch.flatten).take(l.noises) {
        let new = match (kind & 3, kind >> 4 & 3) {
            (0, 1) | (1, 0) => 0.6,
            (0, _) => 0.0,
            (1, _) => 0.75,
            (2, _) => 0.9,
            _ => 0.98_f32,
        };
        let v = if new < *flat {
            0.75 * new + 0.25 * *flat
        } else {
            0.90625 * new + 0.09375 * *flat
        };
        *flat = if v < 0.015_625 { 0.0 } else { v.min(0.996_093_75) };
    }
    (plan.first, plan.count) = (l.first, l.count);
    let mut to = l.first;
    for &(start, n) in l.patches.iter().take(l.patch_count) {
        for p in usize::from(start)..usize::from(start + n) {
            let noise = l.noise.iter().take(l.noises + 1).rposition(|&b| usize::from(b) <= to);
            let flat = at(&ch.flat, noise.unwrap_or(0).min(l.noises - 1));
            // The band's slots, gathered once: they are far apart, in slow memory.
            let low: [C; BEFORE + SLOTS] = core::array::from_fn(|s| ch.low.get(s).map_or([0.0; 2], |s| at2(s, p)));
            let [a, b] = if flat > 0.0 { predictor(&low) } else { [[0.0; 2]; 2] };
            let a = a.map(|v| v * flat);
            let b = b.map(|v| v * flat * flat);
            if let (Some(from), Some(weights)) = (plan.from.get_mut(to), plan.weights.get_mut(to)) {
                (*from, *weights) = (p as u8, [a, b]);
            }
            // How loud the copy is in each envelope.
            let edges = ch.grid.edges.windows(2).take(ch.grid.count);
            for (edge, heard) in edges.zip(&mut plan.heard) {
                let slots = 2 * usize::from(edge[0])..2 * usize::from(edge[1]);
                let mut sum = 0.0_f32;
                for v in low.get(slots.start..slots.end + 2).unwrap_or(&[]).windows(3) {
                    let (v, v1, v2) = (v[2], mul(a, v[1]), mul(b, v[0]));
                    let v = [v[0] + v1[0] + v2[0], v[1] + v1[1] + v2[1]];
                    sum = sum + v[0] * v[0] + v[1] * v[1];
                }
                if let Some(h) = heard.get_mut(to) {
                    *h = sum / slots.len().max(1) as f32;
                }
            }
            to += 1;
        }
    }
}

#[inline(always)]
fn at2(s: &[C; 32], p: usize) -> C {
    s.get(p).copied().unwrap_or([0.0; 2])
}

/// The best guess of a band's slot from the two before it, negated.
fn predictor(low: &[C; BEFORE + SLOTS]) -> [C; 2] {
    // Sums of the band times itself 0, 1 and 2 slots apart.
    let (mut p01, mut p02, mut p12) = ([0.0_f32; 2], [0.0_f32; 2], [0.0_f32; 2]);
    let (mut p11, mut p22) = (0.0_f32, 0.0_f32);
    let (mut two, mut one) = (low[0], low[1]);
    for &now in low.iter().skip(2).take(38) {
        let add = |sum: &mut C, v: C| *sum = [sum[0] + v[0], sum[1] + v[1]];
        add(&mut p01, mul_conj(now, one));
        add(&mut p02, mul_conj(now, two));
        add(&mut p12, mul_conj(one, two));
        p11 += one[0] * one[0] + one[1] * one[1];
        p22 += two[0] * two[0] + two[1] * two[1];
        (two, one) = (one, now);
    }
    let d = p22 * p11 - (p12[0] * p12[0] + p12[1] * p12[1]) / (1.0 + 1e-6);
    let b = if d == 0.0 {
        [0.0; 2]
    } else {
        let v = mul(p01, p12);
        [(v[0] - p02[0] * p11) / d, (v[1] - p02[1] * p11) / d]
    };
    let a = if p11 == 0.0 {
        [0.0; 2]
    } else {
        let v = mul_conj(b, p12);
        [-(p01[0] + v[0]) / p11, -(p01[1] + v[1]) / p11]
    };
    let size = |v: C| v[0] * v[0] + v[1] * v[1];
    if size(a) < 16.0 && size(b) < 16.0 {
        [a, b]
    } else {
        [[0.0; 2]; 2]
    }
}

/// A band's [`Level`] while it is worked out.
#[derive(Clone, Copy, Default)]
struct Gain {
    energy: f32,
    heard: f32,
    gain: f32,
    noise: f32,
    tone: f32,
}

/// Works out what turns the copies to the loudness of the envelopes, and the noise and tones to add.
#[inline(never)]
fn adjust(ch: &mut Channel, l: &Layout, h: &Header, plan: &mut Plan) {
    let grid = ch.grid;
    let mut tones = [false; 64];
    let begin_sudden = core::mem::take(&mut ch.sudden_at_end);
    for e in 0..grid.count {
        let from = 2 * usize::from(at(&grid.edges, e));
        let sudden = grid.sudden == Some(e) || (e == 0 && begin_sudden);
        let bands = l.bands(at(&grid.fine, e));
        let noise_row = usize::from(grid.noises > 1 && 2 * usize::from(grid.noise_edges[1]) <= from);
        let mut gains = [Gain::default(); 64];
        // Where tones are: in the middle of their band, from the sudden envelope on, or on from the last packet.
        tones = [false; 64];
        for (i, edge) in l.bands(true).windows(2).enumerate() {
            let middle = (usize::from(edge[0]) + usize::from(edge[1])) / 2;
            if at(&ch.tones, i)
                && (grid.sudden.is_none_or(|s| e >= s) || at(&ch.tones_before, middle))
                && let Some(t) = tones.get_mut(middle)
            {
                *t = true;
            }
        }
        for (i, edge) in bands.windows(2).enumerate() {
            let range = usize::from(edge[0])..usize::from(edge[1]);
            let energy = ch.energy.get(e).map_or(0.0, |v| at(v, i));
            let with_tone = tones.get(range.clone()).is_some_and(|t| t.contains(&true));
            let mut all = 0.0_f32;
            for k in range.clone() {
                let noise = l.noise.iter().take(l.noises + 1).rposition(|&b| usize::from(b) <= k);
                let q = ch.noise.get(noise_row).map_or(0.0, |v| at(v, noise.unwrap_or(0)));
                let heard = plan.heard.get(e).map_or(0.0, |v| at(v, k));
                all += heard;
                if let Some(g) = gains.get_mut(k) {
                    g.energy = energy;
                    g.heard = heard;
                    // (As a share for now: the sums below finish it.)
                    g.noise = energy * q / (1.0 + q);
                    g.tone = if at(&tones, k) { energy / (1.0 + q) } else { 0.0 };
                    g.gain = if with_tone {
                        q / (1.0 + q)
                    } else if sudden {
                        1.0
                    } else {
                        1.0 / (1.0 + q)
                    };
                }
            }
            if !h.single {
                let mean = all / range.len().max(1) as f32;
                gains
                    .get_mut(range)
                    .unwrap_or(&mut [])
                    .iter_mut()
                    .for_each(|g| g.heard = mean);
            }
        }
        for g in &mut gains {
            g.gain *= g.energy / (1.0 + g.heard);
        }
        for edge in l.limits.windows(2).take(l.limit_count) {
            let Some(gains) = gains.get_mut(usize::from(edge[0])..usize::from(edge[1])) else {
                continue;
            };
            const LITTLE: f32 = 1e-12;
            let sum = |f: &dyn Fn(&Gain) -> f32| gains.iter().map(f).sum::<f32>() + LITTLE;
            let (wanted, heard) = (sum(&|g| g.energy), sum(&|g| g.heard));
            let limit = at(&[0.501_187, 1.0, 1.995_26, 1e20_f32], usize::from(h.limit));
            let most = (wanted / heard * limit).min(1e10);
            let limited = |g: &Gain| {
                let noise = if g.gain > most {
                    g.noise * most / g.gain
                } else {
                    g.noise
                };
                (g.gain.min(most), noise)
            };
            let got = sum(&|g| {
                let (gain, noise) = limited(g);
                let noise = if g.tone == 0.0 && !sudden { noise } else { 0.0 };
                g.heard * gain + g.tone + noise
            });
            let boost = (wanted / got).min(2.511_886_4);
            for g in gains {
                let (gain, noise) = limited(g);
                g.gain = libm::sqrtf(gain * boost);
                g.noise = libm::sqrtf(noise * boost);
                g.tone = libm::sqrtf(g.tone * boost);
            }
        }
        if !core::mem::replace(&mut ch.gains_known, true) {
            for row in &mut ch.gains {
                row.iter_mut().zip(&gains).for_each(|(r, g)| *r = [g.gain, g.noise]);
            }
        }
        if let (Some(levels), Some(s), Some(m)) =
            (plan.levels.get_mut(e), plan.sudden.get_mut(e), plan.smooth.get_mut(e))
        {
            (*s, *m) = (sudden, !h.sudden && !sudden);
            for (v, g) in levels.iter_mut().zip(&gains) {
                *v = Level {
                    gain: g.gain,
                    noise: g.noise,
                    tone: g.tone,
                };
            }
        }
    }
    ch.tones_before = tones;
    ch.sudden_at_end = grid.sudden == Some(grid.count);
}

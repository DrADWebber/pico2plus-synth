// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The AAC decoder (REQ ENG-12), written from ISO/IEC 14496-3: the "low complexity" profile nearly every file has.
//! Up to eight channels, heard as two.
//!
//! A packet is 1024 samples a channel: numbers in Huffman codes, scaled band by band, sometimes shared between the
//! two channels, filtered across frequency (temporal noise shaping), and turned into sound by an inverse MDCT whose
//! windows overlap.

use super::Kernels;
use super::aac_tables::{LONG, RATES, SCALE, SHORT, SPECTRAL, TNS_LONG, TNS_SHORT, symbol};
use super::fft::{C, cos_sin, half_steps, roots};
use super::mp4::{Mixer, Place};
use super::sbr::{self, Sbr};
use crate::dsp::fastmath::clamp;
use crate::flac::Bits;

/// The longest packet there can be: 6144 bits for each of 8 channels.
pub const LONGEST: usize = 6144;
/// Samples per channel in a packet.
pub const FRAME: usize = 1024;
/// Channels with their own overlap (more are read, not heard).
const CHANNELS: usize = 8;
/// Bands in a window, and windows groups, at most: 51 bands long, 8 · 15 short.
const BANDS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The index of the core's sample rate.
    index: usize,
    pub channels: usize,
}

impl Config {
    /// From an `AudioSpecificConfig`.
    pub fn read(d: &[u8]) -> Result<Config, &'static str> {
        const KIND: &str = "AAC of a kind this player doesn't read";
        let mut b = Bits { data: d, at: 0 };
        let kind = |b: &mut Bits<'_>| match b.take(5) {
            31 => 32 + b.take(6),
            n => n,
        };
        let rate = |b: &mut Bits<'_>| match b.take(4) {
            15 => {
                let hz = b.take(24);
                // The tables of the nearest rate.
                (RATES.iter().enumerate())
                    .min_by_key(|(_, r)| r.abs_diff(hz))
                    .map_or(4, |(i, _)| i)
            }
            n => n as usize,
        };
        let mut object = kind(&mut b);
        let index = rate(&mut b);
        let channels = b.take(4) as usize;
        if object == 5 || object == 29 {
            rate(&mut b);
            object = kind(&mut b);
        }
        // 1024 samples a packet, and no stream underneath.
        let plain = b.take(1) == 0 && b.take(1) == 0;
        b.at += 1;
        let channels = match channels {
            0 => program(&mut b),
            7 => 8,
            n => n,
        };
        if object != 2 || !plain || index >= RATES.len() || !(1..=CHANNELS).contains(&channels) || b.over() {
            return Err(KIND);
        }
        Ok(Config { index, channels })
    }
}

/// The header before each packet of a plain stream (ADTS).
pub struct Header {
    pub config: Config,
    /// Its length, and with the packet.
    pub head: usize,
    pub len: usize,
}

impl Header {
    /// The longest header.
    pub const MOST: usize = 9;

    fn read(d: &[u8]) -> Option<Header> {
        let d = d.first_chunk::<7>()?;
        // The sync word, layer 0, the low complexity profile.
        if d[0] != 0xFF || d[1] & 0xF6 != 0xF0 || d[2] >> 6 != 1 {
            return None;
        }
        let index = usize::from(d[2] >> 2 & 15);
        let channels = usize::from((d[2] & 1) << 2 | d[3] >> 6);
        let len = usize::from(d[3] & 3) << 11 | usize::from(d[4]) << 3 | usize::from(d[5] >> 5);
        let head = if d[1] & 1 == 0 { 9 } else { 7 };
        (index < RATES.len() && len > head).then_some(Header {
            config: Config {
                index,
                channels: match channels {
                    // Set out in the packets; two is the likeliest.
                    0 => 2,
                    7 => 8,
                    n => n,
                },
            },
            head,
            len,
        })
    }

    /// The first header in `d` that another follows, and where it is. `end`: or that the data ends after.
    pub fn find(d: &[u8], end: bool) -> Option<(usize, Header)> {
        (0..d.len().saturating_sub(6)).find_map(|i| {
            let d = d.get(i..)?;
            let h = Header::read(d)?;
            let next = d.get(h.len..).unwrap_or(&[]);
            ((end && next.len() < 7) || Header::read(next).is_some_and(|n| n.config == h.config)).then_some((i, h))
        })
    }
}

/// The two shapes of a window's slope, by its rising half.
struct Slopes {
    long: [f32; FRAME],
    short: [f32; FRAME / 8],
}

/// A channel's stream in a packet.
#[derive(Clone, Copy)]
struct Info {
    /// 0 long, 1 from long to short, 2 eight short, 3 from short to long.
    sequence: u32,
    shape: usize,
    /// Bands coded.
    bands: usize,
    /// Windows in each group, and the groups.
    groups: [u8; 8],
    group_count: usize,
}

/// The tables and the buffers.
pub struct Space {
    roots: [C; FRAME / 2],
    steps_long: [C; FRAME / 2],
    steps_short: [C; FRAME / 16],
    slopes: [Slopes; 2],
    /// n^(4/3).
    power: [f32; 256],
    values: [[i32; FRAME]; 2],
    spectrum: [[f32; FRAME]; 2],
    time: [f32; 2 * FRAME],
    overlap: [[f32; FRAME]; CHANNELS],
    channels: [Channel; 2],
    sbr: sbr::Space,
}

impl Space {
    pub const fn new() -> Self {
        const SLOPES: Slopes = Slopes {
            long: [0.0; FRAME],
            short: [0.0; FRAME / 8],
        };
        Space {
            roots: [[0.0; 2]; FRAME / 2],
            steps_long: [[0.0; 2]; FRAME / 2],
            steps_short: [[0.0; 2]; FRAME / 16],
            slopes: [SLOPES; 2],
            power: [0.0; 256],
            values: [[0; FRAME]; 2],
            spectrum: [[0.0; FRAME]; 2],
            time: [0.0; 2 * FRAME],
            overlap: [[0.0; FRAME]; CHANNELS],
            channels: [const { Channel::new() }; 2],
            sbr: sbr::Space::new(),
        }
    }

    fn set_up(&mut self) {
        roots(&mut self.roots);
        half_steps(&mut self.steps_long);
        half_steps(&mut self.steps_short);
        let [sine, bessel] = &mut self.slopes;
        for s in [&mut sine.long[..], &mut sine.short[..]] {
            let n = s.len();
            for (i, v) in s.iter_mut().enumerate() {
                *v = cos_sin(2 * i + 1, 8 * n)[1];
            }
        }
        kaiser_bessel(4.0, &mut bessel.long);
        kaiser_bessel(6.0, &mut bessel.short);
        for (i, v) in self.power.iter_mut().enumerate() {
            *v = four_thirds(i as f32);
        }
        for o in &mut self.overlap {
            o.fill(0.0);
        }
    }
}

impl Default for Space {
    fn default() -> Self {
        Self::new()
    }
}

/// v^(4/3).
fn four_thirds(v: f32) -> f32 {
    v * libm::powf(v, 1.0 / 3.0)
}

/// The rising half of a Kaiser-Bessel derived window.
fn kaiser_bessel(alpha: f32, out: &mut [f32]) {
    let n = out.len() as f32;
    // The Bessel function I0 of the window's argument, by its series in (x/2)².
    let kernel = |i: usize| {
        let t = 2.0 * i as f32 / n - 1.0;
        let half = core::f32::consts::FRAC_PI_2 * alpha;
        let q = half * half * (1.0 - t * t).max(0.0);
        let (mut sum, mut term) = (1.0_f32, 1.0_f32);
        for k in 1..32 {
            term *= q / (k * k) as f32;
            sum += term;
        }
        sum
    };
    let mut sum = 0.0_f32;
    for (i, v) in out.iter_mut().enumerate() {
        sum += kernel(i);
        *v = sum;
    }
    let all = sum + kernel(out.len());
    for v in out {
        *v = libm::sqrtf(*v / all);
    }
}

/// 2^(n/4).
pub(super) fn quarter_power(n: i32) -> f32 {
    const ROOTS: [f32; 4] = [1.0, 1.189_207_1, core::f32::consts::SQRT_2, 1.681_792_8];
    let whole = (n >> 2).clamp(-126, 127);
    f32::from_bits(((whole + 127) as u32) << 23) * ROOTS[(n & 3) as usize]
}

/// What a band holds instead of numbers (codebooks above 11).
const NOISE: u8 = 13;
const SIDE_INVERTED: u8 = 14;
const SIDE: u8 = 15;

/// A temporal noise shaping filter: the window it is in, the bands it covers, its direction and order.
#[derive(Clone, Copy)]
struct Filter {
    window: u8,
    bottom: u8,
    top: u8,
    down: bool,
    order: u8,
    /// Reflection coefficients.
    k: [f32; 20],
}

/// What is known of a channel between reading it and turning it into sound.
struct Channel {
    info: Info,
    books: [u8; BANDS],
    scales: [i16; BANDS],
    filters: [Filter; 8 * 3],
    filter_count: usize,
}

impl Info {
    const NONE: Info = Info {
        sequence: 0,
        shape: 0,
        bands: 0,
        groups: [1; 8],
        group_count: 1,
    };

    fn short(&self) -> bool {
        self.sequence == 2
    }

    fn read(b: &mut Bits<'_>, index: usize) -> Option<Info> {
        b.at += 1;
        let mut info = Info {
            sequence: b.take(2),
            shape: b.take(1) as usize,
            ..Info::NONE
        };
        if info.short() {
            info.bands = b.take(4) as usize;
            for _ in 1..8 {
                if b.take(1) == 1 {
                    *info.groups.get_mut(info.group_count - 1)? += 1;
                } else {
                    info.group_count += 1;
                }
            }
        } else {
            info.bands = b.take(6) as usize;
            // Prediction from the packets before is another profile's.
            if b.take(1) == 1 {
                return None;
            }
        }
        (info.bands < info.edges(index).len()).then_some(info)
    }

    /// The bands' edges.
    fn edges(&self, index: usize) -> &'static [u16] {
        let table = if self.short() { &SHORT } else { &LONG };
        table.get(index).copied().unwrap_or(&[0])
    }

    /// Calls `f` for each coded band of each window: the band's index in `books` and `scales`, and where its numbers
    /// are.
    fn each_band(&self, index: usize, mut f: impl FnMut(usize, core::ops::Range<usize>)) {
        let edges = self.edges(index);
        let mut first = 0;
        for (g, &windows) in self.groups.iter().take(self.group_count).enumerate() {
            for band in 0..self.bands {
                if let Some(&[from, to]) = edges.get(band..band + 2) {
                    for w in first..first + usize::from(windows) {
                        let base = 128 * w;
                        f(g * self.bands + band, base + usize::from(from)..base + usize::from(to));
                    }
                }
            }
            first += usize::from(windows);
        }
    }
}

impl Channel {
    const fn new() -> Self {
        Channel {
            info: Info::NONE,
            books: [0; BANDS],
            scales: [0; BANDS],
            filters: [Filter {
                window: 0,
                bottom: 0,
                top: 0,
                down: false,
                order: 0,
                k: [0.0; 20],
            }; 24],
            filter_count: 0,
        }
    }

    /// Reads the channel: its numbers scaled into `out`. `info`: shared with the other channel of a pair.
    fn read(
        &mut self,
        b: &mut Bits<'_>,
        index: usize,
        info: Option<Info>,
        values: &mut [i32; FRAME],
        out: &mut [f32; FRAME],
        power: &[f32; 256],
    ) -> Option<()> {
        let gain = b.take(8) as i32;
        self.info = match info {
            Some(i) => i,
            None => Info::read(b, index)?,
        };
        let info = self.info;
        self.sections(b)?;
        self.scale_factors(b, gain)?;
        values.fill(0);
        let pulses = b.take(1) == 1;
        let mut pulse = [(0usize, 0i32); 4];
        if pulses {
            if info.short() {
                return None;
            }
            let n = b.take(2) as usize + 1;
            let mut at = usize::from(*info.edges(index).get(b.take(6) as usize)?);
            for p in pulse.iter_mut().take(n) {
                at += b.take(5) as usize;
                *p = (at, b.take(4) as i32);
            }
        }
        self.filter_count = 0;
        if b.take(1) == 1 {
            self.noise_shaping(b, info.edges(index).len() - 1)?;
        }
        // Gain control is another profile's.
        if b.take(1) == 1 {
            return None;
        }
        let books = &self.books;
        info.each_band(index, |i, range| {
            let book = books.get(i).copied().unwrap_or(0);
            if (1..=11).contains(&book)
                && let Some(v) = values.get_mut(range)
            {
                numbers(b, book, v);
            }
        });
        if b.over() {
            return None;
        }
        for (at, add) in pulse {
            if let Some(v) = values.get_mut(at) {
                *v += if *v > 0 { add } else { -add };
            }
        }
        out.fill(0.0);
        let scales = &self.scales;
        info.each_band(index, |i, range| {
            let book = books.get(i).copied().unwrap_or(0);
            let (Some(v), Some(o)) = (values.get(range.clone()), out.get_mut(range)) else {
                return;
            };
            if (1..=11).contains(&book) {
                let scale = quarter_power(i32::from(scales.get(i).copied().unwrap_or(0)) - 100);
                for (o, &v) in o.iter_mut().zip(v) {
                    if v != 0 {
                        let n = v.unsigned_abs() as usize;
                        let p = power.get(n).copied().unwrap_or_else(|| four_thirds(n as f32));
                        *o = if v < 0 { -p * scale } else { p * scale };
                    }
                }
            }
        });
        Some(())
    }

    /// Which codebook each band uses.
    fn sections(&mut self, b: &mut Bits<'_>) -> Option<()> {
        let bits = if self.info.short() { 3 } else { 5 };
        let escape = (1 << bits) - 1;
        let bands = self.info.bands;
        for group in self.books.chunks_mut(bands.max(1)).take(self.info.group_count) {
            let mut at = 0;
            while at < bands {
                let book = b.take(4) as u8;
                let mut len = 0;
                loop {
                    let n = b.take(bits);
                    len += n as usize;
                    if n != escape {
                        break;
                    }
                    if b.over() {
                        return None;
                    }
                }
                if book == 12 || b.over() {
                    return None;
                }
                group.get_mut(at..at + len)?.fill(book);
                at += len;
            }
        }
        Some(())
    }

    /// The bands' scales; a noise band's loudness, a side band's place.
    fn scale_factors(&mut self, b: &mut Bits<'_>, gain: i32) -> Option<()> {
        let (mut scale, mut place, mut noise) = (gain, 0, gain - 90);
        let mut first_noise = true;
        let used = self.info.bands * self.info.group_count;
        for (s, &book) in self.scales.iter_mut().zip(&self.books).take(used) {
            let value = match book {
                0 => &mut scale,
                NOISE => &mut noise,
                SIDE_INVERTED | SIDE => &mut place,
                _ => &mut scale,
            };
            if book == 0 {
                *s = 0;
                continue;
            }
            *value += if book == NOISE && core::mem::take(&mut first_noise) {
                b.take(9) as i32 - 256
            } else {
                symbol(b, &SCALE) as i32 - 60
            };
            *s = *value as i16;
        }
        (!b.over() && (0..=255).contains(&scale)).then_some(())
    }

    /// The filters, for windows of `bands` bands.
    fn noise_shaping(&mut self, b: &mut Bits<'_>, bands: usize) -> Option<()> {
        let short = self.info.short();
        let (windows, [count, length, order]) = if short { (8, [1, 4, 3]) } else { (1, [2, 6, 5]) };
        for window in 0..windows {
            let n = b.take(count);
            if n == 0 {
                continue;
            }
            let fine = b.take(1);
            let mut top = bands as u8;
            for _ in 0..n {
                let len = b.take(length) as usize;
                let order = b.take(order) as usize;
                let bottom = top.saturating_sub(len as u8);
                if order > 0 {
                    let f = self.filters.get_mut(self.filter_count)?;
                    self.filter_count += 1;
                    f.window = window;
                    (f.bottom, f.top) = (bottom, top);
                    f.down = b.take(1) == 1;
                    f.order = order as u8;
                    let bits = 3 + fine - b.take(1);
                    for k in f.k.get_mut(..order)? {
                        let v = b.signed(bits);
                        // The sine of v quarter turns in 2^(resolution − 1) ∓ ½ steps.
                        let steps = (1usize << (3 + fine)) as i32 + if v < 0 { 1 } else { -1 };
                        let s = cos_sin(v.unsigned_abs() as usize, 2 * steps as usize)[1];
                        *k = if v < 0 { -s } else { s };
                    }
                }
                top = bottom;
            }
        }
        Some(())
    }

    /// Runs the filters over the spectrum.
    fn shape(&self, index: usize, x: &mut [f32; FRAME]) {
        let edges = self.info.edges(index);
        let most = if self.info.short() { &TNS_SHORT } else { &TNS_LONG };
        let most = usize::from(most.get(index).copied().unwrap_or(0)).min(self.info.bands);
        for f in self.filters.iter().take(self.filter_count) {
            let order = usize::from(f.order);
            let edge = |n: u8| usize::from(edges.get(usize::from(n).min(most)).copied().unwrap_or(0));
            let base = 128 * usize::from(f.window);
            let Some(x) = x.get_mut(base + edge(f.bottom)..base + edge(f.top)) else {
                continue;
            };
            // From reflection coefficients to the filter's own.
            let mut a = [0.0_f32; 21];
            for (m, &k) in f.k.iter().take(order).enumerate() {
                let before = a;
                for i in 0..m {
                    if let Some(v) = a.get_mut(i) {
                        *v += k * before.get(m - 1 - i).copied().unwrap_or(0.0);
                    }
                }
                if let Some(v) = a.get_mut(m) {
                    *v = k;
                }
            }
            let a = a.get(..order).unwrap_or(&[]);
            let mut past = [0.0_f32; 20];
            let mut run = |v: &mut f32| {
                let y = a.iter().zip(&past).fold(*v, |y, (a, p)| y - a * p);
                past.copy_within(0..19, 1);
                past[0] = y;
                *v = y;
            };
            if f.down {
                x.iter_mut().rev().for_each(&mut run);
            } else {
                x.iter_mut().for_each(&mut run);
            }
        }
    }
}

/// A band's numbers in a codebook.
#[inline(always)]
fn numbers(b: &mut Bits<'_>, book: u8, out: &mut [i32]) {
    let Some(&table) = SPECTRAL.get(usize::from(book) - 1) else {
        return;
    };
    let sign = |b: &mut Bits<'_>, v: i32| if v != 0 && b.take(1) == 1 { -v } else { v };
    match book {
        1..=4 => {
            for o in out.as_chunks_mut::<4>().0 {
                let s = symbol(b, table) as i32;
                let v = [s / 27, s / 9 % 3, s / 3 % 3, s % 3];
                *o = if book < 3 {
                    v.map(|v| v - 1)
                } else {
                    v.map(|v| sign(b, v))
                };
            }
        }
        _ => {
            let side = match book {
                5 | 6 => 9,
                7 | 8 => 8,
                9 | 10 => 13,
                _ => 17,
            };
            for o in out.as_chunks_mut::<2>().0 {
                let s = symbol(b, table) as i32;
                let v = [s / side, s % side];
                *o = if book < 7 {
                    v.map(|v| v - 4)
                } else {
                    // Both signs, then what 16 stands for.
                    let v = v.map(|v| sign(b, v));
                    if book == 11 { v.map(|v| escape(b, v)) } else { v }
                };
            }
        }
    }
}

/// A 16 stands for a longer number that follows.
#[inline(always)]
fn escape(b: &mut Bits<'_>, v: i32) -> i32 {
    if v.abs() != 16 {
        return v;
    }
    let ones = b.peek().leading_ones().min(8);
    b.at += ones as usize + 1;
    let n = (1 << (ones + 4)) + b.take(ones + 4) as i32;
    if v < 0 { -n } else { n }
}

/// The decoder.
pub struct Aac<'a> {
    pub config: Config,
    space: &'a mut Space,
    /// Each channel's last window's shape.
    shapes: [usize; CHANNELS],
    noise: u32,
    /// Sound at half its rate, its upper half made from the lower.
    sbr: Option<Sbr>,
    kernels: Kernels,
}

impl<'a> Aac<'a> {
    pub fn new(config: Config, space: &'a mut Space, kernels: Kernels) -> Self {
        space.set_up();
        // A stream doesn't always say that it has an extension: one at so low a rate is taken to have.
        let core = RATES.get(config.index).copied().unwrap_or(44_100);
        let sbr = (core <= 24_000).then(|| {
            space.sbr.set_up();
            Sbr::new(2 * core, kernels)
        });
        Aac {
            kernels,
            config,
            space,
            shapes: [0; CHANNELS],
            noise: 1,
            sbr,
        }
    }

    pub fn format(&self) -> &'static str {
        if self.sbr.as_ref().is_some_and(|s| s.seen) {
            "HE-AAC"
        } else {
            "AAC"
        }
    }

    /// The sound's sample rate.
    pub fn rate(&self) -> u32 {
        let core = RATES.get(self.config.index).copied().unwrap_or(44_100);
        if self.sbr.is_some() { 2 * core } else { core }
    }

    /// Decodes the packet at the start of `d` into `out`: the bytes it took and its samples, or `None` (damaged, or cut
    /// off).
    pub fn packet(&mut self, d: &[u8], out: &mut Mixer<'_>) -> Option<(usize, usize)> {
        let mut b = Bits { data: d, at: 0 };
        let mut place = Place::new(self.config.channels);
        let mut next = 0;
        let mut last_pair = false;
        self.noise = self.noise.wrapping_add(FRAME as u32);
        out.clear(FRAME);
        loop {
            match b.take(3) {
                kind @ (0 | 1 | 3) => {
                    b.at += 4;
                    let pair = kind == 1;
                    last_pair = pair;
                    self.element(&mut b, pair)?;
                    let gains = place.next(pair, kind == 3);
                    for (c, gain) in gains.into_iter().enumerate().take(1 + usize::from(pair)) {
                        self.sound(c, next, gain, out);
                        next += 1;
                    }
                }
                // Data.
                4 => {
                    b.at += 4;
                    let aligned = b.take(1) == 1;
                    let mut n = b.take(8);
                    if n == 255 {
                        n += b.take(8);
                    }
                    if aligned {
                        b.at = b.at.next_multiple_of(8);
                    }
                    b.at += 8 * n as usize;
                }
                5 => {
                    program(&mut b);
                }
                // Filling, and what extends the sound.
                6 => {
                    let mut n = b.take(4);
                    if n == 15 {
                        n += b.take(8);
                        n -= 1;
                    }
                    let end = b.at + 8 * n as usize;
                    if let Some(sbr) = &mut self.sbr
                        && n > 0
                        && next > 0
                        && self.config.channels <= 2
                    {
                        let kind = b.take(4);
                        if kind == 13 || kind == 14 {
                            let mut inner = Bits {
                                data: d.get(..end.div_ceil(8)).unwrap_or(d),
                                at: b.at,
                            };
                            sbr.read(&mut inner, kind == 14, last_pair, &mut self.space.sbr);
                        }
                    }
                    b.at = end;
                }
                7 => break,
                // A channel mixed into others by the decoder: no encoder in use writes them.
                _ => return None,
            }
            if b.over() {
                return None;
            }
        }
        if b.over() || next == 0 {
            return None;
        }
        if place.one_sided() {
            let [l, r] = &mut out.out;
            r.iter_mut().zip(l.iter()).take(FRAME).for_each(|(r, l)| *r = *l);
        }
        // (A damaged packet can hold any number.)
        let keep = |out: &mut Mixer<'_>, samples: usize, most: f32| {
            for o in &mut out.out {
                o.iter_mut().take(samples).for_each(|v| *v = clamp(*v, -most, most));
            }
        };
        let mut samples = FRAME;
        if let Some(sbr) = &mut self.sbr {
            keep(out, FRAME, 4.0);
            let [l, r] = &mut out.out;
            let heard = if self.config.channels == 1 {
                &mut [&mut **l][..]
            } else {
                &mut [&mut **l, &mut **r][..]
            };
            sbr.extend(heard, &mut self.space.sbr);
            samples = 2 * FRAME;
        }
        keep(out, samples, 1.0);
        Some((b.at.div_ceil(8), samples))
    }

    /// Reads one channel, or a pair, into `space.spectrum`.
    fn element(&mut self, b: &mut Bits<'_>, pair: bool) -> Option<()> {
        let index = self.config.index;
        let Space {
            values,
            spectrum: [x, y],
            power,
            channels: [a, c],
            ..
        } = &mut *self.space;
        let [va, vb] = values;
        if !pair {
            a.read(b, index, None, va, x, power)?;
            noise_bands(a, index, x, self.noise, |_| false);
            a.shape(index, x);
            return Some(());
        }
        let mut info = None;
        // Bands stored as a sum and a difference.
        let mut mixed = [false; BANDS];
        let mut mask = 0;
        if b.take(1) == 1 {
            let i = Info::read(b, index)?;
            info = Some(i);
            mask = b.take(2);
            for m in mixed.iter_mut().take(i.bands * i.group_count) {
                *m = mask == 2 || (mask == 1 && b.take(1) == 1);
            }
        }
        a.read(b, index, info, va, x, power)?;
        c.read(b, index, info, vb, y, power)?;
        noise_bands(a, index, x, self.noise, |_| false);
        noise_bands(c, index, y, self.noise, |i| mixed.get(i) != Some(&true));
        if info.is_some() {
            let (books, right, scales) = (&a.books, &c.books, &c.scales);
            a.info.each_band(index, |i, range| {
                let at = |t: &[u8; BANDS]| t.get(i).copied().unwrap_or(0);
                let (Some(x), Some(y)) = (x.get_mut(range.clone()), y.get_mut(range)) else {
                    return;
                };
                let is_mixed = mixed.get(i).copied().unwrap_or(false);
                if at(right) >= SIDE_INVERTED {
                    // The right channel is the left one at another loudness.
                    let invert = (at(right) == SIDE_INVERTED) != (is_mixed && mask == 1);
                    let g = quarter_power(-i32::from(scales.get(i).copied().unwrap_or(0)));
                    let g = if invert { -g } else { g };
                    for (x, y) in x.iter().zip(y) {
                        *y = *x * g;
                    }
                } else if is_mixed && at(books) < NOISE && at(right) < NOISE {
                    for (x, y) in x.iter_mut().zip(y) {
                        (*x, *y) = (*x + *y, *x - *y);
                    }
                }
            });
        }
        a.shape(index, x);
        c.shape(index, y);
        Some(())
    }

    /// Channel `c` of the last element, the packet's channel `n`, from its spectrum to `out`.
    ///
    /// The transform works on the stack (8 KB): on the board the spaces are in the PSRAM, whose cache is smaller than
    /// what it goes through again and again.
    #[inline(never)]
    fn sound(&mut self, c: usize, n: usize, gain: [f32; 2], out: &mut Mixer<'_>) {
        let s = &mut *self.space;
        let (Some(channel), Some(spectrum), Some(overlap), Some(shape)) = (
            s.channels.get(c),
            s.spectrum.get(c),
            s.overlap.get_mut(n),
            self.shapes.get_mut(n),
        ) else {
            return;
        };
        let info = channel.info;
        let [sine, bessel] = &s.slopes;
        let slope = |shape: usize| if shape == 0 { sine } else { bessel };
        let (before, now) = (slope(core::mem::replace(shape, info.shape)), slope(info.shape));
        let mut x = *spectrum;
        let mut buf = [[0.0_f32; 2]; FRAME / 2];
        // 16-bit samples to −1..1, and the format's 2/N.
        const SCALE: f32 = 1.0 / (32_768.0 * FRAME as f32);
        if info.short() {
            s.time.fill(0.0);
            for (w, x) in x.as_chunks_mut::<128>().0.iter_mut().enumerate() {
                // An eighth as many numbers add up.
                x.iter_mut().for_each(|x| *x *= 8.0);
                (self.kernels.cosine)(x, &mut buf, &s.steps_short, &s.roots);
                let rise = if w == 0 { &before.short } else { &now.short };
                if let Some(t) = s.time.get_mut(448 + 128 * w..448 + 128 * w + 256) {
                    let (first, second) = t.split_at_mut(128);
                    unfold(x, rise, &now.short, first, second);
                }
            }
            let (first, second) = s.time.split_at(FRAME);
            x.iter_mut().zip(first).for_each(|(x, t)| *x = *t);
            finish(&x, overlap, SCALE, gain, out);
            overlap.copy_from_slice(second);
            return;
        }
        (self.kernels.cosine)(&mut x, &mut buf, &s.steps_long, &s.roots);
        // The first half, unfolded, windowed, on the last packet's second half.
        let (low, high) = x.split_at(FRAME / 2);
        let first = buf.as_flattened_mut();
        let values = high.iter().copied().chain(high.iter().rev().map(|v| -v));
        if info.sequence == 3 {
            first.iter_mut().zip(values).for_each(|(o, v)| *o = v);
            short_slope(first, &before.short, false);
        } else {
            for ((o, v), w) in first.iter_mut().zip(values).zip(&before.long) {
                *o = v * w;
            }
        }
        finish(first, overlap, SCALE, gain, out);
        // The second half, for the next packet.
        let values = low.iter().rev().chain(low.iter());
        if info.sequence == 1 {
            overlap.iter_mut().zip(values).for_each(|(o, v)| *o = -v);
            short_slope(overlap, &now.short, true);
        } else {
            for ((o, v), w) in overlap.iter_mut().zip(values).zip(now.long.iter().rev()) {
                *o = -v * w;
            }
        }
    }
}

/// The overlapping halves' sum, as sound, to `out`.
fn finish(first: &[f32], overlap: &[f32], scale: f32, gain: [f32; 2], out: &mut Mixer<'_>) {
    out.add(first.iter().zip(overlap).map(|(a, b)| (a + b) * scale), gain);
}

/// A short window's slope in the middle of a long one's half: nothing before it and full after it, or (`down`) the
/// other way round.
fn short_slope(x: &mut [f32], slope: &[f32; FRAME / 8], down: bool) {
    let (low, rest) = x.split_at_mut(448);
    let (mid, high) = rest.split_at_mut(128);
    if down {
        high.fill(0.0);
        mid.iter_mut().zip(slope.iter().rev()).for_each(|(x, s)| *x *= s);
    } else {
        low.fill(0.0);
        mid.iter_mut().zip(slope).for_each(|(x, s)| *x *= s);
    }
}

/// The cosine transform `y` of a spectrum unfolded to twice as many samples, windowed, and added to `first` and
/// `second`.
fn unfold(y: &[f32], rise: &[f32], fall: &[f32], first: &mut [f32], second: &mut [f32]) {
    let (low, high) = y.split_at(y.len() / 2);
    let values = high.iter().copied().chain(high.iter().rev().map(|v| -v));
    for ((o, v), w) in first.iter_mut().zip(values).zip(rise) {
        *o += v * w;
    }
    let values = low.iter().rev().chain(low.iter());
    for ((o, v), w) in second.iter_mut().zip(values).zip(fall.iter().rev()) {
        *o -= v * w;
    }
}

/// Fills a channel's noise bands. `seed`: another for each packet. `apart`: for the bands it says, noise of its own,
/// else the same as the other channel's.
fn noise_bands(c: &Channel, index: usize, x: &mut [f32; FRAME], seed: u32, apart: impl Fn(usize) -> bool) {
    c.info.each_band(index, |i, range| {
        if c.books.get(i) != Some(&NOISE) {
            return;
        }
        let mut s = seed.wrapping_add(range.start as u32).wrapping_mul(0x9E37_79B1);
        if apart(i) {
            s ^= 0x5555_5555;
        }
        let Some(x) = x.get_mut(range) else { return };
        let mut energy = 0.0_f32;
        for v in x.iter_mut() {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *v = (s as i32 >> 8) as f32;
            energy += *v * *v;
        }
        let g = quarter_power(i32::from(c.scales.get(i).copied().unwrap_or(0))) / libm::sqrtf(energy.max(1.0));
        for v in x {
            *v *= g;
        }
    });
}

/// Passes over a description of the channels: how many there are.
fn program(b: &mut Bits<'_>) -> usize {
    b.at += 4 + 2 + 4;
    let sounding = b.take(4) + b.take(4) + b.take(4);
    let [bass, data, coupled] = [b.take(2), b.take(3), b.take(4)];
    for bits in [4, 4, 3] {
        if b.take(1) == 1 {
            b.at += bits;
        }
    }
    let mut channels = bass;
    for _ in 0..sounding {
        // One or a pair.
        channels += 1 + b.take(1);
        b.at += 4;
    }
    b.at += (5 * coupled + 4 * (bass + data)) as usize;
    b.at = b.at.next_multiple_of(8);
    let comment = b.take(8) as usize;
    b.at += 8 * comment;
    channels as usize
}

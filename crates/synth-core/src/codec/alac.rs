// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Apple Lossless (ALAC; REQ ENG-12), found in MP4 files: 16, 20, 24 or 32 bits, up to 8 channels (heard as two,
//! [`Place`]).
//!
//! A packet is a list of elements of one or two channels. Each channel is a predictor that learns as it goes, and
//! what it got wrong in a Golomb code that also adapts; two channels may be stored as a mix and a difference.

use super::mp4::{Mixer, Place};
use crate::dsp::fastmath::clamp;
use crate::flac::Bits;

/// The longest packet played (samples per channel); every encoder in use writes 4096.
pub const MAX_PACKET: usize = 8192;

/// The stream's settings (its "magic cookie").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub packet: usize,
    pub bits: u32,
    pub channels: usize,
    pub rate: u32,
    /// How the Golomb code adapts: speed, starting mean, longest code's parameter.
    tuning: [u32; 3],
}

impl Config {
    /// From the 24 bytes of the cookie.
    pub fn read(c: &[u8]) -> Option<Config> {
        let c = c.first_chunk::<24>()?;
        let word = |i: usize| u32::from_be_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
        let config = Config {
            packet: word(0) as usize,
            bits: u32::from(c[5]),
            channels: usize::from(c[9]),
            rate: word(20),
            tuning: [u32::from(c[6]), u32::from(c[7]), u32::from(c[8])],
        };
        let fits = (1..=MAX_PACKET).contains(&config.packet) && (1..=8).contains(&config.channels);
        (fits && matches!(config.bits, 16 | 20 | 24 | 32) && config.rate > 0 && config.tuning[2] < 32).then_some(config)
    }
}

/// The working space: two channels, and the low bits stored apart from them.
pub struct Work<'a> {
    pub a: &'a mut [i32],
    pub b: &'a mut [i32],
}

/// A channel's predictor.
struct Predictor {
    mode: u32,
    shift: u32,
    speed: u32,
    order: usize,
    coefs: [i32; 32],
}

impl Predictor {
    fn read(b: &mut Bits<'_>) -> Predictor {
        let (mode, shift, speed) = (b.take(4), b.take(4), b.take(3));
        let order = b.take(5) as usize;
        let mut coefs = [0; 32];
        for c in coefs.iter_mut().take(order) {
            *c = b.signed(16);
        }
        Predictor {
            mode,
            shift,
            speed,
            order,
            coefs,
        }
    }
}

/// Decodes the packet at the start of `d`, mixed into `out`: the bytes it took and its samples, or `None` (damaged, or
/// cut off).
pub fn packet(c: &Config, d: &[u8], work: &mut Work<'_>, out: &mut Mixer<'_>) -> Option<(usize, usize)> {
    let mut b = Bits { data: d, at: 0 };
    let mut place = Place::new(c.channels);
    let mut samples = c.packet;
    loop {
        let tag = b.take(3);
        match tag {
            0 | 1 | 3 => {
                b.at += 4;
                let pair = tag == 1;
                samples = element(c, &mut b, pair, work)?;
                let scale = 1.0 / (1u64 << (c.bits - 1)) as f32;
                let gains = place.next(pair, tag == 3);
                for (ch, gain) in gains.into_iter().enumerate() {
                    let from: &[i32] = if ch == 0 { work.a } else { work.b };
                    let values = from.iter().take(samples).map(|&v| v as f32 * scale);
                    out.add(values, gain);
                }
            }
            // Data, and filling.
            4 => {
                b.at += 4;
                let aligned = b.take(1) == 1;
                let mut n = b.take(8) as usize;
                if n == 255 {
                    n += b.take(8) as usize;
                }
                if aligned {
                    b.at = b.at.next_multiple_of(8);
                }
                b.at += 8 * n;
            }
            6 => {
                let mut n = b.take(4) as usize;
                if n == 15 {
                    n += b.take(8) as usize;
                    n -= 1;
                }
                b.at += 8 * n;
            }
            7 => break,
            _ => return None,
        }
        if b.over() {
            return None;
        }
    }
    for v in out.out.iter_mut().flat_map(|o| o.iter_mut().take(samples)) {
        *v = clamp(*v, -1.0, 1.0);
    }
    (!b.over()).then_some((b.at.div_ceil(8), samples))
}

/// An element's one or two channels into `work`: their samples.
fn element(c: &Config, b: &mut Bits<'_>, pair: bool, work: &mut Work<'_>) -> Option<usize> {
    b.at += 12;
    let partial = b.take(1) == 1;
    let low_bits = 8 * b.take(2);
    let raw = b.take(1) == 1;
    let n = if partial { b.take(32) as usize } else { c.packet };
    if n > c.packet || low_bits >= c.bits {
        return None;
    }
    let (x, y) = (work.a.get_mut(..n)?, work.b.get_mut(..n)?);
    if raw {
        for (x, y) in x.iter_mut().zip(y.iter_mut()) {
            *x = b.signed(c.bits);
            if pair {
                *y = b.signed(c.bits);
            }
        }
        return (!b.over()).then_some(n);
    }
    let (mix_shift, mix) = (b.take(8), b.signed(8));
    if mix_shift > 31 {
        return None;
    }
    let px = Predictor::read(b);
    let py = if pair { Some(Predictor::read(b)) } else { None };
    // The low bits of all samples come first.
    let mut low = Bits { data: b.data, at: b.at };
    b.at += low_bits as usize * n * if pair { 2 } else { 1 };
    // A difference of two channels takes a bit more.
    let bits = c.bits - low_bits + u32::from(pair);
    channel(c, b, px, bits, x)?;
    if let Some(p) = py {
        channel(c, b, p, bits, y)?;
        if mix != 0 {
            for (x, y) in x.iter_mut().zip(y.iter_mut()) {
                let left = x.wrapping_add(*y).wrapping_sub(mix.wrapping_mul(*y) >> mix_shift);
                (*x, *y) = (left, left.wrapping_sub(*y));
            }
        }
    }
    if low_bits > 0 {
        for (x, y) in x.iter_mut().zip(y.iter_mut()) {
            *x = *x << low_bits | low.take(low_bits) as i32;
            if pair {
                *y = *y << low_bits | low.take(low_bits) as i32;
            }
        }
    }
    Some(n)
}

fn channel(c: &Config, b: &mut Bits<'_>, mut p: Predictor, bits: u32, out: &mut [i32]) -> Option<()> {
    residual(c.tuning, b, p.speed, bits.min(32), out)?;
    if p.mode != 0 {
        sum_up(bits, out);
    }
    if p.order == 31 {
        sum_up(bits, out);
    } else if p.order > 0 {
        predict(&mut p, bits, out);
    }
    Some(())
}

/// Keeps the low `bits` of `v`, as a signed number.
#[inline(always)]
fn wrap(v: i32, bits: u32) -> i32 {
    let s = 32 - bits.min(32);
    v << s >> s
}

/// Each value is the difference from the one before.
fn sum_up(bits: u32, out: &mut [i32]) {
    let mut last = 0i32;
    for v in out {
        last = wrap(last.wrapping_add(*v), bits);
        *v = last;
    }
}

/// The Golomb code's next number, parameter `k`; one too big for it takes `bits`.
#[inline(always)]
fn golomb(b: &mut Bits<'_>, k: u32, bits: u32) -> u32 {
    let ones = b.peek().leading_ones();
    if ones >= 9 {
        b.at += 9;
        return b.take(bits);
    }
    b.at += ones as usize + 1;
    let high = ones * ((1 << k) - 1);
    let v = if k == 0 { 0 } else { b.peek() >> (32 - k) };
    if v >= 2 {
        b.at += k as usize;
        high + v - 1
    } else {
        b.at += k.saturating_sub(1) as usize;
        high
    }
}

fn residual([pb, mean, kb]: [u32; 3], b: &mut Bits<'_>, speed: u32, bits: u32, out: &mut [i32]) -> Option<()> {
    let pb = pb * speed / 4;
    let (mut mean, mut after_run, mut i) = (mean, 0, 0);
    while i < out.len() {
        let k = (31 - ((mean >> 9) + 3).leading_zeros()).min(kb);
        let n = golomb(b, k, bits).wrapping_add(after_run);
        if let Some(v) = out.get_mut(i) {
            let half = (n >> 1).wrapping_add(n & 1) as i32;
            *v = if n & 1 == 1 { half.wrapping_neg() } else { half };
        }
        i += 1;
        mean = pb
            .wrapping_mul(n)
            .wrapping_add(mean)
            .wrapping_sub(pb.wrapping_mul(mean) >> 9);
        if n.wrapping_sub(after_run) > 0xFFFF {
            mean = 0xFFFF;
        }
        after_run = 0;
        if mean < 128 && i < out.len() {
            // Quiet: a run of zeros.
            let k = (mean.leading_zeros() + ((mean + 16) >> 6)).saturating_sub(24).min(kb);
            let run = golomb(b, k, 16) as usize;
            out.get_mut(i..i + run)?.fill(0);
            i += run;
            after_run = u32::from(run < 0xFFFF);
            mean = 0;
        }
        if b.over() {
            return None;
        }
    }
    Some(())
}

/// Each sample guessed from the `order` before it, the weights nudged by which way the guess was wrong.
fn predict(p: &mut Predictor, bits: u32, out: &mut [i32]) {
    let order = p.order;
    let Some(coefs) = p.coefs.get_mut(..order) else { return };
    let (first, _) = out.split_at_mut(out.len().min(order + 1));
    sum_up(bits, first);
    let half = if p.shift > 0 { 1i32 << (p.shift - 1) } else { 0 };
    for i in order + 1..out.len() {
        let (before, rest) = out.split_at_mut(i);
        let Some((&mut top, before)) = before.get_mut(i - order - 1..).and_then(|b| b.split_first_mut()) else {
            return;
        };
        let Some(v) = rest.first_mut() else { return };
        // The newest sample goes with the first weight.
        let sum = (coefs.iter().zip(before.iter().rev()))
            .fold(half, |s, (&c, &x)| s.wrapping_add(c.wrapping_mul(x.wrapping_sub(top))));
        let error = *v;
        *v = wrap(error.wrapping_add(top).wrapping_add(sum >> p.shift), bits);
        let sign = error.signum();
        if sign != 0 {
            let mut left = error;
            for (weight, (c, &x)) in (1..).zip(coefs.iter_mut().rev().zip(before.iter())) {
                let d = top.wrapping_sub(x);
                let s = d.signum() * sign;
                *c = i32::from((*c - s) as i16);
                left = left.wrapping_sub((s.wrapping_mul(d) >> p.shift).wrapping_mul(weight));
                if left.signum() != sign {
                    break;
                }
            }
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Delay lines with fractional (linear) reads, in `f32` or `i16` storage (SPEC §7). Block methods move a whole
//! block at once (no index arithmetic per sample) where the delay allows it.

use super::fastmath::clamp;
use crate::BLOCK;

/// Delay line of `N` samples in `f32`. `read(d)` returns the sample written `d` samples ago (1 ≤ d ≤ N − 1).
#[derive(Clone, Copy, Debug)]
pub struct DelayLine<const N: usize> {
    buf: [f32; N],
    pos: usize,
}

impl<const N: usize> Default for DelayLine<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DelayLine<N> {
    pub const fn new() -> Self {
        DelayLine { buf: [0.0; N], pos: 0 }
    }

    #[inline]
    pub fn write(&mut self, x: f32) {
        self.buf[self.pos] = x;
        self.pos = if self.pos + 1 >= N { 0 } else { self.pos + 1 };
    }

    /// The sample written `delay` samples ago (fractional, linear interpolation; clamped to 1..N−2).
    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        let d = delay.max(1.0).min((N - 2) as f32);
        let whole = d as usize;
        let frac = d - whole as f32;
        let a = self.buf[self.index(whole)];
        let b = self.buf[self.index(whole + 1)];
        a + (b - a) * frac
    }

    /// The sample written exactly `delay` samples ago (1 ≤ delay < N).
    #[inline]
    pub fn read_int(&self, delay: usize) -> f32 {
        self.buf[self.index(delay.clamp(1, N - 1))]
    }

    #[inline]
    fn index(&self, back: usize) -> usize {
        // pos is where the next write goes, so "1 sample ago" is pos − 1.
        if back <= self.pos {
            self.pos - back
        } else {
            self.pos + N - back
        }
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// Writes a block, oldest sample first (the same as `BLOCK` calls of `write`).
    pub fn write_block(&mut self, x: &[f32; BLOCK]) {
        const { assert!(N >= BLOCK) };
        let p = self.pos % N;
        let first = (N - p).min(BLOCK);
        self.buf[p..p + first].copy_from_slice(&x[..first]);
        self.buf[..BLOCK - first].copy_from_slice(&x[first..]);
        self.pos = (p + BLOCK) % N;
    }

    /// Before `write_block`: `out[i]` is what `read_int(delay)` would return just before the block's `i`-th write.
    /// `delay` is clamped to `BLOCK..=N − 1`, so every sample read was written before this block.
    pub fn read_block(&self, delay: usize, out: &mut [f32; BLOCK]) {
        const { assert!(N > BLOCK) };
        let d = delay.clamp(BLOCK, N - 1);
        let start = (self.pos % N + N - d) % N;
        let first = (N - start).min(BLOCK);
        out[..first].copy_from_slice(&self.buf[start..start + first]);
        out[first..].copy_from_slice(&self.buf[..BLOCK - first]);
    }
}

/// The same in `i16` storage (half the memory; −1..1 full scale, values beyond are clipped).
#[derive(Clone, Copy, Debug)]
pub struct DelayLineI16<const N: usize> {
    buf: [i16; N],
    pos: usize,
}

impl<const N: usize> Default for DelayLineI16<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DelayLineI16<N> {
    pub const fn new() -> Self {
        DelayLineI16 { buf: [0; N], pos: 0 }
    }

    #[inline]
    pub fn write(&mut self, x: f32) {
        self.buf[self.pos] = (clamp(x, -1.0, 1.0) * 32767.0) as i16;
        self.pos = if self.pos + 1 >= N { 0 } else { self.pos + 1 };
    }

    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        let d = delay.max(1.0).min((N - 2) as f32);
        let whole = d as usize;
        let frac = d - whole as f32;
        let at = |back: usize| {
            let i = if back <= self.pos {
                self.pos - back
            } else {
                self.pos + N - back
            };
            // Multiply, not divide: a float division takes ~14 cycles on the M33, twice per read.
            f32::from(self.buf[i]) * (1.0 / 32767.0)
        };
        let (a, b) = (at(whole), at(whole + 1));
        a + (b - a) * frac
    }

    pub fn clear(&mut self) {
        self.buf.fill(0);
    }

    /// Writes a block, oldest sample first (the same as `BLOCK` calls of `write`).
    pub fn write_block(&mut self, x: &[f32; BLOCK]) {
        const { assert!(N >= BLOCK) };
        let p = self.pos % N;
        let first = (N - p).min(BLOCK);
        let to_i16 = |v: f32| (clamp(v, -1.0, 1.0) * 32767.0) as i16;
        for (b, &v) in self.buf[p..p + first].iter_mut().zip(&x[..first]) {
            *b = to_i16(v);
        }
        for (b, &v) in self.buf[..BLOCK - first].iter_mut().zip(&x[first..]) {
            *b = to_i16(v);
        }
        self.pos = (p + BLOCK) % N;
    }

    /// After `write_block`: `out[i]` is what `read(delay)` would have returned just after the block's `i`-th write
    /// (`delay` 1 = that sample itself). `delay` is clamped to `1..=N − BLOCK`, so no sample read was overwritten
    /// by the block.
    pub fn read_written_block(&self, delay: usize, out: &mut [f32; BLOCK]) {
        const { assert!(N > BLOCK) };
        let d = delay.clamp(1, N - BLOCK);
        // Sample i of the block went to pos − BLOCK + i; `d` back from it (1 = itself) is pos − BLOCK + i + 1 − d.
        let start = (self.pos % N + 2 * N + 1 - BLOCK - d) % N;
        let first = (N - start).min(BLOCK);
        let to_f32 = |v: i16| f32::from(v) * (1.0 / 32767.0);
        for (o, &v) in out[..first].iter_mut().zip(&self.buf[start..start + first]) {
            *o = to_f32(v);
        }
        for (o, &v) in out[first..].iter_mut().zip(&self.buf[..BLOCK - first]) {
            *o = to_f32(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_by_whole_and_fractional_samples() {
        let mut d = DelayLine::<16>::new();
        for i in 1..=10 {
            d.write(i as f32);
        }
        assert_eq!(d.read_int(1), 10.0);
        assert_eq!(d.read_int(4), 7.0);
        assert!((d.read(2.5) - 8.5).abs() < 1e-6);
        // Wraps around.
        for i in 11..=30 {
            d.write(i as f32);
        }
        assert_eq!(d.read_int(3), 28.0);
        assert!(d.read(100.0).is_finite() && d.read(-5.0).is_finite());
    }

    /// A ramp written so that blocks wrap around the line at different places.
    fn ramp(n: usize) -> [f32; BLOCK] {
        core::array::from_fn(|i| ((n * BLOCK + i) % 977) as f32 / 1000.0 - 0.45)
    }

    #[test]
    fn f32_block_methods_match_per_sample_ones() {
        let (mut a, mut b) = (DelayLine::<100>::new(), DelayLine::<100>::new());
        for n in 0..20 {
            for d in [0, 32, 33, 57, 99, 500] {
                let mut got = [0.0; BLOCK];
                a.read_block(d, &mut got);
                let mut c = b;
                for (i, &g) in got.iter().enumerate() {
                    assert_eq!(g, c.read_int(d.clamp(BLOCK, 99)), "block {n} delay {d} sample {i}");
                    c.write(ramp(n)[i]);
                }
            }
            a.write_block(&ramp(n));
            for &x in &ramp(n) {
                b.write(x);
            }
        }
    }

    #[test]
    fn i16_block_methods_match_per_sample_ones() {
        let (mut a, mut b) = (DelayLineI16::<100>::new(), DelayLineI16::<100>::new());
        for n in 0..20 {
            a.write_block(&ramp(n));
            let mut seen = [[0.0; BLOCK]; 6];
            for (i, &x) in ramp(n).iter().enumerate() {
                b.write(x);
                for (k, d) in [0usize, 1, 2, 31, 50, 68].into_iter().enumerate() {
                    seen[k][i] = b.read(d.clamp(1, 68) as f32);
                }
            }
            for (k, d) in [0usize, 1, 2, 31, 50, 68].into_iter().enumerate() {
                let mut got = [0.0; BLOCK];
                a.read_written_block(d, &mut got);
                assert_eq!(got, seen[k], "block {n} delay {d}");
            }
        }
    }

    #[test]
    fn i16_line_keeps_about_15_bits() {
        let mut d = DelayLineI16::<64>::new();
        for i in 0..40 {
            d.write((i as f32 / 40.0) - 0.5);
        }
        assert!((d.read(1.0) - (39.0 / 40.0 - 0.5)).abs() < 1e-4);
        d.write(5.0);
        assert!((d.read(1.0) - 1.0).abs() < 1e-4, "clipped to full scale");
    }
}

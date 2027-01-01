// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small deterministic random number generator: xorshift32 (DECISIONS D-12).
//!
//! The same seed gives the same numbers on the PC and on the board. Used for noise, sample-and-hold and
//! (later) the generators.

#[derive(Clone, Copy, Debug)]
pub struct Rng(u32);

/// Replaces a seed of 0, which would keep xorshift at 0 for ever.
const ZERO_SEED: u32 = 0x9E37_79B9;

impl Rng {
    pub const fn new(seed: u32) -> Self {
        Rng(if seed == 0 { ZERO_SEED } else { seed })
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// 0 ≤ value < 1, from the top 24 bits.
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }

    /// −1 ≤ value < 1.
    #[inline]
    pub fn next_bipolar(&mut self) -> f32 {
        2.0 * self.next_f32() - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-9
    #[test]
    fn rng_known_sequence() {
        let mut r = Rng::new(1);
        assert_eq!(r.next_u32(), 270_369);
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..1000 {
            assert_eq!(a.next_u32(), b.next_u32());
        }
    }

    // REQ: GEN-9
    #[test]
    fn rng_zero_seed_is_not_stuck() {
        let mut r = Rng::new(0);
        let first = r.next_u32();
        assert_ne!(first, 0);
        assert_ne!(r.next_u32(), first);
    }

    // REQ: GEN-9
    #[test]
    fn rng_ranges_and_mean() {
        let mut r = Rng::new(7);
        let mut sum = 0.0_f32;
        for _ in 0..100_000 {
            let x = r.next_f32();
            assert!((0.0..1.0).contains(&x));
            sum += x;
            let b = r.next_bipolar();
            assert!((-1.0..1.0).contains(&b));
        }
        let mean = sum / 100_000.0;
        assert!((mean - 0.5).abs() < 0.01, "mean {mean}");
    }
}

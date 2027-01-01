// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The generators' random numbers (SPEC §13.6.1, DECISIONS D-17): integer only, so a track is the same everywhere.

use crate::dsp::rng::Rng;

#[derive(Clone, Copy, Debug)]
pub struct GenRng(Rng);

impl GenRng {
    /// Seed with `seq::hash::derive(song_seed, tag(role), i)`: one stream per role and use. The seed is mixed
    /// first: xorshift's first outputs for small seeds are small, so seeds 0–99 would start alike.
    pub const fn new(seed: u32) -> Self {
        GenRng(Rng::new(crate::seq::hash::mix32(seed)))
    }

    pub fn next_u32(&mut self) -> u32 {
        self.0.next_u32()
    }

    /// 0..n (0 when n = 0), without modulo bias.
    pub fn below(&mut self, n: u32) -> u32 {
        ((u64::from(self.next_u32()) * u64::from(n)) >> 32) as u32
    }

    /// True with `percent` % chance.
    pub fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    /// One of `items` (`None` for an empty slice).
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        items.get(self.below(items.len() as u32) as usize)
    }

    /// An index chosen with the given weights (all 0: index 0).
    pub fn weighted(&mut self, weights: &[u8]) -> usize {
        let total: u32 = weights.iter().map(|&w| u32::from(w)).sum();
        let mut r = self.below(total);
        for (i, &w) in weights.iter().enumerate() {
            if r < u32::from(w) {
                return i;
            }
            r -= u32::from(w);
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-5, GEN-9
    #[test]
    fn choices_are_in_range_fair_and_repeatable() {
        let mut a = GenRng::new(7);
        let mut b = GenRng::new(7);
        let mut counts = [0u32; 6];
        for _ in 0..6000 {
            let x = a.below(6);
            assert_eq!(x, b.below(6), "same seed, same numbers");
            counts[x as usize] += 1;
        }
        assert!(counts.iter().all(|&c| (900..=1100).contains(&c)), "{counts:?}");
        assert_eq!(a.below(0), 0);
        let mut w = [0u32; 3];
        for _ in 0..3000 {
            w[a.weighted(&[1, 0, 2])] += 1;
        }
        assert_eq!(w[1], 0, "weight 0 never picked");
        assert!((1800..=2200).contains(&w[2]), "{w:?}");
        assert_eq!(a.pick::<u8>(&[]), None);
    }
}

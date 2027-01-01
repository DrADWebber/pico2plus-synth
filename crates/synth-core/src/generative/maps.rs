// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Chaotic maps (SPEC §13.6.3, REQ GEN-5): logistic and Hénon. Plain `f32` + − × only and denormals flushed by hand
//! (D-17), so they iterate the same on the board and the PC.

use super::rng::GenRng;
use super::{Melody, Rhythm};

/// Denormals → 0 (the board's FPU flushes them, the PC doesn't; D-17).
pub fn flush(v: f32) -> f32 {
    if v.abs() < 1e-30 { 0.0 } else { v }
}

/// `x ← r·x·(1 − x)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Logistic {
    pub x: f32,
    pub r: f32,
}

impl Logistic {
    /// r from chaos: 3.5 (chaos 0, period 4) … 3.999 (chaos 100); x₀ in 0.1..0.9 from `rng`; 64 warm-up steps.
    pub fn new(chaos: u8, rng: &mut GenRng) -> Self {
        let r = (3.5 + 0.5 * f32::from(chaos.min(100)) / 100.0).min(3.999);
        let mut l = Logistic {
            x: 0.1 + 0.8 * rng.below(1000) as f32 / 1000.0,
            r,
        };
        for _ in 0..64 {
            l.step();
        }
        l
    }

    pub fn step(&mut self) -> f32 {
        self.x = flush(self.r * self.x * (1.0 - self.x));
        self.x
    }

    /// `len` steps: a hit when x > `threshold`.
    pub fn rhythm(&mut self, threshold: f32, len: u8) -> Rhythm {
        let mut hits = 0u64;
        for i in 0..len.min(64) {
            if self.step() > threshold {
                hits |= 1 << i;
            }
        }
        Rhythm { hits, accents: 0, len }
    }
}

/// `x ← 1 − a·x² + y`, `y ← b·x` (b = 0.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Henon {
    pub x: f32,
    pub y: f32,
    pub a: f32,
    start: (f32, f32),
}

impl Henon {
    /// a from chaos: 1.0 (chaos 0, periodic) … 1.4 (chaos 100, the classic strange attractor).
    pub fn new(chaos: u8, rng: &mut GenRng) -> Self {
        let start = (0.1 + rng.below(100) as f32 / 1000.0, 0.0);
        Henon {
            x: start.0,
            y: start.1,
            a: 1.0 + 0.4 * f32::from(chaos.min(100)) / 100.0,
            start,
        }
    }

    pub fn step(&mut self) -> (f32, f32) {
        let x = flush(1.0 - self.a * self.x * self.x + self.y);
        self.y = flush(0.3 * self.x);
        self.x = x;
        // Escaped (or NaN): start again.
        if self.x.is_nan() || self.x.abs() > 4.0 {
            (self.x, self.y) = self.start;
        }
        (self.x, self.y)
    }

    /// `len` steps as scale degrees −4..=4 (x ≈ −1.3…1.3).
    pub fn melody(&mut self, len: u8) -> Melody {
        let mut m = Melody::rests(len);
        for d in m.degrees.iter_mut().take(usize::from(len.min(64))) {
            let x = self.step().0 * 3.0;
            // Round half away from zero without libm.
            let r = if x >= 0.0 { (x + 0.5) as i32 } else { (x - 0.5) as i32 };
            *d = r.clamp(-4, 4) as i8;
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest period ≤ 32 of the orbit after warm-up (values equal within 1e-4), or None.
    fn period(r: f32) -> Option<usize> {
        let mut l = Logistic { x: 0.4, r };
        for _ in 0..1000 {
            l.step();
        }
        let xs: Vec<f32> = (0..1000).map(|_| l.step()).collect();
        (1..=32).find(|&p| (0..200).all(|i| (xs[i] - xs[i + p]).abs() < 1e-4))
    }

    // REQ: GEN-5
    #[test]
    fn logistic_has_its_known_periods_and_chaos() {
        assert_eq!(period(3.2), Some(2));
        assert_eq!(period(3.5), Some(4));
        assert_eq!(period(3.9), None);
    }

    // REQ: GEN-5
    #[test]
    fn henon_stays_bounded_at_the_classic_setting() {
        let mut h = Henon::new(100, &mut GenRng::new(3));
        assert!((h.a - 1.4).abs() < 1e-6);
        for _ in 0..10_000 {
            let (x, y) = h.step();
            assert!(x.abs() <= 4.0 && y.abs() <= 4.0 && x.is_finite());
        }
        assert!(h.melody(64).degrees.iter().all(|d| (-4..=4).contains(d)));
    }

    // REQ: GEN-5, GEN-9
    #[test]
    fn denormals_are_flushed_and_seeds_repeat() {
        assert_eq!(flush(f32::MIN_POSITIVE / 2.0), 0.0);
        assert_eq!(flush(-1e-35), 0.0);
        assert_eq!(flush(0.25), 0.25);
        let rhythm = |seed| Logistic::new(80, &mut GenRng::new(seed)).rhythm(0.6, 32);
        assert_eq!(rhythm(1), rhythm(1));
        let distinct = (0..100u32).filter(|&s| !(0..s).any(|k| rhythm(k) == rhythm(s))).count();
        assert!(distinct >= 95, "{distinct} of 100 seeds distinct");
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mandelbrot and Julia orbits as melodies (SPEC §13.6.3, REQ GEN-5): `z ← z² + c`, read step by step. A step is a
//! hit when |z| grows; its degree comes from Re z, an octave lower when Im z < 0; an escape (|z|² > 4) ends the
//! phrase. Plain `f32` arithmetic, denormals flushed (D-17).

use super::maps::flush;
use super::rng::GenRng;
use super::{Melody, Rhythm};

/// Points near the Mandelbrot set's edge whose orbits last ≥ 24 iterations even 0.01 away (checked when chosen).
pub const MANDELBROT: [(f32, f32); 16] = [
    (-0.745, 0.113),
    (-0.75, 0.1),
    (-0.39, 0.59),
    (-0.12, 0.74),
    (-1.25, 0.0),
    (-1.3, 0.0),
    (-0.1, 0.65),
    (-0.77, 0.08),
    (0.28, 0.53),
    (-0.53, 0.6),
    (-1.0, 0.25),
    (0.36, 0.32),
    (-0.2, 0.7),
    (-0.6, 0.42),
    (-1.15, 0.24),
    (-0.48, 0.53),
];

/// Julia constants with connected, curly sets.
pub const JULIA: [(f32, f32); 4] = [(-0.8, 0.156), (0.285, 0.01), (-0.4, 0.6), (-0.7269, 0.1889)];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub z: (f32, f32),
    pub c: (f32, f32),
    pub escaped: bool,
    /// Iterations per phrase step (1–3), and a transposition in scale degrees (−3…3): with only 16 points, most
    /// inside the set where orbits soon settle into the same cycle, these make phrases differ from seed to seed.
    pub stride: u8,
    pub transpose: i8,
    /// A step sounds when |z| grows (the spec's rule) or, seeded, when it shrinks.
    pub on_shrink: bool,
}

impl Orbit {
    pub const fn new(z: (f32, f32), c: (f32, f32)) -> Self {
        Orbit {
            z,
            c,
            escaped: false,
            stride: 1,
            transpose: 0,
            on_shrink: false,
        }
    }

    /// Seeded stride and transposition.
    fn vary(mut self, rng: &mut GenRng) -> Self {
        self.stride = 1 + rng.below(3) as u8;
        self.transpose = rng.below(7) as i8 - 3;
        self.on_shrink = rng.chance(50);
        self
    }

    /// A Mandelbrot orbit (z₀ = 0) of a table point, jittered by up to 0.01, read from a seeded iteration 0–7
    /// (the table's orbits last ≥ 24 iterations, so ≥ 16 remain; without the start, orbits of one point sound alike).
    pub fn mandelbrot(rng: &mut GenRng) -> Self {
        let (cr, ci) = MANDELBROT[rng.below(16) as usize];
        let jitter = |rng: &mut GenRng| (rng.below(201) as f32 - 100.0) / 10_000.0;
        let c = (cr + jitter(rng), ci + jitter(rng));
        let mut o = Orbit::new((0.0, 0.0), c);
        for _ in 0..rng.below(8) {
            o.step();
        }
        o.vary(rng)
    }

    /// A Julia orbit: a table constant, z₀ within 0.5 of the origin.
    pub fn julia(rng: &mut GenRng) -> Self {
        let c = JULIA[rng.below(4) as usize];
        let z = (
            (rng.below(1001) as f32 - 500.0) / 1000.0,
            (rng.below(1001) as f32 - 500.0) / 1000.0,
        );
        Orbit::new(z, c).vary(rng)
    }

    /// One iteration; `None` once escaped.
    pub fn step(&mut self) -> Option<(f32, f32)> {
        if self.escaped {
            return None;
        }
        let (x, y) = self.z;
        self.z = (flush(x * x - y * y + self.c.0), flush(2.0 * x * y + self.c.1));
        let m = self.z.0 * self.z.0 + self.z.1 * self.z.1;
        if m.is_nan() || m > 4.0 {
            self.escaped = true;
            return None;
        }
        Some(self.z)
    }

    /// `len` steps (≤ 64) as a phrase: a hit when |z| grows, degree ((Re z + 2)·7/4) − 3, −7 when Im z < 0.
    pub fn phrase(&mut self, len: u8) -> (Rhythm, Melody) {
        let len = len.min(64);
        let mut r = Rhythm {
            hits: 0,
            accents: 0,
            len,
        };
        let mut m = Melody::rests(len);
        let mut last = self.z.0 * self.z.0 + self.z.1 * self.z.1;
        for i in 0..len {
            for _ in 1..self.stride {
                self.step();
            }
            let Some((x, y)) = self.step() else {
                break;
            };
            let mag = x * x + y * y;
            if (mag > last) != self.on_shrink {
                r.hits |= 1 << i;
                let deg = ((x + 2.0) * 7.0 / 4.0) as i8 - 3 - if y < 0.0 { 7 } else { 0 } + self.transpose;
                m.degrees[usize::from(i)] = deg;
            }
            last = mag;
        }
        (r, m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orbit(c: (f32, f32), n: usize) -> Vec<(f32, f32)> {
        let mut o = Orbit::new((0.0, 0.0), c);
        (0..n).map_while(|_| o.step()).collect()
    }

    // REQ: GEN-5
    #[test]
    fn known_orbits() {
        assert!(
            orbit((0.0, 0.0), 20).iter().all(|&z| z == (0.0, 0.0)),
            "c = 0: constant"
        );
        let two = orbit((-1.0, 0.0), 8);
        assert_eq!(
            two,
            [
                (-1.0, 0.0),
                (0.0, 0.0),
                (-1.0, 0.0),
                (0.0, 0.0),
                (-1.0, 0.0),
                (0.0, 0.0),
                (-1.0, 0.0),
                (0.0, 0.0)
            ],
            "c = −1: period 2"
        );
        // c = 1: 1, 2, then 5 escapes at iteration 3.
        assert_eq!(orbit((1.0, 0.0), 10).len(), 2);
        for c in MANDELBROT {
            assert!(orbit(c, 64).len() >= 16, "{c:?} escapes early");
        }
    }

    // REQ: GEN-5, GEN-9
    #[test]
    fn phrases_repeat_with_their_seed_and_end_at_an_escape() {
        let make = |seed| Orbit::mandelbrot(&mut GenRng::new(seed)).phrase(32);
        assert_eq!(make(4), make(4));
        let distinct = (0..100u32).filter(|&s| !(0..s).any(|k| make(k) == make(s))).count();
        assert!(distinct >= 95, "{distinct} of 100");
        // An escaping orbit rests after its escape.
        let (r, _) = Orbit::new((0.0, 0.0), (1.0, 0.0)).phrase(16);
        assert_eq!(r.hits >> 2, 0);
        assert!(Orbit::julia(&mut GenRng::new(1)).phrase(32).0.hits != 0);
    }
}

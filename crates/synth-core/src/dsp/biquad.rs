// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! RBJ ("Audio EQ Cookbook") biquad filters, transposed direct form II (SPEC §7.4).

use super::fastmath::clamp;
use crate::SAMPLE_RATE;

#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    LowShelf,
    Peak,
    HighShelf,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new()
    }
}

impl Biquad {
    /// Passes the signal unchanged until `set` is called.
    pub const fn new() -> Self {
        Biquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Shelf/peak at `hz` with `gain_db` (±24) and quality `q` (shelves use slope 1, `q` ignored).
    pub fn set(&mut self, kind: Kind, hz: f32, gain_db: f32, q: f32) {
        let a = libm::powf(10.0, clamp(gain_db, -24.0, 24.0) / 40.0);
        let w0 = core::f32::consts::TAU * clamp(hz, 10.0, 0.45 * SAMPLE_RATE) / SAMPLE_RATE;
        let turns = w0 / core::f32::consts::TAU;
        let (cos, sin) = (super::fastmath::cos_cycles(turns), super::fastmath::sin_cycles(turns));
        let (b0, b1, b2, a0, a1, a2) = match kind {
            Kind::Peak => {
                let alpha = sin / (2.0 * clamp(q, 0.1, 10.0));
                (
                    1.0 + alpha * a,
                    -2.0 * cos,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos,
                    1.0 - alpha / a,
                )
            }
            Kind::LowShelf | Kind::HighShelf => {
                // Shelf slope S = 1: alpha = sin/2 · √2.
                let alpha = sin / 2.0 * core::f32::consts::SQRT_2;
                let k = 2.0 * libm::sqrtf(a) * alpha;
                if kind == Kind::LowShelf {
                    (
                        a * ((a + 1.0) - (a - 1.0) * cos + k),
                        2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                        a * ((a + 1.0) - (a - 1.0) * cos - k),
                        (a + 1.0) + (a - 1.0) * cos + k,
                        -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                        (a + 1.0) + (a - 1.0) * cos - k,
                    )
                } else {
                    (
                        a * ((a + 1.0) + (a - 1.0) * cos + k),
                        -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                        a * ((a + 1.0) + (a - 1.0) * cos - k),
                        (a + 1.0) - (a - 1.0) * cos + k,
                        2.0 * ((a - 1.0) - (a + 1.0) * cos),
                        (a + 1.0) - (a - 1.0) * cos - k,
                    )
                }
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

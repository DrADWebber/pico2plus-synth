// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Master 3-band EQ: low shelf 200 Hz, peak 1 kHz, high shelf 5 kHz, ±12 dB (SPEC §7.4, REQ FX-2).

use crate::dsp::biquad::{Biquad, Kind};

#[derive(Clone, Copy, Debug)]
pub struct Eq3 {
    bands: [[Biquad; 3]; 2], // [channel][band]
    gains: [f32; 3],
    flat: bool,
}

impl Default for Eq3 {
    fn default() -> Self {
        Self::new()
    }
}

impl Eq3 {
    pub const fn new() -> Self {
        Eq3 {
            bands: [[Biquad::new(); 3]; 2],
            gains: [0.0; 3],
            flat: true,
        }
    }

    /// Gains in dB for low, mid, high. Coefficients are recomputed only when a gain changes.
    pub fn set(&mut self, low: f32, mid: f32, high: f32) {
        let g = [low, mid, high];
        if g == self.gains {
            return;
        }
        self.gains = g;
        self.flat = g.iter().all(|&x| x == 0.0);
        for ch in self.bands.iter_mut() {
            ch[0].set(Kind::LowShelf, 200.0, low, 0.7);
            ch[1].set(Kind::Peak, 1000.0, mid, 0.7);
            ch[2].set(Kind::HighShelf, 5000.0, high, 0.7);
        }
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        if self.flat {
            return (l, r);
        }
        let mut out = [l, r];
        for (x, ch) in out.iter_mut().zip(self.bands.iter_mut()) {
            for b in ch.iter_mut() {
                *x = b.process(*x);
            }
        }
        (out[0], out[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{db, rms, sine};

    fn gain_db(eq: &mut Eq3, hz: f32) -> f32 {
        let x = sine(hz, 0.5, 0.5);
        let y: Vec<f32> = x.iter().map(|&v| eq.process(v, v).0).collect();
        db(rms(&y[12_000..]) / rms(&x[12_000..]))
    }

    // REQ: FX-2
    #[test]
    fn bands_boost_and_cut_where_they_should() {
        let mut eq = Eq3::new();
        eq.set(6.0, 0.0, 0.0);
        assert!((gain_db(&mut eq, 40.0) - 6.0).abs() < 0.5);
        assert!(gain_db(&mut eq, 5000.0).abs() < 0.5);
        let mut eq = Eq3::new();
        eq.set(0.0, -6.0, 0.0);
        assert!((gain_db(&mut eq, 1000.0) + 6.0).abs() < 0.5);
        assert!(gain_db(&mut eq, 60.0).abs() < 0.5);
        let mut eq = Eq3::new();
        eq.set(0.0, 0.0, 9.0);
        assert!((gain_db(&mut eq, 16_000.0) - 9.0).abs() < 0.7);
        assert!(gain_db(&mut eq, 300.0).abs() < 0.5);
    }

    // REQ: FX-2
    #[test]
    fn flat_is_exact() {
        let mut eq = Eq3::new();
        eq.set(0.0, 0.0, 0.0);
        for x in [0.3_f32, -0.7, 1.0] {
            assert_eq!(eq.process(x, -x), (x, -x));
        }
    }
}

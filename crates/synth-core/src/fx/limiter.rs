// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Master peak limiter (SPEC §7.4, REQ AUD-4): −1 dBFS threshold, instant attack, 100 ms release, no look-ahead.
//!
//! Instant attack because without look-ahead a slower attack lets one-sample peaks (stacked saw edges) through
//! to the hard clip; with it, the output never exceeds the threshold. The synth still hard-clips after it.

/// −1 dBFS.
pub const THRESHOLD: f32 = 0.891_250_9;
/// 1 − exp(−1 / (τ·fs)) for τ = 100 ms at 48 kHz.
const RELEASE: f32 = 0.000_208_311_6;

#[derive(Clone, Copy, Debug)]
pub struct Limiter {
    env: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new()
    }
}

impl Limiter {
    pub const fn new() -> Self {
        Limiter { env: 0.0 }
    }

    /// Limits one stereo frame.
    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        if peak > self.env {
            self.env = peak; // instant attack
        } else {
            self.env += (peak - self.env) * RELEASE;
        }
        let gain = if self.env > THRESHOLD {
            THRESHOLD / self.env
        } else {
            1.0
        };
        (l * gain, r * gain)
    }

    /// Current gain reduction in dB (≤ 0), for meters.
    pub fn reduction_db(&self) -> f32 {
        if self.env > THRESHOLD {
            20.0 * libm::log10f(THRESHOLD / self.env)
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SAMPLE_RATE;
    use crate::testkit::{peak, sine};

    #[test]
    fn release_matches_its_time_constant() {
        // f32 can only compute 1 − exp(−x) for small x to about 1e-7 here.
        assert!((RELEASE - (1.0 - libm::expf(-1.0 / (0.1 * SAMPLE_RATE)))).abs() < 2e-7);
    }

    // REQ: AUD-4
    #[test]
    fn quiet_signals_pass_unchanged() {
        let mut l = Limiter::new();
        for x in sine(440.0, 0.5, 0.5) {
            assert_eq!(l.process(x, -x), (x, -x));
        }
    }

    // REQ: AUD-4
    #[test]
    fn loud_signals_never_pass_the_threshold() {
        let mut l = Limiter::new();
        let out: Vec<f32> = sine(220.0, 4.0, 1.0).iter().map(|&x| l.process(x, x).0).collect();
        assert!(peak(&out) <= THRESHOLD * 1.000_01, "{}", peak(&out));
        assert!(peak(&out[4800..]) >= THRESHOLD * 0.8, "{}", peak(&out[4800..]));
        assert!(l.reduction_db() < -10.0);
    }

    // REQ: AUD-4
    #[test]
    fn gain_recovers_after_the_release() {
        let mut l = Limiter::new();
        for x in sine(220.0, 4.0, 0.2) {
            l.process(x, x);
        }
        for _ in 0..(0.8 * SAMPLE_RATE) as usize {
            l.process(0.0, 0.0);
        }
        let quiet = sine(220.0, 0.5, 0.05);
        let out: Vec<f32> = quiet.iter().map(|&x| l.process(x, x).0).collect();
        assert!((peak(&out) - peak(&quiet)).abs() < 0.01, "{}", peak(&out));
    }
}

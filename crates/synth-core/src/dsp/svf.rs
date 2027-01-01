// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! State-variable resonant filter (SPEC §6.2).
//!
//! A topology-preserving-transform SVF (Simper / Cytomic form) providing
//! low-pass, band-pass, high-pass, and notch outputs at 12 dB/oct.

use crate::SAMPLE_RATE;
use crate::dsp::fastmath::tan_pi_approx;

/// Output of a single `Svf::process` call.
#[derive(Clone, Copy, Debug)]
pub struct SvfOut {
    /// Low-pass output (gain 1/k at the cutoff).
    pub low: f32,
    /// Band-pass output (centre frequency = cutoff).
    pub band: f32,
    /// High-pass output (passes frequencies well above cutoff).
    pub high: f32,
    /// Notch output (rejects the cutoff frequency).
    pub notch: f32,
}

/// Resonant state-variable filter with 12 dB/oct slope.
///
/// Set the coefficients once per block with `set(cutoff_hz, resonance)`,
/// then call `process` once per sample.
#[derive(Clone, Copy, Debug)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
}

impl Default for Svf {
    fn default() -> Self {
        Self::new()
    }
}

impl Svf {
    /// A filter with zeroed state. It outputs silence until `set` is called.
    pub const fn new() -> Self {
        Svf {
            ic1: 0.0,
            ic2: 0.0,
            a1: 1.0,
            a2: 0.0,
            a3: 0.0,
            k: 2.0,
        }
    }

    /// Compute the coefficients for a cutoff (Hz, clamped to
    /// `20.0..=0.45·SAMPLE_RATE`) and resonance (clamped to `0.0..=1.0`).
    ///
    /// Resonance 1 gives k = 0: no damping, the filter rings for ever
    /// (self-oscillation, ENG-2).
    // `max`/`min` rather than `clamp`: clamp passes NaN through, max/min turn it into a bound.
    #[allow(clippy::manual_clamp)]
    pub fn set(&mut self, cutoff_hz: f32, resonance: f32) {
        let cutoff = cutoff_hz.max(20.0).min(0.45_f32 * SAMPLE_RATE);
        let r = resonance.max(0.0).min(1.0);

        let g = tan_pi_approx(cutoff / SAMPLE_RATE);
        let k = 2.0 - 2.0 * r;
        let a1 = 1.0 / (1.0 + g * (g + k));
        self.a1 = a1;
        self.a2 = g * a1;
        self.a3 = g * self.a2;
        self.k = k;
    }

    /// Process one sample and return all four outputs.
    #[inline]
    pub fn process(&mut self, x: f32) -> SvfOut {
        let v3 = x - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;

        let low = v2;
        let band = v1;
        let high = x - self.k * v1 - v2;
        SvfOut {
            low,
            band,
            high,
            notch: low + high,
        }
    }

    /// Zero the filter state (coefficients are kept).
    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BLOCK;

    const AMP: f32 = 0.5;

    fn out_array(o: SvfOut) -> [f32; 4] {
        [o.low, o.band, o.high, o.notch]
    }

    /// Feed a sine of `freq_hz` for 0.5 s, skip the first 0.1 s, and return the
    /// gain of each output (low, band, high, notch) in dB relative to the input.
    fn gains_db(cutoff_hz: f32, resonance: f32, freq_hz: f32) -> [f32; 4] {
        let mut f = Svf::new();
        f.set(cutoff_hz, resonance);
        let samples = (0.5 * SAMPLE_RATE) as usize;
        let skip = (0.1 * SAMPLE_RATE) as usize;
        let mut sum = [0.0_f32; 4];
        let mut sum_in = 0.0_f32;
        let mut phase = 0.0_f32;
        let inc = freq_hz / SAMPLE_RATE;
        for i in 0..samples {
            let x = AMP * crate::dsp::fastmath::sin_cycles(phase);
            phase += inc;
            if phase >= 1.0 {
                phase -= 1.0;
            }
            let y = out_array(f.process(x));
            if i >= skip {
                sum_in += x * x;
                for (s, v) in sum.iter_mut().zip(y) {
                    *s += v * v;
                }
            }
        }
        sum.map(|s| 10.0 * libm::log10f(s.max(1e-30) / sum_in))
    }

    fn assert_near(label: &str, got: f32, want: f32, tol: f32) {
        assert!(
            (got - want).abs() <= tol,
            "{label}: {got:.2} dB, want {want:.1} ± {tol} dB"
        );
    }

    /// Small xorshift PRNG for white noise in −1..1 (dsp::rng doesn't exist yet).
    struct Noise(u32);
    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        }
    }

    /// 20 Hz → 20 kHz → 20 Hz, exponential, over 10 s.
    fn sweep_hz(i: usize) -> f32 {
        let t = i as f32 / SAMPLE_RATE;
        let u = if t < 5.0 { t / 5.0 } else { (10.0 - t) / 5.0 };
        20.0 * libm::powf(1000.0, u)
    }

    // REQ: ENG-2
    #[test]
    fn lowpass_gain_at_cutoff() {
        // Gain at the cutoff is 1/k. r = 1 − 1/√2 gives k = √2 (−3 dB); r = 0 gives k = 2 (−6 dB).
        for (r, want) in [(1.0 - core::f32::consts::FRAC_1_SQRT_2, -3.01_f32), (0.0, -6.02)] {
            for fc in [100.0_f32, 1_000.0, 10_000.0] {
                let g = gains_db(fc, r, fc);
                assert_near(&format!("low r={r} fc={fc}"), g[0], want, 0.5);
            }
        }
    }

    // REQ: ENG-2
    #[test]
    fn lowpass_passes_low_and_cuts_high() {
        assert_near("low 100 Hz", gains_db(1_000.0, 0.0, 100.0)[0], 0.0, 0.5);
        let cut = gains_db(1_000.0, 0.0, 8_000.0)[0];
        assert!(cut < -30.0, "low 8 kHz: {cut:.2} dB, want < −30 dB");
    }

    // REQ: ENG-2
    #[test]
    fn highpass_and_bandpass_and_notch_shapes() {
        let fc = 1_000.0_f32;
        let below = gains_db(fc, 0.0, fc / 10.0);
        let at = gains_db(fc, 0.0, fc);
        let above = gains_db(fc, 0.0, fc * 10.0);
        let [_, band, high, notch] = [0, 1, 2, 3];

        // High-pass: blocks below, 1/k at the cutoff, passes above.
        assert!(below[high] < -30.0, "high at fc/10: {:.2} dB", below[high]);
        assert_near("high at fc", at[high], -6.02, 0.5);
        assert_near("high at 10·fc", above[high], 0.0, 0.5);

        // Band-pass (r = 0): 1/k at the cutoff, well down either side.
        assert!(below[band] < -15.0, "band at fc/10: {:.2} dB", below[band]);
        assert_near("band at fc", at[band], -6.02, 0.5);
        assert!(above[band] < -15.0, "band at 10·fc: {:.2} dB", above[band]);

        // Notch: passes either side, rejects the cutoff.
        assert_near("notch at fc/10", below[notch], 0.0, 0.5);
        assert!(at[notch] < -30.0, "notch at fc: {:.2} dB", at[notch]);
        assert_near("notch at 10·fc", above[notch], 0.0, 0.5);
    }

    // REQ: ENG-2
    #[test]
    fn stable_at_full_resonance_while_sweeping() {
        // At r = 1 the filter is lossless, so the sweep must not add energy: after an
        // impulse, no output ever exceeds the impulse's own size.
        let mut f = Svf::new();
        let samples = (10.0 * SAMPLE_RATE) as usize;
        for i in 0..samples {
            if i % BLOCK == 0 {
                f.set(sweep_hz(i), 1.0);
            }
            let x = if i == 0 { 1.0 } else { 0.0 };
            for v in out_array(f.process(x)) {
                assert!(v.is_finite() && v.abs() <= 1.01, "r=1 sample {i}: {v}");
            }
        }

        // White noise through the same sweep: finite at r = 1 (a lossless resonator
        // integrates noise without limit, so no fixed bound applies there), and
        // bounded just below it.
        for (r, bound) in [(1.0_f32, f32::MAX), (0.99, 100.0)] {
            let mut f = Svf::new();
            let mut noise = Noise(0x1234_5678);
            for i in 0..samples {
                if i % BLOCK == 0 {
                    f.set(sweep_hz(i), r);
                }
                for v in out_array(f.process(noise.next())) {
                    assert!(v.is_finite() && v.abs() < bound, "noise r={r} sample {i}: {v}");
                }
            }
        }
    }

    // REQ: ENG-2
    #[test]
    fn self_oscillates_at_full_resonance() {
        let mut f = Svf::new();
        f.set(1_000.0, 1.0);
        f.process(1.0);
        let start = (0.9 * SAMPLE_RATE) as usize;
        let end = (1.0 * SAMPLE_RATE) as usize;
        let mut sum_sq = 0.0_f32;
        for i in 1..end {
            let low = f.process(0.0).low;
            if i >= start {
                sum_sq += low * low;
            }
        }
        let rms = libm::sqrtf(sum_sq / (end - start) as f32);
        assert!(rms > 0.01, "RMS over 0.9..1.0 s is {rms:.3e}, want > 0.01");
    }

    // REQ: ENG-2
    #[test]
    fn extreme_inputs_are_clamped() {
        for (fc, r) in [(0.0, 2.0), (1e9, -1.0), (f32::NAN, f32::NAN), (-5.0, f32::INFINITY)] {
            let mut f = Svf::new();
            f.set(fc, r);
            for i in 0..1000 {
                let x = if i == 0 { 1.0 } else { 0.0 };
                for v in out_array(f.process(x)) {
                    assert!(v.is_finite(), "set({fc}, {r}) gave {v}");
                }
            }
        }
    }
}

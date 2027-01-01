// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drive + state-variable filter stage shared by the subtractive and wavetable engines (SPEC §6.1, §6.2).

use crate::BLOCK;
use crate::SAMPLE_RATE;
use crate::dsp::fastmath::clamp;
use crate::dsp::svf::Svf;
use crate::modulation::matrix::{Dest, ModValues};
use crate::params::ids;
use crate::patch::Patch;

/// Full resonance (1.0) is mapped to this, not to zero damping: an undamped filter fed a note at its cutoff
/// grows without limit. 0.97 still rings for a long time. (DECISIONS D-15, proposed.)
pub const MAX_RESONANCE: f32 = 0.97;
/// Filter coefficients are recomputed this often within a block, gliding the cutoff in octaves (no zipper noise).
const FILTER_STEP: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterType {
    Lowpass,
    Bandpass,
    Highpass,
    Notch,
}

/// Octaves above 20 Hz (so cutoff = 20 · 2^oct).
fn hz_to_oct(hz: f32) -> f32 {
    libm::log2f(clamp(hz, 20.0, 0.45 * SAMPLE_RATE) / 20.0)
}

#[derive(Clone, Copy, Debug)]
pub struct FilterSection {
    svf: Svf,
    pub filter_type: FilterType,
    pub resonance: f32,
    drive: f32,
    /// Cutoff in octaves above 20 Hz: last block's and this block's, glided across the block.
    cutoff_from: f32,
    pub cutoff_to: f32,
    fresh: bool,
}

impl Default for FilterSection {
    fn default() -> Self {
        Self::new()
    }
}

impl FilterSection {
    pub const fn new() -> Self {
        FilterSection {
            svf: Svf::new(),
            filter_type: FilterType::Lowpass,
            resonance: 0.0,
            drive: 0.0,
            cutoff_from: 10.0,
            cutoff_to: 10.0,
            fresh: true,
        }
    }

    /// At note-on (not legato): clear the filter state; the next block starts at its cutoff without gliding.
    pub fn reset(&mut self) {
        self.svf.reset();
        self.fresh = true;
    }

    /// Once per block. `pitch` is the voice's note (for key tracking from C4).
    pub fn control(&mut self, p: &Patch, m: &ModValues, pitch: f32) {
        self.drive = clamp(p.get(ids::FILTER_DRIVE), 0.0, 1.0);
        self.filter_type = match p.get(ids::FILTER_TYPE) as u8 {
            1 => FilterType::Bandpass,
            2 => FilterType::Highpass,
            3 => FilterType::Notch,
            _ => FilterType::Lowpass,
        };
        self.resonance = clamp(p.get(ids::FILTER_RESONANCE) + m.get(Dest::Resonance), 0.0, 1.0) * MAX_RESONANCE;
        // Patch cutoff, matrix offset (octaves, includes Env2 × env amount), key tracking from C4.
        let keytrack = p.get(ids::FILTER_KEYTRACK) * (pitch - 60.0) / 12.0;
        let oct = hz_to_oct(p.get(ids::FILTER_CUTOFF)) + m.get(Dest::Cutoff) + keytrack;
        self.cutoff_from = if self.fresh { oct } else { self.cutoff_to };
        self.cutoff_to = oct;
        self.fresh = false;
    }

    /// Drive and filter `buf` in place.
    pub fn process(&mut self, buf: &mut [f32; BLOCK]) {
        let gain = 1.0 + 4.0 * self.drive;
        for (k, chunk) in buf.chunks_mut(FILTER_STEP).enumerate() {
            let t = (k + 1) as f32 * FILTER_STEP as f32 / BLOCK as f32;
            let oct = self.cutoff_from + (self.cutoff_to - self.cutoff_from) * t;
            self.svf.set(20.0 * crate::dsp::fastmath::exp2(oct), self.resonance);
            for x in chunk.iter_mut() {
                if self.drive > 0.0 {
                    let y = *x * gain;
                    *x = y / (1.0 + y.abs()) * (1.0 + 1.0 / gain); // soft clip, roughly level-matched
                }
                let f = self.svf.process(*x);
                *x = match self.filter_type {
                    FilterType::Lowpass => f.low,
                    FilterType::Bandpass => f.band,
                    FilterType::Highpass => f.high,
                    FilterType::Notch => f.notch,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::rng::Rng;
    use crate::testkit::sine;

    fn patch(resonance: f32) -> Patch {
        let mut p = Patch::new();
        p.set(ids::FILTER_RESONANCE, resonance);
        p
    }

    // REQ: ENG-2, FX-5
    #[test]
    fn full_resonance_noise_sweep_stays_bounded() {
        // PLAN M2.3: white noise at resonance 1 through a 10 s sweep 20 Hz → 20 kHz → 20 Hz: finite, |y| < 100.
        let p = patch(1.0);
        let mut f = FilterSection::new();
        let mut noise = Rng::new(7);
        let blocks = (10.0 * SAMPLE_RATE) as usize / BLOCK;
        let mut worst = 0.0_f32;
        for b in 0..blocks {
            let u = b as f32 / blocks as f32;
            let tri = if u < 0.5 { 2.0 * u } else { 2.0 - 2.0 * u };
            let mut m = ModValues::new();
            m.values[Dest::Cutoff as usize] = 10.0 * tri - 10.0; // cutoff param is 20 kHz; offset sweeps it down
            f.control(&p, &m, 60.0);
            let mut buf = [0.0; BLOCK];
            for x in buf.iter_mut() {
                *x = noise.next_bipolar();
            }
            f.process(&mut buf);
            for y in buf {
                assert!(y.is_finite());
                worst = worst.max(y.abs());
            }
        }
        assert!(worst < 100.0, "peak {worst}");
    }

    /// A 1 kHz sine through the filter while an LFO sweeps the cutoff 500 Hz … 4 kHz at 3 Hz; returns the error
    /// against a reference that updates the coefficients every sample, in dB relative to the reference.
    fn sweep_error_db() -> f32 {
        let p = patch(0.3);
        let input = sine(1000.0, 0.5, 1.0);
        let oct_at = |n: usize| {
            let lfo = crate::dsp::fastmath::sin_cycles(3.0 * n as f32 / SAMPLE_RATE);
            // 20 kHz × 2^oct: from 500 Hz (−5.32 oct) to 4 kHz (−2.32 oct).
            -3.82 + 1.5 * lfo
        };
        let mut f = FilterSection::new();
        let mut reference = Svf::new();
        let (mut err, mut sig) = (0.0_f32, 0.0_f32);
        for (b, chunk) in input.as_chunks::<BLOCK>().0.iter().enumerate() {
            let mut m = ModValues::new();
            m.values[Dest::Cutoff as usize] = oct_at((b + 1) * BLOCK);
            f.control(&p, &m, 60.0);
            let mut buf = *chunk;
            f.process(&mut buf);
            for (i, (&x, &y)) in chunk.iter().zip(buf.iter()).enumerate() {
                let n = b * BLOCK + i + 1;
                reference.set(20_000.0 * crate::dsp::fastmath::exp2(oct_at(n)), 0.3 * MAX_RESONANCE);
                let r = reference.process(x).low;
                if n > 4800 {
                    err += (y - r) * (y - r);
                    sig += r * r;
                }
            }
        }
        10.0 * libm::log10f(err / sig)
    }

    // REQ: ENG-2, AUD-7
    #[test]
    fn cutoff_sweeps_do_not_zipper() {
        // Measured: −58 dB with the in-block glide, −44 dB if the cutoff only steps once per block.
        let e = sweep_error_db();
        assert!(e < -50.0, "error {e:.1} dB against a per-sample reference");
    }
}

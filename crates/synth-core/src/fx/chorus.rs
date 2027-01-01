// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stereo chorus / flanger (SPEC §7.1, REQ FX-1). Returns only the wet signal (it's a send effect).

use crate::dsp::delay_line::DelayLine;
use crate::dsp::fastmath::{clamp, sin_cycles};
use crate::{BLOCK, SAMPLE_RATE};

/// 1024 samples ≈ 21 ms at 48 kHz.
const LINE: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Chorus,
    Flanger,
}

#[derive(Clone, Copy, Debug)]
pub struct Chorus {
    left: DelayLine<LINE>,
    right: DelayLine<LINE>,
    phase: f32,
    inc: f32,
    mode: Mode,
    depth: f32,
    /// Centre delay in samples.
    delay: f32,
    feedback: f32,
    last: (f32, f32),
}

impl Default for Chorus {
    fn default() -> Self {
        Self::new()
    }
}

impl Chorus {
    pub const fn new() -> Self {
        Chorus {
            left: DelayLine::new(),
            right: DelayLine::new(),
            phase: 0.0,
            inc: 0.0,
            mode: Mode::Chorus,
            depth: 0.5,
            delay: 384.0,
            feedback: 0.0,
            last: (0.0, 0.0),
        }
    }

    /// `rate` Hz (0.05–5), `depth` 0–1, `delay_ms` 1–20 (a quarter of it in flanger mode), `feedback` ±0.9
    /// (flanger only).
    /// Silences the lines (settings and LFO phase are kept).
    pub fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
        self.last = (0.0, 0.0);
    }

    /// As new: silent lines and the LFO back at the start (settings are kept).
    pub fn reset(&mut self) {
        self.clear();
        self.phase = 0.0;
    }

    pub fn set(&mut self, mode: Mode, rate: f32, depth: f32, delay_ms: f32, feedback: f32) {
        self.mode = mode;
        self.inc = clamp(rate, 0.05, 5.0) / SAMPLE_RATE;
        self.depth = clamp(depth, 0.0, 1.0);
        let ms = clamp(delay_ms, 1.0, 20.0) * if mode == Mode::Flanger { 0.25 } else { 1.0 };
        self.delay = ms * 0.001 * SAMPLE_RATE;
        self.feedback = if mode == Mode::Flanger {
            clamp(feedback, -0.9, 0.9)
        } else {
            0.0
        };
    }

    /// The delay (samples) at LFO phase `p`.
    #[inline]
    fn swing(&self, p: f32) -> f32 {
        // Left and right LFOs 90° apart; the delay swings between (1 − depth/2) and (1 + depth/2) of the centre
        // (chorus), or from near 0 up to twice the centre (flanger).
        match self.mode {
            Mode::Chorus => self.delay * (1.0 + 0.5 * self.depth * sin_cycles(p)),
            Mode::Flanger => 1.0 + self.delay * (1.0 + self.depth * sin_cycles(p)),
        }
    }

    /// One block: `input` is the stereo send, `out` gets the wet stereo output (overwritten). The LFO is worked out
    /// at the block's ends and interpolated linearly in between (at 5 Hz the curve is off by < 6e-5 of its swing):
    /// 4 sines per block instead of 64 (PLAN M0.4).
    pub fn process_block(&mut self, input: &[[f32; BLOCK]; 2], out: &mut [[f32; BLOCK]; 2]) {
        let (p0, p1) = (self.phase, self.phase + self.inc * BLOCK as f32);
        let (l0, r0) = (self.swing(p0), self.swing(p0 + 0.25));
        let (dl, dr) = (
            (self.swing(p1) - l0) / BLOCK as f32,
            (self.swing(p1 + 0.25) - r0) / BLOCK as f32,
        );
        for i in 0..BLOCK {
            let t = i as f32;
            let (yl, yr) = (self.left.read(l0 + dl * t), self.right.read(r0 + dr * t));
            self.left.write(input[0][i] + self.feedback * self.last.0);
            self.right.write(input[1][i] + self.feedback * self.last.1);
            self.last = (yl, yr);
            out[0][i] = yl;
            out[1][i] = yr;
        }
        self.phase = if p1 >= 1.0 { p1 - 1.0 } else { p1 };
    }

    /// The per-sample form `process_block` replaced: the reference it is tested against.
    #[cfg(test)]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (dl, dr) = (self.swing(self.phase), self.swing(self.phase + 0.25));
        let (yl, yr) = (self.left.read(dl), self.right.read(dr));
        self.left.write(l + self.feedback * self.last.0);
        self.right.write(r + self.feedback * self.last.1);
        self.last = (yl, yr);
        self.phase += self.inc;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        (yl, yr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{peak, pitch_hz, sine};

    /// `l`/`r` through `process_block`; the stereo output.
    fn run_blocks(c: &mut Chorus, l: &[f32], r: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (mut ol, mut or) = (Vec::new(), Vec::new());
        for (cl, cr) in l.chunks(BLOCK).zip(r.chunks(BLOCK)) {
            let (mut x, mut y) = ([0.0; BLOCK], [0.0; BLOCK]);
            x[..cl.len()].copy_from_slice(cl);
            y[..cr.len()].copy_from_slice(cr);
            let mut out = [[0.0; BLOCK]; 2];
            c.process_block(&[x, y], &mut out);
            ol.extend_from_slice(&out[0][..cl.len()]);
            or.extend_from_slice(&out[1][..cr.len()]);
        }
        (ol, or)
    }

    #[test]
    fn block_processing_matches_the_per_sample_form() {
        // Fastest LFO, full depth, both modes (flanger with feedback); a bright input. The only difference should be
        // the interpolated LFO.
        for (mode, fb) in [(Mode::Chorus, 0.0), (Mode::Flanger, 0.9)] {
            let (mut a, mut b) = (Chorus::new(), Chorus::new());
            a.set(mode, 5.0, 1.0, 20.0, fb);
            b.set(mode, 5.0, 1.0, 20.0, fb);
            let (l, r) = (sine(1234.5, 0.9, 1.0), sine(321.0, 0.5, 1.0));
            let (ol, or) = run_blocks(&mut a, &l, &r);
            let mut worst = 0.0_f32;
            for i in 0..l.len() {
                // The reference gets the exact LFO phase: adding `inc` once per sample drifts by ~5e-4 cycles a
                // second in f32 (measured), 100× more than adding `inc · BLOCK` once per block.
                b.phase = (i as f32 * b.inc).fract();
                let (x, y) = b.process(l[i], r[i]);
                worst = worst.max((x - ol[i]).abs()).max((y - or[i]).abs());
            }
            // Interpolating the LFO moves the delay by < 0.03 samples; with feedback 0.9 the flanger's comb amplifies
            // that up to 10×. Measured: under 1.1 % (chorus) and 1.4 % (flanger) of the output's peak.
            let limit = 0.02 * peak(&ol);
            assert!(worst < limit, "{mode:?}: largest difference {worst} (limit {limit})");
        }
    }

    // REQ: FX-1
    #[test]
    fn chorus_delays_and_wobbles() {
        let mut c = Chorus::new();
        c.set(Mode::Chorus, 1.0, 0.0, 10.0, 0.0); // depth 0: a plain 10 ms delay
        let mut x = vec![0.0; 2000];
        x[0] = 1.0;
        let first = run_blocks(&mut c, &x, &x).0.iter().position(|l| l.abs() > 0.5);
        assert_eq!(first, Some(480));
        // With depth, the delay moves: the output of a steady sine changes its phase over time.
        let mut c = Chorus::new();
        c.set(Mode::Chorus, 2.0, 1.0, 10.0, 0.0);
        let input = sine(500.0, 0.5, 1.0);
        let out = run_blocks(&mut c, &input, &input).0;
        // A moving delay shifts the pitch (Doppler): ±(0.5·depth·2π·rate·delay) ≈ ±6 % here, about ±100 cents.
        let cents: Vec<f32> = out[4800..]
            .as_chunks::<960>()
            .0
            .iter()
            .filter_map(|w| pitch_hz(w))
            .map(|f| crate::dsp::pitch::cents_between(500.0, f))
            .collect();
        let (lo, hi) = cents
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &c| (l.min(c), h.max(c)));
        assert!(hi > 50.0 && lo < -50.0, "pitch range {lo:.0}..{hi:.0} cents");
    }

    // REQ: FX-5
    #[test]
    fn flanger_with_feedback_stays_bounded_and_dies_away() {
        let mut c = Chorus::new();
        c.set(Mode::Flanger, 0.3, 1.0, 20.0, 0.9);
        let noise = sine(1234.5, 0.9, 2.0);
        let inverted: Vec<f32> = noise.iter().map(|&x| -x).collect();
        let out = run_blocks(&mut c, &noise, &inverted).0;
        assert!(out.iter().all(|v| v.is_finite()) && peak(&out) < 10.0);
        let silence = vec![0.0; 96_000];
        let tail = run_blocks(&mut c, &silence, &silence).0;
        assert!(peak(&tail[48_000..]) < 1e-4, "{}", peak(&tail[48_000..]));
    }
}

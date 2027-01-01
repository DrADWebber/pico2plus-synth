// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! 8-line feedback-delay-network reverb (SPEC §7.3, REQ FX-1, FX-5). Wet output only.

use crate::dsp::delay_line::{DelayLine, DelayLineI16};
use crate::dsp::fastmath::clamp;
use crate::{BLOCK, SAMPLE_RATE};

/// Line lengths at size 1, mutually prime, about 23–53 ms. Size scales them down to half.
const LENGTHS: [usize; 8] = [1087, 1283, 1493, 1699, 1913, 2129, 2341, 2557];
const TOTAL: usize = 1087 + 1283 + 1493 + 1699 + 1913 + 2129 + 2341 + 2557;
/// Pre-delay up to 100 ms (i16), plus a block (`read_written_block` needs delay ≤ N − BLOCK).
const PREDELAY: usize = 4_800 + BLOCK + 8;
/// Input diffusion all-passes.
const AP: [usize; 2] = [142, 379];

#[derive(Clone, Copy, Debug)]
pub struct Reverb {
    buf: [f32; TOTAL],
    /// Write position within each line, and each line's current length.
    pos: [usize; 8],
    len: [usize; 8],
    gain: [f32; 8],
    lp: [f32; 8],
    damping: f32,
    predelay: DelayLineI16<PREDELAY>,
    /// Pre-delay in whole samples, 1 (none) … 4,800.
    predelay_d: usize,
    /// The size and decay the line lengths and gains were last computed for (they need 8 `powf`s, so only redo them
    /// when a setting changes, not every block).
    computed: (f32, f32),
    ap1: DelayLine<256>,
    ap2: DelayLine<512>,
}

impl Default for Reverb {
    fn default() -> Self {
        Self::new()
    }
}

/// Where each line starts in `buf`.
const OFFSETS: [usize; 8] = {
    let mut o = [0; 8];
    let mut k = 1;
    while k < 8 {
        o[k] = o[k - 1] + LENGTHS[k - 1];
        k += 1;
    }
    o
};

impl Reverb {
    pub const fn new() -> Self {
        Reverb {
            buf: [0.0; TOTAL],
            pos: [0; 8],
            len: LENGTHS,
            gain: [0.0; 8],
            lp: [0.0; 8],
            damping: 0.0,
            predelay: DelayLineI16::new(),
            predelay_d: 1,
            computed: (f32::NAN, f32::NAN),
            ap1: DelayLine::new(),
            ap2: DelayLine::new(),
        }
    }

    /// Silences the lines and filters (settings are kept).
    pub fn clear(&mut self) {
        self.buf.fill(0.0);
        self.lp = [0.0; 8];
        self.predelay.clear();
        self.ap1.clear();
        self.ap2.clear();
    }

    /// `size` 0–1, `decay` RT60 in seconds (0.2–20), `damping` 0–1 (high frequencies die faster), `predelay_ms`.
    pub fn set(&mut self, size: f32, decay: f32, damping: f32, predelay_ms: f32) {
        self.damping = clamp(damping, 0.0, 1.0);
        // Whole samples: rounded, at least 1 (= no delay).
        self.predelay_d = ((clamp(predelay_ms, 0.0, 100.0) * 0.001 * SAMPLE_RATE + 0.5) as usize).max(1);
        let scale = 0.5 + 0.5 * clamp(size, 0.0, 1.0);
        let rt60 = clamp(decay, 0.2, 20.0);
        if (scale, rt60) == self.computed {
            return;
        }
        self.computed = (scale, rt60);
        for i in 0..8 {
            // At least a block long: `process_block` relies on it (size scales to ≥ half, so ≥ 543 anyway).
            let len = ((LENGTHS[i] as f32 * scale) as usize).clamp(BLOCK, LENGTHS[i]);
            if len != self.len[i] {
                self.len[i] = len;
                self.pos[i] %= len;
            }
            // Gain per pass so the line loses 60 dB in RT60: g = 10^(−3·len / (RT60·fs)).
            self.gain[i] = libm::powf(10.0, -3.0 * len as f32 / (rt60 * SAMPLE_RATE));
        }
    }

    /// One block: `input` is the stereo send, `out` gets the wet stereo output (overwritten).
    pub fn process_block(&mut self, input: &[[f32; BLOCK]; 2], out: &mut [[f32; BLOCK]; 2]) {
        // Input: pre-delay and two Schroeder all-passes (g = 0.6) to diffuse it.
        let mut x: [f32; BLOCK] = core::array::from_fn(|i| 0.5 * (input[0][i] + input[1][i]));
        self.predelay.write_block(&x);
        self.predelay.read_written_block(self.predelay_d, &mut x);
        allpass_block(&mut self.ap1, AP[0], &mut x);
        allpass_block(&mut self.ap2, AP[1], &mut x);
        // The lines. Each is longer than a block, so this block's reads never see its own writes: copy each line's
        // next BLOCK samples out, run the network on the copies, copy them back. No index arithmetic per sample.
        let mut lines = [[0.0_f32; BLOCK]; 8];
        for (k, seg) in lines.iter_mut().enumerate() {
            let (line, p) = self.line(k);
            let first = (line.len() - p).min(BLOCK);
            seg[..first].copy_from_slice(&line[p..p + first]);
            seg[first..].copy_from_slice(&line[..BLOCK - first]);
        }
        let c = 1.0 - 0.8 * self.damping;
        // The Hadamard transform's 1/√8 is folded into the line gains (it is linear).
        let g = self.gain.map(|g| g * HADAMARD_SCALE);
        let mut lp = self.lp;
        for i in 0..BLOCK {
            let mut v = [0.0_f32; 8];
            let mut y = [0.0_f32; 8];
            for k in 0..8 {
                y[k] = lines[k][i];
                lp[k] += (y[k] - lp[k]) * c;
                v[k] = lp[k] * g[k];
            }
            hadamard8(&mut v);
            for (k, seg) in lines.iter_mut().enumerate() {
                seg[i] = if k % 2 == 0 { v[k] + x[i] } else { v[k] - x[i] };
            }
            out[0][i] = 0.35 * (y[0] + y[2] + y[4] + y[6]);
            out[1][i] = 0.35 * (y[1] + y[3] + y[5] + y[7]);
        }
        self.lp = lp;
        for (k, seg) in lines.iter().enumerate() {
            let (line, p) = self.line(k);
            let n = line.len();
            let first = (n - p).min(BLOCK);
            line[p..p + first].copy_from_slice(&seg[..first]);
            line[..BLOCK - first].copy_from_slice(&seg[first..]);
            self.pos[k] = (p + BLOCK) % n;
        }
    }

    /// Line `k`'s samples (its current length) and its write position, which is below the length.
    #[inline]
    fn line(&mut self, k: usize) -> (&mut [f32], usize) {
        let (o, n) = (OFFSETS[k % 8], self.len[k % 8]);
        let p = self.pos[k % 8] % n.max(1);
        (&mut self.buf[o..o + n], p)
    }

    /// The per-sample form `process_block` replaced (PLAN M0.4): the reference it is tested against.
    #[cfg(test)]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.predelay.write(0.5 * (l + r));
        let mut x = self.predelay.read(self.predelay_d as f32);
        // Two Schroeder all-passes (g = 0.6) to diffuse the input.
        x = allpass(&mut self.ap1, AP[0], x);
        x = allpass(&mut self.ap2, AP[1], x);
        // Read the 8 line outputs, damp and scale them.
        let mut y = [0.0_f32; 8];
        let c = 1.0 - 0.8 * self.damping;
        for i in 0..8 {
            let out = self.buf[OFFSETS[i] + self.pos[i]];
            self.lp[i] += (out - self.lp[i]) * c;
            y[i] = out;
        }
        let mut v = [0.0_f32; 8];
        for i in 0..8 {
            v[i] = self.lp[i] * self.gain[i];
        }
        hadamard8(&mut v);
        for x in v.iter_mut() {
            *x *= HADAMARD_SCALE;
        }
        for i in 0..8 {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            self.buf[OFFSETS[i] + self.pos[i]] = v[i] + sign * x;
            self.pos[i] = if self.pos[i] + 1 >= self.len[i] {
                0
            } else {
                self.pos[i] + 1
            };
        }
        let left = 0.35 * (y[0] + y[2] + y[4] + y[6]);
        let right = 0.35 * (y[1] + y[3] + y[5] + y[7]);
        (left, right)
    }
}

/// `allpass` over a block (`d` ≥ BLOCK: the block's reads all come from earlier blocks).
fn allpass_block<const N: usize>(line: &mut DelayLine<N>, d: usize, x: &mut [f32; BLOCK]) {
    let mut delayed = [0.0_f32; BLOCK];
    line.read_block(d, &mut delayed);
    let mut v = [0.0_f32; BLOCK];
    for i in 0..BLOCK {
        v[i] = x[i] + 0.6 * delayed[i];
        x[i] = delayed[i] - 0.6 * v[i];
    }
    line.write_block(&v);
}

/// Schroeder all-pass with gain 0.6 and a delay of `d` samples.
#[cfg(test)]
fn allpass<const N: usize>(line: &mut DelayLine<N>, d: usize, x: f32) -> f32 {
    let delayed = line.read_int(d);
    let v = x + 0.6 * delayed;
    line.write(v);
    delayed - 0.6 * v
}

/// 1/√8: scales the Hadamard transform to keep energy.
const HADAMARD_SCALE: f32 = core::f32::consts::FRAC_1_SQRT_2 * 0.5;

/// In-place 8-point Hadamard transform, unscaled (see `HADAMARD_SCALE`). Written out: the loop form wasn't
/// unrolled and kept the values in memory (PLAN M0.4).
#[inline(always)]
fn hadamard8(v: &mut [f32; 8]) {
    let [a0, a1, a2, a3, a4, a5, a6, a7] = *v;
    let (b0, b1, b2, b3) = (a0 + a1, a0 - a1, a2 + a3, a2 - a3);
    let (b4, b5, b6, b7) = (a4 + a5, a4 - a5, a6 + a7, a6 - a7);
    let (c0, c1, c2, c3) = (b0 + b2, b1 + b3, b0 - b2, b1 - b3);
    let (c4, c5, c6, c7) = (b4 + b6, b5 + b7, b4 - b6, b5 - b7);
    *v = [c0 + c4, c1 + c5, c2 + c6, c3 + c7, c0 - c4, c1 - c5, c2 - c6, c3 - c7];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{decay_time, peak, sine};

    /// `input` (mono, sent to both sides) through `process_block`; the stereo output.
    fn run_blocks(r: &mut Reverb, input: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for chunk in input.chunks(BLOCK) {
            let mut x = [0.0; BLOCK];
            x[..chunk.len()].copy_from_slice(chunk);
            let mut out = [[0.0; BLOCK]; 2];
            r.process_block(&[x, x], &mut out);
            left.extend_from_slice(&out[0][..chunk.len()]);
            right.extend_from_slice(&out[1][..chunk.len()]);
        }
        (left, right)
    }

    fn impulse_response(r: &mut Reverb, seconds: f32) -> Vec<f32> {
        let mut x = vec![0.0; (seconds * SAMPLE_RATE) as usize];
        x[0] = 1.0;
        let (l, rr) = run_blocks(r, &x);
        l.iter().zip(&rr).map(|(a, b)| a + b).collect()
    }

    #[test]
    fn block_processing_matches_the_per_sample_form() {
        // Different left and right sends, settings changed between blocks (line lengths, pre-delay), 1 s.
        let (mut a, mut b) = (Reverb::new(), Reverb::new());
        let (sl, sr) = (sine(321.0, 0.8, 1.0), sine(1234.0, 0.5, 1.0));
        let mut worst = 0.0_f32;
        for (n, (cl, cr)) in sl.chunks(BLOCK).zip(sr.chunks(BLOCK)).enumerate() {
            let size = if n < 700 { 0.4 } else { 0.9 };
            // Pre-delay shorter than a block (0.3 ms = 14 samples), then longer (10 ms).
            let predelay = if n < 400 { 0.3 } else { 10.0 };
            a.set(size, 2.0, 0.4, predelay);
            b.set(size, 2.0, 0.4, predelay);
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            l[..cl.len()].copy_from_slice(cl);
            r[..cr.len()].copy_from_slice(cr);
            let mut out = [[0.0; BLOCK]; 2];
            a.process_block(&[l, r], &mut out);
            for i in 0..cl.len() {
                let (ol, or) = b.process(l[i], r[i]);
                worst = worst.max((ol - out[0][i]).abs()).max((or - out[1][i]).abs());
            }
        }
        assert!(worst < 1e-5, "largest difference {worst}");
    }

    // REQ: FX-1
    #[test]
    fn decay_time_matches_rt60() {
        for rt60 in [1.0_f32, 3.0] {
            let mut r = Reverb::new();
            r.set(0.7, rt60, 0.0, 0.0);
            let ir = impulse_response(&mut r, rt60 * 1.6);
            let t = decay_time(&ir, -60.0).unwrap();
            assert!((t - rt60).abs() < 0.1 * rt60, "RT60 {rt60}: measured {t:.2} s");
        }
    }

    // REQ: FX-1
    #[test]
    fn predelay_delays_the_onset() {
        let mut r = Reverb::new();
        r.set(0.5, 1.0, 0.3, 50.0);
        let ir = impulse_response(&mut r, 0.2);
        let onset = ir.iter().position(|v| v.abs() > 1e-4).unwrap();
        assert!(onset >= 2400, "onset at {onset}");
    }

    // REQ: FX-5
    #[test]
    fn extreme_settings_are_stable_and_silence_returns() {
        let mut r = Reverb::new();
        r.set(1.0, 20.0, 0.0, 100.0);
        let input = sine(321.0, 1.0, 3.0);
        let out = run_blocks(&mut r, &input).0;
        assert!(out.iter().all(|v| v.is_finite()) && peak(&out) < 20.0, "{}", peak(&out));
        let mut r = Reverb::new();
        r.set(0.3, 0.5, 0.5, 0.0);
        let ir = impulse_response(&mut r, 3.0);
        assert!(peak(&ir[96_000..]) < 1e-4, "{}", peak(&ir[96_000..]));
    }
}

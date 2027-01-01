// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stereo delay: time in ms or synced, feedback with damping, ping-pong (SPEC §7.2, REQ FX-1). Wet output only.

use crate::SAMPLE_RATE;
use crate::dsp::delay_line::DelayLineI16;
use crate::dsp::fastmath::clamp;

/// 375 ms per side at 48 kHz (a dotted eighth at 120 BPM), in i16 (2 × 36 KB). Was 500 ms,
/// when the 24 KB went to core 0's stack (DECISIONS D-20, the fallback).
pub const LINE: usize = 18_000;
/// The longest delay time `set` accepts (ms): longer times, also tempo-synced ones, are clamped to it (the line
/// itself reads at most `LINE - 2` samples back, so nothing ever wraps).
pub const MAX_MS: f32 = 375.0;
/// Delay-time changes glide with this one-pole coefficient (τ ≈ 50 ms), so they don't click.
const GLIDE: f32 = 1.0 / (0.05 * SAMPLE_RATE);

#[derive(Clone, Copy, Debug)]
pub struct Delay {
    left: DelayLineI16<LINE>,
    right: DelayLineI16<LINE>,
    /// Current and target delay in samples.
    time: f32,
    target: f32,
    feedback: f32,
    damping: f32,
    pingpong: bool,
    lp: (f32, f32),
}

impl Default for Delay {
    fn default() -> Self {
        Self::new()
    }
}

impl Delay {
    pub const fn new() -> Self {
        Delay {
            left: DelayLineI16::new(),
            right: DelayLineI16::new(),
            time: 18_000.0,
            target: 18_000.0,
            feedback: 0.35,
            damping: 0.3,
            pingpong: false,
            lp: (0.0, 0.0),
        }
    }

    /// Silences the lines (settings are kept).
    pub fn clear(&mut self) {
        self.left.clear();
        self.right.clear();
        self.lp = (0.0, 0.0);
    }

    /// `time_ms` 10–375 (`MAX_MS`), `feedback` 0–0.95, `damping` 0–1 (more = darker repeats).
    pub fn set(&mut self, time_ms: f32, feedback: f32, damping: f32, pingpong: bool) {
        self.target = clamp(time_ms, 10.0, MAX_MS) * 0.001 * SAMPLE_RATE;
        self.feedback = clamp(feedback, 0.0, 0.95);
        self.damping = clamp(damping, 0.0, 1.0);
        self.pingpong = pingpong;
    }

    /// Jump to the target time (at start-up, so the first block doesn't glide).
    pub fn settle(&mut self) {
        self.time = self.target;
    }

    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.time += (self.target - self.time) * GLIDE;
        let (yl, yr) = (self.left.read(self.time), self.right.read(self.time));
        // One-pole low-pass in the feedback path: coefficient 1 (bright) … 0.15 (dark).
        let c = 1.0 - 0.85 * self.damping;
        self.lp.0 += (yl - self.lp.0) * c;
        self.lp.1 += (yr - self.lp.1) * c;
        let (fl, fr) = (self.lp.0 * self.feedback, self.lp.1 * self.feedback);
        if self.pingpong {
            // The input goes to the left; each repeat crosses to the other side.
            self.left.write(0.5 * (l + r) + fr);
            self.right.write(fl);
        } else {
            self.left.write(l + fl);
            self.right.write(r + fr);
        }
        (yl, yr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{max_step, peak, sine};

    fn impulse_response(d: &mut Delay, n: usize) -> Vec<(f32, f32)> {
        (0..n)
            .map(|i| d.process(if i == 0 { 1.0 } else { 0.0 }, if i == 0 { 1.0 } else { 0.0 }))
            .collect()
    }

    // REQ: FX-1
    #[test]
    fn echoes_arrive_on_time_and_fade() {
        let mut d = Delay::new();
        d.set(100.0, 0.5, 0.0, false);
        d.settle();
        let ir = impulse_response(&mut d, 20_000);
        let echoes: Vec<usize> = (0..ir.len()).filter(|&i| ir[i].0 > 0.05).collect();
        assert_eq!(echoes[0], 4800, "first echo after 100 ms");
        assert!((ir[4800].0 - 1.0).abs() < 1e-3);
        assert!(
            (ir[9600].0 - 0.5).abs() < 1e-3,
            "second echo at half level: {}",
            ir[9600].0
        );
        assert!((ir[14_400].0 - 0.25).abs() < 1e-3);
    }

    // REQ: FX-1
    #[test]
    fn ping_pong_alternates_sides() {
        let mut d = Delay::new();
        d.set(50.0, 0.8, 0.0, true);
        d.settle();
        let ir = impulse_response(&mut d, 8_000);
        assert!(
            ir[2400].0 > 0.5 && ir[2400].1.abs() < 1e-3,
            "first echo left: {:?}",
            ir[2400]
        );
        assert!(
            ir[4800].1 > 0.3 && ir[4800].0.abs() < 1e-3,
            "second echo right: {:?}",
            ir[4800]
        );
    }

    // REQ: FX-1, AUD-7
    #[test]
    fn time_changes_glide_without_clicks() {
        let mut d = Delay::new();
        d.set(200.0, 0.3, 0.3, false);
        d.settle();
        let input = sine(300.0, 0.5, 2.0);
        let mut out = Vec::new();
        for (i, &x) in input.iter().enumerate() {
            if i == 48_000 {
                d.set(350.0, 0.3, 0.3, false);
            }
            out.push(d.process(x, x).0);
        }
        let steady = max_step(&out[30_000..47_000]);
        assert!(
            max_step(&out[47_000..]) < 3.0 * steady,
            "{} vs {steady}",
            max_step(&out[47_000..])
        );
    }

    // REQ: FX-1
    #[test]
    fn times_past_375_ms_clamp_to_the_line() {
        // 72 KB of lines (2 × 18,000 i16): the 24 KB saved went to core 0's stack (DECISIONS D-20).
        assert!(
            core::mem::size_of::<Delay>() <= 72_000 + 64,
            "{}",
            core::mem::size_of::<Delay>()
        );
        for ms in [375.0, 500.0, 2000.0, f32::INFINITY] {
            let mut d = Delay::new();
            d.set(ms, 0.0, 0.0, false);
            d.settle();
            let ir = impulse_response(&mut d, 20_000);
            let echoes: Vec<usize> = (0..ir.len()).filter(|&i| ir[i].0 > 0.05).collect();
            assert!(
                !echoes.is_empty() && echoes.iter().all(|&i| (17_997..=18_000).contains(&i)),
                "{ms} ms: echoes at {:?}",
                &echoes[..echoes.len().min(5)]
            );
        }
    }

    // REQ: FX-5
    #[test]
    fn full_feedback_is_bounded_and_damping_shortens_the_tail() {
        let mut d = Delay::new();
        d.set(10.0, 1.0, 0.0, false); // clamped to 0.95
        let input = sine(777.0, 1.0, 3.0);
        let out: Vec<f32> = input.iter().map(|&x| d.process(x, x).0).collect();
        assert!(out.iter().all(|v| v.is_finite()) && peak(&out) <= 1.0);
        let tail = |damping: f32| {
            let mut d = Delay::new();
            d.set(50.0, 0.9, damping, false);
            d.settle();
            let ir = impulse_response(&mut d, 96_000);
            peak(&ir[72_000..].iter().map(|f| f.0).collect::<Vec<_>>())
        };
        assert!(tail(1.0) < 0.1 * tail(0.0));
    }
}

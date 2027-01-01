// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Low-frequency oscillator, worked out once per block (SPEC §5.3, REQ MOD-2).

use crate::dsp::rng::Rng;
use crate::{BLOCK, CONTROL_RATE, SAMPLE_RATE};

const MIN_RATE: f32 = 0.01;
const MAX_RATE: f32 = 50.0;
const MAX_TIME: f32 = 5.0;

/// The order matches the `lfo1.shape` names: sine, triangle, saw, square, sh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    Sine,
    Triangle,
    Saw,
    Square,
    SampleHold,
}

impl LfoShape {
    pub fn from_index(i: u8) -> Option<Self> {
        match i {
            0 => Some(LfoShape::Sine),
            1 => Some(LfoShape::Triangle),
            2 => Some(LfoShape::Saw),
            3 => Some(LfoShape::Square),
            4 => Some(LfoShape::SampleHold),
            _ => None,
        }
    }
}

/// `max`/`min` rather than `f32::clamp`: NaN becomes `lo` instead of passing through.
fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[derive(Clone, Copy, Debug)]
pub struct Lfo {
    phase: f32,
    /// Phase increment per block.
    increment: f32,
    shape: LfoShape,
    retrigger: bool,
    delay_blocks: u32,
    fade_blocks: u32,
    /// Blocks since the last `note_on` (saturating).
    blocks: u32,
    held: f32,
    rng: Rng,
}

impl Lfo {
    /// Sine, 5 Hz, no delay or fade, retrigger on.
    pub const fn new(seed: u32) -> Self {
        Lfo {
            phase: 0.0,
            increment: 5.0 * BLOCK as f32 / SAMPLE_RATE,
            shape: LfoShape::Sine,
            retrigger: true,
            delay_blocks: 0,
            fade_blocks: 0,
            blocks: u32::MAX,
            held: 0.0,
            rng: Rng::new(seed),
        }
    }

    pub fn set_shape(&mut self, s: LfoShape) {
        self.shape = s;
    }

    pub fn set_rate(&mut self, hz: f32) {
        self.increment = clamp(hz, MIN_RATE, MAX_RATE) * BLOCK as f32 / SAMPLE_RATE;
    }

    pub fn set_delay(&mut self, seconds: f32) {
        self.delay_blocks = (clamp(seconds, 0.0, MAX_TIME) * CONTROL_RATE) as u32;
    }

    pub fn set_fade(&mut self, seconds: f32) {
        self.fade_blocks = (clamp(seconds, 0.0, MAX_TIME) * CONTROL_RATE) as u32;
    }

    pub fn set_retrigger(&mut self, on: bool) {
        self.retrigger = on;
    }

    /// Restarts the delay and fade; resets the phase (and picks a new sample-and-hold value) if retrigger is on.
    pub fn note_on(&mut self) {
        self.blocks = 0;
        if self.retrigger {
            self.phase = 0.0;
            self.held = self.rng.next_bipolar();
        }
    }

    /// The value for this block (from the phase before advancing), times the delay/fade gain.
    pub fn advance_block(&mut self) -> f32 {
        let value = self.shape_value() * self.gain();
        self.blocks = self.blocks.saturating_add(1);
        self.phase += self.increment;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.held = self.rng.next_bipolar();
        }
        value
    }

    pub fn phase(&self) -> f32 {
        self.phase
    }

    fn shape_value(&self) -> f32 {
        let p = self.phase;
        match self.shape {
            LfoShape::Sine => crate::dsp::fastmath::sin_cycles(p),
            LfoShape::Triangle => {
                if p < 0.25 {
                    4.0 * p
                } else if p < 0.75 {
                    2.0 - 4.0 * p
                } else {
                    4.0 * p - 4.0
                }
            }
            LfoShape::Saw => 2.0 * p - 1.0,
            LfoShape::Square => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::SampleHold => self.held,
        }
    }

    fn gain(&self) -> f32 {
        if self.blocks < self.delay_blocks {
            0.0
        } else if self.fade_blocks == 0 {
            1.0
        } else {
            ((self.blocks - self.delay_blocks) as f32 / self.fade_blocks as f32).min(1.0)
        }
    }
}

/// The rate in Hz for a `lfo1.sync` index at `bpm`; `None` for index 0 (off) or out of range.
pub fn sync_rate_hz(bpm: f32, sync_index: u8) -> Option<f32> {
    // Beats per cycle, in the order of the lfo1.sync names after "off".
    const BEATS: [f32; 12] = [
        4.0,
        2.0,
        1.0,
        0.5,
        0.25,
        0.125,
        1.5,
        0.75,
        0.375,
        2.0 / 3.0,
        1.0 / 3.0,
        1.0 / 6.0,
    ];
    let beats = BEATS.get(usize::from(sync_index).checked_sub(1)?)?;
    Some(bpm / 60.0 / beats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lfo(shape: LfoShape, hz: f32) -> Lfo {
        let mut l = Lfo::new(1);
        l.set_shape(shape);
        l.set_rate(hz);
        l
    }

    /// Wraps of the phase over `blocks` blocks.
    fn wraps(l: &mut Lfo, blocks: usize) -> usize {
        let mut n = 0;
        for _ in 0..blocks {
            let before = l.phase();
            l.advance_block();
            if l.phase() < before {
                n += 1;
            }
        }
        n
    }

    // REQ: MOD-2
    #[test]
    fn lfo_rate_is_accurate() {
        assert!((wraps(&mut lfo(LfoShape::Sine, 2.0), 15_000) as i32 - 20).abs() <= 1);
        for hz in [0.5_f32, 30.0] {
            let want = hz * 10.0;
            let got = wraps(&mut lfo(LfoShape::Sine, hz), 15_000) as f32;
            assert!(
                (got - want).abs() <= (0.02 * want).max(1.0),
                "{hz} Hz: {got} wraps, want {want}"
            );
        }
    }

    // REQ: MOD-2
    #[test]
    fn lfo_shapes_at_quarter_points() {
        let expect = [
            (LfoShape::Sine, [0.0, 1.0, 0.0, -1.0]),
            (LfoShape::Triangle, [0.0, 1.0, 0.0, -1.0]),
            (LfoShape::Saw, [-1.0, -0.5, 0.0, 0.5]),
        ];
        for (shape, want) in expect {
            let mut l = lfo(shape, 1.5);
            let values: Vec<f32> = (0..1000).map(|_| l.advance_block()).collect();
            for (k, &w) in want.iter().enumerate() {
                let v = values[k * 250];
                assert!((v - w).abs() < 0.01, "{shape:?} block {}: {v}, want {w}", k * 250);
            }
        }
        let mut l = lfo(LfoShape::Square, 1.5);
        let values: Vec<f32> = (0..1000).map(|_| l.advance_block()).collect();
        assert_eq!((values[100], values[600]), (1.0, -1.0));
    }

    // REQ: MOD-2
    #[test]
    fn sample_and_hold_changes_only_at_wraps() {
        let mut l = lfo(LfoShape::SampleHold, 15.0); // 100 blocks per cycle
        let mut changes = 0;
        let mut last = l.advance_block();
        for _ in 1..1000 {
            let before = l.phase();
            let v = l.advance_block();
            if v != last {
                changes += 1;
                // The value is worked out before advancing, so a new value shows one block after the wrap,
                // when the phase is still below one increment (0.01).
                assert!(before < 0.011, "value changed at phase {before}, away from a wrap");
            }
            last = v;
        }
        assert!((9..=10).contains(&changes), "{changes} changes");
    }

    // REQ: MOD-2
    #[test]
    fn sample_and_hold_is_deterministic() {
        let mut a = lfo(LfoShape::SampleHold, 20.0);
        let mut b = lfo(LfoShape::SampleHold, 20.0);
        a.note_on();
        b.note_on();
        for _ in 0..5000 {
            assert_eq!(a.advance_block(), b.advance_block());
        }
    }

    // REQ: MOD-2
    #[test]
    fn delay_and_fade_timing() {
        let mut l = lfo(LfoShape::Square, 0.01);
        l.set_delay(0.5);
        l.set_fade(1.0);
        l.note_on();
        let gains: Vec<f32> = (0..3000).map(|_| l.advance_block().abs()).collect();
        assert!(gains[..749].iter().all(|&g| g == 0.0));
        assert!(gains[751] > 0.0);
        assert!((gains[1500] - 0.5).abs() < 0.01, "{}", gains[1500]);
        assert!(gains[2250..].iter().all(|&g| g == 1.0));
    }

    // REQ: MOD-2
    #[test]
    fn retrigger_resets_phase() {
        let mut l = lfo(LfoShape::Saw, 3.0);
        for _ in 0..123 {
            l.advance_block();
        }
        l.note_on();
        assert_eq!(l.phase(), 0.0);
    }

    // REQ: MOD-2
    #[test]
    fn free_running_keeps_phase() {
        let mut l = lfo(LfoShape::Saw, 3.0);
        l.set_retrigger(false);
        for _ in 0..123 {
            l.advance_block();
        }
        let before = l.phase();
        l.note_on();
        assert_eq!(l.phase(), before);
    }

    // REQ: MOD-2
    #[test]
    fn sync_rates() {
        let close = |a: Option<f32>, b: f32| a.is_some_and(|a| (a - b).abs() < 0.001);
        assert!(close(sync_rate_hz(120.0, 3), 2.0)); // 1/4
        assert!(close(sync_rate_hz(120.0, 1), 0.5)); // 1/1
        assert!(close(sync_rate_hz(120.0, 8), 2.6667)); // 1/8.
        assert!(close(sync_rate_hz(120.0, 11), 6.0)); // 1/8t
        assert_eq!(sync_rate_hz(120.0, 0), None);
        assert_eq!(sync_rate_hz(120.0, 13), None);
    }

    // REQ: MOD-2
    #[test]
    fn values_stay_in_range() {
        for i in 0..5 {
            for hz in [0.01_f32, 50.0, f32::NAN] {
                let mut l = lfo(LfoShape::from_index(i).unwrap(), hz);
                l.note_on();
                for _ in 0..3000 {
                    let v = l.advance_block();
                    assert!(v.is_finite() && v.abs() <= 1.0, "shape {i} {hz} Hz: {v}");
                }
            }
        }
        assert_eq!(LfoShape::from_index(5), None);
    }
}

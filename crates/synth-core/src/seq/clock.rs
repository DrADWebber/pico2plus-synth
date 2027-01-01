// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sequencer's clock (SPEC §13.3, REQ GEN-2): integer ticks and samples only, so it never drifts and is the same
//! on every CPU. Internal clock; MIDI clock send/follow come with PLAN M7.9.

/// Ticks per quarter note.
pub const PPQN: u32 = 960;
/// One 1/16 step.
pub const STEP_TICKS: u32 = PPQN / 4;
/// One 4/4 bar.
pub const BAR_TICKS: u32 = 4 * PPQN;
/// 60 s × 48,000 samples × 100 (tempo is in 1/100 BPM).
const SAMPLES_TICKS: u64 = 288_000_000;
pub const MIN_BPM_CENTI: u32 = 4_000;
pub const MAX_BPM_CENTI: u32 = 24_000;

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    bpm_centi: u32,
    swing_permille: u16,
    /// The sample at which `anchor_tick` fell; tick ↔ sample is linear from there at the current tempo.
    anchor_sample: u64,
    anchor_tick: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    /// 120 BPM, straight.
    pub const fn new() -> Self {
        Clock {
            bpm_centi: 12_000,
            swing_permille: 500,
            anchor_sample: 0,
            anchor_tick: 0,
        }
    }

    pub fn bpm_centi(&self) -> u32 {
        self.bpm_centi
    }

    /// Tick `tick` falls at sample `sample` from now on (start, song position).
    pub fn anchor(&mut self, tick: u64, sample: u64) {
        self.anchor_tick = tick;
        self.anchor_sample = sample;
    }

    /// The first sample at or after tick `t` (`t` ≥ the anchor tick; earlier ticks give the anchor sample).
    pub fn sample_of(&self, t: u64) -> u64 {
        let dt = t.saturating_sub(self.anchor_tick);
        let per = u64::from(self.bpm_centi) * u64::from(PPQN);
        self.anchor_sample + (dt * SAMPLES_TICKS).div_ceil(per)
    }

    /// The tick at sample `s` (rounded down; samples before the anchor give the anchor tick).
    pub fn tick_at(&self, s: u64) -> u64 {
        let ds = s.saturating_sub(self.anchor_sample);
        self.anchor_tick + ds * u64::from(self.bpm_centi) * u64::from(PPQN) / SAMPLES_TICKS
    }

    /// New tempo (1/100 BPM, clamped to 40–240 BPM) from tick `at` on: re-anchored there, so nothing jumps.
    pub fn set_tempo(&mut self, bpm_centi: u32, at: u64) {
        let sample = self.sample_of(at);
        self.anchor(at, sample);
        self.bpm_centi = bpm_centi.clamp(MIN_BPM_CENTI, MAX_BPM_CENTI);
    }

    /// Swing in ‰ (500 straight … 750), clamped.
    pub fn set_swing(&mut self, permille: u16) {
        self.swing_permille = permille.clamp(500, 750);
    }

    /// How late the odd 1/16 steps are: 0 (straight) … 120 ticks.
    pub fn swing_ticks(&self) -> u32 {
        (u32::from(self.swing_permille) - 500) * 480 / 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-2
    #[test]
    fn ticks_and_samples_are_exact_and_do_not_drift() {
        let mut c = Clock::new();
        c.set_tempo(12_800, 0); // 128 BPM: a bar is 1.875 s = 90,000 samples
        assert_eq!(c.sample_of(u64::from(BAR_TICKS)), 90_000);
        // After 10,000 bars (~5 hours) still exact.
        assert_eq!(c.sample_of(10_000 * u64::from(BAR_TICKS)), 900_000_000);
        // tick_at inverts sample_of (floor): the tick of a step's sample is the step's tick.
        for t in [1u64, 239, 240, 12_345, 9_600_000] {
            let s = c.sample_of(t);
            assert_eq!(c.tick_at(s), t, "tick {t}");
            assert!(c.tick_at(s - 1) < t);
        }
    }

    // REQ: GEN-2
    #[test]
    fn tempo_changes_re_anchor_without_a_jump() {
        let mut c = Clock::new();
        let bar = u64::from(BAR_TICKS);
        let at = c.sample_of(bar); // 120 BPM: 96,000
        assert_eq!(at, 96_000);
        c.set_tempo(6_000, bar); // 60 BPM from bar 1
        assert_eq!(c.sample_of(bar), 96_000, "no jump at the change");
        assert_eq!(c.sample_of(2 * bar), 96_000 + 192_000);
        c.set_tempo(1, 2 * bar);
        assert_eq!(c.bpm_centi(), MIN_BPM_CENTI, "clamped");
    }

    // REQ: GEN-2
    #[test]
    fn swing_delays_odd_steps_up_to_a_triplet_and_more() {
        let mut c = Clock::new();
        assert_eq!(c.swing_ticks(), 0);
        c.set_swing(667);
        assert_eq!(c.swing_ticks(), 80); // 2/3 of an 1/8: the triplet feel
        c.set_swing(900);
        assert_eq!(c.swing_ticks(), 120); // clamped to 75 %
    }
}

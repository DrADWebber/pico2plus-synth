// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! ADSR envelope generator (SPEC §5.3, REQ MOD-1).

use crate::{BLOCK, SAMPLE_RATE};

const MIN_TIME: f32 = 0.0005;
const MAX_TIME: f32 = 20.0;
/// Attack aims this far above the peak so that it reaches the peak at the attack time (SPEC §5.3).
const OVERSHOOT: f32 = 1.2;
/// ln 6: the attack time constant is attack / ln 6.
const LN_6: f32 = 1.791_759_5;
/// ln 1000: decay and release times are to −60 dB, so their time constant is time / ln 1000.
const LN_1000: f32 = 6.907_755;
/// Decay ends (becomes Sustain) and release ends (becomes Idle) within this distance of the target (−80 dB).
const END_DISTANCE: f32 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// One stage's one-pole curve: `y += (target − y) · c` per sample.
#[derive(Clone, Copy, Debug)]
struct Curve {
    /// Per-sample coefficient `c`.
    c: f32,
    /// `(1 − c)^BLOCK`, for whole blocks in `advance_block`.
    keep_block: f32,
    /// The time it was made for (NaN: none yet), so setting the same time again costs nothing: every note-on sets
    /// a voice's envelopes from its patch (an FM voice's 7, 2 libm calls a stage), ~1,000–2,000 cycles each on the
    /// board, most of a step's event time when only the notes change.
    seconds: f32,
}

impl Curve {
    const fn zero() -> Self {
        Curve {
            c: 0.0,
            keep_block: 1.0,
            seconds: f32::NAN,
        }
    }

    /// Curve whose time constant is `seconds / ln_factor`.
    fn new(seconds: f32, ln_factor: f32) -> Self {
        #[cfg(test)]
        tests::CURVES_MADE.with(|n| n.set(n.get() + 1));
        let t = clamp(seconds, MIN_TIME, MAX_TIME);
        let keep = libm::expf(-ln_factor / (t * SAMPLE_RATE)); // 1 − c
        Curve {
            c: 1.0 - keep,
            keep_block: libm::powf(keep, BLOCK as f32),
            seconds,
        }
    }

    /// Whole samples needed for the distance to the target to shrink from `from` to `to` (both > 0).
    fn samples_to_shrink(&self, from: f32, to: f32) -> f32 {
        if from <= to {
            return 0.0;
        }
        // (1 − c)^k = to / from  →  k = ln(to / from) / ln(1 − c). Round up: the stage ends on that sample.
        libm::ceilf(libm::logf(to / from) / libm::logf(1.0 - self.c))
    }

    /// `(1 − c)^n` for a part of a block.
    fn keep(&self, n: f32) -> f32 {
        libm::powf(1.0 - self.c, n)
    }
}

/// `max`/`min` rather than `f32::clamp`: NaN becomes `lo` instead of passing through.
fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

#[derive(Clone, Copy, Debug)]
pub struct Env {
    stage: Stage,
    value: f32,
    /// Peak of the current note (the `level` given to `gate_on`).
    level: f32,
    sustain: f32,
    attack: Curve,
    decay: Curve,
    release: Curve,
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

impl Env {
    /// Idle, value 0. Call the `set_*` methods before use (a `const fn` can't compute the curves).
    pub const fn new() -> Self {
        Env {
            stage: Stage::Idle,
            value: 0.0,
            level: 0.0,
            sustain: 0.7,
            attack: Curve::zero(),
            decay: Curve::zero(),
            release: Curve::zero(),
        }
    }

    /// An envelope with the default times of the task (0.01 / 0.3 / 0.7 / 0.5).
    pub fn with_defaults() -> Self {
        let mut e = Self::new();
        e.set_attack(0.01);
        e.set_decay(0.3);
        e.set_sustain(0.7);
        e.set_release(0.5);
        e
    }

    pub fn set_attack(&mut self, seconds: f32) {
        if self.attack.seconds != seconds {
            self.attack = Curve::new(seconds, LN_6);
        }
    }

    pub fn set_decay(&mut self, seconds: f32) {
        if self.decay.seconds != seconds {
            self.decay = Curve::new(seconds, LN_1000);
        }
    }

    pub fn set_sustain(&mut self, level: f32) {
        self.sustain = clamp(level, 0.0, 1.0);
    }

    pub fn set_release(&mut self, seconds: f32) {
        if self.release.seconds != seconds {
            self.release = Curve::new(seconds, LN_1000);
        }
    }

    /// Start (or restart) the attack from the current value. `level` (0–1) is the peak.
    pub fn gate_on(&mut self, level: f32) {
        self.level = clamp(level, 0.0, 1.0);
        self.stage = Stage::Attack;
    }

    /// Start the release from the current value (any stage except Idle).
    pub fn gate_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    fn sustain_level(&self) -> f32 {
        self.sustain * self.level
    }

    /// Advance one sample and return the new value.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                let aim = OVERSHOOT * self.level;
                self.value += (aim - self.value) * self.attack.c;
                if self.value >= self.level {
                    self.value = self.level;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay | Stage::Sustain => {
                let s = self.sustain_level();
                self.value += (s - self.value) * self.decay.c;
                if self.stage == Stage::Decay && (self.value - s).abs() < END_DISTANCE {
                    self.value = s;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Release => {
                self.value -= self.value * self.release.c;
                if self.value < END_DISTANCE {
                    self.value = 0.0;
                    self.stage = Stage::Idle;
                }
            }
        }
        self.value
    }

    /// Fill a block with per-sample values (for the amp envelope).
    pub fn next_block(&mut self, out: &mut [f32; BLOCK]) {
        // Settled (idle, or sustaining exactly at the level): every tick would return the same value.
        let settled = match self.stage {
            Stage::Idle => true,
            Stage::Sustain => self.value == self.sustain_level(),
            _ => false,
        };
        if settled {
            out.fill(self.value);
            return;
        }
        for o in out.iter_mut() {
            *o = self.tick();
        }
    }

    /// Advance `BLOCK` samples at once and return the value at the end (control-rate envelopes).
    ///
    /// Gives the same result as `BLOCK` calls of `tick()` (to within float rounding): when a stage ends inside
    /// the block, it jumps to that exact sample, changes stage, and carries on with the samples that are left.
    pub fn advance_block(&mut self) -> f32 {
        let mut left = BLOCK as f32;
        while left > 0.0 {
            match self.stage {
                Stage::Idle => return self.value,
                Stage::Attack => {
                    let aim = OVERSHOOT * self.level;
                    // The distance to `aim` must shrink from (aim − value) to (aim − level).
                    let k = self.attack.samples_to_shrink(aim - self.value, aim - self.level);
                    if k <= left {
                        self.value = self.level;
                        self.stage = Stage::Decay;
                        left -= k;
                    } else {
                        self.value = aim + (self.value - aim) * self.step_keep(self.attack, left);
                        left = 0.0;
                    }
                }
                Stage::Decay => {
                    let s = self.sustain_level();
                    let k = self.decay.samples_to_shrink((self.value - s).abs(), END_DISTANCE);
                    if k <= left {
                        self.value = s;
                        self.stage = Stage::Sustain;
                        left -= k;
                    } else {
                        self.value = s + (self.value - s) * self.step_keep(self.decay, left);
                        left = 0.0;
                    }
                }
                Stage::Sustain => {
                    let s = self.sustain_level();
                    self.value = s + (self.value - s) * self.step_keep(self.decay, left);
                    left = 0.0;
                }
                Stage::Release => {
                    let k = self.release.samples_to_shrink(self.value, END_DISTANCE);
                    if k <= left {
                        self.value = 0.0;
                        self.stage = Stage::Idle;
                        left = 0.0;
                    } else {
                        self.value *= self.step_keep(self.release, left);
                        left = 0.0;
                    }
                }
            }
        }
        self.value
    }

    /// `(1 − c)^n`, using the precomputed value for a whole block.
    fn step_keep(&self, curve: Curve, n: f32) -> f32 {
        if n == BLOCK as f32 {
            curve.keep_block
        } else {
            curve.keep(n)
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn is_idle(&self) -> bool {
        self.stage == Stage::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    std::thread_local! {
        /// `Curve::new` calls on this test's thread (each is an `expf` and a `powf`).
        pub(super) static CURVES_MADE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    // REQ: AUD-2, MOD-1
    #[test]
    fn setting_the_same_times_again_computes_nothing_and_changes_nothing() {
        let made = || CURVES_MADE.with(|n| n.get());
        let mut e = env(0.01, 0.3, 0.7, 0.5);
        let first = made();
        // A note-on sets every envelope from the patch: the same times again cost no curve.
        for _ in 0..5 {
            e.set_attack(0.01);
            e.set_decay(0.3);
            e.set_release(0.5);
        }
        assert_eq!(made(), first, "no curve made again for unchanged times");
        e.set_decay(0.2);
        assert_eq!(made(), first + 1, "a new time makes its curve");
        // NaN (a broken setting) never matches, so it is clamped as before rather than cached.
        e.set_release(f32::NAN);
        e.set_release(f32::NAN);
        assert_eq!(made(), first + 3);
        // And the curves are the ones a fresh envelope makes for the same times.
        let mut fresh = env(0.01, 0.2, 0.7, f32::NAN);
        e.gate_on(1.0);
        fresh.gate_on(1.0);
        for _ in 0..20_000 {
            assert_eq!(e.tick(), fresh.tick());
        }
        e.gate_off();
        fresh.gate_off();
        for _ in 0..2_000 {
            assert_eq!(e.tick(), fresh.tick());
        }
    }

    fn env(a: f32, d: f32, s: f32, r: f32) -> Env {
        let mut e = Env::new();
        e.set_attack(a);
        e.set_decay(d);
        e.set_sustain(s);
        e.set_release(r);
        e
    }

    /// Calls `tick()` until `cond(value)` holds; returns how many calls that took, or None after `max`.
    fn samples_until(e: &mut Env, max: usize, cond: impl Fn(f32) -> bool) -> Option<usize> {
        (1..=max).find(|_| cond(e.tick()))
    }

    /// `samples` must be within 2 % of `want_s` seconds, or within 1 sample for very short times.
    fn assert_time(label: &str, samples: usize, want_s: f32) {
        let want = want_s * SAMPLE_RATE;
        let tol = (0.02 * want).max(1.0);
        assert!(
            (samples as f32 - want).abs() <= tol,
            "{label}: {samples} samples, want {want} ± {tol}"
        );
    }

    fn ticks(e: &mut Env, n: usize) {
        for _ in 0..n {
            e.tick();
        }
    }

    #[test]
    fn next_block_equals_ticks_in_every_stage() {
        let (mut a, mut b) = (Env::with_defaults(), Env::with_defaults());
        for e in [&mut a, &mut b] {
            e.set_attack(0.01);
            e.set_decay(0.05);
            e.set_sustain(0.6);
            e.set_release(0.05);
            e.gate_on(1.0);
        }
        for block in 0..400 {
            if block == 250 {
                a.gate_off();
                b.gate_off();
            }
            let mut out = [0.0; BLOCK];
            b.next_block(&mut out);
            for o in out {
                assert_eq!(o, a.tick(), "block {block}");
            }
        }
    }

    // REQ: MOD-1
    #[test]
    fn attack_reaches_peak_at_attack_time() {
        for a in [0.001_f32, 0.1, 5.0] {
            let mut e = env(a, 0.3, 0.7, 0.5);
            e.gate_on(1.0);
            let n = samples_until(&mut e, (a * SAMPLE_RATE * 2.0) as usize + 10, |v| v >= 1.0).unwrap();
            assert_time(&format!("attack {a}"), n, a);
        }
    }

    // REQ: MOD-1
    #[test]
    fn attack_never_overshoots() {
        for level in [1.0_f32, 0.5] {
            let mut e = env(0.01, 0.3, 0.7, 0.5);
            e.gate_on(level);
            for _ in 0..48_000 {
                assert!(e.tick() <= level);
            }
        }
    }

    // REQ: MOD-1
    #[test]
    fn decay_time_is_minus_60_db() {
        let mut e = env(0.0005, 0.2, 0.0, 0.5);
        e.gate_on(1.0);
        samples_until(&mut e, 1000, |v| v >= 1.0).unwrap();
        let n = samples_until(&mut e, 48_000, |v| v < 0.001).unwrap();
        assert_time("decay", n, 0.2);
    }

    // REQ: MOD-1
    #[test]
    fn sustain_holds() {
        let mut e = env(0.01, 0.1, 0.6, 0.5);
        e.gate_on(0.9);
        ticks(&mut e, 96_000);
        assert!((e.value() - 0.54).abs() < 0.001);
        assert_eq!(e.stage(), Stage::Sustain);
    }

    // REQ: MOD-1
    #[test]
    fn release_time_and_idle() {
        let start = || {
            let mut e = env(0.0005, 0.01, 1.0, 0.3);
            e.gate_on(1.0);
            ticks(&mut e, 4800);
            e.gate_off();
            e
        };
        let mut e = start();
        let n = samples_until(&mut e, 48_000, |v| v < 0.001).unwrap();
        assert_time("release", n, 0.3);

        let mut e = start();
        let mut steps = 0;
        while !e.is_idle() {
            e.tick();
            steps += 1;
        }
        assert!(
            (steps as f32) <= (0.3 * 4.0 / 3.0 + 0.01) * SAMPLE_RATE,
            "idle after {steps} samples"
        );
    }

    // REQ: MOD-1
    #[test]
    fn release_from_attack_has_no_jump() {
        let mut e = env(0.1, 0.3, 0.7, 0.5);
        e.gate_on(1.0);
        ticks(&mut e, 1000);
        let before = e.value();
        e.gate_off();
        assert!((e.tick() - before).abs() < 0.01);
    }

    // REQ: MOD-1
    #[test]
    fn retrigger_during_release_has_no_jump() {
        let mut e = env(0.01, 0.1, 0.6, 0.5);
        e.gate_on(1.0);
        ticks(&mut e, 48_000);
        assert_eq!(e.stage(), Stage::Sustain);
        e.gate_off();
        ticks(&mut e, 2000);
        let before = e.value();
        e.gate_on(1.0);
        assert!((e.tick() - before).abs() < 0.01);
        assert_eq!(e.stage(), Stage::Attack);
    }

    // REQ: MOD-1
    #[test]
    fn velocity_level_scales_peak_and_sustain() {
        let mut e = env(0.01, 0.1, 0.6, 0.5);
        e.gate_on(0.5);
        let mut highest = 0.0_f32;
        for _ in 0..96_000 {
            highest = highest.max(e.tick());
        }
        assert!((highest - 0.5).abs() <= 1e-6, "peak {highest}");
        assert!((e.value() - 0.3).abs() < 0.001);
    }

    // REQ: MOD-1
    #[test]
    fn set_release_during_attack_does_not_change_attack() {
        let mut a = env(0.1, 0.3, 0.7, 0.5);
        let mut b = env(0.1, 0.3, 0.7, 0.5);
        a.gate_on(1.0);
        b.gate_on(1.0);
        b.set_release(0.001);
        for _ in 0..2000 {
            assert_eq!(a.tick(), b.tick());
        }
    }

    // REQ: MOD-1
    #[test]
    fn advance_block_matches_tick() {
        for (a, d, s, r) in [(0.01, 0.2, 0.5, 0.3), (0.0005, 0.05, 0.0, 0.01), (0.3, 0.001, 0.8, 2.0)] {
            let mut x = env(a, d, s, r);
            let mut y = env(a, d, s, r);
            x.gate_on(0.8);
            y.gate_on(0.8);
            let blocks = 48_000 / BLOCK;
            for b in 0..blocks {
                if b == blocks / 2 {
                    x.gate_off();
                    y.gate_off();
                }
                let mut v = 0.0;
                for _ in 0..BLOCK {
                    v = x.tick();
                }
                let w = y.advance_block();
                assert!((v - w).abs() < 0.001, "{a} {d} {s} {r} block {b}: {v} vs {w}");
                assert_eq!(x.stage(), y.stage(), "block {b}");
            }
        }
    }

    // REQ: MOD-1
    #[test]
    fn new_is_silent_and_safe() {
        let mut e = Env::new();
        e.gate_on(1.0);
        for _ in 0..1000 {
            let v = e.tick();
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
        }
        for _ in 0..10 {
            let v = e.advance_block();
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
        }
    }

    // REQ: MOD-1, AUD-6
    #[test]
    fn extreme_settings_are_finite() {
        for t in [0.0_f32, -1.0, 1e9, f32::NAN] {
            for s in [-1.0_f32, 2.0, f32::NAN] {
                let mut e = env(t, t, s, t);
                e.gate_on(1.0);
                for i in 0..2000 {
                    if i == 1000 {
                        e.gate_off();
                    }
                    let v = e.tick();
                    assert!(v.is_finite() && (0.0..=1.0).contains(&v), "t={t} s={s}: {v}");
                    let w = e.advance_block();
                    assert!(w.is_finite() && (0.0..=1.0).contains(&w), "t={t} s={s}: {w}");
                }
            }
        }
    }
}

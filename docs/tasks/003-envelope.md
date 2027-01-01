## Task: ADSR envelope  (PLAN M1.3, first item) — version 2

### Goal
The envelope generator used three times per voice (amp, filter, mod).

**This replaces the first version of task 003.** A first attempt exists in
`crates/synth-core/src/modulation/env.rs`. **Throw it away**: replace the whole file with the code below plus
the tests listed here. Do not try to repair the old code.

### Why version 2 (read this)
The first attempt failed for three reasons. Don't repeat them:
1. The attack must aim at **1.2 × level** and **stop at level**. Aiming at `min(1.2 × level, 1.0)` and stopping
   "near" it is wrong: the curve then only creeps towards the peak and misses the attack time.
2. Each stage has **its own coefficient** (attack, decay, release). One shared `coeff` field means `set_release()`
   during an attack changes the attack.
3. `advance_block()` must give the same values as 32 calls of `tick()`. Changing stage only at the end of a block
   is not good enough (the first version of this task said it was; that was wrong). The code below jumps to the
   exact sample where a stage ends and carries on with the samples left in the block.

The per-sample method is called **`tick()`**, not `next()`: clippy (warnings are errors) rejects a method called
`next` that isn't `Iterator::next`.

### Read first
- SPEC §5.3 Envelopes and LFOs (the `Env` bullet only)
- REQUIREMENTS MOD-1
- This task. The code below is complete and already checked (clippy-clean, `no_std`, passes these tests).

### Files
- Replace: `crates/synth-core/src/modulation/env.rs` (the whole file)
- Keep as they are: `crates/synth-core/src/modulation/mod.rs` (`pub mod env;`) and `lib.rs` (`pub mod modulation;`)
- Don't touch: anything else.

### Code
Use this **exactly** (you may add doc comments). Then add the tests below in a `#[cfg(test)] mod tests` at the
end of the same file.

```rust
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
}

impl Curve {
    const fn zero() -> Self {
        Curve { c: 0.0, keep_block: 1.0 }
    }

    /// Curve whose time constant is `seconds / ln_factor`.
    fn new(seconds: f32, ln_factor: f32) -> Self {
        let t = clamp(seconds, MIN_TIME, MAX_TIME);
        let keep = libm::expf(-ln_factor / (t * SAMPLE_RATE)); // 1 − c
        Curve { c: 1.0 - keep, keep_block: libm::powf(keep, BLOCK as f32) }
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
        self.attack = Curve::new(seconds, LN_6);
    }

    pub fn set_decay(&mut self, seconds: f32) {
        self.decay = Curve::new(seconds, LN_1000);
    }

    pub fn set_sustain(&mut self, level: f32) {
        self.sustain = clamp(level, 0.0, 1.0);
    }

    pub fn set_release(&mut self, seconds: f32) {
        self.release = Curve::new(seconds, LN_1000);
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
        if n == BLOCK as f32 { curve.keep_block } else { curve.keep(n) }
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

```

How it works, in short: every stage is the one-pole curve `y += (target − y) · c`. For attack the target is
`1.2 × level` and the stage ends on the first sample where `y ≥ level`. For decay the target is
`sustain × level` and the stage ends when `y` is within `1e-4` of it. For release the target is 0 and the stage
ends when `y < 1e-4`. `Curve::new` makes the time constant `time / ln 6` (attack) or `time / ln 1000` (decay,
release), so the attack reaches the peak exactly at the attack time and decay/release fall by 60 dB in their
time. `advance_block` uses `(1 − c)^k` to jump `k` samples at once.

### Tests to add
Put these helpers at the top of the test module:

```rust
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
        assert!((samples as f32 - want).abs() <= tol, "{label}: {samples} samples, want {want} ± {tol}");
    }
```

Each test below gets `// REQ: MOD-1` on the line above `#[test]` (the last one `// REQ: MOD-1, AUD-6`).

| Test | What it does and asserts |
|---|---|
| `attack_reaches_peak_at_attack_time` | For attack 0.001, 0.1 and 5.0 s (decay 0.3, sustain 0.7, release 0.5): `gate_on(1.0)`, then `samples_until(v >= 1.0)` → `assert_time(.., attack)`. |
| `attack_never_overshoots` | For level 1.0 and 0.5: 48,000 `tick()`s; every value ≤ level. |
| `decay_time_is_minus_60_db` | `env(0.0005, 0.2, 0.0, 0.5)`, `gate_on(1.0)`, run until `v >= 1.0`, then `samples_until(v < 0.001)` → `assert_time(.., 0.2)`. |
| `sustain_holds` | `env(0.01, 0.1, 0.6, 0.5)`, `gate_on(0.9)`, 96,000 `tick()`s → `value()` within 0.001 of 0.54, `stage() == Stage::Sustain`. |
| `release_time_and_idle` | `env(0.0005, 0.01, 1.0, 0.3)`, `gate_on(1.0)`, 4,800 `tick()`s, `gate_off()` → `samples_until(v < 0.001)` gives `assert_time(.., 0.3)`. Separately (same set-up): count `tick()`s after `gate_off()` until `is_idle()`; it must be ≤ (0.3 × 4/3 + 0.01) × SAMPLE_RATE. |
| `release_from_attack_has_no_jump` | `env(0.1, 0.3, 0.7, 0.5)`, `gate_on(1.0)`, 1,000 `tick()`s, remember the value, `gate_off()`, one `tick()` → the change is smaller than 0.01. |
| `retrigger_during_release_has_no_jump` | Reach sustain, `gate_off()`, 2,000 `tick()`s, remember the value, `gate_on(1.0)`, one `tick()` → the change is smaller than 0.01 and the stage is `Attack`. |
| `velocity_level_scales_peak_and_sustain` | `env(0.01, 0.1, 0.6, 0.5)`, `gate_on(0.5)` → the highest value seen is 0.5 (± 1e-6); after 96,000 `tick()`s the value is 0.3 ± 0.001. |
| `set_release_during_attack_does_not_change_attack` | Two envelopes `env(0.1, 0.3, 0.7, 0.5)`, both `gate_on(1.0)`; call `set_release(0.001)` on one of them. 2,000 `tick()`s each → identical values every sample. |
| `advance_block_matches_tick` | For (a, d, s, r) in (0.01, 0.2, 0.5, 0.3), (0.0005, 0.05, 0.0, 0.01), (0.3, 0.001, 0.8, 2.0): two envelopes, both `gate_on(0.8)`. For 1 s of blocks (call `gate_off()` on both at the half-way block): envelope X does 32 `tick()`s, envelope Y one `advance_block()`. At each block end the values differ by **less than 0.001** and `stage()` is the same. |
| `new_is_silent_and_safe` | `Env::new()` with no `set_*` calls: `gate_on(1.0)` then 1,000 `tick()`s and 10 `advance_block()`s → every value finite and in 0..=1. |
| `extreme_settings_are_finite` | Times 0, −1, 1e9 and NaN, crossed with sustain −1, 2 and NaN: `gate_on(1.0)`, 2,000 rounds of one `tick()` plus one `advance_block()` (with `gate_off()` at round 1,000) → every value finite and in 0..=1. |

### Dependencies
None.

### Not part of this
LFOs, the modulation matrix, velocity curves (the caller passes `level`).

### Done when
- `cargo fmt --all` then `dev/check.sh --quick` prints `== quick checks passed`. (Do task 002b first: until the
  parser is clean, check.sh fails on the parser, not on your work.)
- The attack test fails when `LN_6` in `set_attack` is replaced by `1.0` (try once, then put it back).
- No debug prints left in the file.
- PLAN.md: under M1.3 add the italic note *Env done (task 003).* Don't tick the M1.3 item: LFO and matrix are not done.

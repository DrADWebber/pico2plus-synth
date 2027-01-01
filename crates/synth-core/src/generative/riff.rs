// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Riffs (SPEC §13.15.5, PLAN M9.4, REQ GEN-13): metal's rhythm guitar. One bar of 16 steps: a palm-muted root
//! pedal in 8ths or 16ths (gate 1–2, velocity 70–90) with accented power chords (root + fifth (+ octave), gate
//! 4–8, velocity 110–127) on root + 0, 1, 3, 5, 6, 7, 8 or 10 semitones; ♭2 and ♭5 (and any note outside the scale)
//! only as passing notes on weak steps (`passing_ok`, what `Style::passing` allows). The `Riff` bass follows the
//! guitar's root an octave lower. Intervals are relative to the bar's chord root; the composer adds it.

use super::harmony::{AEOLIAN, HARMONIC_MINOR, PHRYGIAN, Scale};
use super::rng::GenRng;
use super::style::Meter;
use crate::seq::hash::{derive, tag};
use crate::seq::pattern::NO_NOTE;

pub const RIFF_STEPS: usize = 16;
/// Metal's scales (SPEC §13.15.6).
pub const RIFF_SCALES: [Scale; 3] = [AEOLIAN, PHRYGIAN, HARMONIC_MINOR];
/// The power chords' roots above the chord root (SPEC §13.15.5).
pub const ACCENT_ROOTS: [u8; 8] = [0, 1, 3, 5, 6, 7, 8, 10];
/// ♭2 and ♭5: passing notes only, whatever the scale.
pub const PASSING: [u8; 2] = [1, 6];
/// Every this many bars, the last bar's last beat varies (`Riff::for_bar`).
pub const VARY_EVERY: u32 = 4;
/// The steps a variation regenerates: the bar's last beat.
pub const VARY_FROM: usize = 12;

/// Whether `step` is weak in `meter` (SPEC §13.15.3): neither strong nor medium. 4/4 and 3/4: the odd 1/16 steps;
/// 6/8: all but 0, 3, 6, 9.
pub fn is_weak(step: u8, meter: Meter) -> bool {
    match meter {
        Meter::Four4 | Meter::Three4 => step % 2 == 1,
        Meter::Six8 => !step.is_multiple_of(3),
    }
}

/// Whether a note `semis` above the chord root may start on `step` (`Style::passing`): anywhere if it is in the
/// scale and not ♭2 or ♭5, else only on a weak step (a chromatic passing note).
pub fn passing_ok(semis: u8, step: u8, meter: Meter, scale: &Scale) -> bool {
    let s = semis % 12;
    (scale.contains(s) && !PASSING.contains(&s)) || is_weak(step, meter)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Rest,
    /// A palm-muted single note.
    Mute,
    /// An accented power chord.
    Accent,
}

/// One step: what plays, its root above the chord root, velocity, gate (in `Step::gate` units, 1/8 step).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RiffStep {
    pub hit: Hit,
    pub interval: u8,
    pub velocity: u8,
    pub gate: u8,
}

impl RiffStep {
    pub const REST: RiffStep = RiffStep {
        hit: Hit::Rest,
        interval: 0,
        velocity: 0,
        gate: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Riff {
    pub steps: [RiffStep; RIFF_STEPS],
    pub scale: Scale,
    /// The pedal in 16ths (else 8ths: the odd steps rest unless accented).
    pub sixteenths: bool,
}

/// The scale seen from its degree `degree` (a mode of it): the intervals above that degree's note. The composer
/// generates a bar's riff in the mode of the bar's chord root, so its notes stay in the key over every chord.
pub fn mode_at(scale: &Scale, degree: i32) -> Scale {
    let len = usize::from(scale.len.clamp(1, 7));
    let d = degree.rem_euclid(len as i32) as usize % len;
    let root = scale.steps[d];
    let mut steps = [0u8; 7];
    for (k, s) in steps.iter_mut().enumerate().take(len) {
        *s = (scale.steps[(d + k) % len] + 12 - root) % 12;
    }
    Scale { steps, len: len as u8 }
}

/// A power chord on `root`: root, fifth and (with `octave`) the octave; notes clamped to 127.
pub fn power_chord(root: u8, octave: bool) -> ([u8; 3], usize) {
    let r = root.min(127);
    (
        [r, r.saturating_add(7).min(127), r.saturating_add(12).min(127)],
        if octave { 3 } else { 2 },
    )
}

fn mute(rng: &mut GenRng) -> RiffStep {
    RiffStep {
        hit: Hit::Mute,
        interval: 0,
        velocity: 70 + rng.below(21) as u8,
        gate: 1 + rng.below(2) as u8,
    }
}

/// An accent on `step`: the root 35 % of the time, else a power-chord root of the list that the scale and
/// `passing_ok` allow there.
fn accent(rng: &mut GenRng, step: u8, scale: &Scale) -> RiffStep {
    let mut ok = [0u8; 8];
    let mut n = 0;
    for &s in &ACCENT_ROOTS {
        if (scale.contains(s) || PASSING.contains(&s)) && passing_ok(s, step, Meter::Four4, scale) {
            ok[n] = s;
            n += 1;
        }
    }
    let interval = if rng.chance(35) {
        0
    } else {
        *rng.pick(&ok[..n]).unwrap_or(&0)
    };
    RiffStep {
        hit: Hit::Accent,
        interval,
        velocity: 110 + rng.below(18) as u8,
        gate: 4 + rng.below(5) as u8,
    }
}

fn pedal(rng: &mut GenRng, step: usize, sixteenths: bool) -> RiffStep {
    if sixteenths || step.is_multiple_of(2) {
        mute(rng)
    } else {
        RiffStep::REST
    }
}

impl Riff {
    /// A riff in `scale` (one of `RIFF_SCALES`; others work too): the pedal in 8ths or 16ths, 2–5 accents, the
    /// first on step 0 (60 %).
    pub fn generate(rng: &mut GenRng, scale: Scale) -> Riff {
        let sixteenths = rng.chance(50);
        let mut steps = [RiffStep::REST; RIFF_STEPS];
        for (i, s) in steps.iter_mut().enumerate() {
            *s = pedal(rng, i, sixteenths);
        }
        let want = 2 + rng.below(4) as usize;
        let mut placed = 0;
        if rng.chance(60) {
            steps[0] = accent(rng, 0, &scale);
            placed += 1;
        }
        for _ in 0..64 {
            if placed >= want {
                break;
            }
            let i = rng.below(RIFF_STEPS as u32) as usize % RIFF_STEPS;
            if steps[i].hit != Hit::Accent {
                steps[i] = accent(rng, i as u8, &scale);
                placed += 1;
            }
        }
        Riff {
            steps,
            scale,
            sixteenths,
        }
    }

    /// The riff with its last beat (`VARY_FROM..`) drawn again: the pedal, and an accent per step at 35 %.
    pub fn vary(&self, rng: &mut GenRng) -> Riff {
        let mut r = *self;
        for (i, s) in r.steps.iter_mut().enumerate().skip(VARY_FROM) {
            *s = if rng.chance(35) {
                accent(rng, i as u8, &self.scale)
            } else {
                pedal(rng, i, self.sixteenths)
            };
        }
        r
    }

    /// The riff for bar `bar` of a section (SPEC §13.15.4 "call and answer", applied to the riff): the riff itself,
    /// and every `VARY_EVERY`-th bar a variation drawn from `section_seed` (`derive(seed, tag("riff"), section)`).
    pub fn for_bar(&self, section_seed: u32, bar: u32) -> Riff {
        if bar % VARY_EVERY != VARY_EVERY - 1 {
            return *self;
        }
        self.vary(&mut GenRng::new(derive(
            section_seed,
            tag("riff-vary"),
            bar / VARY_EVERY,
        )))
    }

    /// The guitar's notes on `step` over chord root `root` (a MIDI note): none, the muted note, or the power chord.
    pub fn notes(&self, step: usize, root: u8, octave: bool) -> ([u8; 3], usize) {
        let s = self.steps.get(step).copied().unwrap_or(RiffStep::REST);
        let n = root.saturating_add(s.interval).min(127);
        match s.hit {
            Hit::Rest => ([NO_NOTE; 3], 0),
            Hit::Mute => ([n, NO_NOTE, NO_NOTE], 1),
            Hit::Accent => power_chord(n, octave),
        }
    }

    /// The `Riff` bass (SPEC §13.15.5): the guitar's root an octave below, on the same steps (`NO_NOTE` = rest).
    pub fn bass(&self, root: u8) -> [u8; RIFF_STEPS] {
        self.steps.map(|s| match s.hit {
            Hit::Rest => NO_NOTE,
            _ => root.saturating_add(s.interval).saturating_sub(12).min(127),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn riff(seed: u32) -> Riff {
        let mut r = GenRng::new(derive(seed, tag("riff"), 0));
        let scale = RIFF_SCALES[(seed % 3) as usize];
        Riff::generate(&mut r, scale)
    }

    // REQ: GEN-13
    #[test]
    fn accents_are_power_chords_and_the_pedal_is_a_muted_root() {
        let mut accents = 0;
        for seed in 0..500 {
            let r = riff(seed);
            for (i, s) in r.steps.iter().enumerate() {
                let (notes, n) = r.notes(i, 40, true);
                match s.hit {
                    Hit::Accent => {
                        accents += 1;
                        assert!(ACCENT_ROOTS.contains(&s.interval), "{seed} {i}: {s:?}");
                        assert!((110..=127).contains(&s.velocity) && (4..=8).contains(&s.gate), "{s:?}");
                        let root = 40 + s.interval;
                        assert_eq!((notes, n), ([root, root + 7, root + 12], 3), "root, fifth, octave");
                        assert_eq!(r.notes(i, 40, false).1, 2);
                    }
                    Hit::Mute => {
                        assert_eq!((s.interval, n, notes[0]), (0, 1, 40), "{seed} {i}: the muted root");
                        assert!((70..=90).contains(&s.velocity) && (1..=2).contains(&s.gate), "{s:?}");
                    }
                    Hit::Rest => {
                        assert_eq!(n, 0);
                        assert!(!r.sixteenths && i % 2 == 1, "{seed}: rests only between 8ths");
                    }
                }
            }
            let count = r.steps.iter().filter(|s| s.hit == Hit::Accent).count();
            assert!((2..=5).contains(&count), "{seed}: {count} accents");
        }
        assert!(accents > 1000);
    }

    // REQ: GEN-13
    #[test]
    fn flat_two_and_flat_five_only_on_weak_steps() {
        let (mut passing, mut seen) = (0, [false; 12]);
        for seed in 0..1500 {
            let base = riff(seed);
            let varied = base.vary(&mut GenRng::new(seed));
            for r in [base, varied] {
                for (i, s) in r.steps.iter().enumerate() {
                    if s.hit == Hit::Rest {
                        continue;
                    }
                    seen[usize::from(s.interval)] = true;
                    let chromatic = PASSING.contains(&s.interval) || !r.scale.contains(s.interval);
                    if chromatic {
                        passing += 1;
                        assert!(is_weak(i as u8, Meter::Four4), "{seed}: {} on step {i}", s.interval);
                    }
                }
            }
        }
        assert!(passing > 200, "passing notes do occur: {passing}");
        for s in ACCENT_ROOTS {
            assert!(seen[usize::from(s)], "{s} is used");
        }
        assert!(!seen[11] && !seen[2], "nothing off the list");
    }

    // REQ: GEN-13
    #[test]
    fn weak_steps_follow_the_meter() {
        let weak = |m: Meter| (0..m.steps()).filter(|&s| is_weak(s, m)).collect::<Vec<u8>>();
        assert_eq!(weak(Meter::Four4), [1, 3, 5, 7, 9, 11, 13, 15]);
        assert_eq!(weak(Meter::Three4), [1, 3, 5, 7, 9, 11]);
        assert_eq!(weak(Meter::Six8), [1, 2, 4, 5, 7, 8, 10, 11]);
        assert!(
            !passing_ok(1, 0, Meter::Four4, &PHRYGIAN),
            "♭2 not on 1, even in phrygian"
        );
        assert!(passing_ok(1, 3, Meter::Four4, &PHRYGIAN));
        assert!(passing_ok(7, 0, Meter::Four4, &AEOLIAN));
        assert!(!passing_ok(11, 4, Meter::Four4, &AEOLIAN), "chromatic");
        assert!(passing_ok(11, 4, Meter::Four4, &HARMONIC_MINOR));
    }

    // REQ: GEN-13
    #[test]
    fn the_riff_repeats_and_varies_only_its_last_beat() {
        let mut differ = 0;
        for seed in 0..300 {
            let r = riff(seed);
            for bar in 0..8 {
                let b = r.for_bar(seed, bar);
                assert_eq!(
                    b.steps[..VARY_FROM],
                    r.steps[..VARY_FROM],
                    "{seed} {bar}: the riff's first 3 beats"
                );
                if bar % 4 != 3 {
                    assert_eq!(b, r, "{seed} {bar}: repeats");
                } else {
                    assert_eq!(b, r.for_bar(seed, bar), "deterministic");
                    differ += u32::from(b != r);
                }
            }
        }
        assert!(differ > 450, "variations do vary: {differ} of 600");
        assert_eq!(riff(9), riff(9));
    }

    // REQ: GEN-13
    #[test]
    fn a_mode_of_the_scale_keeps_its_notes_from_another_root() {
        use super::super::harmony::MAJOR;
        // Aeolian from its 4th degree (iv) is dorian; from its 6th (VI) lydian; harmonic minor from V is phrygian
        // dominant.
        assert_eq!(mode_at(&AEOLIAN, 3).steps, [0, 2, 3, 5, 7, 9, 10]);
        assert_eq!(mode_at(&AEOLIAN, 5).steps, [0, 2, 4, 6, 7, 9, 11]);
        assert_eq!(mode_at(&HARMONIC_MINOR, 4).steps, [0, 1, 4, 5, 7, 8, 10]);
        assert_eq!(mode_at(&MAJOR, 7), MAJOR, "degrees wrap");
        assert_eq!(mode_at(&PHRYGIAN, -7), PHRYGIAN);
        for scale in RIFF_SCALES {
            for d in 0..7 {
                let m = mode_at(&scale, d);
                let root = scale.steps[d as usize];
                for &s in &m.steps {
                    assert!(scale.contains(root + s), "{d}: {s}");
                }
            }
        }
    }

    // REQ: GEN-13
    #[test]
    fn the_bass_follows_the_riffs_root_an_octave_lower() {
        for seed in 0..100 {
            let r = riff(seed);
            let bass = r.bass(45);
            for (i, &b) in bass.iter().enumerate() {
                let (g, n) = r.notes(i, 45, false);
                if n == 0 {
                    assert_eq!(b, NO_NOTE);
                } else {
                    assert_eq!(b + 12, g[0], "{seed} {i}");
                }
            }
        }
    }
}

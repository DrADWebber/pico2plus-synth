// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Patterns: what the sequencer plays (SPEC §13.5.1, REQ GEN-4). Plain fixed-size data, no heap.

use super::clock::{PPQN, STEP_TICKS};
use crate::params::ParamId;

pub const MAX_TRACKS: usize = 12;
pub const MAX_STEPS: usize = 64;
pub const MAX_LOCKS: usize = 64;
pub const MAX_LANES: usize = 8;
pub const MAX_CHORDS: usize = 15;
/// A step without a note.
pub const NO_NOTE: u8 = 0xFF;
/// An unused chord interval.
pub const NO_INTERVAL: i8 = i8::MIN;

/// `Step::flags` bits.
pub const RATCHET_MASK: u8 = 0b0011;
pub const ACCENT: u8 = 0b0100;
pub const TIE: u8 = 0b1000;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// MIDI note, `NO_NOTE` = rest.
    pub note: u8,
    /// 1..=127 (0 = rest too).
    pub velocity: u8,
    /// Length in 1/8 steps (30 ticks); 0 = 1 tick.
    pub gate: u8,
    /// Chance to play, 0..=100 %.
    pub prob: u8,
    /// Micro-timing in 2-tick units (±254 ticks).
    pub offset: i8,
    /// 0 = single note; n = `Pattern::chords[n − 1]` intervals added to the note.
    pub chord: u8,
    /// 0 = none; n = `Pattern::locks[n − 1]` applies at this step.
    pub lock: u8,
    /// Ratchet (bits 0–1: 1–4 hits), accent (+20 velocity), tie (legato to the next note).
    pub flags: u8,
}

impl Step {
    pub const REST: Step = Step {
        note: NO_NOTE,
        velocity: 0,
        gate: 0,
        prob: 100,
        offset: 0,
        chord: 0,
        lock: 0,
        flags: 0,
    };

    /// A plain note: `gate` in 1/8 steps, always plays.
    pub const fn note(note: u8, velocity: u8, gate: u8) -> Step {
        Step {
            note,
            velocity,
            gate,
            ..Step::REST
        }
    }

    pub fn is_rest(&self) -> bool {
        self.note == NO_NOTE || self.velocity == 0
    }

    /// Hits in the step (1–4).
    pub fn ratchet(&self) -> u32 {
        u32::from(self.flags & RATCHET_MASK) + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepDiv {
    Eighth,
    Sixteenth,
    ThirtySecond,
    SixteenthTriplet,
}

impl StepDiv {
    pub const fn ticks(self) -> u32 {
        match self {
            StepDiv::Eighth => PPQN / 2,
            StepDiv::Sixteenth => STEP_TICKS,
            StepDiv::ThirtySecond => PPQN / 8,
            StepDiv::SixteenthTriplet => PPQN / 6,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Track {
    /// The part (0–7) it plays.
    pub part: u8,
    /// Steps used (1..=64); they repeat to fill the pattern.
    pub len: u8,
    pub div: StepDiv,
    pub mute: bool,
    pub steps: [Step; MAX_STEPS],
}

impl Track {
    pub const EMPTY: Track = Track {
        part: 0,
        len: 16,
        div: StepDiv::Sixteenth,
        mute: false,
        steps: [Step::REST; MAX_STEPS],
    };
}

/// A parameter value set at a step (to the track's part); it stays (no restore).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lock {
    pub id: ParamId,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneCurve {
    Linear,
    /// Geometric (for Hz): `from · (to/from)^x`.
    Exp,
}

/// A parameter that moves from `from` to `to` over the pattern.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub part: u8,
    pub id: ParamId,
    pub from: f32,
    pub to: f32,
    pub curve: LaneCurve,
}

/// What the composer says about a pattern (display, and the seed for step probability).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    pub seed: u32,
    pub bar: u32,
    pub section: u8,
    pub energy: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Pattern {
    /// 1..=4 bars.
    pub bars: u8,
    /// 1/16 steps in a bar (SPEC §13.15.3): 16 (4/4, as before) or 12 (3/4, 6/8); and in a beat, for the lights:
    /// 4 (quarters) or 6 (6/8's dotted quarters).
    pub steps_per_bar: u8,
    pub beat_steps: u8,
    /// 0 = keep the tempo; else 1/100 BPM, set at the pattern's first tick.
    pub bpm_centi: u32,
    /// 0 = keep the swing; else 500..=750 ‰.
    pub swing_permille: u16,
    /// Bit p: patch slot p was filled: `LoadPatch` for part p at tick 0.
    pub loads: u8,
    pub tracks: [Track; MAX_TRACKS],
    pub n_tracks: u8,
    pub chords: [[i8; 4]; MAX_CHORDS],
    pub locks: [Lock; MAX_LOCKS],
    pub n_locks: u8,
    pub lanes: [Lane; MAX_LANES],
    pub n_lanes: u8,
    pub marker: Marker,
}

impl Default for Pattern {
    fn default() -> Self {
        Self::new()
    }
}

impl Pattern {
    /// One empty bar.
    pub const fn new() -> Self {
        Pattern {
            bars: 1,
            steps_per_bar: 16,
            beat_steps: 4,
            bpm_centi: 0,
            swing_permille: 0,
            loads: 0,
            tracks: [Track::EMPTY; MAX_TRACKS],
            n_tracks: 0,
            chords: [[NO_INTERVAL; 4]; MAX_CHORDS],
            locks: [Lock {
                id: ParamId(0),
                value: 0.0,
            }; MAX_LOCKS],
            n_locks: 0,
            lanes: [Lane {
                part: 0,
                id: ParamId(0),
                from: 0.0,
                to: 0.0,
                curve: LaneCurve::Linear,
            }; MAX_LANES],
            n_lanes: 0,
            marker: Marker {
                seed: 0,
                bar: 0,
                section: 0,
                energy: 0,
            },
        }
    }

    /// Back to `Pattern::new()`, in place: `*p = Pattern::new()` builds the 6.9 KB value on the stack first, which
    /// overflowed core 0's stack on the board (PLAN M7.10). Tracks, locks and lanes past their counts are left as
    /// they were (unused).
    /// Becomes a copy of `p`, a piece at a time (a track at most, ~0.5 KB): `*self = *p` may go through a 6.9 KB
    /// temporary on the stack, too much for core 0's (PLAN M8.11).
    pub fn copy_from(&mut self, p: &Pattern) {
        self.bars = p.bars;
        self.steps_per_bar = p.steps_per_bar;
        self.beat_steps = p.beat_steps;
        self.bpm_centi = p.bpm_centi;
        self.swing_permille = p.swing_permille;
        self.loads = p.loads;
        for (a, b) in self.tracks.iter_mut().zip(p.tracks.iter()) {
            *a = *b;
        }
        self.n_tracks = p.n_tracks;
        self.chords = p.chords;
        for (a, b) in self.locks.iter_mut().zip(p.locks.iter()) {
            *a = *b;
        }
        self.n_locks = p.n_locks;
        for (a, b) in self.lanes.iter_mut().zip(p.lanes.iter()) {
            *a = *b;
        }
        self.n_lanes = p.n_lanes;
        self.marker = p.marker;
    }

    pub fn clear(&mut self) {
        self.bars = 1;
        self.steps_per_bar = 16;
        self.beat_steps = 4;
        self.bpm_centi = 0;
        self.swing_permille = 0;
        self.loads = 0;
        self.n_tracks = 0;
        self.chords = [[NO_INTERVAL; 4]; MAX_CHORDS];
        self.n_locks = 0;
        self.n_lanes = 0;
        self.marker = Marker::default();
    }

    /// Adds a track; `None` if all 12 are used.
    pub fn add_track(&mut self, part: u8, div: StepDiv, steps: &[Step]) -> Option<&mut Track> {
        let i = usize::from(self.n_tracks);
        let t = self.tracks.get_mut(i)?;
        t.mute = false;
        t.part = part;
        t.div = div;
        t.len = steps.len().clamp(1, MAX_STEPS) as u8;
        for (k, d) in t.steps.iter_mut().enumerate() {
            *d = steps.get(k).copied().unwrap_or(Step::REST);
        }
        self.n_tracks += 1;
        Some(t)
    }

    /// The used tracks.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks[..usize::from(self.n_tracks).min(MAX_TRACKS)]
    }

    /// One bar's ticks: `steps_per_bar` 1/16 steps (4/4: `BAR_TICKS`, as before; 3/4 and 6/8: 2,880).
    pub fn bar_ticks(&self) -> u64 {
        u64::from(self.steps_per_bar.clamp(1, 16)) * u64::from(STEP_TICKS)
    }

    /// One beat's ticks, for the lights: a quarter, or a dotted quarter in 6/8.
    pub fn beat_ticks(&self) -> u64 {
        u64::from(self.beat_steps.clamp(1, 16)) * u64::from(STEP_TICKS)
    }

    pub fn length_ticks(&self) -> u64 {
        u64::from(self.bars.clamp(1, 4)) * self.bar_ticks()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-4
    #[test]
    fn a_cleared_pattern_plays_like_a_new_one() {
        let mut p = Pattern::new();
        p.bars = 3;
        p.bpm_centi = 12_000;
        p.chords[2] = [0, 4, 7, 11];
        p.add_track(5, StepDiv::Eighth, &[Step::note(60, 100, 4); 64])
            .unwrap()
            .mute = true;
        p.clear();
        p.add_track(1, StepDiv::Sixteenth, &[Step::note(36, 100, 2)]).unwrap();
        let mut q = Pattern::new();
        q.add_track(1, StepDiv::Sixteenth, &[Step::note(36, 100, 2)]).unwrap();
        assert_eq!(
            (p.bars, p.bpm_centi, p.n_tracks, p.chords),
            (q.bars, q.bpm_centi, q.n_tracks, q.chords)
        );
        let (a, b) = (&p.tracks()[0], &q.tracks()[0]);
        assert_eq!(
            (a.part, a.len, a.div, a.mute, a.steps),
            (b.part, b.len, b.div, b.mute, b.steps)
        );
    }

    /// A pattern with something in every field, from `k` (different `k`, different contents).
    fn full(k: u8) -> Pattern {
        let mut p = Pattern::new();
        p.bars = 1 + k % 3;
        p.bpm_centi = 12_000 + u32::from(k);
        p.swing_permille = 100 + u16::from(k);
        p.loads = k;
        for t in 0..3 {
            let steps: Vec<Step> = (0..16).map(|i| Step::note(36 + k + i as u8, 100, 2)).collect();
            p.add_track(t + k % 2, StepDiv::Sixteenth, &steps);
        }
        p.chords[k as usize % MAX_CHORDS] = [0, 4, 7, k as i8];
        for (i, l) in p.locks.iter_mut().take(5).enumerate() {
            *l = Lock {
                id: ParamId(1000 + i as u16),
                value: f32::from(k) + i as f32,
            };
        }
        p.n_locks = 5;
        p.lanes[1] = Lane {
            part: k,
            id: ParamId(1003),
            from: 0.1,
            to: f32::from(k),
            curve: LaneCurve::Exp,
        };
        p.n_lanes = 2;
        p.marker = Marker {
            seed: u32::from(k) * 7,
            bar: 3,
            section: 2,
            energy: 60,
        };
        p
    }

    // REQ: GEN-4
    #[test]
    fn copy_from_gives_the_same_pattern_as_assigning_it() {
        let src = full(5);
        let mut dst = full(2);
        dst.copy_from(&src);
        assert_eq!(format!("{dst:?}"), format!("{src:?}"));
        assert_ne!(format!("{:?}", full(2)), format!("{src:?}"), "the test patterns differ");
    }

    // REQ: GEN-4
    #[test]
    fn sizes_stay_small() {
        assert_eq!(core::mem::size_of::<Step>(), 8);
        assert!(
            core::mem::size_of::<Track>() <= 516,
            "{}",
            core::mem::size_of::<Track>()
        );
        assert!(
            core::mem::size_of::<Pattern>() <= 7_000,
            "{}",
            core::mem::size_of::<Pattern>()
        );
    }
}

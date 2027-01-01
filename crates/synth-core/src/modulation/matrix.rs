// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Modulation matrix: 8 slots of source → destination × amount, plus fixed routings (SPEC §5.4, REQ MOD-3/4).
//!
//! `ModValues` holds **offsets** in each destination's unit (semitones, octaves, level …). Each engine adds the
//! offset to its own patch value.

use crate::params::ids;
use crate::patch::Patch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Src {
    None,
    Env1,
    Env2,
    Env3,
    Lfo1,
    Lfo2,
    Velocity,
    Key,
    ModWheel,
    PitchBend,
    Aftertouch,
    Expression,
    Cc1,
    Cc2,
    Random,
}
pub const NUM_SRC: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Dest {
    Pitch,
    Osc1Pitch,
    Osc2Pitch,
    Osc1Level,
    Osc2Level,
    NoiseLevel,
    PulseWidth,
    Cutoff,
    Resonance,
    WtPos1,
    WtPos2,
    FmIndex,
    FmOp1Level,
    FmOp2Level,
    FmOp3Level,
    FmOp4Level,
    Amp,
    Pan,
    Lfo1Rate,
    Lfo2Rate,
    FxSend1,
    FxSend2,
    FxSend3,
}
pub const NUM_DEST: usize = 23;
pub const NUM_SLOTS: usize = 8;

const ALL_SRC: [Src; NUM_SRC] = [
    Src::None,
    Src::Env1,
    Src::Env2,
    Src::Env3,
    Src::Lfo1,
    Src::Lfo2,
    Src::Velocity,
    Src::Key,
    Src::ModWheel,
    Src::PitchBend,
    Src::Aftertouch,
    Src::Expression,
    Src::Cc1,
    Src::Cc2,
    Src::Random,
];

const ALL_DEST: [Dest; NUM_DEST] = [
    Dest::Pitch,
    Dest::Osc1Pitch,
    Dest::Osc2Pitch,
    Dest::Osc1Level,
    Dest::Osc2Level,
    Dest::NoiseLevel,
    Dest::PulseWidth,
    Dest::Cutoff,
    Dest::Resonance,
    Dest::WtPos1,
    Dest::WtPos2,
    Dest::FmIndex,
    Dest::FmOp1Level,
    Dest::FmOp2Level,
    Dest::FmOp3Level,
    Dest::FmOp4Level,
    Dest::Amp,
    Dest::Pan,
    Dest::Lfo1Rate,
    Dest::Lfo2Rate,
    Dest::FxSend1,
    Dest::FxSend2,
    Dest::FxSend3,
];

impl Src {
    pub fn from_index(i: u8) -> Option<Self> {
        ALL_SRC.get(usize::from(i)).copied()
    }
}

impl Dest {
    pub fn from_index(i: u8) -> Option<Self> {
        ALL_DEST.get(usize::from(i)).copied()
    }
}

/// The offset for `amount = 1` and `source = 1`, in the destination's unit.
pub fn dest_scale(d: Dest) -> f32 {
    match d {
        Dest::Pitch | Dest::Osc1Pitch | Dest::Osc2Pitch => 48.0, // semitones
        Dest::PulseWidth => 0.45,                                // duty
        Dest::Cutoff => 10.0,                                    // octaves
        Dest::Pan => 2.0,                                        // −1..1
        Dest::Lfo1Rate | Dest::Lfo2Rate => 8.0,                  // octaves
        _ => 1.0,                                                // levels, positions, resonance, gain
    }
}

/// The Key source: −1 at note 0, 0 at note 60, +1 at note 127.
pub fn key_source(note: u8) -> f32 {
    let n = f32::from(note.min(127)) - 60.0;
    if n < 0.0 { n / 60.0 } else { n / 67.0 }
}

/// Source values for one voice, set by the voice each block.
#[derive(Clone, Copy, Debug)]
pub struct ModSources {
    pub values: [f32; NUM_SRC],
}

impl Default for ModSources {
    fn default() -> Self {
        Self::new()
    }
}

impl ModSources {
    pub const fn new() -> Self {
        ModSources { values: [0.0; NUM_SRC] }
    }

    /// `Src::None` always stays 0.
    pub fn set(&mut self, s: Src, v: f32) {
        if s != Src::None {
            self.values[s as usize] = v;
        }
    }

    pub fn get(&self, s: Src) -> f32 {
        self.values[s as usize]
    }
}

/// Offsets for each destination for one block.
#[derive(Clone, Copy, Debug)]
pub struct ModValues {
    pub values: [f32; NUM_DEST],
}

impl Default for ModValues {
    fn default() -> Self {
        Self::new()
    }
}

impl ModValues {
    pub const fn new() -> Self {
        ModValues {
            values: [0.0; NUM_DEST],
        }
    }

    pub fn get(&self, d: Dest) -> f32 {
        self.values[d as usize]
    }
}

/// The 8 slots decoded from a patch. `Src::None` marks a slot that is off.
#[derive(Clone, Copy, Debug)]
pub struct Matrix {
    slots: [(Src, Dest, f32); NUM_SLOTS],
}

impl Default for Matrix {
    fn default() -> Self {
        Self::new()
    }
}

impl Matrix {
    /// All slots off.
    pub const fn new() -> Self {
        Matrix {
            slots: [(Src::None, Dest::Pitch, 0.0); NUM_SLOTS],
        }
    }

    /// Decode the slots (at note-on, and when a matrix parameter changes). Unknown enum indexes → slot off.
    pub fn from_patch(p: &Patch) -> Self {
        let mut m = Matrix::new();
        for (i, slot) in m.slots.iter_mut().enumerate() {
            let src = Src::from_index(p.get(ids::matrix_source(i)) as u8);
            let dest = Dest::from_index(p.get(ids::matrix_dest(i)) as u8);
            if let (Some(src), Some(dest)) = (src, dest) {
                *slot = (src, dest, p.get(ids::matrix_amount(i)));
            }
        }
        m
    }

    /// `out` = the offsets for this block: the slots, then the fixed routings.
    pub fn compute(&self, src: &ModSources, p: &Patch, out: &mut ModValues) {
        out.values = [0.0; NUM_DEST];
        for &(s, d, amount) in &self.slots {
            if s != Src::None {
                out.values[d as usize] += amount * src.get(s) * dest_scale(d);
            }
        }
        let pitch = &mut out.values[Dest::Pitch as usize];
        *pitch += src.get(Src::PitchBend) * p.get(ids::PITCH_BEND_RANGE);
        *pitch += src.get(Src::ModWheel) * src.get(Src::Lfo1) * p.get(ids::LFO1_PITCH_DEPTH);
        // Filter envelope: Env2 × filter.env_amount octaves. (Key tracking is in the engine, which knows the note.)
        out.values[Dest::Cutoff as usize] += src.get(Src::Env2) * p.get(ids::FILTER_ENV_AMOUNT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{self, MOD_DEST_NAMES, MOD_SOURCE_NAMES, by_key};

    fn patch_with_slot(slot: usize, s: Src, d: Dest, amount: f32) -> Patch {
        let mut p = Patch::new();
        p.set(ids::matrix_source(slot), s as u8 as f32);
        p.set(ids::matrix_dest(slot), d as u8 as f32);
        p.set(ids::matrix_amount(slot), amount);
        p
    }

    fn run(p: &Patch, src: &ModSources) -> ModValues {
        let mut out = ModValues::new();
        Matrix::from_patch(p).compute(src, p, &mut out);
        out
    }

    fn with(s: Src, v: f32) -> ModSources {
        let mut m = ModSources::new();
        m.set(s, v);
        m
    }

    // REQ: MOD-3
    #[test]
    fn names_match_enums() {
        assert_eq!(MOD_SOURCE_NAMES.len(), NUM_SRC);
        assert_eq!(MOD_DEST_NAMES.len(), NUM_DEST);
        assert!(
            matches!(by_key("matrix.1.source").map(|d| d.curve), Some(params::Curve::Enum(n)) if n.len() == NUM_SRC)
        );
        assert!(
            matches!(by_key("matrix.1.dest").map(|d| d.curve), Some(params::Curve::Enum(n)) if n.len() == NUM_DEST)
        );
        for i in 0..NUM_SRC {
            assert_eq!(Src::from_index(i as u8).map(|s| s as usize), Some(i));
        }
        for i in 0..NUM_DEST {
            assert_eq!(Dest::from_index(i as u8).map(|d| d as usize), Some(i));
        }
        assert_eq!(Src::from_index(NUM_SRC as u8), None);
        assert_eq!(Dest::from_index(NUM_DEST as u8), None);
    }

    // REQ: MOD-3
    #[test]
    fn eight_slots_have_params() {
        for n in 1..=8u16 {
            for (k, field) in ["source", "dest", "amount"].iter().enumerate() {
                let d = by_key(&format!("matrix.{n}.{field}")).unwrap();
                assert_eq!(d.id.0, 200 + 3 * (n - 1) + k as u16);
            }
        }
        assert_eq!(by_key("matrix.cc1").map(|d| (d.id.0, d.default)), Some((224, 16.0)));
        assert_eq!(by_key("matrix.cc2").map(|d| (d.id.0, d.default)), Some((225, 17.0)));
    }

    // REQ: MOD-3
    #[test]
    fn single_slot() {
        let p = patch_with_slot(0, Src::Lfo1, Dest::Cutoff, 0.5);
        assert!((run(&p, &with(Src::Lfo1, 1.0)).get(Dest::Cutoff) - 5.0).abs() < 1e-6);
        assert!((run(&p, &with(Src::Lfo1, -1.0)).get(Dest::Cutoff) + 5.0).abs() < 1e-6);
    }

    // REQ: MOD-3
    #[test]
    fn slots_add_up() {
        let mut p = patch_with_slot(0, Src::Env3, Dest::Amp, 0.25);
        p.set(ids::matrix_source(5), Src::Env3 as u8 as f32);
        p.set(ids::matrix_dest(5), Dest::Amp as u8 as f32);
        p.set(ids::matrix_amount(5), 0.5);
        assert!((run(&p, &with(Src::Env3, 1.0)).get(Dest::Amp) - 0.75).abs() < 1e-6);
    }

    // REQ: MOD-3
    #[test]
    fn negative_amount() {
        let p = patch_with_slot(2, Src::Velocity, Dest::Pitch, -0.25);
        assert!((run(&p, &with(Src::Velocity, 1.0)).get(Dest::Pitch) + 12.0).abs() < 1e-5);
    }

    // REQ: MOD-3
    #[test]
    fn none_source_does_nothing() {
        let p = patch_with_slot(0, Src::None, Dest::Cutoff, 1.0);
        let mut src = ModSources::new();
        src.set(Src::None, 1.0);
        assert_eq!(src.get(Src::None), 0.0);
        assert!(run(&p, &src).values.iter().all(|&v| v == 0.0));
    }

    // REQ: MOD-3
    #[test]
    fn offsets_reset_each_compute() {
        let p = patch_with_slot(0, Src::Lfo2, Dest::WtPos1, 1.0);
        let m = Matrix::from_patch(&p);
        let mut out = ModValues::new();
        m.compute(&with(Src::Lfo2, 0.5), &p, &mut out);
        m.compute(&with(Src::Lfo2, 0.25), &p, &mut out);
        assert!((out.get(Dest::WtPos1) - 0.25).abs() < 1e-6);
    }

    // REQ: MOD-4
    #[test]
    fn pitch_bend_uses_patch_range() {
        for range in [2.0_f32, 12.0] {
            let mut p = Patch::new();
            p.set(ids::PITCH_BEND_RANGE, range);
            assert!((run(&p, &with(Src::PitchBend, 1.0)).get(Dest::Pitch) - range).abs() < 1e-6);
            assert!((run(&p, &with(Src::PitchBend, -1.0)).get(Dest::Pitch) + range).abs() < 1e-6);
        }
    }

    // REQ: MOD-4
    #[test]
    fn mod_wheel_vibrato() {
        let mut p = Patch::new();
        p.set(ids::LFO1_PITCH_DEPTH, 0.5);
        let mut src = with(Src::Lfo1, 1.0);
        src.set(Src::ModWheel, 1.0);
        assert!((run(&p, &src).get(Dest::Pitch) - 0.5).abs() < 1e-6);
        src.set(Src::ModWheel, 0.0);
        assert_eq!(run(&p, &src).get(Dest::Pitch), 0.0);
    }

    // REQ: MOD-4
    #[test]
    fn key_source_endpoints() {
        assert_eq!(key_source(0), -1.0);
        assert_eq!(key_source(60), 0.0);
        assert_eq!(key_source(127), 1.0);
        assert_eq!(key_source(255), 1.0);
    }

    // REQ: MOD-4
    #[test]
    fn midi_sources_route() {
        for s in [Src::Velocity, Src::Aftertouch, Src::Expression, Src::Cc1, Src::Cc2] {
            let p = patch_with_slot(7, s, Dest::Resonance, 0.5);
            assert!(
                (run(&p, &with(s, 0.8)).get(Dest::Resonance) - 0.4).abs() < 1e-6,
                "{s:?}"
            );
        }
    }

    // REQ: MOD-3
    #[test]
    fn from_patch_reads_changes() {
        let mut p = Patch::new();
        let src = with(Src::Env2, 1.0);
        assert_eq!(run(&p, &src).get(Dest::Cutoff), 0.0);
        p.set(ids::matrix_source(3), Src::Env2 as u8 as f32);
        p.set(ids::matrix_dest(3), Dest::Cutoff as u8 as f32);
        p.set(ids::matrix_amount(3), 0.3);
        assert!((run(&p, &src).get(Dest::Cutoff) - 3.0).abs() < 1e-5);
    }
}

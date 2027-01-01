// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Synthesis engines, dispatched by enum (no trait objects, no heap; SPEC §5.2).
//!
//! Every engine provides `note_on`, `control` (once per block) and `render` (per sample, mono, peak ±1).
//! Engines: subtractive (`sub`), FM (`fm`), wavetable (`wavetable`) and drums (`drum`, one-shot hits).

pub mod drum;
pub mod filter;
pub mod fm;
pub mod sub;
pub mod wavetable;

use crate::BLOCK;
use crate::dsp::wavetable::WavetablePool;
use crate::modulation::matrix::ModValues;
use crate::patch::Patch;

/// The `engine` parameter's values (`sub, fm, wavetable, drum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    Sub,
    Fm,
    Wavetable,
    Drum,
}

/// What the voice tells the engine each block.
#[derive(Clone, Copy, Debug)]
pub struct VoiceCtx {
    /// Fractional MIDI note after part transpose and tune, before the matrix `Pitch` offset.
    pub note: f32,
    pub a4_hz: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum EngineVoice {
    Sub(sub::SubVoice),
    Fm(fm::FmVoice),
    Wavetable(wavetable::WtVoice),
    Drum(drum::DrumVoice),
}

impl EngineKind {
    /// The kind a patch asks for (`engine` parameter).
    pub fn of(p: &Patch) -> Self {
        match p.get(crate::params::ids::ENGINE) as u8 {
            1 => EngineKind::Fm,
            2 => EngineKind::Wavetable,
            3 => EngineKind::Drum,
            _ => EngineKind::Sub,
        }
    }
}

impl Default for EngineVoice {
    fn default() -> Self {
        Self::new(1)
    }
}

impl EngineVoice {
    /// `seed` makes each voice's noise different.
    pub const fn new(seed: u32) -> Self {
        EngineVoice::Sub(sub::SubVoice::new(seed))
    }

    /// Switches to the engine the patch asks for (keeping the noise seed), then starts the note.
    pub fn note_on(&mut self, p: &Patch, note: u8, velocity: f32, legato: bool, seed: u32) {
        match (EngineKind::of(p), &*self) {
            (EngineKind::Fm, EngineVoice::Fm(_))
            | (EngineKind::Wavetable, EngineVoice::Wavetable(_))
            | (EngineKind::Sub, EngineVoice::Sub(_))
            | (EngineKind::Drum, EngineVoice::Drum(_)) => {}
            (EngineKind::Fm, _) => *self = EngineVoice::Fm(fm::FmVoice::new()),
            (EngineKind::Wavetable, _) => *self = EngineVoice::Wavetable(wavetable::WtVoice::new()),
            (EngineKind::Sub, _) => *self = EngineVoice::Sub(sub::SubVoice::new(seed)),
            (EngineKind::Drum, _) => *self = EngineVoice::Drum(drum::DrumVoice::new(seed)),
        }
        match self {
            EngineVoice::Sub(v) => v.note_on(p, note, velocity, legato),
            EngineVoice::Fm(v) => v.note_on(p, note, velocity, legato),
            EngineVoice::Wavetable(v) => v.note_on(p, note, velocity, legato),
            EngineVoice::Drum(v) => v.note_on(p, note, velocity),
        }
    }

    /// One-shot engines (drums) ignore note-off, bypass the voice's amp envelope and end on their own (`done`).
    pub fn one_shot(&self) -> bool {
        matches!(self, EngineVoice::Drum(_))
    }

    /// A one-shot hit has died away.
    pub fn done(&self) -> bool {
        match self {
            EngineVoice::Drum(v) => v.done(),
            _ => false,
        }
    }

    /// Pan offset from the engine (a drum instrument's own pan), added to the patch pan.
    pub fn pan(&self) -> f32 {
        match self {
            EngineVoice::Drum(v) => v.pan(),
            _ => 0.0,
        }
    }

    pub fn note_off(&mut self) {
        if let EngineVoice::Fm(v) = self {
            v.note_off();
        }
    }

    pub fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx, pool: &WavetablePool) {
        match self {
            EngineVoice::Sub(v) => v.control(p, m, ctx),
            EngineVoice::Fm(v) => v.control(p, m, ctx),
            EngineVoice::Wavetable(v) => v.control(p, m, ctx, pool),
            // Everything is set at note-on: a hit is short.
            EngineVoice::Drum(_) => {}
        }
    }

    pub fn render(&mut self, out: &mut [f32; BLOCK], pool: &WavetablePool) {
        match self {
            EngineVoice::Sub(v) => v.render(out),
            EngineVoice::Fm(v) => v.render(out),
            EngineVoice::Wavetable(v) => v.render(out, pool),
            EngineVoice::Drum(v) => v.render(out),
        }
    }
}

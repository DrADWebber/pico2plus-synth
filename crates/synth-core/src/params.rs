// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parameter table: the one source of truth for every patch, part, FX and master parameter.
//!
//! Rows must stay **sorted by id** (`def()` and `scope_index()` use binary search). Add a new row after the last
//! row of its id range, not at the end of the table.

use libm::roundf;

// ── Types ───────────────────────────────────────────────────────────────────────────────────────────

/// A stable parameter identifier. Never renumber or reuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParamId(pub u16);

/// Scope of a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    Patch,
    Part,
    Fx,
    Master,
}

/// Value curve for a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Linear,
    Exp,
    Int,
    Enum(&'static [&'static str]),
    Bool,
}

/// Display unit for a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    None,
    Hz,
    Sec,
    Ms,
    Semi,
    Cents,
    Db,
    Percent,
}

/// One row of the parameter table.
#[derive(Debug, PartialEq)]
pub struct ParamDef {
    pub id: ParamId,
    pub key: &'static str,
    pub name: &'static str,
    pub scope: Scope,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub curve: Curve,
    pub unit: Unit,
    pub cc: Option<u8>,
    pub nrpn: u16,
}

// ── Count constants (computed at compile time from PARAMS) ─────────────────────────────────────────

const fn count_scope(scope: Scope) -> usize {
    let mut count = 0usize;
    let mut i = 0;
    while i < PARAMS.len() {
        let p_scope = PARAMS[i].scope;
        // Manual match instead of `==` because PartialEq::eq is not const.
        if (matches!(p_scope, Scope::Patch) && matches!(scope, Scope::Patch))
            || (matches!(p_scope, Scope::Part) && matches!(scope, Scope::Part))
            || (matches!(p_scope, Scope::Fx) && matches!(scope, Scope::Fx))
            || (matches!(p_scope, Scope::Master) && matches!(scope, Scope::Master))
        {
            count += 1;
        }
        i += 1;
    }
    count
}

/// Number of Patch-scope parameters.
pub const NUM_PATCH_PARAMS: usize = count_scope(Scope::Patch);

/// Number of Part-scope parameters.
pub const NUM_PART_PARAMS: usize = count_scope(Scope::Part);

/// Number of Fx-scope parameters (zero for now).
pub const NUM_FX_PARAMS: usize = count_scope(Scope::Fx);

/// Number of Master-scope parameters.
pub const NUM_MASTER_PARAMS: usize = count_scope(Scope::Master);

/// Names of the modulation sources, in `modulation::matrix::Src` order (`matrix.n.source`).
pub const MOD_SOURCE_NAMES: &[&str] = &[
    "none",
    "env1",
    "env2",
    "env3",
    "lfo1",
    "lfo2",
    "velocity",
    "key",
    "modwheel",
    "pitchbend",
    "aftertouch",
    "expression",
    "cc1",
    "cc2",
    "random",
];

/// Names of the modulation destinations, in `modulation::matrix::Dest` order (`matrix.n.dest`).
pub const MOD_DEST_NAMES: &[&str] = &[
    "pitch",
    "osc1.pitch",
    "osc2.pitch",
    "osc1.level",
    "osc2.level",
    "noise.level",
    "pulse.width",
    "cutoff",
    "resonance",
    "wt.pos1",
    "wt.pos2",
    "fm.index",
    "fm.op1.level",
    "fm.op2.level",
    "fm.op3.level",
    "fm.op4.level",
    "amp",
    "pan",
    "lfo1.rate",
    "lfo2.rate",
    "fx.send1",
    "fx.send2",
    "fx.send3",
];

// ── Parameter table ─────────────────────────────────────────────────────────────────────────────────

pub static PARAMS: &[ParamDef] = &[
    // ── Patch-scope (0–99) ──────────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(0),
        key: "engine",
        name: "Engine",
        scope: Scope::Patch,
        min: 0.0,
        max: 3.0,
        default: 0.0,
        curve: Curve::Enum(&["sub", "fm", "wavetable", "drum"]),
        unit: Unit::None,
        cc: None,
        nrpn: 0,
    },
    ParamDef {
        id: ParamId(1),
        key: "voice.mode",
        name: "Voice mode",
        scope: Scope::Patch,
        min: 0.0,
        max: 2.0,
        default: 0.0,
        curve: Curve::Enum(&["poly", "mono", "legato"]),
        unit: Unit::None,
        cc: None,
        nrpn: 1,
    },
    ParamDef {
        id: ParamId(2),
        key: "glide.mode",
        name: "Glide mode",
        scope: Scope::Patch,
        min: 0.0,
        max: 2.0,
        default: 0.0,
        curve: Curve::Enum(&["off", "always", "legato"]),
        unit: Unit::None,
        cc: None,
        nrpn: 2,
    },
    ParamDef {
        id: ParamId(3),
        key: "glide.time",
        name: "Glide time",
        scope: Scope::Patch,
        min: 0.001,
        max: 10.0,
        default: 0.1,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 3,
    },
    ParamDef {
        id: ParamId(4),
        key: "amp.level",
        name: "Amp level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 4,
    },
    ParamDef {
        id: ParamId(5),
        key: "amp.pan",
        name: "Pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 5,
    },
    ParamDef {
        id: ParamId(6),
        key: "pitch.bend_range",
        name: "Pitch-bend range",
        scope: Scope::Patch,
        min: 0.0,
        max: 24.0,
        default: 2.0,
        curve: Curve::Int,
        unit: Unit::Semi,
        cc: None,
        nrpn: 6,
    },
    // ── Envelope 1 (100–104): Amp envelope ─────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(100),
        key: "env1.attack",
        name: "Amp attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.005,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: Some(73),
        nrpn: 128,
    },
    ParamDef {
        id: ParamId(101),
        key: "env1.decay",
        name: "Amp decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: Some(75),
        nrpn: 129,
    },
    ParamDef {
        id: ParamId(102),
        key: "env1.sustain",
        name: "Amp sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 130,
    },
    ParamDef {
        id: ParamId(103),
        key: "env1.release",
        name: "Amp release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: Some(72),
        nrpn: 131,
    },
    ParamDef {
        id: ParamId(104),
        key: "env1.velocity",
        name: "Amp velocity sens.",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.7,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 132,
    },
    // ── Envelope 2 (105–109): Filter envelope ─────────────────────────────────────────────────
    ParamDef {
        id: ParamId(105),
        key: "env2.attack",
        name: "Filter env attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.005,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 133,
    },
    ParamDef {
        id: ParamId(106),
        key: "env2.decay",
        name: "Filter env decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 134,
    },
    ParamDef {
        id: ParamId(107),
        key: "env2.sustain",
        name: "Filter env sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 135,
    },
    ParamDef {
        id: ParamId(108),
        key: "env2.release",
        name: "Filter env release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 136,
    },
    ParamDef {
        id: ParamId(109),
        key: "env2.velocity",
        name: "Filter env velocity sens.",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 137,
    },
    // ── Envelope 3 (110–114): Mod envelope ─────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(110),
        key: "env3.attack",
        name: "Mod env attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.01,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 138,
    },
    ParamDef {
        id: ParamId(111),
        key: "env3.decay",
        name: "Mod env decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 139,
    },
    ParamDef {
        id: ParamId(112),
        key: "env3.sustain",
        name: "Mod env sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 140,
    },
    ParamDef {
        id: ParamId(113),
        key: "env3.release",
        name: "Mod env release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 141,
    },
    ParamDef {
        id: ParamId(114),
        key: "env3.velocity",
        name: "Mod env velocity sens.",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 142,
    },
    // ── LFO 1 (120–126) ───────────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(120),
        key: "lfo1.shape",
        name: "LFO 1 shape",
        scope: Scope::Patch,
        min: 0.0,
        max: 4.0,
        default: 0.0,
        curve: Curve::Enum(&["sine", "triangle", "saw", "square", "sh"]),
        unit: Unit::None,
        cc: None,
        nrpn: 148,
    },
    ParamDef {
        id: ParamId(121),
        key: "lfo1.rate",
        name: "LFO 1 rate",
        scope: Scope::Patch,
        min: 0.01,
        max: 50.0,
        default: 5.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: Some(76),
        nrpn: 149,
    },
    ParamDef {
        id: ParamId(122),
        key: "lfo1.sync",
        name: "LFO 1 sync",
        scope: Scope::Patch,
        min: 0.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Enum(&[
            "off", "1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/4.", "1/8.", "1/16.", "1/4t", "1/8t", "1/16t",
        ]),
        unit: Unit::None,
        cc: None,
        nrpn: 150,
    },
    ParamDef {
        id: ParamId(123),
        key: "lfo1.delay",
        name: "LFO 1 delay",
        scope: Scope::Patch,
        min: 0.0,
        max: 5.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Sec,
        cc: None,
        nrpn: 151,
    },
    ParamDef {
        id: ParamId(124),
        key: "lfo1.fade",
        name: "LFO 1 fade-in",
        scope: Scope::Patch,
        min: 0.0,
        max: 5.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Sec,
        cc: None,
        nrpn: 152,
    },
    ParamDef {
        id: ParamId(125),
        key: "lfo1.retrigger",
        name: "LFO 1 key retrigger",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 153,
    },
    ParamDef {
        id: ParamId(126),
        key: "lfo1.pitch_depth",
        name: "Vibrato depth (mod wheel)",
        scope: Scope::Patch,
        min: 0.0,
        max: 12.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: Some(77),
        nrpn: 154,
    },
    // ── LFO 2 (130–135): same as LFO 1 minus pitch_depth, no cc, rate default 0.5 ────────────
    ParamDef {
        id: ParamId(130),
        key: "lfo2.shape",
        name: "LFO 2 shape",
        scope: Scope::Patch,
        min: 0.0,
        max: 4.0,
        default: 0.0,
        curve: Curve::Enum(&["sine", "triangle", "saw", "square", "sh"]),
        unit: Unit::None,
        cc: None,
        nrpn: 158,
    },
    ParamDef {
        id: ParamId(131),
        key: "lfo2.rate",
        name: "LFO 2 rate",
        scope: Scope::Patch,
        min: 0.01,
        max: 50.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 159,
    },
    ParamDef {
        id: ParamId(132),
        key: "lfo2.sync",
        name: "LFO 2 sync",
        scope: Scope::Patch,
        min: 0.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Enum(&[
            "off", "1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/4.", "1/8.", "1/16.", "1/4t", "1/8t", "1/16t",
        ]),
        unit: Unit::None,
        cc: None,
        nrpn: 160,
    },
    ParamDef {
        id: ParamId(133),
        key: "lfo2.delay",
        name: "LFO 2 delay",
        scope: Scope::Patch,
        min: 0.0,
        max: 5.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Sec,
        cc: None,
        nrpn: 161,
    },
    ParamDef {
        id: ParamId(134),
        key: "lfo2.fade",
        name: "LFO 2 fade-in",
        scope: Scope::Patch,
        min: 0.0,
        max: 5.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Sec,
        cc: None,
        nrpn: 162,
    },
    ParamDef {
        id: ParamId(135),
        key: "lfo2.retrigger",
        name: "LFO 2 key retrigger",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 163,
    },
    // ── Modulation matrix (200–299) ──────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(200),
        key: "matrix.1.source",
        name: "Mod 1 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 256,
    },
    ParamDef {
        id: ParamId(201),
        key: "matrix.1.dest",
        name: "Mod 1 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 257,
    },
    ParamDef {
        id: ParamId(202),
        key: "matrix.1.amount",
        name: "Mod 1 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 258,
    },
    ParamDef {
        id: ParamId(203),
        key: "matrix.2.source",
        name: "Mod 2 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 259,
    },
    ParamDef {
        id: ParamId(204),
        key: "matrix.2.dest",
        name: "Mod 2 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 260,
    },
    ParamDef {
        id: ParamId(205),
        key: "matrix.2.amount",
        name: "Mod 2 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 261,
    },
    ParamDef {
        id: ParamId(206),
        key: "matrix.3.source",
        name: "Mod 3 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 262,
    },
    ParamDef {
        id: ParamId(207),
        key: "matrix.3.dest",
        name: "Mod 3 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 263,
    },
    ParamDef {
        id: ParamId(208),
        key: "matrix.3.amount",
        name: "Mod 3 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 264,
    },
    ParamDef {
        id: ParamId(209),
        key: "matrix.4.source",
        name: "Mod 4 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 265,
    },
    ParamDef {
        id: ParamId(210),
        key: "matrix.4.dest",
        name: "Mod 4 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 266,
    },
    ParamDef {
        id: ParamId(211),
        key: "matrix.4.amount",
        name: "Mod 4 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 267,
    },
    ParamDef {
        id: ParamId(212),
        key: "matrix.5.source",
        name: "Mod 5 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 268,
    },
    ParamDef {
        id: ParamId(213),
        key: "matrix.5.dest",
        name: "Mod 5 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 269,
    },
    ParamDef {
        id: ParamId(214),
        key: "matrix.5.amount",
        name: "Mod 5 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 270,
    },
    ParamDef {
        id: ParamId(215),
        key: "matrix.6.source",
        name: "Mod 6 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 271,
    },
    ParamDef {
        id: ParamId(216),
        key: "matrix.6.dest",
        name: "Mod 6 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 272,
    },
    ParamDef {
        id: ParamId(217),
        key: "matrix.6.amount",
        name: "Mod 6 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 273,
    },
    ParamDef {
        id: ParamId(218),
        key: "matrix.7.source",
        name: "Mod 7 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 274,
    },
    ParamDef {
        id: ParamId(219),
        key: "matrix.7.dest",
        name: "Mod 7 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 275,
    },
    ParamDef {
        id: ParamId(220),
        key: "matrix.7.amount",
        name: "Mod 7 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 276,
    },
    ParamDef {
        id: ParamId(221),
        key: "matrix.8.source",
        name: "Mod 8 source",
        scope: Scope::Patch,
        min: 0.0,
        max: 14.0,
        default: 0.0,
        curve: Curve::Enum(MOD_SOURCE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 277,
    },
    ParamDef {
        id: ParamId(222),
        key: "matrix.8.dest",
        name: "Mod 8 destination",
        scope: Scope::Patch,
        min: 0.0,
        max: 22.0,
        default: 0.0,
        curve: Curve::Enum(MOD_DEST_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 278,
    },
    ParamDef {
        id: ParamId(223),
        key: "matrix.8.amount",
        name: "Mod 8 amount",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 279,
    },
    ParamDef {
        id: ParamId(224),
        key: "matrix.cc1",
        name: "Mod source CC 1",
        scope: Scope::Patch,
        min: 0.0,
        max: 119.0,
        default: 16.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 280,
    },
    ParamDef {
        id: ParamId(225),
        key: "matrix.cc2",
        name: "Mod source CC 2",
        scope: Scope::Patch,
        min: 0.0,
        max: 119.0,
        default: 17.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 281,
    },
    // ── Subtractive oscillators and filter (300–399) ─────────────────────────────────────────────
    ParamDef {
        id: ParamId(300),
        key: "osc1.shape",
        name: "Osc 1 shape",
        scope: Scope::Patch,
        min: 0.0,
        max: 3.0,
        default: 0.0,
        curve: Curve::Enum(&["saw", "pulse", "triangle", "sine"]),
        unit: Unit::None,
        cc: None,
        nrpn: 384,
    },
    ParamDef {
        id: ParamId(301),
        key: "osc1.octave",
        name: "Osc 1 octave",
        scope: Scope::Patch,
        min: -2.0,
        max: 2.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 385,
    },
    ParamDef {
        id: ParamId(302),
        key: "osc1.semi",
        name: "Osc 1 semitone",
        scope: Scope::Patch,
        min: -12.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::Semi,
        cc: None,
        nrpn: 386,
    },
    ParamDef {
        id: ParamId(303),
        key: "osc1.fine",
        name: "Osc 1 fine tune",
        scope: Scope::Patch,
        min: -100.0,
        max: 100.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 387,
    },
    ParamDef {
        id: ParamId(304),
        key: "osc1.level",
        name: "Osc 1 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 388,
    },
    ParamDef {
        id: ParamId(305),
        key: "osc2.shape",
        name: "Osc 2 shape",
        scope: Scope::Patch,
        min: 0.0,
        max: 3.0,
        default: 0.0,
        curve: Curve::Enum(&["saw", "pulse", "triangle", "sine"]),
        unit: Unit::None,
        cc: None,
        nrpn: 389,
    },
    ParamDef {
        id: ParamId(306),
        key: "osc2.octave",
        name: "Osc 2 octave",
        scope: Scope::Patch,
        min: -2.0,
        max: 2.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 390,
    },
    ParamDef {
        id: ParamId(307),
        key: "osc2.semi",
        name: "Osc 2 semitone",
        scope: Scope::Patch,
        min: -12.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::Semi,
        cc: None,
        nrpn: 391,
    },
    ParamDef {
        id: ParamId(308),
        key: "osc2.fine",
        name: "Osc 2 fine tune",
        scope: Scope::Patch,
        min: -100.0,
        max: 100.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 392,
    },
    ParamDef {
        id: ParamId(309),
        key: "osc2.level",
        name: "Osc 2 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 393,
    },
    ParamDef {
        id: ParamId(310),
        key: "osc2.sync",
        name: "Osc 2 hard sync",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 394,
    },
    ParamDef {
        id: ParamId(311),
        key: "osc.pulse_width",
        name: "Pulse width",
        scope: Scope::Patch,
        min: 0.05,
        max: 0.95,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 395,
    },
    ParamDef {
        id: ParamId(312),
        key: "sub.level",
        name: "Sub oscillator level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 396,
    },
    ParamDef {
        id: ParamId(313),
        key: "noise.level",
        name: "Noise level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 397,
    },
    ParamDef {
        id: ParamId(314),
        key: "filter.type",
        name: "Filter type",
        scope: Scope::Patch,
        min: 0.0,
        max: 3.0,
        default: 0.0,
        curve: Curve::Enum(&["lowpass", "bandpass", "highpass", "notch"]),
        unit: Unit::None,
        cc: None,
        nrpn: 398,
    },
    ParamDef {
        id: ParamId(315),
        key: "filter.cutoff",
        name: "Filter cutoff",
        scope: Scope::Patch,
        min: 20.0,
        max: 20000.0,
        default: 20000.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: Some(74),
        nrpn: 399,
    },
    ParamDef {
        id: ParamId(316),
        key: "filter.resonance",
        name: "Filter resonance",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(71),
        nrpn: 400,
    },
    ParamDef {
        id: ParamId(317),
        key: "filter.env_amount",
        name: "Filter envelope amount (octaves)",
        scope: Scope::Patch,
        min: -8.0,
        max: 8.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 401,
    },
    ParamDef {
        id: ParamId(318),
        key: "filter.keytrack",
        name: "Filter key tracking",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 402,
    },
    ParamDef {
        id: ParamId(319),
        key: "filter.drive",
        name: "Filter drive",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 403,
    },
    // ── FM (400–499) ─────────────────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(400),
        key: "fm.algorithm",
        name: "FM algorithm",
        scope: Scope::Patch,
        min: 0.0,
        max: 7.0,
        default: 0.0,
        curve: Curve::Enum(&["1", "2", "3", "4", "5", "6", "7", "8"]),
        unit: Unit::None,
        cc: None,
        nrpn: 512,
    },
    ParamDef {
        id: ParamId(401),
        key: "fm.feedback",
        name: "FM feedback (operator 4)",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 513,
    },
    ParamDef {
        id: ParamId(410),
        key: "fm.op1.ratio",
        name: "Op 1 ratio",
        scope: Scope::Patch,
        min: 0.5,
        max: 16.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 522,
    },
    ParamDef {
        id: ParamId(411),
        key: "fm.op1.fixed",
        name: "Op 1 fixed frequency",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 523,
    },
    ParamDef {
        id: ParamId(412),
        key: "fm.op1.freq",
        name: "Op 1 frequency",
        scope: Scope::Patch,
        min: 1.0,
        max: 8000.0,
        default: 440.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 524,
    },
    ParamDef {
        id: ParamId(413),
        key: "fm.op1.fine",
        name: "Op 1 fine tune",
        scope: Scope::Patch,
        min: -50.0,
        max: 50.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 525,
    },
    ParamDef {
        id: ParamId(414),
        key: "fm.op1.level",
        name: "Op 1 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 526,
    },
    ParamDef {
        id: ParamId(415),
        key: "fm.op1.attack",
        name: "Op 1 attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.001,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 527,
    },
    ParamDef {
        id: ParamId(416),
        key: "fm.op1.decay",
        name: "Op 1 decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 1.0,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 528,
    },
    ParamDef {
        id: ParamId(417),
        key: "fm.op1.sustain",
        name: "Op 1 sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 529,
    },
    ParamDef {
        id: ParamId(418),
        key: "fm.op1.release",
        name: "Op 1 release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 530,
    },
    ParamDef {
        id: ParamId(419),
        key: "fm.op1.velocity",
        name: "Op 1 velocity sensitivity",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 531,
    },
    ParamDef {
        id: ParamId(420),
        key: "fm.op2.ratio",
        name: "Op 2 ratio",
        scope: Scope::Patch,
        min: 0.5,
        max: 16.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 532,
    },
    ParamDef {
        id: ParamId(421),
        key: "fm.op2.fixed",
        name: "Op 2 fixed frequency",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 533,
    },
    ParamDef {
        id: ParamId(422),
        key: "fm.op2.freq",
        name: "Op 2 frequency",
        scope: Scope::Patch,
        min: 1.0,
        max: 8000.0,
        default: 440.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 534,
    },
    ParamDef {
        id: ParamId(423),
        key: "fm.op2.fine",
        name: "Op 2 fine tune",
        scope: Scope::Patch,
        min: -50.0,
        max: 50.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 535,
    },
    ParamDef {
        id: ParamId(424),
        key: "fm.op2.level",
        name: "Op 2 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 536,
    },
    ParamDef {
        id: ParamId(425),
        key: "fm.op2.attack",
        name: "Op 2 attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.001,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 537,
    },
    ParamDef {
        id: ParamId(426),
        key: "fm.op2.decay",
        name: "Op 2 decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 1.0,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 538,
    },
    ParamDef {
        id: ParamId(427),
        key: "fm.op2.sustain",
        name: "Op 2 sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 539,
    },
    ParamDef {
        id: ParamId(428),
        key: "fm.op2.release",
        name: "Op 2 release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 540,
    },
    ParamDef {
        id: ParamId(429),
        key: "fm.op2.velocity",
        name: "Op 2 velocity sensitivity",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 541,
    },
    ParamDef {
        id: ParamId(430),
        key: "fm.op3.ratio",
        name: "Op 3 ratio",
        scope: Scope::Patch,
        min: 0.5,
        max: 16.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 542,
    },
    ParamDef {
        id: ParamId(431),
        key: "fm.op3.fixed",
        name: "Op 3 fixed frequency",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 543,
    },
    ParamDef {
        id: ParamId(432),
        key: "fm.op3.freq",
        name: "Op 3 frequency",
        scope: Scope::Patch,
        min: 1.0,
        max: 8000.0,
        default: 440.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 544,
    },
    ParamDef {
        id: ParamId(433),
        key: "fm.op3.fine",
        name: "Op 3 fine tune",
        scope: Scope::Patch,
        min: -50.0,
        max: 50.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 545,
    },
    ParamDef {
        id: ParamId(434),
        key: "fm.op3.level",
        name: "Op 3 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 546,
    },
    ParamDef {
        id: ParamId(435),
        key: "fm.op3.attack",
        name: "Op 3 attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.001,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 547,
    },
    ParamDef {
        id: ParamId(436),
        key: "fm.op3.decay",
        name: "Op 3 decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 1.0,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 548,
    },
    ParamDef {
        id: ParamId(437),
        key: "fm.op3.sustain",
        name: "Op 3 sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 549,
    },
    ParamDef {
        id: ParamId(438),
        key: "fm.op3.release",
        name: "Op 3 release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 550,
    },
    ParamDef {
        id: ParamId(439),
        key: "fm.op3.velocity",
        name: "Op 3 velocity sensitivity",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 551,
    },
    ParamDef {
        id: ParamId(440),
        key: "fm.op4.ratio",
        name: "Op 4 ratio",
        scope: Scope::Patch,
        min: 0.5,
        max: 16.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 552,
    },
    ParamDef {
        id: ParamId(441),
        key: "fm.op4.fixed",
        name: "Op 4 fixed frequency",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 553,
    },
    ParamDef {
        id: ParamId(442),
        key: "fm.op4.freq",
        name: "Op 4 frequency",
        scope: Scope::Patch,
        min: 1.0,
        max: 8000.0,
        default: 440.0,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 554,
    },
    ParamDef {
        id: ParamId(443),
        key: "fm.op4.fine",
        name: "Op 4 fine tune",
        scope: Scope::Patch,
        min: -50.0,
        max: 50.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 555,
    },
    ParamDef {
        id: ParamId(444),
        key: "fm.op4.level",
        name: "Op 4 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 556,
    },
    ParamDef {
        id: ParamId(445),
        key: "fm.op4.attack",
        name: "Op 4 attack",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.001,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 557,
    },
    ParamDef {
        id: ParamId(446),
        key: "fm.op4.decay",
        name: "Op 4 decay",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 1.0,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 558,
    },
    ParamDef {
        id: ParamId(447),
        key: "fm.op4.sustain",
        name: "Op 4 sustain",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 559,
    },
    ParamDef {
        id: ParamId(448),
        key: "fm.op4.release",
        name: "Op 4 release",
        scope: Scope::Patch,
        min: 0.0005,
        max: 20.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 560,
    },
    ParamDef {
        id: ParamId(449),
        key: "fm.op4.velocity",
        name: "Op 4 velocity sensitivity",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 561,
    },
    // ── Wavetable (500–599) ───────────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(500),
        key: "wt.osc1.table",
        name: "Wavetable 1",
        scope: Scope::Patch,
        min: 0.0,
        max: 15.0,
        default: 0.0,
        curve: Curve::Enum(&crate::dsp::wavetable::TABLE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 640,
    },
    ParamDef {
        id: ParamId(501),
        key: "wt.osc1.pos",
        name: "Wavetable 1 position",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 641,
    },
    ParamDef {
        id: ParamId(502),
        key: "wt.osc1.level",
        name: "Wavetable 1 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 642,
    },
    ParamDef {
        id: ParamId(503),
        key: "wt.osc2.table",
        name: "Wavetable 2",
        scope: Scope::Patch,
        min: 0.0,
        max: 15.0,
        default: 1.0,
        curve: Curve::Enum(&crate::dsp::wavetable::TABLE_NAMES),
        unit: Unit::None,
        cc: None,
        nrpn: 643,
    },
    ParamDef {
        id: ParamId(504),
        key: "wt.osc2.pos",
        name: "Wavetable 2 position",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 644,
    },
    ParamDef {
        id: ParamId(505),
        key: "wt.osc2.level",
        name: "Wavetable 2 level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 645,
    },
    ParamDef {
        id: ParamId(506),
        key: "wt.osc2.semi",
        name: "Wavetable 2 semitone",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::Semi,
        cc: None,
        nrpn: 646,
    },
    ParamDef {
        id: ParamId(507),
        key: "wt.osc2.fine",
        name: "Wavetable 2 fine tune",
        scope: Scope::Patch,
        min: -100.0,
        max: 100.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 647,
    },
    ParamDef {
        id: ParamId(600),
        key: "drum.kick.tune",
        name: "Kick tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 768,
    },
    ParamDef {
        id: ParamId(601),
        key: "drum.kick.decay",
        name: "Kick decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.45,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 769,
    },
    ParamDef {
        id: ParamId(602),
        key: "drum.kick.tone",
        name: "Kick tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 770,
    },
    ParamDef {
        id: ParamId(603),
        key: "drum.kick.snap",
        name: "Kick snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 771,
    },
    ParamDef {
        id: ParamId(604),
        key: "drum.kick.level",
        name: "Kick level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 772,
    },
    ParamDef {
        id: ParamId(605),
        key: "drum.kick.pan",
        name: "Kick pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 773,
    },
    ParamDef {
        id: ParamId(606),
        key: "drum.snare.tune",
        name: "Snare tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 774,
    },
    ParamDef {
        id: ParamId(607),
        key: "drum.snare.decay",
        name: "Snare decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.2,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 775,
    },
    ParamDef {
        id: ParamId(608),
        key: "drum.snare.tone",
        name: "Snare tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 776,
    },
    ParamDef {
        id: ParamId(609),
        key: "drum.snare.snap",
        name: "Snare snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 777,
    },
    ParamDef {
        id: ParamId(610),
        key: "drum.snare.level",
        name: "Snare level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 778,
    },
    ParamDef {
        id: ParamId(611),
        key: "drum.snare.pan",
        name: "Snare pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 779,
    },
    ParamDef {
        id: ParamId(612),
        key: "drum.clap.tune",
        name: "Clap tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 780,
    },
    ParamDef {
        id: ParamId(613),
        key: "drum.clap.decay",
        name: "Clap decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 781,
    },
    ParamDef {
        id: ParamId(614),
        key: "drum.clap.tone",
        name: "Clap tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 782,
    },
    ParamDef {
        id: ParamId(615),
        key: "drum.clap.snap",
        name: "Clap snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 783,
    },
    ParamDef {
        id: ParamId(616),
        key: "drum.clap.level",
        name: "Clap level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 784,
    },
    ParamDef {
        id: ParamId(617),
        key: "drum.clap.pan",
        name: "Clap pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 785,
    },
    ParamDef {
        id: ParamId(618),
        key: "drum.chat.tune",
        name: "Closed hat tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 786,
    },
    ParamDef {
        id: ParamId(619),
        key: "drum.chat.decay",
        name: "Closed hat decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.06,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 787,
    },
    ParamDef {
        id: ParamId(620),
        key: "drum.chat.tone",
        name: "Closed hat tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 788,
    },
    ParamDef {
        id: ParamId(621),
        key: "drum.chat.snap",
        name: "Closed hat snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 789,
    },
    ParamDef {
        id: ParamId(622),
        key: "drum.chat.level",
        name: "Closed hat level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 790,
    },
    ParamDef {
        id: ParamId(623),
        key: "drum.chat.pan",
        name: "Closed hat pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 791,
    },
    ParamDef {
        id: ParamId(624),
        key: "drum.ohat.tune",
        name: "Open hat tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 792,
    },
    ParamDef {
        id: ParamId(625),
        key: "drum.ohat.decay",
        name: "Open hat decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.5,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 793,
    },
    ParamDef {
        id: ParamId(626),
        key: "drum.ohat.tone",
        name: "Open hat tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 794,
    },
    ParamDef {
        id: ParamId(627),
        key: "drum.ohat.snap",
        name: "Open hat snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 795,
    },
    ParamDef {
        id: ParamId(628),
        key: "drum.ohat.level",
        name: "Open hat level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 796,
    },
    ParamDef {
        id: ParamId(629),
        key: "drum.ohat.pan",
        name: "Open hat pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 797,
    },
    ParamDef {
        id: ParamId(630),
        key: "drum.tom.tune",
        name: "Tom tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 798,
    },
    ParamDef {
        id: ParamId(631),
        key: "drum.tom.decay",
        name: "Tom decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.35,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 799,
    },
    ParamDef {
        id: ParamId(632),
        key: "drum.tom.tone",
        name: "Tom tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 800,
    },
    ParamDef {
        id: ParamId(633),
        key: "drum.tom.snap",
        name: "Tom snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 801,
    },
    ParamDef {
        id: ParamId(634),
        key: "drum.tom.level",
        name: "Tom level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 802,
    },
    ParamDef {
        id: ParamId(635),
        key: "drum.tom.pan",
        name: "Tom pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 803,
    },
    ParamDef {
        id: ParamId(636),
        key: "drum.perc.tune",
        name: "Perc tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 804,
    },
    ParamDef {
        id: ParamId(637),
        key: "drum.perc.decay",
        name: "Perc decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.15,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 805,
    },
    ParamDef {
        id: ParamId(638),
        key: "drum.perc.tone",
        name: "Perc tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 806,
    },
    ParamDef {
        id: ParamId(639),
        key: "drum.perc.snap",
        name: "Perc snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 807,
    },
    ParamDef {
        id: ParamId(640),
        key: "drum.perc.level",
        name: "Perc level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 808,
    },
    ParamDef {
        id: ParamId(641),
        key: "drum.perc.pan",
        name: "Perc pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 809,
    },
    ParamDef {
        id: ParamId(642),
        key: "drum.kick.drive",
        name: "Kick drive",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 810,
    },
    ParamDef {
        id: ParamId(643),
        key: "drum.cowbell.tune",
        name: "Cowbell tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 811,
    },
    ParamDef {
        id: ParamId(644),
        key: "drum.cowbell.decay",
        name: "Cowbell decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.3,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 812,
    },
    ParamDef {
        id: ParamId(645),
        key: "drum.cowbell.tone",
        name: "Cowbell tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 813,
    },
    ParamDef {
        id: ParamId(646),
        key: "drum.cowbell.snap",
        name: "Cowbell snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 814,
    },
    ParamDef {
        id: ParamId(647),
        key: "drum.cowbell.level",
        name: "Cowbell level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.7,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 815,
    },
    ParamDef {
        id: ParamId(648),
        key: "drum.cowbell.pan",
        name: "Cowbell pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 816,
    },
    ParamDef {
        id: ParamId(649),
        key: "drum.clave.tune",
        name: "Clave tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 817,
    },
    ParamDef {
        id: ParamId(650),
        key: "drum.clave.decay",
        name: "Clave decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 0.05,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 818,
    },
    ParamDef {
        id: ParamId(651),
        key: "drum.clave.tone",
        name: "Clave tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 819,
    },
    ParamDef {
        id: ParamId(652),
        key: "drum.clave.snap",
        name: "Clave snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 820,
    },
    ParamDef {
        id: ParamId(653),
        key: "drum.clave.level",
        name: "Clave level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.7,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 821,
    },
    ParamDef {
        id: ParamId(654),
        key: "drum.clave.pan",
        name: "Clave pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 822,
    },
    ParamDef {
        id: ParamId(655),
        key: "drum.cymbal.tune",
        name: "Cymbal tune",
        scope: Scope::Patch,
        min: -24.0,
        max: 24.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Semi,
        cc: None,
        nrpn: 823,
    },
    ParamDef {
        id: ParamId(656),
        key: "drum.cymbal.decay",
        name: "Cymbal decay",
        scope: Scope::Patch,
        min: 0.01,
        max: 2.0,
        default: 1.2,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 824,
    },
    ParamDef {
        id: ParamId(657),
        key: "drum.cymbal.tone",
        name: "Cymbal tone",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 825,
    },
    ParamDef {
        id: ParamId(658),
        key: "drum.cymbal.snap",
        name: "Cymbal snap",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 826,
    },
    ParamDef {
        id: ParamId(659),
        key: "drum.cymbal.level",
        name: "Cymbal level",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.6,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 827,
    },
    ParamDef {
        id: ParamId(660),
        key: "drum.cymbal.pan",
        name: "Cymbal pan",
        scope: Scope::Patch,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 828,
    },
    ParamDef {
        id: ParamId(661),
        key: "drum.map",
        name: "Drum note map",
        scope: Scope::Patch,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Enum(&["classic", "gm"]),
        unit: Unit::None,
        cc: None,
        nrpn: 829,
    },
    // ── Part-scope (1000–1099) ─────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(1000),
        key: "part.channel",
        name: "MIDI channel (0 = off)",
        scope: Scope::Part,
        min: 0.0,
        max: 16.0,
        default: 1.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1280,
    },
    ParamDef {
        id: ParamId(1001),
        key: "part.bank",
        name: "Bank (4 = factory)",
        scope: Scope::Part,
        min: 0.0,
        max: 4.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1281,
    },
    ParamDef {
        id: ParamId(1002),
        key: "part.program",
        name: "Program",
        scope: Scope::Part,
        min: 0.0,
        max: 127.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1282,
    },
    ParamDef {
        id: ParamId(1003),
        key: "part.volume",
        name: "Part volume",
        scope: Scope::Part,
        min: 0.0,
        max: 1.0,
        default: 0.8,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(7),
        nrpn: 1283,
    },
    ParamDef {
        id: ParamId(1004),
        key: "part.pan",
        name: "Part pan",
        scope: Scope::Part,
        min: -1.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: Some(10),
        nrpn: 1284,
    },
    ParamDef {
        id: ParamId(1005),
        key: "part.transpose",
        name: "Transpose",
        scope: Scope::Part,
        min: -48.0,
        max: 48.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::Semi,
        cc: None,
        nrpn: 1285,
    },
    ParamDef {
        id: ParamId(1006),
        key: "part.tune",
        name: "Fine tune",
        scope: Scope::Part,
        min: -100.0,
        max: 100.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Cents,
        cc: None,
        nrpn: 1286,
    },
    ParamDef {
        id: ParamId(1007),
        key: "part.key_low",
        name: "Key range low",
        scope: Scope::Part,
        min: 0.0,
        max: 127.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1287,
    },
    ParamDef {
        id: ParamId(1008),
        key: "part.key_high",
        name: "Key range high",
        scope: Scope::Part,
        min: 0.0,
        max: 127.0,
        default: 127.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1288,
    },
    ParamDef {
        id: ParamId(1009),
        key: "part.vel_low",
        name: "Velocity range low",
        scope: Scope::Part,
        min: 1.0,
        max: 127.0,
        default: 1.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1289,
    },
    ParamDef {
        id: ParamId(1010),
        key: "part.vel_high",
        name: "Velocity range high",
        scope: Scope::Part,
        min: 1.0,
        max: 127.0,
        default: 127.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1290,
    },
    ParamDef {
        id: ParamId(1011),
        key: "part.send_chorus",
        name: "Chorus send",
        scope: Scope::Part,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(93),
        nrpn: 1291,
    },
    ParamDef {
        id: ParamId(1012),
        key: "part.send_delay",
        name: "Delay send",
        scope: Scope::Part,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(94),
        nrpn: 1292,
    },
    ParamDef {
        id: ParamId(1013),
        key: "part.send_reverb",
        name: "Reverb send",
        scope: Scope::Part,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(91),
        nrpn: 1293,
    },
    ParamDef {
        id: ParamId(1014),
        key: "part.max_voices",
        name: "Max voices",
        scope: Scope::Part,
        min: 1.0,
        max: 16.0,
        default: 16.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1294,
    },
    ParamDef {
        id: ParamId(1015),
        key: "part.reserved",
        name: "Reserved voices",
        scope: Scope::Part,
        min: 0.0,
        max: 16.0,
        default: 0.0,
        curve: Curve::Int,
        unit: Unit::None,
        cc: None,
        nrpn: 1295,
    },
    // Expression (GM CC 11): a second volume, multiplied with `part.volume`, for fades the generator writes (SPEC
    // §13.15.4: ambient's layer fades, minimal's swells) without moving the mix's part volumes.
    ParamDef {
        id: ParamId(1016),
        key: "part.expression",
        name: "Expression",
        scope: Scope::Part,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: Some(11),
        nrpn: 1296,
    },
    // ── FX (1100–1199) ───────────────────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(1100),
        key: "chorus.on",
        name: "Chorus on",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 1408,
    },
    ParamDef {
        id: ParamId(1101),
        key: "chorus.mode",
        name: "Chorus mode",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Enum(&["chorus", "flanger"]),
        unit: Unit::None,
        cc: None,
        nrpn: 1409,
    },
    ParamDef {
        id: ParamId(1102),
        key: "chorus.rate",
        name: "Chorus rate",
        scope: Scope::Fx,
        min: 0.05,
        max: 5.0,
        default: 0.6,
        curve: Curve::Exp,
        unit: Unit::Hz,
        cc: None,
        nrpn: 1410,
    },
    ParamDef {
        id: ParamId(1103),
        key: "chorus.depth",
        name: "Chorus depth",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.5,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1411,
    },
    ParamDef {
        id: ParamId(1104),
        key: "chorus.delay",
        name: "Chorus delay",
        scope: Scope::Fx,
        min: 1.0,
        max: 20.0,
        default: 8.0,
        curve: Curve::Linear,
        unit: Unit::Ms,
        cc: None,
        nrpn: 1412,
    },
    ParamDef {
        id: ParamId(1105),
        key: "chorus.feedback",
        name: "Flanger feedback",
        scope: Scope::Fx,
        min: -0.9,
        max: 0.9,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 1413,
    },
    ParamDef {
        id: ParamId(1110),
        key: "delay.on",
        name: "Delay on",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 1418,
    },
    ParamDef {
        id: ParamId(1111),
        key: "delay.time",
        name: "Delay time",
        scope: Scope::Fx,
        min: 10.0,
        max: 375.0,
        default: 375.0,
        curve: Curve::Linear,
        unit: Unit::Ms,
        cc: None,
        nrpn: 1419,
    },
    ParamDef {
        id: ParamId(1112),
        key: "delay.sync",
        name: "Delay sync (to master.tempo)",
        scope: Scope::Fx,
        min: 0.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Enum(&[
            "off", "1/1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/4.", "1/8.", "1/16.", "1/4t", "1/8t", "1/16t",
        ]),
        unit: Unit::None,
        cc: None,
        nrpn: 1420,
    },
    ParamDef {
        id: ParamId(1113),
        key: "delay.feedback",
        name: "Delay feedback",
        scope: Scope::Fx,
        min: 0.0,
        max: 0.95,
        default: 0.35,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1421,
    },
    ParamDef {
        id: ParamId(1114),
        key: "delay.damping",
        name: "Delay damping",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.3,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1422,
    },
    ParamDef {
        id: ParamId(1115),
        key: "delay.pingpong",
        name: "Delay ping-pong",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 1423,
    },
    ParamDef {
        id: ParamId(1120),
        key: "reverb.on",
        name: "Reverb on",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 1.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 1428,
    },
    ParamDef {
        id: ParamId(1121),
        key: "reverb.size",
        name: "Reverb size",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.6,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1429,
    },
    ParamDef {
        id: ParamId(1122),
        key: "reverb.decay",
        name: "Reverb decay (RT60)",
        scope: Scope::Fx,
        min: 0.2,
        max: 20.0,
        default: 2.0,
        curve: Curve::Exp,
        unit: Unit::Sec,
        cc: None,
        nrpn: 1430,
    },
    ParamDef {
        id: ParamId(1123),
        key: "reverb.damping",
        name: "Reverb damping",
        scope: Scope::Fx,
        min: 0.0,
        max: 1.0,
        default: 0.4,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1431,
    },
    ParamDef {
        id: ParamId(1124),
        key: "reverb.predelay",
        name: "Reverb pre-delay",
        scope: Scope::Fx,
        min: 0.0,
        max: 100.0,
        default: 10.0,
        curve: Curve::Linear,
        unit: Unit::Ms,
        cc: None,
        nrpn: 1432,
    },
    // ── Master-scope (1200–1299) ───────────────────────────────────────────────────────────────
    ParamDef {
        id: ParamId(1200),
        key: "master.volume",
        name: "Master volume",
        scope: Scope::Master,
        min: 0.0,
        max: 1.0,
        default: 0.7,
        curve: Curve::Linear,
        unit: Unit::Percent,
        cc: None,
        nrpn: 1536,
    },
    ParamDef {
        id: ParamId(1201),
        key: "master.a4",
        name: "Tuning (A4)",
        scope: Scope::Master,
        min: 415.0,
        max: 466.0,
        default: 440.0,
        curve: Curve::Linear,
        unit: Unit::Hz,
        cc: None,
        nrpn: 1537,
    },
    ParamDef {
        id: ParamId(1202),
        key: "master.tempo",
        name: "Tempo",
        scope: Scope::Master,
        min: 40.0,
        max: 240.0,
        default: 120.0,
        curve: Curve::Linear,
        unit: Unit::None,
        cc: None,
        nrpn: 1538,
    },
    ParamDef {
        id: ParamId(1203),
        key: "master.eq_low",
        name: "EQ low (200 Hz)",
        scope: Scope::Master,
        min: -12.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Db,
        cc: None,
        nrpn: 1539,
    },
    ParamDef {
        id: ParamId(1204),
        key: "master.eq_mid",
        name: "EQ mid (1 kHz)",
        scope: Scope::Master,
        min: -12.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Db,
        cc: None,
        nrpn: 1540,
    },
    ParamDef {
        id: ParamId(1205),
        key: "master.eq_high",
        name: "EQ high (5 kHz)",
        scope: Scope::Master,
        min: -12.0,
        max: 12.0,
        default: 0.0,
        curve: Curve::Linear,
        unit: Unit::Db,
        cc: None,
        nrpn: 1541,
    },
    ParamDef {
        id: ParamId(1206),
        key: "master.clock_out",
        name: "MIDI clock out",
        scope: Scope::Master,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Bool,
        unit: Unit::None,
        cc: None,
        nrpn: 1542,
    },
    ParamDef {
        id: ParamId(1207),
        key: "master.clock_source",
        name: "Clock source",
        scope: Scope::Master,
        min: 0.0,
        max: 1.0,
        default: 0.0,
        curve: Curve::Enum(&["internal", "midi"]),
        unit: Unit::None,
        cc: None,
        nrpn: 1543,
    },
];

// ── Lookup helpers ────────────────────────────────────────────────────────────────────────────────

/// Look up a parameter definition by id.
pub fn def(id: ParamId) -> Option<&'static ParamDef> {
    // Binary search is safe because PARAMS is sorted by id.
    match PARAMS.binary_search_by(|p| p.id.cmp(&id)) {
        Ok(i) => Some(&PARAMS[i]),
        Err(_) => None,
    }
}

/// Look up a parameter definition by key.
pub fn by_key(key: &str) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|&p| p.key == key)
}

/// Return `(scope, scope_index)` for a parameter id.
///
/// The scope index is a dense index within the scope (0-based).
pub fn scope_index(id: ParamId) -> Option<(Scope, usize)> {
    // One load from a table made at compile time (a binary search over PARAMS cost ~8 flash reads per call, and
    // the control code reads dozens of parameters per voice per block: PLAN M0.4 bench).
    let entry = *SCOPE_INDEX.get(usize::from(id.0))?;
    let scope = match entry >> 8 {
        0 => Scope::Patch,
        1 => Scope::Part,
        2 => Scope::Fx,
        3 => Scope::Master,
        _ => return None,
    };
    Some((scope, usize::from(entry & 0xFF)))
}

/// One past the highest parameter id.
const ID_LIMIT: usize = PARAMS[PARAMS.len() - 1].id.0 as usize + 1;
/// Marks an id with no parameter in [`SCOPE_INDEX`].
const NO_PARAM: u16 = 0xFFFF;

/// For each id: scope rank (0 Patch, 1 Part, 2 Fx, 3 Master) in the high byte, index within the scope in the low
/// byte; [`NO_PARAM`] for unused ids.
static SCOPE_INDEX: [u16; ID_LIMIT] = {
    let mut table = [NO_PARAM; ID_LIMIT];
    let mut i = 0;
    while i < PARAMS.len() {
        let scope = PARAMS[i].scope;
        let rank: u16 = match scope {
            Scope::Patch => 0,
            Scope::Part => 1,
            Scope::Fx => 2,
            Scope::Master => 3,
        };
        let index = i - scope_start(scope);
        assert!(index < 0xFF, "a scope has more than 255 parameters: widen SCOPE_INDEX");
        table[PARAMS[i].id.0 as usize] = (rank << 8) | index as u16;
        i += 1;
    }
    table
};

/// Index in `PARAMS` of a scope's first row. The table is sorted by id and the id ranges put the scopes in the
/// order Patch, Part, Fx, Master, so each scope's rows are contiguous (tested by `scopes_are_contiguous_in_order`).
const fn scope_start(scope: Scope) -> usize {
    match scope {
        Scope::Patch => 0,
        Scope::Part => NUM_PATCH_PARAMS,
        Scope::Fx => NUM_PATCH_PARAMS + NUM_PART_PARAMS,
        Scope::Master => NUM_PATCH_PARAMS + NUM_PART_PARAMS + NUM_FX_PARAMS,
    }
}

/// The parameter controlled by a MIDI CC number, if any (SPEC §8.3).
pub fn by_cc(cc: u8) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|p| p.cc == Some(cc))
}

/// The parameter with an NRPN number (MSB × 128 + LSB), if any (SPEC §8.4).
pub fn by_nrpn(nrpn: u16) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|p| p.nrpn == nrpn)
}

// ── Scope-array helpers ───────────────────────────────────────────────────────────────────────

/// Return an array of all Patch-scope `ParamDef` entries in table order.
pub fn patch_param_defs() -> &'static [ParamDef] {
    &PARAMS[..NUM_PATCH_PARAMS]
}

/// Return an array of all Part-scope `ParamDef` entries in table order.
pub fn part_param_defs() -> &'static [ParamDef] {
    &PARAMS[NUM_PATCH_PARAMS..NUM_PATCH_PARAMS + NUM_PART_PARAMS]
}

/// Return an array of all Fx-scope `ParamDef` entries in table order.
pub fn fx_param_defs() -> &'static [ParamDef] {
    &PARAMS[NUM_PATCH_PARAMS + NUM_PART_PARAMS..NUM_PATCH_PARAMS + NUM_PART_PARAMS + NUM_FX_PARAMS]
}

/// Return an array of all Master-scope `ParamDef` entries in table order.
pub fn master_param_defs() -> &'static [ParamDef] {
    &PARAMS[NUM_PATCH_PARAMS + NUM_PART_PARAMS + NUM_FX_PARAMS..]
}

// ── Normalised value helpers ──────────────────────────────────────────────────────────────────────

/// Convert a normalised value (0..1) into the parameter's native range.
pub fn from_normalised(d: &ParamDef, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    match d.curve {
        Curve::Linear => d.min + x * (d.max - d.min),
        Curve::Exp => d.min * libm::powf(d.max / d.min, x),
        Curve::Int => {
            let raw = d.min + x * (d.max - d.min);
            let v = roundf(raw) as i32;
            (v.clamp(d.min as i32, d.max as i32)) as f32
        }
        Curve::Enum(_) => {
            let raw = d.min + x * (d.max - d.min);
            let v = roundf(raw) as i32;
            (v.clamp(d.min as i32, d.max as i32)) as f32
        }
        Curve::Bool => {
            if x >= 0.5 {
                1.0
            } else {
                0.0
            }
        }
    }
}

/// Convert a parameter's native value to normalised (0..1).
pub fn to_normalised(d: &ParamDef, v: f32) -> f32 {
    let v = v.clamp(d.min, d.max);
    match d.curve {
        Curve::Linear => (v - d.min) / (d.max - d.min),
        Curve::Exp => libm::logf(v / d.min) / libm::logf(d.max / d.min),
        Curve::Int | Curve::Enum(_) | Curve::Bool => {
            let range = d.max - d.min;
            if range <= 0.0 {
                return 0.5;
            }
            (v - d.min) / range
        }
    }
}

/// Quantise a value to the parameter's valid range and step.
pub fn quantise(d: &ParamDef, v: f32) -> f32 {
    if !v.is_finite() {
        return d.default;
    }
    match d.curve {
        Curve::Linear => v.clamp(d.min, d.max),
        Curve::Exp => v.clamp(d.min, d.max),
        Curve::Int => {
            let v = v.clamp(d.min, d.max);
            (roundf(v) as i32) as f32
        }
        Curve::Enum(_) => {
            let v = v.clamp(d.min, d.max);
            (roundf(v) as i32) as f32
        }
        Curve::Bool => {
            let v = v.clamp(d.min, d.max);
            if v >= 0.5 { 1.0 } else { 0.0 }
        }
    }
}

// ── Id constants ──────────────────────────────────────────────────────────────────────────────────

pub mod ids {
    use super::ParamId;

    pub const ENGINE: ParamId = ParamId(0);
    pub const VOICE_MODE: ParamId = ParamId(1);
    pub const GLIDE_MODE: ParamId = ParamId(2);
    pub const GLIDE_TIME: ParamId = ParamId(3);
    pub const AMP_LEVEL: ParamId = ParamId(4);
    pub const AMP_PAN: ParamId = ParamId(5);
    pub const PITCH_BEND_RANGE: ParamId = ParamId(6);
    pub const ENV1_ATTACK: ParamId = ParamId(100);
    pub const ENV1_DECAY: ParamId = ParamId(101);
    pub const ENV1_SUSTAIN: ParamId = ParamId(102);
    pub const ENV1_RELEASE: ParamId = ParamId(103);
    pub const ENV1_VELOCITY: ParamId = ParamId(104);
    pub const ENV2_ATTACK: ParamId = ParamId(105);
    pub const ENV2_DECAY: ParamId = ParamId(106);
    pub const ENV2_SUSTAIN: ParamId = ParamId(107);
    pub const ENV2_RELEASE: ParamId = ParamId(108);
    pub const ENV2_VELOCITY: ParamId = ParamId(109);
    pub const ENV3_ATTACK: ParamId = ParamId(110);
    pub const ENV3_DECAY: ParamId = ParamId(111);
    pub const ENV3_SUSTAIN: ParamId = ParamId(112);
    pub const ENV3_RELEASE: ParamId = ParamId(113);
    pub const ENV3_VELOCITY: ParamId = ParamId(114);
    pub const LFO1_SHAPE: ParamId = ParamId(120);
    pub const LFO1_RATE: ParamId = ParamId(121);
    pub const LFO1_SYNC: ParamId = ParamId(122);
    pub const LFO1_DELAY: ParamId = ParamId(123);
    pub const LFO1_FADE: ParamId = ParamId(124);
    pub const LFO1_RETRIGGER: ParamId = ParamId(125);
    pub const LFO1_PITCH_DEPTH: ParamId = ParamId(126);
    pub const LFO2_SHAPE: ParamId = ParamId(130);
    pub const LFO2_RATE: ParamId = ParamId(131);
    pub const LFO2_SYNC: ParamId = ParamId(132);
    pub const LFO2_DELAY: ParamId = ParamId(133);
    pub const LFO2_FADE: ParamId = ParamId(134);
    pub const LFO2_RETRIGGER: ParamId = ParamId(135);
    /// `matrix.n.source` for slot index 0..8 (slot n = index + 1).
    pub const fn matrix_source(slot: usize) -> ParamId {
        ParamId(200 + 3 * slot as u16)
    }
    /// `matrix.n.dest` for slot index 0..8.
    pub const fn matrix_dest(slot: usize) -> ParamId {
        ParamId(201 + 3 * slot as u16)
    }
    /// `matrix.n.amount` for slot index 0..8.
    pub const fn matrix_amount(slot: usize) -> ParamId {
        ParamId(202 + 3 * slot as u16)
    }
    pub const MATRIX_CC1: ParamId = ParamId(224);
    pub const MATRIX_CC2: ParamId = ParamId(225);
    pub const OSC1_SHAPE: ParamId = ParamId(300);
    pub const OSC1_OCTAVE: ParamId = ParamId(301);
    pub const OSC1_SEMI: ParamId = ParamId(302);
    pub const OSC1_FINE: ParamId = ParamId(303);
    pub const OSC1_LEVEL: ParamId = ParamId(304);
    pub const OSC2_SHAPE: ParamId = ParamId(305);
    pub const OSC2_OCTAVE: ParamId = ParamId(306);
    pub const OSC2_SEMI: ParamId = ParamId(307);
    pub const OSC2_FINE: ParamId = ParamId(308);
    pub const OSC2_LEVEL: ParamId = ParamId(309);
    pub const OSC2_SYNC: ParamId = ParamId(310);
    pub const PULSE_WIDTH: ParamId = ParamId(311);
    pub const SUB_LEVEL: ParamId = ParamId(312);
    pub const NOISE_LEVEL: ParamId = ParamId(313);
    pub const FILTER_TYPE: ParamId = ParamId(314);
    pub const FILTER_CUTOFF: ParamId = ParamId(315);
    pub const FILTER_RESONANCE: ParamId = ParamId(316);
    pub const FILTER_ENV_AMOUNT: ParamId = ParamId(317);
    pub const FILTER_KEYTRACK: ParamId = ParamId(318);
    pub const FILTER_DRIVE: ParamId = ParamId(319);
    pub const FM_ALGORITHM: ParamId = ParamId(400);
    pub const FM_FEEDBACK: ParamId = ParamId(401);
    /// First id of operator `n` (0..4); add the `FM_OP_*` offsets.
    pub const fn fm_op(n: usize) -> u16 {
        410 + 10 * n as u16
    }
    pub const FM_OP_RATIO: u16 = 0;
    pub const FM_OP_FIXED: u16 = 1;
    pub const FM_OP_FREQ: u16 = 2;
    pub const FM_OP_FINE: u16 = 3;
    pub const FM_OP_LEVEL: u16 = 4;
    pub const FM_OP_ATTACK: u16 = 5;
    pub const FM_OP_DECAY: u16 = 6;
    pub const FM_OP_SUSTAIN: u16 = 7;
    pub const FM_OP_RELEASE: u16 = 8;
    pub const FM_OP_VELOCITY: u16 = 9;
    pub const WT_OSC1_TABLE: ParamId = ParamId(500);
    pub const WT_OSC1_POS: ParamId = ParamId(501);
    pub const WT_OSC1_LEVEL: ParamId = ParamId(502);
    pub const WT_OSC2_TABLE: ParamId = ParamId(503);
    pub const WT_OSC2_POS: ParamId = ParamId(504);
    pub const WT_OSC2_LEVEL: ParamId = ParamId(505);
    pub const WT_OSC2_SEMI: ParamId = ParamId(506);
    pub const WT_OSC2_FINE: ParamId = ParamId(507);
    // Drum engine (SPEC §13.4.3): 600 + 6 · instrument + k.
    pub const DRUM_KICK_TUNE: ParamId = ParamId(600);
    pub const DRUM_KICK_DECAY: ParamId = ParamId(601);
    pub const DRUM_KICK_TONE: ParamId = ParamId(602);
    pub const DRUM_KICK_SNAP: ParamId = ParamId(603);
    pub const DRUM_KICK_LEVEL: ParamId = ParamId(604);
    pub const DRUM_KICK_PAN: ParamId = ParamId(605);
    pub const DRUM_SNARE_TUNE: ParamId = ParamId(606);
    pub const DRUM_SNARE_DECAY: ParamId = ParamId(607);
    pub const DRUM_SNARE_TONE: ParamId = ParamId(608);
    pub const DRUM_SNARE_SNAP: ParamId = ParamId(609);
    pub const DRUM_SNARE_LEVEL: ParamId = ParamId(610);
    pub const DRUM_SNARE_PAN: ParamId = ParamId(611);
    pub const DRUM_CLAP_TUNE: ParamId = ParamId(612);
    pub const DRUM_CLAP_DECAY: ParamId = ParamId(613);
    pub const DRUM_CLAP_TONE: ParamId = ParamId(614);
    pub const DRUM_CLAP_SNAP: ParamId = ParamId(615);
    pub const DRUM_CLAP_LEVEL: ParamId = ParamId(616);
    pub const DRUM_CLAP_PAN: ParamId = ParamId(617);
    pub const DRUM_CHAT_TUNE: ParamId = ParamId(618);
    pub const DRUM_CHAT_DECAY: ParamId = ParamId(619);
    pub const DRUM_CHAT_TONE: ParamId = ParamId(620);
    pub const DRUM_CHAT_SNAP: ParamId = ParamId(621);
    pub const DRUM_CHAT_LEVEL: ParamId = ParamId(622);
    pub const DRUM_CHAT_PAN: ParamId = ParamId(623);
    pub const DRUM_OHAT_TUNE: ParamId = ParamId(624);
    pub const DRUM_OHAT_DECAY: ParamId = ParamId(625);
    pub const DRUM_OHAT_TONE: ParamId = ParamId(626);
    pub const DRUM_OHAT_SNAP: ParamId = ParamId(627);
    pub const DRUM_OHAT_LEVEL: ParamId = ParamId(628);
    pub const DRUM_OHAT_PAN: ParamId = ParamId(629);
    pub const DRUM_TOM_TUNE: ParamId = ParamId(630);
    pub const DRUM_TOM_DECAY: ParamId = ParamId(631);
    pub const DRUM_TOM_TONE: ParamId = ParamId(632);
    pub const DRUM_TOM_SNAP: ParamId = ParamId(633);
    pub const DRUM_TOM_LEVEL: ParamId = ParamId(634);
    pub const DRUM_TOM_PAN: ParamId = ParamId(635);
    pub const DRUM_PERC_TUNE: ParamId = ParamId(636);
    pub const DRUM_PERC_DECAY: ParamId = ParamId(637);
    pub const DRUM_PERC_TONE: ParamId = ParamId(638);
    pub const DRUM_PERC_SNAP: ParamId = ParamId(639);
    pub const DRUM_PERC_LEVEL: ParamId = ParamId(640);
    pub const DRUM_PERC_PAN: ParamId = ParamId(641);
    pub const DRUM_KICK_DRIVE: ParamId = ParamId(642);
    pub const DRUM_COWBELL_TUNE: ParamId = ParamId(643);
    pub const DRUM_COWBELL_DECAY: ParamId = ParamId(644);
    pub const DRUM_COWBELL_TONE: ParamId = ParamId(645);
    pub const DRUM_COWBELL_SNAP: ParamId = ParamId(646);
    pub const DRUM_COWBELL_LEVEL: ParamId = ParamId(647);
    pub const DRUM_COWBELL_PAN: ParamId = ParamId(648);
    pub const DRUM_CLAVE_TUNE: ParamId = ParamId(649);
    pub const DRUM_CLAVE_DECAY: ParamId = ParamId(650);
    pub const DRUM_CLAVE_TONE: ParamId = ParamId(651);
    pub const DRUM_CLAVE_SNAP: ParamId = ParamId(652);
    pub const DRUM_CLAVE_LEVEL: ParamId = ParamId(653);
    pub const DRUM_CLAVE_PAN: ParamId = ParamId(654);
    pub const DRUM_CYMBAL_TUNE: ParamId = ParamId(655);
    pub const DRUM_CYMBAL_DECAY: ParamId = ParamId(656);
    pub const DRUM_CYMBAL_TONE: ParamId = ParamId(657);
    pub const DRUM_CYMBAL_SNAP: ParamId = ParamId(658);
    pub const DRUM_CYMBAL_LEVEL: ParamId = ParamId(659);
    pub const DRUM_CYMBAL_PAN: ParamId = ParamId(660);
    pub const DRUM_MAP: ParamId = ParamId(661);
    pub const PART_CHANNEL: ParamId = ParamId(1000);
    pub const PART_BANK: ParamId = ParamId(1001);
    pub const PART_PROGRAM: ParamId = ParamId(1002);
    pub const PART_VOLUME: ParamId = ParamId(1003);
    pub const PART_PAN: ParamId = ParamId(1004);
    pub const PART_TRANSPOSE: ParamId = ParamId(1005);
    pub const PART_TUNE: ParamId = ParamId(1006);
    pub const PART_KEY_LOW: ParamId = ParamId(1007);
    pub const PART_KEY_HIGH: ParamId = ParamId(1008);
    pub const PART_VEL_LOW: ParamId = ParamId(1009);
    pub const PART_VEL_HIGH: ParamId = ParamId(1010);
    pub const PART_SEND_CHORUS: ParamId = ParamId(1011);
    pub const PART_SEND_DELAY: ParamId = ParamId(1012);
    pub const PART_SEND_REVERB: ParamId = ParamId(1013);
    pub const PART_MAX_VOICES: ParamId = ParamId(1014);
    pub const PART_RESERVED: ParamId = ParamId(1015);
    pub const PART_EXPRESSION: ParamId = ParamId(1016);
    pub const MASTER_VOLUME: ParamId = ParamId(1200);
    pub const MASTER_A4: ParamId = ParamId(1201);
    pub const CHORUS_ON: ParamId = ParamId(1100);
    pub const CHORUS_MODE: ParamId = ParamId(1101);
    pub const CHORUS_RATE: ParamId = ParamId(1102);
    pub const CHORUS_DEPTH: ParamId = ParamId(1103);
    pub const CHORUS_DELAY: ParamId = ParamId(1104);
    pub const CHORUS_FEEDBACK: ParamId = ParamId(1105);
    pub const DELAY_ON: ParamId = ParamId(1110);
    pub const DELAY_TIME: ParamId = ParamId(1111);
    pub const DELAY_SYNC: ParamId = ParamId(1112);
    pub const DELAY_FEEDBACK: ParamId = ParamId(1113);
    pub const DELAY_DAMPING: ParamId = ParamId(1114);
    pub const DELAY_PINGPONG: ParamId = ParamId(1115);
    pub const REVERB_ON: ParamId = ParamId(1120);
    pub const REVERB_SIZE: ParamId = ParamId(1121);
    pub const REVERB_DECAY: ParamId = ParamId(1122);
    pub const REVERB_DAMPING: ParamId = ParamId(1123);
    pub const REVERB_PREDELAY: ParamId = ParamId(1124);
    pub const MASTER_TEMPO: ParamId = ParamId(1202);
    pub const MASTER_EQ_LOW: ParamId = ParamId(1203);
    pub const MASTER_EQ_MID: ParamId = ParamId(1204);
    pub const MASTER_EQ_HIGH: ParamId = ParamId(1205);
    /// Send MIDI clock (and start/stop) while the sequencer runs (SPEC §13.3).
    pub const MASTER_CLOCK_OUT: ParamId = ParamId(1206);
    /// The sequencer follows incoming MIDI clock (1) or its own tempo (0) (SPEC §13.3).
    pub const MASTER_CLOCK_SOURCE: ParamId = ParamId(1207);
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Uniqueness, sorting, keys ────────────────────────────────────────────────────────────

    #[test]
    fn ids_are_unique_and_sorted() {
        // REQ: PAT-1
        for i in 1..PARAMS.len() {
            assert!(
                PARAMS[i].id > PARAMS[i - 1].id,
                "id {} not greater than {} at index {}",
                PARAMS[i].id.0,
                PARAMS[i - 1].id.0,
                i
            );
        }
    }

    #[test]
    fn keys_are_unique_and_well_formed() {
        // REQ: PAT-1
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for (i, p) in PARAMS.iter().enumerate() {
            let key = p.key;
            assert!(!key.is_empty(), "empty key at index {}", i);
            assert!(!key.starts_with('.'), "leading dot in key at index {}", i);
            assert!(!key.ends_with('.'), "trailing dot in key at index {}", i);
            for ch in key.bytes() {
                let ok = ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'.' || ch == b'_';
                assert!(ok, "bad char {} in key '{}' at index {}", ch as char, key, i);
            }
            assert!(
                seen.insert(key),
                "duplicate key '{}' at index {}",
                key,
                PARAMS.iter().position(|p| p.key == key).unwrap()
            );
        }
    }

    #[test]
    fn defaults_are_in_range() {
        // REQ: PAT-1
        for (i, p) in PARAMS.iter().enumerate() {
            assert!(
                p.default >= p.min - 1e-6 && p.default <= p.max + 1e-6,
                "default {} out of range [{}, {}] for '{}' at index {}",
                p.default,
                p.min,
                p.max,
                p.key,
                i
            );
        }
    }

    #[test]
    fn exp_ranges_have_positive_min() {
        // REQ: PAT-1
        for (i, p) in PARAMS.iter().enumerate() {
            if matches!(p.curve, Curve::Exp) {
                assert!(
                    p.min > 0.0,
                    "Exp curve at index {} ('{}') has min <= 0: {}",
                    i,
                    p.key,
                    p.min
                );
            }
        }
    }

    #[test]
    fn enum_and_bool_ranges_match() {
        // REQ: PAT-1
        for (i, p) in PARAMS.iter().enumerate() {
            match p.curve {
                Curve::Enum(variants) => {
                    assert_eq!(
                        p.max,
                        (variants.len() as f32) - 1.0,
                        "Enum '{}' at index {} has max {} but variants count is {}",
                        p.key,
                        i,
                        p.max,
                        variants.len()
                    );
                    assert_eq!(
                        p.min, 0.0,
                        "Enum '{}' at index {} has min {} but must be 0",
                        p.key, i, p.min
                    );
                }
                Curve::Bool => {
                    assert_eq!(
                        p.min, 0.0,
                        "Bool '{}' at index {} has min {} but must be 0",
                        p.key, i, p.min
                    );
                    assert_eq!(
                        p.max, 1.0,
                        "Bool '{}' at index {} has max {} but must be 1",
                        p.key, i, p.max
                    );
                }
                _ => {}
            }
        }
    }

    #[test]
    fn ids_are_in_their_scope_range() {
        // REQ: PAT-1
        for p in PARAMS {
            match p.scope {
                Scope::Patch => assert!(p.id.0 < 1000, "id {} should be < 1000 for Patch scope", p.id.0),
                Scope::Part => assert!(
                    (1000..=1099).contains(&p.id.0),
                    "id {} should be in 1000..=1099 for Part scope",
                    p.id.0
                ),
                Scope::Fx => assert!(
                    (1100..=1199).contains(&p.id.0),
                    "id {} should be in 1100..=1199 for Fx scope",
                    p.id.0
                ),
                Scope::Master => assert!(
                    (1200..=1299).contains(&p.id.0),
                    "id {} should be in 1200..=1299 for Master scope",
                    p.id.0
                ),
            }
        }
    }

    #[test]
    fn scope_counts_match_constants() {
        // REQ: PAT-1
        let mut patch = 0;
        let mut part = 0;
        let mut fx = 0;
        let mut master = 0;
        for p in PARAMS {
            match p.scope {
                Scope::Patch => patch += 1,
                Scope::Part => part += 1,
                Scope::Fx => fx += 1,
                Scope::Master => master += 1,
            }
        }
        assert_eq!(
            patch, NUM_PATCH_PARAMS,
            "Patch count mismatch: {} != {}",
            patch, NUM_PATCH_PARAMS
        );
        assert_eq!(
            part, NUM_PART_PARAMS,
            "Part count mismatch: {} != {}",
            part, NUM_PART_PARAMS
        );
        assert_eq!(fx, NUM_FX_PARAMS, "Fx count mismatch: {} != {}", fx, NUM_FX_PARAMS);
        assert_eq!(
            master, NUM_MASTER_PARAMS,
            "Master count mismatch: {} != {}",
            master, NUM_MASTER_PARAMS
        );
    }

    #[test]
    fn scope_index_is_dense() {
        // REQ: PAT-1
        for scope in [Scope::Patch, Scope::Part, Scope::Fx, Scope::Master] {
            let count = PARAMS.iter().filter(|p| p.scope == scope).count();
            if count == 0 {
                continue;
            }
            let mut found: Vec<bool> = vec![false; count];
            let mut max_i: usize = 0;
            for p in PARAMS.iter().filter(|p| p.scope == scope) {
                let (_, i) = scope_index(p.id).unwrap();
                assert!(!found[i], "Duplicate index {} in scope {:?}", i, scope);
                found[i] = true;
                if i > max_i {
                    max_i = i;
                }
            }
            assert_eq!(
                max_i + 1,
                count,
                "Scope {:?}: max index {}+1 != count {}",
                scope,
                max_i,
                count
            );
        }
    }

    #[test]
    fn def_and_by_key_find_every_row() {
        // REQ: PAT-1
        for p in PARAMS {
            assert_eq!(def(p.id), Some(p), "def({:?}) did not find {:?}", p.id, p.key);
            assert_eq!(by_key(p.key), Some(p), "by_key({:?}) did not find {:?}", p.key, p.id);
        }
    }

    #[test]
    fn unknown_id_and_key_give_none() {
        // REQ: PAT-1
        assert!(def(ParamId(7)).is_none());
        assert!(def(ParamId(999)).is_none());
        assert!(def(ParamId(65535)).is_none());
        assert!(by_key("nope").is_none());
    }

    #[test]
    fn normalise_round_trip() {
        // REQ: PAT-1
        let x_vals = [0.0_f32, 0.25, 0.5, 0.75, 1.0];
        for p in PARAMS {
            for &x in &x_vals {
                let native = from_normalised(p, x);
                let back = to_normalised(p, native);
                match p.curve {
                    Curve::Linear | Curve::Exp => {
                        let diff = (back - x).abs();
                        assert!(
                            diff < 1e-4,
                            "round-trip failed for {} at x={}: from={:.6} back={:.6} diff={:.8}",
                            p.key,
                            x,
                            native,
                            back,
                            diff
                        );
                    }
                    // For Int/Enum/Bool the forward path quantizes, so we check:
                    // to_normalised(from_normalised(x)) is a valid normalised value in [0,1].
                    Curve::Int | Curve::Enum(_) | Curve::Bool => {
                        assert!(
                            (-1e-6..=1.0 + 1e-6).contains(&back),
                            "round-trip out of range for {} at x={}: got {:.6}",
                            p.key,
                            x,
                            back
                        );
                    }
                }
            }
            // Reverse: every whole value in range round-trips exactly
            if matches!(p.curve, Curve::Int | Curve::Enum(_) | Curve::Bool) {
                let lo = p.min.floor() as i32;
                let hi = p.max.ceil() as i32;
                for v in lo..=hi {
                    let vf = v as f32;
                    let norm = to_normalised(p, vf);
                    let back = from_normalised(p, norm);
                    assert_eq!(
                        back, vf,
                        "reverse round-trip failed for {} at v={}: got {}",
                        p.key, vf, back
                    );
                }
            }
        }
    }

    #[test]
    fn exp_curve_midpoint() {
        // REQ: PAT-1
        // env1.attack at x=0.5 should be sqrt(0.0005 * 20) = sqrt(0.01) = 0.1
        let env1 = by_key("env1.attack").expect("env1.attack in PARAMS");
        let target = libm::sqrtf(0.0005 * 20.0); // 0.1
        let got = from_normalised(env1, 0.5);
        assert!(
            (got - target).abs() < target * 0.001,
            "env1.attack midpoint: expected {} got {}",
            target,
            got
        );
    }

    #[test]
    fn quantise_clamps_rounds_and_handles_nan() {
        // REQ: PAT-1
        for p in PARAMS {
            // Clamp below
            let clamped_below = quantise(p, p.min - 10.0);
            assert!(
                clamped_below >= p.min - 1e-6,
                "quantise should clamp below min for '{}'",
                p.key
            );
            // Clamp above
            let clamped_above = quantise(p, p.max + 10.0);
            assert!(
                clamped_above <= p.max + 1e-6,
                "quantise should clamp above max for '{}'",
                p.key
            );
            // NaN → default
            let nan_val = quantise(p, f32::NAN);
            assert_eq!(
                nan_val, p.default,
                "quantise(NaN) should return default for '{}'",
                p.key
            );
            // Inf → default
            let inf_val = quantise(p, f32::INFINITY);
            assert_eq!(inf_val, p.default, "quantise(∞) should return default for '{}'", p.key);
            // -Inf → default
            let neg_inf_val = quantise(p, f32::NEG_INFINITY);
            assert_eq!(
                neg_inf_val, p.default,
                "quantise(-∞) should return default for '{}'",
                p.key
            );
        }
    }

    #[test]
    fn nrpn_numbers_are_unique_and_follow_the_formula() {
        // REQ: MID-5
        let mut seen: std::collections::HashMap<u16, ParamId> = std::collections::HashMap::new();
        for p in PARAMS {
            let expected = ((p.id.0 / 100) << 7) | (p.id.0 % 100);
            assert_eq!(
                p.nrpn, expected,
                "nrpn mismatch for id {:?}: expected {} got {}",
                p.id, expected, p.nrpn
            );
            if let Some(prev) = seen.insert(p.nrpn, p.id) {
                assert_ne!(
                    p.id, prev,
                    "duplicate nrpn {} for ids {:?} and {:?}",
                    p.nrpn, prev, p.id
                );
            }
        }
    }

    #[test]
    fn cc_numbers_are_unique() {
        // REQ: MID-5
        let mut seen: std::collections::HashMap<u8, ParamId> = std::collections::HashMap::new();
        for p in PARAMS {
            if let Some(cc) = p.cc {
                assert!(
                    seen.insert(cc, p.id).is_none(),
                    "duplicate cc {} for ids {:?} and {:?}",
                    cc,
                    seen[&cc],
                    p.id
                );
            }
        }
    }

    #[test]
    fn ids_module_matches_table() {
        // REQ: PAT-1 — check every id constant maps to its correct key.
        let checks = [
            (ids::ENGINE, "engine"),
            (ids::VOICE_MODE, "voice.mode"),
            (ids::GLIDE_MODE, "glide.mode"),
            (ids::GLIDE_TIME, "glide.time"),
            (ids::AMP_LEVEL, "amp.level"),
            (ids::AMP_PAN, "amp.pan"),
            (ids::PITCH_BEND_RANGE, "pitch.bend_range"),
            (ids::ENV1_ATTACK, "env1.attack"),
            (ids::ENV1_DECAY, "env1.decay"),
            (ids::ENV1_SUSTAIN, "env1.sustain"),
            (ids::ENV1_RELEASE, "env1.release"),
            (ids::ENV1_VELOCITY, "env1.velocity"),
            (ids::ENV2_ATTACK, "env2.attack"),
            (ids::ENV2_DECAY, "env2.decay"),
            (ids::ENV2_SUSTAIN, "env2.sustain"),
            (ids::ENV2_RELEASE, "env2.release"),
            (ids::ENV2_VELOCITY, "env2.velocity"),
            (ids::ENV3_ATTACK, "env3.attack"),
            (ids::ENV3_DECAY, "env3.decay"),
            (ids::ENV3_SUSTAIN, "env3.sustain"),
            (ids::ENV3_RELEASE, "env3.release"),
            (ids::ENV3_VELOCITY, "env3.velocity"),
            (ids::LFO1_SHAPE, "lfo1.shape"),
            (ids::LFO1_RATE, "lfo1.rate"),
            (ids::LFO1_SYNC, "lfo1.sync"),
            (ids::LFO1_DELAY, "lfo1.delay"),
            (ids::LFO1_FADE, "lfo1.fade"),
            (ids::LFO1_RETRIGGER, "lfo1.retrigger"),
            (ids::LFO1_PITCH_DEPTH, "lfo1.pitch_depth"),
            (ids::LFO2_SHAPE, "lfo2.shape"),
            (ids::LFO2_RATE, "lfo2.rate"),
            (ids::LFO2_SYNC, "lfo2.sync"),
            (ids::LFO2_DELAY, "lfo2.delay"),
            (ids::LFO2_FADE, "lfo2.fade"),
            (ids::LFO2_RETRIGGER, "lfo2.retrigger"),
            (ids::PART_CHANNEL, "part.channel"),
            (ids::PART_BANK, "part.bank"),
            (ids::PART_PROGRAM, "part.program"),
            (ids::PART_VOLUME, "part.volume"),
            (ids::PART_PAN, "part.pan"),
            (ids::PART_TRANSPOSE, "part.transpose"),
            (ids::PART_TUNE, "part.tune"),
            (ids::PART_KEY_LOW, "part.key_low"),
            (ids::PART_KEY_HIGH, "part.key_high"),
            (ids::PART_VEL_LOW, "part.vel_low"),
            (ids::PART_VEL_HIGH, "part.vel_high"),
            (ids::PART_SEND_CHORUS, "part.send_chorus"),
            (ids::PART_SEND_DELAY, "part.send_delay"),
            (ids::PART_SEND_REVERB, "part.send_reverb"),
            (ids::PART_MAX_VOICES, "part.max_voices"),
            (ids::PART_RESERVED, "part.reserved"),
            (ids::PART_EXPRESSION, "part.expression"),
            (ids::MASTER_VOLUME, "master.volume"),
            (ids::MASTER_A4, "master.a4"),
        ];
        for (id, expected_key) in checks {
            let p = def(id).unwrap_or_else(|| panic!("def({:?}) should find entry", id));
            assert_eq!(p.key, expected_key, "ids::{:?} key mismatch", expected_key);
        }
    }

    // REQ: PAT-1
    #[test]
    fn scope_index_table_matches_a_search_of_params() {
        for raw in 0..2000u16 {
            let id = ParamId(raw);
            let expected = PARAMS.iter().position(|p| p.id == id).map(|i| {
                let scope = PARAMS[i].scope;
                (scope, i - scope_start(scope))
            });
            assert_eq!(scope_index(id), expected, "id {raw}");
        }
    }

    #[test]
    fn scopes_are_contiguous_in_order() {
        // scope_index() relies on this: all Patch rows, then Part, then Fx, then Master.
        let rank = |s: Scope| match s {
            Scope::Patch => 0,
            Scope::Part => 1,
            Scope::Fx => 2,
            Scope::Master => 3,
        };
        for w in PARAMS.windows(2) {
            assert!(
                rank(w[0].scope) <= rank(w[1].scope),
                "{} comes before {}",
                w[0].key,
                w[1].key
            );
        }
    }

    // REQ: PAT-1
    #[test]
    fn scope_index_matches_table_position() {
        // The dense index is the number of earlier rows with the same scope.
        for (pos, p) in PARAMS.iter().enumerate() {
            let earlier = PARAMS[..pos].iter().filter(|q| q.scope == p.scope).count();
            assert_eq!(scope_index(p.id), Some((p.scope, earlier)), "{}", p.key);
        }
        assert_eq!(scope_index(ParamId(9999)), None);
        assert_eq!(scope_index(ParamId(7)), None);
    }
}

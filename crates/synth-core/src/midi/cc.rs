// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MIDI CC values → parameter values (SPEC §8.3).

use crate::params::{self, ParamDef};

/// The plain value for a 7-bit CC value, using the parameter's curve (0 → min, 127 → max).
pub fn value_from_cc(d: &ParamDef, value: u8) -> f32 {
    params::from_normalised(d, f32::from(value.min(127)) / 127.0)
}

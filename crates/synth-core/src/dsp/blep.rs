// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Band-limiting corrections for oscillator discontinuities (SPEC §6.1).
//!
//! `t` is the oscillator phase in cycles (0..1) relative to the discontinuity, `dt` the phase increment per sample.
//! Both corrections span one sample either side of the discontinuity.

/// PolyBLEP: subtract from a step of height 2 (e.g. a saw's −1 → +1 reset); scale for other heights.
#[inline]
pub fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let u = t / dt;
        2.0 * u - u * u - 1.0
    } else if t > 1.0 - dt {
        let u = (t - 1.0) / dt;
        u * u + 2.0 * u + 1.0
    } else {
        0.0
    }
}

/// PolyBLAMP: correction for a change of slope (a corner), per unit of slope change × `dt`.
#[inline]
pub fn poly_blamp(t: f32, dt: f32) -> f32 {
    if t < dt {
        let u = t / dt - 1.0;
        -u * u * u / 3.0
    } else if t > 1.0 - dt {
        let u = (t - 1.0) / dt + 1.0;
        u * u * u / 3.0
    } else {
        0.0
    }
}

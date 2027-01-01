// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The decoders of the compressed formats built on a transform, and what they share (REQ ENG-12). `audio` picks them.
//! All of it runs on core 0 only, from flash
//! (`boards/memory.x.in`) but for the [`Kernels`].

pub mod aac;
mod aac_tables;
pub mod alac;
pub mod fft;
pub mod mp4;
pub mod sbr;
mod sbr_tables;
#[cfg(test)]
mod tests;

/// [`fft::cosine_4`].
pub type Cosine = fn(&mut [f32], &mut [fft::C], &[fft::C], &[fft::C]);

/// The transforms' inner loops, for a caller that keeps code of its own for them: the firmware's run from SRAM
/// (a code overlay, D-26), where AAC takes far less time than from flash. [`Kernels::PLAIN`] everywhere else.
#[derive(Clone, Copy)]
pub struct Kernels {
    pub cosine: Cosine,
    pub split: fn(sbr::SplitJob<'_>),
    pub join: fn(sbr::JoinJob<'_>),
}

impl Kernels {
    pub const PLAIN: Kernels = Kernels {
        cosine: fft::cosine_4,
        split: sbr::split,
        join: sbr::join,
    };
}

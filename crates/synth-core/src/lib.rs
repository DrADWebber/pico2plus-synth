// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! pico2plus-synth core: everything that makes sound, with no hardware and no heap (DECISIONS D-3, D-8).
//!
//! This crate is `no_std`. Tests are built with `std` so they can use `Vec`, `println!` and so on.
//! Use only `f32` (DECISIONS D-4): `dev/check.sh` fails if the 64-bit float type appears in this crate.
#![cfg_attr(not(test), no_std)]

pub mod audio;
pub mod board;
pub mod codec;
pub mod config;
pub mod config_cmd;
pub mod console;
pub mod dsp;
pub mod engine;
pub mod event;
pub mod flac;
pub mod fs;
pub mod fx;
pub mod generative;
pub mod it;
pub mod kit;
pub mod midi;
pub mod modulation;
pub mod mp3;
pub mod msc;
pub mod multi;
pub mod net;
pub mod ogg;
pub mod params;
pub mod patch;
pub mod s3m;
pub mod seq;
pub mod sf2;
pub mod sid;
pub mod sounds;
pub mod startup;
pub mod storage;
pub mod synth;
#[cfg(test)]
pub mod testkit;
pub mod tracker;
pub mod ui;
pub mod usb_guard;
pub mod voice;
pub mod voice_alloc;
pub mod wav;
pub mod xm;

/// Output sample rate in Hz (DECISIONS D-5).
pub const SAMPLE_RATE: f32 = 48_000.0;
/// Frames per audio block (DECISIONS D-5).
pub const BLOCK: usize = 32;
/// Voices shared by all parts (REQ VOI-1).
pub const MAX_VOICES: usize = 16;
/// Parts (timbres) in a multi (REQ VOI-3).
pub const NUM_PARTS: usize = 8;
/// Rate at which control values (envelopes, LFOs, matrix) are worked out, in Hz.
pub const CONTROL_RATE: f32 = SAMPLE_RATE / BLOCK as f32;

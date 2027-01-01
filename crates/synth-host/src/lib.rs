// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! synth-host as a library: the same modules the `synth-host` binary uses, so an embedded host (the Zoo Keeper
//! game's desktop build) can render generated tracks in-process. The binary (`main.rs`) is unchanged and still
//! compiles its own copy of these modules; this crate root just re-exposes them, plus [`live`] for the game.

// The library only drives `generate` and `live`; the other modules back the binary's subcommands and are compiled
// here so the game links one crate, so from the library's side much of them is unreached.
#![allow(dead_code)]

pub use synth_core;

mod analysis;
mod archive;
mod assets;
mod board;
mod generate;
mod kit_play;
mod kits;
mod midi_play;
mod mod_play;
mod mp3_play;
mod ogg_play;
mod params_doc;
mod patch_toml;
mod scene;
mod sf2_play;
mod sid_play;
mod smf;
mod sounds;
mod uf2;
mod wav;

pub mod live;

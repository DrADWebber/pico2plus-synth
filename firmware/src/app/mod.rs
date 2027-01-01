// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app (SPEC §15.3, PLAN M10.2): everything but start-up and wiring, which stay in `main.rs`. It reaches the
//! hardware only through `hal.rs`'s traits and the board's parts (`boards/`), and names no pin or peripheral.
//! `main.rs` imports these modules, so they name each other as `crate::<module>::…`.
//!
//! - core 1: `audio` (the audio task, the block render, the voice split, the flash-write hold);
//! - patches and music: `library` (patch loader, flash library, multis), `generator` (the endless composer),
//!   `drums` (the drum machine);
//! - files: `sd` (the SD task, its commands, the card-detect watch), `start` (the start-up choice), `loader` (loading
//!   from the card into the PSRAM), `player` (MIDI files, trackers, MP3, Ogg), `sf2_player`, `sid_player`, `pcm`
//!   (the players' PCM ring), `layout` (the PSRAM layout), `arena`;
//! - I/O: `usb` (MIDI, the USB drive, the USB keyboard), `console` (the serial console), `codec` (speaker and jack),
//!   `buttons` (buttons and pixel colours), `ui_screen`, `morse_led`, `stacks`;
//! - the built-in sounds (`sounds`, feature `sounds`: PLAN M10.7);
//! - settings (`settings`: flash settings and `config`) and the network (`wifi`, `netaudio`).

pub mod arena;
pub mod audio;
pub mod audio_player;
pub mod buttons;
pub mod codec;
pub mod console;
pub mod drums;
pub mod generator;
pub mod layout;
pub mod library;
pub mod loader;
pub mod morse_led;
pub mod netaudio;
pub mod pcm;
pub mod player;
pub mod sd;
pub mod settings;
pub mod sf2_player;
pub mod sid_player;
#[cfg(feature = "sounds")]
pub mod sounds;
pub mod stacks;
pub mod start;
pub mod ui_screen;
pub mod usb;
pub mod wifi;

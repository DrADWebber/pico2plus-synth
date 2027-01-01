// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Boards (SPEC §15.3, PLAN M10.2): each file takes the chip's peripherals, says which pin and peripheral does what,
//! builds the drivers (`pico2plus_synth_firmware::drivers`) and hands the app its HAL objects (`hal.rs`), through type
//! aliases the app names as `board::Audio`, `board::Led`, …. The board is the `board-*` Cargo feature (one per
//! `boards/<board>/board.toml`, enabled by a target's feature: firmware/Cargo.toml, PLAN M10.2); each board module
//! includes its target's generated description (`generated/<target>.rs`, `synth-host board --firmware`) and checks
//! its pins against it at compile time. A per-board build has exactly one board; the `auto` build (the one image for
//! every board, PLAN M10.6, DECISIONS D-28) compiles them all in, and `auto.rs` builds the one the probes
//! (`probe.rs`, SPEC §15.9) find at start-up.

#[cfg(all(
    not(feature = "auto"),
    feature = "board-fruitjam",
    any(feature = "board-pico-plus2", feature = "board-pico-plus2-w")
))]
compile_error!("one board-* feature per build, or `auto` (PLAN M10.6, DECISIONS D-28)");
#[cfg(all(
    feature = "auto",
    not(all(
        feature = "board-fruitjam",
        feature = "board-pico-plus2",
        feature = "board-pico-plus2-w"
    ))
))]
compile_error!("`auto` needs every board (firmware/Cargo.toml's `auto` feature)");

#[cfg(feature = "auto")]
pub mod auto;
#[cfg(feature = "auto")]
mod probe;

#[cfg(feature = "board-fruitjam")]
pub mod fruitjam;
#[cfg(any(feature = "board-pico-plus2", feature = "board-pico-plus2-w"))]
pub mod pico_plus2;

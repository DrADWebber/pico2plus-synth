// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text screen, the keyboard and the menu (SPEC §14, DECISIONS D-18, D-20). No floats, no heap: the firmware
//! feeds key presses and folder listings in, draws the `TextScreen` from an interrupt and runs the menu's `Action`s.

pub mod announce;
pub mod drumgrid;
pub mod font;
pub mod font5x7;
pub mod gesture;
pub mod keys;
pub mod lcd;
pub mod lights;
pub mod menu;
pub mod morse;
pub mod text;

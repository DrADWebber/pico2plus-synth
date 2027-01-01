// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Code shared by the firmware binaries (the main firmware and the bring-up tests in `src/bin/`).
#![no_std]

/// The firmware's version and build date (UTC, from build.rs): `v0.1.0 2001-02-03 14:03`.
pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ", env!("FIRMWARE_BUILD_DATE"));

pub mod big_stack;
pub mod board_ram;
pub mod clock;
pub mod crash;
pub mod drivers;
pub mod flash_store;
pub mod gpio_diag;
pub mod hal;
pub mod nolog;
pub mod overlay;
pub mod psram;
pub mod stats;

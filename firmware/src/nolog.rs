// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Copied from fruitjam-emu `firmware/src/nolog.rs` (DECISIONS D-19).
//! A defmt logger that drops everything. The USB host crates (`rp-pio-usb-host`, `embassy-usb-host`) are built
//! with defmt logging, which needs a global logger to link; we have no debug probe, so their logs go nowhere.

#[defmt::global_logger]
struct NoLog;

// SAFETY: every method does nothing, so the acquire/release protocol can't be broken.
unsafe impl defmt::Logger for NoLog {
    fn acquire() {}
    unsafe fn flush() {}
    unsafe fn release() {}
    unsafe fn write(_bytes: &[u8]) {}
}

/// defmt's panics (`defmt::panic!`, `defmt::unwrap!`, failed `defmt::assert!`) go to the binary's normal panic
/// handler.
#[defmt::panic_handler]
fn defmt_panic() -> ! {
    panic!("defmt panic")
}

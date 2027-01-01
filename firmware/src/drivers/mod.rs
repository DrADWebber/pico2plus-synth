// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One file per chip or bus (SPEC §15.3), each compiled in by its Cargo feature (a target's `features.txt`,
//! firmware/Cargo.toml; PLAN M10.2, M10.4). `buttons`, `gpio_led` and `i2s_pio` serve every board and are always in.
//! Chip-level RP2350 code that every board shares (`clock`, `crash`, `overlay`, `psram`, `flash_store`,
//! `big_stack`, `stats`) stays at the crate's top.

#[cfg(feature = "net-airlift")]
pub mod airlift;
pub mod buttons;
#[cfg(feature = "net-cyw43")]
pub mod cyw43_net;
#[cfg(feature = "display-dvi")]
pub mod dvi;
pub mod gpio_led;
pub mod i2s_pio;
#[cfg(feature = "indicator-neopixel")]
pub mod neopixel;
#[cfg(any(not(any(feature = "net-airlift", feature = "net-cyw43")), feature = "auto"))]
pub mod no_net;
#[cfg(feature = "audio-pcm5100")]
pub mod pcm5100;
#[cfg(feature = "indicator-rgb")]
pub mod rgb_led;
#[cfg(feature = "storage-sd")]
pub mod sd;
#[cfg(feature = "storage-sd")]
pub mod sdio;
#[cfg(feature = "display-st7567")]
pub mod st7567;
#[cfg(feature = "audio-tlv320")]
pub mod tlv320;
#[cfg(feature = "usb-host")]
pub mod usb_keyboard;

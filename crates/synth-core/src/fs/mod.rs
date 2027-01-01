// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File systems the firmware reads from the microSD card that `embedded-sdmmc` doesn't (FAT16/FAT32 go through it):
//! read-only exFAT (UI-9, SPEC §14.1); and files inside .zip / .tar.gz / .gz archives (UI-10, SPEC §14.10). Also the
//! card's native 4-bit SD bus without the hardware (UI-11, SPEC §14.11).

pub mod archive;
pub mod exfat;
pub mod sdio;

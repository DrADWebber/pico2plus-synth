#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# One-off set-up of the Rust toolchain for pico2plus-synth. Safe to run again.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
command -v rustup >/dev/null || { echo "rustup is not installed: see https://rustup.rs" >&2; exit 2; }
cd "$REPO_DIR"
rustup show active-toolchain        # installs what rust-toolchain.toml asks for (stable, clippy, rustfmt, llvm-tools, M33 target)
rustup target add "$FW_TARGET"
echo "== set-up done"

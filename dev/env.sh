# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Sourced by the dev/ scripts. Sets paths; safe to source more than once.
DEV_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(dirname "$DEV_DIR")"
export PATH="$HOME/.cargo/bin:$PATH"
# Our own scratch files (saved output, renders) go here, not in /tmp or the source folders.
export PICO2PLUS_SYNTH_WORK="${PICO2PLUS_SYNTH_WORK:-$REPO_DIR/out}"
mkdir -p "$PICO2PLUS_SYNTH_WORK"
# The RP2350's Cortex-M33 cores with hardware single-precision float.
FW_TARGET=thumbv8m.main-none-eabihf
# Panic messages carry source paths: in the firmware they start at the repository (`./`) or cargo's folder (`cargo/`),
# not at this machine's folders and user name (dev/check.sh checks the UF2s). Cargo splits the variable at spaces, so a
# path with a space in it can't be given.
if [ -z "${PICO2PLUS_REMAPPED:-}" ]; then
    for remap in "$REPO_DIR=." "$(cd "$REPO_DIR" && pwd -P)=." "${CARGO_HOME:-$HOME/.cargo}=cargo"; do
        case "$remap" in
            *[[:space:]]*) echo "note: a folder name has a space: the firmware will contain its path" >&2 ;;
            *) CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS="${CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS:-} --remap-path-prefix=$remap" ;;
        esac
    done
    export CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS PICO2PLUS_REMAPPED=1
fi

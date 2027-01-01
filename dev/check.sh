#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# pico2plus-synth's checks. Exit status 0 only if everything passed.
#
#   dev/check.sh           everything below
#   dev/check.sh --quick   skips the firmware build (a few seconds once things are compiled)
#   dev/check.sh --sounds  everything, plus the built-in sounds (PLAN M10.7): dev/make-sounds.sh's blob and the `auto`
#                          image with it, out/pico2plus-synth-sounds.uf2. Its sources (TimGM6mb.sf2, the kit sets)
#                          come only from builtin/; if any is missing the check fails with the list (no skip).
#                          Without it, the `sounds` feature is only linted (clippy), so it can't rot, and builtin/
#                          isn't needed.
#
# Order: formatting, clippy (warnings are errors), host tests, the f64 ban, synth-core built for the RP2350
# (proves it is still no_std), the Fruit Jam's firmware build (the plain build: its own image
# out/pico2plus-synth-fruitjam.uf2 and the bring-up UF2s), every other target in boards/targets.toml built with its
# Cargo feature and its UF2 (out/pico2plus-synth-<target>.uf2), the one image for every board (`auto`, the default:
# out/pico2plus-synth.uf2), each image's board-only statics checked, requirement coverage report.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
status=0
quick=0
sounds=0
for a in "$@"; do
    case "$a" in
        --quick) quick=1 ;;
        --sounds) sounds=1 ;;
        *) echo "usage: dev/check.sh [--quick] [--sounds]" >&2; exit 2 ;;
    esac
done

echo "== format (cargo fmt --check)"
cargo fmt --all --check || { echo "FAIL: run 'cargo fmt --all' to fix"; status=1; }

echo "== lint (clippy, warnings are errors)"
cargo clippy --workspace --all-targets --quiet -- -D warnings || status=1

echo "== host tests"
cargo test --workspace --quiet 2>&1 | grep -v '^$' | grep -v '^running 0 tests' | grep -v '0 passed; 0 failed' 
[ "${PIPESTATUS[0]}" -eq 0 ] || status=1

echo "== no f64 in synth-core (DECISIONS D-4)"
if grep -rnw 'f64' crates/synth-core/src; then
    echo "FAIL: f64 found above; use f32 (it is software-emulated and slow on the Cortex-M33)"
    status=1
fi

echo "== licence headers (README \"Licence\": the SPDX line in every owned file)"
"$DEV_DIR/check-headers.sh" | tail -20
[ "${PIPESTATUS[0]}" -eq 0 ] || status=1

echo "== synth-core builds for the RP2350 ($FW_TARGET, no_std)"
cargo build --quiet -p synth-core --target "$FW_TARGET" --release || status=1

if [ $quick -eq 0 ] && [ -f firmware/Cargo.toml ]; then
    echo "== firmware build (RP2350), lint and UF2"
    (cd firmware && cargo fmt --check) || { echo "FAIL: run 'cargo fmt' in firmware/"; status=1; }
    (cd firmware && cargo clippy --quiet --release -- -D warnings) || status=1
    if (cd firmware && cargo build --quiet --release); then
        cargo run --quiet -p synth-host -- uf2 "firmware/target/$FW_TARGET/release/pico2plus-synth-firmware" \
            -o "$PICO2PLUS_SYNTH_WORK/pico2plus-synth-fruitjam.uf2" || status=1
        cargo run --quiet -p synth-host -- uf2 "firmware/target/$FW_TARGET/release/tone" \
            -o "$PICO2PLUS_SYNTH_WORK/tone.uf2" || status=1
        cargo run --quiet -p synth-host -- uf2 "firmware/target/$FW_TARGET/release/play" \
            -o "$PICO2PLUS_SYNTH_WORK/play.uf2" || status=1
        cargo run --quiet -p synth-host -- uf2 "firmware/target/$FW_TARGET/release/bench" \
            -o "$PICO2PLUS_SYNTH_WORK/bench.uf2" || status=1
        # The file players' code overlay (firmware/memory.x, PLAN M8.22): nothing calls into a member except
        # through its entry points.
        "$DEV_DIR/check-overlays.sh" "firmware/target/$FW_TARGET/release/pico2plus-synth-firmware" | tail -8
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        # The boards' statics sharing one SRAM region (memory.x, board_ram.rs, PLAN M10.6).
        "$DEV_DIR/check-board-ram.sh" "firmware/target/$FW_TARGET/release/pico2plus-synth-firmware" | tail -6
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    else
        status=1
    fi
    # Every other target in boards/targets.toml (SPEC §15.2): lint, build with its Cargo feature and make its UF2
    # (PLAN M10.4: the main firmware; the bring-up binaries are the Fruit Jam's). Each in its own target directory,
    # so the Fruit Jam's ELF above stays where dev/flash.sh and the overlay check expect it. The binaries' crates that
    # a target doesn't build give cargo's "unused dependency" warnings (panic-halt: only the bring-up binaries).
    quiet_deps() { awk '/^warning: unused dependency/ {skip=1} /\(manifest\) generated/ {next} skip && /^$/ {skip=0; next} !skip'; }
    for t in $(sed -n 's/^name = "\(.*\)"$/\1/p' boards/targets.toml); do
        [ "$t" = fruitjam ] && continue
        echo "== firmware target $t (--no-default-features --features $t)"
        (cd firmware && cargo clippy --quiet --release --no-default-features --features "$t" --target-dir "target/$t" -- -D warnings 2>&1) | quiet_deps
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        (cd firmware && cargo build --quiet --release --no-default-features --features "$t" --target-dir "target/$t" 2>&1) | quiet_deps
        if [ "${PIPESTATUS[0]}" -eq 0 ]; then
            cargo run --quiet -p synth-host -- uf2 "firmware/target/$t/$FW_TARGET/release/pico2plus-synth-firmware" \
                -o "$PICO2PLUS_SYNTH_WORK/pico2plus-synth-$t.uf2" || status=1
            "$DEV_DIR/check-board-ram.sh" "firmware/target/$t/$FW_TARGET/release/pico2plus-synth-firmware" | tail -1
            [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        else
            status=1
        fi
    done
    # The one image for every board (PLAN M10.6, DECISIONS D-28): `auto` compiles every board in and the probes pick
    # one at start-up. The default image (DECISIONS D-28): its core 0 room is within ~0.5 KB of the Fruit
    # Jam's own image, thanks to the board-only statics' shared region (PLAN M10.6), so it is out/pico2plus-synth.uf2.
    echo "== firmware auto (one image for every board: --no-default-features --features auto)"
    (cd firmware && cargo clippy --quiet --release --no-default-features --features auto --target-dir target/auto -- -D warnings 2>&1) | quiet_deps
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    (cd firmware && cargo build --quiet --release --no-default-features --features auto --target-dir target/auto 2>&1) | quiet_deps
    if [ "${PIPESTATUS[0]}" -eq 0 ]; then
        cargo run --quiet -p synth-host -- uf2 "firmware/target/auto/$FW_TARGET/release/pico2plus-synth-firmware" \
            -o "$PICO2PLUS_SYNTH_WORK/pico2plus-synth.uf2" || status=1
        "$DEV_DIR/check-overlays.sh" "firmware/target/auto/$FW_TARGET/release/pico2plus-synth-firmware" | tail -1
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
        "$DEV_DIR/check-board-ram.sh" "firmware/target/auto/$FW_TARGET/release/pico2plus-synth-firmware" | tail -6
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    else
        status=1
    fi
    # The built-in sounds (PLAN M10.7, DECISIONS D-30): the `auto` image with the `sounds` feature, linted always;
    # with --sounds also built and made into a UF2 with the blob at 5 MiB (out/pico2plus-synth-sounds.uf2).
    echo "== firmware auto + sounds (the built-in sounds' option: --features auto,sounds)"
    (cd firmware && cargo clippy --quiet --release --no-default-features --features auto,sounds --target-dir target/auto-sounds -- -D warnings 2>&1) | quiet_deps
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    if [ $sounds -eq 1 ]; then
        "$DEV_DIR/make-sounds.sh"
        made=$?
        if [ $made -eq 3 ]; then
            echo "FAIL: --sounds: builtin/ lacks the files listed above (see dev/make-sounds.sh)"
            status=1
        elif [ $made -ne 0 ]; then
            status=1
        else
            (cd firmware && cargo build --quiet --release --no-default-features --features auto,sounds --target-dir target/auto-sounds 2>&1) | quiet_deps
            if [ "${PIPESTATUS[0]}" -eq 0 ]; then
                elf="firmware/target/auto-sounds/$FW_TARGET/release/pico2plus-synth-firmware"
                cargo run --quiet -p synth-host -- uf2 "$elf" --sounds "$PICO2PLUS_SYNTH_WORK/sounds/sounds.bin" \
                    -o "$PICO2PLUS_SYNTH_WORK/pico2plus-synth-sounds.uf2" || status=1
                "$DEV_DIR/check-overlays.sh" "$elf" | tail -1
                [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
                "$DEV_DIR/check-board-ram.sh" "$elf" | tail -1
                [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
            else
                status=1
            fi
        fi
    fi
    uf2s=()
    for uf2 in "$PICO2PLUS_SYNTH_WORK"/pico2plus-synth*.uf2; do
        case "$uf2" in *-sounds.uf2) [ $sounds -eq 1 ] || continue ;; esac # an older --sounds image isn't this run's
        uf2s+=("$uf2")
    done
    python3 -I "$DEV_DIR/check-paths.py" "${uf2s[@]}" || status=1
fi

echo "== requirement coverage (information only; see DEV-6)"
"$DEV_DIR/req_coverage.sh" --summary

if [ $status -eq 0 ]; then
    [ $quick -eq 1 ] && echo "== quick checks passed" || echo "== all checks passed"
else
    echo "== checks FAILED (see above)"
fi
exit $status

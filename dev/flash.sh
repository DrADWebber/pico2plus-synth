#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Build the firmware, make a UF2, and copy it to the board if its bootloader drive is mounted.
#
#   dev/flash.sh                 build (release) the one image for every board (`auto`, PLAN M10.6: every board
#                                compiled in, the board found by probes at start-up), make out/pico2plus-synth.uf2,
#                                copy it to the board if possible (the default, DECISIONS D-28)
#   dev/flash.sh --abs-block     the same, with picotool's RP2350-E10 workaround block (try this if an early
#                                A2-chip board ignores the UF2)
#   dev/flash.sh --bin tone      the sound-out test (PLAN M0.3) instead of the main firmware (a Fruit Jam bring-up
#                                binary: the plain build, target fruitjam)
#   dev/flash.sh --elf <file>    skip the build (used by `cargo run --release` in firmware/: the plain build, which is
#                                the Fruit Jam's, so out/pico2plus-synth-fruitjam.uf2 unless --target says otherwise)
#   dev/flash.sh --target T      one board's own image: target T of boards/targets.toml (its Cargo feature;
#                                `fruitjam` is the plain build in firmware/target/, the others in firmware/target/T/,
#                                as dev/check.sh), making out/pico2plus-synth-T.uf2. Only the main firmware builds for
#                                the Pico targets (PLAN M10.4); the bring-up binaries (`--bin tone|play|bench`) are the
#                                Fruit Jam's. `--target auto` is the default (firmware/target/auto/).
#   dev/flash.sh --sounds        the `auto` image with the built-in sounds (PLAN M10.7: a General MIDI font and four
#                                drum kits at 5 MiB in flash, for boards without a card): dev/make-sounds.sh makes the
#                                blob, out/pico2plus-synth-sounds.uf2 holds both (firmware/target/auto-sounds/). Flashing
#                                a plain image later leaves the sounds in flash, unused (that firmware doesn't look).
#                                Its sources come only from builtin/; if any is missing it stops with the list.
#
# To get the bootloader drive: hold button 1 (BOOT), press and release Reset, let go of button 1.
# A drive called RP2350 appears. If the main firmware or the bench (`--bin bench`) is running, the script does this itself:
# it sends `b` over the USB serial port (dev/serial.sh) and the board restarts into the bootloader. If `picotool` is installed, it is used instead of copying.
# On WSL the drive is under /mnt/<letter> once mounted (the script says how if it can't find it).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
abs=""
bin=pico2plus-synth-firmware
target=""
elf=""
build=1
sounds=0
while [ $# -gt 0 ]; do
    case "$1" in
        --abs-block) abs="--abs-block" ;;
        --bin) bin="$2"; shift ;;
        --target) target="$2"; shift ;;
        --elf) elf="$2"; build=0; shift ;;
        --sounds) sounds=1 ;;
        *) echo "unknown option $1" >&2; exit 2 ;;
    esac
    shift
done
# The default: the one image for every board; the bring-up binaries and a given ELF (the plain build) are the
# Fruit Jam's.
if [ -z "$target" ]; then
    if [ "$bin" = pico2plus-synth-firmware ] && [ -z "$elf" ]; then target=auto; else target=fruitjam; fi
fi
if [ "$target" != auto ] && ! grep -qx "name = \"$target\"" boards/targets.toml; then
    echo "unknown target $target: the targets are $(sed -n 's/^name = "\(.*\)"$/\1/p' boards/targets.toml | xargs)" >&2
    exit 2
fi
# The Fruit Jam is the plain build (its feature is the default), so its artifacts are the ones dev/check.sh makes.
features=()
target_dir="target"
if [ "$target" != fruitjam ]; then
    features=(--no-default-features --features "$target" --target-dir "target/$target")
    target_dir="target/$target"
fi
if [ $sounds -eq 1 ]; then
    if [ "$target" != auto ] || [ "$bin" != pico2plus-synth-firmware ] || [ $build -eq 0 ]; then
        echo "--sounds is for the main firmware's auto image (no --target, --bin or --elf)" >&2
        exit 2
    fi
    "$DEV_DIR/make-sounds.sh"
    case $? in
        0) ;;
        3) echo "no built-in sounds: builtin/ lacks the files listed above (see dev/make-sounds.sh)" >&2; exit 1 ;;
        *) exit 1 ;;
    esac
    features=(--no-default-features --features auto,sounds --target-dir target/auto-sounds)
    target_dir="target/auto-sounds"
fi
[ -n "$elf" ] || elf="firmware/$target_dir/$FW_TARGET/release/$bin"
if [ $build -eq 1 ]; then
    if ! (cd firmware && cargo build --release "${features[@]}" --bin "$bin"); then
        [ "$target" = fruitjam ] || [ "$bin" = pico2plus-synth-firmware ] ||
            echo "$target: --bin $bin is a Fruit Jam bring-up binary (only the main firmware builds for $target)" >&2
        exit 1
    fi
fi
uf2="$PICO2PLUS_SYNTH_WORK/$( [ "$bin" = pico2plus-synth-firmware ] && echo pico2plus-synth || echo "$bin" )"
# The main firmware: out/pico2plus-synth.uf2 is the `auto` image (as dev/check.sh), a board's own out/pico2plus-synth-T.uf2.
if [ "$bin" = pico2plus-synth-firmware ]; then
    [ "$target" = auto ] || uf2="$uf2-$target"
else
    [ "$target" = fruitjam ] || uf2="$uf2-$target"
fi
uf2="$uf2.uf2"
if [ $sounds -eq 1 ]; then
    uf2="$PICO2PLUS_SYNTH_WORK/pico2plus-synth-sounds.uf2"
    cargo run --quiet -p synth-host -- uf2 "$elf" --sounds "$PICO2PLUS_SYNTH_WORK/sounds/sounds.bin" -o "$uf2" $abs || exit 1
else
    cargo run --quiet -p synth-host -- uf2 "$elf" -o "$uf2" $abs
fi

if command -v picotool >/dev/null; then
    # The UF2 with the sounds (they aren't in the ELF), else the ELF.
    if [ $sounds -eq 1 ]; then picotool load -u -v -x -t uf2 "$uf2"; else picotool load -u -v -x -t elf "$elf"; fi
    exit 0
fi
# Where the RP2350 bootloader drive is: a mounted directory (Linux desktops: /run/media or /media; macOS: /Volumes;
# WSL: /mnt/<letter> if mounted by hand), or on WSL a Windows drive letter ("win:E") found through powershell.exe.
find_drive() {
    local d
    for d in /run/media/"$USER"/* /media/"$USER"/* /media/* /Volumes/RP2350* /mnt/[d-z]; do
        if [ -f "$d/INFO_UF2.TXT" ] && grep -qi "RP2350" "$d/INFO_UF2.TXT"; then
            echo "$d"
            return 0
        fi
    done
    if grep -qi microsoft /proc/version 2>/dev/null && command -v powershell.exe >/dev/null; then
        local letter
        letter="$(powershell.exe -NoProfile -Command \
            '(Get-Volume -FileSystemLabel RP2350 -ErrorAction SilentlyContinue | Select-Object -First 1).DriveLetter' \
            2>/dev/null | tr -d '\r\n ')"
        if [ -n "$letter" ]; then
            echo "win:$letter"
            return 0
        fi
    fi
    return 1
}

drive="$(find_drive || true)"
if [ -z "$drive" ] && "$DEV_DIR/serial.sh" port >/dev/null 2>&1; then
    # Our firmware is running: ask it to restart into the bootloader (no BOOT button needed).
    echo "asking the running firmware to restart into the bootloader"
    "$DEV_DIR/serial.sh" send b || true
    for _ in $(seq 1 30); do
        sleep 0.5
        drive="$(find_drive || true)"
        [ -n "$drive" ] && break
    done
fi
if [ -n "$drive" ]; then
    echo "copying to $drive"
    case "$drive" in
        win:*)
            letter="${drive#win:}"
            powershell.exe -NoProfile -Command "Copy-Item -LiteralPath '$(wslpath -w "$uf2")' -Destination '${letter}:\'"
            ;;
        *) cp "$uf2" "$drive/" && sync ;;
    esac
    echo "done: the board restarts by itself"
    exit 0
fi
echo "No RP2350 bootloader drive found. Copy $uf2 to the board yourself (see the top of this script)."
if grep -qi microsoft /proc/version 2>/dev/null; then
    echo "On WSL: drag the file onto the RP2350 drive in Windows Explorer (explorer.exe \"$(wslpath -w "$(dirname "$uf2")")\"),"
    echo "        or mount it (sudo mkdir -p /mnt/e && sudo mount -t drvfs E: /mnt/e) and run this again."
fi
exit 1

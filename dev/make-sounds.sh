#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# The built-in sounds' blob (PLAN M10.7, DECISIONS D-30, SPEC §16.14): out/sounds/sounds.bin, for
# `dev/check.sh --sounds` and `dev/flash.sh --sounds`. Nothing from here goes into the repository.
#
#   dev/make-sounds.sh                 build the blob from builtin/ (the font goes in as the unmodified SF2)
#   dev/make-sounds.sh --import DIR..  copy the sources found in DIR (e.g. a Downloads folder) into builtin/, then say
#                                      what builtin/ still lacks; builds nothing, downloads nothing, deletes nothing
#
# Sources: only builtin/ at the repository's root (owner), git-ignored as a whole, never changed here:
#   builtin/TimGM6mb.sf2           the General MIDI font (GPL-2)
#   builtin/kits/<folder>/         one set folder per kit map, named as the map's `folder` (TR-808 Fischer, TR-909 JGB,
#                                  CR-78 oceansonmars, Oberheim DX oceansonmars), laid out as dev/get-kits.sh leaves
#                                  them in out/kits/: it must hold every file the map names
#   the maps sounds/kits/*.json (one take per role; text only), the credits line sounds/credits.txt (in the repo).
# --import takes from each DIR, per set, the set folder under its name (e.g. a copy of out/kits/TR-808 Fischer/) or
# the pack's zip under its download name (below), unpacked and renamed by `dev/get-kits.sh --offline` in a scratch
# folder (out/sounds/import/) and then copied in.
#
# Exit status: 0 built (or, with --import, builtin/ complete), 3 something is missing from builtin/ (each missing
# file and where it comes from is listed; dev/check.sh --sounds and dev/flash.sh --sounds then fail), else an error.
#
# The font goes in as the original SF2 (owner, DECISIONS D-30): the board copies it into the PSRAM in
# about a second, where decoding an SF3 took 47 s. dev/sf2-to-sf3.py and `synth-host sounds check` stay as tools.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
BUILTIN="$REPO_DIR/builtin"
OUT="$PICO2PLUS_SYNTH_WORK/sounds"
FONT=TimGM6mb.sf2
FONT_FROM="github.com/musescore/musescore-old commit 90c33ef9 (or Debian's timgm6mb-soundfont); GPL-2"

# set folder|zip names as downloaded (the first one) and as dev/get-kits.sh saves it (the last one)|source; licence
SETS=(
    "TR-808 Fischer|sounds-tr808-fischer-85fbecf1bec32553395625ea659e2a56dfd7c0e1.zip tr808-fischer-85fbecf1bec3.zip|https://github.com/tidalcycles/sounds-tr808-fischer commit 85fbecf1 (Code, Download ZIP); CC0 1.0"
    "TR-909 JGB|1643__altemark__tr-909-jgb-pack.zip tr909-jgb.zip|https://freesound.org/people/altemark/packs/1643/ (log in, Download); CC BY 4.0"
    "CR-78 oceansonmars|39611__oceansonmars__cr78-drum-kit.zip cr78-oceansonmars.zip|https://freesound.org/people/oceansonmars/packs/39611/ (log in, Download); CC0 1.0"
    "Oberheim DX oceansonmars|39619__oceansonmars__dx-drum-kit.zip dx-oceansonmars.zip|https://freesound.org/people/oceansonmars/packs/39619/ (log in, Download); CC0 1.0"
)

import=0
dirs=()
case "${1:-}" in
    "") ;;
    --import)
        import=1
        shift
        dirs=("$@")
        [ ${#dirs[@]} -gt 0 ] || { echo "usage: dev/make-sounds.sh [--import DIR...]" >&2; exit 2; }
        ;;
    *) echo "usage: dev/make-sounds.sh [--import DIR...]" >&2; exit 2 ;;
esac
if [ -n "${FRUITJAM_SOUNDS_DIR:-}${FRUITJAM_SOUNDS_FONT:-}" ]; then
    echo "sounds: FRUITJAM_SOUNDS_DIR and FRUITJAM_SOUNDS_FONT are no longer read: the sources come only from builtin/"
fi

# Every kit map's folder and files, one "folder<TAB>file" line each.
needed() {
    python3 -I - sounds/kits/*.json <<'PY'
import json, sys
for p in sys.argv[1:]:
    m = json.load(open(p, encoding="utf-8"))
    for f in m["roles"].values():
        print(m["folder"] + "\t" + f)
PY
}

# Whether builtin/kits/$1/ holds every file the maps name in it.
set_complete() {
    local folder file
    while IFS=$'\t' read -r folder file; do
        [ "$folder" != "$1" ] || [ -f "$BUILTIN/kits/$folder/$file" ] || return 1
    done < <(needed)
}

# The source line of a set folder (from SETS), or a pointer to the credits.
source_of() {
    local s
    for s in "${SETS[@]}"; do
        [ "${s%%|*}" = "$1" ] && { echo "${s##*|}"; return; }
    done
    echo "see sounds/credits.txt and THIRD_PARTY.md"
}

# Lists what builtin/ lacks (font, then per set folder its missing files); status 0 if nothing.
missing_list() {
    local miss=0 folder file n
    declare -A count=() first=() total=()
    if [ ! -f "$BUILTIN/$FONT" ]; then
        echo "  builtin/$FONT"
        echo "      from $FONT_FROM"
        miss=1
    fi
    while IFS=$'\t' read -r folder file; do
        total[$folder]=$(( ${total[$folder]:-0} + 1 ))
        if [ ! -f "$BUILTIN/kits/$folder/$file" ]; then
            count[$folder]=$(( ${count[$folder]:-0} + 1 ))
            [ -n "${first[$folder]:-}" ] || first[$folder]="$file"
        fi
    done < <(needed)
    while IFS= read -r folder; do
        n=${count[$folder]:-0}
        [ "$n" -gt 0 ] || continue
        echo "  builtin/kits/$folder/  ($n of ${total[$folder]} files the map names are missing, e.g. ${first[$folder]})"
        echo "      from $(source_of "$folder")"
        miss=1
    done < <(printf '%s\n' "${!total[@]}" | sort)
    return $miss
}

report_missing() {
    local list
    if list="$(missing_list)"; then return 0; fi
    echo "sounds: the built-in sounds' sources are missing from builtin/ (the only place they are read from):"
    echo "$list"
    echo "Copy them there (layout: README \"For developers\", SPEC §16.14), or put the downloads in one folder and run"
    echo "dev/make-sounds.sh --import FOLDER (a set's folder from out/kits/ will do as well as its zip)."
    return 3
}

if [ $import -eq 1 ]; then
    mkdir -p "$BUILTIN/kits"
    if [ -f "$BUILTIN/$FONT" ]; then
        echo "import: $FONT already in builtin/"
    else
        for d in "${dirs[@]}"; do
            if [ -f "$d/$FONT" ]; then
                cp "$d/$FONT" "$BUILTIN/$FONT" || exit 1
                echo "import: $FONT ($(stat -c %s "$BUILTIN/$FONT") B) copied from $d"
                break
            fi
        done
    fi
    scratch="$OUT/import"
    rm -rf "$scratch"
    zips=()
    for s in "${SETS[@]}"; do
        IFS='|' read -r folder names _ <<<"$s"
        if set_complete "$folder"; then
            echo "import: kits/$folder already complete in builtin/"
            continue
        fi
        read -r -a names <<<"$names"
        short="${names[${#names[@]}-1]}"
        done_set=0
        for d in "${dirs[@]}"; do
            if [ -d "$d/$folder" ]; then
                mkdir -p "$BUILTIN/kits/$folder"
                cp -R "$d/$folder"/. "$BUILTIN/kits/$folder"/ || exit 1
                echo "import: kits/$folder: set folder copied from $d ($(find "$BUILTIN/kits/$folder" -type f | wc -l) files)"
                done_set=1
            else
                for z in "${names[@]}"; do
                    if [ -f "$d/$z" ]; then
                        mkdir -p "$scratch/downloads"
                        cp "$d/$z" "$scratch/downloads/$short" || exit 1
                        zips+=("$folder")
                        echo "import: kits/$folder: $z ($(stat -c %s "$d/$z") B) found in $d"
                        done_set=1
                        break
                    fi
                done
            fi
            [ $done_set -eq 1 ] && break
        done
    done
    if [ ${#zips[@]} -gt 0 ]; then
        PICO2PLUS_KITS_OUT="$scratch" "$DEV_DIR/get-kits.sh" --offline > "$scratch.log" 2>&1 ||
            echo "import: dev/get-kits.sh --offline reported an error (see $scratch.log)"
        for folder in "${zips[@]}"; do
            if [ -d "$scratch/$folder" ]; then
                mkdir -p "$BUILTIN/kits/$folder"
                cp -R "$scratch/$folder"/. "$BUILTIN/kits/$folder"/ || exit 1
                echo "import: kits/$folder: unpacked ($(find "$BUILTIN/kits/$folder" -type f | wc -l) files)"
            else
                echo "import: kits/$folder: the zip didn't unpack (see $scratch.log)"
            fi
        done
    fi
    report_missing || exit 3
    echo "import: builtin/ has everything dev/make-sounds.sh needs ($(du -sh "$BUILTIN" | cut -f1))"
    exit 0
fi

report_missing || exit 3
mkdir -p "$OUT"
kit_args=()
for m in sounds/kits/*.json; do kit_args+=(--kit "$m"); done
cargo run --quiet --release -p synth-host -- sounds build --font "builtin/$FONT" "${kit_args[@]}" --kits builtin/kits \
    --credits sounds/credits.txt -o "$OUT/sounds.bin" > "$OUT/build.txt" || { cat "$OUT/build.txt"; exit 1; }
grep -E '^(kit|font|wrote)' "$OUT/build.txt"

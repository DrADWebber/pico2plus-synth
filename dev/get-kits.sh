#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Fetch the redistributable drum machine sample sets (DECISIONS D-27, SPEC §16.10) into out/kits/ and write their
# kit maps with `synth-host kits`. Nothing goes into the repository or the firmware.
#
#   dev/get-kits.sh             fetch what can be fetched, unpack the Freesound zips that are present, write the maps
#   dev/get-kits.sh --offline   no network: only unpack what is already in out/kits/downloads/ and write the maps
#
# Sets (set folder in out/kits/ ← source; licence):
#   TR-808 Fischer      ← github.com/tidalcycles/sounds-tr808-fischer at a pinned commit; CC0 1.0
#   TR-909 JGB          ← freesound.org/people/altemark/packs/1643/ (Janne G:son Berg); CC BY 4.0, credit needed
#   Oberheim DX oceansonmars ← freesound.org/people/oceansonmars/packs/39619/; CC0 1.0
#   CR-78 oceansonmars       ← freesound.org/people/oceansonmars/packs/39611/; CC0 1.0
#   TR-606 mod oceansonmars  ← freesound.org/people/oceansonmars/packs/44238/; CC0 1.0
#
# The 808 is downloaded by the script (GitHub archive of a pinned commit). Freesound only lets logged-in users
# download (the pack page redirects to the login, and the API's download needs OAuth2), so the script never does:
# it prints each missing pack's page and the exact file to save the pack's zip as (out/kits/downloads/<file>.zip);
# run the script again afterwards. What it can check without an account it does: each pack's public search page
# is asked how many of the pack's sounds carry the expected licence (all must), and a downloaded zip's
# `_readme_and_license.txt` (Freesound puts one in every pack zip) is read and every sound's licence line checked.
#
# Output: out/kits/<set>/ (the WAVs), out/kits/maps/<kit>.json (beside the maps of other kits), out/kits/CREDITS.txt.
# Re-running skips what is already there. Nothing from the downloads is ever executed; zips are only unpacked.
# PICO2PLUS_KITS_OUT=DIR uses DIR instead of out/kits/ (dev/make-sounds.sh --import, with --offline).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"

offline=0
case "${1:-}" in
    --offline) offline=1 ;;
    "") ;;
    *) echo "usage: dev/get-kits.sh [--offline]" >&2; exit 2 ;;
esac

KITS="${PICO2PLUS_KITS_OUT:-$REPO_DIR/out/kits}"   # dev/make-sounds.sh --import unpacks into its own scratch folder
DL="$KITS/downloads"
mkdir -p "$DL" "$KITS/maps"
UA="kit-fetch/1.0"   # generic; no personal details in requests

TR808_COMMIT=85fbecf1bec32553395625ea659e2a56dfd7c0e1
TR808_URL="https://codeload.github.com/tidalcycles/sounds-tr808-fischer/zip/$TR808_COMMIT"

# name|set folder|zip file|page|pack_grouping id|expected licence (Freesound's name)|licence|licence URL|author
SETS=(
    "TR-808|TR-808 Fischer|tr808-fischer-${TR808_COMMIT:0:12}.zip|https://github.com/tidalcycles/sounds-tr808-fischer|||CC0 1.0|https://creativecommons.org/publicdomain/zero/1.0/|Michael Fischer / Technopolis (via TidalCycles)"
    "TR-909 JGB pack|TR-909 JGB|tr909-jgb.zip|https://freesound.org/people/altemark/packs/1643/|1643_TR-909 JGB pack|Attribution|CC BY 4.0|https://creativecommons.org/licenses/by/4.0/|Janne G:son Berg (sampled), altemark (cut up and uploaded)"
    "Oberheim DX (DX Drum Kit)|Oberheim DX oceansonmars|dx-oceansonmars.zip|https://freesound.org/people/oceansonmars/packs/39619/|39619_DX Drum Kit|Creative Commons 0|CC0 1.0|https://creativecommons.org/publicdomain/zero/1.0/|oceansonmars"
    "CR-78 (CR78 Drum Kit)|CR-78 oceansonmars|cr78-oceansonmars.zip|https://freesound.org/people/oceansonmars/packs/39611/|39611_CR78 Drum Kit|Creative Commons 0|CC0 1.0|https://creativecommons.org/publicdomain/zero/1.0/|oceansonmars"
    "TR-606 modified (Modified 606)|TR-606 mod oceansonmars|tr606mod-oceansonmars.zip|https://freesound.org/people/oceansonmars/packs/44238/|44238_Modified 606|Creative Commons 0|CC0 1.0|https://creativecommons.org/publicdomain/zero/1.0/|oceansonmars"
)

# How many sounds a Freesound search page says it found ("224 sounds"), or empty.
fs_count() {
    curl -fsS -A "$UA" --max-time 30 "https://freesound.org/search/?f=$1&g=0" 2>/dev/null |
        python3 -I -c '
import html, re, sys
t = sys.stdin.read()
t = re.sub(r"<script.*?</script>|<style.*?</style>", "", t, flags=re.S)
t = re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", " ", t)))
m = re.search(r"([0-9][0-9,]*) sounds?\b", t)
print(m.group(1).replace(",", "") if m else "")' || true
}

urlenc() { python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$1"; }

# Unpack zip $1 into set folder $2 (via a scratch folder; a single top folder is flattened). Copied, not moved:
# renaming folders fails on the Windows drives under WSL. A failed unpack leaves no set folder behind.
unpack() {
    local zip="$1" dest="$2" tmp="$DL/.unpack" src
    rm -rf "$tmp" && mkdir -p "$tmp"
    unzip -q -o "$zip" -d "$tmp"
    local top=("$tmp"/*)
    src="$tmp"
    if [ ${#top[@]} -eq 1 ] && [ -d "${top[0]}" ]; then src="${top[0]}"; fi
    mkdir -p "$dest"
    cp -R "$src"/. "$dest"/ || { rm -rf "$dest"; return 1; }
    rm -rf "$tmp"
}

# Freesound names every file `<id>__<user>__<name>.wav`, and these packs use short or run-together names (`bd01`,
# `clp03`, `dxkick_02`, `cr78closedhat`) that the name rules (SPEC §16.4) don't read, and mix drum loops in with the
# one-shots. So the hits are renamed to words the rules know (`Kick 01`, `DX Hat Closed`) and the loops go into a
# `Loops/` folder, which `synth-host kits` leaves out. Copied, not moved (see `unpack`). Unknown names keep their
# name without the Freesound prefix, so they show up as unmapped.
layout_freesound() {
    python3 -I - "$1" <<'PY'
import os, re, shutil, sys
root = sys.argv[1]
RULES = [  # (pattern on the lower-case name without the prefix and extension, new name); first match wins
    (r"loop|^\d+_.*drums_\d+", None),
    (r"^dxkick_?(\d*)$", r"DX Kick \1"), (r"^dxsnare_?(\d*)$", r"DX Snare \1"),
    (r"^dxclosedhat_?(\d*)$", r"DX Hat Closed \1"), (r"^dxopenhat_?(\d*)$", r"DX Hat Open \1"),
    (r"^dxtom_?(\d*)$", r"DX Tom \1"),
    (r"^cr78kick_?(\d*)$", r"CR78 Kick \1"), (r"^cr78snare_?(\d*)$", r"CR78 Snare \1"),
    (r"^cr78closedhat_?(\d*)$", r"CR78 Hat Closed \1"), (r"^cr78openhat_?(\d*)$", r"CR78 Hat Open \1"),
    (r"^cr78tom_?(\d*)$", r"CR78 Tom \1"),
    (r"^606bd_oneshot_?(\d*)$", r"606 Kick \1"), (r"^606modbd_oneshot_?(\d*)$", r"606 Kick Mod \1"),
    (r"^606modcy_oneshot_?(\d*)$", r"606 Cymbal \1"), (r"^606modhh_oneshot_?(\d*)$", r"606 Hat Closed \1"),
    (r"^tr-606-mod-sn_oneshot_?(\d*)$", r"606 Snare \1"),
    (r"^bd(\d+)$", r"Kick \1"), (r"^sn(\d+)$", r"Snare \1"), (r"^clp(\d+)$", r"Clap \1"),
    (r"^ch(\d+)$", r"Hat Closed \1"), (r"^oh(\d+)$", r"Hat Open \1"), (r"^rs(\d+)$", r"Rim \1"),
    (r"^ht(\d+)$", r"Tom H \1"), (r"^mt(\d+)$", r"Tom M \1"), (r"^lt(\d+)$", r"Tom L \1"),
    (r"^ride(\d+)$", r"Ride \1"),
]
moved = loops = 0
for d, _, files in os.walk(root):
    if os.path.basename(d) == "Loops":
        continue
    for f in files:
        if not f.lower().endswith(".wav"):
            continue
        stem = re.sub(r"^\d+__[^_]+__", "", f[:-4])
        new, folder = stem, d
        for pat, rep in RULES:
            if re.search(pat, stem.lower()):
                if rep is None:
                    folder = os.path.join(root, "Loops")
                    loops += 1
                else:
                    new = re.sub(pat, rep, stem.lower()).strip()
                break
        dst = os.path.join(folder, new + ".wav")
        if dst != os.path.join(d, f):
            os.makedirs(folder, exist_ok=True)
            shutil.copyfile(os.path.join(d, f), dst)
            os.remove(os.path.join(d, f))
            moved += 1
print(f"   renamed {moved} files ({loops} loops into Loops/)")
PY
}

# The 808's folders are TidalCycles names (bd8, ch8, lt8, ...), most of which `synth-host kits` doesn't read as
# categories; they're copied into category folders it knows (SPEC §16.4 words; the folder name maps a hit whose
# file name says nothing, e.g. LT00.WAV → `Low Tom`).
TR808_FOLDERS=(
    "bd8:Kick" "sd8:Snare" "ch8:Closed Hat" "oh8:Open Hat" "cy8:Cymbal" "cp8:Clap" "rs8:Rimshot" "cl8:Claves"
    "cb8:Cowbell" "ma8:Shaker" "lt8:Low Tom" "mt8:Mid Tom" "ht8:High Tom" "lc8:Low Conga" "mc8:Mid Conga"
    "hc8:High Conga"
)
layout_808() {
    local dest="$1" pair from to
    for pair in "${TR808_FOLDERS[@]}"; do
        from="${pair%%:*}" to="${pair#*:}"
        [ -d "$dest/$from" ] || continue
        mkdir -p "$dest/$to"
        cp "$dest/$from"/* "$dest/$to"/
        rm -rf "${dest:?}/$from"
    done
}

missing=()
present=()
notes=()
for s in "${SETS[@]}"; do
    IFS='|' read -r name folder zip page group fslic lic licurl author <<<"$s"
    dest="$KITS/$folder"
    echo "== $name → out/kits/$folder"

    # Freesound: the public licence check (no account needed).
    if [ -n "$group" ] && [ $offline -eq 0 ]; then
        g="$(urlenc "\"$group\"")"
        all="$(fs_count "pack_grouping:$g")"
        ok="$(fs_count "pack_grouping:$g+license:$(urlenc "\"$fslic\"")")"
        if [ -z "$all" ] || [ -z "$ok" ]; then
            echo "   licence: could not read the search page; check $page by hand"
            notes+=("$name: licence not checked online")
        elif [ "$all" = "$ok" ]; then
            echo "   licence: all $all sounds in the pack are '$fslic' (Freesound search)"
        else
            echo "   licence: ONLY $ok of $all sounds are '$fslic': don't share this set until each file is checked"
            notes+=("$name: $ok of $all sounds have the pack's licence")
        fi
    fi

    if [ -d "$dest" ]; then
        echo "   already unpacked"
        present+=("$folder")
        continue
    fi
    if [ ! -f "$DL/$zip" ]; then
        if [ -z "$group" ] && [ $offline -eq 0 ]; then
            echo "   downloading $TR808_URL"
            curl -fsSL -A "$UA" --max-time 300 -o "$DL/$zip.part" "$TR808_URL"
            mv "$DL/$zip.part" "$DL/$zip"
        else
            echo "   missing: log in at freesound.org, open $page, press Download, and save the zip as"
            echo "            out/kits/downloads/$zip"
            missing+=("$name")
            continue
        fi
    fi
    unpack "$DL/$zip" "$dest"
    if [ -z "$group" ]; then layout_808 "$dest"; else layout_freesound "$dest"; fi
    echo "   unpacked $(find "$dest" -iname '*.wav' | wc -l) WAVs"
    present+=("$folder")
done

# Freesound zips: every sound's licence line in the pack's readme.
for s in "${SETS[@]}"; do
    IFS='|' read -r name folder zip page group fslic lic licurl author <<<"$s"
    readme="$KITS/$folder/_readme_and_license.txt"
    [ -n "$group" ] && [ -f "$readme" ] || continue
    lines="$(tr -d '\r' <"$readme" | grep -i 'license:' || true)"
    n="$(grep -c . <<<"$lines" || true)"
    bad="$(grep -Evic "license: *$fslic( 4\.0)? *\$" <<<"$lines" || true)"
    if [ "$n" = "0" ]; then
        echo "== $name: no licence lines in the zip's readme: check every sound's page before sharing"
        notes+=("$name: licences in the zip not checked")
    elif [ "$bad" = "0" ]; then
        echo "== $name: the zip's readme lists $n sounds, all '$fslic'"
    else
        echo "== $name: $bad of $n sounds in the zip's readme are NOT '$fslic': check before sharing"
        notes+=("$name: $bad sounds in the zip with another licence")
    fi
done

# CREDITS.txt (all sets, with whether they're here).
{
    echo "Drum machine sample sets fetched by dev/get-kits.sh (pico2plus-synth, DECISIONS D-27)."
    echo "These files are not part of pico2plus-synth and are not in its repository or firmware."
    echo
    for s in "${SETS[@]}"; do
        IFS='|' read -r name folder zip page group fslic lic licurl author <<<"$s"
        echo "$name"
        echo "  folder:  $folder$([ -d "$KITS/$folder" ] || echo ' (not downloaded)')"
        echo "  author:  $author"
        echo "  licence: $lic ($licurl)"
        echo "  source:  $page$([ -z "$group" ] && echo " (commit $TR808_COMMIT)")"
        if [ "$lic" = "CC BY 4.0" ]; then
            echo "  credit:  \"TR-909 JGB pack\": TR-909 samples by Janne G:son Berg, cut up and uploaded by altemark,"
            echo "           https://freesound.org/people/altemark/packs/1643/, licensed under CC BY 4.0"
            echo "           (https://creativecommons.org/licenses/by/4.0/). Changes: none."
            [ -f "$KITS/$folder/_readme_and_license.txt" ] &&
                echo "           Per-sound credits: $folder/_readme_and_license.txt (from the pack zip)."
        fi
        echo
    done
} >"$KITS/CREDITS.txt"
echo "== wrote out/kits/CREDITS.txt"

if [ ${#present[@]} -gt 0 ]; then
    args=()
    for f in "${present[@]}"; do args+=("$KITS/$f"); done
    echo "== synth-host kits (maps in out/kits/maps/)"
    cargo run -q -p synth-host -- kits "${args[@]}" -o "$KITS/maps" --check
    # Owner's choice (from out/kits/compare808/): the 808's kick is BD0075 (tone 0, decay 75: the long
    # boom), not the name rules' pick BD0000 (the shortest decay), which becomes its first alternate.
    m808="$KITS/maps/TR-808 Fischer.json"
    if [ -f "$m808" ]; then
        python3 -I - "$m808" <<'PY'
import json, sys
p = sys.argv[1]
m = json.load(open(p))
want, old = "Kick/BD0075.WAV", m["roles"].get("kick", "")
if old != want:
    alts = [a for a in m.get("alts", {}).get("kick", []) if a != want]
    m.setdefault("alts", {})["kick"] = ([old] if old else []) + alts[:3]
    m["roles"]["kick"] = want
    json.dump(m, open(p, "w"), indent=2)
    print(f"   TR-808 Fischer: kick = {want} (owner's choice), {old} as an alternate")
PY
    fi
fi

if [ ${#missing[@]} -gt 0 ]; then
    echo
    echo "Not downloaded (needs a Freesound login; save the zips as shown above, then run this again):"
    printf '  %s\n' "${missing[@]}"
fi
if [ ${#notes[@]} -gt 0 ]; then
    echo
    echo "Licence notes:"
    printf '  %s\n' "${notes[@]}"
fi

#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Collects what a release on GitHub consists of in out/release-<version>/: the regular images, the licence texts that
# must go with them, and checksums. Run dev/check.sh first: this builds nothing.
#
# The image with the built-in sounds is never part of a release: the sounds have licences of their own (THIRD_PARTY.md).
# So any image with something in the sounds' part of the flash is refused.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' firmware/Cargo.toml | head -1)
if [ -n "$(git status --porcelain)" ]; then
    echo "make-release: there are changes that aren't committed" >&2
    exit 1
fi
images=(pico2plus-synth pico2plus-synth-fruitjam pico2plus-synth-pico-plus2-w-audio-gfx pico2plus-synth-pico-plus2-audio-gfx)
dir="out/release-$version"
if [ -e "$dir" ]; then
    echo "make-release: $dir exists already; move it away first" >&2
    exit 1
fi
for i in "${images[@]}"; do
    if [ "out/$i.uf2" -ot "$(git ls-files -z firmware crates boards patches patterns | xargs -0 ls -t | sed -n 1p)" ]; then
        echo "make-release: out/$i.uf2 is older than the source; run dev/check.sh" >&2
        exit 1
    fi
done
python3 - "${images[@]/%/.uf2}" <<'PY'
import struct, sys
SOUNDS = range(0x10500000, 0x10C00000)          # sounds blob: 5 MiB into the flash, up to the overlays (SPEC §16.14)
for name in sys.argv[1:]:
    uf2 = open("out/" + name, "rb").read()
    if not uf2 or any(struct.unpack_from("<I", uf2, i + 12)[0] in SOUNDS for i in range(0, len(uf2), 512)):
        sys.exit(f"make-release: {name} is empty or has built-in sounds in it")
print("== no built-in sounds in the images")
PY
python3 dev/check-paths.py $(printf 'out/%s.uf2 ' "${images[@]}")
mkdir -p "$dir"
for i in "${images[@]}"; do cp "out/$i.uf2" "$dir/"; done
python3 dev/make-licences.py "$dir/LICENCES.txt"
(cd "$dir" && sha256sum ./*.uf2 LICENCES.txt | sed 's# \./# #' > SHA256SUMS && cat SHA256SUMS)
echo "== release $version is in $dir, from commit $(git rev-parse --short HEAD)"

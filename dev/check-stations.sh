#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Asks every built-in radio station (crates/synth-core/src/net/stations.rs) for a few seconds of sound, and lists those
# that don't answer with MP3 or AAC. Needs curl and a network; not part of dev/check.sh.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
bad=0
urls=$(grep -oE '"https?://[^"]+"' crates/synth-core/src/net/stations.rs | tr -d '"' | grep -v '\.example/' | sort -u)
for u in $urls; do
    rate=$(sed -n 's/.*#audio=//p' <<< "$u")
    u=${u%%#*}
    if [[ $u == *.m3u8* ]]; then
        # An HLS station: its playlist names the stream's own playlist, that the pieces.
        list=$(curl -sL -m 6 -A pico2plus-synth "$u" | tr -d '\r' | grep -m1 '^http')
        [ -n "$rate" ] && list=$(sed -E "s/(-audio(=|%3d))[0-9]+/\1$rate/" <<< "$list")
        piece=$(curl -sL -m 6 -A pico2plus-synth "$list" | tr -d '\r' | grep -v '^#' | grep . | tail -1)
        got=$(curl -sL -m 6 -A pico2plus-synth -o /dev/null -w '%{http_code} %{content_type} %{size_download}' "${list%/*}/$piece")
        case "$got" in
            "200 video/"*" "[1-9]*) ;;
            *) echo "FAIL: $u: $got"; bad=1 ;;
        esac
        continue
    fi
    got=$(curl -sL -m 6 -A pico2plus-synth -o /dev/null -w '%{http_code} %{content_type} %{size_download}' "$u")
    case "$got" in
        "200 audio/mpeg "[1-9]* | "200 audio/aac"*" "[1-9]*) ;;
        *) echo "FAIL: $u: $got"; bad=1 ;;
    esac
done
[ "$bad" = 0 ] && echo "== $(echo "$urls" | wc -l) stations answer"
exit "$bad"

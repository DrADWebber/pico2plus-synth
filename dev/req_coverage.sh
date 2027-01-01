#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lists requirements from docs/REQUIREMENTS.md whose Check column says "host test", and whether some code under
# crates/ names them in a "REQ: <ID>" comment (DEV-6).
#
#   dev/req_coverage.sh             table of every such requirement: covered / missing
#   dev/req_coverage.sh --summary   one line per priority
#   dev/req_coverage.sh --strict    like the table, but exit 1 if any MVP requirement is missing (for release)
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
mode="${1:-table}"
covered=$(grep -rhoE 'REQ:[ A-Z0-9,-]+' crates | grep -oE '[A-Z]{2,4}-[0-9]+' | sort -u)
missing_mvp=0
declare -A total done_
# Table rows look like: | ENG-2 | text | MVP | host test |
while IFS='|' read -r _ id _ prio check _; do
    id=$(echo "$id" | xargs); prio=$(echo "$prio" | xargs); check=$(echo "$check" | xargs)
    [[ "$id" =~ ^[A-Z]{2,4}-[0-9]+$ ]] || continue
    [[ "$check" == *"host test"* ]] || continue
    total[$prio]=$(( ${total[$prio]:-0} + 1 ))
    if grep -qx "$id" <<<"$covered"; then
        done_[$prio]=$(( ${done_[$prio]:-0} + 1 )); state="covered"
    else
        state="missing"; [ "$prio" = "MVP" ] && missing_mvp=$((missing_mvp + 1))
    fi
    [ "$mode" != "--summary" ] && printf '%-7s %-8s %s\n' "$id" "$prio" "$state"
done < <(grep -E '^\| [A-Z]{2,4}-[0-9]+ \|' docs/REQUIREMENTS.md)
for p in MVP Later Stretch; do
    [ -n "${total[$p]:-}" ] && echo "   $p: ${done_[$p]:-0} of ${total[$p]} host-testable requirements have tests"
done
if [ "$mode" = "--strict" ] && [ $missing_mvp -gt 0 ]; then
    echo "FAIL: $missing_mvp MVP requirement(s) without a test"; exit 1
fi
exit 0

#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Mutation runner: applies one small code change ("mutation") at a time, runs the tests that should notice, puts the
# code back, and reports whether the tests noticed (docs/tasks/README.md "Safeguards"; ported from fruitjam-emu).
#
#   dev/mutate.sh dev/mutations/<name>.tsv     run every mutation in the file
#   dev/mutate.sh --self-test                  run dev/mutations/selftest.tsv and check the runner itself
#
# TSV format: lines starting '#' and empty lines are skipped; every other line has exactly 5 tab-separated fields:
#   id <TAB> file <TAB> find <TAB> replace <TAB> test-filter
# `find` is literal text that must occur exactly once in `file`; `\t` and `\n` in find/replace mean tab and newline
# (write them as those two characters: a real newline would end the line). `test-filter` is one or more of these,
# separated by commas (the mutation is killed when any of them fails):
#   <filter>             cargo test -q -p synth-core --lib <filter>
#   host:<filter>        cargo test -q -p synth-host <filter>
#   test:<file>          cargo test -q -p synth-core --test <file>   (crates/synth-core/tests/<file>.rs)
#
# Results: killed (tests failed), SURVIVED (tests passed: the tests are too weak), invalid (bad line, find text not
# exactly once, or the mutated code doesn't compile), timeout (counts as killed). Last line:
#   == mutations: K killed, S survived, I invalid, T timeout
# Exit status 0 only if nothing survived and nothing was invalid.
#
# Each mutated file is restored right after its test run (and checked byte for byte), and on Ctrl-C / errors / exit;
# a run that was killed hard (kill -9, power cut) is repaired at the start of the next run from out/mutate/pending.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"

WORK="$PICO2PLUS_SYNTH_WORK/mutate"
PENDING="$WORK/pending" # "<file>" while a mutation is applied; its original is $WORK/pending.orig
mkdir -p "$WORK"

restore_pending() {
    [ -f "$PENDING" ] || return 0
    local f
    f=$(cat "$PENDING")
    cp "$WORK/pending.orig" "$f"
    if ! cmp -s "$WORK/pending.orig" "$f"; then
        echo "FAIL: could not restore $f (its original is $WORK/pending.orig)"
        exit 2
    fi
    rm -f "$PENDING" "$WORK/pending.orig"
}
trap restore_pending EXIT
trap 'restore_pending; echo; echo "== interrupted (sources restored)"; exit 130' INT TERM

if [ -f "$PENDING" ]; then
    echo "== restoring $(cat "$PENDING") from an earlier run that was killed"
    restore_pending
fi

tree_hash() { find crates -name '*.rs' -not -path '*/target/*' -print0 | sort -z | xargs -0 sha256sum; }

# ── self-test ──────────────────────────────────────────────────────────

if [ "${1:-}" = "--self-test" ]; then
    before="$WORK/selftest.before"
    after="$WORK/selftest.after"
    tree_hash >"$before"
    output=$(bash "$DEV_DIR/mutate.sh" "$DEV_DIR/mutations/selftest.tsv" 2>&1)
    echo "$output"
    tree_hash >"$after"
    if ! cmp -s "$before" "$after"; then
        echo "FAIL: source files differ after the run:"
        diff "$before" "$after" | head -10
        exit 1
    fi
    if ! grep -q '^== mutations: 1 killed, 1 survived, 2 invalid, 0 timeout$' <<<"$output"; then
        echo "FAIL: selftest.tsv should give exactly 1 killed, 1 survived and 2 invalid"
        exit 1
    fi
    # self-invalid-compile looks for the text self-killed changed: it finds it only if the file was restored.
    if ! grep -q '^self-invalid-compile .*invalid (does not compile' <<<"$output"; then
        echo "FAIL: self-invalid-compile should not compile (was self-killed's change left in the file?)"
        exit 1
    fi
    echo "== mutate self-test passed"
    exit 0
fi

# ── read the file ──────────────────────────────────────────────────────

tsv="${1:-}"
if [ -z "$tsv" ] || [ ! -f "$tsv" ]; then
    echo "usage: dev/mutate.sh dev/mutations/<name>.tsv | --self-test"
    exit 1
fi

ids=() files=() finds=() repls=() filters=() bad=()
lineno=0
while IFS= read -r line || [ -n "$line" ]; do
    lineno=$((lineno + 1))
    line=${line%$'\r'}
    [[ -z "$line" || "$line" == \#* ]] && continue
    IFS=$'\t' read -r -a f <<<"$line"
    if [ "${#f[@]}" -ne 5 ]; then
        bad+=("line $lineno: ${#f[@]} fields, not 5 (a real newline or tab inside find/replace? write \\n, \\t)")
        continue
    fi
    ids+=("${f[0]}") files+=("${f[1]}") finds+=("${f[2]}") repls+=("${f[3]}") filters+=("${f[4]}")
done <"$tsv"

killed=0 survived=0 invalid=0 timeouts=0
for b in "${bad[@]}"; do
    echo "invalid: $b"
    invalid=$((invalid + 1))
done

run_tests() { # filters (comma-separated) -> sets test_rc (0, or the first failure's status), test_out
    local one cmd out rc
    test_rc=0
    test_out=
    IFS=, read -r -a parts <<<"$1"
    for one in "${parts[@]}"; do
        cmd=(cargo test -q -p synth-core --lib "$one")
        [[ "$one" == host:* ]] && cmd=(cargo test -q -p synth-host "${one#host:}")
        [[ "$one" == test:* ]] && cmd=(cargo test -q -p synth-core --test "${one#test:}")
        rc=0
        out=$(timeout 600 "${cmd[@]}" 2>&1) || rc=$?
        test_out+="$out"$'\n'
        if [ "$rc" -ne 0 ]; then
            test_rc=$rc
            return
        fi
    done
}

# ── baseline: every filter must pass unmutated ────────────────────────

declare -A seen=()
for flt in "${filters[@]}"; do
    [ -n "${seen[$flt]:-}" ] && continue
    seen[$flt]=1
    echo "== baseline: $flt"
    run_tests "$flt"
    if [ "$test_rc" -ne 0 ]; then
        echo "$test_out" | tail -20
        echo "FAIL: the tests fail without mutations (filter '$flt')"
        exit 1
    fi
done

# ── mutate, test, restore ─────────────────────────────────────────────

# apply <file> <find> <replace>: exit 0 = applied, 3 = find text not exactly once (prints the count)
apply() {
    python3 - "$@" <<'PY'
import sys, pathlib
path, find, repl = sys.argv[1], sys.argv[2], sys.argv[3]
dec = lambda s: s.replace('\\t', '\t').replace('\\n', '\n')
find, repl = dec(find), dec(repl)
p = pathlib.Path(path)
text = p.read_bytes().decode()
n = text.count(find)
if n != 1:
    print(n)
    sys.exit(3)
p.write_bytes(text.replace(find, repl, 1).encode())
PY
}

for i in "${!ids[@]}"; do
    id=${ids[$i]} file=${files[$i]}
    if [ ! -f "$file" ]; then
        printf '%-32s invalid (no file %s)\n' "$id" "$file"
        invalid=$((invalid + 1))
        continue
    fi
    cp "$file" "$WORK/pending.orig"
    echo "$file" >"$PENDING"
    if ! count=$(apply "$file" "${finds[$i]}" "${repls[$i]}"); then
        restore_pending
        printf '%-32s invalid (find text found %s times, not once)\n' "$id" "$count"
        invalid=$((invalid + 1))
        continue
    fi
    run_tests "${filters[$i]}"
    restore_pending
    if [ "$test_rc" -eq 124 ]; then
        result=timeout
        timeouts=$((timeouts + 1))
    elif [ "$test_rc" -ne 0 ] && grep -q '^error' <<<"$test_out" && ! grep -q '^test result' <<<"$test_out"; then
        result="invalid (does not compile: $(grep -m1 '^error' <<<"$test_out"))"
        invalid=$((invalid + 1))
    elif [ "$test_rc" -ne 0 ]; then
        result=killed
        killed=$((killed + 1))
    else
        result=SURVIVED
        survived=$((survived + 1))
    fi
    printf '%-32s %s\n' "$id" "$result"
done

echo "== mutations: $killed killed, $survived survived, $invalid invalid, $timeouts timeout"
[ "$survived" -eq 0 ] && [ "$invalid" -eq 0 ]

#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Checks a finished task against the state `dev/task-start.sh <NNN>` recorded (docs/tasks/README.md "Safeguards").
# The model runs it last; the person runs it again to confirm (the model's report is not the proof).
#
#   dev/task-check.sh 019
#
# Fails if a file the task's `files:` doesn't list was created, changed or deleted (docs/PLAN.md and the report
# docs/tasks/NNN-*-done.md are always allowed; the task file, dev/mutations/ and the safeguard scripts never), an
# existing test was removed or edited, #[ignore] was added, a pinned item changed, fewer new tests than `new-tests:`
# or a test named in `tests:` is missing, `cargo fmt` would change something (firmware/ too if it was touched), the
# pinned test fails, or an `expect:` command of the task's <!-- task-check --> block didn't print exactly its line.
# Prints `== task check passed` last, or the failures and `== task check FAILED`.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
n="${1:?usage: dev/task-check.sh <task number, e.g. 019>}"
task=$(ls docs/tasks/"$n"-*.md 2>/dev/null | grep -v -- '-done\.md$' | head -1)
[ -n "$task" ] || { echo "FAIL: no docs/tasks/$n-*.md"; echo "== task check FAILED"; exit 1; }
start="$PICO2PLUS_SYNTH_WORK/task/$n/start.json"
if [ ! -f "$start" ]; then
    echo "FAIL: no $start: the person must run dev/task-start.sh $n before the task starts"
    echo "== task check FAILED"
    exit 1
fi
python3 "$DEV_DIR/task_state.py" check "$start" "$task"

#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Records the tree's state before a task (docs/tasks/README.md "Safeguards"). Run by the PERSON handing the task
# over, in the doer's own copy of the tree, before the model starts:
#
#   dev/task-start.sh 019
#
# The repository is not a git repository, so this is file-based: out/task/<NNN>/start.json holds a hash of every
# file (build output and out/ excluded), the hash of every existing test (attributes and body), the #[ignore] counts
# and the pinned items (generative::tests::the_old_styles_keep_their_events). `dev/task-check.sh <NNN>` compares
# against it.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
n="${1:?usage: dev/task-start.sh <task number, e.g. 019>}"
ls docs/tasks/"$n"-*.md >/dev/null 2>&1 || { echo "FAIL: no docs/tasks/$n-*.md"; exit 1; }
dir="$PICO2PLUS_SYNTH_WORK/task/$n"
mkdir -p "$dir"
python3 "$DEV_DIR/task_state.py" snapshot "$dir/start.json"
echo "== task $n: state recorded in $dir/start.json; now hand over docs/tasks/$n-*.md"

#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lists the project's own files that lack the licence header's SPDX line (README "Licence") and fails if any do.
# Run by dev/check.sh (also --quick). Portable: bash, find, grep.
#
# Covered: *.rs, *.sh, *.py, *.toml, *.tsv, memory.x and boards/memory.x.in (generated files included: their
# generators emit the header). Left out: target/ and vendor/ at any depth (third-party code and firmware blobs),
# out/ (scratch), builtin/ (the --sounds build's third-party inputs, git-ignored), memory/ (not released), docs/
# and Markdown (the README's licence section covers the docs), .git/, and JSON, sound data and
# binaries (no comment syntax). A new file gets the two lines at its top, in its own comment syntax (after a shebang):
#   // Copyright (c) 2026 A D Webber
#   // SPDX-License-Identifier: MIT OR Apache-2.0
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
missing=$(find . \( -name target -o -name vendor -o -name .git -o -path ./out -o -path ./memory -o -path ./docs \
        -o -path ./builtin \) -prune -o -type f \
        \( -name '*.rs' -o -name '*.sh' -o -name '*.py' -o -name '*.toml' -o -name '*.tsv' -o -name memory.x \
        -o -name memory.x.in \) -exec grep -L 'SPDX-License-Identifier: MIT OR Apache-2.0' {} + | sort)
if [ -n "$missing" ]; then
    echo "$missing"
    echo "FAIL: the files above have no licence header (see dev/check-headers.sh for the two lines)"
    exit 1
fi
echo "== licence headers: every owned file has one"

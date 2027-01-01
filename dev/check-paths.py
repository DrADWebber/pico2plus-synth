# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Fails if a UF2 holds this machine's home folder or repository path, or a user's folder of any kind (they come from
source paths in panic messages; dev/env.sh maps them away). Run by dev/check.sh: check-paths.py FILE.uf2..."""
import os
import re
import sys

REPO = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
FOLDERS = [os.path.expanduser("~"), REPO]
PATTERN = b"|".join([re.escape(f.encode()) for f in FOLDERS if len(f) > 1] + [rb"/home/[a-z]", rb"/Users/[A-Za-z]"])

bad = False
for name in sys.argv[1:]:
    with open(name, "rb") as f:
        uf2 = f.read()
    # The flash bytes: 256 of each 512-byte block, after its 32-byte header (a path can run over two blocks).
    flash = b"".join(uf2[i + 32 : i + 288] for i in range(0, len(uf2), 512))
    found = len(re.findall(PATTERN, flash))
    if found:
        print(f"FAIL: {os.path.basename(name)} holds {found} paths of this machine (dev/env.sh)")
        bad = True
if not bad:
    print("== no paths of this machine in the UF2s")
sys.exit(bad)

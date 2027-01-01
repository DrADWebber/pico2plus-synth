#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Proves a firmware ELF's code overlay (firmware/memory.x, firmware/src/overlay.rs, PLAN M8.22) is safe to swap
# while the board runs: nothing calls or points into a member except through its entry points.
#
#   dev/check-overlays.sh [firmware ELF]     (default: the release `pico2plus-synth-firmware`)
#
# The members (.ovl_*) share one SRAM run address and only the running player's is loaded, so:
#  1. A member may branch or point only into itself (or outside the overlay: resident code).
#  2. Code outside the members (flash .text/.flash_text, SRAM .ram_text/.data functions) may branch or point into
#     the overlay only at an entry point: the start of a function in `overlay::entry` (it runs behind
#     `overlay::check`, which panics unless that member is loaded). Calls from flash reach SRAM through long-branch
#     thunks (movw/movt + bx), so movw/movt pairs count as pointers.
#  3. No data word (.rodata, .data) is a code pointer to a member's function (a vtable or a function pointer that
#     resident code could call), except to an entry point.
# Adapted from fruitjam-emu's dev/check-overlays.sh (machines chosen at boot there; live swaps here, hence rule 2).
# Prints `== overlays ok` or every violation.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
elf="${1:-firmware/target/$FW_TARGET/release/pico2plus-synth-firmware}"
bin="$(echo "$(rustc --print sysroot)"/lib/rustlib/*/bin)"      # the llvm tools of the toolchain in use
[ -f "$elf" ] || { echo "FAIL: no $elf (build the firmware first)"; exit 1; }
# Everything is read through pipes (no files: the ELF's disassembly is ~10 MB).
python3 - "$bin" "$elf" <<'EOF'
import re, sys, subprocess, bisect
tools, elf = sys.argv[1], sys.argv[2]
def run(*args, text=True):
    return subprocess.run([f"{tools}/{args[0]}", *args[1:], elf], capture_output=True, text=text, check=True).stdout
sec = {}
for l in run("llvm-objdump", "-h").splitlines():
    f = l.split()
    if len(f) >= 4 and f[1].startswith("."):
        try:
            sec[f[1]] = (int(f[3], 16), int(f[2], 16))  # vma, size
        except ValueError:
            pass
code = [s for s in sec if re.match(r"^\.(ovl_|text$|flash_text$|ram_text$|data$)", s)]
members = [m for m in code if m.startswith(".ovl_")]
if not any(sec[m][1] for m in members):
    print("== overlays: none in this binary"); sys.exit(0)
lo = min(sec[m][0] for m in members); hi = max(sec[m][0] + sec[m][1] for m in members)
# Function symbols per section: (start, size, name); entry points: functions in `overlay::entry`.
funcs = {}
entries = set()
bounds = set()  # the linker's __ovl_* symbols: addresses taken by overlay.rs, not code pointers
for l in run("llvm-objdump", "-t", "-C").splitlines():
    b = re.match(r"([0-9a-f]{8}) .* (__ovl_\S+)$", l)
    if b:
        bounds.add(int(b.group(1), 16))
    m = re.match(r"([0-9a-f]{8}) (.{7}) (\S+)\s+([0-9a-f]{8}) (.*)", l)
    if not m or "F" not in m.group(2):
        continue
    a, s, n, name = int(m.group(1), 16) & ~1, m.group(3), int(m.group(4), 16), m.group(5)
    funcs.setdefault(s, []).append((a, n, name))
    if s.startswith(".ovl_") and "overlay::entry::" in name:
        entries.add((s, a))
entry_at = {a for _, a in entries}
def owner(a):
    return [m for m in members if sec[m][0] <= a < sec[m][0] + sec[m][1]
            and any(f <= a < f + max(n, 1) for f, n, _ in funcs.get(m, []))]
bad = []
def judge(src, a, what):
    if not (lo <= a < hi):
        return  # outside the overlay: resident code, data
    if src in members:
        if any(f <= a < f + max(n, 1) for f, n, _ in funcs.get(src, [])):
            return  # rule 1: within the member itself
        bad.append(f"{src} -> {a:#x} ({', '.join(owner(a)) or 'no function'}): {what}")
    elif a not in entry_at:
        bad.append(f"{src} -> {a:#x} ({', '.join(owner(a)) or 'no function'}, not an entry point): {what}")
for s in code:
    ranges = sorted(funcs.get(s, []))
    def in_func(a):
        # Only instructions inside function symbols (.data holds data that would disassemble as garbage).
        i = bisect.bisect_right(ranges, (a, 1 << 32)) - 1
        return i >= 0 and ranges[i][0] <= a < ranges[i][0] + max(ranges[i][1], 1)
    low = {}  # register -> the last movw's value (a movw/movt pair builds an address)
    for l in run("llvm-objdump", "-d", "--no-show-raw-insn", "-j", s).splitlines():
        at = re.match(r"^\s*([0-9a-f]+):", l)
        if not at or not in_func(int(at.group(1), 16)):
            continue
        b = re.search(r"\s(b|bl|b\.w|b[a-z]{2}(\.w)?|cbn?z\s+\S+,)\s+0x([0-9a-f]+)", l)
        if b:
            judge(s, int(b.group(3), 16), "branch: " + l.strip()[:100])
            continue
        w = re.search(r"^\s*[0-9a-f]+:\s+\.word\s+0x([0-9a-f]+)", l)
        if w:
            judge(s, int(w.group(1), 16) & ~1, "word: " + l.strip()[:100])
            continue
        mw = re.search(r"\smovw\s+(r\d+|lr|ip), #0x([0-9a-f]+)", l)
        mt = re.search(r"\smovt\s+(r\d+|lr|ip), #0x([0-9a-f]+)", l)
        if mw:
            low[mw.group(1)] = int(mw.group(2), 16)
        elif mt and mt.group(1) in low:
            v = (int(mt.group(2), 16) << 16) | low.pop(mt.group(1))
            if v in bounds:
                continue
            judge(s, v & ~1, "movw/movt: " + l.strip()[:100])
# Rule 3: code pointers into the overlay in the data: odd words that are a member function's start (any other
# word in that range is data that merely looks like an address: samples, tables).
starts = {f for m in members for f, _, _ in funcs.get(m, [])}
for s in (".rodata", ".data"):
    if s not in sec:
        continue
    data = subprocess.run([f"{tools}/llvm-objcopy", "-O", "binary", f"--only-section={s}", elf, "-"],
                          capture_output=True, check=True).stdout
    base = sec[s][0]
    for i in range(0, len(data) - 3, 4):
        w = int.from_bytes(data[i:i + 4], "little")
        if w & 1 and (w & ~1) in starts and (w & ~1) not in entry_at:
            bad.append(f"{s}+{i:#x} ({base + i:#x}) -> {w:#x} ({', '.join(owner(w & ~1)) or 'no function'}): data word")
from collections import Counter
for (src, own), n in Counter((b.split(' -> ')[0].split('+')[0], b.split('(')[1].split(')')[0]) for b in bad).most_common(15):
    print(f"FAIL: {n:4d} x {src} -> {own}")
for b in bad[:8]:
    print("FAIL:", b)
if bad:
    print(f"FAIL: {len(bad)} references into the overlay outside its entry points")
    sys.exit(1)
if not entries:
    print("FAIL: no entry points (functions in overlay::entry) in the overlay"); sys.exit(1)
sizes = ", ".join(f"{m[5:]} {sec[m][1]}" for m in members)
print(f"== overlays ok ({len(members)} members: {sizes}; {len(entries)} entry points; {lo:#x}..{hi:#x})")
EOF

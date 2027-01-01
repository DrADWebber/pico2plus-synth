#!/usr/bin/env bash
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
# Proves a firmware ELF's board-only statics (firmware/memory.x "Board-only statics", firmware/src/board_ram.rs,
# PLAN M10.6) are safe to share one SRAM region:
#
#   dev/check-board-ram.sh [firmware ELF]     (default: the release `pico2plus-synth-firmware`)
#
#  1. The members .board_fj, .board_pico, .board_none (those not empty: lld drops an empty one) are NOBITS, all at
#     one address, aligned for every static in them, in SRAM (DMA and atomics), outside cortex-m-rt's .data copy
#     (__sdata..__edata) and .bss zeroing (__sbss..__ebss), and below __euninit (counted in core 0's room).
#  2. Each member holds only the statics this script lists for it (a linker pattern that caught something else
#     fails here), so nothing is in a member that its board's token doesn't guard.
#  3. Each listed task takes its member's token (`ram: FruitJamRam` etc.) in the source, and each listed driver
#     static is used only in a function or type that takes the token (checked by the lines this lists).
# Prints `== board ram ok` or every violation.
set -uo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/env.sh"
cd "$REPO_DIR"
elf="${1:-firmware/target/$FW_TARGET/release/pico2plus-synth-firmware}"
bin="$(echo "$(rustc --print sysroot)"/lib/rustlib/*/bin)"      # the llvm tools of the toolchain in use
[ -f "$elf" ] || { echo "FAIL: no $elf (build the firmware first)"; exit 1; }
python3 - "$bin" "$elf" <<'EOF'
import re, sys, subprocess
tools, elf = sys.argv[1], sys.argv[2]
def run(*args):
    return subprocess.run([f"{tools}/{args[0]}", *args[1:], elf], capture_output=True, text=True, check=True).stdout
# Member -> (token, [(demangled symbol, source file, what must hold the token)]). A task: `fn NAME`; a static:
# the regex of the one item whose signature must take the token.
F = "firmware/src/main.rs"
TABLE = {
    ".board_fj": ("FruitJamRam", [
        ("sd::sd_task::POOL", "firmware/src/app/sd.rs", r"async fn sd_task\("),
        ("sd::card_watch_task::POOL", "firmware/src/app/sd.rs", r"async fn card_watch_task\("),
        ("usb::msc_task::POOL", "firmware/src/app/usb.rs", r"async fn msc_task\("),
        ("usb::usb_host::POOL", "firmware/src/app/usb.rs", r"async fn usb_host\("),
        ("usb::usb_idle::POOL", "firmware/src/app/usb.rs", r"async fn usb_idle\("),
        ("usb::usb_key_repeat::POOL", "firmware/src/app/usb.rs", r"async fn usb_key_repeat\("),
        ("codec::jack_task::POOL", "firmware/src/app/codec.rs", r"async fn jack_task\("),
        ("wifi::wifi_task_fj::POOL", "firmware/src/app/wifi.rs", r"async fn wifi_task_fj\("),
        ("drivers::sdio::RING", "firmware/src/drivers/sdio.rs", r"pub fn new\(\s*common: Common<'static, PIO2>"),
    ]),
    ".board_pico": ("PicoRam", [
        ("cyw43_net::chip_task::POOL", "firmware/src/drivers/cyw43_net.rs", r"async fn chip_task\("),
        ("cyw43_net::stack_task::POOL", "firmware/src/drivers/cyw43_net.rs", r"async fn stack_task\("),
        ("sd::nocard_task::POOL", "firmware/src/app/sd.rs", r"async fn nocard_task\("),
        ("buttons::buttons_task_five::POOL", "firmware/src/app/buttons.rs", r"async fn buttons_task_five\("),
        ("wifi::wifi_task_pico::POOL", "firmware/src/app/wifi.rs", r"async fn wifi_task_pico\("),
        ("drivers::st7567::STATE", "firmware/src/drivers/st7567.rs", r"pub fn start\("),
        ("cyw43_net::UDP_METAS", "firmware/src/drivers/cyw43_net.rs", r"pub fn new\(power"),
    ]),
    ".board_none": ("NoBoardRam", [
        ("unknown_board::{closure#0}::CONFIG_DESC", F, r"async fn unknown_board\("),
        ("unknown_board::{closure#0}::BOS_DESC", F, r"async fn unknown_board\("),
        ("unknown_board::{closure#0}::CONTROL_BUF", F, r"async fn unknown_board\("),
    ]),
}
bad = []
sec = {}
for l in run("llvm-objdump", "-h").splitlines():
    f = re.match(r"\s*\d+ (\.\S+)\s+([0-9a-f]{8}) ([0-9a-f]{8}) [0-9a-f]{8} (\w+)$", l)
    if f:
        sec[f.group(1)] = (int(f.group(3), 16), int(f.group(2), 16), f.group(4))  # vma, size, type
# lld drops an empty member (a per-board image has only its own board's).
members = [m for m in TABLE if m in sec and sec[m][1] > 0]
for m in TABLE:
    if m not in members:
        print(f"  {m}: empty")
if not members:
    print("== board ram: none in this binary"); sys.exit(0)
sym = {}
syms = []
for l in run("llvm-nm", "-S", "-C", "-n").splitlines():
    p = l.split(None, 3)
    if len(p) == 4:
        name = re.sub(r"::h[0-9a-f]{16}$", "", p[3])
        syms.append((int(p[0], 16), int(p[1], 16), name))
    elif len(p) == 3:
        sym[p[2]] = int(p[0], 16)
for a, _, n in syms:
    sym.setdefault(n, a)
# The statics each member section holds (objdump names a symbol's section; the members share addresses).
in_sec = {}
for l in run("llvm-objdump", "-t", "-C").splitlines():
    t = re.match(r"([0-9a-f]{8}) .{7} (\.board_\w+)\t([0-9a-f]{8}) (.*)$", l)
    if t:
        n = re.sub(r"::h[0-9a-f]{16}$", "", t.group(4))
        in_sec.setdefault(t.group(2), []).append((int(t.group(1), 16), int(t.group(3), 16), n))
start = {sec[m][0] for m in members}
if len(start) != 1:
    bad.append(f"the members don't share one address: {[(m, hex(sec[m][0])) for m in members]}")
lo = min(start)
hi = max(sec[m][0] + sec[m][1] for m in members)
if not (0x2000_0000 <= lo and hi <= 0x2008_0000):
    bad.append(f"the region {lo:#x}..{hi:#x} is not in SRAM (0x20000000..0x20080000)")
for a, b in (("__sdata", "__edata"), ("__sbss", "__ebss")):
    if a in sym and b in sym and lo < sym[b] and sym[a] < hi:
        bad.append(f"the region {lo:#x}..{hi:#x} overlaps {a}..{b}: start-up code would write it")
if "__euninit" in sym and hi > sym["__euninit"]:
    bad.append("the region ends above __euninit (not counted below core 0's stack)")
if lo % 8:
    bad.append(f"the region starts at {lo:#x}, not 8-aligned")
total = 0
for m in members:
    vma, size, kind = sec[m]
    if size and kind != "BSS":
        bad.append(f"{m} is {kind}, not NOBITS: something with an initial value was put in it")
    token, allowed = TABLE[m]
    inside = [(a, sz, n) for a, sz, n in in_sec.get(m, []) if sz > 0]
    for a, s, n in inside:
        hit = [e for e in allowed if n.endswith(e[0])]
        if not hit:
            bad.append(f"{m}: {n} ({s} B at {a:#x}) is not listed: nothing proves only its board touches it")
        elif a % (8 if s % 8 == 0 else 4):
            bad.append(f"{m}: {n} at {a:#x} is misaligned")
    found = {e[0] for e in allowed for _, _, n in inside if n.endswith(e[0])}
    total = max(total, size)
    print(f"  {m}: {size} B, {len(inside)} statics ({', '.join(sorted(n.split('::')[-2] + '::' + n.split('::')[-1] for _, _, n in inside)) or 'none'})")
    # The source: each listed item's signature (up to its body's `{`) takes the token.
    for name, path, pat in allowed:
        src = open(path).read()
        hits = [mm.start() for mm in re.finditer(pat, src)]
        if not hits:
            bad.append(f"{m}: {name}: no `{pat}` in {path}"); continue
        for h in hits:
            sig = src[h:src.index("{", h)]
            if not re.search(r"\b_?ram: (?:crate::board_ram::)?" + token + r"\b", sig):
                bad.append(f"{m}: {name}: `{sig.splitlines()[0].strip()}` in {path} doesn't take `ram: {token}`")
print(f"  region {lo:#x}..{hi:#x}: {total} B shared")
if bad:
    for b in bad:
        print("FAIL:", b)
    sys.exit(1)
print("== board ram ok")
EOF

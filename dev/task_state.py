#!/usr/bin/env python3
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The tree's state for dev/task-start.sh and dev/task-check.sh (docs/tasks/README.md "Safeguards").

  task_state.py snapshot <out.json>
  task_state.py check <start.json> <task.md>

The repository is not a git repository, so the state is file-based: a hash of every file in the tree (except build
output and scratch folders), the hash of every existing test (its attributes and body), the number of `#[ignore]`s
per file, and the pinned items (constants that pinned tests compare against).

`check` prints one line per finding and `== task check passed` or `== task check FAILED` last.
"""
import glob
import hashlib
import json
import os
import re
import subprocess
import sys
import time

# Folders never looked at, at any depth: build output, scratch output, caches.
SKIP_DIRS = {"target", "out", ".git", "__pycache__", "node_modules"}
# Folders skipped at the top level only: the agents' memory and other people's scratch.
SKIP_TOP = {"memory", "x"}
# The safeguard's own files and inputs: a task may never change them.
SAFEGUARD = {"dev/task_state.py", "dev/task-check.sh", "dev/task-start.sh", "dev/mutate.sh"}
# Items a pinned test compares against (SPEC §13.15.2): (file, item name). Their text must not change.
PINNED = [
    ("crates/synth-core/src/generative/mod.rs", "OLD_STYLES"),
    ("crates/synth-core/src/generative/mod.rs", "GOLDEN"),
    ("crates/synth-core/src/generative/mod.rs", "GEN_VERSION"),
]
# Run on every check: the pinned test must still pass.
ALWAYS = [
    "cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 "
    "| grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 1 passed; 0 failed",
]


def files():
    for dirpath, dirnames, names in os.walk("."):
        top = dirpath == "."
        dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS and not (top and d in SKIP_TOP))
        for name in names:
            yield os.path.relpath(os.path.join(dirpath, name)).replace(os.sep, "/")


def body_end(text, start):
    """Index of the bracket closing the one at `start` (any of ([{), skipping strings, chars and comments."""
    depth, i, n = 0, start, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            i = text.find("\n", i)
            if i < 0:
                return n - 1
            continue
        if text.startswith("/*", i):
            i = text.find("*/", i) + 2
            continue
        if c == '"':
            i += 1
            while i < n and text[i] != '"':
                i += 2 if text[i] == "\\" else 1
        elif c == "'" and re.match(r"'(\\.[^']*|[^\\'])'", text[i:i + 12]):
            i = text.find("'", i + 2 if text[i + 1] == "\\" else i + 1)
        elif c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return n - 1


def tests_in(path, text):
    """{path::test name: hash of its attributes and body} for every #[test] fn in a Rust file."""
    out = {}
    for m in re.finditer(r"#\[test\]((?:\s*#\[[^\]]*\])*)\s*(?:async\s+)?fn\s+(\w+)\s*\(", text):
        start = text.find("{", m.end())
        body = m.group(1) + text[start:body_end(text, start) + 1]
        out[f"{path}::{m.group(2)}"] = hashlib.sha256(body.encode()).hexdigest()
    return out


def pinned_item(text, name):
    """The text of `const NAME ... ;` (or `static`), or None."""
    m = re.search(r"(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+" + re.escape(name) + r"\s*:", text)
    if not m:
        return None
    i = m.end()
    while i < len(text) and text[i] != ";":
        if text[i] in "([{":
            i = body_end(text, i)
        i += 1
    return text[m.start():i + 1]


def snapshot():
    state = {"files": {}, "tests": {}, "ignores": {}, "pinned": {}, "taken": time.time()}
    for f in sorted(files()):
        data = open(f, "rb").read()
        state["files"][f] = hashlib.sha256(data).hexdigest()
        if f.endswith(".rs"):
            text = data.decode("utf-8", errors="replace")
            state["tests"].update(tests_in(f, text))
            n = len(re.findall(r"#\[ignore", text))
            if n:
                state["ignores"][f] = n
    for path, name in PINNED:
        item = pinned_item(open(path, encoding="utf-8").read(), name) if os.path.exists(path) else None
        state["pinned"][f"{path}::{name}"] = hashlib.sha256(item.encode()).hexdigest() if item else None
    return state


def task_block(task_md):
    """The `<!-- task-check ... -->` block: {key: [values]} (several lines with one key add up)."""
    text = open(task_md, encoding="utf-8").read()
    m = re.search(r"<!--\s*task-check\s*\n(.*?)-->", text, re.S)
    if not m:
        sys.exit(f"FAIL: {task_md} has no <!-- task-check --> block\n== task check FAILED")
    block = {}
    for line in m.group(1).splitlines():
        if ":" in line:
            key, value = line.split(":", 1)
            block.setdefault(key.strip(), []).append(value.strip())
    return block


def run(cmd):
    p = subprocess.run(["bash", "-c", "set -o pipefail; " + cmd], capture_output=True, text=True)
    return p.returncode, p.stdout + p.stderr


def taken(path):
    return json.load(open(path)).get("taken") or os.path.getmtime(path)


def end_state(start_json):
    """Tasks done one after another in the same tree (each `task-start.sh` run when the previous task was handed
    back): task N's end is the next task's start snapshot. Returns (state, which task) or (None, None)."""
    here = taken(start_json)
    later = [p for p in glob.glob(os.path.join(os.path.dirname(os.path.dirname(start_json)), "*", "start.json"))
             if os.path.abspath(p) != os.path.abspath(start_json) and taken(p) > here]
    if not later:
        return None, None
    first = min(later, key=taken)
    return json.load(open(first)), os.path.basename(os.path.dirname(first))


def expect(spec):
    """`<command> => <exact last line>`: (ok, message)."""
    cmd, sep, want = spec.partition(" => ")
    if not sep:
        return False, f"bad expect line (no ' => '): {spec}"
    code, out = run(cmd)
    last = out.strip().splitlines()[-1] if out.strip() else ""
    if last != want.strip():
        return False, f"`{cmd}` printed `{last}`, the task needs `{want.strip()}`"
    return True, f"`{cmd}` => {last}"


def check(start_json, task_md):
    start, block = json.load(open(start_json)), task_block(task_md)
    now, next_task = end_state(start_json)
    if now is None:
        now = snapshot()
    else:
        print(f"note: task {next_task} started later: files and tests are compared with its start snapshot (this "
              f"task's end); the expect: commands run on the current tree")
    allowed = set(" ".join(block.get("files", [])).split())
    task_rel = os.path.relpath(task_md).replace(os.sep, "/")
    allowed.add(task_rel.replace(".md", "-done.md"))  # the doer's report
    allowed.add("docs/PLAN.md")  # ticks (AGENTS.md rule 2)
    bad, ok = [], []
    changed = sorted(f for f in set(start["files"]) | set(now["files"])
                     if start["files"].get(f) != now["files"].get(f))
    for f in changed:
        what = "deleted" if f not in now["files"] else "created" if f not in start["files"] else "changed"
        if f in SAFEGUARD or f == task_rel or f.startswith("dev/mutations/"):
            bad.append(f"{f} {what}: the task file, the mutation files and the safeguard scripts are never changed")
        elif not any(f == a or (a.endswith("/") and f.startswith(a)) for a in allowed):
            bad.append(f"{f} {what}, but the task doesn't list it (files:)")
    if changed and not bad:
        ok.append(f"{len(changed)} files changed, all listed: " + ", ".join(changed))
    for t, h in start["tests"].items():
        if t not in now["tests"]:
            bad.append(f"existing test removed or renamed: {t}")
        elif now["tests"][t] != h:
            bad.append(f"existing test edited (its attributes or body): {t}")
    new = [t for t in now["tests"] if t not in start["tests"]]
    for f, n in now["ignores"].items():
        if n > start["ignores"].get(f, 0):
            bad.append(f"#[ignore] added in {f}")
    for item, h in start.get("pinned", {}).items():
        if now.get("pinned", {}).get(item) != h:
            bad.append(f"pinned item changed or removed: {item} (SPEC §13.15.2: never re-pin in a task)")
    want_new = int((block.get("new-tests") or ["0"])[0])
    names = {t.split("::")[-1] for t in new}
    missing = [t for t in " ".join(block.get("tests", [])).split() if t not in names]
    if len(new) < want_new:
        bad.append(f"{len(new)} new tests, the task asks for at least {want_new}")
    if missing:
        bad.append("tests the task names are missing: " + ", ".join(missing))
    if len(new) >= want_new and not missing:
        ok.append(f"{len(new)} new tests: " + ", ".join(sorted(names)))
    code, out = run("cargo fmt --all --check")
    if code != 0:
        bad.append("`cargo fmt --all --check` fails: run `cargo fmt --all`")
    if any(f.startswith("firmware/") for f in changed):
        code, out = run("cd firmware && cargo fmt --check")
        if code != 0:
            bad.append("`cargo fmt --check` fails in firmware/: run `cargo fmt` there")
    for spec in ALWAYS + block.get("expect", []):
        good, message = expect(spec)
        (ok if good else bad).append(message)
    for line in ok:
        print("ok:", line)
    for line in bad:
        print("FAIL:", line)
    print("== task check passed" if not bad else "== task check FAILED")
    return 0 if not bad else 1


if __name__ == "__main__":
    if sys.argv[1:2] == ["snapshot"] and len(sys.argv) == 3:
        json.dump(snapshot(), open(sys.argv[2], "w"), indent=0)
    elif sys.argv[1:2] == ["check"] and len(sys.argv) == 4:
        sys.exit(check(sys.argv[2], sys.argv[3]))
    else:
        sys.exit(__doc__)

#!/usr/bin/env python3
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Writes the licence texts that must go with a published UF2: make-licences.py OUTPUT.txt

The crates are those of the `auto` image (firmware/Cargo.lock), which holds all that the single boards' images do. Their
texts come from cargo's registry folder, so build the firmware first. A crate without a text of its own is listed under
Apache-2.0 if it offers that, or has its text in docs/licences/. Any other crate without a text is an error.
"""
import os
import pathlib
import re
import subprocess
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
CARGO = pathlib.Path(os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo"))
TREE = ["cargo", "tree", "--locked", "--no-default-features", "--features", "auto", "-e", "normal", "--prefix", "none",
        "--format", "{p}|{l}", "--target", "thumbv8m.main-none-eabihf"]
OURS = {"pico2plus-synth-firmware", "synth-core"}
# Texts from upstream, because the crate has none
UPSTREAM = {"void": "void.txt", "rp-pac": "raspberry-pi.txt", "rp2040-boot2": "raspberry-pi.txt"}
LICENCE_FILE = re.compile(r"(?i)^(licen[cs]e|copying|unlicense|notice|copyright)")
RULE = "=" * 100


def read(path):
    return (REPO / path).read_text(encoding="utf-8")


def folder(name, version, where):
    if where:
        return pathlib.Path(where)
    found = [d for d in CARGO.glob(f"registry/src/*/{name}-{version}") if d.is_dir()]
    if not found:
        sys.exit(f"make-licences: {name} {version} isn't in {CARGO}/registry: build the firmware first")
    return found[0]


def texts_of(name, licence, path):
    files = sorted(f for f in path.iterdir() if f.is_file() and LICENCE_FILE.match(f.name))
    if " OR " in licence and " AND " not in licence and any("MIT" in f.name.upper() for f in files):
        files = [f for f in files if "APACHE" not in f.name.upper()]        # one of the choices is enough
    if files:
        return [f.read_text(encoding="utf-8", errors="replace") for f in files]
    if name in UPSTREAM:
        return [read("docs/licences/" + UPSTREAM[name])]
    if "Apache-2.0" in licence:
        return [read("LICENSE-APACHE")]
    sys.exit(f"make-licences: {name} ({licence}) has no licence text. Put it in docs/licences/ and in UPSTREAM")


def sdio_notice():
    lines = re.findall(r"^//! > ?(.*)$", read("firmware/src/drivers/sdio.rs"), re.M)
    text = "\n".join(lines)
    assert "Rabbit Hole" in text and "Permission is hereby granted" in text, "sdio.rs has lost its notice"
    return text


def iso_notice():
    return re.search(r"```text\n(SC 29 .*?)```", read("THIRD_PARTY.md"), re.S).group(1)


def main():
    tree = subprocess.run(TREE, cwd=REPO / "firmware", stdout=subprocess.PIPE, check=True).stdout.decode()
    crates, groups = [], {}

    def add(who, text):
        key = re.sub(r"\s+", " ", text).strip()
        groups.setdefault(key, (text.strip("\n"), []))[1].append(who)

    for line in sorted({re.sub(r" \(\*\)", "", x) for x in tree.split("\n") if x}):
        package, licence = line.split("|")
        name, version, *rest = package.split(" ", 2)
        where = next((r[1:-1] for r in rest if r.startswith("(/")), None)
        if name in OURS:
            continue
        crates.append(f"{name} {version}: {licence}")
        for text in texts_of(name, licence, folder(name, version[1:], where)):
            add(f"{name} {version}", text)

    add("The Rust core and alloc libraries (MIT OR Apache-2.0), by the Rust Project's developers", read("LICENSE-APACHE"))
    add("AAC number tables, (c) 2003-2010 VisualOn, Inc. (Apache-2.0), laid out anew", read("LICENSE-APACHE"))
    add("HE-AAC number tables, (c) 1998-2009 PacketVideo (Apache-2.0), laid out anew", read("LICENSE-APACHE"))
    add("HE-AAC number tables: the notice of ISO/IEC", iso_notice())
    add("SD bus PIO programs from SDIO_RP2350 (MIT), changed", sdio_notice())
    add("5 x 7 font from the Adafruit GFX Library (BSD)", read("docs/licences/adafruit-gfx.txt"))
    add("Start-up bytes of the ST7567 display from pimoroni-pico (MIT)", read("docs/licences/pimoroni-pico.txt"))
    add("CYW43439 Wi-Fi firmware, in the images for every board and for the Pico Plus 2 W",
        read("firmware/vendor/cyw43-firmware/LICENSE-permissive-binary-license-1.0.txt"))

    out = ["Licences of pico2plus-synth's firmware images", "",
           "pico2plus-synth is (c) 2026 A D Webber, under the MIT licence or the Apache License 2.0, at your option. The",
           "images also contain the parts below. THIRD_PARTY.md in the source tells more about them. The 8 x 8 font",
           "(font8x8_basic, by Daniel Hepper) is in the public domain.", "", "Crates:", ""]
    out += ["  " + c for c in crates]
    out += ["", RULE, "pico2plus-synth", RULE, "", read("LICENSE-MIT").strip("\n"), "", "or the Apache License 2.0, below.", ""]
    for text, who in groups.values():
        out += [RULE, *who, RULE, "", text, ""]
    pathlib.Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8")
    print(f"== licence texts: {len(crates)} crates, {len(groups)} different texts, in {sys.argv[1]}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main()

# pico2plus-synth

Firmware that turns a small RP2350 board into a synthesizer and music box. It plays live MIDI, composes endless
generated tracks, runs a drum machine on sampled kits, plays music files, and streams internet radio. It is written
in Rust. Formerly called fruitjam-synth.

It runs on the **Adafruit Fruit Jam**, and on the **Pimoroni Pico Plus 2 W** with a Pico Omnibus, Pico Audio Pack and
Pico GFX Pack.

**Version:** 1.0.0

**[Read the user manual](docs/MANUAL.md)** for the buttons, the menu and how to use every feature.

- [Features](#features)
- [Building](#building)
- [Installing](#installing)
- [Using it](#using-it)
- [Supported boards](#supported-boards)
- [How it was made](#how-it-was-made)
- [For developers](#for-developers)
- [Licence](#licence)

## Features

### Synthesizer
- 8 parts, each with its own sound and MIDI channel, up to 8 notes at once.
- **Subtractive engine:** two oscillators (saw, pulse, triangle, sine) with hard sync, sub-oscillator and noise, and a
  resonant filter (low-pass, band-pass, high-pass, notch) with drive.
- **FM engine:** 4 operators, 8 algorithms, feedback, an envelope per operator.
- **Wavetable engine:** two morphing wavetable oscillators.
- **Drum engine:** modelled kick, snare, clap, hats, toms, cowbell, clave, cymbal and percussion.
- Three envelopes, two LFOs (free or in time with the tempo), 8 modulation routes, glide, and poly, mono and legato
  modes, per sound.
- **Effects:** chorus/flanger, delay (with ping-pong and tempo sync), reverb, 3-band EQ and a limiter.
- 44 factory patches and 4 factory multis. 512 patches and 16 multis of your own.

### Generated music
- Endless tracks, one after another with no gap.
- [32 styles](docs/MANUAL.md#generator-styles): house, techno, electro, trance, drum and bass, breakbeat, dubstep, synthwave, italo disco, acid, minimal,
  ambient, eurodance, 80s pop, chiptune, metal, cut-up, jazz, dub techno, UK garage, lo-fi hip-hop,
  reggae, ska, funk and disco, Berlin school, blues, Afrobeat and amapiano, salsa and samba, baroque, trip-hop, psytrance
  and jungle.
- Energy, chaos, darkness, density and tempo controls.
- Every track has an id that plays it again, note for note.
- Plays on the synth engines, a SoundFont or an emulated SID chip. On the synth engines, the drums can use a sampled
  kit.

### Drum machine
- Sampled kits: four built in (TR-909, TR-808, CR-78, Oberheim DX), or your own folders of WAVs on the card.
- 34 factory patterns, fills and chains, with tempo and swing.
- A grid editor with accents, probability, ratchets, micro-timing, mute, solo, tap tempo, live recording and undo.
- Live pads from the computer keyboard or MIDI.

### SoundFonts and the SID chip
- General MIDI from SF2 and SF3 SoundFonts, up to 24 notes at once. Large fonts are loaded piece by piece.
- An emulated SID: one or two chips, 6581 or 8580.

### Files (Fruit Jam)
- MIDI (`.mid`), tracker modules (`.mod` `.s3m` `.xm` `.it`), SID tunes (`.sid`).
- Music: MP3, AAC (`.m4a`), Ogg Vorbis, FLAC, Apple Lossless, WAV and AIFF.
- Opens `.zip`, `.tgz` and `.gz` archives like folders.
- FAT and exFAT microSD cards. Lend the card to a computer as a USB drive, without taking it out.

### Network audio
- Internet radio in MP3 and AAC, HLS stations included: about 70 stations built in, the BBC's among them, and 16 of
  your own. The current title is shown where the station sends it. `https://` stations play on the Fruit Jam.
- MP3, AAC, FLAC, Apple Lossless, WAV and AIFF from UPnP/DLNA media servers on your network.

### MIDI
- A class-compliant USB MIDI device: no driver needed.
- Every parameter by CC or NRPN.
- MIDI clock in and out.

### Controls and display
- A full menu on an HDMI/DVI screen with a USB keyboard, or on the GFX Pack's LCD with its five buttons.
- Works without a screen: buttons, coloured lights, and status messages in Morse code.
- A serial console on the same USB cable: type commands from a computer to control everything.
- Patches, multis, drum patterns and settings saved in the board, safe from power cuts and firmware updates.
- One firmware image finds out which board it is on. After repeated crashes it returns to BOOT mode by itself.

### Not in 1.0
- MIDI keyboards plugged straight into the Fruit Jam.
- Microphone or line input, `https://` streams on a Pico.
- A microSD card on a Pico.
- SysEx: the board ignores it, so patches can't be sent or received as dumps.

## Building

You need Linux, macOS, or Windows with WSL2. On Debian or Ubuntu:

```
sudo apt install build-essential python3 curl unzip
curl https://sh.rustup.rs -sSf | sh        # Rust, if you don't have it
dev/setup.sh                               # once: the Rust components and the RP2350 target
dev/check.sh                               # build and test everything
```

The firmware comes out as `out/pico2plus-synth.uf2`. For Fedora, Arch, macOS and Windows, see
[Setting up a build machine](#setting-up-a-build-machine).

### Built-in sounds

The firmware can carry a SoundFont and four drum kits. A Pico has no card slot, so it needs these for SoundFonts and
the drum machine. They aren't in this repository: **download them yourself and put them in a folder called
`builtin/`** at the top of the repository. The folder is there already, and Git ignores what you put in it.

**1. Download these five files into one folder**, such as `~/Downloads`. Keep the zips as they are.

| Sound | Where to get it | File | Licence |
|---|---|---|---|
| TimGM6mb SoundFont | [Direct download](https://raw.githubusercontent.com/musescore/musescore-old/90c33ef9d87b3f5ff92efd3b07d89eb455fb1fef/mscore/share/sound/TimGM6mb.sf2) from MuseScore's old repository | `TimGM6mb.sf2` | GPL-2 |
| TR-808 | [sounds-tr808-fischer](https://github.com/tidalcycles/sounds-tr808-fischer/archive/85fbecf1bec32553395625ea659e2a56dfd7c0e1.zip) (direct download) | `sounds-tr808-fischer-85fbecf1bec32553395625ea659e2a56dfd7c0e1.zip` | CC0 |
| TR-909 | [Freesound pack 1643](https://freesound.org/people/altemark/packs/1643/) | `1643__altemark__tr-909-jgb-pack.zip` | CC BY 4.0 |
| CR-78 | [Freesound pack 39611](https://freesound.org/people/oceansonmars/packs/39611/) | `39611__oceansonmars__cr78-drum-kit.zip` | CC0 |
| Oberheim DX | [Freesound pack 39619](https://freesound.org/people/oceansonmars/packs/39619/) | `39619__oceansonmars__dx-drum-kit.zip` | CC0 |

Freesound needs a free account.

**2. Import them.** This unpacks everything into `builtin/`, and lists anything still missing:

```
dev/make-sounds.sh --import ~/Downloads
```

`builtin/` should then look like this:

```
builtin/
  TimGM6mb.sf2
  kits/
    TR-808 Fischer/
    TR-909 JGB/
    CR-78 oceansonmars/
    Oberheim DX oceansonmars/
```

**3. Build:**

```
dev/check.sh --sounds                      # makes out/pico2plus-synth-sounds.uf2
```

If you give a `--sounds` image to anyone else, the licences above apply to you. [THIRD_PARTY.md](THIRD_PARTY.md) says
what each one asks.

## Installing

Download an image from the [releases](https://github.com/DrADWebber/pico2plus-synth/releases), or [build it](#building).

1. Put the board in BOOT mode: hold **button 1** (on a Pico: **BOOT**), press and release **Reset**, then let go. A
   USB drive called `RP2350` appears.
2. Copy the UF2 file onto it. The board restarts by itself.

| Image | For |
|---|---|
| `pico2plus-synth.uf2` | Every supported board. Use this one. |
| `pico2plus-synth-fruitjam.uf2` | The Fruit Jam only. |
| `pico2plus-synth-pico-plus2-w-audio-gfx.uf2` | The Pico Plus 2 W with both packs only. |
| `pico2plus-synth-pico-plus2-audio-gfx.uf2` | The Pico Plus 2 with both packs only. |
| `pico2plus-synth-sounds.uf2` | Every supported board, plus the built-in sounds. **Not in the releases**, because the sounds have licences of their own: [build it yourself](#built-in-sounds). |

From a checkout, one command builds the firmware and copies it to the board. If the board already runs this firmware,
you don't need to press anything:

```
dev/flash.sh                               # or: dev/flash.sh --sounds
```

If an early RP2350 (A2 chip) ignores the file, try `dev/flash.sh --abs-block`. New firmware keeps your saved patches,
patterns and settings.

## Using it

**First sound:** hold button 1 on the Fruit Jam, or C on the GFX Pack, until the generator starts. Do the same again to
stop it.

**Control it from a computer:** every board also takes typed commands over its USB cable, through a serial port. On a
Pico without the GFX Pack there is no screen and only one button, so this is the main way to control it. From this
repository:

```
dev/serial.sh ask "help"                   # every command
dev/serial.sh ask "gen g3 st=techno"       # play generated techno
dev/serial.sh ask "stop"
```

You can use any serial terminal instead. [The manual](docs/MANUAL.md#14-the-serial-console)
explains how to connect one.

| To learn about | See the manual |
|---|---|
| The buttons on each board | [Buttons](docs/MANUAL.md#2-buttons) |
| The menu, row by row | [The screen and the menu](docs/MANUAL.md#3-the-screen-and-the-menu) |
| Styles, mood and track ids | [The generator](docs/MANUAL.md#4-the-generator) |
| General MIDI fonts | [SoundFonts](docs/MANUAL.md#5-soundfonts) |
| Kits, patterns, the grid editor and pads | [The drum machine](docs/MANUAL.md#6-the-drum-machine) |
| Music files | [Playing files](docs/MANUAL.md#7-playing-files) |
| Wi-Fi, radio and media servers | [Network audio](docs/MANUAL.md#8-network-audio) |
| Playing it from a computer | [USB MIDI](docs/MANUAL.md#9-playing-it-over-usb-midi) |
| Saving sounds and patterns | [Saving your work](docs/MANUAL.md#10-saving-your-work) |
| What goes on the card, and using it as a USB drive | [The microSD card](docs/MANUAL.md#11-the-microsd-card) |
| `/synth.json`, and what starts at power-up | [Settings](docs/MANUAL.md#12-settings) |
| The NeoPixels and Morse messages | [Lights and Morse code](docs/MANUAL.md#13-lights-and-morse-code) |
| Typed commands | [The serial console](docs/MANUAL.md#14-the-serial-console) |
| When something goes wrong | [Troubleshooting](docs/MANUAL.md#15-troubleshooting) |

## Supported boards

| Board | Status in 1.0 |
|---|---|
| Adafruit Fruit Jam | Tested |
| Pimoroni Pico Plus 2 W + Pico Omnibus + Audio Pack + GFX Pack | Tested |
| The same with a Pico Plus 2 (no Wi-Fi) | Builds; not tested |
| Either Pico with the Audio Pack but no GFX Pack (controlled [over USB serial](docs/MANUAL.md#pico-without-the-gfx-pack)) | Builds; not tested |

The Audio Pack and the GFX Pack both use pin GP9: **cover GP9 with tape in the GFX Pack's slot.** The Fruit Jam's Wi-Fi
chip needs Adafruit's AirLift firmware (nina-fw 3.x).

The manual compares what [each board can do](docs/MANUAL.md#which-board-do-you-have).

## How it was made

The project's purpose was to see how far a frontier AI can get by **orchestrating open-weights models** on a real
embedded project. A frontier AI model, working in an agentic coding tool, wrote the requirements, the
specification and the plan, split the work into small task files (`docs/tasks/`, written to
[docs/TASK_TEMPLATE.md](docs/TASK_TEMPLATE.md)), handed them out, reviewed what came back, ran the checks and the
board tests, and kept the documents up to date. Open-weights models running locally did task work:

| Model | Run with |
|---|---|
| Qwen3.6-35B-A3B (Q4_K_M) | llama.cpp |
| ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO | llama.cpp |
| Qwen 3.8 27B (DASLab-Qwen3.8-256k-agent) | Ollama |

[AGENTS.md](AGENTS.md) holds the rules every model works to: one task per session, use the task's code as given,
never weaken a test, and stop with a clear report after three failed attempts. Most of them came from what went
wrong in earlier sessions.

## For developers

| Read | For |
|---|---|
| [docs/MANUAL.md](docs/MANUAL.md) | How it is used: update it when you change a control, a menu row or a command. |
| [AGENTS.md](AGENTS.md) | Rules and commands for anyone (person or model) changing the code. Start here. |
| [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md) | What it must do (requirement IDs). |
| [docs/SPEC.md](docs/SPEC.md) | How it works, including file formats, the menu and the console. |
| [docs/DECISIONS.md](docs/DECISIONS.md) | Settled choices and why. |
| [docs/PLAN.md](docs/PLAN.md), [docs/RELEASE.md](docs/RELEASE.md) | How it was developed and what comes next; the release status and checklist. |
| [docs/HARDWARE.md](docs/HARDWARE.md) | Fruit Jam and Pimoroni board/pack pins, codec, USB, Wi-Fi. |
| [docs/PARAMS.md](docs/PARAMS.md) | Every parameter, with its CC/NRPN (generated). |

The layout:
- `crates/synth-core` is the `no_std` synth library: DSP, engines, MIDI, generator, menu, file formats. It is tested
  on the PC.
- `crates/synth-host` is the PC tool: it renders scenes and generated tracks to WAV, analyses WAVs, builds the
  firmware assets and UF2s, and writes kit maps.
- `firmware/` is the board code (Embassy).

```
dev/setup.sh                      # once: toolchain and RP2350 target
dev/check.sh --quick              # format, lint, host tests, no_std build
dev/check.sh                      # the same plus the firmware: out/pico2plus-synth.uf2 and each board's image
dev/check.sh --sounds             # also the built-in sounds' image
cargo run -p synth-host -- render scenes/smoke.toml -o out/smoke.wav
cargo run -p synth-host -- gen "g3 st=techno" --tracks 1 -o out/techno.wav
dev/flash.sh                      # build the auto image and copy it to the board (--target T: a board's own)
dev/flash.sh --sounds             # the same with the built-in font and kits
```

### Setting up a build machine

Every platform needs the same few things:

- **Rust through [rustup](https://rustup.rs)**, then `dev/setup.sh` from the repository root. `rust-toolchain.toml`
  asks for stable with rustfmt, clippy, **llvm-tools** (the `llvm-objdump`, `llvm-nm` and `llvm-objcopy` that
  `dev/check.sh`'s overlay and board-RAM checks run from `~/.rustup/toolchains/*/lib/rustlib/*/bin`) and the
  RP2350 target `thumbv8m.main-none-eabihf`. If `dev/check.sh` still can't find `llvm-objdump`, run
  `rustup component add llvm-tools`.
- **A C toolchain's linker** for the PC crates: gcc or clang (Linux), the Xcode command-line tools (macOS), the MSVC
  build tools (native Windows). The firmware itself links with Rust's own `rust-lld`.
- **python3** (3.7 or later): the firmware checks, `dev/task-*.sh` and `dev/get-kits.sh` use it.
- **bash 4 or later**: `dev/req_coverage.sh` (run by `dev/check.sh`) and `dev/mutate.sh` use associative arrays. The
  scripts start with `#!/usr/bin/env bash`, so the first `bash` on the `PATH` runs them.
- Optional: **curl** and **unzip** for `dev/get-kits.sh`; **picotool** (2.x, with its udev rules on Linux), which
  `dev/flash.sh` uses instead of copying the UF2 when it is installed.
- For the built-in sounds only: the files in [Built-in sounds](#built-in-sounds).

| Platform | Steps | Tried |
|---|---|---|
| **WSL2 on Windows** (Ubuntu) | As Debian/Ubuntu below, inside WSL. The board stays a Windows device: `dev/flash.sh` finds the `RP2350` drive's letter and copies the UF2 through `powershell.exe`, and `dev/serial.sh` opens the COM port through it too, so no usbipd and no serial group are needed (`powershell.exe` must be on the `PATH`, as WSL sets it by default). | ✅ the set-up this project is built on (Ubuntu 24.04) |
| **Debian / Ubuntu** | `sudo apt install build-essential python3 curl unzip`; rustup; `dev/setup.sh`. Serial: `sudo usermod -aG dialout $USER`, then log in again (`/dev/ttyACM*`). The `RP2350` drive is mounted by the desktop at `/media/$USER/RP2350` (headless: `udisksctl mount -b /dev/sdX1`). | packages and build as on WSL ✅; serial and flashing on a native install not yet tried |
| **Fedora** | `sudo dnf install gcc python3 curl unzip`; rustup (`sudo dnf install rustup && rustup-init`, or rustup.rs); `dev/setup.sh`. Serial: `sudo usermod -aG dialout $USER`, log in again. The drive appears at `/run/media/$USER/RP2350`. | not yet tried |
| **Arch** | `sudo pacman -S --needed base-devel python curl unzip rustup`; `rustup default stable`; `dev/setup.sh`. Serial: `sudo usermod -aG uucp $USER`, log in again. The drive appears at `/run/media/$USER/RP2350` (with udisks2 and a desktop or `udiskie`). | not yet tried |
| **macOS** (Homebrew) | `xcode-select --install`; `brew install rustup bash coreutils` and `rustup-init` (or rustup.rs); put Homebrew's bash and GNU coreutils first: `export PATH="$(brew --prefix)/bin:$(brew --prefix coreutils)/libexec/gnubin:$PATH"` (macOS's own bash is 3.2; `dev/serial.sh` and `dev/mutate.sh` need GNU `timeout`, `dev/mutate.sh` `sha256sum`); `dev/setup.sh`. `dev/flash.sh` looks for the drive at `/Volumes/RP2350`, `dev/serial.sh` for `/dev/cu.usbmodem*`. No GNU sed or grep is needed. | not yet tried |
| **Windows, native** | The `dev/` scripts are written for Linux and WSL (their Windows paths go through WSL's `powershell.exe`): **use WSL2.** Without it, install rustup and the Visual Studio Build Tools ("Desktop development with C++"), and run the checks' `cargo` commands by hand (below); copy the UF2 to the `RP2350` drive in Explorer. Git Bash or MSYS2 might run `dev/check.sh`, but nobody has tried. | not yet tried |

The checks without the scripts (any platform, from the repository root; `dev/check.sh` runs these and more):

```
mkdir -p out
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p synth-core --target thumbv8m.main-none-eabihf --release
cd firmware
cargo build --release --no-default-features --features auto --target-dir target/auto
cd ..
cargo run -p synth-host -- uf2 firmware/target/auto/thumbv8m.main-none-eabihf/release/pico2plus-synth-firmware -o out/pico2plus-synth.uf2
```

## Licence

pico2plus-synth is © 2026 A D Webber and licensed under either of

- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0), or
- the MIT licence ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT),

at your option. This covers the project's own files: the source, scripts, configuration, patches, scenes and the
documentation (the Markdown files carry no header of their own; this section covers them). Every source file starts
with the `SPDX-License-Identifier: MIT OR Apache-2.0` line, and `dev/check-headers.sh` (run by `dev/check.sh`) fails
for one that doesn't.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as
defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.

**Third-party parts** keep their own licences: [THIRD_PARTY.md](THIRD_PARTY.md) lists them and what each asks. In
short:

- Vendored code under `vendor/` and `firmware/vendor/` (the Ogg Vorbis decoder, MIT OR Unlicense; the PIO USB host,
  MIT), with their licence files; parts of a few of our files (the Adafruit 5 × 7 font, BSD; the SD bus PIO
  programs from Rabbit Hole Computing's SDIO_RP2350, MIT; the ST7567 init bytes from Pimoroni, MIT; the public-domain
  8 × 8 font), whose notices are kept in those files.
- The **CYW43439 Wi-Fi firmware** (`firmware/vendor/cyw43-firmware/`, linked into the Pico Plus 2 W's image) is
  under the Infineon Permissive Binary License 1.0, whose text is kept beside it and must travel with an image that
  contains it.
- The **built-in sounds** (`dev/check.sh --sounds`, not in this repository): the sounds image in a `--sounds` UF2
  contains the SoundFont **TimGM6mb** (© 2004 Tim Brechbill, 2010 David Bolton), unmodified, under **GPL-2**, and
  drum samples under CC BY 4.0 (the TR-909, credited in `sounds/credits.txt`) and CC0. Whoever hands out a `--sounds`
  UF2 hands out the font under GPL-2 (give the GPL-2 text and the font's source with it; THIRD_PARTY.md explains).
  The default UF2 contains none of them.

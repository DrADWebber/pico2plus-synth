# AGENTS.md — working on pico2plus-synth

Read this whole file before changing anything. It is short on purpose: your context is limited, so **read only
the documents and SPEC sections that your task names**, not everything in `docs/`.

pico2plus-synth is a multi-timbral synthesizer (subtractive, FM, wavetable, drums, effects) that also generates endless
music from fractal/chaotic processes, and plays SoundFonts, SID tunes, drum kits and music files. It is written in Rust
for RP2350B boards (two Cortex-M33 cores with single-precision FPU, 520 KB SRAM, 8 MB PSRAM): the **Adafruit Fruit Jam**
and Pimoroni's **Pico Plus 2 (W)** with the Pico Audio Pack and GFX Pack. One firmware image detects its board. The
voice pool is 16 voices; 8 of any engine with all effects is the guaranteed load (D-16).

| Document | Read it when |
|---|---|
| `docs/REQUIREMENTS.md` | Your task names a requirement ID (`ENG-2`) and you need its exact wording. |
| `docs/SPEC.md` | Always, but only the sections (§) your task names. §2 says where every file goes. |
| `docs/DECISIONS.md` | You are tempted to do something differently. The answer is probably there. |
| `docs/MANUAL.md` | How a user operates it; update it when you change a control, menu row or console command. |
| `docs/PLAN.md` | You need a milestone's history, core 0's memory rules, or what is open after 1.0 (tick it when done). |
| `docs/HARDWARE.md` | Firmware tasks only (pins, chips, traps of each board). |
| `docs/BENCH.md` | You change code on the audio path: what things cost, and what made them fast. |
| `docs/RELEASE.md` | You prepare a release: status, known issues, checklist. |
| `docs/TASK_TEMPLATE.md` | How tasks are written (you get one per job). |
| `docs/tasks/NNN-*.md` | Your task. Do the one you were given, not the others. |

## How to work (read this first)

1. **One task per session.** Do exactly one task file, from start to report, then stop. If you are asked for
   several tasks, do the first one completely (check passes, report written) and ask before starting the next.
   Never work on two tasks at once. A long session gets compacted (summarised), and then you lose details.
2. **If the task contains code, use it as given.** It has already been checked. Don't "improve" it, rename it
   or re-derive it. Write the tests the task lists around it.
3. **When a test fails, read before you edit.** Re-read the task's Behaviour section and the code, then work out
   on paper which line is wrong. Don't change numbers until the test passes.
4. **Three attempts, then stop.** If the same test still fails after three fixes, stop. Report the test name, its
   message, the values you saw, what you tried, and what you think is wrong. A clear report is a good result.
   Going round in circles is not.
5. **Never weaken a test to make it pass.** Don't change a test's tolerance, expected value or input; don't delete
   it, comment it out or mark it `#[ignore]`. If you think a test in the task is wrong, stop and say why in your
   report. (The task writer makes mistakes too, and wants to know.)
6. **Keep tool output small.** Your context is limited. Always cut long output:
   `cargo test -p synth-core env 2>&1 | tail -30`, `... | grep -A15 'error' | head -60`. Never print a value per
   sample in a loop. Print a few values, or the first one where a condition holds.
7. **Debug prints are temporary.** Remove every `println!`/`dbg!` you added before you finish.
8. **Finish properly.** `cargo fmt --all`, then `dev/check.sh --quick`, and fix every clippy error *in your
   files* until it prints `== quick checks passed`. Passing tests alone is not done. If check.sh fails only
   because of a file outside your task, say so in the report and don't fix that file.

## Rules

1. **Never run `git commit`**, push, or make branches. Leave changes in the working tree.
2. **Only change the files your task names**, plus their tests, `docs/PLAN.md` (ticks), `docs/MANUAL.md` and
   `README.md`. If you
   need to change something else, stop and say so in your report.
3. **`synth-core` is `no_std` with no heap.** No `std::`, no `Vec`/`String`/`Box` outside `#[cfg(test)]`, no
   `alloc`. Use arrays, `const` sizes, and (when the task allows) `heapless`.
4. **`f32` only in `synth-core`** (D-4). `dev/check.sh` fails if the 64-bit float type appears there. Give
   literals a type when Rust can't infer one: `0.5_f32`.
5. **No panics on the audio path.** In `synth-core` don't use `unwrap()`, `expect()` or `panic!` outside tests.
   Index arrays only where the index is provably in range (masks like `i & (N - 1)`, or `.get()`), and never
   divide by something that can be zero (clamp frequencies and times to their minimum first).
6. **No `unsafe` in `synth-core` or `synth-host`** (the workspace forbids it). Firmware may use it where a HAL
   needs it, with a `// SAFETY:` comment.
7. **No new dependencies** unless the task lists them. (In use: `heapless`, `postcard`, `serde`, `libm`, `nanomp3-core`,
   `miniz_oxide` and the vendored `rustb-vorbis` in the core; `hound` and `toml` in the host tool; the Embassy crates,
   `cyw43` and `embedded-sdmmc` in the firmware.) A new one also needs its row in `THIRD_PARTY.md`.
8. **Every change of behaviour comes with tests that fail without it.** Prove it once: with the tests written,
   undo the feature's code, see them fail, then put it back. Tests for a requirement carry a comment
   `// REQ: ENG-2` (several: `// REQ: ENG-1, ENG-9`) on the line above the `#[test]`.
9. A task is done only when **`dev/check.sh --quick` prints `== quick checks passed`** (or `dev/check.sh` prints
   `== all checks passed` if the task touches firmware).
10. **Parameter ids are stable for ever.** Never renumber or reuse one in `params.rs`; add new ids at the end of
    their range (SPEC §9.1).
11. **Don't edit generated files by hand**: `docs/PARAMS.md`, `firmware/assets/*`, `firmware/memory.x`,
    `firmware/src/boards/generated/*`, the generated block of `firmware/Cargo.toml`'s `[features]`. Regenerate them
    with `synth-host` (link rules: edit `boards/memory.x.in`).
12. **Hardware.** You cannot run the board. For 🔌 work, write the code, make it build, and in your report list exactly
    what a person must check on the board. Don't tick 🔌 items in PLAN.md.
13. Put scratch files (WAV renders, saved output) in `out/` (ignored by git), not `/tmp` and not the source folders.

## Commands

Run from the repository root.

| Command | What it does |
|---|---|
| `dev/setup.sh` | Once: toolchain components and the RP2350 target. |
| `dev/check.sh --quick` | fmt check, clippy (warnings are errors), all host tests, f64 ban, `synth-core` built for the RP2350, requirement coverage. **Run after every edit.** |
| `dev/check.sh` | The same plus the firmware: fmt, clippy, every target in `boards/targets.toml` (`out/pico2plus-synth-<target>.uf2`), the bring-up UF2s, and the one image for every board (`auto`): `out/pico2plus-synth.uf2`. |
| `dev/check.sh --sounds` | The same plus the image with the built-in sounds, `out/pico2plus-synth-sounds.uf2` (D-30; needs the files in `builtin/`). |
| `dev/flash.sh` | Build the firmware and copy the UF2 to the board: by default `auto`; `--sounds` with the built-in sounds; `--target T` a board's own image; `--bin bench` the bench (Fruit Jam). If our firmware is running it restarts the board into the bootloader itself; otherwise a person must put it in BOOT mode. Only where a board is attached (rule 12). |
| `dev/serial.sh round` | Print the next complete bench round (bench firmware) from the board's USB serial port (also `ask "<command>"`, `read [s]`, `send TEXT`, `port`). Only where a board is attached. |
| `cargo test -p synth-core <name>` | Run the tests whose name contains `<name>`, while working. |
| `cargo fmt --all` | Fix formatting (check.sh only checks). |
| `cargo run -p synth-host -- render scenes/smoke.toml -o out/smoke.wav` | Render a scene (SPEC §11.2) to a WAV you can listen to. |
| `cargo run -p synth-host -- analyze out/smoke.wav` | Levels, pitch and spectral peaks of a WAV. |
| `cargo run -p synth-host -- params` | Regenerate `docs/PARAMS.md` after changing `params.rs` (a test fails if you forget). |
| `cargo run -p synth-host -- make-assets` | Regenerate `firmware/assets/factory.bin` after changing `patches/factory/` or `patches/multis/` (a test fails if you forget). |
| `cargo run -p synth-host -- board --firmware` | Regenerate `firmware/memory.x`, `firmware/src/boards/generated/` and `firmware/Cargo.toml`'s target features after changing `boards/`, `shields/` or `boards/memory.x.in` (a test fails if you forget). |
| `cargo run -p synth-host -- sysex <patch.toml> -o out/x.syx` | A patch as SysEx (`--part N` or `--store BANK SLOT`). |
| `dev/task-start.sh`, `dev/task-check.sh NNN`, `dev/mutate.sh` | The safeguards around a task (`docs/tasks/README.md`). |
| `dev/check-stations.sh` | Whether every built-in radio station still answers (needs the network). Before a release. |
| `dev/req_coverage.sh` | Which host-testable requirements have tests. |

If a build fails with "Failed to clean up … Directory not empty", it is the NFS share: run the command again.

## Where things go

SPEC §2 has the full layout. In short:

| Path | Contents |
|---|---|
| `crates/synth-core/src/lib.rs` | Module list and constants (`SAMPLE_RATE`, `BLOCK`, `MAX_VOICES`, `NUM_PARTS`). |
| `crates/synth-core/src/` `params.rs`, `patch.rs`, `multi.rs`, `synth.rs`, `voice.rs`, `voice_alloc.rs` | The one parameter table (D-9), patches and multis, and the synth that ties the engines together. |
| `…/dsp/`, `engine/`, `fx/`, `modulation/` | Building blocks (oscillators, filters, tables, delay lines, PRNG); engines (`sub`, `fm`, `wavetable`, `drum`); effects; envelopes, LFOs and the matrix. |
| `…/midi/`, `seq/`, `generative/` | MIDI parser, router, CC/NRPN, SysEx; sequencer and clock; the composer and its styles. |
| `…/sf2/`, `sid/`, `kit/`, `tracker.rs`, `s3m.rs`, `xm.rs`, `it.rs`, `mp3.rs`, `ogg.rs`, `audio.rs`, `wav.rs`, `flac.rs` | SoundFonts, the SID (tunes and synth), drum kits and pattern banks, modules, compressed audio. |
| `…/fs/`, `net/`, `storage/` | Archives, exFAT, the SD bus; HTTP, UPnP, AirLift; patch and settings storage. |
| `…/ui/`, `config.rs`, `startup.rs`, `board.rs` | Text screens, menu, grid editor, gestures, Morse; settings; what starts at power-up; board detection. |
| `crates/synth-host/` | PC tool: render to WAV, analyse, make firmware assets, board files. `std` allowed. |
| `firmware/src/app/` | The firmware's tasks (audio, console, generator, players, drums, USB, Wi-Fi, menu). No pin or chip names. |
| `firmware/src/hal.rs`, `drivers/`, `boards/` | The traits, the drivers behind them, and each board's wiring (`generated/` comes from `synth-host board`). |
| `boards/`, `shields/` | Board and pack descriptions, and the targets (D-25, D-28). |
| `patches/`, `patterns/`, `scenes/`, `sounds/` | Factory patches and multis, drum patterns, host render scripts, kit maps and credits. |
| `vendor/`, `firmware/vendor/`, `builtin/` | Vendored crates and Wi-Fi firmware (THIRD_PARTY.md); the built-in sounds' sources (git-ignored). |

`firmware/` is a separate Cargo workspace.

Add a new module by creating the file and adding `pub mod name;` to the parent `mod.rs` (or `lib.rs`).

## How to do common things

- **A DSP block** (`dsp/xyz.rs`): a `struct` holding its state, `new()` or `const fn new()`, a per-block
  `set_*`/`update` method for coefficients, and a per-sample `process(x: f32) -> f32` (or `tick() -> f32` for
  sources, never `next()`: see Traps). Keep `#[inline]` on per-sample functions. Tests in the same file under
  `#[cfg(test)] mod tests`.
- **Maths:** use `libm` (`libm::sinf`, `libm::expf`, `libm::tanf`, `libm::exp2f`, `libm::powf`). Methods like
  `x.sin()` work in tests but **not** in the `no_std` build, which check.sh does too. Simple methods are fine:
  `abs`, `min`, `max`, `clamp`, `floor` via `libm::floorf`. In per-sample code prefer tables or the approximations
  in `dsp::fastmath` over `libm` calls.
- **A parameter:** one row in `PARAMS` (SPEC §9.1) with the next free id in its range; use it with
  `patch.get(ParamId(..))`; test its default and range; regenerate `docs/PARAMS.md`.
- **An engine:** SPEC §5.2, "Adding an engine".
- **A test that listens:** render with the testkit (SPEC §12.1) and assert a measured property (pitch, RMS,
  decay, spectrum, largest step). Never compare against a stored WAV (D-11). Use tolerances, not `==`, for floats.

## Report at the end of a task

Write, in this order:
1. What you changed (files, one line each).
2. Tests added, with the requirement IDs they cover, and that you saw them fail without the feature (say which
   change you made to see it fail).
3. The last line of `dev/check.sh --quick` (or `dev/check.sh`). If it isn't the pass line, say why.
4. Tests still failing, if any (How to work, step 4), with their messages.
5. Anything a person must check on the board (rule 12).
6. Anything you were unsure about, or decided yourself because the task and SPEC didn't say, and anything in the
   task you think is wrong.

## Traps

- **Untyped float literals become `f64`.** `let x = 0.5;` with nothing else using it is `f64`, and the ban
  catches it. Write `0.5_f32` or give the variable a type.
- **`f32` methods missing in `no_std`:** `sin`, `cos`, `exp`, `powf`, `tan`, `ln`, `sqrt`, `floor`, `round`
  might not exist in `core`. Use `libm`. The error appears only in check.sh's RP2350 build step.
- **Denormals:** filter and reverb state decaying towards zero can become tiny "denormal" numbers that are very
  slow on some CPUs. The firmware turns on flush-to-zero; in the core, don't rely on it, and stop envelopes once
  they're inaudible (−80 dB → 0).
- **Phase accumulators:** keep phase in 0..1 (`if phase >= 1.0 { phase -= 1.0 }`); never let it grow without
  limit (precision loss → pitch drift after minutes).
- **Frequency 0 or above Nyquist** breaks filters and BLEPs. Clamp cutoff to `20.0..=0.45 * SAMPLE_RATE`.
- **`as` casts saturate** (`f32 as i16`), and NaN becomes 0. Fine for output, but a NaN upstream is a bug: assert
  finite in tests.
- **Slow debug tests:** long renders in tests are slow without optimisation. Keep test renders short (≤ 2 s)
  unless the test needs more (decay tests).
- **Clippy is strict** (warnings are errors): group digits consistently (`2093.0045`, not `2093.004_5`), no
  needless `return`, no `as` where `From` works in host code. Ones that have caught us:
  - A method called `next` that isn't `Iterator::next` (`should_implement_trait`): call it `tick`.
  - `x >= a && x <= b` (`manual_range_contains`): write `(a..=b).contains(&x)`.
  - Float constants with more digits than `f32` holds (`excessive_precision`): `1.791_759_5`, not
    `1.791759469228055`.
  - `x.max(lo).min(hi)` written inline (`manual_clamp`). We use it on purpose because `f32::clamp` passes NaN
    through. Put it in a small `fn clamp(x, lo, hi)` helper (no warning), as `modulation/env.rs` does.
  - A `match` inside an `if let` that clippy says can be merged (`collapsible_match`): follow its `help:` line.
- **`f32::clamp` keeps NaN** (`f32::NAN.clamp(0.0, 1.0)` is NaN). Settings arrive from MIDI, SysEx and flash, so
  clamp them with `max`/`min` (NaN becomes the bound), and test with `f32::NAN`.
- **`const fn` can't call `libm`.** Coefficients that need `expf`/`powf` can't be worked out in `new()`. Make
  `new()` safe (silent) and compute them in `set_*` methods.
- **Use `dsp::fastmath::clamp(x, lo, hi)`** for anything that feeds DSP: it turns NaN into `lo` and clippy accepts it.
- **Click tests must act near a peak.** A test that cuts or switches at a random moment may land near a zero crossing,
  where even an instant cut makes no click, so the test passes without the fade. Wait until `|last sample|` is near
  the signal's peak before switching (see `voice.rs` `steal_fade_is_click_free`).
- **Core 0's SRAM is nearly full.** Before you add a `static`, a task or a large local to the firmware, or a cold
  module to synth-core, read "Room on core 0" in `docs/PLAN.md`.
- **The `Synth` is ~330 KB** (effect buffers, wavetable pool). It lives in a `static` on the board. Tests get a 32 MB
  thread stack from `.cargo/config.toml` (`RUST_MIN_STACK`); don't put several synths in one test.
- **`libm::exp2f`, `sinf`, `cosf`, `tanf` compute in `f64` internally**, which the Cortex-M33 emulates in software
  (thousands of cycles per call). They made one voice take over a whole block on the board. `clippy.toml` bans them;
  use `dsp::fastmath::{exp2, sin_cycles, cos_cycles, tan_pi_approx}`. `powf`, `expf`, `logf`, `log2f`, `log10f`,
  `floorf`, `sqrtf` are pure `f32` and allowed (but slow-ish: keep them out of per-sample code). As a last guard,
  `synth-host uf2` (run by `dev/check.sh`) refuses firmware that links software-`f64` routines (`__aeabi_d…`).
- **Nothing is ever exactly reached by a one-pole curve** (`y += (target − y) · c`). If a stage must end at a
  value, aim past it and stop when you cross it (the envelope aims at 1.2 × level and stops at level), or stop
  within a stated distance (1e-4). Don't add tolerances like `target − 1e-3` to make a test pass.

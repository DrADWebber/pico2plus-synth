## Task: `synth-host render`: scenes and TOML patches to WAV  (PLAN M1.5, items 2 (render) and 3)

### Goal
Render a scene file (notes and parameter changes over time, SPEC §11.2) with factory-style TOML patches
(SPEC §9.4) into a WAV, so sounds can be heard and checked without the board (DEV-2).

### Read first
- SPEC §11.1, §11.2 Scene format, §9.4 Factory patches
- REQUIREMENTS DEV-2, PAT-5
- crates/synth-host/src/main.rs, crates/synth-host/src/wav.rs
- crates/synth-core/src/synth.rs, crates/synth-core/src/params.rs (tasks 004, 015 must be done)

### Files
- Create: crates/synth-host/src/patch_toml.rs, crates/synth-host/src/scene.rs, crates/synth-host/tests/render_smoke.rs,
  patches/test/000-init.toml, scenes/smoke.toml
- Change: crates/synth-host/src/main.rs (the `render` command, usage text), crates/synth-host/Cargo.toml
- Don't touch: synth-core.

### Behaviour
**Patch TOML** (`patch_toml::load(path) -> Result<Patch, String>`, and `parse(text) -> Result<Patch, String>`)
1. `name` (string, ≤ 16 ASCII characters) sets the name. Every other top-level key must be a Patch-scope parameter
   key (`params::by_key`). Values: a number (integer or float), a boolean for Bool params, or for Enum params the
   name as a string (`engine = "sub"`).
2. Errors (returned, with the key in the message): unknown key, wrong scope, wrong value type, unknown enum name,
   a number outside min..=max. Starts from `Patch::new()`, so missing keys keep their defaults.

**Scene** (`scene::load(path)`, `scene::parse(text, base_dir)`)
3. `seconds` (required, 0 < s ≤ 600). `[parts.N]` with N = 1..8 (part index N − 1): `patch` (path relative to the
   repository root, i.e. the current directory when the command runs) and optional `channel` (1–16).
4. `[[events]]`, each with `at` (seconds ≥ 0) and exactly one of:
   - `note = { part, key, velocity, length }` → NoteOn at `at`, NoteOff at `at + length`, `Target::Part(part − 1)`.
   - `set = { part, key, value }` → `SetParam` (value number, bool or enum name, checked as in 1–2; Part-scope keys
     allowed here too).
   - `cc = { channel, cc, value }` → `Control` with `Target::Channel(channel − 1)`.
   Anything else → an error naming the event's index.
5. Rendering: a `Synth` with each part's patch loaded and channels set; events sorted by time (stable); each is
   sent before the block that contains its time (frame 0); blocks are rendered until `seconds`; the output is
   exactly `round(seconds · 48000)` frames.
6. `synth-host render <scene.toml> -o <out.wav>`: writes a 16-bit WAV with the existing `wav.rs`; prints frames,
   peak (dBFS) and RMS (dBFS). If any sample is not finite, it fails with an error instead of writing.

**Files**
7. `patches/test/000-init.toml`: `name = "Init"` and a quiet amp envelope (`"env1.attack" = 0.01`,
   `"env1.release" = 0.3`).
8. `scenes/smoke.toml`: 2.0 s, part 1 = the init patch on channel 1, a C major chord (60, 64, 67) at 0.0 for
   1.0 s, a note 72 at 1.0 for 0.5 s, `set` of `amp.level` to 0.5 at 1.2, and a `cc` 7 (volume) at 1.5.

### Tests to add
- In `patch_toml.rs`: `parses_numbers_enums_bools_and_name`, `missing_keys_keep_defaults` (// REQ: PAT-4),
  `errors_name_the_key` (unknown key, out of range, bad enum name, wrong type) // REQ: PAT-5
- In `scene.rs`: `parses_the_spec_example` (SPEC §11.2 text with the patch path replaced) , `events_are_sorted`,
  `bad_event_is_an_error` // REQ: DEV-2
- `tests/render_smoke.rs`: runs the built binary (`env!("CARGO_BIN_EXE_synth-host")`) on `scenes/smoke.toml`
  writing into `env!("CARGO_TARGET_TMPDIR")`; reads the WAV back with `hound`: 2 channels, 48 kHz, 96,000 frames,
  RMS of 0.0–1.0 s > 0.01, peak ≤ 1.0 (the synth's hard clip), and the last 0.2 s quieter than the first second. // REQ: DEV-2

### Dependencies
In crates/synth-host/Cargo.toml (agreed in AGENTS.md rule 7): `toml = "1"`; `[dev-dependencies] hound = "3.5"`.

### Not part of this
`analyze` (task 017), `make-assets` and factory banks (M6.6), MIDI file import.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `cargo run -p synth-host -- render scenes/smoke.toml -o out/smoke.wav` makes a WAV a person can play.
- `render_smoke` fails if NoteOff events are never sent (tried once: the tail is no longer quieter).
- PLAN.md: tick M1.5 item 3; under item 2 write *render done; analyze in task 017*.

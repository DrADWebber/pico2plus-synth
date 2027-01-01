## Task: `synth-host analyze`: measure a WAV  (PLAN M1.5, item 2, second half)

### Goal
Print the measured properties of any WAV (pitch, levels, DC, crest factor, spectral peaks), so a person or a model
can check a render without listening, using the same measures as the tests (D-11).

### Read first
- SPEC §11.1 (`analyze`)
- crates/synth-core/src/testkit.rs (task 012): the same measures; copy what you need
- crates/synth-host/src/main.rs

### Files
- Create: crates/synth-host/src/analysis.rs
- Change: crates/synth-host/src/main.rs (the `analyze` command, usage text), crates/synth-host/Cargo.toml (move
  `hound` from dev-dependencies to dependencies)
- Don't touch: synth-core. (The testkit is `#[cfg(test)]` inside synth-core and can't be used from synth-host; a
  copy of the few functions here is the agreed cost.)

### Behaviour
1. `synth-host analyze <file.wav>` reads 16-bit integer or 32-bit float WAVs (mono or stereo, any sample rate) with
   `hound`. Other formats → an error naming the format.
2. It analyses each channel separately (and says which), and prints, one value per line:
   - `frames`, `seconds`, `sample rate`
   - `peak` and `RMS` in dBFS (`-inf` for silence), `DC` (mean), `crest factor` in dB (peak − RMS)
   - `pitch`: Hz with 2 decimals, the nearest note name (`A4`, `C#5`; MIDI 60 = C4), and the cents off it; or
     `none` if fewer than 3 crossings
   - `peaks`: the 5 largest spectral peaks as `Hz (dB)`, relative to the largest
3. The functions in `analysis.rs` take a `sample_rate` argument (the testkit's assume 48 kHz) and work on `&[f32]`.
   `f64` is allowed here (synth-host is not synth-core), but `f32` is fine.
4. `note_name(midi: i32) -> String`.

### Tests to add
In `analysis.rs`:
- `note_names`: 60 → C4, 69 → A4, 61 → C#4, 0 → C-1, 127 → G9.
- `analyses_a_sine`: 0.5 s of 440 Hz at amplitude 0.5 → peak −6.02 dBFS ± 0.05, RMS −9.03 ± 0.05, crest 3.01 ± 0.05,
  pitch 440 ± 0.01 Hz → "A4 +0 cents", first spectral peak at 440 ± 3 Hz. // REQ: DEV-2
- `analyses_at_44100`: the same at 44,100 Hz gives the same pitch. // REQ: DEV-2
- `silence_is_minus_inf_and_no_pitch`. // REQ: DEV-2
- An integration test in `crates/synth-host/tests/analyze.rs`: write a WAV with `hound` into
  `env!("CARGO_TARGET_TMPDIR")`, run the binary, check the output contains `A4`. // REQ: DEV-2

### Dependencies
`hound = "3.5"` as a normal dependency of synth-host (agreed in AGENTS.md rule 7).

### Not part of this
Changing `render` or `wav.rs`, plots, a JSON output format.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `cargo run -p synth-host -- analyze out/smoke.wav` (after task 016) prints sensible values.
- `analyses_at_44100` fails if the pitch function assumes 48 kHz (tried once).
- PLAN.md: tick M1.5 item 2, and M1.5 if items 1 and 3 are ticked.

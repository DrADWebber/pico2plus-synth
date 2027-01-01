# Task 019 done: Board and shield descriptions and their checker

Done in the doer's copy (`pico2plus-synth-019`).

## 1. What changed

- `boards/fruitjam/board.toml` — created, copied exactly from the task (38 `[[pin]]` claims, audio, display, input, 2 indicators, storage, network).
- `boards/pico-plus2-w/board.toml` — created, copied exactly (Qw/ST i2c shared `i2c0`, Wi-Fi pins, BOOT button, PSRAM, LED via RM2, flash storage, cyw43).
- `boards/pico-plus2/board.toml` — created, copied exactly (no Wi-Fi, `vbus.sense`, `led`, BOOT button).
- `shields/pico-omnibus/shield.toml` — created, copied exactly (comment only, an empty TOML document).
- `shields/pico-audio-pack/shield.toml` — created, copied exactly (I2S on GP9-11, mute GP22, pcm5100a).
- `shields/pico-gfx-pack/shield.toml` — created, copied exactly (ST7567 on SPI0, RGBW backlight, 5 buttons).
- `boards/targets.toml` — created, copied exactly (fruitjam, pico-plus2-w-audio-gfx, pico-plus2-audio-gfx).
- `crates/synth-host/src/board.rs` — created: the task's code verbatim, plus the `#[cfg(test)] mod tests` with the 11 tests (the task's helpers verbatim; `cargo fmt` reflowed two long lines of the helpers, required by the fmt check).
- `crates/synth-host/src/main.rs` — the four task edits: doc-comment line, `mod board;`, the `USAGE` line, the `Some("board")` match arm.
- `docs/PLAN.md` — ticked the first two items of M10.1 (the third stays open: the firmware doesn't use the files yet, that is M10.2).

## 2. Tests added

11 new tests in `board.rs`, all `// REQ: BRD-1` (BRD-1 is the only requirement the task names):

`the_fruit_jam_checks_and_gives_its_files`, `the_pico_targets_check_with_their_mods`,
`the_packs_clash_without_their_mods`, `shared_pins_need_the_same_group`, `bad_mods_are_named`,
`a_cut_pin_takes_what_used_it`, `a_target_has_exactly_one_audio_output_and_a_control`,
`psram_features_need_psram_and_gpios_must_exist`, `description_errors_are_named`,
`the_generated_files_of_a_small_board`, `the_command_writes_three_files_or_nothing`.

They were seen to fail without the feature: with the clash condition in `merge` disabled
(`if a.gpio == b.gpio && …` → `if false {`, file restored byte-identical afterwards), 3 of the
tests failed (`the_packs_clash_without_their_mods`, `shared_pins_need_the_same_group`, and the
GPIO0 clash case) before the change was undone. With the code fully in place all 11 pass:
`test result: ok. 11 passed; 0 failed`.

The 16 planted bugs are all caught: `== mutations: 16 killed, 0 survived, 0 invalid, 0 timeout`.

## 3. Checks

- `dev/check.sh --quick` last line: `== quick checks passed`.
- `dev/task-check.sh 019` last line: `== task check passed`. Its whole output:

```
ok: 10 files changed, all listed: boards/fruitjam/board.toml, boards/pico-plus2-w/board.toml, boards/pico-plus2/board.toml, boards/targets.toml, crates/synth-host/src/board.rs, crates/synth-host/src/main.rs, docs/PLAN.md, shields/pico-audio-pack/shield.toml, shields/pico-gfx-pack/shield.toml, shields/pico-omnibus/shield.toml
ok: 11 new tests: a_cut_pin_takes_what_used_it, a_target_has_exactly_one_audio_output_and_a_control, bad_mods_are_named, description_errors_are_named, psram_features_need_psram_and_gpios_must_exist, shared_pins_need_the_same_group, the_command_writes_three_files_or_nothing, the_fruit_jam_checks_and_gives_its_files, the_generated_files_of_a_small_board, the_packs_clash_without_their_mods, the_pico_targets_check_with_their_mods
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-host --bin synth-host board::tests 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 11 passed; 0 failed
ok: `cargo run -q -p synth-host -- board pico-plus2-w-audio-gfx 2>&1 | tail -1 | sed 's/ into .*//'` => == pico-plus2-w-audio-gfx: checked, wrote board.rs, features.txt, memory.x
ok: `cargo run -q -p synth-host -- board pico-plus2-w --shields pico-omnibus,pico-audio-pack,pico-gfx-pack 2>&1 | head -1` => error: GPIO9 claimed twice: pico-audio-pack (i2s.data) and pico-gfx-pack (backlight.w)
ok: `dev/mutate.sh dev/mutations/019-board.tsv 2>&1 | tail -1` => == mutations: 16 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

## 4. Tests still failing

None.

## 5. Board checks (rule 12)

None for this task: it is host-side only (`synth-host`), no firmware change. The third item of
PLAN M10.1 (the Fruit Jam firmware building from its generated files) is deliberately left to
M10.2.

## 6. Uncertainties and decisions

- The task's test 6 says "Mod `tiny: GP25 cut` → features have no `indicator-led`" without naming
  the shields for that case; a lone `tiny` board has no `[audio]` and would never reach a `Merged`,
  so I used `dac` alongside (as the neighbouring cases do) — the assertion itself is exactly as
  given.
- The task's helpers and my tests needed one `cargo fmt` reflow each (a long method chain and a
  long `format!` closure). `dev/check.sh`'s fmt check makes this mandatory; no behaviour changed.
- Everything else is the task's code and values, used as given.

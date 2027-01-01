## Task 026 done: Kill the survivors — button gestures, Morse status, the settings file  (PLAN M10.3; REQ UI-12, UI-13, CFG-1)

In a copy of the tree (after tasks 018, 023, 024 and 025, in the same copy).

### 1. What changed

- `crates/synth-core/tests/kill_config_ui.rs` — created: 10 new integration tests, the only change.
  `gesture.rs`, `morse.rs`, `config.rs` and their existing tests are untouched, as is `dev/mutations/026-config-ui.tsv`.

### 2. Tests

10 tests (the required count), each `// REQ:` commented, each killing at least one of the 20 planted bugs.
Seen to fail without the correct behaviour: `dev/mutate.sh dev/mutations/026-config-ui.tsv` puts each of the 20
small bugs into the code one at a time and runs this test file — **all 20 are killed** (`== mutations: 20 killed,
0 survived, 0 invalid, 0 timeout`), and all 10 still pass on the real code.

Which test kills which bug, and why:

| Bug (what it changes) | Killed by | Why |
|---|---|---|
| `g-gap-le` (`<=` → `<` for the double gap in `press`) | `a_gap_of_exactly_300_ms_is_a_double` | A 300 ms gap must be a Double; with `<` the second press falls through to a second short — the test expects exactly `[(Double, 540)]`. |
| `g-short-lt` (`<` → `<=` for the short limit in `release`) | `a_press_of_exactly_400_ms_gives_nothing` | A 400 ms press must give nothing; with `<=` it comes out as a Short. |
| `g-short-450` (`SHORT_MAX_MS` 400 → 450) | `a_press_of_exactly_400_ms_gives_nothing` | 400 < 450, so the same 400 ms press would be a Short. |
| `g-rare-lost` (late press of a possible double no longer reports the first short) | `a_short_is_never_lost_when_ticks_are_rare` | The rule's example: ticks at 0, 10, 30, 100, 120, 130, then 600 — the first short must come at the 600 tick; the bug returns `None` there (and the later `Long` at 1200 would also not match). |
| `g-second-held` (second press's first short waits for `LONG_MS` instead of `SHORT_MAX_MS`) | `a_held_second_press_reports_the_first_short_at_400_ms` | The first short must be reported at t=620 (400 ms into the second press); the bug reports it at 820, so the whole `[(Short, 620), (Long, 820)]` list mismatches. |
| `g-is-pressed-raw` (`is_pressed` returns the raw level) | `is_pressed_is_the_debounced_level` | A press younger than 20 ms must not read as pressed (the raw level already is), and a sub-20 ms bounce must not unpress (the raw level already has). |
| `m-period` (`.` → `.-.-.`) | `punctuation_codes_and_names_keep_their_digits` | `code('.')` must be the ITU `.-.-.-`. |
| `m-name-digits` (`short_name` keeps only letters) | `punctuation_codes_and_names_keep_their_digits` | `short_name("2step")` must be `2STEP`, not `STEP`. |
| `m-msg-digits` (message text keeps only letters) | `punctuation_codes_and_names_keep_their_digits` | `Message::style("2step")` must be `2STEP` (and `house 2` → `HOUSE 2`). |
| `m-stem-rfind` (extension at the first dot) | `file_names_and_messages_are_cleaned_the_right_way` | `/m/song.v2.mod` must give `SONGV2`; with `find` it would be `SONG`. |
| `m-lead-space` (leading space kept) | `file_names_and_messages_are_cleaned_the_right_way` | `Message::style("  house")` must be `HOUSE`, with no leading space. |
| `m-cyan` (Cyan → `(0,0,255)`) | `the_colours_are_full_brightness_rgb` | Cyan must be `(0, 255, 255)`. |
| `m-green` (Green → `(0,255,255)`) | `the_colours_are_full_brightness_rgb` | Green must be `(0, 255, 0)`. |
| `m-set-wpm` (`set_wpm` drops the new timing) | `the_sender_speed_stop_and_default_speed` | After `set_wpm(20)`: `wpm()` must say 20 and a dit must last 1200/20 = 60 ms (on at 59, off at 60). |
| `m-stop` (`stop` keeps the current element) | `the_sender_speed_stop_and_default_speed` | After `stop`: not busy, no message, and the light off and white at the next tick — the bug leaves it busy with the element running. |
| `m-wpm-default` (`WPM_DEFAULT` 12 → 15) | `the_sender_speed_stop_and_default_speed` | The test writes the number 12 (not the constant): `Settings::new().morse_wpm == 12` and a file without `morse` gives 12. |
| `c-crlf` (CR not skipped as white space) | `the_settings_file_reads_windows_line_ends_exponents_and_control_chars` | The same document with `\r\n` must parse to the same `Settings`; without CR in the white-space set it errors. |
| `c-exp-plus` (no `+` in an exponent) | `the_settings_file_reads_windows_line_ends_exponents_and_control_chars` | `1e+2` and `2.5E+3` must come through as numbers; the bug makes the reader error on the `+`. |
| `c-ctrl-write` (writer does not escape U+001F) | `the_settings_file_reads_windows_line_ends_exponents_and_control_chars` | A ssid containing `\u{1}` and `\u{1f}` must be written and read back unchanged; the bug writes the raw 0x1F, which the reader then rejects. |
| `c-ctrl-read` (reader accepts U+001F) | `the_settings_file_reads_windows_line_ends_exponents_and_control_chars` | A raw 0x1F (and 0x01) inside a string must be a `ControlChar` error; the bug would parse it. |

### 3. `dev/task-check.sh 026` (whole output)

```
ok: 1 files changed, all listed: crates/synth-core/tests/kill_config_ui.rs
ok: 10 new tests: a_gap_of_exactly_300_ms_is_a_double, a_held_second_press_reports_the_first_short_at_400_ms, a_press_of_exactly_400_ms_gives_nothing, a_short_is_never_lost_when_ticks_are_rare, file_names_and_messages_are_cleaned_the_right_way, is_pressed_is_the_debounced_level, punctuation_codes_and_names_keep_their_digits, the_colours_are_full_brightness_rgb, the_sender_speed_stop_and_default_speed, the_settings_file_reads_windows_line_ends_exponents_and_control_chars
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/026-config-ui.tsv 2>&1 | tail -1` => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

### 4. Tests still failing

None (all 10 pass on the real code; the mutation run killed every one of the 20 bugs).

### 5. Board checks

None (PC-only task).

### 6. Decisions and anything unsure

- The two helpers I needed from private test modules (`run` for the button, `events` for the JSON reader) were
  copied into the test file, as the task allows ("you may copy one into your file").
- Two of my first test versions failed on the real code before the fix, both my own arithmetic/string mistakes:
  the held-second-press timeline released the second press between 400 and 600 ms (a range that gives nothing),
  and a raw-string literal made `\x1f` four literal characters instead of the control byte 0x1F. Re-derived the
  times on paper and used a plain byte string.
- The 10-test count is what `dev/task-check.sh` expects (`new-tests: 10`), so several bugs are covered by one
  shared test (the table above shows the pairing).

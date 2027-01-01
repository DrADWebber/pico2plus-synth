# Task 032b: drum grid editor, the screen — done

## 1. What changed

- `crates/synth-core/src/ui/drumgrid.rs` only, exactly as the task lists:
  1. the four `use` lines at the top replaced with the given block (adds `Write`, `heapless::String`,
     the `text` colours and `TextScreen`, `char_of`, `STEP_TICKS`, `StepDiv`);
  2. the given `HEADER_ROW`/`BEAT_ROW`/`FIRST_ROLE_ROW`/`DETAIL_ROW`/`STEP_COL`/`GREY` consts and the
     `Status` struct directly after `pub const OFFSET_STEP: i16 = 4;`;
  3. the given second `impl Grid` block (`draw`) and the `cut`, `steps_per_beat`, `div_name` helpers
     directly before `#[cfg(test)]`;
  4. at the end of `mod tests`: the given helpers (`row_text`, `DMX`, `drawn`) and the 6 tests.
- This report.

## 2. Tests added, and that they fail without the feature

6 tests, each with `// REQ: DRM-5` on the line above `#[test]`, exactly as named in the task:
`header_and_beat_rows`, `role_rows_show_steps_cursor_and_marks`, `detail_line_for_hits_rests_and_ties`,
`pages_and_beats_follow_length_and_division`, `colours_and_grey_rows`,
`draw_never_panics_and_brackets_the_cursor`.

The proof that the tests catch the bugs is the task's 20-bug mutation suite:
`dev/mutate.sh dev/mutations/032b-grid-screen.tsv` → `== mutations: 20 killed, 0 survived, 0 invalid,
0 timeout` (see the task check output below; it runs the same suite again).

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib ui::drumgrid` → `test result: ok. 20 passed; 0 failed`
(task 032's 14 + these 6).

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- All four given code blocks are byte-for-byte as in the task (verified by diff after
  `cargo fmt --all`, which changed nothing in them), and task 032's 14 tests are untouched
  (verified by comparing the test region byte-for-byte with the pre-change file).
- Test 2's "row 7 ` clap` and row 22 ` perc` … followed by 16 dots like kick2's row": asserted by
  building the string from the kick2 row's 16 dots (the name prefix plus the kick2 row from its
  first dot on).
- Test 5 uses `screen.colours.iter().enumerate().take(23).skip(2)` (and `take(29).skip(23)` for the
  blank rows) as the task says clippy wants.
- Test 6's `Status` leaves `number`/`count` unspecified in the task; I used 7 and 9 (any values
  work — the test only checks the brackets and the printable-header-cell invariant).

## Task check output

```
ok: 1 files changed, all listed: crates/synth-core/src/ui/drumgrid.rs
ok: 6 new tests: colours_and_grey_rows, detail_line_for_hits_rests_and_ties, draw_never_panics_and_brackets_the_cursor, header_and_beat_rows, pages_and_beats_follow_length_and_division, role_rows_show_steps_cursor_and_marks
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib ui::drumgrid 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 20 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/032b-grid-screen.tsv 2>&1 | tail -1` => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

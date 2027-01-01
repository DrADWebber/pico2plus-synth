# Task 032: drum grid editor, state and keys — done

## 1. What changed

- `crates/synth-core/src/ui/drumgrid.rs`: created with the task's given code verbatim
  (`Action`, `Undo` ring, `Grid`, the key handler and the edit helpers), then `#[cfg(test)] mod tests`
  with the task's given helpers (`HOUSE`, `grid_of`, `ch`, `go`, `at`, the three `Mods`) and the 14 tests.
- `crates/synth-core/src/ui/mod.rs`: the line `pub mod drumgrid;` directly before `pub mod font;`.
- This report.

## 2. Tests added, and that they fail without the feature

14 tests, each with `// REQ: DRM-5` on the line above `#[test]`, exactly as listed in the task:
`toggle_accent_and_soft_set_exact_steps`, `velocity_keys_and_probability_cycle`, `ratchet_and_offset`,
`delete_and_clear_row`, `cursor_clamps_rows_and_wraps_steps`, `tab_pages_through_long_patterns`,
`length_steps_to_accepted_lengths_and_keeps_steps`, `undo_puts_back_each_kind_of_edit`,
`undo_keeps_sixteen_levels`, `undo_drops_whole_old_edits_when_records_run_out`,
`mute_and_solo_set_track_mutes`, `transport_and_pattern_keys_are_actions`,
`twelve_tracks_then_a_hit_is_refused`, `no_key_panics_anywhere`.

The task's proof mechanism is the 25-bug mutation suite of the given code: every bug must be killed by
these tests. `dev/mutate.sh dev/mutations/032-grid.tsv` → `== mutations: 25 killed, 0 survived, 0 invalid,
0 timeout` (see the task check output below; it runs the same suite again).

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib ui::drumgrid` → `test result: ok. 14 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- The given code block (the 520 lines of editor code) is byte-for-byte as in the task, verified by diff
  after `cargo fmt --all`. The given test-helper block is byte-for-byte except the three `const PLAIN/
  SHIFT/CTRL` lines: with this tree's rustfmt (`max_width = 120`, edition 2024, verified with a minimal
  repro) those lines do not survive on one line — rustfmt always expands the struct literal, so I kept
  rustfmt's multi-line form. No mutation anchor touches those lines, and the expanded form is what
  `cargo fmt --check` (which `task-check.sh` runs) requires.
- In test 3, "32 × `,`: −127": from −5 the 32nd press already lands on the clamped −127 and returns
  `None`, so that loop does not assert `Some(Edited)` per press (the 64 `.` presses all do change and are
  asserted per press). Same for test 7's "100 × `+`" / "100 × `-`" loops: 64 and 1 are reached after 21 and
  37 presses, the rest return `None`.
- First mutation run: `grid-clear-row-all` was `invalid (find text found 5 times, not once)` because my
  tests used the anchor's exact text `for i in 0..MAX_STEPS {`; I rewrote my test loops (slice iterators,
  no clippy warnings) so the anchor is unique. Second run: 25 killed, 0 invalid.
- Two clippy warnings in my test code on the first `check.sh --quick` (`byte_char_slices`,
  `needless_range_loop`); fixed as clippy suggested, no test values changed.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/ui/drumgrid.rs, crates/synth-core/src/ui/mod.rs
ok: 14 new tests: cursor_clamps_rows_and_wraps_steps, delete_and_clear_row, length_steps_to_accepted_lengths_and_keeps_steps, mute_and_solo_set_track_mutes, no_key_panics_anywhere, ratchet_and_offset, tab_pages_through_long_patterns, toggle_accent_and_soft_set_exact_steps, transport_and_pattern_keys_are_actions, twelve_tracks_then_a_hit_is_refused, undo_drops_whole_old_edits_when_records_run_out, undo_keeps_sixteen_levels, undo_puts_back_each_kind_of_edit, velocity_keys_and_probability_cycle
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib ui::drumgrid 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 14 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/032-grid.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

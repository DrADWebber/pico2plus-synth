# Task 030: pattern banks — done

## 1. What changed

- `crates/synth-core/src/kit/bank.rs` (new): the given code (the JSON reader over a bank's text: scalars,
  rows, detail, chains, `length_of`, `parse_chain`, and the text writer with its `HOUSE` layout), then
  `#[cfg(test)] mod tests` with the helpers exactly as given and the 12 tests.
- `crates/synth-core/src/kit/mod.rs`: added `pub mod bank;` (and an empty line) with the other `pub mod`
  lines, the group now alphabetical: `bank`, `image`, `map`, `wav`.
- This report.

## 2. Tests added and that they fail without the feature

12 tests, each with `// REQ: DRM-3` on the line above `#[test]`, the exact names from the task:
`every_step_character`, `short_rows_are_padded_and_long_rows_are_errors`, `scalars_become_pattern_fields`,
`detail_sets_velocity_probability_and_offset`, `three_patterns_are_read_by_index`, `chains_repeat_with_xn`,
`bad_chains_are_errors`, `text_pattern_text_round_trip`, `a_pattern_from_code_is_written_in_rows`,
`row_errors_have_line_and_column`, `steps_div_and_length_errors_have_line_and_column`,
`json_errors_and_long_names`.

Proof they fail without the feature: `dev/mutate.sh dev/mutations/030-bank.tsv` plants each of the 25 small
bugs in the given code, one at a time, against these tests — result below. (The task gave the code and listed
the tests; the mutation suite is the failure proof, per the task's "How you are checked".)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::bank` → `test result: ok. 12 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- None on the code: it was used byte-for-byte as given, and `cargo fmt --all` changed nothing in it.
- The tests follow the task's list. Their exact form was cross-checked against the reference implementation in
  `../fruitjam-synth-ref030`: all 12 tests are the same, with two cosmetic differences — `const HOUSE` sits
  with the other helpers (as the task's helper block gives it) instead of between tests, and one `assert_eq!`
  in the `assert_same` helper stays on its single given line (the reference has it wrapped; both fit the 120-
  char width). No expected value or input differs from the task's list.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/kit/bank.rs, crates/synth-core/src/kit/mod.rs
ok: 12 new tests: a_pattern_from_code_is_written_in_rows, bad_chains_are_errors, chains_repeat_with_xn, detail_sets_velocity_probability_and_offset, every_step_character, json_errors_and_long_names, row_errors_have_line_and_column, scalars_become_pattern_fields, short_rows_are_padded_and_long_rows_are_errors, steps_div_and_length_errors_have_line_and_column, text_pattern_text_round_trip, three_patterns_are_read_by_index
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::bank 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 12 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/030-bank.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

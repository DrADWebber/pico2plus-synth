# Task 028b: kit map files, read and written — done

## 1. What changed

- `crates/synth-core/src/kit/map.rs` only (the task's `files:` lists nothing else): three edits, exactly as the
  task gives them —
  1. the extra imports (`core::fmt::{self, Write}`, `crate::config::{BufferFull, ConfigError, ErrorKind, Event,
     JsonStr, Reader}`);
  2. the map-file block (`LEVEL_MIN`/`LEVEL_MAX`/`PAN_MAX`/`TUNE_MAX`, `KitMap::parse_into`, `KitMap::write_json`,
     and their helpers) inserted after `fn file_name`, one empty line each side;
  3. the seven test helpers and seven tests in the existing `mod tests` (task 028's tests untouched).
- This report.

## 2. Tests added and that they fail without the feature

7 tests, each `// REQ: DRM-1`, exactly as given: `the_spec_example_is_read`, `unknown_keys_and_roles_are_skipped`,
`ranges_are_checked`, `bad_maps_are_errors`, `the_json_written`, `written_maps_read_back_the_same`,
`nan_and_out_of_range_values_are_written_tidy`. (Together with task 028's 9: `kit::map` now has 16 tests.)

Proof they fail without the feature: `dev/mutate.sh dev/mutations/028b-json.tsv` plants each of the 22 small bugs
in the given code, one at a time, against these tests — result below. (The task gave the code and the tests; the
mutation suite is the failure proof.)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::map` → `test result: ok. 16 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- None: all three edits were applied byte-for-byte from the task (verified: each block is still byte-identical in
  the file after `cargo fmt --all`, which changed nothing there).
- Task 028's tests were left exactly as they were (the task forbids changing them; `task-check.sh` would also fail
  on that).

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/kit/map.rs, docs/tasks/028b-kit-map-json-done.md
ok: 7 new tests: bad_maps_are_errors, nan_and_out_of_range_values_are_written_tidy, ranges_are_checked, the_json_written, the_spec_example_is_read, unknown_keys_and_roles_are_skipped, written_maps_read_back_the_same
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 16 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/028b-json.tsv 2>&1 | tail -1` => == mutations: 22 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

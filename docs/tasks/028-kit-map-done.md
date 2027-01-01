# Task 028: drum kits mapped by file name — done

## 1. What changed

- `crates/synth-core/src/kit/map.rs` (new): the given `KitMap` and name mapping (`map_by_name`: tokens, machine
  words, number, keyword table, folder fallback, ordering and placing, the caps), plus the test module exactly as
  given in the task (9 tests).
- `crates/synth-core/src/kit/mod.rs`: added `pub mod map;` (and an empty line) directly above the roles doc, with
  `pub mod wav;` already there from task 027.
- This report.

## 2. Tests added and that they fail without the feature

The 9 tests the task gives (all `// REQ: DRM-1`): `names_split_into_tokens`, `the_keyword_table_first_match_wins`,
`the_oberheim_dmx_folder`, `the_linndrum_folder_with_subfolders`, `the_drumulator_folder`,
`machine_names_first_then_the_lowest_number`, `numbered_toms_and_congas_spread_from_high`,
`the_folder_counts_when_the_name_does_not`, `files_and_lists_are_capped`.

Proof they fail without the feature: `dev/mutate.sh dev/mutations/028-map.tsv` plants each of the 25 small bugs in
the given code, one at a time, against these tests — result below. (The task gave both the code and the tests; the
mutation suite is the failure proof, per the task's "How you are checked".)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::map` → `test result: ok. 9 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- The code and the tests were copied byte-for-byte from the task (verified by diff: after `cargo fmt --all` the
  given code part is unchanged; fmt only wrapped the tests' long lines, as the task anticipates).
- `pub mod map;` placed directly above the roles doc as the task says, next to task 027's `pub mod wav;`.
- Otherwise no decisions: nothing in the task needed interpretation beyond following it literally.

## Task check output

```
ok: 3 files changed, all listed: crates/synth-core/src/kit/map.rs, crates/synth-core/src/kit/mod.rs, docs/tasks/028-kit-map-done.md
ok: 9 new tests: files_and_lists_are_capped, machine_names_first_then_the_lowest_number, names_split_into_tokens, numbered_toms_and_congas_spread_from_high, the_drumulator_folder, the_folder_counts_when_the_name_does_not, the_keyword_table_first_match_wins, the_linndrum_folder_with_subfolders, the_oberheim_dmx_folder
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 9 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/028-map.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

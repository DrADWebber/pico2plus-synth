# Task 031: two mapping-rule fixes in `kit/map.rs` — done

## 1. What changed

- `crates/synth-core/src/kit/map.rs` only (the task's `files:` lists nothing else): the eight replacements
  exactly as given —
  1. `RULES` sized 24 → 25;
  2. the new `agogo` → `perc` rule directly before the cowbell rule, whose words become
     `cowbell cowbel cow bell cb`;
  3. the last (perc) rule's word list on one line without `agogo`;
  4. the `VARIANTS` const and the `variant` field of `Cand`;
  5. `classify_file`'s signature `(u8, bool, bool, u32)` and its doc;
  6. the `variant` computation after the machine's words are removed, and the returned tuple;
  7. the destructuring and `Cand` push in `map_by_name`;
  8. the sort key `(to, generic, variant, number, file)`.

  Then the four tests at the end of the test module, after the last existing test. No existing test was
  touched, not even its formatting.
- This report.

## 2. Tests added, and that they fail without the feature

4 tests, each with `// REQ: DRM-1` on the line above `#[test]`, exactly as given:
`agogo_is_perc_and_bells_are_cowbells`, `the_alesis_hr16_folder`, `the_tr606_folder_plain_before_od`,
`variants_sort_after_plain_names`.

Proof they fail without the feature — done **before** the code changes, as the task asks: the four tests were
added to the unchanged code and `cargo test -q -p synth-core --lib kit::map` was run; all four new tests failed,
the 16 old ones passed:

```
kit::map::tests::the_alesis_hr16_folder --- FAILED
kit::map::tests::agogo_is_perc_and_bells_are_cowbells --- FAILED
kit::map::tests::variants_sort_after_plain_names --- FAILED
kit::map::tests::the_tr606_folder_plain_before_od --- FAILED
test result: FAILED. 16 passed; 4 failed; 0 ignored; 0 measured; 787 filtered out; finished in 0.02s
```

After the eight replacements all 20 pass. (The 15-bug mutation suite of the changed lines is killed as well —
see below.)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::map` → `test result: ok. 20 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- None: every replacement and every test is byte-for-byte as given in the task (verified by diff against the
  task's blocks after `cargo fmt --all`, which changed nothing in these parts), and the existing 16 tests are
  byte-identical to before.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/kit/map.rs, docs/tasks/031-kit-map-rules-done.md
ok: 4 new tests: agogo_is_perc_and_bells_are_cowbells, the_alesis_hr16_folder, the_tr606_folder_plain_before_od, variants_sort_after_plain_names
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 20 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/031-map-rules.tsv 2>&1 | tail -1` => == mutations: 15 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

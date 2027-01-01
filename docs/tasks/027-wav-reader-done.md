# Task 027: streaming WAV reader — done

## 1. What changed

- `crates/synth-core/src/kit/wav.rs` (new): the given streaming WAV reader (PCM 8/16/24, float 32, mono/stereo,
  extensible, feeds of any size, sticky errors, no heap), plus the `#[cfg(test)] mod tests` with the 12 tests the
  task lists.
- `crates/synth-core/src/kit/mod.rs`: added `pub mod wav;` after the module doc, before the roles docs (the task's
  only other file).
- This report.

## 2. Tests added and that they fail without the feature

12 tests, each with `// REQ: DRM-1` on the line above `#[test]`, the exact names from the task:
`pcm16_mono_is_read_as_is`, `eight_and_24_bit_samples`, `float_is_clipped`, `stereo_is_summed_at_minus_3_db`,
`extensible_pcm_and_float`, `other_chunks_are_skipped_and_padded`, `unsupported_formats_are_errors`,
`not_a_wav_and_missing_fmt`, `cut_files_are_truncated`, `data_sizes_zero_and_unknown`,
`every_split_gives_the_same_samples`, `a_full_out_stops_at_the_samples`.

Proof they fail without the feature: `dev/mutate.sh dev/mutations/027-wav.tsv` planted each of the 25 small bugs
in the given code, one at a time, against these tests — **all 25 killed, 0 survived** (the last line of
`dev/check.sh --quick` and of the task check below). In other words, every behaviour the code claims is pinned by
a test. (This task gave the code; the mutation suite is the failure proof, per the task's "How you are checked".)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::wav` → `test result: ok. 12 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- One compile fix in a test the task lists: `for k in 0..=52` needed the task's own suffix, `0..=52_usize`
  (the loop variable's type is otherwise ambiguous). Nothing else differs from the task's text.
- Otherwise no decisions: the code was used byte-for-byte as given (the mutation script anchors on its exact
  lines), and every expected value came from the task's test list.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/kit/mod.rs, crates/synth-core/src/kit/wav.rs
ok: 12 new tests: a_full_out_stops_at_the_samples, cut_files_are_truncated, data_sizes_zero_and_unknown, eight_and_24_bit_samples, every_split_gives_the_same_samples, extensible_pcm_and_float, float_is_clipped, not_a_wav_and_missing_fmt, other_chunks_are_skipped_and_padded, pcm16_mono_is_read_as_is, stereo_is_summed_at_minus_3_db, unsupported_formats_are_errors
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::wav 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 12 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/027-wav.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

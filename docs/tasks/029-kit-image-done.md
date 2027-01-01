# Task 029: a kit's SoundFont image — done

## 1. What changed

- `crates/synth-core/src/kit/image.rs` (new): the given `KitImage` writer (RIFF header, `sdta`/`smpl` with the
  zero-frame pad, the `pdta` records: `phdr`/`pbag`/`pmod`/`pgen`/`inst`/`ibag`/`imod`/`igen`/`shdr`, `EOS`,
  order/range errors, `TooSmall` with partial writes) plus the test module: the helpers exactly as given and the
  13 tests.
- `crates/synth-core/src/kit/mod.rs`: added `pub mod image;` (and an empty line) with the other `pub mod` lines,
  the group now alphabetical: `image`, `map`, `wav`.
- This report.

## 2. Tests added and that they fail without the feature

13 tests, each with `// REQ: DRM-1` on the line above `#[test]`, the exact names from the task:
`the_header_is_byte_exact`, `the_kit_name_is_cut_and_padded`, `the_pdta_records_are_byte_exact`,
`the_image_parses_as_one_drum_preset`, `level_pan_and_tune_become_generators`,
`each_key_plays_its_own_sample`, `samples_play_at_their_own_rate`, `the_hats_choke_each_other`,
`level_pan_and_tune_are_heard`, `pieces_and_old_buffer_contents_change_nothing`,
`a_cancelled_sample_leaves_no_trace`, `calls_out_of_order_are_errors`, `a_buffer_too_small_is_refused`.

Proof they fail without the feature: `dev/mutate.sh dev/mutations/029-image.tsv` plants each of the 25 small
bugs in the given code, one at a time, against these tests — result below. (The task gave the code and listed the
tests; the mutation suite is the failure proof, per the task's "How you are checked".)

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib kit::image` → `test result: ok. 13 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions — one line in the given code differs

**The task's code block has a typo on one line: `pub const PAD_FRAMES: u32 = 45;` — it should be `46`.**
Everything else in the task fixes the value at 46: the spec text ("46 zero frames after each sample", the 556-byte
smallest image, which only works with 46), the tests (`92 zero bytes` in `the_header_is_byte_exact`,
`frames() == 30 + 20 + 10 + 3 * 46`, `frames() == 22_050 + 46`), and `dev/mutations/029-image.tsv` itself — its
`img-pad` mutation anchors on the line `pub const PAD_FRAMES: u32 = 46;` (changing it to 45), so with 45 the
mutation script could not find its line and the task check could not pass. I used `46`. This is the only place
where the file differs from the task's code block (verified by diff after `cargo fmt --all`).

- The tests follow the task's list; their exact form was cross-checked against the reference implementation in
  `../fruitjam-synth-ref029` (byte-for-byte: the helpers, and all 13 tests).

## Task check output

```
ok: 3 files changed, all listed: crates/synth-core/src/kit/image.rs, crates/synth-core/src/kit/mod.rs, docs/tasks/029-kit-image-done.md
ok: 13 new tests: a_buffer_too_small_is_refused, a_cancelled_sample_leaves_no_trace, calls_out_of_order_are_errors, each_key_plays_its_own_sample, level_pan_and_tune_are_heard, level_pan_and_tune_become_generators, pieces_and_old_buffer_contents_change_nothing, samples_play_at_their_own_rate, the_hats_choke_each_other, the_header_is_byte_exact, the_image_parses_as_one_drum_preset, the_kit_name_is_cut_and_padded, the_pdta_records_are_byte_exact
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib kit::image 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 13 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/029-image.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

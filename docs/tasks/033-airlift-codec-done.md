# Task 033: AirLift (nina-fw) SPI frames and reply parser — done

## 1. What changed

- `crates/synth-core/src/net/airlift.rs`: created with the task's given code verbatim
  (`START_CMD`/`END_CMD`/`ERR_CMD`/`REPLY_FLAG`/`MAX_FRAME`/`MAX_PARAMS`/`MAX_SKIP`, `LenWidth`,
  `write_request`, `ReplyError`, the `ReplyParser` state machine, `parse`), then
  `#[cfg(test)] mod tests` with the task's given helpers (`request`, `feed_parts`, `SCAN`) and the 12 tests.
- `crates/synth-core/src/net/mod.rs`: the line `pub mod airlift;` directly before `pub mod didl;`.
- This report.

## 2. Tests added, and that they fail without the feature

12 tests, each with `// REQ: NET-1` on the line above `#[test]`, with the task's exact names:
`requests_without_params`, `requests_with_byte_lengths`, `requests_with_word_lengths`,
`requests_are_padded_to_four_bytes`, `requests_that_dont_fit`, `a_reply_with_byte_lengths`,
`replies_with_word_lengths_and_none`, `every_split_gives_the_same_reply`,
`params_appear_when_complete`, `leading_bytes_are_skipped`, `refused_replies`,
`too_many_params_or_bytes`.

Expected bytes are written as numbers (`0xE0`, …), never with the constants, as the task requires.

The proof that the tests catch the bugs is the task's 25-bug mutation suite:
`dev/mutate.sh dev/mutations/033-airlift.tsv` → `== mutations: 25 killed, 0 survived, 0 invalid, 0 timeout`
(see the task check output below; it runs the same suite again).

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib net::airlift` → `test result: ok. 12 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- The given code block is byte-for-byte as in the task (verified by diff after `cargo fmt --all`,
  which changed nothing in it).
- The given test-helper block has a duplicated `use super::*;` line (task lines 352 and 354), which
  `cargo clippy` rejects (warnings are errors: unused import). I kept only one `use super::*;`;
  the rest of the helper block is exactly as given.
- In `too_many_params_or_bytes` I first wrote `let mut bytes = bytes;`, which clippy rejects
  (`redundant_locals`); the first binding is already mutable, so I removed the rebinding. The
  test's bytes and assertions are unchanged.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/net/airlift.rs, crates/synth-core/src/net/mod.rs
ok: 12 new tests: a_reply_with_byte_lengths, every_split_gives_the_same_reply, leading_bytes_are_skipped, params_appear_when_complete, refused_replies, replies_with_word_lengths_and_none, requests_are_padded_to_four_bytes, requests_that_dont_fit, requests_with_byte_lengths, requests_with_word_lengths, requests_without_params, too_many_params_or_bytes
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net::airlift 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 12 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/033-airlift.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

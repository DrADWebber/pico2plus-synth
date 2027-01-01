# Task 033b: AirLift (nina-fw) commands for the Wi-Fi driver — done

## 1. What changed

- `crates/synth-core/src/net/airlift_cmd.rs`: created with the task's given code verbatim
  (the command constants, status/socket constants, `MAX_SSID`/`MAX_PASSPHRASE`/`MAX_READ`, `Mode`,
  the `Request` enum with `cmd`/`reply_width`/`write`, and the `reply_*` helpers), then
  `#[cfg(test)] mod tests` with the task's given helpers (`frame`, `reply`) and the 11 tests.
- `crates/synth-core/src/net/mod.rs`: the line `pub mod airlift_cmd;` directly after `pub mod airlift;`.
- This report.

## 2. Tests added, and that they fail without the feature

11 tests, each with `// REQ: NET-1` on the line above `#[test]`, with the task's exact names:
`frames_without_params`, `join_and_resolve_frames`, `join_refuses_long_names`, `socket_frames`,
`connect_frames`, `data_frames`, `listen_udp_frames`, `number_replies`, `ok_replies`,
`address_replies`, `scan_and_read_replies`.

Every expected frame and reply is written byte by byte as numbers (`0xE0`, …), never with the
constants, as the task requires.

The proof that the tests catch the bugs is the task's 25-bug mutation suite:
`dev/mutate.sh dev/mutations/033b-airlift-cmd.tsv` → `== mutations: 25 killed, 0 survived, 0 invalid,
0 timeout` (see the task check output below; it runs the same suite again).

## 3. `dev/check.sh --quick`

Last line: `== quick checks passed`.

## 4. Tests still failing

None. `cargo test -q -p synth-core --lib net::airlift_cmd` → `test result: ok. 11 passed; 0 failed`.

## 5. Board checks

None: host-only task (no firmware, no board).

## 6. Uncertainties / decisions

- The given code block is byte-for-byte as in the task (verified by diff after `cargo fmt --all`,
  which changed nothing in it); the given test-helper block is kept as given.
- In `ok_replies` the five reply byte-arrays have different lengths (6, 4, 6, 7, 8), so they cannot
  sit in one array as-is; I wrote each as `&[…][..]` (a slice) so the loop runs over
  `(&[u8], Option<bool>)` pairs. The bytes are exactly as the task lists.

## Task check output

```
ok: 2 files changed, all listed: crates/synth-core/src/net/airlift_cmd.rs, crates/synth-core/src/net/mod.rs
ok: 11 new tests: address_replies, connect_frames, data_frames, frames_without_params, join_and_resolve_frames, join_refuses_long_names, listen_udp_frames, number_replies, ok_replies, scan_and_read_replies, socket_frames
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net::airlift_cmd 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 11 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/033b-airlift-cmd.tsv 2>&1 | tail -1` => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

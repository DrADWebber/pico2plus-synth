# Task 021 done: HTTP response and SSDP parsers for network audio

Done in the doer's copy (`pico2plus-synth-019`), sequential after tasks 019 and 020
(their files are in this task's start snapshot).

## 1. What changed

- `crates/synth-core/src/net/mod.rs` — created: the task's whole file (`Writer`, `strip_cr`, `trim`, `split_header`, `parse_u32`, `pub mod http; pub mod ssdp;`), verbatim.
- `crates/synth-core/src/net/http.rs` — created: the task's `parse_url`, `write_get`, `resolve`, `Head`, `Response` (streaming `feed`/`finish`), `parse_status`, `parse_chunk_size`, verbatim, plus the 17 tests (task's helpers verbatim).
- `crates/synth-core/src/net/ssdp.rs` — created: the task's `write_msearch`, `parse_reply` and constants, verbatim, plus the 4 tests.
- `crates/synth-core/src/lib.rs` — `pub mod net;` after `pub mod multi;`.
- No PLAN.md ticks (the task says not to: M8.23's HTTP bullet also wants the streaming into the MP3 window).

## 2. Tests added

21 new tests, all `// REQ: NET-1`: 17 in `http.rs` (`urls_are_split_into_host_port_and_path`,
`the_get_request_is_exact`, `status_and_headers_are_read`, `status_lines_accepted_and_refused`,
`a_chunked_body_is_decoded`, `every_split_gives_the_same_body`, `chunk_sizes_in_hex`,
`a_chunk_must_end_with_its_line_end`, `chunked_wins_over_content_length`,
`empty_and_bodyless_responses_are_done_after_the_head`, `bytes_after_the_end_are_left_unconsumed`,
`a_closed_connection_is_complete_or_truncated`, `bare_lf_line_ends_and_folded_lines`,
`lines_longer_than_max_line_are_an_error`, `content_length_must_be_one_number`,
`redirects_carry_their_location`, `locations_resolve_against_the_request`) and 4 in `ssdp.rs`
(`the_m_search_is_exact`, `a_reply_gives_location_st_and_usn`, `other_datagrams_are_refused`,
`fields_have_a_size_limit_and_printable_bytes`).

Seen to fail without the feature: with the chunked branch of `end_of_head` disabled
(`else if h.chunked {` → `else if false {`, file restored byte-identical afterwards), 7 of the
tests failed (the chunked ones). With the code in place all 21 pass:
`test result: ok. 21 passed; 0 failed`.

All 20 planted bugs caught: `== mutations: 20 killed, 0 survived, 0 invalid, 0 timeout`.

## 3. Checks

- `dev/check.sh --quick` last line: `== quick checks passed`.
- `dev/task-check.sh 021` last line: `== task check passed`. Its whole output:

```
ok: 4 files changed, all listed: crates/synth-core/src/lib.rs, crates/synth-core/src/net/http.rs, crates/synth-core/src/net/mod.rs, crates/synth-core/src/net/ssdp.rs
ok: 21 new tests: a_chunk_must_end_with_its_line_end, a_chunked_body_is_decoded, a_closed_connection_is_complete_or_truncated, a_reply_gives_location_st_and_usn, bare_lf_line_ends_and_folded_lines, bytes_after_the_end_are_left_unconsumed, chunk_sizes_in_hex, chunked_wins_over_content_length, content_length_must_be_one_number, empty_and_bodyless_responses_are_done_after_the_head, every_split_gives_the_same_body, fields_have_a_size_limit_and_printable_bytes, lines_longer_than_max_line_are_an_error, locations_resolve_against_the_request, other_datagrams_are_refused, redirects_carry_their_location, status_and_headers_are_read, status_lines_accepted_and_refused, the_get_request_is_exact, the_m_search_is_exact, urls_are_split_into_host_port_and_path
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net:: 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 21 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/021-http.tsv 2>&1 | tail -1` => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

## 4. Tests still failing

None.

## 5. Board checks (rule 12)

None: host-side only (the firmware's `Net` driver, sockets, DNS and the redirect-following loop are
later steps of M8.23).

## 6. Uncertainties and decisions

- The given parser code and the task's test values are used as given; the first compile run failed
  only on my own test code: Rust array literals of byte strings of different lengths need a type
  ascription (`let bad: [&[u8]; 8] = […]`), and clippy rejected `&[&head[..], b"NEXT"]`
  (`redundant_slicing`) — rewritten as `let mut all = head.to_vec(); all.extend_from_slice(b"NEXT");`.
  No test value or input changed.
- `the_m_search_is_exact` builds the MX 0 / MX 9 expectations by replacing the `MX: 2` bytes of the
  task's exact 127-byte string (the task says "MX 0 gives `MX: 1`, MX 9 gives `MX: 5` (with any ST)");
  the base string is the task's exact one.

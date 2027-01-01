## Task 025 done: DIDL-Lite reader for browsing UPnP media servers  (PLAN M8.23, REQ NET-1)

In a copy of the tree (after tasks 018, 023 and 024, in the same copy).

### 1. What changed

- `crates/synth-core/src/net/didl.rs` — created: the given streaming `Reader` (one `Entry` per
  `<container>`/`<item>`: id, parent, title, class, child count, the chosen `res` with URL/MIME/duration and
  playability, entity decoding, sizes, `TagTooLong`/`Truncated`), then `parse_duration`, and the
  `#[cfg(test)] mod tests` with the task's helpers and the 10 tests.
- `crates/synth-core/src/net/mod.rs` — added `pub mod didl;` directly before `pub mod http;`.

### 2. Tests

10 tests, all `// REQ: NET-1`, with the exact names from the task: `a_minidlna_page_gives_its_entries`,
`one_entry_per_feed` (PAGE is 1342 bytes; 425/616/287/14 per entry), `every_split_gives_the_same_entries` (every
split point 0..=1342, plus one byte per call), `entities_are_decoded`, `the_mp3_res_is_chosen` (ordering rules and
the 12 playable/not-playable `protocolInfo` cases), `durations_in_milliseconds`, `prefixes_quotes_order_and_self_closing`,
`unknown_elements_comments_and_declarations_are_skipped`, `long_fields_are_cut_or_refused` (title/class/URL/MIME
boundaries and the 129-byte id/parentID skip), `errors_and_unfinished_input` (TagTooLong boundary, comments,
Truncated cases).

They were seen to fail without the feature's code: `dev/mutate.sh dev/mutations/025-didl.tsv` puts each of 28
small bugs into the given code one at a time and runs the tests — **all 28 are killed** (`== mutations: 28 killed,
0 survived, 0 invalid, 0 timeout`), so every change the bugs make is noticed.

### 3. `dev/task-check.sh 025` (whole output)

```
ok: 2 files changed, all listed: crates/synth-core/src/net/didl.rs, crates/synth-core/src/net/mod.rs
ok: 10 new tests: a_minidlna_page_gives_its_entries, durations_in_milliseconds, entities_are_decoded, errors_and_unfinished_input, every_split_gives_the_same_entries, long_fields_are_cut_or_refused, one_entry_per_feed, prefixes_quotes_order_and_self_closing, the_mp3_res_is_chosen, unknown_elements_comments_and_declarations_are_skipped
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net::didl 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 10 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/025-didl.tsv 2>&1 | tail -1` => == mutations: 28 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

### 4. Tests still failing

None.

### 5. Board checks

None (PC-only task).

### 6. Decisions and anything unsure

- The given code, the helpers and the `PAGE` constant were used exactly as in the task (the mutation script finds
  lines by their exact text).
- Fixes in my tests only (nothing in the given code was changed): `read_all` takes `&[u8]` (the last loop passed
  `text.as_bytes()`); clippy's `useless_format` (one `format!("{flac}")` became `flac`) and `type_complexity`
  (a local `type Outcome = (usize, Option<DidlError>, Result<(), DidlError>)` for the 11-case loop).

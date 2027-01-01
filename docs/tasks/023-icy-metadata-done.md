## Task 023 done: ICY metadata in internet radio streams  (PLAN M8.23, REQ NET-1)

In a copy of the tree (after task 018's changes, in the same copy).

### 1. What changed

- `crates/synth-core/src/net/icy.rs` — created: the given `IcyDemux` and `parse_title` (streaming ICY demuxer,
  no heap), then the `#[cfg(test)] mod tests` with the task's helpers and the 12 tests.
- `crates/synth-core/src/net/mod.rs` — added `pub mod icy;` after `pub mod http;`.

### 2. Tests

12 tests, all `// REQ: NET-1`: `no_metaint_passes_every_byte`, `audio_and_metadata_are_separated`,
`every_split_gives_the_same_audio_and_title` (every split point 0..=104 × `out_len` 1/5/64, plus one byte per
call), `an_empty_block_changes_nothing`, `the_title_is_read_from_the_block`, `quotes_inside_the_title`,
`a_title_without_its_semicolon`, `latin1_and_control_bytes`, `long_titles_are_cut_at_a_character`,
`title_changed_only_when_it_changes`, `long_blocks_are_skipped_past_what_is_kept` (4080-byte block, and a title
starting after byte 512), `a_full_out_stops_the_audio`.

They were seen to fail without the feature's code: `dev/mutate.sh dev/mutations/023-icy.tsv` puts each of 24
small bugs into the given code one at a time and runs the tests — **all 24 are killed** (`== mutations: 24 killed,
0 survived, 0 invalid, 0 timeout`), so every change the bugs make is noticed.

### 3. `dev/task-check.sh 023` (whole output)

```
ok: 2 files changed, all listed: crates/synth-core/src/net/icy.rs, crates/synth-core/src/net/mod.rs
ok: 12 new tests: a_full_out_stops_the_audio, a_title_without_its_semicolon, an_empty_block_changes_nothing, audio_and_metadata_are_separated, every_split_gives_the_same_audio_and_title, latin1_and_control_bytes, long_blocks_are_skipped_past_what_is_kept, long_titles_are_cut_at_a_character, no_metaint_passes_every_byte, quotes_inside_the_title, the_title_is_read_from_the_block, title_changed_only_when_it_changes
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net::icy 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 12 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/023-icy.tsv 2>&1 | tail -1` => == mutations: 24 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

### 4. Tests still failing

None.

### 5. Board checks

None (PC-only task).

### 6. Decisions and anything unsure

- The test helpers and the given code were used exactly as in the task (the mutation script finds lines by their
  exact text).
- One compile fix in my tests only: the `check` closure in `title_changed_only_when_it_changes` needs to be
  `mut` (it mutates the demuxer it closes over); nothing in the given code was changed.

## Task 024 done: UPnP media servers — description, Browse request, response  (PLAN M8.23, REQ NET-1)

In a copy of the tree (after tasks 018 and 023, in the same copy).

### 1. What changed

- `crates/synth-core/src/net/upnp.rs` — created: the given `parse_description` (device name and the
  ContentDirectory control URL, URLBase/location resolution), `write_browse` (the SOAP POST, exact bytes),
  and the `BrowseReader` (streaming `Result` text with one level of unescaping, the counts, SOAP faults),
  then the `#[cfg(test)] mod tests` with the task's helpers and the 16 tests.
- `crates/synth-core/src/net/mod.rs` — added `pub mod upnp;` after `pub mod ssdp;`.

### 2. Tests

16 tests, all `// REQ: NET-1`, with the exact names from the task: `a_description_gives_name_and_control_url`,
`the_first_content_directory_in_any_device_wins`, `control_urls_resolve_against_url_base_or_location` (the 9-row
table, the bad URL/scheme/location cases, and the `MAX_URL` length boundary), `namespaces_whitespace_comments_and_entities`,
`missing_services_and_bad_xml_are_errors`, `long_names_are_cut_at_a_character`, `the_browse_request_is_exact`,
`object_ids_are_escaped_and_the_length_counts_the_body`, `a_browse_response_gives_its_result_and_counts`,
`every_split_gives_the_same_result` (every split point × out sizes `MIN_OUT`/1000, plus one byte per call),
`entities_are_decoded_once`, `cdata_is_copied_as_it_is`, `a_fault_gives_its_error_code`,
`bad_counts_and_raw_tags_in_result_are_errors`, `missing_parts_truncation_and_bytes_after_the_end`,
`a_failing_feed_reports_no_progress`.

They were seen to fail without the feature's code: `dev/mutate.sh dev/mutations/024-upnp.tsv` puts each of 26
small bugs into the given code one at a time and runs the tests — **all 26 are killed** (`== mutations: 26 killed,
0 survived, 0 invalid, 0 timeout`), so every change the bugs make is noticed.

### 3. `dev/task-check.sh 024` (whole output)

```
ok: 2 files changed, all listed: crates/synth-core/src/net/mod.rs, crates/synth-core/src/net/upnp.rs
ok: 16 new tests: a_browse_response_gives_its_result_and_counts, a_description_gives_name_and_control_url, a_failing_feed_reports_no_progress, a_fault_gives_its_error_code, bad_counts_and_raw_tags_in_result_are_errors, cdata_is_copied_as_it_is, control_urls_resolve_against_url_base_or_location, entities_are_decoded_once, every_split_gives_the_same_result, long_names_are_cut_at_a_character, missing_parts_truncation_and_bytes_after_the_end, missing_services_and_bad_xml_are_errors, namespaces_whitespace_comments_and_entities, object_ids_are_escaped_and_the_length_counts_the_body, the_browse_request_is_exact, the_first_content_directory_in_any_device_wins
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib net::upnp 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 16 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/024-upnp.tsv 2>&1 | tail -1` => == mutations: 26 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

### 4. Tests still failing

None.

### 5. Board checks

None (PC-only task).

### 6. Decisions and anything unsure

- The given code and the helpers were used exactly as in the task (the mutation script finds lines by their
  exact text).
- Compile fixes in my tests only (nothing in the given code was changed): `\u{…}` is not allowed in byte
  strings (test 11 builds the expectation as a `std::string::String`), and `&str + &str` needs `format!`
  (tests 7 and 10).
- In test 8 "split at the first `\r\n\r\n`": the head is the part **before** the blank line and the body the
  part **after** it (`req.find` points at the blank line's start), so the head ends with
  `\r\nContent-Length: {body.len()}\r\nConnection: close` with `body.len()` 489 = 452 + 29 + 9 − 1.

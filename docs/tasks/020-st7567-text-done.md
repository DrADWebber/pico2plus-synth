# Task 020 done: ST7567 framebuffer and 21 × 8 text

Done in the doer's copy (`pico2plus-synth-019`), sequential after task 019 (its start
snapshot includes 019's files).

## 1. What changed

- `crates/synth-core/src/ui/font5x7.rs` — created: the Adafruit "classic" 5 × 7 font (`FONT5X7`, 475 bytes), copied exactly from the task (extracted from the task file, not retyped).
- `crates/synth-core/src/ui/lcd.rs` — created: the task's `Lcd` (page-layout framebuffer, `set_pixel`, `pixel`, `put_char`, `put`, `draw_text`), `INIT` and `page_commands`, plus the 9 tests. **One character differs from the task's code block — see §6.**
- `crates/synth-core/src/ui/mod.rs` — `pub mod font5x7;` after `pub mod font;`, `pub mod lcd;` after `pub mod keys;`.
- `THIRD_PARTY.md` — the one row after `font8x8_basic`, exactly as given.
- No PLAN.md ticks (the task says not to tick: M10.4's item includes the firmware driver).

## 2. Tests added

9 new tests in `lcd.rs`, all `// REQ: BRD-1`:

`the_font_is_copied_exactly`, `a_pixel_is_a_bit_of_its_page_column_byte`,
`pixels_outside_the_screen_are_ignored`, `a_letter_in_the_first_cell`,
`the_last_cell_and_the_margins`, `other_bytes_draw_a_question_mark`,
`text_is_cut_at_the_grid`, `a_window_of_the_text_screen`,
`init_and_page_commands_are_pimoronis`.

Seen to fail without the feature: with the bit order in `set_pixel` inverted
(`let bit = 1u8 << (y % 8);` → `let bit = 0x80u8 >> (y % 8);`, file restored byte-identical
afterwards), `a_pixel_is_a_bit_of_its_page_column_byte` failed. With the code in place all 9 pass:
`test result: ok. 9 passed; 0 failed`.

All 17 planted bugs caught: `== mutations: 17 killed, 0 survived, 0 invalid, 0 timeout`.

## 3. Checks

- `dev/check.sh --quick` last line: `== quick checks passed`.
- `dev/task-check.sh 020` last line: `== task check passed`. Its whole output:

```
ok: 4 files changed, all listed: THIRD_PARTY.md, crates/synth-core/src/ui/font5x7.rs, crates/synth-core/src/ui/lcd.rs, crates/synth-core/src/ui/mod.rs
ok: 9 new tests: a_letter_in_the_first_cell, a_pixel_is_a_bit_of_its_page_column_byte, a_window_of_the_text_screen, init_and_page_commands_are_pimoronis, other_bytes_draw_a_question_mark, pixels_outside_the_screen_are_ignored, text_is_cut_at_the_grid, the_font_is_copied_exactly, the_last_cell_and_the_margins
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `cargo test -q -p synth-core --lib ui::lcd 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 9 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/020-lcd.tsv 2>&1 | tail -1` => == mutations: 17 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

## 4. Tests still failing

None.

## 5. Board checks (rule 12)

None: host-side only (the SPI driver is the later firmware part of M10.4).

## 6. A typo in the task's code block (decided, reported per AGENTS.md)

The task's `glyph` code block reads:

```rust
let c = if (0x20..=0x7F).contains(&c) { c } else { b'?' };
```

but the correct character is **`0x7E`** (that is what I used). With `0x7F` the code panics:
`glyph(0x7F)` computes index `(0x7F - 0x20) * 5 = 475` in a 475-byte table, and the task's own
test 6 requires `glyph(0x7F)` to be the `?` glyph (and `put_char(0, 0, 0xFF)` to succeed), so the
tests as specified cannot pass on the code as printed. Three independent places say `0x7E`:
- the same function's doc comment in the task ("bytes outside 0x20..=0x7E draw as `?`");
- the layout section ("The other 7 bits outside 0x20..=0x7E draw `?`");
- `dev/mutations/020-lcd.tsv` line `lcd-glyph-range`, whose *good* text is `…0x20..=0x7E…` and whose
  planted bug is exactly the `0x7F` printed in the task;
- and the task writer's verified reference in `out/reference/020/`.

Everything else in `lcd.rs` and `font5x7.rs` is the task's code verbatim.

## Task 026: Kill the survivors: button gestures, Morse status, the settings file  (PLAN M10.3; REQ UI-12, UI-13, CFG-1)

### Goal
The screenless-control modules `ui/gesture.rs` (short, long and double presses), `ui/morse.rs` (status in Morse on
an LED) and `config.rs` (the `/synth.json` reader) have good tests, but 20 small bugs planted in them go unnoticed:
every existing test still passes. Write the tests that catch them. This task has no code to copy: you work out each
test from the rules below, and a script decides whether it works. You don't change the modules or any existing test:
you only add a new test file.

### Before you start (the person handing over does this)
In the doer's own copy of the tree: `dev/check.sh --quick | tail -1` passes, then `dev/task-start.sh 026`.

### Read first
- SPEC §15.5 (buttons), §15.6 (Morse status), §15.7 (settings file). Only these.
- `crates/synth-core/src/ui/gesture.rs`, `ui/morse.rs`, `config.rs`: the public items listed below and the doc
  comments above them. Their `mod tests` at the end show how they are used (you can't call those helpers: they are
  private, but you may copy one into your file).

### How you are checked
`dev/mutations/026-config-ui.tsv` lists 20 small bugs. Each line is `id  file  find  replace  filter`: the bug
replaces the text `find` with `replace` (`\n` means a line break). `dev/mutate.sh` puts each bug in, runs your test
file, and puts the code back. Today every one **survives**. Your tests must catch (kill) every one, and still pass on
the real code.

Run it as often as you like (it takes 15–30 minutes: the tree is on a network share; start it in the background):
`dev/mutate.sh dev/mutations/026-config-ui.tsv 2>&1 | grep -v baseline | tail -22`. A line `SURVIVED` names a bug
still unnoticed: read its line in the `.tsv` to see what it changes, find the rule below that it breaks, and write a
test whose expected value is what the **rule** says, so the bug makes it fail. Your own test file alone runs in
seconds: `cargo test -q -p synth-core --test kill_config_ui 2>&1 | tail -5`.

### Files (change only these; `dev/task-check.sh` fails on any other)
- Create `crates/synth-core/tests/kill_config_ui.rs` (an integration test file: it sees only `pub` items, which is
  all you need; no `mod` line anywhere is needed).
- Your report: `docs/tasks/026-kill-config-ui-done.md`.
- Never edit `gesture.rs`, `morse.rs`, `config.rs`, the `.tsv`, or an existing test.

Start the file with:
```rust
//! Task 026: tests that catch the bugs of dev/mutations/026-config-ui.tsv (SPEC §15.5, §15.6, §15.7).

use synth_core::config::{ErrorKind, Settings, Wifi};
use synth_core::ui::gesture::{Detector, Gesture, SAMPLE_MS};
use synth_core::ui::morse::{Colour, Message, Sender, code, file_short_name, short_name};
```
(Remove any import you don't use: clippy fails on unused imports.) `std` and `Vec` are fine in this file: it is a
test.

### The public API you need
```rust
// ui/gesture.rs
Detector::new(has_double: bool) -> Detector    // one button; has_double: it has a double meaning
Detector::tick(&mut self, pressed: bool, now_ms: u32) -> Option<Gesture>   // one sample of the raw level
Detector::is_pressed(&self) -> bool
pub enum Gesture { Short, Long, Double }
pub const SAMPLE_MS: u32 = 5;   // the firmware ticks every 5 ms (any rate works)
// ui/morse.rs
pub fn code(c: char) -> Option<&'static str>            // ".-" for 'A'
pub fn short_name(name: &str) -> heapless::String<12>   // .as_str()
pub fn file_short_name(path: &str) -> heapless::String<12>
Message::style(name) / Message::name(name) / Message::file(path) / Message::error(word) -> Message  // .text.as_str()
Colour::{White, Blue, Green, Cyan, Red}.rgb() -> (u8, u8, u8)
Sender::new(wpm) / set_wpm(wpm) / wpm() / send(message, now_ms) / stop() / is_busy() / message() -> Option<&Message>
Sender::tick(now_ms) -> Light   // Light { pub on: bool, pub colour: Colour }
// config.rs
Settings::new() / Settings::parse(bytes: &[u8]) -> Result<Settings, ConfigError>   // ConfigError { pub kind, line, column }
Settings { pub wifi: Option<Wifi>, pub start, pub radio, pub morse_wpm: u8 }
Wifi { pub ssid: heapless::String<32>, pub password: heapless::String<64> }   // Wifi::default()
Settings::write_json(&self, out: &mut [u8]) -> Result<usize, BufferFull>       // the document, n bytes
pub enum ErrorKind { .., ControlChar, .. }
```
Driving a button: copy the `run` helper from `gesture.rs`'s tests (it ticks every `SAMPLE_MS` over runs of
`(pressed, ms)` and returns each gesture with its time), or call `tick` yourself with chosen times.

### The rules (what the code must do)

**Button gestures (SPEC §15.5 and the doc comment at the top of gesture.rs).** A raw level counts once it has been
steady for 20 ms (debounce). All times below are between *debounced* changes; since both the press and the release
are delayed by the same 20 ms, they are also the times between the raw changes.
1. **Short**: released *before* 400 ms. A press of 400 ms or more and less than 600 ms gives nothing at all. (A press
   of exactly 400 ms is not short.)
2. **Double**: two shorts with **at most 300 ms** from the first release to the second press (a gap of exactly
   300 ms is still a double; 305 ms is two shorts).
3. If the second press of a possible double is held past 400 ms, **the first press is reported as a short at the
   moment the second press reaches 400 ms**, and the second press goes on as a fresh press: it fires long when it
   has been held 600 ms from *its own* start.
4. **A short is never lost**, even if the button is ticked rarely: if a second press arrives after the 300 ms gap
   and no tick came in between to report the first short, the first short is reported when that press is seen.
   (Example, raw levels with `has_double`: ticks at 0 released, 10 and 30 pressed, 100 and 120 released,
   130 pressed again, and then no tick until 600, still pressed: the first short is reported at the tick at 600.)
5. `is_pressed()` is the **debounced** level: it turns true only once the press has been steady for 20 ms, and stays
   true through a bounce shorter than that.

**Morse (SPEC §15.6 and the doc comments in morse.rs).**
6. `code` gives the **ITU** codes, punctuation too: `.` is `.-.-.-`, `,` is `--..--`, `@` is `.--.-.`.
7. Names (fonts, files, stations) keep **letters and digits**: `short_name` drops everything else, upper case, at
   most 12. Message text keeps letters, digits and single spaces (`Message::style("2step")` is `2STEP`).
8. A file's name is the last path part **without its extension**: only the part after the *last* dot is the
   extension (`/m/song.v2.mod` → `SONGV2`).
9. Message text has single spaces **between** words, none at the start or the end (`"  house"` → `HOUSE`).
10. The colours are full-brightness RGB: white `(255, 255, 255)`, blue `(0, 0, 255)`, green `(0, 255, 0)`,
    cyan `(0, 255, 255)`, red `(255, 0, 0)`.
11. `Sender::set_wpm` changes the speed (from the next element on): `wpm()` says the new one, and a dit then lasts
    `1200 / wpm` ms (60 ms at 20 wpm).
12. `Sender::stop` stops at once: not busy, no message, the light off (and white, the idle colour) at the next tick.
13. The speed out of the box is **12 wpm** (SPEC §15.6): `Settings::new()` and a file without `morse` give 12. Write
    the number 12 in the test, not the constant `WPM_DEFAULT` (a bug in the constant moves both).

**Settings file (SPEC §15.7 and the doc comment of config.rs).**
14. White space between tokens is JSON's: space, tab, **CR** and LF. A file saved with Windows line ends (`\r\n`)
    reads the same as with `\n`.
15. Numbers follow JSON's grammar: an exponent may have a sign, **`+` or `-`** (`1e+2`, `2.5E+3` are numbers).
16. A raw control character (below U+0020, **including U+001F**) inside a string is an error `ControlChar`; and
    `write_json` escapes every such character, so a settings value containing them (e.g. an SSID with `\u{1}` and
    `\u{1f}`) is written and read back unchanged.

### Rules for the tests
- Each test has `// REQ: UI-12` (gestures), `// REQ: UI-13` (Morse) or `// REQ: CFG-1` (settings) on the line above
  `#[test]` (rule 13: `// REQ: UI-13, CFG-1`), and a name that says the rule (`a_gap_of_exactly_300_ms_is_a_double`,
  not `test2`). One test may cover several bugs.
- Exact values: these rules are exact (times in ms, strings, colours). Assert with `assert_eq!` and print what you
  got in an `assert!`.
- Fixed loops and fixed lists of times, never `while` waiting for something a bug could stop.
- Three attempts per failing test, then stop and report (AGENTS.md "How to work", 4). If a test fails on the real
  code, your reading of the rule is wrong, not the code: re-read the rule and work the times out on paper.

### Not part of this
Changing the modules, the existing tests or the `.tsv`. Tests for other bugs.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 026` prints `== task check passed` (it runs the mutations: start it in
the background). Put its whole output in your report, and for each of the 20 bugs: which test kills it and why.
Don't tick anything in PLAN.md.

<!-- task-check
files: crates/synth-core/tests/kill_config_ui.rs
new-tests: 10
expect: dev/mutate.sh dev/mutations/026-config-ui.tsv 2>&1 | tail -1 => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

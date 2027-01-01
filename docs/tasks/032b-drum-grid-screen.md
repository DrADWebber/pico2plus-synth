## Task 032b: drum grid editor, the screen  (PLAN M8.32, REQ DRM-5)

### Goal
`Grid::draw` for the drum machine's grid editor (SPEC §16.9): the whole 80 × 30 `TextScreen` from the grid's state
(task 032) and a `Status` from the firmware: a header row, a row of beat numbers, one row per role with the cursor in
brackets, and the detail line at the bottom. **All the code is given below; your work is the tests**, and a script
plants 20 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
Task 032 is done and checked in this copy (`crates/synth-core/src/ui/drumgrid.rs` exists with its 14 tests). Then
`dev/task-start.sh 032b`.

### Read first
- SPEC §16.9 "Grid editor" (`grep -n '^### 16.9' docs/SPEC.md`): the screen drawing (this task's layout differs a
  little: see below).
- `crates/synth-core/src/ui/text.rs` lines 1–110: `TextScreen` (`cells`, `colours`, `put`, `row_is_blank`), the
  colours `NORMAL`, `TITLE`, `STATUS`.
- `crates/synth-core/src/ui/drumgrid.rs` (yours from task 032): the `Grid`, and the test helpers at the start of
  `mod tests` (`HOUSE`, `grid_of`, `ch`, `go`).
- In `crates/synth-core/src/kit/bank.rs`: `char_of` (the character a step is drawn as).

### Files
- Change: `crates/synth-core/src/ui/drumgrid.rs` only (the code below, and your tests at the end of `mod tests`).
- Your report: `docs/tasks/032b-drum-grid-screen-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), the 14 tests of task 032 (not one
  character), and never `dev/mutations/032b-grid-screen.tsv`.

### The layout (decided for this task)
SPEC's drawing is 87 columns wide; the screen has 80. So the header drops "Drum machine - ", and the columns are:

| Row | Contents |
|---|---|
| 0 (`TITLE`) | col 1: the kit name (first 22 bytes); col 24: the pattern's name (first 16 bytes), then ` (number/count)`; col 51: `{bpm:>3} BPM  swing {swing}%  ` and `> playing` or `  stopped`. |
| 1 | The beat numbers: over each shown step, its beat's number on the beat's first step, else `.`; nothing past the length. A beat is `beat_steps` sixteenths (4), so 4 steps of `"16"`, 2 of `"8"`, 8 of `"32"`, 6 of `"16t"`. |
| 2–22 | One per role in `Role::ALL` order: col 0 `S` (soloed) or `M` (muted), col 1 the role's name, then step `page·16 + c` at column `10 + 4·c` as `char_of` draws it (`.` for a role without a track), nothing past the length. The cursor's step has `[` and `]` on each side. The row is `GREY` when the kit lacks the role (`status.missing` bit `Role::index()`), else `NORMAL`. |
| 23–28 | Blank. |
| 29 (`STATUS`) | ` step {n} {role}: ` then `vel {v}  prob {p}%  ratchet {r}  offset {o}` for a hit, `rest` or `tie` (a rest with `TIE`) otherwise; col 61: `steps {len:<2}  /{div}` (div `8`, `16`, `32`, `16t`). |

For `HOUSE` (task 032's constant) with the cursor on hat_c step 16 and the status of `DMX` below, rows 0–4, 8 and 29:

```
 Oberheim DMX           House 1 (3/32)             124 BPM  swing 54%  > playing
          1   .   .   .   2   .   .   .   3   .   .   .   4   .   .   .
 kick     X   .   .   .   x   .   .   .   x   .   .   .   x   .   .   o
 kick2    .   .   .   .   .   .   .   .   .   .   .   .   .   .   .   .
 snare    .   .   .   .   x   .   .   .   .   .   .   .   x   .   .   .
 hat_c    x   .   x   .   x   .   x   .   x   .   x   .   x   .   x  [3]
 step 16 hat_c: vel 100  prob 100%  ratchet 3  offset 0      steps 16  /16
```

### The code (use it as given: `dev/mutations/032b-grid-screen.tsv` finds its lines by their exact text)

1. Replace the `use` lines at the top of `drumgrid.rs` (the four lines from `use super::keys::{Key, Mods};` to
   `use crate::seq::pattern::{…};`) with:

```rust
use core::fmt::Write as _;

use heapless::String;

use super::keys::{Key, Mods};
use super::text::{COLS, NORMAL, ROWS, RowColour, STATUS, TITLE, TextScreen};
use crate::kit::bank::{DRUM_PART, GATE, LOUD, PatternInfo, SOFT, char_of, length_of};
use crate::kit::{ROLES, Role};
use crate::seq::clock::STEP_TICKS;
use crate::seq::pattern::{ACCENT, MAX_STEPS, MAX_TRACKS, Pattern, RATCHET_MASK, Step, StepDiv};
```

2. Directly after the line `pub const OFFSET_STEP: i16 = 4;` add:

```rust
/// Screen rows: the header, the beat numbers, the first role, and the detail line.
pub const HEADER_ROW: usize = 0;
pub const BEAT_ROW: usize = 1;
pub const FIRST_ROLE_ROW: usize = 2;
pub const DETAIL_ROW: usize = ROWS - 1;
/// Column of the first step's character; each step takes 4 columns.
pub const STEP_COL: usize = 10;
/// The colour of a role the kit lacks.
pub const GREY: RowColour = RowColour { fg: 0x49, bg: 0x02 };

/// What the header shows, from the firmware.
#[derive(Clone, Copy, Debug)]
pub struct Status<'a> {
    pub kit: &'a str,
    /// The pattern's number in the bank (1-based) and the bank's pattern count.
    pub number: u16,
    pub count: u16,
    pub bpm: u16,
    pub swing: u8,
    pub playing: bool,
    /// Bit `Role::index()`: the kit has no sample for this role (its row is grey).
    pub missing: u32,
}
```

3. Directly before the line `#[cfg(test)]` add (a second `impl Grid` block, and three helpers):

```rust
impl Grid {
    /// Draws the whole screen (SPEC §16.9): header, beat numbers, 21 role rows, the detail line at the bottom.
    pub fn draw(&self, screen: &mut TextScreen, status: &Status) {
        screen.clear();
        let mut line: String<COLS> = String::new();

        // Header: kit (≤ 22 bytes) at 1, pattern name (≤ 16) and number at 24, transport at 51.
        screen.set_colour(HEADER_ROW, TITLE);
        screen.put(HEADER_ROW, 1, cut(status.kit.as_bytes(), 22));
        let n = screen.put(HEADER_ROW, 24, cut(self.info.name.as_bytes(), 16));
        let _ = write!(line, " ({}/{})", status.number, status.count);
        screen.put(HEADER_ROW, 24 + n, line.as_bytes());
        line.clear();
        let state = if status.playing { "> playing" } else { "  stopped" };
        let _ = write!(line, "{:>3} BPM  swing {}%  {}", status.bpm, status.swing, state);
        screen.put(HEADER_ROW, 51, line.as_bytes());

        // Beat numbers: the beat's number on its first step, `.` on the others, nothing past the length.
        let len = self.len();
        let first = self.page() * PAGE;
        let per_beat = steps_per_beat(self.pattern.beat_steps, self.info.div);
        for c in 0..PAGE {
            let i = first + c;
            if i >= len {
                break;
            }
            line.clear();
            if i.is_multiple_of(per_beat) {
                let _ = write!(line, "{}", i / per_beat + 1);
            } else {
                let _ = line.push('.');
            }
            screen.put(BEAT_ROW, STEP_COL + 4 * c, line.as_bytes());
        }

        // Role rows: `M`/`S` at 0, the name at 1, a step's character at 10 + 4·c, the cursor in brackets.
        for (r, &role) in Role::ALL.iter().enumerate() {
            let row = FIRST_ROLE_ROW + r;
            if status.missing & (1 << role.index()) != 0 {
                screen.set_colour(row, GREY);
            } else {
                screen.set_colour(row, NORMAL);
            }
            if self.soloed(role) {
                screen.put(row, 0, b"S");
            } else if self.muted(role) {
                screen.put(row, 0, b"M");
            }
            screen.put(row, 1, role.name().as_bytes());
            for c in 0..PAGE {
                let i = first + c;
                if i >= len {
                    break;
                }
                let (ch, ..) = char_of(&self.step_at(role, i));
                screen.put(row, STEP_COL + 4 * c, &[ch as u8]);
            }
            if r == self.row {
                let col = STEP_COL + 4 * (self.step - first);
                screen.put(row, col - 1, b"[");
                screen.put(row, col + 1, b"]");
            }
        }

        // Detail line: the cursor's step, then the length and division at 61.
        screen.set_colour(DETAIL_ROW, STATUS);
        let role = self.role();
        let s = self.step_at(role, self.step);
        line.clear();
        let _ = write!(line, " step {} {}: ", self.step + 1, role.name());
        if s.is_rest() {
            let _ = line.push_str(if char_of(&s).0 == '-' { "tie" } else { "rest" });
        } else {
            let _ = write!(
                line,
                "vel {}  prob {}%  ratchet {}  offset {}",
                s.velocity,
                s.prob,
                s.ratchet(),
                s.offset
            );
        }
        screen.put(DETAIL_ROW, 0, line.as_bytes());
        line.clear();
        let _ = write!(line, "steps {:<2}  /{}", len, div_name(self.info.div));
        screen.put(DETAIL_ROW, 61, line.as_bytes());
    }
}

/// The first `n` bytes.
fn cut(b: &[u8], n: usize) -> &[u8] {
    b.get(..n).unwrap_or(b)
}

/// Steps in one beat (`beat_steps` sixteenths) for the division, at least 1.
fn steps_per_beat(beat_steps: u8, div: StepDiv) -> usize {
    let ticks = u32::from(beat_steps.max(1)) * STEP_TICKS;
    (ticks / div.ticks()).max(1) as usize
}

fn div_name(d: StepDiv) -> &'static str {
    match d {
        StepDiv::Eighth => "8",
        StepDiv::Sixteenth => "16",
        StepDiv::ThirtySecond => "32",
        StepDiv::SixteenthTriplet => "16t",
    }
}
```

### Tests to add
At the end of `mod tests` (after task 032's tests), add these helpers:

```rust
    /// A screen row as text, spaces at the end cut.
    fn row_text(screen: &TextScreen, row: usize) -> std::string::String {
        let s: std::string::String = screen.cells[row].iter().map(|&c| char::from(c)).collect();
        s.trim_end().into()
    }

    const DMX: Status = Status {
        kit: "Oberheim DMX",
        number: 3,
        count: 32,
        bpm: 124,
        swing: 54,
        playing: true,
        missing: 0,
    };

    /// Draws on a screen that has something left over in row 23.
    fn drawn(g: &Grid, status: &Status) -> TextScreen {
        let mut screen = TextScreen::new();
        screen.put(23, 0, b"left over");
        g.draw(&mut screen, status);
        screen
    }
```

and these tests, each with `// REQ: DRM-5` on the line above its `#[test]`. Compare whole rows with `row_text`
(copy the strings from here exactly; count spaces with the column table if one fails).

1. `header_and_beat_rows`: `grid_of(HOUSE)` drawn with `DMX`: row 0 and row 1 are the first two lines of the
   example above. Then `grid_of(r#"{"name": "A pattern with a very long name", "rows": {"kick": "x"}}"#)` drawn with
   `Status { kit: "Analog 808-style with a long name", number: 12, count: 345, bpm: 90, swing: 75, playing: false,
   missing: 0 }`: row 0 ==
   `" Analog 808-style with  A pattern with a (12/345)   90 BPM  swing 75%    stopped"`, and its length is `COLS`.
2. `role_rows_show_steps_cursor_and_marks`: `grid_of(HOUSE)`, `go(6, 15)`, drawn with `DMX`: rows 2, 3, 4 and 8 as
   in the example; row 7 ` clap` and row 22 ` perc` (name at col 1) followed by 16 dots like kick2's row; row 10 ==
   `" hat_o    .   .   x   .   .   .   x   .   .   .   x   .   .   .   x   ."`; row 23 blank (`row_is_blank`). Then
   `go(0, 0)`, `m`; `go(2, 0)`, `s`, `m`; `go(0, 0)`; draw: row 2 ==
   `"Mkick    [X]  .   .   .   x   .   .   .   x   .   .   .   x   .   .   o"`, the first 11 characters of row 4
   `"Ssnare    ."` (solo shows over mute), the first 12 of row 8 `" hat_c    x "`.
3. `detail_line_for_hits_rests_and_ties`: `grid_of(HOUSE)`, `go(6, 15)`: row 29 is the example's last line.
   `go(0, 1)`: `" step 2 kick: rest                                           steps 16  /16"`. Set track 0 step 1 to
   `Step { flags: TIE, ..Step::REST }`: row 29 starts `" step 2 kick: tie"`, row 2 starts `" kick     X  [-]"`.
   `go(0, 0)`, set track 0 step 0 to `Step { velocity: 42, prob: 25, offset: -12, flags: 1, ..Step::note(36, 100, 2)
   }`: row 29 == `" step 1 kick: vel 42  prob 25%  ratchet 2  offset -12        steps 16  /16"`, row 2 starts
   `" kick    [2]"`. Then `grid_of(r#"{"steps": 8, "div": "8", "rows": {"conga_hi": "x"}}"#)`, `go(14, 0)`: row 29 ==
   `" step 1 conga_hi: vel 100  prob 100%  ratchet 1  offset 0    steps 8   /8"`, row 16 ==
   `" conga_hi[x]  .   .   .   .   .   .   ."`.
4. `pages_and_beats_follow_length_and_division`: `grid_of(r#"{"steps": 40, "rows": {"kick": "x"}}"#)`, `go(0, 33)`:
   row 1 == `"          9   .   .   .   10  .   .   ."`, row 2 == `" kick     .  [.]  .   .   .   .   .   ."`, row 3 ==
   `" kick2    .   .   .   .   .   .   .   ."`. `go(0, 16)`: row 1 ==
   `"          5   .   .   .   6   .   .   .   7   .   .   .   8   .   .   ."`. Row 1 of three more patterns (each
   with `"rows": {"kick": "x"}`): `"steps": 12, "div": "8"` →
   `"          1   .   2   .   3   .   4   .   5   .   6   ."`; `"steps": 12, "div": "16t"` →
   `"          1   .   .   .   .   .   2   .   .   .   .   ."`; `"steps": 16, "div": "32"` →
   `"          1   .   .   .   .   .   .   .   2   .   .   .   .   .   .   ."`.
5. `colours_and_grey_rows`: `grid_of(HOUSE)` drawn with `Status { missing: (1 << Role::Kick2.index()) | (1 <<
   Role::Perc.index()), ..DMX }`: `colours[0]` `TITLE`, `colours[1]` `NORMAL`, `colours[29]` `STATUS`; rows 2..23:
   `GREY` for rows 3 and 22, `NORMAL` for the others; rows 23..29 blank and `NORMAL`. (Clippy wants
   `screen.colours.iter().enumerate().take(23).skip(2)` rather than `for r in 2..23` with `colours[r]`.)
6. `draw_never_panics_and_brackets_the_cursor`: `grid_of(r#"{"steps": 64, "rows": {"kick": "x"}}"#)`, a `Status`
   with `kit: "Ünïcödé kit name that goes on and on and on and on and on"`, `number`, `count`, `bpm` `u16::MAX`,
   `swing: u8::MAX`, `playing: true`, `missing: u32::MAX`. For `len in (1..=64).rev()`: for every row 0..21 and
   step 0..len: `go(r, s)`, draw, and assert the cells at columns `STEP_COL + 4·(s % PAGE) ∓ 1` of row
   `FIRST_ROLE_ROW + r` are `b'['` and `b']'`; after each `len`, `go(0, 0)` and press `-`. At the end `info().steps`
   is 1 and every cell of row 0 is in `0x20..0x7F`.

### How you are checked
`dev/mutations/032b-grid-screen.tsv` lists 20 small bugs in the code of this task. `dev/mutate.sh` puts each one in,
runs the `ui::drumgrid` tests, and puts the code back. With the tests above written correctly, **every one is
killed**: `dev/mutate.sh dev/mutations/032b-grid-screen.tsv 2>&1 | tail -30`. A line `SURVIVED` names a bug your
tests miss: read that line of the `.tsv`, find which numbered test above should notice it, and compare your test
with the list. If a test fails on the given code, your expected string differs from the list: re-read the item.
Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
Showing the playing step, live row keys, the `a` sample picker, the firmware's drawing and key feeding. Don't tick
anything in PLAN.md (the sequencer's double buffer and the firmware are still to do).

### Done when
`cargo fmt --all`, then `dev/task-check.sh 032b` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/ui/drumgrid.rs
new-tests: 6
tests: header_and_beat_rows role_rows_show_steps_cursor_and_marks detail_line_for_hits_rests_and_ties pages_and_beats_follow_length_and_division colours_and_grey_rows draw_never_panics_and_brackets_the_cursor
expect: cargo test -q -p synth-core --lib ui::drumgrid 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 20 passed; 0 failed
expect: dev/mutate.sh dev/mutations/032b-grid-screen.tsv 2>&1 | tail -1 => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

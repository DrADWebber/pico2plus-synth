// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The grid editor and the Pads mode on a 21 × 8 text grid (the GFX Pack's LCD; SPEC §16.9 / §16.13 "On a small
//! display", PLAN M10.3): the same state as the 80 × 30 screens, laid out in the screen's top-left corner, so the
//! LCD's driver keeps drawing that corner. Nothing is written outside it; a text longer than its room ends in `~`.
//!
//! Grid editor:
//!
//! | Row | What |
//! |---|---|
//! | 0 | the pattern's name, its number `n/m` at the right (`TITLE`) |
//! | 1 | the page `p/q` (patterns longer than 16 steps) in columns 0–4; the beat numbers' last digit over the steps |
//! | 2–5 | four instrument rows, the four holding the cursor's: `M`/`S` in column 0, a four-letter name, the page's 16 steps in columns 5–20 (one cell each), the cursor's step inverse |
//! | 6 | the cursor's step: the role's full name, the step's number, then `v` velocity, `p` probability (under 100 %), `r` ratchet (over 1), `o` offset (not 0), or `rest`/`tie` (`STATUS`); the editor's note instead (`WARN`) while it is shown |
//! | 7 | tempo, swing, `play`/`stop`, `REC` while recording (`STATUS`) |
//!
//! Pads mode: row 0 `Pads`, the kit and at the right the tempo and `play`/`stop` (`TITLE`); rows 1–7 the 21 keys,
//! three to a row in [`Role::ALL`] order, each `>` (the last hit) or `-` (no sample in the kit), the key, the
//! four-letter name.

use core::fmt::Write as _;

use heapless::String;

use super::{FIRST_ROLE_ROW, Grid, PAD_KEYS, Status, char_of};
use crate::kit::{ROLES, Role};
use crate::ui::menu::small::{SMALL_COLS, put_fit};
use crate::ui::text::{NORMAL, STATUS, TITLE, TextScreen, WARN};

/// Instrument rows shown at once (rows 2–5).
pub const SMALL_ROLE_ROWS: usize = 4;
/// The column of the first step (one cell per step, 16 to a page).
pub const SMALL_STEP_COL: usize = 5;
/// The cursor's step and the tempo rows.
pub const SMALL_DETAIL_ROW: usize = 6;
pub const SMALL_STATUS_ROW: usize = 7;
/// A Pads entry's width (mark, key, four letters, a space): three to a row.
const PAD_W: usize = 7;

type Line = String<64>;

/// A role in at most four cells, each different (the full names are on the detail row and the 80 × 30 screens).
pub fn short_role(role: Role) -> &'static str {
    match role {
        Role::Kick => "kick",
        Role::Kick2 => "kik2",
        Role::Snare => "snar",
        Role::Snare2 => "snr2",
        Role::Rim => "rim",
        Role::Clap => "clap",
        Role::HatC => "hatC",
        Role::HatP => "hatP",
        Role::HatO => "hatO",
        Role::Crash => "crsh",
        Role::Ride => "ride",
        Role::TomLo => "tomL",
        Role::TomMid => "tomM",
        Role::TomHi => "tomH",
        Role::CongaHi => "cngH",
        Role::CongaLo => "cngL",
        Role::Cowbell => "cowb",
        Role::Clave => "clav",
        Role::Shaker => "shkr",
        Role::Tamb => "tamb",
        Role::Perc => "perc",
    }
}

/// `{bpm} BPM`, the swing and the transport, for the status rows.
fn tempo_line(line: &mut Line, status: &Status) {
    let _ = write!(
        line,
        "{} BPM {}% {}",
        status.bpm,
        status.swing,
        if status.playing { "play" } else { "stop" }
    );
}

impl Grid {
    /// The first instrument row shown: the group of four that holds the cursor's.
    fn small_top(&self) -> usize {
        self.row - self.row % SMALL_ROLE_ROWS
    }

    /// Draws the 21 × 8 layout (module notes) into `screen`'s top-left corner, the rest blank. `note`: the editor's
    /// message (saved, an error), shown on the detail row while not empty.
    pub fn draw_small(&self, screen: &mut TextScreen, status: &Status, note: &str) {
        screen.clear();
        let mut line = Line::new();

        // Row 0: the pattern's name, `n/m` at the right.
        screen.set_colour(0, TITLE);
        let _ = write!(line, "{}/{}", status.number, status.count);
        let pos = line.len().min(SMALL_COLS);
        put_fit(screen, 0, 0, SMALL_COLS - pos - 1, self.info.name.as_bytes());
        put_fit(screen, 0, SMALL_COLS - pos, pos, line.as_bytes());

        // Row 1: the page, the beats' last digits.
        let len = self.len();
        let first = self.page() * super::PAGE;
        let pages = len.div_ceil(super::PAGE);
        if pages > 1 {
            line.clear();
            let _ = write!(line, "{}/{}", self.page() + 1, pages);
            put_fit(screen, 1, 0, SMALL_STEP_COL - 1, line.as_bytes());
        }
        let per_beat = super::steps_per_beat(self.pattern.beat_steps, self.info.div);
        for c in 0..super::PAGE {
            let i = first + c;
            if i >= len {
                break;
            }
            let mark = if i.is_multiple_of(per_beat) {
                b'0' + ((i / per_beat + 1) % 10) as u8
            } else {
                b'.'
            };
            screen.put(1, SMALL_STEP_COL + c, &[mark]);
        }

        // Rows 2–5: the four instrument rows holding the cursor's.
        let top = self.small_top();
        for (k, &role) in Role::ALL.iter().enumerate().skip(top).take(SMALL_ROLE_ROWS) {
            let row = FIRST_ROLE_ROW + k - top;
            screen.set_colour(row, NORMAL);
            if self.soloed(role) {
                screen.put(row, 0, b"S");
            } else if self.muted(role) {
                screen.put(row, 0, b"M");
            }
            screen.put(row, 1, short_role(role).as_bytes());
            for c in 0..super::PAGE {
                let i = first + c;
                if i >= len {
                    break;
                }
                let (ch, ..) = char_of(&self.step_at(role, i));
                screen.put(row, SMALL_STEP_COL + c, &[ch as u8]);
            }
            if k == self.row {
                let col = SMALL_STEP_COL + (self.step - first);
                screen.invert(row, col..col + 1);
            }
        }

        // Row 6: the cursor's step, or the note.
        line.clear();
        if note.is_empty() {
            screen.set_colour(SMALL_DETAIL_ROW, STATUS);
            let role = self.role();
            let s = self.step_at(role, self.step);
            let _ = write!(line, "{} {}", role.name(), self.step + 1);
            if s.is_rest() {
                let _ = line.push_str(if char_of(&s).0 == '-' { " tie" } else { " rest" });
            } else {
                let _ = write!(line, " v{}", s.velocity);
                if s.prob < 100 {
                    let _ = write!(line, " p{}", s.prob);
                }
                if s.ratchet() > 1 {
                    let _ = write!(line, " r{}", s.ratchet());
                }
                if s.offset != 0 {
                    let _ = write!(line, " o{}", s.offset);
                }
            }
        } else {
            screen.set_colour(SMALL_DETAIL_ROW, WARN);
            let _ = line.push_str(note.get(..line.capacity()).unwrap_or(note));
        }
        put_fit(screen, SMALL_DETAIL_ROW, 0, SMALL_COLS, line.as_bytes());

        // Row 7: tempo, swing, transport, recording.
        screen.set_colour(SMALL_STATUS_ROW, STATUS);
        line.clear();
        tempo_line(&mut line, status);
        if self.record {
            let _ = line.push_str(" REC");
        }
        put_fit(screen, SMALL_STATUS_ROW, 0, SMALL_COLS, line.as_bytes());
    }
}

/// Draws the Pads mode's 21 × 8 layout (module notes) into `screen`'s top-left corner, the rest blank.
pub fn draw_pads_small(screen: &mut TextScreen, status: &Status, last: Option<Role>) {
    screen.clear();
    let mut line = Line::new();
    screen.set_colour(0, TITLE);
    let _ = write!(line, "{} {}", status.bpm, if status.playing { "play" } else { "stop" });
    let right = line.len().min(SMALL_COLS);
    put_fit(screen, 0, SMALL_COLS - right, right, line.as_bytes());
    line.clear();
    let _ = write!(line, "Pads {}", status.kit);
    put_fit(screen, 0, 0, SMALL_COLS - right - 1, line.as_bytes());
    for (i, (&role, &k)) in Role::ALL.iter().zip(PAD_KEYS.iter()).enumerate().take(ROLES) {
        let row = 1 + i / 3;
        let col = PAD_W * (i % 3);
        let mark = if last == Some(role) {
            b'>'
        } else if status.missing & (1 << role.index()) != 0 {
            b'-'
        } else {
            b' '
        };
        screen.put(row, col, &[mark, k]);
        screen.put(row, col + 2, short_role(role).as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{DMX, go, grid_of};
    use super::*;
    use crate::ui::text::INVERSE;

    /// kick, snare and hat_c (16 steps given), 32 steps (two pages).
    const LONG: &str = r#"{"name": "Long pattern for the LCD", "bpm": 124, "steps": 32, "rows": {"kick":
        "X...x...x...x...x...x...x...x..o", "snare": "....x.......x.......x.......x...", "hat_c": "x.x.x.x.x.x.x.x3"}}"#;

    /// Nothing outside the 21 × 8 corner, every cell printable (with or without `INVERSE`).
    fn assert_in_corner(s: &TextScreen) {
        for (r, row) in s.cells.iter().enumerate() {
            for (c, &cell) in row.iter().enumerate() {
                if r >= 8 || c >= SMALL_COLS {
                    assert_eq!(cell, b' ', "({r}, {c}) outside the corner");
                }
                assert!((0x20..=0x7E).contains(&(cell & !INVERSE)), "({r}, {c}) = {cell:#x}");
            }
        }
    }

    /// A row as text, `INVERSE` taken off, spaces at the end cut.
    fn plain(s: &TextScreen, row: usize) -> std::string::String {
        let t: std::string::String = s.cells[row].iter().map(|&c| char::from(c & !INVERSE)).collect();
        t.trim_end().into()
    }

    /// The (row, col) of every inverse cell.
    fn inverse_cells(s: &TextScreen) -> std::vec::Vec<(usize, usize)> {
        let mut v = std::vec::Vec::new();
        for (r, row) in s.cells.iter().enumerate() {
            for (c, &cell) in row.iter().enumerate() {
                if cell & INVERSE != 0 {
                    v.push((r, c));
                }
            }
        }
        v
    }

    fn small(g: &Grid, note: &str) -> TextScreen {
        let mut s = TextScreen::new();
        s.put(20, 0, b"left over");
        g.draw_small(&mut s, &DMX, note);
        s
    }

    // REQ: DRM-5, UI-8
    #[test]
    fn the_short_role_names_are_four_cells_and_all_different() {
        for (i, a) in Role::ALL.iter().enumerate() {
            assert!(short_role(*a).len() <= 4, "{a:?}");
            for b in Role::ALL.iter().skip(i + 1) {
                assert_ne!(short_role(*a), short_role(*b));
            }
        }
    }

    // REQ: DRM-5, UI-8
    #[test]
    fn the_cursor_step_is_always_shown_inverse_on_its_row() {
        let mut g = grid_of(LONG);
        for row in 0..ROLES {
            for step in [0, 5, 15, 16, 22, 31] {
                go(&mut g, row, step);
                let s = small(&g, "");
                assert_in_corner(&s);
                let screen_row = FIRST_ROLE_ROW + row % SMALL_ROLE_ROWS;
                let col = SMALL_STEP_COL + step % 16;
                assert_eq!(inverse_cells(&s), [(screen_row, col)], "row {row} step {step}");
                // Its row is the cursor's role, and the cell its step's character.
                let text = plain(&s, screen_row);
                assert_eq!(&text[1..5].trim_end(), &short_role(Role::ALL[row]));
                let (ch, ..) = char_of(&g.step_at(Role::ALL[row], step));
                assert_eq!(s.cells[screen_row][col] & !INVERSE, ch as u8);
                // The detail row names the role in full and the step's number.
                let detail = plain(&s, SMALL_DETAIL_ROW);
                let want = std::format!("{} {}", Role::ALL[row].name(), step + 1);
                assert!(detail.starts_with(&want), "{detail:?} for {want:?}");
            }
        }
    }

    // REQ: DRM-5, UI-8
    #[test]
    fn the_small_grid_shows_title_page_beats_steps_and_status() {
        let mut g = grid_of(LONG);
        go(&mut g, 6, 17);
        let s = small(&g, "");
        assert_eq!(plain(&s, 0), "Long pattern fo~ 3/32");
        assert_eq!(s.colours[0], TITLE);
        // Page 2 of 2; steps 17–32 are beats 5–8 (last digit), four steps a beat.
        assert_eq!(plain(&s, 1), "2/2  5...6...7...8...");
        // Rows 4–7 of the roles (rim, clap, hat_c, hat_p): hat_c's 16 steps end at step 16, so page 2 is rests.
        assert_eq!(plain(&s, 2), " rim ................");
        assert_eq!(plain(&s, 3).get(..5), Some(" clap"));
        assert_eq!(plain(&s, 4), " hatC................");
        assert_eq!(plain(&s, 5), " hatP................");
        go(&mut g, 0, 4);
        let s = small(&g, "");
        assert_eq!(plain(&s, 2), " kickX...x...x...x...");
        assert_eq!(plain(&s, 1), "1/2  1...2...3...4...");
        assert_eq!(plain(&s, SMALL_DETAIL_ROW), "kick 5 v100");
        assert_eq!(plain(&s, SMALL_STATUS_ROW), "124 BPM 54% play");
        assert_eq!(s.colours[SMALL_STATUS_ROW], STATUS);
        go(&mut g, 0, 1);
        assert_eq!(plain(&small(&g, ""), SMALL_DETAIL_ROW), "kick 2 rest");
        // A 16-step pattern: no page.
        let g = grid_of(r#"{"name": "Short", "rows": {"kick": "x...x...x...x..."}}"#);
        let s = small(&g, "");
        assert_eq!(plain(&s, 1), "     1...2...3...4...");
        assert_eq!(plain(&s, 0), "Short            3/32");
    }

    // REQ: DRM-5, UI-8
    #[test]
    fn the_small_grid_shows_mute_solo_record_and_the_note() {
        use crate::ui::keys::{Key, Mods};
        let mut g = grid_of(LONG);
        go(&mut g, 0, 0);
        g.key(Key::Char(b'm'), Mods::default());
        go(&mut g, 2, 0);
        g.key(Key::Char(b's'), Mods::default());
        g.key(Key::Char(b'R'), Mods::default());
        let s = small(&g, "");
        assert!(plain(&s, 2).starts_with("Mkick"), "{}", plain(&s, 2));
        assert!(plain(&s, 4).starts_with("Ssnar"), "{}", plain(&s, 4));
        assert!(plain(&s, SMALL_STATUS_ROW).ends_with("REC"));
        let s = small(&g, "saved as the User bank's pattern 3");
        assert_eq!(s.colours[SMALL_DETAIL_ROW], WARN);
        assert_eq!(plain(&s, SMALL_DETAIL_ROW), "saved as the User ba~");
        assert_in_corner(&s);
    }

    // REQ: DRM-8, UI-8
    #[test]
    fn the_small_pads_screen_lists_every_key_with_its_mark() {
        let mut s = TextScreen::new();
        s.put(20, 0, b"left over");
        let status = Status {
            missing: 1 << Role::Clave.index(),
            playing: false,
            ..DMX
        };
        draw_pads_small(&mut s, &status, Some(Role::Snare));
        assert_in_corner(&s);
        assert_eq!(plain(&s, 0), "Pads Oberhe~ 124 stop");
        assert_eq!(plain(&s, 1), " zkick  xkik2 >csnar");
        assert_eq!(plain(&s, 6), " hcngL  jcowb -kclav");
        assert_eq!(plain(&s, 7), " lshkr  ;tamb  'perc");
    }
}

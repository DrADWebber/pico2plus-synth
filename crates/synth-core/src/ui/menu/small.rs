// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The menu on a 21 × 8 text grid (the GFX Pack's LCD; SPEC §15.4 "small display", PLAN M10.3): the same menu
//! state as the 80 × 30 screen, laid out for 21 columns and 8 rows in the screen's top-left corner, so the LCD's
//! driver keeps drawing that corner (`ui::lcd::Lcd::draw_text(screen, 0, 0)`).
//!
//! | Row | What |
//! |---|---|
//! | 0 | the title (`TITLE`): the source (and style), the folder, or *Settings*; `n/m` at the right when the list is longer than a page, in a file list's page `<n/m` when names come before the page (Up past the first) and `n/m>` when names follow it (Down past the last) |
//! | 1–5 | five lines of the list, a page at a time, so the selected one is always shown (`BAR`, `>` in column 0); closed: what plays |
//! | 6 | what plays (`STATUS`) |
//! | 7 | the loads and late blocks (`STATUS`); `*:Blong next, C loads` while the bar is on a kit or bank shown but not loaded (marked `*`); the menu's error (`WARN`) while it is shown |
//!
//! Every text longer than its room ends in `~` in its last cell; nothing is written outside the 21 × 8 corner.

use core::fmt::Write as _;

use heapless::String;

use super::{Item, ListKind, Menu, NAME_MAX, Screen, SettingRow, Source, Status, section_name, style_name};
use crate::ui::text::{BAR, STATUS, TITLE, TextScreen, WARN};

/// The grid: 21 columns, 8 rows (`ui::lcd::COLS`, `ROWS`).
pub const SMALL_COLS: usize = 21;
pub const SMALL_ROWS: usize = 8;
/// The list's first row and how many lines a page shows.
const FIRST: usize = 1;
const PAGE: usize = 5;
/// The status rows.
const PLAYING_ROW: usize = 6;
const LOAD_ROW: usize = 7;
/// The column of the values (labels are at most 8 cells, from column 1).
const VALUE_COL: usize = 10;
/// Row 7 while the bar is on a kit or bank shown but not loaded (the `*` before its name): the GFX Pack's B long
/// steps on (A long back), C (select, as Enter) loads it. Exactly 21 cells.
const PENDING_HINT: &[u8] = b"*:Blong next, C loads";

/// One row's text, at most the grid's width (longer writes are cut by `put_fit`).
type Line = String<64>;

/// Writes `text` from (`row`, `col`) into at most `room` cells (and never past column 20): a text that doesn't fit
/// is cut and its last cell shows `~`. Returns the cells written.
pub(crate) fn put_fit(screen: &mut TextScreen, row: usize, col: usize, room: usize, text: &[u8]) -> usize {
    if row >= SMALL_ROWS || col >= SMALL_COLS {
        return 0;
    }
    let room = room.min(SMALL_COLS - col);
    if text.len() <= room {
        return screen.put(row, col, text);
    }
    if room == 0 {
        return 0;
    }
    let n = screen.put(row, col, text.get(..room - 1).unwrap_or(&[]));
    n + screen.put(row, col + n, b"~")
}

/// A source in at most 9 cells (the title and the status line).
fn tiny(s: Source) -> &'static str {
    match s {
        Source::GenEngines => "Gen eng",
        Source::GenFont => "Gen font",
        Source::GenSid => "Gen SID",
        Source::LiveEngines => "Live eng",
        Source::LiveFont => "Live font",
        Source::LiveSid => "Live SID",
        Source::File => "File",
        Source::Drums => "Drums",
        Source::Network => "Network",
    }
}

/// A main-screen item's label in at most 8 cells (items with a value), or 19 (items without one).
pub(super) fn label_of(i: Item, ejected: bool) -> &'static str {
    match i {
        Item::Source => "Source",
        Item::Style => "Style",
        Item::Energy => "Energy",
        Item::Chaos => "Chaos",
        Item::Darkness => "Darkness",
        Item::Density => "Density",
        Item::Tempo | Item::DrumTempo => "Tempo",
        Item::GenDrums => "Drums",
        Item::Kit => "Kit",
        Item::Bank => "Bank",
        Item::Pattern => "Pattern",
        Item::Chain => "Chain",
        Item::Swing => "Swing",
        Item::Edit => "Edit the grid",
        Item::Pads => "Pads",
        Item::NewTrack => "New track",
        Item::NextSection => "Next section",
        Item::PlayFile => "Files",
        Item::SoundFont => "Font",
        Item::Stop => "Stop",
        Item::Settings => "Settings",
        Item::Eject if ejected => "Take the card back",
        Item::Eject => "Eject the card",
    }
}

/// A setting's label in at most 8 cells.
fn setting_label(r: SettingRow) -> &'static str {
    match r {
        SettingRow::Display => "Display",
        SettingRow::Pause => "Pause",
        SettingRow::Voices => "Voices",
        SettingRow::Speaker => "Speaker",
        SettingRow::SidChips => "SIDs",
        SettingRow::SidModel => "SID",
        SettingRow::Morse => "Morse",
    }
}

impl Menu {
    /// Draws the 21 × 8 layout into `screen`'s top-left corner (the rest of the screen blank): the menu if open,
    /// what plays if not, and the two status rows always.
    pub fn draw_small(&self, status: &Status, screen: &mut TextScreen) {
        screen.clear();
        screen.set_colour(0, TITLE);
        if self.open {
            self.small_menu(status, screen);
        } else {
            put_fit(screen, 0, 0, SMALL_COLS, b"pico2plus-synth");
            small_playing(status, screen);
        }
        self.small_status(status, screen);
    }

    /// The first line of the page that holds the selected one.
    fn small_top(&self) -> usize {
        self.cursor - self.cursor % PAGE
    }

    fn small_menu(&self, status: &Status, screen: &mut TextScreen) {
        // `n/m` at the right when the list is longer than a page; a file list's page with names before it `<n/m`,
        // with names after it `n/m>`.
        let lines = self.lines();
        let paged = matches!(self.screen, Screen::Files(_));
        let (before, after) = (paged && self.prev, paged && self.more);
        let mut pos: String<12> = String::new();
        if (lines > PAGE || before || after) && !self.listing {
            let _ = write!(
                pos,
                "{}{}/{}{}",
                if before { "<" } else { "" },
                self.cursor + 1,
                lines,
                if after { ">" } else { "" }
            );
        }
        let room = SMALL_COLS - if pos.is_empty() { 0 } else { pos.len() + 1 };
        let mut title = Line::new();
        match self.screen {
            Screen::Main => {
                let _ = title.push_str(tiny(self.source));
                if self.source.is_generator() {
                    let _ = write!(title, " {}", style_name(self.style));
                }
            }
            Screen::Files(_) => {
                // The folder's end, which says the most: a long one starts with `~`.
                let f = self.folder.as_str();
                if f.len() <= room {
                    let _ = title.push_str(f);
                } else {
                    let tail = f.len() - (room - 1);
                    let _ = title.push('~');
                    let _ = title.push_str(f.get(tail..).unwrap_or(""));
                }
            }
            Screen::Settings => {
                let _ = title.push_str("Settings");
            }
        }
        put_fit(screen, 0, 0, room, title.as_bytes());
        screen.put(0, SMALL_COLS - pos.len(), pos.as_bytes());

        let top = self.small_top();
        match self.screen {
            Screen::Main => {
                let (items, n) = self.items();
                let ejected = self.card == super::CardState::Ejected;
                for (k, &item) in items.iter().take(n).enumerate().skip(top).take(PAGE) {
                    let row = FIRST + k - top;
                    self.small_bar(screen, row, k == self.cursor);
                    let (_, mut value, _) = self.item_text(item, status);
                    // A built-in kit: the LCD's short mark (`+`).
                    if matches!(item, Item::Kit | Item::GenDrums) {
                        value.clear();
                        super::kit_value(item, status, true, &mut value);
                    }
                    let name = label_of(item, ejected);
                    if value.is_empty() {
                        put_fit(screen, row, 1, SMALL_COLS, name.as_bytes());
                    } else {
                        put_fit(screen, row, 1, VALUE_COL - 2, name.as_bytes());
                        // A kit or bank shown but not loaded: `*` before it (row 7 says what loads it).
                        let mut col = VALUE_COL;
                        if self.pick_pending(item, status) {
                            col += put_fit(screen, row, col, SMALL_COLS, b"*");
                        }
                        put_fit(screen, row, col, SMALL_COLS, value.as_bytes());
                    }
                }
            }
            Screen::Settings => {
                for (k, &r) in super::SETTING_ROWS.iter().enumerate().skip(top).take(PAGE) {
                    let row = FIRST + k - top;
                    self.small_bar(screen, row, k == self.cursor);
                    let (_, value) = self.setting_text(r);
                    put_fit(screen, row, 1, VALUE_COL - 2, setting_label(r).as_bytes());
                    put_fit(screen, row, VALUE_COL, SMALL_COLS, value.as_bytes());
                }
            }
            Screen::Files(kind) => self.small_files(kind, screen, top),
        }
    }

    fn small_files(&self, kind: ListKind, screen: &mut TextScreen, top: usize) {
        let net = kind == ListKind::Net;
        if self.listing {
            if net && self.net_top() && self.net_state.link == super::NetLink::Joining {
                put_fit(screen, FIRST, 1, SMALL_COLS, self.net_state.joining_line().as_bytes());
                return;
            }
            let text: &[u8] = if net {
                b"Asking the network..."
            } else {
                b"Reading the card..."
            };
            put_fit(screen, FIRST, 1, SMALL_COLS, text);
            return;
        }
        let lines = self.lines();
        for line in (top..lines).take(PAGE) {
            let row = FIRST + line - top;
            self.small_bar(screen, row, line == self.cursor);
            match self.entry(line) {
                Some(e) => {
                    let mut name: String<{ NAME_MAX + 1 }> = String::new();
                    let _ = name.push_str(core::str::from_utf8(e.as_bytes()).unwrap_or("?"));
                    if e.dir() {
                        let _ = name.push('/');
                    }
                    put_fit(screen, row, 1, SMALL_COLS, name.as_bytes());
                }
                None if self.builtin_line() && line == 0 => {
                    let mut text: String<{ NAME_MAX + 1 }> = String::new();
                    let _ = write!(text, "Built-in ({})", self.builtin);
                    put_fit(screen, row, 1, SMALL_COLS, text.as_bytes());
                }
                None => {
                    put_fit(screen, row, 1, SMALL_COLS, b"Off (engines)");
                }
            }
        }
        if self.count == 0 && net && self.net_top() {
            // Why the top is empty, and what to do: at most `PAGE` lines.
            let mut row = FIRST;
            self.net_state.empty_lines(true, &mut |text| {
                if row < FIRST + PAGE {
                    put_fit(screen, row, 1, SMALL_COLS, text);
                }
                row += 1;
            });
        } else if self.count == 0
            && !(kind == ListKind::Font && self.builtin_line() && self.card != super::CardState::In)
        {
            let row = if kind == ListKind::Font {
                FIRST + self.font_extra()
            } else {
                FIRST
            };
            let text: &[u8] = match self.card {
                _ if net => b"(nothing here)",
                super::CardState::In => b"(no files here)",
                super::CardState::Out => b"(no card)",
                super::CardState::Ejected => b"(card ejected)",
            };
            put_fit(screen, row, 1, SMALL_COLS, text);
        }
    }

    fn small_bar(&self, screen: &mut TextScreen, row: usize, selected: bool) {
        if selected {
            screen.set_colour(row, BAR);
            screen.put(row, 0, b">");
        }
    }

    /// Row 6, what plays; row 7, the loads, the Kit/Bank hint, or the error while it is shown.
    fn small_status(&self, status: &Status, screen: &mut TextScreen) {
        let mut line = Line::new();
        match status.playing {
            None => {
                let _ = line.push_str(" Stopped");
            }
            Some(s) if s.is_generator() => {
                let _ = write!(line, ">{} {} {}", tiny(s), style_name(status.style), status.bpm);
            }
            Some(Source::File | Source::Network) => {
                let _ = write!(line, ">{}", status.file);
            }
            Some(Source::Drums) => {
                let _ = write!(line, ">{} {}", status.drum.pattern_name, status.drum.bpm);
            }
            Some(s) => {
                let _ = write!(line, ">{}", tiny(s));
            }
        }
        screen.set_colour(PLAYING_ROW, STATUS);
        put_fit(screen, PLAYING_ROW, 0, SMALL_COLS, line.as_bytes());

        line.clear();
        // The bar on a kit or bank shown but not loaded: what loads it (C is the GFX Pack's select button).
        let pending = self.open
            && self.screen == Screen::Main
            && self.current_item().is_some_and(|i| self.pick_pending(i, status))
            && !status.drum.loading;
        if self.error.is_empty() && self.font_loading.is_some() {
            screen.set_colour(LOAD_ROW, STATUS);
            put_fit(screen, LOAD_ROW, 0, SMALL_COLS, b" Loading font...");
        } else if pending && self.error.is_empty() {
            screen.set_colour(LOAD_ROW, STATUS);
            put_fit(screen, LOAD_ROW, 0, SMALL_COLS, PENDING_HINT);
        } else if self.error.is_empty() {
            screen.set_colour(LOAD_ROW, STATUS);
            let _ = write!(
                line,
                " c0 {}% c1 {}% L{}",
                status.core0_pct, status.core1_pct, status.late_blocks
            );
            put_fit(screen, LOAD_ROW, 0, SMALL_COLS, line.as_bytes());
        } else {
            screen.set_colour(LOAD_ROW, WARN);
            put_fit(screen, LOAD_ROW, 0, SMALL_COLS, self.error.as_bytes());
        }
    }
}

/// Rows 1–5 with the menu closed: what plays, a line each.
fn small_playing(status: &Status, screen: &mut TextScreen) {
    let mut rows: [Line; 5] = Default::default();
    match status.playing {
        None => {
            let _ = rows[0].push_str("Stopped");
        }
        Some(s) if s.is_generator() => {
            let _ = rows[0].push_str(s.short());
            let _ = write!(rows[1], "{}  {} BPM", style_name(status.style), status.bpm);
            let _ = write!(rows[2], "track {:08x}", status.track);
            let _ = write!(rows[3], "bar {}/{}", status.bar, status.bars);
            if let Some(sec) = status.section {
                let _ = write!(rows[3], " {}", section_name(sec));
            }
        }
        Some(Source::Drums) => {
            let d = &status.drum;
            let _ = rows[0].push_str("Drum machine");
            let _ = write!(rows[1], "{}", crate::kit::load::kit_shown(&d.kit, true));
            let _ = write!(
                rows[2],
                "{} ({}/{})",
                d.pattern_name,
                u16::from(d.pattern) + 1,
                d.patterns
            );
            let _ = write!(rows[3], "{} BPM  swing {}%", d.bpm, d.swing);
        }
        Some(s) => {
            let _ = rows[0].push_str(s.short());
            let _ = rows[1].push_str(status.file.as_str());
            if status.paused {
                let _ = rows[2].push_str("paused");
            }
        }
    }
    if !status.font.is_empty() {
        let _ = write!(rows[4], "font {}", status.font);
    }
    for (i, text) in rows.iter().enumerate() {
        put_fit(screen, FIRST + i, 1, SMALL_COLS, text.as_bytes());
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The drum machine's grid editor (SPEC §16.9, PLAN M8.32, REQ DRM-5): the cursor, the edits, undo and the
//! screen's cells, host-tested. The firmware feeds keys, runs the returned `Action`s (patterns, saving, transport,
//! tempo) and copies `pattern()` to the sequencer after every `Action::Edited`. No heap, no floats.
//!
//! Rows are all 21 roles in `Role::ALL` order; a role without a track shows rests, and its first hit adds a track
//! (refused when the pattern has 12). Undo keeps small records (a step as it was, or the length as it was), not
//! copies of the pattern: a `Pattern` is ~6.9 KB, 16 copies would be 110 KB of core 0's RAM; 128 records are 1.5 KB.

use core::fmt::Write as _;

use heapless::String;

use super::keys::{Key, Mods};
use super::text::{COLS, NORMAL, ROWS, RowColour, STATUS, TITLE, TextScreen};
use crate::kit::bank::{DRUM_PART, GATE, LOUD, PatternInfo, SOFT, char_of, length_of};
use crate::kit::{ROLES, Role};
use crate::seq::clock::STEP_TICKS;
use crate::seq::pattern::{ACCENT, MAX_STEPS, MAX_TRACKS, Pattern, RATCHET_MASK, Step, StepDiv};

mod small;
pub use small::{SMALL_DETAIL_ROW, SMALL_ROLE_ROWS, SMALL_STATUS_ROW, SMALL_STEP_COL, draw_pads_small, short_role};

/// Steps on one page of the screen.
pub const PAGE: usize = 16;
/// Edits that `z` can undo.
pub const UNDO_LEVELS: usize = 16;
/// Undo records kept (a power of two); a row clear takes one per step it changed.
pub const UNDO_RECORDS: usize = 128;
/// Offset change of `,` and `.` (2-tick units); `<` and `>` change it by 1.
pub const OFFSET_STEP: i16 = 4;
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

/// What the firmware must do after a key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// The pattern (or a mute) changed: copy `pattern()` to the sequencer.
    Edited,
    StartStop,
    PrevPattern,
    NextPattern,
    /// Ctrl+N: a new pattern, a copy of this one.
    NewPattern,
    CopyPattern,
    PastePattern,
    /// Ctrl+S: save the bank (the board saves it as the User bank in flash), then call `saved`.
    Save,
    /// Escape: back to the menu (ask to save first if `changed()`).
    Back,
    /// Tempo change in BPM (`[` `]` 1, with Ctrl 5).
    Tempo(i8),
    /// Swing change in % (`{` `}`).
    Swing(i8),
    /// `t`: a tap of tap tempo.
    Tap,
    /// F1–F12 (Shift: accent): play `role` on the live pads at once (SPEC §16.9); with record on, the firmware then
    /// calls [`Grid::record`] with the position heard.
    Hit {
        role: Role,
        accent: bool,
    },
    /// `R`: record turned on (true) or off.
    Record(bool),
}

/// A live hit's velocity (F1–F12 in the grid, the Pads mode's keys): as `x` writes a hit, 127 with Shift (accent).
pub const fn live_velocity(accent: bool) -> u8 {
    if accent { 127 } else { LOUD }
}

/// The step of a pattern `len_ticks` long (`steps` steps of `div`, repeating to fill it) nearest to `pos` ticks
/// from its start (any whole number: taken modulo the length, so a position just before the start is the end of the
/// pass before). Halfway rounds up; past the last step's half it is step 0 (the next pass's first).
pub fn nearest_step(pos: i64, len_ticks: u64, steps: u8, div: StepDiv) -> usize {
    let len = len_ticks.clamp(1, i64::MAX as u64);
    let p = pos.rem_euclid(len as i64) as u64;
    let d = u64::from(div.ticks().max(1));
    let n = (p + d / 2) / d;
    if n * d >= len {
        return 0;
    }
    (n % u64::from(steps.clamp(1, MAX_STEPS as u8))) as usize
}

/// The Pads mode's keys (SPEC §16.13): the bottom letter row, then the home row (with `;` and `'`), hit the roles in
/// [`Role::ALL`] order, so the most used (kicks, snares, hats) are under the left hand at rest.
pub const PAD_KEYS: [u8; ROLES] = *b"zxcvbnm,./asdfghjkl;'";
/// The same keys with Shift (an accent).
const PAD_KEYS_SHIFTED: [u8; ROLES] = *b"ZXCVBNM<>?ASDFGHJKL:\"";

/// The role a key plays in the Pads mode, and whether it is an accent (Shift).
pub fn pad_of(key: Key) -> Option<(Role, bool)> {
    let Key::Char(c) = key else {
        return None;
    };
    if let Some(i) = PAD_KEYS.iter().position(|&k| k == c) {
        return Some((*Role::ALL.get(i)?, false));
    }
    let i = PAD_KEYS_SHIFTED.iter().position(|&k| k == c)?;
    Some((*Role::ALL.get(i)?, true))
}

/// Draws the Pads mode's screen (SPEC §16.13): the header as the grid's, each key with its role (`(none)` where the
/// kit has no sample), the last role hit marked `>`, and the keys' help at the bottom.
pub fn draw_pads(screen: &mut TextScreen, status: &Status, last: Option<Role>) {
    screen.clear();
    let mut line: String<COLS> = String::new();
    screen.set_colour(HEADER_ROW, TITLE);
    screen.put(HEADER_ROW, 1, cut(status.kit.as_bytes(), 22));
    screen.put(HEADER_ROW, 24, b"Pads");
    let state = if status.playing { "> playing" } else { "  stopped" };
    let _ = write!(line, "{:>3} BPM  swing {}%  {}", status.bpm, status.swing, state);
    screen.put(HEADER_ROW, 51, line.as_bytes());
    screen.put(
        BEAT_ROW + 1,
        1,
        b"Play the kit from the keyboard: bottom row and home row, as pads.",
    );
    // The bottom row's keys in the left column, the home row's in the right, from row 4.
    for (i, (&role, &k)) in Role::ALL.iter().zip(PAD_KEYS.iter()).enumerate() {
        let (row, col) = if i < 10 { (4 + i, 2) } else { (4 + i - 10, 42) };
        line.clear();
        let mark = if last == Some(role) { '>' } else { ' ' };
        let _ = write!(line, "{mark} {}   {}", char::from(k), role.name());
        if status.missing & (1 << role.index()) != 0 {
            let _ = line.push_str("  (none)");
        }
        screen.put(row, col, line.as_bytes());
    }
    screen.set_colour(DETAIL_ROW, STATUS);
    screen.put(
        DETAIL_ROW,
        0,
        b" Shift+key: accent   Space: start/stop the patterns   Esc: back to the menu",
    );
}

/// What an undo record puts back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Was {
    Step { track: u8, step: u8, was: Step },
    Length(u8),
}

#[derive(Clone, Copy, Debug)]
struct Record {
    /// The first record of an edit: undo stops after it.
    first: bool,
    was: Was,
}

/// A ring of records; an edit (a level) is one or more records, the first marked.
struct Undo {
    recs: [Record; UNDO_RECORDS],
    head: usize,
    len: usize,
    levels: usize,
    next_first: bool,
}

impl Undo {
    const fn new() -> Self {
        Undo {
            recs: [Record {
                first: false,
                was: Was::Length(16),
            }; UNDO_RECORDS],
            head: 0,
            len: 0,
            levels: 0,
            next_first: false,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
        self.levels = 0;
    }

    /// Starts an edit; drops the oldest when 16 are kept.
    fn begin(&mut self) {
        if self.levels >= UNDO_LEVELS {
            self.drop_oldest();
        }
        self.levels += 1;
        self.next_first = true;
    }

    fn push(&mut self, was: Was) {
        if self.len == UNDO_RECORDS {
            self.drop_oldest();
        }
        self.recs[self.head] = Record {
            first: self.next_first,
            was,
        };
        self.next_first = false;
        self.head = (self.head + 1) & (UNDO_RECORDS - 1);
        self.len += 1;
    }

    /// Drops the oldest edit: its first record and those after it up to the next first.
    fn drop_oldest(&mut self) {
        let mut dropped = 0;
        while self.len > 0 {
            let tail = (self.head + UNDO_RECORDS - self.len) & (UNDO_RECORDS - 1);
            if dropped > 0 && self.recs[tail].first {
                break;
            }
            self.len -= 1;
            dropped += 1;
        }
        self.levels = self.levels.saturating_sub(1);
    }

    /// The newest record, taken out.
    fn pop(&mut self) -> Option<Record> {
        if self.len == 0 {
            return None;
        }
        self.head = (self.head + UNDO_RECORDS - 1) & (UNDO_RECORDS - 1);
        self.len -= 1;
        let r = self.recs[self.head];
        if r.first {
            self.levels = self.levels.saturating_sub(1);
        }
        Some(r)
    }
}

/// A hit as `x` writes it.
fn hit(key: u8) -> Step {
    Step::note(key, LOUD, GATE)
}

fn toggle(s: Step, key: u8) -> Step {
    if s.is_rest() { hit(key) } else { Step::REST }
}

fn accent(s: Step, key: u8) -> Step {
    if s.is_rest() {
        Step {
            flags: ACCENT,
            ..hit(key)
        }
    } else {
        Step {
            flags: s.flags ^ ACCENT,
            ..s
        }
    }
}

/// Velocity `v`; a rest becomes a hit.
fn velocity(s: Step, key: u8, v: u8) -> Step {
    let base = if s.is_rest() { hit(key) } else { s };
    Step { velocity: v, ..base }
}

/// 100 → 75 → 50 → 25 → 100 %; rests stay.
fn probability(s: Step) -> Step {
    if s.is_rest() {
        return s;
    }
    let prob = match s.prob {
        76..=u8::MAX => 75,
        51..=75 => 50,
        26..=50 => 25,
        _ => 100,
    };
    Step { prob, ..s }
}

/// 1 → 2 → 3 → 4 → 1 hits; rests stay.
fn ratchet(s: Step) -> Step {
    if s.is_rest() {
        return s;
    }
    let r = (s.flags & RATCHET_MASK).wrapping_add(1) & RATCHET_MASK;
    Step {
        flags: (s.flags & !RATCHET_MASK) | r,
        ..s
    }
}

/// Offset + `d`, kept in −127..=127; rests stay.
fn offset(s: Step, d: i16) -> Step {
    if s.is_rest() {
        return s;
    }
    let o = (i16::from(s.offset) + d).clamp(-127, 127);
    Step { offset: o as i8, ..s }
}

/// Taps further apart than this (ms) start tap tempo again.
pub const TAP_GAP_MS: u32 = 2000;

/// Tap tempo (`t`, SPEC §16.9): the tempo of the last taps (the mean of up to 4 intervals).
#[derive(Clone, Copy, Debug, Default)]
pub struct Tap {
    last: Option<u32>,
    intervals: [u32; 4],
    n: usize,
}

impl Tap {
    pub const fn new() -> Self {
        Tap {
            last: None,
            intervals: [0; 4],
            n: 0,
        }
    }

    /// A tap at `now_ms` (any clock in ms, wrapping); the tempo in BPM from the second tap of a run on.
    pub fn tap(&mut self, now_ms: u32) -> Option<u16> {
        let last = self.last.replace(now_ms);
        let d = now_ms.wrapping_sub(last?);
        if d == 0 || d > TAP_GAP_MS {
            self.n = 0;
            return None;
        }
        self.intervals[self.n % 4] = d;
        self.n += 1;
        let k = self.n.min(4);
        let mean = self.intervals[..k].iter().sum::<u32>() / k as u32;
        Some(((60_000 + mean / 2) / mean.max(1)).min(u32::from(u16::MAX)) as u16)
    }
}

/// The grid editor's state: the pattern being edited, the cursor, mute/solo and undo (about 8.6 KB).
pub struct Grid {
    pattern: Pattern,
    info: PatternInfo,
    /// Role row (0..ROLES) and step (0..steps).
    row: usize,
    step: usize,
    /// Bit `Role::index()`.
    mute: u32,
    solo: u32,
    changed: bool,
    undo: Undo,
    /// `R`: live hits (F1–F12) are written to the pattern.
    record: bool,
}

impl Default for Grid {
    fn default() -> Self {
        Self::new()
    }
}

impl Grid {
    /// An empty 16-step pattern, the cursor on `kick` step 1.
    pub const fn new() -> Self {
        Grid {
            pattern: Pattern::new(),
            info: PatternInfo::new(),
            row: 0,
            step: 0,
            mute: 0,
            solo: 0,
            changed: false,
            undo: Undo::new(),
            record: false,
        }
    }

    /// Edits this pattern from now on: forgets undo and `changed`, keeps the cursor (moved into the new length)
    /// and mute/solo (applied to the new tracks).
    pub fn load(&mut self, p: &Pattern, info: &PatternInfo) {
        self.pattern = *p;
        self.info = info.clone();
        self.undo.clear();
        self.changed = false;
        self.step = self.step.min(self.len() - 1);
        self.apply_mutes();
    }

    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    pub fn info(&self) -> &PatternInfo {
        &self.info
    }

    /// (role row, step), both 0-based.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.step)
    }

    /// The page of 16 steps the cursor is on (0-based).
    pub fn page(&self) -> usize {
        self.step / PAGE
    }

    /// True after an edit since `load` or `saved`.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The bank was saved.
    pub fn saved(&mut self) {
        self.changed = false;
    }

    /// The pattern's own tempo (1/100 BPM; the firmware's `[` `]` and tap tempo): saved with it, not undone.
    pub fn set_tempo(&mut self, bpm_centi: u32) {
        if self.pattern.bpm_centi != bpm_centi {
            self.pattern.bpm_centi = bpm_centi;
            self.changed = true;
        }
    }

    /// The pattern's own swing (‰; the firmware's `{` `}`): saved with it, not undone.
    pub fn set_swing(&mut self, permille: u16) {
        if self.pattern.swing_permille != permille {
            self.pattern.swing_permille = permille;
            self.changed = true;
        }
    }

    /// Record is on (`R`): live hits go into the pattern ([`Grid::record`]).
    pub fn recording(&self) -> bool {
        self.record
    }

    /// A live hit of `role` heard `pos` ticks into the pattern (from its start; any whole number, taken modulo its
    /// length): with record on, written to the nearest step (SPEC §16.9), quantised to the pattern's division, an
    /// accent if `accent`. A rest becomes a hit (as `x` writes it); a hit stays as it is, an accent added if asked.
    /// One undo level; heard from the pattern's next pass. `None` with record off, or if nothing changed.
    pub fn record(&mut self, role: Role, pos: i64, accent: bool) -> Option<Action> {
        if !self.record {
            return None;
        }
        let step = nearest_step(pos, self.pattern.length_ticks(), self.info.steps, self.info.div);
        self.edit_at(role, step, |s, key| {
            let base = if s.is_rest() { hit(key) } else { s };
            if accent {
                Step {
                    flags: base.flags | ACCENT,
                    ..base
                }
            } else {
                base
            }
        })
    }

    pub fn muted(&self, role: Role) -> bool {
        self.mute & (1 << role.index()) != 0
    }

    pub fn soloed(&self, role: Role) -> bool {
        self.solo & (1 << role.index()) != 0
    }

    /// The pattern's length in steps (1..=64).
    fn len(&self) -> usize {
        usize::from(self.info.steps).clamp(1, MAX_STEPS)
    }

    fn role(&self) -> Role {
        Role::ALL[self.row % ROLES]
    }

    /// The track that plays `role`, if the pattern has one.
    fn track_of(&self, role: Role) -> Option<usize> {
        let i = self.info.roles.iter().position(|&r| r == role)?;
        (i < usize::from(self.pattern.n_tracks).min(MAX_TRACKS)).then_some(i)
    }

    /// The step at the cursor (a rest when the role has no track).
    fn step_at(&self, role: Role, step: usize) -> Step {
        self.track_of(role)
            .and_then(|t| self.pattern.tracks[t].steps.get(step))
            .copied()
            .unwrap_or(Step::REST)
    }

    /// Track `Track::mute` from the mute and solo bits: muted, or another row soloed.
    fn apply_mutes(&mut self) {
        let n = usize::from(self.pattern.n_tracks).min(MAX_TRACKS);
        for (t, role) in self.pattern.tracks[..n].iter_mut().zip(self.info.roles.iter()) {
            let bit = 1 << role.index();
            t.mute = self.mute & bit != 0 || (self.solo != 0 && self.solo & bit == 0);
        }
    }

    /// A key press. Returns what the firmware must do, if anything.
    pub fn key(&mut self, key: Key, mods: Mods) -> Option<Action> {
        if mods.ctrl {
            return match key {
                Key::Char(b'n' | b'N') => Some(Action::NewPattern),
                Key::Char(b'c' | b'C') => Some(Action::CopyPattern),
                Key::Char(b'v' | b'V') => Some(Action::PastePattern),
                Key::Char(b's' | b'S') => Some(Action::Save),
                Key::Char(b'[') => Some(Action::Tempo(-5)),
                Key::Char(b']') => Some(Action::Tempo(5)),
                _ => None,
            };
        }
        let len = self.len();
        match key {
            Key::F(_) | Key::F12 => {
                let n = key.function()?;
                let role = *Role::ALL.get(usize::from(n).checked_sub(1)?)?;
                return Some(Action::Hit {
                    role,
                    accent: mods.shift,
                });
            }
            Key::Char(b'R') => {
                self.record = !self.record;
                return Some(Action::Record(self.record));
            }
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(ROLES - 1),
            Key::Left => self.step = if self.step == 0 { len - 1 } else { self.step - 1 },
            Key::Right => self.step = (self.step + 1) % len,
            Key::Tab if mods.shift => {
                self.step = if self.step >= PAGE {
                    self.step - PAGE
                } else {
                    ((len - 1) / PAGE * PAGE + self.step).min(len - 1)
                }
            }
            Key::Tab => {
                self.step = if self.step + PAGE < len {
                    self.step + PAGE
                } else {
                    self.step % PAGE
                }
            }
            Key::PageUp => return Some(Action::PrevPattern),
            Key::PageDown => return Some(Action::NextPattern),
            Key::Escape => return Some(Action::Back),
            Key::Enter | Key::Char(b'x') => return self.edit(toggle),
            Key::Char(b'X') => return self.edit(accent),
            Key::Char(b'o') => return self.edit(|s, k| velocity(s, k, SOFT)),
            Key::Char(c @ b'1'..=b'9') => return self.edit(|s, k| velocity(s, k, 14 * (c - b'0'))),
            Key::Char(b'p') => return self.edit(|s, _| probability(s)),
            Key::Char(b'r') => return self.edit(|s, _| ratchet(s)),
            Key::Char(b',') => return self.edit(|s, _| offset(s, -OFFSET_STEP)),
            Key::Char(b'.') => return self.edit(|s, _| offset(s, OFFSET_STEP)),
            Key::Char(b'<') => return self.edit(|s, _| offset(s, -1)),
            Key::Char(b'>') => return self.edit(|s, _| offset(s, 1)),
            Key::Backspace if mods.shift => return self.clear_row(),
            Key::Backspace => return self.edit(|_, _| Step::REST),
            Key::Char(b'm') => return self.mute_solo(false),
            Key::Char(b's') => return self.mute_solo(true),
            Key::Char(b'+' | b'=') => return self.change_length(1),
            Key::Char(b'-') => return self.change_length(-1),
            Key::Char(b'z') => return self.undo(),
            Key::Char(b' ') => return Some(Action::StartStop),
            Key::Char(b'[') => return Some(Action::Tempo(-1)),
            Key::Char(b']') => return Some(Action::Tempo(1)),
            Key::Char(b'{') => return Some(Action::Swing(-1)),
            Key::Char(b'}') => return Some(Action::Swing(1)),
            Key::Char(b't') => return Some(Action::Tap),
            _ => {}
        }
        None
    }

    /// Applies `f(step, role key)` to the cursor's step; records it for undo. A hit on a role without a track adds
    /// one (`None` if all 12 are used). `None` if nothing changed.
    fn edit(&mut self, f: impl Fn(Step, u8) -> Step) -> Option<Action> {
        self.edit_at(self.role(), self.step, f)
    }

    /// [`Grid::edit`] on `role`'s step `step` (0..64) instead of the cursor's.
    fn edit_at(&mut self, role: Role, step: usize, f: impl Fn(Step, u8) -> Step) -> Option<Action> {
        let step = step % MAX_STEPS;
        let old = self.step_at(role, step);
        let new = f(old, role.key());
        if new == old {
            return None;
        }
        let t = match self.track_of(role) {
            Some(t) => t,
            None => self.add_track(role)?,
        };
        self.undo.begin();
        self.undo.push(Was::Step {
            track: t as u8,
            step: step as u8,
            was: old,
        });
        self.pattern.tracks[t].steps[step] = new;
        self.changed = true;
        Some(Action::Edited)
    }

    /// A track for `role` (rests, the pattern's length and division), at the end; `None` if 12 are used.
    fn add_track(&mut self, role: Role) -> Option<usize> {
        let t = usize::from(self.pattern.n_tracks);
        if t >= MAX_TRACKS || self.info.roles.len() != t {
            return None;
        }
        let len = self.info.steps;
        let track = self.pattern.add_track(DRUM_PART, self.info.div, &[])?;
        track.len = len;
        self.info.roles.push(role).ok()?;
        self.apply_mutes();
        Some(t)
    }

    /// Shift+Delete: every step of the row (all 64, also past the length) becomes a rest; one undo level.
    fn clear_row(&mut self) -> Option<Action> {
        let t = self.track_of(self.role())?;
        let mut any = false;
        for i in 0..MAX_STEPS {
            let old = self.pattern.tracks[t].steps[i];
            if old == Step::REST {
                continue;
            }
            if !any {
                self.undo.begin();
                any = true;
            }
            self.undo.push(Was::Step {
                track: t as u8,
                step: i as u8,
                was: old,
            });
            self.pattern.tracks[t].steps[i] = Step::REST;
        }
        if !any {
            return None;
        }
        self.changed = true;
        Some(Action::Edited)
    }

    /// `m` / `s`: toggles the cursor row's mute or solo (not saved, not undone, `changed` stays).
    fn mute_solo(&mut self, solo: bool) -> Option<Action> {
        let bit = 1 << self.role().index();
        if solo {
            self.solo ^= bit;
        } else {
            self.mute ^= bit;
        }
        self.apply_mutes();
        Some(Action::Edited)
    }

    /// `+` / `-`: the next length up or down (1..=64) that `length_of` accepts for the pattern's division.
    fn change_length(&mut self, dir: i16) -> Option<Action> {
        let mut s = i16::from(self.info.steps);
        loop {
            s += dir;
            if !(1..=MAX_STEPS as i16).contains(&s) {
                return None;
            }
            if length_of(s as u8, self.info.div).is_some() {
                break;
            }
        }
        self.undo.begin();
        self.undo.push(Was::Length(self.info.steps));
        self.set_length(s as u8);
        self.changed = true;
        Some(Action::Edited)
    }

    /// Sets the length of the pattern and every track; steps past it are kept (hidden), the cursor moves in.
    fn set_length(&mut self, steps: u8) {
        let Some((bars, per_bar)) = length_of(steps, self.info.div) else {
            return;
        };
        self.info.steps = steps;
        self.pattern.bars = bars;
        self.pattern.steps_per_bar = per_bar;
        let n = usize::from(self.pattern.n_tracks).min(MAX_TRACKS);
        for t in &mut self.pattern.tracks[..n] {
            t.len = steps;
        }
        self.step = self.step.min(self.len() - 1);
    }

    /// `z`: puts back the newest edit (all its records).
    fn undo(&mut self) -> Option<Action> {
        let mut any = false;
        while let Some(r) = self.undo.pop() {
            any = true;
            match r.was {
                Was::Step { track, step, was } => {
                    if let Some(s) = self
                        .pattern
                        .tracks
                        .get_mut(usize::from(track))
                        .and_then(|t| t.steps.get_mut(usize::from(step)))
                    {
                        *s = was;
                    }
                }
                Was::Length(steps) => self.set_length(steps),
            }
            if r.first {
                break;
            }
        }
        if !any {
            return None;
        }
        self.changed = true;
        Some(Action::Edited)
    }
}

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
        if self.record {
            screen.put(DETAIL_ROW, 76, b"REC");
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::bank::read_pattern;
    use crate::seq::pattern::TIE;

    const PLAIN: Mods = Mods {
        shift: false,
        ctrl: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        ctrl: true,
    };

    /// kick track 0 (row 0), snare 1 (row 2), clap 2 (row 5), hat_c 3 (row 6), hat_o 4 (row 8).
    const HOUSE: &str = r#"{"name": "House 1", "bpm": 124, "swing": 54, "rows": {"kick": "X...x...x...x..o",
        "snare": "....x.......x...", "clap": "", "hat_c": "x.x.x.x.x.x.x.x3", "hat_o": "..x...x...x...x."}}"#;

    /// A grid editing one pattern object (the text inside the bank's `"patterns": [...]`).
    pub(super) fn grid_of(pattern: &str) -> Grid {
        let src = std::format!("{{\"patterns\": [{pattern}]}}");
        let mut p = Pattern::new();
        let mut info = PatternInfo::new();
        read_pattern(&src, 0, &mut p, &mut info).unwrap();
        let mut g = Grid::new();
        g.load(&p, &info);
        g
    }

    fn ch(g: &mut Grid, c: u8) -> Option<Action> {
        g.key(Key::Char(c), PLAIN)
    }

    /// Puts the cursor on `row`, `step`.
    pub(super) fn go(g: &mut Grid, row: usize, step: usize) {
        g.row = row;
        g.step = step;
    }

    /// The step of `role` (a rest when it has no track), read through `pattern()` and `info()`.
    fn at(g: &Grid, role: Role, i: usize) -> Step {
        match g.info().roles.iter().position(|&r| r == role) {
            Some(t) => g.pattern().tracks[t].steps[i],
            None => Step::REST,
        }
    }

    /// The five (first) tracks' `mute` flags, in order.
    fn mutes(g: &Grid) -> [bool; 5] {
        let mut m = [false; 5];
        for (i, t) in g.pattern().tracks.iter().take(5).enumerate() {
            m[i] = t.mute;
        }
        m
    }

    // REQ: DRM-5
    #[test]
    fn toggle_accent_and_soft_set_exact_steps() {
        let hit = Step::note(36, 100, 2);
        let mut g = Grid::new();
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), hit);
        assert_eq!(g.info().roles.as_slice(), &[Role::Kick]);
        assert_eq!(g.pattern().n_tracks, 1);
        assert_eq!(
            (
                g.pattern().tracks[0].part,
                g.pattern().tracks[0].len,
                g.pattern().tracks[0].mute
            ),
            (DRUM_PART, 16, false)
        );
        assert_eq!(g.key(Key::Enter, PLAIN), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), Step::REST);
        assert_eq!(g.key(Key::Char(b'X'), SHIFT), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), Step { flags: ACCENT, ..hit });
        assert_eq!(g.key(Key::Char(b'X'), SHIFT), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), hit);
        assert_eq!(ch(&mut g, b'o'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), Step::note(36, 60, 2));
        assert_eq!(ch(&mut g, b'o'), None);
        go(&mut g, 2, 3);
        assert_eq!(ch(&mut g, b'o'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Snare, 3), Step::note(38, 60, 2));
        assert_eq!(g.info().roles.as_slice(), &[Role::Kick, Role::Snare]);
        assert_eq!(g.pattern().tracks[1].len, 16);
    }

    // REQ: DRM-5
    #[test]
    fn velocity_keys_and_probability_cycle() {
        let hit = Step::note(36, 100, 2);
        let mut g = Grid::new();
        assert_eq!(ch(&mut g, b'5'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0), Step::note(36, 70, 2));
        assert_eq!(ch(&mut g, b'9'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).velocity, 126);
        assert_eq!(ch(&mut g, b'1'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).velocity, 14);
        assert_eq!(ch(&mut g, b'0'), None);
        assert_eq!(ch(&mut g, b'!'), None);
        for prob in [75, 50, 25, 100] {
            assert_eq!(ch(&mut g, b'p'), Some(Action::Edited));
            assert_eq!(at(&g, Role::Kick, 0).prob, prob);
        }
        g.pattern.tracks[0].steps[0].prob = 0;
        assert_eq!(ch(&mut g, b'p'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).prob, 100);
        g.pattern.tracks[0].steps[0].prob = 60;
        assert_eq!(ch(&mut g, b'p'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).prob, 50);
        assert_eq!(ch(&mut g, b'3'), Some(Action::Edited));
        assert_eq!(
            at(&g, Role::Kick, 0),
            Step {
                velocity: 42,
                prob: 50,
                ..hit
            }
        );
        go(&mut g, 0, 1);
        for c in *b"pr,.<>" {
            assert_eq!(ch(&mut g, c), None);
        }
        assert_eq!(at(&g, Role::Kick, 1), Step::REST);
    }

    // REQ: DRM-5
    #[test]
    fn ratchet_and_offset() {
        let mut g = Grid::new();
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        for flags in [1, 2, 3, 0] {
            assert_eq!(ch(&mut g, b'r'), Some(Action::Edited));
            assert_eq!(at(&g, Role::Kick, 0).flags, flags);
        }
        assert_eq!(g.key(Key::Char(b'X'), SHIFT), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'r'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).flags, ACCENT | 1);
        assert_eq!(ch(&mut g, b'.'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).offset, 4);
        assert_eq!(ch(&mut g, b','), Some(Action::Edited));
        assert_eq!(ch(&mut g, b','), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).offset, -4);
        assert_eq!(ch(&mut g, b'>'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).offset, -3);
        assert_eq!(ch(&mut g, b'<'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'<'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 0).offset, -5);
        for _ in 0..32 {
            let _ = ch(&mut g, b',');
        }
        assert_eq!(at(&g, Role::Kick, 0).offset, -127);
        assert_eq!(ch(&mut g, b','), None);
        for _ in 0..64 {
            assert_eq!(ch(&mut g, b'.'), Some(Action::Edited));
        }
        assert_eq!(at(&g, Role::Kick, 0).offset, 127);
        let s = at(&g, Role::Kick, 0);
        assert_eq!((s.note, s.velocity, s.gate, s.prob), (36, 100, 2, 100));
    }

    // REQ: DRM-5
    #[test]
    fn delete_and_clear_row() {
        let mut g = grid_of(HOUSE);
        go(&mut g, 6, 0);
        assert_eq!(g.key(Key::Backspace, PLAIN), Some(Action::Edited));
        assert_eq!(at(&g, Role::HatC, 0), Step::REST);
        assert_eq!(at(&g, Role::HatC, 2), Step::note(42, 100, 2));
        assert_eq!(g.key(Key::Backspace, PLAIN), None);
        g.pattern.tracks[3].steps[40] = Step::note(42, 100, 2);
        g.pattern.tracks[3].steps[41] = Step {
            flags: TIE,
            ..Step::REST
        };
        assert_eq!(g.key(Key::Backspace, SHIFT), Some(Action::Edited));
        for s in g.pattern().tracks[3].steps.iter() {
            assert_eq!(*s, Step::REST);
        }
        assert_eq!(at(&g, Role::Kick, 15), Step::note(36, 60, 2));
        assert_eq!(at(&g, Role::HatO, 2), Step::note(46, 100, 2));
        assert_eq!(g.key(Key::Backspace, SHIFT), None);
        go(&mut g, 1, 0);
        assert_eq!(g.key(Key::Backspace, SHIFT), None);
        assert_eq!(g.key(Key::Backspace, PLAIN), None);
        assert_eq!(g.pattern().n_tracks, 5);
    }

    // REQ: DRM-5
    #[test]
    fn cursor_clamps_rows_and_wraps_steps() {
        let mut g = grid_of(HOUSE);
        assert_eq!(g.key(Key::Up, PLAIN), None);
        assert_eq!(g.cursor(), (0, 0));
        for _ in 0..30 {
            assert_eq!(g.key(Key::Down, PLAIN), None);
        }
        assert_eq!(g.cursor(), (20, 0));
        assert_eq!(g.key(Key::Up, PLAIN), None);
        assert_eq!(g.cursor(), (19, 0));
        assert_eq!(g.key(Key::Left, PLAIN), None);
        assert_eq!(g.cursor(), (19, 15));
        assert_eq!(g.key(Key::Right, PLAIN), None);
        assert_eq!(g.cursor(), (19, 0));
        assert_eq!(g.key(Key::Right, PLAIN), None);
        assert_eq!(g.cursor(), (19, 1));
        for k in [Key::Home, Key::End, Key::Char(b'q')] {
            assert_eq!(g.key(k, PLAIN), None);
        }
        // F12 is a live row key now (`f_keys_hit_the_first_12_rows_live`); it moves nothing either.
        let _ = g.key(Key::F12, PLAIN);
        assert_eq!(g.cursor(), (19, 1));
        assert!(!g.changed());
    }

    // REQ: DRM-5
    #[test]
    fn tab_pages_through_long_patterns() {
        let mut g = grid_of(r#"{"steps": 40, "rows": {"kick": "x"}}"#);
        assert_eq!((g.pattern().bars, g.pattern().steps_per_bar), (4, 10));
        for (step, page) in [(16, 1), (32, 2), (0, 0), (16, 1)] {
            assert_eq!(g.key(Key::Tab, PLAIN), None);
            assert_eq!((g.cursor().1, g.page()), (step, page));
        }
        go(&mut g, 0, 5);
        for step in [37, 21, 5] {
            assert_eq!(g.key(Key::Tab, SHIFT), None);
            assert_eq!(g.cursor().1, step);
        }
        go(&mut g, 0, 10);
        assert_eq!(g.key(Key::Tab, SHIFT), None);
        assert_eq!(g.cursor(), (0, 39));
        go(&mut g, 0, 0);
        assert_eq!(g.key(Key::Left, PLAIN), None);
        assert_eq!((g.cursor().1, g.page()), (39, 2));
        go(&mut g, 0, 24);
        assert_eq!(g.key(Key::Tab, PLAIN), None);
        assert_eq!(g.cursor(), (0, 8));
        let mut g = grid_of(HOUSE);
        go(&mut g, 0, 7);
        assert_eq!(g.key(Key::Tab, PLAIN), None);
        assert_eq!(g.cursor(), (0, 7));
        assert_eq!(g.key(Key::Tab, SHIFT), None);
        assert_eq!(g.cursor(), (0, 7));
    }

    // REQ: DRM-5
    #[test]
    fn length_steps_to_accepted_lengths_and_keeps_steps() {
        let mut g = grid_of(HOUSE);
        assert_eq!(g.key(Key::Left, PLAIN), None);
        assert_eq!(ch(&mut g, b'-'), Some(Action::Edited));
        assert_eq!(g.info().steps, 15);
        assert_eq!(g.cursor(), (0, 14));
        for t in g.pattern().tracks() {
            assert_eq!(t.len, 15);
        }
        assert_eq!((g.pattern().bars, g.pattern().steps_per_bar), (1, 15));
        assert_eq!(ch(&mut g, b'+'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 15), Step::note(36, 60, 2));
        assert_eq!(ch(&mut g, b'='), Some(Action::Edited));
        assert_eq!(g.info().steps, 18);
        for t in g.pattern().tracks() {
            assert_eq!(t.len, 18);
        }
        assert_eq!((g.pattern().bars, g.pattern().steps_per_bar), (2, 9));
        for _ in 0..100 {
            let _ = ch(&mut g, b'+');
        }
        assert_eq!(g.info().steps, 64);
        assert_eq!((g.pattern().bars, g.pattern().steps_per_bar), (4, 16));
        assert_eq!(ch(&mut g, b'+'), None);
        for _ in 0..100 {
            let _ = ch(&mut g, b'-');
        }
        assert_eq!(g.info().steps, 1);
        assert_eq!(g.cursor(), (0, 0));
        assert_eq!(ch(&mut g, b'-'), None);
        let mut g = grid_of(r#"{"steps": 12, "div": "16t", "rows": {"kick": "x"}}"#);
        assert_eq!(ch(&mut g, b'+'), Some(Action::Edited));
        assert_eq!(g.info().steps, 15);
        assert_eq!(ch(&mut g, b'-'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'-'), Some(Action::Edited));
        assert_eq!(g.info().steps, 9);
        go(&mut g, 2, 0);
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert_eq!(g.pattern().tracks[1].len, 9);
    }

    // REQ: DRM-5
    #[test]
    fn undo_puts_back_each_kind_of_edit() {
        let mut g = grid_of(HOUSE);
        let before = g.pattern().tracks;
        go(&mut g, 0, 1);
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'5'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'p'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'r'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'.'), Some(Action::Edited));
        go(&mut g, 6, 0);
        assert_eq!(g.key(Key::Backspace, SHIFT), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'-'), Some(Action::Edited));
        assert!(g.changed());
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(g.info().steps, 16);
        for t in g.pattern().tracks() {
            assert_eq!(t.len, 16);
        }
        assert_eq!((g.pattern().bars, g.pattern().steps_per_bar), (1, 16));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(g.pattern().tracks[3].steps, before[3].steps);
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        let s = at(&g, Role::Kick, 1);
        assert_eq!((s.offset, s.flags), (0, 1));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 1), Step::note(36, 70, 2));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Kick, 1), Step::note(36, 100, 2));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        for (t, b) in g.pattern().tracks.iter().zip(before.iter()) {
            assert_eq!((t.steps, t.len), (b.steps, b.len));
        }
        assert_eq!(ch(&mut g, b'z'), None);
        g.saved();
        assert!(!g.changed());
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert!(g.changed());
        g.load(&Pattern::new(), &PatternInfo::new());
        assert!(!g.changed());
        assert_eq!(ch(&mut g, b'z'), None);
    }

    // REQ: DRM-5
    #[test]
    fn undo_keeps_sixteen_levels() {
        let mut g = Grid::new();
        for i in 0..20_u8 {
            assert_eq!(ch(&mut g, b'1' + i % 9), Some(Action::Edited));
        }
        assert_eq!(at(&g, Role::Kick, 0).velocity, 28);
        for _ in 0..16 {
            assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        }
        assert_eq!(at(&g, Role::Kick, 0).velocity, 56);
        assert_eq!(ch(&mut g, b'z'), None);
        for i in 0..16_u8 {
            assert_eq!(ch(&mut g, b'1' + i % 9), Some(Action::Edited));
        }
        for _ in 0..16 {
            assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        }
        assert_eq!(ch(&mut g, b'z'), None);
    }

    // REQ: DRM-5
    #[test]
    fn undo_drops_whole_old_edits_when_records_run_out() {
        let row = "x".repeat(64);
        let mut g = grid_of(&std::format!(
            "{{\"steps\": 64, \"rows\": {{\"kick\": \"{}\", \"snare\": \"{}\", \"hat_c\": \"{}\"}}}}",
            row,
            row,
            row
        ));
        for r in [0, 2, 6] {
            go(&mut g, r, 0);
            assert_eq!(g.key(Key::Backspace, SHIFT), Some(Action::Edited));
        }
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        for i in 0..=63 {
            assert_eq!(g.pattern().tracks[2].steps[i], Step::note(42, 100, 2));
            assert_eq!(g.pattern().tracks[1].steps[i], Step::REST);
        }
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        for s in g.pattern().tracks[1].steps.iter() {
            assert_eq!(*s, Step::note(38, 100, 2));
        }
        assert_eq!(ch(&mut g, b'z'), None);
        for s in g.pattern().tracks[0].steps.iter() {
            assert_eq!(*s, Step::REST);
        }
    }

    // REQ: DRM-5
    #[test]
    fn mute_and_solo_set_track_mutes() {
        let mut g = grid_of(HOUSE);
        assert_eq!(mutes(&g), [false; 5]);
        assert_eq!(ch(&mut g, b'm'), Some(Action::Edited));
        assert!(g.muted(Role::Kick));
        assert!(!g.soloed(Role::Kick));
        assert_eq!(mutes(&g), [true, false, false, false, false]);
        assert!(!g.changed());
        go(&mut g, 2, 0);
        assert_eq!(ch(&mut g, b's'), Some(Action::Edited));
        assert!(g.soloed(Role::Snare));
        assert_eq!(mutes(&g), [true, false, true, true, true]);
        go(&mut g, 8, 0);
        assert_eq!(ch(&mut g, b's'), Some(Action::Edited));
        assert_eq!(mutes(&g), [true, false, true, true, false]);
        go(&mut g, 2, 0);
        assert_eq!(ch(&mut g, b's'), Some(Action::Edited));
        assert_eq!(mutes(&g), [true, true, true, true, false]);
        go(&mut g, 7, 0);
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert_eq!(g.info().roles.as_slice()[5], Role::HatP);
        assert!(g.pattern().tracks[5].mute);
        go(&mut g, 8, 0);
        assert_eq!(ch(&mut g, b's'), Some(Action::Edited));
        go(&mut g, 0, 0);
        assert_eq!(ch(&mut g, b'm'), Some(Action::Edited));
        assert_eq!(mutes(&g), [false; 5]);
        assert!(!g.pattern().tracks[5].mute);
        go(&mut g, 6, 0);
        assert_eq!(ch(&mut g, b'm'), Some(Action::Edited));
        g.load(&g.pattern().clone(), &g.info().clone());
        assert!(g.muted(Role::HatC));
        assert_eq!(mutes(&g), [false, false, false, true, false]);
    }

    // REQ: DRM-5
    #[test]
    fn transport_and_pattern_keys_are_actions() {
        let mut g = grid_of(HOUSE);
        let before = g.pattern().tracks;
        let presses: [(Key, Mods, Action); 15] = [
            (Key::Char(b' '), PLAIN, Action::StartStop),
            (Key::PageUp, PLAIN, Action::PrevPattern),
            (Key::PageDown, PLAIN, Action::NextPattern),
            (Key::Escape, PLAIN, Action::Back),
            (Key::Char(b'n'), CTRL, Action::NewPattern),
            (Key::Char(b'c'), CTRL, Action::CopyPattern),
            (Key::Char(b'v'), CTRL, Action::PastePattern),
            (Key::Char(b's'), CTRL, Action::Save),
            (Key::Char(b'['), PLAIN, Action::Tempo(-1)),
            (Key::Char(b']'), PLAIN, Action::Tempo(1)),
            (Key::Char(b'['), CTRL, Action::Tempo(-5)),
            (Key::Char(b']'), CTRL, Action::Tempo(5)),
            (Key::Char(b'{'), SHIFT, Action::Swing(-1)),
            (Key::Char(b'}'), SHIFT, Action::Swing(1)),
            (Key::Char(b't'), PLAIN, Action::Tap),
        ];
        for (k, m, a) in presses {
            assert_eq!(g.key(k, m), Some(a));
        }
        for k in [
            Key::Char(b'x'),
            Key::Char(b'z'),
            Key::Char(b'm'),
            Key::Char(b'+'),
            Key::Char(b'1'),
            Key::Char(b'p'),
            Key::Enter,
            Key::Right,
        ] {
            assert_eq!(g.key(k, CTRL), None);
        }
        assert_eq!(g.cursor(), (0, 0));
        for (t, b) in g.pattern().tracks.iter().zip(before.iter()) {
            assert_eq!((t.steps, t.len, t.mute), (b.steps, b.len, b.mute));
        }
        assert!(!g.changed());
    }

    // REQ: DRM-5
    #[test]
    fn twelve_tracks_then_a_hit_is_refused() {
        let mut g = Grid::new();
        for r in 0..12 {
            go(&mut g, r, 3);
            assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        }
        assert_eq!((g.pattern().n_tracks, g.info().roles.len()), (12, 12));
        assert_eq!(g.info().roles.as_slice()[11], Role::TomLo);
        go(&mut g, 12, 3);
        assert_eq!(ch(&mut g, b'x'), None);
        assert_eq!(ch(&mut g, b'7'), None);
        assert_eq!(at(&g, Role::TomMid, 3), Step::REST);
        go(&mut g, 11, 3);
        assert_eq!(ch(&mut g, b'x'), Some(Action::Edited));
        assert_eq!(at(&g, Role::TomLo, 3), Step::REST);
    }

    // REQ: DRM-5
    #[test]
    fn no_key_panics_anywhere() {
        let row = "x2X-o?".repeat(11);
        let mut g = grid_of(&std::format!(
            "{{\"steps\": 64, \"rows\": {{\"kick\": \"{}\", \"hat_c\": \"{}\"}}}}",
            &row[..64],
            &row[..64]
        ));
        let keys = [
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
            Key::Enter,
            Key::Escape,
            Key::Backspace,
            Key::Tab,
            Key::F12,
        ];
        let mut n = 0_u64;
        for r in 0..ROLES {
            for s in (0..64).step_by(3) {
                for k in keys.iter().copied().chain((0..=255_u8).map(Key::Char)) {
                    for m in [PLAIN, SHIFT, CTRL] {
                        let s = s.min(usize::from(g.info().steps) - 1);
                        go(&mut g, r, s);
                        let _ = g.key(k, m);
                        let (cr, cs) = g.cursor();
                        assert!(cr < ROLES);
                        assert!(cs < usize::from(g.info().steps));
                        assert!((1..=MAX_STEPS).contains(&usize::from(g.info().steps)));
                        assert!(usize::from(g.pattern().n_tracks) <= MAX_TRACKS);
                        n += 1;
                    }
                }
            }
        }
        assert_eq!(n, 21 * 22 * 269 * 3);
    }

    /// A screen row as text, spaces at the end cut.
    pub(super) fn row_text(screen: &TextScreen, row: usize) -> std::string::String {
        let s: std::string::String = screen.cells[row].iter().map(|&c| char::from(c)).collect();
        s.trim_end().into()
    }

    pub(super) const DMX: Status = Status {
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

    // REQ: DRM-5
    #[test]
    fn header_and_beat_rows() {
        let screen = drawn(&grid_of(HOUSE), &DMX);
        assert_eq!(
            row_text(&screen, 0),
            " Oberheim DMX           House 1 (3/32)             124 BPM  swing 54%  > playing"
        );
        assert_eq!(
            row_text(&screen, 1),
            "          1   .   .   .   2   .   .   .   3   .   .   .   4   .   .   ."
        );
        let g = grid_of(r#"{"name": "A pattern with a very long name", "rows": {"kick": "x"}}"#);
        let status = Status {
            kit: "Analog 808-style with a long name",
            number: 12,
            count: 345,
            bpm: 90,
            swing: 75,
            playing: false,
            missing: 0,
        };
        let screen = drawn(&g, &status);
        let row = row_text(&screen, 0);
        assert_eq!(
            row,
            " Analog 808-style with  A pattern with a (12/345)   90 BPM  swing 75%    stopped"
        );
        assert_eq!(row.len(), COLS);
    }

    // REQ: DRM-5
    #[test]
    fn role_rows_show_steps_cursor_and_marks() {
        let mut g = grid_of(HOUSE);
        go(&mut g, 6, 15);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 2),
            " kick     X   .   .   .   x   .   .   .   x   .   .   .   x   .   .   o"
        );
        let kick2 = row_text(&screen, 3);
        assert_eq!(
            kick2,
            " kick2    .   .   .   .   .   .   .   .   .   .   .   .   .   .   .   ."
        );
        assert_eq!(
            row_text(&screen, 4),
            " snare    .   .   .   .   x   .   .   .   .   .   .   .   x   .   .   ."
        );
        assert_eq!(
            row_text(&screen, 8),
            " hat_c    x   .   x   .   x   .   x   .   x   .   x   .   x   .   x  [3]"
        );
        assert_eq!(row_text(&screen, 7), std::format!(" clap     {}", &kick2[10..]));
        assert_eq!(row_text(&screen, 22), std::format!(" perc     {}", &kick2[10..]));
        assert_eq!(
            row_text(&screen, 10),
            " hat_o    .   .   x   .   .   .   x   .   .   .   x   .   .   .   x   ."
        );
        assert!(screen.row_is_blank(23));
        go(&mut g, 0, 0);
        assert_eq!(ch(&mut g, b'm'), Some(Action::Edited));
        go(&mut g, 2, 0);
        assert_eq!(ch(&mut g, b's'), Some(Action::Edited));
        assert_eq!(ch(&mut g, b'm'), Some(Action::Edited));
        go(&mut g, 0, 0);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 2),
            "Mkick    [X]  .   .   .   x   .   .   .   x   .   .   .   x   .   .   o"
        );
        assert_eq!(&row_text(&screen, 4)[..11], "Ssnare    .");
        assert_eq!(&row_text(&screen, 8)[..12], " hat_c    x ");
    }

    // REQ: DRM-5
    #[test]
    fn detail_line_for_hits_rests_and_ties() {
        let mut g = grid_of(HOUSE);
        go(&mut g, 6, 15);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 29),
            " step 16 hat_c: vel 100  prob 100%  ratchet 3  offset 0      steps 16  /16"
        );
        go(&mut g, 0, 1);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 29),
            " step 2 kick: rest                                           steps 16  /16"
        );
        g.pattern.tracks[0].steps[1] = Step {
            flags: TIE,
            ..Step::REST
        };
        let screen = drawn(&g, &DMX);
        assert!(row_text(&screen, 29).starts_with(" step 2 kick: tie"));
        assert!(row_text(&screen, 2).starts_with(" kick     X  [-]"));
        go(&mut g, 0, 0);
        g.pattern.tracks[0].steps[0] = Step {
            velocity: 42,
            prob: 25,
            offset: -12,
            flags: 1,
            ..Step::note(36, 100, 2)
        };
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 29),
            " step 1 kick: vel 42  prob 25%  ratchet 2  offset -12        steps 16  /16"
        );
        assert!(row_text(&screen, 2).starts_with(" kick    [2]"));
        let mut g = grid_of(r#"{"steps": 8, "div": "8", "rows": {"conga_hi": "x"}}"#);
        go(&mut g, 14, 0);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 29),
            " step 1 conga_hi: vel 100  prob 100%  ratchet 1  offset 0    steps 8   /8"
        );
        assert_eq!(row_text(&screen, 16), " conga_hi[x]  .   .   .   .   .   .   .");
    }

    // REQ: DRM-5
    #[test]
    fn pages_and_beats_follow_length_and_division() {
        let mut g = grid_of(r#"{"steps": 40, "rows": {"kick": "x"}}"#);
        go(&mut g, 0, 33);
        let screen = drawn(&g, &DMX);
        assert_eq!(row_text(&screen, 1), "          9   .   .   .   10  .   .   .");
        assert_eq!(row_text(&screen, 2), " kick     .  [.]  .   .   .   .   .   .");
        assert_eq!(row_text(&screen, 3), " kick2    .   .   .   .   .   .   .   .");
        go(&mut g, 0, 16);
        let screen = drawn(&g, &DMX);
        assert_eq!(
            row_text(&screen, 1),
            "          5   .   .   .   6   .   .   .   7   .   .   .   8   .   .   ."
        );
        let pats = [
            (
                r#"{"steps": 12, "div": "8", "rows": {"kick": "x"}}"#,
                "          1   .   2   .   3   .   4   .   5   .   6   .",
            ),
            (
                r#"{"steps": 12, "div": "16t", "rows": {"kick": "x"}}"#,
                "          1   .   .   .   .   .   2   .   .   .   .   .",
            ),
            (
                r#"{"steps": 16, "div": "32", "rows": {"kick": "x"}}"#,
                "          1   .   .   .   .   .   .   .   2   .   .   .   .   .   .   .",
            ),
        ];
        for (json, beat) in pats {
            let screen = drawn(&grid_of(json), &DMX);
            assert_eq!(row_text(&screen, 1), beat);
        }
    }

    // REQ: DRM-5
    #[test]
    fn colours_and_grey_rows() {
        let g = grid_of(HOUSE);
        let status = Status {
            missing: (1 << Role::Kick2.index()) | (1 << Role::Perc.index()),
            ..DMX
        };
        let screen = drawn(&g, &status);
        assert_eq!(screen.colours[0], TITLE);
        assert_eq!(screen.colours[1], NORMAL);
        assert_eq!(screen.colours[29], STATUS);
        for (r, c) in screen.colours.iter().enumerate().take(23).skip(2) {
            assert_eq!(*c, if r == 3 || r == 22 { GREY } else { NORMAL });
        }
        for (r, c) in screen.colours.iter().enumerate().take(29).skip(23) {
            assert!(screen.row_is_blank(r));
            assert_eq!(*c, NORMAL);
        }
    }

    // REQ: DRM-5
    #[test]
    fn draw_never_panics_and_brackets_the_cursor() {
        let mut g = grid_of(r#"{"steps": 64, "rows": {"kick": "x"}}"#);
        let status = Status {
            kit: "Ünïcödé kit name that goes on and on and on and on and on",
            number: 7,
            count: 9,
            bpm: u16::MAX,
            swing: u8::MAX,
            playing: true,
            missing: u32::MAX,
        };
        for len in (1..=64).rev() {
            for r in 0..21 {
                for s in 0..len {
                    go(&mut g, r, s);
                    let screen = drawn(&g, &status);
                    let row = FIRST_ROLE_ROW + r;
                    let col = STEP_COL + 4 * (s % PAGE);
                    assert_eq!(screen.cells[row][col - 1], b'[');
                    assert_eq!(screen.cells[row][col + 1], b']');
                }
            }
            go(&mut g, 0, 0);
            let _ = ch(&mut g, b'-');
        }
        assert_eq!(g.info().steps, 1);
        let screen = drawn(&g, &status);
        for &c in screen.cells[0].iter() {
            assert!((0x20..=0x7F).contains(&c));
        }
    }

    // REQ: DRM-5
    #[test]
    fn tempo_and_swing_set_the_patterns_own_and_count_as_a_change() {
        let mut g = grid_of(HOUSE);
        assert!(!g.changed());
        g.set_tempo(12_400);
        g.set_swing(540);
        assert!(!g.changed(), "the same values: no change");
        g.set_tempo(13_000);
        assert!(g.changed());
        g.saved();
        g.set_swing(600);
        assert!(g.changed());
        assert_eq!((g.pattern().bpm_centi, g.pattern().swing_permille), (13_000, 600));
    }

    // REQ: DRM-5
    #[test]
    fn tap_tempo_takes_the_mean_of_the_last_taps() {
        let mut t = Tap::new();
        assert_eq!(t.tap(1000), None, "one tap: no tempo yet");
        assert_eq!(t.tap(1500), Some(120));
        assert_eq!(t.tap(2010), Some(119), "mean of 500 and 510 ms: 118.8 BPM");
        // A pause over 2 s starts again.
        assert_eq!(t.tap(2010 + TAP_GAP_MS + 1), None);
        let mut at = 2010 + TAP_GAP_MS + 1;
        let mut bpm = None;
        for d in [400, 600, 480, 480, 480, 480] {
            at += d;
            bpm = t.tap(at);
        }
        assert_eq!(bpm, Some(125), "only the last 4 intervals (480 ms)");
        // The clock wrapping round is no jump.
        let mut t = Tap::new();
        t.tap(u32::MAX - 100);
        assert_eq!(t.tap(399), Some(120));
    }

    // REQ: DRM-5, DRM-8
    #[test]
    fn f_keys_hit_the_first_12_rows_live() {
        let mut g = grid_of(HOUSE);
        go(&mut g, 4, 7);
        for n in 1..=11u8 {
            assert_eq!(
                g.key(Key::F(n), PLAIN),
                Some(Action::Hit {
                    role: Role::ALL[usize::from(n) - 1],
                    accent: false
                })
            );
        }
        assert_eq!(
            g.key(Key::F12, SHIFT),
            Some(Action::Hit {
                role: Role::TomLo,
                accent: true
            })
        );
        assert_eq!(
            g.key(Key::F(1), SHIFT),
            Some(Action::Hit {
                role: Role::Kick,
                accent: true
            })
        );
        // Not a key the keyboard gives, but no panic and no hit.
        assert_eq!(g.key(Key::F(0), PLAIN), None);
        assert_eq!(g.key(Key::F(1), CTRL), None);
        // A live hit doesn't edit (record is off) and doesn't move the cursor.
        assert_eq!(g.cursor(), (4, 7));
        assert!(!g.changed());
        assert!(!g.recording());
        assert_eq!(live_velocity(false), LOUD);
        assert_eq!(live_velocity(true), 127);
    }

    // REQ: DRM-5, DRM-8
    #[test]
    fn nearest_step_quantises_to_the_division() {
        let bar = u64::from(crate::seq::clock::BAR_TICKS);
        let sx = StepDiv::Sixteenth;
        // 1/16 steps are 240 ticks: halfway (120) goes to the later step.
        assert_eq!(nearest_step(0, bar, 16, sx), 0);
        assert_eq!(nearest_step(119, bar, 16, sx), 0);
        assert_eq!(nearest_step(120, bar, 16, sx), 1);
        assert_eq!(nearest_step(240 * 5 + 100, bar, 16, sx), 5);
        assert_eq!(nearest_step(240 * 5 - 100, bar, 16, sx), 5);
        // Just before the end: the next pass's first step; just before the start (the pass before): its end.
        assert_eq!(nearest_step(bar as i64 - 121, bar, 16, sx), 15);
        assert_eq!(nearest_step(bar as i64 - 120, bar, 16, sx), 0);
        assert_eq!(nearest_step(-10, bar, 16, sx), 0);
        assert_eq!(nearest_step(-200, bar, 16, sx), 15);
        assert_eq!(nearest_step(bar as i64 * 7 + 245, bar, 16, sx), 1);
        // Other divisions: 1/8 (480), 1/32 (120), 1/16 triplets (160).
        assert_eq!(nearest_step(700, bar, 8, StepDiv::Eighth), 1);
        assert_eq!(nearest_step(750, bar, 8, StepDiv::Eighth), 2);
        assert_eq!(nearest_step(170, bar, 32, StepDiv::ThirtySecond), 1);
        assert_eq!(nearest_step(181, bar, 32, StepDiv::ThirtySecond), 2);
        assert_eq!(nearest_step(239, bar, 24, StepDiv::SixteenthTriplet), 1);
        assert_eq!(nearest_step(240, bar, 24, StepDiv::SixteenthTriplet), 2);
        // A track shorter than the pattern repeats: 8 steps in a bar of 1/16 steps.
        assert_eq!(nearest_step(240 * 9, bar, 8, sx), 1);
        // Never out of range, whatever comes in.
        for pos in [i64::MIN, -1, 0, 1, i64::MAX] {
            for (len, steps) in [(0, 0), (1, 1), (bar, 64), (u64::MAX, 255)] {
                for div in [StepDiv::Eighth, sx, StepDiv::ThirtySecond, StepDiv::SixteenthTriplet] {
                    assert!(nearest_step(pos, len, steps, div) < MAX_STEPS);
                }
            }
        }
    }

    // REQ: DRM-5, DRM-8
    #[test]
    fn record_writes_the_nearest_step_undoably() {
        let hit = |key| Step::note(key, 100, 2);
        let mut g = grid_of(HOUSE);
        // Record off: nothing written.
        assert_eq!(g.record(Role::Snare, 480, false), None);
        assert!(!g.changed());
        assert_eq!(ch(&mut g, b'R'), Some(Action::Record(true)));
        assert!(g.recording());
        // Snare a little after step 3 (0-based 2): written there, the cursor stays.
        go(&mut g, 6, 9);
        assert_eq!(g.record(Role::Snare, 480 + 100, false), Some(Action::Edited));
        assert_eq!(at(&g, Role::Snare, 2), hit(38));
        assert_eq!(g.cursor(), (6, 9));
        assert!(g.changed());
        // Again a little early: the same step, unchanged (no new undo level); with Shift, an accent.
        assert_eq!(g.record(Role::Snare, 480 - 60, false), None);
        assert_eq!(g.record(Role::Snare, 480 - 60, true), Some(Action::Edited));
        assert_eq!(
            at(&g, Role::Snare, 2),
            Step {
                flags: ACCENT,
                ..hit(38)
            }
        );
        // A hit already there keeps its velocity: the kick's soft last step (`o`).
        assert_eq!(g.record(Role::Kick, 240 * 15, false), None);
        assert_eq!(at(&g, Role::Kick, 15), Step::note(36, 60, 2));
        // A role without a track gets one; late in the bar, the next pass's first step.
        assert_eq!(g.record(Role::Cowbell, 3840 - 50, false), Some(Action::Edited));
        assert_eq!(at(&g, Role::Cowbell, 0), hit(56));
        assert_eq!(g.info().roles.last(), Some(&Role::Cowbell));
        // Undo: each recorded hit is one level.
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Cowbell, 0), Step::REST);
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Snare, 2), hit(38));
        assert_eq!(ch(&mut g, b'z'), Some(Action::Edited));
        assert_eq!(at(&g, Role::Snare, 2), Step::REST);
        assert_eq!(at(&g, Role::Snare, 4), hit(38), "the pattern's own hits stay");
        // `R` again: off.
        assert_eq!(ch(&mut g, b'R'), Some(Action::Record(false)));
        assert_eq!(g.record(Role::Snare, 0, false), None);
        assert_eq!(at(&g, Role::Snare, 0), Step::REST);
    }

    // REQ: DRM-5, DRM-8
    #[test]
    fn record_shows_rec_on_the_detail_line() {
        let mut g = grid_of(HOUSE);
        assert!(!row_text(&drawn(&g, &DMX), DETAIL_ROW).contains("REC"));
        ch(&mut g, b'R');
        let s = drawn(&g, &DMX);
        let line = row_text(&s, DETAIL_ROW);
        assert!(line.ends_with("REC"), "{line}");
        assert!(line.contains("steps 16"), "{line}");
    }

    // REQ: DRM-8
    #[test]
    fn pad_keys_play_the_roles_in_order() {
        for (i, (&k, &sk)) in PAD_KEYS.iter().zip(PAD_KEYS_SHIFTED.iter()).enumerate() {
            assert_eq!(pad_of(Key::Char(k)), Some((Role::ALL[i], false)), "{}", char::from(k));
            assert_eq!(pad_of(Key::Char(sk)), Some((Role::ALL[i], true)), "{}", char::from(sk));
            // The shifted key is what `keys.rs` gives for Shift and the same key.
            let usage = (0..=0xFF_u8).find(|&u| super::super::keys::from_usage(u, PLAIN) == Some(Key::Char(k)));
            let usage = usage.unwrap();
            assert_eq!(super::super::keys::from_usage(usage, SHIFT), Some(Key::Char(sk)));
        }
        assert_eq!(pad_of(Key::Char(b'z')), Some((Role::Kick, false)));
        assert_eq!(pad_of(Key::Char(b'a')), Some((Role::Ride, false)));
        assert_eq!(pad_of(Key::Char(b'\'')), Some((Role::Perc, false)));
        for k in [
            Key::Char(b'q'),
            Key::Char(b'1'),
            Key::Char(b' '),
            Key::Escape,
            Key::F(1),
            Key::Up,
        ] {
            assert_eq!(pad_of(k), None, "{k:?}");
        }
    }

    // REQ: DRM-8
    #[test]
    fn pads_screen_lists_every_key() {
        let mut screen = TextScreen::new();
        screen.put(23, 0, b"left over");
        let status = Status {
            missing: 1 << Role::Clave.index(),
            playing: false,
            ..DMX
        };
        draw_pads(&mut screen, &status, Some(Role::Snare));
        let header = row_text(&screen, HEADER_ROW);
        assert!(header.contains("Oberheim DMX") && header.contains("Pads") && header.contains("stopped"));
        // The mark at 2 (left) and 42 (right), the key two columns on, the role's name four after it.
        let r4 = row_text(&screen, 4);
        assert_eq!(
            (&r4[..12], r4[12..42].trim(), &r4[42..]),
            ("    z   kick", "", "  a   ride")
        );
        let r6 = row_text(&screen, 6);
        assert_eq!(
            (&r6[..13], r6[13..42].trim(), &r6[42..]),
            ("  > c   snare", "", "  d   tom_mid")
        );
        assert!(
            row_text(&screen, 11).ends_with("k   clave  (none)"),
            "{}",
            row_text(&screen, 11)
        );
        assert!(row_text(&screen, 14).ends_with("'   perc"));
        assert_eq!(row_text(&screen, 23), "");
        assert!(row_text(&screen, DETAIL_ROW).contains("Esc"));
        for row in screen.cells.iter() {
            for &c in row.iter() {
                assert!((0x20..=0x7F).contains(&c));
            }
        }
    }

    /// FNV-1a over every cell and row colour of an 80 × 30 screen (as `menu.rs`'s test).
    fn screen_hash(s: &TextScreen) -> u32 {
        let mut h: u32 = 0x811C_9DC5;
        let mut eat = |b: u8| h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        for (cells, colour) in s.cells.iter().zip(s.colours.iter()) {
            cells.iter().for_each(|&c| eat(c));
            eat(colour.fg);
            eat(colour.bg);
        }
        h
    }

    // REQ: DRM-5, DRM-8, UI-8
    #[test]
    fn the_80_by_30_screens_are_unchanged_by_the_small_layouts() {
        // Hashes of `Grid::draw`'s and `draw_pads`' output taken before the 21 × 8 layouts were added (PLAN M10.3):
        // the grid on page 1 and 2, muted, soloed and recording; the Pads screen.
        let mut got = std::vec::Vec::new();
        let mut g = grid_of(HOUSE);
        go(&mut g, 6, 15);
        got.push(screen_hash(&drawn(&g, &DMX)));
        let mut g =
            grid_of(r#"{"name": "Two pages", "steps": 32, "rows": {"kick": "X...x...x...x...x...x...x...x..o"}}"#);
        go(&mut g, 0, 20);
        ch(&mut g, b'm');
        go(&mut g, 3, 21);
        ch(&mut g, b's');
        ch(&mut g, b'R');
        got.push(screen_hash(&drawn(&g, &DMX)));
        let mut s = TextScreen::new();
        let status = Status {
            missing: 1 << Role::Clave.index(),
            playing: false,
            ..DMX
        };
        draw_pads(&mut s, &status, Some(Role::Snare));
        got.push(screen_hash(&s));
        assert_eq!(got, [0x7748_f237, 0x8992_188c, 0x35cc_066d]);
    }
}

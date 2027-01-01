## Task 032: drum grid editor, state and keys  (PLAN M8.32, REQ DRM-5)

### Goal
The editing logic of the drum machine's grid editor (SPEC §16.9) in `synth-core`, host-tested: a `Grid` that holds
the pattern being edited, a cursor (role row × step), mute/solo, and 16 levels of undo, and turns key presses into
edits or into `Action`s the firmware performs (pattern switching, saving, transport, tempo). Drawing the screen is
the next task (032b). **All the code is given below; your work is the tests**, and a script plants 25 small bugs
in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 032` in your copy of the tree.

### Read first
- SPEC §16.9 "Grid editor" (`grep -n '^### 16.9' docs/SPEC.md`, about 30 lines): the key table.
- `crates/synth-core/src/ui/keys.rs`, lines 1–37 only: `Key` and `Mods`.
- In `crates/synth-core/src/seq/pattern.rs`: `Step` (`Step::REST`, `Step::note`, `is_rest`), the flag constants
  `ACCENT`, `TIE`, `RATCHET_MASK`, `Track`, `Pattern` (`tracks`, `n_tracks`, `bars`, `steps_per_bar`, `tracks()`).
- In `crates/synth-core/src/kit/bank.rs`: `PatternInfo`, `step_of` (the step characters), `length_of`,
  `read_pattern` (your tests build patterns with it).
- `crates/synth-core/src/kit/mod.rs` lines 1–80: `Role`, `Role::ALL` (the grid's row order), `index()`, `key()`.

### Files
- Create: `crates/synth-core/src/ui/drumgrid.rs` (the code below, then your tests at its end in
  `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/ui/mod.rs`: add the line `pub mod drumgrid;` directly before `pub mod font;`.
- Your report: `docs/tasks/032-drum-grid-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/032-grid.tsv`.

### What the code does (decided for this task; SPEC §16.9 leaves it open)

| | Rule |
|---|---|
| Rows | All 21 roles in `Role::ALL` order (row 0 `kick`, 1 `kick2`, 2 `snare`, 5 `clap`, 6 `hat_c`, 7 `hat_p`, 8 `hat_o`, 11 `tom_lo`, 12 `tom_mid`, 20 `perc`). A role without a track reads as rests; the first edit that makes it a hit adds a track at the end (part `DRUM_PART`, the pattern's division and length) and pushes the role to `info.roles`. With 12 tracks that edit is refused (`None`, nothing changes). |
| Cursor | Up/Down stop at row 0 and row 20. Left/Right wrap inside the pattern's length (Left on step 0 → last step). Tab: 16 steps on, or back to page 0 at the same column when that would pass the length. Shift+Tab: 16 steps back, or from page 0 to the last page at the same column (the last step if that column is past the length). `page()` = step / 16. |
| `x`, Enter | Rest (or tie) → `Step::note(key, 100, 2)` (as the bank's `x`); hit → `Step::REST`. |
| `X` (Shift+x) | Rest → hit with `flags: ACCENT`; hit → its `ACCENT` flag toggled. |
| `o`, `1`–`9` | Velocity 60, or 14 × n (14 … 126); a rest becomes a hit with that velocity. |
| `p`, `r` | Probability 100 → 75 → 50 → 25 → 100 (from any value: > 75 → 75, 51–75 → 50, 26–50 → 25, else 100). Ratchet 1 → 2 → 3 → 4 → 1 hits (flag bits 0–1; the other flags kept). On a rest: nothing (`None`). |
| `,` `.` `<` `>` | Offset −4, +4, −1, +1, kept in −127..=127. On a rest: nothing. |
| Delete | `Key::Backspace` (keys.rs has no Delete key yet): the step → `Step::REST`. With Shift: all 64 steps of the row → rests (also those past the length), one undo level. |
| `m`, `s` | Toggle the row's mute / solo bit. Each track's `mute` = muted, or some row soloed and not this one. Not undone, not "changed" (they're not saved). |
| `+` (or `=`), `-` | The length ± 1 step to the next length `length_of` accepts for the division (16 → `+` → 18 for `"16"`, since 17 sixteenths can't be split into equal bars), 1..=64. Sets `info.steps`, every track's `len`, `bars` and `steps_per_bar`; steps past the length are kept (hidden). The cursor moves in. |
| `z` | Undo the last edit (16 levels). |
| Actions | Space `StartStop`, PageUp `PrevPattern`, PageDown `NextPattern`, Escape `Back`, Ctrl+N/C/V/S `NewPattern`/`CopyPattern`/`PastePattern`/`Save`, `[` `]` `Tempo(∓1)`, Ctrl+`[` `]` `Tempo(∓5)`, `{` `}` `Swing(∓1)`, `t` `Tap`. With Ctrl held, no other key does anything. |
| Results | Every change of the pattern or of a mute returns `Some(Action::Edited)` (the firmware copies `pattern()`); a key that changes nothing returns `None`. |
| Undo | Records, not copies: a `Pattern` is ~6.9 KB, so 16 copies would cost 110 KB of core 0's RAM. Each record is a step as it was (track, step, `Step`) or the length as it was; an edit is one record, a row clear one per step it changed. A ring of 128 records (1.5 KB) keeps at most 16 edits; when the ring is full the oldest whole edit is dropped. `load` forgets undo and `changed`, keeps the cursor (moved inside the new length) and mute/solo. |

### The code (use it as given: `dev/mutations/032-grid.tsv` finds its lines by their exact text)

#### `crates/synth-core/src/ui/drumgrid.rs` (then your `mod tests` after it)

```rust
//! The drum machine's grid editor (SPEC §16.9, PLAN M8.32, REQ DRM-5): the cursor, the edits, undo and the
//! screen's cells, host-tested. The firmware feeds keys, runs the returned `Action`s (patterns, saving, transport,
//! tempo) and copies `pattern()` to the sequencer after every `Action::Edited`. No heap, no floats.
//!
//! Rows are all 21 roles in `Role::ALL` order; a role without a track shows rests, and its first hit adds a track
//! (refused when the pattern has 12). Undo keeps small records (a step as it was, or the length as it was), not
//! copies of the pattern: a `Pattern` is ~6.9 KB, 16 copies would be 110 KB of core 0's RAM; 128 records are 1.5 KB.

use super::keys::{Key, Mods};
use crate::kit::bank::{DRUM_PART, GATE, LOUD, PatternInfo, SOFT, length_of};
use crate::kit::{ROLES, Role};
use crate::seq::pattern::{ACCENT, MAX_STEPS, MAX_TRACKS, Pattern, RATCHET_MASK, Step};

/// Steps on one page of the screen.
pub const PAGE: usize = 16;
/// Edits that `z` can undo.
pub const UNDO_LEVELS: usize = 16;
/// Undo records kept (a power of two); a row clear takes one per step it changed.
pub const UNDO_RECORDS: usize = 128;
/// Offset change of `,` and `.` (2-tick units); `<` and `>` change it by 1.
pub const OFFSET_STEP: i16 = 4;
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
    /// Ctrl+S: save the bank to the card (then call `saved`).
    Save,
    /// Escape: back to the menu (ask to save first if `changed()`).
    Back,
    /// Tempo change in BPM (`[` `]` 1, with Ctrl 5).
    Tempo(i8),
    /// Swing change in % (`{` `}`).
    Swing(i8),
    /// `t`: a tap of tap tempo.
    Tap,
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
        let role = self.role();
        let old = self.step_at(role, self.step);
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
            step: self.step as u8,
            was: old,
        });
        self.pattern.tracks[t].steps[self.step % MAX_STEPS] = new;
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
```

### Tests to add
Put these at the start of `mod tests` and use them (your tests are in the module, so they may set the private
cursor fields):

```rust
    use super::*;
    use crate::kit::bank::read_pattern;
    use crate::seq::pattern::TIE;

    const PLAIN: Mods = Mods { shift: false, ctrl: false };
    const SHIFT: Mods = Mods { shift: true, ctrl: false };
    const CTRL: Mods = Mods { shift: false, ctrl: true };

    /// kick track 0 (row 0), snare 1 (row 2), clap 2 (row 5), hat_c 3 (row 6), hat_o 4 (row 8).
    const HOUSE: &str = r#"{"name": "House 1", "bpm": 124, "swing": 54, "rows": {"kick": "X...x...x...x..o",
        "snare": "....x.......x...", "clap": "", "hat_c": "x.x.x.x.x.x.x.x3", "hat_o": "..x...x...x...x."}}"#;

    /// A grid editing one pattern object (the text inside the bank's `"patterns": [...]`).
    fn grid_of(pattern: &str) -> Grid {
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
    fn go(g: &mut Grid, row: usize, step: usize) {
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
```

Each test below gets `// REQ: DRM-5` on the line above its `#[test]`. "→ E" means the key returns
`Some(Action::Edited)`, "→ None" returns `None`. `hit` is `Step::note(36, 100, 2)` (kick).

1. `toggle_accent_and_soft_set_exact_steps`: `Grid::new()`. `x` → E; kick step 0 == `hit`; `info().roles` ==
   `[Kick]`; track 0: `n_tracks` 1, `part` `DRUM_PART`, `len` 16, `mute` false. `Enter` → E: `Step::REST`. `X` → E:
   `Step { flags: ACCENT, ..hit }`. `X` again: `hit`. `o`: `Step::note(36, 60, 2)`; `o` again → None. `go(2, 3)`, `o`:
   snare step 3 == `Step::note(38, 60, 2)`, roles `[Kick, Snare]`, track 1 `len` 16.
2. `velocity_keys_and_probability_cycle`: `Grid::new()`. `5` → E: `Step::note(36, 70, 2)`. `9`: velocity 126. `1`:
   14. `0` → None, `!` → None. `p` four times, each → E: probs `[75, 50, 25, 100]`. Set
   `g.pattern.tracks[0].steps[0].prob = 0`, `p`: 100. Set it to 60, `p`: 50. `3`: the step ==
   `Step { velocity: 42, prob: 50, ..hit }`. `go(0, 1)` (a rest): each of `p r , . < >` → None; the step stays
   `Step::REST`.
3. `ratchet_and_offset`: `Grid::new()`, `x`. `r` four times, each → E: flags `[1, 2, 3, 0]`. `X` then `r`: flags
   `ACCENT | 1`. `.`: offset 4. `,` `,`: −4. `>`: −3. `<` `<`: −5. 32 × `,`: −127, and one more `,` → None. 64 × `.`:
   127. Then `(note, velocity, gate, prob)` == `(36, 100, 2, 100)`.
4. `delete_and_clear_row`: `grid_of(HOUSE)`, `go(6, 0)`. `Backspace` → E: hat_c step 0 == `Step::REST`, step 2 ==
   `Step::note(42, 100, 2)`; `Backspace` again → None. Set track 3 step 40 = `Step::note(42, 100, 2)` and step 41 =
   `Step { flags: TIE, ..Step::REST }`; Shift+`Backspace` → E: all 64 steps of track 3 == `Step::REST`; kick step
   15 still `Step::note(36, 60, 2)`, hat_o step 2 still `Step::note(46, 100, 2)`. Shift+`Backspace` again → None.
   `go(1, 0)` (kick2, no track): Shift+`Backspace` → None, `Backspace` → None, `n_tracks` still 5.
5. `cursor_clamps_rows_and_wraps_steps`: `grid_of(HOUSE)`. `Up` → None, cursor `(0, 0)`. 30 × `Down`: `(20, 0)`.
   `Up`: `(19, 0)`. `Left` → None: `(19, 15)`. `Right`: `(19, 0)`; `Right`: `(19, 1)`. `Home`, `End`, `F12`,
   `Char(b'q')` → None each, cursor still `(19, 1)`, `changed()` false.
6. `tab_pages_through_long_patterns`: `grid_of(r#"{"steps": 40, "rows": {"kick": "x"}}"#)`: `(bars,
   steps_per_bar)` == `(4, 10)`. `Tab` four times, `(cursor().1, page())` after each: `[(16, 1), (32, 2), (0, 0),
   (16, 1)]`. `go(0, 5)`, Shift+`Tab` three times, steps `[37, 21, 5]`. `go(0, 10)`, Shift+`Tab`: `(0, 39)`.
   `go(0, 0)`, `Left`: `(39, 2)`. `go(0, 24)`, `Tab`: `(0, 8)`. Then `grid_of(HOUSE)`, `go(0, 7)`: `Tab` → `(0, 7)`,
   Shift+`Tab` → `(0, 7)`.
7. `length_steps_to_accepted_lengths_and_keeps_steps`: `grid_of(HOUSE)`, `Left` (cursor step 15). `-` → E:
   `info().steps` 15, cursor `(0, 14)`, every track in `tracks()` `len` 15, `(bars, steps_per_bar)` `(1, 15)`. `+`:
   kick step 15 still `Step::note(36, 60, 2)`. `=` → E: steps 18, every `len` 18, `(2, 9)`. 100 × `+`: steps 64,
   `(4, 16)`, one more `+` → None. 100 × `-`: steps 1, cursor `(0, 0)`, one more `-` → None. Then
   `grid_of(r#"{"steps": 12, "div": "16t", "rows": {"kick": "x"}}"#)`: `+` → steps 15; `-` `-` → 9; `go(2, 0)`, `x`:
   track 1 `len` 9.
8. `undo_puts_back_each_kind_of_edit`: `grid_of(HOUSE)`, `let before = g.pattern().tracks;`. `go(0, 1)`, then
   `x 5 p r .`; `go(6, 0)`, Shift+`Backspace`; `-`. `changed()` true. `z` → E: steps 16, every `len` 16, `(1, 16)`.
   `z`: track 3's steps == `before[3].steps`. `z`: kick step 1 offset 0 and flags 1. `z` `z`: kick step 1 ==
   `Step::note(36, 70, 2)`. `z`: `hit`. `z` → E, and now every track's `(steps, len)` equals `before`'s. `z` → None.
   `saved()`: `changed()` false; `x`: true; `load(&Pattern::new(), &PatternInfo::new())`: false, and `z` → None.
9. `undo_keeps_sixteen_levels`: `Grid::new()`; for `i in 0..20_u8` press `b'1' + i % 9`, each → E; kick velocity
   28. 16 × `z`, each → E: velocity 56; `z` → None, still 56. Then for `i in 0..16_u8` press `b'1' + i % 9` (each →
   E), 16 × `z` (each → E), and `z` → None.
10. `undo_drops_whole_old_edits_when_records_run_out`: a 64-step pattern with kick, snare and hat_c rows of 64 `x`
    (`let row = "x".repeat(64);` and `std::format!`). Shift+`Backspace` on rows 0, 2, 6 (each → E; 192 records:
    the kick clear is dropped). `z`: track 2 all `Step::note(42, 100, 2)`, track 1 all `Step::REST`. `z`: track 1 all
    `Step::note(38, 100, 2)`. `z` → None, track 0 still all rests.
11. `mute_and_solo_set_track_mutes`: `grid_of(HOUSE)`; `mutes` = the five tracks' `mute` as `[bool; 5]`. `m` → E:
    `muted(Kick)`, not `soloed(Kick)`, `[true, false, false, false, false]`, `changed()` false. `go(2, 0)`, `s`:
    `soloed(Snare)`, `[true, false, true, true, true]`. `go(8, 0)`, `s`: `[true, false, true, true, false]`.
    `go(2, 0)`, `s`: `[true, true, true, true, false]`. `go(7, 0)`, `x`: `roles[5]` == `HatP`, track 5 `mute` true.
    `go(8, 0)`, `s`; `go(0, 0)`, `m`: `[false; 5]` and track 5 false. `go(6, 0)`, `m`; then
    `g.load(&g.pattern().clone(), &g.info().clone())`: `muted(HatC)` and `[false, false, false, true, false]`.
12. `transport_and_pattern_keys_are_actions`: `grid_of(HOUSE)`, keep `before = g.pattern().tracks`. Each of the 15
    rows of "Actions" in the table above (Space, PageUp, PageDown, Escape, Ctrl+`n` `c` `v` `s`, `[` `]`, Ctrl+`[`
    `]`, Shift+`{` `}`, `t`) returns its `Some(Action::…)`. With Ctrl: `x z m + 1 p`, `Enter`, `Right` → None.
    Afterwards cursor `(0, 0)`, every track's `(steps, len, mute)` equals `before`'s, `changed()` false.
13. `twelve_tracks_then_a_hit_is_refused`: `Grid::new()`; for rows 0..12, `go(r, 3)`, `x` → E. `(n_tracks,
    roles.len())` == `(12, 12)`, `roles[11]` == `TomLo`. `go(12, 3)`: `x` → None, `7` → None, tom_mid step 3 is
    `Step::REST`. `go(11, 3)`: `x` → E, tom_lo step 3 is `Step::REST`.
14. `no_key_panics_anywhere`: a 64-step pattern whose kick and hat_c rows are the first 64 characters of
    `"x2X-o?".repeat(11)`. Keys: `Up Down Left Right PageUp PageDown Home End Enter Escape Backspace Tab F12` and
    `Char(0..=255)`. For every row 0..21, every step `(0..64).step_by(3)`, every key, every mods of `PLAIN SHIFT
    CTRL`: `go(r, s.min(info().steps − 1))`, press, then assert cursor row < 21, cursor step < `info().steps`,
    `info().steps` in 1..=64, `n_tracks` ≤ 12. Count the presses and assert 21 × 22 × 269 × 3.

### How you are checked
`dev/mutations/032-grid.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`ui::drumgrid` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run
it as often as you like: `dev/mutate.sh dev/mutations/032-grid.tsv 2>&1 | tail -30` (a few minutes). A line
`SURVIVED` names a bug your tests miss: read that line of the `.tsv` (the text before and after), find which
numbered test above should notice it, and compare your test with the list (a value or a step is probably missing).
If a test fails on the given code, your expected value or input differs from the list: re-read the item. Three
attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
Drawing the screen (task 032b), live row keys (F1–F12 and record `R`; keys.rs has no F1–F11 yet), the `a` sample
picker, a Delete key and `[ ] { }` in `keys.rs`, the firmware (saving, the sequencer's double buffer, copy/paste of
patterns: the `Action`s). Don't tick anything in PLAN.md.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 032` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/ui/drumgrid.rs crates/synth-core/src/ui/mod.rs
new-tests: 14
tests: toggle_accent_and_soft_set_exact_steps velocity_keys_and_probability_cycle ratchet_and_offset delete_and_clear_row cursor_clamps_rows_and_wraps_steps tab_pages_through_long_patterns length_steps_to_accepted_lengths_and_keeps_steps undo_puts_back_each_kind_of_edit undo_keeps_sixteen_levels undo_drops_whole_old_edits_when_records_run_out mute_and_solo_set_track_mutes transport_and_pattern_keys_are_actions twelve_tracks_then_a_hit_is_refused no_key_panics_anywhere
expect: cargo test -q -p synth-core --lib ui::drumgrid 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 14 passed; 0 failed
expect: dev/mutate.sh dev/mutations/032-grid.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

## Task 030: pattern banks  (PLAN M8.29, REQ DRM-3)

### Goal
The drum machine's pattern banks, in `synth-core` (no_std, no heap): read a bank's JSON text (SPEC §16.6) one
pattern at a time into a `seq::Pattern` (a pattern is ~6.9 KB, so the bank is never held whole), read its chains
(`"1 1 1 2 x4"`), and write a pattern back as text (for saving from the grid editor later), so that
text → `Pattern` → text gives the same text. **All the code is given below; your work is the tests**, and a script
plants 25 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 030` in your copy of the tree.

### Read first
- SPEC §16.6 "Patterns, banks and chains" (`grep -n '^### 16.6' docs/SPEC.md`, about 30 lines).
- `crates/synth-core/src/kit/mod.rs` (the `Role` enum: `name()`, `key()`, `from_name()`).
- In `crates/synth-core/src/seq/pattern.rs`: `Step` (and `Step::REST`, `Step::note`), the flag constants
  `ACCENT`, `TIE`, `RATCHET_MASK`, `StepDiv`, `Pattern` (`tracks()`, `n_tracks`, `bars`, `steps_per_bar`,
  `bpm_centi`, `swing_permille`). Nothing else: the JSON reader (`config::Reader`) is used, not changed.

### Files
- Create: `crates/synth-core/src/kit/bank.rs` (the code below, then your tests at its end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/kit/mod.rs`: add the line `pub mod bank;` and an empty line directly before the
  line `/// The number of roles (SPEC §16.2).` (if other `pub mod` lines are already there, put it with them;
  `cargo fmt` sorts them). Leave every other line as it is.
- Your report: `docs/tasks/030-pattern-bank-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/030-bank.tsv`.

### The text form (SPEC §16.6, with the rules this task settles)

```json
{ "name": "Factory",
  "patterns": [
    { "name": "House 1", "bpm": 124, "swing": 54, "steps": 16, "div": "16", "kit": "Roland TR-909",
      "rows": { "kick": "x...x...x...x...", "hat_c": "x.x.x.x.x.x.x.x." },
      "detail": { "kick": [[5, 90, 100, -3]] } } ],
  "chains": [ { "name": "Jam", "seq": "1 1 1 2 x4" } ] }
```

| Character | `Step` (key = the row's role's `key()`; hit gate `GATE` = 2, as the generator's drums) |
|---|---|
| `.` | `Step::REST` |
| `-` | `Step { flags: TIE, ..Step::REST }`: a rest marked as a tie. The player (seq/mod.rs) reads a rest with `TIE` as "end this track's tied notes"; no hit here sets `TIE`, so it plays nothing (SPEC: "no new hit"), and the `-` survives the round trip. |
| `x` | `Step::note(key, 100, 2)` |
| `X` | the same with `flags: ACCENT` (the player adds 20 velocity) |
| `o` | velocity 60 |
| `2` `3` `4` | `flags` 1, 2, 3 (ratchet bits 0–1 = hits − 1) |
| `?` | `prob: 50` |

Rules (every one is in the code below):
1. Each row becomes a `Track` on `DRUM_PART` (= the generator's `PART_DRUMS`, 0: part 1, channel 10), in the order
   of the rows, `len` = `steps`, `div` = the pattern's. A row shorter than `steps` is padded with rests (an empty row
   `""` is a track of rests); a longer one is `RowTooLong` at its first extra character. At most 12 rows
   (`TooManyRows` at the 13th row's name); a role twice is `DuplicateRole`; a name that isn't a role (exact, lower
   case) is `UnknownRole` at the name.
2. `steps` 1–64 (else `BadSteps`, also for a string or a fraction), default 16. `div` the strings `"8"` `"16"`
   `"32"` `"16t"` (else `BadDiv`, also for a number), default `"16"`.
3. The pattern's length must be what the sequencer can play: `length_of(steps, div)` finds the fewest bars (1–4)
   of equal whole sixteenths (1–16 per bar) and sets `bars` and `steps_per_bar`; none is `BadLength`, reported at
   the pattern's closing `}`. (So `"16t"` needs a multiple of 3 steps, `"8"` at most 32 steps, and 17 steps of
   `"16"` is an error.)
4. `bpm` 0 (keep) or 20–300, fractions allowed: `bpm_centi = (bpm × 100 + 0.5) as u32`. `swing` 0 (keep) or
   50–75, whole numbers: `swing_permille = swing × 10`. Else `Json(OutOfRange)`; a string is `Json(WrongType)`.
   `name` and `kit` strings of at most `NAME_MAX` (40) bytes (else `Json(TooLong)`), default empty.
5. `detail`: per role (it must have a row, else `UnknownRole`), a list of `[step, velocity, prob, offset]`, step
   1-based, velocity 1–127, prob 0–100, offset −127–127 (2-tick units), all whole numbers, on a hit (not on `.` or
   `-`). It replaces that step's velocity, prob and offset. Anything else is `BadDetail`.
6. Keys may come in any order (the reader reads a pattern's object three times: scalars, then rows, then detail);
   unknown keys are skipped at any level.
7. Errors carry line and column (from 1, as `config::ConfigError`); an error in a row's character or a chain item
   points at that character (the string's opening quote + 1 + its place).
8. **Chains** (`parse_chain`): items separated by spaces (several spaces are fine). A number 1..=patterns (at most
   3 digits) is that pattern (stored 0-based). `xN` (N 1..=64) repeats the number before it so it plays N times in
   all (`"2 x4"` = 2, 2, 2, 2); `xN` first, after another `xN`, or N = 0 is an error. At most `CHAIN_MAX` (64)
   entries. An empty chain is an error at the end of the text. Errors return the byte offset of the bad item.
   `read_chain` gives `BadChain`, also for a chain without `seq`.
9. **Writing** (`write_pattern`): the object in one fixed layout (see `HOUSE` in the tests). The character of a hit:
   ratchet first (`2`–`4`), then accent `X`, then `?` (velocity 100, prob 50), `o` (velocity 60, prob 100), else
   `x`. A hit whose velocity, prob or offset differ from what its character gives gets a `detail` entry; `"detail"`
   is written only when there is at least one. Accent together with ratchet can't be written (the accent is lost);
   nor can gate, chords, locks or tie flags on hits: those patterns don't round-trip. `bpm` is written as
   `124`, `124.5` or `124.05`; `swing` as `swing_permille / 10`. Strings escape `"` `\` and control characters
   (`\u000a`). Returns the bytes written, or `None` if the buffer is too small.

### The code (use it as given: `dev/mutations/030-bank.tsv` finds its lines by their exact text)
Copy the block into the file, add the `pub mod bank;` line, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/kit/bank.rs` (then your `mod tests` after it)

```rust
//! Pattern banks (SPEC §16.6, PLAN M8.29, REQ DRM-3): the JSON text form of drum machine patterns, read one
//! pattern at a time into a `seq::Pattern` (a pattern is ~6.9 KB: the bank is never held whole), the chains, and
//! the writer that turns a pattern back into its text (for saving from the grid editor). No heap.
//!
//! Every row becomes a `Track` on the drum part, in the order of the rows; every hit's note is the role's key.
//! The reader goes over a pattern's object three times (scalars, rows, detail), so its keys may come in any order.

use core::fmt::{self, Write};

use heapless::{String, Vec};

use super::Role;
use crate::config::{ConfigError, ErrorKind, Event, Reader};
use crate::generative::compose::PART_DRUMS;
use crate::seq::clock::STEP_TICKS;
use crate::seq::pattern::{ACCENT, MAX_STEPS, MAX_TRACKS, Pattern, RATCHET_MASK, Step, StepDiv, TIE};

/// Names of banks, patterns, kits and chains, bytes of UTF-8.
pub const NAME_MAX: usize = 40;
/// Pattern numbers in one chain (after `xN` is expanded).
pub const CHAIN_MAX: usize = 64;
/// The part the rows play: the generator's drum part (part 1, MIDI channel 10).
pub const DRUM_PART: u8 = PART_DRUMS;
/// A hit's gate, in 1/8 steps (as the generator's drums).
pub const GATE: u8 = 2;
/// Velocity of `x`, `X`, `2`–`4` and `?`; `o` is `SOFT`.
pub const LOUD: u8 = 100;
pub const SOFT: u8 = 60;

/// What went wrong.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BankErrorKind {
    /// Bad JSON, or a value of the wrong type, too long or out of range.
    Json(ErrorKind),
    /// A row or detail names no role (or, in `detail`, a role without a row).
    UnknownRole,
    /// Two rows for one role.
    DuplicateRole,
    /// More than `MAX_TRACKS` rows.
    TooManyRows,
    /// A character in a row that isn't a step character.
    BadStep,
    /// A row longer than `steps`.
    RowTooLong,
    /// `steps` outside 1–64.
    BadSteps,
    /// `div` isn't `"8"`, `"16"`, `"32"` or `"16t"`.
    BadDiv,
    /// `steps` × `div` isn't 1–4 equal bars of 1–16 sixteenths.
    BadLength,
    /// A `detail` entry that isn't `[step, vel, prob, offset]` in range, on a hit.
    BadDetail,
    /// A chain's `seq` that `parse_chain` refuses.
    BadChain,
    /// No pattern or chain with that index.
    NotFound,
}

/// An error and where it is (line and column from 1, as `config::ConfigError`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BankError {
    pub kind: BankErrorKind,
    pub line: u32,
    pub column: u32,
}

impl From<ConfigError> for BankError {
    fn from(e: ConfigError) -> Self {
        BankError {
            kind: BankErrorKind::Json(e.kind),
            line: e.line,
            column: e.column,
        }
    }
}

/// An error at the last token `r` read, `chars` characters into it.
fn at(r: &Reader, kind: BankErrorKind, chars: usize) -> BankError {
    let e = r.error(ErrorKind::WrongType);
    BankError {
        kind,
        line: e.line,
        column: e.column + chars as u32,
    }
}

/// What a pattern has besides its `Pattern`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternInfo {
    pub name: String<NAME_MAX>,
    /// The kit it was made for; empty for none.
    pub kit: String<NAME_MAX>,
    /// 1–64, each row's length.
    pub steps: u8,
    pub div: StepDiv,
    /// The role of each track, in order.
    pub roles: Vec<Role, MAX_TRACKS>,
}

impl PatternInfo {
    pub const fn new() -> Self {
        PatternInfo {
            name: String::new(),
            kit: String::new(),
            steps: 16,
            div: StepDiv::Sixteenth,
            roles: Vec::new(),
        }
    }
}

impl Default for PatternInfo {
    fn default() -> Self {
        Self::new()
    }
}

/// A chain: its name and the patterns it plays, as 0-based indices, in a loop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chain {
    pub name: String<NAME_MAX>,
    pub seq: Vec<u8, CHAIN_MAX>,
}

/// The step a character stands for (`None`: not a step character).
pub fn step_of(c: char, key: u8) -> Option<Step> {
    let hit = Step::note(key, LOUD, GATE);
    Some(match c {
        '.' => Step::REST,
        '-' => Step {
            flags: TIE,
            ..Step::REST
        },
        'x' => hit,
        'X' => Step { flags: ACCENT, ..hit },
        'o' => Step { velocity: SOFT, ..hit },
        '?' => Step { prob: 50, ..hit },
        '2' => Step { flags: 1, ..hit },
        '3' => Step { flags: 2, ..hit },
        '4' => Step { flags: 3, ..hit },
        _ => return None,
    })
}

/// The character for a step, and the velocity, probability and offset that character gives (a hit whose own
/// differ gets a `detail` entry).
pub fn char_of(s: &Step) -> (char, u8, u8, i8) {
    if s.is_rest() {
        return (if s.flags & TIE != 0 { '-' } else { '.' }, 0, 100, 0);
    }
    match (s.flags & RATCHET_MASK, s.flags & ACCENT != 0) {
        (1, _) => ('2', LOUD, 100, 0),
        (2, _) => ('3', LOUD, 100, 0),
        (3, _) => ('4', LOUD, 100, 0),
        (_, true) => ('X', LOUD, 100, 0),
        _ if s.velocity == LOUD && s.prob == 50 => ('?', LOUD, 50, 0),
        _ if s.velocity == SOFT && s.prob == 100 => ('o', SOFT, 100, 0),
        _ => ('x', LOUD, 100, 0),
    }
}

fn div_of(s: &str) -> Option<StepDiv> {
    match s {
        "8" => Some(StepDiv::Eighth),
        "16" => Some(StepDiv::Sixteenth),
        "32" => Some(StepDiv::ThirtySecond),
        "16t" => Some(StepDiv::SixteenthTriplet),
        _ => None,
    }
}

fn div_name(d: StepDiv) -> &'static str {
    match d {
        StepDiv::Eighth => "8",
        StepDiv::Sixteenth => "16",
        StepDiv::ThirtySecond => "32",
        StepDiv::SixteenthTriplet => "16t",
    }
}

/// `(bars, steps_per_bar)` for `steps` steps of `div`: the fewest bars (1–4) of equal whole sixteenths (1–16).
pub fn length_of(steps: u8, div: StepDiv) -> Option<(u8, u8)> {
    let ticks = u32::from(steps) * div.ticks();
    for bars in 1..=4_u32 {
        let bar = bars * STEP_TICKS;
        if ticks.is_multiple_of(bar) && ticks / bar <= 16 {
            return Some((bars as u8, (ticks / bar) as u8));
        }
    }
    None
}

/// Reads `seq` (`"1 1 1 2 x4"`): pattern numbers 1..=`patterns`, `xN` (N = 1..=`CHAIN_MAX`) repeating the number
/// before it so that it plays N times in all. Returns 0-based indices; `Err(byte offset)` of the bad item (or of
/// the end, for an empty chain).
pub fn parse_chain(seq: &str, patterns: usize, out: &mut Vec<u8, CHAIN_MAX>) -> Result<(), usize> {
    out.clear();
    let mut last: Option<u8> = None;
    let mut pos = 0;
    for item in seq.split(' ') {
        let start = pos;
        pos += item.len() + 1;
        if item.is_empty() {
            continue;
        }
        let (repeat, digits) = match item.strip_prefix('x') {
            Some(d) => (true, d),
            None => (false, item),
        };
        if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(start);
        }
        let n = digits.bytes().fold(0_usize, |v, b| v * 10 + usize::from(b - b'0'));
        if repeat {
            let Some(p) = last.take() else {
                return Err(start);
            };
            if !(1..=CHAIN_MAX).contains(&n) {
                return Err(start);
            }
            for _ in 1..n {
                out.push(p).map_err(|_| start)?;
            }
        } else {
            if n == 0 || n > patterns || n > 256 {
                return Err(start);
            }
            let p = (n - 1) as u8;
            out.push(p).map_err(|_| start)?;
            last = Some(p);
        }
    }
    if out.is_empty() {
        return Err(seq.len());
    }
    Ok(())
}

/// Skips the rest of a value whose first event was `first`. `false` if `first` ended the array instead.
fn skip_item(r: &mut Reader, first: Event) -> Result<bool, BankError> {
    let mut level = match first {
        Event::EndArray | Event::EndObject => return Ok(false),
        Event::BeginArray | Event::BeginObject => 1_u32,
        _ => 0,
    };
    while level > 0 {
        match r.read()? {
            Some(Event::BeginArray | Event::BeginObject) => level += 1,
            Some(Event::EndArray | Event::EndObject) => level -= 1,
            Some(_) => {}
            None => return Err(r.error(ErrorKind::UnexpectedEnd).into()),
        }
    }
    Ok(true)
}

/// The next event, which must be there.
fn next<'a>(r: &mut Reader<'a>) -> Result<Event<'a>, BankError> {
    r.read()?.ok_or_else(|| r.error(ErrorKind::UnexpectedEnd).into())
}

/// A reader just inside the top-level array `key`, or `None` if the bank has no such key.
fn list<'a>(src: &'a str, key: &str) -> Result<Option<Reader<'a>>, BankError> {
    let mut r = Reader::new(src);
    if next(&mut r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    loop {
        match next(&mut r)? {
            Event::Key(k) if k.eq_str(key) => {
                if next(&mut r)? != Event::BeginArray {
                    return Err(r.error(ErrorKind::WrongType).into());
                }
                return Ok(Some(r));
            }
            Event::Key(_) => r.skip_value()?,
            _ => return Ok(None),
        }
    }
}

/// The number of items in the top-level array `key` (0 without it).
fn count(src: &str, key: &str) -> Result<usize, BankError> {
    let Some(mut r) = list(src, key)? else {
        return Ok(0);
    };
    let mut n = 0;
    loop {
        let e = next(&mut r)?;
        if !skip_item(&mut r, e)? {
            return Ok(n);
        }
        n += 1;
    }
}

/// A reader just before item `index` of the top-level array `key`.
fn item<'a>(src: &'a str, key: &str, index: usize) -> Result<Reader<'a>, BankError> {
    let Some(mut r) = list(src, key)? else {
        return Err(at(&Reader::new(src), BankErrorKind::NotFound, 0));
    };
    for _ in 0..index {
        let e = next(&mut r)?;
        if !skip_item(&mut r, e)? {
            return Err(at(&r, BankErrorKind::NotFound, 0));
        }
    }
    let mut peek = r.clone();
    if next(&mut peek)? == Event::EndArray {
        return Err(at(&peek, BankErrorKind::NotFound, 0));
    }
    Ok(r)
}

/// Reads a string value into `out`.
fn string<const N: usize>(r: &mut Reader, out: &mut String<N>) -> Result<(), BankError> {
    match next(r)? {
        Event::Str(s) if s.decode_into(out) => Ok(()),
        Event::Str(_) => Err(r.error(ErrorKind::TooLong).into()),
        _ => Err(r.error(ErrorKind::WrongType).into()),
    }
}

/// An integer value.
fn int(r: &mut Reader) -> Result<i32, BankError> {
    match next(r)? {
        Event::Num(n) => n.as_i32().ok_or_else(|| r.error(ErrorKind::OutOfRange).into()),
        _ => Err(r.error(ErrorKind::WrongType).into()),
    }
}

/// The bank's name (empty without one).
pub fn bank_name(src: &str, out: &mut String<NAME_MAX>) -> Result<(), BankError> {
    out.clear();
    let mut r = Reader::new(src);
    if next(&mut r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    loop {
        match next(&mut r)? {
            Event::Key(k) if k.eq_str("name") => return string(&mut r, out),
            Event::Key(_) => r.skip_value()?,
            _ => return Ok(()),
        }
    }
}

/// The number of patterns in the bank.
pub fn pattern_count(src: &str) -> Result<usize, BankError> {
    count(src, "patterns")
}

/// The number of chains in the bank.
pub fn chain_count(src: &str) -> Result<usize, BankError> {
    count(src, "chains")
}

/// Reads pattern `index` (0-based) into `p` and `info`; on an error both hold part of it.
pub fn read_pattern(src: &str, index: usize, p: &mut Pattern, info: &mut PatternInfo) -> Result<(), BankError> {
    let start = item(src, "patterns", index)?;
    p.clear();
    *info = PatternInfo::new();
    for pass in 0..3 {
        let mut r = start.clone();
        if next(&mut r)? != Event::BeginObject {
            return Err(r.error(ErrorKind::WrongType).into());
        }
        while let Event::Key(key) = next(&mut r)? {
            match (pass, key.raw()) {
                (0, "name") => string(&mut r, &mut info.name)?,
                (0, "kit") => string(&mut r, &mut info.kit)?,
                (0, "bpm") => p.bpm_centi = bpm(&mut r)?,
                (0, "swing") => match int(&mut r)? {
                    s @ (0 | 50..=75) => p.swing_permille = s as u16 * 10,
                    _ => return Err(r.error(ErrorKind::OutOfRange).into()),
                },
                (0, "steps") => match int(&mut r) {
                    Ok(s @ 1..=64) => info.steps = s as u8,
                    _ => return Err(at(&r, BankErrorKind::BadSteps, 0)),
                },
                (0, "div") => match next(&mut r)? {
                    Event::Str(s) => info.div = div_of(s.raw()).ok_or_else(|| at(&r, BankErrorKind::BadDiv, 0))?,
                    _ => return Err(at(&r, BankErrorKind::BadDiv, 0)),
                },
                (1, "rows") => rows(&mut r, p, info)?,
                (2, "detail") => detail(&mut r, p, info)?,
                _ => r.skip_value()?,
            }
        }
        if pass == 0 {
            let (bars, per_bar) = length_of(info.steps, info.div).ok_or_else(|| at(&r, BankErrorKind::BadLength, 0))?;
            p.bars = bars;
            p.steps_per_bar = per_bar;
        }
    }
    Ok(())
}

/// `bpm`: 0 (keep) or 20–300, to 1/100 BPM.
fn bpm(r: &mut Reader) -> Result<u32, BankError> {
    let x = match next(r)? {
        Event::Num(n) => n.as_f32(),
        _ => return Err(r.error(ErrorKind::WrongType).into()),
    };
    if x == 0.0 || (20.0..=300.0).contains(&x) {
        Ok((x * 100.0 + 0.5) as u32)
    } else {
        Err(r.error(ErrorKind::OutOfRange).into())
    }
}

/// The `rows` object: one track per row.
fn rows(r: &mut Reader, p: &mut Pattern, info: &mut PatternInfo) -> Result<(), BankError> {
    if next(r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    loop {
        let Event::Key(k) = next(r)? else {
            return Ok(());
        };
        let role = Role::from_name(k.raw()).ok_or_else(|| at(r, BankErrorKind::UnknownRole, 0))?;
        if info.roles.contains(&role) {
            return Err(at(r, BankErrorKind::DuplicateRole, 0));
        }
        if info.roles.push(role).is_err() {
            return Err(at(r, BankErrorKind::TooManyRows, 0));
        }
        let Event::Str(text) = next(r)? else {
            return Err(r.error(ErrorKind::WrongType).into());
        };
        let mut steps = [Step::REST; MAX_STEPS];
        for (i, c) in text.raw().chars().enumerate() {
            if i >= usize::from(info.steps) {
                return Err(at(r, BankErrorKind::RowTooLong, i + 1));
            }
            steps[i] = step_of(c, role.key()).ok_or_else(|| at(r, BankErrorKind::BadStep, i + 1))?;
        }
        let t = p
            .add_track(DRUM_PART, info.div, &steps)
            .ok_or_else(|| at(r, BankErrorKind::TooManyRows, 0))?;
        t.len = info.steps;
    }
}

/// The `detail` object: `[step (1-based), velocity 1–127, probability 0–100, offset −127–127]` per hit.
fn detail(r: &mut Reader, p: &mut Pattern, info: &PatternInfo) -> Result<(), BankError> {
    if next(r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    loop {
        let Event::Key(k) = next(r)? else {
            return Ok(());
        };
        let track = Role::from_name(k.raw())
            .and_then(|role| info.roles.iter().position(|&x| x == role))
            .ok_or_else(|| at(r, BankErrorKind::UnknownRole, 0))?;
        if next(r)? != Event::BeginArray {
            return Err(at(r, BankErrorKind::BadDetail, 0));
        }
        loop {
            match next(r)? {
                Event::EndArray => break,
                Event::BeginArray => {}
                _ => return Err(at(r, BankErrorKind::BadDetail, 0)),
            }
            let mut v = [0_i32; 4];
            for x in v.iter_mut() {
                *x = int(r).map_err(|_| at(r, BankErrorKind::BadDetail, 0))?;
            }
            if next(r)? != Event::EndArray {
                return Err(at(r, BankErrorKind::BadDetail, 0));
            }
            let [step, vel, prob, offset] = v;
            let ok = (1..=i32::from(info.steps)).contains(&step)
                && (1..=127).contains(&vel)
                && (0..=100).contains(&prob)
                && (-127..=127).contains(&offset);
            let s = p
                .tracks
                .get_mut(track)
                .and_then(|t| t.steps.get_mut((step - 1) as usize));
            match s {
                Some(s) if ok && !s.is_rest() => {
                    s.velocity = vel as u8;
                    s.prob = prob as u8;
                    s.offset = offset as i8;
                }
                _ => return Err(at(r, BankErrorKind::BadDetail, 0)),
            }
        }
    }
}

/// Reads chain `index` (0-based); its numbers must name patterns of this bank.
pub fn read_chain(src: &str, index: usize, chain: &mut Chain) -> Result<(), BankError> {
    let patterns = pattern_count(src)?;
    let mut r = item(src, "chains", index)?;
    *chain = Chain::default();
    if next(&mut r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    loop {
        match next(&mut r)? {
            Event::Key(k) if k.eq_str("name") => string(&mut r, &mut chain.name)?,
            Event::Key(k) if k.eq_str("seq") => match next(&mut r)? {
                Event::Str(s) => parse_chain(s.raw(), patterns, &mut chain.seq)
                    .map_err(|i| at(&r, BankErrorKind::BadChain, i + 1))?,
                _ => return Err(r.error(ErrorKind::WrongType).into()),
            },
            Event::Key(_) => r.skip_value()?,
            _ => break,
        }
    }
    if chain.seq.is_empty() {
        return Err(at(&r, BankErrorKind::BadChain, 0));
    }
    Ok(())
}

/// Writes into a byte buffer; fails when it is full.
struct Out<'b> {
    buf: &'b mut [u8],
    len: usize,
}

impl Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// A JSON string: `"` and `\` escaped, control characters as `\u00XX`.
fn quoted(o: &mut Out, s: &str) -> fmt::Result {
    o.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' | '\\' => write!(o, "\\{c}")?,
            c if c < ' ' => write!(o, "\\u{:04x}", u32::from(c))?,
            c => o.write_char(c)?,
        }
    }
    o.write_char('"')
}

/// Writes `p` and `info` as one pattern object of a bank (text form, rows) into `out`; returns the bytes written,
/// `None` if `out` is too small. Row `i` is `info.roles[i]` and track `i`.
pub fn write_pattern(p: &Pattern, info: &PatternInfo, out: &mut [u8]) -> Option<usize> {
    let mut o = Out { buf: out, len: 0 };
    write_into(&mut o, p, info).ok()?;
    Some(o.len)
}

fn write_into(o: &mut Out, p: &Pattern, info: &PatternInfo) -> fmt::Result {
    let steps = usize::from(info.steps).min(MAX_STEPS);
    o.write_str("{\"name\": ")?;
    quoted(o, &info.name)?;
    write!(o, ", \"bpm\": {}", p.bpm_centi / 100)?;
    match p.bpm_centi % 100 {
        0 => {}
        f if f % 10 == 0 => write!(o, ".{}", f / 10)?,
        f => write!(o, ".{f:02}")?,
    }
    write!(
        o,
        ", \"swing\": {}, \"steps\": {steps}, \"div\": ",
        p.swing_permille / 10
    )?;
    quoted(o, div_name(info.div))?;
    o.write_str(", \"kit\": ")?;
    quoted(o, &info.kit)?;
    o.write_str(",\n \"rows\": {")?;
    let mut details = 0;
    for (i, role) in info.roles.iter().enumerate() {
        o.write_str(if i == 0 { "\n  " } else { ",\n  " })?;
        write!(o, "\"{}\": \"", role.name())?;
        for k in 0..steps {
            let s = p.tracks().get(i).map_or(Step::REST, |t| t.steps[k]);
            let (c, vel, prob, offset) = char_of(&s);
            o.write_char(c)?;
            if !s.is_rest() && (s.velocity, s.prob, s.offset) != (vel, prob, offset) {
                details += 1;
            }
        }
        o.write_char('"')?;
    }
    o.write_char('}')?;
    if details > 0 {
        o.write_str(",\n \"detail\": {")?;
        let mut first_role = true;
        for (i, role) in info.roles.iter().enumerate() {
            let Some(t) = p.tracks().get(i) else { break };
            let mut first = true;
            for (k, s) in t.steps.iter().enumerate().take(steps) {
                let (_, vel, prob, offset) = char_of(s);
                if s.is_rest() || (s.velocity, s.prob, s.offset) == (vel, prob, offset) {
                    continue;
                }
                if first {
                    o.write_str(if first_role { "" } else { ", " })?;
                    write!(o, "\"{}\": [", role.name())?;
                    first_role = false;
                } else {
                    o.write_str(", ")?;
                }
                first = false;
                write!(o, "[{}, {}, {}, {}]", k + 1, s.velocity, s.prob, s.offset)?;
            }
            if !first {
                o.write_char(']')?;
            }
        }
        o.write_char('}')?;
    }
    o.write_char('}')
}
```

### Tests to add
Every test has `// REQ: DRM-3` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test as a string (raw strings `r#"..."#` are easiest); no files. Exact values
everywhere: these are bytes, steps and positions, not measurements. Write a `Step` you expect as in the table above,
e.g. `Step { flags: ACCENT, ..Step::note(38, 100, 2) }`, and compare whole steps with `assert_eq!`.

**At the end of `bank.rs`, `#[cfg(test)] mod tests`**: start with these helpers, as given. `read(pat)` puts one
pattern's text into a bank where it starts on **line 2, column 1**, so the column of an error is the place of the
character in your pattern string + 1 (count from 1).

```rust
    use super::*;
    use crate::seq::pattern::NO_NOTE;

    /// A bank named "Test" holding `pats`, the first on line 2 (so a column is the place in the pattern's text + 1).
    fn bank_of(pats: &[&str]) -> std::string::String {
        std::format!("{{\"name\": \"Test\", \"patterns\": [\n{}\n]}}", pats.join(",\n"))
    }

    fn read(pat: &str) -> Result<(Pattern, PatternInfo), BankError> {
        let (mut p, mut info) = (Pattern::new(), PatternInfo::new());
        read_pattern(&bank_of(&[pat]), 0, &mut p, &mut info).map(|_| (p, info))
    }

    /// The error reading `pat`: (kind, line, column).
    fn err(pat: &str) -> (BankErrorKind, u32, u32) {
        let e = read(pat).expect_err("an error");
        (e.kind, e.line, e.column)
    }

    fn write(p: &Pattern, info: &PatternInfo) -> std::string::String {
        let mut buf = [0_u8; 2048];
        let n = write_pattern(p, info, &mut buf).expect("fits");
        std::string::String::from_utf8(buf[..n].to_vec()).expect("UTF-8")
    }

    fn assert_same(a: &Pattern, b: &Pattern) {
        assert_eq!((a.bars, a.steps_per_bar, a.bpm_centi), (b.bars, b.steps_per_bar, b.bpm_centi));
        assert_eq!((a.swing_permille, a.n_tracks), (b.swing_permille, b.n_tracks));
        for (x, y) in a.tracks().iter().zip(b.tracks()) {
            assert_eq!((x.part, x.len, x.div, x.mute), (y.part, y.len, y.div, y.mute));
            assert_eq!(x.steps, y.steps);
        }
    }

    const HOUSE: &str = r#"{"name": "House 1", "bpm": 124.5, "swing": 54, "steps": 16, "div": "16", "kit": "Roland TR-909",
 "rows": {
  "kick": "X...x...x...x..o",
  "clap": "....x.......x...",
  "hat_c": "x.x.x.x.x.x.x3x?",
  "hat_o": "..x-..x-..x-..x-"},
 "detail": {"kick": [[5, 90, 100, 0]], "hat_c": [[3, 100, 100, -4], [16, 100, 50, 3]]}}"#;
```

`HOUSE` is exactly what `write_pattern` writes (the rows start with two spaces, `"rows"` and `"detail"` with one).

The tests (12):

1. `every_step_character`: `read(r#"{"steps": 9, "rows": {"snare": ".-xXo234?"}}"#)`: `info.roles` is `[Role::Snare]`,
   `n_tracks` 1; track 0 has `(part, len, div, mute)` = `(0, 9, StepDiv::Sixteenth, false)`; its steps 0..9 are, in
   order, the nine steps of the table with key 38 (`.` `-` `x` `X` `o` `2` `3` `4` `?`); `ratchet()` of steps 5, 6, 7
   is 2, 3, 4; steps 9.. are all `Step::REST`; step 1 has `note == NO_NOTE` and `velocity == 0`. Of the 128 ASCII
   characters exactly 9 give `step_of(c, 36) != None`; `step_of('x', 42)` has note 42.
2. `short_rows_are_padded_and_long_rows_are_errors`: `{"steps": 8, "rows": {"kick": "x.x", "rim": ""}}`: track 0
   `len` 8, steps 0..3 = hit, rest, hit (key 36), the rest all `Step::REST`; track 1 (rim) `len` 8, part 0, all
   rests. `{"steps": 4, "rows": {"kick": "x..."}}` is fine; `{"steps": 4, "rows": {"kick": "x...x"}}` →
   `(RowTooLong, 2, 36)`; `{"rows": {"kick": "x...x...x...x...x"}}` (17 characters, default 16 steps) →
   `(RowTooLong, 2, 36)`.
3. `scalars_become_pattern_fields`:
   - `{"name": "House 1", "bpm": 124, "swing": 54, "steps": 16, "div": "16", "kit": "Roland TR-909", "rows": {}}` →
     name `"House 1"`, kit `"Roland TR-909"`, `(bpm_centi, swing_permille, bars, steps_per_bar)` =
     `(12_400, 540, 1, 16)`, `info.steps` 16, `info.div` Sixteenth, `n_tracks` 0.
   - `bpm_centi`: `{"bpm": 124.5, "swing": 75}` → 12_450; `{"bpm": 300}` → 30_000; `{"bpm": 99.99}` → 9_999.
     `{"bpm": 20, "swing": 50}` → `swing_permille` 500.
   - `{}` → `(0, 0, 1, 16)` as above, steps 16, div Sixteenth, name and kit `""`.
   - `Json(ErrorKind::OutOfRange)` for `{"bpm": 19.9}`, `{"bpm": 301}`, `{"bpm": -1}`, `{"swing": 49}`,
     `{"swing": 76}`, `{"swing": 54.5}`; `{"bpm": "fast"}` → `Json(ErrorKind::WrongType)` (compare the kind only).
   - For each div, `{"steps": 12, "div": "<div>", "rows": {"kick": "x"}}` → `info.div`, the track's `div`, `bars`,
     `steps_per_bar`: `"8"` → Eighth, 2, 12; `"16"` → Sixteenth, 1, 12; `"32"` → ThirtySecond, 1, 6; `"16t"` →
     SixteenthTriplet, 1, 8.
   - `length_of`: (16, Sixteenth) → `Some((1, 16))`; (32, Sixteenth) → `Some((2, 16))`; (24, Sixteenth) →
     `Some((2, 12))`; (64, Sixteenth) → `Some((4, 16))`; (17, Sixteenth) → `None`; (32, Eighth) → `Some((4, 16))`;
     (33, Eighth) → `None`; (2, ThirtySecond) → `Some((1, 1))`; (1, ThirtySecond) → `None`; (64, ThirtySecond) →
     `Some((2, 16))`; (3, SixteenthTriplet) → `Some((1, 2))`; (16, SixteenthTriplet) → `None`.
4. `detail_sets_velocity_probability_and_offset`:
   - `{"steps": 8, "rows": {"kick": "x.x.o...", "hat_c": "x3xxxxxx"},` newline
     ` "detail": {"hat_c": [[2, 90, 75, -3], [8, 127, 0, 127]], "kick": [[5, 1, 100, -127]]}}`: hat_c step 1 =
     `Step { velocity: 90, prob: 75, offset: -3, flags: 2, ..Step::note(42, 100, 2) }`; hat_c step 7 = velocity 127,
     prob 0, offset 127 (key 42); kick step 4 = velocity 1, offset −127 (key 36, prob 100); kick step 0 unchanged.
   - With the start `{"steps": 8, "rows": {"kick": "x-x.o..."}, "detail": ` and then each of these and `}`, the kind
     is `BadDetail`: `{"kick": [[0, 100, 100, 0]]}`, `[[9, 100, 100, 0]]` (past `steps`), `[[2, 100, 100, 0]]` (on
     `-`), `[[4, 100, 100, 0]]` (on `.`), `[[1, 0, 100, 0]]`, `[[1, 128, 100, 0]]`, `[[1, 100, 101, 0]]`,
     `[[1, 100, 100, 128]]`, `[[1, 100, 100, -128]]`, `[[1, 100, 100]]`, `[[1, 100, 100, 0, 0]]`,
     `[1, 100, 100, 0]` (not nested), `[[1, 100, 100, 0.5]]` (each inside `{"kick": …}`). And `UnknownRole` for
     `{"snare": [[1, 100, 100, 0]]}` (no snare row) and `{"bass": [[1, 100, 100, 0]]}`.
5. `three_patterns_are_read_by_index`: `src = bank_of(&[a, b, c])` with
   a = `{"name": "One", "steps": 4, "rows": {"kick": "x...", "snare": "..x.", "hat_c": "xxxx"}}`,
   b = `{"rows": {"clap": "...x...."}, "steps": 8, "follow": {"a": [1, {"b": 2}]}, "name": "Two"}`,
   c = `{"name": "Three", "rows": {"ride": "x"}, "extra": [[], {}]}`.
   `pattern_count(&src)` → `Ok(3)`; `bank_name` gives `"Test"`. With **one** `Pattern` and one `PatternInfo` reused,
   read index 2, then 0, then 1, each `Ok(())`: (name, `roles.len()`, `n_tracks`, last role, `info.steps`, last
   track's `len`) = ("Three", 1, 1, Ride, 16, 16), ("One", 3, 3, HatC, 4, 4), ("Two", 1, 1, Clap, 8, 8). After the
   last, track 0 step 3 = `Step::note(39, 100, 2)`. Index 3 → `(NotFound, 5, 1)`. `{"name": "Empty", "chains": []}`
   has `pattern_count` 0 and index 0 is `NotFound`; `{"patterns": []}` has 0.
6. `chains_repeat_with_xn`: `parse_chain` (patterns = 2 unless said): `"1 1 1 2 x4"` → `[0, 0, 0, 1, 1, 1, 1]`;
   `"3 x1 1"` (3) → `[2, 0]`; `"  2   1 "` → `[1, 0]`; `"2 x64"` → 64 entries, all 1. A bank
   `{"patterns": [{}, {}, {}],` newline ` "chains": [{"name": "Jam", "seq": "1 1 1 2 x4"}, {"seq": "3 x2 1", "name": "B", "loop": true}]}`:
   `chain_count` 2; `read_chain` 0 → name "Jam", seq `[0, 0, 0, 1, 1, 1, 1]`; 1 → "B", `[2, 2, 0]`; 2 → `NotFound`.
   `chain_count(r#"{"patterns": []}"#)` → `Ok(0)`.
7. `bad_chains_are_errors`: `parse_chain(seq, 3, ..)` → `Err(offset)`: `""` 0, `"   "` 3, `"x2 1"` 0, `"1 x0"` 2,
   `"1 x2 x2"` 5, `"1 4"` 2, `"0"` 0, `"1a"` 0, `"1 x"` 2, `"1 x65"` 2, `"1 x64 2"` 6, `"1000"` 0, `"-1"` 0, `"1,2"` 0.
   In the bank `"{\"patterns\": [{}, {}],\n \"chains\": [{\"seq\": \"1 2 3\"}, {\"name\": \"no seq\"}]}"`,
   `read_chain` 0 → `(BadChain, 2, 26)` (the `3`), and 1 → kind `BadChain`.
8. `text_pattern_text_round_trip`: `read(HOUSE)`: track 2 step 15 = `Step { prob: 50, offset: 3, ..Step::note(42, 100, 2) }`,
   track 3 step 3 = `Step { flags: TIE, ..Step::REST }`. `write` of it equals `HOUSE`; reading that again gives the
   same pattern (`assert_same`) and an equal `PatternInfo`. Then the same pattern spelled differently:
   ```
   {"detail": {"hat_c": [[16, 100, 50, 3], [3, 100, 100, -4]], "kick": [[16, 60, 100, 0], [5, 90, 100, 0]]},
    "rows": {"kick": "X...x...x...x..x", "clap": "....x.......x", "hat_c": "x.x.x.x.x.x.x3xo",
     "hat_o": "..x-..x-..x-..x-"},
    "kit": "Roland TR-909", "div": "16", "swing": 54, "bpm": 124.50, "name": "House 1", "steps": 16}
   ```
   reads to the same pattern (`assert_same` with the first) and writes exactly `HOUSE`.
9. `a_pattern_from_code_is_written_in_rows`: `p = Pattern::new()`, `bpm_centi` 12_005, one track
   `p.add_track(DRUM_PART, StepDiv::Eighth, &[s0, s1, s2, s3])` with s0 = `Step { prob: 50, offset: 2, ..Step::note(36, 100, 2) }`,
   s1 = `Step { prob: 30, ..Step::note(36, 60, 2) }`, s2 = `Step { flags: ACCENT | 1, ..Step::note(36, 100, 2) }`,
   s3 = `Step { flags: ACCENT, velocity: 110, ..Step::note(36, 100, 2) }`. Info: steps 4, div Eighth, roles
   `[Kick, Cowbell]` (cowbell has no track: a row of rests), name `A "b" \ c` followed by a newline. `write` gives
   exactly (as a Rust string literal):
   `"{\"name\": \"A \\\"b\\\" \\\\ c\\u000a\", \"bpm\": 120.05, \"swing\": 0, \"steps\": 4, \"div\": \"8\", \"kit\": \"\",\n \"rows\": {\n  \"kick\": \"?x2X\",\n  \"cowbell\": \"....\"},\n \"detail\": {\"kick\": [[1, 100, 50, 2], [2, 60, 30, 0], [4, 110, 100, 0]]}}"`.
   Reading that back: name equal to the original, `bpm_centi` 12_005, `n_tracks` 2, track 0 step 0 equal to s0.
   `write_pattern` into a buffer of exactly that text's length → `Some(len)`; one byte shorter → `None`.
   Then with a new `PatternInfo` (steps 1, no roles) and the same `p` with `swing_permille` 667, for `bpm_centi`
   0, 12_000, 12_050, 9_999 the text is
   `{"name": "", "bpm": <B>, "swing": 66, "steps": 1, "div": "16", "kit": "",` newline ` "rows": {}}` with B = `0`,
   `120`, `120.5`, `99.99`. Finally add the role Kick to that info: the text is the same with B = `99.99` but
   ending in ` "rows": {` newline `  "kick": "?"},` newline ` "detail": {"kick": [[1, 100, 50, 2]]}}`.
10. `row_errors_have_line_and_column`: `{"rows": {"kick": "x", "bass": "x"}}` → `(UnknownRole, 2, 24)`;
    `{"rows": {"Kick": "x"}}` → `(UnknownRole, 2, 11)`; `{"rows": {"kick": "x", "kick": "x"}}` →
    `(DuplicateRole, 2, 24)`; `{"rows": {"kick": "x.Y."}}` → `(BadStep, 2, 22)`; `{"rows": {"kick": "x. ."}}` →
    `(BadStep, 2, 22)`; `{"rows": {"kick": 1}}` → kind `Json(WrongType)`. Twelve rows (kick, snare, rim, clap,
    hat_c, hat_o, crash, ride, tom_lo, tom_hi, cowbell, clave, each `"x"`) give `n_tracks` 12; with a 13th,
    `"perc": "x"`, the error is `TooManyRows` on line 2 at the column of `"perc"`'s opening quote (build the text with
    `format!` and work the column out from its length; don't type it by hand).
11. `steps_div_and_length_errors_have_line_and_column`: `{"steps": 0}`, `{"steps": 65}`, `{"steps": "16"}`,
    `{"steps": 16.5}` → `(BadSteps, 2, 11)`; `{"steps": 1}` and `{"steps": 64}` are fine;
    `{"name": "a", "div": "12"}` → `(BadDiv, 2, 22)`; `{"div": 16}` and `{"div": "16T"}` → `(BadDiv, 2, 9)`;
    `{"steps": 17, "rows": {}}` → `(BadLength, 2, 25)`; `{"div": "16t"}` → `(BadLength, 2, 14)`.
12. `json_errors_and_long_names`: `read_pattern("[1]", 0, ..)` → `(Json(WrongType), 1, 1)`;
    `{"name": "a",}` → `(Json(UnexpectedChar), 2, 14)`; `pattern_count(r#"{"patterns": {}}"#)` → kind
    `Json(WrongType)`; `pattern_count(r#"{"patterns": [{}, {]}"#)` → kind `Json(UnexpectedChar)`. A name and a kit
    of 40 `n`s read (lengths 40, 40); a name of 41 → `(Json(TooLong), 2, 10)`; `{"kit": 909}` → kind
    `Json(WrongType)`. `bank_name(r#"{"name": 7}"#, ..)` → kind `Json(WrongType)`; `bank_name` of
    `{"patterns": []}` → `Ok(())` and an empty name.

### How you are checked
`dev/mutations/030-bank.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`kit::bank` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it
as often as you like: `dev/mutate.sh dev/mutations/030-bank.tsv 2>&1 | tail -30` (it takes a few minutes). A line
`SURVIVED` names a bug your tests miss: read that line of the `.tsv` (the text before and after), find which
numbered test above should notice it, and compare your test with the list (a value or an input is probably
missing). If a test fails on the given code, your expected value or input differs from the list above: re-read the
item. Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
The factory bank (`patterns/factory/`), `synth-host make-assets`, `follow_kit`, writing a whole bank (its name and
chains) or saving to the card, the grid editor, playing a chain. Don't tick anything in PLAN.md: M8.29 also wants the
factory bank.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 030` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/mod.rs crates/synth-core/src/kit/bank.rs
new-tests: 12
tests: every_step_character short_rows_are_padded_and_long_rows_are_errors scalars_become_pattern_fields detail_sets_velocity_probability_and_offset three_patterns_are_read_by_index chains_repeat_with_xn bad_chains_are_errors text_pattern_text_round_trip a_pattern_from_code_is_written_in_rows row_errors_have_line_and_column steps_div_and_length_errors_have_line_and_column json_errors_and_long_names
expect: cargo test -q -p synth-core --lib kit::bank 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 12 passed; 0 failed
expect: dev/mutate.sh dev/mutations/030-bank.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

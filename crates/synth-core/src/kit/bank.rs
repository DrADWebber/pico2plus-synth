// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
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

/// Pattern `index`'s name (0-based; empty without one), without reading the pattern: the board shows names where it
/// has no room for a `Pattern` (PLAN M8.30).
pub fn pattern_name(src: &str, index: usize, out: &mut String<NAME_MAX>) -> Result<(), BankError> {
    out.clear();
    let mut r = item(src, "patterns", index)?;
    if next(&mut r)? != Event::BeginObject {
        return Err(r.error(ErrorKind::WrongType).into());
    }
    while let Event::Key(key) = next(&mut r)? {
        if key.raw() == "name" {
            return string(&mut r, out);
        }
        r.skip_value()?;
    }
    Ok(())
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

/// Where pattern `index`'s object is in `src` (its first byte and just past it), or, for `index` = the pattern count,
/// where a new one goes (an empty range just after the last one, or inside an empty array) and what goes before it.
fn pattern_span(src: &str, index: usize) -> Result<(usize, usize, &'static str), BankError> {
    let Some(mut r) = list(src, "patterns")? else {
        return Err(at(&Reader::new(src), BankErrorKind::NotFound, 0));
    };
    let mut last_end = None;
    let mut n = 0;
    loop {
        let e = next(&mut r)?;
        let start = r.token_start();
        if !skip_item(&mut r, e)? {
            if n != index {
                return Err(at(&r, BankErrorKind::NotFound, 0));
            }
            return Ok(match last_end {
                Some(end) => (end, end, ",\n  "),
                None => (start, start, ""),
            });
        }
        if n == index {
            return Ok((start, r.offset(), ""));
        }
        last_end = Some(r.offset());
        n += 1;
    }
}

/// Puts `p` and `info` (as [`write_pattern`] writes them) as pattern `index` (0-based) of the bank text in
/// `buf[..len]`: in place of the pattern there, or after the last one when `index` is the pattern count (the grid
/// editor's edits and new patterns, PLAN M8.32). The rest of the text stays byte for byte; `buf[len..]` is the room
/// to grow into. Returns the new length. On an error (`NotFound`: `index` past the count; `Json(TooLong)`: no room;
/// the text's own error) `buf[..len]` is unchanged.
pub fn put_pattern(
    buf: &mut [u8],
    len: usize,
    index: usize,
    p: &Pattern,
    info: &PatternInfo,
) -> Result<usize, BankError> {
    let len = len.min(buf.len());
    let fail = |kind| BankError {
        kind,
        line: 0,
        column: 0,
    };
    let (a, b, before) = {
        let src = buf
            .get(..len)
            .and_then(|t| core::str::from_utf8(t).ok())
            .ok_or(fail(BankErrorKind::Json(ErrorKind::BadUtf8)))?;
        pattern_span(src, index)?
    };
    // The new text goes into the room first (nothing changes if it doesn't fit), then is turned in before the tail
    // and moved down over the old object.
    let room = buf.get_mut(len..).unwrap_or(&mut []);
    let no_room = fail(BankErrorKind::Json(ErrorKind::TooLong));
    let pre = before.len();
    room.get_mut(..pre).ok_or(no_room)?.copy_from_slice(before.as_bytes());
    let n = pre + write_pattern(p, info, room.get_mut(pre..).unwrap_or(&mut [])).ok_or(no_room)?;
    let moved = buf.get_mut(b..len + n).ok_or(no_room)?;
    moved.rotate_left(len - b);
    buf.copy_within(b..len + n, a);
    Ok(len + n - (b - a))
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

#[cfg(test)]
mod tests {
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
        assert_eq!(
            (a.bars, a.steps_per_bar, a.bpm_centi),
            (b.bars, b.steps_per_bar, b.bpm_centi)
        );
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

    // REQ: DRM-3
    #[test]
    fn pattern_names_without_the_pattern() {
        let src = bank_of(&[
            HOUSE,
            r#"{"steps": 4, "rows": {"kick": "x..."}}"#,
            r#"{"rows": {}, "name": "Fill 1"}"#,
        ]);
        let mut name = String::new();
        pattern_name(&src, 0, &mut name).unwrap();
        assert_eq!(name.as_str(), "House 1");
        pattern_name(&src, 1, &mut name).unwrap();
        assert_eq!(name.as_str(), "");
        pattern_name(&src, 2, &mut name).unwrap();
        assert_eq!(name.as_str(), "Fill 1");
        assert_eq!(
            pattern_name(&src, 3, &mut name).unwrap_err().kind,
            BankErrorKind::NotFound
        );
    }

    // REQ: DRM-3
    #[test]
    fn every_step_character() {
        let (p, info) = read(r#"{"steps": 9, "rows": {"snare": ".-xXo234?"}}"#).unwrap();
        assert_eq!(info.roles.as_slice(), &[Role::Snare]);
        assert_eq!(p.n_tracks, 1);
        let t = &p.tracks()[0];
        assert_eq!((t.part, t.len, t.div, t.mute), (0, 9, StepDiv::Sixteenth, false));
        let hit = Step::note(38, 100, 2);
        let want = [
            Step::REST,
            Step {
                flags: TIE,
                ..Step::REST
            },
            hit,
            Step { flags: ACCENT, ..hit },
            Step { velocity: 60, ..hit },
            Step { flags: 1, ..hit },
            Step { flags: 2, ..hit },
            Step { flags: 3, ..hit },
            Step { prob: 50, ..hit },
        ];
        assert_eq!(t.steps[..9], want);
        assert_eq!(
            [t.steps[5].ratchet(), t.steps[6].ratchet(), t.steps[7].ratchet()],
            [2, 3, 4]
        );
        assert!(t.steps[9..].iter().all(|s| *s == Step::REST));
        assert_eq!((t.steps[1].note, t.steps[1].velocity), (NO_NOTE, 0));
        // Nothing else is a step character.
        let n = (0_u8..128).filter(|&b| step_of(char::from(b), 36).is_some()).count();
        assert_eq!(n, 9);
        assert_eq!(step_of('x', 42).map(|s| s.note), Some(42));
    }

    // REQ: DRM-3
    #[test]
    fn short_rows_are_padded_and_long_rows_are_errors() {
        let (p, _) = read(r#"{"steps": 8, "rows": {"kick": "x.x", "rim": ""}}"#).unwrap();
        let t = &p.tracks()[0];
        assert_eq!(t.len, 8);
        assert_eq!(
            t.steps[..3],
            [Step::note(36, 100, 2), Step::REST, Step::note(36, 100, 2)]
        );
        assert!(t.steps[3..].iter().all(|s| *s == Step::REST));
        let rim = &p.tracks()[1];
        assert_eq!((rim.len, rim.part), (8, 0));
        assert!(rim.steps.iter().all(|s| *s == Step::REST));
        // A row as long as `steps` is fine; one more character is an error at that character.
        assert!(read(r#"{"steps": 4, "rows": {"kick": "x..."}}"#).is_ok());
        assert_eq!(
            err(r#"{"steps": 4, "rows": {"kick": "x...x"}}"#),
            (BankErrorKind::RowTooLong, 2, 36)
        );
        assert_eq!(
            err(r#"{"rows": {"kick": "x...x...x...x...x"}}"#),
            (BankErrorKind::RowTooLong, 2, 36)
        );
    }

    // REQ: DRM-3
    #[test]
    fn scalars_become_pattern_fields() {
        let (p, info) = read(
            r#"{"name": "House 1", "bpm": 124, "swing": 54, "steps": 16, "div": "16", "kit": "Roland TR-909", "rows": {}}"#,
        )
        .unwrap();
        assert_eq!((info.name.as_str(), info.kit.as_str()), ("House 1", "Roland TR-909"));
        assert_eq!(
            (p.bpm_centi, p.swing_permille, p.bars, p.steps_per_bar),
            (12_400, 540, 1, 16)
        );
        assert_eq!((info.steps, info.div, p.n_tracks), (16, StepDiv::Sixteenth, 0));
        assert_eq!(read(r#"{"bpm": 124.5, "swing": 75}"#).unwrap().0.bpm_centi, 12_450);
        assert_eq!(read(r#"{"bpm": 20, "swing": 50}"#).unwrap().0.swing_permille, 500);
        assert_eq!(read(r#"{"bpm": 300}"#).unwrap().0.bpm_centi, 30_000);
        assert_eq!(read(r#"{"bpm": 99.99}"#).unwrap().0.bpm_centi, 9_999);
        // Nothing given: 16 sixteenths, keep tempo and swing, no name, no kit.
        let (p, info) = read("{}").unwrap();
        assert_eq!((p.bpm_centi, p.swing_permille, p.bars, p.steps_per_bar), (0, 0, 1, 16));
        assert_eq!(
            (info.steps, info.div, info.name.as_str(), info.kit.as_str()),
            (16, StepDiv::Sixteenth, "", "")
        );
        // Ranges: bpm 0 or 20–300; swing 0 or 50–75, whole numbers.
        let range = BankErrorKind::Json(ErrorKind::OutOfRange);
        for bad in [
            r#"{"bpm": 19.9}"#,
            r#"{"bpm": 301}"#,
            r#"{"bpm": -1}"#,
            r#"{"swing": 49}"#,
            r#"{"swing": 76}"#,
        ] {
            assert_eq!(err(bad).0, range, "{bad}");
        }
        assert_eq!(err(r#"{"swing": 54.5}"#).0, range);
        assert_eq!(err(r#"{"bpm": "fast"}"#).0, BankErrorKind::Json(ErrorKind::WrongType));
        // The four divisions, 12 steps each, and the length they make.
        for (div, want, bars, per_bar) in [
            ("8", StepDiv::Eighth, 2, 12),
            ("16", StepDiv::Sixteenth, 1, 12),
            ("32", StepDiv::ThirtySecond, 1, 6),
            ("16t", StepDiv::SixteenthTriplet, 1, 8),
        ] {
            let text = std::format!(r#"{{"steps": 12, "div": "{div}", "rows": {{"kick": "x"}}}}"#);
            let (p, info) = read(&text).unwrap();
            assert_eq!(
                (info.div, p.tracks()[0].div, p.bars, p.steps_per_bar),
                (want, want, bars, per_bar),
                "{div}"
            );
        }
        for (steps, div, want) in [
            (16, StepDiv::Sixteenth, Some((1, 16))),
            (32, StepDiv::Sixteenth, Some((2, 16))),
            (24, StepDiv::Sixteenth, Some((2, 12))),
            (64, StepDiv::Sixteenth, Some((4, 16))),
            (17, StepDiv::Sixteenth, None),
            (32, StepDiv::Eighth, Some((4, 16))),
            (33, StepDiv::Eighth, None),
            (2, StepDiv::ThirtySecond, Some((1, 1))),
            (1, StepDiv::ThirtySecond, None),
            (64, StepDiv::ThirtySecond, Some((2, 16))),
            (3, StepDiv::SixteenthTriplet, Some((1, 2))),
            (16, StepDiv::SixteenthTriplet, None),
        ] {
            assert_eq!(length_of(steps, div), want, "{steps} {div:?}");
        }
    }

    // REQ: DRM-3
    #[test]
    fn detail_sets_velocity_probability_and_offset() {
        let (p, _) = read(
            r#"{"steps": 8, "rows": {"kick": "x.x.o...", "hat_c": "x3xxxxxx"},
 "detail": {"hat_c": [[2, 90, 75, -3], [8, 127, 0, 127]], "kick": [[5, 1, 100, -127]]}}"#,
        )
        .unwrap();
        let (kick, hat) = (&p.tracks()[0], &p.tracks()[1]);
        assert_eq!(
            hat.steps[1],
            Step {
                velocity: 90,
                prob: 75,
                offset: -3,
                flags: 2,
                ..Step::note(42, 100, 2)
            }
        );
        assert_eq!(
            hat.steps[7],
            Step {
                velocity: 127,
                prob: 0,
                offset: 127,
                ..Step::note(42, 100, 2)
            }
        );
        assert_eq!(
            kick.steps[4],
            Step {
                velocity: 1,
                offset: -127,
                ..Step::note(36, 100, 2)
            }
        );
        assert_eq!(kick.steps[0], Step::note(36, 100, 2));
        let rows = r#"{"steps": 8, "rows": {"kick": "x-x.o..."}, "detail": "#;
        for bad in [
            r#"{"kick": [[0, 100, 100, 0]]}"#,
            r#"{"kick": [[9, 100, 100, 0]]}"#,
            r#"{"kick": [[2, 100, 100, 0]]}"#,
            r#"{"kick": [[4, 100, 100, 0]]}"#,
            r#"{"kick": [[1, 0, 100, 0]]}"#,
            r#"{"kick": [[1, 128, 100, 0]]}"#,
            r#"{"kick": [[1, 100, 101, 0]]}"#,
            r#"{"kick": [[1, 100, 100, 128]]}"#,
            r#"{"kick": [[1, 100, 100, -128]]}"#,
            r#"{"kick": [[1, 100, 100]]}"#,
            r#"{"kick": [[1, 100, 100, 0, 0]]}"#,
            r#"{"kick": [1, 100, 100, 0]}"#,
            r#"{"kick": [[1, 100, 100, 0.5]]}"#,
        ] {
            let text = std::format!("{rows}{bad}}}");
            assert_eq!(err(&text).0, BankErrorKind::BadDetail, "{bad}");
        }
        for bad in [r#"{"snare": [[1, 100, 100, 0]]}"#, r#"{"bass": [[1, 100, 100, 0]]}"#] {
            let text = std::format!("{rows}{bad}}}");
            assert_eq!(err(&text).0, BankErrorKind::UnknownRole, "{bad}");
        }
    }

    // REQ: DRM-3
    #[test]
    fn three_patterns_are_read_by_index() {
        let src = bank_of(&[
            r#"{"name": "One", "steps": 4, "rows": {"kick": "x...", "snare": "..x.", "hat_c": "xxxx"}}"#,
            r#"{"rows": {"clap": "...x...."}, "steps": 8, "follow": {"a": [1, {"b": 2}]}, "name": "Two"}"#,
            r#"{"name": "Three", "rows": {"ride": "x"}, "extra": [[], {}]}"#,
        ]);
        assert_eq!(pattern_count(&src), Ok(3));
        let mut name = String::new();
        assert_eq!(bank_name(&src, &mut name), Ok(()));
        assert_eq!(name.as_str(), "Test");
        let (mut p, mut info) = (Pattern::new(), PatternInfo::new());
        // The same Pattern and info for every read: nothing of the one before is left.
        for (i, want, n, role, len) in [
            (2, "Three", 1, Role::Ride, 16),
            (0, "One", 3, Role::HatC, 4),
            (1, "Two", 1, Role::Clap, 8),
        ] {
            assert_eq!(read_pattern(&src, i, &mut p, &mut info), Ok(()));
            assert_eq!(
                (info.name.as_str(), info.roles.len(), p.n_tracks),
                (want, n, n as u8),
                "{i}"
            );
            assert_eq!(
                (info.roles[n - 1], info.steps, p.tracks()[n - 1].len),
                (role, len, len),
                "{i}"
            );
        }
        assert_eq!(p.tracks()[0].steps[3], Step::note(39, 100, 2));
        let e = read_pattern(&src, 3, &mut p, &mut info).unwrap_err();
        assert_eq!((e.kind, e.line, e.column), (BankErrorKind::NotFound, 5, 1));
        // A bank without patterns.
        let empty = r#"{"name": "Empty", "chains": []}"#;
        assert_eq!(pattern_count(empty), Ok(0));
        assert_eq!(
            read_pattern(empty, 0, &mut p, &mut info).unwrap_err().kind,
            BankErrorKind::NotFound
        );
        assert_eq!(pattern_count(r#"{"patterns": []}"#), Ok(0));
    }

    // REQ: DRM-3
    #[test]
    fn chains_repeat_with_xn() {
        let mut v = Vec::new();
        assert_eq!(parse_chain("1 1 1 2 x4", 2, &mut v), Ok(()));
        assert_eq!(v.as_slice(), &[0, 0, 0, 1, 1, 1, 1]);
        assert_eq!(parse_chain("3 x1 1", 3, &mut v), Ok(()));
        assert_eq!(v.as_slice(), &[2, 0]);
        assert_eq!(parse_chain("  2   1 ", 2, &mut v), Ok(()));
        assert_eq!(v.as_slice(), &[1, 0]);
        assert_eq!(parse_chain("2 x64", 2, &mut v), Ok(()));
        assert_eq!((v.len(), v[0], v[63]), (64, 1, 1));
        let src = r#"{"patterns": [{}, {}, {}],
 "chains": [{"name": "Jam", "seq": "1 1 1 2 x4"}, {"seq": "3 x2 1", "name": "B", "loop": true}]}"#;
        assert_eq!(chain_count(src), Ok(2));
        let mut c = Chain::default();
        assert_eq!(read_chain(src, 0, &mut c), Ok(()));
        assert_eq!((c.name.as_str(), c.seq.as_slice()), ("Jam", &[0, 0, 0, 1, 1, 1, 1][..]));
        assert_eq!(read_chain(src, 1, &mut c), Ok(()));
        assert_eq!((c.name.as_str(), c.seq.as_slice()), ("B", &[2, 2, 0][..]));
        assert_eq!(read_chain(src, 2, &mut c).unwrap_err().kind, BankErrorKind::NotFound);
        assert_eq!(chain_count(r#"{"patterns": []}"#), Ok(0));
    }

    // REQ: DRM-3
    #[test]
    fn bad_chains_are_errors() {
        let mut v = Vec::new();
        for (seq, at) in [
            ("", 0),
            ("   ", 3),
            ("x2 1", 0),
            ("1 x0", 2),
            ("1 x2 x2", 5),
            ("1 4", 2),
            ("0", 0),
            ("1a", 0),
            ("1 x", 2),
            ("1 x65", 2),
            ("1 x64 2", 6),
            ("1000", 0),
            ("-1", 0),
            ("1,2", 0),
        ] {
            assert_eq!(parse_chain(seq, 3, &mut v), Err(at), "{seq:?}");
        }
        // In a bank: the column of the bad item (the string's quote + 1 + its offset).
        let src = "{\"patterns\": [{}, {}],\n \"chains\": [{\"seq\": \"1 2 3\"}, {\"name\": \"no seq\"}]}";
        let mut c = Chain::default();
        let e = read_chain(src, 0, &mut c).unwrap_err();
        assert_eq!((e.kind, e.line, e.column), (BankErrorKind::BadChain, 2, 26));
        assert_eq!(read_chain(src, 1, &mut c).unwrap_err().kind, BankErrorKind::BadChain);
    }

    // REQ: DRM-3
    #[test]
    fn text_pattern_text_round_trip() {
        let (p, info) = read(HOUSE).unwrap();
        assert_eq!(
            p.tracks()[2].steps[15],
            Step {
                prob: 50,
                offset: 3,
                ..Step::note(42, 100, 2)
            }
        );
        assert_eq!(
            p.tracks()[3].steps[3],
            Step {
                flags: TIE,
                ..Step::REST
            }
        );
        let text = write(&p, &info);
        assert_eq!(text, HOUSE);
        let (q, info2) = read(&text).unwrap();
        assert_same(&p, &q);
        assert_eq!(info, info2);
        // Other spellings of the same pattern come out in the one form above.
        let (r, info3) = read(
            r#"{"detail": {"hat_c": [[16, 100, 50, 3], [3, 100, 100, -4]], "kick": [[16, 60, 100, 0], [5, 90, 100, 0]]},
 "rows": {"kick": "X...x...x...x..x", "clap": "....x.......x", "hat_c": "x.x.x.x.x.x.x3xo",
  "hat_o": "..x-..x-..x-..x-"},
 "kit": "Roland TR-909", "div": "16", "swing": 54, "bpm": 124.50, "name": "House 1", "steps": 16}"#,
        )
        .unwrap();
        assert_same(&p, &r);
        assert_eq!(write(&r, &info3), HOUSE);
    }

    // REQ: DRM-3
    #[test]
    fn a_pattern_from_code_is_written_in_rows() {
        let mut p = Pattern::new();
        p.bpm_centi = 12_005;
        p.add_track(
            DRUM_PART,
            StepDiv::Eighth,
            &[
                Step {
                    prob: 50,
                    offset: 2,
                    ..Step::note(36, 100, 2)
                },
                Step {
                    prob: 30,
                    ..Step::note(36, 60, 2)
                },
                Step {
                    flags: ACCENT | 1,
                    ..Step::note(36, 100, 2)
                },
                Step {
                    flags: ACCENT,
                    velocity: 110,
                    ..Step::note(36, 100, 2)
                },
            ],
        );
        let mut info = PatternInfo::new();
        info.steps = 4;
        info.div = StepDiv::Eighth;
        info.roles.extend([Role::Kick, Role::Cowbell]);
        info.name.push_str("A \"b\" \\ c\n").unwrap();
        let want = "{\"name\": \"A \\\"b\\\" \\\\ c\\u000a\", \"bpm\": 120.05, \"swing\": 0, \"steps\": 4, \"div\": \
                    \"8\", \"kit\": \"\",\n \"rows\": {\n  \"kick\": \"?x2X\",\n  \"cowbell\": \"....\"},\n \
                    \"detail\": {\"kick\": [[1, 100, 50, 2], [2, 60, 30, 0], [4, 110, 100, 0]]}}";
        assert_eq!(write(&p, &info), want);
        let (q, back) = read(want).unwrap();
        assert_eq!(
            (back.name.as_str(), q.bpm_centi, q.n_tracks),
            ("A \"b\" \\ c\n", 12_005, 2)
        );
        assert_eq!(q.tracks()[0].steps[0], p.tracks()[0].steps[0]);
        // Exactly the bytes it needs, no more.
        let mut buf = [0_u8; 512];
        assert_eq!(write_pattern(&p, &info, &mut buf[..want.len()]), Some(want.len()));
        assert_eq!(write_pattern(&p, &info, &mut buf[..want.len() - 1]), None);
        // Tempo decimals, no detail and no rows.
        let mut info = PatternInfo::new();
        info.steps = 1;
        for (centi, bpm) in [(0, "0"), (12_000, "120"), (12_050, "120.5"), (9_999, "99.99")] {
            p.bpm_centi = centi;
            p.swing_permille = 667;
            let want = std::format!(
                "{{\"name\": \"\", \"bpm\": {bpm}, \"swing\": 66, \"steps\": 1, \"div\": \"16\", \"kit\": \"\",\n \"rows\": {{}}}}"
            );
            assert_eq!(write(&p, &info), want);
        }
        // One row of one step: exactly one detail entry.
        info.roles.extend([Role::Kick]);
        let want = "{\"name\": \"\", \"bpm\": 99.99, \"swing\": 66, \"steps\": 1, \"div\": \"16\", \"kit\": \"\",\n \
                    \"rows\": {\n  \"kick\": \"?\"},\n \"detail\": {\"kick\": [[1, 100, 50, 2]]}}";
        assert_eq!(write(&p, &info), want);
    }

    // REQ: DRM-3
    #[test]
    fn row_errors_have_line_and_column() {
        assert_eq!(
            err(r#"{"rows": {"kick": "x", "bass": "x"}}"#),
            (BankErrorKind::UnknownRole, 2, 24)
        );
        assert_eq!(err(r#"{"rows": {"Kick": "x"}}"#), (BankErrorKind::UnknownRole, 2, 11));
        assert_eq!(
            err(r#"{"rows": {"kick": "x", "kick": "x"}}"#),
            (BankErrorKind::DuplicateRole, 2, 24)
        );
        assert_eq!(err(r#"{"rows": {"kick": "x.Y."}}"#), (BankErrorKind::BadStep, 2, 22));
        assert_eq!(err(r#"{"rows": {"kick": "x. ."}}"#), (BankErrorKind::BadStep, 2, 22));
        assert_eq!(
            err(r#"{"rows": {"kick": 1}}"#).0,
            BankErrorKind::Json(ErrorKind::WrongType)
        );
        // Twelve rows are fine, the 13th is an error at its name.
        let names = [
            "kick", "snare", "rim", "clap", "hat_c", "hat_o", "crash", "ride", "tom_lo", "tom_hi", "cowbell",
        ];
        let mut rows = std::string::String::from("{\"rows\": {");
        for n in names {
            rows += &std::format!("\"{n}\": \"x\", ");
        }
        let twelve = std::format!("{rows}\"clave\": \"x\"}}}}");
        assert_eq!(read(&twelve).unwrap().0.n_tracks, 12);
        let at = rows.len() as u32 + 15;
        let thirteen = std::format!("{rows}\"clave\": \"x\", \"perc\": \"x\"}}}}");
        assert_eq!(err(&thirteen), (BankErrorKind::TooManyRows, 2, at));
    }

    // REQ: DRM-3
    #[test]
    fn steps_div_and_length_errors_have_line_and_column() {
        assert_eq!(err(r#"{"steps": 0}"#), (BankErrorKind::BadSteps, 2, 11));
        assert_eq!(err(r#"{"steps": 65}"#), (BankErrorKind::BadSteps, 2, 11));
        assert_eq!(err(r#"{"steps": "16"}"#), (BankErrorKind::BadSteps, 2, 11));
        assert_eq!(err(r#"{"steps": 16.5}"#), (BankErrorKind::BadSteps, 2, 11));
        assert!(read(r#"{"steps": 1}"#).is_ok());
        assert!(read(r#"{"steps": 64}"#).is_ok());
        assert_eq!(err(r#"{"name": "a", "div": "12"}"#), (BankErrorKind::BadDiv, 2, 22));
        assert_eq!(err(r#"{"div": 16}"#), (BankErrorKind::BadDiv, 2, 9));
        assert_eq!(err(r#"{"div": "16T"}"#), (BankErrorKind::BadDiv, 2, 9));
        // A length the sequencer can't play: at the pattern's closing brace.
        assert_eq!(err(r#"{"steps": 17, "rows": {}}"#), (BankErrorKind::BadLength, 2, 25));
        assert_eq!(err(r#"{"div": "16t"}"#), (BankErrorKind::BadLength, 2, 14));
    }

    // REQ: DRM-3
    #[test]
    fn json_errors_and_long_names() {
        let e = read_pattern("[1]", 0, &mut Pattern::new(), &mut PatternInfo::new()).unwrap_err();
        assert_eq!(
            (e.kind, e.line, e.column),
            (BankErrorKind::Json(ErrorKind::WrongType), 1, 1)
        );
        assert_eq!(
            err(r#"{"name": "a",}"#),
            (BankErrorKind::Json(ErrorKind::UnexpectedChar), 2, 14)
        );
        assert_eq!(
            pattern_count(r#"{"patterns": {}}"#).unwrap_err().kind,
            BankErrorKind::Json(ErrorKind::WrongType)
        );
        assert_eq!(
            pattern_count(r#"{"patterns": [{}, {]}"#).unwrap_err().kind,
            BankErrorKind::Json(ErrorKind::UnexpectedChar)
        );
        let forty = "n".repeat(40);
        let (_, info) = read(&std::format!(r#"{{"name": "{forty}", "kit": "{forty}"}}"#)).unwrap();
        assert_eq!((info.name.len(), info.kit.len()), (40, 40));
        let long = std::format!(r#"{{"name": "{forty}n"}}"#);
        assert_eq!(err(&long), (BankErrorKind::Json(ErrorKind::TooLong), 2, 10));
        assert_eq!(err(r#"{"kit": 909}"#).0, BankErrorKind::Json(ErrorKind::WrongType));
        let mut name = String::new();
        let e = bank_name(r#"{"name": 7}"#, &mut name).unwrap_err();
        assert_eq!(e.kind, BankErrorKind::Json(ErrorKind::WrongType));
        assert_eq!(bank_name(r#"{"patterns": []}"#, &mut name), Ok(()));
        assert_eq!(name.as_str(), "");
    }

    /// A bank of three patterns and a chain, as a buffer with `room` bytes to spare; its length.
    fn bank_buf(room: usize) -> (std::vec::Vec<u8>, usize) {
        let src = r#"{"name": "Test",
  "patterns": [
    {"name": "One", "steps": 4, "rows": {"kick": "x...", "snare": "..x."}},
    {"name": "Two", "steps": 8, "rows": {"clap": "...x...."}},
    {"name": "Three", "rows": {"ride": "x"}}
  ],
  "chains": [{"name": "All", "seq": "1 2 3 x2"}] }"#;
        let mut buf = src.as_bytes().to_vec();
        buf.resize(src.len() + room, 0);
        (buf, src.len())
    }

    fn text(buf: &[u8], len: usize) -> &str {
        core::str::from_utf8(&buf[..len]).expect("UTF-8")
    }

    fn read_at(src: &str, i: usize) -> (Pattern, PatternInfo) {
        let (mut p, mut info) = (Pattern::new(), PatternInfo::new());
        read_pattern(src, i, &mut p, &mut info).expect("reads");
        (p, info)
    }

    // REQ: DRM-5
    #[test]
    fn a_pattern_is_put_in_place_of_its_old_text_and_the_rest_is_kept() {
        let (mut buf, len) = bank_buf(4096);
        let old = std::string::String::from(text(&buf, len));
        let (mut p, mut info) = read_at(&old, 1);
        // The grid's edit: a kick on step 1 of pattern 2, which had only a clap.
        info.roles.push(Role::Kick).unwrap();
        let mut kick = [Step::REST; 8];
        kick[0] = Step::note(36, LOUD, GATE);
        p.add_track(DRUM_PART, StepDiv::Sixteenth, &kick).unwrap();
        let n = put_pattern(&mut buf, len, 1, &p, &info).expect("fits");
        let new = text(&buf, n);
        let (back, back_info) = read_at(new, 1);
        assert_same(&back, &p);
        assert_eq!(back_info, info);
        // The patterns before and after, the chain and the bank's name: as they were, text and all.
        for i in [0, 2] {
            let (a, ai) = read_at(&old, i);
            let (b, bi) = read_at(new, i);
            assert_same(&a, &b);
            assert_eq!(ai, bi);
        }
        assert_eq!(pattern_count(new), Ok(3));
        assert_eq!(chain_count(new), Ok(1));
        let start = old.find("{\"name\": \"Two\"").unwrap();
        assert_eq!(new[..start], old[..start]);
        let tail = old.find(",\n    {\"name\": \"Three\"").unwrap();
        assert!(new.ends_with(&old[tail..]));
    }

    // REQ: DRM-5
    #[test]
    fn a_new_pattern_goes_after_the_last_and_into_an_empty_bank() {
        let (mut buf, len) = bank_buf(4096);
        let (p, mut info) = read_at(text(&buf, len), 0);
        info.name = String::try_from("One +").unwrap();
        let n = put_pattern(&mut buf, len, 3, &p, &info).expect("fits");
        let new = text(&buf, n);
        assert_eq!(pattern_count(new), Ok(4));
        let (back, back_info) = read_at(new, 3);
        assert_same(&back, &p);
        assert_eq!(back_info.name.as_str(), "One +");
        assert_eq!(read_at(new, 2).1.name.as_str(), "Three");
        // Past the count: refused, the text as it was.
        let before = buf.clone();
        let e = put_pattern(&mut buf, n, 5, &p, &info).unwrap_err();
        assert_eq!(e.kind, BankErrorKind::NotFound);
        assert_eq!(buf, before);
        // An empty bank gets its first pattern.
        let empty = br#"{"name": "E", "patterns": []}"#;
        let mut buf = empty.to_vec();
        buf.resize(empty.len() + 2048, 0);
        let n = put_pattern(&mut buf, empty.len(), 0, &p, &info).expect("fits");
        assert_eq!(pattern_count(text(&buf, n)), Ok(1));
        assert_same(&read_at(text(&buf, n), 0).0, &p);
    }

    // REQ: DRM-5
    #[test]
    fn without_room_nothing_changes() {
        let (mut buf, len) = bank_buf(20);
        let (p, info) = read_at(text(&buf, len), 0);
        let before = buf.clone();
        for i in [0, 3] {
            let e = put_pattern(&mut buf, len, i, &p, &info).unwrap_err();
            assert_eq!(e.kind, BankErrorKind::Json(ErrorKind::TooLong));
        }
        assert_eq!(buf[..len], before[..len]);
        // The same pattern written back in place fits in the old room: a shorter text is fine too.
        let (mut buf, len) = bank_buf(200);
        let n = put_pattern(&mut buf, len, 2, &Pattern::new(), &PatternInfo::new()).expect("fits");
        assert_eq!(pattern_count(text(&buf, n)), Ok(3));
        assert_eq!(read_at(text(&buf, n), 2).0.n_tracks, 0);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Kit maps (SPEC §16.3, §16.4, PLAN M8.28, REQ DRM-1): which WAV file of a kit folder plays each role.
//!
//! `KitMap::map_by_name` chooses the files from their names (SPEC §16.4); `KitMap::parse_into` reads a map file
//! (`/synth/kits/maps/<kit>.json`, SPEC §16.3) with `config.rs`'s JSON reader, and `KitMap::write_json` writes one.
//! No heap: every string has a stated maximum length and every list a maximum count.

use core::fmt::{self, Write};

use heapless::{String, Vec};

use super::{ROLES, Role};
use crate::config::{BufferFull, ConfigError, ErrorKind, Event, JsonStr, Reader};

/// `name`, bytes.
pub const NAME_MAX: usize = 48;
/// `source` and `folder`, bytes.
pub const PATH_MAX: usize = 128;
/// A file's path relative to `folder` (`"Bassdrums/LinnKick01.wav"`), bytes.
pub const FILE_MAX: usize = 48;
/// Alternates kept per role.
pub const ALTS_MAX: usize = 4;
/// Unmapped files kept.
pub const UNMAPPED_MAX: usize = 32;
/// Files `map_by_name` looks at; the ones after are ignored.
pub const FILES_MAX: usize = 640;
/// Tokens of one name that are looked at.
const TOKENS_MAX: usize = 12;

/// A file's path relative to the kit's folder.
pub type FileName = String<FILE_MAX>;

/// One kit: a file per role, the alternates, level, pan and tune per role, and the files no role took.
#[derive(Clone, PartialEq, Debug)]
pub struct KitMap {
    pub name: String<NAME_MAX>,
    pub source: String<PATH_MAX>,
    pub folder: String<PATH_MAX>,
    /// The file of each role, at `Role::index()`; empty: the role is silent.
    pub roles: [FileName; ROLES],
    /// The other candidates for each role.
    pub alts: [Vec<FileName, ALTS_MAX>; ROLES],
    /// dB, LEVEL_MIN..=LEVEL_MAX (0: as recorded).
    pub level: [f32; ROLES],
    /// -1 (left) ..= 1 (right).
    pub pan: [f32; ROLES],
    /// Semitones.
    pub tune: [i8; ROLES],
    pub unmapped: Vec<FileName, UNMAPPED_MAX>,
}

const NO_FILE: FileName = String::new();
const NO_ALTS: Vec<FileName, ALTS_MAX> = Vec::new();

impl Default for KitMap {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Mapping by name (SPEC §16.4)

/// Where the files of a rule go: a role (`Role as u8`), or one of `FAMILIES` (`ROLES as u8 + n`).
const KICKS: u8 = ROLES as u8;
const SNARES: u8 = KICKS + 1;
const TOMS: u8 = KICKS + 2;
const CONGAS: u8 = KICKS + 3;

/// A family's files fill its roles in order (the first free one); the rest go to the first role's alternates.
static FAMILIES: [&[Role]; 4] = [
    &[Role::Kick, Role::Kick2],
    &[Role::Snare, Role::Snare2],
    &[Role::TomHi, Role::TomMid, Role::TomLo],
    &[Role::CongaHi, Role::CongaLo],
];
static ALL: [Role; ROLES] = Role::ALL;

/// A name matches when one of its tokens is in `any` and (unless `with` is empty) one is in `with`.
struct Rule {
    to: u8,
    any: &'static [&'static str],
    with: &'static [&'static str],
}

const fn rule(to: u8, any: &'static [&'static str], with: &'static [&'static str]) -> Rule {
    Rule { to, any, with }
}

const fn one(role: Role) -> u8 {
    role as u8
}

/// The keyword table: the first rule that matches wins.
static RULES: [Rule; 25] = [
    rule(one(Role::HatP), &["pedal", "hhp"], &[]),
    rule(one(Role::HatP), &["hat"], &["p"]),
    rule(one(Role::HatO), &["open", "oh", "ohh"], &[]),
    rule(one(Role::HatO), &["hat"], &["o"]),
    rule(one(Role::HatC), &["closed", "ch", "chh", "hat", "hh"], &[]),
    rule(KICKS, &["kick", "bassdrum", "bd"], &[]),
    rule(KICKS, &["bass"], &["drum"]),
    rule(one(Role::Rim), &["rim", "rimshot", "side", "sidestick", "rs"], &[]),
    rule(SNARES, &["snare", "snaredrum", "sd"], &[]),
    rule(one(Role::Clap), &["clap", "cp"], &[]),
    rule(one(Role::Crash), &["crash", "cymbal", "cy"], &[]),
    rule(one(Role::Ride), &["ride"], &[]),
    rule(one(Role::TomHi), &["tom"], &["hi", "high", "h"]),
    rule(one(Role::TomMid), &["tom"], &["mid", "m"]),
    rule(one(Role::TomLo), &["tom"], &["lo", "low", "l", "floor"]),
    rule(TOMS, &["tom"], &[]),
    rule(one(Role::Perc), &["agogo"], &[]),
    rule(one(Role::Cowbell), &["cowbell", "cowbel", "cow", "bell", "cb"], &[]),
    rule(one(Role::Clave), &["clave", "claves", "cl"], &[]),
    rule(one(Role::Shaker), &["cabasa", "shaker", "maracas", "shk"], &[]),
    rule(one(Role::Tamb), &["tamb", "tambourine", "tamborine"], &[]),
    rule(one(Role::CongaHi), &["conga"], &["hi", "high", "h"]),
    rule(one(Role::CongaLo), &["conga"], &["lo", "low", "l"]),
    rule(CONGAS, &["conga"], &[]),
    rule(
        one(Role::Perc),
        &["block", "bongo", "triangle", "timbale", "timb", "perc", "percussion"],
        &[],
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sep,
    Digit,
    Upper,
    Lower,
}

fn kind(c: u8) -> Kind {
    match c {
        b' ' | b'-' | b'_' | b'.' => Kind::Sep,
        b'0'..=b'9' => Kind::Digit,
        b'A'..=b'Z' => Kind::Upper,
        _ => Kind::Lower,
    }
}

/// Splits `s` at spaces, `-`, `_` and `.`, between letters and digits, before an upper-case letter that follows a
/// lower-case one, and before the last capital of a run of capitals followed by a lower-case letter
/// (`DMXKick01` → `DMX` `Kick` `01`). Empty tokens are skipped; tokens after `TOKENS_MAX` are dropped.
fn tokens(s: &str) -> Vec<&str, TOKENS_MAX> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        let here = kind(c);
        let prev = if i > start {
            b.get(i - 1).map(|&p| kind(p))
        } else {
            None
        };
        let next = b.get(i + 1).map(|&n| kind(n));
        let cut = match (prev, here) {
            (_, Kind::Sep) => true,
            (None, _) => false,
            (Some(Kind::Digit), Kind::Digit) => false,
            (Some(Kind::Digit), _) | (Some(_), Kind::Digit) => true,
            (Some(Kind::Lower), Kind::Upper) => true,
            (Some(Kind::Upper), Kind::Upper) => next == Some(Kind::Lower),
            _ => false,
        };
        if cut {
            if let Some(t) = s.get(start..i).filter(|t| !t.is_empty()) {
                let _ = out.push(t);
            }
            start = if here == Kind::Sep { i + 1 } else { i };
        }
    }
    if let Some(t) = s.get(start..).filter(|t| !t.is_empty()) {
        let _ = out.push(t);
    }
    out
}

fn has(tokens: &[&str], words: &[&str]) -> bool {
    tokens.iter().any(|t| words.iter().any(|w| t.eq_ignore_ascii_case(w)))
}

/// The first rule that matches `tokens`.
fn classify(tokens: &[&str]) -> Option<u8> {
    RULES
        .iter()
        .find(|r| has(tokens, r.any) && (r.with.is_empty() || has(tokens, r.with)))
        .map(|r| r.to)
}

/// A folder's token without one final `s` (`Bassdrums` → `Bassdrum`), when it is longer than 2 bytes.
fn singular(t: &str) -> &str {
    if t.len() > 2 && (t.ends_with('s') || t.ends_with('S')) {
        t.get(..t.len() - 1).unwrap_or(t)
    } else {
        t
    }
}

/// Words that mark a processed copy of a hit (`TR606Kick_OD`, `Bassdrum Gated`): it sorts after the plain ones.
const VARIANTS: [&str; 8] = [
    "od",
    "overdrive",
    "dist",
    "distorted",
    "gated",
    "reverse",
    "reversed",
    "fx",
];

/// One file that matched a rule, with its sort key.
#[derive(Clone, Copy)]
struct Cand {
    to: u8,
    generic: bool,
    variant: bool,
    number: u32,
    file: u16,
}

/// What `path` (relative to the kit's folder) is: its rule's target, whether its name starts with the machine's
/// words, whether it has a `VARIANTS` word, and its number (the last token of digits, 0 without one).
fn classify_file(path: &str, machine: &[&str]) -> Option<(u8, bool, bool, u32)> {
    let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
    let folder = folder.rsplit_once('/').map_or(folder, |(_, f)| f);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut t = tokens(stem);
    let mut lead = 0;
    while lead < t.len() && t.get(lead).is_some_and(|w| has(machine, &[*w])) {
        lead += 1;
    }
    let rest = t.get(lead..).unwrap_or(&[]);
    let variant = has(rest, &VARIANTS);
    let number = rest
        .iter()
        .rev()
        .find(|w| w.bytes().all(|c| c.is_ascii_digit()))
        .map_or(0, |w| {
            w.bytes()
                .fold(0_u32, |n, c| n.saturating_mul(10).saturating_add(u32::from(c - b'0')))
        });
    let to = match classify(rest) {
        Some(to) => to,
        None => {
            t = tokens(folder);
            for w in t.iter_mut() {
                *w = singular(w);
            }
            classify(&t)?
        }
    };
    Some((to, lead > 0, variant, number))
}

/// The roles a target fills, in order.
fn targets(to: u8) -> &'static [Role] {
    let i = usize::from(to);
    match FAMILIES.get(i.wrapping_sub(ROLES)) {
        Some(f) => f,
        None => ALL.get(i..=i).unwrap_or(&[]),
    }
}

impl KitMap {
    /// An empty map: no name, no files, level, pan and tune 0.
    pub const fn new() -> Self {
        KitMap {
            name: String::new(),
            source: String::new(),
            folder: String::new(),
            roles: [NO_FILE; ROLES],
            alts: [NO_ALTS; ROLES],
            level: [0.0; ROLES],
            pan: [0.0; ROLES],
            tune: [0; ROLES],
            unmapped: Vec::new(),
        }
    }

    /// Back to `KitMap::new()`, in place.
    pub fn clear(&mut self) {
        self.name.clear();
        self.source.clear();
        self.folder.clear();
        for i in 0..ROLES {
            self.roles[i].clear();
            self.alts[i].clear();
            self.level[i] = 0.0;
            self.pan[i] = 0.0;
            self.tune[i] = 0;
        }
        self.unmapped.clear();
    }

    /// The file that plays `role` (empty: none).
    pub fn file(&self, role: Role) -> &str {
        &self.roles[role.index()]
    }

    /// Maps the WAV files of one kit folder by their names (SPEC §16.4). `files` are paths relative to the folder
    /// (`"Bassdrums/01.wav"`); `machine` is the kit's name (`"Oberheim DMX"`), which also becomes `name` (cut to
    /// `NAME_MAX` bytes). Clears the map first. Paths longer than `FILE_MAX` and files after the first `FILES_MAX`
    /// are ignored; alternates beyond `ALTS_MAX` per role and unmapped files beyond `UNMAPPED_MAX` are dropped.
    pub fn map_by_name(&mut self, machine: &str, files: &[&str]) {
        self.clear();
        for c in machine.chars() {
            if self.name.push(c).is_err() {
                break;
            }
        }
        let machine = tokens(machine);
        let mut cands: Vec<Cand, FILES_MAX> = Vec::new();
        for (i, &path) in files.iter().enumerate().take(FILES_MAX) {
            if path.len() > FILE_MAX {
                continue;
            }
            match classify_file(path, &machine) {
                Some((to, prefixed, variant, number)) => {
                    let _ = cands.push(Cand {
                        to,
                        generic: !prefixed,
                        variant,
                        number,
                        file: i as u16,
                    });
                }
                None => {
                    let _ = self.unmapped.push(file_name(path));
                }
            }
        }
        // Roles before families; the machine's own names first; plain before variants; then the lowest number; then
        // the list's order.
        cands.sort_unstable_by_key(|c| (c.to, c.generic, c.variant, c.number, c.file));
        for c in cands.iter() {
            if let Some(path) = files.get(usize::from(c.file)) {
                self.place(targets(c.to), path);
            }
        }
    }

    /// `path` fills the first free role of `roles`, or else becomes an alternate of the first.
    fn place(&mut self, roles: &[Role], path: &str) {
        if let Some(r) = roles.iter().find(|r| self.roles[r.index()].is_empty()) {
            self.roles[r.index()] = file_name(path);
        } else if let Some(r) = roles.first() {
            let _ = self.alts[r.index()].push(file_name(path));
        }
    }
}

/// `path` as a `FileName` (empty if it is too long).
fn file_name(path: &str) -> FileName {
    let mut f = FileName::new();
    if f.push_str(path).is_err() {
        f.clear();
    }
    f
}

// ---------------------------------------------------------------------------------------------------------------
// The map file (SPEC §16.3)

/// `level` range, dB.
pub const LEVEL_MIN: f32 = -24.0;
pub const LEVEL_MAX: f32 = 6.0;
/// `pan` range is -PAN_MAX..=PAN_MAX.
pub const PAN_MAX: f32 = 1.0;
/// `tune` range is -TUNE_MAX..=TUNE_MAX semitones.
pub const TUNE_MAX: i8 = 24;
impl KitMap {
    /// Reads a map file into `self` (cleared first). Unknown keys, and unknown role names inside `roles`, `alts`,
    /// `level`, `pan` and `tune`, are skipped. Errors: a value of the wrong type (`WrongType`), a string longer than
    /// its field (`TooLong`), more than `ALTS_MAX` alternates or `UNMAPPED_MAX` unmapped files (`TooMany`), a
    /// level, pan or tune outside its range or a tune that isn't a whole number (`OutOfRange`). After an error the
    /// map holds what was read before it.
    pub fn parse_into(&mut self, bytes: &[u8]) -> Result<(), ConfigError> {
        self.clear();
        let mut r = Reader::from_bytes(bytes)?;
        begin_object(&mut r)?;
        while let Some(key) = next_key(&mut r)? {
            if key.eq_str("name") {
                read_string(&mut r, &mut self.name)?;
            } else if key.eq_str("source") {
                read_string(&mut r, &mut self.source)?;
            } else if key.eq_str("folder") {
                read_string(&mut r, &mut self.folder)?;
            } else if key.eq_str("roles") {
                each_role(&mut r, |r, role| read_string(r, &mut self.roles[role.index()]))?;
            } else if key.eq_str("alts") {
                each_role(&mut r, |r, role| read_list(r, &mut self.alts[role.index()]))?;
            } else if key.eq_str("level") {
                each_role(&mut r, |r, role| {
                    self.level[role.index()] = read_number(r, LEVEL_MIN, LEVEL_MAX)?;
                    Ok(())
                })?;
            } else if key.eq_str("pan") {
                each_role(&mut r, |r, role| {
                    self.pan[role.index()] = read_number(r, -PAN_MAX, PAN_MAX)?;
                    Ok(())
                })?;
            } else if key.eq_str("tune") {
                each_role(&mut r, |r, role| {
                    self.tune[role.index()] = read_tune(r)?;
                    Ok(())
                })?;
            } else if key.eq_str("unmapped") {
                read_list(&mut r, &mut self.unmapped)?;
            } else {
                r.skip_value()?;
            }
        }
        match r.read()? {
            None => Ok(()),
            Some(_) => Err(r.error(ErrorKind::TrailingChars)),
        }
    }

    /// The map as a JSON document in `out`; the number of bytes written. Roles without a file and level, pan and
    /// tune of 0 are left out; level, pan and tune are clamped to their ranges, and NaN is written as 0 (left out).
    pub fn write_json(&self, out: &mut [u8]) -> Result<usize, BufferFull> {
        let mut w = Out { buf: out, len: 0 };
        self.write_to(&mut w).map_err(|_| BufferFull)?;
        Ok(w.len)
    }

    fn write_to(&self, w: &mut Out<'_>) -> fmt::Result {
        w.write_str("{\n  \"name\": ")?;
        quoted(w, &self.name)?;
        w.write_str(",\n  \"source\": ")?;
        quoted(w, &self.source)?;
        w.write_str(",\n  \"folder\": ")?;
        quoted(w, &self.folder)?;
        object(
            w,
            "roles",
            |r| !self.roles[r.index()].is_empty(),
            |w, r| quoted(w, &self.roles[r.index()]),
        )?;
        object(
            w,
            "alts",
            |r| !self.alts[r.index()].is_empty(),
            |w, r| list(w, &self.alts[r.index()]),
        )?;
        let level = |r: Role| tidy(self.level[r.index()], LEVEL_MIN, LEVEL_MAX);
        object(w, "level", |r| level(r) != 0.0, |w, r| write!(w, "{}", level(r)))?;
        let pan = |r: Role| tidy(self.pan[r.index()], -PAN_MAX, PAN_MAX);
        object(w, "pan", |r| pan(r) != 0.0, |w, r| write!(w, "{}", pan(r)))?;
        let tune = |r: Role| self.tune[r.index()].clamp(-TUNE_MAX, TUNE_MAX);
        object(w, "tune", |r| tune(r) != 0, |w, r| write!(w, "{}", tune(r)))?;
        w.write_str(",\n  \"unmapped\": ")?;
        list(w, &self.unmapped)?;
        w.write_str("\n}\n")
    }
}

/// `x` within `lo..=hi`; NaN becomes 0.
fn tidy(x: f32, lo: f32, hi: f32) -> f32 {
    if x.is_nan() { 0.0 } else { x.max(lo).min(hi) }
}

fn begin_object(r: &mut Reader<'_>) -> Result<(), ConfigError> {
    match r.read()? {
        Some(Event::BeginObject) => Ok(()),
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// The next key of the object being read, `None` at its end.
fn next_key<'a>(r: &mut Reader<'a>) -> Result<Option<JsonStr<'a>>, ConfigError> {
    match r.read()? {
        Some(Event::Key(k)) => Ok(Some(k)),
        Some(Event::EndObject) => Ok(None),
        _ => Err(r.error(ErrorKind::UnexpectedChar)),
    }
}

/// An object keyed by role names: `f` reads the value of each known role; other keys are skipped.
fn each_role<'a>(
    r: &mut Reader<'a>,
    mut f: impl FnMut(&mut Reader<'a>, Role) -> Result<(), ConfigError>,
) -> Result<(), ConfigError> {
    begin_object(r)?;
    while let Some(k) = next_key(r)? {
        match Role::ALL.iter().find(|role| k.eq_str(role.name())) {
            Some(&role) => f(r, role)?,
            None => r.skip_value()?,
        }
    }
    Ok(())
}

/// A string (`null`: empty).
fn read_string<const N: usize>(r: &mut Reader<'_>, out: &mut String<N>) -> Result<(), ConfigError> {
    match r.read()? {
        Some(Event::Str(s)) => {
            if s.decode_into(out) {
                Ok(())
            } else {
                Err(r.error(ErrorKind::TooLong))
            }
        }
        Some(Event::Null) => {
            out.clear();
            Ok(())
        }
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// An array of strings (replaces `out`).
fn read_list<const M: usize>(r: &mut Reader<'_>, out: &mut Vec<FileName, M>) -> Result<(), ConfigError> {
    match r.read()? {
        Some(Event::BeginArray) => {}
        _ => return Err(r.error(ErrorKind::WrongType)),
    }
    out.clear();
    loop {
        match r.read()? {
            Some(Event::EndArray) => return Ok(()),
            Some(Event::Str(s)) => {
                let mut f = FileName::new();
                if !s.decode_into(&mut f) {
                    return Err(r.error(ErrorKind::TooLong));
                }
                if out.push(f).is_err() {
                    return Err(r.error(ErrorKind::TooMany));
                }
            }
            _ => return Err(r.error(ErrorKind::WrongType)),
        }
    }
}

/// A number within `lo..=hi`.
fn read_number(r: &mut Reader<'_>, lo: f32, hi: f32) -> Result<f32, ConfigError> {
    match r.read()? {
        Some(Event::Num(n)) => {
            let x = n.as_f32();
            if (lo..=hi).contains(&x) {
                Ok(x)
            } else {
                Err(r.error(ErrorKind::OutOfRange))
            }
        }
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// A whole number of semitones within -TUNE_MAX..=TUNE_MAX.
fn read_tune(r: &mut Reader<'_>) -> Result<i8, ConfigError> {
    match r.read()? {
        Some(Event::Num(n)) => match n.as_i32().and_then(|v| i8::try_from(v).ok()) {
            Some(v) if (-TUNE_MAX..=TUNE_MAX).contains(&v) => Ok(v),
            _ => Err(r.error(ErrorKind::OutOfRange)),
        },
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// `fmt::Write` into a byte buffer.
struct Out<'b> {
    buf: &'b mut [u8],
    len: usize,
}

impl fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// `s` as a JSON string with the escapes it needs.
fn quoted(w: &mut Out<'_>, s: &str) -> fmt::Result {
    w.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => w.write_str("\\\"")?,
            '\\' => w.write_str("\\\\")?,
            c if u32::from(c) < 0x20 => write!(w, "\\u{:04x}", u32::from(c))?,
            c => w.write_char(c)?,
        }
    }
    w.write_char('"')
}

/// `["a", "b"]`.
fn list(w: &mut Out<'_>, items: &[FileName]) -> fmt::Result {
    w.write_char('[')?;
    for (i, f) in items.iter().enumerate() {
        if i > 0 {
            w.write_str(", ")?;
        }
        quoted(w, f)?;
    }
    w.write_char(']')
}

/// `,\n  "key": {` then `\n    "role": value` for each role `has` accepts (in `Role::ALL` order, separated by `,`),
/// then `\n  }` (or `}` straight after the `{` when there are none).
fn object(
    w: &mut Out<'_>,
    key: &str,
    has: impl Fn(Role) -> bool,
    value: impl Fn(&mut Out<'_>, Role) -> fmt::Result,
) -> fmt::Result {
    write!(w, ",\n  \"{key}\": {{")?;
    let mut first = true;
    for role in Role::ALL {
        if has(role) {
            w.write_str(if first { "\n    \"" } else { ",\n    \"" })?;
            w.write_str(role.name())?;
            w.write_str("\": ")?;
            value(w, role)?;
            first = false;
        }
    }
    w.write_str(if first { "}" } else { "\n  }" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    fn parse(json: &str) -> Result<KitMap, ConfigError> {
        let mut k = KitMap::new();
        k.parse_into(json.as_bytes()).map(|()| k)
    }

    fn error(json: &str) -> (ErrorKind, u32, u32) {
        let e = parse(json).unwrap_err();
        (e.kind, e.line, e.column)
    }

    fn write(k: &KitMap) -> StdString {
        let mut buf = [0_u8; 8192];
        let n = k.write_json(&mut buf).unwrap();
        StdString::from_utf8(buf[..n].to_vec()).unwrap()
    }

    fn name(s: &str) -> FileName {
        let mut f = FileName::new();
        f.push_str(s).unwrap();
        f
    }

    const SPEC_EXAMPLE: &str = r#"{ "name": "Oberheim DMX",
  "source": "IV VINTAGE DRUM MACHINES.zip",
  "folder": "IV VINTAGE DRUM MACHINES/Vintage Drum Machines/Oberheim DMX",
  "roles": { "kick": "DMXKick01.wav", "snare": "DMXSnare01.wav", "hat_c": "DMXHat_C.wav",
             "hat_o": "DMXHat_O.wav", "clap": "DMXClap.wav", "crash": "DMXCrash.wav" },
  "alts":  { "kick": ["DMXKick02.wav", "Bassdrum-01.wav"] },
  "level": { "kick": 0.0, "hat_c": -3.0 },
  "pan":   { "hat_c": -0.2 },
  "tune":  { "tom_lo": -2 } }"#;

    /// Maps `files` for `machine`.
    fn map(machine: &str, files: &[&str]) -> KitMap {
        let mut k = KitMap::new();
        k.map_by_name(machine, files);
        k
    }

    /// The role that took the only file `path` (None: unmapped).
    fn role_of(path: &str) -> Option<Role> {
        let k = map("", &[path]);
        Role::ALL.iter().copied().find(|&r| k.file(r) == path)
    }

    fn alts(k: &KitMap, r: Role) -> StdVec<&str> {
        k.alts[r.index()].iter().map(|f| f.as_str()).collect()
    }

    fn unmapped(k: &KitMap) -> StdVec<&str> {
        k.unmapped.iter().map(|f| f.as_str()).collect()
    }

    /// Checks every role: `want` lists (role, file, alternates); all other roles are empty.
    fn check(k: &KitMap, want: &[(Role, &str, &[&str])]) {
        for r in Role::ALL {
            match want.iter().find(|w| w.0 == r) {
                Some(&(_, file, a)) => {
                    assert_eq!(k.file(r), file, "{}", r.name());
                    assert_eq!(alts(k, r), a, "{} alts", r.name());
                }
                None => {
                    assert_eq!(k.file(r), "", "{}", r.name());
                    assert!(k.alts[r.index()].is_empty(), "{} alts", r.name());
                }
            }
        }
    }

    /// The Oberheim DMX folder of the IV pack (names only).
    const DMX: [&str; 38] = [
        "Bassdrum-01.wav",
        "Bassdrum-02.wav",
        "Bassdrum-03.wav",
        "Cabasa.wav",
        "Clap.wav",
        "Crash.wav",
        "DMXCabasa.wav",
        "DMXClap.wav",
        "DMXCrash.wav",
        "DMXHat_C.wav",
        "DMXHat_O.wav",
        "DMXKick01.wav",
        "DMXKick02.wav",
        "DMXRide.wav",
        "DMXRim.wav",
        "DMXSnare01.wav",
        "DMXSnare02.wav",
        "DMXSnare03.wav",
        "DMXTamborine.wav",
        "DMXTimbaleHi.wav",
        "DMXTimbaleLo.wav",
        "DMXTomHi.wav",
        "DMXTomLo.wav",
        "DMXTomMid.wav",
        "Hat Closed.wav",
        "Hat Open.wav",
        "Ride.wav",
        "Rim Shot.wav",
        "Snaredrum-01.wav",
        "Snaredrum-02.wav",
        "Snaredrum-03.wav",
        "Tamborine.wav",
        "Timbale H.wav",
        "Timbale L.wav",
        "Timbale M.wav",
        "Tom H.wav",
        "Tom L.wav",
        "Tom M.wav",
    ];

    // REQ: DRM-1
    #[test]
    fn names_split_into_tokens() {
        let t = |s: &str| -> StdVec<StdString> { tokens(s).iter().map(|x| StdString::from(*x)).collect() };
        assert_eq!(t("DMXKick01"), ["DMX", "Kick", "01"]);
        assert_eq!(t("TR-808Hat_C01"), ["TR", "808", "Hat", "C", "01"]);
        assert_eq!(t("Hat Closed-02"), ["Hat", "Closed", "02"]);
        assert_eq!(t("DrumulatorETomHi"), ["Drumulator", "E", "Tom", "Hi"]);
        assert_eq!(t("BASSDRUM"), ["BASSDRUM"]);
        assert_eq!(t("Bassdrum12x"), ["Bassdrum", "12", "x"]);
        assert_eq!(t("  a--b.._c "), ["a", "b", "c"]);
        assert_eq!(t("Café2"), ["Café", "2"]);
        assert!(t("").is_empty());
        assert!(t(" -_.").is_empty());
        assert_eq!(t("a b c d e f g h i j k l m n").len(), 12);
    }

    // REQ: DRM-1
    #[test]
    fn the_keyword_table_first_match_wins() {
        let cases: [(&str, Option<Role>); 40] = [
            ("Hat_P.wav", Some(Role::HatP)),
            ("HHP.wav", Some(Role::HatP)),
            ("Pedal Hat.wav", Some(Role::HatP)),
            ("Hat_O.wav", Some(Role::HatO)),
            ("OHH.wav", Some(Role::HatO)),
            ("oh.wav", Some(Role::HatO)),
            ("Hat Open.wav", Some(Role::HatO)),
            ("Hat_C.wav", Some(Role::HatC)),
            ("Hat.wav", Some(Role::HatC)),
            ("CHH 2.wav", Some(Role::HatC)),
            ("hh.wav", Some(Role::HatC)),
            ("KICK.wav", Some(Role::Kick)),
            ("BD 3.wav", Some(Role::Kick)),
            ("Bass Drum.wav", Some(Role::Kick)),
            ("Rim Shot.wav", Some(Role::Rim)),
            ("Sidestick.wav", Some(Role::Rim)),
            ("Snare Rim.wav", Some(Role::Rim)),
            ("SD.wav", Some(Role::Snare)),
            ("Snaredrum.wav", Some(Role::Snare)),
            ("CP.wav", Some(Role::Clap)),
            ("Cymbal.wav", Some(Role::Crash)),
            ("Ride.wav", Some(Role::Ride)),
            ("Tom H.wav", Some(Role::TomHi)),
            ("TomMid.wav", Some(Role::TomMid)),
            ("Tom Floor.wav", Some(Role::TomLo)),
            ("Tom-02.wav", Some(Role::TomHi)),
            ("Cow.wav", Some(Role::Cowbell)),
            ("Claves.wav", Some(Role::Clave)),
            ("Maracas.wav", Some(Role::Shaker)),
            ("Tamborine.wav", Some(Role::Tamb)),
            ("Conga Lo.wav", Some(Role::CongaLo)),
            ("Conga High.wav", Some(Role::CongaHi)),
            ("Conga M-01.wav", Some(Role::CongaHi)),
            ("Agogo Hi.wav", Some(Role::Perc)),
            ("TimbHi.wav", Some(Role::Perc)),
            ("Percussion 4.wav", Some(Role::Perc)),
            ("Ratchet.wav", None),
            ("Hhopen1.wav", None),
            ("Kick", Some(Role::Kick)),
            ("Bass.wav", None),
        ];
        for (path, want) in cases {
            assert_eq!(role_of(path), want, "{path}");
        }
        let k = map("", &["Ratchet.wav"]);
        assert_eq!(unmapped(&k), ["Ratchet.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn the_oberheim_dmx_folder() {
        let k = map("Oberheim DMX", &DMX);
        assert_eq!(k.name.as_str(), "Oberheim DMX");
        check(
            &k,
            &[
                (
                    Role::Kick,
                    "DMXKick01.wav",
                    &["Bassdrum-01.wav", "Bassdrum-02.wav", "Bassdrum-03.wav"],
                ),
                (Role::Kick2, "DMXKick02.wav", &[]),
                (
                    Role::Snare,
                    "DMXSnare01.wav",
                    &[
                        "DMXSnare03.wav",
                        "Snaredrum-01.wav",
                        "Snaredrum-02.wav",
                        "Snaredrum-03.wav",
                    ],
                ),
                (Role::Snare2, "DMXSnare02.wav", &[]),
                (Role::Rim, "DMXRim.wav", &["Rim Shot.wav"]),
                (Role::Clap, "DMXClap.wav", &["Clap.wav"]),
                (Role::HatC, "DMXHat_C.wav", &["Hat Closed.wav"]),
                (Role::HatO, "DMXHat_O.wav", &["Hat Open.wav"]),
                (Role::Crash, "DMXCrash.wav", &["Crash.wav"]),
                (Role::Ride, "DMXRide.wav", &["Ride.wav"]),
                (Role::TomLo, "DMXTomLo.wav", &["Tom L.wav"]),
                (Role::TomMid, "DMXTomMid.wav", &["Tom M.wav"]),
                (Role::TomHi, "DMXTomHi.wav", &["Tom H.wav"]),
                (Role::Shaker, "DMXCabasa.wav", &["Cabasa.wav"]),
                (Role::Tamb, "DMXTamborine.wav", &["Tamborine.wav"]),
                (
                    Role::Perc,
                    "DMXTimbaleHi.wav",
                    &["DMXTimbaleLo.wav", "Timbale H.wav", "Timbale L.wav", "Timbale M.wav"],
                ),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn the_linndrum_folder_with_subfolders() {
        let files = [
            "Bassdrums/Bassdrum.wav",
            "Cymbals/Crash.wav",
            "Cymbals/Hat Closed-01.wav",
            "Cymbals/Hat Closed-02.wav",
            "Cymbals/Hat Closed-03.wav",
            "Cymbals/Hat Open.wav",
            "Cymbals/Ride.wav",
            "LinnClap.wav",
            "LinnCowbell.wav",
            "LinnCrash.wav",
            "LinnHat_C.wav",
            "LinnHat_O.wav",
            "LinnHat_P.wav",
            "LinnKick01.wav",
            "LinnKick02.wav",
            "LinnRatchet.wav",
            "LinnRide.wav",
            "LinnRimshot.wav",
            "LinnShaker.wav",
            "LinnSnare01.wav",
            "LinnSnare02.wav",
            "LinnSnare03.wav",
            "LinnTamborine.wav",
            "LinnTom01.wav",
            "LinnTom02.wav",
            "Percussion/Cabasa.wav",
            "Percussion/Clap.wav",
            "Percussion/Conga H-01.wav",
            "Percussion/Conga H-02.wav",
            "Percussion/Conga L-01.wav",
            "Percussion/Conga M-01.wav",
            "Percussion/Cowbell.wav",
            "Percussion/Tambourine.wav",
            "Percussion/Tom H-01.wav",
            "Percussion/Tom H-02.wav",
            "Percussion/Tom L-01.wav",
            "Percussion/Tom M-01.wav",
            "Snaredrums/Sidestick-01.wav",
            "Snaredrums/Snarderum-01.wav",
            "Snaredrums/Snarderum-02.wav",
        ];
        let k = map("Linn LinnDrum", &files);
        check(
            &k,
            &[
                (Role::Kick, "LinnKick01.wav", &["Bassdrums/Bassdrum.wav"]),
                (Role::Kick2, "LinnKick02.wav", &[]),
                (
                    Role::Snare,
                    "LinnSnare01.wav",
                    &[
                        "LinnSnare03.wav",
                        "Snaredrums/Snarderum-01.wav",
                        "Snaredrums/Snarderum-02.wav",
                    ],
                ),
                (Role::Snare2, "LinnSnare02.wav", &[]),
                (Role::Rim, "LinnRimshot.wav", &["Snaredrums/Sidestick-01.wav"]),
                (Role::Clap, "LinnClap.wav", &["Percussion/Clap.wav"]),
                (
                    Role::HatC,
                    "LinnHat_C.wav",
                    &[
                        "Cymbals/Hat Closed-01.wav",
                        "Cymbals/Hat Closed-02.wav",
                        "Cymbals/Hat Closed-03.wav",
                    ],
                ),
                (Role::HatP, "LinnHat_P.wav", &[]),
                (Role::HatO, "LinnHat_O.wav", &["Cymbals/Hat Open.wav"]),
                (Role::Crash, "LinnCrash.wav", &["Cymbals/Crash.wav"]),
                (Role::Ride, "LinnRide.wav", &["Cymbals/Ride.wav"]),
                (Role::TomLo, "Percussion/Tom L-01.wav", &[]),
                (Role::TomMid, "Percussion/Tom M-01.wav", &[]),
                (
                    Role::TomHi,
                    "Percussion/Tom H-01.wav",
                    &["Percussion/Tom H-02.wav", "LinnTom01.wav", "LinnTom02.wav"],
                ),
                (
                    Role::CongaHi,
                    "Percussion/Conga H-01.wav",
                    &["Percussion/Conga H-02.wav", "Percussion/Conga M-01.wav"],
                ),
                (Role::CongaLo, "Percussion/Conga L-01.wav", &[]),
                (Role::Cowbell, "LinnCowbell.wav", &["Percussion/Cowbell.wav"]),
                (Role::Shaker, "LinnShaker.wav", &["Percussion/Cabasa.wav"]),
                (Role::Tamb, "LinnTamborine.wav", &["Percussion/Tambourine.wav"]),
            ],
        );
        assert_eq!(unmapped(&k), ["LinnRatchet.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn the_drumulator_folder() {
        let files = [
            "Bassdrum.wav",
            "Clap.wav",
            "Claves.wav",
            "Cowbell.wav",
            "Cymbal.wav",
            "DrumulatorAgogoHi.wav",
            "DrumulatorAgogoLo.wav",
            "DrumulatorBlock.wav",
            "DrumulatorCabasa.wav",
            "DrumulatorClap.wav",
            "DrumulatorClave.wav",
            "DrumulatorConga01.wav",
            "DrumulatorConga02.wav",
            "DrumulatorCrash.wav",
            "DrumulatorETomHi.wav",
            "DrumulatorETomLo.wav",
            "DrumulatorETomMid.wav",
            "DrumulatorHat_C.wav",
            "DrumulatorHat_O.wav",
            "DrumulatorHat_P.wav",
            "DrumulatorKick01.wav",
            "DrumulatorKick02.wav",
            "DrumulatorRide.wav",
            "DrumulatorSnare01.wav",
            "DrumulatorSnare02.wav",
            "DrumulatorTimbHi.wav",
            "DrumulatorTom02.wav",
            "Hat Closed.wav",
            "Rim Shot.wav",
            "Snaredrum.wav",
            "Tom H.wav",
        ];
        let k = map("Emu Drumulator", &files);
        check(
            &k,
            &[
                (Role::Kick, "DrumulatorKick01.wav", &["Bassdrum.wav"]),
                (Role::Kick2, "DrumulatorKick02.wav", &[]),
                (Role::Snare, "DrumulatorSnare01.wav", &["Snaredrum.wav"]),
                (Role::Snare2, "DrumulatorSnare02.wav", &[]),
                (Role::Rim, "Rim Shot.wav", &[]),
                (Role::Clap, "DrumulatorClap.wav", &["Clap.wav"]),
                (Role::HatC, "DrumulatorHat_C.wav", &["Hat Closed.wav"]),
                (Role::HatP, "DrumulatorHat_P.wav", &[]),
                (Role::HatO, "DrumulatorHat_O.wav", &[]),
                (Role::Crash, "DrumulatorCrash.wav", &["Cymbal.wav"]),
                (Role::Ride, "DrumulatorRide.wav", &[]),
                (Role::TomLo, "DrumulatorETomLo.wav", &[]),
                (Role::TomMid, "DrumulatorETomMid.wav", &[]),
                (
                    Role::TomHi,
                    "DrumulatorETomHi.wav",
                    &["Tom H.wav", "DrumulatorTom02.wav"],
                ),
                (Role::CongaHi, "DrumulatorConga01.wav", &[]),
                (Role::CongaLo, "DrumulatorConga02.wav", &[]),
                (Role::Cowbell, "Cowbell.wav", &[]),
                (Role::Clave, "DrumulatorClave.wav", &["Claves.wav"]),
                (Role::Shaker, "DrumulatorCabasa.wav", &[]),
                (
                    Role::Perc,
                    "DrumulatorAgogoHi.wav",
                    &["DrumulatorAgogoLo.wav", "DrumulatorBlock.wav", "DrumulatorTimbHi.wav"],
                ),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn machine_names_first_then_the_lowest_number() {
        let k = map(
            "Roland TR-808",
            &[
                "TR-808Kick02.wav",
                "Bassdrum-01.wav",
                "TR-808Kick01.wav",
                "808 Kick 03.wav",
            ],
        );
        check(
            &k,
            &[
                (Role::Kick, "TR-808Kick01.wav", &["808 Kick 03.wav", "Bassdrum-01.wav"]),
                (Role::Kick2, "TR-808Kick02.wav", &[]),
            ],
        );
        let k = map(
            "Oberheim DMX",
            &[
                "Ride 02.wav",
                "DMX Ride 09.wav",
                "OberheimRide05.wav",
                "Ride DMX 01.wav",
            ],
        );
        check(
            &k,
            &[(
                Role::Ride,
                "OberheimRide05.wav",
                &["DMX Ride 09.wav", "Ride DMX 01.wav", "Ride 02.wav"],
            )],
        );
        // "12" of "Emu SP12" is not taken from the file names: they aren't machine-prefixed.
        let k = map("Emu SP12", &["BASSDRUM/Bassdrum-12.wav", "BASSDRUM/Bassdrum-02.wav"]);
        check(
            &k,
            &[
                (Role::Kick, "BASSDRUM/Bassdrum-02.wav", &[]),
                (Role::Kick2, "BASSDRUM/Bassdrum-12.wav", &[]),
            ],
        );
        // 14 files given from 14 down to 1.
        let files: StdVec<StdString> = (1..=14)
            .rev()
            .map(|n| format!("BASSDRUM/Bassdrum-{n:02}.wav"))
            .collect();
        let files: StdVec<&str> = files.iter().map(|s| s.as_str()).collect();
        let k = map("Emu SP12", &files);
        let want: [&str; 4] = [
            "BASSDRUM/Bassdrum-03.wav",
            "BASSDRUM/Bassdrum-04.wav",
            "BASSDRUM/Bassdrum-05.wav",
            "BASSDRUM/Bassdrum-06.wav",
        ];
        check(
            &k,
            &[
                (Role::Kick, "BASSDRUM/Bassdrum-01.wav", &want),
                (Role::Kick2, "BASSDRUM/Bassdrum-02.wav", &[]),
            ],
        );
        // Numbers, not text; no number counts as 0; equal numbers keep the list's order; the LAST number counts.
        let k = map(
            "",
            &[
                "Kick 10.wav",
                "Kick 9.wav",
                "Kick.wav",
                "Clap B.wav",
                "Clap A.wav",
                "Ride 2 Bell 7.wav",
                "Ride 5.wav",
            ],
        );
        check(
            &k,
            &[
                (Role::Kick, "Kick.wav", &["Kick 10.wav"]),
                (Role::Kick2, "Kick 9.wav", &[]),
                (Role::Clap, "Clap B.wav", &["Clap A.wav"]),
                (Role::Ride, "Ride 5.wav", &["Ride 2 Bell 7.wav"]),
            ],
        );
    }

    // REQ: DRM-1
    #[test]
    fn numbered_toms_and_congas_spread_from_high() {
        let k = map("", &["Tom-04.wav", "Tom-02.wav", "Tom-01.wav", "Tom-03.wav"]);
        check(
            &k,
            &[
                (Role::TomHi, "Tom-01.wav", &["Tom-04.wav"]),
                (Role::TomMid, "Tom-02.wav", &[]),
                (Role::TomLo, "Tom-03.wav", &[]),
            ],
        );
        let k = map("", &["Tom-01.wav", "Tom L.wav", "Tom-02.wav"]);
        check(
            &k,
            &[
                (Role::TomHi, "Tom-01.wav", &[]),
                (Role::TomMid, "Tom-02.wav", &[]),
                (Role::TomLo, "Tom L.wav", &[]),
            ],
        );
        let k = map("", &["Conga 2.wav", "Conga 1.wav", "Conga 3.wav"]);
        check(
            &k,
            &[
                (Role::CongaHi, "Conga 1.wav", &["Conga 3.wav"]),
                (Role::CongaLo, "Conga 2.wav", &[]),
            ],
        );
    }

    // REQ: DRM-1
    #[test]
    fn the_folder_counts_when_the_name_does_not() {
        let files = [
            "Bassdrums/01.wav",
            "Cymbals/Ride.wav",
            "Cymbals/X.wav",
            "Misc/Thing.wav",
            "Percussion/Cabasa.wav",
            "Toms/03.wav",
            "Snaredrums/Snarderum-01.wav",
            "Kick/Hats/2.wav",
            "Hats/Bell.wav",
            "Bds/1.wav",
            "Rs/1.wav",
            "Hats.wav",
        ];
        let k = map("", &files);
        check(
            &k,
            &[
                (Role::Kick, "Bassdrums/01.wav", &[]),
                (Role::Kick2, "Bds/1.wav", &[]),
                (Role::Snare, "Snaredrums/Snarderum-01.wav", &[]),
                (Role::Rim, "Rs/1.wav", &[]),
                (Role::HatC, "Kick/Hats/2.wav", &[]),
                (Role::Crash, "Cymbals/X.wav", &[]),
                (Role::Ride, "Cymbals/Ride.wav", &[]),
                (Role::TomHi, "Toms/03.wav", &[]),
                (Role::Cowbell, "Hats/Bell.wav", &[]),
                (Role::Shaker, "Percussion/Cabasa.wav", &[]),
            ],
        );
        assert_eq!(unmapped(&k), ["Misc/Thing.wav", "Hats.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn files_and_lists_are_capped() {
        let kicks: StdVec<StdString> = (1..=10).map(|n| format!("Kick {n:02}.wav")).collect();
        let kicks: StdVec<&str> = kicks.iter().map(|s| s.as_str()).collect();
        let k = map("", &kicks);
        check(
            &k,
            &[
                (
                    Role::Kick,
                    "Kick 01.wav",
                    &["Kick 03.wav", "Kick 04.wav", "Kick 05.wav", "Kick 06.wav"],
                ),
                (Role::Kick2, "Kick 02.wav", &[]),
            ],
        );
        let junk: StdVec<StdString> = (0..35).map(|n| format!("Junk {n:02}.wav")).collect();
        let junk: StdVec<&str> = junk.iter().map(|s| s.as_str()).collect();
        let k = map("", &junk);
        assert_eq!(k.unmapped.len(), 32);
        assert_eq!(k.unmapped[0].as_str(), "Junk 00.wav");
        assert_eq!(k.unmapped[31].as_str(), "Junk 31.wav");
        // A path of FILE_MAX bytes is used; one byte longer is ignored.
        let long = format!("{}Kick.wav", "x/".repeat(20));
        assert_eq!(long.len(), 48);
        let longer = format!("y{long}");
        let k = map("", &[longer.as_str(), "Junk.wav"]);
        assert_eq!(k.file(Role::Kick), "");
        assert_eq!(unmapped(&k), ["Junk.wav"]);
        let k = map("", &[longer.as_str(), long.as_str()]);
        assert_eq!(k.file(Role::Kick), long);
        // Only the first FILES_MAX (640) files are looked at.
        let mut many: StdVec<&str> = std::vec!["Junk.wav"; 641];
        many[640] = "Kick.wav";
        assert_eq!(map("", &many).file(Role::Kick), "");
        many[639] = "Kick.wav";
        assert_eq!(map("", &many).file(Role::Kick), "Kick.wav");
        // The name is cut at NAME_MAX bytes; mapping again clears the old roles.
        let mut k = map(&"M".repeat(50), &["Kick.wav"]);
        assert_eq!(k.name.as_str(), "M".repeat(48));
        k.map_by_name("DMX", &["Clap.wav"]);
        assert_eq!(k.name.as_str(), "DMX");
        check(&k, &[(Role::Clap, "Clap.wav", &[])]);
    }

    // REQ: DRM-1
    #[test]
    fn the_spec_example_is_read() {
        let k = parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(k.name.as_str(), "Oberheim DMX");
        assert_eq!(k.source.as_str(), "IV VINTAGE DRUM MACHINES.zip");
        assert_eq!(
            k.folder.as_str(),
            "IV VINTAGE DRUM MACHINES/Vintage Drum Machines/Oberheim DMX"
        );
        check(
            &k,
            &[
                (Role::Kick, "DMXKick01.wav", &["DMXKick02.wav", "Bassdrum-01.wav"]),
                (Role::Snare, "DMXSnare01.wav", &[]),
                (Role::HatC, "DMXHat_C.wav", &[]),
                (Role::HatO, "DMXHat_O.wav", &[]),
                (Role::Clap, "DMXClap.wav", &[]),
                (Role::Crash, "DMXCrash.wav", &[]),
            ],
        );
        for r in Role::ALL {
            let level = if r == Role::HatC { -3.0 } else { 0.0 };
            let pan = if r == Role::HatC { -0.2 } else { 0.0 };
            let tune = if r == Role::TomLo { -2 } else { 0 };
            assert_eq!(k.level[r.index()], level, "{}", r.name());
            assert_eq!(k.pan[r.index()], pan, "{}", r.name());
            assert_eq!(k.tune[r.index()], tune, "{}", r.name());
        }
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn unknown_keys_and_roles_are_skipped() {
        let json = r#"{ "version": 2, "roles": { "kick": "a.wav", "cowbel": "b.wav", "snare": null,
            "x": { "deep": [1, { "y": 2 }] } }, "extra": [1, 2], "level": { "Kick": 3 },
            "unmapped": ["u.wav"], "alts": { "kick": [] } }"#;
        let mut k = map("Oberheim DMX", &DMX);
        k.parse_into(json.as_bytes()).unwrap();
        check(&k, &[(Role::Kick, "a.wav", &[])]);
        assert_eq!(k.name.as_str(), "");
        assert_eq!(k.level, [0.0; ROLES]);
        assert_eq!(unmapped(&k), ["u.wav"]);
        // A key given twice: the last one counts.
        let k = parse(r#"{ "alts": { "kick": ["a.wav", "b.wav"] }, "alts": { "kick": ["c.wav"] } }"#).unwrap();
        assert_eq!(alts(&k, Role::Kick), ["c.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn ranges_are_checked() {
        let ok = r#"{ "level": { "kick": -24, "snare": 6 }, "pan": { "kick": -1, "snare": 1 },
            "tune": { "kick": -24, "snare": 24 } }"#;
        let k = parse(ok).unwrap();
        assert_eq!((k.level[0], k.level[2]), (-24.0, 6.0));
        assert_eq!((k.pan[0], k.pan[2]), (-1.0, 1.0));
        assert_eq!((k.tune[0], k.tune[2]), (-24, 24));
        let out = ErrorKind::OutOfRange;
        assert_eq!(error(r#"{ "level": { "kick": 6.5 } }"#), (out, 1, 22));
        assert_eq!(error(r#"{ "level": { "kick": -24.5 } }"#), (out, 1, 22));
        assert_eq!(error(r#"{ "pan": { "kick": 1.01 } }"#), (out, 1, 20));
        assert_eq!(error(r#"{ "pan": { "kick": -1.5 } }"#), (out, 1, 20));
        assert_eq!(error(r#"{ "tune": { "kick": 25 } }"#), (out, 1, 21));
        assert_eq!(error(r#"{ "tune": { "kick": -25 } }"#), (out, 1, 21));
        assert_eq!(error(r#"{ "tune": { "kick": 1.5 } }"#), (out, 1, 21));
        assert_eq!(error(r#"{ "tune": { "kick": 300 } }"#), (out, 1, 21));
        assert_eq!(error("{\n  \"level\": {\n    \"hat_c\": 1e9 } }"), (out, 3, 14));
    }

    // REQ: DRM-1
    #[test]
    fn bad_maps_are_errors() {
        let wrong = ErrorKind::WrongType;
        assert_eq!(error(r#"{ "roles": { "kick": 5 } }"#), (wrong, 1, 22));
        assert_eq!(error(r#"{ "roles": ["kick"] }"#), (wrong, 1, 12));
        assert_eq!(error(r#"{ "alts": { "kick": "a.wav" } }"#), (wrong, 1, 21));
        assert_eq!(error(r#"{ "alts": { "kick": ["a.wav", 2] } }"#), (wrong, 1, 31));
        assert_eq!(error(r#"{ "level": { "kick": "3" } }"#), (wrong, 1, 22));
        assert_eq!(error(r#"{ "tune": { "kick": true } }"#), (wrong, 1, 21));
        assert_eq!(error(r#"{ "name": 1 }"#), (wrong, 1, 11));
        assert_eq!(error(r#"["kick"]"#), (wrong, 1, 1));
        assert_eq!(error(r#"{ "unmapped": "a.wav" }"#), (wrong, 1, 15));
        let five = r#"{ "alts": { "kick": ["1", "2", "3", "4", "5"] } }"#;
        assert_eq!(error(five), (ErrorKind::TooMany, 1, 42));
        let names: StdVec<StdString> = (0..=UNMAPPED_MAX).map(|n| format!("\"{n}\"")).collect();
        let many = format!("{{ \"unmapped\": [{}] }}", names.join(","));
        assert_eq!(error(&many).0, ErrorKind::TooMany);
        let ok = format!("{{ \"unmapped\": [{}] }}", names[..UNMAPPED_MAX].join(","));
        assert_eq!(parse(&ok).unwrap().unmapped.len(), UNMAPPED_MAX);
        let file = "f".repeat(FILE_MAX);
        let k = parse(&format!("{{ \"roles\": {{ \"kick\": \"{file}\" }} }}")).unwrap();
        assert_eq!(k.file(Role::Kick), file);
        let long = format!("{{ \"roles\": {{ \"kick\": \"{file}x\" }} }}");
        assert_eq!(error(&long), (ErrorKind::TooLong, 1, 22));
        let long = format!("{{ \"alts\": {{ \"kick\": [\"{file}x\"] }} }}");
        assert_eq!(error(&long), (ErrorKind::TooLong, 1, 22));
        let long = format!("{{ \"name\": \"{}\" }}", "n".repeat(NAME_MAX + 1));
        assert_eq!(error(&long), (ErrorKind::TooLong, 1, 11));
        let long = format!("{{ \"folder\": \"{}\" }}", "d".repeat(PATH_MAX + 1));
        assert_eq!(error(&long), (ErrorKind::TooLong, 1, 13));
        let long = format!("{{ \"source\": \"{}\" }}", "d".repeat(PATH_MAX + 1));
        assert_eq!(error(&long), (ErrorKind::TooLong, 1, 13));
        assert_eq!(error("{} {}"), (ErrorKind::TrailingChars, 1, 4));
        assert_eq!(
            error(r#"{ "roles": { "kick": "a.wav" }"#),
            (ErrorKind::UnexpectedEnd, 1, 31)
        );
    }

    // REQ: DRM-1
    #[test]
    fn the_json_written() {
        let mut k = KitMap::new();
        assert_eq!(
            write(&k),
            "{\n  \"name\": \"\",\n  \"source\": \"\",\n  \"folder\": \"\",\n  \"roles\": {},\n  \"alts\": {},\n  \
             \"level\": {},\n  \"pan\": {},\n  \"tune\": {},\n  \"unmapped\": []\n}\n"
        );
        k.name = "DMX \"2\"".try_into().unwrap();
        k.folder = "a\\b".try_into().unwrap();
        k.roles[Role::Kick.index()] = name("K.wav");
        k.roles[Role::HatC.index()] = name("H\u{1}.wav");
        k.alts[Role::Kick.index()].push(name("A.wav")).unwrap();
        k.alts[Role::Kick.index()].push(name("B.wav")).unwrap();
        k.alts[Role::Snare.index()].push(name("S.wav")).unwrap();
        k.level[Role::HatC.index()] = -3.5;
        k.pan[Role::HatC.index()] = -0.25;
        k.pan[Role::Ride.index()] = 1.0;
        k.tune[Role::TomLo.index()] = -2;
        k.unmapped.push(name("U.wav")).unwrap();
        k.unmapped.push(name("V.wav")).unwrap();
        let want = r#"{
  "name": "DMX \"2\"",
  "source": "",
  "folder": "a\\b",
  "roles": {
    "kick": "K.wav",
    "hat_c": "H\u0001.wav"
  },
  "alts": {
    "kick": ["A.wav", "B.wav"],
    "snare": ["S.wav"]
  },
  "level": {
    "hat_c": -3.5
  },
  "pan": {
    "hat_c": -0.25,
    "ride": 1
  },
  "tune": {
    "tom_lo": -2
  },
  "unmapped": ["U.wav", "V.wav"]
}
"#;
        assert_eq!(write(&k), want);
        // Every buffer shorter than the document is too small.
        let mut buf = [0_u8; 512];
        for n in 0..want.len() {
            assert_eq!(k.write_json(&mut buf[..n]), Err(BufferFull), "{n}");
        }
        assert_eq!(k.write_json(&mut buf[..want.len()]), Ok(want.len()));
    }

    // REQ: DRM-1
    #[test]
    fn written_maps_read_back_the_same() {
        let mut k = map("Oberheim DMX", &DMX);
        k.source = "IV VINTAGE DRUM MACHINES.zip".try_into().unwrap();
        k.folder = "IV VINTAGE DRUM MACHINES/Vintage Drum Machines/Oberheim DMX"
            .try_into()
            .unwrap();
        k.unmapped.push(name("Odd \"one\".wav")).unwrap();
        for (i, r) in Role::ALL.iter().enumerate() {
            k.level[r.index()] = -24.0 + 1.5 * i as f32;
            k.pan[r.index()] = (i % 17) as f32 * 0.125 - 1.0;
            k.tune[r.index()] = 2 * i as i8 - 20;
        }
        let back = parse(&write(&k)).unwrap();
        assert_eq!(back, k);
        let spec = parse(SPEC_EXAMPLE).unwrap();
        assert_eq!(parse(&write(&spec)).unwrap(), spec);
    }

    // REQ: DRM-1
    #[test]
    fn nan_and_out_of_range_values_are_written_tidy() {
        let mut k = KitMap::new();
        k.level[Role::Kick.index()] = f32::NAN;
        k.level[Role::Snare.index()] = 10.0;
        k.level[Role::Clap.index()] = -100.0;
        k.pan[Role::Clap.index()] = -3.0;
        k.pan[Role::Ride.index()] = f32::NAN;
        k.pan[Role::Rim.index()] = 2.0;
        k.tune[Role::TomHi.index()] = 100;
        k.tune[Role::TomLo.index()] = -100;
        let json = write(&k);
        assert!(
            !json.contains("NaN") && !json.contains("kick") && !json.contains("ride"),
            "{json}"
        );
        let back = parse(&json).unwrap();
        assert_eq!(back.level[Role::Kick.index()], 0.0);
        assert_eq!(back.level[Role::Snare.index()], 6.0);
        assert_eq!(back.level[Role::Clap.index()], -24.0);
        assert_eq!(back.pan[Role::Clap.index()], -1.0);
        assert_eq!(back.pan[Role::Ride.index()], 0.0);
        assert_eq!(back.pan[Role::Rim.index()], 1.0);
        assert_eq!(back.tune[Role::TomHi.index()], 24);
        assert_eq!(back.tune[Role::TomLo.index()], -24);
    }

    // REQ: DRM-1
    #[test]
    fn agogo_is_perc_and_bells_are_cowbells() {
        let cases: [(&str, Option<Role>); 13] = [
            ("Agogo Bell.wav", Some(Role::Perc)),
            ("HR16B 037 Hi Agogo Bell.wav", Some(Role::Perc)),
            ("Percussion/Agogo Bell.wav", Some(Role::Perc)),
            ("Wood Block H.wav", Some(Role::Perc)),
            ("Bell.wav", Some(Role::Cowbell)),
            ("Linn 9000 bell.wav", Some(Role::Cowbell)),
            ("Cowbell.wav", Some(Role::Cowbell)),
            ("Cow Bell.wav", Some(Role::Cowbell)),
            ("TR-808Cow.wav", Some(Role::Cowbell)),
            ("Cowbel.wav", Some(Role::Cowbell)),
            ("Percussion/78cowbel.wav", Some(Role::Cowbell)),
            ("CB.wav", Some(Role::Cowbell)),
            ("SR16 Cym_Ride Bell.wav", Some(Role::Ride)),
        ];
        for (path, want) in cases {
            assert_eq!(role_of(path), want, "{path}");
        }
    }

    // REQ: DRM-1
    #[test]
    fn the_alesis_hr16_folder() {
        let files = [
            "Agogo Bell.wav",
            "Bassdrum.wav",
            "Cabasa.wav",
            "Clap.wav",
            "Claves.wav",
            "Closed Hat.wav",
            "Conga H.wav",
            "Conga L.wav",
            "Maracas.wav",
            "Open Hat.wav",
            "Rim.wav",
            "Shaker.wav",
            "Snaredrum.wav",
            "Timbale.wav",
            "Tom-1.wav",
            "Tom-2.wav",
            "Triangle.wav",
            "Wood Block H.wav",
            "Wood Block L.wav",
        ];
        let k = map("Alesis HR-16", &files);
        check(
            &k,
            &[
                (Role::Kick, "Bassdrum.wav", &[]),
                (Role::Snare, "Snaredrum.wav", &[]),
                (Role::Rim, "Rim.wav", &[]),
                (Role::Clap, "Clap.wav", &[]),
                (Role::HatC, "Closed Hat.wav", &[]),
                (Role::HatO, "Open Hat.wav", &[]),
                (Role::TomMid, "Tom-2.wav", &[]),
                (Role::TomHi, "Tom-1.wav", &[]),
                (Role::CongaHi, "Conga H.wav", &[]),
                (Role::CongaLo, "Conga L.wav", &[]),
                (Role::Clave, "Claves.wav", &[]),
                (Role::Shaker, "Cabasa.wav", &["Maracas.wav", "Shaker.wav"]),
                (
                    Role::Perc,
                    "Agogo Bell.wav",
                    &["Timbale.wav", "Triangle.wav", "Wood Block H.wav", "Wood Block L.wav"],
                ),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn the_tr606_folder_plain_before_od() {
        let files = [
            "Bassdrum.wav",
            "Cymbal.wav",
            "Hat Closed.wav",
            "Hat Open.wav",
            "Snaredrum.wav",
            "Tom H.wav",
            "Tom L.wav",
            "TR606Cymb01.wav",
            "TR606Cymb02.wav",
            "TR606Cymb03.wav",
            "TR606Cymb04.wav",
            "TR606Cymb05.wav",
            "TR606Cymb_OD.wav",
            "TR606Hat_C01.wav",
            "TR606Hat_C02.wav",
            "TR606Hat_C03.wav",
            "TR606Hat_C04.wav",
            "TR606Hat_C05.wav",
            "TR606Hat_C_OD.wav",
            "TR606Hat_O01.wav",
            "TR606Hat_O02.wav",
            "TR606Hat_O03.wav",
            "TR606Hat_O04.wav",
            "TR606Hat_O05.wav",
            "TR606Hat_O_OD.wav",
            "TR606Hat_P01.wav",
            "TR606Hat_P02.wav",
            "TR606Hat_P03.wav",
            "TR606Hat_P04.wav",
            "TR606Hat_P05.wav",
            "TR606Hat_P_OD.wav",
            "TR606Kick01.wav",
            "TR606Kick02.wav",
            "TR606Kick03.wav",
            "TR606Kick04.wav",
            "TR606Kick05.wav",
            "TR606Kick_OD.wav",
            "TR606Snare01.wav",
            "TR606Snare02.wav",
            "TR606Snare03.wav",
            "TR606Snare04.wav",
            "TR606Snare05.wav",
            "TR606Snare_OD.wav",
            "TR606TomHi01.wav",
            "TR606TomHi02.wav",
            "TR606TomHi03.wav",
            "TR606TomHi04.wav",
            "TR606TomHi05.wav",
            "TR606TomHi_OD.wav",
            "TR606TomLo01.wav",
            "TR606TomLo02.wav",
            "TR606TomLo03.wav",
            "TR606TomLo04.wav",
            "TR606TomLo05.wav",
            "TR606TomLo_OD.wav",
        ];
        let k = map("Roland TR-606", &files);
        check(
            &k,
            &[
                (
                    Role::Kick,
                    "TR606Kick01.wav",
                    &[
                        "TR606Kick03.wav",
                        "TR606Kick04.wav",
                        "TR606Kick05.wav",
                        "TR606Kick_OD.wav",
                    ],
                ),
                (Role::Kick2, "TR606Kick02.wav", &[]),
                (
                    Role::Snare,
                    "TR606Snare01.wav",
                    &[
                        "TR606Snare03.wav",
                        "TR606Snare04.wav",
                        "TR606Snare05.wav",
                        "TR606Snare_OD.wav",
                    ],
                ),
                (Role::Snare2, "TR606Snare02.wav", &[]),
                (
                    Role::HatC,
                    "TR606Hat_C01.wav",
                    &[
                        "TR606Hat_C02.wav",
                        "TR606Hat_C03.wav",
                        "TR606Hat_C04.wav",
                        "TR606Hat_C05.wav",
                    ],
                ),
                (
                    Role::HatP,
                    "TR606Hat_P01.wav",
                    &[
                        "TR606Hat_P02.wav",
                        "TR606Hat_P03.wav",
                        "TR606Hat_P04.wav",
                        "TR606Hat_P05.wav",
                    ],
                ),
                (
                    Role::HatO,
                    "TR606Hat_O01.wav",
                    &[
                        "TR606Hat_O02.wav",
                        "TR606Hat_O03.wav",
                        "TR606Hat_O04.wav",
                        "TR606Hat_O05.wav",
                    ],
                ),
                (Role::Crash, "Cymbal.wav", &[]),
                (
                    Role::TomLo,
                    "TR606TomLo01.wav",
                    &[
                        "TR606TomLo02.wav",
                        "TR606TomLo03.wav",
                        "TR606TomLo04.wav",
                        "TR606TomLo05.wav",
                    ],
                ),
                (
                    Role::TomHi,
                    "TR606TomHi01.wav",
                    &[
                        "TR606TomHi02.wav",
                        "TR606TomHi03.wav",
                        "TR606TomHi04.wav",
                        "TR606TomHi05.wav",
                    ],
                ),
            ],
        );
        // "Cymb" is no keyword (left to a map file).
        assert_eq!(
            unmapped(&k),
            [
                "TR606Cymb01.wav",
                "TR606Cymb02.wav",
                "TR606Cymb03.wav",
                "TR606Cymb04.wav",
                "TR606Cymb05.wav",
                "TR606Cymb_OD.wav",
            ]
        );
    }

    // REQ: DRM-1
    #[test]
    fn variants_sort_after_plain_names() {
        // The MPC-60's gated hits: the plain kick first, the gated one second; a variant alone still plays.
        let k = map(
            "Akai MPC-60",
            &["Bass.wav", "Bassdrum Gated.wav", "Bassdrum.wav", "Rim Gated.wav"],
        );
        check(
            &k,
            &[
                (Role::Kick, "Bassdrum.wav", &[]),
                (Role::Kick2, "Bassdrum Gated.wav", &[]),
                (Role::Rim, "Rim Gated.wav", &[]),
            ],
        );
        assert_eq!(unmapped(&k), ["Bass.wav"]);
        // Every variant word, in any case, loses to a plain name with a higher number.
        let words = [
            "OD",
            "overdrive",
            "Dist",
            "DISTORTED",
            "gated",
            "Reverse",
            "reversed",
            "FX",
        ];
        for w in words {
            let variant = format!("Clap {w}.wav");
            let k = map("", &[variant.as_str(), "Clap 7.wav"]);
            check(&k, &[(Role::Clap, "Clap 7.wav", &[variant.as_str()])]);
        }
        // Whole words only: these are plain names (no number = 0, so they come first).
        for w in ["Odd", "Rev", "Room", "Drive", "Gate"] {
            let plain = format!("Clap {w}.wav");
            let k = map("", &["Clap 7.wav", plain.as_str()]);
            check(&k, &[(Role::Clap, plain.as_str(), &["Clap 7.wav"])]);
        }
        // The machine's own names still come first: its variant before a generic plain name.
        let k = map("Roland TR-606", &["Bassdrum.wav", "TR606Kick_OD.wav"]);
        check(
            &k,
            &[
                (Role::Kick, "TR606Kick_OD.wav", &[]),
                (Role::Kick2, "Bassdrum.wav", &[]),
            ],
        );
        // Only the name's words after the machine's count, not the folder's or the machine's own.
        let k = map("", &["FX/Clap 2.wav", "Clap 3.wav"]);
        check(&k, &[(Role::Clap, "FX/Clap 2.wav", &["Clap 3.wav"])]);
        let k = map("Box FX", &["Box Clap Gated 1.wav", "Box FX Clap 2.wav"]);
        check(&k, &[(Role::Clap, "Box FX Clap 2.wav", &["Box Clap Gated 1.wav"])]);
        // Two variants: the lower number first.
        let k = map("", &["Clap Gated 2.wav", "Clap OD 1.wav"]);
        check(&k, &[(Role::Clap, "Clap OD 1.wav", &["Clap Gated 2.wav"])]);
    }
}

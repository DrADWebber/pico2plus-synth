// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The settings file `/synth.json` (SPEC §15.7, CFG-1, DECISIONS D-25): a small streaming JSON reader with no heap,
//! the typed `Settings` read with it, and a writer for boards that keep the document in flash.
//!
//! The reader (`Reader`) is a pull parser over the whole file in memory: objects, arrays, strings (escapes
//! `\" \\ \/ \b \f \n \r \t \uXXXX`, surrogate pairs included), numbers, `true`, `false`, `null`. Strings are
//! returned undecoded (`JsonStr`) and decoded on demand, so nothing is copied that isn't kept. Nesting is limited to
//! `MAX_DEPTH`. Errors carry the line and column (1-based; the column counts characters).
//!
//! `Settings::parse` skips unknown keys at any depth. A known key with a value of the wrong type, a string too long
//! for its field, too many stations or a Morse speed outside 8–25 is an error, so a typo is reported rather than
//! silently ignored. `null` for a string means empty. The Wi-Fi password is never shown by `Debug` or `Display`.
//! The exceptions are `board` and `packs` (PLAN M10.6): a bad value there is only a warning (`Settings::warning`, with
//! its line) and the key stays `auto`, so a typo can't cost the rest of the file; the probes then decide.

use core::fmt;

use heapless::{String, Vec};

use crate::board::{BoardSetting, Packs, PacksSetting};
use crate::config_cmd::Key;
use crate::ui::announce::{LEVEL_DEFAULT, Level, REPEAT_S_DEFAULT, REPEAT_S_MAX};
use crate::ui::menu::{PATH_MAX, Source};
use crate::ui::morse::{WPM_DEFAULT, WPM_MAX, WPM_MIN};

/// The deepest nesting of objects and arrays the reader accepts.
pub const MAX_DEPTH: u8 = 16;
/// `wifi.ssid`, bytes (the 802.11 limit).
pub const SSID_MAX: usize = 32;
/// `wifi.password`, bytes (WPA2's 63 characters plus room).
pub const PASSWORD_MAX: usize = 64;
/// `start.source` and `start.set`.
pub const WORD_MAX: usize = 16;
/// `start.style`.
pub const STYLE_MAX: usize = 24;
/// `start.font`, a path on the card.
pub const FONT_MAX: usize = PATH_MAX;
/// Entries in `radio`.
pub const STATIONS_MAX: usize = 16;
/// `radio[].name`.
pub const STATION_NAME_MAX: usize = 32;
/// `radio[].url`.
pub const URL_MAX: usize = 192;
/// `drums.kit`: a kit's name (as `kit::map::NAME_MAX`).
pub const KIT_MAX: usize = crate::kit::map::NAME_MAX;
/// `drums.bank`: a bank's path on the card.
pub const BANK_MAX: usize = 128;

/// What went wrong.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorKind {
    /// The file is not UTF-8.
    BadUtf8,
    /// The file ends inside a value.
    UnexpectedEnd,
    /// A character that can't be here.
    UnexpectedChar,
    /// A bad `\` escape or a lone surrogate.
    BadEscape,
    /// A raw control character (below U+0020) in a string.
    ControlChar,
    BadNumber,
    /// Nesting deeper than `MAX_DEPTH`.
    TooDeep,
    /// Something after the document.
    TrailingChars,
    /// A known key's value has the wrong type.
    WrongType,
    /// A string longer than its field.
    TooLong,
    /// More entries than the list holds.
    TooMany,
    /// A number outside its range.
    OutOfRange,
    /// A word the key doesn't know (`morse.send`).
    UnknownValue,
}

impl ErrorKind {
    pub const fn message(self) -> &'static str {
        match self {
            ErrorKind::BadUtf8 => "not UTF-8",
            ErrorKind::UnexpectedEnd => "unexpected end of file",
            ErrorKind::UnexpectedChar => "unexpected character",
            ErrorKind::BadEscape => "bad escape in string",
            ErrorKind::ControlChar => "control character in string",
            ErrorKind::BadNumber => "bad number",
            ErrorKind::TooDeep => "nested too deeply",
            ErrorKind::TrailingChars => "text after the end",
            ErrorKind::WrongType => "wrong type of value",
            ErrorKind::TooLong => "string too long",
            ErrorKind::TooMany => "too many entries",
            ErrorKind::OutOfRange => "number out of range",
            ErrorKind::UnknownValue => "unknown value",
        }
    }
}

/// An error and where it is (line and column from 1; the column counts characters).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ConfigError {
    pub kind: ErrorKind,
    pub line: u32,
    pub column: u32,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}: {}", self.line, self.column, self.kind.message())
    }
}

/// Line and column of byte `pos` in `src`.
fn locate(src: &[u8], pos: usize) -> (u32, u32) {
    let (mut line, mut column) = (1_u32, 1_u32);
    for &b in src.iter().take(pos) {
        if b == b'\n' {
            line += 1;
            column = 1;
        } else if b & 0xC0 != 0x80 {
            column += 1;
        }
    }
    (line, column)
}

/// A string as written in the file (between the quotes, escapes not yet decoded; already checked).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct JsonStr<'a> {
    raw: &'a str,
}

impl<'a> JsonStr<'a> {
    pub fn raw(&self) -> &'a str {
        self.raw
    }

    /// The decoded characters.
    pub fn chars(&self) -> Unescape<'a> {
        Unescape { rest: self.raw.chars() }
    }

    /// The decoded string equals `s`.
    pub fn eq_str(&self, s: &str) -> bool {
        self.chars().eq(s.chars())
    }

    /// Decodes into `out` (cleared first); `false` if it doesn't fit (`out` then holds the start).
    pub fn decode_into<const N: usize>(&self, out: &mut String<N>) -> bool {
        out.clear();
        self.chars().all(|c| out.push(c).is_ok())
    }
}

/// The decoded characters of a `JsonStr`.
#[derive(Clone, Debug)]
pub struct Unescape<'a> {
    rest: core::str::Chars<'a>,
}

impl Unescape<'_> {
    fn hex4(&mut self) -> u32 {
        let mut v = 0;
        for _ in 0..4 {
            v = v * 16 + self.rest.next().and_then(|c| c.to_digit(16)).unwrap_or(0);
        }
        v
    }
}

impl Iterator for Unescape<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        let c = self.rest.next()?;
        if c != '\\' {
            return Some(c);
        }
        Some(match self.rest.next()? {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let hi = self.hex4();
                let code = if (0xD800..=0xDBFF).contains(&hi) {
                    // The reader checked that a low surrogate follows.
                    self.rest.next();
                    self.rest.next();
                    let lo = self.hex4();
                    0x10000 + ((hi - 0xD800) << 10) + lo.saturating_sub(0xDC00)
                } else {
                    hi
                };
                char::from_u32(code).unwrap_or('\u{FFFD}')
            }
            other => other,
        })
    }
}

/// A number as written in the file (already checked against JSON's grammar).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct JsonNumber<'a> {
    raw: &'a str,
}

impl<'a> JsonNumber<'a> {
    pub fn raw(&self) -> &'a str {
        self.raw
    }

    /// The value if it is an integer written without a fraction or exponent and fits an `i32`.
    pub fn as_i32(&self) -> Option<i32> {
        let (neg, digits) = match self.raw.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, self.raw),
        };
        let mut v: i64 = 0;
        for b in digits.bytes() {
            if !b.is_ascii_digit() {
                return None;
            }
            v = v.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
        }
        i32::try_from(if neg { -v } else { v }).ok()
    }

    /// The value as the nearest `f32` (to about 7 digits); beyond the `f32` range it saturates to ±`f32::MAX`.
    pub fn as_f32(&self) -> f32 {
        let mut mantissa: u64 = 0;
        let mut exp: i32 = 0;
        let mut neg = false;
        let mut fraction = false;
        let mut bytes = self.raw.bytes().peekable();
        while let Some(b) = bytes.next() {
            match b {
                b'-' => neg = true,
                b'.' => fraction = true,
                b'0'..=b'9' => {
                    if mantissa < 100_000_000_000_000_000 {
                        mantissa = mantissa * 10 + u64::from(b - b'0');
                        if fraction {
                            exp -= 1;
                        }
                    } else if !fraction {
                        exp += 1;
                    }
                }
                b'e' | b'E' => {
                    let mut e: i32 = 0;
                    let mut e_neg = false;
                    for b in bytes.by_ref() {
                        match b {
                            b'-' => e_neg = true,
                            b'0'..=b'9' => e = (e * 10 + i32::from(b - b'0')).min(1000),
                            _ => {}
                        }
                    }
                    exp += if e_neg { -e } else { e };
                }
                _ => {}
            }
        }
        let mut scale = 1.0_f32;
        for _ in 0..exp.unsigned_abs().min(64) {
            scale *= 10.0;
        }
        let mut x = mantissa as f32;
        if exp < 0 {
            x /= scale;
        } else {
            x *= scale;
        }
        if !x.is_finite() {
            x = f32::MAX;
        }
        if neg { -x } else { x }
    }
}

/// One step through the document.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Event<'a> {
    BeginObject,
    EndObject,
    BeginArray,
    EndArray,
    /// A key in an object; its value follows.
    Key(JsonStr<'a>),
    Str(JsonStr<'a>),
    Num(JsonNumber<'a>),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Before the document.
    Start,
    /// After `{`: a key or `}`.
    KeyOrEnd,
    /// After `,` in an object: a key.
    Key,
    /// After a key: `:`.
    Colon,
    /// After `:` or `,` in an array: a value.
    Value,
    /// After `[`: a value or `]`.
    ValueOrEnd,
    /// After a value: `,` or the container's end.
    AfterValue,
    /// After the document: only white space.
    Done,
}

/// The streaming JSON reader.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    src: &'a str,
    pos: usize,
    /// Where the last token started (for `error`).
    tok: usize,
    state: State,
    depth: u8,
    /// Bit `i` set: nesting level `i` is an array.
    arrays: u32,
}

impl<'a> Reader<'a> {
    /// A reader of `src` (a UTF-8 byte-order mark at the start is skipped).
    pub fn new(src: &'a str) -> Self {
        let pos = if src.starts_with('\u{FEFF}') { 3 } else { 0 };
        Reader {
            src,
            pos,
            tok: pos,
            state: State::Start,
            depth: 0,
            arrays: 0,
        }
    }

    /// A reader of the file's bytes, which must be UTF-8.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, ConfigError> {
        match core::str::from_utf8(bytes) {
            Ok(src) => Ok(Reader::new(src)),
            Err(e) => {
                let (line, column) = locate(bytes, e.valid_up_to());
                Err(ConfigError {
                    kind: ErrorKind::BadUtf8,
                    line,
                    column,
                })
            }
        }
    }

    /// Where the last token read starts in the text (bytes; `kit::bank::put_pattern` finds a pattern's object).
    pub fn token_start(&self) -> usize {
        self.tok
    }

    /// How far the text has been read (bytes): just past the last token.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// An error of `kind` at the start of the last token read (for errors found by the caller).
    pub fn error(&self, kind: ErrorKind) -> ConfigError {
        self.error_at(kind, self.tok)
    }

    fn error_at(&self, kind: ErrorKind, pos: usize) -> ConfigError {
        let (line, column) = locate(self.src.as_bytes(), pos);
        ConfigError { kind, line, column }
    }

    fn here(&self, kind: ErrorKind) -> ConfigError {
        self.error_at(kind, self.pos)
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn top_is_array(&self) -> bool {
        self.depth > 0 && (self.arrays >> (self.depth - 1)) & 1 == 1
    }

    fn push(&mut self, array: bool) -> Result<(), ConfigError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.here(ErrorKind::TooDeep));
        }
        let bit = 1_u32 << self.depth;
        if array {
            self.arrays |= bit;
        } else {
            self.arrays &= !bit;
        }
        self.depth += 1;
        self.pos += 1;
        Ok(())
    }

    fn pop(&mut self) {
        self.pos += 1;
        self.depth = self.depth.saturating_sub(1);
        self.after_value();
    }

    fn after_value(&mut self) {
        self.state = if self.depth == 0 {
            State::Done
        } else {
            State::AfterValue
        };
    }

    /// The next event, `Ok(None)` after the whole document.
    pub fn read(&mut self) -> Result<Option<Event<'a>>, ConfigError> {
        loop {
            while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
                self.pos += 1;
            }
            self.tok = self.pos;
            let Some(c) = self.peek() else {
                return if self.state == State::Done {
                    Ok(None)
                } else {
                    Err(self.here(ErrorKind::UnexpectedEnd))
                };
            };
            match self.state {
                State::Done => return Err(self.here(ErrorKind::TrailingChars)),
                State::Colon => {
                    if c != b':' {
                        return Err(self.here(ErrorKind::UnexpectedChar));
                    }
                    self.pos += 1;
                    self.state = State::Value;
                }
                State::AfterValue => {
                    let array = self.top_is_array();
                    match c {
                        b',' => {
                            self.pos += 1;
                            self.state = if array { State::Value } else { State::Key };
                        }
                        b'}' if !array => {
                            self.pop();
                            return Ok(Some(Event::EndObject));
                        }
                        b']' if array => {
                            self.pop();
                            return Ok(Some(Event::EndArray));
                        }
                        _ => return Err(self.here(ErrorKind::UnexpectedChar)),
                    }
                }
                State::KeyOrEnd | State::Key => {
                    if c == b'}' && self.state == State::KeyOrEnd {
                        self.pop();
                        return Ok(Some(Event::EndObject));
                    }
                    if c != b'"' {
                        return Err(self.here(ErrorKind::UnexpectedChar));
                    }
                    let key = self.string()?;
                    self.state = State::Colon;
                    return Ok(Some(Event::Key(key)));
                }
                State::ValueOrEnd if c == b']' => {
                    self.pop();
                    return Ok(Some(Event::EndArray));
                }
                State::Start | State::Value | State::ValueOrEnd => return self.value(c).map(Some),
            }
        }
    }

    /// Skips the value that comes next (after a `Key`), however deeply nested.
    pub fn skip_value(&mut self) -> Result<(), ConfigError> {
        let mut level = 0_u32;
        loop {
            match self.read()? {
                None => return Err(self.here(ErrorKind::UnexpectedEnd)),
                Some(Event::BeginObject | Event::BeginArray) => level += 1,
                Some(Event::EndObject | Event::EndArray) => level = level.saturating_sub(1),
                Some(_) => {}
            }
            if level == 0 {
                return Ok(());
            }
        }
    }

    fn value(&mut self, c: u8) -> Result<Event<'a>, ConfigError> {
        match c {
            b'{' => {
                self.push(false)?;
                self.state = State::KeyOrEnd;
                Ok(Event::BeginObject)
            }
            b'[' => {
                self.push(true)?;
                self.state = State::ValueOrEnd;
                Ok(Event::BeginArray)
            }
            b'"' => {
                let s = self.string()?;
                self.after_value();
                Ok(Event::Str(s))
            }
            b't' => self.literal("true", Event::Bool(true)),
            b'f' => self.literal("false", Event::Bool(false)),
            b'n' => self.literal("null", Event::Null),
            b'-' | b'0'..=b'9' => {
                let n = self.number()?;
                self.after_value();
                Ok(Event::Num(n))
            }
            _ => Err(self.here(ErrorKind::UnexpectedChar)),
        }
    }

    fn literal(&mut self, word: &str, event: Event<'a>) -> Result<Event<'a>, ConfigError> {
        let end = self.pos + word.len();
        if self.src.as_bytes().get(self.pos..end) != Some(word.as_bytes()) {
            return Err(self.here(ErrorKind::UnexpectedChar));
        }
        self.pos = end;
        self.after_value();
        Ok(event)
    }

    /// A string starting at the `"` under `pos`.
    fn string(&mut self) -> Result<JsonStr<'a>, ConfigError> {
        self.pos += 1;
        let start = self.pos;
        loop {
            match self.peek() {
                None => return Err(self.here(ErrorKind::UnexpectedEnd)),
                Some(b'"') => {
                    let raw = self.src.get(start..self.pos).ok_or(self.here(ErrorKind::BadUtf8))?;
                    self.pos += 1;
                    return Ok(JsonStr { raw });
                }
                Some(b'\\') => self.escape()?,
                Some(0..=0x1F) => return Err(self.here(ErrorKind::ControlChar)),
                Some(_) => self.pos += 1,
            }
        }
    }

    /// Checks the escape at `pos` (a `\`) and steps over it.
    fn escape(&mut self) -> Result<(), ConfigError> {
        let at = self.pos;
        let bytes = self.src.as_bytes();
        let bad = self.here(ErrorKind::BadEscape);
        match bytes.get(at + 1) {
            None => Err(self.error_at(ErrorKind::UnexpectedEnd, at + 1)),
            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                self.pos = at + 2;
                Ok(())
            }
            Some(b'u') => {
                let hi = hex4(bytes, at + 2).ok_or(bad)?;
                if (0xDC00..=0xDFFF).contains(&hi) {
                    return Err(bad);
                }
                if (0xD800..=0xDBFF).contains(&hi) {
                    if bytes.get(at + 6..at + 8) != Some(b"\\u".as_slice()) {
                        return Err(bad);
                    }
                    let lo = hex4(bytes, at + 8).ok_or(bad)?;
                    if !(0xDC00..=0xDFFF).contains(&lo) {
                        return Err(bad);
                    }
                    self.pos = at + 12;
                } else {
                    self.pos = at + 6;
                }
                Ok(())
            }
            Some(_) => Err(bad),
        }
    }

    /// A number starting under `pos`, checked against JSON's grammar.
    fn number(&mut self) -> Result<JsonNumber<'a>, ConfigError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(self.here(ErrorKind::BadNumber)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.here(ErrorKind::BadNumber));
            }
            self.digits();
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.here(ErrorKind::BadNumber));
            }
            self.digits();
        }
        let raw = self
            .src
            .get(start..self.pos)
            .ok_or(self.error_at(ErrorKind::BadNumber, start))?;
        Ok(JsonNumber { raw })
    }

    fn digits(&mut self) {
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
    }
}

fn hex4(bytes: &[u8], at: usize) -> Option<u32> {
    let mut v = 0;
    for i in 0..4 {
        v = v * 16 + char::from(*bytes.get(at + i)?).to_digit(16)?;
    }
    Some(v)
}

/// `wifi`. `Debug` hides the password.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Wifi {
    pub ssid: String<SSID_MAX>,
    pub password: String<PASSWORD_MAX>,
}

impl fmt::Debug for Wifi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wifi")
            .field("ssid", &self.ssid.as_str())
            .field("password", &format_args!("<hidden>"))
            .finish()
    }
}

/// `start`: the start-up source. Kept as written; `menu_source` reads the generator and live sources.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Start {
    /// `generator`, `live`, … (as in the file).
    pub source: String<WORD_MAX>,
    /// `engines`, `font`, `sid`.
    pub set: String<WORD_MAX>,
    pub style: String<STYLE_MAX>,
    /// A SoundFont path on the card.
    pub font: String<FONT_MAX>,
    /// The generator's drums (SPEC §16.12, DRM-6): `kit` plays them on `drums.kit` (the engines set); empty or
    /// `own`: its own drums.
    pub drums: String<WORD_MAX>,
}

impl Start {
    /// The menu source for `source` = `generator` | `live` and `set` = `engines` | `font` | `sid` (any case), or
    /// `source` = `drums` (the drum machine, SPEC §16.8; `set` ignored); `None` for anything else.
    pub fn menu_source(&self) -> Option<Source> {
        if self.source.eq_ignore_ascii_case("drums") {
            return Some(Source::Drums);
        }
        let generator = if self.source.eq_ignore_ascii_case("generator") {
            true
        } else if self.source.eq_ignore_ascii_case("live") {
            false
        } else {
            return None;
        };
        Some(match (generator, set_name(&self.set)) {
            (true, SetName::Engines) => Source::GenEngines,
            (true, SetName::Font) => Source::GenFont,
            (true, SetName::Sid) => Source::GenSid,
            (false, SetName::Engines) => Source::LiveEngines,
            (false, SetName::Font) => Source::LiveFont,
            (false, SetName::Sid) => Source::LiveSid,
            (_, SetName::Other) => return None,
        })
    }

    /// `drums` is `kit` (any case): the generator plays its drums on the sample kit `drums.kit` names.
    pub fn kit_drums(&self) -> bool {
        self.drums.eq_ignore_ascii_case("kit")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetName {
    Engines,
    Font,
    Sid,
    Other,
}

fn set_name(s: &str) -> SetName {
    if s.eq_ignore_ascii_case("engines") {
        SetName::Engines
    } else if s.eq_ignore_ascii_case("font") {
        SetName::Font
    } else if s.eq_ignore_ascii_case("sid") {
        SetName::Sid
    } else {
        SetName::Other
    }
}

/// One `radio` entry.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Station {
    pub name: String<STATION_NAME_MAX>,
    pub url: String<URL_MAX>,
}

/// `drums`: the drum machine's kit and bank at start-up (SPEC §16.8). Empty: none named (the board's own choice).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Drums {
    /// A kit's name (`/synth/kits/maps/<kit>.json`, or a folder in `/synth/kits/`).
    pub kit: String<KIT_MAX>,
    /// A bank file on the card (`/synth/patterns/user.json`), or `User` (the grid editor's bank in the board's flash);
    /// empty: the factory bank.
    pub bank: String<BANK_MAX>,
}

/// The whole settings file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Settings {
    pub wifi: Option<Wifi>,
    pub start: Option<Start>,
    pub radio: Vec<Station, STATIONS_MAX>,
    /// `morse.wpm`, `WPM_MIN..=WPM_MAX`.
    pub morse_wpm: u8,
    /// `morse.send`: how much is sent (`off`, `errors`, `changes` or `on`, `all`; UI-13).
    pub morse_send: Level,
    /// `morse.repeat`: the status is sent again this many seconds after the last message, `0..=REPEAT_S_MAX`, 0
    /// never (SPEC §15.6 "Repeat").
    pub morse_repeat: u16,
    pub drums: Option<Drums>,
    /// `board`: `auto` (the default) or a board's name; wins over the start-up probes (SPEC §15.9).
    pub board: BoardSetting,
    /// `packs`: `auto` (the default), `none`, a pack's name or a list of them (`audio`, `gfx`).
    pub packs: PacksSetting,
    /// The first value that was ignored with a warning (`board`, `packs`), where it is.
    pub warning: Option<ConfigError>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

/// `write_json` ran out of room.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BufferFull;

impl Settings {
    /// No file: no Wi-Fi, no start entry, no stations, Morse at `WPM_DEFAULT`.
    pub const fn new() -> Self {
        Settings {
            wifi: None,
            start: None,
            radio: Vec::new(),
            morse_wpm: WPM_DEFAULT,
            morse_send: LEVEL_DEFAULT,
            morse_repeat: REPEAT_S_DEFAULT,
            drums: None,
            board: BoardSetting::Auto,
            packs: PacksSetting::Auto,
            warning: None,
        }
    }

    /// Reads the settings file.
    pub fn parse(bytes: &[u8]) -> Result<Settings, ConfigError> {
        let mut s = Settings::new();
        s.parse_into(bytes)?;
        Ok(s)
    }

    /// Reads the settings file into `self` in place (the firmware's copy is a static: no 4 KB `Settings` on the
    /// stack). Every field is reset first; after an error the fields read so far stay (the caller goes on with
    /// `Settings::new()`'s values by calling `reset`).
    pub fn parse_into(&mut self, bytes: &[u8]) -> Result<(), ConfigError> {
        self.reset();
        let s = self;
        let mut r = Reader::from_bytes(bytes)?;
        begin_object(&mut r)?;
        while let Some(key) = next_key(&mut r)? {
            if key.eq_str("wifi") {
                let mut w = s.wifi.take().unwrap_or_default();
                begin_object(&mut r)?;
                while let Some(k) = next_key(&mut r)? {
                    if k.eq_str("ssid") {
                        read_string(&mut r, &mut w.ssid)?;
                    } else if k.eq_str("password") {
                        read_string(&mut r, &mut w.password)?;
                    } else {
                        r.skip_value()?;
                    }
                }
                s.wifi = Some(w);
            } else if key.eq_str("start") {
                let mut st = s.start.take().unwrap_or_default();
                begin_object(&mut r)?;
                while let Some(k) = next_key(&mut r)? {
                    if k.eq_str("source") {
                        read_string(&mut r, &mut st.source)?;
                    } else if k.eq_str("set") {
                        read_string(&mut r, &mut st.set)?;
                    } else if k.eq_str("style") {
                        read_string(&mut r, &mut st.style)?;
                    } else if k.eq_str("font") {
                        read_string(&mut r, &mut st.font)?;
                    } else if k.eq_str("drums") {
                        read_string(&mut r, &mut st.drums)?;
                    } else {
                        r.skip_value()?;
                    }
                }
                s.start = Some(st);
            } else if key.eq_str("radio") {
                s.radio.clear();
                read_radio(&mut r, &mut s.radio)?;
            } else if key.eq_str("drums") {
                let mut d = s.drums.take().unwrap_or_default();
                begin_object(&mut r)?;
                while let Some(k) = next_key(&mut r)? {
                    if k.eq_str("kit") {
                        read_string(&mut r, &mut d.kit)?;
                    } else if k.eq_str("bank") {
                        read_string(&mut r, &mut d.bank)?;
                    } else {
                        r.skip_value()?;
                    }
                }
                s.drums = Some(d);
            } else if key.eq_str("morse") {
                begin_object(&mut r)?;
                while let Some(k) = next_key(&mut r)? {
                    if k.eq_str("wpm") {
                        s.morse_wpm = read_wpm(&mut r)?;
                    } else if k.eq_str("send") {
                        s.morse_send = read_level(&mut r)?;
                    } else if k.eq_str("repeat") {
                        s.morse_repeat = read_repeat(&mut r)?;
                    } else {
                        r.skip_value()?;
                    }
                }
            } else if key.eq_str("board") {
                s.board = read_board(&mut r, &mut s.warning)?;
            } else if key.eq_str("packs") {
                s.packs = read_packs(&mut r, &mut s.warning)?;
            } else {
                r.skip_value()?;
            }
        }
        match r.read()? {
            None => Ok(()),
            Some(_) => Err(r.error(ErrorKind::TrailingChars)),
        }
    }

    /// Back to `Settings::new()`, in place.
    pub fn reset(&mut self) {
        self.wifi = None;
        self.start = None;
        self.radio.clear();
        self.morse_wpm = WPM_DEFAULT;
        self.morse_send = LEVEL_DEFAULT;
        self.morse_repeat = REPEAT_S_DEFAULT;
        self.drums = None;
        self.board = BoardSetting::Auto;
        self.packs = PacksSetting::Auto;
        self.warning = None;
    }

    /// The settings as a JSON document in `out` (the flash copy on boards without a card; includes the password);
    /// the number of bytes written.
    pub fn write_json(&self, out: &mut [u8]) -> Result<usize, BufferFull> {
        let mut w = Out { buf: out, len: 0 };
        self.write_to(&mut w, &|_| true).map_err(|_| BufferFull)?;
        Ok(w.len)
    }

    /// The length of `write_json`'s document.
    pub fn json_len(&self) -> usize {
        self.json_len_of(&|_| true)
    }

    /// Bytes `at..at + out.len()` of `write_json`'s document into `out` (`BlobStore::write_with` makes the flash copy
    /// this way, with no buffer for the whole); the number put (fewer at the document's end).
    pub fn json_part(&self, at: usize, out: &mut [u8]) -> usize {
        self.json_part_of(at, out, &|_| true)
    }

    /// [`Settings::json_len`] of a document that holds only the keys `keep` says (`board` and `packs` always): the
    /// others as their defaults (empty, no stations: left out). `config save` on a board with a card (PLAN M10.3,
    /// SPEC §15.7): what the card set is not copied into flash.
    pub fn json_len_of(&self, keep: &dyn Fn(Key) -> bool) -> usize {
        let mut w = Window {
            skip: 0,
            buf: &mut [],
            put: 0,
            total: 0,
        };
        let _ = self.write_to(&mut w, keep);
        w.total
    }

    /// [`Settings::json_part`] of [`Settings::json_len_of`]'s document.
    pub fn json_part_of(&self, at: usize, out: &mut [u8], keep: &dyn Fn(Key) -> bool) -> usize {
        let mut w = Window {
            skip: at,
            buf: out,
            put: 0,
            total: 0,
        };
        let _ = self.write_to(&mut w, keep);
        w.put
    }

    fn write_to<W: fmt::Write>(&self, w: &mut W, keep: &dyn Fn(Key) -> bool) -> fmt::Result {
        // A kept key's text, else empty.
        fn text<'a>(keep: &dyn Fn(Key) -> bool, key: Key, value: &'a str) -> &'a str {
            if keep(key) { value } else { "" }
        }
        let text = |key, value| text(keep, key, value);
        w.write_str("{\n")?;
        if let Some(wifi) = &self.wifi {
            let (ssid, password) = (text(Key::WifiSsid, &wifi.ssid), text(Key::WifiPassword, &wifi.password));
            // (Left out only when what isn't kept emptied it.)
            if !ssid.is_empty() || !password.is_empty() || (keep(Key::WifiSsid) && keep(Key::WifiPassword)) {
                w.write_str("  \"wifi\": { \"ssid\": ")?;
                quoted(w, ssid)?;
                w.write_str(", \"password\": ")?;
                quoted(w, password)?;
                w.write_str(" },\n")?;
            }
        }
        if let Some(st) = &self.start {
            let fields = [
                text(Key::StartSource, &st.source),
                text(Key::StartSet, &st.set),
                text(Key::StartStyle, &st.style),
                text(Key::StartFont, &st.font),
                text(Key::StartDrums, &st.drums),
            ];
            let all = [
                Key::StartSource,
                Key::StartSet,
                Key::StartStyle,
                Key::StartFont,
                Key::StartDrums,
            ];
            if fields.iter().any(|f| !f.is_empty()) || all.into_iter().all(keep) {
                let [source, set, style, font, drums] = fields;
                w.write_str("  \"start\": { \"source\": ")?;
                quoted(w, source)?;
                w.write_str(", \"set\": ")?;
                quoted(w, set)?;
                w.write_str(", \"style\": ")?;
                quoted(w, style)?;
                w.write_str(",\n             \"font\": ")?;
                quoted(w, font)?;
                if !drums.is_empty() {
                    w.write_str(", \"drums\": ")?;
                    quoted(w, drums)?;
                }
                w.write_str(" },\n")?;
            }
        }
        // The stations are one list: all of them when any `radio.N` is kept.
        let radio = if keep(Key::Radio(0)) {
            self.radio.as_slice()
        } else {
            &[]
        };
        w.write_str("  \"radio\": [")?;
        for (i, st) in radio.iter().enumerate() {
            w.write_str(if i == 0 {
                "\n    { \"name\": "
            } else {
                ",\n    { \"name\": "
            })?;
            quoted(w, &st.name)?;
            w.write_str(", \"url\": ")?;
            quoted(w, &st.url)?;
            w.write_str(" }")?;
        }
        w.write_str(if radio.is_empty() { "],\n" } else { "\n  ],\n" })?;
        if let Some(d) = &self.drums {
            let (kit, bank) = (text(Key::DrumsKit, &d.kit), text(Key::DrumsBank, &d.bank));
            if !kit.is_empty() || !bank.is_empty() || (keep(Key::DrumsKit) && keep(Key::DrumsBank)) {
                w.write_str("  \"drums\": { \"kit\": ")?;
                quoted(w, kit)?;
                w.write_str(", \"bank\": ")?;
                quoted(w, bank)?;
                w.write_str(" },\n")?;
            }
        }
        write!(w, "  \"board\": \"{}\",\n  \"packs\": ", self.board.name())?;
        match self.packs {
            PacksSetting::Auto => w.write_str("\"auto\"")?,
            PacksSetting::Fixed(k) => {
                w.write_str("[")?;
                let names = [(k.audio, "\"audio\""), (k.gfx, "\"gfx\"")];
                let mut first = true;
                for (_, name) in names.iter().filter(|(on, _)| *on) {
                    if !first {
                        w.write_str(", ")?;
                    }
                    w.write_str(name)?;
                    first = false;
                }
                w.write_str("]")?;
            }
        }
        w.write_str(",\n")?;
        write!(
            w,
            "  \"morse\": {{ \"wpm\": {}, \"send\": \"{}\", \"repeat\": {} }}\n}}\n",
            if keep(Key::MorseWpm) {
                self.morse_wpm
            } else {
                WPM_DEFAULT
            },
            if keep(Key::MorseSend) {
                self.morse_send
            } else {
                LEVEL_DEFAULT
            }
            .name(),
            if keep(Key::MorseRepeat) {
                self.morse_repeat
            } else {
                REPEAT_S_DEFAULT
            }
        )
    }
}

impl fmt::Display for Settings {
    /// A summary for the console; never the password.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.wifi {
            Some(w) => {
                let pw = if w.password.is_empty() {
                    "no password"
                } else {
                    "password set"
                };
                writeln!(f, "wifi: {} ({pw})", w.ssid)?;
            }
            None => writeln!(f, "wifi: none")?,
        }
        match &self.start {
            Some(s) if s.drums.is_empty() => {
                writeln!(f, "start: {} {} style {} font {}", s.source, s.set, s.style, s.font)?
            }
            Some(s) => writeln!(
                f,
                "start: {} {} style {} font {} drums {}",
                s.source, s.set, s.style, s.font, s.drums
            )?,
            None => writeln!(f, "start: default")?,
        }
        if let Some(d) = &self.drums {
            let bank = if d.bank.is_empty() { "factory" } else { d.bank.as_str() };
            writeln!(f, "drums: kit {} bank {bank}", d.kit)?;
        }
        match self.packs {
            PacksSetting::Auto => writeln!(f, "board: {}, packs: auto", self.board.name())?,
            PacksSetting::Fixed(k) => writeln!(f, "board: {}, packs: {k}", self.board.name())?,
        }
        writeln!(f, "radio: {} stations", self.radio.len())?;
        for st in &self.radio {
            writeln!(f, "  {}: {}", st.name, st.url)?;
        }
        write!(
            f,
            "morse: {} wpm, send {}, repeat {} s",
            self.morse_wpm,
            self.morse_send.name(),
            self.morse_repeat
        )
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

/// `fmt::Write` that keeps bytes `skip..skip + buf.len()` of what is written (and counts all of it); it stops the
/// writer once `buf` is full.
struct Window<'b> {
    skip: usize,
    buf: &'b mut [u8],
    put: usize,
    total: usize,
}

impl fmt::Write for Window<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let start = self.total;
        self.total += s.len();
        // The overlap of [start, total) with [skip, skip + buf.len()).
        let from = self.skip.max(start);
        let to = (self.skip + self.buf.len()).min(self.total);
        if from < to
            && let (Some(src), Some(dst)) = (
                s.as_bytes().get(from - start..to - start),
                self.buf.get_mut(from - self.skip..to - self.skip),
            )
        {
            dst.copy_from_slice(src);
            self.put = to - self.skip;
        }
        if !self.buf.is_empty() && self.put == self.buf.len() {
            return Err(fmt::Error);
        }
        Ok(())
    }
}

/// `board` and `packs` of a settings document, read without the rest (PLAN M10.3: the flash copy, before the
/// start-up's probes, where a whole `Settings` would be too big for the stack).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Overrides {
    pub board: BoardSetting,
    pub packs: PacksSetting,
    /// The first value ignored with a warning, as `Settings::warning`.
    pub warning: Option<ConfigError>,
}

/// Reads `board` and `packs` of a settings document (the other keys are skipped, not checked). An error in the
/// document's syntax is an error (the caller keeps both `auto`).
pub fn read_overrides(bytes: &[u8]) -> Result<Overrides, ConfigError> {
    let mut o = Overrides {
        board: BoardSetting::Auto,
        packs: PacksSetting::Auto,
        warning: None,
    };
    let mut r = Reader::from_bytes(bytes)?;
    begin_object(&mut r)?;
    while let Some(key) = next_key(&mut r)? {
        if key.eq_str("board") {
            o.board = read_board(&mut r, &mut o.warning)?;
        } else if key.eq_str("packs") {
            o.packs = read_packs(&mut r, &mut o.warning)?;
        } else {
            r.skip_value()?;
        }
    }
    match r.read()? {
        None => Ok(o),
        Some(_) => Err(r.error(ErrorKind::TrailingChars)),
    }
}

/// `s` as a JSON string with the escapes it needs.
fn quoted<W: fmt::Write>(w: &mut W, s: &str) -> fmt::Result {
    w.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => w.write_str("\\\"")?,
            '\\' => w.write_str("\\\\")?,
            '\n' => w.write_str("\\n")?,
            '\r' => w.write_str("\\r")?,
            '\t' => w.write_str("\\t")?,
            c if u32::from(c) < 0x20 => write!(w, "\\u{:04x}", u32::from(c))?,
            c => w.write_char(c)?,
        }
    }
    w.write_char('"')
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

/// `morse.send`: a `Level`'s name (or `on`).
fn read_level(r: &mut Reader<'_>) -> Result<Level, ConfigError> {
    match r.read()? {
        Some(Event::Str(s)) => {
            let mut word: String<8> = String::new();
            if !s.decode_into(&mut word) {
                return Err(r.error(ErrorKind::UnknownValue));
            }
            Level::parse(&word).ok_or_else(|| r.error(ErrorKind::UnknownValue))
        }
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

fn read_wpm(r: &mut Reader<'_>) -> Result<u8, ConfigError> {
    match r.read()? {
        Some(Event::Num(n)) => match n.as_i32() {
            Some(v) => match u8::try_from(v) {
                Ok(v) if (WPM_MIN..=WPM_MAX).contains(&v) => Ok(v),
                _ => Err(r.error(ErrorKind::OutOfRange)),
            },
            None => Err(r.error(ErrorKind::WrongType)),
        },
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// `morse.repeat`: seconds, `0..=REPEAT_S_MAX`.
fn read_repeat(r: &mut Reader<'_>) -> Result<u16, ConfigError> {
    match r.read()? {
        Some(Event::Num(n)) => match n.as_i32() {
            Some(v) => match u16::try_from(v) {
                Ok(v) if v <= REPEAT_S_MAX => Ok(v),
                _ => Err(r.error(ErrorKind::OutOfRange)),
            },
            None => Err(r.error(ErrorKind::WrongType)),
        },
        _ => Err(r.error(ErrorKind::WrongType)),
    }
}

/// Keeps the first warning.
fn warn(warning: &mut Option<ConfigError>, e: ConfigError) {
    if warning.is_none() {
        *warning = Some(e);
    }
}

/// Skips the rest of an object or array whose opening event was just read.
fn skip_rest(r: &mut Reader<'_>) -> Result<(), ConfigError> {
    let mut level = 1_u32;
    while level > 0 {
        match r.read()? {
            None => return Err(r.error(ErrorKind::UnexpectedEnd)),
            Some(Event::BeginObject | Event::BeginArray) => level += 1,
            Some(Event::EndObject | Event::EndArray) => level -= 1,
            Some(_) => {}
        }
    }
    Ok(())
}

/// Reads the next value as a short word: `Ok(Some)` a string that fits, `Ok(None)` anything else (a warning, the
/// value skipped).
fn read_word<'a>(
    r: &mut Reader<'a>,
    first: Option<Event<'a>>,
    warning: &mut Option<ConfigError>,
) -> Result<Option<String<WORD_MAX>>, ConfigError> {
    match first {
        Some(Event::Str(s)) => {
            let mut word = String::new();
            if s.decode_into(&mut word) {
                Ok(Some(word))
            } else {
                warn(warning, r.error(ErrorKind::UnknownValue));
                Ok(None)
            }
        }
        Some(Event::BeginObject | Event::BeginArray) => {
            warn(warning, r.error(ErrorKind::WrongType));
            skip_rest(r)?;
            Ok(None)
        }
        Some(_) => {
            warn(warning, r.error(ErrorKind::WrongType));
            Ok(None)
        }
        None => Err(r.error(ErrorKind::UnexpectedEnd)),
    }
}

/// `board`: `auto` or a board's name; anything else is a warning and `auto`.
fn read_board(r: &mut Reader<'_>, warning: &mut Option<ConfigError>) -> Result<BoardSetting, ConfigError> {
    let first = r.read()?;
    let Some(word) = read_word(r, first, warning)? else {
        return Ok(BoardSetting::Auto);
    };
    Ok(BoardSetting::parse(&word).unwrap_or_else(|| {
        warn(warning, r.error(ErrorKind::UnknownValue));
        BoardSetting::Auto
    }))
}

/// `packs`: `auto`, `none`, a pack's name, or a list of names (`[]` is none); anything else is a warning and `auto`.
fn read_packs(r: &mut Reader<'_>, warning: &mut Option<ConfigError>) -> Result<PacksSetting, ConfigError> {
    let first = r.read()?;
    if matches!(first, Some(Event::BeginArray)) {
        let mut packs = Packs::NONE;
        let mut ok = true;
        loop {
            let item = r.read()?;
            if matches!(item, Some(Event::EndArray)) {
                break;
            }
            match read_word(r, item, warning)? {
                Some(word) if packs.add(&word) => {}
                Some(_) => {
                    warn(warning, r.error(ErrorKind::UnknownValue));
                    ok = false;
                }
                None => ok = false,
            }
        }
        return Ok(if ok {
            PacksSetting::Fixed(packs)
        } else {
            PacksSetting::Auto
        });
    }
    let Some(word) = read_word(r, first, warning)? else {
        return Ok(PacksSetting::Auto);
    };
    let word = word.trim();
    if word.eq_ignore_ascii_case("auto") {
        return Ok(PacksSetting::Auto);
    }
    if word.eq_ignore_ascii_case("none") {
        return Ok(PacksSetting::Fixed(Packs::NONE));
    }
    let mut packs = Packs::NONE;
    if packs.add(word) {
        Ok(PacksSetting::Fixed(packs))
    } else {
        warn(warning, r.error(ErrorKind::UnknownValue));
        Ok(PacksSetting::Auto)
    }
}

/// `radio`: the stations.
fn read_radio(r: &mut Reader<'_>, out: &mut Vec<Station, STATIONS_MAX>) -> Result<(), ConfigError> {
    match r.read()? {
        Some(Event::BeginArray) => {}
        _ => return Err(r.error(ErrorKind::WrongType)),
    }
    loop {
        match r.read()? {
            Some(Event::EndArray) => return Ok(()),
            Some(Event::BeginObject) => {}
            _ => return Err(r.error(ErrorKind::WrongType)),
        }
        let at = r.error(ErrorKind::TooMany);
        let mut st = Station::default();
        while let Some(k) = next_key(r)? {
            if k.eq_str("name") {
                read_string(r, &mut st.name)?;
            } else if k.eq_str("url") {
                read_string(r, &mut st.url)?;
            } else {
                r.skip_value()?;
            }
        }
        if out.push(st).is_err() {
            return Err(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    const EXAMPLE: &str = r#"{
  "wifi":  { "ssid": "home", "password": "secret" },
  "start": { "source": "generator", "set": "font", "style": "house",
             "font": "/synth/soundfonts/GeneralUser-GS.sf2" },
  "radio": [ { "name": "Groove Salad", "url": "http://ice1.somafm.com/groovesalad-128-mp3" } ],
  "drums": { "kit": "Oberheim DMX", "bank": "User" },
  "morse": { "wpm": 12, "send": "changes", "repeat": 120 }
}"#;

    fn err(src: &str) -> ConfigError {
        match Settings::parse(src.as_bytes()) {
            Ok(s) => panic!("parsed: {s:?}"),
            Err(e) => e,
        }
    }

    /// All events of `src`, written compactly.
    fn events(src: &str) -> Result<StdString, ConfigError> {
        let mut r = Reader::new(src);
        let mut out = StdString::new();
        while let Some(e) = r.read()? {
            match e {
                Event::BeginObject => out.push('{'),
                Event::EndObject => out.push('}'),
                Event::BeginArray => out.push('['),
                Event::EndArray => out.push(']'),
                Event::Key(k) => out.push_str(&format!("k:{} ", k.chars().collect::<StdString>())),
                Event::Str(s) => out.push_str(&format!("s:{} ", s.chars().collect::<StdString>())),
                Event::Num(n) => out.push_str(&format!("n:{} ", n.raw())),
                Event::Bool(b) => out.push_str(&format!("b:{b} ")),
                Event::Null => out.push_str("null "),
            }
        }
        Ok(out)
    }

    // REQ: CFG-1, NET-1
    #[test]
    fn an_https_station_is_kept() {
        // Whether the board can play it depends on its network chip (`hal::Net::tls_connect`).
        let src = r#"{ "radio": [ { "name": "A", "url": "http://a/" }, { "name": "B", "url": "https://b/" } ] }"#;
        let s = Settings::parse(src.as_bytes()).unwrap();
        let names: StdVec<&str> = s.radio.iter().map(|st| st.name.as_str()).collect();
        assert_eq!(names, ["A", "B"]);
        assert!(s.warning.is_none());
    }

    // REQ: CFG-1
    #[test]
    fn the_spec_example_parses() {
        let s = Settings::parse(EXAMPLE.as_bytes()).expect("parse");
        let w = s.wifi.as_ref().expect("wifi");
        assert_eq!((w.ssid.as_str(), w.password.as_str()), ("home", "secret"));
        let st = s.start.as_ref().expect("start");
        assert_eq!(
            (st.source.as_str(), st.set.as_str(), st.style.as_str(), st.font.as_str()),
            ("generator", "font", "house", "/synth/soundfonts/GeneralUser-GS.sf2")
        );
        assert_eq!(st.menu_source(), Some(Source::GenFont));
        assert_eq!(s.radio.len(), 1);
        assert_eq!(s.radio[0].name.as_str(), "Groove Salad");
        assert_eq!(s.radio[0].url.as_str(), "http://ice1.somafm.com/groovesalad-128-mp3");
        assert_eq!(s.morse_wpm, 12);
        assert_eq!(s.morse_send, Level::Changes);
        // The file's 120 wins over the default (60).
        assert_eq!(s.morse_repeat, 120);
        let d = s.drums.as_ref().expect("drums");
        assert_eq!((d.kit.as_str(), d.bank.as_str()), ("Oberheim DMX", "User"));
    }

    // REQ: CFG-1
    #[test]
    fn parse_into_replaces_every_field_in_place() {
        let mut s = Settings::parse(EXAMPLE.as_bytes()).expect("parse");
        s.parse_into(br#"{"morse":{"wpm":20}}"#).expect("parse_into");
        assert!(s.wifi.is_none() && s.start.is_none() && s.radio.is_empty());
        assert_eq!(s.morse_wpm, 20);
        s.parse_into(EXAMPLE.as_bytes()).expect("again");
        assert_eq!(s, Settings::parse(EXAMPLE.as_bytes()).expect("parse"));
        // An error says where; `reset` then gives the defaults.
        let e = s.parse_into(b"{\n  \"start\": 5\n}").expect_err("bad");
        assert_eq!((e.line, e.column), (2, 12));
        s.reset();
        assert_eq!(s, Settings::new());
    }

    // REQ: CFG-1
    #[test]
    fn missing_sections_keep_their_defaults() {
        let s = Settings::parse(b"  {}  ").expect("parse");
        assert_eq!(s, Settings::new());
        assert_eq!(s.morse_wpm, WPM_DEFAULT);
        assert!(s.wifi.is_none() && s.start.is_none() && s.radio.is_empty());
        let s = Settings::parse("\u{FEFF}{\"morse\":{\"wpm\":25}}".as_bytes()).expect("BOM");
        assert_eq!(s.morse_wpm, 25);
    }

    // REQ: CFG-1, UI-13
    #[test]
    fn morse_send_sets_how_much_is_sent() {
        assert_eq!(Settings::new().morse_send, Level::Changes, "on out of the box (owner)");
        let s = Settings::parse(br#"{"morse": {"wpm": 20, "send": "errors"}}"#).expect("parse");
        assert_eq!((s.morse_wpm, s.morse_send), (20, Level::Errors));
        for (word, level) in [
            ("off", Level::Off),
            ("ALL", Level::All),
            ("on", Level::Changes),
            ("changes", Level::Changes),
        ] {
            let src = std::format!(r#"{{"morse": {{"send": "{word}"}}}}"#);
            assert_eq!(Settings::parse(src.as_bytes()).expect(word).morse_send, level);
        }
        let e = err(r#"{"morse": {"send": "loud"}}"#);
        assert_eq!(
            (e.kind, e.line, e.column),
            (ErrorKind::UnknownValue, 1, 20),
            "at the value"
        );
        assert_eq!(
            err(r#"{"morse": {"send": "a very long word"}}"#).kind,
            ErrorKind::UnknownValue
        );
        assert_eq!(err(r#"{"morse": {"send": 1}}"#).kind, ErrorKind::WrongType);
        // Written and read back; a parse resets it.
        let mut buf = [0_u8; 512];
        let n = s.write_json(&mut buf).expect("write");
        assert_eq!(Settings::parse(&buf[..n]).expect("read back").morse_send, Level::Errors);
        let mut t = s.clone();
        t.parse_into(b"{}").expect("parse_into");
        assert_eq!(t.morse_send, LEVEL_DEFAULT);
        assert!(std::format!("{s}").ends_with("morse: 20 wpm, send errors, repeat 60 s"));
    }

    // REQ: CFG-1, UI-13
    #[test]
    fn morse_repeat_sets_the_repeat_interval() {
        // The default is one idle minute (owner; it was 2).
        assert_eq!(Settings::new().morse_repeat, 60, "1 minute (owner)");
        let s = Settings::parse(br#"{"morse": {"repeat": 20}}"#).expect("parse");
        assert_eq!(s.morse_repeat, 20);
        assert_eq!(
            Settings::parse(br#"{"morse": {"repeat": 0}}"#).expect("0").morse_repeat,
            0,
            "0 is never"
        );
        assert_eq!(
            Settings::parse(br#"{"morse": {"repeat": 3600}}"#)
                .expect("an hour")
                .morse_repeat,
            3600
        );
        assert_eq!(err(r#"{"morse": {"repeat": 3601}}"#).kind, ErrorKind::OutOfRange);
        assert_eq!(err(r#"{"morse": {"repeat": -1}}"#).kind, ErrorKind::OutOfRange);
        assert_eq!(err(r#"{"morse": {"repeat": 1.5}}"#).kind, ErrorKind::WrongType);
        assert_eq!(err(r#"{"morse": {"repeat": "120"}}"#).kind, ErrorKind::WrongType);
        // Written and read back; a parse resets it; the console summary says it.
        let mut buf = [0_u8; 512];
        let n = s.write_json(&mut buf).expect("write");
        assert_eq!(Settings::parse(&buf[..n]).expect("read back").morse_repeat, 20);
        let mut t = s.clone();
        t.parse_into(b"{}").expect("parse_into");
        assert_eq!(t.morse_repeat, 60);
        let mut u = s.clone();
        u.reset();
        assert_eq!(u.morse_repeat, 60);
        assert!(std::format!("{s}").ends_with("repeat 20 s"));
    }

    // REQ: CFG-1
    #[test]
    fn the_reader_sees_every_kind_of_value() {
        let got = events(r#"{"a":[1,-2.5e3,0,true,false,null,"x",{},[]],"b":{"c":"d"}}"#).expect("events");
        assert_eq!(
            got,
            "{k:a [n:1 n:-2.5e3 n:0 b:true b:false null s:x {}[]]k:b {k:c s:d }}"
        );
        assert_eq!(events(" 42 ").expect("scalar"), "n:42 ");
    }

    // REQ: CFG-1
    #[test]
    fn string_escapes_decode_to_utf8() {
        let got = events(r#"["a\"b\\c\/d\b\f\n\r\t", "\u00e9\u20AC", "\ud83c\udfb9", "Ünï"]"#).expect("events");
        assert_eq!(got, "[s:a\"b\\c/d\u{8}\u{c}\n\r\t s:é€ s:🎹 s:Ünï ]");
        let j = JsonStr { raw: r"x\u0041" };
        assert!(j.eq_str("xA") && !j.eq_str("xa"));
        let mut small: String<1> = String::new();
        assert!(!j.decode_into(&mut small));
        let mut ok: String<8> = String::new();
        assert!(j.decode_into(&mut ok) && ok.as_str() == "xA");
    }

    // REQ: CFG-1
    #[test]
    fn numbers_read_as_i32_and_f32() {
        let n = |raw| JsonNumber { raw };
        assert_eq!(n("12").as_i32(), Some(12));
        assert_eq!(n("-7").as_i32(), Some(-7));
        assert_eq!(n("12.0").as_i32(), None);
        assert_eq!(n("1e2").as_i32(), None);
        assert_eq!(n("3000000000").as_i32(), None);
        assert_eq!(n("99999999999999999999999").as_i32(), None);
        for (raw, want) in [
            ("12", 12.0_f32),
            ("-0.5", -0.5),
            ("1.23456", 1.234_56),
            ("2.5e3", 2500.0),
            ("1E-2", 0.01),
            ("6.02e+23", 6.02e23),
            ("123456789012345678901234", 1.234_567_9e23),
        ] {
            let got = n(raw).as_f32();
            assert!((got - want).abs() <= want.abs() * 1e-6, "{raw}: {got}");
        }
        assert_eq!(n("1e999").as_f32(), f32::MAX);
        assert_eq!(n("-1e999").as_f32(), -f32::MAX);
        assert_eq!(n("1e-999").as_f32(), 0.0);
    }

    // REQ: CFG-1
    #[test]
    fn unknown_keys_are_skipped_at_any_depth() {
        let src = r#"{
            "future": { "deep": [ { "x": [1, 2, {"y": null}] }, "s" ], "n": 3 },
            "wifi": { "ssid": "a", "colour": [1, 2], "password": "b", "extra": {"z": {}} },
            "radio": [ { "name": "n", "bitrate": 128, "url": "u", "tags": ["a", {"b": 1}] } ],
            "morse": { "wpm": 20, "tone": 600.5 },
            "zzz": true
        }"#;
        let s = Settings::parse(src.as_bytes()).expect("parse");
        let w = s.wifi.expect("wifi");
        assert_eq!((w.ssid.as_str(), w.password.as_str()), ("a", "b"));
        assert_eq!((s.radio[0].name.as_str(), s.radio[0].url.as_str()), ("n", "u"));
        assert_eq!(s.morse_wpm, 20);
    }

    // REQ: CFG-1
    #[test]
    fn syntax_errors_carry_line_and_column() {
        let e = err("{\n  \"wifi\": { \"ssid\": \"a\" \"password\": \"b\" }\n}");
        assert_eq!((e.kind, e.line, e.column), (ErrorKind::UnexpectedChar, 2, 25));
        assert_eq!(format!("{e}"), "line 2, column 25: unexpected character");
        let e = err("{\"a\": 1,}");
        assert_eq!((e.kind, e.line, e.column), (ErrorKind::UnexpectedChar, 1, 9));
        let e = err("{\"a\": [1 2]}");
        assert_eq!((e.kind, e.column), (ErrorKind::UnexpectedChar, 10));
        let e = err("{\"a\": \"x");
        assert_eq!(e.kind, ErrorKind::UnexpectedEnd);
        let e = err("{\"a\":\n \"é\\q\"}");
        assert_eq!((e.kind, e.line, e.column), (ErrorKind::BadEscape, 2, 4));
        assert_eq!(err("{\"a\": \"\\ud83c\"}").kind, ErrorKind::BadEscape);
        assert_eq!(err("{\"a\": \"\\udfb9\"}").kind, ErrorKind::BadEscape);
        assert_eq!(err("{\"a\": \"\\u12g4\"}").kind, ErrorKind::BadEscape);
        assert_eq!(err("{\"a\": \"tab\there\"}").kind, ErrorKind::ControlChar);
        assert_eq!(err("{\"a\": -}").kind, ErrorKind::BadNumber);
        assert_eq!(err("{\"a\": 1.}").kind, ErrorKind::BadNumber);
        assert_eq!(err("{\"a\": 1e}").kind, ErrorKind::BadNumber);
        assert_eq!(err("{\"a\": 01}").kind, ErrorKind::UnexpectedChar);
        assert_eq!(err("{\"a\": tru}").kind, ErrorKind::UnexpectedChar);
        assert_eq!(err("{\"a\": 1} x").kind, ErrorKind::TrailingChars);
        assert_eq!(err("{\"a\": 1]").kind, ErrorKind::UnexpectedChar);
        assert_eq!(err("").kind, ErrorKind::UnexpectedEnd);
        assert_eq!(err("[]").kind, ErrorKind::WrongType);
        let e = Settings::parse(b"{\"a\":\n\"\xff\"}").expect_err("utf8");
        assert_eq!((e.kind, e.line, e.column), (ErrorKind::BadUtf8, 2, 2));
    }

    // REQ: CFG-1
    #[test]
    fn nesting_is_limited() {
        let ok = format!("{{\"x\":{}1{}}}", "[".repeat(15), "]".repeat(15));
        assert!(Settings::parse(ok.as_bytes()).is_ok());
        let deep = format!("{{\"x\":{}1{}}}", "[".repeat(16), "]".repeat(16));
        let e = Settings::parse(deep.as_bytes()).expect_err("too deep");
        assert_eq!((e.kind, e.column), (ErrorKind::TooDeep, 21));
    }

    // REQ: CFG-1
    #[test]
    fn known_keys_are_checked() {
        let e = err("{\"wifi\": {\"ssid\": 5}}");
        assert_eq!((e.kind, e.column), (ErrorKind::WrongType, 19));
        assert_eq!(err("{\"wifi\": \"home\"}").kind, ErrorKind::WrongType);
        assert_eq!(err("{\"radio\": {}}").kind, ErrorKind::WrongType);
        let long = format!("{{\"wifi\": {{\"ssid\": \"{}\"}}}}", "x".repeat(33));
        assert_eq!(err(&long).kind, ErrorKind::TooLong);
        let fits = format!(
            "{{\"wifi\": {{\"ssid\": \"{}\", \"password\": \"{}\"}}}}",
            "x".repeat(32),
            "p".repeat(64)
        );
        assert!(Settings::parse(fits.as_bytes()).is_ok());
        assert_eq!(err("{\"morse\": {\"wpm\": 7}}").kind, ErrorKind::OutOfRange);
        assert_eq!(err("{\"morse\": {\"wpm\": 26}}").kind, ErrorKind::OutOfRange);
        assert_eq!(err("{\"morse\": {\"wpm\": 300}}").kind, ErrorKind::OutOfRange);
        assert_eq!(err("{\"morse\": {\"wpm\": 12.5}}").kind, ErrorKind::WrongType);
        assert_eq!(err("{\"morse\": {\"wpm\": \"12\"}}").kind, ErrorKind::WrongType);
        let s = Settings::parse(b"{\"wifi\": {\"ssid\": \"a\", \"password\": null}}").expect("null");
        assert_eq!(s.wifi.expect("wifi").password.as_str(), "");
    }

    fn stations(n: usize) -> StdString {
        let list: StdVec<StdString> = (0..n)
            .map(|i| format!("{{\"name\": \"s{i}\", \"url\": \"http://h/{i}\"}}"))
            .collect();
        format!("{{\"radio\": [{}]}}", list.join(", "))
    }

    // REQ: CFG-1
    #[test]
    fn at_most_sixteen_stations() {
        let s = Settings::parse(stations(16).as_bytes()).expect("16");
        assert_eq!(s.radio.len(), 16);
        assert_eq!(s.radio[15].url.as_str(), "http://h/15");
        assert_eq!(err(&stations(17)).kind, ErrorKind::TooMany);
    }

    // REQ: CFG-1
    #[test]
    fn the_password_is_never_shown() {
        let s = Settings::parse(EXAMPLE.as_bytes()).expect("parse");
        for text in [
            format!("{s:?}"),
            format!("{s:#?}"),
            format!("{s}"),
            format!("{:?}", s.wifi),
        ] {
            assert!(!text.contains("secret"), "{text}");
            assert!(text.contains("home"), "{text}");
        }
        assert!(format!("{s}").contains("password set"));
    }

    // REQ: CFG-1
    #[test]
    fn written_settings_read_back_the_same() {
        let mut s = Settings::parse(EXAMPLE.as_bytes()).expect("parse");
        // Characters that need escapes, and non-ASCII.
        if let Some(w) = s.wifi.as_mut() {
            w.password.clear();
            w.password.push_str("q\"u\\o\tte\u{1}é").expect("fits");
        }
        let mut buf = [0_u8; 2048];
        let n = s.write_json(&mut buf).expect("write");
        let back = Settings::parse(&buf[..n]).expect("read back");
        assert_eq!(back, s);
        // Empty settings too, and a full radio list.
        let empty = Settings::new();
        let n = empty.write_json(&mut buf).expect("write empty");
        assert_eq!(Settings::parse(&buf[..n]).expect("read"), empty);
        let full = Settings::parse(stations(16).as_bytes()).expect("16");
        let mut big = [0_u8; 4096];
        let n = full.write_json(&mut big).expect("write full");
        assert_eq!(Settings::parse(&big[..n]).expect("read"), full);
        // Too small a buffer is an error, not a panic.
        assert_eq!(s.write_json(&mut buf[..50]), Err(BufferFull));
    }

    // REQ: CFG-1, DRM-4
    #[test]
    fn drums_name_the_kit_and_bank_and_start_the_drum_machine() {
        let src = br#"{ "drums": { "kit": "Oberheim DMX", "bank": "/synth/patterns/user.json", "tempo": 120 },
                        "start": { "source": "Drums" } }"#;
        let s = Settings::parse(src).expect("parse");
        let d = s.drums.as_ref().expect("drums");
        assert_eq!(
            (d.kit.as_str(), d.bank.as_str()),
            ("Oberheim DMX", "/synth/patterns/user.json")
        );
        assert_eq!(s.start.as_ref().and_then(Start::menu_source), Some(Source::Drums));
        // Written back and read again: the same; `null` is empty; no entry is `None`.
        let mut buf = [0_u8; 1024];
        let n = s.write_json(&mut buf).expect("write");
        assert_eq!(Settings::parse(&buf[..n]).expect("read back"), s);
        let s = Settings::parse(br#"{"drums": {"kit": null}}"#).expect("parse");
        assert_eq!(s.drums, Some(Drums::default()));
        assert_eq!(Settings::parse(b"{}").expect("parse").drums, None);
        assert!(std::format!("{s}").contains("drums: kit  bank factory"));
        // A kit name over 48 bytes, or a number for a name: errors with their place.
        let long = std::format!(r#"{{"drums": {{"kit": "{}"}}}}"#, "k".repeat(49));
        assert_eq!(err(&long).kind, ErrorKind::TooLong);
        assert_eq!(err(r#"{"drums": {"bank": 3}}"#).kind, ErrorKind::WrongType);
        assert_eq!(err(r#"{"drums": []}"#).kind, ErrorKind::WrongType);
    }

    // REQ: CFG-1
    #[test]
    fn start_names_the_menu_source() {
        let start = |source: &str, set: &str| Start {
            source: source.try_into().expect("fits"),
            set: set.try_into().expect("fits"),
            ..Start::default()
        };
        assert_eq!(start("generator", "engines").menu_source(), Some(Source::GenEngines));
        assert_eq!(start("Live", "SID").menu_source(), Some(Source::LiveSid));
        assert_eq!(start("live", "font").menu_source(), Some(Source::LiveFont));
        assert_eq!(start("radio", "font").menu_source(), None);
        assert_eq!(start("generator", "piano").menu_source(), None);
    }

    // REQ: CFG-1, DRM-6
    #[test]
    fn start_drums_kit_plays_the_generators_drums_on_the_drums_kit() {
        let src = br#"{ "drums": { "kit": "Oberheim DMX" },
                        "start": { "source": "generator", "set": "engines", "style": "house", "drums": "Kit" } }"#;
        let s = Settings::parse(src).expect("parse");
        let st = s.start.as_ref().expect("start");
        assert!(st.kit_drums());
        assert_eq!(st.menu_source(), Some(Source::GenEngines));
        assert_eq!(s.drums.as_ref().map(|d| d.kit.as_str()), Some("Oberheim DMX"));
        // Written back and read again: the same.
        let mut buf = [0_u8; 1024];
        let n = s.write_json(&mut buf).expect("write");
        assert_eq!(Settings::parse(&buf[..n]).expect("read back"), s);
        assert!(std::format!("{s}").contains("drums Kit"));
        // No entry, `own` or anything else: the generator's own drums.
        for src in [
            &br#"{"start": {"source": "generator"}}"#[..],
            br#"{"start": {"source": "generator", "drums": "own"}}"#,
            br#"{"start": {"source": "generator", "drums": "kits"}}"#,
        ] {
            let s = Settings::parse(src).expect("parse");
            assert!(!s.start.as_ref().expect("start").kit_drums());
        }
        assert_eq!(err(r#"{"start": {"drums": 1}}"#).kind, ErrorKind::WrongType);
    }

    // REQ: CFG-1, BRD-1
    #[test]
    fn board_and_packs_override_the_detection() {
        use crate::board::{Board, BoardSetting, Packs, PacksSetting};
        let s = Settings::new();
        assert_eq!(
            (s.board, s.packs, s.warning),
            (BoardSetting::Auto, PacksSetting::Auto, None)
        );
        let s = Settings::parse(br#"{"board": "Pico-Plus2-W", "packs": ["audio", "GFX"]}"#).expect("parse");
        assert_eq!(s.board, BoardSetting::Fixed(Board::PicoPlus2W));
        assert_eq!(s.packs, PacksSetting::Fixed(Packs { audio: true, gfx: true }));
        assert_eq!(s.warning, None);
        let gfx = Packs {
            audio: false,
            gfx: true,
        };
        for (packs, want) in [
            ("\"auto\"", PacksSetting::Auto),
            ("\"none\"", PacksSetting::Fixed(Packs::NONE)),
            ("[]", PacksSetting::Fixed(Packs::NONE)),
            ("\"gfx\"", PacksSetting::Fixed(gfx)),
            ("[\"gfx\", \"gfx\"]", PacksSetting::Fixed(gfx)),
        ] {
            let src = format!(r#"{{"board": "fruitjam", "packs": {packs}}}"#);
            let s = Settings::parse(src.as_bytes()).expect(packs);
            assert_eq!(
                (s.board, s.packs, s.warning),
                (BoardSetting::Fixed(Board::FruitJam), want, None),
                "{packs}"
            );
        }
        // Written and read back (every pack combination); a parse resets them; the summary says them.
        for packs in [
            PacksSetting::Auto,
            PacksSetting::Fixed(Packs::NONE),
            PacksSetting::Fixed(gfx),
        ] {
            let mut s = Settings::parse(EXAMPLE.as_bytes()).expect("parse");
            (s.board, s.packs) = (BoardSetting::Fixed(Board::PicoPlus2), packs);
            let mut buf = [0_u8; 1024];
            let n = s.write_json(&mut buf).expect("write");
            assert_eq!(Settings::parse(&buf[..n]).expect("read back"), s);
        }
        let mut s = Settings::parse(br#"{"board": "pico-plus2", "packs": "audio"}"#).expect("parse");
        assert!(format!("{s}").contains("board: pico-plus2, packs: audio\n"), "{s}");
        s.parse_into(b"{}").expect("parse_into");
        assert_eq!((s.board, s.packs), (BoardSetting::Auto, PacksSetting::Auto));
        assert!(format!("{s}").contains("board: auto, packs: auto\n"), "{s}");
    }

    // REQ: CFG-1, BRD-1
    #[test]
    fn a_bad_board_or_packs_is_a_warning_and_stays_auto() {
        use crate::board::{BoardSetting, PacksSetting};
        // Each bad value: `auto`, a warning at the value, and the rest of the file still read.
        for (value, kind, column) in [
            (r#""fruit jam""#, ErrorKind::UnknownValue, 11),
            (r#""unknown""#, ErrorKind::UnknownValue, 11),
            (r#""a-name-much-longer-than-sixteen""#, ErrorKind::UnknownValue, 11),
            ("3", ErrorKind::WrongType, 11),
            ("null", ErrorKind::WrongType, 11),
            (r#"{"a": [1]}"#, ErrorKind::WrongType, 11),
            (r#"["fruitjam"]"#, ErrorKind::WrongType, 11),
        ] {
            let src = format!(r#"{{"board": {value}, "morse": {{"wpm": 20}}}}"#);
            let s = Settings::parse(src.as_bytes()).expect(value);
            assert_eq!(s.board, BoardSetting::Auto, "{value}");
            assert_eq!(s.morse_wpm, 20, "{value}: the rest is read");
            let w = s.warning.expect("a warning");
            assert_eq!((w.kind, w.line, w.column), (kind, 1, column), "{value}");
        }
        for (value, kind) in [
            (r#""speaker""#, ErrorKind::UnknownValue),
            (r#"["audio", "speaker"]"#, ErrorKind::UnknownValue),
            (r#"["audio", 1]"#, ErrorKind::WrongType),
            (r#"["audio", ["gfx"]]"#, ErrorKind::WrongType),
            ("true", ErrorKind::WrongType),
            (r#"{"audio": true}"#, ErrorKind::WrongType),
        ] {
            let src = format!("{{\n\"packs\": {value},\n\"morse\": {{\"wpm\": 20}}}}");
            let s = Settings::parse(src.as_bytes()).expect(value);
            assert_eq!((s.packs, s.morse_wpm), (PacksSetting::Auto, 20), "{value}");
            let w = s.warning.expect("a warning");
            assert_eq!((w.kind, w.line), (kind, 2), "{value}");
        }
        // The first warning is kept; a good file clears it; broken JSON is still an error.
        let s = Settings::parse(br#"{"board": 1, "packs": 2}"#).expect("parse");
        assert_eq!(s.warning.map(|w| w.column), Some(11));
        let mut t = s.clone();
        t.parse_into(b"{}").expect("parse_into");
        assert_eq!(t.warning, None);
        assert_eq!(err(r#"{"board": "fruitjam""#).kind, ErrorKind::UnexpectedEnd);
        assert_eq!(err(r#"{"packs": ["audio""#).kind, ErrorKind::UnexpectedEnd);
    }
}

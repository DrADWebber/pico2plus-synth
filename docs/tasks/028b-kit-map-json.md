## Task 028b: kit map files, read and written  (PLAN M8.28, REQ DRM-1)

### Goal
The rest of `kit/map.rs` (task 028 made the file): a `KitMap` is kept on the card as a JSON **map file**
(`/synth/kits/maps/<kit>.json`, SPEC §16.3), written by `synth-host kits` on the PC and editable by hand. This task adds
`KitMap::parse_into` (reads a map file with `config.rs`'s JSON reader, no heap) and `KitMap::write_json` (writes one
into the caller's byte buffer). **All the code and all the tests are given below; your work is to put them in place
and make the checks pass**. A script then plants 22 small bugs in the given code, and the tests must catch every
one.

### Before you start (the person handing over does this)
Task 028 is done and checked in this copy; then `dev/task-start.sh 028b`.

### Read first
- `crates/synth-core/src/kit/map.rs` (task 028's code: `KitMap`, its fields and limits; and its test module's helpers
  `map`, `alts`, `unmapped`, `check`, `DMX`, which the new tests use).
- In `crates/synth-core/src/config.rs`, only the public API of `Reader`, `Event`, `JsonStr`, `JsonNumber`,
  `ConfigError`, `ErrorKind` and `BufferFull` (no need to read how they work).
- Nothing else.

### Files
- Change: `crates/synth-core/src/kit/map.rs` only (three edits, below).
- Your report: `docs/tasks/028b-kit-map-json-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file; it also fails if one of task 028's tests is
  changed), and never `dev/mutations/028b-json.tsv`.

### The map file
```json
{ "name": "Oberheim DMX",
  "source": "IV VINTAGE DRUM MACHINES.zip",
  "folder": "IV VINTAGE DRUM MACHINES/Vintage Drum Machines/Oberheim DMX",
  "roles": { "kick": "DMXKick01.wav", "snare": "DMXSnare01.wav", "hat_c": "DMXHat_C.wav" },
  "alts":  { "kick": ["DMXKick02.wav", "Bassdrum-01.wav"] },
  "level": { "kick": 0.0, "hat_c": -3.0 },
  "pan":   { "hat_c": -0.2 },
  "tune":  { "tom_lo": -2 },
  "unmapped": ["LinnRatchet.wav"] }
```

### Behaviour (what the given code does; the tests check it)
1. `parse_into(bytes)` clears the map, then reads the keys above in any order. Role names are `Role::name()`
   (`"hat_c"`, exact, lower case). Unknown keys (at any depth) and unknown role names are **skipped**. A key given
   twice: the last one counts (an `alts` list is replaced, not added to). `null` for a string means empty.
2. Errors (a `ConfigError` with the line and column of the value, both from 1): a value of the wrong type
   (`WrongType`: a number where a string goes, a string where a list goes, the document not an object); a string longer
   than its field (`TooLong`: `NAME_MAX` 48, `PATH_MAX` 128, `FILE_MAX` 48 bytes); more than `ALTS_MAX` (4) alternates
   or `UNMAPPED_MAX` (32) unmapped files (`TooMany`, at the string that doesn't fit); `level` outside −24..=6 dB,
   `pan` outside −1..=1, `tune` outside −24..=24 or not a whole number (`OutOfRange`). After an error the map holds
   what was read before it.
3. `write_json(out)` writes the whole map in the layout of the test `the_json_written` and returns its length, or
   `Err(BufferFull)` when `out` is too small. Roles without a file, and level, pan and tune of 0, are left out.
   Values out of range are clamped and NaN is written as 0 (so left out): what is written always reads back.
4. Written then read gives the same map (numbers like −3.5 or 0.25 come back exactly).

### The code (use it as given: `dev/mutations/028b-json.tsv` finds its lines by their exact text)
**Edit 1.** At the top of `map.rs`, replace these three lines

```rust
use heapless::{String, Vec};

use super::{ROLES, Role};
```

with

```rust
use core::fmt::{self, Write};

use heapless::{String, Vec};

use super::{ROLES, Role};
use crate::config::{BufferFull, ConfigError, ErrorKind, Event, JsonStr, Reader};
```

**Edit 2.** Insert this block after the end of `fn file_name` (the last function before `#[cfg(test)]`), with one
empty line before it and one after it:

```rust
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
```

**Edit 3.** In the test module (`mod tests`), add these helpers directly after the line `use std::vec::Vec as StdVec;`
(after its empty line), and the tests at the end of the module (before its last `}`). Don't change task 028's tests.

```rust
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
```

```rust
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
```

Then `cargo fmt --all`.

What the tests prove: `the_spec_example_is_read` (SPEC §16.3's example), `unknown_keys_and_roles_are_skipped`
(behaviour 1), `ranges_are_checked` and `bad_maps_are_errors` (behaviour 2), `the_json_written` (behaviour 3, the exact
layout, every buffer too small), `written_maps_read_back_the_same` (behaviour 4), `nan_and_out_of_range_values_are_written_tidy`
(behaviour 3).

### How you are checked
`dev/mutations/028b-json.tsv` lists 22 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`kit::map` tests, and puts the code back. With the tests above in place, **every one is killed**. Run it with
`dev/mutate.sh dev/mutations/028b-json.tsv 2>&1 | tail -25`. A line `SURVIVED` means a test or a line of the code
differs from this task: compare them with the blocks above. Three attempts, then stop and report (AGENTS.md "How to
work", 4).

### Dependencies
None.

### Not part of this
Finding kits on the card, `synth-host kits`, using the map to load a kit. Don't tick anything in PLAN.md (the person
does, with the rest of M8.28).

### Done when
`cargo fmt --all`, then `dev/task-check.sh 028b` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/map.rs
new-tests: 7
tests: the_spec_example_is_read unknown_keys_and_roles_are_skipped ranges_are_checked bad_maps_are_errors the_json_written written_maps_read_back_the_same nan_and_out_of_range_values_are_written_tidy
expect: cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 16 passed; 0 failed
expect: dev/mutate.sh dev/mutations/028b-json.tsv 2>&1 | tail -1 => == mutations: 22 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

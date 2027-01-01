// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The settings kept in flash and the console's `config` command (PLAN M10.3; SPEC §10, §15.7 "Settings in flash";
//! CFG-1): which settings are used at start-up (the card's `/synth.json`, the flash copy, or the defaults), and
//! `config show`, `config get KEY`, `config set KEY VALUE` over a `Settings`. Writing and reading the flash copy is the
//! firmware's (`storage::library::SETTINGS_STORE`, `Settings::json_part`, `config::read_overrides`).
//!
//! **Precedence** (`load`, `start_overrides`):
//! - `board` and `packs` come from the **flash copy** only: the start-up reads them before the probes (SPEC §15.9),
//!   when no card can be read yet. The card's `board`/`packs` decide nothing; they are returned (`Loaded::card_board`,
//!   `card_packs`) so the console can say when they differ.
//! - Everything else comes from the **card's file** when there is one (a file with an error: the defaults, as without
//!   flash settings); without a card or file, from the **flash copy** (an error in it: the defaults); without either,
//!   the defaults.
//!
//! The Wi-Fi password is never shown: `config show` and `config get wifi.password` give `***` (empty: nothing).
//!
//! **What `config save` writes** (`save_len`, `save_part`; PLAN M10.3): with the settings in use from
//! the card's file, only `board`, `packs` and the keys set since start-up (`config set`, `wifi join`: [`Touched`]);
//! the card's own values (its Wi-Fi password above all) are never copied into flash. Otherwise (no card, or a card
//! file with an error) everything in use: it came from the flash copy, the defaults and `config set`.

use core::fmt;

use heapless::String;

use crate::board::{BoardSetting, Packs, PacksSetting};
use crate::config::{ConfigError, Drums, STATIONS_MAX, Settings, Start, Station, Wifi, read_overrides};
use crate::ui::announce::{Level, REPEAT_S_MAX};
use crate::ui::morse::{WPM_MAX, WPM_MIN};

/// What the password is shown as.
pub const HIDDEN: &str = "***";

/// A key of `config get`/`set` (the JSON's path, dotted; a station is `radio.N`, from 1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    WifiSsid,
    WifiPassword,
    StartSource,
    StartSet,
    StartStyle,
    StartFont,
    StartDrums,
    DrumsKit,
    DrumsBank,
    MorseWpm,
    MorseSend,
    MorseRepeat,
    Board,
    Packs,
    /// A station, `0..STATIONS_MAX` (shown from 1).
    Radio(usize),
}

impl Key {
    /// Every key but the stations, in `config show`'s order.
    pub const ALL: [Key; 14] = [
        Key::WifiSsid,
        Key::WifiPassword,
        Key::StartSource,
        Key::StartSet,
        Key::StartStyle,
        Key::StartFont,
        Key::StartDrums,
        Key::DrumsKit,
        Key::DrumsBank,
        Key::MorseWpm,
        Key::MorseSend,
        Key::MorseRepeat,
        Key::Board,
        Key::Packs,
    ];

    /// The key's name (`radio.N` for any station).
    pub const fn name(self) -> &'static str {
        match self {
            Key::WifiSsid => "wifi.ssid",
            Key::WifiPassword => "wifi.password",
            Key::StartSource => "start.source",
            Key::StartSet => "start.set",
            Key::StartStyle => "start.style",
            Key::StartFont => "start.font",
            Key::StartDrums => "start.drums",
            Key::DrumsKit => "drums.kit",
            Key::DrumsBank => "drums.bank",
            Key::MorseWpm => "morse.wpm",
            Key::MorseSend => "morse.send",
            Key::MorseRepeat => "morse.repeat",
            Key::Board => "board",
            Key::Packs => "packs",
            Key::Radio(_) => "radio.N",
        }
    }

    /// A key by name, any case; `radio.N` with N from 1 to `STATIONS_MAX`.
    pub fn parse(s: &str) -> Option<Key> {
        let s = s.trim();
        if let Some(n) = s.get(..6).filter(|p| p.eq_ignore_ascii_case("radio.")).and(s.get(6..)) {
            let n: usize = n.parse().ok()?;
            return (1..=STATIONS_MAX).contains(&n).then(|| Key::Radio(n - 1));
        }
        Key::ALL.iter().copied().find(|k| s.eq_ignore_ascii_case(k.name()))
    }

    /// Whether the firmware uses a new value at once (Wi-Fi, stations, Morse); the others from the next start.
    pub const fn at_once(self) -> bool {
        matches!(
            self,
            Key::WifiSsid | Key::WifiPassword | Key::MorseWpm | Key::MorseSend | Key::MorseRepeat | Key::Radio(_)
        )
    }
}

/// Why `config set` refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetError {
    /// Longer than the field holds (its most, in bytes).
    TooLong(usize),
    /// Not one of the values the key takes (what it takes).
    BadValue(&'static str),
    /// `radio.N` past the end of the list (stations are added at the end: the number to use).
    NoStation(usize),
}

impl fmt::Display for SetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetError::TooLong(n) => write!(f, "too long (at most {n} bytes)"),
            SetError::BadValue(what) => write!(f, "takes {what}"),
            SetError::NoStation(next) => write!(f, "no such station (the next one is radio.{next})"),
        }
    }
}

/// `"text"` without its quotes (so a value can be empty or start or end with spaces), anything else trimmed.
fn unquote(v: &str) -> &str {
    let t = v.trim();
    match t.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(inner) => inner,
        None => t,
    }
}

fn text<const N: usize>(v: &str) -> Result<String<N>, SetError> {
    String::try_from(v).map_err(|_| SetError::TooLong(N))
}

/// `config set KEY VALUE`: the value (quotes allowed, `""` empty) checked as the settings file's reader checks it,
/// then stored. An empty `wifi`, `start` or `drums` entry is removed; `radio.N` with no value removes station N,
/// with `URL NAME` sets it (N at most one past the last: added).
pub fn set(s: &mut Settings, key: Key, value: &str) -> Result<(), SetError> {
    let v = unquote(value);
    match key {
        Key::WifiSsid | Key::WifiPassword => {
            let mut w = s.wifi.take().unwrap_or_default();
            let r = match key {
                Key::WifiSsid => text(v).map(|t| w.ssid = t),
                _ => text(v).map(|t| w.password = t),
            };
            s.wifi = (!(w.ssid.is_empty() && w.password.is_empty())).then_some(w);
            r
        }
        Key::StartSource | Key::StartSet | Key::StartStyle | Key::StartFont | Key::StartDrums => {
            let mut st = s.start.take().unwrap_or_default();
            let r = match key {
                Key::StartSource => text(v).map(|t| st.source = t),
                Key::StartSet => text(v).map(|t| st.set = t),
                Key::StartStyle => text(v).map(|t| st.style = t),
                Key::StartFont => text(v).map(|t| st.font = t),
                _ => text(v).map(|t| st.drums = t),
            };
            s.start = (st != Start::default()).then_some(st);
            r
        }
        Key::DrumsKit | Key::DrumsBank => {
            let mut d = s.drums.take().unwrap_or_default();
            let r = match key {
                Key::DrumsKit => text(v).map(|t| d.kit = t),
                _ => text(v).map(|t| d.bank = t),
            };
            s.drums = (d != Drums::default()).then_some(d);
            r
        }
        Key::MorseWpm => {
            let wpm = v
                .parse::<u8>()
                .ok()
                .filter(|w| (WPM_MIN..=WPM_MAX).contains(w))
                .ok_or(SetError::BadValue("8 to 25 (words a minute)"))?;
            s.morse_wpm = wpm;
            Ok(())
        }
        Key::MorseSend => {
            s.morse_send = Level::parse(v).ok_or(SetError::BadValue("off, errors, changes, on or all"))?;
            Ok(())
        }
        Key::MorseRepeat => {
            s.morse_repeat = v
                .parse::<u16>()
                .ok()
                .filter(|r| *r <= REPEAT_S_MAX)
                .ok_or(SetError::BadValue("0 to 3600 (seconds; 0 never)"))?;
            Ok(())
        }
        Key::Board => {
            s.board = BoardSetting::parse(v).ok_or(SetError::BadValue("auto, fruitjam, pico-plus2 or pico-plus2-w"))?;
            Ok(())
        }
        Key::Packs => {
            s.packs = parse_packs(v).ok_or(SetError::BadValue("auto, none, audio, gfx or audio,gfx"))?;
            Ok(())
        }
        Key::Radio(i) => set_station(s, i, v),
    }
}

/// `auto`, `none`, or pack names separated by commas or spaces (any case).
fn parse_packs(v: &str) -> Option<PacksSetting> {
    if v.eq_ignore_ascii_case("auto") {
        return Some(PacksSetting::Auto);
    }
    if v.eq_ignore_ascii_case("none") {
        return Some(PacksSetting::Fixed(Packs::NONE));
    }
    let mut packs = Packs::NONE;
    let mut any = false;
    for word in v.split([',', ' ']).filter(|w| !w.is_empty()) {
        if !packs.add(word) {
            return None;
        }
        any = true;
    }
    any.then_some(PacksSetting::Fixed(packs))
}

fn set_station(s: &mut Settings, i: usize, v: &str) -> Result<(), SetError> {
    let len = s.radio.len();
    if i > len {
        return Err(SetError::NoStation(len + 1));
    }
    if v.is_empty() {
        if i < len {
            s.radio.remove(i);
        }
        return Ok(());
    }
    let (url, name) = v.split_once(' ').unwrap_or((v, ""));
    let st = Station {
        name: text(name.trim())?,
        url: text(url)?,
    };
    match s.radio.get_mut(i) {
        Some(slot) => *slot = st,
        None => s.radio.push(st).map_err(|_| SetError::NoStation(len + 1))?,
    }
    Ok(())
}

/// A key's value as `config get` and `config show` print it: the password as `***` (nothing when empty), a station
/// as `URL NAME`, words as the settings file spells them.
pub struct Value<'a>(pub &'a Settings, pub Key);

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.0;
        let start = s.start.as_ref();
        let drums = s.drums.as_ref();
        let none = "";
        match self.1 {
            Key::WifiSsid => f.write_str(s.wifi.as_ref().map_or(none, |w| w.ssid.as_str())),
            Key::WifiPassword => f.write_str(match &s.wifi {
                Some(Wifi { password, .. }) if !password.is_empty() => HIDDEN,
                _ => none,
            }),
            Key::StartSource => f.write_str(start.map_or(none, |x| x.source.as_str())),
            Key::StartSet => f.write_str(start.map_or(none, |x| x.set.as_str())),
            Key::StartStyle => f.write_str(start.map_or(none, |x| x.style.as_str())),
            Key::StartFont => f.write_str(start.map_or(none, |x| x.font.as_str())),
            Key::StartDrums => f.write_str(start.map_or(none, |x| x.drums.as_str())),
            Key::DrumsKit => f.write_str(drums.map_or(none, |x| x.kit.as_str())),
            Key::DrumsBank => f.write_str(drums.map_or(none, |x| x.bank.as_str())),
            Key::MorseWpm => write!(f, "{}", s.morse_wpm),
            Key::MorseSend => f.write_str(s.morse_send.name()),
            Key::MorseRepeat => write!(f, "{}", s.morse_repeat),
            Key::Board => f.write_str(s.board.name()),
            Key::Packs => match s.packs {
                PacksSetting::Auto => f.write_str("auto"),
                PacksSetting::Fixed(p) if !p.audio && !p.gfx => f.write_str("none"),
                PacksSetting::Fixed(p) => write!(
                    f,
                    "{}{}{}",
                    if p.audio { "audio" } else { "" },
                    if p.audio && p.gfx { "," } else { "" },
                    if p.gfx { "gfx" } else { "" }
                ),
            },
            Key::Radio(i) => match s.radio.get(i) {
                Some(st) if st.name.is_empty() => f.write_str(&st.url),
                Some(st) => write!(f, "{} {}", st.url, st.name),
                None => Ok(()),
            },
        }
    }
}

/// `config show`: every key and its value, one `key value` line each ending in `eol`, the stations as `radio.N`.
pub struct Show<'a> {
    pub settings: &'a Settings,
    pub eol: &'a str,
}

impl fmt::Display for Show<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for k in Key::ALL {
            write!(f, "{} {}{}", k.name(), Value(self.settings, k), self.eol)?;
        }
        for i in 0..self.settings.radio.len() {
            write!(f, "radio.{} {}{}", i + 1, Value(self.settings, Key::Radio(i)), self.eol)?;
        }
        Ok(())
    }
}

/// The keys set since start-up (`config set`, `wifi join`): one bit per key of [`Key::ALL`], one for the stations.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Touched(u32);

impl Touched {
    pub const fn new() -> Self {
        Touched(0)
    }

    const fn bit(key: Key) -> u32 {
        let i = match key {
            Key::WifiSsid => 0,
            Key::WifiPassword => 1,
            Key::StartSource => 2,
            Key::StartSet => 3,
            Key::StartStyle => 4,
            Key::StartFont => 5,
            Key::StartDrums => 6,
            Key::DrumsKit => 7,
            Key::DrumsBank => 8,
            Key::MorseWpm => 9,
            Key::MorseSend => 10,
            Key::MorseRepeat => 11,
            Key::Board => 12,
            Key::Packs => 13,
            Key::Radio(_) => 14,
        };
        1 << i
    }

    /// `key` was set (any `radio.N` counts for the whole list of stations).
    pub fn mark(&mut self, key: Key) {
        self.0 |= Self::bit(key);
    }

    pub const fn has(self, key: Key) -> bool {
        self.0 & Self::bit(key) != 0
    }

    /// As one word (the firmware keeps it in an atomic), and back.
    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn from_bits(bits: u32) -> Self {
        Touched(bits)
    }
}

/// Which keys `config save` writes (see the module's notes): all of them, unless the settings came from the card.
fn saves(origin: Origin, touched: Touched) -> impl Fn(Key) -> bool {
    move |key| origin != Origin::Card || matches!(key, Key::Board | Key::Packs) || touched.has(key)
}

/// The length of the document `config save` writes from `s`, the settings in use (from `origin`; `touched`: the keys
/// set since start-up).
pub fn save_len(s: &Settings, origin: Origin, touched: Touched) -> usize {
    s.json_len_of(&saves(origin, touched))
}

/// Bytes `at..at + out.len()` of [`save_len`]'s document into `out` (`BlobStore::write_with`); the number put.
pub fn save_part(s: &Settings, origin: Origin, touched: Touched, at: usize, out: &mut [u8]) -> usize {
    s.json_part_of(at, out, &saves(origin, touched))
}

/// Where the settings in use came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// The card's `/synth.json`.
    Card,
    /// The flash copy (`config save`).
    Flash,
    /// Neither (or the one there had an error).
    Defaults,
}

impl Origin {
    pub const fn name(self) -> &'static str {
        match self {
            Origin::Card => "the card's /synth.json",
            Origin::Flash => "flash",
            Origin::Defaults => "the defaults",
        }
    }
}

/// What `load` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Loaded {
    pub origin: Origin,
    /// The error that made the file (card or flash) give way to the defaults, with its line.
    pub error: Option<ConfigError>,
    /// The card's `board` and `packs` (`auto` without a card file), which decide nothing (see the module's notes).
    pub card_board: BoardSetting,
    pub card_packs: PacksSetting,
}

/// `board` and `packs` for the start-up's probes: the flash copy's (`auto` without one, or with an error in it).
pub fn start_overrides(flash: Option<&[u8]>) -> (BoardSetting, PacksSetting) {
    match flash.map(read_overrides) {
        Some(Ok(o)) => (o.board, o.packs),
        _ => (BoardSetting::Auto, PacksSetting::Auto),
    }
}

/// Fills `out` with the settings in use, by the module's precedence: `card` the card's file (`None`: no card or no
/// file), `flash` the flash copy (`None`: none saved, or an empty one: `config clear`).
pub fn load(out: &mut Settings, card: Option<&[u8]>, flash: Option<&[u8]>) -> Loaded {
    let flash = flash.filter(|f| !f.is_empty());
    let (origin, result) = match (card, flash) {
        (Some(c), _) => (Origin::Card, out.parse_into(c)),
        (None, Some(f)) => (Origin::Flash, out.parse_into(f)),
        (None, None) => {
            out.reset();
            (Origin::Defaults, Ok(()))
        }
    };
    let (origin, error) = match result {
        Ok(()) => (origin, None),
        Err(e) => {
            out.reset();
            (Origin::Defaults, Some(e))
        }
    };
    let (mut card_board, mut card_packs) = (BoardSetting::Auto, PacksSetting::Auto);
    if card.is_some() {
        card_board = out.board;
        card_packs = out.packs;
        (out.board, out.packs) = start_overrides(flash);
    }
    Loaded {
        origin,
        error,
        card_board,
        card_packs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;
    use crate::ui::announce::{LEVEL_DEFAULT, REPEAT_S_DEFAULT};

    fn settings(json: &str) -> Settings {
        Settings::parse(json.as_bytes()).expect("parse")
    }

    fn saved(s: &Settings) -> std::vec::Vec<u8> {
        let mut buf = vec![0_u8; 8192];
        let n = s.write_json(&mut buf).expect("write");
        buf.truncate(n);
        buf
    }

    /// `save_part`'s whole document, 100 bytes at a time (as the flash copy is made).
    fn save_doc(s: &Settings, origin: Origin, touched: Touched) -> std::vec::Vec<u8> {
        let len = save_len(s, origin, touched);
        let mut doc = vec![0_u8; len];
        for at in (0..len).step_by(100) {
            let end = (at + 100).min(len);
            assert_eq!(save_part(s, origin, touched, at, &mut doc[at..end]), end - at);
        }
        doc
    }

    // REQ: CFG-1
    #[test]
    fn config_save_on_a_board_with_a_card_keeps_only_what_was_set() {
        // Board: `config save` on the Fruit Jam copied the card's Wi-Fi password into flash.
        let card = br#"{ "wifi": { "ssid": "CardNet", "password": "card-secret" },
            "start": { "source": "generator", "set": "engines", "style": "techno", "font": "" },
            "radio": [ { "name": "One", "url": "http://a/1" } ],
            "drums": { "kit": "808", "bank": "" }, "morse": { "wpm": 20, "send": "all", "repeat": 30 } }"#;
        let mut s = Settings::new();
        let loaded = load(&mut s, Some(card), Some(br#"{ "board": "fruitjam" }"#));
        assert_eq!(loaded.origin, Origin::Card);
        // Nothing set: board and packs only (the flash copy's board), everything else its default.
        let mut t = Touched::new();
        let doc = save_doc(&s, Origin::Card, t);
        let text = core::str::from_utf8(&doc).unwrap();
        assert!(!text.contains("card-secret") && !text.contains("CardNet"), "{text}");
        let back = settings(text);
        let mut want = Settings::new();
        want.board = BoardSetting::Fixed(Board::FruitJam);
        assert_eq!(back, want);
        // `config set wifi.ssid Home` and `config set morse.wpm 12`: those two, not the card's password.
        set(&mut s, Key::WifiSsid, "Home").unwrap();
        t.mark(Key::WifiSsid);
        set(&mut s, Key::MorseWpm, "12").unwrap();
        t.mark(Key::MorseWpm);
        let back = settings(core::str::from_utf8(&save_doc(&s, Origin::Card, t)).unwrap());
        let w = back.wifi.as_ref().unwrap();
        assert_eq!((w.ssid.as_str(), w.password.as_str()), ("Home", ""));
        assert_eq!(
            (back.morse_wpm, back.morse_send, back.morse_repeat),
            (12, LEVEL_DEFAULT, REPEAT_S_DEFAULT)
        );
        assert!(back.start.is_none() && back.drums.is_none() && back.radio.is_empty());
        // The password set too (`wifi join`); a station set: the list in use.
        set(&mut s, Key::WifiPassword, "mine").unwrap();
        t.mark(Key::WifiPassword);
        set(&mut s, Key::Radio(1), "http://b/2 Two").unwrap();
        t.mark(Key::Radio(1));
        let back = settings(core::str::from_utf8(&save_doc(&s, Origin::Card, t)).unwrap());
        assert_eq!(back.wifi.as_ref().unwrap().password.as_str(), "mine");
        assert_eq!(back.radio.len(), 2);
        // Without the card's file (flash or defaults): everything in use, as `write_json` writes it.
        for origin in [Origin::Flash, Origin::Defaults] {
            assert_eq!(save_doc(&s, origin, Touched::new()), saved(&s), "{origin:?}");
        }
        // Every key set: the whole document, card or not.
        let mut all = Touched::new();
        for k in Key::ALL {
            all.mark(k);
        }
        all.mark(Key::Radio(0));
        assert_eq!(save_doc(&s, Origin::Card, all), saved(&s));
        assert_eq!(Touched::from_bits(all.bits()), all);
    }

    // REQ: CFG-1
    #[test]
    fn keys_parse_by_name_and_stations_by_number() {
        for k in Key::ALL {
            assert_eq!(Key::parse(k.name()), Some(k));
            assert_eq!(Key::parse(&k.name().to_uppercase()), Some(k));
        }
        assert_eq!(Key::parse("radio.1"), Some(Key::Radio(0)));
        assert_eq!(Key::parse("Radio.16"), Some(Key::Radio(15)));
        for bad in [
            "radio.0",
            "radio.17",
            "radio.",
            "radio.x",
            "wifi",
            "ssid",
            "",
            "morse.speed",
        ] {
            assert_eq!(Key::parse(bad), None, "{bad}");
        }
    }

    // REQ: CFG-1
    #[test]
    fn set_checks_each_value_as_the_file_reader_does() {
        let mut s = Settings::new();
        set(&mut s, Key::WifiSsid, "my home net").unwrap();
        set(&mut s, Key::WifiPassword, "\" two spaces \"").unwrap();
        let w = s.wifi.clone().unwrap();
        assert_eq!((w.ssid.as_str(), w.password.as_str()), ("my home net", " two spaces "));
        set(&mut s, Key::MorseWpm, "20").unwrap();
        set(&mut s, Key::MorseSend, "ALL").unwrap();
        set(&mut s, Key::MorseRepeat, "0").unwrap();
        set(&mut s, Key::Board, "Pico-Plus2-W").unwrap();
        set(&mut s, Key::Packs, "gfx, audio").unwrap();
        set(&mut s, Key::StartSource, "generator").unwrap();
        set(&mut s, Key::StartSet, "engines").unwrap();
        set(&mut s, Key::DrumsKit, "Oberheim DMX").unwrap();
        assert_eq!((s.morse_wpm, s.morse_send, s.morse_repeat), (20, Level::All, 0));
        assert_eq!(s.board, BoardSetting::Fixed(Board::PicoPlus2W));
        assert_eq!(s.packs, PacksSetting::Fixed(Packs { audio: true, gfx: true }));
        assert_eq!(
            s.start.as_ref().unwrap().menu_source(),
            Some(crate::ui::menu::Source::GenEngines)
        );
        // Refused, and the value before kept.
        let before = s.clone();
        assert_eq!(
            set(&mut s, Key::MorseWpm, "26"),
            Err(SetError::BadValue("8 to 25 (words a minute)"))
        );
        assert!(matches!(set(&mut s, Key::MorseWpm, "7"), Err(SetError::BadValue(_))));
        assert!(matches!(
            set(&mut s, Key::MorseRepeat, "3601"),
            Err(SetError::BadValue(_))
        ));
        assert!(matches!(
            set(&mut s, Key::MorseSend, "loud"),
            Err(SetError::BadValue(_))
        ));
        assert!(matches!(set(&mut s, Key::Board, "pico2"), Err(SetError::BadValue(_))));
        assert!(matches!(
            set(&mut s, Key::Packs, "audio,lcd"),
            Err(SetError::BadValue(_))
        ));
        assert!(matches!(set(&mut s, Key::Packs, ""), Err(SetError::BadValue(_))));
        assert_eq!(set(&mut s, Key::WifiSsid, &"x".repeat(33)), Err(SetError::TooLong(32)));
        assert_eq!(
            set(&mut s, Key::WifiPassword, &"x".repeat(65)),
            Err(SetError::TooLong(64))
        );
        assert_eq!(s, before);
        // Emptied entries go.
        set(&mut s, Key::WifiSsid, "\"\"").unwrap();
        assert!(s.wifi.is_some(), "the password is still there");
        set(&mut s, Key::WifiPassword, "").unwrap();
        assert_eq!(s.wifi, None);
        set(&mut s, Key::DrumsKit, "").unwrap();
        assert_eq!(s.drums, None);
        set(&mut s, Key::Packs, "none").unwrap();
        assert_eq!(s.packs, PacksSetting::Fixed(Packs::NONE));
        set(&mut s, Key::Board, "auto").unwrap();
        assert_eq!(s.board, BoardSetting::Auto);
    }

    // REQ: CFG-1, NET-1
    #[test]
    fn an_https_station_is_taken() {
        let mut s = Settings::new();
        set(
            &mut s,
            Key::Radio(0),
            "https://ice1.somafm.com/groovesalad-128-mp3 Groove",
        )
        .unwrap();
        assert_eq!(s.radio[0].url.as_str(), "https://ice1.somafm.com/groovesalad-128-mp3");
        assert_eq!(s.radio[0].name.as_str(), "Groove");
    }

    // REQ: CFG-1
    #[test]
    fn stations_are_set_added_and_removed_by_number() {
        let mut s = Settings::new();
        assert_eq!(set(&mut s, Key::Radio(1), "http://a/ A"), Err(SetError::NoStation(1)));
        set(
            &mut s,
            Key::Radio(0),
            "http://ice1.somafm.com/groovesalad-128-mp3 Groove Salad",
        )
        .unwrap();
        set(&mut s, Key::Radio(1), "http://b/").unwrap();
        assert_eq!(s.radio[0].name.as_str(), "Groove Salad");
        assert_eq!(s.radio[0].url.as_str(), "http://ice1.somafm.com/groovesalad-128-mp3");
        assert_eq!(s.radio[1].name.as_str(), "");
        set(&mut s, Key::Radio(1), "http://c/ C").unwrap();
        assert_eq!(s.radio.len(), 2);
        assert_eq!(s.radio[1].url.as_str(), "http://c/");
        set(&mut s, Key::Radio(0), "").unwrap();
        assert_eq!(s.radio.len(), 1);
        assert_eq!(s.radio[0].name.as_str(), "C");
        for i in 1..STATIONS_MAX {
            set(&mut s, Key::Radio(i), "http://x/").unwrap();
        }
        assert_eq!(s.radio.len(), STATIONS_MAX);
        assert_eq!(
            set(&mut s, Key::Radio(0), &std::format!("http://{}", "u".repeat(200))),
            Err(SetError::TooLong(192))
        );
    }

    // REQ: CFG-1
    #[test]
    fn the_password_is_shown_as_stars() {
        let mut s = settings(r#"{ "wifi": { "ssid": "home", "password": "secret" } }"#);
        let shown = std::format!(
            "{}",
            Show {
                settings: &s,
                eol: "\n"
            }
        );
        assert!(shown.contains("wifi.ssid home\n"), "{shown}");
        assert!(shown.contains("wifi.password ***\n"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
        assert_eq!(std::format!("{}", Value(&s, Key::WifiPassword)), "***");
        assert_eq!(std::format!("{}", Value(&s, Key::WifiSsid)), "home");
        // A password that contains the SSID, or `***` itself: still only stars.
        set(&mut s, Key::WifiPassword, "home-secret-***").unwrap();
        let shown = std::format!(
            "{}",
            Show {
                settings: &s,
                eol: "\n"
            }
        );
        assert!(!shown.contains("secret"), "{shown}");
        // None set: nothing, so it's clear there is none.
        set(&mut s, Key::WifiPassword, "").unwrap();
        assert_eq!(std::format!("{}", Value(&s, Key::WifiPassword)), "");
    }

    // REQ: CFG-1
    #[test]
    fn show_lists_every_key_and_station() {
        let mut s = Settings::new();
        set(&mut s, Key::Radio(0), "http://a/ Station A").unwrap();
        set(&mut s, Key::Packs, "audio").unwrap();
        let shown = std::format!(
            "{}",
            Show {
                settings: &s,
                eol: "\r\n"
            }
        );
        let lines: std::vec::Vec<&str> = shown.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), Key::ALL.len() + 1);
        for (k, line) in Key::ALL.iter().zip(&lines) {
            assert!(line.starts_with(k.name()), "{line}");
        }
        assert_eq!(lines[13], "packs audio");
        assert_eq!(lines[12], "board auto");
        assert_eq!(lines[9], "morse.wpm 12");
        assert_eq!(lines[14], "radio.1 http://a/ Station A");
    }

    // REQ: CFG-1
    #[test]
    fn set_values_are_saved_and_read_back() {
        let mut s = Settings::new();
        for (k, v) in [
            (Key::WifiSsid, "home"),
            (Key::WifiPassword, "p\"w\\d"),
            (Key::MorseWpm, "18"),
            (Key::MorseSend, "errors"),
            (Key::Board, "pico-plus2"),
            (Key::Packs, "audio"),
            (Key::Radio(0), "http://a/ A"),
        ] {
            set(&mut s, k, v).unwrap();
        }
        let json = saved(&s);
        assert_eq!(Settings::parse(&json).expect("read back"), s);
        // The flash copy is written in pieces (`json_part`), the same bytes as `write_json`.
        assert_eq!(s.json_len(), json.len());
        let mut pieces = std::vec::Vec::new();
        let mut at = 0;
        while at < s.json_len() {
            let mut buf = [0_u8; 240];
            let n = s.json_part(at, &mut buf);
            assert!(n > 0);
            pieces.extend_from_slice(&buf[..n]);
            at += n;
        }
        assert_eq!(pieces, json);
        assert_eq!(s.json_part(json.len(), &mut [0_u8; 16]), 0);
        // The start-up's override reads only `board` and `packs`.
        let o = crate::config::read_overrides(&json).expect("overrides");
        assert_eq!(o.board, BoardSetting::Fixed(Board::PicoPlus2));
        assert_eq!(
            o.packs,
            PacksSetting::Fixed(Packs {
                audio: true,
                gfx: false
            })
        );
    }

    // REQ: CFG-1, BRD-1
    #[test]
    fn the_card_wins_except_for_board_and_packs_which_come_from_flash() {
        let card = br#"{ "wifi": { "ssid": "card-net", "password": "c" }, "board": "pico-plus2", "packs": "gfx",
                         "morse": { "wpm": 20 } }"#;
        let mut flash_s = Settings::new();
        set(&mut flash_s, Key::WifiSsid, "flash-net").unwrap();
        set(&mut flash_s, Key::Board, "fruitjam").unwrap();
        set(&mut flash_s, Key::MorseWpm, "10").unwrap();
        let flash = saved(&flash_s);
        let mut out = Settings::new();

        // Card and flash: the card's settings, the flash's board and packs; the card's reported.
        let l = load(&mut out, Some(card), Some(&flash));
        assert_eq!(l.origin, Origin::Card);
        assert_eq!(l.error, None);
        assert_eq!(out.wifi.as_ref().unwrap().ssid.as_str(), "card-net");
        assert_eq!(out.morse_wpm, 20);
        assert_eq!(out.board, BoardSetting::Fixed(Board::FruitJam));
        assert_eq!(out.packs, PacksSetting::Auto);
        assert_eq!(l.card_board, BoardSetting::Fixed(Board::PicoPlus2));
        assert!(matches!(l.card_packs, PacksSetting::Fixed(p) if p.gfx && !p.audio));
        assert_eq!(
            start_overrides(Some(&flash)),
            (BoardSetting::Fixed(Board::FruitJam), PacksSetting::Auto)
        );

        // No card: the flash copy, all of it.
        let l = load(&mut out, None, Some(&flash));
        assert_eq!(l.origin, Origin::Flash);
        assert_eq!(out, flash_s);
        assert_eq!((l.card_board, l.card_packs), (BoardSetting::Auto, PacksSetting::Auto));

        // A card without flash settings: the card's, with board and packs auto.
        let l = load(&mut out, Some(card), None);
        assert_eq!(l.origin, Origin::Card);
        assert_eq!(out.morse_wpm, 20);
        assert_eq!((out.board, out.packs), (BoardSetting::Auto, PacksSetting::Auto));

        // A broken card file: the defaults (not the flash's settings), the flash's board still.
        let l = load(&mut out, Some(b"{ \"wifi\": "), Some(&flash));
        assert_eq!(l.origin, Origin::Defaults);
        assert!(l.error.is_some());
        assert_eq!(out.wifi, None);
        assert_eq!(out.board, BoardSetting::Fixed(Board::FruitJam));

        // A broken flash copy and no card: the defaults; its override is `auto`.
        let l = load(&mut out, None, Some(b"{ nope"));
        assert_eq!((l.origin, l.error.is_some()), (Origin::Defaults, true));
        assert_eq!(out, Settings::new());
        assert_eq!(
            start_overrides(Some(b"{ nope")),
            (BoardSetting::Auto, PacksSetting::Auto)
        );

        // Nothing at all, or a cleared flash copy (empty): the defaults, no error.
        for flash in [None, Some(&b""[..])] {
            out.morse_wpm = 25;
            let l = load(&mut out, None, flash);
            assert_eq!((l.origin, l.error), (Origin::Defaults, None));
            assert_eq!(out, Settings::new());
            assert_eq!(start_overrides(flash), (BoardSetting::Auto, PacksSetting::Auto));
        }
    }

    // REQ: CFG-1
    #[test]
    fn only_wifi_stations_and_morse_apply_at_once() {
        let now: std::vec::Vec<&str> = Key::ALL.iter().filter(|k| k.at_once()).map(|k| k.name()).collect();
        assert_eq!(
            now,
            ["wifi.ssid", "wifi.password", "morse.wpm", "morse.send", "morse.repeat"]
        );
        assert!(Key::Radio(3).at_once());
    }
}

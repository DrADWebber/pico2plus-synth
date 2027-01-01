// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Morse status for boards without a screen (SPEC §15.6, UI-13, DECISIONS D-25): text → an on/off timeline for an
//! indicator (a NeoPixel, the RGB backlight or an LED), in a colour per kind of message.
//!
//! PARIS timing: a dit is 1200 / wpm ms, a dah 3 dits, the gap inside a letter 1 dit, between letters 3, between
//! words 7. Below 15 wpm the letters are sent at 15 wpm and only the gaps are stretched (Farnsworth spacing, ARRL
//! formula), so the letters keep their sound at slow speeds. Unknown characters are skipped; case does not matter.
//! The `Sender` is ticked with the time; a new message replaces the one being sent, and the audio never waits.

use heapless::String;

use crate::ui::menu::Source;

/// The slowest settable speed (words per minute).
pub const WPM_MIN: u8 = 8;
/// The fastest settable speed.
pub const WPM_MAX: u8 = 25;
/// The speed out of the box.
pub const WPM_DEFAULT: u8 = 12;
/// Below this overall speed the letters are sent at this speed and the gaps stretched (Farnsworth).
pub const FARNSWORTH_WPM: u8 = 15;
/// Names (fonts, files, stations) are cut to this many letters and digits.
pub const NAME_MAX: usize = 12;
/// The longest message text.
pub const MESSAGE_MAX: usize = 32;

const LETTERS: [&str; 26] = [
    ".-", "-...", "-.-.", "-..", ".", "..-.", "--.", "....", "..", ".---", "-.-", ".-..", "--", "-.", "---", ".--.",
    "--.-", ".-.", "...", "-", "..-", "...-", ".--", "-..-", "-.--", "--..",
];

const DIGITS: [&str; 10] = [
    "-----", ".----", "..---", "...--", "....-", ".....", "-....", "--...", "---..", "----.",
];

/// The ITU code of a character as dots and dashes (`'A'` → `".-"`), any case; `None` if Morse has none.
pub fn code(c: char) -> Option<&'static str> {
    let c = c.to_ascii_uppercase();
    match c {
        'A'..='Z' => LETTERS.get(usize::from(c as u8 - b'A')).copied(),
        '0'..='9' => DIGITS.get(usize::from(c as u8 - b'0')).copied(),
        '.' => Some(".-.-.-"),
        ',' => Some("--..--"),
        '?' => Some("..--.."),
        '/' => Some("-..-."),
        '-' => Some("-....-"),
        '=' => Some("-...-"),
        '\'' => Some(".----."),
        '(' => Some("-.--."),
        ')' => Some("-.--.-"),
        ':' => Some("---..."),
        '+' => Some(".-.-."),
        '@' => Some(".--.-."),
        '"' => Some(".-..-."),
        _ => None,
    }
}

/// The lengths of a dit and the gaps at one speed, in ms.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Timing {
    /// The speed asked for, clamped to `WPM_MIN..=WPM_MAX`.
    pub wpm: u8,
    /// A dit (a dah is 3, the gap inside a letter 1) at the character speed.
    pub dit_ms: u32,
    /// The gap between letters.
    pub letter_gap_ms: u32,
    /// The gap between words.
    pub word_gap_ms: u32,
}

impl Timing {
    /// The timing for `wpm` (clamped to `WPM_MIN..=WPM_MAX`), Farnsworth below `FARNSWORTH_WPM`.
    pub const fn new(wpm: u8) -> Timing {
        let wpm = if wpm < WPM_MIN {
            WPM_MIN
        } else if wpm > WPM_MAX {
            WPM_MAX
        } else {
            wpm
        };
        let s = wpm as u32;
        let c = if s < FARNSWORTH_WPM as u32 {
            FARNSWORTH_WPM as u32
        } else {
            s
        };
        let dit_ms = 1200 / c;
        if s >= c {
            Timing {
                wpm,
                dit_ms,
                letter_gap_ms: 3 * dit_ms,
                word_gap_ms: 7 * dit_ms,
            }
        } else {
            // ARRL: the total delay per word, ta = (60 c − 37.2 s) / (s c) seconds, is shared out as 19 units
            // (3 per letter gap × 4 letter gaps + 7 for the word gap in PARIS).
            let ta_ms = (60_000 * c - 37_200 * s) / (s * c);
            Timing {
                wpm,
                dit_ms,
                letter_gap_ms: 3 * ta_ms / 19,
                word_gap_ms: 7 * ta_ms / 19,
            }
        }
    }

    /// A dah.
    pub const fn dah_ms(&self) -> u32 {
        3 * self.dit_ms
    }
}

/// One step of the timeline: the indicator on or off for `ms`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Element {
    pub on: bool,
    pub ms: u32,
}

/// Where a timeline is in its text. It holds no reference to the text, so a `Sender` can own both.
#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    /// Byte position of the next character to look at.
    pos: usize,
    /// The dots and dashes of the letter being sent.
    code: &'static [u8],
    /// The next symbol in `code`.
    idx: usize,
    /// An off gap still to emit (0: none).
    gap: u32,
    /// A letter has been sent (the next one is preceded by a gap).
    started: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Self::new()
    }
}

impl Cursor {
    pub const fn new() -> Self {
        Cursor {
            pos: 0,
            code: &[],
            idx: 0,
            gap: 0,
            started: false,
        }
    }

    /// The next element of `text` at `timing`, or `None` at the end. Call it with the same text every time.
    pub fn advance(&mut self, text: &str, timing: &Timing) -> Option<Element> {
        if self.gap > 0 {
            let ms = self.gap;
            self.gap = 0;
            return Some(Element { on: false, ms });
        }
        if self.idx < self.code.len() {
            return Some(self.symbol(timing));
        }
        let mut space = false;
        while let Some(c) = text.get(self.pos..).and_then(|rest| rest.chars().next()) {
            self.pos += c.len_utf8();
            if c.is_whitespace() {
                space = true;
                continue;
            }
            let Some(code) = code(c) else { continue };
            self.code = code.as_bytes();
            self.idx = 0;
            if self.started {
                let ms = if space {
                    timing.word_gap_ms
                } else {
                    timing.letter_gap_ms
                };
                return Some(Element { on: false, ms });
            }
            self.started = true;
            return Some(self.symbol(timing));
        }
        None
    }

    /// Emits the next dot or dash of the current letter (there is one) and queues the gap inside the letter.
    fn symbol(&mut self, timing: &Timing) -> Element {
        let dash = self.code.get(self.idx) == Some(&b'-');
        self.idx += 1;
        if self.idx < self.code.len() {
            self.gap = timing.dit_ms;
        }
        Element {
            on: true,
            ms: if dash { timing.dah_ms() } else { timing.dit_ms },
        }
    }
}

/// The timeline of a text as an iterator (for tests and for anything that wants it all at once).
#[derive(Clone, Debug)]
pub struct Timeline<'a> {
    text: &'a str,
    timing: Timing,
    cursor: Cursor,
}

impl Iterator for Timeline<'_> {
    type Item = Element;

    fn next(&mut self) -> Option<Element> {
        self.cursor.advance(self.text, &self.timing)
    }
}

/// `text` sent at `wpm`: the indicator's on/off steps, starting with the first dot or dash, ending with the last
/// (no trailing gap).
pub fn timeline(text: &str, wpm: u8) -> Timeline<'_> {
    Timeline {
        text,
        timing: Timing::new(wpm),
        cursor: Cursor::new(),
    }
}

/// The speeds the Morse-speed gesture steps through (SPEC §15.5: E double), slowest first.
pub const SPEEDS: [u8; 5] = [8, 12, 16, 20, 25];

/// The next speed after `wpm` for the Morse-speed gesture: the next faster of [`SPEEDS`], from the fastest back to
/// the slowest.
pub fn next_wpm(wpm: u8) -> u8 {
    SPEEDS.iter().copied().find(|&s| s > wpm).unwrap_or(SPEEDS[0])
}

/// The light the board sends Morse on (SPEC §15.6), for the texts that name it (the console's `morse`, the menu's
/// *Settings → Morse (…)*).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lamp {
    /// The Fruit Jam's red LED.
    RedLed,
    /// The GFX Pack's RGB backlight.
    Backlight,
    /// The Pico Plus 2's own LED (GPIO25).
    BoardLed,
    /// The Pico Plus 2 W's own LED (the CYW43439's WL_GPIO0; owner: the W sends on it, the GFX Pack's
    /// backlight then stays on).
    WirelessLed,
    /// None (a Pico Plus 2 W without the GFX Pack whose Wi-Fi chip didn't start).
    None,
}

impl Lamp {
    /// The console's words: "morse: changes at 12 wpm {on_text}, …".
    pub const fn on_text(self) -> &'static str {
        match self {
            Lamp::RedLed => "on the red LED",
            Lamp::Backlight => "on the GFX Pack's backlight",
            Lamp::BoardLed => "on the Plus 2's LED",
            Lamp::WirelessLed => "on the Plus 2 W's LED",
            Lamp::None => "with no light to send on (the W's LED is on its Wi-Fi chip, which didn't start)",
        }
    }

    /// The menu's setting label.
    pub const fn setting_label(self) -> &'static str {
        match self {
            Lamp::RedLed => "Morse (red LED)",
            Lamp::Backlight => "Morse (backlight)",
            Lamp::BoardLed | Lamp::WirelessLed => "Morse (LED)",
            Lamp::None => "Morse (no light)",
        }
    }
}

/// The indicator colours (SPEC §15.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Colour {
    White,
    Blue,
    Green,
    Cyan,
    Red,
}

impl Colour {
    /// Full-brightness RGB; the driver scales it.
    pub const fn rgb(self) -> (u8, u8, u8) {
        match self {
            Colour::White => (255, 255, 255),
            Colour::Blue => (0, 0, 255),
            Colour::Green => (0, 255, 0),
            Colour::Cyan => (0, 255, 255),
            Colour::Red => (255, 0, 0),
        }
    }

    /// The channels an on/off RGB light (the GFX Pack's backlight) lights for this colour: those whose part of
    /// [`Colour::rgb`] isn't 0. Every colour of the table is a set of channels fully on, so no PWM is needed.
    pub const fn channels(self) -> [bool; 3] {
        let (r, g, b) = self.rgb();
        [r != 0, g != 0, b != 0]
    }
}

/// What a message is about, which sets its colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The mode code (`Mode`): white.
    Mode,
    /// The style's name: blue.
    Style,
    /// A font, file or station name: green.
    Name,
    /// A menu item while navigating: cyan.
    MenuItem,
    /// `ERR` and a word: red.
    Error,
}

impl Kind {
    pub const fn colour(self) -> Colour {
        match self {
            Kind::Mode => Colour::White,
            Kind::Style => Colour::Blue,
            Kind::Name => Colour::Green,
            Kind::MenuItem => Colour::Cyan,
            Kind::Error => Colour::Red,
        }
    }
}

/// What is playing, as sent in Morse: source then set (SPEC §15.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// `GE`
    GenEngines,
    /// `GF`
    GenFont,
    /// `GS`
    GenSid,
    /// `LE`
    LiveEngines,
    /// `LF`
    LiveFont,
    /// `LS`
    LiveSid,
    /// `P`: playing a file.
    Playing,
    /// `D`: the drum machine (SPEC §16.8).
    Drums,
    /// `N`
    Network,
    /// `R`
    Radio,
    /// `U`
    UsbDrive,
    /// `I`
    Idle,
}

impl Mode {
    pub const fn text(self) -> &'static str {
        match self {
            Mode::GenEngines => "GE",
            Mode::GenFont => "GF",
            Mode::GenSid => "GS",
            Mode::LiveEngines => "LE",
            Mode::LiveFont => "LF",
            Mode::LiveSid => "LS",
            Mode::Playing => "P",
            Mode::Drums => "D",
            Mode::Network => "N",
            Mode::Radio => "R",
            Mode::UsbDrive => "U",
            Mode::Idle => "I",
        }
    }

    /// The mode of a menu source.
    pub const fn from_source(source: Source) -> Mode {
        match source {
            Source::GenEngines => Mode::GenEngines,
            Source::GenFont => Mode::GenFont,
            Source::GenSid => Mode::GenSid,
            Source::LiveEngines => Mode::LiveEngines,
            Source::LiveFont => Mode::LiveFont,
            Source::LiveSid => Mode::LiveSid,
            Source::File | Source::Network => Mode::Playing,
            Source::Drums => Mode::Drums,
        }
    }
}

/// `name` cut for Morse: ASCII letters and digits only, upper case, at most `NAME_MAX` of them.
pub fn short_name(name: &str) -> String<NAME_MAX> {
    let mut out = String::new();
    for c in name.chars().filter(char::is_ascii_alphanumeric) {
        if out.push(c.to_ascii_uppercase()).is_err() {
            break;
        }
    }
    out
}

/// The name of a file for Morse: the last path part without its extension, then `short_name`.
pub fn file_short_name(path: &str) -> String<NAME_MAX> {
    let base = path.rsplit('/').next().unwrap_or(path);
    let stem = match base.rfind('.') {
        Some(dot) if dot > 0 => base.get(..dot).unwrap_or(base),
        _ => base,
    };
    short_name(stem)
}

/// A message to send.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Message {
    pub kind: Kind,
    pub text: String<MESSAGE_MAX>,
}

impl Message {
    /// Text cut to `MESSAGE_MAX`, upper case, ASCII letters, digits and single spaces only.
    fn clean(kind: Kind, text: &str) -> Message {
        let mut out: String<MESSAGE_MAX> = String::new();
        let mut space = false;
        for c in text.chars() {
            if c.is_whitespace() {
                space = !out.is_empty();
                continue;
            }
            if !c.is_ascii_alphanumeric() {
                continue;
            }
            if space && out.push(' ').is_err() {
                break;
            }
            space = false;
            if out.push(c.to_ascii_uppercase()).is_err() {
                break;
            }
        }
        Message { kind, text: out }
    }

    /// The mode code, white.
    pub fn mode(mode: Mode) -> Message {
        Message::clean(Kind::Mode, mode.text())
    }

    /// A style's name (`HOUSE`), blue.
    pub fn style(name: &str) -> Message {
        Message::clean(Kind::Style, name)
    }

    /// A font or station name, green, cut by `short_name`.
    pub fn name(name: &str) -> Message {
        Message::clean(Kind::Name, short_name(name).as_str())
    }

    /// A file or font path, green, cut by `file_short_name`.
    pub fn file(path: &str) -> Message {
        Message::clean(Kind::Name, file_short_name(path).as_str())
    }

    /// A menu item's short name, cyan: its first word, letters and digits.
    pub fn menu_item(name: &str) -> Message {
        let word = name.split_whitespace().next().unwrap_or("");
        Message::clean(Kind::MenuItem, short_name(word).as_str())
    }

    /// `ERR` and a short word (`NOSD`, `NOFONT`, `WIFI`, `CRASH`), red.
    pub fn error(word: &str) -> Message {
        let mut m = Message::clean(Kind::Error, word);
        let mut text: String<MESSAGE_MAX> = String::new();
        // "ERR " is 4 bytes and `m.text` came from a String of the same size, cut if needed.
        let _ = text.push_str("ERR");
        for c in m.text.chars() {
            if text.len() == 3 && text.push(' ').is_err() {
                break;
            }
            if text.push(c).is_err() {
                break;
            }
        }
        m.text = text;
        m
    }
}

/// The indicator as the `Sender` wants it now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Light {
    pub on: bool,
    /// The message's colour (white when idle).
    pub colour: Colour,
}

/// Sends one message at a time; `tick` it with the time (any rate; it catches up if ticked late).
#[derive(Clone, Debug)]
pub struct Sender {
    timing: Timing,
    message: Option<Message>,
    cursor: Cursor,
    element: Option<Element>,
    since: u32,
}

impl Sender {
    pub const fn new(wpm: u8) -> Self {
        Sender {
            timing: Timing::new(wpm),
            message: None,
            cursor: Cursor::new(),
            element: None,
            since: 0,
        }
    }

    /// The speed (clamped to `WPM_MIN..=WPM_MAX`), from the next element on.
    pub fn set_wpm(&mut self, wpm: u8) {
        self.timing = Timing::new(wpm);
    }

    pub fn wpm(&self) -> u8 {
        self.timing.wpm
    }

    /// Starts `message` now, replacing the one being sent.
    pub fn send(&mut self, message: Message, now_ms: u32) {
        self.cursor = Cursor::new();
        self.element = self.cursor.advance(message.text.as_str(), &self.timing);
        self.message = if self.element.is_some() { Some(message) } else { None };
        self.since = now_ms;
    }

    /// Stops sending.
    pub fn stop(&mut self) {
        self.message = None;
        self.element = None;
    }

    /// A message is being sent.
    pub fn is_busy(&self) -> bool {
        self.element.is_some()
    }

    /// The message being sent.
    pub fn message(&self) -> Option<&Message> {
        self.message.as_ref()
    }

    /// Milliseconds from `now_ms` until the element on air ends (the light's next possible edge); `None` when idle.
    /// A driver sleeps that long instead of polling (a timer per edge).
    pub fn until_change(&self, now_ms: u32) -> Option<u32> {
        self.element
            .map(|e| e.ms.saturating_sub(now_ms.wrapping_sub(self.since)))
    }

    /// Moves on to `now_ms` (wrap-safe) and says how the indicator should be.
    pub fn tick(&mut self, now_ms: u32) -> Light {
        while let Some(e) = self.element {
            if now_ms.wrapping_sub(self.since) < e.ms {
                break;
            }
            self.since = self.since.wrapping_add(e.ms);
            self.element = match &self.message {
                Some(m) => self.cursor.advance(m.text.as_str(), &self.timing),
                None => None,
            };
        }
        if self.element.is_none() {
            self.message = None;
        }
        Light {
            on: self.element.is_some_and(|e| e.on),
            colour: self.message.as_ref().map_or(Colour::White, |m| m.kind.colour()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String as StdString;
    use std::vec::Vec;

    /// Turns a timeline back into text: `.`/`-` for on, nothing for the gap inside a letter, ` ` between letters,
    /// ` / ` between words. Fails on any duration that isn't one of the timing's.
    fn decode(text: &str, wpm: u8) -> StdString {
        let t = Timing::new(wpm);
        let mut out = StdString::new();
        for e in timeline(text, wpm) {
            match (e.on, e.ms) {
                (true, ms) if ms == t.dit_ms => out.push('.'),
                (true, ms) if ms == t.dah_ms() => out.push('-'),
                (false, ms) if ms == t.dit_ms => {}
                (false, ms) if ms == t.letter_gap_ms => out.push(' '),
                (false, ms) if ms == t.word_gap_ms => out.push_str(" / "),
                other => panic!("unexpected element {other:?}"),
            }
        }
        out
    }

    // REQ: UI-13
    #[test]
    fn letters_digits_and_gaps_at_twenty_wpm() {
        let t = Timing::new(20);
        assert_eq!(
            (t.dit_ms, t.dah_ms(), t.letter_gap_ms, t.word_gap_ms),
            (60, 180, 180, 420)
        );
        assert_eq!(decode("SOS 73", 20), "... --- ... / --... ...--");
        assert_eq!(decode("paris", 20), decode("PARIS", 20));
    }

    // REQ: UI-13
    #[test]
    fn every_letter_and_digit_has_the_itu_code() {
        let mut all = StdString::new();
        for c in ('A'..='Z').chain('0'..='9') {
            all.push_str(code(c).expect("code"));
            all.push(' ');
        }
        assert_eq!(
            all.trim_end(),
            ".- -... -.-. -.. . ..-. --. .... .. .--- -.- .-.. -- -. --- .--. --.- .-. ... - ..- ...- .-- -..- -.-- \
             --.. ----- .---- ..--- ...-- ....- ..... -.... --... ---.. ----."
        );
        assert_eq!(code('?'), Some("..--.."));
        assert_eq!(code('/'), Some("-..-."));
        assert_eq!(code('#'), None);
    }

    // REQ: UI-13
    #[test]
    fn unknown_characters_are_skipped() {
        assert_eq!(decode("E#T", 20), ". -");
        assert_eq!(decode("  E  é  T  ", 20), ". / -");
        assert_eq!(timeline("", 12).count(), 0);
        assert_eq!(timeline("#~", 12).count(), 0);
    }

    // REQ: UI-13
    #[test]
    fn paris_takes_one_minute_over_wpm_at_every_speed() {
        for wpm in [8_u8, 10, 12, 15, 20, 25] {
            let t = Timing::new(wpm);
            // PARIS with its trailing word gap is one word.
            let total: u32 = timeline("PARIS", wpm).map(|e| e.ms).sum::<u32>() + t.word_gap_ms;
            let want = 60_000 / u32::from(wpm);
            assert!(total.abs_diff(want) <= 20, "{wpm} wpm: {total} ms, want {want}");
        }
    }

    // REQ: UI-13
    #[test]
    fn farnsworth_below_fifteen_wpm_keeps_the_letters_fast() {
        let slow = Timing::new(12);
        assert_eq!(slow.dit_ms, 80, "letters at 15 wpm");
        assert!(slow.letter_gap_ms > 3 * 80 && slow.word_gap_ms > 7 * 80, "{slow:?}");
        assert_eq!(slow.word_gap_ms * 3 / 7, slow.letter_gap_ms);
        // At 15 and above it is plain PARIS timing.
        assert_eq!(
            Timing::new(15),
            Timing {
                wpm: 15,
                dit_ms: 80,
                letter_gap_ms: 240,
                word_gap_ms: 560
            }
        );
        assert_eq!(Timing::new(25).dit_ms, 48);
        // Clamped to 8..=25.
        assert_eq!(Timing::new(1), Timing::new(WPM_MIN));
        assert_eq!(Timing::new(99), Timing::new(WPM_MAX));
        assert_eq!(Sender::new(0).wpm(), WPM_MIN);
    }

    // REQ: UI-13
    #[test]
    fn kinds_have_their_colours_and_modes_their_codes() {
        assert_eq!(Message::mode(Mode::GenFont).kind.colour(), Colour::White);
        assert_eq!(Message::style("house").kind.colour(), Colour::Blue);
        assert_eq!(Message::name("x").kind.colour(), Colour::Green);
        assert_eq!(Message::menu_item("x").kind.colour(), Colour::Cyan);
        assert_eq!(Message::error("NOSD").kind.colour(), Colour::Red);
        let codes: Vec<&str> = [
            Mode::GenEngines,
            Mode::GenFont,
            Mode::GenSid,
            Mode::LiveEngines,
            Mode::LiveFont,
            Mode::LiveSid,
            Mode::Playing,
            Mode::Drums,
            Mode::Network,
            Mode::Radio,
            Mode::UsbDrive,
            Mode::Idle,
        ]
        .iter()
        .map(|m| m.text())
        .collect();
        assert_eq!(
            codes,
            ["GE", "GF", "GS", "LE", "LF", "LS", "P", "D", "N", "R", "U", "I"]
        );
        for s in Source::ALL {
            assert!(!Mode::from_source(s).text().is_empty());
        }
        assert_eq!(Mode::from_source(Source::LiveSid), Mode::LiveSid);
        assert_eq!(Mode::from_source(Source::File), Mode::Playing);
        assert_eq!(Mode::from_source(Source::Drums), Mode::Drums);
        // Two letters, a letter gap between: G E.
        assert_eq!(decode(Message::mode(Mode::GenEngines).text.as_str(), 12), "--. .");
    }

    // REQ: UI-13
    #[test]
    fn names_are_cut_to_twelve_letters_and_digits() {
        assert_eq!(short_name("Groove Salad").as_str(), "GROOVESALAD");
        assert_eq!(short_name("GeneralUser-GS v1.471").as_str(), "GENERALUSERG");
        assert_eq!(
            file_short_name("/synth/soundfonts/GeneralUser-GS.sf2").as_str(),
            "GENERALUSERG"
        );
        assert_eq!(file_short_name("/music/a.mid").as_str(), "A");
        assert_eq!(file_short_name("noext").as_str(), "NOEXT");
        assert_eq!(file_short_name("/.hidden").as_str(), "HIDDEN");
        assert_eq!(Message::file("/m/Café del Mar.mod").text.as_str(), "CAFDELMAR");
        assert_eq!(Message::menu_item("Source  (generator)").text.as_str(), "SOURCE");
        assert_eq!(Message::style("drum and bass").text.as_str(), "DRUM AND BASS");
        assert_eq!(Message::error("nofont").text.as_str(), "ERR NOFONT");
        assert_eq!(
            decode(Message::error("WIFI").text.as_str(), 20),
            ". .-. .-. / .-- .. ..-. .."
        );
    }

    /// The sender's light every `step` ms from `start` until idle: (on, colour) runs as (on, ms).
    fn record(s: &mut Sender, start: u32, step: u32) -> Vec<(bool, u32, Colour)> {
        let mut runs: Vec<(bool, u32, Colour)> = Vec::new();
        let mut now = start;
        for _ in 0..100_000 {
            let l = s.tick(now);
            if !s.is_busy() {
                break;
            }
            match runs.last_mut() {
                Some(r) if r.0 == l.on => r.1 += step,
                _ => runs.push((l.on, step, l.colour)),
            }
            now = now.wrapping_add(step);
        }
        runs
    }

    // REQ: UI-13
    #[test]
    fn the_sender_follows_the_timeline_in_colour() {
        let mut s = Sender::new(20);
        assert_eq!(
            s.tick(0),
            Light {
                on: false,
                colour: Colour::White
            }
        );
        s.send(Message::error("E"), 1000);
        let runs = record(&mut s, 1000, 5);
        let want: Vec<(bool, u32)> = timeline("ERR E", 20).map(|e| (e.on, e.ms)).collect();
        let got: Vec<(bool, u32)> = runs.iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(got, want);
        assert!(runs.iter().all(|r| r.2 == Colour::Red));
        assert_eq!(
            s.tick(100_000),
            Light {
                on: false,
                colour: Colour::White
            }
        );
    }

    // REQ: UI-13
    #[test]
    fn the_sender_is_wrap_safe_and_catches_up() {
        let mut s = Sender::new(20);
        let start = u32::MAX - 100;
        s.send(Message::style("T"), start);
        assert!(s.tick(start).on);
        assert!(s.tick(start.wrapping_add(179)).on, "a dah lasts 180 ms across the wrap");
        assert!(!s.tick(start.wrapping_add(180)).on);
        // One long late tick runs to the end.
        s.send(Message::style("PARIS"), 0);
        s.tick(60_000);
        assert!(!s.is_busy());
    }

    // REQ: UI-13
    #[test]
    fn a_new_message_replaces_the_current_one() {
        let mut s = Sender::new(20);
        s.send(Message::style("HOUSE"), 0);
        s.tick(100);
        s.send(Message::menu_item("T"), 200);
        assert_eq!(s.message().map(|m| m.kind), Some(Kind::MenuItem));
        let l = s.tick(200);
        assert_eq!(
            l,
            Light {
                on: true,
                colour: Colour::Cyan
            }
        );
        // T is one dah: off and idle after it, the rest of HOUSE never comes.
        assert!(s.tick(379).on);
        assert!(!s.tick(380).on);
        assert!(!s.is_busy());
        // An empty message sends nothing.
        s.send(Message::name("--"), 400);
        assert!(!s.is_busy());
    }

    // REQ: UI-13
    #[test]
    fn until_change_is_the_time_to_the_next_edge() {
        let mut s = Sender::new(20);
        assert_eq!(s.until_change(0), None, "idle");
        let start = u32::MAX - 50;
        s.send(Message::style("TE"), start);
        s.tick(start);
        assert_eq!(s.until_change(start), Some(180), "T: one dah");
        assert_eq!(s.until_change(start.wrapping_add(100)), Some(80), "across the wrap");
        s.tick(start.wrapping_add(180));
        assert_eq!(s.until_change(start.wrapping_add(180)), Some(180), "the letter gap");
        s.tick(start.wrapping_add(360));
        assert_eq!(s.until_change(start.wrapping_add(370)), Some(50), "E: one dit");
        s.tick(start.wrapping_add(420));
        assert_eq!(s.until_change(start.wrapping_add(420)), None, "done");
    }

    // REQ: UI-13, UI-12
    #[test]
    fn the_speed_gesture_steps_through_the_speeds_and_wraps() {
        assert_eq!(next_wpm(WPM_DEFAULT), 16);
        let mut w = WPM_MIN;
        let mut seen = std::vec::Vec::new();
        for _ in 0..SPEEDS.len() {
            seen.push(w);
            w = next_wpm(w);
        }
        assert_eq!(seen, SPEEDS);
        assert_eq!(w, WPM_MIN);
        // A speed set by hand between steps goes to the next step up; past the fastest, the slowest.
        assert_eq!(next_wpm(13), 16);
        assert_eq!(next_wpm(WPM_MAX), WPM_MIN);
        assert_eq!(next_wpm(200), WPM_MIN);
        assert!(SPEEDS.iter().all(|s| (WPM_MIN..=WPM_MAX).contains(s)));
    }

    // REQ: UI-13
    #[test]
    fn an_on_off_rgb_light_shows_each_kind_in_its_colour() {
        // SPEC §15.6: mode white, style blue, name green, menu item cyan, error red, as R, G, B on or off.
        let lit = |m: Message| m.kind.colour().channels();
        assert_eq!(lit(Message::mode(Mode::GenFont)), [true, true, true]);
        assert_eq!(lit(Message::style("house")), [false, false, true]);
        assert_eq!(lit(Message::name("x")), [false, true, false]);
        assert_eq!(lit(Message::menu_item("x")), [false, true, true]);
        assert_eq!(lit(Message::error("NOSD")), [true, false, false]);
        // Full on or off: nothing in between that would need PWM.
        for c in [Colour::White, Colour::Blue, Colour::Green, Colour::Cyan, Colour::Red] {
            let (r, g, b) = c.rgb();
            assert!([r, g, b].iter().all(|&v| v == 0 || v == 255), "{c:?}");
        }
    }
}

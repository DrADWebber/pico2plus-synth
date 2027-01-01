// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the Morse indicator says, and when (SPEC §15.6, UI-13): the board-independent half of Morse status. The
//! firmware feeds the `Announcer` a `Status` snapshot (what plays, the style, the name, the menu line) and errors as
//! they happen; it decides what to send and in which order, filtered by the `Level` set. The `Indicator` adds the
//! `Sender` and an idle heartbeat and tells the firmware how to set the light and when to wake up next (at the next
//! edge: a timer per edge, no polling at the Morse rate).

use heapless::String;

use super::morse::{Colour, Kind, Message, Mode, NAME_MAX, Sender, file_short_name, short_name};

/// How much is sent (`morse send` on the console, `morse.send` in `/synth.json`, *Morse* in the menu's Settings).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// Nothing (the announce gesture and `morse` still repeat the status on request).
    Off,
    /// Errors only.
    Errors,
    /// Errors, the mode on every source change, the style, font, file and station names.
    Changes,
    /// As `Changes`, and the menu's items while navigating (noisy with a screen).
    All,
}

/// The level out of the box (owner: on, in every build).
pub const LEVEL_DEFAULT: Level = Level::Changes;

impl Level {
    pub const ALL: [Level; 4] = [Level::Off, Level::Errors, Level::Changes, Level::All];

    /// The word in `/synth.json`, on the console and in the menu.
    pub const fn name(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Errors => "errors",
            Level::Changes => "changes",
            Level::All => "all",
        }
    }

    /// `name`'s inverse, any case; `on` is `changes`.
    pub fn parse(s: &str) -> Option<Level> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("on") {
            return Some(Level::Changes);
        }
        Level::ALL.iter().copied().find(|l| s.eq_ignore_ascii_case(l.name()))
    }

    /// For an atomic: the index in `ALL`.
    pub const fn to_u8(self) -> u8 {
        self as u8
    }

    /// `to_u8`'s inverse; anything else is the default.
    pub const fn from_u8(v: u8) -> Level {
        match v {
            0 => Level::Off,
            1 => Level::Errors,
            3 => Level::All,
            _ => LEVEL_DEFAULT,
        }
    }

    /// Messages of `kind` are sent at this level.
    pub const fn allows(self, kind: Kind) -> bool {
        match kind {
            Kind::Error => !matches!(self, Level::Off),
            Kind::Mode | Kind::Style | Kind::Name => matches!(self, Level::Changes | Level::All),
            Kind::MenuItem => matches!(self, Level::All),
        }
    }
}

/// The errors sent as `ERR` and a word (SPEC §15.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorWord {
    /// No card in the slot at start-up.
    NoSd,
    /// The card is there but failing (its reads timed out).
    Sd,
    /// A font was wanted and none loaded.
    NoFont,
    /// Wi-Fi or a network stream failed.
    Wifi,
    /// The board restarted after a crash.
    Crash,
    /// The codec didn't set up (no sound).
    Codec,
    /// No PSRAM (no card, no menu, no fonts).
    Psram,
}

impl ErrorWord {
    const ALL: [ErrorWord; 7] = [
        ErrorWord::NoSd,
        ErrorWord::Sd,
        ErrorWord::NoFont,
        ErrorWord::Wifi,
        ErrorWord::Crash,
        ErrorWord::Codec,
        ErrorWord::Psram,
    ];

    /// The word after `ERR`.
    pub const fn word(self) -> &'static str {
        match self {
            ErrorWord::NoSd => "NOSD",
            ErrorWord::Sd => "SD",
            ErrorWord::NoFont => "NOFONT",
            ErrorWord::Wifi => "WIFI",
            ErrorWord::Crash => "CRASH",
            ErrorWord::Codec => "CODEC",
            ErrorWord::Psram => "PSRAM",
        }
    }

    /// For an atomic: 1.., never 0 (0 is "none").
    pub const fn code(self) -> u8 {
        self as u8 + 1
    }

    /// `code`'s inverse; 0 and unknown codes are `None`.
    pub fn from_code(code: u8) -> Option<ErrorWord> {
        ErrorWord::ALL.get(usize::from(code.checked_sub(1)?)).copied()
    }
}

/// What the board is doing, as far as Morse cares. Names are cut by the announcer (letters and digits, upper case).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status<'a> {
    pub mode: Mode,
    /// The generator's style (a generator plays), else `None`.
    pub style: Option<&'a str>,
    /// The font (a font source), file or station (one plays): a path or a name; `None` otherwise.
    pub name: Option<&'a str>,
    /// The menu's highlighted line while the menu is open (an item's one-word name, or a file list's entry), else
    /// `None`.
    pub menu_item: Option<&'a str>,
}

const P_ERROR: u8 = 1;
const P_MODE: u8 = 2;
const P_STYLE: u8 = 4;
const P_NAME: u8 = 8;
const P_MENU: u8 = 16;

/// Decides what to send from status changes and errors; holds what was seen last and what is still to send.
#[derive(Clone, Debug)]
pub struct Announcer {
    level: Level,
    /// A status has been seen (the first one announces the mode).
    seen: bool,
    mode: Mode,
    style: String<NAME_MAX>,
    name: String<NAME_MAX>,
    menu: String<NAME_MAX>,
    /// Errors still to send: bit `code - 1` per `ErrorWord`.
    errors: u8,
    /// Errors still in force (same bits): every error reported since start-up until `clear_error` (the firmware
    /// clears `CRASH` on `crash clear` and `WIFI` when Wi-Fi joins; the others last until a restart). Repeated.
    in_force: u8,
    /// `P_*` bits still to send.
    pending: u8,
}

impl Announcer {
    pub const fn new(level: Level) -> Self {
        Announcer {
            level,
            seen: false,
            mode: Mode::Idle,
            style: String::new(),
            name: String::new(),
            menu: String::new(),
            errors: 0,
            in_force: 0,
            pending: 0,
        }
    }

    pub fn level(&self) -> Level {
        self.level
    }

    /// A new level; what it no longer allows is dropped from the queue.
    pub fn set_level(&mut self, level: Level) {
        self.level = level;
        self.pending &= self.mask();
        if self.pending & P_ERROR == 0 {
            self.errors = 0;
        }
    }

    /// The `P_*` bits the level allows.
    fn mask(&self) -> u8 {
        let mut m = 0;
        for (bit, kind) in [
            (P_ERROR, Kind::Error),
            (P_MODE, Kind::Mode),
            (P_STYLE, Kind::Style),
            (P_NAME, Kind::Name),
            (P_MENU, Kind::MenuItem),
        ] {
            if self.level.allows(kind) {
                m |= bit;
            }
        }
        m
    }

    /// Queues what the level allows of `bits`; whether anything was queued (send now, replacing the message on air).
    fn queue(&mut self, bits: u8) -> bool {
        let bits = bits & self.mask();
        self.pending |= bits;
        bits != 0
    }

    /// A new snapshot: the mode on every change (and the first time), the style, name and menu line when they change
    /// to something. Whether something new is to be sent now.
    pub fn update(&mut self, status: &Status<'_>) -> bool {
        let mut bits = 0;
        if !self.seen || status.mode != self.mode {
            self.seen = true;
            self.mode = status.mode;
            bits |= P_MODE;
        }
        let style = status.style.map(short_name).unwrap_or_default();
        if style != self.style {
            if !style.is_empty() {
                bits |= P_STYLE;
            }
            self.style = style;
        }
        let name = status.name.map(file_short_name).unwrap_or_default();
        if name != self.name {
            if !name.is_empty() {
                bits |= P_NAME;
            }
            self.name = name;
        }
        let menu = status.menu_item.map(file_short_name).unwrap_or_default();
        if menu != self.menu {
            if !menu.is_empty() {
                bits |= P_MENU;
            }
            self.menu = menu;
        }
        self.queue(bits)
    }

    /// An error happened. Whether it is to be sent now. Several waiting are sent one after the other, in
    /// `ErrorWord`'s order.
    pub fn error(&mut self, error: ErrorWord) -> bool {
        self.in_force |= 1 << (error.code() - 1);
        let queued = self.queue(P_ERROR);
        if queued {
            self.errors |= 1 << (error.code() - 1);
        }
        queued
    }

    /// The announce gesture or `morse`: the mode, style and name again, at any level (even `Off`: it was asked for).
    pub fn repeat(&mut self) -> bool {
        self.pending |= P_MODE;
        if !self.style.is_empty() {
            self.pending |= P_STYLE;
        }
        if !self.name.is_empty() {
            self.pending |= P_NAME;
        }
        true
    }

    /// The condition behind `error` is over (`crash clear`, Wi-Fi joined): no longer repeated. A copy still queued
    /// is sent.
    pub fn clear_error(&mut self, error: ErrorWord) {
        self.in_force &= !(1 << (error.code() - 1));
    }

    /// Errors still in force (`ErrorWord::code() - 1` bits).
    pub fn errors_in_force(&self) -> u8 {
        self.in_force
    }

    /// The timed repeat (SPEC §15.6 "Repeat"): at `changes`/`all` the errors still in force, then the mode, style
    /// and name; at `errors` only the errors still in force; at `off` nothing. Whether anything was queued.
    pub fn repeat_status(&mut self) -> bool {
        let mut bits = if self.in_force != 0 { P_ERROR } else { 0 };
        if self.level.allows(Kind::Mode) {
            bits |= P_MODE;
            if !self.style.is_empty() {
                bits |= P_STYLE;
            }
            if !self.name.is_empty() {
                bits |= P_NAME;
            }
        }
        let queued = self.queue(bits);
        if self.pending & P_ERROR != 0 {
            self.errors |= self.in_force;
        }
        queued
    }

    /// Something is still to send.
    pub fn has_pending(&self) -> bool {
        self.pending != 0
    }

    /// The next message to send, most important first: error, mode, style, name, menu line.
    pub fn pop(&mut self) -> Option<Message> {
        while self.pending != 0 {
            let bit = self.pending & self.pending.wrapping_neg();
            self.pending &= !bit;
            let m = match bit {
                P_ERROR => {
                    let code = self.errors.trailing_zeros() as u8 + 1;
                    self.errors &= self.errors.wrapping_sub(1);
                    if self.errors != 0 {
                        self.pending |= P_ERROR;
                    }
                    ErrorWord::from_code(code).map(|e| Message::error(e.word()))
                }
                P_MODE => Some(Message::mode(self.mode)),
                P_STYLE => Some(Message::style(&self.style)),
                P_NAME => Some(Message::name(&self.name)),
                _ => Some(Message::menu_item(&self.menu)),
            };
            if let Some(m) = m.filter(|m| !m.text.is_empty()) {
                return Some(m);
            }
        }
        None
    }
}

/// The idle heartbeat: a blip this long ...
pub const HEARTBEAT_ON_MS: u32 = 30;
/// ... this often, the first one this long after the last message ended. Shorter than any dit (48 ms at 25 wpm) and
/// alone in two seconds of dark, so it can't be read as Morse.
pub const HEARTBEAT_EVERY_MS: u32 = 2000;
/// The longest the `Indicator` sleeps: how soon a status change is noticed.
pub const POLL_MS: u32 = 100;
/// The status is sent again this long after the last message while nothing changes (`morse.repeat`, SPEC §15.6).
pub const REPEAT_S_DEFAULT: u16 = 60;
/// The longest repeat interval that can be set (an hour); 0 is never.
pub const REPEAT_S_MAX: u16 = 3600;
/// The speed of the slow repeat (SPEC §15.5: the GFX Pack's E long, BOOT long with it): the slowest there is.
pub const SLOW_WPM: u8 = super::morse::WPM_MIN;

/// The light as the `Indicator` wants it, and when to call `tick` again at the latest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Output {
    pub on: bool,
    /// The message's colour (white for the heartbeat), for a coloured indicator.
    pub colour: Colour,
    /// Milliseconds from now to the next edge (or the next status look), at most `POLL_MS`.
    pub wake_in_ms: u32,
}

/// `now` is at or after `t` (wrap-safe, within ~24 days).
fn reached(now: u32, t: u32) -> bool {
    now.wrapping_sub(t) < 1 << 31
}

/// The announcer, the sender and the heartbeat together: the firmware's whole Morse state (~200 bytes).
#[derive(Clone, Debug)]
pub struct Indicator {
    pub announcer: Announcer,
    sender: Sender,
    /// The next queued message starts then (a word gap after the last one).
    gap_until: Option<u32>,
    /// Sending or waiting for the gap at the last tick.
    was_busy: bool,
    /// Nothing sent since then (the heartbeat's phase).
    idle_since: u32,
    /// The timed repeat is due `repeat_ms` after this: the last message's end, or the last look that found nothing
    /// to repeat.
    repeat_from: u32,
    /// The timed repeat's interval (`REPEAT_S_DEFAULT`; 0 never).
    repeat_ms: u32,
    /// The speed set (`set_wpm`); the sender's own is `SLOW_WPM` during a slow repeat.
    wpm: u8,
    /// A slow repeat is on air (or queued): back to `wpm` when the light goes idle.
    slow: bool,
}

impl Indicator {
    pub const fn new(level: Level, wpm: u8) -> Self {
        Indicator {
            announcer: Announcer::new(level),
            sender: Sender::new(wpm),
            gap_until: None,
            was_busy: false,
            idle_since: 0,
            repeat_from: 0,
            repeat_ms: REPEAT_S_DEFAULT as u32 * 1000,
            wpm: super::morse::Timing::new(wpm).wpm,
            slow: false,
        }
    }

    /// The timed repeat's interval in seconds (at most `REPEAT_S_MAX`), 0 never.
    pub fn set_repeat_s(&mut self, s: u16) {
        self.repeat_ms = u32::from(s.min(REPEAT_S_MAX)) * 1000;
    }

    pub fn repeat_s(&self) -> u16 {
        (self.repeat_ms / 1000) as u16
    }

    /// The speed (clamped to `WPM_MIN..=WPM_MAX`); a slow repeat on air keeps its speed and the next message has
    /// this one.
    pub fn set_wpm(&mut self, wpm: u8) {
        self.wpm = super::morse::Timing::new(wpm).wpm;
        if !self.slow {
            self.sender.set_wpm(self.wpm);
        }
    }

    /// The speed set (not the slow repeat's).
    pub fn wpm(&self) -> u8 {
        self.wpm
    }

    /// Says the status again at `SLOW_WPM` (SPEC §15.5 "repeat slowly"), as `announcer.repeat()` does at the set
    /// speed; what follows it once the light is idle again has the set speed. `true`: pass it as `tick`'s `fresh`.
    pub fn repeat_slowly(&mut self) -> bool {
        let fresh = self.announcer.repeat();
        if fresh {
            self.slow = true;
            self.sender.set_wpm(SLOW_WPM);
        }
        fresh
    }

    /// Moves on to `now_ms`. `fresh`: the announcer just queued something (its `update`, `error` or `repeat` said
    /// so): the most important pending message starts now, cutting the one on air.
    pub fn tick(&mut self, now_ms: u32, mut fresh: bool) -> Output {
        if !fresh
            && self.repeat_ms != 0
            && !self.was_busy
            && !self.sender.is_busy()
            && !self.announcer.has_pending()
            && reached(now_ms, self.repeat_from.wrapping_add(self.repeat_ms))
        {
            if self.announcer.repeat_status() {
                fresh = true;
            } else {
                // Nothing to repeat at this level: look again an interval later, not at every wake-up.
                self.repeat_from = now_ms;
            }
        }
        if fresh && let Some(m) = self.announcer.pop() {
            self.sender.send(m, now_ms);
            self.gap_until = None;
        }
        let mut light = self.sender.tick(now_ms);
        if !self.sender.is_busy() && self.announcer.has_pending() {
            let word_gap = super::morse::Timing::new(self.sender.wpm()).word_gap_ms;
            let at = *self.gap_until.get_or_insert(now_ms.wrapping_add(word_gap));
            if reached(now_ms, at) {
                self.gap_until = None;
                if let Some(m) = self.announcer.pop() {
                    self.sender.send(m, now_ms);
                    light = self.sender.tick(now_ms);
                }
            }
        }
        let busy = self.sender.is_busy() || self.gap_until.is_some();
        if self.was_busy && !busy {
            self.idle_since = now_ms;
            self.repeat_from = now_ms;
            if self.slow {
                self.slow = false;
                self.sender.set_wpm(self.wpm);
            }
        }
        self.was_busy = busy;
        let (on, wake) = if self.sender.is_busy() {
            (light.on, self.sender.until_change(now_ms).unwrap_or(POLL_MS))
        } else if let Some(at) = self.gap_until {
            (false, at.wrapping_sub(now_ms))
        } else {
            let idle = now_ms.wrapping_sub(self.idle_since);
            if idle < HEARTBEAT_EVERY_MS {
                (false, HEARTBEAT_EVERY_MS - idle)
            } else {
                let phase = idle % HEARTBEAT_EVERY_MS;
                if phase < HEARTBEAT_ON_MS {
                    (true, HEARTBEAT_ON_MS - phase)
                } else {
                    (false, HEARTBEAT_EVERY_MS - phase)
                }
            }
        };
        Output {
            on,
            colour: light.colour,
            wake_in_ms: wake.clamp(1, POLL_MS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::morse::{Timing, timeline};
    use std::vec::Vec;

    fn status<'a>(mode: Mode, style: Option<&'a str>, name: Option<&'a str>, menu: Option<&'a str>) -> Status<'a> {
        Status {
            mode,
            style,
            name,
            menu_item: menu,
        }
    }

    /// Every message the announcer has queued, as (kind, text).
    fn drain(a: &mut Announcer) -> Vec<(Kind, std::string::String)> {
        let mut out = Vec::new();
        while let Some(m) = a.pop() {
            out.push((m.kind, std::string::String::from(m.text.as_str())));
        }
        out
    }

    fn texts(a: &mut Announcer) -> Vec<std::string::String> {
        drain(a).into_iter().map(|(_, t)| t).collect()
    }

    // REQ: UI-13
    #[test]
    fn levels_parse_and_round_trip() {
        for l in Level::ALL {
            assert_eq!(Level::parse(l.name()), Some(l));
            assert_eq!(Level::from_u8(l.to_u8()), l);
        }
        assert_eq!(Level::parse(" Changes "), Some(Level::Changes));
        assert_eq!(Level::parse("on"), Some(Level::Changes));
        assert_eq!(Level::parse("loud"), None);
        assert_eq!(Level::from_u8(200), LEVEL_DEFAULT);
        assert_eq!(LEVEL_DEFAULT, Level::Changes);
        for e in ErrorWord::ALL {
            assert_eq!(ErrorWord::from_code(e.code()), Some(e));
        }
        assert_eq!(ErrorWord::from_code(0), None);
        assert_eq!(ErrorWord::from_code(99), None);
    }

    // REQ: UI-13
    #[test]
    fn the_first_status_and_every_source_change_announce_the_mode() {
        let mut a = Announcer::new(Level::Changes);
        assert!(a.update(&status(Mode::Idle, None, None, None)));
        assert_eq!(drain(&mut a), [(Kind::Mode, "I".into())]);
        assert!(!a.update(&status(Mode::Idle, None, None, None)), "nothing changed");
        assert!(!a.has_pending());
        assert!(a.update(&status(Mode::GenEngines, Some("house"), None, None)));
        assert_eq!(
            drain(&mut a),
            [(Kind::Mode, "GE".into()), (Kind::Style, "HOUSE".into())]
        );
        assert!(a.update(&status(Mode::Drums, None, None, None)));
        assert_eq!(texts(&mut a), ["D"]);
        assert!(a.update(&status(Mode::UsbDrive, None, None, None)));
        assert_eq!(texts(&mut a), ["U"]);
    }

    // REQ: UI-13
    #[test]
    fn style_and_name_changes_are_announced_alone() {
        let mut a = Announcer::new(Level::Changes);
        a.update(&status(
            Mode::GenFont,
            Some("house"),
            Some("/synth/soundfonts/GeneralUser-GS.sf2"),
            None,
        ));
        assert_eq!(
            drain(&mut a),
            [
                (Kind::Mode, "GF".into()),
                (Kind::Style, "HOUSE".into()),
                (Kind::Name, "GENERALUSERG".into())
            ]
        );
        assert!(a.update(&status(Mode::GenFont, Some("techno"), Some("GeneralUser-GS.sf2"), None)));
        assert_eq!(drain(&mut a), [(Kind::Style, "TECHNO".into())], "same font, new style");
        assert!(a.update(&status(Mode::Playing, None, Some("/music/My Song.mp3"), None)));
        assert_eq!(texts(&mut a), ["P", "MYSONG"]);
        assert!(a.update(&status(Mode::Playing, None, Some("Groove Salad"), None)));
        assert_eq!(drain(&mut a), [(Kind::Name, "GROOVESALAD".into())], "a station");
        // The name going away is not news; coming back is.
        assert!(!a.update(&status(Mode::Playing, None, None, None)));
        assert!(a.update(&status(Mode::Playing, None, Some("Groove Salad"), None)));
        assert_eq!(texts(&mut a), ["GROOVESALAD"]);
    }

    // REQ: UI-13
    #[test]
    fn menu_items_only_at_level_all() {
        let mut a = Announcer::new(Level::Changes);
        a.update(&status(Mode::Idle, None, None, None));
        drain(&mut a);
        assert!(!a.update(&status(Mode::Idle, None, None, Some("Source"))));
        assert!(!a.has_pending());
        a.set_level(Level::All);
        assert!(a.update(&status(Mode::Idle, None, None, Some("Play"))));
        assert_eq!(drain(&mut a), [(Kind::MenuItem, "PLAY".into())]);
        assert!(
            !a.update(&status(Mode::Idle, None, None, Some("Play"))),
            "the same line"
        );
        assert!(a.update(&status(Mode::Idle, None, None, Some("My Song.mp3"))));
        assert_eq!(texts(&mut a), ["MYSONG"], "a file list's entry");
        assert!(a.update(&status(Mode::Idle, None, None, Some("Settings"))));
        assert_eq!(texts(&mut a), ["SETTINGS"]);
        // Closing and opening the menu says the line again.
        assert!(!a.update(&status(Mode::Idle, None, None, None)));
        assert!(a.update(&status(Mode::Idle, None, None, Some("Settings"))));
        assert_eq!(texts(&mut a), ["SETTINGS"]);
    }

    // REQ: UI-13
    #[test]
    fn levels_filter_what_is_sent() {
        let busy = status(Mode::GenEngines, Some("acid"), None, Some("Energy"));
        let mut off = Announcer::new(Level::Off);
        assert!(!off.update(&busy));
        assert!(!off.error(ErrorWord::NoSd));
        assert!(off.pop().is_none());

        let mut errors = Announcer::new(Level::Errors);
        assert!(!errors.update(&busy));
        assert!(errors.error(ErrorWord::NoFont));
        assert_eq!(drain(&mut errors), [(Kind::Error, "ERR NOFONT".into())]);
        // Several at once are all sent, in order, each once.
        errors.error(ErrorWord::Crash);
        errors.error(ErrorWord::NoSd);
        errors.error(ErrorWord::Crash);
        assert_eq!(texts(&mut errors), ["ERR NOSD", "ERR CRASH"]);

        let mut all = Announcer::new(Level::All);
        assert!(all.update(&busy));
        assert!(all.error(ErrorWord::Crash));
        assert_eq!(
            texts(&mut all),
            ["ERR CRASH", "GE", "ACID", "ENERGY"],
            "error first, menu last"
        );

        // Lowering the level drops what it no longer allows.
        let mut a = Announcer::new(Level::All);
        a.update(&busy);
        a.error(ErrorWord::Wifi);
        a.set_level(Level::Errors);
        assert_eq!(texts(&mut a), ["ERR WIFI"]);
    }

    // REQ: UI-13
    #[test]
    fn repeat_says_mode_style_and_name_at_any_level() {
        for level in Level::ALL {
            let mut a = Announcer::new(level);
            a.update(&status(Mode::GenSid, Some("chiptune"), None, None));
            drain(&mut a);
            assert!(a.repeat());
            assert_eq!(texts(&mut a), ["GS", "CHIPTUNE"], "{level:?}");
            a.update(&status(Mode::LiveFont, None, Some("Arachno.sf2"), None));
            drain(&mut a);
            a.repeat();
            assert_eq!(texts(&mut a), ["LF", "ARACHNO"], "{level:?}");
        }
    }

    /// Ticks `ind` at each wake-up from `from` until `to` and returns the light's edges as (on, ms held).
    fn run(ind: &mut Indicator, from: u32, to: u32) -> Vec<(bool, u32)> {
        let mut out: Vec<(bool, u32)> = Vec::new();
        let mut now = from;
        let mut last = (false, from);
        while now < to {
            let o = ind.tick(now, false);
            assert!((1..=POLL_MS).contains(&o.wake_in_ms));
            if o.on != last.0 {
                if now > last.1 {
                    out.push((last.0, now - last.1));
                }
                last = (o.on, now);
            }
            now += o.wake_in_ms;
        }
        out.push((last.0, to - last.1));
        out
    }

    // REQ: UI-13
    #[test]
    fn the_indicator_sends_the_timeline_edge_by_edge() {
        let wpm = 25;
        let mut ind = Indicator::new(Level::Changes, wpm);
        assert!(ind.announcer.update(&status(Mode::GenEngines, None, None, None)));
        let o = ind.tick(1000, true);
        assert!(o.on, "starts with the first dah of G at once");
        assert_eq!(o.colour, Colour::White);
        assert_eq!(
            o.wake_in_ms,
            Timing::new(wpm).dah_ms().min(POLL_MS),
            "wakes at the next edge or the next status look, not later"
        );
        let o = ind.tick(1000 + POLL_MS, false);
        assert!(o.on);
        assert_eq!(
            o.wake_in_ms,
            Timing::new(wpm).dah_ms() - POLL_MS,
            "then exactly at the edge"
        );
        let edges = run(&mut ind, 1000, 3000);
        let want: Vec<(bool, u32)> = timeline("GE", wpm).map(|e| (e.on, e.ms)).collect();
        assert_eq!(edges.get(..want.len()), Some(&want[..]));
        let rest = edges.get(want.len()..).unwrap_or(&[]);
        assert!(
            rest.iter().all(|&(on, _)| !on),
            "dark after it (no heartbeat within 2 s): {rest:?}"
        );
    }

    // REQ: UI-13
    #[test]
    fn queued_messages_follow_after_a_word_gap() {
        let wpm = 20;
        let t = Timing::new(wpm);
        let mut ind = Indicator::new(Level::Changes, wpm);
        ind.announcer.update(&status(Mode::Drums, None, None, None));
        ind.tick(0, true);
        drain(&mut ind.announcer);
        assert!(
            ind.announcer
                .update(&status(Mode::GenEngines, Some("house"), None, None))
        );
        ind.tick(0, true);
        let edges = run(&mut ind, 0, 10_000);
        let ge: Vec<(bool, u32)> = timeline("GE", wpm).map(|e| (e.on, e.ms)).collect();
        assert_eq!(edges.get(..ge.len()), Some(&ge[..]), "the new mode replaced D at once");
        let gap = edges.get(ge.len()).copied();
        assert_eq!(gap, Some((false, t.word_gap_ms)), "a word gap between messages");
        let house: Vec<(bool, u32)> = timeline("HOUSE", wpm).map(|e| (e.on, e.ms)).collect();
        let from = ge.len() + 1;
        assert_eq!(edges.get(from..from + house.len()), Some(&house[..]));
    }

    // REQ: UI-13
    #[test]
    fn a_fresh_message_in_the_gap_gets_its_own_gap_after_it() {
        let wpm = 20;
        let t = Timing::new(wpm);
        let mut ind = Indicator::new(Level::Changes, wpm);
        ind.announcer
            .update(&status(Mode::GenEngines, Some("house"), None, None));
        ind.tick(0, true);
        let ge: u32 = timeline("GE", wpm).map(|e| e.ms).sum();
        run(&mut ind, 0, ge + 10);
        assert!(ind.announcer.error(ErrorWord::NoSd), "in the gap before HOUSE");
        ind.tick(ge + 10, true);
        let edges = run(&mut ind, ge + 10, 20_000);
        let err: Vec<(bool, u32)> = timeline("ERR NOSD", wpm).map(|e| (e.on, e.ms)).collect();
        assert_eq!(edges.get(..err.len()), Some(&err[..]));
        assert_eq!(
            edges.get(err.len()).copied(),
            Some((false, t.word_gap_ms)),
            "a whole gap before HOUSE"
        );
        let house: Vec<(bool, u32)> = timeline("HOUSE", wpm).map(|e| (e.on, e.ms)).collect();
        let from = err.len() + 1;
        assert_eq!(edges.get(from..from + house.len()), Some(&house[..]));
    }

    // REQ: UI-12, UI-13
    #[test]
    fn the_slow_repeat_says_the_status_at_the_slowest_speed_then_the_set_one_returns() {
        let wpm = 20;
        let mut ind = Indicator::new(Level::Changes, wpm);
        ind.announcer
            .update(&status(Mode::GenEngines, Some("house"), None, None));
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        // The slow repeat: both messages at SLOW_WPM, a slow word gap between them.
        assert!(ind.repeat_slowly());
        ind.tick(end + 10, true);
        assert_eq!(ind.wpm(), wpm, "the speed set is unchanged");
        let edges = run(&mut ind, end + 10, end + 60_000);
        let slow: Vec<(bool, u32)> = timeline("GE", SLOW_WPM)
            .map(|e| (e.on, e.ms))
            .chain([(false, Timing::new(SLOW_WPM).word_gap_ms)])
            .chain(timeline("HOUSE", SLOW_WPM).map(|e| (e.on, e.ms)))
            .collect();
        assert_eq!(edges.get(..slow.len()), Some(&slow[..]));
        assert_ne!(timeline("GE", SLOW_WPM).next(), timeline("GE", wpm).next(), "slower");
        // A speed change while it is on air waits for it; then a plain repeat has the set speed again.
        assert!(ind.repeat_slowly());
        ind.tick(100_000, true);
        ind.set_wpm(25);
        let edges = run(&mut ind, 100_000, 160_000);
        assert_eq!(edges.get(..slow.len()), Some(&slow[..]), "still slow after set_wpm");
        let end = ends(&mut ind, 160_000);
        assert!(ind.announcer.repeat());
        ind.tick(end + 10, true);
        let edges = run(&mut ind, end + 10, end + 20_000);
        let fast: Vec<(bool, u32)> = timeline("GE", 25).map(|e| (e.on, e.ms)).collect();
        assert_eq!(edges.get(..fast.len()), Some(&fast[..]));
        assert_eq!(ind.wpm(), 25);
    }

    // REQ: UI-13
    #[test]
    fn a_new_announcement_cuts_the_one_on_air() {
        let mut ind = Indicator::new(Level::All, 12);
        ind.announcer
            .update(&status(Mode::Playing, None, Some("averylongfilename.mid"), None));
        ind.tick(0, true);
        drain(&mut ind.announcer);
        ind.tick(300, false);
        assert!(ind.announcer.error(ErrorWord::NoSd));
        let o = ind.tick(310, true);
        assert!(o.on);
        assert_eq!(o.colour, Colour::Red, "the error is on air now");
    }

    /// Ticks `ind` at each wake-up from `from` until `to`; each message that starts, as (ms, text).
    fn sent(ind: &mut Indicator, from: u32, to: u32) -> Vec<(u32, std::string::String)> {
        let mut out = Vec::new();
        let mut now = from;
        let mut was: Option<std::string::String> = None;
        while now < to {
            let o = ind.tick(now, false);
            let on_air = ind
                .sender
                .message()
                .filter(|_| ind.sender.is_busy())
                .map(|m| m.text.as_str().into());
            if on_air.is_some() && on_air != was {
                out.push((now, on_air.clone().unwrap_or_default()));
            }
            was = on_air;
            now = (now + o.wake_in_ms).min(to);
        }
        out
    }

    /// When the last message of `ind` ended (it is idle afterwards): the time after `from` it stopped being busy.
    fn ends(ind: &mut Indicator, from: u32) -> u32 {
        let mut now = from;
        loop {
            let busy = |ind: &Indicator| ind.sender.is_busy() || ind.announcer.has_pending() || ind.gap_until.is_some();
            if !busy(ind) {
                return now;
            }
            let wake = ind.tick(now, false).wake_in_ms;
            if !busy(ind) {
                return now;
            }
            now += wake;
        }
    }

    fn texts_of(s: &[(u32, std::string::String)]) -> Vec<&str> {
        s.iter().map(|(_, t)| t.as_str()).collect()
    }

    // REQ: UI-13
    #[test]
    fn the_status_is_sent_again_after_the_repeat_interval() {
        let mut ind = Indicator::new(Level::Changes, 25);
        assert_eq!(ind.repeat_s(), REPEAT_S_DEFAULT);
        // One idle minute (owner; it was 2).
        assert_eq!(REPEAT_S_DEFAULT, 60, "1 minute (owner)");
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::GenEngines, Some("house"), None, None));
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        let quiet = sent(&mut ind, end, end + 19_900);
        assert!(quiet.is_empty(), "nothing before the interval: {quiet:?}");
        let again = sent(&mut ind, end + 19_900, end + 30_000);
        assert_eq!(texts_of(&again), ["GE", "HOUSE"]);
        let at = again.first().map_or(0, |a| a.0);
        assert!(
            (end + 20_000..=end + 20_000 + POLL_MS).contains(&at),
            "20 s after the last message ended: {} ms",
            at - end
        );
        // And again 20 s after that one ended, every time.
        let end2 = ind.idle_since; // the repeat's end
        assert!(end2 > at);
        let next = sent(&mut ind, end + 30_000, end2 + 30_000);
        assert_eq!(texts_of(&next), ["GE", "HOUSE"]);
        assert!(next.first().is_some_and(|a| a.0 >= end2 + 20_000));
        // The default: 1 minute (owner; was 2); 0: never.
        let mut ind = Indicator::new(Level::All, 25);
        ind.announcer.update(&status(Mode::Idle, None, None, None));
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        assert!(sent(&mut ind, end, end + 59_900).is_empty());
        assert_eq!(texts_of(&sent(&mut ind, end + 59_900, end + 61_000)), ["I"]);
        ind.set_repeat_s(0);
        let end = ends(&mut ind, end + 61_000);
        assert!(sent(&mut ind, end, end + 600_000).is_empty(), "0 is never");
    }

    // REQ: UI-13
    #[test]
    fn a_new_message_restarts_the_repeat_interval() {
        let mut ind = Indicator::new(Level::Changes, 25);
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::GenEngines, Some("house"), None, None));
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        sent(&mut ind, end, end + 10_000);
        ind.announcer
            .update(&status(Mode::GenEngines, Some("techno"), None, None));
        ind.tick(end + 10_000, true);
        let end2 = ends(&mut ind, end + 10_000);
        let s = sent(&mut ind, end2, end2 + 19_900);
        assert!(s.is_empty(), "the change restarted the interval: {s:?}");
        assert_eq!(
            texts_of(&sent(&mut ind, end2 + 19_900, end2 + 30_000)),
            ["GE", "TECHNO"]
        );
        // The announce gesture counts as a message too.
        let end3 = ends(&mut ind, end2 + 30_000);
        assert!(sent(&mut ind, end3, end3 + 10_000).is_empty());
        ind.announcer.repeat();
        ind.tick(end3 + 10_000, true);
        let end4 = ends(&mut ind, end3 + 10_000);
        assert!(sent(&mut ind, end4, end4 + 19_900).is_empty());
    }

    // REQ: UI-13
    #[test]
    fn errors_in_force_are_repeated_and_the_level_decides_the_rest() {
        // `changes`: errors in force first, then the status.
        let mut ind = Indicator::new(Level::Changes, 25);
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::Playing, None, Some("song.mid"), None));
        ind.announcer.error(ErrorWord::NoFont);
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        assert_eq!(
            texts_of(&sent(&mut ind, end, end + 30_000)),
            ["ERR NOFONT", "P", "SONG"]
        );
        // `errors`: only the errors in force, and none once cleared.
        let mut ind = Indicator::new(Level::Errors, 25);
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::Playing, None, Some("song.mid"), None));
        ind.announcer.error(ErrorWord::Crash);
        ind.announcer.error(ErrorWord::Wifi);
        ind.tick(0, true);
        let end = ends(&mut ind, 0);
        assert_eq!(texts_of(&sent(&mut ind, end, end + 30_000)), ["ERR WIFI", "ERR CRASH"]);
        ind.announcer.clear_error(ErrorWord::Crash);
        let end = ends(&mut ind, end + 30_000);
        assert_eq!(texts_of(&sent(&mut ind, end, end + 30_000)), ["ERR WIFI"]);
        ind.announcer.clear_error(ErrorWord::Wifi);
        assert_eq!(ind.announcer.errors_in_force(), 0);
        let end = ends(&mut ind, end + 30_000);
        assert!(sent(&mut ind, end, end + 100_000).is_empty(), "nothing in force");
        // `errors` with no error: never anything; `off`: never, even with an error.
        let mut ind = Indicator::new(Level::Errors, 25);
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::Playing, None, Some("song.mid"), None));
        assert!(sent(&mut ind, 0, 100_000).is_empty());
        let mut ind = Indicator::new(Level::Off, 25);
        ind.set_repeat_s(20);
        ind.announcer
            .update(&status(Mode::Playing, None, Some("song.mid"), None));
        ind.announcer.error(ErrorWord::Sd);
        assert!(sent(&mut ind, 0, 100_000).is_empty());
    }

    // REQ: UI-13
    #[test]
    fn the_heartbeat_keeps_its_beat_when_there_is_nothing_to_repeat() {
        let mut ind = Indicator::new(Level::Errors, 25);
        ind.set_repeat_s(20);
        let edges = run(&mut ind, 0, 60_000);
        let blips = edges.iter().filter(|e| e.0).count();
        assert_eq!(blips, 29, "one every 2 s from 2 s to 58 s: {edges:?}");
    }

    // REQ: UI-13
    #[test]
    fn idle_heartbeat_is_a_short_blip_every_two_seconds() {
        let mut ind = Indicator::new(Level::Changes, 12);
        let edges = run(&mut ind, 0, 10_000);
        let blips: Vec<_> = edges.iter().filter(|e| e.0).collect();
        assert_eq!(blips.len(), 4, "at 2, 4, 6 and 8 s: {edges:?}");
        assert!(blips.iter().all(|&&(_, ms)| ms == HEARTBEAT_ON_MS));
        assert!(
            HEARTBEAT_ON_MS < Timing::new(crate::ui::morse::WPM_MAX).dit_ms,
            "shorter than any dit"
        );
        assert_eq!(edges.first(), Some(&(false, HEARTBEAT_EVERY_MS)));
        // No blip while sending, nor for 2 s after.
        ind.announcer.update(&status(Mode::Idle, None, None, None));
        ind.tick(10_000, true);
        let len: u32 = timeline("I", 12).map(|e| e.ms).sum();
        let edges = run(&mut ind, 10_000, 10_000 + len + HEARTBEAT_EVERY_MS - 1);
        let on: Vec<u32> = edges.iter().filter(|e| e.0).map(|e| e.1).collect();
        assert_eq!(on, [Timing::new(12).dit_ms; 2], "just the I's two dits: {edges:?}");
    }
}

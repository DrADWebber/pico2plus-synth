// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keys from a USB boot-protocol keyboard (SPEC §14.3): HID usages → `Key` (US layout), and the presses (with
//! auto-repeat) out of successive boot reports. Usage numbers as in fruitjam-emu's `hid.rs`.

/// A key the menu understands. `Char` is printable ASCII (letters, digits, space and a few symbols).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
    Tab,
    /// F1–F11 (1..=11): the grid editor's live row keys (SPEC §16.9). F12 has its own variant (it opens the menu).
    F(u8),
    F12,
    Char(u8),
}

impl Key {
    /// The function key's number, 1..=12 (F12 too), else `None`.
    pub fn function(self) -> Option<u8> {
        match self {
            Key::F(n @ 1..=11) => Some(n),
            Key::F12 => Some(12),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
}

impl Mods {
    /// From a boot report's modifier byte (bit 0/4 = left/right Ctrl, bit 1/5 = left/right Shift).
    pub fn from_byte(modifiers: u8) -> Self {
        Mods {
            shift: modifiers & 0x22 != 0,
            ctrl: modifiers & 0x11 != 0,
        }
    }
}

pub const A: u8 = 0x04;
pub const Z: u8 = 0x1D;
pub const DIGIT_1: u8 = 0x1E;
pub const DIGIT_0: u8 = 0x27;
pub const ENTER: u8 = 0x28;
pub const ESCAPE: u8 = 0x29;
pub const BACKSPACE: u8 = 0x2A;
pub const TAB: u8 = 0x2B;
pub const SPACE: u8 = 0x2C;
pub const MINUS: u8 = 0x2D;
pub const EQUAL: u8 = 0x2E;
pub const BRACKET_L: u8 = 0x2F;
pub const BRACKET_R: u8 = 0x30;
pub const BACKSLASH: u8 = 0x31;
pub const SEMICOLON: u8 = 0x33;
pub const QUOTE: u8 = 0x34;
pub const GRAVE: u8 = 0x35;
pub const COMMA: u8 = 0x36;
pub const PERIOD: u8 = 0x37;
pub const SLASH: u8 = 0x38;
pub const F1: u8 = 0x3A;
pub const F11: u8 = 0x44;
pub const F12: u8 = 0x45;
pub const HOME: u8 = 0x4A;
pub const PAGE_UP: u8 = 0x4B;
pub const DELETE: u8 = 0x4C;
pub const END: u8 = 0x4D;
pub const PAGE_DOWN: u8 = 0x4E;
pub const RIGHT: u8 = 0x4F;
pub const LEFT: u8 = 0x50;
pub const DOWN: u8 = 0x51;
pub const UP: u8 = 0x52;
pub const KP_ENTER: u8 = 0x58;
/// "Too many keys" (phantom / rollover report).
pub const ROLLOVER: u8 = 0x01;

/// A HID usage as a key, US layout. Shift gives capitals and the shifted symbols (`!@#$%^&*()`, `_ + { } | : " ~ < > ?`).
/// Delete counts as Backspace (the grid editor's "delete", SPEC §16.9).
pub fn from_usage(usage: u8, mods: Mods) -> Option<Key> {
    const DIGITS: &[u8; 10] = b"1234567890";
    const SHIFTED: &[u8; 10] = b"!@#$%^&*()";
    let ch = |plain: u8, shifted: u8| Some(Key::Char(if mods.shift { shifted } else { plain }));
    match usage {
        A..=Z => {
            let c = b'a' + (usage - A);
            ch(c, c.to_ascii_uppercase())
        }
        DIGIT_1..=DIGIT_0 => {
            let i = usize::from(usage - DIGIT_1);
            ch(*DIGITS.get(i)?, *SHIFTED.get(i)?)
        }
        SPACE => Some(Key::Char(b' ')),
        MINUS => ch(b'-', b'_'),
        EQUAL => ch(b'=', b'+'),
        BRACKET_L => ch(b'[', b'{'),
        BRACKET_R => ch(b']', b'}'),
        BACKSLASH => ch(b'\\', b'|'),
        SEMICOLON => ch(b';', b':'),
        QUOTE => ch(b'\'', b'"'),
        GRAVE => ch(b'`', b'~'),
        COMMA => ch(b',', b'<'),
        PERIOD => ch(b'.', b'>'),
        SLASH => ch(b'/', b'?'),
        ENTER | KP_ENTER => Some(Key::Enter),
        ESCAPE => Some(Key::Escape),
        BACKSPACE | DELETE => Some(Key::Backspace),
        TAB => Some(Key::Tab),
        F1..=F11 => Some(Key::F(usage - F1 + 1)),
        F12 => Some(Key::F12),
        HOME => Some(Key::Home),
        PAGE_UP => Some(Key::PageUp),
        END => Some(Key::End),
        PAGE_DOWN => Some(Key::PageDown),
        RIGHT => Some(Key::Right),
        LEFT => Some(Key::Left),
        DOWN => Some(Key::Down),
        UP => Some(Key::Up),
        _ => None,
    }
}

/// Auto-repeat starts this long after a key goes down...
pub const REPEAT_DELAY_MS: u32 = 500;
/// ...and then repeats this often.
pub const REPEAT_EVERY_MS: u32 = 33;

/// Turns successive boot reports into key presses: new keys once, the last held key repeated.
pub struct Repeat {
    /// The usages of the last report that counted (0 = none).
    last: [u8; 6],
    /// The usage that repeats (the last one newly pressed; 0 = none).
    held: u8,
    /// When it repeats next.
    next_ms: u32,
}

impl Default for Repeat {
    fn default() -> Self {
        Self::new()
    }
}

impl Repeat {
    pub const fn new() -> Self {
        Repeat {
            last: [0; 6],
            held: 0,
            next_ms: 0,
        }
    }

    /// A new boot report (or the same one again) at `now_ms`: the keys newly pressed, and auto-repeat of the last
    /// held key after 500 ms, then every 33 ms (at most one repeat per call). At most 6 presses out per call.
    /// A rollover report (usage 0x01) is ignored except for repeat.
    pub fn update(&mut self, modifiers: u8, usages: &[u8], now_ms: u32, out: &mut heapless::Vec<(Key, Mods), 6>) {
        let mods = Mods::from_byte(modifiers);
        if !usages.contains(&ROLLOVER) {
            let mut now = [0u8; 6];
            for (n, &u) in now.iter_mut().zip(usages.iter().filter(|&&u| u > 3)) {
                *n = u;
            }
            for &u in now.iter().filter(|&&u| u != 0) {
                if self.last.contains(&u) {
                    continue;
                }
                if let Some(k) = from_usage(u, mods) {
                    let _ = out.push((k, mods));
                    // Only moving keys repeat: a held Space, Enter or F12 acting again would toggle what it did.
                    self.held = if repeats(u) { u } else { 0 };
                    self.next_ms = now_ms.wrapping_add(REPEAT_DELAY_MS);
                }
            }
            if !now.contains(&self.held) {
                self.held = 0;
            }
            self.last = now;
        }
        // Signed difference: due once `now_ms` has reached `next_ms`, across the u32 wrap.
        if self.held != 0 && now_ms.wrapping_sub(self.next_ms).cast_signed() >= 0 {
            if let Some(k) = from_usage(self.held, mods) {
                let _ = out.push((k, mods));
            }
            self.next_ms = self.next_ms.wrapping_add(REPEAT_EVERY_MS);
            // Called late (a gap in the reports): don't burst to catch up.
            if now_ms.wrapping_sub(self.next_ms).cast_signed() >= 0 {
                self.next_ms = now_ms.wrapping_add(REPEAT_EVERY_MS);
            }
        }
    }
}

/// A keyboard polled this long with no reply at all (and at least [`SILENT_POLLS`] polls unanswered) has gone
/// silent: the hub suspended its port. Seen on the board: a flash write (Ctrl+S in the drum grid
/// editor) keeps core 0's interrupts off for ~45 ms per sector, the bus's keep-alive stops for more than 3 ms, and
/// the keyboard never answered again, though it was still polled.
pub const SILENT_MS: u32 = 500;
/// See [`SILENT_MS`].
pub const SILENT_POLLS: u32 = 10;

/// Tells a silent keyboard (a suspended port: worth a reset) from a quiet one (it answers each poll with a NAK
/// while no key changes). Fed the USB host's reply counters: `answers` counts every reply (data, ACK, NAK, STALL),
/// `unanswered` every poll that got none. Only polls that go unanswered count against it, so a keyboard that isn't
/// polled the way the counters see (one that needs no PRE, say) is never taken for silent.
#[derive(Clone, Copy, Debug)]
pub struct Silence {
    answers: u32,
    unanswered: u32,
    /// When the last answer was seen.
    since_ms: u32,
}

impl Silence {
    /// Starts watching at `now_ms` with the counters as they are.
    pub const fn new(answers: u32, unanswered: u32, now_ms: u32) -> Self {
        Silence {
            answers,
            unanswered,
            since_ms: now_ms,
        }
    }

    /// A flash session has just ended (`unanswered`: the counter, at `now_ms`). Its erases held the bus's keep-alive
    /// long enough for a hub to suspend its ports (board: every `multi save`), so a keyboard that then
    /// answers none of the next [`SILENT_POLLS`] polls is silent without waiting [`SILENT_MS`] more; one that answers
    /// any poll is watched as before.
    pub fn flash_ended(&mut self, unanswered: u32, now_ms: u32) {
        self.unanswered = unanswered;
        self.since_ms = now_ms.wrapping_sub(SILENT_MS);
    }

    /// The counters at `now_ms`: true once nothing has answered for [`SILENT_MS`] while at least [`SILENT_POLLS`]
    /// polls went unanswered. Counters that changed any other way (cleared by `keys stats clear`) start the watch
    /// again.
    pub fn check(&mut self, answers: u32, unanswered: u32, now_ms: u32) -> bool {
        if answers != self.answers || unanswered < self.unanswered {
            *self = Silence::new(answers, unanswered, now_ms);
            return false;
        }
        now_ms.wrapping_sub(self.since_ms) >= SILENT_MS && unanswered - self.unanswered >= SILENT_POLLS
    }
}

/// A keyboard whose interrupt endpoint has had no good transaction (a NAK, or DATA taken: not a repeat, not a
/// garbled reply) for this long of watched time is stuck, however it fails: replies that are all garbled, the same
/// report repeated for ever (our ACK lost), or no polls at all. [`Silence`] sees only polls that get no reply. Seen
/// on the board: the keyboard dead in the drum grid editor, nothing on the console, back on a replug.
pub const STUCK_MS: u32 = 2_000;
/// Each reset of a keyboard that hasn't worked since doubles the next wait, up to this (so a keyboard that never
/// answers is reset about once a minute, not for ever every two seconds).
pub const STUCK_MS_MOST: u32 = 64_000;
/// At most this much time counts per [`Stuck::check`]: a check that comes late (core 0's thread mode blocked by a
/// flash write or the composer, which also stops the polls) adds no more than this.
pub const STUCK_STEP_MS: u32 = 200;

/// The keyboard watchdog ([`STUCK_MS`]). Fed `good`, a counter of the endpoint's good transactions (NAKs plus DATA
/// taken), at every check (every 100 ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stuck {
    good: u32,
    quiet_ms: u32,
    last_ms: u32,
}

impl Stuck {
    /// Starts watching at `now_ms` with the counter as it is.
    pub const fn new(good: u32, now_ms: u32) -> Self {
        Stuck {
            good,
            quiet_ms: 0,
            last_ms: now_ms,
        }
    }

    /// True once `good` hasn't moved for `limit_ms` of watched time (each check adds at most [`STUCK_STEP_MS`]). A
    /// counter that changed any way (also cleared by `keys stats clear`) starts the watch again.
    pub fn check(&mut self, good: u32, now_ms: u32, limit_ms: u32) -> bool {
        let step = now_ms.wrapping_sub(self.last_ms).min(STUCK_STEP_MS);
        self.last_ms = now_ms;
        if good != self.good {
            self.good = good;
            self.quiet_ms = 0;
            return false;
        }
        self.quiet_ms = self.quiet_ms.saturating_add(step);
        self.quiet_ms >= limit_ms
    }
}

/// Backs off the keyboard's resets: every reset (stuck, silent, or a port given up after failed enumerations) that
/// isn't followed by a working keyboard (a report taken) doubles the wait before the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revive {
    resets: u8,
}

impl Revive {
    pub const fn new() -> Self {
        Revive { resets: 0 }
    }

    /// A reset (or a given-up port) that hasn't been followed by a working keyboard yet.
    pub fn reset(&mut self) {
        self.resets = self.resets.saturating_add(1);
    }

    /// The keyboard works (a report was taken): the next trouble is acted on at once again.
    pub fn worked(&mut self) {
        self.resets = 0;
    }

    /// Resets since the keyboard last worked.
    pub fn resets(&self) -> u8 {
        self.resets
    }

    /// How long a keyboard must be stuck before it is reset: [`STUCK_MS`], doubled per reset, at most
    /// [`STUCK_MS_MOST`].
    pub fn stuck_ms(&self) -> u32 {
        (STUCK_MS << u32::from(self.resets.min(5))).min(STUCK_MS_MOST)
    }

    /// Whether [`Silence`]'s quick verdict (500 ms of no reply) may reset the keyboard: only while it hasn't been reset
    /// in vain. After that only [`Revive::stuck_ms`] counts, so a keyboard that never answers isn't reset every
    /// second.
    pub fn quick(&self) -> bool {
        self.resets == 0
    }

    /// How long to wait before trying a port again whose keyboard couldn't be set up: 1 s, doubled per reset, at most
    /// [`STUCK_MS_MOST`].
    pub fn retry_ms(&self) -> u32 {
        (1_000u32 << u32::from(self.resets.min(6))).min(STUCK_MS_MOST)
    }
}

/// The keys that auto-repeat: moving through lists and values.
fn repeats(usage: u8) -> bool {
    matches!(usage, UP | DOWN | LEFT | RIGHT | PAGE_UP | PAGE_DOWN | BACKSPACE)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Out = heapless::Vec<(Key, Mods), 6>;

    const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
    };

    // REQ: UI-8
    #[test]
    fn only_moving_keys_repeat() {
        for usage in [SPACE, ENTER, ESCAPE, A, F12] {
            let mut r = Repeat::new();
            let mut out = heapless::Vec::new();
            r.update(0, &[usage], 0, &mut out);
            assert_eq!(out.len(), 1, "usage {usage:#x}: one press");
            out.clear();
            for t in (100..3000).step_by(10) {
                r.update(0, &[usage], t, &mut out);
            }
            assert!(out.is_empty(), "usage {usage:#x} held 3 s must not repeat: {out:?}");
        }
        for usage in [UP, DOWN, LEFT, RIGHT, PAGE_UP, PAGE_DOWN, BACKSPACE] {
            let mut r = Repeat::new();
            let mut out = heapless::Vec::new();
            r.update(0, &[usage], 0, &mut out);
            out.clear();
            r.update(0, &[usage], 600, &mut out);
            assert_eq!(out.len(), 1, "usage {usage:#x} repeats");
        }
    }

    // REQ: UI-8
    #[test]
    fn usages_map_to_keys_with_shift() {
        assert_eq!(from_usage(A, NONE), Some(Key::Char(b'a')));
        assert_eq!(from_usage(A, SHIFT), Some(Key::Char(b'A')));
        assert_eq!(from_usage(Z, NONE), Some(Key::Char(b'z')));
        assert_eq!(from_usage(DIGIT_1, NONE), Some(Key::Char(b'1')));
        assert_eq!(from_usage(DIGIT_0, NONE), Some(Key::Char(b'0')));
        assert_eq!(from_usage(DIGIT_1, SHIFT), Some(Key::Char(b'!')));
        assert_eq!(from_usage(SPACE, SHIFT), Some(Key::Char(b' ')));
        assert_eq!(from_usage(MINUS, NONE), Some(Key::Char(b'-')));
        assert_eq!(from_usage(PERIOD, NONE), Some(Key::Char(b'.')));
        assert_eq!(from_usage(SLASH, SHIFT), Some(Key::Char(b'?')));
        assert_eq!(from_usage(F12, NONE), Some(Key::F12));
        assert_eq!(from_usage(UP, SHIFT), Some(Key::Up));
        assert_eq!(from_usage(KP_ENTER, NONE), Some(Key::Enter));
        assert_eq!(from_usage(0x00, NONE), None);
        assert_eq!(from_usage(0x39, NONE), None); // Caps Lock
        assert_eq!(from_usage(0x46, NONE), None); // Print Screen
        assert_eq!(Mods::from_byte(0x20), SHIFT);
        assert!(Mods::from_byte(0x10).ctrl);
    }

    // REQ: UI-8, DRM-5
    #[test]
    fn brackets_braces_and_punctuation() {
        let shift = Mods {
            shift: true,
            ctrl: false,
        };
        let pairs = [
            (BRACKET_L, b'[', b'{'),
            (BRACKET_R, b']', b'}'),
            (BACKSLASH, b'\\', b'|'),
            (SEMICOLON, b';', b':'),
            (QUOTE, b'\'', b'"'),
            (GRAVE, b'`', b'~'),
        ];
        for (usage, plain, shifted) in pairs {
            assert_eq!(from_usage(usage, NONE), Some(Key::Char(plain)));
            assert_eq!(from_usage(usage, shift), Some(Key::Char(shifted)));
        }
        assert_eq!(from_usage(DELETE, NONE), Some(Key::Backspace));
    }

    // REQ: DRM-5, DRM-8
    #[test]
    fn function_keys_f1_to_f12() {
        for n in 1..=11u8 {
            let k = from_usage(F1 + n - 1, NONE);
            assert_eq!(k, Some(Key::F(n)), "F{n}");
            assert_eq!(k.and_then(Key::function), Some(n));
            // Shift doesn't change a function key (the grid's Shift+F = an accent).
            assert_eq!(from_usage(F1 + n - 1, SHIFT), Some(Key::F(n)));
        }
        assert_eq!(from_usage(F11, NONE), Some(Key::F(11)));
        assert_eq!(Key::F12.function(), Some(12));
        assert_eq!(Key::F(0).function(), None);
        assert_eq!(Key::F(12).function(), None);
        assert_eq!(Key::Char(b'a').function(), None);
        // Held, they don't repeat (a live hit each press, not a roll).
        let mut r = Repeat::new();
        let mut out = Out::new();
        r.update(0, &[F1 + 4], 0, &mut out);
        for t in (10..2000).step_by(10) {
            r.update(0, &[F1 + 4], t, &mut out);
        }
        assert_eq!(out.as_slice(), &[(Key::F(5), NONE)]);
    }

    // REQ: UI-8
    #[test]
    fn new_presses_come_out_once() {
        let mut r = Repeat::new();
        let mut out = Out::new();
        r.update(0x02, &[A, 0, 0, 0, 0, 0], 0, &mut out);
        assert_eq!(out.as_slice(), &[(Key::Char(b'A'), SHIFT)]);
        for t in [10, 20, 100, 490] {
            out.clear();
            r.update(0x02, &[A, 0, 0, 0, 0, 0], t, &mut out);
            assert!(out.is_empty(), "pressed again at {t} ms");
        }
        // A second key while the first is held: only the new one.
        out.clear();
        r.update(0, &[A, UP, 0, 0, 0, 0], 495, &mut out);
        assert_eq!(out.as_slice(), &[(Key::Up, NONE)]);
        // A rollover report changes nothing.
        out.clear();
        r.update(0, &[ROLLOVER; 6], 496, &mut out);
        r.update(0, &[A, UP, 0, 0, 0, 0], 497, &mut out);
        assert!(out.is_empty());
    }

    // REQ: UI-8
    #[test]
    fn repeat_after_500_ms_then_every_33() {
        let mut r = Repeat::new();
        let mut out = Out::new();
        let mut times = [0u32; 32];
        let mut n = 0;
        // Reports every 1 ms for a second, the key held throughout; the wrap of u32 in the middle.
        let start = u32::MAX - 700;
        for t in 0..=1000u32 {
            out.clear();
            r.update(0, &[DOWN], start.wrapping_add(t), &mut out);
            for _ in out.iter() {
                if let Some(slot) = times.get_mut(n) {
                    *slot = t;
                }
                n += 1;
            }
        }
        // 0, then 500, 533, ... 995: 1 + 16.
        assert_eq!(n, 17, "{:?}", &times[..n.min(32)]);
        assert_eq!(times[0], 0);
        assert_eq!(times[1], 500);
        assert_eq!(times[2], 533);
        assert_eq!(times[16], 995);
    }

    // REQ: UI-8
    #[test]
    fn releasing_stops_the_repeat() {
        let mut r = Repeat::new();
        let mut out = Out::new();
        r.update(0, &[DOWN], 0, &mut out);
        r.update(0, &[DOWN], 600, &mut out);
        assert_eq!(out.len(), 2);
        out.clear();
        r.update(0, &[], 610, &mut out);
        for t in (620..2000).step_by(10) {
            r.update(0, &[], t, &mut out);
        }
        assert!(out.is_empty());
        // Pressing again starts afresh (and waits 500 ms again).
        r.update(0, &[DOWN], 2000, &mut out);
        r.update(0, &[DOWN], 2400, &mut out);
        assert_eq!(out.len(), 1);
    }

    // REQ: UI-8
    #[test]
    fn six_keys_at_once() {
        let mut r = Repeat::new();
        let mut out = Out::new();
        // The last is Down, since only moving keys repeat now (`only_moving_keys_repeat`).
        let keys = [A, A + 1, A + 2, A + 3, A + 4, DOWN];
        r.update(0, &keys, 0, &mut out);
        let got: heapless::Vec<Key, 6> = out.iter().map(|&(k, _)| k).collect();
        let mut want: heapless::Vec<Key, 6> = b"abcde".iter().map(|&c| Key::Char(c)).collect();
        let _ = want.push(Key::Down);
        assert_eq!(got, want);
        // The last of them repeats, alone.
        out.clear();
        r.update(0, &keys, 500, &mut out);
        assert_eq!(out.as_slice(), &[(Key::Down, NONE)]);
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn a_keyboard_that_stops_answering_is_silent() {
        // Polled every 10 ms; it NAKs (answers) until 1000 ms, then nothing answers (its port suspended).
        let mut w = Silence::new(0, 0, 0);
        let (mut answers, mut none) = (0u32, 0u32);
        let mut silent_at = None;
        for t in (10..3000u32).step_by(10) {
            if t <= 1000 {
                answers += 1;
            } else {
                none += 1;
            }
            if w.check(answers, none, t) && silent_at.is_none() {
                silent_at = Some(t);
            }
        }
        // Silent SILENT_MS after its last answer, not before.
        assert_eq!(silent_at, Some(1000 + SILENT_MS));
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn a_quiet_keyboard_is_not_silent() {
        // NAKs with now and then a missed reply (a garbled one, retried): never silent.
        let mut w = Silence::new(0, 0, 0);
        let (mut answers, mut none) = (0u32, 0u32);
        for t in (10..10_000u32).step_by(10) {
            if t % 70 == 0 {
                none += 1;
            } else {
                answers += 1;
            }
            assert!(!w.check(answers, none, t), "silent at {t} ms");
        }
        // Not polled through the counters at all (nothing answers, nothing goes unanswered): never silent.
        let mut w = Silence::new(5, 7, 0);
        for t in (0..10_000u32).step_by(100) {
            assert!(!w.check(5, 7, t));
        }
        // A few polls unanswered over a long time (fewer than SILENT_POLLS): not silent yet.
        let mut w = Silence::new(5, 0, 0);
        assert!(!w.check(5, SILENT_POLLS - 1, 5000));
        assert!(w.check(5, SILENT_POLLS, 5000));
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn after_a_flash_session_a_few_polls_unanswered_are_enough() {
        // Polled every 10 ms, NAKing; a save from 1000 to 1200 ms (no polls; a few missed as it began), then nothing
        // answers.
        let mut w = Silence::new(0, 0, 0);
        let mut answers = 0u32;
        for t in (10..=1000u32).step_by(10) {
            answers += 1;
            assert!(!w.check(answers, 0, t));
        }
        w.flash_ended(4, 1200);
        assert!(!w.check(answers, 4, 1200));
        assert!(!w.check(answers, 4 + SILENT_POLLS - 1, 1290));
        assert!(
            w.check(answers, 4 + SILENT_POLLS, 1300),
            "silent 100 ms after the save, not 500"
        );
        // A keyboard the save didn't suspend answers again: watched as before, a late miss or ten is nothing.
        let mut w = Silence::new(0, 0, 0);
        w.flash_ended(0, 1200);
        assert!(!w.check(1, 1, 1210));
        assert!(!w.check(1, 1 + SILENT_POLLS, 1300));
        assert!(w.check(1, 1 + SILENT_POLLS, 1210 + SILENT_MS));
    }

    // REQ: UI-6
    #[test]
    fn cleared_counters_restart_the_watch() {
        let mut w = Silence::new(100, 50, 0);
        assert!(!w.check(100, 80, 400));
        // `keys stats clear`: both back to 0; a fresh watch from then, across the u32 wrap of the clock.
        assert!(!w.check(0, 0, u32::MAX - 100));
        assert!(!w.check(0, 30, u32::MAX));
        assert!(w.check(0, 30, SILENT_MS - 101));
    }

    /// Feeds `w` every 100 ms from `from` to `to` (exclusive) with `good` as given; the first time it says stuck.
    fn first_stuck(w: &mut Stuck, from: u32, to: u32, limit: u32, good: impl Fn(u32) -> u32) -> Option<u32> {
        (from..to).step_by(100).find(|&t| w.check(good(t), t, limit))
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn a_keyboard_with_no_good_transaction_is_stuck() {
        // NAKs every 8 ms until 1000 ms; then every reply garbled (or the same report repeated, our ACK lost): the
        // good count stops, though answers and polls go on (which `Silence` can't see).
        let good = |t: u32| t.min(1000) / 8;
        let mut w = Stuck::new(0, 0);
        assert_eq!(first_stuck(&mut w, 0, 10_000, STUCK_MS, good), Some(1000 + STUCK_MS));
        // No polls at all (the counter stands from the start): stuck after STUCK_MS too.
        let mut w = Stuck::new(7, 0);
        assert_eq!(first_stuck(&mut w, 100, 10_000, STUCK_MS, |_| 7), Some(STUCK_MS));
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn a_quiet_keyboard_is_not_stuck() {
        // An idle keyboard NAKs every poll; a typing one sends reports: never stuck, for a minute.
        let mut w = Stuck::new(0, 0);
        assert_eq!(first_stuck(&mut w, 100, 60_000, STUCK_MS, |t| t / 8), None);
        // A good transaction now and then (one a second, the rest garbled) keeps it alive too.
        let mut w = Stuck::new(0, 0);
        assert_eq!(first_stuck(&mut w, 100, 60_000, STUCK_MS, |t| t / 1000), None);
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn a_blocked_core_does_not_make_a_keyboard_stuck() {
        // Core 0's thread mode blocked 5 s (no polls, no checks): the first check after it counts at most
        // STUCK_STEP_MS, so a keyboard that answers again at once is not reset.
        let mut w = Stuck::new(0, 0);
        assert!(!w.check(10, 100, STUCK_MS));
        assert!(!w.check(10, 5_100, STUCK_MS), "a 5 s gap counts {STUCK_STEP_MS} ms");
        assert!(!w.check(11, 5_200, STUCK_MS));
        // Across the clock's u32 wrap, and a counter cleared (`keys stats clear`) starts again.
        let mut w = Stuck::new(3, u32::MAX - 50);
        assert!(!w.check(0, u32::MAX, STUCK_MS));
        let mut t = u32::MAX;
        let mut stuck_after = 0;
        while !w.check(0, t, STUCK_MS) {
            t = t.wrapping_add(100);
            stuck_after += 100;
        }
        assert_eq!(stuck_after, STUCK_MS);
    }

    // REQ: UI-6, DRM-5
    #[test]
    fn resets_back_off_until_the_keyboard_works() {
        let mut r = Revive::new();
        assert!(r.quick());
        assert_eq!((r.stuck_ms(), r.retry_ms()), (STUCK_MS, 1_000));
        let mut waits = [0u32; 8];
        for w in &mut waits {
            r.reset();
            *w = r.stuck_ms();
        }
        assert_eq!(waits, [4_000, 8_000, 16_000, 32_000, 64_000, 64_000, 64_000, 64_000]);
        assert!(!r.quick(), "after a reset in vain only the backed-off watchdog resets");
        assert_eq!(r.retry_ms(), STUCK_MS_MOST);
        for _ in 0..300 {
            r.reset();
        }
        assert_eq!((r.stuck_ms(), r.retry_ms()), (STUCK_MS_MOST, STUCK_MS_MOST));
        // A report taken: back to acting at once.
        r.worked();
        assert!(r.quick());
        assert_eq!((r.stuck_ms(), r.retry_ms(), r.resets()), (STUCK_MS, 1_000, 0));
        // Never endless: a keyboard that never works is reset at most every STUCK_MS_MOST once backed off, so fewer
        // than 15 times in 10 minutes.
        let (mut r, mut t, mut n) = (Revive::new(), 0u32, 0);
        while t < 600_000 {
            t += r.stuck_ms();
            r.reset();
            n += 1;
        }
        assert!(n < 15, "{n} resets in 10 minutes");
    }
}

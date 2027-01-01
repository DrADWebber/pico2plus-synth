// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Button gestures for boards without a keyboard (SPEC §15.5, UI-12, DECISIONS D-25): short, long and double
//! presses from a button's raw level, and what each means to the menu for 1, 3 and 5 buttons.
//!
//! One `Detector` per button, ticked with the raw level every `SAMPLE_MS` (any rate works; times are wrap-safe):
//! - the level counts once it has been steady for `DEBOUNCE_MS`;
//! - **short**: released before `SHORT_MAX_MS`;
//! - **long**: held `LONG_MS`, fired while still held, once however long the button stays down (the release after
//!   it does nothing: no short; the next long needs a release and a new press);
//! - **double**: two shorts with at most `DOUBLE_GAP_MS` from the first release to the second press. Only a button
//!   with a double meaning waits that long before reporting a single short; any other reports it on release;
//!
//! There is no auto-repeat: the GFX Pack's A/B long step a value once per press (owner: the repeat,
//! every 200 ms after the long, raced through the Source row because a long press was hard to time; PLAN M10.4).
//!
//! A release between `SHORT_MAX_MS` and `LONG_MS` is nothing. If the second press of a possible double is held past
//! `SHORT_MAX_MS`, the first press is reported as a short then, and the second goes on as a fresh press (it may
//! still become long).

use crate::ui::keys::Key;

/// How often the firmware samples the buttons.
pub const SAMPLE_MS: u32 = 5;
/// A level must be steady this long to count.
pub const DEBOUNCE_MS: u32 = 20;
/// A press released before this is short.
pub const SHORT_MAX_MS: u32 = 400;
/// A press held this long is long (fires while held).
pub const LONG_MS: u32 = 600;
/// The longest gap between the two presses of a double.
pub const DOUBLE_GAP_MS: u32 = 300;

/// A recognised press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gesture {
    Short,
    Long,
    Double,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Idle,
    /// Pressed since `since`; `second`: the second press of a possible double.
    Down {
        since: u32,
        second: bool,
    },
    /// Long fired; waiting for the release (nothing more until then).
    Held,
    /// One short done at `released`, waiting for a second press.
    WaitSecond {
        released: u32,
    },
}

/// The gesture state machine of one button.
#[derive(Clone, Copy, Debug)]
pub struct Detector {
    has_double: bool,
    raw: bool,
    raw_since: u32,
    stable: bool,
    phase: Phase,
}

impl Detector {
    /// A released button; `has_double`: the button has a double meaning (a single short waits `DOUBLE_GAP_MS`).
    pub const fn new(has_double: bool) -> Self {
        Detector {
            has_double,
            raw: false,
            raw_since: 0,
            stable: false,
            phase: Phase::Idle,
        }
    }

    pub fn has_double(&self) -> bool {
        self.has_double
    }

    /// The debounced level (for "while held" meanings such as the GFX Pack's E muting).
    pub fn is_pressed(&self) -> bool {
        self.stable
    }

    /// One sample of the raw level (`true` pressed) at `now_ms`.
    pub fn tick(&mut self, pressed: bool, now_ms: u32) -> Option<Gesture> {
        if pressed != self.raw {
            self.raw = pressed;
            self.raw_since = now_ms;
        }
        if self.raw != self.stable && now_ms.wrapping_sub(self.raw_since) >= DEBOUNCE_MS {
            self.stable = self.raw;
            return if self.stable {
                self.press(now_ms)
            } else {
                self.release(now_ms)
            };
        }
        self.timers(now_ms)
    }

    fn press(&mut self, now: u32) -> Option<Gesture> {
        let pending = match self.phase {
            Phase::WaitSecond { released } if now.wrapping_sub(released) <= DOUBLE_GAP_MS => {
                self.phase = Phase::Down {
                    since: now,
                    second: true,
                };
                return None;
            }
            // Only if ticked too rarely for the timer to have fired.
            Phase::WaitSecond { .. } => Some(Gesture::Short),
            _ => None,
        };
        self.phase = Phase::Down {
            since: now,
            second: false,
        };
        pending
    }

    fn release(&mut self, now: u32) -> Option<Gesture> {
        match self.phase {
            Phase::Down { since, second } if now.wrapping_sub(since) < SHORT_MAX_MS => {
                if second {
                    self.phase = Phase::Idle;
                    Some(Gesture::Double)
                } else if self.has_double {
                    self.phase = Phase::WaitSecond { released: now };
                    None
                } else {
                    self.phase = Phase::Idle;
                    Some(Gesture::Short)
                }
            }
            _ => {
                self.phase = Phase::Idle;
                None
            }
        }
    }

    fn timers(&mut self, now: u32) -> Option<Gesture> {
        match self.phase {
            Phase::Down { since, second } => {
                let held = now.wrapping_sub(since);
                if second && held >= SHORT_MAX_MS {
                    self.phase = Phase::Down { since, second: false };
                    Some(Gesture::Short)
                } else if held >= LONG_MS {
                    self.phase = Phase::Held;
                    Some(Gesture::Long)
                } else {
                    None
                }
            }
            Phase::WaitSecond { released } if now.wrapping_sub(released) > DOUBLE_GAP_MS => {
                self.phase = Phase::Idle;
                Some(Gesture::Short)
            }
            _ => None,
        }
    }
}

/// What a gesture asks of the menu (SPEC §15.5). Navigation reuses the keyboard's `Key`s, so it goes straight to
/// `Menu::key`: previous = `Up`, next = `Down`, select = `Enter`, back = `Escape`, page = `PageUp`/`PageDown`,
/// top level = `Home`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    Key(Key),
    /// One button's double: back, or at the top level announce the status again (the glue knows which).
    BackOrAnnounce,
    /// Send the status in Morse again.
    Announce,
    /// Repeat the last announcement slowly.
    RepeatSlowly,
    /// All notes off (as the Fruit Jam's button 1 long press now).
    Panic,
    /// Show the card as a USB drive (as the Fruit Jam's button 1 double now).
    UsbDrive,
    /// Stop what plays, or play it again (Space, `Menu::key`).
    StopStart,
    /// Change the Morse speed.
    MorseSpeed,
    /// The GFX Pack's A long (`-1`) / B long (`+1`): the previous / next value (`Left` / `Right`) while the menu's
    /// bar is on a row that takes Left/Right (the drum machine's Kit and Bank, Style, Energy, a setting…), else page
    /// up / down as before (PLAN M10.4). [`MenuAction::resolve`] says which.
    StepOrPage(i8),
}

/// The button sets of SPEC §15.5.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    One,
    /// The Fruit Jam: B1, B2, B3.
    Three,
    /// The GFX Pack: A, B, C, D, E.
    Five,
}

impl Layout {
    /// The layout for a board with `n` buttons.
    pub fn from_count(n: usize) -> Option<Layout> {
        match n {
            1 => Some(Layout::One),
            3 => Some(Layout::Three),
            5 => Some(Layout::Five),
            _ => None,
        }
    }

    pub fn buttons(self) -> usize {
        match self {
            Layout::One => 1,
            Layout::Three => 3,
            Layout::Five => 5,
        }
    }

    /// What `gesture` on button `button` (0-based: B1 / A is 0) means; `None`: nothing.
    pub fn action(self, button: usize, gesture: Gesture) -> Option<MenuAction> {
        use Gesture::{Double, Long, Short};
        use MenuAction as A;
        match (self, button, gesture) {
            (Layout::One, 0, Short) => Some(A::Key(Key::Down)),
            (Layout::One, 0, Long) => Some(A::Key(Key::Enter)),
            (Layout::One, 0, Double) => Some(A::BackOrAnnounce),

            (Layout::Three, 0, Short) => Some(A::Key(Key::Up)),
            (Layout::Three, 1, Short) => Some(A::Key(Key::Down)),
            (Layout::Three, 2, Short) => Some(A::Key(Key::Enter)),
            (Layout::Three, 0, Long) => Some(A::Panic),
            (Layout::Three, 1, Long) => Some(A::Key(Key::Escape)),
            (Layout::Three, 2, Long) => Some(A::Announce),
            (Layout::Three, 0, Double) => Some(A::UsbDrive),
            (Layout::Three, 2, Double) => Some(A::StopStart),

            (Layout::Five, 0, Short) => Some(A::Key(Key::Up)),
            (Layout::Five, 1, Short) => Some(A::Key(Key::Down)),
            (Layout::Five, 2, Short) => Some(A::Key(Key::Enter)),
            (Layout::Five, 3, Short) => Some(A::Key(Key::Escape)),
            (Layout::Five, 4, Short) => Some(A::Announce),
            (Layout::Five, 0, Long) => Some(A::StepOrPage(-1)),
            (Layout::Five, 1, Long) => Some(A::StepOrPage(1)),
            (Layout::Five, 2, Long) => Some(A::StopStart),
            (Layout::Five, 3, Long) => Some(A::Key(Key::Home)),
            (Layout::Five, 4, Long) => Some(A::RepeatSlowly),
            (Layout::Five, 4, Double) => Some(A::MorseSpeed),
            _ => None,
        }
    }

    /// Button `button` has a double meaning (its single short waits `DOUBLE_GAP_MS`).
    pub fn has_double(self, button: usize) -> bool {
        self.action(button, Gesture::Double).is_some()
    }

    /// A detector set up for button `button`.
    pub fn detector(self, button: usize) -> Detector {
        Detector::new(self.has_double(button))
    }
}

impl MenuAction {
    /// What [`MenuAction::BackOrAnnounce`] does now: back (`Escape`) while the menu is open, else the status again.
    pub fn back_or_announce(menu_open: bool) -> MenuAction {
        if menu_open {
            MenuAction::Key(Key::Escape)
        } else {
            MenuAction::Announce
        }
    }

    /// What a [`MenuAction::StepOrPage`] does now (`steps`: the menu is open and its bar is on a row that takes
    /// Left/Right, `Menu::steps_here`); any other action is itself. `None`: nothing.
    pub fn resolve(self, steps: bool) -> Option<MenuAction> {
        let side = |dir: i8| if dir < 0 { Key::Left } else { Key::Right };
        match self {
            MenuAction::StepOrPage(dir) if steps => Some(MenuAction::Key(side(dir))),
            MenuAction::StepOrPage(dir) if dir < 0 => Some(MenuAction::Key(Key::PageUp)),
            MenuAction::StepOrPage(_) => Some(MenuAction::Key(Key::PageDown)),
            a => Some(a),
        }
    }
}

/// The Pico Plus 2's BOOT button (GPIO45, SPEC §15.5): with the GFX Pack it does button E's jobs (announce, repeat,
/// Morse speed) without muting the Audio Pack as E does; without the GFX Pack it is the one button
/// ([`Layout::One`]). It has a double meaning either way.
pub fn boot_action(gfx: bool, gesture: Gesture) -> Option<MenuAction> {
    if gfx {
        Layout::Five.action(4, gesture)
    } else {
        Layout::One.action(0, gesture)
    }
}

/// A detector set up for the BOOT button.
pub fn boot_detector(gfx: bool) -> Detector {
    Detector::new(boot_action(gfx, Gesture::Double).is_some())
}

/// Buttons already down when the buttons are first read (a stuck button, a pin something holds low, a finger on it
/// at power-up) count as up until they have been released once, so a held button can't act by itself at start-up
/// (PLAN M10.4: the generator started at every power-up on a Pico, as button C long does). Up to 8
/// buttons; bit `i` is button `i`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct HeldAtStart(u8);

impl HeldAtStart {
    /// From the first reading of buttons `0..count` (`down(i)`: button `i` is down).
    pub fn new(count: usize, down: impl Fn(usize) -> bool) -> Self {
        let mut mask = 0u8;
        for i in 0..count.min(8) {
            if down(i) {
                mask |= 1 << i;
            }
        }
        HeldAtStart(mask)
    }

    /// The buttons that were down at the start (bit `i`), for the console.
    pub const fn mask(self) -> u8 {
        self.0
    }

    /// Button `i`'s reading as the detector should see it: up while it is still held since the start.
    pub fn filter(&mut self, i: usize, pressed: bool) -> bool {
        let bit = 1u8.checked_shl(i as u32).unwrap_or(0);
        if self.0 & bit != 0 {
            if pressed {
                return false;
            }
            self.0 &= !bit;
        }
        pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    // REQ: UI-12
    #[test]
    fn a_button_held_at_start_does_nothing_until_released() {
        // Button C (2) held from power-up for 2 s: without the guard that is C long, the generator's start.
        let mut guard = HeldAtStart::new(5, |i| i == 2);
        assert_eq!(guard.mask(), 0b100);
        let mut d = Layout::Five.detector(2);
        let mut seen = Vec::new();
        let mut t = 0_u32;
        for (down, ms) in [(true, 2000_u32), (false, 200), (true, 1000), (false, 100)] {
            for _ in 0..ms / SAMPLE_MS {
                if let Some(g) = d.tick(guard.filter(2, down), t) {
                    seen.push((g, t));
                }
                t += SAMPLE_MS;
            }
        }
        // Only the second press, held 1 s after the release: one long.
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(seen[0].0, Gesture::Long);
        assert!(seen[0].1 >= 2200, "{seen:?}");
        assert_eq!(guard.mask(), 0, "released once: no longer held");
        // Buttons up at the start pass straight through, and out-of-range numbers are harmless.
        let mut g = HeldAtStart::new(20, |_| false);
        assert!(g.filter(0, true) && g.filter(7, true) && g.filter(30, true) && !g.filter(1, false));
    }

    /// Runs `d` from `start` over `(pressed, ms)` runs, sampling every `SAMPLE_MS`; the gestures with their time
    /// relative to `start`.
    fn run(d: &mut Detector, start: u32, runs: &[(bool, u32)]) -> Vec<(Gesture, u32)> {
        let mut out = Vec::new();
        let mut t = 0_u32;
        for &(level, ms) in runs {
            for _ in 0..ms / SAMPLE_MS {
                if let Some(g) = d.tick(level, start.wrapping_add(t)) {
                    out.push((g, t));
                }
                t += SAMPLE_MS;
            }
        }
        out
    }

    fn kinds(v: &[(Gesture, u32)]) -> Vec<Gesture> {
        v.iter().map(|g| g.0).collect()
    }

    // REQ: UI-12
    #[test]
    fn a_short_press_without_a_double_meaning_reports_on_release() {
        let mut d = Detector::new(false);
        let got = run(&mut d, 0, &[(false, 50), (true, 200), (false, 100)]);
        // Released at 250, counted at 270 (debounce).
        assert_eq!(got, [(Gesture::Short, 270)]);
    }

    // REQ: UI-12
    #[test]
    fn a_single_short_waits_for_a_double_only_with_a_double_meaning() {
        let mut d = Detector::new(true);
        let got = run(&mut d, 0, &[(false, 50), (true, 200), (false, 600)]);
        assert_eq!(kinds(&got), [Gesture::Short]);
        let t = got[0].1;
        assert!((570..=580).contains(&t), "at {t}");
    }

    // REQ: UI-12
    #[test]
    fn two_quick_shorts_are_a_double() {
        let mut d = Detector::new(true);
        let got = run(
            &mut d,
            0,
            &[(false, 20), (true, 100), (false, 250), (true, 100), (false, 500)],
        );
        assert_eq!(kinds(&got), [Gesture::Double]);
        // A gap just over 300 ms makes two shorts.
        let mut d = Detector::new(true);
        let got = run(
            &mut d,
            0,
            &[(false, 20), (true, 100), (false, 320), (true, 100), (false, 500)],
        );
        assert_eq!(kinds(&got), [Gesture::Short, Gesture::Short]);
        // Without a double meaning, two quick shorts are two shorts.
        let mut d = Detector::new(false);
        let got = run(
            &mut d,
            0,
            &[(false, 20), (true, 100), (false, 100), (true, 100), (false, 100)],
        );
        assert_eq!(kinds(&got), [Gesture::Short, Gesture::Short]);
    }

    // REQ: UI-12
    #[test]
    fn a_long_press_fires_while_held_and_its_release_does_nothing() {
        for has_double in [false, true] {
            let mut d = Detector::new(has_double);
            let got = run(&mut d, 0, &[(false, 50), (true, 1500), (false, 600)]);
            // Pressed at 50, counted at 70, long at 670 — while still held.
            assert_eq!(got, [(Gesture::Long, 670)], "has_double {has_double}");
            assert!(!d.is_pressed());
        }
        // Released between 400 and 600 ms: nothing.
        let mut d = Detector::new(false);
        assert!(run(&mut d, 0, &[(true, 500), (false, 500)]).is_empty());
    }

    // REQ: UI-12
    #[test]
    fn bounces_shorter_than_the_debounce_are_ignored() {
        let mut d = Detector::new(false);
        let bouncy = [
            (false, 20),
            (true, 5),
            (false, 5),
            (true, 10),
            (false, 5),
            (true, 150),
            (false, 5),
            (true, 5),
        ];
        let mut runs = bouncy.to_vec();
        runs.push((false, 200));
        assert_eq!(kinds(&run(&mut d, 0, &runs)), [Gesture::Short]);
        // A 15 ms blip is no press at all.
        let mut d = Detector::new(false);
        assert!(run(&mut d, 0, &[(false, 20), (true, 15), (false, 500)]).is_empty());
    }

    // REQ: UI-12
    #[test]
    fn a_short_then_a_held_second_press_is_a_short_then_a_long() {
        let mut d = Detector::new(true);
        let got = run(&mut d, 0, &[(true, 100), (false, 100), (true, 1000), (false, 100)]);
        assert_eq!(kinds(&got), [Gesture::Short, Gesture::Long]);
    }

    // REQ: UI-12
    #[test]
    fn times_are_wrap_safe() {
        let start = u32::MAX - 300;
        let mut d = Detector::new(false);
        assert_eq!(
            kinds(&run(&mut d, start, &[(false, 20), (true, 1000), (false, 100)])),
            [Gesture::Long]
        );
        let mut d = Detector::new(true);
        let got = run(
            &mut d,
            start,
            &[(false, 20), (true, 100), (false, 200), (true, 100), (false, 500)],
        );
        assert_eq!(kinds(&got), [Gesture::Double]);
        let mut d = Detector::new(true);
        assert_eq!(
            kinds(&run(&mut d, start, &[(true, 100), (false, 600)])),
            [Gesture::Short]
        );
    }

    // REQ: UI-12
    #[test]
    fn the_tables_of_spec_15_5() {
        use Gesture::{Double, Long, Short};
        use MenuAction as A;
        let one = Layout::One;
        assert_eq!(one.action(0, Short), Some(A::Key(Key::Down)));
        assert_eq!(one.action(0, Long), Some(A::Key(Key::Enter)));
        assert_eq!(one.action(0, Double), Some(A::BackOrAnnounce));

        let three = Layout::Three;
        let row = |b| [three.action(b, Short), three.action(b, Long), three.action(b, Double)];
        assert_eq!(row(0), [Some(A::Key(Key::Up)), Some(A::Panic), Some(A::UsbDrive)]);
        assert_eq!(row(1), [Some(A::Key(Key::Down)), Some(A::Key(Key::Escape)), None]);
        assert_eq!(
            row(2),
            [Some(A::Key(Key::Enter)), Some(A::Announce), Some(A::StopStart)]
        );

        let five = Layout::Five;
        let row = |b| [five.action(b, Short), five.action(b, Long), five.action(b, Double)];
        // A/B long: step on a row that takes Left/Right, else page (was PageUp/PageDown alone).
        assert_eq!(row(0), [Some(A::Key(Key::Up)), Some(A::StepOrPage(-1)), None]);
        assert_eq!(row(1), [Some(A::Key(Key::Down)), Some(A::StepOrPage(1)), None]);
        assert_eq!(row(2), [Some(A::Key(Key::Enter)), Some(A::StopStart), None]);
        assert_eq!(row(3), [Some(A::Key(Key::Escape)), Some(A::Key(Key::Home)), None]);
        assert_eq!(row(4), [Some(A::Announce), Some(A::RepeatSlowly), Some(A::MorseSpeed)]);

        // Buttons past the layout mean nothing; only buttons with a double meaning wait for one.
        assert_eq!(three.action(3, Short), None);
        let doubles: Vec<bool> = (0..5).map(|b| five.has_double(b)).collect();
        assert_eq!(doubles, [false, false, false, false, true]);
        assert!(three.detector(0).has_double() && !three.detector(1).has_double());
        assert!(one.has_double(0));
        for l in [Layout::One, Layout::Three, Layout::Five] {
            assert_eq!(Layout::from_count(l.buttons()), Some(l));
        }
        assert_eq!(Layout::from_count(2), None);
    }

    // REQ: UI-12
    #[test]
    fn the_boot_button_is_e_without_the_mute_or_the_one_button() {
        use Gesture::{Double, Long, Short};
        use MenuAction as A;
        for g in [Short, Long, Double] {
            assert_eq!(boot_action(true, g), Layout::Five.action(4, g));
            assert_eq!(boot_action(false, g), Layout::One.action(0, g));
        }
        assert_eq!(boot_action(true, Double), Some(A::MorseSpeed));
        assert_eq!(boot_action(false, Double), Some(A::BackOrAnnounce));
        assert!(boot_detector(true).has_double() && boot_detector(false).has_double());
        assert_eq!(MenuAction::back_or_announce(true), A::Key(Key::Escape));
        assert_eq!(MenuAction::back_or_announce(false), A::Announce);
    }

    // REQ: UI-12
    #[test]
    fn e_pressed_twice_is_the_morse_speed_and_held_is_not() {
        // Button E (the Audio Pack's MUTE line on the Omnibus): two quick presses through its own detector.
        let five = Layout::Five;
        let mut d = five.detector(4);
        let got = run(
            &mut d,
            7,
            &[(false, 50), (true, 120), (false, 150), (true, 120), (false, 400)],
        );
        let actions: Vec<_> = got.iter().map(|g| five.action(4, g.0)).collect();
        assert_eq!(actions, [Some(MenuAction::MorseSpeed)]);
        // Held to mute (a second): the long meaning once, no double, no short.
        let mut d = five.detector(4);
        let got = run(&mut d, 7, &[(false, 50), (true, 1000), (false, 400)]);
        assert_eq!(kinds(&got), [Gesture::Long]);
    }
    // REQ: UI-12, DRM-4
    #[test]
    fn a_and_b_long_step_on_a_row_that_takes_left_right_and_page_elsewhere() {
        use Gesture::Long;
        use MenuAction as A;
        let five = Layout::Five;
        let resolved = |b: usize, g: Gesture, steps: bool| five.action(b, g).and_then(|a| a.resolve(steps));
        // On a Kit, Bank, Style, Energy or setting row: B long is Right (the next), A long Left (the previous).
        assert_eq!(resolved(1, Long, true), Some(A::Key(Key::Right)));
        assert_eq!(resolved(0, Long, true), Some(A::Key(Key::Left)));
        // Elsewhere (a file list, the closed menu, the grid editor): page down / up, as before.
        assert_eq!(resolved(1, Long, false), Some(A::Key(Key::PageDown)));
        assert_eq!(resolved(0, Long, false), Some(A::Key(Key::PageUp)));
        // The other gestures are themselves whatever the row.
        for steps in [false, true] {
            assert_eq!(resolved(2, Long, steps), Some(A::StopStart));
            assert_eq!(resolved(3, Long, steps), Some(A::Key(Key::Home)));
            assert_eq!(resolved(1, Gesture::Short, steps), Some(A::Key(Key::Down)));
            assert_eq!(A::BackOrAnnounce.resolve(steps), Some(A::BackOrAnnounce));
        }
    }

    // REQ: UI-12
    #[test]
    fn a_long_press_is_one_step_however_long_it_is_held() {
        // Owner: no auto-repeat (it was every 200 ms after the long and raced through the Source row).
        // A (0), B (1) and every other button: held 1 s or 3 s, the long alone, fired on reaching LONG_MS while held,
        // and its release adds no short.
        for b in 0..5 {
            for hold in [1000_u32, 3000] {
                let mut d = Layout::Five.detector(b);
                let got = run(&mut d, 0, &[(false, 50), (true, hold), (false, 600)]);
                assert_eq!(got, [(Gesture::Long, 670)], "button {b} held {hold} ms");
            }
        }
        // Two long presses with a release between them: two longs, so two steps on a row that takes Left/Right.
        let mut d = Layout::Five.detector(1);
        let got = run(
            &mut d,
            0,
            &[(false, 50), (true, 3000), (false, 200), (true, 1000), (false, 600)],
        );
        assert_eq!(got, [(Gesture::Long, 670), (Gesture::Long, 3870)]);
        let steps: Vec<_> = got
            .iter()
            .filter_map(|g| Layout::Five.action(1, g.0)?.resolve(true))
            .collect();
        assert_eq!(steps, [MenuAction::Key(Key::Right); 2]);
        // Wrap-safe like the rest.
        let mut d = Layout::Five.detector(0);
        let got = run(&mut d, u32::MAX - 300, &[(false, 20), (true, 3000), (false, 100)]);
        assert_eq!(kinds(&got), [Gesture::Long]);
    }
}

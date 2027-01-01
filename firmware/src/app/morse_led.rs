// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Morse status on the board's light (UI-13, SPEC §15.6: the Fruit Jam's red LED, the GFX Pack's backlight, a Pico
//! Plus 2's own LED, the Plus 2 W's LED on its Wi-Fi chip; `board::morse_lamp` names it) for
//! `synth_core::ui::announce`. A low-priority core-0 task owns the LED (`board::Led`, through `hal::Led`); it looks
//! at the status every
//! `announce::POLL_MS` and otherwise sleeps until the light's next edge (`Timer::at`), so a dit is as long at 25 wpm
//! as at 8. Per wake-up: a few atomic loads, a snapshot of the menu's names (short copies) and a GPIO write; nothing
//! on core 1, no allocation, nothing that blocks. The NeoPixels stay UI-2's.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering};

use embassy_futures::select::select;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use pico2plus_synth_firmware::hal::Led as _;
use synth_core::ui::announce::{ErrorWord, Indicator, LEVEL_DEFAULT, Level, REPEAT_S_DEFAULT, REPEAT_S_MAX};
use synth_core::ui::morse::{WPM_DEFAULT, WPM_MAX, WPM_MIN};

use crate::console::Out;

/// How much is sent (`Level::to_u8`): `/synth.json`'s `morse.send`, `morse off|errors|on|all`, the menu.
static LEVEL: AtomicU8 = AtomicU8::new(LEVEL_DEFAULT.to_u8());
/// The speed (`morse wpm N`, `morse.wpm`).
static WPM: AtomicU8 = AtomicU8::new(WPM_DEFAULT);
/// The timed repeat's interval in seconds, 0 never (`morse repeat N`, `morse.repeat`; SPEC §15.6 "Repeat").
static REPEAT_S: AtomicU16 = AtomicU16::new(REPEAT_S_DEFAULT);
/// Errors to send: bit `ErrorWord::code() - 1` each.
static ERRORS: AtomicU8 = AtomicU8::new(0);
/// Errors whose condition is over (no longer repeated): same bits.
static CLEARED: AtomicU8 = AtomicU8::new(0);
/// Say the status again (the announce gesture, `morse`): `REPEAT_NOW`, or `REPEAT_SLOW` at `announce::SLOW_WPM`
/// (the GFX Pack's E long); 0 nothing.
static REPEAT: AtomicU8 = AtomicU8::new(0);
const REPEAT_NOW: u8 = 1;
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
const REPEAT_SLOW: u8 = 2;
/// Wakes the task early (an error, a repeat, a setting).
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// An error happened (any task, any time before or after the Morse task starts).
pub fn error(e: ErrorWord) {
    ERRORS.fetch_or(1 << (e.code() - 1), Ordering::Relaxed);
    WAKE.signal(());
}

/// The condition behind `e` is over (`crash clear`, Wi-Fi joined): the timed repeat stops saying it. The other
/// errors (no card, card failing, no font, codec, PSRAM) stay in force until a restart.
pub fn clear_error(e: ErrorWord) {
    CLEARED.fetch_or(1 << (e.code() - 1), Ordering::Relaxed);
    WAKE.signal(());
}

/// The Morse-speed gesture (SPEC §15.5: the GFX Pack's E double, BOOT double): the next of `morse::SPEEDS`, then
/// the status again at that speed. Runtime only, as `morse wpm N`.
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
pub fn speed_step() {
    let wpm = synth_core::ui::morse::next_wpm(WPM.load(Ordering::Relaxed));
    set_wpm(wpm);
    let _ = write!(Out, "morse: {wpm} wpm\r\n");
    announce();
}

/// Says the mode, style and name again (button 3 long outside gen mode, `morse`).
pub fn announce() {
    REPEAT.store(REPEAT_NOW, Ordering::Relaxed);
    WAKE.signal(());
}

/// Says them again slowly (SPEC §15.5: the GFX Pack's E long, BOOT long with it): at `announce::SLOW_WPM`, then
/// back to the set speed.
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
pub fn announce_slowly() {
    REPEAT.store(REPEAT_SLOW, Ordering::Relaxed);
    WAKE.signal(());
}

pub fn level() -> Level {
    Level::from_u8(LEVEL.load(Ordering::Relaxed))
}

pub fn set_level(level: Level) {
    LEVEL.store(level.to_u8(), Ordering::Relaxed);
    WAKE.signal(());
}

/// The speed, clamped to `WPM_MIN..=WPM_MAX`.
pub fn set_wpm(wpm: u8) {
    WPM.store(wpm.clamp(WPM_MIN, WPM_MAX), Ordering::Relaxed);
    WAKE.signal(());
}

/// The timed repeat's interval, at most `REPEAT_S_MAX` seconds; 0 never.
pub fn set_repeat(s: u16) {
    REPEAT_S.store(s.min(REPEAT_S_MAX), Ordering::Relaxed);
    WAKE.signal(());
}

/// `/synth.json`'s `morse` entry, read at start-up.
pub fn configure(wpm: u8, level: Level, repeat_s: u16) {
    set_wpm(wpm);
    set_level(level);
    set_repeat(repeat_s);
}

/// Console `morse [off|errors|changes|on|all|wpm N|repeat S]`; bare: say the status again. Runtime only: the
/// card's `/synth.json` sets them at start-up.
pub fn command(rest: &str) {
    let rest = rest.trim();
    if rest.is_empty() {
        announce();
    } else if let Some(n) = rest.strip_prefix("wpm") {
        match n.trim().parse::<u8>() {
            Ok(w) if (WPM_MIN..=WPM_MAX).contains(&w) => set_wpm(w),
            _ => {
                let _ = write!(Out, "err morse wpm {WPM_MIN}-{WPM_MAX}\r\n");
                return;
            }
        }
    } else if let Some(n) = rest.strip_prefix("repeat") {
        match n.trim().parse::<u16>() {
            Ok(s) if s <= REPEAT_S_MAX => set_repeat(s),
            _ => {
                let _ = write!(
                    Out,
                    "err morse repeat 0-{REPEAT_S_MAX} (seconds, 0 never, default {REPEAT_S_DEFAULT})\r\n"
                );
                return;
            }
        }
    } else if let Some(l) = Level::parse(rest) {
        set_level(l);
    } else {
        let _ = write!(Out, "err morse [off|errors|changes|on|all|wpm N|repeat S]\r\n");
        return;
    }
    let _ = write!(
        Out,
        "morse: {} at {} wpm {}, ",
        level().name(),
        WPM.load(Ordering::Relaxed),
        crate::board::morse_lamp().on_text()
    );
    match REPEAT_S.load(Ordering::Relaxed) {
        0 => {
            let _ = write!(Out, "no repeat");
        }
        s => {
            let _ = write!(Out, "repeat after {s} s");
        }
    }
    let _ = write!(
        Out,
        "{}\r\n",
        if rest.is_empty() {
            ", saying the status again"
        } else {
            ""
        }
    );
}

/// The LED's task: lowest-priority work on core 0's executor, ~200 bytes of state in its future.
#[embassy_executor::task]
pub async fn morse_task(mut led: crate::board::Led) {
    let mut ind = Indicator::new(level(), WPM.load(Ordering::Relaxed));
    loop {
        let t = Instant::now();
        let now = t.as_millis() as u32;
        let level = level();
        if ind.announcer.level() != level {
            ind.announcer.set_level(level);
        }
        let wpm = WPM.load(Ordering::Relaxed);
        if ind.wpm() != wpm {
            ind.set_wpm(wpm);
        }
        let repeat = REPEAT_S.load(Ordering::Relaxed);
        if ind.repeat_s() != repeat {
            ind.set_repeat_s(repeat);
        }
        let mut fresh = false;
        let mut errors = ERRORS.swap(0, Ordering::Relaxed);
        while errors != 0 {
            if let Some(e) = ErrorWord::from_code(errors.trailing_zeros() as u8 + 1) {
                fresh |= ind.announcer.error(e);
            }
            errors &= errors - 1;
        }
        let mut cleared = CLEARED.swap(0, Ordering::Relaxed);
        while cleared != 0 {
            if let Some(e) = ErrorWord::from_code(cleared.trailing_zeros() as u8 + 1) {
                ind.announcer.clear_error(e);
            }
            cleared &= cleared - 1;
        }
        match REPEAT.swap(0, Ordering::Relaxed) {
            0 => {}
            REPEAT_NOW => fresh |= ind.announcer.repeat(),
            _ => fresh |= ind.repeat_slowly(),
        }
        fresh |= crate::ui_screen::morse_status(&mut ind.announcer);
        let out = ind.tick(now, fresh);
        led.show(out.on, out.colour);
        // The Plus 2 W's LED is the CYW43439's: set through the chip, after `show` remembered it (PLAN M10.5).
        #[cfg(feature = "net-cyw43")]
        crate::board::flush_led(&mut led).await;
        let at = t + Duration::from_millis(u64::from(out.wake_in_ms));
        select(Timer::at(at), WAKE.wait()).await;
    }
}

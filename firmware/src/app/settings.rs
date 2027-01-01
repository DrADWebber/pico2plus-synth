// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The settings in use and their copy in flash (PLAN M10.3; SPEC §10, §15.7 "Settings in flash"; CFG-1): the
//! console's `config [show|get|set|save|clear]`, the start-up's `board`/`packs` override (read before the probes,
//! `start_overrides`), and loading the settings on a board without a card (`load_without_card`; the Fruit Jam's SD
//! task loads them with its card's `/synth.json`, `load_with_card`). Which wins is synth-core's `config_cmd::load`.
//!
//! The flash copy is `/synth.json`'s document as `Settings::write_json` writes it, in
//! `storage::library::SETTINGS_STORE` (two copies, CRC, power-cut safe), read in place through XIP and written by
//! `config save` in a flash session (`flash_store::session`: core 1 in its flash-safe loop), made 256 bytes at a time
//! (`Settings::json_part`), so no buffer holds the whole document. The Wi-Fi password is never printed (`***`).

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use heapless::String;
use pico2plus_synth_firmware::flash_store::{self, QspiFlash};
use synth_core::board::{BoardSetting, PacksSetting};
use synth_core::config::Settings;
use synth_core::config_cmd::{self, HIDDEN, Key, Loaded, Origin, Touched, Value};
use synth_core::storage::library::SETTINGS_STORE;
use synth_core::storage::slots::StoreError;

use crate::{console::OUT, console::Out};

/// The settings in use (~4.5 KB with 16 stations): plain data in the PSRAM, never a `Settings` on core 0's stack.
/// Written once at start-up (`init`, then `config_cmd::load`), then only by `config set` and `wifi join` (core 0's
/// thread mode, no await while borrowed).
#[unsafe(link_section = ".psram_bss")]
static mut SETTINGS: MaybeUninit<Settings> = MaybeUninit::uninit();
/// `SETTINGS` holds the settings in use (loaded at start-up).
static READY: AtomicBool = AtomicBool::new(false);
/// Where they came from (`Origin` as 0 card, 1 flash, 2 defaults).
static ORIGIN: AtomicU8 = AtomicU8::new(2);
/// Changed by `config set` or `wifi join` since start-up or the last `config save`.
static CHANGED: AtomicBool = AtomicBool::new(false);
/// The keys `config set` or `wifi join` set since start-up (`Touched::bits`): with the card's file in use, `config
/// save` writes only these, `board` and `packs` (PLAN M10.3). In the PSRAM (core 0's thread mode only:
/// loads and stores, no read-modify-write instruction on it).
#[unsafe(link_section = ".psram_bss")]
static TOUCHED: AtomicU32 = AtomicU32::new(0);

/// `key` was set: [`TOUCHED`].
fn touch(key: Key) {
    let mut t = Touched::from_bits(TOUCHED.load(Ordering::Relaxed));
    t.mark(key);
    TOUCHED.store(t.bits(), Ordering::Relaxed);
}

/// Where the settings in use came from: [`ORIGIN`].
fn origin() -> Origin {
    match ORIGIN.load(Ordering::Relaxed) {
        0 => Origin::Card,
        1 => Origin::Flash,
        _ => Origin::Defaults,
    }
}

/// `SETTINGS`, every field written to its default in place (no 4 KB temporary: the stations' array is left as it
/// is, only its length written by `Vec::new`). Once, at start-up, before `READY`.
fn init() -> &'static mut Settings {
    // SAFETY: the PSRAM is up (the callers run only then) and `.psram_bss` zeroed; nothing reads SETTINGS before
    // READY, and this runs once (the SD task's or the no-card task's start-up).
    unsafe {
        let p = (*addr_of_mut!(SETTINGS)).as_mut_ptr();
        addr_of_mut!((*p).wifi).write(None);
        addr_of_mut!((*p).start).write(None);
        addr_of_mut!((*p).radio).write(heapless::Vec::new());
        addr_of_mut!((*p).morse_wpm).write(synth_core::ui::morse::WPM_DEFAULT);
        addr_of_mut!((*p).morse_send).write(synth_core::ui::announce::LEVEL_DEFAULT);
        addr_of_mut!((*p).morse_repeat).write(synth_core::ui::announce::REPEAT_S_DEFAULT);
        addr_of_mut!((*p).drums).write(None);
        addr_of_mut!((*p).board).write(BoardSetting::Auto);
        addr_of_mut!((*p).packs).write(PacksSetting::Auto);
        addr_of_mut!((*p).warning).write(None);
        &mut *p
    }
}

/// The settings in use, once loaded.
fn settings() -> Option<&'static mut Settings> {
    // SAFETY: initialised before READY was set; core 0's thread mode only, each borrow ends before the next await.
    READY
        .load(Ordering::Acquire)
        .then(|| unsafe { (*addr_of_mut!(SETTINGS)).assume_init_mut() })
}

/// The settings in use, read only (the built-in sounds' start-up on a board without a card, PLAN M10.7).
#[cfg(all(feature = "sounds", feature = "auto"))]
pub fn current() -> Option<&'static Settings> {
    settings().map(|s| &*s)
}

/// `f` with the flash copy (`None`: nothing saved, or cleared), read in place.
pub fn with_flash<R>(f: impl FnOnce(Option<&[u8]>) -> R) -> R {
    match SETTINGS_STORE.newest(&QspiFlash::reader()) {
        Some(s) if s.len > 0 => flash_store::with_mapped(s.data_at, s.len, |b| f(Some(b))),
        _ => f(None),
    }
}

/// The start-up's `board` and `packs` (SPEC §15.9): the flash copy's, `auto` without one. Read before the probes, so
/// small: only those two keys are parsed (`config::read_overrides`).
#[cfg(feature = "auto")]
pub fn start_overrides() -> (BoardSetting, PacksSetting) {
    with_flash(config_cmd::start_overrides)
}

/// Loads the settings in use: the card's file (`card`, the Fruit Jam's SD task), else the flash copy, else the
/// defaults (`config_cmd::load`), and says on the console where they came from. On the PSRAM's big stack (the
/// parser's frame).
pub fn load_with_card(card: Option<&[u8]>, card_name: &str) -> (&'static Settings, Loaded) {
    let s = init();
    let loaded = with_flash(|flash| config_cmd::load(s, card, flash));
    let origin = match loaded.origin {
        Origin::Card => 0,
        Origin::Flash => 1,
        Origin::Defaults => 2,
    };
    ORIGIN.store(origin, Ordering::Relaxed);
    match (loaded.origin, loaded.error, card.is_some()) {
        (Origin::Card, _, _) => {
            let _ = write!(Out, "settings: /{card_name} read\r\n");
        }
        (Origin::Flash, _, _) => {
            let _ = write!(
                Out,
                "settings: no /{card_name}: the settings saved in flash (`config show`)\r\n"
            );
        }
        (Origin::Defaults, Some(e), true) => {
            let _ = write!(Out, "settings: /{card_name}: {e}: the defaults instead\r\n");
            crate::ui_screen::menu_error(format_args!("/{card_name}: {e}"));
        }
        (Origin::Defaults, Some(e), false) => {
            let _ = write!(Out, "settings: the copy in flash: {e}: the defaults instead\r\n");
        }
        (Origin::Defaults, None, _) => {
            let _ = write!(Out, "settings: no /{card_name}: the defaults\r\n");
        }
    }
    READY.store(true, Ordering::Release);
    (s, loaded)
}

/// A board without a card: the flash copy or the defaults, used as the card's file would be (Morse, Wi-Fi and
/// stations; nothing starts at power-up yet, SPEC §15.3). The no-card task, once, on the PSRAM's big stack.
#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
pub fn load_without_card() {
    let (s, _) = load_with_card(None, "synth.json");
    if let Some(w) = &s.warning {
        let _ = write!(Out, "settings: {w}\r\n");
    }
    apply(s);
}

/// What the firmware takes from the settings while it runs (Morse, Wi-Fi, stations).
fn apply(s: &'static Settings) {
    crate::morse_led::configure(s.morse_wpm, s.morse_send, s.morse_repeat);
    crate::wifi::settings(s.wifi.as_ref(), &s.radio);
}

/// `wifi join SSID PASSWORD` (no-card and `auto` builds): kept in the settings, so `config save` saves it.
#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
pub fn remember_wifi(w: &synth_core::config::Wifi) {
    if let Some(s) = settings() {
        s.wifi = Some(w.clone());
        CHANGED.store(true, Ordering::Relaxed);
        touch(Key::WifiSsid);
        touch(Key::WifiPassword);
        let _ = write!(Out, "wifi: `config save` keeps this network in flash\r\n");
    }
}

const USAGE: &str = "err config [show|get KEY|set KEY VALUE|save|clear] (keys: `config show`)";

/// Console `config`: `show` (bare too), `get KEY`, `set KEY VALUE`, `save`, `clear`.
pub async fn command(rest: &str) {
    let rest = rest.trim();
    let (word, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    if !matches!(word, "" | "show" | "get" | "set" | "save" | "clear") {
        let _ = write!(Out, "{USAGE}\r\n");
        return;
    }
    if !READY.load(Ordering::Acquire) {
        let _ = write!(
            Out,
            "err config: the settings aren't loaded (no PSRAM, or button 3 held at power-up)\r\n"
        );
        return;
    }
    match word {
        "" | "show" => show().await,
        "get" => get(arg.trim()),
        "set" => set(arg.trim()),
        "save" => save().await,
        _ => clear().await,
    }
}

/// `config show`: where the settings came from, the flash copy, then every key.
async fn show() {
    let saved = SETTINGS_STORE.newest(&QspiFlash::reader());
    let origin = origin();
    let mut line: String<320> = String::new();
    let _ = write!(
        line,
        "config: in use: {}{}; flash: ",
        origin.name(),
        if CHANGED.load(Ordering::Relaxed) {
            ", changed (not saved)"
        } else {
            ""
        }
    );
    let _ = match saved {
        Some(s) if s.len > 0 => write!(line, "{} bytes (save {})\r\n", s.len, s.seq),
        _ => write!(line, "none\r\n"),
    };
    OUT.write_all(line.as_bytes()).await;
    // The `board` override refused at start-up (PLAN M10.3, SPEC §15.9 "The override").
    #[cfg(feature = "auto")]
    {
        line.clear();
        if crate::board::write_refusal(&mut line) {
            OUT.write_all(line.as_bytes()).await;
        }
    }
    let Some(s) = settings() else {
        return;
    };
    let count = s.radio.len();
    for k in Key::ALL.into_iter().chain((0..count).map(Key::Radio)) {
        line.clear();
        // Read again for each line: `s` isn't held over the await.
        let Some(s) = settings() else {
            return;
        };
        let _ = match k {
            Key::Radio(i) => write!(line, "  radio.{} {}\r\n", i + 1, Value(s, k)),
            _ => write!(line, "  {} {}\r\n", k.name(), Value(s, k)),
        };
        OUT.write_all(line.as_bytes()).await;
    }
}

fn get(arg: &str) {
    let (Some(key), Some(s)) = (Key::parse(arg), settings()) else {
        let _ = write!(Out, "err config get KEY (keys: `config show`)\r\n");
        return;
    };
    let _ = write!(Out, "{arg} {}\r\n", Value(s, key));
}

fn set(arg: &str) {
    let (name, value) = arg.split_once(' ').unwrap_or((arg, ""));
    let (Some(key), Some(s)) = (Key::parse(name), settings()) else {
        let _ = write!(
            Out,
            "err config set KEY VALUE (keys: `config show`; \"\" for empty)\r\n"
        );
        return;
    };
    match config_cmd::set(s, key, value) {
        Ok(()) => {
            CHANGED.store(true, Ordering::Relaxed);
            touch(key);
            if key.at_once() {
                apply(s);
            }
            let shown = if key == Key::WifiPassword && !value.trim().is_empty() {
                HIDDEN
            } else {
                value.trim()
            };
            let _ = write!(
                Out,
                "config: {name} {shown} ({}; `config save` keeps it)\r\n",
                if key.at_once() {
                    "used now"
                } else {
                    "used from the next start"
                }
            );
        }
        Err(e) => {
            let _ = write!(Out, "err config set {name}: {e}\r\n");
        }
    }
}

/// `config save`: the settings in use as the flash copy (the older of its two copies written, so a failure or a
/// power cut keeps the one before); from the card's file, only `board`, `packs` and the keys set since start-up
/// (`config_cmd::save_len`: the card's Wi-Fi password is never copied into flash).
async fn save() {
    let (origin, touched) = (origin(), Touched::from_bits(TOUCHED.load(Ordering::Relaxed)));
    let Some(len) = settings().map(|s| config_cmd::save_len(s, origin, touched)) else {
        return;
    };
    let written = flash_store::session(|f| {
        // SAFETY of the borrow: synchronous, core 0's thread mode (the closure runs inside the session's poll).
        let Some(s) = settings() else {
            return Err(StoreError::TooLong);
        };
        SETTINGS_STORE.write_with(f, len, |at, out| {
            config_cmd::save_part(s, origin, touched, at, out);
        })
    })
    .await;
    match written {
        Ok(Ok(seq)) => {
            CHANGED.store(false, Ordering::Relaxed);
            let _ = write!(
                Out,
                "config: saved ({len} bytes in flash, save {seq}; {} ms with core 1 held){}\r\n",
                flash_store::LAST_US.load(Ordering::Relaxed) / 1000,
                if origin == Origin::Card {
                    "; board, packs and what `config set` changed: not the card's settings"
                } else {
                    ""
                }
            );
        }
        Ok(Err(StoreError::TooLong)) => {
            let _ = write!(
                Out,
                "err config save: {len} bytes, more than the flash copy's {}: not saved\r\n",
                SETTINGS_STORE.capacity()
            );
        }
        Ok(Err(_)) => {
            let _ = write!(
                Out,
                "err config save: the flash write failed (the copy before is kept)\r\n"
            );
        }
        Err(busy) => {
            let _ = write!(Out, "err config save: the flash is busy ({busy:?}): not saved\r\n");
        }
    }
}

/// `config clear`: the flash copy emptied (the next start uses the card's file or the defaults); the settings in
/// use stay as they are until then.
async fn clear() {
    match flash_store::session(|f| SETTINGS_STORE.write(f, &[])).await {
        Ok(Ok(_)) => {
            let _ = write!(
                Out,
                "config: the flash copy cleared (from the next start: the card's /synth.json or the defaults)\r\n"
            );
        }
        Ok(Err(_)) => {
            let _ = write!(Out, "err config clear: the flash write failed\r\n");
        }
        Err(busy) => {
            let _ = write!(Out, "err config clear: the flash is busy ({busy:?})\r\n");
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Console `wifi` (PLAN M8.23): the network chip's firmware and link (`wifi`), the networks in range (`wifi scan`),
//! joining the network named in `/synth.json` (`wifi join`, CFG-1) and leaving it (`wifi off`). The work runs in
//! its own task on core 0, through the `Net` trait (`hal.rs`) on the board's driver (the Fruit Jam's ESP32-C6, the
//! Plus 2 W's CYW43439, none on the Plus 2; the texts name it, `Net::CHIP`); a chip that doesn't answer gives
//! one console line and nothing else changes. The passphrase is never printed: only the network's name.
//!
//! The same task does network audio (`netaudio.rs`, PLAN M8.23): it wakes for a `wifi` command or for
//! `netaudio::WAKE`, and joins the network by itself when a stream, a search or a folder needs it.

use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
#[cfg(feature = "auto")]
use pico2plus_synth_firmware::board_ram::{FruitJamRam, PicoRam};
use pico2plus_synth_firmware::hal::{Ipv4, Link, Net};
use synth_core::config::{Station, Wifi};
use synth_core::ui::menu::{NetLink, NetState};

use crate::console::Out;

/// What the console asks of the Wi-Fi task.
#[derive(Clone, Copy)]
pub enum WifiCmd {
    Status,
    Scan,
    Join,
    Off,
}

/// Console → the Wi-Fi task (both on core 0).
static WIFI_CMD: Signal<CriticalSectionRawMutex, WifiCmd> = Signal::new();

/// `/synth.json`'s `wifi` entry, copied by the SD task at start-up (~100 bytes).
static CREDENTIALS: Mutex<CriticalSectionRawMutex, RefCell<Option<Wifi>>> = Mutex::new(RefCell::new(None));

/// For the menu's empty *Network* top (`net_state`): the board has a network chip (until the Wi-Fi task
/// says otherwise), the link as the last join or `wifi off` left it (`NetLink as u8`), and the last join's error.
static HAS_CHIP: AtomicBool = AtomicBool::new(true);
static LINK: AtomicU8 = AtomicU8::new(NetLink::Down as u8);
static JOIN_ERROR: Mutex<CriticalSectionRawMutex, Cell<&'static str>> = Mutex::new(Cell::new(""));

/// The link (and the last join's error, "" if none) for the menu, which is drawn again.
fn set_link(link: NetLink, error: &'static str) {
    LINK.store(link as u8, Ordering::Relaxed);
    JOIN_ERROR.lock(|e| e.set(error));
    crate::ui_screen::redraw_soon();
}

/// What the menu's empty *Network* top says why from (the menu task, before it draws): the chip, the SSID set (never
/// the passphrase), the link and the last join's error.
pub fn net_state(state: &mut NetState) {
    state.chip = HAS_CHIP.load(Ordering::Relaxed);
    state.link = match LINK.load(Ordering::Relaxed) {
        l if l == NetLink::Joining as u8 => NetLink::Joining,
        l if l == NetLink::Up as u8 => NetLink::Up,
        _ => NetLink::Down,
    };
    state.error = JOIN_ERROR.lock(Cell::get);
    CREDENTIALS.lock(|c| {
        state.ssid.clear();
        if let Some(w) = c.borrow().as_ref() {
            let _ = state.ssid.push_str(&w.ssid);
        }
    });
}

/// The SD task, once `/synth.json` is read: its `wifi` entry for `wifi join` (and network audio), and its radio
/// stations.
pub fn settings(wifi: Option<&Wifi>, radio: &'static [Station]) {
    CREDENTIALS.lock(|c| *c.borrow_mut() = wifi.cloned());
    crate::netaudio::set_stations(radio);
    // Stations set (`config set radio.N`) while the menu shows the empty *Network* top: it lists them.
    if !radio.is_empty() {
        crate::ui_screen::net_relist();
    }
    crate::ui_screen::redraw_soon();
}

/// `wifi [scan|join|off]`; on a board without a card (no `/synth.json`, PLAN M10.4) also `wifi join SSID PASSWORD`,
/// which keeps the network until a restart, or for good after `config save` (PLAN M10.3; an SSID with spaces can't
/// be given this way: `config set wifi.ssid "…"`).
pub fn command(rest: &str) {
    #[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
    if let Some(args) = rest.trim().strip_prefix("join ") {
        let mut words = args.split_whitespace();
        let (Some(ssid), password) = (words.next(), words.next().unwrap_or("")) else {
            return;
        };
        let (Ok(ssid), Ok(password)) = (ssid.try_into(), password.try_into()) else {
            let _ = write!(Out, "err wifi join SSID PASSWORD: too long\r\n");
            return;
        };
        let w = Wifi { ssid, password };
        crate::settings::remember_wifi(&w);
        CREDENTIALS.lock(|c| *c.borrow_mut() = Some(w));
        WIFI_CMD.signal(WifiCmd::Join);
        return;
    }
    let cmd = match rest.trim() {
        "" | "status" => WifiCmd::Status,
        "scan" => WifiCmd::Scan,
        "join" => WifiCmd::Join,
        "off" => WifiCmd::Off,
        _ => {
            let _ = write!(Out, "err wifi [scan|join|off]\r\n");
            return;
        }
    };
    WIFI_CMD.signal(cmd);
}

/// A network name as text: printable ASCII as it is, anything else as `?`.
struct Name<'a>(&'a [u8]);

impl core::fmt::Display for Name<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("(hidden)");
        }
        f.write_char('"')?;
        for &b in self.0 {
            f.write_char(if (b' '..=b'~').contains(&b) { char::from(b) } else { '?' })?;
        }
        f.write_char('"')
    }
}

/// An IPv4 address, dotted.
struct Ip(Ipv4);

impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

/// The Wi-Fi task's loop over `$chip` (a local the task owns): a macro, so the chip stays in the task's own future
/// once (an `async fn` taking it, or a `&mut` to it, made the Fruit Jam's pool bigger).
macro_rules! serve {
    ($chip:ident) => {{
        let mut room = crate::netaudio::room();
        HAS_CHIP.store(has_chip(&$chip), Ordering::Relaxed);
        crate::netaudio::set_tls(does_tls(&$chip));
        crate::ui_screen::redraw_soon();
        loop {
            if let Either::First(cmd) = select(WIFI_CMD.wait(), crate::netaudio::WAKE.wait()).await {
                run(&mut $chip, cmd).await;
            }
            if let Some(room) = room.as_deref_mut() {
                crate::netaudio::serve_apart(&mut $chip, room).await;
            }
            if !$chip.alive() && has_chip(&$chip) {
                let _ = write!(Out, "wifi: ");
                $chip.diagnose(&mut Out);
                let _ = write!(Out, "\r\n");
            }
        }
    }};
}

/// The chip's name for the texts (not kept in a local across awaits: it would grow the Wi-Fi task's future).
fn chip_name<N: Net>() -> &'static str {
    N::CHIP.unwrap_or("")
}

/// Whether its network chip does TLS (`Net::TLS`).
fn does_tls<N: Net>(_: &N) -> bool {
    N::TLS
}

/// Whether the board has a network chip (`Net::CHIP`): the absent one's every call fails, which needs no diagnosis.
fn has_chip<N: Net>(_: &N) -> bool {
    N::CHIP.is_some()
}

/// The Plus 2 W's CYW43439 started at power-up (its LED is the Morse light, PLAN M10.5; joining stays on demand),
/// with one console line.
#[cfg(feature = "net-cyw43")]
async fn power_up(chip: &mut pico2plus_synth_firmware::drivers::cyw43_net::Cyw43Net) {
    if chip.power_up().await {
        let _ = write!(
            Out,
            "wifi: CYW43439 started (its LED sends the Morse status; joins only when asked)\r\n"
        );
    } else {
        let _ = write!(Out, "wifi: ");
        chip.diagnose(&mut Out);
        let _ = write!(Out, ": the Morse status goes to the backlight, if any\r\n");
    }
}

/// The Wi-Fi task: owns the network chip (the ESP32-C6, the CYW43439 or none) and does what `wifi` asks, one
/// command at a time, and network audio's work (`netaudio::serve`).
#[cfg(not(feature = "auto"))]
#[embassy_executor::task]
pub async fn wifi_task(parts: crate::board::NetParts) {
    let mut chip = parts.start();
    #[cfg(feature = "net-cyw43")]
    power_up(&mut chip).await;
    serve!(chip)
}

/// The `auto` image's Wi-Fi task on the Fruit Jam (the ESP32-C6). One task per board, so neither future holds the
/// other chip's driver; its pool is in the Fruit Jam's board-only SRAM (`board_ram`, memory.x `.board_fj`).
#[cfg(feature = "auto")]
#[embassy_executor::task]
pub async fn wifi_task_fj(parts: crate::boards::fruitjam::NetParts, ram: FruitJamRam) {
    let _ = ram;
    let mut chip = parts.start();
    serve!(chip)
}

/// The `auto` image's Wi-Fi task on a Pico (the Plus 2 W's CYW43439; none on the Plus 2): its pool is in the Pico's
/// board-only SRAM (`board_ram`, memory.x `.board_pico`).
#[cfg(feature = "auto")]
#[embassy_executor::task]
pub async fn wifi_task_pico(parts: Option<crate::boards::pico_plus2::NetParts>, ram: PicoRam) {
    let _ = ram;
    match parts {
        Some(parts) => {
            let mut chip = parts.start();
            power_up(&mut chip).await;
            serve!(chip)
        }
        None => {
            let mut chip = pico2plus_synth_firmware::drivers::no_net::NoNet;
            serve!(chip)
        }
    }
}

/// A `wifi` command that came while network audio keeps the task busy (a stream, between two reads).
pub async fn poll_command(chip: &mut impl Net) {
    if let Some(cmd) = WIFI_CMD.try_take() {
        run(chip, cmd).await;
    }
}

/// Joined to a network, or joins the one in `/synth.json` (network audio, PLAN M8.23): whether it is joined now.
pub async fn ensure_joined(chip: &mut impl Net) -> bool {
    if chip.link().await == Ok(Link::Up) {
        return true;
    }
    join(chip).await
}

/// Joins the network named in `/synth.json`, saying so on the console (never the passphrase): whether it worked.
async fn join(chip: &mut impl Net) -> bool {
    // A copy of the entry, dropped (with the passphrase) as soon as it was handed over.
    let Some(w) = CREDENTIALS.lock(|c| c.borrow().clone()) else {
        let _ = write!(
            Out,
            "wifi: no network in /synth.json (\"wifi\": {{ \"ssid\": …, \"password\": … }})\r\n"
        );
        return false;
    };
    let _ = write!(Out, "wifi: joining {}…\r\n", Name(w.ssid.as_bytes()));
    set_link(NetLink::Joining, "");
    let joined = chip.join(w.ssid.as_bytes(), w.password.as_bytes()).await;
    let ssid = Name(w.ssid.as_bytes());
    match joined {
        Ok(a) => {
            let _ = write!(
                Out,
                "wifi: joined {ssid}: address {}, gateway {}\r\n",
                Ip(a.ip),
                Ip(a.gateway)
            );
            crate::morse_led::clear_error(synth_core::ui::announce::ErrorWord::Wifi);
            set_link(NetLink::Up, "");
            // The menu's empty *Network* top (a `wifi join` typed while it shows): listed again, now joined.
            crate::ui_screen::net_relist();
            true
        }
        Err(e) => {
            let _ = write!(Out, "wifi: joining {ssid} failed: {}\r\n", e.name());
            set_link(NetLink::Down, e.name());
            crate::morse_led::error(synth_core::ui::announce::ErrorWord::Wifi);
            false
        }
    }
}

/// One `wifi` command.
async fn run<N: Net>(chip: &mut N, cmd: WifiCmd) {
    // A board without a network chip (the Plus 2): one line, no error (nothing failed).
    if N::CHIP.is_none() {
        let _ = write!(Out, "wifi: no Wi-Fi chip on this board\r\n");
        return;
    }
    // The firmware's version first: it says whether the chip answers at all (the board's first check).
    let mut version = [0u8; 24];
    let v = match chip.version(&mut version).await {
        Ok(n) => version.get(..n).unwrap_or(&[]),
        Err(e) => {
            let _ = write!(
                Out,
                "wifi: the {} doesn't answer ({}): no network; everything else carries on\r\n",
                chip_name::<N>(),
                e.name()
            );
            crate::morse_led::error(synth_core::ui::announce::ErrorWord::Wifi);
            return;
        }
    };
    let v = core::str::from_utf8(v).unwrap_or("?");
    let configured = CREDENTIALS.lock(|c| c.borrow().as_ref().map(|w| w.ssid.clone()));
    match cmd {
        WifiCmd::Status => {
            let _ = write!(Out, "wifi: {}, {} {v}; ", chip_name::<N>(), N::FIRMWARE);
            match chip.link().await {
                Ok(Link::Up) => match chip.address().await {
                    Ok(a) => {
                        let _ = write!(Out, "joined, address {}, gateway {}", Ip(a.ip), Ip(a.gateway));
                    }
                    Err(e) => {
                        let _ = write!(Out, "joined, address unknown ({})", e.name());
                    }
                },
                Ok(l) => {
                    let _ = write!(Out, "{}", l.name());
                }
                Err(e) => {
                    let _ = write!(Out, "link unknown ({})", e.name());
                }
            }
            match configured {
                Some(ssid) => {
                    let _ = write!(Out, "; /synth.json names {}\r\n", Name(ssid.as_bytes()));
                }
                None => {
                    let _ = write!(Out, "; no network in /synth.json\r\n");
                }
            }
        }
        WifiCmd::Scan => {
            let _ = write!(Out, "wifi: scanning…\r\n");
            let mut first = true;
            let found = chip
                .scan(&mut |name| {
                    let _ = write!(Out, "{}{}", if first { "wifi: " } else { ", " }, Name(name));
                    first = false;
                })
                .await;
            match found {
                Ok(0) => {
                    let _ = write!(Out, "wifi: no networks found\r\n");
                }
                Ok(n) => {
                    let _ = write!(Out, "\r\nwifi: {n} networks\r\n");
                }
                Err(e) => {
                    let _ = write!(
                        Out,
                        "{}wifi: scan failed: {}\r\n",
                        if first { "" } else { "\r\n" },
                        e.name()
                    );
                }
            }
        }
        WifiCmd::Join => {
            join(chip).await;
        }
        WifiCmd::Off => match chip.leave().await {
            Ok(()) => {
                set_link(NetLink::Down, "");
                let _ = write!(
                    Out,
                    "wifi: off (left the network; the {} stays powered)\r\n",
                    chip_name::<N>()
                );
            }
            Err(e) => {
                let _ = write!(Out, "wifi: leaving failed: {}\r\n", e.name());
            }
        },
    }
}

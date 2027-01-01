// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The serial console (SPEC §10): the USB serial port's text in and out, the commands, crash reports.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::pipe::Pipe;
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb::class::cdc_acm::{Receiver, Sender};
use embassy_usb::driver::EndpointError;
use pico2plus_synth_firmware::overlay::Member;
use pico2plus_synth_firmware::{crash, overlay};
use synth_core::event::EventKind;
use synth_core::generative::TrackId;
use synth_core::params::ids;
use synth_core::seq::SeqEvent;
use synth_core::ui::announce::ErrorWord;
use synth_core::ui::menu::{START, Source};

use crate::codec::{CODEC_CMD, SPK_MODE, SPK_REPORT};
#[cfg(feature = "storage-sd")]
use crate::sd::CardCmd;
#[cfg(feature = "storage-sd")]
use crate::sd::eject;
use crate::stacks::{core0_stack, core1_stack_used, paint_core0_stack_below};
use crate::usb::KEY_PRESSES;
use crate::{
    CORE1_STACK_SIZE, PSRAM_ID, audio::BUDGET, audio::STATS, audio::STATS_ON, board, drums, generator::GEN_CMD,
    generator::GEN_HASH, generator::GEN_LAST_HASH, generator::GEN_LAST_SEED, generator::GEN_LEN, generator::GenCmd,
    generator::fresh_id, generator::fresh_seed, library::REQUESTS_DROPPED, library::library_command, library::send,
    morse_led, netaudio, player::PLAY_CMD, player::PlayCmd, player::STOP_FILE, sd::Apart, sd::HAS_START, sd::Path,
    sd::SD_CMD, sd::SdCmd, sd::USB_DISK, sd::request_usb, settings, sf2_player::SF_BIG, sf2_player::SF_DEFAULT,
    sf2_player::SF_GEN_WANT, sf2_player::SF_LEN, sf2_player::SF_LIVE_IN, sf2_player::SF_VOICES, sid_player::SID_8580,
    sid_player::SID_CHIPS, sid_player::SID_GEN_WANT, sid_player::SID_LIVE, sid_player::SID_MIDI, sid_player::sid_model,
    ui_screen, wifi,
};
#[cfg(feature = "usb-host")]
use pico2plus_synth_firmware::hal::Keyboard as _;

/// Console `psram test`: writes a pattern over the PSRAM below `.psram_bss` (uncached), reads it back, twice with
/// different seeds, a 64 KB piece at a time (yielding between pieces). Prints the result and the speeds.
async fn psram_test() {
    use pico2plus_synth_firmware::psram;
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "psram: not found at start-up\r\n");
        return;
    }
    // SAFETY: init found the chip, and nothing else uses the PSRAM yet.
    let mem = unsafe { psram::bytes_uncached() };
    let words = mem.len() / 4;
    let base = mem.as_mut_ptr() as *mut u32;
    const PIECE: usize = 16 * 1024; // words: 64 KB
    let mut errors = 0u32;
    let mut first_bad: Option<usize> = None;
    let (mut write_us, mut read_us) = (0u64, 0u64);
    for seed in [0x1234_5678u32, 0xA5A5_5A5A] {
        let mut i = 0;
        while i < words {
            let t0 = embassy_time::Instant::now();
            for k in i..(i + PIECE).min(words) {
                // SAFETY: k < words: inside the mapped PSRAM.
                unsafe { core::ptr::write_volatile(base.add(k), psram::pattern(k, seed)) };
                #[cfg(feature = "usb-host")]
                if k % 1024 == 0 {
                    board::Keyboard::keep_alive();
                }
            }
            write_us += t0.elapsed().as_micros();
            i += PIECE;
            embassy_futures::yield_now().await;
        }
        let mut i = 0;
        while i < words {
            let t0 = embassy_time::Instant::now();
            for k in i..(i + PIECE).min(words) {
                // SAFETY: as above.
                let v = unsafe { core::ptr::read_volatile(base.add(k)) };
                #[cfg(feature = "usb-host")]
                if k % 1024 == 0 {
                    board::Keyboard::keep_alive();
                }
                if v != psram::pattern(k, seed) {
                    errors += 1;
                    first_bad.get_or_insert(k * 4);
                }
            }
            read_us += t0.elapsed().as_micros();
            i += PIECE;
            embassy_futures::yield_now().await;
        }
    }
    let mb = 2 * mem.len() as u64; // bytes moved each way over both passes
    let _ = write!(
        Out,
        "psram: {} KB tested twice, {errors} bad words{}; write {} KB/s, read {} KB/s\r\n",
        mem.len() / 1024,
        if errors > 0 { " (first at the offset below)" } else { "" },
        mb * 1_000_000 / write_us.max(1) / 1024,
        mb * 1_000_000 / read_us.max(1) / 1024,
    );
    if let Some(at) = first_bad {
        let _ = write!(Out, "psram: first bad word at offset {at:#x}\r\n");
    }
}

/// Text on its way to the USB serial port. Never waited for: with no terminal open, text that doesn't fit is
/// dropped.
pub(crate) static OUT: Pipe<ThreadModeRawMutex, 1024> = Pipe::new();

pub(crate) struct Out;

impl core::fmt::Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // `Pipe::try_write` takes only what fits before the ring's end: write the rest after the wrap too (each pass
        // takes at least a byte or stops when the ring is full: still dropped when full, never waits).
        let mut rest = s.as_bytes();
        while !rest.is_empty() {
            match OUT.try_write(rest) {
                Ok(n) => rest = rest.get(n..).unwrap_or(&[]),
                Err(_) => break,
            }
        }
        Ok(())
    }
}

pub(crate) async fn serial_out(tx: &mut Sender<'static, board::UsbDriver>) -> ! {
    let mut buf = [0u8; 64];
    loop {
        tx.wait_connection().await;
        loop {
            let n = OUT.read(&mut buf).await;
            if let Err(EndpointError::Disabled) = tx.write_packet(&buf[..n]).await {
                break;
            }
            if n == buf.len() {
                // A full packet: end the transfer so the PC hands the text over now.
                let _ = tx.write_packet(&[]).await;
            }
        }
    }
}

/// The serial console: one command per line (CR or LF).
/// - `b`: restart into the USB bootloader. Only as a whole line: a terminal that sends each key as it is typed sends
///   `b` as a packet of its own in the middle of other commands.
/// - `gen [id]`: play a generated track (`gen g3 st=techno s=2a c=60`; no id: a new random seed)
/// - `stop`, `tempo <bpm>`, `hash` (the running and the last finished track's event hash), `stats on|off`,
///   `clock on|off` (MIDI clock out on USB MIDI while a track plays), `follow on|off` (play to incoming MIDI clock)
/// - `dm …`: the drum machine (`drums::command`, SPEC §16.8)
pub(crate) async fn serial_in(rx: &mut Receiver<'static, board::UsbDriver>) -> ! {
    let mut buf = [0u8; 64];
    let mut line = [0u8; 128];
    let mut len = 0;
    loop {
        rx.wait_connection().await;
        while let Ok(n) = rx.read_packet(&mut buf).await {
            for &c in &buf[..n] {
                if c == b'\r' || c == b'\n' {
                    if len > 0 {
                        command(core::str::from_utf8(&line[..len]).unwrap_or("")).await;
                    }
                    len = 0;
                } else if len < line.len() {
                    line[len] = c;
                    len += 1;
                }
            }
        }
    }
}

async fn reboot() {
    let _ = write!(Out, "\r\n== rebooting into the USB bootloader\r\n");
    Timer::after_millis(100).await; // let the message go out
    crash::disarm();
    embassy_rp::rom_data::reset_to_usb_boot(0, 0);
}

/// `stop`: the generator and any file.
pub(crate) fn stop_all() {
    GEN_CMD.signal(GenCmd::Stop);
    // The generator through the font or the SID stops its own player after its track (`GenCmd::Stop`): stopped
    // here first, the player cleared SF_GEN while core 1's sequencer still ran, which then played the waiting bar on
    // the engines until the generator task's next look (up to 5 ms).
    if !crate::sf2_player::SF_GEN.load(Ordering::Acquire) {
        STOP_FILE.store(true, Ordering::Relaxed);
        PLAY_CMD.signal(PlayCmd::Stop);
    }
}

/// `panic` and button 1's short press: all sound off. Every voice of the synth engines (all parts) is cut and sustain
/// released (`EventKind::Panic`). Live MIDI through the font keeps playing, with its voices cut (CC 120, All Sound
/// Off, and CC 121 on all 16 channels); everything else that sounds stops as `stop` stops it: the generator (any
/// set), the file players, live MIDI through the SID (it has no all-sound-off), the drum machine.
pub(crate) fn panic_all() {
    send(EventKind::Panic);
    match ui_screen::playing() {
        Some(Source::LiveFont) => {
            for c in 0..16u8 {
                let _ = SF_LIVE_IN.try_send((0xB0 | c, 120, 0));
                let _ = SF_LIVE_IN.try_send((0xB0 | c, 121, 0));
            }
        }
        Some(_) => stop_all(),
        None => {}
    }
    let _ = write!(Out, "panic: all sound off\r\n");
}

/// `help`: the console's commands (the dispatchers `command`, `command_now`, `library_command`, `drums::command`,
/// `ui_screen::command`, `crash_command`, `key_command`), one group per line. SPEC §10 lists the same.
const HELP: &[&str] = &[
    "play:    gen [track id] | gen stop | gen kit [on|off|<kit>] | stop | panic | next | section | energy | style | len <bars> | tempo <40-240> | hash",
    "files:   ls [folder|archive] | play [file] | crc <file> | eject | usb [on|off]",
    "font:    sf [path|builtin|off|live|status|gen on|off|voices N]",
    "sid:     sid [status|gen on|off|live|midi on|off|chips 1|2|model 6581|8580]",
    "drums:   dm [status|kit <name>|kits|map <kit>|bank <file>|factory|user|pat <n>|chain <n>|off|tempo <bpm>|off|swing <%>|off|start|stop|next|fill|edit|pads|save]",
    "patches: patch <part> <bank> <slot> | save <part> <bank> <slot> | multi load [f]<n> | multi save <n> | multi delete <n> | multi list",
    "midi:    clock on|off | follow on|off",
    "audio:   spk [auto|on|off] | codec <page> <reg> [value] (hex)",
    "wifi:    wifi [status|scan|join|off] (join: the network in /synth.json) | wifi join SSID PASSWORD (no card)",
    "config:  config [show] | config get KEY | config set KEY VALUE | config save | config clear (settings in flash)",
    "net:     play http://… | radio [n] | net [ls [/server/folder]|play <path>|next|stats] (media servers, radio)",
    "show:    stats on|off | display on|off|auto|status | morse [off|errors|changes|on|all|wpm N|repeat S (s, default 60)] | version | help",
    "keys:    key <name>... | keys on|off|stats [clear]|idle N",
    "system:  sd [speed|writetest|spi|bus [24|1bit]|trace|nospi [off]] | psram [test] | stack [reset] | overlay | crash [clear|test ...] | gpio [n...] | b (bootloader)",
];

/// A path for the SD task: `/` at the start dropped (the card's root is implied); `None` if too long.
pub(crate) fn card_path(path: &str) -> Option<Path> {
    let mut name = Path::new();
    name.push_str(path.trim_start_matches('/')).ok().map(|()| name)
}

/// `play <path>`: false if the path is too long.
pub(crate) fn play_path(path: &str) -> bool {
    // A network stream (PLAN M8.23): `play http://…`.
    if path.starts_with("http://") || path.starts_with("https://") {
        let title = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
        netaudio::play_url(path, title);
        return true;
    }
    let Some(name) = card_path(path) else {
        return false;
    };
    // A streaming MP3 holds the SD task: stop it so the task takes this. The generator through the font or the SID
    // stops as `stop` stops it (`STOP_FILE` would end its player alone, and the synth engines took over until the
    // file's player stopped the generator).
    if crate::sf2_player::SF_GEN.load(Ordering::Acquire) {
        GEN_CMD.signal(GenCmd::Stop);
    } else {
        STOP_FILE.store(true, Ordering::Relaxed);
    }
    SD_CMD.signal(SdCmd::Play(name));
    true
}

/// `sf [path]`: false if the path is too long. An empty path: the font start-up would choose (`sd_font`).
pub(crate) fn load_font_path(path: &str) -> bool {
    let Some(name) = card_path(path) else {
        return false;
    };
    // Before STOP_FILE: the font's or SID's generator player ends on it, and the generator mustn't set the engines
    // up during the copy (`FONT_LOADING`).
    crate::sf2_player::FONT_LOADING.store(true, Ordering::Release);
    STOP_FILE.store(true, Ordering::Relaxed);
    SD_CMD.signal(SdCmd::Font(name));
    true
}

/// `sf off`.
pub(crate) fn font_off() {
    SF_LEN.store(0, Ordering::Release);
    SF_BIG.store(false, Ordering::Release);
    let _ = write!(Out, "sf: off (MIDI files play through the factory patches)\r\n");
}

/// `sf voices N`: false if out of range.
pub(crate) fn set_sf_voices(n: u8) -> bool {
    if !(1..=synth_core::sf2::synth::MAX_VOICES as u8).contains(&n) {
        return false;
    }
    SF_VOICES.store(n, Ordering::Relaxed);
    let _ = write!(Out, "sf: up to {n} voices (from the next file)\r\n");
    true
}

/// `sf gen on|off`.
/// `sid gen on|off`: the generator through the SID from its next start (`gen`).
pub(crate) fn sid_gen(on: bool) {
    SID_GEN_WANT.store(on, Ordering::Relaxed);
    if on {
        SF_GEN_WANT.store(false, Ordering::Relaxed);
    }
    let _ = write!(
        Out,
        "sid: the generator plays through {} from its next start (`gen`)\r\n",
        if on { "the SID" } else { "the synth engines" }
    );
}

/// `sid live`: USB MIDI in on the SID.
pub(crate) fn sid_live() {
    STOP_FILE.store(true, Ordering::Relaxed);
    PLAY_CMD.signal(PlayCmd::SidLive);
}

/// `sid chips 1|2`.
pub(crate) fn set_sid_chips(n: u8) {
    SID_CHIPS.store(n.clamp(1, 2), Ordering::Relaxed);
}

/// `sid model 6581|8580` (true: 8580).
pub(crate) fn set_sid_8580(on: bool) {
    SID_8580.store(on, Ordering::Relaxed);
}

pub(crate) fn sf_gen(on: bool) {
    SF_GEN_WANT.store(on, Ordering::Relaxed);
    if on {
        SID_GEN_WANT.store(false, Ordering::Relaxed);
    }
    let _ = write!(
        Out,
        "sf: the generator plays through {} from its next start (`gen`)\r\n",
        if on { "the loaded font" } else { "the synth engines" }
    );
}

/// `sf live`: false if no font is loaded.
pub(crate) fn sf_live() -> bool {
    if SF_LEN.load(Ordering::Relaxed) == 0 {
        return false;
    }
    STOP_FILE.store(true, Ordering::Relaxed);
    PLAY_CMD.signal(PlayCmd::SfLive);
    true
}

/// `spk auto|on|off` (0, 1, 2).
pub(crate) fn set_spk(mode: u8) {
    SPK_MODE.store(mode, Ordering::Relaxed);
}

async fn command(text: &str) {
    let text = text.trim();
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    // The commands that wait here; the rest in a function of their own (PLAN M8.26: inlined, their temporaries
    // added up in one ~1 KB frame under every console command).
    match word {
        "b" => reboot().await,
        "psram" if rest.trim() == "test" => psram_test().await,
        "patch" | "save" | "multi" => Apart(library_command(text)).await,
        "config" => Apart(settings::command(rest)).await,
        "gpio" => gpio_command(rest).await,
        // Waits for room in `OUT` (the list is about as long as the pipe).
        "help" => {
            for line in HELP {
                OUT.write_all(line.as_bytes()).await;
                OUT.write_all(b"\r\n").await;
            }
        }
        _ => command_now(text, word, rest),
    }
}

/// [`command`]'s commands that don't wait.
#[inline(never)]
fn command_now(text: &str, word: &str, rest: &str) {
    match word {
        "gen" if rest.trim().is_empty() => {
            // A new random seed (the cycle counter, mixed), in the style last picked.
            let id = fresh_id();
            GEN_CMD.signal(GenCmd::Play(id));
        }
        // The generator alone, whichever is running (engines, font or SID): files and the drum machine play on.
        "gen" if rest.trim() == "stop" => GEN_CMD.signal(GenCmd::Stop),
        "gen" if rest.trim_start().starts_with("kit") => {
            drums::gen_kit_command(rest.trim_start().trim_start_matches("kit"))
        }
        "gen" => match TrackId::parse(rest) {
            Some(id) if id.version == synth_core::generative::GEN_VERSION => GEN_CMD.signal(GenCmd::Play(id)),
            Some(id) => {
                let _ = write!(
                    Out,
                    "err version {} not supported (this is G{})\r\n",
                    id.version,
                    synth_core::generative::GEN_VERSION
                );
            }
            None => {
                let _ = write!(Out, "err not a track id: {rest} (e.g. gen g3 st=techno s=2a c=60)\r\n");
            }
        },
        "stop" => stop_all(),
        "panic" => panic_all(),
        "play" if rest.trim().is_empty() => PLAY_CMD.signal(PlayCmd::Demo),
        "play" => {
            if !play_path(rest.trim()) {
                let _ = write!(
                    Out,
                    "err play [path] (folders with /, long or 8.3 names; no path: the built-in demo)\r\n"
                );
            }
        }
        "wifi" => wifi::command(rest),
        "net" => netaudio::command(rest),
        "radio" => netaudio::radio(rest),
        // A DAC without a speaker, jack detection or registers (the Pico's PCM5100A) says so (`hal::AudioControl`).
        "codec" | "spk" if !crate::codec::controls(word) => {}
        "codec" => {
            // `codec P R [V]`, numbers in hex (`codec 0 43`, `codec 1 2e 0b`).
            let mut n = rest
                .split_whitespace()
                .map(|w| u8::from_str_radix(w.trim_start_matches("0x"), 16).ok());
            match (n.next().flatten(), n.next().flatten(), n.next()) {
                (Some(page), Some(reg), None) => CODEC_CMD.signal((page, reg, None)),
                (Some(page), Some(reg), Some(Some(v))) => CODEC_CMD.signal((page, reg, Some(v))),
                _ => {
                    let _ = write!(Out, "err codec <page> <reg> [value] (hex)\r\n");
                }
            }
        }
        "sf" => {
            let arg = rest.trim();
            let mut words = arg.split_whitespace();
            match (words.next(), words.next()) {
                (Some("off"), None) => font_off(),
                (Some("voices"), Some(n)) => {
                    if !n.parse::<u8>().is_ok_and(set_sf_voices) {
                        let _ = write!(Out, "err sf voices 1..{}\r\n", synth_core::sf2::synth::MAX_VOICES);
                    }
                }
                (Some("gen"), Some(onoff @ ("on" | "off"))) => sf_gen(onoff == "on"),
                (Some("live"), None) => {
                    if !sf_live() {
                        let _ = write!(Out, "sf: no SoundFont loaded (`sf` loads {SF_DEFAULT})\r\n");
                    }
                }
                (Some("status"), None) => {
                    let len = SF_LEN.load(Ordering::Relaxed);
                    let _ = write!(
                        Out,
                        "sf: {}, up to {} voices\r\n",
                        if SF_BIG.load(Ordering::Relaxed) {
                            "a big font on the card (cut down for each MIDI file or generated track)"
                        } else if len > 0 {
                            "a font is loaded"
                        } else {
                            "no font"
                        },
                        SF_VOICES.load(Ordering::Relaxed)
                    );
                    #[cfg(feature = "sounds")]
                    crate::sounds::report();
                }
                _ => {
                    if !load_font_path(arg) {
                        let _ = write!(Out, "err sf [path|off|status|voices N]\r\n");
                    }
                }
            }
        }
        "sid" => {
            let mut words = rest.split_whitespace();
            match (words.next(), words.next()) {
                (Some("gen"), Some(onoff @ ("on" | "off"))) => sid_gen(onoff == "on"),
                (Some("live"), None) => sid_live(),
                (Some("midi"), Some(onoff @ ("on" | "off"))) => {
                    SID_MIDI.store(onoff == "on", Ordering::Relaxed);
                    let _ = write!(
                        Out,
                        "sid: MIDI files play on {}\r\n",
                        if onoff == "on" {
                            "the SID"
                        } else {
                            "the synth or the font"
                        }
                    );
                }
                (Some("chips"), Some(n @ ("1" | "2"))) => set_sid_chips(if n == "1" { 1 } else { 2 }),
                (Some("model"), Some(m @ ("6581" | "8580"))) => set_sid_8580(m == "8580"),
                (None | Some("status"), None) => {}
                _ => {
                    let _ = write!(
                        Out,
                        "err sid [gen on|off|live|midi on|off|chips 1|2|model 6581|8580|status]\r\n"
                    );
                    return;
                }
            }
            let _ = write!(
                Out,
                "sid: {} chip(s), {:?}; generator {}, MIDI files {}{}\r\n",
                SID_CHIPS.load(Ordering::Relaxed),
                sid_model(),
                if SID_GEN_WANT.load(Ordering::Relaxed) {
                    "on the SID"
                } else {
                    "not on the SID"
                },
                if SID_MIDI.load(Ordering::Relaxed) {
                    "on the SID"
                } else {
                    "not on the SID"
                },
                if SID_LIVE.load(Ordering::Relaxed) {
                    "; live MIDI plays it"
                } else {
                    ""
                }
            );
        }
        "usb" => match rest.trim() {
            "on" => request_usb(true),
            "off" => request_usb(false),
            "" => {
                let on = USB_DISK.load(Ordering::Relaxed);
                let _ = write!(
                    Out,
                    "usb: the card is {}\r\n",
                    if on { "on USB (the PC's)" } else { "the board's" }
                );
            }
            _ => {
                let _ = write!(
                    Out,
                    "err usb [on|off] (lend the card to the PC as a drive, or take it back)\r\n"
                );
            }
        },
        "ls" => {
            // No folder: the start folder (`/synth` if the card has it, SPEC §14.4). Paths are from the card's root
            // either way, with or without a `/` at the start.
            let arg = rest.trim();
            let arg = if arg.is_empty() && HAS_START.load(Ordering::Relaxed) {
                START
            } else {
                arg
            };
            if let Some(path) = card_path(arg) {
                SD_CMD.signal(SdCmd::List(path));
            } else {
                let _ = write!(Out, "err ls [folder|archive] (a path up to 192 characters)\r\n");
            }
        }
        "psram" => {
            let id = PSRAM_ID.load(Ordering::Relaxed);
            if id == 0 {
                let _ = write!(
                    Out,
                    "psram: not found at start-up (no answer, or not an AP Memory chip)\r\n"
                );
            } else {
                let _ = write!(
                    Out,
                    "psram: manufacturer {:#04x}, KGD {:#04x}, 8 MB at 0x11000000\r\n",
                    id >> 8,
                    id & 0xFF
                );
            }
        }
        "crc" => {
            let mut name = Path::new();
            if !rest.trim().is_empty() && name.push_str(rest.trim()).is_ok() {
                SD_CMD.signal(SdCmd::Crc(name));
            } else {
                let _ = write!(Out, "err crc <path> (folders with /, long or 8.3 names)\r\n");
            }
        }
        "len" => match rest.trim().parse::<u32>() {
            Ok(n) => GEN_LEN.store(n, Ordering::Relaxed),
            _ => {
                let _ = write!(Out, "err len <bars> (0: whole tracks)\r\n");
            }
        },
        // The buttons' gen-mode actions (SPEC §13.11.2).
        "next" => GEN_CMD.signal(GenCmd::NewTrack(fresh_seed())),
        "section" => GEN_CMD.signal(GenCmd::NextSection),
        "energy" => GEN_CMD.signal(GenCmd::Energy),
        "style" => GEN_CMD.signal(GenCmd::NextStyle),
        "tempo" => match rest.trim().parse::<u32>() {
            Ok(bpm) if (40..=240).contains(&bpm) => send(EventKind::Seq(SeqEvent::Tempo(bpm * 100))),
            _ => {
                let _ = write!(Out, "err tempo 40..240\r\n");
            }
        },
        "spk" => match rest.trim() {
            "" => SPK_REPORT.store(true, Ordering::Relaxed),
            "auto" => set_spk(0),
            "on" => set_spk(1),
            "off" => set_spk(2),
            _ => {
                let _ = write!(Out, "err spk [auto|on|off]\r\n");
            }
        },
        "stats" => STATS_ON.store(rest.trim() != "off", Ordering::Relaxed),
        // Core 0's stack peak: `stack` prints it, `stack reset` measures it again from now (PLAN M8.12).
        "overlay" => {
            let (at, len) = overlay::region();
            let _ = write!(
                Out,
                "overlay: {len} bytes at {at:#010x}, loaded {:?}, {} loads; members",
                overlay::loaded(),
                overlay::loads()
            );
            for m in Member::ALL {
                let _ = write!(Out, " {m:?} {}", overlay::size(m));
            }
            let _ = write!(Out, "\r\n");
        }
        "stack" => {
            if rest.trim() == "reset" {
                paint_core0_stack_below(256);
            }
            let (used, room) = core0_stack();
            let _ = write!(Out, "stack: core 0 peak {used} of {room} bytes\r\n");
        }
        "crash" => crash_command(rest.trim()),
        #[cfg(feature = "storage-sd")]
        "sd" => match rest.trim() {
            "" => SD_CMD.signal(SdCmd::Card(CardCmd::Info)),
            "speed" => SD_CMD.signal(SdCmd::Card(CardCmd::Speed)),
            "writetest" => SD_CMD.signal(SdCmd::Card(CardCmd::WriteTest)),
            "spi" => SD_CMD.signal(SdCmd::Card(CardCmd::Spi)),
            "bus" => SD_CMD.signal(SdCmd::Card(CardCmd::Bus(0))),
            "bus 24" => SD_CMD.signal(SdCmd::Card(CardCmd::Bus(2))),
            "bus 1bit" => SD_CMD.signal(SdCmd::Card(CardCmd::Bus(3))),
            "trace" => {
                let mut line: heapless::String<400> = heapless::String::new();
                let _ = write!(line, "sd trace:");
                let _ = pico2plus_synth_firmware::drivers::sdio::write_trace(&mut line);
                let _ = write!(Out, "{line}\r\n");
            }
            "nospi" | "nospi on" => pico2plus_synth_firmware::drivers::sd::NO_SPI.store(true, Ordering::Relaxed),
            "nospi off" => pico2plus_synth_firmware::drivers::sd::NO_SPI.store(false, Ordering::Relaxed),
            _ => {
                let _ = write!(
                    Out,
                    "err sd [speed|writetest|spi|bus [24|1bit]|trace|nospi [off]] (writetest: /SDTEST.BIN on FAT, else the empty gap before the partition)\r\n"
                );
            }
        },
        #[cfg(feature = "storage-sd")]
        "eject" => eject(),
        "version" => {
            let _ = write!(Out, "pico2plus-synth {}\r\n", pico2plus_synth_firmware::VERSION);
            #[cfg(feature = "sounds")]
            crate::sounds::report();
            #[cfg(feature = "auto")]
            {
                board::print_detection(&mut Out);
                board::print_probes(&mut Out);
            }
            #[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
            crate::buttons::print_held_at_start(&mut Out);
        }
        "key" => key_command(rest),
        #[cfg(feature = "usb-host")]
        "keys" => match rest.trim() {
            "stats" => board::Keyboard::write_stats(&mut Out, false),
            "stats clear" => board::Keyboard::write_stats(&mut Out, true),
            r if r.starts_with("idle ") => match r[5..].trim().parse::<u8>() {
                Ok(n) => board::Keyboard::set_idle(n),
                Err(_) => {
                    let _ = write!(Out, "err keys idle N (report every N x 4 ms, 0 = on changes only)\r\n");
                }
            },
            r => board::Keyboard::set_echo(r != "off"),
        },
        "display" => ui_screen::command(rest),
        "morse" => morse_led::command(rest),
        "dm" => drums::command(rest),
        "follow" => send(EventKind::SetParam {
            part: 0,
            id: ids::MASTER_CLOCK_SOURCE,
            value: if rest.trim() == "off" { 0.0 } else { 1.0 },
        }),
        "clock" => send(EventKind::SetParam {
            part: 0,
            id: ids::MASTER_CLOCK_OUT,
            value: if rest.trim() == "off" { 0.0 } else { 1.0 },
        }),
        "hash" => {
            let _ = write!(
                Out,
                "hash: playing {:08x}; last finished track s={:08x}: {:08x}\r\n",
                GEN_HASH.load(Ordering::Relaxed),
                GEN_LAST_SEED.load(Ordering::Relaxed),
                GEN_LAST_HASH.load(Ordering::Relaxed)
            );
        }
        _ => {
            let _ = write!(Out, "err unknown command: {text} (`help` lists the commands)\r\n");
        }
    }
}

/// `gpio [n…]`: each GPIO's registers (`gpio_diag`), one line each; none given, every GPIO 0–47. Waits for room in
/// `OUT` before each line (48 lines are ~7 KB, `OUT` 1 KB), so nothing is dropped and no line buffer is kept.
async fn gpio_command(rest: &str) {
    use pico2plus_synth_firmware::gpio_diag::{LAST, write_gpio};
    let all = rest.trim().is_empty();
    let mut words = rest.split_ascii_whitespace();
    let mut next = 0u8;
    loop {
        let n = if all {
            if next > LAST {
                break;
            }
            next += 1;
            next - 1
        } else {
            match words.next().map(str::parse::<u8>) {
                None => break,
                Some(Ok(n)) if n <= LAST => n,
                Some(_) => {
                    let _ = write!(Out, "err gpio [n...] (0-{LAST})\r\n");
                    continue;
                }
            }
        };
        while OUT.free_capacity() < 256 {
            Timer::after_millis(2).await;
        }
        write_gpio(&mut Out, n);
    }
}

/// The stats once a second (SPEC §3.5).
pub(crate) async fn console() -> ! {
    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        ticker.next().await;
        crash::alive();
        if !STATS_ON.load(Ordering::Relaxed) {
            continue;
        }
        let last = STATS.cycles_last.load(Ordering::Relaxed);
        let worst = STATS.take_cycles_max();
        let _ = write!(
            Out,
            "stats: load core 1 {}% (worst {}%), core 0 worst {}%, core 1 waited worst {}%, voices {}, parts {:08b}, underruns {}, events dropped {}, program requests dropped {}, non-finite {}, \
             blocks {}, core 1 stack {} of {} bytes, core 0 stack {} of {} bytes\r\n",
            u64::from(last) * 100 / u64::from(BUDGET),
            u64::from(worst) * 100 / u64::from(BUDGET),
            u64::from(STATS.core0_cycles_max.swap(0, Ordering::Relaxed)) * 100 / u64::from(BUDGET),
            u64::from(STATS.wait_cycles_max.swap(0, Ordering::Relaxed)) * 100 / u64::from(BUDGET),
            STATS.voices_active.load(Ordering::Relaxed),
            STATS.part_activity.load(Ordering::Relaxed),
            STATS.underruns.load(Ordering::Relaxed),
            STATS.events_dropped.load(Ordering::Relaxed),
            REQUESTS_DROPPED.load(Ordering::Relaxed),
            STATS.non_finite.load(Ordering::Relaxed),
            STATS.blocks.load(Ordering::Relaxed),
            core1_stack_used(),
            CORE1_STACK_SIZE,
            core0_stack().0,
            core0_stack().1,
        );
        ui_screen::print_stats();
    }
}

/// The console's crash line (at start-up and `crash`).
pub(crate) fn print_crash(crashes: u32, last: Option<&crash::Record>) {
    let early = crash::early();
    let _ = write!(
        Out,
        "crash: {crashes} since power-on, {} early in a row",
        early.in_a_row
    );
    if early.bootloader > 0 {
        let _ = write!(
            Out,
            "; {} early crashes in a row entered the USB bootloader {}x",
            crash::EARLY_LIMIT,
            early.bootloader
        );
    }
    if let Some(e) = early.last {
        let _ = write!(Out, " (the last early crash: {e})");
    }
    let _ = write!(Out, "; last: ");
    match last {
        Some(rec) => {
            let _ = write!(Out, "{rec} (`crash clear` forgets it)\r\n");
        }
        None => {
            let _ = write!(Out, "none\r\n");
        }
    }
}

/// The last crash on the menu's status line for a minute after start-up (PLAN M8.12).
#[embassy_executor::task]
pub(crate) async fn show_crash_task() {
    Timer::after_secs(3).await;
    for _ in 0..12 {
        // Read from the record each time, not kept across the waits: the task's pool is SRAM (PLAN M8.26, pass 2:
        // 728 → 72 bytes). The same record until a crash resets the board; `crash clear` ends the display early.
        match crash::last().1 {
            Some(rec) => ui_screen::menu_error(format_args!("crash: {rec}")),
            None => return,
        }
        Timer::after_secs(5).await;
    }
}

/// `crash test core1|core1 panic`: core 1 hangs (1) or panics (2) at its next buffer.
pub(crate) static CORE1_CRASH_TEST: AtomicU8 = AtomicU8::new(0);

/// `crash test stack`: recurses with 512-byte frames until core 0's stack limit trips.
#[inline(never)]
fn stack_bomb(depth: u32) -> u32 {
    let mut frame = [0u8; 512];
    frame[0] = depth as u8;
    let frame = core::hint::black_box(frame);
    if depth < u32::MAX {
        stack_bomb(depth + 1).wrapping_add(u32::from(frame[1]))
    } else {
        0
    }
}

/// `crash [clear|test panic|stack|hang|irq|core1|core1 panic|early|early hang|usb]` (PLAN M8.12). Kept: they prove the crash records
/// still work (and only do harm when typed).
fn crash_command(arg: &str) {
    match arg {
        "" => {
            let (crashes, last) = crash::last();
            print_crash(crashes, last.as_ref());
        }
        "clear" => {
            crash::clear();
            crash::clear_early();
            morse_led::clear_error(ErrorWord::Crash);
            let _ = write!(Out, "crash: cleared\r\n");
        }
        "test panic" => panic!("crash test (console)"),
        // Every start-up crashes (panics or hangs) until the safety net starts the USB bootloader.
        "test early" => crash::start_early_test(crash::EARLY_TEST_PANIC),
        "test early hang" => crash::start_early_test(crash::EARLY_TEST_HANG),
        // Every start-up leaves USB idle until the USB guard's trips start the USB bootloader (with a host only).
        "test usb" => crash::start_early_test(crash::EARLY_TEST_USB),
        "test stack" => {
            let _ = core::hint::black_box(stack_bomb(0));
        }
        // Thread mode stuck (interrupts still run): the watchdog after `CORE0_GRACE_MS` + its timeout.
        "test hang" => loop {
            cortex_m::asm::nop();
        },
        _ if arg.starts_with("stack-limit ") => match arg["stack-limit ".len()..].trim().parse::<usize>() {
            Ok(bytes) => {
                crash::set_core0_stack_room(bytes);
                let _ = write!(
                    Out,
                    "crash: core 0's stack may use {} bytes until restarted\r\n",
                    core0_stack().1
                );
            }
            Err(_) => {
                let _ = write!(Out, "err crash stack-limit <bytes>\r\n");
            }
        },
        "test core1" => CORE1_CRASH_TEST.store(1, Ordering::Relaxed),
        "test core1 panic" => CORE1_CRASH_TEST.store(2, Ordering::Relaxed),
        // Interrupts off too: nothing feeds the watchdog.
        "test irq" => {
            cortex_m::interrupt::disable();
            loop {
                cortex_m::asm::nop();
            }
        }
        // A call into an overlay member that isn't loaded (PLAN M8.22): caught by the entry check (a panic record),
        // or, jumping past the check into the region where no member's code is, by `udf` (a HardFault record).
        "test overlay" => {
            let other = if overlay::loaded() == Some(Member::Sid) {
                Member::Mod
            } else {
                Member::Sid
            };
            overlay::check(other);
            let _ = write!(Out, "crash: the overlay check let {other:?} through\r\n");
        }
        "test overlay jump" => {
            let (at, len) = overlay::region();
            let used = overlay::loaded().map_or(0, overlay::size);
            if len < used + 4 {
                let _ = write!(
                    Out,
                    "crash: the loaded member fills the overlay; load a smaller one first\r\n"
                );
                return;
            }
            // SAFETY: none: a deliberate jump into `udf` past the loaded member, to test the crash record.
            let f: extern "C" fn() = unsafe { core::mem::transmute((at + len - 4) | 1) };
            f();
        }
        _ => {
            let _ = write!(
                Out,
                "err crash [clear|stack-limit N|test panic|stack|hang|irq|core1|core1 panic|early|early hang|overlay [jump]]\r\n"
            );
        }
    }
}

/// `key NAME...`: presses keys on the menu as the USB keyboard would (`key down down enter`). Names: up, down,
/// left, right, pgup, pgdn, home, end, enter, esc, bs, tab, f12, space, or a single character.
fn key_command(arg: &str) {
    use synth_core::ui::keys::{Key, Mods};
    for name in arg.split_whitespace() {
        let key = match name {
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "pgup" => Key::PageUp,
            "pgdn" => Key::PageDown,
            "home" => Key::Home,
            "end" => Key::End,
            "enter" => Key::Enter,
            "esc" => Key::Escape,
            "bs" => Key::Backspace,
            "tab" => Key::Tab,
            "f12" => Key::F12,
            "space" => Key::Char(b' '),
            c if c.len() == 1 => Key::Char(c.as_bytes()[0]),
            _ => {
                let _ = write!(
                    Out,
                    "err key {name}: up down left right pgup pgdn home end enter esc bs tab f12 space or a character\r\n"
                );
                return;
            }
        };
        if KEY_PRESSES.try_send((key, Mods::default())).is_err() {
            let _ = write!(Out, "err key: the menu's key queue is full\r\n");
            return;
        }
    }
}

/// Writes a line to the console, waiting for room (a long listing would overflow `Out`).
#[cfg(feature = "storage-sd")]
pub(crate) async fn say(line: &str) {
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        let n = OUT.write(rest).await;
        rest = rest.get(n..).unwrap_or(&[]);
    }
}

#[embassy_executor::task]
pub(crate) async fn console_task() {
    console().await;
}

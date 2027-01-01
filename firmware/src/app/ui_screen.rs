// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The display and the menu on core 0 (SPEC §14.4–§14.7, PLAN M8.17, M8.19): the status lines about 10 times a
//! second and the menu on each key, load shedding (§14.6) with its console messages, and the menu's actions mapped
//! to what the console does (the same signals and functions as `console`).

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_futures::select::{Either3, select3};
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker};
use heapless::String;
use pico2plus_synth_firmware::hal::TextDisplay;
use synth_core::generative::arrange::SectionKind;
use synth_core::generative::style::StyleId;
use synth_core::ui::keys::{Key, Mods};
use synth_core::ui::menu::CardState;
#[cfg(feature = "storage-sd")]
use synth_core::ui::menu::PATH_MAX;
use synth_core::ui::menu::{
    Action, DisplayMode, ListKind, MAX_ENTRIES, Menu, NAME_MAX, NetPage, PauseMode, START, Setting, Source,
    SpeakerMode, Status,
};
use synth_core::ui::text::{ROWS, TextScreen};

use crate::{
    audio::BLOCKS, audio::BUDGET, audio::PCM_LATE, audio::PCM_ON, audio::STATS, codec::SPK_MODE, console::Out,
    generator::GEN_BAR, generator::GEN_BARS, generator::GEN_BPM, generator::GEN_CMD, generator::GEN_ON,
    generator::GEN_SEED, generator::GenCmd, generator::SECTION, generator::STYLE_PICK, player::MIDI_PLAYING,
    player::MP3_STREAMING, player::PAUSE_HELD, player::PLAYER_PAUSED, sd::SD_CMD, sd::SdCmd, sf2_player::SF_BIG,
    sf2_player::SF_GEN, sf2_player::SF_LEN, sf2_player::SF_LIVE, sf2_player::SF_VOICES,
};

/// Core 0's share of the voices (the doorbell interrupt, D-16): its worst buffer (cycles) since the task last looked.
/// Written by core 1 next to `STATS.core0_cycles_max`, which the console resets on its own schedule.
pub static CORE0_WORST: AtomicU32 = AtomicU32::new(0);
/// The file players on core 0: the most cycles one block took to render since the task last looked.
pub static PLAYER_WORST: AtomicU32 = AtomicU32::new(0);
/// The file players' cycles and blocks rendered since the task last looked (their mean load).
pub static PLAYER_CYCLES: AtomicU32 = AtomicU32::new(0);
pub static PLAYER_BLOCKS: AtomicU32 = AtomicU32::new(0);
/// The playing file player keeps a deep ring (tens of ms or more ahead): a slow block is absorbed by it, so its load
/// is its mean, not its slowest block (a SoundFont's first notes take one block up to ~700 % of its time,
/// on 45 % on average, which showed as "core 0 100 %+" though the ring never ran low).
pub static PLAYER_DEEP: AtomicBool = AtomicBool::new(false);

/// *Display* (§14.6), set by `display on|off|auto|status` or the menu: 0 auto, 1 on, 2 off, 3 status (shed as auto;
/// the menu is shown only while open anyway).
static MODE: AtomicU8 = AtomicU8::new(AUTO);
const AUTO: u8 = 0;
const ON: u8 = 1;
const OFF: u8 = 2;
const STATUS: u8 = 3;
/// *Pause for menu* (D-20): 0 off, 1 when needed (default), 2 always.
static PAUSE_MODE: AtomicU8 = AtomicU8::new(1);
/// Blank when core 0's worst block in the last 0.5 s is over this (%), or a block was late; show again after 2 s
/// under `SHOW_PCT`.
const BLANK_PCT: u32 = 90;
const SHOW_PCT: u32 = 75;
const WINDOW_TICKS: usize = 5;
const CALM_TICKS: u32 = 20;
/// The tick (ms).
const TICK_MS: u64 = 100;
/// A key keeps the display on (not shed, not `off`) this long (ms) while the menu is closed; open, it stays on.
const AWAKE_MS: u32 = 10_000;
/// The scan-out was started.
static STARTED: AtomicBool = AtomicBool::new(false);
/// Draw again now (a listing came in, an error was reported).
static REDRAW: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// The menu and the names it shows. Core 0's thread mode only, never an interrupt, so it lives in `.psram_bss`
/// (D-20, PLAN M8.13): written once by `ui_screen_task` (spawned only with the PSRAM up), `UI_READY` after.
struct Ui {
    menu: Menu,
    /// The file played last (the last part of its path) and the SoundFont loaded last.
    file: String<NAME_MAX>,
    font: String<NAME_MAX>,
}

const UI_INIT: Ui = Ui {
    menu: Menu::new(),
    file: String::new(),
    font: String::new(),
};

#[unsafe(link_section = ".psram_bss")]
static mut UI: MaybeUninit<Ui> = MaybeUninit::uninit();
static UI_READY: AtomicBool = AtomicBool::new(false);

/// Runs `f` on the menu's state, if it is there yet. Every user (this task, the SD task) runs on core 0's executor
/// and calls this synchronously (no `await` inside), so the borrows never overlap.
fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    if !UI_READY.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: written before UI_READY was set; only core 0's thread mode uses it, one synchronous borrow at a time
    // (see above).
    Some(f(unsafe { (*addr_of_mut!(UI)).assume_init_mut() }))
}

/// Something takes the menu's keys and `Escape` goes back from it: the menu is open, or the drum machine's grid
/// editor or Pads mode is (the one-button layout's double: back there, else the status again; SPEC §15.5).
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
pub fn menu_open() -> bool {
    with_ui(|ui| ui.menu.is_open()).unwrap_or(false) || crate::drums::editing() || crate::drums::pads_mode()
}

/// The menu takes the keys (not the grid editor or Pads mode) and its bar is on a row that takes Left/Right: the
/// GFX Pack's A/B long step the value there instead of paging (`Menu::steps_here`, SPEC §15.5).
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
pub fn menu_steps() -> bool {
    !crate::drums::editing() && !crate::drums::pads_mode() && with_ui(|ui| ui.menu.steps_here()).unwrap_or(false)
}

/// A folder entry's name for the menu: cut at one byte over `NAME_MAX` (the menu shows it cut and won't open it).
pub struct Name(String<{ NAME_MAX + 1 }>);

impl Name {
    pub fn new() -> Self {
        Name(String::new())
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl core::fmt::Write for Name {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for c in s.chars() {
            if self.0.push(c).is_err() {
                break;
            }
        }
        Ok(())
    }
}

/// The SD task: lists a folder (`path`, relative to the card's root) into the menu. `list` gets a function to call
/// with each entry (name, folder?).
#[cfg(feature = "storage-sd")]
pub fn list_into<T, E>(path: &str, list: impl FnOnce(&mut dyn FnMut(&str, bool)) -> Result<T, E>) -> Result<(), E> {
    let r = with_ui(|ui| {
        let m = &mut ui.menu;
        let mut at: String<PATH_MAX> = String::new();
        let _ = at.push('/');
        let _ = at.push_str(path);
        let kind = m.list_kind();
        m.begin_listing(&at, kind);
        let r = list(&mut |name, dir| m.add(name, dir));
        m.end_listing();
        r
    });
    REDRAW.signal(());
    match r {
        Some(Err(e)) => Err(e),
        _ => Ok(()),
    }
}

/// The Wi-Fi task: a *Network* folder (PLAN M8.23), or `page` of it (PLAN M8.34), into the menu. `fill` gets a
/// function to call with each entry (name, folder?, playable?); one that is neither is listed greyed.
pub fn net_listing(path: &str, page: NetPage, fill: impl FnOnce(&mut dyn FnMut(&str, bool, bool))) {
    with_ui(|ui| {
        let m = &mut ui.menu;
        m.begin_listing(path, ListKind::Net);
        fill(&mut |name, dir, playable| {
            if dir || playable {
                m.add(name, dir);
            } else {
                m.add_greyed(name);
            }
        });
        m.net_page(page);
        m.end_listing();
    });
    REDRAW.signal(());
}

/// The card as `set_card` was last told (0 in, 1 out, 2 ejected): `sync_settings` gives it to the menu when the menu
/// wasn't there yet (the card watch's and the no-card task's first word come before the menu task's start).
static CARD: AtomicU8 = AtomicU8::new(0);

fn card_state() -> CardState {
    match CARD.load(Ordering::Relaxed) {
        1 => CardState::Out,
        2 => CardState::Ejected,
        _ => CardState::In,
    }
}

/// The card went or came back (PLAN M8.21): the menu's file list empties and says why, or (a list showing) is read
/// again. The no-card task says `Out` once.
pub fn set_card(state: CardState) {
    let k = match state {
        CardState::In => 0,
        CardState::Out => 1,
        CardState::Ejected => 2,
    };
    CARD.store(k, Ordering::Relaxed);
    if let Some(Some(Action::List(path))) = with_ui(|ui| ui.menu.set_card(state)) {
        match crate::console::card_path(&path) {
            Some(p) => SD_CMD.signal(SdCmd::Browse(p)),
            None => with_ui(|ui| ui.menu.end_listing()).unwrap_or(()),
        }
    }
    REDRAW.signal(());
}

/// The Wi-Fi task joined, or radio stations were set: an empty *Network* top on show is listed again.
pub fn net_relist() {
    if let Some(Some(Action::NetList(path))) = with_ui(|ui| ui.menu.net_relist()) {
        crate::netaudio::menu_list(&path, 0, MAX_ENTRIES as u32, false);
    }
}

/// Draw again soon (the drum machine's kit or bank changed).
pub fn redraw_soon() {
    REDRAW.signal(());
}

/// The menu waits for a listing that won't come (the card is busy or lent): stop waiting.
pub fn end_listing() {
    with_ui(|ui| ui.menu.end_listing());
    REDRAW.signal(());
}

/// A failure the menu shows on its status line for 5 s (as well as the console line the caller prints).
pub fn menu_error(args: core::fmt::Arguments) {
    with_ui(|ui| {
        let mut msg = Name::new();
        let _ = msg.write_fmt(args);
        ui.menu.error(msg.as_str());
    });
    REDRAW.signal(());
}

/// The last part of `path`, for the status lines.
fn last_part(path: &str, to: &mut String<NAME_MAX>) {
    to.clear();
    let name = path.rsplit('/').next().unwrap_or(path);
    for c in name.chars() {
        if to.push(c).is_err() {
            break;
        }
    }
}

/// The SD task: a file is about to play.
pub fn set_file_name(path: &str) {
    with_ui(|ui| last_part(path, &mut ui.file));
}

/// The SoundFont source the menu asked for with the built-in font (`Action::LoadBuiltinFont`): 1 the generator, 2 live
/// MIDI, 0 none. Started by `after_builtin_font` once the font is in.
#[cfg(feature = "sounds")]
static START_AFTER_FONT: AtomicU8 = AtomicU8::new(0);

/// `sounds::load_font`, done (`loaded`: the font is in): the SoundFont source the menu asked for with it, if any.
#[cfg(feature = "sounds")]
pub(crate) fn after_builtin_font(loaded: bool) {
    let s = match START_AFTER_FONT.swap(0, Ordering::Relaxed) {
        1 => Source::GenFont,
        2 => Source::LiveFont,
        _ => return,
    };
    if loaded {
        start_font_source(s);
    }
}

/// The menu's Start of a SoundFont source (the generator through the font, or live MIDI).
fn start_font_source(s: Source) {
    if s == Source::GenFont {
        // A big font (over the PSRAM) too: each track gets the samples it plays (PLAN M8.11).
        if SF_LEN.load(Ordering::Relaxed) == 0 && !SF_BIG.load(Ordering::Relaxed) {
            menu_error(format_args!("no SoundFont loaded"));
            return;
        }
        crate::console::sf_gen(true);
        GEN_CMD.signal(GenCmd::Play(crate::generator::fresh_id()));
    } else if !crate::console::sf_live() {
        menu_error(format_args!("no SoundFont loaded"));
    }
}

/// The SD task: a SoundFont is about to load.
#[cfg(feature = "storage-sd")]
pub fn set_font_name(path: &str) {
    with_ui(|ui| last_part(path, &mut ui.font));
}

/// The display (the board's, through `hal::TextDisplay`).
const DISPLAY: crate::board::Display = crate::board::DISPLAY;

/// Starts the scan-out (the board's `DisplayParts::start`); false if this clock setting has no display.
pub fn start(display: crate::board::DisplayParts) -> bool {
    let ok = display.start();
    STARTED.store(ok, Ordering::Relaxed);
    ok
}

/// Console `display on|off|auto|status`.
pub fn command(arg: &str) {
    let mode = match arg.trim() {
        "auto" => AUTO,
        "on" => ON,
        "off" => OFF,
        "status" => STATUS,
        _ => {
            let _ = write!(Out, "err display on|off|auto|status\r\n");
            return;
        }
    };
    if !STARTED.load(Ordering::Relaxed) {
        let _ = write!(
            Out,
            "err display: not running (system clock not a multiple of 48 MHz?)\r\n"
        );
        return;
    }
    MODE.store(mode, Ordering::Relaxed);
}

/// The console's `stats`, once a second: the scan-out's counters (frames, late rows, the slowest row, the share of
/// core 0 the drawing interrupt took).
pub fn print_stats() {
    if !STARTED.load(Ordering::Relaxed) {
        return;
    }
    let _ = write!(Out, "display: ");
    DISPLAY.write_stats(&mut Out);
    let _ = write!(Out, "\r\n");
}

/// Blanks or shows the display, saying so on the console if that changes anything.
fn set_blank(on: bool, core0_pct: u32) {
    if DISPLAY.blanked() == on {
        return;
    }
    DISPLAY.blank(on);
    if on {
        let _ = write!(Out, "display: blanked (core 0 {core0_pct} %)\r\n");
    } else {
        let _ = write!(Out, "display: on\r\n");
    }
}

/// What plays, as far as the firmware's flags tell.
pub fn playing() -> Option<Source> {
    if crate::sid_player::SID_GEN.load(Ordering::Relaxed) {
        Some(Source::GenSid)
    } else if crate::sid_player::SID_LIVE.load(Ordering::Relaxed) {
        Some(Source::LiveSid)
    } else if SF_GEN.load(Ordering::Relaxed) {
        Some(Source::GenFont)
    } else if GEN_ON.load(Ordering::Relaxed) {
        Some(Source::GenEngines)
    } else if SF_LIVE.load(Ordering::Relaxed) {
        Some(Source::LiveFont)
    } else if crate::drums::PLAYING.load(Ordering::Relaxed) {
        Some(Source::Drums)
    } else if crate::netaudio::PLAYING.load(Ordering::Relaxed) {
        Some(Source::Network)
    } else if MIDI_PLAYING.load(Ordering::Relaxed) || PCM_ON.load(Ordering::Relaxed) {
        Some(Source::File)
    } else {
        None
    }
}

/// The Morse task (UI-13): what plays, the style, the name and the menu's line, fed to its announcer; whether that
/// queued something to send now. The names are the menu's (borrowed for the call, nothing copied); without the menu
/// (no PSRAM) only the mode and style.
pub fn morse_status(announcer: &mut synth_core::ui::announce::Announcer) -> bool {
    use synth_core::ui::morse::Mode;
    let playing = playing();
    let mode = if crate::sd::USB_DISK.load(Ordering::Relaxed) {
        Mode::UsbDrive
    } else {
        match playing {
            // A media server's track is `N`; a station (or a plain http:// address) `R` (SPEC §15.6).
            Some(Source::Network) if crate::netaudio::SERVER_TRACK.load(Ordering::Relaxed) => Mode::Network,
            Some(Source::Network) => Mode::Radio,
            p => p.map_or(Mode::Idle, Mode::from_source),
        }
    };
    let style = playing
        .filter(|s| s.is_generator())
        .and_then(|_| StyleId::ALL.get(usize::from(STYLE_PICK.load(Ordering::Relaxed))))
        .map(|s| s.key());
    let mut fresh = None;
    with_ui(|ui| {
        let name = match playing {
            Some(Source::File | Source::Network) => Some(ui.file.as_str()),
            Some(Source::GenFont | Source::LiveFont) => Some(ui.font.as_str()),
            _ => None,
        };
        fresh = Some(announcer.update(&synth_core::ui::announce::Status {
            mode,
            style,
            name: name.filter(|n| !n.is_empty()),
            menu_item: ui.menu.morse_item(),
        }));
    });
    fresh.unwrap_or_else(|| {
        announcer.update(&synth_core::ui::announce::Status {
            mode,
            style,
            name: None,
            menu_item: None,
        })
    })
}

fn now_ms() -> u32 {
    embassy_time::Instant::now().as_millis() as u32
}

/// The firmware's settings, so the menu shows what the console set too.
fn sync_settings(m: &mut Menu) {
    let display = match MODE.load(Ordering::Relaxed) {
        ON => DisplayMode::On,
        OFF => DisplayMode::Off,
        STATUS => DisplayMode::Status,
        _ => DisplayMode::Auto,
    };
    let pause = match PAUSE_MODE.load(Ordering::Relaxed) {
        0 => PauseMode::Off,
        2 => PauseMode::Always,
        _ => PauseMode::WhenNeeded,
    };
    let speaker = match SPK_MODE.load(Ordering::Relaxed) {
        0 => SpeakerMode::Auto,
        1 => SpeakerMode::On,
        _ => SpeakerMode::Off,
    };
    m.set_setting(Setting::Display(display));
    m.set_setting(Setting::PauseForMenu(pause));
    m.set_setting(Setting::FontVoices(SF_VOICES.load(Ordering::Relaxed)));
    m.set_setting(Setting::Speaker(speaker));
    m.set_setting(Setting::SidChips(crate::sid_player::SID_CHIPS.load(Ordering::Relaxed)));
    m.set_setting(Setting::Sid8580(crate::sid_player::SID_8580.load(Ordering::Relaxed)));
    m.set_setting(Setting::Morse(crate::morse_led::level()));
    m.set_morse_lamp(crate::board::morse_lamp());
    // Told before the menu was there (no list shows yet: nothing to read again).
    if m.card() != card_state() {
        let _ = m.set_card(card_state());
    }
}

/// The screen `redraw` draws before copying what changed (PLAN M8.26: on the stack it was 2.4 KB under every redraw),
/// in the PSRAM: zeroed with `.psram_bss` (plain bytes: valid), used only by `redraw` (this task, with the PSRAM up).
#[unsafe(link_section = ".psram_bss")]
static mut DRAFT: MaybeUninit<TextScreen> = MaybeUninit::uninit();

/// Draws the menu and status lines into a draft and copies the rows that changed onto the screen (never clearing
/// it, so the scan-out doesn't see a blank row for a frame). Not inlined: its frame stays out of the task's future.
#[inline(never)]
fn redraw(status: &Status) {
    // SAFETY: see DRAFT; one borrow at a time (core 0's thread mode, no await while it is held).
    let draft = unsafe { (*addr_of_mut!(DRAFT)).assume_init_mut() };
    // A small display (the GFX Pack's 21 × 8 LCD) gets the menu, the grid editor and Pads mode laid out for it
    // (PLAN M10.3).
    let small = DISPLAY.cols() < synth_core::ui::text::COLS;
    // The drum machine's grid editor or Pads mode has the screen while it is open (SPEC §16.9, §16.13).
    let drawn = crate::drums::edit_draw(draft, small)
        || crate::drums::pads_draw(draft, small)
        || with_ui(|ui| {
            // The network's state, for the empty *Network* top's reason.
            if ui.menu.is_open() {
                crate::wifi::net_state(ui.menu.net_state_mut());
            }
            if small {
                ui.menu.draw_small(status, draft);
            } else {
                ui.menu.draw(status, draft);
            }
        })
        .is_some();
    if !drawn {
        return;
    }
    // SAFETY: the one place on core 0 that writes the screen (tearing with the scan-out accepted).
    let screen = unsafe { DISPLAY.screen() };
    for r in 0..ROWS {
        if screen.colours[r] != draft.colours[r] {
            screen.colours[r] = draft.colours[r];
        }
        if screen.cells[r] != draft.cells[r] {
            screen.cells[r] = draft.cells[r];
        }
    }
}

/// Late blocks so far: the file players' ring running dry, and the codec's.
fn late_now() -> u32 {
    PCM_LATE
        .load(Ordering::Relaxed)
        .wrapping_add(STATS.underruns.load(Ordering::Relaxed))
}

/// The task's state between events.
struct Screen {
    /// Core 0's load (%) over the last `WINDOW_TICKS` ticks, the worst of them, the last.
    window: [u32; WINDOW_TICKS],
    tick: usize,
    worst: u32,
    pct: u32,
    /// Shed by load, and the ticks it has been calm since.
    shed: bool,
    calm: u32,
    late_seen: u32,
    late_total: u32,
    /// A key keeps the display on until then (ms).
    awake_until: u32,
    /// The last key woke a display shed by load (*Pause for menu* `when needed`).
    shed_woken: bool,
    /// This task asked the file player to hold.
    paused: bool,
}

impl Screen {
    fn new() -> Self {
        let late = late_now();
        Screen {
            window: [0; WINDOW_TICKS],
            tick: 0,
            worst: 0,
            pct: 0,
            shed: false,
            calm: 0,
            late_seen: late,
            late_total: late,
            awake_until: now_ms(),
            shed_woken: false,
            paused: false,
        }
    }

    fn awake(&self) -> bool {
        with_ui(|ui| ui.menu.is_open()).unwrap_or(false)
            || crate::drums::editing()
            || (self.awake_until.wrapping_sub(now_ms()) as i32) > 0
    }

    /// Every 100 ms: the load, shedding (§14.6), the menu's snapshot.
    fn tick(&mut self) {
        // Core 0's load: its voice share per buffer, or a file player's slowest block (which includes the interrupts
        // that ran meanwhile), as a share of the time they have; for a player with a deep ring, its mean block.
        let voices = u64::from(CORE0_WORST.swap(0, Ordering::Relaxed)) * 100 / u64::from(BUDGET);
        let worst = u64::from(PLAYER_WORST.swap(0, Ordering::Relaxed));
        let (cycles, blocks) = (
            u64::from(PLAYER_CYCLES.swap(0, Ordering::Relaxed)),
            u64::from(PLAYER_BLOCKS.swap(0, Ordering::Relaxed)),
        );
        let per_block = if PLAYER_DEEP.load(Ordering::Relaxed) {
            cycles.checked_div(blocks).unwrap_or(0)
        } else {
            worst
        };
        let player = per_block * 100 * BLOCKS as u64 / u64::from(BUDGET);
        self.pct = voices.max(player).min(999) as u32;
        self.tick = (self.tick + 1) % WINDOW_TICKS;
        if let Some(w) = self.window.get_mut(self.tick) {
            *w = self.pct;
        }
        self.worst = self.window.iter().copied().max().unwrap_or(0);
        self.late_total = late_now();
        let late = self.late_total != self.late_seen;
        self.late_seen = self.late_total;
        match MODE.load(Ordering::Relaxed) {
            ON | OFF => self.shed = false,
            _ => {
                if !self.shed && (self.worst > BLANK_PCT || late) {
                    self.shed = true;
                    self.calm = 0;
                } else if self.shed {
                    self.calm = if self.pct < SHOW_PCT && !late { self.calm + 1 } else { 0 };
                    if self.calm >= CALM_TICKS {
                        self.shed = false;
                    }
                }
            }
        }
        if !self.awake() {
            self.shed_woken = false;
        }
        let status = self.status();
        with_ui(|ui| {
            sync_settings(&mut ui.menu);
            ui.menu.tick(&status, now_ms());
        });
    }

    /// A key (§14.4): wakes a blanked display (and does nothing else), or goes to the menu.
    fn key(&mut self, key: Key, mods: Mods) {
        self.awake_until = now_ms().wrapping_add(AWAKE_MS);
        let blanked = DISPLAY.blanked();
        if blanked {
            self.shed_woken = self.shed;
        }
        // Live hits (the Pads mode's keys, the grid's F1-F12) sound even when they wake a blanked display (SPEC
        // §16.13): a lost first hit would be a wrong beat.
        let live = synth_core::ui::drumgrid::pad_of(key).is_some();
        if crate::drums::pads_mode() && (live || !blanked) {
            crate::drums::pads_key(key);
            return;
        }
        if crate::drums::editing() && blanked && key.function().is_some() {
            crate::drums::edit_key(key, mods);
            return;
        }
        if blanked {
            return;
        }
        // The grid editor takes the keys while it is open (Escape goes back to the menu).
        if crate::drums::editing() {
            crate::drums::edit_key(key, mods);
            return;
        }
        let start = if crate::sd::HAS_START.load(Ordering::Relaxed) {
            START
        } else {
            "/"
        };
        if let Some(action) = with_ui(|ui| {
            ui.menu.set_start(start);
            ui.menu.key(key, mods)
        })
        .flatten()
        {
            self.act(action);
        }
        if self.paused && !with_ui(|ui| ui.menu.is_open()).unwrap_or(false) {
            self.paused = false;
            PLAYER_PAUSED.store(false, Ordering::Relaxed);
            let _ = write!(Out, "menu: the file player goes on\r\n");
        }
    }

    /// A menu action, as the console does it.
    fn act(&mut self, action: Action) {
        match action {
            Action::Start(Source::GenEngines) => {
                crate::console::sf_gen(false);
                crate::sid_player::SID_GEN_WANT.store(false, Ordering::Relaxed);
                GEN_CMD.signal(GenCmd::Play(crate::generator::fresh_id()));
            }
            Action::Start(s @ (Source::GenFont | Source::LiveFont)) => start_font_source(s),
            // Live USB MIDI always reaches the synth engines: stop what else plays.
            Action::Start(Source::LiveEngines) => crate::console::stop_all(),
            Action::Start(Source::GenSid) => {
                crate::console::sid_gen(true);
                GEN_CMD.signal(GenCmd::Play(crate::generator::fresh_id()));
            }
            Action::Start(Source::LiveSid) => crate::console::sid_live(),
            Action::Start(Source::File | Source::Network) => {}
            Action::Start(Source::Drums) => crate::drums::start(),
            Action::Drum(a) => crate::drums::menu_action(a),
            Action::SetStyle(style) => {
                // At once for the next `gen` (the generator takes it too, for the track it plans next).
                let k = StyleId::ALL.iter().position(|&s| s == style).unwrap_or(0);
                STYLE_PICK.store(k as u8, Ordering::Relaxed);
                GEN_CMD.signal(GenCmd::SetStyle(style));
            }
            Action::SetMood(mood) => {
                crate::generator::store_home(mood);
                GEN_CMD.signal(GenCmd::SetMood(mood));
            }
            Action::NewTrack => {
                if MIDI_PLAYING.load(Ordering::Relaxed) && !GEN_ON.load(Ordering::Relaxed) {
                    menu_error(format_args!("a file plays: start the generator first"));
                } else {
                    GEN_CMD.signal(GenCmd::NewTrack(crate::generator::fresh_seed()));
                }
            }
            Action::NextSection => GEN_CMD.signal(GenCmd::NextSection),
            Action::Stop => crate::console::stop_all(),
            Action::List(path) => {
                if MP3_STREAMING.load(Ordering::Relaxed) {
                    end_listing();
                    menu_error(format_args!("the card streams an MP3: stop it to look at the card"));
                } else if crate::netaudio::PLAYING.load(Ordering::Relaxed) {
                    // The SD (or no-card) task plays the stream and takes no listing until it ends.
                    end_listing();
                    menu_error(format_args!("a network stream plays: stop it to look at the card"));
                } else if let Some(p) = crate::console::card_path(&path) {
                    SD_CMD.signal(SdCmd::Browse(p));
                } else {
                    end_listing();
                    menu_error(format_args!("path too long"));
                }
            }
            Action::Play(path) => {
                if !crate::console::play_path(&path) {
                    menu_error(format_args!("path too long"));
                }
            }
            Action::NetList(path) => crate::netaudio::menu_list(&path, 0, MAX_ENTRIES as u32, false),
            Action::NetPage {
                path,
                start,
                count,
                from_end,
            } => crate::netaudio::menu_list(&path, start, count, from_end),
            Action::NetPlay(path) => crate::netaudio::menu_play(&path),
            Action::NetAgain => crate::netaudio::play_again(),
            Action::LoadFont(path) => {
                if !crate::console::load_font_path(&path) {
                    menu_error(format_args!("path too long"));
                }
            }
            Action::FontOff => crate::console::font_off(),
            // As `sf builtin` (PLAN M10.7), then the SoundFont source that needed it (`after_builtin_font`).
            #[cfg(feature = "sounds")]
            Action::LoadBuiltinFont(then) => {
                let k = match then {
                    Some(Source::GenFont) => 1,
                    Some(Source::LiveFont) => 2,
                    _ => 0,
                };
                START_AFTER_FONT.store(k, Ordering::Relaxed);
                if !crate::console::load_font_path(synth_core::sounds::BUILTIN_FONT) {
                    START_AFTER_FONT.store(0, Ordering::Relaxed);
                }
            }
            #[cfg(not(feature = "sounds"))]
            Action::LoadBuiltinFont(_) => menu_error(format_args!("no built-in sounds in this image")),
            Action::Setting(Setting::Display(d)) => {
                let mode = match d {
                    DisplayMode::Auto => AUTO,
                    DisplayMode::On => ON,
                    DisplayMode::Off => OFF,
                    DisplayMode::Status => STATUS,
                };
                MODE.store(mode, Ordering::Relaxed);
            }
            Action::Setting(Setting::PauseForMenu(p)) => {
                let v = match p {
                    PauseMode::Off => 0,
                    PauseMode::WhenNeeded => 1,
                    PauseMode::Always => 2,
                };
                PAUSE_MODE.store(v, Ordering::Relaxed);
            }
            Action::Setting(Setting::FontVoices(n)) => {
                crate::console::set_sf_voices(n.clamp(1, synth_core::sf2::synth::MAX_VOICES as u8));
            }
            Action::Setting(Setting::SidChips(n)) => crate::console::set_sid_chips(n),
            Action::Setting(Setting::Sid8580(on)) => crate::console::set_sid_8580(on),
            Action::Setting(Setting::Morse(level)) => crate::morse_led::set_level(level),
            Action::Setting(Setting::Speaker(s)) => crate::console::set_spk(match s {
                SpeakerMode::Auto => 0,
                SpeakerMode::On => 1,
                SpeakerMode::Off => 2,
            }),
            Action::Opened => {
                let mode = PAUSE_MODE.load(Ordering::Relaxed);
                if mode == 2 || (mode == 1 && self.shed_woken) {
                    self.paused = true;
                    PLAYER_PAUSED.store(true, Ordering::Relaxed);
                    let _ = write!(Out, "menu: the file player holds while the menu is open\r\n");
                }
                self.shed_woken = false;
            }
            // Resumed in `key` (every action that closes the menu).
            Action::Closed => {}
            #[cfg(feature = "storage-sd")]
            Action::Eject => crate::sd::eject(),
            #[cfg(not(feature = "storage-sd"))]
            Action::Eject => {}
        }
    }

    /// Blanks or shows the display as the mode, the load and the keys say; draws it when shown.
    fn show(&self) {
        let awake = self.awake();
        let blank = match MODE.load(Ordering::Relaxed) {
            ON => false,
            OFF => !awake,
            _ => self.shed && !awake,
        };
        set_blank(blank, self.worst);
        if !blank {
            redraw(&self.status());
        }
    }

    /// The snapshot for the menu (§14.4, §14.5).
    fn status(&self) -> Status {
        let playing = playing();
        let mut status = Status {
            playing,
            style: StyleId::ALL
                .get(usize::from(STYLE_PICK.load(Ordering::Relaxed)))
                .copied()
                .unwrap_or(StyleId::House),
            mood: crate::generator::home_mood(),
            core0_pct: self.worst.min(255) as u8,
            core1_pct: (u64::from(STATS.cycles_last.load(Ordering::Relaxed)) * 100 / u64::from(BUDGET)).min(255) as u8,
            late_blocks: self.late_total,
            paused: PAUSE_HELD.load(Ordering::Relaxed),
            version: pico2plus_synth_firmware::VERSION,
            ..Status::default()
        };
        if GEN_ON.load(Ordering::Relaxed) {
            status.track = GEN_SEED.load(Ordering::Relaxed);
            status.bar = GEN_BAR
                .load(Ordering::Relaxed)
                .saturating_add(1)
                .min(u32::from(u16::MAX)) as u16;
            status.bars = GEN_BARS.load(Ordering::Relaxed).min(u32::from(u16::MAX)) as u16;
            status.bpm = GEN_BPM.load(Ordering::Relaxed).min(u32::from(u16::MAX)) as u16;
            status.section = SectionKind::from_index(SECTION.load(Ordering::Relaxed));
        }
        crate::drums::info(&mut status.drum);
        let font = SF_LEN.load(Ordering::Relaxed) != 0 || SF_BIG.load(Ordering::Relaxed);
        with_ui(|ui| {
            if matches!(playing, Some(Source::File | Source::Network)) {
                status.file = ui.file.clone();
            }
            if font {
                status.font = if ui.font.is_empty() {
                    let mut s = String::new();
                    let _ = s.push_str("SoundFont");
                    s
                } else {
                    ui.font.clone()
                };
            }
        });
        status
    }
}

/// Core 0, every 100 ms and on each key: the menu, the status lines and load shedding (SPEC §14.6, §14.7). Spawned
/// only with the PSRAM up (the menu is in `.psram_bss`).
#[embassy_executor::task]
pub async fn ui_screen_task() {
    // SAFETY: once, before UI_READY (nothing reads UI before it); the PSRAM is up and `.psram_bss` zeroed (the
    // task is spawned only then). A constant copied in place: no 7 KB temporary on the stack.
    unsafe { addr_of_mut!(UI).cast::<Ui>().write(UI_INIT) };
    UI_READY.store(true, Ordering::Release);
    // A `--sounds` image's built-in font (PLAN M10.7): the font list offers it, and without a card a SoundFont source
    // loads it by itself.
    #[cfg(feature = "sounds")]
    if let Some(font) = crate::sounds::blob().and_then(|b| b.font()) {
        with_ui(|ui| ui.menu.set_builtin_font(font.name));
    }
    let mut screen = Screen::new();
    let mut ticker = Ticker::every(Duration::from_millis(TICK_MS));
    loop {
        match select3(ticker.next(), crate::usb::KEY_PRESSES.receive(), REDRAW.wait()).await {
            Either3::First(()) => screen.tick(),
            Either3::Second((key, mods)) => screen.key(key, mods),
            Either3::Third(()) => {}
        }
        screen.show();
        // A display that isn't scanned out (the GFX Pack's LCD) is sent what changed; the DVI does nothing here.
        DISPLAY.flush();
    }
}

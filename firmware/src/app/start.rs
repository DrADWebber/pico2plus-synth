// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The start-up choice (PLAN M8.24, SPEC §14.4): the settings file, the start source and the wait for the card.

#[cfg(feature = "storage-sd")]
use core::fmt::Write as _;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicU8;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicU32;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::Ordering;

#[cfg(feature = "storage-sd")]
use embassy_time::Timer;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::big_stack::on_big_stack;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::crash;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::hal::Buttons as _;
#[cfg(feature = "storage-sd")]
use synth_core::generative::style::StyleId;
#[cfg(feature = "storage-sd")]
use synth_core::ui::announce::ErrorWord;
#[cfg(feature = "storage-sd")]
use synth_core::ui::menu::Source;

#[cfg(feature = "storage-sd")]
use crate::board;
#[cfg(feature = "storage-sd")]
use crate::console::Out;
#[cfg(feature = "storage-sd")]
use crate::console::card_path;
#[cfg(feature = "storage-sd")]
use crate::console::sf_gen;
#[cfg(feature = "storage-sd")]
use crate::console::sf_live;
#[cfg(feature = "storage-sd")]
use crate::console::sid_gen;
#[cfg(feature = "storage-sd")]
use crate::console::sid_live;
#[cfg(feature = "storage-sd")]
use crate::drums;
#[cfg(feature = "storage-sd")]
use crate::generator::GEN_CMD;
#[cfg(feature = "storage-sd")]
use crate::generator::GenCmd;
#[cfg(feature = "storage-sd")]
use crate::generator::STYLE_PICK;
#[cfg(feature = "storage-sd")]
use crate::generator::fresh_id;
#[cfg(feature = "storage-sd")]
use crate::layout::LOAD_MAX;
#[cfg(feature = "storage-sd")]
use crate::layout::TEXT_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::TEXT_LEN;
#[cfg(feature = "storage-sd")]
use crate::library::RESTORED;
#[cfg(feature = "storage-sd")]
use crate::morse_led;
#[cfg(feature = "storage-sd")]
use crate::sd::CardSource;
#[cfg(feature = "storage-sd")]
use crate::sd::HAS_START;
#[cfg(feature = "storage-sd")]
use crate::sd::Path;
#[cfg(feature = "storage-sd")]
use crate::sd::SD_CMD;
#[cfg(feature = "storage-sd")]
use crate::sd::SdCmd;
#[cfg(feature = "storage-sd")]
use crate::sd::is_start;
#[cfg(feature = "storage-sd")]
use crate::settings;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_PDTA_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_BIG;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MARK_MAX;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MIDI_ROOM;
#[cfg(feature = "storage-sd")]
use crate::sid_player::SID_GEN_WANT;
#[cfg(feature = "storage-sd")]
use crate::ui_screen;
#[cfg(feature = "storage-sd")]
use crate::usb::USB_CONFIGURED;
#[cfg(feature = "storage-sd")]
use crate::wifi;

#[cfg(feature = "storage-sd")]
/// The SD task: looks for the start folder in the card's root (any case) and sets `HAS_START`; whether it is there.
pub(crate) fn check_start(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
) -> bool {
    let mut found = false;
    let listed = pico2plus_synth_firmware::drivers::sd::list(bus, vm, "", |name, _, dir| {
        let mut n = ui_screen::Name::new();
        let _ = write!(n, "{name}");
        found |= dir && is_start(n.as_str());
    });
    if listed.is_err() {
        // No card, ejected, or failing: what we knew stays (a card that comes back has it again).
        return HAS_START.load(Ordering::Relaxed);
    }
    HAS_START.store(found, Ordering::Relaxed);
    found
}

/// The settings file's name on the card.
#[cfg(feature = "storage-sd")]
const SETTINGS_FILE: &str = "synth.json";
/// The font folder the start-up looks in.
#[cfg(feature = "storage-sd")]
pub(crate) const FONT_DIR: &str = "synth/soundfonts";

#[cfg(feature = "storage-sd")]
/// The SD task, once: reads `/synth.json` and loads the settings in use (`settings::load_with_card`: the card's
/// file, else the copy in flash, else the defaults; an error is printed with its line and column). The text goes
/// through the text area in the PSRAM. Not inlined (PLAN M8.26): in `plan_start` its parser's frame added up with
/// `find_font`'s (~2.5 KB) above the card reads.
#[inline(never)]
fn read_settings(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
) -> (&'static synth_core::config::Settings, synth_core::config_cmd::Loaded) {
    use pico2plus_synth_firmware::drivers::sd;
    // SAFETY: the text area is above LOAD_MAX and below the stream window; only this task uses it, one command at a
    // time.
    let buf = unsafe {
        core::slice::from_raw_parts_mut((pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut u8, TEXT_LEN)
    };
    // Read only if it fits: a length the card's directory got wrong can't make this read the card for minutes.
    let card: Option<&[u8]> = match sd::read_into(bus, vm, SETTINGS_FILE, buf) {
        Ok((len, _)) if len as usize > TEXT_LEN => {
            let _ = write!(
                Out,
                "settings: /{SETTINGS_FILE}: {len} bytes, more than {TEXT_LEN}: the defaults instead\r\n"
            );
            // The card's file still wins (unusable: the defaults), as an empty document.
            Some(b"{}")
        }
        Ok((_, got)) => Some(buf.get(..got).unwrap_or(&[])),
        Err(sd::SdError::NotFound) => None,
        Err(e) => {
            let _ = write!(Out, "settings: /{SETTINGS_FILE}: {e:?}\r\n");
            None
        }
    };
    settings::load_with_card(card, SETTINGS_FILE)
}

#[cfg(feature = "storage-sd")]
/// The SD task, at start-up: the first suitable SoundFont in `FONT_DIR` (`synth_core::startup::choose_font`), probed
/// by copying each candidate's preset data into the PSRAM's loading area (nothing plays yet). Not inlined (see
/// `read_settings`).
#[inline(never)]
pub(crate) fn find_font(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
) -> Option<Path> {
    use synth_core::startup::{FONTS_MAX, FontInfo, Room, choose_font};
    let mut names: [ui_screen::Name; FONTS_MAX] = core::array::from_fn(|_| ui_screen::Name::new());
    let mut sizes = [0u32; FONTS_MAX];
    let mut n = 0usize;
    let listed = pico2plus_synth_firmware::drivers::sd::list(bus, vm, FONT_DIR, |name, size, dir| {
        if let (false, Some(slot), Some(sz)) = (dir, names.get_mut(n), sizes.get_mut(n)) {
            let _ = write!(slot, "{name}");
            *sz = size;
            n += 1;
        }
    });
    if let Err(e) = listed {
        let _ = write!(Out, "start: /{FONT_DIR}: {e:?}\r\n");
        return None;
    }
    let mut strs = [""; FONTS_MAX];
    for (s, name) in strs.iter_mut().zip(names.iter()).take(n) {
        *s = name.as_str();
    }
    let strs = strs.get(..n).unwrap_or(&[]);
    let room = Room {
        whole: ((LOAD_MAX - SF_MIDI_ROOM) & !0xFFF) as u32,
        image: GEN_PDTA_LEN as u32,
        samples: SF_MARK_MAX as u32,
    };
    let probe = |i: usize| -> Option<FontInfo> {
        let mut path = card_path(FONT_DIR)?;
        path.push('/').ok()?;
        path.push_str(strs.get(i)?).ok()?;
        let file = pico2plus_synth_firmware::drivers::sd::OpenFile::open(bus, vm, &path).ok()?;
        // SAFETY: nothing plays yet and SF_LEN is 0, so nothing reads the loading area.
        let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
        let area = mem.get_mut(..LOAD_MAX - SF_MIDI_ROOM).unwrap_or(&mut []);
        let r = {
            let mut src = CardSource {
                vm,
                file: Some(&file),
                fast: None,
                pos: 0,
            };
            synth_core::sf2::subset::Subset::begin(&mut src, area)
        };
        file.close(vm);
        let s = r.ok()?;
        let font = synth_core::sf2::Font::parse(area.get(..s.len()).unwrap_or(&[])).ok()?;
        let info = FontInfo {
            size: sizes.get(i).copied().unwrap_or(u32::MAX),
            presets: font.presets(),
            image: s.len() as u32,
            samples: s.samples() as u32,
            sf3: font.compressed(),
        };
        if !synth_core::startup::suitable(&info, &room) {
            let _ = write!(
                Out,
                "start: {path}: passed over ({} presets, preset data {} KB, {} samples)\r\n",
                info.presets,
                info.image / 1024,
                info.samples
            );
        }
        Some(info)
    };
    let i = choose_font(strs, &room, probe)?;
    let mut path = card_path(FONT_DIR)?;
    path.push('/').ok()?;
    path.push_str(strs.get(i)?).ok()?;
    Some(path)
}

#[cfg(feature = "storage-sd")]
/// The SD task, at start-up: what to play (PLAN M8.24, PAT-8): `start` in `/synth.json`, else nothing (live MIDI on
/// the restored multi); a font source with no font named searches `FONT_DIR`. Returns the source, the style and the
/// font to load first.
/// Not inlined: its frame (the font names) is gone before anything plays.
#[inline(never)]
fn plan_start(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
) -> (Source, Option<StyleId>, Option<Path>) {
    use synth_core::startup::{FontWant, plan};
    let (settings, _loaded) = read_settings(bus, vm);
    // `board`/`packs` (PLAN M10.6, M10.3): a per-board build has its board; the `auto` build found it before the card,
    // with the flash copy's override.
    #[cfg(not(feature = "auto"))]
    if let Some(w) = &settings.warning {
        let _ = write!(Out, "{w}\r\n");
    }
    #[cfg(feature = "auto")]
    board::check_settings(settings, &_loaded, &mut Out);
    morse_led::configure(settings.morse_wpm, settings.morse_send, settings.morse_repeat);
    drums::settings(settings.drums.as_ref());
    drums::gen_kit_settings(settings.start.as_ref().is_some_and(|s| s.kit_drums()));
    wifi::settings(settings.wifi.as_ref(), &settings.radio);
    let p = plan(settings.start.as_ref());
    if let Some(w) = p.warning {
        let _ = write!(Out, "{w}\r\n");
    }
    let font = match p.font {
        FontWant::None => None,
        FontWant::Path(f) => {
            let path = card_path(f);
            if path.is_none() {
                let _ = write!(Out, "start: the font's path is too long\r\n");
            }
            path
        }
        FontWant::Search => {
            let f = find_font(bus, vm);
            // None on the card: the built-in font (PLAN M10.7, `sounds::start_font`), if the flash holds it.
            #[cfg(feature = "sounds")]
            if f.is_none()
                && synth_core::sounds::start_font(p.font, false, crate::sounds::present())
                    == synth_core::sounds::From::BuiltIn
            {
                let _ = write!(
                    Out,
                    "start: no suitable SoundFont in /{FONT_DIR}: the built-in font\r\n"
                );
                let mut b = Path::new();
                let _ = b.push_str(synth_core::sounds::BUILTIN_FONT);
                return (p.source, p.style, Some(b));
            }
            if f.is_none() {
                let _ = write!(Out, "start: no suitable SoundFont in /{FONT_DIR}\r\n");
                morse_led::error(ErrorWord::NoFont);
            }
            f
        }
    };
    (p.source, p.style, font)
}

/// Start-up's source while its font loads (PLAN M8.24): its index in `Source::ALL` + 1 (0: nothing waits), its
/// style's in `StyleId::ALL` + 1 (0: as it is), and when the start-up began (ms since boot).
#[cfg(feature = "storage-sd")]
static START_PENDING: AtomicU8 = AtomicU8::new(0);
#[cfg(feature = "storage-sd")]
static START_STYLE: AtomicU8 = AtomicU8::new(0);
#[cfg(feature = "storage-sd")]
static START_T0: AtomicU32 = AtomicU32::new(0);

/// The power-up's card work (`check_start`, `start_up`) may take this long (ms; it takes ~0.1 s on a good card), then
/// the card's reads fail until it is done.
#[cfg(feature = "storage-sd")]
pub(crate) const START_BUDGET_MS: u32 = 10_000;

/// How long the power-up waits for USB to be configured (ms; without a PC it starts after this), and then for the
/// PC's first requests.
#[cfg(feature = "storage-sd")]
const START_USB_WAIT_MS: u32 = 1_500;
#[cfg(feature = "storage-sd")]
const START_AFTER_USB_MS: u32 = 300;

/// Button 3 is down.
#[cfg(feature = "storage-sd")]
fn button3_down() -> bool {
    board::Buttons::peek(2)
}

/// The SD task, at power-up, before any card work: waits until USB is configured (and `START_AFTER_USB_MS` more) or
/// `START_USB_WAIT_MS` have passed, so a card that keeps the SD task busy can't keep the board off USB. Whether
/// button 3 was down meanwhile (the owner's way out of a bad `/synth.json`: hold it at power-up).
#[cfg(feature = "storage-sd")]
pub(crate) async fn start_wait() -> bool {
    let t0 = crash::now_ms();
    let mut usb_at = None;
    let mut held = false;
    loop {
        held |= button3_down();
        let now = crash::now_ms();
        if usb_at.is_none() && USB_CONFIGURED.load(Ordering::Relaxed) {
            usb_at = Some(now);
        }
        let usb_done = usb_at.is_some_and(|t: u32| now.wrapping_sub(t) >= START_AFTER_USB_MS);
        if usb_done || now.wrapping_sub(t0) >= START_USB_WAIT_MS {
            return held;
        }
        Timer::after_millis(10).await;
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task, once, after the card's start folder was looked for (the codec was set up before the task started):
/// starts what `plan_start` says, or, when it needs a font, asks the SD task itself to load it (`SdCmd::Font`, as
/// `sf` does) and leaves the rest to `finish_start`. Synchronous, so the SD task's future (in SRAM) stays as it was.
#[inline(never)]
pub(crate) fn start_up(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    skip: bool,
) {
    START_T0.store(embassy_time::Instant::now().as_millis() as u32, Ordering::Relaxed);
    if skip {
        let _ = write!(
            Out,
            "start: button 3 was held: /{SETTINGS_FILE} not read, nothing started\r\n"
        );
        return;
    }
    // On the PSRAM's big stack (PLAN M8.26): the settings' parser, the font search and the card reads under them
    // made core 0's deepest frames at power-up (~6.4 KB).
    let mut planned = None;
    on_big_stack(&mut || planned = Some(plan_start(bus, vm)));
    let Some((source, style, font)) = planned else {
        return;
    };
    let style = style
        .and_then(|s| StyleId::ALL.iter().position(|&x| x == s))
        .map_or(0, |k| k as u8 + 1);
    match font {
        Some(path) => {
            let _ = write!(Out, "start: loading /{path}\r\n");
            let k = Source::ALL.iter().position(|&x| x == source).map_or(0, |k| k as u8 + 1);
            START_STYLE.store(style, Ordering::Relaxed);
            START_PENDING.store(k, Ordering::Relaxed);
            crate::sf2_player::FONT_LOADING.store(true, Ordering::Release);
            SD_CMD.signal(SdCmd::Font(path));
        }
        None => go_start(synth_core::startup::source_after(source, false), style),
    }
}

/// The SD task, for each command: the start-up's source if it waits for this command (its font). Another command
/// first (a card command, from the console or the menu) cancels the start-up.
#[cfg(feature = "storage-sd")]
pub(crate) fn take_start(cmd: &SdCmd) -> Option<(Source, u8)> {
    let k = START_PENDING.swap(0, Ordering::Relaxed);
    let source = *Source::ALL.get(usize::from(k.checked_sub(1)?))?;
    if !matches!(cmd, SdCmd::Font(_)) {
        let _ = write!(Out, "start: something else was asked for first: not starting\r\n");
        return None;
    }
    Some((source, START_STYLE.load(Ordering::Relaxed)))
}

/// The SD task, after the start-up's font load: what plays then (the synth engines if the font didn't load, with a
/// status line).
#[cfg(feature = "storage-sd")]
pub(crate) fn finish_start(source: Source, style: u8) {
    let loaded = SF_LEN.load(Ordering::Acquire) > 0 || SF_BIG.load(Ordering::Acquire);
    if !loaded {
        let _ = write!(Out, "start: the font didn't load: the synth engines instead\r\n");
        morse_led::error(ErrorWord::NoFont);
        ui_screen::menu_error(format_args!("start: the font didn't load: the synth engines"));
    }
    go_start(synth_core::startup::source_after(source, loaded), style);
}

/// Starts `source` (as the menu does), in `style` (index in `StyleId::ALL` + 1; 0: as it is), unless something was
/// started or stopped meanwhile (button, key, console).
#[cfg(feature = "storage-sd")]
pub(crate) fn go_start(source: Source, style: u8) {
    if GEN_CMD.signaled() || ui_screen::playing().is_some() {
        let _ = write!(Out, "start: something else was asked for first: not starting\r\n");
        return;
    }
    if let Some(k) = style.checked_sub(1) {
        STYLE_PICK.store(k, Ordering::Relaxed);
    }
    match source {
        Source::GenEngines => {
            sf_gen(false);
            SID_GEN_WANT.store(false, Ordering::Relaxed);
            GEN_CMD.signal(GenCmd::Play(fresh_id()));
        }
        Source::GenFont => {
            sf_gen(true);
            GEN_CMD.signal(GenCmd::Play(fresh_id()));
        }
        Source::GenSid => {
            sid_gen(true);
            GEN_CMD.signal(GenCmd::Play(fresh_id()));
        }
        Source::LiveFont => {
            if !sf_live() {
                let _ = write!(
                    Out,
                    "start: live MIDI needs a font loaded whole: the synth engines instead\r\n"
                );
            }
        }
        Source::LiveSid => sid_live(),
        Source::Drums => drums::start(),
        Source::LiveEngines | Source::File | Source::Network => {
            // Nothing starts by itself (PAT-8): the multi restored from flash plays what USB MIDI sends.
            let _ = write!(
                Out,
                "start: live MIDI: the {} plays what USB MIDI sends (nothing starts by itself without `start` in /{SETTINGS_FILE})\r\n",
                if RESTORED.load(Ordering::Acquire) {
                    "multi restored from flash"
                } else {
                    "default patch"
                }
            );
            return;
        }
    }
    let now = embassy_time::Instant::now().as_millis() as u32;
    let _ = write!(
        Out,
        "start: {source:?}, {} ms after the start-up began, {} ms after boot (button 1 or any key stops it)\r\n",
        now.wrapping_sub(START_T0.load(Ordering::Relaxed)),
        now
    );
}

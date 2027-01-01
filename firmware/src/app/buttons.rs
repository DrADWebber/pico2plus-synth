// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The buttons and the NeoPixels' colours (UI-2, UI-12).

use core::fmt::Write as _;
use core::sync::atomic::Ordering;

use embassy_time::{Duration, Ticker};
#[cfg(feature = "board-fruitjam")]
use pico2plus_synth_firmware::hal::Buttons as _;
#[cfg(feature = "board-fruitjam")]
use smart_leds::RGB8;

#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
use crate::boards;
#[cfg(feature = "board-fruitjam")]
use crate::codec::SPK_MODE;
#[cfg(feature = "board-fruitjam")]
use crate::codec::SPK_REPORT;
use crate::console::Out;
use crate::console::panic_all;
#[cfg(feature = "board-fruitjam")]
use crate::drums;
#[cfg(feature = "board-fruitjam")]
use crate::generator::ENERGY_SHOWN;
#[cfg(feature = "board-fruitjam")]
use crate::generator::SHOW_KIND;
#[cfg(feature = "board-fruitjam")]
use crate::generator::fresh_seed;
#[cfg(feature = "board-fruitjam")]
use crate::generator::{GEN_CMD, GEN_ON, GenCmd, fresh_id};
#[cfg(feature = "board-fruitjam")]
use crate::library::load_patch;
#[cfg(feature = "board-fruitjam")]
use crate::library::step_program;
#[cfg(feature = "board-fruitjam")]
use crate::sd::USB_DISK;
#[cfg(feature = "board-fruitjam")]
use crate::sd::request_usb;
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
use crate::usb::KEY_PRESSES;
use crate::{board, morse_led};
#[cfg(feature = "auto")]
use pico2plus_synth_firmware::board_ram::PicoRam;

/// Keep the NeoPixels dim: they are bright and close to the eyes.
#[cfg(feature = "indicator-neopixel")]
pub(crate) const BRIGHT: u8 = 24;

/// SPEC §13.11.2: intro blue, build yellow, drop red, breakdown purple, groove orange, outro green (the order of
/// `SectionKind`). The song form (PLAN M9.2): verse cyan, pre-chorus pale cyan, chorus white, bridge purple, solo
/// red; the process form: add yellow, cycle orange, phase pink, thin purple; drift (rise, float, ebb) green; the
/// cut-up's stop dark; jazz (PLAN M9.5): the head white, trading fours orange.
#[cfg(feature = "indicator-neopixel")]
pub(crate) fn section_colour(section: u8) -> RGB8 {
    use synth_core::generative::arrange::SectionKind as K;
    let b = BRIGHT * 2;
    match K::from_index(section) {
        Some(K::Intro) => RGB8::new(0, 0, b),
        Some(K::Build | K::Add) => RGB8::new(b, b, 0),
        Some(K::Drop | K::Solo) => RGB8::new(b, 0, 0),
        Some(K::Breakdown | K::Bridge | K::Thin) => RGB8::new(b / 2, 0, b),
        Some(K::Groove | K::Cycle | K::Trade) => RGB8::new(b, b / 3, 0),
        Some(K::Verse) => RGB8::new(0, b, b),
        Some(K::PreChorus) => RGB8::new(b / 3, b, b),
        Some(K::Chorus | K::Head) => RGB8::new(b, b, b),
        Some(K::Phase) => RGB8::new(b, 0, b / 2),
        Some(K::Stop) => RGB8::new(0, 0, 0),
        _ => RGB8::new(0, b, 0),
    }
}

/// The buttons (SPEC §13.11.2; the board's three, `board::Buttons`), read every 10 ms. Button 1: short panic, long
/// (≥ 1 s) gen mode on/off (starting in the style last picked). Gen mode: button 2 short new track, long (≥ 0.6 s)
/// next style; button 3 short next section, long (≥ 0.6 s) energy. Play
/// mode: buttons 2/3 previous/next factory patch on part 1. Outside gen mode button 3 long (≥ 0.6 s) says the status
/// again in Morse on the red LED (UI-13). Buttons 2 and 3 together: the speaker on or off (neither button's own action
/// fires then).
#[cfg(feature = "board-fruitjam")]
#[embassy_executor::task]
pub(crate) async fn buttons_task(buttons: board::Buttons) {
    let mut held = [0u32; 3]; // ms held, 0 = up
    let mut fired = [false; 3]; // a long press already acted
    let mut program: u8 = 0;
    // Button 1's last short press, ms ago (0: none in reach): two within 400 ms lend the card to the PC or take it
    // back (PLAN M8.8). Each press still does its usual job (panic: harmless twice).
    let mut tap = 0u32;
    let mut ticker = Ticker::every(Duration::from_millis(10));
    loop {
        ticker.next().await;
        let down = [buttons.is_down(0), buttons.is_down(1), buttons.is_down(2)];
        let gen_on = GEN_ON.load(Ordering::Relaxed);
        // The drum machine playing (PLAN M8.30): button 2 next pattern, button 3 fill, button 1 long stops it.
        let dm_on = drums::PLAYING.load(Ordering::Relaxed);
        if tap > 0 {
            tap = if tap > 400 { 0 } else { tap + 10 };
        }
        // Buttons 2 and 3 together (both held 50 ms): toggle the speaker, once per press.
        if down[1] && down[2] && held[1] >= 50 && held[2] >= 50 && !(fired[1] && fired[2]) {
            fired[1] = true;
            fired[2] = true;
            let on = SPK_MODE.load(Ordering::Relaxed) == 2;
            SPK_MODE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            SPK_REPORT.store(true, Ordering::Relaxed);
        }
        for k in 0..3 {
            if down[k] {
                held[k] += 10;
                // Button 3 long outside gen mode: say the status again in Morse (SPEC §15.5, UI-13).
                let long = match k {
                    0 => 1000,
                    1 if gen_on => 600,
                    2 => 600,
                    _ => u32::MAX,
                };
                if !fired[k] && held[k] >= long {
                    fired[k] = true;
                    match k {
                        0 if dm_on => drums::stop(),
                        0 if gen_on => GEN_CMD.signal(GenCmd::Stop),
                        0 => {
                            let id = fresh_id();
                            GEN_CMD.signal(GenCmd::Play(id));
                        }
                        1 => GEN_CMD.signal(GenCmd::NextStyle),
                        _ if gen_on => GEN_CMD.signal(GenCmd::Energy),
                        _ => morse_led::announce(),
                    }
                }
            } else if held[k] > 0 {
                // Released: a short press (≥ 30 ms against bounce) acts now.
                if !fired[k] && held[k] >= 30 {
                    match (k, gen_on) {
                        (0, _) => {
                            panic_all();
                            if tap > 0 && tap <= 400 {
                                request_usb(!USB_DISK.load(Ordering::Relaxed));
                                tap = 0;
                            } else {
                                tap = 1;
                            }
                        }
                        (1, _) if dm_on => drums::next_pattern(),
                        (2, _) if dm_on => drums::fill(),
                        (1, true) => GEN_CMD.signal(GenCmd::NewTrack(fresh_seed())),
                        (2, true) => GEN_CMD.signal(GenCmd::NextSection),
                        (1, false) | (2, false) => {
                            program = step_program(program, k == 2);
                            load_patch(0, program).await;
                            let _ = write!(Out, "part 1: factory patch {}\r\n", u32::from(program) + 1);
                        }
                        _ => {}
                    }
                }
                held[k] = 0;
                fired[k] = false;
            }
        }
    }
}

/// The GFX Pack's five buttons and the BOOT button (SPEC §15.5's five-button layout, `ui::gesture`), sampled every
/// 5 ms: short A up, B down, C select, D back (menu keys, as the keyboard's); E short says the status again in Morse;
/// long A/B a page up/down, C stops or starts the generator, D the menu's top, E the status again slowly
/// (`morse_led::announce_slowly`); E double the next
/// Morse speed (`morse_led::speed_step`). E is also the Audio Pack's MUTE line: the DAC is silent while it is held
/// (PLAN M10.4), the gestures work the same. BOOT (GPIO45) does E's jobs without the mute.
#[cfg(all(not(feature = "board-fruitjam"), not(feature = "auto")))]
#[embassy_executor::task]
pub(crate) async fn buttons_task(buttons: board::Buttons) {
    buttons_five(buttons, true).await;
}

/// The `auto` build's task for a Pico's buttons (`buttons_five`): `gfx`, the GFX Pack was found; without it only
/// BOOT is read, as the one button (SPEC §15.1, §15.5).
#[cfg(feature = "auto")]
#[embassy_executor::task]
pub(crate) async fn buttons_task_five(buttons: boards::pico_plus2::Buttons, gfx: bool, ram: PicoRam) {
    let _ = ram;
    buttons_five(buttons, gfx).await;
}

/// A Pico's buttons (the task's body): A–E with the GFX Pack, and BOOT (`ui::gesture::boot_action`).
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
async fn buttons_five(buttons: boards::pico_plus2::Buttons, gfx: bool) {
    use pico2plus_synth_firmware::hal::Buttons;
    use synth_core::ui::gesture::{Detector, HeldAtStart, Layout, SAMPLE_MS, boot_action, boot_detector};
    const N: usize = 5;
    const BOOT: usize = boards::pico_plus2::BOOT;
    let five = Layout::Five;
    let mut detectors: [Detector; N] = core::array::from_fn(|i| five.detector(i));
    let mut boot = boot_detector(gfx);
    // A button down already (stuck, or its pin held low) acts only after it was released (PLAN M10.4:
    // the generator started at every power-up on a Pico, which only button C long does among the buttons).
    let mut held = HeldAtStart::new(BOOT + 1, |i| (gfx || i == BOOT) && buttons.is_down(i));
    HELD_AT_START.store(held.mask(), Ordering::Relaxed);
    if held.mask() != 0 {
        let _ = write!(Out, "buttons: ");
        write_held(&mut Out, held.mask());
        let _ = write!(Out, " down at start-up: ignored until released\r\n");
    }
    let mut ticker = Ticker::every(Duration::from_millis(u64::from(SAMPLE_MS)));
    loop {
        ticker.next().await;
        let now = embassy_time::Instant::now().as_millis() as u32;
        if gfx {
            for (i, d) in detectors.iter_mut().enumerate() {
                if let Some(gesture) = d.tick(held.filter(i, buttons.is_down(i)), now) {
                    menu_action(five.action(i, gesture));
                }
            }
        }
        if let Some(gesture) = boot.tick(held.filter(BOOT, buttons.is_down(BOOT)), now) {
            menu_action(boot_action(gfx, gesture));
        }
    }
}

/// The Pico's buttons that were down when their task started (bit `i`: A–E, then BOOT), for `version`.
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
static HELD_AT_START: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// The buttons in `mask` by name and pin: `C (GP14), BOOT (GPIO45)`.
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
fn write_held(out: &mut impl core::fmt::Write, mask: u8) {
    use pico2plus_synth_firmware::drivers::buttons::ButtonPins as _;
    const NAMES: [&str; 6] = ["A", "B", "C", "D", "E", "BOOT"];
    let mut first = true;
    for (i, name) in NAMES.iter().enumerate() {
        if mask & (1 << i) != 0 {
            let gpio = boards::pico_plus2::ButtonGpio::GPIO.get(i).copied().unwrap_or(0);
            let _ = write!(out, "{}{name} (GPIO{gpio})", if first { "" } else { ", " });
            first = false;
        }
    }
}

/// `version`'s line on a Pico: the buttons held when their task started (none: nothing).
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
pub(crate) fn print_held_at_start(out: &mut impl core::fmt::Write) {
    let mask = HELD_AT_START.load(Ordering::Relaxed);
    if mask != 0 {
        let _ = write!(out, "buttons held at start-up (ignored until released): ");
        write_held(out, mask);
        let _ = write!(out, "\r\n");
    }
}

/// Does what a gesture asks (SPEC §15.5).
#[cfg(any(not(feature = "board-fruitjam"), feature = "auto"))]
fn menu_action(action: Option<synth_core::ui::gesture::MenuAction>) {
    use synth_core::ui::gesture::MenuAction;
    use synth_core::ui::keys::{Key, Mods};
    let action = match action {
        Some(MenuAction::BackOrAnnounce) => Some(MenuAction::back_or_announce(crate::ui_screen::menu_open())),
        // A/B long: Left/Right on a row that takes them, else page as before; once per press, no repeat.
        Some(a @ MenuAction::StepOrPage(_)) => a.resolve(crate::ui_screen::menu_steps()),
        a => a,
    };
    match action {
        Some(MenuAction::Key(key)) => {
            let _ = KEY_PRESSES.try_send((key, Mods::default()));
        }
        Some(MenuAction::Announce | MenuAction::BackOrAnnounce) => morse_led::announce(),
        Some(MenuAction::RepeatSlowly) => morse_led::announce_slowly(),
        Some(MenuAction::MorseSpeed) => morse_led::speed_step(),
        Some(MenuAction::Panic) => panic_all(),
        Some(MenuAction::StopStart) => {
            let _ = KEY_PRESSES.try_send((Key::Char(b' '), Mods::default()));
        }
        Some(MenuAction::UsbDrive | MenuAction::StepOrPage(_)) | None => {}
    }
}

/// A part's colour on its pixel (UI-2): part 1 blue, 2 green-cyan, 3 magenta, 4 orange.
#[cfg(feature = "indicator-neopixel")]
pub(crate) fn part_colour(part: u8) -> RGB8 {
    match part {
        0 => RGB8::new(0, 0, BRIGHT),
        1 => RGB8::new(0, BRIGHT, BRIGHT / 2),
        2 => RGB8::new(BRIGHT, 0, BRIGHT),
        _ => RGB8::new(BRIGHT, BRIGHT / 2, 0),
    }
}

/// Pixel `i` (0–3) while a button's new energy or style is shown (gen mode, 1 s): the energy, 20 → 1 pixel … 100 →
/// 4, white; the style, its number counted on the pixels, 1–4 white, 5–8 cyan, 9–12 magenta (house 1 … acid 10 = 2
/// magenta).
#[cfg(feature = "indicator-neopixel")]
pub(crate) fn value_colour(i: u32) -> RGB8 {
    let v = u32::from(ENERGY_SHOWN.load(Ordering::Relaxed));
    let (lit_n, on) = if SHOW_KIND.load(Ordering::Relaxed) == 1 {
        let colour = match v / 4 {
            0 => RGB8::new(BRIGHT, BRIGHT, BRIGHT),
            1 => RGB8::new(0, BRIGHT, BRIGHT),
            _ => RGB8::new(BRIGHT, 0, BRIGHT),
        };
        (v % 4 + 1, colour)
    } else {
        ((v * 4).div_ceil(100), RGB8::new(BRIGHT, BRIGHT, BRIGHT))
    };
    if lit_n > i { on } else { RGB8::default() }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! pico2plus-synth firmware (PLAN M1.6): the synth on core 1, played over USB MIDI.
//!
//! Plug the board's USB-C socket into a computer: it appears as a MIDI device "pico2plus-synth" and a serial port. Play
//! it from a DAW or keyboard software on MIDI channel 1 (part 0, factory patch 3 "Sub Pad", up to 8 voices, D-16); program
//! change picks another factory patch (loaded by core 0 and handed to core 1, SPEC §3.4). Or let it make music
//! itself: `gen` on the serial console (PLAN M7.10; commands at `app::console::serial_in`). The serial port prints the audio stats once a second and echoes incoming
//! MIDI; sending `b` restarts into the USB bootloader (how `dev/flash.sh` flashes without the BOOT button).
//!
//! Core 1 renders audio (SPEC §3.2) in its own executor with a single task, because Embassy's PIO I2S driver is
//! async: it takes events from the queue, renders, and records `Stats`. Core 0 runs USB, MIDI parsing, the
//! console, the codec set-up and the NeoPixels, and renders part of the voices each block in its doorbell
//! interrupt (the voice split, D-16). The cores share the event queue, the `Stats` atomics and that voice job.
//!
//! On the board:
//! - NeoPixels 1–4: notes on parts 1–4 (UI-2); pixel 1 shows the codec's state for a second after start-up (green =
//!   ready; red/yellow/magenta = problem, then for good); a generator or the drum machine pulses them with the beat;
//! - NeoPixel 5: core 1's load, worst buffer of the last quarter second: green < 70 %, amber < 90 %, red ≥ 90 % and
//!   for 2 s after an underrun;
//! - the red LED: Morse status (UI-13, `morse_led`: the mode on a source change, the style, names, errors), else a
//!   short blip every 2 s.
//!
//! This file is the start-up order and the wiring (SPEC §15.3): `main` sets up the board, splits the queues and
//! starts core 1 and the tasks; the tasks, players, console and their state are in `app/` (PLAN M10.2).
#![no_std]
#![no_main]

mod app;

extern crate alloc;

use core::fmt::Write as _;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_executor::{Executor, Spawner};
use embassy_rp::bind_interrupts;
use embassy_rp::interrupt::InterruptExt;
use embassy_rp::multicore::{Stack, spawn_core1};
#[cfg(feature = "indicator-neopixel")]
use embassy_time::Duration;
#[cfg(feature = "indicator-neopixel")]
use embassy_time::Ticker;
use embassy_time::Timer;
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::class::midi::MidiClass;
use pico2plus_synth_firmware::big_stack::on_big_stack;
#[cfg(feature = "auto")]
use pico2plus_synth_firmware::board_ram::NoBoardRam;
use pico2plus_synth_firmware::clock::{self, SYS_CLOCK_HZ};
use pico2plus_synth_firmware::crash;
#[cfg(all(feature = "audio-pcm5100", not(feature = "audio-tlv320")))]
use pico2plus_synth_firmware::hal::AudioControl as _;
#[cfg(feature = "indicator-neopixel")]
use pico2plus_synth_firmware::hal::Pixels as _;
#[cfg(feature = "audio-tlv320")]
use pico2plus_synth_firmware::hal::{AudioControl, CodecError};
use pico2plus_synth_firmware::overlay::{self, Member, call as ovl};
#[cfg(feature = "indicator-neopixel")]
use smart_leds::RGB8;
use synth_core::ui::announce::ErrorWord;

// The board, by its `board-*` feature (one per build until PLAN M10.6, `boards/mod.rs`): the app names it only as
// `board::…`. Parts a board lacks (the Fruit Jam's codec, SD card, NeoPixels and USB host on the Pico Plus 2) are
// left out by their capability features (`audio-tlv320`, `storage-sd`, `indicator-neopixel`, `usb-host`).
// The `auto` build (PLAN M10.6) has every board; `boards::auto` is then `board`, with the parts one board lacks as
// `Option`s or enums chosen at start-up (and every capability feature on).
#[cfg(feature = "auto")]
use boards::auto as board;
#[cfg(all(feature = "board-fruitjam", not(feature = "auto")))]
use boards::fruitjam as board;
#[cfg(all(
    any(feature = "board-pico-plus2", feature = "board-pico-plus2-w"),
    not(feature = "auto")
))]
use boards::pico_plus2 as board;

mod boards;

#[cfg(feature = "sounds")]
use app::sounds;
#[cfg(feature = "storage-sd")]
use app::start;
use app::{
    arena, audio, audio_player, buttons, codec, console, drums, generator, layout, library, loader, morse_led,
    netaudio, pcm, player, sd, settings, sf2_player, sid_player, stacks, ui_screen, usb, wifi,
};

#[cfg(feature = "indicator-neopixel")]
use crate::audio::BEAT_DOWN;
#[cfg(feature = "indicator-neopixel")]
use crate::audio::BEATS;
#[cfg(feature = "indicator-neopixel")]
use crate::audio::BUDGET;
#[cfg(feature = "indicator-neopixel")]
use crate::audio::SHOW_MAX;
use crate::audio::{EVENTS, EVENTS_TX, PCM, PadsJob, READY, SEQ_MIDI, STATS, SYNTH, VoiceJob, audio};
#[cfg(feature = "indicator-neopixel")]
use crate::buttons::BRIGHT;
use crate::buttons::buttons_task;
#[cfg(feature = "auto")]
use crate::buttons::buttons_task_five;
#[cfg(feature = "indicator-neopixel")]
use crate::buttons::part_colour;
#[cfg(feature = "indicator-neopixel")]
use crate::buttons::section_colour;
#[cfg(feature = "indicator-neopixel")]
use crate::buttons::value_colour;
#[cfg(feature = "audio-tlv320")]
use crate::codec::jack_task;
use crate::console::{Out, console_task, print_crash, show_crash_task};
#[cfg(feature = "indicator-neopixel")]
use crate::generator::ENERGY_UNTIL;
#[cfg(feature = "indicator-neopixel")]
use crate::generator::GEN_ON;
#[cfg(feature = "indicator-neopixel")]
use crate::generator::SECTION;
use crate::generator::{generator, mailbox};
#[cfg(all(feature = "net-cyw43", any(not(feature = "storage-sd"), feature = "auto")))]
use crate::layout::wifi_buffers;
use crate::library::{PROGRAM_REQUESTS, patch_task, restore_last_multi};
use crate::pcm::PCM_TX;
use crate::player::midi_file_task;
#[cfg(feature = "storage-sd")]
use crate::sd::card_watch_task;
#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
use crate::sd::nocard_task;
#[cfg(feature = "storage-sd")]
use crate::sd::sd_task;
use crate::stacks::paint_core0_stack;
#[cfg(feature = "storage-sd")]
use crate::usb::msc_function;
#[cfg(feature = "storage-sd")]
use crate::usb::msc_task;
#[cfg(feature = "usb-host")]
use crate::usb::start_usb_keyboard;
use crate::usb::{midi_in_task, midi_out_task, serial_task, usb_task};

/// Core 1's stack. Measured 6.8 KB with 8 voices (M1.6), 10 KB with the sequencer and a generated track (M7.10),
/// 10.5 KB at worst since; 12 KB left ~15 % and gave core 0's stack the rest (13 KB until PLAN M8.8, when core 0
/// needed it: its peak, 7.9 KB at a track change, was above what it had). It was 63 KB before the effects stopped
/// building a new reverb on the stack (PLAN M1.6). PLAN M8.11: the sequencer swaps patterns rather than copying
/// 6.9 KB through the stack and sorts in place; core 1 then measured 7.9 KB, so 11 KB, and core 0 (which runs a
/// sequencer and the SF2 synth for the generator through a font) gets 1 KB more.
/// 10 KB (2.1 KB over the 7.9 KB measured) to make room for the display and keyboard (PLAN M8.19).
pub(crate) const CORE1_STACK_SIZE: usize = 10 * 1024;

pub(crate) static mut CORE1_STACK: Stack<CORE1_STACK_SIZE> = Stack::new();
pub(crate) static mut CORE1_EXECUTOR: Option<Executor> = None;

/// Names shown by `picotool info`.
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 3] = [
    embassy_rp::binary_info::rp_program_name!(c"pico2plus-synth"),
    embassy_rp::binary_info::rp_program_description!(c"pico2plus-synth: synth on core 1, USB MIDI (PLAN M1.6)"),
    embassy_rp::binary_info::rp_cargo_version!(),
];

// The app's own interrupts (the drivers' are bound by the board: `board::Irqs`).
bind_interrupts!(struct AppIrqs {
    SIO_IRQ_BELL => VoiceJob;
    SWI_IRQ_0 => PadsJob;
});

// The HardFault vector: records the fault and resets (PLAN M8.12, `crash.rs`).
pico2plus_synth_firmware::install_hard_fault!();

/// Panics record where and why, then reset the board through the watchdog (PLAN M8.12; was `panic_halt`, which
/// hung core 0 and took USB with it).
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crash::record_panic(info)
}

/// The factory patches (made by `synth-host make-assets`).
static FACTORY: &[u8] = include_bytes!("../assets/factory.bin");

/// The factory wavetables (made by `synth-host make-assets`, SPEC §6.4), aligned so they can be read as `i16`.
#[repr(C, align(4))]
struct Aligned<T: ?Sized>(T);
static WAVETABLES: &Aligned<[u8]> = &Aligned(*include_bytes!("../assets/wavetables.bin"));

/// `WAVETABLES` as samples. Loading a wavetable patch copies its tables from here (32 KB each) instead of
/// generating them (~0.5 s each on the board, an audible gap).
fn wavetables() -> &'static [i16] {
    let bytes = &WAVETABLES.0;
    // SAFETY: the data is 4-byte aligned (`Aligned`), `len / 2` samples stay inside it, every bit pattern is a
    // valid i16, and the file is little-endian like the RP2350.
    unsafe { core::slice::from_raw_parts(bytes.as_ptr().cast::<i16>(), bytes.len() / 2) }
}

/// The PSRAM's ID (manufacturer << 8 | KGD) if it answered at start-up, else 0 (PLAN M8.3).
static PSRAM_ID: AtomicU32 = AtomicU32::new(0);

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    crash::limit_core0_stack();
    // Only whether there was a crash is kept here: the record itself (328 bytes) is read again from its SRAM copy
    // (`crash::last`, the same values until a crash resets the board) where it is printed, so main's future, a
    // static in SRAM, doesn't hold it (PLAN M8.26, pass 2).
    let (crashes, had_crash) = {
        let (crashes, last) = crash::boot();
        (crashes, last.is_some())
    };
    paint_core0_stack();
    // The players' code overlay (PLAN M8.22): nothing loaded, the region full of `udf`.
    overlay::init();
    // SAFETY: nothing uses the mailbox yet (core 1 isn't started). All-zero bytes are a valid `Pattern` (integers,
    // `bool` false, the enums' first variants, 0.0), so zeroing gives it a value without building one on the stack
    // (`write(Pattern::new())` made a 6.9 KB temporary in main's frame); `clear` then sets the real defaults.
    unsafe {
        core::ptr::write_bytes(mailbox(), 0, 1);
        (*mailbox()).clear();
    }
    #[cfg(not(feature = "auto"))]
    let board = board::Board::new(embassy_rp::init(clock::config()));
    // The one image (PLAN M10.6): the probes, before any pin is driven, then the board found; none: USB only.
    // The flash settings' `board`/`packs` (PLAN M10.3) override the probes: read first (flash reads only).
    #[cfg(feature = "auto")]
    let (board_set, packs_set) = settings::start_overrides();
    #[cfg(feature = "auto")]
    let board = match board::Board::detect(embassy_rp::init(clock::config()), board_set, packs_set).await {
        Ok(board) => board,
        Err((usb, ram)) => unknown_board(spawner, usb, ram).await,
    };
    // `crash test early [hang]`: every start-up crashes here until `crash::boot` starts the USB bootloader.
    match crash::early_test() {
        crash::EARLY_TEST_PANIC => panic!("crash test early"),
        crash::EARLY_TEST_HANG => loop {
            cortex_m::asm::nop();
        },
        _ => {}
    }
    // The PSRAM (PLAN M8.3), before core 1 starts: setting it up takes the flash interface away for a moment.
    // SAFETY: once, from core 0, core 1 not started, nothing uses the PSRAM yet.
    if let Some(id) = unsafe { pico2plus_synth_firmware::psram::init(SYS_CLOCK_HZ) } {
        PSRAM_ID.store(u32::from(id.manufacturer) << 8 | u32::from(id.kgd), Ordering::Relaxed);
    }
    if let Some(mut core) = cortex_m::Peripherals::take() {
        core.DCB.enable_trace();
        core.DWT.enable_cycle_counter();
    }
    // Core 0 renders its share of the voices in the doorbell interrupt (D-16); only core 0 enables it. Below the
    // display's drawing interrupt (P0, short and due within ~2 lines), which may cut into it (D-18).
    embassy_rp::interrupt::SIO_IRQ_BELL.set_priority(embassy_rp::interrupt::Priority::P1);
    // SAFETY: the handler (VoiceJob) is bound above and touches only its job's data.
    unsafe { embassy_rp::interrupt::SIO_IRQ_BELL.enable() };
    // The drum machine's live pads (PLAN M8.30): below everything else, above thread mode (where the players wait
    // for pattern reads, the card and USB).
    embassy_rp::interrupt::SWI_IRQ_0.set_priority(embassy_rp::interrupt::Priority::P3);
    // SAFETY: the handler (PadsJob) is bound above; it does nothing until the drum player sets `drums::PADS_ON`.
    unsafe { embassy_rp::interrupt::SWI_IRQ_0.enable() };
    // The display (PLAN M8.17) on core 0, after the cycle counter (its counters use it).
    let display_on = ui_screen::start(board.display);
    // The status LED: Morse status and an idle heartbeat (UI-13, `morse_led`).
    if let Ok(t) = morse_led::morse_task(board.led.start()) {
        spawner.spawn(t);
    }

    // The Wi-Fi chip's chip select before the reset ends (see `NetPins::hold_cs`), then the codec and the Wi-Fi
    // chip out of reset (one pin, kept high).
    #[cfg(feature = "net-airlift")]
    let wifi = board.net.hold_cs();
    #[cfg(not(feature = "net-airlift"))]
    let wifi = board.net;
    #[cfg(feature = "net-cyw43")]
    let wifi = wifi.with_buffers(wifi_buffers());
    #[cfg(feature = "audio-tlv320")]
    let _reset = board.reset.release().await;

    // The lights (and PIO2's share for the SD card).
    #[cfg(feature = "indicator-neopixel")]
    let (mut pixels, sd_pio) = board.pio2.start();
    #[cfg(feature = "indicator-neopixel")]
    let mut colours = [RGB8::default(); board::PIXELS];
    #[cfg(feature = "indicator-neopixel")]
    {
        colours[0] = RGB8::new(0, 0, BRIGHT);
        pixels.write(&colours).await;
    }

    // SAFETY: `main` runs once, and these statics are borrowed only here: the queue is split into its two ends
    // (the producer stays on core 0, the consumer goes to core 1), and the synth and stack go to core 1 alone.
    // SAFETY: as below: split once here, one end per core.
    let (midi_tx_q, midi_rx_q) = unsafe { (*addr_of_mut!(SEQ_MIDI)).split() };
    // SAFETY: as above.
    let (pcm_tx, pcm_rx) = unsafe { (*addr_of_mut!(PCM)).split() };
    let (producer, consumer, synth, stack, (req_tx, req_rx)) = unsafe {
        let (producer, consumer) = (*addr_of_mut!(EVENTS)).split();
        (
            producer,
            consumer,
            &mut *addr_of_mut!(SYNTH),
            &mut *addr_of_mut!(CORE1_STACK),
            (*addr_of_mut!(PROGRAM_REQUESTS)).split(),
        )
    };
    EVENTS_TX.lock(|p| *p.borrow_mut() = Some(producer));
    // PAT-8: the multi used last, before core 1 starts (it then owns the synth). Not after an early crash: if the
    // restored multi itself made the start-up crash, the next start must still come up (the store survives a
    // reflash).
    if crash::early().in_a_row == 0 {
        if let Some(n) = restore_last_multi(synth) {
            let _ = write!(Out, "multi {n} restored from flash\r\n");
        }
    } else {
        let _ = write!(Out, "multi: not restored (the last start-up crashed)\r\n");
    }
    // The composer in its own task: its stack frames then don't sit on top of `main`'s (13 KB), which overflowed
    // core 0's stack on the board (PLAN M7.10).
    // The generator, USB MIDI in, the file player and the SD card have their task futures in `.psram_bss`
    // (memory.x, PLAN M8.13): only with the PSRAM up.
    let psram_up = pico2plus_synth_firmware::psram::ready();
    if !psram_up {
        morse_led::error(ErrorWord::Psram);
        let _ = write!(
            Out,
            "psram: not found: no generator, USB MIDI in, file player or SD card\r\n"
        );
    }
    if psram_up && let Ok(token) = generator() {
        spawner.spawn(token);
    }

    // The Audio Pack's DAC muted while its clocks start (PLAN M10.4: no click).
    #[cfg(feature = "audio-pcm5100")]
    let mut mute = board.mute.start();
    // Core 1: the audio output first (the codec's PLL runs from BCLK); it sends silence until READY.
    let audio_parts = board.audio;
    spawn_core1(board.core1, stack, move || {
        // SAFETY: each core has its own DWT; nothing else on core 1 uses the core peripherals.
        let mut core = unsafe { cortex_m::Peripherals::steal() };
        core.DCB.enable_trace();
        core.DWT.enable_cycle_counter();
        let i2s = audio_parts.start();
        // SAFETY: only core 1 touches the executor, once.
        let executor = unsafe { (*addr_of_mut!(CORE1_EXECUTOR)).insert(Executor::new()) };
        executor.run(|spawner| {
            if let Ok(token) = audio(i2s, synth, consumer, req_tx, midi_tx_q, pcm_rx) {
                spawner.spawn(token);
            }
        })
    });
    Timer::after_millis(20).await;

    #[cfg(all(feature = "audio-tlv320", not(feature = "auto")))]
    let mut codec = board.codec.start();
    #[cfg(feature = "auto")]
    let mut codec = board.codec.map(board::CodecParts::start);
    #[cfg(feature = "audio-tlv320")]
    let mut result = Ok(());
    #[cfg(feature = "audio-tlv320")]
    for stage in 1..=<board::Codec as AudioControl>::STAGES {
        #[cfg(not(feature = "auto"))]
        let step = AudioControl::step(&mut codec, stage).await;
        // The `auto` build: the Fruit Jam's codec, if that is the board (`codec` an `Option`).
        #[cfg(feature = "auto")]
        let Some(step) = (match &mut codec {
            Some(codec) => Some(AudioControl::step(codec, stage).await),
            None => None,
        }) else {
            break;
        };
        result = step;
        if result.is_err() {
            break;
        }
    }
    #[cfg(feature = "audio-tlv320")]
    if result.is_err() {
        morse_led::error(ErrorWord::Codec);
    }
    // The PCM5100A has nothing to set up: its PLL has locked to BCK (core 1 started 20 ms ago), so it may play.
    #[cfg(feature = "audio-pcm5100")]
    let _ = mute.mute(false);
    #[cfg(feature = "indicator-neopixel")]
    let codec_colour = match result {
        Ok(()) => RGB8::new(0, BRIGHT, 0),
        Err(CodecError::Readback) => RGB8::new(BRIGHT, BRIGHT, 0),
        Err(CodecError::Timeout) => RGB8::new(BRIGHT, 0, BRIGHT),
        Err(CodecError::NoAnswer | CodecError::NotOnBoard) => RGB8::new(BRIGHT, 0, 0),
    };
    #[cfg(feature = "indicator-neopixel")]
    {
        colours[0] = codec_colour;
        pixels.write(&colours).await;
    }
    READY.store(true, Ordering::Relaxed);
    #[cfg(feature = "indicator-neopixel")]
    let ready_at = embassy_time::Instant::now().as_millis() as u32;
    // Core 1 renders from here on: the watchdog may watch it (PLAN M8.12).
    crash::start_watchdog(&STATS.blocks);
    let _ = write!(Out, "\r\n== pico2plus-synth {}\r\n", pico2plus_synth_firmware::VERSION);
    #[cfg(feature = "auto")]
    board::print_detection(&mut Out);
    print_crash(crashes, crash::last().1.as_ref());
    if had_crash {
        morse_led::error(ErrorWord::Crash);
    }
    // The codec stays alive for the speaker's headphone switch.
    #[cfg(all(feature = "audio-tlv320", not(feature = "auto")))]
    if result.is_ok()
        && let Ok(t) = jack_task(codec, board.jack.start(), board.ram)
    {
        spawner.spawn(t);
    }
    #[cfg(feature = "auto")]
    if result.is_ok()
        && let (Some(codec), Some(jack), Some(ram)) = (codec, board.jack, board.fj_ram)
        && let Ok(t) = jack_task(codec, jack.start(), ram)
    {
        spawner.spawn(t);
    }
    // The ESP32-C6 Wi-Fi chip (PLAN M8.23): reset by the codec's pulse above (shared pin, never pulsed again);
    // talked to only on `wifi` commands, in its own task on this core. (The Pico Plus 2 W's CYW43439 is powered by
    // its driver at the first `wifi` command.)
    #[cfg(all(feature = "net-airlift", not(feature = "auto")))]
    if let Ok(t) = wifi::wifi_task(wifi.connect()) {
        spawner.spawn(t);
    }
    // The `auto` build: the board's own Wi-Fi task (its pool in that board's board-only SRAM, `board_ram`).
    #[cfg(feature = "auto")]
    {
        let (fj_net, pico_net) = match wifi.connect() {
            board::NetParts::Airlift(parts) => (Some(parts), None),
            board::NetParts::Cyw43(parts) => (None, Some(Some(parts))),
            board::NetParts::None => (None, Some(None)),
        };
        if let (Some(parts), Some(ram)) = (fj_net, board.fj_ram)
            && let Ok(t) = wifi::wifi_task_fj(parts, ram)
        {
            spawner.spawn(t);
        }
        if let (Some(parts), Some(ram)) = (pico_net, board.pico_ram)
            && let Ok(t) = wifi::wifi_task_pico(parts, ram)
        {
            spawner.spawn(t);
        }
    }
    #[cfg(not(feature = "net-airlift"))]
    if let Ok(t) = wifi::wifi_task(wifi) {
        spawner.spawn(t);
    }

    // USB: serial (CDC-ACM) and MIDI on the USB-C socket. pid.codes test VID/PID: fine for development.
    let driver = board.usb.start();
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("pico2plus-synth");
    config.product = Some("pico2plus-synth");
    config.serial_number = Some("0001");
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    // Sized for what they hold (~210 bytes of configuration: serial, MIDI, mass storage; a 5-byte BOS) with room to
    // spare: SRAM is short (core 0's stack is what's left).
    static mut CONFIG_DESC: [u8; 384] = [0; 384];
    static mut BOS_DESC: [u8; 64] = [0; 64];
    static mut CONTROL_BUF: [u8; 64] = [0; 64];
    static mut CDC_STATE: State<'static> = State::new();
    // SAFETY: `main` runs once, so these buffers are borrowed exactly once, for the rest of the program.
    let (config_desc, bos_desc, control_buf, state) = unsafe {
        (
            &mut *addr_of_mut!(CONFIG_DESC),
            &mut *addr_of_mut!(BOS_DESC),
            &mut *addr_of_mut!(CONTROL_BUF),
            &mut *addr_of_mut!(CDC_STATE),
        )
    };
    let mut builder = embassy_usb::Builder::new(driver, config, config_desc, bos_desc, &mut [], control_buf);
    let (tx, rx) = CdcAcmClass::new(&mut builder, state, 64).split();
    // One MIDI jack each way (shows as "pico2plus-synth"). MIDI out isn't used yet.
    let (midi_tx, midi_rx) = MidiClass::new(&mut builder, 1, 1, 64).split();
    // The SD card as a USB drive (PLAN M8.8): mass storage, SCSI over bulk-only transport.
    #[cfg(all(feature = "storage-sd", not(feature = "auto")))]
    let (msc_out, msc_in) = msc_function(&mut builder);
    // The `auto` build: only on the Fruit Jam (a Pico has no card to offer).
    #[cfg(feature = "auto")]
    let msc = (board::found() == synth_core::board::Board::FruitJam).then(|| msc_function(&mut builder));
    let usb = builder.build();
    // The pull-up is on: a host may reset the bus from now on (PLAN M8.12, the USB guard).
    crash::watch_usb();

    // The lights, 50 times a second (UI-2, SPEC §13.11.2, rules in `synth_core::ui::lights`): pixels 1–4 the notes
    // on parts 1–4 (pixel 1 the codec's state for a second after start-up, or for good if it failed); while a
    // generator or the drum machine plays they pulse with the beat in the section's colour (or show the energy or
    // style for 1 s after a button). Pixel 5: core 1's worst buffer of the last 240 ms, green < 70 %, amber < 90 %,
    // red from 90 % and for 2 s after an underrun.
    #[cfg(feature = "indicator-neopixel")]
    let display = async {
        use synth_core::ui::lights::{self, LoadBand, LoadLight, Show};
        let mut ticker = Ticker::every(Duration::from_millis(20));
        let (mut n, mut beats, mut level) = (0u32, BEATS.load(Ordering::Relaxed), 0u32);
        let mut load = LoadLight::new();
        let mut band = LoadBand::Green;
        loop {
            n = n.wrapping_add(1);
            let now_ms = embassy_time::Instant::now().as_millis() as u32;
            if n.is_multiple_of(12) {
                let worst = SHOW_MAX.swap(0, Ordering::Relaxed);
                band = load.update(worst, BUDGET, STATS.underruns.load(Ordering::Relaxed), now_ms);
            }
            let b = BEATS.load(Ordering::Acquire);
            if b != beats {
                beats = b;
                level = if BEAT_DOWN.load(Ordering::Relaxed) { 256 } else { 128 };
            }
            let gen_on = GEN_ON.load(Ordering::Relaxed);
            let state = lights::State {
                ready_ms: Some(now_ms.wrapping_sub(ready_at)),
                codec_ok: result.is_ok(),
                beats: gen_on || drums::PLAYING.load(Ordering::Relaxed),
                value: gen_on && ENERGY_UNTIL.load(Ordering::Relaxed).wrapping_sub(now_ms) <= 1000,
                parts: STATS.part_activity.load(Ordering::Relaxed),
                load: band,
            };
            // The beat's colour: the section's in gen mode, white for the drum machine.
            let base = if gen_on {
                section_colour(SECTION.load(Ordering::Relaxed))
            } else {
                RGB8::new(BRIGHT, BRIGHT, BRIGHT)
            };
            let scale = |x: u8| (u32::from(x) * level / 256) as u8;
            let pulse = RGB8::new(scale(base.r), scale(base.g), scale(base.b));
            for (i, (c, show)) in colours.iter_mut().zip(lights::pixels(&state)).enumerate() {
                *c = match show {
                    Show::Off | Show::Part { lit: false, .. } => RGB8::default(),
                    Show::Codec => codec_colour,
                    Show::Part { part, lit: true } => part_colour(part),
                    Show::Beat => pulse,
                    Show::Value => value_colour(i as u32),
                    Show::Load(LoadBand::Green) => RGB8::new(0, BRIGHT, 0),
                    Show::Load(LoadBand::Amber) => RGB8::new(BRIGHT, BRIGHT / 2, 0),
                    Show::Load(LoadBand::Red) => RGB8::new(BRIGHT, 0, 0),
                };
            }
            pixels.write(&colours).await;
            // The pulse fades over about a beat.
            level = level * 7 / 8;
            ticker.next().await;
        }
    };

    // Each job in its own task: joined inside `main` their futures were built on its stack (a 13 KB frame, 86 % of
    // core 0's stack with the composer; PLAN M7.10).
    if let Ok(t) = usb_task(usb) {
        spawner.spawn(t);
    }
    if let Ok(t) = serial_task(tx, rx) {
        spawner.spawn(t);
    }
    if psram_up && let Ok(t) = midi_in_task(midi_rx) {
        spawner.spawn(t);
    }
    if let Ok(t) = patch_task(req_rx) {
        spawner.spawn(t);
    }
    if let Ok(t) = midi_out_task(midi_tx, midi_rx_q) {
        spawner.spawn(t);
    }
    if let Ok(t) = console_task() {
        spawner.spawn(t);
    }
    // The microSD card (its 4-bit bus and the SPI fallback, `SdParts::start`); its task owns it.
    #[cfg(all(feature = "storage-sd", not(feature = "auto")))]
    let sd = board.sd.start(sd_pio);
    // The `auto` build: the Fruit Jam's card, if that is the board.
    #[cfg(feature = "auto")]
    let sd = match (board.sd, sd_pio) {
        (Some(sd), Some(pio)) => Some(sd.start(pio)),
        _ => None,
    };
    // The doorbell interrupt moves the file players' audio into the ring (`pcm_top_up`).
    cortex_m::interrupt::free(|_| {
        // SAFETY: interrupts are off on this core, and only the doorbell interrupt (on this core) reads PCM_TX.
        unsafe { *addr_of_mut!(PCM_TX) = Some(pcm_tx) };
    });
    if psram_up && let Ok(t) = midi_file_task() {
        spawner.spawn(t);
    }
    #[cfg(all(feature = "storage-sd", not(feature = "auto")))]
    {
        if psram_up && let Ok(t) = sd_task(sd.spi, sd.cs.start(), sd.sdio, board.ram) {
            spawner.spawn(t);
        }
        if let Ok(t) = card_watch_task(sd.detect, board.ram) {
            spawner.spawn(t);
        }
        if let Ok(t) = msc_task(msc_out, msc_in, board.ram) {
            spawner.spawn(t);
        }
    }
    // No card (`storage-flash`): the same task's commands that need none (network audio, PLAN M10.4).
    #[cfg(not(feature = "storage-sd"))]
    if psram_up && let Ok(t) = nocard_task(board.ram) {
        spawner.spawn(t);
    }
    // The `auto` build: the card's tasks on the Fruit Jam, the no-card task on a Pico (each task's pool in its
    // board's board-only SRAM: `board_ram`).
    #[cfg(feature = "auto")]
    match (sd, msc, board.fj_ram, board.pico_ram) {
        (Some(sd), Some((msc_out, msc_in)), Some(ram), _) => {
            if psram_up && let Ok(t) = sd_task(sd.spi, sd.cs.start(), sd.sdio, ram) {
                spawner.spawn(t);
            }
            if let Ok(t) = card_watch_task(sd.detect, ram) {
                spawner.spawn(t);
            }
            if let Ok(t) = msc_task(msc_out, msc_in, ram) {
                spawner.spawn(t);
            }
        }
        (_, _, _, Some(ram)) => {
            if psram_up && let Ok(t) = nocard_task(ram) {
                spawner.spawn(t);
            }
        }
        _ => {}
    }
    #[cfg(not(feature = "auto"))]
    if let Ok(t) = buttons_task(board.buttons.start()) {
        spawner.spawn(t);
    }
    #[cfg(feature = "auto")]
    match board.buttons.start() {
        board::AnyButtons::Three(b) => {
            if let Ok(t) = buttons_task(b) {
                spawner.spawn(t);
            }
        }
        board::AnyButtons::Five(b, gfx) => {
            if let Some(ram) = board.pico_ram
                && let Ok(t) = buttons_task_five(b, gfx, ram)
            {
                spawner.spawn(t);
            }
        }
    }
    #[cfg(all(feature = "usb-host", not(feature = "auto")))]
    start_usb_keyboard(&spawner, board.usb_host, board.ram);
    #[cfg(feature = "auto")]
    if let (Some(usb_host), Some(ram)) = (board.usb_host, board.fj_ram) {
        start_usb_keyboard(&spawner, usb_host, ram);
    }
    // The menu lives in `.psram_bss` (D-20): no PSRAM, no menu (the display stays blank).
    if display_on && !psram_up {
        let _ = write!(Out, "display: no PSRAM for the menu: the display stays blank\r\n");
    }
    if display_on
        && psram_up
        && let Ok(t) = ui_screen::ui_screen_task()
    {
        spawner.spawn(t);
        if had_crash && let Ok(t) = show_crash_task() {
            spawner.spawn(t);
        }
    }
    #[cfg(feature = "indicator-neopixel")]
    display.await;
    #[cfg(not(feature = "indicator-neopixel"))]
    core::future::pending::<()>().await;
}

/// The `auto` build on a board the probes didn't recognise (PLAN M10.6, SPEC §15.9): no pin but USB's is driven;
/// the console (and USB MIDI's port, unused) on the USB-C socket, saying what was found and what to do.
#[cfg(feature = "auto")]
async fn unknown_board(spawner: Spawner, usb: board::UsbParts, ram: NoBoardRam) -> ! {
    let _ = ram;
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("pico2plus-synth");
    config.product = Some("pico2plus-synth");
    config.serial_number = Some("0001");
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    // The descriptors and control buffer are in the unknown board's board-only SRAM (`board_ram`, `.board_none`),
    // zeroed by its claim (`ram`): their initial values.
    static mut CONFIG_DESC: [u8; 256] = [0; 256];
    static mut BOS_DESC: [u8; 64] = [0; 64];
    static mut CONTROL_BUF: [u8; 64] = [0; 64];
    static mut CDC_STATE: State<'static> = State::new();
    // SAFETY: this runs once (instead of the rest of `main`), so these buffers are borrowed once, for good.
    let (config_desc, bos_desc, control_buf, state) = unsafe {
        (
            &mut *addr_of_mut!(CONFIG_DESC),
            &mut *addr_of_mut!(BOS_DESC),
            &mut *addr_of_mut!(CONTROL_BUF),
            &mut *addr_of_mut!(CDC_STATE),
        )
    };
    let mut builder = embassy_usb::Builder::new(usb.start(), config, config_desc, bos_desc, &mut [], control_buf);
    let (tx, rx) = CdcAcmClass::new(&mut builder, state, 64).split();
    if let Ok(t) = usb_task(builder.build()) {
        spawner.spawn(t);
    }
    // Reaching here is a successful start (PLAN M10.6): the start-up watchdog ends and the normal one
    // runs on core 0's heartbeat (the console task's `crash::alive` every second; no core 1), with the USB guard,
    // so the board stays on this console instead of resetting every ~17 s into the USB bootloader.
    crash::watch_usb();
    crash::start_watchdog_core0_only();
    if let Ok(t) = serial_task(tx, rx) {
        spawner.spawn(t);
    }
    if let Ok(t) = console_task() {
        spawner.spawn(t);
    }
    // Said at start-up and every 10 s (a terminal opened later still sees it).
    loop {
        let _ = write!(Out, "\r\n== pico2plus-synth {}\r\n", pico2plus_synth_firmware::VERSION);
        board::print_detection(&mut Out);
        board::print_probes(&mut Out);
        let _ = write!(
            Out,
            "board: not recognised, so only USB runs (no audio, no pins driven). Flash the board's own UF2 \
             (out/pico2plus-synth-<target>.uf2: `fruitjam`, `pico-plus2-w-audio-gfx`, …), or report the \
             line above (PLAN M10.6). The settings in flash can name the board (`config set board …`, \
             `config save` on the board's own UF2; this image can't write flash without its audio core).\r\n"
        );
        board::print_advice(&mut Out);
        Timer::after_secs(10).await;
    }
}

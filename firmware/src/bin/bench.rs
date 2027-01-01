// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! pico2plus-synth bench: render timings over USB serial, and USB MIDI in echoed on it (PLAN M0.4, M0.5).
//! Flash with `dev/flash.sh --bin bench`, read with `dev/serial.sh round`.
//!
//! Plug the board's USB-C socket into the PC: it appears as a serial port (a COM port on Windows, `/dev/ttyACM0`
//! on Linux). Open it in any terminal (PuTTY, the Arduino serial monitor, `screen`; the speed setting doesn't
//! matter). Send `b` to restart into the USB bootloader (how `dev/flash.sh` flashes without the BOOT button).
//! Every few seconds the firmware renders a set of test cases on core 0 and prints, for each, the CPU
//! cycles one 32-frame block took per stage, averaged over 64 blocks, and the worst block. The budget is 100,000
//! cycles per block at 192 MHz, 48 kHz (D-13; see `pico2plus_synth_firmware::clock`). No audio: this measures only.
//!
//! On the board:
//! - the red LED (GPIO29) blinks twice a second;
//! - NeoPixels 1–3 show a slow, dim colour chase (alive);
//! - NeoPixels 4 and 5 show the load of the case being measured, average and worst block:
//!   green < 25 %, yellow < 50 %, orange < 75 %, red < 100 %, magenta ≥ 100 % (would not keep up).
#![no_std]
#![no_main]

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_executor::Spawner;
use embassy_futures::join::{join, join5};
use embassy_futures::yield_now;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH0, PIO2, USB};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::pio_programs::ws2812::{PioWs2812, PioWs2812Program};
use embassy_rp::usb::Driver;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::pipe::Pipe;
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb::class::cdc_acm::{CdcAcmClass, Receiver, Sender, State};
use embassy_usb::class::midi::{MidiClass, Receiver as MidiReceiver};
use embassy_usb::driver::EndpointError;
use panic_halt as _;
use pico2plus_synth_firmware::clock::{self, CORE_VOLTAGE, SYS_CLOCK_HZ, flash_clkdiv};
use smart_leds::RGB8;
use synth_core::event::{Event, EventKind, Target};
use synth_core::generative::TrackId;
use synth_core::generative::compose::Composer;
use synth_core::midi::parser::{MidiMessage, MidiParser};
use synth_core::midi::usb as midi_usb;
use synth_core::params::{ParamId, ids};
use synth_core::seq::SeqEvent;
use synth_core::seq::pattern::Pattern;
use synth_core::storage::library::factory_patch;
use synth_core::synth::{BlockTiming, Synth};
use synth_core::{BLOCK, SAMPLE_RATE};

/// Names shown by `picotool info`.
#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 3] = [
    embassy_rp::binary_info::rp_program_name!(c"pico2plus-synth"),
    embassy_rp::binary_info::rp_program_description!(c"pico2plus-synth bench over USB serial (PLAN M0.4)"),
    embassy_rp::binary_info::rp_cargo_version!(),
];

bind_interrupts!(struct Irqs {
    PIO2_IRQ_0 => InterruptHandler<PIO2>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>;
    USBCTRL_IRQ => embassy_rp::usb::InterruptHandler<USB>;
});

/// The factory patches (made by `synth-host make-assets`).
static FACTORY: &[u8] = include_bytes!("../../assets/factory.bin");

/// The synth lives in a static: `Synth::new()` is a `const fn`, so it is built at compile time, not on the stack.
/// Thread-mode lock: only the executor touches it, and interrupts (USB) stay on while it renders.
static SYNTH: Mutex<ThreadModeRawMutex, RefCell<Synth>> = Mutex::new(RefCell::new(Synth::new()));

/// Text on its way to the USB serial port. The bench never waits for it: with no terminal open, text that doesn't
/// fit is dropped.
static OUT: Pipe<ThreadModeRawMutex, 4096> = Pipe::new();

/// Load of the case being measured, for NeoPixels 4 and 5.
static SHOW_AVG: AtomicU32 = AtomicU32::new(0);
static SHOW_MAX: AtomicU32 = AtomicU32::new(0);

const NUM_PIXELS: usize = 5;
/// Keep the NeoPixels dim: they are bright and close to the eyes.
const BRIGHT: u8 = 24;

/// CPU cycles in one audio block: SYS_CLOCK_HZ / 48 kHz × 32 (128,000 at 192 MHz).
const CYCLES_PER_BLOCK: u32 = (SYS_CLOCK_HZ as f32 / SAMPLE_RATE * BLOCK as f32) as u32;

/// Blocks rendered before measuring (notes start, caches fill), then blocks measured.
const WARM_UP: usize = 16;
const MEASURED: u32 = 64;

/// Test patches (factory index, label): poly pads/keys, so N notes give N voices.
const PATCHES: [(usize, &str); 3] = [(2, "sub pad"), (8, "fm epiano"), (17, "wt vowel")];
const VOICES: [u8; 5] = [0, 1, 4, 8, 16];
/// The drum kit (factory 033) and its instruments' notes: kick, snare, clap, closed hat, open hat, tom, perc.
const DRUM_KIT: usize = 32;
const DRUM_NOTES: [u8; 7] = [36, 38, 39, 42, 46, 45, 49];
const DRUM_HITS: [u8; 3] = [1, 4, 7];

/// Writes to [`OUT`], dropping what doesn't fit.
struct Out;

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

fn chase_colour(step: usize, pixel: usize) -> RGB8 {
    match (step + pixel) % 4 {
        0 => RGB8::new(BRIGHT, 0, 0),
        1 => RGB8::new(0, BRIGHT, 0),
        2 => RGB8::new(0, 0, BRIGHT),
        _ => RGB8::new(0, 0, 0),
    }
}

fn load_colour(cycles: u32) -> RGB8 {
    match cycles / (CYCLES_PER_BLOCK / 4).max(1) {
        0 => RGB8::new(0, BRIGHT, 0),          // < 25 %: green
        1 => RGB8::new(BRIGHT, BRIGHT, 0),     // < 50 %: yellow
        2 => RGB8::new(BRIGHT, BRIGHT / 3, 0), // < 75 %: orange
        3 => RGB8::new(BRIGHT, 0, 0),          // < 100 %: red
        _ => RGB8::new(BRIGHT, 0, BRIGHT),     // over budget: magenta
    }
}

fn set(s: &mut Synth, id: ParamId, value: f32) {
    s.handle_event(&Event::now(EventKind::SetParam { part: 0, id, value }));
}

/// Effects on (with sends from part 0) or off.
fn set_fx(s: &mut Synth, on: bool) {
    let v = if on { 1.0 } else { 0.0 };
    for id in [ids::CHORUS_ON, ids::DELAY_ON, ids::REVERB_ON] {
        set(s, id, v);
    }
    set(s, ids::PART_SEND_CHORUS, 0.25 * v);
    set(s, ids::PART_SEND_DELAY, 0.25 * v);
    set(s, ids::PART_SEND_REVERB, 0.3 * v);
}

fn cycles() -> u32 {
    cortex_m::peripheral::DWT::cycle_count()
}

/// One block, timed. Runs from RAM: with fat LTO the whole synth is inlined into this function, so it must be
/// placed explicitly (memory.x), or it runs from flash through the 16 KB cache, which it doesn't fit.
#[inline(never)]
#[unsafe(link_section = ".ram_text.render_block")]
fn render_block() -> (BlockTiming, u8) {
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
        let t = s.process_block_timed(&mut left, &mut right, &mut cycles);
        (t, s.stats().voices_active)
    })
}

/// One case: `voices` notes of factory patch `patch`, effects on or off. Prints one line. For the drum kit the notes
/// are its instruments' (one hit each, all at once).
async fn measure(patch: usize, label: &str, voices: u8, fx: bool) {
    // Silence what the last case left (all sound off, then let fades and effect tails go).
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        s.handle_event(&Event::now(EventKind::Panic));
        if let Some(p) = factory_patch(FACTORY, patch) {
            s.load_patch(0, &p);
        }
        set_fx(&mut s, fx);
    });
    for _ in 0..200 {
        render_block();
        yield_now().await;
    }
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        for i in 0..voices {
            s.handle_event(&Event::now(EventKind::NoteOn {
                to: Target::Part(0),
                note: if patch == DRUM_KIT {
                    DRUM_NOTES[usize::from(i) % DRUM_NOTES.len()]
                } else {
                    40 + 3 * i
                },
                velocity: 100,
            }));
        }
    });
    for _ in 0..WARM_UP {
        render_block();
        yield_now().await;
    }
    let mut sum = BlockTiming::default();
    let mut worst = 0u32;
    let mut active = 0u8;
    for _ in 0..MEASURED {
        let (t, a) = render_block();
        active = a;
        worst = worst.max(t.total());
        sum.control += t.control;
        sum.voices += t.voices;
        sum.mix += t.mix;
        sum.fx_configure += t.fx_configure;
        for k in 0..3 {
            sum.fx[k] += t.fx[k];
        }
        sum.fx_other += t.fx_other;
        sum.master += t.master;
        yield_now().await;
    }
    let avg = |x: u32| x / MEASURED;
    let total = avg(sum.total());
    SHOW_AVG.store(total, Ordering::Relaxed);
    SHOW_MAX.store(worst, Ordering::Relaxed);
    let _ = write!(
        Out,
        "{label:<9} {voices:>2} {active:>2}  {:<3} {total:>7} {worst:>7} {:>4}% | {:>6} {:>7} {:>6} {:>5} {:>6} {:>6} {:>6} {:>5} {:>6}\r\n",
        if fx { "on" } else { "off" },
        total / (CYCLES_PER_BLOCK / 100),
        avg(sum.control),
        avg(sum.voices),
        avg(sum.mix),
        avg(sum.fx_configure),
        avg(sum.fx[0]),
        avg(sum.fx[1]),
        avg(sum.fx[2]),
        avg(sum.fx_other),
        avg(sum.master),
    );
}

/// Cycles of `f`, the fastest of 8 runs (so an interrupt in one run doesn't count). Inlined, so the measured
/// code is compiled into the caller and runs from wherever the caller runs (RAM for `micro_bench`).
#[inline(always)]
fn time(mut f: impl FnMut()) -> u32 {
    let mut best = u32::MAX;
    for _ in 0..8 {
        let t0 = cycles();
        f();
        best = best.min(cycles().wrapping_sub(t0));
    }
    best
}

const MICRO: usize = 18;

/// Building blocks on their own: cycles for 32 samples (one block), or for one call where marked.
#[inline(never)]
#[unsafe(link_section = ".ram_text.micro_bench")]
fn micro_bench() -> [(&'static str, u32); MICRO] {
    use core::hint::black_box;
    use synth_core::dsp::delay_line::DelayLineI16;
    use synth_core::dsp::fastmath::{exp2, sin_cycles, sin_lookup};
    use synth_core::dsp::osc::{Osc, Shape};
    use synth_core::dsp::svf::Svf;
    use synth_core::engine::VoiceCtx;
    use synth_core::engine::filter::FilterSection;
    use synth_core::engine::fm::FmVoice;
    use synth_core::engine::sub::SubVoice;
    use synth_core::fx::eq::Eq3;
    use synth_core::fx::limiter::Limiter;
    use synth_core::modulation::env::Env;
    use synth_core::modulation::matrix::ModValues;
    use synth_core::patch::Patch;
    use synth_core::synth::PartBuses;

    let patch = Patch::new();
    let mods = ModValues::new();
    let ctx = VoiceCtx {
        note: 57.0,
        a4_hz: 440.0,
    };
    let mut out = [0.0_f32; BLOCK];
    let mut r = [("", 0u32); MICRO];
    let mut k = 0;
    let mut put = |name: &'static str, c: u32| {
        if let Some(slot) = r.get_mut(k) {
            *slot = (name, c);
        }
        k += 1;
    };

    let mut osc = Osc::new();
    osc.set_freq(110.0);
    put(
        "osc saw",
        time(|| {
            for o in out.iter_mut() {
                *o = osc.value(black_box(Shape::Saw), 0.5);
                osc.advance();
            }
        }),
    );
    put(
        "osc pulse",
        time(|| {
            for o in out.iter_mut() {
                *o = osc.value(black_box(Shape::Pulse), 0.5);
                osc.advance();
            }
        }),
    );
    let mut svf = Svf::new();
    put("svf.set (1 call)", time(|| svf.set(black_box(1000.0), 0.5)));
    put(
        "svf",
        time(|| {
            for o in out.iter_mut() {
                *o = svf.process(black_box(0.3)).low;
            }
        }),
    );
    let mut filter = FilterSection::new();
    filter.control(&patch, &mods, 60.0);
    put("filter section", time(|| filter.process(black_box(&mut out))));
    put(
        "filter control (1)",
        time(|| filter.control(black_box(&patch), &mods, 60.0)),
    );
    let mut sub = SubVoice::new(1);
    sub.control(&patch, &mods, &ctx);
    put("sub voice render", time(|| sub.render(black_box(&mut out))));
    put(
        "sub voice control (1)",
        time(|| sub.control(black_box(&patch), &mods, &ctx)),
    );
    let mut fm = FmVoice::new();
    fm.note_on(&patch, 57, 1.0, false);
    fm.control(&patch, &mods, &ctx);
    put("fm voice render", time(|| fm.render(black_box(&mut out))));
    put(
        "fm voice control (1)",
        time(|| fm.control(black_box(&patch), &mods, &ctx)),
    );
    let mut env = Env::with_defaults();
    env.gate_on(1.0);
    put(
        "env tick",
        time(|| {
            for o in out.iter_mut() {
                *o = env.tick();
            }
        }),
    );
    let mut eq = Eq3::new();
    eq.set(3.0, -2.0, 1.0);
    put(
        "eq (stereo)",
        time(|| {
            for o in out.iter_mut() {
                *o = eq.process(black_box(0.3), 0.2).0;
            }
        }),
    );
    let mut lim = Limiter::new();
    put(
        "limiter",
        time(|| {
            for o in out.iter_mut() {
                *o = lim.process(black_box(0.3), 0.2).0;
            }
        }),
    );
    let mut line: DelayLineI16<1024> = DelayLineI16::new();
    put(
        "i16 line read+write",
        time(|| {
            for o in out.iter_mut() {
                *o = line.read(black_box(300.5));
                line.write(*o * 0.5 + 0.1);
            }
        }),
    );
    put(
        "sin_cycles + exp2",
        time(|| {
            for (i, o) in out.iter_mut().enumerate() {
                let x = black_box(i as f32 * 0.03);
                *o = sin_cycles(x) + exp2(x);
            }
        }),
    );
    put(
        "sin_lookup",
        time(|| {
            for (i, o) in out.iter_mut().enumerate() {
                *o = sin_lookup(black_box(i as f32 * 0.03));
            }
        }),
    );
    put(
        "patch.get x32",
        time(|| {
            for (i, o) in out.iter_mut().enumerate() {
                *o = patch.get(black_box(ParamId(i as u16 * 3)));
            }
        }),
    );
    put(
        "clear part buses",
        time(|| {
            black_box(PartBuses::new());
        }),
    );
    black_box(&out);
    r
}

async fn bench() -> ! {
    let mut round = 0u32;
    loop {
        round += 1;
        let _ = write!(
            Out,
            "\r\n== pico2plus-synth bench, round {round}: CPU cycles per {BLOCK}-frame block on core 0 \
             (budget {CYCLES_PER_BLOCK} at {} MHz)\r\n\
             Clock: clk_sys {} Hz, core voltage {}, flash SCK = clk_sys / {}\r\n\
             Building blocks (one block of 32 samples; \"(1)\" = one call):\r\n",
            SYS_CLOCK_HZ / 1_000_000,
            embassy_rp::clocks::clk_sys_freq(),
            CORE_VOLTAGE,
            flash_clkdiv()
        );
        for (name, c) in micro_bench() {
            let _ = write!(
                Out,
                "  {name:<22} {c:>6} cycles  ({:>4} per sample)\r\n",
                c / BLOCK as u32
            );
        }
        let _ = write!(
            Out,
            "patch    notes act fx    avg   worst  load |  ctrl  voices    mix  fxcfg chorus  delay reverb fxoth master\r\n"
        );
        for (patch, label) in PATCHES {
            for voices in VOICES {
                for fx in [false, true] {
                    measure(patch, label, voices, fx).await;
                }
            }
        }
        for voices in DRUM_HITS {
            for fx in [false, true] {
                measure(DRUM_KIT, "drums", voices, fx).await;
            }
        }
        sequencer_bench().await;
        sid_bench().await;
        SYNTH.lock(|s| s.borrow_mut().handle_event(&Event::now(EventKind::Panic)));
        Timer::after_secs(5).await;
    }
}

/// A generated bar (a drop of `g3 s=1`: every role) for the sequencer row. In a static: 6.9 KB.
static PATTERN: Mutex<ThreadModeRawMutex, RefCell<Pattern>> = Mutex::new(RefCell::new(Pattern::new()));

/// The sequencer alone (`Sequencer::run_block`, events not played): a dense generated bar, repeated for 2 bars of
/// blocks. Prints the average and worst cycles per block.
async fn sequencer_bench() {
    let id = TrackId::parse("g3 s=1").unwrap_or(TrackId {
        version: 1,
        style: synth_core::generative::style::StyleId::House,
        seed: 1,
        mood: Default::default(),
        meter: synth_core::generative::style::Meter::Four4,
    });
    let mut c = Composer::new(&id);
    let mut loads = [None; synth_core::NUM_PARTS];
    // The first bar of the first drop (section 2), 9th bar of it (the open hat and the arp are in by then).
    let mut best = 0;
    for _ in 0..200 {
        let done = PATTERN.lock(|p| {
            let mut p = p.borrow_mut();
            let more = c.next_bar(&mut p, &mut loads);
            best = p.n_tracks;
            !more || (p.marker.section == 2 && c.plan().at(p.marker.bar).pos == 8)
        });
        if done {
            break;
        }
        yield_now().await;
    }
    let blocks = (2.0 * 240.0 / c.bpm() as f32 * SAMPLE_RATE / BLOCK as f32) as u32;
    let (mut sum, mut worst, mut events) = (0u32, 0u32, 0u32);
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        s.handle_event(&Event::now(EventKind::Seq(SeqEvent::Start)));
    });
    for _ in 0..blocks {
        let c = SYNTH.lock(|s| {
            let mut s = s.borrow_mut();
            let seq = s.sequencer();
            if seq.wants_pattern() {
                PATTERN.lock(|p| seq.submit(&p.borrow()));
            }
            let t0 = cycles();
            seq.run_block();
            let c = cycles().wrapping_sub(t0);
            events += seq.last_events().len() as u32;
            c
        });
        sum += c;
        worst = worst.max(c);
        yield_now().await;
    }
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        s.handle_event(&Event::now(EventKind::Seq(SeqEvent::Stop)));
        s.sequencer().run_block();
    });
    let _ = write!(
        Out,
        "sequencer ({best} tracks, {events} events in {blocks} blocks): avg {} worst {} cycles per block ({}% of the budget at worst)\r\n",
        sum / blocks.max(1),
        worst,
        worst / (CYCLES_PER_BLOCK / 100)
    );
}

/// One block of the SID synth in SRAM, as the main firmware runs it (its `sid_render`).
#[inline(never)]
#[unsafe(link_section = ".ram_text.sid_render")]
fn sid_render(s: &mut synth_core::sid::synth::SidSynth, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
    s.render(l, r);
}

/// The SID set (PLAN M9.3, SPEC §13.16.5): `SidSynth` rendering one chip (two melodic voices and the drums) and two
/// chips (five melodic voices and the drums: all six voices), 6581, live mode, for 1.5 s of blocks with a kick or a hat
/// every 80 ms. Prints the average and worst cycles per block.
async fn sid_bench() {
    use synth_core::sid::chip::Model;
    use synth_core::sid::synth::{Mode, SidSynth};
    for (chips, label) in [(1u8, "SID 1 chip"), (2, "SID 2 chips, 6 voices")] {
        let mut s = SidSynth::new(chips, Model::Mos6581, Mode::Live);
        let melodic = if chips == 2 { 5 } else { 2 };
        for ch in 0..melodic {
            s.midi(0, 0x90 | ch, 40 + 7 * ch, 100);
        }
        let blocks = (1.5 * SAMPLE_RATE / BLOCK as f32) as u32;
        let (mut sum, mut worst) = (0u32, 0u32);
        for b in 0..blocks {
            if b % 120 == 0 {
                s.midi(0, 0x99, if b % 240 == 0 { 36 } else { 42 }, 100);
            }
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            let t0 = cycles();
            sid_render(&mut s, &mut l, &mut r);
            let c = cycles().wrapping_sub(t0);
            core::hint::black_box(&l);
            sum += c;
            worst = worst.max(c);
            if b % 16 == 0 {
                yield_now().await;
            }
        }
        let _ = write!(
            Out,
            "{label}: avg {} worst {} cycles per block ({}% of the budget on average)\r\n",
            sum / blocks.max(1),
            worst,
            sum / blocks.max(1) / (CYCLES_PER_BLOCK / 100)
        );
    }
}

/// Copies [`OUT`] to the serial port whenever the PC is connected.
async fn serial_out(tx: &mut Sender<'static, Driver<'static, USB>>) -> ! {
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

/// Commands from the PC, one character each:
/// - `b`: restart into the RP2350's USB bootloader (the RP2350 drive appears, ready for a UF2), so the board can be
///   flashed without holding BOOT (`dev/flash.sh` sends it).
async fn serial_in(rx: &mut Receiver<'static, Driver<'static, USB>>) -> ! {
    let mut buf = [0u8; 64];
    loop {
        rx.wait_connection().await;
        while let Ok(n) = rx.read_packet(&mut buf).await {
            if buf[..n].contains(&b'b') {
                let _ = write!(Out, "\r\n== rebooting into the USB bootloader\r\n");
                Timer::after_millis(100).await; // let the message go out
                embassy_rp::rom_data::reset_to_usb_boot(0, 0);
            }
        }
    }
}

/// USB MIDI in, echoed on the console as raw bytes and the parsed message (PLAN M0.5, temporary). Clock and
/// active sensing aren't echoed: a DAW sends clock 24 times per beat.
async fn midi_in(rx: &mut MidiReceiver<'static, Driver<'static, USB>>) -> ! {
    let mut buf = [0u8; 64];
    let mut parser = MidiParser::new();
    loop {
        rx.wait_connection().await;
        while let Ok(n) = rx.read_packet(&mut buf).await {
            for bytes in midi_usb::packets(&buf[..n]) {
                for &b in bytes {
                    match parser.push(b) {
                        None | Some(MidiMessage::Clock | MidiMessage::ActiveSensing) => {}
                        Some(m) => {
                            let _ = write!(Out, "midi");
                            for x in bytes {
                                let _ = write!(Out, " {x:02X}");
                            }
                            let _ = write!(Out, "  {m:?}\r\n");
                        }
                    }
                }
            }
        }
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(clock::config());

    if let Some(mut core) = cortex_m::Peripherals::take() {
        core.DCB.enable_trace();
        core.DWT.enable_cycle_counter();
    }

    let mut led = Output::new(p.PIN_29, Level::High); // high = off
    // NeoPixels on PIO2 (GPIO32 needs the PIO's GPIO window 16–47; see HARDWARE.md).
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO2, Irqs);
    let program = PioWs2812Program::new(&mut common);
    let mut pixels = PioWs2812::new(&mut common, sm0, p.DMA_CH0, Irqs, p.PIN_32, &program);

    // USB serial (CDC-ACM) on the USB-C socket. pid.codes test VID/PID: fine for development, not for release.
    let driver = Driver::new(p.USB, Irqs);
    let mut config = embassy_usb::Config::new(0x1209, 0x0001);
    config.manufacturer = Some("pico2plus-synth");
    config.product = Some("pico2plus-synth");
    config.serial_number = Some("0001");
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    static mut CONFIG_DESC: [u8; 512] = [0; 512];
    static mut BOS_DESC: [u8; 256] = [0; 256];
    static mut CONTROL_BUF: [u8; 64] = [0; 64];
    static mut CDC_STATE: State<'static> = State::new();
    // SAFETY: `main` runs once, so these buffers are borrowed exactly once, for the rest of the program.
    let (config_desc, bos_desc, control_buf, state) = unsafe {
        (
            &mut *core::ptr::addr_of_mut!(CONFIG_DESC),
            &mut *core::ptr::addr_of_mut!(BOS_DESC),
            &mut *core::ptr::addr_of_mut!(CONTROL_BUF),
            &mut *core::ptr::addr_of_mut!(CDC_STATE),
        )
    };
    let mut builder = embassy_usb::Builder::new(driver, config, config_desc, bos_desc, &mut [], control_buf);
    let (mut tx, mut rx) = CdcAcmClass::new(&mut builder, state, 64).split();
    // USB MIDI: one jack each way (shows as "pico2plus-synth"). MIDI out isn't used yet.
    let (_midi_tx, mut midi_rx) = MidiClass::new(&mut builder, 1, 1, 64).split();
    let mut usb = builder.build();

    let display = async {
        let mut ticker = Ticker::every(Duration::from_millis(250));
        let mut step = 0usize;
        loop {
            led.toggle();
            let mut colours = [RGB8::default(); NUM_PIXELS];
            for (i, c) in colours.iter_mut().take(3).enumerate() {
                *c = chase_colour(step, i);
            }
            colours[3] = load_colour(SHOW_AVG.load(Ordering::Relaxed));
            colours[4] = load_colour(SHOW_MAX.load(Ordering::Relaxed));
            pixels.write(&colours).await;
            step = step.wrapping_add(1);
            ticker.next().await;
        }
    };

    join(
        join5(usb.run(), serial_out(&mut tx), serial_in(&mut rx), bench(), display),
        midi_in(&mut midi_rx),
    )
    .await;
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! End-to-end test: the real synth through the codec (a step towards PLAN M1.6, before the performance work is done).
//!
//! A 16-step riff at 125 BPM plays a factory patch on part 0. The synth renders on core 0 in the audio task, 4 blocks
//! (128 frames) per DMA buffer, while the other buffer plays.
//!
//! On the board:
//! - Button 1: next factory patch (wavetable patches take a moment to build their tables: a short gap).
//! - Button 2: hold to stop the riff.
//! - Button 3: effects on/off (chorus, delay and reverb sends on part 0). They start off, to keep the load down.
//! - NeoPixel 1: codec status, as in the tone test (green = ready, red/yellow/magenta = problem).
//! - NeoPixel 2: engine of the current patch: red = subtractive, green = FM, blue = wavetable.
//! - NeoPixel 3: dim white while the effects are on.
//! - NeoPixels 4 and 5: render load over the last quarter second, average and worst buffer, as a share of the
//!   real-time budget: green < 25 %, yellow < 50 %, orange < 75 %, red < 100 %, magenta ≥ 100 %. Magenta on
//!   pixel 5 means a buffer came late: you will hear a click or stutter there.
//! - Red LED: heartbeat.
#![no_std]
#![no_main]

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{DMA_CH0, DMA_CH1, I2C0, PIO0, PIO2};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::pio_programs::i2s::{PioI2sOut, PioI2sOutProgram};
use embassy_rp::pio_programs::ws2812::{PioWs2812, PioWs2812Program};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_time::{Duration, Ticker, Timer};
use panic_halt as _;
use pico2plus_synth_firmware::clock::{self, SYS_CLOCK_HZ};
use pico2plus_synth_firmware::drivers::tlv320::{Codec, CodecError, STAGES};
use smart_leds::RGB8;
use synth_core::engine::EngineKind;
use synth_core::event::{Event, EventKind, Target};
use synth_core::params::ids;
use synth_core::storage::library::{factory_count, factory_patch};
use synth_core::synth::Synth;
use synth_core::{BLOCK, SAMPLE_RATE};

#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 2] = [
    embassy_rp::binary_info::rp_program_name!(c"pico2plus-synth play test"),
    embassy_rp::binary_info::rp_program_description!(c"Synth through the codec (end-to-end test)"),
];

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO2_IRQ_0 => InterruptHandler<PIO2>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>, embassy_rp::dma::InterruptHandler<DMA_CH1>;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
});

static FACTORY: &[u8] = include_bytes!("../../assets/factory.bin");
/// Thread-mode lock: only the executor touches the synth, and interrupts stay on while it renders.
static SYNTH: Mutex<ThreadModeRawMutex, RefCell<Synth>> = Mutex::new(RefCell::new(Synth::new()));

/// Blocks per DMA buffer.
const BLOCKS: usize = 4;
const FRAMES: usize = BLOCKS * BLOCK;
/// CPU cycles one buffer may take: 192 MHz / 48 kHz × 128 = 512,000.
const BUDGET: u32 = (SYS_CLOCK_HZ as f32 / SAMPLE_RATE * FRAMES as f32) as u32;
/// One 16th note at 125 BPM is 0.12 s = 180 blocks.
const STEP_BLOCKS: u32 = 180;
const GATE_BLOCKS: u32 = 90;
const RIFF: [u8; 16] = [45, 45, 57, 45, 48, 45, 55, 45, 43, 43, 55, 43, 40, 52, 43, 47];
const BRIGHT: u8 = 24;

/// Load figures for the display: worst buffer, and the sum and count of buffers since the last read.
static LOAD_MAX: AtomicU32 = AtomicU32::new(0);
static LOAD_SUM: AtomicU32 = AtomicU32::new(0);
static LOAD_COUNT: AtomicU32 = AtomicU32::new(0);
static PATCH: AtomicUsize = AtomicUsize::new(0);
static FX_ON: AtomicBool = AtomicBool::new(false);
/// Set once the codec is set up: until then the audio task sends silence (but keeps BCLK running for the PLL).
static READY: AtomicBool = AtomicBool::new(false);

fn load_patch(s: &mut Synth, index: usize) {
    if let Some(p) = factory_patch(FACTORY, index) {
        s.load_patch(0, &p);
    }
}

fn set(s: &mut Synth, id: synth_core::params::ParamId, value: f32) {
    s.handle_event(&Event::now(EventKind::SetParam { part: 0, id, value }));
}

fn set_fx(s: &mut Synth, on: bool) {
    let v = if on { 1.0 } else { 0.0 };
    for id in [ids::CHORUS_ON, ids::DELAY_ON, ids::REVERB_ON] {
        set(s, id, v);
    }
    set(s, ids::PART_SEND_CHORUS, 0.25 * v);
    set(s, ids::PART_SEND_DELAY, 0.25 * v);
    set(s, ids::PART_SEND_REVERB, 0.3 * v);
}

/// Edge detection for a button (pressed = low).
struct Button {
    pin: Input<'static>,
    was: bool,
}

impl Button {
    fn new(pin: Input<'static>) -> Self {
        Button { pin, was: false }
    }
    fn held(&self) -> bool {
        self.pin.is_low()
    }
    /// True once per press.
    fn pressed(&mut self) -> bool {
        let now = self.held();
        let edge = now && !self.was;
        self.was = now;
        edge
    }
}

/// One block into `out` as 16-bit stereo I2S words. Runs from RAM (memory.x): with fat LTO the whole synth is
/// inlined here, and from flash it wouldn't fit the 16 KB cache.
#[inline(never)]
#[unsafe(link_section = ".ram_text.render_into")]
fn render_into(s: &mut Synth, out: &mut [u32; BLOCK]) {
    let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
    s.process_block(&mut left, &mut right);
    for (word, (l, r)) in out.iter_mut().zip(left.iter().zip(right.iter())) {
        let l = (l * 32767.0) as i16 as u16;
        let r = (r * 32767.0) as i16 as u16;
        *word = (u32::from(l) << 16) | u32::from(r);
    }
}

#[embassy_executor::task]
async fn audio(mut i2s: PioI2sOut<'static, PIO0, 0>, mut next: Button, stop: Button, mut fx: Button) {
    let mut buffers = [[0u32; FRAMES]; 2];
    let mut front = 0;
    let mut block: u32 = 0;
    let mut note: Option<u8> = None;
    let patches = factory_count(FACTORY).max(1);
    loop {
        let (a, b) = buffers.split_at_mut(1);
        let (playing, filling) = if front == 0 {
            (&a[0], &mut b[0])
        } else {
            (&b[0], &mut a[0])
        };
        let transfer = i2s.write(playing);
        if !READY.load(Ordering::Relaxed) {
            transfer.await;
            front ^= 1;
            continue;
        }

        let start = cortex_m::peripheral::DWT::cycle_count();
        SYNTH.lock(|s| {
            let mut s = s.borrow_mut();
            if next.pressed() {
                let p = (PATCH.load(Ordering::Relaxed) + 1) % patches;
                PATCH.store(p, Ordering::Relaxed);
                if let Some(n) = note.take() {
                    s.handle_event(&Event::now(EventKind::NoteOff {
                        to: Target::Part(0),
                        note: n,
                        velocity: 0,
                    }));
                }
                load_patch(&mut s, p);
            }
            if fx.pressed() {
                let on = !FX_ON.load(Ordering::Relaxed);
                FX_ON.store(on, Ordering::Relaxed);
                set_fx(&mut s, on);
            }
            for chunk in filling.as_chunks_mut::<BLOCK>().0 {
                // The riff: a note on at each step, off half way.
                let pos = block % STEP_BLOCKS;
                if (pos == GATE_BLOCKS || pos == 0)
                    && let Some(n) = note.take()
                {
                    s.handle_event(&Event::now(EventKind::NoteOff {
                        to: Target::Part(0),
                        note: n,
                        velocity: 0,
                    }));
                }
                if pos == 0 && !stop.held() {
                    let step = (block / STEP_BLOCKS) as usize % RIFF.len();
                    let n = RIFF[step];
                    s.handle_event(&Event::now(EventKind::NoteOn {
                        to: Target::Part(0),
                        note: n,
                        velocity: if step.is_multiple_of(4) { 120 } else { 90 },
                    }));
                    note = Some(n);
                }
                block = block.wrapping_add(1);

                render_into(&mut s, chunk);
            }
        });
        let cycles = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start);
        LOAD_MAX.fetch_max(cycles, Ordering::Relaxed);
        LOAD_SUM.fetch_add(cycles / 16, Ordering::Relaxed);
        LOAD_COUNT.fetch_add(1, Ordering::Relaxed);

        transfer.await;
        front ^= 1;
    }
}

fn load_colour(cycles: u32) -> RGB8 {
    match cycles / (BUDGET / 4).max(1) {
        0 => RGB8::new(0, BRIGHT, 0),
        1 => RGB8::new(BRIGHT, BRIGHT, 0),
        2 => RGB8::new(BRIGHT, BRIGHT / 3, 0),
        3 => RGB8::new(BRIGHT, 0, 0),
        _ => RGB8::new(BRIGHT, 0, BRIGHT),
    }
}

fn engine_colour(index: usize) -> RGB8 {
    match factory_patch(FACTORY, index).map(|p| EngineKind::of(&p)) {
        Some(EngineKind::Fm) => RGB8::new(0, BRIGHT, 0),
        Some(EngineKind::Wavetable) => RGB8::new(0, 0, BRIGHT),
        Some(_) => RGB8::new(BRIGHT, 0, 0),
        None => RGB8::default(),
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(clock::config());
    if let Some(mut core) = cortex_m::Peripherals::take() {
        core.DCB.enable_trace();
        core.DWT.enable_cycle_counter();
    }
    let mut led = Output::new(p.PIN_29, Level::High); // high = off

    // Codec out of reset (GPIO22, shared with the ESP32-C6).
    let mut reset = Output::new(p.PIN_22, Level::Low);
    Timer::after_millis(10).await;
    reset.set_high();
    Timer::after_millis(10).await;

    // NeoPixels on their own PIO block (GPIO32 needs PIO GPIO window 16–47; see HARDWARE.md).
    let Pio {
        common: mut px_common,
        sm0: px_sm,
        ..
    } = Pio::new(p.PIO2, Irqs);
    let ws_program = PioWs2812Program::new(&mut px_common);
    let mut pixels = PioWs2812::new(&mut px_common, px_sm, p.DMA_CH1, Irqs, p.PIN_32, &ws_program);
    let mut colours = [RGB8::default(); 5];
    colours[0] = RGB8::new(0, 0, BRIGHT);
    pixels.write(&colours).await;

    // Synth: first factory patch, effects off.
    SYNTH.lock(|s| {
        let mut s = s.borrow_mut();
        load_patch(&mut s, 0);
        set_fx(&mut s, false);
    });

    // I2S first: the codec's PLL runs from BCLK, so the audio task starts now and sends silence until READY.
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO0, Irqs);
    let i2s_program = PioI2sOutProgram::new(&mut common);
    let mut i2s = PioI2sOut::new(
        &mut common,
        sm0,
        p.DMA_CH0,
        Irqs,
        p.PIN_24, // data
        p.PIN_26, // BCLK
        p.PIN_27, // LRCLK
        SAMPLE_RATE as u32,
        16,
        &i2s_program,
    );
    i2s.start();
    let next = Button::new(Input::new(p.PIN_0, Pull::Up));
    let stop = Button::new(Input::new(p.PIN_4, Pull::Up));
    let fx = Button::new(Input::new(p.PIN_5, Pull::Up));
    spawner.spawn(audio(i2s, next, stop, fx).expect("spawn the audio task"));
    Timer::after_millis(20).await;

    let i2c = I2c::new_async(p.I2C0, p.PIN_21, p.PIN_20, Irqs, i2c::Config::default());
    let mut codec = Codec::new(i2c, true);
    let mut result = Ok(());
    for stage in 1..=STAGES {
        result = codec.step(stage).await;
        if result.is_err() {
            break;
        }
    }
    colours[0] = match result {
        Ok(()) => RGB8::new(0, BRIGHT, 0),
        Err(CodecError::Readback) => RGB8::new(BRIGHT, BRIGHT, 0),
        Err(CodecError::Timeout) => RGB8::new(BRIGHT, 0, BRIGHT),
        Err(CodecError::NoAnswer | CodecError::NotOnBoard) => RGB8::new(BRIGHT, 0, 0),
    };
    pixels.write(&colours).await;

    // Only now start the riff.
    READY.store(true, Ordering::Relaxed);

    let mut ticker = Ticker::every(Duration::from_millis(250));
    loop {
        led.toggle();
        let worst = LOAD_MAX.swap(0, Ordering::Relaxed);
        let sum = LOAD_SUM.swap(0, Ordering::Relaxed);
        let count = LOAD_COUNT.swap(0, Ordering::Relaxed).max(1);
        colours[1] = engine_colour(PATCH.load(Ordering::Relaxed));
        colours[2] = if FX_ON.load(Ordering::Relaxed) {
            RGB8::new(BRIGHT / 3, BRIGHT / 3, BRIGHT / 3)
        } else {
            RGB8::default()
        };
        colours[3] = load_colour(sum / count * 16);
        colours[4] = load_colour(worst);
        pixels.write(&colours).await;
        ticker.next().await;
    }
}

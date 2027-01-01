// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sound-out test (PLAN M0.3): a plain 440 Hz sine on the TLV320DAC3100's headphone and speaker outputs.
//!
//! No synth involved, so that if it stays silent there are only a few things to check. The codec register sequence
//! follows Adafruit's CircuitPython TLV320DAC3100 driver (PLL fed from BCLK, 48 kHz, 16-bit I2S); see HARDWARE.md.
//!
//! On the board:
//! - NeoPixel 1 = codec status: blue while setting up; **green** = codec answered and every check passed;
//!   **red** = no answer at I2C address 0x18; **yellow** = it answered but a read-back was wrong;
//!   **magenta** = an I2C transfer never finished (timed out after 50 ms).
//! - NeoPixels 2–5 light dim white, live, as stages finish (1 reset, 2 clocks, 3 DAC + headphones, 4 speaker);
//!   NeoPixel 1 turns cyan during the final read-backs. If nothing answered at all, NeoPixel 5 shows a bus scan:
//!   green = some other address answered, red = nothing on the bus.
//! - Red LED: heartbeat (blinks twice a second).
//! - Hold button 2 to mute the tone (so you can tell the sound is ours).
//!
//! The audio loop runs on core 0 here; the real firmware moves it to core 1 (SPEC §3.2).
#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{DMA_CH0, DMA_CH1, I2C0, PIO0, PIO2};
use embassy_rp::pio::{InterruptHandler, Pio};
use embassy_rp::pio_programs::i2s::{PioI2sOut, PioI2sOutProgram};
use embassy_rp::pio_programs::ws2812::{PioWs2812, PioWs2812Program};
use embassy_time::Timer;
use panic_halt as _;
use pico2plus_synth_firmware::clock;
use pico2plus_synth_firmware::drivers::tlv320::{Codec, CodecError};
use smart_leds::RGB8;
use synth_core::dsp::fastmath::sin_cycles;

#[unsafe(link_section = ".bi_entries")]
#[used]
pub static PICOTOOL_ENTRIES: [embassy_rp::binary_info::EntryAddr; 2] = [
    embassy_rp::binary_info::rp_program_name!(c"pico2plus-synth tone test"),
    embassy_rp::binary_info::rp_program_description!(c"440 Hz on the TLV320DAC3100 (PLAN M0.3)"),
];

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO2_IRQ_0 => InterruptHandler<PIO2>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>, embassy_rp::dma::InterruptHandler<DMA_CH1>;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
});

const SAMPLE_RATE: u32 = 48_000;
const TONE_HZ: f32 = 440.0;
/// Output the tone on the speaker connector too (headphones are always on).
const SPEAKER: bool = true;
/// Frames per DMA buffer (two buffers take turns).
const FRAMES: usize = 256;
const BRIGHT: u8 = 24;

/// Fills one buffer after another with the tone and keeps the I2S clocks running (the codec's PLL needs BCLK).
#[embassy_executor::task]
async fn audio(mut i2s: PioI2sOut<'static, PIO0, 0>, mute: Input<'static>) {
    let mut buffers = [[0u32; FRAMES]; 2];
    let mut phase = 0.0_f32;
    let mut front = 0;
    loop {
        let (a, b) = buffers.split_at_mut(1);
        let (playing, filling) = if front == 0 {
            (&a[0], &mut b[0])
        } else {
            (&b[0], &mut a[0])
        };
        let transfer = i2s.write(playing);
        let level = if mute.is_low() { 0.0 } else { 0.5 }; // −6 dBFS
        for word in filling.iter_mut() {
            let s = (sin_cycles(phase) * level * 32767.0) as i16;
            *word = u32::from(s as u16) * 0x1_0001; // the same sample on left and right
            phase += TONE_HZ / SAMPLE_RATE as f32;
            if phase >= 1.0 {
                phase -= 1.0;
            }
        }
        transfer.await;
        front ^= 1;
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(clock::config());
    let mut led = Output::new(p.PIN_29, Level::High); // high = off

    // Codec out of reset (GPIO22, shared with the ESP32-C6): low, then high.
    let mut reset = Output::new(p.PIN_22, Level::Low);
    Timer::after_millis(10).await;
    reset.set_high();
    Timer::after_millis(10).await;

    // NeoPixels on their own PIO block. A PIO block sees either GPIO 0–31 or 16–47, and embassy-rp sets that
    // window from the last state machine configured: the I2S pins (24–27) would switch PIO0 back to 0–31 and cut
    // off GPIO32 after the first write.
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

    // I2S first: the codec's PLL runs from BCLK, so the clocks must already be going.
    let Pio { mut common, sm0, .. } = Pio::new(p.PIO0, Irqs);
    let i2s_program = PioI2sOutProgram::new(&mut common);
    let mut i2s = PioI2sOut::new(
        &mut common,
        sm0,
        p.DMA_CH0,
        Irqs,
        p.PIN_24, // data
        p.PIN_26, // BCLK
        p.PIN_27, // LRCLK (must be BCLK + 1)
        SAMPLE_RATE,
        16,
        &i2s_program,
    );
    i2s.start();
    let mute = Input::new(p.PIN_4, Pull::Up);
    spawner.spawn(audio(i2s, mute).expect("spawn the audio task"));
    Timer::after_millis(20).await;

    let i2c = I2c::new_async(p.I2C0, p.PIN_21, p.PIN_20, Irqs, i2c::Config::default());
    let mut codec = Codec::new(i2c, SPEAKER);
    // Show progress live: pixels 2–5 light dim white as stages 1–4 finish; pixel 1 turns cyan for the read-backs.
    let mut result = Ok(());
    for stage in 1..=5 {
        if stage == 5 {
            colours[0] = RGB8::new(0, BRIGHT, BRIGHT);
            pixels.write(&colours).await;
        }
        result = codec.step(stage).await;
        if result.is_err() {
            break;
        }
        codec.stage = stage;
        if stage <= 4 {
            colours[stage] = RGB8::new(BRIGHT / 3, BRIGHT / 3, BRIGHT / 3);
            pixels.write(&colours).await;
        }
    }
    colours[0] = match result {
        Ok(()) => RGB8::new(0, BRIGHT, 0),
        Err(CodecError::Readback) => RGB8::new(BRIGHT, BRIGHT, 0),
        Err(CodecError::Timeout) => RGB8::new(BRIGHT, 0, BRIGHT),
        Err(CodecError::NoAnswer | CodecError::NotOnBoard) => {
            if codec.stage == 0 {
                colours[4] = if codec.anything_on_the_bus().await {
                    RGB8::new(0, BRIGHT, 0)
                } else {
                    RGB8::new(BRIGHT, 0, 0)
                };
            }
            RGB8::new(BRIGHT, 0, 0)
        }
    };
    pixels.write(&colours).await;

    loop {
        led.toggle();
        Timer::after_millis(250).await;
    }
}

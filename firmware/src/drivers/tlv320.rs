// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! TLV320DAC3100 bring-up over I2C (PLAN M0.3). The register sequence follows Adafruit's CircuitPython driver (PLL
//! fed from BCLK, 48 kHz, 16-bit I2S); see HARDWARE.md. The I2S clocks must already be running: the PLL needs BCLK.

use core::future::Future;
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::I2C0;

use embassy_time::{Duration, Timer, with_timeout};

/// 7-bit I2C address of the TLV320DAC3100.
pub const ADDRESS: u8 = 0x18;

/// Bring-up stages: 1 reset, 2 clocks, 3 DAC + headphones, 4 speaker, 5 read-backs.
pub const STAGES: usize = 5;

pub use crate::hal::CodecError;

/// One I2C transfer, limited to 50 ms, so a stuck bus shows up as an error instead of a hang.
async fn bounded<T>(f: impl core::future::Future<Output = Result<T, i2c::Error>>) -> Result<T, CodecError> {
    match with_timeout(Duration::from_millis(50), f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => Err(CodecError::NoAnswer),
        Err(_) => Err(CodecError::Timeout),
    }
}

pub use crate::hal::Jack;

pub struct Codec<'a> {
    i2c: I2c<'a, I2C0, i2c::Async>,
    page: Option<u8>,
    /// Stages passed so far.
    pub stage: usize,
    /// Turn on the speaker amplifier too (headphones are always on).
    pub speaker: bool,
}

impl<'a> Codec<'a> {
    pub fn new(i2c: I2c<'a, I2C0, i2c::Async>, speaker: bool) -> Self {
        Codec {
            i2c,
            page: None,
            stage: 0,
            speaker,
        }
    }

    async fn select(&mut self, page: u8) -> Result<(), CodecError> {
        if self.page != Some(page) {
            bounded(self.i2c.write_async(ADDRESS, [0x00, page])).await?;
            self.page = Some(page);
        }
        Ok(())
    }

    pub async fn write(&mut self, page: u8, reg: u8, value: u8) -> Result<(), CodecError> {
        self.select(page).await?;
        bounded(self.i2c.write_async(ADDRESS, [reg, value])).await
    }

    pub async fn read(&mut self, page: u8, reg: u8) -> Result<u8, CodecError> {
        self.select(page).await?;
        let mut v = [0u8];
        bounded(self.i2c.write_read_async(ADDRESS, [reg], &mut v)).await?;
        Ok(v[0])
    }

    async fn expect(&mut self, page: u8, reg: u8, value: u8) -> Result<(), CodecError> {
        if self.read(page, reg).await? == value {
            Ok(())
        } else {
            Err(CodecError::Readback)
        }
    }

    /// One stage of the bring-up (Adafruit's driver, `configure_clocks(48000)` with BCLK, then headphone and
    /// speaker): 1 reset, 2 clocks, 3 DAC + headphones, 4 speaker, 5 read-backs.
    pub async fn step(&mut self, stage: usize) -> Result<(), CodecError> {
        match stage {
            1 => {
                // Software reset; the reset bit clears itself.
                self.write(0, 0x01, 0x01).await?;
                Timer::after_millis(10).await;
                self.page = None;
                self.expect(0, 0x01, 0x00).await?;
                Timer::after_millis(10).await;
            }
            2 => {
                // DAC volume −63.5 dB while setting up (less pop), DACs off for the clock change, volume unmuted.
                self.write(0, 0x41, 0x81).await?;
                self.write(0, 0x42, 0x81).await?;
                self.write(0, 0x3F, 0x14).await?;
                self.write(0, 0x40, 0x00).await?;
                // PLL from BCLK (1.536 MHz): P = 1, R = 2, J = 34, D = 0 → 104.448 MHz.
                self.write(0, 0x05, 0x12).await?;
                self.write(0, 0x06, 0x22).await?;
                self.write(0, 0x07, 0x00).await?;
                self.write(0, 0x08, 0x00).await?;
                self.write(0, 0x04, 0x04).await?; // PLL_CLKIN = BCLK
                self.write(0, 0x05, 0x92).await?; // PLL on
                Timer::after_millis(10).await; // lock
                self.write(0, 0x04, 0x07).await?; // CODEC_CLKIN = PLL
                // I2S, 16-bit, BCLK and WCLK are inputs.
                self.write(0, 0x1B, 0x00).await?;
                // NDAC = 17, MDAC = 1, DOSR = 128: 104.448 MHz / 17 / 128 = 48 kHz.
                self.write(0, 0x0B, 0x91).await?;
                self.write(0, 0x0C, 0x81).await?;
                self.write(0, 0x0D, 0x00).await?;
                self.write(0, 0x0E, 0x80).await?;
            }
            3 => {
                // DACs on (left and right, normal paths); DAC volume −10 dB (0xEC = −20 half-dB steps); unmuted.
                self.write(0, 0x3F, 0xD4).await?;
                self.write(0, 0x41, 0xEC).await?;
                self.write(0, 0x42, 0xEC).await?;
                self.write(0, 0x40, 0x00).await?;
                // Page 1: headphone drivers 6 dB, unmuted; powered, common mode 1.65 V; analog volume about −30 dB
                // (index 0x3C; 10 dB lower than Adafruit's −20 dB because the DAC is 10 dB louder); DAC → mixer.
                self.write(1, 0x28, 0x34).await?;
                self.write(1, 0x29, 0x34).await?;
                self.write(1, 0x1F, 0xD4).await?;
                self.write(1, 0x24, 0xBC).await?;
                self.write(1, 0x25, 0xBC).await?;
                self.write(1, 0x23, 0x44).await?;
            }
            4 => {
                if self.speaker {
                    self.write(1, 0x2A, 0x10).await?; // class-D gain 18 dB, still muted
                    // Amplifier on: bit 7, plus the register's reset value 0x06 in the other bits. (Written whole:
                    // a read-modify-write here never got past the read on the board.)
                    self.write(1, 0x20, 0x86).await?;
                    self.write(1, 0x26, 0x8C).await?; // speaker analog volume −6 dB, routed
                    self.write(1, 0x2A, 0x14).await?; // 18 dB, unmuted
                }
            }
            _ => {
                // Read back a few settings to be sure the writes landed.
                self.expect(0, 0x0B, 0x91).await?;
                self.expect(0, 0x0E, 0x80).await?;
                self.expect(0, 0x3F, 0xD4).await?;
                self.expect(1, 0x23, 0x44).await?;
                Timer::after_millis(350).await; // power-on volume ramp
            }
        }
        Ok(())
    }

    /// Turns on the codec's headset detection (page 0 register 0x43: bit 7 on, insertion debounce 128 ms in bits
    /// 4–2, button debounce off); the result is in [`Codec::jack`]. The jack's RING is the codec's MICDET pin, pulled
    /// up to MICBIAS by 2.2 kΩ, and a plug grounds it (HARDWARE.md). Two settings make it work (found on the board):
    /// MICBIAS on even with nothing plugged in (page 1 0x2E = 0x0B: AVDD, D3 "always on"), else MICDET
    /// is never pulled up; and the delay timers clocked by the internal oscillator (page 3 0x10 = 0x01: D7 = 0; the
    /// reset value 0x81 takes them from MCLK, which the Fruit Jam doesn't give the codec, so the debounce never ends).
    pub async fn detect_on(&mut self) -> Result<(), CodecError> {
        self.write(1, 0x2E, 0x0B).await?;
        self.write(3, 0x10, 0x01).await?;
        self.write(0, 0x43, 0x80 | (0b011 << 2)).await
    }

    /// What is in the headphone jack (register 0x43 bits 6–5: 00 nothing, 01 headphones, 11 headset with mic).
    pub async fn jack(&mut self) -> Result<Jack, CodecError> {
        let v = self.read(0, 0x43).await?;
        Ok(match (v >> 5) & 0b11 {
            0 => Jack::Empty,
            1 => Jack::Headphones,
            _ => Jack::Headset,
        })
    }

    /// Mutes or unmutes the speaker amplifier (page 1 register 0x2A bit 2, gain kept at 18 dB). Muting instead of
    /// powering down: no pop, and it comes back at once.
    pub async fn speaker_mute(&mut self, mute: bool) -> Result<(), CodecError> {
        self.write(1, 0x2A, if mute { 0x10 } else { 0x14 }).await
    }

    /// Whether the speaker amplifier plays as the codec holds it now (page 1 register 0x2A bit 2), and that
    /// register's value.
    pub async fn speaker_on(&mut self) -> Result<(bool, u8), CodecError> {
        let v = self.read(1, 0x2A).await?;
        Ok((v & 0x04 != 0, v))
    }

    /// True if any address on the bus answers (for the no-answer case: wrong address, or nothing there at all).
    pub async fn anything_on_the_bus(&mut self) -> bool {
        for addr in 0x08u8..0x78 {
            let mut v = [0u8];
            if let Ok(Ok(())) = with_timeout(Duration::from_millis(5), self.i2c.read_async(addr, &mut v)).await {
                return true;
            }
        }
        false
    }
}

/// The controls the app uses (`hal::AudioControl`): all but the whole output's mute (the speaker's is the one it has).
/// Each returns the method's own future (no wrapper: the tasks' futures stay the size they were).
impl crate::hal::AudioControl for Codec<'_> {
    const STAGES: usize = STAGES;

    #[inline(always)]
    fn step(&mut self, stage: usize) -> impl Future<Output = Result<(), CodecError>> {
        Codec::step(self, stage)
    }

    #[inline(always)]
    fn detect_on(&mut self) -> impl Future<Output = Result<(), CodecError>> {
        Codec::detect_on(self)
    }

    #[inline(always)]
    fn jack(&mut self) -> impl Future<Output = Result<Jack, CodecError>> {
        Codec::jack(self)
    }

    #[inline(always)]
    fn speaker_mute(&mut self, mute: bool) -> impl Future<Output = Result<(), CodecError>> {
        Codec::speaker_mute(self, mute)
    }

    #[inline(always)]
    fn speaker_on(&mut self) -> impl Future<Output = Result<(bool, u8), CodecError>> {
        Codec::speaker_on(self)
    }

    #[inline(always)]
    fn read(&mut self, page: u8, reg: u8) -> impl Future<Output = Result<u8, CodecError>> {
        Codec::read(self, page, reg)
    }

    #[inline(always)]
    fn write(&mut self, page: u8, reg: u8, value: u8) -> impl Future<Output = Result<(), CodecError>> {
        Codec::write(self, page, reg, value)
    }
}

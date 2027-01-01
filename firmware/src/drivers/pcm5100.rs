// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Pico Audio Pack's TI PCM5100A (HARDWARE.md "Pico Audio Pack"): I2S only, no I2C, no MCLK (its PLL runs from
//! BCK, which `i2s_pio` gives at 32 × fs: 16-bit stereo, one of the 32/48/64 × fs ratios it takes). The sample
//! stream is [`super::i2s_pio::I2sOut`]; this file is the one control it has, the MUTE line.
//!
//! MUTE (GP22) goes to the DAC's XSMT and the headphone amplifier's EN, active low, with a 10 k pull-up on the pack.
//! On a Pico Omnibus with the GFX Pack the same line is the GFX Pack's button E to ground (PLAN M10.4, the owner's
//! choice: shared, E mutes while held). So the pin is **never driven high**: muting drives it low, unmuting lets it
//! go (an input, the pack's pull-up makes it high). Pressing E then shorts nothing: low against low while muted,
//! the 10 k pull-up while playing. Button E is read from the pin's input level (`drivers::buttons`), which is low
//! while muted, so E reads "held" then: the board keeps the DAC unmuted except at start-up.

use embassy_rp::Peri;
use embassy_rp::gpio::{Flex, Level, Pin, Pull};

/// The PCM5100A's MUTE line, driven low or let go (never driven high).
pub struct Pcm5100Mute {
    pin: Flex<'static>,
    muted: bool,
}

impl Pcm5100Mute {
    /// Takes the line and mutes (driven low): the DAC stays quiet until [`Pcm5100Mute::set_muted`]`(false)`, so it
    /// starts without a click while BCK starts up. No pull of our own (the pack's 10 k pull-up decides).
    pub fn new(pin: Peri<'static, impl Pin>) -> Self {
        let mut pin = Flex::new(pin);
        pin.set_pull(Pull::None);
        pin.set_level(Level::Low);
        pin.set_as_output();
        Pcm5100Mute { pin, muted: true }
    }

    /// Mutes (drives the line low) or plays (lets it go: input, pulled up on the pack).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if muted {
            self.pin.set_level(Level::Low);
            self.pin.set_as_output();
        } else {
            self.pin.set_as_input();
        }
    }

    /// Whether we hold it muted (button E held reads as low on the line but isn't our mute).
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// The line's level now: low while muted or while button E is held.
    pub fn line_high(&self) -> bool {
        self.pin.is_high()
    }
}

/// The one control it has (`hal::AudioControl`): the whole output's mute; the speaker, jack and registers answer
/// `NotOnBoard` (the trait's defaults).
impl crate::hal::AudioControl for Pcm5100Mute {
    #[inline(always)]
    fn mute(&mut self, muted: bool) -> Result<(), crate::hal::CodecError> {
        self.set_muted(muted);
        Ok(())
    }
}

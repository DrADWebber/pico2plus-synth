// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A light made of separate red, green and blue enables, active high, as [`hal::Led`]: the GFX Pack's RGB backlight
//! (AP2502 LED drivers, EN on GP6/7/8, each with a 10 nF capacitor to ground; the white channel's GP9 is taped off on
//! the Omnibus, PLAN M10.4). On/off per channel, no PWM: SPEC §15.6's five colours (white, blue, green, cyan, red)
//! are each a set of channels fully on, so [`Led::show`] keys the Morse status in its kind's colour by switching the
//! channels of [`Colour::channels`]; [`Led::set`] lights the colour last shown (white at first).

use embassy_rp::gpio::Output;

use synth_core::ui::morse::Colour;

use crate::hal::Led;

/// The three enables (made by the board as outputs, low: dark).
pub struct RgbLed {
    pub r: Output<'static>,
    pub g: Output<'static>,
    pub b: Output<'static>,
    colour: [bool; 3],
    on: bool,
}

impl RgbLed {
    /// Dark; lit white by [`Led::set`] until another colour is chosen.
    pub fn new(r: Output<'static>, g: Output<'static>, b: Output<'static>) -> Self {
        let mut led = RgbLed {
            r,
            g,
            b,
            colour: [true; 3],
            on: false,
        };
        led.write();
        led
    }

    /// The colour [`Led::set`] lights: each channel on or off.
    pub fn set_colour(&mut self, r: bool, g: bool, b: bool) {
        self.colour = [r, g, b];
        self.write();
    }

    fn write(&mut self) {
        let [r, g, b] = self.colour.map(|c| c && self.on);
        self.r.set_level(r.into());
        self.g.set_level(g.into());
        self.b.set_level(b.into());
    }
}

impl Led for RgbLed {
    #[inline]
    fn set(&mut self, on: bool) {
        self.on = on;
        self.write();
    }

    #[inline]
    fn show(&mut self, on: bool, colour: Colour) {
        self.colour = colour.channels();
        self.set(on);
    }
}

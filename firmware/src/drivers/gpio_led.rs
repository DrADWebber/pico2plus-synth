// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A status LED on a GPIO pin, as [`hal::Led`]: the Fruit Jam's red LED (GPIO 29, lit when low), the Pico Plus
//! 2's own LED (GPIO25, lit when high).

use embassy_rp::gpio::Output;

use crate::hal::Led;

/// An LED lit when its pin is low (made by the board as an output, high: off).
pub struct ActiveLowLed(pub Output<'static>);

impl Led for ActiveLowLed {
    #[inline]
    fn set(&mut self, on: bool) {
        if on {
            self.0.set_low();
        } else {
            self.0.set_high();
        }
    }
}

/// An LED lit when its pin is high (made by the board as an output, low: off).
pub struct ActiveHighLed(pub Output<'static>);

impl Led for ActiveHighLed {
    #[inline]
    fn set(&mut self, on: bool) {
        if on {
            self.0.set_high();
        } else {
            self.0.set_low();
        }
    }
}

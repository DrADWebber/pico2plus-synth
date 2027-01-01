// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Buttons on GPIO pins, active low (pulled up), as [`hal::Buttons`]: the Fruit Jam's three (GPIO 0, 4, 5) as
//! [`GpioButtons`]; the GFX Pack's five (A–D GP12–15, E GP22, which is also the Audio Pack's MUTE line) as
//! [`SioButtons`], read from the input register by number so a line another driver owns can be a button too.

use core::marker::PhantomData;

use embassy_rp::gpio::Input;

use crate::hal::Buttons;

/// Which GPIOs (bank 0) the buttons are on, in button order: the board says (`boards::fruitjam`).
pub trait ButtonPins {
    const GPIO: &'static [u8];
}

/// `N` buttons, the inputs made (pulled up) by the board in the order of `M::GPIO`.
pub struct GpioButtons<M: ButtonPins, const N: usize> {
    pins: [Input<'static>; N],
    map: PhantomData<M>,
}

impl<M: ButtonPins, const N: usize> GpioButtons<M, N> {
    pub fn new(pins: [Input<'static>; N]) -> Self {
        GpioButtons { pins, map: PhantomData }
    }
}

impl<M: ButtonPins, const N: usize> Buttons for GpioButtons<M, N> {
    const COUNT: usize = N;

    #[inline]
    fn is_down(&self, i: usize) -> bool {
        self.pins.get(i).is_some_and(|p| p.is_low())
    }

    #[inline]
    fn peek(i: usize) -> bool {
        M::GPIO.get(i).is_some_and(|&n| gpio_low(n))
    }
}

/// GPIO `n` (either bank) reads low.
#[inline(always)]
fn gpio_low(n: u8) -> bool {
    embassy_rp::pac::SIO.gpio_in(usize::from(n >> 5)).read() & (1 << (n & 31)) == 0
}

/// `N` buttons read from the GPIO input register in the order of `M::GPIO`: the board made each pin an input with
/// its pull (or left it to a driver that owns the line, as `pcm5100`'s MUTE) and keeps it so.
pub struct SioButtons<M: ButtonPins, const N: usize>(PhantomData<M>);

impl<M: ButtonPins, const N: usize> SioButtons<M, N> {
    /// The pins must be inputs already (the board's `start`); `M::GPIO` has `N` entries (checked when built).
    pub const fn new() -> Self {
        assert!(M::GPIO.len() == N, "SioButtons: N isn't the number of GPIOs");
        SioButtons(PhantomData)
    }
}

impl<M: ButtonPins, const N: usize> Default for SioButtons<M, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: ButtonPins, const N: usize> Buttons for SioButtons<M, N> {
    const COUNT: usize = N;

    #[inline]
    fn is_down(&self, i: usize) -> bool {
        Self::peek(i)
    }

    #[inline]
    fn peek(i: usize) -> bool {
        M::GPIO.get(i).is_some_and(|&n| gpio_low(n))
    }
}

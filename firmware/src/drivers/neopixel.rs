// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! WS2812 colour lights ("NeoPixels") on a PIO state machine with DMA (embassy-rp's `PioWs2812`), as
//! [`hal::Pixels`]: the Fruit Jam's five on PIO2 state machine 0, DMA channel 1.

use embassy_rp::pio::Instance;
use embassy_rp::pio_programs::ws2812::{Grb, PioWs2812};
use smart_leds::RGB8;

use crate::hal::Pixels;

/// `N` lights on state machine `S` of `P`.
pub struct NeoPixels<P: Instance + 'static, const S: usize, const N: usize>(pub PioWs2812<'static, P, S, N, Grb>);

impl<P: Instance + 'static, const S: usize, const N: usize> Pixels for NeoPixels<P, S, N> {
    const COUNT: usize = N;

    #[inline]
    async fn write(&mut self, colours: &[RGB8]) {
        if let Ok(c) = <&[RGB8; N]>::try_from(colours) {
            self.0.write(c).await;
        }
    }
}

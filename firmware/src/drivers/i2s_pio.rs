// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! I2S out on state machine 0 of a PIO with a DMA channel (embassy-rp's `PioI2sOut`), as [`hal::AudioOut`]: the
//! Fruit Jam's TLV320DAC3100 (its PLL runs from BCLK; PIO0, DMA 0, GPIO 24/26/27) and the Pico Audio Pack's
//! PCM5100A (`drivers::pcm5100`: no MCLK, its PLL runs from BCK = 32 × fs; PIO0, DMA 0, GP9/10/11). 16-bit stereo,
//! so BCLK is 32 × fs on both.
//!
//! The PIO and the DMA channel are type parameters (`I2sOut<PIO0, 0>`), so the board picks them and every call is
//! as direct as before: `busy` and `hold_start` use the DMA channel's registers at addresses fixed when the
//! firmware is built (RP2350 datasheet §12.6), so they work while a `write` future holds the object and from SRAM
//! code with XIP off (core 1's `flash_hold`): `#[inline(always)]`, so they land in their caller's section.

use core::marker::PhantomData;

use embassy_rp::Peri;
use embassy_rp::dma::{self, ChannelInstance};
use embassy_rp::interrupt::typelevel::Binding;
use embassy_rp::pio::{self, Instance, Pio, PioPin};
use embassy_rp::pio_programs::i2s::{PioI2sOut, PioI2sOutProgram};

use crate::hal::AudioOut;

/// DMA channel `n`'s READ_ADDR, TRANS_COUNT and CTRL_TRIG (RP2350 datasheet §12.6: 0x40 bytes a channel from
/// 0x5000_0000; BUSY is CTRL_TRIG's bit 26).
const fn dma_read_addr(n: usize) -> usize {
    0x5000_0000 + 0x40 * n
}
const fn dma_trans_count(n: usize) -> usize {
    0x5000_0008 + 0x40 * n
}
const fn dma_ctrl_trig(n: usize) -> usize {
    0x5000_000c + 0x40 * n
}

/// The I2S output (16-bit stereo frames as 32-bit words) on state machine 0 of `P`, fed by DMA channel `DMA`.
pub struct I2sOut<P: Instance + 'static, const DMA: usize> {
    i2s: PioI2sOut<'static, P, 0>,
    pio: PhantomData<P>,
}

impl<P: Instance + 'static, const DMA: usize> I2sOut<P, DMA> {
    /// Loads the program on `pio`, starts state machine 0 (the clocks run from here on, the data silent until the
    /// first `write`). Call on the core that will write (core 1). `dma` must be DMA channel `DMA` (checked).
    #[allow(clippy::too_many_arguments)]
    pub fn start<D: ChannelInstance>(
        pio: Peri<'static, P>,
        dma: Peri<'static, D>,
        irqs: impl Binding<P::Interrupt, pio::InterruptHandler<P>>
        + Binding<D::Interrupt, dma::InterruptHandler<D>>
        + 'static,
        data: Peri<'static, impl PioPin>,
        bclk: Peri<'static, impl PioPin>,
        lrclk: Peri<'static, impl PioPin>,
        sample_rate: u32,
    ) -> Self {
        assert!(
            usize::from(D::number()) == DMA,
            "I2sOut: the DMA channel isn't the type's"
        );
        let Pio { mut common, sm0, .. } = Pio::new(pio, irqs);
        let program = PioI2sOutProgram::new(&mut common);
        let mut i2s = PioI2sOut::new(
            &mut common,
            sm0,
            dma,
            irqs,
            data,
            bclk,
            lrclk,
            sample_rate,
            16,
            &program,
        );
        i2s.start();
        // The PIO is the output's for good: its `Common` is never dropped (dropping a PIO's last user hands its pins
        // back to no function), and not kept either (4 bytes less in core 1's task).
        core::mem::forget(common);
        I2sOut { i2s, pio: PhantomData }
    }
}

impl<P: Instance + 'static, const DMA: usize> AudioOut for I2sOut<P, DMA> {
    #[inline]
    fn write<'a>(&'a mut self, frames: &'a [u32]) -> impl core::future::Future<Output = ()> + 'a {
        self.i2s.write(frames)
    }

    #[inline(always)]
    fn busy() -> bool {
        // SAFETY: a read of the channel's CTRL_TRIG; reading has no side effects.
        unsafe { core::ptr::read_volatile(dma_ctrl_trig(DMA) as *const u32) & (1 << 26) != 0 }
    }

    #[inline(always)]
    unsafe fn hold_start(at: *const u32, frames: usize) {
        // SAFETY: the caller's; the DMA channel's registers, used by core 1 alone. The channel keeps the
        // configuration embassy-rp gave it (the PIO's TX FIFO, 32-bit words, its DREQ); EN is set again in case an
        // abort cleared it.
        unsafe {
            let ctrl = core::ptr::read_volatile(dma_ctrl_trig(DMA) as *const u32) | 1;
            core::ptr::write_volatile(dma_read_addr(DMA) as *mut u32, at as u32);
            core::ptr::write_volatile(dma_trans_count(DMA) as *mut u32, frames as u32);
            core::ptr::write_volatile(dma_ctrl_trig(DMA) as *mut u32, ctrl);
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Copied from fruitjam-emu `firmware/src/clock.rs` (DECISIONS D-18), then changed: our build variable
// (`PICO2PLUS_SYNTH_SYS_MHZ`) and the 150 MHz default kept; the display clocks only when the system clock is a multiple
// of 48 MHz; `start_hstx_clock` no longer stops the scan-out itself (`display::start` does); `measure_khz` dropped.
//! System clock (DECISIONS D-13): 192 MHz at 1.15 V core voltage, shared by every firmware binary. Display clocks
//! (D-18, SPEC §14.7): PLL_USB at 126 MHz for the HSTX (DVI); USB and ADC at 48 MHz from PLL_SYS / 4.
//!
//! 192 MHz is a multiple of 12 MHz, which keeps PIO USB host MIDI possible later (D-14). For experiments the clock
//! can be changed at build time: `PICO2PLUS_SYNTH_SYS_MHZ=150 dev/flash.sh`. The I2S PIO divider is worked out from the
//! running clock, so audio follows any setting. The display needs a multiple of 48 MHz (96, 144, 192, 240, 288), so
//! that USB can take its 48 MHz from PLL_SYS; at any other setting PLL_USB stays at 48 MHz for USB and there is no
//! display (`DISPLAY_CLOCKS` false).

use embassy_rp::clocks::{AdcClkConfig, AdcClkSrc, ClockConfig, CoreVoltage, PllConfig, UsbClkConfig, UsbClkSrc};

/// System clock in MHz: `PICO2PLUS_SYNTH_SYS_MHZ` at build time, else 192.
pub const SYS_MHZ: u32 = match option_env!("PICO2PLUS_SYNTH_SYS_MHZ") {
    Some(s) => parse_mhz(s),
    None => 192,
};
pub const SYS_CLOCK_HZ: u32 = SYS_MHZ * 1_000_000;
/// Above the rated 150 MHz the core voltage goes from 1.10 V (reset value) to 1.15 V.
pub const OVERCLOCKED: bool = SYS_MHZ > 150;
pub const CORE_VOLTAGE: &str = if OVERCLOCKED { "1.15 V" } else { "1.10 V" };

/// True if the display clocks are set up: the system clock divides down to USB's 48 MHz.
pub const DISPLAY_CLOCKS: bool = SYS_MHZ.is_multiple_of(48);
/// The HSTX clock: 5 × the 25.2 MHz pixel clock of 640×480 @ 60 Hz (HARDWARE.md, "Display").
pub const HSTX_HZ: u32 = 126_000_000;
/// PLL_USB for `HSTX_HZ`: 12 MHz × 126 = 1512 MHz VCO, / 6 / 2 = 126 MHz.
const HSTX_PLL: PllConfig = PllConfig {
    refdiv: 1,
    fbdiv: 126,
    post_div1: 6,
    post_div2: 2,
};

/// `PICO2PLUS_SYNTH_SYS_MHZ` as a number; a build error if it isn't one between 48 and 300.
const fn parse_mhz(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut n = 0u32;
    let mut i = 0;
    while i < b.len() {
        assert!(b[i].is_ascii_digit(), "PICO2PLUS_SYNTH_SYS_MHZ must be a number of MHz");
        n = n * 10 + (b[i] - b'0') as u32;
        i += 1;
    }
    assert!(48 <= n && n <= 300, "PICO2PLUS_SYNTH_SYS_MHZ must be 48..=300");
    n
}

/// The `embassy_rp::init` configuration for this clock. PLL from the 12 MHz crystal; if no PLL setting fits, the
/// board stays at 150 MHz without the display clocks (check `embassy_rp::clocks::clk_sys_freq()`).
pub fn config() -> embassy_rp::config::Config {
    let mut config = embassy_rp::config::Config::default();
    if SYS_MHZ != 150
        && let Ok(mut clocks) = ClockConfig::system_freq(SYS_CLOCK_HZ)
    {
        if OVERCLOCKED {
            clocks.core_voltage = CoreVoltage::V1_15;
        }
        if DISPLAY_CLOCKS && let Some(xosc) = clocks.xosc.as_mut() {
            xosc.usb_pll = Some(HSTX_PLL);
            let div = (SYS_MHZ / 48) as u8;
            clocks.usb_clk = Some(UsbClkConfig {
                src: UsbClkSrc::PllSys,
                div,
                phase: 0,
            });
            clocks.adc_clk = Some(AdcClkConfig {
                src: AdcClkSrc::PllSys,
                div,
                phase: 0,
            });
        }
        config.clocks = clocks;
    }
    config
}

/// True if `config()` really set up the display clocks (the PLL setting for the system clock was found).
pub fn display_clocks_running() -> bool {
    DISPLAY_CLOCKS && embassy_rp::clocks::clk_sys_freq() == SYS_CLOCK_HZ
}

/// Points `clk_hstx` at PLL_USB (divider 1) and resets the HSTX. Call after `embassy_rp::init`, with the scan-out
/// stopped (`display::start` does both).
pub fn start_hstx_clock() {
    use embassy_rp::pac;
    use embassy_rp::pac::clocks::vals::ClkHstxCtrlAuxsrc;
    pac::CLOCKS.clk_hstx_ctrl().modify(|w| w.set_enable(false));
    pac::CLOCKS.clk_hstx_div().write(|w| w.set_int(1));
    pac::CLOCKS.clk_hstx_ctrl().modify(|w| {
        w.set_auxsrc(ClkHstxCtrlAuxsrc::CLKSRC_PLL_USB);
        w.set_enable(true);
    });
    // Pulse the reset, don't just release it: without a real reset the HSTX's command expander was seen (fruitjam-emu,
    // on the board) to start in a state where it passed every FIFO word through as raw data.
    pac::RESETS.reset().modify(|w| w.set_hstx(true));
    pac::RESETS.reset().modify(|w| w.set_hstx(false));
    while !pac::RESETS.reset_done().read().hstx() {}
}

/// The flash interface's clock divider (QMI M0_TIMING.CLKDIV): flash SCK = system clock / this.
pub fn flash_clkdiv() -> u32 {
    // SAFETY: a read of the QMI M0_TIMING register (RP2350 datasheet §12.14, 0x400d_000c); reading has no side
    // effects.
    unsafe { core::ptr::read_volatile(0x400d_000c as *const u32) & 0xff }
}

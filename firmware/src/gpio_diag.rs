// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The console's `gpio [n…]` (SPEC §10): each GPIO's function, overrides, pad and SIO state read straight from the
//! registers (RP2350 datasheet: IO_BANK0 `GPIOn_CTRL`/`_STATUS`, PADS_BANK0 `GPIOn`, SIO `GPIO_IN`/`GPIO_OE`/`GPIO_OUT`),
//! and which PIO state machine could drive the pin. Read-only; core 0's console task, flash code (no statics).
//!
//! Written for PLAN M10.4: the GFX Pack's buttons A–D did nothing in the `auto` image, and a pin that
//! "reads low" can be a pressed button, a pad with its input disabled or isolated, or another peripheral driving it.

use core::fmt::Write;

use embassy_rp::pac;

/// The highest GPIO (RP2350B: 0–47, all in IO_BANK0 and PADS_BANK0).
pub const LAST: u8 = 47;

/// FUNCSEL's names (RP2350 datasheet §9.4, bank 0; 9 is the QMI's CS1 or a clock in/out, by pin); 31 is NULL.
const FUNCS: [&str; 12] = [
    "f0", "spi", "uart", "i2c", "pwm", "sio", "pio0", "pio1", "pio2", "qmi/clk", "usb", "uartaux",
];
/// The overrides' names (OUTOVER/OEOVER/INOVER: normal, invert, low, high).
const OVER: [&str; 4] = ["-", "inv", "lo", "hi"];

/// One line for GPIO `n` (0–[`LAST`]): `gpio 12: sio (5) over out - oe - in -; pad ie1 od0 iso0 pue1 pde0 schmitt1
/// 4mA; sio in1 oe0 out0; at pad in1 oe0 out0`, then the PIO state machines whose pin ranges cover it.
pub fn write_gpio(out: &mut impl Write, n: u8) {
    let i = usize::from(n.min(LAST));
    let ctrl = pac::IO_BANK0.gpio(i).ctrl().read().0;
    let status = pac::IO_BANK0.gpio(i).status().read().0;
    let pad = pac::PADS_BANK0.gpio(i).read().0;
    let bank = i / 32;
    let bit = 1u32 << (i % 32);
    let sio = |w: u32| u8::from(w & bit != 0);
    let func = ctrl & 0x1f;
    let name = match func {
        // Function 0 is the HSTX on GPIO 12–19 (the Fruit Jam's DVI), JTAG or nothing elsewhere.
        0 if (12..=19).contains(&i) => "hstx",
        // SPI0 on GPIO 0–7, 16–23, 32–39; SPI1 on 8–15, 24–31, 40–47.
        1 if (i / 8) % 2 == 0 => "spi0",
        1 => "spi1",
        31 => "null",
        f => FUNCS.get(f as usize).copied().unwrap_or("?"),
    };
    let b = |v: u32, at: u32| (v >> at) & 1;
    let over = |at: u32| OVER[((ctrl >> at) & 3) as usize];
    let _ = write!(
        out,
        "gpio {i}: {name} ({func}) over out {} oe {} in {}; pad ie{} od{} iso{} pue{} pde{} schmitt{} {}mA; sio in{} oe{} out{}; at pad in{} oe{} out{}",
        over(12),
        over(14),
        over(16),
        b(pad, 6),
        b(pad, 7),
        b(pad, 8),
        b(pad, 3),
        b(pad, 2),
        b(pad, 1),
        [2, 4, 8, 12][((pad >> 4) & 3) as usize],
        sio(pac::SIO.gpio_in(bank).read()),
        sio(pac::SIO.gpio_oe(bank).value().read()),
        sio(pac::SIO.gpio_out(bank).value().read()),
        b(status, 17),
        b(status, 13),
        b(status, 9),
    );
    write_pio_users(out, i);
    let _ = write!(out, "\r\n");
}

/// ` pio1 sm0 set+side` for each enabled state machine whose OUT, SET or side-set range covers GPIO `i` (whatever
/// the pin's FUNCSEL: a PIO drives a pin only when FUNCSEL is that PIO, but its programs may still read it). PIO
/// blocks held in reset are skipped (reading one is a bus fault).
fn write_pio_users(out: &mut impl Write, i: usize) {
    let done = pac::RESETS.reset_done().read();
    for (k, pio, up) in [
        (0, pac::PIO0, done.pio0()),
        (1, pac::PIO1, done.pio1()),
        (2, pac::PIO2, done.pio2()),
    ] {
        if !up {
            continue;
        }
        let enabled = pio.ctrl().read().0 & 0xf;
        // GPIOBASE (0 or 16): the PIO's pin numbers are GPIO − base, modulo 32.
        let rel = (i as u32).wrapping_sub(pio.gpiobase().read().0 & 0x10) & 31;
        for sm in 0..4 {
            if enabled & (1 << sm) == 0 {
                continue;
            }
            let pc = pio.sm(sm).pinctrl().read().0;
            let covers = |base: u32, count: u32| rel.wrapping_sub(base) & 31 < count;
            let o = covers(pc & 31, (pc >> 20) & 63);
            let s = covers((pc >> 5) & 31, (pc >> 26) & 7);
            let d = covers((pc >> 10) & 31, (pc >> 29) & 7);
            if o || s || d {
                let _ = write!(
                    out,
                    "; pio{k} sm{sm}{}{}{}",
                    if o { " out" } else { "" },
                    if s { " set" } else { "" },
                    if d { " side" } else { "" }
                );
            }
        }
    }
}

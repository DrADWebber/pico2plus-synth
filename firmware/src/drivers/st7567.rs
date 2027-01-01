// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Pico GFX Pack's 128 × 64 monochrome LCD (ST7567, HARDWARE.md "Pico GFX Pack") as [`hal::TextDisplay`]: the
//! top-left 21 × 8 cells of the app's 80 × 30 text screen, in a 6 × 8 cell (synth-core's `ui::lcd`, 5 × 7 font).
//!
//! The LCD is write-only on SPI0 (SCK GP18, MOSI GP19), CS GP17, DC GP20 (low: command, high: data), RESET GP21.
//! Nothing scans it out, so [`St7567::flush`] (called by the screen's task after it changed the screen, core 0)
//! draws the window into a framebuffer and sends the pages that changed since the last time: a whole screen is
//! 1 KB, ~0.9 ms of blocking SPI at 10 MHz. Rows the app colours as the selection bar, status or a warning are
//! drawn inverted (one colour here), and cells it marks inverse stay inverse.

use core::cell::RefCell;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_rp::gpio::Output;
use embassy_rp::spi::{Blocking, Spi};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use synth_core::ui::lcd::{self, Lcd, PAGES, WIDTH};
use synth_core::ui::text::{BAR, STATUS, TextScreen, WARN};

use crate::hal::TextDisplay;

/// The SPI clock (Pimoroni's driver: 10 MHz).
pub const SPI_HZ: u32 = 10_000_000;

/// The ST7567's commands we send besides `lcd::INIT`.
const DISPLAY_OFF: u8 = 0xAE;
const DISPLAY_ON: u8 = 0xAF;

/// The text the app writes (`TextDisplay::screen`): 80 × 30, of which the top-left 21 × 8 is shown.
#[cfg(not(feature = "auto"))]
static mut SCREEN: TextScreen = TextScreen::new();
/// The `auto` build (PLAN M10.6) has both displays but runs one: they share the DVI's screen.
#[cfg(feature = "auto")]
use super::dvi::SCREEN;

/// The bus, the framebuffer and what the panel shows now (`sent`), once [`St7567::start`] ran.
struct Inner {
    spi: Spi<'static, embassy_rp::peripherals::SPI0, Blocking>,
    cs: Output<'static>,
    dc: Output<'static>,
    lcd: Lcd,
    sent: Lcd,
}

/// Where [`Inner`] lives (~2 KB): the Pico's board-only SRAM (`board_ram`, memory.x `.board_pico`), not
/// initialised at start-up. Written only by [`St7567::start`], which takes a `PicoRam`, and reached only through
/// `INNER` (none until then), so no other board ever touches it.
static mut STATE: MaybeUninit<Inner> = MaybeUninit::uninit();
static INNER: Mutex<CriticalSectionRawMutex, RefCell<Option<&'static mut Inner>>> = Mutex::new(RefCell::new(None));
static BLANKED: AtomicBool = AtomicBool::new(false);
/// Pages sent so far (`stats`).
static PAGES_SENT: AtomicU32 = AtomicU32::new(0);

/// The LCD (a handle: the state is in statics, as the DVI's).
#[derive(Clone, Copy)]
pub struct St7567;

impl Inner {
    fn command(&mut self, bytes: &[u8]) {
        self.dc.set_low();
        self.cs.set_low();
        let _ = self.spi.blocking_write(bytes);
        self.cs.set_high();
    }

    fn data(&mut self, bytes: &[u8]) {
        self.dc.set_high();
        self.cs.set_low();
        let _ = self.spi.blocking_write(bytes);
        self.cs.set_high();
    }

    /// Sends page `p` (0..8) of the framebuffer.
    fn send_page(&mut self, p: usize) {
        self.command(&lcd::page_commands(p as u8));
        let page = self.lcd.pages[p];
        self.data(&page);
        self.sent.pages[p] = page;
        PAGES_SENT.fetch_add(1, Ordering::Relaxed);
    }
}

impl St7567 {
    /// Resets the panel (RESET low 10 ms, then 10 ms to wake: blocking, once at start-up), sends the init sequence and
    /// a blank screen. `reset` is driven low then high and kept high; `cs` and `dc` are outputs, `cs` high. Once
    /// (its state is one static).
    pub fn start(
        spi: Spi<'static, embassy_rp::peripherals::SPI0, Blocking>,
        cs: Output<'static>,
        dc: Output<'static>,
        mut reset: Output<'static>,
        _ram: crate::board_ram::PicoRam,
    ) -> St7567 {
        reset.set_low();
        embassy_time::block_for(embassy_time::Duration::from_millis(10));
        reset.set_high();
        embassy_time::block_for(embassy_time::Duration::from_millis(10));
        // The reset line stays high for good (its pin isn't needed again).
        core::mem::forget(reset);
        // SAFETY: once (the board's one `DisplayParts`), so `STATE` is written and borrowed once, for good; the
        // `PicoRam` says its board-only SRAM is the running board's and zeroed (`board_ram`).
        let inner = unsafe {
            (*addr_of_mut!(STATE)).write(Inner {
                spi,
                cs,
                dc,
                lcd: Lcd::new(),
                sent: Lcd::new(),
            })
        };
        inner.command(&lcd::INIT);
        for p in 0..PAGES {
            inner.send_page(p);
        }
        INNER.lock(|i| *i.borrow_mut() = Some(inner));
        St7567
    }
}

/// The selection bar, the status lines and warnings: one colour on this panel, so drawn inverted.
fn row_inverted(screen: &TextScreen, row: usize) -> bool {
    screen
        .colours
        .get(row)
        .is_some_and(|c| *c == BAR || *c == STATUS || *c == WARN)
}

impl TextDisplay for St7567 {
    const COLS: usize = lcd::COLS;
    const ROWS: usize = lcd::ROWS;

    #[inline]
    unsafe fn screen(&self) -> &'static mut TextScreen {
        // SAFETY: the caller's (one writer, core 0); `flush` reads it on the same core between writes.
        unsafe { &mut *core::ptr::addr_of_mut!(SCREEN) }
    }

    fn blank(&self, on: bool) {
        BLANKED.store(on, Ordering::Relaxed);
        INNER.lock(|i| {
            if let Some(inner) = i.borrow_mut().as_mut() {
                inner.command(&[if on { DISPLAY_OFF } else { DISPLAY_ON }]);
            }
        });
    }

    fn blanked(&self) -> bool {
        BLANKED.load(Ordering::Relaxed)
    }

    fn write_stats(&self, out: &mut impl core::fmt::Write) {
        let _ = write!(
            out,
            "lcd: ST7567 21x8, {} pages sent{}",
            PAGES_SENT.load(Ordering::Relaxed),
            if BLANKED.load(Ordering::Relaxed) {
                ", blanked"
            } else {
                ""
            }
        );
    }

    fn flush(&self) {
        // SAFETY: core 0's screen task, between its writes (the screen's one writer is the caller).
        let screen = unsafe { &*core::ptr::addr_of!(SCREEN) };
        INNER.lock(|i| {
            let mut i = i.borrow_mut();
            let Some(inner) = i.as_mut() else {
                return;
            };
            inner.lcd.draw_text(screen, 0, 0);
            for p in 0..PAGES {
                if row_inverted(screen, p) {
                    for b in inner.lcd.pages[p].iter_mut().take(WIDTH - 1).skip(lcd::LEFT) {
                        *b = !*b;
                    }
                }
                if inner.lcd.pages[p] != inner.sent.pages[p] {
                    inner.send_page(p);
                }
            }
        });
    }
}

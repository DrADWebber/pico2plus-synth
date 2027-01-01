// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Portions: the ST7567 INIT bytes follow pimoroni-pico (MIT, Copyright (c) 2021 Pimoroni Ltd);
// see below and THIRD_PARTY.md.
//! The GFX Pack's 128 × 64 monochrome LCD (ST7567; SPEC §15.1, PLAN M10.4): a framebuffer in the controller's own
//! page layout and a 21 × 8 text grid drawn with the 5 × 7 font (`font5x7`). No floats, no heap: the firmware's
//! `drivers/st7567.rs` sends `INIT` once, then for each page `page_commands(p)` (as commands, DC low) and
//! `pages[p]` (as data, DC high).
//!
//! Layout: 8 pages of 128 bytes; byte `x` of page `p` holds the pixels (x, 8p) .. (x, 8p + 7), bit 0 = the top one.
//! A text cell is 6 × 8 pixels: the glyph's 5 columns, then one blank column. Row `r` of the grid is page `r`.
//! 21 cells are 126 pixels; the 2 spare columns are x = 0 (left margin) and x = 127 (right margin), never drawn.

use super::font5x7::FONT5X7;
use super::text::{INVERSE, TextScreen};

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 64;
pub const PAGES: usize = HEIGHT / 8;
/// The text grid: 21 columns of 6 pixels, 8 rows of 8.
pub const COLS: usize = 21;
pub const ROWS: usize = 8;
pub const CELL_W: usize = 6;
/// x of the first cell's first column (the left margin).
pub const LEFT: usize = 1;

/// The init sequence Pimoroni's driver sends after the reset pulse, all as commands (DC low):
/// pimoroni-pico `drivers/st7567/st7567.cpp`, `ST7567::init` (MIT licence, © 2021 Pimoroni Ltd).
pub const INIT: [u8; 10] = [
    0xA3, // BIAS_1_7
    0xA0, // SEG_DIR_NORMAL
    0xC8, // SETCOMREVERSE
    0xA6, // DISPNORMAL
    0x40, // SETSTARTLINE | 0
    0x2F, // POWERCTRL (booster, regulator, follower on)
    0x24, // REG_RATIO | 4
    0xAF, // DISPON
    0x81, // SETCONTRAST, then the contrast value as the next command byte
    0x1E, // contrast 30
];

/// The commands before page `p`'s 128 data bytes (as Pimoroni's `update`): read-modify-write mode, the page address
/// (`p` is masked to 0..=7), column address low nibble 0, high nibble 0.
pub fn page_commands(p: u8) -> [u8; 4] {
    [0xE0, 0xB0 | (p & 0x07), 0x00, 0x10]
}

/// The 5 columns of `c`'s glyph; bytes outside 0x20..=0x7E draw as `?`.
pub fn glyph(c: u8) -> [u8; 5] {
    let c = if (0x20..=0x7E).contains(&c) { c } else { b'?' };
    let i = usize::from(c - 0x20) * 5;
    let mut g = [0u8; 5];
    g.copy_from_slice(&FONT5X7[i..i + 5]);
    g
}

pub struct Lcd {
    pub pages: [[u8; WIDTH]; PAGES],
}

impl Default for Lcd {
    fn default() -> Self {
        Self::new()
    }
}

impl Lcd {
    /// All pixels off.
    pub const fn new() -> Self {
        Lcd {
            pages: [[0; WIDTH]; PAGES],
        }
    }

    /// All pixels off.
    pub fn clear(&mut self) {
        self.pages = [[0; WIDTH]; PAGES];
    }

    /// Sets pixel (`x`, `y`) on or off; outside 128 × 64 nothing happens.
    pub fn set_pixel(&mut self, x: usize, y: usize, on: bool) {
        if x >= WIDTH || y >= HEIGHT {
            return;
        }
        let bit = 1u8 << (y % 8);
        let byte = &mut self.pages[y / 8][x];
        if on {
            *byte |= bit;
        } else {
            *byte &= !bit;
        }
    }

    /// Whether pixel (`x`, `y`) is on; false outside 128 × 64.
    pub fn pixel(&self, x: usize, y: usize) -> bool {
        x < WIDTH && y < HEIGHT && self.pages[y / 8][x] & (1 << (y % 8)) != 0
    }

    /// Draws `c` in cell (`row`, `col`): bit 7 of `c` set draws it inverse (as `TextScreen` cells), and the low 7
    /// bits outside 0x20..=0x7E draw `?`. Outside the 21 × 8 grid nothing happens.
    pub fn put_char(&mut self, row: usize, col: usize, c: u8) {
        if row >= ROWS || col >= COLS {
            return;
        }
        let g = glyph(c & !INVERSE);
        let fill = if c & INVERSE != 0 { 0xFF } else { 0x00 };
        let x0 = LEFT + col * CELL_W;
        for (i, byte) in self.pages[row][x0..x0 + CELL_W].iter_mut().enumerate() {
            *byte = g.get(i).copied().unwrap_or(0x00) ^ fill;
        }
    }

    /// Writes `text` from cell (`row`, `col`), cut at the right edge. Returns the cells written.
    pub fn put(&mut self, row: usize, col: usize, text: &[u8]) -> usize {
        if row >= ROWS || col >= COLS {
            return 0;
        }
        let n = text.len().min(COLS - col);
        for (i, &c) in text.iter().take(n).enumerate() {
            self.put_char(row, col + i, c);
        }
        n
    }

    /// Draws the 21 × 8 window of `screen` whose top-left cell is (`top`, `left`): every cell of the grid, with
    /// spaces where the window runs past the screen's 80 × 30 cells. Inverse cells stay inverse.
    pub fn draw_text(&mut self, screen: &TextScreen, top: usize, left: usize) {
        for row in 0..ROWS {
            for col in 0..COLS {
                let c = screen
                    .cells
                    .get(top + row)
                    .and_then(|r| r.get(left + col))
                    .copied()
                    .unwrap_or(b' ');
                self.put_char(row, col, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_zero(lcd: &Lcd) -> bool {
        lcd.pages.iter().all(|p| p.iter().all(|&b| b == 0))
    }

    // REQ: BRD-1
    #[test]
    fn the_font_is_copied_exactly() {
        let mut h: u32 = 0x811C_9DC5;
        for &b in FONT5X7.iter() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        assert_eq!(h, 0x91A6_C580, "{h:08x}");
        assert_eq!(glyph(b'A'), [0x7C, 0x12, 0x11, 0x12, 0x7C]);
        assert_eq!(glyph(b' '), [0; 5]);
        assert_eq!(glyph(b'~'), [0x02, 0x01, 0x02, 0x04, 0x02]);
        assert_eq!(glyph(b'0'), [0x3E, 0x51, 0x49, 0x45, 0x3E]);
    }

    // REQ: BRD-1
    #[test]
    fn a_pixel_is_a_bit_of_its_page_column_byte() {
        let mut lcd = Lcd::new();
        lcd.set_pixel(0, 0, true);
        assert_eq!(lcd.pages[0][0], 0x01);
        lcd.set_pixel(127, 63, true);
        assert_eq!(lcd.pages[7][127], 0x80);
        lcd.set_pixel(5, 10, true);
        assert_eq!(lcd.pages[1][5], 0x04);
        lcd.set_pixel(5, 15, true);
        assert_eq!(lcd.pages[1][5], 0x84);
        assert!(lcd.pixel(5, 10));
        assert!(lcd.pixel(127, 63));
        assert!(!lcd.pixel(5, 11));
        lcd.set_pixel(5, 10, false);
        assert_eq!(lcd.pages[1][5], 0x80);
        lcd.set_pixel(5, 10, false);
        assert_eq!(lcd.pages[1][5], 0x80, "clearing a pixel that is off leaves it off");
        lcd.clear();
        assert!(all_zero(&lcd));
    }

    // REQ: BRD-1
    #[test]
    fn pixels_outside_the_screen_are_ignored() {
        let mut lcd = Lcd::new();
        lcd.set_pixel(128, 0, true);
        lcd.set_pixel(0, 64, true);
        lcd.set_pixel(usize::MAX, usize::MAX, true);
        assert!(all_zero(&lcd));
        assert!(!lcd.pixel(128, 0));
        assert!(!lcd.pixel(0, 64));
    }

    // REQ: BRD-1
    #[test]
    fn a_letter_in_the_first_cell() {
        let mut lcd = Lcd::new();
        lcd.put_char(0, 0, b'A');
        assert_eq!(lcd.pages[0][..8], [0x00, 0x7C, 0x12, 0x11, 0x12, 0x7C, 0x00, 0x00]);
        for p in &lcd.pages[1..] {
            assert!(p.iter().all(|&b| b == 0));
        }
    }

    // REQ: BRD-1
    #[test]
    fn the_last_cell_and_the_margins() {
        let mut lcd = Lcd::new();
        lcd.put_char(7, 20, b'A');
        assert_eq!(&lcd.pages[7][121..126], &[0x7C, 0x12, 0x11, 0x12, 0x7C]);
        assert_eq!(lcd.pages[7][120], 0);
        assert_eq!(lcd.pages[7][126], 0);
        assert_eq!(lcd.pages[7][127], 0);
        lcd.put_char(7, 20, b'A' | INVERSE);
        assert_eq!(&lcd.pages[7][120..], &[0x00, 0x83, 0xED, 0xEE, 0xED, 0x83, 0xFF, 0x00]);
        lcd.put_char(3, 1, b' ' | INVERSE);
        assert_eq!(&lcd.pages[3][6..14], &[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
    }

    // REQ: BRD-1
    #[test]
    fn other_bytes_draw_a_question_mark() {
        let q = glyph(b'?');
        assert_eq!(q, [0x02, 0x01, 0x59, 0x09, 0x06]);
        for c in [0x00u8, 0x07, 0x1F, 0x7F] {
            assert_eq!(glyph(c), q);
        }
        let mut lcd = Lcd::new();
        lcd.put_char(0, 0, 0x7F);
        assert_eq!(&lcd.pages[0][1..6], &[0x02, 0x01, 0x59, 0x09, 0x06]);
        lcd.put_char(0, 0, 0xFF);
        assert_eq!(&lcd.pages[0][1..7], &[0xFD, 0xFE, 0xA6, 0xF6, 0xF9, 0xFF]);
    }

    // REQ: BRD-1
    #[test]
    fn text_is_cut_at_the_grid() {
        let mut lcd = Lcd::new();
        assert_eq!(lcd.put(0, 15, b"0123456789"), 6);
        assert_eq!(&lcd.pages[0][121..126], &glyph(b'5'));
        assert_eq!(lcd.pages[0][127], 0);
        let before = lcd.pages;
        assert_eq!(lcd.put(8, 0, b"x"), 0);
        assert_eq!(lcd.put(0, 21, b"x"), 0);
        assert_eq!(lcd.put(2, 3, b""), 0);
        lcd.put_char(8, 0, b'A');
        lcd.put_char(0, 21, b'A');
        lcd.put_char(usize::MAX, usize::MAX, b'A');
        assert_eq!(lcd.pages, before);
    }

    // REQ: BRD-1
    #[test]
    fn a_window_of_the_text_screen() {
        let mut screen = TextScreen::new();
        screen.put(2, 10, b"Hi");
        screen.invert(3, 10..11);
        screen.put(2, 30, b"ZY");
        let mut lcd = Lcd::new();
        lcd.draw_text(&screen, 2, 10);
        assert_eq!(&lcd.pages[0][1..6], &glyph(b'H'));
        assert_eq!(&lcd.pages[0][7..12], &glyph(b'i'));
        assert_eq!(&lcd.pages[0][121..126], &glyph(b'Z'));
        assert_eq!(&lcd.pages[0][126..], &[0x00, 0x00], "Y is outside the window");
        assert_eq!(&lcd.pages[1][..8], &[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        for p in &lcd.pages[2..] {
            assert!(p.iter().all(|&b| b == 0));
        }
        let mut lcd = Lcd::new();
        lcd.put_char(0, 0, b'A');
        lcd.draw_text(&screen, 25, 70);
        assert!(all_zero(&lcd));
    }

    // REQ: BRD-1
    #[test]
    fn init_and_page_commands_are_pimoronis() {
        assert_eq!(INIT, [0xA3, 0xA0, 0xC8, 0xA6, 0x40, 0x2F, 0x24, 0xAF, 0x81, 0x1E]);
        assert_eq!(page_commands(0), [0xE0, 0xB0, 0x00, 0x10]);
        assert_eq!(page_commands(7), [0xE0, 0xB7, 0x00, 0x10]);
        assert_eq!(page_commands(9), [0xE0, 0xB1, 0x00, 0x10]);
    }
}

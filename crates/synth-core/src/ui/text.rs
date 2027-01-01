// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text screen (SPEC §14.2, DECISIONS D-18): an 80 × 30 grid of characters with one colour pair per row, and
//! `draw_row`, which turns one pixel row of it into RGB332 pixels for the DVI scan-out.
//!
//! A cell holds ASCII 0x20–0x7E; bit 7 set draws it inverse (fg and bg swapped). Each text row is 8 pixel rows of
//! `draw_row` (shown twice each by the scan-out), so a cell is 8 × 16 output pixels.

use core::ops::Range;

pub const COLS: usize = 80;
pub const ROWS: usize = 30;
/// Pixel rows `draw_row` makes (each shown on two of the 480 output lines).
pub const PIXEL_ROWS: usize = ROWS * 8;
/// Words in one pixel row: 640 pixels, 4 a word.
pub const ROW_WORDS: usize = COLS * 2;

/// A row's colours, RGB332 each (`RRRGGGBB`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowColour {
    pub fg: u8,
    pub bg: u8,
}

/// Light grey on dark blue: ordinary text.
pub const NORMAL: RowColour = RowColour { fg: 0xB6, bg: 0x02 };
/// Yellow on dark blue: the title.
pub const TITLE: RowColour = RowColour { fg: 0xFC, bg: 0x02 };
/// White on mid blue: the selected line.
pub const BAR: RowColour = RowColour { fg: 0xFF, bg: 0x0B };
/// Black on grey: the status lines.
pub const STATUS: RowColour = RowColour { fg: 0x00, bg: 0x92 };
/// White on red: an error.
pub const WARN: RowColour = RowColour { fg: 0xFF, bg: 0xE0 };

/// Bit 7 of a cell: draw it inverse.
pub const INVERSE: u8 = 0x80;

pub struct TextScreen {
    pub cells: [[u8; COLS]; ROWS],
    pub colours: [RowColour; ROWS],
}

impl Default for TextScreen {
    fn default() -> Self {
        Self::new()
    }
}

/// A byte as it may be stored in a cell: printable ASCII stays, anything else becomes `?`.
#[inline]
fn clean(b: u8) -> u8 {
    if (0x20..=0x7E).contains(&b) { b } else { b'?' }
}

impl TextScreen {
    /// All spaces, `NORMAL` colours.
    pub const fn new() -> Self {
        TextScreen {
            cells: [[b' '; COLS]; ROWS],
            colours: [NORMAL; ROWS],
        }
    }

    /// All spaces, `NORMAL` colours.
    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// True if the row is all spaces and nothing in it is inverse (out-of-range rows are blank).
    pub fn row_is_blank(&self, row: usize) -> bool {
        self.cells.get(row).is_none_or(|r| r.iter().all(|&c| c == b' '))
    }

    /// Writes `text` from (`row`, `col`), cut at the right edge; bytes outside 0x20–0x7E become `?`.
    /// Returns the bytes put.
    pub fn put(&mut self, row: usize, col: usize, text: &[u8]) -> usize {
        let Some(r) = self.cells.get_mut(row) else {
            return 0;
        };
        let Some(dest) = r.get_mut(col..) else {
            return 0;
        };
        let n = dest.len().min(text.len());
        for (d, &s) in dest.iter_mut().zip(text) {
            *d = clean(s);
        }
        n
    }

    /// Writes `text` so that it ends at the last column (its start is kept if it is wider than the screen).
    pub fn put_right(&mut self, row: usize, text: &[u8]) {
        self.put(row, COLS.saturating_sub(text.len()), text);
    }

    pub fn set_colour(&mut self, row: usize, c: RowColour) {
        if let Some(rc) = self.colours.get_mut(row) {
            *rc = c;
        }
    }

    /// Marks the cells `cols` of `row` inverse (cut at the right edge).
    pub fn invert(&mut self, row: usize, cols: Range<usize>) {
        if let Some(r) = self.cells.get_mut(row) {
            let end = cols.end.min(COLS);
            if let Some(cells) = r.get_mut(cols.start.min(end)..end) {
                for c in cells {
                    *c |= INVERSE;
                }
            }
        }
    }
}

/// The 16 four-pixel words for `fg`/`bg`: bit 3 of the index is the leftmost pixel, in byte 0.
#[inline]
fn nibble_table(fg: u8, bg: u8) -> [u32; 16] {
    let fg = u32::from(fg) * 0x0101_0101;
    let bg = u32::from(bg) * 0x0101_0101;
    NIBBLE_MASKS.map(|m| (fg & m) | (bg & !m))
}

/// For each 4-bit glyph piece, 0xFF in the bytes whose pixel is set (bit 3 → byte 0).
const NIBBLE_MASKS: [u32; 16] = {
    let mut t = [0u32; 16];
    let mut n = 0;
    while n < 16 {
        let mut i = 0;
        while i < 4 {
            if n & (8 >> i) != 0 {
                t[n] |= 0xFF << (8 * i);
            }
            i += 1;
        }
        n += 1;
    }
    t
};

/// One pixel row `y` (0..240) of the 640-pixel line, 4 RGB332 pixels per word, byte 0 = leftmost pixel.
/// Text row `y / 8`, glyph row `y % 8`. Rows past the screen come out black.
///
/// Runs in an interrupt on the board: two 16-entry tables (normal and inverse) for the row's colours, then per
/// cell one font byte, two table lookups and two stores.
#[inline]
pub fn draw_row(screen: &TextScreen, font: &[u8; 768], y: usize, out: &mut [u32; ROW_WORDS]) {
    let row = y / 8;
    let gy = y % 8;
    let (Some(cells), Some(colour)) = (screen.cells.get(row), screen.colours.get(row)) else {
        out.fill(0);
        return;
    };
    let tables = [nibble_table(colour.fg, colour.bg), nibble_table(colour.bg, colour.fg)];
    for (pair, &c) in out.as_chunks_mut::<2>().0.iter_mut().zip(cells.iter()) {
        let ch = c & 0x7F;
        let ch = if ch < 0x20 { b'?' } else { ch };
        let bits = font.get(usize::from(ch - 0x20) * 8 + gy).copied().unwrap_or(0);
        let t = &tables[usize::from(c >> 7) & 1];
        *pair = [t[usize::from(bits >> 4)], t[usize::from(bits & 0x0F)]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: UI-8
    #[test]
    fn put_cuts_at_the_edge_and_cleans_bytes() {
        let mut s = TextScreen::new();
        assert_eq!(s.put(3, 76, b"abcdefg"), 4);
        assert_eq!(&s.cells[3][76..], b"abcd");
        assert_eq!(s.put(4, 0, &[b'x', 0x07, 0xC3, 0x7F, b'~']), 5);
        assert_eq!(&s.cells[4][..5], b"x???~");
        assert_eq!(s.put(4, 80, b"zz"), 0);
        assert_eq!(s.put(30, 0, b"zz"), 0);
        s.put_right(5, b"end");
        assert_eq!(&s.cells[5][77..], b"end");
        assert_eq!(s.cells[5][76], b' ');
    }

    // REQ: UI-8
    #[test]
    fn row_is_blank_sees_text_and_inverse_spaces() {
        let mut s = TextScreen::new();
        assert!(s.row_is_blank(0) && s.row_is_blank(29) && s.row_is_blank(99));
        s.put(1, 10, b"x");
        assert!(!s.row_is_blank(1));
        s.invert(2, 5..7);
        assert!(!s.row_is_blank(2), "inverse spaces show as a bar");
        s.invert(6, 78..200); // cut, no panic
        assert_eq!(s.cells[6][79], b' ' | INVERSE);
        s.clear();
        assert!((0..ROWS).all(|r| s.row_is_blank(r)));
    }

    /// A font whose every glyph is blank except `A` (0x41): rows 0 and 7 differ, so pixel order and glyph rows show.
    fn test_font() -> [u8; 768] {
        let mut f = [0u8; 768];
        let a = (0x41 - 0x20) * 8;
        f[a] = 0b1000_0001; // row 0: leftmost and rightmost pixel
        f[a + 7] = 0b0110_0000; // row 7: pixels 1 and 2
        let q = (usize::from(b'?') - 0x20) * 8;
        f[q] = 0xFF;
        f
    }

    fn pixel(out: &[u32; ROW_WORDS], x: usize) -> u8 {
        out[x / 4].to_le_bytes()[x % 4]
    }

    // REQ: UI-8
    #[test]
    fn draw_row_pixel_order_colours_inverse_and_glyph_rows() {
        let font = test_font();
        let mut s = TextScreen::new();
        let c = RowColour { fg: 0xAA, bg: 0x11 };
        s.set_colour(2, c);
        s.cells[2][0] = b'A';
        s.cells[2][1] = b'A' | INVERSE;
        s.cells[2][2] = 0x05; // control byte: drawn as '?'
        let mut out = [0u32; ROW_WORDS];

        draw_row(&s, &font, 2 * 8, &mut out); // glyph row 0
        let row0: [u8; 8] = core::array::from_fn(|x| pixel(&out, x));
        assert_eq!(row0, [0xAA, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0xAA]);
        let inv: [u8; 8] = core::array::from_fn(|x| pixel(&out, 8 + x));
        assert_eq!(inv, [0x11, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0x11]);
        assert!((16..24).all(|x| pixel(&out, x) == 0xAA), "control byte drawn as '?'");
        assert!((24..640).all(|x| pixel(&out, x) == 0x11));
        assert_eq!(out[0], 0x11_11_11_AA, "byte 0 = leftmost pixel");

        draw_row(&s, &font, 2 * 8 + 7, &mut out); // glyph row 7
        let row7: [u8; 8] = core::array::from_fn(|x| pixel(&out, x));
        assert_eq!(row7, [0x11, 0xAA, 0xAA, 0x11, 0x11, 0x11, 0x11, 0x11]);

        draw_row(&s, &font, 0, &mut out); // another text row: NORMAL background
        assert!((0..640).all(|x| pixel(&out, x) == NORMAL.bg));
        draw_row(&s, &font, PIXEL_ROWS, &mut out); // past the end
        assert!(out.iter().all(|&w| w == 0));
    }
}

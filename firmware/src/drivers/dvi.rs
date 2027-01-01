// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Copied from fruitjam-emu `firmware/src/dvi.rs` (DECISIONS D-18), then changed: RGB332 text rows drawn
// from a `TextScreen` instead of a palette frame buffer; one-word table entries in a self-restarting ring instead of
// 16-byte entries and a restart entry; blank rows share one buffer; `blank()`; per-row interrupt cost counters.
//! DVI text display through the HSTX (DECISIONS D-18, SPEC §14.7): 640 × 480 at 60 Hz, an 80 × 30 `TextScreen`
//! drawn row by row in RGB332, each of its 240 pixel rows shown on two output lines.
//!
//! **The CPU is never in the signal's timing** (fruitjam-emu's D-4/D-5, proven on this board): the HSTX command
//! expander reads every FIFO word that isn't data as a command, so one late or stale word puts it out of step for
//! good, and a frame rhythm that hangs on an interrupt loses the monitor's sync. So two DMA channels do it all:
//!
//! - **D** (`CH_DATA`) sends one output line, always `LINE_WORDS` words (its count reloads on every trigger), from
//!   the address it is given into the HSTX FIFO, paced by the HSTX, and chains to C.
//! - **C** (`CH_CTRL`) copies one word of the table (the next line's address) into D's read-address trigger, which
//!   starts D. C's read address wraps around the table (a 2 KB ring, the table aligned to 2 KB), so the frame loop
//!   restarts itself: no restart entry and no third channel.
//!
//! Every line is therefore a block of 169 words: an active line is the 9 command words of `VACTIVE` and 160 words of
//! pixels (a row buffer, or the shared blank row); a blanking line's block is padded to 169 words with a `RAW` run of
//! sync words (exact timing, no `NOP` padding). The 45 blanking lines take 32 table entries (13 of them two lines a
//! block), so the table is exactly 512 entries: 480 active lines + 32.
//!
//! **Drawing** (on core 0): C raises DMA_IRQ_1 as it starts each line; the handler draws the pixel rows up to
//! `FILL_AHEAD` rows past the row being sent into 4 row buffers (row r in buffer r % 4) with
//! `synth_core::ui::text::draw_row`, and points the row's two table entries at its buffer. A row whose text row is
//! blank (all spaces, nothing inverse, the blank row's colour) isn't drawn: its entries point at the blank row. If
//! the handler is late, a row shows stale pixels for a frame (counted in `LATE_ROWS`); the signal itself can't go out
//! of step. `blank(true)` points every active line at the blank row and masks the interrupt (load shedding, SPEC
//! §14.6): the monitor stays in sync.
//!
//! HSTX set-up as in pico-examples `hstx/dvi_out_hstx_encoder` (its RGB332 configuration) and fruitjam-emu's `dvi.rs`
//! (pins, clock, reset). `RGB565` documents fruitjam-emu's 16-bit set-up, the fallback of D-18.

use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_rp::interrupt::InterruptExt;
use embassy_rp::pac;
use embassy_rp::pac::dma::vals::{DataSize, TreqSel};
use embassy_rp::peripherals::{DMA_CH2, DMA_CH3};
use synth_core::ui::font::FONT;
use synth_core::ui::text::{self, NORMAL, PIXEL_ROWS, ROW_WORDS, TextScreen};

// ---- VGA 640×480 @ 60 Hz timing (fruitjam-emu SPEC §3.2) ----
const H_FRONT: u32 = 16;
const H_SYNC: u32 = 96;
const H_BACK: u32 = 48;
const H_ACTIVE: u32 = 640;
const V_ACTIVE: usize = 480;
const V_FRONT: usize = 10;
const V_SYNC: usize = 2;
const V_BACK: usize = 33;

/// Command words at the head of an active line (`VACTIVE`), and the words of every line's block.
const HEAD: usize = 9;
const LINE_WORDS: usize = HEAD + ROW_WORDS;
/// Row buffers (a power of two dividing `PIXEL_ROWS`), and how many rows past the one being sent are kept drawn.
/// With 4 buffers, the buffer of row `shown + 3` last held `shown − 1`, which has been sent: a row is drawn ~3 rows
/// (190 µs) before it is due.
const ROW_BUFFERS: usize = 4;
const FILL_AHEAD: u32 = 3;
/// Table entries: one per active line, 32 for the blanking (`build_table`). A power of two: the table is C's ring.
const ENTRIES: usize = 512;
const RING_BITS: u8 = 11; // 512 entries × 4 bytes = 2^11
const _: () = assert!(ENTRIES * 4 == 1 << RING_BITS && ENTRIES == V_ACTIVE + 32);
const _: () = assert!(V_ACTIVE == 2 * PIXEL_ROWS);
/// The row count the interrupt keeps across frames wraps at this (a multiple of `PIXEL_ROWS`).
const SPAN: u32 = 4096 * PIXEL_ROWS as u32;

/// The 8-bit pixel set-up (D-18). False: fruitjam-emu's RGB565 expander settings, kept for the record; the row
/// drawing here is RGB332 only, so switching needs a 320-word line and a 16-bit `draw_row` (the fallback of D-18).
const RGB565: bool = false;
/// The colour of the shared blank row (RGB332): `NORMAL`'s background, so a blank row of an open menu looks drawn.
pub const BLANK_BG: u8 = NORMAL.bg;

// ---- TMDS control symbols and HSTX commands (as fruitjam-emu and pico-examples) ----
const TMDS_CTRL_00: u32 = 0x354;
const TMDS_CTRL_01: u32 = 0x0AB;
const TMDS_CTRL_10: u32 = 0x154;
const TMDS_CTRL_11: u32 = 0x2AB;
/// Sync symbols for the three lanes: lane 0 carries (V, H); lanes 1 and 2 carry 00. Both syncs are active low, so
/// "V1" means vertical sync *not* active.
const SYNC_V0_H0: u32 = TMDS_CTRL_00 | (TMDS_CTRL_00 << 10) | (TMDS_CTRL_00 << 20);
const SYNC_V0_H1: u32 = TMDS_CTRL_01 | (TMDS_CTRL_00 << 10) | (TMDS_CTRL_00 << 20);
const SYNC_V1_H0: u32 = TMDS_CTRL_10 | (TMDS_CTRL_00 << 10) | (TMDS_CTRL_00 << 20);
const SYNC_V1_H1: u32 = TMDS_CTRL_11 | (TMDS_CTRL_00 << 10) | (TMDS_CTRL_00 << 20);
/// `RAW`: the next n words are sent as they are, one per pixel period. `RAW_REPEAT`: the next word, n times.
const CMD_RAW: u32 = 0x0 << 12;
const CMD_RAW_REPEAT: u32 = 0x1 << 12;
const CMD_TMDS: u32 = 0x2 << 12;
const CMD_NOP: u32 = 0xF << 12;

/// An active line's commands: front porch, sync, back porch, then 640 TMDS pixels from the 160 words that follow.
const VACTIVE: [u32; HEAD] = [
    CMD_RAW_REPEAT | H_FRONT,
    SYNC_V1_H1,
    CMD_NOP,
    CMD_RAW_REPEAT | H_SYNC,
    SYNC_V1_H0,
    CMD_NOP,
    CMD_RAW_REPEAT | H_BACK,
    SYNC_V1_H1,
    CMD_TMDS | H_ACTIVE,
];

/// One line's block: 9 command words, then 160 words of pixels or padding.
#[repr(C)]
struct Line {
    head: [u32; HEAD],
    px: [u32; ROW_WORDS],
}

impl Line {
    const fn zero() -> Self {
        Line {
            head: [0; HEAD],
            px: [0; ROW_WORDS],
        }
    }
}

/// D's read address for each line, in sending order. Aligned to its size: C's read address wraps within it.
#[repr(C, align(2048))]
struct Table([u32; ENTRIES]);

/// The table, placed by memory.x at the start of SRAM (section `.display_table`, NOLOAD), where the 2 KB alignment
/// costs no padding. Written by `build_table` before the DMA starts, then by the interrupt and `blank`.
#[unsafe(link_section = ".display_table")]
static mut TABLE: Table = Table([0; ENTRIES]);
/// The row buffers and the shared blank row (command words written once by `start`).
static mut ROWS: [Line; ROW_BUFFERS] = [const { Line::zero() }; ROW_BUFFERS];
static mut BLANK_ROW: Line = Line::zero();
/// Blanking blocks: one line (vsync off), two lines (vsync off), two lines (vsync on).
static mut VBLANK_1: [u32; LINE_WORDS] = [0; LINE_WORDS];
static mut VBLANK_2: [u32; LINE_WORDS] = [0; LINE_WORDS];
static mut VSYNC_2: [u32; LINE_WORDS] = [0; LINE_WORDS];

/// The character grid shown (SRAM: the interrupt reads it). Core 0 writes it through `screen()`.
pub(crate) static mut SCREEN: TextScreen = TextScreen::new();

/// Frames started while drawing was on (not while blanked: the interrupt is masked then).
pub static FRAMES: AtomicU32 = AtomicU32::new(0);
/// Rows drawn too late (after their first line had started): each is a row shown stale for one frame.
pub static LATE_ROWS: AtomicU32 = AtomicU32::new(0);
/// Pixel rows drawn (not blank) since start.
pub static ROWS_DRAWN: AtomicU32 = AtomicU32::new(0);
/// The most core cycles one pixel row took to draw since last read (`take_row_cycles_max`).
static ROW_CYCLES_MAX: AtomicU32 = AtomicU32::new(0);
/// Core cycles spent in the interrupt handler since last read (`take_busy_cycles`); entry and exit not counted.
static BUSY_CYCLES: AtomicU32 = AtomicU32::new(0);
/// The scan-out runs (`start` succeeded); the display is blanked.
static RUNNING: AtomicBool = AtomicBool::new(false);
static BLANKED: AtomicBool = AtomicBool::new(false);
/// Set by `blank(false)`: the interrupt restarts its row count at the row being sent (no late rows counted).
static RESYNC: AtomicBool = AtomicBool::new(true);
/// The interrupt's state (only it writes these): the next row to draw, counted across frames modulo `SPAN`, the
/// frame count modulo 4096 and the table entry seen last.
static NEXT_FILL: AtomicU32 = AtomicU32::new(0);
static FRAME_MOD: AtomicU32 = AtomicU32::new(0);
static LAST_ENTRY: AtomicU32 = AtomicU32::new(0);
/// Whether a text row is blank, worked out at its first pixel row drawn and kept for its other 7: `row + 1` in
/// bits 0–7 (0 = nothing kept), blank in bit 8.
static BLANK_CACHE: AtomicU32 = AtomicU32::new(0);

/// DMA channels used (0 is I2S, 1 the NeoPixels). The main firmware hands `DMA_CH2`/`DMA_CH3` to `start`.
pub const CH_DATA: usize = 2;
pub const CH_CTRL: usize = 3;

/// The text screen, for core 0 to draw into (the menu task; never an interrupt).
///
/// # Safety
/// Call from one place on core 0 only, and don't keep two of these references. The scan-out interrupt reads the
/// grid while it is being written: a row can be shown half old, half new for one frame (tearing, accepted: D-18).
/// To avoid blank flashes, write whole rows (draw elsewhere and copy changed rows), not `clear()` and redraw.
pub unsafe fn screen() -> &'static mut TextScreen {
    // SAFETY: see the function's contract.
    unsafe { &mut *addr_of_mut!(SCREEN) }
}

/// True if the scan-out runs; true if it is blanked.
pub fn running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

pub fn blanked() -> bool {
    BLANKED.load(Ordering::Relaxed)
}

/// The most cycles one pixel row took to draw since the last call.
pub fn take_row_cycles_max() -> u32 {
    ROW_CYCLES_MAX.swap(0, Ordering::Relaxed)
}

/// Cycles spent in the drawing interrupt since the last call.
pub fn take_busy_cycles() -> u32 {
    BUSY_CYCLES.swap(0, Ordering::Relaxed)
}

/// D's control word: 32-bit reads into the HSTX FIFO, paced by the HSTX, chaining to C. Written once (D's count
/// and control are the same for every line; only its read address comes from the table).
fn data_ctrl() -> u32 {
    let mut ctrl = pac::dma::regs::CtrlTrig(0);
    ctrl.set_en(true);
    ctrl.set_high_priority(true);
    ctrl.set_data_size(DataSize::SIZE_WORD);
    ctrl.set_incr_read(true);
    ctrl.set_incr_write(false);
    ctrl.set_chain_to(CH_CTRL as u8);
    ctrl.set_treq_sel(TreqSel::HSTX);
    ctrl.set_irq_quiet(true);
    ctrl.0
}

/// C's control word: one word a trigger from the table (read wraps every 2 KB) into D's AL3_READ_ADDR_TRIG, unpaced,
/// no chain (chaining to itself), an interrupt each time (C's IRQ, routed to DMA_IRQ_1).
fn ctrl_ctrl() -> u32 {
    let mut ctrl = pac::dma::regs::CtrlTrig(0);
    ctrl.set_en(true);
    ctrl.set_high_priority(true);
    ctrl.set_data_size(DataSize::SIZE_WORD);
    ctrl.set_incr_read(true);
    ctrl.set_incr_write(false);
    ctrl.set_ring_size(RING_BITS);
    ctrl.set_ring_sel(false); // the ring applies to the read address
    ctrl.set_chain_to(CH_CTRL as u8);
    ctrl.set_treq_sel(TreqSel::PERMANENT);
    ctrl.set_irq_quiet(false);
    ctrl.0
}

/// One blanking line's 6 command words (front porch, sync, back porch and the inactive pixels) with the last run
/// `pad` symbols short, then (if `pad` > 0) `RAW | pad` and `pad` sync words. Returns the words written.
fn blank_line(out: &mut [u32], vsync: bool, pad: u32) -> usize {
    let (h1, h0) = if vsync {
        (SYNC_V0_H1, SYNC_V0_H0)
    } else {
        (SYNC_V1_H1, SYNC_V1_H0)
    };
    let words = [
        CMD_RAW_REPEAT | H_FRONT,
        h1,
        CMD_RAW_REPEAT | H_SYNC,
        h0,
        CMD_RAW_REPEAT | (H_BACK + H_ACTIVE - pad),
        h1,
    ];
    let mut n = 0;
    for (o, w) in out.iter_mut().zip(words) {
        *o = w;
        n += 1;
    }
    if pad > 0 {
        let rest = out.iter_mut().skip(n);
        for (i, o) in rest.take(pad as usize + 1).enumerate() {
            *o = if i == 0 { CMD_RAW | pad } else { h1 };
            n += 1;
        }
    }
    n
}

/// Fills a blanking block of `lines` (1 or 2) lines to exactly `LINE_WORDS` words.
fn blank_block(out: &mut [u32; LINE_WORDS], lines: usize, vsync: bool) {
    let mut n = 0;
    if lines == 2 {
        n = blank_line(out, vsync, 0);
    }
    // The last line: 6 words + RAW + pad words = what is left.
    let pad = (LINE_WORDS - n - 7) as u32;
    blank_line(&mut out[n..], vsync, pad);
}

/// Sets up the blocks and the table: active lines at the blank row, then the 45 blanking lines in 32 entries
/// (front porch 10 lines as 5 two-line blocks, vsync 2 lines as one, back porch 33 lines as 7 two-line blocks and
/// 19 single lines).
fn build_table() {
    // SAFETY: called before the DMA and its interrupt start; afterwards the DMA reads these, and only the
    // interrupt and `blank` write table entries.
    unsafe {
        blank_block(&mut *addr_of_mut!(VBLANK_1), 1, false);
        blank_block(&mut *addr_of_mut!(VBLANK_2), 2, false);
        blank_block(&mut *addr_of_mut!(VSYNC_2), 2, true);
        let rows = &mut *addr_of_mut!(ROWS);
        for row in rows.iter_mut() {
            row.head = VACTIVE;
        }
        let blank = &mut *addr_of_mut!(BLANK_ROW);
        blank.head = VACTIVE;
        blank.px.fill(u32::from(BLANK_BG) * 0x0101_0101);

        let table = &mut (*addr_of_mut!(TABLE)).0;
        let blank_addr = addr_of!(BLANK_ROW) as u32;
        let (one, two, sync) = (
            addr_of!(VBLANK_1) as u32,
            addr_of!(VBLANK_2) as u32,
            addr_of!(VSYNC_2) as u32,
        );
        table[..V_ACTIVE].fill(blank_addr);
        let mut i = V_ACTIVE;
        let mut put = |addr: u32, n: usize| {
            for e in table.iter_mut().skip(i).take(n) {
                *e = addr;
            }
            i += n;
        };
        put(two, V_FRONT / 2);
        put(sync, V_SYNC / 2);
        put(two, 7);
        put(one, V_BACK - 14);
        debug_assert_eq!(i, ENTRIES);
    }
}

/// Draws pixel row `y` (0..PIXEL_ROWS) into its buffer, or not at all if its text row is blank, and points its two
/// lines' table entries at the result.
#[unsafe(link_section = ".ram_text.display_row")]
#[inline(never)]
fn draw(y: usize) {
    // SAFETY: the interrupt is the only caller. The grid may be being written by core 0 (tearing accepted). The
    // buffer for `y` isn't being sent: rows are drawn at most FILL_AHEAD (< ROW_BUFFERS) rows ahead of the row being
    // sent, so the row last in this buffer is done. Table entries of rows ahead aren't being read by C.
    unsafe {
        let screen = &*addr_of!(SCREEN);
        let row = y / 8;
        let cache = BLANK_CACHE.load(Ordering::Relaxed);
        let blank = if cache & 0xFF == row as u32 + 1 {
            cache & 0x100 != 0
        } else {
            let blank = screen.row_is_blank(row) && screen.colours.get(row).is_none_or(|c| c.bg == BLANK_BG);
            BLANK_CACHE.store((row as u32 + 1) | (u32::from(blank) << 8), Ordering::Relaxed);
            blank
        };
        let addr = if blank {
            addr_of!(BLANK_ROW) as u32
        } else {
            let buf = &mut (*addr_of_mut!(ROWS))[y % ROW_BUFFERS];
            text::draw_row(screen, &FONT, y, &mut buf.px);
            ROWS_DRAWN.fetch_add(1, Ordering::Relaxed);
            buf as *const Line as u32
        };
        let table = &mut (*addr_of_mut!(TABLE)).0;
        if let Some(pair) = table.get_mut(2 * y..2 * y + 2) {
            pair.fill(addr);
        }
    }
}

/// The DMA interrupt (DMA_IRQ_1): bind it with `bind_interrupts!` to `ScanOut`; `start` enables it. Raised as C
/// hands D each line: draws rows ahead and counts frames. It only ever changes what the rows contain, never the
/// signal's timing.
pub struct ScanOut;

impl embassy_rp::interrupt::typelevel::Handler<embassy_rp::interrupt::typelevel::DMA_IRQ_1> for ScanOut {
    #[unsafe(link_section = ".ram_text.display_irq")]
    unsafe fn on_interrupt() {
        let pending = pac::DMA.ints(1).read() & (1 << CH_CTRL);
        pac::DMA.ints(1).write_value(pending);
        if pending == 0 {
            return;
        }
        let t0 = cortex_m::peripheral::DWT::cycle_count();
        // C's read address is one entry past the line D is now sending (wrapping in the ring).
        let table = addr_of!(TABLE) as u32;
        let read = pac::DMA.ch(CH_CTRL).read_addr().read();
        let entry = (read.wrapping_sub(table) / 4).wrapping_sub(1) % ENTRIES as u32;
        let mut frame = FRAME_MOD.load(Ordering::Relaxed);
        if entry < LAST_ENTRY.swap(entry, Ordering::Relaxed) {
            frame = (frame + 1) % (SPAN / PIXEL_ROWS as u32);
            FRAME_MOD.store(frame, Ordering::Relaxed);
            FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        // The pixel row being sent, counted across frames; during blanking, the frame's last row.
        let row = if (entry as usize) < V_ACTIVE {
            entry / 2
        } else {
            PIXEL_ROWS as u32 - 1
        };
        let shown = frame * PIXEL_ROWS as u32 + row;
        let mut next = NEXT_FILL.load(Ordering::Relaxed);
        // `a` at or after `b` (modulo SPAN).
        let at_or_after = |a: u32, b: u32| (a + SPAN - b) % SPAN < SPAN / 2;
        if RESYNC.swap(false, Ordering::Relaxed) {
            next = (shown + 1) % SPAN;
        } else if at_or_after(shown, next) {
            LATE_ROWS.fetch_add((shown + SPAN - next) % SPAN + 1, Ordering::Relaxed);
            next = (shown + 1) % SPAN;
        }
        let last = (shown + FILL_AHEAD) % SPAN;
        while at_or_after(last, next) {
            let t = cortex_m::peripheral::DWT::cycle_count();
            draw((next % PIXEL_ROWS as u32) as usize);
            ROW_CYCLES_MAX.fetch_max(
                cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t),
                Ordering::Relaxed,
            );
            next = (next + 1) % SPAN;
        }
        NEXT_FILL.store(next, Ordering::Relaxed);
        BUSY_CYCLES.fetch_add(
            cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t0),
            Ordering::Relaxed,
        );
    }
}

/// Sets up the HSTX block (expander, serialiser, pins).
fn configure_hstx() {
    let hstx = pac::HSTX_CTRL;
    if RGB565 {
        // fruitjam-emu: RGB565 (red 15:11 on lane 2, green 10:5 on lane 1, blue 4:0 on lane 0), two pixels per
        // FIFO word.
        hstx.expand_tmds().write(|w| {
            w.set_l2_nbits(4);
            w.set_l2_rot(8);
            w.set_l1_nbits(5);
            w.set_l1_rot(3);
            w.set_l0_nbits(4);
            w.set_l0_rot(29);
        });
        hstx.expand_shift().write(|w| {
            w.set_enc_n_shifts(2);
            w.set_enc_shift(16);
            w.set_raw_n_shifts(1);
            w.set_raw_shift(0);
        });
    } else {
        // RGB332, as pico-examples `hstx/dvi_out_hstx_encoder` (RP2350 datasheet §12.11, EXPAND_TMDS). Each lane's
        // TMDS encoder takes `nbits + 1` bits from bit 7 down of the data word rotated right by `rot`:
        // - lane 2 (red, bits 7:5): 3 bits, no rotation;
        // - lane 1 (green, bits 4:2): 3 bits, rotate right 29 (= left 3) brings 4:2 to 7:5;
        // - lane 0 (blue, bits 1:0): 2 bits, rotate right 26 (= left 6) brings 1:0 to 7:6.
        // Bits below the taken ones are zero-filled, so full scale is 0xE0/0xC0 on a lane (close enough).
        hstx.expand_tmds().write(|w| {
            w.set_l2_nbits(2);
            w.set_l2_rot(0);
            w.set_l1_nbits(2);
            w.set_l1_rot(29);
            w.set_l0_nbits(1);
            w.set_l0_rot(26);
        });
        // Four pixels per FIFO word: 4 shifts of 8 bits, byte 0 (the leftmost pixel) first. A control word (RAW) is
        // one whole word.
        hstx.expand_shift().write(|w| {
            w.set_enc_n_shifts(4);
            w.set_enc_shift(8);
            w.set_raw_n_shifts(1);
            w.set_raw_shift(0);
        });
    }
    // 5 HSTX clocks per pixel, 2 bits per clock (the 10-bit TMDS symbol, DDR).
    hstx.csr().write(|w| w.set_en(false));
    hstx.csr().write(|w| {
        w.set_expand_en(true);
        w.set_clkdiv(5);
        w.set_n_shifts(5);
        w.set_shift(2);
        w.set_en(true);
    });
    // Fruit Jam pins (HARDWARE.md): HSTX bit n is GPIO 12 + n; each pair is (−, +): CK 12/13, D0 14/15,
    // D1 16/17, D2 18/19. The − pin carries the inverted signal.
    hstx.bit(0).write(|w| {
        w.set_clk(true);
        w.set_inv(true);
    });
    hstx.bit(1).write(|w| w.set_clk(true));
    for lane in 0..3u8 {
        let bit = 2 + 2 * usize::from(lane);
        // Even bits in the first half of each HSTX clock, odd bits in the second.
        hstx.bit(bit).write(|w| {
            w.set_sel_p(lane * 10);
            w.set_sel_n(lane * 10 + 1);
            w.set_inv(true);
        });
        hstx.bit(bit + 1).write(|w| {
            w.set_sel_p(lane * 10);
            w.set_sel_n(lane * 10 + 1);
        });
    }
    for gpio in 12..=19 {
        pac::PADS_BANK0.gpio(gpio).modify(|w| {
            w.set_iso(false);
            w.set_od(false);
            w.set_ie(false);
            w.set_drive(pac::pads::vals::Drive::_8M_A);
            w.set_slewfast(true);
        });
        // Function 0 = HSTX on GPIO 12–19.
        pac::IO_BANK0.gpio(gpio).ctrl().write(|w| w.set_funcsel(0));
    }
}

/// Starts the display: stops any scan-out a previous firmware left running, sets up the HSTX clock, the blocks, the
/// table, the HSTX and the DMA, and starts sending (the screen blank until drawn). Call on core 0 (the interrupt runs
/// on the core that enables it), after `embassy_rp::init(clock::config())` and after the DWT cycle counter is on.
/// The caller binds DMA_IRQ_1 to `ScanOut`. Returns false (and does nothing) if the display clocks aren't running
/// (`clock::DISPLAY_CLOCKS`).
pub fn start(_data: embassy_rp::Peri<'static, DMA_CH2>, _ctrl: embassy_rp::Peri<'static, DMA_CH3>) -> bool {
    stop();
    if !crate::clock::display_clocks_running() {
        return false;
    }
    crate::clock::start_hstx_clock();
    build_table();
    configure_hstx();
    start_dma();
    RUNNING.store(true, Ordering::Relaxed);
    true
}

/// Stops any scan-out (ours, or one a previous firmware left running: a restart through the watchdog or the
/// bootloader doesn't always reset the DMA, fruitjam-emu saw a "ghost" picture): aborts both DMA channels, masks
/// their interrupt and disables the HSTX. The monitor loses the signal.
pub fn stop() {
    cortex_m::peripheral::NVIC::mask(embassy_rp::interrupt::DMA_IRQ_1);
    pac::DMA.ch(CH_CTRL).al1_ctrl().write_value(0);
    pac::DMA.ch(CH_DATA).al1_ctrl().write_value(0);
    pac::DMA
        .chan_abort()
        .write(|w| w.set_chan_abort((1 << CH_DATA) | (1 << CH_CTRL)));
    while pac::DMA.chan_abort().read().chan_abort() != 0 {}
    pac::DMA.inte(1).modify(|v| *v &= !((1 << CH_DATA) | (1 << CH_CTRL)));
    pac::DMA.ints(1).write_value((1 << CH_DATA) | (1 << CH_CTRL));
    // Only if the HSTX is out of reset: touching a peripheral held in reset is a bus fault.
    if pac::RESETS.reset_done().read().hstx() {
        pac::HSTX_CTRL.csr().write(|w| w.set_en(false));
    }
    RUNNING.store(false, Ordering::Relaxed);
}

/// Blanks the display (every active line shows the blank row, the drawing interrupt masked; the signal keeps
/// running, so the monitor stays in sync) or shows it again (rows are drawn from the next interrupt on; until then
/// they stay blank). Core 0 only.
pub fn blank(on: bool) {
    if !running() || BLANKED.swap(on, Ordering::Relaxed) == on {
        return;
    }
    if on {
        cortex_m::peripheral::NVIC::mask(embassy_rp::interrupt::DMA_IRQ_1);
        // SAFETY: the interrupt (the only other writer) is masked; C reads single words, so it sees either value.
        unsafe {
            let table = &mut (*addr_of_mut!(TABLE)).0;
            table[..V_ACTIVE].fill(addr_of!(BLANK_ROW) as u32);
        }
    } else {
        RESYNC.store(true, Ordering::Relaxed);
        embassy_rp::interrupt::DMA_IRQ_1.unpend();
        // SAFETY: the handler (`ScanOut`) only touches this module's statics, set up by `start`.
        unsafe { cortex_m::peripheral::NVIC::unmask(embassy_rp::interrupt::DMA_IRQ_1) };
    }
}

/// Sets up C (table → D's read-address trigger, one word an entry, interrupt per entry) and D's fixed registers,
/// enables the interrupt and starts C at the table.
fn start_dma() {
    let data = pac::DMA.ch(CH_DATA);
    data.write_addr().write_value(pac::HSTX_FIFO.fifo().as_ptr() as u32);
    // The count written here is reloaded each time D is triggered.
    data.trans_count().write(|w| w.set_count(LINE_WORDS as u32));
    data.al1_ctrl().write_value(data_ctrl());

    let control = pac::DMA.ch(CH_CTRL);
    control
        .write_addr()
        .write_value(data.al3_read_addr_trig().as_ptr() as u32);
    control.trans_count().write(|w| w.set_count(1));
    control.al1_ctrl().write_value(ctrl_ctrl());

    // DMA first on the bus (RP2350-E27: on the fast-peripheral arbiter these bits are swapped; set both).
    pac::BUSCTRL.bus_priority().write(|w| {
        w.set_dma_r(true);
        w.set_dma_w(true);
    });

    FRAMES.store(0, Ordering::Relaxed);
    LAST_ENTRY.store(0, Ordering::Relaxed);
    FRAME_MOD.store(0, Ordering::Relaxed);
    NEXT_FILL.store(0, Ordering::Relaxed);
    RESYNC.store(true, Ordering::Relaxed);
    BLANKED.store(false, Ordering::Relaxed);
    pac::DMA.ints(1).write_value((1 << CH_DATA) | (1 << CH_CTRL));
    pac::DMA
        .inte(1)
        .modify(|v| *v = (*v & !(1 << CH_DATA)) | (1 << CH_CTRL));
    {
        embassy_rp::interrupt::DMA_IRQ_1.unpend();
        // The highest priority on core 0: a drawn row is due within ~2 lines (63 µs), and the voice doorbell
        // (SIO_IRQ_BELL, D-16) runs for far longer, so main.rs gives that one a lower priority.
        embassy_rp::interrupt::DMA_IRQ_1.set_priority(embassy_rp::interrupt::Priority::P0);
        // SAFETY: the handler (`ScanOut`) only touches this module's statics, set up above.
        unsafe { embassy_rp::interrupt::DMA_IRQ_1.enable() };
    }
    control.al3_read_addr_trig().write_value(addr_of!(TABLE) as u32);
}

/// The display as [`crate::hal::TextDisplay`] (the functions above, for board-independent code).
pub struct Dvi;

impl crate::hal::TextDisplay for Dvi {
    const COLS: usize = synth_core::ui::text::COLS;
    const ROWS: usize = synth_core::ui::text::ROWS;

    #[inline]
    unsafe fn screen(&self) -> &'static mut TextScreen {
        // SAFETY: the caller's (the trait's contract is `screen`'s).
        unsafe { screen() }
    }

    #[inline]
    fn blank(&self, on: bool) {
        blank(on);
    }

    #[inline]
    fn blanked(&self) -> bool {
        blanked()
    }

    fn write_stats(&self, out: &mut impl core::fmt::Write) {
        let busy = u64::from(take_busy_cycles()) * 1000 / u64::from(crate::clock::SYS_CLOCK_HZ);
        let _ = write!(
            out,
            "{}, frames {}, rows drawn {}, late rows {}, worst row {} cycles, interrupt {}.{}% of core 0",
            if blanked() { "blanked" } else { "on" },
            FRAMES.load(Ordering::Relaxed),
            ROWS_DRAWN.load(Ordering::Relaxed),
            LATE_ROWS.load(Ordering::Relaxed),
            take_row_cycles_max(),
            busy / 10,
            busy % 10,
        );
    }
}

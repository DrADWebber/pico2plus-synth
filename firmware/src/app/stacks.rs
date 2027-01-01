// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stack use: core 1's high-water mark and core 0's painted stack (PLAN M8.12).

use core::ptr::addr_of_mut;

use pico2plus_synth_firmware::crash;

use crate::{CORE1_STACK, CORE1_STACK_SIZE};

/// Bytes of core 1's stack ever used (to 64 bytes): it starts zeroed and grows down from the top, so the lowest
/// non-zero byte marks the deepest point.
pub(crate) fn core1_stack_used() -> usize {
    let base = addr_of_mut!(CORE1_STACK) as *const u8;
    let mut i = 0;
    // SAFETY: volatile byte reads inside the CORE1_STACK static (i < its size) while core 1 uses it. The values race
    // with core 1's writes, which only makes the figure approximate; nothing is written and no reference is made.
    while i < CORE1_STACK_SIZE && unsafe { core::ptr::read_volatile(base.add(i)) } == 0 {
        i += 64;
    }
    CORE1_STACK_SIZE - i
}

unsafe extern "C" {
    /// cortex-m-rt: the end of the statics in RAM, and the top of core 0's stack. (Not `__sheap`: in this layout it
    /// is a flash address, and painting from there crashed the board.)
    static __euninit: u8;
    static _stack_start: u8;
}

/// The pattern the free RAM below core 0's stack is filled with at start-up.
const STACK_PAINT: u32 = 0xA5A5_A5A5;

/// Core 0, first thing in `main`: fill the free RAM between the statics and (well below) the current stack pointer.
#[inline(never)]
pub(crate) fn paint_core0_stack() {
    paint_core0_stack_below(1024);
}

/// Fills the RAM between the statics and `margin` bytes below the stack pointer with [`STACK_PAINT`]: at start-up,
/// and for `stack reset` (the peak measured again from here; what interrupts left down there is over by then).
#[inline(never)]
pub(crate) fn paint_core0_stack_below(margin: usize) {
    // SAFETY: the words written lie between the end of the statics (`__euninit`) and `margin` bytes below the current
    // stack pointer: memory no live frame uses (no heap; the stack grows down from `_stack_start`; an interrupt that
    // runs meanwhile pushes below the stack pointer and is finished with it before the painting goes on).
    unsafe {
        let mut p = (&raw const __euninit as usize).next_multiple_of(4) as *mut u32;
        let sp = cortex_m::register::msp::read() as usize - margin;
        while (p as usize) < sp {
            core::ptr::write_volatile(p, STACK_PAINT);
            p = p.add(1);
        }
    }
}

/// Core 0: the deepest its stack has gone (bytes), from the paint, and the room it has.
pub(crate) fn core0_stack() -> (usize, usize) {
    let (low, top) = (&raw const __euninit as usize, &raw const _stack_start as usize);
    let mut p = low.next_multiple_of(4);
    // SAFETY: reads of RAM between the statics and the stack top (word-aligned, in range).
    while p < top && unsafe { core::ptr::read_volatile(p as *const u32) } == STACK_PAINT {
        p += 4;
    }
    // The room: down to the stack limit (`crash::GUARD` above the statics).
    (top - p, top - crash::core0_stack_limit().max(low))
}

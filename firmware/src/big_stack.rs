// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A second stack for core 0's thread mode, in the PSRAM (PLAN M6.3, M8.26): code with big frames (a multi's
//! (de)serialising, the composer, the SD card's file system) runs on it, so core 0's own stack in SRAM keeps room.
//!
//! While [`on_big_stack`] runs, thread mode uses the process stack pointer (PSP) on [`BIG_STACK`]; interrupts still
//! run on the main stack in SRAM (only their exception frame goes to the PSRAM), just below the caller's frame.
//! Core 0's thread mode only, with the PSRAM up ([`crate::psram::ready`]); without it, or when already on the big
//! stack, `f` runs where it is. Never for anything that writes flash (the PSRAM stops meanwhile).

use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, Ordering};

const BIG_STACK_WORDS: usize = 3072;

/// The stack (24 KB): `Multi::from_bytes` alone takes ~15.5 KB, more than core 0's whole stack (PLAN M6.3).
#[unsafe(link_section = ".psram_bss")]
static mut BIG_STACK: MaybeUninit<[u64; BIG_STACK_WORDS]> = MaybeUninit::uninit();

/// Set while thread mode runs on [`BIG_STACK`].
static ON_BIG_STACK: AtomicBool = AtomicBool::new(false);

/// Runs `f` on [`BIG_STACK`] (see the module header): core 0's thread mode only; `f` must not write flash.
#[inline(never)]
pub fn on_big_stack(f: &mut dyn FnMut()) {
    if ON_BIG_STACK.load(Ordering::Relaxed) || !crate::psram::ready() {
        f();
        return;
    }
    extern "C" fn tramp(f: *mut &mut dyn FnMut()) {
        // SAFETY: `on_big_stack` passes a pointer to its live `&mut dyn FnMut()`.
        unsafe { (*f)() }
    }
    ON_BIG_STACK.store(true, Ordering::Relaxed);
    let mut f = f;
    let bottom = addr_of_mut!(BIG_STACK) as usize;
    let top = bottom + core::mem::size_of::<[u64; BIG_STACK_WORDS]>();
    // SAFETY: the stack is ours alone (core 0's thread mode, one caller at a time: `ON_BIG_STACK`) and 8-byte aligned.
    // Thread mode switches to the PSP (CONTROL.SPSEL, only that bit changed, with an ISB) at the stack's top with
    // PSPLIM at its bottom, and back to the MSP after `f`; the MSP is not touched (interrupts keep using it, below
    // the caller's frame). The old PSPLIM lives in a callee-saved register across the call and is put back.
    unsafe {
        core::arch::asm!(
            "mrs r5, psplim",
            "mov.w r8, #0",
            "msr psplim, r8",
            "msr psp, r2",
            "msr psplim, r3",
            "mrs r8, control",
            "orr r8, r8, #2",
            "msr control, r8",
            "isb",
            "blx r1",
            "mrs r8, control",
            "bic r8, r8, #2",
            "msr control, r8",
            "isb",
            "msr psplim, r5",
            inout("r0") &raw mut f => _,
            inout("r1") tramp as *const () as usize => _,
            inout("r2") top => _,
            inout("r3") bottom => _,
            out("r5") _,
            out("r8") _,
            out("r12") _,
            out("lr") _,
            out("d0") _, out("d1") _, out("d2") _, out("d3") _,
            out("d4") _, out("d5") _, out("d6") _, out("d7") _,
        );
    }
    ON_BIG_STACK.store(false, Ordering::Relaxed);
}

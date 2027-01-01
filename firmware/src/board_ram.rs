// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Board-only statics sharing one SRAM region (PLAN M10.6's memory item, SPEC §3.6, `memory.x` "Board-only
//! statics"): only one board ever runs, so the statics only the Fruit Jam uses, those only a Pico uses and those
//! only the unknown board's USB console uses are linked at the same addresses (one `OVERLAY` of three members,
//! `.board_fj`, `.board_pico`, `.board_none`). That is what lets the one image for every board (`auto`) leave core 0
//! as much stack as the Fruit Jam's own image.
//!
//! **The rules, and how they hold:**
//!
//! - **Nothing initialises a member at start-up.** The members are NOBITS (only `.bss` input sections, all-zero
//!   initial values) placed outside cortex-m-rt's `.data` copy and `.bss` zeroing (`dev/check-board-ram.sh` checks
//!   both in the ELF). The board that runs zeroes its own member once, in its `claim`, before anything in it is used:
//!   all-zero bytes are exactly the value those statics would have had from `.bss` (the ones that need another
//!   value are `MaybeUninit`, written by their driver before use).
//! - **Only the claimed board's member is ever touched.** Every static in a member is reached only by code that
//!   holds that member's token ([`FruitJamRam`], [`PicoRam`], [`NoBoardRam`]): the tasks whose pools are there take
//!   the token as an argument (checked in the source by `dev/check-board-ram.sh`), and the drivers' statics are
//!   private to functions that take it or to structs built with it. A token is made only by its `claim`
//!   ([`FruitJamRam::claim`] etc., from the board's `Board::new`), after it has zeroed the member, and only one
//!   claim ever succeeds (an atomic), so the other boards' tokens never exist on this start.
//! - **Nothing of either board before detection.** The claim is made by the board module's `Board::new` (or the
//!   unknown board's start in `auto.rs`), which runs after the probes (`probe.rs` uses none of these statics).
//! - **DMA buffers stay in SRAM.** The region is in `RAM` (0x2000_0000..0x2008_0000), checked by
//!   `dev/check-board-ram.sh`. Task pools hold atomics, which need SRAM too (never the PSRAM: `memory.x`).
//! - **Core 1 never touches them.** Only core 0's tasks and drivers are in the members (core 1's audio task and its
//!   statics are not).
//!
//! In a per-board image the other boards' members are empty, and the board's own statics simply moved from `.bss`
//! into its member (the same bytes).

use core::ptr::{addr_of_mut, write_bytes};
use core::sync::atomic::{AtomicU8, Ordering};

/// Nobody has claimed the region yet.
const FREE: u8 = 0;
/// A claim is zeroing its member.
const BUSY: u8 = 1;
const FRUIT_JAM: u8 = 2;
const PICO: u8 = 3;
const NO_BOARD: u8 = 4;

/// Whose member the region holds: `FREE`, `BUSY` (being zeroed), or the board's.
static CLAIMED: AtomicU8 = AtomicU8::new(FREE);

unsafe extern "C" {
    static mut __board_fj_start: u8;
    static mut __board_fj_end: u8;
    static mut __board_pico_start: u8;
    static mut __board_pico_end: u8;
    static mut __board_none_start: u8;
    static mut __board_none_end: u8;
}

/// Which board's statics the region holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Member {
    FruitJam,
    Pico,
    /// The `auto` image's unknown board (only USB runs).
    NoBoard,
}

/// Zeroes `member` and makes its token available, once per start: `false` (nothing written) if any member was
/// claimed before.
fn claim(member: Member) -> bool {
    if CLAIMED
        .compare_exchange(FREE, BUSY, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    // SAFETY: the linker's symbols bound this member (memory.x); nothing uses it yet, because its token doesn't
    // exist until `CLAIMED` says so below, and no other member can be claimed any more.
    unsafe {
        let (start, end, id) = match member {
            Member::FruitJam => (addr_of_mut!(__board_fj_start), addr_of_mut!(__board_fj_end), FRUIT_JAM),
            Member::Pico => (addr_of_mut!(__board_pico_start), addr_of_mut!(__board_pico_end), PICO),
            Member::NoBoard => (
                addr_of_mut!(__board_none_start),
                addr_of_mut!(__board_none_end),
                NO_BOARD,
            ),
        };
        let len = (end as usize).saturating_sub(start as usize);
        write_bytes(start, 0, len);
        CLAIMED.store(id, Ordering::Release);
    }
    true
}

/// The member claimed on this start, if any.
pub fn claimed() -> Option<Member> {
    match CLAIMED.load(Ordering::Acquire) {
        FRUIT_JAM => Some(Member::FruitJam),
        PICO => Some(Member::Pico),
        NO_BOARD => Some(Member::NoBoard),
        _ => None,
    }
}

/// Proof that the Fruit Jam's member is claimed and zeroed: what the Fruit Jam-only tasks and drivers take.
#[derive(Clone, Copy)]
pub struct FruitJamRam(());

/// Proof that the Pico's member is claimed and zeroed.
#[derive(Clone, Copy)]
pub struct PicoRam(());

/// Proof that the unknown board's member is claimed and zeroed.
#[derive(Clone, Copy)]
pub struct NoBoardRam(());

/// The typed claims: each zeroes its member and gives its token. Called by the board's `Board::new`, which takes the
/// chip's `Peripherals` (a singleton: `embassy_rp::init` runs once), so once per start; a second claim of any member
/// is a bug and panics rather than clear statics a running board uses.
macro_rules! claim_fn {
    ($token:ident, $member:expr) => {
        impl $token {
            /// Claims the region for this board (zeroing its member): once per start, from `Board::new`.
            pub fn claim(_chip: &embassy_rp::Peripherals) -> $token {
                if !claim($member) {
                    panic!("board_ram: claimed twice");
                }
                $token(())
            }
        }
    };
}
claim_fn!(FruitJamRam, Member::FruitJam);
claim_fn!(PicoRam, Member::Pico);
claim_fn!(NoBoardRam, Member::NoBoard);

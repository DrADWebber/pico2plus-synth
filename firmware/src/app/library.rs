// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Patches (SPEC §9.3, §10, PLAN M6.3): the patch loader's slots, factory and library patches, multis and saving to
//! flash.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_time::Timer;
use heapless::spsc::{Consumer, Queue};
use pico2plus_synth_firmware::big_stack::on_big_stack;
use pico2plus_synth_firmware::flash_store;
use synth_core::NUM_PARTS;
use synth_core::event::{Event, EventKind, PatchRef};
use synth_core::multi::Multi;
use synth_core::params::ids;
use synth_core::patch::Patch;
use synth_core::storage::library::{FACTORY_BANK, Library, LibraryError, factory_count, factory_patch_into};
use synth_core::synth::Synth;

use crate::audio::{EVENTS_TX, send_event, snapshot};
use crate::console::Out;
use crate::sf2_player::{SF_GEN_PENDING, SF_GEN_PROG};
use crate::{FACTORY, wavetables};

/// Patch loading (SPEC §3.4): core 1 asks for a program (part, program) through `PROGRAM_REQUESTS`; core 0 decodes
/// the patch from flash into a free `PATCH_SLOTS` entry (`free_slot`), sets its `SLOT_FULL` and queues `LoadPatch`
/// with the part and the slot; core 1 copies the patch and clears the flag. So core 1 never decodes patches from
/// flash, and a slot is only written while its flag is clear (core 0) or read while it is set (core 1).
/// The slots are only a hand-over (core 1 takes a patch in the block after it was queued), so two are enough: they
/// were one per part until PLAN M8.26 round 3 (8 × 788 B; two save 4.7 KB of SRAM for core 0's stack). They stay in
/// SRAM (core 1 reads them, SPEC §3.6).
pub(crate) static mut PROGRAM_REQUESTS: Queue<(u8, u8), 8> = Queue::new();
const PATCH_SLOT_COUNT: usize = 2;
pub(crate) static mut PATCH_SLOTS: [Patch; PATCH_SLOT_COUNT] = [const { Patch::new() }; PATCH_SLOT_COUNT];
pub(crate) static SLOT_FULL: [AtomicBool; PATCH_SLOT_COUNT] = [const { AtomicBool::new(false) }; PATCH_SLOT_COUNT];

/// Core 0: a patch slot core 1 isn't reading (waits until it has taken one). The caller fills it and sets its flag
/// with no `.await` in between, so no other core 0 task can pick the same slot.
async fn free_slot() -> usize {
    loop {
        if let Some(i) = SLOT_FULL.iter().position(|f| !f.load(Ordering::Acquire)) {
            return i;
        }
        Timer::after_millis(1).await;
    }
}
pub(crate) static REQUESTS_DROPPED: AtomicU32 = AtomicU32::new(0);

/// Core 0: carries out core 1's program requests (factory bank for now; the library comes with M6.3).
async fn patch_loader(requests: &mut Consumer<'static, (u8, u8)>) -> ! {
    loop {
        let Some((part, program)) = requests.dequeue() else {
            Timer::after_millis(2).await;
            continue;
        };
        if usize::from(part) >= NUM_PARTS {
            continue;
        }
        let i = free_slot().await;
        let Some(full) = SLOT_FULL.get(i) else {
            continue;
        };
        // SAFETY: the flag is clear, so core 1 isn't reading this slot (see PATCH_SLOTS). Decoded in place (a
        // patch built on the stack and copied took ~3.4 KB of core 0's, PLAN M8.12); a patch that isn't there
        // leaves the slot unused (the flag stays clear).
        let Some(slot) = (unsafe { (*addr_of_mut!(PATCH_SLOTS)).get_mut(i) }) else {
            continue;
        };
        if !factory_patch_into(FACTORY, usize::from(program), slot) {
            continue;
        }
        full.store(true, Ordering::Release);
        let ev = Event::now(EventKind::LoadPatch {
            part,
            patch: PatchRef(i as u8),
        });
        if !send_event(ev) {
            full.store(false, Ordering::Release);
        }
    }
}

/// Core 0: an event for core 1, now.
pub(crate) fn send(kind: EventKind) {
    send_event(Event::now(kind));
}

/// Core 0: factory patch `index` into part `part`'s slot, then `LoadPatch` (SPEC §3.4); through a font its GM
/// program is the patch's (`factory_program`).
pub(crate) async fn load_patch(part: u8, index: u8) {
    load_patch_as(part, index, synth_core::midi::smf::factory_program(index)).await;
}

/// Part `part`'s program through a font from its next bar (`play_gen_sf2` applies it at the bar it was loaded for).
pub(crate) fn set_font_program(part: u8, program: u8) {
    if let Some(p) = SF_GEN_PROG.get(usize::from(part)) {
        p.store(program, Ordering::Relaxed);
        SF_GEN_PENDING.fetch_or(1 << (part & 7), Ordering::Release);
    }
}

/// [`load_patch`] with the GM program the part plays through a font (the generator's: `Composer::program`, the
/// style's lists, SPEC §13.15.1).
pub(crate) async fn load_patch_as(part: u8, index: u8, program: u8) {
    if usize::from(part) >= NUM_PARTS || usize::from(index) >= factory_count(FACTORY) {
        return;
    }
    let i = free_slot().await;
    let Some(full) = SLOT_FULL.get(i) else {
        return;
    };
    // SAFETY: the flag is clear, so core 1 isn't reading this slot (see PATCH_SLOTS). Decoded in place (a patch
    // built on the stack and copied took ~3.4 KB of core 0's, PLAN M8.12); the factory image is checked on the PC
    // (`make-assets`), and a patch that didn't decode leaves the slot unused (the flag stays clear).
    let Some(slot) = (unsafe { (*addr_of_mut!(PATCH_SLOTS)).get_mut(i) }) else {
        return;
    };
    if !factory_patch_into(FACTORY, usize::from(index), slot) {
        return;
    }
    set_font_program(part, program);
    full.store(true, Ordering::Release);
    send(EventKind::LoadPatch {
        part,
        patch: PatchRef(i as u8),
    });
}

// ── The patch library in flash (PLAN M6.3, SPEC §9.3, §10: `patch`, `save`, `multi load|save|list`) ──────────

/// The library (its 4 KB sector buffer) and the multi and patch being saved or loaded: core 0's, in the PSRAM
/// (only with it up). `LIBRARY` is written by `library()` on first use.
#[unsafe(link_section = ".psram_bss")]
static mut LIBRARY: MaybeUninit<Library> = MaybeUninit::uninit();
static LIBRARY_SET: AtomicBool = AtomicBool::new(false);
#[unsafe(link_section = ".psram_bss")]
static mut MULTI_BUF: MaybeUninit<Multi> = MaybeUninit::uninit();
#[unsafe(link_section = ".psram_bss")]
static mut PATCH_BUF: MaybeUninit<Patch> = MaybeUninit::uninit();
/// A serialised patch or multi on its way to flash.
#[unsafe(link_section = ".psram_bss")]
static mut WIRE: [u8; WIRE_LEN] = [0; WIRE_LEN];
const WIRE_LEN: usize = 2048;

/// A multi was restored from flash at power-up (PAT-8): the audio task keeps it instead of its default patch.
pub(crate) static RESTORED: AtomicBool = AtomicBool::new(false);
/// Which multi was restored at power-up (0xFF: none), for `multi list`.
static RESTORED_SLOT: AtomicU8 = AtomicU8::new(0xFF);

/// Core 0's thread mode only (the console task and start-up), with the PSRAM up.
pub(crate) fn library() -> Option<&'static mut Library> {
    if !pico2plus_synth_firmware::psram::ready() {
        return None;
    }
    // SAFETY: core 0's thread mode only, one caller at a time (the console task runs one command at a time; start-up
    // before it); the PSRAM is up. Written in place on first use.
    unsafe {
        let lib = addr_of_mut!(LIBRARY).cast::<Library>();
        if !LIBRARY_SET.swap(true, Ordering::Relaxed) {
            lib.write(Library::new(FACTORY));
        }
        Some(&mut *lib)
    }
}

/// The multi and patch buffers in the PSRAM (all-zero bytes are valid values: u8 and f32 arrays).
///
/// # Safety
/// Core 0's thread mode, the PSRAM up, no other reference to them alive.
unsafe fn library_buffers() -> (&'static mut Multi, &'static mut Patch) {
    // SAFETY: the caller's; zeroed by `psram::init`, a valid value of either type.
    unsafe {
        (
            &mut *addr_of_mut!(MULTI_BUF).cast::<Multi>(),
            &mut *addr_of_mut!(PATCH_BUF).cast::<Patch>(),
        )
    }
}

/// What a library error means, for the console.
fn library_error(e: LibraryError) -> &'static str {
    match e {
        LibraryError::BadAddress => "bad bank or slot (bank 4 is the read-only factory bank)",
        LibraryError::Empty => "nothing stored there",
        LibraryError::Corrupt => "stored data is corrupt",
        LibraryError::Store(_) => "flash write failed",
    }
}

/// Core 0: whether the event queue has room.
fn event_room() -> bool {
    EVENTS_TX.lock(|p| p.borrow().as_ref().is_some_and(|p| p.ready()))
}

/// Core 0: an event for core 1, waiting for room in the queue.
async fn send_waiting(kind: EventKind) {
    for _ in 0..500 {
        if event_room() {
            send(kind);
            return;
        }
        Timer::after_millis(1).await;
    }
}

/// Core 0: user or factory patch `bank`/`program` into part `part` (its slot, then `LoadPatch`), with the part's
/// bank and program set to it.
async fn load_library_patch(part: u8, bank: u16, program: u8) -> Result<(), LibraryError> {
    if usize::from(part) >= NUM_PARTS {
        return Err(LibraryError::BadAddress);
    }
    let Some(lib) = library() else {
        return Err(LibraryError::BadAddress);
    };
    let i = free_slot().await;
    let Some(full) = SLOT_FULL.get(i) else {
        return Err(LibraryError::BadAddress);
    };
    // SAFETY: the flag is clear, so core 1 isn't reading this slot (see PATCH_SLOTS).
    let Some(slot) = (unsafe { (*addr_of_mut!(PATCH_SLOTS)).get_mut(i) }) else {
        return Err(LibraryError::BadAddress);
    };
    if bank == FACTORY_BANK {
        if !factory_patch_into(FACTORY, usize::from(program), slot) {
            return Err(LibraryError::Empty);
        }
    } else {
        let mut r = Ok(());
        on_big_stack(&mut || r = patch_from_flash(lib, bank, program, slot));
        r?;
    }
    full.store(true, Ordering::Release);
    send(EventKind::LoadPatch {
        part,
        patch: PatchRef(i as u8),
    });
    send_waiting(EventKind::SetParam {
        part,
        id: ids::PART_BANK,
        value: f32::from(bank),
    })
    .await;
    send_waiting(EventKind::SetParam {
        part,
        id: ids::PART_PROGRAM,
        value: f32::from(program),
    })
    .await;
    Ok(())
}

/// A user patch from flash into `slot` (not inlined: the patch and its 1 KB buffer stay out of async frames).
#[inline(never)]
fn patch_from_flash(lib: &Library, bank: u16, program: u8, slot: &mut Patch) -> Result<(), LibraryError> {
    *slot = lib.load_patch(&flash_store::QspiFlash::reader(), bank, program)?;
    Ok(())
}

/// A multi from flash (`factory`: the factory image's) into `out`.
#[inline(never)]
fn multi_from_flash(lib: &Library, slot: usize, factory: bool, out: &mut Multi) -> Result<(), LibraryError> {
    *out = if factory {
        lib.load_factory_multi(slot)?
    } else {
        lib.load_multi(&flash_store::QspiFlash::reader(), slot)?
    };
    Ok(())
}

/// Events [`apply_multi_live`] sends before it waits a millisecond (a block and a half) for core 1 to take them.
/// Core 1 handles every queued event at the start of its next block, and each `SetParam` reads its parameter's
/// entry from flash (`scope_index`, `def`: `.rodata`); a multi is ~460 of them (26 part settings × 16 parts, the
/// effects and master), which sent as fast as the 128-event queue takes them came in bursts of ~127 per block and
/// made the generator's blocks late (PLAN M8.26: `multi load` gave underruns, `multi save` didn't).
const MULTI_BATCH: u32 = 8;

/// Core 0: an event of a multi being applied (or of the generator's engine setup), with a pause after every
/// [`MULTI_BATCH`].
pub(crate) async fn send_paced(kind: EventKind, sent: &mut u32) {
    send_waiting(kind).await;
    *sent += 1;
    if (*sent).is_multiple_of(MULTI_BATCH) {
        Timer::after_millis(1).await;
    }
}

/// Core 0: `m` into the synth while it plays: its part, FX and master settings as events, then each part's patch
/// from the bank and program it names. Paced ([`MULTI_BATCH`], one patch load per millisecond: each makes core 1 work
/// out the wavetables wanted, code in flash) so that core 1 never gets more than a block can take beside the music.
async fn apply_multi_live(m: &Multi) {
    use synth_core::params::{PARAMS, Scope};
    let mut sent = 0;
    for d in PARAMS.iter() {
        match d.scope {
            Scope::Part => {
                for (part, settings) in m.parts.iter().enumerate() {
                    send_paced(
                        EventKind::SetParam {
                            part: part as u8,
                            id: d.id,
                            value: settings.get(d.id),
                        },
                        &mut sent,
                    )
                    .await;
                }
            }
            Scope::Fx | Scope::Master => {
                send_paced(
                    EventKind::SetParam {
                        part: 0,
                        id: d.id,
                        value: m.get(d.id),
                    },
                    &mut sent,
                )
                .await;
            }
            Scope::Patch => {}
        }
    }
    for (part, settings) in m.parts.iter().enumerate() {
        let (bank, program) = (
            settings.get(ids::PART_BANK) as u16,
            settings.get(ids::PART_PROGRAM) as u8,
        );
        let _ = load_library_patch(part as u8, bank, program).await;
        Timer::after_millis(1).await;
    }
}

/// `patch`, `save` and `multi` (SPEC §10) on the board: the library in flash. Saving holds core 1 in its
/// flash-safe loop for the save (`flash_store::session`).
pub(crate) async fn library_command(text: &str) {
    use synth_core::console::{Command, ConsoleError};
    let Some(lib) = library() else {
        let _ = write!(Out, "err no PSRAM: no patch library\r\n");
        return;
    };
    if text.split_whitespace().eq(["multi", "list"]) {
        on_big_stack(&mut || list_multis(lib));
        return;
    }
    let cmd = match synth_core::console::parse(text) {
        Ok(c) => c,
        Err(ConsoleError::Usage(u)) => {
            let _ = write!(Out, "err {u} (multi list)\r\n");
            return;
        }
        Err(e) => {
            let _ = write!(Out, "err {e:?}\r\n");
            return;
        }
    };
    // SAFETY: the console task's thread mode, one command at a time; the PSRAM is up (`library()`).
    let (multi, patch) = unsafe { library_buffers() };
    let reply = match cmd {
        Command::Patch { part, bank, slot } => load_library_patch(part, bank, slot).await.map(|_| ()),
        Command::Save { part, bank, slot } => {
            // SAFETY: plain data (no padding, every byte pattern valid), only viewed as bytes for the copy.
            let bytes = unsafe {
                core::slice::from_raw_parts_mut((patch as *mut Patch).cast::<u8>(), core::mem::size_of::<Patch>())
            };
            if !snapshot(Some(part), bytes).await {
                let _ = write!(Out, "err core 1 didn't answer\r\n");
                return;
            }
            // SAFETY: core 0's thread mode, one command at a time: nothing else uses WIRE.
            let wire = unsafe { &mut *addr_of_mut!(WIRE) };
            let mut n = Err(());
            on_big_stack(&mut || n = patch.to_bytes(wire).map_err(|_| ()));
            match n {
                Ok(n) => save(|f| lib.save_patch_bytes(f, bank, slot, &wire[..n])).await,
                Err(()) => Err(LibraryError::Corrupt),
            }
        }
        Command::MultiSave(n) => {
            // SAFETY: as above.
            let bytes = unsafe {
                core::slice::from_raw_parts_mut((multi as *mut Multi).cast::<u8>(), core::mem::size_of::<Multi>())
            };
            if !snapshot(None, bytes).await {
                let _ = write!(Out, "err core 1 didn't answer\r\n");
                return;
            }
            // SAFETY: as for a patch.
            let wire = unsafe { &mut *addr_of_mut!(WIRE) };
            let mut len = Err(());
            on_big_stack(&mut || len = multi.to_bytes(wire).map_err(|_| ()));
            match len {
                Ok(len) => {
                    save(|f| {
                        lib.save_multi_bytes(f, usize::from(n), &wire[..len])?;
                        lib.set_last_multi(f, usize::from(n)).map(|_| ())
                    })
                    .await
                }
                Err(()) => Err(LibraryError::Corrupt),
            }
        }
        // In a flash session like a save (core 1 held); the library refuses an empty slot, and clears the power-up
        // record when it deletes the power-up multi (owner).
        Command::MultiDelete(n) => {
            let mut cleared = false;
            let r = save(|f| lib.delete_multi(f, usize::from(n)).map(|c| cleared = c)).await;
            if r.is_ok() && cleared {
                let _ = write!(Out, "multi {n} deleted; nothing is restored at power-up now\r\n");
            }
            r
        }
        Command::MultiLoad(n) | Command::FactoryMultiLoad(n) => {
            let factory = matches!(cmd, Command::FactoryMultiLoad(_));
            let mut r = Ok(());
            on_big_stack(&mut || r = multi_from_flash(lib, usize::from(n), factory, multi));
            match r {
                Ok(()) => {
                    apply_multi_live(multi).await;
                    if factory {
                        Ok(())
                    } else {
                        save(|f| lib.set_last_multi(f, usize::from(n)).map(|_| ())).await
                    }
                }
                Err(e) => Err(e),
            }
        }
        _ => {
            let _ = write!(
                Out,
                "err patch|save <part> <bank> <slot>, multi load [f]<n>|save <n>|delete <n>|list\r\n"
            );
            return;
        }
    };
    match reply {
        Ok(()) => {
            let _ = write!(
                Out,
                "ok ({} ms with core 1 held)\r\n",
                flash_store::LAST_US.load(Ordering::Relaxed) / 1000
            );
        }
        Err(e) => {
            let _ = write!(Out, "err {}\r\n", library_error(e));
        }
    }
}

/// Runs a library write in a flash session (core 1 in its flash-safe loop).
pub(crate) async fn save(
    f: impl FnOnce(&mut flash_store::QspiFlash) -> Result<(), LibraryError>,
) -> Result<(), LibraryError> {
    match flash_store::session(f).await {
        Ok(r) => r,
        Err(busy) => {
            let _ = write!(Out, "flash: not written ({busy:?})\r\n");
            Err(LibraryError::Store(synth_core::storage::slots::StoreError::Flash(
                synth_core::storage::slots::FlashError::Failed,
            )))
        }
    }
}

/// `multi list`: the multis stored, the one restored at power-up, and the flash's counters.
#[inline(never)]
fn list_multis(lib: &Library) {
    let flash = flash_store::QspiFlash::reader();
    let _ = write!(Out, "multis:");
    for n in 0..synth_core::storage::library::MULTI_SLOTS {
        if let Ok(m) = lib.load_multi(&flash, n) {
            let name = core::str::from_utf8(&m.name).unwrap_or("?").trim_end_matches('\0');
            let _ = write!(Out, " {n}:\"{name}\"");
        }
    }
    let _ = write!(
        Out,
        "; last {:?} (restored at power-up: {}); saves {} (failed {}), last {} ms, longest {} ms; erases {}, pages {}, longest op {} us; core 1 held {} buffers, {} late\r\n",
        lib.last_multi(&flash),
        match RESTORED_SLOT.load(Ordering::Relaxed) {
            0xFF => -1,
            n => i32::from(n),
        },
        flash_store::SAVES.load(Ordering::Relaxed),
        flash_store::FAILURES.load(Ordering::Relaxed),
        flash_store::LAST_US.load(Ordering::Relaxed) / 1000,
        flash_store::MAX_US.load(Ordering::Relaxed) / 1000,
        flash_store::ERASES.load(Ordering::Relaxed),
        flash_store::PAGES.load(Ordering::Relaxed),
        flash_store::OP_MAX_US.load(Ordering::Relaxed),
        flash_store::HOLD_BUFFERS.load(Ordering::Relaxed),
        flash_store::HOLD_LATE.load(Ordering::Relaxed),
    );
}

/// Start-up, before core 1 runs (PAT-8): the multi used last, with its parts' patches, straight into the synth.
pub(crate) fn restore_last_multi(synth: &mut Synth) -> Option<usize> {
    let lib = library()?;
    let flash = flash_store::QspiFlash::reader();
    let n = lib.last_multi(&flash)?;
    // The tables come from flash a block at a time on core 1, not generated here.
    synth.set_wavetable_source(wavetables());
    let mut r = Err(LibraryError::Empty);
    on_big_stack(&mut || r = synth_core::storage::library::load_multi_into(synth, lib, &flash, n));
    r.ok()?;
    RESTORED.store(true, Ordering::Release);
    RESTORED_SLOT.store(n as u8, Ordering::Relaxed);
    Some(n)
}

/// Whether factory patch `i` decodes (`factory_patch(..).is_some()` without its ~3.4 KB frame, PLAN M8.12).
#[inline(never)]
#[cfg(feature = "storage-sd")]
fn factory_decodes(i: usize) -> bool {
    let mut patch = Patch::new();
    factory_patch_into(FACTORY, i, &mut patch)
}

/// The next (or previous) factory patch index, wrapping.
#[cfg(feature = "storage-sd")]
pub(crate) fn step_program(p: u8, up: bool) -> u8 {
    let count = (0..128u8)
        .take_while(|&i| usize::from(i) < factory_count(FACTORY) && factory_decodes(usize::from(i)))
        .count() as u8;
    match (count, up) {
        (0, _) => 0,
        (_, true) => (p + 1) % count,
        (_, false) => (p + count - 1) % count,
    }
}

#[embassy_executor::task]
pub(crate) async fn patch_task(mut requests: Consumer<'static, (u8, u8)>) {
    patch_loader(&mut requests).await;
}

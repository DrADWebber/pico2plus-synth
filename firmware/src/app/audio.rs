// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Core 1 and the voice split (SPEC §3.2, D-16): the synth, the event queue, the audio task, the block render, the PCM
//! ring core 1 mixes, the snapshots and the wavetable hold around flash writes.

use core::cell::RefCell;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, Ordering};

use embassy_rp::interrupt::InterruptExt as _;
use embassy_rp::interrupt::typelevel::{Handler, SIO_IRQ_BELL, SWI_IRQ_0};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_time::Timer;
use heapless::spsc::{Consumer, Producer, Queue};
use pico2plus_synth_firmware::clock::SYS_CLOCK_HZ;
use pico2plus_synth_firmware::flash_store;
use pico2plus_synth_firmware::hal::AudioOut as _;
use pico2plus_synth_firmware::stats::Stats;
use synth_core::event::{Event, EventKind, PatchRef};
use synth_core::generative::compose::PART_DRUMS;
use synth_core::params::ids;
use synth_core::patch::Patch;
use synth_core::seq::clock::STEP_TICKS;
use synth_core::seq::hash::EventHash;
use synth_core::seq::{SeqEvent, SeqOut};
use synth_core::storage::library::factory_patch;
use synth_core::synth::{PartBuses, Synth, VoiceGroup};
use synth_core::{BLOCK, NUM_PARTS, SAMPLE_RATE};

use crate::console::CORE1_CRASH_TEST;
use crate::generator::{
    ENGINES_SET, GEN_BAR, GEN_CHANGES, GEN_HASH, GEN_KIT_HASH, GEN_LAST_HASH, GEN_STOPS, KIT_PENDING, KIT_STEP,
    MAILBOX_FULL, NEXT_KIT, SECTION, mailbox, show_beat,
};
use crate::library::{PATCH_SLOTS, REQUESTS_DROPPED, RESTORED, SLOT_FULL};
use crate::pcm::{BIG_HEAD, BIG_TAIL, pcm_top_up};
use crate::sf2_player::SF_GEN;
use crate::{FACTORY, board, drums, ui_screen, wavetables};

/// Blocks per DMA buffer: 4 × 32 frames = 2.7 ms per buffer, two buffers. 2 blocks (AUD-3's latency) were tried
/// and measured slightly worse (core 1 +1–4 points, an underrun at every start-up; docs/RELEASE.md AUD-3).
pub(crate) const BLOCKS: usize = 4;
const FRAMES: usize = BLOCKS * BLOCK;
/// CPU cycles one buffer may take (512,000 at 192 MHz).
pub(crate) const BUDGET: u32 = (SYS_CLOCK_HZ as f32 / SAMPLE_RATE * FRAMES as f32) as u32;
/// Polyphony for now (DECISIONS D-16).
pub(crate) const MAX_VOICES: f32 = 8.0;

pub(crate) static STATS: Stats = Stats::new();
/// Set by core 0 once the codec is set up; core 1 sends silence until then.
pub(crate) static READY: AtomicBool = AtomicBool::new(false);
/// Worst buffer since the display last read it (NeoPixel 5).
pub(crate) static SHOW_MAX: AtomicU32 = AtomicU32::new(0);

/// Core 1's state. Statics, not stack: the synth is ~330 KB. Each is borrowed exactly once (see `main`).
pub(crate) static mut SYNTH: Synth = Synth::new();
/// The event queue, core 0 → core 1. 128 rather than synth-core's `EventQueue` (256, SPEC §3.4) to make room in
/// SRAM for the display and keyboard (PLAN M8.19): core 1 empties it every block (0.67 ms), and a full
/// queue is counted (`events dropped` in `stats`).
pub(crate) static mut EVENTS: heapless::spsc::Queue<Event, 128> = heapless::spsc::Queue::new();

/// Core 0's end of the event queue. Several core-0 jobs send (MIDI in, the patch loader, the console, the
/// generator), all on core 0's executor: a thread-mode lock is enough.
pub(crate) static EVENTS_TX: Mutex<ThreadModeRawMutex, RefCell<Option<Producer<'static, Event>>>> =
    Mutex::new(RefCell::new(None));

/// Core 0: queue an event for core 1; `false` (and counted) if the queue is full.
pub(crate) fn send_event(ev: Event) -> bool {
    let ok = EVENTS_TX.lock(|p| p.borrow_mut().as_mut().is_some_and(|p| p.enqueue(ev).is_ok()));
    if !ok {
        STATS.events_dropped.fetch_add(1, Ordering::Relaxed);
    }
    ok
}

/// Whether the console prints the stats line every second (`stats on|off`; a slow reader on a full console loses
/// replies otherwise).
pub(crate) static STATS_ON: AtomicBool = AtomicBool::new(true);

/// Core 1 → core 0: MIDI real-time bytes from the sequencer (clock, start, stop, continue) for USB MIDI out.
pub(crate) static mut SEQ_MIDI: Queue<u8, 32> = Queue::new();

/// Core 0 → core 1: audio a file player renders on core 0 (a MOD, PLAN M8.4), a block at a time as packed stereo
/// i16 words (the I2S format); core 1 adds it to the synth's output. 7 blocks (1 KB, 4.7 ms): the doorbell
/// interrupt refills it every block from the PSRAM ring (`pcm_top_up`), and SRAM is nearly full (core 0's stack is
/// what is left). In SRAM: core 1 never reads the PSRAM (SPEC §3.6).
pub(crate) static mut PCM: Queue<PcmBlock, PCM_LEN> = Queue::new();
const PCM_LEN: usize = 8;
/// Blocks `PCM` holds (a heapless queue holds one fewer than its length): what is in the PSRAM ring is this much
/// further from core 1.
#[cfg(feature = "storage-sd")]
pub(crate) const PCM_DEPTH: usize = PCM_LEN - 1;
/// A block for `PCM`: the stereo audio as I2S words, then a SoundFont's reverb and chorus sends (mono each, packed
/// the same way: reverb in the high half), which only its part (`PCM_PART`) uses (SPEC §13.15.1).
pub(crate) type PcmBlock = [[u32; BLOCK]; 2];
/// A player is feeding `PCM` (so an empty ring at core 1's block means core 0 was late), and how often it was.
pub(crate) static PCM_ON: AtomicBool = AtomicBool::new(false);
pub(crate) static PCM_LATE: AtomicU32 = AtomicU32::new(0);

/// A stereo frame as one I2S word (left in the high half), and back.
pub(crate) fn pack(l: f32, r: f32) -> u32 {
    let l = (l * 32767.0) as i16 as u16;
    let r = (r * 32767.0) as i16 as u16;
    (u32::from(l) << 16) | u32::from(r)
}

pub(crate) fn unpack(w: u32) -> (f32, f32) {
    let l = f32::from((w >> 16) as u16 as i16) * (1.0 / 32767.0);
    let r = f32::from(w as u16 as i16) * (1.0 / 32767.0);
    (l, r)
}

/// Core 1 → the lights: beats so far, whether the last was a bar's first, and the playing bar's section.
pub(crate) static BEATS: AtomicU32 = AtomicU32::new(0);
pub(crate) static BEAT_DOWN: AtomicBool = AtomicBool::new(false);

/// Core 1: `PCM` goes through this part's bus (a SoundFont's audio: part volume, effect sends, the master), or,
/// at `NO_PART`, after the master (every other file player: its level is its own).
pub(crate) static PCM_PART: AtomicU8 = AtomicU8::new(NO_PART);
pub(crate) const NO_PART: u8 = 0xFF;

/// The voice split (DECISIONS D-16). Core 1 gets `CORE1_SHARE`/16 of the sounding voices, core 0 the rest. Half
/// each: the cores render their voices at the same time, and core 1 runs the mix, effects and master only after
/// core 0 is done, so giving core 0 more just makes core 1 wait (measured: 6/16 → core 1 waited 21 % of a buffer
/// with 8 wavetable voices).
const CORE1_SHARE: usize = 8;

/// Core 1 → core 0: the voice group core 0 renders this block (null: none). Core 1 publishes it, rings core 0's
/// doorbell, renders its own group and then waits for `JOB_DONE`; only then does its borrow of the group end, so
/// the two cores never touch the same voices (like a scoped thread).
static JOB: AtomicPtr<VoiceGroup<'static>> = AtomicPtr::new(core::ptr::null_mut());
static JOB_DONE: AtomicBool = AtomicBool::new(false);
/// Core 0's result: a bit per part with a sounding voice, and its cycles.
static JOB_SOUNDING: AtomicU32 = AtomicU32::new(0);
static JOB_CYCLES: AtomicU32 = AtomicU32::new(0);
/// Core 0's part buses. Written by core 0 between `JOB` and `JOB_DONE`, read by core 1 after `JOB_DONE`.
static mut CORE0_BUSES: PartBuses = PartBuses::new();

/// SIO registers (each core sees its own at this address; RP2350 datasheet §3.1.11).
const SIO_DOORBELL_OUT_SET: usize = 0xd000_0180;
const SIO_DOORBELL_IN_CLR: usize = 0xd000_018c;

/// Core 0's doorbell interrupt: render the voice group core 1 handed over, then top up the file players' ring.
pub(crate) struct VoiceJob;

impl Handler<SIO_IRQ_BELL> for VoiceJob {
    unsafe fn on_interrupt() {
        // SAFETY: writing 1 to DOORBELL_IN_CLR bit 0 acknowledges our doorbell; no other doorbell is used.
        unsafe { core::ptr::write_volatile(SIO_DOORBELL_IN_CLR as *mut u32, 1) };
        let job = JOB.swap(core::ptr::null_mut(), Ordering::Acquire);
        if !job.is_null() {
            // SAFETY: core 1 published `job` and doesn't touch that group or CORE0_BUSES until we set JOB_DONE
            // (see `JOB`), so these are the only references to them.
            let (group, buses) = unsafe { (&mut *job, &mut *addr_of_mut!(CORE0_BUSES)) };
            render_group(group, buses);
            // The generator's drums on the kit (PLAN M8.33, SPEC §16.12): this block's hits into the drum part's bus.
            let d = usize::from(PART_DRUMS);
            if drums::GEN_KIT_ON.load(Ordering::Relaxed)
                && let (Some(l), Some(r)) = (buses.left.get_mut(d), buses.right.get_mut(d))
                && drums::gen_kit_job(l, r)
            {
                JOB_SOUNDING.fetch_or(1 << d, Ordering::Relaxed);
            }
            JOB_DONE.store(true, Ordering::Release);
        }
        // Not while flash may be written (PLAN M6.3): the ring is in the PSRAM, which stops with XIP.
        if !flash_store::REQUEST.load(Ordering::Acquire) {
            pcm_top_up();
            // The drum machine's live pads go into the ring just past the blocks moved (`drums::pads_irq`).
            if drums::PADS_ON.load(Ordering::Relaxed) {
                embassy_rp::interrupt::SWI_IRQ_0.pend();
            }
        }
    }
}

/// Core 0's software interrupt for the drum machine's live pads (`drums::pads_irq`), raised by [`VoiceJob`].
pub(crate) struct PadsJob;

impl Handler<SWI_IRQ_0> for PadsJob {
    unsafe fn on_interrupt() {
        drums::pads_irq();
    }
}

/// Core 0's part of a block. In RAM (memory.x), like `render_into`.
#[inline(never)]
#[unsafe(link_section = ".ram_text.render_group")]
fn render_group(group: &mut VoiceGroup, buses: &mut PartBuses) {
    let start = cortex_m::peripheral::DWT::cycle_count();
    buses.clear();
    group.control();
    JOB_SOUNDING.store(u32::from(group.render(buses)), Ordering::Relaxed);
    JOB_CYCLES.fetch_add(
        cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start),
        Ordering::Relaxed,
    );
}

/// One block into `out` as 16-bit stereo I2S words (left in the high half). Runs from RAM (memory.x): with fat LTO
/// the whole synth is inlined here.
#[inline(never)]
#[unsafe(link_section = ".ram_text.render_into")]
fn render_into(s: &mut Synth, out: &mut [u32; BLOCK], pcm: Option<&PcmBlock>) -> u32 {
    // The generator's drums on the kit (PLAN M8.33, SPEC §16.12): the drum part plays outside the voices; its notes
    // go to core 0's doorbell with the job (always handed then), which plays them into the part's bus.
    let kit = drums::GEN_KIT_ON.load(Ordering::Acquire);
    if kit != s.outside_part().is_some() {
        s.set_outside_part(kit.then_some(PART_DRUMS));
    }
    s.begin_block();
    if kit {
        let notes = s.outside_notes();
        for (slot, note) in drums::GEN_KIT_NOTES.iter().zip(notes.iter()) {
            slot.store(drums::pack_note(note), Ordering::Relaxed);
        }
        drums::GEN_KIT_COUNT.store(notes.len() as u8, Ordering::Relaxed);
    }
    s.clear_outside();
    let mut buses = PartBuses::new();
    // Each kit voice core 0 renders moves a 16th of the synth's voices to core 1.
    let kit_voices = if kit {
        usize::from(drums::GEN_KIT_VOICES.load(Ordering::Relaxed))
    } else {
        0
    };
    let (mut mine, mut theirs) = s.split_voices(CORE1_SHARE + kit_voices.min(CORE1_SHARE));
    let handed = theirs.active() > 0 || kit;
    if handed {
        JOB_DONE.store(false, Ordering::Relaxed);
        JOB.store(
            (&mut theirs as *mut VoiceGroup).cast::<VoiceGroup<'static>>(),
            Ordering::Release,
        );
        // SAFETY: writing 1 to DOORBELL_OUT_SET bit 0 raises core 0's doorbell interrupt (VoiceJob).
        unsafe { core::ptr::write_volatile(SIO_DOORBELL_OUT_SET as *mut u32, 1) };
    }
    mine.control();
    let mut sounding = mine.render(&mut buses);
    let mut waited = 0;
    if handed {
        let t = cortex_m::peripheral::DWT::cycle_count();
        while !JOB_DONE.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
        waited = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t);
        let theirs_sounding = JOB_SOUNDING.load(Ordering::Relaxed) as u8;
        // SAFETY: core 0 set JOB_DONE, so it has finished with CORE0_BUSES (see `JOB`).
        buses.add(unsafe { &*addr_of_mut!(CORE0_BUSES) }, theirs_sounding);
        sounding |= theirs_sounding;
    }
    // A SoundFont's audio from core 0 goes into its part's bus, before the mix (its sends reach the effects).
    // Its per-channel reverb and chorus sends (SPEC §13.15.1) go straight into the effects' send buses.
    let part = usize::from(PCM_PART.load(Ordering::Relaxed));
    let mut sends = [[0.0_f32; BLOCK]; 2];
    let (pcm, font) = match pcm {
        Some(block) if part < NUM_PARTS => {
            if let (Some(bl), Some(br)) = (buses.left.get_mut(part), buses.right.get_mut(part)) {
                for ((l, r), &w) in bl.iter_mut().zip(br.iter_mut()).zip(block[0].iter()) {
                    let (pl, pr) = unpack(w);
                    *l += pl;
                    *r += pr;
                }
            }
            let [rev, cho] = &mut sends;
            for ((v, c), &w) in rev.iter_mut().zip(cho.iter_mut()).zip(block[1].iter()) {
                (*v, *c) = unpack(w);
            }
            sounding |= 1 << part;
            (None, true)
        }
        other => (other, false),
    };
    // `mine` and `theirs` are done with (core 0 too): their borrows of the synth end here.
    let (mut left, mut right) = ([0.0; BLOCK], [0.0; BLOCK]);
    s.finish_block_sends(&buses, sounding, font.then_some(&sends), &mut left, &mut right);
    // A file player's audio from core 0 (`PCM`), after the master: its level is the player's.
    if let Some(pcm) = pcm {
        for ((l, r), &w) in left.iter_mut().zip(right.iter_mut()).zip(pcm[0].iter()) {
            let (pl, pr) = unpack(w);
            *l += pl;
            *r += pr;
        }
    }
    for (word, (&l, &r)) in out.iter_mut().zip(left.iter().zip(right.iter())) {
        *word = pack(l, r);
    }
    waited
}

/// Core 1: the audio loop (SPEC §3.2).
#[embassy_executor::task]
pub(crate) async fn audio(
    mut i2s: board::Audio,
    synth: &'static mut Synth,
    mut events: Consumer<'static, Event>,
    mut requests: Producer<'static, (u8, u8)>,
    mut midi_out: Producer<'static, u8>,
    mut pcm: Consumer<'static, PcmBlock>,
) {
    synth.set_wavetable_source(wavetables());
    // Without a multi restored from flash (PAT-8): factory patch 3, "Sub Pad": polyphonic (patch 1 is a mono bass).
    if !RESTORED.load(Ordering::Acquire) {
        if let Some(p) = factory_patch(FACTORY, 2) {
            synth.load_patch(0, &p);
        }
        synth.handle_event(&Event::now(EventKind::SetParam {
            part: 0,
            id: ids::PART_MAX_VOICES,
            value: MAX_VOICES,
        }));
    }
    let mut buffers = [[0u32; FRAMES]; 2];
    let mut front = 0;
    // The generated track being played, if any: where it started, its end sample, the running hash.
    struct Track {
        start: u64,
        hash: EventHash,
    }
    let mut track: Option<Track> = None;
    loop {
        match CORE1_CRASH_TEST.load(Ordering::Relaxed) {
            1 => loop {
                cortex_m::asm::nop();
            },
            2 => panic!("crash test (core 1)"),
            _ => {}
        }
        let (a, b) = buffers.split_at_mut(1);
        let (playing, filling) = if front == 0 {
            (&a[0], &mut b[0])
        } else {
            (&b[0], &mut a[0])
        };
        let transfer = i2s.write(playing);
        if READY.load(Ordering::Relaxed) {
            let start = cortex_m::peripheral::DWT::cycle_count();
            let mut waited = 0;
            for chunk in filling.as_chunks_mut::<BLOCK>().0 {
                while let Some(ev) = events.dequeue() {
                    match ev.kind {
                        EventKind::LoadPatch {
                            part,
                            patch: PatchRef(slot),
                        } => load_from_slot(synth, part, slot),
                        EventKind::Seq(SeqEvent::Start) => {
                            synth.handle_event(&ev);
                            track = Some(Track {
                                start: synth.sequencer().now(),
                                hash: EventHash::from_value(GEN_KIT_HASH.load(Ordering::Acquire)),
                            });
                        }
                        EventKind::Seq(SeqEvent::Stop) => {
                            stop_sequencer(synth);
                            track = None;
                        }
                        _ => synth.handle_event(&ev),
                    }
                }
                serve_snapshot(synth);
                // The drum machine's sequencer on core 0 sends and follows MIDI clock as this one would.
                let master = synth.multi();
                drums::CLOCK_OUT.store(master.get(ids::MASTER_CLOCK_OUT) >= 0.5, Ordering::Relaxed);
                drums::CLOCK_FOLLOW.store(master.get(ids::MASTER_CLOCK_SOURCE) >= 0.5, Ordering::Relaxed);
                // The next bar from core 0, once the engines have its track's patches (`ENGINES_SET`: not while a
                // font or the SID plays the parts, nor until the generator has set them up after that).
                if MAILBOX_FULL.load(Ordering::Acquire)
                    && !SF_GEN.load(Ordering::Acquire)
                    && ENGINES_SET.load(Ordering::Acquire)
                    && synth.sequencer().wants_pattern()
                {
                    // SAFETY: the flag is set, so core 0 has finished writing the mailbox and won't touch it until
                    // we clear the flag.
                    synth.sequencer().submit(unsafe { &*mailbox() });
                    MAILBOX_FULL.store(false, Ordering::Release);
                }
                // Endless mode: the next track's kit in the block its bar 0 falls in.
                if let Some(t) = track.as_mut()
                    && KIT_PENDING.load(Ordering::Acquire)
                    && !SF_GEN.load(Ordering::Acquire)
                {
                    let seq = synth.sequencer();
                    let at = seq
                        .clock()
                        .sample_of(u64::from(KIT_STEP.load(Ordering::Relaxed)) * u64::from(STEP_TICKS));
                    if at < seq.now() + BLOCK as u64 {
                        GEN_LAST_HASH.store(t.hash.value(), Ordering::Relaxed);
                        // SAFETY: the flag is set, so core 0 has finished writing the kit and won't touch it until we
                        // clear the flag.
                        let kit = unsafe { &*addr_of!(NEXT_KIT) };
                        for &(id, value) in kit {
                            let kind = EventKind::SetParam {
                                part: PART_DRUMS,
                                id,
                                value,
                            };
                            synth.handle_event(&Event::now(kind));
                            t.hash.event(at.saturating_sub(t.start), &kind);
                        }
                        KIT_PENDING.store(false, Ordering::Release);
                        GEN_CHANGES.fetch_add(1, Ordering::Release);
                    }
                }
                // Program change (routed by the synth): core 0 loads the patch (bank ignored: factory bank).
                while let Some((part, _bank, program)) = synth.take_program_request() {
                    if requests.enqueue((part, program)).is_err() {
                        REQUESTS_DROPPED.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let flushing = STOP_FLUSH.swap(false, Ordering::Relaxed);
                // The block is read in place (`peek`, 256 bytes: not copied onto this core's stack), then dropped.
                let block = pcm.peek();
                let had = block.is_some();
                if !had && PCM_ON.load(Ordering::Relaxed) {
                    PCM_LATE.fetch_add(1, Ordering::Relaxed);
                }
                // A file player's audio is waiting in the PSRAM: core 0's doorbell moves it on (`pcm_top_up`).
                if BIG_HEAD.load(Ordering::Relaxed) != BIG_TAIL.load(Ordering::Relaxed) {
                    // SAFETY: writing 1 to DOORBELL_OUT_SET bit 0 raises core 0's doorbell interrupt.
                    unsafe { core::ptr::write_volatile(SIO_DOORBELL_OUT_SET as *mut u32, 1) };
                }
                waited += render_into(synth, chunk, block);
                if had {
                    pcm.dequeue();
                }
                if flushing {
                    GEN_STOPS.fetch_add(1, Ordering::Release);
                }
                // The sequencer's messages: MIDI real-time bytes go to core 0 (USB MIDI out); the rest isn't used yet.
                while let Some(o) = synth.sequencer().take_out() {
                    let byte = match o {
                        SeqOut::MidiClock(_) => 0xF8,
                        SeqOut::MidiStart => 0xFA,
                        SeqOut::MidiContinue => 0xFB,
                        SeqOut::MidiStop => 0xFC,
                        SeqOut::Beat { beat, .. } => {
                            show_beat(beat == 0);
                            continue;
                        }
                        _ => continue,
                    };
                    let _ = midi_out.enqueue(byte);
                }
                if let Some(m) = synth.sequencer().marker() {
                    SECTION.store(m.section, Ordering::Relaxed);
                    GEN_BAR.store(m.bar, Ordering::Relaxed);
                }
                if let Some(t) = track.as_mut() {
                    // The sequencer's events of this block, by their sample since Start.
                    let pos = synth.sequencer().now() - BLOCK as u64 - t.start;
                    for &(frame, kind) in synth.sequencer().last_events() {
                        t.hash.event(pos + u64::from(frame), &kind);
                    }
                    GEN_HASH.store(t.hash.value(), Ordering::Relaxed);
                }
            }
            let cycles = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start);
            // The buffer that was playing finished while we rendered: the codec ran dry.
            if !board::Audio::busy() {
                STATS.underruns.fetch_add(1, Ordering::Relaxed);
            }
            let s = synth.stats();
            STATS.record(
                cycles,
                BLOCKS as u32,
                u32::from(s.voices_active),
                u32::from(s.part_activity),
                s.non_finite,
            );
            SHOW_MAX.fetch_max(cycles, Ordering::Relaxed);
            STATS.wait_cycles_max.fetch_max(waited, Ordering::Relaxed);
            let core0 = JOB_CYCLES.swap(0, Ordering::Relaxed);
            STATS.core0_cycles_max.fetch_max(core0, Ordering::Relaxed);
            ui_screen::CORE0_WORST.fetch_max(core0, Ordering::Relaxed);
        }
        flash_store::TABLES_LOADING.store(synth.table_loading(), Ordering::Release);
        // Core 0 is about to write flash (PLAN M6.3): once this buffer has played, the next ones come from the
        // flash-safe loop until it is done; then the loop starts over with the buffer it rendered last.
        if flash_store::REQUEST.load(Ordering::Acquire) {
            while board::Audio::busy() {
                core::hint::spin_loop();
            }
            // Idle: dropping the transfer aborts nothing.
            drop(transfer);
            front = flash_hold(synth, &mut buffers, front ^ 1);
            continue;
        }
        transfer.await;
        front ^= 1;
    }
}

/// The audio kept in the lent wavetable slot while core 1 holds (`flash_hold`): chunks of one I2S buffer.
const RING_CHUNKS: usize = synth_core::dsp::wavetable::TABLE_LEN * 2 / (4 * FRAMES);
const CHUNK_BYTES: usize = 4 * FRAMES;

/// Core 1 while core 0 saves to flash (PLAN M6.3, SPEC §3.6, `flash_store`). SRAM code only, interrupts off, no
/// events, no file player's audio, wavetable copies held. It renders ahead into a wavetable slot the synth lends
/// (`Synth::lend_table`: 32 KB, 64 buffers, 170 ms) while the I2S DMA plays from there; when core 0 asks for a flash
/// operation (`flash_store::OP_WANT`: that many frames ahead, in whole buffers) it stops rendering once it has them and only feeds
/// the DMA (`OP_READY`), so nothing on this core reads flash while XIP is off. On entry the DMA is idle and
/// `buffers[front]` is due; returns the index of the buffer due next (rendered, not yet sent), the DMA idle again.
/// Without a slot to borrow it says so (`flash_store::NO_RING`) and returns at once.
#[inline(never)]
#[unsafe(link_section = ".ram_text.flash_hold")]
fn flash_hold(synth: &mut Synth, buffers: &mut [[u32; FRAMES]; 2], front: usize) -> usize {
    let front = front & 1;
    // A wavetable slot no part uses, else the memory core 0 lent (the players' overlay region, 16 buffers).
    let (ring, chunks, lent) = match synth.lend_table() {
        Some(p) if (p.as_ptr() as usize).is_multiple_of(4) => (p.as_ptr().cast::<[u32; FRAMES]>(), RING_CHUNKS, true),
        other => {
            if other.is_some() {
                synth.give_back_table();
            }
            let (at, len) = (
                flash_store::SPARE_AT.load(Ordering::Relaxed) as usize,
                flash_store::SPARE_LEN.load(Ordering::Acquire) as usize,
            );
            if !at.is_multiple_of(4) || len < 4 * CHUNK_BYTES {
                flash_store::NO_RING.store(true, Ordering::Release);
                return front;
            }
            (at as *mut [u32; FRAMES], len / CHUNK_BYTES, false)
        }
    };
    cortex_m::interrupt::disable();
    synth.set_table_hold(true);
    // The output's registers only (`AudioOut::busy`, `hold_start`: inlined, so in SRAM with this function); the
    // transfer is idle (the caller waited).
    let busy = board::Audio::busy;
    // SAFETY: `buffers[front]` is ours and untouched until that transfer is over (`playing`).
    unsafe { board::Audio::hold_start(buffers[front].as_ptr(), FRAMES) };
    // What the DMA plays: 1 = `buffers[front]`, 2 = the ring's head chunk, 0 = nothing (it ran dry).
    let mut playing = 1u8;
    let (mut head, mut count) = (0usize, 0usize);
    flash_store::HOLDING.store(true, Ordering::Release);
    loop {
        if playing != 0 && !busy() {
            if playing == 2 {
                head = (head + 1) % chunks;
                count -= 1;
            }
            playing = 0;
        }
        if playing == 0 && count > 0 {
            // SAFETY: `head` < chunks: a chunk of the lent memory (valid until we leave), complete.
            unsafe { board::Audio::hold_start(ring.add(head).cast::<u32>(), FRAMES) };
            playing = 2;
        }
        // At most what the ring holds (the overlay region holds 16 buffers, 43 ms).
        let want = (flash_store::OP_WANT.load(Ordering::Acquire) as usize)
            .div_ceil(FRAMES)
            .min(chunks - 1);
        let draining = want != 0 && (count >= want || flash_store::OP_READY.load(Ordering::Relaxed));
        flash_store::OP_READY.store(draining, Ordering::Release);
        if draining {
            // Core 0 is writing (or about to): play what is there, read nothing else.
            continue;
        }
        let leaving = want == 0 && !flash_store::REQUEST.load(Ordering::Acquire);
        if leaving && (count == 0 || (count == 1 && playing == 2)) {
            // The ring's last chunk is playing (or it has played out): the next buffer the usual way.
            for chunk in buffers[front].as_chunks_mut::<BLOCK>().0 {
                render_into(synth, chunk, None);
            }
            if playing == 0 || !busy() {
                STATS.underruns.fetch_add(1, Ordering::Relaxed);
                flash_store::HOLD_LATE.fetch_add(1, Ordering::Relaxed);
            }
            while busy() {
                core::hint::spin_loop();
            }
            break;
        }
        if leaving || count >= chunks - 1 {
            continue;
        }
        // One more chunk ahead.
        let tail = (head + count) % chunks;
        // SAFETY: `tail` < chunks and isn't the chunk being played (count < chunks - 1).
        let chunk = unsafe { &mut *ring.add(tail) };
        for block in chunk.as_chunks_mut::<BLOCK>().0 {
            render_into(synth, block, None);
        }
        count += 1;
        STATS.blocks.fetch_add(BLOCKS as u32, Ordering::Relaxed);
        flash_store::HOLD_BUFFERS.fetch_add(1, Ordering::Release);
        if playing == 0 && !busy() {
            // The DMA had nothing to play: the codec ran dry.
            STATS.underruns.fetch_add(1, Ordering::Relaxed);
            flash_store::HOLD_LATE.fetch_add(1, Ordering::Relaxed);
        }
    }
    if lent {
        synth.give_back_table();
    }
    synth.set_table_hold(false);
    flash_store::HOLDING.store(false, Ordering::Release);
    // SAFETY: interrupts were on when the audio loop called this.
    unsafe { cortex_m::interrupt::enable() };
    front
}

/// Core 0 → core 1: copy a piece of the multi or of a part's patch into `SNAP` (the saves, PLAN M6.3). Bit 31:
/// pending; bits 16–23: the part (`SNAP_MULTI`: the multi); bits 0–15: the byte offset. Core 1 clears it when the
/// piece is in `SNAP`.
static SNAP_REQ: AtomicU32 = AtomicU32::new(0);
const SNAP_PENDING: u32 = 1 << 31;
const SNAP_MULTI: u32 = 0xFF;
const SNAP_LEN: usize = 128;
/// Written by core 1 while `SNAP_REQ` is pending, read by core 0 after it cleared it.
static mut SNAP: [u8; SNAP_LEN] = [0; SNAP_LEN];

// `Multi` and `Patch` are copied as bytes: they must have no padding (u8 and f32 arrays only).
const _: () = assert!(
    core::mem::size_of::<Patch>() == 16 + 4 * synth_core::params::NUM_PATCH_PARAMS
        && core::mem::size_of::<synth_core::multi::Part>() == 32 + 4 * synth_core::params::NUM_PART_PARAMS
        && core::mem::size_of::<synth_core::multi::Multi>()
            == 16
                + NUM_PARTS * core::mem::size_of::<synth_core::multi::Part>()
                + 4 * (synth_core::params::NUM_FX_PARAMS + synth_core::params::NUM_MASTER_PARAMS)
);

/// Core 1, once a block: the piece of the multi or patch core 0 asked for.
fn serve_snapshot(synth: &Synth) {
    let req = SNAP_REQ.load(Ordering::Acquire);
    if req & SNAP_PENDING == 0 {
        return;
    }
    let (what, off) = ((req >> 16) & 0xFF, (req & 0xFFFF) as usize);
    let src: &[u8] = if what == SNAP_MULTI {
        let m = synth.multi();
        // SAFETY: `Multi` is plain data without padding (asserted above); read-only view of its bytes.
        unsafe {
            core::slice::from_raw_parts(
                (m as *const synth_core::multi::Multi).cast::<u8>(),
                core::mem::size_of_val(m),
            )
        }
    } else if let Some(p) = synth.patch(what as usize) {
        // SAFETY: as for the multi.
        unsafe { core::slice::from_raw_parts((p as *const Patch).cast::<u8>(), core::mem::size_of_val(p)) }
    } else {
        &[]
    };
    let piece = src.get(off..).unwrap_or(&[]);
    let n = piece.len().min(SNAP_LEN);
    // SAFETY: the request is pending, so core 0 doesn't read SNAP until we clear it.
    unsafe { (&mut *addr_of_mut!(SNAP))[..n].copy_from_slice(&piece[..n]) };
    SNAP_REQ.store(0, Ordering::Release);
}

/// Core 0: copies the multi (`part` none) or part `part`'s patch from core 1 into `out`, a piece a block.
pub(crate) async fn snapshot(part: Option<u8>, out: &mut [u8]) -> bool {
    let what = part.map_or(SNAP_MULTI, u32::from);
    for (i, piece) in out.chunks_mut(SNAP_LEN).enumerate() {
        SNAP_REQ.store(SNAP_PENDING | what << 16 | (i * SNAP_LEN) as u32, Ordering::Release);
        let mut waited = 0;
        while SNAP_REQ.load(Ordering::Acquire) != 0 {
            if waited > 200 {
                SNAP_REQ.store(0, Ordering::Release);
                return false;
            }
            waited += 1;
            Timer::after_millis(1).await;
        }
        // SAFETY: core 1 cleared the request, so it is done writing SNAP.
        piece.copy_from_slice(unsafe { &(&*addr_of!(SNAP))[..piece.len()] });
    }
    true
}

/// Core 1: stops the sequencer (notes released, its queue dropped) and empties the mailbox.
fn stop_sequencer(synth: &mut Synth) {
    synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Stop)));
    MAILBOX_FULL.store(false, Ordering::Release);
    // `GEN_STOPS` is bumped after the next block: the Stop's note-offs come out there, and a Start before them would
    // put them in the next session's first block (and its event hash).
    STOP_FLUSH.store(true, Ordering::Relaxed);
}

/// Core 1: a Stop's note-offs are still to come out (see `stop_sequencer`).
static STOP_FLUSH: AtomicBool = AtomicBool::new(false);

/// Core 1: `LoadPatch` — the patch core 0 put in `slot` goes to `part`.
fn load_from_slot(synth: &mut Synth, part: u8, slot: u8) {
    let i = usize::from(slot);
    let Some(full) = SLOT_FULL.get(i) else {
        return;
    };
    if full.load(Ordering::Acquire) {
        // SAFETY: the flag is set, so core 0 has finished writing this slot and won't touch it until we clear it.
        let patch = unsafe { &(*addr_of_mut!(PATCH_SLOTS))[i] };
        synth.load_patch(usize::from(part), patch);
        full.store(false, Ordering::Release);
    }
}

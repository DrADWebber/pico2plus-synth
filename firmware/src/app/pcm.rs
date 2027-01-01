// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The players' PCM ring (PLAN M8.4): the big ring in the PSRAM, its top-up into core 1's queue, and the feed loops the
//! players render through.

use core::fmt::Write as _;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU32, Ordering};

use embassy_time::Timer;
use heapless::spsc::Producer;
use pico2plus_synth_firmware::clock::SYS_CLOCK_HZ;
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::console::Out;
use crate::layout::BIG_AT;
use crate::player::{PAUSE_HELD, PLAY_CMD, PLAYER_PAUSED, PlayCmd, STOP_FILE};
use crate::{audio::PCM_LATE, audio::PCM_ON, audio::PcmBlock, audio::pack, drums, ui_screen};

/// The file players' audio on its way to `PCM`: a ring of `BIG_BLOCKS` blocks (341 ms; each with its sends, see
/// [`PcmBlock`]) in the PSRAM. A player
/// fills it as fast as it renders (an MP3 frame takes ~12 ms to decode, more than `PCM` holds); core 0's doorbell
/// interrupt, which core 1 rings every block while it isn't empty, moves blocks on into `PCM` even while a frame is
/// being decoded. Block counts: the player advances `BIG_HEAD`, the interrupt `BIG_TAIL`.
pub(crate) const BIG_BLOCKS: u32 = 512;

pub(crate) static BIG_HEAD: AtomicU32 = AtomicU32::new(0);

pub(crate) static BIG_TAIL: AtomicU32 = AtomicU32::new(0);

/// `PCM`'s producer: the doorbell interrupt's alone (set once in `main`).
pub(crate) static mut PCM_TX: Option<Producer<'static, PcmBlock>> = None;

/// Block `i` of the PSRAM ring.
pub(crate) fn big_slot(i: u32) -> *mut PcmBlock {
    (pico2plus_synth_firmware::psram::BASE + BIG_AT + (i % BIG_BLOCKS) as usize * core::mem::size_of::<PcmBlock>())
        as *mut PcmBlock
}

/// Core 0's doorbell interrupt: blocks from the PSRAM ring into `PCM`, as many as fit. Not inlined (PLAN M8.26): its
/// block (256 bytes) then isn't in the interrupt's frame under `render_group`.
#[inline(never)]
pub(crate) fn pcm_top_up() {
    // SAFETY: only this interrupt uses PCM_TX after `main` set it (with interrupts off).
    let Some(tx) = (unsafe { (*addr_of_mut!(PCM_TX)).as_mut() }) else {
        return;
    };
    loop {
        let tail = BIG_TAIL.load(Ordering::Relaxed);
        if tail == BIG_HEAD.load(Ordering::Acquire) || !tx.ready() {
            break;
        }
        // SAFETY: the player wrote this block before advancing BIG_HEAD past it (Acquire above), and won't write it
        // again until BIG_TAIL has moved past it; the slot is inside the PSRAM ring (`big_slot`).
        let block = unsafe { big_slot(tail).read() };
        let _ = tx.enqueue(block);
        BIG_TAIL.store(tail.wrapping_add(1), Ordering::Release);
    }
}

/// Drops what is waiting in the PSRAM ring (a stop, or a new file).
fn big_clear() {
    cortex_m::interrupt::free(|_| BIG_HEAD.store(BIG_TAIL.load(Ordering::Relaxed), Ordering::Release));
}

/// Core 0: keeps the PSRAM ring filled with blocks from `render` (which returns `false` once the song is over) until
/// it is over, `STOP_FILE` is set or (`commands`: the player task's files) a `PLAY_CMD` comes. The MP3 stream runs
/// in the SD task and leaves `PLAY_CMD` to the player task (which may be about to take a `Stop` meant for it). Returns whether it was stopped, how many blocks core 1 found missing, and the
/// most cycles one block took (with a frame's decoding in it, for an MP3).
pub(crate) async fn feed_pcm(
    commands: bool,
    render: impl FnMut(&mut [f32; BLOCK], &mut [f32; BLOCK]) -> bool,
) -> PcmReport {
    feed_pcm_from(commands, PCM_START, render).await
}

/// Blocks in the PSRAM ring before core 1 starts counting missing ones (11 ms): see `feed_pcm_fx`.
pub(crate) const PCM_START: u32 = 16;

/// Blocks rendered and not played yet.
pub(crate) fn big_ahead() -> u32 {
    BIG_HEAD
        .load(Ordering::Relaxed)
        .wrapping_sub(BIG_TAIL.load(Ordering::Acquire))
}

/// A ring kept at least this many blocks ahead (43 ms) absorbs a slow block: the load shown for its player is its
/// mean block (`ui_screen::PLAYER_DEEP`), not its slowest.
const DEEP_RING: u32 = 64;
/// [`PCM_START`] for a MIDI file through a SoundFont (85 ms): its first notes find each channel's preset in the
/// font (PSRAM), up to ~4.6 ms of core 0 in one block (measured, GeneralUser GS, 7 note-ons in block
/// 72), which a 16-block start can't cover (a late block at the start of *Moments in Love*).
pub(crate) const SF_FILE_START: u32 = 128;

/// [`feed_pcm`], with core 1 starting on the ring only once it holds `start` blocks (or `start` have been rendered,
/// at least 64): a player that only just keeps up (an Ogg Vorbis file, ~90 % of core 0) needs a long start, or its
/// slowest blocks (two frames and a card read, ~47 ms) find the ring empty while it is still short (PLAN M8.27).
pub(crate) async fn feed_pcm_from(
    commands: bool,
    start: u32,
    mut render: impl FnMut(&mut [f32; BLOCK], &mut [f32; BLOCK]) -> bool,
) -> PcmReport {
    feed_pcm_fx::<false>(commands, BIG_BLOCKS, true, start, |l, r, _| render(l, r)).await
}

/// [`feed_pcm`] for a SoundFont player: `render` also gives the font's reverb and chorus sends (mono, cleared before
/// each block; `Sf2Synth::render_fx`), carried with the audio to core 1's effects. The ring is kept at most `ahead`
/// blocks ahead of core 1: a live player (`sf live`) keeps it short, so what it plays is heard a few ms later, and
/// looks again for work every 0.25 ms rather than 2 ms. A file player (`pausable`) holds while `PLAYER_PAUSED` is
/// set. `FX`: the sends are rendered (`render` gets them, always `Some`); without, they are zeros and `render` gets
/// `None` (PLAN M8.26: no 256-byte buffer for them under the other players' renders).
pub(crate) async fn feed_pcm_fx<const FX: bool>(
    commands: bool,
    ahead: u32,
    pausable: bool,
    start: u32,
    mut render: impl FnMut(&mut [f32; BLOCK], &mut [f32; BLOCK], Option<&mut [[f32; BLOCK]; 2]>) -> bool,
) -> PcmReport {
    let asked = ahead.clamp(1, BIG_BLOCKS);
    big_clear();
    STOP_FILE.store(false, Ordering::Relaxed);
    let late = PCM_LATE.load(Ordering::Relaxed);
    let mut most = 0u32;
    let (mut cycles, mut blocks) = (0u64, 0u64);
    // The ring's lowest fill once core 1 counts, the blocks over their time, the worst block's index, the wall time
    // (does the player keep up, and where were its spikes).
    let (mut low, mut over, mut most_at) = (u32::MAX, 0u32, 0u64);
    let budget = (SYS_CLOCK_HZ as f32 / SAMPLE_RATE * BLOCK as f32) as u32;
    let t0 = embassy_time::Instant::now();
    // Blocks since the start or the last pause (when core 1 starts counting missing blocks again).
    let mut since = 0u32;
    let mut going = true;
    let mut stopped = false;
    while going {
        // The drum machine raises its ring while a kit loads beside it (PLAN M8.30).
        let ahead = match drums::PCM_AHEAD.load(Ordering::Relaxed) {
            0 => asked,
            a => a.clamp(1, BIG_BLOCKS),
        };
        if STOP_FILE.swap(false, Ordering::Relaxed) {
            stopped = true;
            break;
        }
        if let Some(cmd) = commands.then(|| PLAY_CMD.try_take()).flatten() {
            stopped = true;
            if let PlayCmd::Demo = cmd {
                PLAY_CMD.signal(PlayCmd::Demo);
            }
            break;
        }
        if pausable && PLAYER_PAUSED.load(Ordering::Relaxed) {
            // Held: the ring runs dry (core 1 plays silence and, with PCM_ON clear, doesn't count it as late).
            PCM_ON.store(false, Ordering::Relaxed);
            PAUSE_HELD.store(true, Ordering::Relaxed);
            since = 0;
            Timer::after_millis(5).await;
            continue;
        }
        PAUSE_HELD.store(false, Ordering::Relaxed);
        ui_screen::PLAYER_DEEP.store(ahead >= DEEP_RING, Ordering::Relaxed);
        // Fill the ring (the interrupt empties it a block every 0.67 ms), at most 8 blocks (~5 ms) before the other
        // tasks get a turn: a player that renders about as fast as it plays never fills the ring, and would
        // otherwise keep USB, the console and the lights waiting (seen: a 15-channel S3M, PLAN M8.5).
        let mut full = false;
        if PCM_ON.load(Ordering::Relaxed) {
            low = low.min(
                BIG_HEAD
                    .load(Ordering::Relaxed)
                    .wrapping_sub(BIG_TAIL.load(Ordering::Acquire)),
            );
        }
        for _ in 0..8 {
            let head = BIG_HEAD.load(Ordering::Relaxed);
            if !going || head.wrapping_sub(BIG_TAIL.load(Ordering::Acquire)) >= ahead {
                full = true;
                break;
            }
            let t = cortex_m::peripheral::DWT::cycle_count();
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            // Packed straight into the ring (PLAN M8.26: a block built on the stack first was 256 more bytes under
            // every player's render).
            // SAFETY: the slot is free (the ring isn't full, checked above) and inside the PSRAM ring; the
            // interrupt reads it only once BIG_HEAD has moved past it (Release below), so nothing else uses it now.
            let block = unsafe { &mut *big_slot(head) };
            if FX {
                let mut sends = [[0.0; BLOCK]; 2];
                going = render(&mut l, &mut r, Some(&mut sends));
                for (w, (&v, &c)) in block[1].iter_mut().zip(sends[0].iter().zip(sends[1].iter())) {
                    *w = pack(v, c);
                }
            } else {
                going = render(&mut l, &mut r, None);
                // `pack(0.0, 0.0)`.
                block[1].fill(0);
            }
            for (w, (&l, &r)) in block[0].iter_mut().zip(l.iter().zip(r.iter())) {
                *w = pack(l, r);
            }
            BIG_HEAD.store(head.wrapping_add(1), Ordering::Release);
            let took = cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t);
            if took > most {
                most_at = blocks;
            }
            if took > budget {
                over += 1;
            }
            most = most.max(took);
            ui_screen::PLAYER_WORST.fetch_max(took, Ordering::Relaxed);
            ui_screen::PLAYER_CYCLES.fetch_add(took, Ordering::Relaxed);
            ui_screen::PLAYER_BLOCKS.fetch_add(1, Ordering::Relaxed);
            cycles += u64::from(took);
            blocks += 1;
            since += 1;
        }
        // Core 1 counts the blocks it finds missing once the ring has a start (`start` blocks: 16, 11 ms, for most
        // players), or after 64 blocks (or `start`) whatever (a player that never gets ahead is counted too).
        if since >= start.max(64)
            || BIG_HEAD
                .load(Ordering::Relaxed)
                .wrapping_sub(BIG_TAIL.load(Ordering::Relaxed))
                >= start.min(ahead)
        {
            PCM_ON.store(true, Ordering::Relaxed);
        }
        if full && ahead < BIG_BLOCKS {
            Timer::after_micros(250).await;
        } else if full {
            Timer::after_millis(2).await;
        } else {
            embassy_futures::yield_now().await;
        }
    }
    PCM_ON.store(false, Ordering::Relaxed);
    PAUSE_HELD.store(false, Ordering::Relaxed);
    ui_screen::PLAYER_DEEP.store(false, Ordering::Relaxed);
    if stopped {
        big_clear();
    }
    PcmReport {
        stopped,
        late: PCM_LATE.load(Ordering::Relaxed).wrapping_sub(late),
        most,
        mean: cycles.checked_div(blocks).unwrap_or(0) as u32,
        low,
        over,
        most_at,
        blocks,
        wall_ms: t0.elapsed().as_millis(),
    }
}

/// How a file played through `PCM` went: stopped (or finished), the blocks core 1 found missing, the slowest and
/// the mean block's cycles (over 100 % of a block on average, the file can't play in real time on the board); the
/// fewest blocks the ring held once core 1 was on it (`u32::MAX`: never), the blocks that took longer than they
/// play, which block (from 0) was the slowest, the blocks rendered and the milliseconds it all took (a player that
/// falls behind shows a low ring, late blocks and a wall time longer than its audio).
pub(crate) struct PcmReport {
    pub(crate) stopped: bool,
    pub(crate) late: u32,
    pub(crate) most: u32,
    pub(crate) mean: u32,
    pub(crate) low: u32,
    pub(crate) over: u32,
    pub(crate) most_at: u64,
    pub(crate) blocks: u64,
    pub(crate) wall_ms: u64,
}

/// The end of a file played through `PCM`.
pub(crate) fn report_pcm(what: &str, r: PcmReport) {
    let pct = |c: u32| u64::from(c) * 100 * u64::from(SAMPLE_RATE as u32) / (BLOCK as u64 * u64::from(SYS_CLOCK_HZ));
    let _ = write!(
        Out,
        "{what}: {}; late blocks {}, blocks take {} % of their time on average, the worst {} %\r\n",
        if r.stopped { "stopped" } else { "finished" },
        r.late,
        pct(r.mean),
        pct(r.most)
    );
    let _ = write!(
        Out,
        "{what}: the ring at least {} blocks ahead, {} blocks over their time (the worst block {}), {} ms of audio in {} ms\r\n",
        if r.low == u32::MAX { 0 } else { r.low },
        r.over,
        r.most_at,
        r.blocks * BLOCK as u64 * 1000 / SAMPLE_RATE as u64,
        r.wall_ms
    );
}

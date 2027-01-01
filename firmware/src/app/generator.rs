// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The generator (PLAN M7.10, M8.11): the endless composer's task, its mailbox to core 1 and the tracks' state.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use pico2plus_synth_firmware::big_stack::on_big_stack;
use synth_core::NUM_PARTS;
use synth_core::engine::EngineKind;
use synth_core::event::EventKind;
use synth_core::generative::TrackId;
use synth_core::generative::compose::{Composer, KIT_PARAMS, PART_DRUMS};
use synth_core::generative::endless::Endless;
use synth_core::params::{ParamId, ids};
use synth_core::patch::Patch;
use synth_core::seq::SeqEvent;
use synth_core::seq::hash::{EventHash, mix32};
use synth_core::seq::pattern::Pattern;
use synth_core::storage::library::factory_patch_into;

use crate::audio::{BEAT_DOWN, BEATS};
use crate::console::Out;
use crate::library::{load_patch_as, send, send_paced, set_font_program};
use crate::loader::ring_first;
use crate::player::{MIDI_PLAYING, PLAY_CMD, PlayCmd, stop_files};
use crate::sd::Apart;
use crate::sf2_player::{
    FONT_LOADING, GEN_ABORT, GEN_AREA_LEN, GEN_AREA_START, GEN_FIRST, GEN_LOAD, GEN_NEEDS, GEN_PATTERN, GEN_SKIPS_MAX,
    GEN_SWAP, LOAD_ABORTED, LOAD_BUSY, LOAD_DONE, LOAD_FAILED, LOAD_IDLE, LOAD_REQUESTED, LOAD_TOO_BIG, NO_AREA,
    SD_GEN, SF_BIG, SF_GEN, SF_GEN_PENDING, SF_GEN_WANT, SF_LEN,
};
use crate::sid_player::{SID_GEN, SID_GEN_WANT, publish_sid};
use crate::{FACTORY, drums, ui_screen};

/// Generated music (PLAN M7.10). Core 0 composes one bar ahead into `MAILBOX` (SPEC §13.5.3: one buffer and a flag;
/// core 0 writes it only while the flag is clear, core 1 reads it only while it is set) and core 1 moves it into the
/// sequencer when there is room.
/// In SRAM8–9 (memory.x): the 512 KB of main RAM are full. Not initialised by the start-up code: `main` writes it
/// before anything reads it.
#[unsafe(link_section = ".sram89")]
static mut MAILBOX: MaybeUninit<Pattern> = MaybeUninit::uninit();

/// The mailbox (initialised by `main` before the cores use it).
pub(crate) fn mailbox() -> *mut Pattern {
    // SAFETY: only the address is taken; MAILBOX was written by `main` first (see there).
    unsafe { (*addr_of_mut!(MAILBOX)).as_mut_ptr() }
}
pub(crate) static MAILBOX_FULL: AtomicBool = AtomicBool::new(false);
/// Core 0 → core 1: the event hash of the first track's drum kit (hashed first, as `synth-host gen` does). Core 1
/// keeps hashing the sequencer's events (`GEN_HASH`) for the whole endless session.
pub(crate) static GEN_KIT_HASH: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_HASH: AtomicU32 = AtomicU32::new(0);
/// Endless mode (SPEC §13.11.1): the next track's drum kit, and the 1/16 step (since Start) of its bar 0 (steps,
/// not bars: a 3/4 or 6/8 bar has 12, SPEC §13.15.3). Core 0 writes
/// `NEXT_KIT` only while `KIT_PENDING` is clear, core 1 reads it only while it is set: in the block that bar falls
/// in it applies the kit, hashes it at that bar's sample (as `synth-host gen --tracks` does), stores the hash so
/// far in `GEN_LAST_HASH` (the finished track's) and bumps `GEN_CHANGES`.
pub(crate) static mut NEXT_KIT: [(ParamId, f32); KIT_PARAMS] = [(ParamId(0), 0.0); KIT_PARAMS];
pub(crate) static KIT_PENDING: AtomicBool = AtomicBool::new(false);
pub(crate) static KIT_STEP: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_CHANGES: AtomicU32 = AtomicU32::new(0);
/// The last finished track: its seed and event hash (for `hash`: the console can drop lines when busy).
pub(crate) static GEN_LAST_SEED: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_LAST_HASH: AtomicU32 = AtomicU32::new(0);
/// Bumped by core 1 each time it has handled a Stop (the mailbox and the sequencer's queue are then empty).
pub(crate) static GEN_STOPS: AtomicU32 = AtomicU32::new(0);

pub(crate) enum GenCmd {
    Play(TrackId),
    Stop,
    /// Button 2: a new track (this seed, the home mood) at the next bar.
    NewTrack(u32),
    /// Button 3: the next section at the next bar.
    NextSection,
    /// Button 3 long: energy +20 (100 wraps to 20).
    Energy,
    /// Button 2 long: a new track in the next style (`StyleId::ALL` order) at the next bar.
    NextStyle,
    /// The menu (SPEC §14.4): the home style, used from the next track.
    SetStyle(synth_core::generative::style::StyleId),
    /// The menu: the home mood, used from the next track.
    SetMood(synth_core::generative::Mood),
}

/// The generator's home mood (what `gen`, the buttons and the menu start from), packed: energy, darkness, density,
/// chaos in `HOME_MOOD`, tempo_min and tempo_max in `HOME_TEMPO`; `HOME_SET` false: `Mood::default()`. Core 0.
static HOME_MOOD: AtomicU32 = AtomicU32::new(0);
static HOME_TEMPO: AtomicU32 = AtomicU32::new(0);
static HOME_SET: AtomicBool = AtomicBool::new(false);

pub(crate) fn store_home(m: synth_core::generative::Mood) {
    HOME_MOOD.store(
        u32::from_le_bytes([m.energy, m.darkness, m.density, m.chaos]),
        Ordering::Relaxed,
    );
    HOME_TEMPO.store(u32::from(m.tempo_min) | u32::from(m.tempo_max) << 8, Ordering::Relaxed);
    HOME_SET.store(true, Ordering::Relaxed);
}

pub(crate) fn home_mood() -> synth_core::generative::Mood {
    if !HOME_SET.load(Ordering::Relaxed) {
        return Default::default();
    }
    let [energy, darkness, density, chaos] = HOME_MOOD.load(Ordering::Relaxed).to_le_bytes();
    let [tempo_min, tempo_max, ..] = HOME_TEMPO.load(Ordering::Relaxed).to_le_bytes();
    synth_core::generative::Mood {
        energy,
        darkness,
        density,
        chaos,
        tempo_min,
        tempo_max,
    }
}

/// The track playing (for the menu's status lines, SPEC §14.5): its seed, bars and tempo (the generator, core 0), and
/// the bar playing (core 1, from the pattern's marker).
pub(crate) static GEN_SEED: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_BARS: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_BPM: AtomicU32 = AtomicU32::new(0);
pub(crate) static GEN_BAR: AtomicU32 = AtomicU32::new(0);

/// A beat for the lights (the generators' and the drum machine's sequencers): pixels 1–4 pulse, brighter on a bar's
/// first beat.
pub(crate) fn show_beat(down: bool) {
    BEAT_DOWN.store(down, Ordering::Relaxed);
    BEATS.fetch_add(1, Ordering::Release);
}
pub(crate) static SECTION: AtomicU8 = AtomicU8::new(0);
/// A generated session is playing (gen mode, SPEC §13.11.2); else play mode.
pub(crate) static GEN_ON: AtomicBool = AtomicBool::new(false);

/// The style last picked (index in `StyleId::ALL`): button 1 long and a bare `gen` start in it.
pub(crate) static STYLE_PICK: AtomicU8 = AtomicU8::new(0);
/// What the lights show after a button: 0 the energy (`ENERGY_SHOWN`), 1 the style (its index there).
pub(crate) static SHOW_KIND: AtomicU8 = AtomicU8::new(0);

/// A new track id in the picked style, with a fresh seed and the home mood.
pub(crate) fn fresh_id() -> TrackId {
    use synth_core::generative::style::StyleId;
    let style = StyleId::ALL
        .get(usize::from(STYLE_PICK.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(StyleId::House);
    TrackId {
        version: synth_core::generative::GEN_VERSION,
        style,
        seed: fresh_seed(),
        mood: home_mood(),
        meter: synth_core::generative::style::Meter::Four4,
    }
}

/// The energy button's new value, shown on the pixels until `ENERGY_UNTIL` (ms since boot).
pub(crate) static ENERGY_SHOWN: AtomicU8 = AtomicU8::new(0);
pub(crate) static ENERGY_UNTIL: AtomicU32 = AtomicU32::new(0);

/// Console `len N`: tracks end after N bars (0: their own length), as `synth-host gen --bars N` (for checks).
pub(crate) static GEN_LEN: AtomicU32 = AtomicU32::new(0);

/// Console → the generator task (both on core 0).
pub(crate) static GEN_CMD: Signal<ThreadModeRawMutex, GenCmd> = Signal::new();

/// Stops a generated session (before a file plays).
pub(crate) async fn stop_generator() {
    if GEN_ON.load(Ordering::Relaxed) {
        GEN_CMD.signal(GenCmd::Stop);
        while GEN_ON.load(Ordering::Relaxed) {
            Timer::after_millis(2).await;
        }
    }
}

/// Core 0: stops what is playing and waits until core 1 has (so the mailbox is free).
async fn stop_track() {
    let before = GEN_STOPS.load(Ordering::Acquire);
    send(EventKind::Seq(SeqEvent::Stop));
    while GEN_STOPS.load(Ordering::Acquire) == before {
        Timer::after_millis(1).await;
    }
}

/// What `Composer::learn` asks of each factory patch (engine, filter cutoff), worked out once by `learn_patches` at
/// the generator's start: `factory_patch` takes ~3.4 KB of stack, and under the frames of a big font's track loads
/// (PLAN M8.11) it overflowed core 0's. Plain data in the PSRAM.
const PATCH_INFO_LEN: usize = 64;
#[unsafe(link_section = ".psram_bss")]
static mut PATCH_INFO: MaybeUninit<[Option<(EngineKind, f32)>; PATCH_INFO_LEN]> = MaybeUninit::uninit();

/// Fills `PATCH_INFO` (the generator task, once, before it makes a composer). Not inlined: its frame stays out of
/// the generator's.
#[inline(never)]
fn learn_patches() {
    // SAFETY: only the generator task touches PATCH_INFO; each entry is written in place (no array on the stack).
    // One patch on the stack, decoded in place (`factory_patch` took ~3.4 KB).
    let mut patch = Patch::new();
    unsafe {
        let p = addr_of_mut!(PATCH_INFO).cast::<Option<(EngineKind, f32)>>();
        for i in 0..PATCH_INFO_LEN {
            p.add(i).write(
                factory_patch_into(FACTORY, i, &mut patch)
                    .then(|| (EngineKind::of(&patch), patch.get(ids::FILTER_CUTOFF))),
            );
        }
    }
}

/// A composer for `id` that knows the factory patches (and ends after `len` bars if the console set it), written into
/// `slot` (the generator's composers in the PSRAM). Not inlined, and the composer not
/// returned through the caller's frame: `request_gen_load` held a copy (~0.8 KB) on core 0's stack under this one
/// (~1.3 KB) and `Composer::motif` (~1.9 KB), the deepest path seen when a big font's track is planned (PLAN M8.12).
/// Made on the PSRAM stack (PLAN M8.26: `Composer::new` builds it in its frame); the generator task's only.
#[inline(never)]
fn new_composer_into<'a>(slot: &'a mut MaybeUninit<Composer>, id: &TrackId) -> &'a mut Composer {
    on_big_stack(&mut || {
        let c = slot.write(Composer::new(id));
        // SAFETY: filled by `learn_patches` before the generator makes its first composer; read only by this task.
        let info = unsafe { (*addr_of!(PATCH_INFO)).assume_init_ref() };
        c.learn(|i| info.get(usize::from(i)).copied().flatten());
        match GEN_LEN.load(Ordering::Relaxed) {
            0 => {}
            n => c.end_after(n),
        }
    });
    // SAFETY: written just above.
    unsafe { slot.assume_init_mut() }
}

/// `c.next_bar(out, loads)` on the PSRAM stack (PLAN M8.26): planning a bar takes up to ~5 KB of stack
/// (`Composer::motif`, the jazz chart), more than core 0's own can spare. The generator task's only (the PSRAM is up).
#[inline(never)]
fn next_bar_big(c: &mut Composer, out: &mut Pattern, loads: &mut [Option<u8>; NUM_PARTS]) -> bool {
    let mut more = false;
    on_big_stack(&mut || more = c.next_bar(out, loads));
    more
}

/// The track after `id` in the endless session; `c` (playing `id`) glides into its tempo.
fn plan_next(endless: &mut Endless, id: &TrackId, c: &mut Composer) -> TrackId {
    let n = endless.next(id);
    c.glide_to(Composer::tempo_of(&n));
    n
}

/// Loads the patches a bar of `c` asks for, except those a part already has (the drum kit, the riser); each load's
/// font program is `c`'s choice, also for a part that keeps its patch (the kit stays, its program may change).
async fn load_patches(c: &Composer, loads: &[Option<u8>; NUM_PARTS], loaded: &mut [Option<u8>; NUM_PARTS]) {
    for (part, load) in loads.iter().enumerate() {
        if let Some(index) = *load {
            let program = c.program(part as u8, index);
            if loaded[part] != Some(index) {
                load_patch_as(part as u8, index, program).await;
                loaded[part] = Some(index);
            } else {
                set_font_program(part as u8, program);
            }
        }
    }
}

fn print_track(what: &str, id: &TrackId, c: &Composer) {
    let _ = write!(Out, "{what} ");
    let _ = id.write(&mut Out);
    let _ = write!(Out, " (bar 0 of {} at {} BPM)\r\n", c.bars(), c.bpm());
}

/// The synth engines have the playing track's part settings, patches and drum kit. Core 1 takes the mailbox's bars
/// only then (and while `SF_GEN` is clear). Through a font or the SID the generator leaves the engines
/// alone: their patch loads, part settings and kit, ~70 events and up to 4 wavetables copied from flash, landed on
/// core 1 while the font player started (core 1 at 105–133 %, an underrun at each start). If that player ends
/// mid-session, the generator sets the engines up first (`set_up_engines`), and the engines go on from there.
pub(crate) static ENGINES_SET: AtomicBool = AtomicBool::new(false);

/// Core 0: the effects' settings of `c`'s track (the effects reset at each track, kept through a font or the SID:
/// their sends reach the effects too).
fn reset_effects(c: &Composer) {
    use synth_core::params::{Scope, scope_index};
    for (part, pid, value) in c.setup() {
        if matches!(scope_index(pid), Some((Scope::Fx | Scope::Master, _))) {
            send(EventKind::SetParam { part, id: pid, value });
        }
    }
}

/// Core 0: the programs the font plays a bar's patch loads as (`c`'s choice), without loading the engines' patches;
/// `loaded` notes them as the parts' patches (a program change inside the track follows them, as with the engines).
fn font_programs(c: &Composer, loads: &[Option<u8>; NUM_PARTS], loaded: &mut [Option<u8>; NUM_PARTS]) {
    for (part, (load, done)) in loads.iter().zip(loaded.iter_mut()).enumerate() {
        if let Some(index) = *load {
            set_font_program(part as u8, c.program(part as u8, index));
            *done = Some(index);
        }
    }
}

/// Core 0: the synth engines get `c`'s track: part settings, its patches (`loads`, those of its bar 0) and drum kit,
/// paced (`send_paced`; two patches in flight at most), so that no block of core 1 takes all of it; then
/// `ENGINES_SET`.
async fn set_up_engines(c: &Composer, loads: &[Option<u8>; NUM_PARTS], loaded: &mut [Option<u8>; NUM_PARTS]) {
    let mut sent = 0;
    // One entry at a time: the whole array (208 B) held across the awaits grew the generator's task by 256 B.
    // (Temporaries in a `for` or `while let` head live through the body, so the array is made in statements.)
    let n = c.setup().len();
    for i in 0..n {
        let entry = c.setup().get(i).copied();
        if let Some((part, pid, value)) = entry {
            send_paced(EventKind::SetParam { part, id: pid, value }, &mut sent).await;
        }
    }
    *loaded = [None; NUM_PARTS];
    load_patches(c, loads, loaded).await;
    for &(pid, value) in c.kit() {
        send_paced(
            EventKind::SetParam {
                part: PART_DRUMS,
                id: pid,
                value,
            },
            &mut sent,
        )
        .await;
    }
    ENGINES_SET.store(true, Ordering::Release);
}

/// Core 0: the first track of a session: part settings, patches, the drum kit (hashed), the first bar, Start; through
/// a font or the SID (`engines` false) only the effects' settings and the font's programs. Its bar 0's patch loads go
/// to `track_loads`. Its composer is made in `slot` (PLAN M8.26: returned, it was copied twice through the
/// generator's frame, ~2.4 KB).
async fn start_track(
    id: &TrackId,
    engines: bool,
    loaded: &mut [Option<u8>; NUM_PARTS],
    track_loads: &mut [Option<u8>; NUM_PARTS],
    slot: &mut MaybeUninit<Composer>,
) {
    ENGINES_SET.store(false, Ordering::Release);
    let c = new_composer_into(slot, id);
    let mut loads = [None; NUM_PARTS];
    // SAFETY: nothing is playing and the mailbox flag is clear (after `stop_track`, or at start-up): core 1 doesn't
    // read the mailbox until we set the flag.
    next_bar_big(c, unsafe { &mut *mailbox() }, &mut loads);
    *track_loads = loads;
    *loaded = [None; NUM_PARTS];
    if engines {
        set_up_engines(c, &loads, loaded).await;
    } else {
        reset_effects(c);
        font_programs(c, &loads, loaded);
    }
    let mut hash = EventHash::new();
    for &(pid, value) in c.kit() {
        hash.event(
            0,
            &EventKind::SetParam {
                part: PART_DRUMS,
                id: pid,
                value,
            },
        );
    }
    GEN_KIT_HASH.store(hash.value(), Ordering::Release);
    // The SID set's first track (`play_gen_sid` reads them at its start; core 1 reads the kit only while
    // KIT_PENDING is set, which it isn't here).
    // SAFETY: KIT_PENDING is clear (a new session).
    unsafe { *addr_of_mut!(NEXT_KIT) = *c.kit() };
    publish_sid(c);
    MAILBOX_FULL.store(true, Ordering::Release);
    send(EventKind::Seq(SeqEvent::Start));
    print_track("gen: playing", id, c);
}

/// The track `c` plays, for the menu's status lines.
fn show_track(id: &TrackId, c: &Composer) {
    GEN_SEED.store(id.seed, Ordering::Relaxed);
    GEN_BARS.store(c.bars(), Ordering::Relaxed);
    GEN_BPM.store(c.bpm(), Ordering::Relaxed);
}

/// A new seed from the cycle counter (the moment a button or command came: random enough).
pub(crate) fn fresh_seed() -> u32 {
    mix32(cortex_m::peripheral::DWT::cycle_count() ^ embassy_time::Instant::now().as_ticks() as u32)
}

/// The generator's composers (playing, next), in the PSRAM: plain data, ~4 KB each, which made the generator's task
/// future big. The task itself (its header, with the executor's atomics) stays in SRAM: exclusive accesses don't work
/// on the PSRAM, and tasks whose futures were put there never ran (seen on the board).
#[unsafe(link_section = ".psram_bss")]
static mut GEN_COMPOSER: MaybeUninit<Option<Composer>> = MaybeUninit::uninit();
#[unsafe(link_section = ".psram_bss")]
static mut GEN_NEXT_COMPOSER: MaybeUninit<Composer> = MaybeUninit::uninit();

/// Stops a track load the SD task hasn't finished (or not begun) and waits until it has; the result is then idle.
async fn cancel_gen_load() {
    if GEN_LOAD
        .compare_exchange(LOAD_REQUESTED, LOAD_ABORTED, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        GEN_ABORT.store(true, Ordering::Release);
        while GEN_LOAD.load(Ordering::Acquire) == LOAD_BUSY {
            Timer::after_millis(2).await;
        }
    }
    GEN_LOAD.store(LOAD_IDLE, Ordering::Release);
    GEN_ABORT.store(false, Ordering::Release);
}

/// The generator through a big font (PLAN M8.11): what track `id` plays (its composer run to its end in `scratch`,
/// a bar at a time with a turn for the other tasks, the font player first, between) into `GEN_NEEDS`, then the SD task asked to load
/// that into area `area` (`GEN_FIRST`: the session's first track). Any load still running is stopped first.
async fn request_gen_load(id: &TrackId, area: u8, first: bool, scratch: &mut MaybeUninit<Composer>) {
    use synth_core::sf2::subset::Needs;
    /// An empty bar in flash, copied in place (not built on the stack: 6.9 KB).
    static EMPTY_PATTERN: Pattern = Pattern::new();
    cancel_gen_load().await;
    // SAFETY: only the generator task (this) touches GEN_NEEDS while no load is requested (cancelled just above),
    // and GEN_PATTERN always; both are plain data in the PSRAM: zeroed `Needs` is `Needs::NONE`, the pattern a copy
    // of a valid one.
    let (needs, pattern) = unsafe {
        let n = addr_of_mut!(GEN_NEEDS).cast::<Needs>();
        core::ptr::write_bytes(n, 0, 1);
        let p = addr_of_mut!(GEN_PATTERN).cast::<Pattern>();
        core::ptr::copy_nonoverlapping(&EMPTY_PATTERN, p, 1);
        (&mut *n, &mut *p)
    };
    let c = new_composer_into(scratch, id);
    let (mut loads, mut programs) = ([None; NUM_PARTS], [0u8; NUM_PARTS]);
    while next_bar_big(c, pattern, &mut loads) {
        needs.bar_with(pattern, &loads, &mut programs, |p, i| c.program(p, i));
        ring_first().await;
        embassy_futures::yield_now().await;
    }
    needs.widen();
    needs.bank0 = true;
    GEN_LOAD.store(LOAD_REQUESTED, Ordering::Release);
    SD_GEN.signal((area & 1) | if first { GEN_FIRST } else { 0 });
}

/// The first track of a session through a big font: its samples into area 0 before it starts (the console and the
/// menu show how far). A track whose samples don't fit is replaced by the next one in the chain (`id` and `endless`
/// move on). False if none could be loaded or a command came meanwhile (it is then handled as usual).
async fn first_gen_load(id: &mut TrackId, endless: &mut Endless, scratch: &mut MaybeUninit<Composer>) -> bool {
    let _ = write!(Out, "gen: loading the first track's samples from the font ...\r\n");
    ui_screen::menu_error(format_args!("loading the first track's samples ..."));
    for skip in 0..=GEN_SKIPS_MAX {
        request_gen_load(id, 0, skip == 0, scratch).await;
        let r = loop {
            match GEN_LOAD.load(Ordering::Acquire) {
                LOAD_REQUESTED | LOAD_BUSY => {
                    if GEN_CMD.signaled() {
                        cancel_gen_load().await;
                        let _ = write!(Out, "gen: loading stopped\r\n");
                        return false;
                    }
                    Timer::after_millis(20).await;
                }
                r => break r,
            }
        };
        match r {
            LOAD_DONE => return true,
            LOAD_TOO_BIG => {
                let _ = write!(Out, "gen: ");
                let _ = id.write(&mut Out);
                let _ = write!(
                    Out,
                    " needs more of the font than fits even at half rate: the next track in its chain\r\n"
                );
                *id = endless.next(id);
            }
            _ => {
                let _ = write!(
                    Out,
                    "gen: the first track's samples didn't load (the lines above say why)\r\n"
                );
                ui_screen::menu_error(format_args!("the font's samples didn't load (see the console)"));
                return false;
            }
        }
    }
    let _ = write!(Out, "gen: no track in the chain fits\r\n");
    ui_screen::menu_error(format_args!("no track fits in the PSRAM with this font"));
    false
}

/// Core 0: the composer (PLAN M7.10, M7.11). Plays an endless session (SPEC §13.11.1) one bar ahead: when a track's
/// bars are done, the next track's bar 0 follows directly (patches loaded in the outro's drums-only bars, its kit
/// applied by core 1 at that bar, the tempo gliding into it). The buttons steer it (§13.11.2).
#[embassy_executor::task]
pub(crate) async fn generator() {
    learn_patches();
    // SAFETY: only this task touches these, and it is spawned only once the PSRAM is up (PLAN M8.13).
    let (composer, nc_slot) = unsafe {
        (
            (*addr_of_mut!(GEN_COMPOSER)).write(None),
            &mut *addr_of_mut!(GEN_NEXT_COMPOSER),
        )
    };
    let mut id = TrackId::parse("g3").unwrap_or(TrackId {
        version: 1,
        style: synth_core::generative::style::StyleId::House,
        seed: 0,
        mood: Default::default(),
        meter: synth_core::generative::style::Meter::Four4,
    });
    let mut endless = Endless::new(id.mood);
    let mut next: Option<TrackId> = None;
    let mut loaded = [None; NUM_PARTS];
    // The playing track's bar-0 patch loads (for `set_up_engines` when a font's or SID's player ends mid-session).
    let mut track_loads = [None; NUM_PARTS];
    // Bars queued since Start, and the track changes seen.
    // 1/16 steps written since Start (bars of 16, or 12 in 3/4 and 6/8): where the next track's bar 0 falls.
    let mut steps = 0u32;
    let mut changes = GEN_CHANGES.load(Ordering::Acquire);
    // The id and bar count of the track that starts at the next change (printed when it does).
    let mut coming: Option<(TrackId, u32, u32)> = None;
    // Through a big font (PLAN M8.11): the area playing, the track whose samples go into the other one, the next
    // track asked for by a button (started once its samples are in), tracks skipped as too big and loads failed in
    // a row, and whether the last bar is being played again while the next track's samples still load.
    let (mut big, mut cur_area, mut loading) = (false, 0u8, None::<TrackId>);
    let (mut end_when_ready, mut skips, mut fails, mut waiting) = (false, 0u32, 0u32, false);
    loop {
        if let Some(cmd) = GEN_CMD.try_take() {
            match cmd {
                GenCmd::Play(new) => {
                    // The playing track stops first, then a file or the generator's own font/SID player (one thing
                    // drives the parts at a time), as `GenCmd::Stop` does. This order matters: the
                    // font's or SID's player clears SF_GEN as it ends, and core 1's sequencer, still started, then
                    // took the bar waiting in the mailbox and played it on the engines until the Stop came, with
                    // every part's notes in one block (core 1 at 104 %, underruns).
                    if composer.is_some() {
                        stop_track().await;
                    }
                    if MIDI_PLAYING.load(Ordering::Acquire) {
                        stop_files().await;
                    }
                    KIT_PENDING.store(false, Ordering::Release);
                    id = new;
                    endless = Endless::new(id.mood);
                    store_home(id.mood);
                    // The SID set first (PLAN M9.3), else the font when wanted and loaded.
                    let sid = SID_GEN_WANT.load(Ordering::Relaxed);
                    let want = SF_GEN_WANT.load(Ordering::Relaxed) && !sid;
                    let big_font = want && SF_BIG.load(Ordering::Acquire);
                    let sf = big_font || (want && SF_LEN.load(Ordering::Acquire) > 0);
                    // A big font: each track's samples loaded for it, the first one's now (PLAN M8.11).
                    (big, cur_area, loading) = (false, 0, None);
                    (end_when_ready, skips, fails, waiting) = (false, 0, 0, false);
                    cancel_gen_load().await;
                    GEN_SWAP.store(0, Ordering::Release);
                    GEN_AREA_START.store(NO_AREA, Ordering::Release);
                    if big_font {
                        GEN_AREA_LEN[0].store(0, Ordering::Release);
                        GEN_AREA_LEN[1].store(0, Ordering::Release);
                        if !Apart(first_gen_load(&mut id, &mut endless, nc_slot)).await {
                            *composer = None;
                            GEN_ON.store(false, Ordering::Relaxed);
                            continue;
                        }
                        GEN_LOAD.store(LOAD_IDLE, Ordering::Release);
                        GEN_AREA_START.store(0, Ordering::Release);
                        big = true;
                    }
                    SF_GEN.store(sf || sid, Ordering::Release);
                    SID_GEN.store(sid, Ordering::Release);
                    SF_GEN_PENDING.store(0, Ordering::Release);
                    Apart(start_track(&id, !(sf || sid), &mut loaded, &mut track_loads, nc_slot)).await;
                    if sid {
                        PLAY_CMD.signal(PlayCmd::SidGen);
                    } else if sf {
                        PLAY_CMD.signal(PlayCmd::SfGen);
                    }
                    // SAFETY: `start_track` wrote the slot; moved out once, it is written again before its next use.
                    let c = composer.insert(unsafe { nc_slot.assume_init_read() });
                    next = Some(plan_next(&mut endless, &id, c));
                    show_track(&id, c);
                    GEN_ON.store(true, Ordering::Relaxed);
                    // Its drums on the kit, if wanted (PLAN M8.33): the synth engines only.
                    drums::gen_started(!(sf || sid));
                    steps = composer.as_ref().map_or(16, |c| u32::from(c.steps_per_bar()));
                    coming = None;
                    changes = GEN_CHANGES.load(Ordering::Acquire);
                }
                GenCmd::Stop => {
                    if big {
                        cancel_gen_load().await;
                        big = false;
                    }
                    if composer.take().is_some() {
                        stop_track().await;
                    }
                    if SF_GEN.swap(false, Ordering::AcqRel) {
                        stop_files().await;
                    }
                    KIT_PENDING.store(false, Ordering::Release);
                    GEN_ON.store(false, Ordering::Relaxed);
                    let _ = write!(Out, "gen: stopped\r\n");
                }
                GenCmd::NewTrack(seed) => {
                    if let Some(c) = composer.as_mut() {
                        let mut n = id;
                        n.seed = seed;
                        n.mood = endless.home();
                        next = Some(n);
                        // Through a big font: once its samples are in (the current track goes on meanwhile).
                        if big {
                            end_when_ready = true;
                        } else {
                            c.end_after(0);
                        }
                        let _ = write!(Out, "gen: new track at the next bar: ");
                        let _ = n.write(&mut Out);
                        let _ = write!(Out, "\r\n");
                    } else {
                        let mut n = id;
                        n.seed = seed;
                        GEN_CMD.signal(GenCmd::Play(n));
                    }
                }
                GenCmd::NextSection => {
                    if let Some(c) = composer.as_mut() {
                        c.skip_section();
                        let _ = write!(Out, "gen: next section\r\n");
                    }
                }
                GenCmd::NextStyle => {
                    use synth_core::generative::style::StyleId;
                    let i = StyleId::ALL.iter().position(|&s| s == id.style).unwrap_or(0);
                    let k = (i + 1) % StyleId::ALL.len();
                    let style = StyleId::ALL.get(k).copied().unwrap_or(StyleId::House);
                    STYLE_PICK.store(k as u8, Ordering::Relaxed);
                    // The home mood stays, but the tempo range becomes the new style's own.
                    let mut home = endless.home();
                    (home.tempo_min, home.tempo_max) = (0, 0);
                    endless.set_home(home);
                    store_home(home);
                    let n = TrackId {
                        version: id.version,
                        style,
                        seed: fresh_seed(),
                        mood: home,
                        meter: synth_core::generative::style::Meter::Four4,
                    };
                    ENERGY_SHOWN.store(k as u8, Ordering::Relaxed);
                    SHOW_KIND.store(1, Ordering::Relaxed);
                    ENERGY_UNTIL.store(
                        embassy_time::Instant::now().as_millis() as u32 + 1000,
                        Ordering::Relaxed,
                    );
                    if let Some(c) = composer.as_mut() {
                        next = Some(n);
                        if big {
                            end_when_ready = true;
                        } else {
                            c.end_after(0);
                        }
                        let _ = write!(Out, "gen: next style at the next bar: ");
                        let _ = n.write(&mut Out);
                        let _ = write!(Out, "\r\n");
                    } else {
                        GEN_CMD.signal(GenCmd::Play(n));
                    }
                }
                GenCmd::Energy => {
                    let mut home = endless.home();
                    home.energy = if home.energy >= 100 {
                        20
                    } else {
                        (home.energy + 20).min(100)
                    };
                    endless.set_home(home);
                    store_home(home);
                    ENERGY_SHOWN.store(home.energy, Ordering::Relaxed);
                    SHOW_KIND.store(0, Ordering::Relaxed);
                    ENERGY_UNTIL.store(
                        embassy_time::Instant::now().as_millis() as u32 + 1000,
                        Ordering::Relaxed,
                    );
                    if let Some(c) = composer.as_mut() {
                        c.set_energy(home.energy);
                    }
                    let _ = write!(Out, "gen: energy {}\r\n", home.energy);
                }
                GenCmd::SetStyle(style) => {
                    use synth_core::generative::style::StyleId;
                    let k = StyleId::ALL.iter().position(|&s| s == style).unwrap_or(0);
                    STYLE_PICK.store(k as u8, Ordering::Relaxed);
                    // The track planned next takes it (the endless session keeps a track's style).
                    if let (Some(c), Some(n)) = (composer.as_mut(), next.as_mut()) {
                        n.style = style;
                        c.glide_to(Composer::tempo_of(n));
                    }
                    let _ = write!(Out, "gen: style {} from the next track\r\n", style.key());
                }
                GenCmd::SetMood(mood) => {
                    endless.set_home(mood);
                    store_home(mood);
                    if let (Some(c), Some(n)) = (composer.as_mut(), next.as_mut()) {
                        n.mood = mood;
                        c.glide_to(Composer::tempo_of(n));
                    }
                    let _ = write!(
                        Out,
                        "gen: home mood e={} d={} n={} c={} from the next track\r\n",
                        mood.energy, mood.darkness, mood.density, mood.chaos
                    );
                }
            }
        }
        // A track change happened on core 1 (at the next track's bar 0).
        let now_changes = GEN_CHANGES.load(Ordering::Acquire);
        if now_changes != changes {
            changes = now_changes;
            let h = GEN_LAST_HASH.load(Ordering::Relaxed);
            let _ = write!(Out, "gen: track over, hash {h:08x}\r\n");
            if let Some((cid, cbars, cbpm)) = coming.take() {
                GEN_SEED.store(cid.seed, Ordering::Relaxed);
                GEN_BARS.store(cbars, Ordering::Relaxed);
                GEN_BPM.store(cbpm, Ordering::Relaxed);
                let _ = write!(Out, "track ");
                let _ = cid.write(&mut Out);
                let _ = write!(Out, " (bar 0 of {cbars} at {cbpm} BPM)\r\n");
            }
        }
        // Through a big font: the next track's samples load into the area not playing, while this one plays.
        if big && !SF_GEN.load(Ordering::Acquire) {
            // The font player was stopped (another file, `sf`): the engines go on, and nothing more is loaded.
            cancel_gen_load().await;
            big = false;
            let _ = write!(Out, "gen: no longer through the font\r\n");
        }
        // The font's or SID's player ended mid-session (another file, `sf`, no font): the engines get the playing
        // track's settings, patches and kit before core 1 plays its bars on them (`ENGINES_SET`). Not while a font
        // is asked for or the built-in one is copied (`FONT_LOADING`): the track holds, silent, until it is in.
        if !ENGINES_SET.load(Ordering::Acquire)
            && !SF_GEN.load(Ordering::Acquire)
            && !FONT_LOADING.load(Ordering::Acquire)
            && let Some(c) = composer.as_ref()
        {
            Apart(set_up_engines(c, &track_loads, &mut loaded)).await;
            let _ = write!(Out, "gen: the synth engines play on\r\n");
        }
        if big
            && let (Some(c), Some(n)) = (composer.as_mut(), next)
            && GEN_SWAP.load(Ordering::Acquire) == 0
        {
            if loading != Some(n) {
                request_gen_load(&n, cur_area ^ 1, false, nc_slot).await;
                loading = Some(n);
            } else {
                match GEN_LOAD.load(Ordering::Acquire) {
                    LOAD_DONE => {
                        (skips, fails) = (0, 0);
                        if end_when_ready {
                            end_when_ready = false;
                            c.end_after(0);
                        }
                    }
                    LOAD_TOO_BIG => {
                        GEN_LOAD.store(LOAD_IDLE, Ordering::Release);
                        let _ = write!(Out, "gen: ");
                        let _ = n.write(&mut Out);
                        let _ = write!(Out, " needs more of the font than fits even at half rate: ");
                        skips += 1;
                        if skips > GEN_SKIPS_MAX {
                            let _ = write!(Out, "no track in the chain fits, stopping\r\n");
                            ui_screen::menu_error(format_args!("no track fits in the PSRAM with this font"));
                            GEN_CMD.signal(GenCmd::Stop);
                        } else {
                            // The next one in the chain instead (the PC's `gen --sf` does the same).
                            let n2 = endless.next(&n);
                            c.glide_to(Composer::tempo_of(&n2));
                            next = Some(n2);
                            let _ = write!(Out, "the next one in its chain\r\n");
                        }
                    }
                    LOAD_FAILED => {
                        GEN_LOAD.store(LOAD_IDLE, Ordering::Release);
                        fails += 1;
                        if fails >= 3 {
                            let _ = write!(Out, "gen: the next track's samples didn't load, stopping\r\n");
                            ui_screen::menu_error(format_args!("the font's samples didn't load (see the console)"));
                            GEN_CMD.signal(GenCmd::Stop);
                        } else {
                            // Again.
                            loading = None;
                        }
                    }
                    LOAD_ABORTED | LOAD_IDLE => loading = None,
                    _ => {}
                }
            }
        }
        if let Some(c) = composer.as_mut()
            && !MAILBOX_FULL.load(Ordering::Acquire)
        {
            let mut loads = [None; NUM_PARTS];
            // SAFETY: the flag is clear, so core 1 isn't reading the mailbox (see MAILBOX).
            let mailbox = unsafe { &mut *mailbox() };
            if next_bar_big(c, mailbox, &mut loads) {
                // A program change inside a track (cutup's part 6 per section, PLAN M9.4) on a part that keeps its
                // patch: the font program goes with this bar (the font player applies it where the bar starts).
                for (part, load) in loads.iter().enumerate() {
                    if let Some(index) = *load
                        && loaded[part] == Some(index)
                    {
                        set_font_program(part as u8, c.program(part as u8, index));
                    }
                }
                MAILBOX_FULL.store(true, Ordering::Release);
                steps += u32::from(mailbox.steps_per_bar);
            } else if let Some(n) = next
                && !KIT_PENDING.load(Ordering::Acquire)
                && (!big
                    || (GEN_SWAP.load(Ordering::Acquire) == 0
                        && loading == Some(n)
                        && GEN_LOAD.load(Ordering::Acquire) == LOAD_DONE))
            {
                // The next track: its settings and patches now (the outro's last bars are drums only), its kit at
                // its bar 0 (core 1).
                GEN_LAST_SEED.store(id.seed, Ordering::Relaxed);
                id = n;
                let nc = new_composer_into(nc_slot, &id);
                next = Some(plan_next(&mut endless, &id, nc));
                // Through a font or the SID: only the effects' settings and the font's programs (`ENGINES_SET`).
                let engines = ENGINES_SET.load(Ordering::Acquire);
                if engines {
                    for (part, pid, value) in nc.setup() {
                        send(EventKind::SetParam { part, id: pid, value });
                    }
                } else {
                    reset_effects(nc);
                }
                next_bar_big(nc, mailbox, &mut loads);
                track_loads = loads;
                if engines {
                    Apart(load_patches(nc, &loads, &mut loaded)).await;
                } else {
                    font_programs(nc, &loads, &mut loaded);
                }
                // SAFETY: KIT_PENDING is clear, so core 1 isn't reading the kit.
                unsafe { *addr_of_mut!(NEXT_KIT) = *nc.kit() };
                publish_sid(nc);
                KIT_STEP.store(steps, Ordering::Relaxed);
                if big {
                    // `play_gen_sf2` moves to the other area at that bar; the next load waits until it has.
                    cur_area ^= 1;
                    GEN_SWAP.store(cur_area + 1, Ordering::Release);
                    GEN_LOAD.store(LOAD_IDLE, Ordering::Release);
                    loading = None;
                    if waiting {
                        let _ = write!(Out, "gen: the next track's samples are in\r\n");
                        waiting = false;
                    }
                }
                KIT_PENDING.store(true, Ordering::Release);
                MAILBOX_FULL.store(true, Ordering::Release);
                steps += u32::from(mailbox.steps_per_bar);
                coming = Some((id, nc.bars(), nc.bpm()));
                // SAFETY: `nc` was written just above; moved out once, the slot is written again before its next use.
                *c = unsafe { nc_slot.assume_init_read() };
            } else if big && next.is_some() && !KIT_PENDING.load(Ordering::Acquire) {
                // The next track's samples aren't in yet: this track's last bar again (it is still in the mailbox;
                // the outro's last bars are drums only), until they are. The audio never waits for the card.
                MAILBOX_FULL.store(true, Ordering::Release);
                steps += u32::from(mailbox.steps_per_bar);
                if !waiting {
                    let _ = write!(
                        Out,
                        "gen: the next track's samples are still loading: its last bar again\r\n"
                    );
                    waiting = true;
                }
            }
        }
        Timer::after_millis(5).await;
    }
}

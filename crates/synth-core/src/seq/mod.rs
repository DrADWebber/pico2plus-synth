// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The step sequencer (SPEC §13.3, §13.5, REQ GEN-2, GEN-4): plays `Pattern`s against the `Clock` and turns their
//! steps into events, sample-accurate (each event carries its frame in the block). The synth owns one and runs it
//! at the start of every block (`Synth::begin_block`).

pub mod clock;
pub mod hash;
pub mod pattern;

use clock::{BAR_TICKS, Clock, PPQN, STEP_TICKS};
use hash::mix32;
use pattern::{ACCENT, LaneCurve, NO_INTERVAL, Pattern, TIE};

use crate::BLOCK;
use crate::event::{ClockEvent, EventKind, Target};
use crate::params;

/// Control messages to the sequencer (`EventKind::Seq`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeqEvent {
    Start,
    Stop,
    Continue,
    /// 1/100 BPM, from the next 1/16 step.
    Tempo(u32),
    /// ‰, 500 straight … 750.
    Swing(u16),
    /// A bit per track: muted.
    Mute(u16),
    /// MIDI song position (1/16 notes).
    SongPos(u16),
}

/// What the sequencer tells its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeqOut {
    Beat {
        bar: u32,
        beat: u8,
    },
    NeedPattern,
    /// MIDI clock (24 per quarter note) at this frame of the block, while `clock_out` is on (SPEC §13.3).
    MidiClock(u8),
    MidiStart,
    MidiStop,
    MidiContinue,
}

/// Internal ticks per MIDI clock (960 / 24).
pub const MIDI_CLOCK_TICKS: u64 = 40;

/// Events per block (more wait for the next block, at frame 0).
pub const MAX_OUT: usize = 64;
const MAX_PENDING_OFFS: usize = 32;
const MAX_DEFERRED: usize = 192;
const MAX_SEQ_OUT: usize = 16;
/// Lanes update every 8 blocks (5.3 ms).
const LANE_BLOCKS: u32 = 8;
const NO_TRACK: u8 = 0xFF;

#[derive(Clone, Copy, Debug)]
struct PendingOff {
    sample: u64,
    part: u8,
    note: u8,
    /// A tied note's track: its off moves to just after the track's next note-on.
    tie: u8,
}

/// A block's events before sorting (on the audio core's stack: kept small).
const MAX_TIMED: usize = 128;
type Timeline = heapless::Vec<Timed, MAX_TIMED>;

/// A block's working list of events, for [`Sequencer::run_block_in`].
pub struct Scratch {
    timed: Timeline,
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Scratch {
    pub const fn new() -> Self {
        Scratch { timed: Timeline::new() }
    }
}

/// One event of a block, before sorting: when, and the order among events at the same sample.
#[derive(Clone, Copy, Debug)]
struct Timed {
    sample: u64,
    order: u16,
    kind: EventKind,
}

pub struct Sequencer {
    clock: Clock,
    current: Pattern,
    next: Pattern,
    has_current: bool,
    has_next: bool,
    /// Tick at which the current pattern started.
    pattern_tick: u64,
    /// The pattern's bar count since Start (for probability and `Beat`).
    bar: u32,
    running: bool,
    /// First sample of the next block, since Start.
    now: u64,
    /// The next tick to look at: everything before it has been played.
    cursor: u64,
    mutes: u16,
    pending_tempo: Option<u32>,
    offs: heapless::Vec<PendingOff, MAX_PENDING_OFFS>,
    deferred: heapless::Vec<EventKind, MAX_DEFERRED>,
    out: heapless::Vec<(u8, EventKind), MAX_OUT>,
    seq_out: heapless::Deque<SeqOut, MAX_SEQ_OUT>,
    asked: bool,
    clock_out: bool,
    /// Following MIDI clock (SPEC §13.3): the external clocks counted since Start, the sample of the last one, the
    /// last 24 intervals (samples), and a Start/Continue waiting for the next clock.
    follow: bool,
    ext_count: u64,
    ext_last: Option<u64>,
    ext_intervals: [u32; 24],
    ext_n: usize,
    ext_pending: Option<ClockEvent>,
    blocks: u32,
    lane_last: [f32; pattern::MAX_LANES],
}

impl Default for Sequencer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sequencer {
    pub const fn new() -> Self {
        Sequencer {
            clock: Clock::new(),
            current: Pattern::new(),
            next: Pattern::new(),
            has_current: false,
            has_next: false,
            pattern_tick: 0,
            bar: 0,
            running: false,
            now: 0,
            cursor: 0,
            mutes: 0,
            pending_tempo: None,
            offs: heapless::Vec::new(),
            deferred: heapless::Vec::new(),
            out: heapless::Vec::new(),
            seq_out: heapless::Deque::new(),
            asked: false,
            clock_out: false,
            follow: false,
            ext_count: 0,
            ext_last: None,
            ext_intervals: [0; 24],
            ext_n: 0,
            ext_pending: None,
            blocks: 0,
            lane_last: [f32::NAN; pattern::MAX_LANES],
        }
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Send MIDI clock and start/stop/continue (`take_out`).
    pub fn set_clock_out(&mut self, on: bool) {
        self.clock_out = on;
    }

    /// Follow incoming MIDI clock instead of the internal tempo.
    pub fn set_follow(&mut self, on: bool) {
        self.follow = on;
    }

    /// Incoming MIDI clock (`EventKind::Clock`), applied at the start of the next block. Ignored unless following.
    /// Start and Continue wait for the next clock (MIDI's rule); Stop stops now.
    pub fn midi_clock(&mut self, c: ClockEvent) {
        if !self.follow {
            return;
        }
        match c {
            ClockEvent::Start | ClockEvent::Continue => self.ext_pending = Some(c),
            ClockEvent::Stop => self.handle(SeqEvent::Stop),
            ClockEvent::Tick => {
                let now = self.now;
                if let Some(last) = self.ext_last {
                    // Tempo: the mean of the last 24 intervals; BPM·100 = 48,000·60·100 / (24 · mean).
                    self.ext_intervals[self.ext_n % 24] = (now - last).min(u64::from(u32::MAX)) as u32;
                    self.ext_n += 1;
                    let n = self.ext_n.min(24);
                    let mean = self.ext_intervals[..n].iter().map(|&x| u64::from(x)).sum::<u64>() / n as u64;
                    if let Some(bpm) = (288_000_000 / 24 + mean / 2).checked_div(mean) {
                        self.clock.set_tempo(bpm.min(u64::from(u32::MAX)) as u32, self.cursor);
                    }
                }
                self.ext_last = Some(now);
                match self.ext_pending.take() {
                    Some(ClockEvent::Start) => {
                        self.handle(SeqEvent::Start);
                        self.ext_count = 0;
                    }
                    Some(_) => {
                        self.handle(SeqEvent::Continue);
                        self.ext_count = self.cursor / MIDI_CLOCK_TICKS;
                    }
                    None if self.running => {
                        self.ext_count += 1;
                        // Re-anchor: this clock is tick ext_count · 40, now. A lag means skipped ticks are played
                        // at once (the cursor catches up); never skipped.
                        let t = self.ext_count * MIDI_CLOCK_TICKS;
                        self.clock.anchor(t.max(self.cursor), now);
                    }
                    None => {}
                }
            }
        }
    }

    fn out(&mut self, o: SeqOut) {
        let _ = self.seq_out.push_back(o);
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// The first sample of the next block (since the sequencer was made; the clock's samples count the same way).
    pub fn now(&self) -> u64 {
        self.now
    }

    /// The marker of the pattern playing (section, energy, …: SPEC §13.11.2's lights); `None` before the first.
    pub fn marker(&self) -> Option<&pattern::Marker> {
        self.has_current.then_some(&self.current.marker)
    }

    /// The `next` slot is free: a pattern for after the current one is welcome.
    pub fn wants_pattern(&self) -> bool {
        !self.has_next
    }

    /// Copies `p` into the `next` slot (it plays when the current pattern ends, or at once if none is playing).
    /// `false` if the slot is full.
    pub fn submit(&mut self, p: &Pattern) -> bool {
        if self.has_next {
            return false;
        }
        self.next.copy_from(p);
        self.has_next = true;
        self.asked = false;
        true
    }

    /// The grid editor (SPEC §16.9, PLAN M8.32): `p` replaces the pattern playing from the first tick not yet played,
    /// so no step already played is played again and none still to come is lost. The pattern keeps its start; one now
    /// shorter than what has played of it goes on as if it had always had its new length (its start moves on by whole
    /// lengths: the bars stay where they were). `p`'s tempo, swing and loads are not applied (they belong to a
    /// pattern's start). `false` (nothing done) when no pattern is playing.
    pub fn edit(&mut self, p: &Pattern) -> bool {
        if !self.has_current {
            return false;
        }
        self.current.copy_from(p);
        let len = self.current.length_ticks().max(1);
        let played = self.cursor.saturating_sub(self.pattern_tick);
        if played > len {
            self.pattern_tick += played / len * len;
        }
        true
    }

    /// `p` in place of the pattern waiting to play next (the editor's pattern when it comes round again, or before
    /// a start). `false` when none waits.
    pub fn edit_next(&mut self, p: &Pattern) -> bool {
        if !self.has_next {
            return false;
        }
        self.next.copy_from(p);
        true
    }

    /// The pattern playing: its first tick and its length in ticks (`None` before the first).
    pub fn pattern_span(&self) -> Option<(u64, u64)> {
        self.has_current
            .then(|| (self.pattern_tick, self.current.length_ticks()))
    }

    /// The length in ticks of the pattern waiting to play next (`None`: none waits).
    pub fn next_len(&self) -> Option<u64> {
        self.has_next.then(|| self.next.length_ticks())
    }

    pub fn take_out(&mut self) -> Option<SeqOut> {
        self.seq_out.pop_front()
    }

    /// The events of the last block, with their frames.
    pub fn last_events(&self) -> &[(u8, EventKind)] {
        &self.out
    }

    pub fn handle(&mut self, ev: SeqEvent) {
        match ev {
            SeqEvent::Start => {
                if self.clock_out {
                    self.out(SeqOut::MidiStart);
                }
                self.running = true;
                self.clock.anchor(0, self.now);
                // Lanes update every LANE_BLOCKS blocks from Start, not from power-up: the same events (and event
                // hash) however long the sequencer idled first (the board vs `synth-host gen`).
                self.blocks = 0;
                self.cursor = 0;
                self.pattern_tick = 0;
                self.bar = 0;
                if self.has_next {
                    self.has_current = false;
                }
            }
            SeqEvent::Stop => {
                if self.clock_out && self.running {
                    self.out(SeqOut::MidiStop);
                }
                self.running = false;
                // A queued pattern belongs to what was playing: the next Start begins with what is submitted then.
                self.has_next = false;
                self.has_current = false;
                // Every sounding note ends now.
                while let Some(o) = self.offs.pop() {
                    let _ = self.deferred.push(note_off(o.part, o.note));
                }
            }
            SeqEvent::Continue => {
                if self.clock_out {
                    self.out(SeqOut::MidiContinue);
                }
                self.running = true;
                self.clock.anchor(self.cursor, self.now);
            }
            SeqEvent::Tempo(t) => self.pending_tempo = Some(t),
            SeqEvent::Swing(s) => self.clock.set_swing(s),
            SeqEvent::Mute(m) => self.mutes = m,
            SeqEvent::SongPos(p) => {
                self.cursor = u64::from(p) * u64::from(STEP_TICKS);
                self.clock.anchor(self.cursor, self.now);
            }
        }
    }

    /// One block: the events that fall in it go to `last_events`, each with its frame. Its working list (~4 KB) is
    /// on the stack; [`run_block_in`](Self::run_block_in) takes one from the caller.
    pub fn run_block(&mut self) {
        let mut scratch = Scratch::new();
        self.run_block_in(&mut scratch);
    }

    /// [`run_block`](Self::run_block) with the block's working list in `scratch` (core 0, whose stack is too small
    /// for it, keeps one in the PSRAM: PLAN M8.11).
    pub fn run_block_in(&mut self, scratch: &mut Scratch) {
        let timed = &mut scratch.timed;
        timed.clear();
        self.out.clear();
        self.blocks = self.blocks.wrapping_add(1);
        // Events that didn't fit last time, first.
        let mut kept = 0;
        for i in 0..self.deferred.len() {
            if self.out.is_full() {
                break;
            }
            let _ = self.out.push((0, self.deferred[i]));
            kept = i + 1;
        }
        self.drain_deferred(kept);
        let start = self.now;
        let end = start + BLOCK as u64;
        self.now = end;
        if self.running {
            self.play(start, end, timed);
        }
        // Note-offs due in this block (after the steps: a tie may have just moved one into it).
        let mut i = 0;
        while i < self.offs.len() {
            if self.offs[i].sample < end {
                let o = self.offs.swap_remove(i);
                self.emit(timed, o.sample.max(start), 0, note_off(o.part, o.note));
            } else {
                i += 1;
            }
        }
        // In time order; equal samples keep the order they were made in (offs, then tracks in order).
        // An insertion sort, in place: the list is short (a block's events), and `sort_unstable` takes ~1.5 KB of
        // stack for scratch, too much for core 0 (PLAN M8.11). Stable, so equal keys keep their order too.
        for i in 1..timed.len() {
            let mut j = i;
            while j > 0 && (timed[j - 1].sample, timed[j - 1].order) > (timed[j].sample, timed[j].order) {
                timed.swap(j - 1, j);
                j -= 1;
            }
        }
        for t in timed.iter() {
            let frame = (t.sample.saturating_sub(start)).min(BLOCK as u64 - 1) as u8;
            if self.out.push((frame, t.kind)).is_err() {
                let _ = self.deferred.push(t.kind);
            }
        }
    }

    /// Adds an event to the block's list; if the list is full it waits for the next block (frame 0), never lost.
    fn emit(&mut self, timed: &mut Timeline, sample: u64, order: u16, kind: EventKind) {
        if timed.push(Timed { sample, order, kind }).is_err() {
            let _ = self.deferred.push(kind);
        }
    }

    /// Drops the first `n` deferred events (in place; nothing to do when there are none, the usual case).
    fn drain_deferred(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        let len = self.deferred.len();
        self.deferred.copy_within(n.min(len).., 0);
        self.deferred.truncate(len - n.min(len));
    }

    /// The steps whose ticks fall in samples `start..end`.
    fn play(&mut self, start: u64, end: u64, timed: &mut Timeline) {
        let mut last_tick = self.clock.tick_at(end - 1);
        // Following: never more than one MIDI clock ahead of the last one received (it waits for the next).
        if self.follow {
            last_tick = last_tick.min((self.ext_count + 1) * MIDI_CLOCK_TICKS - 1);
        }
        // Tempo from the console/MIDI: at the next 1/16 step.
        if let Some(t) = self.pending_tempo {
            let step = self.cursor.div_ceil(u64::from(STEP_TICKS)) * u64::from(STEP_TICKS);
            if step <= last_tick {
                self.clock.set_tempo(t, step);
                self.pending_tempo = None;
            }
        }
        let mut last_tick = self.clock.tick_at(end - 1);
        if self.follow {
            last_tick = last_tick.min((self.ext_count + 1) * MIDI_CLOCK_TICKS - 1);
        }
        let mut order: u16 = 1;
        while self.cursor <= last_tick {
            // Pattern boundaries inside the window.
            if !self.has_current || self.cursor >= self.pattern_tick + self.current.length_ticks() {
                self.next_pattern(timed, &mut order);
            }
            let pattern_end = self.pattern_tick + self.current.length_ticks();
            let upto = last_tick.min(pattern_end - 1);
            // MIDI clock: every 40th tick, at its frame.
            if self.clock_out {
                let mut t = self.cursor.div_ceil(MIDI_CLOCK_TICKS) * MIDI_CLOCK_TICKS;
                while t <= upto {
                    let frame = self.clock.sample_of(t).saturating_sub(start).min(BLOCK as u64 - 1) as u8;
                    self.out(SeqOut::MidiClock(frame));
                    t += MIDI_CLOCK_TICKS;
                }
            }
            self.beats(self.cursor, upto);
            self.steps(self.cursor, upto, timed, &mut order);
            self.cursor = upto + 1;
        }
        // Lanes, every 8 blocks.
        if self.blocks.is_multiple_of(LANE_BLOCKS) && self.has_current {
            self.lanes(start, timed);
        }
        if !self.has_next && !self.asked {
            self.asked = true;
            let _ = self.seq_out.push_back(SeqOut::NeedPattern);
        }
    }

    fn next_pattern(&mut self, timed: &mut Timeline, order: &mut u16) {
        let start = if self.has_current {
            self.bar = self.bar.wrapping_add(u32::from(self.current.bars.clamp(1, 4)));
            self.pattern_tick + self.current.length_ticks()
        } else {
            self.cursor
        };
        self.pattern_tick = start;
        if self.has_next {
            // A swap, not `current = next`: that may copy the 6.9 KB pattern through the stack (core 0 runs a
            // sequencer too, PLAN M8.11, with a 6.6 KB stack). `next` is stale afterwards (has_next is false).
            core::mem::swap(&mut self.current, &mut self.next);
            self.has_next = false;
            self.has_current = true;
            self.lane_last = [f32::NAN; pattern::MAX_LANES];
            if self.current.bpm_centi != 0 {
                self.clock.set_tempo(self.current.bpm_centi, start);
            }
            if self.current.swing_permille != 0 {
                self.clock.set_swing(self.current.swing_permille);
            }
            let at = self.clock.sample_of(start);
            for p in 0..8u8 {
                if self.current.loads & (1 << p) != 0 {
                    self.emit(
                        timed,
                        at,
                        0,
                        EventKind::LoadPatch {
                            part: p,
                            patch: crate::event::PatchRef(p),
                        },
                    );
                }
            }
            *order = order.wrapping_add(1);
        }
        // No new pattern: the current one repeats (or, before the first, nothing plays).
    }

    /// The beats (for the lights) in ticks `from..=to`: the pattern's meter (SPEC §13.15.3), counted from its start.
    fn beats(&mut self, from: u64, to: u64) {
        let (q, bar_ticks) = if self.has_current {
            (self.current.beat_ticks(), self.current.bar_ticks())
        } else {
            (u64::from(PPQN), u64::from(BAR_TICKS))
        };
        let base = self.pattern_tick.min(from);
        let mut b = base + div_ceil64(from - base, q) * q;
        while b <= to {
            let in_pattern = b.saturating_sub(self.pattern_tick);
            let bar = self.bar + div64(in_pattern, bar_ticks) as u32;
            let beat = div64(rem64(in_pattern, bar_ticks), q) as u8;
            let _ = self.seq_out.push_back(SeqOut::Beat { bar, beat });
            b += q;
        }
    }

    /// The note-ons (and their offs, locks) of steps starting at ticks `from..=to`, all in the current pattern.
    fn steps(&mut self, from: u64, to: u64, timed: &mut Timeline, order: &mut u16) {
        if !self.has_current {
            return;
        }
        let swing = u64::from(self.clock.swing_ticks());
        let base = self.pattern_tick;
        let length = self.current.length_ticks();
        for ti in 0..usize::from(self.current.n_tracks).min(pattern::MAX_TRACKS) {
            // The track's settings only, and below each step as it is reached (a copy of a few bytes): the loop adds
            // note-offs to `self` while it reads the track. A copy of the whole track (516 bytes, ~4 KB a block for a
            // drummed style) took core 0 ~6 % of every block where the sequencer lives in the PSRAM (PLAN M9.1).
            let Some(track) = self.current.tracks.get(ti) else {
                continue;
            };
            let (part, step_div, mute) = (track.part, track.div, track.mute);
            if mute || self.mutes & (1 << ti) != 0 {
                continue;
            }
            let div = u64::from(step_div.ticks());
            let len = u64::from(track.len.max(1));
            // The steps whose (swung, offset) start can fall in from..=to: offsets move a step by up to 254 ticks,
            // swing by up to 120.
            let n_steps = div64(length, div);
            // (A ratchet's hits reach up to one step further.)
            let k_from = div64(from.saturating_sub(base + 254 + 120 + div), div);
            let k_to = (div64(to - base + 254, div) + 1).min(n_steps);
            for k in k_from..k_to {
                let Some(&step) = self
                    .current
                    .tracks
                    .get(ti)
                    .and_then(|t| t.steps.get(rem64(k, len) as usize))
                else {
                    continue;
                };
                let release = step.is_rest() && step.flags & TIE != 0;
                if step.is_rest() && !release {
                    continue;
                }
                let swung = if step_div == pattern::StepDiv::Sixteenth && k % 2 == 1 {
                    swing
                } else {
                    0
                };
                let t = (base + k * div + swung)
                    .saturating_add_signed(2 * i64::from(step.offset))
                    .clamp(base, base + length - 1);
                // A rest with the tie flag: the track's tied notes end here, and nothing starts (SPEC §13.15.4: a
                // drumless style's held chord and drone end without a new note).
                if release {
                    if (from..=to).contains(&t) {
                        let at = self.clock.sample_of(t);
                        for o in self.offs.iter_mut().filter(|o| o.tie == ti as u8) {
                            o.sample = at;
                            o.tie = NO_TRACK;
                        }
                    }
                    continue;
                }
                // The step's hits (1–4, spread over the step) that fall in this window.
                let hits = u64::from(step.ratchet());
                let in_window = |h: u64| (from..=to).contains(&(t + div64(h * div, hits)));
                if !(0..hits).any(in_window) {
                    continue;
                }
                // Probability: a pure hash of (seed, bar, track, step).
                let bar = self.bar.wrapping_add(div64(k * div, self.current.bar_ticks()) as u32);
                let h = mix32(
                    self.current.marker.seed
                        ^ bar.wrapping_mul(0x9E37_79B9)
                        ^ ((ti as u32) << 8)
                        ^ rem64(k, len) as u32,
                );
                if h % 100 >= u32::from(step.prob.min(100)) {
                    continue;
                }
                let lock = usize::from(step.lock);
                if in_window(0)
                    && lock > 0
                    && lock <= usize::from(self.current.n_locks)
                    && let Some(l) = self.current.locks.get(lock - 1)
                {
                    self.emit(
                        timed,
                        self.clock.sample_of(t),
                        *order,
                        EventKind::SetParam {
                            part,
                            id: l.id,
                            value: l.value,
                        },
                    );
                }
                let mut notes = [pattern::NO_NOTE; 4];
                notes[0] = step.note;
                let chord = usize::from(step.chord);
                if chord > 0
                    && let Some(c) = self.current.chords.get(chord - 1)
                {
                    for (n, &iv) in notes.iter_mut().skip(1).zip(c.iter().skip(1)) {
                        if iv != NO_INTERVAL {
                            *n = (i16::from(step.note) + i16::from(iv)).clamp(0, 127) as u8;
                        }
                    }
                    if c[0] != NO_INTERVAL {
                        notes[0] = (i16::from(step.note) + i16::from(c[0])).clamp(0, 127) as u8;
                    }
                }
                let velocity = u16::from(step.velocity) + if step.flags & ACCENT != 0 { 20 } else { 0 };
                let gate = if hits > 1 {
                    (div64(div, hits) / 2).max(1)
                } else {
                    (u64::from(step.gate) * 30).max(1)
                };
                for h in (0..hits).filter(|&h| in_window(h)) {
                    let on_tick = t + div64(h * div, hits);
                    let on = self.clock.sample_of(on_tick);
                    let v = (velocity * (10 - h.min(9) as u16) / 10).clamp(1, 127) as u8;
                    // A tied note of this track ends just after this note-on.
                    let tie_end = self.clock.sample_of(on_tick + 1);
                    for o in self.offs.iter_mut().filter(|o| o.tie == ti as u8) {
                        o.sample = tie_end;
                        o.tie = NO_TRACK;
                    }
                    for &note in notes.iter().filter(|&&n| n != pattern::NO_NOTE) {
                        self.emit(
                            timed,
                            on,
                            *order,
                            EventKind::NoteOn {
                                to: Target::Part(part),
                                note,
                                velocity: v,
                            },
                        );
                        *order = order.wrapping_add(1);
                        // A tied note waits for the track's next note-on (or Stop).
                        let tied = step.flags & TIE != 0 && h == hits - 1;
                        self.add_off(
                            PendingOff {
                                sample: if tied {
                                    u64::MAX
                                } else {
                                    self.clock.sample_of(on_tick + gate)
                                },
                                part,
                                note,
                                tie: if tied { ti as u8 } else { NO_TRACK },
                            },
                            timed,
                        );
                    }
                }
            }
        }
    }

    /// Keeps a note-off; if all 32 are in use, the oldest fires now.
    fn add_off(&mut self, off: PendingOff, timed: &mut Timeline) {
        if self.offs.is_full()
            && let Some((i, _)) = self.offs.iter().enumerate().min_by_key(|(_, o)| o.sample)
        {
            let o = self.offs.swap_remove(i);
            self.emit(timed, self.now - BLOCK as u64, 0, note_off(o.part, o.note));
        }
        let _ = self.offs.push(off);
    }

    fn lanes(&mut self, at: u64, timed: &mut Timeline) {
        let tick = self.clock.tick_at(at);
        let x = (tick.saturating_sub(self.pattern_tick) as f32 / self.current.length_ticks() as f32).min(1.0);
        for i in 0..usize::from(self.current.n_lanes).min(pattern::MAX_LANES) {
            let lane = self.current.lanes[i];
            let Some(def) = params::def(lane.id) else {
                continue;
            };
            let v = match lane.curve {
                LaneCurve::Linear => lane.from + (lane.to - lane.from) * x,
                LaneCurve::Exp => {
                    let (a, b) = (lane.from.max(1e-6), lane.to.max(1e-6));
                    a * libm::powf(b / a, x)
                }
            };
            let last = self.lane_last[i];
            if last.is_nan() || (last - v).abs() > 0.001 * (def.max - def.min) {
                self.lane_last[i] = v;
                self.emit(
                    timed,
                    at,
                    0,
                    EventKind::SetParam {
                        part: lane.part,
                        id: lane.id,
                        value: v,
                    },
                );
            }
        }
    }
}

/// `a / b` with the CPU's 32-bit divide when both fit (the same result, and the same panic for `b` = 0). The
/// Cortex-M33 has no 64-bit divide: `__aeabi_uldivmod` takes ~100 cycles or more, and the step loop did ~25 of
/// them per block (each track's step window, each candidate step's hits), most of the sequencer's ~10,000 cycles a
/// block on core 1 (PLAN M8.33 note). Ticks within a pattern always fit.
#[inline]
fn div64(a: u64, b: u64) -> u64 {
    match (u32::try_from(a), u32::try_from(b)) {
        (Ok(a), Ok(b)) if b != 0 => u64::from(a / b),
        _ => a / b,
    }
}

/// `a % b`, as [`div64`].
#[inline]
fn rem64(a: u64, b: u64) -> u64 {
    match (u32::try_from(a), u32::try_from(b)) {
        (Ok(a), Ok(b)) if b != 0 => u64::from(a % b),
        _ => a % b,
    }
}

/// `a.div_ceil(b)`, as [`div64`].
#[inline]
fn div_ceil64(a: u64, b: u64) -> u64 {
    match (u32::try_from(a), u32::try_from(b)) {
        (Ok(a), Ok(b)) if b != 0 => u64::from(a.div_ceil(b)),
        _ => a.div_ceil(b),
    }
}

fn note_off(part: u8, note: u8) -> EventKind {
    EventKind::NoteOff {
        to: Target::Part(part),
        note,
        velocity: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::pattern::{Lock, RATCHET_MASK, Step, StepDiv};
    use super::*;

    // REQ: GEN-9, AUD-2
    #[test]
    fn the_32_bit_divides_give_the_64_bit_results() {
        // Small (the step loop's), at the u32 edge, and past it (a session days long): the same quotients.
        let big = u64::from(u32::MAX);
        for a in [
            0,
            1,
            239,
            240,
            241,
            15_359,
            15_360,
            big - 1,
            big,
            big + 1,
            3 * big + 7,
            u64::MAX,
        ] {
            for b in [1, 2, 3, 240, 960, 3_840, 15_360, big, big + 1] {
                assert_eq!(div64(a, b), a / b, "{a} / {b}");
                assert_eq!(rem64(a, b), a % b, "{a} % {b}");
                assert_eq!(div_ceil64(a, b), a.div_ceil(b), "{a} div_ceil {b}");
            }
        }
    }

    // REQ: GEN-2
    #[test]
    fn one_scratch_list_reused_gives_the_same_events_as_fresh_ones() {
        let mut p = Pattern::new();
        p.bpm_centi = 14_000;
        track(&mut p, 0, 36, 4, "x.x.x.x.x.x.x.x.");
        track(&mut p, 1, 48, 2, "xxxxxxxxxxxxxxxx");
        let start = |s: &mut Sequencer| {
            s.handle(SeqEvent::Start);
            s.submit(&p);
        };
        let (mut a, mut b) = (Sequencer::new(), Sequencer::new());
        start(&mut a);
        start(&mut b);
        let fresh = run(&mut a, 3_000);
        let mut scratch = Scratch::new();
        let mut reused = Vec::new();
        for k in 0..3_000 {
            b.run_block_in(&mut scratch);
            reused.extend(
                b.last_events()
                    .iter()
                    .map(|&(f, e)| ((k * BLOCK) as u64 + u64::from(f), e)),
            );
        }
        assert!(fresh.len() > 50, "{}", fresh.len());
        assert_eq!(format!("{fresh:?}"), format!("{reused:?}"));
    }

    // REQ: GEN-9
    #[test]
    fn lanes_keep_time_from_start_however_long_it_idled() {
        use crate::seq::pattern::{Lane, LaneCurve};
        let mut p = Pattern::new();
        p.bpm_centi = 12_000;
        p.lanes[0] = Lane {
            part: 1,
            id: crate::params::ids::FILTER_CUTOFF,
            from: 200.0,
            to: 2_000.0,
            curve: LaneCurve::Linear,
        };
        p.n_lanes = 1;
        let session = |idle: usize| {
            let mut s = Sequencer::new();
            run(&mut s, idle);
            s.handle(SeqEvent::Start);
            s.submit(&p);
            run(&mut s, 40)
        };
        let fresh = session(0);
        assert!(fresh.iter().any(|(_, k)| matches!(k, EventKind::SetParam { .. })));
        for idle in [1, 3, 5, 7] {
            assert_eq!(session(idle), fresh, "after {idle} idle blocks");
        }
    }

    // REQ: GEN-10
    #[test]
    fn the_marker_is_the_playing_patterns() {
        let mut s = Sequencer::new();
        assert!(s.marker().is_none());
        s.handle(SeqEvent::Start);
        let mut p = Pattern::new();
        p.bpm_centi = 12_000;
        p.marker.section = 3;
        s.submit(&p);
        s.run_block();
        assert_eq!(s.marker().map(|m| m.section), Some(3));
        // The next bar is queued but not playing yet.
        p.marker.section = 5;
        s.submit(&p);
        s.run_block();
        assert_eq!(s.marker().map(|m| m.section), Some(3));
    }
    use crate::params::ids;

    /// Runs `blocks` blocks; every event with its absolute sample.
    fn run(s: &mut Sequencer, blocks: usize) -> Vec<(u64, EventKind)> {
        let mut out = Vec::new();
        for b in 0..blocks {
            s.run_block();
            out.extend(
                s.last_events()
                    .iter()
                    .map(|&(f, k)| ((b * BLOCK) as u64 + u64::from(f), k)),
            );
        }
        out
    }

    fn ons(ev: &[(u64, EventKind)]) -> Vec<(u64, u8)> {
        ev.iter()
            .filter_map(|&(t, k)| match k {
                EventKind::NoteOn { note, .. } => Some((t, note)),
                _ => None,
            })
            .collect()
    }

    fn offs(ev: &[(u64, EventKind)]) -> Vec<(u64, u8)> {
        ev.iter()
            .filter_map(|&(t, k)| match k {
                EventKind::NoteOff { note, .. } => Some((t, note)),
                _ => None,
            })
            .collect()
    }

    /// One 16-step track: `x` = a note `note` with gate `gate` (1/8 steps), `.` = rest.
    fn track(p: &mut Pattern, part: u8, note: u8, gate: u8, s: &str) -> usize {
        let steps: Vec<Step> = s
            .chars()
            .map(|c| {
                if c == 'x' {
                    Step::note(note, 100, gate)
                } else {
                    Step::REST
                }
            })
            .collect();
        p.add_track(part, StepDiv::Sixteenth, &steps).unwrap();
        usize::from(p.n_tracks) - 1
    }

    fn started(p: &Pattern) -> Sequencer {
        let mut s = Sequencer::new();
        assert!(s.submit(p));
        s.handle(SeqEvent::Start);
        s
    }

    // REQ: GEN-2, GEN-4
    #[test]
    fn steps_play_at_their_exact_samples_with_their_gates() {
        let mut p = Pattern::new();
        p.bpm_centi = 12_800; // 128 BPM: a beat is 22,500 samples
        track(&mut p, 0, 36, 4, "x...x...x...x...");
        let mut s = started(&p);
        let ev = run(&mut s, 2 * 90_000 / BLOCK); // two bars, up to (not including) bar 3's downbeat
        let on: Vec<u64> = ons(&ev).iter().map(|o| o.0).collect();
        let want: Vec<u64> = (0..8).map(|k| k * 22_500).collect();
        assert_eq!(on, want);
        // Gate 4/8 of a step = 120 ticks = 2,812.5 samples, rounded up.
        let off: Vec<u64> = offs(&ev).iter().map(|o| o.0).collect();
        assert_eq!(off[..8], want.iter().map(|&t| t + 2813).collect::<Vec<_>>()[..]);
        // A beat out per quarter note, numbered by bar and beat.
        let beats: Vec<SeqOut> = core::iter::from_fn(|| s.take_out())
            .filter(|o| matches!(o, SeqOut::Beat { .. }))
            .collect();
        assert_eq!(beats.len(), 8);
        assert_eq!(beats[5], SeqOut::Beat { bar: 1, beat: 1 });
    }

    // REQ: GEN-13
    #[test]
    fn a_3_4_bar_is_12_steps_with_3_beats_and_6_8_has_2_dotted_quarter_beats() {
        // SPEC §13.15.3: a 4/4 pattern is as before.
        let p = Pattern::new();
        assert_eq!((p.steps_per_bar, p.beat_steps), (16, 4));
        assert_eq!(p.length_ticks(), u64::from(BAR_TICKS));
        for (beat_steps, want) in [
            (4u8, [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)].as_slice()),
            (6, &[(0, 0), (0, 1), (1, 0), (1, 1)]),
        ] {
            let mut p = Pattern::new();
            (p.steps_per_bar, p.beat_steps) = (12, beat_steps);
            assert_eq!(p.length_ticks(), 2_880);
            p.bpm_centi = 12_800; // a quarter is 22,500 samples, a 12-step bar 67,500
            // 16 steps written, only 12 in the bar: the 13th never plays.
            track(&mut p, 0, 36, 4, "x...........x...");
            track(&mut p, 1, 40, 4, "......x.........");
            let mut s = started(&p);
            let ev = run(&mut s, 2 * 67_500 / BLOCK);
            let on: Vec<(u64, u8)> = ons(&ev);
            assert_eq!(on, [(0, 36), (33_750, 40), (67_500, 36), (101_250, 40)], "{beat_steps}");
            let beats: Vec<(u32, u8)> = core::iter::from_fn(|| s.take_out())
                .filter_map(|o| match o {
                    SeqOut::Beat { bar, beat } => Some((bar, beat)),
                    _ => None,
                })
                .collect();
            assert_eq!(beats, want, "beats of {beat_steps} steps");
        }
    }

    // REQ: GEN-2, GEN-4
    #[test]
    fn swing_delays_the_odd_sixteenths() {
        let mut p = Pattern::new();
        p.bpm_centi = 12_000; // 120 BPM: a tick is 25 samples, a 1/16 6,000
        p.swing_permille = 667; // 80 ticks = 2,000 samples
        track(&mut p, 0, 42, 1, "xxxx............");
        let mut s = started(&p);
        let on: Vec<u64> = ons(&run(&mut s, 800)).iter().map(|o| o.0).take(4).collect();
        assert_eq!(on, [0, 8_000, 12_000, 20_000]);
    }

    // REQ: GEN-4, GEN-9
    #[test]
    fn probability_is_a_repeatable_coin() {
        let mut p = Pattern::new();
        p.marker.seed = 42;
        let mut steps = [Step::note(60, 100, 1); 16];
        for st in steps.iter_mut() {
            st.prob = 50;
        }
        p.add_track(0, StepDiv::Sixteenth, &steps).unwrap();
        let count = |seed: u32| {
            let mut q = p;
            q.marker.seed = seed;
            let mut s = started(&q);
            ons(&run(&mut s, 32 * 96_000 / BLOCK)) // 32 bars at 120 BPM
        };
        let a = count(42);
        assert_eq!(a, count(42), "same seed, same notes");
        assert_ne!(a, count(43), "another seed, other notes");
        // 512 steps at 50 %: well inside 50 % ± 10 %.
        assert!((205..=307).contains(&a.len()), "{} of 512", a.len());
    }

    // REQ: GEN-4
    #[test]
    fn patterns_change_at_their_end_and_repeat_when_none_is_waiting() {
        let mut a = Pattern::new();
        track(&mut a, 0, 36, 1, "x...............");
        let mut b = Pattern::new();
        track(&mut b, 0, 38, 1, "x...............");
        let mut s = started(&a);
        let first = ons(&run(&mut s, 3000)); // a bar at 120 BPM is 96,000 samples = 3,000 blocks
        assert_eq!(first, [(0, 36)]);
        assert!(s.wants_pattern(), "a has moved from `next` to playing");
        // While nothing waits, the sequencer asks once (each time the slot empties).
        let asks = |s: &mut Sequencer| {
            core::iter::from_fn(|| s.take_out())
                .filter(|o| *o == SeqOut::NeedPattern)
                .count()
        };
        assert_eq!(asks(&mut s), 1);
        assert!(s.submit(&b));
        assert!(!s.submit(&a), "the next slot is full");
        let second = ons(&run(&mut s, 6000));
        assert_eq!(
            second.iter().map(|o| o.1).collect::<Vec<_>>(),
            [38, 38],
            "b, then b again"
        );
        assert_eq!(asks(&mut s), 1);
    }

    // REQ: GEN-4
    #[test]
    fn ratchets_chords_accents_and_locks() {
        let mut p = Pattern::new();
        p.chords[0] = [0, 4, 7, NO_INTERVAL]; // major triad
        p.locks[0] = Lock {
            id: ids::FILTER_CUTOFF,
            value: 500.0,
        };
        p.n_locks = 1;
        let mut steps = [Step::REST; 16];
        steps[0] = Step {
            chord: 1,
            lock: 1,
            flags: ACCENT,
            ..Step::note(60, 100, 2)
        };
        steps[4] = Step {
            flags: 3 & RATCHET_MASK, // 4 hits
            ..Step::note(62, 100, 2)
        };
        p.add_track(2, StepDiv::Sixteenth, &steps).unwrap();
        let mut s = started(&p);
        let ev = run(&mut s, 3000);
        let on = ons(&ev);
        assert_eq!(on[..3].iter().map(|o| o.1).collect::<Vec<_>>(), [60, 64, 67]);
        let vel = ev.iter().find_map(|&(_, k)| match k {
            EventKind::NoteOn { velocity, .. } => Some(velocity),
            _ => None,
        });
        assert_eq!(vel, Some(120), "accent adds 20");
        // 4 hits in a 1/16 (6,000 samples at 120 BPM), 1,500 apart.
        let hits: Vec<u64> = on.iter().filter(|o| o.1 == 62).map(|o| o.0).collect();
        assert_eq!(hits, [24_000, 25_500, 27_000, 28_500]);
        let lock = ev.iter().find(|(_, k)| matches!(k, EventKind::SetParam { .. }));
        assert_eq!(
            lock,
            Some(&(
                0,
                EventKind::SetParam {
                    part: 2,
                    id: ids::FILTER_CUTOFF,
                    value: 500.0
                }
            ))
        );
    }

    // REQ: GEN-4
    #[test]
    fn a_tie_holds_until_the_next_note_and_stop_releases_everything() {
        let mut p = Pattern::new();
        let mut steps = [Step::REST; 16];
        steps[0] = Step {
            flags: TIE,
            ..Step::note(60, 100, 1)
        };
        steps[8] = Step::note(64, 100, 1);
        p.add_track(0, StepDiv::Sixteenth, &steps).unwrap();
        let mut s = started(&p);
        let ev = run(&mut s, 2000);
        // 60's off comes 1 tick (25 samples) after 64's on at the half bar (48,000), not at its own gate.
        assert_eq!(offs(&ev).first(), Some(&(48_025, 60)));
        // Stop: 64 (gate 30 ticks, ends at 48,075) is cut now.
        let mut s = started(&p);
        run(&mut s, 1501); // just past 64's note-on
        s.handle(SeqEvent::Stop);
        let ev = run(&mut s, 1);
        assert_eq!(offs(&ev).len(), 1);
        assert!(ons(&run(&mut s, 3000)).is_empty(), "stopped");
    }

    // REQ: GEN-13
    #[test]
    fn a_rest_with_the_tie_flag_ends_a_tied_note_and_starts_nothing() {
        let mut p = Pattern::new();
        let mut steps = [Step::REST; 16];
        steps[0] = Step {
            flags: TIE,
            ..Step::note(60, 100, 1)
        };
        steps[8] = Step {
            flags: TIE,
            ..Step::REST
        };
        p.add_track(0, StepDiv::Sixteenth, &steps).unwrap();
        let mut s = started(&p);
        let ev = run(&mut s, 2000);
        // 60 ends at the half bar (48,000), and no other note plays.
        assert_eq!(offs(&ev), vec![(48_000, 60)]);
        assert_eq!(ons(&ev).len(), 1);
    }

    // REQ: GEN-2
    #[test]
    fn midi_clock_goes_out_24_times_a_beat_at_its_samples() {
        let mut p = Pattern::new();
        p.bpm_centi = 12_000; // 120 BPM: a clock every 1,000 samples
        track(&mut p, 0, 36, 1, "x...............");
        let mut s = Sequencer::new();
        s.set_clock_out(true);
        assert!(s.submit(&p));
        s.handle(SeqEvent::Start);
        let mut clocks = Vec::new();
        let mut starts = 0;
        for b in 0..3000u64 {
            s.run_block();
            while let Some(o) = s.take_out() {
                match o {
                    SeqOut::MidiClock(f) => clocks.push(b * BLOCK as u64 + u64::from(f)),
                    SeqOut::MidiStart => starts += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(starts, 1);
        // A bar at 120 BPM (96,000 samples) has 96 clocks, 1,000 samples apart from sample 0.
        assert_eq!(clocks.len(), 96);
        assert!(
            clocks.iter().enumerate().all(|(i, &c)| c == i as u64 * 1000),
            "{:?}",
            &clocks[..4]
        );
        s.handle(SeqEvent::Stop);
        assert!(core::iter::from_fn(|| s.take_out()).any(|o| o == SeqOut::MidiStop));
        // Off: nothing.
        let mut q = Sequencer::new();
        assert!(q.submit(&p));
        q.handle(SeqEvent::Start);
        for _ in 0..100 {
            q.run_block();
        }
        assert!(!core::iter::from_fn(|| q.take_out()).any(|o| matches!(o, SeqOut::MidiClock(_) | SeqOut::MidiStart)));
    }

    // REQ: GEN-2
    #[test]
    fn following_midi_clock_takes_its_tempo_and_waits_for_it() {
        // A DAW at 125 BPM: a clock every 960 samples (48,000 · 60 / (125 · 24)); a kick on every beat.
        let mut p = Pattern::new();
        track(&mut p, 0, 36, 1, "x...x...x...x...");
        let mut s = Sequencer::new();
        s.set_follow(true);
        assert!(s.submit(&p));
        s.midi_clock(ClockEvent::Start);
        let mut ons = Vec::new();
        let mut next_clock = 0u64;
        for b in 0..1600u64 {
            let start = b * BLOCK as u64;
            // The DAW's clocks arrive at the start of the block after they're sent (USB: up to a block late).
            while next_clock < start + BLOCK as u64 && next_clock < 1_000 * 960 {
                if next_clock >= start {
                    s.midi_clock(ClockEvent::Tick);
                    next_clock += 960;
                } else {
                    break;
                }
            }
            s.run_block();
            ons.extend(
                s.last_events()
                    .iter()
                    .filter(|e| matches!(e.1, EventKind::NoteOn { .. }))
                    .map(|e| start + u64::from(e.0)),
            );
        }
        assert!(
            (s.clock().bpm_centi() as i32 - 12_500).abs() <= 50,
            "tempo {}",
            s.clock().bpm_centi()
        );
        // Kicks a beat (23,040 samples) apart, give or take a block.
        assert!(ons.len() >= 2);
        for w in ons.windows(2).skip(1) {
            assert!(
                (w[1] as i64 - w[0] as i64 - 23_040).abs() <= BLOCK as i64,
                "{:?}",
                &ons[..4.min(ons.len())]
            );
        }
        // The clock stops: the sequencer waits (no runaway beyond one clock).
        let before = ons.len();
        for _ in 0..3000 {
            s.run_block();
            if s.last_events().iter().any(|e| matches!(e.1, EventKind::NoteOn { .. })) {
                ons.push(0);
            }
        }
        assert!(ons.len() <= before + 1, "kept playing without a clock");
    }

    // REQ: GEN-4
    #[test]
    fn events_beyond_a_block_wait_rather_than_vanish() {
        // 12 tracks × a 4-note chord with the shortest gate (1 tick = 25 samples): 48 note-ons and 48 note-offs in
        // the first block, more than the 64 a block holds.
        let mut p = Pattern::new();
        p.chords[0] = [0, 3, 7, 10];
        for t in 0..12u8 {
            let mut steps = [Step::REST; 16];
            steps[0] = Step {
                chord: 1,
                ..Step::note(40 + t, 100, 0)
            };
            p.add_track(t % 8, StepDiv::Sixteenth, &steps).unwrap();
        }
        let mut s = started(&p);
        let mut sizes = Vec::new();
        let mut events = Vec::new();
        for _ in 0..200 {
            s.run_block();
            sizes.push(s.last_events().len());
            events.extend(s.last_events().iter().map(|&(f, k)| (u64::from(f), k)));
        }
        assert_eq!(sizes[0], MAX_OUT, "the first block is full");
        assert!(sizes.iter().all(|&n| n <= MAX_OUT));
        assert_eq!((ons(&events).len(), offs(&events).len()), (48, 48), "nothing lost");
    }

    /// A drum-like pattern of `bars` bars at 120 BPM with `note` on every sixteenth.
    fn every_step(note: u8, bars: u8) -> Pattern {
        let mut p = Pattern::new();
        p.bars = bars;
        let steps: Vec<Step> = (0..16 * usize::from(bars)).map(|_| Step::note(note, 100, 1)).collect();
        p.add_track(0, StepDiv::Sixteenth, &steps).unwrap();
        p
    }

    /// Runs blocks until sample `until`, calling `at` once when sample `when` is reached; the note-ons with their
    /// samples since Start.
    fn run_edit(s: &mut Sequencer, until: u64, when: u64, mut at: impl FnMut(&mut Sequencer)) -> Vec<(u64, u8)> {
        let (mut out, mut done) = (Vec::new(), false);
        while s.now() < until {
            if !done && s.now() >= when {
                at(s);
                done = true;
            }
            let base = s.now();
            s.run_block();
            for &(f, k) in s.last_events() {
                if let EventKind::NoteOn { note, .. } = k {
                    out.push((base + u64::from(f), note));
                }
            }
        }
        out
    }

    // REQ: DRM-5
    #[test]
    fn an_edit_plays_from_the_next_step_with_nothing_lost_or_doubled() {
        // 120 BPM: a sixteenth is 6,000 samples. The edit lands halfway through step 5.
        let mut s = started(&every_step(36, 1));
        let ons = run_edit(&mut s, 16 * 6000, 5 * 6000 + 3000, |s| {
            assert!(s.edit(&every_step(38, 1)))
        });
        let want: Vec<(u64, u8)> = (0..16).map(|k| (k * 6000, if k <= 5 { 36 } else { 38 })).collect();
        assert_eq!(ons, want);
        assert_eq!(s.pattern_span(), Some((0, 16 * u64::from(STEP_TICKS))));
        // Nothing playing yet: nothing to edit.
        let mut idle = Sequencer::new();
        assert!(!idle.edit(&every_step(38, 1)));
        assert!(!idle.edit_next(&every_step(38, 1)));
        assert_eq!((idle.pattern_span(), idle.next_len()), (None, None));
    }

    // REQ: DRM-5
    #[test]
    fn a_pattern_made_shorter_than_what_played_goes_on_in_step() {
        // Two bars, cut to one in step 20 (bar 2): the pattern goes on as one bar from its second play, step 21 on,
        // and the pattern waiting after it starts where the cut one's second play ends (step 32), not in the past.
        let mut s = started(&every_step(36, 2));
        let ons = run_edit(&mut s, 40 * 6000, 20 * 6000 + 3000, |s| {
            assert!(s.submit(&every_step(40, 1)));
            assert!(s.edit(&every_step(38, 1)));
        });
        let note = |k: u64| match k {
            0..=20 => 36,
            21..=31 => 38,
            _ => 40,
        };
        let want: Vec<(u64, u8)> = (0..40).map(|k| (k * 6000, note(k))).collect();
        assert_eq!(ons, want, "one note a step, none skipped or twice");
        assert_eq!(
            s.pattern_span(),
            Some((32 * u64::from(STEP_TICKS), 16 * u64::from(STEP_TICKS)))
        );
    }

    // REQ: DRM-5
    #[test]
    fn the_pattern_waiting_next_can_be_replaced() {
        let mut s = started(&every_step(36, 1));
        let ons = run_edit(&mut s, 32 * 6000, 8 * 6000, |s| {
            assert!(s.submit(&every_step(40, 1)));
            assert_eq!(s.next_len(), Some(16 * u64::from(STEP_TICKS)));
            assert!(s.edit_next(&every_step(38, 2)));
            assert_eq!(s.next_len(), Some(32 * u64::from(STEP_TICKS)));
        });
        assert!(ons[..16].iter().all(|o| o.1 == 36));
        assert!(
            ons[16..].iter().all(|o| o.1 == 38),
            "the edited one, not the one submitted"
        );
        assert_eq!(ons.len(), 32);
    }
}

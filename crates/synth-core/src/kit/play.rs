// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The drum machine's running order (SPEC §16.6, §16.8, PLAN M8.30, REQ DRM-3, DRM-4): which of the bank's patterns
//! plays next (the one picked, a chain in a loop, a fill once), and the menu's tempo and swing over a pattern's own.
//! The board's player asks [`Cue::take_next`] for the next pattern shortly before the one playing ends, reads it from
//! the bank and hands it to the sequencer, so a change of pattern, chain or fill is heard from the next pattern on.

use heapless::Vec;

use super::bank::CHAIN_MAX;
use super::{ROLES, Role};
use crate::BLOCK;
use crate::seq::Sequencer;
use crate::seq::pattern::Pattern;
use crate::sf2::synth::{Ready, Sf2Synth};
use crate::synth::OutsideNote;

/// The menu's tempo range (BPM, SPEC §16.8).
pub const TEMPO_MIN: u16 = 60;
pub const TEMPO_MAX: u16 = 200;
/// The swing range (%).
pub const SWING_MIN: u8 = 50;
pub const SWING_MAX: u8 = 75;

/// A pattern named `Fill…` (any case) is a fill (SPEC §16.8: the fill button plays the next one).
pub fn is_fill(name: &str) -> bool {
    name.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("fill"))
}

/// What plays next.
#[derive(Clone, Debug, Default)]
pub struct Cue {
    patterns: u8,
    /// Bit `i`: pattern `i` is a fill (the first 64).
    fills: u64,
    selected: u8,
    /// The chain playing (its 0-based pattern numbers) and its number (1-based; 0: none), the next item.
    chain: Vec<u8, CHAIN_MAX>,
    chain_no: u8,
    pos: usize,
    fill: Option<u8>,
    last_fill: Option<u8>,
}

impl Cue {
    pub const fn new() -> Self {
        Cue {
            patterns: 0,
            fills: 0,
            selected: 0,
            chain: Vec::new(),
            chain_no: 0,
            pos: 0,
            fill: None,
            last_fill: None,
        }
    }

    /// A new bank of `patterns` patterns (at most 255 are used), `fills` marking its fills: pattern 1, no chain.
    pub fn set_bank(&mut self, patterns: usize, fills: u64) {
        *self = Cue::new();
        self.patterns = patterns.min(255) as u8;
        self.fills = fills;
    }

    pub fn patterns(&self) -> u8 {
        self.patterns
    }

    /// The pattern picked (0-based), played when no chain plays.
    pub fn selected(&self) -> u8 {
        self.selected
    }

    /// The chain playing (1-based; 0: none).
    pub fn chain(&self) -> u8 {
        self.chain_no
    }

    /// Picks pattern `index` (0-based, clamped to the bank): it plays from the next pattern on, the chain stops.
    pub fn select(&mut self, index: u8) {
        self.selected = index.min(self.patterns.saturating_sub(1));
        self.chain.clear();
        self.chain_no = 0;
    }

    /// Plays chain `number` (1-based) of `seq` (0-based pattern numbers; those outside the bank are left out) from its
    /// first item at the next pattern; `seq` empty: no chain.
    pub fn set_chain(&mut self, number: u8, seq: &[u8]) {
        self.chain.clear();
        for &i in seq.iter().filter(|&&i| i < self.patterns) {
            let _ = self.chain.push(i);
        }
        self.chain_no = if self.chain.is_empty() { 0 } else { number };
        self.pos = 0;
    }

    /// The button's "next pattern": the pattern after `playing` (wrapping) from the next pattern on; a chain stops.
    pub fn step(&mut self, playing: u8) {
        if self.patterns > 0 {
            self.select(((u16::from(playing) + 1) % u16::from(self.patterns)) as u8);
        }
    }

    /// The fill button: the bank's next fill after the last fill played (or after `playing`), once, at the next
    /// pattern. Returns it (`None`: the bank has no fill).
    pub fn fill(&mut self, playing: u8) -> Option<u8> {
        let n = u16::from(self.patterns.min(64));
        let from = u16::from(self.last_fill.unwrap_or(playing));
        let f = (1..=n)
            .map(|k| ((from + k) % n.max(1)) as u8)
            .find(|&i| self.fills & (1 << i) != 0)?;
        self.fill = Some(f);
        self.last_fill = Some(f);
        Some(f)
    }

    /// The pattern to play next (0-based), moving on: a fill once, else the chain's next item (in a loop), else the
    /// picked pattern. `None` for an empty bank.
    pub fn take_next(&mut self) -> Option<u8> {
        if self.patterns == 0 {
            return None;
        }
        if let Some(f) = self.fill.take() {
            return Some(f);
        }
        if let Some(&i) = self.chain.get(self.pos % self.chain.len().max(1)) {
            self.pos = (self.pos + 1) % self.chain.len();
            return Some(i);
        }
        Some(self.selected)
    }
}

/// Hands a sequencer the next pattern just before the one playing ends (the board's drum player, PLAN M8.30), so what
/// the cue says next (a pattern picked meanwhile, a chain's next item, a fill) is decided as late as possible. The
/// caller's `next` reads the cue's next pattern, submits it to the sequencer and returns its index and length in
/// ticks (`None`: no pattern). Call [`Feed::before_block`] and [`Feed::after_block`] around each `run_block`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feed {
    /// The pattern playing: its index, its length and the tick it ends at.
    idx: u8,
    len: u64,
    end: u64,
    /// The pattern submitted after it.
    queued: Option<(u8, u64)>,
    running: bool,
}

impl Feed {
    pub const fn new() -> Self {
        Feed {
            idx: 0,
            len: 0,
            end: 0,
            queued: None,
            running: false,
        }
    }

    /// The pattern playing (or waiting to start).
    pub fn playing(&self) -> u8 {
        self.idx
    }

    /// The pattern submitted to play after the one playing, if any.
    pub fn queued(&self) -> Option<u8> {
        self.queued.map(|q| q.0)
    }

    /// The grid editor changed the pattern playing or the one queued (`Sequencer::edit`, `edit_next`): their
    /// lengths, and where the one playing ends, as the sequencer has them now.
    pub fn edited(&mut self, seq: &Sequencer) {
        if let Some((start, len)) = seq.pattern_span() {
            self.len = len.max(1);
            if self.running {
                self.end = start + self.len;
            }
        }
        if let (Some(q), Some(len)) = (self.queued.as_mut(), seq.next_len()) {
            q.1 = len.max(1);
        }
    }

    /// Before Start: the first pattern. False if there is none.
    pub fn first(&mut self, seq: &mut Sequencer, next: impl FnOnce(&mut Sequencer) -> Option<(u8, u64)>) -> bool {
        match next(seq) {
            Some((idx, len)) => {
                (self.idx, self.len, self.end, self.queued) = (idx, len.max(1), len.max(1), None);
                true
            }
            None => false,
        }
    }

    /// Before a block: the next pattern if the one playing ends within the next two blocks. A (re)start counts the
    /// pattern playing from where the sequencer is; a stop (MIDI Stop while following clock) empties the sequencer,
    /// so the cue's next pattern is put in at once, to play from the next start.
    pub fn before_block(&mut self, seq: &mut Sequencer, next: impl FnOnce(&mut Sequencer) -> Option<(u8, u64)>) {
        let running = seq.running();
        if running && !self.running {
            self.end = seq.clock().tick_at(seq.now()) + self.len;
        }
        let was = self.running;
        self.running = running;
        if !running {
            if was {
                self.first(seq, next);
            }
            return;
        }
        if self.queued.is_none() && seq.wants_pattern() && seq.clock().tick_at(seq.now() + 2 * BLOCK as u64) >= self.end
        {
            self.queued = next(seq).map(|(idx, len)| (idx, len.max(1)));
        }
    }

    /// After a block: the queued pattern started (returns its index), or the one playing started over (nothing was
    /// queued in time).
    pub fn after_block(&mut self, seq: &Sequencer) -> Option<u8> {
        if !self.running {
            return None;
        }
        if let Some((idx, len)) = self.queued
            && seq.wants_pattern()
        {
            self.queued = None;
            (self.idx, self.len) = (idx, len);
            self.end += len;
            return Some(idx);
        }
        if self.queued.is_none() && self.len > 0 {
            while seq.clock().tick_at(seq.now()) >= self.end {
                self.end += self.len;
            }
        }
        None
    }
}

/// The menu's tempo (BPM, 0: the pattern's own) and swing (%, 0: the pattern's own) over a pattern read from a bank.
pub fn apply(p: &mut Pattern, bpm: u16, swing: u8) {
    if bpm != 0 {
        p.bpm_centi = u32::from(bpm.clamp(TEMPO_MIN, TEMPO_MAX)) * 100;
    }
    if swing != 0 {
        p.swing_permille = u16::from(swing.clamp(SWING_MIN, SWING_MAX)) * 10;
    }
}

/// Where the board's live pads go (PLAN M8.30, live pads): the pattern renders far ahead of what is heard (a deep
/// ring of blocks), the pads into a second synth whose blocks are added into that ring just ahead of its read point.
/// A message from USB MIDI on channel 10 goes to the pads' synth, to both, or nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveTo {
    /// Notes and polyphonic aftertouch: the pads' own voices.
    Pads,
    /// Controllers, channel pressure, pitch bend: the kit's channel in both synths (a volume or an all-notes-off
    /// acts on the pattern too).
    Both,
    /// Program changes and anything else: dropped.
    Nowhere,
}

/// Which synth a channel message (`status`, any channel) goes to.
pub fn live_route(status: u8) -> LiveTo {
    match status & 0xF0 {
        0x80 | 0x90 | 0xA0 => LiveTo::Pads,
        0xB0 | 0xD0 | 0xE0 => LiveTo::Both,
        _ => LiveTo::Nowhere,
    }
}

/// The ring block the pads mix into next. Blocks are numbered as the ring counts them (wrapping `u32`): `tail` is the
/// next one the reader takes, the ones before `head` are written. The cursor runs up to `ahead` blocks past `tail`
/// (what is heard that much later than the pads' input), and only mixes into written blocks. The reader may take
/// several blocks at once (the board's core 1 empties its queue a DMA buffer at a time), which can bring it right up
/// to the cursor: the cursor carries on from there, as long as the reader hasn't passed it. Once it has (the caller
/// was held up), the blocks passed are gone: the cursor starts again `min` past `tail` (as at the start), where a block
/// isn't taken while it is being rendered; the pads' voices carry on from where they were, a little later, and the
/// blocks passed are counted in [`LiveCursor::skipped`].
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveCursor {
    pos: u32,
    started: bool,
    skipped: u32,
}

impl LiveCursor {
    pub const fn new() -> Self {
        LiveCursor {
            pos: 0,
            started: false,
            skipped: 0,
        }
    }

    /// The next block to render and mix (then the one after it on the next call), or `None` when the cursor is
    /// `ahead` blocks past `tail` or at `head`.
    pub fn next(&mut self, tail: u32, head: u32, min: u32, ahead: u32) -> Option<u32> {
        let first = tail.wrapping_add(min);
        let passed = tail.wrapping_sub(self.pos);
        if !self.started {
            (self.pos, self.started) = (first, true);
        } else if passed != 0 && passed < u32::MAX / 2 {
            self.skipped = self.skipped.wrapping_add(first.wrapping_sub(self.pos));
            self.pos = first;
        }
        let written = head.wrapping_sub(self.pos);
        if self.pos.wrapping_sub(tail) >= ahead || written == 0 || written >= u32::MAX / 2 {
            return None;
        }
        let p = self.pos;
        self.pos = p.wrapping_add(1);
        Some(p)
    }

    /// Blocks passed over because the caller fell behind the reader.
    pub fn skipped(&self) -> u32 {
        self.skipped
    }
}

/// The generator's kit synth (SPEC §16.12, DRM-6; the board and `synth-host gen --kit`): its output gain, which
/// brings an IV-pack kit to about the drum engine's level on the drum part's bus, and its voices.
pub const GEN_KIT_GAIN: f32 = 1.5;
pub const GEN_KIT_VOICES: usize = 8;

/// The role a drum note of the generator stands for (SPEC §16.12, DRM-6): the notes of the engines' drum map
/// (§13.4.1) as the generator uses them, so its pitched perc (49) is the kit's `perc`, not a GM crash; the other GM
/// drum keys a kit fills (§16.2), GM's extra toms and cymbals with them. `None`: a note no role is near.
pub fn gen_role(note: u8) -> Option<Role> {
    Some(match note {
        35 => Role::Kick2,
        36 => Role::Kick,
        37 => Role::Rim,
        38 => Role::Snare,
        39 => Role::Clap,
        40 => Role::Snare2,
        41 | 43 | 45 => Role::TomLo,
        42 => Role::HatC,
        44 => Role::HatP,
        46 => Role::HatO,
        47 => Role::TomMid,
        48 | 50 => Role::TomHi,
        49 | 67 => Role::Perc,
        51 | 53 | 59 => Role::Ride,
        52 | 55 | 57 => Role::Crash,
        54 => Role::Tamb,
        56 => Role::Cowbell,
        62 | 63 => Role::CongaHi,
        64 => Role::CongaLo,
        69 | 70 => Role::Shaker,
        75 | 76 => Role::Clave,
        _ => return None,
    })
}

/// The roles that stand in for `role` on a kit without it, nearest first (the role itself first).
fn stand_ins(role: Role) -> &'static [Role] {
    use Role::*;
    match role {
        Kick => &[Kick, Kick2],
        Kick2 => &[Kick2, Kick],
        Snare => &[Snare, Snare2, Clap],
        Snare2 => &[Snare2, Snare, Clap],
        Clap => &[Clap, Snare2, Snare],
        Rim => &[Rim, Clave, Snare2, Snare],
        HatC => &[HatC, HatP, Shaker],
        HatP => &[HatP, HatC, Shaker],
        HatO => &[HatO, HatC],
        Crash => &[Crash, Ride, HatO],
        Ride => &[Ride, HatC],
        TomLo => &[TomLo, TomMid, TomHi, CongaLo],
        TomMid => &[TomMid, TomLo, TomHi, CongaHi],
        TomHi => &[TomHi, TomMid, TomLo, CongaHi],
        CongaHi => &[CongaHi, CongaLo, TomHi],
        CongaLo => &[CongaLo, CongaHi, TomLo],
        Cowbell => &[Cowbell, Perc, Clave],
        Clave => &[Clave, Rim, Perc],
        Shaker => &[Shaker, Tamb, HatC],
        Tamb => &[Tamb, Shaker, HatC],
        Perc => &[Perc, Cowbell, Clave, Rim, CongaHi, TomHi],
    }
}

/// The kit key that plays the generator's drum note `note` (SPEC §16.12, DRM-6) on a kit that has the roles set in
/// `has` (bit [`Role::index`]): the key of the note's role ([`gen_role`]), or of the nearest stand-in the kit has
/// (no clap: the second snare, then the snare; no pedal hat: the closed one …). `None`: nothing near, the hit is
/// left out.
pub fn gen_key(note: u8, has: u32) -> Option<u8> {
    kit_role(note, has).map(Role::key)
}

/// The kit's role that plays the generator's drum note `note` ([`gen_key`]'s key is its key).
fn kit_role(note: u8, has: u32) -> Option<Role> {
    stand_ins(gen_role(note)?)
        .iter()
        .find(|r| has & (1 << r.index()) != 0)
        .copied()
}

/// The generator's kit synth made ready before it plays (the board does it in thread mode, off the audio path):
/// channel 10's preset and zone references looked up by a silent note that is ended at once (the first note
/// otherwise does it, in the block it plays: a preset walk in the PSRAM on the board), and no per-channel reverb or
/// chorus sends (the drum part's own sends apply: the kit plays into its bus).
pub fn prepare_kit(kit: &mut Sf2Synth<'_>) {
    kit.handle(0x99, Role::Kick.key(), 1);
    kit.handle(0xB9, 120, 0);
    kit.handle(0xB9, 91, 0);
    kit.handle(0xB9, 93, 0);
}

/// One note of the generator's drum part played outside the synth ([`crate::synth::Synth::take_outside`], SPEC
/// §16.12, DRM-6) into the kit's SoundFont synth, whose roles are `has`: a note-on on the key [`gen_key`] gives
/// (left out without one); note-offs are dropped, as the drum engine ignores them (hits are one-shot; the kit's
/// zones would otherwise end at once, their release being SF2's 1 ms default); controllers go as they are.
pub fn play_outside(kit: &mut Sf2Synth<'_>, n: &OutsideNote, has: u32) {
    match n.status & 0xF0 {
        0x90 => {
            if let Some(key) = gen_key(n.data1, has) {
                kit.handle(n.status, key, n.data2);
            }
        }
        0x80 => {}
        _ => kit.handle(n.status, n.data1, n.data2),
    }
}

/// The kit's hits made ready when the kit starts (SPEC §16.12, DRM-6, AUD-2; PLAN M8.33): each role's voice worked
/// out in thread mode ([`Sf2Synth::ready`]), so a hit in the audio path only copies it ([`Sf2Synth::start_ready`]).
/// On the board a note-on through the font took up to ~90,000 cycles of core 0's block (its zone walk in the PSRAM
/// and ~11 KB of code from flash, cold at each hit): three hits in a block overran the block.
pub struct KitHits {
    ready: [Option<Ready>; ROLES],
}

impl KitHits {
    /// Nothing ready: every hit goes through the font.
    pub const EMPTY: KitHits = KitHits { ready: [None; ROLES] };

    /// Works out the hits of the roles in `has` on `kit` (prepared with [`prepare_kit`], before it plays; a role
    /// whose key sounds layers or velocity splits stays unready and plays through the font).
    pub fn prepare(&mut self, kit: &mut Sf2Synth<'_>, has: u32) {
        for (slot, role) in self.ready.iter_mut().zip(Role::ALL) {
            *slot = if has & (1 << role.index()) != 0 {
                kit.ready(9, role.key())
            } else {
                None
            };
        }
    }

    /// Roles made ready.
    pub fn count(&self) -> usize {
        self.ready.iter().filter(|r| r.is_some()).count()
    }

    /// [`play_outside`], a ready role's note-on without looking in the font.
    pub fn play(&self, kit: &mut Sf2Synth<'_>, n: &OutsideNote, has: u32) {
        if n.status == 0x99 && n.data2 > 0 {
            let ready = kit_role(n.data1, has)
                .and_then(|r| self.ready.get(r.index()))
                .and_then(Option::as_ref);
            if let Some(r) = ready {
                kit.start_ready(r, n.data2);
                return;
            }
        }
        play_outside(kit, n, has);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every block `next` gives until it says none.
    fn drain(c: &mut LiveCursor, tail: u32, head: u32, ahead: u32) -> std::vec::Vec<u32> {
        core::iter::from_fn(|| c.next(tail, head, 1, ahead))
            .take(1000)
            .collect()
    }

    // REQ: DRM-4
    #[test]
    fn live_cursor_keeps_the_pads_just_ahead_of_the_reader() {
        let mut c = LiveCursor::new();
        // The ring is 128 blocks deep: the pads go into the blocks 1 to 3 past the read point, not at the write point.
        assert_eq!(drain(&mut c, 1000, 1128, 4), [1001, 1002, 1003]);
        // One block read: one more to mix, still within 4 of the reader.
        assert_eq!(drain(&mut c, 1001, 1129, 4), [1004]);
        assert_eq!(drain(&mut c, 1001, 1129, 4), []);
        // Steady state over many blocks: each block mixed once, in order, always 3 blocks past the reader.
        for t in 1002..1300 {
            let got = drain(&mut c, t, t + 128, 4);
            assert_eq!(got, [t + 3]);
        }
        assert_eq!(c.skipped(), 0);
    }

    // REQ: DRM-4
    #[test]
    fn live_cursor_only_mixes_into_written_blocks() {
        let mut c = LiveCursor::new();
        // At the start the ring holds 2 blocks: only those (past the one the reader takes next).
        assert_eq!(drain(&mut c, 0, 2, 4), [1]);
        assert_eq!(drain(&mut c, 0, 3, 4), [2]);
        // An empty ring (cleared): nothing.
        let mut c = LiveCursor::new();
        assert_eq!(drain(&mut c, 50, 50, 4), []);
    }

    // REQ: DRM-4
    #[test]
    fn live_cursor_catches_up_after_a_stall_and_counts_what_it_passed() {
        let mut c = LiveCursor::new();
        assert_eq!(drain(&mut c, 0, 128, 4), [1, 2, 3]);
        // The caller was held for 10 blocks (a pattern read): the reader is at 10; blocks 4..=10 are passed, and the
        // cursor goes on `min` past the reader, never into the block it takes next.
        assert_eq!(drain(&mut c, 10, 138, 4), [11, 12, 13]);
        assert_eq!(c.skipped(), 7);
        // The reader took 4 blocks at once and reached the cursor (at 14), not past it: nothing is lost, on from 14.
        assert_eq!(drain(&mut c, 14, 142, 4), [14, 15, 16, 17]);
        assert_eq!(c.skipped(), 7);
        // Passed by one (the reader at 19, the cursor at 18): 18 is gone, on from 20.
        assert_eq!(drain(&mut c, 19, 147, 4), [20, 21, 22]);
        assert_eq!(c.skipped(), 9);
        // A wider margin: 2 past the reader.
        let mut c = LiveCursor::new();
        let got: std::vec::Vec<u32> = core::iter::from_fn(|| c.next(20, 148, 2, 4)).collect();
        assert_eq!(got, [22, 23]);
    }

    // REQ: DRM-4
    #[test]
    fn live_cursor_works_across_the_counters_wrap() {
        let mut c = LiveCursor::new();
        let t = u32::MAX - 1;
        assert_eq!(drain(&mut c, t, t.wrapping_add(128), 4), [t + 1, 0, 1]);
        assert_eq!(drain(&mut c, 1, 129, 4), [2, 3, 4]);
        assert_eq!(c.skipped(), 0);
    }

    // REQ: DRM-4
    #[test]
    fn live_route_sends_notes_to_the_pads_and_controllers_to_both() {
        assert_eq!(live_route(0x99), LiveTo::Pads);
        assert_eq!(live_route(0x89), LiveTo::Pads);
        assert_eq!(live_route(0xA9), LiveTo::Pads);
        assert_eq!(live_route(0xB9), LiveTo::Both);
        assert_eq!(live_route(0xD9), LiveTo::Both);
        assert_eq!(live_route(0xE9), LiveTo::Both);
        assert_eq!(live_route(0xC9), LiveTo::Nowhere);
        assert_eq!(live_route(0xF8), LiveTo::Nowhere);
    }

    fn cue(patterns: usize, fills: u64) -> Cue {
        let mut c = Cue::new();
        c.set_bank(patterns, fills);
        c
    }

    // REQ: DRM-3
    #[test]
    fn the_picked_pattern_repeats_until_another_is_picked() {
        let mut c = cue(5, 0);
        assert_eq!((c.take_next(), c.take_next()), (Some(0), Some(0)));
        c.select(3);
        assert_eq!((c.take_next(), c.take_next()), (Some(3), Some(3)));
        c.select(9);
        assert_eq!(c.take_next(), Some(4));
        assert_eq!(cue(0, 0).take_next(), None);
    }

    // REQ: DRM-3
    #[test]
    fn a_chain_plays_in_a_loop_until_a_pattern_is_picked() {
        let mut c = cue(5, 0);
        c.select(2);
        c.set_chain(1, &[0, 0, 1, 7, 4]);
        assert_eq!(c.chain(), 1);
        let order: std::vec::Vec<_> = (0..9).map(|_| c.take_next().unwrap()).collect();
        assert_eq!(order, [0, 0, 1, 4, 0, 0, 1, 4, 0]);
        c.select(3);
        assert_eq!((c.chain(), c.take_next()), (0, Some(3)));
        // An empty chain is no chain.
        c.set_chain(2, &[9]);
        assert_eq!((c.chain(), c.take_next()), (0, Some(3)));
    }

    // REQ: DRM-4
    #[test]
    fn next_steps_from_the_pattern_playing_and_wraps() {
        let mut c = cue(3, 0);
        c.set_chain(1, &[0, 1]);
        c.step(2);
        assert_eq!((c.chain(), c.take_next()), (0, Some(0)));
        c.step(0);
        assert_eq!(c.take_next(), Some(1));
    }

    // REQ: DRM-4
    #[test]
    fn a_fill_plays_once_and_the_next_press_takes_the_next_fill() {
        // Patterns 3 and 5 are fills.
        let mut c = cue(6, 0b10_1000);
        c.select(1);
        assert_eq!(c.fill(1), Some(3));
        assert_eq!((c.take_next(), c.take_next()), (Some(3), Some(1)));
        assert_eq!(c.fill(1), Some(5));
        assert_eq!(c.fill(1), Some(3));
        assert_eq!((c.take_next(), c.take_next()), (Some(3), Some(1)));
        // In a chain: the chain goes on after it.
        c.set_chain(1, &[0, 2]);
        c.take_next();
        c.fill(0);
        assert_eq!((c.take_next(), c.take_next()), (Some(5), Some(2)));
        assert_eq!(cue(4, 0).fill(0), None);
        assert!(is_fill("Fill 1") && is_fill("FILL") && is_fill("fill-in"));
        assert!(!is_fill("Fil") && !is_fill("House 1") && !is_fill(""));
    }

    use crate::event::{EventKind, Target};
    use crate::seq::SeqEvent;
    use crate::seq::clock::STEP_TICKS;
    use crate::seq::pattern::{Step, StepDiv};

    /// A one-row pattern: `bars` bars of 16 steps, a hit on `key` at each step in `hits`.
    fn pattern(key: u8, bars: u8, hits: &[usize]) -> Pattern {
        let mut steps = [Step::REST; 64];
        for &h in hits {
            steps[h] = Step::note(key, 100, 2);
        }
        let mut p = Pattern::new();
        p.bars = bars;
        p.bpm_centi = 12_000;
        p.add_track(0, StepDiv::Sixteenth, &steps[..16 * usize::from(bars)]);
        p
    }

    /// Plays `blocks` blocks of the cue through a sequencer fed by `Feed`, as the board's player does; changes are
    /// made by `at(block, cue)`. Returns every note-on as (16th step since Start, key) and the patterns started.
    fn play(
        patterns: &[Pattern],
        cue: &mut Cue,
        blocks: usize,
        mut at: impl FnMut(usize, &mut Cue),
    ) -> (std::vec::Vec<(u64, u8)>, std::vec::Vec<u8>) {
        let mut seq = std::boxed::Box::new(Sequencer::new());
        let mut feed = Feed::new();
        let next = |seq: &mut Sequencer, cue: &mut Cue| {
            let i = cue.take_next()?;
            let p = &patterns[usize::from(i)];
            assert!(seq.submit(p), "submitted with the slot full");
            Some((i, p.length_ticks()))
        };
        assert!(feed.first(&mut seq, |s| next(s, cue)));
        seq.handle(SeqEvent::Start);
        let (mut notes, mut started) = (std::vec::Vec::new(), std::vec![feed.playing()]);
        for b in 0..blocks {
            at(b, cue);
            feed.before_block(&mut seq, |s| next(s, cue));
            seq.run_block();
            if let Some(i) = feed.after_block(&seq) {
                started.push(i);
            }
            for &(frame, kind) in seq.last_events() {
                if let EventKind::NoteOn {
                    to: Target::Part(_),
                    note,
                    ..
                } = kind
                {
                    let sample = seq.now() - BLOCK as u64 + u64::from(frame);
                    notes.push((seq.clock().tick_at(sample + 1) / u64::from(STEP_TICKS), note));
                }
            }
        }
        (notes, started)
    }

    /// Blocks in `bars` bars at 120 BPM (a bar is 2 s, 96,000 samples).
    fn blocks(bars: usize) -> usize {
        bars * 96_000 / BLOCK
    }

    // REQ: DRM-3, DRM-4
    #[test]
    fn the_feed_plays_patterns_back_to_back_and_a_change_waits_for_the_pattern_end() {
        // Pattern 0: one bar, kick (36) on every beat; pattern 1: two bars, snare (38) on step 0 of each bar.
        let pats = [pattern(36, 1, &[0, 4, 8, 12]), pattern(38, 2, &[0, 16])];
        let mut cue = Cue::new();
        cue.set_bank(2, 0);
        // Pattern 1 picked a quarter of the way through bar 2 (the second play of pattern 0).
        let switch = blocks(1) + blocks(1) / 4;
        let (notes, started) = play(&pats, &mut cue, blocks(6) - 4, |b, c| {
            if b == switch {
                c.select(1);
            }
        });
        // Bars 1-2: pattern 0 twice, every beat, none lost or doubled; then pattern 1 from bar 3, no gap.
        let want: std::vec::Vec<(u64, u8)> = (0..8)
            .map(|i| (i * 4, 36))
            .chain([(32, 38), (48, 38), (64, 38), (80, 38)])
            .collect();
        assert_eq!(notes, want);
        assert_eq!(started, [0, 0, 1, 1]);
    }

    // REQ: DRM-3, DRM-4
    #[test]
    fn the_feed_plays_a_chain_and_a_fill_in_order() {
        let pats = [
            pattern(36, 1, &[0]),
            pattern(38, 1, &[0]),
            pattern(42, 2, &[0, 16]),
            pattern(49, 1, &[0]),
        ];
        let mut cue = Cue::new();
        // Pattern 3 is a fill.
        cue.set_bank(4, 0b1000);
        cue.set_chain(1, &[0, 1, 2]);
        let mut filled = false;
        let (notes, started) = play(&pats, &mut cue, blocks(8) - 4, |b, c| {
            // Fill asked for during the chain's second pattern: it plays after it, then the chain goes on.
            if b == blocks(1) + 10 && !filled {
                filled = true;
                c.fill(1);
            }
        });
        let keys: std::vec::Vec<u8> = notes.iter().map(|n| n.1).collect();
        assert_eq!(keys, [36, 38, 49, 42, 42, 36, 38, 42]);
        assert_eq!(started, [0, 1, 3, 2, 0, 1, 2]);
        let bars: std::vec::Vec<u64> = notes.iter().map(|n| n.0 / 16).collect();
        assert_eq!(
            bars,
            [0, 1, 2, 3, 4, 5, 6, 7],
            "a hit at each bar's start: no gap, no overlap"
        );
    }

    // REQ: DRM-4
    #[test]
    fn the_menus_tempo_and_swing_replace_the_patterns() {
        let mut p = Pattern::new();
        p.bpm_centi = 12_400;
        p.swing_permille = 540;
        apply(&mut p, 0, 0);
        assert_eq!((p.bpm_centi, p.swing_permille), (12_400, 540));
        apply(&mut p, 130, 60);
        assert_eq!((p.bpm_centi, p.swing_permille), (13_000, 600));
        apply(&mut p, 500, 99);
        assert_eq!((p.bpm_centi, p.swing_permille), (20_000, 750));
    }

    // REQ: DRM-5
    #[test]
    fn an_edit_that_shortens_the_pattern_playing_moves_the_feeds_end() {
        // Pattern 0: two bars, kicks on steps 0 and 16; pattern 1: one bar, a snare on step 0. In step 4 the grid
        // editor cuts pattern 0 to one bar with kicks on 0 and 8; in step 10 pattern 1 is picked. Pattern 1 must
        // start where the edited pattern now ends (step 16), not where it used to (32).
        let mut pats = std::vec![pattern(36, 2, &[0, 16]), pattern(38, 1, &[0])];
        let edited = pattern(36, 1, &[0, 8]);
        let mut cue = Cue::new();
        cue.set_bank(2, 0);
        let mut seq = std::boxed::Box::new(Sequencer::new());
        let mut feed = Feed::new();
        let next = |seq: &mut Sequencer, cue: &mut Cue, pats: &[Pattern]| {
            let i = cue.take_next()?;
            let p = &pats[usize::from(i)];
            assert!(seq.submit(p));
            Some((i, p.length_ticks()))
        };
        assert!(feed.first(&mut seq, |s| next(s, &mut cue, &pats)));
        seq.handle(SeqEvent::Start);
        let step_blocks = 6000 / BLOCK;
        let mut notes = std::vec::Vec::new();
        for b in 0..blocks(3) {
            if b == 4 * step_blocks {
                pats[0] = edited;
                assert!(seq.edit(&edited));
                feed.edited(&seq);
                assert_eq!(feed.queued(), None);
            }
            if b == 10 * step_blocks {
                cue.select(1);
            }
            feed.before_block(&mut seq, |s| next(s, &mut cue, &pats));
            seq.run_block();
            feed.after_block(&seq);
            for &(frame, kind) in seq.last_events() {
                if let EventKind::NoteOn { note, .. } = kind {
                    let sample = seq.now() - BLOCK as u64 + u64::from(frame);
                    notes.push((seq.clock().tick_at(sample + 1) / u64::from(STEP_TICKS), note));
                }
            }
        }
        assert_eq!(notes, [(0, 36), (8, 36), (16, 38), (32, 38)]);
        assert_eq!(feed.playing(), 1);
    }

    /// The roles' bits.
    fn has(roles: &[Role]) -> u32 {
        roles.iter().fold(0, |m, r| m | 1 << r.index())
    }

    // REQ: DRM-6
    #[test]
    fn a_full_kit_plays_each_generator_note_on_its_role() {
        let all = has(&Role::ALL);
        // Every role's own key plays itself, but for the generator's perc on 49 (not a crash).
        for r in Role::ALL.into_iter().filter(|&r| r != Role::Crash) {
            assert_eq!(gen_key(r.key(), all), Some(r.key()), "{}", r.name());
        }
        // The notes the generator plays (SPEC §13.4.1), as the engines' drum map means them.
        for (note, key) in [
            (36, 36),
            (38, 38),
            (39, 39),
            (40, 40),
            (42, 42),
            (43, 45),
            (44, 44),
            (46, 46),
            (47, 47),
            (49, Role::Perc.key()),
            (50, 50),
            (51, 51),
            (41, 45),
            (48, 50),
            (57, 49),
            (59, 51),
        ] {
            assert_eq!(gen_key(note, all), Some(key), "note {note}");
        }
        // Notes no role is near: left out.
        for note in [0, 34, 60, 127] {
            assert_eq!(gen_key(note, all), None, "note {note}");
        }
    }

    // REQ: DRM-6
    #[test]
    fn a_kit_without_a_role_plays_the_nearest_stand_in_or_nothing() {
        use Role::*;
        // The Oberheim DMX's roles (no pedal hat, congas, cowbell or clave).
        let dmx = has(&[
            Kick, Kick2, Snare, Snare2, Rim, Clap, HatC, HatO, Crash, Ride, TomLo, TomMid, TomHi, Shaker, Tamb, Perc,
        ]);
        assert_eq!(gen_key(44, dmx), Some(42), "pedal hat → closed");
        assert_eq!(gen_key(49, dmx), Some(67), "perc → the kit's perc");
        assert_eq!(gen_key(56, dmx), Some(67), "cowbell → perc");
        assert_eq!(gen_key(75, dmx), Some(37), "clave → rim");
        // A small kit: kick, snare, closed hat.
        let small = has(&[Kick, Snare, HatC]);
        assert_eq!(gen_key(35, small), Some(36));
        assert_eq!(gen_key(39, small), Some(38), "clap → snare");
        assert_eq!(gen_key(40, small), Some(38));
        assert_eq!(gen_key(46, small), Some(42), "open hat → closed");
        assert_eq!(gen_key(51, small), Some(42), "ride → closed hat");
        assert_eq!(gen_key(37, small), Some(38), "rim → snare");
        assert_eq!(gen_key(49, small), None, "no perc nor anything near");
        assert_eq!(gen_key(45, small), None, "no toms");
        // The second snare before the snare for a clap; a crash stands in for nothing but itself here.
        assert_eq!(gen_key(39, has(&[Snare, Snare2])), Some(40));
        assert_eq!(gen_key(52, has(&[Ride])), Some(51));
        // An empty kit plays nothing.
        for note in 0..128 {
            assert_eq!(gen_key(note, 0), None);
        }
    }

    /// A kit image with a 200 Hz kick (36) and a 3 kHz closed hat (42), 0.3 s each at 48 kHz.
    fn two_role_kit() -> std::vec::Vec<u8> {
        use crate::kit::image::KitImage;
        let mut buf = std::vec![0u8; 1 << 17];
        let mut k = KitImage::begin(&mut buf, "Two").unwrap();
        for (role, hz) in [(Role::Kick, 200.0_f32), (Role::HatC, 3_000.0)] {
            let s: std::vec::Vec<i16> = (0..14_400)
                .map(|i| (12_000.0 * crate::dsp::fastmath::sin_cycles(hz * i as f32 / 48_000.0)) as i16)
                .collect();
            k.start_sample(role, 48_000, 0.0, 0.0, 0).unwrap();
            k.push(&s).unwrap();
            k.end_sample().unwrap();
        }
        let n = k.finish().unwrap();
        buf.truncate(n);
        buf
    }

    // REQ: DRM-6, AUD-2
    #[test]
    fn ready_hits_sound_exactly_as_the_fonts_note_ons_without_looking_in_the_font() {
        use crate::kit::image::KitImage;
        use crate::sf2::Font;
        // Kick, snare, closed and open hat (the hats choke each other), 0.2 s each at 48 kHz.
        let mut buf = std::vec![0u8; 1 << 18];
        let mut k = KitImage::begin(&mut buf, "Four").unwrap();
        for (role, hz, db, pan, tune) in [
            (Role::Kick, 100.0_f32, 0.0, 0.0, 0),
            (Role::Snare, 400.0, -3.0, 0.3, 2),
            (Role::HatC, 3_000.0, -6.0, -0.4, 0),
            (Role::HatO, 5_000.0, -6.0, 0.4, -1),
        ] {
            let s: std::vec::Vec<i16> = (0..9_600)
                .map(|i| (12_000.0 * crate::dsp::fastmath::sin_cycles(hz * i as f32 / 48_000.0)) as i16)
                .collect();
            k.start_sample(role, 44_100, db, pan, tune).unwrap();
            k.push(&s).unwrap();
            k.end_sample().unwrap();
        }
        let n = k.finish().unwrap();
        let font = Font::parse(&buf[..n]).unwrap();
        let has = crate::kit::image::roles_of(&font);
        let mut plain = std::boxed::Box::new(Sf2Synth::new(font));
        let mut fast = std::boxed::Box::new(Sf2Synth::new(font));
        for kit in [&mut plain, &mut fast] {
            kit.voice_limit = 3;
            prepare_kit(kit);
        }
        let mut hits = std::boxed::Box::new(KitHits::EMPTY);
        hits.prepare(&mut fast, has);
        assert_eq!(hits.count(), 4);
        assert!(fast.ready(9, 60).is_none(), "a key without a zone");
        let before = fast.lookups;
        // Hits over 600 blocks: several in one block, a pedal hat (44: the closed hat stands in), the open hat cut by
        // a closed one, more hits than voices (stealing), a note-off, a note no role is near, velocity 0.
        let on = |data1, data2| OutsideNote {
            frame: 0,
            status: 0x99,
            data1,
            data2,
        };
        let mut plan: std::vec::Vec<(usize, OutsideNote)> = std::vec::Vec::new();
        for bar in 0..4 {
            let b = bar * 150;
            plan.extend([(b, on(36, 127)), (b, on(46, 90)), (b, on(38, 64)), (b + 40, on(42, 30))]);
            plan.extend([
                (b + 40, on(44, 100)),
                (b + 75, on(36, 1)),
                (b + 75, on(60, 100)),
                (b + 76, on(38, 0)),
            ]);
            plan.push((
                b + 90,
                OutsideNote {
                    status: 0x89,
                    ..on(36, 0)
                },
            ));
        }
        let (mut a, mut b) = (std::vec::Vec::new(), std::vec::Vec::new());
        for block in 0..600 {
            for (_, n) in plan.iter().filter(|(at, _)| *at == block) {
                play_outside(&mut plain, n, has);
                hits.play(&mut fast, n, has);
            }
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            plain.render(&mut l, &mut r);
            a.extend(l.iter().chain(r.iter()));
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            fast.render(&mut l, &mut r);
            b.extend(l.iter().chain(r.iter()));
        }
        assert!(crate::testkit::peak(&a) > 0.05, "the hits sound");
        let first = a.iter().zip(&b).position(|(x, y)| x != y);
        assert_eq!(first, None, "the ready hits differ from the font's");
        assert_eq!(fast.lookups, before, "a ready hit looked in the font");
        assert!(plain.lookups > before, "the plain kit's hits look in the font");
    }

    /// The board's block for the engines generator with a kit (SPEC §16.12): the synth's block with its drum part
    /// (0) played outside through `kit` into that part's bus; the audio, and each block's outside notes.
    fn render_with_kit(
        s: &mut crate::synth::Synth,
        kit: &mut Sf2Synth<'_>,
        has: u32,
        blocks: usize,
    ) -> (std::vec::Vec<f32>, std::vec::Vec<(usize, OutsideNote)>) {
        use crate::synth::PartBuses;
        let (mut audio, mut notes) = (std::vec::Vec::new(), std::vec::Vec::new());
        for b in 0..blocks {
            s.begin_block();
            for o in s.outside_notes() {
                play_outside(kit, o, has);
                notes.push((b, *o));
            }
            s.clear_outside();
            let mut buses = std::boxed::Box::new(PartBuses::new());
            let (mut all, _) = s.split_voices(crate::MAX_VOICES);
            all.control();
            let sounding = all.render(&mut buses);
            assert_eq!(sounding & 1, 0, "no voice on the drum part");
            kit.render(&mut buses.left[0], &mut buses.right[0]);
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.finish_block(&buses, sounding | 1, &mut l, &mut r);
            audio.extend(l.iter().zip(r.iter()).map(|(a, b)| a + b));
        }
        (audio, notes)
    }

    // REQ: DRM-6
    #[test]
    fn the_generators_drum_part_plays_the_kit_in_its_block_through_the_parts_bus() {
        use crate::event::{Event, EventKind};
        use crate::params::ids;
        use crate::seq::SeqEvent;
        use crate::seq::pattern::{Step, StepDiv};
        use crate::sf2::Font;
        let img = two_role_kit();
        let font = Font::parse(&img).unwrap();
        let has = crate::kit::image::roles_of(&font);
        let run = |volume: f32| {
            let mut s = std::boxed::Box::new(crate::synth::Synth::new());
            let mut kit = std::boxed::Box::new(Sf2Synth::new(font));
            s.set_outside_part(Some(0));
            let set = |s: &mut crate::synth::Synth, id, value| {
                s.handle_event(&Event::now(EventKind::SetParam { part: 0, id, value }))
            };
            set(&mut s, ids::PART_VOLUME, volume);
            // Kick on step 0, a pedal hat (44: the kit has none, its closed hat stands in) on step 8, at 120 BPM.
            let mut p = std::boxed::Box::new(Pattern::new());
            p.bpm_centi = 12_000;
            let mut steps = [Step::REST; 16];
            steps[0] = Step::note(36, 120, 1);
            steps[8] = Step::note(44, 120, 1);
            p.add_track(0, StepDiv::Sixteenth, &steps);
            s.sequencer().submit(&p);
            s.handle_event(&Event::now(EventKind::Seq(SeqEvent::Start)));
            render_with_kit(&mut s, &mut kit, has, 2_000)
        };
        let (audio, notes) = run(1.0);
        crate::testkit::assert_finite(&audio);
        let ons: std::vec::Vec<(usize, u8)> = notes
            .iter()
            .filter(|(_, n)| n.status == 0x99)
            .map(|&(b, n)| (b, n.data1))
            .collect();
        assert_eq!(ons.first().map(|o| o.1), Some(36), "{ons:?}");
        let hat = ons.iter().find(|o| o.1 == 44).copied().expect("the hat's note");
        // The kick: silent before its block, heard from it or the next (SF2's default 1 ms volume-envelope delay:
        // a kit's hit is at most ~1.7 ms after the engines' would be). The hat (its own 3 kHz) likewise.
        let block_rms = |b: usize| crate::testkit::rms(&audio[b * BLOCK..(b + 1) * BLOCK]);
        let kick = ons[0].0;
        let first = audio.iter().position(|x| *x != 0.0).expect("sound") / BLOCK;
        assert!(
            (kick..=kick + 1).contains(&first),
            "kick block {kick}, first sound {first}"
        );
        assert!(block_rms(kick + 2) > 0.01, "the kick sounds: {}", block_rms(kick + 2));
        let quiet_before_hat = (hat.0 - 40..=hat.0).map(block_rms).fold(0.0_f32, f32::max);
        let hat_rms = block_rms(hat.0 + 2);
        assert!(
            hat_rms > 2.0 * quiet_before_hat.max(1e-4),
            "the hat's onset: {hat_rms} after {quiet_before_hat}"
        );
        // The part's volume applies to the kit (it is the part's bus): at 0 the kit is silent.
        let (muted, _) = run(0.0);
        assert!(crate::testkit::peak(&muted) < 1e-4, "{}", crate::testkit::peak(&muted));
    }

    // REQ: DRM-6
    #[test]
    fn note_offs_dont_cut_a_kits_hit_and_unknown_notes_are_left_out() {
        use crate::sf2::Font;
        let img = two_role_kit();
        let font = Font::parse(&img).unwrap();
        let has = crate::kit::image::roles_of(&font);
        let mut kit = Sf2Synth::new(font);
        let on = |data1| OutsideNote {
            frame: 0,
            status: 0x99,
            data1,
            data2: 100,
        };
        play_outside(&mut kit, &on(36), has);
        play_outside(
            &mut kit,
            &OutsideNote {
                status: 0x89,
                data2: 0,
                ..on(36)
            },
            has,
        );
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        for _ in 0..100 {
            kit.render(&mut l, &mut r);
        }
        assert_eq!(kit.active(), 1, "the kick plays on after its note-off");
        // A note no role is near (60): nothing; an all-sound-off: silence.
        play_outside(&mut kit, &on(60), has);
        assert_eq!(kit.active(), 1);
        play_outside(
            &mut kit,
            &OutsideNote {
                status: 0xB9,
                data1: 120,
                data2: 0,
                ..on(0)
            },
            has,
        );
        kit.render(&mut l, &mut r);
        assert_eq!(kit.active(), 0);
    }

    // REQ: DRM-6
    #[test]
    fn a_prepared_kit_is_silent_and_sends_nothing_of_its_own() {
        use crate::sf2::Font;
        let img = two_role_kit();
        let mut kit = Sf2Synth::new(Font::parse(&img).unwrap());
        prepare_kit(&mut kit);
        let (mut l, mut r, mut sends) = ([0.0; BLOCK], [0.0; BLOCK], [[0.0; BLOCK]; 2]);
        kit.render_fx(&mut l, &mut r, &mut sends);
        assert_eq!(kit.active(), 0);
        assert!(l.iter().chain(r.iter()).all(|x| *x == 0.0));
        // A hit then: heard, with no reverb or chorus send (an unprepared synth sends GM's defaults).
        kit.handle(0x99, 36, 100);
        for _ in 0..4 {
            kit.render_fx(&mut l, &mut r, &mut sends);
        }
        assert!(crate::testkit::peak(&l) > 0.0);
        assert!(sends.iter().flatten().all(|x| *x == 0.0));
        let mut plain = Sf2Synth::new(Font::parse(&img).unwrap());
        plain.handle(0x99, 36, 100);
        let mut sends = [[0.0; BLOCK]; 2];
        for _ in 0..4 {
            plain.render_fx(&mut l, &mut r, &mut sends);
        }
        assert!(crate::testkit::peak(&sends[0]) > 0.0);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The synth: voices, parts and the master mix; `process_block` makes one block of audio (SPEC §4.2).

use crate::dsp::wavetable::WavetablePool;
use crate::engine::EngineKind;
use crate::engine::VoiceCtx;
use crate::event::{Event, EventKind};
use crate::fx::limiter::Limiter;
use crate::fx::{FxChain, SendBuses};
use crate::midi::router::{PartAction, Router};
use crate::multi::Multi;
use crate::params::{self, ParamId, Scope, ids};
use crate::patch::Patch;
use crate::voice::{MidiState, PendingNote, Voice, VoiceState};
use crate::voice_alloc::{self, Allocation, PartLimits, PartMode, VoiceInfo};
use crate::{BLOCK, MAX_VOICES, NUM_PARTS};

/// Wavetable samples copied from the table source per block (2 KB: ~12,000 cycles from flash on the board, ~9 % of a
/// block). A table (16,256 samples) takes 16 blocks, 11 ms; until then its voices are silent.
pub const TABLE_LOAD_CHUNK: usize = 1024;

/// A note for the part played outside the synth (SPEC §16.12, DRM-6: the generator's drum part on a sample kit,
/// through core 0's SoundFont synth): a MIDI message on channel 10 and the frame of the block it falls in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutsideNote {
    pub frame: u8,
    /// `0x99` note-on, `0x89` note-off, `0xB9` all sound off (data 1 = 120) or all notes off (123).
    pub status: u8,
    pub data1: u8,
    pub data2: u8,
}

/// Outside notes kept between two [`Synth::clear_outside`] (a block's worth: a block is 0.67 ms, a drum step
/// ~100 ms, so a step's hits with room to spare; more are dropped and counted).
pub const OUTSIDE_MAX: usize = 8;

/// No part is played outside.
const NO_OUTSIDE: u8 = 0xFF;

/// One stereo bus per part.
pub struct PartBuses {
    pub left: [[f32; BLOCK]; NUM_PARTS],
    pub right: [[f32; BLOCK]; NUM_PARTS],
}

impl Default for PartBuses {
    fn default() -> Self {
        Self::new()
    }
}

impl PartBuses {
    pub const fn new() -> Self {
        PartBuses {
            left: [[0.0; BLOCK]; NUM_PARTS],
            right: [[0.0; BLOCK]; NUM_PARTS],
        }
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// Adds `other`'s buses of the parts set in `parts` (a bit per part) into these.
    pub fn add(&mut self, other: &PartBuses, parts: u8) {
        for p in (0..NUM_PARTS).filter(|&p| parts & (1 << p) != 0) {
            for (a, b) in self.left[p].iter_mut().zip(other.left[p].iter()) {
                *a += *b;
            }
            for (a, b) in self.right[p].iter_mut().zip(other.right[p].iter()) {
                *a += *b;
            }
        }
    }
}

/// What every voice reads during a block: patches, part settings and wavetables. Shared (read only) by both
/// voice groups while they render, possibly on two cores (DECISIONS D-16).
#[derive(Clone, Copy)]
struct VoiceShared<'a> {
    patches: &'a [Patch; NUM_PARTS],
    multi: &'a Multi,
    parts: &'a [PartState; NUM_PARTS],
    wavetables: &'a WavetablePool,
}

/// A run of voices that one core updates and renders for this block (from [`Synth::split_voices`]).
pub struct VoiceGroup<'a> {
    voices: &'a mut [Voice],
    shared: VoiceShared<'a>,
}

impl VoiceGroup<'_> {
    /// Control-rate updates of the group's sounding voices.
    pub fn control(&mut self) {
        let a4 = self.shared.multi.get(ids::MASTER_A4);
        for v in self.voices.iter_mut().filter(|v| !v.is_free()) {
            let p = usize::from(v.part);
            let (Some(patch), Some(part), Some(state)) = (
                self.shared.patches.get(p),
                self.shared.multi.parts.get(p),
                self.shared.parts.get(p),
            ) else {
                continue;
            };
            let note = f32::from(v.note) + part.get(ids::PART_TRANSPOSE) + part.get(ids::PART_TUNE) / 100.0;
            let midi = MidiState {
                pan: part.get(ids::PART_PAN),
                ..state.midi
            };
            v.control(patch, &VoiceCtx { note, a4_hz: a4 }, &midi, self.shared.wavetables);
        }
    }

    /// Renders the group's voices into `buses` (which must be silent: fresh or cleared). Returns a bit per part that
    /// had a sounding voice (the other buses stay silent).
    pub fn render(&mut self, buses: &mut PartBuses) -> u8 {
        let mut sounding = 0u8;
        for v in self.voices.iter_mut() {
            if v.is_free() {
                continue;
            }
            let p = usize::from(v.part).min(NUM_PARTS - 1);
            sounding |= 1 << p;
            v.render(&mut buses.left[p], &mut buses.right[p], self.shared.wavetables);
        }
        sounding
    }

    /// Voices in the group that are sounding.
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| !v.is_free()).count()
    }

    /// Voices in the group sounding on `part`.
    pub fn part_voices(&self, part: u8) -> usize {
        self.voices.iter().filter(|v| !v.is_free() && v.part == part).count()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockStats {
    /// Voices that are not Idle.
    pub voices_active: u8,
    /// Bit per part with a non-idle voice.
    pub part_activity: u8,
    /// Non-finite samples replaced by 0 so far (should stay 0).
    pub non_finite: u32,
}

/// A voice's relative render cost by its patch's engine, for [`Synth::split_voices`]: thousands of cycles a voice
/// (control and render) on the board, BENCH.md runs 12–13 (sub 7,800–8,000, FM 10,300–10,500, wavetable 10,500 with
/// one oscillator to 13,400 with two, drums ~6,700).
fn split_cost(p: &Patch) -> u32 {
    match crate::engine::EngineKind::of(p) {
        crate::engine::EngineKind::Sub => 8,
        crate::engine::EngineKind::Fm => 10,
        crate::engine::EngineKind::Wavetable => 13,
        crate::engine::EngineKind::Drum => 7,
    }
}

/// CPU cycles each stage of one block took (from [`Synth::process_block_timed`]; PLAN M0.4).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockTiming {
    /// Pending notes and control-rate updates (envelopes, LFOs, matrix, coefficients).
    pub control: u32,
    /// All voices rendered into their part buses.
    pub voices: u32,
    /// Part volumes and effect sends.
    pub mix: u32,
    /// Reading the effect settings.
    pub fx_configure: u32,
    /// Chorus, delay, reverb.
    pub fx: [u32; 3],
    /// Effects time not inside one of the three (should be small).
    pub fx_other: u32,
    /// EQ, master volume, limiter.
    pub master: u32,
}

impl BlockTiming {
    pub fn total(&self) -> u32 {
        self.control
            .wrapping_add(self.voices)
            .wrapping_add(self.mix)
            .wrapping_add(self.fx_configure)
            .wrapping_add(self.fx[0])
            .wrapping_add(self.fx[1])
            .wrapping_add(self.fx[2])
            .wrapping_add(self.fx_other)
            .wrapping_add(self.master)
    }
}

/// Held notes of a mono/legato part, oldest first (last-note priority, REQ VOI-6).
#[derive(Clone, Copy, Debug)]
struct NoteStack {
    notes: [u8; 16],
    len: usize,
}

impl NoteStack {
    const fn new() -> Self {
        NoteStack { notes: [0; 16], len: 0 }
    }

    fn remove(&mut self, note: u8) {
        if let Some(i) = self.notes[..self.len].iter().position(|&n| n == note) {
            self.notes.copy_within(i + 1..self.len, i);
            self.len -= 1;
        }
    }

    /// Push `note` as the newest (moving it to the top if it is already held; the oldest drops out when full).
    fn push(&mut self, note: u8) {
        self.remove(note);
        if self.len == self.notes.len() {
            self.notes.copy_within(1.., 0);
            self.len -= 1;
        }
        self.notes[self.len] = note;
        self.len += 1;
    }

    fn top(&self) -> Option<u8> {
        self.len.checked_sub(1).map(|i| self.notes[i])
    }
}

/// Per-part controller state.
#[derive(Clone, Copy, Debug)]
struct PartState {
    sustain: bool,
    midi: MidiState,
    held: NoteStack,
    /// Velocity of the newest held note (used when returning to an older held note).
    velocity: u8,
}

impl PartState {
    const fn new() -> Self {
        PartState {
            sustain: false,
            midi: MidiState::new(),
            held: NoteStack::new(),
            velocity: 100,
        }
    }
}

pub struct Synth {
    multi: Multi,
    patches: [Patch; NUM_PARTS],
    voices: [Voice; MAX_VOICES],
    /// Voices whose note-off came while the sustain pedal was down.
    held: [bool; MAX_VOICES],
    parts: [PartState; NUM_PARTS],
    router: Router,
    age: u32,
    /// Gains used at the end of the last block, so volume changes glide across a block (AUD-7).
    part_gain: [f32; NUM_PARTS],
    master_gain: f32,
    limiter: Limiter,
    fx: FxChain,
    /// Program changes waiting for the owner to load the patch (the library lives with the flash, on core 0).
    program_requests: [Option<(u16, u8)>; NUM_PARTS],
    /// Send levels (chorus, delay, reverb) per part at the end of the last block, so they glide (AUD-7).
    send_gain: [[f32; 3]; NUM_PARTS],
    /// Wavetables used by the parts' patches (SPEC §6.4).
    wavetables: WavetablePool,
    /// Prepared factory tables to copy into the pool (the firmware's flash image, SPEC §6.4); without one, tables
    /// are generated, which takes ~0.5 s per table on the board.
    table_source: Option<&'static [i16]>,
    /// While set, no table is copied from the source (`set_table_hold`: the board's flash is being written, PLAN M6.3).
    table_hold: bool,
    /// The step sequencer (SPEC §13.5); its events are applied at the start of every block.
    seq: crate::seq::Sequencer,
    /// The frame of the event being handled (a note-on's start offset).
    frame: u8,
    non_finite: u32,
    /// The part whose notes go out instead of to voices ([`Synth::set_outside_part`]), and those notes so far.
    outside_part: u8,
    outside: [OutsideNote; OUTSIDE_MAX],
    outside_len: u8,
    outside_dropped: u32,
    /// Voices refreshed by `patch_changed` (tests: a filter sweep mustn't refresh them).
    #[cfg(test)]
    refreshes: u32,
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

/// `max`/`min` rather than `f32::clamp`: NaN becomes `lo` instead of passing through.
fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

impl Synth {
    /// All parts silent, default multi and patches. A `const fn`, so firmware can keep it in a `static`.
    pub const fn new() -> Self {
        const PATCH: Patch = Patch::new();
        let mut voices = [Voice::new(1); MAX_VOICES];
        let mut i = 0;
        while i < MAX_VOICES {
            voices[i] = Voice::new(i as u32 + 1);
            i += 1;
        }
        let multi = Multi::new();
        // Start the volume glides at the default volumes (no fade-in on the first block).
        let mut part_gain = [0.0; NUM_PARTS];
        let mut p = 0;
        while p < NUM_PARTS {
            part_gain[p] = params::PARAMS[params::NUM_PATCH_PARAMS + 3].default; // part.volume
            p += 1;
        }
        Synth {
            multi,
            patches: [PATCH; NUM_PARTS],
            voices,
            held: [false; MAX_VOICES],
            parts: [PartState::new(); NUM_PARTS],
            router: Router::new(),
            age: 0,
            part_gain,
            master_gain: params::PARAMS[params::PARAMS.len() - params::NUM_MASTER_PARAMS].default, // master.volume
            limiter: Limiter::new(),
            fx: FxChain::new(),
            program_requests: [None; NUM_PARTS],
            send_gain: [[0.0; 3]; NUM_PARTS],
            wavetables: WavetablePool::new(),
            table_source: None,
            table_hold: false,
            seq: crate::seq::Sequencer::new(),
            frame: 0,
            non_finite: 0,
            outside_part: NO_OUTSIDE,
            outside: [OutsideNote {
                frame: 0,
                status: 0,
                data1: 0,
                data2: 0,
            }; OUTSIDE_MAX],
            outside_len: 0,
            outside_dropped: 0,
            #[cfg(test)]
            refreshes: 0,
        }
    }

    /// Plays `part` outside the synth (SPEC §16.12, DRM-6), or no part (`None`): from now on its note-ons, note-offs,
    /// all-sound-off and all-notes-off (also a panic's) start no voice and are kept as [`OutsideNote`]s for
    /// [`outside_notes`](Self::outside_notes); everything else (patch, volume, sends) stays the part's. Voices the part
    /// already sounds play on.
    pub fn set_outside_part(&mut self, part: Option<u8>) {
        self.outside_part = match part {
            Some(p) if usize::from(p) < NUM_PARTS => p,
            _ => NO_OUTSIDE,
        };
    }

    /// The part played outside, if any.
    pub fn outside_part(&self) -> Option<u8> {
        (self.outside_part != NO_OUTSIDE).then_some(self.outside_part)
    }

    /// The outside notes since the last [`clear_outside`](Self::clear_outside), in the order they came. Read them
    /// once a block after [`begin_block`](Self::begin_block) (so the frames are this block's), then clear them.
    pub fn outside_notes(&self) -> &[OutsideNote] {
        self.outside.get(..usize::from(self.outside_len)).unwrap_or(&[])
    }

    pub fn clear_outside(&mut self) {
        self.outside_len = 0;
    }

    /// Outside notes dropped since power-up because more than [`OUTSIDE_MAX`] came between two takes.
    pub fn outside_dropped(&self) -> u32 {
        self.outside_dropped
    }

    /// Keeps an outside note (at the event's frame); false if `part` isn't the outside part. Not inlined: one copy
    /// for its callers (core 1's code is in SRAM, D-7).
    #[inline(never)]
    fn outside(&mut self, part: u8, status: u8, data1: u8, data2: u8) -> bool {
        if part != self.outside_part {
            return false;
        }
        match self.outside.get_mut(usize::from(self.outside_len)) {
            Some(slot) => {
                *slot = OutsideNote {
                    frame: self.frame,
                    status,
                    data1,
                    data2,
                };
                self.outside_len += 1;
            }
            None => self.outside_dropped = self.outside_dropped.wrapping_add(1),
        }
        true
    }

    /// Replace a part's patch (copied). Voices of that part pick up the new settings.
    pub fn load_patch(&mut self, part: usize, patch: &Patch) {
        if let Some(slot) = self.patches.get_mut(part) {
            *slot = patch.clone();
            self.ensure_wavetables();
            self.patch_changed(part as u8);
        }
    }

    /// Tables come from `tables` from now on: table `id` is `tables[id · TABLE_LEN ..][..TABLE_LEN]` (the layout of
    /// `firmware/assets/wavetables.bin`). Ignored if it is too short to hold every factory table.
    pub fn set_wavetable_source(&mut self, tables: &'static [i16]) {
        use crate::dsp::wavetable::{NUM_TABLES, TABLE_LEN};
        if tables.len() >= NUM_TABLES * TABLE_LEN {
            self.table_source = Some(tables);
        }
    }

    /// Whether a table is still being copied from the source (voices using it are silent until it is done). The
    /// board writes flash only when this is `false` (PLAN M6.3: the source is in flash).
    pub fn table_loading(&self) -> bool {
        self.table_source.is_some() && self.wavetables.next_load().is_some()
    }

    /// `true`: tables stop being copied from the source until `set_table_hold(false)` (a table being loaded stays
    /// unfinished, its voices silent); nothing is read from the source meanwhile. For the board's flash writes.
    pub fn set_table_hold(&mut self, hold: bool) {
        self.table_hold = hold;
    }

    /// Lends a wavetable slot as plain memory (`TABLE_LEN` samples, 32 KB), for the board to keep audio in while
    /// flash is written (PLAN M6.3): one no part's patch uses, else one whose parts have no voice sounding (their
    /// notes stay silent until it is given back and the table copied in again). The pointer stays valid and
    /// untouched by the synth (no voice reads it, no table is put there) until
    /// [`give_back_table`](Self::give_back_table). `None` when every slot holds a table a sounding voice plays.
    pub fn lend_table(&mut self) -> Option<core::ptr::NonNull<[i16; crate::dsp::wavetable::TABLE_LEN]>> {
        let wanted = self.wanted_tables();
        if let Some((_, data)) = self.wavetables.lend(&wanted) {
            return Some(core::ptr::NonNull::from(data));
        }
        let sounding = self.sounding_tables();
        self.wavetables
            .lend(&sounding)
            .map(|(_, data)| core::ptr::NonNull::from(data))
    }

    /// Ends [`lend_table`](Self::lend_table); a table a patch wants that was lent is copied in again.
    pub fn give_back_table(&mut self) {
        self.wavetables.give_back();
        self.ensure_wavetables();
    }

    /// The tables voices are playing now.
    fn sounding_tables(&self) -> heapless::Vec<u8, { 2 * NUM_PARTS }> {
        let mut out: heapless::Vec<u8, { 2 * NUM_PARTS }> = heapless::Vec::new();
        for v in self.voices.iter().filter(|v| !v.is_free()) {
            let Some(p) = self.patches.get(usize::from(v.part)) else {
                continue;
            };
            if EngineKind::of(p) != EngineKind::Wavetable {
                continue;
            }
            for id in [p.get(ids::WT_OSC1_TABLE) as u8, p.get(ids::WT_OSC2_TABLE) as u8] {
                if !out.contains(&id) {
                    let _ = out.push(id);
                }
            }
        }
        out
    }

    /// The tables the parts' wavetable patches use.
    fn wanted_tables(&self) -> heapless::Vec<u8, { 2 * NUM_PARTS }> {
        let mut wanted: heapless::Vec<u8, { 2 * NUM_PARTS }> = heapless::Vec::new();
        for p in self
            .patches
            .iter()
            .filter(|p| EngineKind::of(p) == EngineKind::Wavetable)
        {
            for id in [p.get(ids::WT_OSC1_TABLE) as u8, p.get(ids::WT_OSC2_TABLE) as u8] {
                if !wanted.contains(&id) {
                    let _ = wanted.push(id);
                }
            }
        }
        wanted
    }

    /// The step sequencer: submit patterns, read its output (`take_out`, `last_events`).
    pub fn sequencer(&mut self) -> &mut crate::seq::Sequencer {
        &mut self.seq
    }

    pub fn patch(&self, part: usize) -> Option<&Patch> {
        self.patches.get(part)
    }

    /// A program change waiting to be carried out: (part, bank, program). The owner loads the patch from the
    /// library and calls `load_patch` (see `storage::library::apply_program_requests`).
    pub fn take_program_request(&mut self) -> Option<(u8, u16, u8)> {
        for (part, r) in self.program_requests.iter_mut().enumerate() {
            if let Some((bank, program)) = r.take() {
                return Some((part as u8, bank, program));
            }
        }
        None
    }

    /// Replaces the whole multi (part settings, FX, master). Part patches are loaded separately.
    pub fn load_multi(&mut self, m: &Multi) {
        self.multi = m.clone();
    }

    /// (part, note, state, level) of voice `i`.
    pub fn voice_info(&self, i: usize) -> Option<(u8, u8, VoiceState, f32)> {
        self.voices.get(i).map(|v| (v.part, v.note, v.state(), v.level()))
    }

    pub fn multi(&self) -> &Multi {
        &self.multi
    }

    pub fn multi_mut(&mut self) -> &mut Multi {
        &mut self.multi
    }

    pub fn handle_event(&mut self, ev: &Event) {
        self.frame = ev.frame.min(BLOCK as u8 - 1);
        match ev.kind {
            EventKind::Seq(e) => self.seq.handle(e),
            EventKind::Panic => {
                if self.outside_part != NO_OUTSIDE {
                    self.outside(self.outside_part, 0xB9, 120, 0);
                }
                for v in self.voices.iter_mut() {
                    v.steal(None);
                }
                self.held = [false; MAX_VOICES];
                for p in self.parts.iter_mut() {
                    p.sustain = false;
                }
            }
            EventKind::SetParam { part, id, value } => self.set_param(part, id, value),
            // Patch slots are firmware work (later); nothing to load from yet.
            EventKind::LoadPatch { .. } => {}
            // MIDI clock is used by the sequencer (Phase 7).
            EventKind::Clock(c) => self.seq.midi_clock(c),
            ref kind => {
                // One event gives at most one action per part. Collect them, then apply (the router reads
                // `multi`, and applying changes `self`).
                let mut actions: heapless::Vec<PartAction, NUM_PARTS> = heapless::Vec::new();
                self.router.route(&self.multi, kind, &mut |action| {
                    let _ = actions.push(action);
                });
                for action in actions {
                    self.apply(action);
                }
            }
        }
    }

    fn apply(&mut self, action: PartAction) {
        let out = match action {
            PartAction::NoteOn { part, note, velocity } => self.outside(part, 0x99, note, velocity),
            PartAction::NoteOff { part, note, .. } => self.outside(part, 0x89, note, 0),
            PartAction::AllSoundOff { part } => self.outside(part, 0xB9, 120, 0),
            PartAction::AllNotesOff { part } => self.outside(part, 0xB9, 123, 0),
            _ => false,
        };
        if out {
            return;
        }
        match action {
            PartAction::NoteOn { part, note, velocity } => self.note_on(part, note, velocity),
            PartAction::NoteOff { part, note, .. } => self.note_off(part, note),
            PartAction::Sustain { part, on } => self.sustain(part, on),
            PartAction::PitchBend { part, value } => {
                if let Some(p) = self.parts.get_mut(usize::from(part)) {
                    p.midi.pitch_bend = f32::from(value) / 8192.0;
                }
            }
            PartAction::Aftertouch { part, value } => {
                if let Some(p) = self.parts.get_mut(usize::from(part)) {
                    p.midi.aftertouch = f32::from(value) / 127.0;
                }
            }
            PartAction::Controller { part, cc, value } => self.controller(part, cc, value),
            PartAction::SetParam { part, id, value } => self.set_param(part, id, value),
            // The synth can't read flash itself: it records the request for its owner (`take_program_request`).
            PartAction::Program { part, bank, program } => {
                if let Some(r) = self.program_requests.get_mut(usize::from(part)) {
                    *r = Some((bank, program));
                }
            }
            PartAction::AllSoundOff { part } => {
                for (i, v) in self.voices.iter_mut().enumerate() {
                    if v.part == part {
                        v.steal(None);
                        self.held[i] = false;
                    }
                }
            }
            PartAction::AllNotesOff { part } => {
                for (i, v) in self.voices.iter_mut().enumerate() {
                    if v.part == part {
                        v.note_off();
                        self.held[i] = false;
                        // A note still waiting for a steal fade is dropped too.
                        if v.pending().is_some_and(|n| n.part == part) {
                            v.take_pending();
                        }
                    }
                }
            }
            PartAction::ResetControllers { part } => {
                if let Some(p) = self.parts.get_mut(usize::from(part)) {
                    let pan = p.midi.pan;
                    p.midi = MidiState {
                        pan,
                        ..MidiState::new()
                    };
                }
                self.sustain(part, false);
            }
        }
    }

    fn limits(&self) -> [PartLimits; NUM_PARTS] {
        let mut out = [PartLimits {
            mode: PartMode::Poly,
            max_voices: MAX_VOICES as u8,
            reserved: 0,
        }; NUM_PARTS];
        for (i, l) in out.iter_mut().enumerate() {
            let mode = match self.patches[i].get(ids::VOICE_MODE) as u8 {
                1 => PartMode::Mono,
                2 => PartMode::Legato,
                _ => PartMode::Poly,
            };
            let part = &self.multi.parts[i];
            *l = PartLimits {
                mode,
                max_voices: part.max_voices(),
                reserved: part.reserved(),
            };
        }
        out
    }

    fn mode(&self, part: u8) -> PartMode {
        match self
            .patches
            .get(usize::from(part))
            .map(|p| p.get(ids::VOICE_MODE) as u8)
        {
            Some(1) => PartMode::Mono,
            Some(2) => PartMode::Legato,
            _ => PartMode::Poly,
        }
    }

    fn note_on(&mut self, part: u8, note: u8, velocity: u8) {
        // Drums: a closed hat chokes the part's open hats (steal fade, SPEC §13.4.1).
        if self
            .patches
            .get(usize::from(part))
            .is_some_and(|p| EngineKind::of(p) == EngineKind::Drum)
            && crate::engine::drum::CLOSED_HAT_NOTES.contains(&note)
        {
            for v in self.voices.iter_mut() {
                if !v.is_free() && v.part == part && v.note == crate::engine::drum::OPEN_HAT_NOTE {
                    v.steal(None);
                }
            }
        }
        if self.mode(part) != PartMode::Poly
            && let Some(state) = self.parts.get_mut(usize::from(part))
        {
            state.held.push(note);
            state.velocity = velocity;
        }
        let mut info = [VoiceInfo {
            part: 0,
            note: 0,
            state: VoiceState::Idle,
            age: 0,
            level: 0.0,
            pending_part: None,
        }; MAX_VOICES];
        for (slot, v) in info.iter_mut().zip(self.voices.iter()) {
            *slot = VoiceInfo {
                part: v.part,
                note: v.note,
                state: v.state(),
                age: v.age,
                level: v.level(),
                pending_part: v.pending().map(|n| n.part),
            };
        }
        let limits = self.limits();
        self.age = self.age.wrapping_add(1);
        let age = self.age;
        let Some(patch) = self.patches.get(usize::from(part)) else {
            return;
        };
        match voice_alloc::allocate(&info, part, note, &limits) {
            Some(Allocation::Free(i) | Allocation::Retrigger(i)) => {
                let was_idle = self.voices[i].is_free();
                self.voices[i].note_on(patch, part, note, velocity, age, false);
                self.voices[i].set_start_offset(self.frame, was_idle);
                self.held[i] = false;
            }
            Some(Allocation::Reuse { voice, legato }) => {
                let was_idle = self.voices[voice].is_free();
                self.voices[voice].note_on(patch, part, note, velocity, age, legato);
                self.voices[voice].set_start_offset(self.frame, was_idle);
                self.held[voice] = false;
            }
            Some(Allocation::Steal(i)) => {
                self.voices[i].steal(Some(PendingNote {
                    part,
                    note,
                    velocity,
                    age,
                }));
                self.held[i] = false;
            }
            None => {}
        }
    }

    fn note_off(&mut self, part: u8, note: u8) {
        let sustain = self.parts.get(usize::from(part)).is_some_and(|p| p.sustain);
        let mode = self.mode(part);
        if mode != PartMode::Poly
            && let Some(state) = self.parts.get_mut(usize::from(part))
        {
            state.held.remove(note);
            // Releasing the sounding note while older notes are still held returns to the newest of them.
            let back_to = state.held.top();
            let velocity = state.velocity;
            if !sustain
                && let Some(prev) = back_to
                && let Some(patch) = self.patches.get(usize::from(part))
                && let Some(v) = self
                    .voices
                    .iter_mut()
                    .find(|v| v.part == part && v.note == note && v.state() == VoiceState::Playing)
            {
                self.age = self.age.wrapping_add(1);
                v.note_on(patch, part, prev, velocity, self.age, mode == PartMode::Legato);
                return;
            }
        }
        for (i, v) in self.voices.iter_mut().enumerate() {
            let waiting = v.pending().is_some_and(|n| n.part == part && n.note == note);
            let sounding = v.part == part && v.note == note && v.state() == VoiceState::Playing;
            if sustain && (sounding || waiting) {
                self.held[i] = true;
            } else if sounding {
                v.note_off();
            } else if waiting {
                // Released before it could start: drop it, or it would sound for ever.
                v.take_pending();
            }
        }
    }

    fn sustain(&mut self, part: u8, on: bool) {
        let Some(state) = self.parts.get_mut(usize::from(part)) else {
            return;
        };
        state.sustain = on;
        if !on {
            for (i, v) in self.voices.iter_mut().enumerate() {
                if self.held[i] && (v.part == part || v.pending().is_some_and(|n| n.part == part)) {
                    v.note_off();
                    self.held[i] = false;
                }
            }
        }
    }

    fn controller(&mut self, part: u8, cc: u8, value: u8) {
        let Some(patch) = self.patches.get(usize::from(part)) else {
            return;
        };
        let (cc1, cc2) = (patch.get(ids::MATRIX_CC1) as u8, patch.get(ids::MATRIX_CC2) as u8);
        let Some(state) = self.parts.get_mut(usize::from(part)) else {
            return;
        };
        let v = f32::from(value) / 127.0;
        let midi = &mut state.midi;
        match cc {
            1 => midi.mod_wheel = v,
            11 => midi.expression = v,
            _ => {}
        }
        if cc == cc1 {
            midi.cc1 = v;
        }
        if cc == cc2 {
            midi.cc2 = v;
        }
    }

    fn set_param(&mut self, part: u8, id: ParamId, value: f32) {
        match params::scope_index(id) {
            Some((Scope::Patch, _)) => {
                if let Some(p) = self.patches.get_mut(usize::from(part)) {
                    p.set(id, value);
                    if id == ids::WT_OSC1_TABLE || id == ids::WT_OSC2_TABLE || id == ids::ENGINE {
                        self.ensure_wavetables();
                    }
                    if Voice::reads_at_patch_change(id) {
                        self.patch_changed(part);
                    }
                }
            }
            Some((Scope::Part, _)) => {
                if let Some(p) = self.multi.parts.get_mut(usize::from(part)) {
                    p.set(id, value);
                }
            }
            Some((Scope::Fx | Scope::Master, _)) => {
                self.multi.set(id, value);
            }
            None => {}
        }
    }

    /// Makes every table used by a wavetable patch resident. On the PC the pool generates missing tables (slow, but
    /// only when a patch changes); the firmware will copy them from flash instead (PLAN M4.4).
    fn ensure_wavetables(&mut self) {
        let wanted = self.wanted_tables();
        for &id in wanted.iter() {
            let (slot, fill) = self.wavetables.ensure(id, &wanted);
            if fill {
                // From a source (flash) a block at a time (`begin_block`): a 32 KB table takes ~1 ms to read from
                // flash, too long for one block. Without one, generate it now.
                if self.table_source.is_some() {
                    self.wavetables.start_load(slot);
                } else {
                    self.wavetables.fill(slot, id);
                }
            }
        }
    }

    /// Voices of `part` re-read their envelope/LFO/matrix settings.
    fn patch_changed(&mut self, part: u8) {
        let Some(patch) = self.patches.get(usize::from(part)) else {
            return;
        };
        for v in self.voices.iter_mut().filter(|v| v.part == part && !v.is_free()) {
            v.patch_changed(patch);
            #[cfg(test)]
            {
                self.refreshes += 1;
            }
        }
    }

    pub fn process_block(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        self.process_block_timed(left, right, &mut || 0);
    }

    /// [`process_block`](Self::process_block), also returning how many cycles each stage took, read from `clock`
    /// (the firmware passes the CPU cycle counter; PLAN M0.4). With a clock that returns 0 this costs nothing.
    pub fn process_block_timed<C: FnMut() -> u32>(
        &mut self,
        left: &mut [f32; BLOCK],
        right: &mut [f32; BLOCK],
        clock: &mut C,
    ) -> BlockTiming {
        let t0 = clock();
        self.begin_block();
        let mut buses = PartBuses::new();
        let (mut all, _) = self.split_voices(MAX_VOICES);
        all.control();
        let t1 = clock();
        let sounding = all.render(&mut buses);
        let t2 = clock();
        let (mix, fx, master) = self.finish_block_timed(&buses, sounding, None, left, right, clock);
        BlockTiming {
            control: t1.wrapping_sub(t0),
            voices: t2.wrapping_sub(t1),
            mix: mix.wrapping_sub(t2),
            fx_configure: fx.0.wrapping_sub(mix),
            fx: fx.1,
            fx_other: fx
                .2
                .wrapping_sub(fx.0)
                .wrapping_sub(fx.1[0])
                .wrapping_sub(fx.1[1])
                .wrapping_sub(fx.1[2]),
            master: master.wrapping_sub(fx.2),
        }
    }

    /// Step 1 of a block: notes waiting for a steal fade start once the fade is over. Then [`split_voices`]
    /// (Self::split_voices), each group's `control` and `render`, and [`finish_block`](Self::finish_block).
    pub fn begin_block(&mut self) {
        // The sequencer's events for this block, each at its frame.
        self.seq.set_clock_out(self.multi.get(ids::MASTER_CLOCK_OUT) >= 0.5);
        self.seq.set_follow(self.multi.get(ids::MASTER_CLOCK_SOURCE) >= 0.5);
        self.seq.run_block();
        for i in 0..crate::seq::MAX_OUT {
            let Some(&(frame, kind)) = self.seq.last_events().get(i) else {
                break;
            };
            self.handle_event(&Event { frame, kind });
        }
        self.frame = 0;
        // Tables being copied from the source: one more piece (TABLE_LOAD_CHUNK samples) this block.
        if let (false, Some(src), Some((slot, id, _))) =
            (self.table_hold, self.table_source, self.wavetables.next_load())
        {
            let start = usize::from(id) * crate::dsp::wavetable::TABLE_LEN;
            self.wavetables
                .continue_load(slot, src.get(start..).unwrap_or(&[]), TABLE_LOAD_CHUNK);
        }
        for v in self.voices.iter_mut() {
            if v.is_free()
                && let Some(n) = v.take_pending()
                && let Some(patch) = self.patches.get(usize::from(n.part))
            {
                v.note_on(patch, n.part, n.note, n.velocity, n.age, false);
            }
        }
    }

    /// Splits the voices into two groups that can be updated and rendered at the same time (on two cores, D-16):
    /// the first group gets about `first_share`/16 of the sounding voices' cost, the second the rest. The groups are
    /// contiguous runs of the voice array, split where the first group's cost comes nearest its share. A voice's
    /// cost is its engine's (`split_cost`): split by count, two wavetable voices on one core and two drum voices on
    /// the other kept core 1 waiting for core 0 (techno, PLAN M8.33 note), the cores render at the same time.
    pub fn split_voices(&mut self, first_share: usize) -> (VoiceGroup<'_>, VoiceGroup<'_>) {
        let mut costs = [0u32; MAX_VOICES];
        for (c, v) in costs.iter_mut().zip(self.voices.iter()) {
            if !v.is_free() {
                *c = self.patches.get(usize::from(v.part)).map_or(8, split_cost);
            }
        }
        let total: u32 = costs.iter().sum();
        let want = total * first_share.min(MAX_VOICES) as u32;
        // In 16ths of a cost: the first group's cost after each voice, against `want`.
        let (mut at, mut best, mut acc) = (0, want, 0u32);
        for (i, &c) in costs.iter().enumerate() {
            acc += c;
            let d = (acc * MAX_VOICES as u32).abs_diff(want);
            if d < best {
                (at, best) = (i + 1, d);
            }
        }
        if first_share >= MAX_VOICES {
            at = MAX_VOICES;
        }
        let shared = VoiceShared {
            patches: &self.patches,
            multi: &self.multi,
            parts: &self.parts,
            wavetables: &self.wavetables,
        };
        let (a, b) = self.voices.split_at_mut(at);
        (VoiceGroup { voices: a, shared }, VoiceGroup { voices: b, shared })
    }

    /// The rest of a block once the voices are rendered: mix (part volumes and effect sends), effects and master.
    /// `buses` holds all voices (add a second group's buses with [`PartBuses::add`]); `sounding` has a bit per part
    /// with a sounding voice.
    pub fn finish_block(&mut self, buses: &PartBuses, sounding: u8, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        self.finish_block_timed(buses, sounding, None, left, right, &mut || 0);
    }

    /// [`finish_block`](Self::finish_block) with sends from outside the parts for this block (`ext`: mono reverb
    /// in `ext[0]`, chorus in `ext[1]`, added to both channels of those send buses): a SoundFont's per-channel sends
    /// (CC 91/93, SPEC §13.15.1), which its part's one send level can't give.
    pub fn finish_block_sends(
        &mut self,
        buses: &PartBuses,
        sounding: u8,
        ext: Option<&[[f32; BLOCK]; 2]>,
        left: &mut [f32; BLOCK],
        right: &mut [f32; BLOCK],
    ) {
        self.finish_block_timed(buses, sounding, ext, left, right, &mut || 0);
    }

    /// [`finish_block`](Self::finish_block) with the clock read after the mix, after the effects' set-up, after the
    /// effects (with each effect's cycles), and at the end.
    fn finish_block_timed<C: FnMut() -> u32>(
        &mut self,
        buses: &PartBuses,
        sounding: u8,
        ext: Option<&[[f32; BLOCK]; 2]>,
        left: &mut [f32; BLOCK],
        right: &mut [f32; BLOCK],
        clock: &mut C,
    ) -> (u32, (u32, [u32; 3], u32), u32) {
        // 4. Mix: part volume (and the post-volume effect sends), each gliding across the block (AUD-7).
        //    Non-finite samples are replaced by 0 here, before they can reach the effects or the limiter (AUD-6).
        //    A part with no sounding voice has a silent bus: only its gains move on. A send at 0 is skipped.
        left.fill(0.0);
        right.fill(0.0);
        let mut sends = SendBuses::new();
        if let Some(ext) = ext {
            for i in 0..BLOCK {
                let (r, c) = (ext[0][i], ext[1][i]);
                let (r, c) = (if r.is_finite() { r } else { 0.0 }, if c.is_finite() { c } else { 0.0 });
                sends.reverb[0][i] = r;
                sends.reverb[1][i] = r;
                sends.chorus[0][i] = c;
                sends.chorus[1][i] = c;
            }
        }
        let send_ids = [ids::PART_SEND_CHORUS, ids::PART_SEND_DELAY, ids::PART_SEND_REVERB];
        for (p, (bl, br)) in buses.left.iter().zip(buses.right.iter()).enumerate() {
            let part = &self.multi.parts[p];
            // Volume × expression (CC 11: the generator's fades, SPEC §13.15.4).
            let to = clamp(part.get(ids::PART_VOLUME), 0.0, 1.0) * clamp(part.get(ids::PART_EXPRESSION), 0.0, 1.0);
            let from = self.part_gain[p];
            let send_to = send_ids.map(|id| clamp(part.get(id), 0.0, 1.0));
            let send_from = self.send_gain[p];
            self.part_gain[p] = to;
            self.send_gain[p] = send_to;
            if sounding & (1 << p) == 0 {
                continue;
            }
            // The part's signal after its volume.
            let (mut px, mut py) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
            for i in 0..BLOCK {
                let g = from + (to - from) * (i + 1) as f32 / BLOCK as f32;
                let (mut x, mut y) = (bl[i], br[i]);
                if !x.is_finite() || !y.is_finite() {
                    self.non_finite = self.non_finite.saturating_add(1);
                    (x, y) = (0.0, 0.0);
                }
                px[i] = x * g;
                py[i] = y * g;
                left[i] += px[i];
                right[i] += py[i];
            }
            for (k, bus) in [&mut sends.chorus, &mut sends.delay, &mut sends.reverb]
                .into_iter()
                .enumerate()
            {
                let (s0, s1) = (send_from[k], send_to[k]);
                if s0 == 0.0 && s1 == 0.0 {
                    continue;
                }
                for i in 0..BLOCK {
                    let s = s0 + (s1 - s0) * (i + 1) as f32 / BLOCK as f32;
                    bus[0][i] += px[i] * s;
                    bus[1][i] += py[i] * s;
                }
            }
        }
        let t3 = clock();
        // Send effects (chorus, delay, reverb) add their returns to the mix.
        self.fx.configure(&self.multi);
        let t4 = clock();
        let fx = self.fx.process_timed(&sends, left, right, clock);
        let t5 = clock();
        // 6. Master: EQ, volume (gliding), limiter (−1 dBFS), then a hard clip as the last guard.
        let master_to = clamp(self.multi.get(ids::MASTER_VOLUME), 0.0, 1.0);
        let from = self.master_gain;
        for i in 0..BLOCK {
            let g = from + (master_to - from) * (i + 1) as f32 / BLOCK as f32;
            let (l, r) = self.fx.eq.process(left[i], right[i]);
            let (l, r) = self.limiter.process(l * g, r * g);
            left[i] = clamp(l, -1.0, 1.0);
            right[i] = clamp(r, -1.0, 1.0);
        }
        self.master_gain = master_to;
        let t6 = clock();
        (t3, (t4, fx, t5), t6)
    }

    /// Renders voices `range` into `buses` (which must be silent: fresh or cleared). Returns a bit per part that
    /// had a sounding voice (the other buses stay silent).
    pub fn render_voices(&mut self, range: core::ops::Range<usize>, buses: &mut PartBuses) -> u8 {
        let end = range.end.min(MAX_VOICES);
        let start = range.start.min(end);
        let shared = VoiceShared {
            patches: &self.patches,
            multi: &self.multi,
            parts: &self.parts,
            wavetables: &self.wavetables,
        };
        VoiceGroup {
            voices: &mut self.voices[start..end],
            shared,
        }
        .render(buses)
    }

    pub fn stats(&self) -> BlockStats {
        let mut s = BlockStats {
            non_finite: self.non_finite,
            ..BlockStats::default()
        };
        for v in self.voices.iter().filter(|v| !v.is_free()) {
            s.voices_active += 1;
            s.part_activity |= 1 << (v.part & 7);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SAMPLE_RATE;
    use crate::dsp::pitch::cents_between;
    use crate::event::Target;
    use crate::params::ParamId;
    use crate::testkit::{assert_finite, left, max_step, mono, peak, pitch_hz, render_patch, right, rms};

    fn send(s: &mut Synth, kind: EventKind) {
        s.handle_event(&Event::now(kind));
    }

    fn on(s: &mut Synth, to: Target, note: u8) {
        send(
            s,
            EventKind::NoteOn {
                to,
                note,
                velocity: 127,
            },
        );
    }

    fn render(s: &mut Synth, seconds: f32) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for _ in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.process_block(&mut l, &mut r);
            out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        }
        out
    }

    #[test]
    fn timed_block_times_every_stage() {
        let mut s = Synth::new();
        on(&mut s, Target::Part(0), 60);
        // A clock that ticks once per reading: every stage is one tick, nothing is left out or counted twice.
        let mut ticks = 0u32;
        let mut clock = || {
            ticks += 1;
            ticks
        };
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        let t = s.process_block_timed(&mut l, &mut r, &mut clock);
        assert_eq!(
            (t.control, t.voices, t.mix, t.fx_configure, t.master),
            (1, 1, 1, 1, 1),
            "{t:?}"
        );
        // fx_other is the two gaps around the effects' own readings.
        assert_eq!((t.fx, t.fx_other), ([1, 1, 1], 2), "{t:?}");
        assert!(peak(&l) > 0.0);
    }

    #[test]
    fn render_voices_reports_sounding_parts() {
        let mut s = Synth::new();
        on(&mut s, Target::Part(2), 60);
        on(&mut s, Target::Part(5), 64);
        render(&mut s, 0.01);
        let mut buses = PartBuses::new();
        assert_eq!(s.render_voices(0..MAX_VOICES, &mut buses), 0b0010_0100);
        assert!(peak(&buses.left[2]) > 0.0 && peak(&buses.left[0]) == 0.0);
    }

    /// Notes on parts 0 and 3 with the effects on, then more notes than voices (steals with pending notes) and
    /// note-offs; `block` renders one block. Returns the stereo output.
    fn split_scenario(block: impl Fn(&mut Synth, &mut [f32; BLOCK], &mut [f32; BLOCK])) -> Vec<(f32, f32)> {
        let mut s = Synth::new();
        s.load_patch(0, &quiet());
        s.load_patch(3, &quiet());
        for (id, v) in [
            (ids::CHORUS_ON, 1.0),
            (ids::DELAY_ON, 1.0),
            (ids::REVERB_ON, 1.0),
            (ids::PART_SEND_CHORUS, 0.3),
            (ids::PART_SEND_DELAY, 0.3),
            (ids::PART_SEND_REVERB, 0.3),
        ] {
            send(&mut s, EventKind::SetParam { part: 0, id, value: v });
        }
        let mut out = Vec::new();
        for n in 0..600 {
            match n {
                0 => (0..6).for_each(|k| on(&mut s, Target::Part(0), 48 + 3 * k)),
                50 => (0..6).for_each(|k| on(&mut s, Target::Part(3), 50 + 4 * k)),
                // 6 more: 18 notes for 16 voices, so two are stolen and wait for the fade.
                200 => (0..6).for_each(|k| on(&mut s, Target::Part(0), 70 + k)),
                400 => (0..6).for_each(|k| {
                    send(
                        &mut s,
                        EventKind::NoteOff {
                            to: Target::Part(0),
                            note: 48 + 3 * k,
                            velocity: 0,
                        },
                    )
                }),
                _ => {}
            }
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            block(&mut s, &mut l, &mut r);
            out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        }
        out
    }

    // REQ: VOI-1
    #[test]
    fn two_voice_groups_sound_like_one_block() {
        // D-16: core 1 renders one group, core 0 the other; here one after the other.
        let whole = split_scenario(|s, l, r| s.process_block(l, r));
        let split = split_scenario(|s, l, r| {
            s.begin_block();
            let (mut a, mut b) = s.split_voices(6);
            let (mut ba, mut bb) = (PartBuses::new(), PartBuses::new());
            a.control();
            b.control();
            let sa = a.render(&mut ba);
            let sb = b.render(&mut bb);
            ba.add(&bb, sb);
            s.finish_block(&ba, sa | sb, l, r);
        });
        assert!(peak(&mono(&whole)) > 0.05, "the scenario must make sound");
        let worst = whole
            .iter()
            .zip(&split)
            .map(|(x, y)| (x.0 - y.0).abs().max((x.1 - y.1).abs()))
            .fold(0.0_f32, f32::max);
        // Only the order of the bus sums differs.
        assert!(worst < 1e-5, "largest difference {worst}");
    }

    // REQ: ENG-6
    #[test]
    fn wavetables_come_from_the_source_when_there_is_one() {
        use crate::dsp::wavetable::{NUM_TABLES, TABLE_LEN};
        // A recognisable source: every sample of table `id` is 100 · (id + 1).
        let source: &'static [i16] = Vec::leak(
            (0..NUM_TABLES * TABLE_LEN)
                .map(|i| 100 * (i / TABLE_LEN + 1) as i16)
                .collect(),
        );
        let mut s = Synth::new();
        s.set_wavetable_source(source);
        let mut p = Patch::new();
        p.set(ids::ENGINE, 2.0);
        p.set(ids::WT_OSC1_TABLE, 3.0);
        p.set(ids::WT_OSC2_TABLE, 7.0);
        s.load_patch(0, &p);
        // Copied a piece per block: not there after one block, there after enough blocks for both tables.
        let block = |s: &mut Synth| {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.process_block(&mut l, &mut r);
        };
        block(&mut s);
        assert_eq!(s.wavetables.slot_of(3), None, "a whole table copied in one block");
        for _ in 1..2 * crate::dsp::wavetable::TABLE_LEN.div_ceil(TABLE_LOAD_CHUNK) {
            block(&mut s);
        }
        for id in [3u8, 7] {
            let slot = s.wavetables.slot_of(id).unwrap();
            let want = 100 * (i16::from(id) + 1);
            assert!(s.wavetables.table(slot).iter().all(|&x| x == want), "table {id}");
        }
        // A source too short is ignored (tables are generated).
        let mut s = Synth::new();
        s.set_wavetable_source(&source[..TABLE_LEN]);
        s.load_patch(0, &p);
        let slot = s.wavetables.slot_of(3).unwrap();
        assert!(s.wavetables.table(slot).iter().any(|&x| x != 400));
    }

    // REQ: PAT-6
    #[test]
    fn table_hold_stops_reading_the_source_and_loading_is_reported() {
        use crate::dsp::wavetable::{NUM_TABLES, TABLE_LEN};
        let source: &'static [i16] = Vec::leak(vec![500; NUM_TABLES * TABLE_LEN]);
        let mut s = Synth::new();
        s.set_wavetable_source(source);
        assert!(!s.table_loading(), "nothing to load yet");
        let mut p = Patch::new();
        p.set(ids::ENGINE, 2.0);
        p.set(ids::WT_OSC1_TABLE, 3.0);
        p.set(ids::WT_OSC2_TABLE, 3.0);
        s.load_patch(0, &p);
        assert!(s.table_loading());
        let block = |s: &mut Synth| {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.process_block(&mut l, &mut r);
        };
        let enough = TABLE_LEN.div_ceil(TABLE_LOAD_CHUNK) + 1;
        s.set_table_hold(true);
        for _ in 0..enough {
            block(&mut s);
        }
        assert!(s.table_loading(), "held: the table must not progress");
        assert_eq!(
            s.wavetables.next_load().map(|(_, _, done)| done),
            Some(0),
            "nothing copied while held"
        );
        s.set_table_hold(false);
        for _ in 0..enough {
            block(&mut s);
        }
        assert!(!s.table_loading(), "released: the load finishes");
        let slot = s.wavetables.slot_of(3).unwrap();
        assert!(s.wavetables.table(slot).iter().all(|&x| x == 500));
    }

    // REQ: PAT-6
    #[test]
    fn a_lent_table_slot_is_never_one_a_patch_uses() {
        use crate::dsp::wavetable::{NUM_TABLES, POOL_SLOTS, TABLE_LEN};
        let source: &'static [i16] = Vec::leak(vec![500; NUM_TABLES * TABLE_LEN]);
        let block = |s: &mut Synth| {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.process_block(&mut l, &mut r);
        };
        let wt = |a: f32, b: f32| {
            let mut p = Patch::new();
            p.set(ids::ENGINE, 2.0);
            p.set(ids::WT_OSC1_TABLE, a);
            p.set(ids::WT_OSC2_TABLE, b);
            p
        };
        let mut s = Synth::new();
        s.set_wavetable_source(source);
        s.load_patch(0, &wt(1.0, 2.0));
        for _ in 0..2 * TABLE_LEN.div_ceil(TABLE_LOAD_CHUNK) {
            block(&mut s);
        }
        let used = [s.wavetables.slot_of(1).unwrap(), s.wavetables.slot_of(2).unwrap()];
        assert!(s.lend_table().is_some());
        let lent = s.wavetables.lent().unwrap();
        assert!(!used.contains(&lent), "lent slot {lent} holds a table a patch plays");
        assert!(s.lend_table().is_none(), "one slot at a time");
        // A new table while lent goes elsewhere.
        s.load_patch(1, &wt(3.0, 3.0));
        let (slot3, _) = s.wavetables.ensure(3, &[1, 2, 3]);
        assert_ne!(slot3, lent);
        assert!(s.wavetables.slot_of(1).is_some() && s.wavetables.slot_of(2).is_some());
        s.give_back_table();
        assert_eq!(s.wavetables.lent(), None);
        // Every slot wanted by a patch: a table whose part is silent is lent, and copied in again afterwards.
        s.load_patch(2, &wt(4.0, 4.0));
        assert_eq!(POOL_SLOTS, 4);
        for _ in 0..4 * TABLE_LEN.div_ceil(TABLE_LOAD_CHUNK) {
            block(&mut s);
        }
        s.handle_event(&Event::now(EventKind::NoteOn {
            to: Target::Part(0),
            note: 60,
            velocity: 100,
        }));
        block(&mut s);
        assert!(s.lend_table().is_some(), "parts 1 and 2 are silent");
        let lent = s.wavetables.lent().unwrap();
        assert!(!used.contains(&lent), "part 0 is playing tables 1 and 2");
        s.give_back_table();
        for _ in 0..2 * TABLE_LEN.div_ceil(TABLE_LOAD_CHUNK) {
            block(&mut s);
        }
        for id in 1..=4 {
            assert!(s.wavetables.slot_of(id).is_some(), "table {id} back after give_back");
        }
        // Every slot played by a sounding voice: nothing to lend.
        for part in 1..=2 {
            s.handle_event(&Event::now(EventKind::NoteOn {
                to: Target::Part(part),
                note: 60,
                velocity: 100,
            }));
        }
        block(&mut s);
        assert!(s.lend_table().is_none(), "tables 1-4 are all sounding");
    }

    // REQ: GEN-3
    #[test]
    fn closed_hat_chokes_open_hat_and_note_off_is_ignored() {
        let mut s = Synth::new();
        let mut kit = Patch::new();
        kit.set(ids::ENGINE, 3.0);
        kit.set(ids::DRUM_OHAT_DECAY, 1.5);
        // The closed hat silent, so what is heard is the open hat alone.
        kit.set(ids::DRUM_CHAT_LEVEL, 0.0);
        s.load_patch(0, &kit);
        let ten_ms = |x: &[(f32, f32)]| rms(&mono(&x[x.len() - 480..]));
        on(&mut s, Target::Part(0), 46);
        let before = ten_ms(&render(&mut s, 0.1));
        assert!(before > 0.001, "the open hat sounds: {before}");
        send(
            &mut s,
            EventKind::NoteOff {
                to: Target::Part(0),
                note: 46,
                velocity: 0,
            },
        );
        let held = ten_ms(&render(&mut s, 0.05));
        assert!(held > 0.3 * before, "note-off cut the hit: {held} vs {before}");
        // And the voice still counts as playing (a released voice would be stolen first).
        assert!(
            s.voices.iter().any(|v| v.part == 0 && v.state() == VoiceState::Playing),
            "note-off released the hit"
        );
        on(&mut s, Target::Part(0), 42);
        let after = render(&mut s, 0.02);
        let choked = rms(&mono(&after[480..960]));
        assert!(
            choked < before * 0.01,
            "open hat 10 ms after the choke: {:.1} dB re before",
            20.0 * (choked / before).log10()
        );
        // The hits end on their own: no voice is left.
        render(&mut s, 0.2);
        assert_eq!(active_of(&s, 0), 0);
    }

    // REQ: GEN-1
    #[test]
    fn a_note_on_at_frame_17_starts_at_sample_17() {
        let mut kit = Patch::new();
        kit.set(ids::ENGINE, 3.0);
        let first_sound = |frame: u8| {
            let mut s = Synth::new();
            s.load_patch(0, &kit);
            s.handle_event(&Event {
                frame,
                kind: EventKind::NoteOn {
                    to: Target::Part(0),
                    note: 36,
                    velocity: 127,
                },
            });
            let x = mono(&render(&mut s, 0.01));
            x.iter().position(|v| *v != 0.0).unwrap()
        };
        assert_eq!(first_sound(17), first_sound(0) + 17);
        assert_eq!(first_sound(31), first_sound(0) + 31);
    }

    // REQ: VOI-1
    #[test]
    fn split_voices_shares_the_sounding_voices() {
        let mut s = Synth::new();
        s.load_patch(0, &quiet());
        for n in 0..8 {
            on(&mut s, Target::Part(0), 50 + n);
        }
        render(&mut s, 0.01);
        for (share, first) in [(0, 0), (6, 3), (8, 4), (16, 8)] {
            let (a, b) = s.split_voices(share);
            assert_eq!((a.active(), b.active()), (first, 8 - first), "share {share}/16");
        }
    }

    // REQ: VOI-1, AUD-2
    #[test]
    fn split_voices_shares_the_cost_not_the_count() {
        // Three wavetable voices (part 0, voices 0-2) and three drum voices (part 1, voices 3-5): split by count,
        // core 1 got all three wavetable voices (39 against 21, PLAN M8.33 note); by cost the split comes after
        // two of them (26 against 34).
        let mut s = Synth::new();
        let mut wt = quiet();
        wt.set(ids::ENGINE, 2.0);
        let mut drums = quiet();
        drums.set(ids::ENGINE, 3.0);
        s.load_patch(0, &wt);
        s.load_patch(1, &drums);
        for n in 0..3 {
            on(&mut s, Target::Part(0), 50 + n);
        }
        for n in [36, 38, 42] {
            on(&mut s, Target::Part(1), n);
        }
        let (a, b) = s.split_voices(8);
        assert_eq!((a.part_voices(0), a.part_voices(1)), (2, 0));
        assert_eq!((b.part_voices(0), b.part_voices(1)), (1, 3));
        // The extremes keep their meaning: all to the first group, or none.
        let (a, b) = s.split_voices(MAX_VOICES);
        assert_eq!((a.active(), b.active()), (6, 0));
        let (a, b) = s.split_voices(0);
        assert_eq!((a.active(), b.active()), (0, 6));
    }

    // REQ: AUD-2, MOD-1
    #[test]
    fn only_envelope_lfo_and_matrix_changes_refresh_the_voices() {
        let mut s = Synth::new();
        s.load_patch(2, &quiet());
        for n in 0..3 {
            on(&mut s, Target::Part(2), 60 + n);
        }
        render(&mut s, 0.01);
        let set = |s: &mut Synth, id: ParamId, value: f32| {
            s.handle_event(&Event::now(EventKind::SetParam { part: 2, id, value }));
        };
        let before = s.refreshes;
        // The generator's filter sweeps (one a step) and a wavetable position: read by the voices each block.
        set(&mut s, ids::FILTER_CUTOFF, 900.0);
        set(&mut s, ids::FILTER_RESONANCE, 0.5);
        set(&mut s, ids::WT_OSC1_POS, 0.3);
        assert_eq!(
            s.refreshes, before,
            "no voice refresh for a cutoff, resonance or position"
        );
        set(&mut s, ids::ENV1_RELEASE, 2.0);
        set(&mut s, ids::LFO2_SHAPE, 1.0);
        set(&mut s, ids::matrix_amount(0), 0.5);
        assert_eq!(s.refreshes, before + 9, "the three voices, three times");
    }

    // REQ: AUD-2, MOD-1
    #[test]
    fn skipping_the_refresh_never_changes_the_sound() {
        // For every patch parameter the refresh is skipped for, a change sounds the same as with the refresh.
        let mut base = quiet();
        base.set(ids::ENV1_ATTACK, 0.002);
        let mut checked = 0;
        for d in params::PARAMS.iter().take(params::NUM_PATCH_PARAMS) {
            if Voice::reads_at_patch_change(d.id) || d.id == ids::ENGINE {
                continue;
            }
            let value = if d.default == d.max { d.min } else { d.max };
            let play = |refresh: bool| {
                let mut s = Box::new(Synth::new());
                s.load_patch(0, &base);
                on(&mut s, Target::Part(0), 57);
                render(&mut s, 0.01);
                s.handle_event(&Event::now(EventKind::SetParam {
                    part: 0,
                    id: d.id,
                    value,
                }));
                if refresh {
                    s.patch_changed(0);
                }
                render(&mut s, 0.02)
            };
            let (skipped, refreshed) = (play(false), play(true));
            assert_eq!(skipped, refreshed, "{}", d.key);
            checked += usize::from(rms(&mono(&refreshed)) > 1e-4);
        }
        assert!(
            checked > 50,
            "only {checked} parameters were compared on a sounding voice"
        );
    }

    /// A patch quiet enough that 16 voices don't reach the hard clip.
    fn quiet() -> Patch {
        let mut p = Patch::new();
        p.set(ids::AMP_LEVEL, 1.0 / 16.0);
        p
    }

    fn active_of(s: &Synth, part: u8) -> usize {
        s.voices.iter().filter(|v| v.part == part && !v.is_free()).count()
    }

    /// 16 notes on part 0 at t = 0, then optionally a 17th at 0.5 s; 1 s in all.
    fn sixteen(seventeenth: bool) -> (Synth, Vec<(f32, f32)>) {
        let mut s = Synth::new();
        s.load_patch(0, &quiet());
        for n in 0..16 {
            on(&mut s, Target::Part(0), 40 + n);
        }
        let mut out = render(&mut s, 0.5);
        if seventeenth {
            on(&mut s, Target::Part(0), 70);
        }
        out.extend(render(&mut s, 0.5));
        (s, out)
    }

    // REQ: AUD-6, VOI-4
    #[test]
    fn sixteen_notes_render_without_nan() {
        let (s, out) = sixteen(false);
        assert_finite(&left(&out));
        assert_finite(&right(&out));
        assert_eq!(s.stats().voices_active, 16);
        assert_eq!(s.stats().part_activity, 1);
        assert!(peak(&mono(&out)) <= 1.0);
        assert_eq!(s.stats().non_finite, 0);
    }

    // REQ: VOI-5, AUD-7
    #[test]
    fn seventeenth_note_steals() {
        let (_, plain) = sixteen(false);
        let (s, out) = sixteen(true);
        assert_eq!(s.stats().voices_active, 16);
        assert!(s.voices.iter().all(|v| v.note != 40), "the oldest note (40) was stolen");
        assert!(
            s.voices
                .iter()
                .any(|v| v.note == 70 && v.state() == VoiceState::Playing)
        );
        assert_finite(&mono(&out));
        let (a, b) = (max_step(&mono(&out)), max_step(&mono(&plain)));
        assert!(a <= 1.1 * b, "steal step {a} vs {b}");
    }

    // REQ: VOI-4, VOI-5
    #[test]
    fn max_voices_holds_when_chords_are_restruck_over_release_tails() {
        // The AUD-2 stress test (out/rel-stress.ps1): NRPN 10/14 = 7700 sets part.max_voices to 8, then 8-note
        // chords, each released as the next one starts. Vowel Pad's envelope (attack 0.7 s, release 1.5 s) on the
        // default engine: allocation doesn't depend on the engine.
        let mut s = Synth::new();
        let mut p = Patch::new();
        p.set(ids::ENV1_ATTACK, 0.7);
        p.set(ids::ENV1_SUSTAIN, 0.9);
        p.set(ids::ENV1_RELEASE, 1.5);
        s.load_patch(0, &p);
        for (cc, value) in [(99, 10), (98, 14), (6, 60), (38, 20)] {
            send(
                &mut s,
                EventKind::Control {
                    to: Target::Channel(0),
                    cc,
                    value,
                },
            );
        }
        assert_eq!(s.multi.parts[0].max_voices(), 8, "NRPN 10/14 = 7700");
        let chords: [[u8; 8]; 3] = [
            [48, 52, 55, 60, 64, 67, 72, 76],
            [50, 53, 57, 62, 65, 69, 74, 77],
            [45, 48, 52, 57, 60, 64, 69, 72],
        ];
        let mut most = 0;
        let mut prev: Option<[u8; 8]> = None;
        for chord in chords {
            if let Some(old) = prev {
                for note in old {
                    send(
                        &mut s,
                        EventKind::NoteOff {
                            to: Target::Channel(0),
                            note,
                            velocity: 0,
                        },
                    );
                }
            }
            for note in chord {
                send(
                    &mut s,
                    EventKind::NoteOn {
                        to: Target::Channel(0),
                        note,
                        velocity: 100,
                    },
                );
            }
            prev = Some(chord);
            for _ in 0..(0.5 * SAMPLE_RATE) as usize / BLOCK {
                let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
                s.process_block(&mut l, &mut r);
                most = most.max(s.stats().voices_active);
            }
        }
        assert_eq!(most, 8, "voices sounding at once with part.max_voices 8");
        // Every chord note sounds: the newest 8 notes own the voices.
        let mut playing: Vec<u8> = s
            .voices
            .iter()
            .filter(|v| v.state() == VoiceState::Playing)
            .map(|v| v.note)
            .collect();
        playing.sort_unstable();
        assert_eq!(playing, [45, 48, 52, 57, 60, 64, 69, 72]);
    }

    // REQ: VOI-7
    #[test]
    fn layered_parts_use_two_voices_per_note() {
        let mut s = Synth::new();
        s.multi_mut().parts[1].set(ids::PART_CHANNEL, 1.0); // part 1 also on MIDI channel 0
        on(&mut s, Target::Channel(0), 60);
        render(&mut s, 0.01);
        assert_eq!((active_of(&s, 0), active_of(&s, 1)), (1, 1));
    }

    // REQ: VOI-7
    #[test]
    fn key_split_plays_the_right_patch() {
        let mut s = Synth::new();
        s.multi_mut().parts[1].set(ids::PART_CHANNEL, 1.0);
        s.multi_mut().parts[0].set(ids::PART_KEY_HIGH, 59.0);
        s.multi_mut().parts[1].set(ids::PART_KEY_LOW, 60.0);
        let (mut a, mut b) = (Patch::new(), Patch::new());
        a.set(ids::AMP_LEVEL, 0.2);
        b.set(ids::AMP_LEVEL, 0.6);
        s.load_patch(0, &a);
        s.load_patch(1, &b);
        let level = |s: &mut Synth, note: u8| {
            on(s, Target::Channel(0), note);
            let out = mono(&render(s, 0.5));
            send(
                s,
                EventKind::Control {
                    to: Target::Channel(0),
                    cc: 120,
                    value: 0,
                },
            );
            render(s, 0.01);
            rms(&out[out.len() / 2..])
        };
        let (low, high) = (level(&mut s, 59), level(&mut s, 60));
        assert!((high / low - 3.0).abs() < 0.15, "{low} {high}");
    }

    // REQ: VOI-3
    #[test]
    fn part_transpose_tune_volume_pan() {
        let pitch = |setup: &dyn Fn(&mut Synth)| {
            let mut s = Synth::new();
            setup(&mut s);
            on(&mut s, Target::Part(0), 69);
            let out = render(&mut s, 1.0);
            let m = mono(&out);
            (
                pitch_hz(&m[m.len() / 2..]),
                rms(&m[m.len() / 2..]),
                rms(&right(&out[out.len() / 2..])),
            )
        };
        let (hz, ..) = pitch(&|s| {
            s.multi_mut().parts[0].set(ids::PART_TRANSPOSE, 12.0);
        });
        assert!(cents_between(880.0, hz.unwrap()).abs() < 1.0);
        let (hz, ..) = pitch(&|s| {
            s.multi_mut().parts[0].set(ids::PART_TUNE, -100.0);
        });
        assert!(cents_between(415.305, hz.unwrap()).abs() < 1.0);
        let (_, level, _) = pitch(&|s| {
            s.multi_mut().parts[0].set(ids::PART_VOLUME, 0.0);
        });
        assert_eq!(level, 0.0);
        let (_, level, r) = pitch(&|s| {
            s.multi_mut().parts[0].set(ids::PART_PAN, -1.0);
        });
        assert!(level > 0.01 && r < 1e-4, "{level} {r}");
    }

    // REQ: VOI-4
    #[test]
    fn reserves_are_respected() {
        // Part 1 holds 10 notes with a reserve of 10. Without the reserve it would be the part most over (10 vs
        // part 0's 6) and lose voices; with it, part 0 can only steal from itself.
        let mut s = Synth::new();
        s.load_patch(0, &quiet());
        s.load_patch(1, &quiet());
        s.multi_mut().parts[1].set(ids::PART_RESERVED, 10.0);
        for n in 0..10 {
            on(&mut s, Target::Part(1), 60 + n);
        }
        render(&mut s, 0.05);
        for n in 0..16 {
            on(&mut s, Target::Part(0), 30 + n);
            render(&mut s, 0.01);
        }
        assert_eq!(active_of(&s, 1), 10);
        assert_eq!(active_of(&s, 0), 6);
    }

    // REQ: MID-4, MOD-4
    #[test]
    fn sustain_pedal_holds_notes() {
        let mut s = Synth::new();
        let ch = Target::Channel(0);
        send(
            &mut s,
            EventKind::Control {
                to: ch,
                cc: 64,
                value: 127,
            },
        );
        on(&mut s, ch, 60);
        render(&mut s, 0.1);
        send(
            &mut s,
            EventKind::NoteOff {
                to: ch,
                note: 60,
                velocity: 0,
            },
        );
        render(&mut s, 0.1);
        assert_eq!(s.voices[0].state(), VoiceState::Playing);
        send(
            &mut s,
            EventKind::Control {
                to: ch,
                cc: 64,
                value: 0,
            },
        );
        assert_eq!(s.voices[0].state(), VoiceState::Released);
    }

    // REQ: MID-4, AUD-7
    #[test]
    fn all_sound_off_fades_and_all_notes_off_releases() {
        let mut s = Synth::new();
        let ch = Target::Channel(0);
        on(&mut s, ch, 81);
        let before = mono(&render(&mut s, 0.3));
        let own = max_step(&before[before.len() / 2..]);
        send(
            &mut s,
            EventKind::Control {
                to: ch,
                cc: 120,
                value: 0,
            },
        );
        let after = mono(&render(&mut s, 0.02));
        let fade = 96 + BLOCK;
        assert!(after[fade..].iter().all(|&x| x == 0.0));
        let mut joined = vec![before[before.len() - 1]];
        joined.extend_from_slice(&after);
        assert!(max_step(&joined) <= 1.1 * own);
        on(&mut s, ch, 60);
        render(&mut s, 0.05);
        send(
            &mut s,
            EventKind::Control {
                to: ch,
                cc: 123,
                value: 0,
            },
        );
        assert!(
            s.voices
                .iter()
                .filter(|v| !v.is_free())
                .all(|v| v.state() == VoiceState::Released)
        );
    }

    // REQ: MOD-4
    #[test]
    fn pitch_bend_event_bends() {
        let mut s = Synth::new();
        send(
            &mut s,
            EventKind::PitchBend {
                to: Target::Part(0),
                value: 8191,
            },
        );
        on(&mut s, Target::Part(0), 69);
        let m = mono(&render(&mut s, 1.0));
        let hz = pitch_hz(&m[m.len() / 2..]).unwrap();
        assert!((cents_between(440.0, hz) - 200.0).abs() < 2.0, "{hz}");
    }

    // REQ: AUD-7
    #[test]
    fn set_param_event_changes_sound() {
        let mut s = Synth::new();
        on(&mut s, Target::Part(0), 81);
        let before = mono(&render(&mut s, 0.3));
        let own = max_step(&before[before.len() / 2..]);
        send(
            &mut s,
            EventKind::SetParam {
                part: 0,
                id: ids::AMP_LEVEL,
                value: 0.0,
            },
        );
        let after = mono(&render(&mut s, 0.02));
        let mut joined = vec![before[before.len() - 1]];
        joined.extend_from_slice(&after);
        assert!(max_step(&joined) <= 1.1 * own);
        assert!(after[2 * BLOCK..].iter().all(|&x| x == 0.0));
        assert_eq!(s.patch(0).map(|p| p.get(ids::AMP_LEVEL)), Some(0.0));
    }

    // REQ: AUD-6
    #[test]
    fn master_volume_and_clip() {
        let mut s = Synth::new();
        send(
            &mut s,
            EventKind::SetParam {
                part: 0,
                id: ids::MASTER_VOLUME,
                value: 0.0,
            },
        );
        on(&mut s, Target::Part(0), 69);
        assert!(mono(&render(&mut s, 0.1))[BLOCK..].iter().all(|&x| x == 0.0));
        // 16 loud voices in phase (the same note on 16 layered parts... 8 parts × 2 notes an octave apart).
        let mut s = Synth::new();
        let mut loud = Patch::new();
        loud.set(ids::AMP_LEVEL, 1.0);
        for p in 0..NUM_PARTS {
            s.multi_mut().parts[p].set(ids::PART_CHANNEL, 1.0);
            s.multi_mut().parts[p].set(ids::PART_VOLUME, 1.0);
            s.load_patch(p, &loud);
        }
        send(
            &mut s,
            EventKind::SetParam {
                part: 0,
                id: ids::MASTER_VOLUME,
                value: 1.0,
            },
        );
        on(&mut s, Target::Channel(0), 57);
        on(&mut s, Target::Channel(0), 69);
        let out = render(&mut s, 0.2);
        assert_eq!(s.stats().voices_active, 16);
        assert!(
            // The limiter holds the output at −1 dBFS (0.891); the hard clip is never reached.
            peak(&mono(&out)) <= crate::fx::limiter::THRESHOLD * 1.000_01 && peak(&mono(&out)) > 0.85,
            "{}",
            peak(&mono(&out))
        );
    }

    // REQ: AUD-6
    #[test]
    fn synth_new_is_const() {
        // Built at compile time, as the firmware does (it keeps the synth in a static).
        static S: Synth = Synth::new();
        assert_eq!(S.stats().voices_active, 0);
        let mut s = Synth::new();
        let out = render(&mut s, 0.01);
        assert!(out.iter().all(|&(l, r)| l == 0.0 && r == 0.0));
    }

    // REQ: ENG-9
    #[test]
    fn render_patch_works() {
        // Note-off at 0.8 s; the default release (0.3 s to −60 dB) is over well before 1.5 s.
        let m = mono(&render_patch(&Patch::new(), &[(0.0, 0.8, 69, 100)], 1.5));
        assert!(cents_between(440.0, pitch_hz(&m[24_000..36_000]).unwrap()).abs() < 1.0);
        assert!(
            m[m.len() - 4800..].iter().all(|&x| x == 0.0),
            "released and idle by the end"
        );
    }

    // REQ: VOI-6
    #[test]
    fn mono_returns_to_the_previous_held_note() {
        for (mode, legato) in [(1.0, false), (2.0, true)] {
            let mut s = Synth::new();
            let mut p = Patch::new();
            p.set(ids::VOICE_MODE, mode);
            s.load_patch(0, &p);
            let to = Target::Part(0);
            on(&mut s, to, 60);
            render(&mut s, 0.2);
            on(&mut s, to, 64);
            render(&mut s, 0.2);
            assert_eq!(s.stats().voices_active, 1, "mono: one voice");
            assert_eq!(s.voices[0].note, 64);
            let level = s.voices[0].level();
            send(
                &mut s,
                EventKind::NoteOff {
                    to,
                    note: 64,
                    velocity: 0,
                },
            );
            assert_eq!(
                (s.voices[0].note, s.voices[0].state()),
                (60, VoiceState::Playing),
                "back to 60"
            );
            render(&mut s, 0.002);
            // Legato keeps the envelope where it was; mono restarts the attack (from the current level).
            let after = s.voices[0].level();
            if legato {
                assert!((after - level).abs() < 0.02, "{level} → {after}");
            }
            send(
                &mut s,
                EventKind::NoteOff {
                    to,
                    note: 60,
                    velocity: 0,
                },
            );
            assert_eq!(s.voices[0].state(), VoiceState::Released);
        }
    }

    // REQ: VOI-6
    #[test]
    fn releasing_an_older_held_note_changes_nothing() {
        let mut s = Synth::new();
        let mut p = Patch::new();
        p.set(ids::VOICE_MODE, 1.0);
        s.load_patch(0, &p);
        let to = Target::Part(0);
        on(&mut s, to, 60);
        on(&mut s, to, 64);
        render(&mut s, 0.05);
        send(
            &mut s,
            EventKind::NoteOff {
                to,
                note: 60,
                velocity: 0,
            },
        );
        assert_eq!((s.voices[0].note, s.voices[0].state()), (64, VoiceState::Playing));
        send(
            &mut s,
            EventKind::NoteOff {
                to,
                note: 64,
                velocity: 0,
            },
        );
        assert_eq!(s.voices[0].state(), VoiceState::Released, "nothing left held");
    }

    // REQ: AUD-4
    #[test]
    fn limiter_keeps_loud_stacks_out_of_the_clip() {
        // 16 loud voices on 8 layered parts at full volume: without the limiter this is far above 1.0.
        let mut s = Synth::new();
        let mut loud = Patch::new();
        loud.set(ids::AMP_LEVEL, 1.0);
        for p in 0..NUM_PARTS {
            s.multi_mut().parts[p].set(ids::PART_CHANNEL, 1.0);
            s.multi_mut().parts[p].set(ids::PART_VOLUME, 1.0);
            s.load_patch(p, &loud);
        }
        send(
            &mut s,
            EventKind::SetParam {
                part: 0,
                id: ids::MASTER_VOLUME,
                value: 1.0,
            },
        );
        on(&mut s, Target::Channel(0), 48);
        on(&mut s, Target::Channel(0), 55);
        let out = mono(&render(&mut s, 1.0));
        let settled = &out[4800..];
        assert!(peak(settled) <= 1.0);
        let clipped = settled.iter().filter(|x| x.abs() >= 0.999).count();
        assert!(
            clipped * 1000 < settled.len(),
            "{clipped} of {} samples at the clip",
            settled.len()
        );
    }

    // REQ: FX-1
    #[test]
    fn sends_reach_the_effects() {
        let tail_after_note = |send_id: ParamId, fx_on: &[(ParamId, f32)]| {
            let mut s = Synth::new();
            s.multi_mut().parts[0].set(send_id, 1.0);
            for &(id, v) in fx_on {
                send_event(&mut s, EventKind::SetParam { part: 0, id, value: v });
            }
            let mut p = Patch::new();
            p.set(ids::ENV1_RELEASE, 0.01);
            s.load_patch(0, &p);
            on(&mut s, Target::Part(0), 69);
            render(&mut s, 0.1);
            send(
                &mut s,
                EventKind::NoteOff {
                    to: Target::Part(0),
                    note: 69,
                    velocity: 0,
                },
            );
            let after = mono(&render(&mut s, 0.5));
            rms(&after[2400..])
        };
        let dry = tail_after_note(ids::PART_SEND_REVERB, &[(ids::REVERB_ON, 0.0)]);
        let wet = tail_after_note(ids::PART_SEND_REVERB, &[]);
        assert!(dry < 1e-4 && wet > 1e-3, "reverb tail: dry {dry}, wet {wet}");
        let echo = tail_after_note(ids::PART_SEND_DELAY, &[(ids::DELAY_TIME, 200.0)]);
        assert!(echo > 1e-3, "delay echo {echo}");
    }

    // REQ: GEN-13
    #[test]
    fn expression_scales_a_part_with_its_volume() {
        // CC 11 / `part.expression` (SPEC §13.15.4: the generator's fades): 0.5 halves the part, 1.0 (the default)
        // changes nothing.
        let level = |expression: Option<f32>| {
            let mut s = Synth::new();
            if let Some(e) = expression {
                send_event(
                    &mut s,
                    EventKind::SetParam {
                        part: 0,
                        id: ids::PART_EXPRESSION,
                        value: e,
                    },
                );
            }
            s.load_patch(0, &Patch::new());
            on(&mut s, Target::Part(0), 57);
            rms(&mono(&render(&mut s, 0.3))[4800..])
        };
        let (plain, one, half) = (level(None), level(Some(1.0)), level(Some(0.5)));
        assert!(plain > 0.01);
        assert_eq!(plain, one, "the default is no change");
        assert!((half / plain - 0.5).abs() < 0.01, "{half} / {plain}");
    }

    // REQ: GEN-14, FX-1
    #[test]
    fn sends_from_outside_the_parts_reach_reverb_and_chorus() {
        // A SoundFont's per-channel sends (SPEC §13.15.1) arrive as mono reverb and chorus send signals.
        let run = |ext: Option<usize>| {
            let mut s = Synth::new();
            let buses = PartBuses::new();
            let mut out = Vec::new();
            for b in 0..200 {
                let mut sends = [[0.0_f32; BLOCK]; 2];
                if b < 20
                    && let Some(k) = ext
                {
                    for (i, x) in sends[k].iter_mut().enumerate() {
                        *x = if (b * BLOCK + i) % 64 < 32 { 0.3 } else { -0.3 };
                    }
                }
                let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
                s.finish_block_sends(&buses, 0, ext.map(|_| &sends), &mut l, &mut r);
                out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
            }
            rms(&mono(&out))
        };
        assert_eq!(run(None), 0.0, "nothing in, nothing out");
        assert!(run(Some(0)) > 1e-3, "reverb return {}", run(Some(0)));
        assert!(run(Some(1)) > 1e-3, "chorus return {}", run(Some(1)));
    }

    fn send_event(s: &mut Synth, kind: EventKind) {
        s.handle_event(&Event::now(kind));
    }

    fn outside_of(s: &mut Synth) -> Vec<OutsideNote> {
        let out = s.outside_notes().to_vec();
        s.clear_outside();
        out
    }

    fn note(frame: u8, status: u8, data1: u8, data2: u8) -> OutsideNote {
        OutsideNote {
            frame,
            status,
            data1,
            data2,
        }
    }

    // REQ: DRM-6
    #[test]
    fn an_outside_part_starts_no_voice_and_its_notes_come_out_at_their_frames() {
        let mut s = Synth::new();
        s.set_outside_part(Some(0));
        assert_eq!(s.outside_part(), Some(0));
        let at = |frame: u8, kind: EventKind| Event { frame, kind };
        s.handle_event(&at(
            7,
            EventKind::NoteOn {
                to: Target::Part(0),
                note: 36,
                velocity: 100,
            },
        ));
        on(&mut s, Target::Part(1), 60);
        // No voice on part 0.
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        s.begin_block();
        let (all, _) = s.split_voices(MAX_VOICES);
        assert_eq!((all.part_voices(0), all.part_voices(1)), (0, 1));
        s.finish_block(&PartBuses::new(), 0, &mut l, &mut r);
        s.handle_event(&at(
            9,
            EventKind::NoteOff {
                to: Target::Part(0),
                note: 36,
                velocity: 0,
            },
        ));
        let audio = render(&mut s, 0.05);
        assert_finite(&left(&audio));
        // Part 1 sounds, part 0 has no voice: its notes are out, in order, at their frames.
        assert_eq!(s.stats().part_activity, 1 << 1);
        assert_eq!(s.stats().voices_active, 1);
        assert_eq!(outside_of(&mut s), vec![note(7, 0x99, 36, 100), note(9, 0x89, 36, 0)]);
        // Taken once.
        assert!(outside_of(&mut s).is_empty());
    }

    // REQ: DRM-6
    #[test]
    fn the_outside_parts_notes_from_the_sequencer_keep_their_frames() {
        use crate::seq::pattern::Pattern;
        let mut s = Synth::new();
        s.set_outside_part(Some(0));
        // A bar with a hit on step 0 and step 4 of part 0 (the generator's drum part).
        use crate::seq::pattern::{Step, StepDiv};
        let mut p = Box::new(Pattern::new());
        let mut steps = [Step::REST; 16];
        steps[0] = Step::note(36, 100, 1);
        steps[4] = Step::note(36, 90, 1);
        p.add_track(0, StepDiv::Sixteenth, &steps);
        s.sequencer().submit(&p);
        send(&mut s, EventKind::Seq(crate::seq::SeqEvent::Start));
        let mut hits = Vec::new();
        for block in 0..2_000u64 {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.process_block(&mut l, &mut r);
            for n in outside_of(&mut s).into_iter().filter(|n| n.status == 0x99) {
                hits.push((block * BLOCK as u64 + u64::from(n.frame), n.data2));
            }
            assert_eq!(s.stats().part_activity & 1, 0, "no voice on the outside part");
        }
        assert!(hits.len() >= 2, "{hits:?}");
        // The second hit is 4 steps after the first, to the sample (the sequencer's own clock).
        let clock = *s.sequencer().clock();
        let step = clock.sample_of(4 * u64::from(crate::seq::clock::STEP_TICKS));
        assert_eq!(
            (hits[0], hits[1].0 - hits[0].0),
            ((clock.sample_of(0), 100), step),
            "{hits:?}"
        );
        assert_eq!(hits[1].1, 90);
    }

    // REQ: DRM-6
    #[test]
    fn all_sound_off_all_notes_off_and_panic_go_out_too() {
        let mut s = Synth::new();
        s.set_outside_part(Some(0));
        for cc in [120, 123] {
            send(
                &mut s,
                EventKind::Control {
                    to: Target::Part(0),
                    cc,
                    value: 0,
                },
            );
        }
        send(&mut s, EventKind::Panic);
        assert_eq!(
            outside_of(&mut s),
            vec![note(0, 0xB9, 120, 0), note(0, 0xB9, 123, 0), note(0, 0xB9, 120, 0)]
        );
    }

    // REQ: DRM-6
    #[test]
    fn too_many_outside_notes_are_dropped_and_counted() {
        let mut s = Synth::new();
        s.set_outside_part(Some(0));
        for n in 0..OUTSIDE_MAX as u8 + 4 {
            on(&mut s, Target::Part(0), 30 + n);
        }
        let got = outside_of(&mut s);
        assert_eq!(got.len(), OUTSIDE_MAX);
        assert_eq!(got.last().map(|n| n.data1), Some(30 + OUTSIDE_MAX as u8 - 1));
        assert_eq!(s.outside_dropped(), 4);
    }

    // REQ: DRM-6
    #[test]
    fn with_no_outside_part_the_part_plays_its_voices_again() {
        let mut s = Synth::new();
        s.set_outside_part(Some(0));
        s.set_outside_part(None);
        on(&mut s, Target::Part(0), 60);
        render(&mut s, 0.01);
        assert_eq!(s.stats().part_activity, 1);
        assert!(outside_of(&mut s).is_empty());
        let (all, _) = s.split_voices(MAX_VOICES);
        assert_eq!((all.part_voices(0), all.part_voices(1)), (1, 0));
        // A part out of range is none.
        s.set_outside_part(Some(NUM_PARTS as u8));
        assert_eq!(s.outside_part(), None);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SID as a synthesizer (SPEC §13.16, PLAN M9.3, REQ ENG-14): events become register writes at their sample,
//! with no 6502; a 50 Hz frame tick does what C64 players do per frame (arpeggios, pulse-width and filter sweeps,
//! vibrato, frame programs, the kit's drum programs, hard restart). One or two chips; roles get fixed voices
//! (§13.16.2).
//!
//! Three inputs: the generator's events by part ([`SidSynth::event`]), live USB MIDI and MIDI files by channel
//! ([`SidSynth::midi`]). The generator's and the files' events are played [`LOOKAHEAD`] samples late, so that a
//! hard restart can gate a voice off (ADSR 0) two frames before its next note as C64 players do; live MIDI plays at
//! once, without hard restart.

use super::chip::{Model, PAL_HZ, Sid, cutoff_reg};
use super::patch::{self, Drum, GATE, KIT, Row, SidPatch, TABLES};
use crate::BLOCK;
use crate::dsp::fastmath::{clamp, exp2};
use crate::event::{EventKind, Target};
use crate::params::ids;

/// Samples per frame (50 Hz at 48 kHz).
pub const FRAME: u32 = 960;
/// How late the generator's and files' events play (two frames, room for a hard restart).
pub const LOOKAHEAD: u32 = 2 * FRAME;
/// The level of the mix: a fixed gain near the engines' RMS (measured once with `synth-host gen --sid`, 48 bars of
/// eight styles: the engines −8 … −22 dBFS, median −14; the SID −19 … −21 at 0.9, so +3 dB, short of
/// the median to keep the peaks of two chips below full scale).
pub const MIX_GAIN: f32 = 1.25;
/// Chip A's and B's pan with two chips (SPEC §13.16.2).
const PAN: f32 = 0.3;

/// The generator's channels (roles); live and file channels are 0…4.
pub const BASS: u8 = 0;
pub const LEAD: u8 = 1;
pub const PAD: u8 = 2;
pub const ARP: u8 = 3;
/// The lead's echo on voice B3 in a drumless style (two chips).
pub const ECHO: u8 = 5;
const CHANNELS: usize = 6;
const NONE: u8 = 0xFF;
const NO_CUTOFF: u16 = 0xFFFF;
/// A file's channel past the fifth (dropped, counted once).
const DROPPED: u8 = 0xFE;
const MAX_NOTES: usize = 6;
const QUEUE: usize = 64;
/// The echo's delay (frames) and its sustain step down (SPEC §13.16.2).
const ECHO_FRAMES: u32 = 3;
const ECHO_SUSTAIN: i8 = -4;
/// A velocity from which a note is accented: the cutoff up (filtered) or one sustain step more.
const ACCENT: u8 = 110;
const ACCENT_CUTOFF: i32 = 200;

/// Where the events come from (the channel map and the timing differ).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The generator: parts (drums 0, bass 1, lead 2, pad 3, arp 4), [`LOOKAHEAD`] late.
    Gen,
    /// USB MIDI in: channels 1–5 to voices A1, A2, B1, B2, B3 (one chip: 1–2), channel 10 to the drums; at once.
    Live,
    /// A MIDI file: its channels folded onto the 5 melodic voices in order of first note, [`LOOKAHEAD`] late.
    File,
}

#[derive(Clone, Copy, Debug)]
enum Ev {
    On {
        ch: u8,
        note: u8,
        vel: u8,
    },
    Off {
        ch: u8,
        note: u8,
    },
    /// Hard restart: the channel's voice gated off with ADSR 0 (before its next note).
    Hr {
        ch: u8,
    },
    Hit {
        note: u8,
        vel: u8,
    },
    HitHr {
        note: u8,
    },
    Cutoff {
        ch: u8,
        reg: u16,
    },
    Res {
        ch: u8,
        res: u8,
    },
    Bend {
        ch: u8,
        cents: i16,
    },
    Mod {
        ch: u8,
        cents: u8,
    },
    Program {
        ch: u8,
        patch: u8,
    },
    Echo(bool),
    KitTune {
        drum: u8,
        semis: i8,
    },
    KitExtra {
        drum: u8,
        frames: u8,
    },
}

#[derive(Clone, Copy, Debug)]
struct Channel {
    patch: u8,
    /// The notes held (ascending): one is a note, more a chord (arpeggiated).
    notes: [u8; MAX_NOTES],
    n: u8,
    /// No frame tick since its last note-on: another note-on joins the chord.
    open: bool,
    vel: u8,
    /// Counts note starts (a voice restarts when it sees a new one).
    starts: u16,
    bend: i16,
    depth: u8,
    cutoff: u16,
    res: u8,
    sustain_shift: i8,
}

impl Channel {
    const NEW: Channel = Channel {
        patch: 0,
        notes: [0; MAX_NOTES],
        n: 0,
        open: false,
        vel: 0,
        starts: 0,
        bend: 0,
        depth: 0,
        cutoff: NO_CUTOFF,
        res: NONE,
        sustain_shift: 0,
    };
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    owner: u8,
    seen: u16,
    frames: u16,
    arp_i: u8,
    arp_t: u8,
    pw: u16,
    pw_up: bool,
    gate: bool,
    row: u8,
    cutoff: i32,
    /// The drum playing (`Drum` index) or `NONE`, its next row, extra frames on its last gated row, pitch offset.
    drum: u8,
    drum_row: u8,
    drum_extra: u8,
    drum_pitch: i8,
}

impl Voice {
    const NEW: Voice = Voice {
        owner: NONE,
        seen: 0,
        frames: 0,
        arp_i: 0,
        arp_t: 0,
        pw: 0x800,
        pw_up: true,
        gate: false,
        row: 0,
        cutoff: 0,
        drum: NONE,
        drum_row: 0,
        drum_extra: 0,
        drum_pitch: 0,
    };
}

/// The drum programs as `Drum` indexes.
const DRUMS: [Drum; 7] = [
    Drum::Kick,
    Drum::Snare,
    Drum::Clap,
    Drum::ClosedHat,
    Drum::OpenHat,
    Drum::Tom,
    Drum::Perc,
];

pub struct SidSynth {
    chips: [Sid; 2],
    n_chips: u8,
    mode: Mode,
    channels: [Channel; CHANNELS],
    voices: [Voice; 6],
    queue: [(u32, Ev); QUEUE],
    queued: usize,
    /// Samples since reset (wrapping) and to the next frame tick.
    now: u32,
    to_tick: u32,
    echo: bool,
    kit_tune: [i8; 7],
    kit_extra: [u8; 7],
    /// The filter's owner per chip (a voice 0…5) or `NONE`.
    filter_owner: [u8; 2],
    /// File mode: MIDI channel → channel (`NONE` unassigned), the next free one, and programs before a first note.
    fold: [u8; 16],
    folded: u8,
    programs: [u8; 16],
    /// Parameters (lanes, locks) it doesn't play, events dropped (a full queue), file channels dropped.
    pub ignored: u32,
    pub dropped: u32,
    pub extra_channels: u32,
}

/// Default patches per channel for live MIDI and files: PW bass, PW lead, chord arp, saw swell, pulse pluck.
const LIVE_PATCHES: [u8; 5] = [0, 4, 11, 14, 9];

/// The time `t` is due at `now` (wrapping sample counters).
#[inline]
fn due(t: u32, now: u32) -> bool {
    (now.wrapping_sub(t) as i32) >= 0
}

impl SidSynth {
    pub fn new(chips: u8, model: Model, mode: Mode) -> SidSynth {
        let mut s = SidSynth {
            chips: [Sid::new(model, PAL_HZ), Sid::new(model, PAL_HZ)],
            n_chips: chips.clamp(1, 2),
            mode,
            channels: [Channel::NEW; CHANNELS],
            voices: [Voice::NEW; 6],
            queue: [(0, Ev::Echo(false)); QUEUE],
            queued: 0,
            now: 0,
            to_tick: 0,
            echo: false,
            kit_tune: [0; 7],
            kit_extra: [0; 7],
            filter_owner: [NONE; 2],
            fold: [NONE; 16],
            folded: 0,
            programs: [NONE; 16],
            ignored: 0,
            dropped: 0,
            extra_channels: 0,
        };
        for (c, &p) in s.channels.iter_mut().zip(LIVE_PATCHES.iter()) {
            c.patch = p;
        }
        for chip in &mut s.chips {
            chip.write(0x18, 0x0F);
        }
        s
    }

    /// Starts again with `chips` chips of `model` for `mode` (silent, the queue emptied).
    pub fn reset(&mut self, chips: u8, model: Model, mode: Mode) {
        *self = SidSynth::new(chips, model, mode);
    }

    /// Plays on as the other model.
    pub fn set_model(&mut self, model: Model) {
        for chip in &mut self.chips {
            chip.set_model(model);
        }
    }

    pub fn chips(&self) -> u8 {
        self.n_chips
    }

    /// Chip `i` (0 A, 1 B), for its registers.
    pub fn chip(&self, i: usize) -> &Sid {
        &self.chips[i & 1]
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Samples rendered since the reset.
    pub fn now(&self) -> u32 {
        self.now
    }

    fn delay(&self) -> u32 {
        if self.mode == Mode::Live { 0 } else { LOOKAHEAD }
    }

    fn push(&mut self, t: u32, ev: Ev) {
        if self.queued >= QUEUE {
            self.dropped += 1;
            return;
        }
        // Sorted by time, in order of arrival among equal times.
        let mut i = self.queued;
        while i > 0 && !due(self.queue[i - 1].0, t) {
            i -= 1;
        }
        self.queue.copy_within(i..self.queued, i + 1);
        self.queue[i] = (t, ev);
        self.queued += 1;
    }

    /// A new track of the generator from sample `at` of the next block: its patches per role (bass, lead, pad,
    /// arp; `Composer::sid_patches`) and whether it is drumless (with two chips voice B3 then echoes the lead).
    pub fn set_track(&mut self, at: u32, patches: [u8; 4], drumless: bool) {
        let t = self.now.wrapping_add(at).wrapping_add(self.delay());
        for (ch, &p) in patches.iter().enumerate() {
            self.push(t, Ev::Program { ch: ch as u8, patch: p });
        }
        self.push(
            t,
            Ev::Program {
                ch: ECHO,
                patch: patches[1],
            },
        );
        self.push(t, Ev::Echo(drumless));
    }

    /// A generator event at sample `at` of the next block (SPEC §13.16.2): notes by part, the filter's cutoff and
    /// resonance lanes, the kit's tune and decay; the rest counted in `ignored`.
    pub fn event(&mut self, at: u32, kind: &EventKind) {
        let t = self.now.wrapping_add(at).wrapping_add(self.delay());
        let ch_of = |part: u8| match part {
            1 => Some(BASS),
            2 => Some(LEAD),
            3 => Some(PAD),
            4 => Some(ARP),
            _ => None,
        };
        match *kind {
            EventKind::NoteOn {
                to: Target::Part(p),
                note,
                velocity,
            } if velocity > 0 => {
                if p == 0 {
                    self.push(t.wrapping_sub(FRAME), Ev::HitHr { note });
                    self.push(t, Ev::Hit { note, vel: velocity });
                } else if let Some(ch) = ch_of(p) {
                    self.note_on_at(t, ch, note, velocity);
                } else {
                    self.ignored += 1;
                }
            }
            EventKind::NoteOn {
                to: Target::Part(p),
                note,
                ..
            }
            | EventKind::NoteOff {
                to: Target::Part(p),
                note,
                ..
            } => {
                if let Some(ch) = ch_of(p) {
                    self.push(t, Ev::Off { ch, note });
                }
            }
            EventKind::SetParam { part, id, value } => {
                let model = self.chips[0].model();
                match (ch_of(part), id) {
                    (Some(ch), ids::FILTER_CUTOFF) => self.push(
                        t,
                        Ev::Cutoff {
                            ch,
                            reg: cutoff_reg(model, value),
                        },
                    ),
                    (Some(ch), ids::FILTER_RESONANCE) => self.push(
                        t,
                        Ev::Res {
                            ch,
                            res: (clamp(value, 0.0, 1.0) * 15.0 + 0.5) as u8,
                        },
                    ),
                    _ if part == 0 && (600..642).contains(&id.0) => {
                        let (drum, k) = ((id.0 - 600) / 6, (id.0 - 600) % 6);
                        match k {
                            0 => self.push(
                                t,
                                Ev::KitTune {
                                    drum: drum as u8,
                                    semis: clamp(value, -24.0, 24.0) as i8,
                                },
                            ),
                            // Decay (seconds): a longer one holds the last gated row longer (0–4 frames).
                            1 => self.push(
                                t,
                                Ev::KitExtra {
                                    drum: drum as u8,
                                    frames: clamp((value - 0.2) / 0.15, 0.0, 4.0) as u8,
                                },
                            ),
                            _ => self.ignored += 1,
                        }
                    }
                    _ => self.ignored += 1,
                }
            }
            _ => {}
        }
    }

    fn note_on_at(&mut self, t: u32, ch: u8, note: u8, vel: u8) {
        let hr = self
            .channels
            .get(usize::from(ch))
            .map_or(0, |c| patch::patch(c.patch).hard_restart);
        if self.mode != Mode::Live && hr > 0 {
            self.push(t.wrapping_sub(u32::from(hr.min(2)) * FRAME), Ev::Hr { ch });
        }
        self.push(t, Ev::On { ch, note, vel });
    }

    /// A MIDI message at sample `at` of the next block (live or file mode; SPEC §13.16.4).
    pub fn midi(&mut self, at: u32, status: u8, d1: u8, d2: u8) {
        let t = self.now.wrapping_add(at).wrapping_add(self.delay());
        let midi_ch = status & 0x0F;
        let kind = status & 0xF0;
        if midi_ch == 9 {
            if kind == 0x90 && d2 > 0 {
                if self.mode != Mode::Live {
                    self.push(t.wrapping_sub(FRAME), Ev::HitHr { note: d1 });
                }
                self.push(t, Ev::Hit { note: d1, vel: d2 });
            }
            return;
        }
        let Some(ch) = self.channel_of(midi_ch, kind == 0x90 && d2 > 0) else {
            if kind == 0xC0
                && let Some(p) = self.programs.get_mut(usize::from(midi_ch))
            {
                *p = d1;
            }
            return;
        };
        match kind {
            0x90 if d2 > 0 => self.note_on_at(t, ch, d1, d2),
            0x80 | 0x90 => self.push(t, Ev::Off { ch, note: d1 }),
            0xC0 => self.push(
                t,
                Ev::Program {
                    ch,
                    patch: patch::GM_FAMILY[usize::from(d1 >> 3) & 15],
                },
            ),
            0xE0 => {
                let bend = (i32::from(d1) | i32::from(d2) << 7) - 8192;
                self.push(
                    t,
                    Ev::Bend {
                        ch,
                        cents: (bend * 200 / 8192) as i16,
                    },
                );
            }
            0xB0 => match d1 {
                1 => self.push(t, Ev::Mod { ch, cents: d2 / 2 }),
                74 => self.push(
                    t,
                    Ev::Cutoff {
                        ch,
                        reg: u16::from(d2) << 4,
                    },
                ),
                _ => {}
            },
            _ => {}
        }
    }

    /// The channel a MIDI channel plays on: live, channels 1–5 (1–2 with one chip); a file, folded in order of first
    /// note (`assign`: a note-on may take the next free one).
    fn channel_of(&mut self, midi_ch: u8, assign: bool) -> Option<u8> {
        let melodic = if self.n_chips == 2 { 5 } else { 2 };
        match self.mode {
            Mode::Gen => None,
            Mode::Live => (midi_ch < melodic).then_some(midi_ch),
            Mode::File => {
                let slot = self.fold.get_mut(usize::from(midi_ch))?;
                match *slot {
                    NONE => {}
                    DROPPED => return None,
                    ch => return Some(ch),
                }
                if !assign {
                    return None;
                }
                if self.folded >= melodic {
                    if self.folded < 16 + melodic {
                        self.extra_channels += 1;
                        self.folded += 1;
                    }
                    *slot = DROPPED; // counted once
                    return None;
                }
                let ch = self.folded;
                *slot = ch;
                self.folded += 1;
                // A program it had before its first note.
                if let Some(&p) = self.programs.get(usize::from(midi_ch))
                    && p != NONE
                    && let Some(c) = self.channels.get_mut(usize::from(ch))
                {
                    c.patch = patch::GM_FAMILY[usize::from(p >> 3) & 15];
                }
                Some(ch)
            }
        }
    }

    /// The channels a voice plays, by priority (the first holding notes owns it).
    fn voice_channels(&self, v: usize) -> &'static [u8] {
        match (self.mode, self.n_chips, v) {
            (Mode::Gen, _, 0) => &[BASS],
            (Mode::Gen, 1, 1) => &[LEAD, ARP, PAD],
            (Mode::Gen, _, 1) => &[LEAD],
            (Mode::Gen, 2, 3) => &[ARP],
            (Mode::Gen, 2, 4) => &[PAD],
            (Mode::Gen, 2, 5) if self.echo => &[ECHO],
            (_, _, 0) => &[0],
            (_, _, 1) => &[1],
            (_, 2, 3) => &[2],
            (_, 2, 4) => &[3],
            (_, 2, 5) => &[4],
            _ => &[],
        }
    }

    /// The voice a channel plays on.
    fn voice_of(&self, ch: u8) -> Option<usize> {
        (0..6).find(|&v| self.voice_channels(v).contains(&ch))
    }

    /// The voice a drum plays on: hats and perc on B3 with two chips (the generator, not drumless).
    fn drum_voice(&self, d: Drum) -> usize {
        if self.mode == Mode::Gen && self.n_chips == 2 && d.is_hat() && !self.echo {
            5
        } else {
            2
        }
    }

    fn write(&mut self, v: usize, reg: u8, value: u8) {
        let chip = &mut self.chips[(v / 3) & 1];
        chip.write(7 * (v % 3) as u8 + reg, value);
    }

    #[inline(never)]
    fn apply(&mut self, ev: Ev) {
        match ev {
            Ev::On { ch, note, vel } => {
                let Some(c) = self.channels.get_mut(usize::from(ch)) else {
                    return;
                };
                let n = usize::from(c.n);
                if c.open && n > 0 && n < MAX_NOTES {
                    if !c.notes[..n].contains(&note) {
                        let at = c.notes[..n].iter().position(|&x| x > note).unwrap_or(n);
                        c.notes.copy_within(at..n, at + 1);
                        c.notes[at] = note;
                        c.n += 1;
                    }
                } else {
                    c.notes[0] = note;
                    c.n = 1;
                    c.vel = vel;
                    c.starts = c.starts.wrapping_add(1);
                }
                c.open = true;
                if ch == LEAD && self.echo && self.mode == Mode::Gen {
                    let t = self.now.wrapping_add(ECHO_FRAMES * FRAME);
                    self.push(t, Ev::On { ch: ECHO, note, vel });
                }
                self.update_channel(ch);
            }
            Ev::Off { ch, note } => {
                let Some(c) = self.channels.get_mut(usize::from(ch)) else {
                    return;
                };
                let n = usize::from(c.n);
                if let Some(at) = c.notes[..n].iter().position(|&x| x == note) {
                    c.notes.copy_within(at + 1..n, at);
                    c.n -= 1;
                }
                if ch == LEAD && self.echo && self.mode == Mode::Gen {
                    let t = self.now.wrapping_add(ECHO_FRAMES * FRAME);
                    self.push(t, Ev::Off { ch: ECHO, note });
                }
                self.update_channel(ch);
            }
            Ev::Hr { ch } => {
                if let Some(v) = self.voice_of(ch) {
                    let owner = self.voices[v].owner;
                    let list = self.voice_channels(v);
                    // Only if the note will own the voice: it already does, or nothing ahead of it holds notes.
                    let ahead = list
                        .iter()
                        .take_while(|&&c| c != ch)
                        .any(|&c| self.channels[usize::from(c)].n > 0);
                    if (owner == ch || owner == NONE || !ahead) && self.voices[v].drum == NONE {
                        self.hard_restart(v);
                    }
                }
            }
            Ev::Hit { note, vel } => self.hit(note, vel),
            Ev::HitHr { note } => {
                let (d, _) = Drum::of_note(note);
                let v = self.drum_voice(d);
                if self.drum_allows(v, d) {
                    self.hard_restart(v);
                }
            }
            Ev::Cutoff { ch, reg } => {
                if let Some(c) = self.channels.get_mut(usize::from(ch)) {
                    c.cutoff = reg.min(2047);
                }
                self.update_filters();
            }
            Ev::Res { ch, res } => {
                if let Some(c) = self.channels.get_mut(usize::from(ch)) {
                    c.res = res.min(15);
                }
                self.update_filters();
            }
            Ev::Bend { ch, cents } => {
                if let Some(c) = self.channels.get_mut(usize::from(ch)) {
                    c.bend = cents;
                }
            }
            Ev::Mod { ch, cents } => {
                if let Some(c) = self.channels.get_mut(usize::from(ch)) {
                    c.depth = cents;
                }
            }
            Ev::Program { ch, patch } => {
                if let Some(c) = self.channels.get_mut(usize::from(ch)) {
                    c.patch = patch;
                    c.sustain_shift = if ch == ECHO { ECHO_SUSTAIN } else { 0 };
                }
            }
            Ev::Echo(on) => self.echo = on && self.n_chips == 2,
            Ev::KitTune { drum, semis } => {
                if let Some(k) = self.kit_tune.get_mut(usize::from(drum)) {
                    *k = semis;
                }
            }
            Ev::KitExtra { drum, frames } => {
                if let Some(k) = self.kit_extra.get_mut(usize::from(drum)) {
                    *k = frames;
                }
            }
        }
    }

    /// Gate off and ADSR 0, so that the next note's attack starts from a reset envelope (C64 hard restart).
    fn hard_restart(&mut self, v: usize) {
        self.write(v, 5, 0x00);
        self.write(v, 6, 0x00);
        let ctrl = self.chips[(v / 3) & 1].regs[7 * (v % 3) + 4] & !GATE;
        self.write(v, 4, ctrl);
        self.voices[v].gate = false;
    }

    fn drum_allows(&self, v: usize, d: Drum) -> bool {
        let voice = &self.voices[v];
        match DRUMS.get(usize::from(voice.drum)) {
            Some(running) if usize::from(voice.drum_row) < KIT[running.index()].rows.len() => {
                d.priority() >= running.priority()
            }
            _ => true,
        }
    }

    fn update_channel(&mut self, ch: u8) {
        if let Some(v) = self.voice_of(ch) {
            self.update_voice(v);
        }
    }

    /// Who plays voice `v` now: the first of its channels holding notes; a new owner or a new note restarts it, no
    /// notes left releases it.
    fn update_voice(&mut self, v: usize) {
        if self.voices[v].drum != NONE {
            return;
        }
        let list = self.voice_channels(v);
        let active = list.iter().copied().find(|&c| self.channels[usize::from(c)].n > 0);
        match active {
            Some(c) => {
                let voice = &self.voices[v];
                if voice.owner != c || voice.seen != self.channels[usize::from(c)].starts {
                    self.start_note(v, c);
                }
            }
            None => {
                if self.voices[v].gate {
                    let ctrl = self.chips[(v / 3) & 1].regs[7 * (v % 3) + 4] & !GATE;
                    self.write(v, 4, ctrl);
                    self.voices[v].gate = false;
                }
            }
        }
    }

    fn ctrl_of(p: &SidPatch) -> u8 {
        p.wave | if p.ring { 0x04 } else { 0 } | if p.sync { 0x02 } else { 0 }
    }

    fn start_note(&mut self, v: usize, ch: u8) {
        let c = self.channels[usize::from(ch)];
        let p = patch::patch(c.patch);
        let filtered = p.filter != 0;
        let mut sustain = i16::from(p.sr >> 4) + i16::from(c.sustain_shift);
        if c.vel >= ACCENT && !filtered {
            sustain += 1;
        }
        let sr = (sustain.clamp(0, 15) as u8) << 4 | (p.sr & 0x0F);
        {
            let voice = &mut self.voices[v];
            voice.owner = ch;
            voice.seen = c.starts;
            voice.frames = 0;
            voice.arp_i = 0;
            voice.arp_t = 0;
            voice.row = 0;
            voice.pw = p.pw;
            voice.pw_up = p.pw_sweep >= 0;
            voice.cutoff = i32::from(if c.cutoff != NO_CUTOFF { c.cutoff } else { p.cutoff })
                + if c.vel >= ACCENT { ACCENT_CUTOFF } else { 0 };
        }
        self.write(v, 5, p.ad);
        self.write(v, 6, sr);
        let ctrl = Self::ctrl_of(p);
        if self.voices[v].gate {
            // Retrigger: the gate's edge starts the attack again.
            self.write(v, 4, ctrl);
        }
        self.voices[v].gate = true;
        self.melodic_frame(v, false);
        self.update_filters();
    }

    /// The voice's registers for this frame: arpeggio, frame program row, pulse width, vibrato (`advance`: a frame
    /// tick, else the note's start).
    fn melodic_frame(&mut self, v: usize, advance: bool) {
        let voice = self.voices[v];
        let Some(c) = self.channels.get(usize::from(voice.owner)).copied() else {
            return;
        };
        let p = patch::patch(c.patch);
        let mut voice = voice;
        if advance {
            voice.frames = voice.frames.saturating_add(1);
            if c.n > 1 {
                voice.arp_t += 1;
                if voice.arp_t >= p.arp_rate.max(1) {
                    voice.arp_t = 0;
                    voice.arp_i = (voice.arp_i + 1) % c.n;
                }
            }
            if p.pw_sweep != 0 {
                let step = i32::from(p.pw_sweep.unsigned_abs());
                let pw = i32::from(voice.pw) + if voice.pw_up { step } else { -step };
                let (lo, hi) = (i32::from(p.pw_min), i32::from(p.pw_max));
                voice.pw = if pw >= hi {
                    voice.pw_up = false;
                    hi
                } else if pw <= lo {
                    voice.pw_up = true;
                    lo
                } else {
                    pw
                } as u16;
            }
            if c.cutoff == NO_CUTOFF {
                voice.cutoff = (voice.cutoff + i32::from(p.cutoff_sweep)).clamp(0, 2047);
            }
        }
        let n = usize::from(c.n.max(1)).min(MAX_NOTES);
        let base = c.notes[usize::from(voice.arp_i) % n];
        let mut ctrl = Self::ctrl_of(p);
        let mut semis = i32::from(base) + 12 * i32::from(p.octave);
        let table = TABLES.get(usize::from(p.table)).copied().unwrap_or(&[]);
        if let Some(row) = table.get(usize::from(voice.row)) {
            if row.ctrl != 0 {
                ctrl = row.ctrl & !GATE;
            }
            semis = if row.abs {
                i32::from(row.pitch)
            } else {
                semis + i32::from(row.pitch)
            };
            voice.row += 1;
        }
        let mut cents = i32::from(p.detune) + i32::from(c.bend);
        let depth = i32::from(p.vib_depth) + i32::from(c.depth);
        if depth > 0 && voice.frames >= u16::from(p.vib_delay) {
            let rate = u16::from(p.vib_rate.max(2));
            let x = f32::from((voice.frames - u16::from(p.vib_delay)) % rate) / f32::from(rate);
            let tri = if x < 0.5 { 4.0 * x - 1.0 } else { 3.0 - 4.0 * x };
            cents += (tri * depth as f32) as i32;
        }
        self.voices[v] = voice;
        self.set_pitch(v, semis as f32 + cents as f32 / 100.0);
        self.write(v, 2, voice.pw as u8);
        self.write(v, 3, (voice.pw >> 8) as u8 & 0x0F);
        self.write(v, 4, ctrl | if voice.gate { GATE } else { 0 });
    }

    /// The frequency registers for a (fractional) MIDI note.
    fn set_pitch(&mut self, v: usize, note: f32) {
        let f = freq_reg(note);
        self.write(v, 0, f as u8);
        self.write(v, 1, (f >> 8) as u8);
    }

    fn hit(&mut self, note: u8, vel: u8) {
        let (d, offset) = Drum::of_note(note);
        let v = self.drum_voice(d);
        if !self.drum_allows(v, d) {
            return;
        }
        let i = d.index();
        let prog = &KIT[i];
        let voice = &mut self.voices[v];
        voice.owner = NONE;
        voice.drum = i as u8;
        voice.drum_row = 0;
        voice.drum_extra = self.kit_extra[i];
        voice.drum_pitch = offset.saturating_add(self.kit_tune[i]);
        let retrigger = voice.gate;
        // An accent: one sustain step more.
        let sr = if vel >= ACCENT {
            prog.sr.saturating_add(0x10)
        } else {
            prog.sr
        };
        self.write(v, 5, prog.ad);
        self.write(v, 6, sr);
        self.write(v, 2, prog.pw as u8);
        self.write(v, 3, (prog.pw >> 8) as u8 & 0x0F);
        if retrigger {
            let ctrl = self.chips[(v / 3) & 1].regs[7 * (v % 3) + 4] & !GATE;
            self.write(v, 4, ctrl);
        }
        self.drum_frame(v);
        self.update_filters();
    }

    /// The drum's next row (one per frame); its last gated row held for the kit's extra frames.
    fn drum_frame(&mut self, v: usize) {
        let voice = self.voices[v];
        let Some(d) = DRUMS.get(usize::from(voice.drum)) else {
            return;
        };
        let rows = KIT[d.index()].rows;
        let Some(&row) = rows.get(usize::from(voice.drum_row)) else {
            // Over: the voice is free for notes again.
            self.voices[v].drum = NONE;
            self.update_voice(v);
            return;
        };
        let next_is_last = usize::from(voice.drum_row) + 2 == rows.len();
        if next_is_last && voice.drum_extra > 0 {
            self.voices[v].drum_extra -= 1;
        } else {
            self.voices[v].drum_row += 1;
        }
        let Row { ctrl, pitch, .. } = row;
        self.set_pitch(v, f32::from(pitch) + f32::from(voice.drum_pitch));
        self.write(v, 4, ctrl);
        self.voices[v].gate = ctrl & GATE != 0;
    }

    /// Each chip's filter goes to the first voice (chip A: bass, lead, drums; chip B: pad, arp, noise) whose sound
    /// wants it; the others play unfiltered.
    fn update_filters(&mut self) {
        for chip in 0..2 {
            let order: [usize; 3] = if chip == 0 { [0, 1, 2] } else { [4, 3, 5] };
            let mut owner = NONE;
            let (mut mode, mut cutoff, mut res) = (0u8, 0u16, 0u8);
            for v in order {
                let voice = &self.voices[v];
                if let Some(d) = DRUMS.get(usize::from(voice.drum)) {
                    let prog = &KIT[d.index()];
                    if prog.filter != 0 {
                        (owner, mode, cutoff, res) = (v as u8, prog.filter, prog.cutoff, 0);
                        break;
                    }
                } else if let Some(c) = self.channels.get(usize::from(voice.owner)) {
                    let p = patch::patch(c.patch);
                    if p.filter != 0 {
                        let r = if c.res != NONE { c.res } else { p.res };
                        let cut = if c.cutoff != NO_CUTOFF {
                            i32::from(c.cutoff) + if c.vel >= ACCENT { ACCENT_CUTOFF } else { 0 }
                        } else {
                            voice.cutoff
                        };
                        (owner, mode, cutoff, res) = (v as u8, p.filter, cut.clamp(0, 2047) as u16, r);
                        break;
                    }
                }
            }
            self.filter_owner[chip] = owner;
            let s = &mut self.chips[chip];
            let routing = if owner == NONE {
                0
            } else {
                1 << (usize::from(owner) % 3)
            };
            s.write(0x15, (cutoff & 7) as u8);
            s.write(0x16, (cutoff >> 3) as u8);
            s.write(0x17, res << 4 | routing);
            s.write(0x18, mode << 4 | 0x0F);
        }
    }

    /// The frame tick (50 Hz).
    #[inline(never)]
    fn tick(&mut self) {
        for c in &mut self.channels {
            c.open = false;
        }
        for v in 0..usize::from(self.n_chips) * 3 {
            if self.voices[v].drum != NONE {
                self.drum_frame(v);
            } else if self.voices[v].owner != NONE {
                self.melodic_frame(v, true);
            }
        }
        self.update_filters();
    }

    /// Renders one block into `left` and `right` (added): the events due and the frame ticks at their samples.
    /// Inlined (with the chip's sample loop) into its caller: the firmware puts that caller in SRAM.
    #[inline(always)]
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let mut bufs = [[0.0f32; BLOCK]; 2];
        let mut pos = 0usize;
        while pos < BLOCK {
            let t = self.now.wrapping_add(pos as u32);
            // The tick first: a note starting on a tick's sample keeps its first frame.
            if self.to_tick == 0 {
                self.tick();
                self.to_tick = FRAME;
            }
            while self.queued > 0 && due(self.queue[0].0, t) {
                let (_, ev) = self.queue[0];
                self.queue.copy_within(1..self.queued, 0);
                self.queued -= 1;
                self.apply(ev);
            }
            let mut end = BLOCK.min(pos + self.to_tick as usize);
            if self.queued > 0 {
                let d = self.queue[0].0.wrapping_sub(t) as i32;
                if d > 0 {
                    end = end.min(pos + d as usize);
                }
            }
            let gain = super::PLAY_GAIN;
            let n = usize::from(self.n_chips);
            for (chip, buf) in self.chips.iter_mut().zip(bufs.iter_mut()).take(n) {
                chip.render_mono(&mut buf[pos..end], gain);
            }
            self.to_tick -= (end - pos) as u32;
            pos = end;
        }
        self.now = self.now.wrapping_add(BLOCK as u32);
        let [a, b] = &bufs;
        if self.n_chips == 2 {
            // Equal-power pan of ∓0.3.
            let near = libm::sqrtf(0.5 + 0.5 * PAN) * MIX_GAIN;
            let far = libm::sqrtf(0.5 - 0.5 * PAN) * MIX_GAIN;
            for i in 0..BLOCK {
                left[i] += a[i] * near + b[i] * far;
                right[i] += a[i] * far + b[i] * near;
            }
        } else {
            let g = core::f32::consts::FRAC_1_SQRT_2 * MIX_GAIN;
            for i in 0..BLOCK {
                left[i] += a[i] * g;
                right[i] += a[i] * g;
            }
        }
    }
}

/// The 16-bit frequency register for a (fractional) MIDI note on a PAL C64: hz · 2²⁴ / 985,248, rounded.
pub fn freq_reg(note: f32) -> u16 {
    let hz = 440.0 * exp2((note - 69.0) / 12.0);
    clamp(hz * (16_777_216.0 / PAL_HZ) + 0.5, 0.0, 65_535.0) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generative::compose::{PART_BASS, PART_DRUMS, PART_LEAD, PART_PAD};

    fn on(part: u8, note: u8, velocity: u8) -> EventKind {
        EventKind::NoteOn {
            to: Target::Part(part),
            note,
            velocity,
        }
    }

    fn off(part: u8, note: u8) -> EventKind {
        EventKind::NoteOff {
            to: Target::Part(part),
            note,
            velocity: 0,
        }
    }

    /// Renders `blocks` blocks; returns the left channel.
    fn run(s: &mut SidSynth, blocks: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(blocks * BLOCK);
        for _ in 0..blocks {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.render(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
        out
    }

    /// Renders blocks until sample `t`, calling `each` after every block.
    fn until(s: &mut SidSynth, t: u32, mut each: impl FnMut(&SidSynth)) {
        while s.now() < t {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.render(&mut l, &mut r);
            each(s);
        }
    }

    fn freq_of(s: &SidSynth, v: usize) -> u16 {
        let regs = &s.chip(v / 3).regs;
        u16::from(regs[7 * (v % 3)]) | u16::from(regs[7 * (v % 3) + 1]) << 8
    }

    fn ctrl_of(s: &SidSynth, v: usize) -> u8 {
        s.chip(v / 3).regs[7 * (v % 3) + 4]
    }

    fn pitch(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        (ups.len() - 1) as f32 * crate::SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    // REQ: ENG-14
    #[test]
    fn a_note_on_sets_its_frequency_and_gate_at_its_sample() {
        // Live: at once, at the event's sample (block-split render), triangle on voice A1 for a clean pitch.
        let mut s = SidSynth::new(1, Model::Mos8580, Mode::Live);
        s.midi(0, 0xC0, 32, 0); // GM bass family → PW bass
        run(&mut s, 2);
        s.channels[0].patch = 1; // triangle bass
        let at = 17;
        s.midi(at, 0x90, 69, 100);
        // Before the block renders nothing is written; the gate rises at sample `at` within it.
        assert_eq!(ctrl_of(&s, 0) & GATE, 0);
        let start = s.now();
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        s.render(&mut l, &mut r);
        let expect = (440.0f32 * 16_777_216.0 / 985_248.0).round() as u16;
        assert_eq!(freq_of(&s, 0), expect);
        assert_eq!(ctrl_of(&s, 0) & GATE, GATE);
        // The voice is silent before `at` in that block (the chip plays two samples late: allow for it).
        assert!(
            l[..at as usize].iter().all(|&x| (x - l[0]).abs() < 1e-3),
            "sound before the note"
        );
        assert_eq!(start + BLOCK as u32, s.now());
        let x = run(&mut s, 1500);
        let f = pitch(&x[4800..]);
        let cents = 1200.0 * libm::log2f(f / 440.0);
        assert!(cents.abs() < 1.0, "{f} Hz, {cents} cents");
        s.midi(0, 0x80, 69, 0);
        run(&mut s, 1);
        assert_eq!(ctrl_of(&s, 0) & GATE, 0, "note off clears the gate");
        // The generator: the same, LOOKAHEAD later.
        let mut g = SidSynth::new(1, Model::Mos8580, Mode::Gen);
        g.event(5, &on(PART_BASS, 69, 100));
        let t = LOOKAHEAD + 5;
        until(&mut g, t - t % BLOCK as u32, |_| {});
        assert_eq!(ctrl_of(&g, 0) & GATE, 0, "not before its sample");
        run(&mut g, 1);
        assert_eq!(ctrl_of(&g, 0) & GATE, GATE);
        assert_eq!(freq_of(&g, 0), expect);
    }

    // REQ: ENG-14
    #[test]
    fn the_frame_tick_sweeps_pulse_width_and_starts_vibrato_late() {
        let mut s = SidSynth::new(1, Model::Mos6581, Mode::Live);
        s.channels[1].patch = 4; // PW lead: sweep 16, 0x300..0xD00, vibrato after 12 frames
        s.midi(3, 0x91, 69, 100);
        let p = patch::patch(4);
        let (mut pws, mut freqs, mut ticks) = (Vec::new(), Vec::new(), Vec::new());
        let mut last = 0;
        until(&mut s, 400 * FRAME, |s| {
            let pw = u16::from(s.chip(0).regs[9]) | u16::from(s.chip(0).regs[10] & 15) << 8;
            if pws.last() != Some(&pw) {
                pws.push(pw);
                // A frame tick: on a multiple of 960 samples (across block boundaries).
                ticks.push(s.now() - s.now() % BLOCK as u32);
            }
            let f = freq_of(s, 1);
            if f != last {
                freqs.push((s.now(), f));
                last = f;
            }
        });
        let (lo, hi) = (*pws.iter().min().unwrap(), *pws.iter().max().unwrap());
        assert_eq!((lo, hi), (p.pw_min, p.pw_max), "the sweep bounces between min and max");
        let turns = pws.windows(3).filter(|w| (w[1] > w[0]) != (w[2] > w[1])).count();
        assert!(turns >= 2, "{turns} turns");
        for w in ticks.windows(2).skip(1) {
            let d = w[1] - w[0];
            assert!(d.abs_diff(FRAME) < BLOCK as u32 + 1, "ticks {d} apart");
        }
        // Vibrato: the pitch stays put for the delay, then moves.
        let first_move = freqs.get(1).map(|&(t, _)| t).unwrap();
        let delay = u32::from(p.vib_delay) * FRAME;
        assert!(
            first_move >= delay && first_move <= delay + FRAME + BLOCK as u32,
            "{first_move}"
        );
    }

    // REQ: ENG-14
    #[test]
    fn a_chord_on_one_voice_is_an_arpeggio_one_note_per_frame() {
        let mut s = SidSynth::new(2, Model::Mos8580, Mode::Gen);
        s.set_track(0, [1, 4, 12, 9], false); // pad: chord arp saw, arp_rate 1
        for n in [60, 64, 67] {
            s.event(0, &on(PART_PAD, n, 80));
        }
        let mut seen = Vec::new();
        until(&mut s, LOOKAHEAD + 12 * FRAME, |s| {
            let f = freq_of(s, 4);
            if f != 0 && seen.last() != Some(&f) {
                seen.push(f);
            }
        });
        let want: Vec<u16> = [60u8, 64, 67].iter().map(|&n| freq_reg(f32::from(n))).collect();
        assert!(seen.len() >= 9, "{seen:?}");
        for (i, f) in seen.iter().enumerate() {
            assert_eq!(*f, want[i % 3], "note {i}");
        }
    }

    // REQ: ENG-14
    #[test]
    fn roles_get_their_voices_drums_have_priority_and_the_filter_an_owner() {
        // Two chips: bass A1, lead A2, kick A3, arp B1, pad B2, hats B3.
        let mut s = SidSynth::new(2, Model::Mos6581, Mode::Gen);
        s.set_track(0, [2, 4, 14, 9], false); // filtered saw bass, PW lead, saw swell pad (filtered), pluck arp
        s.event(0, &on(PART_BASS, 36, 100));
        s.event(0, &on(PART_LEAD, 72, 100));
        s.event(0, &on(PART_PAD, 60, 100));
        s.event(0, &on(4, 84, 100));
        s.event(0, &on(PART_DRUMS, 36, 100));
        s.event(0, &on(PART_DRUMS, 42, 100));
        until(&mut s, LOOKAHEAD + BLOCK as u32, |_| {});
        for (v, n) in [(0usize, 36u8), (1, 72), (3, 84), (4, 60)] {
            assert!(s.voices[v].owner != NONE, "voice {v}");
            assert_eq!(freq_of(&s, v), freq_reg(f32::from(n)), "voice {v}");
        }
        assert_eq!(s.voices[2].drum, Drum::Kick as u8);
        assert_eq!(s.voices[5].drum, Drum::ClosedHat as u8);
        // The filter: chip A to the bass (its patch wants one), chip B to the pad, not the arp.
        assert_eq!(s.chip(0).regs[0x17] & 7, 1);
        assert_eq!(s.chip(1).regs[0x17] & 7, 2);
        // A snare doesn't interrupt the kick; after it, the kick interrupts the snare.
        let t = s.now();
        s.event(0, &on(PART_DRUMS, 38, 100));
        until(&mut s, t + LOOKAHEAD + 2 * BLOCK as u32, |_| {});
        assert_eq!(s.voices[2].drum, Drum::Kick as u8, "a snare doesn't cut the kick");
        until(&mut s, t + 10 * FRAME, |_| {});
        assert_eq!(s.voices[2].drum, NONE, "the kick is over");
        s.event(0, &on(PART_DRUMS, 38, 100));
        let end = s.now() + LOOKAHEAD + 2 * BLOCK as u32;
        until(&mut s, end, |_| {});
        assert_eq!(s.voices[2].drum, Drum::Snare as u8);
        s.event(0, &on(PART_DRUMS, 36, 100));
        let end = s.now() + LOOKAHEAD + 2 * BLOCK as u32;
        until(&mut s, end, |_| {});
        assert_eq!(s.voices[2].drum, Drum::Kick as u8, "a kick cuts the snare");
        // One chip: lead on A2; the arp takes it when the lead rests, the pad when both rest; hats on A3.
        let mut s = SidSynth::new(1, Model::Mos8580, Mode::Gen);
        s.set_track(0, [0, 4, 11, 9], false);
        s.event(0, &on(PART_PAD, 60, 80));
        s.event(0, &on(4, 84, 80));
        s.event(0, &on(PART_DRUMS, 42, 80));
        until(&mut s, LOOKAHEAD + BLOCK as u32, |_| {});
        assert_eq!(s.voices[1].owner, ARP);
        assert_eq!(s.voices[2].drum, Drum::ClosedHat as u8);
        s.event(0, &on(PART_LEAD, 72, 80));
        let end = s.now() + LOOKAHEAD + BLOCK as u32;
        until(&mut s, end, |_| {});
        assert_eq!(s.voices[1].owner, LEAD);
        s.event(0, &off(PART_LEAD, 72));
        s.event(0, &off(4, 84));
        let end = s.now() + LOOKAHEAD + BLOCK as u32;
        until(&mut s, end, |_| {});
        assert_eq!(s.voices[1].owner, PAD);
        assert_eq!(freq_of(&s, 1), freq_reg(60.0));
        // The filter goes to the highest role wanting it: bass over lead.
        let mut s = SidSynth::new(1, Model::Mos8580, Mode::Gen);
        s.set_track(0, [0, 2, 11, 9], false); // bass unfiltered, lead the filtered saw
        s.event(0, &on(PART_BASS, 36, 80));
        s.event(0, &on(PART_LEAD, 60, 80));
        until(&mut s, LOOKAHEAD + BLOCK as u32, |_| {});
        assert_eq!(s.chip(0).regs[0x17] & 7, 2, "the lead has it");
        s.set_track(0, [2, 2, 11, 9], false);
        s.event(0, &on(PART_BASS, 38, 80));
        let end = s.now() + LOOKAHEAD + BLOCK as u32;
        until(&mut s, end, |_| {});
        assert_eq!(s.chip(0).regs[0x17] & 7, 1, "the bass first");
    }

    /// One kit hit alone on chip A (8580), its output and the voice's gate per frame.
    fn hit_alone(note: u8) -> (Vec<f32>, Vec<bool>) {
        let mut s = SidSynth::new(1, Model::Mos8580, Mode::Live);
        s.midi(0, 0x99, note, 100);
        let mut gates = Vec::new();
        let mut x = Vec::new();
        for _ in 0..(20 * FRAME as usize / BLOCK) {
            x.extend(run(&mut s, 1));
            if s.now() % FRAME == FRAME / 2 {
                gates.push(ctrl_of(&s, 2) & GATE != 0);
            }
        }
        (x, gates)
    }

    /// The share of `x`'s energy above `hz` (a DFT of the whole slice, bins every few Hz).
    fn share_above(x: &[f32], hz: f32) -> f32 {
        let n = x.len();
        let mean = x.iter().sum::<f32>() / n as f32;
        let x: Vec<f32> = x.iter().map(|v| v - mean).collect();
        let (mut above, mut total) = (0.0f32, 0.0f32);
        for k in 1..n / 2 {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, &v) in x.iter().enumerate() {
                let ph = core::f32::consts::TAU * (k * i % n) as f32 / n as f32;
                re += v * ph.cos();
                im += v * ph.sin();
            }
            let e = re * re + im * im;
            total += e;
            if k as f32 * crate::SAMPLE_RATE / n as f32 > hz {
                above += e;
            }
        }
        above / total
    }

    // REQ: ENG-14
    #[test]
    fn the_kit_kick_falls_hats_are_bright_and_every_hit_ends() {
        let mut s = SidSynth::new(1, Model::Mos8580, Mode::Live);
        s.midi(0, 0x99, 36, 100);
        let mut notes = Vec::new();
        until(&mut s, 8 * FRAME, |s| {
            if s.now() % FRAME == FRAME / 2 {
                notes.push(freq_of(s, 2));
            }
        });
        assert!(
            notes[1..6].windows(2).all(|w| w[1] < w[0]),
            "the kick's pitch falls: {notes:?}"
        );
        let (kick, gates) = hit_alone(36);
        let after = &kick[2 * FRAME as usize..2 * FRAME as usize + 1024];
        let low = 1.0 - share_above(after, 200.0);
        assert!(low > 0.5, "kick energy below 200 Hz after frame 2: {low}");
        let rows = KIT[0].rows.len();
        assert!(gates.iter().skip(rows).all(|&g| !g), "the kick ends: {gates:?}");
        for note in [42, 46] {
            let (hat, gates) = hit_alone(note);
            let body = &hat[256..256 + 1024];
            let high = share_above(body, 5_000.0);
            assert!(high > 0.8, "hat {note}: {high} of its energy above 5 kHz");
            let rows = KIT[Drum::of_note(note).0.index()].rows.len();
            assert!(gates.iter().skip(rows).all(|&g| !g), "hat {note} ends: {gates:?}");
        }
        for note in [38, 39, 45, 56] {
            let (_, gates) = hit_alone(note);
            let rows = KIT[Drum::of_note(note).0.index()].rows.len();
            assert!(gates.iter().skip(rows).all(|&g| !g), "{note} ends: {gates:?}");
        }
    }

    // REQ: ENG-14
    #[test]
    fn a_hard_restart_starts_the_next_attack_on_time() {
        // A note with a slow release (its rate counter runs up to 31,251), then a new one with a short attack: on the
        // chip the counter would first wrap at 0x8000 (the ADSR delay bug, up to 33 ms). The hard restart, two
        // frames ahead, leaves the envelope reset for the new note.
        let mut worst = 0;
        for gap in [3u32, 5, 7, 9, 11, 13, 17, 19, 23, 29] {
            let mut s = SidSynth::new(1, Model::Mos8580, Mode::Gen);
            s.set_track(0, [1, 4, 11, 9], false); // bass on voice 1: triangle bass, hard restart 2
            s.channels[BASS as usize].patch = 1;
            s.event(0, &on(PART_BASS, 48, 100));
            until(&mut s, 40 * FRAME, |_| {});
            // A slow release first: R = 15.
            s.write(0, 6, 0xCF);
            s.event(0, &off(PART_BASS, 48));
            until(&mut s, 40 * FRAME + gap * FRAME, |_| {});
            s.event(7, &on(PART_BASS, 50, 100));
            let note_at = s.now() + 7 + LOOKAHEAD;
            // The attack (A = 0) has reached the top within 2 frames of the note's sample.
            let mut reached = None;
            until(&mut s, note_at + 3 * FRAME, |s| {
                if reached.is_none() && s.now() > note_at && s.chip(0).env(0) == 255 {
                    reached = Some(s.now() - note_at);
                }
            });
            let r = reached.expect("the attack never finished");
            worst = worst.max(r);
        }
        // SPEC §13.16.7 asks for 2 frames; the attack (A = 0, 2.3 ms) from a reset counter is far quicker. Without
        // the hard restart the counter's wrap delays it by up to 33 ms.
        assert!(worst <= FRAME / 2, "{worst} samples");
    }

    // REQ: ENG-14
    #[test]
    fn a_cutoff_lane_moves_the_register_monotonically_and_unknown_params_are_counted() {
        let mut s = SidSynth::new(1, Model::Mos6581, Mode::Gen);
        s.set_track(0, [2, 4, 11, 9], false); // filtered saw bass
        s.event(0, &on(PART_BASS, 36, 100));
        let mut regs = Vec::new();
        for k in 0..=20 {
            let hz = 300.0 * libm::powf(5_000.0 / 300.0, k as f32 / 20.0);
            s.event(
                0,
                &EventKind::SetParam {
                    part: PART_BASS,
                    id: ids::FILTER_CUTOFF,
                    value: hz,
                },
            );
            let end = s.now() + LOOKAHEAD + BLOCK as u32;
            until(&mut s, end, |_| {});
            let r = s.chip(0).regs;
            regs.push(u16::from(r[0x15] & 7) | u16::from(r[0x16]) << 3);
        }
        assert!(regs.windows(2).all(|w| w[1] >= w[0]), "{regs:?}");
        assert!(regs[20] > regs[0] + 200, "{regs:?}");
        let before = s.ignored;
        s.event(
            0,
            &EventKind::SetParam {
                part: PART_BASS,
                id: ids::LFO1_RATE,
                value: 3.0,
            },
        );
        assert_eq!(s.ignored, before + 1);
    }

    // REQ: ENG-14
    #[test]
    fn live_channels_map_to_voices_and_files_fold_onto_five() {
        let mut s = SidSynth::new(2, Model::Mos6581, Mode::Live);
        for (ch, v) in [(0u8, 0usize), (1, 1), (2, 3), (3, 4), (4, 5)] {
            s.midi(0, 0x90 | ch, 60 + ch, 100);
            run(&mut s, 1);
            assert_eq!(s.voices[v].owner, ch, "channel {ch}");
            assert_eq!(freq_of(&s, v), freq_reg(f32::from(60 + ch)));
        }
        s.midi(0, 0x95, 70, 100);
        run(&mut s, 1);
        assert_eq!(
            s.voices.iter().filter(|v| v.owner == 5).count(),
            0,
            "channel 6 is ignored"
        );
        for (note, d) in [
            (36, Drum::Kick),
            (38, Drum::Snare),
            (39, Drum::Clap),
            (42, Drum::ClosedHat),
        ] {
            let mut s = SidSynth::new(2, Model::Mos6581, Mode::Live);
            s.midi(0, 0x99, note, 100);
            run(&mut s, 1);
            assert_eq!(s.voices[2].drum, d as u8, "drum note {note}");
        }
        // Program change: the GM family's patch (synth lead → saw lead).
        s.midi(0, 0xC1, 81, 0);
        run(&mut s, 1);
        assert_eq!(s.channels[1].patch, 5);
        // One chip: channels 1–2 only.
        let mut s = SidSynth::new(1, Model::Mos6581, Mode::Live);
        s.midi(0, 0x92, 60, 100);
        run(&mut s, 1);
        assert!(s.voices.iter().all(|v| v.owner == NONE));
        // A file: channels in order of first note; the 6th and 7th dropped and counted once each.
        let mut f = SidSynth::new(2, Model::Mos6581, Mode::File);
        f.midi(0, 0xC7, 33, 0); // a program before its first note
        for ch in [7u8, 3, 0, 12, 5, 1, 2, 1] {
            f.midi(0, 0x90 | ch, 60, 100);
        }
        until(&mut f, LOOKAHEAD + BLOCK as u32, |_| {});
        assert_eq!(&f.fold[..8], &[2, DROPPED, DROPPED, 1, NONE, 4, NONE, 0]);
        assert_eq!(f.fold[12], 3);
        assert_eq!(f.voices[1].owner, 1, "channel 4 (the second to play) on voice A2");
        assert_eq!(f.extra_channels, 2);
        assert_eq!(
            f.channels[0].patch,
            patch::GM_FAMILY[4],
            "channel 8's program, set before its note"
        );
    }

    // REQ: ENG-14
    #[test]
    fn every_patch_renders_finite_and_audible_within_its_peak() {
        for (i, _) in PATCHES_ALL.iter().enumerate() {
            for note in [48u8, 72] {
                let mut s = SidSynth::new(1, Model::Mos6581, Mode::Live);
                s.channels[1].patch = i as u8;
                s.midi(0, 0x91, note, 100);
                let x = run(&mut s, 3000);
                let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(x.iter().all(|v| v.is_finite()), "patch {i}");
                assert!(peak <= 1.0, "patch {i} note {note}: peak {peak}");
                // The sound: less the same chip with no note (its DC bias settling through the output stage's
                // ~1.2 Hz high pass would pass for sound).
                let quiet = run(&mut SidSynth::new(1, Model::Mos6581, Mode::Live), 3000);
                let rms = (x.iter().zip(&quiet).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() / x.len() as f32).sqrt();
                assert!(rms > 0.005, "patch {i} ({}) note {note}: rms {rms}", patch::NAMES[i]);
            }
        }
    }

    const PATCHES_ALL: [SidPatch; patch::PATCHES.len()] = patch::PATCHES;

    // REQ: ENG-14
    #[test]
    fn the_synth_is_small() {
        assert!(core::mem::size_of::<Sid>() <= 400, "{}", core::mem::size_of::<Sid>());
        assert!(
            core::mem::size_of::<SidSynth>() <= 2 * core::mem::size_of::<Sid>() + 1536,
            "{}",
            core::mem::size_of::<SidSynth>()
        );
    }
}

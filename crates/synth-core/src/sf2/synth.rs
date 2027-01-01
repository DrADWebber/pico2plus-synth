// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A General MIDI synth on a SoundFont (PLAN M8.9): 16 MIDI channels, a pool of sample voices (no heap). Each
//! voice plays a zone's sample (16-bit, linear interpolation, its loop mode) at its pitch (key, root key, scale
//! tuning, coarse and fine tune, the sample's correction, pitch bend, vibrato), through the volume envelope (delay,
//! attack, hold, decay, sustain, release; attack linear, the rest in decibels), the modulation envelope and the two
//! LFOs (to pitch, filter and volume), a resonant low-pass filter, attenuation and panning. The SF2 default
//! modulators that matter: velocity and controllers 7 and 11 (a square law, ~the specification's concave 96 dB
//! curve), controller 10 (pan), 1 (vibrato, up to 50 cents), pitch bend (±2 semitones, RPN 0 sets it), 64
//! (sustain). Exclusive classes choke each other (open and closed hi-hat). Parameters are worked out once a block,
//! the samples mixed in a tight loop. Channel 10 plays the drum kits (bank 128).

use super::{Font, Zone, ZoneRef, op};
use crate::dsp::fastmath::{clamp, exp2, sin_cycles};
use crate::dsp::svf::Svf;
use crate::{BLOCK, SAMPLE_RATE};

/// Voices in the pool (a note may take several: layers, stereo pairs).
pub const MAX_VOICES: usize = 24;

/// Zone references the channels' presets may hold together ([`ZoneRef`]: 8 bytes each; with the rest the synth
/// fits the board's 16 KB player area). GeneralUser's bank 0 pianos have up to 1158 zones, most presets a few
/// dozen; a preset that doesn't fit is walked through the font at each note instead.
pub const ZONE_POOL: usize = 1200;

/// The output gain a synth starts with (+18 dB over 0.5: measured against the engines, PLAN M8.9).
pub const DEFAULT_GAIN: f32 = 4.0;

const DT: f32 = BLOCK as f32 / SAMPLE_RATE;

/// Seconds from timecents (−32768: none at all), at most 100 s.
fn seconds(tc: i32) -> f32 {
    if tc <= -32_000 {
        0.0
    } else {
        exp2(tc.min(8_000) as f32 / 1200.0)
    }
}

/// Hz from absolute cents (8.176 Hz at 0).
fn hz(cents: f32) -> f32 {
    8.176 * exp2(cents / 1200.0)
}

/// Linear gain from centibels of attenuation.
fn gain_cb(cb: f32) -> f32 {
    exp2(-cb / 200.0 * core::f32::consts::LOG2_10)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Off,
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

/// The volume envelope: linear while attacking, in centibels after (`atten`), as the specification has it.
#[derive(Clone, Copy, Debug, Default)]
struct VolEnv {
    stage: Stage,
    t: f32,
    atten: f32,
    delay: f32,
    attack: f32,
    hold: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

impl VolEnv {
    const OFF: VolEnv = VolEnv {
        stage: Stage::Off,
        t: 0.0,
        atten: 0.0,
        delay: 0.0,
        attack: 0.0,
        hold: 0.0,
        decay: 0.0,
        sustain: 0.0,
        release: 0.0,
    };

    /// The envelope's gain after another block.
    fn step(&mut self) -> f32 {
        self.t += DT;
        loop {
            match self.stage {
                Stage::Delay if self.t >= self.delay => (self.stage, self.t) = (Stage::Attack, self.t - self.delay),
                Stage::Attack if self.t >= self.attack => {
                    (self.stage, self.t, self.atten) = (Stage::Hold, self.t - self.attack, 0.0);
                }
                Stage::Hold if self.t >= self.hold => (self.stage, self.t) = (Stage::Decay, self.t - self.hold),
                _ => break,
            }
        }
        match self.stage {
            Stage::Off | Stage::Delay => 0.0,
            Stage::Attack => self.t / self.attack.max(1e-4),
            Stage::Hold | Stage::Sustain => gain_cb(self.atten),
            Stage::Decay => {
                // 96 dB in the decay time; it stops at the sustain level.
                self.atten += 960.0 * DT / self.decay.max(1e-4);
                if self.atten >= self.sustain {
                    (self.atten, self.stage) = (self.sustain, Stage::Sustain);
                }
                gain_cb(self.atten)
            }
            Stage::Release => {
                self.atten += 960.0 * DT / self.release.max(1e-4);
                if self.atten >= 960.0 {
                    self.stage = Stage::Off;
                    return 0.0;
                }
                gain_cb(self.atten)
            }
        }
    }

    fn release(&mut self) {
        if self.stage == Stage::Off {
            return;
        }
        if matches!(self.stage, Stage::Delay | Stage::Attack) {
            // From where the attack got to, in centibels.
            let g = if self.stage == Stage::Delay {
                0.0
            } else {
                self.t / self.attack.max(1e-4)
            };
            self.atten = if g <= 1e-5 { 960.0 } else { -200.0 * libm::log10f(g) };
        }
        self.stage = Stage::Release;
    }
}

/// The modulation envelope: 0–1, linear stages.
#[derive(Clone, Copy, Debug, Default)]
struct ModEnv {
    stage: Stage,
    t: f32,
    value: f32,
    delay: f32,
    attack: f32,
    hold: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

impl ModEnv {
    const OFF: ModEnv = ModEnv {
        stage: Stage::Off,
        t: 0.0,
        value: 0.0,
        delay: 0.0,
        attack: 0.0,
        hold: 0.0,
        decay: 0.0,
        sustain: 0.0,
        release: 0.0,
    };

    fn step(&mut self) -> f32 {
        self.t += DT;
        loop {
            match self.stage {
                Stage::Delay if self.t >= self.delay => (self.stage, self.t) = (Stage::Attack, self.t - self.delay),
                Stage::Attack if self.t >= self.attack => (self.stage, self.t) = (Stage::Hold, self.t - self.attack),
                Stage::Hold if self.t >= self.hold => (self.stage, self.t) = (Stage::Decay, self.t - self.hold),
                _ => break,
            }
        }
        self.value = match self.stage {
            Stage::Off | Stage::Delay => 0.0,
            Stage::Attack => self.t / self.attack.max(1e-4),
            Stage::Hold => 1.0,
            Stage::Decay => (1.0 - self.t / self.decay.max(1e-4)).max(self.sustain),
            Stage::Sustain => self.sustain,
            Stage::Release => (self.value - DT / self.release.max(1e-4)).max(0.0),
        };
        self.value
    }
}

/// A triangle LFO after its delay: −1..1.
#[derive(Clone, Copy, Debug, Default)]
struct Lfo {
    delay: f32,
    freq: f32,
    phase: f32,
    t: f32,
}

impl Lfo {
    const OFF: Lfo = Lfo {
        delay: 0.0,
        freq: 0.0,
        phase: 0.0,
        t: 0.0,
    };

    fn step(&mut self) -> f32 {
        self.t += DT;
        if self.t < self.delay {
            return 0.0;
        }
        self.phase += self.freq * DT;
        self.phase -= libm::floorf(self.phase);
        1.0 - 4.0 * (self.phase - 0.5).abs()
    }
}

/// A note's voice worked out ahead ([`Sf2Synth::ready`]), started by [`Sf2Synth::start_ready`].
#[derive(Clone, Copy, Debug)]
pub struct Ready {
    voice: Voice,
    /// The zone sets its own velocity (the note's doesn't change the gain).
    fixed_velocity: bool,
}

/// One sounding zone.
#[derive(Clone, Copy, Debug, Default)]
pub struct Voice {
    channel: u8,
    note: u8,
    /// A newer voice has a bigger number (the oldest goes first when the pool is full).
    age: u32,
    /// Released by the key, but the sustain pedal holds it.
    held: bool,
    exclusive: i16,
    // The sample: absolute frames in the font's data; loop (1: continuous, 3: until released).
    end: u32,
    loop_start: u32,
    loop_end: u32,
    loop_mode: u8,
    pos: u64,
    /// This block's step through the sample (32.32), from [`Sf2Synth::control`].
    step: u64,
    /// Fixed pitch (cents above the sample's own rate) and its rate's ratio to ours.
    cents: f32,
    rate_ratio: f32,
    attenuation: f32,
    velocity_gain: f32,
    pan: f32,
    vol_env: VolEnv,
    mod_env: ModEnv,
    vib: Lfo,
    mod_lfo: Lfo,
    vib_to_pitch: f32,
    mod_lfo_to_pitch: f32,
    mod_lfo_to_filter: f32,
    mod_lfo_to_volume: f32,
    mod_env_to_pitch: f32,
    mod_env_to_filter: f32,
    filter_fc: f32,
    /// The filter's resonance (from the zone's Q: fixed, so worked out when the voice starts).
    filter_res: f32,
    filter_on: bool,
    filter: Svf,
    /// The gains at the end of this block and the last (ramped between).
    gain_l: f32,
    gain_r: f32,
    gain_l0: f32,
    gain_r0: f32,
}

impl Voice {
    /// A silent voice (the same as `Voice::default()`, usable in a `const`).
    const OFF: Voice = Voice {
        channel: 0,
        note: 0,
        age: 0,
        held: false,
        exclusive: 0,
        end: 0,
        loop_start: 0,
        loop_end: 0,
        loop_mode: 0,
        pos: 0,
        step: 0,
        cents: 0.0,
        rate_ratio: 0.0,
        attenuation: 0.0,
        velocity_gain: 0.0,
        pan: 0.0,
        vol_env: VolEnv::OFF,
        mod_env: ModEnv::OFF,
        vib: Lfo::OFF,
        mod_lfo: Lfo::OFF,
        vib_to_pitch: 0.0,
        mod_lfo_to_pitch: 0.0,
        mod_lfo_to_filter: 0.0,
        mod_lfo_to_volume: 0.0,
        mod_env_to_pitch: 0.0,
        mod_env_to_filter: 0.0,
        filter_fc: 0.0,
        filter_res: 0.0,
        filter_on: false,
        filter: Svf::new(),
        gain_l: 0.0,
        gain_r: 0.0,
        gain_l0: 0.0,
        gain_r0: 0.0,
    };

    fn active(&self) -> bool {
        self.vol_env.stage != Stage::Off
    }
}

/// Where a channel's preset's zone references are (PLAN M8.12: found at its first note after a program change).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refs {
    /// Not looked for yet.
    Unknown,
    /// In the pool: from, how many, the preset's global bag.
    At(u16, u16, u16),
    /// Too many for the pool: each note walks the preset in the font.
    Walk,
}

/// A MIDI channel's settings.
#[derive(Clone, Copy, Debug)]
struct Channel {
    program: u8,
    bank: u16,
    /// The preset (looked up at the first note after a program change: `fresh` until then).
    preset: Option<usize>,
    fresh: bool,
    /// The bank and program `preset` was looked up for.
    looked: Option<(u16, u8)>,
    refs: Refs,
    volume: u8,
    expression: u8,
    pan: u8,
    modulation: u8,
    /// −8192..8191, and the range in semitones (RPN 0).
    bend: i16,
    bend_range: f32,
    rpn: (u8, u8),
    sustain: bool,
    /// Reverb (CC 91) and chorus (CC 93) send levels, 0–127 (SPEC §13.15.1); [`Sf2Synth::render_fx`] uses them.
    reverb: u8,
    chorus: u8,
}

impl Channel {
    const NEW: Channel = Channel {
        program: 0,
        bank: 0,
        preset: None,
        fresh: true,
        looked: None,
        refs: Refs::Unknown,
        volume: 100,
        expression: 127,
        pan: 64,
        modulation: 0,
        bend: 0,
        bend_range: 2.0,
        rpn: (127, 127),
        sustain: false,
        reverb: DEFAULT_REVERB,
        chorus: DEFAULT_CHORUS,
    };
}

/// A channel's reverb and chorus sends before any CC 91/93 (0–127): about the fixed part sends the board used
/// before per-channel sends (0.3 and 0.1), so a MIDI file without them sounds as it did.
pub const DEFAULT_REVERB: u8 = 38;
pub const DEFAULT_CHORUS: u8 = 13;

/// The synth: a font, 16 channels, the voices and the channels' zone references (~16 KB: on the board it lives in
/// the PSRAM).
pub struct Sf2Synth<'a> {
    font: Font<'a>,
    ch: [Channel; 16],
    voices: [Voice; MAX_VOICES],
    /// The channels' zone references ([`Refs::At`]), and how much of the pool is taken (by them and by those of
    /// presets since changed: [`Sf2Synth::compact`] takes those back).
    refs: [ZoneRef; ZONE_POOL],
    refs_used: usize,
    /// Voices it may use (the board, by CPU).
    pub voice_limit: usize,
    age: u32,
    /// Note-ons that looked their zones up in the font (all but [`Sf2Synth::start_ready`]'s): each a walk through
    /// the font's records, on the board in the PSRAM (PLAN M8.33: the generator's kit hits).
    pub lookups: u32,
    /// Output gain. GM fonts leave headroom and the SF2 curves take ~17 dB at volume 100, velocity 100, centre pan:
    /// [`DEFAULT_GAIN`] brings a song up to about the synth engines' level (the board's master limiter takes peaks).
    pub gain: f32,
}

impl<'a> Sf2Synth<'a> {
    /// A synth with no font (silent). On the board it is copied from here into the PSRAM and given its font with
    /// [`reset`](Self::reset), so the ~16 KB value is never built on core 0's small stack.
    pub const EMPTY: Sf2Synth<'a> = Sf2Synth {
        font: Font::EMPTY,
        ch: [Channel::NEW; 16],
        voices: [Voice::OFF; MAX_VOICES],
        refs: [ZoneRef::EMPTY; ZONE_POOL],
        refs_used: 0,
        voice_limit: MAX_VOICES,
        age: 0,
        lookups: 0,
        gain: DEFAULT_GAIN,
    };

    pub fn new(font: Font<'a>) -> Self {
        let mut s = Self::EMPTY;
        s.reset(font);
        s
    }

    /// Starts again with `font`, in place: every voice silent, every channel at its power-on settings (program 0,
    /// volume 100, pan centre …). `voice_limit` and `gain` are kept.
    pub fn reset(&mut self, font: Font<'a>) {
        self.font = font;
        self.ch = [Channel::NEW; 16];
        for v in self.voices.iter_mut() {
            *v = Voice::OFF;
        }
        self.age = 0;
        self.refs_used = 0;
    }

    /// Voices sounding now.
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| v.active()).count()
    }

    /// Channel `c`'s preset (its bank, or the drum kits on channel 10) and its zone references: looked up at its
    /// first note after a program change (or a reset), so a change costs nothing until the channel plays.
    fn select(&mut self, c: usize) {
        let ch = &mut self.ch[c];
        if ch.fresh {
            let bank = if c == 9 { 128 } else { ch.bank };
            ch.fresh = false;
            // The same program again (the generator sends each part's at every patch load) keeps what was found.
            if ch.looked != Some((bank, ch.program)) {
                ch.preset = self.font.preset(bank, ch.program);
                ch.looked = Some((bank, ch.program));
                ch.refs = Refs::Unknown;
            }
        }
        let Some(p) = ch.preset else { return };
        if ch.refs != Refs::Unknown {
            return;
        }
        let mut found = self.place(p);
        if found.is_none() && self.refs_used > 0 {
            self.compact();
            found = self.place(p);
        }
        self.ch[c].refs = found.map_or(Refs::Walk, |(from, n, pg)| Refs::At(from as u16, n as u16, pg));
    }

    /// Preset `p`'s zone references at the end of the pool: where, how many, its global bag; `None` if they don't fit.
    fn place(&mut self, p: usize) -> Option<(usize, usize, u16)> {
        let from = self.refs_used;
        let (pg, n) = self.font.zone_refs(p, self.refs.get_mut(from..)?)?;
        self.refs_used = from + n;
        Some((from, n, pg))
    }

    /// Moves the channels' zone references to the start of the pool, in order, leaving out those no channel uses.
    fn compact(&mut self) {
        // The channels by where their references start (each moves down, never over one not moved yet).
        let mut order = [(usize::MAX, 0usize); 16];
        for (c, o) in order.iter_mut().enumerate() {
            if let Refs::At(from, _, _) = self.ch[c].refs {
                *o = (usize::from(from), c);
            }
        }
        order.sort_unstable();
        let mut used = 0;
        for &(_, c) in order.iter().take_while(|o| o.0 != usize::MAX) {
            if let Refs::At(from, n, pg) = self.ch[c].refs {
                let from = usize::from(from);
                let end = (from + usize::from(n)).min(ZONE_POOL);
                self.refs.copy_within(from..end, used);
                self.ch[c].refs = Refs::At(used as u16, n, pg);
                used += end - from;
            }
        }
        self.refs_used = used;
    }

    /// A MIDI message (status, data 1, data 2).
    pub fn handle(&mut self, status: u8, d1: u8, d2: u8) {
        let c = usize::from(status & 15);
        match status & 0xF0 {
            0x90 if d2 > 0 => self.note_on(c, d1 & 127, d2 & 127),
            0x80 | 0x90 => self.note_off(c, d1 & 127),
            0xB0 => self.controller(c, d1 & 127, d2 & 127),
            0xC0 => {
                self.ch[c].program = d1 & 127;
                self.ch[c].fresh = true;
            }
            0xE0 => self.ch[c].bend = ((i16::from(d2 & 127) << 7) | i16::from(d1 & 127)) - 8192,
            _ => {}
        }
    }

    fn controller(&mut self, c: usize, cc: u8, v: u8) {
        let ch = &mut self.ch[c];
        match cc {
            0 => ch.bank = u16::from(v),
            1 => ch.modulation = v,
            6 if ch.rpn == (0, 0) => ch.bend_range = f32::from(v),
            7 => ch.volume = v,
            10 => ch.pan = v,
            11 => ch.expression = v,
            91 => ch.reverb = v,
            93 => ch.chorus = v,
            64 => {
                ch.sustain = v >= 64;
                if !ch.sustain {
                    for voice in self.voices.iter_mut().filter(|x| x.channel as usize == c && x.held) {
                        voice.held = false;
                        voice.vol_env.release();
                        voice.mod_env.stage = Stage::Release;
                    }
                }
            }
            100 => ch.rpn.0 = v,
            101 => ch.rpn.1 = v,
            120 | 123 => {
                for voice in self.voices.iter_mut().filter(|x| x.channel as usize == c) {
                    if cc == 120 {
                        voice.vol_env.stage = Stage::Off;
                    } else {
                        voice.vol_env.release();
                    }
                }
            }
            121 => {
                // Reset all controllers: the sends stay (GM's recommended practice leaves them, like the program).
                let (program, bank, preset, fresh, looked, refs, reverb, chorus) = (
                    ch.program, ch.bank, ch.preset, ch.fresh, ch.looked, ch.refs, ch.reverb, ch.chorus,
                );
                *ch = Channel {
                    program,
                    bank,
                    preset,
                    fresh,
                    looked,
                    refs,
                    reverb,
                    chorus,
                    ..Channel::NEW
                };
            }
            _ => {}
        }
    }

    fn note_off(&mut self, c: usize, note: u8) {
        let sustain = self.ch[c].sustain;
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.active() && v.channel as usize == c && v.note == note)
        {
            if sustain {
                v.held = true;
            } else if v.vol_env.stage != Stage::Release {
                v.vol_env.release();
                v.mod_env.stage = Stage::Release;
            }
        }
    }

    fn note_on(&mut self, c: usize, note: u8, velocity: u8) {
        self.select(c);
        let Some(p) = self.ch[c].preset else { return };
        self.lookups = self.lookups.wrapping_add(1);
        // Each zone starts its voice as the font finds it (no array of the note's zones in this frame: PLAN M8.26).
        let (font, voices, age, limit) = (&self.font, &mut self.voices, &mut self.age, self.voice_limit);
        let frames = font.frames();
        let start = |z: &Zone| {
            // An exclusive class silences the channel's other notes of the class (quickly: 5 ms).
            let class = z.gens[op::EXCLUSIVE_CLASS];
            if class != 0 {
                for v in voices
                    .iter_mut()
                    .filter(|v| v.active() && v.channel as usize == c && v.exclusive == class)
                {
                    v.vol_env.release = 0.005;
                    v.vol_env.release();
                }
            }
            let slot = Self::free_voice(voices, limit);
            *age = age.wrapping_add(1);
            voices[slot] = Self::start(z, c as u8, note, velocity, *age, frames);
        };
        match self.ch[c].refs {
            Refs::At(from, n, pg) => {
                let refs = self
                    .refs
                    .get(usize::from(from)..usize::from(from) + usize::from(n))
                    .unwrap_or(&[]);
                font.each_zone_from(pg, refs, note, velocity, start);
            }
            _ => font.each_zone_of(p, note, velocity, false, start),
        }
    }

    /// The voice a note-on of `note` on channel `c` starts, worked out now (thread mode, ahead of play) for
    /// [`Sf2Synth::start_ready`]: `None` unless the note sounds exactly one zone at every velocity (a drum kit's
    /// key; layers and velocity splits play through [`Sf2Synth::handle`]).
    pub fn ready(&mut self, c: usize, note: u8) -> Option<Ready> {
        let c = c & 15;
        let note = note & 127;
        self.select(c);
        let p = self.ch[c].preset?;
        let frames = self.font.frames();
        let mut found = [None; 2];
        for (slot, velocity) in found.iter_mut().zip([1u8, 127]) {
            let mut n = 0;
            let mut first = None;
            let each = |z: &Zone| {
                n += 1;
                if first.is_none() {
                    first = Some(*z);
                }
            };
            match self.ch[c].refs {
                Refs::At(from, k, pg) => {
                    let refs = self
                        .refs
                        .get(usize::from(from)..usize::from(from) + usize::from(k))
                        .unwrap_or(&[]);
                    self.font.each_zone_from(pg, refs, note, velocity, each);
                }
                _ => self.font.each_zone_of(p, note, velocity, false, each),
            }
            if n != 1 {
                return None;
            }
            *slot = first;
        }
        let [Some(low), Some(high)] = found else {
            return None;
        };
        if low.gens != high.gens
            || low.sample.start != high.sample.start
            || low.gens[op::VEL_RANGE] != super::FULL_RANGE
        {
            return None;
        }
        Some(Ready {
            voice: Self::start(&high, c as u8, note, 127, 0, frames),
            fixed_velocity: high.gens[op::VELOCITY] >= 0,
        })
    }

    /// A note-on at `velocity` of the voice [`Sf2Synth::ready`] worked out: the same voice a note-on through
    /// [`Sf2Synth::handle`] starts (exclusive classes, voice stealing, the velocity's gain), without looking in the
    /// font (on the board: a few hundred bytes read instead of a walk through the font and ~11 KB of cold code).
    /// Velocity 0 does nothing. Only for the font and channel settings it was made with.
    pub fn start_ready(&mut self, r: &Ready, velocity: u8) {
        if velocity == 0 {
            return;
        }
        let mut v = r.voice;
        let class = v.exclusive;
        if class != 0 {
            for o in self
                .voices
                .iter_mut()
                .filter(|o| o.active() && o.channel == v.channel && o.exclusive == class)
            {
                o.vol_env.release = 0.005;
                o.vol_env.release();
            }
        }
        if !r.fixed_velocity {
            let x = f32::from(velocity.min(127)) / 127.0;
            v.velocity_gain = x * x;
        }
        let slot = Self::free_voice(&self.voices, self.voice_limit);
        self.age = self.age.wrapping_add(1);
        v.age = self.age;
        if let Some(to) = self.voices.get_mut(slot) {
            *to = v;
        }
    }

    /// A voice to use of the first `limit`: a silent one, else the quietest releasing one, else the oldest.
    fn free_voice(voices: &[Voice; MAX_VOICES], limit: usize) -> usize {
        let pool = &voices[..limit.clamp(1, MAX_VOICES)];
        if let Some(i) = pool.iter().position(|v| !v.active()) {
            return i;
        }
        let releasing = pool
            .iter()
            .enumerate()
            .filter(|(_, v)| v.vol_env.stage == Stage::Release)
            .max_by(|a, b| a.1.vol_env.atten.total_cmp(&b.1.vol_env.atten));
        if let Some((i, _)) = releasing {
            return i;
        }
        pool.iter().enumerate().min_by_key(|(_, v)| v.age).map_or(0, |(i, _)| i)
    }

    /// A voice for zone `z`.
    fn start(z: &Zone, channel: u8, note: u8, velocity: u8, age: u32, frames: u32) -> Voice {
        let g = |i: usize| i32::from(z.gens[i]);
        let s = z.sample;
        let off = |fine: usize, coarse: usize| g(fine) + 32_768 * g(coarse);
        let clampf = |x: i64| x.clamp(0, i64::from(frames.saturating_sub(1))) as u32;
        let start = clampf(i64::from(s.start) + i64::from(off(op::START_OFFSET, op::START_COARSE)));
        let end = clampf(i64::from(s.end) + i64::from(off(op::END_OFFSET, op::END_COARSE))).max(start);
        let loop_start = clampf(i64::from(s.loop_start) + i64::from(off(op::LOOP_START_OFFSET, op::LOOP_START_COARSE)));
        let loop_end = clampf(i64::from(s.loop_end) + i64::from(off(op::LOOP_END_OFFSET, op::LOOP_END_COARSE)));
        let key = if g(op::KEYNUM) >= 0 {
            g(op::KEYNUM)
        } else {
            i32::from(note)
        };
        let velocity = if g(op::VELOCITY) >= 0 {
            g(op::VELOCITY)
        } else {
            i32::from(velocity)
        };
        let root = if g(op::ROOT_KEY) >= 0 {
            g(op::ROOT_KEY)
        } else if s.pitch <= 127 {
            i32::from(s.pitch)
        } else {
            60
        };
        let cents = ((key - root) * g(op::SCALE_TUNING)
            + g(op::COARSE_TUNE) * 100
            + g(op::FINE_TUNE)
            + i32::from(s.correction)) as f32;
        let v = (velocity.clamp(0, 127) as f32) / 127.0;
        let key_scale = |per_key: usize| (60 - key) * g(per_key);
        let mut loop_mode = (g(op::SAMPLE_MODES) & 3) as u8;
        if loop_mode == 2 || loop_end <= loop_start + 1 {
            loop_mode = 0;
        }
        let filter_fc = g(op::FILTER_FC) as f32;
        let filter_q = g(op::FILTER_Q).clamp(0, 960) as f32;
        Voice {
            channel,
            note,
            age,
            held: false,
            exclusive: z.gens[op::EXCLUSIVE_CLASS],
            end,
            loop_start,
            loop_end,
            loop_mode,
            pos: u64::from(start) << 32,
            step: 0,
            cents,
            rate_ratio: s.rate.max(1) as f32 / SAMPLE_RATE,
            attenuation: g(op::ATTENUATION).clamp(0, 1440) as f32,
            velocity_gain: v * v,
            pan: clamp(g(op::PAN) as f32 / 1000.0, -0.5, 0.5),
            vol_env: VolEnv {
                stage: Stage::Delay,
                t: 0.0,
                atten: 960.0,
                delay: seconds(g(op::VOL_ENV_DELAY)),
                attack: seconds(g(op::VOL_ENV_ATTACK)),
                hold: seconds(g(op::VOL_ENV_HOLD) + key_scale(op::KEY_TO_VOL_ENV_HOLD)),
                decay: seconds(g(op::VOL_ENV_DECAY) + key_scale(op::KEY_TO_VOL_ENV_DECAY)),
                sustain: g(op::VOL_ENV_SUSTAIN).clamp(0, 1440) as f32,
                release: seconds(g(op::VOL_ENV_RELEASE)),
            },
            mod_env: ModEnv {
                stage: Stage::Delay,
                t: 0.0,
                value: 0.0,
                delay: seconds(g(op::MOD_ENV_DELAY)),
                attack: seconds(g(op::MOD_ENV_ATTACK)),
                hold: seconds(g(op::MOD_ENV_HOLD) + key_scale(op::KEY_TO_MOD_ENV_HOLD)),
                decay: seconds(g(op::MOD_ENV_DECAY) + key_scale(op::KEY_TO_MOD_ENV_DECAY)),
                sustain: 1.0 - g(op::MOD_ENV_SUSTAIN).clamp(0, 1000) as f32 / 1000.0,
                release: seconds(g(op::MOD_ENV_RELEASE)),
            },
            vib: Lfo {
                delay: seconds(g(op::VIB_LFO_DELAY)),
                freq: hz(g(op::VIB_LFO_FREQ) as f32),
                ..Lfo::default()
            },
            mod_lfo: Lfo {
                delay: seconds(g(op::MOD_LFO_DELAY)),
                freq: hz(g(op::MOD_LFO_FREQ) as f32),
                ..Lfo::default()
            },
            vib_to_pitch: g(op::VIB_LFO_TO_PITCH) as f32,
            mod_lfo_to_pitch: g(op::MOD_LFO_TO_PITCH) as f32,
            mod_lfo_to_filter: g(op::MOD_LFO_TO_FILTER) as f32,
            mod_lfo_to_volume: g(op::MOD_LFO_TO_VOLUME) as f32,
            mod_env_to_pitch: g(op::MOD_ENV_TO_PITCH) as f32,
            mod_env_to_filter: g(op::MOD_ENV_TO_FILTER) as f32,
            filter_fc,
            filter_res: {
                let q = 0.707 * exp2(filter_q / 200.0 * core::f32::consts::LOG2_10);
                clamp(1.0 - 1.0 / (2.0 * q), 0.0, 0.98)
            },
            filter_on: filter_fc < 13_500.0
                || filter_q > 0.0
                || g(op::MOD_ENV_TO_FILTER) != 0
                || g(op::MOD_LFO_TO_FILTER) != 0,
            filter: Svf::new(),
            gain_l: 0.0,
            gain_r: 0.0,
            gain_l0: 0.0,
            gain_r0: 0.0,
        }
    }

    /// Renders a block (added to `left` and `right`): first every voice's parameters ([`Self::control`]), then
    /// every voice's samples (PLAN M8.12: on the board each pass's code then stays in the XIP cache across voices).
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let data = self.font.samples();
        let gain = self.gain;
        for v in self.voices.iter_mut().filter(|v| v.active()) {
            let ch = self.ch[usize::from(v.channel & 15)];
            v.step = Self::control(v, &ch, gain);
        }
        for v in self.voices.iter_mut().filter(|v| v.active()) {
            Self::samples(v, v.step, data, left, right);
        }
    }

    /// [`render`](Self::render), and the channels' reverb and chorus sends (CC 91 and 93, SPEC §13.15.1) added to
    /// `sends` (mono: reverb in `sends[0]`, chorus in `sends[1]`): Σ over channels of the channel's (left + right) / 2
    /// × its send / 127. Cheap: voices of a channel with both sends at 0 render straight into `left`/`right`; each
    /// other channel's voices render into one stereo block on the stack, added to the outputs once per block.
    pub fn render_fx(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK], sends: &mut [[f32; BLOCK]; 2]) {
        let data = self.font.samples();
        let gain = self.gain;
        // Channels with a voice and a send.
        let mut wet = 0u16;
        for v in self.voices.iter_mut().filter(|v| v.active()) {
            let c = usize::from(v.channel & 15);
            let ch = self.ch[c];
            v.step = Self::control(v, &ch, gain);
            if ch.reverb != 0 || ch.chorus != 0 {
                wet |= 1 << c;
            }
        }
        for v in self
            .voices
            .iter_mut()
            .filter(|v| v.active() && wet & (1 << (v.channel & 15)) == 0)
        {
            Self::samples(v, v.step, data, left, right);
        }
        while wet != 0 {
            let c = wet.trailing_zeros() as usize;
            wet &= wet - 1;
            let (mut cl, mut cr) = ([0.0_f32; BLOCK], [0.0_f32; BLOCK]);
            for v in self
                .voices
                .iter_mut()
                .filter(|v| v.active() && usize::from(v.channel & 15) == c)
            {
                Self::samples(v, v.step, data, &mut cl, &mut cr);
            }
            let ch = &self.ch[c];
            let (gr, gc) = (f32::from(ch.reverb) / 127.0 * 0.5, f32::from(ch.chorus) / 127.0 * 0.5);
            for i in 0..BLOCK {
                let (l, r) = (cl[i], cr[i]);
                left[i] += l;
                right[i] += r;
                sends[0][i] += (l + r) * gr;
                sends[1][i] += (l + r) * gc;
            }
        }
    }

    /// One voice's parameters for the next block: the envelopes, LFOs, pitch, gains and filter. The step through
    /// the sample (32.32 fixed point), or `None` if the voice has ended.
    #[inline(never)]
    fn control(v: &mut Voice, ch: &Channel, gain: f32) -> u64 {
        let env = v.vol_env.step();
        let menv = v.mod_env.step();
        let vib = v.vib.step();
        let mlfo = v.mod_lfo.step();
        // Pitch: the fixed part, bend, vibrato (the mod wheel adds up to 50 cents), the mod LFO and envelope.
        let bend = f32::from(ch.bend) / 8192.0 * ch.bend_range * 100.0;
        let wheel = f32::from(ch.modulation) / 127.0 * 50.0;
        let cents =
            v.cents + bend + vib * (v.vib_to_pitch + wheel) + mlfo * v.mod_lfo_to_pitch + menv * v.mod_env_to_pitch;
        // The step. Whole and fraction converted apart (both exact): f32 → u32 is one instruction, f32 → u64 a
        // library call.
        let ratio = exp2(cents / 1200.0) * v.rate_ratio;
        let whole = ratio as u32;
        let fraction = ((ratio - whole as f32) * 4_294_967_296.0) as u32;
        let step = (u64::from(whole) << 32) | u64::from(fraction);
        // Level: attenuation, the mod LFO's tremolo, velocity, volume and expression (square laws), the envelope.
        let cc = |x: u8| {
            let f = f32::from(x) / 127.0;
            f * f
        };
        let level = gain_cb(v.attenuation + mlfo * v.mod_lfo_to_volume)
            * v.velocity_gain
            * cc(ch.volume)
            * cc(ch.expression)
            * env
            * gain;
        let pan = clamp(v.pan + (f32::from(ch.pan) - 64.0) / 127.0, -0.5, 0.5);
        (v.gain_l0, v.gain_r0) = (v.gain_l, v.gain_r);
        (v.gain_l, v.gain_r) = (
            level * sin_cycles((0.5 - pan) * 0.25),
            level * sin_cycles((0.5 + pan) * 0.25),
        );
        if v.filter_on {
            let fc = v.filter_fc + menv * v.mod_env_to_filter + mlfo * v.mod_lfo_to_filter;
            v.filter.set(hz(fc), v.filter_res);
        }
        step
    }

    /// One voice's samples for a block, added to `left` and `right`.
    #[inline]
    fn samples(v: &mut Voice, step: u64, data: &[u8], left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        let (gl0, gr0, gl, gr) = (v.gain_l0, v.gain_r0, v.gain_l, v.gain_r);
        // The samples: gains ramped across the block (no clicks), linear interpolation, the loop. The voice may live
        // in slow memory (the board's PSRAM), so its moving parts are kept in locals and written back once.
        let (dl, dr) = ((gl - gl0) / BLOCK as f32, (gr - gr0) / BLOCK as f32);
        let (mut cl, mut cr) = (gl0, gr0);
        let looping = v.loop_mode == 1 || (v.loop_mode == 3 && v.vol_env.stage != Stage::Release);
        let (end, loop_start, loop_end, filter_on) = (v.end, v.loop_start, v.loop_end, v.filter_on);
        let mut pos = v.pos;
        let mut filter = v.filter;
        let frame = |a: u8, b: u8| f32::from(i16::from_le_bytes([a, b])) * (1.0 / 32_768.0);
        let fetch = |i: u32| {
            let at = 2 * i as usize;
            match data.get(at..at + 2) {
                Some(&[a, b]) => frame(a, b),
                _ => 0.0,
            }
        };
        // The usual block: every frame it reads (and the next) before the loop's end and the sample's, and in the
        // data. Then no checks per sample but the slice's.
        let first = pos >> 32;
        let last = pos.wrapping_add(step.wrapping_mul(BLOCK as u64 - 1)) >> 32;
        let limit = if looping { loop_end.min(end) } else { end };
        let span = (last + 1 < u64::from(limit))
            .then(|| data.get(2 * first as usize..2 * (last as usize + 2)))
            .flatten();
        if let Some(span) = span {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let at = 2 * ((pos >> 32) - first) as usize;
                let (a, b) = match span.get(at..at + 4) {
                    Some(&[a0, a1, b0, b1]) => (frame(a0, a1), frame(b0, b1)),
                    _ => (0.0, 0.0),
                };
                let frac = (pos as u32) as f32 * (1.0 / 4_294_967_296.0);
                let mut x = a + (b - a) * frac;
                if filter_on {
                    x = filter.process(x).low;
                }
                cl += dl;
                cr += dr;
                *l += x * cl;
                *r += x * cr;
                pos = pos.wrapping_add(step);
            }
            v.pos = pos;
            v.filter = filter;
            return;
        }
        let mut ended = false;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let mut idx = (pos >> 32) as u32;
            if looping && idx >= loop_end {
                idx = loop_start + (idx - loop_start) % (loop_end - loop_start).max(1);
                pos = (u64::from(idx) << 32) | (pos & 0xFFFF_FFFF);
            }
            if idx >= end {
                ended = true;
                break;
            }
            let next = if looping && idx + 1 >= loop_end {
                loop_start
            } else {
                idx + 1
            };
            // The fraction: u32 → f32 is one instruction (and the same value as from the u64).
            let frac = (pos as u32) as f32 * (1.0 / 4_294_967_296.0);
            let (a, b) = if next == idx + 1 {
                // Both frames in one read (next ≤ end, so no `min` needed).
                let at = 2 * idx as usize;
                match data.get(at..at + 4) {
                    Some(&[a0, a1, b0, b1]) => (frame(a0, a1), frame(b0, b1)),
                    _ => (fetch(idx), 0.0),
                }
            } else {
                (fetch(idx), fetch(next.min(end)))
            };
            let mut x = a + (b - a) * frac;
            if filter_on {
                x = filter.process(x).low;
            }
            cl += dl;
            cr += dr;
            *l += x * cl;
            *r += x * cr;
            pos = pos.wrapping_add(step);
        }
        v.pos = pos;
        v.filter = filter;
        if ended {
            v.vol_env.stage = Stage::Off;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Gens, TestFont, build, range, square};
    use super::*;

    fn synth_for(font: &[u8]) -> Sf2Synth<'_> {
        Sf2Synth::new(Font::parse(font).unwrap())
    }

    /// Renders `secs` after `events` (at their seconds), as (left, right).
    fn play(s: &mut Sf2Synth<'_>, events: &[(f32, u8, u8, u8)], secs: f32) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let blocks = (secs * SAMPLE_RATE) as usize / BLOCK;
        let mut next = 0;
        for b in 0..blocks {
            let t = (b * BLOCK) as f32 / SAMPLE_RATE;
            while next < events.len() && events[next].0 <= t {
                let (_, st, a, c) = events[next];
                s.handle(st, a, c);
                next += 1;
            }
            let (mut a, mut c) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.render(&mut a, &mut c);
            l.extend(a);
            r.extend(c);
        }
        (l, r)
    }

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        if ups.len() < 2 {
            return 0.0;
        }
        (ups.len() - 1) as f32 * SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// One instrument zone with `gens` (looped: mode 1), on preset 0 (program 0) and a drum kit (bank 128).
    fn font(gens: Vec<(u16, i16)>) -> Vec<u8> {
        let mut g = gens;
        if !g.iter().any(|(op, _)| *op == op::SAMPLE_MODES as u16) {
            g.push((op::SAMPLE_MODES as u16, 1));
        }
        build(&TestFont {
            samples: vec![square()],
            instruments: vec![(vec![], vec![(g, 0)])],
            presets: vec![
                ("P", 0, 0, vec![], vec![(vec![], 0)]),
                ("Kit", 0, 128, vec![], vec![(vec![], 0)]),
            ],
        })
    }

    // REQ: ENG-13
    #[test]
    fn an_empty_synth_is_silent_and_reset_starts_it_again_in_place() {
        // No font: notes find no preset and play nothing.
        let mut s = Sf2Synth::EMPTY;
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 127)], 0.1);
        assert_eq!(s.active(), 0);
        assert!(l.iter().all(|&v| v == 0.0));
        // Given a font in place, it plays like a new synth on that font.
        let f = font(vec![]);
        s.reset(Font::parse(&f).unwrap());
        let mut fresh = synth_for(&f);
        let ev = [(0.0, 0x90, 60, 100)];
        let (a, _) = play(&mut s, &ev, 0.2);
        let (b, _) = play(&mut fresh, &ev, 0.2);
        assert!(rms(&a) > 0.01);
        assert_eq!(a, b);
        // A reset silences what sounds and puts the channels back: the volume turned down here is 100 again.
        let mut down = synth_for(&f);
        play(&mut down, &[(0.0, 0xB0, 7, 20), (0.0, 0x90, 64, 100)], 0.1);
        assert_eq!(down.active(), 1);
        down.reset(Font::parse(&f).unwrap());
        assert_eq!(down.active(), 0);
        let (c, _) = play(&mut down, &ev, 0.2);
        assert_eq!(c, b);
    }

    // REQ: ENG-13
    #[test]
    fn a_note_plays_near_full_scale_at_the_default_gain() {
        // The square's peak is 16 000 / 32 768; at velocity 100, volume 100 and centre pan the curves leave
        // (100/127)⁴ · 0.707 of it. At the default gain a loud note comes out near full scale, as the engines' do.
        let f = font(vec![]);
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 100)], 0.2);
        let peak = l[4_800..].iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        let want = 16_000.0 / 32_768.0 * (100.0_f32 / 127.0).powi(4) * core::f32::consts::FRAC_1_SQRT_2 * 4.0;
        assert!((peak / want - 1.0).abs() < 0.02, "peak {peak}, want {want}");
        assert!(peak > 0.4, "peak {peak}");
    }

    // REQ: ENG-13
    #[test]
    fn notes_play_at_the_zones_pitch() {
        // The square is 320 Hz at its root key 60 (100 frames at 32 kHz).
        let cases: [(Gens, u8, f32); 6] = [
            (vec![], 60, 320.0),
            (vec![], 72, 640.0),
            (vec![(op::COARSE_TUNE as u16, -12)], 60, 160.0),
            (vec![(op::FINE_TUNE as u16, 50)], 60, 320.0 * 2f32.powf(50.0 / 1200.0)),
            (vec![(op::ROOT_KEY as u16, 48)], 60, 640.0),
            (vec![(op::SCALE_TUNING as u16, 0)], 84, 320.0),
        ];
        for (gens, key, want) in cases {
            let f = font(gens.clone());
            let mut s = synth_for(&f);
            let (l, _) = play(&mut s, &[(0.0, 0x90, key, 127)], 0.4);
            let got = freq(&l[4_800..]);
            assert!(
                (got / want - 1.0).abs() < 0.003,
                "{gens:?} key {key}: {got} Hz, want {want}"
            );
        }
        // Pitch bend: +8191 with the range set to 12 by RPN 0 is an octave up.
        let f = font(vec![]);
        let mut s = synth_for(&f);
        let ev = [
            (0.0, 0xB0, 101, 0),
            (0.0, 0xB0, 100, 0),
            (0.0, 0xB0, 6, 12),
            (0.0, 0xE0, 127, 127),
            (0.0, 0x90, 60, 127),
        ];
        let (l, _) = play(&mut s, &ev, 0.4);
        assert!(
            (freq(&l[4_800..]) / 640.0 - 1.0).abs() < 0.003,
            "bend {}",
            freq(&l[4_800..])
        );
        // The mod wheel swings the pitch (vibrato), keeping its mean.
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0xB0, 1, 127), (0.0, 0x90, 60, 127)], 1.2);
        let f40: Vec<f32> = l[4_800..].chunks(1_920).map(freq).collect();
        let (lo, hi) = f40.iter().fold((f32::MAX, 0f32), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(hi / lo > 1.02, "vibrato {lo}–{hi}");
        assert!((freq(&l[4_800..]) / 320.0 - 1.0).abs() < 0.01);
    }

    // REQ: ENG-13
    #[test]
    fn the_volume_envelope_and_loops_follow_the_zone() {
        // Attack 0.2 s (−2786 timecents), decay to −20 dB (200 cB) in 0.1 s per 96 dB, release 0.5 s per 96 dB.
        let f = font(vec![
            (op::VOL_ENV_ATTACK as u16, -2786),
            (op::VOL_ENV_DECAY as u16, -3986),
            (op::VOL_ENV_SUSTAIN as u16, 200),
            (op::VOL_ENV_RELEASE as u16, -1200),
        ]);
        // The full level: the same note with no envelope to speak of.
        let plain = font(vec![]);
        let mut s = synth_for(&plain);
        let (full, _) = play(&mut s, &[(0.0, 0x90, 60, 127)], 0.2);
        let full = rms(&full[4_800..]);
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 127), (0.6, 0x80, 60, 0)], 1.4);
        let at = |t: f32| rms(&l[(t * SAMPLE_RATE) as usize..((t + 0.01) * SAMPLE_RATE) as usize]);
        assert!(
            (at(0.1) / at(0.19) - 0.5).abs() < 0.08,
            "halfway up: {} {}",
            at(0.1),
            at(0.19)
        );
        let sus = at(0.5) / full;
        assert!((sus - 0.1).abs() < 0.01, "sustain at −20 dB: {sus}");
        // Released at 0.6 s: 76 dB to go at 96 dB a half second: silent by ~1.0 s.
        assert!(
            at(0.7) < at(0.55) * 0.5 && at(1.1) < 1e-6,
            "release {} {}",
            at(0.7),
            at(1.1)
        );
        // No loop (mode 0): the sample's 100 frames and then silence; mode 3 loops until released then plays out.
        let f = font(vec![(op::SAMPLE_MODES as u16, 0)]);
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 127)], 0.1);
        assert!(rms(&l[400..]) < 1e-6 && s.active() == 0, "one shot");
        let f = font(vec![(op::SAMPLE_MODES as u16, 3), (op::VOL_ENV_RELEASE as u16, 2400)]);
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 127), (0.2, 0x80, 60, 0)], 0.4);
        assert!(rms(&l[4_800..9_000]) > 0.05, "looping while held");
        assert!(rms(&l[11_000..]) < 1e-6 && s.active() == 0, "played out after release");
    }

    // REQ: ENG-13
    #[test]
    fn velocity_volume_pan_and_attenuation() {
        let f = font(vec![]);
        let level = |ev: &[(f32, u8, u8, u8)]| {
            let mut s = synth_for(&f);
            let (l, r) = play(&mut s, ev, 0.2);
            (rms(&l[4_800..]), rms(&r[4_800..]))
        };
        let (full, _) = level(&[(0.0, 0x90, 60, 127)]);
        let (half_v, _) = level(&[(0.0, 0x90, 60, 64)]);
        assert!(
            (half_v / full - (64.0f32 / 127.0).powi(2)).abs() < 0.01,
            "velocity: {}",
            half_v / full
        );
        let (cc7, _) = level(&[(0.0, 0xB0, 7, 64), (0.0, 0x90, 60, 127)]);
        assert!(
            (cc7 / full - (64.0f32 / 100.0).powi(2)).abs() < 0.01,
            "volume: {}",
            cc7 / full
        );
        let (l, r) = level(&[(0.0, 0xB0, 10, 0), (0.0, 0x90, 60, 127)]);
        assert!(r < l * 0.02, "hard left {l} {r}");
        let (l, r) = level(&[(0.0, 0x90, 60, 127)]);
        assert!((l / r - 1.0).abs() < 0.01, "centre");
        let f = font(vec![(op::ATTENUATION as u16, 200)]);
        let mut s = synth_for(&f);
        let (l, _) = play(&mut s, &[(0.0, 0x90, 60, 127)], 0.2);
        assert!((rms(&l[4_800..]) / full - 0.1).abs() < 0.005, "20 dB of attenuation");
    }

    // REQ: ENG-13
    #[test]
    fn sustain_exclusive_classes_drums_and_the_voice_limit() {
        // Sustain pedal: a note released while it is down keeps sounding until it comes up.
        let f = font(vec![(op::VOL_ENV_RELEASE as u16, -6000)]);
        let mut s = synth_for(&f);
        let ev = [
            (0.0, 0xB0, 64, 127),
            (0.0, 0x90, 60, 127),
            (0.1, 0x80, 60, 0),
            (0.3, 0xB0, 64, 0),
        ];
        let (l, _) = play(&mut s, &ev, 0.5);
        assert!(rms(&l[9_600..14_000]) > 0.05, "held by the pedal");
        assert!(rms(&l[16_000..]) < 1e-6, "released with it");
        // Exclusive class: a second note of the class cuts the first.
        let f = font(vec![(op::EXCLUSIVE_CLASS as u16, 1)]);
        let mut s = synth_for(&f);
        play(&mut s, &[(0.0, 0x90, 60, 127), (0.05, 0x90, 64, 127)], 0.1);
        assert_eq!(s.active(), 1, "the first is gone");
        // Channel 10 takes the drum kit (bank 128): a font with a different sample there.
        let d = build(&TestFont {
            samples: vec![square(), (vec![8_000; 200], 0, 0, 32_000, 60, 0)],
            instruments: vec![
                (vec![], vec![(vec![(54, 1)], 0)]),
                (vec![], vec![(vec![(43, range(35, 81))], 1)]),
            ],
            presets: vec![
                ("P", 0, 0, vec![], vec![(vec![], 0)]),
                ("Kit", 0, 128, vec![], vec![(vec![], 1)]),
            ],
        });
        let mut s = synth_for(&d);
        let (l, _) = play(&mut s, &[(0.0, 0x99, 36, 127)], 0.05);
        assert!(
            l[100..300].iter().all(|&v| v > 0.0),
            "the kit's (constant, positive) sample"
        );
        // The pool: with a limit of 4, a fifth note takes the oldest voice.
        let f = font(vec![]);
        let mut s = synth_for(&f);
        s.voice_limit = 4;
        let notes: Vec<(f32, u8, u8, u8)> = (0..5).map(|i| (i as f32 * 0.01, 0x90, 60 + i as u8, 100)).collect();
        let (l, _) = play(&mut s, &notes, 0.2);
        assert_eq!(s.active(), 4);
        assert!(l.iter().all(|v| v.is_finite()));
    }

    // REQ: ENG-13
    #[test]
    fn zone_lists_are_kept_per_channel_reused_and_a_preset_too_big_walks_the_font() {
        // Preset 0: two zones split at key 64, an octave apart. Preset 1: as many zones as the pool holds and more
        // (one per key and velocity group).
        let big: Vec<(Gens, u16)> = (0..ZONE_POOL + 100)
            .map(|i| {
                let (k, v) = ((i % 128) as u8, ((i / 128) * 8) as u8);
                (
                    vec![(43, range(k, k)), (44, range(v, v + 7)), (op::SAMPLE_MODES as u16, 1)],
                    0,
                )
            })
            .collect();
        let f = build(&TestFont {
            samples: vec![square()],
            instruments: vec![
                (
                    vec![(op::SAMPLE_MODES as u16, 1)],
                    vec![
                        (vec![(43, range(0, 63))], 0),
                        (vec![(43, range(64, 127)), (op::COARSE_TUNE as u16, 12)], 0),
                    ],
                ),
                (vec![], big),
            ],
            presets: vec![
                ("P", 0, 0, vec![], vec![(vec![], 0)]),
                ("Big", 1, 0, vec![], vec![(vec![], 1)]),
                ("P2", 2, 0, vec![], vec![(vec![], 0)]),
            ],
        });
        let mut s = synth_for(&f);
        // Many program changes (between programs 0 and 2), each followed by a note: the lists of the presets left
        // fill the pool, which is then compacted (more than once).
        let mut compacted = 0;
        for i in 0..3 * ZONE_POOL / 2 {
            let c = (i % 3) as u8;
            let used = s.refs_used;
            s.handle(0xC0 | c, if (i / 3) % 2 == 0 { 2 } else { 0 }, 0);
            s.handle(0x90 | c, 60, 100);
            s.handle(0x80 | c, 60, 0);
            assert!(s.refs_used <= ZONE_POOL);
            if s.refs_used < used {
                compacted += 1;
            }
        }
        assert!(compacted >= 2, "{compacted}");
        assert!(matches!(s.ch[0].refs, Refs::At(_, 2, _)));
        // The same program again keeps its list (nothing looked up or added).
        let (before, used) = (s.ch[0].refs, s.refs_used);
        s.handle(0xC0, 0, 0);
        s.handle(0x90, 60, 100);
        assert_eq!((s.ch[0].refs, s.refs_used), (before, used));
        for c in 0..3 {
            s.handle(0xB0 | c, 120, 0);
        }
        s.handle(0xC1, 1, 0);
        s.handle(0x91, 70, 20);
        assert_eq!(s.ch[1].refs, Refs::Walk, "too big for the pool");
        assert_eq!(s.active(), 1, "one zone plays (key 70, velocities 16–23)");
        for c in 0..3 {
            s.handle(0xB0 | c, 120, 0);
        }
        // Then it plays as a synth that only ever had these programs.
        let mut fresh = synth_for(&f);
        fresh.handle(0xC1, 1, 0);
        let ev = [
            (0.0, 0x90, 50, 100),
            (0.0, 0x90, 70, 100),
            (0.0, 0x92, 76, 90),
            (0.0, 0x91, 70, 20),
        ];
        let (a, _) = play(&mut s, &ev, 0.2);
        let (b, _) = play(&mut fresh, &ev, 0.2);
        assert_eq!(s.active(), 4);
        assert!(rms(&a) > 0.01);
        assert_eq!(a, b);
        // The pitch follows the zone: key 76 (the upper zone, +12 coarse) three octaves over key 52 (the lower).
        let mut one = synth_for(&f);
        let (x, _) = play(&mut one, &[(0.0, 0x92, 76, 100)], 0.3);
        let (y, _) = play(&mut synth_for(&f), &[(0.0, 0x92, 52, 100)], 0.3);
        assert!((freq(&x) / freq(&y) - 8.0).abs() < 0.1, "{} {}", freq(&x), freq(&y));
    }

    /// Renders `secs` after `events` (all at 0 s) with `render_fx`: (left, right, reverb send, chorus send).
    fn play_fx(s: &mut Sf2Synth<'_>, events: &[(u8, u8, u8)], secs: f32) -> [Vec<f32>; 4] {
        for &(st, a, c) in events {
            s.handle(st, a, c);
        }
        let mut out: [Vec<f32>; 4] = Default::default();
        for _ in 0..(secs * SAMPLE_RATE) as usize / BLOCK {
            let (mut a, mut c) = ([0.0; BLOCK], [0.0; BLOCK]);
            let mut sends = [[0.0; BLOCK]; 2];
            s.render_fx(&mut a, &mut c, &mut sends);
            out[0].extend(a);
            out[1].extend(c);
            out[2].extend(sends[0]);
            out[3].extend(sends[1]);
        }
        out
    }

    // REQ: GEN-14, ENG-13
    #[test]
    fn per_channel_reverb_and_chorus_sends_follow_cc_91_and_93() {
        let f = font(vec![]);
        // The dry output is render's, whatever the sends.
        let notes = [(0x90, 60, 100), (0x91, 67, 90), (0x99, 36, 110)];
        let (dl, dr) = play(
            &mut synth_for(&f),
            &[(0.0, 0x90, 60, 100), (0.0, 0x91, 67, 90), (0.0, 0x99, 36, 110)],
            0.2,
        );
        let [l, r, _, _] = play_fx(&mut synth_for(&f), &notes, 0.2);
        let diff = dl
            .iter()
            .zip(&l)
            .chain(dr.iter().zip(&r))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(diff < 1e-6, "dry output differs by {diff}");
        // Defaults: about the old fixed sends (0.3 reverb, 0.1 chorus) of the channel's mono signal.
        let [l, r, rev, cho] = play_fx(&mut synth_for(&f), &[(0x90, 60, 100)], 0.2);
        let mono: Vec<f32> = l.iter().zip(&r).map(|(a, b)| (a + b) / 2.0).collect();
        assert!(rms(&mono) > 0.01);
        assert!((rms(&rev) / rms(&mono) - 38.0 / 127.0).abs() < 1e-3, "default reverb");
        assert!((rms(&cho) / rms(&mono) - 13.0 / 127.0).abs() < 1e-3, "default chorus");
        // A dry channel sends nothing.
        let [_, _, rev, cho] = play_fx(
            &mut synth_for(&f),
            &[(0xB0, 91, 0), (0xB0, 93, 0), (0x90, 60, 100)],
            0.2,
        );
        assert!(rev.iter().chain(&cho).all(|&x| x == 0.0), "a dry channel");
        // Full reverb, no chorus: the reverb send is the channel's mono signal.
        let [l, r, rev, cho] = play_fx(
            &mut synth_for(&f),
            &[(0xB0, 91, 127), (0xB0, 93, 0), (0x90, 60, 100)],
            0.2,
        );
        let err = l
            .iter()
            .zip(&r)
            .zip(&rev)
            .map(|((a, b), s)| ((a + b) / 2.0 - s).abs())
            .fold(0.0, f32::max);
        assert!(err < 1e-6 && cho.iter().all(|&x| x == 0.0), "full reverb: {err}");
        // Two channels, different sends: each send is the weighted sum of the channels' mono signals.
        let solo = |ch: u8, key: u8| {
            let [l, r, _, _] = play_fx(
                &mut synth_for(&f),
                &[(0xB0 | ch, 91, 0), (0xB0 | ch, 93, 0), (0x90 | ch, key, 100)],
                0.2,
            );
            l.iter().zip(&r).map(|(a, b)| (a + b) / 2.0).collect::<Vec<f32>>()
        };
        let (a, b) = (solo(0, 60), solo(1, 64));
        let both = [
            (0xB0, 91, 100),
            (0xB0, 93, 20),
            (0xB1, 91, 10),
            (0xB1, 93, 127),
            (0x90, 60, 100),
            (0x91, 64, 100),
        ];
        let [_, _, rev, cho] = play_fx(&mut synth_for(&f), &both, 0.2);
        let k = |v: f32| v / 127.0;
        for i in (0..rev.len()).step_by(97) {
            assert!(
                (rev[i] - (a[i] * k(100.0) + b[i] * k(10.0))).abs() < 1e-5,
                "reverb at {i}"
            );
            assert!(
                (cho[i] - (a[i] * k(20.0) + b[i] * k(127.0))).abs() < 1e-5,
                "chorus at {i}"
            );
        }
        // Reset all controllers keeps the sends.
        let [_, _, rev, _] = play_fx(
            &mut synth_for(&f),
            &[(0xB0, 91, 0), (0xB0, 93, 0), (0xB0, 121, 0), (0x90, 60, 100)],
            0.2,
        );
        assert!(rev.iter().all(|&x| x == 0.0), "CC 121 keeps the sends");
    }
}

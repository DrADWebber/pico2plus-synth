// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One voice: envelopes, LFOs and the matrix around an engine, then amp and constant-power pan (SPEC §5.1).

use crate::dsp::fastmath::{cos_cycles, exp2, sin_cycles};
use crate::dsp::rng::Rng;
use crate::dsp::wavetable::WavetablePool;
use crate::engine::{EngineVoice, VoiceCtx};
use crate::modulation::env::Env;
use crate::modulation::lfo::{Lfo, LfoShape};
use crate::modulation::matrix::{Dest, Matrix, ModSources, ModValues, Src, key_source};
use crate::params::{ParamId, ids};
use crate::patch::Patch;
use crate::{BLOCK, SAMPLE_RATE};

/// Length of the steal / all-sound-off fade: 2 ms (REQ VOI-5, AUD-7).
const STEAL_SAMPLES: u32 = (0.002 * SAMPLE_RATE) as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceState {
    Idle,
    Playing,
    Released,
    Stealing,
}

/// A note waiting for a stolen voice to finish fading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingNote {
    pub part: u8,
    pub note: u8,
    pub velocity: u8,
    pub age: u32,
}

/// Per-part MIDI controller values, as mod sources. 0..1 except `pitch_bend` and `pan` (−1..1).
#[derive(Clone, Copy, Debug)]
pub struct MidiState {
    pub mod_wheel: f32,
    pub pitch_bend: f32,
    pub aftertouch: f32,
    pub expression: f32,
    pub cc1: f32,
    pub cc2: f32,
    /// The part's pan, added to the patch pan.
    pub pan: f32,
}

impl Default for MidiState {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiState {
    /// All 0 except expression = 1. (A derived `Default` would give expression 0, so `default()` calls this.)
    pub const fn new() -> Self {
        MidiState {
            mod_wheel: 0.0,
            pitch_bend: 0.0,
            aftertouch: 0.0,
            expression: 1.0,
            cc1: 0.0,
            cc2: 0.0,
            pan: 0.0,
        }
    }
}

/// `max`/`min` rather than `f32::clamp`: NaN becomes `lo` instead of passing through.
fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

/// Constant-power pan gains (left, right) for pan −1..1.
fn pan_gains(pan: f32) -> (f32, f32) {
    let theta = (clamp(pan, -1.0, 1.0) + 1.0) * core::f32::consts::FRAC_PI_4;
    // theta in radians → cycles for the fast polynomial sine (libm's sinf/cosf compute in double precision).
    let cycles = theta / core::f32::consts::TAU;
    (cos_cycles(cycles), sin_cycles(cycles))
}

#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub part: u8,
    pub note: u8,
    pub velocity: f32,
    pub age: u32,
    seed: u32,
    state: VoiceState,
    amp_env: Env,
    env2: Env,
    env3: Env,
    lfo1: Lfo,
    lfo2: Lfo,
    matrix: Matrix,
    sources: ModSources,
    mods: ModValues,
    engine: EngineVoice,
    rng: Rng,
    random: f32,
    /// Output gains (left, right) at the end of the last block and for this block; interpolated per sample.
    gain_from: (f32, f32),
    gain_to: (f32, f32),
    /// Samples of steal fade left (counting down from STEAL_SAMPLES), and what was playing when it started.
    fade_left: u32,
    pending: Option<PendingNote>,
    /// True from a note-on on an idle voice until its first `control`: the gains then start at their target.
    fresh: bool,
    /// The note the engine plays now (fractional, after transpose/tune); glides towards `ctx.note`.
    pitch_now: f32,
    /// False until the voice has played a note (nothing to glide from).
    has_pitch: bool,
    /// Set by a note-on that should glide; the rate is worked out at the next `control`, which knows the target.
    glide_pending: bool,
    /// Semitones per block while gliding (0 = not gliding).
    glide_step: f32,
    out: [f32; BLOCK],
    /// Start offset (SPEC §13.5.4): the voice's output is delayed by this many samples for its whole life, so a
    /// note that starts inside a block starts at its sample. `carry` holds the samples that spill into the next block.
    offset: u8,
    carry: [f32; BLOCK],
}

impl Voice {
    pub const fn new(seed: u32) -> Self {
        Voice {
            part: 0,
            note: 0,
            velocity: 0.0,
            age: 0,
            seed,
            state: VoiceState::Idle,
            amp_env: Env::new(),
            env2: Env::new(),
            env3: Env::new(),
            lfo1: Lfo::new(seed ^ 0x1111_1111),
            lfo2: Lfo::new(seed ^ 0x2222_2222),
            matrix: Matrix::new(),
            sources: ModSources::new(),
            mods: ModValues::new(),
            engine: EngineVoice::new(seed ^ 0x3333_3333),
            rng: Rng::new(seed),
            random: 0.0,
            gain_from: (0.0, 0.0),
            gain_to: (0.0, 0.0),
            fade_left: 0,
            pending: None,
            fresh: false,
            pitch_now: 0.0,
            has_pitch: false,
            glide_pending: false,
            glide_step: 0.0,
            out: [0.0; BLOCK],
            offset: 0,
            carry: [0.0; BLOCK],
        }
    }

    pub fn state(&self) -> VoiceState {
        self.state
    }

    pub fn is_free(&self) -> bool {
        self.state == VoiceState::Idle
    }

    /// The amp envelope's value (for "quietest voice" stealing).
    pub fn level(&self) -> f32 {
        if self.state == VoiceState::Idle {
            0.0
        } else {
            self.amp_env.value()
        }
    }

    pub fn note_on(&mut self, p: &Patch, part: u8, note: u8, velocity: u8, age: u32, legato: bool) {
        // Legato (no envelope restart) only makes sense while the previous note is still held.
        let legato = legato && self.state == VoiceState::Playing;
        // Glide (SPEC §5.1, REQ VOI-6): "always" glides from the voice's last note; "legato" only between
        // overlapping notes.
        let glide = match p.get(ids::GLIDE_MODE) as u8 {
            1 => self.has_pitch,
            2 => legato,
            _ => false,
        };
        self.glide_pending = glide;
        if !glide {
            self.glide_step = 0.0;
            self.has_pitch = false; // the next control jumps straight to the new note
        }
        if self.state == VoiceState::Idle {
            self.mods = ModValues::new();
            self.fresh = true;
        }
        self.part = part;
        self.note = note.min(127);
        self.velocity = f32::from(velocity.min(127)) / 127.0;
        self.age = age;
        self.patch_changed(p);
        if !legato {
            for (env, sens) in [
                (&mut self.amp_env, ids::ENV1_VELOCITY),
                (&mut self.env2, ids::ENV2_VELOCITY),
                (&mut self.env3, ids::ENV3_VELOCITY),
            ] {
                let s = p.get(sens);
                env.gate_on(1.0 - s + s * self.velocity);
            }
            self.lfo1.note_on();
            self.lfo2.note_on();
            self.random = self.rng.next_bipolar();
        }
        self.engine.note_on(p, self.note, self.velocity, legato, self.seed);
        self.fade_left = 0;
        self.state = VoiceState::Playing;
    }

    /// Re-read the envelope, LFO and matrix settings (at note-on, and when the synth changes a patch value).
    /// Whether [`patch_changed`](Self::patch_changed) reads parameter `id`: the envelopes' and LFOs' settings
    /// (100–199) and the matrix slots (200–299). Every other patch parameter is read by the voice each block (the
    /// engines' and filter's `control`), so a change to it (a generator's filter sweep: one per step) needn't
    /// refresh the voices, whose envelope curves cost a few `expf`s each (~12,000 cycles a voice on the board).
    pub fn reads_at_patch_change(id: ParamId) -> bool {
        (100..300).contains(&id.0)
    }

    pub fn patch_changed(&mut self, p: &Patch) {
        let env_ids = [
            (ids::ENV1_ATTACK, ids::ENV1_DECAY, ids::ENV1_SUSTAIN, ids::ENV1_RELEASE),
            (ids::ENV2_ATTACK, ids::ENV2_DECAY, ids::ENV2_SUSTAIN, ids::ENV2_RELEASE),
            (ids::ENV3_ATTACK, ids::ENV3_DECAY, ids::ENV3_SUSTAIN, ids::ENV3_RELEASE),
        ];
        for (env, (a, d, s, r)) in [&mut self.amp_env, &mut self.env2, &mut self.env3]
            .into_iter()
            .zip(env_ids)
        {
            env.set_attack(p.get(a));
            env.set_decay(p.get(d));
            env.set_sustain(p.get(s));
            env.set_release(p.get(r));
        }
        let lfo_ids = [
            (ids::LFO1_SHAPE, ids::LFO1_DELAY, ids::LFO1_FADE, ids::LFO1_RETRIGGER),
            (ids::LFO2_SHAPE, ids::LFO2_DELAY, ids::LFO2_FADE, ids::LFO2_RETRIGGER),
        ];
        for (lfo, (shape, delay, fade, retrigger)) in [&mut self.lfo1, &mut self.lfo2].into_iter().zip(lfo_ids) {
            if let Some(s) = LfoShape::from_index(p.get(shape) as u8) {
                lfo.set_shape(s);
            }
            lfo.set_delay(p.get(delay));
            lfo.set_fade(p.get(fade));
            lfo.set_retrigger(p.get(retrigger) >= 0.5);
        }
        self.matrix = Matrix::from_patch(p);
    }

    /// A note-on `frame` samples into the block: delay this voice by that much (SPEC §13.5.4). Only for a voice
    /// that has just started from silence; a voice that was already sounding keeps its offset.
    pub fn set_start_offset(&mut self, frame: u8, was_idle: bool) {
        if was_idle {
            self.offset = frame.min(BLOCK as u8 - 1);
            self.carry = [0.0; BLOCK];
        }
    }

    pub fn note_off(&mut self) {
        // A drum hit plays out (one-shot); it ends when the engine is done.
        if self.state == VoiceState::Playing && !self.engine.one_shot() {
            self.amp_env.gate_off();
            self.env2.gate_off();
            self.env3.gate_off();
            self.engine.note_off();
            self.state = VoiceState::Released;
        }
    }

    /// Fade out over 2 ms, then become Idle keeping `pending` (None = all sound off).
    pub fn steal(&mut self, pending: Option<PendingNote>) {
        self.pending = pending;
        if self.state == VoiceState::Idle {
            return;
        }
        if self.state != VoiceState::Stealing {
            self.fade_left = STEAL_SAMPLES;
        }
        self.state = VoiceState::Stealing;
    }

    /// The note left by `steal`, once.
    pub fn take_pending(&mut self) -> Option<PendingNote> {
        self.pending.take()
    }

    /// The note waiting for this voice's steal fade to end, without taking it.
    pub fn pending(&self) -> Option<PendingNote> {
        self.pending
    }

    /// Once per block, before `render`.
    pub fn control(&mut self, p: &Patch, ctx: &VoiceCtx, midi: &MidiState, pool: &WavetablePool) {
        if self.state == VoiceState::Idle {
            return;
        }
        // LFO rates use last block's rate offsets (the matrix runs after the LFOs).
        let rate = |id: ParamId, d: Dest| p.get(id) * exp2(self.mods.get(d));
        self.lfo1.set_rate(rate(ids::LFO1_RATE, Dest::Lfo1Rate));
        self.lfo2.set_rate(rate(ids::LFO2_RATE, Dest::Lfo2Rate));

        // Pitch: glide from the last note towards ctx.note in `glide.time` seconds, whatever the interval.
        let target = ctx.note;
        if self.glide_pending {
            let blocks = (p.get(ids::GLIDE_TIME) * SAMPLE_RATE / BLOCK as f32).max(1.0);
            self.glide_step = (target - self.pitch_now).abs() / blocks;
            self.glide_pending = false;
        }
        if !self.has_pitch || self.glide_step <= 0.0 {
            self.pitch_now = target;
        } else {
            let d = target - self.pitch_now;
            if d.abs() <= self.glide_step {
                self.pitch_now = target;
                self.glide_step = 0.0;
            } else {
                self.pitch_now += self.glide_step * d.signum();
            }
        }
        self.has_pitch = true;
        let ctx = &VoiceCtx {
            note: self.pitch_now,
            a4_hz: ctx.a4_hz,
        };

        let s = &mut self.sources;
        s.set(Src::Env1, self.amp_env.value());
        s.set(Src::Env2, self.env2.advance_block());
        s.set(Src::Env3, self.env3.advance_block());
        s.set(Src::Lfo1, self.lfo1.advance_block());
        s.set(Src::Lfo2, self.lfo2.advance_block());
        s.set(Src::Velocity, self.velocity);
        s.set(Src::Key, key_source(self.note));
        s.set(Src::ModWheel, midi.mod_wheel);
        s.set(Src::PitchBend, midi.pitch_bend);
        s.set(Src::Aftertouch, midi.aftertouch);
        s.set(Src::Expression, midi.expression);
        s.set(Src::Cc1, midi.cc1);
        s.set(Src::Cc2, midi.cc2);
        s.set(Src::Random, self.random);
        self.matrix.compute(&self.sources, p, &mut self.mods);
        self.engine.control(p, &self.mods, ctx, pool);
        let target = self.target_gains(p, midi.pan);
        // A new note starts at its own gains; after that they glide from block to block (no zipper, AUD-7).
        self.gain_from = if self.fresh { target } else { self.gain_to };
        self.gain_to = target;
        self.fresh = false;
    }

    fn target_gains(&self, p: &Patch, part_pan: f32) -> (f32, f32) {
        let gain = clamp(p.get(ids::AMP_LEVEL) + self.mods.get(Dest::Amp), 0.0, 1.0);
        let (l, r) = pan_gains(p.get(ids::AMP_PAN) + part_pan + self.mods.get(Dest::Pan) + self.engine.pan());
        (gain * l, gain * r)
    }

    /// Adds this block of the voice into `left` and `right`.
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK], pool: &WavetablePool) {
        if self.state == VoiceState::Idle {
            return;
        }
        self.engine.render(&mut self.out, pool);
        let (l0, r0) = self.gain_from;
        let (dl, dr) = (
            (self.gain_to.0 - l0) / BLOCK as f32,
            (self.gain_to.1 - r0) / BLOCK as f32,
        );
        // The amp envelope for the whole block first (its stage logic stays out of the mixing loop), then the
        // steal fade if stealing, then one plain loop for the pan/gain glide.
        let mut amp = [0.0_f32; BLOCK];
        if self.engine.one_shot() {
            // The engine shapes its own hit.
            amp.fill(1.0);
        } else {
            self.amp_env.next_block(&mut amp);
        }
        if self.state == VoiceState::Stealing {
            for a in amp.iter_mut() {
                *a *= self.fade_left as f32 / STEAL_SAMPLES as f32;
                self.fade_left = self.fade_left.saturating_sub(1);
            }
        }
        let mut y = [0.0_f32; BLOCK];
        for ((y, x), a) in y.iter_mut().zip(self.out.iter()).zip(amp.iter()) {
            *y = x * a;
        }
        if self.offset > 0 {
            // Late by `offset`: the tail of the last block first, then this block's start; keep this block's end.
            let d = usize::from(self.offset);
            let mut z = [0.0_f32; BLOCK];
            z[..d].copy_from_slice(&self.carry[BLOCK - d..]);
            z[d..].copy_from_slice(&y[..BLOCK - d]);
            self.carry = y;
            y = z;
        }
        for (i, ((y, l), r)) in y.iter().zip(left.iter_mut()).zip(right.iter_mut()).enumerate() {
            let t = (i + 1) as f32;
            *l += y * (l0 + dl * t);
            *r += y * (r0 + dr * t);
        }
        let finished = match self.state {
            VoiceState::Stealing => self.fade_left == 0,
            _ if self.engine.one_shot() => self.engine.done(),
            VoiceState::Released => self.amp_env.is_idle(),
            _ => false,
        };
        if finished {
            self.state = VoiceState::Idle;
            self.offset = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::pitch::{cents_between, note_to_hz};
    use crate::params::patch_param_defs;
    use crate::testkit::{left, max_step, mono, pitch_hz, right, rms};

    /// An empty wavetable pool for voice tests (the subtractive engine doesn't use it).
    fn pool() -> &'static WavetablePool {
        static POOL: WavetablePool = WavetablePool::new();
        &POOL
    }

    fn ctx(note: f32) -> VoiceCtx {
        VoiceCtx { note, a4_hz: 440.0 }
    }

    /// Runs `voice` for `seconds` (control + render per block) and returns the stereo output.
    fn play(v: &mut Voice, p: &Patch, c: &VoiceCtx, midi: &MidiState, seconds: f32) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for _ in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            v.control(p, c, midi, pool());
            v.render(&mut l, &mut r, pool());
            out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        }
        out
    }

    fn started(p: &Patch, note: u8, velocity: u8) -> Voice {
        let mut v = Voice::new(1);
        v.note_on(p, 0, note, velocity, 1, false);
        v
    }

    /// Pitch of the second half of a 1 s note.
    fn pitch_of(p: &Patch, c: &VoiceCtx, midi: &MidiState) -> f32 {
        let mut v = started(p, c.note as u8, 100);
        let s = mono(&play(&mut v, p, c, midi, 1.0));
        pitch_hz(&s[s.len() / 2..]).unwrap()
    }

    // REQ: ENG-9
    #[test]
    fn voice_pitch_is_exact() {
        let p = Patch::new();
        for note in [24u8, 60, 69, 96] {
            let got = pitch_of(&p, &ctx(f32::from(note)), &MidiState::new());
            let want = note_to_hz(f32::from(note), 440.0);
            assert!(
                cents_between(want, got).abs() < 1.0,
                "note {note}: {got} Hz, want {want}"
            );
        }
        let c = VoiceCtx {
            note: 69.0,
            a4_hz: 432.0,
        };
        assert!(cents_between(432.0, pitch_of(&p, &c, &MidiState::new())).abs() < 1.0);
    }

    // REQ: ENG-9
    #[test]
    fn transpose_and_tune_in_ctx() {
        let p = Patch::new();
        let midi = MidiState::new();
        // The synth puts transpose and tune into ctx.note; the voice's own note stays 69.
        let up = |note: f32| {
            let mut v = started(&p, 69, 100);
            let s = mono(&play(&mut v, &p, &ctx(note), &midi, 1.0));
            pitch_hz(&s[s.len() / 2..]).unwrap()
        };
        assert!(cents_between(880.0, up(81.0)).abs() < 1.0);
        assert!(cents_between(452.893, up(69.5)).abs() < 1.0);
    }

    // REQ: MOD-1
    #[test]
    fn velocity_scales_level() {
        let mut p = Patch::new();
        p.set(ids::ENV1_VELOCITY, 1.0);
        let level = |vel: u8| {
            let mut v = started(&p, 69, vel);
            let s = mono(&play(&mut v, &p, &ctx(69.0), &MidiState::new(), 1.0));
            rms(&s[s.len() / 2..])
        };
        let ratio = level(64) / level(127);
        assert!((ratio - 64.0 / 127.0).abs() < 0.02, "ratio {ratio}");
    }

    // REQ: MOD-1
    #[test]
    fn release_reaches_idle() {
        let mut p = Patch::new();
        p.set(ids::ENV1_RELEASE, 0.1);
        let mut v = started(&p, 69, 100);
        play(&mut v, &p, &ctx(69.0), &MidiState::new(), 0.3);
        v.note_off();
        assert_eq!(v.state(), VoiceState::Released);
        play(&mut v, &p, &ctx(69.0), &MidiState::new(), 0.2);
        assert_eq!(v.state(), VoiceState::Idle);
        assert!(v.is_free());
        let after = play(&mut v, &p, &ctx(69.0), &MidiState::new(), 0.1);
        assert!(after.iter().all(|&(l, r)| l == 0.0 && r == 0.0));
    }

    // REQ: VOI-3
    #[test]
    fn constant_power_pan() {
        let power = |pan: f32| {
            let mut p = Patch::new();
            p.set(ids::AMP_PAN, pan);
            let mut v = started(&p, 69, 100);
            let s = play(&mut v, &p, &ctx(69.0), &MidiState::new(), 0.5);
            let s = &s[s.len() / 2..];
            (rms(&left(s)), rms(&right(s)))
        };
        let (l, r) = power(-1.0);
        assert!(r < 1e-4 && l > 0.1, "hard left: {l} {r}");
        let (l0, r0) = power(0.0);
        assert!((l0 - r0).abs() < 1e-4, "centre: {l0} {r0}");
        assert!(
            (l0 - core::f32::consts::FRAC_1_SQRT_2 * l).abs() < 0.01 * l,
            "centre is −3 dB"
        );
        let total = l0 * l0 + r0 * r0;
        for pan in [-1.0_f32, -0.5, 0.5, 1.0] {
            let (l, r) = power(pan);
            assert!(((l * l + r * r) / total - 1.0).abs() < 0.01, "pan {pan}");
        }
    }

    // REQ: MOD-4
    #[test]
    fn pitch_bend_through_matrix() {
        let midi = MidiState {
            pitch_bend: 1.0,
            ..MidiState::new()
        };
        let got = pitch_of(&Patch::new(), &ctx(69.0), &midi);
        assert!(cents_between(note_to_hz(71.0, 440.0), got).abs() < 1.0, "{got}");
    }

    // REQ: MOD-4
    #[test]
    fn mod_wheel_vibrato_moves_pitch() {
        let mut p = Patch::new();
        p.set(ids::LFO1_PITCH_DEPTH, 1.0);
        p.set(ids::LFO1_RATE, 5.0);
        let window_pitches = |wheel: f32| {
            let midi = MidiState {
                mod_wheel: wheel,
                ..MidiState::new()
            };
            let mut v = started(&p, 69, 100);
            let s = mono(&play(&mut v, &p, &ctx(69.0), &midi, 1.0));
            // 20 ms windows (960 samples).
            s.as_chunks::<960>()
                .0
                .iter()
                .skip(2)
                .filter_map(|w| pitch_hz(w))
                .collect::<Vec<f32>>()
        };
        let cents: Vec<f32> = window_pitches(1.0).iter().map(|&f| cents_between(440.0, f)).collect();
        let (hi, lo) = cents
            .iter()
            .fold((f32::MIN, f32::MAX), |(h, l), &c| (h.max(c), l.min(c)));
        assert!(hi >= 80.0 && lo <= -80.0, "vibrato range {lo}..{hi} cents");
        assert!(window_pitches(0.0).iter().all(|&f| cents_between(440.0, f).abs() < 1.0));
    }

    // REQ: AUD-7, VOI-5
    #[test]
    fn steal_fade_is_click_free() {
        let mut p = Patch::new();
        p.set(ids::AMP_LEVEL, 1.0);
        let c = ctx(83.2131); // ≈ 1 kHz
        let mut v = started(&p, 83, 127);
        let mut before = mono(&play(&mut v, &p, &c, &MidiState::new(), 0.5));
        let own = max_step(&before[before.len() / 2..]);
        let top = before[before.len() / 2..].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        // Steal near a peak: cutting to 0 there would be a big click (near a zero crossing it wouldn't show).
        while before.last().map_or(0.0, |x| x.abs()) < 0.8 * top {
            before.extend(mono(&play(
                &mut v,
                &p,
                &c,
                &MidiState::new(),
                BLOCK as f32 / SAMPLE_RATE,
            )));
        }
        let pending = PendingNote {
            part: 2,
            note: 40,
            velocity: 90,
            age: 7,
        };
        v.steal(Some(pending));
        assert_eq!(v.state(), VoiceState::Stealing);
        let after = mono(&play(&mut v, &p, &c, &MidiState::new(), 0.02));
        let mut joined = vec![*before.last().unwrap_or(&0.0)];
        joined.extend_from_slice(&after[..STEAL_SAMPLES as usize]);
        assert!(
            max_step(&joined) <= 1.1 * own,
            "fade step {} vs note {own}",
            max_step(&joined)
        );
        assert!(after[STEAL_SAMPLES as usize..].iter().all(|&x| x == 0.0));
        assert_eq!(v.state(), VoiceState::Idle);
        assert_eq!(v.take_pending(), Some(pending));
        assert_eq!(v.take_pending(), None);
    }

    // REQ: AUD-7
    #[test]
    fn level_jumps_are_smoothed() {
        let mut p = Patch::new();
        p.set(ids::AMP_LEVEL, 1.0);
        let c = ctx(83.2131);
        let mut v = started(&p, 83, 127);
        let before = mono(&play(&mut v, &p, &c, &MidiState::new(), 0.5));
        let own = max_step(&before[before.len() / 2..]);
        p.set(ids::AMP_LEVEL, 0.0);
        let after = mono(&play(&mut v, &p, &c, &MidiState::new(), 0.01));
        let mut joined = before[before.len() - 10..].to_vec();
        joined.extend_from_slice(&after);
        assert!(max_step(&joined) <= 1.1 * own, "{} vs {own}", max_step(&joined));
        assert!(after[BLOCK..].iter().all(|&x| x == 0.0));
    }

    // REQ: VOI-6
    #[test]
    fn legato_note_on_keeps_envelope() {
        let p = Patch::new();
        let mut v = started(&p, 69, 127);
        play(&mut v, &p, &ctx(69.0), &MidiState::new(), 1.0);
        let level = v.level();
        v.note_on(&p, 0, 72, 127, 2, true);
        play(&mut v, &p, &ctx(72.0), &MidiState::new(), 0.01);
        assert!((v.level() - level).abs() < 0.01, "{level} → {}", v.level());
        // From a releasing voice, a legato note restarts the envelope.
        v.note_off();
        play(&mut v, &p, &ctx(72.0), &MidiState::new(), 0.2);
        let low = v.level();
        v.note_on(&p, 0, 74, 127, 3, true);
        play(&mut v, &p, &ctx(74.0), &MidiState::new(), 0.05);
        assert!(v.level() > low + 0.1, "{low} → {}", v.level());
    }

    // REQ: AUD-6
    #[test]
    fn extreme_patch_values_stay_finite() {
        for end in [0, 1] {
            let mut p = Patch::new();
            for d in patch_param_defs() {
                p.set(d.id, if end == 0 { d.min } else { d.max });
            }
            let midi = MidiState {
                mod_wheel: 1.0,
                pitch_bend: 1.0,
                aftertouch: 1.0,
                cc1: 1.0,
                cc2: 1.0,
                ..MidiState::new()
            };
            let mut v = started(&p, 127, 127);
            let s = play(&mut v, &p, &ctx(127.0), &midi, 0.5);
            assert!(
                s.iter()
                    .all(|&(l, r)| l.is_finite() && r.is_finite() && l.abs() <= 2.0 && r.abs() <= 2.0)
            );
        }
    }

    /// Pitch the voice plays after `blocks` blocks with ctx note `note`.
    fn pitch_after(v: &mut Voice, p: &Patch, note: f32, blocks: usize) -> f32 {
        for _ in 0..blocks {
            v.control(p, &ctx(note), &MidiState::new(), pool());
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            v.render(&mut l, &mut r, pool());
        }
        v.pitch_now
    }

    // REQ: VOI-6
    #[test]
    fn glide_takes_the_glide_time() {
        let mut p = Patch::new();
        p.set(ids::GLIDE_MODE, 1.0); // always
        p.set(ids::GLIDE_TIME, 0.1); // 150 blocks
        let mut v = started(&p, 57, 100);
        assert_eq!(pitch_after(&mut v, &p, 57.0, 10), 57.0, "the first note doesn't glide");
        v.note_on(&p, 0, 69, 100, 2, false);
        let half = pitch_after(&mut v, &p, 69.0, 75);
        assert!((half - 63.0).abs() < 0.2, "half-way: {half}");
        assert_eq!(pitch_after(&mut v, &p, 69.0, 76), 69.0);
    }

    // REQ: VOI-6
    #[test]
    fn glide_off_jumps_and_legato_mode_glides_only_between_held_notes() {
        let mut p = Patch::new();
        let mut v = started(&p, 57, 100);
        pitch_after(&mut v, &p, 57.0, 10);
        v.note_on(&p, 0, 69, 100, 2, true);
        assert_eq!(pitch_after(&mut v, &p, 69.0, 1), 69.0, "glide off");
        p.set(ids::GLIDE_MODE, 2.0); // legato only
        p.set(ids::GLIDE_TIME, 0.1);
        v.note_on(&p, 0, 57, 100, 3, false);
        assert_eq!(pitch_after(&mut v, &p, 57.0, 1), 57.0, "not legato: no glide");
        v.note_on(&p, 0, 69, 100, 4, true);
        let p1 = pitch_after(&mut v, &p, 69.0, 1);
        assert!(p1 > 57.0 && p1 < 58.0, "legato: glides ({p1})");
    }
}

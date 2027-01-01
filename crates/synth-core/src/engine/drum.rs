// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drum engine: synthesized one-shot hits (SPEC §13.4, REQ GEN-3). The note picks the instrument (§13.4.1); each
//! has tune, decay, tone, snap, level and pan (params 600–641, kick drive 642; the modelled kits' cowbell, clave and
//! cymbal 643–660, the note map 661, SPEC §16.7).
//!
//! One-shot: note-off is ignored, the voice bypasses its ADSR and ends when `done()` (envelope below 1e-4).

use crate::dsp::fastmath::{clamp, exp2, sin_cycles};
use crate::dsp::rng::Rng;
use crate::dsp::svf::Svf;
use crate::params::{ParamId, ids};
use crate::patch::Patch;
use crate::{BLOCK, SAMPLE_RATE};

/// The instruments, in parameter order (id `600 + 6 · instrument + k` for the first seven, `643 + 6 · (instrument − 7)
/// + k` for the modelled kits' three, §16.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instrument {
    Kick,
    Snare,
    Clap,
    ClosedHat,
    OpenHat,
    Tom,
    Perc,
    /// Two squares at 540 and 800 Hz through a band-pass (the 808 way). Note 56, `gm` map only.
    Cowbell,
    /// A short high resonant ping: clave (75) and, 7 semitones lower, rim (37). `gm` map only.
    Clave,
    /// The hats' six-square metal, an octave lower, band-passed lower, longer: crash (49, 57) and ride (51, 59, 5
    /// semitones up). `gm` map only.
    Cymbal,
}

/// Closed-hat notes choke open hats of the same part (§13.4.1).
pub const CLOSED_HAT_NOTES: [u8; 2] = [42, 44];
pub const OPEN_HAT_NOTE: u8 = 46;
/// The rim (note 37) is the clave this many semitones down (≈ 1.7 kHz, the 808's rim shot).
const RIM_OFFSET: f32 = -7.0;
/// The ride (51, 59) is the cymbal this many semitones up.
const RIDE_OFFSET: f32 = 5.0;

impl Instrument {
    /// The instrument for a MIDI note and its pitch offset in semitones (toms and perc follow the note). `gm` is the
    /// patch's `drum.map` (§13.4.1): only then do 37, 49, 51, 56, 57, 59 and 75 play the modelled kits' instruments;
    /// with the classic map (the default, factory 033 and the generator's kit) they stay perc.
    pub fn of_note(note: u8, gm: bool) -> (Self, f32) {
        match note {
            35 | 36 => (Instrument::Kick, 0.0),
            38 | 40 => (Instrument::Snare, 0.0),
            39 => (Instrument::Clap, 0.0),
            42 | 44 => (Instrument::ClosedHat, 0.0),
            46 => (Instrument::OpenHat, 0.0),
            41 | 43 | 45 | 47 | 48 | 50 => (Instrument::Tom, f32::from(note) - 45.0),
            37 if gm => (Instrument::Clave, RIM_OFFSET),
            75 if gm => (Instrument::Clave, 0.0),
            56 if gm => (Instrument::Cowbell, 0.0),
            49 | 57 if gm => (Instrument::Cymbal, 0.0),
            51 | 59 if gm => (Instrument::Cymbal, RIDE_OFFSET),
            _ => (Instrument::Perc, f32::from(note) - 37.0),
        }
    }

    /// This instrument's parameter `k` (0 tune, 1 decay, 2 tone, 3 snap, 4 level, 5 pan).
    fn param(self, k: u16) -> ParamId {
        let i = self as u16;
        if i < 7 {
            ParamId(600 + 6 * i + k)
        } else {
            ParamId(643 + 6 * (i - 7) + k)
        }
    }
}

/// The 808 hat's six square-wave oscillators (Hz, before tune and the ×2 of §13.4.2).
const HAT_HZ: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
/// The cowbell's two squares (Hz, before tune), three of each in the hats' six oscillators.
const COWBELL_HZ: [f32; 6] = [540.0, 800.0, 540.0, 800.0, 540.0, 800.0];
/// The clave's ping (Hz, before tune).
const CLAVE_HZ: f32 = 2500.0;
/// The kick's click: 2 ms of noise.
const CLICK_SAMPLES: u32 = 96;
/// A hit is over once its envelope is below this (−80 dB).
const DONE_LEVEL: f32 = 1e-4;

/// Per-sample decay factor for −60 dB after `seconds`.
fn decay_k(seconds: f32) -> f32 {
    libm::expf(-6.907_755_3 / (seconds.max(0.001) * SAMPLE_RATE))
}

#[derive(Clone, Copy, Debug)]
pub struct DrumVoice {
    inst: Instrument,
    /// Main amplitude envelope (multiplied by `env_k` each sample).
    env: f32,
    env_k: f32,
    /// Snare body envelope.
    body: f32,
    body_k: f32,
    /// Pitch envelope (kick, snare): 1 → 0.
    pitch: f32,
    pitch_k: f32,
    /// Oscillator phases (0..1) and increments: kick/snare use 0 and 1, hats all six.
    phase: [f32; 6],
    inc: [f32; 6],
    /// Pitch sweep depth: f = inc · (1 + sweep · pitch).
    sweep: f32,
    /// Kick click countdown; clap: samples since the hit and the gap between its bursts.
    click: u32,
    gap: u32,
    noise: Rng,
    hp: Svf,
    bp: Svf,
    gain: f32,
    tone: f32,
    snap: f32,
    drive: f32,
    pan: f32,
    done: bool,
}

impl DrumVoice {
    pub const fn new(seed: u32) -> Self {
        DrumVoice {
            inst: Instrument::Kick,
            env: 0.0,
            env_k: 0.0,
            body: 0.0,
            body_k: 0.0,
            pitch: 0.0,
            pitch_k: 0.0,
            phase: [0.0; 6],
            inc: [0.0; 6],
            sweep: 0.0,
            click: 0,
            gap: 1,
            noise: Rng::new(seed),
            hp: Svf::new(),
            bp: Svf::new(),
            gain: 0.0,
            tone: 0.0,
            snap: 0.0,
            drive: 0.0,
            pan: 0.0,
            done: true,
        }
    }

    pub fn note_on(&mut self, p: &Patch, note: u8, velocity: f32) {
        let (inst, offset) = Instrument::of_note(note, p.get(ids::DRUM_MAP) >= 0.5);
        self.inst = inst;
        let get = |k| p.get(inst.param(k));
        let tune = exp2((get(0) + offset) / 12.0);
        let sens = clamp(p.get(ids::ENV1_VELOCITY), 0.0, 1.0);
        let velocity = clamp(velocity, 0.0, 1.0);
        self.gain = clamp(get(4), 0.0, 1.0) * (1.0 - sens + sens * velocity);
        self.tone = clamp(get(2), 0.0, 1.0);
        self.snap = clamp(get(3) + 0.3 * velocity, 0.0, 1.0);
        self.pan = clamp(get(5), -1.0, 1.0);
        self.drive = clamp(p.get(ids::DRUM_KICK_DRIVE), 0.0, 1.0);
        let mut decay = clamp(get(1), 0.01, 2.0);
        match inst {
            Instrument::ClosedHat => decay = clamp(decay, 0.015, 0.15),
            Instrument::OpenHat => decay = clamp(decay, 0.1, 1.5),
            Instrument::Cymbal => decay = clamp(decay, 0.2, 2.0),
            _ => {}
        }
        self.env = 1.0;
        self.env_k = decay_k(decay);
        self.body = 0.0;
        self.phase = [0.0; 6];
        self.done = false;
        match inst {
            Instrument::Kick | Instrument::Clave => {
                // The clave is the kick's code (no new code in SRAM, SPEC §13.4.5): a 2.5 kHz sine, a pitch drop of
                // up to an octave (tone) over 5 ms, the click × snap, soft clip without drive.
                let (hz, depth, tau) = if inst == Instrument::Clave {
                    self.drive = 0.0;
                    (CLAVE_HZ, 1.0, 0.005)
                } else {
                    (50.0, 8.0, 0.030)
                };
                self.inc[0] = hz * tune / SAMPLE_RATE;
                self.sweep = depth * self.tone;
                self.pitch = 1.0;
                self.pitch_k = libm::expf(-1.0 / (tau * SAMPLE_RATE));
                self.click = CLICK_SAMPLES;
            }
            Instrument::Snare => {
                let f0 = 185.0 * tune / SAMPLE_RATE;
                self.inc[0] = f0;
                self.inc[1] = 1.62 * f0;
                self.sweep = 0.2;
                self.pitch = 1.0;
                self.pitch_k = libm::expf(-1.0 / (0.010 * SAMPLE_RATE));
                self.body = 1.0;
                self.body_k = decay_k(0.3 * decay);
                self.hp.reset();
                self.hp.set(1000.0 * exp2(3.0 * self.tone), 0.0);
            }
            Instrument::ClosedHat | Instrument::OpenHat | Instrument::Cymbal | Instrument::Cowbell => {
                // The hats' code for all four: squares, band-pass, high-pass.
                // Cymbal: the hats' squares an octave lower, band-pass 3.5–7 kHz (tone), high-pass 2.5 kHz.
                // Cowbell: 540 and 800 Hz (three of each), a wide band-pass at 330–1320 Hz (tone), a little noise.
                let (hz, mult, bp, res, hp) = match inst {
                    Instrument::Cymbal => (HAT_HZ, 1.0, 3500.0 * exp2(self.tone), 0.5, 2500.0),
                    Instrument::Cowbell => {
                        self.snap = 0.1 * clamp(get(3), 0.0, 1.0);
                        (COWBELL_HZ, 1.0, 660.0 * tune * exp2(2.0 * self.tone - 1.0), 0.3, 300.0)
                    }
                    _ => (HAT_HZ, 2.0, 10_000.0, 0.5, 5000.0 * exp2(self.tone)),
                };
                for (inc, hz) in self.inc.iter_mut().zip(hz) {
                    *inc = mult * hz * tune / SAMPLE_RATE;
                }
                self.bp.reset();
                self.bp.set(bp, res);
                self.hp.reset();
                self.hp.set(hp, 0.0);
            }
            Instrument::Tom => {
                self.inc[0] = 110.0 * tune / SAMPLE_RATE;
                self.sweep = 2.0 * self.tone;
                self.pitch = 1.0;
                self.pitch_k = libm::expf(-1.0 / (0.030 * SAMPLE_RATE));
            }
            Instrument::Perc => {
                // 2-op FM: carrier at f0, modulator at ratio 1.0–3.5 (tone), index 6·snap decaying with decay/4.
                self.inc[0] = 400.0 * tune / SAMPLE_RATE;
                self.inc[1] = self.inc[0] * (1.0 + 2.5 * self.tone);
                self.sweep = 6.0 * self.snap;
                self.pitch = 1.0;
                self.pitch_k = decay_k(0.25 * decay);
            }
            Instrument::Clap => {
                // Three bursts 8–14 ms apart (snap), each with a 6 ms decay, then the tail (`env`, decay).
                self.bp.reset();
                self.bp.set(800.0 * exp2(1.64 * self.tone), 0.75);
                self.gap = (0.001 * (8.0 + 6.0 * self.snap) * SAMPLE_RATE) as u32;
                self.click = 0;
                self.body = 1.0;
                self.body_k = decay_k(0.006);
                self.env = 0.0;
            }
        }
    }

    /// The hit has died away: the voice can be freed.
    pub fn done(&self) -> bool {
        self.done
    }

    /// This instrument's pan (−1…1), added to the patch pan.
    pub fn pan(&self) -> f32 {
        self.pan
    }

    /// Writes one block (mono, peak ≤ 1).
    pub fn render(&mut self, out: &mut [f32; BLOCK]) {
        if self.done {
            out.fill(0.0);
            return;
        }
        match self.inst {
            Instrument::Snare => self.snare(out),
            Instrument::Kick | Instrument::Clave => self.kick(out),
            Instrument::ClosedHat | Instrument::OpenHat | Instrument::Cymbal | Instrument::Cowbell => self.hat(out),
            Instrument::Tom => self.tom(out),
            Instrument::Perc => self.perc(out),
            Instrument::Clap => self.clap(out),
        }
        // The snare's body and the clap's bursts have their own envelope: the hit is over when both are (the clap
        // not before its tail has started).
        let clap_pending = self.inst == Instrument::Clap && self.click <= 2 * self.gap;
        if self.env.max(self.body) < DONE_LEVEL && !clap_pending {
            self.done = true;
            (self.env, self.body) = (0.0, 0.0);
        }
    }

    fn kick(&mut self, out: &mut [f32; BLOCK]) {
        // Soft clip x·g/(1 + g·|x|), scaled so that ±1 stays ±1.
        let g = 1.0 + 4.0 * self.drive;
        let norm = (1.0 + g) / g;
        for o in out.iter_mut() {
            let mut x = sin_cycles(self.phase[0]);
            if self.click > 0 {
                x += self.noise.next_bipolar() * self.snap * self.click as f32 / CLICK_SAMPLES as f32;
                self.click -= 1;
            }
            let y = x * g / (1.0 + g * x.abs()) * norm;
            *o = clamp(y, -1.0, 1.0) * self.env * self.gain;
            self.phase[0] += self.inc[0] * (1.0 + self.sweep * self.pitch);
            if self.phase[0] >= 1.0 {
                self.phase[0] -= 1.0;
            }
            self.pitch *= self.pitch_k;
            self.env *= self.env_k;
        }
    }

    fn snare(&mut self, out: &mut [f32; BLOCK]) {
        for o in out.iter_mut() {
            let body = 0.5 * (sin_cycles(self.phase[0]) + sin_cycles(self.phase[1])) * self.body;
            let noise = self.hp.process(self.noise.next_bipolar()).high * self.env;
            *o = clamp(body * (1.0 - self.snap) + noise * self.snap, -1.0, 1.0) * self.gain;
            let bend = 1.0 + self.sweep * self.pitch;
            for k in 0..2 {
                self.phase[k] += self.inc[k] * bend;
                if self.phase[k] >= 1.0 {
                    self.phase[k] -= 1.0;
                }
            }
            self.pitch *= self.pitch_k;
            self.body *= self.body_k;
            self.env *= self.env_k;
        }
    }

    fn tom(&mut self, out: &mut [f32; BLOCK]) {
        for o in out.iter_mut() {
            *o = sin_cycles(self.phase[0]) * self.env * self.gain;
            self.phase[0] += self.inc[0] * (1.0 + self.sweep * self.pitch);
            if self.phase[0] >= 1.0 {
                self.phase[0] -= 1.0;
            }
            self.pitch *= self.pitch_k;
            self.env *= self.env_k;
        }
    }

    fn perc(&mut self, out: &mut [f32; BLOCK]) {
        for o in out.iter_mut() {
            let m = sin_cycles(self.phase[1]) * self.sweep * self.pitch;
            *o = sin_cycles(self.phase[0] + m) * self.env * self.gain;
            for k in 0..2 {
                self.phase[k] += self.inc[k];
                if self.phase[k] >= 1.0 {
                    self.phase[k] -= 1.0;
                }
            }
            self.pitch *= self.pitch_k;
            self.env *= self.env_k;
        }
    }

    fn clap(&mut self, out: &mut [f32; BLOCK]) {
        for o in out.iter_mut() {
            // A new burst at 0, gap and 2·gap; the tail takes over from the third.
            if self.click == self.gap || self.click == 2 * self.gap {
                self.body = 1.0;
            }
            if self.click == 2 * self.gap {
                self.env = 0.6;
            }
            let x = self.bp.process(self.noise.next_bipolar()).band;
            *o = clamp(2.0 * x * self.body.max(self.env), -1.0, 1.0) * self.gain;
            self.click = self.click.saturating_add(1);
            self.body *= self.body_k;
            self.env *= self.env_k;
        }
    }

    fn hat(&mut self, out: &mut [f32; BLOCK]) {
        for o in out.iter_mut() {
            let mut sq = 0.0;
            for k in 0..6 {
                sq += if self.phase[k] < 0.5 { 1.0 } else { -1.0 };
                self.phase[k] += self.inc[k];
                if self.phase[k] >= 1.0 {
                    self.phase[k] -= 1.0;
                }
            }
            let x = sq / 6.0 + self.noise.next_bipolar() * self.snap;
            let y = self.hp.process(self.bp.process(x).band).high;
            *o = clamp(2.0 * y, -1.0, 1.0) * self.env * self.gain;
            self.env *= self.env_k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{decay_time, energy_db_above, peak, pitch_hz, top_peaks};

    fn kit(settings: &[(ParamId, f32)]) -> Patch {
        let mut p = Patch::new();
        p.set(ids::ENGINE, 3.0);
        for &(id, v) in settings {
            p.set(id, v);
        }
        p
    }

    /// The engine alone: one hit of `note`, until done or `max_s` seconds. Also returns whether it finished.
    fn hit(p: &Patch, note: u8, velocity: f32, max_s: f32) -> (Vec<f32>, bool) {
        let mut v = DrumVoice::new(7);
        v.note_on(p, note, velocity);
        let mut out = Vec::new();
        let mut block = [0.0; BLOCK];
        while !v.done() && out.len() < (max_s * SAMPLE_RATE) as usize {
            v.render(&mut block);
            out.extend_from_slice(&block);
        }
        (out, v.done())
    }

    const KICK: u8 = 36;
    const SNARE: u8 = 38;
    const CLOSED: u8 = 42;
    const OPEN: u8 = 46;
    const CLAP: u8 = 39;
    const TOM: u8 = 45;
    const PERC: u8 = 37;

    // REQ: GEN-3
    #[test]
    fn clap_has_three_bursts() {
        // Onsets in the 2 ms peak envelope of the first 40 ms: the start, then each window ≥ 3× louder than the one
        // before (the noisy tail ripples, but never jumps like that).
        let (x, _) = hit(&kit(&[]), CLAP, 1.0, 1.0);
        let env: Vec<f32> = x[..1920]
            .chunks(96)
            .map(|c| c.iter().fold(0.0_f32, |m, v| m.max(v.abs())))
            .collect();
        let onsets = 1 + (1..env.len()).filter(|&i| env[i] > 3.0 * env[i - 1]).count();
        assert_eq!(onsets, 3, "envelope {env:?}");
    }

    // REQ: GEN-3
    #[test]
    fn every_instrument_is_bounded_and_ends_in_time() {
        let p = kit(&[]);
        for (note, decay) in [
            (KICK, 0.45),
            (SNARE, 0.2),
            (CLAP, 0.3),
            (CLOSED, 0.06),
            (OPEN, 0.5),
            (TOM, 0.35),
            (PERC, 0.15),
        ] {
            let (x, done) = hit(&p, note, 1.0, 10.0);
            assert!(x.iter().all(|v| v.is_finite()), "note {note}");
            assert!(peak(&x) <= 1.0 && peak(&x) > 0.05, "note {note}: peak {}", peak(&x));
            assert!(done, "note {note} never ended");
            let len = x.len() as f32 / SAMPLE_RATE;
            // The clap's tail starts after its bursts (up to 28 ms).
            let lead = if note == CLAP { 0.028 } else { 0.0 };
            assert!(len <= 1.5 * decay + lead, "note {note}: {len:.3} s for decay {decay}");
        }
    }

    // REQ: GEN-3
    #[test]
    fn decay_matches_the_decay_param() {
        for (note, id, decay) in [
            (KICK, ids::DRUM_KICK_DECAY, 0.8),
            (CLOSED, ids::DRUM_CHAT_DECAY, 0.12),
            (OPEN, ids::DRUM_OHAT_DECAY, 0.9),
            (TOM, ids::DRUM_TOM_DECAY, 0.6),
        ] {
            let (x, _) = hit(&kit(&[(id, decay)]), note, 1.0, 5.0);
            let t = decay_time(&x, -60.0).unwrap();
            assert!(
                (t - decay).abs() < 0.1 * decay,
                "note {note}: −60 dB at {t:.3} s, decay {decay}"
            );
        }
    }

    // REQ: GEN-3
    #[test]
    fn kick_settles_on_its_pitch_and_is_dark_without_snap() {
        // Snap 0 and velocity 0 (velocity adds snap); level kept up by velocity sensitivity 0.
        let p = kit(&[
            (ids::DRUM_KICK_SNAP, 0.0),
            (ids::DRUM_KICK_DECAY, 1.0),
            (ids::ENV1_VELOCITY, 0.0),
        ]);
        let (x, _) = hit(&p, KICK, 0.0, 2.0);
        let f = pitch_hz(&x[x.len() / 2..]).unwrap();
        assert!((f - 50.0).abs() < 0.03 * 50.0, "pitch {f}");
        let hi = energy_db_above(&x, 5000.0);
        assert!(hi < -30.0, "energy above 5 kHz {hi:.1} dB");
    }

    // REQ: GEN-3
    #[test]
    fn hats_are_bright_and_snap_adds_noise_to_the_snare() {
        for note in [CLOSED, OPEN] {
            let (x, _) = hit(&kit(&[]), note, 1.0, 2.0);
            // > 80 % of the energy above 5 kHz.
            let e = energy_db_above(&x, 5000.0);
            assert!(e > 10.0 * 0.8_f32.log10(), "note {note}: {e:.2} dB above 5 kHz");
        }
        // The first 43 ms, where body and noise overlap (the body is gone after 60 ms; `energy_db_above`'s Hann
        // window over the whole hit would weigh mostly the noise tail).
        let bright = |snap: f32| {
            let p = kit(&[(ids::DRUM_SNARE_SNAP, snap), (ids::ENV1_VELOCITY, 0.0)]);
            energy_db_above(&hit(&p, SNARE, 0.0, 1.0).0[..2048], 2000.0)
        };
        let (lo, hi) = (bright(0.1), bright(0.9));
        assert!(hi > lo + 6.0, "noise band {lo:.1} dB at snap 0.1, {hi:.1} dB at 0.9");
    }

    // REQ: GEN-3
    #[test]
    fn the_note_picks_the_instrument() {
        assert_eq!(Instrument::of_note(36, false).0, Instrument::Kick);
        assert_eq!(Instrument::of_note(40, false).0, Instrument::Snare);
        assert_eq!(Instrument::of_note(44, false).0, Instrument::ClosedHat);
        assert_eq!(Instrument::of_note(46, false).0, Instrument::OpenHat);
        assert_eq!(Instrument::of_note(48, false), (Instrument::Tom, 3.0));
        assert_eq!(Instrument::of_note(60, false), (Instrument::Perc, 23.0));
        // Each instrument's parameters: 600 + 6·i + k.
        assert_eq!(Instrument::OpenHat.param(1), ids::DRUM_OHAT_DECAY);
        assert_eq!(Instrument::Perc.param(5), ids::DRUM_PERC_PAN);
    }

    /// FNV-1a over the bits of every sample of one hit of each note 24–96 (velocities 1.0 and 0.5).
    fn all_notes_hash(p: &Patch) -> u32 {
        let mut h = 0x811c_9dc5_u32;
        for note in 24..=96 {
            for velocity in [1.0, 0.5] {
                for v in hit(p, note, velocity, 3.0).0 {
                    for b in v.to_bits().to_le_bytes() {
                        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
                    }
                }
            }
        }
        h
    }

    // REQ: DRM-7
    #[test]
    fn old_kits_sound_exactly_as_before() {
        // Pinned before the modelled kits' instruments (M8.31): the default kit and factory 033 (the generator's
        // kit) on every note. The new instruments only play under `drum.map` = gm, so these must never change.
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        let k033 = crate::storage::library::factory_patch(FACTORY, 32).unwrap();
        assert_eq!(k033.get(ids::ENGINE), 3.0);
        let got = [all_notes_hash(&kit(&[])), all_notes_hash(&k033)];
        assert_eq!(got, [0x4aa2_80c2, 0x93d4_c01e], "{got:08x?}");
    }

    /// A kit with the `gm` note map (the modelled kits' instruments).
    fn gm(settings: &[(ParamId, f32)]) -> Patch {
        let mut p = kit(settings);
        p.set(ids::DRUM_MAP, 1.0);
        p
    }

    const RIM: u8 = 37;
    const CRASH: u8 = 49;
    const RIDE: u8 = 51;
    const COWBELL: u8 = 56;
    const CLAVE: u8 = 75;

    // REQ: DRM-7
    #[test]
    fn the_map_picks_the_modelled_instruments() {
        for (note, inst, offset) in [
            (RIM, Instrument::Clave, RIM_OFFSET),
            (CLAVE, Instrument::Clave, 0.0),
            (COWBELL, Instrument::Cowbell, 0.0),
            (CRASH, Instrument::Cymbal, 0.0),
            (57, Instrument::Cymbal, 0.0),
            (RIDE, Instrument::Cymbal, RIDE_OFFSET),
            (59, Instrument::Cymbal, RIDE_OFFSET),
        ] {
            assert_eq!(Instrument::of_note(note, true), (inst, offset), "note {note}");
            // The classic map (factory 033, the generator) keeps them perc.
            assert_eq!(Instrument::of_note(note, false).0, Instrument::Perc, "note {note}");
        }
        assert_eq!(Instrument::of_note(60, true), (Instrument::Perc, 23.0));
        assert_eq!(Instrument::of_note(42, true).0, Instrument::ClosedHat);
        assert_eq!(Instrument::Cowbell.param(0), ids::DRUM_COWBELL_TUNE);
        assert_eq!(Instrument::Clave.param(1), ids::DRUM_CLAVE_DECAY);
        assert_eq!(Instrument::Cymbal.param(5), ids::DRUM_CYMBAL_PAN);
    }

    // REQ: DRM-7
    #[test]
    fn modelled_instruments_are_bounded_and_end_in_time() {
        // Default decays: cowbell 0.3 s, clave 0.05 s, cymbal 1.2 s.
        let p = gm(&[]);
        for (note, decay) in [(COWBELL, 0.3), (CLAVE, 0.05), (RIM, 0.05), (CRASH, 1.2), (RIDE, 1.2)] {
            for velocity in [1.0, 0.2] {
                let (x, done) = hit(&p, note, velocity, 10.0);
                assert!(x.iter().all(|v| v.is_finite()), "note {note}");
                let pk = peak(&x);
                assert!(pk <= 1.0 && pk > 0.05, "note {note}: peak {pk}");
                assert!(done, "note {note} never ended");
                let len = x.len() as f32 / SAMPLE_RATE;
                assert!(len <= 1.5 * decay, "note {note}: {len:.3} s for decay {decay}");
            }
        }
        // NaN settings from MIDI or flash stay safe.
        let p = gm(&[
            (ids::DRUM_COWBELL_TONE, f32::NAN),
            (ids::DRUM_CLAVE_TUNE, f32::NAN),
            (ids::DRUM_CYMBAL_DECAY, f32::NAN),
        ]);
        for note in [COWBELL, CLAVE, CRASH] {
            let (x, done) = hit(&p, note, 1.0, 10.0);
            assert!(done && x.iter().all(|v| v.is_finite()), "note {note}");
        }
    }

    // REQ: DRM-7
    #[test]
    fn cowbell_has_two_partials_at_540_and_800_hz() {
        for tune in [0.0, 3.0] {
            let p = gm(&[(ids::DRUM_COWBELL_TUNE, tune), (ids::DRUM_COWBELL_DECAY, 0.5)]);
            let (x, _) = hit(&p, COWBELL, 1.0, 1.0);
            let t = exp2(tune / 12.0);
            let mut f: Vec<f32> = top_peaks(&x, 2).iter().map(|&(hz, _)| hz).collect();
            f.sort_by(f32::total_cmp);
            for (got, want) in f.iter().zip([540.0 * t, 800.0 * t]) {
                assert!((got - want).abs() < 0.02 * want, "tune {tune}: peaks {f:?}");
            }
        }
    }

    // REQ: DRM-7
    #[test]
    fn clave_pings_high_and_the_rim_lower() {
        for (note, want) in [(CLAVE, CLAVE_HZ), (RIM, CLAVE_HZ * exp2(RIM_OFFSET / 12.0))] {
            let (x, _) = hit(&gm(&[(ids::DRUM_CLAVE_DECAY, 0.3)]), note, 0.0, 1.0);
            let f = top_peaks(&x, 1)[0].0;
            assert!(
                (f - want).abs() < 0.02 * want,
                "note {note}: peak at {f} Hz, want {want}"
            );
        }
        // Short: −60 dB at the decay param.
        let (x, _) = hit(&gm(&[(ids::DRUM_CLAVE_DECAY, 0.1)]), CLAVE, 0.0, 1.0);
        let t = decay_time(&x, -60.0).unwrap();
        assert!((t - 0.1).abs() < 0.015, "−60 dB at {t:.3} s");
    }

    // REQ: DRM-7
    #[test]
    fn cymbal_is_metal_longer_and_lower_than_the_open_hat() {
        let (cym, _) = hit(&gm(&[(ids::DRUM_CYMBAL_DECAY, 1.0)]), CRASH, 1.0, 3.0);
        let t = decay_time(&cym, -60.0).unwrap();
        assert!((t - 1.0).abs() < 0.1, "cymbal −60 dB at {t:.3} s");
        // Most of its energy above 2 kHz, but less of it above 8 kHz than the open hat has.
        let e = energy_db_above(&cym, 2000.0);
        assert!(e > 10.0 * 0.8_f32.log10(), "{e:.2} dB above 2 kHz");
        let (hat, _) = hit(&gm(&[]), OPEN, 1.0, 3.0);
        let (c8, h8) = (energy_db_above(&cym, 8000.0), energy_db_above(&hat, 8000.0));
        assert!(c8 < h8 - 3.0, "above 8 kHz: cymbal {c8:.1} dB, open hat {h8:.1} dB");
        // The ride is the same metal, pitched up.
        let (ride, done) = hit(&gm(&[]), RIDE, 1.0, 3.0);
        assert!(done && peak(&ride) > 0.05);
    }

    // REQ: DRM-7
    #[test]
    fn the_modelled_kits_play_a_bar() {
        // Factory 034–037 (indices 33–36): the 808-, 909-, 606- and CR-78-style kits. One bar at 120 BPM with
        // every instrument they map, including the generator's notes.
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        let mut notes = Vec::new();
        for step in 0..16_u8 {
            let t = f32::from(step) * 0.125;
            notes.push((t, 0.05, if step % 2 == 0 { 42 } else { 44 }, 90));
            let extra: &[u8] = match step {
                0 | 8 => &[36, 49],
                4 | 12 => &[38, 39],
                2 => &[56, 37],
                6 => &[75, 46],
                10 => &[51, 45],
                14 => &[50, 64],
                _ => &[],
            };
            for &n in extra {
                notes.push((t, 0.05, n, 110));
            }
        }
        for i in 33..37 {
            let p = crate::storage::library::factory_patch(FACTORY, i).unwrap();
            assert_eq!(p.get(ids::ENGINE), 3.0, "factory {i}");
            assert_eq!(p.get(ids::DRUM_MAP), 1.0, "factory {i}");
            let x = crate::testkit::mono(&crate::testkit::render_patch(&p, &notes, 2.0));
            assert!(x.iter().all(|v| v.is_finite()), "factory {i}");
            let pk = peak(&x);
            assert!((0.2..=1.0).contains(&pk), "factory {i}: peak {pk}");
        }
    }

    // REQ: GEN-3
    #[test]
    fn a_drum_voice_is_no_bigger_than_the_others() {
        use core::mem::size_of;
        let largest = size_of::<super::super::fm::FmVoice>()
            .max(size_of::<super::super::sub::SubVoice>())
            .max(size_of::<super::super::wavetable::WtVoice>());
        assert!(
            size_of::<DrumVoice>() <= largest,
            "{} > {largest}",
            size_of::<DrumVoice>()
        );
    }
}

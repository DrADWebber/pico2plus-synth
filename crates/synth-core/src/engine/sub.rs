// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Subtractive (virtual analog) engine: 2 oscillators, sub, noise, then the shared drive + filter stage
//! (SPEC §6.1, §6.2; REQ ENG-1, ENG-2).

use super::VoiceCtx;
use super::filter::FilterSection;
use crate::BLOCK;
use crate::dsp::blep::poly_blep;
use crate::dsp::fastmath::clamp;
use crate::dsp::osc::{Osc, Shape};
use crate::dsp::pitch::note_to_hz;
use crate::dsp::rng::Rng;
use crate::modulation::matrix::{Dest, ModValues};
use crate::params::ids;
use crate::patch::Patch;

#[derive(Clone, Copy, Debug)]
pub struct SubVoice {
    osc1: Osc,
    osc2: Osc,
    sub: Osc,
    noise: Rng,
    shape1: Shape,
    shape2: Shape,
    sync: bool,
    pulse_width: f32,
    levels: [f32; 4], // osc1, osc2, sub, noise
    filter: FilterSection,
}

impl Default for SubVoice {
    fn default() -> Self {
        Self::new(1)
    }
}

impl SubVoice {
    pub const fn new(seed: u32) -> Self {
        SubVoice {
            osc1: Osc::new(),
            osc2: Osc::new(),
            sub: Osc::new(),
            noise: Rng::new(seed),
            shape1: Shape::Saw,
            shape2: Shape::Saw,
            sync: false,
            pulse_width: 0.5,
            levels: [1.0, 0.0, 0.0, 0.0],
            filter: FilterSection::new(),
        }
    }

    pub fn note_on(&mut self, _p: &Patch, _note: u8, _velocity: f32, legato: bool) {
        if !legato {
            self.osc1.reset(0.0);
            self.osc2.reset(0.0);
            self.sub.reset(0.0);
            self.filter.reset();
        }
    }

    pub fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx) {
        let pitch = ctx.note + m.get(Dest::Pitch);
        let osc_note = |oct, semi, fine| 12.0 * p.get(oct) + p.get(semi) + p.get(fine) / 100.0;
        let n1 = pitch + osc_note(ids::OSC1_OCTAVE, ids::OSC1_SEMI, ids::OSC1_FINE) + m.get(Dest::Osc1Pitch);
        let n2 = pitch + osc_note(ids::OSC2_OCTAVE, ids::OSC2_SEMI, ids::OSC2_FINE) + m.get(Dest::Osc2Pitch);
        let f1 = note_to_hz(n1, ctx.a4_hz);
        self.osc1.set_freq(f1);
        self.osc2.set_freq(note_to_hz(n2, ctx.a4_hz));
        self.sub.set_freq(0.5 * f1);

        self.shape1 = Shape::from_index(p.get(ids::OSC1_SHAPE) as u8).unwrap_or(Shape::Saw);
        self.shape2 = Shape::from_index(p.get(ids::OSC2_SHAPE) as u8).unwrap_or(Shape::Saw);
        self.sync = p.get(ids::OSC2_SYNC) >= 0.5;
        self.pulse_width = clamp(p.get(ids::PULSE_WIDTH) + m.get(Dest::PulseWidth), 0.05, 0.95);
        self.levels = [
            clamp(p.get(ids::OSC1_LEVEL) + m.get(Dest::Osc1Level), 0.0, 1.0),
            clamp(p.get(ids::OSC2_LEVEL) + m.get(Dest::Osc2Level), 0.0, 1.0),
            clamp(p.get(ids::SUB_LEVEL), 0.0, 1.0),
            clamp(p.get(ids::NOISE_LEVEL) + m.get(Dest::NoiseLevel), 0.0, 1.0),
        ];
        self.filter.control(p, m, pitch);
    }

    pub fn render(&mut self, out: &mut [f32; BLOCK]) {
        let [l1, l2, ls, ln] = self.levels;
        // Sources at level 0 are skipped (oscillators keep their phase moving). Osc 1 still runs for a heard osc 2
        // when it is the sync master. The sum is built in the same order as a + b + sub + noise.
        let need2 = l2 != 0.0;
        let need1 = l1 != 0.0 || (self.sync && need2);
        if !(self.sync && need2) {
            // No hard sync: each oscillator renders its block in one tight loop.
            out.fill(0.0);
            if need1 {
                self.osc1.render_add(self.shape1, self.pulse_width, l1, out);
            }
            if need2 {
                self.osc2.render_add(self.shape2, self.pulse_width, l2, out);
            }
        } else if need1 || need2 {
            for o in out.iter_mut() {
                let mut a = 0.0;
                let mut sync_correction = 0.0;
                if need1 {
                    a = self.osc1.value(self.shape1, self.pulse_width);
                    self.osc1.advance();
                    if self.sync
                        && need2
                        && let Some(fraction) = self.osc1.wrapped()
                    {
                        let old = self.osc2.phase();
                        self.osc2.sync_to(fraction);
                        if self.shape2 == Shape::Saw {
                            // The saw's own BLEP assumes a full drop of 2 at phase 0; the real drop is 2·(old − new).
                            // Rescale it (one-sided: the sample before the jump isn't corrected, an MVP shortcut).
                            let (new, dt) = (self.osc2.phase(), self.osc2.increment());
                            sync_correction = (1.0 - (old - new)) * poly_blep(new, dt);
                        }
                    }
                }
                let mut b = 0.0;
                if need2 {
                    b = self.osc2.value(self.shape2, self.pulse_width) + sync_correction;
                    self.osc2.advance();
                }
                *o = a * l1 + b * l2;
            }
        } else {
            out.fill(0.0);
        }
        if !need1 {
            self.osc1.skip(BLOCK);
        }
        if !need2 {
            self.osc2.skip(BLOCK);
        }
        if ls != 0.0 {
            self.sub.render_add(Shape::Pulse, 0.5, ls, out);
        } else {
            self.sub.skip(BLOCK);
        }
        if ln != 0.0 {
            for o in out.iter_mut() {
                *o += self.noise.next_bipolar() * ln;
            }
        }
        self.filter.process(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::pitch::cents_between;
    use crate::params::ParamId;
    use crate::testkit::{energy_db_above, mono, peak, pitch_hz, render_patch, rms, top_peaks};

    fn patch(settings: &[(ParamId, f32)]) -> Patch {
        let mut p = Patch::new();
        for &(id, v) in settings {
            p.set(id, v);
        }
        p
    }

    // REQ: ENG-1
    #[test]
    fn silent_sources_are_skipped_without_changing_the_sound() {
        // Osc 2 a fifth up, so a phase error after skipping would show. "full" renders every source (at a level
        // too small to hear); "skip" has them at exactly 0 for 20 blocks, then osc 2 and the sub come in.
        let p = patch(&[(ids::OSC2_SEMI, 7.0), (ids::FILTER_CUTOFF, 20_000.0)]);
        let ctx = VoiceCtx {
            note: 57.0,
            a4_hz: 440.0,
        };
        let m = ModValues::new();
        let (mut full, mut skip) = (SubVoice::new(3), SubVoice::new(3));
        // Compared by energy: skipping rounds the phase differently by ~1e-6 of a cycle, and next to a saw or pulse
        // edge one sample moves by 2/dt per cycle of phase (~0.003 here), which is inaudible but not "equal".
        let (mut err, mut sig) = (0.0_f32, 0.0_f32);
        for block in 0..40 {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            for (v, out, quiet) in [(&mut full, &mut a, 1e-30), (&mut skip, &mut b, 0.0)] {
                v.control(&p, &m, &ctx);
                v.levels = if block < 20 {
                    [1.0, quiet, quiet, quiet]
                } else {
                    [1.0, 1.0, 1.0, 0.0]
                };
                v.render(out);
            }
            for (x, y) in a.iter().zip(&b) {
                err += (x - y) * (x - y);
                sig += x * x;
            }
        }
        let db = 10.0 * (err / sig).log10();
        assert!(db < -60.0, "difference {db:.1} dB below the signal");
    }

    /// One held note for 1 s; returns the second half (mono).
    fn play(p: &Patch, note: u8) -> Vec<f32> {
        let m = mono(&render_patch(p, &[(0.0, 2.0, note, 100)], 1.0));
        m[m.len() / 2..].to_vec()
    }

    fn assert_pitch(x: &[f32], hz: f32) {
        let got = pitch_hz(x).unwrap();
        assert!(cents_between(hz, got).abs() < 2.0, "{got} Hz, want {hz}");
    }

    // REQ: ENG-1, ENG-9
    #[test]
    fn osc2_octave_semitone_and_fine() {
        let only2 = |extra: &[(ParamId, f32)]| {
            let mut s = vec![(ids::OSC1_LEVEL, 0.0), (ids::OSC2_LEVEL, 1.0)];
            s.extend_from_slice(extra);
            patch(&s)
        };
        assert_pitch(&play(&only2(&[(ids::OSC2_OCTAVE, 1.0)]), 57), 440.0);
        assert_pitch(&play(&only2(&[(ids::OSC2_SEMI, 7.0)]), 62), 440.0);
        assert_pitch(&play(&only2(&[(ids::OSC2_FINE, 50.0)]), 69), 452.893);
    }

    // REQ: ENG-1
    #[test]
    fn sub_is_an_octave_down() {
        let p = patch(&[(ids::OSC1_LEVEL, 0.0), (ids::SUB_LEVEL, 1.0)]);
        assert_pitch(&play(&p, 81), 440.0);
    }

    // REQ: ENG-1
    #[test]
    fn noise_is_broadband() {
        let p = patch(&[(ids::OSC1_LEVEL, 0.0), (ids::NOISE_LEVEL, 1.0)]);
        let x = play(&p, 60);
        assert!(rms(&x) > 0.1);
        // White noise: about half its energy above 12 kHz.
        assert!(
            energy_db_above(&x, 12_000.0) > -6.0,
            "{}",
            energy_db_above(&x, 12_000.0)
        );
    }

    // REQ: ENG-2
    #[test]
    fn lowpass_and_highpass_shape_the_saw() {
        let open = play(&patch(&[]), 36);
        let low = play(&patch(&[(ids::FILTER_CUTOFF, 300.0)]), 36);
        let (e_open, e_low) = (energy_db_above(&open, 3000.0), energy_db_above(&low, 3000.0));
        assert!(e_low < e_open - 30.0, "low-pass: {e_low:.1} vs open {e_open:.1} dB");
        let high = play(&patch(&[(ids::FILTER_TYPE, 2.0), (ids::FILTER_CUTOFF, 3000.0)]), 36);
        assert!(
            energy_db_above(&high, 1000.0) > -3.0,
            "high-pass keeps the top: {}",
            energy_db_above(&high, 1000.0)
        );
    }

    // REQ: ENG-2
    #[test]
    fn resonance_peaks_at_cutoff_and_stays_bounded() {
        let p = patch(&[(ids::FILTER_CUTOFF, 1000.0), (ids::FILTER_RESONANCE, 1.0)]);
        let x = play(&p, 36);
        let peaks = top_peaks(&x, 1);
        assert!((peaks[0].0 - 1000.0).abs() < 70.0, "{peaks:?}"); // the harmonic nearest 1 kHz
        // Full resonance, drive and noise for 2 s: finite and bounded.
        let wild = patch(&[
            (ids::FILTER_RESONANCE, 1.0),
            (ids::FILTER_DRIVE, 1.0),
            (ids::NOISE_LEVEL, 1.0),
            (ids::FILTER_CUTOFF, 500.0),
        ]);
        let y = mono(&render_patch(&wild, &[(0.0, 2.0, 60, 127)], 2.0));
        assert!(y.iter().all(|v| v.is_finite()) && peak(&y) <= 1.0);
    }

    // REQ: ENG-2
    #[test]
    fn full_resonance_is_capped() {
        let mut v = SubVoice::new(1);
        let p = patch(&[(ids::FILTER_RESONANCE, 1.0)]);
        v.control(
            &p,
            &ModValues::new(),
            &VoiceCtx {
                note: 60.0,
                a4_hz: 440.0,
            },
        );
        assert_eq!(v.filter.resonance, super::super::filter::MAX_RESONANCE);
    }

    // REQ: ENG-2, MOD-3
    #[test]
    fn filter_envelope_opens_the_filter() {
        let p = patch(&[
            (ids::FILTER_CUTOFF, 200.0),
            (ids::FILTER_ENV_AMOUNT, 6.0),
            (ids::ENV2_ATTACK, 0.001),
            (ids::ENV2_DECAY, 0.3),
            (ids::ENV2_SUSTAIN, 0.0),
        ]);
        let x = mono(&render_patch(&p, &[(0.0, 2.0, 36, 100)], 1.0));
        let early = energy_db_above(&x[480..480 + 4096], 2000.0);
        let late = energy_db_above(&x[x.len() - 4096..], 2000.0);
        assert!(early > late + 20.0, "early {early:.1} dB, late {late:.1} dB");
    }

    // REQ: ENG-2
    #[test]
    fn key_tracking_moves_the_cutoff() {
        let p = patch(&[(ids::FILTER_KEYTRACK, 1.0), (ids::FILTER_CUTOFF, 1000.0)]);
        let cutoff_at = |note: f32| {
            let mut v = SubVoice::new(1);
            v.control(&p, &ModValues::new(), &VoiceCtx { note, a4_hz: 440.0 });
            v.filter.cutoff_to
        };
        assert!(
            (cutoff_at(72.0) - cutoff_at(60.0) - 1.0).abs() < 1e-4,
            "one octave per 12 notes"
        );
    }

    // REQ: ENG-1
    #[test]
    fn hard_sync_locks_osc2_to_osc1() {
        let p = patch(&[
            (ids::OSC1_LEVEL, 0.0),
            (ids::OSC2_LEVEL, 1.0),
            (ids::OSC2_SEMI, 7.0),
            (ids::OSC2_SYNC, 1.0),
        ]);
        // Osc 2 alone, a fifth up, synced: the output repeats at osc 1's period (220 Hz).
        let x = play(&p, 57);
        let peaks = top_peaks(&x, 8);
        let fundamental = peaks.iter().map(|p| p.0).fold(f32::MAX, f32::min);
        assert!((fundamental - 220.0).abs() < 3.0, "{peaks:?}");
        assert!(x.iter().all(|v| v.is_finite()));
    }

    // REQ: ENG-1
    #[test]
    fn drive_adds_harmonics() {
        let sine = patch(&[(ids::OSC1_SHAPE, 3.0)]);
        let driven = patch(&[(ids::OSC1_SHAPE, 3.0), (ids::FILTER_DRIVE, 1.0)]);
        let (a, b) = (
            energy_db_above(&play(&sine, 57), 400.0),
            energy_db_above(&play(&driven, 57), 400.0),
        );
        assert!(b > a + 20.0, "driven {b:.1} dB vs clean {a:.1} dB");
    }
}

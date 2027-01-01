// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Band-limited oscillator for the subtractive and wavetable engines (SPEC §6.1, REQ ENG-1).

use super::blep::{poly_blamp, poly_blep};
use super::fastmath::{clamp, sin_cycles};
use crate::SAMPLE_RATE;

/// The order matches the `osc1.shape` names: saw, pulse, triangle, sine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Saw,
    Pulse,
    Triangle,
    Sine,
}

impl Shape {
    pub fn from_index(i: u8) -> Option<Self> {
        match i {
            0 => Some(Shape::Saw),
            1 => Some(Shape::Pulse),
            2 => Some(Shape::Triangle),
            3 => Some(Shape::Sine),
            _ => None,
        }
    }
}

/// Phase is kept in 0..1; one sample of output per `tick`.
#[derive(Clone, Copy, Debug)]
pub struct Osc {
    phase: f32,
    inc: f32,
    /// Where the last tick's phase wrapped, as a fraction of a sample after the wrap (for hard sync), or < 0.
    wrapped_at: f32,
}

impl Default for Osc {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc {
    pub const fn new() -> Self {
        Osc {
            phase: 0.0,
            inc: 0.0,
            wrapped_at: -1.0,
        }
    }

    /// Frequency in Hz, clamped to 0..0.45·fs.
    pub fn set_freq(&mut self, hz: f32) {
        self.inc = clamp(hz, 0.0, 0.45 * SAMPLE_RATE) / SAMPLE_RATE;
    }

    pub fn reset(&mut self, phase: f32) {
        self.phase = phase - libm::floorf(phase);
    }

    pub fn phase(&self) -> f32 {
        self.phase
    }

    /// After a `tick`: `Some(fraction)` if the phase wrapped during it (`fraction` = how far into the sample
    /// after the wrap, 0..1), for hard sync.
    pub fn wrapped(&self) -> Option<f32> {
        if self.wrapped_at >= 0.0 {
            Some(self.wrapped_at)
        } else {
            None
        }
    }

    /// The band-limited value at the current phase.
    #[inline]
    pub fn value(&self, shape: Shape, pulse_width: f32) -> f32 {
        let (t, dt) = (self.phase, self.inc);
        match shape {
            Shape::Saw => 2.0 * t - 1.0 - poly_blep(t, dt),
            Shape::Pulse => {
                let pw = clamp(pulse_width, 0.05, 0.95);
                let naive = if t < pw { 1.0 } else { -1.0 };
                let mut t2 = t - pw;
                if t2 < 0.0 {
                    t2 += 1.0;
                }
                naive + poly_blep(t, dt) - poly_blep(t2, dt)
            }
            Shape::Triangle => {
                // +1 at phase 0, −1 at 0.5; the slope changes by +8 at 0.5 and by −8 at 0 (per cycle).
                let naive = 4.0 * (t - 0.5).abs() - 1.0;
                let mut t2 = t + 0.5;
                if t2 >= 1.0 {
                    t2 -= 1.0;
                }
                naive + 4.0 * dt * (poly_blamp(t2, dt) - poly_blamp(t, dt))
            }
            Shape::Sine => sin_cycles(t),
        }
    }

    /// Advance one sample.
    #[inline]
    pub fn advance(&mut self) {
        self.phase += self.inc;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.wrapped_at = if self.inc > 0.0 { self.phase / self.inc } else { 0.0 };
        } else {
            self.wrapped_at = -1.0;
        }
    }

    /// Adds `level` × one block of this oscillator to `out` and advances it: the same samples as `value` then
    /// `advance` per sample, but the shape is chosen once per block and the phase stays in a register (the M0.4
    /// bench measured ~51 cycles per sample per oscillator for the per-sample calls). Not for a sync master: it
    /// doesn't record where the phase wrapped.
    pub fn render_add(&mut self, shape: Shape, pulse_width: f32, level: f32, out: &mut [f32; crate::BLOCK]) {
        /// One loop per shape (generic, so each shape's maths is inlined into its own loop).
        #[inline(always)]
        fn run(out: &mut [f32; crate::BLOCK], mut t: f32, dt: f32, level: f32, f: impl Fn(f32) -> f32) -> f32 {
            for o in out.iter_mut() {
                *o += f(t) * level;
                t += dt;
                if t >= 1.0 {
                    t -= 1.0;
                }
            }
            t
        }
        let (t, dt) = (self.phase, self.inc);
        self.phase = match shape {
            Shape::Saw => run(out, t, dt, level, |t| 2.0 * t - 1.0 - poly_blep(t, dt)),
            Shape::Pulse => {
                let pw = clamp(pulse_width, 0.05, 0.95);
                run(out, t, dt, level, |t| {
                    let naive = if t < pw { 1.0 } else { -1.0 };
                    let mut t2 = t - pw;
                    if t2 < 0.0 {
                        t2 += 1.0;
                    }
                    naive + poly_blep(t, dt) - poly_blep(t2, dt)
                })
            }
            Shape::Triangle => run(out, t, dt, level, |t| {
                let naive = 4.0 * (t - 0.5).abs() - 1.0;
                let mut t2 = t + 0.5;
                if t2 >= 1.0 {
                    t2 -= 1.0;
                }
                naive + 4.0 * dt * (poly_blamp(t2, dt) - poly_blamp(t, dt))
            }),
            Shape::Sine => run(out, t, dt, level, sin_cycles),
        };
        self.wrapped_at = -1.0;
    }

    /// Advance `n` samples at once, for an oscillator that isn't heard (its phase stays where it would have been).
    pub fn skip(&mut self, n: usize) {
        let p = self.phase + self.inc * n as f32;
        self.phase = clamp(p - libm::floorf(p), 0.0, 0.999_999);
        self.wrapped_at = -1.0;
    }

    /// Hard sync: restart this oscillator because the master wrapped `fraction` of a sample ago.
    pub fn sync_to(&mut self, fraction: f32) {
        self.phase = clamp(fraction * self.inc, 0.0, 0.999_999);
    }

    pub fn increment(&self) -> f32 {
        self.inc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BLOCK;
    use crate::dsp::pitch::{cents_between, note_to_hz};
    use crate::testkit::{aliasing_db, peak, pitch_hz};

    fn render(shape: Shape, hz: f32, seconds: f32) -> Vec<f32> {
        let mut o = Osc::new();
        o.set_freq(hz);
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|_| {
                let v = o.value(shape, 0.5);
                o.advance();
                v
            })
            .collect()
    }

    /// The same waveforms without band-limiting, to compare against.
    fn render_naive(shape: Shape, hz: f32, seconds: f32) -> Vec<f32> {
        let inc = hz / SAMPLE_RATE;
        let mut t = 0.0_f32;
        (0..(seconds * SAMPLE_RATE) as usize)
            .map(|_| {
                let v = match shape {
                    Shape::Saw => 2.0 * t - 1.0,
                    Shape::Pulse => {
                        if t < 0.5 {
                            1.0
                        } else {
                            -1.0
                        }
                    }
                    Shape::Triangle => 4.0 * (t - 0.5).abs() - 1.0,
                    Shape::Sine => sin_cycles(t),
                };
                t += inc;
                if t >= 1.0 {
                    t -= 1.0;
                }
                v
            })
            .collect()
    }

    #[test]
    fn render_add_equals_value_and_advance() {
        for shape in [Shape::Saw, Shape::Pulse, Shape::Triangle, Shape::Sine] {
            let (mut a, mut b) = (Osc::new(), Osc::new());
            a.set_freq(2345.6);
            b.set_freq(2345.6);
            for _ in 0..20 {
                let mut out = [0.25; BLOCK];
                b.render_add(shape, 0.3, 0.7, &mut out);
                for o in out.iter() {
                    let expected = 0.25 + a.value(shape, 0.3) * 0.7;
                    a.advance();
                    assert_eq!(*o, expected, "{shape:?}");
                }
            }
        }
    }

    #[test]
    fn skip_lands_where_stepping_would() {
        let (mut stepped, mut skipped) = (Osc::new(), Osc::new());
        stepped.set_freq(1234.5);
        skipped.set_freq(1234.5);
        for _ in 0..100 {
            for _ in 0..BLOCK {
                stepped.advance();
            }
            skipped.skip(BLOCK);
        }
        assert!(
            (stepped.phase() - skipped.phase()).abs() < 1e-4,
            "{} vs {}",
            stepped.phase(),
            skipped.phase()
        );
    }

    // REQ: ENG-1, ENG-9
    #[test]
    fn every_shape_has_the_right_pitch() {
        for shape in [Shape::Saw, Shape::Pulse, Shape::Triangle, Shape::Sine] {
            for note in [24.0_f32, 60.0, 96.0] {
                let hz = note_to_hz(note, 440.0);
                let x = render(shape, hz, 1.0);
                let got = pitch_hz(&x[4800..]).unwrap();
                assert!(cents_between(hz, got).abs() < 1.0, "{shape:?} note {note}: {got} Hz");
            }
        }
    }

    // REQ: ENG-1
    #[test]
    fn band_limiting_reduces_aliasing() {
        // Measured: saw/pulse ≈ −45 dB at every note (naive −13 … −27 dB); triangle ≈ −46 dB.
        for note in [60.0_f32, 84.0, 103.0] {
            // 103 = G7, 3136 Hz: doesn't divide 48 kHz, so aliases fall between the harmonics.
            let f0 = note_to_hz(note, 440.0);
            for shape in [Shape::Saw, Shape::Pulse, Shape::Triangle] {
                let bl = aliasing_db(&render(shape, f0, 0.5), f0);
                assert!(bl < -40.0, "{shape:?} note {note}: aliasing {bl:.1} dB");
            }
        }
        let f0 = note_to_hz(103.0, 440.0);
        for (shape, gain) in [(Shape::Saw, 20.0), (Shape::Pulse, 20.0), (Shape::Triangle, 3.0)] {
            let bl = aliasing_db(&render(shape, f0, 0.5), f0);
            let naive = aliasing_db(&render_naive(shape, f0, 0.5), f0);
            assert!(
                bl < naive - gain,
                "{shape:?}: band-limited {bl:.1} dB vs naive {naive:.1} dB"
            );
        }
    }

    // REQ: ENG-1
    #[test]
    fn levels_stay_in_range() {
        for shape in [Shape::Saw, Shape::Pulse, Shape::Triangle, Shape::Sine] {
            for hz in [20.0_f32, 440.0, 10_000.0, 21_000.0] {
                let x = render(shape, hz, 0.2);
                assert!(x.iter().all(|v| v.is_finite()));
                assert!(peak(&x) <= 1.3, "{shape:?} {hz} Hz: peak {}", peak(&x));
            }
        }
    }

    // REQ: ENG-1
    #[test]
    fn pulse_width_changes_the_duty_cycle() {
        let mut o = Osc::new();
        o.set_freq(100.0);
        let mut high = 0;
        for _ in 0..48_000 {
            if o.value(Shape::Pulse, 0.25) > 0.0 {
                high += 1;
            }
            o.advance();
        }
        assert!((high as f32 / 48_000.0 - 0.25).abs() < 0.01, "{high}");
    }

    // REQ: ENG-1
    #[test]
    fn wrap_reports_the_fraction() {
        let mut o = Osc::new();
        o.set_freq(SAMPLE_RATE / 4.0); // inc 0.25
        o.reset(0.9);
        o.advance(); // 1.15 → 0.15: 0.6 of a sample after the wrap
        assert!((o.wrapped().unwrap() - 0.6).abs() < 1e-5);
        o.advance();
        assert_eq!(o.wrapped(), None);
    }
}

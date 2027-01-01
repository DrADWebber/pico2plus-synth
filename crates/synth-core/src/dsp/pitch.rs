// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pitch helpers: MIDI note numbers, frequencies and cents.

/// Default concert pitch for A4 (MIDI note 69), in Hz.
pub const A4_DEFAULT_HZ: f32 = 440.0;
/// Lowest and highest allowed A4 tuning, in Hz (REQ ENG-9).
pub const A4_MIN_HZ: f32 = 415.0;
pub const A4_MAX_HZ: f32 = 466.0;

/// Frequency in Hz of a (possibly fractional) MIDI note, with A4 = `a4_hz`.
///
/// `note` may be fractional so that pitch bend, glide and fine tune can be added in semitones first.
/// `a4_hz` is clamped to `A4_MIN_HZ..=A4_MAX_HZ`.
pub fn note_to_hz(note: f32, a4_hz: f32) -> f32 {
    let a4 = a4_hz.clamp(A4_MIN_HZ, A4_MAX_HZ);
    a4 * super::fastmath::exp2((note - 69.0) / 12.0)
}

/// Interval in cents from frequency `from_hz` to `to_hz` (positive when `to_hz` is higher).
pub fn cents_between(from_hz: f32, to_hz: f32) -> f32 {
    1200.0 * libm::log2f(to_hz / from_hz)
}

/// Phase increment per sample (in cycles, 0..1) for a frequency in Hz at `sample_rate`.
pub fn phase_increment(hz: f32, sample_rate: f32) -> f32 {
    hz / sample_rate
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: ENG-9
    #[test]
    fn a4_is_440_hz_by_default() {
        assert!((note_to_hz(69.0, A4_DEFAULT_HZ) - 440.0).abs() < 1e-3);
    }

    // REQ: ENG-9
    #[test]
    fn known_notes_are_within_a_tenth_of_a_cent() {
        // (MIDI note, reference frequency in Hz for A4 = 440 Hz)
        let cases = [
            (21.0, 27.5),
            (36.0, 65.40639),
            (60.0, 261.62558),
            (96.0, 2093.0045),
            (108.0, 4186.009),
        ];
        for (note, hz) in cases {
            let got = note_to_hz(note, A4_DEFAULT_HZ);
            let error = cents_between(hz, got).abs();
            assert!(
                error < 0.1,
                "note {note}: got {got} Hz, want {hz} Hz ({error} cents off)"
            );
        }
    }

    // REQ: ENG-9
    #[test]
    fn every_semitone_step_is_100_cents_across_the_midi_range() {
        for n in 0..127 {
            let low = note_to_hz(n as f32, A4_DEFAULT_HZ);
            let high = note_to_hz((n + 1) as f32, A4_DEFAULT_HZ);
            let step = cents_between(low, high);
            assert!((step - 100.0).abs() < 1.0, "note {n}: step is {step} cents");
        }
    }

    // REQ: ENG-9
    #[test]
    fn a4_tuning_follows_the_setting_and_is_clamped() {
        assert!((note_to_hz(69.0, 432.0) - 432.0).abs() < 1e-3);
        assert!((note_to_hz(69.0, 100.0) - A4_MIN_HZ).abs() < 1e-3);
        assert!((note_to_hz(69.0, 1000.0) - A4_MAX_HZ).abs() < 1e-3);
    }

    #[test]
    fn phase_increment_of_a_quarter_sample_rate_is_a_quarter() {
        assert!((phase_increment(12_000.0, crate::SAMPLE_RATE) - 0.25).abs() < 1e-7);
    }
}

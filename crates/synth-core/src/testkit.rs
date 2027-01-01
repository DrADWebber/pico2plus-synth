// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Test helpers: measure rendered sound (SPEC §12.1, DECISIONS D-11). Test-only, so `std` is allowed.

use crate::SAMPLE_RATE;

pub fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

pub fn dc(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    x.iter().sum::<f32>() / x.len() as f32
}

/// Largest jump between neighbouring samples (finds clicks).
pub fn max_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

/// 20·log10(x), or −200 for x ≤ 1e-10.
pub fn db(x: f32) -> f32 {
    if x <= 1e-10 { -200.0 } else { 20.0 * x.log10() }
}

/// Panics with the index of the first NaN or infinity.
pub fn assert_finite(x: &[f32]) {
    if let Some(i) = x.iter().position(|v| !v.is_finite()) {
        panic!("sample {i} is {}", x[i]);
    }
}

/// Frequency from rising zero crossings (linearly interpolated), after removing DC. `None` below 3 crossings.
pub fn pitch_hz(x: &[f32]) -> Option<f32> {
    let offset = dc(x);
    let mut crossings: Vec<f32> = Vec::new();
    for (i, w) in x.windows(2).enumerate() {
        let (a, b) = (w[0] - offset, w[1] - offset);
        if a < 0.0 && b >= 0.0 {
            crossings.push(i as f32 + a / (a - b));
        }
    }
    // Skip the first crossing (the start may be a transient).
    let c = crossings.get(1..)?;
    if c.len() < 2 {
        return None;
    }
    let periods = (c.len() - 1) as f32;
    let seconds = (c[c.len() - 1] - c[0]) / SAMPLE_RATE;
    Some(periods / seconds)
}

/// Magnitudes (N/2 + 1 bins) of a Hann-windowed radix-2 FFT of the first N samples (N = largest power of two
/// ≤ len, at most 16384).
pub fn fft_magnitudes(x: &[f32]) -> Vec<f32> {
    let mut n = 1;
    while n * 2 <= x.len().min(16384) {
        n *= 2;
    }
    let mut re: Vec<f32> = x[..n]
        .iter()
        .enumerate()
        .map(|(i, v)| v * (0.5 - 0.5 * (core::f32::consts::TAU * i as f32 / n as f32).cos()))
        .collect();
    let mut im = vec![0.0_f32; n];
    // Bit-reversal permutation.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // Butterflies.
    let mut len = 2;
    while len <= n {
        let angle = -core::f32::consts::TAU / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = ((angle * k as f32).cos(), (angle * k as f32).sin());
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len *= 2;
    }
    (0..=n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect()
}

fn bin_hz(bins: usize) -> f32 {
    // bins = N/2 + 1
    SAMPLE_RATE / (2 * (bins - 1)) as f32
}

/// 10·log10(energy above `hz` / total energy).
pub fn energy_db_above(x: &[f32], hz: f32) -> f32 {
    let m = fft_magnitudes(x);
    let step = bin_hz(m.len());
    let total: f32 = m.iter().map(|v| v * v).sum();
    let above: f32 = m
        .iter()
        .enumerate()
        .filter(|(k, _)| *k as f32 * step > hz)
        .map(|(_, v)| v * v)
        .sum();
    10.0 * (above.max(1e-30) / total.max(1e-30)).log10()
}

/// Energy below 10 kHz that is not a harmonic of `f0`, in dB relative to the energy of all the harmonics
/// (aliasing). (Relative to all harmonics, not the fundamental alone: some wavetables have almost no fundamental.)
/// Aliases above 10 kHz are left out: 2-point PolyBLEP leaves most of its residue near Nyquist, where it is hard to
/// hear, and counting it would hide the improvement in the audible band (SPEC §12.2).
pub fn aliasing_db(x: &[f32], f0: f32) -> f32 {
    let m = fft_magnitudes(x);
    let bin = bin_hz(m.len());
    let near_harmonic = |k: usize| {
        let f = k as f32 * bin;
        let h = (f / f0).round();
        h >= 1.0 && (f - h * f0).abs() <= 4.0 * bin
    };
    let harmonics: f32 = (0..m.len()).filter(|&k| near_harmonic(k)).map(|k| m[k] * m[k]).sum();
    let other: f32 = (0..m.len())
        .filter(|&k| k as f32 * bin > 30.0 && (k as f32 * bin) < 10_000.0 && !near_harmonic(k))
        .map(|k| m[k] * m[k])
        .sum();
    10.0 * (other.max(1e-30) / harmonics.max(1e-30)).log10()
}

/// The `n` largest spectral peaks as (Hz, dB relative to the largest), largest first.
pub fn top_peaks(x: &[f32], n: usize) -> Vec<(f32, f32)> {
    let m = fft_magnitudes(x);
    let step = bin_hz(m.len());
    let mut maxima: Vec<usize> = (1..m.len() - 1)
        .filter(|&k| m[k] > m[k - 1] && m[k] >= m[k + 1])
        .collect();
    maxima.sort_by(|&a, &b| m[b].total_cmp(&m[a]));
    let mut kept: Vec<usize> = Vec::new();
    for k in maxima {
        if kept.iter().all(|&j| j.abs_diff(k) >= 3) {
            kept.push(k);
        }
        if kept.len() == n {
            break;
        }
    }
    let top = kept.first().map(|&k| m[k]).unwrap_or(1.0);
    kept.iter()
        .map(|&k| {
            // Parabolic interpolation on the log magnitudes.
            let (a, b, c) = (db(m[k - 1]), db(m[k]), db(m[k + 1]));
            let denom = a - 2.0 * b + c;
            let shift = if denom.abs() > 1e-12 {
                0.5 * (a - c) / denom
            } else {
                0.0
            };
            ((k as f32 + shift) * step, db(m[k] / top))
        })
        .collect()
}

/// Time (s) for the 10 ms RMS envelope to fall `db` (negative) below its loudest window, measured between window
/// centres and interpolated in dB between the last window above and the first window below. `None` if it never does.
pub fn decay_time(x: &[f32], db_drop: f32) -> Option<f32> {
    let w = (0.01 * SAMPLE_RATE) as usize;
    let levels: Vec<f32> = x.chunks_exact(w).map(|c| db(rms(c))).collect();
    let (loudest, &top) = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let target = top + db_drop;
    let k = (loudest + 1..levels.len()).find(|&k| levels[k] <= target)?;
    let (prev, next) = (levels[k - 1], levels[k]);
    let frac = if prev > next {
        (prev - target) / (prev - next)
    } else {
        1.0
    };
    Some(((k - 1 - loudest) as f32 + frac) * 0.01)
}

pub fn left(s: &[(f32, f32)]) -> Vec<f32> {
    s.iter().map(|f| f.0).collect()
}

pub fn right(s: &[(f32, f32)]) -> Vec<f32> {
    s.iter().map(|f| f.1).collect()
}

pub fn mono(s: &[(f32, f32)]) -> Vec<f32> {
    s.iter().map(|f| 0.5 * (f.0 + f.1)).collect()
}

/// A sine test signal. The phase is a 32-bit fixed-point fraction of a cycle (wraps by itself), so it doesn't
/// drift the way an `f32` accumulator does at low frequencies.
pub fn sine(hz: f32, amp: f32, seconds: f32) -> Vec<f32> {
    let inc = (hz / SAMPLE_RATE * 4_294_967_296.0) as u32;
    let mut phase = 0u32;
    (0..(seconds * SAMPLE_RATE) as usize)
        .map(|_| {
            let v = amp * (core::f32::consts::TAU * (phase as f32 / 4_294_967_296.0)).sin();
            phase = phase.wrapping_add(inc);
            v
        })
        .collect()
}

/// Renders `patch` on part 0 of a new `Synth`. Notes are `(start_s, length_s, note, velocity)`, sent as
/// `Target::Part(0)` events at the start of the block that contains their time.
pub fn render_patch(patch: &crate::patch::Patch, notes: &[(f32, f32, u8, u8)], seconds: f32) -> Vec<(f32, f32)> {
    use crate::BLOCK;
    use crate::event::{Event, EventKind, Target};
    let mut synth = crate::synth::Synth::new();
    synth.load_patch(0, patch);
    let block_of = |t: f32| (t * SAMPLE_RATE) as usize / BLOCK;
    let mut out = Vec::new();
    for b in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
        for &(start, length, note, velocity) in notes {
            if block_of(start) == b {
                synth.handle_event(&Event::now(EventKind::NoteOn {
                    to: Target::Part(0),
                    note,
                    velocity,
                }));
            }
            if block_of(start + length) == b {
                synth.handle_event(&Event::now(EventKind::NoteOff {
                    to: Target::Part(0),
                    note,
                    velocity: 0,
                }));
            }
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.process_block(&mut l, &mut r);
        out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::pitch::cents_between;

    #[test]
    fn rms_peak_dc_of_known_signals() {
        let s = sine(1000.0, 1.0, 0.5);
        assert!((rms(&s) - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.001);
        assert!((peak(&s) - 1.0).abs() < 0.001);
        assert!((dc(&[0.25; 100]) - 0.25).abs() < 1e-6);
        assert_eq!(db(1.0), 0.0);
        assert_eq!(db(0.0), -200.0);
    }

    #[test]
    fn max_step_finds_a_click() {
        let mut s = sine(100.0, 0.5, 0.1);
        let before = max_step(&s);
        let jump = 1.0 - s[1000];
        s[1000] = 1.0;
        assert!(before < 0.01);
        assert!((max_step(&s) - jump).abs() < 0.01);
    }

    // REQ: ENG-9
    #[test]
    fn pitch_of_sines() {
        for hz in [30.0_f32, 440.0, 1000.5, 5000.0] {
            let got = pitch_hz(&sine(hz, 0.8, 0.5)).unwrap();
            // Interpolated crossings are far better than the 0.1 cent the task asks for; 0.01 cent also proves the
            // interpolation is there (whole-sample crossings alone stay within 0.1 cent over 0.5 s).
            assert!(cents_between(hz, got).abs() < 0.01, "{hz} Hz: got {got}");
        }
    }

    #[test]
    fn pitch_ignores_dc() {
        let s: Vec<f32> = sine(440.0, 0.3, 0.5).iter().map(|v| v + 0.5).collect();
        assert!(cents_between(440.0, pitch_hz(&s).unwrap()).abs() < 0.1);
    }

    #[test]
    fn pitch_none_for_silence() {
        assert_eq!(pitch_hz(&[0.0; 48_000]), None);
    }

    #[test]
    fn fft_peak_at_sine_frequency() {
        let p = top_peaks(&sine(1000.0, 1.0, 0.5), 1);
        assert!((p[0].0 - 1000.0).abs() < 2.0, "{p:?}");
        assert_eq!(p[0].1, 0.0);
    }

    #[test]
    fn energy_above_measures_a_small_partial() {
        let a = sine(1000.0, 1.0, 0.5);
        let b = sine(10_000.0, 0.001, 0.5);
        let s: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x + y).collect();
        let e = energy_db_above(&s, 5000.0);
        assert!((e + 60.0).abs() < 1.0, "{e} dB");
    }

    #[test]
    fn decay_time_of_exponential() {
        // −60 dB in 0.5 s = a factor of 1000.
        let s: Vec<f32> = sine(1000.0, 1.0, 1.0)
            .iter()
            .enumerate()
            .map(|(i, v)| v * 1000f32.powf(-(i as f32) / (0.5 * SAMPLE_RATE)))
            .collect();
        let t = decay_time(&s, -60.0).unwrap();
        assert!((t - 0.5).abs() < 0.01, "{t} s");
        assert_eq!(decay_time(&sine(1000.0, 1.0, 0.5), -60.0), None);
    }

    #[test]
    #[should_panic(expected = "sample 3")]
    fn assert_finite_panics_on_nan() {
        assert_finite(&[0.0, 0.1, 0.2, f32::NAN]);
    }

    #[test]
    fn stereo_helpers() {
        let s = [(1.0, 0.0), (0.5, 0.5)];
        assert_eq!(left(&s), vec![1.0, 0.5]);
        assert_eq!(right(&s), vec![0.0, 0.5]);
        assert_eq!(mono(&s), vec![0.5, 0.5]);
    }
}

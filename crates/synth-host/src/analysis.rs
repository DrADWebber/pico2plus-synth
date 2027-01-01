// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host analyze`: levels, pitch and spectral peaks of a WAV file (SPEC §11.1).
//!
//! These are host copies of the synth-core testkit functions (which are test-only), with a sample-rate argument.

use std::path::Path;

pub fn rms(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / x.len() as f64).sqrt() as f32
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

pub fn dc(x: &[f32]) -> f32 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| f64::from(v)).sum::<f64>() / x.len() as f64) as f32
}

/// Level in dBFS with two decimals, or `-inf` for silence.
pub fn dbfs(x: f32) -> String {
    if x <= 0.0 {
        "-inf".to_string()
    } else {
        format!("{:.2}", 20.0 * x.log10())
    }
}

/// Frequency from rising zero crossings (interpolated), after removing DC; `None` below 3 crossings.
pub fn pitch_hz(x: &[f32], sample_rate: f32) -> Option<f32> {
    let offset = f64::from(dc(x));
    let mut crossings: Vec<f64> = Vec::new();
    for (i, w) in x.windows(2).enumerate() {
        let (a, b) = (f64::from(w[0]) - offset, f64::from(w[1]) - offset);
        if a < 0.0 && b >= 0.0 {
            crossings.push(i as f64 + a / (a - b));
        }
    }
    let c = crossings.get(1..)?;
    if c.len() < 2 {
        return None;
    }
    let seconds = (c[c.len() - 1] - c[0]) / f64::from(sample_rate);
    Some(((c.len() - 1) as f64 / seconds) as f32)
}

/// MIDI note number → name (60 = C4).
pub fn note_name(midi: i32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
}

/// The nearest note to `hz` (A4 = 440 Hz) and the cents from it.
pub fn nearest_note(hz: f32) -> (i32, f32) {
    let n = 69.0 + 12.0 * (f64::from(hz) / 440.0).log2();
    let midi = n.round();
    (midi as i32, ((n - midi) * 100.0) as f32)
}

/// Magnitudes of a Hann-windowed FFT of the first N samples (N = largest power of two ≤ len, at most 65536).
fn fft_magnitudes(x: &[f32]) -> Vec<f64> {
    let mut n = 1;
    while n * 2 <= x.len().min(65536) {
        n *= 2;
    }
    if n < 4 {
        return Vec::new();
    }
    let tau = std::f64::consts::TAU;
    let mut re: Vec<f64> = x[..n]
        .iter()
        .enumerate()
        .map(|(i, &v)| f64::from(v) * (0.5 - 0.5 * (tau * i as f64 / n as f64).cos()))
        .collect();
    let mut im = vec![0.0; n];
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
    let mut len = 2;
    while len <= n {
        let angle = -tau / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = ((angle * k as f64).cos(), (angle * k as f64).sin());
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

/// The `n` largest spectral peaks as (Hz, dB relative to the largest), largest first.
pub fn top_peaks(x: &[f32], sample_rate: f32, n: usize) -> Vec<(f32, f32)> {
    let m = fft_magnitudes(x);
    if m.len() < 3 {
        return Vec::new();
    }
    let step = f64::from(sample_rate) / (2 * (m.len() - 1)) as f64;
    let db = |v: f64| if v <= 1e-12 { -240.0 } else { 20.0 * v.log10() };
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
    let top = kept.first().map_or(1.0, |&k| m[k]);
    kept.iter()
        .map(|&k| {
            let (a, b, c) = (db(m[k - 1]), db(m[k]), db(m[k + 1]));
            let denom = a - 2.0 * b + c;
            let shift = if denom.abs() > 1e-12 {
                0.5 * (a - c) / denom
            } else {
                0.0
            };
            (((k as f64 + shift) * step) as f32, db(m[k] / top) as f32)
        })
        .collect()
}

/// The report for one channel, one value per line.
pub fn report(x: &[f32], sample_rate: f32) -> String {
    let (pk, r) = (peak(x), rms(x));
    let crest = if pk > 0.0 && r > 0.0 {
        format!("{:.2} dB", 20.0 * (pk / r).log10())
    } else {
        "-".to_string()
    };
    let pitch = match pitch_hz(x, sample_rate) {
        Some(hz) => {
            let (note, cents) = nearest_note(hz);
            format!("{hz:.2} Hz ({} {:+.0} cents)", note_name(note), cents)
        }
        None => "none".to_string(),
    };
    let peaks: Vec<String> = top_peaks(x, sample_rate, 5)
        .iter()
        .map(|(hz, db)| format!("{hz:.1} Hz ({db:.1} dB)"))
        .collect();
    format!(
        "  peak: {} dBFS\n  RMS: {} dBFS\n  DC: {:.6}\n  crest factor: {crest}\n  pitch: {pitch}\n  peaks: {}\n",
        dbfs(pk),
        dbfs(r),
        dc(x),
        if peaks.is_empty() {
            "none".to_string()
        } else {
            peaks.join(", ")
        }
    )
}

/// `synth-host analyze <file.wav>`
pub fn run(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: synth-host analyze <file.wav>".to_string());
    };
    let (channels, sample_rate) = read_wav(Path::new(path))?;
    let frames = channels.first().map_or(0, Vec::len);
    println!("{path}");
    println!(
        "  frames: {frames}\n  seconds: {:.3}\n  sample rate: {sample_rate}",
        frames as f32 / sample_rate as f32
    );
    let names: &[&str] = if channels.len() == 2 { &["left", "right"] } else { &[] };
    for (i, ch) in channels.iter().enumerate() {
        let name = names
            .get(i)
            .map_or_else(|| format!("channel {}", i + 1), |n| n.to_string());
        print!("{name}:\n{}", report(ch, sample_rate as f32));
    }
    Ok(())
}

/// One `Vec<f32>` per channel (−1..1), and the sample rate. 16-bit integer or 32-bit float only.
fn read_wav(path: &Path) -> Result<(Vec<Vec<f32>>, u32), String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let spec = reader.spec();
    let interleaved: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(|v| f32::from(v) / 32768.0))
            .collect::<Result<_, _>>(),
        (hound::SampleFormat::Float, 32) => reader.samples::<f32>().collect::<Result<_, _>>(),
        (format, bits) => {
            return Err(format!(
                "unsupported WAV format: {bits}-bit {format:?} (need 16-bit int or 32-bit float)"
            ));
        }
    }
    .map_err(|e| format!("cannot read samples: {e}"))?;
    let n = usize::from(spec.channels.max(1));
    let channels = (0..n)
        .map(|c| interleaved.iter().skip(c).step_by(n).copied().collect())
        .collect();
    Ok((channels, spec.sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, amp: f32, seconds: f32, sample_rate: f32) -> Vec<f32> {
        (0..(seconds * sample_rate) as usize)
            .map(|i| amp * (std::f64::consts::TAU * f64::from(hz) * i as f64 / f64::from(sample_rate)).sin() as f32)
            .collect()
    }

    #[test]
    fn note_names() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(69), "A4");
        assert_eq!(note_name(61), "C#4");
        assert_eq!(note_name(0), "C-1");
        assert_eq!(note_name(127), "G9");
    }

    // REQ: DEV-2
    #[test]
    fn analyses_a_sine() {
        let x = sine(440.0, 0.5, 0.5, 48_000.0);
        let pk = 20.0 * peak(&x).log10();
        let r = 20.0 * rms(&x).log10();
        assert!((pk + 6.02).abs() < 0.05, "peak {pk}");
        assert!((r + 9.03).abs() < 0.05, "RMS {r}");
        assert!((pk - r - 3.01).abs() < 0.05);
        let hz = pitch_hz(&x, 48_000.0).unwrap();
        assert!((hz - 440.0).abs() < 0.01, "{hz}");
        assert!(report(&x, 48_000.0).contains("A4 +0 cents"));
        assert!((top_peaks(&x, 48_000.0, 1)[0].0 - 440.0).abs() < 3.0);
    }

    // REQ: DEV-2
    #[test]
    fn analyses_at_44100() {
        let x = sine(440.0, 0.5, 0.5, 44_100.0);
        assert!((pitch_hz(&x, 44_100.0).unwrap() - 440.0).abs() < 0.01);
        assert!((top_peaks(&x, 44_100.0, 1)[0].0 - 440.0).abs() < 3.0);
    }

    // REQ: DEV-2
    #[test]
    fn silence_is_minus_inf_and_no_pitch() {
        let x = vec![0.0; 4800];
        let r = report(&x, 48_000.0);
        assert!(r.contains("peak: -inf dBFS") && r.contains("RMS: -inf dBFS"), "{r}");
        assert!(r.contains("pitch: none"));
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs `synth-host render scenes/smoke.toml` and checks the WAV (REQ DEV-2).

use std::process::Command;

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

// REQ: DEV-2
#[test]
fn render_smoke() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let out = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("smoke.wav");
    let status = Command::new(env!("CARGO_BIN_EXE_synth-host"))
        .current_dir(root)
        .args(["render", "scenes/smoke.toml", "-o"])
        .arg(&out)
        .status()
        .expect("run synth-host");
    assert!(status.success());

    let mut reader = hound::WavReader::open(&out).expect("read the WAV");
    let spec = reader.spec();
    assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (2, 48_000, 16));
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| f32::from(s.unwrap()) / 32768.0)
        .collect();
    assert_eq!(samples.len(), 2 * 96_000);
    let first_second = &samples[..2 * 48_000];
    let tail = &samples[2 * (96_000 - 9_600)..];
    assert!(rms(first_second) > 0.01, "first second RMS {}", rms(first_second));
    assert!(samples.iter().all(|s| s.abs() <= 1.0));
    // The notes end at 1.0 s and 1.5 s with a 0.3 s release, so the last 0.2 s is nearly silent.
    assert!(
        rms(tail) < rms(first_second) * 0.1,
        "tail {} vs {}",
        rms(tail),
        rms(first_second)
    );
}

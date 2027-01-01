// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs `synth-host analyze` on a WAV written here (REQ DEV-2).

use std::process::Command;

// REQ: DEV-2
#[test]
fn analyze_prints_the_note() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("a440.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..22_050 {
        let v = (std::f64::consts::TAU * 440.0 * f64::from(i) / 44_100.0).sin() * 0.5;
        w.write_sample((v * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_synth-host"))
        .arg("analyze")
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("A4"), "{text}");
    assert!(text.contains("sample rate: 44100"), "{text}");
}

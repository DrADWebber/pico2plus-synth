// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every factory patch loads, and a short phrase on it is finite, audible and not clipped (REQ PAT-5).

use std::process::Command;

// REQ: PAT-5
#[test]
fn every_factory_patch_renders() {
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let tmp = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut patches: Vec<_> = std::fs::read_dir(root.join("patches/factory"))
        .expect("patches/factory exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    patches.sort();
    assert!(patches.len() >= 8, "{} factory patches", patches.len());
    for patch in patches {
        let rel = patch.strip_prefix(root).unwrap().display().to_string();
        let scene = tmp.join("factory_scene.toml");
        std::fs::write(
            &scene,
            format!(
                "seconds = 3.0\n[parts.1]\npatch = \"{rel}\"\nchannel = 1\n\
                 [[events]]\nat = 0.0\nnote = {{ part = 1, key = 48, velocity = 100, length = 1.5 }}\n\
                 [[events]]\nat = 0.5\nnote = {{ part = 1, key = 55, velocity = 90, length = 1.0 }}\n\
                 [[events]]\nat = 1.0\nnote = {{ part = 1, key = 64, velocity = 110, length = 0.8 }}\n"
            ),
        )
        .unwrap();
        let wav = tmp.join("factory.wav");
        let out = Command::new(env!("CARGO_BIN_EXE_synth-host"))
            .current_dir(root)
            .args(["render"])
            .arg(&scene)
            .arg("-o")
            .arg(&wav)
            .output()
            .unwrap();
        assert!(out.status.success(), "{rel}: {}", String::from_utf8_lossy(&out.stderr));
        let mut reader = hound::WavReader::open(&wav).unwrap();
        let x: Vec<f32> = reader
            .samples::<i16>()
            .map(|s| f32::from(s.unwrap()) / 32768.0)
            .collect();
        let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let peak = x.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(rms > 0.005, "{rel}: too quiet (RMS {rms})");
        assert!(peak < 0.999, "{rel}: reaches the clip (peak {peak})");
    }
}

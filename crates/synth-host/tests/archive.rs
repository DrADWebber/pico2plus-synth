// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host ls-archive` and `synth-host midi song.zip:inner.mid` on archives built here (REQ UI-10).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use synth_core::fs::archive::crc32;

/// A type 0 MIDI file: one note, half a second.
fn midi_file() -> Vec<u8> {
    let track = [
        0x00, 0x90, 60, 100, // note on
        0x60, 0x80, 60, 0, // 96 ticks later, note off
        0x00, 0xFF, 0x2F, 0x00, // end of track
    ];
    let mut f = b"MThd".to_vec();
    f.extend(6u32.to_be_bytes());
    f.extend(0u16.to_be_bytes());
    f.extend(1u16.to_be_bytes());
    f.extend(96u16.to_be_bytes());
    f.extend(b"MTrk");
    f.extend((track.len() as u32).to_be_bytes());
    f.extend(track);
    f
}

/// A zip with stored entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let mut fields = Vec::new();
        fields.extend(0u16.to_le_bytes()); // flags
        fields.extend(0u16.to_le_bytes()); // stored
        fields.extend(0u32.to_le_bytes()); // time, date
        fields.extend(crc32(data).to_le_bytes());
        fields.extend((data.len() as u32).to_le_bytes());
        fields.extend((data.len() as u32).to_le_bytes());
        fields.extend((name.len() as u16).to_le_bytes());
        fields.extend(0u16.to_le_bytes()); // extra
        out.extend(b"PK\x03\x04\x14\x00");
        out.extend(&fields);
        out.extend(name.as_bytes());
        out.extend(*data);
        cd.extend(b"PK\x01\x02\x14\x00\x14\x00");
        cd.extend(&fields);
        cd.extend([0u8; 10]); // comment length, disk, attributes
        cd.extend(offset.to_le_bytes());
        cd.extend(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend(&cd);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((cd.len() as u32).to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// A one-file tar, gzipped with a stored deflate block.
fn tar_gz(name: &str, data: &[u8]) -> Vec<u8> {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[124..136].copy_from_slice(format!("{:011o}\0", data.len()).as_bytes());
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut tar = h.to_vec();
    tar.extend(data);
    tar.resize(tar.len().div_ceil(512) * 512 + 1024, 0);

    let mut gz = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 3];
    gz.push(1); // final block, stored
    gz.extend((tar.len() as u16).to_le_bytes());
    gz.extend((!(tar.len() as u16)).to_le_bytes());
    gz.extend(&tar);
    gz.extend(crc32(&tar).to_le_bytes());
    gz.extend((tar.len() as u32).to_le_bytes());
    gz
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_synth-host"))
        .args(args)
        .output()
        .expect("run synth-host")
}

fn tmp(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

// REQ: UI-10
#[test]
fn ls_archive_and_play_from_inside_an_archive() {
    let midi = midi_file();
    let zip_path = tmp("songs.zip");
    std::fs::write(&zip_path, zip(&[("readme.txt", b"hello"), ("dir/tune.mid", &midi)])).unwrap();
    let zip_s = zip_path.to_str().unwrap();

    let out = run(&["ls-archive", zip_s]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Zip"), "{text}");
    assert!(
        text.contains("dir/tune.mid") && text.contains("readme.txt") && text.contains("2 files"),
        "{text}"
    );

    let wav = tmp("from-zip.wav");
    let out = run(&["midi", &format!("{zip_s}:dir/tune.mid"), "-o", wav.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let samples = hound::WavReader::open(&wav).unwrap().samples::<i16>().count();
    assert!(samples > 0);

    // `archive:` plays the first playable file.
    let out = run(&["midi", &format!("{zip_s}:")]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("playing dir/tune.mid"));

    let out = run(&["midi", &format!("{zip_s}:nope.mid")]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no such file in archive"));

    let tgz_path = tmp("songs.tgz");
    std::fs::write(&tgz_path, tar_gz("t.mid", &midi)).unwrap();
    let tgz_s = tgz_path.to_str().unwrap();
    let out = run(&["ls-archive", tgz_s]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("TarGz") && text.contains("t.mid"), "{text}");
    let out = run(&["midi", &format!("{tgz_s}:t.mid")]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

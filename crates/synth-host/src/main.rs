// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host`: the PC side of pico2plus-synth (SPEC §11).
//!
//! Commands:
//!   synth-host tone <midi-note> <seconds> -o <out.wav>    a sine at that note, to check the WAV path
//!   synth-host params [-o <path>]                         write docs/PARAMS.md from the parameter table
//!   synth-host render <scene.toml> -o <out.wav>           render a scene (SPEC §11.2) to a 16-bit WAV
//!   synth-host analyze <file.wav>                         pitch, levels and spectral peaks of a WAV
//!   synth-host uf2 <firmware.elf> -o <out.uf2> [--abs-block] [--sounds <blob>]   firmware ELF → RP2350 UF2, with
//!                                                         size report (`--sounds`: the built-in sounds, M10.7)
//!   synth-host sounds build|check|info …                 the built-in sounds' blob (PLAN M10.7, SPEC §16.14)
//!   synth-host make-assets                                firmware/assets/factory.bin from patches/factory/,
//!                                                         firmware/assets/drums.json from patterns/factory/ (§16.6),
//!                                                         and firmware/assets/wavetables.bin (SPEC §6.4)
//!   synth-host sysex <patch.toml> -o <out.syx> [--part N | --store BANK SLOT]   a patch as SysEx
//!   synth-host gen "<id>" [-o out.wav] [--midi out.mid] [--bars N] [--tracks N] [--hash] [--events out.txt]
//!                                                         a generated track (SPEC §13.11.3)
//!   synth-host midi <file.mid> [-o out.wav]              a Standard MIDI File through the synth (PLAN M8.2)
//!   synth-host mod <file.mod> [-o out.wav]               a ProTracker module, one pass (PLAN M8.4)
//!   synth-host sid <file.sid> [--song N] [--seconds S] [--model 6581|8580] [--mute 1,2,3] [--gain G] [-o out.wav]
//!                                                       a C64 SID tune (PLAN M8.6)
//!   synth-host gen "<id>" --sid [--chips 1|2] [--model 6581|8580] -o out.wav   a generated track in the SID set
//!   synth-host sid-midi <file.mid> [--chips 1|2] [--model 6581|8580] [-o out.wav]   a MIDI file on the SID (M9.3)
//!   synth-host mp3 <file.mp3> [-o out.wav]               an MP3 file, resampled to 48 kHz (PLAN M8.7)
//!   synth-host audio <file.ogg|.m4a|.flac|.wav|.aif> [-o out.wav]  (or `ogg`) the file, resampled to 48 kHz (PLAN M8.27)
//!   synth-host sf2 <font.sf2|.sf3> <file.mid> [-o out.wav]  a MIDI file through a SoundFont (PLAN M8.9, SF3 M8.10)
//!   synth-host ls-archive <file.zip|.tar.gz|.tgz|.gz>    the files in an archive (PLAN M8.20)
//!   synth-host kits <zip or folder>… -o <dir> [--check]   drum kits in sample packs → kit maps (SPEC §16.10)
//!   synth-host render (--kit <map.json> [--kits DIR] | --patch <drum patch>) --bank <bank.json> [--pattern N |
//!       --chain N] [--bars B] [--bpm X] [--swing %] -o out.wav   drum machine patterns through a kit (SPEC §16.10)
//!   synth-host board <target | board> [--shields a,b] [--mods m1,m2] [--needs n1,n2] [--root DIR] [-o DIR]
//!                                                       check a board + shields, write out/board/<target>/ (M10.1)
//!   synth-host board --firmware [--root DIR]            check every target, rewrite firmware/memory.x,
//!                                                       firmware/src/boards/generated/ and Cargo.toml's features
//!
//! `midi`, `mod` and `sid` also take a file inside an archive: `songs.zip:dir/song.mod` (`songs.zip:` plays the
//! first playable file in it).
//!
//! Planned (PLAN): bench.

mod analysis;
mod archive;
mod assets;
mod board;
mod generate;
mod kit_play;
mod kits;
mod midi_play;
mod mod_play;
mod mp3_play;
mod ogg_play;
mod params_doc;
mod patch_toml;
mod scene;
mod sf2_play;
mod sid_play;
mod smf;
mod sounds;
mod uf2;
mod wav;

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;

use synth_core::SAMPLE_RATE;
use synth_core::dsp::pitch::{A4_DEFAULT_HZ, note_to_hz, phase_increment};

const USAGE: &str = "usage:
  synth-host tone <midi-note> <seconds> -o <out.wav>
  synth-host params [-o <path>]
  synth-host render <scene.toml> -o <out.wav>
  synth-host render (--kit <map.json> [--kits DIR] | --patch <drum patch>) --bank <bank.json> [--pattern N | --chain N] [--bars B] [--bpm X] [--swing %] -o <out.wav>
  synth-host kits <zip or folder>... -o <dir> [--check]
  synth-host analyze <file.wav>
  synth-host uf2 <firmware.elf> -o <out.uf2> [--abs-block] [--sounds <blob>]
  synth-host sounds build --font <font.sf3> --kit <map.json>... [--kits DIR] [--rate half|full] [--credits FILE] -o <blob>
  synth-host sounds check <font.sf2> <font.sf3>
  synth-host sounds info <blob>
  synth-host make-assets
  synth-host sysex <patch.toml> -o <out.syx> [--part N | --store BANK SLOT]
  synth-host gen \"<id>\" [-o out.wav] [--midi out.mid] [--bars N] [--tracks N] [--hash] [--events out.txt]
  synth-host gen \"<id>\" --sid [--chips 1|2] [--model 6581|8580] -o out.wav
  synth-host sid-midi <file.mid> [--chips 1|2] [--model 6581|8580] [-o out.wav]
  synth-host board <target | board> [--shields a,b] [--mods m1,m2] [--needs n1,n2] [--root DIR] [-o DIR]
  synth-host board --firmware [--root DIR]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("tone") => tone(&args[1..]),
        Some("params") => params(&args[1..]),
        Some("render") => render(&args[1..]),
        Some("analyze") => analysis::run(&args[1..]),
        Some("uf2") => uf2::run(&args[1..]),
        Some("make-assets") => assets::make_assets(&args[1..]),
        Some("sysex") => assets::sysex(&args[1..]),
        Some("gen") => generate::run(&args[1..]),
        Some("midi") => midi_play::run(&args[1..]),
        Some("mod") => mod_play::run(&args[1..]),
        Some("sid") => sid_play::run(&args[1..]),
        Some("sid-midi") => sid_play::run_midi(&args[1..]),
        Some("mp3") => mp3_play::run(&args[1..]),
        Some("ogg" | "audio") => ogg_play::run(&args[1..]),
        Some("sf2") => sf2_play::run(&args[1..]),
        Some("ls-archive") => archive::ls(&args[1..]),
        Some("board") => board::run(&args[1..]),
        Some("kits") => kits::run(&args[1..]),
        Some("sounds") => sounds::run(&args[1..]),
        Some("--version") => {
            println!("synth-host {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn render(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "--kit" || a == "--patch" || a == "--bank") {
        return kit_play::run(args);
    }
    let [scene_path, flag, out_path] = args else {
        return Err(USAGE.to_string());
    };
    if flag != "-o" {
        return Err(USAGE.to_string());
    }
    let scene = scene::load(std::path::Path::new(scene_path))?;
    let frames = scene::render(&scene);
    if let Some(i) = frames.iter().position(|(l, r)| !l.is_finite() || !r.is_finite()) {
        return Err(format!("frame {i} is not finite; no WAV written"));
    }
    let file = File::create(out_path).map_err(|e| format!("cannot create {out_path}: {e}"))?;
    wav::write_stereo_i16(&mut BufWriter::new(file), SAMPLE_RATE as u32, &frames)
        .map_err(|e| format!("cannot write {out_path}: {e}"))?;
    let samples: Vec<f32> = frames.iter().flat_map(|&(l, r)| [l, r]).collect();
    println!(
        "wrote {out_path}: {} frames, peak {} dBFS, RMS {} dBFS",
        frames.len(),
        analysis::dbfs(analysis::peak(&samples)),
        analysis::dbfs(analysis::rms(&samples))
    );
    Ok(())
}

fn params(args: &[String]) -> Result<(), String> {
    let path = match args {
        [] => concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/PARAMS.md").to_string(),
        [flag, path] if flag == "-o" => path.clone(),
        _ => return Err(USAGE.to_string()),
    };
    std::fs::write(&path, params_doc::render()).map_err(|e| format!("cannot write {path}: {e}"))?;
    println!("wrote {path}: {} parameters", synth_core::params::PARAMS.len());
    Ok(())
}

fn tone(args: &[String]) -> Result<(), String> {
    let [note, seconds, flag, path] = args else {
        return Err(USAGE.to_string());
    };
    if flag != "-o" {
        return Err(USAGE.to_string());
    }
    let note: f32 = note.parse().map_err(|_| format!("not a note number: {note}"))?;
    let seconds: f32 = seconds
        .parse()
        .map_err(|_| format!("not a number of seconds: {seconds}"))?;
    let inc = phase_increment(note_to_hz(note, A4_DEFAULT_HZ), SAMPLE_RATE);
    let count = (seconds * SAMPLE_RATE) as usize;
    let mut phase = 0.0_f32;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        let x = 0.5 * sin_cycles(phase);
        frames.push((x, x));
        phase += inc;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    let file = File::create(path).map_err(|e| format!("cannot create {path}: {e}"))?;
    wav::write_stereo_i16(&mut BufWriter::new(file), SAMPLE_RATE as u32, &frames)
        .map_err(|e| format!("cannot write {path}: {e}"))?;
    println!("wrote {path}: {count} frames");
    Ok(())
}

fn sin_cycles(phase: f32) -> f32 {
    (phase * core::f32::consts::TAU).sin()
}

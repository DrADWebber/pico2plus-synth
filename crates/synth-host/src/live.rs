// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! In-process rendering of a generated track to stereo samples (or a WAV), for an embedded host that carries its
//! own factory bank / SoundFont / drum-kit image instead of the source asset tree. This is the path the Zoo Keeper
//! desktop build uses for its live generator; it mirrors what `generate::run` does for each `--sf` / `--kit` /
//! `--sid` / default source, but drives it from bytes the caller owns.

use synth_core::SAMPLE_RATE;
use synth_core::event::EventKind;
use synth_core::generative::TrackId;
use synth_core::sid::chip::Model;

use crate::generate::{KIT_GAIN, KIT_VOICES, KitDrums, TAIL_S, generate_kit_with_factory, render_sid};

/// Which sound set plays the generated events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The engines' own voices (subtractive / FM / wavetable), drum part on the drum engine.
    Synth,
    /// As [`Source::Synth`] but the drum part plays on a sample kit (SPEC §16.12).
    Drums,
    /// The events rendered through a SoundFont (General MIDI), with the engines' effect tails.
    Font,
    /// The events played by one or two emulated SID chips (SPEC §13.16).
    Sid,
}

/// Renders `bars` bars of the track `id_text` (e.g. `"g3 st=acid s=00000000 e=72"`) on `source` to stereo frames at
/// [`SAMPLE_RATE`]. `factory` is the JSF1 patch bank (`firmware/assets/factory.bin`); `font` is an SF2 image (for
/// [`Source::Font`]); `kit_image` is a kit SF2 image from [`build_kit_image`] (for [`Source::Drums`]).
pub fn render(
    id_text: &str,
    bars: u32,
    source: Source,
    factory: &[u8],
    font: Option<&[u8]>,
    kit_image: Option<&[u8]>,
) -> Result<Vec<(f32, f32)>, String> {
    let id = TrackId::parse(id_text).ok_or_else(|| format!("not a track id: {id_text:?}"))?;
    let bars = Some(bars.max(1));
    match source {
        Source::Synth => Ok(generate_kit_with_factory(&id, bars, 1, &mut |_| true, None, factory)?.audio),
        Source::Drums => {
            let image = kit_image.ok_or("the drums source needs a kit image")?;
            let kit = KitDrums {
                image,
                gain: KIT_GAIN,
                voices: KIT_VOICES,
            };
            Ok(generate_kit_with_factory(&id, bars, 1, &mut |_| true, Some(&kit), factory)?.audio)
        }
        Source::Sid => {
            let g = generate_kit_with_factory(&id, bars, 1, &mut |_| true, None, factory)?;
            Ok(render_sid(&g, 2, Model::Mos6581, TAIL_S))
        }
        Source::Font => {
            let font = font.ok_or("the soundfont source needs a font image")?;
            let g = generate_kit_with_factory(&id, bars, 1, &mut |_| true, None, factory)?;
            let mut out: Vec<(f32, f32)> = Vec::new();
            for (k, t) in g.tracks.iter().enumerate() {
                let end = g.tracks.get(k + 1).map_or(u64::MAX, |n| n.start_tick);
                let mine: Vec<(u64, EventKind)> = g
                    .ticks
                    .iter()
                    .filter(|(tick, _)| (t.start_tick..end).contains(tick))
                    .map(|&(tick, kind)| (tick - t.start_tick, kind))
                    .collect();
                let mut name = String::new();
                let _ = t.id.write(&mut name);
                let (bytes, _) = crate::smf::write(&name, t.bpm * 100, t.time_signature, &t.markers, &mine);
                let last = k + 1 == g.tracks.len();
                let r = crate::sf2_play::render_tail_fx(font, &bytes, if last { TAIL_S } else { 0.0 })?;
                out.extend(r.audio);
            }
            Ok(out)
        }
    }
}

/// [`render`], then encoded as a 16-bit stereo WAV at [`SAMPLE_RATE`] — ready for a decoder such as macroquad's.
pub fn render_wav(
    id_text: &str,
    bars: u32,
    source: Source,
    factory: &[u8],
    font: Option<&[u8]>,
    kit_image: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let frames = render(id_text, bars, source, factory, font, kit_image)?;
    let mut buf: Vec<u8> = Vec::new();
    crate::wav::write_stereo_i16(&mut buf, SAMPLE_RATE as u32, &frames).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Builds a drum-kit SF2 image from a kit map (JSON) and its sample directory, to embed and pass as `kit_image`.
/// A host-side helper (reads files); run it once at build time, not at play time.
pub fn build_kit_image(map_path: &str, kits_dir: Option<&str>) -> Result<Vec<u8>, String> {
    let (_, image, _) = crate::kit_play::load_kit(map_path, kits_dir)?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    // One-off: export a kit image to embed in an host. Set KIT_MAP, KITS_DIR, DUMP_KIT_TO (absolute paths) and run
    //   cargo test -p synth-host live::tests::export_kit -- --ignored --nocapture
    #[test]
    #[ignore]
    fn export_kit() {
        let map = std::env::var("KIT_MAP").expect("KIT_MAP");
        let dir = std::env::var("KITS_DIR").ok();
        let out = std::env::var("DUMP_KIT_TO").expect("DUMP_KIT_TO");
        let img = super::build_kit_image(&map, dir.as_deref()).expect("build_kit_image");
        std::fs::write(&out, &img).expect("write");
        eprintln!("wrote {out}: {} bytes", img.len());
    }

    // Smoke test: every source renders non-silent audio from the embedded factory bank.
    #[test]
    #[ignore]
    fn render_sources() {
        let factory = std::fs::read(std::env::var("FACTORY").expect("FACTORY")).unwrap();
        let font = std::env::var("SF2").ok().map(|p| std::fs::read(p).unwrap());
        let kit = std::env::var("KIT_IMG").ok().map(|p| std::fs::read(p).unwrap());
        let rms = |a: &[(f32, f32)]| {
            let n = (a.len() * 2).max(1) as f64;
            (a.iter().map(|&(l, r)| (l * l + r * r) as f64).sum::<f64>() / n).sqrt()
        };
        for (name, src, need_font, need_kit) in [
            ("synth", super::Source::Synth, false, false),
            ("drums", super::Source::Drums, false, true),
            ("font", super::Source::Font, true, false),
            ("sid", super::Source::Sid, false, false),
        ] {
            if need_font && font.is_none() || need_kit && kit.is_none() {
                eprintln!("{name}: skipped (missing asset)");
                continue;
            }
            let a = super::render(
                "g3 st=acid s=00000000 e=72",
                8,
                src,
                &factory,
                font.as_deref(),
                kit.as_deref(),
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            let r = rms(&a);
            eprintln!("{name}: {} frames, rms {r:.5}", a.len());
            assert!(!a.is_empty() && r > 1e-4, "{name} silent");
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host sounds` (PLAN M10.7, DECISIONS D-30, SPEC §16.14): the built-in sounds' blob for the `auto` image.
//!
//! - `sounds build --font <font.sf2> --kit <map.json>… [--kits DIR] [--rate half|full] [--credits FILE] -o <blob>`:
//!   each kit's mapped WAVs are decoded (`kit::wav`, mono), halved in rate (`Halver`, the board's own half-band
//!   filter: 44.1 → 22.05 kHz) unless `--rate full`, trimmed (leading silence, a tail under −60 dB with a 10 ms
//!   fade) and the kit normalised as a whole to −1 dBFS (one gain per kit, so its instruments keep their balance),
//!   then written as the kit's one-preset SoundFont (`kit::image`, as the board builds it). The font, the kits and
//!   the credits line go into one blob (`synth_core::sounds`). The font must be a plain SF2 of at most
//!   `sounds::FONT_MAX` bytes: the board copies it whole into the PSRAM (owner: an SF3 took 47 s to
//!   decode there).
//! - `sounds check <font.sf2> <font.sf3>`: a tool for `dev/sf2-to-sf3.py`'s SF3s (no longer built in): the SF3
//!   keeps every preset, instrument, zone and generator, each sample header (name, rate, pitch, loop) matches,
//!   every stream decodes to its sample's length, and notes rendered through both match in pitch and level.
//! - `sounds info <blob>`: its entries, sizes, CRCs and each kit's roles.

use synth_core::kit::image::{KitImage, roles_of};
use synth_core::kit::map::KitMap;
use synth_core::kit::{ROLES, Role};
use synth_core::sf2::Font;
use synth_core::sf2::subset::{Decoder, Halver, Needs, Source, Subset, decode_into};
use synth_core::sf2::synth::Sf2Synth;
use synth_core::sounds::{self, Blob, Kind, NewEntry};
use synth_core::{BLOCK, SAMPLE_RATE};

use crate::analysis;
use crate::kits::{Store, decode_wav, join};
use crate::sf2_play::VorbisDecoder;

pub const USAGE: &str = "usage:
  synth-host sounds build --font <font.sf2> --kit <map.json>... [--kits DIR] [--rate half|full] [--credits FILE] -o <blob>
  synth-host sounds check <font.sf2> <font.sf3>
  synth-host sounds info <blob>";

/// Roles every built-in kit must fill (the generator's and the factory patterns' core rows).
pub const CORE_ROLES: [Role; 4] = [Role::Kick, Role::Snare, Role::HatC, Role::HatO];

/// Peak of a normalised kit: −1 dBFS.
const KIT_PEAK: f32 = 0.891 * 32767.0;
/// A sample's tail ends where it stays under this far below its peak (−60 dB).
const TAIL: f32 = 0.001;
/// The fade over a trimmed tail (seconds).
const FADE_S: f32 = 0.010;

/// One kit sample made ready for the blob: halved (`half`) if it is above 32 kHz, trimmed at both ends with a fade
/// at a cut tail. Returns the frames and their rate. Level is left to [`normalise`].
pub fn prepare(x: &[i16], rate: u32, half: bool) -> (Vec<i16>, u32) {
    let (mut y, rate) = if half && rate > 32_000 {
        let mut h = Halver::new();
        let mut y = Vec::with_capacity(x.len() / 2 + 16);
        for &s in x.iter().chain(std::iter::repeat_n(&0, Halver::DELAY)) {
            if let Some(o) = h.push(s) {
                y.push(o);
            }
        }
        (y, rate / 2)
    } else {
        (x.to_vec(), rate)
    };
    let peak = y.iter().map(|&s| i32::from(s).abs()).max().unwrap_or(0) as f32;
    if peak == 0.0 {
        return (Vec::new(), rate);
    }
    let floor = peak * TAIL;
    // Leading silence: from a few frames before the first sound.
    let first = y.iter().position(|&s| f32::from(s).abs() > floor).unwrap_or(0);
    y.drain(..first.saturating_sub(4));
    // The tail: 5 ms past its last sound above the floor, the last 10 ms faded out.
    let last = y.iter().rposition(|&s| f32::from(s).abs() > floor).unwrap_or(0);
    let end = (last + (rate as usize) / 200).min(y.len());
    let cut = end < y.len();
    y.truncate(end.max(1));
    if cut {
        let fade = ((FADE_S * rate as f32) as usize).min(y.len() / 4).max(1);
        let n = y.len();
        for (k, s) in y[n - fade..].iter_mut().enumerate() {
            let g = 1.0 - (k + 1) as f32 / fade as f32;
            *s = (f32::from(*s) * g) as i16;
        }
    }
    (y, rate)
}

/// Scales a kit's samples by one gain so its loudest peak is −1 dBFS; returns the gain.
pub fn normalise(samples: &mut [(Role, u32, Vec<i16>)]) -> f32 {
    let peak = samples
        .iter()
        .flat_map(|(_, _, s)| s.iter())
        .map(|&s| i32::from(s).abs())
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return 1.0;
    }
    let g = KIT_PEAK / peak as f32;
    for (_, _, s) in samples.iter_mut() {
        for v in s.iter_mut() {
            *v = (f32::from(*v) * g).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    g
}

/// The kit image of `map`: its roles' WAVs (`read`: a path relative to the map's folder) prepared and normalised.
/// Returns the image and a line per role for the report.
pub fn kit_blob_image(
    map: &KitMap,
    half: bool,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut samples = Vec::new();
    let mut lines = Vec::new();
    for r in Role::ALL {
        let file = map.file(r);
        if file.is_empty() {
            continue;
        }
        let bytes = read(file).map_err(|e| format!("{}: {file}: {e}", r.name()))?;
        let (f, x) = decode_wav(&bytes).map_err(|e| format!("{}: {file}: {e:?}", r.name()))?;
        let (y, rate) = prepare(&x, f.rate, half);
        if y.is_empty() {
            return Err(format!("{}: {file}: silent", r.name()));
        }
        lines.push(format!(
            "    {:<8} {file}: {:.2} s at {} Hz -> {:.2} s at {rate} Hz",
            r.name(),
            x.len() as f32 / f.rate as f32,
            f.rate,
            y.len() as f32 / rate as f32
        ));
        samples.push((r, rate, y));
    }
    let gain = normalise(&mut samples);
    lines.push(format!("    kit gain {:+.1} dB", 20.0 * gain.log10()));
    let frames: usize = samples.iter().map(|(_, _, s)| s.len() + 46).sum();
    let mut buf = vec![0u8; 2 * frames + 1024 + 256 * ROLES];
    let mut img = KitImage::begin(&mut buf, &map.name).map_err(|e| format!("kit image: {e:?}"))?;
    for (r, rate, s) in &samples {
        let i = r.index();
        img.start_sample(*r, *rate, map.level[i], map.pan[i], map.tune[i])
            .and_then(|()| img.push(s))
            .and_then(|()| img.end_sample())
            .map_err(|e| format!("{}: {e:?}", r.name()))?;
    }
    let len = img.finish().map_err(|e| format!("kit image: {e:?}"))?;
    buf.truncate(len);
    Ok((buf, lines))
}

/// Whether a font can be the built-in one: a plain SF2 (the board copies it, it doesn't decode Ogg Vorbis) of at
/// most `sounds::FONT_MAX` bytes (what fits in the PSRAM's loading area with a MIDI file's room after it).
pub fn check_font(font: &Font, len: usize) -> Result<(), String> {
    if font.compressed() {
        return Err("an SF3 (Ogg Vorbis samples): the built-in font is the plain SF2, copied whole".to_string());
    }
    if len > sounds::FONT_MAX {
        return Err(format!(
            "{len} bytes, more than the {} the board's PSRAM holds",
            sounds::FONT_MAX
        ));
    }
    Ok(())
}

/// Reads a kit map (as `synth-host kits` writes them).
pub fn read_map(path: &str) -> Result<Box<KitMap>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut map = Box::new(KitMap::new());
    map.parse_into(&bytes).map_err(|e| format!("{path}: {e}"))?;
    Ok(map)
}

/// The roles a kit image fills, as a role list.
pub fn image_roles(image: &[u8]) -> Result<Vec<Role>, String> {
    let f = Font::parse(image).map_err(|e| format!("not a kit image: {e:?}"))?;
    let m = roles_of(&f);
    Ok(Role::ALL.into_iter().filter(|r| m & (1 << r.index()) != 0).collect())
}

fn build(args: &[String]) -> Result<(), String> {
    let (mut font, mut kits, mut root, mut out, mut credits, mut half) = (None, Vec::new(), None, None, None, true);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--font" => font = Some(val()?),
            "--kit" => kits.push(val()?),
            "--kits" => root = Some(val()?),
            "-o" => out = Some(val()?),
            "--credits" => credits = Some(val()?),
            "--rate" => match val()?.as_str() {
                "half" => half = true,
                "full" => half = false,
                r => return Err(format!("--rate half|full, not {r}")),
            },
            _ => return Err(USAGE.to_string()),
        }
    }
    let (Some(font), Some(out)) = (font, out) else {
        return Err(USAGE.to_string());
    };
    let font_bytes = std::fs::read(&font).map_err(|e| format!("cannot read {font}: {e}"))?;
    let parsed = Font::parse(&font_bytes).map_err(|e| format!("{font}: not a SoundFont ({e:?})"))?;
    check_font(&parsed, font_bytes.len()).map_err(|e| format!("{font}: {e}"))?;
    println!(
        "font {font}: {} presets, {:.2} MB{}",
        parsed.presets(),
        font_bytes.len() as f64 / 1e6,
        if parsed.compressed() { ", SF3" } else { ", SF2" }
    );
    let mut images = Vec::new();
    for k in &kits {
        let map = read_map(k)?;
        let base = match &root {
            Some(r) => std::path::PathBuf::from(r),
            None => std::path::Path::new(k)
                .parent()
                .and_then(std::path::Path::parent)
                .map_or_else(|| ".".into(), std::path::Path::to_path_buf),
        };
        let folder = map.folder.as_str().to_string();
        let (image, lines) = if map.source.is_empty() {
            kit_blob_image(&map, half, &mut |f| {
                let p = base.join(join(&folder, f));
                std::fs::read(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
            })?
        } else {
            let (mut store, _) = Store::open(&base.join(map.source.as_str()).to_string_lossy())?;
            kit_blob_image(&map, half, &mut |f| store.read(&join(&folder, f)))?
        };
        let roles = image_roles(&image)?;
        if let Some(r) = CORE_ROLES.iter().find(|r| !roles.contains(r)) {
            return Err(format!(
                "kit {}: no {} (every built-in kit needs kick, snare, hat_c, hat_o)",
                map.name,
                r.name()
            ));
        }
        println!(
            "kit {}: {} roles, {:.0} KB",
            map.name,
            roles.len(),
            image.len() as f64 / 1024.0
        );
        for l in lines {
            println!("{l}");
        }
        images.push((map.name.as_str().to_string(), image));
    }
    let credits_text = match credits {
        Some(p) => std::fs::read_to_string(&p).map_err(|e| format!("cannot read {p}: {e}"))?,
        None => String::new(),
    };
    let credits_line = credits_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let font_name = std::path::Path::new(&font)
        .file_stem()
        .map_or("font".to_string(), |s| s.to_string_lossy().into_owned());
    let mut entries: Vec<NewEntry> = vec![(Kind::Font, &font_name, &font_bytes)];
    for (n, img) in &images {
        entries.push((Kind::Kit, n, img));
    }
    if !credits_line.is_empty() {
        entries.push((Kind::Credits, "credits", credits_line.as_bytes()));
    }
    let mut blob = vec![0u8; sounds::blob_len(&entries)];
    let n = sounds::write(&entries, &mut blob).map_err(|e| format!("blob: {e:?}"))?;
    blob.truncate(n);
    if n > sounds::FLASH_LEN as usize {
        return Err(format!(
            "the blob is {:.2} MB, more than its {} MB in flash",
            n as f64 / 1e6,
            sounds::FLASH_LEN >> 20
        ));
    }
    std::fs::write(&out, &blob).map_err(|e| format!("cannot write {out}: {e}"))?;
    println!(
        "wrote {out}: {} entries, {:.2} MB ({:.0} KB) of the {} MiB at 0x{:08X}",
        entries.len(),
        n as f64 / 1e6,
        n as f64 / 1024.0,
        sounds::FLASH_LEN >> 20,
        sounds::FLASH_AT
    );
    Ok(())
}

fn info(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err(USAGE.to_string());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let blob = Blob::parse(&bytes).map_err(|e| format!("{path}: {e:?}"))?;
    println!("{path}: {} entries, {} bytes", blob.count(), blob.len());
    for e in blob.entries() {
        let what = match e.kind {
            Kind::Kit => image_roles(e.data)
                .map(|r| format!("roles {}", r.iter().map(|r| r.name()).collect::<Vec<_>>().join(" ")))
                .unwrap_or_else(|e| e),
            Kind::Font => Font::parse(e.data)
                .map(|f| format!("{} presets{}", f.presets(), if f.compressed() { ", SF3" } else { "" }))
                .unwrap_or_else(|e| format!("{e:?}")),
            Kind::Credits => String::from_utf8_lossy(e.data).into_owned(),
        };
        println!(
            "  {:?} {:<26} {:>9} bytes  CRC {}  {what}",
            e.kind,
            e.name,
            e.data.len(),
            if e.check() { "ok" } else { "BAD" }
        );
    }
    blob.verify().map_err(|e| format!("{path}: {e:?}"))
}

/// A font in memory as a [`Source`].
struct Bytes<'a>(&'a [u8]);

impl Source for Bytes<'_> {
    fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool {
        self.0
            .get(at as usize..at as usize + buf.len())
            .map(|d| buf.copy_from_slice(d))
            .is_some()
    }
}

/// A whole font decoded as the board decodes the built-in one: every sample (`Needs::ALL`) into a plain SF2 image
/// in at most `room` bytes (more: some samples halved).
pub fn decode_whole(font: &[u8], room: usize, dec: &mut dyn Decoder) -> Result<(Vec<u8>, Subset), String> {
    let mut src = Bytes(font);
    let mut out = vec![0u8; room];
    let mut s = Subset::begin(&mut src, &mut out).map_err(|e| format!("{e:?}"))?;
    let mut mark = vec![0u32; s.samples()];
    s.plan(&mut src, &mut [0; 4096], &mut out, &Needs::ALL, &mut mark)
        .map_err(|e| format!("plan: {e:?}"))?;
    out[s.sample_range()].fill(0);
    for i in 0..s.samples() {
        if let Some(c) = s.copy(&out, &mark, i) {
            let data = font
                .get(c.from as usize..c.from as usize + c.len)
                .ok_or("a sample past the end")?;
            if c.vorbis {
                decode_into(dec, data, &c, &mut out).map_err(|e| format!("sample {i}: {e:?}"))?;
            } else if c.halve {
                synth_core::sf2::subset::halve_into(data, &mut out[c.to..c.to + c.len.div_ceil(4) * 2]);
            } else {
                out[c.to..c.to + c.len].copy_from_slice(data);
            }
        }
    }
    out.truncate(s.len());
    Ok((out, s))
}

/// A `pdta` sub-chunk: its id and body.
type Chunk = ([u8; 4], Vec<u8>);

/// The font's RIFF chunks: (`pdta` sub-chunks by id, `smpl` bytes).
fn chunks_of(font: &[u8]) -> Result<(Vec<Chunk>, Vec<u8>), String> {
    let le = |at: usize| -> Result<usize, String> {
        font.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| "truncated".to_string())
    };
    let (mut pdta, mut smpl) = (Vec::new(), Vec::new());
    let mut at = 12;
    while at + 12 <= font.len() {
        let n = le(at + 4)?;
        if &font[at..at + 4] == b"LIST" {
            let kind = &font[at + 8..at + 12];
            let mut c = at + 12;
            while c + 8 <= (at + 8 + n).min(font.len()) {
                let m = le(c + 4)?;
                let id: [u8; 4] = font[c..c + 4].try_into().map_err(|_| "id")?;
                let body = font.get(c + 8..c + 8 + m).ok_or("truncated chunk")?.to_vec();
                if kind == b"pdta" {
                    pdta.push((id, body));
                } else if kind == b"sdta" && &id == b"smpl" {
                    smpl = body;
                }
                c += 8 + m + (m & 1);
            }
        }
        at += 8 + n + (n & 1);
    }
    Ok((pdta, smpl))
}

/// A sample header's fields: name, start, end, loop start, loop end, rate, pitch, correction, link, type.
type Shdr = ([u8; 20], u32, u32, u32, u32, u32, u8, i8, u16, u16);

fn shdrs(pdta: &[Chunk]) -> Vec<Shdr> {
    let Some((_, b)) = pdta.iter().find(|(id, _)| id == b"shdr") else {
        return Vec::new();
    };
    let u = |c: &[u8], at: usize| u32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]]);
    b.as_chunks::<46>()
        .0
        .iter()
        .map(|c| {
            (
                c[..20].try_into().unwrap_or([0; 20]),
                u(c, 20),
                u(c, 24),
                u(c, 28),
                u(c, 32),
                u(c, 36),
                c[40],
                c[41] as i8,
                u16::from_le_bytes([c[42], c[43]]),
                u16::from_le_bytes([c[44], c[45]]),
            )
        })
        .collect()
}

/// The structural check of an SF3 against the SF2 it was made from: every `pdta` chunk but the sample headers is
/// byte for byte the same (presets, instruments, zones, generators, modulators), and each sample header keeps its
/// name, rate, pitch, correction, link and loop, with its type marked Vorbis. Returns the counts (presets,
/// instruments, preset zones, instrument zones, samples).
pub fn compare_structure(sf2: &[u8], sf3: &[u8]) -> Result<[usize; 5], String> {
    let (a, _) = chunks_of(sf2)?;
    let (b, _) = chunks_of(sf3)?;
    for id in [b"phdr", b"pbag", b"pmod", b"pgen", b"inst", b"ibag", b"imod", b"igen"] {
        let x = a.iter().find(|(i, _)| i == id).map(|(_, d)| d);
        let y = b.iter().find(|(i, _)| i == id).map(|(_, d)| d);
        if x != y {
            return Err(format!("{} differs", String::from_utf8_lossy(id)));
        }
    }
    let (ha, hb) = (shdrs(&a), shdrs(&b));
    if ha.len() != hb.len() || ha.is_empty() {
        return Err(format!("{} sample headers, the SF3 has {}", ha.len(), hb.len()));
    }
    for (i, (x, y)) in ha.iter().zip(hb.iter()).enumerate().take(ha.len() - 1) {
        let same = x.0 == y.0 && (x.5, x.6, x.7, x.8) == (y.5, y.6, y.7, y.8);
        let loop_ok = x.3 < x.1 || (x.3 - x.1 == y.3 && x.4.saturating_sub(x.1) == y.4);
        if !same || !loop_ok || y.9 != x.9 | synth_core::sf2::SAMPLE_VORBIS {
            return Err(format!(
                "sample header {i} ({}) differs",
                String::from_utf8_lossy(&x.0).trim_end_matches('\0')
            ));
        }
    }
    let count = |id: &[u8; 4], size: usize| a.iter().find(|(i, _)| i == id).map_or(0, |(_, d)| d.len() / size);
    Ok([
        count(b"phdr", 38) - 1,
        count(b"inst", 22) - 1,
        count(b"pbag", 4) - 1,
        count(b"ibag", 4) - 1,
        ha.len() - 1,
    ])
}

/// Renders `(channel, program, key)` for 0.6 s through a plain SF2 image: (pitch, RMS) of the mono mix.
pub fn note(font: &[u8], channel: u8, program: u8, key: u8) -> Result<(Option<f32>, f32), String> {
    let f = Font::parse(font).map_err(|e| format!("{e:?}"))?;
    let mut s = Box::new(Sf2Synth::new(f));
    s.handle(0xC0 | channel, program, 0);
    s.handle(0x90 | channel, key, 100);
    let mut x = Vec::new();
    for _ in 0..(0.6 * SAMPLE_RATE) as usize / BLOCK {
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        s.render(&mut l, &mut r);
        x.extend(l.iter().zip(r.iter()).map(|(a, b)| 0.5 * (a + b)));
    }
    // Pitch from the steady part (after the attack).
    let steady = &x[x.len() / 3..];
    Ok((pitch_ac(steady), analysis::rms(&x)))
}

/// Pitch by autocorrelation (40 Hz–2 kHz): the first lag whose correlation is within 10 % of the best, refined by a
/// parabola. Unlike counting zero crossings, a lossy codec's noise around the crossings of a bright sound doesn't
/// fool it. `None` for unpitched sound (best correlation under 0.5).
pub fn pitch_ac(x: &[f32]) -> Option<f32> {
    let n = x.len().min(8192);
    let x = &x[..n];
    let (lo, hi) = ((SAMPLE_RATE / 2000.0) as usize, (SAMPLE_RATE / 40.0) as usize);
    if n < 2 * hi {
        return None;
    }
    let energy: f32 = x[..n - hi].iter().map(|v| v * v).sum();
    if energy <= 0.0 {
        return None;
    }
    let r: Vec<f32> = (0..=hi + 1)
        .map(|l| x[..n - hi].iter().zip(&x[l..]).map(|(a, b)| a * b).sum::<f32>() / energy)
        .collect();
    let best = r[lo..=hi].iter().copied().fold(f32::MIN, f32::max);
    if best < 0.5 {
        return None;
    }
    let l = (lo..=hi).find(|&l| r[l] >= 0.9 * best && r[l] >= r[l - 1] && r[l] >= r[l + 1])?;
    let (a, b, c) = (r[l - 1], r[l], r[l + 1]);
    let d = a - 2.0 * b + c;
    let shift = if d.abs() > 1e-9 { 0.5 * (a - c) / d } else { 0.0 };
    Some(SAMPLE_RATE / (l as f32 + shift))
}

/// The notes `check` compares: melodic (channel 0) and drums (channel 9).
pub const CHECK_NOTES: [(u8, u8, u8); 10] = [
    (0, 0, 60),
    (0, 19, 60),
    (0, 33, 40),
    (0, 40, 67),
    (0, 56, 62),
    (0, 73, 72),
    (0, 80, 64),
    (9, 0, 36),
    (9, 0, 38),
    (9, 0, 42),
];

fn check(args: &[String]) -> Result<(), String> {
    let [sf2_path, sf3_path] = args else {
        return Err(USAGE.to_string());
    };
    let sf2 = std::fs::read(sf2_path).map_err(|e| format!("cannot read {sf2_path}: {e}"))?;
    let sf3 = std::fs::read(sf3_path).map_err(|e| format!("cannot read {sf3_path}: {e}"))?;
    let [p, i, pz, iz, n] = compare_structure(&sf2, &sf3)?;
    println!(
        "structure: {p} presets, {i} instruments, {pz} preset zones, {iz} instrument zones, {n} samples: the same"
    );
    // Decoded whole with the board's decoder, in room enough that nothing is halved.
    let (img, s) = decode_whole(&sf3, sf2.len() + (1 << 20), &mut VorbisDecoder)?;
    if s.halved != 0 || s.kept != n {
        return Err(format!("decoded {} of {n} samples, {} halved", s.kept, s.halved));
    }
    let (_, a_smpl) = chunks_of(&sf2)?;
    let (pd, _) = chunks_of(&img)?;
    let (ha, hb) = (shdrs(&chunks_of(&sf2)?.0), shdrs(&pd));
    for (k, (x, y)) in ha.iter().zip(hb.iter()).enumerate().take(n) {
        if x.2 - x.1 != y.2 - y.1 {
            return Err(format!("sample {k}: {} frames, decoded {}", x.2 - x.1, y.2 - y.1));
        }
    }
    println!(
        "decoded whole: {:.2} MB image ({} samples, every one its SF2 length; SF2 samples {:.2} MB)",
        img.len() as f64 / 1e6,
        s.kept,
        a_smpl.len() as f64 / 1e6
    );
    let mut worst: (f32, f32) = (0.0, 0.0);
    for (ch, prog, key) in CHECK_NOTES {
        let (pa, ra) = note(&sf2, ch, prog, key)?;
        let (pb, rb) = note(&img, ch, prog, key)?;
        let db = 20.0 * (rb.max(1e-9) / ra.max(1e-9)).log10();
        let cents = match (pa, pb) {
            (Some(a), Some(b)) if ch != 9 => 1200.0 * (b / a).log2(),
            _ => 0.0,
        };
        println!(
            "  ch {:>2} prog {prog:>3} key {key:>3}: pitch {:>8} / {:>8} Hz ({cents:+.1} cents), RMS {:+.2} dB",
            ch + 1,
            pa.map_or("-".into(), |v| format!("{v:.1}")),
            pb.map_or("-".into(), |v| format!("{v:.1}")),
            db
        );
        worst = (worst.0.max(cents.abs()), worst.1.max(db.abs()));
    }
    if worst.0 > 5.0 || worst.1 > 1.0 {
        return Err(format!(
            "notes differ: {:.1} cents, {:.2} dB at worst",
            worst.0, worst.1
        ));
    }
    println!("notes: within {:.1} cents and {:.2} dB of the SF2", worst.0, worst.1);
    Ok(())
}

/// `synth-host sounds …`
pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("build") => build(&args[1..]),
        Some("check") => check(&args[1..]),
        Some("info") => info(&args[1..]),
        _ => Err(USAGE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit_play::tests::wav_bytes;

    fn burst(rate: u32, hz: f32, s: f32, amp: f32) -> Vec<i16> {
        let n = (s * rate as f32) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                (amp * (-t * 12.0).exp() * (std::f32::consts::TAU * hz * t).sin()) as i16
            })
            .collect()
    }

    // REQ: DRM-1
    #[test]
    fn a_kit_sample_is_halved_trimmed_and_faded() {
        let mut x = vec![0i16; 441]; // 10 ms of silence first
        x.extend(burst(44_100, 200.0, 2.0, 20_000.0));
        let (y, rate) = prepare(&x, 44_100, true);
        assert_eq!(rate, 22_050);
        // The silence is gone (the halver's delay and 4 frames kept), the onset near the start.
        let onset = y.iter().position(|&s| s.abs() > 20).unwrap();
        assert!(onset < 16, "onset at {onset}");
        // The tail under −60 dB is cut: e^(−12 t) reaches −60 dB at ~0.58 s.
        let secs = y.len() as f32 / 22_050.0;
        assert!((0.5..0.7).contains(&secs), "{secs} s");
        // It ends faded to silence.
        assert!(y[y.len() - 1].abs() < 5);
        // Full rate keeps the rate.
        assert_eq!(prepare(&x, 44_100, false).1, 44_100);
        assert_eq!(prepare(&x, 24_000, true).1, 24_000);
        assert!(prepare(&[0; 100], 44_100, true).0.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn a_kit_is_normalised_as_a_whole() {
        let mut s = vec![
            (Role::Kick, 22_050, vec![0, 10_000, -5_000]),
            (Role::HatC, 22_050, vec![0, 2_500, -1_000]),
        ];
        normalise(&mut s);
        assert_eq!(s[0].2[1], 29_195);
        // The hat stays a quarter of the kick (its balance kept).
        assert!((f32::from(s[1].2[1]) / f32::from(s[0].2[1]) - 0.25).abs() < 1e-3);
    }

    // REQ: DRM-1, DRM-6
    #[test]
    fn a_kit_image_from_wavs_has_its_roles_at_half_rate() {
        let mut map = KitMap::new();
        map.parse_into(
            br#"{"name":"T","folder":"T","roles":{"kick":"k.wav","snare":"s.wav","hat_c":"c.wav","hat_o":"o.wav"}}"#,
        )
        .unwrap();
        let mut read = |f: &str| -> Result<Vec<u8>, String> {
            let hz = match f {
                "k.wav" => 60.0,
                "s.wav" => 200.0,
                _ => 3000.0,
            };
            Ok(wav_bytes(44_100, &burst(44_100, hz, 0.5, 8_000.0)))
        };
        let (img, _) = kit_blob_image(&map, true, &mut read).unwrap();
        assert_eq!(
            image_roles(&img).unwrap(),
            vec![Role::Kick, Role::Snare, Role::HatC, Role::HatO]
        );
        // Half rate: under 0.5 s × 22,050 frames × 2 bytes × 4 samples, plus the preset data.
        assert!(img.len() < 4 * 22_050 + 4096, "{} bytes", img.len());
        assert!(kit_blob_image(&map, true, &mut |_| Err("gone".into())).is_err());
    }

    // REQ: DRM-1, DRM-6
    #[test]
    fn each_built_in_kit_map_has_its_core_roles() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sounds/kits");
        let mut names = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let map = read_map(&p.to_string_lossy()).unwrap();
            for r in CORE_ROLES {
                assert!(!map.file(r).is_empty(), "{}: no {}", map.name, r.name());
            }
            assert!(map.name.len() <= sounds::NAME_MAX);
            names.push(map.name.as_str().to_string());
        }
        names.sort();
        assert_eq!(
            names,
            [
                "CR-78 oceansonmars",
                "Oberheim DX oceansonmars",
                "TR-808 Fischer",
                "TR-909 JGB"
            ]
        );
    }

    /// A tiny SF2 (two samples, a melodic preset and a drum kit) for the converter.
    fn tiny_sf2() -> Vec<u8> {
        fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend(body);
            if body.len() % 2 == 1 {
                v.push(0);
            }
            v
        }
        fn name(n: &str, len: usize) -> Vec<u8> {
            let mut v = n.as_bytes().to_vec();
            v.resize(len, 0);
            v
        }
        let tone: Vec<i16> = (0..22_050)
            .map(|i| (8000.0 * (std::f32::consts::TAU * 441.0 * i as f32 / 22_050.0).sin()) as i16)
            .collect();
        let drum = burst(22_050, 120.0, 0.4, 12_000.0);
        let mut smpl = Vec::new();
        let mut hdr = Vec::new();
        for (n, s, root, looped) in [("tone", &tone, 69u8, true), ("drum", &drum, 60, false)] {
            let start = (smpl.len() / 2) as u32;
            smpl.extend(s.iter().flat_map(|v| v.to_le_bytes()));
            smpl.extend([0u8; 92]);
            let end = start + s.len() as u32;
            let (ls, le) = if looped {
                (start + 100, start + 100 + 50 * 100)
            } else {
                (start, end)
            };
            let mut h = name(n, 20);
            for v in [start, end, ls, le, 22_050] {
                h.extend(v.to_le_bytes());
            }
            h.extend([root, 0, 0, 0, 1, 0]);
            hdr.extend(h);
        }
        hdr.extend(name("EOS", 46));
        // Instruments: 0 the tone (looped), 1 the drum on key 36.
        let igen: Vec<u8> = [
            (54u16, 1i16),
            (53, 0),
            (43, i16::from_le_bytes([36, 36])),
            (53, 1),
            (0, 0),
        ]
        .iter()
        .flat_map(|(o, a)| [o.to_le_bytes(), a.to_le_bytes()].concat())
        .collect();
        let ibag: Vec<u8> = [(0u16, 0u16), (2, 0), (4, 0)]
            .iter()
            .flat_map(|(g, m)| [g.to_le_bytes(), m.to_le_bytes()].concat())
            .collect();
        let inst = [
            name("Tone", 20),
            0u16.to_le_bytes().to_vec(),
            name("Drum", 20),
            1u16.to_le_bytes().to_vec(),
            name("EOI", 20),
            2u16.to_le_bytes().to_vec(),
        ]
        .concat();
        let pgen: Vec<u8> = [(41u16, 0i16), (41, 1), (0, 0)]
            .iter()
            .flat_map(|(o, a)| [o.to_le_bytes(), a.to_le_bytes()].concat())
            .collect();
        let pbag: Vec<u8> = [(0u16, 0u16), (1, 0), (2, 0)]
            .iter()
            .flat_map(|(g, m)| [g.to_le_bytes(), m.to_le_bytes()].concat())
            .collect();
        let mut phdr = Vec::new();
        for (n, prog, bank, bag) in [("Tone", 0u16, 0u16, 0u16), ("Kit", 0, 128, 1), ("EOP", 0, 0, 2)] {
            phdr.extend(name(n, 20));
            for v in [prog, bank, bag] {
                phdr.extend(v.to_le_bytes());
            }
            phdr.extend([0u8; 12]);
        }
        let pdta = [
            b"pdta".to_vec(),
            chunk(b"phdr", &phdr),
            chunk(b"pbag", &pbag),
            chunk(b"pmod", &[0; 10]),
            chunk(b"pgen", &pgen),
            chunk(b"inst", &inst),
            chunk(b"ibag", &ibag),
            chunk(b"imod", &[0; 10]),
            chunk(b"igen", &igen),
            chunk(b"shdr", &hdr),
        ]
        .concat();
        let info = [
            b"INFO".to_vec(),
            chunk(b"ifil", &[2, 0, 1, 0]),
            chunk(b"INAM", b"tiny\0\0"),
        ]
        .concat();
        let body = [
            b"sfbk".to_vec(),
            chunk(b"LIST", &info),
            chunk(b"LIST", &[b"sdta".to_vec(), chunk(b"smpl", &smpl)].concat()),
            chunk(b"LIST", &pdta),
        ]
        .concat();
        chunk(b"RIFF", &body)
    }

    // REQ: BRD-1, ENG-13
    #[test]
    fn the_sf3_conversion_keeps_every_preset_instrument_and_zone() {
        // The converter needs python3 and libsndfile (with libvorbisenc); without them there is nothing to test.
        let out = concat!(env!("CARGO_MANIFEST_DIR"), "/../../out/test-sounds");
        std::fs::create_dir_all(out).unwrap();
        let (a, b) = (format!("{out}/tiny.sf2"), format!("{out}/tiny.sf3"));
        let sf2 = tiny_sf2();
        assert!(Font::parse(&sf2).is_ok());
        std::fs::write(&a, &sf2).unwrap();
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../dev/sf2-to-sf3.py");
        let ran = std::process::Command::new("python3")
            .args(["-I", script, &a, &b])
            .output();
        match ran {
            Ok(o) if o.status.success() => {}
            Ok(o) if String::from_utf8_lossy(&o.stderr).contains("libsndfile not found") => {
                eprintln!("skipped: no libsndfile");
                return;
            }
            Ok(o) => panic!("converter failed: {}", String::from_utf8_lossy(&o.stderr)),
            Err(_) => {
                eprintln!("skipped: no python3");
                return;
            }
        }
        let sf3 = std::fs::read(&b).unwrap();
        assert!(Font::parse(&sf3).unwrap().compressed());
        assert_eq!(compare_structure(&sf2, &sf3).unwrap(), [2, 2, 2, 2, 2]);
        let (img, s) = decode_whole(&sf3, 1 << 20, &mut VorbisDecoder).unwrap();
        assert_eq!((s.kept, s.halved), (2, 0));
        let (ta, ra) = note(&sf2, 0, 0, 69).unwrap();
        let (tb, rb) = note(&img, 0, 0, 69).unwrap();
        let (ta, tb) = (ta.unwrap(), tb.unwrap());
        assert!((1200.0 * (tb / ta).log2()).abs() < 2.0, "{ta} vs {tb} Hz");
        assert!((20.0 * (rb / ra).log10()).abs() < 0.5, "{ra} vs {rb}");
        let (_, da) = note(&sf2, 9, 0, 36).unwrap();
        let (_, db) = note(&img, 9, 0, 36).unwrap();
        assert!(da > 1e-3 && (20.0 * (db / da).log10()).abs() < 0.5, "{da} vs {db}");
        // A broken structure is refused.
        let mut bad = sf3.clone();
        let at = bad.windows(4).position(|w| w == b"igen").unwrap() + 10;
        bad[at] ^= 1;
        assert!(compare_structure(&sf2, &bad).is_err());
    }

    // REQ: BRD-1
    #[test]
    fn the_built_in_font_is_a_plain_sf2_that_fits_the_psram() {
        let sf2 = tiny_sf2();
        assert_eq!(check_font(&Font::parse(&sf2).unwrap(), sf2.len()), Ok(()));
        // The board copies the font, it doesn't decode: a sample marked Ogg Vorbis (SF3) is refused.
        let mut sf3 = sf2.clone();
        let type_at = sf3.windows(4).position(|w| w == b"shdr").unwrap() + 8 + 44;
        sf3[type_at] |= 0x10;
        let parsed = Font::parse(&sf3).unwrap();
        assert!(parsed.compressed());
        assert!(check_font(&parsed, sf3.len()).unwrap_err().contains("SF3"));
        // Longer than the PSRAM's room for it: refused.
        let font = Font::parse(&sf2).unwrap();
        assert_eq!(check_font(&font, sounds::FONT_MAX), Ok(()));
        assert!(check_font(&font, sounds::FONT_MAX + 1).unwrap_err().contains("PSRAM"));
    }
}

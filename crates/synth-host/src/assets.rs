// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host make-assets` (factory bank image, factory drum bank) and `synth-host sysex` (patch → .syx) (SPEC §9.4, §8.5).

use std::path::{Path, PathBuf};

use synth_core::midi::sysex::{Writer, cmd};
use synth_core::multi::Multi;
use synth_core::params::{self, Scope, ids};
use synth_core::patch::Patch;
use synth_core::storage::library::FACTORY_BANK;
use synth_core::storage::library::factory_count;

use crate::patch_toml;

const FACTORY_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../patches/factory");
const MULTI_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../patches/multis");
pub const FACTORY_BIN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../firmware/assets/factory.bin");
pub const WAVETABLES_BIN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../firmware/assets/wavetables.bin");
/// The factory drum pattern bank (SPEC §16.6) and its copy in the firmware's assets.
const DRUM_BANK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../patterns/factory/factory.json");
pub const DRUMS_JSON: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../firmware/assets/drums.json");

/// The factory drum bank as the firmware embeds it: `patterns/factory/factory.json` byte for byte, after checking
/// that every pattern and chain in it reads (`kit::bank`).
pub fn drum_bank_image() -> Result<Vec<u8>, String> {
    use synth_core::kit::bank;
    let text = std::fs::read_to_string(DRUM_BANK).map_err(|e| format!("cannot read {DRUM_BANK}: {e}"))?;
    let err = |what: String, e: bank::BankError| {
        format!(
            "{DRUM_BANK}: {what}: {:?} at line {}, column {}",
            e.kind, e.line, e.column
        )
    };
    let count = bank::pattern_count(&text).map_err(|e| err("patterns".into(), e))?;
    let mut p = Box::new(synth_core::seq::pattern::Pattern::new());
    let mut info = bank::PatternInfo::new();
    for i in 0..count {
        bank::read_pattern(&text, i, &mut p, &mut info).map_err(|e| err(format!("pattern {}", i + 1), e))?;
    }
    let mut chain = bank::Chain::default();
    for i in 0..bank::chain_count(&text).map_err(|e| err("chains".into(), e))? {
        bank::read_chain(&text, i, &mut chain).map_err(|e| err(format!("chain {}", i + 1), e))?;
    }
    Ok(text.into_bytes())
}

/// The factory wavetables as the firmware reads them from flash (SPEC §6.4): table 0, 1, … in id order, each
/// `TABLE_LEN` little-endian `i16`s, made by the same generator the core uses when it has no source.
pub fn wavetable_image() -> Vec<u8> {
    use synth_core::dsp::wavetable::{NUM_TABLES, TABLE_LEN, generate};
    let mut out = Vec::with_capacity(NUM_TABLES * TABLE_LEN * 2);
    let mut table = vec![0i16; TABLE_LEN];
    for id in 0..NUM_TABLES {
        generate(id, &mut table);
        out.extend(table.iter().flat_map(|s| s.to_le_bytes()));
    }
    out
}

/// The factory patch files, in name order (their position is their program number in the factory bank).
pub fn factory_files() -> Result<Vec<PathBuf>, String> {
    toml_files(FACTORY_DIR)
}

fn toml_files(dir: &str) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {dir}: {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    Ok(files)
}

pub fn multi_files() -> Result<Vec<PathBuf>, String> {
    toml_files(MULTI_DIR)
}

/// A multi from TOML: `name`, `[parts.N]` with `patch = "<factory file name>"` and `part.*` keys, and
/// `[settings]` with FX and master keys.
pub fn parse_multi(text: &str, factory: &[PathBuf]) -> Result<Multi, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {e}"))?;
    let mut m = Multi::new();
    for (key, value) in &table {
        match key.as_str() {
            "name" => {
                let name = value
                    .as_str()
                    .filter(|n| n.len() <= 15 && n.is_ascii())
                    .ok_or("`name`: up to 15 ASCII characters")?;
                m.name = [0; 16];
                m.name[..name.len()].copy_from_slice(name.as_bytes());
            }
            "parts" => {
                let parts = value.as_table().ok_or("`parts` must be a table of [parts.N]")?;
                for (n, part) in parts {
                    let i = n
                        .parse::<usize>()
                        .ok()
                        .filter(|i| (1..=8).contains(i))
                        .ok_or(format!("[parts.{n}]: N is 1..8"))?
                        - 1;
                    let part = part.as_table().ok_or(format!("[parts.{n}] must be a table"))?;
                    for (k, v) in part {
                        if k == "patch" {
                            let stem = v.as_str().ok_or(format!("[parts.{n}] patch must be a name"))?;
                            let program = factory
                                .iter()
                                .position(|f| f.file_stem().is_some_and(|s| s == stem))
                                .ok_or(format!("[parts.{n}]: no factory patch {stem:?}"))?;
                            m.parts[i].set(ids::PART_BANK, f32::from(FACTORY_BANK));
                            m.parts[i].set(ids::PART_PROGRAM, program as f32);
                            continue;
                        }
                        let d = params::by_key(k)
                            .filter(|d| d.scope == Scope::Part)
                            .ok_or(format!("[parts.{n}]: `{k}` is not a part parameter"))?;
                        m.parts[i].set(d.id, patch_toml::param_value(d, v)?);
                    }
                }
            }
            "settings" => {
                for (k, v) in value.as_table().ok_or("`settings` must be a table")? {
                    let d = params::by_key(k)
                        .filter(|d| matches!(d.scope, Scope::Fx | Scope::Master))
                        .ok_or(format!("[settings]: `{k}` is not an FX or master parameter"))?;
                    m.set(d.id, patch_toml::param_value(d, v)?);
                }
            }
            other => return Err(format!("unknown key `{other}`")),
        }
    }
    Ok(m)
}

/// The factory image: "JSF1", count u16, then per patch length u16 + `Patch::to_bytes`.
pub fn factory_image() -> Result<Vec<u8>, String> {
    let files = factory_files()?;
    if files.len() > 128 {
        return Err(format!("{} factory patches; a bank holds 128", files.len()));
    }
    let mut out = b"JSF1".to_vec();
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    for f in &files {
        let p = patch_toml::load(f)?;
        let mut buf = [0u8; 1024];
        let n = p.to_bytes(&mut buf).map_err(|e| format!("{}: {e:?}", f.display()))?;
        out.extend_from_slice(&(n as u16).to_le_bytes());
        out.extend_from_slice(&buf[..n]);
    }
    let multis = multi_files()?;
    out.extend_from_slice(b"JSM1");
    out.extend_from_slice(&(multis.len() as u16).to_le_bytes());
    for f in &multis {
        let text = std::fs::read_to_string(f).map_err(|e| format!("cannot read {}: {e}", f.display()))?;
        let m = parse_multi(&text, &files).map_err(|e| format!("{}: {e}", f.display()))?;
        let mut buf = [0u8; 2048];
        let n = m.to_bytes(&mut buf).map_err(|e| format!("{}: {e:?}", f.display()))?;
        out.extend_from_slice(&(n as u16).to_le_bytes());
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

/// `synth-host make-assets`
pub fn make_assets(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("usage: synth-host make-assets".to_string());
    }
    let image = factory_image()?;
    let path = Path::new(FACTORY_BIN);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, &image).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    println!(
        "wrote {}: {} factory patches, {} factory multis, {} bytes",
        path.display(),
        factory_count(&image),
        synth_core::storage::library::factory_multi_count(&image),
        image.len()
    );
    let tables = wavetable_image();
    std::fs::write(WAVETABLES_BIN, &tables).map_err(|e| format!("cannot write {WAVETABLES_BIN}: {e}"))?;
    println!(
        "wrote {WAVETABLES_BIN}: {} wavetables, {} bytes",
        synth_core::dsp::wavetable::NUM_TABLES,
        tables.len()
    );
    let drums = drum_bank_image()?;
    std::fs::write(DRUMS_JSON, &drums).map_err(|e| format!("cannot write {DRUMS_JSON}: {e}"))?;
    println!(
        "wrote {DRUMS_JSON}: {} drum patterns, {} bytes",
        synth_core::kit::bank::pattern_count(std::str::from_utf8(&drums).unwrap_or("")).unwrap_or(0),
        drums.len()
    );
    Ok(())
}

/// One patch as SysEx: a part dump (loads into part `part`, 0-based) or, with `store`, a patch dump into the library.
pub fn patch_sysex(p: &Patch, part: u8, store: Option<(u8, u8)>) -> Result<Vec<u8>, String> {
    let mut buf = [0u8; 1024];
    let n = p.to_bytes(&mut buf).map_err(|e| format!("{e:?}"))?;
    let mut w = Writer::new();
    match store {
        Some((bank, slot)) => {
            w.start(0x7F, cmd::PATCH_DUMP);
            w.byte(bank);
            w.byte(slot);
        }
        None => {
            w.start(0x7F, cmd::PART_DUMP);
            w.byte(part);
        }
    }
    w.packed(&buf[..n]);
    w.finish()
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "message too long".to_string())
}

/// `synth-host sysex <patch.toml> -o <out.syx> [--part N | --store BANK SLOT]`
pub fn sysex(args: &[String]) -> Result<(), String> {
    let usage = "usage: synth-host sysex <patch.toml> -o <out.syx> [--part N | --store BANK SLOT]";
    let (patch_path, out_path, rest) = match args {
        [p, flag, o, rest @ ..] if flag == "-o" => (p, o, rest),
        _ => return Err(usage.to_string()),
    };
    let num = |s: &String, max: u8| {
        s.parse::<u8>()
            .ok()
            .filter(|v| *v <= max)
            .ok_or_else(|| usage.to_string())
    };
    let (part, store) = match rest {
        [] => (0, None),
        [f, n] if f == "--part" => (num(n, 8)?.checked_sub(1).ok_or_else(|| usage.to_string())?, None),
        [f, b, s] if f == "--store" => (0, Some((num(b, 3)?, num(s, 127)?))),
        _ => return Err(usage.to_string()),
    };
    let p = patch_toml::load(Path::new(patch_path))?;
    let msg = patch_sysex(&p, part, store)?;
    std::fs::write(out_path, &msg).map_err(|e| format!("cannot write {out_path}: {e}"))?;
    println!("wrote {out_path}: {} bytes", msg.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use synth_core::midi::sysex::{Message, parse, unpack7};
    use synth_core::storage::library::factory_patch;

    // REQ: PAT-5
    #[test]
    fn factory_bin_is_current() {
        let on_disk = std::fs::read(FACTORY_BIN).unwrap_or_default();
        assert!(
            on_disk == factory_image().unwrap(),
            "firmware/assets/factory.bin is stale: run cargo run -p synth-host -- make-assets"
        );
    }

    // REQ: ENG-6
    #[test]
    fn wavetables_bin_is_current() {
        let on_disk = std::fs::read(WAVETABLES_BIN).unwrap_or_default();
        assert!(
            on_disk == wavetable_image(),
            "firmware/assets/wavetables.bin is stale: run cargo run -p synth-host -- make-assets"
        );
    }

    // REQ: DRM-3
    #[test]
    fn drums_json_is_current() {
        let on_disk = std::fs::read(DRUMS_JSON).unwrap_or_default();
        assert!(
            on_disk == drum_bank_image().unwrap(),
            "firmware/assets/drums.json is stale: run cargo run -p synth-host -- make-assets"
        );
    }

    // REQ: PAT-3, PAT-5
    #[test]
    fn factory_bank_has_every_patch_in_order() {
        let image = factory_image().unwrap();
        let files = factory_files().unwrap();
        assert!(files.len() >= 24);
        assert_eq!(factory_count(&image), files.len());
        for (i, f) in files.iter().enumerate() {
            assert_eq!(
                factory_patch(&image, i).unwrap(),
                patch_toml::load(f).unwrap(),
                "{}",
                f.display()
            );
        }
    }

    // REQ: PAT-2, PAT-3
    #[test]
    fn factory_multis_name_their_patches() {
        use synth_core::storage::library::{factory_multi, factory_multi_count};
        let image = factory_image().unwrap();
        let files = factory_files().unwrap();
        assert!(factory_multi_count(&image) >= 4);
        let m = factory_multi(&image, 0).unwrap();
        assert_eq!(&m.name[..12], b"Club Starter");
        let acid = files
            .iter()
            .position(|f| f.ends_with("025-sub-acid-bass.toml"))
            .unwrap();
        assert_eq!(m.parts[0].get(ids::PART_BANK), f32::from(FACTORY_BANK));
        assert_eq!(m.parts[0].get(ids::PART_PROGRAM), acid as f32);
        assert_eq!(m.get(ids::MASTER_TEMPO), 124.0);
        let err = parse_multi("[parts.1]\npatch = \"no-such\"", &files).unwrap_err();
        assert!(err.contains("no-such"), "{err}");
        assert!(
            parse_multi("[settings]\n\"amp.level\" = 1.0", &files).is_err(),
            "a patch key in [settings]"
        );
    }

    // REQ: MID-6
    #[test]
    fn patch_sysex_parses_back() {
        let p = patch_toml::load(&factory_files().unwrap()[0]).unwrap();
        let msg = patch_sysex(&p, 2, None).unwrap();
        let Ok(Message::PartDump { part: 2, packed }) = parse(&msg[1..msg.len() - 1], 0) else {
            panic!()
        };
        let mut buf = [0u8; 1024];
        let n = unpack7(packed, &mut buf).unwrap();
        assert_eq!(Patch::from_bytes(&buf[..n]).unwrap(), p);
        let msg = patch_sysex(&p, 0, Some((1, 99))).unwrap();
        assert!(matches!(
            parse(&msg[1..msg.len() - 1], 0),
            Ok(Message::PatchDump { bank: 1, slot: 99, .. })
        ));
    }
}

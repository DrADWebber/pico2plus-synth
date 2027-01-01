// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host kits` (SPEC §16.10, PLAN M8.28, REQ DRM-1): finds the drum kits in sample packs (zips or folders),
//! maps each kit's WAVs to roles by name (`kit::map`, SPEC §16.4) and writes one map file per kit, with a role table
//! to check the mapping on the PC. `--check` reads every mapped WAV through `kit::wav`, as the board will.
//!
//! **Which folders are kits** (SPEC §16.10, settled here): only `.wav` files count; a path with a part starting with
//! `.` or `_` (`__MACOSX/`, `._x.wav`, `__NI_SMPL_ADD__/`) or a folder named for loops (a word `loop`/`loops`) is
//! skipped. A folder's *category* subfolders are its subfolders without WAV-holding subfolders of their own (leaves),
//! **if at least half of them have a category name** (so `sr16_kik22` joins `sr16_snares`, but a pack folder of
//! machines doesn't swallow `AJK Percussion Synth`): a word (split at spaces, `-`, `_`, `.` and letter/digit changes,
//! a final `s` dropped) that is a role keyword of SPEC §16.4 or `cymbal`, `percussion`, `misc`, `fx`. Their WAVs belong
//! to the folder (`Bassdrums/01.wav`). A folder is a kit if it has WAVs directly or category subfolders; any other
//! subfolder holding WAVs is looked at the same way (a kit of its own: `Novation Drumstation/Kit00`). A kit is named
//! after its folder; when its parent sits beside other kits (the parent's parent directly holds a kit), the
//! parent's name goes in front (`Novation Drumstation Kit00`). Equal names get ` (2)`, ` (3)` ….

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use synth_core::fs::archive::{Archive, Location, Workspace};
use synth_core::kit::map::KitMap;
use synth_core::kit::wav::{WavError, WavFormat, WavReader};
use synth_core::kit::{ROLES, Role};

use crate::archive::{DiskFile, err, open_disk};

pub const USAGE: &str = "synth-host kits <zip or folder>… -o <dir> [--check]";

/// Words that make a subfolder a category folder (a final `s` is dropped before comparing).
const CATEGORY_WORDS: &[&str] = &[
    "kick",
    "bassdrum",
    "bd",
    "snare",
    "snaredrum",
    "sd",
    "hat",
    "hihat",
    "hh",
    "rim",
    "rimshot",
    "side",
    "clap",
    "cp",
    "crash",
    "cymbal",
    "cy",
    "ride",
    "tom",
    "cowbell",
    "bell",
    "cb",
    "clave",
    "cl",
    "cabasa",
    "shaker",
    "maraca",
    "shk",
    "tamb",
    "tambourine",
    "conga",
    "agogo",
    "block",
    "bongo",
    "triangle",
    "perc",
    "percussion",
    "misc",
    "fx",
];

/// A kit found in a pack: its name, its folder (a path inside the zip, or under the input folder's parent) and its
/// WAVs relative to that folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundKit {
    pub name: String,
    pub folder: String,
    pub files: Vec<String>,
}

/// The words of a folder name, lower case, each with a final `s` dropped.
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut digits = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if !cur.is_empty() && c.is_ascii_digit() != digits {
            out.push(std::mem::take(&mut cur));
        }
        digits = c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    for w in &mut out {
        if w.len() > 2 && w.ends_with('s') {
            w.pop();
        }
    }
    out
}

/// A folder name that says what kind of hits it holds (`Bassdrums`, `CYMBALS`, `sr16_hats22`, `Misc`).
pub fn is_category(name: &str) -> bool {
    words(name).iter().any(|w| CATEGORY_WORDS.contains(&w.as_str()))
}

/// A path to leave out: not a WAV, a hidden or system part, or inside a loops folder.
fn skipped(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let Some((file, dirs)) = parts.split_last() else {
        return true;
    };
    !file.to_ascii_lowercase().ends_with(".wav")
        || parts.iter().any(|p| p.starts_with('.') || p.starts_with('_'))
        || dirs.iter().any(|d| words(d).iter().any(|w| w == "loop"))
}

fn parent(dir: &str) -> Option<&str> {
    if dir.is_empty() {
        None
    } else {
        Some(dir.rfind('/').map_or("", |i| &dir[..i]))
    }
}

fn base(dir: &str) -> &str {
    dir.rfind('/').map_or(dir, |i| &dir[i + 1..])
}

/// The kits in a list of paths (`/` between folders), by the rule in the module docs, in path order.
pub fn find_kits(paths: &[String]) -> Vec<FoundKit> {
    // Each folder's own WAVs, and the folders that hold WAVs at any depth.
    let mut direct: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut holding: BTreeSet<&str> = BTreeSet::new();
    for p in paths.iter().filter(|p| !skipped(p)) {
        let (dir, file) = p.rfind('/').map_or(("", p.as_str()), |i| (&p[..i], &p[i + 1..]));
        direct.entry(dir).or_default().push(file);
        let mut d = Some(dir);
        while let Some(x) = d {
            holding.insert(x);
            d = parent(x);
        }
    }
    let children = |d: &str| -> Vec<&str> {
        holding
            .iter()
            .copied()
            .filter(|c| !c.is_empty() && parent(c) == Some(d))
            .collect()
    };
    let is_leaf = |d: &str| children(d).is_empty();
    // A folder's category subfolders (empty unless one of its leaves has a category name).
    let categories = |d: &str| -> Vec<&str> {
        let leaves: Vec<&str> = children(d).into_iter().filter(|c| is_leaf(c)).collect();
        if 2 * leaves.iter().filter(|c| is_category(base(c))).count() >= leaves.len().max(1) {
            leaves
        } else {
            Vec::new()
        }
    };
    let absorbed = |d: &str| parent(d).is_some_and(|p| categories(p).contains(&d));
    let is_kit = |d: &str| !absorbed(d) && (direct.contains_key(d) || !categories(d).is_empty());
    let mut kits = Vec::new();
    let mut names: HashMap<String, u32> = HashMap::new();
    for &d in &holding {
        if !is_kit(d) {
            continue;
        }
        let mut files: Vec<String> = direct
            .get(d)
            .map_or(Vec::new(), |f| f.iter().map(|s| s.to_string()).collect());
        for c in categories(d) {
            for f in direct.get(c).map_or(&[][..], |v| &v[..]) {
                files.push(format!("{}/{f}", base(c)));
            }
        }
        let own = if d.is_empty() { "kit" } else { base(d) };
        let mut name = match parent(d) {
            Some(p) if !p.is_empty() && parent(p).is_some_and(|g| children(g).iter().any(|s| is_kit(s))) => {
                format!("{} {own}", base(p))
            }
            _ => own.to_string(),
        };
        let n = names.entry(name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            name = format!("{name} ({n})");
        }
        kits.push(FoundKit {
            name,
            folder: d.to_string(),
            files,
        });
    }
    kits
}

/// Decodes a whole WAV file with `kit::wav` (as the board streams it, here in 4 KB pieces): its format and its mono
/// samples.
pub fn decode_wav(bytes: &[u8]) -> Result<(WavFormat, Vec<i16>), WavError> {
    let mut r = WavReader::new();
    let mut out = Vec::new();
    let mut buf = [0i16; 2048];
    for piece in bytes.chunks(4096) {
        let mut at = 0;
        while at < piece.len() {
            let p = r.feed(&piece[at..], &mut buf)?;
            out.extend_from_slice(&buf[..p.written]);
            at += p.consumed;
            if p.consumed == 0 && p.written == 0 {
                break;
            }
        }
    }
    r.finish()?;
    let format = r.format().ok_or(WavError::Truncated)?;
    Ok((format, out))
}

/// Where a pack's files are read from.
pub enum Store {
    /// A zip (or other archive `fs::archive` reads), with every file's place in it.
    Zip {
        path: String,
        disk: DiskFile,
        ws: Box<Workspace>,
        index: HashMap<String, Location>,
    },
    /// A folder on disk; paths are relative to `root`.
    Dir { root: PathBuf },
}

impl Store {
    /// Opens `input` (an archive, or a folder) and lists its files: paths inside the archive, or for a folder paths
    /// under its parent (so they start with the folder's name, as on the card under `/synth/kits/`).
    pub fn open(input: &str) -> Result<(Store, Vec<String>), String> {
        let p = Path::new(input);
        if p.is_dir() {
            let root = p.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            let top = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .ok_or_else(|| format!("{input}: not a folder with a name"))?;
            let mut files = Vec::new();
            walk(p, &top, &mut files)?;
            files.sort();
            return Ok((Store::Dir { root }, files));
        }
        let mut disk = open_disk(input)?;
        let mut ws = Box::new(Workspace::new());
        let mut index = HashMap::new();
        let mut files = Vec::new();
        {
            let archive = Archive::open(&mut disk, &mut ws, input.as_bytes()).map_err(|e| err(input, e))?;
            archive
                .list(&mut disk, &mut ws, |e| {
                    if !e.name_truncated {
                        let name = String::from_utf8_lossy(e.name).into_owned();
                        index.insert(name.clone(), e.location);
                        files.push(name);
                    }
                    true
                })
                .map_err(|e| err(input, e))?;
        }
        Ok((
            Store::Zip {
                path: input.to_string(),
                disk,
                ws,
                index,
            },
            files,
        ))
    }

    /// The bytes of one file (a path as `open` listed it).
    pub fn read(&mut self, file: &str) -> Result<Vec<u8>, String> {
        match self {
            Store::Dir { root } => {
                let p = root.join(file);
                std::fs::read(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
            }
            Store::Zip { path, disk, ws, index } => {
                let loc = *index.get(file).ok_or_else(|| format!("{path}: no {file}"))?;
                let size = usize::try_from(loc.size).map_err(|_| format!("{file}: too big"))?;
                let mut out = vec![0u8; size];
                let archive = Archive::open(disk, ws, path.as_bytes()).map_err(|e| err(path, e))?;
                archive
                    .extract(disk, ws, &loc, &mut out)
                    .map_err(|e| format!("{path}: {file}: {}", e.message()))?;
                Ok(out)
            }
        }
    }
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let rel = format!("{rel}/{name}");
        if path.is_dir() {
            walk(&path, &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// `folder/file`, or `file` when the kit is at the top.
pub fn join(folder: &str, file: &str) -> String {
    if folder.is_empty() {
        file.to_string()
    } else {
        format!("{folder}/{file}")
    }
}

/// The map of one found kit: mapped by name, with its source (the archive's file name, empty for a folder) and
/// folder. Errors if the folder or source is too long for a map.
pub fn map_kit(kit: &FoundKit, source: &str) -> Result<Box<KitMap>, String> {
    let mut map = Box::new(KitMap::new());
    let files: Vec<&str> = kit.files.iter().map(String::as_str).collect();
    map.map_by_name(&kit.name, &files);
    map.source
        .push_str(source)
        .map_err(|_| format!("{}: source name too long", kit.name))?;
    map.folder
        .push_str(&kit.folder)
        .map_err(|_| format!("{}: folder path too long", kit.name))?;
    Ok(map)
}

/// A file name for a kit's map: its name with characters that don't belong in a file name replaced.
pub fn map_file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    format!("{}.json", clean.trim())
}

/// The roles filled, alternates and unmapped files of a map.
pub fn counts(map: &KitMap) -> (usize, usize, usize) {
    let filled = map.roles.iter().filter(|f| !f.is_empty()).count();
    let alts = map.alts.iter().map(|a| a.len()).sum();
    (filled, alts, map.unmapped.len())
}

/// The role table of one kit: a header line, then `role=file` (with `+N` alternates) packed into lines.
pub fn table(map: &KitMap, files: usize) -> String {
    let (filled, alts, unmapped) = counts(map);
    let dropped = files.saturating_sub(filled + alts + unmapped);
    let mut out = format!(
        "{}: {filled}/{ROLES} roles, {alts} alts, {unmapped} unmapped{}",
        map.name.as_str(),
        if dropped > 0 {
            format!(" (+{dropped} dropped)")
        } else {
            String::new()
        }
    );
    let missing: Vec<&str> = [Role::Kick, Role::Snare, Role::HatC, Role::HatO, Role::Clap]
        .iter()
        .filter(|r| map.file(**r).is_empty())
        .map(|r| r.name())
        .collect();
    if !missing.is_empty() {
        out += &format!("; no {}", missing.join(", "));
    }
    let mut line = String::from("   ");
    for r in Role::ALL {
        let f = map.file(r);
        if f.is_empty() {
            continue;
        }
        let n = map.alts[r.index()].len();
        let item = if n > 0 {
            format!(" {}={f} (+{n})", r.name())
        } else {
            format!(" {}={f}", r.name())
        };
        if line.len() + item.len() > 118 && line.len() > 3 {
            out += &format!("\n{line}");
            line = String::from("   ");
        }
        line += &item;
    }
    if line.len() > 3 {
        out += &format!("\n{line}");
    }
    out
}

/// `synth-host kits <zip or folder>… -o <dir> [--check]`
pub fn run(args: &[String]) -> Result<(), String> {
    let mut inputs = Vec::new();
    let mut out_dir: Option<String> = None;
    let mut check = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out_dir = Some(it.next().ok_or(USAGE)?.clone()),
            "--check" => check = true,
            s if s.starts_with('-') => return Err(USAGE.to_string()),
            s => inputs.push(s.to_string()),
        }
    }
    let (Some(out_dir), false) = (out_dir, inputs.is_empty()) else {
        return Err(USAGE.to_string());
    };
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("cannot create {out_dir}: {e}"))?;
    let (mut kits_n, mut read_n, mut bad_n) = (0, 0, 0);
    for input in &inputs {
        let (mut store, files) = Store::open(input)?;
        let source = match store {
            Store::Zip { .. } => Path::new(input)
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            Store::Dir { .. } => String::new(),
        };
        for kit in find_kits(&files) {
            let map = match map_kit(&kit, &source) {
                Ok(m) => m,
                Err(e) => {
                    println!("skipped: {e}");
                    continue;
                }
            };
            let mut buf = vec![0u8; 64 * 1024];
            let n = map
                .write_json(&mut buf)
                .map_err(|_| format!("{}: map too big", kit.name))?;
            let path = Path::new(&out_dir).join(map_file_name(&kit.name));
            std::fs::write(&path, &buf[..n]).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            kits_n += 1;
            println!("{}", table(&map, kit.files.len()));
            if check {
                for r in Role::ALL {
                    let f = map.file(r);
                    let alts = map.alts[r.index()].iter().map(|a| a.as_str());
                    for file in std::iter::once(f).chain(alts).filter(|f| !f.is_empty()) {
                        read_n += 1;
                        let res = store
                            .read(&join(&kit.folder, file))
                            .and_then(|b| decode_wav(&b).map_err(|e| format!("{e:?}")));
                        match res {
                            Ok((_, s)) if !s.is_empty() => {}
                            Ok(_) => {
                                bad_n += 1;
                                println!("   ! {file}: no samples");
                            }
                            Err(e) => {
                                bad_n += 1;
                                println!("   ! {file}: {e}");
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{kits_n} kits, maps in {out_dir}");
    if check {
        println!("check: {read_n} mapped WAVs read, {bad_n} failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    // REQ: DRM-1
    #[test]
    fn category_folders_are_found_by_their_words() {
        for yes in [
            "Bassdrums",
            "CYMBALS",
            "SNARES",
            "Toms",
            "Percussion",
            "Misc",
            "FX",
            "sr16_hats22",
            "BASSDRUM",
        ] {
            assert!(is_category(yes), "{yes}");
        }
        for no in [
            "Kit00",
            "MT-32",
            "DrumTraks",
            "sr16_kik22",
            "Acetone Rhythm Ace",
            "mxr185",
        ] {
            assert!(!is_category(no), "{no}");
        }
    }

    // REQ: DRM-1
    #[test]
    fn kits_are_folders_with_wavs_directly_or_in_category_subfolders() {
        let root = "Pack/Machines";
        let list: Vec<String> = [
            // Hits directly in the machine's folder, plus a non-category subfolder: two kits.
            "Linn LM1/LinnKick.wav",
            "Linn LM1/LinnSnare.wav",
            "Linn LM1/MT-32/Kick.wav",
            // Category subfolders only; one has an odd name and joins its siblings (2 of 3 are category names).
            "Emu SP12/BASSDRUM/Kick 1.wav",
            "Emu SP12/SNARES/Snare 1.wav",
            "Emu SP12/sr_kik/Kik 2.wav",
            // Machines with their hits directly in their folders, one with a category word in its name: not
            // categories of the pack folder (fewer than half of its leaves have category names).
            "AJK Percussion Synth/Hit.wav",
            "Oberheim DX/DXKick.wav",
            "Roland CR-78/CR78Kick.wav",
            "Yamaha RX11/RX11Kick.wav",
            // Numbered kits: each its own kit, named with the machine in front.
            "Drumstation/Kit00/BD.wav",
            "Drumstation/Kit01/BD.wav",
            // Left out: resource forks, system folders, loops, other files.
            "Linn LM1/._LinnKick.wav",
            "Linn LM1/loops/Beat 1.wav",
            "Emu SP12/__NI_SMPL_ADD__/x.wav",
            "Linn LM1/notes.txt",
        ]
        .iter()
        .map(|p| format!("{root}/{p}"))
        .chain(["__MACOSX/Pack/Machines/Linn LM1/._LinnKick.wav".to_string()])
        .collect();
        let kits = find_kits(&list);
        let got: Vec<(&str, &str, Vec<&str>)> = kits
            .iter()
            .map(|k| {
                (
                    k.name.as_str(),
                    k.folder.as_str(),
                    k.files.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "AJK Percussion Synth",
                    "Pack/Machines/AJK Percussion Synth",
                    vec!["Hit.wav"]
                ),
                ("Drumstation Kit00", "Pack/Machines/Drumstation/Kit00", vec!["BD.wav"]),
                ("Drumstation Kit01", "Pack/Machines/Drumstation/Kit01", vec!["BD.wav"]),
                (
                    "Emu SP12",
                    "Pack/Machines/Emu SP12",
                    vec!["BASSDRUM/Kick 1.wav", "SNARES/Snare 1.wav", "sr_kik/Kik 2.wav"]
                ),
                (
                    "Linn LM1",
                    "Pack/Machines/Linn LM1",
                    vec!["LinnKick.wav", "LinnSnare.wav"]
                ),
                ("Linn LM1 MT-32", "Pack/Machines/Linn LM1/MT-32", vec!["Kick.wav"]),
                ("Oberheim DX", "Pack/Machines/Oberheim DX", vec!["DXKick.wav"]),
                ("Roland CR-78", "Pack/Machines/Roland CR-78", vec!["CR78Kick.wav"]),
                ("Yamaha RX11", "Pack/Machines/Yamaha RX11", vec!["RX11Kick.wav"]),
            ]
        );
    }

    // REQ: DRM-1
    #[test]
    fn a_single_kit_folder_and_equal_names() {
        // A folder given on its own (paths start with its name): one kit, no prefix.
        let kits = find_kits(&paths(&["TR-808/BD.wav", "TR-808/Cymbals/CY.wav"]));
        assert_eq!(kits.len(), 1);
        assert_eq!((kits[0].name.as_str(), kits[0].folder.as_str()), ("TR-808", "TR-808"));
        assert_eq!(kits[0].files, paths(&["BD.wav", "Cymbals/CY.wav"]));
        // Two kits of the same name in different places.
        let kits = find_kits(&paths(&["a/808/BD.wav", "b/808/BD.wav"]));
        let names: Vec<&str> = kits.iter().map(|k| k.name.as_str()).collect();
        assert_eq!(names, ["808", "808 (2)"]);
    }

    // REQ: DRM-1
    #[test]
    fn a_found_kit_maps_by_name_and_its_map_reads_back() {
        let kit = FoundKit {
            name: "Oberheim DMX".to_string(),
            folder: "Pack/Oberheim DMX".to_string(),
            files: paths(&[
                "DMXKick01.wav",
                "DMXKick02.wav",
                "DMXSnare.wav",
                "Cymbals/Crash.wav",
                "Noise.wav",
            ]),
        };
        let map = map_kit(&kit, "pack.zip").unwrap();
        assert_eq!(map.file(Role::Kick), "DMXKick01.wav");
        assert_eq!(map.file(Role::Kick2), "DMXKick02.wav");
        assert_eq!(map.file(Role::Crash), "Cymbals/Crash.wav");
        assert_eq!(counts(&map), (4, 0, 1));
        let mut buf = vec![0u8; 16 * 1024];
        let n = map.write_json(&mut buf).unwrap();
        let mut back = KitMap::new();
        back.parse_into(&buf[..n]).unwrap();
        assert_eq!(
            (back.source.as_str(), back.folder.as_str()),
            ("pack.zip", "Pack/Oberheim DMX")
        );
        assert_eq!(back.file(Role::Snare), "DMXSnare.wav");
        let t = table(&map, kit.files.len());
        assert!(
            t.starts_with("Oberheim DMX: 4/21 roles, 0 alts, 1 unmapped; no hat_c, hat_o, clap"),
            "{t}"
        );
        assert!(t.contains("kick=DMXKick01.wav"), "{t}");
        assert_eq!(map_file_name("Sound Master, Memory/88"), "Sound Master, Memory_88.json");
    }

    // REQ: DRM-1
    #[test]
    fn wavs_decode_whole_through_the_streaming_reader() {
        let samples: Vec<i16> = (0..10_000).map(|i| (i % 300) as i16 * 50).collect();
        let bytes = crate::kit_play::tests::wav_bytes(22_050, &samples);
        let (f, out) = decode_wav(&bytes).unwrap();
        assert_eq!((f.rate, out.len()), (22_050, samples.len()));
        assert_eq!(out, samples);
        assert_eq!(decode_wav(&bytes[..bytes.len() - 1]).unwrap_err(), WavError::Truncated);
        assert_eq!(decode_wav(b"not a wav file at all").unwrap_err(), WavError::NotWav);
    }
}

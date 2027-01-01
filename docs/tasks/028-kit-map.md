## Task 028: drum kits mapped by file name  (PLAN M8.28, REQ DRM-1)

### Goal
The second piece of the drum machine (SPEC §16): in `synth-core` (no_std, no heap), `kit/map.rs` with the `KitMap`
type and **mapping by name**: given the WAV file names of one kit folder (the IV pack's
`Bassdrum-01.wav`, `DMXKick01.wav`, `Hat Closed-02.wav`, …) and the machine's name, choose one file per role (SPEC
§16.2), the alternates of each role, and the files no role took. **All the code and all the tests are given below;
your work is to put them in place and make the checks pass**. A script then plants 25 small bugs in the given code,
and the tests must catch every one. (Task 028b adds reading and writing the map files to the same file later: not
now.)

### Before you start (the person handing over does this)
`dev/task-start.sh 028` in your copy of the tree.

### Read first
- `crates/synth-core/src/kit/mod.rs` (the `Role` enum, `ROLES`, `Role::ALL`, `Role::index()`, `Role::name()`).
- SPEC §16.4 *Mapping by name* only if you want the background: the rules below are what counts.
- Nothing else.

### Files
- Create: `crates/synth-core/src/kit/map.rs` (the code below, then the test module below at its end).
- Change: `crates/synth-core/src/kit/mod.rs`: add the line `pub mod map;` (and an empty line after it) directly above
  the line `/// The number of roles (SPEC §16.2).` Leave every other line as it is (other `pub mod` lines may be there).
- Your report: `docs/tasks/028-kit-map-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/028-map.tsv`.

### Behaviour (what the given code does; the tests check it)
1. **Tokens.** A file's name without its folder and without its extension (`.wav`) is split into tokens at spaces,
   `-`, `_`, `.`, between letters and digits, before a capital that follows a lower-case letter, and before the
   last capital of a run of capitals that is followed by a lower-case letter: `DMXKick01` → `DMX Kick 01`,
   `TR-808Hat_C01` → `TR 808 Hat C 01`, `DrumulatorETomHi` → `Drumulator E Tom Hi`. At most 12 tokens.
2. **Machine words.** The machine name is split the same way (`"Linn LinnDrum"` → `Linn Linn Drum`). Tokens at the
   **start** of a file's name that are machine words (case-insensitive) are removed, and the file counts as
   *machine-prefixed* (`LinnKick01` → `Kick 01`, prefixed). Machine words later in the name stay
   (`Ride DMX 01` is not prefixed), so `"Emu SP12"`'s `12` never eats `Bassdrum-12`'s number.
3. **Number.** The last token made only of digits (after step 2), as a number; 0 when there is none.
4. **Keyword table** (`RULES` in the code, case-insensitive, whole tokens): the first rule that matches wins. A rule
   matches when one token is in its first list and (if its second list isn't empty) one token is in the second list.
   Kicks, snares, toms without hi/mid/lo and congas without hi/lo go to a **family** instead of one role.
5. **Folder.** Only when the name matches no rule: the name of the file's own folder (the last one in the path) is
   split into tokens, a final `s` is taken off each token longer than 2 bytes (`Bassdrums` → `Bassdrum`, `Bds` → `Bd`,
   `Rs` stays), and the table is tried on those. Still nothing: the file is **unmapped**.
6. **Order.** All matched files are sorted by: target (single roles first, in `Role` order, then the families),
   machine-prefixed before generic, lower number first, then the order of the input list.
7. **Placing**, in that order: a file goes to the first **empty** role of its target (a single role: that role; a
   family: `[kick, kick2]`, `[snare, snare2]`, `[tom_hi, tom_mid, tom_lo]`, `[conga_hi, conga_lo]`); when its roles
   are all full it becomes an **alternate** of the target's first role. So the second kick fills `kick2`, numbered
   toms fill whichever tom roles named toms (`Tom L`) left free, from high to low.
8. **Limits.** At most `ALTS_MAX` (4) alternates per role and `UNMAPPED_MAX` (32) unmapped files (the rest are
   dropped); paths longer than `FILE_MAX` (48) bytes and files after the first `FILES_MAX` (640) are ignored
   altogether. `map_by_name` clears the map first and sets `name` to the machine name (cut to `NAME_MAX`, 48 bytes).

### The code (use it as given: `dev/mutations/028-map.tsv` finds its lines by their exact text)
Copy the block into the new file, then run `cargo fmt --all` (it should change nothing in this part).

#### `crates/synth-core/src/kit/map.rs`

```rust
//! Kit maps (SPEC §16.3, §16.4, PLAN M8.28, REQ DRM-1): which WAV file of a kit folder plays each role.
//!
//! `KitMap::map_by_name` chooses the files from their names (SPEC §16.4); `KitMap::parse_into` reads a map file
//! (`/synth/kits/maps/<kit>.json`, SPEC §16.3) with `config.rs`'s JSON reader, and `KitMap::write_json` writes one.
//! No heap: every string has a stated maximum length and every list a maximum count.

use heapless::{String, Vec};

use super::{ROLES, Role};

/// `name`, bytes.
pub const NAME_MAX: usize = 48;
/// `source` and `folder`, bytes.
pub const PATH_MAX: usize = 128;
/// A file's path relative to `folder` (`"Bassdrums/LinnKick01.wav"`), bytes.
pub const FILE_MAX: usize = 48;
/// Alternates kept per role.
pub const ALTS_MAX: usize = 4;
/// Unmapped files kept.
pub const UNMAPPED_MAX: usize = 32;
/// Files `map_by_name` looks at; the ones after are ignored.
pub const FILES_MAX: usize = 640;
/// Tokens of one name that are looked at.
const TOKENS_MAX: usize = 12;

/// A file's path relative to the kit's folder.
pub type FileName = String<FILE_MAX>;

/// One kit: a file per role, the alternates, level, pan and tune per role, and the files no role took.
#[derive(Clone, PartialEq, Debug)]
pub struct KitMap {
    pub name: String<NAME_MAX>,
    pub source: String<PATH_MAX>,
    pub folder: String<PATH_MAX>,
    /// The file of each role, at `Role::index()`; empty: the role is silent.
    pub roles: [FileName; ROLES],
    /// The other candidates for each role.
    pub alts: [Vec<FileName, ALTS_MAX>; ROLES],
    /// dB, LEVEL_MIN..=LEVEL_MAX (0: as recorded).
    pub level: [f32; ROLES],
    /// -1 (left) ..= 1 (right).
    pub pan: [f32; ROLES],
    /// Semitones.
    pub tune: [i8; ROLES],
    pub unmapped: Vec<FileName, UNMAPPED_MAX>,
}

const NO_FILE: FileName = String::new();
const NO_ALTS: Vec<FileName, ALTS_MAX> = Vec::new();

impl Default for KitMap {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Mapping by name (SPEC §16.4)

/// Where the files of a rule go: a role (`Role as u8`), or one of `FAMILIES` (`ROLES as u8 + n`).
const KICKS: u8 = ROLES as u8;
const SNARES: u8 = KICKS + 1;
const TOMS: u8 = KICKS + 2;
const CONGAS: u8 = KICKS + 3;

/// A family's files fill its roles in order (the first free one); the rest go to the first role's alternates.
static FAMILIES: [&[Role]; 4] = [
    &[Role::Kick, Role::Kick2],
    &[Role::Snare, Role::Snare2],
    &[Role::TomHi, Role::TomMid, Role::TomLo],
    &[Role::CongaHi, Role::CongaLo],
];
static ALL: [Role; ROLES] = Role::ALL;

/// A name matches when one of its tokens is in `any` and (unless `with` is empty) one is in `with`.
struct Rule {
    to: u8,
    any: &'static [&'static str],
    with: &'static [&'static str],
}

const fn rule(to: u8, any: &'static [&'static str], with: &'static [&'static str]) -> Rule {
    Rule { to, any, with }
}

const fn one(role: Role) -> u8 {
    role as u8
}

/// The keyword table: the first rule that matches wins.
static RULES: [Rule; 24] = [
    rule(one(Role::HatP), &["pedal", "hhp"], &[]),
    rule(one(Role::HatP), &["hat"], &["p"]),
    rule(one(Role::HatO), &["open", "oh", "ohh"], &[]),
    rule(one(Role::HatO), &["hat"], &["o"]),
    rule(one(Role::HatC), &["closed", "ch", "chh", "hat", "hh"], &[]),
    rule(KICKS, &["kick", "bassdrum", "bd"], &[]),
    rule(KICKS, &["bass"], &["drum"]),
    rule(one(Role::Rim), &["rim", "rimshot", "side", "sidestick", "rs"], &[]),
    rule(SNARES, &["snare", "snaredrum", "sd"], &[]),
    rule(one(Role::Clap), &["clap", "cp"], &[]),
    rule(one(Role::Crash), &["crash", "cymbal", "cy"], &[]),
    rule(one(Role::Ride), &["ride"], &[]),
    rule(one(Role::TomHi), &["tom"], &["hi", "high", "h"]),
    rule(one(Role::TomMid), &["tom"], &["mid", "m"]),
    rule(one(Role::TomLo), &["tom"], &["lo", "low", "l", "floor"]),
    rule(TOMS, &["tom"], &[]),
    rule(one(Role::Cowbell), &["cowbell", "cow", "bell", "cb"], &[]),
    rule(one(Role::Clave), &["clave", "claves", "cl"], &[]),
    rule(one(Role::Shaker), &["cabasa", "shaker", "maracas", "shk"], &[]),
    rule(one(Role::Tamb), &["tamb", "tambourine", "tamborine"], &[]),
    rule(one(Role::CongaHi), &["conga"], &["hi", "high", "h"]),
    rule(one(Role::CongaLo), &["conga"], &["lo", "low", "l"]),
    rule(CONGAS, &["conga"], &[]),
    rule(
        one(Role::Perc),
        &[
            "agogo",
            "block",
            "bongo",
            "triangle",
            "timbale",
            "timb",
            "perc",
            "percussion",
        ],
        &[],
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sep,
    Digit,
    Upper,
    Lower,
}

fn kind(c: u8) -> Kind {
    match c {
        b' ' | b'-' | b'_' | b'.' => Kind::Sep,
        b'0'..=b'9' => Kind::Digit,
        b'A'..=b'Z' => Kind::Upper,
        _ => Kind::Lower,
    }
}

/// Splits `s` at spaces, `-`, `_` and `.`, between letters and digits, before an upper-case letter that follows a
/// lower-case one, and before the last capital of a run of capitals followed by a lower-case letter
/// (`DMXKick01` → `DMX` `Kick` `01`). Empty tokens are skipped; tokens after `TOKENS_MAX` are dropped.
fn tokens(s: &str) -> Vec<&str, TOKENS_MAX> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        let here = kind(c);
        let prev = if i > start {
            b.get(i - 1).map(|&p| kind(p))
        } else {
            None
        };
        let next = b.get(i + 1).map(|&n| kind(n));
        let cut = match (prev, here) {
            (_, Kind::Sep) => true,
            (None, _) => false,
            (Some(Kind::Digit), Kind::Digit) => false,
            (Some(Kind::Digit), _) | (Some(_), Kind::Digit) => true,
            (Some(Kind::Lower), Kind::Upper) => true,
            (Some(Kind::Upper), Kind::Upper) => next == Some(Kind::Lower),
            _ => false,
        };
        if cut {
            if let Some(t) = s.get(start..i).filter(|t| !t.is_empty()) {
                let _ = out.push(t);
            }
            start = if here == Kind::Sep { i + 1 } else { i };
        }
    }
    if let Some(t) = s.get(start..).filter(|t| !t.is_empty()) {
        let _ = out.push(t);
    }
    out
}

fn has(tokens: &[&str], words: &[&str]) -> bool {
    tokens.iter().any(|t| words.iter().any(|w| t.eq_ignore_ascii_case(w)))
}

/// The first rule that matches `tokens`.
fn classify(tokens: &[&str]) -> Option<u8> {
    RULES
        .iter()
        .find(|r| has(tokens, r.any) && (r.with.is_empty() || has(tokens, r.with)))
        .map(|r| r.to)
}

/// A folder's token without one final `s` (`Bassdrums` → `Bassdrum`), when it is longer than 2 bytes.
fn singular(t: &str) -> &str {
    if t.len() > 2 && (t.ends_with('s') || t.ends_with('S')) {
        t.get(..t.len() - 1).unwrap_or(t)
    } else {
        t
    }
}

/// One file that matched a rule, with its sort key.
#[derive(Clone, Copy)]
struct Cand {
    to: u8,
    generic: bool,
    number: u32,
    file: u16,
}

/// What `path` (relative to the kit's folder) is: its rule's target, whether its name starts with the machine's
/// words, and its number (the last token of digits, 0 without one).
fn classify_file(path: &str, machine: &[&str]) -> Option<(u8, bool, u32)> {
    let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
    let folder = folder.rsplit_once('/').map_or(folder, |(_, f)| f);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut t = tokens(stem);
    let mut lead = 0;
    while lead < t.len() && t.get(lead).is_some_and(|w| has(machine, &[*w])) {
        lead += 1;
    }
    let rest = t.get(lead..).unwrap_or(&[]);
    let number = rest
        .iter()
        .rev()
        .find(|w| w.bytes().all(|c| c.is_ascii_digit()))
        .map_or(0, |w| {
            w.bytes()
                .fold(0_u32, |n, c| n.saturating_mul(10).saturating_add(u32::from(c - b'0')))
        });
    let to = match classify(rest) {
        Some(to) => to,
        None => {
            t = tokens(folder);
            for w in t.iter_mut() {
                *w = singular(w);
            }
            classify(&t)?
        }
    };
    Some((to, lead > 0, number))
}

/// The roles a target fills, in order.
fn targets(to: u8) -> &'static [Role] {
    let i = usize::from(to);
    match FAMILIES.get(i.wrapping_sub(ROLES)) {
        Some(f) => f,
        None => ALL.get(i..=i).unwrap_or(&[]),
    }
}

impl KitMap {
    /// An empty map: no name, no files, level, pan and tune 0.
    pub const fn new() -> Self {
        KitMap {
            name: String::new(),
            source: String::new(),
            folder: String::new(),
            roles: [NO_FILE; ROLES],
            alts: [NO_ALTS; ROLES],
            level: [0.0; ROLES],
            pan: [0.0; ROLES],
            tune: [0; ROLES],
            unmapped: Vec::new(),
        }
    }

    /// Back to `KitMap::new()`, in place.
    pub fn clear(&mut self) {
        self.name.clear();
        self.source.clear();
        self.folder.clear();
        for i in 0..ROLES {
            self.roles[i].clear();
            self.alts[i].clear();
            self.level[i] = 0.0;
            self.pan[i] = 0.0;
            self.tune[i] = 0;
        }
        self.unmapped.clear();
    }

    /// The file that plays `role` (empty: none).
    pub fn file(&self, role: Role) -> &str {
        &self.roles[role.index()]
    }

    /// Maps the WAV files of one kit folder by their names (SPEC §16.4). `files` are paths relative to the folder
    /// (`"Bassdrums/01.wav"`); `machine` is the kit's name (`"Oberheim DMX"`), which also becomes `name` (cut to
    /// `NAME_MAX` bytes). Clears the map first. Paths longer than `FILE_MAX` and files after the first `FILES_MAX`
    /// are ignored; alternates beyond `ALTS_MAX` per role and unmapped files beyond `UNMAPPED_MAX` are dropped.
    pub fn map_by_name(&mut self, machine: &str, files: &[&str]) {
        self.clear();
        for c in machine.chars() {
            if self.name.push(c).is_err() {
                break;
            }
        }
        let machine = tokens(machine);
        let mut cands: Vec<Cand, FILES_MAX> = Vec::new();
        for (i, &path) in files.iter().enumerate().take(FILES_MAX) {
            if path.len() > FILE_MAX {
                continue;
            }
            match classify_file(path, &machine) {
                Some((to, prefixed, number)) => {
                    let _ = cands.push(Cand {
                        to,
                        generic: !prefixed,
                        number,
                        file: i as u16,
                    });
                }
                None => {
                    let _ = self.unmapped.push(file_name(path));
                }
            }
        }
        // Roles before families; the machine's own names first; then the lowest number; then the list's order.
        cands.sort_unstable_by_key(|c| (c.to, c.generic, c.number, c.file));
        for c in cands.iter() {
            if let Some(path) = files.get(usize::from(c.file)) {
                self.place(targets(c.to), path);
            }
        }
    }

    /// `path` fills the first free role of `roles`, or else becomes an alternate of the first.
    fn place(&mut self, roles: &[Role], path: &str) {
        if let Some(r) = roles.iter().find(|r| self.roles[r.index()].is_empty()) {
            self.roles[r.index()] = file_name(path);
        } else if let Some(r) = roles.first() {
            let _ = self.alts[r.index()].push(file_name(path));
        }
    }
}

/// `path` as a `FileName` (empty if it is too long).
fn file_name(path: &str) -> FileName {
    let mut f = FileName::new();
    if f.push_str(path).is_err() {
        f.clear();
    }
    f
}
```

### Tests to add
Put this module at the end of `map.rs`, as it is. The long lines are fine: `cargo fmt --all` wraps them. Do not
change any value: each one was checked against the code above.

What they prove: `names_split_into_tokens` (rule 1), `the_keyword_table_first_match_wins` (rule 4, the order of the
table), `the_oberheim_dmx_folder`, `the_linndrum_folder_with_subfolders` and `the_drumulator_folder` (real folders of
the IV pack, names only: rules 2–7 together), `machine_names_first_then_the_lowest_number` (rules 2, 3, 6),
`numbered_toms_and_congas_spread_from_high` (rule 7), `the_folder_counts_when_the_name_does_not` (rule 5),
`files_and_lists_are_capped` (rule 8).

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    /// Maps `files` for `machine`.
    fn map(machine: &str, files: &[&str]) -> KitMap {
        let mut k = KitMap::new();
        k.map_by_name(machine, files);
        k
    }

    /// The role that took the only file `path` (None: unmapped).
    fn role_of(path: &str) -> Option<Role> {
        let k = map("", &[path]);
        Role::ALL.iter().copied().find(|&r| k.file(r) == path)
    }

    fn alts(k: &KitMap, r: Role) -> StdVec<&str> {
        k.alts[r.index()].iter().map(|f| f.as_str()).collect()
    }

    fn unmapped(k: &KitMap) -> StdVec<&str> {
        k.unmapped.iter().map(|f| f.as_str()).collect()
    }

    /// Checks every role: `want` lists (role, file, alternates); all other roles are empty.
    fn check(k: &KitMap, want: &[(Role, &str, &[&str])]) {
        for r in Role::ALL {
            match want.iter().find(|w| w.0 == r) {
                Some(&(_, file, a)) => {
                    assert_eq!(k.file(r), file, "{}", r.name());
                    assert_eq!(alts(k, r), a, "{} alts", r.name());
                }
                None => {
                    assert_eq!(k.file(r), "", "{}", r.name());
                    assert!(k.alts[r.index()].is_empty(), "{} alts", r.name());
                }
            }
        }
    }

    /// The Oberheim DMX folder of the IV pack (names only).
    const DMX: [&str; 38] = [
        "Bassdrum-01.wav", "Bassdrum-02.wav", "Bassdrum-03.wav", "Cabasa.wav", "Clap.wav", "Crash.wav",
        "DMXCabasa.wav", "DMXClap.wav", "DMXCrash.wav", "DMXHat_C.wav", "DMXHat_O.wav", "DMXKick01.wav",
        "DMXKick02.wav", "DMXRide.wav", "DMXRim.wav", "DMXSnare01.wav", "DMXSnare02.wav", "DMXSnare03.wav",
        "DMXTamborine.wav", "DMXTimbaleHi.wav", "DMXTimbaleLo.wav", "DMXTomHi.wav", "DMXTomLo.wav", "DMXTomMid.wav",
        "Hat Closed.wav", "Hat Open.wav", "Ride.wav", "Rim Shot.wav", "Snaredrum-01.wav", "Snaredrum-02.wav",
        "Snaredrum-03.wav", "Tamborine.wav", "Timbale H.wav", "Timbale L.wav", "Timbale M.wav", "Tom H.wav",
        "Tom L.wav", "Tom M.wav",
    ];

    // REQ: DRM-1
    #[test]
    fn names_split_into_tokens() {
        let t = |s: &str| -> StdVec<StdString> { tokens(s).iter().map(|x| StdString::from(*x)).collect() };
        assert_eq!(t("DMXKick01"), ["DMX", "Kick", "01"]);
        assert_eq!(t("TR-808Hat_C01"), ["TR", "808", "Hat", "C", "01"]);
        assert_eq!(t("Hat Closed-02"), ["Hat", "Closed", "02"]);
        assert_eq!(t("DrumulatorETomHi"), ["Drumulator", "E", "Tom", "Hi"]);
        assert_eq!(t("BASSDRUM"), ["BASSDRUM"]);
        assert_eq!(t("Bassdrum12x"), ["Bassdrum", "12", "x"]);
        assert_eq!(t("  a--b.._c "), ["a", "b", "c"]);
        assert_eq!(t("Café2"), ["Café", "2"]);
        assert!(t("").is_empty());
        assert!(t(" -_.").is_empty());
        assert_eq!(t("a b c d e f g h i j k l m n").len(), 12);
    }

    // REQ: DRM-1
    #[test]
    fn the_keyword_table_first_match_wins() {
        let cases: [(&str, Option<Role>); 40] = [
            ("Hat_P.wav", Some(Role::HatP)), ("HHP.wav", Some(Role::HatP)), ("Pedal Hat.wav", Some(Role::HatP)),
            ("Hat_O.wav", Some(Role::HatO)), ("OHH.wav", Some(Role::HatO)), ("oh.wav", Some(Role::HatO)),
            ("Hat Open.wav", Some(Role::HatO)), ("Hat_C.wav", Some(Role::HatC)), ("Hat.wav", Some(Role::HatC)),
            ("CHH 2.wav", Some(Role::HatC)), ("hh.wav", Some(Role::HatC)), ("KICK.wav", Some(Role::Kick)),
            ("BD 3.wav", Some(Role::Kick)), ("Bass Drum.wav", Some(Role::Kick)), ("Rim Shot.wav", Some(Role::Rim)),
            ("Sidestick.wav", Some(Role::Rim)), ("Snare Rim.wav", Some(Role::Rim)), ("SD.wav", Some(Role::Snare)),
            ("Snaredrum.wav", Some(Role::Snare)), ("CP.wav", Some(Role::Clap)), ("Cymbal.wav", Some(Role::Crash)),
            ("Ride.wav", Some(Role::Ride)), ("Tom H.wav", Some(Role::TomHi)), ("TomMid.wav", Some(Role::TomMid)),
            ("Tom Floor.wav", Some(Role::TomLo)), ("Tom-02.wav", Some(Role::TomHi)), ("Cow.wav", Some(Role::Cowbell)),
            ("Claves.wav", Some(Role::Clave)), ("Maracas.wav", Some(Role::Shaker)),
            ("Tamborine.wav", Some(Role::Tamb)), ("Conga Lo.wav", Some(Role::CongaLo)),
            ("Conga High.wav", Some(Role::CongaHi)), ("Conga M-01.wav", Some(Role::CongaHi)),
            ("Agogo Hi.wav", Some(Role::Perc)), ("TimbHi.wav", Some(Role::Perc)),
            ("Percussion 4.wav", Some(Role::Perc)), ("Ratchet.wav", None), ("Hhopen1.wav", None),
            ("Kick", Some(Role::Kick)), ("Bass.wav", None),
        ];
        for (path, want) in cases {
            assert_eq!(role_of(path), want, "{path}");
        }
        let k = map("", &["Ratchet.wav"]);
        assert_eq!(unmapped(&k), ["Ratchet.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn the_oberheim_dmx_folder() {
        let k = map("Oberheim DMX", &DMX);
        assert_eq!(k.name.as_str(), "Oberheim DMX");
        check(
            &k,
            &[
                (Role::Kick, "DMXKick01.wav", &["Bassdrum-01.wav", "Bassdrum-02.wav", "Bassdrum-03.wav"]),
                (Role::Kick2, "DMXKick02.wav", &[]),
                (Role::Snare, "DMXSnare01.wav", &["DMXSnare03.wav", "Snaredrum-01.wav", "Snaredrum-02.wav", "Snaredrum-03.wav"]),
                (Role::Snare2, "DMXSnare02.wav", &[]),
                (Role::Rim, "DMXRim.wav", &["Rim Shot.wav"]),
                (Role::Clap, "DMXClap.wav", &["Clap.wav"]),
                (Role::HatC, "DMXHat_C.wav", &["Hat Closed.wav"]),
                (Role::HatO, "DMXHat_O.wav", &["Hat Open.wav"]),
                (Role::Crash, "DMXCrash.wav", &["Crash.wav"]),
                (Role::Ride, "DMXRide.wav", &["Ride.wav"]),
                (Role::TomLo, "DMXTomLo.wav", &["Tom L.wav"]),
                (Role::TomMid, "DMXTomMid.wav", &["Tom M.wav"]),
                (Role::TomHi, "DMXTomHi.wav", &["Tom H.wav"]),
                (Role::Shaker, "DMXCabasa.wav", &["Cabasa.wav"]),
                (Role::Tamb, "DMXTamborine.wav", &["Tamborine.wav"]),
                (Role::Perc, "DMXTimbaleHi.wav", &["DMXTimbaleLo.wav", "Timbale H.wav", "Timbale L.wav", "Timbale M.wav"]),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn the_linndrum_folder_with_subfolders() {
        let files = [
            "Bassdrums/Bassdrum.wav", "Cymbals/Crash.wav", "Cymbals/Hat Closed-01.wav", "Cymbals/Hat Closed-02.wav",
            "Cymbals/Hat Closed-03.wav", "Cymbals/Hat Open.wav", "Cymbals/Ride.wav", "LinnClap.wav", "LinnCowbell.wav",
            "LinnCrash.wav", "LinnHat_C.wav", "LinnHat_O.wav", "LinnHat_P.wav", "LinnKick01.wav", "LinnKick02.wav",
            "LinnRatchet.wav", "LinnRide.wav", "LinnRimshot.wav", "LinnShaker.wav", "LinnSnare01.wav",
            "LinnSnare02.wav", "LinnSnare03.wav", "LinnTamborine.wav", "LinnTom01.wav", "LinnTom02.wav",
            "Percussion/Cabasa.wav", "Percussion/Clap.wav", "Percussion/Conga H-01.wav", "Percussion/Conga H-02.wav",
            "Percussion/Conga L-01.wav", "Percussion/Conga M-01.wav", "Percussion/Cowbell.wav",
            "Percussion/Tambourine.wav", "Percussion/Tom H-01.wav", "Percussion/Tom H-02.wav",
            "Percussion/Tom L-01.wav", "Percussion/Tom M-01.wav", "Snaredrums/Sidestick-01.wav",
            "Snaredrums/Snarderum-01.wav", "Snaredrums/Snarderum-02.wav",
        ];
        let k = map("Linn LinnDrum", &files);
        check(
            &k,
            &[
                (Role::Kick, "LinnKick01.wav", &["Bassdrums/Bassdrum.wav"]),
                (Role::Kick2, "LinnKick02.wav", &[]),
                (Role::Snare, "LinnSnare01.wav", &["LinnSnare03.wav", "Snaredrums/Snarderum-01.wav", "Snaredrums/Snarderum-02.wav"]),
                (Role::Snare2, "LinnSnare02.wav", &[]),
                (Role::Rim, "LinnRimshot.wav", &["Snaredrums/Sidestick-01.wav"]),
                (Role::Clap, "LinnClap.wav", &["Percussion/Clap.wav"]),
                (Role::HatC, "LinnHat_C.wav", &["Cymbals/Hat Closed-01.wav", "Cymbals/Hat Closed-02.wav", "Cymbals/Hat Closed-03.wav"]),
                (Role::HatP, "LinnHat_P.wav", &[]),
                (Role::HatO, "LinnHat_O.wav", &["Cymbals/Hat Open.wav"]),
                (Role::Crash, "LinnCrash.wav", &["Cymbals/Crash.wav"]),
                (Role::Ride, "LinnRide.wav", &["Cymbals/Ride.wav"]),
                (Role::TomLo, "Percussion/Tom L-01.wav", &[]),
                (Role::TomMid, "Percussion/Tom M-01.wav", &[]),
                (Role::TomHi, "Percussion/Tom H-01.wav", &["Percussion/Tom H-02.wav", "LinnTom01.wav", "LinnTom02.wav"]),
                (Role::CongaHi, "Percussion/Conga H-01.wav", &["Percussion/Conga H-02.wav", "Percussion/Conga M-01.wav"]),
                (Role::CongaLo, "Percussion/Conga L-01.wav", &[]),
                (Role::Cowbell, "LinnCowbell.wav", &["Percussion/Cowbell.wav"]),
                (Role::Shaker, "LinnShaker.wav", &["Percussion/Cabasa.wav"]),
                (Role::Tamb, "LinnTamborine.wav", &["Percussion/Tambourine.wav"]),
            ],
        );
        assert_eq!(unmapped(&k), ["LinnRatchet.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn the_drumulator_folder() {
        let files = [
            "Bassdrum.wav", "Clap.wav", "Claves.wav", "Cowbell.wav", "Cymbal.wav", "DrumulatorAgogoHi.wav",
            "DrumulatorAgogoLo.wav", "DrumulatorBlock.wav", "DrumulatorCabasa.wav", "DrumulatorClap.wav",
            "DrumulatorClave.wav", "DrumulatorConga01.wav", "DrumulatorConga02.wav", "DrumulatorCrash.wav",
            "DrumulatorETomHi.wav", "DrumulatorETomLo.wav", "DrumulatorETomMid.wav", "DrumulatorHat_C.wav",
            "DrumulatorHat_O.wav", "DrumulatorHat_P.wav", "DrumulatorKick01.wav", "DrumulatorKick02.wav",
            "DrumulatorRide.wav", "DrumulatorSnare01.wav", "DrumulatorSnare02.wav", "DrumulatorTimbHi.wav",
            "DrumulatorTom02.wav", "Hat Closed.wav", "Rim Shot.wav", "Snaredrum.wav", "Tom H.wav",
        ];
        let k = map("Emu Drumulator", &files);
        check(
            &k,
            &[
                (Role::Kick, "DrumulatorKick01.wav", &["Bassdrum.wav"]),
                (Role::Kick2, "DrumulatorKick02.wav", &[]),
                (Role::Snare, "DrumulatorSnare01.wav", &["Snaredrum.wav"]),
                (Role::Snare2, "DrumulatorSnare02.wav", &[]),
                (Role::Rim, "Rim Shot.wav", &[]),
                (Role::Clap, "DrumulatorClap.wav", &["Clap.wav"]),
                (Role::HatC, "DrumulatorHat_C.wav", &["Hat Closed.wav"]),
                (Role::HatP, "DrumulatorHat_P.wav", &[]),
                (Role::HatO, "DrumulatorHat_O.wav", &[]),
                (Role::Crash, "DrumulatorCrash.wav", &["Cymbal.wav"]),
                (Role::Ride, "DrumulatorRide.wav", &[]),
                (Role::TomLo, "DrumulatorETomLo.wav", &[]),
                (Role::TomMid, "DrumulatorETomMid.wav", &[]),
                (Role::TomHi, "DrumulatorETomHi.wav", &["Tom H.wav", "DrumulatorTom02.wav"]),
                (Role::CongaHi, "DrumulatorConga01.wav", &[]),
                (Role::CongaLo, "DrumulatorConga02.wav", &[]),
                (Role::Cowbell, "Cowbell.wav", &[]),
                (Role::Clave, "DrumulatorClave.wav", &["Claves.wav"]),
                (Role::Shaker, "DrumulatorCabasa.wav", &[]),
                (Role::Perc, "DrumulatorAgogoHi.wav", &["DrumulatorAgogoLo.wav", "DrumulatorBlock.wav", "DrumulatorTimbHi.wav"]),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn machine_names_first_then_the_lowest_number() {
        let k = map("Roland TR-808", &["TR-808Kick02.wav", "Bassdrum-01.wav", "TR-808Kick01.wav", "808 Kick 03.wav"]);
        check(
            &k,
            &[
                (Role::Kick, "TR-808Kick01.wav", &["808 Kick 03.wav", "Bassdrum-01.wav"]),
                (Role::Kick2, "TR-808Kick02.wav", &[]),
            ],
        );
        let k = map("Oberheim DMX", &["Ride 02.wav", "DMX Ride 09.wav", "OberheimRide05.wav", "Ride DMX 01.wav"]);
        check(&k, &[(Role::Ride, "OberheimRide05.wav", &["DMX Ride 09.wav", "Ride DMX 01.wav", "Ride 02.wav"])]);
        // "12" of "Emu SP12" is not taken from the file names: they aren't machine-prefixed.
        let k = map("Emu SP12", &["BASSDRUM/Bassdrum-12.wav", "BASSDRUM/Bassdrum-02.wav"]);
        check(&k, &[(Role::Kick, "BASSDRUM/Bassdrum-02.wav", &[]), (Role::Kick2, "BASSDRUM/Bassdrum-12.wav", &[])]);
        // 14 files given from 14 down to 1.
        let files: StdVec<StdString> = (1..=14).rev().map(|n| format!("BASSDRUM/Bassdrum-{n:02}.wav")).collect();
        let files: StdVec<&str> = files.iter().map(|s| s.as_str()).collect();
        let k = map("Emu SP12", &files);
        let want: [&str; 4] =
            ["BASSDRUM/Bassdrum-03.wav", "BASSDRUM/Bassdrum-04.wav", "BASSDRUM/Bassdrum-05.wav", "BASSDRUM/Bassdrum-06.wav"];
        check(&k, &[(Role::Kick, "BASSDRUM/Bassdrum-01.wav", &want), (Role::Kick2, "BASSDRUM/Bassdrum-02.wav", &[])]);
        // Numbers, not text; no number counts as 0; equal numbers keep the list's order; the LAST number counts.
        let k = map(
            "",
            &["Kick 10.wav", "Kick 9.wav", "Kick.wav", "Clap B.wav", "Clap A.wav", "Ride 2 Bell 7.wav", "Ride 5.wav"],
        );
        check(
            &k,
            &[
                (Role::Kick, "Kick.wav", &["Kick 10.wav"]),
                (Role::Kick2, "Kick 9.wav", &[]),
                (Role::Clap, "Clap B.wav", &["Clap A.wav"]),
                (Role::Ride, "Ride 5.wav", &["Ride 2 Bell 7.wav"]),
            ],
        );
    }

    // REQ: DRM-1
    #[test]
    fn numbered_toms_and_congas_spread_from_high() {
        let k = map("", &["Tom-04.wav", "Tom-02.wav", "Tom-01.wav", "Tom-03.wav"]);
        check(
            &k,
            &[
                (Role::TomHi, "Tom-01.wav", &["Tom-04.wav"]),
                (Role::TomMid, "Tom-02.wav", &[]),
                (Role::TomLo, "Tom-03.wav", &[]),
            ],
        );
        let k = map("", &["Tom-01.wav", "Tom L.wav", "Tom-02.wav"]);
        check(
            &k,
            &[(Role::TomHi, "Tom-01.wav", &[]), (Role::TomMid, "Tom-02.wav", &[]), (Role::TomLo, "Tom L.wav", &[])],
        );
        let k = map("", &["Conga 2.wav", "Conga 1.wav", "Conga 3.wav"]);
        check(&k, &[(Role::CongaHi, "Conga 1.wav", &["Conga 3.wav"]), (Role::CongaLo, "Conga 2.wav", &[])]);
    }

    // REQ: DRM-1
    #[test]
    fn the_folder_counts_when_the_name_does_not() {
        let files = [
            "Bassdrums/01.wav", "Cymbals/Ride.wav", "Cymbals/X.wav", "Misc/Thing.wav", "Percussion/Cabasa.wav",
            "Toms/03.wav", "Snaredrums/Snarderum-01.wav", "Kick/Hats/2.wav", "Hats/Bell.wav", "Bds/1.wav", "Rs/1.wav",
            "Hats.wav",
        ];
        let k = map("", &files);
        check(
            &k,
            &[
                (Role::Kick, "Bassdrums/01.wav", &[]),
                (Role::Kick2, "Bds/1.wav", &[]),
                (Role::Snare, "Snaredrums/Snarderum-01.wav", &[]),
                (Role::Rim, "Rs/1.wav", &[]),
                (Role::HatC, "Kick/Hats/2.wav", &[]),
                (Role::Crash, "Cymbals/X.wav", &[]),
                (Role::Ride, "Cymbals/Ride.wav", &[]),
                (Role::TomHi, "Toms/03.wav", &[]),
                (Role::Cowbell, "Hats/Bell.wav", &[]),
                (Role::Shaker, "Percussion/Cabasa.wav", &[]),
            ],
        );
        assert_eq!(unmapped(&k), ["Misc/Thing.wav", "Hats.wav"]);
    }

    // REQ: DRM-1
    #[test]
    fn files_and_lists_are_capped() {
        let kicks: StdVec<StdString> = (1..=10).map(|n| format!("Kick {n:02}.wav")).collect();
        let kicks: StdVec<&str> = kicks.iter().map(|s| s.as_str()).collect();
        let k = map("", &kicks);
        check(
            &k,
            &[
                (Role::Kick, "Kick 01.wav", &["Kick 03.wav", "Kick 04.wav", "Kick 05.wav", "Kick 06.wav"]),
                (Role::Kick2, "Kick 02.wav", &[]),
            ],
        );
        let junk: StdVec<StdString> = (0..35).map(|n| format!("Junk {n:02}.wav")).collect();
        let junk: StdVec<&str> = junk.iter().map(|s| s.as_str()).collect();
        let k = map("", &junk);
        assert_eq!(k.unmapped.len(), 32);
        assert_eq!(k.unmapped[0].as_str(), "Junk 00.wav");
        assert_eq!(k.unmapped[31].as_str(), "Junk 31.wav");
        // A path of FILE_MAX bytes is used; one byte longer is ignored.
        let long = format!("{}Kick.wav", "x/".repeat(20));
        assert_eq!(long.len(), 48);
        let longer = format!("y{long}");
        let k = map("", &[longer.as_str(), "Junk.wav"]);
        assert_eq!(k.file(Role::Kick), "");
        assert_eq!(unmapped(&k), ["Junk.wav"]);
        let k = map("", &[longer.as_str(), long.as_str()]);
        assert_eq!(k.file(Role::Kick), long);
        // Only the first FILES_MAX (640) files are looked at.
        let mut many: StdVec<&str> = std::vec!["Junk.wav"; 641];
        many[640] = "Kick.wav";
        assert_eq!(map("", &many).file(Role::Kick), "");
        many[639] = "Kick.wav";
        assert_eq!(map("", &many).file(Role::Kick), "Kick.wav");
        // The name is cut at NAME_MAX bytes; mapping again clears the old roles.
        let mut k = map(&"M".repeat(50), &["Kick.wav"]);
        assert_eq!(k.name.as_str(), "M".repeat(48));
        k.map_by_name("DMX", &["Clap.wav"]);
        assert_eq!(k.name.as_str(), "DMX");
        check(&k, &[(Role::Clap, "Clap.wav", &[])]);
    }
}
```

### How you are checked
`dev/mutations/028-map.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`kit::map` tests, and puts the code back. With the tests above in place, **every one is killed**. Run it with
`dev/mutate.sh dev/mutations/028-map.tsv 2>&1 | tail -28`. A line `SURVIVED` means a test or a line of the code
differs from this task: compare them with the blocks above, character by character. If a test fails on the given
code, the same. Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
Reading and writing map files (task 028b), scanning folders or zips, WAVs, `synth-host kits`. Don't tick anything in
PLAN.md: M8.28 also wants the map files.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 028` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/mod.rs crates/synth-core/src/kit/map.rs
new-tests: 9
tests: names_split_into_tokens the_keyword_table_first_match_wins the_oberheim_dmx_folder the_linndrum_folder_with_subfolders the_drumulator_folder machine_names_first_then_the_lowest_number numbered_toms_and_congas_spread_from_high the_folder_counts_when_the_name_does_not files_and_lists_are_capped
expect: cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 9 passed; 0 failed
expect: dev/mutate.sh dev/mutations/028-map.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host board`: board and shield descriptions merged, checked and turned into build files (SPEC §15.2,
//! PLAN M10.1, REQ BRD-1).
//!
//!   synth-host board <target> [--root DIR] [-o DIR]
//!   synth-host board <board> [--shields a,b] [--mods "m1,m2"] [--needs n1,n2] [--root DIR] [-o DIR]
//!
//! `<target>` is a `name` in `boards/targets.toml`; any other name is a board in `boards/<name>/board.toml`, with
//! shields from `shields/<name>/shield.toml`. Writes `board.rs`, `features.txt` and `memory.x` into
//! `out/board/<target>/` (or `-o DIR`), or prints every error and writes nothing.

use std::path::{Path, PathBuf};

/// Features that need the PSRAM (SPEC §15.4).
pub const NEEDS: [&str; 3] = ["soundfont", "mp3", "archives"];
/// Top-level sections a description may have.
const SECTIONS: [&str; 9] = [
    "board",
    "pin",
    "audio",
    "display",
    "input",
    "indicator",
    "storage",
    "network",
    "usb",
];

/// One `[[pin]]`: a GPIO, what it does, who claims it.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub gpio: u32,
    pub function: String,
    pub owner: String,
    pub shared: Option<String>,
    /// Cut off by a mod: no longer connected.
    pub cut: bool,
    /// Kept as an input only by a mod (the clash is accepted).
    pub input_only: bool,
}

/// A capability: `[audio]`, `[display]`, `[storage]`, `[network]` or one `[[indicator]]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cap {
    pub section: &'static str,
    pub owner: String,
    pub driver: String,
    pub pins: Vec<String>,
    pub cols: u32,
    pub rows: u32,
}

/// One board or shield file.
#[derive(Clone, Debug, PartialEq)]
pub struct Desc {
    pub name: String,
    /// Boards only: chip, flash and PSRAM size.
    pub chip: String,
    pub flash_mb: u32,
    pub psram_mb: u32,
    pub claims: Vec<Claim>,
    pub caps: Vec<Cap>,
    /// Button functions, in the file's order.
    pub buttons: Vec<String>,
    pub usb_host: bool,
}

/// A board plus shields, the mods that resolve clashes, and the features that need PSRAM.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub board: String,
    pub shields: Vec<String>,
    pub mods: Vec<String>,
    pub needs: Vec<String>,
}

/// The checked result: what the generated files are made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Merged {
    pub target: String,
    pub board: String,
    pub chip: String,
    pub flash_mb: u32,
    pub psram_mb: u32,
    /// (constant name, GPIO), sorted by GPIO then name, no duplicates.
    pub pins: Vec<(String, u32)>,
    /// GPIOs of the buttons, board first, then each shield's, in file order.
    pub buttons: Vec<u32>,
    /// GPIOs that must never be driven (an `input` mod).
    pub input_only: Vec<u32>,
    pub caps: Vec<Cap>,
    pub usb_host: bool,
    pub needs: Vec<String>,
}

fn drivers(section: &str) -> &'static [(&'static str, &'static str)] {
    match section {
        "audio" => &[("tlv320dac3100", "audio-tlv320"), ("pcm5100a", "audio-pcm5100")],
        "display" => &[("dvi-hstx", "display-dvi"), ("st7567", "display-st7567")],
        "storage" => &[("sd-4bit", "storage-sd"), ("flash", "storage-flash")],
        "network" => &[("airlift", "net-airlift"), ("cyw43", "net-cyw43")],
        "indicator" => &[
            ("neopixel", "indicator-neopixel"),
            ("rgb", "indicator-rgb"),
            ("led", "indicator-led"),
        ],
        _ => &[],
    }
}

/// The highest GPIO of a chip, or None for an unknown chip.
pub fn max_gpio(chip: &str) -> Option<u32> {
    match chip {
        "rp2350a" => Some(29),
        "rp2350b" => Some(47),
        _ => None,
    }
}

/// `i2s.data` → `I2S_DATA`.
pub fn const_name(function: &str) -> String {
    function.to_uppercase().replace(['.', '-'], "_")
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn strings(v: Option<&toml::Value>) -> Option<Vec<String>> {
    match v {
        None => Some(Vec::new()),
        Some(toml::Value::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string)).collect(),
        Some(_) => None,
    }
}

fn number(t: &toml::Table, key: &str) -> Option<u32> {
    t.get(key)?.as_integer().and_then(|n| u32::try_from(n).ok())
}

/// Reads one description. `is_board`: a board file (needs `[board]`), else a shield (must not have it).
pub fn parse_desc(text: &str, name: &str, is_board: bool) -> Result<Desc, Vec<String>> {
    let table: toml::Table = text.parse().map_err(|e| vec![format!("{name}: not valid TOML: {e}")])?;
    let mut errors = Vec::new();
    let mut d = Desc {
        name: name.to_string(),
        chip: String::new(),
        flash_mb: 0,
        psram_mb: 0,
        claims: Vec::new(),
        caps: Vec::new(),
        buttons: Vec::new(),
        usb_host: false,
    };
    for key in table.keys() {
        if !SECTIONS.contains(&key.as_str()) {
            errors.push(format!("{name}: unknown section [{key}]"));
        }
    }
    match (table.get("board").and_then(toml::Value::as_table), is_board) {
        (Some(b), true) => match (
            b.get("chip").and_then(toml::Value::as_str),
            number(b, "flash_mb"),
            number(b, "psram_mb"),
        ) {
            (Some(chip), Some(flash), Some(psram)) => {
                if max_gpio(chip).is_none() {
                    errors.push(format!("{name}: unknown chip \"{chip}\" (rp2350a, rp2350b)"));
                }
                (d.chip, d.flash_mb, d.psram_mb) = (chip.to_string(), flash, psram);
            }
            _ => errors.push(format!("{name}: [board] needs chip, flash_mb and psram_mb")),
        },
        (None, true) => errors.push(format!("{name}: [board] needs chip, flash_mb and psram_mb")),
        (Some(_), false) => errors.push(format!("{name}: a shield can't have [board]")),
        (None, false) => {}
    }
    for p in table.get("pin").and_then(toml::Value::as_array).into_iter().flatten() {
        let t = p.as_table();
        let gpio = t.and_then(|t| number(t, "gpio"));
        let function = t.and_then(|t| t.get("function")).and_then(toml::Value::as_str);
        let shared = t.and_then(|t| t.get("shared")).and_then(toml::Value::as_str);
        match (gpio, function) {
            (Some(gpio), Some(function)) => d.claims.push(Claim {
                gpio,
                function: function.to_string(),
                owner: name.to_string(),
                shared: shared.map(str::to_string),
                cut: false,
                input_only: false,
            }),
            _ => errors.push(format!("{name}: every [[pin]] needs gpio and function")),
        }
    }
    let claimed = |f: &str| d.claims.iter().any(|c| c.function == f);
    let mut caps = Vec::new();
    for section in ["audio", "display", "storage", "network", "indicator"] {
        let tables: Vec<&toml::Table> = match table.get(section) {
            None => Vec::new(),
            Some(toml::Value::Table(t)) => vec![t],
            Some(toml::Value::Array(a)) => a.iter().filter_map(toml::Value::as_table).collect(),
            Some(_) => Vec::new(),
        };
        for t in tables {
            let driver = t.get("driver").and_then(toml::Value::as_str).unwrap_or("");
            if !drivers(section).iter().any(|(d, _)| *d == driver) {
                errors.push(format!("{name}: unknown {section} driver \"{driver}\""));
                continue;
            }
            let Some(pins) = strings(t.get("pins")) else {
                errors.push(format!("{name}: [{section}] pins must be a list of functions"));
                continue;
            };
            for f in pins.iter().filter(|f| !claimed(f)) {
                errors.push(format!("{name}: [{section}] uses {f}, which no [[pin]] claims"));
            }
            caps.push(Cap {
                section,
                owner: name.to_string(),
                driver: driver.to_string(),
                pins,
                cols: number(t, "cols").unwrap_or(0),
                rows: number(t, "rows").unwrap_or(0),
            });
        }
    }
    if let Some(input) = table.get("input").and_then(toml::Value::as_table) {
        match strings(input.get("buttons")) {
            Some(b) => {
                for f in b.iter().filter(|f| !claimed(f)) {
                    errors.push(format!("{name}: [input] uses {f}, which no [[pin]] claims"));
                }
                d.buttons = b;
            }
            None => errors.push(format!("{name}: [input] buttons must be a list of functions")),
        }
        d.usb_host = input.get("usb_host").and_then(toml::Value::as_bool).unwrap_or(false);
    }
    d.caps = caps;
    if errors.is_empty() { Ok(d) } else { Err(errors) }
}

/// Applies one mod to the claims: `"<owner>: GP<n> cut"` or `"<owner>: GP<n> input"`.
fn apply_mod(m: &str, claims: &mut [Claim], owners: &[&str]) -> Result<(), String> {
    let usage = format!("mod \"{m}\": write \"<owner>: GP<n> cut\" or \"<owner>: GP<n> input\"");
    let (owner, rest) = m.split_once(": ").ok_or(usage.clone())?;
    let words: Vec<&str> = rest.split_whitespace().collect();
    let [pin, verb] = words[..] else {
        return Err(usage);
    };
    let gpio: u32 = pin
        .strip_prefix("GP")
        .and_then(|n| n.parse().ok())
        .ok_or(usage.clone())?;
    if verb != "cut" && verb != "input" {
        return Err(usage);
    }
    if !owners.contains(&owner) {
        return Err(format!("mod \"{m}\": {owner} is not in this target"));
    }
    let mut found = false;
    for c in claims.iter_mut().filter(|c| c.owner == owner && c.gpio == gpio) {
        found = true;
        if verb == "cut" {
            c.cut = true;
        } else {
            c.input_only = true;
        }
    }
    if found {
        Ok(())
    } else {
        Err(format!("mod \"{m}\": {owner} claims no GPIO{gpio}"))
    }
}

/// Merges a board and its shields (in the target's order) and checks the result (SPEC §15.2).
pub fn merge(target: &Target, board: &Desc, shields: &[Desc]) -> Result<Merged, Vec<String>> {
    let mut errors = Vec::new();
    let parts: Vec<&Desc> = core::iter::once(board).chain(shields).collect();
    let owners: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
    let mut claims: Vec<Claim> = parts.iter().flat_map(|p| p.claims.clone()).collect();
    for m in &target.mods {
        if let Err(e) = apply_mod(m, &mut claims, &owners) {
            errors.push(e);
        }
    }
    // GPIOs the chip has.
    let max = max_gpio(&board.chip).unwrap_or(0);
    for c in claims.iter().filter(|c| c.gpio > max) {
        errors.push(format!(
            "{}: GPIO{} does not exist on the {}",
            c.owner, c.gpio, board.chip
        ));
    }
    // Clashes: every pair of live claims on one GPIO needs the same `shared` group or an `input` mod.
    let live: Vec<&Claim> = claims.iter().filter(|c| !c.cut).collect();
    for (i, a) in live.iter().enumerate() {
        for b in &live[i + 1..] {
            let same_bus = a.shared.is_some() && a.shared == b.shared;
            if a.gpio == b.gpio && !same_bus && !a.input_only && !b.input_only {
                errors.push(format!(
                    "GPIO{} claimed twice: {} ({}) and {} ({})",
                    a.gpio, a.owner, a.function, b.owner, b.function
                ));
            }
        }
    }
    // Constant names: one GPIO each.
    let mut pins: Vec<(String, u32)> = Vec::new();
    for c in &live {
        let name = const_name(&c.function);
        match pins.iter().find(|(n, _)| *n == name) {
            Some((_, g)) if *g != c.gpio => {
                errors.push(format!("{} is GPIO{} and GPIO{} ({})", c.function, g, c.gpio, c.owner))
            }
            Some(_) => {}
            None => pins.push((name, c.gpio)),
        }
    }
    pins.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    // Capabilities and buttons lose what a mod cut off.
    let is_cut = |owner: &str, f: &str| claims.iter().any(|c| c.cut && c.owner == owner && c.function == f);
    let caps: Vec<Cap> = parts
        .iter()
        .flat_map(|p| p.caps.clone())
        .filter(|cap| !cap.pins.iter().any(|f| is_cut(&cap.owner, f)))
        .collect();
    let mut buttons = Vec::new();
    for p in &parts {
        for f in p.buttons.iter().filter(|f| !is_cut(&p.name, f)) {
            if let Some(c) = live.iter().find(|c| c.owner == p.name && c.function == *f) {
                buttons.push(c.gpio);
            }
        }
    }
    // Exactly one audio output; at most one display, storage and network.
    for section in ["audio", "display", "storage", "network"] {
        let found: Vec<String> = caps
            .iter()
            .filter(|c| c.section == section)
            .map(|c| format!("{} ({})", c.owner, c.driver))
            .collect();
        if found.len() > 1 {
            errors.push(format!("{} [{section}] sections: {}", found.len(), and_list(&found)));
        }
        if found.is_empty() && section == "audio" {
            errors.push("no [audio]: a target needs exactly one audio output".to_string());
        }
    }
    let usb_host = parts.iter().any(|p| p.usb_host);
    if buttons.is_empty() && !usb_host {
        errors.push("no control input: no buttons and no USB host".to_string());
    }
    for n in &target.needs {
        if !NEEDS.contains(&n.as_str()) {
            errors.push(format!("unknown need \"{n}\" (soundfont, mp3, archives)"));
        } else if board.psram_mb == 0 {
            errors.push(format!("{n} needs PSRAM; {} has none", board.name));
        }
    }
    let mut input_only: Vec<u32> = live.iter().filter(|c| c.input_only).map(|c| c.gpio).collect();
    input_only.dedup();
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Merged {
        target: target.name.clone(),
        board: board.name.clone(),
        chip: board.chip.clone(),
        flash_mb: board.flash_mb,
        psram_mb: board.psram_mb,
        pins,
        buttons,
        input_only,
        caps,
        usb_host,
        needs: target.needs.clone(),
    })
}

/// The firmware's Cargo features, sorted, one per line (SPEC §15.2).
pub fn features(m: &Merged) -> String {
    let mut f: Vec<String> = m
        .caps
        .iter()
        .filter_map(|c| drivers(c.section).iter().find(|(d, _)| *d == c.driver))
        .map(|(_, feature)| feature.to_string())
        .collect();
    if m.usb_host {
        f.push("usb-host".to_string());
    }
    if m.psram_mb > 0 {
        f.push("psram".to_string());
    }
    f.extend(m.needs.iter().cloned());
    f.sort();
    f.dedup();
    f.iter().map(|x| format!("{x}\n")).collect()
}

fn gpio_list(v: &[u32]) -> String {
    v.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

/// The copyright header every generated `board.rs` starts with (as the project's own files, README "Licence").
const BOARD_RS_HEADER: &str = "// Copyright (c) 2026 A D Webber\n// SPDX-License-Identifier: MIT OR Apache-2.0\n";

/// `board.rs`: the target's sizes and pins as constants.
pub fn board_rs(m: &Merged) -> String {
    let mut s = String::from(BOARD_RS_HEADER);
    s += &format!(
        "// Generated by `synth-host board` for {} (board {}). Don't edit.\n",
        m.target, m.board
    );
    s += &format!("pub const TARGET: &str = \"{}\";\n", m.target);
    s += &format!("pub const CHIP: &str = \"{}\";\n", m.chip);
    s += &format!("pub const FLASH_BYTES: u32 = {};\n", m.flash_mb * 1024 * 1024);
    s += &format!("pub const PSRAM_BYTES: u32 = {};\n", m.psram_mb * 1024 * 1024);
    if let Some(d) = m.caps.iter().find(|c| c.section == "display") {
        s += &format!("pub const TEXT_COLS: u32 = {};\n", d.cols);
        s += &format!("pub const TEXT_ROWS: u32 = {};\n", d.rows);
    }
    s += &format!("pub const BUTTONS: &[u8] = &[{}];\n", gpio_list(&m.buttons));
    s += &format!("pub const INPUT_ONLY: &[u8] = &[{}];\n", gpio_list(&m.input_only));
    for (name, gpio) in &m.pins {
        s += &format!("pub const {name}: u8 = {gpio};\n");
    }
    s
}

/// memory.x's template: firmware/memory.x's link rules with the board's sizes left out (SPEC §15.2).
const MEMORY_X: &str = include_str!("../../../boards/memory.x.in");

/// `memory.x` from `boards/memory.x.in`: the program in flash up to 4 MiB from the end, then the overlays' bytes
/// (2 MiB), then the patch store (the last 2 MiB), the built-in sounds' region (PLAN M10.7) before the overlays;
/// `.psram_bss` in the top 64 KB of the PSRAM (empty without one).
pub fn memory_x(m: &Merged) -> String {
    let mb = |n: u32| n * 1024 * 1024;
    let hex = |a: u32| format!("0x{a:08X}");
    let program_mb = m.flash_mb.saturating_sub(4);
    let psram_bss_k = if m.psram_mb > 0 { 64 } else { 0 };
    [
        ("@FLASH_MB@", m.flash_mb.to_string()),
        ("@FLASH_K@", (program_mb * 1024).to_string()),
        ("@OVL_FROM_MB@", program_mb.to_string()),
        ("@OVL_TO_MB@", (program_mb + 2).to_string()),
        ("@OVL_LOAD@", hex(0x1000_0000 + mb(program_mb))),
        ("@PATCH_STORE@", hex(0x1000_0000 + mb(program_mb + 2))),
        ("@PSRAM_MB@", m.psram_mb.to_string()),
        ("@PSRAM_BSS@", hex(0x1100_0000 + mb(m.psram_mb) - psram_bss_k * 1024)),
        ("@PSRAM_BSS_K@", psram_bss_k.to_string()),
        ("@SOUNDS@", hex(synth_core::sounds::FLASH_AT)),
        (
            "@SOUNDS_END@",
            hex(synth_core::sounds::FLASH_AT + synth_core::sounds::FLASH_LEN),
        ),
    ]
    .iter()
    .fold(MEMORY_X.to_string(), |s, (key, value)| s.replace(key, value))
}

/// Where `--firmware` keeps a target's `board.rs` (relative to the root): `boards/<board>.rs` includes it.
pub fn firmware_board_rs(target: &str) -> PathBuf {
    PathBuf::from(format!("firmware/src/boards/generated/{target}.rs"))
}

/// Every Cargo feature a description can ask for (SPEC §15.2), sorted.
pub fn known_features() -> Vec<String> {
    let mut f: Vec<String> = ["audio", "display", "storage", "network", "indicator"]
        .iter()
        .flat_map(|s| drivers(s).iter().map(|(_, feature)| feature.to_string()))
        .chain(["usb-host", "psram"].map(str::to_string))
        .chain(NEEDS.map(str::to_string))
        .collect();
    f.sort();
    f
}

/// The firmware's optional crates a driver feature brings in (firmware/Cargo.toml's `optional = true` dependencies),
/// so a target without the driver doesn't build them (PLAN M10.4).
pub fn feature_crates(feature: &str) -> &'static [&'static str] {
    match feature {
        "net-cyw43" => &["cyw43", "cyw43-pio", "embassy-net"],
        "storage-sd" => &["embedded-sdmmc"],
        "usb-host" => &["rp-pio-usb-host", "embassy-usb-host"],
        _ => &[],
    }
}

const FEATURES_BEGIN: &str = "# BEGIN generated by `synth-host board --firmware`";
const FEATURES_END: &str = "# END generated by `synth-host board --firmware`";

/// firmware/Cargo.toml's generated features: one per target (its board's `board-<board>` and its `features.txt`),
/// `auto` (every target: the one image, PLAN M10.6), then every board and driver feature, empty.
pub fn cargo_features(targets: &[(Target, Merged)]) -> String {
    let quoted = |v: &[String]| v.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(", ");
    let mut s = format!(
        "{FEATURES_BEGIN}: don't edit.\n# From boards/targets.toml and the descriptions: a \
         target is its board's feature plus its features.txt.\n"
    );
    let mut boards = Vec::new();
    for (t, m) in targets {
        let mut f = vec![format!("board-{}", t.board)];
        f.extend(features(m).lines().map(str::to_string));
        s += &format!("{} = [{}]\n", t.name, quoted(&f));
        boards.push(format!("board-{}", t.board));
    }
    // The one image for every board (PLAN M10.6, DECISIONS D-28): every target at once, the board found at start-up.
    let names: Vec<String> = targets.iter().map(|(t, _)| t.name.clone()).collect();
    s += &format!("auto = [{}]\n", quoted(&names));
    boards.sort();
    boards.dedup();
    for f in boards.iter().chain(&known_features()) {
        let crates: Vec<String> = feature_crates(f).iter().map(|c| format!("dep:{c}")).collect();
        s += &format!("{f} = [{}]\n", quoted(&crates));
    }
    s += FEATURES_END;
    s += "\n";
    s
}

/// The files `synth-host board --firmware` keeps in firmware/ (paths relative to `root`, contents): each target's
/// `board.rs`, the one `memory.x` (every target must give the same: one image for every board, PLAN M10.6) and
/// Cargo.toml with its generated features replaced.
pub fn firmware_files(root: &Path) -> Result<Vec<(PathBuf, String)>, Vec<String>> {
    let text = read(&root.join("boards/targets.toml"))?;
    let targets = parse_targets(&text).map_err(|e| vec![e])?;
    let mut merged = Vec::new();
    let mut errors = Vec::new();
    for t in targets {
        match load(root, &t) {
            Ok(m) => merged.push((t, m)),
            Err(e) => errors.extend(e.into_iter().map(|e| format!("{}: {e}", t.name))),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let Some((first, first_m)) = merged.first() else {
        return Err(vec!["boards/targets.toml lists no target".to_string()]);
    };
    let memory = memory_x(first_m);
    let mut files = Vec::new();
    for (t, m) in &merged {
        if memory_x(m) != memory {
            errors.push(format!(
                "{} and {} need different memory maps (flash or PSRAM size): one image can't serve both \
                 (PLAN M10.6)",
                first.name, t.name
            ));
        }
        files.push((firmware_board_rs(&t.name), board_rs(m)));
    }
    files.push((PathBuf::from("firmware/memory.x"), memory));
    let cargo_path = PathBuf::from("firmware/Cargo.toml");
    let cargo = read(&root.join(&cargo_path))?;
    match (cargo.find(FEATURES_BEGIN), cargo.find(FEATURES_END)) {
        (Some(a), Some(b)) if a < b => {
            let end = b + FEATURES_END.len() + usize::from(cargo[b + FEATURES_END.len()..].starts_with('\n'));
            files.push((
                cargo_path,
                format!("{}{}{}", &cargo[..a], cargo_features(&merged), &cargo[end..]),
            ));
        }
        _ => errors.push(format!(
            "firmware/Cargo.toml: no \"{FEATURES_BEGIN}\" … \"{FEATURES_END}\" block in [features]"
        )),
    }
    if errors.is_empty() { Ok(files) } else { Err(errors) }
}

/// The targets in `boards/targets.toml`'s text.
pub fn parse_targets(text: &str) -> Result<Vec<Target>, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("targets.toml: not valid TOML: {e}"))?;
    let mut out = Vec::new();
    for t in table
        .get("target")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
    {
        let t = t.as_table().ok_or("targets.toml: [[target]] must be a table")?;
        let text = |k: &str| t.get(k).and_then(toml::Value::as_str).map(str::to_string);
        let list = |k: &str| strings(t.get(k)).ok_or(format!("targets.toml: {k} must be a list of strings"));
        let (Some(name), Some(board)) = (text("name"), text("board")) else {
            return Err("targets.toml: every [[target]] needs name and board".to_string());
        };
        out.push(Target {
            name,
            board,
            shields: list("shields")?,
            mods: list("mods")?,
            needs: list("needs")?,
        });
    }
    Ok(out)
}

fn read(path: &Path) -> Result<String, Vec<String>> {
    std::fs::read_to_string(path).map_err(|e| vec![format!("cannot read {}: {e}", path.display())])
}

/// Loads a target's files from `root` (`boards/`, `shields/`) and merges them.
pub fn load(root: &Path, target: &Target) -> Result<Merged, Vec<String>> {
    let board_path = root.join("boards").join(&target.board).join("board.toml");
    let board = parse_desc(&read(&board_path)?, &target.board, true)?;
    let mut shields = Vec::new();
    let mut errors = Vec::new();
    for s in &target.shields {
        let path = root.join("shields").join(s).join("shield.toml");
        match read(&path).and_then(|text| parse_desc(&text, s, false)) {
            Ok(d) => shields.push(d),
            Err(e) => errors.extend(e),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    merge(target, &board, &shields)
}

/// Writes the three files into `dir`.
pub fn write(m: &Merged, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    for (name, text) in [
        ("board.rs", board_rs(m)),
        ("features.txt", features(m)),
        ("memory.x", memory_x(m)),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// `board --firmware [--root DIR]`: every target checked, the firmware's generated files rewritten.
fn write_firmware(args: &[String]) -> Result<(), String> {
    let root = match &args[1..] {
        [] => PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")),
        [flag, dir] if flag == "--root" => PathBuf::from(dir),
        _ => return Err("usage: synth-host board --firmware [--root DIR]".to_string()),
    };
    let files = firmware_files(&root).map_err(|errors| {
        for e in &errors {
            println!("error: {e}");
        }
        format!("FAIL: {} errors, nothing written", errors.len())
    })?;
    for (path, text) in &files {
        let path = root.join(path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    let names: Vec<String> = files.iter().map(|(p, _)| p.display().to_string()).collect();
    println!("== every target checked; wrote {}", names.join(", "));
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let usage = "usage: synth-host board <target | board> [--shields a,b] [--mods \"m1,m2\"] [--needs n1,n2] [--root DIR] [-o DIR]\n       synth-host board --firmware [--root DIR]";
    let Some(name) = args.first() else {
        return Err(usage.to_string());
    };
    if name == "--firmware" {
        return write_firmware(args);
    }
    let mut root = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let (mut out, mut shields, mut mods, mut needs) = (None, None, None, None);
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or(usage)?;
        match flag.as_str() {
            "--root" => root = PathBuf::from(value),
            "-o" => out = Some(PathBuf::from(value)),
            "--shields" => shields = Some(split_list(value)),
            "--mods" => mods = Some(split_list(value)),
            "--needs" => needs = Some(split_list(value)),
            _ => return Err(usage.to_string()),
        }
    }
    let targets = parse_targets(&std::fs::read_to_string(root.join("boards/targets.toml")).unwrap_or_default())?;
    let target = match targets.into_iter().find(|t| t.name == *name) {
        Some(_) if shields.is_some() || mods.is_some() || needs.is_some() => {
            return Err(format!(
                "{name} is a target in boards/targets.toml: --shields, --mods and --needs are for boards"
            ));
        }
        Some(t) => t,
        None => {
            let shields = shields.unwrap_or_default();
            Target {
                name: core::iter::once(name.clone())
                    .chain(shields.iter().cloned())
                    .collect::<Vec<_>>()
                    .join("+"),
                board: name.clone(),
                shields,
                mods: mods.unwrap_or_default(),
                needs: needs.unwrap_or_default(),
            }
        }
    };
    let merged = match load(&root, &target) {
        Ok(m) => m,
        Err(errors) => {
            for e in &errors {
                println!("error: {e}");
            }
            return Err(format!(
                "FAIL: {}: {} errors, nothing written",
                target.name,
                errors.len()
            ));
        }
    };
    let dir = out.unwrap_or_else(|| root.join("out/board").join(&target.name));
    write(&merged, &dir)?;
    println!(
        "== {}: checked, wrote board.rs, features.txt, memory.x into {}",
        target.name,
        dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
    }

    fn target(board: &str, shields: &[&str], mods: &[&str], needs: &[&str]) -> Target {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        Target {
            name: "t".to_string(),
            board: board.to_string(),
            shields: v(shields),
            mods: v(mods),
            needs: v(needs),
        }
    }

    /// A target of boards/targets.toml.
    fn named(name: &str) -> Target {
        let text = std::fs::read_to_string(root().join("boards/targets.toml")).unwrap();
        parse_targets(&text)
            .unwrap()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap()
    }

    /// A small board for the error tests: RP2350A, 4 MB flash, no PSRAM, one button (GPIO0), one LED (GPIO25).
    const TINY: &str = r#"
[board]
chip = "rp2350a"
flash_mb = 4
psram_mb = 0

[[pin]]
gpio = 0
function = "button.a"
[[pin]]
gpio = 25
function = "led"

[input]
buttons = ["button.a"]

[[indicator]]
driver = "led"
pins = ["led"]
"#;

    /// A shield: an I2S DAC on GPIO 1-3, its mute pin on 4 (not one of the audio's pins).
    const DAC: &str = r#"
[[pin]]
gpio = 1
function = "i2s.data"
[[pin]]
gpio = 2
function = "i2s.bclk"
[[pin]]
gpio = 3
function = "i2s.lrclk"
[[pin]]
gpio = 4
function = "audio.mute"

[audio]
driver = "pcm5100a"
pins = ["i2s.data", "i2s.bclk", "i2s.lrclk"]
"#;

    /// TINY plus shields given as (name, text), merged as target "t".
    fn tiny(shields: &[(&str, &str)], mods: &[&str], needs: &[&str]) -> Result<Merged, Vec<String>> {
        let board = parse_desc(TINY, "tiny", true).unwrap();
        let descs: Vec<Desc> = shields.iter().map(|(n, t)| parse_desc(t, n, false).unwrap()).collect();
        let names: Vec<&str> = shields.iter().map(|(n, _)| *n).collect();
        merge(&target("tiny", &names, mods, needs), &board, &descs)
    }

    // REQ: BRD-1
    #[test]
    fn the_fruit_jam_checks_and_gives_its_files() {
        let m = load(&root(), &named("fruitjam")).unwrap();
        assert_eq!(
            features(&m),
            "archives\naudio-tlv320\ndisplay-dvi\nindicator-led\nindicator-neopixel\nmp3\nnet-airlift\npsram\nsoundfont\nstorage-sd\nusb-host\n"
        );
        let rs = board_rs(&m);
        for line in [
            "pub const TARGET: &str = \"fruitjam\";",
            "pub const FLASH_BYTES: u32 = 16777216;",
            "pub const PSRAM_BYTES: u32 = 8388608;",
            "pub const TEXT_COLS: u32 = 80;",
            "pub const BUTTONS: &[u8] = &[0, 4, 5];",
            "pub const INPUT_ONLY: &[u8] = &[];",
            "pub const I2S_DATA: u8 = 24;",
            "pub const CODEC_RESET: u8 = 22;",
            "pub const WIFI_RESET: u8 = 22;",
            "pub const PSRAM_CS: u8 = 47;",
            "pub const WIFI_CS: u8 = 46;",
            "pub const WIFI_BUSY: u8 = 3;",
        ] {
            assert!(rs.lines().any(|l| l == line), "{line} is not a line of board.rs");
        }
        assert_eq!(rs.lines().filter(|l| l.ends_with(": u8 = 22;")).count(), 2);
        let mx = memory_x(&m);
        for line in [
            "    FLASH : ORIGIN = 0x10000000, LENGTH = 12288K",
            "    OVL_LOAD : ORIGIN = 0x10C00000, LENGTH = 2048K",
            "    RAM : ORIGIN = 0x20000000, LENGTH = 512K",
            "    SRAM89 : ORIGIN = 0x20080000, LENGTH = 8K",
            "    PSRAM_BSS : ORIGIN = 0x117F0000, LENGTH = 64K",
            "    ASSERT(ORIGIN(OVL_LOAD) + LENGTH(OVL_LOAD) <= 0x10E00000, \"the overlays' bytes reach the patch store\")",
            "     * 12–14 MiB: the bytes of the file players' code overlays (below), copied into SRAM by",
        ] {
            assert!(mx.lines().any(|l| l == line), "{line} is not a line of memory.x");
        }
        assert!(
            !mx.contains('@'),
            "a placeholder of boards/memory.x.in is left in memory.x"
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_firmware_files_are_up_to_date() {
        // memory.x, each target's board.rs and Cargo.toml's features, as `synth-host board --firmware` writes them.
        let files = firmware_files(&root()).unwrap();
        assert_eq!(files.len(), 5, "3 targets' board.rs, memory.x, Cargo.toml");
        for (path, text) in files {
            let on_disk = std::fs::read_to_string(root().join(&path)).unwrap_or_default();
            assert!(
                on_disk == text,
                "{} is stale: run cargo run -p synth-host -- board --firmware",
                path.display()
            );
        }
    }

    // REQ: BRD-1
    #[test]
    fn the_cargo_features_are_the_targets_features() {
        let fruitjam = (named("fruitjam"), load(&root(), &named("fruitjam")).unwrap());
        let block = cargo_features(&[fruitjam]);
        assert!(block.starts_with(FEATURES_BEGIN) && block.ends_with(&format!("{FEATURES_END}\n")));
        assert!(block.contains(
            "\nfruitjam = [\"board-fruitjam\", \"archives\", \"audio-tlv320\", \"display-dvi\", \"indicator-led\", \
             \"indicator-neopixel\", \"mp3\", \"net-airlift\", \"psram\", \"soundfont\", \"storage-sd\", \"usb-host\"]\n"
        ));
        // The one image enables every target (PLAN M10.6).
        assert!(block.contains("\nauto = [\"fruitjam\"]\n"), "{block}");
        // Every feature a description can ask for is declared, so another board's features.txt builds.
        for f in [
            "board-fruitjam",
            "audio-pcm5100",
            "display-st7567",
            "storage-flash",
            "indicator-rgb",
        ] {
            assert!(block.contains(&format!("\n{f} = []\n")), "{f} is not declared");
        }
        // A driver feature brings in its optional crates (PLAN M10.4).
        for line in [
            "net-cyw43 = [\"dep:cyw43\", \"dep:cyw43-pio\", \"dep:embassy-net\"]",
            "storage-sd = [\"dep:embedded-sdmmc\"]",
            "usb-host = [\"dep:rp-pio-usb-host\", \"dep:embassy-usb-host\"]",
        ] {
            assert!(block.contains(&format!("\n{line}\n")), "{line} is missing");
        }
    }

    // REQ: BRD-1
    #[test]
    fn targets_with_different_memory_maps_are_refused() {
        // One image for every board (PLAN M10.6): a target whose flash size differs can't share firmware/memory.x.
        let dir = std::env::temp_dir().join(format!("synth-host-board-maps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let big = TINY
            .replace("flash_mb = 4", "flash_mb = 16")
            .replace("chip = \"rp2350a\"", "chip = \"rp2350b\"");
        for (path, text) in [
            ("boards/small/board.toml", TINY.to_string()),
            ("boards/big/board.toml", big),
            ("shields/dac/shield.toml", DAC.to_string()),
            (
                "boards/targets.toml",
                "[[target]]\nname = \"a\"\nboard = \"big\"\nshields = [\"dac\"]\nmods = []\nneeds = []\n\n\
                 [[target]]\nname = \"b\"\nboard = \"small\"\nshields = [\"dac\"]\nmods = []\nneeds = []\n"
                    .to_string(),
            ),
            (
                "firmware/Cargo.toml",
                format!("[features]\n{FEATURES_BEGIN}\n{FEATURES_END}\n"),
            ),
        ] {
            std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.join(path), text).unwrap();
        }
        let e = firmware_files(&dir).unwrap_err();
        assert_eq!(
            e,
            ["a and b need different memory maps (flash or PSRAM size): one image can't serve both (PLAN M10.6)"]
        );
        // The same board twice is fine, and the Cargo.toml block is replaced with both targets.
        let same = std::fs::read_to_string(dir.join("boards/targets.toml"))
            .unwrap()
            .replace("\"small\"", "\"big\"");
        std::fs::write(dir.join("boards/targets.toml"), same).unwrap();
        let files = firmware_files(&dir).unwrap();
        let cargo = &files.iter().find(|(p, _)| p.ends_with("Cargo.toml")).unwrap().1;
        assert!(cargo.starts_with("[features]\n# BEGIN") && cargo.contains("\na = [\"board-big\", \"audio-pcm5100\""));
        assert!(cargo.contains("\nb = [\"board-big\"") && cargo.ends_with(&format!("{FEATURES_END}\n")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // REQ: BRD-1
    #[test]
    fn the_pico_targets_check_with_their_mods() {
        let m = load(&root(), &named("pico-plus2-w-audio-gfx")).unwrap();
        assert_eq!(
            features(&m),
            "audio-pcm5100\ndisplay-st7567\nindicator-led\nindicator-rgb\nmp3\nnet-cyw43\npsram\nstorage-flash\n"
        );
        let rs = board_rs(&m);
        assert!(rs.contains("pub const BUTTONS: &[u8] = &[45, 12, 13, 14, 15, 22];\n"));
        assert!(rs.contains("pub const INPUT_ONLY: &[u8] = &[22];\n"));
        assert!(rs.contains("pub const TEXT_COLS: u32 = 21;\npub const TEXT_ROWS: u32 = 8;\n"));
        assert!(rs.contains("pub const I2S_DATA: u8 = 9;\n"));
        assert!(!rs.contains("BACKLIGHT_W"), "the cut pin's constant is gone");
        assert_eq!(rs.matches("pub const QWST_SDA: u8 = 4;").count(), 1);
        let m = load(&root(), &named("pico-plus2-audio-gfx")).unwrap();
        assert_eq!(
            features(&m),
            "audio-pcm5100\ndisplay-st7567\nindicator-led\nindicator-rgb\npsram\nstorage-flash\n"
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_packs_clash_without_their_mods() {
        let mut t = named("pico-plus2-w-audio-gfx");
        t.mods.clear();
        assert_eq!(
            load(&root(), &t).unwrap_err(),
            [
                "GPIO9 claimed twice: pico-audio-pack (i2s.data) and pico-gfx-pack (backlight.w)",
                "GPIO22 claimed twice: pico-audio-pack (audio.mute) and pico-gfx-pack (button.e)",
            ]
        );
        t.mods = vec!["pico-gfx-pack: GP9 cut".to_string()];
        assert_eq!(
            load(&root(), &t).unwrap_err(),
            ["GPIO22 claimed twice: pico-audio-pack (audio.mute) and pico-gfx-pack (button.e)"]
        );
        t.mods = vec![
            "pico-gfx-pack: GP22 input".to_string(),
            "pico-audio-pack: GP9 cut".to_string(),
        ];
        assert_eq!(
            load(&root(), &t).unwrap_err(),
            ["no [audio]: a target needs exactly one audio output"],
            "cutting the DAC's data drops its [audio]"
        );
    }

    // REQ: BRD-1
    #[test]
    fn shared_pins_need_the_same_group() {
        let a = "[[pin]]\ngpio = 8\nfunction = \"x.a\"\nshared = \"bus\"\n";
        let same = "[[pin]]\ngpio = 8\nfunction = \"x.b\"\nshared = \"bus\"\n";
        let other = "[[pin]]\ngpio = 8\nfunction = \"x.b\"\nshared = \"other\"\n";
        let none = "[[pin]]\ngpio = 8\nfunction = \"x.b\"\n";
        let clash = "GPIO8 claimed twice: a (x.a) and b (x.b)";
        assert!(tiny(&[("dac", DAC), ("a", a), ("b", same)], &[], &[]).is_ok());
        assert_eq!(
            tiny(&[("dac", DAC), ("a", a), ("b", other)], &[], &[]).unwrap_err(),
            [clash]
        );
        assert_eq!(
            tiny(&[("dac", DAC), ("a", a), ("b", none)], &[], &[]).unwrap_err(),
            [clash]
        );
        let on_button = a.replace("gpio = 8", "gpio = 0");
        assert_eq!(
            tiny(&[("dac", DAC), ("a", &on_button)], &[], &[]).unwrap_err(),
            ["GPIO0 claimed twice: tiny (button.a) and a (x.a)"]
        );
    }

    // REQ: BRD-1
    #[test]
    fn bad_mods_are_named() {
        let err = |m: &str| tiny(&[("dac", DAC)], &[m], &[]).unwrap_err();
        let usage = |m: &str| format!("mod \"{m}\": write \"<owner>: GP<n> cut\" or \"<owner>: GP<n> input\"");
        assert_eq!(err("dac: GP4 bend"), [usage("dac: GP4 bend")]);
        assert_eq!(err("dac GP4 cut"), [usage("dac GP4 cut")]);
        assert_eq!(err("dac: 4 cut"), [usage("dac: 4 cut")]);
        assert_eq!(err("dac: GP4 cut now"), [usage("dac: GP4 cut now")]);
        assert_eq!(err("gfx: GP4 cut"), ["mod \"gfx: GP4 cut\": gfx is not in this target"]);
        assert_eq!(err("dac: GP5 cut"), ["mod \"dac: GP5 cut\": dac claims no GPIO5"]);
        assert!(tiny(&[("dac", DAC)], &["dac: GP4 cut"], &[]).is_ok());
    }

    // REQ: BRD-1
    #[test]
    fn a_cut_pin_takes_what_used_it() {
        let m = tiny(&[("dac", DAC)], &["dac: GP4 cut"], &[]).unwrap();
        assert!(!board_rs(&m).contains("AUDIO_MUTE"));
        assert!(
            features(&m).contains("audio-pcm5100"),
            "the mute pin isn't one of the audio's pins"
        );
        let keys = "[[pin]]\ngpio = 5\nfunction = \"button.b\"\n[[pin]]\ngpio = 6\nfunction = \"button.c\"\n\n[input]\nbuttons = [\"button.b\", \"button.c\"]\n";
        let m = tiny(&[("dac", DAC), ("keys", keys)], &["keys: GP5 cut"], &[]).unwrap();
        assert_eq!(m.buttons, [0, 6]);
        let m = tiny(&[("dac", DAC)], &["tiny: GP25 cut"], &[]).unwrap();
        assert!(!features(&m).contains("indicator-led"));
        assert_eq!(
            tiny(&[("dac", DAC)], &["tiny: GP0 cut"], &[]).unwrap_err(),
            ["no control input: no buttons and no USB host"]
        );
    }

    // REQ: BRD-1
    #[test]
    fn a_target_has_exactly_one_audio_output_and_a_control() {
        assert_eq!(
            tiny(&[], &[], &[]).unwrap_err(),
            ["no [audio]: a target needs exactly one audio output"]
        );
        let dac2 = DAC.replace("gpio = 1", "gpio = 11").replace("gpio = 2", "gpio = 12");
        let dac2 = dac2.replace("gpio = 3", "gpio = 13").replace("gpio = 4", "gpio = 14");
        let dac2 = dac2.replace("i2s.", "i2s1.").replace("audio.mute", "audio1.mute");
        assert_eq!(
            tiny(&[("dac", DAC), ("dac2", &dac2)], &[], &[]).unwrap_err(),
            ["2 [audio] sections: dac (pcm5100a) and dac2 (pcm5100a)"]
        );
        let host = "[input]\nusb_host = true\n";
        assert!(
            tiny(&[("dac", DAC), ("host", host)], &["tiny: GP0 cut"], &[]).is_ok(),
            "a USB host with no buttons is enough control"
        );
    }

    // REQ: BRD-1
    #[test]
    fn psram_features_need_psram_and_gpios_must_exist() {
        assert_eq!(
            tiny(&[("dac", DAC)], &[], &["soundfont", "mp3", "video"]).unwrap_err(),
            [
                "soundfont needs PSRAM; tiny has none",
                "mp3 needs PSRAM; tiny has none",
                "unknown need \"video\" (soundfont, mp3, archives)",
            ]
        );
        let high = "[[pin]]\ngpio = 30\nfunction = \"x\"\n";
        assert_eq!(
            tiny(&[("dac", DAC), ("high", high)], &[], &[]).unwrap_err(),
            ["high: GPIO30 does not exist on the rp2350a"]
        );
        let twice = "[[pin]]\ngpio = 7\nfunction = \"i2s.data\"\n";
        assert_eq!(
            tiny(&[("dac", DAC), ("twice", twice)], &[], &[]).unwrap_err(),
            ["i2s.data is GPIO1 and GPIO7 (twice)"]
        );
    }

    // REQ: BRD-1
    #[test]
    fn description_errors_are_named() {
        let err = |text: &str, board: bool| parse_desc(text, "x", board).unwrap_err();
        assert_eq!(err("[foo]\n", false), ["x: unknown section [foo]"]);
        assert_eq!(
            err("[audio]\ndriver = \"sb16\"\n", false),
            ["x: unknown audio driver \"sb16\""]
        );
        assert_eq!(
            err("[display]\ndriver = \"st7567\"\npins = [\"lcd.cs\"]\n", false),
            ["x: [display] uses lcd.cs, which no [[pin]] claims"]
        );
        assert_eq!(
            err("[input]\nbuttons = [\"button.z\"]\n", false),
            ["x: [input] uses button.z, which no [[pin]] claims"]
        );
        assert_eq!(
            err("[[pin]]\ngpio = 3\n", false),
            ["x: every [[pin]] needs gpio and function"]
        );
        assert_eq!(
            err("[[pin]]\ngpio = -1\nfunction = \"a\"\n", false),
            ["x: every [[pin]] needs gpio and function"]
        );
        assert_eq!(err(TINY, false), ["x: a shield can't have [board]"]);
        assert_eq!(err("", true), ["x: [board] needs chip, flash_mb and psram_mb"]);
        assert_eq!(
            err(&TINY.replace("rp2350a", "rp2040"), true),
            ["x: unknown chip \"rp2040\" (rp2350a, rp2350b)"]
        );
        let e = err("[[pin]\n", true);
        assert_eq!(e.len(), 1);
        assert!(e[0].starts_with("x: not valid TOML: "));
    }

    // REQ: BRD-1
    #[test]
    fn the_generated_files_of_a_small_board() {
        let m = tiny(&[("dac", DAC)], &["dac: GP4 input"], &[]).unwrap();
        assert_eq!(
            board_rs(&m),
            "// Copyright (c) 2026 A D Webber\n\
             // SPDX-License-Identifier: MIT OR Apache-2.0\n\
             // Generated by `synth-host board` for t (board tiny). Don't edit.\n\
             pub const TARGET: &str = \"t\";\n\
             pub const CHIP: &str = \"rp2350a\";\n\
             pub const FLASH_BYTES: u32 = 4194304;\n\
             pub const PSRAM_BYTES: u32 = 0;\n\
             pub const BUTTONS: &[u8] = &[0];\n\
             pub const INPUT_ONLY: &[u8] = &[4];\n\
             pub const BUTTON_A: u8 = 0;\n\
             pub const I2S_DATA: u8 = 1;\n\
             pub const I2S_BCLK: u8 = 2;\n\
             pub const I2S_LRCLK: u8 = 3;\n\
             pub const AUDIO_MUTE: u8 = 4;\n\
             pub const LED: u8 = 25;\n"
        );
        assert_eq!(features(&m), "audio-pcm5100\nindicator-led\n");
        // No PSRAM: `.psram_bss` gets an empty region (a static put there fails to link).
        let mx = memory_x(&m);
        assert!(mx.starts_with(
            "/* Copyright (c) 2026 A D Webber\n * SPDX-License-Identifier: MIT OR Apache-2.0 */\n\
                 /* Generated by `synth-host board` from boards/memory.x.in for 4 MiB flash and 0 MB PSRAM"
        ));
        assert!(
            mx.lines()
                .any(|l| l == "    PSRAM_BSS : ORIGIN = 0x11000000, LENGTH = 0K")
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_command_writes_three_files_or_nothing() {
        let dir = std::env::temp_dir().join(format!("synth-host-board-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let out = dir.join("fj");
        run(&args(&["fruitjam", "-o", out.to_str().unwrap()])).unwrap();
        assert!(out.join("board.rs").exists() && out.join("memory.x").exists());
        let features_txt = std::fs::read_to_string(out.join("features.txt")).unwrap();
        assert!(features_txt.starts_with("archives\naudio-tlv320\n"));
        let bad = dir.join("bad");
        let e = run(&args(&[
            "pico-plus2-w",
            "--shields",
            "pico-omnibus,pico-audio-pack,pico-gfx-pack",
            "-o",
            bad.to_str().unwrap(),
        ]))
        .unwrap_err();
        assert_eq!(
            e,
            "FAIL: pico-plus2-w+pico-omnibus+pico-audio-pack+pico-gfx-pack: 2 errors, nothing written"
        );
        assert!(!bad.exists());
        let e = run(&args(&["fruitjam", "--shields", "pico-gfx-pack"])).unwrap_err();
        assert!(e.starts_with("fruitjam is a target in boards/targets.toml"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

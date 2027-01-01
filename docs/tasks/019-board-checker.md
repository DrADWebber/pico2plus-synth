## Task 019: Board and shield descriptions and their checker  (PLAN M10.1, REQ BRD-1)

### Goal
The firmware will be built for a **board** plus zero or more **shields** (add-on packs), described in TOML files
(SPEC §15, DECISIONS D-25). This task adds the descriptions of the Fruit Jam and the Pimoroni boards and packs, and
`synth-host board`, which merges a board with its shields, checks the result (pin clashes, one audio output, a way
to control it, PSRAM for the features that need it) and writes `board.rs`, `features.txt` and `memory.x` into
`out/board/<target>/`. Nothing in the firmware uses these files yet (that is M10.2).

### Before you start (the person handing over does this)
In the doer's own copy of the tree: `dev/task-start.sh 019`.

### Read first
- SPEC §15.1 Targets and §15.2 Descriptions (only these two).
- `crates/synth-host/src/main.rs` (how a command is dispatched: `Some("uf2") => uf2::run(&args[1..])`).
- `crates/synth-host/src/assets.rs` lines 50–60 (how a TOML file is read: `let table: toml::Table = text.parse()`).
- You do **not** need HARDWARE.md: the pins are worked out already, in the files below.

### Files
- Create: `boards/fruitjam/board.toml`, `boards/pico-plus2-w/board.toml`, `boards/pico-plus2/board.toml`,
  `shields/pico-omnibus/shield.toml`, `shields/pico-audio-pack/shield.toml`, `shields/pico-gfx-pack/shield.toml`,
  `boards/targets.toml` — each exactly as given below (copy them; don't reorder or "fix" them).
- Create: `crates/synth-host/src/board.rs` — the code below, as given, plus your tests at its end
  (`#[cfg(test)] mod tests`).
- Change: `crates/synth-host/src/main.rs` — four small edits (below).
- Your report: `docs/tasks/019-board-checker-done.md`.
- Don't touch: anything in `firmware/` or `crates/synth-core/`, `dev/`, the SPEC. `dev/task-check.sh` fails on any
  file not listed here.

### The schema (what the files mean)

A **board** file `boards/<name>/board.toml` and a **shield** file `shields/<name>/shield.toml` have these top-level
sections; any other section is an error. The name of a board or shield is its folder's name.

| Section | In | Keys |
|---|---|---|
| `[board]` | boards only (required there; an error in a shield) | `chip` = `"rp2350a"` (GPIO 0–29) or `"rp2350b"` (GPIO 0–47); `flash_mb`; `psram_mb` (0 = none) |
| `[[pin]]` | both, any number | `gpio`; `function` (e.g. `"i2s.data"`); optional `shared` = a bus or line name |
| `[audio]`, `[display]`, `[storage]`, `[network]` | both, at most one each per file | `driver`; `pins` = the functions it needs (each must be claimed by a `[[pin]]` of the same file); `[display]` also `cols`, `rows` |
| `[[indicator]]` | both, any number | `driver`; `pins` |
| `[input]` | both | `buttons` = button functions (claimed in the same file; all buttons are active low with a pull-up); `usb_host` = true/false |
| `[usb]` | both | allowed, not used yet |

Drivers and the firmware feature each gives (SPEC §15.2):

| Section | Driver → feature |
|---|---|
| audio | `tlv320dac3100` → `audio-tlv320`, `pcm5100a` → `audio-pcm5100` |
| display | `dvi-hstx` → `display-dvi`, `st7567` → `display-st7567` |
| storage | `sd-4bit` → `storage-sd`, `flash` → `storage-flash` |
| network | `airlift` → `net-airlift`, `cyw43` → `net-cyw43` |
| indicator | `neopixel` → `indicator-neopixel`, `rgb` → `indicator-rgb`, `led` → `indicator-led` |

Plus `usb-host` (when any part has `usb_host = true`), `psram` (when the board's `psram_mb > 0`) and the target's
`needs`. `features.txt` is all of them sorted, one per line, each line ending in `\n`.

A **target** (`boards/targets.toml`) is a board, a list of shields (in order), `mods` and `needs`:
- `mods` are hardware changes that resolve a pin clash. Exactly two forms: `"<owner>: GP<n> cut"` (the owner's
  pin n is cut off: its claim is removed, and so is every capability of that owner that lists the function in its
  `pins`, and the button if it was one) and `"<owner>: GP<n> input"` (the clash is accepted; the pin is only ever
  read, never driven; it is listed in `INPUT_ONLY` in `board.rs`). The owner is the board or one of the target's
  shields.
- `needs` are features that need the PSRAM: only `soundfont`, `mp3`, `archives`.

### The checks (all errors are collected; each is one line, exactly as written here)

| # | Rule | Error line |
|---|---|---|
| 1 | A section the table doesn't have | `<file>: unknown section [<key>]` |
| 2 | A board without a complete `[board]` | `<file>: [board] needs chip, flash_mb and psram_mb` |
| 3 | A shield with `[board]` | `<file>: a shield can't have [board]` |
| 4 | Unknown chip | `<file>: unknown chip "<chip>" (rp2350a, rp2350b)` |
| 5 | A `[[pin]]` without a non-negative integer `gpio` or without `function` | `<file>: every [[pin]] needs gpio and function` |
| 6 | Unknown driver | `<file>: unknown <section> driver "<driver>"` |
| 7 | A capability's or `[input]`'s function that no `[[pin]]` of the file claims | `<file>: [<section>] uses <function>, which no [[pin]] claims` |
| 8 | A mod not in one of the two forms | `mod "<mod>": write "<owner>: GP<n> cut" or "<owner>: GP<n> input"` |
| 9 | A mod's owner isn't in the target | `mod "<mod>": <owner> is not in this target` |
| 10 | A mod's owner has no claim on that GPIO | `mod "<mod>": <owner> claims no GPIO<n>` |
| 11 | A GPIO above the board's chip's last one | `<owner>: GPIO<n> does not exist on the <chip>` |
| 12 | Two claims on one GPIO (not cut), unless both have the same `shared` value, or one of them is `input` | `GPIO<n> claimed twice: <owner a> (<function a>) and <owner b> (<function b>)` (a before b in board, then shield order) |
| 13 | One function on two different GPIOs | `<function> is GPIO<first> and GPIO<second> (<owner of the second>)` |
| 14 | More than one `[audio]` (`[display]`, `[storage]`, `[network]`) left after cuts | `2 [audio] sections: <owner> (<driver>) and <owner> (<driver>)` |
| 15 | No `[audio]` left | `no [audio]: a target needs exactly one audio output` |
| 16 | No buttons left and no `usb_host` | `no control input: no buttons and no USB host` |
| 17 | A need that isn't one of the three | `unknown need "<need>" (soundfont, mp3, archives)` |
| 18 | A need on a board with `psram_mb = 0` | `<need> needs PSRAM; <board> has none` |

Edge cases (the code below handles them; your tests must cover the ones marked ✱):
- ✱ The same function on the same GPIO from two files (the Qw/ST I2C on the Pico Plus 2 W and the GFX Pack, both
  `shared = "i2c0"`) is **one** constant `QWST_SDA` in `board.rs`, not two, and no error.
- ✱ Two claims **without** `shared` on one pin clash even though `None == None`.
- ✱ The Fruit Jam's GPIO22 is claimed twice (codec reset and Wi-Fi reset, both `shared = "reset"`): no error, two
  constants `CODEC_RESET` and `WIFI_RESET` with the value 22.
- ✱ Cutting the Audio Pack's GP9 (`i2s.data`, one of its `[audio]` pins) drops its `[audio]`: then error 15.
- ✱ Cutting a pin no capability lists (the Audio Pack's mute, the GFX Pack's white backlight) drops only the claim:
  its constant is gone from `board.rs`, the features stay.
- ✱ A USB host with no buttons is enough control.
- The Pico Omnibus file has only a comment (an empty TOML document): a valid shield that claims nothing.

### The description files (copy exactly)

`boards/fruitjam/board.toml`:

```toml
# Adafruit Fruit Jam (HARDWARE.md). SPEC §15.2; checked by `synth-host board fruitjam`.
# The [[pin]] claims (an array of tables; written inline to keep the file short).
pin = [
    { gpio = 0, function = "button.1" },
    { gpio = 1, function = "usb_host.dp" },
    { gpio = 2, function = "usb_host.dm" },
    { gpio = 4, function = "button.2" },
    { gpio = 5, function = "button.3" },
    { gpio = 8, function = "wifi.tx" },
    { gpio = 9, function = "wifi.rx" },
    { gpio = 11, function = "usb_host.power" },
    { gpio = 12, function = "dvi.0" },
    { gpio = 13, function = "dvi.1" },
    { gpio = 14, function = "dvi.2" },
    { gpio = 15, function = "dvi.3" },
    { gpio = 16, function = "dvi.4" },
    { gpio = 17, function = "dvi.5" },
    { gpio = 18, function = "dvi.6" },
    { gpio = 19, function = "dvi.7" },
    { gpio = 20, function = "i2c0.sda" },
    { gpio = 21, function = "i2c0.scl" },
    { gpio = 22, function = "codec.reset", shared = "reset" },
    { gpio = 22, function = "wifi.reset", shared = "reset" },
    { gpio = 23, function = "codec.irq" },
    { gpio = 24, function = "i2s.data" },
    { gpio = 25, function = "i2s.mclk" },
    { gpio = 26, function = "i2s.bclk" },
    { gpio = 27, function = "i2s.lrclk" },
    { gpio = 28, function = "wifi.miso" },
    { gpio = 29, function = "led.red" },
    { gpio = 30, function = "wifi.sck" },
    { gpio = 31, function = "wifi.mosi" },
    { gpio = 32, function = "neopixel" },
    { gpio = 33, function = "sd.detect" },
    { gpio = 34, function = "sd.clk" },
    { gpio = 35, function = "sd.cmd" },
    { gpio = 36, function = "sd.dat0" },
    { gpio = 37, function = "sd.dat1" },
    { gpio = 38, function = "sd.dat2" },
    { gpio = 39, function = "sd.dat3" },
    { gpio = 47, function = "psram.cs" },
]

[board]
chip = "rp2350b"
flash_mb = 16
psram_mb = 8

[audio]
driver = "tlv320dac3100"
pins = ["i2s.data", "i2s.bclk", "i2s.lrclk", "i2c0.sda", "i2c0.scl", "codec.reset"]

[display]
driver = "dvi-hstx"
pins = ["dvi.0", "dvi.1", "dvi.2", "dvi.3", "dvi.4", "dvi.5", "dvi.6", "dvi.7"]
cols = 80
rows = 30

[input]
buttons = ["button.1", "button.2", "button.3"]
usb_host = true

[[indicator]]
driver = "neopixel"
pins = ["neopixel"]

[[indicator]]
driver = "led"
pins = ["led.red"]

[storage]
driver = "sd-4bit"
pins = ["sd.clk", "sd.cmd", "sd.dat0", "sd.dat1", "sd.dat2", "sd.dat3"]

[network]
driver = "airlift"
pins = ["wifi.sck", "wifi.mosi", "wifi.miso", "wifi.reset"]
```

`boards/pico-plus2-w/board.toml`:

```toml
# Pimoroni Pico Plus 2 W (HARDWARE.md "Pimoroni boards and packs", 1b). SPEC §15.2.
# The [[pin]] claims (an array of tables; written inline to keep the file short).
pin = [
    { gpio = 4, function = "qwst.sda", shared = "i2c0" },
    { gpio = 5, function = "qwst.scl", shared = "i2c0" },
    { gpio = 23, function = "wifi.on" },
    { gpio = 24, function = "wifi.data" },
    { gpio = 25, function = "wifi.cs" },
    { gpio = 29, function = "wifi.clk" },
    { gpio = 45, function = "button.boot" },
    { gpio = 47, function = "psram.cs" },
]

[board]
chip = "rp2350b"
flash_mb = 16
psram_mb = 8

[input]
buttons = ["button.boot"]
usb_host = false

# The LED is on the RM2's WL_GPIO0 (driven through cyw43), not an RP2350 pin.
[[indicator]]
driver = "led"
pins = []

[storage]
driver = "flash"
pins = []

[network]
driver = "cyw43"
pins = ["wifi.on", "wifi.data", "wifi.cs", "wifi.clk"]
```

`boards/pico-plus2/board.toml`:

```toml
# Pimoroni Pico Plus 2 (HARDWARE.md "Pimoroni boards and packs", 1a). SPEC §15.2.
# The [[pin]] claims (an array of tables; written inline to keep the file short).
pin = [
    { gpio = 4, function = "qwst.sda", shared = "i2c0" },
    { gpio = 5, function = "qwst.scl", shared = "i2c0" },
    { gpio = 24, function = "vbus.sense" },
    { gpio = 25, function = "led" },
    { gpio = 45, function = "button.boot" },
    { gpio = 47, function = "psram.cs" },
]

[board]
chip = "rp2350b"
flash_mb = 16
psram_mb = 8

[input]
buttons = ["button.boot"]
usb_host = false

[[indicator]]
driver = "led"
pins = ["led"]

[storage]
driver = "flash"
pins = []
```

`shields/pico-omnibus/shield.toml`:

```toml
# Pimoroni Pico Omnibus (dual expander, HARDWARE.md 4): wires both slots straight through; claims no pins.
```

`shields/pico-audio-pack/shield.toml`:

```toml
# Pimoroni Pico Audio Pack (HARDWARE.md 2): PCM5100A over I2S, no I2C; MUTE active low with a pull-up.
# The [[pin]] claims (an array of tables; written inline to keep the file short).
pin = [
    { gpio = 9, function = "i2s.data" },
    { gpio = 10, function = "i2s.bclk" },
    { gpio = 11, function = "i2s.lrclk" },
    { gpio = 22, function = "audio.mute" },
]

[audio]
driver = "pcm5100a"
pins = ["i2s.data", "i2s.bclk", "i2s.lrclk"]
```

`shields/pico-gfx-pack/shield.toml`:

```toml
# Pimoroni Pico GFX Pack (HARDWARE.md 3): ST7567 128x64 LCD on SPI0, RGBW backlight, 5 buttons (active low).
# The [[pin]] claims (an array of tables; written inline to keep the file short).
pin = [
    { gpio = 4, function = "qwst.sda", shared = "i2c0" },
    { gpio = 5, function = "qwst.scl", shared = "i2c0" },
    { gpio = 6, function = "backlight.r" },
    { gpio = 7, function = "backlight.g" },
    { gpio = 8, function = "backlight.b" },
    { gpio = 9, function = "backlight.w" },
    { gpio = 12, function = "button.a" },
    { gpio = 13, function = "button.b" },
    { gpio = 14, function = "button.c" },
    { gpio = 15, function = "button.d" },
    { gpio = 17, function = "lcd.cs" },
    { gpio = 18, function = "lcd.sck" },
    { gpio = 19, function = "lcd.mosi" },
    { gpio = 20, function = "lcd.dc" },
    { gpio = 21, function = "lcd.reset" },
    { gpio = 22, function = "button.e" },
]

[display]
driver = "st7567"
pins = ["lcd.cs", "lcd.sck", "lcd.mosi", "lcd.dc", "lcd.reset"]
cols = 21
rows = 8

[input]
buttons = ["button.a", "button.b", "button.c", "button.d", "button.e"]

[[indicator]]
driver = "rgb"
pins = ["backlight.r", "backlight.g", "backlight.b"]
```

`boards/targets.toml`:

```toml
# Every target `synth-host board <target>` knows (SPEC §15.1). A target is a board plus shields; `mods` are hardware
# changes that resolve pin clashes ("<owner>: GP<n> cut" or "<owner>: GP<n> input"); `needs` are features that need
# PSRAM (soundfont, mp3, archives).

[[target]]
name = "fruitjam"
board = "fruitjam"
shields = []
mods = []
needs = ["soundfont", "mp3", "archives"]

[[target]]
name = "pico-plus2-w-audio-gfx"
board = "pico-plus2-w"
shields = ["pico-omnibus", "pico-audio-pack", "pico-gfx-pack"]
mods = ["pico-gfx-pack: GP9 cut", "pico-audio-pack: GP22 input"]
needs = ["mp3"]

[[target]]
name = "pico-plus2-audio-gfx"
board = "pico-plus2"
shields = ["pico-omnibus", "pico-audio-pack", "pico-gfx-pack"]
mods = ["pico-gfx-pack: GP9 cut", "pico-audio-pack: GP22 input"]
needs = []
```

### The code: `crates/synth-host/src/board.rs` (use it as given; your tests go after it)

How it fits together: `parse_desc` reads one file into a `Desc` (checks 1-7); `merge` applies the mods to all
claims (8-10), then checks GPIO ranges (11), clashes (12) and constant names (13), drops what cut pins took, and
checks the capabilities, control and needs (14-18); `features`, `board_rs` and `memory_x` make the three files;
`load` reads a target's files from the tree; `run` is the command. The order of the checks inside `merge` decides
the order of the error lines your tests compare.

```rust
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

/// `board.rs`: the target's sizes and pins as constants.
pub fn board_rs(m: &Merged) -> String {
    let mut s = format!(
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

/// `memory.x`'s MEMORY block (the numbers of firmware/memory.x: the last 2 MB of flash kept for patches, the top
/// 64 KB of the PSRAM for `.psram_bss`).
pub fn memory_x(m: &Merged) -> String {
    let mut s = format!(
        "/* Generated by `synth-host board` for {}. Don't edit. */\nMEMORY {{\n",
        m.target
    );
    s += &format!(
        "    FLASH : ORIGIN = 0x10000000, LENGTH = {}K\n",
        (m.flash_mb - 2) * 1024
    );
    s += "    RAM : ORIGIN = 0x20000000, LENGTH = 512K\n";
    s += "    SRAM89 : ORIGIN = 0x20080000, LENGTH = 8K\n";
    if m.psram_mb > 0 {
        let top = 0x1100_0000 + m.psram_mb * 1024 * 1024 - 64 * 1024;
        s += &format!("    PSRAM_BSS : ORIGIN = 0x{top:08X}, LENGTH = 64K\n");
    }
    s += "}\n";
    s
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

pub fn run(args: &[String]) -> Result<(), String> {
    let usage = "usage: synth-host board <target | board> [--shields a,b] [--mods \"m1,m2\"] [--needs n1,n2] [--root DIR] [-o DIR]";
    let Some(name) = args.first() else {
        return Err(usage.to_string());
    };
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
```

### `main.rs` (four edits)
1. In the doc comment's command list, after the `ls-archive` line:
   ```
   //!   synth-host board <target | board> [--shields a,b] [--mods m1,m2] [--needs n1,n2] [--root DIR] [-o DIR]
   //!                                                       check a board + shields, write out/board/<target>/ (M10.1)
   ```
2. `mod board;` after `mod assets;`.
3. In `USAGE`, a last line `  synth-host board <target | board> [--shields a,b] [--mods m1,m2] [--needs n1,n2] [--root DIR] [-o DIR]`
   (the closing `";` moves to the end of it).
4. In `main`'s `match`, after the `ls-archive` arm: `Some("board") => board::run(&args[1..]),`

Then try it: `cargo run -q -p synth-host -- board fruitjam` prints
`== fruitjam: checked, wrote board.rs, features.txt, memory.x into …/out/board/fruitjam`, and
`cargo run -q -p synth-host -- board pico-plus2-w --shields pico-omnibus,pico-audio-pack,pico-gfx-pack` prints the
two `error: GPIO… claimed twice` lines of test 3 and fails.

### Tests to add (at the end of `board.rs`, in `#[cfg(test)] mod tests { use super::*; … }`)

Write **exactly these 11 tests** in this module (the check counts them), each with `// REQ: BRD-1` on the line above
`#[test]`. Compare whole error lists with `assert_eq!(…unwrap_err(), [ "…", "…" ])` — exact strings, exact order.

Helpers to put at the top of the module (use them as given):

```rust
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
        parse_targets(&text).unwrap().into_iter().find(|t| t.name == name).unwrap()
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
```

1. `the_fruit_jam_checks_and_gives_its_files`: `let m = load(&root(), &named("fruitjam")).unwrap();`
   - `features(&m)` ==
     `"archives\naudio-tlv320\ndisplay-dvi\nindicator-led\nindicator-neopixel\nmp3\nnet-airlift\npsram\nsoundfont\nstorage-sd\nusb-host\n"`
   - `board_rs(&m)` has each of these as a whole line: `pub const TARGET: &str = "fruitjam";`,
     `pub const FLASH_BYTES: u32 = 16777216;`, `pub const PSRAM_BYTES: u32 = 8388608;`, `pub const TEXT_COLS: u32 = 80;`,
     `pub const BUTTONS: &[u8] = &[0, 4, 5];`, `pub const INPUT_ONLY: &[u8] = &[];`, `pub const I2S_DATA: u8 = 24;`,
     `pub const CODEC_RESET: u8 = 22;`, `pub const WIFI_RESET: u8 = 22;`, `pub const PSRAM_CS: u8 = 47;`
     (`rs.lines().any(|l| l == line)`), and exactly 2 lines end with `: u8 = 22;`.
   - `memory_x(&m)` == `"/* Generated by `synth-host board` for fruitjam. Don't edit. */\nMEMORY {\n    FLASH : ORIGIN = 0x10000000, LENGTH = 14336K\n    RAM : ORIGIN = 0x20000000, LENGTH = 512K\n    SRAM89 : ORIGIN = 0x20080000, LENGTH = 8K\n    PSRAM_BSS : ORIGIN = 0x117F0000, LENGTH = 64K\n}\n"`
     (in Rust: a normal string with `\n`; the backticks are part of the text).
2. `the_pico_targets_check_with_their_mods`: target `pico-plus2-w-audio-gfx` loads; its features ==
   `"audio-pcm5100\ndisplay-st7567\nindicator-led\nindicator-rgb\nmp3\nnet-cyw43\npsram\nstorage-flash\n"`; its
   `board_rs` contains `"pub const BUTTONS: &[u8] = &[45, 12, 13, 14, 15, 22];\n"`,
   `"pub const INPUT_ONLY: &[u8] = &[22];\n"`, `"pub const TEXT_COLS: u32 = 21;\npub const TEXT_ROWS: u32 = 8;\n"`,
   `"pub const I2S_DATA: u8 = 9;\n"`; does **not** contain `BACKLIGHT_W`; contains
   `"pub const QWST_SDA: u8 = 4;"` exactly once (`matches(..).count() == 1`). Target `pico-plus2-audio-gfx` loads
   with features `"audio-pcm5100\ndisplay-st7567\nindicator-led\nindicator-rgb\npsram\nstorage-flash\n"`.
3. `the_packs_clash_without_their_mods`: `let mut t = named("pico-plus2-w-audio-gfx");`
   - `t.mods.clear()`: `load` errors ==
     `["GPIO9 claimed twice: pico-audio-pack (i2s.data) and pico-gfx-pack (backlight.w)", "GPIO22 claimed twice: pico-audio-pack (audio.mute) and pico-gfx-pack (button.e)"]`
   - mods `["pico-gfx-pack: GP9 cut"]`: errors == `["GPIO22 claimed twice: pico-audio-pack (audio.mute) and pico-gfx-pack (button.e)"]`
   - mods `["pico-gfx-pack: GP22 input", "pico-audio-pack: GP9 cut"]` (the input on the **other** side, and the
     DAC's data cut): errors == `["no [audio]: a target needs exactly one audio output"]`.
4. `shared_pins_need_the_same_group`: shields of one pin each, on GPIO8, function `x.a` (shield `a`) and `x.b`
   (shield `b`): `a` has `shared = "bus"`. With `("dac", DAC), ("a", a), ("b", b)` and no mods:
   `b` with `shared = "bus"` → `Ok`; `b` with `shared = "other"` → `Err(["GPIO8 claimed twice: a (x.a) and b (x.b)"])`;
   `b` without `shared` → the same error. And `a` moved to GPIO0 (`("dac", DAC), ("a", a0)`) →
   `["GPIO0 claimed twice: tiny (button.a) and a (x.a)"]`.
5. `bad_mods_are_named`: with `tiny(&[("dac", DAC)], &[m], &[])`:
   `"dac: GP4 bend"`, `"dac GP4 cut"`, `"dac: 4 cut"`, `"dac: GP4 cut now"` each give exactly
   `["mod \"<m>\": write \"<owner>: GP<n> cut\" or \"<owner>: GP<n> input\""]` (with `<m>` replaced by the mod, the
   rest literal); `"gfx: GP4 cut"` → `["mod \"gfx: GP4 cut\": gfx is not in this target"]`;
   `"dac: GP5 cut"` → `["mod \"dac: GP5 cut\": dac claims no GPIO5"]`; `"dac: GP4 cut"` → `Ok`.
6. `a_cut_pin_takes_what_used_it`: mod `"dac: GP4 cut"` → `board_rs` has no `AUDIO_MUTE`, features still contain
   `audio-pcm5100`. A shield `keys` claiming `button.b` on GPIO5 and `button.c` on GPIO6, both in its
   `[input] buttons`, with mod `"keys: GP5 cut"` → `m.buttons == [0, 6]`. Mod `"tiny: GP25 cut"` → features have no
   `indicator-led`. Mod `"tiny: GP0 cut"` (with only `DAC`) → `["no control input: no buttons and no USB host"]`.
7. `a_target_has_exactly_one_audio_output_and_a_control`: `tiny(&[], &[], &[])` →
   `["no [audio]: a target needs exactly one audio output"]`. A second DAC shield `dac2` (DAC's text with GPIOs
   11–14 and functions `i2s1.data`, `i2s1.bclk`, `i2s1.lrclk`, `audio1.mute`) next to `dac` →
   `["2 [audio] sections: dac (pcm5100a) and dac2 (pcm5100a)"]`. A shield `host` = `"[input]\nusb_host = true\n"`
   with `dac` and mod `"tiny: GP0 cut"` → `Ok`.
8. `psram_features_need_psram_and_gpios_must_exist`: needs `["soundfont", "mp3", "video"]` with `dac` →
   `["soundfont needs PSRAM; tiny has none", "mp3 needs PSRAM; tiny has none", "unknown need \"video\" (soundfont, mp3, archives)"]`.
   A shield `high` claiming GPIO30 (`function = "x"`) → `["high: GPIO30 does not exist on the rp2350a"]`.
   A shield `twice` claiming GPIO7 as `i2s.data` → `["i2s.data is GPIO1 and GPIO7 (twice)"]`.
9. `description_errors_are_named`: `parse_desc(text, "x", is_board).unwrap_err()` for:
   `"[foo]\n"` (shield) → `["x: unknown section [foo]"]`; `"[audio]\ndriver = \"sb16\"\n"` →
   `["x: unknown audio driver \"sb16\""]`; `"[display]\ndriver = \"st7567\"\npins = [\"lcd.cs\"]\n"` →
   `["x: [display] uses lcd.cs, which no [[pin]] claims"]`; `"[input]\nbuttons = [\"button.z\"]\n"` →
   `["x: [input] uses button.z, which no [[pin]] claims"]`; `"[[pin]]\ngpio = 3\n"` and
   `"[[pin]]\ngpio = -1\nfunction = \"a\"\n"` → `["x: every [[pin]] needs gpio and function"]`; `TINY` as a shield →
   `["x: a shield can't have [board]"]`; `""` as a board → `["x: [board] needs chip, flash_mb and psram_mb"]`;
   `TINY` with `rp2350a` replaced by `rp2040`, as a board → `["x: unknown chip \"rp2040\" (rp2350a, rp2350b)"]`;
   `"[[pin]\n"` → one error that starts with `"x: not valid TOML: "` (the rest is the toml crate's message).
10. `the_generated_files_of_a_small_board`: `tiny(&[("dac", DAC)], &["dac: GP4 input"], &[]).unwrap()`:
    `board_rs(&m)` == exactly these 13 lines (each ending in `\n`):
    ```
    // Generated by `synth-host board` for t (board tiny). Don't edit.
    pub const TARGET: &str = "t";
    pub const CHIP: &str = "rp2350a";
    pub const FLASH_BYTES: u32 = 4194304;
    pub const PSRAM_BYTES: u32 = 0;
    pub const BUTTONS: &[u8] = &[0];
    pub const INPUT_ONLY: &[u8] = &[4];
    pub const BUTTON_A: u8 = 0;
    pub const I2S_DATA: u8 = 1;
    pub const I2S_BCLK: u8 = 2;
    pub const I2S_LRCLK: u8 = 3;
    pub const AUDIO_MUTE: u8 = 4;
    pub const LED: u8 = 25;
    ```
    `features(&m)` == `"audio-pcm5100\nindicator-led\n"`; `memory_x(&m)` ==
    `"/* Generated by `synth-host board` for t. Don't edit. */\nMEMORY {\n    FLASH : ORIGIN = 0x10000000, LENGTH = 2048K\n    RAM : ORIGIN = 0x20000000, LENGTH = 512K\n    SRAM89 : ORIGIN = 0x20080000, LENGTH = 8K\n}\n"`
    (no PSRAM line).
11. `the_command_writes_three_files_or_nothing`: in `std::env::temp_dir().join(format!("synth-host-board-{}", std::process::id()))`
    (remove it first if it exists, and at the end): `run(&["fruitjam", "-o", <dir>/fj])` is `Ok`, writes `board.rs`
    and `memory.x`, and `features.txt` starts with `"archives\naudio-tlv320\n"`. `run(&["pico-plus2-w", "--shields",
    "pico-omnibus,pico-audio-pack,pico-gfx-pack", "-o", <dir>/bad])` is
    `Err("FAIL: pico-plus2-w+pico-omnibus+pico-audio-pack+pico-gfx-pack: 2 errors, nothing written")` and
    `<dir>/bad` doesn't exist. `run(&["fruitjam", "--shields", "pico-gfx-pack"])` is an `Err` starting with
    `"fruitjam is a target in boards/targets.toml"`. (`run` takes `&[String]`: build the vector with
    `.iter().map(|s| s.to_string()).collect::<Vec<_>>()`.)

### How you are checked
`dev/mutations/019-board.tsv` plants 16 small bugs in the code above, one at a time (`dev/mutate.sh` puts each in,
runs `cargo test -p synth-host board::tests`, and puts the code back). Your tests must catch every one:
`dev/mutate.sh dev/mutations/019-board.tsv 2>&1 | tail -3`. A `SURVIVED` line names a bug your tests miss: read that
line of the `.tsv` (the text before and after), find which test above should catch it, and check that you wrote that
test with the exact values given. Never edit the `.tsv` or the given code to make it pass.

### Dependencies
None new (`toml` is already a synth-host dependency).

### Not part of this
Using the files in the firmware (M10.2), `dev/check.sh` building every target, a `--all` option, the SECTIONS part
of `memory.x` (only the MEMORY block is generated), button active levels (all are active low).

### Done when
`cargo fmt --all`, then `dev/task-check.sh 019` prints `== task check passed`. Put its whole output in your report.
Tick the first two items of PLAN M10.1 (not the third: the firmware doesn't use the files yet).

<!-- task-check
files: boards/fruitjam/board.toml boards/pico-plus2-w/board.toml boards/pico-plus2/board.toml boards/targets.toml shields/pico-omnibus/shield.toml shields/pico-audio-pack/shield.toml shields/pico-gfx-pack/shield.toml crates/synth-host/src/board.rs crates/synth-host/src/main.rs
new-tests: 11
tests: the_fruit_jam_checks_and_gives_its_files the_pico_targets_check_with_their_mods the_packs_clash_without_their_mods shared_pins_need_the_same_group bad_mods_are_named a_cut_pin_takes_what_used_it a_target_has_exactly_one_audio_output_and_a_control psram_features_need_psram_and_gpios_must_exist description_errors_are_named the_generated_files_of_a_small_board the_command_writes_three_files_or_nothing
expect: cargo test -q -p synth-host --bin synth-host board::tests 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 11 passed; 0 failed
expect: cargo run -q -p synth-host -- board pico-plus2-w-audio-gfx 2>&1 | tail -1 | sed 's/ into .*//' => == pico-plus2-w-audio-gfx: checked, wrote board.rs, features.txt, memory.x
expect: cargo run -q -p synth-host -- board pico-plus2-w --shields pico-omnibus,pico-audio-pack,pico-gfx-pack 2>&1 | head -1 => error: GPIO9 claimed twice: pico-audio-pack (i2s.data) and pico-gfx-pack (backlight.w)
expect: dev/mutate.sh dev/mutations/019-board.tsv 2>&1 | tail -1 => == mutations: 16 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which board and packs the one universal image runs on (PLAN M10.6, SPEC §15.9, BRD-1): pure decisions over the
//! raw readings the firmware takes at start-up, before any pin is driven as an output, plus the `/synth.json`
//! `board` and `packs` overrides (SPEC §15.7), which win over the probes unless strong evidence contradicts the
//! board set (`refusal`: a codec ACK refuses a Pico board, the Plus 2's pulls without a codec refuse the Fruit Jam).
//!
//! The firmware fills a `Probes` step by step (SPEC §15.9 gives the order; `ask_codec` and `ask_cyw43` say whether a
//! step is wanted), then calls `decide`. Every reading is an integer, a bool or an enum, so there is nothing that can
//! be NaN; out-of-range numbers (a rise time of `u32::MAX`, any register value) have a defined meaning. Each result
//! carries how it was found (`How`) and why (`BoardWhy`, `PackWhy`), for the console's banner and `version`.
//!
//! When the readings disagree the result is the one that drives the fewest pins: `Board::Unknown` (the firmware
//! starts only the USB console and says to set `board` in `/synth.json`), no GFX Pack. The one exception is the
//! Audio Pack on a Pico board: assumed present unless GP22 clearly floats, because every Pico target needs it and its
//! I2S pins (GP9–11) drive nothing else there (GP9 is taped on the GFX Pack).

use core::fmt;

/// The CYW43439's gSPI test register (`REG_BUS_TEST_RO`), as the `cyw43` driver's `read32_swapped` returns it
/// (PLAN M10.6).
pub const CYW43_TEST: u32 = 0xFEED_BEAD;
/// The same read in 16-bit-swapped order (the bus's start-up word mode), also accepted (chosen, not from the plan).
pub const CYW43_TEST_SWAPPED: u32 = 0xBEAD_FEED;
/// A GFX Pack backlight enable (10 nF to ground, PLAN: ~0.5 ms with the internal pull-up) rises no faster than this;
/// a bare pin rises in about a microsecond. Chosen (10× from both); to be checked by the board spike.
pub const GFX_SLOW_US: u32 = 50;
/// How long the firmware waits for a GP6–8 rise before calling it `Rise::Timeout` (chosen: 10× the plan's 0.5 ms).
pub const GFX_TIMEOUT_US: u32 = 5000;
/// How long after releasing a driven pin the firmware reads it (`Pull::from_reads`; PLAN M10.6: ~10 µs).
pub const PULL_SETTLE_US: u32 = 10;
/// How many times the firmware reads the CYW43's test register before giving up (1 ms apart, after the 250 ms power-up
/// wait). The `cyw43` driver's bus init repeats the read until it gives `CYW43_TEST` (cyw43 0.7 `spi.rs`,
/// `SpiBus::init`); the probe does the same, bounded (PLAN M10.6).
pub const CYW43_TEST_READS: u8 = 50;

/// A board the image knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Board {
    /// Adafruit Fruit Jam (`boards/fruitjam`).
    FruitJam,
    /// Pimoroni Pico Plus 2 (`boards/pico-plus2`).
    PicoPlus2,
    /// Pimoroni Pico Plus 2 W (`boards/pico-plus2-w`).
    PicoPlus2W,
    /// Not found: the firmware drives no pins but USB's and asks for `board` in `/synth.json`.
    Unknown,
}

impl Board {
    /// The boards a setting can name.
    pub const KNOWN: [Board; 3] = [Board::FruitJam, Board::PicoPlus2, Board::PicoPlus2W];

    /// The name in `boards/` and `/synth.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Board::FruitJam => "fruitjam",
            Board::PicoPlus2 => "pico-plus2",
            Board::PicoPlus2W => "pico-plus2-w",
            Board::Unknown => "unknown",
        }
    }

    /// `name`'s inverse for the known boards, any case.
    pub fn parse(s: &str) -> Option<Board> {
        let s = s.trim();
        Board::KNOWN.iter().copied().find(|b| s.eq_ignore_ascii_case(b.name()))
    }

    /// A Pimoroni Pico Plus 2 (W or not): takes packs on its header.
    pub const fn is_pico(self) -> bool {
        matches!(self, Board::PicoPlus2 | Board::PicoPlus2W)
    }
}

/// The packs on a Pico board's header (through the Omnibus). The Fruit Jam takes none.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Packs {
    /// Pimoroni Pico Audio Pack (PCM5100A on GP9–11, MUTE on GP22).
    pub audio: bool,
    /// Pimoroni Pico GFX Pack (ST7567 LCD, RGB backlight GP6–8, buttons).
    pub gfx: bool,
}

impl Packs {
    pub const NONE: Packs = Packs {
        audio: false,
        gfx: false,
    };

    /// A pack's name in `/synth.json`'s `packs`, any case: `audio` or `gfx`.
    pub fn add(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.eq_ignore_ascii_case("audio") {
            self.audio = true;
        } else if name.eq_ignore_ascii_case("gfx") {
            self.gfx = true;
        } else {
            return false;
        }
        true
    }
}

impl fmt::Display for Packs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match (self.audio, self.gfx) {
            (false, false) => "none",
            (true, false) => "audio",
            (false, true) => "gfx",
            (true, true) => "audio+gfx",
        })
    }
}

/// `/synth.json` `board`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BoardSetting {
    /// Found by the probes (the default).
    #[default]
    Auto,
    Fixed(Board),
}

impl BoardSetting {
    /// `auto` or a known board's name, any case.
    pub fn parse(s: &str) -> Option<BoardSetting> {
        if s.trim().eq_ignore_ascii_case("auto") {
            return Some(BoardSetting::Auto);
        }
        Board::parse(s).map(BoardSetting::Fixed)
    }

    pub const fn name(self) -> &'static str {
        match self {
            BoardSetting::Auto => "auto",
            BoardSetting::Fixed(b) => b.name(),
        }
    }
}

/// `/synth.json` `packs`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PacksSetting {
    /// Found by the probes (the default).
    #[default]
    Auto,
    Fixed(Packs),
}

/// What a pin did when driven, released and read `PULL_SETTLE_US` later, with the pad's own pulls off (internal
/// pulls are unreliable on A2 silicon, erratum E9).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Pull {
    /// Not probed.
    #[default]
    NotRead,
    /// High after driving low and after driving high: an external pull-up.
    Up,
    /// Low both times: an external pull-down.
    Down,
    /// Kept what it was driven to: nothing pulls it.
    Floating,
    /// High after low but low after high: noise or a signal; means nothing.
    Contradictory,
}

impl Pull {
    /// From the two reads: `after_low` (driven low, released, read), `after_high` (driven high, released, read).
    pub const fn from_reads(after_low: bool, after_high: bool) -> Pull {
        match (after_low, after_high) {
            (true, true) => Pull::Up,
            (false, false) => Pull::Down,
            (false, true) => Pull::Floating,
            (true, false) => Pull::Contradictory,
        }
    }

    /// For the console's raw readings (`version`).
    pub const fn name(self) -> &'static str {
        match self {
            Pull::NotRead => "not read",
            Pull::Up => "up",
            Pull::Down => "down",
            Pull::Floating => "floating",
            Pull::Contradictory => "contradictory",
        }
    }

    /// An external pull either way.
    const fn pulled(self) -> bool {
        matches!(self, Pull::Up | Pull::Down)
    }
}

/// A GFX Pack probe pin (GP6, 7, 8): driven low ≥ 1 ms (to empty a 10 nF capacitor), released with the internal
/// pull-up on, and timed until it reads high.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Rise {
    #[default]
    NotMeasured,
    /// Read high after this many microseconds.
    Us(u32),
    /// Still low after `GFX_TIMEOUT_US`.
    Timeout,
}

impl fmt::Display for Rise {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rise::NotMeasured => f.write_str("not measured"),
            Rise::Us(us) => write!(f, "{us} us"),
            Rise::Timeout => f.write_str("timeout"),
        }
    }
}

impl Rise {
    /// `Some(true)` slow (a capacitor or a load), `Some(false)` fast (a bare pin), `None` no vote.
    const fn slow(self) -> Option<bool> {
        match self {
            Rise::NotMeasured => None,
            Rise::Us(us) => Some(us >= GFX_SLOW_US),
            Rise::Timeout => Some(true),
        }
    }
}

/// [`Probes::i2c_freed`] when SDA was still held low after the recovery's 9 SCL clocks.
pub const I2C_STUCK: u8 = 0xFF;

/// The raw readings (SPEC §15.9). `Probes::NONE` is "nothing read"; the firmware fills in what it measured.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Probes {
    /// GPIO45: the Plus 2's BOOT/USER button (10 k pull-up); an analog header pin (A5) on the Fruit Jam.
    pub gpio45: Pull,
    /// GPIO1 and GPIO2: the Fruit Jam's USB host D+ and D− (to the CH334F hub); header GP1/GP2 on a Plus 2.
    pub usb_dp: Pull,
    pub usb_dm: Pull,
    /// A write to I2C address 0x18 on GPIO20/21 (open drain) was acknowledged: the Fruit Jam's TLV320DAC3100.
    /// `None`: not asked.
    pub codec_ack: Option<bool>,
    /// The I2C bus recovery before the codec read: 0 when SDA was high (the bus idle), 1–9 the SCL
    /// clocks it took until a device let SDA go, [`I2C_STUCK`] when SDA stayed low after 9. Only with `codec_ack`.
    pub i2c_freed: u8,
    /// How many address reads the codec probe made (1, or 2 when the first wasn't acknowledged; 0: not asked).
    pub codec_reads: u8,
    /// The codec reset step ([`ask_codec_reset`]): `None` not done; `Some(answered)` after the Fruit
    /// Jam's own codec/ESP32-C6 reset on GPIO22 and the codec asked again. `codec_ack` then holds that answer.
    pub codec_after_reset: Option<bool>,
    /// The CYW43439's test register read over gSPI on GPIO23/24/25/29 after powering WL_ON (the last read: the
    /// first that answered, or the last of `CYW43_TEST_READS`). `None`: not read.
    pub cyw43_test: Option<u32>,
    /// How many test-register reads that took (0: not read).
    pub cyw43_reads: u8,
    /// GP22: the Audio Pack's MUTE line (10 k pull-up); also the GFX Pack's button E (to ground).
    pub gp22: Pull,
    /// GP6, GP7, GP8: the GFX Pack's R, G, B backlight enables (10 nF each).
    pub gfx_rise: [Rise; 3],
}

impl Probes {
    pub const NONE: Probes = Probes {
        gpio45: Pull::NotRead,
        usb_dp: Pull::NotRead,
        usb_dm: Pull::NotRead,
        codec_ack: None,
        i2c_freed: 0,
        codec_reads: 0,
        codec_after_reset: None,
        cyw43_test: None,
        cyw43_reads: 0,
        gp22: Pull::NotRead,
        gfx_rise: [Rise::NotMeasured; 3],
    };

    /// Both USB host lines are pulled externally (the Fruit Jam's host pull-downs, or the hub's D+ pull-up).
    const fn usb_pulled(&self) -> bool {
        self.usb_dp.pulled() && self.usb_dm.pulled()
    }

    /// Both USB host lines read `Floating`: nothing on them, as GP1/GP2 on a Plus 2's header. Anything else (one
    /// line pulled, as the Fruit Jam's hub's D+ pull-up with D− floating; not read; contradictory) is not.
    const fn usb_floating(&self) -> bool {
        matches!((self.usb_dp, self.usb_dm), (Pull::Floating, Pull::Floating))
    }

    /// GPIO45 has the Plus 2's pull-up.
    const fn boot_pulled_up(&self) -> bool {
        matches!(self.gpio45, Pull::Up)
    }

    /// The Plus 2's signs: GPIO45 pulled up and GP1/GP2 floating.
    const fn plus2_pulls(&self) -> bool {
        self.boot_pulled_up() && self.usb_floating()
    }

    const fn cyw43_answered(&self) -> bool {
        matches!(self.cyw43_test, Some(CYW43_TEST | CYW43_TEST_SWAPPED))
    }
}

impl fmt::Display for Probes {
    /// The raw readings, one line for `version` (so a wrong detection can be diagnosed on the board): `probes:
    /// GPIO45 up, GPIO1 floating, GPIO2 floating; codec not asked; CYW43 0xFEEDBEAD (1 read); GP22 up; GP6-8 480 us,
    /// …`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "probes: GPIO45 {}, GPIO1 {}, GPIO2 {}; codec ",
            self.gpio45.name(),
            self.usb_dp.name(),
            self.usb_dm.name()
        )?;
        // After the reset step `codec_ack` is the second answer; the first was silent (`ask_codec_reset`).
        f.write_str(match (self.codec_after_reset, self.codec_ack) {
            (Some(_), _) | (None, Some(false)) => "silent",
            (None, None) => "not asked",
            (None, Some(true)) => "answered at 0x18",
        })?;
        if self.codec_ack.is_some() {
            match self.i2c_freed {
                0 => {}
                I2C_STUCK => f.write_str(" (SDA held low, not freed by 9 clocks)")?,
                n => write!(f, " (SDA was held low: freed after {n} clocks)")?,
            }
            if self.codec_reads > 1 {
                write!(f, " ({} reads)", self.codec_reads)?;
            }
        }
        match self.codec_after_reset {
            None => {}
            Some(true) => f.write_str(", answered after a reset (GPIO22)")?,
            Some(false) => f.write_str(", also after a reset (GPIO22)")?,
        }
        match self.cyw43_test {
            None => f.write_str("; CYW43 not read")?,
            Some(v) => {
                let s = if self.cyw43_reads == 1 { "" } else { "s" };
                write!(f, "; CYW43 {v:#010X} ({} read{s})", self.cyw43_reads)?;
            }
        }
        let [a, b, c] = self.gfx_rise;
        write!(f, "; GP22 {}; GP6-8 {a}, {b}, {c}", self.gp22.name())
    }
}

/// Whether the firmware should ask for the codec at I2C 0x18 next (after the pull probes): unless the pulls clearly
/// say Plus 2 (GPIO45 pulled up, GP1/GP2 floating). Open drain only, so it never drives a line high.
pub const fn ask_codec(p: &Probes) -> bool {
    !p.plus2_pulls()
}

/// Whether the firmware should ask for the codec when the settings set `board`: always (the override guard needs
/// the codec's answer, `refusal`), else `ask_codec`. Open drain at 100 kHz on GPIO20/21, a one-byte read: on a
/// Pico those are free header pins or the GFX Pack's LCD DC and RESET inputs (its driver resets the LCD again), so
/// the read is safe on every board.
pub const fn ask_codec_for(setting: BoardSetting, p: &Probes) -> bool {
    match setting {
        BoardSetting::Auto => ask_codec(p),
        BoardSetting::Fixed(_) => true,
    }
}

/// Whether the firmware should reset the Fruit Jam's codec and ask it again (owner): only when GPIO1
/// **and** GPIO2 both read pulled down (the Fruit Jam's USB host pull-downs; a Pico's GP1/GP2 float) and the codec
/// was asked and stayed silent, and only once. The step: the ESP32-C6's chip select (GPIO46) high, then GPIO22 (the
/// codec's and the ESP32-C6's shared reset) low 10 ms, high 10 ms, as the Fruit Jam's own start-up
/// (`ResetPin::release`), then the codec asked again. Why: a codec held in reset at power-on doesn't answer, and the
/// board came up unknown. On a Pico GPIO22 is the Audio Pack's MUTE and the GFX Pack's
/// button E, so never there: both pulls down is the Fruit Jam's sign alone.
pub const fn ask_codec_reset(p: &Probes) -> bool {
    matches!((p.usb_dp, p.usb_dm), (Pull::Down, Pull::Down))
        && matches!(p.codec_ack, Some(false))
        && p.codec_after_reset.is_none()
}

/// [`ask_codec_reset`] when the settings set `board`: only with `auto`. An override is used as set (the guard
/// refuses a Fruit Jam only on the Plus 2's signs, and the Fruit Jam's start-up resets the codec itself), so a
/// board the settings call a Pico never has GPIO22 driven by the probes.
pub const fn ask_codec_reset_for(setting: BoardSetting, p: &Probes) -> bool {
    matches!(setting, BoardSetting::Auto) && ask_codec_reset(p)
}

/// Whether the firmware should read the CYW43 when the settings set `board`: only where `ask_cyw43` allows it, and
/// only when the probes will choose the board (`Auto`, or an override that `refusal` turns down).
pub const fn ask_cyw43_for(setting: BoardSetting, p: &Probes) -> bool {
    ask_cyw43(p) && (matches!(setting, BoardSetting::Auto) || refusal(setting, p).is_some())
}

/// Why a `board` override was turned down: the probes clearly say another board, and starting the set board's
/// drivers would drive pins that are something else on this one (a Pico's WL_ON on GPIO23 is the Fruit Jam's
/// codec and ESP32-C6 interrupt; the Fruit Jam's reset, DVI and SD pins are the packs' on a Pico).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RefuseWhy {
    /// A Pico board set, but the codec answered at I2C 0x18: only the Fruit Jam has it.
    CodecAnswered,
    /// The Fruit Jam set, but GPIO45 has the Plus 2's pull-up, GPIO1/2 both float, and no codec answered.
    Plus2Signs,
}

impl RefuseWhy {
    pub const fn text(self) -> &'static str {
        match self {
            RefuseWhy::CodecAnswered => "the codec answered at I2C 0x18, so this is a Fruit Jam",
            RefuseWhy::Plus2Signs => {
                "BOOT pull-up on GPIO45, GPIO1/2 floating and no codec at I2C 0x18, so this is a Pico Plus 2"
            }
        }
    }
}

/// A `board` override that was turned down, and why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refused {
    /// The board the settings named.
    pub wanted: Board,
    pub why: RefuseWhy,
}

/// The override guard (SPEC §15.9 "The override"): `Some` when strong evidence contradicts the set board. A
/// codec ACK means the Fruit Jam, so a Pico board is refused; the Plus 2's pulls (GPIO45 up, GPIO1/2 both floating)
/// with no codec ACK refuse the Fruit Jam. Anything weaker (the codec silent or not asked, the pulls unclear or
/// another board's but not both of the Plus 2's) leaves the override in force: it is there for wrong guesses.
pub const fn refusal(setting: BoardSetting, p: &Probes) -> Option<Refused> {
    let BoardSetting::Fixed(wanted) = setting else {
        return None;
    };
    let codec = matches!(p.codec_ack, Some(true));
    let why = match wanted {
        Board::PicoPlus2 | Board::PicoPlus2W if codec => RefuseWhy::CodecAnswered,
        Board::FruitJam if !codec && p.plus2_pulls() => RefuseWhy::Plus2Signs,
        _ => return None,
    };
    Some(Refused { wanted, why })
}

/// Whether the firmware should power the RM2 and read the CYW43's test register next: only when the pulls clearly
/// say Plus 2 (GPIO45 pulled up **and both** GP1/GP2 floating) and no codec answered. On a plain Plus 2 those pins
/// are the LED and the VBUS divider; on the Fruit Jam WL_ON (GPIO23) is the codec's and the ESP32-C6's shared
/// interrupt line, driven by them, so it must never be driven there: a Fruit Jam whose GPIO45 misreads as pulled up
/// (erratum E9) still shows its hub's D+ pull-up on GPIO1, which keeps this false.
pub const fn ask_cyw43(p: &Probes) -> bool {
    p.plus2_pulls() && !matches!(p.codec_ack, Some(true))
}

/// How sure a result is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    /// The settings in flash said so (`config set board …`, `config save`: the only override the probes take, SPEC
    /// §15.9 "The override").
    Override,
    /// The probes agree.
    Probed,
    /// Some probes missing or disagreeing; a rule picked the safe answer.
    Guessed,
}

impl How {
    pub const fn name(self) -> &'static str {
        match self {
            How::Override => "set in the flash settings (config)",
            How::Probed => "probed",
            How::Guessed => "guessed",
        }
    }
}

/// Why the board is what it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoardWhy {
    Override,
    /// The codec answered and the pulls agree.
    Codec,
    /// The codec answered although the pulls looked like a Plus 2: the codec wins.
    CodecOverPulls,
    /// USB host pulls, the codec not asked.
    UsbPulls,
    /// GPIO45 pull-up, no USB pulls, no CYW43.
    BootPullUp,
    /// GPIO45 pull-up and the CYW43 answered.
    BootPullUpAndCyw43,
    /// The CYW43 answered without the rest agreeing.
    Cyw43Only,
    /// USB pulls but the codec was silent.
    UsbPullsNoCodec,
    /// Both the USB pulls and GPIO45's pull-up.
    Conflict,
    /// GPIO45's pull-up, but GPIO1/2 not both floating (one pulled, unclear or not read), and no codec.
    UsbNotFloating,
    /// Nothing matched.
    NoSign,
}

impl BoardWhy {
    /// What else to try when the board wasn't recognised for this reason (the unknown board's message, after the
    /// general "flash the board's own UF2"); `None`: nothing particular. USB pulls with a silent codec is most
    /// likely a Fruit Jam whose codec was left stuck (PLAN M10.6): the last resort is the `board`
    /// override, which `refusal` allows there (no Plus 2 signs).
    pub const fn advice(self) -> Option<&'static str> {
        match self {
            BoardWhy::UsbPullsNoCodec => Some(
                "This looks like a Fruit Jam whose codec didn't answer (not even after a reset on GPIO22, if the \
                 probes line says so): power it off and on, or flash \
                 out/pico2plus-synth-fruitjam.uf2 (it resets the codec), then this image again. If it keeps \
                 happening, on that UF2: `config set board fruitjam`, `config save` (this image then starts as \
                 the Fruit Jam while the probes show no Plus 2 signs).",
            ),
            _ => None,
        }
    }

    pub const fn text(self) -> &'static str {
        match self {
            BoardWhy::Override => "board in the flash settings",
            BoardWhy::Codec => "codec answered at I2C 0x18, USB host pulls on GPIO1/2",
            BoardWhy::CodecOverPulls => "codec answered at I2C 0x18 (the pull probes disagreed)",
            BoardWhy::UsbPulls => "USB host pulls on GPIO1/2 (codec not asked)",
            BoardWhy::BootPullUp => "BOOT pull-up on GPIO45, no CYW43",
            BoardWhy::BootPullUpAndCyw43 => "BOOT pull-up on GPIO45, CYW43 answered 0xFEEDBEAD",
            BoardWhy::Cyw43Only => "CYW43 answered 0xFEEDBEAD (the pull probes disagreed)",
            BoardWhy::UsbPullsNoCodec => "USB host pulls on GPIO1/2 but no codec at I2C 0x18",
            BoardWhy::Conflict => "USB host pulls and a GPIO45 pull-up: both boards' signs",
            BoardWhy::UsbNotFloating => "GPIO45 pull-up but GPIO1/2 not both floating, no codec",
            BoardWhy::NoSign => "no board's signs",
        }
    }
}

/// Why a pack is there or not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PackWhy {
    Override,
    /// The Fruit Jam takes no packs (any `packs` setting is ignored there).
    FruitJam,
    /// No board: no packs.
    NoBoard,
    /// GP22 pulled up: the Audio Pack's MUTE pull-up.
    MutePullUp,
    /// GP22 low: the Audio Pack's pull-up with button E held, assumed.
    MuteLow,
    /// GP22 floats: no Audio Pack.
    MuteFloats,
    /// GP22 not read or unclear: the Audio Pack assumed.
    MuteUnclear,
    /// GP6–8 all rise slowly.
    RiseSlow,
    /// GP6–8 all rise fast.
    RiseFast,
    /// GP6–8 mostly slow.
    RiseMostlySlow,
    /// GP6–8 mostly fast, split evenly or not measured: no GFX Pack.
    RiseUnclear,
}

impl PackWhy {
    pub const fn text(self) -> &'static str {
        match self {
            PackWhy::Override => "packs in the flash settings",
            PackWhy::FruitJam => "the Fruit Jam takes no packs",
            PackWhy::NoBoard => "no board",
            PackWhy::MutePullUp => "MUTE pull-up on GP22",
            PackWhy::MuteLow => "GP22 low (button E held?)",
            PackWhy::MuteFloats => "GP22 floats",
            PackWhy::MuteUnclear => "GP22 not read or unclear",
            PackWhy::RiseSlow => "GP6-8 rise slowly (10 nF)",
            PackWhy::RiseFast => "GP6-8 rise fast",
            PackWhy::RiseMostlySlow => "GP6-8 mostly slow",
            PackWhy::RiseUnclear => "GP6-8 mostly fast or unclear",
        }
    }
}

/// A result with how and why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Found<T, W> {
    pub value: T,
    pub how: How,
    pub why: W,
}

/// The whole decision.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Detection {
    pub board: Found<Board, BoardWhy>,
    /// The settings' `board`, turned down by the guard (`refusal`): `board` is then the probes' answer.
    pub refused: Option<Refused>,
    pub audio: Found<bool, PackWhy>,
    pub gfx: Found<bool, PackWhy>,
}

impl Detection {
    pub const fn packs(&self) -> Packs {
        Packs {
            audio: self.audio.value,
            gfx: self.gfx.value,
        }
    }
}

impl fmt::Display for Detection {
    /// One line for the banner and `version`: `board pico-plus2-w (probed: …); audio pack (probed: …); …`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.board;
        // An override's why only repeats its how: `board pico-plus2-w (set in the flash settings (config))`.
        let why = |how: How, text: &'static str| if how == How::Override { "" } else { text };
        let sep = |how: How| if how == How::Override { "" } else { ": " };
        write!(
            f,
            "board {} ({}{}{})",
            b.value.name(),
            b.how.name(),
            sep(b.how),
            why(b.how, b.why.text())
        )?;
        for (name, p) in [("audio", &self.audio), ("gfx", &self.gfx)] {
            let no = if p.value { "" } else { "no " };
            write!(
                f,
                "; {no}{name} pack ({}{}{})",
                p.how.name(),
                sep(p.how),
                why(p.how, p.why.text())
            )?;
        }
        if let Some(r) = self.refused {
            write!(f, "\r\n")?;
            write_refusal(f, r, b.value)?;
        }
        Ok(())
    }
}

/// The warning for a refused override (`Detection`'s second line; the firmware's `config show` prints it too).
pub fn write_refusal(out: &mut impl fmt::Write, r: Refused, used: Board) -> fmt::Result {
    write!(
        out,
        "WARNING: the settings in flash say board {}, refused: {}; running as {} (`config set board auto`, \
         `config save` to stop this warning)",
        r.wanted.name(),
        r.why.text(),
        used.name()
    )
}

/// The board from the probes alone (rules in SPEC §15.9).
pub fn detect_board(p: &Probes) -> Found<Board, BoardWhy> {
    let found = |value, how, why| Found { value, how, why };
    let usb = p.usb_pulled();
    let boot = p.boot_pulled_up();
    if p.codec_ack == Some(true) {
        return if boot || !usb {
            found(Board::FruitJam, How::Guessed, BoardWhy::CodecOverPulls)
        } else {
            found(Board::FruitJam, How::Probed, BoardWhy::Codec)
        };
    }
    if p.cyw43_answered() {
        return if p.plus2_pulls() {
            found(Board::PicoPlus2W, How::Probed, BoardWhy::BootPullUpAndCyw43)
        } else {
            found(Board::PicoPlus2W, How::Guessed, BoardWhy::Cyw43Only)
        };
    }
    match (usb, boot) {
        (true, true) => found(Board::Unknown, How::Guessed, BoardWhy::Conflict),
        (false, true) if p.usb_floating() => found(Board::PicoPlus2, How::Probed, BoardWhy::BootPullUp),
        (false, true) => found(Board::Unknown, How::Guessed, BoardWhy::UsbNotFloating),
        (true, false) if p.codec_ack.is_none() => found(Board::FruitJam, How::Guessed, BoardWhy::UsbPulls),
        (true, false) => found(Board::Unknown, How::Guessed, BoardWhy::UsbPullsNoCodec),
        (false, false) => found(Board::Unknown, How::Guessed, BoardWhy::NoSign),
    }
}

/// The Audio Pack on a Pico board, from GP22.
fn detect_audio(p: &Probes) -> Found<bool, PackWhy> {
    let (value, how, why) = match p.gp22 {
        Pull::Up => (true, How::Probed, PackWhy::MutePullUp),
        Pull::Down => (true, How::Guessed, PackWhy::MuteLow),
        Pull::Floating => (false, How::Probed, PackWhy::MuteFloats),
        Pull::NotRead | Pull::Contradictory => (true, How::Guessed, PackWhy::MuteUnclear),
    };
    Found { value, how, why }
}

/// The GFX Pack on a Pico board, from GP6–8's rise times (a vote of the three).
fn detect_gfx(p: &Probes) -> Found<bool, PackWhy> {
    let (mut slow, mut fast) = (0_u8, 0_u8);
    for r in p.gfx_rise {
        match r.slow() {
            Some(true) => slow += 1,
            Some(false) => fast += 1,
            None => {}
        }
    }
    let (value, how, why) = if slow == 3 {
        (true, How::Probed, PackWhy::RiseSlow)
    } else if fast == 3 {
        (false, How::Probed, PackWhy::RiseFast)
    } else if slow > fast {
        (true, How::Guessed, PackWhy::RiseMostlySlow)
    } else {
        (false, How::Guessed, PackWhy::RiseUnclear)
    };
    Found { value, how, why }
}

/// The board: the override if set and not refused (`refusal`), else the probes. The firmware calls this before the
/// pack probes, which it runs only on a Pico board (`Board::is_pico`).
pub fn decide_board(setting: BoardSetting, p: &Probes) -> Found<Board, BoardWhy> {
    if refusal(setting, p).is_some() {
        return detect_board(p);
    }
    match setting {
        BoardSetting::Fixed(b) => Found {
            value: b,
            how: How::Override,
            why: BoardWhy::Override,
        },
        BoardSetting::Auto => detect_board(p),
    }
}

/// The final decision: the overrides win over the probes unless the guard refuses `board`; packs only on a Pico
/// board.
pub fn decide(setting: BoardSetting, packs: PacksSetting, p: &Probes) -> Detection {
    let refused = refusal(setting, p);
    let board = decide_board(setting, p);
    let none = |why| Found {
        value: false,
        how: How::Probed,
        why,
    };
    let (audio, gfx) = match (board.value, packs) {
        (Board::FruitJam, _) => (none(PackWhy::FruitJam), none(PackWhy::FruitJam)),
        (Board::Unknown, _) => (none(PackWhy::NoBoard), none(PackWhy::NoBoard)),
        (_, PacksSetting::Fixed(k)) => {
            let set = |value| Found {
                value,
                how: How::Override,
                why: PackWhy::Override,
            };
            (set(k.audio), set(k.gfx))
        }
        (_, PacksSetting::Auto) => (detect_audio(p), detect_gfx(p)),
    };
    Detection {
        board,
        refused,
        audio,
        gfx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;

    /// The readings each board gives with these packs, as SPEC §15.9 expects them (the probes the firmware takes
    /// on that board only).
    fn readings(board: Board, packs: Packs) -> Probes {
        let mut p = Probes::NONE;
        match board {
            Board::FruitJam => {
                p.gpio45 = Pull::Floating;
                p.usb_dp = Pull::Down;
                p.usb_dm = Pull::Down;
                p.codec_ack = Some(true);
            }
            Board::PicoPlus2 | Board::PicoPlus2W => {
                p.gpio45 = Pull::Up;
                p.usb_dp = Pull::Floating;
                p.usb_dm = Pull::Floating;
                p.cyw43_test = Some(if board == Board::PicoPlus2W {
                    CYW43_TEST
                } else {
                    0xFFFF_FFFF
                });
                p.gp22 = if packs.audio { Pull::Up } else { Pull::Floating };
                let rise = if packs.gfx { Rise::Us(480) } else { Rise::Us(2) };
                p.gfx_rise = [rise; 3];
            }
            Board::Unknown => {
                p.gpio45 = Pull::Floating;
                p.usb_dp = Pull::Floating;
                p.usb_dm = Pull::Floating;
                p.codec_ack = Some(false);
            }
        }
        p
    }

    const ALL_PACKS: [Packs; 4] = [
        Packs::NONE,
        Packs {
            audio: true,
            gfx: false,
        },
        Packs {
            audio: false,
            gfx: true,
        },
        Packs { audio: true, gfx: true },
    ];

    fn auto(p: &Probes) -> Detection {
        decide(BoardSetting::Auto, PacksSetting::Auto, p)
    }

    // REQ: BRD-1
    #[test]
    fn every_board_and_pack_combination_is_found_by_its_probes() {
        for board in [Board::PicoPlus2, Board::PicoPlus2W] {
            for packs in ALL_PACKS {
                let d = auto(&readings(board, packs));
                assert_eq!((d.board.value, d.packs()), (board, packs), "{board:?} {packs:?}");
                assert_eq!(
                    (d.board.how, d.audio.how, d.gfx.how),
                    (How::Probed, How::Probed, How::Probed),
                    "{board:?} {packs:?}: {d}"
                );
            }
        }
        let d = auto(&readings(Board::FruitJam, Packs::NONE));
        assert_eq!(
            (d.board.value, d.board.how, d.board.why),
            (Board::FruitJam, How::Probed, BoardWhy::Codec)
        );
        assert_eq!(
            (d.packs(), d.audio.why, d.gfx.why),
            (Packs::NONE, PackWhy::FruitJam, PackWhy::FruitJam)
        );
        let d = auto(&readings(Board::Unknown, Packs::NONE));
        assert_eq!(
            (d.board.value, d.board.why, d.packs()),
            (Board::Unknown, BoardWhy::NoSign, Packs::NONE)
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_firmware_asks_the_codec_and_the_cyw43_only_where_it_is_safe() {
        let mut p = readings(Board::FruitJam, Packs::NONE);
        p.codec_ack = None;
        assert!(
            ask_codec(&p) && !ask_cyw43(&p),
            "Fruit Jam pulls: the codec, never the RM2 pins"
        );
        let mut p = readings(Board::PicoPlus2W, Packs::NONE);
        p.cyw43_test = None;
        assert!(!ask_codec(&p) && ask_cyw43(&p), "Plus 2 pulls: the RM2, not the codec");
        assert!(
            ask_codec(&Probes::NONE) && !ask_cyw43(&Probes::NONE),
            "nothing known: codec only"
        );
        p.usb_dp = Pull::Down;
        p.usb_dm = Pull::Up;
        assert!(ask_codec(&p) && !ask_cyw43(&p), "conflict: codec only");
        // A Fruit Jam whose GPIO45 happens to read pulled up: asked, and the codec decides.
        let mut p = readings(Board::FruitJam, Packs::NONE);
        p.gpio45 = Pull::Up;
        assert!(ask_codec(&p) && !ask_cyw43(&p));
    }

    // REQ: BRD-1
    #[test]
    fn the_rm2_is_powered_and_a_pico_chosen_only_when_both_usb_lines_float() {
        let pulls = [Pull::NotRead, Pull::Up, Pull::Down, Pull::Floating, Pull::Contradictory];
        for g45 in pulls {
            for dp in pulls {
                for dm in pulls {
                    for codec in [None, Some(false), Some(true)] {
                        let mut p = Probes::NONE;
                        (p.gpio45, p.usb_dp, p.usb_dm, p.codec_ack) = (g45, dp, dm, codec);
                        let plus2 = g45 == Pull::Up && dp == Pull::Floating && dm == Pull::Floating;
                        assert_eq!(ask_codec(&p), !plus2, "{p:?}");
                        assert_eq!(ask_cyw43(&p), plus2 && codec != Some(true), "{p:?}");
                        // Without a CYW43 answer, a Pico board only from both of the Plus 2's signs.
                        let pico = detect_board(&p).value.is_pico();
                        assert_eq!(pico, plus2 && codec != Some(true), "{p:?}");
                    }
                }
            }
        }
        // The Fruit Jam as it may really read (its USB host's pull-downs are the RP2350's own, so only the hub's D+
        // pull-up shows), with GPIO45 misread as pulled up (E9): the codec is asked, never the RM2 on GPIO23.
        let mut p = Probes::NONE;
        (p.gpio45, p.usb_dp, p.usb_dm) = (Pull::Up, Pull::Up, Pull::Floating);
        assert!(ask_codec(&p) && !ask_cyw43(&p));
        p.codec_ack = Some(true);
        assert_eq!(detect_board(&p).value, Board::FruitJam);
        p.codec_ack = Some(false);
        let b = detect_board(&p);
        assert_eq!((b.value, b.why), (Board::Unknown, BoardWhy::UsbNotFloating));
    }

    // REQ: BRD-1
    #[test]
    fn the_codec_answering_wins_as_the_fruit_jam() {
        // Every pull reading, every CYW43 reading, every pack reading: an ACK at 0x18 is the Fruit Jam, without packs.
        let pulls = [Pull::NotRead, Pull::Up, Pull::Down, Pull::Floating, Pull::Contradictory];
        for g45 in pulls {
            for dp in pulls {
                for dm in pulls {
                    for cyw in [None, Some(CYW43_TEST), Some(0)] {
                        let mut p = readings(Board::PicoPlus2W, Packs { audio: true, gfx: true });
                        (p.gpio45, p.usb_dp, p.usb_dm, p.cyw43_test, p.codec_ack) = (g45, dp, dm, cyw, Some(true));
                        let d = auto(&p);
                        assert_eq!(d.board.value, Board::FruitJam, "{p:?}");
                        assert_eq!(d.packs(), Packs::NONE, "{p:?}");
                        let agree = g45 != Pull::Up && dp.pulled() && dm.pulled();
                        let want = if agree { How::Probed } else { How::Guessed };
                        assert_eq!(d.board.how, want, "{p:?}");
                    }
                }
            }
        }
    }

    // REQ: BRD-1
    #[test]
    fn conflicting_or_missing_board_signs_fall_back_to_unknown() {
        // USB pulls and a GPIO45 pull-up, no codec: both boards' signs.
        let mut p = readings(Board::FruitJam, Packs::NONE);
        (p.gpio45, p.codec_ack) = (Pull::Up, Some(false));
        let d = auto(&p);
        assert_eq!((d.board.value, d.board.why), (Board::Unknown, BoardWhy::Conflict));
        assert_eq!(d.packs(), Packs::NONE, "no board, no pack drivers");
        // USB pulls and a silent codec: a Fruit Jam with a dead codec, or something else.
        p.gpio45 = Pull::Floating;
        assert_eq!(detect_board(&p).why, BoardWhy::UsbPullsNoCodec);
        assert_eq!(detect_board(&p).value, Board::Unknown);
        // Its message suggests the Fruit Jam's own UF2 and, as a last resort, the override, which the guard
        // takes there (a Fruit Jam whose codec was left stuck). No other reason suggests it.
        let advice = BoardWhy::UsbPullsNoCodec.advice().unwrap_or("");
        assert!(
            advice.contains("pico2plus-synth-fruitjam.uf2") && advice.contains("`config set board fruitjam`"),
            "{advice}"
        );
        assert_eq!(refusal(BoardSetting::Fixed(Board::FruitJam), &p), None);
        assert_eq!(
            decide_board(BoardSetting::Fixed(Board::FruitJam), &p).value,
            Board::FruitJam
        );
        assert_eq!(BoardWhy::Conflict.advice(), None);
        assert_eq!(BoardWhy::NoSign.advice(), None);
        // USB pulls, codec not asked: the Fruit Jam, guessed.
        p.codec_ack = None;
        assert_eq!(
            (detect_board(&p).value, detect_board(&p).how),
            (Board::FruitJam, How::Guessed)
        );
        // Only one USB line pulled is not the Fruit Jam's sign.
        p.usb_dm = Pull::Floating;
        assert_eq!(detect_board(&p).value, Board::Unknown);
        // Nothing read at all, or only nonsense.
        assert_eq!(detect_board(&Probes::NONE).value, Board::Unknown);
        let mut p = Probes::NONE;
        (p.gpio45, p.usb_dp, p.usb_dm) = (Pull::Contradictory, Pull::Contradictory, Pull::Contradictory);
        assert_eq!(detect_board(&p).value, Board::Unknown);
        // GPIO45 pulled down (button held, or something else) is not the Plus 2's pull-up.
        let mut p = readings(Board::PicoPlus2, Packs::NONE);
        p.gpio45 = Pull::Down;
        assert_eq!(detect_board(&p).value, Board::Unknown);
    }

    // REQ: BRD-1
    #[test]
    fn only_the_cyw43_test_value_makes_a_plus_2_w() {
        let mut p = readings(Board::PicoPlus2, Packs::NONE);
        for v in [
            0,
            1,
            0xFFFF_FFFF,
            0xFEED_BEAC,
            0xADBE_EDFE,
            0xFEED_0000,
            CYW43_TEST ^ 0x8000_0000,
        ] {
            p.cyw43_test = Some(v);
            assert_eq!(detect_board(&p).value, Board::PicoPlus2, "{v:#x}");
        }
        p.cyw43_test = None;
        assert_eq!(detect_board(&p).value, Board::PicoPlus2, "not read");
        for v in [CYW43_TEST, CYW43_TEST_SWAPPED] {
            p.cyw43_test = Some(v);
            let b = detect_board(&p);
            assert_eq!(
                (b.value, b.how, b.why),
                (Board::PicoPlus2W, How::Probed, BoardWhy::BootPullUpAndCyw43)
            );
        }
        // The chip answering beats missing pulls (guessed), but not the codec.
        let mut q = Probes::NONE;
        q.cyw43_test = Some(CYW43_TEST);
        assert_eq!(
            (detect_board(&q).value, detect_board(&q).how),
            (Board::PicoPlus2W, How::Guessed)
        );
        q.codec_ack = Some(true);
        assert_eq!(detect_board(&q).value, Board::FruitJam);
    }

    // REQ: BRD-1
    #[test]
    fn the_audio_pack_is_assumed_unless_gp22_floats() {
        let mut p = readings(Board::PicoPlus2, Packs::NONE);
        for (gp22, audio, how) in [
            (Pull::Up, true, How::Probed),
            (Pull::Floating, false, How::Probed),
            (Pull::Down, true, How::Guessed),
            (Pull::NotRead, true, How::Guessed),
            (Pull::Contradictory, true, How::Guessed),
        ] {
            p.gp22 = gp22;
            let a = auto(&p).audio;
            assert_eq!((a.value, a.how), (audio, how), "{gp22:?}");
        }
    }

    // REQ: BRD-1
    #[test]
    fn the_gfx_pack_is_a_vote_of_three_rise_times() {
        let mut p = readings(
            Board::PicoPlus2W,
            Packs {
                audio: true,
                gfx: false,
            },
        );
        let (s, f, t, n) = (
            Rise::Us(GFX_SLOW_US),
            Rise::Us(GFX_SLOW_US - 1),
            Rise::Timeout,
            Rise::NotMeasured,
        );
        for (rise, gfx, how) in [
            ([s, s, s], true, How::Probed),
            ([t, t, t], true, How::Probed),
            ([Rise::Us(u32::MAX), s, t], true, How::Probed),
            ([f, f, f], false, How::Probed),
            ([Rise::Us(0); 3], false, How::Probed),
            ([s, s, f], true, How::Guessed),
            ([s, n, n], true, How::Guessed),
            ([s, f, f], false, How::Guessed),
            ([s, f, n], false, How::Guessed),
            ([n, n, n], false, How::Guessed),
        ] {
            p.gfx_rise = rise;
            let g = auto(&p).gfx;
            assert_eq!((g.value, g.how), (gfx, how), "{rise:?}");
            assert!(auto(&p).audio.value, "the audio verdict doesn't depend on GP6-8");
        }
    }

    // REQ: BRD-1, CFG-1
    #[test]
    fn the_settings_override_the_probes() {
        let jam = readings(Board::FruitJam, Packs::NONE);
        let w = readings(Board::PicoPlus2W, Packs { audio: true, gfx: true });
        // `board` wins over every reading that doesn't contradict it (the guard refuses the rest,
        // `the_override_guard_*` below).
        for b in Board::KNOWN {
            for p in [jam, w, Probes::NONE] {
                let d = decide(BoardSetting::Fixed(b), PacksSetting::Auto, &p);
                let contradicted = (b.is_pico() && p == jam) || (b == Board::FruitJam && p == w);
                if contradicted {
                    assert!(d.refused.is_some() && d.board.value != b, "{b:?} {p:?}");
                } else {
                    assert_eq!(
                        (d.board.value, d.board.how, d.board.why, d.refused),
                        (b, How::Override, BoardWhy::Override, None)
                    );
                }
            }
        }
        // `packs` wins on a Pico board, every combination, the board probed or set.
        for packs in ALL_PACKS {
            for board in [BoardSetting::Auto, BoardSetting::Fixed(Board::PicoPlus2)] {
                let d = decide(board, PacksSetting::Fixed(packs), &w);
                assert_eq!(d.packs(), packs);
                assert_eq!((d.audio.how, d.gfx.how), (How::Override, How::Override));
            }
        }
        // A Pico board set by hand still probes its packs when `packs` is auto.
        let mut bare = w;
        (bare.gp22, bare.gfx_rise) = (Pull::Floating, [Rise::Us(1); 3]);
        let d = decide(BoardSetting::Fixed(Board::PicoPlus2), PacksSetting::Auto, &bare);
        assert_eq!((d.packs(), d.audio.how), (Packs::NONE, How::Probed));
        // The Fruit Jam takes no packs, whatever `packs` says; an unknown board neither.
        let all = PacksSetting::Fixed(Packs { audio: true, gfx: true });
        // (On the Fruit Jam's readings: on the Pico's the guard now refuses the Fruit Jam.)
        let d = decide(BoardSetting::Fixed(Board::FruitJam), all, &jam);
        assert_eq!((d.packs(), d.gfx.why), (Packs::NONE, PackWhy::FruitJam));
        let d = decide(BoardSetting::Auto, all, &Probes::NONE);
        assert_eq!(
            (d.board.value, d.packs(), d.audio.why),
            (Board::Unknown, Packs::NONE, PackWhy::NoBoard)
        );
    }

    // REQ: BRD-1, CFG-1
    #[test]
    fn the_override_guard_refuses_a_pico_when_the_codec_answers() {
        // Every pull reading: a Pico board set in the settings, the codec answering at 0x18, is the Fruit Jam (its
        // drivers, none of the Pico's pins: GPIO23 is never driven as WL_ON), with a warning.
        let pulls = [Pull::NotRead, Pull::Up, Pull::Down, Pull::Floating, Pull::Contradictory];
        for wanted in [Board::PicoPlus2, Board::PicoPlus2W] {
            for g45 in pulls {
                for dp in pulls {
                    for dm in pulls {
                        let mut p = Probes::NONE;
                        (p.gpio45, p.usb_dp, p.usb_dm, p.codec_ack) = (g45, dp, dm, Some(true));
                        let set = BoardSetting::Fixed(wanted);
                        assert!(ask_codec_for(set, &p) && !ask_cyw43_for(set, &p), "{p:?}");
                        let d = decide(set, PacksSetting::Fixed(Packs { audio: true, gfx: true }), &p);
                        assert_eq!(d.board.value, Board::FruitJam, "{wanted:?} {p:?}");
                        assert_ne!(d.board.how, How::Override, "{p:?}");
                        assert_eq!(
                            d.refused,
                            Some(Refused {
                                wanted,
                                why: RefuseWhy::CodecAnswered
                            })
                        );
                        assert_eq!(d.packs(), Packs::NONE, "the Fruit Jam takes no packs");
                    }
                }
            }
        }
        let d = decide(
            BoardSetting::Fixed(Board::PicoPlus2),
            PacksSetting::Auto,
            &readings(Board::FruitJam, Packs::NONE),
        );
        assert_eq!(
            format!("{d}"),
            "board fruitjam (probed: codec answered at I2C 0x18, USB host pulls on GPIO1/2); \
             no audio pack (probed: the Fruit Jam takes no packs); no gfx pack (probed: the Fruit Jam takes no packs)\r\n\
             WARNING: the settings in flash say board pico-plus2, refused: the codec answered at I2C 0x18, so this is \
             a Fruit Jam; running as fruitjam (`config set board auto`, `config save` to stop this warning)"
        );
    }

    // REQ: BRD-1, CFG-1
    #[test]
    fn the_override_guard_refuses_the_fruit_jam_on_the_plus_2_signs() {
        for (cyw, board) in [(Some(CYW43_TEST), Board::PicoPlus2W), (Some(0), Board::PicoPlus2)] {
            for codec in [None, Some(false)] {
                let mut p = readings(
                    Board::PicoPlus2,
                    Packs {
                        audio: true,
                        gfx: false,
                    },
                );
                p.codec_ack = codec;
                let set = BoardSetting::Fixed(Board::FruitJam);
                assert!(ask_codec_for(set, &p), "asked, to confirm the Fruit Jam");
                assert!(ask_cyw43_for(set, &p), "refused: the probes decide, the RM2 read too");
                p.cyw43_test = cyw;
                let d = decide(set, PacksSetting::Auto, &p);
                assert_eq!((d.board.value, d.board.how), (board, How::Probed), "{p:?}");
                assert_eq!(d.refused.map(|r| r.why), Some(RefuseWhy::Plus2Signs));
                assert_eq!(
                    d.packs(),
                    Packs {
                        audio: true,
                        gfx: false
                    },
                    "the packs probed"
                );
            }
        }
    }

    // REQ: BRD-1, CFG-1
    #[test]
    fn the_override_guard_honours_an_override_that_agrees_or_is_unconfirmed() {
        let pulls = [Pull::NotRead, Pull::Up, Pull::Down, Pull::Floating, Pull::Contradictory];
        for wanted in Board::KNOWN {
            for g45 in pulls {
                for dp in pulls {
                    for dm in pulls {
                        for codec in [None, Some(false), Some(true)] {
                            let mut p = Probes::NONE;
                            (p.gpio45, p.usb_dp, p.usb_dm, p.codec_ack) = (g45, dp, dm, codec);
                            let plus2 = g45 == Pull::Up && dp == Pull::Floating && dm == Pull::Floating;
                            let strong = if wanted.is_pico() {
                                codec == Some(true)
                            } else {
                                plus2 && codec != Some(true)
                            };
                            if strong {
                                continue;
                            }
                            let set = BoardSetting::Fixed(wanted);
                            let d = decide(set, PacksSetting::Auto, &p);
                            assert_eq!(
                                (d.board.value, d.board.how, d.refused),
                                (wanted, How::Override, None),
                                "{wanted:?} {p:?}"
                            );
                            assert!(!ask_cyw43_for(set, &p), "honoured: no RM2 read {p:?}");
                            assert!(!format!("{d}").contains("WARNING"));
                        }
                    }
                }
            }
        }
        // Agreeing: the Fruit Jam set and the codec answering even though the pulls look like a Plus 2; a Pico set
        // on a Pico's readings.
        let mut p = readings(Board::PicoPlus2, Packs::NONE);
        p.codec_ack = Some(true);
        assert_eq!(
            decide_board(BoardSetting::Fixed(Board::FruitJam), &p).how,
            How::Override
        );
        let p = readings(Board::PicoPlus2W, Packs::NONE);
        assert_eq!(
            decide_board(BoardSetting::Fixed(Board::PicoPlus2), &p).value,
            Board::PicoPlus2
        );
        // `auto` is never refused.
        assert_eq!(
            refusal(BoardSetting::Auto, &readings(Board::FruitJam, Packs::NONE)),
            None
        );
    }

    // REQ: BRD-1
    #[test]
    fn pull_reads_and_names_round_trip() {
        assert_eq!(Pull::from_reads(true, true), Pull::Up);
        assert_eq!(Pull::from_reads(false, false), Pull::Down);
        assert_eq!(Pull::from_reads(false, true), Pull::Floating);
        assert_eq!(Pull::from_reads(true, false), Pull::Contradictory);
        for b in Board::KNOWN {
            assert_eq!(Board::parse(b.name()), Some(b));
            assert_eq!(BoardSetting::parse(b.name()), Some(BoardSetting::Fixed(b)));
        }
        assert_eq!(Board::parse(" Pico-Plus2-W "), Some(Board::PicoPlus2W));
        assert_eq!(BoardSetting::parse("AUTO"), Some(BoardSetting::Auto));
        for bad in ["unknown", "", "pico", "fruit jam", "pico-plus2-ww"] {
            assert_eq!(BoardSetting::parse(bad), None, "{bad}");
        }
        let mut k = Packs::NONE;
        assert!(
            k.add("GFX")
                && !k.add("speaker")
                && k == Packs {
                    audio: false,
                    gfx: true
                }
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_console_line_says_what_and_how() {
        let d = auto(&readings(
            Board::PicoPlus2W,
            Packs {
                audio: true,
                gfx: false,
            },
        ));
        assert_eq!(
            format!("{d}"),
            "board pico-plus2-w (probed: BOOT pull-up on GPIO45, CYW43 answered 0xFEEDBEAD); \
             audio pack (probed: MUTE pull-up on GP22); no gfx pack (probed: GP6-8 rise fast)"
        );
        let d = decide(BoardSetting::Fixed(Board::FruitJam), PacksSetting::Auto, &Probes::NONE);
        assert_eq!(
            format!("{d}"),
            "board fruitjam (set in the flash settings (config)); \
             no audio pack (probed: the Fruit Jam takes no packs); no gfx pack (probed: the Fruit Jam takes no packs)"
        );
        // A Pico board and its packs from the flash settings: neither says /synth.json.
        let set = PacksSetting::Fixed(Packs { audio: true, gfx: true });
        let d = decide(BoardSetting::Fixed(Board::PicoPlus2W), set, &Probes::NONE);
        assert_eq!(
            format!("{d}"),
            "board pico-plus2-w (set in the flash settings (config)); \
             audio pack (set in the flash settings (config)); gfx pack (set in the flash settings (config))"
        );
    }

    // REQ: BRD-1
    #[test]
    fn the_raw_readings_line_shows_every_probe() {
        let mut p = readings(Board::PicoPlus2W, Packs { audio: true, gfx: true });
        p.cyw43_reads = 1;
        p.gfx_rise = [Rise::Us(480), Rise::Timeout, Rise::Us(2)];
        assert_eq!(
            format!("{p}"),
            "probes: GPIO45 up, GPIO1 floating, GPIO2 floating; codec not asked; CYW43 0xFEEDBEAD (1 read); \
             GP22 up; GP6-8 480 us, timeout, 2 us"
        );
        // A plain Plus 2: the last of the bounded reads; the Fruit Jam: the codec, nothing of the Pico's read.
        let mut p = readings(Board::PicoPlus2, Packs::NONE);
        p.cyw43_reads = CYW43_TEST_READS;
        assert!(
            format!("{p}").contains("; CYW43 0xFFFFFFFF (50 reads); GP22 floating"),
            "{p}"
        );
        let mut p = readings(Board::FruitJam, Packs::NONE);
        p.usb_dm = Pull::Contradictory;
        assert_eq!(
            format!("{p}"),
            "probes: GPIO45 floating, GPIO1 down, GPIO2 contradictory; codec answered at 0x18; CYW43 not read; \
             GP22 not read; GP6-8 not measured, not measured, not measured"
        );
        assert_eq!(
            format!(
                "{}",
                Probes {
                    codec_ack: Some(false),
                    ..Probes::NONE
                }
            )
            .split("; ")
            .nth(1),
            Some("codec silent")
        );
        // The I2C bus recovery before the codec read: shown only when it had to free the bus, and
        // the second read only when the first wasn't acknowledged.
        let codec = |ack, freed, reads| {
            let p = Probes {
                codec_ack: ack,
                i2c_freed: freed,
                codec_reads: reads,
                ..Probes::NONE
            };
            format!("{p}").split("; ").nth(1).unwrap_or("").to_owned()
        };
        assert_eq!(codec(Some(true), 0, 1), "codec answered at 0x18");
        assert_eq!(
            codec(Some(true), 3, 1),
            "codec answered at 0x18 (SDA was held low: freed after 3 clocks)"
        );
        assert_eq!(
            codec(Some(false), I2C_STUCK, 2),
            "codec silent (SDA held low, not freed by 9 clocks) (2 reads)"
        );
        assert_eq!(codec(Some(true), 0, 2), "codec answered at 0x18 (2 reads)");
        assert_eq!(codec(None, 0, 0), "codec not asked");
    }

    // REQ: BRD-1
    #[test]
    fn a_silent_codec_is_reset_only_when_both_usb_lines_are_pulled_down() {
        // GPIO22 (the Fruit Jam's codec/ESP32-C6 reset) is driven only on the Fruit Jam's own sign,
        // GPIO1 and GPIO2 both pulled down, and only after the codec was asked and stayed silent; never on a Pico
        // (GP1/GP2 floating), whatever GPIO45 reads.
        let pulls = [Pull::NotRead, Pull::Up, Pull::Down, Pull::Floating, Pull::Contradictory];
        for g45 in pulls {
            for dp in pulls {
                for dm in pulls {
                    for codec in [None, Some(false), Some(true)] {
                        let mut p = Probes::NONE;
                        (p.gpio45, p.usb_dp, p.usb_dm, p.codec_ack) = (g45, dp, dm, codec);
                        let want = dp == Pull::Down && dm == Pull::Down && codec == Some(false);
                        assert_eq!(ask_codec_reset(&p), want, "{p:?}");
                        assert_eq!(ask_codec_reset_for(BoardSetting::Auto, &p), want, "{p:?}");
                        for b in Board::KNOWN {
                            assert!(!ask_codec_reset_for(BoardSetting::Fixed(b), &p), "{b:?} {p:?}");
                        }
                        // Only once.
                        p.codec_after_reset = Some(false);
                        assert!(!ask_codec_reset(&p), "{p:?}");
                    }
                }
            }
        }
        // Every Pico's readings: never.
        for board in [Board::PicoPlus2, Board::PicoPlus2W] {
            let mut p = readings(board, Packs { audio: true, gfx: true });
            p.codec_ack = Some(false);
            assert!(!ask_codec_reset(&p), "{p:?}");
        }
    }

    // REQ: BRD-1
    #[test]
    fn a_codec_that_answers_after_the_reset_is_the_fruit_jam_probed() {
        // A Fruit Jam as seen on the board: GPIO45 floating, GPIO1/2 down, the codec silent twice; after the reset it answers.
        let mut p = readings(Board::FruitJam, Packs::NONE);
        (p.codec_ack, p.codec_reads) = (Some(false), 2);
        assert!(ask_codec_reset(&p));
        let d = auto(&p);
        assert_eq!(
            (d.board.value, d.board.why),
            (Board::Unknown, BoardWhy::UsbPullsNoCodec)
        );
        (p.codec_after_reset, p.codec_ack) = (Some(true), Some(true));
        assert!(!ask_codec_reset(&p));
        let d = auto(&p);
        assert_eq!(
            (d.board.value, d.board.how, d.board.why),
            (Board::FruitJam, How::Probed, BoardWhy::Codec)
        );
        assert_eq!(d.packs(), Packs::NONE);
        // Still silent after it: today's unknown board and its advice.
        (p.codec_after_reset, p.codec_ack) = (Some(false), Some(false));
        let d = auto(&p);
        assert_eq!(
            (d.board.value, d.board.why),
            (Board::Unknown, BoardWhy::UsbPullsNoCodec)
        );
        assert!(BoardWhy::UsbPullsNoCodec.advice().is_some());
    }

    // REQ: BRD-1
    #[test]
    fn the_raw_readings_line_says_when_the_codec_answered_after_a_reset() {
        let mut p = readings(Board::FruitJam, Packs::NONE);
        (p.codec_ack, p.codec_reads, p.codec_after_reset) = (Some(true), 2, Some(true));
        assert_eq!(
            format!("{p}"),
            "probes: GPIO45 floating, GPIO1 down, GPIO2 down; codec silent (2 reads), answered after a reset \
             (GPIO22); CYW43 not read; GP22 not read; GP6-8 not measured, not measured, not measured"
        );
        (p.codec_ack, p.codec_after_reset) = (Some(false), Some(false));
        assert!(
            format!("{p}").contains("; codec silent (2 reads), also after a reset (GPIO22); CYW43"),
            "{p}"
        );
        // No reset step: the line as before.
        (p.codec_ack, p.codec_after_reset) = (Some(false), None);
        assert!(format!("{p}").contains("; codec silent (2 reads); CYW43"), "{p}");
    }
}

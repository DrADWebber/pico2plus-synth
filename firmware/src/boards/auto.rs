// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The one image for every board (PLAN M10.6, DECISIONS D-28, SPEC §15.9): the `auto` feature compiles the Fruit Jam
//! and the Pico Plus 2 (W) modules in, [`Board::detect`] runs the probes (`probe.rs`) and builds the board found.
//! This module is `board` for the app in that build: the same names as a board module (`board::Audio`, `board::Led`,
//! the parts' `start`s), where a part only one board has is an `Option` or an enum chosen once at start-up. Static
//! dispatch: core 1's audio type is the same `I2sOut<PIO0, 0>` on both boards (one monomorphised path, no `dyn`);
//! core 0's LED, display and buttons are enums matched per call (Morse steps, screen refreshes: none per sample);
//! the network chip gets a Wi-Fi task of its own board's (`main`). Each board's own statics share one SRAM region
//! (`board_ram`): the board's `Board::new` claims it.
//!
//! The override (`board`, `packs`) comes from the settings in flash (PLAN M10.3, `config set board …` + `config
//! save`), read before the probes ([`Board::detect`] takes it), and refused when the probes clearly contradict it
//! (`synth_core::board::refusal`: a codec ACK refuses a Pico board, the Plus 2's pulls without a codec refuse the
//! Fruit Jam), so a wrong setting can't start one board's drivers on another; the banner, `version` and `config
//! show` then print a warning ([`write_refusal`]). The card's `/synth.json` can't be read before a board
//! is chosen (the card is the Fruit Jam's alone, and reading it on the wrong board would drive another board's
//! pins), so its `board`/`packs` decide nothing: the Fruit Jam's SD task compares them with what was found and says
//! so on the console ([`check_settings`]).

use core::cell::Cell;
use core::sync::atomic::{AtomicU8, Ordering};

use embassy_rp::Peri;
use embassy_rp::gpio::Output;
use embassy_rp::peripherals::CORE1;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use pico2plus_synth_firmware::board_ram::{FruitJamRam, NoBoardRam, PicoRam};
use pico2plus_synth_firmware::drivers::cyw43_net::{self, Cyw43Led};
use pico2plus_synth_firmware::drivers::dvi::Dvi;
use pico2plus_synth_firmware::drivers::gpio_led::ActiveHighLed;
use pico2plus_synth_firmware::drivers::st7567::St7567;
use pico2plus_synth_firmware::hal;
use smart_leds::RGB8;
use synth_core::board::{Board as Found, BoardSetting, Detection, PacksSetting, Probes};
use synth_core::config::Settings;
use synth_core::config_cmd::Loaded;
use synth_core::ui::morse::Lamp;
use synth_core::ui::text::TextScreen;

use super::{fruitjam as fj, pico_plus2 as pico, probe};

pub use fj::{
    Audio, Buttons, Codec, JACK_IRQ_NAME, JackIrq, Keyboard, PIXELS, SdChipSelect, SdSpi, UsbDriver, UsbHostBus,
};
pub use fj::{CodecParts, JackPin, SdParts, UsbHostParts};

/// What the probes found (for the banner and `version`).
static DETECTION: Mutex<CriticalSectionRawMutex, Cell<Option<Detection>>> = Mutex::new(Cell::new(None));
/// The raw readings it was decided from (`version`: PLAN M10.6).
static PROBES: Mutex<CriticalSectionRawMutex, Cell<Option<Probes>>> = Mutex::new(Cell::new(None));
/// Which display `DISPLAY` drives: `DVI`, `LCD` or `NO_DISPLAY`.
static DISPLAY_KIND: AtomicU8 = AtomicU8::new(DVI);
const DVI: u8 = 0;
const LCD: u8 = 1;
const NO_DISPLAY: u8 = 2;

/// The detection, once [`Board::detect`] has run.
pub fn detection() -> Option<Detection> {
    DETECTION.lock(Cell::get)
}

/// The board found (`Unknown` before detection).
pub fn found() -> Found {
    detection().map_or(Found::Unknown, |d| d.board.value)
}

/// The codec's speaker, jack and register controls: the Fruit Jam's TLV320DAC3100 has them, a Pico's PCM5100A
/// not (the console's `spk`, `codec`).
pub fn codec_controls() -> bool {
    found() == Found::FruitJam
}

/// The console's line: `board … (probed: …); …` (banner and `version`).
pub fn print_detection(out: &mut impl core::fmt::Write) {
    match detection() {
        Some(d) => {
            let _ = write!(out, "{d}\r\n");
        }
        None => {
            let _ = write!(out, "board: not detected yet\r\n");
        }
    }
}

/// The unknown board's extra hint for why it wasn't recognised (`synth_core::board::BoardWhy::advice`), if any.
pub fn print_advice(out: &mut impl core::fmt::Write) {
    if let Some(a) = detection().and_then(|d| d.board.why.advice()) {
        let _ = write!(out, "board: {a}\r\n");
    }
}

/// The console's raw probe readings (`version`, the unknown board's message): `probes: GPIO45 up, …`.
pub fn print_probes(out: &mut impl core::fmt::Write) {
    if let Some(p) = PROBES.lock(Cell::get) {
        let _ = write!(out, "{p}\r\n");
    }
}

/// The warning for a refused `board` override (`config show`; the banner and `version` print it in the detection's
/// line); `false`, nothing written, when the override wasn't refused.
pub fn write_refusal(out: &mut impl core::fmt::Write) -> bool {
    match detection() {
        Some(Detection {
            refused: Some(r),
            board,
            ..
        }) => {
            let _ = synth_core::board::write_refusal(out, r, board.value);
            let _ = write!(out, "\r\n");
            true
        }
        _ => false,
    }
}

/// The SD task read `/synth.json` (Fruit Jam only): its warning, and whether its `board`/`packs` agree with what was
/// found (they can't change the board: see the module's notes).
pub fn check_settings(settings: &Settings, loaded: &Loaded, out: &mut impl core::fmt::Write) {
    if let Some(w) = &settings.warning {
        let _ = write!(out, "{w}\r\n");
    }
    let found = found();
    if let BoardSetting::Fixed(b) = loaded.card_board
        && b != found
    {
        let _ = write!(
            out,
            "board: /synth.json says {} but this start found {}: the card is read only once a board runs, so the \
             override is the flash's (`config set board {}`, `config save`; PLAN M10.3)\r\n",
            b.name(),
            found.name(),
            b.name()
        );
    }
    if matches!(loaded.card_packs, PacksSetting::Fixed(_)) && !found.is_pico() {
        let _ = write!(
            out,
            "board: packs in /synth.json ignored: {} takes none\r\n",
            found.name()
        );
    }
}

/// Every part of the board found, not started (as a board module's `Board`).
pub struct Board {
    pub core1: Peri<'static, CORE1>,
    pub display: DisplayParts,
    pub led: LedParts,
    pub net: NetPins,
    pub reset: ResetPin,
    pub pio2: Pio2Parts,
    pub audio: AudioParts,
    pub codec: Option<CodecParts>,
    pub jack: Option<JackPin>,
    pub usb: UsbParts,
    pub sd: Option<SdParts>,
    pub buttons: ButtonParts,
    pub usb_host: Option<UsbHostParts>,
    pub mute: MuteParts,
    /// The board-only SRAM's token of the board found (`board_ram`: claimed by its `Board::new`), the other `None`.
    pub fj_ram: Option<FruitJamRam>,
    pub pico_ram: Option<PicoRam>,
}

impl Board {
    /// Probes (SPEC §15.9; `board` set: the flash settings' override, kept unless the probes contradict it; `packs`
    /// set: the pack probes skipped), then shares the chip's peripherals out to the board found (drives nothing more). An
    /// unknown board gives only the USB-C socket, and claims the unknown board's board-only SRAM (`board_ram`).
    pub async fn detect(
        mut p: embassy_rp::Peripherals,
        board: BoardSetting,
        packs: PacksSetting,
    ) -> Result<Board, (UsbParts, NoBoardRam)> {
        let (d, probes) = probe::detect(&mut p, board, packs).await;
        DETECTION.lock(|c| c.set(Some(d)));
        PROBES.lock(|c| c.set(Some(probes)));
        match d.board.value {
            Found::FruitJam => {
                let b = fj::Board::new(p);
                Ok(Board {
                    core1: b.core1,
                    display: DisplayParts::Dvi(b.display),
                    led: LedParts::Red(b.led),
                    net: NetPins::Airlift(b.net),
                    reset: ResetPin(Some(b.reset)),
                    pio2: Pio2Parts(Some(b.pio2)),
                    audio: AudioParts::FruitJam(b.audio),
                    codec: Some(b.codec),
                    jack: Some(b.jack),
                    usb: UsbParts::FruitJam(b.usb),
                    sd: Some(b.sd),
                    buttons: ButtonParts::Three(b.buttons),
                    usb_host: Some(b.usb_host),
                    mute: MuteParts(None),
                    fj_ram: Some(b.ram),
                    pico_ram: None,
                })
            }
            Found::PicoPlus2 | Found::PicoPlus2W => {
                let b = pico::Board::new(p);
                let gfx = d.gfx.value;
                let (net, own_led) = if d.board.value == Found::PicoPlus2W {
                    (NetPins::Cyw43(b.net), None)
                } else {
                    (NetPins::None, Some(b.net.board_led()))
                };
                DISPLAY_KIND.store(if gfx { LCD } else { NO_DISPLAY }, Ordering::Relaxed);
                Ok(Board {
                    core1: b.core1,
                    display: if gfx {
                        DisplayParts::Lcd(b.display)
                    } else {
                        DisplayParts::None
                    },
                    // The W: its own LED on the CYW43439 (owner; the backlight then stays on, and carries
                    // the Morse if the chip doesn't start). A Plus 2: the backlight, else its own LED (GPIO25).
                    led: match (gfx, own_led) {
                        (true, None) => LedParts::Wireless(Some(b.led)),
                        (false, None) => LedParts::Wireless(None),
                        (true, Some(_)) => LedParts::Rgb(b.led),
                        (false, Some(l)) => LedParts::Board(l),
                    },
                    net,
                    reset: ResetPin(None),
                    pio2: Pio2Parts(None),
                    audio: AudioParts::Pico(b.audio),
                    codec: None,
                    jack: None,
                    usb: UsbParts::Pico(b.usb),
                    sd: None,
                    buttons: ButtonParts::Five(b.buttons, gfx),
                    usb_host: None,
                    mute: MuteParts(Some(b.mute)),
                    fj_ram: None,
                    pico_ram: Some(b.ram),
                })
            }
            Found::Unknown => {
                let ram = NoBoardRam::claim(&p);
                Err((UsbParts::FruitJam(fj::UsbParts::only(p)), ram))
            }
        }
    }
}

/// The display's parts.
pub enum DisplayParts {
    Dvi(fj::DisplayParts),
    Lcd(pico::DisplayParts),
    None,
}

impl DisplayParts {
    pub fn start(self) -> bool {
        match self {
            DisplayParts::Dvi(d) => d.start(),
            DisplayParts::Lcd(d) => d.start(),
            DisplayParts::None => false,
        }
    }
}

/// The display: the Fruit Jam's DVI or the GFX Pack's LCD, chosen at start-up (none: the LCD's, never started, so
/// every call does nothing).
pub struct Display;
pub const DISPLAY: Display = Display;

impl hal::TextDisplay for Display {
    const COLS: usize = <Dvi as hal::TextDisplay>::COLS;
    const ROWS: usize = <Dvi as hal::TextDisplay>::ROWS;

    unsafe fn screen(&self) -> &'static mut TextScreen {
        // SAFETY: the caller's contract, passed on.
        unsafe {
            if DISPLAY_KIND.load(Ordering::Relaxed) == DVI {
                Dvi.screen()
            } else {
                St7567.screen()
            }
        }
    }

    fn blank(&self, on: bool) {
        if DISPLAY_KIND.load(Ordering::Relaxed) == DVI {
            Dvi.blank(on);
        } else {
            St7567.blank(on);
        }
    }

    fn blanked(&self) -> bool {
        if DISPLAY_KIND.load(Ordering::Relaxed) == DVI {
            Dvi.blanked()
        } else {
            St7567.blanked()
        }
    }

    fn write_stats(&self, out: &mut impl core::fmt::Write) {
        if DISPLAY_KIND.load(Ordering::Relaxed) == DVI {
            Dvi.write_stats(out);
        } else {
            St7567.write_stats(out);
        }
    }

    fn flush(&self) {
        if DISPLAY_KIND.load(Ordering::Relaxed) != DVI {
            St7567.flush();
        }
    }

    fn cols(&self) -> usize {
        if DISPLAY_KIND.load(Ordering::Relaxed) == DVI {
            <Dvi as hal::TextDisplay>::COLS
        } else {
            <St7567 as hal::TextDisplay>::COLS
        }
    }
}

/// The status light's parts.
pub enum LedParts {
    Red(fj::LedParts),
    Rgb(pico::LedParts),
    Board(pico::BoardLedParts),
    /// The Plus 2 W's LED on its CYW43439, with the GFX Pack's backlight if found.
    Wireless(Option<pico::LedParts>),
}

impl LedParts {
    pub fn start(self) -> Led {
        match self {
            LedParts::Red(l) => Led::Red(l.start()),
            LedParts::Rgb(l) => Led::Rgb(l.start()),
            LedParts::Board(l) => Led::Board(l.start()),
            LedParts::Wireless(b) => Led::Wireless(Cyw43Led::new(b.map(pico::LedParts::start))),
        }
    }
}

/// The status light: the Fruit Jam's red LED, the GFX Pack's backlight, a Plus 2's own LED (no GFX Pack, PLAN
/// M10.5), or the Plus 2 W's LED on its CYW43439 (`cyw43_net::Cyw43Led`: the backlight, if any, steadily on, or the
/// Morse's if the chip doesn't start).
pub enum Led {
    Red(fj::Led),
    Rgb(pico::Led),
    Board(ActiveHighLed),
    Wireless(Cyw43Led<pico::Led>),
}

impl hal::Led for Led {
    fn set(&mut self, on: bool) {
        match self {
            Led::Red(l) => l.set(on),
            Led::Rgb(l) => l.set(on),
            Led::Board(l) => l.set(on),
            Led::Wireless(l) => l.set(on),
        }
    }

    fn show(&mut self, on: bool, colour: synth_core::ui::morse::Colour) {
        match self {
            Led::Red(l) => l.set(on),
            Led::Rgb(l) => l.show(on, colour),
            Led::Board(l) => l.set(on),
            Led::Wireless(l) => l.show(on, colour),
        }
    }
}

/// After each `show`: the W's LED is set through the chip (`Cyw43Led::flush`); nothing for the others.
pub async fn flush_led(led: &mut Led) {
    if let Led::Wireless(l) = led {
        l.flush().await;
    }
}

/// The light Morse is sent on (as [`Led`] chose it), for the texts that name it.
pub fn morse_lamp() -> Lamp {
    let lcd = DISPLAY_KIND.load(Ordering::Relaxed) == LCD;
    match found() {
        Found::FruitJam => Lamp::RedLed,
        Found::PicoPlus2W if !cyw43_net::chip_failed() => Lamp::WirelessLed,
        _ if lcd => Lamp::Backlight,
        Found::PicoPlus2 => Lamp::BoardLed,
        _ => Lamp::None,
    }
}

/// The network chip's pins before its chip select is held (`hold_cs`, the Fruit Jam's start-up order).
pub enum NetPins {
    Airlift(fj::NetPins),
    Cyw43(pico::NetParts),
    None,
}

impl NetPins {
    /// The ESP32-C6's chip select high before the shared reset ends (Fruit Jam); nothing on a Pico.
    pub fn hold_cs(self) -> NetCs {
        match self {
            NetPins::Airlift(n) => NetCs::Airlift(n.hold_cs()),
            NetPins::Cyw43(n) => NetCs::Cyw43(n),
            NetPins::None => NetCs::None,
        }
    }
}

/// The network chip, its chip select held.
pub enum NetCs {
    Airlift(fj::NetCs),
    Cyw43(pico::NetParts),
    None,
}

impl NetCs {
    /// The CYW43's socket buffers (`wifi_buffers`, Pico W only); nothing for the others.
    pub fn with_buffers(
        self,
        buffers: Option<&'static mut pico2plus_synth_firmware::drivers::cyw43_net::Buffers>,
    ) -> Self {
        match self {
            NetCs::Cyw43(n) => NetCs::Cyw43(n.with_buffers(buffers)),
            other => other,
        }
    }

    /// The bus set up, for the Wi-Fi task.
    pub fn connect(self) -> NetParts {
        match self {
            NetCs::Airlift(n) => NetParts::Airlift(n.connect()),
            NetCs::Cyw43(n) => NetParts::Cyw43(n),
            NetCs::None => NetParts::None,
        }
    }
}

/// The network's parts: `main` spawns the Wi-Fi task for the board found (`wifi::wifi_task_fj` or
/// `wifi::wifi_task_pico`, each with its own pool in its board's board-only SRAM, `board_ram`), so no task's future
/// holds both chips' drivers.
pub enum NetParts {
    Airlift(fj::NetParts),
    Cyw43(pico::NetParts),
    None,
}

/// GPIO 22 on the Fruit Jam (the codec's and the ESP32-C6's reset); none on a Pico.
pub struct ResetPin(Option<fj::ResetPin>);

impl ResetPin {
    /// The Fruit Jam's reset pulse (`fj::ResetPin::release`); nothing on a Pico.
    pub async fn release(self) -> Option<Output<'static>> {
        match self.0 {
            Some(r) => Some(r.release().await),
            None => None,
        }
    }
}

/// PIO2: the Fruit Jam's NeoPixels and SD bus; none on a Pico.
pub struct Pio2Parts(Option<fj::Pio2Parts>);

impl Pio2Parts {
    pub fn start(self) -> (Pixels, Option<fj::SdPio>) {
        match self.0 {
            Some(p) => {
                let (pixels, sd) = p.start();
                (Pixels(Some(pixels)), Some(sd))
            }
            None => (Pixels(None), None),
        }
    }
}

/// The NeoPixels, or none (writes do nothing).
pub struct Pixels(Option<fj::Pixels>);

impl hal::Pixels for Pixels {
    const COUNT: usize = PIXELS;
    async fn write(&mut self, colours: &[RGB8]) {
        if let Some(p) = &mut self.0 {
            p.write(colours).await;
        }
    }
}

/// The I2S output's parts (the same PIO, state machine and DMA channel on both boards, so the same `Audio`).
pub enum AudioParts {
    FruitJam(fj::AudioParts),
    Pico(pico::AudioParts),
}

impl AudioParts {
    /// Starts I2S (on core 1, once): the board's pins.
    pub fn start(self) -> Audio {
        match self {
            AudioParts::FruitJam(a) => a.start(),
            AudioParts::Pico(a) => a.start(),
        }
    }
}

/// The Audio Pack's MUTE line (Pico), or none.
pub struct MuteParts(Option<pico::MuteParts>);

impl MuteParts {
    pub fn start(self) -> Mute {
        Mute(self.0.map(pico::MuteParts::start))
    }
}

/// The Audio Pack's MUTE (does nothing on the Fruit Jam).
pub struct Mute(Option<pico::Mute>);

impl hal::AudioControl for Mute {
    fn mute(&mut self, muted: bool) -> Result<(), hal::CodecError> {
        match &mut self.0 {
            Some(m) => hal::AudioControl::mute(m, muted),
            None => Err(hal::CodecError::NotOnBoard),
        }
    }
}

/// The USB-C socket.
pub enum UsbParts {
    FruitJam(fj::UsbParts),
    Pico(pico::UsbParts),
}

impl UsbParts {
    pub fn start(self) -> UsbDriver {
        match self {
            UsbParts::FruitJam(u) => u.start(),
            UsbParts::Pico(u) => u.start(),
        }
    }
}

/// The buttons' pins (on a Pico, whether the GFX Pack was found).
pub enum ButtonParts {
    Three(fj::ButtonParts),
    Five(pico::ButtonParts, bool),
}

impl ButtonParts {
    pub fn start(self) -> AnyButtons {
        match self {
            ButtonParts::Three(b) => AnyButtons::Three(b.start()),
            ButtonParts::Five(b, gfx) => AnyButtons::Five(b.start(), gfx),
        }
    }
}

/// The Fruit Jam's three buttons, or a Pico's: the GFX Pack's five and BOOT (`true`: the GFX Pack was found), or
/// BOOT alone (`false`). Each has its own task (`app::buttons`).
pub enum AnyButtons {
    Three(fj::Buttons),
    Five(pico::Buttons, bool),
}

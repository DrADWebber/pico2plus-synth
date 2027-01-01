// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Pimoroni Pico Plus 2 and Pico Plus 2 W on a Pico Omnibus with the Pico Audio Pack and the Pico GFX Pack
//! (SPEC §15.1, HARDWARE.md "Pimoroni boards and packs"; targets `pico-plus2-w-audio-gfx` and
//! `pico-plus2-audio-gfx`, PLAN M10.4). Every pin and peripheral the firmware uses, and the drivers built from them,
//! in the shape of `fruitjam.rs`: `main` takes [`Board::new`] and starts each part where its start-up order wants
//! it; nothing is driven until a part's `start`.
//!
//! What the board has and the Fruit Jam's parts it lacks (the app leaves those out by feature): no codec (the
//! PCM5100A has only its MUTE line), no SD card (`storage-flash`: patches and settings in flash only), no NeoPixels
//! (the GFX Pack's RGB backlight carries the Morse status), no USB host, the 21 × 8 LCD instead of DVI, and on the W
//! the CYW43439 instead of the ESP32-C6.
//!
//! **Hardware change** (owner; HARDWARE.md): Kapton tape over GP9 (pin 12) in the GFX Pack's slot, so the
//! GFX Pack's white backlight (an AP2502 enable with 10 nF to ground) is off the Audio Pack's I2S data. GP22 stays
//! shared: the Audio Pack's MUTE (10 k pull-up) and the GFX Pack's button E (to ground), never driven high
//! (`drivers::pcm5100`), so E mutes while held.
//!
//! Peripherals: PIO0 SM0 + DMA 0 the I2S (as the Fruit Jam's), PIO1 SM0 + DMA 1 the CYW43439's gSPI (W), SPI0 the
//! LCD, USB the USB-C socket (serial and MIDI).

use embassy_rp::Peri;
#[cfg(not(feature = "auto"))]
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::{
    CORE1, DMA_CH0, PIN_6, PIN_7, PIN_8, PIN_9, PIN_10, PIN_11, PIN_12, PIN_13, PIN_14, PIN_15, PIN_17, PIN_18, PIN_19,
    PIN_20, PIN_21, PIN_22, PIN_45, PIO0, SPI0, USB,
};
#[cfg(not(feature = "auto"))]
use embassy_rp::pio::InterruptHandler;
use embassy_rp::spi::Spi;
use embassy_rp::usb::Driver;
use pico2plus_synth_firmware::board_ram::PicoRam;
use pico2plus_synth_firmware::drivers::buttons::{ButtonPins, SioButtons};
use pico2plus_synth_firmware::drivers::i2s_pio::I2sOut;
use pico2plus_synth_firmware::drivers::pcm5100::Pcm5100Mute;
use pico2plus_synth_firmware::drivers::rgb_led::RgbLed;
use pico2plus_synth_firmware::drivers::st7567::{self, St7567};
use synth_core::SAMPLE_RATE;

/// The description's constants: the target's `boards/…/board.toml` and `shields/…/shield.toml` turned into
/// `generated/<target>.rs` by `synth-host board --firmware` (checked in; a host test fails while it is out of date).
#[allow(dead_code)]
mod desc {
    #[cfg(feature = "board-pico-plus2-w")]
    include!("generated/pico-plus2-w-audio-gfx.rs");
    #[cfg(not(feature = "board-pico-plus2-w"))]
    include!("generated/pico-plus2-audio-gfx.rs");
}

/// Fails the build unless each `NAME = n` is the description's GPIO (as `fruitjam.rs`'s).
macro_rules! description_says {
    ($($name:ident = $gpio:literal),* $(,)?) => {
        const _: () = {
            $(assert!(
                desc::$name == $gpio,
                concat!("the Pico target's description doesn't put ", stringify!($name), " on GPIO ", stringify!($gpio))
            );)*
        };
    };
}

// The pins `Board::new` hands out, in its order.
description_says!(
    I2S_DATA = 9,
    I2S_BCLK = 10,
    I2S_LRCLK = 11,
    AUDIO_MUTE = 22,
    LCD_CS = 17,
    LCD_SCK = 18,
    LCD_MOSI = 19,
    LCD_DC = 20,
    LCD_RESET = 21,
    BACKLIGHT_R = 6,
    BACKLIGHT_G = 7,
    BACKLIGHT_B = 8,
    BUTTON_A = 12,
    BUTTON_B = 13,
    BUTTON_C = 14,
    BUTTON_D = 15,
    BUTTON_E = 22,
    BUTTON_BOOT = 45,
    PSRAM_CS = 47,
);
#[cfg(feature = "board-pico-plus2-w")]
description_says!(WIFI_ON = 23, WIFI_DATA = 24, WIFI_CS = 25, WIFI_CLK = 29);
/// The Plus 2's (no W) description, for its LED in the `auto` image (whose `desc` is the W's).
#[cfg(feature = "auto")]
#[allow(dead_code)]
mod desc_plus2 {
    include!("generated/pico-plus2-audio-gfx.rs");
}
#[cfg(feature = "auto")]
const _: () = assert!(
    desc_plus2::LED == 25,
    "the Pico Plus 2's description doesn't put its LED on GPIO 25"
);
// The shared line is an input only (the target's mod "pico-audio-pack: GP22 input").
const _: () = assert!(
    matches!(desc::INPUT_ONLY, [22]),
    "GP22 must be an input only (MUTE = button E)"
);

// The `auto` build binds every board's interrupts once, in `fruitjam.rs` (this board's are a subset of those).
#[cfg(feature = "auto")]
pub use super::fruitjam::Irqs;
#[cfg(all(feature = "board-pico-plus2-w", not(feature = "auto")))]
bind_interrupts!(pub struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO1_IRQ_0 => InterruptHandler<embassy_rp::peripherals::PIO1>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>,
        embassy_rp::dma::InterruptHandler<embassy_rp::peripherals::DMA_CH1>;
    USBCTRL_IRQ => embassy_rp::usb::InterruptHandler<USB>;
    TIMER0_IRQ_2 => pico2plus_synth_firmware::crash::WatchdogTick;
});
#[cfg(not(any(feature = "board-pico-plus2-w", feature = "auto")))]
bind_interrupts!(pub struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>;
    USBCTRL_IRQ => embassy_rp::usb::InterruptHandler<USB>;
    TIMER0_IRQ_2 => pico2plus_synth_firmware::crash::WatchdogTick;
});

/// The audio output: I2S to the Audio Pack's PCM5100A on PIO0 (GP9 data, GP10 BCK, GP11 LRCK) and DMA 0.
pub type Audio = I2sOut<PIO0, 0>;
/// The status light: the Plus 2's GFX Pack RGB backlight (GP6–8), on/off; the W's own LED on its CYW43439
/// (`Cyw43Led`, owner: the backlight then stays on, and sends the Morse if the chip doesn't start).
/// (Without the GFX Pack, which only the `auto` image finds out, the Plus 2's own LED: `BoardLedParts`.) The `auto`
/// image takes the backlight alone and wraps it itself.
#[cfg(any(feature = "auto", not(feature = "board-pico-plus2-w")))]
pub type Led = RgbLed;
#[cfg(all(feature = "board-pico-plus2-w", not(feature = "auto")))]
pub type Led = pico2plus_synth_firmware::drivers::cyw43_net::Cyw43Led<RgbLed>;
/// The light Morse is sent on, for the texts that name it (the console's `morse`, the menu's setting): these
/// targets have the GFX Pack.
#[cfg_attr(feature = "auto", allow(dead_code))]
pub fn morse_lamp() -> synth_core::ui::morse::Lamp {
    #[cfg(feature = "board-pico-plus2-w")]
    if !pico2plus_synth_firmware::drivers::cyw43_net::chip_failed() {
        return synth_core::ui::morse::Lamp::WirelessLed;
    }
    synth_core::ui::morse::Lamp::Backlight
}
/// After each Morse `show`: the W's LED is set through the chip (`Cyw43Led::flush`).
#[cfg(all(feature = "board-pico-plus2-w", not(feature = "auto")))]
pub async fn flush_led(led: &mut Led) {
    led.flush().await;
}
/// The GFX Pack's buttons A–E (GP12–15, GP22) and the board's BOOT button (GPIO45, [`BOOT`]).
pub type Buttons = SioButtons<ButtonGpio, 6>;
/// The BOOT button's number among [`Buttons`].
pub const BOOT: usize = 5;
/// The GFX Pack's LCD (SPI0).
#[cfg_attr(feature = "auto", allow(dead_code))]
pub type Display = St7567;
#[cfg_attr(feature = "auto", allow(dead_code))]
pub const DISPLAY: Display = St7567;
/// The network: the CYW43439 (W) or none.
#[cfg(feature = "board-pico-plus2-w")]
pub type Net = pico2plus_synth_firmware::drivers::cyw43_net::Cyw43Net;
#[cfg(not(feature = "board-pico-plus2-w"))]
pub type Net = pico2plus_synth_firmware::drivers::no_net::NoNet;
/// The Audio Pack's MUTE line (`hal::AudioControl`: only the mute).
pub type Mute = Pcm5100Mute;
/// The PCM5100A has no speaker, jack detection or registers: the console's `spk` and `codec` say so.
#[cfg_attr(feature = "auto", allow(dead_code))]
#[inline(always)]
pub const fn codec_controls() -> bool {
    false
}
/// USB device (the USB-C socket).
pub type UsbDriver = Driver<'static, USB>;

/// The buttons' GPIOs in the GFX Pack's order A–E (SPEC §15.5's five-button layout), then the BOOT button
/// (GPIO45: with the GFX Pack E's jobs without the mute, without it the one button; `ui::gesture::boot_action`).
/// BOOT is only ever read: on the Plus 2 it also pulls the flash's chip select through a diode (HARDWARE.md), so
/// GPIO45 is never driven after the start-up probe (`boards::probe`).
pub struct ButtonGpio;
impl ButtonPins for ButtonGpio {
    const GPIO: &'static [u8] = &[
        desc::BUTTON_A,
        desc::BUTTON_B,
        desc::BUTTON_C,
        desc::BUTTON_D,
        desc::BUTTON_E,
        desc::BUTTON_BOOT,
    ];
}
const _: () = assert!(ButtonGpio::GPIO[BOOT] == 45, "BOOT must be button 5");

/// Every part of the board, not started.
pub struct Board {
    pub core1: Peri<'static, CORE1>,
    pub display: DisplayParts,
    pub led: LedParts,
    pub net: NetParts,
    pub audio: AudioParts,
    pub mute: MuteParts,
    pub usb: UsbParts,
    pub buttons: ButtonParts,
    /// The Pico's board-only SRAM, claimed (`board_ram`): what its tasks take.
    pub ram: PicoRam,
}

impl Board {
    /// Shares the chip's peripherals out (drives nothing) and claims the Pico's board-only SRAM (`board_ram`: zeroes
    /// it; once per start). GPIO 47 is the PSRAM's chip select: the QMI's (`psram::init`), so no part has it.
    pub fn new(p: embassy_rp::Peripherals) -> Board {
        let ram = PicoRam::claim(&p);
        Board {
            core1: p.CORE1,
            display: DisplayParts {
                spi: p.SPI0,
                sck: p.PIN_18,
                mosi: p.PIN_19,
                cs: p.PIN_17,
                dc: p.PIN_20,
                reset: p.PIN_21,
                ram,
            },
            led: LedParts(p.PIN_6, p.PIN_7, p.PIN_8),
            #[cfg(feature = "board-pico-plus2-w")]
            net: NetParts {
                pio: p.PIO1,
                dma: p.DMA_CH1,
                power: p.PIN_23,
                data: p.PIN_24,
                cs: p.PIN_25,
                clk: p.PIN_29,
                buffers: None,
                ram,
            },
            #[cfg(not(feature = "board-pico-plus2-w"))]
            net: NetParts,
            audio: AudioParts {
                pio: p.PIO0,
                dma: p.DMA_CH0,
                data: p.PIN_9,
                bclk: p.PIN_10,
                lrclk: p.PIN_11,
            },
            mute: MuteParts(p.PIN_22),
            usb: UsbParts(p.USB),
            buttons: ButtonParts(p.PIN_12, p.PIN_13, p.PIN_14, p.PIN_15, p.PIN_45),
            ram,
        }
    }
}

/// The LCD's SPI0 and pins.
pub struct DisplayParts {
    spi: Peri<'static, SPI0>,
    sck: Peri<'static, PIN_18>,
    mosi: Peri<'static, PIN_19>,
    cs: Peri<'static, PIN_17>,
    dc: Peri<'static, PIN_20>,
    reset: Peri<'static, PIN_21>,
    ram: PicoRam,
}

impl DisplayParts {
    /// Resets and sets up the LCD (blank; ~20 ms, blocking, core 0): true (it is write-only, so whether it is there
    /// can't be known).
    pub fn start(self) -> bool {
        let mut config = embassy_rp::spi::Config::default();
        config.frequency = st7567::SPI_HZ;
        let spi = Spi::new_blocking_txonly(self.spi, self.sck, self.mosi, config);
        St7567::start(
            spi,
            Output::new(self.cs, Level::High),
            Output::new(self.dc, Level::Low),
            Output::new(self.reset, Level::High),
            self.ram,
        );
        true
    }
}

/// The RGB backlight's enables.
pub struct LedParts(Peri<'static, PIN_6>, Peri<'static, PIN_7>, Peri<'static, PIN_8>);

impl LedParts {
    /// The Morse light: the backlight (dark), on the W behind its own LED.
    pub fn start(self) -> Led {
        #[cfg(all(feature = "board-pico-plus2-w", not(feature = "auto")))]
        return pico2plus_synth_firmware::drivers::cyw43_net::Cyw43Led::new(Some(self.backlight()));
        #[cfg(any(feature = "auto", not(feature = "board-pico-plus2-w")))]
        self.backlight()
    }

    /// The backlight, dark.
    pub fn backlight(self) -> RgbLed {
        RgbLed::new(
            Output::new(self.0, Level::Low),
            Output::new(self.1, Level::Low),
            Output::new(self.2, Level::Low),
        )
    }
}

/// The Plus 2's own LED (GPIO25, active high, HARDWARE.md): the Morse light of the `auto` image on a Plus 2 (no W)
/// without the GFX Pack (PLAN M10.5). On the W, GPIO25 is the CYW43439's chip select, so only a Plus 2 has it.
#[cfg(feature = "auto")]
pub struct BoardLedParts(Peri<'static, embassy_rp::peripherals::PIN_25>);

#[cfg(feature = "auto")]
impl BoardLedParts {
    /// The LED, dark.
    pub fn start(self) -> pico2plus_synth_firmware::drivers::gpio_led::ActiveHighLed {
        pico2plus_synth_firmware::drivers::gpio_led::ActiveHighLed(Output::new(self.0, Level::Low))
    }
}

/// The CYW43439's gSPI (RM2 module): PIO1 SM0 with DMA 1, WL_ON GPIO23, DATA 24, CS 25, CLK 29.
#[cfg(feature = "board-pico-plus2-w")]
pub struct NetParts {
    pio: Peri<'static, embassy_rp::peripherals::PIO1>,
    dma: Peri<'static, embassy_rp::peripherals::DMA_CH1>,
    power: Peri<'static, embassy_rp::peripherals::PIN_23>,
    data: Peri<'static, embassy_rp::peripherals::PIN_24>,
    cs: Peri<'static, embassy_rp::peripherals::PIN_25>,
    clk: Peri<'static, embassy_rp::peripherals::PIN_29>,
    buffers: Option<&'static mut pico2plus_synth_firmware::drivers::cyw43_net::Buffers>,
    ram: PicoRam,
}

#[cfg(feature = "board-pico-plus2-w")]
impl NetParts {
    /// The sockets' buffers: the app places them (its PSRAM map); without them the chip opens no socket.
    pub fn with_buffers(
        mut self,
        buffers: Option<&'static mut pico2plus_synth_firmware::drivers::cyw43_net::Buffers>,
    ) -> Self {
        self.buffers = buffers;
        self
    }

    /// A Plus 2 (no W) found by the `auto` image: GPIO25 is its LED, not a chip select (the rest is unused).
    #[cfg(feature = "auto")]
    pub fn board_led(self) -> BoardLedParts {
        BoardLedParts(self.cs)
    }

    /// The driver (the chip stays off, WL_ON low, until the first call; built in the Wi-Fi task).
    pub fn start(self) -> Net {
        let power = Output::new(self.power, Level::Low);
        let cs = Output::new(self.cs, Level::High);
        let mut pio = embassy_rp::pio::Pio::new(self.pio, Irqs);
        let spi = cyw43_pio::PioSpi::new(
            &mut pio.common,
            pio.sm0,
            cyw43_pio::RM2_CLOCK_DIVIDER,
            pio.irq0,
            cs,
            self.data,
            self.clk,
            embassy_rp::dma::Channel::new(self.dma, Irqs),
        );
        // PIO1 is the Wi-Fi's for good (as the I2S's PIO0: dropping its `Common` would hand the pins back).
        core::mem::forget(pio.common);
        pico2plus_synth_firmware::drivers::cyw43_net::Cyw43Net::new(power, spi, self.buffers, self.ram)
    }
}

/// No network on the Pico Plus 2.
#[cfg(not(feature = "board-pico-plus2-w"))]
pub struct NetParts;

#[cfg(not(feature = "board-pico-plus2-w"))]
impl NetParts {
    pub fn start(self) -> Net {
        pico2plus_synth_firmware::drivers::no_net::NoNet
    }
}

/// The I2S output's PIO, DMA channel and pins.
pub struct AudioParts {
    pio: Peri<'static, PIO0>,
    dma: Peri<'static, DMA_CH0>,
    data: Peri<'static, PIN_9>,
    bclk: Peri<'static, PIN_10>,
    lrclk: Peri<'static, PIN_11>,
}

impl AudioParts {
    /// Starts I2S (on core 1, which writes it): BCK runs from here on (the PCM5100A's PLL locks to it).
    pub fn start(self) -> Audio {
        Audio::start(
            self.pio,
            self.dma,
            Irqs,
            self.data,
            self.bclk,
            self.lrclk,
            SAMPLE_RATE as u32,
        )
    }
}

/// The Audio Pack's MUTE line (GP22; also button E).
pub struct MuteParts(Peri<'static, PIN_22>);

impl MuteParts {
    /// Muted (driven low) until `set_muted(false)`: call before I2S starts.
    pub fn start(self) -> Mute {
        Pcm5100Mute::new(self.0)
    }
}

/// The USB-C socket.
pub struct UsbParts(Peri<'static, USB>);

impl UsbParts {
    pub fn start(self) -> UsbDriver {
        Driver::new(self.0, Irqs)
    }
}

/// The buttons' pins (A–D; E is the MUTE line, `MuteParts`) and BOOT.
pub struct ButtonParts(
    Peri<'static, PIN_12>,
    Peri<'static, PIN_13>,
    Peri<'static, PIN_14>,
    Peri<'static, PIN_15>,
    Peri<'static, PIN_45>,
);

impl ButtonParts {
    /// A–D pulled up (the GFX Pack has no pulls), BOOT an input without a pull (its 10 k pull-up is on the board;
    /// never an output: see [`ButtonGpio`]); kept as inputs for good, read from the input register. E is read from
    /// the MUTE line, an input while the DAC plays.
    ///
    /// Checked on the board (PLAN M10.4), because A–D "did nothing" and C read as held at every start:
    /// after this, `gpio 12 13 14 15` shows each pin as SIO (FUNCSEL 5), no overrides, pad IE 1, ISO 0, pull-up on,
    /// SIO OE 0 and nothing reaching the pad from any peripheral, the same as GP22 and GPIO45, so nothing in the
    /// firmware claims or reconfigures them later. A, B and D read high, and driving each low for 150 ms (standing
    /// in for a press) moved the open menu. GP14 reads low even while the chip drives it high, so it is shorted to
    /// ground outside the chip (button C stuck closed, or a short on the GFX Pack, Omnibus or header). That is a
    /// hardware fault, not something to fix here. `HeldAtStart` (app `buttons_five`) already keeps a held C from
    /// starting the generator. The other buttons seemed dead only because C short (Enter) is the only button that
    /// opens the menu, and A/B/D (up, down, back) change nothing while it is closed (SPEC §15.5).
    pub fn start(self) -> Buttons {
        core::mem::forget(Input::new(self.0, Pull::Up));
        core::mem::forget(Input::new(self.1, Pull::Up));
        core::mem::forget(Input::new(self.2, Pull::Up));
        core::mem::forget(Input::new(self.3, Pull::Up));
        core::mem::forget(Input::new(self.4, Pull::None));
        SioButtons::new()
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Adafruit Fruit Jam (SPEC §15.1, HARDWARE.md): every pin and peripheral the firmware uses, and the drivers
//! built from them. `main` takes [`Board::new`] and starts each part where its start-up order wants it (the
//! comments say why the order matters); nothing here is driven until a part's `start`.

use embassy_rp::Peri;
use embassy_rp::bind_interrupts;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, I2c};
use embassy_rp::peripherals::{
    CORE1, DMA_CH0, DMA_CH1, DMA_CH2, DMA_CH3, DMA_CH4, DMA_CH5, I2C0, PIN_0, PIN_1, PIN_2, PIN_3, PIN_4, PIN_5,
    PIN_11, PIN_20, PIN_21, PIN_22, PIN_23, PIN_24, PIN_26, PIN_27, PIN_28, PIN_29, PIN_30, PIN_31, PIN_32, PIN_33,
    PIN_34, PIN_35, PIN_36, PIN_39, PIN_46, PIO0, PIO1, PIO2, SPI0, SPI1, USB,
};
use embassy_rp::pio::{Common, InterruptHandler, Pio, StateMachine};
use embassy_rp::pio_programs::ws2812::{PioWs2812, PioWs2812Program};
use embassy_rp::spi::{Blocking, Spi};
use embassy_rp::usb::Driver;
use embassy_time::Timer;
use pico2plus_synth_firmware::board_ram::FruitJamRam;
use pico2plus_synth_firmware::drivers::buttons::{ButtonPins, GpioButtons};
use pico2plus_synth_firmware::drivers::dvi::{self, Dvi};
use pico2plus_synth_firmware::drivers::gpio_led::ActiveLowLed;
use pico2plus_synth_firmware::drivers::i2s_pio::I2sOut;
use pico2plus_synth_firmware::drivers::neopixel::NeoPixels;
use pico2plus_synth_firmware::drivers::{airlift, sd, sdio, tlv320, usb_keyboard};
use synth_core::SAMPLE_RATE;

/// The description's constants: `boards/fruitjam/board.toml` turned into `generated/fruitjam.rs` by
/// `synth-host board --firmware` (checked in; a host test fails while it is out of date).
#[allow(dead_code)]
mod desc {
    include!("generated/fruitjam.rs");
}

/// Fails the build unless each `NAME = n` is the description's GPIO: `NAME` from `desc`, `n` the `PIN_n` handed out
/// below (or the number a driver uses). Changing a pin on one side only stops the build here (PLAN M10.1).
macro_rules! description_says {
    ($($name:ident = $gpio:literal),* $(,)?) => {
        const _: () = {
            $(assert!(
                desc::$name == $gpio,
                concat!("boards/fruitjam/board.toml doesn't put ", stringify!($name), " on GPIO ", stringify!($gpio))
            );)*
        };
    };
}

// The pins `Board::new` hands out, in its order.
description_says!(
    LED_RED = 29,
    WIFI_SCK = 30,
    WIFI_MOSI = 31,
    WIFI_MISO = 28,
    WIFI_CS = 46,
    WIFI_BUSY = 3,
    CODEC_RESET = 22,
    WIFI_RESET = 22,
    NEOPIXEL = 32,
    I2S_DATA = 24,
    I2S_BCLK = 26,
    I2S_LRCLK = 27,
    I2C0_SCL = 21,
    I2C0_SDA = 20,
    CODEC_IRQ = 23,
    SD_CLK = 34,
    SD_CMD = 35,
    SD_DAT0 = 36,
    SD_DETECT = 33,
    SD_DAT3 = 39,
    BUTTON_1 = 0,
    BUTTON_2 = 4,
    BUTTON_3 = 5,
    USB_HOST_DP = 1,
    USB_HOST_DM = 2,
    USB_HOST_POWER = 11,
);
// The numbers the drivers use themselves: the HSTX's GPIO 12–19 (`dvi.rs`), the 4-bit SD bus's 34–39 (`sdio.rs`),
// the PSRAM's chip select (`psram.rs`).
description_says!(
    DVI_0 = 12,
    DVI_1 = 13,
    DVI_2 = 14,
    DVI_3 = 15,
    DVI_4 = 16,
    DVI_5 = 17,
    DVI_6 = 18,
    DVI_7 = 19,
    SD_DAT1 = 37,
    SD_DAT2 = 38,
    PSRAM_CS = 47,
);

bind_interrupts!(pub struct Irqs {
    PIO0_IRQ_0 => InterruptHandler<PIO0>;
    PIO2_IRQ_0 => InterruptHandler<PIO2>;
    PIO1_IRQ_0 => InterruptHandler<PIO1>;
    DMA_IRQ_0 => embassy_rp::dma::InterruptHandler<DMA_CH0>, embassy_rp::dma::InterruptHandler<DMA_CH1>;
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
    USBCTRL_IRQ => embassy_rp::usb::InterruptHandler<USB>;
    DMA_IRQ_1 => dvi::ScanOut;
    TIMER0_IRQ_1 => usb_keyboard::KeepAliveTick;
    TIMER0_IRQ_2 => pico2plus_synth_firmware::crash::WatchdogTick;
});

/// The audio output: I2S to the TLV320DAC3100 on PIO0 (GPIO 24 data, 26 BCLK, 27 LRCLK) and DMA 0.
pub type Audio = I2sOut<PIO0, 0>;
/// The red LED (GPIO 29, lit when low).
pub type Led = ActiveLowLed;
/// The light Morse is sent on, for the texts that name it (the console's `morse`, the menu's setting).
#[cfg_attr(feature = "auto", allow(dead_code))]
pub const fn morse_lamp() -> synth_core::ui::morse::Lamp {
    synth_core::ui::morse::Lamp::RedLed
}
/// The five NeoPixels (GPIO 32) on PIO2 SM0, DMA 1.
pub type Pixels = NeoPixels<PIO2, 0, PIXELS>;
pub const PIXELS: usize = 5;
/// The three buttons (GPIO 0, 4, 5).
pub type Buttons = GpioButtons<ButtonGpio, 3>;
/// The DVI text display (HSTX, DMA 2 and 3).
#[cfg_attr(feature = "auto", allow(dead_code))]
pub type Display = Dvi;
#[cfg_attr(feature = "auto", allow(dead_code))]
pub const DISPLAY: Display = Dvi;
/// The ESP32-C6 with nina-fw (SPI1).
pub type Net = airlift::Airlift<'static>;
/// The codec's controls (I2C0, `hal::AudioControl`): set-up, speaker, headphone detection, registers.
pub type Codec = tlv320::Codec<'static>;
/// The codec has the speaker, jack and register controls (the console's `spk`, `codec`).
#[cfg_attr(feature = "auto", allow(dead_code))]
#[inline(always)]
pub const fn codec_controls() -> bool {
    true
}
/// The headphone jack's interrupt line (GPIO 23), and its name for the console's `spk`.
pub type JackIrq = Input<'static>;
pub const JACK_IRQ_NAME: &str = "GPIO 23";
/// USB device (the USB-C socket).
pub type UsbDriver = Driver<'static, USB>;
/// USB host on the USB-A sockets (PIO1).
pub type UsbHostBus = rp_pio_usb_host::Bus<'static, PIO1>;
/// The USB keyboard on that bus (`hal::Keyboard`).
pub type Keyboard = usb_keyboard::PioUsbKeyboard;
/// The microSD card's SPI (the 4-bit bus's fallback).
pub type SdSpi = Spi<'static, SPI0, Blocking>;

/// The buttons' GPIOs, in button order.
pub struct ButtonGpio;
impl ButtonPins for ButtonGpio {
    const GPIO: &'static [u8] = desc::BUTTONS;
}

/// Every part of the board, not started.
pub struct Board {
    pub core1: Peri<'static, CORE1>,
    pub display: DisplayParts,
    pub led: LedParts,
    pub net: NetPins,
    pub reset: ResetPin,
    pub pio2: Pio2Parts,
    pub audio: AudioParts,
    pub codec: CodecParts,
    pub jack: JackPin,
    pub usb: UsbParts,
    pub sd: SdParts,
    pub buttons: ButtonParts,
    pub usb_host: UsbHostParts,
    /// The Fruit Jam's board-only SRAM, claimed (`board_ram`): what its tasks take.
    pub ram: FruitJamRam,
}

impl Board {
    /// Shares the chip's peripherals out (drives nothing) and claims the Fruit Jam's board-only SRAM (`board_ram`:
    /// zeroes it; once per start). GPIO 47 is the PSRAM's chip select: the QMI's (`psram::init`), so no part has it.
    pub fn new(p: embassy_rp::Peripherals) -> Board {
        let ram = FruitJamRam::claim(&p);
        Board {
            core1: p.CORE1,
            display: DisplayParts(p.DMA_CH2, p.DMA_CH3),
            led: LedParts(p.PIN_29),
            net: NetPins {
                spi: p.SPI1,
                sck: p.PIN_30,
                mosi: p.PIN_31,
                miso: p.PIN_28,
                cs: p.PIN_46,
                busy: p.PIN_3,
            },
            reset: ResetPin(p.PIN_22),
            pio2: Pio2Parts(p.PIO2, p.DMA_CH1, p.PIN_32),
            audio: AudioParts {
                pio: p.PIO0,
                dma: p.DMA_CH0,
                data: p.PIN_24,
                bclk: p.PIN_26,
                lrclk: p.PIN_27,
            },
            codec: CodecParts(p.I2C0, p.PIN_21, p.PIN_20),
            jack: JackPin(p.PIN_23),
            usb: UsbParts(p.USB),
            sd: SdParts {
                spi: p.SPI0,
                sck: p.PIN_34,
                mosi: p.PIN_35,
                miso: p.PIN_36,
                detect: p.PIN_33,
                cs: p.PIN_39,
                dma_data: p.DMA_CH4,
                dma_ctrl: p.DMA_CH5,
                ram,
            },
            buttons: ButtonParts(p.PIN_0, p.PIN_4, p.PIN_5),
            usb_host: UsbHostParts {
                pio: p.PIO1,
                dp: p.PIN_1,
                dm: p.PIN_2,
                vbus: p.PIN_11,
            },
            ram,
        }
    }
}

/// The display's DMA channels.
pub struct DisplayParts(Peri<'static, DMA_CH2>, Peri<'static, DMA_CH3>);

impl DisplayParts {
    /// Starts the scan-out (`dvi::start`; core 0, after the cycle counter is on): false if this clock setting has
    /// no display.
    pub fn start(self) -> bool {
        dvi::start(self.0, self.1)
    }
}

/// The status LED's pin.
pub struct LedParts(Peri<'static, PIN_29>);

impl LedParts {
    /// The LED, off.
    pub fn start(self) -> Led {
        ActiveLowLed(Output::new(self.0, Level::High))
    }
}

/// The ESP32-C6's pins.
pub struct NetPins {
    spi: Peri<'static, SPI1>,
    sck: Peri<'static, PIN_30>,
    mosi: Peri<'static, PIN_31>,
    miso: Peri<'static, PIN_28>,
    cs: Peri<'static, PIN_46>,
    busy: Peri<'static, PIN_3>,
}

impl NetPins {
    /// Its chip select high, before [`ResetPin::release`] ends its reset: nina-fw reads it at start-up and starts
    /// Bluetooth (HCI on the UART, BUSY held low) instead of Wi-Fi if it reads low (the pad's reset pull-down).
    /// Seen on the board: `wifi` never got an answer.
    pub fn hold_cs(self) -> NetCs {
        NetCs {
            cs: Output::new(self.cs, Level::High),
            spi: self.spi,
            sck: self.sck,
            mosi: self.mosi,
            miso: self.miso,
            busy: self.busy,
        }
    }
}

/// The ESP32-C6 with its chip select held high.
pub struct NetCs {
    cs: Output<'static>,
    spi: Peri<'static, SPI1>,
    sck: Peri<'static, PIN_30>,
    mosi: Peri<'static, PIN_31>,
    miso: Peri<'static, PIN_28>,
    busy: Peri<'static, PIN_3>,
}

impl NetCs {
    /// Its SPI and BUSY (pulled up) set up, for the Wi-Fi task.
    pub fn connect(self) -> NetParts {
        NetParts {
            spi: Spi::new_blocking(self.spi, self.sck, self.mosi, self.miso, airlift::spi_config()),
            cs: self.cs,
            busy: Input::new(self.busy, Pull::Up),
        }
    }
}

/// The ESP32-C6's bus, ready for its driver.
pub struct NetParts {
    spi: airlift::Bus,
    cs: Output<'static>,
    busy: Input<'static>,
}

impl NetParts {
    /// The driver (talks to nothing until called; built in the Wi-Fi task, its buffers in that task's future).
    pub fn start(self) -> Net {
        airlift::Airlift::new(self.spi, self.cs, self.busy, "GPIO 3")
    }
}

/// GPIO 22: the reset of both the codec and the ESP32-C6.
pub struct ResetPin(Peri<'static, PIN_22>);

impl ResetPin {
    /// Brings the codec and the ESP32-C6 out of reset (low 10 ms, then high, 10 ms). Keep the result: the pin stays
    /// driven high (never pulsed again).
    pub async fn release(self) -> Output<'static> {
        let mut reset = Output::new(self.0, Level::Low);
        Timer::after_millis(10).await;
        reset.set_high();
        Timer::after_millis(10).await;
        reset
    }
}

/// PIO2 (GPIO32 needs the PIO's GPIO window 16–47; HARDWARE.md): the NeoPixels on SM0 with DMA 1, the 4-bit SD
/// bus on SM1 and SM2.
pub struct Pio2Parts(Peri<'static, PIO2>, Peri<'static, DMA_CH1>, Peri<'static, PIN_32>);

/// PIO2's part for the SD bus.
pub struct SdPio {
    common: Common<'static, PIO2>,
    sm1: StateMachine<'static, PIO2, 1>,
    sm2: StateMachine<'static, PIO2, 2>,
}

impl Pio2Parts {
    /// The NeoPixels (dark until written) and the SD bus's share of PIO2.
    pub fn start(self) -> (Pixels, SdPio) {
        let Pio {
            mut common,
            sm0,
            sm1,
            sm2,
            ..
        } = Pio::new(self.0, Irqs);
        let program = PioWs2812Program::new(&mut common);
        let pixels = NeoPixels(PioWs2812::new(&mut common, sm0, self.1, Irqs, self.2, &program));
        (pixels, SdPio { common, sm1, sm2 })
    }
}

/// The I2S output's PIO, DMA channel and pins.
pub struct AudioParts {
    pio: Peri<'static, PIO0>,
    dma: Peri<'static, DMA_CH0>,
    data: Peri<'static, PIN_24>,
    bclk: Peri<'static, PIN_26>,
    lrclk: Peri<'static, PIN_27>,
}

impl AudioParts {
    /// Starts I2S (on core 1, which writes it): the clocks run from here on (the codec's PLL needs BCLK).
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

/// The codec's I2C: I2C0, SCL GPIO 21, SDA GPIO 20.
pub struct CodecParts(Peri<'static, I2C0>, Peri<'static, PIN_21>, Peri<'static, PIN_20>);

impl CodecParts {
    /// The codec's driver (with the speaker amplifier); set it up with its stages.
    pub fn start(self) -> Codec {
        let i2c = I2c::new_async(self.0, self.1, self.2, Irqs, i2c::Config::default());
        tlv320::Codec::new(i2c, true)
    }
}

/// The headphone jack's interrupt from the codec.
pub struct JackPin(Peri<'static, PIN_23>);

impl JackPin {
    pub fn start(self) -> JackIrq {
        Input::new(self.0, Pull::None)
    }
}

/// The USB-C socket.
pub struct UsbParts(Peri<'static, USB>);

impl UsbParts {
    /// The USB-C socket alone, for the `auto` image's unknown board (no board's SRAM claimed: `board_ram`).
    #[cfg(feature = "auto")]
    pub fn only(p: embassy_rp::Peripherals) -> UsbParts {
        UsbParts(p.USB)
    }

    pub fn start(self) -> UsbDriver {
        Driver::new(self.0, Irqs)
    }
}

/// The microSD slot: SPI0 on GPIO 34–36 (the 4-bit bus's fallback), card detect GPIO 33, chip select GPIO 39, and
/// DMA 4 and 5 for the 4-bit bus.
pub struct SdParts {
    spi: Peri<'static, SPI0>,
    sck: Peri<'static, PIN_34>,
    mosi: Peri<'static, PIN_35>,
    miso: Peri<'static, PIN_36>,
    detect: Peri<'static, PIN_33>,
    cs: Peri<'static, PIN_39>,
    dma_data: Peri<'static, DMA_CH4>,
    dma_ctrl: Peri<'static, DMA_CH5>,
    ram: FruitJamRam,
}

/// The card's parts for the SD task, in its start-up order.
pub struct SdBus {
    pub spi: SdSpi,
    pub detect: sdio::CardDetect<'static>,
    pub sdio: sdio::SdioCard,
    pub cs: SdCs,
}

/// The card's chip select, driven.
pub type SdChipSelect = Output<'static>;

/// The card's chip select, not driven yet.
pub struct SdCs(Peri<'static, PIN_39>);

impl SdCs {
    /// High (no card selected).
    pub fn start(self) -> SdChipSelect {
        Output::new(self.0, Level::High)
    }
}

impl SdParts {
    /// SPI0 at the start-up clock; the same pins as the 4-bit bus on PIO2 SM1/SM2 and DMA 4/5 (PLAN M8.21; `sd.rs`
    /// tries it first and falls back to SPI). Card detect is set up before the 4-bit bus: every card access reads it.
    pub fn start(self, pio: SdPio) -> SdBus {
        let mut config = embassy_rp::spi::Config::default();
        config.frequency = sd::INIT_HZ;
        let spi = Spi::new_blocking(self.spi, self.sck, self.mosi, self.miso, config);
        let detect = sdio::CardDetect::new(self.detect);
        let sdio = sdio::SdioCard::new(sdio::PioSdBus::new(
            pio.common,
            pio.sm1,
            pio.sm2,
            self.dma_data,
            self.dma_ctrl,
            self.ram,
        ));
        SdBus {
            spi,
            detect,
            sdio,
            cs: SdCs(self.cs),
        }
    }
}

/// The buttons' pins.
pub struct ButtonParts(Peri<'static, PIN_0>, Peri<'static, PIN_4>, Peri<'static, PIN_5>);

impl ButtonParts {
    /// The buttons (pulled up, active low).
    pub fn start(self) -> Buttons {
        GpioButtons::new([
            Input::new(self.0, Pull::Up),
            Input::new(self.1, Pull::Up),
            Input::new(self.2, Pull::Up),
        ])
    }
}

/// The USB-A sockets: the PIO USB host on PIO1 (GPIO 1/2; no DMA), their 5 V on GPIO 11.
pub struct UsbHostParts {
    pio: Peri<'static, PIO1>,
    dp: Peri<'static, PIN_1>,
    dm: Peri<'static, PIN_2>,
    vbus: Peri<'static, PIN_11>,
}

impl UsbHostParts {
    /// Switches the sockets' 5 V on (for good) and makes the bus.
    #[inline(always)]
    pub fn start(self) -> UsbHostBus {
        core::mem::forget(Output::new(self.vbus, Level::High));
        rp_pio_usb_host::Bus::new(self.pio, self.dp, self.dm, Irqs, rp_pio_usb_host::Pulldown::Internal)
    }
}

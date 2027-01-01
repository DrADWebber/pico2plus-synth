# Hardware notes

The boards pico2plus-synth runs on: pins, chips, set-up values and traps. First the **Adafruit Fruit Jam** (product
6200), then the **Pimoroni boards and packs**. Facts come from the makers' documents, CircuitPython's board
definitions and our own measurements. Tags like [S2] are in "Sources" at the end.

# Adafruit Fruit Jam

## Chip and memory

| Item | Value |
|---|---|
| MCU | **RP2350B** (QFN-80, 48 GPIOs), dual Cortex-M33 with single-precision FPU and DSP instructions, rated 150 MHz (we run it at 192 MHz, 1.15 V: D-13). Rust target `thumbv8m.main-none-eabihf`. |
| Chip revision | Early boards: A2. Boards from Oct 2025: A4. A2 has erratum **E9**: high-impedance inputs and internal pull-*downs* can read wrong, so use external pull-downs of 8.2 kΩ or less. Our inputs use pull-*ups*, which E9 doesn't affect. |
| SRAM | 520 KB (10 banks). |
| Flash | 16 MB QSPI (W25Q128), run in place (XIP) with a 16 KB cache shared with the PSRAM. At 192 MHz it runs at 64 MHz. |
| PSRAM | 8 MB QSPI on the XIP interface, chip select 1 on **GPIO47**: an APS6404L (read-ID: manufacturer 0x0D, KGD 0x5D). Set up by `firmware/src/psram.rs`; mapped at 0x11000000 (cached) and 0x15000000 (uncached). Uncached: ~27 MB/s write, ~23 MB/s read (QMI clock 96 MHz). |
| Debug | SWD on a 3-pin JST SH (SWCLK, GND, SWDIO). Optional. |

## Audio: TLV320DAC3100

Stereo DAC with headphone amplifier and mono class-D speaker amplifier. **No ADC, so no audio input.** Driver:
`firmware/src/drivers/tlv320.rs`.

| Signal | GPIO | Notes |
|---|---|---|
| I2S data (MCU → DAC) | 24 | |
| MCLK | 25 | Not used: the codec's PLL runs from BCLK. |
| BCLK | 26 | |
| WS / LRCLK | 27 | BCLK pin + 1, as the PIO I2S program needs. |
| Interrupt | 23 | The codec's GPIO1. **Shared with the ESP32-C6's BOOT/IRQ** (10 kΩ pull-up). |
| Reset | 22 | Active low. **Shared with the ESP32-C6's reset.** |
| I2C control | 20 (SDA), 21 (SCL) | I2C0, also the STEMMA QT connector. |
| I2C address | 0x18 | 7-bit. |

**Clocks.** 16-bit stereo at 48 kHz gives BCLK = 1.536 MHz. The codec's PLL: P = 1, R = 2, J = 34 → 104.448 MHz; then
NDAC 17, MDAC 1, DOSR 128. The I2S clocks must already run when the codec is set up.

**Outputs.** A 3.5 mm stereo headphone jack (down to 16 Ω), and a 4–8 Ω speaker on a JST connector. The speaker is mono
and takes the **left** DAC channel only. The amplifier register must be written whole (0x86).

**Jack detection** works with plain 3-pole headphones, but needs two settings that are easy to miss:
1. MICBIAS forced on: **page 1, 0x2E = 0x0B** (AVDD, and "on even with no headset").
2. The delay timer's clock from the codec's internal oscillator: **page 3, 0x10 = 0x01**. Its default is MCLK, which
   the Fruit Jam doesn't supply, so the debounce timer would never run.

Then **page 0, 0x43 = 0x80** turns detection on (16 ms debounce), and bits D6–D5 of 0x43 give the state: 00 empty, else
headphones (with or without a mic; which one depends on how the plug sits). The jack's RING is the codec's VOL/MICDET
pin, pulled up to MICBIAS by 2.2 kΩ, and a plug's sleeve grounds it [H1]. No RP2350 GPIO reads the jack. An interrupt on
GPIO23 is possible (0x30 = 0xC0, 0x33 = 0x14: a ~2 ms pulse), but polling 0x43 is simpler, and the firmware does that.
The speaker follows the jack (console `spk auto`, the default). The console's `codec P R [V]` reads or writes a register
(hex).

**Trap: the codec and the ESP32-C6 share one reset (GPIO22).** Resetting the C6 wipes the codec's set-up. So the
firmware resets both only at start-up, before it sets up the codec, and never again.

**A silent codec.** After a reset in the middle of an I2C transfer the codec can hold SDA low and not answer. The board
probe frees the bus (up to 9 clocks and a STOP), and if the codec is still silent it pulses GPIO22. The pulse is proven
on the board.

## USB

| Item | Value |
|---|---|
| USB-C | The RP2350's **native USB** controller: power, UF2 bootloader, and our USB device (MIDI, serial console, USB drive; id 1209:0001, the same on every board). |
| USB-A host ports | Two sockets behind a **CH334F hub** (its third port is on the header), on **GPIO1 (D+) and GPIO2 (D−)**. These are ordinary GPIOs, so host mode is **bit-banged with PIO**. |
| Host 5 V | GPIO11, **active high**. |

PIO USB needs a system clock that is a multiple of 12 MHz and at least 96 MHz, and a whole PIO block (D-14).

What to know about the hub (D-19):
- Every USB-A device sits behind it, so low-speed keyboards need the PRE protocol.
- It drops parts of low-speed replies now and then: 0.1–0.6 % of polls arrive garbled. They are retried in the next
  frame.
- It suspends a port after 3 ms without a SOF, and the device doesn't come back without a bus reset. A flash erase keeps
  core 0's interrupts off for ~45 ms, so the keyboard is reset after each save and is ready again in about half a
  second.
- The board detection can't rely on the hub's pulls: GPIO1/2 read pulled down on a cold start, but floating after a warm
  restart (SPEC §15.9).

## Display

HDMI connector driven by the **HSTX** peripheral (DVI signalling):
CK− 12, CK+ 13, D0− 14, D0+ 15, D1− 16, D1+ 17, D2− 18, D2+ 19.

640 × 480 at 60 Hz needs the HSTX clock at 126 MHz, so PLL_USB runs at 126 MHz, and USB and the ADC take
PLL_SYS / 4 = 48 MHz (D-18).

## Storage

The microSD slot's pins carry the native 4-bit SD bus (D-22, SPEC §14.11) and SPI mode:

| SD bus | SPI mode | GPIO |
|---|---|---|
| CLK | SCK | 34 |
| CMD | MOSI | 35 |
| DAT0 | MISO | 36 |
| DAT1 | (unused) | 37 |
| DAT2 | (unused) | 38 |
| DAT3 | CS | 39 |
| Card detect | | 33 |

- DAT0–DAT3 are consecutive, as a PIO `in pins, 4` / `out pins, 4` needs. All the pins are above 31, so their PIO block
  must use the GPIO window 16–47 (below).
- The bus runs at 48 MHz high speed.
- **Card detect** (GPIO33, with a pull-up) reads **high with a card in** and low without one. Adafruit's Learn guide
  says GPIO34, which is a typo.
- The slot has no power switch: a card put into SPI mode stays in it until it is pulled.

## Buttons and lights

| Item | GPIO | Notes |
|---|---|---|
| Button 1 | 0 | Also the BOOT button (hold at reset for the UF2 drive). Active low, needs a pull-up. |
| Button 2 | 4 | Active low, pull-up. |
| Button 3 | 5 | Active low, pull-up. |
| NeoPixels | 32 | 5 pixels, WS2812-style, 3.3 V. Driven by PIO. |
| Red LED | 29 | On when driven **low**. Shared with the IR receiver input. The Morse light. |

## Wi-Fi: the ESP32-C6

It runs Adafruit's **nina-fw (AirLift)** [W3][W4]; 3.1.0 is the version tested. Driver:
`firmware/src/drivers/airlift.rs`; the protocol is in `synth-core/src/net/airlift.rs` and `airlift_cmd.rs`.

| Signal | GPIO |
|---|---|
| SPI1 | SCK 30, MOSI 31, MISO 28 (the header's SPI too) |
| CS | 46 |
| BUSY/ACK | 3, pulled up (a missing C6 reads busy and times out) |
| GPIO0/IRQ | 23 (also the codec's interrupt) |
| Reset | 22 (shared with the codec) |
| UART | TX 8, RX 9 [W1][W2] |

- **Trap: CS must be high before the shared reset is released.** nina-fw reads CS at start-up and starts Bluetooth
  instead of Wi-Fi if it is low; BUSY then stays low.
- **Each command:** wait for BUSY low (≤ 10 s), CS low, wait for BUSY high (≤ 1 s), then send the frame. SPI 8 MHz, mode
  0 [W5].
- **Request:** `E0 cmd n {len bytes}… EE`, padded to 4 bytes. Lengths are 1 byte, but 2 bytes big-endian for
  0x44/0x45/0x46. **Reply:** `E0 cmd|80 n … EE`; an unknown command gives `EF 00 EE`.
- **Byte order:** 0x45's maximum and the `u16` replies of 0x2B and 0x44 are **little-endian**; request ports and 0x3A's
  port are big-endian.
- **Sizes:** buffers of 4092 bytes each way (one send ≤ 4083 data bytes, one read ≤ 4086). nina-fw doesn't check the
  length of an SSID (33), a passphrase (65) or 0x45's maximum, so our codec does.
- A scan (0x27) is synchronous: BUSY for seconds. A failed connect replies with 0 parameters. Status is `WL_STOPPED`
  (254) until the station starts, which means "not joined".
- **Throughput:** the TCP receive window is ~4.3 KB, so a stream gets at most one window per round trip: ~30 KB/s from a
  server 143 ms away. Radio at 128 kbps plays; 256 and 320 kbps from far servers may rebuffer. Wi-Fi power save (nina-fw's
  default) cut that to ~20 KB/s, so the driver turns it off after each join (`setPowerMode` 0x17, parameter 0).

## Other pins

| Item | Pins | Notes |
|---|---|---|
| STEMMA QT / I2C0 | SDA 20, SCL 21 | Shared with the codec's control. |
| Analog | A0 = 40 (JST-PH only), A1–A5 = 41–45 | Free: could take knobs. |
| Header | D6 6, D7 7, TX 8, RX 9, D10 10, SCK 30, MISO 28, MOSI 31, SDA 20, SCL 21 | A UART on 8/9 could carry DIN MIDI (MID-7), but is shared with the C6. |

## Pin use plan

`firmware/src/boards/fruitjam.rs` is the code's version of this table.

| Function | GPIOs | Peripheral |
|---|---|---|
| I2S out | 24, 26, 27 | PIO0 SM0, DMA 0 |
| Codec control | 20, 21, reset 22 | I2C0 |
| NeoPixels | 32 | PIO2 SM0, DMA 1 |
| microSD | 34–39, detect 33 | PIO2 SM1 and SM2, DMA 4 and 5; SPI0 as the fallback (D-22) |
| USB host (keyboard) | 1, 2, power 11 | PIO1, the whole block (D-19) |
| DVI | 12–19 | HSTX, DMA 2 and 3 (D-18) |
| Wi-Fi (C6) | 28, 30, 31, 46, 3 | SPI1 |
| Buttons | 0, 4, 5 | GPIO input with pull-up |
| Morse (red LED) | 29 | GPIO |

**Trap: a PIO block sees GPIO 0–31 or GPIO 16–47, not both** (RP2350B `GPIOBASE`), and embassy-rp sets the window for the
whole block from the last state machine configured. So a pin ≥ 32 can't share a block with a pin < 16, and in practice
such pins get their own block. With the I2S pins configured after it on PIO0, the NeoPixels kept only their first
write.

# Pimoroni boards and packs

Two boards and two packs on a Pico Omnibus (D-25). **Tested: the Plus 2 W with both packs.** The plain Plus 2, and the
Audio Pack without the GFX Pack, are built for but untested.

**One hardware change is needed with both packs:** the Audio Pack and the GFX Pack clash on GP9. Put Kapton tape over
**GP9 (pin 12) in the GFX Pack's slot** (section 4).

### 1a. Pimoroni Pico Plus 2 (PIM724)

| Item | Value | Src |
|---|---|---|
| MCU | **RP2350B** (QFN-80, 48 GPIO). pico-sdk: `PICO_RP2350A 0`. Boards sold in 2026 have **A2** silicon (erratum E9, above) | [S1][S2][P1] |
| Flash | 16 MB W25Q128JVPIQ (QSPI, XIP) | [S2][P1] |
| PSRAM | 8 MB **APS6404L-3SQR-ZR**, QMI CS1 on **GPIO47** (100 k pull-up). Schematic note: PSRAM CS can be GP0, GP8, GP19 or GP47 (the QMI CS1-capable pins) | [S2][P1] |
| User LED | **GPIO25**, active high (470 R, green) | [S2][P1] |
| BOOT/USER button | **GPIO45**, active low, readable as GPIO (`PIMORONI_PICO_PLUS2_USER_SW_PIN 45`). 10 k pull-up on board. **Also pulls the flash's CS low through a diode** (for BOOTSEL), so never drive this pin from code in flash: only the start-up probe does, from SRAM. Reading it is safe: pressing it while the PSRAM is busy does no harm (stress-tested) | [S1][S2][S3] |
| RESET button | to RUN | [S2] |
| USB | USB-C (native RP2350 USB) | [S3] |
| VBUS sense | GPIO24 (10k/10k divider) | [S1][S2] |
| VSYS sense | GPIO43 / ADC3 (via FET-switched divider) | [S1][S2] |
| Qw/ST (I2C) | JST-SH 4: **SDA GPIO4, SCL GPIO5** (I2C0), shared with header pins GP4/GP5 | [S1][S2] |
| SP/CE (JST-SH 8) | GPIO32 = UART_TX/DC/MISO (SPI0 RX), GPIO33 = UART_RX/CS (SPI0 CSn), GPIO34 = NETLIGHT/SCK (SPI0 SCK), GPIO35 = RESET/MOSI (SPI0 TX), GPIO36 = PWRKEY/BL; plus 3V3, VSYS(5V), GND. pico-sdk default SPI = SPI0 on these pins | [S1][S2][P1] |
| Debug | JST-SH 3 (SWCLK, GND, SWDIO) | [S2] |
| Header (Pico-compatible 40 pin) | GP0-GP22, GP26, GP27, GP28 exactly as a Pico, plus VBUS, VSYS, 3V3, 3V3_EN, ADC_VREF, RUN, GND. Header GP26/27/28 are **also** tied through 1 k resistors to **GPIO40/41/42** (ADC0-2 of the B package), because on RP2350B GPIO26-29 are not ADC pins. Not on header: GPIO23, 24, 25, 29-47 | [S2][P1] |
| Free internal GPIO (inference) | GPIO23, 29, 30, 31, 37, 38, 39, 44, 46 appear unconnected on the schematic | [S2] |

### 1b. Pimoroni Pico Plus 2 W (PIM726)

Same as Pico Plus 2 (RP2350B, 16 MB flash, 8 MB APS6404L on **GPIO47**, BOOT/USER **GPIO45** active low,
Qw/ST GPIO4/5, USB-C, VSYS sense GPIO43, same header and GP26-28 to GPIO40-42 1 k links) **except**:

| Item | Value | Src |
|---|---|---|
| Wireless | Raspberry Pi **RM2** module (contains CYW43439) | [S4][S5][P2] |
| WL_ON (REG_ON) | **GPIO23** | [S4][S5] |
| WL_D (gSPI data in/out + IRQ, shared) | **GPIO24** (470 R to DO, 10 k to IRQ) | [S4][S5] |
| WL_CS | **GPIO25** | [S4][S5] |
| WL_CLK | **GPIO29** | [S4][S5] |
| User LED | on **RM2 WL_GPIO0** (not an RP2350 GPIO) | [S4][S5][P2] |
| VBUS sense | on **RM2 WL_GPIO2** (`CYW43_WL_GPIO_VBUS_PIN 2`), not GPIO24 | [S4][S5] |
| SP/CE connector | **None** on the W (pinout lists only Qw/ST and Debug). GPIO32-36 unconnected. pico-sdk default SPI moves to SPI0 on GP16/17/18/19 | [S4][S5][P2] |

The wireless pins are identical to the Raspberry Pi Pico 2 W (23/24/25/29).
**Embassy:** `cyw43` + `cyw43-pio` support it: embassy's `examples/rp235x/src/bin/blinky_wifi.rs` (Pico 2 W)
uses `PIN_23` (power), `PIN_25` (CS), `PIN_24` (DIO), `PIN_29` (CLK) with `PioSpi` and
`cyw43_pio::RM2_CLOCK_DIVIDER` (the RM2 needs a slower clock than the default divider). For the Plus 2 W build
`embassy-rp` with feature **`rp235xb`** (not the example's default `rp235xa`) [E1]. It works on the board: at 192 MHz,
`RM2_CLOCK_DIVIDER` gives a 64 MHz PIO clock. The chip's test register answers on the second read.
PSRAM in embassy: `embassy_rp::psram::Psram` (APS6404L driver, 8 MB default) with
`qmi_cs1::QmiCs1::new(p.QMI_CS1, p.PIN_47)`; `PIN_47` is a QMI CS1 pin only under `rp235xb`. [E2][E3]
Oddity: the pico-sdk W header defines `CYW43_USES_VSYS_PIN 1` with `PICO_VSYS_PIN 43`, but the schematic shows
GPIO43 is not shared with the RM2; probably copied from the Pico 2 W (where GPIO29 is shared). Harmless.

### 2. Pico Audio Pack (PIM544)

The board's silkscreen says "Pimoroni Pico Audio"; it is sold as "Pico Audio Pack (Line-Out and Phones Amp)".

| Item | Value | Src |
|---|---|---|
| DAC | **TI PCM5100A** (stereo, 32-bit, I2S) | [S6][P3] |
| Headphone amp | **PAM8908JER** (schematic footprint "PAM8901/8908"), gain switch S1 (-6/0/+3/+6 dB) | [S6][P3] |
| I2S DATA (DIN) | **GP9** (56 R series) | [S6][P3][S7] |
| I2S BCLK (BCK) | **GP10** | [S6][P3][S7] |
| I2S LRCLK (LRCK) | **GP11** (= BCLK + 1, the pico-extras `clock_pin_base` convention) | [S6][P3] |
| MUTE | **GP22** -> PCM5100A **XSMT** and PAM8908 **EN**. **Active low**: high = playing, low = DAC soft-mute + headphone amp off. 10 k pull-up to 3V3 on the pack, so floating = unmuted. Drive it high explicitly. | [S6] |
| System clock | PCM5100A SCK pin tied to GND: no MCLK, DAC derives clocks from BCK with its internal PLL (3-wire I2S) | [S6] |
| Format / filter | FMT = GND (I2S), FLT = GND (normal latency FIR), DEMP = GND (de-emphasis off) | [S6] |
| Other pins | None. Power: 3V3 from on-pack AP7333-33 LDO fed from VSYS; amp from VSYS | [S6] |
| Sample rates | PCM5100A family: 8 kHz to 384 kHz. In BCK-PLL mode TI requires BCK = 32, 48 or 64 x fs, so 16-bit stereo (32 fs) and 32-bit slots (64 fs) at 48 kHz are both fine. We use 32 fs, and it works. Pimoroni example uses pico-extras `audio_i2s` (PIO) on data 9 / clock base 10 | [P4][S7] |

### 3. Pico GFX Pack (PIM656, not PIM674)

| Item | Value | Src |
|---|---|---|
| Display | 2.15" 128x64 mono LCD; Pimoroni drive it with their **ST7567** driver (`drivers/st7567`, SPI, 10 MHz default). Schematic shows only a 10-way FPC, not the controller name | [S8][S9][P5] |
| SPI | **SPI0**: SCK **GP18**, MOSI **GP19**, no MISO | [S8][S9][S10] |
| CS | **GP17** (driven as GPIO) | [S8][S9] |
| DC (A0) | **GP20** | [S8][S9] |
| RESET | **GP21** (active low, 1 k / pull-up on pack, inference) | [S8][S9] |
| Backlight | RGBW, each channel via an AP2502 LED driver whose EN is driven by the Pico, **active high**, PWM-able: **R GP6, G GP7, B GP8, W GP9**. Each EN line has a **10 nF capacitor to GND** (the firmware's probe finds the pack by its slow rise: 225–237 µs measured). Pimoroni PWM the W channel as the "backlight" pin (`bl = 9`) and use R/G/B as an RGBLED | [S8][S9][S10] |
| Buttons | **A GP12, B GP13, C GP14, D GP15, E GP22**. Switch to GND, **active low**, no pull resistors on the pack: enable internal pull-ups (Pimoroni `Button` default = ACTIVE_LOW + `gpio_pull_up`) | [S8][S9][S11] |
| Reset button | to RUN | [S8] |
| Qw/ST | I2C SDA **GP4**, SCL **GP5** | [S8][S12] |
| Mechanical | Widest pack: fits only the **left** slot of a Pico Omnibus | [P5] |

### 4. Pico Omnibus (Dual Expander, PIM556)

One female landing area for the Pico and **two** landing areas of (mirrored, labelled) **male** headers for packs.
All 40 pins are wired straight through in parallel to both slots; the product page lists no jumpers and no pin
remapping and says "You'll need to check for data pin conflicts when using multiple Pico add-ons". No schematic is
published on the product page (**no jumpers/remapping: confirmed by page text only**). [P6]

So Audio Pack + GFX Pack on an Omnibus sees every pin of both packs on the same GPIOs:

| GPIO | Audio Pack | GFX Pack | Conflict |
|---|---|---|---|
| GP4 / GP5 | - | Qw/ST I2C | no (also the Plus 2 Qw/ST bus, same I2C0) |
| GP6 / GP7 / GP8 | - | Backlight R / G / B | no |
| **GP9** | **I2S DATA** | **Backlight W (AP2502 EN + 10 nF to GND)** | **YES, hard** |
| GP10 / GP11 | I2S BCLK / LRCLK | - | no |
| GP12-GP15 | - | Buttons A-D | no |
| GP17 / 18 / 19 / 20 / 21 | - | LCD CS / SCK / MOSI / DC / RESET | no |
| **GP22** | **MUTE (XSMT + amp EN, 10 k pull-up)** | **Button E (to GND)** | **YES** |

- **GP9:** I2S data would also switch the white backlight, and the 10 nF on its EN line, behind the Audio Pack's 56 R,
  slows the data edges far beyond a bit period (BCLK is 1.5 MHz), so the audio would be corrupt. Software can't fix it.
  **Isolate GP9 on the GFX Pack** (tape over pin 12 in its slot, or a cut pin or trace). The white backlight is lost;
  RGB still works.
- **GP22:** pressing E shorts MUTE to GND, which mutes the DAC and turns off the headphone amp. Never drive GP22 high
  (pressing E would short it). The firmware leaves it an input (the Audio Pack's 10 k pull-up keeps it unmuted) and
  reads button E from it, so **the audio is muted while E is held**. Tape over GP22 (pin 29) in one slot would avoid
  that, at the price of button E.
- Both packs use only 3V3/VSYS/VBUS/GND for power; no power conflicts found.

### 5. Pico Plus 2 W wireless pins vs the packs

RM2 uses GPIO23, 24, 25, 29, all internal (not on the 40-pin header). The Audio Pack (GP9, 10, 11, 22) and GFX
Pack (GP4-9, 12-15, 17-22) use none of them: **no conflict**. Same for PSRAM CS GPIO47, BOOT/USER GPIO45, and
(non-W) SP/CE GPIO32-36. Note for the non-W Plus 2: GPIO25 is the LED and GPIO24 VBUS sense, also not on the header.

### 6. What the firmware uses

`firmware/src/boards/pico_plus2.rs`, with the tape of section 4:

| Part | Pins | Peripheral | Driver |
|---|---|---|---|
| Audio Pack I2S (16-bit, BCK = 32 × fs = 1.536 MHz, no MCLK) | GP9 data, GP10 BCK, GP11 LRCK | PIO0 SM0, DMA 0 | `i2s_pio.rs` |
| Audio Pack MUTE | GP22: driven low to mute (start-up, until I2S runs), else an input (the pack's 10 k pull-up) | GPIO | `pcm5100.rs` |
| GFX Pack LCD (ST7567, 10 MHz, write-only) | GP17 CS, GP18 SCK, GP19 MOSI, GP20 DC, GP21 RESET | SPI0 | `st7567.rs` |
| GFX Pack backlight R, G, B (on/off per channel; the Morse light on a plain Plus 2, SPEC §15.6) | GP6, GP7, GP8 | GPIO | `rgb_led.rs` |
| GFX Pack buttons A–D (internal pull-ups), E | GP12–15; E read from GP22 | GPIO | `buttons.rs` (`SioButtons`) |
| BOOT button (E's jobs without the mute, or the one button without the GFX Pack: SPEC §15.5) | GPIO45 | GPIO | `buttons.rs` (`SioButtons`, sixth) |
| CYW43439 (W), started at power-up for its LED (D-29); joins only on demand | GPIO23 WL_ON, 24 DATA, 25 CS, 29 CLK | PIO1 SM0, DMA 1 (`RM2_CLOCK_DIVIDER`: 192 MHz / 3) | `cyw43_net.rs` |
| Plus 2 W LED (RM2 WL_GPIO0): the Morse light | through the CYW43439 (`Control::gpio_set(0, on)`) | the chip's `Control`, shared | `cyw43_net.rs` (`Cyw43Led`) |
| PSRAM | GPIO47 | QMI CS1 | `psram.rs` |
| Plus 2 (no W) LED, active high: the Morse light without the GFX Pack (`auto` image only) | GPIO25 | GPIO | `gpio_led.rs` (`ActiveHighLed`) |

Unused: the Plus 2's VBUS sense (GPIO24), the white backlight (GP9, taped), Qw/ST (GP4/5).

# Sources

- [S1] pico-sdk board header `pimoroni_pico_plus2_rp2350.h`: https://github.com/raspberrypi/pico-sdk/blob/master/src/boards/include/boards/pimoroni_pico_plus2_rp2350.h
- [S2] Pico Plus 2 schematic: https://cdn.shopify.com/s/files/1/0174/1800/files/Pimoroni_Pico_Plus_2_Schematic.pdf?v=1724926880
- [P1] Pico Plus 2 pinout: https://cdn.shopify.com/s/files/1/0174/1800/files/ppico_plus_2_pinout_diagram.pdf?v=1723557334
- [S3] Pico Plus 2 product page: https://shop.pimoroni.com/products/pimoroni-pico-plus-2
- [S4] pico-sdk board header `pimoroni_pico_plus2_w_rp2350.h`: https://github.com/raspberrypi/pico-sdk/blob/master/src/boards/include/boards/pimoroni_pico_plus2_w_rp2350.h
- [S5] Pico Plus 2 W schematic: https://cdn.shopify.com/s/files/1/0174/1800/files/Pimoroni_Pico_Plus_2_W_Schematic.pdf?v=1727350279
- [P2] Pico Plus 2 W pinout: https://cdn.shopify.com/s/files/1/0174/1800/files/ppico_plus_2_w_pinout_diagram.pdf?v=1727346378 ; product page https://shop.pimoroni.com/products/pimoroni-pico-plus-2-w
- [S6] Pico Audio Pack schematic: https://cdn.shopify.com/s/files/1/0174/1800/files/pico_audio_pack_schematic.pdf?v=1647429199
- [P3] Pico Audio Pack product page: https://shop.pimoroni.com/products/pico-audio-pack (CircuitPython `I2SOut(board.GP10, board.GP11, board.GP9)`; C: data 9, clock base 10)
- [P4] PCM5100A datasheet (Pimoroni mirror): https://cdn.shopify.com/s/files/1/0174/1800/files/pcm5100a_617130f1-79f1-45ac-96bc-a3752b4afa59.pdf?v=1611151321
- [S7] pimoroni-pico `examples/pico_audio/demo.cpp` (`PICO_AUDIO_PACK_I2S_DATA 9`, `_BCLK 10`): https://github.com/pimoroni/pimoroni-pico/blob/main/examples/pico_audio/demo.cpp
- [S8] GFX Pack schematic: https://cdn.shopify.com/s/files/1/0174/1800/files/GFX_pack_schematic.pdf?v=1668443908
- [S9] pimoroni-pico `libraries/gfx_pack/gfx_pack.hpp` (pins `{spi0, cs 17, sck 18, mosi 19, miso unused, dc 20, bl 9}`, buttons 12-15, 22, BL 6/7/8/9): https://github.com/pimoroni/pimoroni-pico/blob/main/libraries/gfx_pack/gfx_pack.hpp ; ST7567 driver (reset pin default 21, PWM backlight): https://github.com/pimoroni/pimoroni-pico/blob/main/drivers/st7567/st7567.hpp
- [S10] MicroPython PicoGraphics `DISPLAY_GFX_PACK` bus: https://github.com/pimoroni/pimoroni-pico/blob/main/micropython/modules/picographics/picographics.cpp
- [S11] pimoroni-pico `drivers/button/button.hpp` (ACTIVE_LOW default -> pull-up): https://github.com/pimoroni/pimoroni-pico/blob/main/drivers/button/button.hpp
- [S12] MicroPython `gfx_pack.py` (I2C 4/5, switches 12,13,14,15,22, LEDs 6/7/8): https://github.com/pimoroni/pimoroni-pico/blob/main/micropython/modules_py/gfx_pack.py
- [P5] GFX Pack product page: https://shop.pimoroni.com/products/pico-gfx-pack
- [P6] Pico Omnibus product page: https://shop.pimoroni.com/products/pico-omnibus
- [W1] CircuitPython `ports/raspberrypi/boards/adafruit_fruit_jam/pins.c` and `mpconfigboard.h` (`ESP_CS` 46, `ESP_BUSY` 3, `ESP_IRQ` 23, `ESP_RESET` 22): https://github.com/adafruit/circuitpython/blob/main/ports/raspberrypi/boards/adafruit_fruit_jam/pins.c
- [W2] arduino-pico `variants/adafruit_fruitjam/pins_arduino.h` (`SPIWIFI_SS`, `SPIWIFI_ACK`, `ESP32_GPIO0`, `ESP32_RESETN`): https://github.com/earlephilhower/arduino-pico/blob/master/variants/adafruit_fruitjam/pins_arduino.h
- [W3] Adafruit nina-fw (board `fruitjam_c6`, releases from 3.0.0; commands in `main/CommandHandler.cpp`): https://github.com/adafruit/nina-fw
- [W4] Learn guide, upgrading the AirLift firmware (the upgrade UF2 noted as broken; `nina-fw-upgrade-fruitjam.py` instead): https://learn.adafruit.com/adafruit-fruit-jam/upgrading-airlift-firmware
- [W5] CircuitPython `shared-module/_airlift/transport.c` (reset sequence, handshake, 8 MHz)
- [H1] Fruit Jam schematic (`Adafruit Fruit Jam.sch`): https://github.com/adafruit/Adafruit-Fruit-Jam-PCB
- [H2] Adafruit TLV320 Arduino library, `basicI2Sconfig.ino` (headset detection set-up) and the CircuitPython `adafruit_tlv320` (`headset_status`): https://github.com/adafruit/Adafruit_TLV320_I2S , https://github.com/adafruit/Adafruit_CircuitPython_TLV320
- [H3] TI TLV320DAC3100 datasheet (SLAS671C), register map: https://www.ti.com/document-viewer/TLV320DAC3100/datasheet/detailed-description
- [E1] embassy `examples/rp235x/src/bin/blinky_wifi.rs`: https://github.com/embassy-rs/embassy/blob/main/examples/rp235x/src/bin/blinky_wifi.rs
- [E2] embassy-rp `qmi_cs1.rs` (CS1 pins 0, 8, 19, 47[rp235xb]): https://github.com/embassy-rs/embassy/blob/main/embassy-rp/src/qmi_cs1.rs
- [E3] embassy-rp `psram.rs` + example `examples/rp235x/src/bin/psram.rs`: https://github.com/embassy-rs/embassy/blob/main/embassy-rp/src/psram.rs

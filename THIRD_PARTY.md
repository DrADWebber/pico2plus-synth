# Third-party code, data and licences

What pico2plus-synth uses that it didn't write, and what each licence asks of us. pico2plus-synth's own code is MIT OR
Apache-2.0. When dependencies change, regenerate the crate lists with the commands at the end.

**What the licences ask.** All the code is under permissive licences; none is copyleft. MIT, BSD and
Zlib want the copyright notice and licence text kept with copies of the source **and with binaries we hand out** (a
UF2 given to someone else counts). Apache-2.0 also wants its NOTICE file passed on if the crate has one, and changes
marked. Unlicense, 0BSD and public domain ask nothing. Unicode-3.0 (`unicode-ident`, a build-time macro crate only)
wants its notice kept with copies of its data.

So keep each vendored crate's LICENSE file, and when a UF2 is published, publish with it the licence texts of the crates
linked into it and the Wi-Fi firmware's licence (below). `dev/make-release.sh` collects them in `LICENCES.txt`. The texts
of crates and parts that come without one are in `docs/licences/`.

## Copied or vendored into this repository

| What | Where | Upstream | Licence | Notes |
|---|---|---|---|---|
| rustb-vorbis 0.2.0 (Ogg Vorbis decoder) | `vendor/rustb-vorbis/` | crates.io `rustb-vorbis`, github.com/OctoKeights/rustb-vorbis; a port of stb_vorbis 1.22 by Sean Barrett (github.com/nothings/stb) | MIT OR Unlicense (stb_vorbis: public domain or MIT) | Changed (no_std, no f64): `vendor/rustb-vorbis/FRUITJAM.md`. LICENSE kept. |
| rp-pio-usb-host 0.1.0 (PIO USB host) | `firmware/vendor/rp-pio-usb-host/` | crates.io `rp-pio-usb-host`, github.com/gnosek/rp-pio-usb-host, © 2026 Grzegorz Nosek | MIT | Copied from fruitjam-emu, which added PRE support (`FRUITJAM.md`). LICENSE taken from upstream (the crates.io package has none). Its PIO programs follow Pico-PIO-USB (github.com/sekigon-gonnoc/Pico-PIO-USB, MIT). |
| font8x8_basic (8 × 8 font) | `crates/synth-core/src/ui/font.rs` | github.com/dhepper/font8x8, Daniel Hepper | Public domain | Bits reversed; source named in the file. |
| Adafruit GFX "classic" 5 × 7 font | `crates/synth-core/src/ui/font5x7.rs` | github.com/adafruit/Adafruit-GFX-Library `src/glcdfont.c`, © 2012 Adafruit Industries | BSD (2-clause, the library's `license.txt`) | Characters 0x20–0x7E only; source named in the file. ST7567 `INIT` bytes in `ui/lcd.rs` from github.com/pimoroni/pimoroni-pico `drivers/st7567/st7567.cpp` (MIT, © 2021 Pimoroni Ltd). |
| exFAT reader | `crates/synth-core/src/fs/exfat.rs` | fruitjam-emu (ours), written from Microsoft's published "exFAT file system specification" (2019) | Ours | Microsoft published the specification for implementers; no licence text to carry. |
| USB keyboard, keep-alive, display scan-out, clocks | `firmware/src/drivers/{usb_keyboard,dvi,sd}.rs`, `firmware/src/{clock,nolog}.rs` | fruitjam-emu (ours); the HSTX set-up follows the Raspberry Pi `pico-examples` program `hstx/dvi_out_hstx_encoder` | Ours (pico-examples: BSD-3-Clause, used as a reference, no code copied) | |
| Test stream | `crates/synth-host/testdata/sine441.ogg` | made here with GStreamer `vorbisenc` | Ours | |
| SD bus PIO programs (command, receive, transmit) | `firmware/src/drivers/sdio.rs` | SDIO_RP2350 `src/sdio_rp2350.pio`, github.com/rabbitholecomputing/SDIO_RP2350, commit 7946074d017b, © 2022–2025 Rabbit Hole Computing™ | MIT | Ported and changed: reworked for 4 PIO cycles per SD clock, two state machines, sampling one cycle after the rising edge; copyright notice and licence text kept in the file's header. The driver around them (DMA ring, interrupt, Rust) is ours. |
| CYW43439 Wi-Fi firmware, CLM and NVRAM blobs | `firmware/vendor/cyw43-firmware/` (`43439A0.bin`, `43439A0_clm.bin`, `nvram_rp2040.bin`) | github.com/embassy-rs/embassy `cyw43-firmware/` (main branch, December 2026), from github.com/georgerobotics/cyw43-driver | Infineon Permissive Binary License 1.0 (`LICENSE-permissive-binary-license-1.0.txt` kept beside them) | Binary only, unchanged, linked into the `auto` and Pico Plus 2 W images (`firmware/src/drivers/cyw43_net.rs`). Its notice must travel with a distributed image. |
| AAC number tables (Huffman codes, band edges) | `crates/synth-core/src/codec/aac_tables.rs` | VisualOn AAC encoder, github.com/mstorsjo/vo-aacenc `aacenc/src/aac_rom.c`, `tns.c`, © 2003–2010 VisualOn, Inc. | Apache-2.0 | The numbers only, laid out anew; the code around them is ours. |
| HE-AAC number tables (Huffman codes, filter window, start bands) | `crates/synth-core/src/codec/sbr_tables.rs` | Android 2.3's AAC decoder, `platform_frameworks_base` (gingerbread-release) `media/libstagefright/codecs/aacdec/`, © 1998–2009 PacketVideo | Apache-2.0, and the ISO/IEC notice below | The numbers only: code trees turned into words, every other window value interpolated. The code around them is ours. |

**The ISO/IEC notice** in those HE-AAC files, which must go with copies (note its terms for products that don't conform to
the standard, and on patents):

```text
SC 29 Software Copyright Licencing Disclaimer:

This software module was originally developed by
  Coding Technologies

and edited by
  -

in the course of development of the ISO/IEC 13818-7 and ISO/IEC 14496-3
standards for reference purposes and its performance may not have been
optimized. This software module is an implementation of one or more tools as
specified by the ISO/IEC 13818-7 and ISO/IEC 14496-3 standards.
ISO/IEC gives users free license to this software module or modifications
thereof for use in products claiming conformance to audiovisual and
image-coding related ITU Recommendations and/or ISO/IEC International
Standards. ISO/IEC gives users the same free license to this software module or
modifications thereof for research purposes and further ISO/IEC standardisation.
Those intending to use this software module in products are advised that its
use may infringe existing patents. ISO/IEC have no liability for use of this
software module or modifications thereof. Copyright is not released for
products that do not conform to audiovisual and image-coding related ITU
Recommendations and/or ISO/IEC International Standards.
The original developer retains full right to modify and use the code for its
own purpose, assign or donate the code to a third party and to inhibit third
parties from using the code for products that do not conform to audiovisual and
image-coding related ITU Recommendations and/or ISO/IEC International Standards.
This copyright notice must be included in all copies or derivative works.
Copyright (c) ISO/IEC 2002.
```

## The built-in sounds (an option: `dev/check.sh --sounds`, D-30)

**Not in this repository.** A `--sounds` UF2 (`out/pico2plus-synth-sounds.uf2`) also carries, in a blob at 5 MiB of
flash, a SoundFont and four drum kits. `dev/make-sounds.sh` makes the blob from files that whoever builds it copies into
`builtin/`, a git-ignored folder and the build's only source (README.md, "Building"). The repository holds only the
scripts, the kit maps (`sounds/kits/*.json`: file names) and the credits line (`sounds/credits.txt`, which the board
prints with `version` and `sf status`). The default UF2 has none of these sounds.

| What | Author, source | Licence | Changes made |
|---|---|---|---|
| TimGM6mb.sf2 (General MIDI SoundFont, 5.97 MB) | © 2004 Tim Brechbill (timbrechbill.com), 2010 David Bolton; from MuseScore, github.com/musescore/musescore-old commit 90c33ef9d87b3f5ff92efd3b07d89eb455fb1fef; packaged by Debian as `timgm6mb-soundfont` | **GPL-2** (Debian's `debian/copyright`; the file itself carries no licence text: its INFO has only the name, `EMU8000` and `Awave Studio v8.5`). Tim Brechbill (MuseScore forum, 2009): "I created some of the samples myself and all others are either public domain or fall under the terms of the GNU General Public License." | **None.** The font goes in byte for byte. |
| TR-909 samples ("TR-909 JGB pack", 12 of its 224 sounds) | Janne G:son Berg (sampled), altemark (cut up and uploaded), https://freesound.org/people/altemark/packs/1643/ | **CC BY 4.0** (https://creativecommons.org/licenses/by/4.0/; every sound's `license:` line in the pack's `_readme_and_license.txt` says Attribution 4.0) | Mixed to mono, halved to 22.05 kHz, leading silence and tails under −60 dB cut (10 ms fade), the kit normalised to −1 dBFS. |
| TR-808 samples (18 hits) | Michael Fischer / Technopolis, via TidalCycles: github.com/tidalcycles/sounds-tr808-fischer (commit 85fbecf1) | CC0 1.0 (its `LICENSE`) | As the 909. |
| CR-78 samples (6 one-shots of "CR78 Drum Kit"; the loops left out) | oceansonmars, https://freesound.org/people/oceansonmars/packs/39611/ | CC0 1.0 (every sound's `license:` line: Creative Commons 0) | As the 909 (from 24-bit stereo). |
| Oberheim DX samples (8 of the 16 one-shots of "DX Drum Kit"; the loops left out) | oceansonmars, https://freesound.org/people/oceansonmars/packs/39619/ | CC0 1.0 (every sound's `license:` line) | As the CR-78. |

Not used, on purpose: the *IV Vintage Drum Machines* pack (personal use only, D-27), the modified 606, anything else.

**CC BY 4.0 (the 909)** asks for the credit (author, title, link, licence) and a note of the changes wherever the
samples go: `sounds/credits.txt` carries it, the board prints it, this table has the changes; nothing more.

**GPL-2 and the font.** The SoundFont is data, not a program,
but its licence is the GPL, and the font travels inside the UF2. What that means, as far as this document can say
(not legal advice):
- *Distributing the font*: whoever hands out a `--sounds` UF2 hands out the font, so GPL-2 applies to it. The UF2 holds
  the unmodified `TimGM6mb.sf2` (entry `TimGM6mb` of the blob), which is its own source ("preferred form for
  modification"). Give the recipients the GPL-2 text and keep the notices (the credits line on the board). Publish
  `TimGM6mb.sf2` and the GPL-2 text next to the UF2: that makes the source plain to find, and avoids relying on a
  written offer or on pointing at MuseScore's repository (GPL-2 §3(c): non-commercial copies only).
- *Does the firmware become GPL?* Probably not: the firmware doesn't contain or link the font as code; the font is
  a separate work stored beside it in flash and read as data at run time ("mere aggregation on a volume of a
  storage medium", GPL-2 §2's last paragraph). That is a common reading (MuseScore's own installers ship it next to
  non-GPL parts), but it is a reading: if pico2plus-synth is ever distributed under terms incompatible with the GPL
  and that matters, ask a lawyer, or swap the font (any GM SF2 up to 7 MiB goes through `dev/make-sounds.sh`).
- *The default UF2* contains no font and no samples: nothing of the above applies to it.
- *Private use* (flashing your own boards) distributes nothing.

## References for the 4-bit SD bus (D-22)

`crates/synth-core/src/fs/sdio.rs` is ours, written from the SD Association's "Physical Layer Simplified
Specification" (freely published for implementers); its four-line CRC16 was derived from the polynomial (SPEC
§14.11.4). The firmware's PIO driver (`firmware/src/drivers/sdio.rs`) ports its PIO programs from SDIO_RP2350 (row in
the table above, notice and licence text in the file); pass them on with binaries. Nothing was taken from the others.

| Source | Licence | Use |
|---|---|---|
| SDIO_RP2350, github.com/rabbitholecomputing/SDIO_RP2350, © 2022–2025 Rabbit Hole Computing | MIT | May be ported (PIO programs, DMA descriptor chain). Written for the RP2350B. |
| SdFat's PIO SDIO (`PioSdioCard`), github.com/greiman/SdFat, © Bill Greiman; also vendored in CircuitPython's `ports/raspberrypi/common-hal/sdioio/` (MIT) | MIT | May be ported, but its CRC16 says it is modified from ZuluSCSI (GPL): take that part from SDIO_RP2350 or ours. |
| pio-sdmmc-rs, github.com/Lmx154/pio-sdmmc-rs | MIT | Rust, embassy-rp 0.10, RP2350, 4-bit at 25 MHz, early (v0.1.0). May be ported; check it first. |
| ZuluSCSI-firmware `lib/ZuluSCSI_platform_RP2MCU/sdio.cpp`, BlueSCSI-v2 | GPL-3.0 | **Read only, never copied** (GPL would bind the whole firmware). |
| carlk3/no-OS-FatFS-SD-SDIO-SPI-RPi-Pico | Apache-2.0 (repo), but its README says the SDIO driver derives from ZuluSCSI | **Read only** (treated as GPL). |
| Fruit Jam pin names: CircuitPython `ports/raspberrypi/boards/adafruit_fruit_jam/pins.c` | MIT | Facts only (HARDWARE.md). |

## Crates linked into the firmware (`thumbv8m.main-none-eabihf`, normal dependencies of the `auto` image)

`miniz_oxide` (inflate for files inside .zip and .tar.gz archives, D-21; github.com/Frommi/miniz_oxide) and its `adler2`
come in through `synth-core`. The versions match `firmware/Cargo.lock`.

| Crate | Version | Licence |
|---|---|---|
| adler2 | v2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| aho-corasick | v1.1.5 | Unlicense OR MIT |
| aligned | v0.4.3 | MIT OR Apache-2.0 |
| arbitrary-int | v2.2.0 | MIT |
| arrayvec | v0.7.8 | MIT OR Apache-2.0 |
| as-slice | v0.2.1 | MIT OR Apache-2.0 |
| az | v1.3.0 | MIT OR Apache-2.0 |
| bare-metal | v0.2.5 | MIT OR Apache-2.0 |
| bitbybit | v2.0.1 | MIT |
| bitfield | v0.13.2 | MIT OR Apache-2.0 |
| bitfield | v0.19.5 | MIT OR Apache-2.0 |
| bitfield-macros | v0.19.5 | MIT OR Apache-2.0 |
| bitflags | v1.3.2 | MIT OR Apache-2.0 |
| bitflags | v2.13.2 | MIT OR Apache-2.0 |
| bytemuck | v1.25.2 | Zlib OR Apache-2.0 OR MIT |
| byteorder | v1.5.0 | Unlicense OR MIT |
| cfg-if | v1.0.5 | MIT OR Apache-2.0 |
| cobs | v0.3.0 | MIT OR Apache-2.0 |
| codespan-reporting | v0.11.1 | Apache-2.0 |
| cordyceps | v0.3.5 | MIT |
| cortex-m | v0.7.10 | MIT OR Apache-2.0 |
| cortex-m-macros | v0.7.8 | MIT OR Apache-2.0 |
| cortex-m-rt | v0.7.7 | MIT OR Apache-2.0 |
| cortex-m-rt-macros | v0.7.7 | MIT OR Apache-2.0 |
| critical-section | v1.2.0 | MIT OR Apache-2.0 |
| cyw43 | v0.7.0 | MIT OR Apache-2.0 |
| cyw43-pio | v0.10.0 | MIT OR Apache-2.0 |
| darling | v0.20.11 | MIT |
| darling_core | v0.20.11 | MIT |
| darling_macro | v0.20.11 | MIT |
| defmt | v1.2.0 | MIT OR Apache-2.0 |
| defmt-macros | v1.2.0 | MIT OR Apache-2.0 |
| defmt-parser | v1.1.0 | MIT OR Apache-2.0 |
| document-features | v0.2.12 | MIT OR Apache-2.0 |
| embassy-embedded-hal | v0.6.0 | MIT OR Apache-2.0 |
| embassy-executor | v0.10.0 | MIT OR Apache-2.0 |
| embassy-executor-macros | v0.8.0 | MIT OR Apache-2.0 |
| embassy-executor-timer-queue | v0.1.0 | MIT OR Apache-2.0 |
| embassy-futures | v0.1.2 | MIT OR Apache-2.0 |
| embassy-hal-internal | v0.4.0 | MIT OR Apache-2.0 |
| embassy-hal-internal | v0.5.0 | MIT OR Apache-2.0 |
| embassy-net | v0.9.1 | MIT OR Apache-2.0 |
| embassy-net-driver | v0.2.0 | MIT OR Apache-2.0 |
| embassy-net-driver-channel | v0.4.0 | MIT OR Apache-2.0 |
| embassy-rp | v0.10.0 | MIT OR Apache-2.0 |
| embassy-sync | v0.8.0 | MIT OR Apache-2.0 |
| embassy-time | v0.5.1 | MIT OR Apache-2.0 |
| embassy-time-driver | v0.2.2 | MIT OR Apache-2.0 |
| embassy-time-queue-utils | v0.3.2 | MIT OR Apache-2.0 |
| embassy-usb | v0.6.0 | MIT OR Apache-2.0 |
| embassy-usb-driver | v0.2.2 | MIT OR Apache-2.0 |
| embassy-usb-host | v0.1.0 | MIT OR Apache-2.0 |
| embedded-hal | v0.2.7 | MIT OR Apache-2.0 |
| embedded-hal | v1.0.0 | MIT OR Apache-2.0 |
| embedded-hal-async | v1.0.0 | MIT OR Apache-2.0 |
| embedded-hal-nb | v1.0.0 | MIT OR Apache-2.0 |
| embedded-io | v0.6.1 | MIT OR Apache-2.0 |
| embedded-io | v0.7.1 | MIT OR Apache-2.0 |
| embedded-io-async | v0.6.1 | MIT OR Apache-2.0 |
| embedded-io-async | v0.7.0 | MIT OR Apache-2.0 |
| embedded-nal | v0.9.0 | MIT OR Apache-2.0 |
| embedded-nal-async | v0.9.0 | MIT OR Apache-2.0 |
| embedded-sdmmc | v0.10.0 | MIT OR Apache-2.0 |
| embedded-sdmmc-types | v0.1.0 | MIT OR Apache-2.0 |
| embedded-storage | v0.3.2 | MIT OR Apache-2.0 |
| embedded-storage-async | v0.4.2 | MIT OR Apache-2.0 |
| encode_unicode | v0.3.6 | MIT OR Apache-2.0 |
| fixed | v1.31.0 | MIT OR Apache-2.0 |
| fnv | v1.0.7 | MIT OR Apache-2.0 |
| futures | v0.3.34 | MIT OR Apache-2.0 |
| futures-channel | v0.3.34 | MIT OR Apache-2.0 |
| futures-core | v0.3.34 | MIT OR Apache-2.0 |
| futures-io | v0.3.34 | MIT OR Apache-2.0 |
| futures-macro | v0.3.34 | MIT OR Apache-2.0 |
| futures-sink | v0.3.34 | MIT OR Apache-2.0 |
| futures-task | v0.3.34 | MIT OR Apache-2.0 |
| futures-util | v0.3.34 | MIT OR Apache-2.0 |
| half | v2.7.1 | MIT OR Apache-2.0 |
| hash32 | v0.2.1 | MIT OR Apache-2.0 |
| hash32 | v0.3.1 | MIT OR Apache-2.0 |
| heapless | v0.7.17 | MIT OR Apache-2.0 |
| heapless | v0.8.0 | MIT OR Apache-2.0 |
| heapless | v0.9.4 | MIT OR Apache-2.0 |
| hex-literal | v1.1.0 | MIT OR Apache-2.0 |
| ident_case | v1.0.1 | MIT OR Apache-2.0 |
| lalrpop-util | v0.22.2 | MIT OR Apache-2.0 |
| libm | v0.2.16 | MIT |
| litrs | v1.0.1 | MIT OR Apache-2.0 |
| log | v0.4.35 | MIT OR Apache-2.0 |
| managed | v0.8.0 | 0BSD |
| memchr | v2.8.3 | Unlicense OR MIT |
| miniz_oxide | v0.8.9 | MIT OR Zlib OR Apache-2.0 |
| nanomp3-core | v0.2.0 | MIT OR Apache-2.0 |
| nb | v0.1.3 | MIT OR Apache-2.0 |
| nb | v1.1.0 | MIT OR Apache-2.0 |
| num-traits | v0.2.19 | MIT OR Apache-2.0 |
| num_enum | v0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 |
| num_enum_derive | v0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 |
| panic-halt | v1.0.0 | MIT OR Apache-2.0 |
| paste | v1.0.15 | MIT OR Apache-2.0 |
| pin-project-lite | v0.2.18 | Apache-2.0 OR MIT |
| pio | v0.3.0 | MIT |
| pio-core | v0.3.0 | MIT |
| pio-parser | v0.3.0 | MIT |
| pio-proc | v0.3.0 | MIT |
| portable-atomic | v1.15.0 | MIT OR Apache-2.0 |
| postcard | v1.2.0 | MIT OR Apache-2.0 |
| proc-macro-error-attr2 | v2.0.0 | MIT OR Apache-2.0 |
| proc-macro-error2 | v2.0.1 | MIT OR Apache-2.0 |
| proc-macro2 | v1.0.107 | MIT OR Apache-2.0 |
| quote | v1.0.47 | MIT OR Apache-2.0 |
| rand_core | v0.6.4 | MIT OR Apache-2.0 |
| rand_core | v0.9.5 | MIT OR Apache-2.0 |
| regex-automata | v0.4.19 | MIT OR Apache-2.0 |
| regex-syntax | v0.8.12 | MIT OR Apache-2.0 |
| rgb | v0.8.53 | MIT |
| rp-binary-info | v0.1.2 | MIT OR Apache-2.0 |
| rp-pac | v7.0.0 | BSD-3-Clause |
| rp-pio-usb-host | v0.1.0 | MIT |
| rp2040-boot2 | v0.3.0 | BSD-3-Clause |
| rustb-vorbis | v0.2.0 | Unlicense OR MIT |
| rustversion | v1.0.23 | MIT OR Apache-2.0 |
| serde | v1.0.229 | MIT OR Apache-2.0 |
| serde_core | v1.0.229 | MIT OR Apache-2.0 |
| serde_derive | v1.0.229 | MIT OR Apache-2.0 |
| sha2-const-stable | v0.1.0 | MIT OR Apache-2.0 |
| smart-leds | v0.3.0 | MIT OR Apache-2.0 |
| smart-leds | v0.4.0 | MIT OR Apache-2.0 |
| smart-leds-trait | v0.2.1 | MIT OR Apache-2.0 |
| smart-leds-trait | v0.3.2 | MIT OR Apache-2.0 |
| smoltcp | v0.13.1 | 0BSD |
| ssmarshal | v1.0.0 | MIT OR Apache-2.0 |
| stable_deref_trait | v1.2.1 | MIT OR Apache-2.0 |
| strsim | v0.11.1 | MIT |
| syn | v2.0.119 | MIT OR Apache-2.0 |
| syn | v3.0.10 | MIT OR Apache-2.0 |
| termcolor | v1.4.1 | Unlicense OR MIT |
| thiserror | v2.0.21 | MIT OR Apache-2.0 |
| thiserror-impl | v2.0.21 | MIT OR Apache-2.0 |
| typenum | v1.20.1 | MIT OR Apache-2.0 |
| unicode-ident | v1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| unicode-width | v0.1.14 | MIT OR Apache-2.0 |
| usb-device | v0.3.2 | MIT |
| usbd-hid | v0.10.2 | MIT OR Apache-2.0 |
| usbd-hid-descriptors | v0.10.2 | MIT OR Apache-2.0 |
| usbd-hid-macros | v0.10.2 | MIT OR Apache-2.0 |
| vcell | v0.1.3 | MIT OR Apache-2.0 |
| void | v1.0.2 | MIT |
| volatile-register | v0.2.2 | MIT OR Apache-2.0 |
| zerocopy | v0.8.64 | BSD-2-Clause OR Apache-2.0 OR MIT |
| zerocopy-derive | v0.8.64 | BSD-2-Clause OR Apache-2.0 OR MIT |

## Build-time only (macros, build scripts; not in the binary)

ascii-canvas v4.0.0 (MIT OR Apache-2.0); autocfg v1.5.1 (MIT OR Apache-2.0); bit-set v0.8.0 (MIT OR Apache-2.0); bit-vec v0.8.0 (MIT OR Apache-2.0); block-buffer v0.10.4 (MIT OR Apache-2.0); crc-any v2.5.1 (MIT); crypto-common v0.1.7 (MIT OR Apache-2.0); debug-helper v0.3.14 (MIT); digest v0.10.7 (MIT OR Apache-2.0); either v1.19.0 (MIT OR Apache-2.0); ena v0.14.4 (MIT OR Apache-2.0); equivalent v1.0.3 (MIT OR Apache-2.0); fixedbitset v0.5.9 (MIT OR Apache-2.0); generic-array v0.14.7 (MIT); hashbrown v0.17.2 (MIT OR Apache-2.0); indexmap v2.14.2 (MIT OR Apache-2.0); itertools v0.14.0 (MIT OR Apache-2.0); keccak v0.1.6 (MIT OR Apache-2.0); lalrpop v0.22.2 (MIT OR Apache-2.0); libc v0.2.191 (MIT OR Apache-2.0); lock_api v0.4.14 (MIT OR Apache-2.0); new_debug_unreachable v1.0.6 (MIT); parking_lot v0.12.5 (MIT OR Apache-2.0); parking_lot_core v0.9.12 (MIT OR Apache-2.0); petgraph v0.7.1 (MIT OR Apache-2.0); phf_shared v0.11.3 (MIT); pico-args v0.5.0 (MIT); precomputed-hash v0.1.1 (MIT); regex v1.13.2 (MIT OR Apache-2.0); rustc_version v0.2.3 (MIT OR Apache-2.0); rustc_version v0.4.1 (MIT OR Apache-2.0); same-file v1.0.6 (Unlicense OR MIT); scopeguard v1.2.0 (MIT OR Apache-2.0); semver v0.9.0 (MIT OR Apache-2.0); semver v1.0.28 (MIT OR Apache-2.0); semver-parser v0.7.0 (MIT OR Apache-2.0); sha3 v0.10.9 (MIT OR Apache-2.0); siphasher v1.0.4 (MIT OR Apache-2.0); smallvec v1.16.6 (MIT OR Apache-2.0); string_cache v0.8.9 (MIT OR Apache-2.0); term v1.2.1 (MIT OR Apache-2.0); unicode-xid v0.2.6 (MIT OR Apache-2.0); version_check v0.9.5 (MIT OR Apache-2.0); walkdir v2.5.1 (Unlicense OR MIT); 

## PC tool (`synth-host`) dependencies

adler2 v2.0.1 (0BSD OR MIT OR Apache-2.0); byteorder v1.5.0 (Unlicense OR MIT); cobs v0.3.0 (MIT OR Apache-2.0); hash32 v0.2.1 (MIT OR Apache-2.0); hash32 v0.3.1 (MIT OR Apache-2.0); heapless v0.7.17 (MIT OR Apache-2.0); heapless v0.9.4 (MIT OR Apache-2.0); hound v3.5.1 (Apache-2.0); libm v0.2.16 (MIT); lock_api v0.4.14 (MIT OR Apache-2.0); miniz_oxide v0.8.9 (MIT OR Zlib OR Apache-2.0); nanomp3-core v0.2.0 (MIT OR Apache-2.0); postcard v1.2.0 (MIT OR Apache-2.0); proc-macro2 v1.0.107 (MIT OR Apache-2.0); quote v1.0.47 (MIT OR Apache-2.0); rustb-vorbis v0.2.0 (Unlicense OR MIT); scopeguard v1.2.0 (MIT OR Apache-2.0); serde v1.0.229 (MIT OR Apache-2.0); serde_core v1.0.229 (MIT OR Apache-2.0); serde_derive v1.0.229 (MIT OR Apache-2.0); serde_spanned v1.1.3 (MIT OR Apache-2.0); spin v0.9.9 (MIT); stable_deref_trait v1.2.1 (MIT OR Apache-2.0); syn v3.0.10 (MIT OR Apache-2.0); thiserror v2.0.21 (MIT OR Apache-2.0); thiserror-impl v2.0.21 (MIT OR Apache-2.0); toml v1.2.2+spec-1.1.0 (MIT OR Apache-2.0); toml_datetime v1.1.3+spec-1.1.0 (MIT OR Apache-2.0); toml_parser v1.1.6+spec-1.1.0 (MIT OR Apache-2.0); toml_writer v1.2.0+spec-1.1.0 (MIT OR Apache-2.0); unicode-ident v1.0.27 ((MIT OR Apache-2.0) AND Unicode-3.0); winnow v1.0.5 (MIT); 

## Regenerating

```
cd firmware && cargo tree --no-default-features --features auto -e normal --prefix none --format '{p}|{l}' --target thumbv8m.main-none-eabihf | sort -u
cargo tree -p synth-host -e normal --prefix none --format '{p}|{l}' | sort -u
```

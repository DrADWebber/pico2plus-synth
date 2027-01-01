# Decisions

Settled questions, so that nobody (human or model) re-argues them. Each entry is the decision as it stands, why it
was made, and what was turned down. If a decision changes, change its entry so that it stays true. If another one
takes its place, keep the id here with one line that points to the new one.

| ID | Decision |
|---|---|
| D-1 | **Language: Rust** (stable, edition 2024). |
| D-2 | **Firmware framework: Embassy** (`embassy-rp` with the `rp235xb` feature). |
| D-3 | **A `no_std` core library plus thin firmware.** |
| D-4 | **`f32` everywhere in DSP; no `f64`, not even inside a library.** |
| D-5 | **48 kHz, blocks of 32 frames, stereo `f32` inside, 16-bit I2S out, DMA buffers of 4 blocks.** |
| D-6 | System clock decided by measurement: replaced by D-13. |
| D-7 | **Core 1 renders audio; core 0 does everything else**, and helps with the voices (D-16). |
| D-8 | **No heap in the core library, and none on the audio path.** |
| D-9 | **One parameter table drives everything.** |
| D-10 | **Patches: TOML in the repository, `postcard` binary on the device.** |
| D-11 | **Tests check measured properties of the sound, not stored WAV files.** |
| D-12 | **Generators are deterministic and use their own small PRNG.** |
| D-13 | **System clock 192 MHz at 1.15 V core voltage.** |
| D-14 | **USB host MIDI (MID-2): `rp-pio-usb-host` + `embassy-usb-host` and our own MIDI class, after 1.0.** |
| D-15 | **Filter resonance 1.0 means 0.97 inside the filter.** |
| D-16 | **Voices are split over both cores; 8 voices with all effects is the guaranteed load.** |
| D-17 | **Generators are bit-exact: integer randomness, plain `f32` arithmetic, denormals flushed by hand.** |
| D-18 | **Display: text only, 80 × 30 characters over DVI (HSTX), drawn by core 0, blanked when core 0 is overloaded.** |
| D-19 | **USB keyboard on the USB-A ports, with fruitjam-emu's USB host code.** |
| D-20 | **An on-screen menu with its logic in `synth-core`; core 0's cold data in the PSRAM.** |
| D-21 | **Archives: `miniz_oxide` and our own readers; no RAR.** |
| D-22 | **The microSD card over the 4-bit SD bus (PIO2 + DMA), falling back to SPI.** |
| D-23 | **Three sound sets (engines, SoundFont, SID); styles named by genre; the SID played directly on core 0.** |
| D-24 | **Wi-Fi for network audio only, through the ESP32-C6's AirLift firmware.** |
| D-25 | **Several boards, Zephyr-style: boards and shields as data, drivers by capability; buttons and Morse without a screen; settings in `/synth.json`.** |
| D-26 | **The file players' hot code in one SRAM overlay, swapped live between players.** |
| D-27 | **Drum machines: sample kits played as a generated SoundFont, patterns as `seq::Pattern`.** |
| D-28 | **One image for every board (`auto`), made of per-capability Cargo features.** |
| D-29 | **The Plus 2 W sends Morse on its own LED, so its Wi-Fi chip starts at power-up.** |
| D-30 | **Built-in sounds: a General MIDI SoundFont (SF2) and four drum kits in flash, as a build option.** |

## D-1 Rust

`cargo test` runs the whole DSP core on a PC with no extra set-up. The compiler's error messages steer a weaker
model towards correct code. *Cost:* the Rust USB **host** stack for PIO is young (D-14), and there are fewer HSTX/DVI
examples than in C. *Fallback:* the Raspberry Pi C SDK for just those parts, linked through FFI. It was not needed.

## D-2 Embassy

The most active Rust HAL for the RP2350: async tasks, DMA, PIO (with a ready I2S program), `embassy-usb` with MIDI
and CDC-ACM classes, and code on core 1. *Not chosen:* plain `rp235x-hal`, the fallback if Embassy had got in the way
of the audio loop.

## D-3 Core library plus firmware

`crates/synth-core` (`#![no_std]`) holds all sound, voice, MIDI, patch, generator, menu and file-format logic.
`firmware/` only connects it to hardware: I2S, USB, buttons, lights, displays, flash, cards, Wi-Fi.
`crates/synth-host` renders and builds assets on a PC. Nearly all work and all automatic tests happen without the
board.

## D-4 f32 only

The M33's FPU does single precision in hardware. `f64` is emulated in software, about 20–50 times slower.

- `dev/check.sh` fails if `f64` appears in `synth-core/src`. Write float literals with a suffix or in an `f32`
  context (`0.5_f32`).
- **`f64` hidden inside libraries counts too.** `libm`'s `exp2f`, `sinf`, `cosf` and `tanf` compute in `f64`: on the
  board they made one voice plus effects take a whole block. They are banned in `clippy.toml` (use `dsp::fastmath`),
  and `synth-host uf2` refuses firmware that links software-`f64` routines (`__aeabi_d…`).
- Use `libm`'s true `f32` functions (`expf`, `logf`, `powf`, `floorf`, `sqrtf`) for set-up code, and tables or fast
  approximations in per-sample code.

## D-5 48 kHz / 32 frames

A block of 32 frames is 0.67 ms, 128,000 cycles per core at 192 MHz (D-13). Envelopes, LFOs and the matrix are worked
out once per block; oscillators, filters and FM per sample. The codec makes its clocks from BCLK with its PLL, so the
MCU needs no MCLK.

Core 1 renders into one of two DMA buffers of **4 blocks** (2.7 ms) while the other plays. A note is heard about 4 ms
after it arrives, at most ~5.3 ms when core 1 is nearly idle (AUD-3). *Not chosen:* 2-block buffers. They halve the
latency, but core 1's worst buffer rose by 1–4 points and every start-up counted an underrun.

## D-6 System clock by measurement

Replaced by [D-13](#d-13-system-clock-192-mhz).

## D-7 Core split

Core 1 runs only the audio loop: take the queued events, render a block, mix the file players' audio, repeat. Core 0
runs Embassy: USB, buttons, lights, displays, console, flash, cards, network, the composer and the file players. They
talk through lock-free single-producer, single-consumer queues (SPEC §3.4). Core 0 also renders part of the voices, in
its doorbell interrupt (D-16).

## D-8 No heap

Everything is sized at compile time (`const` sizes, arrays, `heapless` collections), with no `alloc` in `synth-core`.
That means no allocation failures, no fragmentation and predictable timing. The one exception is the Ogg Vorbis
decoder, a vendored crate that needs an allocator: it gets a bump arena in the PSRAM, on core 0, emptied between files.
`synth-host` uses `std` freely.

## D-9 One parameter table

Every patch, part, effect and master parameter is one row in `synth-core/src/params.rs`: id, name, range, default,
curve, unit, CC number (optional), NRPN number. CC/NRPN handling, SysEx, the console and TOML patch loading all read
it. Adding a parameter is one row plus the code that uses it. A new *patch* parameter costs 4 bytes in each of about
10 patch copies in SRAM.

## D-10 Patch formats

Factory patches are `patches/**/*.toml`: readable, and easy to compare. On the device and in SysEx a patch is a
version byte plus `postcard` (serde) bytes; SysEx packs them 7 bits per byte. Missing fields take their defaults
(PAT-4).

## D-11 Property tests

The float maths differs slightly between the PC and the M33, and golden WAVs break every time a sound is tuned. So
tests render a short sound and check what can be measured: pitch, level, no NaN, no DC, decay time, aliasing, clicks
(the largest step between samples). The helpers are in `synth-core/src/testkit.rs`. The exception is GEN-9: generated
*event* streams (not audio) are compared exactly.

## D-12 Deterministic generators

Generators use a small PRNG in the core (`xorshift32`), seeded explicitly. They never read a thread RNG, the clock,
uninitialised memory or a `HashMap`'s order. The same seed gives the same events on the PC and on the board. The exact
rules are D-17.

## D-13 System clock: 192 MHz

- **192 MHz at 1.15 V** (the reset value is 1.10 V), PLL from the 12 MHz crystal. A block is **128,000 cycles** per
  core. All firmware binaries take the clock from `firmware/src/clock.rs`. Cycle budgets in the docs are at 192 MHz.
- *Not 150 MHz* (the rated speed): it holds only about 6 subtractive, 5 FM or 3 wavetable voices with effects on one
  core.
- *Not 240 MHz:* it ran in a trial, but without a margin. 200 MHz is widely reported as reliable on the RP2350, and
  192 MHz is just below it.
- *192, not 200:* it is a multiple of 12 MHz, which PIO USB needs (D-19), and PLL_SYS / 4 gives the 48 MHz of USB and
  the ADC when the display takes PLL_USB (D-18).
- Cycles per block don't depend on the clock (render code and data are in SRAM), so budgets scale with it. The flash
  divider stays at 3, so flash runs at 64 MHz. The I2S divider is worked out from the running clock.
- For experiments, `PICO2PLUS_SYNTH_SYS_MHZ=<MHz> dev/flash.sh` builds at another clock.

## D-14 USB host MIDI on the USB-A ports

The Fruit Jam's USB-A ports reach the RP2350 through a hub on GPIO1/GPIO2, so host mode is bit-banged with PIO. The
USB keyboard (D-19) already uses that bus. For USB MIDI keyboards (MID-2, M8.25, **after 1.0**) the route is:

- `rp-pio-usb-host` on **PIO1**, and `embassy-usb-host` with its hub class;
- our own small USB-MIDI class: claim the MIDI-streaming interface, read the bulk IN endpoint, and turn its 4-byte
  packets into bytes for the existing parser.

PIO USB needs a system clock that is a multiple of 12 MHz and at least 96 MHz. Until then, players use the USB-C port.
*Why after 1.0:* the crates are months old with one author each. *Not chosen:* Embassy's own native-controller host
mode (the native port is our USB-C device port); the C Pico-PIO-USB + TinyUSB through FFI (it would mean replacing much
of the pico-sdk, and be fragile next to Embassy).

## D-15 Filter resonance cap

The state-variable filter reaches zero damping at r = 1. A lossless resonator fed a note at its cutoff grows without
limit: white noise at r = 1 through a cutoff sweep reached a peak of 167. So the engines map the whole range of
`filter.resonance` onto r = 0 … 0.97 (`engine::filter::MAX_RESONANCE`). The filter still rings for a long time but
stays bounded (tested: |y| < 100 for the noise sweep).

*Not chosen:* a soft clip inside the feedback loop, like an analog filter. It allows true self-oscillation, but costs a
nonlinearity per sample per voice and changes the sound at high resonance. Changing this later touches only
`engine::filter` and its tests.

## D-16 Voice split and polyphony

- **Voices are split over both cores, in lockstep.** Core 1 keeps the audio loop, the mix, the effects and the master,
  and renders about half the voices. Core 0 renders the rest in its SIO doorbell interrupt, into buffers that core 1
  mixes in the same block.
- **The split is by engine cost, not by count** (`Synth::split_voices`; weights: subtractive 8, FM 10, wavetable 13,
  drum 7). By count, two wavetable voices on one core and two drum voices on the other kept core 1 waiting.
- **The pool is 16 voices**, shared by the 8 parts (`MAX_VOICES`). **8 voices of any engine with all effects is the
  guaranteed load** (VOI-1): the worst buffer is 79 % with wavetables. The firmware therefore sets `part.max_voices` to
  8 on part 1 at power-up. 10 is the goal, not measured.
- *Why:* one core at 192 MHz holds about 10 subtractive, 7 FM or 6 wavetable voices with effects at 100 %.
- *Not chosen:* core 0 rendering one block ahead (0.67 ms more latency; lockstep costs core 1 only ~1 % of waiting).

## D-17 Bit-exact generators

The same track id must give the same events on the PC and on the board (GEN-9). Generator code follows these rules
(SPEC §13.6.1):

1. Every random choice comes from `GenRng`, built on `dsp::rng::Rng` (xorshift32), seeded by `derive`:
   ```rust
   pub const fn mix32(mut h: u32) -> u32 {           // murmur3 finaliser
       h ^= h >> 16; h = h.wrapping_mul(0x85EB_CA6B); h ^= h >> 13; h = h.wrapping_mul(0xC2B2_AE35); h ^ (h >> 16)
   }
   pub const fn tag(s: &str) -> u32;                  // FNV-1a 32 of the bytes, const
   pub const fn derive(seed: u32, tag: u32, i: u32) -> u32 { mix32(mix32(seed ^ tag).wrapping_add(i.wrapping_mul(0x9E37_79B9))) }
   ```
   Each (role, section, variation) gets its own stream: `GenRng::new(derive(song_seed, tag("bass"), section·16 +
   variation))`. So adding a role or changing one generator does not shift the others.
2. `GenRng`: `below(n) = ((next_u32 as u64 · n as u64) >> 32) as u32`, `chance(percent)`, `pick(&[T])`,
   `weighted(&[u8]) -> usize` (cumulative sum, `below(total)`). Integer only.
3. Generator `f32` maths uses only `+ − × /`, comparisons and `as` casts. No `libm`, no `fastmath` (approximations
   may change), no `mul_add`. Rust never fuses on its own, and both CPUs round IEEE-754 single precision the same.
4. **Flush to zero by hand:** the board's FPU flushes denormals, the PC doesn't. After every map/orbit iteration,
   `if v.abs() < 1e-30 { v = 0.0 }` for each state variable.
5. Fixed iteration order (arrays, no hash maps); no reads of time, voice state or audio.
6. Any change to what the composer outputs for an existing id bumps `GEN_VERSION` (3 today; SPEC §13.10). A new style
   is a new id and needs no bump.

## D-18 Display: text-only DVI

The display may be text only, and is dropped when the board is overloaded (UI-4).

- **Signal:** 640 × 480 at 60 Hz through the HSTX. A control DMA channel walks a table for the whole frame, so neither
  the CPU nor an interrupt is in the signal's timing. PLL_USB runs at 126 MHz for the HSTX (5 × 25.2 MHz); USB and the
  ADC take PLL_SYS / 4 = 48 MHz. Pins GPIO 12–19, DMA channels 2 and 3.
- **Text:** 80 columns × 30 rows of 8 × 16-pixel cells, from an 8 × 8 font with each row shown twice. The screen is a
  character grid plus one colour pair per row (bit 7 of a character = inverse).
- **Pixels:** RGB332, 4 pixels per word (640 bytes a line), the HSTX expander's 8-bit mode.
- **Table:** a 2 KB ring of one-word entries. Each is a line's block address, which the control channel writes into the
  data channel's read-address trigger. The display's statics take about 11.7 KB of SRAM in all.
- **Drawing:** an interrupt on **core 0** (never core 1) draws pixel rows from the grid into row buffers just ahead of
  the beam. A row of spaces isn't drawn: its entry points at a shared blank row.
- **Load shedding:** when core 0's worst block over 0.5 s is above 90 %, or any block is late, the display is
  **blanked**: every entry points at the blank row and the drawing interrupt is masked. The signal keeps running, so
  the monitor stays in sync. It comes back after 2 s below 75 %, or on a key press. For players with a deep ring of
  audio ahead, the *mean* block counts instead of the worst: a burst of note-ons is absorbed by the ring.

*Not chosen:* a frame buffer. 320 × 240 × 8 bits is 75 KB, and SRAM is nearly full. Graphics (scopes, meters) need one,
or per-pixel drawing, and neither the memory nor core 0 has the room.

## D-19 USB keyboard

A boot-protocol keyboard works through the Fruit Jam's CH334F hub (UI-6) with the code proven in the sister project
fruitjam-emu: a copy of `rp-pio-usb-host` 0.1.0 with PRE support for low-speed devices behind a hub
(`firmware/vendor/rp-pio-usb-host`, changes listed in its FRUITJAM.md), plus `embassy-usb-host` 0.1.0 and
`firmware/src/drivers/usb_keyboard.rs`.

- **PIO1**, GPIO 1/2, with GPIO 11 high (5 V on). PIO0 is the I2S; PIO2 is the NeoPixels and the SD bus.
- **Keep-alive:** without a SOF for 3 ms the hub suspends the keyboard's port for good. Code that blocks core 0's
  executor for over 1 ms must call `usb_keyboard::keep_alive()`. Flash saves can't (they keep core 0's interrupts off
  for ~45 ms per erase), so the driver resets the bus when the keyboard goes silent after one.
- **Cost:** low-speed transactions run with interrupts off for ~100–200 µs, about every 10 ms. That delays core 0's
  doorbell interrupt, which renders voices (D-16).

## D-20 The menu, and making room for it

A menu on the display, driven by the keyboard or the buttons, chooses what plays and how (UI-8, SPEC §14).

- **Logic in `synth-core`** (`ui/menu.rs`, `ui/text.rs`): a state machine fed with key presses, folder listings and a
  status snapshot. It draws into a character grid and returns actions. It never touches the card, the display or a
  player, so it is tested on the PC.
- **The firmware maps actions to what the console already does.** The console keeps every command.
- **Pause for menu:** when the display has been shed (D-18), a key press may pause a file player so the menu can be
  drawn. The setting is `off`, `when needed` (default) or `always`. The generator isn't paused: it keeps the bar clock.
- **Room in SRAM:** statics that **only core 0's tasks** use live in the PSRAM, in `.psram_bss`: the top 64 KB, with
  no initial values, written only after the PSRAM is up. Core 1 never touches the PSRAM (SPEC §3.6). Nothing in
  `.psram_bss` may be used by an interrupt that can run while flash is written (R-3), and async task pools can't live
  there: atomics (LDREX/STREX) don't work on the PSRAM.
- **The stereo delay is at most 375 ms** (2 × 18,000 `i16`, 72 KB; a dotted eighth at 120 BPM), to leave core 0 a safe
  stack. Longer synced times clamp to it.
- *Not chosen:* a display drawn by core 1 (it runs the audio at up to 92 %); a frame buffer in the PSRAM (it would be
  read in the drawing interrupt, and the PSRAM stops during flash writes).

## D-21 Archives: miniz_oxide and our own readers, no RAR

Module sites hand out each module as its own `.zip`, and collections come as `.tar.gz` (UI-10).

- **Inflate with `miniz_oxide`** (`default-features = false`): its core decompressor is ~10.5 KB of plain data, needs
  no allocator, takes input in pieces and writes into a 32 KB ring, so a tar.gz streams without its tar in memory.
- **Our own readers** for the zip central directory and gzip's and tar's headers (`synth-core/src/fs/archive.rs`, SPEC
  §14.10), over a random-access `ReadAt`, so the file is read in pieces.
- *Not chosen:* the `zip` crate (needs `std` and a heap); `tar` (needs `std::io`); libarchive (C); `libflate` and
  `inflate` (they allocate).
- **No RAR.** There is no complete pure-Rust decoder, and the official unrar source's licence isn't compatible with
  open source. Convert .rar archives on the PC.

## D-22 The microSD card over the 4-bit SD bus, SPI as the fallback

SPI mode moves one bit per clock and gave ~0.45 MB/s with core 0 blocked throughout. The Fruit Jam's slot has all four
data lines, which the RP2350's SPI blocks can't use (UI-11, SPEC §14.11). So:

- **The native SD bus, 4 bits wide**, driven by PIO and DMA at 24 and then 48 MHz (high speed, after CMD6): about
  17.8 MB/s read.
- **PIO2, state machines 1 and 2** (command + clock, and data). PIO0 is the I2S, PIO1 the USB host. PIO2 has only the
  NeoPixels (SM0) and already uses the GPIO window 16–47 that the SD pins need. **DMA channels 4 and 5**: 4 moves data,
  5 reloads it from a list.
- **Everything checkable on a PC is in `synth-core/src/fs/sdio.rs`** (D-3), behind an `SdBus` trait of six raw
  operations: CRCs, responses, start-up, reads and writes with retries. Tests run it on a simulated card.
- **Our own code, ported from MIT sources only** (Rabbit Hole Computing's `SDIO_RP2350`; THIRD_PARTY.md). The
  GPL-licensed ZuluSCSI and BlueSCSI may be read for ideas, never copied. carlk3's driver says it derives from
  ZuluSCSI, so it is treated the same.
- **SPI stays as the fallback:** if start-up over the SD bus fails twice, or a card keeps failing CRCs, `sd.rs` hands
  the pins to SPI0 and `embedded-sdmmc`.
- **FAT can be written; exFAT is read-only.** Writing exFAT (allocation bitmap, cluster chains, checksums) is a project
  of its own.
- *Not chosen:* faster SPI with CMD18 (a few times the old speed); 1.8 V UHS modes (the slot is 3.3 V only); MMC/eMMC.

## D-23 Sound sets, more styles, and the SID as a synthesizer

- **Three sound sets** play the generator (GEN-14): the engines (core 1's voices, factory patches), a SoundFont
  (General MIDI programs) and the SID (SID patches). Each style lists instruments per role for each set and names the
  set it is written for. The set is a playback setting, like the loaded font. It is **not part of the track id** and
  never changes the events, so `gen hash` is the same in all three.
- **The SID is driven directly, without a 6502** (ENG-14): events become register writes at their sample, and a 50 Hz
  frame tick does what C64 players do (arpeggios, sweeps, vibrato, drum programs). Voices are fixed per role: 1 chip
  has bass, lead/arp/pad and drums; 2 chips (the default, 6581) add arp, pad and hats. Live MIDI and MIDI files play
  through it too.
- **The SID renders on core 0 into the ring**, as the SoundFont does. Core 1 has neither the time nor the SRAM.
- **Styles are named by genre.** Artists appear in the docs only as inspiration; the generator imitates a style and
  never copies a melody. 3/4 and 6/8 are played only on request (`m=` in the id).
- **Old ids keep their output.** New styles are new ids; new style fields are neutral in the old rows; new draws use
  their own `derive` tags. A test pins one id per style.
- *Not chosen:* the SID as a core-1 engine; running real .sid player code for generated notes; the sound set in the
  track id; artist-named styles; SID patch editing over SysEx (later, if at all).

## D-24 Wi-Fi for network audio, through the ESP32-C6's AirLift firmware

The board plays MP3s from UPnP/DLNA servers on the home network, and internet radio (NET-1).

- **The C6 stays a co-processor** running Adafruit's nina-fw (socket commands over SPI), driven by our own small Rust
  driver. There is no Wi-Fi stack on the Fruit Jam's RP2350. The Pico Plus 2 W has no co-processor, so it runs `cyw43`
  and `embassy-net` behind the same `Net` trait.
- **Streams feed the MP3 streaming window**; nothing in the audio path changes. MP3 first; FLAC, WAV and AIFF
  through a bigger window (SPEC §14.12), and AAC. `https://` only where the network chip does TLS (the Fruit Jam's).
- **Credentials live in `/synth.json`** or the settings in flash (SPEC §15.7). They are never printed, or sent anywhere
  but the access point.
- **Clients only:** the board browses and fetches; it serves nothing.
- *Not chosen:* our own TCP/IP stack next to the C6; a patch editor over Wi-Fi (UI-5).

## D-25 Several boards, described Zephyr-style; screenless control; one settings file

The firmware runs on the Fruit Jam and on Pimoroni's Pico Plus 2 boards with their packs, and can be taken to others
(BRD-1, SPEC §15). All of them are an RP2350B with 8 MB of PSRAM.

- **Boards and shields as data** (`boards/*/board.toml`, `shields/*/shield.toml`), merged and checked by `synth-host
  board` (pin conflicts, required capabilities), which writes the pin constants, the Cargo features and `memory.x`.
  `dev/check.sh` builds every target.
- **Drivers by capability behind small traits** (`firmware/src/hal.rs`); `app/` doesn't name a pin or a chip.
- **Without a keyboard** the menu is driven by short, long and double presses, and the status is sent in Morse on a
  NeoPixel, the backlight or an LED (UI-12, UI-13).
- **One settings file, `/synth.json`** at the top of the card (Wi-Fi, start-up source, radio stations, Morse), read by
  our own small no-heap JSON reader. Boards without a card keep the same document in flash, edited from the console.
- *Not chosen:* Zephyr itself (it is C); YAML (a bigger parser for nothing JSON can't say). How the images relate to
  the boards is D-28.

## D-26 The file players' hot code in one SRAM overlay

The players on core 0 (SoundFont, SID synth, C64 tunes, MP3, trackers) never run together, and there isn't room in
SRAM for all their code. From flash, the SoundFont synth alone lost ~2,600 cycles a voice to cache misses.

- **One overlay region in SRAM** (`memory.x`), 8,232 bytes, the size of its largest member. Each member's bytes are in
  flash at 12 MiB. Members (bytes): SoundFont 5,480, SID synth 8,052, C64 tune 8,232, MP3 resampler 668, MOD 3,436,
  S3M 5,284, PSRAM set-up 1,128. Too big, and left in flash: the MP3 decoder (~35 KB), the XM player (8.9 KB), the IT player, the FLAC decoder, the 6502
  and `Sf2Synth::handle` (per event).
- **Swapped live, only between players** (`overlay::claim`): no claim held, in core 0's thread mode, never while flash
  is written. A player holds its `Claim` while it plays.
- **Entry points only:** resident code calls a member only through `overlay::entry` (`#[inline(never)]`), behind
  `overlay::check`, which panics (leaving a crash record) unless that member is loaded and claimed. The rest of the
  region holds `udf`, so a stray jump faults. `dev/check-overlays.sh` proves from the ELF that nothing else points
  into a member.
- *Measured:* the SoundFont generator at 12 voices went from 85–92 % to 49–54 % of core 0, and from hundreds of late
  blocks a minute to none; a C64 tune from 45 to 34 %.
- *Not chosen:* the SoundFont code permanently in SRAM (it would come out of core 0's stack); copying at start-up
  (players change while the board runs); a bigger region (each KB of it is a KB less stack).

## D-27 Drum machines: sample kits played as a generated SoundFont

Classic sampled drum machines, with patterns and an editor (DRM-1 … DRM-8, SPEC §16). No TB-303 mode.

- **Samples come from the user's card.** No free set with a clear licence exists for the DMX, the Linns, the SP-1200,
  the Drumulator and most others; the *IV Vintage Drum Machines* pack is for personal use. Redistributable sets exist
  for the 808 (Michael Fischer, CC0), the 909 (Janne G:son Berg, CC BY 4.0), and the Oberheim DX, the CR-78 and a
  modified 606 (oceansonmars, CC0). `dev/get-kits.sh` fetches those. No samples are ever committed. Four kits may go
  into a `--sounds` image (D-30).
- *Rejected as sources:* collections with no licence or provenance (`tidal-drum-machines`, archive.org dumps,
  `smpldsnds`), and Goldbaby's freebies (their terms bar use in a sampler).
- **A kit is played as a one-preset percussion SoundFont** built in the PSRAM from its WAVs. The SF2 synth, its voices,
  the overlay and the General MIDI drum path work unchanged; choke is SF2's `exclusiveClass`.
- **Kits are mapped on the PC** (`synth-host kits` writes one JSON map per kit), because pack names are inconsistent
  and scanning a 6,000-entry zip on the board is slow. A folder without a map is mapped on the board by the same rules.
- **A machine pattern is a `seq::Pattern`**, which already has accent, probability, ratchet, micro-timing and swing.
  Banks are JSON text.
- *Not chosen:* a separate sample-player engine on core 1 (its budget goes to the engines).

## D-28 One image for every board, made of per-capability features

- **Features are capabilities, targets are presets.** Every driver is a Cargo feature (the names in `features.txt`),
  every board is a `board-<board>` feature, and every target in `boards/targets.toml` is a feature that enables its
  board and its drivers. `synth-host board --firmware` writes them into `firmware/Cargo.toml`.
- **`auto` enables every target and is the default image** (`out/pico2plus-synth.uf2`). It detects its board and packs
  at start-up (SPEC §15.9). `/synth.json` or the settings in flash can override the guess.
  `firmware/src/boards/auto.rs` gives the same part names as a single board, with `Option`s or enums chosen once after
  the probes. Core 1's audio path is the same type on every board.
- **Per-target images remain** (`dev/flash.sh --target T`) for leaving parts out, not for choosing the board. A plain
  `cargo build` is the Fruit Jam's, which the bring-up binaries need.
- **The boards' own SRAM statics share one region** (`firmware/src/board_ram.rs`, memory.x "Board-only statics"): an
  `OVERLAY` of three NOBITS members at one address. `Board::new` zeroes its member once. Every static there is reached
  only with that member's token (`FruitJamRam`, `PicoRam`, `NoBoardRam`), which exists only after the claim.
  `dev/check-board-ram.sh` checks the ELF and the task signatures. This keeps core 0's room in `auto` within ~1.3 KB of
  the Fruit Jam's own image.
- **One `memory.x`:** the boards share their memory map (RP2350B, 16 MB flash, 8 MB PSRAM). The generator refuses
  targets whose maps differ.
- *Not chosen:* a build script that runs the generator (a plain `cargo build` would then need synth-host's code);
  per-target `memory.x` files; the CYW43 task's future in the PSRAM (atomics and DMA buffers don't work there); a
  `union` of the boards' statics (a task pool can't be named in a type on stable Rust).

## D-29 The Plus 2 W sends Morse on its own LED

On the GFX Pack's backlight the LCD went dark at every Morse gap, which made it unreadable. So on the Pico Plus 2 W the
Morse status (UI-13, SPEC §15.6) goes to the board's own LED, with or without the GFX Pack, and the backlight stays on.

- The LED belongs to the CYW43439 (WL_GPIO0), so the **chip is powered and its firmware loaded at power-up** on every
  W. Joining a network stays on demand. The cost: the chip's runner task always runs on core 0 (idle without traffic)
  and the chip draws its active current.
- The chip's `Control` is **shared behind an async mutex** by the Wi-Fi task and the Morse task. *Not chosen:* a
  command channel served by the Wi-Fi task: that task is busy for as long as a stream plays, so the LED would freeze.
  With the mutex, only a join (≤ 35 s) or a scan (≤ 10 s) makes it wait.
- If the chip doesn't start, the backlight carries the Morse. The plain Plus 2 uses GPIO25 without the GFX Pack and the
  backlight with it. The Fruit Jam uses its red LED.

## D-30 Built-in sounds: a General MIDI SoundFont and four kits in flash

Boards without a card should still get General MIDI sounds and the generator with kits. A build option, **off by
default**, puts them into flash in the same `auto` UF2 (`--sounds`, SPEC §16.14).

- **What:** TimGM6mb (GPL-2) as the **original, unmodified SF2**, 5,969,788 bytes, and the four redistributable kits of
  D-27 (TR-808, TR-909, CR-78, Oberheim DX), 871 KB. *Not SF3:* it is 2.9 MB smaller, but took 47 s to decode on the
  board, where the SF2 is copied in about 2 s. `dev/sf2-to-sf3.py` and `synth-host sounds check` stay as tools.
- **Where:** one blob (`synth_core::sounds`: magic, version, CRCs, a table of contents) at a **fixed address,
  0x1050_0000** (5 MiB), of at most 7 MiB, ending where the overlays' bytes start (12 MiB). The program must stay below
  5 MiB; it is about 3 MB. `synth-host uf2 --sounds` refuses one that doesn't fit, and memory.x asserts the rest.
- **Nothing plays from flash**, because a flash save turns XIP off. The font is copied whole into the PSRAM and then
  used like a small font from the card. A kit is copied to where a card kit's image goes.
- **Each kit is prepared on the PC:** one take per role, mono, 22.05 kHz, silence trimmed, normalised per kit to
  −1 dBFS. 22.05 kHz halves the PSRAM and the copy time, and dulls the top octave of hats and cymbals.
- **The card wins:** the built-in font and kits serve when the card has none that fits, or when one is asked for by
  name.
- **Built only from `builtin/`**, a git-ignored folder the builder fills. The repository holds the scripts, kit maps and
  credits only. THIRD_PARTY.md has each source, licence and change, and what GPL-2 asks of whoever hands out such a
  UF2.
- With the option off nothing is added. With it on, core 0's room is 448 bytes smaller.
- *Not chosen:* playing an SF3 from flash; WAVs plus maps in flash (the board would redo the PC's work at each load); a
  separate UF2 for the sounds; the sounds in the default image (GPL-2 data in every image).

# pico2plus-synth — Technical Specification

| | |
|---|---|
| Version | 1.0: describes release 1.0.0 as it is built |
| Requirements | [REQUIREMENTS.md](REQUIREMENTS.md) — IDs like `ENG-2` refer there |
| Decisions | [DECISIONS.md](DECISIONS.md) — `D-n` |
| Plan | [PLAN.md](PLAN.md) — milestones like `M8.26` |
| Measurements | [BENCH.md](BENCH.md) — cycle counts from the board |

Sections are numbered so that a task can say "read SPEC §6.2" and nothing else. Names in `code` are the names used
in the code. Something described here but not built is marked **Not in 1.0**.

---

## 1. Overview

```
 USB-C (MIDI+CDC) ─┐                                    ┌──────────── core 1 (audio only) ─────────────┐
 USB-A host ───────┤  core 0 (Embassy)                  │                                               │
 buttons ──────────┤  ┌──────────────────┐  EventQueue  │  drain events → sequencer → split the voices  │
 serial console ───┼─▶│ MIDI parser,     │─────────────▶│    ┌ its own group of voices                  │
 SD card ──────────┤  │ console, storage,│              │    └ core 0's group (doorbell interrupt)      │
 Wi-Fi ────────────┤  │ display, players,│◀────────────▶│    → parts → FX sends → FX → master           │
                   │  │ LEDs, generators │    Stats     │  write i16 stereo blocks into the DMA buffer  │
 LEDs, display ◀───┤  └──────────────────┘◀─────────────└──────────────────────┬────────────────────────┘
                   │                                                           ▼
                   └───────────────────────────────────────── PIO I2S ─▶ the board's DAC ─▶ headphones/speaker
```

Almost everything in this document lives in the `synth-core` crate and runs on both the PC (tests, `synth-host`)
and the board (D-3). One firmware image runs on the Fruit Jam and on the Pimoroni Pico Plus 2 and Pico Plus 2 W with
their packs (§15).

## 2. Repository layout

```
Cargo.toml                 workspace: crates/synth-core, crates/synth-host (firmware and vendor/rustb-vorbis excluded)
crates/synth-core/         #![no_std] library: all sound, MIDI, patches, generators          (D-3)
  src/lib.rs               module list, re-exports, constants                                (§4.1)
  src/event.rs             Event, EventKind, EventQueue                                      (§3.4)
  src/params.rs            THE parameter table                                               (§9.1)
  src/patch.rs, multi.rs   Patch, Multi, Part settings                                       (§9.2)
  src/synth.rs             Synth: owns voices, parts, FX, sequencer; process_block()         (§4.2)
  src/voice.rs             Voice: envelopes, LFOs, matrix, engine state, amp/pan             (§5)
  src/voice_alloc.rs       voice allocation and stealing                                     (§5.5)
  src/modulation/          env.rs, lfo.rs, matrix.rs                                         (§5.3, §5.4)
  src/dsp/                 building blocks: osc, blep, svf, biquad, delay_line, wavetable,
                           pitch, fastmath, rng                                              (§6, §7)
  src/engine/              mod.rs (EngineKind, EngineVoice), sub, fm, wavetable, drum,
                           filter (the filter stage sub and wavetable share)                 (§6, §13.4)
  src/fx/                  mod.rs (FxChain), chorus, delay, reverb, eq, limiter              (§7)
  src/midi/                parser, router, cc, nrpn, sysex, usb, smf (MIDI files)            (§8)
  src/storage/             slots, crc, blob, library                                         (§9.3)
  src/console.rs           serial console command parser                                     (§10)
  src/seq/                 mod.rs (Sequencer, the player), clock, pattern, hash              (§13.2, §13.3)
  src/generative/          the generators: rng, euclid, pink, maps, ca, lsystem, orbit, harmony,
                           arrange, style, compose, endless, figure, riff, jazz              (§13.6–§13.9, §13.15)
  src/sid/                 cpu, chip, synth, patch: C64 tunes and the SID sound set          (§13.16, §14.4)
  src/sf2/                 SoundFont reader, synth, subset                                   (§14)
  src/mp3.rs, ogg.rs, audio.rs, codec/, wav.rs, flac.rs, tracker.rs, s3m.rs, xm.rs, it.rs    file formats the players use              (§14)
  src/ui/                  screen text, fonts, keyboard, menus, gestures, lights, LCD, morse,
                           drum machine screen                                               (§13.11.2, §14, §16.9)
  src/kit/                 drum machine kits and banks: wav, map, image, bank, load, play    (§16)
  src/fs/                  exfat.rs, archive.rs (.zip, .tar.gz, .gz), sdio.rs (4-bit SD bus) (§14)
  src/net/                 Wi-Fi radio and UPnP: airlift, http, icy, stream, hls, ts, stations, ssdp, upnp …    (§14)
  src/config.rs, config_cmd.rs, startup.rs   the settings file `/synth.json`, settings in flash,
                           what plays at power-up                                            (§15.7)
  src/board.rs             which board and packs the image is on: probes → decision          (§15.9)
  src/sounds.rs            the built-in sounds' blob                                         (§16.14)
  src/msc.rs, usb_guard.rs the USB drive; keeping the USB stack to its clock                 (§14)
  src/testkit.rs           #[cfg(test)] render/analysis helpers                              (§12.1)
  tests/                   tests for particular mutants (`dev/mutate.sh`)
crates/synth-host/         PC tool (std): render, analyze, generate, make the firmware's files (§11)
firmware/                  separate Cargo workspace, target thumbv8m.main-none-eabihf         (§3)
  .cargo/config.toml       target, runner, linker flags
  memory.x                 RP2350 memory map: generated from boards/memory.x.in
  Cargo.toml               its [features] block is generated too: one feature per target, board, driver (§15.2)
  assets/                  binary tables made by `synth-host make-assets`, and demo.mid (checked in)
  src/main.rs              start-up order and wiring: sets up the board, splits the queues, starts core 1 and the tasks
  src/app/                 the app, board-independent: audio (core 1), console, usb, sd, start, loader, player,
                           sf2_player, sid_player, pcm, layout, library, generator, drums, buttons, codec, stacks,
                           ui_screen, morse_led, wifi, netaudio, settings, sounds, arena      (§15.3)
  src/bin/                 bench (§12.3), play and tone (bring-up tests)
  src/boards/              one file per board (fruitjam, pico_plus2, auto), probe.rs, and generated/: each target's
                           pin and size constants                                            (§15.3, §15.9)
  src/hal.rs               the traits the app uses (AudioOut, Led, Pixels, Buttons, TextDisplay, Net …)
  src/drivers/             tlv320 and pcm5100 (DACs), i2s_pio, dvi, st7567, neopixel, gpio_led, rgb_led, buttons,
                           sd, sdio, usb_keyboard, airlift, cyw43_net, no_net
  src/*.rs                 chip-level code: flash_store, clock, crash, overlay, psram, board_ram, big_stack, stats
  vendor/                  rp-pio-usb-host (PIO USB host with PRE, D-19), cyw43-firmware
boards/, shields/          board and shield descriptions, targets.toml, memory.x.in          (§15.2)
patches/                   factory/, multis/ and test/ patches as TOML                       (§9.4)
patterns/factory/          the factory drum machine bank as JSON                             (§16.6)
scenes/                    host render scripts used by tests and for listening               (§11.2)
sounds/, builtin/          sources and credits of the built-in sounds; kits and font put on the board (§16.14)
vendor/rustb-vorbis/       the Ogg Vorbis decoder, with our changes
docs/                      these documents
dev/                       setup.sh, check.sh and the checks it runs, flash.sh, serial.sh, make-sounds.sh,
                           get-kits.sh, mutate.sh, req_coverage.sh, task-*.sh
```

## 3. Firmware architecture

### 3.1 Cores and tasks (D-7)

| Core | Runs | Must never |
|---|---|---|
| 1 | Its own Embassy executor with one task, `audio` (Embassy's PIO I2S driver is async). | Block, allocate, touch flash (but §6.4's table copies) or PSRAM (§3.6), take a lock, print. |
| 0 | An Embassy executor with everything else: USB (device, serial, MIDI in and out, drive), the console, patch loading, the generator, the file players and the SD card, buttons, LEDs, the screen and the USB keyboard, Wi-Fi. It also serves the audio DMA interrupt, the display's drawing interrupt, and renders its share of the voices in the doorbell interrupt (§3.2). | Spend > 1 ms with interrupts off. |

Tasks that need hardware only some boards have are started only there (§15.9).

### 3.2 Audio loop (core 1)

Audio is rendered in blocks of `BLOCK` = 32 frames and played from two DMA buffers of `BLOCKS` = 4 blocks each
(2.7 ms). The DMA plays one buffer while core 1 fills the other. Each block's voices are split over the two cores
(D-16).

```
loop:
    for each of the buffer's 4 blocks:
        drain EVENTS and the other queues: synth.handle_event(ev)
        synth.begin_block()                                    sequencer, control-rate state
        (a, b) = synth.split_voices(share)                     two groups of about equal engine cost
        give group a to core 0 (JOB), ring its doorbell        SIO_IRQ_BELL, an interrupt on core 0
        render group b; wait for JOB_DONE
        synth.finish_block_sends(...)                          mix the parts, effects, master
        convert to i16 (rounding, saturation) → buffer
    stats.record(...); if the DMA had already finished: stats.underruns += 1
    wait for the DMA, swap the buffers
```

- Two blocks per buffer instead of four gave slightly worse worst-case load.
- The same doorbell interrupt tops up the file players' SRAM ring (`PCM`, 7 blocks) from the PSRAM ring, so a busy
  core 0 can't starve it, but not while flash is being written.
- The I2S words are i16 pairs packed into `u32`, left in the high half.
- Core 1 plays silence until `READY`, set when the DAC has been set up.
- The board sets the polyphony (`master` voice limit) to 8 voices (D-16). The core allows 16.

### 3.3 I2S and codec

- **I2S:** `drivers/i2s_pio.rs`, PIO0 state machine 0 with DMA channel 0. 16-bit samples, 48 kHz, standard I2S (MSB
  first, 1-bit delay), BCLK = 32 × 48 kHz = 1.536 MHz. Pins: the Fruit Jam uses data GPIO24, BCLK GPIO26, LRCLK
  GPIO27; the Pico Audio Pack uses data GPIO9, BCLK GPIO10, LRCLK GPIO11.
- **TLV320DAC3100** (Fruit Jam), over I2C0 at 0x18: `drivers/tlv320.rs`. Five stages: reset (GPIO22), clocks (PLL from
  BCLK, NDAC/MDAC/DOSR for 48 kHz), DAC and headphones, speaker amplifier (a setting), read-backs. Each transfer has a
  50 ms limit, so a missing or stuck codec is reported and doesn't hang the start-up. The register sequence follows
  Adafruit's TLV320DAC3100 driver. See HARDWARE.md.
- **PCM5100A** (Pico Audio Pack): no control bus, only a mute pin: `drivers/pcm5100.rs`.
- The codec's digital volume is used only for the hardware output level; all other volumes are in the core.

### 3.4 Events (GEN-1)

```rust
pub struct Event { pub frame: u8, pub kind: EventKind }          // frame: offset 0..BLOCK inside the next block
pub enum Target { Channel(u8), Part(u8) }                        // channel 0..15 goes through the MIDI router
pub enum EventKind {
    NoteOn  { to: Target, note: u8, velocity: u8 },              // velocity 0 = note off (MIDI rule)
    NoteOff { to: Target, note: u8, velocity: u8 },
    Control { to: Target, cc: u8, value: u8 },                   // raw MIDI CC, incl. 64 sustain, 120/121/123
    PitchBend { to: Target, value: i16 },                        // −8192..8191
    Aftertouch { to: Target, value: u8 },
    Program { to: Target, bank: u16, program: u8 },
    SetParam { part: u8, id: ParamId, value: f32 },              // plain units, already range-checked (§9.1)
    Clock(ClockEvent),                                           // Tick, Start, Stop, Continue
    LoadPatch { part: u8, patch: PatchRef },                     // core 0 has already put it in a slot
    Panic,                                                       // all sound off, now
    Seq(SeqEvent),                                               // sequencer transport (§13.3)
}
```

Queues are `heapless` single-producer queues from core 0 to core 1. The core's `EventQueue` type holds 256 events; the
board's main queue `EVENTS` holds 128 (SRAM). MIDI events from core 0 use `frame: 0`. A full queue drops the event and
counts it in `Stats.events_dropped`.

Whole patches don't fit in an event, so `LoadPatch` carries the part and a reference to one of two `PATCH_SLOTS`. Core
0 decodes the patch into any free slot and sets its `SLOT_FULL` flag; core 1 copies it in the next block and clears the
flag. The slots are shared by all parts.

### 3.5 Stats (core 1 → core 0)

`Stats` (`firmware/src/stats.rs`) is a struct of `AtomicU32`s: `cycles_last`, `cycles_max` (reset when read),
`core0_cycles_max` (its share of the voices), `wait_cycles_max` (core 1 waiting for core 0), `underruns`,
`events_dropped`, `non_finite`, `voices_active`, `part_activity` (bit per part), `blocks`. Core 0 reads them for the
console, the screen and the LEDs. Load is measured per buffer of 4 blocks: cycles / 512,000 at 192 MHz. An underrun
means the DMA had already finished the other buffer when rendering ended.

### 3.6 Memory (SRAM 520 KB)

Writing flash stops XIP for **both** cores, and PSRAM shares the same interface. So the audio loop, all code it calls
and all data it reads must be in SRAM. PSRAM is only for things core 1 doesn't touch.

| Use (measured) | Bytes | Notes |
|---|---|---|
| `Synth` (`.data`) | 324,768 | effect buffers, wavetable pool, sequencer (2 patterns), voices, patches |
| Hot code in RAM (`.ram_text`) | 111,488 | core 1's render and event code, interrupts that run while flash is written, memcpy, tables, the Vorbis decoder's hot functions (~4.1 KB) |
| Core 1 stack | 10,240 | a static with its own MSPLIM |
| Players' code overlay + display table | 10,280 | 8 members, the largest 8,232 |
| Task pools | 13,456 | they hold atomics, so SRAM only |
| Queues and buffers between cores, display, SDIO, fault stacks | ~15,900 | `EVENTS`, `PCM`, `CORE0_BUSES`, `OUT`, display rows and blanking lines, `sdio::RING` |
| PIO USB host code (`.data`), screen, patch slots, crash record, small | ~15,500 | |
| **Total below core 0's stack** | **~501,600** | of 512 KB: the rest is core 0's stack |
| SRAM8–9 (separate 8 KB) | 8,044 | the generator's mailbox, the SID synth |

- **Core 0's stack** is everything between the statics and the top of SRAM, with a stack limit (MSPLIM) 256 bytes above
  the statics: about 22 KB in the Fruit Jam's image and the `auto` image, 27 KB on the Plus 2 W's, 50 KB on the Plus
  2's. The linker script asserts at least 10 KB. Anything that builds large values on core 0 (a second composer, a
  patch from flash) uses `big_stack` or works in place.
- **Display:** there is no room for a frame buffer, so the display is text only with a line renderer (D-18, §14.8).
- **Core-0-only statics** go in `.psram_bss`, the top 64 KB of the PSRAM (D-20).
- **Patch copies:** only the live ones core 1 plays (`Synth`'s 8 patches and multi) and the two hand-over slots of §3.4
  are in SRAM. Every other copy (the library's buffers, patches being saved or loaded) is in `.psram_bss` or decoded
  from flash when needed. Core 1 never reads patch data from the PSRAM.
- **`.ram_text` or `.flash_text`:** `.ram_text` holds what core 1 or the interrupts above run. Code that only core 0's
  thread mode calls, and core 1's code that runs only around a flash save or a table load (lending a wavetable slot,
  making tables resident, transport events), goes in `.flash_text`. memory.x lists each. Generic code on core 1's path
  is written so that it is instantiated once (the MIDI router has a non-generic step and one loop): each
  instantiation costs SRAM.
- **Code overlays (D-26):** the players' hot code (SoundFont, SID synth, C64 tune, MP3 resampler, MOD, S3M, AAC's
  transforms) and the PSRAM set-up share one SRAM region right after the display table. Each member's bytes are in flash at 12 MiB;
  `firmware/src/overlay.rs` copies the next player's member in between players (core 0's thread mode, no player holding
  it, never while flash is written). Resident code calls a member only through `overlay::entry`, behind a check that it
  is loaded; `dev/check-overlays.sh` proves that from the ELF. Code that must run from SRAM but only once, before any
  player, belongs here and not in `.ram_text`.
- **Board-only statics:** the one image for every board holds every board's statics, but only one board runs. So those
  only the Fruit Jam uses (SD task, card watch, USB drive, USB keyboard tasks, jack task, its Wi-Fi task, the SDIO ring:
  9,088 B), those only a Pico uses (CYW43 tasks, no-card task, five buttons, its Wi-Fi task, the ST7567's state, UDP
  metadata: 9,400 B) and those only an unknown board's console uses (320 B) share one SRAM region between `.ram_text`
  and `.bss` (`OVERLAY` in memory.x, `board_ram.rs`). It is never initialised by the start-up code: the running board's
  `Board::new` zeroes it, and it is reached only with that board's token. `dev/check-board-ram.sh` proves the layout
  and the tokens from the ELF and the source. memory.x names some of these by module path, so moving such a task to
  another module means editing `boards/memory.x.in` and that script.

**Flash map** (16 MiB; memory.x from `boards/memory.x.in`):

| Address | Contents |
|---|---|
| 0–5 MiB | The program (~3 MB). The linker allows up to 12 MiB, but an image with the built-in sounds needs the program below 5 MiB, which `synth-host uf2 --sounds` checks. |
| 5–12 MiB | The built-in sounds' blob when flashed (§16.14, `synth_core::sounds::FLASH_AT`, 6.84 MB used: the font and four kits). |
| 12–14 MiB | The overlays' bytes (`OVL_LOAD`). |
| 14–16 MiB | Patches, multis, state, the User drum bank, the settings (§9.3). |

A UF2 writes only its own pages, so flashing an image without sounds leaves an earlier blob in place (unused: only the
image built with sounds reads it, and checks its CRC).

### 3.7 Cycle budget (192 MHz, D-13)

One block is 128,000 cycles on each core. The board uses 8 voices, split over both cores (D-16), so that a block has
room for 8 voices of the dearest engine and all effects. Measured (BENCH.md):

| Item | Cycles per block |
|---|---|
| One voice with its control, subtractive / FM / wavetable / drum | 7,900 / 10,500 / 13,300 / 7,000 |
| Chorus / delay / reverb | 7,090 / 8,070 / 13,840 |
| Part mix | ~5,240 |
| EQ, limiter, master | ~2,300 |
| Sequencer, average / worst | 4,500 / 17,000 |

8 held voices with all effects load core 1 to 61 % (subtractive, drums), 63 % (FM) and 79 % (wavetable) at the worst
buffer. The limit to design for is 85 % of core 1. The generators plan with voice costs (§13.1.2).

## 4. Core library

### 4.1 Constants (`lib.rs`)

```rust
pub const SAMPLE_RATE: f32 = 48_000.0;
pub const BLOCK: usize = 32;
pub const MAX_VOICES: usize = 16;
pub const NUM_PARTS: usize = 8;
pub const CONTROL_RATE: f32 = SAMPLE_RATE / BLOCK as f32;   // 1500 Hz
```

### 4.2 `Synth`

```rust
impl Synth {
    pub const fn new() -> Self;                              // default multi, all parts silent
    pub fn handle_event(&mut self, ev: &Event);
    pub fn process_block(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]);
    // the same in steps, so that another core can help (D-16):
    pub fn begin_block(&mut self);
    pub fn split_voices(&mut self, first_share: f32) -> (VoiceGroup, VoiceGroup);
    pub fn finish_block(&mut self, ...);                     // and finish_block_sends: parts → FX → master
    pub fn stats(&self) -> BlockStats;                       // voices active, part activity
}
```

It also has the calls for loading (`load_patch`, `load_multi`, `take_program_request`), for wavetables (§6.4:
`set_wavetable_source`, `set_table_hold`, `lend_table`, `give_back_table`), and `sequencer()` (§13.3).

Order of a block: (1) apply the events; (2) the sequencer's events for this block; (3) control-rate state for each
active voice; (4) render the voices into their part's dry bus and FX send buses; (5) the FX chain; (6) master EQ,
volume, limiter. A note-on starts at its event's `frame`; every other event acts at the start of the block. `Synth`
needs neither `std` nor `alloc` and has no internal references, so it can live in a `static`.

## 5. Voices and modulation

### 5.1 Voice

A `Voice` holds its part, note, velocity (0–1), age (note-on counter, for stealing), state (idle, playing, released,
stealing), three `Env`s, two `Lfo`s, the `EngineVoice` (§5.2), pitch and glide state, amp and pan smoothers and its
start offset in the block. After the engine renders its mono block, the voice applies amp (amp envelope × velocity
× matrix amp) and constant-power pan into the part's stereo buses. Glide takes `glide.time` seconds whatever the
interval.

### 5.2 Engines

Engines use **enum dispatch** (no trait objects, no heap):

```rust
pub enum EngineKind { Sub, Fm, Wavetable, Drum }             // stored in the patch as param "engine"
pub enum EngineVoice { Sub(SubVoice), Fm(FmVoice), Wavetable(WtVoice), Drum(DrumVoice) }

// every engine module provides the same functions:
fn note_on(&mut self, p: &Patch, note: u8, velocity: f32, legato: bool, seed: u32);
fn note_off(&mut self);
fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx, pool: ...); // once per block: coefficients
fn render(&mut self, out: &mut [f32; BLOCK], pool: ...);                    // per sample, mono, nominal peak ±1.0
```

`ModValues` is an array indexed by `Dest` (§5.4) holding each destination's **offset** for this block (matrix slots +
fixed MIDI routings), in the destination's unit; the engine adds it to its own patch value. `VoiceCtx { note: f32,
a4_hz: f32 }` gives the fractional note after part transpose, fine tune and glide (before the `Pitch` offset), because
the voice, not the engine, owns those. `pool` is the wavetable pool (§6.4). Engines never read MIDI state directly. An
engine can also say that it is a one-shot (ignores note-off: drums), that it is done, and where it pans.

**Adding an engine** = a module in `engine/`, a variant in both enums, its parameters in `params.rs`, at least one
factory patch, tests (§12.2), a bench line, and its cost in the voice split and in `Composer::learn` (§13.1.2).

### 5.3 Envelopes and LFOs (MOD-1, MOD-2)

- `Env`: ADSR, times 0.5 ms–20 s, sustain 0–1. All three stages are one-pole curves `y += (target − y) · c`
  with `c = 1 − exp(−1 / (τ · fs))`:
  - **Attack** aims at 1.2 and stops at 1.0 (like an analog capacitor charging); τ = attack / ln 6, so it
    reaches 1.0 exactly at the attack time. Then decay starts.
  - **Decay** aims at the sustain level; **release** aims at 0. For both, the time is how long the distance to the
    target takes to shrink to 1/1000 (−60 dB): τ = time / ln 1000.
  - Release ends (state idle, output 0) when the level is below 1e-4 (−80 dB). A note-off during attack or decay
    releases from the current level; a note-on during release restarts the attack from the current level.

  Computed per sample for the amp envelope (avoids zipper noise at fast attacks) and per block for the others.
  Velocity scales the level: `level × (1 − s + s × velocity)` with `s` the envelope's `velocity` parameter.
- `Lfo`: per block. Shapes sine, triangle, saw up, square, sample-and-hold (`dsp::rng`). Rate 0.01–50 Hz, or synced to
  the clock: 1/1, 1/2, 1/4, 1/8, 1/16, 1/32, dotted 1/4–1/16, triplet 1/4–1/16. Delay and fade-in, 0–5 s each. Phase
  reset on note-on if `retrigger`.

### 5.4 Modulation matrix (MOD-3, MOD-4)

8 slots per patch: `source`, `dest`, `amount` (−1…+1). Worked out once per block per voice:
`offset = Σ amount × source × dest_scale` (the engine adds it to the patch value, §5.2), where `dest_scale` is the
destination's full range (48 semitones for pitch, 10 octaves for cutoff).

| Sources (`Src`) | Destinations (`Dest`) |
|---|---|
| None, Env1 (amp), Env2 (filter), Env3 (mod), Lfo1, Lfo2, Velocity, Key (−1 at C−1 … +1 at G9, 0 at C4), ModWheel, PitchBend, Aftertouch, Expression, Cc1, Cc2 (assignable: CC 16 and 17 by default), Random (per note) | Pitch, Osc1Pitch, Osc2Pitch, Osc1Level, Osc2Level, NoiseLevel, PulseWidth, Cutoff, Resonance, WtPos1, WtPos2, FmIndex (all modulator levels), FmOp1Level…FmOp4Level, Amp, Pan, Lfo1Rate, Lfo2Rate |

The destinations FxSend1…3 exist in the enum (their numbers are stored in patches) but have no effect: Not in 1.0.

Fixed routings that are always present (not slots): pitch bend → pitch (range in patch), Env2 → cutoff (amount
in patch), key tracking → cutoff, mod wheel → Lfo1 → pitch (amount in patch, classic vibrato).

### 5.5 Voice allocation (VOI-3 … VOI-7)

On a note-on for a part, the first of these that applies:

1. In mono or legato mode, the part's voice.
2. The voice already playing the same note on the same part (retrigger).
3. If the part is at its `max_voices`: its own quietest released voice, else its oldest playing one, else it replaces a
   note still waiting for a stolen voice.
4. An idle voice.
5. The quietest released voice of any part.
6. The oldest playing voice of the part *most over its reserve* (voices used − reserved). Another part's reserve is
   never taken; the requesting part may steal from itself.

If none applies the note is dropped. A stolen voice fades out linearly over 2 ms, and the new note starts when the fade
ends (it waits in a one-slot `pending` on the voice). The sustain pedal keeps notes playing until pedal up.

## 6. Engines

### 6.1 Subtractive (ENG-1)

Per voice: osc1, osc2 (shape saw/pulse/triangle/sine; octave −2…+2, semi −12…+12, fine ±100 cents), sub osc
(square, −1 octave of osc1), noise (white, `dsp::rng`), mixer levels, then filter (§6.2), then out.
- Phase accumulators are `f32` 0–1 (`phase += inc; if phase >= 1 { phase -= 1 }`).
- Saw and pulse use **PolyBLEP** (two-sample polynomial) at each discontinuity, triangle uses PolyBLAMP, sine the
  polynomial `fastmath::sin_cycles`.
- Hard sync: when osc1 wraps, osc2's phase is reset. The reset gets a BLEP correction (one-sided, scaled to the jump)
  when osc2 is a saw; other shapes are not corrected.
- Pulse width 5 %–95 %.

### 6.2 State-variable filter (ENG-2)

Topology-preserving-transform SVF (Simper/Cytomic form). `dsp/svf.rs` is the filter; `engine/filter.rs` is the stage
with drive, envelope and key tracking that the subtractive and wavetable engines share. From cutoff `fc` (Hz, clamped
20…0.45·fs) and resonance `r` (0–1):

```
g  = tan(π · fc / fs)          (a 257-point table, error < 0.03 %)
k  = 2 − 2 · 0.97 · r           (D-15: full resonance stays just below self-oscillation; never negative damping)
a1 = 1 / (1 + g·(g + k));  a2 = g · a1;  a3 = g · a2
```
Per sample:
```
v3 = x − ic2;  v1 = a1·ic1 + a2·v3;  v2 = ic2 + a2·ic1 + a3·v3
ic1 = 2·v1 − ic1;  ic2 = 2·v2 − ic2
low = v2;  band = v1;  high = x − k·v1 − v2;  notch = low + high
```
- The coefficients are recomputed every 8 samples, with the cutoff gliding in octaves across the block (no zipper
  noise).
- Drive > 0 puts a soft clip on the input: with g = 1 + 4·drive and y = g·x, `y / (1 + |y|) · (1 + 1/g)`.
- Filter envelope amount ±8 octaves; key tracking is measured from C4.

### 6.3 FM (ENG-4)

4 operators. Each: ratio (0.5, 1…16 in 0.01 steps) or fixed frequency (1 Hz–8 kHz), fine (±50 cents), level
(0–1), its own ADSR (per block, linear interpolation inside the block), velocity sensitivity. Phase is an `f32`
accumulator 0–1; sine lookup with linear interpolation from a 1024-entry table. Phase modulation: a modulator's output
`m` (−1…1 × level) adds `m × 2` cycles (`MAX_INDEX_CYCLES`, an index of 4π) to its target's phase. Feedback on
operator 4: `fb × (y[n−1] + y[n−2]) / 2`. Carrier outputs are summed and divided by the carrier count.

Algorithms (`a → b` means a modulates b; carriers are the ones that reach the output):

| # | Routing | Carriers |
|---|---|---|
| 1 | 4 → 3 → 2 → 1 | 1 |
| 2 | (3 + 4) → 2 → 1 | 1 |
| 3 | (4 → 3) + 2 → 1 | 1 |
| 4 | 4 → 3, 2 → 1 | 1, 3 |
| 5 | 4 → 1, 4 → 2, 4 → 3 | 1, 2, 3 |
| 6 | 4 → 3 → 2, 1 | 1, 2 |
| 7 | 4 → 1, 2, 3 | 1, 2, 3 |
| 8 | none | 1, 2, 3, 4 |

Operators are rendered from 4 down to 1, so modulators are done before their targets. The algorithm table is data:
`const ALGORITHMS: [Algorithm; 8]`, a bit mask of modulators per operator and a carrier mask.

### 6.4 Wavetable (ENG-6)

- **Table format:** `WT_FRAMES = 16` frames. Each frame has `WT_LEVELS = 7` mip levels; level `L` has
  `512 >> L` samples (512, 256 … 8) and holds harmonics up to `(512 >> L) / 4` (128 at level 0). Samples are
  `i16`. One table = 16 × 1016 × 2 bytes ≈ 32 KB.
- **Storage:** all tables are in flash (`firmware/assets/wavetables.bin`, made by `synth-host make-assets`). The
  **pool** in SRAM holds 4. When a patch needs a table that isn't resident, core 1 copies it from flash into a slot,
  1,024 samples (2 KB) per block. (Core 0 can't do it: it would write the pool while core 1 reads it.) The oscillator
  is silent until the table is complete, ~11 ms. The slot taken is an empty one, else the least recently used one that
  no part needs, else the least recently used. The file players can borrow a slot (`lend_table`); that slot is never
  taken.
- **Playback:** per block the mip level comes from the phase increment: the lowest level whose top harmonic stays
  below 0.45 fs. Per sample: the two frames `⌊pos⌋` and `⌊pos⌋+1` are blended by `pos − ⌊pos⌋`, then read with
  **4-point Hermite** interpolation (linear leaves images only 20–30 dB down). Position 0–1 maps to frames 0–15.
- **Factory tables (16):** saw-square, pulse-sweep, sine-saw, vowels, resonant, odd-even, drawbars, primes, comb,
  brightness, triangle-saw, hollow, tilt-up, growl, noise-band, octaves. `dsp::wavetable::generate` makes them. Each
  frame is defined by harmonic amplitudes and phases, so the band-limiting is exact (levels just drop harmonics).
  Dense tables (formants, noise band, tilt) use **Schroeder phases** (π·k²/N) so their crest factor stays low.
- **Aliasing** in the audible band at high notes: ≤ −40 dB for saw, square and triangle tables, −31 … −36 dB for dense
  tables. That is a limit of the format; 8× tables would fix it.
- A voice has two wavetable oscillators (the second with semi ±24 and fine). The filter, envelopes and matrix are the
  same as in §6.1.

### 6.5 Drum (GEN-3)

Specified in §13.4: ten synthesized instruments, one-shot voices, parameters 600–699.

## 7. Effects (FX-1 … FX-5)

Each part has three send levels (chorus, delay, reverb), so there are three stereo send buses. Each effect
reads only its own send bus (they are in parallel, not in series), and the three outputs are added to the dry
mix. Each effect has an on/off switch with a 5 ms crossfade (FX-3). An effect whose input and tail have been silent
(below −100 dBFS for 2,048 samples in the chorus, 26,000 in the delay, 9,600 in the reverb) sleeps and costs nothing
until something is sent to it.

### 7.1 Chorus/flanger
Two (stereo) modulated delay lines of 1,024 f32 samples. Delay 1–20 ms in chorus mode, swinging by ±half of it times
the depth. Flanger mode uses a quarter of the delay, sweeping 0–2 ×, with feedback ±0.9. LFO 0.05–5 Hz, with a 90°
offset between left and right, computed at the ends of each block. Fractional delay by linear interpolation.

### 7.2 Stereo delay
Two i16 delay lines of 18,000 samples (375 ms, a dotted eighth at 120 BPM; D-20) each. Time in ms (10–375) or synced
to `master.tempo`; longer times, synced ones too, are clamped to the line and never wrap. Feedback 0–0.95. One-pole
low-pass damping in the feedback path (coefficient 1 − 0.85·damping). Ping-pong mode: the input goes to the left line
and the lines feed each other. Time changes glide (the read pointer is smoothed, τ ≈ 50 ms), so they bend the pitch
and don't click.

### 7.3 Reverb
8-line **feedback delay network**. Delay lengths 1087, 1283, 1493, 1699, 1913, 2129, 2341 and 2557 samples (mutually
prime, 14,502 f32 ≈ 58 KB), scaled 0.5–1 by `size`. An 8×8 Hadamard mixing matrix (fast in-place butterflies). Per
line a one-pole damping low-pass (coefficient 1 − 0.8·damping) and a gain from the decay time (RT60 0.2–20 s):
`g = 10^(−3·len / (RT60·fs))`. The input goes through a pre-delay of up to 100 ms (an i16 line of its own) and two
series all-passes (142 and 379 samples, gain 0.6) for diffusion, with the sign alternating per line. Outputs: 0.35 ×
the sum of lines 0, 2, 4, 6 (left) and 1, 3, 5, 7 (right).

### 7.4 Master
3-band EQ (low shelf 200 Hz, peaking 1 kHz, high shelf 5 kHz; ±12 dB; RBJ biquads, coefficients updated only on
change), master volume, then a **limiter**: peak detector with **instant** attack and 100 ms release, threshold
−1 dBFS, no look-ahead, followed by a hard clip at ±1.0 as a last guard. The attack must be instant: without
look-ahead, a 1 ms attack lets one-sample peaks of stacked saws through to the clip.

## 8. MIDI (MID-*)

### 8.1 Parser
`MidiParser::push(byte) -> Option<MidiMessage>`. Handles running status, real-time bytes (0xF8–0xFF) at any
position without breaking the current message, and SysEx into a fixed buffer of 2,400 bytes (`SYSEX_MAX`, enough for a
packed multi dump). Longer messages are dropped and counted; the parser resyncs at the next status byte. USB-MIDI
packets (4 bytes, cable/CIN) are unpacked by `midi::usb::packets` (pure code, host-tested) and fed byte by byte by the
firmware.

### 8.2 Router
Maps a channel message to the parts listening on that channel (and within their key/velocity range). Program change
and bank select (CC 0/32, remembered per channel) apply to every part on that channel. CC 64 ≥ 64 is sustain. CC 120 =
all sound off (immediate, with the 2 ms steal fade so it doesn't click, AUD-7), 123 = all notes off (release), 121 =
reset controllers.

The synth queues program changes (`take_program_request`) and core 0 loads the patch from flash (§3.4). On the board a
MIDI program change always plays from the **factory bank**, whatever the bank select; user patches load with the
console's `patch` command (§10).

### 8.3 CC map (MID-5)
Fixed: 1 mod wheel, 7 part volume, 10 pan, 11 expression, 64 sustain, 71 resonance, 72 release (amp), 73 attack
(amp), 74 cutoff, 75 decay (amp), 76 Lfo1 rate, 77 Lfo1 → pitch depth, 91 reverb send, 93 chorus send, 94 delay
send. More assignments come from the `cc` column of the parameter table. CC values map onto the parameter's range
with its curve (§9.1).

### 8.4 NRPN
NRPN number (CC 99/98) = the parameter's `nrpn` (MSB = group, LSB = index). Data entry CC 6/38 gives a 14-bit
value mapped onto the range. Data increment/decrement (CC 96/97) step by one unit of the 14-bit value, after a data
entry. A new NRPN number forgets the value; an RPN number (CC 100/101) deselects the NRPN.

### 8.5 SysEx (MID-6)

**Not connected in 1.0:** the core implements and tests this, but the firmware's USB MIDI input ignores SysEx.

`F0 7D 4A 53 <dev> <cmd> <data…> <checksum> F7` — `7D` is the MIDI non-commercial ID, `4A 53` = "JS", `dev` =
device id (0–15, 7F = all). `checksum` = (sum of `cmd` and data bytes) & 0x7F, two's complement. 14-bit values are
MSB first. Binary payloads (patches) are packed 7 bits per byte: 8 bytes carry 7, first a byte of high bits (bit i is
the top bit of byte i), then the 7 low parts.

| cmd | Meaning | Data |
|---|---|---|
| 01 / 02 | Version request / reply | — / ASCII version string (`pico2plus-synth 1.0.0`) |
| 10 / 11 | Patch request / dump | bank, slot / bank, slot, packed patch |
| 12 / 13 | Part edit buffer request / dump | part / part, packed patch |
| 20 / 21 | Multi request / dump | slot / slot, packed multi |
| 30 | Set parameter | part (0–7, 7F = global), id (2 bytes, 14 bit), normalised value 0–16383 (2 bytes, §9.1 curve) |
| 40 | Store edit buffer | part, bank, slot |
| 7E / 7F | ACK / NAK | cmd being answered, error code (1 checksum, 2 unknown, 3 bad address, 4 empty, 5 corrupt, 6 storage, 7 malformed) |

Messages for another device id (not ours, not 7F) and other manufacturers are ignored. Implemented in `midi::sysex`
(`respond`).

## 9. Parameters and patches

### 9.1 Parameter table (D-9)

```rust
pub struct ParamId(pub u16);                     // stable for ever: never renumber or reuse
pub struct ParamDef {
    pub id: ParamId,
    pub key: &'static str,                       // "filter.cutoff" — lower case, dot-separated, used in TOML and console
    pub name: &'static str,                      // "Filter cutoff" — for display
    pub scope: Scope,                            // Patch | Part | Fx | Master
    pub min: f32, pub max: f32, pub default: f32,
    pub curve: Curve,                            // Linear | Exp (for Hz and seconds) | Int | Enum(&'static [&'static str]) | Bool
    pub unit: Unit,                              // None | Hz | Sec | Ms | Semi | Cents | Db | Percent
    pub cc: Option<u8>,
    pub nrpn: u16,
}
pub static PARAMS: &[ParamDef] = &[ /* one row per parameter */ ];
pub fn def(id: ParamId) -> Option<&'static ParamDef>;   // None for unknown ids (they come from SysEx/flash)
pub fn by_key(key: &str) -> Option<&'static ParamDef>;  // and by_cc, by_nrpn
pub fn from_normalised(d: &ParamDef, x: f32) -> f32;   // 0..1 → plain, using the curve
pub fn to_normalised(d: &ParamDef, v: f32) -> f32;
pub fn quantise(d: &ParamDef, v: f32) -> f32;          // clamp, round Int/Enum/Bool, NaN → default
pub fn scope_index(id: ParamId) -> Option<(Scope, usize)>;   // dense index within the scope (array storage)
```

Id ranges: 0–99 common voice (engine, glide, mode, amp, pan, pitch-bend range), 100–199 envelopes and LFOs,
200–299 matrix, 300–399 subtractive and filter, 400–499 FM, 500–599 wavetable, 600–699 drum, 1000–1099 part,
1100–1199 FX, 1200–1299 master. A test checks ids are unique and sorted, keys are unique, `min ≤ default ≤ max`.
`synth-host params` prints the table as `docs/PARAMS.md` (generated: don't edit by hand).

### 9.2 Patch and multi

```rust
pub struct Patch { pub name: [u8; 16], values: [f32; NUM_PATCH_PARAMS] }   // plain units, indexed by scope_index
pub struct Part  { values: [f32; NUM_PART_PARAMS] }                          // the Part-scope rows (part.*)
pub struct Multi { pub name: [u8; 16], pub parts: [Part; NUM_PARTS], fx: [f32; NUM_FX_PARAMS], master: [f32; NUM_MASTER_PARAMS] }
```

The value arrays are private, so every value has passed through `params::quantise`: `Patch::get(id) -> f32` and
`Patch::set(id, v) -> bool` (clamps and rounds; `false` for an id of another scope). A part's settings (channel,
bank/program, volume, pan, transpose, tune, key range, velocity range, sends, max/reserved voices) are Part-scope
rows of the table (D-9), read through `Part::get` or typed helpers (`channel()`, `key_range()` …); voice mode is
the patch's `voice.mode`. `Part::new(i)` listens on channel i + 1.

**Serialised form** (flash, SysEx; D-10): `version: u8` (1), then in `postcard` encoding the name and a list of
`(id: u16, value: f32)` pairs for the values that differ from the default. Loading starts from defaults, applies the
pairs and ignores unknown ids (PAT-4). A patch is at most 1 KB, a multi 2 KB (its parts, each with its patch name,
then the master values, then the effects).

**Saved patches keep only what their engine uses:** `to_bytes` writes the common parameters (ids 0–299) and the
patch's own engine's (`patch::stored_for`: 300–313 subtractive, 314–399 filter for subtractive and wavetable, 400s FM,
500s wavetable, 600s drum); the rest load as defaults. So the largest patch (FM, ~820 bytes) fits its 1 KB slot
however many engines there are. A new filter parameter goes in 320–399; a new subtractive-oscillator parameter needs
this rule updated.

### 9.3 Flash storage (PAT-3, PAT-6)

The last 2 MB of flash hold what the board saves (offsets from 0x1000_0000; the whole flash map is in §3.6):

| Offset | Size | What |
|---|---|---|
| 0xE0_0000 | 1 MiB | user patches, banks 0–3 × 128 (`PATCH_STORE`, 128 sector pairs) |
| 0xF0_0000 | 64 KB | 16 multis (`MULTI_STORE`) |
| 0xF1_0000 | 8 KB | power-up record (`STATE_STORE`) |
| 0xF1_2000 | 104 KB | the drum machine's User bank (`DRUM_BANK_STORE`, 2 × 13 sectors) |
| 0xF2_C000 | 16 KB | the settings in flash (`SETTINGS_STORE`, 2 × 2 sectors; §15.7) |
| 0xF3_0000 – 16 MiB | ~832 KB | free (the last page is picotool's RP2350-E10 block, never written: `synth-host uf2`) |

`STORAGE_BASE..STORAGE_END` (`storage::library`) covers the patches through the settings; `flash_store` erases and
programs nothing outside it, and compile-time asserts keep it below the last 4 KB and the overlays below 14 MiB.

**Patches and multis** (`storage::slots`). A sector of 4 KB holds 4 patch slots (1,019 bytes each) or 2 multi slots
(2,040 bytes each), and exists in two copies (A/B). A copy = `magic "JSP1" | sequence u32 | crc32 u32 | slot records`,
a slot record being `length u16 | payload` (length 0 = empty); the CRC covers everything after the header. Writing:
copy the newest copy to RAM, change the slot, erase and write the *older* copy with sequence + 1. Reading: take the
copy with a valid CRC and the highest sequence (wrapping compare). So a power cut can only lose the slot being
written.

**The factory bank** is bank 4, read-only, from `firmware/assets/factory.bin` (`"JSF1"` + patches, then `"JSM1"` +
multis).

**The User bank and the settings** (`storage::blob::BlobStore`, REQ DRM-5): one blob in two copies (A, B); for the User
bank 13 sectors each (52 KB; the largest bank text is 48 KB). A copy = `magic "JSB1" | sequence u32 | length u32 |
crc32 u32 | text`; the CRC covers sequence, length and text. Saving writes the copy that is not the newest valid one:
erase the sectors the text needs (the header's first), program the text, then the header, then read it back. A failure
or power cut at any point leaves that copy invalid, so the blob saved before is read. Reading takes the valid copy with
the newer sequence.

Erase and program run on core 0 with XIP off, which is why core 1 must run from SRAM (§3.6). `storage::` holds the
pure logic (tested on the PC with a fake flash), `firmware/src/flash_store.rs` the hardware calls.

### 9.4 Factory patches (PAT-5)

`patches/factory/<nnn>-<name>.toml` (44 patches) and `patches/multis/` (4 multis):
```toml
name = "Warm Pad"
engine = "sub"
"osc1.shape" = "saw"
"filter.cutoff" = 1200.0
"env1.attack" = 0.8
```
Keys are parameter keys; enum values by name. `synth-host make-assets` converts them into
`firmware/assets/factory.bin`; a test fails if the file isn't up to date.

Patches 001–032 are melodic, 033 is the generator's drum kit (§13.4), 034–037 the modelled drum machines (§16.7) and
038–041 the dub techno, lo-fi and garage sounds (§13.15.10–12) and 042–044 the harpsichord, clavinet and log drum
(§13.15.13).

## 10. Serial console (UI-3)

The board's USB serial port (CDC-ACM, beside USB MIDI and the mass-storage drive). A command per line (CR or LF);
replies are text lines, errors start with `err`. The board also prints the stats line once a second (`stats off`
stops it), echoes incoming USB MIDI, and prints status lines (start-up, players, the card). `help` prints this list.
The dispatcher is `command` in `firmware/src/app/console.rs`, which hands groups of commands to the modules they
belong to (`library`, `drums`, `wifi`, `netaudio`, `morse_led`, `ui_screen`).

| Group | Commands |
|---|---|
| Play | `gen [track id]` (start the generator: a new seed, or the track id printed for an earlier one), `gen stop` (the generator alone, whichever is playing: engines, font or SID; files and the drum machine play on), `stop` (the generator, file players, live font/SID, the drum machine), `panic` (all sound off, §13.11.2), `next` / `section` / `energy` / `style` (the gen-mode buttons), `len <bars>` (0: whole tracks), `tempo <40-240>`, `hash` (the playing track's event hash), `gen kit [on\|off\|<kit>]` (the generator's drums on a sample kit: `<kit>` loads it as `dm kit`, `on` the drum machine's kit, `off` the generator's own drums, bare: status; §16.12) |
| Files | `ls [folder\|archive]` (no folder: `/synth`), `play [file]` (a MIDI file, module, SID tune, MP3, Ogg, FLAC, WAV …, §14; no file: the built-in demo; `play http://…`: a network stream, below), `crc <file>`, `eject`, `usb [on\|off]` (lend the card to the PC as a drive) |
| Font | `sf [path]` (load a font; no path: the font start-up would choose from `/synth/soundfonts/`, §15.7), `sf builtin` (the built-in font in flash, §16.14), `sf off`, `sf live` (USB MIDI plays the font), `sf status`, `sf gen on\|off`, `sf voices N` |
| SID | `sid [status]`, `sid gen on\|off`, `sid live`, `sid midi on\|off`, `sid chips 1\|2`, `sid model 6581\|8580` |
| Drum machine | `dm` (status), `dm kit <name>`, `dm kits`, `dm map <kit>`, `dm bank <file>\|factory\|user`, `dm pat <n>`, `dm chain <n>\|off`, `dm tempo <bpm>\|off`, `dm swing <%>\|off`, `dm start\|stop`, `dm next`, `dm fill`, `dm edit` (the grid editor, §16.9), `dm pads` (the keyboard plays the kit, §16.13), `dm save` (the bank, with the editor's pattern, as the User bank in flash) (§16.8) |
| Patches | `patch <part> <bank> <slot>`, `save <part> <bank> <slot>` (part 1–8, bank 0–3 user, 4 factory, slot 0–127), `multi load [f]<n>` (`f`: a factory multi), `multi save <n>` (0–15), `multi delete <n>` (empties a user slot, power-cut safe like a save, in the same flash session; refuses factory `f<n>` and an empty slot; the power-up multi can be deleted too, clearing the power-up record first, so nothing is restored at power-up: "multi 15 deleted; nothing is restored at power-up now"), `multi list` (slots, last, restored, save timings); parsed by `synth_core::console::parse` |
| Wi-Fi | `wifi` / `wifi status`, `wifi scan` (the networks in reach), `wifi join` (the network in `/synth.json`), `wifi join SSID PASSWORD` (builds without a card and the `auto` image: until a restart, or for good after `config save`), `wifi off` (§15.8) |
| Settings | `config` / `config show` (where the settings in use came from, the flash copy, then every key: `wifi.ssid`, `wifi.password` shown as `***`, `start.source\|set\|style\|font\|drums`, `drums.kit\|bank`, `morse.wpm\|send\|repeat`, `board`, `packs`, `radio.N`), `config get KEY`, `config set KEY VALUE` (checked as the file's reader checks it; `"…"` for spaces at the ends, `""` empty; `radio.N URL NAME`, `radio.N` alone removes it), `config save` (the settings in use into flash; from the card's file only `board`, `packs` and the keys set), `config clear` (forget the flash copy) (§15.7 "Settings in flash") |
| Network | `play http[s]://…` (a stream), `radio` (the stations, those of `/synth.json` first, numbered), `radio <n\|name>` (play one), `net` / `net ls [/server/folder]` (search for media servers, list), `net play </server/folder/track>`, `net next`, `net stats` (the stream's reading over the last 10 s) |
| MIDI | `clock on\|off` (MIDI clock out), `follow on\|off` (follow MIDI clock in) |
| Audio | `spk [auto\|on\|off]` (speaker; bare: the jack's state), `codec <page> <reg> [value]` (hex) |
| Show | `stats on\|off` (once a second: core 1 load and worst buffer, core 0's voice job, voices, parts, underruns, events dropped, non-finite blocks, stacks), `display on\|off\|auto\|status`, `morse [off\|errors\|changes\|on\|all\|wpm N\|repeat S]` (red LED; `on` = `changes`; `repeat S`: seconds before the status is said again, 0 never, default 60; bare: say the status again; §15.6), `version`, `help` |
| Keyboard | `key <name>...` (feed menu keys: `up down left right pgup pgdn home end enter esc` …), `keys on\|off\|stats [clear]\|idle N` |
| System | `sd [speed\|writetest\|spi\|bus [24\|1bit]\|trace\|nospi [off]]`, `psram [test]`, `stack [reset]`, `overlay`, `crash [clear\|test …]`, `gpio [n…]` (per GPIO 0–47, none given: all: IO_BANK0 FUNCSEL by name and the out/oe/in overrides; the pad's IE, OD, ISO, PUE, PDE, SCHMITT and drive; SIO in, OE and out; what reaches the pad (`at pad in oe out`, from GPIOn_STATUS); and each enabled PIO state machine whose OUT/SET/side-set range covers the pin; `firmware/src/gpio_diag.rs`), `b` (restart into the USB bootloader; `dev/flash.sh` uses it) |

The core library has a second, host-tested command set (`console::run_line`: `voices`, `parts`, `get`/`set` by
parameter name, `note`, `bench`) that the board doesn't use. On the board parameters are set over MIDI (CC/NRPN, §8);
the stats line gives the voice count and a bit per part with a sounding voice.

## 11. Host tool (`synth-host`)

### 11.1 Commands

| Command | What it does |
|---|---|
| `render <scene.toml> -o out.wav` | Render a scene (§11.2). `render --kit …` or `--patch …` with `--bank …` renders a drum machine bank on a kit or a patch (§16). |
| `analyze <file.wav>` | Pitch, RMS, peak, DC, crest factor, top FFT peaks. Its measuring code (`src/analysis.rs`) is a copy of the testkit's, because the testkit is test-only inside the `no_std` crate. |
| `gen "<track id>" …` | Generate tracks to WAV, MIDI, event list or hash, in any sound set (§13.11.3). |
| `midi`, `mod`, `sid`, `sid-midi`, `mp3`, `ogg` (also `audio`: AAC, FLAC, WAV, AIFF too), `sf2` | Play a file to a WAV as the board does (§14). `midi`, `mod` and `sid` also take `archive.zip:path`. |
| `ls-archive` | List an archive's files (§14.10). |
| `kits` | Check and list drum machine kits (§16). |
| `params [-o file]` | Write docs/PARAMS.md. |
| `make-assets` | Write `firmware/assets/`: factory.bin, drums.json, wavetables.bin. |
| `sysex <patch.toml> -o x.syx` | A patch as SysEx, to a part (`--part N`) or a user slot (`--store BANK SLOT`). |
| `board <target>` / `board --firmware` | Show a target / regenerate the firmware's board files (§15.2). |
| `uf2` | Make a UF2 from the firmware's ELF, with checks (size, no software `f64` routines; `--sounds` adds the built-in sounds, `--abs-block` the RP2350-E10 block). |
| `sounds build`, `check`, `info` | The built-in sounds' blob (§16.14). |
| `tone <note> <seconds> -o out.wav` | A sine. |
| `--version` | The version. |

Not in 1.0: a benchmark on the PC. Cycle counts come from the board (§12.3).

### 11.2 Scene format
```toml
seconds = 4.0
[parts.1]
patch = "patches/factory/001-warm-pad.toml"
channel = 1
[[events]]
at = 0.0
note = { part = 1, key = 60, velocity = 100, length = 2.0 }
[[events]]
at = 1.0
set = { part = 1, key = "filter.cutoff", value = 400.0 }
```

A scene may also have one **pattern** for the sequencer (§13.5), started at `start` (seconds, default 0)
and looping to the end. Steps: `x` note, `X` accented note, `.` rest; spaces and `|` are ignored. Per track:
`part`, `note`, optional `velocity` (100), `gate` (in 1/8 steps, 4), `div` (`1/8`, `1/16` (default), `1/32`,
`1/16t`). See `scenes/pattern.toml`.
```toml
[pattern]
tempo = 128.0          # BPM, 40–240
swing = 54             # %, 50–75 (optional)
bars = 1               # 1–4 (optional)
[[pattern.tracks]]
part = 1
note = 36
steps = "X... x... X... x..."
```

## 12. Testing

### 12.1 testkit (`#[cfg(test)]`)
`synth-core/src/testkit.rs`: `render_patch(patch, notes, seconds) -> Vec<(f32, f32)>` (a note is start, length, key,
velocity), `left`/`right`/`mono`, `sine`, and measurements on `&[f32]`: `pitch_hz` (`None` if there is no pitch),
`rms`, `peak`, `dc`, `db`, `max_step` (largest jump between samples, for clicks), `fft_magnitudes`, `top_peaks`,
`energy_db_above(x, hz)`, `aliasing_db(x, f0)`, `decay_time(x, db_drop)`, `assert_finite`.

### 12.2 Required tests per kind of change
- **Oscillator/engine:** pitch within ±1 cent at notes 24, 60, 96; no NaN; peak ≤ 1.0 nominal; aliasing: for
  notes up to ~3.1 kHz (choose f0 that doesn't divide 48 kHz), the non-harmonic energy **below 10 kHz** is at
  least 40 dB below the fundamental, and clearly lower than a naive oscillator's. (Measured over the whole band,
  2-point PolyBLEP only reaches about −25 dB at 3 kHz; its residue sits near Nyquist.)
- **Filter:** −3 dB point within 5 % of cutoff (low-pass, r = 0) at 100 Hz, 1 kHz, 10 kHz; stable (finite, bounded)
  with r = 1 and sweeping cutoff for 10 s; the bare SVF (`dsp/svf.rs`, without D-15's cap) self-oscillates at r = 1
  (after one impulse, output RMS stays > 0.01 for 1 s).
- **Envelope/LFO:** timings within 2 %; levels; reaches idle after release.
- **Voice allocation:** scripted note sequences → expected voice/part assignments; reserves respected.
- **Effects:** impulse response decays (silence in → silence after the tail); bypass equals dry; no clicks on
  bypass toggle (`max_step` small).
- **MIDI/console/storage:** byte sequences → messages; malformed input never panics (also fuzz with the PRNG).
- **Every change:** `dev/check.sh` passes; tests name requirement IDs with `// REQ: XXX-n` (DEV-6).

### 12.3 Bench (DEV-4)
The bench is a firmware binary of its own (`firmware/src/bin/bench.rs`; `dev/flash.sh --bin bench`, then
`dev/serial.sh round`). For each engine it plays held notes with a typical factory patch, with effects on and off, and
reports cycles per block (average and worst, and per stage: control, voices, mix, each effect, master) from the
Cortex-M DWT cycle counter; further rows measure the sequencer alone and other building blocks. Results go into
`docs/BENCH.md` (date, firmware version, clock, numbers).

## 13. Generative EDM

Requirements GEN-1 … GEN-17. The generator (`synth_core::generative`) composes endless tracks from fractal and
chaotic processes; a sequencer plays them. §13.1–§13.12 describe the machinery and the original EDM styles, §13.13 the
design choices, §13.14 and §13.15 the styles, §13.16 the SID sound set.

### 13.1 Overview

```
 core 0 / synth-host                                    core 1 (inside Synth, before the voices)
 ┌──────────────────────────────┐   PatternMailbox    ┌───────────────────────────────────────┐
 │ generative::Composer         │ ──(1 bar ahead)──▶  │ seq::Sequencer                        │
 │  mood, seed → song plan      │                     │  Clock (ticks, swing, MIDI clock)     │
 │  harmony, arrangement        │   EventQueue        │  Pattern → Events with frame          │──▶ voices
 │  generators → Pattern        │ ──(Seq events)───▶  │  pending note-offs, automation lanes  │
 │  fills patch slots           │                     └───────────────────────────────────────┘
 └──────────────────────────────┘ ◀──── SeqOutQueue (beats, clock out, NeedPattern) ────┘
```

- **Generators make data, the sequencer makes events.** A generator writes a `Pattern` (one bar of steps for every
  track). The sequencer turns patterns into `Event`s at exact sample positions. It has no randomness of its own
  except the step probability roll, which is a pure hash (§13.5).
- **The sequencer runs where events are applied** (start of the block, before any voice renders). So the host and the
  board produce the same events from the same patterns, block for block (GEN-9). With the font and SID sound sets it
  runs on core 0 with the player of that set (§13.15.1).
- **The composer runs on core 0** (or in `synth-host`). It needs the factory bank in flash, which core 1 may not touch
  (§3.6); composing a bar can take longer than a block; and it only has to be one bar ahead (≥ 1.8 s at 132 BPM).
- **Patterns go through one mailbox,** a single `Pattern` buffer with an atomic flag: a queue of them would waste SRAM
  and copying. Small commands (start, stop, tempo, swing, mutes) go through the event queue as `EventKind::Seq`
  (GEN-1: one event type for all sources). `SeqOutQueue` (core 1 → core 0) carries beat markers for the lights, MIDI
  clock bytes to send and "need a pattern" requests.

#### 13.1.1 Memory (SRAM)

| Item | Bytes | Where |
|---|---|---|
| `Sequencer`: 2 pattern slots (playing, next) | ~13,900 | in `Synth` |
| `Sequencer`: clock, pending note-offs (32), deferred events (192), lanes state | ~4,000 | in `Synth` |
| Per-voice start offset carry (16 × 32 × 4) | 2,048 | in `Voice` (§13.5.4) |
| `DrumVoice` | 0 extra | fits in the largest `EngineVoice` variant (test) |
| `PatternMailbox` | ~6,950 | firmware static, in SRAM8–9 |
| `SeqOutQueue` | ~500 | firmware static |

The composer's state is core 0's.

#### 13.1.2 CPU (192 MHz, 128,000 cycles per block per core, D-13/D-16)

Core 1's own work in a generator block is about 37,000–45,000 cycles for mix, effects and master, and 4,500 for the
sequencer (up to 17,000 in a block with a step). Both cores share the voices; core 0 also has its own work (~20,000).

**Rule for the composer** (deterministic, static): the sum over the parts of `max_voices × engine cost` (subtractive
7,900, FM 10,200, wavetable 13,100, drum 5,000) must be at most `VOICE_BUDGET` = **90,000** cycles a block, both cores
together. The sum of the two cores' free time is larger (~140,000), but measured tracks with 10–12 voices, wavetable
pads and all effects took core 1 to 85–90 % at 90,000, and over 100 % in the worst blocks above it. `Composer::setup`
starts from voice limits per part and gives voices up in a fixed order until the sum fits:

| | Drums | Bass | Lead | Pad | Arp | Fx | Given up first |
|---|---|---|---|---|---|---|---|
| Most styles: start (minimum) | 6 (3) | 2 (1) | 2 (1) | 4 (2) | 2 (1) | 1 | arp, pad, lead, drums, bass |
| Dub techno | 3 (3) | 1 | 1 | 2 (1) | 4 (3) | 1 | pad |
| Garage | 3 | 1 | 1 | 1 | 3 | 1 | fixed |
| Lo-fi | 4 (3) | 1 | 1 | 4 (3) | 1 | 1 | drums |
| Table styles with stabs | 3 | 1 | 1 | 3 | 3 | 1 | fixed; the pad rests under the stabs |
| Table styles with figures | 3 | 1 | 1 | 3 | 1 | 1 | fixed |

The costs are averages. They are too low for a style whose voices all sound at once (a drum voice then costs ~7,000),
which is why garage has fixed limits below the rule (§13.15.12). `Composer::learn` tells the composer each patch's
engine; without it the dearest cost is assumed.

Three things keep the sequencer and note-ons cheap on core 1, and should stay: envelope curves are recomputed only when
their time changes (`modulation::env`); a parameter change refreshes voices only when it is an envelope, LFO or matrix
value (`Voice::reads_at_patch_change`); and the step loop divides in 32 bits when the values fit (`seq`). The voice
split is by engine cost, not by count (`Synth::split_voices`), or core 0 can get all the dear voices.

### 13.2 Files

The module is `generative`, not `gen`: `gen` is a reserved word in Rust 2024.

```
src/seq/mod.rs                Sequencer: Pattern → Events, pending note-offs, MIDI follow; SeqEvent, SeqOut   §13.3, §13.5
src/seq/clock.rs              Clock: tempo, ticks ↔ samples, swing                                      §13.3
src/seq/pattern.rs            Pattern, Track, Step, Lock, Lane, sizes                                   §13.5
src/seq/hash.rs               mix32, derive, tag, EventHash (FNV-1a)                                    §13.6.1, §13.10
src/engine/drum.rs            DrumVoice and its instruments                                             §13.4
src/generative/mod.rs         GEN_VERSION, Mood, TrackId (parse/print), Rhythm, Melody, event_hash      §13.6, §13.9
src/generative/rng.rs         GenRng                                                                    §13.6.1
src/generative/euclid.rs, lsystem.rs, pink.rs, maps.rs, ca.rs, orbit.rs   the generators                §13.6.3
src/generative/harmony.rs     scales, chords, progressions, voicing, quantise                           §13.7
src/generative/arrange.rs     forms, templates, sections, energy per bar, roles on/off                  §13.8, §13.15.4
src/generative/style.rs       StyleId, Style: one row per style                                         §13.14, §13.15
src/generative/compose.rs     Composer: (id) → Pattern per bar; patches, kit, CPU rule                  §13.9
src/generative/figure.rs, riff.rs, jazz.rs   minimal's figures, metal's riffs, jazz                     §13.15.5, §13.15.9
src/generative/endless.rs     the next track's id                                                       §13.11.1
synth-host/src/generate.rs    `synth-host gen`; synth-host/src/smf.rs the MIDI file writer              §13.11.3
firmware/src/app/generator.rs the board's generator task
```

### 13.3 Clock and MIDI clock (GEN-2)

Integer time only, so it never drifts and is identical everywhere.

```rust
pub const PPQN: u32 = 960;                     // internal ticks per quarter note
pub const STEP_TICKS: u32 = PPQN / 4;          // one 1/16 step = 240 ticks
pub const BAR_TICKS: u32 = 4 * PPQN;           // a 4/4 bar; a pattern has its own bar_ticks() (§13.15.3)
pub const MIDI_CLOCK_TICKS: u64 = 40;          // 24 MIDI clocks per quarter note

pub struct Clock {
    bpm_centi: u32,        // 4_000..=24_000
    swing_permille: u16,   // 500..=750
    anchor_sample: u64,    // sample at which anchor_tick fell
    anchor_tick: u64,
}
impl Clock {
    /// First sample at or after tick `t`: anchor_sample + ceil((t − anchor_tick) · 288_000_000 / (bpm_centi · 960)).
    pub fn sample_of(&self, t: u64) -> u64;
    pub fn tick_at(&self, s: u64) -> u64;                // inverse, floor
    pub fn set_tempo(&mut self, bpm_centi: u32, at: u64); // re-anchors at tick `at`, so no jump
    pub fn swing_ticks(&self) -> u32;                     // (swing_permille − 500) · 480 / 1000, 0..=120
}
```

- 288,000,000 = 60 s × 48,000 × 100. Products fit `u64` for > 200 days.
- The `Sequencer` owns the clock, the position (`now`, the first sample of the next block since Start) and the MIDI
  clock settings.
- **Tempo changes** from patterns happen only at bar starts. `SeqEvent::Tempo` from the console or MIDI applies at the
  next 1/16 step. Values are clamped to 4,000–24,000 (40–240 BPM); NaN never occurs (integers).
- **Swing:** steps with an odd index (the second 1/16 of each 1/8) are delayed by `swing_ticks()`. 50 % = straight,
  66.7 % ≈ triplet feel, 75 % max.
- **MIDI clock send** (`clock on`, `master.clock_out`): while running, `SeqOut::MidiClock` at every 40th tick with its
  frame in the block, plus `MidiStart`/`MidiStop`/`MidiContinue`. Core 0 sends them on USB MIDI.
- **MIDI clock follow** (`follow on`, `master.clock_source`): incoming clocks arrive at frame 0 with USB jitter
  (~1 ms).
  - Tempo: the mean of up to the last 24 clock intervals in samples, `bpm_centi = 48_000 · 60 · 100 / (24 · mean)`.
    The clock re-anchors at each incoming clock. Between clocks the internal ticks run at the estimate but never pass
    the last clock + 40 ticks (they wait). If they are behind, the skipped ticks are played at once, so no step is
    lost.
  - Start and Continue take effect at the next clock. Stop is immediate and ends every sounding note.
  - Follow mode is not deterministic (it depends on the other device); GEN-9 is for the internal clock only.
- **Parameters:** `master.tempo` (1202), `master.clock_out` (1206), `master.clock_source` (1207: internal or MIDI).
- **Not in 1.0:** Song Position Pointer from outside (the parser reads it and `SeqEvent::SongPos` exists, but nothing
  connects them), a master swing parameter (swing comes from the pattern or the drum machine), and echoing the
  sequencer's notes to USB MIDI.

### 13.4 Drum engine (GEN-3)

An engine per §5.2: `EngineKind::Drum`, `EngineVoice::Drum(DrumVoice)`, parameters 600–699, factory patches 033–037.
One voice per hit.

#### 13.4.1 Note map and choke

| Notes | Instrument | Pitch |
|---|---|---|
| 36, 35 | Kick | fixed (tune param) |
| 38, 40 | Snare | fixed |
| 39 | Clap | fixed |
| 42, 44 | Closed hat | fixed; **chokes** open hats of the same part |
| 46 | Open hat | fixed |
| 41, 43, 45, 47, 48, 50 | Tom | tune + (note − 45) semitones |
| 37 and every other note | Perc | tune + (note − 37) semitones |

With `drum.map` = `classic` (661, the default: factory 033, the generator's kit) that is the whole map. With `gm` (the
modelled kits 034–037, §16.7) these notes play more instruments instead of perc:

| Notes (`gm` only) | Instrument | Pitch |
|---|---|---|
| 56 | Cowbell | fixed |
| 75 | Clave | fixed |
| 37 | Clave as rim | tune − 7 semitones |
| 49, 57 | Cymbal (crash) | fixed |
| 51, 59 | Cymbal (ride) | tune + 5 semitones |

- Drum voices are **one-shot**: note-off is ignored; the voice ends when the engine reports `done()` (its amp
  envelope is below 1e-4). The voice's ADSR is bypassed for one-shot engines (gain 1).
- **Choke:** a closed-hat note-on starts the 2 ms steal fade (§5.5) on every open-hat voice of the same part.
- **Re-trigger:** a second hit of the same note on the same part reuses its voice with the steal fade (§5.5); different
  notes overlap.

#### 13.4.2 Instruments (per-sample DSP)

All envelopes are exponential decays `e *= k` per sample with `k = exp(−ln(1000) / (decay · fs))` computed in
`note_on`/`control` (−60 dB at `decay`); a voice is done below 1e-4. Sines use `fastmath::sin_cycles`, noise
`dsp::rng::Rng` seeded with `mix32(voice age)` (deterministic). `tone`, `snap` are 0–1.

| Instrument | Sound |
|---|---|
| Kick | Sine. Pitch `f = f0 · (1 + 8·tone · p)`, `p` decays with τ = 30 ms (pitch sweep up to 3 octaves). Click: 2 ms of noise × `snap`. Soft clip `x / (1 + \|x\|)` with drive `1 + 4·drive`. f0 = 50 Hz × 2^(tune/12). |
| Snare | Body: sines at f0 and 1.62 · f0 (f0 = 185 Hz × 2^(tune/12)), decay 0.3 × decay, pitch drop 20 % over 10 ms. Noise through SVF high-pass at 1–8 kHz (`tone`), decay = decay. Mix body/noise = 1 − snap / snap. |
| Clap | Noise through SVF band-pass at 800 · 2^(1.64·tone) Hz (0.8–2.5 kHz, resonance 0.75). Envelope: 3 bursts 8–14 ms apart (by `snap`), each a 6 ms decay, then a tail from 0.6 with `decay`. |
| Closed hat | Six naive square oscillators at 205.3, 304.4, 369.6, 522.7, 540.0, 800.0 Hz × 2^(tune/12) × 2 (808 ratios), summed / 6, plus noise × `snap`; SVF band-pass 10 kHz (resonance 0.5), then SVF high-pass at 5–10 kHz (`tone`). Decay 15–150 ms. The aliasing of the squares is part of the sound (no BLEP). |
| Open hat | Same as closed hat, decay 100 ms–1.5 s. |
| Tom | Like kick with f0 = 110 Hz × 2^(tune/12 + note offset), sweep depth 2·tone, no clip. |
| Perc | 2-op FM: carrier f0 = 400 Hz × 2^(…), modulator ratio 1.0–3.5 (`tone`), index 6·snap decaying with τ = decay / 4. Covers rim, cowbell, blips. |
| Cowbell | The hats' code: their six squares set to 540, 800, 540, 800, 540, 800 Hz × 2^(tune/12) (the 808's two), plus noise × 0.1·`snap`; SVF band-pass at 330–1320 Hz × 2^(tune/12) (`tone`, resonance 0.3), high-pass 300 Hz. Decay = decay. |
| Clave | The kick's code: a sine at f0 = 2.5 kHz × 2^(tune/12), pitch drop of up to an octave (`tone`) with τ = 5 ms, the 2 ms click × `snap`, soft clip without drive; decay = decay (default 50 ms). Rim (37) is the same 7 semitones down (≈ 1.67 kHz). |
| Cymbal | The hats' code: their six squares at the 808 ratios × 1 (an octave below the hats), plus noise × `snap`; SVF band-pass at 3.5–7 kHz (`tone`), then high-pass at 2.5 kHz. Decay 0.2–2 s. |

#### 13.4.3 Parameters (600–699)

The first seven instruments × 6 parameters, id `600 + 6·i + k`; i: 0 kick, 1 snare, 2 clap, 3 closed hat, 4 open hat,
5 tom, 6 perc; k: 0 `tune` (−24…+24 semi, Linear), 1 `decay` (0.01–2.0 s, Exp, defaults per instrument: 0.45, 0.2,
0.3,
0.06, 0.5, 0.35, 0.15), 2 `tone`, 3 `snap` (0–1), 4 `level` (0–1, default 0.8), 5 `pan` (−1…1). Keys
`drum.kick.tune` … `drum.perc.pan`. Then 642 `drum.kick.drive` (0–1). Then the modelled kits' three (§16.7), id
`643 + 6·j + k`; j: 0 cowbell, 1 clave, 2 cymbal; the same six k (decay defaults 0.3, 0.05, 1.2; levels 0.7, 0.7,
0.6); keys `drum.cowbell.tune` … `drum.cymbal.pan`. Then 661 `drum.map` (Enum `classic` / `gm`, default `classic`,
§13.4.1). Velocity scales the level (by `env1.velocity`) and adds `0.3 · velocity` to snap.
The generator's **kit** is just the first 43 values (600–642), so the composer changes kits
with `SetParam`, never `LoadPatch` (no cut-off tails at track changes).

#### 13.4.4 Parts

The drum kit is a normal patch on any part. The generator uses **part 1, MIDI channel 10**, `max_voices 6`.

#### 13.4.5 Cost

Measured on the board: a drum voice costs about 5,300 cycles a block to render and 1,400 of control (BENCH.md). The
composer's rule counts 5,000 (§13.1.2). The dearest instruments are the hats (six squares, two SVFs). The cowbell and
the cymbal run the hats' code and the clave the kick's, so that the modelled kits added no per-sample code: that code
lives in SRAM (§3.6).

### 13.5 Patterns and the sequencer (GEN-4)

#### 13.5.1 Types

```rust
pub const MAX_TRACKS: usize = 12;   // several tracks may play one part (one per drum instrument)
pub const MAX_STEPS: usize = 64;
pub const MAX_LOCKS: usize = 64;
pub const MAX_LANES: usize = 8;
pub const NO_NOTE: u8 = 0xFF;

#[repr(C)] #[derive(Clone, Copy)]
pub struct Step {               // 8 bytes
    pub note: u8,               // MIDI note, NO_NOTE = rest
    pub velocity: u8,           // 1..=127 (0 = rest too)
    pub gate: u8,               // length in 1/8 step (30 ticks); 0 = 1 tick; 255 ≈ 32 steps
    pub prob: u8,               // 0..=100 % chance to play; 100 = always
    pub offset: i8,             // micro-timing in 2-tick units (±254 ticks); clamped to stay in the bar
    pub chord: u8,              // 0 = single note; 1..=15 = Pattern.chords[chord−1], intervals added to note
    pub lock: u8,               // 0 = none; n = Pattern.locks[n−1] applies at this step
    pub flags: u8,              // bits 0–1 ratchet (hits in the step − 1), 2 accent (+20 vel), 3 tie (legato)
}
pub struct Track { pub part: u8, pub len: u8, pub div: StepDiv, pub mute: bool, pub steps: [Step; MAX_STEPS] }
pub enum StepDiv { Eighth, Sixteenth, ThirtySecond, SixteenthTriplet }   // 480, 240, 120, 160 ticks
pub struct Lock { pub id: ParamId, pub value: f32 }                       // 8 bytes; SetParam to the track's part
pub struct Lane { pub part: u8, pub id: ParamId, pub from: f32, pub to: f32, pub curve: LaneCurve } // 16 bytes
pub enum LaneCurve { Linear, Exp }                                         // Exp: geometric, for Hz
pub struct Pattern {
    pub bars: u8,               // 1..=4 (the composer always writes 1)
    pub steps_per_bar: u8,      // 1/16 steps in a bar: 16, or 12 in 3/4 and 6/8 (§13.15.3)
    pub beat_steps: u8,         // 1/16 steps in a beat, for the lights: 4, or 6 in 6/8
    pub bpm_centi: u32,         // 0 = keep tempo; else set at the pattern's first tick
    pub swing_permille: u16,    // 0 = keep
    pub loads: u8,              // bit p: emit LoadPatch{part p, PatchRef(p)} at tick 0
    pub tracks: [Track; MAX_TRACKS],
    pub n_tracks: u8,
    pub chords: [[i8; 4]; 15],  // semitone intervals, i8::MIN = unused
    pub locks: [Lock; MAX_LOCKS], pub n_locks: u8,
    pub lanes: [Lane; MAX_LANES], pub n_lanes: u8,
    pub marker: Marker,         // seed (for probability), bar number, section kind, energy (display only)
}
```

Sizes: `Step` 8 B, `Track` 516 B, `Pattern` ≈ 6.9 KB (a test pins `size_of::<Pattern>() ≤ 7,000`).

#### 13.5.2 Player rules

- A track's step `i` (0 ≤ i < `len`, repeating to fill `bars`) starts at tick `bar_start + i · div_ticks +
  swing(i) + 2 · offset`, swing only for `Sixteenth` and odd `i`. Its sample is `clock.sample_of(tick)`; frame =
  sample − `now`. Events are emitted in order of (sample, track index, chord note index).
- **Probability:** play iff `mix32(seed ^ bar · 0x9E37_79B9 ^ track << 8 ^ step) % 100 < prob`, `seed` = the
  pattern's `marker.seed`. A pure function: no state, order doesn't matter.
- **Gate:** note-off at `tick + max(1, gate · 30)` ticks, kept in `pending_offs: [(u64 sample, part, note); 32]`.
  Pending offs survive pattern changes. If full, the oldest fires now. **Tie:** a tied note's off is moved to
  1 tick after the next note-on of the same track (legato/glide on mono parts). A rest with the tie flag ends the
  track's tied notes and starts nothing.
- **Ratchet:** n hits evenly spaced inside the step, each gate = step / n / 2, velocity −10 % per repeat.
- **Locks** emit `SetParam` at the step's tick; the value stays (no restore). **Lanes** emit `SetParam` every 8 blocks
  (5.3 ms), counted from Start, and only when the value changed by > 0.1 % of the param's range; value at pattern
  fraction `x`: Linear `from + (to − from)·x`, Exp `from · (to/from)^x` (computed with `powf` once per update, never
  per sample; `from`, `to` clamped > 0 for Exp).
- **Pattern change:** at the end of the playing pattern, if the `next` slot is full it becomes current (and `loads`
  → `LoadPatch` events, tempo/swing applied, at tick 0). Otherwise the current pattern repeats (on the board only: the
  host always delivers in time).
- **Stop** ends every sounding note and drops the playing and the queued pattern: the next Start begins with what is
  submitted then.
- **Out:** at most 64 events per block in a fixed array; more wait in a list of 192 for frame 0 of the next block. The
  events of the last block are readable: `Sequencer::last_events() -> &[(u8, EventKind)]` (for the event hash and the
  MIDI export).
- Beat starts push `SeqOut::Beat { bar, beat }`; when the `next` slot is empty, `SeqOut::NeedPattern` (once).

#### 13.5.3 API and events

```rust
pub enum SeqEvent { Start, Stop, Continue, Tempo(u32), Swing(u16), Mute(u16), SongPos(u16) }  // EventKind::Seq
pub enum SeqOut { Beat { bar: u32, beat: u8 }, NeedPattern, MidiClock(u8 /*frame*/), MidiStart, MidiStop, MidiContinue }
impl Sequencer {
    pub fn wants_pattern(&self) -> bool;
    pub fn submit(&mut self, p: &Pattern) -> bool;          // copies into `next`; false if full
    pub fn handle(&mut self, ev: SeqEvent);
    pub fn run_block(&mut self);                            // once per block, before the voices
    pub fn run_block_in(&mut self, scratch: &mut Scratch);  // the same with the ~4 KB working list elsewhere than the stack
    pub fn take_out(&mut self) -> Option<SeqOut>;           // ≤ 16 buffered
    pub fn last_events(&self) -> &[(u8, EventKind)];
}
```

In `Synth`, events queued from outside are applied first; then the sequencer runs and its events are applied in order
(§4.2). `size_of::<Event>() ≤ 16` must hold. `edit`, `edit_next`, `pattern_span`, `next_len` and `marker` are for the
drum machine's grid editor, which changes the playing pattern in place (§16.9).

#### 13.5.4 Sample-accurate note starts (GEN-1)

A 1/16 step is not a whole number of blocks (175.8 at 128 BPM), so notes that started at block boundaries would be up to
0.67 ms late, by a different amount each step. A `NoteOn` with frame `f` > 0 gives the new voice a **start offset** `f`.
The voice renders as usual but its output is delayed by `f` samples through a 32-sample carry buffer, for its whole
life (~100 cycles per block). Its note-off then also acts `f` samples into the block, so gates stay exact to the
sample. `SetParam` and other events act at frame 0.

### 13.6 Generators (GEN-5)

#### 13.6.1 Determinism rules (D-17, extends D-12)

1. Every random choice comes from `GenRng`, built on `dsp::rng::Rng` (xorshift32), seeded by `derive`:
   ```rust pub const fn mix32(mut h: u32) -> u32 {           // murmur3 finaliser h ^= h >> 16; h =
   h.wrapping_mul(0x85EB_CA6B); h ^= h >> 13; h = h.wrapping_mul(0xC2B2_AE35); h ^ (h >> 16) } pub const fn tag(s:
   &str) -> u32;                  // FNV-1a 32 of the bytes, const pub const fn derive(seed: u32, tag: u32, i: u32) ->
   u32 { mix32(mix32(seed ^ tag).wrapping_add(i.wrapping_mul(0x9E37_79B9))) }
   ```
   Each choice gets its own stream, named by a tag and an index (a role, section or bar), e.g.
   `GenRng::new(derive(seed, tag("lead"), section · 16))`. So adding a role or changing one generator does not shift
   the others.
2. `GenRng`: `below(n) = ((next_u32 as u64 · n as u64) >> 32) as u32`, `chance(percent)`, `pick(&[T])`,
   `weighted(&[u8]) -> usize` (cumulative sum, `below(total)`). Integer only.
3. Generator `f32` maths uses only `+ − × /`, comparisons and `as` casts. No `libm`, no `fastmath` (approximations
   may change), no `mul_add`. Rust never fuses on its own, and both CPUs round IEEE-754 single precision the same.
4. **Flush to zero by hand:** the board's FPU flushes denormals, the PC doesn't. After every map/orbit iteration,
   `if v.abs() < 1e-30 { v = 0.0 }` for each state variable.
5. Fixed iteration order (arrays, no hash maps); no reads of time, voice state or audio.
6. `GEN_VERSION: u16 = 3`. Any change to what the composer outputs for some id bumps it (§13.10).

#### 13.6.2 Common outputs

```rust
pub struct Rhythm { pub hits: u64, pub accents: u64, pub len: u8 }   // bit i = step i
pub struct Melody { pub degrees: [i8; 64], pub len: u8 }             // scale degrees relative to the chord root; i8::MIN = rest
```

`compose` (§13.9) combines them: rhythm says *when*, melody says *which note*. L-systems also give held steps.

#### 13.6.3 The generators

| Module | Algorithm | Inputs | Output → typical role |
|---|---|---|---|
| `euclid` | Step `i` is a hit iff `((i + r) · k) % n < k` (Bresenham form of Bjorklund). `k ≤ n ≤ 64`. | k, n, rotation r | Rhythm → kick 4/16, hats, perc 3, 5 or 7 of 16, arps |
| `lsystem` | Alphabet `F + - [ ] R H A B`. Axiom `A`; 2 rules for A and B picked from a table of 12 rule sets. Expand d = 3–5 times into ping-pong `[u8; 512]` buffers (truncate at 512). Read: `F` play current degree for 1 step, `R` rest 1 step, `H` hold (extend gate), `+`/`-` degree ±1 (±2 if chaos > 60), `[`/`]` push/pop degree (stack 8), A/B ignored. Stop at `len` steps. | rule set, depth | Rhythm + Melody → lead |
| `pink` | Voss-McCartney, 8 rows of `i16` in −2048..2047. At step `n ≥ 1`, row `trailing_zeros(n)` (if < 8) gets a new `rng` value; output = sum of rows + a white term (integer, at most ±18,432). Walk: `degree = clamp(out · range / 8192)`. | range, rng | Melody → bass walk, lead, hook; endless mode's mood drift |
| `maps::logistic` | `x ← r·x·(1 − x)`, x₀ ∈ (0.1, 0.9) from rng, r = 3.5 + 0.5 · chaos/100 (at most 3.999). 64 warm-up iterations. | r, x₀, threshold | Rhythm (x > θ) → hats, lead rhythm; dub techno's drift (§13.15.10) |
| `maps::henon` | `x ← 1 − a·x² + y`, `y ← b·x`, b = 0.3, a = 1.0 + 0.4 · chaos/100. Start (0.1, 0.0)+rng jitter; if \|x\| > 4, restart at the start point. | a, start | Melody (x → degree −4…+4) → lead |
| `ca` | Elementary 1-D CA on a `u32` ring (width 16 or 32). `next bit i = (rule >> (l<<2 \| c<<1 \| r)) & 1`. One generation per bar. Rules: 90, 150 (ordered) below chaos 50, 110, 54 (complex) above; 30, 45, 86 (chaotic) exist but the composer doesn't use them. Seed: rng bits or a single cell. | rule, row | Rhythm → hats, arp; accents from the generation 2 back |
| `orbit` | Mandelbrot `z ← z² + c` (z₀ = 0, c from a table of 16 points near the set's edge + rng jitter ≤ 0.01) or Julia (c from a table of 4, z₀ from rng). Iterate up to 64 times or until `\|z\|² > 4`. Step i: hit iff `\|z_i\|² > \|z_{i−1}\|²` (growing); degree = `((z_i.re + 2) · 7 / 4) as i8 − 3` plus octave from `im` sign; velocity from `\|z_i\|²`. Escape → phrase ends (rest of the bar rests). A seeded start iteration (0–7), stride (1–3), transposition (−3…3) and hit rule (\|z\| grows or shrinks) make the phrases differ; without them 100 seeds give only 40–92 distinct ones. | c or z₀, kind | Rhythm + Melody → lead, solos |
| `rng` | Plain choices: weighted picks, chance per step. | weights | everything else |

The generators use no heap. The only state kept between bars is what the composer stores (CA row, map state, pink rows,
motifs).

### 13.7 Harmony (GEN-7)

- **Key:** root pitch class 0–11 from rng. **Scales** (semitone steps, `len` 5 or 7):

  | Darkness | Scales (rng picks among them) |
  |---|---|
  | 0–24 | major, mixolydian |
  | 25–49 | dorian, mixolydian, aeolian |
  | 50–74 | aeolian, dorian, harmonic minor |
  | 75–100 | aeolian, phrygian, harmonic minor |

  A style raises the darkness to at least its `min_darkness`, or has its own list of modes (§13.15.6), the brighter half
  used below darkness 50.

  Minor pentatonic or major pentatonic (by the scale's third) is used for the lead when chaos > 60, so wild
  melodies stay consonant.
- `degree_to_note(scale, root_midi, deg: i32) -> u8`: `oct = deg.div_euclid(len)`, `idx = deg.rem_euclid(len)`,
  clamp to 0–127.
- **Chords** are built from the scale, always in key: the mood's kind is a seventh at darkness 25–75, a power
  chord above energy 80 (drops), else a triad; sections may colour it (below).
- **Progressions:** 8 bars, one chord per bar (scale degrees, 0-based; a 4-chord loop is written twice). Each style
  has 8–12 for the minor family (`Style::progressions`: pedals and two-chord ones for techno, acid and dubstep; epic
  ones for trance; i–iv vamps and VI–VII–i for house; …) and, where its moods reach the major family (darkness under
  50), its own major ones; the others share `harmony::MAJOR_PROGRESSIONS`. The plan's rng picks the track's
  progression; a second, different one comes from `derive(seed, tag("chords"), 0)`.
- **Harmony per section** (`Composer::chord_at`, its draws from `derive(seed, tag("chords"), 1 + section)`):
  each section starts its progression from the top; breakdowns (70 %) and grooves (40 %) play the second
  progression; a build's last bar is a sus4 on the fifth degree (degree 4), resolving into the drop (not when
  the progression is a pedal). Drops keep the mood's chord kind; breakdowns always, and intros, grooves and
  outros half the time, take a colour from the style's palette (`Style::colours`: sus2, sus4, add9, minor 9,
  seventh, triad, power).
- **Variations** (each a chance per style, `Style::{generated, stay, substitute, half_time, lift, relative,
  pedal_bass, inversions}`):
  - *Generated progressions* (`harmony::generate`): the track's or its second progression is drawn from a weighted
    chain of chord moves per family (i → VI, VII, iv; V → I; the diminished chord rarely), from the home chord;
    `stay` makes chords repeat; the second half repeats the first with a cadence chord last, or carries on. Chance
    `generated` + chaos/4.
  - *Phrase substitution:* a section's 2nd, 4th, … 8-bar phrase swaps its 6th or 7th chord for the one a third up or
    down (two notes shared), never a diminished one; not over a pedal.
  - *Half-time harmony:* an intro, groove or breakdown holds each chord two bars.
  - *The relative major:* a breakdown (minor family, III major) plays a major progression from degree 2: same
    notes, a brighter centre.
  - *Key lift:* in a track with two drops or more (in the song form: choruses), from the last one's first bar the key
    is 1 or 2 semitones up.
  - *Pedal bass:* a build's bass holds the home root under its chords.
  - *Inversions:* an intro, groove or breakdown puts the chord tone (root, third or fifth) nearest home in the
    bass.
- **Chord kinds:** triad `d, d+2, d+4`; seventh `+6`; power `d, d+4` + octave; sus2 `d, d+1, d+4`; sus4
  `d, d+3, d+4`; add9 triad `+8`; ninth `d, d+2, d+6, d+8` (no fifth: 4 notes). `ChordKind::fit` keeps them in
  tune: power and sus need a perfect fifth, sus4 a perfect fourth, sus2 a major second, add9 and ninth a major
  ninth; otherwise a triad (a seventh for the ninth).
- **Voicing** (pad): close voicing in 52–76; for each new chord choose the inversion with the smallest total
  semitone movement from the previous voicing (ties: the lower one).
- **Lines:** `quantise(deg, chord, strong) -> u8`: on strong steps (0, 4, 8, 12 and accented ones) a degree is
  moved to the nearest chord tone (ties: down). Bass = chord root in 33–47 (+ fifth/octave from the generator);
  lead 60–84; arp = chord tones up/down/up-down/random (rng) in 16ths.

### 13.8 Arrangement and mood (GEN-6, GEN-8)

```rust
pub struct Mood { pub energy: u8, pub darkness: u8, pub density: u8, pub chaos: u8, pub tempo_min: u8, pub tempo_max: u8 }
// 0..=100 each; tempo in BPM 60..=200, min ≤ max, or 0–0 = the style's range. Defaults: 60, 50, 50, 30, 0, 0.
pub enum SectionKind { Intro, Build, Drop, Breakdown, Groove, Outro, /* the other forms' kinds: §13.15.4 */ }
```

This is the **club form**, the EDM styles'. The other forms are in §13.15.4.

- **Tempo:** integer BPM `min + (max − min) · energy / 100`, ± up to 2, clamped to the range.
- **Templates** (bars), picked by rng with weights A 4, B 3, C 2 + energy/25, D 2 below energy 40 (else 0), plus the
  style's `template_bonus` for each:

  | Template | Sections | Bars |
  |---|---|---|
  | A club | Intro 16, Build 8, Drop 16, Breakdown 16, Build 8, Drop 16, Outro 16 | 96 |
  | B short | Intro 8, Build 8, Drop 16, Breakdown 8, Build 8, Drop 16, Outro 8 | 72 |
  | C hypnotic | Intro 16, Groove 32, Breakdown 8, Groove 32, Outro 16 | 104 |
  | D long | Intro 32, Build 16, Drop 32, Breakdown 32, Build 16, Drop 32, Outro 32 | 192 |

- **Energy per bar** `e(b)` 0–100: linear from `energy_from` to `energy_to` inside a section; section bases: intro
  30→45, build 45→90, drop 90, groove 70→80, breakdown 25, outro 45→20, all scaled by `0.5 + mood.energy / 200`.
  Two rules stand above the thresholds: a breakdown always keeps its pad (a style with sparse pads would
  otherwise leave it silent), and an outro's last 8 bars play the kick and closed hat only (no melodic parts, so the
  next track's patches load there; the beat goes on into the next track's bar 0). A style shifts each role's
  threshold (`Style::role_shift`, §13.14).
- **Roles and when they play:** each role has an entry threshold; a role plays in bar `b` iff `e(b) ≥ threshold +
  role_shift − (density − 50) / 4`, with overrides. The energy is read at the start of each 4-bar group, so roles
  enter and leave only on **4-bar boundaries**.

  | Role (track) | Part | Threshold | Overrides |
  |---|---|---|---|
  | kick | 1 | 35 | off in breakdown and in the last bar of a build |
  | clap/snare | 1 | 50 | build: snare roll (below) |
  | closed hat | 1 | 20 | |
  | open hat | 1 | 60 | |
  | perc | 1 | 55 | |
  | bass | 2 | 40 | off in breakdown |
  | lead | 3 | 65 | on in breakdown at e ≥ 20 |
  | pad | 4 | 0 | off in drop if energy > 80 and density < 40 |
  | arp | 5 | 50 | |
  | fx (riser/impact) | 6 | — | only by the rules below |

- **Motifs and repetition:** the lead gets a new 2-bar motif in every section. In every 4th bar its last steps are
  regenerated (`4 + chaos / 10` of them). Every 8th bar has a drum fill on its last beat: snare, or down the toms in
  styles with `tom_fills`.
- **Into a drop:** the last bar before it has a snare roll in 16ths, velocity 60 → 127, the last 4 steps doubled
  (ratchet). Through a build, lanes open the lead's and pad's `filter.cutoff` from 300 Hz to the patch's value (a
  quadratic curve, linear in each bar); the bar after sets them back exactly. Over the build's last 2 bars a riser
  plays: a long note on part 6 (noise sweep patch 008), its cutoff 200 Hz → 2 kHz → 12 kHz.
- **The drop's first beat** has an impact: an open hat at 127 with the drums' reverb send falling from 0.45 to 0.08.
- **In a breakdown** the drums' reverb send is 0.3 (else 0.08).
- **Changes only at bar boundaries:** the composer writes one bar per pattern, so this holds by construction.

### 13.9 Composer, sounds and the track id

```rust
pub struct TrackId { pub version: u16, pub style: StyleId, pub seed: u32, pub mood: Mood, pub meter: Meter }
impl TrackId { pub fn parse(s: &str) -> Option<TrackId>; pub fn write(&self, w: &mut impl core::fmt::Write) -> core::fmt::Result; }

impl Composer {
    pub fn new(id: &TrackId) -> Composer;                 // plans the whole song (cheap: sections, key, patches)
    pub fn learn(&mut self, info: ...);                   // its patches' engines (CPU rule) and cutoffs (builds)
    pub fn setup(&self) -> [(u8, ParamId, f32); 26];      // part settings to send before the track starts
    pub fn kit(&self) -> &[(ParamId, f32); 43];           // the drum kit, sent as SetParams
    pub fn program(&self, part: u8, index: u8) -> u8;     // the font set's program (§13.15.1)
    pub fn bars(&self) -> u32;
    /// Writes the next bar into `out`; `loads` gets, per part, a factory patch to load first. false = track over.
    pub fn next_bar(&mut self, out: &mut Pattern, loads: &mut [Option<u8>; NUM_PARTS]) -> bool;
}
```

**The track id's text form** (console, `synth-host`, file names):

```
g3 st=house s=0000002a e=60 d=50 n=50 c=30 [t=122-128] [m=34]
```

`g3` is the generator version, `st` the style (§13.14), `s` the seed in hex, `e d n c` energy, darkness, density and
chaos. `t` (a tempo range) is printed only when it isn't the style's own, `m` (meter, §13.15.3) only when it isn't
4/4. When reading, missing keys take the defaults.

- **Song plan** at `new`: tempo, swing, key, scale, progressions, template, the drum kit (43 values within the style's
  ranges), one patch per role, one generator per role.
- **Generator per role,** weighted by chaos:
  - hats: Euclidean below 35, a cellular automaton (new row each bar) below 70, the logistic map above;
  - bass: the style's fixed idiom, with a pink walk of ±2 degrees on the second half of each half bar above chaos 40;
  - lead: pink, L-system, Hénon or orbit, weights 4 4 0 2 below chaos 35, 2 3 2 3 below 70, 0 2 4 4 above;
  - arp: a Euclidean rhythm below chaos 50, else a cellular automaton's, over the chord tones in one of four orders;
  - perc: Euclidean, 3, 5 or 7 of 16.
- **Patches per role:** one from the style's list of factory patches for the role (`Style::bass_patches` …), each
  equally likely. Drums are 033, the fx part 008.
- **Parts:** 1 drums (MIDI channel 10), 2 bass, 3 lead, 4 pad, 5 arp, 6 fx. Parts 7–8 are free for the player's own
  MIDI input.
- **`setup`** sends the voice limits (§13.1.2), the mix (volumes: drums 0.8, bass 0.7, lead 0.5, pad and arp 0.4, fx
  0.45; sends: pad reverb 0.35, lead delay 0.25, arp delay 0.2, fx reverb 0.4), expression 1.0 on every part, and the
  global delay and reverb settings, which are the defaults except in dub techno (§13.15.10). It is not part of the
  event hash.

### 13.10 Reproducibility (GEN-9)

- **What is identical:** for a `TrackId`, the sequence of `Pattern`s and therefore the **event stream** (sample
  position, kind, all fields, `f32` by bits) is identical on every host run and on the board. **Audio** is
  bit-identical between host runs of the same build (no time, no thread RNG, noise seeded by voice age); host vs
  board audio is not compared (D-11: FMA and FTZ differ).
- **Event hash:** `EventHash` (`seq/hash.rs`) = FNV-1a 32 over, per event, `sample: u64 LE`, a kind tag byte and the
  fields in declaration order (LE; `f32::to_bits`). Tag bytes: NoteOn 1, NoteOff 2, Control 3, PitchBend 4,
  Aftertouch 5, Program 6, SetParam 7, Clock 8, LoadPatch 9, Panic 10, Seq 11. A target is two bytes: 0 and the
  channel, or 1 and the part. A track's hash starts with its kit at sample 0.
- **Golden hashes (an exception to D-11):** tests in `generative/mod.rs` pin the hash of the first 32 bars of three ids
  (`g3 s=1`, `g3 s=2a e=90 d=80 n=70 c=80 t=128-132`, `g3 st=techno s=ffffffff e=10 d=10 n=20 c=0 t=100-110`) and of 16
  bars of one id of every style. A changed hash means: bump `GEN_VERSION` and re-pin (never re-pin without the bump).
  A new style is a new id, so it needs no bump as long as the other styles' output stays the same: give new `Style`
  fields a neutral value in the old rows, and take new random choices from a tag of their own, never from a shared
  stream before an old draw. GM and SID lists change only the sound, not the events.
- **Board check (🔌):** console `gen <id>` plays the track while core 1 hashes the sequencer's events as they are
  played (the kit first, as the host does); `hash` prints the playing track's hash so far and the last finished
  track's seed and hash (`hash: playing …; last finished track s=…: …`). A finished track's hash must equal
  `synth-host gen <id> --hash` (with `--bars`/`len` alike; endless tracks: `--tracks`).
- Only the current `GEN_VERSION` is playable; `parse` accepts other versions, `gen <id>` answers `"err version N not
  supported (this is G3)"`.

### 13.11 Endless mode, controls, export (GEN-8, GEN-10, GEN-11)

#### 13.11.1 Endless mode

- **Next track id:** the same style and meter, seed `derive(seed, tag("next"), 0)`; energy, darkness, density and
  chaos each move by a 1/f step of at most ±8 and stay within ±15 of the **home** mood (what the user set). The tempo
  range (the id's, else the style's) moves by at most 4 BPM and stays within 8 of home. So an endless session is
  reproducible from its first id while no button is pressed.
- **No gaps:** track B's bar 0 follows track A's last bar directly. In A's last 8 outro bars only the kick and the
  closed hat play, so B's melodic patches load there. The kit changes by `SetParam` at B's bar 0. The tempo steps by 1
  BPM per bar over A's last bars to reach B's at B's bar 0. Drumless styles have a breath of one bar instead
  (§13.15.4).
- The console prints each new id when its bar 0 starts.
- **Sample kit** (DRM-6): on the synth engines the drum part can play on the drum machine's sample kit (`gen kit`, the
  menu's Drums row, `start.drums`), in lockstep on core 0 (§16.12). The events, the kit's `SetParam`s (to the drum
  engine's patch, unheard then) and the hash are unchanged.

#### 13.11.2 Buttons and lights (board)

This is the Fruit Jam: three buttons, five NeoPixels, a red LED. Buttons: `buttons_task` in
`firmware/src/app/buttons.rs`; lights: `synth_core::ui::lights` (host-tested) and the lights loop in `main`. The Pico
boards' five buttons are in §15.5.

Buttons are read every 10 ms; a short press is ≥ 30 ms, acted on at release. Which meaning applies: the drum
machine's while it plays, else gen mode's while a generator plays (any set: engines, font, SID), else play mode's.

| Control | Play mode | Gen mode | Drum machine playing |
|---|---|---|---|
| Button 1 short | **panic** (below) | panic | panic |
| Button 1, two shorts within 400 ms | lend the card to the PC as a USB drive, or take it back (each press still panics) | same | same |
| Button 1 long (≥ 1 s) | start the generator (style last picked, new seed) | stop the generator | stop the drum machine |
| Button 2 short | part 1: previous factory patch | **new track** at the next bar (seed from the TRNG, home mood kept) | next pattern (at the end of the one playing) |
| Button 2 long (≥ 0.6 s) | — | **next style**; shown on the pixels for 1 s | — |
| Button 3 short | part 1: next factory patch | **next section** at the next bar | fill (the bank's next `Fill…`, once) |
| Button 3 long (≥ 0.6 s) | say the status again in Morse on the red LED (§15.6) | **energy** +20, wraps 100 → 20; shown on the pixels for 1 s | — |
| Buttons 2 + 3 together (both ≥ 50 ms) | speaker on/off (neither button's own action) | same | same |
| Button 3 held at power-up | skip `/synth.json` and the start-up source (§15.7) | | |
| Button 1 held at power-on | the RP2350's BOOT (USB bootloader drive; button 1 is GPIO 0) | | |

- **Panic** (button 1 short and console `panic`): every voice of the synth engines is cut (all parts, sustain
  released: `EventKind::Panic`, a short steal fade); live MIDI through a font keeps going with its voices cut
  (CC 120 All Sound Off and CC 121 on all 16 channels); anything else that sounds stops as `stop` stops it: a
  generator (any set), the file players, live MIDI through the SID (it has no all-sound-off), the drum machine.
- Buttons 2/3 in play mode step part 1 through the factory bank only (patches that decode, wrapping), from a counter
  that starts at 0 at power-up (it doesn't follow program changes or a restored multi). There is no "selected
  part".
- A button press in gen mode makes the session non-reproducible from the first id; the console prints the new id
  or mood, and the new track is reproducible from it.
- Not in 1.0: §15.5's short/long/double gestures for the menu on this board (UI-12).

**NeoPixels** (UI-2), refreshed every 20 ms; rules in `synth_core::ui::lights` (`pixels`, `LoadLight`):

| Pixel | Shows |
|---|---|
| 1–4 | **Notes on parts 1–4**: lit while the part has a sounding voice (release tails included; `parts` in the stats line), part 1 blue, 2 green, 3 magenta, 4 orange; dark otherwise. |
| 1–4, a generator or the drum machine playing | **The beat**: all four pulse on each beat, brighter on a bar's first, fading over the beat; the colour is the section's in gen mode (intro blue; build and add yellow; drop and solo red; breakdown, bridge and thin purple; groove, cycle and trading fours orange; verse cyan; pre-chorus light cyan; chorus and head white; phase pink; stop dark; outro and ambient's sections green), white for the drum machine. The font and SID generators run ~85 ms ahead of the sound (their ring), so their pulse leads by that much. |
| 1–4, 1 s after a gen-mode button | The new energy (20 → 1 pixel … 100 → 4, white) or style (its number counted: 1–4 white, 5–8 cyan, from 9 magenta, starting again at one pixel every 4). |
| 1 | **The codec**: blue while it is set up (before the audio starts), then green for 1 s; after a failed set-up the error's colour for good (yellow read-back error, magenta timeout, red no answer: there is no sound, so the notes don't matter). |
| 5 | **Core 1's load**: the worst buffer of the last 240 ms, as a share of a buffer's time: green < 70 %, amber < 90 %, red ≥ 90 %; **red for 2 s after an underrun** (the stats' underrun count rose since the last check, every 240 ms), so a single click is seen. Core 0's voice job is inside core 1's time (core 1 waits for it). |

**The red LED is the Morse indicator** (UI-13, §15.6): it sends the announcements and, when idle, blips for 30 ms
every 2 s (the firmware runs). Start-up failures before the lights loop runs (the PSRAM, the card) are console lines,
not pixels.

#### 13.11.3 `synth-host gen` and MIDI export

```
synth-host gen "<id>" [-o out.wav] [--midi out.mid] [--bars N] [--tracks N] [--hash] [--events out.txt]
               [--sf font.sf2|.sf3] [--room MB] [--needs [--no-drums]]          the font set
               [--sid] [--chips 1|2] [--model 6581|8580]                        the SID set
               [--kit map.json [--kits DIR] [--kit-gain G]]                     the drum part on a sample kit (§16.12)
```

- Missing id keys take the defaults. `--tracks N` chains N endless-mode tracks. Prints the id(s) and the bars.
  `--needs` prints what a track needs of a font (programs, kits, megabytes).
- The host loop per block: if `sequencer().wants_pattern()`, `composer.next_bar`, load the patches in `loads`,
  `submit`; then render; collect `last_events()` (with absolute sample) for the hash, `--events` (one line per event)
  and MIDI.
- **SMF writer** (`smf.rs`, std): format 1, division 960 (= `PPQN`), track 0 = tempo map (FF 51 at every tempo change),
  time signature (FF 58), markers (FF 06, section names) and the id as track name; one MTrk per part with the role as
  its name, notes on the part's channel, and the font set's program changes. `SetParam` → CC when the parameter has a
  `cc` in `params.rs`, otherwise left out (counted and printed). Ticks come from the sequencer's ticks, not from
  samples, so the file has no rounding drift.

### 13.12 Tests (§12 style)

| Area | Test (measured property) | REQ |
|---|---|---|
| Clock | `sample_of` for 1 hour of 1/16 steps at 128.00 BPM: step n at exactly `ceil(n · 5625)` samples (no drift); at 60, 133.33 and 200 BPM within 1 sample of the exact rational value | GEN-2 |
| Clock | Tempo change mid-bar re-anchors: no step lost or doubled; swing 50 % = straight, 75 % → odd steps 120 ticks late | GEN-2 |
| Clock | MIDI out: 24 clocks per beat at 120 BPM, intervals 1,000 samples ± 1 | GEN-2 |
| Clock | MIDI follow: ticks at 125 BPM with ±48 samples of rng jitter → estimate within ±0.5 BPM after 2 beats; position never more than 40 ticks from the input over 64 bars | GEN-2 |
| Drum | Each instrument: finite, peak ≤ 1.0, `done()` within decay × 1.5; decay to −60 dB within 10 % of the `decay` param (kick, toms, hats) | GEN-3 |
| Drum | Kick: pitch over the last 50 % of the hit within 3 % of f0; energy above 5 kHz < −30 dB re total with snap 0 | GEN-3 |
| Drum | Hats: > 80 % of energy above 5 kHz; snare: noise band energy rises with `snap`; clap: 3 envelope peaks in the first 40 ms | GEN-3 |
| Drum | Closed hat chokes open hat: open-hat RMS 10 ms after the choke < −40 dB re before; note-off ignored | GEN-3 |
| Drum | `size_of::<DrumVoice>() ≤` largest other engine voice; params unique/in range (existing table test) | GEN-3 |
| Player | Step at tick t → NoteOn at sample `sample_of(t)`, frame correct across block boundaries; gate → NoteOff at the right sample; tie, ratchet counts, locks and lanes emit the right events | GEN-4 |
| Player | Probability 50 % over 10,000 steps → 45–55 % played; same seed twice → identical; 0 % never, 100 % always | GEN-4 |
| Player | Late pattern repeats the current one and counts it; pending offs survive the swap; ≤ 64 events per block, overflow deferred | GEN-4 |
| Voice | NoteOn at frame 17 with a kick → first non-zero output sample index 17 (±0) | GEN-1 |
| Euclid | E(k,n) has k hits, gaps differ by ≤ 1, rotation shifts; E(3,8) = `x..x..x.`; E(0,n) empty, E(n,n) full | GEN-5 |
| L-system | Known rule + depth → known string length and first 16 symbols; output never exceeds 512; melody within range | GEN-5 |
| Pink | 16,384 values: over octave bands 2–7 (those the 8 rows cover), power per band falls 2.0–4.0 dB per octave (white noise: within ±1 dB flat) | GEN-5 |
| Maps | Logistic r = 3.2 → period 2, r = 3.5 → period 4 (after warm-up); r = 3.9 → no period ≤ 32 in 1,000 steps; Hénon bounded for 10,000 steps at a = 1.4 | GEN-5 |
| CA | Rule 90 equals `l ^ r`, rule 150 `l ^ c ^ r`, 204 identity, 0 dies; rule 90 from one cell matches Pascal's triangle mod 2 for 15 generations (width 32) | GEN-5 |
| Orbit | c = 0 → constant; c = −1 → period 2 (0, −1); c = 1 → escapes at iteration 3; points in the table stay ≥ 16 iterations | GEN-5 |
| All gen | Same seed twice → identical output; different seeds → different (for 100 seeds, ≥ 95 distinct); flush rule: a denormal input gives 0 | GEN-5, GEN-9 |
| Harmony | Every generated note on strong steps is a chord tone; every note is in the scale (styles with `passing` excepted, §13.15); voice leading moves ≤ 7 semitones total per change | GEN-7 |
| Arrange | Template bars sum; roles enter/leave only on 4-bar boundaries; kick absent in breakdowns; energy curve monotonic in builds; fill in the bar before each drop | GEN-6 |
| Mood | Higher energy → more note-ons per bar (mean over 20 seeds) and higher tempo; higher darkness → more minor-family scales; density → more active roles | GEN-8 |
| Repro | Event hash of 32 bars identical over two runs and equal to the pinned value per id (§13.10); WAV of 8 bars bit-identical over two host runs (one `Synth` at a time) | GEN-9 |
| Repro | `TrackId` print → parse round trip; bad strings → `None`, never panic (fuzz with `Rng`) | GEN-9 |
| Endless | Two chained tracks: no gap (first note-on of B within 1 bar of A's last bar), tempo steps ≤ 1 BPM per bar | GEN-8 |
| SMF | Written file re-read by a small test reader: note count = player NoteOn count; first 100 note ticks equal the player's ticks; tempo meta present | GEN-11 |
| CPU | Bench rows for the drum kit and the sequencer (🔌, BENCH.md) | GEN-3, GEN-4 |

### 13.13 Design choices

1. **Chaos changes content, never form.** The form is fixed per style: 4- and 8-bar phrases, repetition, sections.
   Chaos (the fifth mood setting, 0–100, default 30) changes rhythms, melodies and how much varies. The meter and the
   form belong to the style.
2. **Scales:** the minor family by default (aeolian, dorian, phrygian, harmonic minor), major and mixolydian only at
   darkness below 50, pentatonic leads at high chaos. Lydian is ambient's alone.
3. **Track length:** 72–104 bars in most club tracks (about 2.5–3.5 minutes at 126 BPM); the 192-bar template only at
   low energy.
4. **Sounds:** factory patches by role, so a generated track uses the same sounds a player can.
5. **Drums are synthesized** in the 808/909 manner, with a `drive` on the kick for techno. A sample kit can play them
   instead (§16.12).
6. **Several sequencer tracks may play one part:** up to 12 tracks, one per drum instrument.
7. **Drums share the voice pool,** limited by the drum part's `max_voices`.
8. **The new-track button takes a fresh seed** from the TRNG and prints it, so each press is new music that can be
   replayed. Endless mode's own next track uses the derived seed, so a session is reproducible.
9. **Only the current generator version plays.** Old ids are refused with a message.
10. **3/4 and 6/8 only on request** (`m=34`, `m=68` in the id), never drawn (§13.15.3).
11. **Every style plays in every sound set,** even where it sounds odd. Each style starts in the set it was written
    for (§13.15.1).
12. **Styles are named by genre.** The generator imitates a style, never a melody; artists and songs are not named.

### 13.14 Styles (GEN-12)

A **style** is a row of a table the composer reads instead of fixed choices (`Style`, `generative/style.rs`):

| Field | What it sets |
|---|---|
| `tempo`, `swing` | BPM range when the id has no `t=`; swing range in ‰ |
| `kick`, `kick_alt`, `hat_hits`, `tom_fills` | the beat idiom (`KickIdiom`: kick, backbeat, ghosts), an alternative drawn half the time, hits of the Euclidean hats, fills on the toms |
| `kit` | each of the 43 drum parameters drawn within a range (the kit is sent as `SetParam`s) |
| `bass`, `bass_alt` | the bass idiom (`BassIdiom`), an alternative drawn half the time |
| `min_darkness`, `modes`, `progressions`, `major_progressions`, `colours`, `plain_chords`, `extended` | the harmony choices of §13.7; only triads; always sevenths and ninths |
| `generated`, `stay`, `substitute`, `half_time`, `lift`, `relative`, `pedal_bass`, `inversions` | the chances of §13.7's variations |
| `form`, `template_bonus`, `song`, `song_templates`, `role_shift`, `pad_chance` | the form and templates (§13.8, §13.15.4), the chance of a song in a club style, each role's threshold, how often the pad plays |
| `meters`, `free`, `figures`, `swells`, `stabs`, `chord_arp`, `pentatonic`, `passing` | features of §13.15 |
| `bass_patches`, `pad_patches`, `lead_patches`, `arp_patches`; `gm`; `sid`; `first` | the sounds in each sound set, and the set it starts in (§13.15.1) |

The style is part of the track id. The 32 styles: `house` (default), `techno`, `electro`, `trance`, `dnb`,
`breakbeat`, `dubstep`, `synthwave`, `italo`, `acid` (this section); `minimal`, `ambient`, `eurodance`, `pop80`,
`chiptune`, `metal`, `cutup` (§13.15.6); `jazz` (§13.15.9); `dubtechno`, `garage`, `lofi` (§13.15.10–12); `reggae`,
`ska`, `funk`, `berlin`, `blues`, `afro`, `latin`, `baroque`, `triphop`, `psytrance`, `jungle` (§13.15.13).
`TrackId::parse` refuses any other name.

| Style | Tempo | Swing | Beat | Bass | Harmony | Kit |
|---|---|---|---|---|---|---|
| House | 120–126 | 50–56 % | four-on-the-floor, clap 2/4, off-beat hats | off-beat root | minor progressions, pads | round kick, bright clap |
| Techno | 126–134 | 50 % | four-on-the-floor, rolling/chaotic hats | rolling 16ths | pedal or 2-chord, sparse pads | long driven kick, dark hats |
| Electro | 100–125 | 50–56 % | syncopated 808 kick, clap 2/4, cowbell/toms, the beat from bar 0 | sequenced octaves | minor riffs, brass stabs, sparse pads | long clean 808 kick, snappy snare (80s Street Sounds Electro) |
| Trance | 136–140 | 50 % | four-on-the-floor, off-beat open hat | rolling off-beat 16ths | minor epic progressions, arps, supersaw | clean kick, long open hat |
| Drum & bass | 170–176 | 50 % | two-step break (kick 1 and "and" of 3, snare 2/4) | sub/reese, long notes | minor, pads | tight kick, cracking snare |
| Breakbeat | 125–135 | 52–58 % | broken beats (fixed idioms) | syncopated | minor | crunchy kit |
| Dubstep | 138–142 | 50 % | half-time (snare on 3) | wobble (the growl patch's LFO, its rate set per bar to a beat division) | minor/phrygian | huge kick, big snare |
| Synthwave | 80–118 | 50 % | rock beat from the first bars, straight 8th hats, tom fills | octaves | minor or major, add9 and sevenths, arps, key lifts | big gated snare, big toms |
| Italo | 120–135 | 50 % | four-on-the-floor and claps from the start, off-beat open hat, tom fills | octaves | minor or major triads and sevenths, arps, key lifts | clean kick, bright clap |
| Acid | 122–135 | 50–54 % | four-on-the-floor, busy hats | a 16-step line with accents and slides, the cutoff opening through each section | minor pedals and short vamps, sus chords | driven kick, short hats |

### 13.15 More styles and song form (GEN-13, GEN-14)

Styles beyond the first ten (D-23): some are written for a SoundFont rather than the engines, some have forms, meters
and harmony of their own.

#### 13.15.1 Sound sets

The generator's notes can be played by three **sound sets**. The set is a playback setting, like the loaded font: it is
**not** part of the track id and never changes the event stream (an id's event hash is the same in every set).

| Set | Plays | Where | Chosen by |
|---|---|---|---|
| Engines | factory patches by role (§13.9) | the synth's voices | default; menu *Generator (synth engines)* |
| Font | GM programs by role, drums on channel 10 | core 0, the SF2 synth, into the PSRAM ring | `sf gen on`; menu *Generator (SoundFont)* |
| SID | SID patches by role, 1 or 2 chips | core 0, the SID chip, into the PSRAM ring (§13.16) | `sid gen on`; menu *Generator (SID)* |

Each style has a list per role for each set:

```rust
pub enum SoundSet { Engines, Font, Sid }
// in Style:
pub first: SoundSet,                 // the set it is written for: the menu and `synth-host gen` start there
pub gm: GmLists,                     // { bass, lead, pad, arp, fx, kit: &'static [u8] }: GM programs, 0-based;
                                     //   empty = the engine patch's `factory_program`. Kits are channel 10 programs:
                                     //   0 standard, 8 room, 16 power, 24 electronic, 25 TR-808, 32 jazz, 40 brush
pub sid: &'static SidStyle,          // §13.16.3
```

- **Choice:** one program per role per track, `pick(list)` from `GenRng::new(derive(seed, tag("gm"), part))` (the SID
  set: `tag("sid")`). These are streams of their own, so the engines' patches, the patterns and the hash don't depend
  on them. The cut-up form changes part 6's program per section (§13.15.4).
- **Program changes** go out at the bar the part's patch loads. `Composer::program` answers for the board's program
  changes, for `Needs::from_composer` (so a font subset holds exactly what plays, §14.6) and for the MIDI export. Drum
  kits other than 0 are bank-128 presets; a font without that kit plays kit 0.
- **Sends per channel:** in the font set the parts' reverb and chorus sends are CC 91 and 93 per channel. Ambient's
  space, pop80's gated snare and the cut-up's big hits depend on them.

#### 13.15.2 What the generator assumes

What holds for every style, and what a style may change:

| Rule | Exceptions |
|---|---|
| 4/4, 16 steps of 1/16 per bar | 3/4 and 6/8 with 12 steps, on request (§13.15.3). Rhythm masks and strong steps follow the meter. |
| Part 1 plays drums; the kit is sent as `SetParam`s at bar 0 | Drumless styles (`KickIdiom::None`, `Soft`): no drum roles; ambient may have a soft beat. |
| An outro's last 8 bars play only kick and closed hat, and the next track's patches load there | Drumless styles and jazz: a one-bar breath (§13.15.4, §13.15.9). |
| No bar is empty (tested over `StyleId::ALL`) | That breath, and the cut-up's stop bars (at most 2 together, never in the last 8 bars). |
| Intro, build, drop, breakdown, groove, outro; energy decides who plays | Each form has its own sections and rules (§13.15.4). |
| A new lead motif per section | The song form keeps one hook for all choruses. |
| Phrases of 4 and 8 bars | None: all forms use them (jazz's blues: 12). |
| Every note is in the scale; chord tones on strong steps | Styles with `passing` (metal, jazz): chromatic notes on weak steps only. Metal's ♭2 and ♭5, jazz's approach notes and changes. |
| Sounds are factory patches under the CPU rule (§13.1.2) | The font and SID sets have their own lists; the CPU rule is for the engines set only. |
| The tempo counts quarter notes, 60–200 BPM (up-tempo jazz to 240) | A 6/8 track's tempo is in quarter notes too (a dotted quarter = 1.5 beats). |

#### 13.15.3 Meter

```rust
pub enum Meter { Four4, Three4, Six8 }   // `Style::meters` lists what a style allows
// Pattern has `steps_per_bar` (16 or 12) and `beat_steps` (4 or 6); bar_ticks = steps_per_bar · STEP_TICKS
```

| Meter | Steps per bar | Beats (for the lights) | Strong steps | Medium | MIDI file FF 58 |
|---|---|---|---|---|---|
| 4/4 | 16 | 4 × 960 ticks | 0, 4, 8, 12 | 2, 6, 10, 14 | `04 02 18 08` |
| 3/4 | 12 | 3 × 960 | 0, 4, 8 | 2, 6, 10 | `03 02 18 08` |
| 6/8 | 12 | 2 × 1,440 | 0, 6 | 3, 9 | `06 03 18 08` |

- The clock is the same in every meter (ticks, quarter-note tempo, swing on odd 1/16 steps). `BAR_TICKS` is the 4/4
  value; code that needs a bar's length asks the pattern. MIDI clock out counts quarter notes.
- A meter holds for a whole track, and endless mode keeps it.
- 3/4 and 6/8 are **only on request**, never drawn. The request is part of the track id, since it changes the music:
  `m=34` or `m=68`. `parse` refuses it for a style whose `meters` doesn't have it. Minimal has both, jazz has 3/4. A
  4/4 id prints no `m`.

#### 13.15.4 Forms and song form

Each style has a **form**; its weights pick among the form's templates.

```rust
pub enum Form { Club, Drift, Song, Process, CutUp, Jazz, Loop, Blues }   // Jazz: §13.15.9, Blues: §13.15.13
pub enum SectionKind { Intro, Build, Drop, Breakdown, Groove, Outro,        // Club, Loop
                       Rise, Float, Ebb,                                    // Drift
                       Verse, PreChorus, Chorus, Bridge, Solo,              // Song
                       Add, Cycle, Phase, Thin,                             // Process
                       Stop,                                                // CutUp
                       Head, Trade }                                        // Jazz
// the numbers are in `Marker`: append only
```

| Template | Form | Sections (bars) | Bars |
|---|---|---|---|
| A–D | Club | §13.8 | 72–192 |
| S long drift | Drift | Intro 16, Rise 32, Float 32, Ebb 32, Outro 16 | 128 |
| T two waves | Drift | Intro 8, Rise 16, Float 24, Ebb 16, Rise 16, Float 16, Outro 8 | 104 |
| E verse–chorus | Song | Intro 8, Verse 16, Chorus 16, Verse 16, Chorus 16, Bridge 8, Chorus 16, Outro 8 | 104 |
| F with pre-chorus | Song | Intro 8, Verse 16, Pre 8, Chorus 16, Verse 16, Pre 8, Chorus 16, Solo 16, Chorus 16, Outro 8 | 128 |
| G short | Song | Intro 4, Verse 8, Chorus 8, Verse 8, Chorus 8, Bridge 8, Chorus 16, Outro 4 | 64 |
| H riff | Song | Intro 8, Verse 16, Chorus 8, Verse 16, Chorus 8, Solo 16, Breakdown 8, Chorus 16, Outro 4 | 100 |
| P arch | Process | Intro 8, Add 24, Cycle 16, Phase 24, Cycle 16, Thin 16, Outro 8 | 112 |
| Q cycle | Process | Intro 4, Add 16, Cycle 32, Thin 8, Add 16, Cycle 16, Outro 4 | 96 |
| R cut-up | CutUp | 12–20 sections of 4 or 8 bars drawn from Groove, Breakdown, Drop and Stop (1–2 bars), Intro first, Outro 8 last | 80–112 |
| U long dub | Loop | Intro 16, Groove 32, Breakdown 16, Groove 48, Outro 16 | 128 |
| V two dub-outs | Loop | Intro 16, Groove 24, Breakdown 8, Groove 32, Breakdown 8, Groove 24, Outro 16 | 128 |
| W beat tape | Loop | Intro 4, Groove 16, Breakdown 4, Groove 16, Outro 8 | 48 |
| X beat tape, two breaks | Loop | Intro 8, Groove 16, Breakdown 8, Groove 16, Breakdown 4, Groove 16, Outro 8 | 76 |

Section energies (first bar → last bar; the club form's are in §13.8): rise 20→40, float 45→50, ebb 40→25; verse 55,
pre-chorus 55→75, chorus 85, bridge 40, solo 80 (a song's intro 40); add 40→70, cycle 70→75, phase 65→70, thin 60→35;
stop 80; head 70, trade 85. They are scaled by the mood as in §13.8. In the drift, process and jazz
forms, and in a song's verses, choruses, bridge and solo, the form's rules decide who plays, not the energy.

**Drift form** (ambient). Ambient works on *layers* fading in and out over many bars and on slow harmony. (The process
form is different: it keeps a steady pulse and works on figures.)

- **Layers:** the drone (bass), the pad, the texture (arp) and the fragments (lead). The drone and the pad fade in over
  the intro. A **rise** brings in the missing layers, one every 8 bars. A **float** has all of them. An **ebb** takes
  them out, one every 8 bars: fragments, texture, then the drone; the pad stays, and the outro leaves it alone. Every
  fade is 8 bars, a lane on `part.expression` (font: CC 11). No drops, builds, fills or risers.
- **Pulse:** 40 % of the tracks have a `Soft` beat: a kick on 1 at velocity 30–50 and 8th hats at 20–40, only in float
  sections. "Free" time (`Style::free`, 40 % of the tracks): notes start off the grid (`offset` up to ±254 ticks) with
  long, tied gates, so no pulse is heard; the clock still runs (tempo 60–90), so bars and the hash work as everywhere.
- **Harmony:** modal (lydian, mixolydian, dorian, aeolian). The drone holds a pedal for a whole section: mostly the
  tonic, else the fifth or the fourth. Over it one chord, or (75 %) two swaying, each held 4 or 8 bars, in sus2, sus4,
  add9 or triads, never diminished. The outro is on the home chord.
- **Fragments:** 2–5 notes of the mode's pentatonic every 4 or 8 bars (per track), then rests. 40 % of the time a
  fragment comes back on the new chord.
- **Space:** at bar 0 the reverb sends are set to 0.6–0.9 on all layers and the delay sends to 0.3–0.6 on fragments and
  texture. Half the floats start with a long sound on part 6 (sea, breath, reverse cymbal, rarely a bird).

**Song form** (pop80, metal; eurodance 30 %, chiptune and garage 40 % of their tracks).

- **The last chorus** has 5 more energy and takes the key lift (`Style::lift`).
- **The lead replaces a singer.** A verse plays a *call-and-answer* phrase of 4 bars: bars 1–2 the call (the same in
  every verse), 3–4 the call with its last 4–8 steps new, a breath at the end of each, within a tenth. The chorus plays
  the **hook**: one 2- or 4-bar motif per song from `derive(seed, tag("hook"), 0)`, a stepwise pink line of 4–6 notes a
  bar, fitted to each bar's chord, the same in every chorus (only the last bar of each 8 varies). A solo is the lead's
  chaotic generators (orbit, Hénon) over the chorus chords.
- **Harmony:** chorus, solo, intro and outro play the track's progression; verses and pre-choruses the second one, or
  (50 %) the first at half time; a pre-chorus ends on the fifth degree, sus4; the bridge has a generated progression
  that starts away from home (the fourth or sixth degree).
- **Roles:** verse: kick, backbeat, closed hat, bass, lead and a thin pad (half the bars at most); pre-chorus adds the
  arp; chorus: all; bridge: kick, closed hat, bass, pad, and the lead in its second half; solo: all but arp and perc.
  Metal's rhythm guitar (the arp) plays in verses and solos too. Fills at the end of a verse or pre-chorus before a
  chorus; no risers.

**Process form** (minimal).

- **Intro:** the arp's figure alone. **Add:** a role enters every 4 bars (arp figure, pad pulse, bass, lead figure), and
  each figure grows by *addition*: it gains a note each time round, from 2–4 notes to 8–12.
- **Cycle:** all roles; the chord cycle (2–4 chords, 1 or 2 bars each) repeats; figures fixed.
- **Phase:** the lead plays the arp's figure an octave up, rotated one more note every 2 or 4 bars until it is back in
  phase. The figure is cut short enough to finish in the section.
- **Thin:** figures lose a note each time round, and a role leaves every 4 bars, the arp last.
- **Dynamics instead of drops:** over each section the melodic parts' expression swells 0.6 → 1.0 (at the middle) → 0.7,
  with a timpani note on part 6 at the peak of sections of 8 bars or more.

**Cut-up form** (cutup). Template R: an intro of 4 or 8 bars, then pieces of 4 or 8 bars drawn from groove, breakdown
and drop (weights 4, 2, 3), 80–104 bars with the intro and outro, plus stops of at most 8 bars in all, then an outro
of 8.

- **Stop:** 1 or 2 bars, never two sections in a row or straight after the intro. From a beat of its first bar (1, 2, 3
  or 4) nothing starts and every sounding note is cut. A second bar is silent.
- **Hits:** in drops, and in 60 % of the grooves, part 6 plays 1–4 orchestra-hit stabs per bar: a power chord or triad
  on the bar's root, mostly on the kick's steps.
- **One-shots:** in other sections part 6 plays one voice or sound-effect program (§13.15.6) at the section's start.
- **Stutter:** in 30 % of the bars of grooves and drops the last beat repeats its first 1/8 with ratchets.

**Loop form** (dub techno U and V, lo-fi W and X, by `template_bonus`). No builds, drops, risers or snare rolls:
grooves (the club form's energy and roles), breakdowns where the kick and bass leave (dub techno: the "dub-out", its
stabs echoing on; lo-fi: the beat drops out under the keys), and the drummed hand-over of §13.11.1. The movement comes
from the style: dub techno's drift (§13.15.10), lo-fi's variations every 4 bars and second progression (§13.7).

**Endless hand-over without drums.** A drumless style ends its outro on the home chord held by the pad, then one bar
where nothing starts; the next track's patches load in that bar. So there is a gap of up to one bar between its tracks,
a breath rather than a cut (GEN-8 is read that way for these styles). Ambient's soft beat counts as drumless. The rule
is the same in the font and SID sets, where loading is cheap, so that the events don't depend on the set.

#### 13.15.5 New idioms

The idioms these styles add to §13.14's. Those of jazz are in §13.15.9, of dub techno, garage and lo-fi in
§13.15.10–12, and the table styles' in §13.15.13.

| Kind | Idiom | What it plays | Styles |
|---|---|---|---|
| Beat | `None` | no kit; part 1 silent; the roles kick … perc never play | minimal, ambient |
| Beat | `Soft` | kick on 1 at velocity 30–50, 8th closed hats at 20–40; Float sections only | ambient |
| Bass | `Drone` | the section's pedal tone in MIDI 45–57, tied through the section (a new note only when the pedal changes) | ambient |
| Beat | `Pop` | `ROCK` with 8th hats, a big snare on 2 and 4 at 115 (gated: the kit's long snare in a room, reverb send 0.3; font: the power kit), tom fills | pop80 |
| Beat | `DoubleKick` | kick on every 1/16 in choruses and solos, 8ths in verses, snare on 2 and 4, open hat as the crash on a section's first beat; `ROCK` in the other sections | metal |
| Beat | `Thrash` | instead of `DoubleKick` at 160 BPM or more: kick and snare in alternating 8ths | metal |
| Beat | `Chopped` | a `BREAKS` pattern cut into quarter-bar pieces, re-ordered per bar by rng | cutup |
| Bass | `Ground` | a repeating line through the chord cycle in quarters or 8ths, stepwise between the roots (a ground bass) | minimal |
| Bass | `Pulse8` | repeated 8ths on the root, octave on the last 8th | pop80 |
| Bass | `Riff` | follows the rhythm guitar's root (the riff below) an octave lower | metal |
| Bass | `PwOctaves` | 16th octave jumps (the SID patch sweeps the pulse width) | chiptune |
| Figure | `figure` (`generative/figure.rs`) | a cell of chord tones (broken chords: 1-5-8-5, 1-3-5-3, Alberti 1-5-3-5, 1-5-8), grown and shrunk by addition/subtraction, rotated for phasing | minimal |
| Riff | `riff` (`generative/riff.rs`) | 16 steps: palm-muted root 8ths/16ths (gate 1–2, velocity 70–90) with accented power chords (gate 4–8, velocity 110–127) (2–5 a bar) on root + 0, 1, 3, 5, 6, 7, 8, 10 semitones; 1 and 6 only on weak steps. One riff per section kind, its last beat varied every 4th bar | metal |
| Pad | `ChordArp` | the pad's chord on every 8th; the SID set plays each as an arpeggio at 50 Hz, the "pad" of the chip era | chiptune |

#### 13.15.6 The styles

| Style | Tempo | Swing | Meter, forms | Beat | Bass | Harmony | First set |
|---|---|---|---|---|---|---|---|
| `ambient` | 60–90 (or free time) | 50 % | 4/4, Drift | `None` or `Soft` | `Drone` | modal (lydian, dorian, mixolydian, aeolian), pedal tones, sus2/sus4/add9, a chord every 4–8 bars; reverb- and delay-heavy | Font |
| `minimal` | 96–144 | 50 % | 4/4 (3/4, 6/8 on request), Process | `None` | `Ground` | chord cycles of 2–4 chords (i–VI–III–VII, i–iv, a Pachelbel-like major one); aeolian, dorian, major; triads and sus, no sevenths; no drops | Font |
| `eurodance` | 130–142 | 50 % | 4/4, Club; 30 % Song | four on the floor, clap 2/4, off-beat open hat | `OffBeatRoot`, `Octaves` | minor, i–VI–III–VII and i–VI–VII; piano/organ stabs | Engines |
| `pop80` | 100–124 | 50–54 % | 4/4, Song | `Pop` | `Pulse8`, `Octaves` | major and minor (I–V–vi–IV, vi–IV–I–V), sevenths and add9 colours, key lift on the last chorus | Font |
| `chiptune` | 120–160 | 50 % | 4/4, Club; 40 % Song | four on the floor or `Rock`, on one SID voice | `PwOctaves` | minor and major, pentatonic leads, chords as `ChordArp` | SID |
| `metal` | 96–200 | 50 % | 4/4, Song (template H) | `DoubleKick`, `Thrash`, `Rock` | `Riff` | power chords; aeolian, phrygian, harmonic minor; ♭2 and ♭5 on weak steps | Font |
| `cutup` | 92–120 | 50–56 % | 4/4, CutUp | `Chopped`, big gated drums | syncopated, sparse | minor, few chords, stabs | Font |

**Instruments per set** (GM programs 0-based, as `factory_program`; engine patches by factory number; SID
patches §13.16.3). The fx role is part 6. Each list is picked from by rng (§13.15.1).

| Style | Role | Font (GM) | Engines (factory) | SID |
|---|---|---|---|---|
| minimal | bass | 42 cello, 32 acoustic bass, 70 bassoon, 67 baritone sax | 029 FM deep bass, 001 sub bass | triangle bass |
| | lead (figure 2) | 0 piano, 65 alto sax, 64 soprano sax, 73 flute, 71 clarinet | 009 FM e-piano, 028 FM pluck | pulse lead, no vibrato |
| | pad (pulse) | 48 strings, 49 strings 2, 44 tremolo strings, 61 brass section, 60 horn, 52 choir | 006 sub strings, 023 hollow strings, 012 FM brass | filtered saw swell |
| | arp (figure 1) | 0 piano, 12 marimba, 11 vibraphone, 6 harpsichord, 45 pizzicato | 028 FM pluck, 010 FM bell, 022 bright keys | pulse pluck |
| | kit, fx | none; fx: 47 timpani (swell peaks only) | none | none |
| ambient | bass (drone) | 89 warm pad, 92 bowed pad, 19 church organ, 49 strings 2 | 029 FM deep bass, 003 sub pad | triangle drone, slow attack |
| | lead (fragments) | 8 celesta, 11 vibraphone, 98 crystal, 10 music box, 75 pan flute | 010 FM bell, 028 FM pluck | ring-mod bell |
| | pad | 88 new age, 89 warm, 91 choir pad, 92 bowed, 94 halo, 95 sweep, 52 choir aahs | 032 evolving pad, 030 glass pad, 015 FM pad, 018 vowel pad | slow-attack pulse, PW and filter sweeps |
| | arp (texture) | 99 atmosphere, 102 echoes, 96 rain, 46 harp | 024 noise texture, 031 WT arp (slow) | slow chord arp, filtered |
| | kit, fx | 0 standard or 25 TR-808 (soft beat only); fx 122 seashore, 121 breath, 119 reverse cymbal, 123 bird (rare) | 033 (soft); 008 noise sweep | SID kit (soft); noise sweep |
| eurodance | bass | 38, 39 synth bass | 001, 019 PWM bass, 025 | PW bass |
| | lead (hook) | 81 saw lead, 80 square lead, 90 polysynth | 002 sub lead, 016 FM lead, 017 morph lead | PW lead |
| | pad | 90 polysynth, 89 warm pad, 48 strings | 026 supersaw, 003 sub pad | chord arp |
| | arp (stabs) | 1 bright piano, 0 piano, 17 percussive organ | 022 bright keys, 020 WT organ, 009 | saw arp |
| | kit, fx | 24 electronic, 25 TR-808; fx 55 orchestra hit | 033; 008 riser | SID kit |
| pop80 | bass | 38, 39 synth bass, 33 finger bass, 36 slap bass | 019 PWM bass, 001, 011 FM bass | PW bass |
| | lead (singer) | 65 alto sax, 66 tenor sax, 81 saw lead, 62 synth brass, 22 harmonica | 002, 007 sync lead, 005 sub brass | PW lead, vibrato |
| | pad | 89 warm pad, 90 polysynth, 50 synth strings | 003, 026, 006 | filtered saw swell |
| | arp (keys) | 5 DX electric piano, 4 electric piano, 0 piano, 62 synth brass stabs | 022, 009, 012 FM brass | saw arp |
| | kit, fx | 16 power (gated snare), 24 electronic; fx 55 | 033 | SID kit |
| chiptune | bass | 38 synth bass, 80 square | 019 PWM bass | PW bass |
| | lead | 80 square, 81 saw | 016 FM lead, 031 WT arp | PW lead, delayed vibrato |
| | pad, arp | 80 square, 81 saw (as `ChordArp`) | 031 WT arp | chord arp |
| | kit, fx | 24 electronic, 25 TR-808 | 033 with short hats | SID kit |
| metal | bass | 34 pick bass, 33 finger bass | 001, 027 reese | saw bass |
| | lead (solo) | 30 distortion guitar, 29 overdriven guitar | 007 sync lead, 002 (with a `filter.drive` lock) | sync lead |
| | pad | 48 strings, 19 church organ, 52 choir (rare: "symphonic") | 003, 006 | filtered saw |
| | arp (rhythm guitar: the riff) | 30 distortion guitar, 29 overdriven guitar | 005 sub brass, 007 (drive lock) | pulse with sync |
| | kit, fx | 16 power, 0 standard | 033 (driven kick) | SID kit |
| cutup | bass | 38, 39 synth bass | 001, 011 | PW bass |
| | lead (voice) | 54 synth voice, 53 voice oohs, 85 voice lead | 018 vowel pad | ring-mod lead |
| | pad | 52 choir, 91 choir pad, 48 strings | 018, 030 glass pad | filtered saw |
| | arp (stabs) | 55 orchestra hit, 61 brass section | 012 FM brass | noise+pulse stab |
| | kit, fx | 16 power, 24 electronic, 25 TR-808; fx 55 (hits), 53, 54, 85 (voices), 116 taiko, 120–127 (fret noise, breath, seashore, bird, telephone, helicopter, applause, gunshot) | 033; 008, 024 noise texture | SID kit; noise sweep |

Minimal, metal and cutup sound thin or odd in the engines set (no piano, guitar or sampled hits): they are font-first
styles, playable on the engines for completeness. The SID set makes every style a chip tune.

#### 13.15.7 Files

`generative/style.rs` (the rows, `SoundSet`, GM lists, `Meter`), `generative/harmony.rs` (lydian),
`generative/arrange.rs` (`Form`, templates, sections, layer fades, stops), `generative/figure.rs`,
`generative/riff.rs`, `generative/jazz.rs`, `generative/groove.rs`, `generative/style_grooves.rs` and
`generative/compose/grooves.rs` (§13.15.13), `generative/compose.rs` (hook, figures, riffs, idioms, swells),
`sid/patch.rs` (the SID lists), `seq/pattern.rs` (`steps_per_bar`), `midi/smf.rs` (`factory_program`),
`sf2/subset.rs` (`Needs` with kits), `synth-host/src/smf.rs` (FF 58), `ui/menu.rs` (the style names; the widest must fit
from column 22 on).

#### 13.15.8 Tests (§12 style)

| Area | Test (measured property) | REQ |
|---|---|---|
| Pinned styles | The 16-bar event hash of one id per style is pinned (`the_old_styles_keep_their_events`, `the_phase_9_styles_keep_their_events`) | GEN-9, GEN-13 |
| Sound sets | The same id in the engines, font and SID sets gives the same event hash; font programs per role come from the style's list (500 tracks: every program on the list appears, none off it); an empty list maps through `factory_program` | GEN-14 |
| Needs | `Needs::from_composer` for a font-first style holds every program and kit that plays (compare with the MIDI export's program changes) | GEN-14 |
| Meter | 3/4: bars of 2,880 ticks, 12 steps, beats 0–2 on the lights; 6/8: beats every 1,440 ticks; FF 58 in the SMF | GEN-13 |
| No drums | minimal and ambient (soft beat off): no note on part 1 in 20 tracks; no bar empty but the hand-over bar; the next track's loads only in that bar | GEN-13 |
| Ambient | Drift templates sum; in Rise one layer enters per 8 bars and its expression lane lasts 8 bars; in Ebb layers leave one by one, the pad stays; chords change at most every 4 bars; the bass holds the pedal for a section; lead fragments ≤ 5 notes per 4 bars; soft beat velocities ≤ 50 and only in Float; free time: offsets non-zero and gates tied; reverb sends ≥ 0.6; every note in the mode (lydian included) | GEN-13 |
| Meter id | `m=34`/`m=68` round-trip through `TrackId`; refused for a style without that meter; a 4/4 id prints no `m=`; the plan never draws 3/4 or 6/8 on its own | GEN-9, GEN-13 |
| Song form | Templates E–H sum; the hook's notes (relative to the chord) identical in every chorus but the last bar of each 8; verses have ≥ 25 % rests; chorus energy > verse energy; the last chorus lifted when the style lifts | GEN-13 |
| Process | Add: the figure's length grows by 1 per repeat to its maximum; Phase: the lead's rotation increases by one note every 2 or 4 bars and returns to 0; Thin shrinks; velocity swells rise then fall in each section | GEN-13 |
| Cut-up | A stop bar: no note-on after the stop step, every sounding note off at it; ≤ 2 stop bars in a row; none in the last 8 bars; hits on part 6 with the style's program | GEN-13 |
| Metal | Riff: accents are power chords, ♭2/♭5 only on weak steps; double kick on every 1/16 in choruses; tempo ≥ 160 → `Thrash` | GEN-13 |
| Styles | Each new style's signature (tempo range, beat, bass idiom, form); the empty-bar test over `StyleId::ALL` with the cut-up's stop and the drumless hand-over as the only exceptions | GEN-13 |

#### 13.15.9 `jazz`: a piano-led small group (GEN-15)

Shown in menus as **"Jazz (nice)"**; `st=jazz` in track ids. A piano trio (piano, acoustic bass, drums), sometimes a
quartet with a horn or vibes. Font-first: the engines can't make a convincing piano or upright bass, but the engines
and SID sets stay available.

| Style | Tempo | Swing | Meter, forms | Beat | Bass | Harmony | First set |
|---|---|---|---|---|---|---|---|
| `jazz` | ballad 56–80, medium 110–170, up 180–240, bossa 120–150 | triplet feel (66.7 % of the beat, by step offsets; the pattern's own swing is 50 %), lighter above 200 BPM (58 % at 240); bossa straight | 4/4 (3/4 waltz on request: `m=34`), `Jazz` (its own form, below) | `Ride`, `Brushes` (ballad), `Bossa` | `Walking` (two-feel in heads and ballads), bossa root–fifth | seventh chords and extensions, generated changes | Font |

**Variants**, drawn by the plan per track: medium swing 45 %, up-tempo 20 %, ballad 20 %, bossa 15 %. The waltz is
never drawn, only requested (§13.15.3). A tempo range in the id keeps the variants that meet it.

**Harmony** (`generative/jazz.rs`). Chord qualities maj7, 6/9, m7, m6, 7, 9, 13, 7♭9, 7♯9, 7alt, m7♭5, dim7. Changes
are generated, never taken from standards: chains of ii–V–I and minor ii–V–i through related keys (the fourth up, the
minor third down), I–vi–ii–V and iii–VI–ii–V turnarounds, the 12-bar jazz blues (I7 IV7 I7 I7 · IV7 ♯iv° I7 VI7 · ii7
V7 I7 V7) with its variations. 35 % of medium and up-tempo tracks are a blues; the others an AABA of 32 bars, in minor
70 % of the time when the mood is dark. Substitutions on a dominant by rng: tritone (25 %), backdoor ii–V (10 %), a
secondary dominant before a target (30 %). Each chord has a chord-scale (ionian on maj7, lydian on 6/9, dorian on m7
and m6, mixolydian on 7, 9 and 13, half-whole on 7♭9 and 7♯9, altered on 7alt, locrian ♮2 on m7♭5, whole-half on dim7)
that lines and solos use.

**Voicings.** Rootless left-hand A/B forms (3–7–9–13 / 7–3–13–9 shapes; 4 notes) in the register around middle C
(MIDI 48–67), chosen for the whole form at once (a Viterbi pass) to move each voice the least, at most 4
semitones; a dominant's 7th falls a step into the next 3rd. The bass owns the root. The search needs ~1.3 KB of stack,
so it runs with the first bar, not in `Composer::new`.

**Bass `Walking`.** Quarter notes; beat 1 is a chord tone (root ≥ 70 %); beat 4 approaches the next chord's root by
a half step (above or below), a scale step or its fifth; middle beats are chord or scale tones. Two-feel (half
notes, root and fifth) in the intro, in a ballad's heads and in the first head's A sections. A bossa plays root
and fifth on 1, the "and" of 2, 3 and the "and" of 4. Range E1–C3 (MIDI 28–48).

**Beats.** `Ride`: the ride cymbal's spang-a-lang (beats, plus the swung "a" of 2 and 4), hi-hat foot on 2 and 4,
the kick feathered softly on beats (velocity ≤ 40) with an occasional "bomb", snare ghost notes (≤ 35) and comping
accents that answer the piano. `Brushes`: a brush kit's swish on beats and the snare on 2 and 4, softly. `Bossa`:
straight eighths on the hat, cross-stick on the 3–2 bossa clave, kick on 1, 3 and the "and"s of 2
and 4. Fills at form boundaries; trading fours: four bars of drum solo after four of the soloist.

**Piano comping.** Stabs of the voicing on Charleston rhythms (1, the "and" of 2), anticipations of the next chord,
or held through a bar; 1–3 stabs per bar, never on every beat; fewer while the lead plays, more in its rests (call
and answer). No pedal held across a chord change.

**Lines.** The head melody: generated per track from the chord-scales, chord tones on strong beats, approach notes and
enclosures into them, phrases of 4 bars (call, its end, answer, breath), the A sections the same but for their last
bar. Solos: phrases of 2–4 bars, each ending in a breath; the chaotic generators (Hénon or orbit) pick scale-degree
contours over the chord-scale, with eighth-note lines, triplets, rests; the piano solos with its right hand while the
left hand keeps comping.

**Form** (`Form::Jazz`, its own form drawn per track: `arrange::jazz`). Intro (4 or 8 bars of a turnaround vamp on the
piano; in an 8-bar one the bass and drums join halfway) · head (AABA 32 bars or two blues choruses) · solos (the
piano, then in a quartet the horn: 1–2 choruses of an AABA or 3–4 of a blues each; in a ballad one chorus in all) ·
trading fours (a head's length; 30 % of quartets, 20 % of trios, never in a ballad) · head out · tag (the last
turnaround three times, then the tonic chord held for two bars with a ride swell) · a breath of one bar, where the
next track loads (§13.15.4). In the waltz a chord lasts a bar, so every length doubles.

**Instruments** (GM programs 0-based; kits as GS bank 128 programs).

| Role | Font (GM) | Engines (factory) | SID |
|---|---|---|---|
| bass | 32 acoustic bass (33 finger bass rare) | 029 FM deep bass | triangle bass |
| lead (head, solos) | 0 piano (trio, half the tracks); quartet: 66 tenor sax, 59 muted trumpet, 11 vibraphone, 26 jazz guitar, 56 trumpet | 009 FM e-piano, 016 FM lead | pulse lead with vibrato |
| pad (comping left hand) | 0 piano (4 electric piano rare) | 009 | chord arp |
| arp | unused | 022 bright keys | — |
| kit | 32 jazz kit, 40 brush kit (ballads), 0 standard if the font lacks them | 033 (soft) | SID kit, soft |

**Humanising** (jazz only): timing ±4 ticks, velocity ±4–5, from a stream per bar.

**Voices.** Comping ≤ 4, bass 1, lead 1–2, drums ≤ 4 at once: within the board's 12 SoundFont voices (§14.6).

**Tests** (GEN-15): every chord tone of the comping is a 3rd, 7th or extension (no root in rootless voicings), each
voice moves ≤ 4 semitones between chords; walking bass: 4 notes per 4/4 bar outside two-feel, beat 1 a chord tone, the
note before a chord change ≤ 2 semitones (or a fifth) from the next root; the ride on every beat in `Ride`, hat foot
on 2 and 4; swing: off-beat eighths land on the triplet's third step; comping ≤ 3 stabs per bar; changes: every ii–V
resolves or is substituted (tritone/backdoor) as drawn, the blues template's 12 bars; the head's A phrases identical
but for their last bar; the waltz never drawn.

#### 13.15.10 `dubtechno`: dub techno (GEN-16)

Menu "Dub techno", `st=dubtechno`. Deep, hypnotic techno whose chords live in the echoes. Written for the engines.

| Tempo | Swing | Meter, form | Beat | Bass | Harmony | First set |
|---|---|---|---|---|---|---|
| 118–126 | 50–52 % | 4/4, Loop (U, V) | `Dub` | `DubSub` | dorian or aeolian (darkness ≥ 50), one chord or two swaying slowly, minor 7th or 9th always | Engines |

- **Beat `Dub`:** four on the floor; the closed hat only on the off-beat 8ths, muted (velocity 45, accent 65); a rim
  shot (side stick, note 37) for the backbeat, sparse: one of `DUB_RIMS` per track (step 12; 7 and 12; 3 and 10;
  6 and 14) at 72; no clap, open hat, perc or fills; the drums' reverb send 0.2.
- **Chords:** every chord a seventh or a ninth (`Style::extended`: the track's kind from `derive(seed, tag("extended"),
  0)`, the colours Seventh and Ninth). The arp plays **stabs** (as eurodance's) on factory 038 "Dub Chord" (detuned
  saws through a resonant low-pass with a short envelope): one of `DUB_STABS` per track (1–3 a bar, off the beat:
  2 and 10; 3 and 11; 6 and 14; 2, 9 and 14), gate 2 units, velocity 92. The arp plays from the first bars and
  through breakdowns (role shift −40); the lead (FM bell or pluck) only at high energy (+15).
- **Space:** at bar 0 the stabs' delay send 0.5 and reverb send 0.4, the pad's reverb 0.6 (lanes). `setup` sets the
  global delay free (`delay.sync` off) at a dotted 8th (45,000 / BPM ms, at most 360), feedback 0.65, and the reverb's
  decay to 6 s. Every other style's `setup` sets these four to their parameter defaults, so a dub track's echo never
  stays for the next track.
- **Drift:** every bar a lane moves the stabs' cutoff (350–2,500 Hz) and the delay time (the dotted 8th × 0.96–1.04)
  from one value to the next. The values come from two logistic maps (r = 3.5 + chaos/200, chaos at least 40, so
  r ≥ 3.7: chaotic), one per lane on `derive(seed, tag("dubdrift"), k)`: a new value every 8 bars, glided linearly
  in between, so the chords open and close over minutes and the echoes smear in pitch (the delay glides its time).
- **Bass `DubSub`:** one of `DUB_BASS` per track (the root held 14 steps; 1 and the "and" of 3, 6 and 5 steps; the
  "and"s of 1 and 3, 5 steps), E1–E2 (MIDI 28–40), factory 001 sub bass or 029 FM deep bass.
- **Pad:** 003 sub pad, 032 evolving pad or 030 glass pad, deep in the reverb.

#### 13.15.11 `garage`: UK garage, 2-step (GEN-16)

Menu "UK garage", `st=garage`. The skippy late-90s 2-step: a shuffled groove, organ stabs and a bouncing sub. Written
for the engines.

| Tempo | Swing | Meter, form | Beat | Bass | Harmony | First set |
|---|---|---|---|---|---|---|
| 130–136 | 58–62 % | 4/4, Club (A, B mostly); 40 % a verse–chorus song (E, G) | `Garage` | `Bounce` | minor (darkness ≥ 50), sevenths and ninths always, i–iv, i–VI–iv–v, i–VII–VI–VII … | Engines |

- **Beat `Garage`:** one of `GARAGE_BEATS` per track: the kick on 1 and around the "and" of 3 (0 and 10; 0, 7 and
  10; 0 and 11; 0, 3 and 10), **never on beat 3** (step 8: the skip); the snare on 2 and 4; ghost snares (45) at
  7/15, 14, 6/15 or 7/14. The closed hats are Euclidean (6–9 of 16) or the chaotic generators; the pattern's swing
  (58–62 %) shuffles their 16ths. The off-beat open hat early (−10). Fills every 8 bars (club) or before a chorus
  (song) on the snare. Kit ranges: drum & bass's (tight kick, cracking snare).
- **Chords:** sevenths and ninths (`extended`); the build's last bar keeps the sus4 on the fifth (§13.7). The arp
  plays **chopped stabs** on one of `GARAGE_STABS` per track (3 and 6 and 11 and 14; 2, 5, 10, 13; 3, 7, 10; 0, 3, 6,
  10, 13), gate 2 units, velocity 100, on 040 "Garage Organ" or 041 "Garage Keys" (subtractive, for the CPU: below).
  The **pad gives way to the stabs**: no pad in a bar where the arp plays.
- **Bass `Bounce`:** one of `GARAGE_BASS` per track: 4–5 notes, syncopated around the kick, never on beat 3, some an
  octave up (the bounce); gate 1.5 steps; 001 sub bass.
- **Lead:** 018 vowel pad (the vocal-like chop); in a song it sings the verses and the hook (§13.15.4).

#### 13.15.12 `lofi`: lo-fi hip-hop (GEN-16)

Menu "Lo-fi hip-hop", `st=lofi`. The study-beats loop: a lazy, swung beat, jazzy chords on dusty keys. Written for the
engines.

| Tempo | Swing | Meter, form | Beat | Bass | Harmony | First set |
|---|---|---|---|---|---|---|
| 72–90 | 58–66 % | 4/4, Loop (W, X) | `BoomBap` | `Boom` | major, dorian or aeolian by darkness; sevenths and ninths always; ii–V–I, IV–iii–ii–I, I–vi–ii–V, i–iv, a circle of fifths | Engines |

- **Beat `BoomBap`:** one of `BOOM_BAP` per track (kick 0 and 10; 0, 7 and 10; 0, 3, 10 and 11; 0, 9 and 10), the
  snare on 2 and 4, ghosts; closed hats Euclidean from the downbeat (8–10 of 16: 8ths with a 16th or two), swung by
  the pattern (58–66 %). No open hat or perc. A soft kit of its own (lower tuned snare, dark short hats).
- **Looseness** (lo-fi only, `derive(seed, tag("loose"), bar)`): every note's timing moved: the snare laid back
  8–14 units (16–28 ticks, ~12–22 ms at 80 BPM), the kick 0–2, the keys 0–6 late, everything else ±3. The swing is
  the pattern's; the looseness is in the steps' offsets.
- **Harmony:** progressions in the jazz vocabulary but inside the scale (§13.7's degrees), so the chord-tone and
  scale rules hold: ii–V–I, ii–V–I–vi, IV–iii–ii–I, I–vi–ii–V, iv–VII–III–VI, a circle of fifths through all seven
  degrees; every chord a seventh or a ninth (m7♭5 where the scale puts one). Jazz's own changes (`jazz.rs`: tritone
  substitutions, chromatic ii–Vs) are not used: they leave the scale, and lo-fi's keys loop rather than modulate.
- **Keys** (the pad part): 039 "Lo-fi Keys" (a triangle and a sine an octave up through a low-pass at 1.4 kHz with a
  little drive, a soft velocity envelope, and a slow 0.7 Hz pitch wobble of ±0.1 semitone, the tape's wow). One
  comping rhythm a bar from `LOFI_COMPS` (the chord held; on 1 and an anticipation of 3's "and"; on 1, the "a" of 2
  and the "and" of 4), the voicing of §13.7 (least movement).
- **Bass `Boom`:** the root with each kick, held to the next hit (at most 8 steps); half the bars (when no kick is
  there) the fifth as a pickup on the last 8th; 029 FM deep bass or 001 sub bass.
- **Lead:** the section's motif (§13.9) on 028 FM pluck, 010 FM bell or the keys, a little later than in house (+5).
- **Dust:** vinyl hiss from the riser's noise patch (008) on part 6, opened to 6 kHz with no envelope sweep,
  velocity 30, a note every 2 bars (none in the outro's last 8 bars, where the next track loads). No crackle (no
  cheap source for it).

**Tests** (GEN-16, `compose.rs`, `arrange.rs`, `generative/mod.rs`): each style's tempo, swing, beat (dub: kick
0x1111, hats only on the off-beats at ≤ 45, rims from `DUB_RIMS`, no snare; garage: kicks from `GARAGE_BEATS`, never
on step 8, snare on 2 and 4, ghosts; lo-fi: kicks from `BOOM_BAP`, the snare laid back 8–14, the rest within ±3),
bass (dub: 1–2 notes in MIDI 28–40, gates ≥ 38; garage: never on step 8, mostly off the beat, octave jumps; lo-fi:
only on kicks or the pickup), chords (sevenths and ninths only), stabs and keys, dub's sends, feedback and drift
(continuous lanes, the cutoff moving ≥ 400 Hz, the delay within ±4 % of the dotted 8th), lo-fi's hiss, and the form
(loop templates U–X, both club and song tracks in garage); the chord-tone test has an id of each; the 16-bar event
hash of an id of every style after acid is pinned (`the_phase_9_styles_keep_their_events`).

**CPU** (engines; the rule and the voice limits are in §13.1.2). The chords stay whole: `Composer::setup` starts these
styles from limits of their own and gives up other parts first. With the factory patches the planned work is
82,800–88,400 cycles for dub techno (4 stab voices) and 83,200–87,800 for lo-fi (4 voices for the keys), like house and
eurodance. On the board dub techno takes core 1 to 72 % and lo-fi to 92 %.

Garage is different: all its voices sound at once (10 at the peaks), and at 87,000–89,700 planned it took core 1 to
95–107 %, because the rule's costs are averages. So garage has **fixed limits below the rule** (drums 3, bass 1, lead 1,
pad 1, stabs 3, fx 1), subtractive bass and stabs only, and a pad that gives way to the stabs. In measured costs the
parts that play in any bar take at most 65,900 cycles, inside the 71,800 left for voices at 85 % of core 1
(`garage_fits_core_1_on_the_board`). Keep that in mind when changing its patches.

#### 13.15.13 The table styles (GEN-17)

Eleven styles whose drums, bass lines, chord rhythms and figures are **tables**, not code: `Style::table` points at a
`Table` (`generative/groove.rs`), the style's row is in `style_grooves.rs`, and `compose/grooves.rs` plays them. To add
such a style: a `StyleId` (at the end), a row, a table, a menu name and a pinned hash.

| Style | Tempo | Form | Beats (one per track) | What makes it |
|---|---|---|---|---|
| `reggae` | 70–90 | Loop (V, X) | one drop, rockers, steppers | the skank on 2 and 4; a melodic bass with gaps; the echo thrown open on every 4th bar and through breakdowns |
| `ska` | 110–180 | Song | first wave (kick and rim on 2 and 4), two-tone | the skank on every off-beat; a bass in quarters; brass |
| `funk` | 105–125 | Club or Song | funk, disco | the bass on the one with octave jumps; ghost snares; clavinet stabs; disco: four on the floor, open hats between |
| `berlin` | 90–130 | Process | none | two sequences, the bass of 8 or 16 steps, the arp of 10–15, that drift apart; each with its own slow filter (24 and 34 bars); one note of each changed every 8 bars |
| `blues` | 70–160 | Blues | shuffle, boogie | 12 bars; the lead calls for two bars and the arp answers for two; triplet shuffle |
| `afro` | 100–118 | Loop (U, V, X) | Afrobeat, amapiano | a bell on the clave and a guitar figure that never stops; or 16th shakers and the log drum |
| `latin` | 88–110 | Song | salsa 3–2, salsa 2–3, samba | the son clave, congas, montuno piano; the bass's 4th beat is already the next bar's chord |
| `baroque` | 72–104 | Process; 3/4 on request | none | a canon: the second voice plays what the first did two bars before, an octave up; a subject and a countersubject per track, upside down in every other section; a walking continuo |
| `triphop` | 75–95 | Loop (V–X) | two slow breaks | lo-fi's hiss and loose timing; strings; minor sevenths and ninths |
| `psytrance` | 140–148 | Club | four on the floor | the bass on the three 16ths after each kick; a figure under a 16-bar filter; phrygian and harmonic minor |
| `jungle` | 160–170 | Club | two breaks | every other bar's break cut into beats and re-ordered (`tag("chop")`); a snare rush every 4th bar; a slow, deep bass |

- **`Groove`:** drum lines (a General MIDI note, velocity, role, steps, accents) and lists of phrases for the bass
  (scale degrees above the chord's root), the pad's comping, and the arp's stabs or figures (chord tones counted
  upwards). Everything spans **two bars** of 16ths, so claves and two-bar phrases fit; bar `pos % 2` of a section plays
  the matching half. A track takes one groove and one phrase from each list (`tag("groove")`, `tag("groovebass")`, …); in
  bars 7–8 of every 8 it takes another, half the time.
- **`Trick`:** what a style does beyond its tables (the last column). **Shuffle** is in the steps' offsets: the off-beat
  8ths late by up to 80 units (a triplet), the 16ths by half that.
- **Form `Blues`:** a 4-bar turnaround, then choruses of 12 bars (two templates). One of three sets of changes per track
  (`TWELVE`: plain, quick change, minor). Each chord is the home scale **on its own root** (`BarChord::key`), so I, IV
  and V are all dominant sevenths and every note still passes the scale rule. The track ends on I.
- **Drums on the engines:** the kit plays with `drum.map` = gm, so claves, cowbells, rides and crashes have their own
  voices; congas are the perc voice tuned down about 21 semitones.
- **Space:** the delay is a musical length (an 8th or a dotted 8th; a third shorter where that is past the delay line),
  with the style's own feedback and reverb. Parts' volumes are set where the usual mix doesn't suit the patches; the
  Strings patch is turned down, because it is about 8 dB louder than the other pads.
- **New patches:** 042 "Harpsichord", 043 "Clavinet", 044 "Log Drum", all subtractive.
- **First set:** SoundFont for ska, blues, latin and baroque; the engines for the rest.
- **CPU:** fixed voice limits (§13.1.2), as garage has. In measured voice costs, the parts that play in any bar stay
  inside the 71,800 cycles left at 85 % of core 1 (`the_table_styles_fit_core_1_on_the_board`).

**Tests** (GEN-17, `compose/grooves.rs`, `groove.rs`, `generative/mod.rs`): every phrase well formed; tempo, length, every
groove drawn, no pattern full; the CPU limit; each style's signature (the last column above); an id of each in the
scale and chord-tone test and in the pinned hashes.

### 13.16 The SID sound set (ENG-14)

The generator, live MIDI and MIDI files can play on an emulated C64 sound chip, the same `sid/chip.rs` (6581 or 8580 at
the output sample rate) that plays SID tunes (§14.4).

#### 13.16.1 Overview

```
 core 0                                                                         core 1
 ┌───────────────────────────────────────────────────────────────────┐   ring   ┌──────────────────┐
 │ Composer → Sequencer (headless, as play_gen_sf2) ─┐               │ ───────▶ │ part 8's bus:    │
 │ USB MIDI in (sid live) ───────────────────────────┼─▶ SidSynth ─▶ │          │ volume, sends,   │
 │ MIDI file player (sid midi on) ───────────────────┘   Sid × 1|2   │          │ effects, master  │
 └───────────────────────────────────────────────────────────────────┘          └──────────────────┘
```

- **No 6502.** `SidSynth` turns events into register writes directly (frequency, gate, waveform, pulse width,
  filter) at their sample, and runs a **frame tick** at 50 Hz (every 960 samples) for what C64 players do per frame:
  arpeggios, pulse-width and filter sweeps, vibrato, drum programs, hard restart.
- **On core 0 into the ring,** like the SoundFont: core 1 has no SRAM left for the chip's code and little time to
  spare. The generator and files use the PSRAM ring (the generator 128 blocks ahead); live MIDI the small SRAM ring.
- **Two frames late:** generator and file events play 1,920 samples (`LOOKAHEAD`) late, so that a hard restart can gate
  a voice off before its next note, as C64 players do. Live MIDI plays at once, without hard restart.
- **Deterministic:** the same events give the same register writes and, on the host, bit-identical audio between
  runs. Host vs board audio is not compared (D-11).
- **PC first:** `synth-host gen <id> --sid [--chips 1|2] [--model 6581|8580]` and `synth-host sid-midi <file.mid>`.
- **Settings:** `sid chips 1|2` (default 2), `sid model 6581|8580` (default 6581), PAL clock (985,248 Hz). Console:
  `sid gen on|off`, `sid live`, `sid midi on|off`, `sid chips`, `sid model`. Menu (§14.4): sources *Generator (SID)*
  and *Live MIDI (SID)*; Settings *SID chips*, *SID model*.

#### 13.16.2 Voice allocation

Each SID voice is monophonic and has no volume of its own (only the chip has a master volume). Roles get fixed
voices:

| Chips | Chip A voice 1 | A 2 | A 3 | B 1 | B 2 | B 3 |
|---|---|---|---|---|---|---|
| 1 | bass | lead; arp when the lead rests; pad (`ChordArp`) when both rest | drums | — | — | — |
| 2 | bass | lead | drums: kick, snare, clap, toms | arp | pad (`ChordArp`) | hats and perc (noise); in a drumless style a lead echo (3 frames late, sustain −4) |

- **One note per voice, last note wins.** A chord on one voice (at most 6 notes) becomes an arpeggio over them, one
  note per `arp_rate` frames (1 = 50 Hz).
- **Drums on one voice:** priority kick > snare/clap > tom > open hat > closed hat > perc; a hit interrupts one of
  lower or equal priority, not higher (with 2 chips, hats and perc have their own voice).
- **Filter:** one per chip. The role with the highest priority whose patch wants it gets it (chip A: bass, lead,
  drums; chip B: pad, arp, then voice 3); the others' patches play unfiltered.
- **Stereo:** chip A at pan −0.3, chip B at +0.3 (one chip: centre). A fixed gain (`MIX_GAIN` 1.25) puts
  the level near the engines' RMS, a little under it to keep the peaks of two chips below full scale.
- **Velocity:** no per-voice volume, so velocity ≥ 110 (accents) raises the filter cutoff by 200 register steps
  (filtered voices) or the sustain nibble by one; otherwise it is ignored.
- **Locks and lanes:** `filter.cutoff` (Hz) maps to the chip's 11-bit cutoff through the model's curve (the inverse
  of `chip.rs`'s cutoff tables), `filter.resonance` to the 4-bit resonance. The kit's tune moves its
  pitches and its decay holds a drum's last row up to 4 frames longer. Other parameter ids are ignored and counted.

#### 13.16.3 SID patches

```rust
pub struct SidPatch {         // ≤ 32 bytes, a const table in flash (sid/patch.rs)
    pub wave: u8,             // control register bits 4–7: triangle, saw, pulse, noise (combinations allowed)
    pub ring: bool, pub sync: bool,
    pub ad: u8, pub sr: u8,   // the chip's attack/decay and sustain/release nibbles
    pub pw: u16, pub pw_min: u16, pub pw_max: u16, // 12-bit pulse width; sweeps bounce between min and max
    pub pw_sweep: i16,        // per frame
    pub filter: u8,           // 0 none, else the mode bits LP 1, BP 2, HP 4
    pub cutoff: u16, pub cutoff_sweep: i16, pub res: u8,
    pub vib_delay: u8, pub vib_depth: u8, pub vib_rate: u8, // frames, cents, frames per cycle
    pub arp_rate: u8,         // frames per arpeggio note (chords)
    pub table: u8,            // frame program (0 = none): rows of (waveform, pitch offset or absolute, gate)
    pub octave: i8, pub detune: i8,
    pub hard_restart: u8,     // frames of gate off and ADSR 0 before a new note (avoids the ADSR delay bug)
}
pub struct SidStyle { pub bass: &'static [u8], pub lead: &'static [u8], pub pad: &'static [u8],
                      pub arp: &'static [u8], pub kit: u8 }   // indexes into the SID patch table
```

- **24 factory SID patches** (`PATCHES`; the styles' lists and the GM table use the indexes, so append only): bass 0 PW,
  1 triangle, 2 filtered saw, 3 sync, 19 triangle drone, 20 saw; lead 4 PW with delayed vibrato, 5 saw, 6 sync, 7
  ring-mod bell, 8 pulse without vibrato, 22 ring-mod; arp 9 pulse pluck, 10 saw, 11 and 12 chord arps (pulse, saw), 13
  slow filtered chord arp, 21 noise and pulse stab, 23 pulse with sync; pad 14 filtered saw swell, 15 slow PW, 16
  slow-attack pulse with sweeps; fx 17 noise sweep riser, 18 ring-mod effect. And one **kit** of 7 frame programs.
- **Kit frame programs** (one row per frame): kick = noise for one frame, then triangle/pulse falling from C4 to
  C1 over a few frames, gate off; snare = pulse mid for one frame, then noise high with a short release; clap = three
  1-frame noise bursts; closed hat = noise at the top, 2 frames; open hat = 8 frames; tom = triangle falling one
  octave.
- **Patch choice** per role per track from `derive(seed, tag("sid"), role)` (§13.15.1); a style with no SID list
  takes the default list of its role.
- **Not params.rs ids.** SID patches never reach core 1's voices, so they are a small table of their own, not rows
  in `PARAMS` (D-9 covers engine patches). Editing them over SysEx: Not in 1.0.

#### 13.16.4 Live MIDI and MIDI files

- **`sid live`:** USB MIDI in. Channels 1–5 → voices A1, A2, B1, B2, B3 (one chip: channels 1–2 → A1, A2);
  channel 10 → the drum voice (GM drum notes → the kit: 35/36 kick, 38/40 snare, 39 clap, 41–50 toms, 42/44 closed
  hat, 46 open hat, others perc); other channels ignored. Program change → a SID patch (GM family → patch, a table
  of 16). Pitch bend ±2 semitones, CC 1 vibrato depth, CC 74 cutoff (filtered voices).
- **MIDI files** (`sid midi on`, then `play x.mid`): the file player's channels folded onto the 5 melodic voices in
  order of first note, channel 10 to the drums; a channel's chords become arpeggios; extra channels are dropped and
  counted.

#### 13.16.5 CPU and memory

Measured on core 0 (192 MHz, 128,000 cycles a block):

| Item | Load |
|---|---|
| One chip, every voice sounding (bench row) | 24,000 cycles a block (19 %) |
| Two chips, 6 voices (bench row) | 47,700 cycles a block (37 %) |
| A chiptune track, 2 chips, everything on core 0 | 57 %, no late blocks |
| The same, 1 chip | 37 % |
| `sid live` / a MIDI file with `sid midi on` | 42 % / 47 % |

The chip is kept cheap by working out pulse widths, rate periods and sync/ring flags once per block, skipping the filter
while nothing is routed to it and its state is 0, caching its `powf`, and making no waveform for silent voices. Its
sample loop runs from SRAM as a code overlay (§3.6): from flash the same track took 71 % instead of 57 %.

Memory: a `Sid` is at most 400 bytes and `SidSynth` with its two chips ~1.2 KB (tests pin both), in SRAM8–9 because the
render reads them every sample. The patch table is under 1 KB of flash. The generator's sequencer and event list are in
the PSRAM, shared with the font player, which never runs at the same time.

#### 13.16.6 The `chiptune` style

Tuned for the SID set (§13.15.6): drums on one voice (four on the floor or `Rock`, a fill of rolls on the drum
voice), `PwOctaves` bass with a slow pulse-width sweep, a lead with delayed vibrato, chords as 50 Hz arpeggios
instead of pads, arps sweeping an octave in fills, major or minor with pentatonic leads. Club and song templates
(40 % songs). In the font and engine sets it plays square and saw sounds.

#### 13.16.7 Tests (§12 style)

| Area | Test (measured property) | REQ |
|---|---|---|
| Registers | NoteOn of A4 on voice 1 → frequency register = round(440 · 2²⁴ / 985,248) and the gate bit set at the event's sample; NoteOff clears the gate; rendered pitch 440 Hz ± 1 cent | ENG-14 |
| Frame tick | Ticks every 960 samples across block boundaries; a PW sweep bounces between min and max; vibrato starts after its delay | ENG-14 |
| Arpeggio | A 3-note chord on one voice plays its notes in turn, one per `arp_rate` frames (pitch per frame measured) | ENG-14 |
| Allocation | One and two chips: each role on its voice; a drum of higher priority interrupts a lower one, not the reverse; the filter goes to the role of highest priority wanting it | ENG-14 |
| Kit | Kick: pitch falls over its rows, energy mostly below 200 Hz after frame 2; hats: > 80 % of energy above 5 kHz; each hit ends (gate off) within its rows | ENG-14 |
| Hard restart | A new note after a release starts its attack on time (the ADSR delay bug avoided) | ENG-14 |
| Lanes | A `filter.cutoff` lane 300 Hz → 5 kHz moves the chip's cutoff register monotonically; unknown params counted, not applied | ENG-14 |
| Live, files | `sid live` channel mapping and GM drum notes; a GM file's channels folded onto 5 voices, extra ones counted | ENG-14 |
| Determinism | The same id in the SID set: identical event hash to the engines set; WAV of 8 bars bit-identical over two host runs | GEN-9, ENG-14 |
| Patches | Every factory SID patch renders finite, peak ≤ 1.0, non-silent for a C3 and a C5 note; `size_of::<SidPatch>() ≤ 32` | ENG-14 |
| CPU | Bench rows "SID 1 chip" and "SID 2 chips, 6 voices" per block on core 0 (🔌) | ENG-14 |

#### 13.16.8 The chip emulation (`sid/chip.rs`)

The constants below are fitted to a cycle-exact reference (reSIDfp in libsidplayfp 3.1.2, 48 kHz), using only its
output and none of its code or tables. Test tunes (noise through the filter at 65 cutoffs and 16 resonances, the four
modes, single and combined waveforms, envelope rates, a volume-register toggle) were rendered by both players and
compared.

The chip runs at the output sample rate (not cycle-exact): per sample, in this order:

- **Oscillators:** 24-bit accumulators advanced by `freq × clocks per sample`; noise (23-bit LFSR clocked by bit 19),
  sync, ring modulation and the test bit as on the chip. **Saw, pulse and triangle alone are band-limited** with a
  4-point BLEP (the integrated cubic B-spline): every jump (the saw's wrap, both pulse edges, a sync reset, the
  triangle's fold flipping under ring modulation) is placed at its fractional position from the accumulator and the
  step, spread over two samples before and two after, so the voices play two samples late. Aliases at 2 kHz fall
  from −13 to about −40 dB (the reference: −39); the BLEP's own roll-off (−0.7 dB at 10 kHz, −5 dB at 18 kHz) is
  about the reference's, so the C64's 16 kHz output low pass is left out. Noise and combined waveforms are not
  band-limited. The 6581's **combined waveforms** are attenuated per combination (tri+saw ×0.1, tri+pulse ×0.45,
  saw+pulse and all three ×0.003: the reference's are that quiet); the 8580's are the ANDed bits.
- **Envelope:** the chip's 15-bit rate counter, advanced by the whole C64 clocks of each sample (20 or 21 on PAL,
  the fraction carried), with the data sheet's periods (9 … 31,251 clocks per step); decay and release step through
  the exponential divider (1, 2, 4, 8, 16, 30 below the levels 93, 54, 26, 14, 6). The counter counts up to the
  period: lowering the rate while it is above wraps it at 0x8000 first, the "ADSR delay bug" (up to 33 ms).
- **Filter:** a zero-delay-feedback state-variable filter. g = tan(π·fc/fs) comes from a **65-point table per model**
  (11-bit cutoff 32·i, linear between points; 520 bytes) fitted so that its −6 dB point is the reference's; the
  damping k from a 16-entry table per model (6581: 3.7·e^(−0.133·res), overdamped until ~12, then +2–6 dB; 8580:
  2.0·e^(−0.098·res), up to ~+8 dB); g scaled by (k/k₀)^0.25 (6581) or ^0.1 (8580), the reference's fall of the
  resonant frequency with resonance. Band pass ×max(√k, 1); the filter path ×0.79 on the 6581 (its high pass
  ×0.71 more), ×1.12 on the 8580. The 6581's integrator states saturate softly (x − 0.012x³, clamped to ±5).
- **Mixer and volume:** the voices (direct or through the filter) plus a **DC bias** (6581 2.5, 8580 0.57 in a
  voice's full-scale units), times the master volume and the model's level (6581 0.144, 8580 0.111: a full-scale
  single waveform then plays at the reference's level). The bias makes volume-register digis audible (a 0/15
  toggle swings 0.42 p-p on the 6581, 0.07 on the 8580, as the reference).
- **Output stage:** a DC blocker (one-pole high pass at ~1.2 Hz, the reference's droop), the caller's gain, and a
  soft limit (linear to 0.75, a parabola up to exactly 1.0 at 1.25). Players use `sid::PLAY_GAIN` (1.4): real tunes
  peak at ~0.7 at gain 1.

Against the reference (gain 1): single-waveform levels within 0.3 dB; the 6581's −6 dB point 6.5 kHz at cutoff 768
(reference 7.3) and 10.0 kHz at 1024 (11.0); release rate 9 reaches −6 dB in 130 ms (96–150) and −40 dB in 698 ms (760);
real tunes have no clipping and no DC offset.

Host tool: `synth-host sid … --model 6581|8580 --mute 1,2,3 --gain G --writes log.txt` (the last lists every SID write
as `frame cycle register value`, to compare with another player).

## 14. Display, keyboard and menu (UI-4, UI-6, UI-8, UI-9, UI-10, UI-11; D-18, D-19, D-20, D-21, D-22)

A text-only screen on the HDMI port, a USB keyboard on the USB-A ports, and a menu that chooses what plays. The same
menu runs on the GFX Pack's small LCD with buttons (§15.4, §15.5).

### 14.1 Overview

| Part | Where | What |
|---|---|---|
| Character grid, row drawing | `synth-core/src/ui/text.rs` | `TextScreen`: 80 × 30 cells, a colour pair per row; `draw_row` makes one pixel row in RGB332 |
| Fonts | `synth-core/src/ui/font.rs`, `font5x7.rs` | 96 glyphs 0x20–0x7F: 8 × 8, bit 7 = left pixel (768 bytes, public domain) for the DVI; 5 × 7 for the LCD |
| Keys | `synth-core/src/ui/keys.rs` | `Key`, HID usage → `Key`, presses and auto-repeat from successive boot reports, the keyboard watchdogs |
| Menu | `synth-core/src/ui/menu.rs`, `menu/small.rs` | the state machine: keys, listings and a `Status` in; drawing (80 × 30 and 21 × 8) and `Action`s out |
| Grid editor, Pads | `synth-core/src/ui/drumgrid.rs`, `drumgrid/small.rs` | the drum machine's screens (§16.9, §16.13) |
| Gestures, announcements | `synth-core/src/ui/gesture.rs`, `announce.rs`, `morse.rs` | buttons → keys (§15.5), what the Morse lamp says (§15.6) |
| exFAT | `synth-core/src/fs/exfat.rs` | read-only exFAT (UI-9) |
| Archives | `synth-core/src/fs/archive.rs` | files inside .zip / .tar.gz / .gz: list, extract one into a buffer (UI-10, §14.10) |
| SD bus | `synth-core/src/fs/sdio.rs` | the native 4-bit SD bus without the hardware: CRCs, tokens, registers, start-up, block reads and writes (UI-11, §14.11) |
| Scan-out | `firmware/src/drivers/dvi.rs` | DVI through the HSTX, the frame's DMA table, the drawing interrupt (core 0), blanking |
| LCD | `firmware/src/drivers/st7567.rs` | the GFX Pack's 128 × 64 display (§15.4) |
| Keyboard | `firmware/src/drivers/usb_keyboard.rs`, `firmware/vendor/rp-pio-usb-host/` | USB host over PIO (D-19) |
| Glue | `firmware/src/app/ui_screen.rs` (`ui_screen_task`) | feeds keys to the menu, runs its actions, draws the status, sheds load |

Everything in `synth-core` follows its rules (no heap, no panics, `f32` only, AGENTS.md); the menu has no floats.

### 14.2 Text screen (`ui/text.rs`)

```rust
pub const COLS: usize = 80;
pub const ROWS: usize = 30;
pub struct RowColour { pub fg: u8, pub bg: u8 }                  // RGB332 each
pub struct TextScreen { pub cells: [[u8; COLS]; ROWS], pub colours: [RowColour; ROWS] }
impl TextScreen {
    pub const fn new() -> Self;                                    // all spaces, `NORMAL` colours
    pub fn clear(&mut self);
    pub fn row_is_blank(&self, row: usize) -> bool;                 // all spaces, nothing inverse
    pub fn put(&mut self, row: usize, col: usize, text: &[u8]) -> usize; // cut at the right edge; returns bytes put
    pub fn put_right(&mut self, row: usize, text: &[u8]);         // ending at the last column
    pub fn set_colour(&mut self, row: usize, c: RowColour);
    pub fn invert(&mut self, row: usize, cols: core::ops::Range<usize>);
}
/// One pixel row `y` (0..240) of the 640-pixel line, 4 RGB332 pixels per word, byte 0 = leftmost pixel.
pub fn draw_row(screen: &TextScreen, font: &[u8; 768], y: usize, out: &mut [u32; ROW_WORDS]);   // ROW_WORDS = 160
```

- Cells hold ASCII 0x20–0x7E; bit 7 (`INVERSE`) set = the cell drawn inverse (fg and bg swapped). Anything else
  outside 0x20–0x7F is drawn as `?`. Text from file names is cleaned when put (`put` maps non-ASCII bytes to `?`).
- Each text row is 16 pixel rows of the 480-line output: `draw_row` is called for `y` in 0..240 (the scan-out shows
  each on two lines, D-18), text row `y / 8`, glyph row `y % 8`. So a cell is 8 × 16 output pixels. Rows past the
  screen are black.
- `draw_row` per cell: glyph byte → two words through a 16-entry table of 4-pixel words for the row's colours, one
  table for normal cells and one for inverse cells, both built once per row.
- Colours (RGB332, fg/bg): `NORMAL` light grey on dark blue (B6/02), `TITLE` yellow on dark blue (FC/02), `BAR` (the
  selected line) white on mid blue (FF/0B), `STATUS` black on grey (00/92), `WARN` white on red (FF/E0). The menu
  adds dark grey on dark blue (49/02) for entries that can't be chosen.

### 14.3 Keys (`ui/keys.rs`)

```rust
pub enum Key {
    Up, Down, Left, Right, PageUp, PageDown, Home, End, Enter, Escape, Backspace, Tab,
    F(u8),                                                    // F1–F11
    F12, Char(u8),
}
impl Key { pub fn function(self) -> Option<u8>; }             // F1–F12 as 1..=12
pub struct Mods { pub shift: bool, pub ctrl: bool }
pub fn from_usage(usage: u8, mods: Mods) -> Option<Key>;     // US layout, shifted symbols included
pub struct Repeat { /* last report, held key, time it went down */ }
impl Repeat {
    pub const fn new() -> Self;
    /// A new boot report (or the same one again) at `now_ms`: the keys newly pressed, and auto-repeat of the last
    /// held key. At most 6 presses out per call.
    pub fn update(&mut self, modifiers: u8, usages: &[u8], now_ms: u32, out: &mut heapless::Vec<(Key, Mods), 6>);
}
```

- The layout is US. Delete acts as Backspace and the keypad's Enter as Enter.
- **Auto-repeat** starts after 500 ms and then comes every 33 ms, for the arrows, PageUp, PageDown and Backspace only.
  Home, End, Enter, Space and letters don't repeat. A call gives at most one repeat, so a late call causes no burst.
- The firmware calls `update` with each report and every 10 ms with the last report (for repeat). Phantom/rollover
  reports (usage 0x01) give no new presses.

**Keyboard watchdogs.** The same file holds the rules that restart a USB port whose keyboard stopped answering
(tested on the PC, run by `usb_keyboard.rs`):

- `Silence`: no reply for 500 ms and at least 10 polls unanswered → reset the port. Just after a flash write only
  the 10 polls count: an erase stops the bus's keep-alive for more than 3 ms, and the hub suspends the port.
- `Stuck`: no good transaction in 2 s of watched time (checked every 100 ms; one check counts at most 200 ms, so a
  stall of the task itself doesn't trip it) → reset the port.
- `Revive` backs off: the wait doubles with every reset that didn't help, up to 64 s. A port that was given up is
  tried again after 1 s, then doubling up to 64 s.

### 14.4 The menu (`ui/menu.rs`)

**Keys.** The menu is closed (status lines only, §14.5) or open.

| Key | Closed | Open |
|---|---|---|
| F12, Enter | open the menu | F12 closes; Enter picks / starts |
| Escape | — | back one screen; closes from the main screen. In a list: up a folder first (below) |
| Up / Down, PageUp / PageDown, Home / End | — | move the bar (Up and Down wrap on the main and settings screens, not in lists) |
| Left / Right | — | change the value on the bar (Shift: by 1 instead of 5); in an archive's list, Left: back to its folder |
| Letter or digit | `n` new track, `s` next section | in a file list: jump to the next name starting with it; on the drum machine's Kit row: jump to the next kit starting with it |
| Backspace | — | in a file list: up a folder, the bar on the folder left; out of an archive |
| Space | stop / start the last source again | same |

Escape in a file list (*Network*, play, SoundFont) goes up a folder, the bar on the folder left. It leaves the list
only at the list's top: `/`, and for card lists also the start folder. With no card it leaves at once. The buttons'
back key is Escape and buttons have no Backspace (§15.5), so they can walk the folders too. Backspace also goes above
the start folder, up to the card's root.

Any key while the display is blanked first wakes it (§14.6). That key does nothing else.

**Main screen** (row 0 title, items from row 2, the help line on row 26, the status lines of §14.5 on rows 27–29;
labels in column 3, values in column 22, hints at the right edge):

```
 pico2plus-synth                                    Generator (engines) - House

 > Source             Generator (synth engines)
   Style              House
   Energy             60
   Chaos (temperature)30
   Darkness           50
   Density            50
   Tempo              120-126 BPM
   Drums              own                                             Enter: kit
   New track                                                                   N
   Next section                                                                S
   Play a file...     /synth
   SoundFont...       TimGM6mb.sf2
   Stop                                                                    Space
   Settings...
   Eject the card
```

- **Source**: Left/Right go through the 9 sources (`Source::ALL`, in this order): *Generator (synth engines)*,
  *Generator (SoundFont)*, *Generator (SID)* (§13.16), *Live MIDI (synth engines)*, *Live MIDI (SoundFont)*,
  *Live MIDI (SID)*, *Network (servers, radio)*, *File*, *Drum machine* (§16.8). Enter starts the source shown
  (`Action::Start(source)`); the title shows what plays. *File* opens the file list, *Network* the *Network* list
  (§15.8), and *Drum machine* shows its own rows (§16.8). The SoundFont sources need a loaded font: without one, Enter
  opens the SoundFont list instead.
- **Style** (`StyleId::ALL`), **Energy**, **Chaos**, **Darkness**, **Density** (0–100; defaults 60, 30, 50, 50) and
  **Tempo** (the mood's `tempo_min`–`tempo_max`, at first the style's own range: Left/Right shift both by 2 BPM, with
  Shift by 1, within 60–200) edit the **home mood** (`generative::Mood`) and style. They are sent at once
  (`Action::SetMood`, `Action::SetStyle`), and the generator uses them from the **next track**, as with the buttons
  (§13.11.2). Chaos is how wild the generator gets, hence "temperature". These rows are shown only for the generator
  sources.
- **Drums** (only *Generator (synth engines)*): `own`, or the kit's name when the generator's drums play on the drum
  machine's kit (§16.12). Left/Right or Enter switch at once; the row's right says what Enter does. With no kit
  loaded it says `kit (none: dm kit)`.
- **Kit**, **Bank**, **Pattern**, **Chain**, **Tempo**, **Swing**, **Edit...**, **Pads...**: only for *Drum machine*
  (§16.8).
- **New track** / **Next section**: `Action::NewTrack`, `Action::NextSection` (§13.11.2). Shown for every source but
  the drum machine.
- **Play a file...**: the file list of the last folder (at first the start folder, below), filtered to playable files.
- **SoundFont...**: the file list filtered to `.sf2`/`.sf3`, with an entry *Off (synth engines)* first (below,
  "The SoundFont list").
- **Stop**: `Action::Stop`. **Settings...**: the settings screen.
- **Eject the card** / **Take the card back**: stops card work (an MP3 stream ends, loads fail) and lets go of the
  card so that it can be pulled, or takes it again; a card inserted is also taken (`Action::Eject`). Lists then say
  `(card ejected: safe to remove)`.

**Help line** (row 26): `Up/Down move  Left/Right change (Shift: by 1)  Enter pick  Esc back`. On the drum machine's
**Kit** and **Bank** rows Left/Right only *shows* a choice and Enter applies it, so there it says `Left/Right choose a
kit, Enter/select loads it  Up/Down move  Esc back` (`a bank` on Bank). "select" is the button that sends Enter
(§15.5). A kit or bank shown but not loaded is marked on its row: `*Linn LinnDrum (Enter loads)`. The `*` and the
words go once it is loaded; while it loads, the row's right says `loading...`. The fonts are ASCII only, hence
`Left/Right` and `*` and not arrows.

**The 21 × 8 layout** (`ui/menu/small.rs`, for the LCD) has the same screens and keys:

```
Gen eng House    1/15
>Source   Generator ~
 Style    House
 Energy   60
 Chaos    30
 Darkness 50
>Gen eng House 124
 c0 54% c1 71% L0
```

Row 0 is the title (a short source name and the style, the end of a folder's path, or `Settings`) with a counter at
the right: line / lines, with `<` before or `>` after it when a list has more pages. Rows 1–5 show the page of five
lines with the bar on it (bar mark in column 0, labels from column 1, values from column 10; text that doesn't fit
ends in `~`). Row 6 says what plays, row 7 the loads. While the bar is on a Kit or Bank that isn't loaded, row 7 says
`*:Blong next, C loads` (§15.5); a menu error wins over it. When the menu is closed, rows 0–5 show `pico2plus-synth`,
the source, style and tempo, the track, the bar and section, and the font.

**File list.** Folders first (shown with `/`), then files whose extension the list takes. Each group is sorted by name
ignoring ASCII case, then by the bytes (a strict order). A page holds `MAX_ENTRIES` = 128 entries ("Pages", below);
names are cut at `NAME_MAX` = 48 bytes and paths go up to `PATH_MAX` = 192 bytes. Extensions: play list `.mid .midi
.smf .mod .s3m .xm .it .sid .mp3 .m4a .m4b .mp4 .aac .ogg .wav .aif .aiff .aifc .flac`; SoundFont
list `.sf2 .sf3`. Enter on a folder lists it (`Action::List(path)`); on a file it sends `Action::Play(path)` (the
firmware picks the player by extension, as the console's `play` does) or `Action::LoadFont(path)`, and the menu
closes. A failure the firmware reports (`Menu::error(msg)`) is shown on the status line in `WARN` colours and the menu
stays open. The list shows 22 entries on rows 3–24, the folder on row 1:

```
 pico2plus-synth                                                    Play a file
 Folder /synth

 > midi/
   mods/
   tunes.zip/
   a.mid
```

Other texts: `Reading the card...`, `(no files here)`, `(no card)`, `(card ejected: safe to remove)`. A card that
comes or goes while its list is open changes the list at once. The firmware can't list the card while an MP3 plays
from it or a network stream plays (the task that would list it plays the stream): it answers with an error at once.

**The SoundFont list.** *Off (synth engines)* is first on every page. When the firmware has a built-in font (§16.14,
`Menu::set_builtin_font`, a `--sounds` image), the list's top (its start folder, or any folder without a card) shows
**Built-in font (TimGM6mb)** above *Off*; sub-folders don't. Enter on it sends `Action::LoadBuiltinFont(then)` (as
`sf builtin`), where `then` is the SoundFont source that opened the list: it is started once the font is in. The main
screen's row shows the loaded card font's name; `(built in)` when the built-in font is loaded, or when there is no
card and there is a built-in font; else `(none)`.

**Without a card** a card list asks for no listing. It shows `(no card)` at once, and the font list has only the
built-in font (if any) and *Off*. With no card, a built-in font and no font loaded, choosing *Generator (SoundFont)* or
*Live MIDI (SoundFont)* skips the list: the action is `LoadBuiltinFont(Some(source))`, the menu closes and the bottom
line says `Loading the built-in font...` (LCD: `Loading font...`) until the font is in or 10 s have passed. The
firmware then starts the source (`ui_screen::after_builtin_font`).

**Pages.** A card folder or archive with more than 128 entries is shown a page at a time. Paging lives in the menu's
entry filter, so every listing that feeds `add` is paged and the firmware only has to list the folder again.

- The menu keeps the bound of the page it wants: `bound` alone is the first 128 names after the last one of the page
  before; `bound` + `from_end` the last 128 before the first one of the page after; `from_end` alone the last page.
  `begin_listing` of the folder already shown keeps the bound; another folder, or the same one opened from the main
  screen, starts at its first page. The order is strict, so names that differ only in case are never skipped or
  repeated across pages.
- Keys in a card list: Down or PageDown on the last line lists the next page, the bar on its first entry. Up or PageUp
  on the first line lists the page before, the bar on its last line. Home and End go to the folder's first and last
  page (inside the page when it already is that page). Letters jump within the page.
- Each turn reads the whole folder again: for a `.zip` its central directory (~12 ms on the SD bus, ~40 ms over SPI),
  for a `.tar.gz` the whole stream (913 KB: 1.15 s, 2.4–2.9 s over SPI), on core 0's thread mode with the audio
  unaffected.
- Hints: 80 × 30, `(more above: Up)` on row 2 when the list is at its top and `(more below: Down)` on row 25 at its
  end; 21 × 8, the counter `<n/m` / `n/m>`.
- The *Network* list is paged with the same keys, hints and counter, but by the server's index and not by name
  (§15.8 "Pages"). Its entries are shown in the order they come. A turn is `Action::NetPage { path, start, count,
  from_end }` (`NetList` is the first page), and the firmware says what it listed with `Menu::net_page(NetPage)`:
  `first`, `total`, `more`, `hidden` (`(more not shown)`, for a server that can't page).
- A card file plays alone: there is no folder play, next track or shuffle for card files. Space plays the last file
  again by its whole path. The *Network* list's next track follows the server's order, not the menu's page.
- Names that agree in their first 48 bytes, and an archive's exact duplicate names, are equal in the order. If a page
  end splits such a pair, one of them isn't shown; neither can be opened by its cut name anyway.

**Start folder.** Both card lists start in `START` = `/synth` when the card has that folder (any case), else in `/`
(`Menu::set_start`; a change of start forgets the lists' last folders). The firmware looks for it when the SD task
starts, when the card comes back from USB, and when listing it fails (then it lists `/` instead). The console's bare
`ls` lists it too. Console paths stay relative to the card's root (`ls mods` is `/mods`, not `/synth/mods`; a `/` at
the start changes nothing). Suggested layout, nothing required: `/synth/mods`, `/synth/soundfonts/` (where start-up
and a bare `sf` look for a font, §15.7), `/synth/midi`, `/synth/sid`, `/synth/kits` and `/synth/patterns` (§16).

**Archives in the list** (UI-10, §14.10): in a play list, `.zip .tgz .gz` files are kept and sorted with the folders
(shown with `/`). Enter lists the archive (`Action::List("/f/x.zip:")`, the folder ending in `:`), which shows only its
playable files (`archive::is_playable`, with their folders in the name: `mods/a.xm`). Enter on one is
`Action::Play("/f/x.zip:mods/a.xm")`. Backspace, Left and Escape go back to the archive's folder, the bar on the
archive. A path that can't take the `:` within `PATH_MAX` gives `path too long`; names over `NAME_MAX` can't be opened
(`name too long`).

**Settings screen.** Left/Right change a value and Enter takes the next one (not on *SoundFont voices*). Each change is
`Action::Setting(Setting)`.

| Row | Values (default first) |
|---|---|
| Display | `auto (blank when busy)`, `on (underruns possible)`, `status (menu on a key)`, `off (blank until a key)` (§14.6) |
| Pause for menu | `when needed`, `always`, `off` (D-20, §14.6) |
| SoundFont voices | 12; 1–32 (`FONT_VOICES_MAX`; the firmware limits it to the synth's 24, `sf2::synth::MAX_VOICES`), Left/Right by 5, with Shift by 1 (`sf voices`) |
| Speaker | `auto`, `on`, `off` (`spk`) |
| SID chips | 2, 1 (`sid chips`) |
| SID model | 6581, 8580 (`sid model`) |
| Morse (red LED) | `changes`, `all`, `off`, `errors` (§15.6); the words in brackets name the board's lamp: `red LED`, `backlight`, `LED` or `no light` |

**API.**

```rust
pub const MAX_ENTRIES: usize = 128;                    // a page
pub const NAME_MAX: usize = 48;
pub const PATH_MAX: usize = 192;
pub type Path = heapless::String<PATH_MAX>;
pub enum Source { GenEngines, GenFont, LiveEngines, LiveFont, GenSid, LiveSid, File, Drums, Network }
pub enum ListKind { Play, Font, Net }                  // Net: the Network list (§15.8)
pub enum Setting {
    Display(DisplayMode), PauseForMenu(PauseMode), FontVoices(u8), Speaker(SpeakerMode),
    SidChips(u8), Sid8580(bool), Morse(MorseLevel),
}
pub enum DrumAction {                                  // §16.8
    KitStep(i8), KitJump(u8), LoadKit, BankStep(i8), LoadBank, Pattern(u8), Chain(u8), Tempo(u16), Swing(u8),
    Edit, Pads, GenKit,
}
pub enum Action {
    Start(Source), SetStyle(StyleId), SetMood(Mood), NewTrack, NextSection, Stop,
    List(Path), Play(Path), LoadFont(Path), LoadBuiltinFont(Option<Source>), FontOff,
    NetList(Path), NetPage { path: Path, start: u32, count: u32, from_end: bool }, NetPlay(Path),
    Setting(Setting), Drum(DrumAction), Eject, Opened, Closed,
}
pub enum CardState { In, Out, Ejected }
pub struct Status {                                    // a snapshot the firmware fills ~10 times a second
    pub playing: Option<Source>, pub file: heapless::String<NAME_MAX>, pub font: heapless::String<NAME_MAX>,
    pub style: StyleId, pub mood: Mood, pub track: u32, pub bar: u16, pub bars: u16, pub section: Option<SectionKind>,
    pub bpm: u16, pub core0_pct: u8, pub core1_pct: u8, pub late_blocks: u32, pub paused: bool,
    pub version: &'static str, pub drum: DrumInfo,
}
impl Menu {
    pub const fn new() -> Self;                        // closed; settings at their defaults
    pub fn is_open(&self) -> bool;
    pub fn key(&mut self, key: Key, mods: Mods) -> Option<Action>;
    pub fn tick(&mut self, status: &Status, now_ms: u32);           // time (errors, notes) and the latest status
    pub fn steps_here(&self) -> bool;                  // Left/Right change something on this row (§15.5)
    pub fn set_start(&mut self, path: &str);
    pub fn set_card(&mut self, state: CardState) -> Option<Action>; // maybe the listing to ask for
    pub fn set_setting(&mut self, s: Setting);         // a value set elsewhere (console, /synth.json)
    pub fn set_builtin_font(&mut self, name: &'static str);
    pub fn set_morse_lamp(&mut self, lamp: Lamp);
    pub fn begin_listing(&mut self, path: &str, kind: ListKind);    // the folder shown: the page asked for
    pub fn add(&mut self, name: &str, is_dir: bool);   // filtered, sorted in place; keeps the page's 128
    pub fn add_greyed(&mut self, name: &str);          // a Network entry that can't be played (§15.8)
    pub fn net_page(&mut self, page: NetPage);
    pub fn end_listing(&mut self);
    pub fn error(&mut self, msg: &str);
    pub fn morse_item(&self) -> Option<&str>;          // the row or name the bar is on, for Morse `all` (§15.6)
    pub fn draw(&self, status: &Status, screen: &mut TextScreen);        // the whole 80 × 30 screen, every call
    pub fn draw_small(&self, status: &Status, screen: &mut TextScreen);  // the 21 × 8 layout, at the top left
}
```

`Menu` is about 8 KB, mostly the file list. On the board it lives in PSRAM (`.psram_bss`, D-20); the `TextScreen`
that the drawing interrupt reads is in SRAM. `SectionKind` is the arrangement's section (§13.8). The firmware takes
the home style and mood from the generator only while the menu is closed, and the menu trusts its own stop or start for
2 s (`PLAYING_HOLD_MS`) until the status catches up.

### 14.5 Status lines

Rows 27–29, drawn by `Menu::draw` whether the menu is open or not. When it is closed every other row is blank, so the
scan-out skips it.

```
 > Generator (engines)  House  track 7f3a1c2e  bar 17/96  build  124 BPM
 core 0 54%  core 1 71%  late 0  font TimGM6mb.sf2
 v1.0.0 YYYY-MM-DD   F12 menu   N new track   S next section   Space stop/start
```

- **Row 27**, what plays. A file or stream: ` > File  name`, ` > Network  name`, with `paused` when paused. The drum
  machine: ` > Drum machine  kit  pattern (n/m)  chain X  124 BPM  swing 54%`. Live MIDI on a font or the SID: the
  source's name. Nothing, or the synth engines playing live MIDI (they always do when nothing else plays):
  ` Stopped`.
- **Row 28**, the load of both cores, the late blocks and the font.
- **Row 29**, at the left the firmware's version and build time (`Status::version`: `CARGO_PKG_VERSION` and the UTC
  minute in which `firmware/build.rs` ran), cut at a space to leave room for the key hints. With the menu open the
  hints are `F12 close   Space stop/start`.
- An error from `Menu::error` takes row 29 for 5 s, in `WARN` colours. After a crash (`crash.rs`: panic, HardFault,
  watchdog, §14.7) row 29 shows the crash record as an error for a minute after start-up.

The console prints the version at start-up and on `version`.

### 14.6 Load shedding and pausing (D-18, D-20)

Run by `ui_screen_task` every 100 ms, from the stats core 0 already keeps (its worst block, late blocks):

1. *Display* `auto`: if core 0's worst block in the last 0.5 s is over 90 %, or a block was late, **blank**: all
   active table entries point at the blank row and the drawing interrupt is masked (the DVI signal keeps running). It
   is shown again when the worst block has stayed under 75 %, with none late, for 2 s. `status` behaves as `auto`.
   `on` never blanks. `off` is blank until a key.
2. A key press while blanked shows the display and does nothing else (the drum machine's F1–F12 and Pads keys also
   sound). It then stays on for 10 s after the last key with the menu closed, and for as long as the menu or the grid
   editor is open.
3. If the menu opens and *Pause for menu* is `always`, or `when needed` and the key had to wake a display blanked by
   load, the file player is **paused**: core 0 stops feeding the PCM ring (it runs dry to silence) and stops the
   player's clock. Closing the menu resumes it. The generator and live MIDI are never paused.
4. The console prints each change (`display: blanked (core 0 97 %)`, `display: on`), so it can be seen in
   `dev/serial.sh` logs. `display on|off|auto|status` sets the mode.

For a file player whose ring is kept at least 64 blocks ahead (the SoundFont, MOD, MP3 … players keep up to 512),
core 0's "worst block" here and in the status line's `core 0` figure is its **mean** block over the 100 ms, because the
ring absorbs a slow block. A SoundFont's first notes take one block up to ~700–1,400 % (finding each channel's preset
in the font) on ~45 % on average, and the ring never runs low. The voice share and the short-ring players (`sf live`,
the drum machine) count their slowest block.

### 14.7 Firmware

- **Clocks** (`clock.rs`): PLL_USB 126 MHz → `clk_hstx`; `clk_usb` and `clk_adc` from PLL_SYS / 4 = 48 MHz (D-18).
  Everything else as D-13. The display needs a system clock that is a multiple of 48 MHz; without one it isn't
  started.
- **`drivers/dvi.rs`:** 640 × 480 at 60 Hz through the HSTX in RGB332 (4 pixels per word, 160 words a line). The CPU is
  never in the signal's timing: the HSTX reads every word that isn't data as a command, so one late word would put it
  out of step for good. Two DMA channels do it all. The data channel (2) sends one line's block of 169 words (9 command
  words and 160 of pixels) and chains to the control channel (3), which copies the next line's address from a table
  into the data channel's trigger. The table is a 2 KB ring of 512 one-word entries (480 active lines and 32 for the
  blanking), so the frame restarts itself. There are 4 row buffers and one shared blank row, each with its command
  words at its head. The control channel's interrupt (DMA_IRQ_1, on core 0) draws up to 3 rows ahead of the one being
  sent with `synth_core::ui::text::draw_row`, and points a blank row's entries at the blank buffer instead of drawing
  it. A late interrupt shows stale pixels for a frame; the signal can't go out of step. `blank(true)` points every
  line at the blank row and masks the interrupt. The interrupt and its callees are in SRAM. Counters for `stats`:
  frames, late rows, worst cycles per row.
- **`drivers/usb_keyboard.rs`** and **`vendor/rp-pio-usb-host/`** (D-19): the USB host on PIO, with a press queue
  (`Repeat`, §14.3) for the menu and the watchdogs of §14.3. Tasks on core 0: `usb_idle` and `usb_keyboard::run`.
- **`app/sd.rs`** and **`drivers/sd.rs`**: the card (4-bit bus or SPI, §14.11), mounted as FAT, or as exFAT (read-only)
  when there is no FAT volume; listings and reads go through whichever is mounted. The USB keep-alive runs during SPI
  transfers. The card can be lent to a PC as a USB drive.
- **`ui_screen_task`** (core 0, every 100 ms and on each key): keys → `Menu::key` → actions mapped to the console's
  paths (`GEN_CMD`, `SD_CMD`, `PLAY_CMD`, `SF_*`); `Action::List` → the SD task lists the folder into the menu; fills
  `Status`; §14.6. `Menu::draw` (or `draw_small`) draws into a draft in PSRAM and only the rows that changed are
  copied to the `TextScreen`. The menu is never drawn from an interrupt.

**The PSRAM.**

- **`.psram_bss`** (`memory.x`): a NOLOAD section in the top 64 KB of the PSRAM (`psram::BSS_AT`), zeroed by
  `psram::init` before anything uses it. Only core-0 statics that no interrupt touches during a flash write (R-3).
- **The map** (`app/layout.rs`, offsets in the 8 MB), top down:

| Region | Size | Constant |
|---|---|---|
| `.psram_bss` | 64 KB | `psram::BSS_AT` |
| the MP3 decoder and frame buffer | 64 KB | `MP3_DEC_AT` |
| the players' PCM ring | 512 blocks | `BIG_AT` |
| the MP3 stream window; its top 16 KB are the drum machine's live pads (`DM_LIVE_AT`) | 64 KB | `STREAM_AT` |
| listing text | 16 KB | `TEXT_AT` |
| a player's state | 16 KB | `PLAYER_AT` |
| the mass-storage blocks | 4 KB | `MSC_BUF_AT` |
| the font generator's sequencer | 32 KB | `SF_SEQ_AT` |
| network audio | 68 KB | `NET_AT` = `LOAD_MAX` 0x78_E000 |
| the drum machine's bank text and grid editor (the loading area's top) | 64 KB | `BANK_AT` 0x77_E000 |
| on a Pico, the Wi-Fi driver's buffers (`cyw43_net::Buffers`) | 64 KB | `WIFI_BUF_AT` 0x76_E000 |
| the loading area: fonts, MIDI files, modules, kit images | from 0 | — |

  Kit images end at `kit_top()`: `WIFI_BUF_AT` on a Pico, `BANK_AT` on the Fruit Jam (its layout has no Wi-Fi room).
  The built-in font, an SF2 copied whole, ends below `LOAD_MAX − SF_MIDI_ROOM` = 0x74_F000 (at most
  `sounds::FONT_MAX`, 7 MiB; TimGM6mb is 5,969,788 bytes). Only with a card: a big font's MIDI file in the top 256 KB
  (`big_midi_at`), the Ogg window and heap (1 MB at `OGG_AT` 0x68_0000; the same place for §14.12's window and space, and an IT module's state), a SID's C64 at 4 MB. Compile-time asserts in
  `layout.rs` keep the Wi-Fi room apart from every region that a board with that driver uses.

**Crashes** (`crash.rs`):

- Core 0's MSPLIM is 256 bytes above the statics; core 1's is at the bottom of its stack (set by embassy). A HardFault
  entry moves to a 512-byte stack of its own. It and the panic handler write a record into `.uninit` RAM, which a
  watchdog reset keeps (cause, core, uptime, PC/LR/CFSR or file:line and message, the firmware's version), and reset
  through the watchdog.
- The watchdog (3 s) is fed by TIMER0_IRQ_2 (P2, every 50 ms, in SRAM) only while core 1's block count moved within
  1 s, core 0's thread mode called `crash::alive` (the console's 1 s tick, each SD transaction) within 8 s, and the
  USB guard hasn't tripped.
- The USB guard (`synth_core::usb_guard`, sampled by the same tick) trips when a host is there (a bus reset or a SETUP
  packet seen) but USB doesn't come up: not addressed 8 s after a bus reset before the first configuration, a bus reset
  or SETUP left unhandled for 10 s, or 4 or more bus resets without an address and the address 0 for 8 s. Its record
  reads `watchdog (USB: …; sie_status …)`.
- Three crashes within 15 s of start-up each → the USB bootloader (counted in watchdog SCRATCH0), so that a board
  whose firmware can't start can be flashed again.
- Console: `crash`, `crash clear`, `crash test panic|stack|hang|irq|core1|core1 panic|early|early hang|usb`. `test usb`
  leaves the USB task idle at every start-up until those three crashes, so a host's bus reset trips the guard; use it
  only with a host attached. Also `key NAME...` (menu key presses as from the USB keyboard) and `version`.

### 14.8 Memory and CPU (D-18–D-20)

| SRAM | Bytes |
|---|---|
| DMA table (512 one-word entries) and the blanking lines' blocks | 2,048 + 2,028 |
| Row buffers 4 × 676 + blank row 676 | 3,380 |
| `TextScreen` | 2,460 |
| Font | 768 |
| Drawing interrupt and `draw_row` (code in SRAM) | ~1,000 |
| USB host: PIO program state, buffers, task futures | ~4,000–6,000 |
| **Total** | **~16,000–18,000** |

The SRAM after the statics is core 0's stack; `memory.x` refuses a link that leaves it under 10 KB. That is why
core-0-only statics such as `Menu` are in `.psram_bss`.

| Core 0 | Cost (approximate) |
|---|---|
| Drawing interrupt | ~1,100 cycles a non-blank row: ~0.5 % (status only), ~2–3 % (menu), ≤ 7 % (full screen); ~0 blanked |
| Keyboard | interrupts off ~100–200 µs per poll (every ~10 ms) |
| `ui_screen_task` | a redraw is ~20,000 cycles, 10 times a second: ~0.1 % |

Core 1: nothing.

### 14.9 Tests (§12 style)

- `ui::text`: `put` cuts at the edge and cleans bytes; `draw_row` against a hand-made glyph (pixel order, colours,
  inverse, both glyph rows of a cell); `row_is_blank`.
- `ui::keys`: usages → keys with Shift; new presses only once; repeat after 500 ms then every 33 ms; releasing
  stops it; 6 keys at once; the watchdogs' times.
- `ui::menu`: opening and closing; bar movement and wrapping; Source changes and `Start`; mood values clamp 0–100
  and send `SetMood` with the right field; tempo stays in 60–200; generator rows hidden for files; file lists
  filtered by extension, folders first, sorted ignoring case; pages both ways over more than 128 entries; letter jump;
  Backspace stops at the root; `Play`/`LoadFont` paths joined right (`/`, `/a/`, `/a/b`); SoundFont source without a
  font opens the font list; `error` shown and cleared; settings cycle; draw puts the status rows on 27–29 and
  leaves other rows blank when closed; the 21 × 8 layout.
- `fs::exfat`: the reader against test volumes.
- Requirement tags: `// REQ: UI-8` (menu, keys, text), `// REQ: UI-9` (exFAT).
- Board (person): §14.6 shedding seen in the console during a SID tune and a big SoundFont; 0 late blocks with the
  menu open during the generator; keyboard typing during the heaviest player; the picture on a monitor.

### 14.10 Archives (`fs/archive.rs`, UI-10, D-21)

Lists the files in a `.zip`, `.tar.gz`/`.tgz` or plain `.gz` and extracts one into the caller's buffer (on the board:
the PSRAM buffer that modules, SIDs and MIDI files are loaded into anyway).

- **Reading:** `trait ReadAt { fn size(&self) -> u64; fn read_at(&mut self, offset, buf) -> Result<usize, ReadError> }`
  (short reads are fine); `SliceReader` for bytes in memory, the firmware wraps its SD file. Nothing needs the whole
  archive in memory.
- **Working memory:** `Workspace` (48,136 bytes on the PC: miniz_oxide's `DecompressorOxide` 10.5 KB, the 32 KB
  window, a 4 KB input buffer, a 256-byte name and a 512-byte tar block), supplied by the caller. Its `new()` isn't
  `const`; it is valid all-zero, so the firmware zeroes one in place rather than building it on core 0's stack. The
  functions themselves use a few hundred bytes of stack.
- **API:** `Archive::open(rd, ws, file_name)` recognises the format (zip by its End of Central Directory, searched in
  the last 64 KB + 22 bytes; gzip by its magic, and tar.gz if the first 512 inflated bytes are a valid tar header)
  and returns a small `Copy` value. `list(rd, ws, |entry| -> bool)` reports each file (`name` bytes, `name_truncated`,
  `location`: offset, sizes, CRC, method, encrypted) and stops when the callback returns false; `find(name)`,
  `first_playable(name_out)`, `extract(&location, out) -> len`, `extract_named(name, out)`. `is_playable(name)`
  (`.mod .s3m .xm .it .sid .mid .midi .smf .ogg .wav .aif .aiff .aifc .flac .m4a .m4b .mp4 .aac`, any case) and `is_archive_name(path)` (`.zip .tgz .gz`).
- **zip:** central directory walked (bounded by its stated entry count and size); methods 0 and 8; folders (`/` at
  the end) left out. Refused with their own errors: `Encrypted` (flag bit 0, on extraction), `Zip64` (a ZIP64 locator,
  `0xFFFF`/`0xFFFFFFFF` fields), `MultiDisk`, `Method(n)`. Each entry checked against its CRC-32 and size.
- **gzip and tar:** gzip header with FEXTRA/FNAME/FCOMMENT/FHCRC; one member; trailer CRC-32 and length checked.
  A plain `.gz` is one entry named by FNAME, or the archive's file name without `.gz`. Tar: ustar (prefix + name),
  old V7, GNU long names (`L`), pax `path`; only regular files listed (directories, links, devices skipped); ends
  at two zero blocks or the end of the stream. A tar.gz is inflated as a stream through the 32 KB ring window
  (listing needs no buffer for the tar; extraction copies only the wanted entry), so listing inflates the whole
  stream, `extract` inflates it to its end (to check the trailer), and `extract_named` inflates it twice.
- **Limits:** names ≤ 256 bytes (longer: cut and marked; cut names never match `find`); a stream inflates to at most
  4 GiB; entries larger than `out` give `TooBig { size }` before anything is read. Not supported: .rar (D-21), ZIP64,
  encryption, bzip2/LZMA/zstd, plain `.tar`, multi-member gzip.
- **Robustness:** no panics on any bytes; every length checked against the file; inflating is resumable in pieces of
  any size and each step consumes input, produces output or ends with an error.
- **Errors** (`ArchiveError`, each with `message()`): `Read`, `Truncated`, `Unknown`, `Corrupt`, `Encrypted`, `Zip64`,
  `MultiDisk`, `Method(u16)`, `Deflate`, `Crc`, `Size`, `TooBig { size }`, `NotFound`.
- **Size (RP2350 release, before linking):** ~16 KB of our code (with the 1 KB CRC table) plus ~10 KB of miniz_oxide's
  inflater.
- **PC:** `synth-host ls-archive <file>`; `midi`, `mod` and `sid` take `archive:inner/name` (`archive:` plays the
  first playable file).
- **Tests:** archives built in the tests (miniz_oxide's compressor as a dev-dependency): stored and deflated zip
  entries, listing, CRC mismatch, the refusals, a long zip comment, tar.gz with folders, a link and long names, plain
  `.gz` with every header flag, entries larger than the window, chunked reads equal to one-shot, cuts at every byte
  and every byte flipped never panic or give wrong data, reader errors passed on. `// REQ: UI-10`.
- **On the board:** `sd::ArchiveReader` is the `ReadAt` over an open card file (FAT or exFAT: a seek, skipped
  when reads follow on, and a read). Each read feeds the watchdog (`crash::alive`), and the SD layer's SPI wrapper
  sends the USB keep-alive, while the 1 kHz `KeepAliveTick` interrupt covers the inflating between reads. The
  `Workspace` sits in the MP3 stream window (`STREAM_AT`, 64 KB, used otherwise only by `play_mp3` in the same SD task)
  because `.psram_bss` has no room for it, and is zeroed before each command (`archive_ws`, one `unsafe`). Card paths
  (`Path`) are `PATH_MAX` = 192 bytes, as the menu's. Console: `ls x.zip` lists the entries with sizes, `*` marking
  playable ones, and the time taken; `play x.zip` plays the first playable entry, `play x.zip:inner/name.mod` a named
  one. The entry is extracted into the PSRAM where `play` loads files (from 0, or after a loaded SoundFont for MIDI; a
  MIDI file with a big font goes to the top, `big_midi_at`, then `load_big`), and started by its inner name's
  extension. The archive's own error texts (`message()`, `TooBig` with the size) go to the console and the menu's
  status line. Inflating runs on core 0 between `await`s (the file players are stopped first, as for any `play`).

### 14.11 The microSD card over the 4-bit SD bus (`fs/sdio.rs`, UI-11, D-22)

On the Fruit Jam the card runs on its native bus: CLK, CMD and four data lines, driven by PIO and DMA. SPI mode
(~0.45 MB/s, core 0 blocked) is the fallback.

#### 14.11.1 Pins and resources

| Item | Choice | Why |
|---|---|---|
| Pins | CLK 34, CMD 35, DAT0–3 36–39, card detect 33 (input, pull-up) | HARDWARE.md (CircuitPython's board definition). DAT0–3 are consecutive. |
| PIO | **PIO2, SM1** (clock + command) and **SM2** (data); GPIOBASE 16. Both side-set CLK, so they **take turns**: one is always stopped, and the hand-over happens with the clock stopped | PIO0 is core 1's I2S, PIO1 the USB host (3 SMs). PIO2 otherwise has only the NeoPixels (SM0, 5 instructions, GPIO 32, also GPIOBASE 16). |
| Instruction memory | NeoPixels 5, command 15, receive 10 (30 of 32). Transmit (11) is loaded in place of receive for a write (31 of 32), and receive comes back at the next read | everything doesn't fit at once |
| DMA | **channel 4** (FIFO ↔ memory); **channel 5** is claimed but unused (room for a descriptor chain); **DMA_IRQ_2** on core 0, priority P1. The interrupt arms channel 4 for the next ring slot when it is free; the PIO stops the clock meanwhile, so nothing is lost | 0 is I2S, 1 NeoPixels, 2–3 display. DMA_IRQ_0 is embassy's for 0/1, DMA_IRQ_1 the display's scan-out at P0 (timing-critical, not shared). embassy-rp has no type-level binding for DMA_IRQ_2, so `sdio.rs` defines the `DMA_IRQ_2` symbol itself. |
| Input sync | bypassed on GPIO 35–39 (`INPUT_SYNC_BYPASS`) | 2 system clocks (10 ns) of delay matter at 48 MHz |

**Clock.** The running SM makes CLK by side-set, **4 PIO cycles per SD clock** (low 2, high 2), so with the system
clock at 192 MHz (D-13) every speed has an integer divider: 400 kHz → clkdiv 120 (start-up), 24 MHz → clkdiv 2
(default speed, ≤ 25 MHz), 48 MHz → clkdiv 1 (high speed, ≤ 50 MHz). Each program counts its own cycles and needs no
`wait gpio` (its GPIO index would be relative to GPIOBASE: CLK is 18, not 34).

The host changes CMD/DAT with the falling edge. The card's CMD and DAT are sampled **one PIO cycle after CLK rises**
(5.2 ns at 48 MHz), so the bit sent after edge k is read just after edge k + 1 goes out. That suits high speed (output
≤ 14 ns after the rising edge, held ≥ 2.5 ns after the next) and leaves wide margins at 24 MHz and 400 kHz.

**CLK only ever stops between blocks, and low.** For each block SM2 waits for a go word that the CPU writes once
channel 4 is armed for it (§14.11.9 says why).

#### 14.11.2 Layers

- **`synth-core/src/fs/sdio.rs`** (host-tested): `crc7`, `crc16`, `crc16_4bit`, `data_crc`/`check_data_crc`;
  `command_token(index, arg)`; `parse_r1/r2/r3/r6/r7`; `Ocr`, `Cid`, `Csd` (`blocks()` for CSD versions 1 and 2),
  `Scr`, `SwitchStatus`; `init(bus, &InitConfig) -> Card`; `Card::read_blocks`, `write_blocks`, `status`. Errors:
  `SdioError` (with `message()`), `BusError { Timeout, Hardware }`.
- **`trait SdBus`** (async; raw bits, MSB first): `set_bus(width, hz)` (the first call sends the 74 start-up clocks),
  `command(token, kind, data_phase, resp)` (the bus arms its receiver before sending when `data_phase` says a read
  follows), `read_data(data, crc, timeout_ms)`, `write_data(data, crc, timeout_ms) -> crc_status`,
  `wait_busy(timeout_ms)`, `delay_ms`. No CRC is checked in the bus: the core checks them all.
- **`ReadStream`** (synth-core, host-tested): a multi-block read kept open while reads follow on. The first read
  sends CMD18 to the card's last block; the next ones, while their block numbers follow on, only take the next block
  off the bus (the bus stops the clock while nobody reads); a jump, a write or `close` sends CMD12. An error closes it
  and the block is read again with `read_blocks` (counted in `recovered`). This is what makes the block-at-a-time
  file systems fast (§14.11.7).
- **`WriteStream`** (synth-core, host-tested): a run of writes kept open. `begin(lba, n)` announces the run (sends
  nothing); the first `write` sends ACMD23 (pre-erase, the rest of the run) and CMD25, the next ones, while their
  blocks follow on, only the block: CRC status 010 required, busy waited out. `close` sends CMD12 and CMD13: an error
  bit there (a block that failed while programming) fails the run, so the caller reports success only after `close`.
  After an error the stream is closed (the card's status must be clean) and the block is written again with
  `write_blocks` (CMD24 and its retries, counted in `recovered`); the next block opens a new CMD25. A block outside
  the announced run opens a run of its own without a pre-erase; the card's last block closes it. `SdioCard::read`
  closes an open write first and the write calls close an open read.
- **`firmware/src/drivers/sdio.rs`**: `PioSdBus` implements `SdBus` with PIO2 and DMA 4/5. It owns PIO2's `Common`,
  SM1, SM2 and DMA 4/5 but not the pins: SPI0 keeps 34–39, and `open`/`close` switch their FUNCSEL between PIO2 and
  SPI0/SIO. Its futures **poll** (deadlines from `Instant`, `yield_now`): no `embassy_time::Timer` and no signal,
  because it runs inside `embassy_futures::block_on`, and a Timer polled from a waker that isn't the executor's
  panics. The USB keep-alive (D-19) goes out at most once a millisecond, per command and per block. `SdioCard` holds
  the bus, the started `Card`, a `ReadStream` and a `WriteStream`. The card checks every written block's CRC16 and
  answers each with its CRC status, so a broken transmit path fails writes and can't corrupt them silently.
- **`firmware/src/drivers/sd.rs`**: `Device`, the one `embedded_sdmmc::BlockDevice` under the `VolumeManager` (and,
  through it, exFAT's), is the SD bus or SPI, whichever started; blocking (core 0's interrupts still run). Every block
  read first checks card detect and `eject`.

#### 14.11.3 Start-up (`init`)

1. 1 bit, 400 kHz, 74 clocks. **CMD0** (no response).
2. **CMD8** 0x1AA (R7): an echo means a version 2.00+ card; no answer means version 1 (SDSC); a wrong echo is
   `Voltage`.
3. **CMD55 + ACMD41** (R3, no CRC) with 3.2–3.4 V and, for version 2, HCS; every 10 ms until the OCR's busy bit says
   ready, at most 100 times (1 s, then `InitTimeout`). No answer at all: `NoCard`. CCS = SDHC/SDXC.
4. **CMD2** (R2: CID), **CMD3** (R6: RCA, asked again if 0), **CMD9** (R2: CSD; capacity in blocks).
5. Clock to 24 MHz. **CMD7** (R1b, wait busy) selects the card. SDSC: **CMD16** 512.
6. **ACMD51** reads the 8-byte SCR on DAT0 (CRC16 checked). If it lists 4 bits and the config allows: **ACMD6** 2,
   then the bus to 4 bits.
7. If the config allows 50 MHz, SD_SPEC ≥ 1.10 and the CSD has command class 10: **CMD6** check (0x00FFFFF1, 64
   status bytes); if group 1 supports high speed, **CMD6** switch (0x80FFFFF1); if it reports function 1, the clock
   to 48 MHz (after 8 clocks).

Not done: ACMD42 (DAT3's pull-up is left on; it does no harm at 4 bits), 1.8 V/UHS (the slot is 3.3 V), CMD23.

#### 14.11.4 Blocks and CRCs

- **Address:** the block number on SDHC/SDXC, × 512 on SDSC (`Card::address`). Requests past the end (or of no
  blocks) fail with `OutOfRange` before anything is sent.
- **Read:** CMD17 (one block) or CMD18 + CMD12 (R1b; OUT_OF_RANGE ignored there, as cards set it after reading
  the last block). Each block: start bit, 1024 nibbles, 16 CRC nibbles, end bit; the DMA writes the data to the
  buffer and the 8 CRC bytes beside it, the core checks them.
- **Write:** CMD24, or ACMD23 n (pre-erase) + CMD25 + CMD12 (`write_blocks`, or a `WriteStream` run fed a block
  at a time). Each block: start bit, data, CRC, end bit; the card
  answers a 3-bit CRC status on DAT0 (010 accepted; 101 CRC error, 110 write error → `WriteRejected`) and then holds
  DAT0 low while it programs (`wait_busy`, ≤ 500 ms). Finally CMD13 reports errors found while programming.
- **CRC7** (x⁷ + x³ + 1) on commands, R1/R6/R7 and the CID/CSD; R3 has none. **CRC16** (x¹⁶ + x¹² + x⁵ + 1) on
  each data line. `crc16_4bit` computes the four at once: the bus sends each byte as two nibbles, so line k carries
  every fourth bit of the byte stream, and four CRC16s interleaved that way are one CRC of the stream with
  G(x⁴) = x⁶⁴ + x⁴⁸ + x²⁰ + 1, whose 64-bit remainder, MSB first, *is* the 8-byte trailer. For a 32-bit word t,
  t · x⁶⁴ mod G = u · x⁴⁸ + u · x²⁰ + u with u = t ⊕ (t ≫ 16), so a word costs a byte swap and five XORs with
  shifts: ~8 instructions a word on the M33, ~1,000 cycles a block (about 5–6 µs at 192 MHz, against 21 µs on the bus
  at 48 MHz). So the CPU checks a block while the DMA fills the next.

#### 14.11.5 Errors, retries and the fallback to SPI

- Commands time out after 64 clocks; read data after 100 ms; busy after 500 ms (SDXC's limit).
- A failed read or write (timeout, response CRC, data CRC, rejected block) is followed by CMD12 (errors ignored),
  a busy wait and CMD13 (the card must be back in the transfer state), then the whole request is tried again:
  3 attempts in all (`TRIES`). Card-reported errors (write protection, address errors) are retried the same way:
  not worth it, but simple and cheap.
- **The order at each start:** the SD bus first, then SPI. The SD bus tries `PROBE_STEPS`: full speed twice, then
  25 MHz at most, then also 1 bit. Read errors during use move the step on for the next start, at the end to SPI only.
  Then the pins go back to SPI0 and `embedded-sdmmc`'s SPI card (CMD0 with CS = DAT3 low puts the card into SPI mode
  from any state). The console's `sd` says which mode, width and clock are in use.
- **SPI mode is one-way until the card loses power:** the slot has no power switch and a board reset doesn't cut it. A
  card that once took the SPI fallback answers only on SPI until it is pulled and inserted, and `sd` says `SPI only
  until the card is pulled`. `sd nospi` (and `sd nospi off`) stops the fallback for bring-up; `sd spi` and
  `sd bus [24|1bit]` force a mode; `sd trace` prints the bus's last steps. `usb on` keeps the card on the link it
  started on.
- **Card detect** (GPIO 33, high with a card in): a watcher task looks every 50 ms (3 looks = a change) and counts
  changes; the card is started at its first use after a change, after an error, or after `eject` (and stays started
  between). Every block read also reads the pin, so a pulled card fails the next block at once.
- **A failed write** (rejected block, timeout, an error bit after CMD12) is treated like a failed read (the card is
  started again a step slower, at the end on SPI) and the PC's command fails: never a silent loss.
- **USB drive mode** (`msc_task`): the PC's commands are moved 8 blocks (4 KB, the PSRAM buffer at `MSC_BUF_AT`) per
  card call. read(10): the pieces go through the open CMD18 (`ReadStream`), so consecutive commands share it; on SPI
  each piece is one CMD18. write(10): one run for the whole command (`sd::lent_write_begin`: ACMD23 + one CMD25 on the
  SD bus), fed a piece at a time as the packets arrive, and `lent_write_end` (CMD12 + CMD13) decides the command's
  status; on SPI each piece is `embedded-sdmmc`'s ACMD23 + CMD25. Every piece first checks card detect and that the
  card is still the one lent (`CARD_GEN`): a pulled or swapped card fails every command until it is lent again. USB
  packets are polled for up to 300 µs before the task waits on the interrupt (`soon`): the round trip through the
  waker and the executor costs more than a packet. After a failed piece a read sends zeros for the rest, a write reads
  and drops the rest; the command fails. `sd` prints what the PC did (commands, blocks, time on the card).
- **`sd writetest`** writes and checks `/SDTEST.BIN` on a FAT card. On a card without FAT (an exFAT card) it writes in
  the empty gap between the MBR and the first partition instead: 2048 blocks half-way into it, only if the MBR is valid
  (not GPT), the gap is twice that, and the blocks all read zeros; 64 single blocks (CMD24), the rest one run (CMD25),
  read back, then zeros written back and checked. It prints the speeds and `pass`.

#### 14.11.6 Memory, flash and PSRAM

- DMA buffers in **SRAM** (a ring of 4 blocks + their CRC slots, ~2.1 KB, core 0's statics). Reading straight
  into the PSRAM is possible (the DMA can write through the XIP window) but the CRC check would then read the PSRAM
  back; instead the CPU checks each block in SRAM and copies it to the PSRAM while the next arrives.
- **Flash writes** (patch saves) stop XIP, so no SD transfer may touch the PSRAM during one; both run on core 0, one
  after the other, so this holds by construction. Core 1 never touches the PSRAM (R-3) and never touches the SD bus.
- Code and data of the driver's interrupt handler in SRAM, like the display's.

#### 14.11.7 Speeds

Measured with a 128 GB SDXC card, exFAT (`sd speed`: 2 MB from block 32 768 into the PSRAM, CRC16 checked; "open
read" = `ReadStream`, as the file systems read):

| Bus | CMD17 each block | open read (CMD18 kept open) | CMD18 × 32 blocks, CMD12 each |
|---|---|---|---|
| SPI 16 MHz | 0.45 MB/s | | |
| 1 bit, 24 MHz | 0.86 MB/s | 2.9 MB/s | 2.2 MB/s |
| 4 bits, 24 MHz | 1.3 MB/s | 11.2 MB/s | 4.8 MB/s |
| 4 bits, 48 MHz high speed | 1.5–1.6 MB/s | **17.6–17.9 MB/s** | 4.8 MB/s |

CMD18 × 32 is the same at both clocks: its time is the card's per-command latency, not the bus. 74 MB read at 48 MHz
in a row gave no failed reads and no recovered errors. The generator keeps 0 late blocks while files load.

| Load | SPI | SD bus |
|---|---|---|
| GeneralUser GS, first generated track | 2.5 s | 0.46 s |
| MuseScore General SF3, first generated track (Ogg Vorbis decoding is the limit) | 12.7 s | 9.7 s |
| a module from a zip (small / medium) | 233 / 858 ms | 119 / 422 ms |
| a 1.0 MB .xm from a 4 MB zip | 1.6 s | 0.87 s |
| a tar.gz's first / last entry | 2.4 / 4.5 s | 1.1 / 1.34 s |
| listing a tar.gz (913 KB) | 2.4–2.9 s | 1.15 s |
| listing a zip | 35–44 ms | 11–13 ms |

The console's `crc` runs at 3.5 MB/s, limited by its bit-by-bit CRC-32.

USB drive mode with the card on SPI (Windows, unbuffered copy): 270 KB/s to the card and 477 KB/s from it. The USB part
alone takes ~0.9 MB/s in either direction, the SPI card the rest (`sd writetest` on SPI: single blocks 325 KB/s, runs
of 32 blocks 931 KB/s, reads 945 KB/s). Write speeds on the SD bus and the drive mode over it have no measured figures.

#### 14.11.8 Tests (§12 style)

In `fs/sdio/tests.rs`, `// REQ: UI-11`, against a simulated card (an `SdBus` with card states, a 64-block store, and
faults to inject) driven by a 10-line `block_on`: the spec's CRC7 and CRC16 examples; `crc16_4bit` equal to four
bit-by-bit line CRCs (lengths 0–512, odd lengths, fixed fills); any flipped data or CRC bit caught; response frames
and status bits; CSD v1/v2, CID, SCR, OCR and CMD6 status decoded; start-up of an SDHC card (4 bits, 48 MHz, the
clock never raised before the card allows it), SDSC cards (v1 and v2: byte addresses, CMD16), a card without 4-bit
support, a card without high speed, no card, never ready, bad CMD8 echo; writes read back (single and multi-block,
ACMD23, CMD12); data CRC errors, command timeouts, response CRC errors and rejected writes retried, and persistent
ones reported; `WriteStream`: blocks that follow on share one ACMD23 + CMD25, closed with CMD12 + CMD13, a rejected
block written again on its own and the run reopened with the rest pre-erased, a block refused for good fails, an
error bit after programming fails `close` (or the next write), the card's last block ends the run; a bus left at the
wrong width fails the CRC; requests past the end send nothing.

#### 14.11.9 Hardware findings

- **The command SM's "a command waits" test is STATUS = TX FIFO empty**, not "fewer than 2 words": autopull moves
  word 0 into the OSR as soon as it arrives, so the FIFO never holds both. If word 1 is late, the `out` that needs it
  stalls with the clock low.
- **The clock must not stop inside a block.** A full FIFO with no DMA behind it stalls the `in` with **CLK high**. In
  high-speed mode the card has moved to the next bit by the time the stalled `in` samples, which gives CRC errors at
  48 MHz. Hence the go word per block (§14.11.1). The RX FIFO isn't joined: the TX FIFO carries the go words.
- **`embassy_time::Timer` inside `block_on` panics**, before USB is up: a boot loop. So the bus polls (§14.11.2).

### 14.12 WAV, AIFF, FLAC and Impulse Tracker files (ENG-10, ENG-12)

**Level:** every music file and stream, MP3 and Ogg Vorbis too, plays at `audio::PLAY_GAIN` (0.891, −1 dB): music is
mastered up to full scale, and the players hand on 16-bit samples, so a gain above 1 would cut its peaks off.

**`audio::AudioDecoder`** is one `ogg::PushDecoder` for WAV, AIFF (`wav.rs`), FLAC (`flac.rs`), AAC and Apple Lossless
(`codec/`), chosen by the file's
first bytes (an ID3 tag before them is passed over). `ogg::OggPlayer` plays it: window, resampler, the end.

- **WAV/AIFF:** 8 to 32-bit integers, 32-bit floats, A-law, µ-law; `WAVE_FORMAT_EXTENSIBLE` and AIFF-C. A data length of
  0 or all ones means "to the end".
- **AAC** (`codec/aac.rs`): the low complexity profile, up to 8 channels (heard as two), in MP4 files and plain (ADTS)
  streams; with band replication (`codec/sbr.rs`, HE-AAC). Parametric stereo (HE-AAC v2) is passed over: mono. Sound
  with a core rate of 24 kHz or less comes out at twice the rate, extension or not (a stream needn't say it has one).
- **Apple Lossless** (`codec/alac.rs`): 16 to 32 bits, packets up to 8192 samples.
- **MP4** (`codec/mp4.rs`): the first track of either kind; its chunks from the index (up to 8192, else the `mdat` boxes
  as they lie, as in a fragmented file). `locate` finds an index at the file's end: `play_audio` reads it there first,
  then the file from its start. A damaged packet is left out with the rest of its chunk.
- **FLAC:** native files, 4 to 24 bits, blocks up to 16,384 samples. Both checksums are checked; a damaged frame is left
  out. Metadata of any length streams past.
- Both play the first two channels.

Firmware: `app/audio_player.rs`, in the SD task, with a 256 KB window and the decoders' `Space` (258 KB) at `AUDIO_AT`,
the Ogg player's place. A SoundFont that reaches there is unloaded first. 256 ms are in the ring before the first sound.

**`it::ItPlayer`** plays a module from the loading area. Samples are made signed in place, or unpacked after the file
(up to `AUDIO_AT`, where its 20 KB state is); those that don't fit are silent. 64 channels share 64 voices: a note that
rings on behind a new one (NNA) keeps its voice, and when all are taken the quietest of those ends. Gains move over the
samples of a run, so cuts don't click. Not played: MIDI macros other than the default `Zxx` (cutoff, resonance),
plug-ins, surround. Differences from libopenmpt's rendering: stereo samples are heard as mono.

## 15. Boards, shields and screenless control (BRD-1, UI-12, UI-13; D-25)

The model is that of Zephyr OS: a **board** (the RP2350 module and what is soldered to it) plus zero or more
**shields** (add-on packs), described in data files, checked and turned into build settings, with drivers chosen by
what the description says the hardware has. The Fruit Jam is the reference board. One image runs on every board and
finds out at start-up which one it is on (§15.9).

### 15.1 Targets

| Target | Board | Shields | Audio | Display | Input | Indicator | Storage | Network | USB |
|---|---|---|---|---|---|---|---|---|---|
| `fruitjam` | Adafruit Fruit Jam (RP2350B, 16 MB flash, 8 MB PSRAM) | — | TLV320DAC3100 over I2S + I2C | DVI text 80×30 (HSTX) | 3 buttons, USB keyboard (PIO host + hub), USB MIDI | red LED, 5 NeoPixels | microSD, 4-bit bus | ESP32-C6, AirLift firmware | USB-C device; USB-A host |
| `pico-plus2-w-audio-gfx` | Pimoroni Pico Plus 2 W (RP2350B, 16 MB flash, 8 MB PSRAM, RM2 Wi-Fi) | Pico Omnibus (dual expander), Pico Audio Pack, Pico GFX Pack | PCM5100A over I2S (no I2C) | 128×64 mono LCD (ST7567): text 21×8 | GFX Pack's 5 buttons, BOOT button, USB MIDI | GFX Pack's RGB backlight, the board's LED | none (no card slot): settings in flash | CYW43439 through `cyw43` + `embassy-net` | USB-C device only |
| `pico-plus2-audio-gfx` | Pimoroni Pico Plus 2 (as the W, without Wi-Fi; LED GPIO25, SP/CE GPIO32–36) | as above | as above | as above | as above | GFX Pack's RGB backlight, the board's LED | none: settings in flash | none | USB-C device only |
| `pico-plus2[-w]` (no shields) | as above | — | none: refused by the checker (audio is required) | | | | | | |

Every target has an RP2350B with 8 MB PSRAM. Plain Pico 2 boards (RP2350A, no PSRAM) aren't supported. Without the GFX
Pack, the BOOT button (GPIO45) is the one button (§15.5) and the board's LED carries the Morse.

Exact pins and conflicts: HARDWARE.md, "Pimoroni boards and packs". **The Audio Pack and GFX Pack clash on an
Omnibus**, which wires both slots in parallel:

- **GP9** is the Audio Pack's I2S data and the GFX Pack's white backlight, whose 10 nF capacitor to ground would smear
  the data. GP9 must be cut off (or taped over) on the GFX Pack. The white backlight is lost; R, G and B on GP6–8
  remain.
- **GP22** is the Audio Pack's MUTE (active low, pulled up) and the GFX Pack's button E (to ground). The firmware
  never drives it high and only reads it after start-up, so pressing E also mutes. E is therefore the announce button
  and not a navigation key.

A target file records such changes (`mods = ["pico-gfx-pack: GP9 cut", "pico-audio-pack: GP22 input"]`), and the
checker accepts a clash only when a mod resolves it. A target is a board plus a list of shields; the name is only a
shorthand.

### 15.2 Descriptions (`boards/`, `shields/`)

One TOML file per board (`boards/<name>/board.toml`) and per shield (`shields/<name>/shield.toml`), the equivalents of
Zephyr's devicetree and Kconfig defaults. Each lists:

- `[board]` (boards only): `chip`, `flash_mb`, `psram_mb`;
- `pin = [{ gpio = 9, function = "i2s.data" }, …]`: the GPIOs it claims, each with a function (`i2s.data`, `lcd.sck`,
  `button.a`, …). A GPIO claimed twice is an error unless both claims name the same shared bus (`shared = "i2c0"`);
- capabilities with their driver and pins: `[audio] driver = "tlv320dac3100" | "pcm5100a"`, `[display] driver =
  "dvi-hstx" | "st7567"` with `cols` and `rows`, `[input]` with `buttons` and `usb_host`, `[[indicator]] driver =
  "neopixel" | "rgb" | "led"`, `[storage] driver = "sd-4bit" | "flash"`, `[network] driver = "airlift" | "cyw43"`.

`boards/targets.toml` lists the targets: name, board, shields, `mods`, and `needs` (`soundfont`, `mp3`, `archives`:
the software parts that this target has and that need PSRAM).

`synth-host board <board> [--shields a,b]` merges the files, checks them (pin conflicts, exactly one audio output, a
button or keyboard to control it, PSRAM where a feature needs it) and writes `out/board/<target>/`: `board.rs` (pin
and size constants), `features.txt` (the firmware's Cargo features, used like Kconfig symbols) and `memory.x`.

**Generated files in the firmware.** The firmware builds from checked-in generated files, the same "regenerate or a
test fails" pattern as `docs/PARAMS.md` and `factory.bin`, so `cd firmware && cargo build` works with no step before
it.

- **`synth-host board --firmware`** checks every target in `boards/targets.toml` and rewrites `firmware/memory.x`,
  `firmware/src/boards/generated/<target>.rs` (each target's `board.rs`) and the block of `firmware/Cargo.toml`'s
  `[features]` between its `# BEGIN generated …` and `# END generated …` lines. The host test
  `the_firmware_files_are_up_to_date` fails while any of them differs from what the descriptions give. Never edit
  them by hand: change `boards/`, `shields/` or `boards/memory.x.in` and run the command.
- **`memory.x`** comes from the template `boards/memory.x.in`: the overlay region, `.flash_text`, `.ram_text`,
  `.psram_bss`, `.sram89` and the asserts, with the board's sizes substituted. In flash: the program, then 4 MiB from
  the end the overlays' bytes (2 MiB), then the patch store (2 MiB); the built-in sounds lie between the program and
  the overlays (§16.14). `.psram_bss` is the top 64 KB of the PSRAM, empty without one. One `memory.x` serves every
  target: the generator refuses targets whose maps differ. Changing a link rule means editing the template.
- **Pins:** each board module includes its generated description and checks at compile time (`description_says!`) that
  each `PIN_n` it hands out, and the GPIOs the drivers use themselves (on the Fruit Jam DVI 12–19, the SD bus and the
  PSRAM's chip select), are the description's: a pin changed on one side only stops the build. The buttons' GPIOs are
  taken from it (`desc::BUTTONS`).
- **Features:** each target is a Cargo feature (`fruitjam`, `pico-plus2-w-audio-gfx`, `pico-plus2-audio-gfx`) made of
  its board's `board-<board>` feature and its parts: `audio-tlv320`, `audio-pcm5100`, `display-dvi`,
  `display-st7567`, `storage-sd`, `storage-flash`, `net-airlift`, `net-cyw43`, `usb-host`, `indicator-neopixel`,
  `indicator-rgb`, `indicator-led`, `psram`, `soundfont`, `mp3`, `archives`. `default = ["fruitjam"]`.
  `drivers/mod.rs` compiles each driver in by its feature (`buttons`, `gpio_led`, `i2s_pio` always). A driver feature
  brings in its optional crates (`net-cyw43`: `cyw43`, `cyw43-pio`, `embassy-net`; `storage-sd`: `embedded-sdmmc`;
  `usb-host`: `rp-pio-usb-host`, `embassy-usb-host`), written by the generator from `feature_crates` (synth-host
  `board.rs`). The bring-up binaries (`bench`, `play`, `tone`) name the Fruit Jam's pins themselves and need
  `board-fruitjam`.
- **One image for every board** (D-28): the feature `auto` enables every target's features, so all board modules and
  drivers are compiled in and the detection at start-up (§15.9) picks one. The boards' own statics share one SRAM
  region (§3.6, `board_ram.rs`). This is the default image. The per-target features stay for smaller images and for
  leaving parts out.
- **Builds:** `dev/check.sh` lints and builds every target and the `auto` image. The results are
  `out/pico2plus-synth.uf2` (`auto`, what `dev/flash.sh` copies by default) and `out/pico2plus-synth-<target>.uf2`
  (`dev/flash.sh --target T`), each with its flash and static RAM printed. A change that breaks one board therefore
  fails the check.

### 15.3 Firmware layout

```
firmware/src/
  main.rs     the start-up order and the wiring
  app/        board-independent: tasks, players, generator, console, menu glue, status, morse/gesture glue
  hal.rs      the traits app/ uses
  drivers/    one file per chip or bus: tlv320, pcm5100, i2s_pio, dvi, st7567, neopixel, rgb_led, gpio_led, buttons,
              sd + sdio, usb_keyboard, airlift, cyw43_net, no_net
  boards/     fruitjam.rs, pico_plus2.rs: build the drivers and hand app/ its HAL objects; auto.rs: either, by
              the board found; probe.rs: the detection's probes (§15.9); generated/: the descriptions
  bin/        bench.rs, play.rs, tone.rs: bring-up programs (Fruit Jam)
  (others)    big_stack, board_ram, clock, crash, flash_store, gpio_diag, overlay, psram, stats
```

`app/` never names a pin or a chip. Features compile drivers in or out, so a target's own image pays (in flash, SRAM
and CPU) only for what it has. synth-core knows nothing of boards. The menu, the Morse and gesture logic and the
settings file's reader live in synth-core (`ui/`, `config.rs`) and are tested on the PC.

**The traits** (`hal.rs`):

- `AudioOut`: `write` → future; `busy()` and `hold_start()` without `self`, inlined and register-only, because they
  run while a transfer holds the object and from `flash_hold`'s SRAM code.
- `Led` (`set`, `show(on, colour)`), `Pixels` (`COUNT`, `write`), `Buttons` (`COUNT`, `is_down`, `peek` without the
  object for start-up's "held at power-up").
- `TextDisplay`: `COLS`, `ROWS`, `screen`, `blank`, `blanked`, `flush`, `write_stats`.
- `Net`: scan, join, leave, the link, DNS, TCP and UDP, `alive`, `diagnose` (§15.8).
- `AudioControl` (with `Jack`, `CodecError`): `STAGES`/`step` (set-up), `mute` (the whole output), `detect_on`,
  `jack`, `speaker_mute`, `speaker_on` (read back, with the register's value), `read`/`write` (registers, for the
  console's `codec`). The defaults answer `NotOnBoard`. The TLV320DAC3100 has all but `mute`; the PCM5100A only
  `mute`. Where the board has no codec controls (`board::codec_controls()`), the console's `spk` and `codec` print
  `spk: not on this board` and `codec: not on this board`.
- `Keyboard`: no object, as the driver's state is in its statics: `Bus`, `PRESSES` (the menu's `KeyQueue`),
  `set_log`, `start_keep_alive_tick`, `keep_alive`, `idle`/`run`/`repeat` (the tasks' bodies), `write_stats`,
  `set_idle`, `set_echo`.

Storage has no trait: the app uses `drivers::sd`'s types (`Bus`, `Volumes`, `OpenFile`, `FastFile`, `ArchiveReader`)
directly, compiled in by `storage-sd`.

Trait methods return the driver's own future (`-> impl Future`) with no `async` wrapper around it, because a wrapper
makes the task pools larger. Where a driver has inherent methods of the same names, the app calls the trait by path
(`AudioControl::jack(&mut codec)`).

**The board modules** are in the main binary crate, not the library, so the other binaries' `bind_interrupts!` don't
clash with their `Irqs`. `Board::new(embassy_rp::init(..))` hands the peripherals out in parts and drives nothing;
`main` starts each part where the start-up order needs it (on the Fruit Jam `net.hold_cs()` before `reset.release()`,
`pio2.start()` → the pixels and PIO2's share for `sd.start()`, `audio.start()` on core 1, …). The app names the board's
types only through aliases (`board::Audio`, `board::Led`, `board::Pixels`, `board::Buttons`, `board::Display`,
`board::Net`, `board::Codec`, `board::Keyboard`, …), so calls are static and nothing is `dyn`. Only the board modules
use `embassy_rp::peripherals` or GPIO numbers; the app keeps chip-level RP2350 items (the executor, `spawn_core1`, the
doorbell and software interrupts) and its own interrupts (`AppIrqs`).

**The Pico Plus 2's parts** (`boards/pico_plus2.rs`; `board-pico-plus2-w` adds the Wi-Fi). PIO0 SM0 + DMA 0 is the I2S
(as on the Fruit Jam), PIO1 SM0 + DMA 1 the CYW43439's gSPI, SPI0 the LCD.

- `i2s_pio.rs`: `I2sOut<PIO, DMA>`, with the DMA channel's registers fixed at build time.
- `pcm5100.rs`: the Audio Pack's MUTE on GP22, never driven high: low to mute, released to play; muted until core 1's
  I2S runs.
- `st7567.rs`: a `TextDisplay` of 21 × 8: the top-left cells of the 80 × 30 screen through synth-core's `ui::lcd`.
  Rows coloured as the bar, status or a warning are drawn inverted. Pages that changed are sent on
  `TextDisplay::flush`, which the screen task calls after each redraw (a no-op on the DVI).
- `buttons.rs`'s `SioButtons`: the GFX Pack's A–E (E read from the MUTE line) and BOOT.
- `rgb_led.rs`: the backlight's R, G, B enables as a `Led` for the Morse status.
- `cyw43_net.rs`: `Net` over `cyw43` + `cyw43-pio` + `embassy-net`: 3 TCP slots and 1 UDP slot, multicast for SSDP.
  The chip's firmware comes from flash and its buffers are in the PSRAM at `WIFI_BUF_AT` (§14.7). The W's LED hangs on
  the Wi-Fi chip, so the chip is started at power-up and the LED waits during a join or a scan. `no_net.rs` is `Net`
  for the Plus 2 (`NoModule`).

**What a build without a part leaves out** (`#[cfg]` on the items): `storage-sd` gates the card's task, players,
loaders, mass storage and the drum machine's kit and bank files (`nocard_task` then takes the network commands and
refuses the rest); `audio-tlv320` the codec; `indicator-neopixel` the pixels; `usb-host` the keyboard (the menu's key
queue `KEY_PRESSES` is then the app's own).

**The app's modules:**

| Module | Holds |
|---|---|
| `audio` | core 1: the synth, the event queue, the audio task, `render_into`/`render_group`, the voice split's interrupts (`VoiceJob`, `PadsJob`), `flash_hold`, snapshots, the PCM queue core 1 mixes |
| `console` | the serial port's text in and out, `command`/`command_now`, `HELP`, crash reports, `crash`/`key` commands |
| `usb` | USB MIDI in and out, the device's tasks, the USB drive (MSC), the USB keyboard's tasks, `KEY_PRESSES` |
| `sd`, `start`, `loader` | the SD task and its commands, the card-detect watch, the no-card task; the start-up choice and the settings file; loading archives, big files, fonts and the generator's font areas |
| `player`, `sf2_player`, `sid_player`, `pcm`, `layout`, `arena` | the file players (MIDI, trackers, MP3, Ogg; `audio_player`: AAC, Apple Lossless, FLAC, WAV, AIFF), the SoundFont and C64 players, the players' PCM ring and feed loops, the PSRAM's layout, the heap over it |
| `library`, `settings` | the patch loader and the flash library (patches, multis, `save`); the settings in use and their flash copy |
| `generator`, `drums` | the endless generator and its mailbox; the drum machine (§16.8) |
| `sounds` | the built-in sounds (§16.14) |
| `wifi`, `netaudio` | the network link and its commands; servers and radio (§15.8) |
| `ui_screen`, `buttons`, `morse_led` | the display, the menu and the keys; the buttons' tasks and the pixels' colours; the Morse lamp |
| `codec`, `stacks` | speaker modes and the jack task; stack measurement |

`main.rs` keeps the board selection, `AppIrqs`, the panic handler, the assets (`FACTORY`, `WAVETABLES`), core 1's stack
and executor, `main` and `unknown_board`.

**Moving code between modules.** memory.x's patterns name statics and functions by their mangled paths
(`…3app5drums`, `*(.bss.*3app2sd7sd_task4POOL)`, …), and `dev/check-board-ram.sh` looks for the board-only tasks in
their files, so a move means updating both. Also, rustc emits statics sorted by symbol name: moving one changes its
neighbours, and with them the alignment padding in `.bss` and which small statics share a base address. `CORE1_STACK`
(32-byte aligned) stays in `main.rs` for that reason.

### 15.4 Capabilities the app adapts to

| Missing | What the app does |
|---|---|
| display | the menu is driven by buttons and announced in Morse (§15.5, §15.6); status goes to the console |
| small display (21×8) | the menu draws with `Menu::draw_small` (`ui/menu/small.rs`, §14.4) into the screen's top-left 21 × 8 cells. The screen task picks it when `TextDisplay::cols()` is under 80. The grid editor and Pads mode have small layouts too (§16.9, §16.13) |
| storage | no file players, card fonts or card kits: the generator and live MIDI on the engines and the SID, and Network; with the built-in sounds (§16.14) also one SoundFont and the built-in kits. Settings in flash (§15.7) |
| PSRAM | no SoundFonts, MP3, archives or SID files (also when a board's PSRAM fails its check) |
| network | the *Network* source lists nothing and says why |
| USB host | no USB keyboard. (USB MIDI is over USB-C on every board; a USB MIDI keyboard on the Fruit Jam's USB-A ports: Not in 1.0) |
| indicator | Morse falls back to the board's LED, then to the console |

### 15.5 Buttons: short, long and double tap (UI-12)

`ui/gesture.rs` turns each button's raw level into gestures, sampled every 5 ms with 20 ms debounce:

- **short**: released before 400 ms (`SHORT_MAX_MS`). A single short waits 300 ms (`DOUBLE_GAP_MS`) only when the
  button has a double meaning.
- **long**: held for 600 ms (`LONG_MS`). It fires while the button is still held, once per press: holding on does
  nothing more and neither does the release. The next long needs a release and a new press. (A repeat while held
  raced past the wanted value, since an ordinary long press lasts 0.8–1 s.)
- **double**: two shorts with at most 300 ms between them.
- A release between 400 and 600 ms does nothing.

On a board with a screen the gestures move the same menu that the keyboard moves. On one without, every move can be
announced in Morse (§15.6, level `all`).

**The GFX Pack's five buttons (A–E):**

| Button | short | long | double |
|---|---|---|---|
| A | up | on a row with a value: the previous value; elsewhere page up | — |
| B | down | on a row with a value: the next value; elsewhere page down | — |
| C | select (Enter; opens the menu when it is closed) | stop what plays, or play it again (Space) | — |
| D | back (Escape) | to the first line of the list or screen shown (Home) | — |
| E | announce the status in Morse | announce it slowly | the next Morse speed |

- **A and B long** are Left and Right while the menu is open and its bar is on a row that takes Left/Right
  (`Menu::steps_here`: Source, Style, the mood rows, Tempo, the generator's Drums, Kit, Bank, Pattern, Chain, the drum
  Tempo, Swing, every setting). A step is Left/Right without Shift, so a 0–100 value moves by 5. Elsewhere (file
  lists, rows without a value, the closed menu, the grid editor, Pads mode) they page. The table gives
  `MenuAction::StepOrPage(±1)` and the firmware resolves it with `MenuAction::resolve(menu_steps())`.
- **D short** in a file list goes up a folder first and leaves the list only at its top (§14.4, Keys), so the buttons
  reach every branch. With the menu closed D does nothing.
- **C long** is the keyboard's Space (`Menu::space`): it stops whatever plays, or starts the last source again, a
  network track or station from its beginning (`Action::NetAgain`), whatever had started it; the generator if nothing
  has played yet.
- **E** is the Audio Pack's MUTE line too: every press mutes the DAC while the button is down. The line is only read;
  the firmware drives it low only at start-up, before the buttons' task runs.
- **E long** repeats slowly: the status at `announce::SLOW_WPM` = 8 wpm (`Indicator::repeat_slowly`,
  `morse_led::announce_slowly`). The speed set is unchanged, and the next message once the light is idle has it again
  (a speed change during the slow repeat waits for its end).
- **E double** takes the next of `morse::SPEEDS` (8, 12, 16, 20, 25 wpm; from 25 back to 8; a speed set by hand goes to
  the next step up), then announces the status at that speed so that it is heard. It lasts until the next restart, as
  `morse wpm N` does; the console prints `morse: N wpm`.

**The Plus 2's BOOT button** (GPIO45) is in the same task (`SioButtons`, sixth after A–E; `gesture::boot_action`):

| Packs | short | long | double |
|---|---|---|---|
| with the GFX Pack | E's jobs, without muting: announce | announce slowly | the next Morse speed |
| without the GFX Pack (one button; A–E aren't read) | next item (Down) | select (Enter; opens the menu) | back (Escape) while the menu, the grid editor or Pads mode is open, else announce the status |

With one button values can't be stepped: there is no free gesture for it. GPIO45 is only ever read: on the Plus 2 the
button also pulls the flash's chip select through a diode (HARDWARE.md), so the pin is never driven after the start-up
probe (§15.9). Holding BOOT at reset starts the RP2350's USB bootloader.

**Held at start-up** (`gesture::HeldAtStart`): a Pico button (A–E, BOOT) already down when the buttons' task starts
counts as up until it has been released once, so a stuck button or a pin held low can't act by itself. The console
says which (`buttons: C (GPIO14) down at start-up: ignored until released`), and `version` repeats it.

**The Fruit Jam's three buttons** have their own task (`app/buttons.rs`, `buttons_task`, polled every 10 ms; §13.11.2)
and don't drive the menu, since the board has a keyboard:

| Button | Generator on | Drum machine playing | Otherwise |
|---|---|---|---|
| 1 short | panic: all notes off | the same | the same |
| 1 twice within 400 ms | the card as a USB drive on the PC, or back (each press is also a panic) | the same | the same |
| 1 held 1 s | stop the generator | stop the drum machine | start the generator |
| 2 short | new track | next pattern | previous factory patch on part 1 |
| 2 held 0.6 s | next style | — | — |
| 3 short | next section | a fill | next factory patch on part 1 |
| 3 held 0.6 s | energy | announce the status in Morse | announce the status in Morse |
| 2 + 3 together | built-in speaker on / off | the same | the same |
| 3 held at power-up | nothing starts and `/synth.json` isn't read (§15.7) | | |

With the generator on, the console's `morse` announces. `gesture::Layout::Three` describes a layout in which three
buttons drive the menu (B1 previous, B2 next, B3 select; long: panic, back, announce; double: USB drive, —,
stop/start); the firmware doesn't use it: Not in 1.0.

### 15.6 Morse status (UI-13)

Every build says what it does in Morse on one light, so that a board without a screen can be used. `ui/morse.rs`
turns text into an on/off timeline (PARIS timing, 12 wpm by default, 8–25 settable; Farnsworth spacing below 15 wpm;
a dit is 1200 / wpm ms). `ui/announce.rs` decides what is sent: the firmware feeds it a status snapshot and errors,
and drives the light. Both are board-independent and tested on the PC.

**What is sent when.** Several changes at once go out one after the other, a word gap apart, in this order:

| Kind | Colour | Text sent | Sent when | Level |
|---|---|---|---|---|
| error | red | `ERR` and a short word (below) | it happens | errors |
| mode | white | source then set: `GE` generator / engines, `GF` generator / font, `GS` generator / SID, `LF`, `LS` live MIDI / font, SID, `P` playing a file, `D` the drum machine, `N` a server's track, `R` a radio station or a typed URL, `U` USB drive, `I` idle | at start-up and on every change of source | changes |
| style | blue | the style's name (`HOUSE`, `JAZZ`, `CHIPTUNE`, …) | a generator starts, or its style changes | changes |
| font, file, station | green | its name, up to 12 characters, letters and digits only | it starts or changes (the font with `GF` and `LF`) | changes |
| menu item | cyan | the item's short name (one word), a setting's, a list entry's | the highlighted line changes while the menu is open | all |

Live MIDI on the synth engines is what the board does when nothing else plays, so it is sent as `I`. (The table in
`announce.rs` also has `LE`, which the firmware never reports.)

| Error | Meaning |
|---|---|
| `NOSD` | no card at start-up |
| `SD` | the card's start-up reads timed out |
| `NOFONT` | the start-up font search found none, or the font didn't load |
| `WIFI` | joining the network failed |
| `CRASH` | the board restarted after a crash (a record is present) |
| `CODEC` | the codec didn't set up |
| `PSRAM` | no PSRAM |

The audio never waits for Morse. A new announcement replaces the one being sent.

**How much** (`Level`): `off`, `errors`, `changes` (the default, also written `on`), `all` (menu items too, which are
noisy beside a screen). It is set from `/synth.json` (`"morse": { "wpm": 12, "send": "changes", "repeat": 60 }`), the
console (`morse off|errors|changes|on|all`, `morse wpm N`, `morse repeat S`) and the menu's *Settings → Morse*.
A request (bare `morse` on the console, or the announce gesture, §15.5) sends mode, style and name again at any level,
`off` included.

**Repeat.** While nothing changes, the status (mode, style, name) is sent again one minute after the last message
ended, and every minute after that, at the levels that send changes (`changes`, `all`). Errors still in force are
repeated with it; level `errors` repeats only those, and `off` nothing. Any new message restarts the minute. The
interval is `morse.repeat` in seconds (console `morse repeat N`; 0 = never, at most 3600, default 60); the console's
setting lasts until a restart unless it is saved with `config set morse.repeat` (§15.7). *Errors in force*
(`Announcer::repeat_status`) are all those reported since start-up, except `CRASH` after `crash clear` and `WIFI` after
Wi-Fi joins.

**Heartbeat.** Idle, the light blips 30 ms every 2 s, the first one 2 s after the last message. A blip is shorter than
any dit and alone, so it can't be taken for Morse.

**The light.** The console's `morse` line and the setting's label name it (`morse::Lamp`, `board::morse_lamp`):

| Board | Light | Name |
|---|---|---|
| Fruit Jam | the red LED (GPIO 29, lit low), on/off only. The NeoPixels stay UI-2's | red LED |
| Plus 2 with the GFX Pack | the RGB backlight (GP6, GP7, GP8) in the message's colour | backlight |
| Plus 2 without it | the board's LED (GPIO25, lit high), on/off | LED |
| Plus 2 W, with or without the GFX Pack | the board's LED, which hangs on the Wi-Fi chip (WL_GPIO0), on/off | LED |
| Plus 2 W whose Wi-Fi chip didn't start | the backlight; without the GFX Pack none | backlight / no light |

- **The backlight** shows each kind's colour with its channels fully on (white R+G+B, blue B, green G, cyan G+B, red R;
  `hal::Led::show(on, colour)`, `morse::Colour::channels`), so there is no PWM. The idle blip is white.
- **On the Plus 2 W** (D-29) the backlight stays steadily white, because a backlight that goes dark at every Morse gap
  makes the LCD unreadable. The Wi-Fi task starts the chip at power-up (its firmware loaded, nothing joined: Wi-Fi
  still joins only on demand). The chip's `Control` is shared behind an async mutex (`cyw43_net::SharedControl`) by the
  Wi-Fi calls (scan, join, leave) and the Morse task (`cyw43_net::Cyw43Led`: `show` remembers the state, `flush`,
  awaited after it, sends `gpio_set(0, on)`, about a millisecond). Streams use only the network stack, so the LED
  follows the Morse while one plays. During a join (≤ 35 s) or a scan (≤ 10 s) it waits and then catches up. "Didn't
  start" means the firmware didn't load in 10 s, or there is no PSRAM for its buffers.
- **The task** (`app/morse_led.rs`, core 0) sleeps until the light's next edge (`Timer::at`, timed from the tick's
  start, so a 48 ms dit at 25 wpm is exact) or 100 ms to look at the status. Nothing runs on core 1 or the audio path
  and nothing is allocated.

Tests render the timeline and check letters, gaps and colours, and what each level sends.

### 15.7 Settings file (`/synth.json`, CFG-1)

A JSON file at the top of the card. The same document can be kept in flash and edited from the console ("Settings in
flash", below). It is read at start-up by a small no-heap JSON reader in synth-core (`config.rs`: objects, arrays,
strings with escapes, numbers, booleans; unknown keys ignored; errors reported with line and column). The board never
writes the card's file.

```json
{
  "wifi":  { "ssid": "home", "password": "secret" },
  "start": { "source": "generator", "set": "font", "style": "house",
             "font": "/synth/soundfonts/GeneralUser-GS.sf2" },
  "radio": [ { "name": "Groove Salad", "url": "http://ice1.somafm.com/groovesalad-128-mp3" } ],
  "drums": { "kit": "Oberheim DMX", "bank": "User" },
  "morse": { "wpm": 12, "send": "changes", "repeat": 60 }
}
```

| Key | Values |
|---|---|
| `wifi.ssid`, `wifi.password` | ≤ 32 and ≤ 64 bytes. The password is never printed, logged or sent anywhere but to the access point (D-24) |
| `start.source` | `generator`, `live`, `drums` |
| `start.set` | `engines`, `font`, `sid` (not for `drums`) |
| `start.style` | a generator style |
| `start.font` | a SoundFont path on the card, or `builtin` (§16.14) |
| `start.drums` | `own` (default), or `kit`: the synth engines' generator plays its drums on `drums.kit` (§16.12, DRM-6) |
| `radio` | up to 16 stations: `name` ≤ 32 bytes, `url` ≤ 192 bytes, `http://` or `https://` (§15.8) |
| `drums.kit` | ≤ 48 bytes: a map or folder in `/synth/kits/`, or a built-in kit (§16.14) |
| `drums.bank` | ≤ 128 bytes: `User` (the User bank in flash) or a `.json` on the card; none: the factory bank. Kit and bank load at the drum machine's first start (§16.8) |
| `morse.wpm`, `morse.send`, `morse.repeat` | 8–25 (default 12); `off`, `errors`, `changes` = `on` (default), `all`; 0–3600 s (default 60, 0 never) (§15.6) |
| `board`, `packs` | `auto` (default), `fruitjam`, `pico-plus2`, `pico-plus2-w`; `auto` (default), `none`, `audio`, `gfx` or `["audio", "gfx"]` (`[]` is none) |

Words are read in any case. **`board` and `packs`** override the start-up detection, for a wrong guess or a pack the
probes can't see. They count only in the flash copy ("The override" in §15.9) and win over the probes, except that a
`board` that strong evidence contradicts is refused with a warning. `packs` matters only on a Pico board. A bad value
here (an unknown name, a number, an object) is **a warning, not an error**: the key stays `auto`, the rest of the file
is used, and `Settings::warning` keeps the first such warning with its line and column for the console.

**Start-up: `start` decides what plays at power-up** (PAT-8; the rule is `startup.rs`).

- With a `start` entry the board starts that source: a generator, the drum machine, or live MIDI through a font or the
  SID. **Without one nothing starts by itself**: the multi restored from flash (the default patch without one) waits
  for live MIDI through the synth engines.
- An unknown source or set is reported and nothing starts. An unknown style keeps the generator's own, with a console
  line.
- A font source (`set: font`) loads `start.font`, or without one the first suitable font in `/synth/soundfonts/`: first
  names containing `generaluser`, then other SF2 files, then SF3, each group by name, among the folder's first 16
  files. Suitable means at least 128 presets (GM) and that the PSRAM plan takes it (an SF2 small enough to load whole,
  or preset data that fits the generator's per-track subset room).
- A font source that the card can't serve gets the built-in font (§16.14) when there is one, else the engines
  (generator, or live MIDI). The card wins over the built-in font.
- A bad file prints its line and column and the defaults are used. The firmware reads the file once, in the SD task
  after the card's start folder is looked for, into a static in `.psram_bss`.
- On the Fruit Jam, button 3 held at power-up skips the file and starts nothing.

**Settings in flash.** The same document, as `Settings::write_json` writes it, in
`storage::library::SETTINGS_STORE` (flash 0xF2_C000, two copies of 8 KB, CRC and sequence: §9.3's User-bank format,
power-cut safe). Every build has it. It matters on a board without a card, and everywhere for `board` and `packs`.
Synth-core's `config_cmd.rs` holds the rules (tested on the PC), firmware `app/settings.rs` the console and the flash.

- **Console** (§10): `config` / `config show`, `config get KEY`, `config set KEY VALUE`, `config save`, `config
  clear`. Keys are the JSON's paths, as in the table above; `packs` takes `auto`, `none`, `audio`, `gfx` or
  `audio,gfx`; `radio.N` (N from 1) takes `URL NAME`, alone it removes station N, and one past the last adds one.
  Values are checked as the file's reader checks them; a refused value leaves the setting as it was. An emptied
  `wifi`, `start` or `drums` entry is removed.
- `set` changes the settings in use: Wi-Fi, stations and Morse at once, the rest from the next start. `save` writes
  them (in a flash session, with core 1 in its flash-safe loop, `flash_store`'s rules; the document is made 256 bytes
  at a time, with no buffer for the whole). `clear` writes an empty copy: the next start uses the card's file or the
  defaults. `wifi join SSID PASSWORD` also sets `wifi` (builds that can run without a card), so `config save` keeps
  it.
- **What `save` writes** (`config_cmd::save_len`/`save_part`, `Touched`): when the settings in use came from the card's
  `/synth.json`, only `board`, `packs` and the keys set since start-up (`config set`, `wifi join`; any `radio.N`
  counts for the whole list of stations), the rest as their defaults. So nothing that the card set, above all its
  Wi-Fi password, is copied into flash. Such a save replaces the flash copy: keys saved there before and not set again
  are dropped. Without a card file (or with one that had an error) all settings in use are written.
- **The password** is never printed: `config show` and `config get wifi.password` give `***` (nothing when there is
  none), and `config set wifi.password …` echoes `***`.
- **Precedence** (`config_cmd::load`, `start_overrides`): `board` and `packs` come from the flash copy only, read
  before the probes (§15.9). Everything else comes from the card's `/synth.json` when there is one (a file with an
  error: the defaults); without a card or file, from the flash copy (an error in it: the defaults); without either,
  the defaults. `config show`'s first line says which.
- **Limit:** an `auto` image that found no board (`Unknown`) can't `config save`, because core 1, which the flash
  session needs, never starts there. Set the board with the board's own UF2, then flash the `auto` image again.

### 15.8 Network audio (NET-1)

MP3 over HTTP from internet radio and UPnP/DLNA media servers, through the card's MP3 player and its overlay (D-26);
AAC, Apple Lossless, FLAC, WAV and AIFF too, recognised by their first bytes (§14.12, with 128 KB buffered before they
play or go on; AAC as MP3). An MP4 file's index is read first, so a file with it at the end doesn't play from the network.
`https://` works where the network chip does TLS (`hal::Net::TLS`, `tls_connect`): the Fruit Jam's does the whole of it,
the certificate checked against the list in its firmware (nina-fw's `TLS_MODE`, with the host's name). The CYW43439
doesn't: connecting fails with `https isn't supported on this board`.

**HLS** (`net/hls.rs`, `net/ts.rs`): a body that starts with `#` is a playlist. Of a list of streams the one taken is
plain AAC or MP3 before HE-AAC, then the highest rate up to 200 kbit/s; `#audio=N` at the end of a station's address
(never sent) asks a server that names its streams `…-audio=96000…` for N bit/s. A live stream starts three pieces from
the end; up to six are known ahead, then the playlist is read again (after half a piece's length if it had nothing new,
at most 15 times). The pieces are MPEG-TS or plain AAC/MP3, and come over one connection while the server keeps it (a second request
unanswered for 2.5 s, as happens over TLS: a new connection for each piece from then on). A
piece cut off is asked for again and what was heard of it dropped; one that is gone is passed over, three in a row end
the stream. Not supported, with a message: encryption, MP4 pieces, byte ranges.

**Pieces.** synth-core, tested on the PC: `net/http.rs` (GET, `Range: bytes=N-` for a resumed file), `net/icy.rs`,
`net/stream.rs` (`NetStream`: the URL, ≤ 3 redirects, the response read in pieces of any size with ICY metadata taken
out, one reconnect; `Rebuffer`: when a player that ran dry plays again), `net/ssdp.rs`, `net/upnp.rs`, `net/didl.rs`,
`net/browse.rs` (`BrowsePipe`: HTTP → SOAP → DIDL-Lite; `Dir`, `Servers`, `Trail`: the *Network* list's names and what
they stand for). Firmware: `app/netaudio.rs` (both tasks' parts), `app/wifi.rs` (the Wi-Fi task), `drivers/airlift.rs`
and `drivers/cyw43_net.rs` (`Net`).

**Two tasks on core 0.** The Wi-Fi task owns the network chip. It joins the configured network by itself when something
needs it, searches and browses. While a stream plays it reads TCP into a 16 KB byte ring (audio bytes only), and between
reads takes menu requests and `wifi` commands. The SD task (on a board without a card `nocard_task`) plays
(`SdCmd::Net`, also while the card is lent to the PC): it stops what plays, waits until the window (`STREAM_AT`, 64 KB,
as for a card MP3) holds 32 KB or the stream ended, then for each block moves the ring's bytes into the window and
decodes. It never waits for the network.

**Stalls and drops.** A window that runs under the decoder's 16 KB gives silence until 32 KB are back (`Rebuffer`;
console `net: the stream is slow…`). A connection that closes early, errors, or brings nothing for 10 s is tried
again once, after joining again if the link went; a file asks for the rest (`Range`; a server answering 200 has the
bytes it sent before dropped); a live stream starts again. Another reconnect is allowed only after 64 KB more. Then
the stream ends: the player plays out what it holds and stops with a console line and a menu message. No first audio
within 60 s stops it. Every network call is bounded (`hal.rs`).

**The *Network* list** (`ListKind::Net`, `Action::NetList(path)`, `Action::NetPlay(path)`). Paths are names:

- `/` = the folder *Internet radio* (when there are stations) and the servers found (an SSDP M-SEARCH for
  MediaServer:1, sent twice, 3 s of answers, then each `LOCATION`'s description: `friendlyName` and the
  ContentDirectory control URL);
- `/Internet radio/<station>`;
- `/<server>/<folder>/…/<track>`. A server folder is `Browse`d (BrowseDirectChildren) a page at a time ("Pages",
  below). Containers are folders, items with a playable `res` (`http-get`, and the MIME type of an MP3, FLAC,
  WAV or AIFF; an MP3 is taken before the others) are tracks, other items are listed greyed (Enter: `can't play it: not
  a format this player reads`).

Names are made fit for the menu (`/` → `-`, no leading `.`, ≤ 48 bytes at a character boundary) and unique in their
folder (`Song (2)`).

**Finding a path.** The menu moves one level at a time, so the firmware keeps only the trail of object ids to the
folder listed last and the page of it listed last (ids, URLs, each entry's index in the server's order). A typed path
(`net ls`) that goes further than one level below the trail is followed one level at a time: `Trail::enter` moves up to
the folder both paths share and answers `Step::ListFirst` while the next name needs its folder listed; the firmware
lists that folder's **first page** and asks again (at most `DEPTH_MAX` + 1 listings). So any folder is reached from
anywhere, as long as each name on the way is in the first page of its folder. A name that isn't there is reported with
its place (`Trail::write_not_found`, on the console and as the menu's error): `net: "Jazz" isn't in /NAS/Music`;
`… isn't in the first 128 entries of /NAS/Music` when the listing was one full page; `… isn't in entries 129-256 of …`
when a later page was the one listed; `"x.mp3" in /NAS/Music is a track, not a folder`; `"Jazz" isn't a folder:
/Internet radio has only stations`. A track asked for from a folder that isn't the one listed last: `not in the folder
listed last: list its folder first`.

**The next track.** A server's track that ends by itself is followed by the next track of its folder **in the server's
order**: the first playable item after its index, asked for by index (`Browse` from index + 1), whatever page the menu shows. It
looks at most 2 × 128 entries ahead (folders and other files are skipped), then stops (`the end of the folder`).

**Pages.** A server folder is shown 128 entries a page in the server's own order. The menu doesn't sort *Network*
lists: a server's order means something, as in *Recently Added*, and it is the order the next track follows. The menu
asks for an index window (`Action::NetPage { start, count, from_end }`; `NetList` is `start` 0, `count` 128): Down past
a page's end, the entries after the last one shown; Up past its first, the 128 (or fewer) before the first; Home,
index 0; End, the last 128 by `TotalMatches` (no End when the server gave 0). The Wi-Fi task reads the window with
`Browse`'s `StartingIndex` and `RequestedCount`, 32 a request (`net::browse::PageFetch`), and tells the menu
`NetPage { first, total, more, hidden }`. Robustness:

- `TotalMatches` 0 ("not known", allowed) or proven wrong by the answers is not trusted: a page goes on while
  answers come full or the total says more, and the folder ends at the first short answer that the total doesn't
  contradict, or an empty one. A too-big total costs one empty request; a page asked past the end is empty (`(nothing
  here)`, Up goes back). The menu's `total` is the true end once it is seen.
- A server that ignores `StartingIndex` answers from its first entry again; the first entry's fingerprint (FNV-1a of
  the folder's and the entry's object ids, `PageFetch::head`, kept from the answer from index 0) gives it away. Its
  answer is then read by places: what one answer brings is paged normally (all of it, for a server that also ignores
  `RequestedCount`), and nothing is shown twice; what it never sends is `(more not shown)`, with no page to turn to.
- Bounded: ≤ 128 entries and ≤ 16 requests a page (a server that answers a few at a time gives a shorter page, and
  the next page goes on after it); a page whose ids and URLs fill the 8 KB arena ends there too. The first `Browse`'s
  wait (30 s) and its one retry are per request.
- *Long URLs:* pages come out short when the ids and URLs fill the arena (~34 entries of 240-byte URLs), and both
  walks stay exact. **Forwards**, a page is one run of the server's order: once an entry hasn't fit, none after it in
  the same answer is kept (`Dir::push`), and the next page starts after the last one kept (even when the folder's end
  was read: `more` then says so). **Backwards and End** (`from_end`: the page must end where it was asked to, just
  before the page shown or at the folder's end), the Wi-Fi task keeps the window's *last* entries
  (`Dir::set_keep_last`: what doesn't fit drops the first ones kept) and reports where they really start
  (`NetPage::first`); the menu's next Up asks for the 128 before that. A request that fails part way and is asked
  again is taken out by index (`Dir::drop_from`), not by count. Limit: with a server that answers fewer than 8 entries
  a request, a page back runs out of its 16 requests before it reaches its end; that page then starts at the window's
  start, and the entries after it are reached forwards only.

**An empty top.** The top (`/`) lists *Internet radio* whenever there are stations (joined or not, server or not), so
it is empty only without stations. Then, instead of `(nothing here)`, it says why, the first that holds
(`ui::menu::NetState::reason`; the Wi-Fi task fills `NetState` in: the chip, `wifi.ssid` of the settings in use, the
link and the last join's error; never the password):

| Reason | 80 × 30 | 21 × 8 (LCD) |
|---|---|---|
| no network chip (Plus 2, `net = none`) | `No Wi-Fi on this board` | `No Wi-Fi on board` |
| no `wifi.ssid` | `Wi-Fi not set up:` / `config set wifi.ssid NAME` / `config set wifi.password PW` / `config save, wifi join` | `No Wi-Fi set up:` / `config set wifi.ssid` / `+ wifi.password` / `config save` / `then wifi join` |
| set, not joined (or the join failed) | `Wi-Fi not joined: wifi join` (+ `(last try: <error>)`) | `Not joined to Wi-Fi:` / `wifi join` (+ the error, cut with `~`) |
| joining | `Joining <ssid>...` (also instead of `Asking the network...` while the top is listed) | the same, cut with `~` |
| joined, no server, no station | `No media servers found, no radio stations:` / `config set radio.1 URL NAME` | `No servers/stations` / `config set radio.1` / `URL NAME` |

A folder below the top that is empty says `(nothing here)`. The SSID's bytes outside printable ASCII show as `?`. While
the empty top shows, a join that works (`wifi join`) or stations set (`config set radio.N`) list it again
(`Menu::net_relist`), so the servers and the radio folder appear without leaving it.

**Stations:** those of the settings, in their order, then the built-in ones (`net/stations.rs`, `BUILT_IN`) whose
address isn't among them; without TLS the built-in ones with an `https://` address are left out. The menu lists the radio
folder when there are stations in the settings or the board is joined: else it is empty and says how to join.

**Console and keys.** `play http://…`; `radio` (the stations, numbered), `radio <n|name>`; `net` (search, list the
top), `net ls <path> [@n]` (the page from entry n; the line after a page says where the next starts),
`net play <path>`, `net next`, `net stats`; `stop` as for files. `wifi [status|scan|join [SSID PASSWORD]|off]`. Space
plays the last track or station again. The status line shows *Network* and the station's ICY `StreamTitle` (else the
station or track name).

**Memory.** PSRAM: 68 KB at `NET_AT` (§14.7): the ring, the Wi-Fi task's `Room` (parsers, 8 KB description buffer, the
page listed last: 128 names, 8 KB of ids and URLs; 8 servers) and the Wi-Fi task's network future (`InPsram`, so it
isn't in SRAM). The parsers run on the PSRAM's big stack (their inlined frames reach ~4.7 KB). SRAM: ~0.4 KB (the
ring's counters, the request slot, the URL).

### 15.9 Board and pack detection (BRD-1)

One UF2 runs on the Fruit Jam, the Pico Plus 2 and the Pico Plus 2 W. The decisions are in `synth-core/src/board.rs`
(tested on the PC); the firmware takes the readings (`firmware/src/boards/probe.rs`, `boards/auto.rs`).

At start-up, before any pin is driven as an output, the firmware fills a `board::Probes` and calls
`board::decide(settings.board, settings.packs, &probes)`. It gives the `Board` (`FruitJam`, `PicoPlus2`, `PicoPlus2W`,
`Unknown`), the packs (`audio`, `gfx`), and for each how (`Override`, `Probed`: the probes agree, `Guessed`: a rule
chose) and why (`BoardWhy`, `PackWhy`, with console text). `Detection`'s `Display` is the banner's line. With `board`
set the pulls and the codec are still probed (the guard below needs them), the CYW43 only if the guard refuses the
override; with `packs` set the pack probes are skipped.

**Probe sequence** (each step only reads, drives open drain, or drives a pin briefly that is safe on every board):

1. **Pulls** on GPIO45, GPIO1 (USB host D+), GPIO2 (D−), pad pulls off for the reads (erratum E9): driven low
   (2 mA) for ~2 µs, released, read after `PULL_SETTLE_US` (10 µs); then **pulled up by the pad's own pull-up**
   for 20 µs (never driven high: a held BOOT button or a line held low is never shorted), the pull-up off, read after
   10 µs; `Pull::from_reads(after_low, after_high)`: high/high `Up`, low/low `Down`, low/high `Floating`, high/low
   `Contradictory`. On a Plus 2, GPIO45's BOOT button **also pulls the flash's chip select through a diode**
   (HARDWARE.md), so GPIO45 low may select the flash: the low pulse runs from SRAM
   (`.ram_text.board_probe_low_pulse`) with interrupts masked, core 1 not started and no DMA running, so nothing
   reads the flash meanwhile (a chip select without clocks does nothing).
2. **Codec**, if `ask_codec_for` (unless the pulls say Plus 2: GPIO45 `Up` and GPIO1/2 both `Floating`; always when
   `board` is set. On a Pico GP20/21 are free or the GFX Pack's LCD DC/RESET inputs, which its driver resets again):
   I2C0 on GPIO20/21, open drain with the pads' pull-ups, 100 kHz.
   - First a **bus recovery** (`probe::free_i2c`, NXP UM10204 §3.1.16): GPIO20/21 as SIO open drain (driven low or
     released to the pads' pull-ups, never driven high); if SDA reads low, SCL is clocked (25 µs half periods, a
     stretched SCL waited for up to 1 ms) up to 9 times until SDA is released, then a STOP. A reset in the middle of a
     codec transfer (the jack task polls it) can leave the TLV320 driving SDA low, and it would then stay silent.
   - Then a **one-byte read** from 0x18 (a read changes no device's state; a zero-length write isn't possible on this
     I2C block); `codec_ack = Some(acked)`. A read that isn't acknowledged is tried once more, after another recovery.
   - `i2c_freed` (0 bus idle, 1–9 clocks, `I2C_STUCK` 255) and `codec_reads` (1–2) go into the probes line (`codec
     answered at 0x18 (SDA was held low: freed after 3 clocks)`, `codec silent (2 reads)`).
   - **2b. Codec reset**, only if `ask_codec_reset_for(settings.board, &p)`: `board` is `auto`, GPIO1 **and** GPIO2
     both read `Down` (the Fruit Jam's USB host pull-downs; a Pico's GP1/GP2 float) and the codec stayed silent. After
     some power-ups the codec doesn't come out of reset by itself. `probe::codec_after_reset` does the Fruit Jam's own
     start-up sequence: **GPIO46** (the ESP32-C6's chip select) driven high first (nina-fw reads it at start-up and
     starts Bluetooth if it is low), then **GPIO22** (the codec's and the ESP32-C6's shared reset) driven low 10 ms,
     high, 10 ms (the TLV320 needs 1 ms after its reset), then the codec is asked again as above.
     `codec_after_reset` and `codec_ack` take the answer; the probes line reads `codec silent (2 reads), answered
     after a reset (GPIO22)` (or `…, also after a reset (GPIO22)`). Answered: the board is the Fruit Jam (`probed`),
     and GPIO22 and GPIO46 stay driven high until its `Board::new` takes them. Still silent: both pins are released
     and the board is unknown. GPIO22 is never touched without both pull-downs (on a Pico it is the Audio Pack's MUTE
     and the GFX Pack's button E) nor with a `board` override (the Fruit Jam's start-up resets the codec itself).
3. **CYW43**, if `ask_cyw43_for` (GPIO45 `Up`, GPIO1/2 **both `Floating`**, no codec ACK; with `board` set only when
   the guard refused it): WL_ON GPIO23 low 20 ms, high, 250 ms (as the `cyw43` driver), then the test register read
   through `cyw43-pio`'s `PioSpi` (PIO1 SM0, DMA 1, DATA 24, CS 25, CLK 29) until it answers, at most
   `CYW43_TEST_READS` (50) times 1 ms apart; `cyw43_test = Some(value)` as the driver's `read32_swapped` gives it (the
   last read), `cyw43_reads` how many. The read must go through the trait method `SpiBusCyw43::cmd_read`, which lowers
   CS; `PioSpi`'s inherent `cmd_read` (same signature, chosen by a plain method call) leaves CS high, and the chip
   never answers. Then WL_ON low, PIO1's state machines off and the pins released (a W's driver powers the chip again
   itself). On the Fruit Jam GPIO23 is the codec's and the ESP32-C6's interrupt line, driven by them: its USB pulls or
   its codec keep `ask_cyw43` false even if GPIO45 misreads as pulled up.
4. `detect_board` → if the board is a Pico (`Board::is_pico`) and `packs` is `auto`:
   - **GP22** pull as step 1 (the low pulse only mutes the silent DAC; never driven high, never left driven: on an
     Omnibus it is also the GFX Pack's button E to ground) → `gp22`;
   - **GP6, GP7, GP8** each: drive low ≥ 1 ms (empty a 10 nF capacitor), release with the internal pull-up on, time
     until it reads high, up to `GFX_TIMEOUT_US` (5 ms) → `Rise::Us(t)` or `Rise::Timeout`.
5. `decide(…)`, and the drivers for the result start.

Every probed pin ends **not driven, an input with no pull, pad not isolated, function `NULL`** (`probe::release`)
before the board's `Board::new` takes it (except GPIO22 and GPIO46 after step 2b found the codec).

**Board rules**, in order:

| Readings | Board | How |
|---|---|---|
| codec ACK at 0x18 | Fruit Jam | probed if the USB lines are pulled and GPIO45 isn't pulled up, else guessed (**the codec wins**) |
| CYW43 test = 0xFEEDBEAD or 0xBEADFEED (16-bit swapped) | Plus 2 W | probed with GPIO45 up and GPIO1/2 both floating, else guessed |
| USB pulls and GPIO45 up | Unknown (conflict) | |
| GPIO45 up, GPIO1/2 both floating | Plus 2 | probed |
| GPIO45 up, GPIO1/2 not both floating (one pulled, unclear, not read) | Unknown (`UsbNotFloating`) | |
| USB pulls, codec not asked | Fruit Jam | guessed |
| USB pulls, codec silent | Unknown (`UsbPullsNoCodec`) | |
| nothing | Unknown | |

"USB pulls" = **both** GPIO1 and GPIO2 read `Up` or `Down` (either direction, because the CH334F hub's own D+ pull-up
may beat the host's 15 k pull-down). GPIO45 `Down` or anything but `Up` is not the Plus 2's sign.

**Pack rules** (only on a Pico board; the Fruit Jam and Unknown have none, whatever `packs` says):

- **Audio Pack** from GP22: `Up` (the MUTE 10 k pull-up) present, probed; `Floating` absent, probed; `Down`
  (button E held), `NotRead` or `Contradictory` present, guessed (every Pico target needs it, and its I2S pins GP9–11
  drive nothing else there).
- **GFX Pack** from GP6–8: a rise of ≥ `GFX_SLOW_US` (50 µs) or a timeout is slow. A GFX Pack's 10 nF gives about
  480 µs, a bare pin ~1 µs. 3 slow: present, probed; 3 fast: absent, probed; more slow than fast: present, guessed;
  otherwise (more fast, a tie, nothing measured) absent, guessed (absent drives no LCD or backlight pins).

**The override.** The card can't be read before a board is chosen (its pins are another board's), so the override
comes from the **settings in flash** (§15.7): `main` reads their `board` and `packs` (only those keys,
`config::read_overrides`) before the probes and passes them to `Board::detect`, on every board. When the Fruit Jam's SD
task reads the card's file it prints `settings.warning` and says if the card's `board`/`packs` disagree with the
detection (and how to set the flash's). The banner reads `board pico-plus2-w (set in the flash settings (config))`.

An override that strong evidence contradicts is refused (`board::refusal`), because starting one board's drivers on
another drives that board's pins (a Pico's WL_ON on GPIO23 is the Fruit Jam's codec and ESP32-C6 interrupt line; GP22
its shared reset; the Fruit Jam's DVI, SD and reset pins are the packs' on a Pico):

| Override | Refused when | Reason (`RefuseWhy`) |
|---|---|---|
| `pico-plus2` or `pico-plus2-w` | the codec answered at 0x18 | `CodecAnswered`: only the Fruit Jam has it |
| `fruitjam` | GPIO45 `Up`, GPIO1/2 both `Floating`, and no codec ACK | `Plus2Signs`: the Plus 2's pulls |

Anything weaker (the codec silent or not asked, unclear pulls, one board's signs but not both of the Plus 2's)
leaves the override in force: it is for wrong guesses. On a refusal the probes decide, `Detection::refused` holds what
was asked and why, and the banner, `version` and `config show` print `WARNING: the settings in flash say board …,
refused: …; running as …`.

**An unknown board** starts only USB (the console) and says, every 10 s, what was found, the raw readings and to flash
the board's own UF2. For USB pulls with a silent codec, most likely a Fruit Jam whose codec is stuck, it adds
`BoardWhy::advice`: power off and on, or flash `out/pico2plus-synth-fruitjam.uf2` (it resets the codec), and as a last
resort `config set board fruitjam`, `config save` on that UF2 (the guard allows it: no Plus 2 signs). Reaching this
console counts as a **successful start** for the crash guard (§14.7): `crash::start_watchdog_core0_only` ends the
start-up watchdog (`STARTUP_WATCHDOG_US`, ~16.8 s) and feeds the normal 3 s watchdog while core 0's console task calls
`crash::alive` (no core 1 to watch), with the USB guard on. A hang before either start still counts as an early crash.

**Diagnosis.** `version` prints the detection line and the raw readings (`Probes`' `Display`: `probes: GPIO45 up,
GPIO1 floating, GPIO2 floating; codec not asked; CYW43 0xFEEDBEAD (1 read); GP22 up; GP6-8 480 us, …`).

## 16. Drum machines (DRM-1 … DRM-8; D-27)

A *Drum machine* source: a kit of samples (from the card, or built in) played by step patterns from banks, chained,
with tempo and swing from the menu, edited on a grid with the screen and the USB keyboard, and played live from MIDI
or the computer keyboard. There is no TB-303 mode.

### 16.1 Overview

| Piece | Where | Reuses |
|---|---|---|
| WAV reader (`kit/wav.rs`) | synth-core, no heap | — |
| Name → role mapping, kit maps (`kit/map.rs`) | synth-core | `config.rs`'s JSON reader |
| Kit → SF2 image (`kit/image.rs`), fitting it (`kit/load.rs`) | synth-core | the image `sf2::subset` builds: a plain SF2 that `Font::parse` reads |
| Pattern banks (`kit/bank.rs`) | synth-core | `seq::Pattern` (§13.5), unchanged |
| Cues, live routing, the generator's kit (`kit/play.rs`) | synth-core | — |
| Grid editor, Pads (`ui/drumgrid.rs`) | synth-core logic and drawing | `ui/text.rs`, `ui/keys.rs`, the menu (§14.4) |
| Playback (`app/drums.rs`) | board: a sequencer and the SF2 synth on core 0 | the *Generator (SoundFont)* path |
| `synth-host kits`, `synth-host render --kit` | host | the testkit, `analyze` |

**A sample kit is played as a SoundFont.** The loader reads the kit's WAVs and writes, into the PSRAM font area, a
one-preset percussion font (bank 128, program 0): one instrument zone per key, the sample's own rate as its
`sampleRate` (the SF2 synth resamples), `exclusiveClass` 1 on the hats (the choke), pan and level from the map.
So the SF2 synth, its voices, the overlay (D-26) and live MIDI through a font work unchanged, and anything that
plays GM drums on channel 10 (a keyboard, the generator's drum part) plays the kit.

### 16.2 Roles (the instrument rows)

A kit fills up to 21 **roles**, each with a fixed GM drum key. Patterns name roles, never keys or files, so any
pattern plays on any kit; a role the kit lacks is silent (the grid shows it greyed).

| Role | Key | Role | Key | Role | Key | Role | Key |
|---|---|---|---|---|---|---|---|
| `kick` | 36 | `hat_c` | 42 | `tom_lo` | 45 | `cowbell` | 56 |
| `kick2` | 35 | `hat_p` | 44 | `tom_mid` | 47 | `clave` | 75 |
| `snare` | 38 | `hat_o` | 46 | `tom_hi` | 50 | `shaker` | 70 (cabasa, maracas) |
| `snare2` | 40 | `crash` | 49 | `conga_hi` | 62 | `tamb` | 54 |
| `rim` | 37 | `ride` | 51 | `conga_lo` | 64 | `perc` | 67 (agogo, block, bongo, anything else) |
| `clap` | 39 | | | | | | |

Their order (`Role::ALL`) is kick, kick2, snare, snare2, rim, clap, hat_c, hat_p, hat_o, crash, ride, tom_lo,
tom_mid, tom_hi, conga_hi, conga_lo, cowbell, clave, shaker, tamb, perc. Choke group: `hat_c`, `hat_p` and `hat_o`
(exclusive class 1). The modelled kits (§16.7) use the drum engine's own note map (§13.4.1), which agrees on every key
above that it plays.

### 16.3 Kits on the card

- **Where:** `/synth/kits/`. A kit's WAVs are in a **folder** there, or in a **folder inside a `.zip`** there (read in
  place through `fs/archive.rs`, §14.10, so a pack such as *IV Vintage Drum Machines*, 348 MB, 6,153 WAVs, ~200
  machines, goes onto the card as it is).
- **Maps:** `/synth/kits/maps/<kit name>.json`, one per kit, written by `synth-host kits` on the PC and editable by
  hand. The file name is the kit's name on the board. The board lists kits from the maps and the folders (fast: no scan
  of a 6,000-entry zip).
- **A folder of WAVs with no map** is still a kit: `/synth/kits/<kit>/`, its WAVs and those of its subfolders, mapped
  by name (§16.4) when it is loaded. Names starting with `.` or `_` and folders with `loop` in the name are skipped;
  at most 400 WAVs.

```json
{ "name": "Oberheim DMX",
  "source": "IV VINTAGE DRUM MACHINES.zip",
  "folder": "IV VINTAGE DRUM MACHINES/Vintage Drum Machines/Oberheim DMX",
  "roles": { "kick": "DMXKick01.wav", "snare": "DMXSnare01.wav", "hat_c": "DMXHat_C.wav",
             "hat_o": "DMXHat_O.wav", "clap": "DMXClap.wav", "crash": "DMXCrash.wav" },
  "alts":  { "kick": ["DMXKick02.wav", "Bassdrum-01.wav"] },
  "level": { "kick": 0.0, "hat_c": -3.0 },
  "pan":   { "hat_c": -0.2 },
  "tune":  { "tom_lo": -2 } }
```

- `source` is the zip's file name in `/synth/kits/`, and `folder` the path inside it. With no `source`, `folder` is a
  folder in `/synth/kits/` (the layout that `synth-host kits` and `dev/get-kits.sh` write).
- `roles` paths are relative to `folder` (subfolders allowed: `"Bassdrums/LinnKick01.wav"`). `level` in dB (−24..+6; a
  positive level plays at 0 dB, §16.5), `pan` −1..1, `tune` in whole semitones (−24..24).
- `alts` are the other candidates for a role, for editing the map by hand; only the chosen file is loaded.
- Unknown keys and roles are skipped, the last duplicate wins, `null` = empty. An out-of-range level, pan or tune, or a
  fractional tune, is an error (as in `config.rs`). The writer clamps, writes NaN as 0, and leaves out empty roles and
  zero values.

### 16.4 Mapping by name (`kit/map.rs`)

Packs name hits inconsistently (`Bassdrum-01.wav`, `DMXKick01.wav`, `LinnHat_C.wav`, `Hat Closed-02.wav`; some
machines are two sets merged in one folder; some keep hits in category subfolders such as `Bassdrums/`, `Cymbals/`).
The API is `KitMap::map_by_name(machine, files)`, `parse_into(json)`, `write_json(buf)`. Matching is by whole tokens,
ignoring ASCII case, on the file name without its extension:

1. **Tokens:** split at spaces, `-`, `_`, `.`, letter/digit changes, lower→Upper and before the last capital of a run
   (`DMXKick01` → `DMX Kick 01`). The machine name's words are removed **only from the start** of a name; removing one
   makes it "prefixed". The number is the last all-digit token left (none = 0).
2. **Keyword table**, first match wins, most specific first: `pedal`/`hat p`/`hhp` → `hat_p`; `open`/`hat o`/`oh`/`ohh`
   → `hat_o`; `closed`/`hat c`/`ch`/`chh`/`hat`/`hh` → `hat_c` (`hat` alone = closed); `kick`/`bassdrum`/`bass
   drum`/`bd` → `kick`; `rim`/`rimshot`/`side`/`sidestick`/`rs` → `rim`; `snare`/`snaredrum`/`sd` → `snare`;
   `clap`/`cp` → `clap`; `crash`/`cymbal`/`cy` → `crash`; `ride` → `ride`; `tom` + `hi`/`high`/`h` → `tom_hi`, +
   `mid`/`m` → `tom_mid`, + `lo`/`low`/`l`/`floor` → `tom_lo`; `agogo` → `perc`; `cowbell`/`cowbel`/`cow`/`bell`/`cb` →
   `cowbell`; `clave`/`claves`/`cl` → `clave`; `cabasa`/`shaker`/`maracas`/`shk` → `shaker`;
   `tamb`/`tambourine`/`tamborine` → `tamb`; `conga` + hi/lo → `conga_hi`/`conga_lo`; `block`, `bongo`,
   `triangle`, `timbale`/`timb`, `percussion`, `perc` → `perc`.
3. **Folder fallback**, only when the name matches nothing: the last folder's name, a final `s` dropped
   (`Bassdrums/01.wav` → `kick`).
4. **Order of the candidates** in a role: files for a single role first, then prefixed names before generic ones, then
   plain before **variant**, then the lowest number, then input order. A name is a variant when a token left after the
   machine's words is `od`, `overdrive`, `dist`, `distorted`, `gated`, `reverse`, `reversed` or `fx`. So the 606's
   plain hits beat its `_OD` ones, and a machine's own variant still beats a generic plain name. The first candidate is
   the role's sample, the rest go to `alts`.
5. **Families** `[kick, kick2]`, `[snare, snare2]`, `[tom_hi, tom_mid, tom_lo]`, `[conga_hi, conga_lo]`: a file takes
   the family's first empty role (named toms win their slot), so toms named only by number (`Tom-01` … `Tom-04`) spread
   from high to low. Leftovers are alternates of the family's first role.
6. Unmatched files are listed in the map under `"unmapped"`.

Limits: names 48 bytes, paths 128, file names 48, 4 alternates a role, 32 unmapped, 640 files (more are dropped
silently). `map_by_name` needs ~5 KB of stack (on the board it runs on the PSRAM's big stack, as the card code does).
`config.rs`'s `as_f32` can be one bit off for 8–9 digit numbers.

Names that mapping by name can't place, left to per-kit maps: SP-12 `Hhopen1`, SDS-V `sds5_misc`, the 606's `Cymb`,
Simmons `SDTom…`, R-5 `Ride Bell Cymbal`, tuned bells. `synth-host kits` prints a table per kit (roles filled,
unmapped count), so mapping mistakes are seen on the PC.

### 16.5 WAVs and the kit image

**WAV reader** (`kit/wav.rs`): RIFF/WAVE, `fmt ` PCM 8/16/24-bit and IEEE float 32, mono or stereo,
`WAVE_FORMAT_EXTENSIBLE` with those; any rate 8–96 kHz. Out: mono `i16`, streaming (the caller feeds bytes in pieces,
as from a zip's inflater). Errors, not panics, on anything else.

- `WavReader::feed(input, out) -> Progress { consumed, written }`, `format()` (rate, channels, bits, float, frames)
  once the `data` header is read, `finish()`.
- A `data` size of 0xFFFFFFFF (streamed) is `Unsupported`; 0 is a valid empty file; a part frame at the end is
  dropped. Other chunks are skipped and everything after the first `data` chunk is ignored. RIFF size and block-align
  are ignored (frame = channels × bits / 8). PCM 32-bit, float 64 and more than 2 channels are `Unsupported`.
- 8-bit: (x − 128)·256. 24-bit keeps its top two bytes. Float is clipped to ±1, ×32767, truncated (NaN → 0). Stereo is
  summed with −3 dB per side: `((L + R)·23170) >> 15`, clamped.
- Errors stick; `Truncated` comes only from `finish`.

**Image** (`kit/image.rs`): RIFF `sfbk` with `INFO`, `sdta/smpl` (the samples one after another, each followed by the
SF2's 46 zero samples), `pdta` (one preset `Kit`, bank 128, one instrument, one zone per filled role: key range = the
role's key, `sampleModes` 0, `exclusiveClass`, `pan`, `initialAttenuation` from `level`, `coarseTune` from `tune`, root
key = the role's key). It is written sample by sample, with no whole-file buffer. The parsed image plays every role at
its key at the WAV's own pitch.

- `KitImage::begin(out, name)`, then per role `start_sample(role, rate, level_db, pan, tune)`, `push(&[i16])`…,
  `end_sample()` (or `cancel_sample()` when a WAV fails part-way), then `finish() -> len`.
- Level is attenuation only (0..=240 cB, i.e. 0 to −24 dB; a positive level plays at 0 dB; NaN = 0 dB). Pan is rounded
  to −500..500 (NaN = centre), tune is whole semitones ±24.
- Errors: `TooSmall`, `RoleTwice`, `BadRate`, `Order`, `EmptySample`, `NoSamples`. Instrument `Kit`, samples named by
  role, INAM ≤ 63 bytes, zones in push order.
- The SF2 synth chokes exclusive classes within a channel only, which is fine: kits play on channel 10.

**Fitting** (`kit/load.rs`): a kit has room for **2 MB** of samples (a typical kit is 0.1–1.5 MB as mono 16-bit).
The fit is planned from the WAV files' sizes as if they were 16-bit mono (an upper bound for stereo and 24-bit files),
and the first that fits is taken:

1. as they are;
2. every sample over 2 s (at ≤ 48 kHz) cut there with a 20 ms linear fade;
3. also halved in rate once (`sf2::subset::Halver`, never below 8 kHz);
4. halved twice;
5. else refused (`too big for the 2 MB kit room`).

A file that the estimate misjudges makes the image too small while it is written; it is then written again with the
next fit.

### 16.6 Patterns, banks and chains

A machine pattern **is** a `seq::Pattern` (§13.5.1) with one `Track` per role used (≤ 12), each on part 0
(`PART_DRUMS`, sent as channel 10), `note` = the role's key. The player needs nothing new: accent (flag bit 2, +20
velocity), probability, ratchet (bits 0–1: 2 hits = flam-like double), micro-timing and swing are the sequencer's.

**Banks** are JSON files: `/synth/patterns/*.json` on the card, the User bank in flash (§16.8), and the factory bank
built into the firmware. At most 48 KB of text and 255 patterns. One string per role:

```json
{ "name": "Factory",
  "patterns": [
    { "name": "House 1", "bpm": 124, "swing": 54, "steps": 16, "div": "16",
      "kit": "Roland TR-909",
      "rows": { "kick":  "x...x...x...x...",
                "clap":  "....x.......x...",
                "hat_c": "x.x.x.x.x.x.x.x.",
                "hat_o": "..x...x...x...x." } } ],
  "chains": [ { "name": "Jam", "seq": "1 1 1 2 x4" } ] }
```

| Step | Means |
|---|---|
| `.` | rest |
| `x` | hit: velocity 100, gate 2 (the generator's drum gate) |
| `X` | accent: the same plus the accent flag (the player adds the 20) |
| `o` | soft: velocity 60 |
| `2` `3` `4` | ratchet with that many hits |
| `?` | a hit at 50 % probability |
| `-` | tie: a rest with the TIE flag (plays nothing; for long cymbals, where the length matters to the reader) |

- `steps` 1–64 (default 16), `div` `8`/`16`/`32`/`16t`. Short rows are padded with rests; long rows are an error. The
  length must split into 1–4 equal bars of whole sixteenths (`length_of`), so `16t` needs a multiple of 3 steps, `8` at
  most 32, and e.g. 17 or 19 sixteenths are refused.
- `bpm` 0 (keep the tempo) or 20–300 (fractions kept to 0.01); `swing` 0 (keep) or 50–75 whole %.
- `kit` names the kit that the pattern was made for. It is information only: the current kit plays every pattern.
- `"detail": { "kick": [[step, vel, prob, offset], …] }` (optional) holds what the characters can't: step 1-based,
  velocity 1–127, probability 0–100, offset −127..127, on hits only.
- Names ≤ 40 bytes; keys in any order; unknown keys skipped. Errors carry line and column (a bad step points at its
  character).
- **Chains** (`seq`): pattern numbers (1-based); `xN` (N 1–64) plays the item before it N times in all; ≤ 64 entries.
  A chain plays on in a loop.
- The writer (`write_pattern`) writes one pattern object. Accent with ratchet, gates, chords and locks can't be
  expressed in rows and are lost on writing.

**Factory bank:** `patterns/factory/factory.json`. `make-assets` checks every pattern and chain and copies it byte for
byte to `firmware/assets/drums.json` (a test keeps it current). 34 patterns of our own writing, none copied from
published ones: House 1–3 (122–126 BPM, swing 54–58), Techno 1–3 (128–134), Electro 1–2 (118–126), Miami bass 1–2
(128–132, 2 bars), Hip-hop 1–3 (84–94, swing 58–66), Breakbeat 1–2, Garage (2-step, 4x4 skip; swing 60–62), Drum & bass
1–2 (172–174, 2 bars), Synth-pop 1–2, Italo 1–2, New wave 1–2 (138–148), Funk 1–2 (swing 56–60), Bossa (div 8, 2 bars),
Afro 6/8 and 6/8 Ballad (div 8, 12 steps = 2 bars of 6/8), and Fill 1–4 (snare roll, toms, clap build, stop; bpm and
swing 0 = keep). Rules: every pattern's first hit has a kick; ≤ 7 rows; core rows use kick, snare, clap, rim, hat_c,
hat_o, crash, ride, toms, with percussion where the genre wants it. Chains: *House set*, *Techno set*, *Electro set*,
*Breaks set* (7–8 items with fills).

### 16.7 Modelled kits (no card needed)

Four factory patches for the drum engine (§13.4), voiced towards classic machines: `034-drum-808-style`,
`035-drum-909-style`, `036-drum-606-style`, `037-drum-cr78-style`. They are named for the character only; trademarks
are not used as product names. They use three instruments of `engine/drum.rs`: `cowbell` (two square oscillators,
540/800 Hz, through a band-pass), `clave`/`rim` (a short high resonant ping) and `cymbal`/ride (six-square metal as the
hats, longer, band-passed lower). All have `drum.map` = `gm` (§13.4.1: cowbell 56, clave 75, rim 37, crash 49/57, ride
51/59); params 643–661 (§13.4.3). The default `classic` map leaves patch 033 and the generator as they are.

They are played as patches (MIDI, or `synth-host render --patch`). Offering them on the drum machine's Kit row (DRM-7):
Not in 1.0.

### 16.8 Source, menu and controls

**The source** *Drum machine* is the last one in §14.4's list. Its rows:

```
 pico2plus-synth                                                   Drum machine

   Source             Drum machine
 > Kit                *Linn LinnDrum (Enter loads)
   Bank               Factory
   Pattern            1/34  House 1
   Chain              off
   Tempo              124 BPM
   Swing              54 %
   Edit...                                                                  grid
   Pads...                                                                  keys
   Play a file...     /synth
   SoundFont...       TimGM6mb.sf2
   Stop                                                                    Space
   Settings...
   Eject the card
```

- **Kit** and **Bank** are spinners: Left/Right show the next or previous one and Enter loads it. The row marks what is
  shown but not loaded, and the help line says how to load it (§14.4 "Help line"). Kits: the built-in ones of a
  `--sounds` image first (§16.14), then the card's by name; letters jump. Banks: `Factory`, `User` if one is saved, then
  `/synth/patterns/*.json`. With the GFX Pack's buttons B long shows the next, A long the previous and C loads (§15.5).
- **Pattern** and **Chain** (`off` or one of the bank's) step by one and wrap. **Tempo** 60–200 (Left/Right 5, Shift
  1), **Swing** 50–75 %.
- **Edit...** opens the grid (§16.9) on the playing pattern, and starts the drum machine if it is stopped. **Pads...**
  lets the keyboard play the kit (§16.13).

**Starting it** (the menu, `dm start`, `start.source` = `drums`) stops any generator (engines, font, SID) at once, as
`stop` does, and then any file or stream, even with no kit loaded yet. The drum machine and the generator never play
together: `gen` stops the drum machine. Loading a kit or a bank also stops the generator before any file, never the
other way round (ending the font's player first would let the generator go on with the engines). A start whose
`SD_CMD` a Kit or Bank step replaced is done before that step (`drums::START_PENDING`).

**The Fruit Jam's buttons** while it plays (§15.5): button 2 = next pattern, button 3 = fill (the bank's next `Fill…`,
once, cycling through them), button 1 held = stop.

**Stop keeps the pads:** `dm stop` (button 1 held) stops the patterns and leaves the player up, so live pads still play
the kit (`dm`: `stopped, the pads play the kit`). `dm start` starts the patterns again (with the cue's next pattern). A
second `dm stop`, the menu's *Stop*, `stop` or another source ends the player. A kit loaded meanwhile is taken at once.

**Settings** (`/synth.json`, §15.7): `"drums": { "kit": "Oberheim DMX", "bank": "User" }` are loaded at the first
start, and `"start": { "source": "drums" }` starts the drum machine at power-up. `bank` is `User` or a `.json` on the
card.

**Console:**

| Command | Does |
|---|---|
| `dm`, `dm status` | the status |
| `dm kit <name>`, `dm kits`, `dm map <kit>` | load a kit; list the kits; show a kit's roles |
| `dm bank <file>\|factory\|user` | load a bank; a bare name is in `/synth/patterns/` |
| `dm pat <n>`, `dm chain <n>\|off`, `dm next`, `dm fill` | choose what plays |
| `dm tempo <bpm>\|off`, `dm swing <%>\|off` | set them; `off` gives the patterns' own back |
| `dm start`, `dm stop` | the patterns |
| `dm edit`, `dm pads`, `dm save` | the grid, Pads mode, save the User bank |
| `gen kit [on\|off\|<name>]` | the engines' generator's drums on the kit (§16.12) |

**Loading a kit.** The zip's directory is walked once per load (stopping when every role is found) through an 8 KB
read-ahead. The WAVs are read in the zip's order from one opening of it, or, while the drum machine plays, inflated
16 KB at a time (`fs::archive`'s `extract_begin`/`extract_more`) with the player's ring refilled between.

- *In the PSRAM* the card bank's text is in the loading area's top 64 KB. A kit image ends just below it (on a Pico
  below the Wi-Fi buffers under it: `layout::kit_top()`, §14.7; 4 KB aligned), and each WAV is read whole into the room
  under the image first, then decoded into it.
- While the drum machine plays, a new kit goes below the one playing (`kit::load::place`) and is taken at the next
  downbeat (its voices stop).
- A SoundFont loaded whole that reaches into the kit's room is unloaded (as for the Ogg player). Other players load
  files over the loading area, so the kit image's and bank's checksums are checked at each start, and what was written
  over is read again from the card.

**The player** is the generator-through-a-font path: a sequencer of its own on core 0 (its block list and the drum
machine's state in the font generator's sequencer area) sends notes to the SF2 synth on channel 10. The PCM ring is 128
blocks (85 ms) ahead, 384 while a kit loads beside it; 32 and 64 blocks gave late blocks. The next pattern goes to the
sequencer when the playing one ends within two blocks, so a new pattern, chain or fill (`kit::play::Cue`) starts at the
end of the pattern playing and not at the bar line. Tempo and swing set in the menu or the console replace the
patterns' own from the next step. Under MIDI clock the range is 40–240 BPM.

**MIDI:** clock out and follow are the drum machine's sequencer's, as `clock on`/`follow on` say (core 1 publishes
`master.clock_out` and `master.clock_source`). While it plays, incoming clock goes to it and not to core 1, and
channel-10 note, controller and aftertouch messages play the kit live (program changes are dropped).

**Live pads.** Channel-10 notes don't go through the pattern's 128-block ring. A second SF2 synth on the same kit (8
voices; in the stream window's top 16 KB, above the archive workspace) plays them in core 0's software interrupt
`SWI_IRQ_0` (priority P3: below the doorbell, above thread mode), which the doorbell raises each time it moves blocks
into `PCM`.

- It renders only while a pad voice sounds, and adds its blocks into the ring up to 3 blocks past the next one `PCM`
  takes (`SF_LIVE_AHEAD`, 4, as `sf live`'s ring). After core 1 took a DMA buffer's 4 blocks at once the pads may be
  right at it; if `PCM` ever passes them they start again 2 past it.
- **Latency** is as `sf live`'s: a note waits ≤ 1 block for the interrupt, then ≤ 3 ring blocks + `PCM`'s 7 (≤ 7.3 ms),
  then core 1's DMA buffer (AUD-3, ~4 ms): ~11 ms from USB to the DAC.
- The sum is made from the ring's block outside a critical section and only the 1 KB write-back holds the doorbell off
  (≤ 25 µs), so `PCM` takes a block with or without the pads, never half.
- USB MIDI on channel 10 goes by `kit::play::live_route`: notes and poly aftertouch to the pads (a critical-section
  channel), controllers, channel pressure and pitch bend to both synths; `kit::play::LiveCursor` says which ring block
  is next.
- Rendering the pads in thread mode doesn't work: core 0's thread mode is often held for more than a block (about 1.2
  gaps a second in a sounding pad). Hence the interrupt.
- Exclusive classes (open/closed hi-hat) choke within each synth, not between the pattern and the pads.

**The User bank.** Ctrl+S in the grid or `dm save` saves the bank as the **User bank in the board's flash** (§9.3's
map), never to the card: cards are usually exFAT, which the firmware can only read. Saving the User bank replaces it.
Saving Factory or a card bank after editing makes it the User bank (`saved as User bank`); the factory bank and the
card's file are unchanged, and the Bank row shows `User` from then on. The drum machine's sound pauses during the save
(core 1 holds in its flash-safe loop, §3.6; ~50 ms per 4 KB sector: ~0.2 s for the 11 KB factory bank, ~0.7 s for 48
KB). `dm bank user` (and `"bank": "User"`) loads it. It survives power cycles and new firmware (UF2s don't reach the
store).

### 16.9 Grid editor (`ui/drumgrid.rs`)

The editing logic (cursor, edits, undo, the screen's cells) is in synth-core and tested on the PC: `Grid::key(Key,
Mods) -> Option<Action>` (as the menu) and `Grid::draw(&mut TextScreen, &Status)`. The firmware feeds keys and performs
the `Action`s: `Edited` → copy `pattern()` to the sequencer, transport, pattern switching, save, tempo, swing, tap. An
edit applies to the playing pattern from the sequencer's next step, and no event is lost or doubled across it. The
sequencer is ~85 ms ahead of what is heard.

```
 Oberheim DMX           House 1 (1/34)             124 BPM  swing 54%  > playing
          1   .   .   .   2   .   .   .   3   .   .   .   4   .   .   .
 kick     x   .   .   .   x   .   .   .   x   .   .   .   x   .   .   .
 kick2    .   .   .   .   .   .   .   .   .   .   .   .   .   .   .   .
 ...
 clap     .   .   .   .   x   .   .   .   .   .   .   .   x   .   .   .
 hat_c    o   .   .   .  [3]  .   .   .   o   .   .   .   o   .   .   o
 hat_p    .   .   .   .   .   .   .   .   .   .   .   .   .   .   .   .
 hat_o    .   .   x   .   .   .   x   .   .   .   x   .   .   .   x   .
 ...
 step 5 hat_c: vel 60  prob 100%  ratchet 3  offset 0        steps 16  /16
```

All 21 roles are always shown, in `Role::ALL` order. A role that the kit lacks is greyed. `[ ]` is the cursor, `M` or
`S` in column 0 a muted or solo row. Row 28 shows the keys (`Esc back  Ctrl+S save  Space start/stop  z undo  PgUp/PgDn
pattern  Ctrl+N new`) or a note. Row 29 describes the step under the cursor and shows the pattern's length and
division, and `REC` while recording. A role's first hit adds a track (refused at 12).

| Key | Does |
|---|---|
| Arrows | move the cursor (role rows × steps); Left/Right wrap. Tab / Shift+Tab: next / previous 16 steps |
| Enter, `x` | hit on/off; `X` (Shift+`x`): accent; `o`: soft |
| `1`–`9` | velocity (14 × n) |
| `p`, `r` | probability 100 → 75 → 50 → 25 %; ratchet 1–4 |
| `,` `.` `<` `>` | offset ∓ 4; offset ∓ 1 |
| Backspace, Delete | clear the step; with Shift: clear the row |
| Space | start / stop |
| `m`, `s` | mute / solo the row (not undone by `z`) |
| PageUp / PageDown | previous / next pattern (wraps) |
| Ctrl+N | new pattern: a copy of this one at the bank's end |
| Ctrl+C / Ctrl+V | copy / paste a pattern (this pattern keeps its name; not undone by `z`) |
| `[` `]` | tempo ∓ 1 (with Ctrl ∓ 5); `t` tap tempo (the mean of up to 4 intervals) |
| `{` `}` | swing ∓ 1 % |
| `+` (or `=`) `-` | the pattern's length: the next or previous length that `length_of` accepts (1–64) |
| `z` | undo (16 levels) |
| Ctrl+S | save the bank as the User bank (in flash, §16.8) |
| `R` (Shift+`r`) | record on/off (lower-case `r` is the ratchet) |
| `F1`–`F12` | hit the first 12 roles live; with Shift: accent |
| Escape | back to the menu; with unsaved edits it asks `save the bank as the User bank? y: save, n: not now, other keys: stay` |

Tempo and swing set here are kept with the pattern. Undo keeps small step/length records (a 128-record ring), not
whole copies (16 × 6.9 KB would be ~110 KB). Choosing a role's sample in the editor (its `alts` and the unmapped files):
Not in 1.0.

**Live row keys (DRM-8).** The editor takes every key while it is open, so F12 is row 12 (`tom_lo`) here and the menu
key elsewhere. F*n* plays `Role::ALL[n−1]` (kick, kick2, snare, snare2, rim, clap, hat_c, hat_p, hat_o, crash, ride,
tom_lo), whether or not the row has a track, at velocity 100 (Shift: 127). Keys don't repeat. A hit goes as a
channel-10 note straight to the live pads (§16.8: `drums::PADS_IN` → the pads' SF2 synth in `SWI_IRQ_0`), with no
note-off (the kit's one-shots end by themselves). It also plays with the patterns stopped, and it wakes a blanked
display without being lost.

**Record.** With record on, a hit is written by `Grid::record(role, pos, accent)` at `drumgrid::nearest_step`: the
pattern's position heard with the hit, rounded to the nearest step of its division (halfway rounds up; past the last
step's half it is step 1 of the next pass). A rest becomes a hit as `x` writes it (an accent with Shift); a hit already
there keeps its velocity (Shift adds the accent). Each is one undo level and the cursor doesn't move. The written step
is heard from the pattern's next pass, as the sequencer has already gone by it; with 1/8 steps at slow tempos a hit
more than ~85 ms early may also be heard at once, doubled.

*The position heard:* before each block the player stores the pattern playing, its tick at the block's start and the
ring block it renders into. A key takes the ring block the pads mix into (`PCM`'s next + 2) and works back at the
clock's tempo, so pattern and pad are lined up as they are heard. Record writes only into the pattern playing
(another one edited: `record: pattern n plays, not this one`), and nothing with the patterns stopped (`record: the
patterns are stopped (Space starts them)`).

**On a small display** (`Grid::draw_small`, `ui/drumgrid/small.rs`, the GFX Pack's 21 × 8 LCD):

```
House 1          1/34
     1...2...3...4...
 rim ................
 clap....x.......x...
 hatCo...#...o...o..o
 hatP................
hat_c 5 v60 r3
124 BPM 54% play
```

Row 0: the pattern's name and `n/m`. Row 1: the page `p/q` (over 16 steps) and the beats' last digits. Rows 2–5: the
four instrument rows holding the cursor's (`M`/`S`, a four-letter name from `drumgrid::short_role`, the page's 16
steps one cell each, **the cursor's step inverse**, here `#`). Row 6: the cursor's role in full, its step's number and
`v` velocity, `p` probability (under 100 %), `r` ratchet, `o` offset, or `rest`/`tie` (the editor's note in `WARN`
instead while it is shown). Row 7: tempo, swing, `play`/`stop`, `REC`. The screen task picks it when
`TextDisplay::cols()` is under 80.

### 16.10 Host

**`synth-host kits <zip or folder>… -o out/kits/maps/ [--check]`** finds the kits, writes one map per kit and prints
the role table: per kit `name: n/21 roles, alts, unmapped (+dropped beyond the limits); no <missing core roles>`, then
`role=file (+alts)`. `--check` decodes every role's file and alternates.

- Only `.wav` files count. A path with a part starting with `.` or `_` (`__MACOSX/`, `._x.wav`) or a folder with the
  word `loop(s)` is skipped.
- A folder's leaf subfolders (no WAV-holding subfolders of their own) are its **categories** when at least half of them
  have a category name (a word, final `s` dropped, from the §16.4 keywords or `cymbal`, `percussion`, `misc`, `fx`). So
  `sr16_kik22` joins `sr16_snares`, but a pack folder of machines doesn't swallow `AJK Percussion Synth`.
- A kit is a folder with WAVs directly or with categories (files `Bassdrums/01.wav`); any other WAV-holding subfolder
  is looked at the same way (`Novation Drumstation/Kit00` is a kit).
- Name: the folder's; when the parent sits beside other kits (the grandparent directly holds a kit), `<parent>
  <folder>`; repeats get ` (2)`.
- Maps: `source` is the zip's file name (empty for a folder), `folder` the path inside the zip (for a folder input,
  from the folder's own name: as it sits in `/synth/kits/`).

**`synth-host render (--kit <map> [--kits DIR] | --patch <034 or 034-drum-808-style>) --bank B [--pattern N | --chain N]
[--bars B (4)] [--bpm X] [--swing %] -o W`** renders a pattern or chain through the board's path, for listening and for
tests. `--kits` is the folder holding the map's zip or folder (default: the map folder's parent, as on the card). The
kit image holds each role's WAV at its own rate (a role whose WAV fails is left out with a note; over the 2 MB room
only a note, as the board's cutting isn't done here). Bank rows (part 0) → notes on channel 10 of the SF2 synth, through
the engines' effects and master. `--patch` plays on the engines' part 0 with the synth's own sequencer. Patterns repeat
(or the chain loops) to `B` bars, then 1.5 s of tail.

**`synth-host gen --kit <map> [--kits DIR] [--kit-gain G]`** renders the generator with a kit (§16.12).

**`dev/get-kits.sh`** fetches the redistributable sets (D-27) into `out/kits/` (not into the repo) and writes their
maps.

- Sets go to `out/kits/<set>/` (`TR-808 Fischer`, `TR-909 JGB`, `Oberheim DX oceansonmars`, `CR-78 oceansonmars`,
  `TR-606 mod oceansonmars`), downloads to `out/kits/downloads/`, maps to `out/kits/maps/`, credits to
  `out/kits/CREDITS.txt` (each set's author, licence, source; the CC BY 4.0 credit line for the 909).
- The 808 is the GitHub archive of a pinned commit of `tidalcycles/sounds-tr808-fischer` (`85fbecf1…`, CC0). Its
  folders (`bd8`, `lt8` …) are copied into category folders (`Kick`, `Low Tom`, `High Conga`, `Shaker` …).
- **Freesound can't be fetched without an account.** For each missing pack the script prints its page and the file name
  to save the zip as (`out/kits/downloads/<name>.zip`), and unpacks whichever zips are there on the next run.
- Licences are checked without an account: the public search page is asked how many of the pack's sounds have the
  pack's licence (all must), and every sound's `license:` line in a zip's `_readme_and_license.txt` is read. A mismatch
  is printed as a licence note; the set is still mapped, for local use only.
- Re-runs skip unpacked sets; `--offline` skips the network. Zips are only unpacked, never run.

### 16.11 Tests (§12 style)

| Test | Proves | Req |
|---|---|---|
| WAV: every format of §16.5 against hand-made byte strings; a split-at-every-byte feed gives the same samples; bad headers are errors | reader | DRM-1 |
| Mapping: the names quoted in §16.4 and 40 more real names (as strings) → the expected roles; merged sets prefer the prefixed names | mapping | DRM-1 |
| Image: a 3-role kit → `Font::parse` → each key plays its sample at its rate (pitch by `analyze`); hats choke; level/pan/tune applied | image | DRM-1 |
| Bank: the JSON of §16.6 ↔ `Pattern` round trip; every step character; chains with `xN`; bad input errors with a line | banks | DRM-3 |
| Factory bank: every pattern loads, renders through a modelled kit with no NaN and a kick on its first hit step | presets | DRM-3 |
| Grid: edits, undo, length, copy/paste, the screen cells for a known pattern | editor | DRM-5 |
| Playback: an edit plays from the next step with nothing lost or doubled | editor | DRM-5 |

### 16.12 The generator with a sample kit (DRM-6)

*Generator (synth engines)* can play its drums on the drum machine's kit (the one that `dm kit` or the Kit row loads,
the same image in the PSRAM). *Generator (SoundFont)* and *(SID)* keep their own drums, and a console line says so.

- **How it plays (lockstep, no ring).** Core 1 plays the drum part (part 0) *outside* its voices
  (`Synth::set_outside_part`): the part's note-ons, note-offs and all-sound/notes-off start no voice and are kept as
  `OutsideNote`s (MIDI on channel 10 with their frame; 16 a block, more are counted and dropped). Each block core 1
  takes them (`take_outside`) into an SRAM hand-over (`drums::GEN_KIT_NOTES`) and always hands core 0 its voice job;
  core 0's doorbell renders its share of the voices, then plays the notes on the kit's SF2 synth
  (`kit::play::play_outside`) and renders one block into the **drum part's bus** (`drums::gen_kit_job`), before
  core 1 mixes. So the part's volume, pan-free bus, effect sends and the master apply as to the engine drums, the
  event stream and its hash are unchanged (GEN-9), and hits land in the block the sequencer put them in: tempo
  glides, MIDI clock follow, mutes and the buttons stay in time with the other parts. A kit hit sounds ≤ ~1.7 ms after
  the engines' would (a block and SF2's 1 ms default envelope delay). Core 1 never reads the PSRAM (only the SRAM
  hand-over and core 0's buses).
- **Notes → kit keys** (`kit::play::gen_role`, `gen_key`): the generator's notes mean what the engines' drum map
  (§13.4.1) makes of them, so its pitched perc on 49 is the kit's `perc` (a GM crash otherwise).

  | Note | Role | Note | Role |
  |---|---|---|---|
  | 41, 43, 45 | `tom_lo` | 62, 63 | `conga_hi` |
  | 48, 50 | `tom_hi` | 64 | `conga_lo` |
  | 49, 67 | `perc` | 69, 70 | `shaker` |
  | 52, 55, 57 | `crash` | 75, 76 | `clave` |
  | 51, 53, 59 | `ride` | others | as §16.2 (no role there: left out) |

  A role the kit lacks plays its nearest stand-in the kit has (clap → snare2 → snare; pedal hat → closed hat; open hat
  → closed; ride → closed hat; perc → cowbell → clave → rim → conga hi → tom hi; …), else the hit is left out.
  Note-offs are dropped (hits are one-shot, as the drum engine's; the image's zones would end at once: SF2's 1 ms
  default release).
- **The synth:** an `Sf2Synth` in the player area (`PLAYER_AT`), 8 voices (`kit::play::GEN_KIT_VOICES`), gain 1.5
  (`GEN_KIT_GAIN`: the kits' drum-bus RMS near the drum engine's), channel 10 prepared off the audio path
  (`prepare_kit`: its preset and zone references looked up, CC 91/93 at 0: the part's own sends apply). The
  file-player task holds the SF2 overlay (D-26) for it while it plays (`PlayCmd::GenKit`, `drums::gen_kit_play`),
  so a file, the drum machine or another generator ends it (one player at a time). The voice split gives core 1 a
  16th more of the synth's voices for each kit voice sounding (up to 8), so the cores stay about even.
- **Choosing:** console `gen kit <name>` (loads the kit if it isn't, as `dm kit`, then plays on it), `gen kit on`
  (the drum machine's kit, or `drums.kit`), `gen kit off`, `gen kit` (status); the menu's **Drums** row under
  *Generator (synth engines)* (`own` / the kit's name; Enter, Left or Right switch); `/synth.json` `"start": {
  "source": "generator", "set": "engines", "drums": "kit" }` with `"drums": { "kit": "Oberheim DMX" }` (default: the
  generator's own drums). It applies at once while the generator plays, and at each `gen`. The kit loads beside the
  playing generator, which reads nothing in the loading area. Changing the kit while it plays: the engine drums play
  during the load (~1 s), then the new kit.
- **Cost and level:** kit images are 0.3–0.6 MB (DMX 404 KB, LinnDrum 489 KB, TR-808 624 KB, TR-909 337 KB). On the
  board a kit voice costs about as much as a drum-engine voice, so the load moves from both cores' voices to core 0's
  doorbell rather than growing. Peak kit voices 4–8. At gain 1.5 the house mix's RMS is −18.84 dBFS against −18.96 with
  its own drums.
- **Not in 1.0: *Generator (SoundFont)* with a kit.** The way to do it is the kit's preset in place of the font's
  bank-128 drums in each track's subset image: the SF2 synth on core 0 already plays every part through the ring, so
  the drums stay in time with no new timing work. The font's drums take 0.5–1.1 MB of a GeneralUser GS track subset
  and 1.0–1.3 MB of a MuseScore General (SF3) one, so a kit of 0.3–0.6 MB fits in what they leave (`gen --sf <font>
  --needs [--no-drums]` measures it). It needs the subset builder to merge a second font's samples and preset.

### 16.13 Pads mode: playing the kit from the keyboard (DRM-8)

Musical typing: the computer keyboard as a pad controller for the drum machine's kit.

- **Entering:** the menu's **Pads...** row (shown for *Drum machine*), or console `dm pads`. With the drum machine off
  it is started with its patterns stopped (the kit only); with it up the patterns go on as they were. **Escape** goes
  back to the menu; another source or `stop` ends it with the player.
- **Keys:** the bottom letter row and the home row, left to right, hit the roles in `Role::ALL` order, so kicks,
  snares, clap and hats sit under the left hand:

  | Key | `z` | `x` | `c` | `v` | `b` | `n` | `m` | `,` | `.` | `/` |
  |---|---|---|---|---|---|---|---|---|---|---|
  | Role | kick | kick2 | snare | snare2 | rim | clap | hat_c | hat_p | hat_o | crash |

  | Key | `a` | `s` | `d` | `f` | `g` | `h` | `j` | `k` | `l` | `;` | `'` |
  |---|---|---|---|---|---|---|---|---|---|---|---|
  | Role | ride | tom_lo | tom_mid | tom_hi | conga_hi | conga_lo | cowbell | clave | shaker | tamb | perc |

  Velocity 100, **Shift** + key 127 (accent; `drumgrid::pad_of` reads the shifted characters). **Space** starts or
  stops the patterns (the pads go on). Other keys do nothing. Keys don't repeat (a held key is one hit); up to 6
  keys at once (the boot report's limit).
- **Sound:** as F1–F12 in the grid (§16.9): a channel-10 note to the live pads' synth (§16.8), no note-off, never
  through the pattern's ring. Latency: the keyboard's poll (its endpoint's interval, 10 ms on most boot keyboards:
  0–10 ms), the screen task picking the press up (usually < 1 ms, a few ms while the player renders), then the pads'
  ~11 ms: about 12–25 ms from the key to the DAC.
- **Screen** (`drumgrid::draw_pads`): the grid's header, each key with its role in two columns (`(none)` where the kit
  has no sample), `>` at the role hit last. A key that wakes a blanked display still plays.

```
 Oberheim DMX           Pads                       124 BPM  swing 54%  > playing

 Play the kit from the keyboard: bottom row and home row, as pads.

    z   kick                                a   ride
    x   kick2                               s   tom_lo
  > c   snare                               d   tom_mid
    ...                                     ...
 Shift+key: accent   Space: start/stop the patterns   Esc: back to the menu
```

- Recording from Pads mode: Not in 1.0. Record is the grid editor's (F1–F12 with `R`).
- **On a small display** (`drumgrid::draw_pads_small`, 21 × 8): row 0 `Pads`, the kit (cut, `~`) and at the right the
  tempo and `play`/`stop`; rows 1–7 the 21 keys three to a row in `Role::ALL` order, each with `>` (the last hit) or
  `-` (no sample in the kit), the key and the four-letter name:

```
Pads Oberhe~ 124 play
 zkick  xkik2 >csnar
 vsnr2  brim   nclap
 mhatC  ,hatP  .hatO
 /crsh  aride  stomL
 dtomM  ftomH  gcngH
 hcngL  jcowb -kclav
 lshkr  ;tamb  'perc
```

### 16.14 Built-in sounds: a GM font and four kits in flash (D-30)

An option of the `auto` image (`dev/check.sh --sounds`, `dev/flash.sh --sounds`; Cargo feature `sounds`, off by
default): the General MIDI font TimGM6mb (the unmodified SF2) and the TR-808, TR-909, CR-78 and Oberheim DX kits in
flash. A board without a card then has General MIDI sounds and kits, and the Fruit Jam has them as a fallback. **The
card wins.**

**Making it** (PC; none of the sounds are in the repository): `dev/make-sounds.sh` → `out/sounds/sounds.bin`.

The sources come only from `builtin/` at the repository's root, which git ignores as a whole:

- `builtin/TimGM6mb.sf2`: the font, unmodified;
- `builtin/kits/<folder>/`: one set folder per map in `sounds/kits/*.json`, named as its `folder` (`TR-808 Fischer`,
  `TR-909 JGB`, `CR-78 oceansonmars`, `Oberheim DX oceansonmars`), holding every file the map names, laid out as
  `dev/get-kits.sh` leaves the sets in `out/kits/` (so those folders copy across unchanged).

If anything is missing, `dev/make-sounds.sh` lists each missing file (per set folder: how many of the map's files, the
first one) with its source and licence and exits 3, and `dev/check.sh --sounds` and `dev/flash.sh --sounds` fail.
Builds without `--sounds` never read `builtin/`.

`dev/make-sounds.sh --import DIR...` fills `builtin/` from the folders given: the font, a set folder under its name, or
a pack's zip under its download name (`sounds-tr808-fischer-<commit>.zip`, `1643__altemark__tr-909-jgb-pack.zip`,
`39611__oceansonmars__cr78-drum-kit.zip`, `39619__oceansonmars__dx-drum-kit.zip`), unpacked and renamed by
`dev/get-kits.sh --offline` in `out/sounds/import/`. It never downloads or deletes, and reports what is still missing.

1. `synth-host sounds build --font builtin/TimGM6mb.sf2 --kit sounds/kits/*.json --kits builtin/kits --credits
   sounds/credits.txt -o …`: per kit, each mapped WAV decoded mono, halved to 22.05 kHz if above 32 kHz (`Halver`;
   `--rate full` keeps it), from 4 frames before the first sample above −60 dB of its peak to 5 ms after the last, the
   last 10 ms faded when cut; then one gain for the whole kit to −1 dBFS; written by `KitImage` with the map's
   level/pan/tune. Every kit must fill kick, snare, hat_c, hat_o. The names are the maps', so a card holding the same
   set (`dev/get-kits.sh`) wins by name. The font must be a plain SF2 of at most `sounds::FONT_MAX` (7 MiB)
   (`check_font`). An SF3 is refused: the board takes 47 s to decode one and 2 s to copy the SF2.
2. `synth-host uf2 <elf> --sounds out/sounds/sounds.bin -o out/pico2plus-synth-sounds.uf2`.

**The blob** (`synth_core::sounds`) lies at **0x1050_0000** (5 MiB into the flash) and is at most 7 MiB, up to the
overlays' bytes at 12 MiB. The program must end below 5 MiB. Little-endian:

| Bytes | Field |
|---|---|
| 0–7 | `FJSOUNDS` |
| 8–9 | version (1) |
| 10–11 | entries (1–16) |
| 12–15 | the blob's length |
| 16–19 | CRC-32 of the header and the table, with this field 0 |
| 20–31 | 0 |
| 32… | per entry 64 bytes: kind (1 font, 2 kit, 3 credits), 3 zero bytes, offset, length, CRC-32 of the data, name (48 bytes, UTF-8, zero-padded) |
| … | the data, each entry at a multiple of 4 |

`Blob::parse` checks magic, version, count, length, the header CRC and that every entry lies inside; `Entry::check` an
entry's CRC (a kit's at each load; the font's is worked out while it is copied). Erased flash (0xFF) is "none". Sizes:
font 5,969,788 bytes, TR-808 511,246, TR-909 247,254, DX 68,666, CR-78 43,856, credits 364; the blob 6,841,596.

**Precedence** (`sounds::pick(on_card, built_in)`, `sounds::start_font(want, card_found, built_in)`): the card's font
or kit when it has one; else the built-in one when the blob is valid; else none (the engines). A `start.font` of
`builtin` asks for the built-in font even with a card.

**On the board** (`app/sounds.rs`, `app/drums/builtin.rs`; core 0's thread mode, between awaits, never during a flash
write). Nothing is played from flash, because a flash save turns XIP off: font and kits are copied into the PSRAM.

*The font:*

- `sounds::load_font` copies the SF2 whole to the start of the PSRAM (the loading area, as a card font loaded whole),
  16 KB at a time with a turn for the other tasks after each piece, its CRC worked out on the way (1.86 s on the Pico
  Plus 2 W). It must end below `LOAD_MAX − SF_MIDI_ROOM` (asserted), parse, and not be an SF3. Then live MIDI, MIDI
  files and the font generator use it as any font loaded whole, under the name `builtin`.
- `sf builtin` loads it (any case, with or without `/`); so does `sf` with no path when the card's font folder has no
  suitable font, and `sf <path>` when the path isn't there. Another player or a kit loaded over it unloads it as it
  would a card font (`sf` loads it again).
- In the menu the SoundFont list's top offers it, and without a card a SoundFont source loads it by itself, then starts
  (§14.4). Nothing loads it at power-up unless `start` asks for a font source (§15.7: `"start": {"source":
  "generator", "set": "font"}`; `"font": "builtin"` is optional without a card). `start.font` alone, with an engines
  source, loads nothing.

*The kits:*

- A built-in kit's image is copied (16 KB at a time, the player's ring kept full) to where a card kit goes (§16.8;
  beside a playing kit, taken at its downbeat) and published the same way.
- **The Kit row** lists the built-in kits **first**, in the blob's order, each shown `<name> (built in)` (the 21-column
  LCD: `+<name>`), then the card's kits by name; Left/Right step across the two, wrapping at both ends
  (`kit::load::step_kit_row`). Without a card only the built-in kits are listed.
- The pick keeps a marker, `builtin:<name>` (`kit::load::BUILTIN_MARK`), so a built-in entry loads the built-in kit
  even if the card has one of that name. A kit loaded from flash is shown `(built in)` on the Kit row, the generator's
  Drums row, what plays, the grid and Pads headers and in `dm status`.
- **By name:** `dm kit builtin:<name>` or `dm kit <name> (built in)` loads the built-in copy. A plain `dm kit <name>`
  takes the card's kit, and the built-in one when the card has no map or folder of that name or there is no card.
  `dm kits` lists the built-in kits after the card's, marked. `gen kit <name>` and `/synth.json`'s `drums.kit` take the
  same forms.

*Without a card* (the no-card task, `auto` image): a font asked for by path gives the built-in one (`the built-in font
instead`); the drum machine's commands work with the built-in kits (a start with no kit named takes the first) and the
banks Factory and User; a card path is refused. At start-up, after the flash settings, `sounds::start_without_card`
applies `drums` and `start` (§15.7).

*Console:* `version` and `sf status` add `sounds: built in: font TimGM6mb (5829 KB); kits …` and the credits line (or
`none in flash`, or why the blob is refused).

**Limit:** the part for boards without a card needs the `auto` image. The Fruit Jam's own image can be built with
`sounds` for the fallback; the Pico targets' own images can't.

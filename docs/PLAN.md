# Development overview

How pico2plus-synth was built, what each milestone delivered, and what is open after 1.0. The source code and the other
documents refer to the milestone ids (M8.22), so each one has its line here. Where a milestone taught something that the
code or another document doesn't say, it is noted.

- [How the work was organised](#how-the-work-was-organised)
- [Milestones](#milestones): phases [0](#phase-0--foundations), [1](#phase-1--core-framework),
  [2](#phase-2--subtractive-engine), [3](#phase-3--fm-engine), [4](#phase-4--wavetable-engine),
  [5](#phase-5--effects), [6](#phase-6--patches-storage-control-release), [7](#phase-7--generative-edm),
  [8](#phase-8--cards-players-display-drum-machine-network), [9](#phase-9--more-styles-and-the-sid-as-a-synthesizer),
  [10](#phase-10--several-boards)
- [Room on core 0](#room-on-core-0)
- [Risks](#risks)
- [After 1.0](#after-10) and [Other ideas](#other-ideas)

## How the work was organised

Development ran for just over three weeks, in eleven phases of milestones (`M<phase>.<n>`), each with a "done
when" that could be checked.

- **🖥 host-only work** can be done and proved on a Linux PC with `dev/check.sh`. Nearly everything starts there:
  `synth-core` holds the logic, and `synth-host` renders it to files that can be measured and heard.
- **🔌 board work** needs the hardware, and a person to listen and look.
- **Small, well-defined pieces went to an open-weights model as tasks**, with the tricky code and expected values
  given, and planted bugs that the new tests had to catch ([tasks/README.md](tasks/README.md)). A frontier model wrote
  the tasks, the rest of the code and the documents, and ran the measurements on the board.
- **The owner** set the requirements, made the decisions ([DECISIONS.md](DECISIONS.md)), judged the sound and did the
  checks that need ears and hands ([RELEASE.md](RELEASE.md)).

To continue: take an item from "After 1.0", give it the next milestone number in its phase (or start Phase 11), tick it
when it is done, and record what was learned where it belongs: SPEC, DECISIONS, HARDWARE or BENCH.

## Milestones

All are done unless the line says otherwise.

### Phase 0 — Foundations

| Id | What it delivered |
|---|---|
| M0.1 | 🖥 The Cargo workspace, `dev/check.sh`, and the first tested module (`dsp::pitch`). |
| M0.2 | 🔌 The firmware skeleton, and `synth-host uf2`, which writes RP2350 UF2s (family 0xe48bff59; `--abs-block` adds the block for erratum E10, which wasn't needed). *Found:* `libm` functions that use `f64` inside (D-4), and code that thrashes the 16 KB flash cache, so core 1's code runs from SRAM. |
| M0.3 | 🔌 Sound out: the codec, and I2S by PIO with two DMA buffers. The bring-up programs are `firmware/src/bin/tone.rs` (440 Hz) and `play.rs` (a riff). *Found:* the PIO GPIO window trap (HARDWARE.md). |
| M0.4 | 🔌 The bench firmware, and the clock: 192 MHz (D-13, BENCH.md). |
| M0.5 | 🔌 USB MIDI and the serial console as one composite device. Sending `b` restarts into the bootloader, so flashing needs no button. |
| M0.6 | 🔌 Research into USB host MIDI: a route exists, after 1.0 (D-14). |

### Phase 1 — Core framework

| Id | What it delivered |
|---|---|
| M1.1 | 🖥 The parameter table, patches, parts and multis, with versioned binary save/load and `docs/PARAMS.md`. |
| M1.2 | 🖥 Events with a frame inside the block, the MIDI parser, the router, the CC map and NRPN. |
| M1.3 | 🖥 Envelopes, LFOs and the modulation matrix. |
| M1.4 | 🖥 Voices, allocation and stealing, and `Synth`: events in, stereo blocks out. |
| M1.5 | 🖥 `synth-host render` and `analyze`, and the testkit that measures rendered sound (D-11). |
| M1.6 | 🔌 First notes on the board over USB MIDI. *Found:* effects must be reset in place; built as a local first, they overflowed core 1's stack. |
| M1.7 | 🔌 Voices split over both cores in lockstep (D-16), and patches loaded on core 0. A 32 KB wavetable takes ~1 ms to copy, so it goes 2 KB per block: a patch whose table isn't in the pool is silent for ~11 ms per table. |

### Phase 2 — Subtractive engine

| Id | What it delivered |
|---|---|
| M2.1 | 🖥 Band-limited oscillators (PolyBLEP): aliasing below −45 dB under 10 kHz. |
| M2.2 | 🖥 The state-variable filter. |
| M2.3 | 🖥 The engine, its resonance cap (D-15) and the first 8 patches. |
| M2.4 | 🖥 Glide, mono and legato. |
| M2.5 | 🖥 The master limiter, with an instant attack, so nothing gets over it. |
| M2.6 | 🔌 Bench (BENCH.md). |

### Phase 3 — FM engine

| Id | What it delivered |
|---|---|
| M3.1 | 🖥 Four operators, eight algorithms, feedback. |
| M3.2 | 🖥 Its parameters, and patches 009–016. |
| M3.3 | 🔌 Bench and play-through. |

### Phase 4 — Wavetable engine

| Id | What it delivered |
|---|---|
| M4.1 | 🖥 16 generated tables, mip-mapped. |
| M4.2 | 🖥 Playback with Hermite interpolation. Dense tables still alias at −31 to −36 dB; tables 8 times oversampled would fix it, for twice the SRAM. |
| M4.3 | 🖥 A pool of 4 tables in SRAM; the least recently used one is replaced. |
| M4.4 | 🔌 Tables in flash (`firmware/assets/wavetables.bin`, 520 KB), and patches 017–024. |

### Phase 5 — Effects

| Id | What it delivered |
|---|---|
| M5.1 | 🖥 Delay lines, chorus and flanger. |
| M5.2 | 🖥 Stereo delay, synced to the tempo. |
| M5.3 | 🖥 Reverb: a feedback delay network of 8 lines. |
| M5.4 | 🖥 Master EQ, and the effects chain with click-free bypass. |
| M5.5 | 🔌 The 10-minute stress test (AUD-2). *Found:* voices that fade out for a waiting note must count against `part.max_voices`. |

### Phase 6 — Patches, storage, control, release

| Id | What it delivered |
|---|---|
| M6.1 | 🖥 SysEx dump, load and set (`midi::sysex`). Not connected in the firmware ("After 1.0"). |
| M6.2 | 🖥 A/B storage slots that survive a power cut after any step. |
| M6.3 | 🔌 Saving to flash while playing (below). |
| M6.4 | 🖥 The console's parser. The board has its own, larger command set (SPEC §10). |
| M6.5 | 🔌 Buttons and NeoPixels (UI-1, UI-2). |
| M6.6 | 🖥 The factory bank: 41 patches and 4 multis (`firmware/assets/factory.bin`). |
| M6.7 | USB host MIDI: moved to M8.25. |
| M6.8 | Release 1.0.0: licence (MIT OR Apache-2.0) with SPDX headers, user guide, final checks (RELEASE.md). |

**How a save works (M6.3, R-3).** While flash is erased or written, XIP is off: code and data in flash, and the whole
PSRAM, can't be reached (reads return garbage). So:
- Core 1 first renders 64 ms ahead of each erase, then only feeds the DMA from SRAM.
- On core 0 only two interrupts stay enabled, `DMA_IRQ_1` and `TIMER0_IRQ_2`; both run from SRAM.
- A multi takes two erases, 130–250 ms in all, with no late audio. Core 0's other interrupts are off for ~45 ms per
  erase, so the USB keyboard has to be reset afterwards.
- `multi load` sends its changes at 8 events per millisecond; all at once they made core 1 late.
- The multi isn't restored after a start-up that crashed, so a bad one can't lock the board up.

### Phase 7 — Generative EDM

| Id | What it delivered |
|---|---|
| M7.0 | 🖥 The specification (SPEC §13). |
| M7.1 | 🖥 The drum engine: kick, snare, hats. |
| M7.2 | 🖥 The sequencer's clock and pattern player. |
| M7.3 | 🖥 The first generated loop; Euclidean rhythms; the composer's random streams (D-17). |
| M7.4 | 🖥 Clap, tom and percussion; the table of styles. |
| M7.5 | 🖥 1/f noise, iterated maps and cellular automata. |
| M7.6 | 🖥 L-systems and orbits. |
| M7.7 | 🖥 Harmony: scales, progressions, voicing. |
| M7.8 | 🖥 Arrangement and mood: whole tracks, pinned by hashes of their events. |
| M7.9 | 🖥 MIDI clock in and out; export as a MIDI file (`--tracks` for one file per track). |
| M7.10 | 🔌 The sequencer on the board. Core 0 composes one bar ahead and hands it over in a mailbox in SRAM; `gen hash` equals the PC's. The composer's CPU budget (`VOICE_BUDGET`, 90,000 cycles) comes from loads measured here. |
| M7.11 | 🔌 Endless mode and its controls. |
| M7.12 | 🖥 Electro, trance. |
| M7.13 | 🖥 Drum & bass, breakbeat, dubstep (the wobble is an LFO locked to a step rate). |
| M7.14 | 🖥 Synthwave, italo disco, acid. |
| M7.15 | 🖥 More harmonic variation. It changed existing tracks: `GEN_VERSION` 3. |

### Phase 8 — Cards, players, display, drum machine, network

| Id | What it delivered |
|---|---|
| M8.1 | 🔌 microSD cards with FAT (`embedded-sdmmc`). |
| M8.2 | 🔌 The MIDI file player: 16 channels folded onto 8 parts, General MIDI programs mapped to factory patches. Up to 16 tracks. |
| M8.3 | 🔌 The PSRAM. |
| M8.4 | 🔌 The MOD player. |
| M8.5 | 🔌 S3M and XM. A file player's loop must yield every 8 blocks, or USB and the console starve. |
| M8.6 | 🔌 C64 SID tunes: a 6502 and a SID, compared with reSIDfp. *Still different from a real 6581:* the resonant peak is too high above a cutoff of about $480, the high-pass is too quiet, and waveform corners aren't band-limited. |
| M8.7 | 🔌 MP3 (`nanomp3-core`), through a 64 KB window and a ring of 341 ms in the PSRAM. The window moves its unread part only when half is used; moving it after every frame took longer than decoding. |
| M8.8 | 🔌 The card as a USB drive. The PC and the board never use it at the same time. |
| M8.9 | 🔌 SoundFonts that fit the PSRAM, played whole. |
| M8.10 | 🔌 Big SoundFonts and SF3: only what a song needs is loaded. A MuseScore SF3 takes ~10 s, nearly all of it decoding. |
| M8.11 | 🔌 The generator through a SoundFont. Two areas of 3.7 MB: the next track's instruments load while this one plays. |
| M8.12 | 🔌 Performance, crash records (`crash`), and the early-crash net: three crashes within 15 s of start-up end in the bootloader. A guard restarts the board if USB never comes up. |
| M8.13 | 🔌 Core 0's cold data moved to the PSRAM (`.psram_bss`, D-20). |
| M8.14 | 🖥 The text screen, its font, and key codes. |
| M8.15 | 🖥 The menu's logic. (A `synth-host menu` to try it in a terminal was optional, and not built.) |
| M8.16 | 🔌 exFAT, read-only. |
| M8.17 | 🔌 The DVI display (D-18). |
| M8.18 | 🔌 The USB keyboard (D-19). *Found:* the PIO receiver took some replies' ends too early; that is fixed in the vendored driver. A watchdog restarts a stuck bus, waiting 2 s at first and up to 64 s. |
| M8.19 | 🔌 The menu on the board. |
| M8.20 | 🔌 Files inside .zip, .tar.gz and .gz archives (D-21). |
| M8.21 | 🔌 The 4-bit SD bus (D-22): 17.8 MB/s. |
| M8.22 | 🔌 Code overlays for the file players (D-26). |
| M8.23 | 🔌 Network audio (D-24): the AirLift driver, HTTP, internet radio, UPnP. A stream starts after 32 KB are buffered. |
| M8.24 | 🔌 Start-up: only a `start` entry in the settings starts a source. Card work waits up to 1.5 s for USB. Reads have a 10 s deadline, and looping exFAT chains are detected. Holding button 3 skips the settings. |
| M8.25 | **Not done:** USB MIDI keyboards on the USB-A ports (MID-2, D-14). |
| M8.26 | 🔌 Three passes over core 0's stack and static memory ("Room on core 0"). |
| M8.27 | 🔌 Ogg Vorbis. Ten of the decoder's hot functions (4.2 KB) run from SRAM. 44.1 and 48 kHz stereo take ~90 % of core 0 or more. |
| M8.28 | 🖥 Sample kits: WAV reader, mapping by file name, and the kit as a SoundFont image (D-27). |
| M8.29 | 🖥 Pattern banks in JSON, and the factory bank: 34 patterns and 4 chains. |
| M8.30 | 🔌 The drum machine. Patterns play from a ring of 128 blocks; live pads have a path of their own (~11 ms from USB to the DAC) in a software interrupt. |
| M8.31 | 🖥 Modelled kits 034–037 (808, 909, 606, CR-78 styles). |
| M8.32 | 🔌 The grid editor, the User bank in flash, and *Pads* mode. |
| M8.33 | 🔌 The generator's drums on a sample kit. Each role's voice is prepared when the kit starts; looking it up at the hit cost up to 90,000 cycles. |
| M8.34 | 🔌 Long lists in pages of 128, and UPnP readers that accept what real servers send. |
| M8.35 | 🖥 WAV, AIFF and FLAC (`wav.rs`, `flac.rs`, `audio.rs`), from the card, archives and media servers. FLAC is checked sample for sample against a standard encoder's files. FLAC and WAV played on the Fruit Jam from a media server (BENCH.md); from the card, not yet. |
| M8.36 | 🖥 Impulse Tracker modules (`it.rs`), checked against libopenmpt. **Not yet heard on the board.** |
| M8.37 | 🖥 AAC (with HE-AAC) and Apple Lossless (`codec/`), from the card, archives, media servers and radio. Checked against a standard decoder: AAC to the precision of `f32`, Apple Lossless exactly, HE-AAC's upper bands by their loudness. Measured on the Fruit Jam (BENCH.md); 🔌 listening is F9. |
| M8.38 | 🖥 `https://` streams on the Fruit Jam, and the built-in radio stations (`net/stations.rs`). Played over TLS on the board: MP3 at 128 and 320 kbps, AAC; an untrusted certificate is refused. |
| M8.39 | 🖥 HLS stations (`net/hls.rs`, `net/ts.rs`), the BBC's among them. On the board, a minute or more each with nothing late or damaged: two BBC stations (128 kbps AAC at 48 kHz, 62 %) and one over `https://` (59 %); one of the BBC's on a Plus 2 W (52 %). |

### Phase 9 — More styles, and the SID as a synthesizer

| Id | What it delivered |
|---|---|
| M9.1 | 🖥 🔌 General MIDI instruments per style; minimal, ambient (a drift form) and eurodance. |
| M9.2 | 🖥 Song form, 3/4 and 6/8, 80s pop. |
| M9.3 | 🖥 🔌 The SID played directly (`SidSynth`, D-23), and chiptune. |
| M9.4 | 🖥 Metal and cut-up. |
| M9.5 | 🖥 🔌 Jazz: swing, ballad, bossa, and a waltz on request. |
| M9.6 | 🖥 🔌 Dub techno, UK garage, lo-fi hip-hop, and patches 038–041. Garage has fixed voice limits and lighter patches, because it ran over core 1's time. |
| M9.7 | 🖥 Eleven styles from tables: reggae and dub, ska, funk and disco, Berlin school, blues, Afrobeat and amapiano, salsa and samba, baroque, trip-hop, psytrance, jungle, and patches 042–044. 🔌 Still to do: each on the board for 2 minutes, by ear, with core 1's load (RELEASE P6). |

### Phase 10 — Several boards

| Id | What it delivered |
|---|---|
| M10.1 | 🖥 Boards and shields as data, checked by `synth-host board` (D-25). |
| M10.2 | 🔌 The firmware split into `app/`, `hal.rs`, `drivers/` and `boards/`. Card storage isn't behind a trait yet. |
| M10.3 | 🔌 Button gestures, Morse, settings in flash, and the menu and grid editor on a small display. **Not done:** a Fruit Jam build without a display, to test those on the reference board. |
| M10.4 | 🔌 The Pico Plus 2 W with Omnibus, Audio Pack and GFX Pack: LCD, buttons, Wi-Fi. |
| M10.5 | The plain Pico Plus 2, and the Audio Pack alone: built, **untested**. |
| M10.6 | 🔌 One image that detects its board (D-28, SPEC §15.9). *Found:* a codec left silent by a reset in mid-transfer needs a pulse on its reset pin. An unrecognised board still runs its console. |
| M10.7 | 🔌 Built-in sounds (D-30). *Found:* the Wi-Fi buffers and the font must not share PSRAM (`layout.rs` asserts it). When one source takes over from another, the old one must stop first, and the engines must not be set up for a track that a font or the SID plays. |

## Room on core 0

SRAM is the scarcest resource. Core 0's stack gets what the static data leaves: its **room** is `_stack_start −
__euninit` in the ELF. `memory.x` refuses to link with less than 10 KB.

| Image | Core 0's room |
|---|---|
| `auto` (with `--sounds`: 232 bytes less) | about 21,100 bytes |
| Fruit Jam | 22,624 bytes |
| Pico Plus 2 W | 27,796 bytes |
| Pico Plus 2 | 51,092 bytes |

**Measure before and after a change**
- On the PC: `llvm-size -A` (sections) and `llvm-nm -S --size-sort` (symbols) on the ELF. Compare the room, `.data`,
  `.bss` and `.ram_text`.
- On the board: `stack reset`, play a scenario, then `stack`. It prints the peak and the room, less a 256-byte guard.
  **Keep at least 8 KB spare in every scenario:** the generator through each sound set, MIDI, MOD, MP3 and .ogg files,
  a SID tune, radio, a UPnP browse, `multi save` and `load`, the drum machine, and typing in the menu during the
  SoundFont generator.
- Core 1's stack is 10 KB, of which 7.9 KB is used.

**Rules**
- **Cold data of core 0's tasks goes in the PSRAM:** `#[unsafe(link_section = ".psram_bss")]`. Its 64 KB are nearly
  full.
- **These must stay in SRAM:** everything core 1 reads, async task pools and anything else with atomics, DMA buffers,
  and all that runs while flash is written.
- **Heavy calls run on the PSRAM stack** (`firmware/src/big_stack.rs`, 24 KB): card and file-system calls, the composer,
  font loading. Interrupts stay on the SRAM stack.
- **`synth-core`'s code goes to SRAM by default** (`.ram_text`). A new module that only core 0's tasks call must be
  listed in the `.flash_text` patterns of `boards/memory.x.in`. Generic helpers from `core` (`rsplit`, `trim_matches`)
  can land in SRAM too.
- **Link-time optimisation merges stack frames.** If one branch of a function needs a big frame, all of them pay. Keep
  it apart with `#[inline(never)]`, or for an async part with the firmware's `Apart` wrapper.
- **A new patch parameter costs ~40 bytes of SRAM** (4 bytes in each of about 10 copies).
- Statics that only one board uses go in the shared region (`board_ram.rs`, D-28). The file players' hot code goes in
  the overlay (D-26).

## Risks

| ID | Risk | What holds it |
|---|---|---|
| R-1 | USB host on PIO is young code, so USB MIDI keyboards may be hard (MID-2). | The keyboard works on the same bus. What is missing is a small MIDI class (D-14). |
| R-2 | The voices and effects don't fit the CPU. | 192 MHz (D-13), voices on both cores (D-16), and a CPU budget in the composer. **The margin is thin:** heavy styles reach 93–98 % in their worst buffer. Measure after any change on core 1's path. |
| R-3 | Flash writes stop XIP and the PSRAM; audio stops if core 1 touches either. | Core 1's code and data are in SRAM only. Saves follow the rules under M6.3. |
| R-4 | The codec's set-up is fiddly. | Solved. Values and traps are in HARDWARE.md. |
| R-5 | SRAM runs out. | "Room on core 0", overlays, and link-time limits that fail the build. |
| R-6 | Display, keyboard and pads push core 0 over its block time. | The display is blanked under load (D-18). File players keep a ring of audio ahead. The keyboard's transactions still delay voices by up to ~200 µs. |

## After 1.0

**Faults and limits to fix**
- [ ] **Underruns at generator track changes with the drums on a sample kit:** one or two, at about a third of the
  changes. Keep the kit player and its prepared hits across tracks, or stagger them from the new track's engine settings
  (`gen_kit_play` in `firmware/src/app/drums.rs`).
- [ ] **Connect SysEx on the board** (MID-6): `midi::sysex::respond` isn't called by the USB MIDI task. Dumps, loads,
  parameter changes and *store* (command 40) are ready and tested in `synth-core`.
- [ ] The menu's *SoundFont voices* goes to 32 (`FONT_VOICES_MAX`), but the synth has 24: use one limit.
- [ ] MIDI bank select, so that program changes reach the user banks. `multi save` should store a name.
- [ ] More margin for Ogg Vorbis in stereo at 44.1 and 48 kHz. Candidates: ~5.3 KB more of decoder functions in SRAM, or
  the transform's working memory (~25 KB).
- [ ] Keep the USB keyboard awake during a save: send SOFs from SRAM in an interrupt that stays enabled.
- [ ] One late block was seen in about 3 of 10 short runs with live pads, never in a 10-minute run. The cause wasn't
  found.
- [ ] In eurodance the CPU budget leaves the arp's stabs one voice.
- [ ] `harmony::voice` can jump 20 semitones with four-note ninths.

- [ ] Measure Apple Lossless and IT on the board, and every new format from the card (RELEASE.md, F9; M8.35, M8.36), and put
  their loads in BENCH.md.
- [ ] More formats: AC-3, Opus, and HE-AAC v2 in stereo.
- [ ] `https://` streams on the Pico Plus 2 W (TLS on the RP2350), and HLS streams in MP4 pieces.

**Boards**
- [ ] Test the plain Pico Plus 2, the Audio Pack without the GFX Pack, and ten cold starts in a row on every board
  (M10.5, M10.6).
- [ ] Card storage behind a trait (M10.2), so that a Pico can read a microSD card on a breakout, over SPI. Keep off GP1
  and GP2, which the board detection reads.
- [ ] That breakout as a shield description.
- [ ] The Fruit Jam build without a display (M10.3).

**Music and drums**
- [ ] The SoundFont generator with a sample kit (SPEC §16.12).
- [ ] The modelled kits on the drum machine's *Kit* row (DRM-7).
- [ ] A sample picker in the grid editor, and stepping through kits and banks with one or three buttons.
- [ ] XM files that hold several songs: choose where to start.

**MIDI**
- [ ] USB MIDI keyboards on the Fruit Jam's USB-A ports (MID-2, M8.25, D-14).

**Never measured or tried**
- [ ] 10 voices with all effects (VOI-1's goal).
- [ ] 100 saves in a row, and a real power cut during a save.
- [ ] USB MIDI on Linux and macOS; the MIDI clock against a DAW.
- [ ] A 10-minute network stream, and Wi-Fi lost in mid-stream.
- [ ] Multi-block reads on a FAT32 card; paging through a card folder of more than 128 files.

### Other ideas

- Graphics on the display (scope, meters): needs memory that isn't there (D-18).
- A web patch editor over Web MIDI (UI-5). It needs SysEx on the board first.
- Patches and wavetables as files on the card (PAT-7, ENG-7).
- DIN MIDI on the header's UART (MID-7); MIDI thru (MID-8).
- A ladder filter (ENG-3); FM with 6 operators (ENG-5); sample playback and plucked strings (ENG-8).
- Unison (VOI-8); insert effects (FX-4); polyphonic aftertouch and MPE (MOD-5).
- Editing SID patches from outside.
- A faster SPI fallback for cards: multi-block reads and a 25 MHz clock.

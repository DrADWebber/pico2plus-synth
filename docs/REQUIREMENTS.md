# pico2plus-synth — Product requirements

What pico2plus-synth 1.0 does, and what is wanted after it. How it does it is in [SPEC.md](SPEC.md), why in
[DECISIONS.md](DECISIONS.md), and how each requirement was met for 1.0 in [RELEASE.md](RELEASE.md).

## 1. Vision

A multi-timbral, polyphonic synthesizer for RP2350B boards (dual Cortex-M33 with FPU, 16 MB flash, 8 MB PSRAM): the
**Adafruit Fruit Jam**, and Pimoroni's **Pico Plus 2 / Plus 2 W** with the Pico Audio Pack and GFX Pack. It plays three
kinds of synthesis (subtractive, FM and wavetable) through an effects chain, and is controlled over MIDI. It also plays
SoundFonts, a C64 SID chip, sampled drum machines and music files. It is a platform for exploring synthesis, so adding
an engine, effect or parameter must be easy and well tested.

**End goal:** a stand-alone box that **generates endless EDM-style tracks** to accompany coding sessions, with no
computer or keyboard attached. The music comes from deterministic, *fractal and chaotic* processes (L-systems,
1/f noise, iterated maps, cellular automata, Euclidean rhythms), not from generative AI. The same seed always gives
the same track. An internal sequencer drives the synthesizer exactly as MIDI does (§4.10).

## 2. Users and use

- **Player:** plugs in a USB MIDI keyboard or a computer, picks a patch, plays. Headphones or a small speaker.
- **Sound designer:** edits patches from a computer (MIDI CC/NRPN, or later a web editor) and saves them.
- **Listener (end goal):** switches the box on next to the computer and gets endless, non-repeating EDM while
  they code. They may press a button for a new track or more energy, and nothing else.
- **Developer (human or model):** adds engines, effects and parameters, and proves them with tests that run on a
  normal Linux PC without the board.

## 3. How to read requirement IDs

Each requirement has an ID (`AUD-3`), a priority and a way to check it.

| Priority | Meaning |
|---|---|
| **MVP** | Needed for version 1.0. |
| **Later** | Not needed for 1.0. Many of these are in 1.0 all the same (below). |
| **Stretch** | Only if measurements show there is room. |

"Check" says how the requirement is proved: **host test** (automatic, `dev/check.sh`), **bench** (cycle
measurement on the board), **hardware** (a person with the board follows a written check list), **review**,
**listening** (a person listens to host renders or the board and judges the music). **board** means the same as
hardware.

**"Later" requirements that 1.0 already meets:** ENG-10 to ENG-14, MID-9, UI-4, UI-6 to UI-12, GEN-2 to GEN-15 and
DRM-7 (its kits are patches, not yet on the drum machine's *Kit* row). **Still open:** ENG-3, ENG-5, ENG-7, ENG-8, VOI-8,
MOD-5, FX-4, MID-2, MID-7, MID-8, PAT-7, UI-5, and VOI-2 (PLAN.md "After 1.0").

## 4. Requirements

### 4.1 Audio output (AUD)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| AUD-1 | Stereo output at **48 kHz**, 16-bit (or better) to the board's DAC: the Fruit Jam's TLV320DAC3100 (headphone jack and speaker), or the Pico Audio Pack's PCM5100A. | MVP | hardware |
| AUD-2 | **No dropouts**: no buffer underrun in a 10-minute stress test at full polyphony with all effects on. The firmware counts underruns and reports the count. | MVP | hardware, bench |
| AUD-3 | Latency from a MIDI note-on arriving to its sound leaving the DAC: **about 4 ms typical, at most ~5.5 ms** (not counting USB transport; D-5). | MVP | review (block size maths), hardware |
| AUD-4 | Master volume, and a soft limiter on the master bus so that summing many voices never wraps or clips harshly. | MVP | host test |
| AUD-5 | Headphone/speaker selection on boards with a speaker (speaker off when headphones are in, or by setting). | MVP | hardware |
| AUD-6 | The output never contains NaN/Inf; denormal numbers never cause CPU spikes. | MVP | host test, bench |
| AUD-7 | Click-free changes: note steal, patch change and parameter jumps fade over ≥ 1 ms rather than jump. | MVP | host test |

### 4.2 Voices and multi-timbrality (VOI)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| VOI-1 | **8 voices** of polyphony with every engine (10 the goal), at 48 kHz, with the MVP effects running; voices split over both cores, from a pool of 16 (D-16). | MVP | bench |
| VOI-2 | 24 or more voices. | Stretch | bench |
| VOI-3 | **8 parts** (timbres). Each part has a patch, a MIDI channel (1–16 or off), volume, pan, transpose, fine tune, key range, velocity range and effect send levels. | MVP | host test |
| VOI-4 | Voices are shared between parts dynamically. Each part has a *max voices* limit and a *reserved voices* count. | MVP | host test |
| VOI-5 | Voice stealing when no voice is free: first a voice in release, then the oldest note of the part that is most over its reserve. A stolen voice fades out in ~2 ms. | MVP | host test |
| VOI-6 | Part modes: poly, mono (last-note priority) and legato (no envelope retrigger). Portamento time, always or legato-only. | MVP | host test |
| VOI-7 | Several parts on the same MIDI channel layer together; key ranges split the keyboard. | MVP | host test |
| VOI-8 | Unison: up to 4 voices per note with detune and stereo spread (uses voices from the pool). | Later | host test |

### 4.3 Synthesis engines (ENG)

Every patch picks one engine. All engines share the same envelopes, LFOs, modulation matrix, amp and pan stage
(see SPEC §5).

| ID | Requirement | Priority | Check |
|---|---|---|---|
| ENG-1 | **Subtractive (virtual analog):** 2 oscillators (saw, pulse with PWM, triangle, sine) with band-limiting (PolyBLEP or better), a sub-oscillator, noise, per-oscillator octave/semitone/fine, hard sync (osc 2 to osc 1), and a mixer. | MVP | host test |
| ENG-2 | **Filter** for the subtractive engine: resonant state-variable, 12 dB/oct, low-pass/band-pass/high-pass/notch, cutoff 20 Hz–20 kHz, resonance up to the edge of self-oscillation (D-15), key tracking, envelope amount. Stable at all settings. | MVP | host test |
| ENG-3 | A 24 dB/oct low-pass filter (ladder style) as a second filter type. | Later | host test |
| ENG-4 | **FM:** 4 operators, 8 algorithms (routings), per-operator ratio or fixed frequency, fine tune, output level, envelope and velocity sensitivity; feedback on one operator. | MVP | host test |
| ENG-5 | FM with 6 operators and more algorithms. | Later | host test |
| ENG-6 | **Wavetable:** 2 wavetable oscillators, each with a table chosen from flash and a smoothly interpolated, modulatable position; band-limited (mip-mapped) so high notes don't alias. At least 16 factory tables. Uses the subtractive filter. | MVP | host test |
| ENG-7 | Load user wavetables (WAV files) from SysEx or the microSD card. | Later | host test, hardware |
| ENG-8 | More engines through the same interface, e.g. sample playback from PSRAM, plucked string (Karplus-Strong), additive. | Later | host test |
| ENG-9 | Every engine is tuned to A4 = 440 Hz (settable 415–466 Hz), and its pitch is within ±1 cent across the MIDI note range. | MVP | host test |
| ENG-10 | **Tracker modules**: play ProTracker .mod files, S3M, XM and Impulse Tracker .it from the microSD card, loaded into PSRAM, mixed with the synth and its effects. | Later | host test, hardware |
| ENG-11 | **C64 SID tunes**: play PSID (and simple RSID) .sid files from the microSD card: a 6502 emulator runs the tune, a SID emulation (3 voices, ADSR, the resonant filter) sounds it on its own part. | Later | host test, hardware |
| ENG-12 | **Music files**: play MP3, AAC, Ogg Vorbis, FLAC, Apple Lossless, WAV and AIFF files from the microSD card, decoded on the board and mixed with the synth's output. | Later | host test, hardware |
| ENG-13 | **SoundFonts**: play MIDI files and live MIDI through a General MIDI SoundFont (.sf2) from the microSD card: its presets, zones, samples, envelopes, LFOs, filter and the default modulators; small fonts whole in the PSRAM, big ones (and .sf3) by what a song needs. | Later | host test, hardware |
| ENG-14 | **SID as a synthesizer**: the SID chip emulation (ENG-11), 1 or 2 chips (3 or 6 voices, 6581 or 8580), played directly without a 6502: by the generator (fixed voices per role, drums from noise and pitch drops, chords as fast arpeggios, pulse-width and filter sweeps), by live USB MIDI and by MIDI files (SPEC §13.16). | Later | host test, listening, hardware |

### 4.4 Modulation (MOD)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| MOD-1 | Per voice: 3 ADSR envelopes (amp, filter, mod), with exponential-style curves and velocity scaling. | MVP | host test |
| MOD-2 | Per voice: 2 LFOs (sine, triangle, saw, square, sample-and-hold), rate in Hz or synced to MIDI clock, delay/fade-in, key retrigger on/off. | MVP | host test |
| MOD-3 | A **modulation matrix** with 8 slots per patch: source → destination × amount (bipolar). Sources and destinations are listed in SPEC §5.4. | MVP | host test |
| MOD-4 | MIDI sources: velocity, key number, mod wheel, pitch bend (range per patch), channel aftertouch, expression, sustain pedal, and any 2 assignable CCs. | MVP | host test |
| MOD-5 | Polyphonic aftertouch and MPE. | Later | host test |

### 4.5 Effects (FX)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| FX-1 | Global effects, fed by per-part send levels: **chorus/flanger**, **stereo delay** (time in ms or synced to MIDI clock, feedback, damping, ping-pong) and **reverb** (size, decay, damping, pre-delay, mix). | MVP | host test |
| FX-2 | Master bus: 3-band EQ and the limiter of AUD-4. | MVP | host test |
| FX-3 | Effects can be bypassed one by one; switching them on or off doesn't click. | MVP | host test |
| FX-4 | Per-part insert effect (drive, bit-crush, phaser). | Later | host test |
| FX-5 | Effects never become unstable: feedback ≤ 100 % can't run away, and silence in gives silence out within the decay time. | MVP | host test |

### 4.6 MIDI and control (MID)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| MID-1 | **USB MIDI device** on the USB-C port (class compliant, no driver needed on Linux/macOS/Windows). | MVP | hardware |
| MID-2 | **USB MIDI host** on the USB-A ports, for a USB MIDI keyboard. | Later* | hardware |
| MID-3 | A full MIDI 1.0 byte-stream parser: running status, real-time messages inside other messages, SysEx of any length. | MVP | host test |
| MID-4 | Note on/off, velocity, sustain (CC64), all-notes-off/all-sound-off/reset-all-controllers, program change with bank select (CC0/32), pitch bend, channel aftertouch, MIDI clock/start/stop. | MVP | host test |
| MID-5 | **Every patch parameter** can be set over MIDI: the common ones by CC (fixed, documented map), all of them by NRPN. | MVP | host test |
| MID-6 | **SysEx**: dump/load one patch, one multi or a whole bank; set any parameter; ask for the firmware version. | MVP | host test |
| MID-7 | 5-pin DIN/TRS MIDI in/out through a UART on the header (board has no MIDI jack; needs an add-on). | Later | hardware |
| MID-8 | MIDI out/thru of what the synth receives. | Later | host test |
| MID-9 | **MIDI file player**: play Standard MIDI Files (type 0 and 1) from the microSD card through the synth, General MIDI programs mapped to factory patches and 16 channels folded onto the 8 parts. | Later | host test, hardware |

\* MID-2: the Rust USB host stack for PIO is too young for 1.0 (D-14). Until then a keyboard plays through the USB-C
port (MID-1), via a computer or a USB-MIDI host adaptor.

### 4.7 Patches and storage (PAT)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| PAT-1 | A **patch** holds everything about one sound: engine, engine parameters, envelopes, LFOs, matrix, amp, pan, and default effect sends. | MVP | host test |
| PAT-2 | A **multi** (performance) holds the 8 parts, their patch numbers and settings, and the effect and master settings. | MVP | host test |
| PAT-3 | At least 4 banks × 128 patch slots and 16 multi slots in flash. Factory bank of at least 32 patches showing every engine. | MVP | host test, hardware |
| PAT-4 | Patches are versioned. Patches saved by an older firmware still load in a newer one (new parameters get defaults). | MVP | host test |
| PAT-5 | Factory patches live in the repository as readable text (TOML), converted to binary at build time. | MVP | host test |
| PAT-6 | Saving to flash never interrupts audio, and a power cut while saving never corrupts other slots. | MVP | host test (logic), hardware |
| PAT-7 | Patch/multi files on the microSD card; import/export. | Later | hardware |
| PAT-8 | On power-up, the last-used multi is restored. | MVP | hardware |

### 4.8 User interface (UI)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| UI-1 | **Buttons** of the Fruit Jam (SPEC §13.11.2; the Pico boards: UI-12): button 1 short = panic (all sound off: every synth voice cut; the generator, file players and drum machine stopped); button 1 long = generator on/off (drum machine: stop); two quick presses of button 1 = lend the card to the PC as a USB drive and back; buttons 2/3 short = previous/next factory patch on part 1 (gen mode: new track / next section; long: next style / energy; drum machine: next pattern / fill); buttons 2+3 together = speaker on/off; button 3 held at power-up skips `/synth.json`. The BOOT function of button 1 at power-on still works. | MVP | hardware |
| UI-2 | **NeoPixels** (5, the Fruit Jam): show activity, e.g. pixels 1–4 light with notes on parts 1–4, pixel 5 shows CPU load (green < 70 %, amber < 90 %, red ≥ 90 % or an underrun since the last check). | MVP | hardware |
| UI-3 | **USB serial console** (CDC, alongside USB MIDI; SPEC §10): text commands to start and stop the sources (generator, files, font, SID, drum machine), panic, load/save patches and multis, show the stats once a second (CPU load per core, voices and active parts, underruns), the card and system state, list the commands (`help`), and print the version. | MVP | host test (command parser), hardware |
| UI-4 | **HDMI/DVI display** (640×480 out of the HSTX port), **text only** (80 × 30 characters, D-18): the menu (UI-8) and a few status lines (what plays, track, bar, section, CPU). It is blanked, never left to cause underruns, when core 0 is overloaded, and comes back on a key press or when the load drops. | Later | hardware |
| UI-5 | A **web patch editor** (one HTML page using Web MIDI and SysEx) to edit and save patches from a browser. | Later | review |
| UI-6 | **USB keyboard** (boot protocol, low or full speed, through the board's hub) on the USB-A ports as a UI input (D-19). | Later | hardware |
| UI-7 | **The microSD card as a USB drive** (mass storage, alongside the serial console and USB MIDI on the USB-C port): a PC can add and remove files (long names, folders) while the board lends it the card; a button double tap, a console command or the PC's eject switches between the board and the PC, never both at once. | Later | host test, hardware |
| UI-8 | **On-screen menu** driven by the keyboard (SPEC §14, D-20): choose the source (generator with the synth engines or a SoundFont, live MIDI through a SoundFont, or a file from the card: MIDI, MOD/S3M/XM/IT, SID, MP3 and other music files; load a SoundFont), and for the generator its style, energy, chaos ("temperature"), darkness, density and tempo, new track, next section; stop; settings. The menu's logic is in `synth-core` and tested on the PC. | Later | host test, hardware |
| UI-9 | **exFAT cards**: the board reads folders and files on exFAT microSD cards (cards over 32 GB come exFAT) as well as FAT, read-only. | Later | host test, hardware |
| UI-10 | **Files inside archives**: files inside .zip and .tar.gz/.tgz/.gz archives on the card can be listed and played (modules, SIDs, MIDI files); .rar is not supported (D-21). | Later | host test, hardware |
| UI-11 | **Faster microSD**: the card is read and written over its native 4-bit SD bus (PIO and DMA, up to 50 MHz high speed), with CRCs checked and errors retried, falling back to SPI mode when a card or the wiring won't work that way (D-22, SPEC §14.11). | Later | host test, hardware |
| NET-1 | **Network audio**: over Wi-Fi (the Fruit Jam's ESP32-C6, the Plus 2 W's CYW43439), MP3, AAC, FLAC, Apple Lossless, WAV and AIFF files browsed on UPnP/DLNA media servers and internet radio streams play like files on the card, chosen from the menu, with a list of stations built in; `https://` on the Fruit Jam; losing the network stops playback cleanly (SPEC §15.8, D-24). | MVP | host test, board |
| BRD-1 | **Several boards**: the firmware builds for a board plus add-on packs described in data files (Zephyr-style), using what each has: the Fruit Jam, and the Pimoroni Pico Plus 2 (W) + Omnibus + Audio Pack, with or without the GFX Pack. One image serves them all and detects its board (SPEC §15, D-25, D-28). | MVP | host test, board |
| UI-12 | **Button gestures**: short, long and double presses drive the menu on boards without a keyboard (SPEC §15.5). | Later | host test, board |
| UI-13 | **Morse status**, on every board: mode, style, font or file names, menu items and errors are sent in Morse on a NeoPixel, the RGB backlight or an LED (the Fruit Jam's red LED, the Plus 2 W's own LED), how much settable from off to all (SPEC §15.6). | MVP | host test, board |
| CFG-1 | **Settings file**: `/synth.json` at the top of the card holds Wi-Fi, the start-up source, radio stations and Morse speed; on boards without a card the same document lives in flash (SPEC §15.7). | MVP | host test, board |

### 4.9 Development and quality (DEV)

| ID | Requirement | Priority | Check |
|---|---|---|---|
| DEV-1 | All synthesis, effects, voice allocation, MIDI parsing and patch code is in a **hardware-independent `no_std` library** that is built and tested on a Linux PC. | MVP | review |
| DEV-2 | A **host renderer** turns a test script (notes + parameter changes over time) into a WAV file, so sounds can be heard and analysed without the board. | MVP | host test |
| DEV-3 | `dev/check.sh` runs formatting, lint, all host tests and the firmware build, and prints `== all checks passed` only if all pass. | MVP | — |
| DEV-4 | A **bench firmware** mode measures CPU cycles per audio block for each engine and effect on the board, and prints them over the USB serial console. | MVP | bench |
| DEV-5 | The firmware can be put on the board without a debug probe (UF2 drag-and-drop or `picotool`). A probe (SWD) is optional, for debugging. | MVP | hardware |
| DEV-6 | Every requirement above with "host test" in its Check column has at least one test that names the ID in a comment (`// REQ: ENG-2`). | MVP | review (`dev/req_coverage.sh`) |

### 4.10 Generative EDM (GEN) — the end goal

GEN-1 is MVP because it shapes the design of the core, and GEN-16 and GEN-17 because their styles were wanted in 1.0. The
rest of this section is **Later**: not needed for 1.0, but built and in it.

| ID | Requirement | Priority | Check |
|---|---|---|---|
| GEN-1 | The synth core takes **timestamped events** (sample-accurate within a block) from any source: MIDI, the serial console, or an internal sequencer. All sources use the same event type and queue. | MVP | host test |
| GEN-2 | An internal **clock**: tempo 60–200 BPM, swing, and sending/following MIDI clock. | Later | host test |
| GEN-3 | A **drum engine**: kick, snare, clap, closed/open hat, tom and percussion voices synthesized (no samples needed), each with a few parameters (tune, decay, tone, snap). | Later | host test |
| GEN-4 | A **pattern sequencer**: up to 12 tracks (several may play one part, e.g. one per drum instrument; SPEC §13.13), 16–64 steps, per-step note, velocity, gate, probability and parameter locks. | Later | host test |
| GEN-5 | **Fractal/chaotic generators** that write patterns: Euclidean rhythms, L-system melodies, 1/f (pink) noise walks over a scale, logistic/Hénon map sequences, 1-D cellular automata, Mandelbrot/Julia orbit sampling. Each is seeded and deterministic. | Later | host test |
| GEN-6 | An **arrangement** layer that builds a track from sections (intro, build, drop, breakdown, outro) over 8/16/32 bars: which tracks play, filter sweeps, risers, fills. Changes on bar boundaries. | Later | host test |
| GEN-7 | **Harmony**: a key and scale, chord progressions chosen by the generators, and bass/lead/pad lines that follow the chord. | Later | host test |
| GEN-8 | **Endless mode**: plays track after track with no gaps, evolving slowly; a "mood" setting (energy, darkness, density, tempo range, chaos) steers the generators. | Later | hardware |
| GEN-9 | **Reproducible**: a track is fully described by (generator version, seed, mood). The serial console prints it; entering it again plays the same track. The host renderer renders the same track to WAV, bit-identical to another host run. | Later | host test |
| GEN-10 | Controls without a computer: button 2 = new track (new seed), button 3 = more/less energy (or next section); the NeoPixels pulse with the beat. | Later | hardware |
| GEN-11 | Export the generated track as a Standard MIDI File (host renderer), so it can be finished in a DAW. | Later | host test |
| GEN-12 | **EDM styles**: House, Techno, Electro (80s), Trance, Drum & bass, Breakbeat and Dubstep, each with its own tempo range, swing, beats, drum kit, harmony, arrangement and sounds. The style is part of the track id. | Later | host test |
| GEN-13 | **More styles and forms**: minimal (process music), ambient, eurodance, 80s pop, chiptune, metal and cut-up, including styles without drums, song form (verse, chorus, bridge, with a lead instrument in place of a singer), drift, process and cut-up forms with their own dynamics instead of build and drop, and 3/4 and 6/8 time. The existing styles' output does not change (SPEC §13.15). | Later | host test, listening |
| GEN-14 | **Sound sets**: the generator plays through the synth engines, a SoundFont or the SID (ENG-14), with instrument lists per style and role for each (General MIDI programs and kits for fonts). The set is a playback setting, not part of the track id, and never changes the events (SPEC §13.15.1). | Later | host test, listening |
| GEN-15 | **Jazz**: a piano-led small group (trio, sometimes a quartet with a horn or vibes) with seventh-chord harmony, walking bass, swing on a triplet grid, ride or brush drums, rootless comping and improvised solos, in a head–solos–head form; swing, ballad and bossa variants, a waltz on request. Shown in menus as "Jazz (nice)" (SPEC §13.15.9). | Later | host test, listening |
| GEN-16 | **Dub techno, UK garage and lo-fi hip-hop**: three more generator styles, each with its own tempo, beat, bass, harmony, sounds and form: dub techno (four on the floor, muted hats, filtered minor 7th/9th stabs deep in a dotted delay and reverb, slow chaotic filter and delay drift, deep sub, long loops without drops), UK garage 2-step (skipped beat 3, shuffled hats, ghost snares, chopped organ stabs, a bouncy sub, club or verse–chorus form) and lo-fi hip-hop (a lazy, swung, loose boom-bap, jazzy seventh chords on dusty keys, a simple bass, short loops with small variations). The existing styles' output does not change (SPEC §13.15.10–12). | MVP | host test, listening |
| GEN-17 | **Eleven styles from tables**: reggae and dub, ska, funk and disco, Berlin school, blues and boogie, Afrobeat and amapiano, salsa and samba, baroque, trip-hop, psytrance and jungle, each with its own tempo, beats, bass lines, harmony, form and sounds in every sound set. With every part playing they must fit on core 1. The existing styles' output does not change (SPEC §13.15.13). | MVP | host test, listening |

### 4.11 Drum machines (DRM)

Decided in D-27 and D-30; SPEC §16.

| ID | Requirement | Priority | Check |
|---|---|---|---|
| DRM-1 | **Sample kits from the card**: WAV one-shots in folders or inside a `.zip` (as downloaded, e.g. the IV Vintage Drum Machines pack), mapped to drum roles by file name, the mapping editable per kit; played as a percussion SoundFont (choke, level, pan, tune). | MVP | host test, board |
| DRM-2 | **Licences**: only samples whose licence allows redistribution are fetched by the project's scripts, and never committed. They are in a firmware image only with the built-in sounds option (D-30). Everything else comes from the user's own card. | MVP | review |
| DRM-3 | **Patterns**: step patterns of up to 12 roles and 64 steps (velocity, accent, probability, ratchet, micro-timing, swing) in JSON banks, chains of patterns, and a factory bank of our own patterns. | MVP | host test |
| DRM-4 | **Drum machine source**: pick kit, bank, pattern or chain, tempo and swing from the menu, the console and the buttons; MIDI clock in and out; channel-10 notes play the kit live. | MVP | board |
| DRM-5 | **Grid editor**: edit a pattern on the screen with the USB keyboard while it plays, undo, save the bank (to the board's flash, as the User bank: an exFAT card can't be written). | MVP | host test, board |
| DRM-6 | **Generator with sample kits**: the generator's drum part can play through a sample kit (synth engines only). | MVP | host test, listening |
| DRM-7 | **Modelled kits**: 808-, 909-, 606- and CR-78-style kits from the drum engine. | Later | host test, listening |
| DRM-8 | **Playing the kit from the computer keyboard**: the drum machine's *Pads* mode turns letter keys into pads (musical typing), playing the kit at once (the live pads' path, not the pattern's ring), with the patterns playing or stopped; in the grid editor F1–F12 hit the first 12 rows live, and with record on the hit is written to the nearest step (undoable). | MVP | host test, board |

## 5. Non-goals (for now)

- Audio input, sampling from a microphone or line-in (the DAC has no input).
- Running on the RISC-V cores.
- Wi-Fi for anything but network audio (NET-1).
- Copying a particular commercial synthesizer's sounds, patches or panel.

## 6. Settled questions

| # | Question | Answer |
|---|---|---|
| Q-1 | Which system clock? | 192 MHz at 1.15 V (D-13). |
| Q-2 | Is one core enough for the voices plus effects? | No. One core holds about 6–10 voices with effects, so the voices are split over both (D-16, [BENCH.md](BENCH.md)). |
| Q-3 | The product's name. | pico2plus-synth. |

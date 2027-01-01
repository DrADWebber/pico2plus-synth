# Release status and checklist

**pico2plus-synth 1.0.0.** This page says what was tested, how each MVP requirement was met,
what is known not to work, and what to check before the next release.

## Tested hardware

| Set-up | Status |
|---|---|
| Adafruit Fruit Jam | **Tested.** |
| Pimoroni Pico Plus 2 W + Pico Omnibus + Pico Audio Pack + Pico GFX Pack (GP9 taped, HARDWARE.md) | **Tested.** |
| Pico Plus 2 (without Wi-Fi), with the same packs | Built, expected to work, **untested**. |
| Either Pico Plus 2 with the Audio Pack but no GFX Pack | Built, expected to work, **untested**. |

All of them run the one image, `out/pico2plus-synth.uf2`, which detects its board. Detection was right on every cold and
warm start tried with the final code (about six on each tested board); ten cold starts in a row were not done.

## MVP requirements

59 of the 60 are met; MID-6 (SysEx) is met only in the host tests, not on the board ([REQUIREMENTS.md](REQUIREMENTS.md) has the wording). "Host" means automatic tests that name the
requirement (`dev/req_coverage.sh --strict`: 45 of 45); "board" means tried on the hardware.

| ID | Requirement | Evidence |
|---|---|---|
| AUD-1 | Stereo 48 kHz, 16-bit | Board: headphones and speaker (Fruit Jam), headphone jack (Audio Pack). |
| AUD-2 | No dropouts in 10 minutes at full polyphony | Board: 8 wavetable voices, all effects, a new chord every 4 s: 0 underruns, core 1 worst 88 %. |
| AUD-3 | About 4 ms typical, at most ~5.5 ms | Review: DMA buffers of T = 2.7 ms give ≈ 1.5 T ≈ 4 ms typical, 5.3 ms worst when idle, 3.7 ms at 80 % load. Not measured with a scope. |
| AUD-4 | Master volume, soft limiter | Host. |
| AUD-5 | Headphone/speaker selection | Board: ~35 plugs and unplugs, all seen. |
| AUD-6 | No NaN/Inf, no denormal spikes | Host; board: `non-finite 0` in every run. |
| AUD-7 | Click-free changes | Host; board: by ear. |
| VOI-1 | 8 voices of every engine with effects | Board: worst buffer 61 % (sub), 63 % (FM), 79 % (wavetable), 61 % (drums), 0 underruns (BENCH.md). |
| VOI-3 | 8 parts | Host; board: a layered multi. |
| VOI-4 | Shared voices, limits and reserves | Host. |
| VOI-5 | Voice stealing | Host. |
| VOI-6 | Poly, mono, legato, portamento | Host. |
| VOI-7 | Layers and splits | Host; board: a layered multi. |
| ENG-1 | Subtractive | Host. |
| ENG-2 | Filter | Host. |
| ENG-4 | FM | Host. |
| ENG-6 | Wavetable | Host. |
| ENG-9 | Tuning within ±1 cent | Host. |
| MOD-1 | Envelopes | Host. |
| MOD-2 | LFOs | Host. |
| MOD-3 | Modulation matrix | Host. |
| MOD-4 | MIDI sources | Host. |
| FX-1 | Chorus, delay, reverb | Host; board: by CC 91/93/94. |
| FX-2 | Master EQ and limiter | Host. |
| FX-3 | Click-free bypass | Host. |
| FX-5 | Stable effects | Host. |
| MID-1 | USB MIDI device | Board: Windows, with no driver installed. Linux and macOS not tried. |
| MID-3 | MIDI parser | Host. |
| MID-4 | Notes, controllers, program change, clock | Host; board: notes, controllers, program change. |
| MID-5 | Every parameter by CC/NRPN | Host; board: some of each. |
| MID-6 | SysEx | Host only: **the firmware doesn't answer SysEx** (see known issues). |
| PAT-1 | Patches | Host. |
| PAT-2 | Multis | Host. |
| PAT-3 | 4 × 128 patches, 16 multis, factory bank | Host; board: saves and loads. |
| PAT-4 | Versioned patches | Host. |
| PAT-5 | Factory patches as TOML | Host. |
| PAT-6 | Saving never interrupts audio; safe against power cuts | Host: a power cut after every step. Board: 40 saves, 0 late buffers. A real power cut during a save wasn't tried. |
| PAT-8 | Last multi restored at power-up | Board. With a `start` entry in the settings, that source starts instead. |
| UI-1 | Buttons | Board. |
| UI-2 | NeoPixels | Host (the rules); board: by eye. |
| UI-3 | Serial console | Host (parser); board. |
| NET-1 | Network audio | Host (protocols); board: internet radio (HLS too) and UPnP on both boards, `https://` on the Fruit Jam; a 320 kbps track of 265 s with 0 late blocks. A 10-minute stream, and losing Wi-Fi in mid-stream, weren't recorded. |
| BRD-1 | Several boards | Host (descriptions, detection rules); board: the two set-ups above. |
| UI-13 | Morse status | Host; board: the Plus 2 W's LED, the E and BOOT buttons. |
| CFG-1 | Settings file | Host; board: from the card, and from flash across a power cycle. |
| DEV-1 | Hardware-independent core | Review. |
| DEV-2 | Host renderer | Host. |
| DEV-3 | `dev/check.sh` | Passes. |
| DEV-4 | Bench firmware | Board (BENCH.md). |
| DEV-5 | Flashing without a probe | Board. |
| DEV-6 | A test for every host-testable requirement | `dev/req_coverage.sh --strict`. |
| GEN-1 | Timestamped events | Host. |
| GEN-16 | Dub techno, UK garage, lo-fi hip-hop | Host; board: 2 minutes each, 0 underruns, worst buffer 72, 95 and 88 %; by ear. |
| GEN-17 | Eleven styles from tables: reggae to jungle | Host; board: a track of each on the Fruit Jam, no dropouts (BENCH.md), and by ear; on a Pico only ska. |
| DRM-1 | Sample kits from the card | Host; board. |
| DRM-2 | Licences | Review (THIRD_PARTY.md). |
| DRM-3 | Patterns and banks | Host; board. |
| DRM-4 | Drum machine source | Board. |
| DRM-5 | Grid editor | Host; board: live edits, undo, save, power cycle. |
| DRM-6 | Generator with sample kits | Host; board (see known issues). |
| DRM-8 | Playing the kit from the keyboard | Host; board. |

## Known issues and limits

**Sound**
- **Track changes with a sample kit can click.** With the generator on the synth engines and its drums on a kit, about a
  third of the track changes cause one or two underruns (core 1's worst block 102–123 %). The likely cause is the new
  track's engine settings landing together with the kit player's set-up (`gen_kit_play` in
  `firmware/src/app/drums.rs`).
- Ogg Vorbis at 44.1 or 48 kHz stereo is at the edge of core 0 and may stutter. The firmware says so when it plays one.
- Saving while the drum machine plays pauses its drums for ~0.2 s.
- With the 12 voices a SoundFont gets by default, busy MIDI files lose the tails of notes (`sf voices`, up to 24).

**Control**
- **SysEx isn't handled on the board.** `synth-core` has it complete and tested (`midi::sysex::respond`), but the
  firmware's USB MIDI input ignores it, so dumps, loads and `synth-host sysex` files have no effect.
- MIDI program changes load factory patches only; bank select is ignored.
- `multi save` doesn't store a name.
- The modelled drum kits (patches 034–037) aren't on the drum machine's *Kit* row.
- The USB keyboard is dead for about half a second after a save to flash.
- USB MIDI keyboards don't work on the USB-A ports (MID-2).

**Cards, files and network**
- exFAT cards can be read, not written. FAT cards can be written.
- The Pico boards have no card slot. They use the built-in sounds and the network.
- MP3s inside archives, .rar files, encrypted HLS stations and those in MP4 pieces, `https://` stations on a Pico, copy-protected `.m4a` files, and AC-3, WMA and Opus files or streams can't be played.
- FLAC and WAV from a media server need a fast network. A 1.3 Mbit/s FLAC played without a pause on the Fruit Jam
  (BENCH.md); with a weaker signal its Wi-Fi may not keep up (HARDWARE.md, "Wi-Fi").
- The eleven newest styles (reggae to jungle) were measured on the Fruit Jam with one track each (BENCH.md): no
  dropouts, but jungle's worst block takes 95 % of the time there is. On a Pico only ska was tried.
- HE-AAC in stereo takes 85 % of core 0: a gap of a few ms now and then (6 blocks in a minute, measured).
- An HE-AAC station over `https://` drops out (93 % of the time available, with about 1,200 late blocks in half a minute): use the station's MP3 or AAC-LC stream.
- Once in about fifteen plays, an AAC stream from a media server had damaged packets (185 of 1,134), right after the PC's
  serial connection had stalled. It wasn't seen again, and the cause wasn't found.
- A start-up hung once in about ten on the Fruit Jam; the watchdog restarted the board after 8 s. The cause wasn't found.
- **Apple Lossless, AIFF and IT modules are tested on the PC only so far**; AAC, FLAC and WAV on the Fruit Jam from a
  media server, not from the card (check F9). On a Pico, AAC, FLAC and WAV from a media server were tried by ear.
- On the Fruit Jam, MP3 streams of 192 kbps and more from far servers may pause to rebuffer (HARDWARE.md, "Wi-Fi").

## Checklist for the next release

Check the built-in radio stations' addresses (`crates/synth-core/src/net/stations.rs`) with `dev/check-stations.sh`: each
must still answer with MP3 or AAC. Take out or correct those that don't.

### On the PC

1. Set the version in `Cargo.toml` and `firmware/Cargo.toml`.
2. `dev/check.sh` prints `== all checks passed`. With the sources in `builtin/`, so does `dev/check.sh --sounds`.
3. `dev/req_coverage.sh --strict` exits 0.
4. `README.md`, `docs/MANUAL.md`, this page and `THIRD_PARTY.md` (crate lists) are up to date.

| Image | For |
|---|---|
| `out/pico2plus-synth.uf2` | Every board. The one to publish. |
| `out/pico2plus-synth-sounds.uf2` | The same with the built-in sounds. **Never published**: everyone builds it for themselves. |
| `out/pico2plus-synth-<target>.uf2` | One board's own image. Published too, for when a board isn't recognised. |

5. Commit, then `dev/make-release.sh`. It puts the images to publish, `LICENCES.txt` and `SHA256SUMS` in
   `out/release-<version>/`, and refuses an image with built-in sounds. `LICENCES.txt` has the licence texts that must go
   with any UF2: those of the crates, the copied parts and the CYW43439 firmware (THIRD_PARTY.md).
6. After the checks on the boards, tag the commit `v<version>`, and attach all files of that folder to the release on GitHub.

### On the boards

**Connect one board at a time** (all have the same USB id), and close serial terminals so that the scripts can open the
port. `dev/serial.sh ask "<command>"` sends a console command.

| # | Both boards | Expected |
|---|---|---|
| B1 | Unplug, wait 5 s, plug in. Then `version` and `crash`. | The right board and packs; no crash since power-on. |
| B2 | `dev/flash.sh --bin bench` (Fruit Jam). | Every row within ±1 % of BENCH.md's run 15. |
| B3 | A wavetable pad, 8 voices, all sends up, a new chord every 4 s for 10 minutes (AUD-2). | 0 underruns in `stats`. |
| B4 | The generator for 20 minutes through each sound set, in several styles. Change tracks by hand too. | No late blocks or underruns beyond the known ones. |
| B5 | `stack reset`, play everything once, `stack`. | At least 8 KB spare on core 0. |

| # | Pico Plus 2 W + Audio Pack + GFX Pack | Expected |
|---|---|---|
| P1 | `gen g3 st=house` through the built-in font. Press BOOT ~30 times in a minute (short, long, double), some with the menu open. | No clicks, no new underruns, no restart. (BOOT shares a pin with the flash's chip select.) |
| P2 | E short, long and double; hold E while something plays. | The Morse status on the board's own LED, slowly, at the next speed; audio muted while held. |
| P3 | The menu on the LCD: every row, a long list, D short and long. | The bar stays visible, long names are cut with `~`, Back goes up one level. |
| P4 | Change the source with the buttons: generator, drums, radio, SoundFont. | Each starts with C and stops the one before. |
| P5 | `--sounds` image: the built-in font for a few tracks; each built-in kit with a pattern. | Right instruments; no clicks when a kit loads. |
| P6 | New or changed styles, 2 minutes each, by ear: for 1.0 `reggae`, `ska`, `funk`, `berlin`, `blues`, `afro`, `latin`, `baroque`, `triphop`, `psytrance` and `jungle`. `stats` during each; the first set to run on the board is the synth engines. | They sound like their style; no dropouts; core 1's worst buffer under 95 %. |
| P7 | `sf builtin` while the SoundFont generator plays. | The same track carries on through the engines. |
| P8 | Save settings in flash (`config save`), power-cycle, start a radio station. | It joins Wi-Fi by itself; stations and settings are kept. |
| P9 | *Network*, then a UPnP server's folders. | The same folders and tracks as another client shows. |

| # | Fruit Jam | Expected |
|---|---|---|
| F1 | Card in. `sf <a font on the card>` while the font generator plays. | The engines carry on during the load; no underrun. |
| F2 | `--sounds` image, card out, power-cycle. SoundFont generator; drums with each built-in kit. | The built-in sounds are used. |
| F3 | *Network*, a folder of thousands of entries: pages, Home/End, play an item from a late page. | Pages arrive whole; the item plays. |
| F4 | Drums: step the Kit row, then Enter. | `*` marks a kit not yet loaded; Enter loads it. |
| F5 | `multi save 14`, then type; delete multi 14 afterwards. | The keyboard is back within about half a second. |
| F6 | Plug and unplug headphones while something plays. | The speaker mutes and comes back. |
| F7 | Grid editor: change steps while it plays, undo, save, power-cycle. | Edits are heard at once; the pattern is in the User bank afterwards. |
| F8 | Pads mode and F1–F12, with record. | Hits feel immediate and land in the pattern. |
| F9 | From the card: an AAC `.m4a`, an HE-AAC one, an Apple Lossless one, a CD-quality FLAC, a 24-bit 96 kHz FLAC, a WAV, an AIFF, and IT modules (one with many channels, one with compressed samples). Then a FLAC inside a zip, and a FLAC from a media server. `stats` and `stack` during each. | They sound right, with no late blocks, under 70 % of core 0, and 8 KB of stack spare. |

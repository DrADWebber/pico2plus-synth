# firmware/

The pico2plus-synth firmware for the Adafruit Fruit Jam and the Pimoroni Pico Plus 2 boards (RP2350B). A separate Cargo workspace that only builds for
`thumbv8m.main-none-eabihf` (set in `.cargo/config.toml`), using Embassy (DECISIONS D-2) and the `synth-core`
crate from `../crates/synth-core`.

| File | What |
|---|---|
| `src/main.rs` | The main firmware's start-up order and wiring (SPEC §15.3): sets up the board, splits the queues, starts core 1 and the tasks |
| `src/app/` | The app, board-independent (PLAN M10.2): `audio` (core 1: the audio task, the block render, the voice split, `flash_hold`), `console`, `usb` (MIDI, USB drive, USB keyboard), `sd` (the SD task), `start` (the start-up choice), `loader`, `player`, `sf2_player`, `sid_player`, `pcm` (the players' ring), `layout` (the PSRAM map), `library` (patches, multis), `generator`, `drums`, `buttons`, `codec`, `stacks`, `ui_screen`, `morse_led`, `wifi`, `netaudio`, `settings`, `arena`. memory.x's path patterns name some of these modules (the board-only task pools: `…3app2sd7sd_task4POOL`, …): moving a task to another module means editing `boards/memory.x.in` and `dev/check-board-ram.sh`. The DAC's controls are `hal::AudioControl` (`board::Codec`; the console's `spk`/`codec` answer "not on this board" where `board::codec_controls()` is false), the USB keyboard `hal::Keyboard` (`board::Keyboard`); the card's code is gated by `storage-sd` item by item (no crate-wide lint allow; PLAN M10.2) |
| `src/bin/bench.rs` | Bench over USB serial (PLAN M0.4/M0.5): building-block timings, then cycles per stage for test cases, on the USB-C serial port (`dev/serial.sh round`); `b` restarts into the bootloader (used by `dev/flash.sh`); NeoPixels 4–5 = load of the current case |
| `src/lib.rs`, `src/drivers/tlv320.rs` | Shared by the binaries: TLV320DAC3100 bring-up over I2C (the drivers are in `src/drivers/`, the traits in `src/hal.rs`, the Fruit Jam's pins in `src/boards/fruitjam.rs`; SPEC §15.3) |
| `src/bin/play.rs` | End-to-end test: the synth plays a riff through the codec; buttons change patch / stop / FX; pixels 4–5 = load (`dev/flash.sh --bin play`) |
| `src/bin/tone.rs` | PLAN M0.3 sound-out test: 440 Hz on headphones/speaker; NeoPixel 1 = codec status (`dev/flash.sh --bin tone`) |
| `src/boards/` | One module per board (`fruitjam.rs`, `pico_plus2.rs`), chosen by its `board-*` feature, and the start-up detection (`probe.rs`, `auto.rs`); `generated/<target>.rs` are the descriptions' constants, checked against the pins at compile time |
| `memory.x` | RP2350 memory map (12 MB flash for the program, 2 MB for the players' overlays, the last 2 MB kept for patches). **Generated**: edit `boards/memory.x.in` instead |
| `Cargo.toml` | The `[features]` block between `# BEGIN generated` and `# END generated` is **generated** too: one feature per target in `boards/targets.toml`, board and driver |
| `build.rs` | Linker set-up |

Generated files (SPEC §15.2): after changing `boards/`, `shields/` or `boards/memory.x.in`, run
`cargo run -p synth-host -- board --firmware` from the repository root (the host test
`the_firmware_files_are_up_to_date` fails until you do).

Build and load (from the repository root):

```
dev/check.sh            # builds and lints every image; out/pico2plus-synth.uf2 is the one for every board (`auto`)
dev/flash.sh            # builds `auto` and copies out/pico2plus-synth.uf2 to the board's RP2350 drive
```

The default image is `auto` (DECISIONS D-28): every board compiled in, the board found by probes at
start-up (SPEC §15.9), each board's own statics sharing one SRAM region (`src/board_ram.rs`, memory.x "Board-only
statics", checked by `dev/check-board-ram.sh`). A board's own image: `dev/flash.sh --target T`
(`out/pico2plus-synth-T.uf2`), or `cargo build --release --no-default-features --features T`. A plain cargo build is
still the Fruit Jam's own image (`default = ["fruitjam"]`, generated) with the bring-up binaries
(`dev/flash.sh --bin tone|play|bench`).

`cd firmware && cargo run --release` flashes the plain build (the Fruit Jam's own image,
`out/pico2plus-synth-fruitjam.uf2`).

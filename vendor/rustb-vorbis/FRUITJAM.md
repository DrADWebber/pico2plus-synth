# rustb-vorbis in fruitjam-synth

This is **rustb-vorbis 0.2.0** (crates.io; <https://github.com/OctoKeights/rustb-vorbis>; MIT OR Unlicense, see
`LICENSE`), a Rust port of Sean Barrett's stb_vorbis 1.22, vendored for SF3 SoundFonts (Ogg Vorbis samples,
PLAN M8.10) and `.ogg` files (PLAN M8.27). The host (`synth-host`) uses it with `std`; the firmware without `std`, with a heap over PSRAM
(`firmware/src/arena.rs`) while a font's samples are loaded. Nothing in `synth-core` uses it.

Not a workspace member (the root `Cargo.toml` excludes it): it keeps its own lints, formatting (`rustfmt.toml`
here stops the repository's from applying) and tests (`cargo test` in this folder).

## Changes from the published crate

1. **`no_std` with `alloc`.** `#![cfg_attr(not(feature = "std"), no_std)]`, `extern crate alloc`, and
   `src/prelude.rs` bringing in `Vec`, `vec!` and `Box`; `std::` paths that exist in `core` changed to `core::`.
   A default-on `std` feature keeps the file APIs (`Vorbis::open_filename*`, `open_file*`, `decode_filename*`) and
   the examples (`required-features = ["std"]`). In-memory decoding (`Vorbis::open`, `decode_memory`), the push API
   (`VorbisPush`) and the packet API (`VorbisPacketDecoder`) work without it.
2. **`src/io.rs`:** the `Stream` trait the file reader goes through is the crate's own (`seek_to`, `read_some`),
   implemented for `std::io::Read + Seek` types only with `std`. `FileIo::new` is unused without `std`.
3. **No `f64`** (the RP2350's FPU is single precision; the firmware is refused if it links software double
   routines, DECISIONS D-4):
   - `src/mathf.rs` (new): `sin` and `cos` in `f32` (the Cephes single-precision polynomials with Cody–Waite
     reduction; within 3e-7 of the exact values, tested), and `sqrt`, `exp`, `atan`, `floor` from `libm`, whose
     `f32` versions are pure single precision (its `sinf`/`cosf` are not, so they aren't used).
   - `src/mdct.rs`: the twiddle factors and the window are computed in `f32` for every `Pi` setting (as
     `Pi::FloatCpp` did, with `mathf`); `Pi` is kept for the API but no longer changes anything.
   - `src/codebook.rs`: `float32_unpack` scales with `libm::scalbnf` (exact except in the subnormal range);
     `lookup1_values` is an exact integer search (the greatest `r` with `r^dim <= entries`), where stb_vorbis
     guesses with floats, checks the guess and gives up on a bad one.
   - `src/decode.rs` (Floor 0): `cos`, `sqrt`, `exp` through `mathf`; the amplitude in `f32`.
   - `src/setup.rs` (Floor 0's Bark map): in `f32`.
   - `src/seek.rs`: the search's first guesses in `f32` (to ~128 bytes in a 2 GB file; the search then finds the
     page as before).

   **The output is no longer bit-identical to stb_vorbis** (the README's claim doesn't hold for this copy): on
   test streams (GStreamer `vorbisenc`, quality −0.1 to 1.0, 22.05 and 44.1 kHz) a 16-bit sample differs by at
   most 1, in about 1 sample in 600 to 3 000. The decoded length is the same.
4. **The optional `ogg` feature (the `ogg_nrp` bridge, `VorbisHeaderUnpacker`, `decode_ogg_packet*`) is
   removed**: one dependency fewer, and not needed here.
5. **`Vorbis::open_with_max_setup_bytes`** (new): `open_with_pi` with a bound on what the headers may allocate
   instead of `DEFAULT_MAX_SETUP_BYTES`, so a decoder over a fixed heap fails with `OutOfMemory` rather than
   running out of it. **`VorbisPush::open_with_max_setup_bytes`** (new, PLAN M8.27: `.ogg` files streamed from the
   card): the same for the push API; `VorbisPush::open_with_pi` calls it with the default.
6. **Dependency:** `libm` 0.2 (MIT OR Apache-2.0), which `synth-core` already uses.
7. Packaging: `Cargo.toml` from the crate's `Cargo.toml.orig` with the above; `.cargo_vcs_info.json`,
   `.cargo-ok` and the published `Cargo.lock` dropped; `rustfmt.toml` added. The README and CHANGELOG are the
   published ones, unchanged.
8. **`src/setup.rs` (Floor 1): the X list is sorted with `sort_unstable_by_key`** (was `sort_by_key`, whose
   driftsort takes 4 KB of stack scratch: on the board, under the SD task's frames, that overflowed core 0's
   stack; PLAN M8.11). The order is the same: a list with two equal X values is refused just after.

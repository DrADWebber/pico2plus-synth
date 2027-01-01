# Test data

- `washington_post.mp3` — "The Washington Post" (Sousa), the United States Marine Band, 48 kHz MP3, 227,606
  bytes (ID3 tag included). Copied from the `nanomp3-core` 0.2.0 crate's own tests (`src/tests/`). A recording by a
  US government band: a work of the US government, public domain. Used by `mp3.rs` tests (decoding, streaming).
- `stereo16.flac`, `fixed_mono.flac`, `hires24.flac`, `six16.flac`, `left_side.flac`, `right_side.flac`,
  `mid_side.flac`, `indep.flac` — made for this project from calculated sines and noise, encoded with FFmpeg's FLAC
  encoder (one feature of the format each). Used by `flac.rs` and `audio.rs` tests.
- `sines.m4a`, `sines.aac`, `walk16.m4a`, `walk24.m4a` — made for this project from calculated sines and numbers (the
  latter by `walk` in `src/codec/tests.rs`), encoded with FFmpeg's AAC and ALAC encoders. Used by `codec/tests.rs`.

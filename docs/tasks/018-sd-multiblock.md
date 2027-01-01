## Task: Multi-block SD reads  (PLAN M8.8 "multi-block transfers", M8.10 load time)

### Goal
Big file reads from the microSD card 2–3× faster: whole runs of blocks read with one READ_MULTIPLE_BLOCK (CMD18)
command instead of one command per 512-byte block. Today every file read goes through `embedded-sdmmc`'s
`VolumeManager::read`, which fetches one block at a time through its one-block cache (CMD17 each, then a copy):
~650 KB/s sequential, ~430 KB/s with seeks, on a 16 MHz SPI bus that could move ~2 MB/s. A GeneralUser GS song
(7.5 MB of samples) takes 18 s to load; a whole TimGM6mb (5.7 MB) 9 s.

### Read first
- AGENTS.md (firmware rules: `unsafe` only with `// SAFETY:`; `dev/check.sh`, not `--quick`; rule 12 for the board)
- docs/HARDWARE.md (microSD: SPI0, pins 34–39)
- firmware/src/sd.rs (all of it: `bus`, `volume_manager`, `OpenFile`, `read`, `read_block`)
- firmware/src/main.rs: `load_font`, `load_big`, `CardSource`, the `SdCmd::Play` and `SdCmd::Crc` arms of `sd_task`,
  the PSRAM layout consts (`MSC_BUF_AT`, `TEXT_AT` …, search `const LOAD_MAX`)
- `embedded-sdmmc` 0.10 source (`~/.cargo/registry/src/*/embedded-sdmmc-0.10.0/`): `sdcard/spi.rs` `read` (already
  sends CMD18 for more than one block), `volume_mgr.rs` `read` (the per-block path), `filesystem/directory.rs`
  (`DirEntry::cluster` is public).

### Files
- Change: firmware/src/sd.rs, firmware/src/main.rs
- Don't touch: synth-core, synth-host, the mass-storage (USB drive) code paths except where they share the buffer.

### Behaviour
1. A file opened for fast reading knows its volume's layout: from the FAT boot sector (the volume's first block:
   bytes per sector = 512, sectors per cluster at 0x0D, reserved sectors at 0x0E, number of FATs at 0x10, FAT size
   at 0x24 (FAT32), root cluster at 0x2C), the partition's first LBA (MBR entry 0, bytes 0x1C6.. of block 0), and its
   first cluster (`DirEntry::cluster`). FAT32 only (the card is FAT32, M8.8); anything else uses the old path.
   ```rust
   // The first data block of cluster c (clusters start at 2):
   let lba = part_lba + reserved + fats * fat_size + (c - 2) * sectors_per_cluster;
   // The next cluster: entry c of the FAT (4 bytes, low 28 bits); 0x0FFF_FFF8 and above: the end of the chain.
   let fat_block = part_lba + reserved + (c * 4) / 512;
   let next = u32::from_le_bytes(block[(c * 4 % 512) as usize..][..4].try_into()?) & 0x0FFF_FFFF;
   ```
2. `FastFile::read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), SdError>` fills `buf` from `offset`:
   the unaligned head and tail through single blocks, the whole blocks between in runs of up to `RUN` blocks
   that stay inside one cluster (or run on across clusters that follow each other on the card), each run one
   `vm.device(|c| c.read(&mut blocks, BlockIdx(lba)))` call. It caches the last FAT block read and the cluster it
   is at, so reading on from where it stopped never walks the chain from the start again; a seek backwards walks
   from the first cluster.
3. Blocks land in a buffer of `RUN` `Block`s in the PSRAM (the mass-storage task's 4 KB at `MSC_BUF_AT` is free
   whenever the card is not lent to the PC; `RUN = 8`), never on core 0's stack (6.6 KB, peak 4.5 KB). Copied from
   there to `buf`.
4. `load_font`, `load_big` (through `CardSource`) and the `crc` command use it. The MP3 stream may stay as it is.
5. Each load still gives the other tasks a turn between pieces (`embassy_futures::yield_now`, at most every
   ~8 KB), so USB and the console keep answering.

### Interface
```rust
// firmware/src/sd.rs
pub struct FastFile { /* the OpenFile, the layout, the current cluster and its index, the cached FAT block */ }
impl FastFile {
    pub fn open(bus: &Bus, vm: &Volumes<'_>, path: &str, buf: &'static mut [Block]) -> Result<FastFile, SdError>;
    pub fn len(&self) -> u32;
    pub fn read_at(&mut self, vm: &Volumes<'_>, offset: u32, out: &mut [u8]) -> Result<(), SdError>;
    pub fn close(self, vm: &Volumes<'_>);
}
```

### Tests to add
None on the PC (firmware only). On the board, through the console (`dev/serial.sh ask …`):
1. `crc soundfonts/TimGM6mb.sf2` gives the same crc32 as the PC's copy (`python3 -c "import zlib…"` on
   `builtin/TimGM6mb.sf2`), and the KB/s it prints is at least 1 300 (it was ~650).
2. The same for a file whose clusters are not all in a row (copy a file onto a nearly full or fragmented card, or
   any 30 MB file: `soundfonts/GeneralUser-GS.sf2`).
3. `sf` (TimGM6mb whole) loads in under 5 s; then `play Shadowland.mid` plays as before.
4. `sf soundfonts/GeneralUser-GS.sf2`, then `play MIDI/generaluser/Dance.mid`: the load line shows under 9 s,
   and the song plays as before (0–1 late blocks).

### Dependencies
None.

### Not part of this
SPI faster than 16 MHz (a later step: try 24 MHz once this works); writes; FAT16/exFAT; the MP3 stream.

### Done when
- `dev/check.sh` prints `== all checks passed`.
- The four board checks above pass (results in the report: crc32s, KB/s, load times).
- PLAN.md M8.10 progress note updated with the new load times.

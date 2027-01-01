## Task 018 done: multi-block SD reads  (PLAN M8.8, M8.10)

In a copy of the tree (the board checks below are for the person; nothing here was measured on
the board).

### 1. What changed

- `firmware/src/sd.rs` — new `FastFile` (PLAN M8.8): a file opened for fast reading on a **FAT32** volume.
  `open` reads the MBR (partition's first LBA, entry 0), the FAT boot sector (bytes per sector, sectors per
  cluster at 0x0D, reserved at 0x0E, number of FATs at 0x10, FAT size at 0x24, root cluster at 0x2C) and the
  file's first cluster from its directory entry; anything that isn't a FAT32 volume is an error and the caller
  uses the old path. `read_at(offset, out)` fills `out`: the unaligned head and tail through single blocks, the
  whole blocks between in runs of up to 8 blocks that stay inside one cluster (or run on across clusters that
  follow each other on the card), each run one `vm.device(|d| d.read(..))` call — one CMD18 on SPI, the shared
  open CMD18 on the SD bus. It caches the last FAT block read (128 entries to a block) and walks the chain on
  from where the reads are (backwards: from the first cluster). The run's blocks live in the PSRAM buffer the
  caller passes (8 × 512), never on core 0's stack. `len`, `is_empty`, `close`.
- `firmware/src/main.rs` —
  - `msc_blocks()`: the mass-storage task's 4 KB block buffer (`MSC_BUF_AT`), free while the card is not lent
    (every file command runs only then), as the `FastFile` work space.
  - `load_font`: the fast way when the file is on a FAT32 volume, else the old one; one read loop either way,
    4 KB at a time with `yield_now` between.
  - `SdCmd::Crc`: the fast way (4 KB pieces through the text region, as `sd speed` uses it) with the old
    `sd::read` as the fallback.
  - `load_big`: the font opened as `FastFile` when possible (`CardSource` gained an optional fast file and a
    position; `copy_samples`/`decode_sf3`/`load_gen_from` take it mutably now). The MIDI file stays on the old
    path (it is small and its `OpenFile` is closed before the font's fast file is opened — only one volume can
    be open at a time).
  - `load_gen`, `check_big_font` and the start-up font probe are unchanged in behaviour (old path; they are not
    in this task's list).

### 2. Tests

None on the PC (the task names no tests: firmware only). The behaviour is what a person must check on the
board (section 5); nothing in the host tests can see the card.

### 3. `dev/check.sh`

```
== all checks passed
```

(Firmware built for the RP2350, UF2 written; flash 2039.2 KB of 14336 KB; static RAM 509.1 KB of 520 KB.)

### 4. Tests still failing

None.

### 5. What a person must check on the board (rule 12)

The four board checks from the task, through the console:

1. `crc soundfonts/TimGM6mb.sf2` — same crc32 as the PC's copy, and the printed KB/s at least 1 300 (it was ~650).
2. The same for a file whose clusters are not all in a row (`soundfonts/GeneralUser-GS.sf2`, or a copy onto a
   nearly full card).
3. `sf` (TimGM6mb whole) loads in under 5 s; then `play Shadowland.mid` plays as before.
4. `sf soundfonts/GeneralUser-GS.sf2`, then `play MIDI/generaluser/Dance.mid`: the load line shows under 9 s,
   and the song plays as before (0–1 late blocks).

Also worth a look: core 0's stack under `FastFile::open` (a single 512-byte buffer plus the directory walk, under
the console's commands) and under `crc`/`sf` of a big file (the load loops add a few hundred bytes at most).

### 6. Decisions and anything unsure

- **The task's `DirEntry::cluster` can't be read as a number**: `embedded_sdmmc`'s `ClusterId` is
  `pub struct ClusterId(pub(crate) u32)` — no public getter, no `From`. `FastFile::open` instead reads the
  file's short directory entry (its public `entry_block`/`entry_offset`) and takes the first cluster from the
  entry's bytes (the high 16-bit word at 20, the low at 26, little-endian), as the library itself writes it.
- **Only one volume can be open at a time** (`embedded_sdmmc`'s `MAX_VOLUMES = 1`). So `FastFile::open` does its
  directory walk with a volume of its own and closes it before opening the file (kept open through the
  `OpenFile` it holds, released by `close`). In `load_big` the fast path therefore doesn't keep the font's
  `OpenFile` at all (it would clash with the `FastFile`'s volume); the slow fallback does.
- The first cluster is checked to be a normal cluster (`2..0x0FFF_FFF8`); a 0-byte file (cluster 0) is refused
  and goes the old path.
- The `crc` command reads its 4 KB pieces from the text region in the PSRAM (the same place `sd speed` uses,
  one command at a time) rather than a 4 KB stack buffer (core 0's stack is 6.6 KB).
- PLAN.md M8.10 was not updated (its progress note wants the new load times, which the board checks above give;
  nothing was measured).

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copied from fruitjam-emu `crates/emu-core/src/fs/exfat.rs` (DECISIONS D-2 there).
//!
//! Read-only exFAT (UI-9, SPEC §14.1), after Microsoft's "exFAT file system specification" (2019).
//!
//! SD cards over 32 GB come formatted exFAT. The board only reads the card (folder listings, loading files), so this
//! is read-only, allocation-free and panic-free on any bytes: every length and cluster number from the card is
//! checked, every chain walk is bounded by the volume's cluster count and stops at a loop (found within a few
//! clusters), and every directory scan stops at 256 MB (`DIR_MAX`).
//!
//! What it does: finds the volume (an exFAT boot sector at LBA 0, a "superfloppy", or in one of the four MBR
//! partitions; GPT is not read), requires 512-byte sectors, walks directories (File / Stream Extension / File Name
//! entry sets, checked with their set checksum; deleted and unknown entries skipped), resolves `/a/b/c` paths with
//! ASCII-only case folding (the volume's up-case table is not read: non-ASCII letters must match exactly), and
//! reads files sequentially, contiguous (`NoFatChain`) or through the FAT. Names come out as UTF-8 (characters
//! outside the BMP and unpaired surrogates become `?`).

/// A block that couldn't be read (reported as [`ExfatError::Io`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockError;

/// A card (or image) read 512 bytes at a time. The firmware implements it on the SPI card.
pub trait BlockDevice {
    /// Reads block `lba` (byte offset `lba * 512`) into `out`.
    fn read_block(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), BlockError>;
}

/// What can go wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExfatError {
    /// No exFAT boot sector at LBA 0 or in an MBR partition.
    NotExfat,
    /// exFAT, but in a form not read here (sectors other than 512 bytes).
    Unsupported,
    /// A path component longer than exFAT allows (255 characters).
    BadPath,
    NotFound,
    /// A path goes through, or lists, a file.
    NotADirectory,
    /// A folder (or the root) was opened as a file.
    IsADirectory,
    /// Inconsistent structures: clusters out of range, a chain that loops or ends early, impossible sizes.
    Corrupt,
    /// The device failed to read a block.
    Io,
}

const SECTOR: u64 = 512;
/// The longest name in UTF-8 bytes (255 UTF-16 units, each at most 3 bytes).
const NAME_MAX: usize = 255 * 3;
/// FAT entry: end of a cluster chain.
const END_OF_CHAIN: u32 = 0xFFFF_FFFF;
/// File attribute: a directory.
const ATTR_DIRECTORY: u16 = 0x10;
/// Stream Extension flag: the clusters are contiguous and the FAT is not used.
const NO_FAT_CHAIN: u8 = 0x02;
/// The largest directory the specification allows (bytes): a scan stops there, the root's too (its length isn't
/// recorded), so a corrupt directory can't keep the card busy for the whole volume.
pub const DIR_MAX: u64 = 256 << 20;

fn le16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2)
        .and_then(|x| x.try_into().ok())
        .map_or(0, u16::from_le_bytes)
}

fn le32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .and_then(|x| x.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

fn le64(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8)
        .and_then(|x| x.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

fn read(dev: &mut dyn BlockDevice, lba: u32, out: &mut [u8; 512]) -> Result<(), ExfatError> {
    dev.read_block(lba, out).map_err(|BlockError| ExfatError::Io)
}

fn is_exfat(boot: &[u8; 512]) -> bool {
    boot.get(3..11) == Some(b"EXFAT   ".as_slice())
}

/// One sector kept between calls (the FAT sector last looked at, or a partly read data sector).
struct Cache {
    lba: Option<u32>,
    buf: [u8; 512],
}

impl Cache {
    const fn new() -> Self {
        Cache {
            lba: None,
            buf: [0; 512],
        }
    }

    fn load(&mut self, dev: &mut dyn BlockDevice, lba: u32) -> Result<&[u8; 512], ExfatError> {
        if self.lba != Some(lba) {
            self.lba = None;
            read(dev, lba, &mut self.buf)?;
            self.lba = Some(lba);
        }
        Ok(&self.buf)
    }
}

/// A mounted exFAT volume: where its FAT and cluster heap are. Small and `Copy`; mount again after a card swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exfat {
    /// First sector of the FAT in use (absolute LBA).
    fat_lba: u32,
    /// First sector of cluster 2 (absolute LBA).
    heap_lba: u32,
    cluster_count: u32,
    /// log2(sectors per cluster).
    spc_shift: u8,
    root: u32,
}

/// Where a chain of clusters starts and how to follow it.
#[derive(Clone, Copy, Debug)]
struct Chain {
    first: u32,
    contiguous: bool,
    cluster: u32,
    /// How many clusters after `first` `cluster` is.
    index: u32,
    /// Loop detection through the FAT (Brent's): a cluster seen earlier, and the steps taken since it was marked
    /// (the mark moves forward at each power of two). A chain that comes back to the mark loops: found within about
    /// twice the clusters up to and around the loop, not after the whole volume.
    mark: u32,
    power: u32,
    steps: u32,
}

impl Chain {
    fn new(first: u32, contiguous: bool) -> Self {
        Chain {
            first,
            contiguous,
            cluster: first,
            index: 0,
            mark: first,
            power: 1,
            steps: 0,
        }
    }
}

/// A directory entry, as the path walk and the listing see it.
#[derive(Clone, Copy, Debug)]
struct Info {
    dir: bool,
    first: u32,
    contiguous: bool,
    len: u64,
    valid: u64,
}

/// Where a directory's entries are: the root (a FAT chain of unknown length) or a folder's stream.
#[derive(Clone, Copy, Debug)]
struct DirLoc {
    first: u32,
    contiguous: bool,
    /// Bytes of entries (`None`: up to the end of the chain).
    len: Option<u64>,
}

/// What one 32-byte directory entry meant.
enum Step {
    /// The end-of-directory marker.
    End,
    /// Nothing to report yet.
    Nothing,
    /// A complete, checked entry set.
    Entry,
}

/// Collects one File entry set across 32-byte entries (which may span sectors and clusters).
struct SetParser {
    /// Secondary entries still to come (0: not in a set).
    remaining: u8,
    total: u8,
    expected_sum: u16,
    sum: u16,
    attrs: u16,
    flags: u8,
    first: u32,
    len: u64,
    valid: u64,
    /// Name length in UTF-16 units (from the Stream Extension), and how many were collected.
    name_units: u8,
    got_units: u8,
    name: [u8; NAME_MAX],
    name_bytes: usize,
}

impl SetParser {
    fn new() -> Self {
        SetParser {
            remaining: 0,
            total: 0,
            expected_sum: 0,
            sum: 0,
            attrs: 0,
            flags: 0,
            first: 0,
            len: 0,
            valid: 0,
            name_units: 0,
            got_units: 0,
            name: [0; NAME_MAX],
            name_bytes: 0,
        }
    }

    fn add_sum(&mut self, e: &[u8], skip_sum_field: bool) {
        for (i, &b) in e.iter().enumerate() {
            if skip_sum_field && (i == 2 || i == 3) {
                continue;
            }
            self.sum = self.sum.rotate_right(1).wrapping_add(u16::from(b));
        }
    }

    fn push_unit(&mut self, unit: u16) {
        let c = char::from_u32(u32::from(unit)).unwrap_or('?');
        let mut tmp = [0u8; 4];
        let s = c.encode_utf8(&mut tmp);
        if let Some(dst) = self.name.get_mut(self.name_bytes..self.name_bytes + s.len()) {
            dst.copy_from_slice(s.as_bytes());
            self.name_bytes += s.len();
        }
    }

    fn step(&mut self, e: &[u8]) -> Step {
        let ty = e.first().copied().unwrap_or(0);
        if ty == 0x00 {
            return Step::End;
        }
        if ty & 0x80 == 0 {
            // Unused or deleted: it breaks any set in progress.
            self.remaining = 0;
            return Step::Nothing;
        }
        if ty & 0x40 == 0 {
            // A primary entry: a File entry starts a set; others (bitmap, up-case, label, GUID...) are skipped.
            self.remaining = 0;
            let count = e.get(1).copied().unwrap_or(0);
            if ty == 0x85 && (2..=18).contains(&count) {
                self.remaining = count;
                self.total = count;
                self.expected_sum = le16(e, 2);
                self.sum = 0;
                self.add_sum(e, true);
                self.attrs = le16(e, 4);
                self.name_units = 0;
                self.got_units = 0;
                self.name_bytes = 0;
            }
            return Step::Nothing;
        }
        if self.remaining == 0 {
            return Step::Nothing;
        }
        self.add_sum(e, false);
        if self.remaining == self.total {
            // The first secondary must be the Stream Extension.
            if ty != 0xC0 {
                self.remaining = 0;
                return Step::Nothing;
            }
            self.flags = e.get(1).copied().unwrap_or(0);
            self.name_units = e.get(3).copied().unwrap_or(0);
            self.valid = le64(e, 8);
            self.first = le32(e, 20);
            self.len = le64(e, 24);
        } else if ty == 0xC1 {
            for k in 0..15 {
                if self.got_units >= self.name_units {
                    break;
                }
                self.push_unit(le16(e, 2 + 2 * k));
                self.got_units += 1;
            }
        }
        self.remaining -= 1;
        if self.remaining == 0
            && self.sum == self.expected_sum
            && self.name_units > 0
            && self.got_units == self.name_units
        {
            return Step::Entry;
        }
        Step::Nothing
    }

    fn name(&self) -> &str {
        core::str::from_utf8(self.name.get(..self.name_bytes).unwrap_or(&[])).unwrap_or("?")
    }

    fn info(&self) -> Info {
        Info {
            dir: self.attrs & ATTR_DIRECTORY != 0,
            first: self.first,
            contiguous: self.flags & NO_FAT_CHAIN != 0,
            len: self.len,
            valid: self.valid.min(self.len),
        }
    }
}

impl Exfat {
    /// Finds and reads the exFAT boot sector: at LBA 0, or at the start of an MBR partition.
    pub fn mount(dev: &mut dyn BlockDevice) -> Result<Exfat, ExfatError> {
        let mut s = [0u8; 512];
        read(dev, 0, &mut s)?;
        if is_exfat(&s) {
            return Self::from_boot(&s, 0);
        }
        if s.get(510..512) == Some([0x55, 0xAA].as_slice()) {
            let mut b = [0u8; 512];
            for i in 0..4 {
                let e = 446 + 16 * i;
                let ty = s.get(e + 4).copied().unwrap_or(0);
                let start = le32(&s, e + 8);
                // 0x07 is exFAT (and NTFS); any type whose first sector says "EXFAT" is taken.
                if ty == 0 || start == 0 {
                    continue;
                }
                if read(dev, start, &mut b).is_ok() && is_exfat(&b) {
                    return Self::from_boot(&b, start);
                }
            }
        }
        Err(ExfatError::NotExfat)
    }

    fn from_boot(b: &[u8; 512], start: u32) -> Result<Exfat, ExfatError> {
        let bps_shift = b.get(108).copied().unwrap_or(0);
        let spc_shift = b.get(109).copied().unwrap_or(0);
        let fats = b.get(110).copied().unwrap_or(0);
        let flags = le16(b, 106);
        let fat_offset = le32(b, 80);
        let fat_length = le32(b, 84);
        let heap_offset = le32(b, 88);
        let cluster_count = le32(b, 92);
        let root = le32(b, 96);
        if bps_shift != 9 {
            return Err(if (9..=12).contains(&bps_shift) {
                ExfatError::Unsupported
            } else {
                ExfatError::Corrupt
            });
        }
        // At most 32 MB clusters (25 - 9); 1 or 2 FATs; the FAT covers every cluster; the heap fits in 32-bit LBAs.
        let fat_entries = u64::from(fat_length) * (SECTOR / 4);
        let heap_end = u64::from(start) + u64::from(heap_offset) + (u64::from(cluster_count) << spc_shift.min(16));
        if spc_shift > 16
            || !(1..=2).contains(&fats)
            || fat_offset < 24
            || cluster_count == 0
            || fat_entries < u64::from(cluster_count) + 2
            || heap_end > u64::from(u32::MAX)
        {
            return Err(ExfatError::Corrupt);
        }
        // ActiveFat (volume flags bit 0) selects the second FAT when there are two.
        let active = if fats == 2 && flags & 1 != 0 { fat_length } else { 0 };
        let fat_lba = start
            .checked_add(fat_offset)
            .and_then(|x| x.checked_add(active))
            .ok_or(ExfatError::Corrupt)?;
        let heap_lba = start.checked_add(heap_offset).ok_or(ExfatError::Corrupt)?;
        let fs = Exfat {
            fat_lba,
            heap_lba,
            cluster_count,
            spc_shift,
            root,
        };
        if !fs.valid_cluster(root) {
            return Err(ExfatError::Corrupt);
        }
        Ok(fs)
    }

    fn valid_cluster(&self, c: u32) -> bool {
        c >= 2 && c - 2 < self.cluster_count
    }

    fn cluster_bytes(&self) -> u64 {
        SECTOR << self.spc_shift
    }

    /// The first sector of cluster `c`.
    fn cluster_lba(&self, c: u32) -> Result<u32, ExfatError> {
        if !self.valid_cluster(c) {
            return Err(ExfatError::Corrupt);
        }
        // In range: `from_boot` checked that the whole heap ends below 2^32 sectors.
        u32::try_from(u64::from(self.heap_lba) + (u64::from(c - 2) << self.spc_shift)).map_err(|_| ExfatError::Corrupt)
    }

    /// Moves `chain` to its next cluster: `false` at the end of a FAT chain. A chain longer than the volume (a loop)
    /// or leaving the heap is `Corrupt`.
    fn advance(&self, chain: &mut Chain, dev: &mut dyn BlockDevice, cache: &mut Cache) -> Result<bool, ExfatError> {
        if chain.index >= self.cluster_count {
            return Err(ExfatError::Corrupt);
        }
        let next = if chain.contiguous {
            chain.cluster.wrapping_add(1)
        } else {
            let c = chain.cluster;
            if !self.valid_cluster(c) {
                return Err(ExfatError::Corrupt);
            }
            let lba = self.fat_lba.checked_add(c / 128).ok_or(ExfatError::Corrupt)?;
            let v = le32(cache.load(dev, lba)?, ((c % 128) * 4) as usize);
            if v == END_OF_CHAIN {
                return Ok(false);
            }
            if v == chain.mark {
                // Back to a cluster already in the chain: a loop.
                return Err(ExfatError::Corrupt);
            }
            chain.steps += 1;
            if chain.steps >= chain.power {
                chain.mark = v;
                chain.power = chain.power.saturating_mul(2);
                chain.steps = 0;
            }
            v
        };
        if !self.valid_cluster(next) {
            return Err(ExfatError::Corrupt);
        }
        chain.cluster = next;
        chain.index += 1;
        Ok(true)
    }

    /// Calls `f` with each complete entry set of `dir` (name and what it is) until it returns `true`.
    fn walk(
        &self,
        dev: &mut dyn BlockDevice,
        dir: DirLoc,
        parser: &mut SetParser,
        f: &mut dyn FnMut(&str, Info) -> bool,
    ) -> Result<(), ExfatError> {
        if dir.first == 0 && dir.len.unwrap_or(1) == 0 {
            return Ok(());
        }
        let mut chain = Chain::new(dir.first, dir.contiguous);
        let mut cache = Cache::new();
        let mut offset = 0u64;
        // Bounded: by the directory's length and by `DIR_MAX`; `advance` finds loops in the chain.
        loop {
            let lba = self.cluster_lba(chain.cluster)?;
            for s in 0..(1u32 << self.spc_shift) {
                if dir.len.is_some_and(|len| offset >= len) {
                    return Ok(());
                }
                if offset >= DIR_MAX {
                    // No end within the largest directory there can be (the root, or a length past `DIR_MAX`).
                    return Err(ExfatError::Corrupt);
                }
                let sector = cache.load(dev, lba.wrapping_add(s))?;
                for e in sector.as_chunks::<32>().0 {
                    match parser.step(e) {
                        Step::End => return Ok(()),
                        Step::Nothing => {}
                        Step::Entry => {
                            if f(parser.name(), parser.info()) {
                                return Ok(());
                            }
                        }
                    }
                }
                offset += SECTOR;
            }
            if dir.len.is_some_and(|len| offset >= len) || !self.advance(&mut chain, dev, &mut cache)? {
                return Ok(());
            }
        }
    }

    fn root_dir(&self) -> DirLoc {
        DirLoc {
            first: self.root,
            contiguous: false,
            len: None,
        }
    }

    /// What `path` names (`None`: the root).
    fn lookup(&self, dev: &mut dyn BlockDevice, path: &str) -> Result<Option<Info>, ExfatError> {
        let mut parser = SetParser::new();
        let mut current: Option<Info> = None;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if part.chars().count() > 255 {
                return Err(ExfatError::BadPath);
            }
            let dir = match current {
                None => self.root_dir(),
                Some(i) if i.dir => DirLoc {
                    first: i.first,
                    contiguous: i.contiguous,
                    len: Some(i.len),
                },
                Some(_) => return Err(ExfatError::NotADirectory),
            };
            let mut found = None;
            self.walk(dev, dir, &mut parser, &mut |name, info| {
                // ASCII case folding only (the up-case table is not read).
                if name.eq_ignore_ascii_case(part) {
                    found = Some(info);
                    true
                } else {
                    false
                }
            })?;
            current = Some(found.ok_or(ExfatError::NotFound)?);
        }
        Ok(current)
    }

    /// Lists the folder at `path` (`/`-separated, any ASCII case; empty or `/`: the root): `f(name, size, is_dir)`
    /// per entry, in directory order.
    pub fn list(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        mut f: impl FnMut(&str, u64, bool),
    ) -> Result<(), ExfatError> {
        let dir = match self.lookup(dev, path)? {
            None => self.root_dir(),
            Some(i) if i.dir => DirLoc {
                first: i.first,
                contiguous: i.contiguous,
                len: Some(i.len),
            },
            Some(_) => return Err(ExfatError::NotADirectory),
        };
        let mut parser = SetParser::new();
        self.walk(dev, dir, &mut parser, &mut |name, info| {
            f(name, info.len, info.dir);
            false
        })
    }

    /// Opens the file at `path` for reading.
    pub fn open(&self, dev: &mut dyn BlockDevice, path: &str) -> Result<File, ExfatError> {
        match self.lookup(dev, path)? {
            None => Err(ExfatError::IsADirectory),
            Some(i) if i.dir => Err(ExfatError::IsADirectory),
            Some(i) => {
                let clusters = i.len.div_ceil(self.cluster_bytes());
                if clusters > u64::from(self.cluster_count) {
                    return Err(ExfatError::Corrupt);
                }
                Ok(File {
                    fs: *self,
                    chain: Chain::new(i.first, i.contiguous),
                    len: i.len,
                    valid: i.valid,
                    pos: 0,
                    cache: Cache::new(),
                })
            }
        }
    }
}

/// A file being read (sequentially; [`File::seek`] moves). Holds one sector of cache (the FAT sector last used, or
/// a data sector read in part), so about 560 bytes.
pub struct File {
    fs: Exfat,
    chain: Chain,
    len: u64,
    /// ValidDataLength: bytes after it read as zeros.
    valid: u64,
    pos: u64,
    cache: Cache,
}

impl File {
    /// Its length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The read position.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Moves the read position to `offset` (at most the length). The next read walks the chain there.
    pub fn seek(&mut self, offset: u64) {
        self.pos = offset.min(self.len);
        let index = self.pos >> (9 + u32::from(self.fs.spc_shift));
        if index < u64::from(self.chain.index) {
            self.chain = Chain::new(self.chain.first, self.chain.contiguous);
        }
    }

    /// Reads the next bytes into `buf`: how many (0 at the end).
    pub fn read(&mut self, dev: &mut dyn BlockDevice, buf: &mut [u8]) -> Result<usize, ExfatError> {
        let shift = 9 + u32::from(self.fs.spc_shift);
        let cluster_mask = (1u64 << shift) - 1;
        let mut done = 0usize;
        // Bounded: each pass moves at least one byte, at most `buf.len()` passes.
        while done < buf.len() && self.pos < self.len {
            let index = self.pos >> shift;
            while u64::from(self.chain.index) < index {
                if !self.fs.advance(&mut self.chain, dev, &mut self.cache)? {
                    return Err(ExfatError::Corrupt);
                }
            }
            // `pos & cluster_mask` < 2^25, so the sector within the cluster fits a u32.
            let lba = self
                .fs
                .cluster_lba(self.chain.cluster)?
                .wrapping_add(((self.pos & cluster_mask) / SECTOR) as u32);
            let off = (self.pos % SECTOR) as usize;
            let left_in_file = usize::try_from(self.len - self.pos).unwrap_or(usize::MAX);
            let n = (512 - off).min(buf.len() - done).min(left_in_file);
            let Some(dst) = buf.get_mut(done..done + n) else {
                return Err(ExfatError::Corrupt);
            };
            if off == 0 && n == 512 {
                // A whole sector: straight into the caller's buffer.
                let whole: &mut [u8; 512] = dst.try_into().map_err(|_| ExfatError::Corrupt)?;
                read(dev, lba, whole)?;
            } else {
                let sector = self.cache.load(dev, lba)?;
                let src = sector.get(off..off + n).ok_or(ExfatError::Corrupt)?;
                dst.copy_from_slice(src);
            }
            // Past ValidDataLength the contents are undefined: zeros, as the specification asks.
            if self.pos + n as u64 > self.valid {
                let from = usize::try_from(self.valid.saturating_sub(self.pos)).unwrap_or(n);
                if let Some(z) = dst.get_mut(from..) {
                    z.fill(0);
                }
            }
            self.pos += n as u64;
            done += n;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests;

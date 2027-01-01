// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copied from fruitjam-emu `crates/emu-core/src/fs/exfat/tests.rs` (DECISIONS D-2 there).
//!
//! exFAT tests on images built here byte by byte: 512-byte sectors, 4 KB clusters, a 2 MB volume.

use super::*;
use std::{string::String, vec, vec::Vec};

const SPC_SHIFT: u8 = 3;
const CB: usize = 4096;
const VOL_SECTORS: u32 = 4096;
const FAT_OFFSET: u32 = 32;
const FAT_LENGTH: u32 = 8;
const HEAP_OFFSET: u32 = 64;
const CLUSTERS: u32 = (VOL_SECTORS - HEAP_OFFSET) >> SPC_SHIFT;
const MBR_START: u32 = 63;

#[derive(Clone, Copy)]
enum Layout {
    /// NoFatChain: consecutive clusters, FAT entries left zero.
    Contig,
    /// Every other cluster, in descending order, linked through the FAT.
    Frag,
}

enum Node {
    File(Vec<u16>, Vec<u8>, Layout),
    Dir(Vec<u16>, Vec<Node>, Layout),
    /// A file entry set marked deleted (type bytes with bit 7 clear).
    Deleted(Vec<u16>),
}

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn file(name: &str, data: Vec<u8>, layout: Layout) -> Node {
    Node::File(u(name), data, layout)
}

fn dir(name: &str, children: Vec<Node>, layout: Layout) -> Node {
    Node::Dir(u(name), children, layout)
}

/// Bytes that differ per file and per position (so misplaced sectors show).
fn pattern(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8) ^ ((i >> 8) as u8).wrapping_mul(31) ^ seed)
        .collect()
}

fn put16(v: &mut [u8], o: usize, x: u16) {
    v[o..o + 2].copy_from_slice(&x.to_le_bytes());
}
fn put32(v: &mut [u8], o: usize, x: u32) {
    v[o..o + 4].copy_from_slice(&x.to_le_bytes());
}
fn put64(v: &mut [u8], o: usize, x: u64) {
    v[o..o + 8].copy_from_slice(&x.to_le_bytes());
}

/// A File + Stream Extension + File Name entry set, with its checksum.
fn entry_set(name: &[u16], attrs: u16, first: u32, len: u64, contiguous: bool) -> Vec<u8> {
    let names = name.len().div_ceil(15);
    let count = 1 + names;
    let mut v = vec![0u8; 32 * (1 + count)];
    v[0] = 0x85;
    v[1] = count as u8;
    put16(&mut v, 4, attrs);
    v[32] = 0xC0;
    v[33] = 0x01 | if contiguous { NO_FAT_CHAIN } else { 0 };
    v[35] = name.len() as u8;
    put64(&mut v, 40, len);
    put32(&mut v, 52, first);
    put64(&mut v, 56, len);
    for i in 0..names {
        let e = 64 + 32 * i;
        v[e] = 0xC1;
        for k in 0..15 {
            if let Some(&c) = name.get(i * 15 + k) {
                put16(&mut v, e + 2 + 2 * k, c);
            }
        }
    }
    fix_sum(&mut v);
    v
}

/// Sets the checksum of the entry set `v`.
fn fix_sum(v: &mut [u8]) {
    let mut sum = 0u16;
    for (i, &b) in v.iter().enumerate() {
        if i != 2 && i != 3 {
            sum = sum.rotate_right(1).wrapping_add(u16::from(b));
        }
    }
    put16(v, 2, sum);
}

struct Img {
    data: Vec<u8>,
    /// Byte offset of the volume.
    base: usize,
    next: u32,
    /// Clusters of the root directory, in chain order.
    root: Vec<u32>,
}

impl Img {
    fn fat_set(&mut self, c: u32, v: u32) {
        let o = self.base + FAT_OFFSET as usize * 512 + c as usize * 4;
        put32(&mut self.data, o, v);
    }

    fn cluster_off(&self, c: u32) -> usize {
        self.base + (HEAP_OFFSET as usize + (((c - 2) as usize) << SPC_SHIFT)) * 512
    }

    fn alloc(&mut self, n: usize, layout: Layout) -> Vec<u32> {
        let n = n as u32;
        match layout {
            Layout::Contig => {
                let v: Vec<u32> = (self.next..self.next + n).collect();
                self.next += n;
                v
            }
            Layout::Frag => {
                let mut v: Vec<u32> = (0..n).map(|i| self.next + 2 * i).collect();
                v.reverse();
                self.next += 2 * n;
                for w in v.windows(2) {
                    self.fat_set(w[0], w[1]);
                }
                if let Some(&last) = v.last() {
                    self.fat_set(last, END_OF_CHAIN);
                }
                v
            }
        }
    }

    fn write(&mut self, clusters: &[u32], bytes: &[u8]) {
        for (i, chunk) in bytes.chunks(CB).enumerate() {
            let o = self.cluster_off(clusters[i]);
            self.data[o..o + chunk.len()].copy_from_slice(chunk);
        }
    }

    /// Stores `bytes` in new clusters: (first cluster, contiguous, clusters).
    fn place(&mut self, bytes: &[u8], layout: Layout) -> (u32, bool, Vec<u32>) {
        if bytes.is_empty() {
            return (0, matches!(layout, Layout::Contig), Vec::new());
        }
        let clusters = self.alloc(bytes.len().div_ceil(CB), layout);
        self.write(&clusters, bytes);
        (clusters[0], matches!(layout, Layout::Contig), clusters)
    }

    /// The entries of a folder holding `nodes` (their contents placed on the way).
    fn entries(&mut self, nodes: &[Node]) -> Vec<u8> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                Node::File(name, data, layout) => {
                    let (first, contig, _) = self.place(data, *layout);
                    out.extend(entry_set(name, 0x20, first, data.len() as u64, contig));
                }
                Node::Dir(name, children, layout) => {
                    let bytes = self.entries(children);
                    let (first, contig, _) = self.place(&bytes, *layout);
                    out.extend(entry_set(name, ATTR_DIRECTORY, first, bytes.len() as u64, contig));
                }
                Node::Deleted(name) => {
                    let (first, contig, _) = self.place(&[0xEE; 100], Layout::Contig);
                    let mut set = entry_set(name, 0x20, first, 100, contig);
                    for e in set.chunks_mut(32) {
                        e[0] &= 0x7F;
                    }
                    // A checksum that matches: only the in-use bit marks it deleted.
                    fix_sum(&mut set);
                    out.extend(set);
                }
            }
        }
        out
    }
}

/// An exFAT image holding `nodes` in its root; with an MBR (the volume at LBA 63) or without.
fn build(nodes: &[Node], mbr: bool) -> Img {
    let start = if mbr { MBR_START } else { 0 };
    let mut img = Img {
        data: vec![0u8; (start + VOL_SECTORS) as usize * 512],
        base: start as usize * 512,
        next: 2,
        root: Vec::new(),
    };
    img.fat_set(0, 0xFFFF_FFF8);
    img.fat_set(1, END_OF_CHAIN);
    let bitmap = img.alloc(1, Layout::Contig)[0];
    let upcase = img.alloc(1, Layout::Contig)[0];
    let o = img.cluster_off(upcase);
    img.data[o..o + 256].fill(0x41);

    let mut root = vec![0u8; 96];
    // Volume label "CARD".
    root[0] = 0x83;
    root[1] = 4;
    for (i, c) in u("CARD").iter().enumerate() {
        put16(&mut root, 2 + 2 * i, *c);
    }
    // Allocation bitmap and up-case table (flags, first cluster, length).
    root[32] = 0x81;
    put32(&mut root, 32 + 20, bitmap);
    put64(&mut root, 32 + 24, u64::from(CLUSTERS).div_ceil(8));
    root[64] = 0x82;
    put32(&mut root, 64 + 4, 0x1234_5678);
    put32(&mut root, 64 + 20, upcase);
    put64(&mut root, 64 + 24, 256);
    root.extend(img.entries(nodes));
    root.push(0); // the end marker (the rest of the cluster is zero too)
    let (first, _, clusters) = img.place(&root, Layout::Frag);
    img.root = clusters;

    let b = img.base;
    let s = &mut img.data[b..b + 512];
    s[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
    s[3..11].copy_from_slice(b"EXFAT   ");
    put64(s, 72, VOL_SECTORS as u64);
    put32(s, 80, FAT_OFFSET);
    put32(s, 84, FAT_LENGTH);
    put32(s, 88, HEAP_OFFSET);
    put32(s, 92, CLUSTERS);
    put32(s, 96, first);
    put16(s, 104, 0x0100);
    s[108] = 9;
    s[109] = SPC_SHIFT;
    s[110] = 1;
    s[510] = 0x55;
    s[511] = 0xAA;
    if mbr {
        let p = 446;
        img.data[p + 4] = 0x07;
        put32(&mut img.data, p + 8, MBR_START);
        put32(&mut img.data, p + 12, VOL_SECTORS);
        img.data[510] = 0x55;
        img.data[511] = 0xAA;
    }
    img
}

/// The image as a block device; blocks past its end fail.
struct Mem<'a>(&'a [u8]);

impl BlockDevice for Mem<'_> {
    fn read_block(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), BlockError> {
        let o = lba as usize * 512;
        let s = self.0.get(o..o + 512).ok_or(BlockError)?;
        out.copy_from_slice(s);
        Ok(())
    }
}

fn listing(fs: &Exfat, dev: &mut Mem, path: &str) -> Result<Vec<(String, u64, bool)>, ExfatError> {
    let mut v = Vec::new();
    fs.list(dev, path, |name, size, d| {
        if v.len() < 1000 {
            v.push((String::from(name), size, d));
        }
    })?;
    Ok(v)
}

fn names(v: &[(String, u64, bool)]) -> Vec<&str> {
    v.iter().map(|e| e.0.as_str()).collect()
}

/// Reads all of `path` in `chunk`-byte pieces (bounded: at most len + 2 reads).
fn read_all(fs: &Exfat, dev: &mut Mem, path: &str, chunk: usize) -> Result<Vec<u8>, ExfatError> {
    let mut f = fs.open(dev, path)?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; chunk];
    for _ in 0..f.len() + 2 {
        let n = f.read(dev, &mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
    panic!("read never ended");
}

fn sample() -> Vec<Node> {
    vec![
        file("readme.txt", pattern(1, 100), Layout::Contig),
        file("contig.bin", pattern(2, 3 * CB + 777), Layout::Contig),
        file("frag.bin", pattern(3, 5 * CB + 1), Layout::Frag),
        file("empty", Vec::new(), Layout::Contig),
        Node::Deleted(u("gone.tap")),
        file("A rather long file name.tap", pattern(4, 1000), Layout::Frag),
        dir(
            "spectrum",
            vec![
                dir(
                    "Games",
                    vec![
                        file("manic.tap", pattern(5, 2 * CB), Layout::Contig),
                        file("jsw.z80", pattern(6, 513), Layout::Frag),
                    ],
                    Layout::Frag,
                ),
                file("notes.txt", pattern(7, 10), Layout::Contig),
            ],
            Layout::Contig,
        ),
    ]
}

// REQ: UI-9
#[test]
fn exfat_lists_the_root_without_and_with_an_mbr() {
    for mbr in [false, true] {
        let img = build(&sample(), mbr);
        let mut dev = Mem(&img.data);
        let fs = Exfat::mount(&mut dev).unwrap();
        let v = listing(&fs, &mut dev, "/").unwrap();
        assert_eq!(
            names(&v),
            [
                "readme.txt",
                "contig.bin",
                "frag.bin",
                "empty",
                "A rather long file name.tap",
                "spectrum"
            ],
            "mbr {mbr}"
        );
        assert_eq!(v[1].1, (3 * CB + 777) as u64);
        assert!(!v[1].2);
        assert_eq!(v[3].1, 0);
        assert!(v[5].2, "spectrum is a folder");
        assert_eq!(listing(&fs, &mut dev, "").unwrap(), v);
    }
}

// REQ: UI-9
#[test]
fn exfat_reads_contiguous_and_fragmented_files() {
    let img = build(&sample(), true);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    for (path, seed, len) in [
        ("/readme.txt", 1, 100),
        ("/contig.bin", 2, 3 * CB + 777),
        ("/frag.bin", 3, 5 * CB + 1),
        ("/spectrum/games/jsw.z80", 6, 513),
    ] {
        for chunk in [512, 100, 4096, 9000, 1] {
            let got = read_all(&fs, &mut dev, path, chunk).unwrap();
            assert!(got == pattern(seed, len), "{path} in {chunk}-byte reads");
        }
    }
    let mut f = fs.open(&mut dev, "/empty").unwrap();
    assert_eq!(f.len(), 0);
    assert_eq!(f.read(&mut dev, &mut [0u8; 16]), Ok(0));
}

// REQ: UI-9
#[test]
fn exfat_fragmented_file_follows_the_fat_not_the_cluster_order() {
    let img = build(&[file("frag.bin", pattern(3, 3 * CB), Layout::Frag)], false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    // Claimed contiguous, the same clusters would read in the wrong order; through the FAT they're right.
    assert_eq!(read_all(&fs, &mut dev, "frag.bin", 512).unwrap(), pattern(3, 3 * CB));
    let f = fs.open(&mut dev, "frag.bin").unwrap();
    assert!(!f.chain.contiguous);
}

// REQ: UI-9
#[test]
fn exfat_long_and_non_ascii_names() {
    let long = "This name is far longer than fifteen characters, it takes four entries.tap";
    let mut odd = u("caf\u{e9} \u{1F600} x");
    odd.push(0xD800); // an unpaired surrogate
    let img = build(
        &[
            file(long, pattern(8, 50), Layout::Contig),
            Node::File(odd, pattern(9, 5), Layout::Contig),
        ],
        false,
    );
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let v = listing(&fs, &mut dev, "/").unwrap();
    // U+1F600 is a surrogate pair: each half becomes '?'.
    assert_eq!(names(&v), [long, "caf\u{e9} ?? x?"]);
    let upper = long.to_ascii_uppercase();
    assert_eq!(read_all(&fs, &mut dev, &upper, 64).unwrap(), pattern(8, 50));
}

// REQ: UI-9
#[test]
fn exfat_nested_folders_and_case_insensitive_paths() {
    let img = build(&sample(), false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let v = listing(&fs, &mut dev, "/spectrum").unwrap();
    assert_eq!(names(&v), ["Games", "notes.txt"]);
    assert!(v[0].2);
    let v = listing(&fs, &mut dev, "/SPECTRUM/games/").unwrap();
    assert_eq!(
        v,
        [
            (String::from("manic.tap"), 2 * CB as u64, false),
            (String::from("jsw.z80"), 513, false)
        ]
    );
    assert_eq!(
        read_all(&fs, &mut dev, "Spectrum/GAMES/Manic.TAP", 512).unwrap(),
        pattern(5, 2 * CB)
    );
    assert_eq!(
        read_all(&fs, &mut dev, "//spectrum//notes.txt", 7).unwrap(),
        pattern(7, 10)
    );
}

// REQ: UI-9
#[test]
fn exfat_deleted_entries_are_skipped() {
    let img = build(&sample(), false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let v = listing(&fs, &mut dev, "/").unwrap();
    assert!(!names(&v).contains(&"gone.tap"));
    assert_eq!(fs.open(&mut dev, "/gone.tap").err(), Some(ExfatError::NotFound));
}

// REQ: UI-9
#[test]
fn exfat_bad_set_checksum_is_skipped() {
    let mut img = build(
        &[
            file("a.bin", pattern(1, 10), Layout::Contig),
            file("b.bin", pattern(2, 10), Layout::Contig),
        ],
        false,
    );
    // The first File Name entry of a.bin is the root's 6th entry (label, bitmap, up-case, file, stream, name).
    let o = img.cluster_off(img.root[0]) + 5 * 32 + 2;
    img.data[o] = b'z';
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(names(&listing(&fs, &mut dev, "/").unwrap()), ["b.bin"]);
}

// REQ: UI-9
#[test]
fn exfat_directory_over_several_fat_chained_clusters() {
    // 150 entry sets of 3 entries: 14 KB of root directory, 4 clusters chained through the FAT.
    let nodes: Vec<Node> = (0..150)
        .map(|i| file(&std::format!("file{i:03}.bin"), vec![i as u8; 3], Layout::Contig))
        .collect();
    let img = build(&nodes, false);
    assert_eq!(img.root.len(), 4);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let v = listing(&fs, &mut dev, "/").unwrap();
    assert_eq!(v.len(), 150);
    assert_eq!(v[149].0, "file149.bin");
    assert_eq!(read_all(&fs, &mut dev, "/FILE140.BIN", 512).unwrap(), vec![140u8; 3]);
}

// REQ: UI-9
#[test]
fn exfat_looping_fat_chain_is_corrupt() {
    let nodes: Vec<Node> = (0..150)
        .map(|i| file(&std::format!("file{i:03}.bin"), vec![i as u8; 3], Layout::Contig))
        .collect();
    let mut img = build(&nodes, false);
    let (a, b) = (img.root[0], img.root[1]);
    img.fat_set(b, a); // second cluster back to the first: the end marker is never reached
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(listing(&fs, &mut dev, "/").err(), Some(ExfatError::Corrupt));
    assert_eq!(fs.open(&mut dev, "/nothere").err(), Some(ExfatError::Corrupt));

    // A chain leaving the heap.
    let mut img = build(&nodes, false);
    let a = img.root[0];
    img.fat_set(a, CLUSTERS + 2);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(listing(&fs, &mut dev, "/").err(), Some(ExfatError::Corrupt));

    // A file whose chain ends before its length.
    let mut img = build(&[file("f", pattern(1, 3 * CB), Layout::Frag)], false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let first = fs.open(&mut dev, "f").unwrap().chain.first;
    img.fat_set(first, END_OF_CHAIN);
    let mut dev = Mem(&img.data);
    assert_eq!(read_all(&fs, &mut dev, "f", 4096).err(), Some(ExfatError::Corrupt));
}

// REQ: UI-9
#[test]
fn exfat_path_errors() {
    let img = build(&sample(), false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(fs.open(&mut dev, "/spectrum").err(), Some(ExfatError::IsADirectory));
    assert_eq!(fs.open(&mut dev, "/").err(), Some(ExfatError::IsADirectory));
    assert_eq!(fs.open(&mut dev, "/nope.tap").err(), Some(ExfatError::NotFound));
    assert_eq!(fs.open(&mut dev, "/spectrum/nope/x").err(), Some(ExfatError::NotFound));
    assert_eq!(
        fs.open(&mut dev, "/readme.txt/x").err(),
        Some(ExfatError::NotADirectory)
    );
    assert_eq!(
        listing(&fs, &mut dev, "/readme.txt").err(),
        Some(ExfatError::NotADirectory)
    );
    let long: String = "x".repeat(256);
    assert_eq!(fs.open(&mut dev, &long).err(), Some(ExfatError::BadPath));
}

// REQ: UI-9
#[test]
fn exfat_mount_errors() {
    let mut img = build(&sample(), false);
    // A FAT card (no EXFAT signature, no MBR exFAT partition).
    let mut fat = img.data.clone();
    fat[3..11].copy_from_slice(b"MSDOS5.0");
    assert_eq!(Exfat::mount(&mut Mem(&fat)).err(), Some(ExfatError::NotExfat));
    // 4 KB sectors.
    img.data[108] = 12;
    assert_eq!(Exfat::mount(&mut Mem(&img.data)).err(), Some(ExfatError::Unsupported));
    img.data[108] = 9;
    // A root cluster outside the heap.
    put32(&mut img.data, 96, CLUSTERS + 2);
    assert_eq!(Exfat::mount(&mut Mem(&img.data)).err(), Some(ExfatError::Corrupt));
    // A device that can't read.
    assert_eq!(Exfat::mount(&mut Mem(&[])).err(), Some(ExfatError::Io));
    // An MBR whose partition points past the end of the card.
    let mut img = build(&sample(), true);
    put32(&mut img.data, 446 + 8, 0x7FFF_0000);
    assert_eq!(Exfat::mount(&mut Mem(&img.data)).err(), Some(ExfatError::NotExfat));
}

// REQ: UI-9
#[test]
fn exfat_seek_and_valid_data_length() {
    let mut img = build(&[file("f", pattern(1, 2 * CB + 300), Layout::Frag)], false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let mut f = fs.open(&mut dev, "f").unwrap();
    f.seek(CB as u64 + 10);
    let mut buf = [0u8; 20];
    assert_eq!(f.read(&mut dev, &mut buf), Ok(20));
    assert_eq!(buf[..], pattern(1, 2 * CB + 300)[CB + 10..CB + 30]);
    f.seek(5); // backwards: back to the start of the chain
    assert_eq!(f.read(&mut dev, &mut buf), Ok(20));
    assert_eq!(buf[..], pattern(1, 30)[5..25]);
    f.seek(u64::MAX);
    assert_eq!(f.read(&mut dev, &mut buf), Ok(0));

    // ValidDataLength 100 of 2 * CB + 300: the rest reads as zeros.
    let o = img.cluster_off(img.root[0]) + 4 * 32 + 8;
    put64(&mut img.data, o, 100);
    // Fix the set checksum (entries 3.. of the root: file, stream, name).
    let s = img.cluster_off(img.root[0]) + 3 * 32;
    fix_sum(&mut img.data[s..s + 96]);
    let mut dev = Mem(&img.data);
    let got = read_all(&fs, &mut dev, "f", 64).unwrap();
    assert_eq!(got.len(), 2 * CB + 300);
    assert_eq!(got[..100], pattern(1, 100)[..]);
    assert!(got[100..].iter().all(|&b| b == 0));
}

struct Rng(u32);

impl Rng {
    fn tick(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

/// Mounts, lists and reads whatever is there, bounded; any result but a panic is fine.
fn poke(data: &[u8]) {
    let mut dev = Mem(data);
    let Ok(fs) = Exfat::mount(&mut dev) else {
        return;
    };
    for path in ["/", "/spectrum", "/spectrum/games"] {
        let _ = listing(&fs, &mut dev, path);
    }
    for path in [
        "/contig.bin",
        "/frag.bin",
        "/spectrum/games/jsw.z80",
        "/A rather long file name.tap",
    ] {
        let _ = read_all(&fs, &mut dev, path, 1000);
    }
}

// REQ: UI-9
#[test]
fn exfat_garbage_gives_errors_not_panics() {
    let mut rng = Rng(0x1234_5678);
    // Random bytes, half of them with an exFAT signature and 512-byte sectors planted.
    for i in 0..100 {
        let mut data: Vec<u8> = (0..64 * 512).map(|_| rng.tick() as u8).collect();
        if i % 2 == 0 {
            data[3..11].copy_from_slice(b"EXFAT   ");
            data[108] = 9;
            data[109] = (rng.tick() % 4) as u8;
            data[110] = 1;
            put32(&mut data, 80, 24 + rng.tick() % 8);
            put32(&mut data, 84, 1 + rng.tick() % 8);
            put32(&mut data, 88, 40);
            put32(&mut data, 92, 1 + rng.tick() % 100);
            put32(&mut data, 96, 2 + rng.tick() % 4);
        }
        poke(&data);
    }
    // A good image with a few bytes changed in its metadata (boot sector, FAT, directories).
    let img = build(&sample(), false);
    let end = img.cluster_off(img.next);
    let fat = FAT_OFFSET as usize * 512;
    for _ in 0..300 {
        let mut data = img.data.clone();
        for _ in 0..1 + rng.tick() % 6 {
            let r = rng.tick() as usize;
            let o = match r % 3 {
                0 => r / 3 % 512,
                1 => fat + r / 3 % 512,
                _ => r / 3 % end,
            };
            data[o] = rng.tick() as u8;
        }
        poke(&data);
    }
}

/// An image as a block device that counts its reads and fails after `limit` of them.
struct Counted<'a> {
    data: &'a [u8],
    reads: u32,
    limit: u32,
}

impl BlockDevice for Counted<'_> {
    fn read_block(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), BlockError> {
        self.reads += 1;
        if self.reads > self.limit {
            return Err(BlockError);
        }
        Mem(self.data).read_block(lba, out)
    }
}

// REQ: UI-9
#[test]
fn exfat_a_looping_root_is_found_within_a_few_clusters() {
    // Found on the board (PLAN M8.24): a card left inconsistent by the PC. A loop was only caught after
    // `cluster_count` clusters: on a 128 GB card (~1 M clusters of 128 KB) a scan as long as the whole card.
    let nodes: Vec<Node> = (0..150)
        .map(|i| file(&std::format!("file{i:03}.bin"), vec![i as u8; 3], Layout::Contig))
        .collect();
    let mut img = build(&nodes, false);
    let (a, b) = (img.root[0], img.root[1]);
    img.fat_set(b, a);
    let mut dev = Counted {
        data: &img.data,
        reads: 0,
        limit: 1000,
    };
    let fs = Exfat::mount(&mut dev).unwrap();
    let mut n = 0;
    assert_eq!(fs.list(&mut dev, "/", |_, _, _| n += 1), Err(ExfatError::Corrupt));
    // Three clusters of 8 sectors and their FAT sectors, not 504 clusters.
    assert!(dev.reads < 40, "{} reads", dev.reads);

    // A cluster that points at itself.
    let mut img = build(&nodes, false);
    let a = img.root[0];
    img.fat_set(a, a);
    let mut dev = Counted {
        data: &img.data,
        reads: 0,
        limit: 1000,
    };
    assert_eq!(fs.list(&mut dev, "/", |_, _, _| {}), Err(ExfatError::Corrupt));
    // Found at the first step: one cluster of 8 sectors and its FAT sector.
    assert!(dev.reads <= 10, "{} reads", dev.reads);

    // A loop further on, not through the first clusters: 6 root clusters, the 4th back to the 3rd.
    let nodes: Vec<Node> = (0..250)
        .map(|i| file(&std::format!("file{i:03}.bin"), vec![i as u8; 3], Layout::Contig))
        .collect();
    let mut img = build(&nodes, false);
    assert_eq!(img.root.len(), 6);
    let (c, d) = (img.root[2], img.root[3]);
    img.fat_set(d, c);
    let mut dev = Counted {
        data: &img.data,
        reads: 0,
        limit: 1000,
    };
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(fs.list(&mut dev, "/", |_, _, _| {}), Err(ExfatError::Corrupt));
    assert!(dev.reads < 64, "{} reads", dev.reads);
}

// REQ: UI-9
#[test]
fn exfat_a_file_whose_chain_loops_is_corrupt() {
    // 8 clusters through the FAT; the 4th points back to the 2nd. Its length alone would stop the read after 8
    // clusters, with clusters 2–4 read again in place of 5–8.
    let mut img = build(&[file("f", pattern(1, 8 * CB), Layout::Frag)], false);
    let mut dev = Mem(&img.data);
    let fs = Exfat::mount(&mut dev).unwrap();
    let first = fs.open(&mut dev, "f").unwrap().chain.first;
    // Frag: every other cluster, descending.
    let (second, fourth) = (first - 2, first - 6);
    img.fat_set(fourth, second);
    let mut dev = Mem(&img.data);
    assert_eq!(read_all(&fs, &mut dev, "f", 4096).err(), Some(ExfatError::Corrupt));
}

/// A volume of `clusters` clusters of 32 MB whose root is chained through all of them, every entry an unused one
/// (no end marker): made up on the fly, nothing stored.
struct EndlessRoot {
    clusters: u32,
    reads: u32,
}

const ENDLESS_FAT: u32 = 24;
const ENDLESS_HEAP: u32 = 64;

impl BlockDevice for EndlessRoot {
    fn read_block(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), BlockError> {
        self.reads += 1;
        if self.reads > 600_000 {
            // Past 256 MB of directory and then some: a scan this long is the bug.
            return Err(BlockError);
        }
        out.fill(0);
        if lba == 0 {
            out[3..11].copy_from_slice(b"EXFAT   ");
            put32(out, 80, ENDLESS_FAT);
            put32(out, 84, 8);
            put32(out, 88, ENDLESS_HEAP);
            put32(out, 92, self.clusters);
            put32(out, 96, 2);
            out[108] = 9;
            out[109] = 16;
            out[110] = 1;
        } else if (ENDLESS_FAT..ENDLESS_FAT + 8).contains(&lba) {
            // Cluster c → c + 1, the last one the end.
            for k in 0..128u32 {
                let c = (lba - ENDLESS_FAT) * 128 + k;
                let v = if c + 1 < self.clusters + 2 { c + 1 } else { END_OF_CHAIN };
                put32(out, k as usize * 4, v);
            }
        } else if lba >= ENDLESS_HEAP {
            // Deleted entries (type 0x05): never an end marker.
            out.fill(0x05);
        }
        Ok(())
    }
}

// REQ: UI-9
#[test]
fn exfat_a_root_without_an_end_stops_at_the_largest_directory() {
    // 64 clusters of 32 MB: 2 GB of root without an end marker. The scan stops at 256 MB (DIR_MAX).
    let mut dev = EndlessRoot { clusters: 64, reads: 0 };
    let fs = Exfat::mount(&mut dev).unwrap();
    assert_eq!(fs.list(&mut dev, "/", |_, _, _| {}), Err(ExfatError::Corrupt));
    assert!(u64::from(dev.reads) <= DIR_MAX / 512 + 16, "{} reads", dev.reads);
}

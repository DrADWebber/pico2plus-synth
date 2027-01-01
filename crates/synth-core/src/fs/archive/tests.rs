// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Archive tests on .zip, .tar.gz and .gz files built here (deflate data from miniz_oxide's own compressor).

use super::*;
use std::{boxed::Box, string::String, vec, vec::Vec};

fn deflate(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(data, 6)
}

fn ws() -> Box<Workspace> {
    Box::new(Workspace::new())
}

// ---------------------------------------------------------------------------------------------------------------
// Builders.

struct ZipEntry {
    name: Vec<u8>,
    data: Vec<u8>,
    method: u16,
    flags: u16,
}

fn ze(name: &str, data: &[u8], method: u16) -> ZipEntry {
    ZipEntry {
        name: name.as_bytes().to_vec(),
        data: data.to_vec(),
        method,
        flags: 0,
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// A zip with these entries and an EOCD comment.
fn zip_with_comment(entries: &[ZipEntry], comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let packed = if e.method == 8 {
            deflate(&e.data)
        } else {
            e.data.clone()
        };
        let crc = crc32(&e.data);
        let offset = out.len() as u32;
        out.extend_from_slice(b"PK\x03\x04");
        put16(&mut out, 20);
        put16(&mut out, e.flags);
        put16(&mut out, e.method);
        put32(&mut out, 0); // time, date
        put32(&mut out, crc);
        put32(&mut out, packed.len() as u32);
        put32(&mut out, e.data.len() as u32);
        put16(&mut out, e.name.len() as u16);
        put16(&mut out, 4); // a local extra field the central one doesn't have
        out.extend_from_slice(&e.name);
        out.extend_from_slice(&[0xAA, 0xBB, 0, 0]);
        out.extend_from_slice(&packed);

        central.extend_from_slice(b"PK\x01\x02");
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, e.flags);
        put16(&mut central, e.method);
        put32(&mut central, 0);
        put32(&mut central, crc);
        put32(&mut central, packed.len() as u32);
        put32(&mut central, e.data.len() as u32);
        put16(&mut central, e.name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 3); // file comment
        put16(&mut central, 0); // disk
        put16(&mut central, 0);
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(&e.name);
        central.extend_from_slice(b"hey");
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, central.len() as u32);
    put32(&mut out, cd_offset);
    put16(&mut out, comment.len() as u16);
    out.extend_from_slice(comment);
    out
}

fn zip(entries: &[ZipEntry]) -> Vec<u8> {
    zip_with_comment(entries, b"")
}

/// The EOCD's offset in a zip built without a comment.
fn eocd_of(z: &[u8]) -> usize {
    z.len() - 22
}

/// A gzip file around `data`, with the optional header fields.
fn gzip(data: &[u8], fname: Option<&[u8]>, extra: bool, comment: bool, hcrc: bool) -> Vec<u8> {
    let mut flags = 0;
    if hcrc {
        flags |= 2;
    }
    if extra {
        flags |= 4;
    }
    if fname.is_some() {
        flags |= 8;
    }
    if comment {
        flags |= 16;
    }
    let mut out = vec![0x1F, 0x8B, 8, flags, 1, 2, 3, 4, 0, 3];
    if extra {
        put16(&mut out, 5);
        out.extend_from_slice(b"AB\x01\x00Z");
    }
    if let Some(n) = fname {
        out.extend_from_slice(n);
        out.push(0);
    }
    if comment {
        out.extend_from_slice(b"a comment\0");
    }
    if hcrc {
        let c = crc32(&out) as u16;
        put16(&mut out, c);
    }
    out.extend_from_slice(&deflate(data));
    put32(&mut out, crc32(data));
    put32(&mut out, data.len() as u32);
    out
}

/// Builds a tar stream.
struct Tar(Vec<u8>);

impl Tar {
    fn new() -> Self {
        Tar(Vec::new())
    }

    fn header(&mut self, name: &[u8], prefix: &[u8], size: usize, typ: u8, ustar: bool) {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name);
        h[100..108].copy_from_slice(b"0000644\0");
        h[108..116].copy_from_slice(b"0001750\0");
        h[116..124].copy_from_slice(b"0001750\0");
        let s = std::format!("{size:011o}\0");
        h[124..136].copy_from_slice(s.as_bytes());
        h[136..148].copy_from_slice(b"14712345670\0");
        h[156] = typ;
        if ustar {
            h[257..263].copy_from_slice(b"ustar\0");
            h[263..265].copy_from_slice(b"00");
            h[345..345 + prefix.len()].copy_from_slice(prefix);
        }
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        let c = std::format!("{sum:06o}\0 ");
        h[148..156].copy_from_slice(c.as_bytes());
        self.0.extend_from_slice(&h);
    }

    fn data(&mut self, data: &[u8]) {
        self.0.extend_from_slice(data);
        while !self.0.len().is_multiple_of(512) {
            self.0.push(0);
        }
    }

    fn file(&mut self, name: &str, data: &[u8]) -> &mut Self {
        self.header(name.as_bytes(), b"", data.len(), b'0', true);
        self.data(data);
        self
    }

    fn prefixed(&mut self, prefix: &str, name: &str, data: &[u8]) -> &mut Self {
        self.header(name.as_bytes(), prefix.as_bytes(), data.len(), b'0', true);
        self.data(data);
        self
    }

    fn v7(&mut self, name: &str, data: &[u8]) -> &mut Self {
        self.header(name.as_bytes(), b"", data.len(), 0, false);
        self.data(data);
        self
    }

    fn dir(&mut self, name: &str) -> &mut Self {
        self.header(name.as_bytes(), b"", 0, b'5', true);
        self
    }

    fn v7_dir(&mut self, name: &str) -> &mut Self {
        self.header(name.as_bytes(), b"", 0, 0, false);
        self
    }

    fn symlink(&mut self, name: &str) -> &mut Self {
        self.header(name.as_bytes(), b"", 0, b'2', true);
        self
    }

    fn gnu_long(&mut self, name: &str, data: &[u8]) -> &mut Self {
        let mut n = name.as_bytes().to_vec();
        n.push(0);
        self.header(b"././@LongLink", b"", n.len(), b'L', true);
        self.data(&n);
        self.header(&name.as_bytes()[..100], b"", data.len(), b'0', true);
        self.data(data);
        self
    }

    fn pax(&mut self, path: &str, data: &[u8]) -> &mut Self {
        let mut records = Vec::new();
        for (k, v) in [("mtime", "1700000000.5"), ("path", path), ("comment", "x")] {
            let body = std::format!(" {k}={v}\n");
            // The length counts its own digits.
            let mut len = body.len();
            while std::format!("{len}").len() + body.len() != len {
                len = std::format!("{len}").len() + body.len();
            }
            records.extend_from_slice(std::format!("{len}{body}").as_bytes());
        }
        self.header(b"PaxHeaders/x", b"", records.len(), b'x', true);
        self.data(&records);
        self.header(b"short-pax-name", b"", data.len(), b'0', true);
        self.data(data);
        self
    }

    fn finish(&mut self) -> Vec<u8> {
        let mut v = self.0.clone();
        v.extend_from_slice(&[0u8; 1024]);
        v
    }
}

/// Bytes with structure: random runs and copies from up to 30 000 bytes back, so matches cross the window's wrap.
fn patterned(len: usize, seed: u32) -> Vec<u8> {
    let mut s = seed;
    let mut rnd = move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        s >> 8
    };
    let mut v: Vec<u8> = Vec::with_capacity(len);
    while v.len() < len {
        let r = rnd();
        if r % 3 == 0 || v.len() < 64 {
            for _ in 0..(rnd() % 40) {
                v.push(rnd() as u8);
            }
        } else {
            let back = 1 + (rnd() as usize % v.len().min(30_000));
            let n = 3 + rnd() as usize % 200;
            let from = v.len() - back;
            for i in 0..n {
                v.push(v[from + i]);
            }
        }
    }
    v.truncate(len);
    v
}

// ---------------------------------------------------------------------------------------------------------------
// Readers and helpers.

/// Hands out at most `max` bytes per read, like an SD card file read in pieces.
struct Chunky<'a> {
    data: &'a [u8],
    max: usize,
}

impl ReadAt for Chunky<'_> {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, ReadError> {
        let rest = self.data.get(offset as usize..).unwrap_or(&[]);
        let n = rest.len().min(buf.len()).min(self.max);
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

/// A reader that fails after the first `ok` reads.
struct Failing<'a> {
    data: &'a [u8],
    ok: usize,
}

impl ReadAt for Failing<'_> {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, ReadError> {
        if self.ok == 0 {
            return Err(ReadError);
        }
        self.ok -= 1;
        SliceReader::new(self.data).read_at(offset, buf)
    }
}

type Listed = Vec<(Vec<u8>, bool, Location)>;
/// Each entry's name and what extracting it gave.
type Extracted = Vec<(Vec<u8>, Result<Vec<u8>>)>;

fn list_with(rd: &mut dyn ReadAt, ws: &mut Workspace, file_name: &[u8]) -> Result<(Format, Listed)> {
    let a = Archive::open(rd, ws, file_name)?;
    let mut v = Vec::new();
    a.list(rd, ws, |e| {
        v.push((e.name.to_vec(), e.name_truncated, e.location));
        true
    })?;
    Ok((a.format(), v))
}

fn list(data: &[u8], file_name: &str) -> Result<(Format, Listed)> {
    list_with(&mut SliceReader::new(data), &mut ws(), file_name.as_bytes())
}

/// Every entry's name and its extracted bytes (or error), read `max` bytes at a time.
fn extract_all(data: &[u8], file_name: &str, max: usize) -> Result<Extracted> {
    let mut rd = Chunky { data, max };
    let mut w = ws();
    let (_, entries) = list_with(&mut rd, &mut w, file_name.as_bytes())?;
    let a = Archive::open(&mut rd, &mut w, file_name.as_bytes())?;
    let mut out = vec![0u8; 1 << 20];
    Ok(entries
        .into_iter()
        .map(|(name, _, loc)| {
            let r = a.extract(&mut rd, &mut w, &loc, &mut out).map(|n| out[..n].to_vec());
            (name, r)
        })
        .collect())
}

fn names(l: &Listed) -> Vec<&[u8]> {
    l.iter().map(|(n, _, _)| n.as_slice()).collect()
}

/// A tar.gz with files, directories (ustar and V7), a symlink, long names (prefix, GNU, pax) and a V7 file.
fn sample_tar() -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let long_dir = "a-rather-long-folder-name-for-modules/".repeat(3);
    let long_dir = long_dir.trim_end_matches('/');
    let gnu = std::format!("{}/gnu-long-name.xm", "g".repeat(140));
    let pax = std::format!("{}/pax-name.s3m", "p".repeat(150));
    let files: Vec<(String, Vec<u8>)> = vec![
        ("a.mod".into(), patterned(3000, 1)),
        ("songs/b.xm".into(), patterned(700, 2)),
        (std::format!("{long_dir}/deep.mod"), patterned(100, 3)),
        ("empty.sid".into(), Vec::new()),
        (gnu.clone(), patterned(513, 4)),
        (pax.clone(), patterned(512, 5)),
        ("old-v7.mid".into(), patterned(77, 6)),
    ];
    let mut t = Tar::new();
    t.file("a.mod", &files[0].1)
        .dir("songs/")
        .file("songs/b.xm", &files[1].1)
        .prefixed(long_dir, "deep.mod", &files[2].1)
        .symlink("link-to-a.mod")
        .file("empty.sid", &files[3].1)
        .gnu_long(&gnu, &files[4].1)
        .pax(&pax, &files[5].1)
        .v7_dir("v7dir/")
        .v7("old-v7.mid", &files[6].1);
    (t.finish(), files)
}

// ---------------------------------------------------------------------------------------------------------------
// Tests.

// REQ: UI-10
#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
}

// REQ: UI-10
#[test]
fn playable_and_archive_names_by_extension() {
    for n in [
        "x.mod", "a/B.XM", "c.s3m", "d.sid", "e.mid", "f.MIDI", "g.smf", "h.Ogg", "i.wav", "m.IT", "j.FLAC", "k.aiff",
    ] {
        assert!(is_playable(n.as_bytes()), "{n}");
    }
    for n in ["x.mp3", "readme.txt", "mod", "x.modx", "", "x.oggx"] {
        assert!(!is_playable(n.as_bytes()), "{n}");
    }
    for n in ["a.zip", "B.ZIP", "c.tar.gz", "d.tgz", "e.mod.gz"] {
        assert!(is_archive_name(n.as_bytes()), "{n}");
    }
    assert!(!is_archive_name(b"a.rar"));
}

// REQ: UI-10
#[test]
fn an_mp3_inside_an_archive_is_refused_before_extracting() {
    for n in ["09 Doom Doom.mp3", "album/X.MP3", "a.Mp3"] {
        let why = member_refusal(n.as_bytes());
        assert!(why.is_some_and(|w| w.contains("copy it out")), "{n}: {why:?}");
    }
    for n in [
        "x.mod",
        "a/B.XM",
        "d.sid",
        "e.mid",
        "h.Ogg",
        "readme.txt",
        "x.mp3x",
        "mp3",
        "",
    ] {
        assert_eq!(member_refusal(n.as_bytes()), None, "{n}");
    }
}

// REQ: UI-10, DRM-1
#[test]
fn zip_entries_extract_a_piece_at_a_time_as_in_one_go() {
    let a = patterned(70_000, 3);
    let b = b"a stored one".to_vec();
    let z = zip(&[ze("kit/a.wav", &a, 8), ze("kit/b.wav", &b, 0), ze("kit/c.wav", b"", 8)]);
    let (_, l) = list(&z, "x.zip").unwrap();
    for piece in [1, 7, 4096, 100_000] {
        for (i, want) in [a.clone(), b.clone(), Vec::new()].iter().enumerate() {
            let mut rd = Chunky { data: &z, max: 1000 };
            let mut w = ws();
            let arc = Archive::open(&mut rd, &mut w, b"x.zip").unwrap();
            let mut out = vec![0u8; want.len()];
            let mut p = arc.extract_begin(&mut rd, &mut w, &l[i].2, out.len()).unwrap();
            let mut calls = 0;
            while !arc.extract_more(&mut rd, &mut w, &mut p, &mut out, piece).unwrap() {
                calls += 1;
                assert!(calls <= want.len() / piece + 2, "no progress");
            }
            assert_eq!(&out, want, "entry {i}, pieces of {piece}");
            assert_eq!(p.progress(), (want.len(), want.len()));
        }
    }
    // A damaged entry fails its CRC at the end; too small a buffer is refused at the start.
    let mut bad = z.clone();
    let at = bad.windows(12).position(|w| w == b"a stored one").unwrap();
    bad[at] ^= 1;
    let mut rd = SliceReader::new(&bad);
    let mut w = ws();
    let arc = Archive::open(&mut rd, &mut w, b"x.zip").unwrap();
    let mut out = vec![0u8; b.len()];
    let mut p = arc.extract_begin(&mut rd, &mut w, &l[1].2, out.len()).unwrap();
    assert_eq!(arc.extract_more(&mut rd, &mut w, &mut p, &mut out, 4), Ok(false));
    assert_eq!(
        arc.extract_more(&mut rd, &mut w, &mut p, &mut out, 100),
        Err(ArchiveError::Crc)
    );
    assert_eq!(
        arc.extract_begin(&mut rd, &mut w, &l[0].2, 10).unwrap_err(),
        ArchiveError::TooBig { size: 70_000 }
    );
}

// REQ: UI-10
#[test]
fn zip_lists_files_skips_folders_and_extracts_stored_and_deflated() {
    let a = patterned(5000, 7);
    let b = b"just some stored bytes".to_vec();
    let z = zip(&[
        ze("songs/", b"", 0),
        ze("songs/a.mod", &a, 8),
        ze("b.txt", &b, 0),
        ze("empty.xm", b"", 8),
    ]);
    let (format, l) = list(&z, "x.zip").unwrap();
    assert_eq!(format, Format::Zip);
    assert_eq!(names(&l), [&b"songs/a.mod"[..], b"b.txt", b"empty.xm"]);
    assert_eq!(l[0].2.method, 8);
    assert_eq!(l[0].2.size, 5000);
    assert!(l[0].2.compressed < 5000);
    assert_eq!(l[1].2.method, 0);
    let got = extract_all(&z, "x.zip", usize::MAX).unwrap();
    assert_eq!(got[0].1, Ok(a));
    assert_eq!(got[1].1, Ok(b));
    assert_eq!(got[2].1, Ok(Vec::new()));
}

// REQ: UI-10
#[test]
fn zip_found_behind_a_long_comment() {
    // The EOCD sits before a 9000-byte comment, so the backwards search reads several pieces.
    let mut comment = vec![b'c'; 9000];
    comment[100..104].copy_from_slice(b"PK\x05\x06"); // a false signature whose "comment" runs past the end
    let z = zip_with_comment(&[ze("a.mod", b"hello", 8)], &comment);
    let got = extract_all(&z, "x.zip", 1000).unwrap();
    assert_eq!(got, [(b"a.mod".to_vec(), Ok(b"hello".to_vec()))]);
}

// REQ: UI-10
#[test]
fn find_and_extract_by_name() {
    let z = zip(&[ze("a.txt", b"aaa", 0), ze("dir/tune.mod", b"modmod", 8)]);
    let mut rd = SliceReader::new(&z);
    let mut w = ws();
    let a = Archive::open(&mut rd, &mut w, b"x.zip").unwrap();
    let mut out = [0u8; 16];
    assert_eq!(a.extract_named(&mut rd, &mut w, b"dir/tune.mod", &mut out), Ok(6));
    assert_eq!(&out[..6], b"modmod");
    assert_eq!(a.find(&mut rd, &mut w, b"tune.mod"), Err(ArchiveError::NotFound));
    let mut name = [0u8; 32];
    let (loc, n) = a.first_playable(&mut rd, &mut w, &mut name).unwrap();
    assert_eq!(&name[..n], b"dir/tune.mod");
    assert_eq!(loc.size, 6);
    // The listing stops when the callback says so.
    let mut seen = 0;
    assert_eq!(
        a.list(&mut rd, &mut w, |_| {
            seen += 1;
            false
        }),
        Ok(1)
    );
    assert_eq!(seen, 1);
}

// REQ: UI-10
#[test]
fn zip_crc_mismatch_is_reported() {
    let mut z = zip(&[ze("a.mod", b"stored data here", 0)]);
    let at = z.windows(16).position(|w| w == b"stored data here").unwrap();
    z[at] ^= 1;
    let got = extract_all(&z, "x.zip", usize::MAX).unwrap();
    assert_eq!(got[0].1, Err(ArchiveError::Crc));
}

// REQ: UI-10
#[test]
fn zip_refusals_have_their_own_errors() {
    // Encrypted entry: listed, refused on extraction.
    let mut e = ze("secret.mod", b"xyz", 0);
    e.flags = 1;
    let got = extract_all(&zip(&[e]), "x.zip", usize::MAX).unwrap();
    assert_eq!(got[0].1, Err(ArchiveError::Encrypted));

    // bzip2 (method 12).
    let got = extract_all(&zip(&[ze("a.mod", b"xyz", 12)]), "x.zip", usize::MAX).unwrap();
    assert_eq!(got[0].1, Err(ArchiveError::Method(12)));

    // ZIP64: an EOCD locator before the EOCD, or 0xFFFF entries, or 0xFFFFFFFF sizes in the central directory.
    let z = zip(&[ze("a.mod", b"xyz", 0)]);
    let eocd = eocd_of(&z);
    let mut z64 = z[..eocd].to_vec();
    z64.extend_from_slice(b"PK\x06\x07");
    z64.extend_from_slice(&[0; 16]);
    z64.extend_from_slice(&z[eocd..]);
    assert_eq!(list(&z64, "x.zip").err(), Some(ArchiveError::Zip64));
    let mut z64 = z.clone();
    z64[eocd + 8..eocd + 12].copy_from_slice(&[0xFF; 4]);
    assert_eq!(list(&z64, "x.zip").err(), Some(ArchiveError::Zip64));
    let mut z64 = z.clone();
    let cd = z.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    z64[cd + 20..cd + 24].copy_from_slice(&[0xFF; 4]);
    assert_eq!(list(&z64, "x.zip").err(), Some(ArchiveError::Zip64));

    // Multi-disk: this is disk 1.
    let mut md = z.clone();
    md[eocd + 4] = 1;
    assert_eq!(list(&md, "x.zip").err(), Some(ArchiveError::MultiDisk));

    // Not an archive at all.
    assert_eq!(list(&[7u8; 300], "x.zip").err(), Some(ArchiveError::Unknown));
    assert_eq!(list(&[], "x.zip").err(), Some(ArchiveError::Unknown));
}

// REQ: UI-10
#[test]
fn a_zip_cut_short_and_a_plain_tar_say_what_they_are() {
    // Board: an 873 MB `.zip` and `mods.tar (2).gz` (6.2 MB beside the 892 KB `mods.tar.gz`) were both
    // "not a zip or gzip file".
    let z = zip(&[ze("a.mod", &patterned(5000, 1), 8), ze("b.mod", b"xyz", 0)]);
    let cut = &z[..eocd_of(&z) - 10];
    assert_eq!(list(cut, "TMBG.zip").err(), Some(ArchiveError::NoEnd));
    assert_eq!(list(&z[..z.len() / 2], "TMBG.zip").err(), Some(ArchiveError::NoEnd));
    let (tar, _) = sample_tar();
    assert_eq!(list(&tar, "mods.tar (2).gz").err(), Some(ArchiveError::PlainTar));
    // The same tar compressed lists.
    assert_eq!(
        list(&gzip(&tar, None, false, false, false), "mods.tar (2).gz")
            .unwrap()
            .0,
        Format::TarGz
    );
    // Anything else is still unknown; a tar header with a wrong checksum isn't taken for one.
    let mut bad = tar.clone();
    bad[0] ^= 1;
    assert_eq!(list(&bad, "x.gz").err(), Some(ArchiveError::Unknown));
    assert_eq!(list(b"PK\x03", "x.zip").err(), Some(ArchiveError::Unknown));
    for e in [ArchiveError::NoEnd, ArchiveError::PlainTar] {
        assert_ne!(e.message(), ArchiveError::Unknown.message());
    }
}

// REQ: UI-10
#[test]
fn entry_too_big_for_the_buffer_fails_cleanly() {
    let z = zip(&[ze("a.mod", &patterned(1000, 9), 8)]);
    let mut rd = SliceReader::new(&z);
    let mut w = ws();
    let a = Archive::open(&mut rd, &mut w, b"x.zip").unwrap();
    let loc = a.find(&mut rd, &mut w, b"a.mod").unwrap();
    let mut out = [0u8; 999];
    assert_eq!(
        a.extract(&mut rd, &mut w, &loc, &mut out),
        Err(ArchiveError::TooBig { size: 1000 })
    );
    let mut out = [0u8; 1000];
    assert_eq!(a.extract(&mut rd, &mut w, &loc, &mut out), Ok(1000));

    let (tar, files) = sample_tar();
    let tgz = gzip(&tar, None, false, false, false);
    let mut rd = SliceReader::new(&tgz);
    let a = Archive::open(&mut rd, &mut w, b"x.tgz").unwrap();
    let loc = a.find(&mut rd, &mut w, b"a.mod").unwrap();
    let mut out = vec![0u8; files[0].1.len() - 1];
    assert_eq!(
        a.extract(&mut rd, &mut w, &loc, &mut out),
        Err(ArchiveError::TooBig {
            size: files[0].1.len() as u64
        })
    );
}

// REQ: UI-10
#[test]
fn tar_gz_lists_regular_files_with_long_names_and_extracts_them() {
    let (tar, files) = sample_tar();
    let tgz = gzip(&tar, Some(b"x.tar"), false, false, false);
    let (format, l) = list(&tgz, "x.tar.gz").unwrap();
    assert_eq!(format, Format::TarGz);
    let want: Vec<&[u8]> = files.iter().map(|(n, _)| n.as_bytes()).collect();
    assert_eq!(names(&l), want, "folders, the symlink and the V7 folder are left out");
    assert!(l.iter().all(|(_, t, _)| !t));
    let got = extract_all(&tgz, "x.tar.gz", usize::MAX).unwrap();
    for ((name, data), (gname, gdata)) in files.iter().zip(&got) {
        assert_eq!(name.as_bytes(), gname.as_slice());
        assert_eq!(gdata.as_ref(), Ok(data), "{name}");
    }
}

// REQ: UI-10
#[test]
fn tar_names_longer_than_the_buffer_are_cut_and_marked() {
    let long = std::format!("{}/x.mod", "n".repeat(300));
    let mut t = Tar::new();
    t.gnu_long(&long, b"data");
    let tgz = gzip(&t.finish(), None, false, false, false);
    let (_, l) = list(&tgz, "x.tgz").unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].0.len(), NAME_MAX);
    assert!(l[0].1);
    let mut rd = SliceReader::new(&tgz);
    let mut w = ws();
    let a = Archive::open(&mut rd, &mut w, b"x.tgz").unwrap();
    assert_eq!(
        a.find(&mut rd, &mut w, &l[0].0),
        Err(ArchiveError::NotFound),
        "cut names never match"
    );
}

// REQ: UI-10
#[test]
fn large_entries_wrap_the_window() {
    let big = patterned(200_000, 11);
    let mut t = Tar::new();
    t.file("small.mod", b"tiny")
        .file("big.xm", &big)
        .file("after.sid", b"after");
    let tgz = gzip(&t.finish(), None, false, false, false);
    let got = extract_all(&tgz, "x.tgz", 4097).unwrap();
    assert_eq!(got[1].1.as_ref(), Ok(&big));
    assert_eq!(got[2].1, Ok(b"after".to_vec()));
    let z = zip(&[ze("big.xm", &big, 8)]);
    let got = extract_all(&z, "x.zip", 4097).unwrap();
    assert_eq!(got[0].1.as_ref(), Ok(&big));
}

// REQ: UI-10
#[test]
fn tar_gz_trailer_crc_and_corrupt_tar_header_are_reported() {
    let (tar, _) = sample_tar();
    let mut tgz = gzip(&tar, None, false, false, false);
    let n = tgz.len();
    tgz[n - 8] ^= 0x55; // the trailer's CRC
    assert_eq!(list(&tgz, "x.tgz").err(), Some(ArchiveError::Crc));
    let got = extract_all_ignoring_list(&tgz, "x.tgz");
    assert_eq!(got, Err(ArchiveError::Crc));
    tgz[n - 8] ^= 0x55;
    tgz[n - 4] ^= 1; // the trailer's length
    assert_eq!(list(&tgz, "x.tgz").err(), Some(ArchiveError::Size));

    // A header whose checksum doesn't match (the first header is fine, so it is still a tar.gz).
    let mut t = Tar::new();
    t.file("a.mod", b"aa").file("b.mod", b"bb");
    let mut tar = t.finish();
    tar[512 + 512] ^= 1; // b.mod's name
    let tgz = gzip(&tar, None, false, false, false);
    assert_eq!(list(&tgz, "x.tgz").err(), Some(ArchiveError::Corrupt));
}

/// Lists a tar.gz (whose trailer is broken, so listing fails) by stopping at the first entry, then extracts it.
fn extract_all_ignoring_list(data: &[u8], file_name: &str) -> Result<Vec<u8>> {
    let mut rd = SliceReader::new(data);
    let mut w = ws();
    let a = Archive::open(&mut rd, &mut w, file_name.as_bytes())?;
    let mut loc = None;
    a.list(&mut rd, &mut w, |e| {
        loc = Some(e.location);
        false
    })?;
    let mut out = vec![0u8; 1 << 16];
    let n = a.extract(&mut rd, &mut w, &loc.unwrap(), &mut out)?;
    Ok(out[..n].to_vec())
}

// REQ: UI-10
#[test]
fn plain_gz_is_one_entry_named_by_fname_or_the_file_name() {
    let tune = patterned(4000, 12);
    for (extra, comment, hcrc) in [(false, false, false), (true, true, true), (true, false, true)] {
        let gz = gzip(&tune, Some(b"tune.mod"), extra, comment, hcrc);
        let (format, l) = list(&gz, "whatever.gz").unwrap();
        assert_eq!(format, Format::Gz);
        assert_eq!(names(&l), [&b"tune.mod"[..]]);
        assert_eq!(l[0].2.size, 4000);
        let got = extract_all(&gz, "whatever.gz", usize::MAX).unwrap();
        assert_eq!(got[0].1.as_ref(), Ok(&tune));
    }
    let gz = gzip(&tune, None, false, false, false);
    let (_, l) = list(&gz, "/music/Space Tune.XM.GZ").unwrap();
    assert_eq!(names(&l), [&b"Space Tune.XM"[..]]);
    // Wrong trailer length: the data is longer than stated.
    let mut bad = gz.clone();
    let n = bad.len();
    bad[n - 4] = bad[n - 4].wrapping_sub(1);
    let got = extract_all(&bad, "x.gz", usize::MAX).unwrap();
    assert_eq!(got[0].1, Err(ArchiveError::Size));
    // Reserved header flags.
    let mut bad = gz.clone();
    bad[3] = 0x80;
    assert_eq!(list(&bad, "x.gz").err(), Some(ArchiveError::Corrupt));
    // Not deflate.
    let mut bad = gz;
    bad[2] = 7;
    assert_eq!(list(&bad, "x.gz").err(), Some(ArchiveError::Method(7)));
}

/// All three kinds, small enough to cut at every byte.
fn small_archives() -> Vec<(&'static str, Vec<u8>)> {
    let mut t = Tar::new();
    t.file("a.mod", &patterned(900, 21)).dir("d/").file("d/b.xm", b"bee");
    vec![
        (
            "x.zip",
            zip(&[
                ze("d/", b"", 0),
                ze("a.mod", &patterned(900, 22), 8),
                ze("b.xm", b"stored", 0),
            ]),
        ),
        ("x.tgz", gzip(&t.finish(), Some(b"x.tar"), true, true, true)),
        ("x.mod.gz", gzip(&patterned(900, 23), None, false, false, false)),
    ]
}

// REQ: UI-10
#[test]
fn chunked_reads_match_one_shot() {
    let (tar, _) = sample_tar();
    let mut all = small_archives();
    all.push(("s.tgz", gzip(&tar, None, false, false, false)));
    for (name, data) in &all {
        let once = extract_all(data, name, usize::MAX).unwrap();
        assert!(once.iter().all(|(_, r)| r.is_ok()), "{name}");
        for max in [1, 2, 3, 511, 512, 4095, 4096] {
            assert_eq!(
                extract_all(data, name, max).unwrap(),
                once,
                "{name} read {max} at a time"
            );
        }
    }
}

// REQ: UI-10
#[test]
fn truncated_archives_never_panic_and_never_extract() {
    for (name, data) in small_archives() {
        let full = extract_all(&data, name, usize::MAX).unwrap();
        for cut in 0..data.len() {
            let part = &data[..cut];
            // A cut zip loses its EOCD; a cut gzip its trailer: nothing may come out as if it were whole.
            if let Ok(got) = extract_all(part, name, 700) {
                for (n, r) in &got {
                    assert!(
                        r.is_err(),
                        "{name} cut at {cut}: {} extracted",
                        String::from_utf8_lossy(n)
                    );
                }
            }
        }
        assert!(!full.is_empty());
    }
}

// REQ: UI-10
#[test]
fn corrupt_bytes_never_panic_or_give_wrong_data() {
    for (name, data) in small_archives() {
        let full = extract_all(&data, name, usize::MAX).unwrap();
        for at in 0..data.len() {
            let mut bad = data.clone();
            bad[at] ^= 0xFF;
            if let Ok(got) = extract_all(&bad, name, 333) {
                for (n, r) in got {
                    if let (Ok(d), Some((_, want))) = (r, full.iter().find(|(fname, _)| *fname == n)) {
                        assert_eq!(
                            Ok(&d),
                            want.as_ref(),
                            "{name} byte {at} flipped: {}",
                            String::from_utf8_lossy(&n)
                        );
                    }
                }
            }
        }
    }
}

// REQ: UI-10
#[test]
fn reader_errors_are_passed_on() {
    for (name, data) in small_archives() {
        for ok in 0..4 {
            let mut rd = Failing { data: &data, ok };
            let mut w = ws();
            let r = list_with(&mut rd, &mut w, name.as_bytes());
            assert_eq!(r.err(), Some(ArchiveError::Read), "{name} after {ok} reads");
        }
    }
}

// REQ: UI-10
#[test]
fn garbage_deflate_ends_with_an_error() {
    // Random bytes after a gzip header: whatever the inflater makes of them, it ends (no endless loop) with an
    // error.
    let mut s = 5u32;
    for _ in 0..200 {
        let mut gz = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 3];
        for _ in 0..300 {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            gz.push((s >> 24) as u8);
        }
        if let Ok(got) = extract_all(&gz, "x.gz", 64) {
            assert!(got.iter().all(|(_, r)| r.is_err()));
        }
    }
}

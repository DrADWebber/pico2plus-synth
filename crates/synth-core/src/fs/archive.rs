// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files inside archives (UI-10, SPEC §14.10, DECISIONS D-21): `.zip`, `.tar.gz`/`.tgz` and plain `.gz`,
//! read-only.
//!
//! Module sites hand out each module as its own `.zip`, and collections come as `.tar.gz`. This lists an archive's
//! files and extracts one into the caller's buffer, reading the archive through [`ReadAt`] (random access, any
//! piece size), so the firmware can plug in its SD card file without loading the archive into memory. Inflating
//! is `miniz_oxide`'s allocation-free core; the readers of the zip central directory, gzip's header and tar's
//! 512-byte headers are ours.
//!
//! Limits: zip methods 0 (stored) and 8 (deflate) only; encrypted, ZIP64 and multi-disk archives and other
//! methods are refused with their own [`ArchiveError`]. Tar: ustar (name + prefix), old V7, GNU long names (`L`)
//! and the pax `path` record; only regular files are listed. Names are at most [`NAME_MAX`] bytes (longer ones
//! are cut and marked). One gzip member only. RAR is not supported (D-21).
//!
//! Memory: everything large (the inflater's state, its 32 KB window, the input buffer) is in a caller-supplied
//! [`Workspace`] (about 48 KB, see [`Workspace`]); the functions here use a few hundred bytes of stack.
//!
//! Safety on bad data: no panics on any bytes (truncated, corrupt, hostile), every length is checked against the
//! file, and every loop either consumes input, produces output or ends; a stream's output is capped at 4 GiB.
//! Zip entries are checked against their CRC-32 and size; a `.gz`/`.tar.gz` against the gzip trailer's CRC-32
//! and length, so extracting from one inflates the stream to its end.

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_HAS_MORE_INPUT;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};

/// The inflater's window: deflate refers back up to 32 KB.
pub const WINDOW: usize = 32 * 1024;
/// Bytes read from the archive at a time.
pub const INPUT: usize = 4096;
/// Longest entry name kept (tar's prefix + `/` + name is 256); longer names are cut ([`Entry::name_truncated`]).
pub const NAME_MAX: usize = 256;
const BLOCK: usize = 512;
/// No stream is inflated beyond this (gzip's length field is 32 bits; also bounds the work on a "zip bomb").
const MAX_STREAM: u64 = 1 << 32;

/// The reader failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadError;

/// Random-access reading of the archive file.
pub trait ReadAt {
    /// The file's length in bytes.
    fn size(&self) -> u64;
    /// Reads up to `buf.len()` bytes at `offset` and returns how many it read (fewer is fine); 0 only at or after
    /// the end.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, ReadError>;
}

/// An archive that is already in memory.
pub struct SliceReader<'a> {
    data: &'a [u8],
}

impl<'a> SliceReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        SliceReader { data }
    }
}

impl ReadAt for SliceReader<'_> {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> core::result::Result<usize, ReadError> {
        let rest = usize::try_from(offset)
            .ok()
            .and_then(|o| self.data.get(o..))
            .unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveError {
    /// The reader failed.
    Read,
    /// The file ends early.
    Truncated,
    /// Neither a zip nor a gzip file.
    Unknown,
    /// Broken structure (bad signature, offsets outside the file, bad tar checksum, ...).
    Corrupt,
    /// An encrypted zip entry.
    Encrypted,
    /// A ZIP64 archive (over 4 GB or 65535 entries).
    Zip64,
    /// An archive split over several disks.
    MultiDisk,
    /// A compression method other than stored (0) and deflate (8).
    Method(u16),
    /// The deflate data is invalid.
    Deflate,
    /// The CRC-32 doesn't match.
    Crc,
    /// The data's length doesn't match the stated size.
    Size,
    /// The entry doesn't fit the caller's buffer.
    TooBig { size: u64 },
    /// No entry by that name.
    NotFound,
    /// It starts as a zip does but has no End of Central Directory in its last 64 KB: cut short (a copy or a download
    /// that didn't finish).
    NoEnd,
    /// A tar file that isn't compressed (a `.tar.gz` a browser unpacked as it saved it, keeping the name).
    PlainTar,
}

impl ArchiveError {
    /// A short message for the menu and the console.
    pub fn message(self) -> &'static str {
        match self {
            ArchiveError::Read => "read error",
            ArchiveError::Truncated => "archive is truncated",
            ArchiveError::Unknown => "not a zip or gzip file",
            ArchiveError::Corrupt => "archive is corrupt",
            ArchiveError::Encrypted => "encrypted zip: not supported",
            ArchiveError::Zip64 => "ZIP64 archive: not supported",
            ArchiveError::MultiDisk => "multi-part zip: not supported",
            ArchiveError::Method(_) => "compression method not supported",
            ArchiveError::Deflate => "bad compressed data",
            ArchiveError::Crc => "CRC error",
            ArchiveError::Size => "size mismatch",
            ArchiveError::TooBig { .. } => "file too big",
            ArchiveError::NotFound => "no such file in archive",
            ArchiveError::NoEnd => "a zip without its end (cut short? copy it again)",
            ArchiveError::PlainTar => "an uncompressed tar (a browser unpacked it?): not supported",
        }
    }
}

type Result<T> = core::result::Result<T, ArchiveError>;

/// What kind of archive [`Archive::open`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    /// A gzipped tar (`.tar.gz`, `.tgz`).
    TarGz,
    /// A gzipped single file.
    Gz,
}

/// Where an entry's data is; pass it to [`Archive::extract`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// Zip: the local header's offset in the file. Tar: the data's offset in the inflated tar. Gz: 0.
    pub offset: u64,
    /// Zip: compressed size. Otherwise 0.
    pub compressed: u64,
    /// Uncompressed size (gz: the trailer's length, modulo 4 GiB).
    pub size: u64,
    /// Zip: the entry's CRC-32. Otherwise 0 (the gzip trailer is checked instead).
    pub crc: u32,
    /// 0 stored, 8 deflate, or something [`Archive::extract`] refuses.
    pub method: u16,
    /// Zip: encrypted (general-purpose flag bit 0).
    pub encrypted: bool,
}

/// One file in the archive, as [`Archive::list`] reports it. Directories and links are not reported.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    /// The name as stored (usually UTF-8 or ASCII), with `/` between folders; at most [`NAME_MAX`] bytes.
    pub name: &'a [u8],
    /// The stored name was longer than [`NAME_MAX`] and is cut.
    pub name_truncated: bool,
    pub location: Location,
}

impl Entry<'_> {
    pub fn size(&self) -> u64 {
        self.location.size
    }
}

/// The working memory for reading archives: about 48 KB, so the firmware keeps one in a static (in PSRAM).
///
/// [`Workspace::new`] isn't `const` (miniz_oxide's `DecompressorOxide::new` isn't), and building one on the stack
/// is too big for core 0. Every field is valid all-zero (miniz_oxide documents `DecompressorOxide::new` as "all
/// fields set to 0"), so the firmware may zero a `MaybeUninit<Workspace>` in `.psram_bss` and use it; every
/// function here resets what it uses.
pub struct Workspace {
    inflater: DecompressorOxide,
    window: [u8; WINDOW],
    input: [u8; INPUT],
    name: [u8; NAME_MAX],
    block: [u8; BLOCK],
}

impl Workspace {
    pub fn new() -> Self {
        Workspace {
            inflater: DecompressorOxide::new(),
            window: [0; WINDOW],
            input: [0; INPUT],
            name: [0; NAME_MAX],
            block: [0; BLOCK],
        }
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

/// Is this a file the player plays (module, SID, MIDI file, Ogg Vorbis, WAV, AIFF, FLAC), by its extension (any case)? (MP3s stream
/// from the card and aren't played from archives.)
pub fn is_playable(name: &[u8]) -> bool {
    const EXTENSIONS: [&[u8]; 9] = [b"mod", b"s3m", b"xm", b"it", b"sid", b"mid", b"midi", b"smf", b"ogg"];
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    let ext = &name[dot + 1..];
    EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) || crate::audio::is_audio_name(name)
}

/// Why the entry `name`, named inside an archive (`play x.zip:name`), can't be played from there, by its extension;
/// `None`: extract it and play it. An MP3 streams from the card through its own window and can't be played from the
/// PSRAM, where archive entries go (the other audio files can: their players read either).
pub fn member_refusal(name: &[u8]) -> Option<&'static str> {
    ends_with_ignore_case(name, b".mp3").then_some("MP3 files can't be played from inside an archive: copy it out")
}

/// Does `path` name an archive this module reads, by its extension (`.zip`, `.tar.gz`, `.tgz`, `.gz`)?
pub fn is_archive_name(path: &[u8]) -> bool {
    [&b".zip"[..], b".tgz", b".gz"]
        .iter()
        .any(|e| ends_with_ignore_case(path, e))
}

fn ends_with_ignore_case(s: &[u8], suffix: &[u8]) -> bool {
    s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

// ---------------------------------------------------------------------------------------------------------------
// CRC-32 (IEEE, the one zip and gzip use), with a 1 KB table in flash.

const CRC_TABLE: [u32; 256] = crc_table();

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

/// Continues a CRC-32 whose state is kept inverted (start with `!0`, finish with `!`).
fn crc_update(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c = CRC_TABLE[usize::from((c as u8) ^ b)] ^ (c >> 8);
    }
    c
}

/// The CRC-32 of `data`, as zip and gzip store it.
pub fn crc32(data: &[u8]) -> u32 {
    !crc_update(!0, data)
}

// ---------------------------------------------------------------------------------------------------------------
// Little helpers.

fn le16(b: &[u8], at: usize) -> u16 {
    match b.get(at..at + 2) {
        Some(&[x, y]) => u16::from_le_bytes([x, y]),
        _ => 0,
    }
}

fn le32(b: &[u8], at: usize) -> u32 {
    match b.get(at..at + 4) {
        Some(&[a, c, d, e]) => u32::from_le_bytes([a, c, d, e]),
        _ => 0,
    }
}

/// Fills `buf` from `offset`, or fails with `Truncated`.
fn read_full(rd: &mut dyn ReadAt, mut offset: u64, buf: &mut [u8]) -> Result<()> {
    let mut got = 0;
    while got < buf.len() {
        let n = rd
            .read_at(offset, &mut buf[got..])
            .map_err(|_| ArchiveError::Read)?
            .min(buf.len() - got);
        if n == 0 {
            return Err(ArchiveError::Truncated);
        }
        got += n;
        offset += n as u64;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// A byte stream from part of the file: stored (copied) or deflate (inflated through the 32 KB ring window).

struct Stream<'w> {
    rd: &'w mut dyn ReadAt,
    inf: &'w mut DecompressorOxide,
    window: &'w mut [u8; WINDOW],
    input: &'w mut [u8; INPUT],
    /// File offset of the next byte to fetch into `input`.
    next_in: u64,
    /// End of this stream's bytes in the file.
    end_in: u64,
    /// `input[in_start..in_end]` is fetched but not yet consumed.
    in_start: usize,
    in_end: usize,
    deflate: bool,
    /// Where the inflater writes next in `window`.
    win_pos: usize,
    /// `window[out_start..out_start + out_len]` is inflated but not yet handed out.
    out_start: usize,
    out_len: usize,
    done: bool,
    /// Bytes handed out (read or skipped).
    total: u64,
    /// Inverted CRC-32 of the bytes handed out.
    crc: u32,
}

/// A [`Stream`]'s position between calls ([`Piecewise`]).
#[derive(Clone, Copy, Debug)]
struct StreamState {
    next_in: u64,
    end_in: u64,
    in_start: usize,
    in_end: usize,
    deflate: bool,
    win_pos: usize,
    out_start: usize,
    out_len: usize,
    done: bool,
    total: u64,
    crc: u32,
}

/// A zip entry being extracted a piece at a time ([`Archive::extract_begin`], [`Archive::extract_more`]): the board
/// loads a drum kit's WAVs while a pattern plays, and a WAV inflated in one go held core 0 too long. Between the
/// calls the workspace holds the inflater's state: use it (and the reader) for nothing else meanwhile.
#[derive(Clone, Copy, Debug)]
pub struct Piecewise {
    st: StreamState,
    size: usize,
    got: usize,
    crc: u32,
}

impl Piecewise {
    /// Bytes extracted so far, of the entry's size.
    pub fn progress(&self) -> (usize, usize) {
        (self.got, self.size)
    }
}

impl<'w> Stream<'w> {
    fn new(
        rd: &'w mut dyn ReadAt,
        inf: &'w mut DecompressorOxide,
        window: &'w mut [u8; WINDOW],
        input: &'w mut [u8; INPUT],
        start: u64,
        end: u64,
        deflate: bool,
    ) -> Self {
        inf.init();
        Stream {
            rd,
            inf,
            window,
            input,
            next_in: start,
            end_in: end.max(start),
            in_start: 0,
            in_end: 0,
            deflate,
            win_pos: 0,
            out_start: 0,
            out_len: 0,
            done: false,
            total: 0,
            crc: !0,
        }
    }

    /// The stream's position, to go on later with [`Stream::resume`] (the inflater's state stays in the workspace).
    fn state(&self) -> StreamState {
        StreamState {
            next_in: self.next_in,
            end_in: self.end_in,
            in_start: self.in_start,
            in_end: self.in_end,
            deflate: self.deflate,
            win_pos: self.win_pos,
            out_start: self.out_start,
            out_len: self.out_len,
            done: self.done,
            total: self.total,
            crc: self.crc,
        }
    }

    /// A stream going on from `st` with the same workspace (not re-initialised).
    fn resume(
        rd: &'w mut dyn ReadAt,
        inf: &'w mut DecompressorOxide,
        window: &'w mut [u8; WINDOW],
        input: &'w mut [u8; INPUT],
        st: &StreamState,
    ) -> Self {
        Stream {
            rd,
            inf,
            window,
            input,
            next_in: st.next_in,
            end_in: st.end_in,
            in_start: st.in_start.min(INPUT),
            in_end: st.in_end.min(INPUT),
            deflate: st.deflate,
            win_pos: st.win_pos.min(WINDOW),
            out_start: st.out_start.min(WINDOW),
            out_len: st.out_len.min(WINDOW - st.out_start.min(WINDOW)),
            done: st.done,
            total: st.total,
            crc: st.crc,
        }
    }

    /// Starts inflating here (after a header read with [`Stream::in_byte`]).
    fn start_deflate(&mut self) {
        self.inf.init();
        self.deflate = true;
    }

    /// File offset of the first byte not yet consumed.
    fn in_offset(&self) -> u64 {
        self.next_in - (self.in_end - self.in_start) as u64
    }

    /// Moves the unconsumed input to the front and fetches more (none if the stream's bytes are all fetched).
    fn refill(&mut self) -> Result<()> {
        let keep = self.in_end - self.in_start;
        self.input.copy_within(self.in_start..self.in_end, 0);
        self.in_start = 0;
        self.in_end = keep;
        let room = (INPUT - keep) as u64;
        let want = room.min(self.end_in - self.next_in) as usize;
        if want == 0 {
            return Ok(());
        }
        let n = self
            .rd
            .read_at(self.next_in, &mut self.input[keep..keep + want])
            .map_err(|_| ArchiveError::Read)?
            .min(want);
        if n == 0 {
            return Err(ArchiveError::Truncated);
        }
        self.next_in += n as u64;
        self.in_end += n;
        Ok(())
    }

    /// One raw byte of the file (for headers before the compressed data).
    fn in_byte(&mut self) -> Result<u8> {
        if self.in_start == self.in_end {
            self.refill()?;
        }
        if self.in_start >= self.in_end {
            return Err(ArchiveError::Truncated);
        }
        let b = *self.input.get(self.in_start).ok_or(ArchiveError::Truncated)?;
        self.in_start += 1;
        Ok(b)
    }

    /// Inflates until there is output or the stream ends.
    fn produce(&mut self) -> Result<()> {
        let mut idle = 0;
        loop {
            if self.in_start == self.in_end && self.next_in < self.end_in {
                self.refill()?;
            }
            let more = self.next_in < self.end_in;
            let flags = if more { TINFL_FLAG_HAS_MORE_INPUT } else { 0 };
            if self.win_pos >= WINDOW {
                self.win_pos = 0;
            }
            let (status, used, produced) = decompress(
                self.inf,
                &self.input[self.in_start..self.in_end],
                &mut self.window[..],
                self.win_pos,
                flags,
            );
            let used = used.min(self.in_end - self.in_start);
            let produced = produced.min(WINDOW - self.win_pos);
            self.in_start += used;
            self.out_start = self.win_pos;
            self.out_len = produced;
            self.win_pos += produced;
            match status {
                TINFLStatus::Done => {
                    self.done = true;
                    return Ok(());
                }
                TINFLStatus::NeedsMoreInput | TINFLStatus::HasMoreOutput => {}
                TINFLStatus::FailedCannotMakeProgress => return Err(ArchiveError::Truncated),
                _ => return Err(ArchiveError::Deflate),
            }
            if produced > 0 {
                return Ok(());
            }
            if used == 0 {
                // Neither input taken nor output made: only a refill can help, and that happens at most once in
                // a row before this gives up.
                idle += 1;
                if idle > 2 {
                    return Err(ArchiveError::Truncated);
                }
            } else {
                idle = 0;
            }
        }
    }

    /// How many bytes are ready to hand out (0: the stream has ended).
    fn ready(&mut self) -> Result<usize> {
        if self.total >= MAX_STREAM {
            return Err(ArchiveError::Corrupt);
        }
        if self.deflate {
            if self.out_len == 0 && !self.done {
                self.produce()?;
            }
            Ok(self.out_len)
        } else {
            if self.in_start == self.in_end && self.next_in < self.end_in {
                self.refill()?;
            }
            Ok(self.in_end - self.in_start)
        }
    }

    /// Hands out `n` ready bytes, copying them to `out` if given.
    fn advance(&mut self, n: usize, out: Option<&mut [u8]>) {
        let src = if self.deflate {
            let n = n.min(self.out_len);
            let s = &self.window[self.out_start..self.out_start + n];
            self.out_start += n;
            self.out_len -= n;
            s
        } else {
            let n = n.min(self.in_end - self.in_start);
            let s = &self.input[self.in_start..self.in_start + n];
            self.in_start += n;
            s
        };
        self.crc = crc_update(self.crc, src);
        self.total += src.len() as u64;
        if let Some(out) = out {
            let m = out.len().min(src.len());
            out[..m].copy_from_slice(&src[..m]);
        }
    }

    /// Reads up to `out.len()` bytes; 0 at the end.
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let n = self.ready()?.min(out.len());
        self.advance(n, Some(out));
        Ok(n)
    }

    /// Fills `out`; `Truncated` if the stream ends first.
    fn read_exact(&mut self, out: &mut [u8]) -> Result<()> {
        let mut got = 0;
        while got < out.len() {
            let n = self.read(&mut out[got..])?;
            if n == 0 {
                return Err(ArchiveError::Truncated);
            }
            got += n;
        }
        Ok(())
    }

    /// Reads as much as fits in `out`, stopping only at the end of the stream; returns how many.
    fn read_upto(&mut self, out: &mut [u8]) -> Result<usize> {
        let mut got = 0;
        while got < out.len() {
            let n = self.read(&mut out[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        Ok(got)
    }

    /// Skips `n` bytes; `Truncated` if the stream ends first.
    fn skip(&mut self, mut n: u64) -> Result<()> {
        while n > 0 {
            let r = self.ready()?;
            if r == 0 {
                return Err(ArchiveError::Truncated);
            }
            let k = (r as u64).min(n) as usize;
            self.advance(k, None);
            n -= k as u64;
        }
        Ok(())
    }

    /// Skips to the end of the stream.
    fn drain(&mut self) -> Result<()> {
        loop {
            let r = self.ready()?;
            if r == 0 {
                return Ok(());
            }
            self.advance(r, None);
        }
    }

    /// After the deflate stream ended: checks gzip's trailer (CRC-32 and length modulo 2^32) against what was
    /// handed out.
    fn check_gzip_trailer(&mut self) -> Result<()> {
        let mut t = [0u8; 8];
        let at = self.in_offset();
        read_full(self.rd, at, &mut t)?;
        if le32(&t, 0) != !self.crc {
            return Err(ArchiveError::Crc);
        }
        if le32(&t, 4) != self.total as u32 {
            return Err(ArchiveError::Size);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// gzip (RFC 1952).

const GZ_FEXTRA: u8 = 4;
const GZ_FNAME: u8 = 8;
const GZ_FCOMMENT: u8 = 16;
const GZ_FHCRC: u8 = 2;

/// Reads a gzip header; the original file name (FNAME) goes to `name`. Returns (name length, truncated, has
/// FNAME). Afterwards the stream is at the deflate data, with inflating started.
fn gzip_header(st: &mut Stream, name: &mut [u8; NAME_MAX]) -> Result<(usize, bool, bool)> {
    if st.in_byte()? != 0x1F || st.in_byte()? != 0x8B {
        return Err(ArchiveError::Unknown);
    }
    let cm = st.in_byte()?;
    if cm != 8 {
        return Err(ArchiveError::Method(u16::from(cm)));
    }
    let flags = st.in_byte()?;
    if flags & 0xE0 != 0 {
        return Err(ArchiveError::Corrupt);
    }
    for _ in 0..6 {
        st.in_byte()?; // MTIME, XFL, OS
    }
    if flags & GZ_FEXTRA != 0 {
        let len = u16::from_le_bytes([st.in_byte()?, st.in_byte()?]);
        for _ in 0..len {
            st.in_byte()?;
        }
    }
    let (mut len, mut truncated) = (0, false);
    if flags & GZ_FNAME != 0 {
        loop {
            let b = st.in_byte()?;
            if b == 0 {
                break;
            }
            match name.get_mut(len) {
                Some(slot) => {
                    *slot = b;
                    len += 1;
                }
                None => truncated = true,
            }
        }
    }
    if flags & GZ_FCOMMENT != 0 {
        while st.in_byte()? != 0 {}
    }
    if flags & GZ_FHCRC != 0 {
        st.in_byte()?;
        st.in_byte()?;
    }
    st.start_deflate();
    Ok((len, truncated, flags & GZ_FNAME != 0))
}

// ---------------------------------------------------------------------------------------------------------------
// tar (POSIX ustar, old V7, GNU long names, pax `path`).

/// Is this a valid tar header (its checksum matches, as an unsigned or a signed byte sum)?
fn tar_checksum_ok(h: &[u8; BLOCK]) -> bool {
    let Ok(stored) = parse_octal(&h[148..156]) else {
        return false;
    };
    let (mut unsigned, mut signed) = (0u64, 0i64);
    for (i, &b) in h.iter().enumerate() {
        let b = if (148..156).contains(&i) { b' ' } else { b };
        unsigned += u64::from(b);
        signed += i64::from(b as i8);
    }
    stored == unsigned || i64::try_from(stored) == Ok(signed)
}

/// An octal number field (leading spaces or NULs, digits, then a space or NUL), or GNU's base-256 (top bit set).
fn parse_octal(field: &[u8]) -> Result<u64> {
    let mut v: u64 = 0;
    if let Some((&first, rest)) = field.split_first()
        && first & 0x80 != 0
    {
        v = u64::from(first & 0x7F);
        for &b in rest {
            v = v
                .checked_mul(256)
                .and_then(|v| v.checked_add(u64::from(b)))
                .ok_or(ArchiveError::Corrupt)?;
        }
        return Ok(v);
    }
    let mut digits = false;
    for &b in field {
        match b {
            b'0'..=b'7' => {
                v = v
                    .checked_mul(8)
                    .and_then(|v| v.checked_add(u64::from(b - b'0')))
                    .ok_or(ArchiveError::Corrupt)?;
                digits = true;
            }
            b' ' | 0 if !digits => {}
            b' ' | 0 => break,
            _ => return Err(ArchiveError::Corrupt),
        }
    }
    Ok(v)
}

/// The length of a NUL-terminated field.
fn cstr_len(field: &[u8]) -> usize {
    field.iter().position(|&b| b == 0).unwrap_or(field.len())
}

/// A header's own name (ustar: prefix + `/` + name), into `name`. Returns its length (it always fits: 256).
fn tar_header_name(h: &[u8; BLOCK], name: &mut [u8; NAME_MAX]) -> usize {
    let mut len = 0;
    let mut push = |bytes: &[u8]| {
        for &b in bytes {
            if let Some(slot) = name.get_mut(len) {
                *slot = b;
                len += 1;
            }
        }
    };
    if &h[257..262] == b"ustar" {
        let prefix = &h[345..500];
        let p = cstr_len(prefix);
        if p > 0 {
            push(&prefix[..p]);
            push(b"/");
        }
    }
    let n = cstr_len(&h[..100]);
    push(&h[..n]);
    len
}

/// Reads a pax extended header's records (`<len> <key>=<value>\n`) and keeps a `path` value in `name`. Returns
/// (length, truncated) if there was one. Malformed records end the parse (the rest is skipped).
fn tar_pax_path(
    st: &mut Stream,
    block: &mut [u8; BLOCK],
    mut size: u64,
    name: &mut [u8; NAME_MAX],
) -> Result<Option<(usize, bool)>> {
    #[derive(PartialEq)]
    enum P {
        Len,
        Key,
        Val,
        Bad,
    }
    let mut state = P::Len;
    let (mut rec_len, mut used) = (0u64, 0u64);
    let mut key = [0u8; 8];
    let mut key_len = 0;
    let mut is_path = false;
    let (mut val_len, mut val_trunc) = (0, false);
    let mut found = None;
    while size > 0 {
        let want = (BLOCK as u64).min(size) as usize;
        st.read_exact(&mut block[..want])?;
        size -= want as u64;
        for &b in &block[..want] {
            used += 1;
            match state {
                P::Len => match b {
                    b'0'..=b'9' if rec_len < 1 << 32 => rec_len = rec_len * 10 + u64::from(b - b'0'),
                    b' ' if rec_len > 0 => {
                        state = P::Key;
                        key_len = 0;
                    }
                    _ => state = P::Bad,
                },
                P::Key => {
                    if b == b'=' {
                        is_path = key_len == 4 && key[..4] == *b"path";
                        state = P::Val;
                        val_len = 0;
                        val_trunc = false;
                    } else if let Some(slot) = key.get_mut(key_len) {
                        *slot = b;
                        key_len += 1;
                    } else {
                        key_len = 9; // too long to be "path"
                    }
                }
                P::Val => {
                    if used >= rec_len {
                        // The record's closing newline.
                        if is_path {
                            found = Some((val_len, val_trunc));
                        }
                        state = P::Len;
                        rec_len = 0;
                        used = 0;
                    } else if is_path {
                        match name.get_mut(val_len) {
                            Some(slot) => {
                                *slot = b;
                                val_len += 1;
                            }
                            None => val_trunc = true,
                        }
                    }
                }
                P::Bad => {}
            }
            if state == P::Key && used >= rec_len {
                state = P::Bad; // the record ended before its value
            }
        }
    }
    Ok(found)
}

/// Walks a tar stream, calling `f` for each regular file; stops when `f` returns false. Returns
/// (entries reported, ran to the end).
fn tar_walk(
    st: &mut Stream,
    block: &mut [u8; BLOCK],
    name: &mut [u8; NAME_MAX],
    f: &mut dyn FnMut(&Entry) -> bool,
) -> Result<(u32, bool)> {
    let mut count = 0;
    let mut zeros = 0;
    let mut pending: Option<(usize, bool)> = None;
    loop {
        let n = st.read_upto(block)?;
        if n == 0 {
            return Ok((count, true)); // ended without the two zero blocks: accepted
        }
        if n < BLOCK {
            return Err(ArchiveError::Truncated);
        }
        if block.iter().all(|&b| b == 0) {
            zeros += 1;
            if zeros == 2 {
                return Ok((count, true));
            }
            continue;
        }
        zeros = 0;
        if !tar_checksum_ok(block) {
            return Err(ArchiveError::Corrupt);
        }
        let size = parse_octal(&block[124..136])?;
        if size >= MAX_STREAM {
            return Err(ArchiveError::Corrupt);
        }
        let padded = (size + (BLOCK as u64 - 1)) & !(BLOCK as u64 - 1);
        match block[156] {
            0 | b'0' | b'7' => {
                let (len, truncated) = match pending.take() {
                    Some(p) => p,
                    None => (tar_header_name(block, name), false),
                };
                let is_dir = !truncated && name[..len].last() == Some(&b'/');
                if !is_dir {
                    let entry = Entry {
                        name: &name[..len],
                        name_truncated: truncated,
                        location: Location {
                            offset: st.total,
                            compressed: 0,
                            size,
                            crc: 0,
                            method: 8,
                            encrypted: false,
                        },
                    };
                    count += 1;
                    if !f(&entry) {
                        return Ok((count, false));
                    }
                }
                st.skip(padded)?;
            }
            b'L' => {
                // GNU long name: the data is the next entry's name.
                let keep = size.min(NAME_MAX as u64) as usize;
                st.read_exact(&mut name[..keep])?;
                let len = cstr_len(&name[..keep]);
                pending = Some((len, size > NAME_MAX as u64 && len == keep));
                st.skip(padded - keep as u64)?;
            }
            b'x' => {
                if let Some(p) = tar_pax_path(st, block, size, name)? {
                    pending = Some(p);
                }
                st.skip(padded - size)?;
            }
            _ => {
                pending = None;
                st.skip(padded)?;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// zip (PKWARE APPNOTE 6.3).

const ZIP_EOCD: [u8; 4] = *b"PK\x05\x06";
const ZIP_EOCD64_LOCATOR: [u8; 4] = *b"PK\x06\x07";
const ZIP_CENTRAL: [u8; 4] = *b"PK\x01\x02";
const ZIP_LOCAL: [u8; 4] = *b"PK\x03\x04";

/// Finds the End of Central Directory record: the last `PK 5 6` in the final 64 KB + 22 bytes whose comment
/// fits in the file.
fn find_eocd(rd: &mut dyn ReadAt, buf: &mut [u8; INPUT], len: u64) -> Result<u64> {
    if len < 22 {
        return Err(ArchiveError::Unknown);
    }
    let lowest = (len - 22).saturating_sub(0xFFFF);
    let mut hi = len;
    loop {
        let lo = lowest.max(hi.saturating_sub(INPUT as u64));
        let n = (hi - lo) as usize;
        read_full(rd, lo, &mut buf[..n])?;
        let mut i = n.saturating_sub(4) + 1;
        while i > 0 {
            i -= 1;
            if buf.get(i..i + 4) == Some(&ZIP_EOCD[..]) {
                let pos = lo + i as u64;
                if pos + 22 <= len {
                    let mut rec = [0u8; 22];
                    read_full(rd, pos, &mut rec)?;
                    if pos + 22 + u64::from(le16(&rec, 20)) <= len {
                        return Ok(pos);
                    }
                }
            }
        }
        if lo == lowest {
            return Err(ArchiveError::Unknown);
        }
        hi = lo + 3; // overlap, so a signature across the boundary is seen
    }
}

/// What a file that is neither a gzip nor a zip with its end is, as far as the board can say (PLAN M8.34:
/// an 873 MB `.zip` and a `mods.tar (2).gz` were both "not a zip or gzip file"): a zip cut short, a tar that
/// isn't compressed, or neither.
fn not_an_archive(rd: &mut dyn ReadAt, block: &mut [u8; BLOCK], len: u64) -> ArchiveError {
    if len >= 4 && read_full(rd, 0, &mut block[..4]).is_ok() && block[..4] == ZIP_LOCAL {
        return ArchiveError::NoEnd;
    }
    if len >= BLOCK as u64 && read_full(rd, 0, block).is_ok() && tar_checksum_ok(block) {
        return ArchiveError::PlainTar;
    }
    ArchiveError::Unknown
}

// ---------------------------------------------------------------------------------------------------------------
// The archive.

/// An opened archive: small and `Copy`; the reader and workspace are passed to each call.
#[derive(Clone, Copy, Debug)]
pub struct Archive<'n> {
    format: Format,
    /// The archive's own file name (or path): a plain `.gz` without a stored name is named after it.
    file_name: &'n [u8],
    len: u64,
    cd_offset: u64,
    cd_size: u64,
    count: u16,
}

impl<'n> Archive<'n> {
    /// Recognises the archive (zip by its End of Central Directory, gzip by its magic; a gzip whose first 512
    /// inflated bytes are a tar header is a tar.gz). `file_name` names a plain `.gz` that doesn't store a name.
    pub fn open(rd: &mut dyn ReadAt, ws: &mut Workspace, file_name: &'n [u8]) -> Result<Archive<'n>> {
        let len = rd.size();
        let mut archive = Archive {
            format: Format::Zip,
            file_name,
            len,
            cd_offset: 0,
            cd_size: 0,
            count: 0,
        };
        let mut magic = [0u8; 2];
        if len >= 2 {
            read_full(rd, 0, &mut magic)?;
        }
        if magic == [0x1F, 0x8B] {
            if len < 18 {
                return Err(ArchiveError::Truncated);
            }
            let Workspace {
                inflater,
                window,
                input,
                name,
                block,
            } = ws;
            let mut st = Stream::new(rd, inflater, window, input, 0, len - 8, false);
            gzip_header(&mut st, name)?;
            let n = st.read_upto(block)?;
            let is_tar = n == BLOCK && (block.iter().all(|&b| b == 0) || tar_checksum_ok(block));
            archive.format = if is_tar { Format::TarGz } else { Format::Gz };
            return Ok(archive);
        }

        let eocd = match find_eocd(rd, &mut ws.input, len) {
            Err(ArchiveError::Unknown) => return Err(not_an_archive(rd, &mut ws.block, len)),
            other => other?,
        };
        let mut rec = [0u8; 22];
        read_full(rd, eocd, &mut rec)?;
        if eocd >= 20 {
            let mut sig = [0u8; 4];
            read_full(rd, eocd - 20, &mut sig)?;
            if sig == ZIP_EOCD64_LOCATOR {
                return Err(ArchiveError::Zip64);
            }
        }
        let (disk, cd_disk) = (le16(&rec, 4), le16(&rec, 6));
        let (here, total) = (le16(&rec, 8), le16(&rec, 10));
        let (cd_size, cd_offset) = (le32(&rec, 12), le32(&rec, 16));
        if [disk, cd_disk, here, total].contains(&0xFFFF) || cd_size == u32::MAX || cd_offset == u32::MAX {
            return Err(ArchiveError::Zip64);
        }
        if disk != 0 || cd_disk != 0 || here != total {
            return Err(ArchiveError::MultiDisk);
        }
        let (cd_offset, cd_size) = (u64::from(cd_offset), u64::from(cd_size));
        if cd_offset + cd_size > eocd {
            return Err(ArchiveError::Corrupt);
        }
        archive.cd_offset = cd_offset;
        archive.cd_size = cd_size;
        archive.count = total;
        Ok(archive)
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Calls `f` for each file (directories, links and the like are left out) until it returns false. Returns
    /// how many entries were reported. A tar.gz is inflated as it goes (no buffer for the tar), and, if the walk
    /// reaches the end, its gzip trailer is checked, so an error may come after some entries were reported.
    pub fn list(&self, rd: &mut dyn ReadAt, ws: &mut Workspace, mut f: impl FnMut(&Entry) -> bool) -> Result<u32> {
        match self.format {
            Format::Zip => self.list_zip(rd, ws, &mut f),
            Format::TarGz => {
                let Workspace {
                    inflater,
                    window,
                    input,
                    name,
                    block,
                } = ws;
                let mut st = Stream::new(rd, inflater, window, input, 0, self.len.saturating_sub(8), false);
                gzip_header(&mut st, name)?;
                let (count, to_end) = tar_walk(&mut st, block, name, &mut f)?;
                if to_end {
                    st.drain()?;
                    st.check_gzip_trailer()?;
                }
                Ok(count)
            }
            Format::Gz => {
                let Workspace {
                    inflater,
                    window,
                    input,
                    name,
                    ..
                } = ws;
                let mut st = Stream::new(rd, inflater, window, input, 0, self.len.saturating_sub(8), false);
                let (mut len, mut truncated, has_name) = gzip_header(&mut st, name)?;
                if !has_name || len == 0 {
                    // Named after the archive: its last path part without `.gz`.
                    let base_start = self.file_name.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1);
                    let base = &self.file_name[base_start..];
                    let base = if ends_with_ignore_case(base, b".gz") {
                        &base[..base.len() - 3]
                    } else {
                        base
                    };
                    len = base.len().min(NAME_MAX);
                    truncated = base.len() > NAME_MAX;
                    name[..len].copy_from_slice(&base[..len]);
                }
                let mut t = [0u8; 4];
                read_full(rd, self.len.saturating_sub(4), &mut t)?;
                let entry = Entry {
                    name: &name[..len],
                    name_truncated: truncated,
                    location: Location {
                        offset: 0,
                        compressed: 0,
                        size: u64::from(le32(&t, 0)),
                        crc: 0,
                        method: 8,
                        encrypted: false,
                    },
                };
                f(&entry);
                Ok(1)
            }
        }
    }

    fn list_zip(&self, rd: &mut dyn ReadAt, ws: &mut Workspace, f: &mut dyn FnMut(&Entry) -> bool) -> Result<u32> {
        let end = self.cd_offset + self.cd_size;
        let mut off = self.cd_offset;
        let mut reported = 0;
        for _ in 0..self.count {
            if off + 46 > end {
                return Err(ArchiveError::Corrupt);
            }
            let mut h = [0u8; 46];
            read_full(rd, off, &mut h)?;
            if h[..4] != ZIP_CENTRAL {
                return Err(ArchiveError::Corrupt);
            }
            let flags = le16(&h, 8);
            let method = le16(&h, 10);
            let crc = le32(&h, 16);
            let (csize, usize_, local) = (le32(&h, 20), le32(&h, 24), le32(&h, 42));
            let (nlen, xlen, clen) = (le16(&h, 28), le16(&h, 30), le16(&h, 32));
            if [csize, usize_, local].contains(&u32::MAX) || le16(&h, 34) == 0xFFFF {
                return Err(ArchiveError::Zip64);
            }
            let rec_end = off + 46 + u64::from(nlen) + u64::from(xlen) + u64::from(clen);
            if rec_end > end {
                return Err(ArchiveError::Corrupt);
            }
            let nlen = usize::from(nlen);
            let keep = nlen.min(NAME_MAX);
            read_full(rd, off + 46, &mut ws.name[..keep])?;
            let mut last = ws.name[..keep].last().copied();
            if nlen > keep {
                let mut b = [0u8; 1];
                read_full(rd, off + 46 + nlen as u64 - 1, &mut b)?;
                last = Some(b[0]);
            }
            if nlen > 0 && last != Some(b'/') {
                let entry = Entry {
                    name: &ws.name[..keep],
                    name_truncated: nlen > keep,
                    location: Location {
                        offset: u64::from(local),
                        compressed: u64::from(csize),
                        size: u64::from(usize_),
                        crc,
                        method,
                        encrypted: flags & 1 != 0,
                    },
                };
                reported += 1;
                if !f(&entry) {
                    break;
                }
            }
            off = rec_end;
        }
        Ok(reported)
    }

    /// The location of the file called exactly `name` (cut names never match).
    pub fn find(&self, rd: &mut dyn ReadAt, ws: &mut Workspace, name: &[u8]) -> Result<Location> {
        let mut found = None;
        self.list(rd, ws, |e| {
            if !e.name_truncated && e.name == name {
                found = Some(e.location);
                false
            } else {
                true
            }
        })?;
        found.ok_or(ArchiveError::NotFound)
    }

    /// The first playable file ([`is_playable`]), its name copied to `name_out` (cut to fit). Returns its
    /// location and the name's length.
    pub fn first_playable(
        &self,
        rd: &mut dyn ReadAt,
        ws: &mut Workspace,
        name_out: &mut [u8],
    ) -> Result<(Location, usize)> {
        let mut found = None;
        self.list(rd, ws, |e| {
            if is_playable(e.name) {
                let n = e.name.len().min(name_out.len());
                name_out[..n].copy_from_slice(&e.name[..n]);
                found = Some((e.location, n));
                false
            } else {
                true
            }
        })?;
        found.ok_or(ArchiveError::NotFound)
    }

    /// Extracts one file into `out` and checks it (zip: CRC-32 and size; tar.gz and gz: the whole stream's
    /// trailer). Returns its length. `TooBig` if it doesn't fit `out` (nothing is read then).
    pub fn extract(&self, rd: &mut dyn ReadAt, ws: &mut Workspace, loc: &Location, out: &mut [u8]) -> Result<usize> {
        let size = usize::try_from(loc.size)
            .ok()
            .filter(|&s| s <= out.len())
            .ok_or(ArchiveError::TooBig { size: loc.size })?;
        let out = &mut out[..size];
        let Workspace {
            inflater,
            window,
            input,
            name,
            ..
        } = ws;
        match self.format {
            Format::Zip => {
                if loc.encrypted {
                    return Err(ArchiveError::Encrypted);
                }
                if loc.method != 0 && loc.method != 8 {
                    return Err(ArchiveError::Method(loc.method));
                }
                let mut h = [0u8; 30];
                read_full(rd, loc.offset, &mut h)?;
                if h[..4] != ZIP_LOCAL {
                    return Err(ArchiveError::Corrupt);
                }
                let data = loc.offset + 30 + u64::from(le16(&h, 26)) + u64::from(le16(&h, 28));
                let end = data + loc.compressed;
                if end > self.len {
                    return Err(ArchiveError::Truncated);
                }
                let mut st = Stream::new(rd, inflater, window, input, data, end, loc.method == 8);
                let got = st.read_upto(out)?;
                if got != size || st.ready()? != 0 {
                    return Err(ArchiveError::Size);
                }
                if !st.crc != loc.crc {
                    return Err(ArchiveError::Crc);
                }
                Ok(size)
            }
            Format::TarGz | Format::Gz => {
                let mut st = Stream::new(rd, inflater, window, input, 0, self.len.saturating_sub(8), false);
                gzip_header(&mut st, name)?;
                st.skip(loc.offset)?;
                let got = st.read_upto(out)?;
                if got != size {
                    return Err(if self.format == Format::Gz {
                        ArchiveError::Size
                    } else {
                        ArchiveError::Truncated
                    });
                }
                if self.format == Format::Gz && st.ready()? != 0 {
                    return Err(ArchiveError::Size);
                }
                st.drain()?;
                st.check_gzip_trailer()?;
                Ok(size)
            }
        }
    }

    /// Starts extracting a zip entry a piece at a time into a buffer of `out_len` bytes (see [`Piecewise`]). `TooBig` if
    /// it doesn't fit; tar.gz and gz archives aren't read this way (`Method(0)`).
    pub fn extract_begin(
        &self,
        rd: &mut dyn ReadAt,
        ws: &mut Workspace,
        loc: &Location,
        out_len: usize,
    ) -> Result<Piecewise> {
        let size = usize::try_from(loc.size)
            .ok()
            .filter(|&s| s <= out_len)
            .ok_or(ArchiveError::TooBig { size: loc.size })?;
        if self.format != Format::Zip {
            return Err(ArchiveError::Method(0));
        }
        if loc.encrypted {
            return Err(ArchiveError::Encrypted);
        }
        if loc.method != 0 && loc.method != 8 {
            return Err(ArchiveError::Method(loc.method));
        }
        let mut h = [0u8; 30];
        read_full(rd, loc.offset, &mut h)?;
        if h[..4] != ZIP_LOCAL {
            return Err(ArchiveError::Corrupt);
        }
        let data = loc.offset + 30 + u64::from(le16(&h, 26)) + u64::from(le16(&h, 28));
        let end = data + loc.compressed;
        if end > self.len {
            return Err(ArchiveError::Truncated);
        }
        let Workspace {
            inflater,
            window,
            input,
            ..
        } = ws;
        let st = Stream::new(rd, inflater, window, input, data, end, loc.method == 8).state();
        Ok(Piecewise {
            st,
            size,
            got: 0,
            crc: loc.crc,
        })
    }

    /// Extracts up to `max` more bytes of `p`'s entry into `out` (the same buffer each call, at least the entry's
    /// size). `Ok(true)` once the whole entry is there and checked (CRC-32 and size).
    pub fn extract_more(
        &self,
        rd: &mut dyn ReadAt,
        ws: &mut Workspace,
        p: &mut Piecewise,
        out: &mut [u8],
        max: usize,
    ) -> Result<bool> {
        let Workspace {
            inflater,
            window,
            input,
            ..
        } = ws;
        let mut st = Stream::resume(rd, inflater, window, input, &p.st);
        let to = (p.got + max.max(1)).min(p.size);
        let dst = out
            .get_mut(p.got..to)
            .ok_or(ArchiveError::TooBig { size: p.size as u64 })?;
        let n = st.read_upto(dst)?;
        p.got += n;
        let finished = p.got == p.size;
        if n < dst.len() {
            return Err(ArchiveError::Size);
        }
        if finished {
            if st.ready()? != 0 {
                return Err(ArchiveError::Size);
            }
            if !st.crc != p.crc {
                return Err(ArchiveError::Crc);
            }
        }
        p.st = st.state();
        Ok(finished)
    }

    /// [`Archive::find`] then [`Archive::extract`] (for a tar.gz that inflates the stream twice).
    pub fn extract_named(&self, rd: &mut dyn ReadAt, ws: &mut Workspace, name: &[u8], out: &mut [u8]) -> Result<usize> {
        let loc = self.find(rd, ws, name)?;
        self.extract(rd, ws, &loc, out)
    }
}

#[cfg(test)]
mod tests;

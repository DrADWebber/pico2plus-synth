// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The built-in sounds (PLAN M10.7, DECISIONS D-30, SPEC §16.14): a General MIDI SoundFont and drum kits in the
//! board's flash, for a board without a card (the Picos) and as the Fruit Jam's fallback.
//!
//! An option of the `auto` image (`dev/check.sh --sounds`): `synth-host sounds` writes one **blob** and
//! `synth-host uf2 --sounds` puts it at [`FLASH_AT`], apart from the program, so the image is unchanged without it.
//! The blob, all little-endian:
//!
//! | Bytes | Field |
//! |---|---|
//! | 0–7 | magic `FJSOUNDS` |
//! | 8–9 | version (1) |
//! | 10–11 | entries (1–[`MAX_ENTRIES`]) |
//! | 12–15 | the blob's length in bytes |
//! | 16–19 | CRC-32 of the header and the table of contents, these 4 bytes counted as 0 |
//! | 20–31 | 0 |
//! | 32… | the table of contents: per entry [`ENTRY`] bytes: kind (1 font, 2 kit, 3 credits), 0, 0, 0, offset (from the blob's start), length, CRC-32 of the data, name ([`NAME_MAX`] bytes, UTF-8, zero-padded) |
//! | … | the entries' data, each at a multiple of 4 |
//!
//! A font entry is a plain SF2 file (at most [`FONT_MAX`] bytes; owner: an SF3 took 47 s to decode on
//! the board), a kit entry a kit's one-preset SoundFont as `kit::image` writes it (what the board would build from
//! the kit's WAVs), the credits entry one line of text. The board never plays from flash (a flash save turns XIP
//! off, SPEC §3.6): the font and a kit are copied into the PSRAM.

use crate::storage::crc::{Crc32, crc32};

/// Where the blob starts in flash (5 MiB: the program must end below it), and the most it may take (7 MiB, to the
/// overlays' bytes at 12 MiB).
pub const FLASH_AT: u32 = 0x1050_0000;
pub const FLASH_LEN: u32 = 7 << 20;
/// The longest font entry: the board copies it whole to the start of the PSRAM, below its loading area's end less
/// the room for a MIDI file (the firmware asserts it fits).
pub const FONT_MAX: usize = 7 << 20;
const _: () = assert!(FONT_MAX <= FLASH_LEN as usize);
/// The blob's first bytes.
pub const MAGIC: [u8; 8] = *b"FJSOUNDS";
/// The format's version: a board refuses any other.
pub const VERSION: u16 = 1;
/// The header's bytes, before the table of contents.
pub const HEADER: usize = 32;
/// Bytes per table-of-contents entry.
pub const ENTRY: usize = 64;
/// The most entries a blob holds.
pub const MAX_ENTRIES: usize = 16;
/// The longest entry name (bytes).
pub const NAME_MAX: usize = ENTRY - 16;

/// What an entry holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A General MIDI SoundFont (a plain SF2, copied whole into the PSRAM).
    Font = 1,
    /// A drum kit's one-preset SoundFont (`kit::image`).
    Kit = 2,
    /// The credits line (`version`, `sf`).
    Credits = 3,
}

impl Kind {
    fn from_u8(b: u8) -> Option<Kind> {
        match b {
            1 => Some(Kind::Font),
            2 => Some(Kind::Kit),
            3 => Some(Kind::Credits),
            _ => None,
        }
    }
}

/// Why a blob is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobError {
    /// Shorter than its header, its table of contents or the length it gives.
    TooShort,
    /// Not a blob (erased flash: 0xFF).
    Magic,
    /// Another version of the format.
    Version(u16),
    /// No entries, or more than [`MAX_ENTRIES`].
    Count,
    /// The header's or the table's CRC is wrong.
    HeaderCrc,
    /// Entry `n` has an unknown kind, a name that isn't UTF-8, or data outside the blob.
    Entry(usize),
    /// Entry `n`'s data doesn't match its CRC.
    EntryCrc(usize),
    /// (Writing) a name longer than [`NAME_MAX`], or no room in the output.
    Write,
}

fn le16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// One entry of a [`Blob`].
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub kind: Kind,
    pub name: &'a str,
    pub data: &'a [u8],
    pub crc: u32,
}

impl Entry<'_> {
    /// Whether the data matches its CRC (a few hundred ms for a few MB on the board: checked once per load).
    pub fn check(&self) -> bool {
        crc32(self.data) == self.crc
    }
}

/// A parsed blob: its header and table of contents are checked (magic, version, CRC, every entry inside it); the
/// entries' data are checked with [`Entry::check`] or [`Blob::verify`].
#[derive(Clone, Copy, Debug)]
pub struct Blob<'a> {
    data: &'a [u8],
    count: usize,
}

impl<'a> Blob<'a> {
    /// Reads the header and the table of contents at the start of `bytes` (the flash region, or a file).
    pub fn parse(bytes: &'a [u8]) -> Result<Blob<'a>, BlobError> {
        if bytes.len() < HEADER {
            return Err(BlobError::TooShort);
        }
        if bytes.get(..8) != Some(&MAGIC[..]) {
            return Err(BlobError::Magic);
        }
        let version = le16(bytes, 8);
        if version != VERSION {
            return Err(BlobError::Version(version));
        }
        let count = usize::from(le16(bytes, 10));
        if count == 0 || count > MAX_ENTRIES {
            return Err(BlobError::Count);
        }
        let total = le32(bytes, 12) as usize;
        let head = HEADER + count * ENTRY;
        if total < head || bytes.len() < total {
            return Err(BlobError::TooShort);
        }
        let data = bytes.get(..total).ok_or(BlobError::TooShort)?;
        if header_crc(data, count) != le32(data, 16) {
            return Err(BlobError::HeaderCrc);
        }
        let blob = Blob { data, count };
        for i in 0..count {
            blob.entry(i).ok_or(BlobError::Entry(i))?;
        }
        Ok(blob)
    }

    /// The blob's bytes.
    pub fn bytes(&self) -> &'a [u8] {
        self.data
    }

    /// Its length in bytes.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// How many entries it has.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Entry `i` (`None` past the end, or if it is malformed: `parse` refuses such a blob).
    pub fn entry(&self, i: usize) -> Option<Entry<'a>> {
        if i >= self.count {
            return None;
        }
        let at = HEADER + i * ENTRY;
        let e = self.data.get(at..at + ENTRY)?;
        let kind = Kind::from_u8(e[0])?;
        let (off, len, crc) = (le32(e, 4) as usize, le32(e, 8) as usize, le32(e, 12));
        let raw = &e[16..];
        let name = core::str::from_utf8(&raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())]).ok()?;
        if off < HEADER + self.count * ENTRY {
            return None;
        }
        let data = self.data.get(off..off.checked_add(len)?)?;
        Some(Entry { kind, name, data, crc })
    }

    /// The entries, in order.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> + '_ {
        (0..self.count).filter_map(|i| self.entry(i))
    }

    /// The first font entry.
    pub fn font(&self) -> Option<Entry<'a>> {
        self.entries().find(|e| e.kind == Kind::Font)
    }

    /// The kit entries, in order.
    pub fn kits(&self) -> impl Iterator<Item = Entry<'a>> + '_ {
        self.entries().filter(|e| e.kind == Kind::Kit)
    }

    /// The kit called `name` (ASCII case ignored).
    pub fn kit(&self, name: &str) -> Option<Entry<'a>> {
        self.kits().find(|e| e.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The credits line (empty without one).
    pub fn credits(&self) -> &'a str {
        self.entries()
            .find(|e| e.kind == Kind::Credits)
            .and_then(|e| core::str::from_utf8(e.data).ok())
            .unwrap_or("")
    }

    /// Checks every entry's data against its CRC.
    pub fn verify(&self) -> Result<(), BlobError> {
        for i in 0..self.count {
            if !self.entry(i).is_some_and(|e| e.check()) {
                return Err(BlobError::EntryCrc(i));
            }
        }
        Ok(())
    }
}

/// CRC-32 of the header and the table of contents with the CRC field counted as 0.
fn header_crc(data: &[u8], count: usize) -> u32 {
    let head = data.get(..HEADER + count * ENTRY).unwrap_or(&[]);
    let mut c = Crc32::new();
    c.update(head.get(..16).unwrap_or(&[]));
    c.update(&[0; 4]);
    c.update(head.get(20..).unwrap_or(&[]));
    c.finish()
}

/// An entry to write: kind, name, data.
pub type NewEntry<'a> = (Kind, &'a str, &'a [u8]);

/// The bytes [`write`] needs for `entries`.
pub fn blob_len(entries: &[NewEntry]) -> usize {
    let mut at = HEADER + entries.len() * ENTRY;
    for (_, _, d) in entries {
        at = at.next_multiple_of(4) + d.len();
    }
    at.next_multiple_of(4)
}

/// Writes a blob of `entries` into `out` (at least [`blob_len`] bytes); returns its length.
pub fn write(entries: &[NewEntry], out: &mut [u8]) -> Result<usize, BlobError> {
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return Err(BlobError::Count);
    }
    let total = blob_len(entries);
    let out = out.get_mut(..total).ok_or(BlobError::Write)?;
    out.fill(0);
    out[..8].copy_from_slice(&MAGIC);
    out[8..10].copy_from_slice(&VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    out[12..16].copy_from_slice(&(total as u32).to_le_bytes());
    let mut at = HEADER + entries.len() * ENTRY;
    for (i, (kind, name, data)) in entries.iter().enumerate() {
        if name.len() > NAME_MAX {
            return Err(BlobError::Write);
        }
        at = at.next_multiple_of(4);
        let e = HEADER + i * ENTRY;
        out[e] = *kind as u8;
        out[e + 4..e + 8].copy_from_slice(&(at as u32).to_le_bytes());
        out[e + 8..e + 12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        out[e + 12..e + 16].copy_from_slice(&crc32(data).to_le_bytes());
        out[e + 16..e + 16 + name.len()].copy_from_slice(name.as_bytes());
        out.get_mut(at..at + data.len())
            .ok_or(BlobError::Write)?
            .copy_from_slice(data);
        at += data.len();
    }
    let crc = header_crc(out, entries.len());
    out[16..20].copy_from_slice(&crc.to_le_bytes());
    Ok(total)
}

/// The font path that means the built-in font (`sf builtin`, `"start": { "font": "builtin" }`).
pub const BUILTIN_FONT: &str = "builtin";

/// Whether a font path names the built-in font (`builtin`, `/builtin`, any case).
pub fn is_builtin_font(path: &str) -> bool {
    path.trim().trim_start_matches('/').eq_ignore_ascii_case(BUILTIN_FONT)
}

/// Where a font or a kit comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Card,
    BuiltIn,
    Nowhere,
}

/// The rule (owner): **the card wins**; the built-in sounds are the fallback when the card has none
/// (no card, a card without fonts or without that kit), and only if the blob is present and valid.
pub fn pick(on_card: bool, built_in: bool) -> From {
    match (on_card, built_in) {
        (true, _) => From::Card,
        (false, true) => From::BuiltIn,
        (false, false) => From::Nowhere,
    }
}

/// The start-up's font (SPEC §15.7) with the built-in sounds: for a font source, the card's font when the card has
/// one (`card_found`: `start.font` is there, or the font folder's search found one), else the built-in font when the
/// blob is there; `start.font` = `builtin` asks for the built-in one. No font wanted (the engines, the SID, the drum
/// machine): none.
pub fn start_font(want: crate::startup::FontWant, card_found: bool, built_in: bool) -> From {
    use crate::startup::FontWant;
    match want {
        FontWant::None => From::Nowhere,
        FontWant::Path(p) if is_builtin_font(p) => pick(false, built_in),
        FontWant::Path(_) | FontWant::Search => pick(card_found, built_in),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let font = vec![1u8; 1001];
        let kit = vec![2u8; 333];
        let entries = [
            (Kind::Font, "TimGM6mb", &font[..]),
            (Kind::Kit, "TR-808 Fischer", &kit[..]),
            (Kind::Credits, "credits", &b"Sounds: x (GPL-2)"[..]),
        ];
        let mut out = vec![0xEEu8; blob_len(&entries) + 10];
        let n = write(&entries, &mut out).unwrap();
        out.truncate(n);
        out
    }

    // REQ: BRD-1
    #[test]
    fn a_blob_round_trips_its_header_table_and_data() {
        let b = sample();
        assert_eq!(b.len() % 4, 0);
        let blob = Blob::parse(&b).unwrap();
        assert_eq!(blob.count(), 3);
        assert_eq!(blob.len(), b.len());
        let font = blob.font().unwrap();
        assert_eq!((font.name, font.data.len()), ("TimGM6mb", 1001));
        assert!(font.data.iter().all(|&x| x == 1));
        let kit = blob.kit("tr-808 fischer").unwrap();
        assert_eq!(kit.data.len(), 333);
        assert_eq!(blob.kits().count(), 1);
        assert!(blob.kit("TR-909").is_none());
        assert_eq!(blob.credits(), "Sounds: x (GPL-2)");
        assert!(blob.verify().is_ok());
        // Each entry's data is 4-byte aligned and after the table.
        for e in blob.entries() {
            let off = e.data.as_ptr() as usize - b.as_ptr() as usize;
            assert_eq!(off % 4, 0);
            assert!(off >= HEADER + 3 * ENTRY);
        }
        // Parsing the whole flash region (more bytes after the blob) gives the same blob.
        let mut region = b.clone();
        region.resize(b.len() + 4096, 0xFF);
        assert_eq!(Blob::parse(&region).unwrap().len(), b.len());
    }

    // REQ: BRD-1
    #[test]
    fn a_corrupt_or_absent_blob_is_refused() {
        let b = sample();
        assert_eq!(Blob::parse(&[0xFF; 4096]).unwrap_err(), BlobError::Magic);
        assert_eq!(Blob::parse(&b[..20]).unwrap_err(), BlobError::TooShort);
        assert_eq!(Blob::parse(&b[..b.len() - 1]).unwrap_err(), BlobError::TooShort);
        // A changed byte in the header or the table: the header CRC.
        for at in [12usize, 21, HEADER + 5, HEADER + ENTRY + 20] {
            let mut c = b.clone();
            c[at] ^= 0x40;
            assert!(Blob::parse(&c).is_err(), "byte {at}");
        }
        let mut c = b.clone();
        c[8] = 2;
        assert_eq!(Blob::parse(&c).unwrap_err(), BlobError::Version(2));
        // A changed byte in an entry's data: the header parses, the entry's CRC refuses it.
        let mut c = b.clone();
        let last = c.len() - 8;
        c[last] ^= 1;
        let blob = Blob::parse(&c).unwrap();
        assert_eq!(blob.verify().unwrap_err(), BlobError::EntryCrc(2));
        assert!(blob.font().unwrap().check());
        assert!(!blob.entry(2).unwrap().check());
    }

    // REQ: BRD-1
    #[test]
    fn writing_refuses_long_names_and_no_room() {
        let long = "x".repeat(NAME_MAX + 1);
        assert_eq!(
            write(&[(Kind::Kit, &long, &[1])], &mut [0; 256]).unwrap_err(),
            BlobError::Write
        );
        assert_eq!(
            write(&[(Kind::Kit, "k", &[1; 300])], &mut [0; 256]).unwrap_err(),
            BlobError::Write
        );
        assert_eq!(write(&[], &mut [0; 256]).unwrap_err(), BlobError::Count);
        let name = "y".repeat(NAME_MAX);
        let mut out = vec![0; 256];
        let n = write(&[(Kind::Kit, &name, &[7; 4])], &mut out).unwrap();
        assert_eq!(Blob::parse(&out[..n]).unwrap().entry(0).unwrap().name, name);
    }

    // REQ: BRD-1
    #[test]
    fn the_card_wins_and_the_built_in_sounds_are_the_fallback() {
        assert_eq!(pick(true, true), From::Card);
        assert_eq!(pick(true, false), From::Card);
        assert_eq!(pick(false, true), From::BuiltIn);
        assert_eq!(pick(false, false), From::Nowhere);
        assert!(is_builtin_font("builtin"));
        assert!(is_builtin_font(" /BuiltIn "));
        assert!(!is_builtin_font("/synth/soundfonts/builtin.sf2"));
    }

    // REQ: BRD-1, CFG-1
    #[test]
    fn the_start_up_takes_the_cards_font_first_then_the_built_in_one() {
        use crate::startup::FontWant;
        let gm = FontWant::Path("/synth/soundfonts/GeneralUser-GS.sf2");
        // The Fruit Jam with a card that has a font: the card's.
        assert_eq!(start_font(FontWant::Search, true, true), From::Card);
        assert_eq!(start_font(gm, true, true), From::Card);
        // No card (a Pico), or a card without fonts: the built-in font, if the blob is there.
        assert_eq!(start_font(FontWant::Search, false, true), From::BuiltIn);
        assert_eq!(start_font(gm, false, true), From::BuiltIn);
        assert_eq!(start_font(FontWant::Search, false, false), From::Nowhere);
        // `start.font` = `builtin` even with a card that has fonts; no font wanted: none.
        assert_eq!(start_font(FontWant::Path("builtin"), true, true), From::BuiltIn);
        assert_eq!(start_font(FontWant::Path("builtin"), true, false), From::Nowhere);
        assert_eq!(start_font(FontWant::None, true, true), From::Nowhere);
    }

    #[test]
    fn the_region_ends_where_the_overlays_bytes_start() {
        assert_eq!(FLASH_AT + FLASH_LEN, 0x10C0_0000);
        assert_eq!(FLASH_AT % 4096, 0);
        // The program below it: 5 MiB. The SF2 font (TimGM6mb, 5,969,788 B) and the four kits (871 KB) fit.
        assert_eq!(FLASH_AT - 0x1000_0000, 5 << 20);
        let (font, kits) = (5_969_788_usize, 871 * 1024_usize);
        assert!(font <= FONT_MAX && font + kits + HEADER + 16 * ENTRY <= FLASH_LEN as usize);
    }
}

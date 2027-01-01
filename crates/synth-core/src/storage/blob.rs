// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One power-cut-safe blob in flash: the drum machine's User bank (PLAN M8.32, SPEC §9.3, §16.8; REQ DRM-5). Pure
//! logic over the [`Flash`] trait, tested on the PC with the simulated NOR flash of `slots`.
//!
//! The store is **two copies** (A, then B), each `sectors` 4 KB sectors. A copy is
//! `magic "JSB1" | sequence u32 | length u32 | crc32 u32 | data…`; the CRC covers the sequence, the length and the
//! `length` bytes of data. Writing goes to the copy that is *not* the newest valid one, with sequence + 1: its
//! sectors are erased (only as many as the data needs), the data programmed, and the header last, then the copy is
//! read back and checked. A power cut (or a failure) at any point leaves that copy without a valid header or CRC, so
//! readers keep the other one: the previous blob is never lost, the new one is there only once it is whole.
//! Reading takes the valid copy with the newer sequence (wrapping compare).

use super::crc::Crc32;
use super::slots::{Flash, FlashError, SECTOR, StoreError};

const MAGIC: [u8; 4] = *b"JSB1";
/// Bytes before the data in a copy.
pub const HEADER: usize = 16;

/// Two copies of one blob, `sectors` sectors each, from `base`.
#[derive(Clone, Copy, Debug)]
pub struct BlobStore {
    base: u32,
    sectors: u32,
}

/// The newest valid copy: where its data starts, its length and sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved {
    pub data_at: u32,
    pub len: usize,
    pub seq: u32,
}

impl BlobStore {
    /// `base`: offset of copy A's first sector (a multiple of 4096); `sectors`: sectors per copy (at least 1).
    pub const fn new(base: u32, sectors: u32) -> Self {
        BlobStore { base, sectors }
    }

    /// Offset of the first sector.
    pub const fn base(&self) -> u32 {
        self.base
    }

    /// Bytes of flash used (both copies).
    pub const fn size(&self) -> u32 {
        2 * self.sectors * SECTOR as u32
    }

    /// The largest blob it holds.
    pub const fn capacity(&self) -> usize {
        (self.sectors as usize * SECTOR).saturating_sub(HEADER)
    }

    fn copies(&self) -> [u32; 2] {
        [self.base, self.base + self.sectors * SECTOR as u32]
    }

    /// The copy at `addr`, if its header and CRC are valid: (sequence, length).
    fn valid<F: Flash>(&self, f: &F, addr: u32) -> Option<(u32, usize)> {
        let mut h = [0u8; HEADER];
        f.read(addr, &mut h);
        if h[..4] != MAGIC {
            return None;
        }
        let word = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let (seq, len, crc) = (word(4), word(8), word(12));
        let len = usize::try_from(len).ok().filter(|&l| l <= self.capacity())?;
        let mut c = Crc32::new();
        c.update(&h[4..12]);
        let mut chunk = [0u8; 256];
        let mut pos = 0;
        while pos < len {
            let n = chunk.len().min(len - pos);
            f.read(addr + (HEADER + pos) as u32, &mut chunk[..n]);
            c.update(&chunk[..n]);
            pos += n;
        }
        (c.finish() == crc).then_some((seq, len))
    }

    /// The newest valid copy (`None`: nothing saved yet, or neither copy is whole).
    pub fn newest<F: Flash>(&self, f: &F) -> Option<Saved> {
        let [a, b] = self.copies();
        let pick = match (self.valid(f, a), self.valid(f, b)) {
            (Some(x), Some(y)) => {
                if y.0.wrapping_sub(x.0) as i32 > 0 {
                    (b, y)
                } else {
                    (a, x)
                }
            }
            (Some(x), None) => (a, x),
            (None, Some(y)) => (b, y),
            (None, None) => return None,
        };
        let (addr, (seq, len)) = pick;
        Some(Saved {
            data_at: addr + HEADER as u32,
            len,
            seq,
        })
    }

    /// Reads the newest blob into `out`: its length, or `None` if nothing is saved (`TooLong`: `out` is too short).
    pub fn read<F: Flash>(&self, f: &F, out: &mut [u8]) -> Result<Option<usize>, StoreError> {
        let Some(s) = self.newest(f) else {
            return Ok(None);
        };
        let dst = out.get_mut(..s.len).ok_or(StoreError::TooLong)?;
        f.read(s.data_at, dst);
        Ok(Some(s.len))
    }

    /// Writes `data` as the new blob over the older copy and checks it; returns its sequence number. The newest copy
    /// is never touched, so a failure or power cut leaves it readable.
    pub fn write<F: Flash>(&self, f: &mut F, data: &[u8]) -> Result<u32, StoreError> {
        self.write_with(f, data.len(), |at, out| {
            if let Some(src) = data.get(at..at + out.len()) {
                out.copy_from_slice(src);
            }
        })
    }

    /// [`write`](Self::write) for a blob of `len` bytes that is made piece by piece rather than held whole (the
    /// settings' JSON, PLAN M10.3): `fill(at, out)` writes the blob's bytes `at..at + out.len()` into `out` (at most
    /// 256 at a time, in order, each once). The same flash contents as `write` with those bytes.
    pub fn write_with<F: Flash>(
        &self,
        f: &mut F,
        len: usize,
        mut fill: impl FnMut(usize, &mut [u8]),
    ) -> Result<u32, StoreError> {
        if len > self.capacity() {
            return Err(StoreError::TooLong);
        }
        let [a, b] = self.copies();
        let (target, seq) = match self.newest(f) {
            Some(s) if s.data_at == a + HEADER as u32 => (b, s.seq.wrapping_add(1)),
            Some(s) => (a, s.seq.wrapping_add(1)),
            None => (a, 1),
        };
        // The header's sector first (the copy is invalid from then on), then those the data reaches.
        let sectors = (HEADER + len).div_ceil(SECTOR) as u32;
        for i in 0..sectors {
            f.erase_sector(target + i * SECTOR as u32).map_err(StoreError::Flash)?;
        }
        let mut h = [0u8; HEADER];
        h[..4].copy_from_slice(&MAGIC);
        h[4..8].copy_from_slice(&seq.to_le_bytes());
        h[8..12].copy_from_slice(&(len as u32).to_le_bytes());
        let mut c = Crc32::new();
        c.update(&h[4..12]);
        // The data in pieces that end on 256-byte flash pages (each page programmed once), the CRC as it goes.
        let mut chunk = [0u8; 256];
        let mut at = 0;
        while at < len {
            let addr = target as usize + HEADER + at;
            let n = (256 - addr % 256).min(len - at);
            let piece = &mut chunk[..n];
            fill(at, piece);
            c.update(piece);
            f.program(addr as u32, piece).map_err(StoreError::Flash)?;
            at += n;
        }
        h[12..].copy_from_slice(&c.finish().to_le_bytes());
        f.program(target, &h).map_err(StoreError::Flash)?;
        // Read back: the copy must be whole and the newest.
        match self.newest(f) {
            Some(s) if s.seq == seq && s.data_at == target + HEADER as u32 && s.len == len => Ok(seq),
            _ => Err(StoreError::Flash(FlashError::Failed)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::slots::fake::FakeFlash;
    use super::*;

    fn read_vec(s: &BlobStore, f: &FakeFlash) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; s.capacity()];
        s.read(f, &mut buf).unwrap().map(|n| {
            buf.truncate(n);
            buf
        })
    }

    fn text(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| b'a' + ((i as u8).wrapping_mul(7) ^ seed) % 26).collect()
    }

    // REQ: DRM-5
    #[test]
    fn blob_round_trips_and_starts_empty() {
        let mut f = FakeFlash::new(8 * SECTOR);
        let s = BlobStore::new(SECTOR as u32, 3);
        assert_eq!(s.capacity(), 3 * SECTOR - HEADER);
        assert_eq!(s.size(), 6 * SECTOR as u32);
        assert_eq!(read_vec(&s, &f), None, "blank flash: nothing saved");
        let long = text(s.capacity(), 1);
        assert_eq!(s.write(&mut f, &long), Ok(1));
        assert_eq!(read_vec(&s, &f).as_deref(), Some(&long[..]));
        // A shorter one after it: only its own bytes come back.
        assert_eq!(s.write(&mut f, b"{\"patterns\":[]}"), Ok(2));
        assert_eq!(read_vec(&s, &f).as_deref(), Some(&b"{\"patterns\":[]}"[..]));
        // And a third, over copy A again.
        let mid = text(5000, 9);
        assert_eq!(s.write(&mut f, &mid), Ok(3));
        assert_eq!(read_vec(&s, &f).as_deref(), Some(&mid[..]));
        assert_eq!(s.newest(&f).map(|x| x.data_at), Some(SECTOR as u32 + HEADER as u32));
        // Nothing outside the store was touched.
        assert!(f.mem[..SECTOR].iter().all(|&b| b == 0xFF));
        assert!(f.mem[7 * SECTOR..].iter().all(|&b| b == 0xFF));
    }

    // REQ: DRM-5
    #[test]
    fn oversized_blobs_and_short_buffers_are_refused() {
        let mut f = FakeFlash::new(4 * SECTOR);
        let s = BlobStore::new(0, 2);
        assert_eq!(s.write(&mut f, &vec![b'x'; s.capacity() + 1]), Err(StoreError::TooLong));
        assert_eq!(read_vec(&s, &f), None);
        s.write(&mut f, b"0123456789").unwrap();
        assert_eq!(s.read(&f, &mut [0u8; 9]), Err(StoreError::TooLong));
        assert_eq!(s.read(&f, &mut [0u8; 10]), Ok(Some(10)));
    }

    // REQ: DRM-5
    #[test]
    fn a_power_cut_at_any_point_keeps_the_previous_blob() {
        let s = BlobStore::new(0, 2);
        let old = text(6000, 3);
        let new = text(4500, 5);
        // Two blobs already written, so both copies are valid and the write goes over the older one.
        let mut base = FakeFlash::new(4 * SECTOR);
        s.write(&mut base, &text(7000, 4)).unwrap();
        s.write(&mut base, &old).unwrap();
        // The erases count once each (half-way), then one step per programmed byte.
        let steps = 2 + new.len() + HEADER;
        let mut cut = 0;
        for budget in 0..=steps + 1 {
            let mut f = FakeFlash {
                mem: base.mem.clone(),
                budget: Some(budget),
            };
            let result = s.write(&mut f, &new);
            f.budget = None; // power back on
            let got = read_vec(&s, &f).unwrap_or_else(|| panic!("budget {budget}: nothing readable"));
            if result.is_ok() {
                assert_eq!(got, new, "budget {budget}");
            } else {
                cut += 1;
                assert_eq!(got, old, "budget {budget}: a failed write must leave the previous blob");
            }
            // And the store keeps working after the cut.
            s.write(&mut f, b"after").unwrap();
            assert_eq!(read_vec(&s, &f).as_deref(), Some(&b"after"[..]), "budget {budget}");
        }
        assert_eq!(cut, steps, "every budget short of the whole write fails");
    }

    // REQ: DRM-5
    #[test]
    fn a_damaged_newest_copy_falls_back_and_sequences_wrap() {
        let mut f = FakeFlash::new(4 * SECTOR);
        let s = BlobStore::new(0, 2);
        s.write(&mut f, b"first").unwrap(); // copy A, sequence 1
        s.write(&mut f, b"second").unwrap(); // copy B, sequence 2
        // A bit of B's data flipped: B's CRC fails, A is read.
        f.mem[2 * SECTOR + HEADER] ^= 0x01;
        assert_eq!(read_vec(&s, &f).as_deref(), Some(&b"first"[..]));
        // The next write goes over the damaged copy, as it isn't the newest valid one.
        assert_eq!(s.write(&mut f, b"third"), Ok(2));
        assert_eq!(s.newest(&f).map(|x| x.data_at), Some(2 * SECTOR as u32 + HEADER as u32));
        // Copy A forced to sequence u32::MAX (header rewritten with a valid CRC): it is the newest...
        let mut fresh = FakeFlash::new(4 * SECTOR);
        let mut h = [0u8; HEADER];
        h[..4].copy_from_slice(&MAGIC);
        h[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        h[8..12].copy_from_slice(&3u32.to_le_bytes());
        let mut c = Crc32::new();
        c.update(&h[4..12]);
        c.update(b"max");
        h[12..].copy_from_slice(&c.finish().to_le_bytes());
        fresh.mem[..HEADER].copy_from_slice(&h);
        fresh.mem[HEADER..HEADER + 3].copy_from_slice(b"max");
        assert_eq!(read_vec(&s, &fresh).as_deref(), Some(&b"max"[..]));
        // ...and the next write's sequence wraps to 0 in copy B, which then wins.
        assert_eq!(s.write(&mut fresh, b"wrapped"), Ok(0));
        assert_eq!(read_vec(&s, &fresh).as_deref(), Some(&b"wrapped"[..]));
    }

    // REQ: CFG-1, DRM-5
    #[test]
    fn a_blob_made_piece_by_piece_is_the_same_as_one_written_whole() {
        let s = BlobStore::new(SECTOR as u32, 2);
        let data = text(5000, 7);
        let mut whole = FakeFlash::new(6 * SECTOR);
        let mut pieces = FakeFlash::new(6 * SECTOR);
        for round in 0..3 {
            let d = &data[..5000 - round * 1000];
            s.write(&mut whole, d).unwrap();
            let mut next = 0;
            let seq = s
                .write_with(&mut pieces, d.len(), |at, out| {
                    assert_eq!(at, next, "in order, each byte once");
                    assert!(out.len() <= 256);
                    out.copy_from_slice(&d[at..at + out.len()]);
                    next += out.len();
                })
                .unwrap();
            assert_eq!(next, d.len());
            assert_eq!(seq, round as u32 + 1);
            assert_eq!(whole.mem, pieces.mem, "round {round}");
            assert_eq!(read_vec(&s, &pieces).as_deref(), Some(d));
        }
        assert_eq!(
            s.write_with(&mut pieces, s.capacity() + 1, |_, _| {}),
            Err(StoreError::TooLong)
        );
    }
}

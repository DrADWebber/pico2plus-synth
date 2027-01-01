// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Power-cut-safe slots in flash (SPEC §9.3, REQ PAT-3, PAT-6). Pure logic over a `Flash` trait, so it is tested on
//! the PC with a simulated NOR flash; the firmware implements `Flash` for the QSPI chip.
//!
//! Slots are grouped by sector (4 KB: 4 patch slots or 2 multi slots). Each group has **two copies** (A and B, in
//! neighbouring sectors). A copy is `magic "JSP1" | sequence u32 | crc32 u32 | slot records…`, each slot record
//! being `length u16 | payload` (length 0 = empty). The CRC covers everything after the header. To write one slot,
//! the newest valid copy is read into RAM, the slot changed, and the result written over the *other* copy with
//! sequence + 1. A power cut during that write leaves the other copy's CRC invalid, so readers keep using the old
//! copy: only the slot being written can lose its new value, never anything else.

use super::crc::Crc32;

pub const SECTOR: usize = 4096;
const MAGIC: [u8; 4] = *b"JSP1";
const HEADER: usize = 12;

/// What a flash chip must offer. Addresses are offsets from the start of the flash.
pub trait Flash {
    fn read(&self, addr: u32, buf: &mut [u8]);
    /// Sets the 4 KB sector at `addr` (a multiple of 4096) to 0xFF.
    fn erase_sector(&mut self, addr: u32) -> Result<(), FlashError>;
    /// NOR flash: programming can only clear bits.
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<(), FlashError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashError {
    /// The write didn't finish (in tests: a simulated power cut).
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    BadSlot,
    TooLong,
    Flash(FlashError),
}

/// A run of sector pairs holding `slots_per_sector` slots each.
#[derive(Clone, Copy, Debug)]
pub struct SlotStore {
    base: u32,
    pairs: u32,
    slots_per_sector: usize,
}

/// Header of one copy, if its CRC is valid.
fn valid_sequence<F: Flash>(f: &F, addr: u32) -> Option<u32> {
    let mut h = [0u8; HEADER];
    f.read(addr, &mut h);
    if h[..4] != MAGIC {
        return None;
    }
    let seq = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
    let crc = u32::from_le_bytes([h[8], h[9], h[10], h[11]]);
    let mut c = Crc32::new();
    let mut chunk = [0u8; 256];
    let mut pos = HEADER;
    while pos < SECTOR {
        let n = chunk.len().min(SECTOR - pos);
        f.read(addr + pos as u32, &mut chunk[..n]);
        c.update(&chunk[..n]);
        pos += n;
    }
    (c.finish() == crc).then_some(seq)
}

impl SlotStore {
    /// `base`: offset of the first sector; `pairs`: sector pairs; `slots_per_sector`: 4 for patches, 2 for multis.
    pub const fn new(base: u32, pairs: u32, slots_per_sector: usize) -> Self {
        SlotStore {
            base,
            pairs,
            slots_per_sector,
        }
    }

    pub fn slot_count(&self) -> usize {
        self.pairs as usize * self.slots_per_sector
    }

    /// Largest payload a slot can hold.
    pub fn capacity(&self) -> usize {
        (SECTOR - HEADER) / self.slots_per_sector - 2
    }

    /// Bytes of flash used (both copies).
    pub fn size(&self) -> u32 {
        self.pairs * 2 * SECTOR as u32
    }

    fn copies(&self, pair: u32) -> [u32; 2] {
        let a = self.base + pair * 2 * SECTOR as u32;
        [a, a + SECTOR as u32]
    }

    /// The newest valid copy of `pair`: (address, sequence).
    fn newest<F: Flash>(&self, f: &F, pair: u32) -> Option<(u32, u32)> {
        let [a, b] = self.copies(pair);
        match (valid_sequence(f, a), valid_sequence(f, b)) {
            (Some(sa), Some(sb)) => Some(if sb.wrapping_sub(sa) as i32 > 0 {
                (b, sb)
            } else {
                (a, sa)
            }),
            (Some(sa), None) => Some((a, sa)),
            (None, Some(sb)) => Some((b, sb)),
            (None, None) => None,
        }
    }

    fn record_offset(&self, index: usize) -> usize {
        HEADER + index * (self.capacity() + 2)
    }

    /// Reads slot `slot` into `out`; returns its length (0 = empty or never written).
    pub fn read<F: Flash>(&self, f: &F, slot: usize, out: &mut [u8]) -> Result<usize, StoreError> {
        if slot >= self.slot_count() {
            return Err(StoreError::BadSlot);
        }
        let (pair, index) = ((slot / self.slots_per_sector) as u32, slot % self.slots_per_sector);
        let Some((addr, _)) = self.newest(f, pair) else {
            return Ok(0);
        };
        let rec = addr + self.record_offset(index) as u32;
        let mut len = [0u8; 2];
        f.read(rec, &mut len);
        let len = usize::from(u16::from_le_bytes(len)).min(self.capacity());
        let dst = out.get_mut(..len).ok_or(StoreError::TooLong)?;
        f.read(rec + 2, dst);
        Ok(len)
    }

    /// Writes `data` into slot `slot` (empty `data` clears it). `scratch` holds one sector while it is rebuilt.
    pub fn write<F: Flash>(
        &self,
        f: &mut F,
        slot: usize,
        data: &[u8],
        scratch: &mut [u8; SECTOR],
    ) -> Result<(), StoreError> {
        if slot >= self.slot_count() {
            return Err(StoreError::BadSlot);
        }
        if data.len() > self.capacity() {
            return Err(StoreError::TooLong);
        }
        let (pair, index) = ((slot / self.slots_per_sector) as u32, slot % self.slots_per_sector);
        let [a, b] = self.copies(pair);
        let (target, seq) = match self.newest(f, pair) {
            Some((addr, seq)) => {
                f.read(addr, scratch);
                (if addr == a { b } else { a }, seq.wrapping_add(1))
            }
            None => {
                // Nothing valid yet: start from all-empty slots.
                scratch.fill(0);
                (a, 1)
            }
        };
        let rec = self.record_offset(index);
        scratch[rec..rec + 2].copy_from_slice(&(data.len() as u16).to_le_bytes());
        scratch[rec + 2..rec + 2 + data.len()].copy_from_slice(data);
        scratch[rec + 2 + data.len()..rec + 2 + self.capacity()].fill(0);
        let mut c = Crc32::new();
        c.update(&scratch[HEADER..]);
        scratch[..4].copy_from_slice(&MAGIC);
        scratch[4..8].copy_from_slice(&seq.to_le_bytes());
        scratch[8..12].copy_from_slice(&c.finish().to_le_bytes());
        f.erase_sector(target).map_err(StoreError::Flash)?;
        f.program(target, &scratch[..]).map_err(StoreError::Flash)?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;

    /// NOR flash in RAM: erase sets 0xFF, program can only clear bits. `budget` counts erases and programmed bytes;
    /// when it runs out the operation stops half-way and fails (a power cut).
    pub struct FakeFlash {
        pub mem: Vec<u8>,
        pub budget: Option<usize>,
    }

    impl FakeFlash {
        pub fn new(size: usize) -> Self {
            FakeFlash {
                mem: vec![0xFF; size],
                budget: None,
            }
        }

        fn spend(&mut self) -> Result<(), FlashError> {
            match &mut self.budget {
                Some(0) => Err(FlashError::Failed),
                Some(n) => {
                    *n -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }
    }

    impl Flash for FakeFlash {
        fn read(&self, addr: u32, buf: &mut [u8]) {
            let a = addr as usize;
            buf.copy_from_slice(&self.mem[a..a + buf.len()]);
        }

        fn erase_sector(&mut self, addr: u32) -> Result<(), FlashError> {
            assert_eq!(addr as usize % SECTOR, 0);
            // A cut during an erase leaves the sector half-erased.
            let a = addr as usize;
            for i in 0..SECTOR {
                if i == SECTOR / 2 {
                    self.spend()?;
                }
                self.mem[a + i] = 0xFF;
            }
            Ok(())
        }

        fn program(&mut self, addr: u32, data: &[u8]) -> Result<(), FlashError> {
            for (i, &d) in data.iter().enumerate() {
                self.spend()?;
                self.mem[addr as usize + i] &= d;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeFlash;
    use super::*;

    fn read_vec(s: &SlotStore, f: &FakeFlash, slot: usize) -> Vec<u8> {
        let mut buf = vec![0u8; s.capacity()];
        let n = s.read(f, slot, &mut buf).unwrap();
        buf.truncate(n);
        buf
    }

    // REQ: PAT-3
    #[test]
    fn slots_round_trip_and_start_empty() {
        let mut f = FakeFlash::new(8 * SECTOR);
        let s = SlotStore::new(0, 4, 4);
        let mut scratch = [0u8; SECTOR];
        assert_eq!(s.slot_count(), 16);
        assert_eq!(s.capacity(), 1019);
        assert!(read_vec(&s, &f, 5).is_empty());
        s.write(&mut f, 5, b"hello", &mut scratch).unwrap();
        s.write(&mut f, 6, b"world!", &mut scratch).unwrap();
        s.write(&mut f, 15, &[7u8; 1019], &mut scratch).unwrap();
        assert_eq!(read_vec(&s, &f, 5), b"hello");
        assert_eq!(read_vec(&s, &f, 6), b"world!");
        assert_eq!(read_vec(&s, &f, 15), vec![7u8; 1019]);
        s.write(&mut f, 5, b"bye", &mut scratch).unwrap();
        assert_eq!(read_vec(&s, &f, 5), b"bye");
        assert_eq!(
            read_vec(&s, &f, 6),
            b"world!",
            "the neighbour in the same sector survives"
        );
        s.write(&mut f, 6, b"", &mut scratch).unwrap();
        assert!(read_vec(&s, &f, 6).is_empty());
    }

    // REQ: PAT-3
    #[test]
    fn bad_slots_and_oversized_data_are_refused() {
        let mut f = FakeFlash::new(4 * SECTOR);
        let s = SlotStore::new(0, 2, 2);
        let mut scratch = [0u8; SECTOR];
        assert_eq!(s.capacity(), 2040);
        assert_eq!(s.write(&mut f, 4, b"x", &mut scratch), Err(StoreError::BadSlot));
        assert_eq!(s.write(&mut f, 0, &[0; 2041], &mut scratch), Err(StoreError::TooLong));
        assert_eq!(s.read(&f, 9, &mut [0u8; 8]), Err(StoreError::BadSlot));
    }

    // REQ: PAT-6
    #[test]
    fn a_power_cut_at_any_point_loses_at_most_the_slot_being_written() {
        let s = SlotStore::new(0, 1, 4);
        let mut scratch = [0u8; SECTOR];
        // Two generations already written, so both copies hold valid data.
        let mut base = FakeFlash::new(2 * SECTOR);
        for (slot, data) in [(0, &b"zero"[..]), (1, b"one"), (2, b"two"), (3, b"three")] {
            s.write(&mut base, slot, data, &mut scratch).unwrap();
        }
        s.write(&mut base, 1, b"ONE", &mut scratch).unwrap();
        // Cut the power after every possible number of steps of one more write.
        let steps = 1 + 1 + SECTOR; // the erase counts once (half-way), then one step per programmed byte
        for budget in 0..=steps + 1 {
            let mut f = FakeFlash {
                mem: base.mem.clone(),
                budget: Some(budget),
            };
            let result = s.write(&mut f, 2, b"TWO!", &mut scratch);
            f.budget = None; // power back on
            let two = read_vec(&s, &f, 2);
            assert!(two == b"two" || two == b"TWO!", "budget {budget}: slot 2 = {two:?}");
            assert_eq!(read_vec(&s, &f, 0), b"zero", "budget {budget}");
            assert_eq!(read_vec(&s, &f, 1), b"ONE", "budget {budget}");
            assert_eq!(read_vec(&s, &f, 3), b"three", "budget {budget}");
            if result.is_ok() {
                assert_eq!(two, b"TWO!");
            }
            // And the store keeps working after the cut.
            s.write(&mut f, 3, b"3", &mut scratch).unwrap();
            assert_eq!(read_vec(&s, &f, 3), b"3");
            assert_eq!(read_vec(&s, &f, 1), b"ONE");
        }
    }

    // REQ: PAT-6
    #[test]
    fn sequence_numbers_wrap_safely() {
        let mut f = FakeFlash::new(2 * SECTOR);
        let s = SlotStore::new(0, 1, 4);
        let mut scratch = [0u8; SECTOR];
        s.write(&mut f, 0, b"a", &mut scratch).unwrap();
        // Force copy A's sequence to u32::MAX by rewriting it with a valid header.
        let mut sector = [0u8; SECTOR];
        f.read(0, &mut sector);
        sector[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        f.mem[..SECTOR].copy_from_slice(&sector);
        s.write(&mut f, 0, b"b", &mut scratch).unwrap(); // sequence wraps to 0 in copy B
        assert_eq!(read_vec(&s, &f, 0), b"b");
    }
}

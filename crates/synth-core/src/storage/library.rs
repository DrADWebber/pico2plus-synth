// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Patch and multi library: 4 user banks of 128 patches and 16 multis in flash, plus the read-only factory bank
//! (SPEC §9.3, §9.4; REQ PAT-3, PAT-5).

use super::blob::BlobStore;
use super::slots::{Flash, SECTOR, SlotStore, StoreError};
use crate::multi::Multi;
use crate::patch::Patch;

pub const USER_BANKS: u16 = 4;
pub const PATCHES_PER_BANK: u16 = 128;
/// The bank number that selects the factory patches (read-only, built into the firmware).
pub const FACTORY_BANK: u16 = USER_BANKS;
pub const MULTI_SLOTS: usize = 16;
/// Flash offset of the storage area: the last 2 MB of the 16 MB flash.
pub const STORAGE_BASE: u32 = 14 * 1024 * 1024;

/// User patches: 512 slots, 4 per sector pair → 128 pairs (1 MB).
pub const PATCH_STORE: SlotStore = SlotStore::new(STORAGE_BASE, (USER_BANKS as u32 * PATCHES_PER_BANK as u32) / 4, 4);
/// Multis: 16 slots, 2 per sector pair → 8 pairs (64 KB), after the patches.
pub const MULTI_STORE: SlotStore = SlotStore::new(MULTI_BASE, 8, 2);
const MULTI_BASE: u32 = STORAGE_BASE + (USER_BANKS as u32 * PATCHES_PER_BANK as u32 / 4) * 2 * SECTOR as u32;
/// The power-up record (PAT-8): one sector pair after the multis; slot 0 holds the last-used multi's number.
pub const STATE_STORE: SlotStore = SlotStore::new(MULTI_BASE + 8 * 2 * SECTOR as u32, 1, 4);
const STATE_END: u32 = MULTI_BASE + 8 * 2 * SECTOR as u32 + 2 * SECTOR as u32;
/// The drum machine's User bank (PLAN M8.32, SPEC §16.8): one blob of bank text after the power-up record, two
/// copies of 13 sectors (52 KB each: a bank's text is at most 48 KB on the board, `drums.rs`).
pub const DRUM_BANK_STORE: BlobStore = BlobStore::new(STATE_END, DRUM_BANK_SECTORS);
const DRUM_BANK_SECTORS: u32 = 13;
const DRUM_BANK_END: u32 = STATE_END + 2 * DRUM_BANK_SECTORS * SECTOR as u32;
/// The settings (`/synth.json`'s document) for boards without a card and the start-up's `board`/`packs` override
/// (PLAN M10.3, SPEC §15.7): one blob of JSON after the drum machine's User bank, two copies of 2 sectors (8 KB each;
/// the longest settings, 16 stations with long URLs, are about 5 KB).
pub const SETTINGS_STORE: BlobStore = BlobStore::new(DRUM_BANK_END, SETTINGS_SECTORS);
const SETTINGS_SECTORS: u32 = 2;
/// Flash offset just past everything stored (the firmware erases and programs nothing outside
/// `STORAGE_BASE..STORAGE_END`).
pub const STORAGE_END: u32 = DRUM_BANK_END + 2 * SETTINGS_SECTORS * SECTOR as u32;
// The whole store is in the 16 MiB flash, below its last page (picotool's RP2350-E10 block, `synth-host uf2`).
const _: () = assert!(STORAGE_END <= 16 * 1024 * 1024 - SECTOR as u32);
const _: () = assert!(DRUM_BANK_STORE.base() == STATE_END && DRUM_BANK_STORE.capacity() >= 0xC000);
const _: () = assert!(SETTINGS_STORE.base() == DRUM_BANK_STORE.base() + DRUM_BANK_STORE.size());
/// The last-used multi record: these two bytes, then the slot number.
const LAST_MULTI_TAG: [u8; 2] = *b"LM";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryError {
    /// Bank or program number out of range, or saving to the factory bank.
    BadAddress,
    /// Nothing stored there.
    Empty,
    /// Stored data that doesn't decode.
    Corrupt,
    Store(StoreError),
}

impl From<StoreError> for LibraryError {
    fn from(e: StoreError) -> Self {
        LibraryError::Store(e)
    }
}

// ── factory.bin: "JSF1", count u16, then per patch: length u16 + `Patch::to_bytes`; then optionally
//    "JSM1", count u16, then per multi: length u16 + `Multi::to_bytes` ────────────────────────────────────────

const FACTORY_MAGIC: &[u8; 4] = b"JSF1";

/// Number of patches in a factory image (0 if it isn't one).
pub fn factory_count(bin: &[u8]) -> usize {
    match bin.get(..6) {
        Some(h) if &h[..4] == FACTORY_MAGIC => usize::from(u16::from_le_bytes([h[4], h[5]])),
        _ => 0,
    }
}

/// Patch `index` of a factory image. Not inlined: its patch-sized temporaries stay out of its callers' frames (the
/// board's audio task).
#[inline(never)]
pub fn factory_patch(bin: &[u8], index: usize) -> Option<Patch> {
    if index >= factory_count(bin) {
        return None;
    }
    let mut pos = 6;
    for i in 0..=index {
        let len = usize::from(u16::from_le_bytes([*bin.get(pos)?, *bin.get(pos + 1)?]));
        let body = bin.get(pos + 2..pos + 2 + len)?;
        if i == index {
            return Patch::from_bytes(body).ok();
        }
        pos += 2 + len;
    }
    None
}

/// Where the multi section of a factory image starts (just after the patches), if it has one.
fn multi_section(bin: &[u8]) -> Option<usize> {
    let mut pos = 6;
    for _ in 0..factory_count(bin) {
        let len = usize::from(u16::from_le_bytes([*bin.get(pos)?, *bin.get(pos + 1)?]));
        pos += 2 + len;
    }
    (bin.get(pos..pos + 4)? == b"JSM1").then_some(pos)
}

/// [`factory_patch`] decoded into `patch` in place (no patch-sized temporaries: the board's core 0 stack, PLAN
/// M8.12). Returns whether it is there; when not, `patch` may be partly overwritten.
pub fn factory_patch_into(bin: &[u8], index: usize, patch: &mut Patch) -> bool {
    if index >= factory_count(bin) {
        return false;
    }
    let mut pos = 6;
    for i in 0..=index {
        let Some(len) = bin
            .get(pos..pos + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
        else {
            return false;
        };
        let Some(body) = bin.get(pos + 2..pos + 2 + len) else {
            return false;
        };
        if i == index {
            return patch.read_bytes(body).is_ok();
        }
        pos += 2 + len;
    }
    false
}

/// Number of factory multis in a factory image.
pub fn factory_multi_count(bin: &[u8]) -> usize {
    multi_section(bin)
        .and_then(|p| Some(usize::from(u16::from_le_bytes([*bin.get(p + 4)?, *bin.get(p + 5)?]))))
        .unwrap_or(0)
}

/// Factory multi `index` of a factory image.
pub fn factory_multi(bin: &[u8], index: usize) -> Option<Multi> {
    if index >= factory_multi_count(bin) {
        return None;
    }
    let mut pos = multi_section(bin)? + 6;
    for i in 0..=index {
        let len = usize::from(u16::from_le_bytes([*bin.get(pos)?, *bin.get(pos + 1)?]));
        let body = bin.get(pos + 2..pos + 2 + len)?;
        if i == index {
            return Multi::from_bytes(body).ok();
        }
        pos += 2 + len;
    }
    None
}

/// The library: where patches and multis live. The flash itself is passed to each call.
pub struct Library {
    factory: &'static [u8],
    scratch: [u8; SECTOR],
}

impl Library {
    /// `factory`: the factory image (`firmware/assets/factory.bin`, made by `synth-host make-assets`).
    pub const fn new(factory: &'static [u8]) -> Self {
        Library {
            factory,
            scratch: [0; SECTOR],
        }
    }

    pub fn factory_len(&self) -> usize {
        factory_count(self.factory)
    }

    pub fn factory_multi_len(&self) -> usize {
        factory_multi_count(self.factory)
    }

    pub fn load_factory_multi(&self, index: usize) -> Result<Multi, LibraryError> {
        factory_multi(self.factory, index).ok_or(LibraryError::Empty)
    }

    fn user_slot(bank: u16, program: u8) -> Result<usize, LibraryError> {
        if bank >= USER_BANKS || u16::from(program) >= PATCHES_PER_BANK {
            return Err(LibraryError::BadAddress);
        }
        Ok(usize::from(bank) * usize::from(PATCHES_PER_BANK) + usize::from(program))
    }

    /// Bank 0–3: user patches in flash; bank 4 (`FACTORY_BANK`): factory patches.
    pub fn load_patch<F: Flash>(&self, flash: &F, bank: u16, program: u8) -> Result<Patch, LibraryError> {
        if bank == FACTORY_BANK {
            return factory_patch(self.factory, usize::from(program)).ok_or(LibraryError::Empty);
        }
        let slot = Self::user_slot(bank, program)?;
        let mut buf = [0u8; 1024];
        let n = PATCH_STORE.read(flash, slot, &mut buf)?;
        if n == 0 {
            return Err(LibraryError::Empty);
        }
        Patch::from_bytes(&buf[..n]).map_err(|_| LibraryError::Corrupt)
    }

    pub fn save_patch<F: Flash>(
        &mut self,
        flash: &mut F,
        bank: u16,
        program: u8,
        p: &Patch,
    ) -> Result<(), LibraryError> {
        Self::user_slot(bank, program)?;
        let mut buf = [0u8; 1024];
        let n = p
            .to_bytes(&mut buf)
            .map_err(|_| LibraryError::Store(StoreError::TooLong))?;
        self.save_patch_bytes(flash, bank, program, &buf[..n])
    }

    /// [`save_patch`](Self::save_patch) for a patch already serialised (`Patch::to_bytes`): the board serialises
    /// on a bigger stack than the one that writes flash.
    pub fn save_patch_bytes<F: Flash>(
        &mut self,
        flash: &mut F,
        bank: u16,
        program: u8,
        bytes: &[u8],
    ) -> Result<(), LibraryError> {
        let slot = Self::user_slot(bank, program)?;
        PATCH_STORE.write(flash, slot, bytes, &mut self.scratch)?;
        Ok(())
    }

    pub fn load_multi<F: Flash>(&self, flash: &F, slot: usize) -> Result<Multi, LibraryError> {
        if slot >= MULTI_SLOTS {
            return Err(LibraryError::BadAddress);
        }
        let mut buf = [0u8; 2048];
        let n = MULTI_STORE.read(flash, slot, &mut buf)?;
        if n == 0 {
            return Err(LibraryError::Empty);
        }
        Multi::from_bytes(&buf[..n]).map_err(|_| LibraryError::Corrupt)
    }

    pub fn save_multi<F: Flash>(&mut self, flash: &mut F, slot: usize, m: &Multi) -> Result<(), LibraryError> {
        if slot >= MULTI_SLOTS {
            return Err(LibraryError::BadAddress);
        }
        let mut buf = [0u8; 2048];
        let n = m
            .to_bytes(&mut buf)
            .map_err(|_| LibraryError::Store(StoreError::TooLong))?;
        self.save_multi_bytes(flash, slot, &buf[..n])
    }

    /// [`save_multi`](Self::save_multi) for a multi already serialised (`Multi::to_bytes`).
    pub fn save_multi_bytes<F: Flash>(&mut self, flash: &mut F, slot: usize, bytes: &[u8]) -> Result<(), LibraryError> {
        if slot >= MULTI_SLOTS {
            return Err(LibraryError::BadAddress);
        }
        MULTI_STORE.write(flash, slot, bytes, &mut self.scratch)?;
        Ok(())
    }

    /// Empties user multi `slot`; refused (nothing written) when it is already empty. When the slot is the power-up
    /// record's multi (PAT-8) the record is cleared first, so nothing is restored at power-up (owner);
    /// returns whether it was. Power-cut safe like a save: the slot's sector pair gets a new copy (sequence + 1)
    /// with this slot's record empty and its neighbour's unchanged, written over the older copy, so a cut leaves
    /// either the old multi or none, never a half one; a cut between the two writes leaves the multi with no
    /// power-up record.
    pub fn delete_multi<F: Flash>(&mut self, flash: &mut F, slot: usize) -> Result<bool, LibraryError> {
        if slot >= MULTI_SLOTS {
            return Err(LibraryError::BadAddress);
        }
        // Read into no room: a slot holding anything answers TooLong, an empty one 0 bytes.
        if let Ok(0) = MULTI_STORE.read(flash, slot, &mut []) {
            return Err(LibraryError::Empty);
        }
        let power_up = self.last_multi(flash) == Some(slot);
        if power_up {
            STATE_STORE.write(flash, 0, &[], &mut self.scratch)?;
        }
        MULTI_STORE.write(flash, slot, &[], &mut self.scratch)?;
        Ok(power_up)
    }

    /// The multi slot used last ([`set_last_multi`](Self::set_last_multi)), restored at power-up (PAT-8).
    pub fn last_multi<F: Flash>(&self, flash: &F) -> Option<usize> {
        let mut buf = [0u8; 3];
        match STATE_STORE.read(flash, 0, &mut buf) {
            Ok(3) if buf[..2] == LAST_MULTI_TAG && usize::from(buf[2]) < MULTI_SLOTS => Some(usize::from(buf[2])),
            _ => None,
        }
    }

    /// Records `slot` as the last-used multi. Writes flash only when it changes; returns whether it wrote.
    pub fn set_last_multi<F: Flash>(&mut self, flash: &mut F, slot: usize) -> Result<bool, LibraryError> {
        if slot >= MULTI_SLOTS {
            return Err(LibraryError::BadAddress);
        }
        if self.last_multi(flash) == Some(slot) {
            return Ok(false);
        }
        let rec = [LAST_MULTI_TAG[0], LAST_MULTI_TAG[1], slot as u8];
        STATE_STORE.write(flash, 0, &rec, &mut self.scratch)?;
        Ok(true)
    }
}

/// Carries out the synth's pending program changes from the library (empty or bad slots are skipped).
/// Returns how many patches were loaded.
pub fn apply_program_requests<F: Flash>(synth: &mut crate::synth::Synth, library: &Library, flash: &F) -> usize {
    let mut loaded = 0;
    while let Some((part, bank, program)) = synth.take_program_request() {
        if let Ok(p) = library.load_patch(flash, bank, program) {
            synth.load_patch(usize::from(part), &p);
            let settings = &mut synth.multi_mut().parts[usize::from(part)];
            settings.set(crate::params::ids::PART_BANK, f32::from(bank));
            settings.set(crate::params::ids::PART_PROGRAM, f32::from(program));
            loaded += 1;
        }
    }
    loaded
}

/// Loads multi `slot` into the synth, and each part's patch from the bank/program the multi names.
pub fn load_multi_into<F: Flash>(
    synth: &mut crate::synth::Synth,
    library: &Library,
    flash: &F,
    slot: usize,
) -> Result<(), LibraryError> {
    let m = library.load_multi(flash, slot)?;
    apply_multi(synth, library, flash, &m);
    Ok(())
}

/// Loads factory multi `index` into the synth, with its part patches.
pub fn load_factory_multi_into<F: Flash>(
    synth: &mut crate::synth::Synth,
    library: &Library,
    flash: &F,
    index: usize,
) -> Result<(), LibraryError> {
    let m = library.load_factory_multi(index)?;
    apply_multi(synth, library, flash, &m);
    Ok(())
}

fn apply_multi<F: Flash>(synth: &mut crate::synth::Synth, library: &Library, flash: &F, m: &Multi) {
    synth.load_multi(m);
    for (i, part) in m.parts.iter().enumerate() {
        let bank = part.get(crate::params::ids::PART_BANK) as u16;
        let program = part.get(crate::params::ids::PART_PROGRAM) as u8;
        if let Ok(p) = library.load_patch(flash, bank, program) {
            synth.load_patch(i, &p);
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    /// Builds a factory image from patches (the host tool does the same in `make-assets`).
    pub fn factory_image(patches: &[crate::patch::Patch]) -> Vec<u8> {
        let mut out = b"JSF1".to_vec();
        out.extend_from_slice(&(patches.len() as u16).to_le_bytes());
        for p in patches {
            let mut buf = [0u8; 1024];
            let n = p.to_bytes(&mut buf).unwrap();
            out.extend_from_slice(&(n as u16).to_le_bytes());
            out.extend_from_slice(&buf[..n]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::factory_image;
    use super::*;
    use crate::params::{PARAMS, Scope, ids, patch_param_defs};
    use crate::storage::slots::fake::FakeFlash;

    fn flash() -> FakeFlash {
        FakeFlash::new(16 * 1024 * 1024)
    }

    fn named(name: &str, level: f32) -> Patch {
        let mut p = Patch::new();
        p.set_name(name);
        p.set(ids::AMP_LEVEL, level);
        p
    }

    // REQ: PAT-3
    #[test]
    fn layout_fits_the_storage_area() {
        assert_eq!(PATCH_STORE.slot_count(), 512);
        assert_eq!(MULTI_STORE.slot_count(), 16);
        assert!(STORAGE_BASE + PATCH_STORE.size() + MULTI_STORE.size() <= 16 * 1024 * 1024);
        assert_eq!(
            STORAGE_END,
            STORAGE_BASE
                + PATCH_STORE.size()
                + MULTI_STORE.size()
                + STATE_STORE.size()
                + DRUM_BANK_STORE.size()
                + SETTINGS_STORE.size()
        );
        const { assert!(STORAGE_END <= 16 * 1024 * 1024) };
    }

    // REQ: DRM-5
    #[test]
    fn the_drum_bank_store_follows_the_power_up_record_and_holds_48_kb() {
        assert_eq!(
            DRUM_BANK_STORE.base(),
            STORAGE_BASE + PATCH_STORE.size() + MULTI_STORE.size() + STATE_STORE.size()
        );
        assert_eq!(DRUM_BANK_STORE.base(), 0x00F1_2000);
        assert_eq!(DRUM_BANK_STORE.base() + DRUM_BANK_STORE.size(), 0x00F2_C000);
        assert!(DRUM_BANK_STORE.capacity() >= 48 * 1024);
        // Saving the bank leaves the patches, multis and power-up record as they were, and the other way round.
        let mut f = flash();
        let mut lib = Library::new(&[]);
        lib.save_patch(&mut f, 3, 127, &named("Last", 0.6)).unwrap();
        lib.set_last_multi(&mut f, 7).unwrap();
        let bank = vec![b'{'; 48 * 1024];
        DRUM_BANK_STORE.write(&mut f, &bank).unwrap();
        DRUM_BANK_STORE.write(&mut f, &bank[..1000]).unwrap();
        assert_eq!(lib.load_patch(&f, 3, 127).unwrap().name(), "Last");
        assert_eq!(lib.last_multi(&f), Some(7));
        lib.set_last_multi(&mut f, 8).unwrap();
        let mut out = vec![0u8; DRUM_BANK_STORE.capacity()];
        assert_eq!(DRUM_BANK_STORE.read(&f, &mut out), Ok(Some(1000)));
        assert!(
            f.mem[DRUM_BANK_STORE.base() as usize + DRUM_BANK_STORE.size() as usize..]
                .iter()
                .all(|&b| b == 0xFF)
        );
    }

    // REQ: CFG-1
    #[test]
    fn the_settings_store_follows_the_drum_bank_and_ends_the_store() {
        assert_eq!(SETTINGS_STORE.base(), 0x00F2_C000);
        assert_eq!(SETTINGS_STORE.size(), 16 * 1024);
        assert_eq!(STORAGE_END, 0x00F3_0000);
        assert!(SETTINGS_STORE.capacity() >= 8 * 1024 - 16);
        // Saving settings leaves the User bank as it was, and the other way round; nothing past the store.
        let mut f = flash();
        DRUM_BANK_STORE.write(&mut f, &vec![b'{'; 52 * 1024 - 16]).unwrap();
        SETTINGS_STORE
            .write(&mut f, &vec![b'}'; SETTINGS_STORE.capacity()])
            .unwrap();
        SETTINGS_STORE.write(&mut f, b"{}").unwrap();
        let mut out = vec![0u8; DRUM_BANK_STORE.capacity()];
        assert_eq!(DRUM_BANK_STORE.read(&f, &mut out), Ok(Some(52 * 1024 - 16)));
        assert!(out.iter().all(|&b| b == b'{'));
        DRUM_BANK_STORE.write(&mut f, b"[]").unwrap();
        assert_eq!(SETTINGS_STORE.read(&f, &mut out), Ok(Some(2)));
        assert_eq!(&out[..2], b"{}");
        assert!(f.mem[STORAGE_END as usize..].iter().all(|&b| b == 0xFF));
    }

    // REQ: PAT-8
    #[test]
    fn last_multi_is_remembered_and_written_only_when_it_changes() {
        let mut f = flash();
        let mut lib = Library::new(&[]);
        assert_eq!(lib.last_multi(&f), None, "blank flash: nothing to restore");
        assert_eq!(lib.set_last_multi(&mut f, 5), Ok(true));
        assert_eq!(lib.last_multi(&f), Some(5));
        // The same slot again: no flash write (a power cut budget of 0 would fail any write).
        f.budget = Some(0);
        assert_eq!(lib.set_last_multi(&mut f, 5), Ok(false));
        f.budget = None;
        assert_eq!(lib.set_last_multi(&mut f, 11), Ok(true));
        assert_eq!(lib.last_multi(&f), Some(11));
        assert_eq!(lib.set_last_multi(&mut f, MULTI_SLOTS), Err(LibraryError::BadAddress));
        // The record doesn't disturb the multis or patches next to it.
        let mut m = Multi::new();
        m.parts[1].set(ids::PART_VOLUME, 0.5);
        lib.save_multi(&mut f, 15, &m).unwrap();
        lib.save_patch(&mut f, 3, 127, &named("Last", 0.6)).unwrap();
        assert_eq!(lib.last_multi(&f), Some(11));
        assert_eq!(lib.load_multi(&f, 15).unwrap().parts[1].get(ids::PART_VOLUME), 0.5);
    }

    // REQ: PAT-3, PAT-6, PAT-8
    #[test]
    fn deleting_a_multi_empties_only_it_and_survives_a_power_cut_at_every_step() {
        let mut f = flash();
        let mut lib = Library::new(&[]);
        let multi = |v: f32| {
            let mut m = Multi::new();
            m.parts[0].set(ids::PART_VOLUME, v);
            m
        };
        // 14 and 15 share a sector pair; saved twice so both copies hold valid data.
        for _ in 0..2 {
            lib.save_multi(&mut f, 14, &multi(0.25)).unwrap();
            lib.save_multi(&mut f, 15, &multi(0.75)).unwrap();
        }
        lib.save_multi(&mut f, 1, &multi(0.5)).unwrap();
        lib.set_last_multi(&mut f, 1).unwrap();
        // Refused without writing anything (a budget of 0 fails any write).
        f.budget = Some(0);
        assert_eq!(lib.delete_multi(&mut f, 13), Err(LibraryError::Empty), "an empty slot");
        assert_eq!(lib.delete_multi(&mut f, MULTI_SLOTS), Err(LibraryError::BadAddress));
        f.budget = None;
        assert_eq!(lib.load_multi(&f, 1).unwrap().parts[0].get(ids::PART_VOLUME), 0.5);
        // Cut the power after every step of the delete (the erase, then each programmed byte).
        let (from, to) = (MULTI_BASE as usize, STATE_END as usize);
        let before = f.mem[from..to].to_vec();
        let mut deleted = 0;
        for budget in 0..=SECTOR + 2 {
            f.mem[from..to].copy_from_slice(&before);
            f.budget = Some(budget);
            let result = lib.delete_multi(&mut f, 14);
            f.budget = None; // power back on
            match lib.load_multi(&f, 14) {
                Ok(m) => {
                    assert_eq!(
                        m.parts[0].get(ids::PART_VOLUME),
                        0.25,
                        "budget {budget}: the old multi, whole"
                    );
                    assert!(result.is_err(), "budget {budget}: reported deleted but still there");
                }
                Err(e) => {
                    assert_eq!(e, LibraryError::Empty, "budget {budget}: gone, not corrupt");
                    deleted += 1;
                }
            }
            if result.is_ok() {
                assert_eq!(lib.load_multi(&f, 14), Err(LibraryError::Empty), "budget {budget}");
            }
            assert_eq!(
                lib.load_multi(&f, 15).unwrap().parts[0].get(ids::PART_VOLUME),
                0.75,
                "budget {budget}: the neighbour survives"
            );
            assert_eq!(lib.last_multi(&f), Some(1), "budget {budget}");
        }
        assert!(deleted > 0, "with enough budget the delete goes through");
        // Deleted for good: empty, saved again, deleted again.
        assert_eq!(lib.delete_multi(&mut f, 14), Err(LibraryError::Empty));
        lib.save_multi(&mut f, 14, &multi(0.125)).unwrap();
        assert_eq!(lib.load_multi(&f, 14).unwrap().parts[0].get(ids::PART_VOLUME), 0.125);
        assert_eq!(lib.delete_multi(&mut f, 14), Ok(false), "not the power-up multi");
        assert_eq!(lib.load_multi(&f, 14), Err(LibraryError::Empty));
        assert_eq!(lib.load_multi(&f, 15).unwrap().parts[0].get(ids::PART_VOLUME), 0.75);
        assert_eq!(lib.last_multi(&f), Some(1));
    }

    // REQ: PAT-3, PAT-8
    #[test]
    fn deleting_the_power_up_multi_clears_the_record_and_survives_a_power_cut_at_every_step() {
        let mut f = flash();
        let mut lib = Library::new(&[]);
        let mut m = Multi::new();
        m.parts[0].set(ids::PART_VOLUME, 0.5);
        lib.save_multi(&mut f, 15, &m).unwrap();
        lib.save_multi(&mut f, 14, &m).unwrap();
        lib.set_last_multi(&mut f, 15).unwrap();
        // Cut the power after every step: never a power-up record naming an empty slot.
        let (from, to) = (MULTI_BASE as usize, STATE_END as usize);
        let before = f.mem[from..to].to_vec();
        let mut done = 0;
        for budget in 0..=3 * SECTOR {
            f.mem[from..to].copy_from_slice(&before);
            f.budget = Some(budget);
            let result = lib.delete_multi(&mut f, 15);
            f.budget = None;
            let (kept, last) = (lib.load_multi(&f, 15), lib.last_multi(&f));
            match &kept {
                Ok(k) => assert_eq!(
                    k.parts[0].get(ids::PART_VOLUME),
                    0.5,
                    "budget {budget}: the old multi, whole"
                ),
                Err(e) => {
                    assert_eq!(*e, LibraryError::Empty, "budget {budget}: gone, not corrupt");
                    assert_eq!(last, None, "budget {budget}: the record names a deleted multi");
                }
            }
            assert!(last == Some(15) || last.is_none(), "budget {budget}: {last:?}");
            if result.is_ok() {
                assert_eq!(result, Ok(true), "budget {budget}: it was the power-up multi");
                assert!(kept.is_err() && last.is_none(), "budget {budget}: reported deleted");
                done += 1;
            }
            assert!(
                lib.load_multi(&f, 14).is_ok(),
                "budget {budget}: the neighbour survives"
            );
        }
        assert!(done > 0, "with enough budget the delete goes through");
        // Then nothing is restored at power-up, and a later save makes a new power-up multi as before.
        assert_eq!(lib.last_multi(&f), None);
        assert_eq!(lib.delete_multi(&mut f, 15), Err(LibraryError::Empty));
        assert_eq!(lib.set_last_multi(&mut f, 14), Ok(true));
        assert_eq!(lib.last_multi(&f), Some(14));
    }

    // REQ: PAT-3, PAT-1
    #[test]
    fn the_biggest_possible_patch_and_multi_fit_their_slots() {
        // Every value changed from its default, for each engine: the largest a patch can serialise to.
        for engine in 0..4 {
            let mut p = Patch::new();
            for d in patch_param_defs() {
                p.set(d.id, if d.default == d.max { d.min } else { d.max });
            }
            p.set(crate::params::ids::ENGINE, engine as f32);
            p.set_name("ABCDEFGHIJKLMNO");
            let mut buf = [0u8; 1024];
            let n = p.to_bytes(&mut buf).unwrap();
            assert!(
                n <= PATCH_STORE.capacity(),
                "engine {engine}: patch {n} bytes > slot {}",
                PATCH_STORE.capacity()
            );
        }
        let mut m = Multi::new();
        for part in m.parts.iter_mut() {
            for d in PARAMS.iter().filter(|d| d.scope == Scope::Part) {
                part.set(d.id, if d.default == d.max { d.min } else { d.max });
            }
        }
        for d in PARAMS.iter().filter(|d| matches!(d.scope, Scope::Fx | Scope::Master)) {
            m.set(d.id, if d.default == d.max { d.min } else { d.max });
        }
        let mut buf = [0u8; 2048];
        let n = m.to_bytes(&mut buf).unwrap();
        assert!(
            n <= MULTI_STORE.capacity(),
            "multi {n} bytes > slot {}",
            MULTI_STORE.capacity()
        );
    }

    // REQ: PAT-3
    #[test]
    fn user_patches_and_multis_round_trip() {
        let mut f = flash();
        let mut lib = Library::new(&[]);
        assert_eq!(lib.load_patch(&f, 2, 77), Err(LibraryError::Empty));
        lib.save_patch(&mut f, 2, 77, &named("Mine", 0.3)).unwrap();
        lib.save_patch(&mut f, 0, 0, &named("First", 0.5)).unwrap();
        lib.save_patch(&mut f, 3, 127, &named("Last", 0.6)).unwrap();
        assert_eq!(lib.load_patch(&f, 2, 77).unwrap().name(), "Mine");
        assert_eq!(lib.load_patch(&f, 0, 0).unwrap().get(ids::AMP_LEVEL), 0.5);
        assert_eq!(lib.load_patch(&f, 3, 127).unwrap().name(), "Last");
        let mut m = Multi::new();
        m.parts[2].set(ids::PART_VOLUME, 0.25);
        lib.save_multi(&mut f, 15, &m).unwrap();
        assert_eq!(lib.load_multi(&f, 15).unwrap().parts[2].get(ids::PART_VOLUME), 0.25);
        assert_eq!(lib.load_multi(&f, 3).err(), Some(LibraryError::Empty));
    }

    // REQ: PAT-3
    #[test]
    fn serialised_patches_and_multis_save_like_the_values() {
        let mut f = flash();
        let mut lib = Library::new(&[]);
        let mut buf = [0u8; 2048];
        let n = named("Bytes", 0.4).to_bytes(&mut buf).unwrap();
        lib.save_patch_bytes(&mut f, 1, 9, &buf[..n]).unwrap();
        assert_eq!(lib.load_patch(&f, 1, 9).unwrap(), named("Bytes", 0.4));
        assert_eq!(
            lib.save_patch_bytes(&mut f, FACTORY_BANK, 0, &buf[..n]),
            Err(LibraryError::BadAddress)
        );
        let mut m = Multi::new();
        m.parts[4].set(ids::PART_VOLUME, 0.75);
        let n = m.to_bytes(&mut buf).unwrap();
        lib.save_multi_bytes(&mut f, 7, &buf[..n]).unwrap();
        assert_eq!(lib.load_multi(&f, 7).unwrap(), m);
        assert_eq!(
            lib.save_multi_bytes(&mut f, MULTI_SLOTS, &buf[..n]),
            Err(LibraryError::BadAddress)
        );
        assert_eq!(
            lib.save_multi_bytes(&mut f, 0, &[0u8; 2100]),
            Err(LibraryError::Store(StoreError::TooLong))
        );
    }

    // REQ: PAT-3, PAT-5
    #[test]
    fn factory_bank_is_read_only() {
        let image: &'static [u8] =
            Box::leak(factory_image(&[named("Fac A", 0.1), named("Fac B", 0.2)]).into_boxed_slice());
        let mut f = flash();
        let mut lib = Library::new(image);
        assert_eq!(lib.factory_len(), 2);
        assert_eq!(lib.load_patch(&f, FACTORY_BANK, 1).unwrap().name(), "Fac B");
        assert_eq!(lib.load_patch(&f, FACTORY_BANK, 2), Err(LibraryError::Empty));
        assert_eq!(
            lib.save_patch(&mut f, FACTORY_BANK, 0, &Patch::new()),
            Err(LibraryError::BadAddress)
        );
        assert_eq!(lib.load_patch(&f, 9, 0), Err(LibraryError::BadAddress));
        assert_eq!(factory_count(b"nope"), 0);
        assert!(
            factory_patch(&image[..10], 1).is_none(),
            "a truncated image never panics"
        );
    }

    // REQ: PAT-3
    #[test]
    fn factory_patch_into_decodes_the_checked_in_image_as_factory_patch_does() {
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        let count = factory_count(FACTORY);
        assert!(count > 0);
        let mut p = Patch::new();
        for i in 0..count {
            assert!(factory_patch_into(FACTORY, i, &mut p), "patch {i}");
            assert_eq!(Some(p.clone()), factory_patch(FACTORY, i), "patch {i}");
        }
        assert!(!factory_patch_into(FACTORY, count, &mut p));
        assert!(!factory_patch_into(&FACTORY[..FACTORY.len() / 2], count - 1, &mut p));
    }
}

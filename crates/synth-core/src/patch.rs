// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Patch: one sound (engine + patch-scope parameters).

use crate::engine::EngineKind;
use crate::params;
use crate::params::ParamId;

/// Wire format version. Increment when the binary layout changes.
pub const PATCH_VERSION: u8 = 1;

/// Maximum output buffer for to_bytes (SPEC §9.3: 1 KB).
pub const PATCH_MAX_BYTES: usize = 1024;

/// Whether a patch of engine `kind` stores parameter `id` (SPEC §9.2, owner's choice): the common
/// parameters (0–299: voice, envelopes, LFOs, matrix) and its own engine's. Others are left out when saving, so
/// a patch fits its 1 KB slot whatever the number of engines (switching a saved patch's engine shows the other
/// engine's defaults). Id ranges as in SPEC §9.1; 314–399 is the filter, shared by subtractive and wavetable.
pub fn stored_for(id: ParamId, kind: EngineKind) -> bool {
    match id.0 {
        0..=299 => true,
        300..=313 => kind == EngineKind::Sub,
        314..=399 => matches!(kind, EngineKind::Sub | EngineKind::Wavetable),
        400..=499 => kind == EngineKind::Fm,
        500..=599 => kind == EngineKind::Wavetable,
        600..=699 => kind == EngineKind::Drum,
        _ => true,
    }
}

/// Wire error types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WireError {
    /// Provided buffer is too small.
    BufferTooSmall,
    /// Input data is corrupt (postcard failure).
    Corrupt,
    /// Wire version not supported.
    UnsupportedVersion(u8),
}

/// Wire representation: only values that differ from the table default.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct PatchWire {
    name: [u8; 16],
    values: heapless::Vec<(u16, f32), WIRE_VALUES_MAX>,
}

/// A synthesiser patch: name + parameter values.
///
/// `values` is private so every value is always clamped and rounded.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub name: [u8; 16],
    values: [f32; params::NUM_PATCH_PARAMS],
}

impl Default for Patch {
    fn default() -> Self {
        Self::new()
    }
}

impl Patch {
    /// Create a default patch: name "Init", every value its table default.
    pub const fn new() -> Self {
        let mut patch = Self {
            name: [0u8; 16],
            values: [0.0; params::NUM_PATCH_PARAMS],
        };
        let mut i = 0usize;
        while i < params::NUM_PATCH_PARAMS {
            // Patch-scope params are contiguous at PARAMS[0..NUM_PATCH_PARAMS].
            patch.values[i] = params::PARAMS[i].default;
            i += 1;
        }
        patch
    }

    /// Get the value for a parameter id.
    pub fn get(&self, id: ParamId) -> f32 {
        match params::scope_index(id) {
            Some((params::Scope::Patch, idx)) => self.values[idx],
            _ => 0.0,
        }
    }

    /// Set a parameter value; clamps and rounds via `params::quantise`.
    ///
    /// Returns `true` if the id was a Patch-scope parameter.
    pub fn set(&mut self, id: ParamId, v: f32) -> bool {
        match params::scope_index(id) {
            Some((params::Scope::Patch, idx)) => {
                let Some(def) = params::def(id) else {
                    return false;
                };
                self.values[idx] = params::quantise(def, v);
                true
            }
            _ => false,
        }
    }

    /// Return the name as a &str up to the first null byte.
    pub fn name(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(16);
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }

    /// Set the patch name; keeps first 16 ASCII bytes, replaces others with `?` or ` ` only.
    pub fn set_name(&mut self, n: &str) {
        self.name = [0u8; 16];
        // At most 15 characters, so the name always ends with a 0. One `?` per non-ASCII character.
        for (dst, c) in self.name.iter_mut().take(15).zip(n.chars()) {
            *dst = if c.is_ascii_graphic() || c == ' ' {
                c as u8
            } else {
                b'?'
            };
        }
    }

    /// Serialise to wire format in `buf`. Returns the number of bytes written.
    pub fn to_bytes(&self, buf: &mut [u8]) -> Result<usize, WireError> {
        // Collect values that differ from default using PARAMS (only those this patch's engine uses).
        let kind = EngineKind::of(self);
        let mut vals = heapless::Vec::new();
        for p in params::PARAMS.iter() {
            if p.scope != params::Scope::Patch || !stored_for(p.id, kind) {
                continue;
            }
            let idx = params::scope_index(p.id).map(|(_, i)| i).unwrap_or(0);
            if idx >= params::NUM_PATCH_PARAMS {
                continue;
            }
            if self.values[idx] != p.default {
                vals.push((p.id.0, self.values[idx]))
                    .map_err(|_| WireError::BufferTooSmall)?;
            }
        }
        let wire = PatchWire {
            name: self.name,
            values: vals,
        };
        let (version, rest) = buf.split_first_mut().ok_or(WireError::BufferTooSmall)?;
        let wire_len = postcard::to_slice(&wire, rest)
            .map_err(|_| WireError::BufferTooSmall)?
            .len();
        *version = PATCH_VERSION;
        Ok(1 + wire_len)
    }

    /// Deserialise from wire format bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.is_empty() {
            return Err(WireError::Corrupt);
        }
        let version = bytes[0];
        if version == 0 || version > PATCH_VERSION {
            return Err(WireError::UnsupportedVersion(version));
        }
        let mut patch = Self::new();
        patch.read_wire(&bytes[1..])?;
        Ok(patch)
    }

    /// [`Patch::from_bytes`] into `self`, in place: the wire form (a list of up to 160 values, ~1.3 KB) is applied
    /// as it is read rather than built first, which kept ~3.4 KB on the board's core 0 stack (PLAN M8.12). On an
    /// error `self` may be partly overwritten.
    pub fn read_bytes(&mut self, bytes: &[u8]) -> Result<(), WireError> {
        let Some((&version, rest)) = bytes.split_first() else {
            return Err(WireError::Corrupt);
        };
        if version == 0 || version > PATCH_VERSION {
            return Err(WireError::UnsupportedVersion(version));
        }
        for (v, p) in self.values.iter_mut().zip(params::PARAMS.iter()) {
            *v = p.default;
        }
        self.name = [0u8; 16];
        self.read_wire(rest)
    }

    /// Applies a postcard-encoded [`PatchWire`] to `self` (from its defaults) as it is decoded. Not inlined: the
    /// decoder's frame stays out of its callers' (the board's tasks).
    #[inline(never)]
    fn read_wire(&mut self, wire: &[u8]) -> Result<(), WireError> {
        let mut de = postcard::Deserializer::from_bytes(wire);
        serde::de::DeserializeSeed::deserialize(WireSeed(self), &mut de).map_err(|_| WireError::Corrupt)
    }

    /// One wire value: as [`Patch::from_bytes`] always did, unknown, wrong-scope and non-finite ones are skipped.
    fn apply_wire_value(&mut self, id_raw: u16, value: f32) {
        let id = ParamId(id_raw);
        let Some(def) = params::def(id) else {
            return;
        };
        if def.scope != params::Scope::Patch || !value.is_finite() {
            return;
        }
        self.set(id, value);
    }
}

/// Decodes a [`PatchWire`] straight into a patch (the same bytes, the same errors: more than 160 values fail as
/// `heapless::Vec`'s would).
struct WireSeed<'a>(&'a mut Patch);

impl<'de> serde::de::DeserializeSeed<'de> for WireSeed<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_struct("PatchWire", &["name", "values"], self)
    }
}

impl<'de> serde::de::Visitor<'de> for WireSeed<'_> {
    type Value = ();

    fn expecting(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("a patch")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        use serde::de::Error;
        let name: [u8; 16] = seq
            .next_element()?
            .ok_or_else(|| A::Error::invalid_length(0, &"a patch"))?;
        seq.next_element_seed(ValuesSeed(&mut *self.0))?
            .ok_or_else(|| A::Error::invalid_length(1, &"a patch"))?;
        self.0.name = name;
        Ok(())
    }
}

/// [`PatchWire`]'s values, applied one by one.
struct ValuesSeed<'a>(&'a mut Patch);

/// As many values as [`PatchWire`] holds.
const WIRE_VALUES_MAX: usize = 160;

impl<'de> serde::de::DeserializeSeed<'de> for ValuesSeed<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> serde::de::Visitor<'de> for ValuesSeed<'_> {
    type Value = ();

    fn expecting(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("at most 160 values")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut n = 0usize;
        while let Some((id, value)) = seq.next_element::<(u16, f32)>()? {
            if n == WIRE_VALUES_MAX {
                return Err(serde::de::Error::invalid_length(n + 1, &self));
            }
            n += 1;
            self.0.apply_wire_value(id, value);
        }
        Ok(())
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    use super::*;

    /// Small xorshift32 PRNG for tests.
    struct Xorshift32 {
        state: u32,
    }

    impl Xorshift32 {
        fn new(seed: u32) -> Self {
            Self { state: seed }
        }
        fn next(&mut self) -> u32 {
            let x = self.state;
            let mut y = x ^ (x << 13);
            y ^= y >> 9;
            y ^= y << 7;
            self.state = y;
            y
        }
        /// Normalised float in [0, 1).
        fn normalised(&mut self) -> f32 {
            (self.next() >> 9) as f32 / (1 << 23) as f32
        }
    }

    #[test]
    fn new_patch_has_table_defaults() {
        // REQ: PAT-1
        let p = Patch::new();
        for (idx, def) in params::patch_param_defs().iter().enumerate() {
            assert!(
                (p.values[idx] - def.default).abs() < 1e-9,
                "Patch::new() values[{}] = {} but default = {}",
                idx,
                p.values[idx],
                def.default
            );
        }
    }

    #[test]
    fn set_clamps_and_rounds() {
        // REQ: PAT-1
        let id = params::ids::ENV1_ATTACK;
        let mut p = Patch::new();
        let def = params::def(id).expect("env1.attack exists");
        // Clamp below
        p.set(id, def.min - 10.0);
        assert_eq!(p.get(id), def.min);
        // Clamp above
        p.set(id, def.max + 10.0);
        assert_eq!(p.get(id), def.max);
        // Int rounding: amp.level (Linear, min=0, max=1)
        let amp = params::ids::AMP_LEVEL;
        let mut p2 = Patch::new();
        p2.set(amp, 0.35);
        // Linear: 0.0 + 0.35 * (1.0 - 0.0) = 0.35
        assert!((p2.get(amp) - 0.35).abs() < 1e-6);
    }

    #[test]
    fn wrong_scope_id_is_refused() {
        // REQ: PAT-1
        let mut p = Patch::new();
        let part_id = params::ids::PART_CHANNEL;
        assert!(!p.set(part_id, 0.5));
        assert_eq!(p.get(part_id), 0.0);
    }

    #[test]
    fn name_round_trip_and_truncation() {
        // REQ: PAT-1
        let mut p = Patch::new();
        p.set_name("Hello");
        assert_eq!(p.name(), "Hello");

        // Truncate to 16 bytes
        let long_name = "AAAAAAAAAAAAAAAAA"; // 17 chars
        p.set_name(long_name);
        assert_eq!(p.name(), "AAAAAAAAAAAAAAA"); // first 15 + null

        // Non-ASCII replacement
        let mut p2 = Patch::new();
        p2.set_name("café");
        assert_eq!(p2.name(), "caf?"); // one `?` per non-ASCII character
    }

    #[test]
    fn patch_round_trip() {
        // REQ: PAT-1, PAT-4
        // Every value random, for each engine: its own and the common values come back, the other engines'
        // come back as defaults (`stored_for`).
        let mut rng = Xorshift32::new(42);
        for n in 0..100 {
            let mut p = Patch::new();
            for def in params::patch_param_defs().iter() {
                let x = rng.normalised();
                let native = params::from_normalised(def, x);
                p.set(def.id, native);
            }
            p.set(params::ids::ENGINE, (n % 4) as f32);
            let kind = EngineKind::of(&p);
            let mut buf = [0u8; PATCH_MAX_BYTES];
            let len = p.to_bytes(&mut buf).expect("to_bytes must fit");
            let backed = Patch::from_bytes(&buf[..len]).expect("from_bytes must succeed");
            for (idx, def) in params::patch_param_defs().iter().enumerate() {
                let before = if stored_for(def.id, kind) {
                    p.values[idx]
                } else {
                    def.default
                };
                let after = backed.values[idx];
                assert!(
                    (before - after).abs() < 1e-6,
                    "round-trip mismatch for {} at idx {}: {} vs {}",
                    def.key,
                    idx,
                    before,
                    after
                );
            }
        }
    }

    #[test]
    fn default_patch_is_tiny() {
        // REQ: PAT-4
        let p = Patch::new();
        let mut buf = [0u8; PATCH_MAX_BYTES];
        let len = p.to_bytes(&mut buf).expect("to_bytes must fit");
        assert!(len <= 20, "default patch serialises to {} bytes (expected ≤ 20)", len);
    }

    #[test]
    fn every_value_changed_fits_1kb() {
        // REQ: PAT-1
        // For each engine: every value changed.
        for engine in 0..4 {
            let mut p = Patch::new();
            for def in params::patch_param_defs().iter() {
                let native = params::from_normalised(def, 0.75);
                p.set(def.id, native);
            }
            p.set(params::ids::ENGINE, engine as f32);
            let mut buf = [0u8; PATCH_MAX_BYTES];
            let len = p.to_bytes(&mut buf).expect("to_bytes must fit within 1 KB");
            assert!(len <= PATCH_MAX_BYTES, "full patch is {} bytes (must be ≤ 1024)", len);
        }
    }

    #[test]
    fn missing_ids_take_defaults() {
        // REQ: PAT-4
        let mut wire = PatchWire {
            name: [0u8; 16],
            values: heapless::Vec::new(),
        };
        let def = params::def(params::ids::ENV1_ATTACK).unwrap();
        wire.values.push((def.id.0, 5.0_f32)).expect("push fits");
        let bytes: Vec<u8> = {
            let mut buf = [0u8; 2048];
            let used = postcard::to_slice(&wire, &mut buf[..]).expect("postcard");
            used.to_vec()
        };
        let mut full = vec![PATCH_VERSION];
        full.extend_from_slice(&bytes);
        let p = Patch::from_bytes(&full).expect("from_bytes");
        assert!((p.get(params::ids::ENV1_ATTACK) - 5.0).abs() < 1e-6);
        // env1.decay should be default (0.3)
        let decay_def = params::def(params::ids::ENV1_DECAY).unwrap();
        assert!(
            (p.get(params::ids::ENV1_DECAY) - decay_def.default).abs() < 1e-6,
            "env1.decay should be default {} but got {}",
            decay_def.default,
            p.get(params::ids::ENV1_DECAY)
        );
    }

    #[test]
    fn unknown_and_wrong_scope_ids_are_ignored() {
        // REQ: PAT-4
        let mut wire = PatchWire {
            name: [0u8; 16],
            values: heapless::Vec::new(),
        };
        let attack_def = params::def(params::ids::ENV1_ATTACK).unwrap();
        wire.values.push((attack_def.id.0, 2.0_f32)).expect("push");
        // Add unknown id (999)
        wire.values.push((999, 1.0_f32)).expect("push");
        // Add Part-scope id (1003 = part.volume)
        wire.values.push((params::ids::PART_VOLUME.0, 0.5_f32)).expect("push");
        let bytes: Vec<u8> = {
            let mut buf = [0u8; 2048];
            let used = postcard::to_slice(&wire, &mut buf[..]).expect("postcard");
            used.to_vec()
        };
        let mut full = vec![PATCH_VERSION];
        full.extend_from_slice(&bytes);
        let p = Patch::from_bytes(&full).expect("from_bytes");
        assert!((p.get(params::ids::ENV1_ATTACK) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn unsupported_versions_are_refused() {
        // REQ: PAT-4
        assert_eq!(Patch::from_bytes(&[0]), Err(WireError::UnsupportedVersion(0)));
        assert_eq!(Patch::from_bytes(&[2]), Err(WireError::UnsupportedVersion(2)));
    }

    #[test]
    fn non_finite_values_are_skipped() {
        // REQ: PAT-4
        let mut wire = PatchWire {
            name: [0u8; 16],
            values: heapless::Vec::new(),
        };
        let def = params::def(params::ids::ENV1_ATTACK).unwrap();
        wire.values.push((def.id.0, f32::NAN)).unwrap();
        wire.values.push((def.id.0, f32::INFINITY)).unwrap();
        wire.values.push((def.id.0, f32::NEG_INFINITY)).unwrap();
        let bytes: Vec<u8> = {
            let mut buf = [0u8; 2048];
            let used = postcard::to_slice(&wire, &mut buf[..]).expect("postcard");
            used.to_vec()
        };
        let mut full = vec![PATCH_VERSION];
        full.extend_from_slice(&bytes);
        let p = Patch::from_bytes(&full).expect("from_bytes");
        let default_val = params::def(params::ids::ENV1_ATTACK).unwrap().default;
        assert!(
            (p.get(params::ids::ENV1_ATTACK) - default_val).abs() < 1e-6,
            "env1.attack should be default {} but got {}",
            default_val,
            p.get(params::ids::ENV1_ATTACK)
        );
    }

    #[test]
    fn random_bytes_never_panic() {
        // REQ: PAT-4
        let mut rng = Xorshift32::new(12345);
        for _ in 0..10000 {
            let len = rng.next() as usize % 65; // 0..=64
            let mut data = vec![0u8; len];
            for b in &mut data {
                *b = rng.next() as u8;
            }
            let _ = Patch::from_bytes(&data); // must not panic
        }
    }

    #[test]
    fn buffer_too_small_is_an_error() {
        // REQ: PAT-1
        let p = Patch::new();
        let mut buf = [0u8; 1]; // way too small
        assert_eq!(p.to_bytes(&mut buf), Err(WireError::BufferTooSmall));
    }

    // REQ: PAT-1
    #[test]
    fn rename_to_a_shorter_name_clears_the_rest() {
        let mut p = Patch::new();
        p.set_name("Warm Pad Long");
        p.set_name("Bass");
        assert_eq!(p.name(), "Bass");
        assert_eq!(&p.name[4..], &[0u8; 12]);
    }

    // REQ: PAT-1
    #[test]
    fn to_bytes_with_an_empty_buffer_is_an_error() {
        assert_eq!(Patch::new().to_bytes(&mut []), Err(WireError::BufferTooSmall));
    }

    /// A wire body by hand (version 1): `name`, then `values` as postcard writes them (varint count, varint id, f32).
    fn wire(values: &[(u16, f32)]) -> std::vec::Vec<u8> {
        let mut b = std::vec![1u8];
        b.extend_from_slice(b"Hand made\0\0\0\0\0\0\0");
        let varint = |b: &mut std::vec::Vec<u8>, mut n: u32| loop {
            let byte = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                b.push(byte);
                break;
            }
            b.push(byte | 0x80);
        };
        varint(&mut b, values.len() as u32);
        for &(id, v) in values {
            varint(&mut b, u32::from(id));
            b.extend_from_slice(&v.to_le_bytes());
        }
        b
    }

    // REQ: PAT-1
    #[test]
    fn read_bytes_in_place_gives_what_from_bytes_gives() {
        let mut p = Patch::new();
        p.set_name("In place");
        p.set(params::ids::FILTER_CUTOFF, 1234.0);
        p.set(params::ids::ENV1_ATTACK, 0.25);
        let mut buf = [0u8; PATCH_MAX_BYTES];
        let n = p.to_bytes(&mut buf).unwrap();
        // Into a patch that holds other values: they are all replaced (defaults first, as from_bytes starts).
        let mut q = Patch::new();
        q.set_name("Something else");
        q.set(params::ids::ENV1_RELEASE, 3.0);
        q.read_bytes(&buf[..n]).unwrap();
        assert_eq!(q, Patch::from_bytes(&buf[..n]).unwrap());
        assert_eq!(q, p);
        // Unknown ids and non-finite values skipped, alike.
        let odd = wire(&[
            (params::ids::FILTER_CUTOFF.0, f32::NAN),
            (65_000, 1.0),
            (params::ids::ENV1_ATTACK.0, 0.5),
        ]);
        let mut r = Patch::new();
        r.read_bytes(&odd).unwrap();
        assert_eq!(r, Patch::from_bytes(&odd).unwrap());
        assert_eq!(
            r.get(params::ids::FILTER_CUTOFF),
            Patch::new().get(params::ids::FILTER_CUTOFF)
        );
        assert_eq!(r.name(), "Hand made");
    }

    // REQ: PAT-1
    #[test]
    fn read_bytes_fails_where_from_bytes_fails() {
        let mut p = Patch::new();
        // At most 160 values (the wire form's list), as before.
        let full = wire(&[(params::ids::ENV1_ATTACK.0, 0.5); 160]);
        assert!(Patch::from_bytes(&full).is_ok());
        assert_eq!(p.read_bytes(&full), Ok(()));
        let over = wire(&[(params::ids::ENV1_ATTACK.0, 0.5); 161]);
        assert_eq!(Patch::from_bytes(&over), Err(WireError::Corrupt));
        assert_eq!(p.read_bytes(&over), Err(WireError::Corrupt));
        // Cut short, empty, unknown version.
        let cut = &full[..full.len() - 2];
        assert_eq!(Patch::from_bytes(cut), Err(WireError::Corrupt));
        assert_eq!(p.read_bytes(cut), Err(WireError::Corrupt));
        assert_eq!(p.read_bytes(&[]), Err(WireError::Corrupt));
        assert_eq!(p.read_bytes(&[9, 0]), Err(WireError::UnsupportedVersion(9)));
        assert_eq!(Patch::from_bytes(&[9, 0]), Err(WireError::UnsupportedVersion(9)));
    }
}

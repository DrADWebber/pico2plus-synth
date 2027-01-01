// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Multi: one performance (8 Parts + Fx + Master parameters).

use crate::NUM_PARTS;
use crate::params;
use crate::params::ParamId;

/// Wire format version.
pub const MULTI_VERSION: u8 = 1;

/// Maximum output buffer for to_bytes (SPEC §9.3: 2 KB).
pub const MULTI_MAX_BYTES: usize = 2048;

/// Wire error types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WireError {
    BufferTooSmall,
    Corrupt,
    UnsupportedVersion(u8),
}

/// Part: one voice configuration inside a Multi.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    name: [u8; 16],
    patch_name: [u8; 16],
    values: [f32; params::NUM_PART_PARAMS],
}

impl Default for Part {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Part {
    /// Create a default part for slot `index` (0–7).
    ///
    /// All defaults from the table, except `part.channel` = `index + 1`.
    pub const fn new(index: usize) -> Self {
        let mut part = Self {
            name: [0u8; 16],
            patch_name: [0u8; 16],
            values: [0.0; params::NUM_PART_PARAMS],
        };
        // Part-scope params start at index NUM_PATCH_PARAMS in PARAMS.
        let base = params::NUM_PATCH_PARAMS;
        let mut pidx = 0usize;
        while pidx < params::NUM_PART_PARAMS {
            part.values[pidx] = params::PARAMS[base + pidx].default;
            pidx += 1;
        }
        // Override channel (PART_CHANNEL is the first Part-scope param, index 0).
        part.values[0] = (index + 1) as f32;
        part
    }

    /// Get the value for a parameter id.
    pub fn get(&self, id: ParamId) -> f32 {
        match params::scope_index(id) {
            Some((params::Scope::Part, idx)) => self.values[idx],
            _ => 0.0,
        }
    }

    /// Set a parameter value; clamps and rounds via `params::quantise`.
    ///
    /// Returns `true` if the id was a Part-scope parameter.
    pub fn set(&mut self, id: ParamId, v: f32) -> bool {
        match params::scope_index(id) {
            Some((params::Scope::Part, idx)) => {
                let Some(def) = params::def(id) else {
                    return false;
                };
                self.values[idx] = params::quantise(def, v);
                true
            }
            _ => false,
        }
    }

    /// Return the part name as a &str up to the first null byte.
    pub fn name(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(16);
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }

    /// Return the patch name as a &str up to the first null byte.
    pub fn patch_name(&self) -> &str {
        let len = self.patch_name.iter().position(|&b| b == 0).unwrap_or(16);
        core::str::from_utf8(&self.patch_name[..len]).unwrap_or("")
    }

    /// Channel (0–15). `None` when part.channel = 0 (omitted).
    pub fn channel(&self) -> Option<u8> {
        // part.channel is 1–16, or 0 for "off"; MIDI channels are 0–15.
        let ch = self.get(params::ids::PART_CHANNEL) as u8;
        ch.checked_sub(1)
    }

    /// Key range (low, high).
    pub fn key_range(&self) -> (u8, u8) {
        (
            self.get(params::ids::PART_KEY_LOW) as u8,
            self.get(params::ids::PART_KEY_HIGH) as u8,
        )
    }

    /// Velocity range (low, high).
    pub fn vel_range(&self) -> (u8, u8) {
        (
            self.get(params::ids::PART_VEL_LOW) as u8,
            self.get(params::ids::PART_VEL_HIGH) as u8,
        )
    }

    /// Maximum voices for this part.
    pub fn max_voices(&self) -> u8 {
        self.get(params::ids::PART_MAX_VOICES) as u8
    }

    /// Reserved field (always 0).
    pub fn reserved(&self) -> u8 {
        self.get(params::ids::PART_RESERVED) as u8
    }
}

/// Wire representation for a single part entry.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct PartWireEntry {
    part_num: u8,
    name: [u8; 16],
    patch_name: [u8; 16],
    values: heapless::Vec<(u16, f32), 64>,
}

/// Wire representation for Multi.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct MultiWire {
    name: [u8; 16],
    parts: heapless::Vec<PartWireEntry, 8>,
    master_values: heapless::Vec<(u16, f32), 32>,
    fx_values: heapless::Vec<(u16, f32), 32>,
}

/// A synthesiser multi: name + 8 Parts + Fx + Master parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct Multi {
    pub name: [u8; 16],
    pub parts: [Part; NUM_PARTS],
    master_values: [f32; params::NUM_MASTER_PARAMS],
    fx_values: [f32; params::NUM_FX_PARAMS],
}

impl Default for Multi {
    fn default() -> Self {
        Self::new()
    }
}

impl Multi {
    /// Create a default multi: name "Init", Part::new(i) for each part.
    pub const fn new() -> Self {
        let mut multi = Self {
            name: [0u8; 16],
            parts: [Part::new(0); NUM_PARTS],
            master_values: [0.0; params::NUM_MASTER_PARAMS],
            fx_values: [0.0; params::NUM_FX_PARAMS],
        };
        let mut i = 0;
        while i < NUM_PARTS {
            multi.parts[i] = Part::new(i);
            i += 1;
        }
        // Fx params are contiguous at PARAMS[NUM_PATCH_PARAMS + NUM_PART_PARAMS .. + NUM_FX_PARAMS]
        let fx_base = params::NUM_PATCH_PARAMS + params::NUM_PART_PARAMS;
        let fx_count = params::NUM_FX_PARAMS;
        let mut fidx = 0usize;
        while fidx < fx_count {
            multi.fx_values[fidx] = params::PARAMS[fx_base + fidx].default;
            fidx += 1;
        }
        // Master params are contiguous at the end of PARAMS
        let master_base = params::PARAMS.len() - params::NUM_MASTER_PARAMS;
        let mut midx = 0usize;
        while midx < params::NUM_MASTER_PARAMS {
            multi.master_values[midx] = params::PARAMS[master_base + midx].default;
            midx += 1;
        }
        multi
    }

    /// Get the value for a parameter id.
    pub fn get(&self, id: ParamId) -> f32 {
        match params::scope_index(id) {
            Some((params::Scope::Master, idx)) => self.master_values[idx],
            Some((params::Scope::Fx, idx)) => self.fx_values[idx],
            _ => 0.0,
        }
    }

    /// Set the value for a parameter id.
    ///
    /// Returns `true` if the id was a Master or Fx scope parameter.
    pub fn set(&mut self, id: ParamId, v: f32) -> bool {
        match params::scope_index(id) {
            Some((params::Scope::Master, idx)) => {
                let Some(def) = params::def(id) else {
                    return false;
                };
                self.master_values[idx] = params::quantise(def, v);
                true
            }
            Some((params::Scope::Fx, idx)) => {
                let Some(def) = params::def(id) else {
                    return false;
                };
                self.fx_values[idx] = params::quantise(def, v);
                true
            }
            _ => false,
        }
    }

    /// Serialise to wire format in `buf`. Returns the number of bytes written.
    pub fn to_bytes(&self, buf: &mut [u8]) -> Result<usize, WireError> {
        let mut parts = heapless::Vec::new();
        for (i, part) in self.parts.iter().enumerate() {
            // Collect values that differ from this part's default
            // Compare with this part's own defaults: they differ between parts (part i is on channel i + 1),
            // and `from_bytes` starts from `Part::new(i)`.
            let defaults = Part::new(i);
            let mut vals = heapless::Vec::new();
            for (p, (&v, &d)) in params::part_param_defs()
                .iter()
                .zip(part.values.iter().zip(defaults.values.iter()))
            {
                if v != d {
                    vals.push((p.id.0, v)).map_err(|_| WireError::BufferTooSmall)?;
                }
            }
            parts
                .push(PartWireEntry {
                    part_num: i as u8,
                    name: part.name,
                    patch_name: part.patch_name,
                    values: vals,
                })
                .map_err(|_| WireError::BufferTooSmall)?;
        }

        let mut master_vals = heapless::Vec::new();
        let mut midx = 0usize;
        for p in params::PARAMS.iter() {
            if p.scope != params::Scope::Master {
                continue;
            }
            if self.master_values[midx] != p.default {
                master_vals
                    .push((p.id.0, self.master_values[midx]))
                    .map_err(|_| WireError::BufferTooSmall)?;
            }
            midx += 1;
        }

        let mut fx_vals = heapless::Vec::new();
        let mut fidx = 0usize;
        for p in params::PARAMS.iter() {
            if p.scope != params::Scope::Fx {
                continue;
            }
            if self.fx_values[fidx] != p.default {
                fx_vals
                    .push((p.id.0, self.fx_values[fidx]))
                    .map_err(|_| WireError::BufferTooSmall)?;
            }
            fidx += 1;
        }

        let wire = MultiWire {
            name: self.name,
            parts,
            master_values: master_vals,
            fx_values: fx_vals,
        };

        let (version, rest) = buf.split_first_mut().ok_or(WireError::BufferTooSmall)?;
        let wire_len = postcard::to_slice(&wire, rest)
            .map_err(|_| WireError::BufferTooSmall)?
            .len();
        *version = MULTI_VERSION;
        Ok(1 + wire_len)
    }

    /// Deserialise from wire format bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.is_empty() {
            return Err(WireError::Corrupt);
        }
        let version = bytes[0];
        if version == 0 || version > MULTI_VERSION {
            return Err(WireError::UnsupportedVersion(version));
        }
        let wire: MultiWire = postcard::from_bytes(&bytes[1..]).map_err(|_| WireError::Corrupt)?;

        // Start from defaults
        let mut multi = Self::new();

        // Apply part data
        for entry in wire.parts.iter() {
            let part_num = entry.part_num as usize;
            if part_num >= NUM_PARTS {
                continue;
            }

            // Copy names
            multi.parts[part_num].name = entry.name;
            multi.parts[part_num].patch_name = entry.patch_name;

            // Apply values
            for (id_raw, value) in entry.values.iter() {
                let id = ParamId(*id_raw);
                let def = match params::def(id) {
                    Some(d) => d,
                    None => continue,
                };
                if def.scope != params::Scope::Part {
                    continue;
                }
                if !value.is_finite() {
                    continue;
                }
                multi.parts[part_num].set(id, *value);
            }
        }

        // Apply master values
        for (id_raw, value) in wire.master_values.iter() {
            let id = ParamId(*id_raw);
            let def = match params::def(id) {
                Some(d) => d,
                None => continue,
            };
            if def.scope != params::Scope::Master {
                continue;
            }
            if !value.is_finite() {
                continue;
            }
            multi.set(id, *value);
        }

        // Apply Fx values
        for (id_raw, value) in wire.fx_values.iter() {
            let id = ParamId(*id_raw);
            let def = match params::def(id) {
                Some(d) => d,
                None => continue,
            };
            if def.scope != params::Scope::Fx {
                continue;
            }
            if !value.is_finite() {
                continue;
            }
            multi.set(id, *value);
        }

        // Copy name
        multi.name = wire.name;
        Ok(multi)
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn new_multi_defaults() {
        // REQ: PAT-2, VOI-3
        let m = Multi::new();
        for (i, part) in m.parts.iter().enumerate() {
            assert_eq!(part.channel(), Some(i as u8)); // part i listens on MIDI channel i (0-based)
            assert!((part.get(params::ids::PART_VOLUME) - 0.8).abs() < 1e-9);
            assert_eq!(part.key_range(), (0, 127));
            assert_eq!(part.vel_range(), (1, 127));
        }
    }

    #[test]
    fn part_has_every_voi3_setting() {
        // REQ: VOI-3
        let part_ids: Vec<ParamId> = vec![
            params::ids::PART_CHANNEL,
            params::ids::PART_VOLUME,
            params::ids::PART_PAN,
            params::ids::PART_TRANSPOSE,
            params::ids::PART_TUNE,
            params::ids::PART_KEY_LOW,
            params::ids::PART_KEY_HIGH,
            params::ids::PART_VEL_LOW,
            params::ids::PART_VEL_HIGH,
            params::ids::PART_SEND_CHORUS,
            params::ids::PART_SEND_DELAY,
            params::ids::PART_SEND_REVERB,
        ];
        for id in part_ids {
            let idx = params::scope_index(id);
            assert!(
                matches!(idx, Some((params::Scope::Part, _))),
                "{} should be Part scope (got {:?})",
                params::def(id).map(|d| d.key).unwrap_or("unknown"),
                idx
            );
        }
    }

    #[test]
    fn multi_round_trip() {
        // REQ: PAT-2, PAT-4
        let mut rng = Xorshift32::new(42);

        for _run in 0..10 {
            let mut m = Multi::new();

            // Randomise some part values
            for part in m.parts.iter_mut() {
                // Randomise volume for some parts
                if rng.next().is_multiple_of(2) {
                    let x = rng.normalised();
                    let native = params::from_normalised(
                        params::PARAMS
                            .iter()
                            .find(|p| p.id == params::ids::PART_VOLUME)
                            .unwrap(),
                        x,
                    );
                    part.set(params::ids::PART_VOLUME, native);
                }
            }

            // Randomise master values
            for p in params::PARAMS.iter() {
                if p.scope == params::Scope::Master && rng.next().is_multiple_of(3) {
                    let x = rng.normalised();
                    let native = params::from_normalised(p, x);
                    m.set(p.id, native);
                }
            }

            // Randomise Fx values
            for p in params::PARAMS.iter() {
                if p.scope == params::Scope::Fx && rng.next().is_multiple_of(3) {
                    let x = rng.normalised();
                    let native = params::from_normalised(p, x);
                    m.set(p.id, native);
                }
            }

            // Set a name
            let mut name_bytes = b"TestMulti".to_vec();
            name_bytes.resize(16, 0);
            m.name = name_bytes.try_into().unwrap();

            let mut buf = [0u8; MULTI_MAX_BYTES];
            let len = m.to_bytes(&mut buf).expect("to_bytes must fit");
            let backed = Multi::from_bytes(&buf[..len]).expect("from_bytes must succeed");

            assert_eq!(backed.name, m.name);
            assert_eq!(backed.parts.len(), m.parts.len());

            for i in 0..NUM_PARTS {
                assert!(
                    (backed.parts[i].get(params::ids::PART_VOLUME) - m.parts[i].get(params::ids::PART_VOLUME)).abs()
                        < 1e-6,
                    "Part {} volume mismatch: {} vs {}",
                    i,
                    backed.parts[i].get(params::ids::PART_VOLUME),
                    m.parts[i].get(params::ids::PART_VOLUME)
                );
            }
        }
    }

    #[test]
    fn every_multi_value_changed_fits_2kb() {
        // REQ: PAT-2, PAT-4
        let mut m = Multi::new();

        // Set every part param to 0.75
        for p in params::PARAMS.iter() {
            if p.scope == params::Scope::Part {
                let native = params::from_normalised(p, 0.75);
                for part in &mut m.parts {
                    part.set(p.id, native);
                }
            }
        }

        // Set every master param to 0.75
        for p in params::PARAMS.iter() {
            if p.scope == params::Scope::Master {
                let native = params::from_normalised(p, 0.75);
                m.set(p.id, native);
            }
        }

        // Set every Fx param to 0.75
        for p in params::PARAMS.iter() {
            if p.scope == params::Scope::Fx {
                let native = params::from_normalised(p, 0.75);
                m.set(p.id, native);
            }
        }

        let mut buf = [0u8; MULTI_MAX_BYTES];
        let len = m.to_bytes(&mut buf).expect("to_bytes must fit");
        assert!(len <= MULTI_MAX_BYTES, "full multi is {} bytes (must be ≤ 2048)", len);
    }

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

    // REQ: PAT-2, VOI-3
    #[test]
    fn part_channels_survive_save_and_load() {
        // Part 3's own default is channel 4; channel 1 (the table default) must still be saved.
        let mut m = Multi::new();
        m.parts[3].set(params::ids::PART_CHANNEL, 1.0);
        m.parts[0].set(params::ids::PART_CHANNEL, 5.0);
        m.parts[5].set(params::ids::PART_CHANNEL, 0.0); // off
        let mut buf = [0u8; MULTI_MAX_BYTES];
        let n = m.to_bytes(&mut buf).unwrap();
        let back = Multi::from_bytes(&buf[..n]).unwrap();
        for (i, (a, b)) in m.parts.iter().zip(back.parts.iter()).enumerate() {
            assert_eq!(a.channel(), b.channel(), "part {i}");
        }
        assert_eq!(back.parts[3].channel(), Some(0));
        assert_eq!(back.parts[5].channel(), None);
    }

    // REQ: VOI-3
    #[test]
    fn channel_is_zero_based() {
        let mut part = Part::new(0);
        assert_eq!(part.channel(), Some(0)); // part.channel = 1 → MIDI channel 0
        part.set(params::ids::PART_CHANNEL, 16.0);
        assert_eq!(part.channel(), Some(15));
        part.set(params::ids::PART_CHANNEL, 0.0);
        assert_eq!(part.channel(), None);
    }

    // REQ: PAT-2
    #[test]
    fn multi_to_bytes_with_an_empty_buffer_is_an_error() {
        assert_eq!(Multi::new().to_bytes(&mut []), Err(WireError::BufferTooSmall));
    }
}

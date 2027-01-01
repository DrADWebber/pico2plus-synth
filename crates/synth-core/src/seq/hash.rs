// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Integer hashing for the sequencer and the generators (SPEC §13.6.1, §13.10, DECISIONS D-17): the same on every
//! CPU, no floats.

use super::SeqEvent;
use crate::event::{EventKind, Target};

/// The murmur3 finaliser: a good 32-bit mix.
pub const fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// FNV-1a (32-bit) of a string: a stable tag for a role or stream name.
pub const fn tag(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut h: u32 = 0x811C_9DC5;
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

/// The seed of stream (`tag`, `i`) of a song seed: each stream independent of the others.
pub const fn derive(seed: u32, tag: u32, i: u32) -> u32 {
    mix32(mix32(seed ^ tag).wrapping_add(i.wrapping_mul(0x9E37_79B9)))
}

/// FNV-1a over bytes fed in order (the event hash of SPEC §13.10).
#[derive(Clone, Copy, Debug)]
pub struct EventHash(u32);

impl Default for EventHash {
    fn default() -> Self {
        Self::new()
    }
}

impl EventHash {
    pub const fn new() -> Self {
        EventHash(0x811C_9DC5)
    }

    /// Carries on from a `value()` (the board: core 0 hashes the kit, core 1 the sequencer's events).
    pub const fn from_value(v: u32) -> Self {
        EventHash(v)
    }

    pub fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 ^= u32::from(x);
            self.0 = self.0.wrapping_mul(0x0100_0193);
        }
    }

    pub fn value(&self) -> u32 {
        self.0
    }

    /// One event at absolute `sample` (SPEC §13.10): the sample (u64 LE), a tag byte per kind, then the fields in
    /// declaration order (LE; `f32` by its bits).
    pub fn event(&mut self, sample: u64, kind: &EventKind) {
        self.bytes(&sample.to_le_bytes());
        let to = |t: Target| match t {
            Target::Channel(c) => [0, c],
            Target::Part(p) => [1, p],
        };
        match *kind {
            EventKind::NoteOn { to: t, note, velocity } => {
                self.bytes(&[1]);
                self.bytes(&to(t));
                self.bytes(&[note, velocity]);
            }
            EventKind::NoteOff { to: t, note, velocity } => {
                self.bytes(&[2]);
                self.bytes(&to(t));
                self.bytes(&[note, velocity]);
            }
            EventKind::Control { to: t, cc, value } => {
                self.bytes(&[3]);
                self.bytes(&to(t));
                self.bytes(&[cc, value]);
            }
            EventKind::PitchBend { to: t, value } => {
                self.bytes(&[4]);
                self.bytes(&to(t));
                self.bytes(&value.to_le_bytes());
            }
            EventKind::Aftertouch { to: t, value } => {
                self.bytes(&[5]);
                self.bytes(&to(t));
                self.bytes(&[value]);
            }
            EventKind::Program { to: t, bank, program } => {
                self.bytes(&[6]);
                self.bytes(&to(t));
                self.bytes(&bank.to_le_bytes());
                self.bytes(&[program]);
            }
            EventKind::SetParam { part, id, value } => {
                self.bytes(&[7, part]);
                self.bytes(&id.0.to_le_bytes());
                self.bytes(&value.to_bits().to_le_bytes());
            }
            EventKind::Clock(c) => self.bytes(&[8, c as u8]),
            EventKind::LoadPatch { part, patch } => self.bytes(&[9, part, patch.0]),
            EventKind::Panic => self.bytes(&[10]),
            EventKind::Seq(e) => {
                self.bytes(&[11]);
                let (k, v): (u8, u32) = match e {
                    SeqEvent::Start => (0, 0),
                    SeqEvent::Stop => (1, 0),
                    SeqEvent::Continue => (2, 0),
                    SeqEvent::Tempo(t) => (3, t),
                    SeqEvent::Swing(s) => (4, u32::from(s)),
                    SeqEvent::Mute(m) => (5, u32::from(m)),
                    SeqEvent::SongPos(p) => (6, u32::from(p)),
                };
                self.bytes(&[k]);
                self.bytes(&v.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-9
    #[test]
    fn hashes_match_their_reference_values() {
        // Reference values of the published algorithms (murmur3 fmix32, FNV-1a 32).
        assert_eq!(mix32(0), 0);
        assert_eq!(mix32(1), 0x514E_28B7);
        assert_eq!(tag(""), 0x811C_9DC5);
        assert_eq!(tag("a"), 0xE40C_292C);
        assert_eq!(tag("foobar"), 0xBF9C_F968);
        let mut h = EventHash::new();
        h.bytes(b"foo");
        h.bytes(b"bar");
        assert_eq!(h.value(), tag("foobar"));
        // Streams differ by tag and by index.
        assert_ne!(derive(1, tag("bass"), 0), derive(1, tag("lead"), 0));
        assert_ne!(derive(1, tag("bass"), 0), derive(1, tag("bass"), 1));
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drum machine kits and pattern banks (SPEC §16, PLAN M8.28–M8.33, REQ DRM-1 … DRM-7, DECISIONS D-27).
//!
//! A kit fills up to [`ROLES`] **roles** (the instrument rows of a drum machine), each played on a fixed GM drum key.
//! Patterns name roles, never keys or files, so any pattern plays on any kit. The modules below build on this:
//! the WAV reader, the mapping of file names to roles and the kit maps, the kit's SoundFont image, and the banks.

pub mod bank;

pub mod image;

pub mod load;

pub mod map;

pub mod play;

pub mod wav;

/// The number of roles (SPEC §16.2).
pub const ROLES: usize = 21;

/// One instrument row of a drum machine (SPEC §16.2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Role {
    Kick,
    Kick2,
    Snare,
    Snare2,
    Rim,
    Clap,
    HatC,
    HatP,
    HatO,
    Crash,
    Ride,
    TomLo,
    TomMid,
    TomHi,
    CongaHi,
    CongaLo,
    Cowbell,
    Clave,
    Shaker,
    Tamb,
    Perc,
}

impl Role {
    /// Every role, in the order of the enum (the grid's default row order).
    pub const ALL: [Role; ROLES] = [
        Role::Kick,
        Role::Kick2,
        Role::Snare,
        Role::Snare2,
        Role::Rim,
        Role::Clap,
        Role::HatC,
        Role::HatP,
        Role::HatO,
        Role::Crash,
        Role::Ride,
        Role::TomLo,
        Role::TomMid,
        Role::TomHi,
        Role::CongaHi,
        Role::CongaLo,
        Role::Cowbell,
        Role::Clave,
        Role::Shaker,
        Role::Tamb,
        Role::Perc,
    ];

    /// The role's place in [`Role::ALL`] (0..ROLES).
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The GM drum key the role plays on (MIDI channel 10).
    pub const fn key(self) -> u8 {
        match self {
            Role::Kick => 36,
            Role::Kick2 => 35,
            Role::Snare => 38,
            Role::Snare2 => 40,
            Role::Rim => 37,
            Role::Clap => 39,
            Role::HatC => 42,
            Role::HatP => 44,
            Role::HatO => 46,
            Role::Crash => 49,
            Role::Ride => 51,
            Role::TomLo => 45,
            Role::TomMid => 47,
            Role::TomHi => 50,
            Role::CongaHi => 62,
            Role::CongaLo => 64,
            Role::Cowbell => 56,
            Role::Clave => 75,
            Role::Shaker => 70,
            Role::Tamb => 54,
            Role::Perc => 67,
        }
    }

    /// The role's name in kit maps and banks (`"hat_c"`).
    pub const fn name(self) -> &'static str {
        match self {
            Role::Kick => "kick",
            Role::Kick2 => "kick2",
            Role::Snare => "snare",
            Role::Snare2 => "snare2",
            Role::Rim => "rim",
            Role::Clap => "clap",
            Role::HatC => "hat_c",
            Role::HatP => "hat_p",
            Role::HatO => "hat_o",
            Role::Crash => "crash",
            Role::Ride => "ride",
            Role::TomLo => "tom_lo",
            Role::TomMid => "tom_mid",
            Role::TomHi => "tom_hi",
            Role::CongaHi => "conga_hi",
            Role::CongaLo => "conga_lo",
            Role::Cowbell => "cowbell",
            Role::Clave => "clave",
            Role::Shaker => "shaker",
            Role::Tamb => "tamb",
            Role::Perc => "perc",
        }
    }

    /// The role with this name (exact, lower case), if any.
    pub fn from_name(name: &str) -> Option<Role> {
        Role::ALL.iter().copied().find(|r| r.name() == name)
    }

    /// The role played on this key, if any.
    pub fn from_key(key: u8) -> Option<Role> {
        Role::ALL.iter().copied().find(|r| r.key() == key)
    }

    /// The choke group (SF2 `exclusiveClass`): 1 for the three hats, which cut each other off; 0 for none.
    pub const fn choke_group(self) -> u16 {
        match self {
            Role::HatC | Role::HatP | Role::HatO => 1,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: DRM-1
    #[test]
    fn roles_have_their_spec_keys_and_names() {
        assert_eq!(Role::ALL.len(), ROLES);
        for (i, r) in Role::ALL.iter().enumerate() {
            assert_eq!(r.index(), i);
            assert_eq!(Role::from_name(r.name()), Some(*r));
            assert_eq!(Role::from_key(r.key()), Some(*r));
        }
        // Keys and names are unique.
        for a in Role::ALL {
            for b in Role::ALL {
                if a != b {
                    assert_ne!(a.key(), b.key());
                    assert_ne!(a.name(), b.name());
                }
            }
        }
        // Spot checks against SPEC §16.2.
        assert_eq!(Role::Kick.key(), 36);
        assert_eq!(Role::HatO.key(), 46);
        assert_eq!(Role::Clave.key(), 75);
        assert_eq!(Role::from_name("tom_mid"), Some(Role::TomMid));
        assert_eq!(Role::from_name("Kick"), None);
        assert_eq!(Role::from_key(60), None);
    }

    // REQ: DRM-1
    #[test]
    fn only_the_hats_choke() {
        for r in Role::ALL {
            let hat = matches!(r, Role::HatC | Role::HatP | Role::HatO);
            assert_eq!(r.choke_group(), if hat { 1 } else { 0 });
        }
    }
}

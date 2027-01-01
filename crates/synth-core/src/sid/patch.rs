// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! SID patches (SPEC §13.16.3, PLAN M9.3, REQ ENG-14): what a role's voice plays on the chip, a small const table
//! of its own (not `params.rs` ids: SID patches never reach core 1's voices), the kit's frame programs, and the
//! styles' lists per role.

/// Control-register waveform bits.
pub const TRI: u8 = 0x10;
pub const SAW: u8 = 0x20;
pub const PULSE: u8 = 0x40;
pub const NOISE: u8 = 0x80;
/// The gate bit.
pub const GATE: u8 = 0x01;

/// Filter mode bits (in a patch; the chip's $D418 bits 4–6).
pub const LP: u8 = 1;
pub const BP: u8 = 2;
pub const HP: u8 = 4;

/// One role's sound on a SID voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SidPatch {
    /// Control register bits 4–7: triangle, saw, pulse, noise (combinations allowed).
    pub wave: u8,
    pub ring: bool,
    pub sync: bool,
    /// The chip's attack/decay and sustain/release nibbles.
    pub ad: u8,
    pub sr: u8,
    /// 12-bit pulse width; the sweep (per frame) bounces between min and max.
    pub pw: u16,
    pub pw_min: u16,
    pub pw_max: u16,
    pub pw_sweep: i16,
    /// 0 none, else the mode bits `LP`, `BP`, `HP`.
    pub filter: u8,
    /// 11-bit cutoff at the note's start, moved by `cutoff_sweep` per frame; 4-bit resonance.
    pub cutoff: u16,
    pub cutoff_sweep: i16,
    pub res: u8,
    /// Vibrato: starts `vib_delay` frames into the note, `vib_depth` cents, one cycle every `vib_rate` frames.
    pub vib_delay: u8,
    pub vib_depth: u8,
    pub vib_rate: u8,
    /// Frames per arpeggio note when the voice holds a chord (1 = 50 Hz).
    pub arp_rate: u8,
    /// Frame program at the note's start (index into [`TABLES`], 0 = none).
    pub table: u8,
    pub octave: i8,
    /// Cents.
    pub detune: i8,
    /// Frames of gate off and ADSR 0 before a new note (avoids the ADSR delay bug); at most 2.
    pub hard_restart: u8,
}

const BASE: SidPatch = SidPatch {
    wave: PULSE,
    ring: false,
    sync: false,
    ad: 0x09,
    sr: 0xA8,
    pw: 0x800,
    pw_min: 0x800,
    pw_max: 0x800,
    pw_sweep: 0,
    filter: 0,
    cutoff: 0x400,
    cutoff_sweep: 0,
    res: 0,
    vib_delay: 0,
    vib_depth: 0,
    vib_rate: 6,
    arp_rate: 1,
    table: 0,
    octave: 0,
    detune: 0,
    hard_restart: 2,
};

/// The factory SID patches (SPEC §13.16.3). Indexes are used by [`SidStyle`] lists and the GM map: append only.
pub const PATCHES: [SidPatch; 24] = [
    // 0 PW bass: a slow pulse-width sweep.
    SidPatch {
        pw: 0x400,
        pw_min: 0x200,
        pw_max: 0xC00,
        pw_sweep: 24,
        ad: 0x08,
        sr: 0xA6,
        ..BASE
    },
    // 1 Triangle bass.
    SidPatch {
        wave: TRI,
        ad: 0x09,
        sr: 0xC6,
        ..BASE
    },
    // 2 Filtered saw bass.
    SidPatch {
        wave: SAW,
        ad: 0x09,
        sr: 0x96,
        filter: LP,
        cutoff: 0x300,
        cutoff_sweep: -6,
        res: 9,
        ..BASE
    },
    // 3 Sync bass (synced to the voice before it).
    SidPatch {
        wave: SAW,
        sync: true,
        ad: 0x08,
        sr: 0xA6,
        ..BASE
    },
    // 4 PW lead with delayed vibrato.
    SidPatch {
        pw: 0x600,
        pw_min: 0x300,
        pw_max: 0xD00,
        pw_sweep: 16,
        ad: 0x0A,
        sr: 0xA9,
        vib_delay: 12,
        vib_depth: 30,
        vib_rate: 6,
        ..BASE
    },
    // 5 Saw lead, a noise frame at the start.
    SidPatch {
        wave: SAW,
        ad: 0x0A,
        sr: 0x99,
        vib_delay: 15,
        vib_depth: 20,
        vib_rate: 6,
        table: 1,
        ..BASE
    },
    // 6 Sync lead.
    SidPatch {
        wave: SAW,
        sync: true,
        ad: 0x0A,
        sr: 0xA9,
        vib_delay: 15,
        vib_depth: 20,
        ..BASE
    },
    // 7 Ring-mod bell.
    SidPatch {
        wave: TRI,
        ring: true,
        ad: 0x0A,
        sr: 0x0A,
        octave: 1,
        ..BASE
    },
    // 8 Pulse lead, no vibrato.
    SidPatch {
        pw: 0x600,
        ad: 0x09,
        sr: 0x89,
        ..BASE
    },
    // 9 Pulse pluck (arp).
    SidPatch {
        pw: 0x300,
        pw_min: 0x200,
        pw_max: 0x900,
        pw_sweep: 32,
        ad: 0x05,
        sr: 0x05,
        ..BASE
    },
    // 10 Saw arp.
    SidPatch {
        wave: SAW,
        ad: 0x06,
        sr: 0x46,
        table: 2,
        ..BASE
    },
    // 11 Chord arp, pulse.
    SidPatch {
        pw_min: 0x400,
        pw_max: 0xC00,
        pw_sweep: 20,
        ad: 0x08,
        sr: 0xA8,
        ..BASE
    },
    // 12 Chord arp, saw.
    SidPatch {
        wave: SAW,
        ad: 0x08,
        sr: 0x98,
        ..BASE
    },
    // 13 Slow chord arp, filtered.
    SidPatch {
        pw_min: 0x300,
        pw_max: 0xD00,
        pw_sweep: 10,
        ad: 0x8A,
        sr: 0xBA,
        filter: LP,
        cutoff: 0x500,
        res: 6,
        arp_rate: 2,
        ..BASE
    },
    // 14 Filtered saw swell (pad).
    SidPatch {
        wave: SAW,
        ad: 0xAA,
        sr: 0xCB,
        filter: LP,
        cutoff: 0x200,
        cutoff_sweep: 6,
        res: 8,
        arp_rate: 2,
        ..BASE
    },
    // 15 Slow PW pad.
    SidPatch {
        pw_min: 0x200,
        pw_max: 0xE00,
        pw_sweep: 12,
        ad: 0x9A,
        sr: 0xCB,
        arp_rate: 2,
        ..BASE
    },
    // 16 Slow-attack pulse, PW and filter sweeps.
    SidPatch {
        pw_min: 0x300,
        pw_max: 0xD00,
        pw_sweep: 8,
        ad: 0xCA,
        sr: 0xDC,
        filter: LP,
        cutoff: 0x180,
        cutoff_sweep: 3,
        res: 10,
        arp_rate: 3,
        ..BASE
    },
    // 17 Noise sweep riser.
    SidPatch {
        wave: NOISE,
        ad: 0xC0,
        sr: 0xF9,
        filter: HP,
        cutoff: 0x100,
        cutoff_sweep: 8,
        res: 12,
        hard_restart: 0,
        ..BASE
    },
    // 18 Ring-mod effect.
    SidPatch {
        wave: TRI,
        ring: true,
        ad: 0x0C,
        sr: 0x8C,
        vib_depth: 120,
        vib_rate: 4,
        ..BASE
    },
    // 19 Triangle drone, slow attack.
    SidPatch {
        wave: TRI,
        ad: 0xCA,
        sr: 0xFC,
        hard_restart: 0,
        ..BASE
    },
    // 20 Saw bass.
    SidPatch {
        wave: SAW,
        ad: 0x08,
        sr: 0xA6,
        ..BASE
    },
    // 21 Noise + pulse stab.
    SidPatch {
        pw: 0x500,
        ad: 0x08,
        sr: 0x08,
        table: 1,
        ..BASE
    },
    // 22 Ring-mod lead.
    SidPatch {
        wave: TRI,
        ring: true,
        ad: 0x0A,
        sr: 0xA9,
        vib_delay: 12,
        vib_depth: 25,
        ..BASE
    },
    // 23 Pulse with sync.
    SidPatch {
        sync: true,
        ad: 0x08,
        sr: 0x88,
        ..BASE
    },
];

/// The patches' names (for the console and the docs), in [`PATCHES`] order.
pub const NAMES: [&str; 24] = [
    "PW bass",
    "Triangle bass",
    "Filtered saw bass",
    "Sync bass",
    "PW lead",
    "Saw lead",
    "Sync lead",
    "Ring bell",
    "Pulse lead",
    "Pulse pluck",
    "Saw arp",
    "Chord arp pulse",
    "Chord arp saw",
    "Slow chord arp",
    "Saw swell",
    "Slow PW pad",
    "Sweep pad",
    "Noise riser",
    "Ring fx",
    "Triangle drone",
    "Saw bass",
    "Noise stab",
    "Ring lead",
    "Sync pulse",
];

/// A patch by index (the first for an unknown one).
pub fn patch(index: u8) -> &'static SidPatch {
    PATCHES.get(usize::from(index)).unwrap_or(&PATCHES[0])
}

/// One frame of a frame program: the waveform with the gate (`ctrl`, 0: the patch's waveform, gated), and the
/// pitch: semitones from the note (`abs` false) or an absolute MIDI note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub ctrl: u8,
    pub pitch: i8,
    pub abs: bool,
}

const fn rel(ctrl: u8, pitch: i8) -> Row {
    Row {
        ctrl,
        pitch,
        abs: false,
    }
}

const fn abs(ctrl: u8, note: i8) -> Row {
    Row {
        ctrl,
        pitch: note,
        abs: true,
    }
}

/// The patches' frame programs (index 1…; 0 is none): 1 a noise frame at the attack, 2 an octave blip.
pub const TABLES: [&[Row]; 3] = [&[], &[abs(NOISE | GATE, 96)], &[rel(0, 12)]];

/// The kit's instruments (the drum voice's priority order is [`Drum::priority`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drum {
    Kick,
    Snare,
    Clap,
    ClosedHat,
    OpenHat,
    Tom,
    Perc,
}

impl Drum {
    /// The instrument for a General MIDI drum note (SPEC §13.16.4) and its offset in semitones (toms, perc).
    pub fn of_note(note: u8) -> (Drum, i8) {
        match note {
            35 | 36 => (Drum::Kick, 0),
            38 | 40 => (Drum::Snare, 0),
            39 => (Drum::Clap, 0),
            42 | 44 => (Drum::ClosedHat, 0),
            46 => (Drum::OpenHat, 0),
            41..=50 => (Drum::Tom, note as i8 - 45),
            _ => (Drum::Perc, (i16::from(note) - 49).clamp(-24, 24) as i8),
        }
    }

    /// Kick > snare/clap > tom > open hat > closed hat > perc: a hit interrupts one of lower or equal priority.
    pub fn priority(self) -> u8 {
        match self {
            Drum::Kick => 6,
            Drum::Snare | Drum::Clap => 5,
            Drum::Tom => 4,
            Drum::OpenHat => 3,
            Drum::ClosedHat => 2,
            Drum::Perc => 1,
        }
    }

    /// Hats and perc: the noise voice of their own with two chips.
    pub fn is_hat(self) -> bool {
        matches!(self, Drum::ClosedHat | Drum::OpenHat | Drum::Perc)
    }

    /// Its index in the kit and in the drum parameters (600 + 6·i).
    pub fn index(self) -> usize {
        self as usize
    }
}

/// A kit instrument's frame program: one row per frame from the hit; the last row ends with the gate off.
#[derive(Clone, Copy, Debug)]
pub struct DrumProgram {
    pub ad: u8,
    pub sr: u8,
    pub pw: u16,
    /// Filter wish (the chip's filter, when no melodic role wants it): mode bits and 11-bit cutoff.
    pub filter: u8,
    pub cutoff: u16,
    pub rows: &'static [Row],
}

/// The SID kit (SPEC §13.16.3), in [`Drum`] order. Pitches are absolute; the kit's tune moves them.
pub const KIT: [DrumProgram; 7] = [
    // Kick: a frame of noise, then a triangle falling from C4 to C1, gate off.
    DrumProgram {
        ad: 0x08,
        sr: 0x04,
        pw: 0x800,
        filter: 0,
        cutoff: 0,
        rows: &[
            abs(NOISE | GATE, 84),
            abs(TRI | GATE, 60),
            abs(TRI | GATE, 48),
            abs(TRI | GATE, 40),
            abs(TRI | GATE, 33),
            abs(TRI | GATE, 28),
            abs(TRI, 24),
        ],
    },
    // Snare: a pulse frame, then high noise with a short release.
    DrumProgram {
        ad: 0x08,
        sr: 0x05,
        pw: 0x800,
        filter: 0,
        cutoff: 0,
        rows: &[
            abs(PULSE | GATE, 50),
            abs(NOISE | GATE, 92),
            abs(NOISE | GATE, 90),
            abs(NOISE, 90),
        ],
    },
    // Clap: three 1-frame noise bursts.
    DrumProgram {
        ad: 0x00,
        sr: 0xA1,
        pw: 0x800,
        filter: 0,
        cutoff: 0,
        rows: &[
            abs(NOISE | GATE, 88),
            abs(NOISE, 88),
            abs(NOISE | GATE, 88),
            abs(NOISE, 88),
            abs(NOISE | GATE, 88),
            abs(NOISE, 88),
        ],
    },
    // Closed hat: bright noise for 2 frames (at ~1.5 kHz the emulation's noise steps every 2 samples, its
    // brightest: it clocks at most once a sample).
    DrumProgram {
        ad: 0x00,
        sr: 0x80,
        pw: 0x800,
        filter: HP,
        cutoff: 0x380,
        rows: &[abs(NOISE | GATE, 90), abs(NOISE | GATE, 90), abs(NOISE, 90)],
    },
    // Open hat: 8 frames.
    DrumProgram {
        ad: 0x06,
        sr: 0x05,
        pw: 0x800,
        filter: HP,
        cutoff: 0x380,
        rows: &[
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE | GATE, 90),
            abs(NOISE, 90),
        ],
    },
    // Tom: a triangle falling an octave (the note moves it).
    DrumProgram {
        ad: 0x08,
        sr: 0x06,
        pw: 0x800,
        filter: 0,
        cutoff: 0,
        rows: &[
            abs(TRI | GATE, 55),
            abs(TRI | GATE, 53),
            abs(TRI | GATE, 51),
            abs(TRI | GATE, 49),
            abs(TRI | GATE, 47),
            abs(TRI | GATE, 45),
            abs(TRI, 43),
        ],
    },
    // Perc: a pulse blip.
    DrumProgram {
        ad: 0x05,
        sr: 0x03,
        pw: 0x400,
        filter: 0,
        cutoff: 0,
        rows: &[abs(PULSE | GATE, 84), abs(PULSE | GATE, 79), abs(PULSE, 79)],
    },
];

/// A style's SID patches per role (indexes into [`PATCHES`]; SPEC §13.16.3): one per track, picked on its own
/// stream. An empty list takes the role's default ([`SidStyle::DEFAULT`]'s).
#[derive(Clone, Copy, Debug)]
pub struct SidStyle {
    pub bass: &'static [u8],
    pub lead: &'static [u8],
    pub pad: &'static [u8],
    pub arp: &'static [u8],
    /// The kit (only one so far).
    pub kit: u8,
}

impl SidStyle {
    /// The default lists per role.
    pub const DEFAULT: SidStyle = SidStyle {
        bass: &[0, 1, 2, 20],
        lead: &[4, 5, 8],
        pad: &[11, 12, 15],
        arp: &[9, 10, 11],
        kit: 0,
    };

    /// The list for a role (0 bass, 1 lead, 2 pad, 3 arp), its default when empty.
    pub fn list(&self, role: usize) -> &'static [u8] {
        let own = [self.bass, self.lead, self.pad, self.arp];
        let def = [
            Self::DEFAULT.bass,
            Self::DEFAULT.lead,
            Self::DEFAULT.pad,
            Self::DEFAULT.arp,
        ];
        match (own.get(role), def.get(role)) {
            (Some(l), _) if !l.is_empty() => l,
            (_, Some(d)) => d,
            _ => &[],
        }
    }
}

/// General MIDI family (program / 8) → SID patch, for `sid live` and MIDI files (SPEC §13.16.4).
pub const GM_FAMILY: [u8; 16] = [
    9,  // piano → pulse pluck
    7,  // chromatic percussion → ring bell
    15, // organ → slow PW pad
    10, // guitar → saw arp
    0,  // bass → PW bass
    14, // strings → saw swell
    15, // ensemble → slow PW pad
    12, // brass → saw
    4,  // reed → PW lead
    8,  // pipe → pulse lead
    5,  // synth lead → saw lead
    16, // synth pad → sweep pad
    18, // synth effects → ring fx
    9,  // ethnic → pulse pluck
    21, // percussive → noise stab
    17, // sound effects → noise riser
];

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: ENG-14
    #[test]
    fn patches_fit_and_point_inside_their_tables() {
        assert!(
            core::mem::size_of::<SidPatch>() <= 32,
            "{}",
            core::mem::size_of::<SidPatch>()
        );
        for (i, p) in PATCHES.iter().enumerate() {
            assert!(usize::from(p.table) < TABLES.len(), "{i}");
            assert!(p.pw_min <= p.pw_max && p.pw_max <= 0xFFF, "{i}");
            assert!(p.cutoff <= 0x7FF && p.res <= 15 && p.hard_restart <= 2, "{i}");
            assert!(p.wave & 0x0F == 0 && p.wave != 0, "{i}");
        }
        for l in GM_FAMILY {
            assert!(usize::from(l) < PATCHES.len());
        }
        for k in KIT {
            assert!(
                k.rows.last().is_some_and(|r| r.ctrl & GATE == 0),
                "every hit ends with the gate off"
            );
        }
        for role in 0..4 {
            assert!(!SidStyle::DEFAULT.list(role).is_empty());
        }
    }
}

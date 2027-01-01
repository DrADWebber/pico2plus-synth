// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The rows of the styles that play from tables (SPEC §13.15.13, `groove.rs`). Fields not given are neutral ([`ROW`]).

use super::groove;
use super::harmony::{AEOLIAN, ChordKind, DORIAN, HARMONIC_MINOR, MAJOR, MIXOLYDIAN, PHRYGIAN, Prog, Scale, p4};
use super::style::{
    BassIdiom, DRUM_AND_BASS, Form, GARAGE_KEYS, GARAGE_ORGAN, GmLists, HOUSE, KickIdiom, KitRanges, LOFI, LOFI_KEYS,
    Meter, POP80, SoundSet, Style, TRANCE,
};
use crate::sid::patch::SidStyle;

/// Factory patches (0-based) made for these styles: 042 "Harpsichord", 043 "Clavinet", 044 "Log Drum".
pub const HARPSICHORD: u8 = 41;
pub const CLAVINET: u8 = 42;
pub const LOG_DRUM: u8 = 43;

/// Congas: the perc voice tuned down to a skin (its notes are General MIDI's 62–64), round and short.
const CONGA: [(f32, f32); 6] = [
    (-23.0, -19.0),
    (0.14, 0.24),
    (0.0, 0.12),
    (0.1, 0.25),
    (0.55, 0.68),
    (-0.3, 0.3),
];

const fn congas(kit: KitRanges) -> KitRanges {
    let mut k = kit;
    k.params[6] = CONGA;
    k
}

/// A dry, tuned-up snare and a short kick (reggae, ska, funk).
const fn dry(kit: KitRanges) -> KitRanges {
    let mut k = congas(kit);
    k.params[0][1] = (0.16, 0.26);
    k.params[1] = [
        (2.0, 6.0),
        (0.10, 0.17),
        (0.4, 0.6),
        (0.5, 0.7),
        (0.60, 0.72),
        (0.0, 0.0),
    ];
    k.drive = (0.0, 0.15);
    k
}

const MINOR_7: &[ChordKind] = &[ChordKind::Seventh, ChordKind::Ninth];
const TRIADS: &[ChordKind] = &[ChordKind::Triad];

const ROW: Style = Style {
    swing: (500, 500),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::Table,
    kick: KickIdiom::Table,
    tom_fills: false,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    generated: 10,
    stay: 20,
    substitute: 15,
    half_time: 10,
    lift: 0,
    relative: 0,
    pedal_bass: 0,
    inversions: 0,
    bass_alt: None,
    kick_alt: None,
    form: Form::Loop,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    chord_arp: false,
    pentatonic: false,
    passing: false,
    extended: false,
    first: SoundSet::Engines,
    ..HOUSE
};

const REGGAE_MINOR: &[Prog] = &[
    p4([0, 0, 3, 3]),
    p4([0, 6, 0, 6]),
    p4([0, 6, 5, 6]),
    p4([0, 3, 0, 4]),
    p4([0, 0, 6, 5]),
    p4([0, 5, 6, 0]),
    [0, 0, 0, 0, 3, 3, 0, 0],
    [0, 6, 5, 4, 0, 6, 5, 5],
];
const REGGAE_MAJOR: &[Prog] = &[
    p4([0, 3, 0, 3]),
    p4([0, 3, 4, 3]),
    p4([0, 4, 5, 3]),
    p4([0, 0, 3, 4]),
    p4([0, 5, 3, 4]),
    [0, 0, 3, 3, 0, 0, 4, 4],
    p4([0, 1, 3, 0]),
];

/// Reggae and dub (SPEC §13.15.13).
pub const REGGAE: Style = Style {
    tempo: (70, 90),
    // The skank early, the lead late: bass and drums carry it.
    role_shift: [0, -15, 0, 0, 5, -10, 5, 0, -20],
    template_bonus: [0, 1, 0, 3],
    progressions: REGGAE_MINOR,
    major_progressions: REGGAE_MAJOR,
    colours: TRIADS,
    plain_chords: true,
    tom_fills: true,
    kit: dry(HOUSE.kit),
    bass_patches: &[0, 28],
    pad_patches: &[GARAGE_ORGAN],
    lead_patches: &[4, 1],
    arp_patches: &[GARAGE_KEYS, GARAGE_ORGAN, 3],
    modes: &[MAJOR, MIXOLYDIAN, DORIAN, AEOLIAN],
    pentatonic: true,
    gm: GmLists {
        bass: &[33, 32],
        lead: &[22, 57, 21],
        pad: &[16, 17],
        arp: &[27, 28, 0],
        fx: &[],
        kit: &[0, 8],
    },
    sid: &SidStyle {
        bass: &[1],
        lead: &[8],
        pad: &[11],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::REGGAE),
    ..ROW
};

/// Ska: reggae's parents and children, twice as fast.
pub const SKA: Style = Style {
    tempo: (110, 180),
    role_shift: [0, 0, 0, 0, 0, 0, 0, 0, -20],
    progressions: &[
        p4([0, 3, 4, 0]),
        p4([0, 6, 5, 4]),
        p4([0, 3, 0, 4]),
        p4([0, 5, 3, 4]),
        p4([0, 0, 3, 4]),
        [0, 0, 3, 3, 4, 4, 0, 0],
        p4([0, 6, 0, 6]),
        [0, 5, 3, 4, 0, 5, 6, 0],
    ],
    major_progressions: &[
        p4([0, 3, 4, 3]),
        p4([0, 5, 1, 4]),
        p4([0, 0, 3, 4]),
        p4([0, 5, 3, 4]),
        [0, 0, 3, 3, 4, 4, 0, 0],
        [0, 2, 3, 4, 0, 2, 4, 0],
        p4([0, 3, 0, 4]),
    ],
    colours: TRIADS,
    plain_chords: true,
    lift: 25,
    kit: dry(HOUSE.kit),
    bass_patches: &[0, 28],
    pad_patches: &[GARAGE_ORGAN],
    lead_patches: &[4],
    arp_patches: &[GARAGE_KEYS, 3],
    form: Form::Song,
    song_templates: [2, 1, 3, 2],
    modes: &[MAJOR, MAJOR, AEOLIAN, DORIAN],
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[32, 33],
        lead: &[56, 57, 66, 61],
        pad: &[16],
        arp: &[27, 0, 16],
        fx: &[],
        kit: &[0],
    },
    sid: &SidStyle {
        bass: &[0],
        lead: &[5],
        pad: &[11],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::SKA),
    ..ROW
};

/// Funk, and disco in half the tracks.
pub const FUNK: Style = Style {
    tempo: (105, 125),
    swing: (500, 540),
    min_darkness: 25,
    role_shift: [0, 0, 0, 0, 0, -5, 0, 0, -20],
    progressions: &[
        [0; 8],
        p4([0, 0, 3, 3]),
        p4([0, 3, 0, 3]),
        p4([0, 0, 0, 6]),
        p4([0, 6, 5, 4]),
        p4([3, 6, 2, 5]),
        [0, 0, 0, 0, 3, 3, 0, 0],
        [0, 3, 6, 2, 5, 1, 4, 4],
    ],
    major_progressions: &[
        [0; 8],
        p4([0, 0, 3, 3]),
        p4([1, 4, 0, 5]),
        p4([3, 2, 1, 4]),
        p4([0, 0, 0, 3]),
        [0, 5, 1, 4, 2, 5, 1, 4],
    ],
    colours: MINOR_7,
    extended: true,
    kit: dry(HOUSE.kit),
    lift: 20,
    bass_patches: &[0, 10],
    pad_patches: &[5],
    lead_patches: &[4, 1],
    arp_patches: &[CLAVINET, CLAVINET, GARAGE_KEYS],
    form: Form::Club,
    song: 50,
    song_templates: [3, 1, 2, 1],
    modes: &[MIXOLYDIAN, DORIAN, DORIAN, AEOLIAN],
    pentatonic: true,
    gm: GmLists {
        bass: &[36, 37, 33],
        lead: &[61, 65, 56],
        pad: &[48, 50],
        arp: &[7, 28, 4],
        fx: &[],
        kit: &[8, 0],
    },
    sid: &SidStyle {
        bass: &[2, 0],
        lead: &[5, 4],
        pad: &[14],
        arp: &[9, 11],
        kit: 0,
    },
    table: Some(&groove::FUNK),
    ..ROW
};

/// Berlin school: sequencers left running.
pub const BERLIN: Style = Style {
    tempo: (90, 130),
    min_darkness: 50,
    kick: KickIdiom::None,
    form: Form::Process,
    progressions: &[
        [0; 8],
        [0, 0, 0, 0, 5, 5, 5, 5],
        [0, 0, 0, 0, 3, 3, 3, 3],
        [0, 0, 0, 0, 6, 6, 6, 6],
        [0, 0, 5, 5, 6, 6, 0, 0],
        p4([0, 0, 5, 5]),
        p4([0, 0, 3, 3]),
        [0, 0, 0, 0, 3, 3, 4, 4],
    ],
    major_progressions: &[],
    colours: TRIADS,
    plain_chords: true,
    bass_patches: &[0, 24],
    pad_patches: &[5, 2, 31],
    lead_patches: &[1, 15],
    arp_patches: &[3, 30],
    modes: &[AEOLIAN, DORIAN, AEOLIAN, PHRYGIAN],
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 80, 78],
        pad: &[91, 50, 89],
        arp: &[80, 87, 81],
        fx: &[],
        kit: &[],
    },
    sid: &SidStyle {
        bass: &[0, 20],
        lead: &[4, 5],
        pad: &[15, 16],
        arp: &[10, 9],
        kit: 0,
    },
    table: Some(&groove::BERLIN),
    ..ROW
};

/// Blues and boogie: twelve bars, each chord a seventh on its own root (`Form::Blues`; the progressions below are
/// only for the table's checks).
pub const BLUES: Style = Style {
    tempo: (70, 160),
    role_shift: [0, 0, 0, 0, 10, 0, -15, 0, -20],
    progressions: POP80.progressions,
    major_progressions: POP80.major_progressions,
    colours: &[ChordKind::Seventh],
    extended: true,
    kit: HOUSE.kit,
    tom_fills: true,
    bass_patches: &[28, 0],
    pad_patches: &[GARAGE_KEYS, GARAGE_ORGAN],
    lead_patches: &[1, 4],
    arp_patches: &[GARAGE_KEYS, 3],
    form: Form::Blues,
    modes: &[MIXOLYDIAN, MIXOLYDIAN, MIXOLYDIAN, DORIAN],
    pentatonic: true,
    passing: true,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[32, 33],
        lead: &[22, 26, 29, 27],
        pad: &[0, 16, 3],
        arp: &[0, 27],
        fx: &[],
        kit: &[0, 8],
    },
    sid: &SidStyle {
        bass: &[1],
        lead: &[4],
        pad: &[11],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::BLUES),
    ..ROW
};

/// Afrobeat and amapiano.
pub const AFRO: Style = Style {
    tempo: (100, 118),
    swing: (500, 540),
    min_darkness: 25,
    role_shift: [0, -10, 0, 0, -20, -5, 0, 0, -20],
    template_bonus: [1, 2, 0, 2],
    progressions: &[
        [0; 8],
        p4([0, 0, 3, 3]),
        p4([0, 3, 0, 3]),
        p4([0, 5, 6, 0]),
        p4([0, 6, 5, 6]),
        p4([0, 0, 5, 6]),
        [0, 0, 0, 0, 3, 3, 3, 3],
        [0, 0, 5, 5, 3, 3, 4, 4],
    ],
    major_progressions: &[
        [0; 8],
        p4([0, 3, 0, 3]),
        p4([0, 3, 4, 3]),
        p4([1, 4, 0, 5]),
        p4([3, 4, 2, 5]),
        [0, 0, 3, 3, 1, 1, 4, 4],
    ],
    colours: MINOR_7,
    extended: true,
    kit: congas(HOUSE.kit),
    bass_patches: &[LOG_DRUM, LOG_DRUM, 0],
    pad_patches: &[GARAGE_KEYS, GARAGE_ORGAN],
    lead_patches: &[4, 1],
    arp_patches: &[3, CLAVINET],
    modes: &[MIXOLYDIAN, DORIAN, DORIAN, AEOLIAN],
    pentatonic: true,
    gm: GmLists {
        bass: &[33, 38, 116],
        lead: &[61, 65, 66],
        pad: &[4, 16, 0],
        arp: &[27, 28, 12],
        fx: &[],
        kit: &[0, 24],
    },
    sid: &SidStyle {
        bass: &[1, 0],
        lead: &[5],
        pad: &[11],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::AFRO),
    ..ROW
};

/// Salsa, and samba in a third of the tracks.
pub const LATIN: Style = Style {
    tempo: (88, 110),
    role_shift: [0, -10, 0, 0, -15, 0, 0, 0, -20],
    progressions: &[
        p4([0, 3, 4, 0]),
        p4([0, 3, 4, 3]),
        p4([0, 6, 5, 4]),
        p4([0, 0, 4, 4]),
        p4([0, 4, 4, 0]),
        p4([3, 6, 2, 4]),
        [0, 0, 3, 3, 4, 4, 0, 0],
        [0, 3, 6, 2, 5, 1, 4, 0],
    ],
    major_progressions: &[
        p4([0, 3, 4, 3]),
        p4([1, 4, 0, 0]),
        p4([0, 5, 1, 4]),
        p4([0, 0, 4, 4]),
        [0, 0, 1, 1, 4, 4, 0, 0],
        [0, 5, 1, 4, 2, 5, 1, 4],
        p4([0, 3, 0, 4]),
    ],
    colours: &[ChordKind::Seventh, ChordKind::Triad],
    plain_chords: true,
    lift: 25,
    kit: congas(HOUSE.kit),
    tom_fills: true,
    bass_patches: &[28, 0],
    pad_patches: &[5],
    lead_patches: &[4],
    arp_patches: &[GARAGE_KEYS],
    form: Form::Song,
    song_templates: [3, 1, 2, 2],
    modes: &[MAJOR, MAJOR, AEOLIAN, HARMONIC_MINOR],
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[32, 33],
        lead: &[56, 57, 73],
        pad: &[48, 49],
        arp: &[0, 1, 24],
        fx: &[],
        kit: &[0],
    },
    sid: &SidStyle {
        bass: &[1],
        lead: &[5],
        pad: &[14],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::LATIN),
    ..ROW
};

const BAROQUE_MODES: &[Scale] = &[MAJOR, MAJOR, HARMONIC_MINOR, AEOLIAN];

/// Baroque: canons over a ground.
pub const BAROQUE: Style = Style {
    tempo: (72, 104),
    kick: KickIdiom::None,
    form: Form::Process,
    meters: &[Meter::Four4, Meter::Three4],
    progressions: &[
        p4([0, 4, 0, 4]),
        p4([0, 3, 4, 0]),
        p4([0, 5, 3, 4]),
        p4([0, 3, 6, 2]),
        p4([0, 6, 5, 4]),
        [0, 3, 6, 2, 5, 3, 4, 0],
        [0, 4, 5, 2, 3, 0, 3, 4],
        [0, 4, 0, 3, 0, 3, 4, 0],
    ],
    major_progressions: &[
        [0, 4, 5, 2, 3, 0, 3, 4],
        p4([0, 3, 4, 0]),
        p4([0, 5, 1, 4]),
        p4([0, 4, 0, 4]),
        [0, 3, 1, 4, 0, 5, 4, 0],
        p4([0, 5, 3, 4]),
        [0, 4, 0, 3, 1, 4, 0, 0],
    ],
    colours: TRIADS,
    plain_chords: true,
    bass_patches: &[28, 0],
    pad_patches: &[5],
    lead_patches: &[HARPSICHORD, LOFI_KEYS],
    arp_patches: &[HARPSICHORD],
    modes: BAROQUE_MODES,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[42, 43, 70],
        lead: &[6, 73, 40, 68],
        pad: &[48, 19],
        arp: &[6],
        fx: &[],
        kit: &[],
    },
    sid: &SidStyle {
        bass: &[1],
        lead: &[8, 4],
        pad: &[15],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::BAROQUE),
    ..ROW
};

/// Trip-hop: lo-fi's darker relative.
pub const TRIPHOP: Style = Style {
    tempo: (75, 95),
    swing: (520, 580),
    min_darkness: 60,
    role_shift: [0, 0, 5, 60, 10, 0, 10, 0, 60],
    template_bonus: [0, 1, 1, 3],
    progressions: &[
        [0; 8],
        p4([0, 0, 5, 5]),
        p4([0, 0, 3, 3]),
        p4([0, 5, 3, 4]),
        p4([0, 6, 5, 5]),
        p4([0, 2, 5, 4]),
        [0, 0, 0, 0, 5, 5, 4, 4],
        [0, 0, 3, 3, 5, 5, 4, 4],
    ],
    major_progressions: &[],
    colours: MINOR_7,
    extended: true,
    kit: LOFI.kit,
    bass_patches: &[0, 28],
    pad_patches: &[5, LOFI_KEYS, 2],
    lead_patches: &[4, LOFI_KEYS],
    arp_patches: &[3],
    modes: &[AEOLIAN, HARMONIC_MINOR, AEOLIAN, DORIAN],
    gm: GmLists {
        bass: &[32, 38, 35],
        lead: &[59, 11, 26],
        pad: &[48, 4, 49],
        arp: &[11],
        fx: &[],
        kit: &[8, 25],
    },
    sid: &SidStyle {
        bass: &[1],
        lead: &[4],
        pad: &[15, 16],
        arp: &[9],
        kit: 0,
    },
    table: Some(&groove::TRIPHOP),
    ..ROW
};

/// Psytrance.
pub const PSY: Style = Style {
    tempo: (140, 148),
    min_darkness: 60,
    pad_chance: 70,
    role_shift: [0, 5, 0, 0, 0, 0, 15, 0, -15],
    template_bonus: [2, 0, 3, 1],
    progressions: &[
        [0; 8],
        [0; 8],
        p4([0, 0, 0, 1]),
        p4([0, 0, 5, 5]),
        [0, 0, 0, 0, 0, 0, 1, 1],
        [0, 0, 0, 0, 5, 5, 6, 6],
        [0, 0, 0, 0, 3, 3, 0, 0],
        p4([0, 0, 6, 6]),
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus4, ChordKind::Sus2],
    plain_chords: true,
    stay: 70,
    generated: 0,
    kit: congas(TRANCE.kit),
    bass_patches: &[0, 24],
    pad_patches: &[2],
    lead_patches: &[1, 6],
    arp_patches: &[24, 3],
    form: Form::Club,
    modes: &[PHRYGIAN, HARMONIC_MINOR, PHRYGIAN],
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 84],
        pad: &[89, 95],
        arp: &[81, 80, 87],
        fx: &[],
        kit: &[24],
    },
    sid: &SidStyle {
        bass: &[20, 0],
        lead: &[6, 5],
        pad: &[12],
        arp: &[10],
        kit: 0,
    },
    table: Some(&groove::PSY),
    ..ROW
};

/// Jungle: drum & bass before it was tidied up.
pub const JUNGLE: Style = Style {
    tempo: (160, 170),
    min_darkness: 50,
    role_shift: [-10, -15, 0, 5, -25, -5, 5, 0, -5],
    template_bonus: [2, 1, 1, 0],
    progressions: &[
        [0; 8],
        p4([0, 0, 5, 5]),
        p4([0, 0, 3, 3]),
        p4([0, 6, 5, 6]),
        p4([0, 5, 0, 6]),
        [0, 0, 0, 0, 5, 5, 6, 6],
        [0, 0, 3, 3, 5, 5, 4, 4],
        p4([0, 0, 2, 3]),
    ],
    major_progressions: &[],
    colours: MINOR_7,
    extended: true,
    half_time: 40,
    kit: DRUM_AND_BASS.kit,
    bass_patches: &[0, 26],
    pad_patches: &[2, 5],
    lead_patches: &[1],
    arp_patches: &[GARAGE_KEYS, GARAGE_ORGAN, 3],
    form: Form::Club,
    modes: &[],
    gm: GmLists {
        bass: &[38, 39],
        lead: &[54, 85, 81],
        pad: &[89, 94, 50],
        arp: &[4, 5, 17],
        fx: &[],
        kit: &[0, 24],
    },
    sid: &SidStyle {
        bass: &[1, 2],
        lead: &[4],
        pad: &[14],
        arp: &[11],
        kit: 0,
    },
    table: Some(&groove::JUNGLE),
    ..ROW
};

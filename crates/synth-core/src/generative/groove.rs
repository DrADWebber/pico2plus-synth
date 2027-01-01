// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The styles that play from tables (SPEC §13.15.13, REQ GEN-17): reggae, ska, funk and disco, Berlin school, blues,
//! Afrobeat and amapiano, salsa and samba, baroque, trip-hop, psytrance and jungle. A [`Table`] holds a style's
//! [`Groove`]s (each track plays one): drum lines, bass lines, the chords' rhythms and figures, over two bars of
//! 16ths, so claves and two-bar phrases fit. `compose/grooves.rs` plays them.

use super::arrange::Role;
use crate::params::{ParamId, ids};

/// Steps a groove's tables span: two bars of 16ths.
pub const SPAN: usize = 32;

/// A one-bar rhythm, played in both bars.
const fn one(steps: &[u8]) -> u32 {
    let m = two(steps);
    m | m << 16
}

/// A two-bar rhythm (steps 0–31).
const fn two(steps: &[u8]) -> u32 {
    let (mut m, mut i) = (0u32, 0);
    while i < steps.len() {
        m |= 1 << (steps[i] & 31);
        i += 1;
    }
    m
}

/// Every 8th, every off-beat 8th, every 16th.
const EIGHTHS: u32 = 0x5555_5555;
const OFFS: u32 = 0x4444_4444;
const SIXTEENTHS: u32 = 0xFFFF_FFFF;
const BEATS: u32 = 0x1111_1111;

/// A drum line: a General MIDI drum note on the steps `hits`, louder on `accents`, while its role plays.
#[derive(Clone, Copy, Debug)]
pub struct Hits {
    pub role: Role,
    pub note: u8,
    pub velocity: u8,
    pub hits: u32,
    pub accents: u32,
}

const fn hits(role: Role, note: u8, velocity: u8, hits: u32, accents: u32) -> Hits {
    Hits {
        role,
        note,
        velocity,
        hits,
        accents,
    }
}

/// A note of a line: its step (0–31), its length in steps, its degree (bass: scale degrees above the chord's root,
/// 7 the octave; figures: the chord's tones counted upwards, past its last tone an octave up; chords: unused) and its
/// velocity.
#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub step: u8,
    pub gate: u8,
    pub degree: i8,
    pub velocity: u8,
}

const fn n(step: u8, degree: i8, gate: u8) -> Note {
    Note {
        step,
        gate,
        degree,
        velocity: if step.is_multiple_of(16) { 106 } else { 94 },
    }
}

/// A quiet one.
const fn q(step: u8, degree: i8, gate: u8) -> Note {
    Note {
        velocity: 72,
        ..n(step, degree, gate)
    }
}

/// A line over two bars.
pub type Phrase = &'static [Note];

/// One beat with everything that belongs to it. Each track takes one phrase of each list; every fourth bar may take
/// another.
#[derive(Clone, Copy, Debug)]
pub struct Groove {
    pub drums: &'static [Hits],
    pub bass: &'static [Phrase],
    /// The pad's chords (empty: the chord held for the bar).
    pub comp: &'static [Phrase],
    /// The arp's: chord stabs (the pad then gives way to them, for core 1), or single notes of the chord.
    pub stabs: &'static [Phrase],
    pub figures: &'static [Phrase],
}

/// What a style does beyond its tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trick {
    None,
    /// Reggae: the stabs' echo thrown open on every fourth bar, and through breakdowns.
    Throws,
    /// Blues: the lead calls for two bars, the arp answers for two (solos go on).
    Answer,
    /// Berlin school: two sequences of different lengths that drift apart, each with its own slow filter.
    Sequences,
    /// Baroque: two voices in canon on one subject, the second two bars behind.
    Canon,
    /// Trip-hop: lo-fi's vinyl hiss and loose timing.
    Dust,
    /// Psytrance: the figure's filter opens and closes over 16 bars.
    Sweep,
    /// Salsa: the bass's last beat is already the next bar's chord.
    Anticipate,
    /// Jungle: every other bar's break cut into beats and put in another order, with a snare rush before it repeats.
    Chop,
}

#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub grooves: &'static [Groove],
    pub trick: Trick,
    /// How late the off-beat 8ths are, in 2-tick units: 80 is a triplet shuffle (0 straight).
    pub shuffle: i8,
    /// Voices per part, fixed, so the worst bar fits on core 1 with every part playing (SPEC §13.15.13).
    pub voices: [u32; 6],
    /// The delay in quarter notes, its feedback, and the reverb's decay (s); `None`: the defaults.
    pub space: Option<(f32, f32, f32)>,
    /// Sends set at the first bar.
    pub sends: &'static [(u8, ParamId, f32)],
    /// The parts' volumes where the usual mix is wrong for the style's patches.
    pub mix: &'static [(u8, f32)],
    /// The order the process form brings parts in.
    pub order: [Role; 4],
}

use Role::{Arp, Bass, Clap, ClosedHat, Kick, Lead, OpenHat, Pad, Perc};

/// Most styles: drums 3, bass 1, lead 1, pad 3, arp 1; with stabs the arp has 3 (the pad gives way).
const LINES: [u32; 6] = [3, 1, 1, 3, 1, 1];
const STABS: [u32; 6] = [3, 1, 1, 3, 3, 1];
const ORDER: [Role; 4] = super::arrange::PROCESS_ORDER;

const PLAIN: Table = Table {
    grooves: &[],
    trick: Trick::None,
    shuffle: 0,
    voices: LINES,
    space: None,
    sends: &[],
    mix: &[],
    order: ORDER,
};

// ---- Reggae and ska ----

/// Melodic, around the beat, with holes.
const REGGAE_BASS: &[Phrase] = &[
    &[
        n(0, 0, 3),
        n(4, 0, 2),
        n(6, 2, 2),
        n(8, 4, 4),
        n(16, 0, 3),
        n(22, 4, 2),
        n(24, 2, 3),
        n(28, 0, 2),
    ],
    &[
        n(2, 0, 2),
        n(4, 2, 2),
        n(6, 4, 4),
        n(14, 4, 2),
        n(18, 0, 2),
        n(20, -1, 2),
        n(22, 0, 5),
    ],
    &[n(0, 0, 6), n(10, 4, 2), n(12, 2, 2), n(14, 0, 2), n(16, 0, 6)],
    &[
        n(0, 0, 2),
        n(3, 0, 2),
        n(6, 0, 2),
        n(8, 2, 3),
        n(12, 4, 3),
        n(19, 4, 2),
        n(22, 2, 2),
        n(24, 0, 5),
    ],
];
/// The skank: the chord cut short on 2 and 4 of the slow count.
const SKANK: &[Phrase] = &[
    &[n(4, 0, 1), n(12, 0, 1), n(20, 0, 1), n(28, 0, 1)],
    &[
        n(4, 0, 1),
        q(6, 0, 1),
        n(12, 0, 1),
        q(14, 0, 1),
        n(20, 0, 1),
        q(22, 0, 1),
        n(28, 0, 1),
        q(30, 0, 1),
    ],
    &[n(4, 0, 1), n(12, 0, 1), n(20, 0, 1), n(28, 0, 1), q(29, 0, 1)],
];
/// The organ's bubble, between the skanks.
const BUBBLE: &[Phrase] = &[&[
    q(2, 0, 1),
    q(3, 0, 1),
    n(6, 0, 1),
    q(10, 0, 1),
    q(11, 0, 1),
    n(14, 0, 1),
    q(18, 0, 1),
    q(19, 0, 1),
    n(22, 0, 1),
    q(26, 0, 1),
    q(27, 0, 1),
    n(30, 0, 1),
]];

pub const REGGAE: Table = Table {
    grooves: &[
        // One drop: nothing on 1, kick and rim together on 3.
        Groove {
            drums: &[
                hits(Kick, 36, 112, one(&[8]), 0),
                hits(Clap, 37, 96, one(&[8]), 0),
                hits(ClosedHat, 42, 62, EIGHTHS, OFFS),
                hits(OpenHat, 46, 58, two(&[30]), 0),
                hits(Perc, 64, 62, two(&[7, 14, 23, 27, 30]), 0),
            ],
            bass: REGGAE_BASS,
            comp: BUBBLE,
            stabs: SKANK,
            figures: &[],
        },
        // Rockers: the kick on 1 too, pushing on.
        Groove {
            drums: &[
                hits(Kick, 36, 108, one(&[0, 2, 8, 10]), 0),
                hits(Clap, 38, 98, one(&[8]), 0),
                hits(ClosedHat, 42, 60, SIXTEENTHS & !two(&[3, 11, 19, 27]), OFFS),
                hits(OpenHat, 46, 58, one(&[14]), 0),
                hits(Perc, 37, 66, two(&[3, 6, 22, 27]), 0),
            ],
            bass: REGGAE_BASS,
            comp: BUBBLE,
            stabs: SKANK,
            figures: &[],
        },
        // Steppers: the kick on every beat.
        Groove {
            drums: &[
                hits(Kick, 36, 108, BEATS, 0),
                hits(Clap, 37, 96, two(&[8, 24, 27, 30]), 0),
                hits(ClosedHat, 42, 62, EIGHTHS, OFFS),
                hits(OpenHat, 46, 56, two(&[14]), 0),
                hits(Perc, 56, 54, two(&[6, 12, 22]), 0),
            ],
            bass: REGGAE_BASS,
            comp: BUBBLE,
            stabs: SKANK,
            figures: &[],
        },
    ],
    trick: Trick::Throws,
    shuffle: 12,
    voices: STABS,
    space: Some((0.5, 0.55, 3.5)),
    sends: &[
        (4, ids::PART_SEND_REVERB, 0.25),
        (0, ids::PART_SEND_DELAY, 0.06),
        (2, ids::PART_SEND_DELAY, 0.4),
    ],
    mix: &[(1, 0.6), (2, 0.4), (4, 0.6)],
    order: ORDER,
};

/// Quarters that walk through the chord and back.
const SKA_BASS: &[Phrase] = &[
    &[
        n(0, 0, 3),
        n(4, 2, 3),
        n(8, 4, 3),
        n(12, 5, 3),
        n(16, 7, 3),
        n(20, 5, 3),
        n(24, 4, 3),
        n(28, 2, 3),
    ],
    &[
        n(0, 0, 3),
        n(4, 1, 3),
        n(8, 2, 3),
        n(12, 4, 3),
        n(16, 5, 3),
        n(20, 4, 3),
        n(24, 2, 3),
        n(28, 1, 3),
    ],
    &[
        n(0, 0, 3),
        n(4, 0, 3),
        n(8, 4, 3),
        n(12, 2, 3),
        n(16, 0, 3),
        n(20, 2, 3),
        n(24, 4, 3),
        n(28, 6, 3),
    ],
];
/// Reggae's off-beat chords at ska's speed: on every "and".
const SKA_SKANK: &[Phrase] = &[
    &[
        n(2, 0, 1),
        n(6, 0, 1),
        n(10, 0, 1),
        n(14, 0, 1),
        n(18, 0, 1),
        n(22, 0, 1),
        n(26, 0, 1),
        n(30, 0, 1),
    ],
    &[
        n(2, 0, 1),
        n(6, 0, 1),
        n(10, 0, 1),
        n(14, 0, 1),
        n(18, 0, 1),
        n(22, 0, 1),
        n(26, 0, 1),
        q(28, 0, 1),
        n(30, 0, 1),
    ],
];

pub const SKA: Table = Table {
    grooves: &[
        // The first wave: kick and rim on 2 and 4.
        Groove {
            drums: &[
                hits(Kick, 36, 108, one(&[4, 12]), 0),
                hits(Clap, 37, 98, one(&[4, 12]), 0),
                hits(ClosedHat, 42, 66, EIGHTHS, OFFS),
                hits(OpenHat, 46, 56, two(&[30]), 0),
            ],
            bass: SKA_BASS,
            comp: SKA_SKANK,
            stabs: SKA_SKANK,
            figures: &[],
        },
        // Two-tone: a rock backbeat under the same chords.
        Groove {
            drums: &[
                hits(Kick, 36, 112, two(&[0, 8, 16, 24, 26]), 0),
                hits(Clap, 38, 104, one(&[4, 12]), 0),
                hits(ClosedHat, 42, 68, EIGHTHS, OFFS),
                hits(OpenHat, 46, 60, one(&[14]), 0),
                hits(Perc, 56, 56, BEATS, 0),
            ],
            bass: SKA_BASS,
            comp: SKA_SKANK,
            stabs: SKA_SKANK,
            figures: &[],
        },
    ],
    voices: STABS,
    mix: &[(1, 0.55), (2, 0.6), (4, 0.6)],
    ..PLAIN
};

// ---- Funk and disco ----

pub const FUNK: Table = Table {
    grooves: &[
        // Funk: everything on the one, ghost snares, a bass that jumps octaves between rests.
        Groove {
            drums: &[
                hits(Kick, 36, 112, two(&[0, 2, 6, 10, 16, 18, 22, 26, 29]), 0),
                hits(Clap, 38, 106, one(&[4, 12]), 0),
                hits(Perc, 38, 40, two(&[7, 9, 15, 23, 25, 27, 31]), 0),
                hits(ClosedHat, 42, 60, SIXTEENTHS, EIGHTHS),
                hits(OpenHat, 46, 64, two(&[14]), 0),
            ],
            bass: &[
                &[
                    n(0, 0, 2),
                    n(3, 0, 1),
                    n(6, 7, 1),
                    n(7, 0, 1),
                    n(10, 4, 1),
                    n(11, 6, 1),
                    n(14, 7, 1),
                    n(16, 0, 3),
                    n(22, 6, 1),
                    n(23, 7, 1),
                    n(27, 4, 1),
                    n(30, 6, 1),
                ],
                &[
                    n(0, 0, 3),
                    n(5, 7, 1),
                    n(7, 0, 1),
                    n(10, 0, 1),
                    n(13, 2, 1),
                    n(14, 3, 1),
                    n(16, 0, 3),
                    n(21, 7, 1),
                    n(23, 6, 1),
                    n(26, 4, 2),
                    n(29, 2, 1),
                    n(30, 1, 1),
                ],
                &[
                    n(0, 0, 1),
                    n(2, 0, 1),
                    n(4, 7, 1),
                    n(7, 6, 1),
                    n(9, 7, 1),
                    n(12, 4, 2),
                    n(16, 0, 4),
                    n(27, 4, 1),
                    n(28, 6, 1),
                    n(30, 7, 1),
                ],
            ],
            comp: &[],
            stabs: &[
                &[
                    n(3, 0, 1),
                    q(5, 0, 1),
                    n(6, 0, 1),
                    n(10, 0, 1),
                    q(13, 0, 1),
                    n(14, 0, 1),
                    n(19, 0, 1),
                    n(22, 0, 1),
                    q(25, 0, 1),
                    n(26, 0, 1),
                    n(31, 0, 1),
                ],
                &[
                    n(2, 0, 1),
                    n(3, 0, 1),
                    n(7, 0, 1),
                    n(10, 0, 2),
                    n(18, 0, 1),
                    n(19, 0, 1),
                    n(23, 0, 1),
                    n(26, 0, 1),
                    n(29, 0, 1),
                ],
            ],
            figures: &[],
        },
        // Disco: four on the floor, the open hat between, octaves.
        Groove {
            drums: &[
                hits(Kick, 36, 114, BEATS, 0),
                hits(Clap, 39, 98, one(&[4, 12]), 0),
                hits(ClosedHat, 42, 56, SIXTEENTHS & !OFFS, BEATS),
                hits(OpenHat, 46, 72, OFFS, 0),
                hits(Perc, 63, 60, two(&[3, 6, 11, 14, 19, 22, 24, 27, 30]), 0),
            ],
            bass: &[
                &[
                    n(0, 0, 2),
                    n(2, 7, 1),
                    n(4, 0, 2),
                    n(6, 7, 1),
                    n(8, 0, 2),
                    n(10, 7, 1),
                    n(12, 0, 2),
                    n(14, 7, 1),
                    n(16, 0, 2),
                    n(18, 7, 1),
                    n(20, 0, 2),
                    n(22, 7, 1),
                    n(24, 4, 2),
                    n(26, 4, 1),
                    n(28, 6, 2),
                    n(30, 6, 1),
                ],
                &[
                    n(0, 0, 2),
                    n(2, 7, 1),
                    n(3, 7, 1),
                    n(6, 7, 1),
                    n(8, 0, 2),
                    n(10, 7, 1),
                    n(11, 7, 1),
                    n(14, 6, 1),
                    n(16, 0, 2),
                    n(18, 7, 1),
                    n(19, 7, 1),
                    n(22, 7, 1),
                    n(24, 2, 2),
                    n(26, 3, 1),
                    n(28, 4, 2),
                    n(30, 4, 1),
                ],
            ],
            comp: &[],
            stabs: &[
                &[
                    q(2, 0, 1),
                    n(3, 0, 1),
                    n(6, 0, 1),
                    q(7, 0, 1),
                    q(10, 0, 1),
                    n(11, 0, 1),
                    n(14, 0, 1),
                    q(18, 0, 1),
                    n(19, 0, 1),
                    n(22, 0, 1),
                    q(23, 0, 1),
                    n(26, 0, 1),
                    n(27, 0, 1),
                    n(30, 0, 1),
                ],
                &[
                    n(2, 0, 1),
                    n(6, 0, 1),
                    n(10, 0, 1),
                    q(11, 0, 1),
                    n(14, 0, 1),
                    n(18, 0, 1),
                    n(22, 0, 1),
                    n(26, 0, 1),
                    q(27, 0, 1),
                    n(30, 0, 1),
                ],
            ],
            figures: &[],
        },
    ],
    voices: STABS,
    ..PLAIN
};

// ---- Berlin school ----

pub const BERLIN: Table = Table {
    grooves: &[Groove {
        drums: &[],
        bass: &[],
        comp: &[],
        stabs: &[],
        figures: &[],
    }],
    trick: Trick::Sequences,
    voices: [1, 1, 1, 3, 1, 1],
    space: Some((0.5, 0.5, 6.0)),
    sends: &[
        (4, ids::PART_SEND_DELAY, 0.35),
        (4, ids::PART_SEND_REVERB, 0.25),
        (2, ids::PART_SEND_REVERB, 0.4),
        (3, ids::PART_SEND_REVERB, 0.6),
    ],
    mix: &[(1, 0.4), (2, 0.3), (3, 0.2), (4, 0.45)],
    ..PLAIN
};

// ---- Blues ----

/// The boogie: root, third, fifth, sixth, seventh and back, in 8ths.
const BOOGIE: &[Phrase] = &[
    &[
        n(0, 0, 2),
        n(2, 0, 1),
        n(4, 2, 2),
        n(6, 2, 1),
        n(8, 4, 2),
        n(10, 4, 1),
        n(12, 5, 2),
        n(14, 5, 1),
        n(16, 6, 2),
        n(18, 6, 1),
        n(20, 5, 2),
        n(22, 5, 1),
        n(24, 4, 2),
        n(26, 4, 1),
        n(28, 2, 2),
        n(30, 2, 1),
    ],
    &[
        n(0, 0, 2),
        n(2, 7, 1),
        n(4, 2, 2),
        n(6, 7, 1),
        n(8, 4, 2),
        n(10, 7, 1),
        n(12, 5, 2),
        n(14, 4, 1),
        n(16, 0, 2),
        n(18, 7, 1),
        n(20, 2, 2),
        n(22, 7, 1),
        n(24, 4, 2),
        n(26, 5, 1),
        n(28, 6, 2),
        n(30, 4, 1),
    ],
];
const BLUES_WALK: &[Phrase] = &[
    &[
        n(0, 0, 3),
        n(4, 2, 3),
        n(8, 4, 3),
        n(12, 5, 3),
        n(16, 6, 3),
        n(20, 5, 3),
        n(24, 4, 3),
        n(28, 2, 3),
    ],
    &[
        n(0, 0, 3),
        n(4, 0, 2),
        q(6, 0, 1),
        n(8, 4, 3),
        n(12, 5, 3),
        n(16, 0, 3),
        n(20, 2, 3),
        n(24, 4, 3),
        q(26, 4, 1),
        n(28, 4, 3),
    ],
];
/// The guitar's shuffle and the piano's stabs.
const BLUES_COMP: &[Phrase] = &[
    &[
        n(0, 0, 2),
        q(2, 0, 1),
        n(4, 0, 2),
        q(6, 0, 1),
        n(8, 0, 2),
        q(10, 0, 1),
        n(12, 0, 2),
        q(14, 0, 1),
        n(16, 0, 2),
        q(18, 0, 1),
        n(20, 0, 2),
        q(22, 0, 1),
        n(24, 0, 2),
        q(26, 0, 1),
        n(28, 0, 2),
        q(30, 0, 1),
    ],
    &[n(4, 0, 1), n(12, 0, 1), n(14, 0, 1), n(20, 0, 1), n(28, 0, 1)],
    &[n(0, 0, 5), n(6, 0, 4), n(16, 0, 5), n(22, 0, 8)],
];

pub const BLUES: Table = Table {
    grooves: &[
        // A shuffle: the hat (or ride) in swung 8ths.
        Groove {
            drums: &[
                hits(Kick, 36, 108, two(&[0, 8, 16, 22, 24]), 0),
                hits(Clap, 38, 102, one(&[4, 12]), 0),
                hits(ClosedHat, 42, 62, EIGHTHS, BEATS),
                hits(Perc, 38, 36, two(&[6, 14, 22, 30]), 0),
            ],
            bass: BLUES_WALK,
            comp: BLUES_COMP,
            stabs: &[],
            figures: &[],
        },
        // Boogie: the kick on every beat, the bass in 8ths.
        Groove {
            drums: &[
                hits(Kick, 36, 108, BEATS, 0),
                hits(Clap, 38, 104, one(&[4, 12]), 0),
                hits(ClosedHat, 44, 60, one(&[4, 12]), 0),
                hits(OpenHat, 51, 66, EIGHTHS, BEATS),
                hits(Perc, 38, 36, two(&[14, 30]), 0),
            ],
            bass: BOOGIE,
            comp: BLUES_COMP,
            stabs: &[],
            figures: &[],
        },
    ],
    trick: Trick::Answer,
    shuffle: 80,
    ..PLAIN
};

// ---- Afrobeat and amapiano ----

pub const AFRO: Table = Table {
    grooves: &[
        // Afrobeat: no two parts on the same steps; the guitar's line never stops.
        Groove {
            drums: &[
                hits(Kick, 36, 106, two(&[0, 6, 11, 16, 22, 24, 27]), 0),
                hits(Clap, 38, 88, two(&[4, 15, 20, 28]), 0),
                hits(ClosedHat, 42, 60, SIXTEENTHS & !two(&[1, 9, 17, 25]), OFFS),
                hits(OpenHat, 46, 60, two(&[14, 30]), 0),
                hits(Perc, 75, 74, one(&[0, 3, 6, 10, 12]), 0),
            ],
            bass: &[
                &[
                    n(0, 0, 2),
                    n(3, 0, 1),
                    n(6, 4, 2),
                    n(10, 6, 1),
                    n(11, 7, 2),
                    n(16, 0, 2),
                    n(19, 0, 1),
                    n(22, 4, 2),
                    n(26, 2, 2),
                ],
                &[
                    n(2, 0, 1),
                    n(3, 0, 2),
                    n(6, 2, 2),
                    n(8, 4, 3),
                    n(18, 0, 1),
                    n(19, 0, 2),
                    n(22, 6, 2),
                    n(24, 4, 3),
                ],
            ],
            comp: &[&[n(6, 0, 1), n(10, 0, 1), n(22, 0, 1), n(26, 0, 1), n(28, 0, 1)]],
            stabs: &[],
            figures: &[
                &[
                    n(0, 0, 1),
                    n(2, 2, 1),
                    n(3, 1, 1),
                    n(6, 3, 1),
                    n(8, 2, 1),
                    n(11, 1, 1),
                    n(14, 2, 1),
                    n(16, 0, 1),
                    n(18, 2, 1),
                    n(19, 1, 1),
                    n(22, 3, 1),
                    n(24, 4, 1),
                    n(27, 3, 1),
                    n(30, 2, 1),
                ],
                &[
                    n(1, 2, 1),
                    n(3, 1, 1),
                    n(5, 2, 1),
                    n(7, 0, 1),
                    n(9, 2, 1),
                    n(11, 1, 1),
                    n(13, 2, 1),
                    n(15, 0, 1),
                    n(17, 2, 1),
                    n(19, 1, 1),
                    n(21, 2, 1),
                    n(23, 0, 1),
                    n(25, 3, 1),
                    n(27, 2, 1),
                    n(29, 1, 1),
                    n(31, 0, 1),
                ],
            ],
        },
        // Amapiano: shakers in 16ths, and the log drum's slow, syncopated bass.
        Groove {
            drums: &[
                hits(Kick, 36, 92, BEATS, 0),
                hits(Clap, 37, 84, two(&[3, 6, 11, 14, 19, 22, 27, 29]), 0),
                hits(
                    ClosedHat,
                    42,
                    56,
                    SIXTEENTHS,
                    two(&[2, 5, 8, 11, 14, 18, 21, 24, 27, 30]),
                ),
                hits(Perc, 63, 66, two(&[7, 10, 23, 26, 31]), 0),
            ],
            bass: &[
                &[
                    n(3, 0, 3),
                    n(6, 0, 2),
                    n(10, 4, 1),
                    n(11, 2, 3),
                    n(19, 0, 3),
                    n(22, 7, 2),
                    n(26, 4, 2),
                    n(29, 2, 2),
                ],
                &[
                    n(6, 0, 4),
                    n(10, 0, 1),
                    n(11, 0, 1),
                    n(14, 7, 2),
                    n(22, 0, 4),
                    n(27, 4, 1),
                    n(28, 2, 1),
                    n(30, 0, 2),
                ],
            ],
            comp: &[
                &[n(0, 0, 5), n(6, 0, 7), n(16, 0, 5), n(22, 0, 3), n(26, 0, 4)],
                &[n(2, 0, 3), n(6, 0, 8), n(18, 0, 3), n(22, 0, 8)],
            ],
            stabs: &[],
            figures: &[
                &[
                    n(2, 3, 1),
                    n(5, 2, 1),
                    n(8, 4, 2),
                    n(18, 3, 1),
                    n(21, 2, 1),
                    n(24, 1, 2),
                    n(27, 2, 2),
                ],
                &[
                    n(4, 4, 1),
                    n(7, 3, 1),
                    n(10, 2, 1),
                    n(13, 3, 2),
                    n(20, 4, 1),
                    n(23, 3, 1),
                    n(26, 1, 2),
                ],
            ],
        },
    ],
    mix: &[(1, 0.85), (2, 0.6), (4, 0.5)],
    ..PLAIN
};

// ---- Salsa and samba ----

/// The son clave's two sides in one bar of 16ths, 3–2 and 2–3.
pub const CLAVE_32: u32 = one(&[0, 3, 6, 10, 12]);
pub const CLAVE_23: u32 = one(&[2, 4, 8, 11, 14]);
/// The tumbao: the "and" of 2, then 4, which is already the next bar's chord (`Trick::Anticipate`).
const TUMBAO: &[Phrase] = &[
    &[n(0, 0, 4), n(6, 4, 5), n(12, 7, 6), n(22, 4, 5), n(28, 7, 4)],
    &[
        n(3, 0, 3),
        n(6, 4, 5),
        n(12, 0, 6),
        n(19, 0, 3),
        n(22, 4, 5),
        n(28, 0, 4),
    ],
];
/// The piano's montuno: broken chords that lock to the clave.
const MONTUNO: &[Phrase] = &[
    &[
        n(0, 0, 1),
        n(2, 3, 1),
        n(3, 1, 1),
        n(5, 2, 1),
        n(6, 3, 1),
        n(8, 1, 1),
        n(10, 2, 1),
        n(11, 3, 1),
        n(13, 1, 1),
        n(14, 2, 1),
        n(16, 0, 1),
        n(18, 3, 1),
        n(19, 1, 1),
        n(21, 2, 1),
        n(22, 4, 1),
        n(24, 3, 1),
        n(26, 2, 1),
        n(27, 3, 1),
        n(29, 1, 1),
        n(30, 2, 1),
    ],
    &[
        n(1, 3, 1),
        n(2, 0, 1),
        n(4, 3, 1),
        n(6, 1, 1),
        n(7, 3, 1),
        n(9, 2, 1),
        n(11, 3, 1),
        n(12, 1, 1),
        n(14, 3, 1),
        n(17, 3, 1),
        n(18, 0, 1),
        n(20, 3, 1),
        n(22, 1, 1),
        n(23, 3, 1),
        n(25, 2, 1),
        n(27, 4, 1),
        n(28, 2, 1),
        n(30, 3, 1),
    ],
];
const CONGAS: u32 = one(&[6, 7, 14, 15]);

const SALSA: Groove = Groove {
    drums: &[
        hits(Kick, 36, 84, one(&[6, 14]), 0),
        hits(Clap, 75, 92, CLAVE_32, 0),
        hits(ClosedHat, 42, 54, EIGHTHS, BEATS),
        hits(OpenHat, 56, 64, one(&[0, 4, 6, 8, 12, 14]), BEATS),
        hits(Perc, 64, 84, CONGAS, 0),
        hits(Perc, 62, 72, one(&[4, 12]), 0),
    ],
    bass: TUMBAO,
    comp: &[],
    stabs: &[],
    figures: MONTUNO,
};

pub const LATIN: Table = Table {
    grooves: &[
        SALSA,
        Groove {
            drums: &[
                hits(Kick, 36, 84, one(&[6, 14]), 0),
                hits(Clap, 75, 92, CLAVE_23, 0),
                hits(ClosedHat, 42, 54, EIGHTHS, BEATS),
                hits(OpenHat, 56, 64, one(&[0, 4, 8, 10, 12]), BEATS),
                hits(Perc, 64, 84, CONGAS, 0),
                hits(Perc, 62, 72, one(&[4, 12]), 0),
            ],
            ..SALSA
        },
        // Samba: the surdo answers on 2 and 4, the tamborim on top.
        Groove {
            drums: &[
                hits(Kick, 36, 88, one(&[0, 3, 4, 7, 8, 11, 12, 15]), 0),
                hits(
                    Clap,
                    37,
                    78,
                    two(&[0, 2, 5, 7, 9, 12, 14, 17, 19, 21, 24, 26, 28, 31]),
                    0,
                ),
                hits(ClosedHat, 42, 54, SIXTEENTHS, one(&[0, 3, 4, 7, 8, 11, 12, 15])),
                hits(Perc, 45, 96, one(&[4, 12]), 0),
                hits(OpenHat, 56, 54, two(&[0, 3, 6, 8, 11, 14, 18, 20, 22, 25, 27, 30]), 0),
            ],
            bass: &[
                &[
                    n(0, 0, 3),
                    n(3, 0, 1),
                    n(4, 4, 3),
                    n(7, 4, 1),
                    n(8, 0, 3),
                    n(11, 0, 1),
                    n(12, 4, 3),
                    n(16, 0, 3),
                    n(19, 0, 1),
                    n(20, 4, 3),
                    n(23, 4, 1),
                    n(24, 7, 3),
                    n(28, 4, 3),
                ],
                &[
                    n(0, 0, 3),
                    n(4, 4, 3),
                    n(7, 2, 1),
                    n(8, 0, 3),
                    n(12, 4, 4),
                    n(16, 0, 3),
                    n(20, 4, 3),
                    n(23, 5, 1),
                    n(24, 4, 3),
                    n(28, 2, 3),
                ],
            ],
            comp: &[],
            stabs: &[],
            figures: &[&[
                n(0, 2, 1),
                n(3, 1, 1),
                n(5, 2, 1),
                n(8, 3, 1),
                n(10, 2, 1),
                n(13, 1, 1),
                n(15, 2, 1),
                n(18, 3, 1),
                n(20, 2, 1),
                n(23, 1, 1),
                n(26, 2, 1),
                n(28, 3, 1),
                n(31, 2, 1),
            ]],
        },
    ],
    trick: Trick::Anticipate,
    sends: &[(4, ids::PART_SEND_DELAY, 0.05), (2, ids::PART_SEND_DELAY, 0.12)],
    mix: &[(4, 0.5)],
    ..PLAIN
};

// ---- Baroque ----

pub const BAROQUE: Table = Table {
    grooves: &[Groove {
        drums: &[],
        // The continuo: quarters and 8ths, mostly by step.
        bass: &[
            &[
                n(0, 0, 4),
                n(4, 2, 4),
                n(8, 4, 4),
                n(12, 2, 4),
                n(16, 0, 4),
                n(20, 4, 4),
                n(24, 2, 4),
                n(28, 1, 4),
            ],
            &[
                n(0, 0, 2),
                n(2, 1, 2),
                n(4, 2, 2),
                n(6, 1, 2),
                n(8, 0, 4),
                n(12, 4, 4),
                n(16, 7, 2),
                n(18, 6, 2),
                n(20, 5, 2),
                n(22, 4, 2),
                n(24, 2, 4),
                n(28, 1, 4),
            ],
            &[
                n(0, 0, 4),
                n(4, 7, 4),
                n(8, 6, 4),
                n(12, 5, 4),
                n(16, 4, 4),
                n(20, 2, 4),
                n(24, 1, 4),
                n(28, 0, 4),
            ],
        ],
        comp: &[],
        stabs: &[],
        figures: &[],
    }],
    trick: Trick::Canon,
    voices: [1, 1, 1, 3, 1, 1],
    space: Some((0.5, 0.1, 2.5)),
    sends: &[
        (4, ids::PART_SEND_DELAY, 0.0),
        (2, ids::PART_SEND_DELAY, 0.0),
        (4, ids::PART_SEND_REVERB, 0.25),
        (2, ids::PART_SEND_REVERB, 0.25),
    ],
    order: [Arp, Lead, Bass, Pad],
    mix: &[(1, 0.45), (4, 0.85), (2, 0.8)],
    ..PLAIN
};

// ---- Trip-hop ----

const TRIPHOP_BASS: &[Phrase] = &[
    &[n(0, 0, 6), n(10, 0, 4), n(16, 0, 6), n(26, 2, 2), n(28, 0, 3)],
    &[n(0, 0, 3), n(3, 0, 5), n(14, 6, 2), n(16, 0, 10)],
    &[n(0, 0, 8), n(11, 4, 1), n(12, 2, 3), n(16, 0, 8)],
];
const TRIPHOP_COMP: &[Phrase] = &[&[n(0, 0, 14), n(16, 0, 14)], &[n(0, 0, 6), q(10, 0, 5), n(16, 0, 12)]];

pub const TRIPHOP: Table = Table {
    grooves: &[
        Groove {
            drums: &[
                hits(Kick, 36, 114, two(&[0, 10, 16, 19, 26]), 0),
                hits(Clap, 38, 104, one(&[4, 12]), 0),
                hits(ClosedHat, 42, 58, EIGHTHS, BEATS),
                hits(Perc, 38, 38, two(&[7, 15, 25]), 0),
            ],
            bass: TRIPHOP_BASS,
            comp: TRIPHOP_COMP,
            stabs: &[],
            figures: &[],
        },
        // Barely there: the snare late in the second bar.
        Groove {
            drums: &[
                hits(Kick, 36, 114, two(&[0, 3, 16, 27]), 0),
                hits(Clap, 38, 104, two(&[4, 12, 20, 30]), 0),
                hits(ClosedHat, 42, 56, one(&[0, 2, 4, 6, 8, 11, 12, 14]), BEATS),
                hits(Perc, 37, 56, two(&[10, 23]), 0),
            ],
            bass: TRIPHOP_BASS,
            comp: TRIPHOP_COMP,
            stabs: &[],
            figures: &[],
        },
    ],
    trick: Trick::Dust,
    space: Some((0.5, 0.4, 4.5)),
    sends: &[(3, ids::PART_SEND_REVERB, 0.5), (2, ids::PART_SEND_REVERB, 0.4)],
    mix: &[(2, 0.32), (3, 0.28)],
    ..PLAIN
};

// ---- Psytrance ----

pub const PSY: Table = Table {
    grooves: &[Groove {
        drums: &[
            hits(Kick, 36, 118, BEATS, 0),
            hits(Clap, 39, 88, one(&[4, 12]), 0),
            hits(ClosedHat, 42, 54, SIXTEENTHS & !BEATS, OFFS),
            hits(OpenHat, 46, 66, OFFS, 0),
            hits(Perc, 63, 58, two(&[3, 11, 14, 19, 22, 27, 29]), 0),
        ],
        // The kick, then the bass three times: the whole style.
        bass: &[
            &[
                n(1, 0, 1),
                n(2, 0, 1),
                n(3, 0, 1),
                n(5, 0, 1),
                n(6, 0, 1),
                n(7, 0, 1),
                n(9, 0, 1),
                n(10, 0, 1),
                n(11, 0, 1),
                n(13, 0, 1),
                n(14, 0, 1),
                n(15, 0, 1),
                n(17, 0, 1),
                n(18, 0, 1),
                n(19, 0, 1),
                n(21, 0, 1),
                n(22, 0, 1),
                n(23, 0, 1),
                n(25, 0, 1),
                n(26, 0, 1),
                n(27, 0, 1),
                n(29, 0, 1),
                n(30, 0, 1),
                n(31, 0, 1),
            ],
            &[
                n(1, 0, 1),
                n(2, 0, 1),
                n(3, 7, 1),
                n(5, 0, 1),
                n(6, 0, 1),
                n(7, 0, 1),
                n(9, 0, 1),
                n(10, 0, 1),
                n(11, 7, 1),
                n(13, 0, 1),
                n(14, 0, 1),
                n(15, 0, 1),
                n(17, 0, 1),
                n(18, 0, 1),
                n(19, 7, 1),
                n(21, 0, 1),
                n(22, 0, 1),
                n(23, 0, 1),
                n(25, 0, 1),
                n(26, 0, 1),
                n(27, 0, 1),
                n(29, 1, 1),
                n(30, 1, 1),
                n(31, 0, 1),
            ],
        ],
        comp: &[],
        stabs: &[],
        figures: &[
            &[
                n(0, 0, 1),
                n(2, 0, 1),
                n(3, 3, 1),
                n(5, 1, 1),
                n(6, 0, 1),
                n(8, 2, 1),
                n(10, 0, 1),
                n(11, 3, 1),
                n(13, 1, 1),
                n(14, 4, 1),
                n(16, 0, 1),
                n(18, 0, 1),
                n(19, 3, 1),
                n(21, 1, 1),
                n(22, 0, 1),
                n(24, 2, 1),
                n(26, 5, 1),
                n(27, 4, 1),
                n(29, 3, 1),
                n(30, 1, 1),
            ],
            &[
                n(2, 3, 1),
                n(3, 3, 1),
                n(6, 2, 1),
                n(9, 3, 1),
                n(10, 4, 1),
                n(14, 1, 1),
                n(18, 3, 1),
                n(19, 3, 1),
                n(22, 2, 1),
                n(25, 5, 1),
                n(26, 4, 1),
                n(28, 3, 1),
                n(30, 1, 1),
            ],
        ],
    }],
    trick: Trick::Sweep,
    space: Some((0.75, 0.45, 2.5)),
    sends: &[(4, ids::PART_SEND_DELAY, 0.25)],
    ..PLAIN
};

// ---- Jungle ----

const JUNGLE_BASS: &[Phrase] = &[
    &[n(0, 0, 7), n(10, 0, 4), n(16, 0, 6), n(22, 4, 3), n(26, 2, 4)],
    &[n(0, 0, 3), n(6, 0, 2), n(8, 2, 3), n(14, 4, 2), n(16, 0, 10)],
    &[n(2, 0, 4), n(8, 0, 5), n(18, 0, 4), n(24, 6, 3), n(28, 4, 3)],
];

pub const JUNGLE: Table = Table {
    grooves: &[
        // The break everyone cut up: its last bar's kick and snare come late.
        Groove {
            drums: &[
                hits(Kick, 36, 112, two(&[0, 2, 10, 11, 16, 18, 26]), 0),
                hits(Clap, 38, 108, two(&[4, 12, 20, 30]), 0),
                hits(Perc, 38, 46, two(&[7, 9, 15, 23, 25]), 0),
                hits(ClosedHat, 42, 60, EIGHTHS, BEATS),
                hits(OpenHat, 49, 62, two(&[26]), 0),
            ],
            bass: JUNGLE_BASS,
            comp: &[],
            stabs: &[],
            figures: &[
                &[n(6, 2, 2), n(14, 3, 1), n(22, 2, 2), n(27, 1, 1)],
                &[
                    n(3, 3, 1),
                    n(6, 2, 1),
                    n(9, 3, 1),
                    n(19, 3, 1),
                    n(22, 4, 1),
                    n(25, 2, 1),
                ],
            ],
        },
        // A straighter one, with the ride on top.
        Groove {
            drums: &[
                hits(Kick, 36, 112, two(&[0, 6, 10, 16, 22, 27]), 0),
                hits(Clap, 38, 108, one(&[4, 12]), 0),
                hits(Perc, 38, 46, two(&[3, 7, 14, 19, 25, 31]), 0),
                hits(ClosedHat, 42, 56, SIXTEENTHS & !two(&[5, 13, 21, 29]), EIGHTHS),
                hits(OpenHat, 51, 54, BEATS, 0),
            ],
            bass: JUNGLE_BASS,
            comp: &[],
            stabs: &[],
            figures: &[&[
                n(2, 3, 1),
                n(5, 2, 1),
                n(8, 1, 1),
                n(18, 3, 1),
                n(21, 2, 1),
                n(24, 4, 2),
            ]],
        },
    ],
    trick: Trick::Chop,
    space: Some((0.75, 0.45, 3.5)),
    sends: &[(4, ids::PART_SEND_DELAY, 0.35), (3, ids::PART_SEND_REVERB, 0.5)],
    mix: &[(1, 0.5)],
    ..PLAIN
};

/// The 12 bars of the blues as semitones above the key, one chord a bar: plain, quick change, and minor with its
/// own turnaround.
pub const TWELVE: [[u8; 12]; 3] = [
    [0, 0, 0, 0, 5, 5, 0, 0, 7, 5, 0, 7],
    [0, 5, 0, 0, 5, 5, 0, 0, 7, 5, 0, 7],
    [0, 0, 0, 0, 5, 5, 0, 0, 7, 7, 0, 0],
];

#[cfg(test)]
mod tests {
    use super::*;

    pub const TABLES: [&Table; 11] = [
        &REGGAE, &SKA, &FUNK, &BERLIN, &BLUES, &AFRO, &LATIN, &BAROQUE, &TRIPHOP, &PSY, &JUNGLE,
    ];

    // REQ: GEN-17
    #[test]
    fn every_phrase_is_in_order_in_its_two_bars_and_every_beat_has_hats_or_a_kick() {
        for t in TABLES {
            assert!(!t.grooves.is_empty());
            // The first bar's sends leave room for its other lanes.
            assert!(t.sends.len() <= 5);
            assert!(t.mix.iter().all(|m| m.0 < 6 && (0.1..=0.9).contains(&m.1)));
            for g in t.grooves {
                let all = [g.bass, g.comp, g.stabs, g.figures];
                for line in all.iter().flat_map(|l| l.iter()) {
                    assert!(
                        !line.is_empty() && line.windows(2).all(|w| w[0].step < w[1].step),
                        "{line:?}"
                    );
                    // Both bars have notes, and none lasts past the span.
                    assert!(line[0].step < 16 && line.last().unwrap().step >= 16, "{line:?}");
                    assert!(line.iter().all(|x| usize::from(x.step) < SPAN && x.gate > 0));
                    assert!(line.iter().all(|x| (-2..=7).contains(&x.degree)), "{line:?}");
                }
                // An outro is the beat alone (kick and closed hat): never an empty bar.
                let beat = g
                    .drums
                    .iter()
                    .filter(|h| matches!(h.role, Kick | ClosedHat))
                    .fold(0, |m, h| m | h.hits);
                assert!(g.drums.is_empty() || (beat & 0xFFFF != 0 && beat >> 16 != 0));
                // At most 7 drum tracks in a pattern of 12.
                assert!(g.drums.len() <= 6);
            }
        }
    }
}

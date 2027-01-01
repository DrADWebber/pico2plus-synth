// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Styles (SPEC §13.14, §13.15; REQ GEN-12, GEN-13, GEN-14): what the composer reads instead of fixed choices.
//! House, Techno, Electro, Trance, Drum & bass, Breakbeat, Dubstep, Synthwave, Italo disco / Hi-NRG and Acid; then
//! (PLAN M9.1–M9.5) Minimal, Ambient, Eurodance, 80s pop, Chiptune, Metal, Cutup and Jazz. New fields take neutral values
//! in the old rows, so their events don't change (pinned in `generative::tests::the_old_styles_keep_their_events`).

use crate::params::ParamId;
use crate::sid::patch::SidStyle;

use super::harmony::{AEOLIAN, ChordKind, DORIAN, LYDIAN, MAJOR, MIXOLYDIAN, Prog, Scale, p4};
use super::riff::RIFF_SCALES;
use super::style_grooves;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleId {
    House,
    Techno,
    Electro,
    Trance,
    DrumAndBass,
    Breakbeat,
    Dubstep,
    Synthwave,
    Italo,
    Acid,
    Minimal,
    Ambient,
    Eurodance,
    Pop80,
    Chiptune,
    Metal,
    Cutup,
    /// A piano-led small group (SPEC §13.15.9, PLAN M9.5): "Jazz (nice)" in menus.
    Jazz,
    /// Dub techno, UK garage (2-step) and lo-fi hip-hop (SPEC §13.15.10–12, PLAN M9.6; owner).
    DubTechno,
    Garage,
    LoFi,
    /// The styles that play from tables (SPEC §13.15.13, `groove.rs`).
    Reggae,
    Ska,
    Funk,
    Berlin,
    Blues,
    Afro,
    Latin,
    Baroque,
    TripHop,
    Psytrance,
    Jungle,
}

impl StyleId {
    pub const ALL: [StyleId; 32] = [
        StyleId::House,
        StyleId::Techno,
        StyleId::Electro,
        StyleId::Trance,
        StyleId::DrumAndBass,
        StyleId::Breakbeat,
        StyleId::Dubstep,
        StyleId::Synthwave,
        StyleId::Italo,
        StyleId::Acid,
        StyleId::Minimal,
        StyleId::Ambient,
        StyleId::Eurodance,
        StyleId::Pop80,
        StyleId::Chiptune,
        StyleId::Metal,
        StyleId::Cutup,
        StyleId::Jazz,
        StyleId::DubTechno,
        StyleId::Garage,
        StyleId::LoFi,
        StyleId::Reggae,
        StyleId::Ska,
        StyleId::Funk,
        StyleId::Berlin,
        StyleId::Blues,
        StyleId::Afro,
        StyleId::Latin,
        StyleId::Baroque,
        StyleId::TripHop,
        StyleId::Psytrance,
        StyleId::Jungle,
    ];

    /// The key in a track id (`st=…`).
    pub fn key(self) -> &'static str {
        match self {
            StyleId::House => "house",
            StyleId::Techno => "techno",
            StyleId::Electro => "electro",
            StyleId::Trance => "trance",
            StyleId::DrumAndBass => "dnb",
            StyleId::Breakbeat => "breakbeat",
            StyleId::Dubstep => "dubstep",
            StyleId::Synthwave => "synthwave",
            StyleId::Italo => "italo",
            StyleId::Acid => "acid",
            StyleId::Minimal => "minimal",
            StyleId::Ambient => "ambient",
            StyleId::Eurodance => "eurodance",
            StyleId::Pop80 => "pop80",
            StyleId::Chiptune => "chiptune",
            StyleId::Metal => "metal",
            StyleId::Cutup => "cutup",
            StyleId::Jazz => "jazz",
            StyleId::DubTechno => "dubtechno",
            StyleId::Garage => "garage",
            StyleId::LoFi => "lofi",
            StyleId::Reggae => "reggae",
            StyleId::Ska => "ska",
            StyleId::Funk => "funk",
            StyleId::Berlin => "berlin",
            StyleId::Blues => "blues",
            StyleId::Afro => "afro",
            StyleId::Latin => "latin",
            StyleId::Baroque => "baroque",
            StyleId::TripHop => "triphop",
            StyleId::Psytrance => "psytrance",
            StyleId::Jungle => "jungle",
        }
    }

    /// The style for a key; `None` for unknown styles and those not built yet.
    pub fn from_key(key: &str) -> Option<StyleId> {
        StyleId::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn style(self) -> &'static Style {
        match self {
            StyleId::House => &HOUSE,
            StyleId::Techno => &TECHNO,
            StyleId::Electro => &ELECTRO,
            StyleId::Trance => &TRANCE,
            StyleId::DrumAndBass => &DRUM_AND_BASS,
            StyleId::Breakbeat => &BREAKBEAT,
            StyleId::Dubstep => &DUBSTEP,
            StyleId::Synthwave => &SYNTHWAVE,
            StyleId::Italo => &ITALO,
            StyleId::Acid => &ACID,
            StyleId::Minimal => &MINIMAL,
            StyleId::Ambient => &AMBIENT,
            StyleId::Eurodance => &EURODANCE,
            StyleId::Pop80 => &POP80,
            StyleId::Chiptune => &CHIPTUNE,
            StyleId::Metal => &METAL,
            StyleId::Cutup => &CUTUP,
            StyleId::Jazz => &JAZZ,
            StyleId::DubTechno => &DUB_TECHNO,
            StyleId::Garage => &GARAGE,
            StyleId::LoFi => &LOFI,
            StyleId::Reggae => &style_grooves::REGGAE,
            StyleId::Ska => &style_grooves::SKA,
            StyleId::Funk => &style_grooves::FUNK,
            StyleId::Berlin => &style_grooves::BERLIN,
            StyleId::Blues => &style_grooves::BLUES,
            StyleId::Afro => &style_grooves::AFRO,
            StyleId::Latin => &style_grooves::LATIN,
            StyleId::Baroque => &style_grooves::BAROQUE,
            StyleId::TripHop => &style_grooves::TRIPHOP,
            StyleId::Psytrance => &style_grooves::PSY,
            StyleId::Jungle => &style_grooves::JUNGLE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BassIdiom {
    /// The chord root on the off-beat 8ths.
    OffBeatRoot,
    /// Every 16th that has no kick.
    Rolling16ths,
    /// 8ths, the chord root and its octave in turn (electro's sequenced bass).
    Octaves,
    /// Long notes: on the downbeat and the "and" of 3 (drum & bass sub or reese).
    Sub,
    /// Short notes with the kick, and a pickup on the last 8th (breakbeat).
    Syncopated,
    /// Long half-time notes on 1 and 3, the bass patch's LFO set per bar to a beat division (dubstep's wobble).
    Wobble,
    /// A 303-style line: one 16-step pattern per track (notes around the chord root, accents, slides through the
    /// patch's legato glide), its cutoff opening through each section.
    Acid,
    /// A ground bass (minimal): a repeating line through the chord cycle in quarters or 8ths, stepwise from each
    /// chord's root towards the next.
    Ground,
    /// The section's pedal tone held (ambient): one tied note, a new one only when the pedal changes.
    Drone,
    /// Repeated 8ths on the root, the octave on the last 8th (pop80).
    Pulse8,
    /// 16th octave jumps, root and octave in turn (chiptune: the SID patch sweeps the pulse width).
    PwOctaves,
    /// Metal (SPEC §13.15.5): the rhythm guitar's riff (`riff.rs`, played by the arp) and the bass on its roots an
    /// octave lower; the chords are power chords.
    Riff,
    /// Jazz (SPEC §13.15.9): a walking bass in quarter notes (`jazz::walk`), the two-feel in ballads and the first
    /// head's A sections, root–fifth in a bossa.
    Walking,
    /// Dub techno (SPEC §13.15.10): a deep sub, long notes (one of [`DUB_BASS`] per track), an octave under the
    /// others' bass (E1–D♯2).
    DubSub,
    /// UK garage (SPEC §13.15.11): a bouncy, syncopated sub line, one of [`GARAGE_BASS`] per track, its octave jumps
    /// on the line's up-steps; never on beat 3 (the skipped kick).
    Bounce,
    /// Lo-fi hip-hop (SPEC §13.15.12): the root with each kick, held to the next one, and now and then the fifth as a
    /// pickup on the last 8th.
    Boom,
    /// The style's table has the bass lines (`Style::table`).
    Table,
}

/// The kick's pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KickIdiom {
    /// Every beat.
    FourOnTheFloor,
    /// One of the syncopated 808 electro patterns ([`ELECTRO_KICKS`]), per track.
    Electro,
    /// A drum & bass two-step ([`TWO_STEP`]): kick on 1 and the "and" of 3, snare on 2 and 4.
    TwoStep,
    /// One of the break patterns ([`BREAKS`]), per track.
    Breaks,
    /// Half time ([`HALF_TIME`]): the snare on 3.
    HalfTime,
    /// A rock backbeat ([`ROCK`]): kick on 1 and 3 (and a push), snare on 2 and 4 (synthwave).
    Rock,
    /// No drums (minimal, ambient): part 1 silent, the roles kick … perc never play (SPEC §13.15.5).
    None,
    /// Ambient's soft pulse, by chance per track (40 %), else `None`: a kick on 1 at velocity 30–50 and 8th closed
    /// hats at 20–40, in Float sections only.
    Soft,
    /// A pop backbeat (pop80): a [`ROCK`] pattern with straight 8th hats, a big snare on 2 and 4 (gated: the kit's
    /// long snare cut short; font: the power kit and a reverb send), tom fills.
    Pop,
    /// Metal (SPEC §13.15.5): the kick on every 1/16 (verses: 8ths), the snare on 2 and 4, the open hat as the crash
    /// on a section's first beat; intros, bridges and outros a [`ROCK`] beat. A track at 160 BPM or more plays
    /// `Thrash` instead.
    DoubleKick,
    /// Kick and snare alternating 8ths (metal at 160 BPM or more, in its verses, choruses and solos).
    Thrash,
    /// Cutup: one of the [`BREAKS`] per track, cut into quarter-bar pieces, re-ordered per bar; a big gated snare.
    Chopped,
    /// Jazz (SPEC §13.15.9): the ride's spang-a-lang, the hat's foot on 2 and 4, feathered kick, ghost notes and
    /// comping accents on the snare. A ballad plays `Brushes`, a bossa `Bossa` (the track's variant).
    Ride,
    /// A brush kit's swirl on every beat and its tap on 2 and 4, softly (jazz ballads).
    Brushes,
    /// Straight 8ths on the hat, the cross-stick on the 3–2 bossa clave, the kick on 1 and the "and" of 2 (and of 4).
    Bossa,
    /// Dub techno (SPEC §13.15.10): four on the floor, the closed hat muted on the off-beat 8ths, a sparse rim (one of
    /// [`DUB_RIMS`] per track) for the backbeat; no fills.
    Dub,
    /// UK garage's 2-step (SPEC §13.15.11): one of [`GARAGE_BEATS`] per track: the kick on 1 and around the "and" of 3, beat 3
    /// skipped, the snare on 2 and 4, ghost snares; the hats shuffled by the swing.
    Garage,
    /// Lo-fi hip-hop's boom-bap (SPEC §13.15.12): one of [`BOOM_BAP`] per track, 8th hats with a 16th or two, the
    /// snare laid back and every hit a little loose (the composer's timing offsets).
    BoomBap,
    /// The style's table has the drum lines (`Style::table`).
    Table,
}

/// A template's form (SPEC §13.15.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Intro, build, drop, breakdown, groove, outro (templates A–D, SPEC §13.8).
    Club,
    /// Ambient's layers fading in and out over many bars (templates S and T).
    Drift,
    /// Verse, pre-chorus, chorus, bridge, solo (templates E–H): pop80, eurodance by chance.
    Song,
    /// Add, cycle, phase, thin (templates P and Q): minimal.
    Process,
    /// Groove, breakdown and drop pieces of 4 or 8 bars cut by stops (template R, drawn per track): cutup.
    CutUp,
    /// The jazz form (SPEC §13.15.9: the song form's jazz templates, drawn per track): intro, head, solo choruses,
    /// trading fours, head out, tag ending. Its own form so that the song form's rules (hook, verses, lift) stay
    /// pop's.
    Jazz,
    /// Loops without builds or drops (SPEC §13.15.10, §13.15.12: dub techno, lo-fi hip-hop): grooves that drift, a
    /// breakdown or two where the kick and bass leave, intro and outro. Templates U–X ([`LOOP_TEMPLATES`]), weighted
    /// by `Style::template_bonus`.
    ///
    /// [`LOOP_TEMPLATES`]: super::arrange::LOOP_TEMPLATES
    Loop,
    /// Twelve-bar choruses (SPEC §13.15.13): a turnaround, the tune, solos, a chorus without the kick, the tune, an outro.
    Blues,
}

/// A track's meter (SPEC §13.15.3). The clock still counts quarter notes; a 3/4 or 6/8 bar has 12 steps of 1/16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter {
    Four4,
    Three4,
    Six8,
}

impl Meter {
    /// 1/16 steps per bar.
    pub const fn steps(self) -> u8 {
        match self {
            Meter::Four4 => 16,
            Meter::Three4 | Meter::Six8 => 12,
        }
    }

    /// 1/16 steps per beat (the lights): quarters, or dotted quarters in 6/8.
    pub const fn beat_steps(self) -> u8 {
        match self {
            Meter::Four4 | Meter::Three4 => 4,
            Meter::Six8 => 6,
        }
    }

    /// The strong steps (bit i = step i): 0, 4, 8, 12 in 4/4; 0, 4, 8 in 3/4; 0, 6 in 6/8.
    pub const fn strong(self) -> u64 {
        match self {
            Meter::Four4 => 0x1111,
            Meter::Three4 => 0x111,
            Meter::Six8 => 1 | 1 << 6,
        }
    }

    /// The medium steps: 2, 6, 10, 14 in 4/4; 2, 6, 10 in 3/4; 3, 9 in 6/8.
    pub const fn medium(self) -> u64 {
        match self {
            Meter::Four4 => 0x4444,
            Meter::Three4 => 0x444,
            Meter::Six8 => 1 << 3 | 1 << 9,
        }
    }

    pub fn is_strong(self, step: usize) -> bool {
        step < 64 && self.strong() & (1 << step) != 0
    }

    /// A MIDI file's time signature (FF 58: numerator, denominator as a power of 2, MIDI clocks per click, 32nds per
    /// quarter).
    pub const fn time_signature(self) -> [u8; 4] {
        match self {
            Meter::Four4 => [4, 2, 24, 8],
            Meter::Three4 => [3, 2, 24, 8],
            Meter::Six8 => [6, 3, 24, 8],
        }
    }

    /// The key in a track id (`m=34`, `m=68`); 4/4 prints nothing.
    pub const fn key(self) -> Option<&'static str> {
        match self {
            Meter::Four4 => None,
            Meter::Three4 => Some("34"),
            Meter::Six8 => Some("68"),
        }
    }
}

/// A beat of 16ths (bit i = step i): kick, snare (the backbeat), and quiet ghost snares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    pub kick: u64,
    pub snare: u64,
    pub ghosts: u64,
}

const fn steps(list: &[u8]) -> u64 {
    let mut m = 0u64;
    let mut i = 0;
    while i < list.len() {
        m |= 1 << list[i];
        i += 1;
    }
    m
}

pub const TWO_STEP: [Beat; 2] = [
    Beat {
        kick: steps(&[0, 10]),
        snare: steps(&[4, 12]),
        ghosts: 0,
    },
    Beat {
        kick: steps(&[0, 10, 11]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7, 15]),
    },
];

/// Breaks after the classic records' patterns: Amen-like, funky, Think-like and a plain syncopated one.
pub const BREAKS: [Beat; 4] = [
    Beat {
        kick: steps(&[0, 2, 10, 11]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7, 9, 15]),
    },
    Beat {
        kick: steps(&[0, 3, 6, 10, 14]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7, 9]),
    },
    Beat {
        kick: steps(&[0, 6, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[2, 15]),
    },
    Beat {
        kick: steps(&[0, 3, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[14]),
    },
];

pub const ROCK: [Beat; 3] = [
    Beat {
        kick: steps(&[0, 8]),
        snare: steps(&[4, 12]),
        ghosts: 0,
    },
    Beat {
        kick: steps(&[0, 6, 8]),
        snare: steps(&[4, 12]),
        ghosts: 0,
    },
    Beat {
        kick: steps(&[0, 8, 10]),
        snare: steps(&[4, 12]),
        ghosts: 0,
    },
];

pub const HALF_TIME: [Beat; 2] = [
    Beat {
        kick: steps(&[0]),
        snare: steps(&[8]),
        ghosts: 0,
    },
    Beat {
        kick: steps(&[0, 3, 14]),
        snare: steps(&[8]),
        ghosts: steps(&[11]),
    },
];

/// Electro kick patterns (16ths, bit i = step i): the downbeat, then syncopation around the snare on 2 and 4.
pub const ELECTRO_KICKS: [u64; 4] = [
    1 | 1 << 6 | 1 << 10,
    1 | 1 << 3 | 1 << 8 | 1 << 11,
    1 | 1 << 7 | 1 << 10 | 1 << 13,
    1 | 1 << 6 | 1 << 9 | 1 << 14,
];

/// Dub techno's rim shots (the backbeat role, SPEC §13.15.10): sparse, one pattern per track.
pub const DUB_RIMS: [u64; 4] = [steps(&[12]), steps(&[7, 12]), steps(&[3, 10]), steps(&[6, 14])];

/// UK garage's 2-step beats (SPEC §13.15.11): the kick on 1 and around the "and" of 3, never on beat 3 (step 8); the
/// snare on 2 and 4; ghost snares.
pub const GARAGE_BEATS: [Beat; 4] = [
    Beat {
        kick: steps(&[0, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7, 15]),
    },
    Beat {
        kick: steps(&[0, 7, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[14]),
    },
    Beat {
        kick: steps(&[0, 11]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[6, 15]),
    },
    Beat {
        kick: steps(&[0, 3, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7, 14]),
    },
];

/// Lo-fi hip-hop's boom-bap beats (SPEC §13.15.12): the kick on 1 and the "and" of 3 (and a push), the snare on 2
/// and 4, ghost snares.
pub const BOOM_BAP: [Beat; 4] = [
    Beat {
        kick: steps(&[0, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[7]),
    },
    Beat {
        kick: steps(&[0, 7, 10]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[15]),
    },
    Beat {
        kick: steps(&[0, 3, 10, 11]),
        snare: steps(&[4, 12]),
        ghosts: steps(&[9, 15]),
    },
    Beat {
        kick: steps(&[0, 9, 10]),
        snare: steps(&[4, 12]),
        ghosts: 0,
    },
];

/// Dub techno's sub lines (SPEC §13.15.10): per 16th, the gate in steps (0 = rest). The root on 1 held through
/// most of the bar; on 1 and the "and" of 3; on the "and" of 1 and of 3 (the off-beat sub).
pub const DUB_BASS: [[u8; 16]; 3] = [
    [14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0],
    [0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0],
];

/// UK garage's bass lines (SPEC §13.15.11): the notes (bit i = 16th i) and those an octave up. Syncopated around
/// the 2-step's kick, never on beat 3 (step 8).
pub const GARAGE_BASS: [(u64, u64); 4] = [
    (steps(&[0, 3, 6, 10, 14]), steps(&[6, 14])),
    (steps(&[0, 2, 7, 10, 11]), steps(&[7])),
    (steps(&[0, 6, 9, 13]), steps(&[9])),
    (steps(&[0, 3, 7, 10, 13]), steps(&[3, 13])),
];

/// Ranges `(lo, hi)` the composer draws each drum parameter from: per instrument (kick, snare, clap, closed hat,
/// open hat, tom, perc; SPEC §13.4.3 order) per parameter (tune semitones, decay s, tone, snap, level, pan), and the
/// kick's drive.
#[derive(Clone, Copy, Debug)]
pub struct KitRanges {
    pub params: [[(f32, f32); 6]; 7],
    pub drive: (f32, f32),
}

impl KitRanges {
    /// The parameter id of instrument `i`, parameter `k` (SPEC §13.4.3: `600 + 6·i + k`).
    pub fn id(i: usize, k: usize) -> ParamId {
        ParamId(600 + 6 * i as u16 + k as u16)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    /// BPM, when the track id doesn't give a range.
    pub tempo: (u8, u8),
    /// ‰ (500 straight).
    pub swing: (u16, u16),
    /// Closed hats per bar (Euclidean hits out of 16).
    pub hat_hits: (u8, u8),
    /// Chance (%) that the pad plays a bar.
    pub pad_chance: u8,
    /// Darkness is at least this (Techno: 50, so its scales stay in the minor family).
    pub min_darkness: u8,
    pub bass: BassIdiom,
    pub kick: KickIdiom,
    /// Fills on the toms instead of the snare (electro).
    pub tom_fills: bool,
    /// Added to the arrangement templates' weights (A club, B short, C hypnotic, D long; SPEC §13.8).
    pub template_bonus: [u8; 4],
    /// Added to each role's energy threshold (`arrange::Role` order: kick, clap, closed hat, open hat, perc, bass,
    /// lead, pad, arp): negative plays the role more.
    pub role_shift: [i8; 9],
    /// Chord progressions in the minor family (8 bars, scale degrees, one chord per bar), and in the major family
    /// (empty: `harmony::MAJOR_PROGRESSIONS`). A track plays one, and its breakdowns and grooves often a second.
    pub progressions: &'static [Prog],
    pub major_progressions: &'static [Prog],
    /// The colours its chords take outside the drops (a section draws one; `ChordKind::fit` keeps them in tune).
    pub colours: &'static [ChordKind],
    /// G3 (SPEC §13.7), chances in %: a progression is generated instead of picked (plus chaos/4); a later 8-bar
    /// phrase swaps a chord for a related one; a groove, intro or breakdown holds each chord two bars; the last drop
    /// is lifted a semitone or a tone; a breakdown moves to the relative major; a build holds the bass on the root; a
    /// groove, intro or breakdown puts the chord tone nearest home in the bass. `stay` (0–100): how often generated
    /// chords repeat.
    pub generated: u8,
    pub stay: u8,
    pub substitute: u8,
    pub half_time: u8,
    pub lift: u8,
    pub relative: u8,
    pub pedal_bass: u8,
    pub inversions: u8,
    pub kit: KitRanges,
    /// Factory patch indexes (0-based) per role.
    pub bass_patches: &'static [u8],
    pub pad_patches: &'static [u8],
    pub lead_patches: &'static [u8],
    pub arp_patches: &'static [u8],
    /// A second bass idiom: each track takes one of the two (its own stream); `None`: always `bass`.
    pub bass_alt: Option<BassIdiom>,
    /// The form its templates come from (SPEC §13.15.4).
    pub form: Form,
    /// The modes it draws from (by darkness: the brighter half below 50); empty: `harmony::scale_for`.
    pub modes: &'static [Scale],
    /// Chance (%) per track of "free" time: notes off the grid with long, tied gates (ambient).
    pub free: u8,
    /// Triads and sus chords only (no sevenths, no power chords): minimal.
    pub plain_chords: bool,
    /// Arp and lead play figures (`figure.rs`), the pad a string pulse, the bass a ground (minimal).
    pub figures: bool,
    /// Velocity swells instead of drops: each section's expression rises 0.6 → 1.0 and falls to 0.7, no builds'
    /// sweeps or risers (minimal).
    pub swells: bool,
    /// The arp plays chord stabs (piano and organ, eurodance) instead of an arpeggio.
    pub stabs: bool,
    /// The meters a track id may ask for (`m=34`, `m=68`; SPEC §13.15.3): 4/4 always, the others only on request,
    /// never drawn by the plan (owner).
    pub meters: &'static [Meter],
    /// Chance (%) that a club-form style's track takes the song form instead (eurodance, PLAN M9.2), on its own
    /// stream: its club tracks stay as they were. The song templates' weights (E verse–chorus, F with pre-chorus,
    /// G short, H riff) for the song form.
    pub song: u8,
    pub song_templates: [u8; 4],
    /// The sound set the style is written for (SPEC §13.15.1): the menu and `synth-host gen` start there.
    pub first: SoundSet,
    /// General MIDI programs (0-based, as `factory_program`) per role for the font set (SPEC §13.15.1, §13.15.6):
    /// one per track, picked on its own stream (`Composer::program`). Empty: the engine patch's `factory_program`.
    pub gm: GmLists,
    /// SID patches per role for the SID set (SPEC §13.15.1, §13.16.3): `SidStyle::DEFAULT` takes the default lists.
    pub sid: &'static SidStyle,
    /// The pad plays its chord on every 8th (`ChordArp`: the SID set arpeggiates it at 50 Hz), and the arp sweeps an
    /// octave up through a fill bar (chiptune).
    pub chord_arp: bool,
    /// The lead's notes off the strong steps on the scale's pentatonic (chiptune).
    pub pentatonic: bool,
    /// A second beat: each track takes one of the two (its own stream); `None`: always `kick`.
    pub kick_alt: Option<KickIdiom>,
    /// Chromatic notes on weak steps only (SPEC §13.15.6, metal): the riff's ♭2 and ♭5, and the lead's chromatic
    /// approach notes.
    pub passing: bool,
    /// Every chord a seventh or a ninth (the track's kind drawn on its own stream; the colours keep to them): dub
    /// techno, garage, lo-fi (SPEC §13.15.10–12).
    pub extended: bool,
    /// The style plays its drums, bass, chords and figures from tables (SPEC §13.15.13).
    pub table: Option<&'static super::groove::Table>,
}

/// The sets of sounds the generator's notes can be played by (SPEC §13.15.1). A playback setting, not part of the
/// track id: the events are the same in every set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSet {
    Engines,
    Font,
    Sid,
}

/// A style's General MIDI lists per role (SPEC §13.15.1). `kit`: channel 10 programs (0 standard, 8 room, 16 power,
/// 24 electronic, 25 TR-808, 40 brush, 48 orchestra); empty = 0.
#[derive(Clone, Copy, Debug)]
pub struct GmLists {
    pub bass: &'static [u8],
    pub lead: &'static [u8],
    pub pad: &'static [u8],
    pub arp: &'static [u8],
    pub fx: &'static [u8],
    pub kit: &'static [u8],
}

impl GmLists {
    /// No lists: every role maps its engine patch (`factory_program`), as before M9.1.
    pub const NONE: GmLists = GmLists {
        bass: &[],
        lead: &[],
        pad: &[],
        arp: &[],
        fx: &[],
        kit: &[],
    };
}

pub const HOUSE: Style = Style {
    tempo: (120, 126),
    swing: (500, 560),
    hat_hits: (8, 12),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::OffBeatRoot,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: false,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    progressions: &[
        p4([0, 5, 2, 6]),
        p4([0, 6, 5, 6]),
        p4([0, 3, 4, 0]),
        p4([0, 5, 3, 6]),
        p4([0, 2, 3, 4]),
        p4([0, 3, 5, 4]),
        [0, 3, 0, 3, 0, 3, 5, 6],
        [5, 6, 0, 0, 5, 6, 0, 4],
        [3, 2, 0, 0, 3, 2, 6, 6],
        [0, 5, 3, 4, 0, 5, 6, 6],
    ],
    major_progressions: &[
        p4([0, 4, 5, 3]),
        p4([5, 3, 0, 4]),
        p4([0, 2, 3, 4]),
        [1, 4, 0, 5, 1, 4, 0, 0],
        [3, 4, 2, 5, 3, 4, 0, 0],
        p4([0, 5, 1, 4]),
        [0, 3, 1, 4, 0, 3, 4, 4],
        p4([3, 0, 4, 5]),
    ],
    colours: &[ChordKind::Seventh, ChordKind::Ninth, ChordKind::Add9, ChordKind::Sus2],
    generated: 20,
    stay: 20,
    substitute: 50,
    half_time: 30,
    lift: 0,
    relative: 30,
    pedal_bass: 40,
    inversions: 40,
    kit: KitRanges {
        params: [
            [
                (-2.0, 2.0),
                (0.30, 0.50),
                (0.4, 0.6),
                (0.2, 0.4),
                (0.75, 0.85),
                (0.0, 0.0),
            ],
            [
                (-2.0, 3.0),
                (0.15, 0.25),
                (0.4, 0.7),
                (0.4, 0.7),
                (0.60, 0.75),
                (0.0, 0.0),
            ],
            [
                (-2.0, 2.0),
                (0.20, 0.40),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.65, 0.80),
                (-0.1, 0.1),
            ],
            [
                (-3.0, 3.0),
                (0.04, 0.08),
                (0.4, 0.7),
                (0.2, 0.5),
                (0.45, 0.60),
                (0.1, 0.3),
            ],
            [
                (-3.0, 3.0),
                (0.30, 0.60),
                (0.4, 0.7),
                (0.2, 0.5),
                (0.40, 0.55),
                (-0.3, -0.1),
            ],
            [
                (-5.0, 5.0),
                (0.25, 0.45),
                (0.3, 0.6),
                (0.2, 0.4),
                (0.60, 0.75),
                (-0.3, 0.3),
            ],
            [
                (-7.0, 7.0),
                (0.08, 0.20),
                (0.2, 0.8),
                (0.3, 0.7),
                (0.50, 0.65),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.1, 0.35),
    },
    bass_patches: &[0, 10, 18, 24, 26, 28],
    pad_patches: &[2, 5, 14, 17, 29, 31],
    lead_patches: &[1, 6, 15, 16, 20],
    arp_patches: &[3, 21, 27, 30],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39, 33],
        lead: &[81, 80, 87, 5],
        pad: &[89, 88, 90, 48],
        arp: &[5, 4, 11, 0],
        fx: &[122],
        kit: &[24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

pub const TECHNO: Style = Style {
    tempo: (126, 134),
    swing: (500, 500),
    hat_hits: (10, 14),
    pad_chance: 30,
    min_darkness: 50,
    bass: BassIdiom::Rolling16ths,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: false,
    template_bonus: [0, 0, 4, 0],
    role_shift: [0; 9],
    progressions: &[
        p4([0, 0, 0, 0]),
        p4([0, 0, 5, 6]),
        p4([0, 3, 0, 3]),
        p4([0, 0, 1, 0]),
        p4([0, 6, 0, 6]),
        [0, 0, 0, 0, 5, 5, 5, 5],
        [0, 0, 0, 0, 3, 3, 4, 4],
        [0, 0, 0, 0, 0, 0, 1, 1],
        [0, 0, 3, 3, 0, 0, 5, 5],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus2, ChordKind::Sus4],
    generated: 10,
    stay: 60,
    substitute: 20,
    half_time: 20,
    lift: 0,
    relative: 0,
    pedal_bass: 60,
    inversions: 10,
    kit: KitRanges {
        params: [
            [
                (-4.0, 0.0),
                (0.50, 0.80),
                (0.5, 0.8),
                (0.1, 0.3),
                (0.80, 0.90),
                (0.0, 0.0),
            ],
            [
                (-3.0, 1.0),
                (0.12, 0.20),
                (0.2, 0.5),
                (0.5, 0.8),
                (0.55, 0.70),
                (0.0, 0.0),
            ],
            [
                (-3.0, 1.0),
                (0.25, 0.50),
                (0.2, 0.5),
                (0.3, 0.6),
                (0.60, 0.75),
                (-0.1, 0.1),
            ],
            [
                (-4.0, 0.0),
                (0.02, 0.05),
                (0.1, 0.4),
                (0.3, 0.6),
                (0.40, 0.55),
                (0.0, 0.2),
            ],
            [
                (-4.0, 0.0),
                (0.20, 0.45),
                (0.1, 0.4),
                (0.3, 0.6),
                (0.35, 0.50),
                (-0.2, 0.0),
            ],
            [
                (-7.0, 2.0),
                (0.30, 0.60),
                (0.2, 0.5),
                (0.1, 0.3),
                (0.55, 0.70),
                (-0.4, 0.4),
            ],
            [
                (-9.0, 5.0),
                (0.05, 0.15),
                (0.4, 1.0),
                (0.4, 0.9),
                (0.45, 0.60),
                (-0.5, 0.5),
            ],
        ],
        drive: (0.4, 0.8),
    },
    bass_patches: &[24, 26, 28, 0],
    pad_patches: &[17, 31, 23],
    lead_patches: &[20, 16, 6],
    arp_patches: &[30, 27, 3],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 80, 84],
        pad: &[95, 94, 92, 89],
        arp: &[80, 81, 98],
        fx: &[122],
        kit: &[24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Electro (SPEC §13.14), after the owner's reference: 80s Street Sounds Electro, *Crucial Electro* above all.
/// 100–125 BPM, near straight; the TR-808: a long, low, clean kick in syncopated patterns, clap and snare on 2 and 4,
/// tom fills, the cowbell under the kick and bass; a sequenced octave bass; minor riffs; brass and string stabs and
/// simple robotic leads. Short tracks, sparse pads.
pub const ELECTRO: Style = Style {
    tempo: (100, 125),
    swing: (500, 560),
    hat_hits: (8, 12),
    pad_chance: 40,
    min_darkness: 50,
    bass: BassIdiom::Octaves,
    kick: KickIdiom::Electro,
    tom_fills: true,
    template_bonus: [0, 4, 0, 0],
    // The 808 beat from the first bar (kick and clap earlier), the cowbell much more. Pads are sparse by
    // `pad_chance`, not by a threshold (that emptied breakdowns).
    role_shift: [-15, -30, 0, 0, -20, 0, 0, 0, 0],
    progressions: &[
        p4([0, 0, 3, 0]),
        p4([0, 6, 5, 6]),
        p4([0, 3, 6, 5]),
        p4([0, 0, 5, 6]),
        p4([0, 6, 0, 4]),
        p4([0, 3, 0, 6]),
        [0, 0, 0, 0, 3, 3, 4, 4],
        [0, 0, 6, 6, 5, 5, 6, 6],
        [0, 0, 0, 3, 0, 0, 6, 5],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus4, ChordKind::Seventh],
    generated: 15,
    stay: 40,
    substitute: 30,
    half_time: 20,
    lift: 0,
    relative: 0,
    pedal_bass: 40,
    inversions: 20,
    kit: KitRanges {
        params: [
            // Kick: the 808 boom (low, long, little click).
            [
                (-5.0, -1.0),
                (0.55, 0.95),
                (0.2, 0.4),
                (0.05, 0.25),
                (0.85, 0.95),
                (0.0, 0.0),
            ],
            // Snare: 808, bright with a short tail.
            [
                (-1.0, 3.0),
                (0.12, 0.22),
                (0.5, 0.8),
                (0.5, 0.8),
                (0.60, 0.75),
                (0.0, 0.0),
            ],
            // Clap: the 808 clap.
            [
                (-1.0, 2.0),
                (0.20, 0.35),
                (0.5, 0.8),
                (0.4, 0.7),
                (0.65, 0.80),
                (-0.1, 0.1),
            ],
            // Closed hat: crisp, back in the mix.
            [
                (-1.0, 2.0),
                (0.03, 0.06),
                (0.6, 0.9),
                (0.3, 0.6),
                (0.30, 0.42),
                (0.1, 0.3),
            ],
            [
                (-1.0, 2.0),
                (0.25, 0.45),
                (0.6, 0.9),
                (0.3, 0.6),
                (0.28, 0.40),
                (-0.3, -0.1),
            ],
            // Toms: the 808's round, tuned toms.
            [
                (-3.0, 4.0),
                (0.30, 0.50),
                (0.2, 0.5),
                (0.1, 0.3),
                (0.60, 0.75),
                (-0.4, 0.4),
            ],
            // Perc: the 808 cowbell (high, short, under the kick and bass).
            [
                (4.0, 9.0),
                (0.08, 0.16),
                (0.6, 0.9),
                (0.4, 0.7),
                (0.30, 0.42),
                (0.1, 0.3),
            ],
        ],
        // Clean.
        drive: (0.0, 0.15),
    },
    // Sequenced synth bass (no acid).
    bass_patches: &[0, 10, 18],
    pad_patches: &[5, 14, 22],
    // Brass stabs first, then simple leads.
    lead_patches: &[11, 4, 15, 6],
    arp_patches: &[27, 3, 9],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39, 87],
        lead: &[80, 81, 62],
        pad: &[50, 90, 61],
        arp: &[62, 61, 80],
        fx: &[122],
        kit: &[25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Trance (SPEC §13.14): 136–140 BPM, straight, four on the floor with the open hat on every off-beat, a rolling
/// bass, minor epic progressions, arps and supersaw pads; long tracks with builds and breakdowns.
pub const TRANCE: Style = Style {
    tempo: (136, 140),
    swing: (500, 500),
    hat_hits: (10, 12),
    pad_chance: 100,
    min_darkness: 40,
    bass: BassIdiom::Rolling16ths,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: false,
    template_bonus: [2, 0, 0, 3],
    // The off-beat open hat whenever the beat plays; arps and pads more.
    role_shift: [0, 0, 0, -30, 0, 0, 0, -10, -25],
    progressions: &[
        p4([0, 5, 2, 6]),
        p4([0, 5, 3, 4]),
        p4([0, 3, 5, 6]),
        p4([5, 3, 0, 4]),
        p4([0, 6, 5, 6]),
        p4([0, 2, 6, 3]),
        [0, 5, 2, 6, 0, 5, 3, 4],
        [5, 6, 0, 0, 5, 6, 4, 4],
        [3, 0, 6, 5, 3, 0, 4, 4],
        [0, 4, 5, 3, 0, 4, 5, 6],
    ],
    major_progressions: &[
        p4([0, 4, 5, 3]),
        p4([5, 3, 0, 4]),
        [0, 5, 3, 4, 0, 5, 3, 3],
        p4([3, 4, 5, 5]),
        [5, 3, 0, 4, 5, 3, 4, 4],
        p4([0, 2, 5, 3]),
    ],
    colours: &[ChordKind::Sus2, ChordKind::Sus4, ChordKind::Add9, ChordKind::Triad],
    generated: 25,
    stay: 15,
    substitute: 50,
    half_time: 30,
    lift: 40,
    relative: 40,
    pedal_bass: 50,
    inversions: 30,
    kit: KitRanges {
        params: [
            // Kick: clean.
            [
                (-2.0, 1.0),
                (0.35, 0.55),
                (0.4, 0.6),
                (0.2, 0.4),
                (0.80, 0.90),
                (0.0, 0.0),
            ],
            [
                (-1.0, 2.0),
                (0.15, 0.25),
                (0.4, 0.7),
                (0.4, 0.7),
                (0.55, 0.70),
                (0.0, 0.0),
            ],
            [
                (-1.0, 2.0),
                (0.25, 0.45),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.60, 0.75),
                (-0.1, 0.1),
            ],
            [
                (-2.0, 2.0),
                (0.03, 0.06),
                (0.5, 0.8),
                (0.2, 0.5),
                (0.40, 0.55),
                (0.1, 0.3),
            ],
            // Open hat: long.
            [
                (-2.0, 2.0),
                (0.45, 0.80),
                (0.5, 0.8),
                (0.2, 0.5),
                (0.40, 0.55),
                (-0.2, 0.0),
            ],
            [
                (-5.0, 5.0),
                (0.25, 0.45),
                (0.3, 0.6),
                (0.2, 0.4),
                (0.55, 0.70),
                (-0.3, 0.3),
            ],
            [
                (-5.0, 5.0),
                (0.08, 0.20),
                (0.3, 0.8),
                (0.3, 0.7),
                (0.45, 0.60),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.1, 0.3),
    },
    bass_patches: &[0, 18, 28],
    // Supersaw first.
    pad_patches: &[25, 31, 5],
    lead_patches: &[25, 16, 1],
    arp_patches: &[30, 27, 3],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 80, 90],
        pad: &[90, 89, 91, 94, 48],
        arp: &[81, 80, 98, 46],
        fx: &[122],
        kit: &[24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Drum & bass (SPEC §13.14): 170–176 BPM, straight, the two-step, a tight kick and a cracking snare, long sub or
/// reese bass notes, minor, pads.
pub const DRUM_AND_BASS: Style = Style {
    tempo: (170, 176),
    swing: (500, 500),
    hat_hits: (8, 12),
    pad_chance: 100,
    min_darkness: 50,
    bass: BassIdiom::Sub,
    kick: KickIdiom::TwoStep,
    tom_fills: false,
    template_bonus: [3, 0, 0, 0],
    // Fewer arps (the breaks are busy enough).
    role_shift: [0, 0, 0, 0, 0, 0, 0, 0, 15],
    progressions: &[
        p4([0, 0, 5, 6]),
        p4([0, 5, 3, 4]),
        p4([0, 3, 0, 6]),
        p4([0, 6, 5, 3]),
        p4([0, 2, 5, 6]),
        p4([0, 6, 3, 5]),
        [0, 0, 0, 0, 5, 5, 6, 6],
        [0, 0, 3, 3, 5, 5, 4, 4],
        [3, 3, 0, 0, 5, 5, 6, 6],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Seventh, ChordKind::Ninth, ChordKind::Sus2],
    generated: 25,
    stay: 25,
    substitute: 50,
    half_time: 30,
    lift: 0,
    relative: 20,
    pedal_bass: 40,
    inversions: 40,
    kit: KitRanges {
        params: [
            // Kick: tight.
            [
                (0.0, 3.0),
                (0.18, 0.30),
                (0.5, 0.7),
                (0.3, 0.5),
                (0.80, 0.90),
                (0.0, 0.0),
            ],
            // Snare: cracking.
            [
                (0.0, 4.0),
                (0.15, 0.25),
                (0.6, 0.9),
                (0.7, 1.0),
                (0.75, 0.88),
                (0.0, 0.0),
            ],
            [
                (-1.0, 2.0),
                (0.20, 0.35),
                (0.5, 0.8),
                (0.4, 0.7),
                (0.60, 0.75),
                (-0.1, 0.1),
            ],
            [
                (0.0, 3.0),
                (0.03, 0.05),
                (0.6, 0.9),
                (0.3, 0.6),
                (0.40, 0.52),
                (0.1, 0.3),
            ],
            [
                (0.0, 3.0),
                (0.20, 0.35),
                (0.6, 0.9),
                (0.3, 0.6),
                (0.35, 0.48),
                (-0.3, -0.1),
            ],
            [
                (-3.0, 5.0),
                (0.20, 0.35),
                (0.3, 0.6),
                (0.2, 0.4),
                (0.55, 0.70),
                (-0.4, 0.4),
            ],
            [
                (-5.0, 7.0),
                (0.06, 0.15),
                (0.4, 0.9),
                (0.4, 0.8),
                (0.40, 0.55),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.1, 0.3),
    },
    // Reese first, then subs.
    bass_patches: &[26, 0, 28],
    pad_patches: &[17, 31, 29],
    lead_patches: &[16, 1, 9],
    arp_patches: &[30, 27],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39, 33],
        lead: &[81, 80, 85],
        pad: &[89, 92, 95, 48],
        arp: &[11, 98, 5],
        fx: &[122],
        kit: &[24, 0],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Breakbeat (SPEC §13.14): 125–135 BPM, a little swing, broken beats from the break library with ghost snares, a
/// syncopated bass, minor, a crunchy kit.
pub const BREAKBEAT: Style = Style {
    tempo: (125, 135),
    swing: (520, 580),
    hat_hits: (8, 12),
    pad_chance: 70,
    min_darkness: 50,
    bass: BassIdiom::Syncopated,
    kick: KickIdiom::Breaks,
    tom_fills: false,
    template_bonus: [2, 2, 0, 0],
    // More percussion.
    role_shift: [0, 0, 0, 0, -10, 0, 0, 0, 0],
    progressions: &[
        p4([0, 3, 0, 6]),
        p4([0, 5, 6, 0]),
        p4([0, 0, 3, 4]),
        p4([0, 6, 3, 5]),
        p4([0, 3, 6, 6]),
        p4([0, 4, 0, 3]),
        [0, 0, 6, 6, 3, 3, 4, 4],
        [0, 0, 0, 0, 5, 6, 0, 0],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Seventh, ChordKind::Sus4, ChordKind::Triad],
    generated: 20,
    stay: 30,
    substitute: 40,
    half_time: 20,
    lift: 0,
    relative: 20,
    pedal_bass: 40,
    inversions: 30,
    kit: KitRanges {
        params: [
            [
                (-2.0, 2.0),
                (0.25, 0.45),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.80, 0.90),
                (0.0, 0.0),
            ],
            // Snare: crunchy.
            [
                (-2.0, 2.0),
                (0.15, 0.28),
                (0.3, 0.6),
                (0.5, 0.8),
                (0.70, 0.85),
                (0.0, 0.0),
            ],
            [
                (-2.0, 2.0),
                (0.20, 0.35),
                (0.4, 0.7),
                (0.4, 0.7),
                (0.60, 0.75),
                (-0.1, 0.1),
            ],
            [
                (-2.0, 2.0),
                (0.04, 0.08),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.42, 0.55),
                (0.1, 0.3),
            ],
            [
                (-2.0, 2.0),
                (0.25, 0.45),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.38, 0.50),
                (-0.3, -0.1),
            ],
            [
                (-4.0, 4.0),
                (0.25, 0.40),
                (0.3, 0.6),
                (0.2, 0.4),
                (0.55, 0.70),
                (-0.4, 0.4),
            ],
            [
                (-5.0, 7.0),
                (0.08, 0.18),
                (0.3, 0.8),
                (0.3, 0.7),
                (0.45, 0.60),
                (-0.4, 0.4),
            ],
        ],
        // Crunchy.
        drive: (0.4, 0.7),
    },
    bass_patches: &[10, 18, 0],
    pad_patches: &[5, 2, 14],
    lead_patches: &[6, 15, 11],
    arp_patches: &[3, 27],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39, 36],
        lead: &[81, 84, 80],
        pad: &[89, 50, 90],
        arp: &[5, 17, 11],
        fx: &[122],
        kit: &[24, 25, 0],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Dubstep (SPEC §13.14): 138–142 BPM, half time with the snare on 3, a huge kick and a big snare, the wobble bass
/// (factory 021 Growl: its LFO moves the wavetable; the composer sets its rate per bar to quarters, 8ths, 8th
/// triplets or 16ths), minor or phrygian; short tracks, few arps.
pub const DUBSTEP: Style = Style {
    tempo: (138, 142),
    swing: (500, 500),
    hat_hits: (4, 8),
    pad_chance: 60,
    min_darkness: 75,
    bass: BassIdiom::Wobble,
    kick: KickIdiom::HalfTime,
    tom_fills: false,
    template_bonus: [0, 3, 0, 0],
    // Few arps; the lead less.
    role_shift: [0, 0, 0, 0, 0, 0, 10, 0, 30],
    progressions: &[
        p4([0, 0, 1, 0]),
        p4([0, 5, 0, 1]),
        p4([0, 0, 6, 5]),
        p4([0, 3, 1, 0]),
        p4([0, 5, 1, 0]),
        p4([0, 3, 0, 1]),
        [0, 0, 0, 0, 1, 1, 0, 0],
        [0, 0, 5, 5, 1, 1, 0, 0],
        [0, 0, 0, 1, 0, 0, 6, 5],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus2, ChordKind::Power],
    generated: 15,
    stay: 50,
    substitute: 30,
    half_time: 30,
    lift: 0,
    relative: 0,
    pedal_bass: 60,
    inversions: 10,
    kit: KitRanges {
        params: [
            // Kick: huge.
            [
                (-5.0, -2.0),
                (0.60, 1.00),
                (0.3, 0.6),
                (0.2, 0.5),
                (0.85, 0.95),
                (0.0, 0.0),
            ],
            // Snare: big.
            [
                (-3.0, 1.0),
                (0.30, 0.50),
                (0.4, 0.7),
                (0.5, 0.8),
                (0.80, 0.92),
                (0.0, 0.0),
            ],
            [
                (-3.0, 1.0),
                (0.30, 0.50),
                (0.4, 0.7),
                (0.4, 0.7),
                (0.65, 0.80),
                (-0.1, 0.1),
            ],
            [
                (-2.0, 2.0),
                (0.03, 0.06),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.38, 0.50),
                (0.1, 0.3),
            ],
            [
                (-2.0, 2.0),
                (0.30, 0.50),
                (0.4, 0.7),
                (0.3, 0.6),
                (0.35, 0.48),
                (-0.3, -0.1),
            ],
            [
                (-6.0, 2.0),
                (0.35, 0.60),
                (0.2, 0.5),
                (0.2, 0.4),
                (0.60, 0.75),
                (-0.4, 0.4),
            ],
            [
                (-7.0, 5.0),
                (0.10, 0.25),
                (0.3, 0.8),
                (0.3, 0.7),
                (0.45, 0.60),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.3, 0.6),
    },
    // The growl: its LFO is the wobble.
    bass_patches: &[20],
    pad_patches: &[31, 17, 23],
    lead_patches: &[16, 6, 20],
    arp_patches: &[30],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39, 87],
        lead: &[81, 84, 80],
        pad: &[95, 92, 89],
        arp: &[80, 98],
        fx: &[122],
        kit: &[24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Synthwave / Outrun (PLAN M7.14): 80–118 BPM, straight, a rock backbeat with a big gated-style snare, the octave
/// bass, arps everywhere, supersaw pads and brass.
pub const SYNTHWAVE: Style = Style {
    tempo: (80, 118),
    swing: (500, 500),
    hat_hits: (8, 8),
    pad_chance: 100,
    min_darkness: 25,
    bass: BassIdiom::Octaves,
    kick: KickIdiom::Rock,
    tom_fills: true,
    template_bonus: [2, 0, 0, 0],
    // The beat from the start; arps much more.
    role_shift: [-15, -30, 0, 0, 0, 0, 0, 0, -25],
    progressions: &[
        p4([0, 5, 2, 6]),
        p4([0, 3, 5, 4]),
        p4([5, 3, 0, 4]),
        p4([0, 6, 5, 4]),
        p4([0, 2, 5, 6]),
        p4([3, 4, 0, 0]),
        [0, 5, 3, 4, 0, 5, 6, 6],
        [5, 6, 0, 0, 5, 6, 4, 4],
        [0, 6, 5, 6, 0, 6, 3, 4],
    ],
    major_progressions: &[
        p4([0, 4, 5, 3]),
        p4([5, 3, 0, 4]),
        p4([0, 3, 5, 4]),
        p4([0, 5, 3, 4]),
        [3, 4, 2, 5, 3, 4, 0, 0],
        [0, 4, 5, 2, 3, 0, 3, 4],
    ],
    colours: &[ChordKind::Add9, ChordKind::Seventh, ChordKind::Sus2, ChordKind::Sus4],
    generated: 25,
    stay: 15,
    substitute: 50,
    half_time: 30,
    lift: 30,
    relative: 40,
    pedal_bass: 40,
    inversions: 40,
    kit: KitRanges {
        params: [
            [
                (-3.0, 0.0),
                (0.35, 0.55),
                (0.3, 0.5),
                (0.2, 0.4),
                (0.85, 0.95),
                (0.0, 0.0),
            ],
            // Snare: big, a long body cut short (gated).
            [
                (-3.0, 0.0),
                (0.30, 0.45),
                (0.3, 0.5),
                (0.6, 0.9),
                (0.80, 0.92),
                (0.0, 0.0),
            ],
            [
                (-2.0, 1.0),
                (0.25, 0.40),
                (0.4, 0.7),
                (0.4, 0.7),
                (0.60, 0.75),
                (-0.1, 0.1),
            ],
            [
                (-1.0, 2.0),
                (0.04, 0.07),
                (0.5, 0.8),
                (0.3, 0.6),
                (0.40, 0.52),
                (0.1, 0.3),
            ],
            [
                (-1.0, 2.0),
                (0.25, 0.45),
                (0.5, 0.8),
                (0.3, 0.6),
                (0.35, 0.48),
                (-0.3, -0.1),
            ],
            // Toms: big, for the fills.
            [
                (-5.0, 2.0),
                (0.35, 0.60),
                (0.2, 0.5),
                (0.1, 0.3),
                (0.65, 0.80),
                (-0.4, 0.4),
            ],
            [
                (-5.0, 7.0),
                (0.08, 0.18),
                (0.3, 0.8),
                (0.3, 0.7),
                (0.40, 0.55),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.0, 0.2),
    },
    bass_patches: &[0, 10, 18],
    pad_patches: &[25, 5, 2],
    // Brass and a sync lead.
    lead_patches: &[4, 11, 6, 25],
    arp_patches: &[30, 3, 27],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 80, 62],
        pad: &[90, 89, 50],
        arp: &[81, 5, 80],
        fx: &[122],
        kit: &[16, 24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Italo disco / Hi-NRG (PLAN M7.14): 120–135 BPM, straight, four on the floor with claps and the off-beat open hat,
/// the octave bass, arps, bright pads and leads.
pub const ITALO: Style = Style {
    tempo: (120, 135),
    swing: (500, 500),
    hat_hits: (8, 12),
    pad_chance: 80,
    min_darkness: 25,
    bass: BassIdiom::Octaves,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: true,
    template_bonus: [0, 3, 0, 0],
    // The beat and claps from the start; the open hat and arps more.
    role_shift: [-15, -25, 0, -25, 0, 0, 0, 0, -20],
    progressions: &[
        p4([0, 5, 3, 4]),
        p4([0, 3, 6, 5]),
        p4([5, 3, 0, 4]),
        p4([0, 6, 3, 4]),
        p4([0, 2, 3, 4]),
        p4([0, 3, 4, 6]),
        [0, 5, 3, 4, 0, 5, 6, 6],
        [0, 6, 5, 6, 3, 4, 0, 0],
        [3, 4, 0, 5, 3, 4, 0, 0],
    ],
    major_progressions: &[
        p4([0, 4, 5, 3]),
        p4([0, 5, 3, 4]),
        p4([3, 4, 0, 5]),
        p4([5, 3, 0, 4]),
        [0, 4, 5, 2, 3, 0, 3, 4],
        p4([0, 2, 3, 4]),
    ],
    colours: &[ChordKind::Triad, ChordKind::Seventh, ChordKind::Add9],
    generated: 20,
    stay: 15,
    substitute: 40,
    half_time: 20,
    lift: 40,
    relative: 30,
    pedal_bass: 30,
    inversions: 30,
    kit: KitRanges {
        params: [
            [
                (-2.0, 1.0),
                (0.30, 0.45),
                (0.4, 0.6),
                (0.3, 0.5),
                (0.82, 0.92),
                (0.0, 0.0),
            ],
            [
                (-1.0, 2.0),
                (0.15, 0.25),
                (0.4, 0.7),
                (0.5, 0.8),
                (0.60, 0.75),
                (0.0, 0.0),
            ],
            // Clap: bright, up front.
            [
                (-1.0, 2.0),
                (0.20, 0.35),
                (0.5, 0.8),
                (0.4, 0.7),
                (0.70, 0.82),
                (-0.1, 0.1),
            ],
            [
                (-1.0, 2.0),
                (0.03, 0.06),
                (0.5, 0.8),
                (0.3, 0.6),
                (0.40, 0.52),
                (0.1, 0.3),
            ],
            [
                (-1.0, 2.0),
                (0.20, 0.35),
                (0.5, 0.8),
                (0.3, 0.6),
                (0.38, 0.50),
                (-0.3, -0.1),
            ],
            // Toms: syn-toms for the fills.
            [
                (-2.0, 6.0),
                (0.25, 0.45),
                (0.4, 0.7),
                (0.2, 0.4),
                (0.60, 0.75),
                (-0.4, 0.4),
            ],
            [
                (-5.0, 7.0),
                (0.08, 0.18),
                (0.3, 0.8),
                (0.3, 0.7),
                (0.40, 0.55),
                (-0.4, 0.4),
            ],
        ],
        drive: (0.0, 0.2),
    },
    bass_patches: &[10, 0, 18],
    pad_patches: &[25, 2, 14],
    lead_patches: &[15, 16, 4],
    arp_patches: &[30, 27, 3],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[80, 81, 87],
        pad: &[90, 89, 50],
        arp: &[5, 81, 80],
        fx: &[122],
        kit: &[24, 25],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Acid house / techno (PLAN M7.14): 122–135 BPM, four on the floor, a 303-style line on factory 025 (accents,
/// slides), its filter opening through each section; sparse pads.
pub const ACID: Style = Style {
    tempo: (122, 135),
    swing: (500, 540),
    hat_hits: (10, 14),
    pad_chance: 40,
    min_darkness: 50,
    bass: BassIdiom::Acid,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: false,
    template_bonus: [0, 0, 3, 0],
    // The bass line early (it is the track), the lead less.
    role_shift: [0, 0, 0, 0, 0, -15, 10, 0, 0],
    progressions: &[
        p4([0, 0, 0, 0]),
        p4([0, 0, 3, 0]),
        p4([0, 5, 0, 6]),
        p4([0, 0, 6, 0]),
        p4([0, 0, 0, 6]),
        p4([0, 3, 0, 0]),
        [0, 0, 0, 0, 3, 3, 0, 0],
        [0, 0, 0, 0, 0, 0, 5, 6],
        [0, 0, 6, 6, 0, 0, 3, 3],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Sus2, ChordKind::Sus4, ChordKind::Triad],
    generated: 10,
    stay: 60,
    substitute: 20,
    half_time: 20,
    lift: 0,
    relative: 0,
    pedal_bass: 50,
    inversions: 10,
    kit: KitRanges {
        params: [
            [
                (-3.0, 0.0),
                (0.35, 0.60),
                (0.4, 0.7),
                (0.2, 0.4),
                (0.82, 0.92),
                (0.0, 0.0),
            ],
            [
                (-2.0, 1.0),
                (0.12, 0.20),
                (0.3, 0.6),
                (0.5, 0.8),
                (0.55, 0.70),
                (0.0, 0.0),
            ],
            [
                (-2.0, 1.0),
                (0.20, 0.40),
                (0.3, 0.6),
                (0.3, 0.6),
                (0.62, 0.76),
                (-0.1, 0.1),
            ],
            [
                (-3.0, 1.0),
                (0.02, 0.05),
                (0.3, 0.6),
                (0.3, 0.6),
                (0.42, 0.55),
                (0.0, 0.2),
            ],
            [
                (-3.0, 1.0),
                (0.20, 0.40),
                (0.3, 0.6),
                (0.3, 0.6),
                (0.36, 0.48),
                (-0.2, 0.0),
            ],
            [
                (-6.0, 2.0),
                (0.30, 0.50),
                (0.2, 0.5),
                (0.1, 0.3),
                (0.55, 0.70),
                (-0.4, 0.4),
            ],
            [
                (-7.0, 5.0),
                (0.06, 0.15),
                (0.4, 1.0),
                (0.4, 0.9),
                (0.45, 0.60),
                (-0.5, 0.5),
            ],
        ],
        drive: (0.3, 0.6),
    },
    // The acid bass only.
    bass_patches: &[24],
    pad_patches: &[17, 31, 23],
    lead_patches: &[16, 20, 6],
    arp_patches: &[30, 27],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 87],
        lead: &[81, 80],
        pad: &[95, 89, 92],
        arp: &[80, 81],
        fx: &[122],
        kit: &[25, 24],
    },
    sid: &SidStyle::DEFAULT,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Minimal (SPEC §13.15.6), process music after the owner's references (Nyman, Glass, Reich): no drums; broken-chord
/// figures on the arp and the lead that grow by addition, a string pulse on the pad, a ground bass, chord cycles of
/// 2–4 chords in triads and sus chords, velocity swells instead of drops. The process form (templates P and Q, PLAN
/// M9.2); 3/4 and 6/8 on request (`m=34`, `m=68`). Written for a SoundFont (pianos, strings, reeds).
const MINIMAL_SID: SidStyle = SidStyle {
    bass: &[1],
    lead: &[8],
    pad: &[14],
    arp: &[9],
    kit: 0,
};

pub const MINIMAL: Style = Style {
    tempo: (96, 144),
    swing: (500, 500),
    hat_hits: (0, 0),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::Ground,
    kick: KickIdiom::None,
    tom_fills: false,
    // The process templates (P arch, Q cycle) alike.
    template_bonus: [0; 4],
    // The figures early: the arp and the lead play more, the bass a little more.
    role_shift: [0, 0, 0, 0, 0, -10, -20, 0, -25],
    // Cycles of 2–4 chords: i–VI–III–VII, i–iv, the Andalusian i–VII–VI–V …; major: a Pachelbel-like one, I–V–vi–IV.
    progressions: &[
        p4([0, 5, 2, 6]),
        [0, 0, 3, 3, 0, 0, 3, 3],
        p4([0, 6, 5, 6]),
        p4([0, 3, 0, 3]),
        p4([0, 5, 3, 4]),
        [0, 0, 5, 5, 2, 2, 6, 6],
        p4([0, 6, 5, 4]),
        [0, 3, 0, 3, 0, 5, 6, 6],
    ],
    major_progressions: &[
        [0, 4, 5, 2, 3, 0, 3, 4],
        p4([0, 4, 5, 3]),
        [0, 0, 3, 3, 0, 0, 4, 4],
        p4([0, 3, 4, 3]),
        p4([0, 5, 3, 4]),
        [0, 0, 4, 4, 5, 5, 3, 3],
    ],
    colours: &[ChordKind::Triad, ChordKind::Sus2, ChordKind::Sus4],
    generated: 0,
    stay: 0,
    substitute: 0,
    half_time: 0,
    lift: 0,
    relative: 20,
    pedal_bass: 0,
    inversions: 0,
    kit: HOUSE.kit,
    bass_patches: &[28, 0],
    pad_patches: &[5, 22, 11],
    lead_patches: &[8, 27],
    arp_patches: &[27, 9, 21],
    bass_alt: None,
    form: Form::Process,
    meters: &[Meter::Four4, Meter::Three4, Meter::Six8],
    song: 0,
    song_templates: [0; 4],
    modes: &[MAJOR, DORIAN, AEOLIAN],
    free: 0,
    plain_chords: true,
    figures: true,
    swells: true,
    stabs: false,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[42, 32, 70, 67],
        lead: &[0, 65, 64, 73, 71],
        pad: &[48, 49, 44, 61, 60, 52],
        arp: &[0, 12, 11, 6, 45],
        fx: &[47],
        kit: &[],
    },
    sid: &MINIMAL_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Ambient (SPEC §13.15.4, §13.15.6): the drift form (layers fading in and out over many bars), a drone on the
/// section's pedal tone, modal harmony (lydian, dorian, mixolydian, aeolian) with sus and add9 chords changing every
/// 4–8 bars, short pentatonic fragments on the lead, a soft pulse or none, sometimes free time; reverb- and
/// delay-heavy. 60–90 BPM. Written for a SoundFont (pads, bells, atmospheres).
const AMBIENT_SID: SidStyle = SidStyle {
    bass: &[19],
    lead: &[7],
    pad: &[16],
    arp: &[13],
    kit: 0,
};

pub const AMBIENT: Style = Style {
    tempo: (60, 90),
    swing: (500, 500),
    hat_hits: (8, 8),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::Drone,
    kick: KickIdiom::Soft,
    tom_fills: false,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    // The drift form sways between the pedal's chord and one of these (degrees above the pedal), SPEC §13.15.4.
    progressions: &[
        p4([0, 3, 0, 3]),
        p4([0, 5, 0, 5]),
        p4([0, 6, 0, 6]),
        p4([0, 2, 0, 2]),
        [0, 0, 0, 0, 3, 3, 3, 3],
        [0, 0, 0, 0, 5, 5, 5, 5],
        [0, 0, 0, 0, 6, 6, 6, 6],
        p4([0, 3, 5, 3]),
    ],
    major_progressions: &[
        p4([0, 1, 0, 1]),
        p4([0, 3, 0, 3]),
        p4([0, 4, 0, 4]),
        p4([0, 5, 0, 5]),
        [0, 0, 0, 0, 1, 1, 1, 1],
        [0, 0, 0, 0, 3, 3, 3, 3],
    ],
    colours: &[ChordKind::Sus2, ChordKind::Sus4, ChordKind::Add9, ChordKind::Triad],
    generated: 0,
    stay: 0,
    substitute: 0,
    half_time: 0,
    lift: 0,
    relative: 0,
    pedal_bass: 0,
    inversions: 0,
    kit: HOUSE.kit,
    bass_patches: &[28, 2],
    pad_patches: &[31, 29, 14, 17],
    lead_patches: &[9, 27],
    arp_patches: &[23, 30],
    bass_alt: None,
    form: Form::Drift,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[LYDIAN, MIXOLYDIAN, DORIAN, AEOLIAN],
    free: 40,
    plain_chords: true,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[89, 92, 19, 49],
        lead: &[8, 11, 98, 10, 75],
        pad: &[88, 89, 91, 92, 94, 95, 52],
        arp: &[99, 102, 96, 46],
        fx: &[122, 121, 119, 122, 121, 119, 123],
        kit: &[0, 25],
    },
    sid: &AMBIENT_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Eurodance (SPEC §13.15.6): 130–142 BPM, four on the floor with the clap on 2 and 4 and the open hat on the
/// off-beats, an off-beat or octave bass, minor progressions (i–VI–III–VII, i–VI–VII), piano and organ stabs on the
/// arp, saw and polysynth hooks; now and then a song (the song form, 30 %). Written for the engines.
const EURODANCE_SID: SidStyle = SidStyle {
    bass: &[0],
    lead: &[4],
    pad: &[11],
    arp: &[10],
    kit: 0,
};

pub const EURODANCE: Style = Style {
    tempo: (130, 142),
    swing: (500, 500),
    hat_hits: (8, 12),
    pad_chance: 80,
    min_darkness: 50,
    bass: BassIdiom::OffBeatRoot,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: false,
    template_bonus: [2, 3, 0, 0],
    // The off-beat open hat and the stabs early, the clap with the kick.
    role_shift: [0, -10, 0, -25, 0, 0, -5, 0, -15],
    progressions: &[
        p4([0, 5, 2, 6]),
        p4([0, 5, 6, 6]),
        [0, 0, 5, 5, 6, 6, 6, 6],
        [0, 5, 2, 6, 0, 5, 6, 6],
        p4([0, 5, 6, 4]),
        p4([0, 6, 5, 6]),
        [0, 5, 2, 6, 0, 5, 6, 4],
        p4([0, 2, 5, 6]),
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus4, ChordKind::Add9],
    generated: 10,
    stay: 20,
    substitute: 30,
    half_time: 20,
    lift: 60,
    relative: 20,
    pedal_bass: 30,
    inversions: 20,
    kit: ITALO.kit,
    bass_patches: &[0, 18, 24],
    pad_patches: &[25, 2],
    lead_patches: &[1, 15, 16],
    arp_patches: &[21, 19, 8],
    bass_alt: Some(BassIdiom::Octaves),
    form: Form::Club,
    meters: &[Meter::Four4],
    // Now and then a song (PLAN M9.2): verse–chorus, the pre-chorus one or the short one.
    song: 30,
    song_templates: [3, 2, 2, 0],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: true,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[81, 80, 90],
        pad: &[90, 89, 48],
        arp: &[1, 0, 17],
        fx: &[55],
        kit: &[24, 25],
    },
    sid: &EURODANCE_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// 80s pop (SPEC §13.15.6, PLAN M9.2): the song form (verse, pre-chorus, chorus, bridge, solo) with a lead in place of
/// a singer (sax, saw lead, synth brass) and one hook per song; 100–124 BPM, a pop backbeat with a big gated snare
/// and tom fills, an 8th-note pulse bass, DX electric piano keys as chord stabs, I–V–vi–IV and vi–IV–I–V with
/// sevenths and add9 colours, the last chorus often lifted. Written for a SoundFont (the power kit).
const POP80_SID: SidStyle = SidStyle {
    bass: &[0],
    lead: &[4],
    pad: &[14],
    arp: &[10],
    kit: 0,
};

pub const POP80: Style = Style {
    tempo: (100, 124),
    swing: (500, 540),
    hat_hits: (8, 8),
    pad_chance: 90,
    min_darkness: 0,
    bass: BassIdiom::Pulse8,
    kick: KickIdiom::Pop,
    tom_fills: true,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    progressions: &[
        p4([0, 5, 2, 6]),
        p4([0, 5, 6, 4]),
        p4([5, 3, 0, 4]),
        p4([0, 3, 4, 3]),
        [0, 5, 3, 4, 0, 5, 6, 6],
        p4([0, 6, 5, 6]),
        p4([5, 3, 0, 6]),
        [0, 3, 5, 4, 0, 3, 6, 6],
    ],
    // I–V–vi–IV, vi–IV–I–V, I–vi–IV–V, IV–V–iii–vi …
    major_progressions: &[
        p4([0, 4, 5, 3]),
        p4([5, 3, 0, 4]),
        p4([0, 5, 3, 4]),
        p4([3, 4, 2, 5]),
        [0, 4, 5, 3, 0, 4, 3, 4],
        [3, 0, 4, 5, 3, 0, 4, 4],
    ],
    colours: &[ChordKind::Seventh, ChordKind::Add9, ChordKind::Sus4, ChordKind::Triad],
    generated: 10,
    stay: 10,
    substitute: 30,
    half_time: 30,
    lift: 60,
    relative: 20,
    pedal_bass: 0,
    inversions: 30,
    // Synthwave's: a big snare, a long body cut short (gated), big toms for the fills.
    kit: SYNTHWAVE.kit,
    bass_patches: &[18, 0, 10],
    pad_patches: &[2, 25, 5],
    lead_patches: &[1, 6, 4],
    arp_patches: &[21, 8, 11],
    bass_alt: Some(BassIdiom::Octaves),
    form: Form::Song,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [3, 3, 2, 1],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: true,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[38, 39, 33, 36],
        lead: &[65, 66, 81, 62, 22],
        pad: &[89, 90, 50],
        arp: &[5, 4, 0, 62],
        fx: &[55],
        kit: &[16, 24],
    },
    sid: &POP80_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

const CHIPTUNE_SID: SidStyle = SidStyle {
    bass: &[0],
    lead: &[4],
    pad: &[11, 12],
    arp: &[11, 9],
    kit: 0,
};

/// Chiptune (SPEC §13.15.6, §13.16.6; PLAN M9.3): a C64 tune, written for the SID set. 120–160 BPM, four on the floor
/// or a rock beat (all on one SID voice), a `PwOctaves` bass, a lead with delayed vibrato and pentatonic notes off
/// the beat, chords as fast arpeggios instead of pads (`ChordArp`), arps sweeping an octave in fills; major or
/// minor; the club form, and the song form in 40 % of tracks. In the font and engine sets it plays square and saw
/// sounds.
pub const CHIPTUNE: Style = Style {
    tempo: (120, 160),
    swing: (500, 500),
    hat_hits: (8, 12),
    pad_chance: 90,
    min_darkness: 0,
    bass: BassIdiom::PwOctaves,
    kick: KickIdiom::FourOnTheFloor,
    tom_fills: true,
    template_bonus: [2, 3, 0, 0],
    // The arp and the chords early.
    role_shift: [0, 0, 0, 0, 0, 0, 0, -10, -15],
    progressions: EURODANCE.progressions,
    major_progressions: ITALO.major_progressions,
    colours: &[ChordKind::Triad, ChordKind::Sus4],
    generated: 15,
    stay: 20,
    substitute: 30,
    half_time: 20,
    lift: 50,
    relative: 30,
    pedal_bass: 20,
    inversions: 0,
    kit: ITALO.kit,
    bass_patches: &[18],
    pad_patches: &[30],
    lead_patches: &[15, 30],
    arp_patches: &[30],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    // Club tracks, and songs (verse–chorus, with pre-chorus, short) in 40 % (PLAN M9.2's optional templates).
    song: 40,
    song_templates: [3, 2, 2, 0],
    modes: &[],
    free: 0,
    plain_chords: true,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Sid,
    gm: GmLists {
        bass: &[38, 80],
        lead: &[80, 81],
        pad: &[80, 81],
        arp: &[80, 81],
        fx: &[],
        kit: &[24, 25],
    },
    sid: &CHIPTUNE_SID,
    chord_arp: true,
    pentatonic: true,
    kick_alt: Some(KickIdiom::Rock),
    passing: false,
    extended: false,
    table: None,
};

const METAL_SID: SidStyle = SidStyle {
    bass: &[20],
    lead: &[6],
    pad: &[14],
    arp: &[23],
    kit: 0,
};

/// Metal (SPEC §13.15.6, PLAN M9.4; experimental): 96–200 BPM, the riff form (template H), `DoubleKick` (at 160 BPM or
/// more `Thrash`) with rock intros and bridges, the rhythm guitar's riff on the arp (palm-muted root, accented power
/// chords, ♭2 and ♭5 passing on weak steps) and the bass under it; power chords in aeolian, phrygian or harmonic
/// minor; the pad rare ("symphonic"). Written for a SoundFont (distortion guitars, pick bass, the power kit).
pub const METAL: Style = Style {
    tempo: (96, 200),
    swing: (500, 500),
    hat_hits: (8, 8),
    pad_chance: 25,
    // Always minor: the modes below, whatever the mood's darkness.
    min_darkness: 50,
    bass: BassIdiom::Riff,
    kick: KickIdiom::DoubleKick,
    tom_fills: true,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    // i–VI–VII, i–i–VI–VII, i–iv–VI–V, i–VI–iv–V, a pedal, i–VI, and 8-bar phrases of them.
    progressions: &[
        p4([0, 5, 6, 0]),
        p4([0, 0, 5, 6]),
        p4([0, 3, 5, 4]),
        p4([0, 5, 3, 4]),
        [0, 0, 0, 0, 5, 5, 6, 6],
        [0; 8],
        p4([0, 0, 5, 5]),
        [0, 5, 6, 0, 0, 5, 3, 4],
        [0, 3, 0, 5, 0, 3, 4, 4],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Power, ChordKind::Sus4],
    generated: 10,
    stay: 30,
    substitute: 20,
    half_time: 30,
    lift: 30,
    relative: 0,
    pedal_bass: 30,
    inversions: 0,
    // A big gated snare and toms (synthwave's), a driven kick.
    kit: KitRanges {
        params: SYNTHWAVE.kit.params,
        drive: (0.4, 0.8),
    },
    bass_patches: &[0, 26],
    pad_patches: &[2, 5],
    lead_patches: &[6, 1],
    arp_patches: &[4, 6],
    bass_alt: None,
    form: Form::Song,
    meters: &[Meter::Four4],
    song: 0,
    // Template H, the riff song.
    song_templates: [0, 0, 0, 1],
    // The riff scales in both halves (`Style::modes` splits them by darkness): all three at any darkness.
    modes: &[
        RIFF_SCALES[0],
        RIFF_SCALES[1],
        RIFF_SCALES[2],
        RIFF_SCALES[0],
        RIFF_SCALES[1],
        RIFF_SCALES[2],
    ],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[34, 33],
        lead: &[30, 29],
        pad: &[48, 19, 52],
        arp: &[30, 29],
        fx: &[],
        kit: &[16, 0],
    },
    sid: &METAL_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: true,
    extended: false,
    table: None,
};

const CUTUP_SID: SidStyle = SidStyle {
    bass: &[0],
    lead: &[22],
    pad: &[14],
    arp: &[21],
    kit: 0,
};

/// Cut-up (SPEC §13.15.4, §13.15.6, PLAN M9.4; experimental): 92–120 BPM, the cut-up form (template R: groove,
/// breakdown and drop pieces cut by stops), a `Chopped` break with a big gated snare, stutters, a sparse syncopated
/// bass, few chords in minor, orchestra-hit and brass stabs, and on part 6 orchestra hits or one-shot voices and
/// sound effects, a program per section. Written for a SoundFont.
pub const CUTUP: Style = Style {
    tempo: (92, 120),
    swing: (500, 560),
    hat_hits: (6, 10),
    pad_chance: 50,
    min_darkness: 50,
    bass: BassIdiom::Syncopated,
    kick: KickIdiom::Chopped,
    tom_fills: false,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    // Few chords: a pedal, i–VI, i–iv, i–VII, i … iv–v.
    progressions: &[
        [0; 8],
        p4([0, 0, 5, 5]),
        p4([0, 0, 3, 3]),
        [0, 0, 0, 0, 5, 5, 5, 5],
        p4([0, 0, 6, 6]),
        [0, 0, 0, 0, 3, 3, 4, 4],
        [0, 0, 5, 5, 0, 0, 6, 6],
        [0, 0, 0, 3, 0, 0, 0, 5],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Triad, ChordKind::Sus4, ChordKind::Power],
    generated: 0,
    stay: 50,
    substitute: 0,
    half_time: 50,
    lift: 0,
    relative: 0,
    pedal_bass: 30,
    inversions: 0,
    kit: SYNTHWAVE.kit,
    bass_patches: &[0, 10],
    pad_patches: &[17, 29],
    lead_patches: &[17],
    arp_patches: &[11],
    bass_alt: None,
    form: Form::CutUp,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: true,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[54, 53, 85],
        pad: &[52, 91, 48],
        arp: &[55, 61],
        // Part 6, a program per section (SPEC §13.15.4): the first the hits' (orchestra hit), the others the
        // one-shots' (voices, taiko, sound effects).
        fx: &CUTUP_FX,
        kit: &[16, 24, 25],
    },
    sid: &CUTUP_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: false,
    table: None,
};

/// Cutup's part-6 programs: orchestra hit (the hits), then the one-shots: voice oohs, synth voice, voice lead, taiko,
/// fret noise, breath, seashore, bird, telephone, helicopter, applause, gunshot.
pub const CUTUP_FX: [u8; 13] = [55, 53, 54, 85, 116, 120, 121, 122, 123, 124, 125, 126, 127];

const JAZZ_SID: SidStyle = SidStyle {
    bass: &[1],
    lead: &[4],
    pad: &[11],
    arp: &[9],
    kit: 0,
};

/// Jazz (SPEC §13.15.9, PLAN M9.5): a piano trio, sometimes a quartet with a horn or vibes. The composer's jazz path
/// (`Form::Jazz`) plays it from `jazz.rs`: generated changes, rootless comping, the walking bass, the ride, the head
/// and the solos; the variant (medium swing, up-tempo, ballad, bossa) is drawn per track and sets the tempo, the
/// beat and the swing (the pattern itself stays straight: the swing is in the notes' offsets). `tempo` is the id's
/// 60–200 BPM span; the variants' own ranges (ballad 56–80, up 180–240) apply unless a track id narrows it. The
/// progressions, colours and harmony chances below are not used by the jazz form; they are valid so the table's
/// checks hold. Written for a SoundFont.
pub const JAZZ: Style = Style {
    tempo: (60, 200),
    swing: (500, 500),
    hat_hits: (4, 4),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::Walking,
    kick: KickIdiom::Ride,
    tom_fills: true,
    template_bonus: [0; 4],
    role_shift: [0; 9],
    progressions: POP80.progressions,
    major_progressions: POP80.major_progressions,
    colours: &[ChordKind::Seventh],
    generated: 0,
    stay: 10,
    substitute: 0,
    half_time: 0,
    lift: 0,
    relative: 0,
    pedal_bass: 0,
    inversions: 0,
    kit: HOUSE.kit,
    bass_patches: &[28],
    pad_patches: &[8],
    lead_patches: &[8, 15],
    arp_patches: &[21],
    bass_alt: None,
    form: Form::Jazz,
    // The waltz only on request (`m=34`), never drawn (SPEC §13.15.9).
    meters: &[Meter::Four4, Meter::Three4],
    song: 0,
    song_templates: [0; 4],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Font,
    gm: GmLists {
        bass: &[32, 32, 32, 33],
        // Half the tracks a trio (the piano leads), else a quartet: tenor sax, muted trumpet, vibes, jazz guitar,
        // trumpet.
        lead: &[0, 0, 0, 0, 0, 66, 59, 11, 26, 56],
        pad: &[0, 0, 0, 4],
        arp: &[26],
        fx: &[],
        // The jazz kit, the brush kit in ballads (`Composer::program` takes the variant's).
        kit: &[32, 40],
    },
    sid: &JAZZ_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: true,
    extended: false,
    table: None,
};

/// Factory patches (0-based) of the M9.6 styles: 038 "Dub Chord", 039 "Lo-fi Keys".
pub const DUB_CHORD: u8 = 37;
pub const LOFI_KEYS: u8 = 38;
/// Garage's stabs: 040 "Garage Organ" and 041 "Garage Keys", subtractive, in place of
/// the FM organ and e-piano, which took core 1 over its budget with everything playing (PLAN M9.6).
pub const GARAGE_ORGAN: u8 = 39;
pub const GARAGE_KEYS: u8 = 40;

const DUB_TECHNO_SID: SidStyle = SidStyle {
    bass: &[1],
    lead: &[7],
    pad: &[15],
    arp: &[11],
    kit: 0,
};

/// Dub techno (SPEC §13.15.10, PLAN M9.6): 118–126 BPM; four on the floor with muted off-beat hats and a sparse rim;
/// minor seventh and ninth chord stabs on the arp, filtered and sent deep into the delay (a dotted 8th, high
/// feedback) and the reverb; the stab's cutoff and the delay time drift with two logistic maps; a deep sub bass; the
/// loop form (no builds or drops). Written for the engines.
pub const DUB_TECHNO: Style = Style {
    tempo: (118, 126),
    swing: (500, 520),
    hat_hits: (4, 4),
    pad_chance: 100,
    min_darkness: 50,
    bass: BassIdiom::DubSub,
    kick: KickIdiom::Dub,
    tom_fills: false,
    template_bonus: [3, 2, 0, 0],
    // The stabs from the first bars on (also in a breakdown, without the kick: the dub-out); no open hat or perc; a
    // lead only now and then.
    role_shift: [0, 0, 0, 60, 60, 0, 15, 0, -40],
    // One chord, or two swaying slowly (a pedal track: no move to the fifth).
    progressions: &[
        [0; 8],
        p4([0, 0, 5, 5]),
        p4([0, 0, 3, 3]),
        p4([0, 0, 6, 6]),
        p4([0, 3, 0, 3]),
        [0, 0, 0, 0, 3, 3, 3, 3],
        [0, 0, 0, 0, 5, 5, 6, 6],
        [0, 0, 0, 0, 0, 0, 6, 6],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Seventh, ChordKind::Ninth],
    generated: 0,
    stay: 60,
    substitute: 10,
    half_time: 30,
    lift: 0,
    relative: 0,
    pedal_bass: 0,
    inversions: 0,
    kit: TECHNO.kit,
    bass_patches: &[0, 28],
    pad_patches: &[2, 31, 29],
    lead_patches: &[9, 27],
    arp_patches: &[DUB_CHORD],
    bass_alt: None,
    form: Form::Loop,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[DORIAN, AEOLIAN, DORIAN, AEOLIAN],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: true,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[88, 99, 11],
        pad: &[89, 95, 92],
        arp: &[90, 5, 81],
        fx: &[],
        kit: &[24, 25],
    },
    sid: &DUB_TECHNO_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: true,
    table: None,
};

const GARAGE_SID: SidStyle = SidStyle {
    bass: &[0],
    lead: &[22, 4],
    pad: &[14],
    arp: &[11],
    kit: 0,
};

/// UK garage, 2-step (SPEC §13.15.11, PLAN M9.6): 130–136 BPM, swing 58–62 %; the 2-step beat (beat 3 skipped,
/// snare on 2 and 4, ghosts, shuffled hats); organ and e-piano chord stabs chopped on syncopated 16ths (sevenths and
/// ninths), the pad giving way to them; a bouncy sub line with octave jumps; a vocal-like lead (the vowel pad); the
/// club form, a verse–chorus song 40 % of the time. Written for the engines, lighter than the CPU rule asks
/// (`Composer::setup`: the board's worst block was over budget with FM stabs).
pub const GARAGE: Style = Style {
    tempo: (130, 136),
    swing: (580, 620),
    hat_hits: (6, 9),
    pad_chance: 70,
    min_darkness: 50,
    bass: BassIdiom::Bounce,
    kick: KickIdiom::Garage,
    tom_fills: false,
    template_bonus: [2, 2, 0, 0],
    // The off-beat open hat and the stabs early; little perc.
    role_shift: [0, -5, 0, -10, 15, 0, 0, 0, -15],
    progressions: &[
        p4([0, 3, 0, 3]),
        p4([0, 5, 3, 4]),
        p4([0, 6, 5, 6]),
        p4([0, 3, 6, 2]),
        [0, 0, 3, 3, 5, 5, 4, 4],
        p4([3, 4, 0, 0]),
        p4([0, 4, 5, 3]),
        [0, 5, 3, 4, 0, 5, 6, 6],
    ],
    major_progressions: &[],
    colours: &[ChordKind::Seventh, ChordKind::Ninth],
    generated: 10,
    stay: 20,
    substitute: 30,
    half_time: 20,
    lift: 30,
    relative: 20,
    pedal_bass: 20,
    inversions: 20,
    kit: DRUM_AND_BASS.kit,
    // Subtractive bass and stabs (no FM or wavetable): with every part playing, garage must stay well under core
    // 1's budget on the board (`Composer::setup`, PLAN M9.6).
    bass_patches: &[0],
    pad_patches: &[2, 14],
    lead_patches: &[17],
    arp_patches: &[GARAGE_ORGAN, GARAGE_KEYS],
    bass_alt: None,
    form: Form::Club,
    meters: &[Meter::Four4],
    // A verse–chorus song now and then (the "vocal" lead's verses and hook): E verse–chorus or G short.
    song: 40,
    song_templates: [3, 0, 2, 0],
    modes: &[],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: true,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[38, 39],
        lead: &[54, 53, 85],
        pad: &[89, 90],
        arp: &[17, 16, 4],
        fx: &[],
        kit: &[25, 24],
    },
    sid: &GARAGE_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: true,
    table: None,
};

const LOFI_SID: SidStyle = SidStyle {
    bass: &[1],
    lead: &[8],
    pad: &[15],
    arp: &[9],
    kit: 0,
};

/// Lo-fi hip-hop (SPEC §13.15.12, PLAN M9.6): 72–90 BPM, swing 58–66 %; a lazy boom-bap (the snare laid back, every
/// hit a little loose); jazzy seventh and ninth chords (ii–V–I and turnarounds, degrees in the scale) comped on
/// dusty, low-passed keys (039 "Lo-fi Keys": a filtered, driven triangle with a slow tape wobble); a simple bass on
/// the kick; vinyl hiss from the riser's noise on part 6; the loop form (short beat-tape loops). Written for the
/// engines.
pub const LOFI: Style = Style {
    tempo: (72, 90),
    swing: (580, 660),
    hat_hits: (8, 10),
    pad_chance: 100,
    min_darkness: 0,
    bass: BassIdiom::Boom,
    kick: KickIdiom::BoomBap,
    tom_fills: false,
    template_bonus: [0, 0, 3, 2],
    // No open hat, perc or arp; the lead (the keys' right hand) a little later.
    role_shift: [0, 0, 0, 60, 60, 0, 5, 0, 60],
    progressions: &[
        p4([0, 3, 0, 3]),
        p4([0, 5, 3, 4]),
        p4([3, 6, 2, 5]),
        p4([0, 6, 5, 4]),
        p4([1, 4, 0, 0]),
        [0, 3, 6, 2, 5, 1, 4, 0],
        p4([0, 2, 3, 4]),
        p4([5, 4, 0, 0]),
    ],
    major_progressions: &[
        p4([1, 4, 0, 0]),
        p4([1, 4, 0, 5]),
        p4([3, 2, 1, 0]),
        p4([0, 5, 1, 4]),
        p4([3, 4, 2, 5]),
        [0, 5, 1, 4, 2, 5, 1, 4],
        p4([3, 0, 1, 4]),
    ],
    colours: &[ChordKind::Seventh, ChordKind::Ninth],
    generated: 10,
    stay: 10,
    substitute: 30,
    half_time: 20,
    lift: 0,
    relative: 0,
    pedal_bass: 0,
    inversions: 10,
    kit: KitRanges {
        params: [
            [
                (-3.0, 0.0),
                (0.30, 0.45),
                (0.2, 0.35),
                (0.1, 0.25),
                (0.78, 0.85),
                (0.0, 0.0),
            ],
            [
                (-4.0, -1.0),
                (0.15, 0.25),
                (0.2, 0.4),
                (0.3, 0.5),
                (0.62, 0.72),
                (0.0, 0.0),
            ],
            HOUSE.kit.params[2],
            [
                (-5.0, -2.0),
                (0.03, 0.06),
                (0.2, 0.4),
                (0.2, 0.4),
                (0.35, 0.45),
                (0.1, 0.25),
            ],
            HOUSE.kit.params[4],
            HOUSE.kit.params[5],
            HOUSE.kit.params[6],
        ],
        drive: (0.0, 0.1),
    },
    bass_patches: &[28, 0],
    pad_patches: &[LOFI_KEYS],
    lead_patches: &[27, 9, LOFI_KEYS],
    // Unused (no arp): the sub pluck keeps its voice cheap.
    arp_patches: &[3],
    bass_alt: None,
    form: Form::Loop,
    meters: &[Meter::Four4],
    song: 0,
    song_templates: [0; 4],
    modes: &[MAJOR, DORIAN, DORIAN, AEOLIAN],
    free: 0,
    plain_chords: false,
    figures: false,
    swells: false,
    stabs: false,
    first: SoundSet::Engines,
    gm: GmLists {
        bass: &[32, 33],
        lead: &[4, 11, 73, 0],
        pad: &[4, 5, 0],
        arp: &[11],
        fx: &[],
        kit: &[8, 0],
    },
    sid: &LOFI_SID,
    chord_arp: false,
    pentatonic: false,
    kick_alt: None,
    passing: false,
    extended: true,
    table: None,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params;

    // REQ: GEN-12, GEN-3
    #[test]
    fn every_kit_range_is_inside_its_parameter_range() {
        for s in StyleId::ALL {
            let style = s.style();
            assert!(style.tempo.0 <= style.tempo.1 && (500..=750).contains(&style.swing.0));
            for (i, inst) in style.kit.params.iter().enumerate() {
                for (k, &(lo, hi)) in inst.iter().enumerate() {
                    let d = params::def(KitRanges::id(i, k)).unwrap();
                    assert!(
                        d.min <= lo && lo <= hi && hi <= d.max,
                        "{} {}: {lo}..{hi}",
                        s.key(),
                        d.key
                    );
                }
            }
            assert!(!style.progressions.is_empty() && !style.bass_patches.is_empty());
            assert_eq!(StyleId::from_key(s.key()), Some(s));
        }
        assert_eq!(StyleId::from_key("polka"), None, "not a style");
    }
}

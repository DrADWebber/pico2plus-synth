// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Jazz harmony and the trio's building blocks (SPEC §13.15.9, REQ GEN-15): seventh-chord qualities with their
//! extensions and chord-scales; generated changes (ii–V–I chains through related keys, turnarounds, the 12-bar jazz
//! blues, AABA) with tritone, backdoor and secondary-dominant substitutions; rootless left-hand voicings with the
//! least motion; the walking bass and the two-feel; the piano's comping rhythms. Pure functions of a `GenRng`: the
//! composer wires them, one stream per use (`derive(seed, tag(..), i)`).
//!
//! Pitch classes are 0–11 (C = 0). Changes are written in half-bar slots (`SLOTS_PER_BAR`). Comping rhythms are
//! written in triplet eighths (12 per 4/4 bar), which `comp_step` maps onto the sequencer's 1/16 grid.

use super::harmony::{DORIAN, LYDIAN, MAJOR, MIXOLYDIAN, Scale};
use super::rng::GenRng;

/// The chord qualities of SPEC §13.15.9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Maj7,
    SixNine,
    Min7,
    Min6,
    Dom7,
    Dom9,
    Dom13,
    Dom7Flat9,
    Dom7Sharp9,
    Alt,
    /// m7♭5.
    HalfDim,
    Dim7,
}

/// A chord-scale (up to 8 notes: the diminished scales have 8), semitones above the chord root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordScale {
    pub steps: [u8; 8],
    pub len: u8,
}

impl ChordScale {
    /// A seven-note `harmony::Scale` as a chord-scale.
    pub const fn from_scale(s: Scale) -> ChordScale {
        let t = s.steps;
        ChordScale {
            steps: [t[0], t[1], t[2], t[3], t[4], t[5], t[6], 0],
            len: if s.len > 7 { 7 } else { s.len },
        }
    }

    /// Whether `semis` above the chord root (any octave) is in the scale.
    pub fn contains(&self, semis: u8) -> bool {
        self.steps
            .iter()
            .take(usize::from(self.len.min(8)))
            .any(|&s| s == semis % 12)
    }
}

pub const IONIAN: ChordScale = ChordScale::from_scale(MAJOR);
pub const LYDIAN_SCALE: ChordScale = ChordScale::from_scale(LYDIAN);
pub const DORIAN_SCALE: ChordScale = ChordScale::from_scale(DORIAN);
pub const MIXOLYDIAN_SCALE: ChordScale = ChordScale::from_scale(MIXOLYDIAN);
/// The seventh mode of melodic minor: ♭9, ♯9, 3, ♯11, ♭13, ♭7.
pub const ALTERED: ChordScale = ChordScale {
    steps: [0, 1, 3, 4, 6, 8, 10, 0],
    len: 7,
};
/// Locrian ♮2 (the sixth mode of melodic minor).
pub const LOCRIAN_NAT2: ChordScale = ChordScale {
    steps: [0, 2, 3, 5, 6, 8, 10, 0],
    len: 7,
};
pub const HALF_WHOLE: ChordScale = ChordScale {
    steps: [0, 1, 3, 4, 6, 7, 9, 10],
    len: 8,
};
pub const WHOLE_HALF: ChordScale = ChordScale {
    steps: [0, 2, 3, 5, 6, 8, 9, 11],
    len: 8,
};

impl Quality {
    pub const ALL: [Quality; 12] = [
        Quality::Maj7,
        Quality::SixNine,
        Quality::Min7,
        Quality::Min6,
        Quality::Dom7,
        Quality::Dom9,
        Quality::Dom13,
        Quality::Dom7Flat9,
        Quality::Dom7Sharp9,
        Quality::Alt,
        Quality::HalfDim,
        Quality::Dim7,
    ];

    /// Root, third, fifth and seventh (the sixth on 6/9 and m6), semitones above the root.
    pub const fn chord_tones(self) -> [u8; 4] {
        match self {
            Quality::Maj7 => [0, 4, 7, 11],
            Quality::SixNine => [0, 4, 7, 9],
            Quality::Min7 => [0, 3, 7, 10],
            Quality::Min6 => [0, 3, 7, 9],
            Quality::Dom7 | Quality::Dom9 | Quality::Dom13 | Quality::Dom7Flat9 | Quality::Dom7Sharp9 => [0, 4, 7, 10],
            Quality::Alt => [0, 4, 8, 10],
            Quality::HalfDim => [0, 3, 6, 10],
            Quality::Dim7 => [0, 3, 6, 9],
        }
    }

    /// The extensions (9, 11, 13 and their alterations), semitones above the root within an octave. An altered
    /// fifth doubles as an extension (♭5 = ♯11, ♯5 = ♭13).
    pub const fn extensions(self) -> &'static [u8] {
        match self {
            Quality::Maj7 | Quality::Dom7 | Quality::Dom9 | Quality::Dom13 => &[2, 9],
            Quality::SixNine => &[2, 6],
            Quality::Min7 => &[2, 5, 9],
            Quality::Min6 => &[2, 5],
            Quality::Dom7Flat9 | Quality::Dom7Sharp9 => &[1, 3, 6, 9],
            Quality::Alt => &[1, 3, 6, 8],
            Quality::HalfDim => &[2, 5, 6, 8],
            Quality::Dim7 => &[2, 5, 8, 11],
        }
    }

    pub const fn third(self) -> u8 {
        self.chord_tones()[1]
    }

    /// The seventh (the sixth on 6/9 and m6, the double-flat seventh on dim7).
    pub const fn seventh(self) -> u8 {
        self.chord_tones()[3]
    }

    pub const fn is_dominant(self) -> bool {
        matches!(
            self,
            Quality::Dom7 | Quality::Dom9 | Quality::Dom13 | Quality::Dom7Flat9 | Quality::Dom7Sharp9 | Quality::Alt
        )
    }

    /// The rootless left-hand voicing: 3rd, 7th and two extensions (semitones above the root, within an octave).
    /// The A form stacks them up from the 3rd, the B form from the 7th (`rootless`).
    pub const fn rootless(self) -> [u8; 4] {
        match self {
            Quality::Maj7 => [4, 11, 2, 9],
            Quality::SixNine => [4, 9, 2, 6],
            Quality::Min7 => [3, 10, 2, 5],
            Quality::Min6 => [3, 9, 2, 5],
            Quality::Dom7 | Quality::Dom9 | Quality::Dom13 => [4, 10, 2, 9],
            Quality::Dom7Flat9 => [4, 10, 1, 9],
            Quality::Dom7Sharp9 => [4, 10, 3, 9],
            Quality::Alt => [4, 10, 3, 8],
            Quality::HalfDim => [3, 10, 6, 2],
            Quality::Dim7 => [3, 9, 2, 8],
        }
    }

    /// The chord-scale lines and solos use (SPEC §13.15.9): ionian on maj7 (lydian on 6/9, whose voicing has the
    /// ♯11), dorian on m7 and m6, mixolydian on 7/9/13, half-whole on 7♭9 and 7♯9, altered on 7alt, locrian ♮2 on
    /// m7♭5, whole-half on dim7.
    pub const fn scale(self) -> ChordScale {
        match self {
            Quality::Maj7 => IONIAN,
            Quality::SixNine => LYDIAN_SCALE,
            Quality::Min7 | Quality::Min6 => DORIAN_SCALE,
            Quality::Dom7 | Quality::Dom9 | Quality::Dom13 => MIXOLYDIAN_SCALE,
            Quality::Dom7Flat9 | Quality::Dom7Sharp9 => HALF_WHOLE,
            Quality::Alt => ALTERED,
            Quality::HalfDim => LOCRIAN_NAT2,
            Quality::Dim7 => WHOLE_HALF,
        }
    }
}

/// A chord: root pitch class (0–11) and quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub root: u8,
    pub quality: Quality,
}

impl Chord {
    pub const fn new(root: u8, quality: Quality) -> Chord {
        Chord {
            root: root % 12,
            quality,
        }
    }

    /// The pitch class `semis` above the root.
    pub const fn pc(&self, semis: u8) -> u8 {
        (self.root % 12 + semis % 12) % 12
    }

    /// Semitones from the root up to pitch class (or note) `pc`, 0–11.
    pub const fn above(&self, pc: u8) -> u8 {
        (pc % 12 + 12 - self.root % 12) % 12
    }

    pub fn is_chord_tone(&self, pc: u8) -> bool {
        self.quality.chord_tones().contains(&self.above(pc))
    }

    pub fn in_scale(&self, pc: u8) -> bool {
        self.quality.scale().contains(self.above(pc))
    }
}

/// What a chord does in the changes: what the resolution test and the substitutions look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Func {
    /// The I (or i) of a key; `target` is the key.
    Tonic,
    /// The ii of a ii–V; `target` is the key it leads to.
    Two,
    /// The V of a ii–V (or a V alone); resolves to `target` a fifth below.
    Five,
    /// A V replaced by the dominant a tritone away (♭II7): resolves a half step down to `target`.
    Tritone,
    /// The iv7 of a backdoor ii–V (replacing the ii).
    BackdoorFour,
    /// The ♭VII7 of a backdoor ii–V (replacing the V): resolves a whole step up to `target`.
    Backdoor,
    /// A drawn secondary dominant before a ii: resolves a fifth down to `target` (the ii's root).
    Secondary,
    /// A dominant the form itself puts before its target (the blues' VI7 and bar-4 I7, a turnaround's VI7).
    Applied,
    /// Anything else (IV7 in the blues, ♯iv°, a turnaround's iii or vi).
    Other,
}

/// One half bar of changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub chord: Chord,
    pub func: Func,
    /// The pitch class this chord leads to (see `Func`); for a tonic, its key.
    pub target: u8,
}

const DEFAULT_SLOT: Slot = Slot {
    chord: Chord::new(0, Quality::Maj7),
    func: Func::Tonic,
    target: 0,
};

pub const SLOTS_PER_BAR: usize = 2;
/// 32 bars (the AABA form).
pub const MAX_SLOTS: usize = 64;

/// Substitution rates on a dominant (SPEC §13.15.9), in percent.
pub const TRITONE_PERCENT: u32 = 25;
pub const BACKDOOR_PERCENT: u32 = 10;
pub const SECONDARY_PERCENT: u32 = 30;

/// A chord sequence in half-bar slots. It loops: the slot after the last is the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changes {
    slots: [Slot; MAX_SLOTS],
    len: u8,
}

impl Default for Changes {
    fn default() -> Self {
        Self::new()
    }
}

impl Changes {
    pub const fn new() -> Changes {
        Changes {
            slots: [DEFAULT_SLOT; MAX_SLOTS],
            len: 0,
        }
    }

    pub fn slots(&self) -> &[Slot] {
        self.slots.get(..usize::from(self.len)).unwrap_or(&[])
    }

    pub fn len_slots(&self) -> usize {
        usize::from(self.len)
    }

    pub fn bars(&self) -> usize {
        usize::from(self.len) / SLOTS_PER_BAR
    }

    /// Slot `i`, wrapping round (an empty sequence gives Cmaj7).
    pub fn slot(&self, i: usize) -> Slot {
        let n = usize::from(self.len).max(1);
        self.slots.get(i % n).copied().unwrap_or(DEFAULT_SLOT)
    }

    /// The chord on beat `beat` (0–3) of bar `bar` (wrapping).
    pub fn chord_at(&self, bar: usize, beat: usize) -> Chord {
        self.slot(bar * SLOTS_PER_BAR + (beat % 4) / 2).chord
    }

    /// The chords of bar `bar`'s four beats.
    pub fn beats(&self, bar: usize) -> [Chord; 4] {
        core::array::from_fn(|b| self.chord_at(bar, b))
    }

    /// How many slots the chord starting at slot `start` lasts (equal slots in a row are one chord).
    pub fn run_len(&self, start: usize) -> usize {
        let s = self.slot(start);
        let mut n = 1;
        while start + n < usize::from(self.len) && self.slot(start + n) == s {
            n += 1;
        }
        n
    }

    /// Appends `other` (as much as fits): two blues choruses, an intro vamp before the head, a tag after it.
    pub fn append(&mut self, other: &Changes) {
        for &s in other.slots() {
            self.push(s, 1);
        }
    }

    fn push(&mut self, slot: Slot, n: usize) {
        for _ in 0..n {
            if let Some(s) = self.slots.get_mut(usize::from(self.len)) {
                *s = slot;
                self.len += 1;
            }
        }
    }

    fn fill(&mut self, start: usize, n: usize, slot: Slot) {
        for s in self.slots.iter_mut().skip(start).take(n) {
            *s = slot;
        }
    }

    /// One draw per V (SPEC §13.15.9): backdoor ii–V 10 % (the ii before it becomes iv7 unless a
    /// dominant leads into that ii), tritone 25 %, else kept.
    fn substitute(&mut self, rng: &mut GenRng) {
        let (mut i, mut prev) = (0, None::<(usize, usize)>);
        while i < usize::from(self.len) {
            let n = self.run_len(i);
            let s = self.slot(i);
            if s.func == Func::Five {
                let t = s.target;
                let r = rng.below(100);
                if r < BACKDOOR_PERCENT {
                    let q = *rng
                        .pick(&[Quality::Dom7, Quality::Dom9, Quality::Dom13])
                        .unwrap_or(&Quality::Dom7);
                    self.fill(i, n, slot(Chord::new(t + 10, q), Func::Backdoor, t));
                    if let Some((pi, pn)) = prev {
                        let p = self.slot(pi);
                        // The ii stays when a dominant already leads into it (a turnaround's VI7).
                        let before = self.slot((pi + usize::from(self.len) - 1) % usize::from(self.len).max(1));
                        let led = before.chord.quality.is_dominant() && before.target == p.chord.root;
                        if p.func == Func::Two && p.target == t && !led {
                            self.fill(pi, pn, slot(Chord::new(t + 5, Quality::Min7), Func::BackdoorFour, t));
                        }
                    }
                } else if r < BACKDOOR_PERCENT + TRITONE_PERCENT {
                    let q = *rng
                        .pick(&[Quality::Dom7, Quality::Dom9, Quality::Dom13])
                        .unwrap_or(&Quality::Dom7);
                    self.fill(i, n, slot(Chord::new(t + 1, q), Func::Tritone, t));
                }
            }
            prev = Some((i, n));
            i += n;
        }
    }

    /// A tonic held for 2 bars or more before a ii: 30 % its last bar becomes the ii's own dominant.
    fn secondaries(&mut self, rng: &mut GenRng) {
        let mut i = 0;
        while i < usize::from(self.len) {
            let n = self.run_len(i);
            let j = i + n;
            if self.slot(i).func == Func::Tonic && n >= 2 * SLOTS_PER_BAR && j < usize::from(self.len) {
                let next = self.slot(j);
                if next.func == Func::Two && rng.chance(SECONDARY_PERCENT) {
                    let r = next.chord.root;
                    let q = if next.chord.quality == Quality::HalfDim {
                        Quality::Dom7Flat9
                    } else {
                        *rng.pick(&[Quality::Dom7, Quality::Dom7Flat9]).unwrap_or(&Quality::Dom7)
                    };
                    self.fill(
                        j - SLOTS_PER_BAR,
                        SLOTS_PER_BAR,
                        slot(Chord::new(r + 7, q), Func::Secondary, r),
                    );
                }
            }
            i = j;
        }
    }
}

const fn slot(chord: Chord, func: Func, target: u8) -> Slot {
    Slot {
        chord,
        func,
        target: target % 12,
    }
}

fn pick_q(rng: &mut GenRng, items: &[Quality]) -> Quality {
    *rng.pick(items).unwrap_or(&Quality::Dom7)
}

fn tonic(rng: &mut GenRng, key: u8, minor: bool) -> Slot {
    let q = if minor {
        pick_q(rng, &[Quality::Min6, Quality::Min7])
    } else {
        pick_q(rng, &[Quality::Maj7, Quality::SixNine])
    };
    slot(Chord::new(key, q), Func::Tonic, key)
}

fn two(key: u8, minor: bool) -> Slot {
    let q = if minor { Quality::HalfDim } else { Quality::Min7 };
    slot(Chord::new(key + 2, q), Func::Two, key)
}

fn five(rng: &mut GenRng, key: u8, minor: bool) -> Slot {
    let q = if minor {
        pick_q(rng, &[Quality::Dom7Flat9, Quality::Alt, Quality::Dom7Sharp9])
    } else {
        pick_q(rng, &[Quality::Dom7, Quality::Dom9, Quality::Dom13, Quality::Dom7Flat9])
    };
    slot(Chord::new(key + 7, q), Func::Five, key)
}

/// The next key of a chain: a fourth up (60 %) or a minor third down.
fn next_key(rng: &mut GenRng, key: u8) -> u8 {
    if rng.chance(60) { (key + 5) % 12 } else { (key + 9) % 12 }
}

/// ii–V–I: long = 1 bar, 1 bar, 2 bars; short = half, half, 1 bar.
fn push_two_five_one(c: &mut Changes, rng: &mut GenRng, key: u8, minor: bool, long: bool) {
    let n = if long { 2 } else { 1 };
    c.push(two(key, minor), n);
    let v = five(rng, key, minor);
    c.push(v, n);
    let i = tonic(rng, key, minor);
    c.push(i, 2 * n);
}

/// A 2-bar turnaround to `key` (half a bar each): I–vi–ii–V or iii–VI–ii–V (minor: i–vi°–ii°–V).
fn push_turnaround(c: &mut Changes, rng: &mut GenRng, key: u8, minor: bool) {
    let sec = |rng: &mut GenRng| {
        slot(
            Chord::new(key + 9, pick_q(rng, &[Quality::Dom7Flat9, Quality::Dom7])),
            Func::Applied,
            key + 2,
        )
    };
    if minor {
        let i = tonic(rng, key, true);
        c.push(i, 1);
        c.push(slot(Chord::new(key + 9, Quality::HalfDim), Func::Other, key + 9), 1);
    } else if rng.chance(60) {
        let i = tonic(rng, key, false);
        c.push(i, 1);
        let vi = if rng.chance(50) {
            slot(Chord::new(key + 9, Quality::Min7), Func::Other, key + 9)
        } else {
            sec(rng)
        };
        c.push(vi, 1);
    } else {
        c.push(slot(Chord::new(key + 4, Quality::Min7), Func::Other, key + 4), 1);
        let vi = sec(rng);
        c.push(vi, 1);
    }
    c.push(two(key, minor), 1);
    let v = five(rng, key, minor);
    c.push(v, 1);
}

/// A 2-bar turnaround to `key` alone (an intro vamp, the tag ending's three times), substitutions drawn.
pub fn turnaround(rng: &mut GenRng, key: u8, minor: bool) -> Changes {
    let mut c = Changes::new();
    push_turnaround(&mut c, rng, key % 12, minor);
    c.substitute(rng);
    c
}

/// An A section's first 6 bars: the tonic for 2 bars, then a long ii–V–I or two short ones through related keys.
fn push_a_body(c: &mut Changes, rng: &mut GenRng, key: u8, minor: bool) {
    let i = tonic(rng, key, minor);
    c.push(i, 2 * SLOTS_PER_BAR);
    let unit_minor = |rng: &mut GenRng| rng.chance(if minor { 50 } else { 25 });
    let k1 = next_key(rng, key);
    let m1 = unit_minor(rng);
    if rng.chance(50) {
        push_two_five_one(c, rng, k1, m1, true);
    } else {
        push_two_five_one(c, rng, k1, m1, false);
        let k2 = next_key(rng, k1);
        let m2 = unit_minor(rng);
        push_two_five_one(c, rng, k2, m2, false);
    }
}

/// An AABA head of 32 bars in `key` (SPEC §13.15.9): A = tonic, a chain of ii–V–Is through related keys, and a
/// turnaround (A1, A3) or the tonic held (A2); the A sections share their first 6 bars. B starts a fourth up and
/// ends on the home ii–V. Then the substitutions are drawn.
pub fn aaba(rng: &mut GenRng, key: u8, minor: bool) -> Changes {
    let key = key % 12;
    let mut c = Changes::new();
    let a_seed = rng.next_u32();
    for section in 0..4 {
        if section == 2 {
            let b = (key + 5) % 12;
            let mb = rng.chance(25);
            push_two_five_one(&mut c, rng, b, mb, true);
            let k = next_key(rng, b);
            let mk = rng.chance(25);
            push_two_five_one(&mut c, rng, k, mk, false);
            c.push(two(key, minor), SLOTS_PER_BAR);
            let v = five(rng, key, minor);
            c.push(v, SLOTS_PER_BAR);
            continue;
        }
        push_a_body(&mut c, &mut GenRng::new(a_seed), key, minor);
        if section == 1 {
            let i = tonic(rng, key, minor);
            c.push(i, 2 * SLOTS_PER_BAR);
        } else {
            push_turnaround(&mut c, rng, key, minor);
        }
    }
    c.substitute(rng);
    c.secondaries(rng);
    c
}

/// The 12-bar jazz blues in `key` (SPEC §13.15.9: I7 IV7 I7 I7 · IV7 ♯iv° I7 VI7 · ii7 V7 I7 V7) with its
/// variations: bar 2 the I7 (30 %), bar 4 a ii–V into IV (50 %), bar 6 IV7 (40 %), bar 8 iii–VI (40 %), bars 11–12
/// a turnaround (40 %). Then the substitutions are drawn.
pub fn blues(rng: &mut GenRng, key: u8) -> Changes {
    let k = key % 12;
    let b = SLOTS_PER_BAR;
    let mut c = Changes::new();
    let dom = |rng: &mut GenRng| pick_q(rng, &[Quality::Dom7, Quality::Dom13]);
    let one = |rng: &mut GenRng| slot(Chord::new(k, dom(rng)), Func::Tonic, k);
    let four = slot(Chord::new(k + 5, Quality::Dom7), Func::Other, k + 5);
    let i1 = one(rng);
    c.push(i1, b);
    if rng.chance(70) {
        c.push(four, b);
    } else {
        c.push(i1, b);
    }
    let i3 = one(rng);
    c.push(i3, b);
    if rng.chance(50) {
        let q = dom(rng);
        c.push(slot(Chord::new(k, q), Func::Applied, k + 5), b);
    } else {
        c.push(two(k + 5, false), 1);
        let q = dom(rng);
        c.push(slot(Chord::new(k, q), Func::Five, k + 5), 1);
    }
    c.push(four, b);
    if rng.chance(60) {
        c.push(slot(Chord::new(k + 6, Quality::Dim7), Func::Other, k + 6), b);
    } else {
        c.push(four, b);
    }
    let i7 = one(rng);
    c.push(i7, b);
    let six = slot(Chord::new(k + 9, Quality::Dom7Flat9), Func::Applied, k + 2);
    if rng.chance(60) {
        c.push(six, b);
    } else {
        c.push(slot(Chord::new(k + 4, Quality::Min7), Func::Other, k + 4), 1);
        c.push(six, 1);
    }
    c.push(two(k, false), b);
    let v = slot(Chord::new(k + 7, dom(rng)), Func::Five, k);
    c.push(v, b);
    if rng.chance(60) {
        let i = one(rng);
        c.push(i, b);
        let v = slot(Chord::new(k + 7, dom(rng)), Func::Five, k);
        c.push(v, b);
    } else {
        let i = one(rng);
        c.push(i, 1);
        c.push(six, 1);
        c.push(two(k, false), 1);
        let v = slot(Chord::new(k + 7, dom(rng)), Func::Five, k);
        c.push(v, 1);
    }
    c.substitute(rng);
    c.secondaries(rng);
    c
}

/// The left hand's register (SPEC §13.15.9: around middle C).
pub const LH_LOW: u8 = 48;
pub const LH_HIGH: u8 = 67;
/// The most a voice moves between two chords when an A/B form allows it.
pub const MAX_MOVE: u8 = 4;

/// A rootless voicing: four notes, low to high.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Voicing {
    pub notes: [u8; 4],
}

/// The widest left-hand grip (a major ninth).
pub const GRIP_SPAN: u8 = 14;
/// Most grips a chord has (each of 4 pitch classes in one of two octaves).
const MAX_GRIPS: usize = 16;

/// Every grip of `chord`'s rootless pitch classes in `LH_LOW..=LH_HIGH` (one note each, span ≤ `GRIP_SPAN`), low
/// to high, and how many there are (at least one: the four lowest notes span less than an octave).
fn grips(chord: Chord) -> ([[u8; 4]; MAX_GRIPS], usize) {
    let pcs = chord.quality.rootless().map(|s| chord.pc(s));
    let mut out = [[0u8; 4]; MAX_GRIPS];
    let mut len = 0;
    for mask in 0..MAX_GRIPS {
        let mut notes = [0u8; 4];
        let mut ok = true;
        for (k, (&pc, n)) in pcs.iter().zip(notes.iter_mut()).enumerate() {
            let low = LH_LOW + (pc % 12 + 12 - LH_LOW % 12) % 12;
            *n = low + if mask & (1 << k) != 0 { 12 } else { 0 };
            ok &= *n <= LH_HIGH;
        }
        notes.sort_unstable();
        if ok
            && notes[3] - notes[0] <= GRIP_SPAN
            && let Some(slot) = out.get_mut(len)
        {
            *slot = notes;
            len += 1;
        }
    }
    (out, len)
}

/// The note a dominant's voicing owes `chord` when its root falls a fifth: its 7th a step down, on `chord`'s 3rd.
fn owed(prev: Chord, pv: &[u8; 4], chord: Chord) -> Option<u8> {
    if !prev.quality.is_dominant() || prev.pc(5) != chord.root {
        return None;
    }
    let third = chord.pc(chord.quality.third());
    let sev = pv.iter().copied().find(|n| n % 12 == prev.pc(prev.quality.seventh()))?;
    [sev.saturating_sub(1), sev.saturating_sub(2)]
        .into_iter()
        .find(|m| m % 12 == third && *m >= LH_LOW)
}

/// What moving to grip `notes` of `chord` costs: the voices' total motion (twice), a large penalty per semitone a
/// voice moves beyond `MAX_MOVE` and for a dominant's 7th that doesn't resolve, a little for a grip that isn't the
/// close A or B form, and a little for straying from the register's middle.
fn grip_cost(prev: Option<(Chord, &[u8; 4])>, chord: Chord, notes: &[u8; 4]) -> u32 {
    const PENALTY: u32 = 1000;
    let mut cost = u32::from((u16::from(notes[0]) + u16::from(notes[3])).abs_diff(115)) / 4;
    let lowest = notes[0] % 12;
    let ab = notes[3] - notes[0] < 12
        && (lowest == chord.pc(chord.quality.third()) || lowest == chord.pc(chord.quality.seventh()));
    if !ab {
        cost += 3;
    }
    if let Some((pc, pv)) = prev {
        for (&a, &b) in notes.iter().zip(pv) {
            let d = a.abs_diff(b);
            cost += 2 * u32::from(d) + PENALTY * u32::from(d.saturating_sub(MAX_MOVE));
        }
        if owed(pc, pv, chord).is_some_and(|o| !notes.contains(&o)) {
            cost += PENALTY;
        }
    }
    cost
}

/// The left hand's rootless voicing of one `chord` after `prev` (the chord before and its voicing), chosen alone
/// (SPEC §13.15.9): the grip of `grip_cost` (least motion, every voice within `MAX_MOVE` where it can, a dominant's
/// 7th falling a step onto the 3rd, the A/B forms preferred). For whole changes, `voice_changes` does better.
pub fn rootless(chord: Chord, prev: Option<(Chord, Voicing)>) -> Voicing {
    let (gs, n) = grips(chord);
    let mut best = (u32::MAX, gs[0]);
    for g in gs.iter().take(n) {
        let c = grip_cost(prev.as_ref().map(|(pc, pv)| (*pc, &pv.notes)), chord, g);
        if c < best.0 {
            best = (c, *g);
        }
    }
    Voicing { notes: best.1 }
}

/// Rootless voicings for every slot of `changes`, chosen together (a Viterbi pass over the chord changes, least
/// total `grip_cost`): looking ahead keeps the hand away from the register's edges, so every voice moves at most
/// `MAX_MOVE` and every dominant's 7th falls onto the next 3rd. Slots past the end hold the last voicing. The loop
/// back from the last chord to the first is not looked at (voice it with `rootless` when the form repeats).
pub fn voice_changes(changes: &Changes) -> [Voicing; MAX_SLOTS] {
    let path = grip_path(changes);
    let len = changes.len_slots().min(MAX_SLOTS);
    let mut out = [Voicing { notes: [0; 4] }; MAX_SLOTS];
    for (i, o) in out.iter_mut().enumerate().take(len) {
        *o = grip(changes.slot(i).chord, path[i]);
    }
    if let Some(&last) = len.checked_sub(1).and_then(|l| out.get(l)) {
        for o in out.iter_mut().skip(len) {
            *o = last;
        }
    }
    out
}

/// Grip `j` of `chord` (`grips` order; wrapping).
pub fn grip(chord: Chord, j: u8) -> Voicing {
    let (gs, n) = grips(chord);
    Voicing {
        notes: gs[usize::from(j) % n.clamp(1, MAX_GRIPS)],
    }
}

/// `voice_changes`'s choice as grip indexes (`grip`), per slot (0 past the end): a Viterbi pass over the chord
/// changes, least total `grip_cost`.
pub fn grip_path(changes: &Changes) -> [u8; MAX_SLOTS] {
    let len = changes.len_slots();
    let mut out = [0u8; MAX_SLOTS];
    // The chord changes: their first slots.
    let mut starts = [0u8; MAX_SLOTS];
    let mut runs = 0;
    let mut i = 0;
    while i < len {
        if let Some(s) = starts.get_mut(runs) {
            *s = i as u8;
        }
        runs += 1;
        i += changes.run_len(i);
    }
    if runs == 0 {
        return out;
    }
    let chord = |r: usize| changes.slot(usize::from(starts.get(r).copied().unwrap_or(0))).chord;
    let mut back = [[0u8; MAX_GRIPS]; MAX_SLOTS];
    let mut cost = [u32::MAX; MAX_GRIPS];
    let (g0, n0) = grips(chord(0));
    for (c, g) in cost.iter_mut().zip(&g0).take(n0) {
        *c = grip_cost(None, chord(0), g);
    }
    for (r, row) in back.iter_mut().enumerate().take(runs).skip(1) {
        let (pc, (pg, pn)) = (chord(r - 1), grips(chord(r - 1)));
        let (ch, (gs, n)) = (chord(r), grips(chord(r)));
        let mut next = [u32::MAX; MAX_GRIPS];
        for (j, g) in gs.iter().enumerate().take(n) {
            for (k, p) in pg.iter().enumerate().take(pn) {
                let c = cost[k].saturating_add(grip_cost(Some((pc, p)), ch, g));
                if c < next[j] {
                    next[j] = c;
                    row[j] = k as u8;
                }
            }
        }
        cost = next;
    }
    // Back from the cheapest last grip.
    let mut j = (0..MAX_GRIPS).min_by_key(|&k| cost[k]).unwrap_or(0);
    for r in (0..runs.min(MAX_SLOTS)).rev() {
        let from = usize::from(starts[r]);
        let to = if r + 1 < runs { usize::from(starts[r + 1]) } else { len };
        for o in out.iter_mut().take(to.min(MAX_SLOTS)).skip(from) {
            *o = (j % MAX_GRIPS) as u8;
        }
        j = usize::from(back[r][j % MAX_GRIPS]);
    }
    out
}

/// The bass range (SPEC §13.15.9: E1–C3).
pub const BASS_LOW: u8 = 28;
pub const BASS_HIGH: u8 = 48;
const BASS_HOME: u8 = 38;
/// Beat 1 of a chord is its root this often (else its 3rd or 5th); SPEC: ≥ 70 %.
pub const ROOT_PERCENT: u32 = 80;

/// The note of pitch class `pc` in the bass range nearest `near` (ties: the lower).
fn nearest(pc: u8, near: u8) -> u8 {
    let mut best = (u8::MAX, BASS_LOW);
    for n in (BASS_LOW..=BASS_HIGH).filter(|n| n % 12 == pc % 12) {
        let d = n.abs_diff(near);
        if d < best.0 {
            best = (d, n);
        }
    }
    best.1
}

fn in_bass(n: i16) -> bool {
    (i16::from(BASS_LOW)..=i16::from(BASS_HIGH)).contains(&n)
}

/// An approach into root `r` from chord `ch`: a half step above or below, a step of `ch`'s scale, or `r`'s fifth.
fn approach(rng: &mut GenRng, ch: Chord, r: u8, last: u8) -> u8 {
    let target = i16::from(nearest(r, last));
    let mut offs = [0i16; 4];
    let mut n = 0;
    match rng.weighted(&[40, 30, 30]) {
        0 => {
            offs[..2].copy_from_slice(&[1, -1]);
            n = 2;
        }
        1 => {
            for d in [-2i16, -1, 1, 2] {
                if ch.in_scale((target + d).rem_euclid(12) as u8) {
                    offs[n] = d;
                    n += 1;
                }
            }
            if n == 0 {
                offs[..2].copy_from_slice(&[1, -1]);
                n = 2;
            }
        }
        _ => {
            offs[..2].copy_from_slice(&[7, -5]);
            n = 2;
        }
    }
    let first = rng.below(n as u32) as usize;
    // The drawn one if in range, else the others in turn (a half step or the fifth always fits one way).
    for k in 0..n {
        let d = offs[(first + k) % n];
        if in_bass(target + d) {
            return (target + d) as u8;
        }
        if in_bass(target - d) && d.abs() <= 2 {
            return (target - d) as u8;
        }
    }
    if in_bass(target + 1) {
        (target + 1) as u8
    } else {
        (target - 1) as u8
    }
}

/// A middle beat: a chord tone (weight 2) or scale tone (1) within a major third of the last note, not repeating it.
fn middle(rng: &mut GenRng, ch: Chord, last: u8) -> u8 {
    let mut notes = [0u8; 8];
    let mut weights = [0u8; 8];
    let mut n = 0;
    for d in [-4i16, -3, -2, -1, 1, 2, 3, 4] {
        let note = i16::from(last) + d;
        if !in_bass(note) {
            continue;
        }
        let note = note as u8;
        let w = if ch.is_chord_tone(note) {
            2
        } else if ch.in_scale(note) {
            1
        } else {
            0
        };
        if w > 0 {
            notes[n] = note;
            weights[n] = w;
            n += 1;
        }
    }
    if n == 0 {
        return nearest(ch.root, last);
    }
    notes[rng.weighted(&weights[..n]).min(n - 1)]
}

/// One bar of walking bass (SPEC §13.15.9): `beats` the chord on each beat, `next` the chord on the next bar's
/// beat 1, `prev` the note before. Quarter notes: a chord's first beat is a chord tone (the root `ROOT_PERCENT` of
/// the time); the beat before a change (and beat 4) approaches the next root by a half step, a scale step or its
/// fifth; the beats between are chord or scale tones near the last note. Range `BASS_LOW..=BASS_HIGH`.
pub fn walk(rng: &mut GenRng, beats: [Chord; 4], next: Chord, prev: Option<u8>) -> [u8; 4] {
    let mut last = prev.unwrap_or(BASS_HOME).clamp(BASS_LOW, BASS_HIGH);
    let mut out = [0u8; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let ch = beats[i];
        let after = beats.get(i + 1).copied().unwrap_or(next);
        let starts = i == 0 || beats[i - 1] != ch;
        let note = if starts {
            let tones = ch.quality.chord_tones();
            let pc = if rng.chance(ROOT_PERCENT) {
                ch.root
            } else {
                ch.pc(if rng.chance(50) { tones[1] } else { tones[2] })
            };
            nearest(pc, last)
        } else if i == 3 || after != ch {
            approach(rng, ch, after.root, last)
        } else {
            middle(rng, ch, last)
        };
        *slot = note;
        last = note;
    }
    out
}

/// One bar of the two-feel (SPEC §13.15.9: heads and ballads): half notes, the root on beat 1 and on beat 3 the
/// fifth, or the new chord's root when the chord changes there.
pub fn two_feel(beats: [Chord; 4], prev: Option<u8>) -> [u8; 2] {
    let last = prev.unwrap_or(BASS_HOME).clamp(BASS_LOW, BASS_HIGH);
    let a = nearest(beats[0].root, last);
    let b = if beats[2] != beats[0] {
        nearest(beats[2].root, a)
    } else {
        nearest(beats[0].pc(beats[0].quality.chord_tones()[2]), a)
    };
    [a, b]
}

/// Triplet eighths in a 4/4 bar: comping positions are `beat * 3 + k`, k = 0 on the beat, 2 the swung "and".
pub const COMP_SLOTS: u8 = 12;

/// One bar of comping: bit p = a stab of the voicing at triplet eighth p.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comp {
    pub hits: u16,
}

/// The comping cells: Charleston (1, "and" of 2), reverse Charleston ("and" of 1, 3), a held chord on 1, "and" of
/// 2 + anticipation ("and" of 4), anticipation alone, "and" of 3, and two three-stab cells.
pub const COMP_CELLS: [u16; 8] = [
    1 << 0 | 1 << 5,
    1 << 2 | 1 << 6,
    1 << 0,
    1 << 5 | 1 << 11,
    1 << 11,
    1 << 8,
    1 << 0 | 1 << 5 | 1 << 9,
    1 << 2 | 1 << 8 | 1 << 11,
];
/// Cell weights while the lead plays (sparser) and in its rests (busier: call and answer).
const COMP_BUSY: [u8; 8] = [3, 2, 4, 1, 3, 3, 0, 0];
const COMP_FREE: [u8; 8] = [4, 3, 1, 3, 1, 1, 3, 3];

impl Comp {
    pub fn count(&self) -> u32 {
        (self.hits & 0x0FFF).count_ones()
    }

    pub fn has(&self, p: u8) -> bool {
        p < COMP_SLOTS && self.hits & (1 << p) != 0
    }

    /// A stab on the "and" of 4 anticipates the next bar: the wiring voices it on the next chord.
    pub fn anticipates(&self) -> bool {
        self.has(11)
    }
}

/// One bar of comping (SPEC §13.15.9): 1–3 stabs on a Charleston or anticipation cell, never every beat; sparser
/// while the lead plays.
pub fn comp_bar(rng: &mut GenRng, lead_playing: bool) -> Comp {
    let w = if lead_playing { &COMP_BUSY } else { &COMP_FREE };
    Comp {
        hits: COMP_CELLS[rng.weighted(w).min(COMP_CELLS.len() - 1)],
    }
}

/// Where triplet eighth `p` (0–11) lands on the sequencer's 1/16 grid, for a pattern whose own swing is 50 %:
/// (step, `Step::offset` in 2-tick units). The "and" (p % 3 = 2) sits at `swing_permille` of the beat (667 = the
/// triplet's third step; 500 straight; lighter swing above 200 BPM in between), on the even step 2 of the beat so
/// the sequencer's swing (odd steps) never moves it; p % 3 = 1 is the triplet's middle, 80 ticks after step 1.
pub fn comp_step(p: u8, swing_permille: u16) -> (u8, i8) {
    use crate::seq::clock::{PPQN, STEP_TICKS};
    let p = p.min(COMP_SLOTS - 1);
    let beat = p / 3;
    match p % 3 {
        0 => (beat * 4, 0),
        1 => (beat * 4 + 1, ((PPQN / 3 - STEP_TICKS) / 2) as i8),
        _ => {
            let at = u32::from(swing_permille.clamp(500, 750)) * PPQN / 1000;
            (beat * 4 + 2, ((at - 2 * STEP_TICKS) / 2) as i8)
        }
    }
}

/// A jazz track's variant (SPEC §13.15.9), drawn by the plan per track. The waltz is not one: it is a meter, only on
/// request (`m=34`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Medium,
    Up,
    Ballad,
    Bossa,
}

impl Variant {
    pub const ALL: [Variant; 4] = [Variant::Medium, Variant::Up, Variant::Ballad, Variant::Bossa];
    /// How often the plan draws each (%, `ALL` order): medium swing 45, up-tempo 20, ballad 20, bossa 15.
    pub const WEIGHTS: [u8; 4] = [45, 20, 20, 15];

    /// The tempo range (BPM).
    pub const fn tempo(self) -> (u32, u32) {
        match self {
            Variant::Medium => (110, 170),
            Variant::Up => (180, 240),
            Variant::Ballad => (56, 80),
            Variant::Bossa => (120, 150),
        }
    }

    /// A variant at `WEIGHTS`, among those whose tempo range meets `lo..=hi` (all of them when none does).
    pub fn draw(rng: &mut GenRng, (lo, hi): (u32, u32)) -> Variant {
        let meets = |v: Variant| v.tempo().0 <= hi && v.tempo().1 >= lo;
        let any = Variant::ALL.iter().any(|&v| meets(v));
        let w: [u8; 4] = core::array::from_fn(|k| {
            if !any || meets(Variant::ALL[k]) {
                Variant::WEIGHTS[k]
            } else {
                0
            }
        });
        Variant::ALL[rng.weighted(&w).min(3)]
    }

    /// Where a swung "and" falls, ‰ of the beat (`comp_step`): the triplet's third step (667) up to 200 BPM, lighter
    /// above (580 at 240); a bossa straight (500).
    pub fn swing(self, bpm: u32) -> u16 {
        if self == Variant::Bossa {
            return 500;
        }
        let over = bpm.clamp(200, 240) - 200;
        (667 - over * 87 / 40) as u16
    }
}

/// The head's changes for the composer (a `Changes` packed to a byte a slot) and their voicings (`grip_path`'s
/// grips): what a jazz track keeps between bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chart {
    chords: [u8; MAX_SLOTS],
    grips: [u8; MAX_SLOTS],
    len: u8,
}

impl Default for Chart {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Chart {
    pub const EMPTY: Chart = Chart {
        chords: [0; MAX_SLOTS],
        grips: [0; MAX_SLOTS],
        len: 0,
    };

    /// `changes` voiced as a whole (`grip_path`).
    pub fn new(changes: &Changes) -> Chart {
        let mut c = Chart::EMPTY;
        let n = changes.len_slots().min(MAX_SLOTS);
        for (k, s) in changes.slots().iter().take(n).enumerate() {
            let q = Quality::ALL.iter().position(|&q| q == s.chord.quality).unwrap_or(0) as u8;
            c.chords[k] = (s.chord.root % 12) | (q << 4);
        }
        c.grips = grip_path(changes);
        c.len = n as u8;
        c
    }

    pub fn len_slots(&self) -> usize {
        usize::from(self.len)
    }

    /// The chord in slot `i` (wrapping; Cmaj7 when empty).
    pub fn chord(&self, i: usize) -> Chord {
        let b = self.chords.get(i % self.len_slots().max(1)).copied().unwrap_or(0);
        Chord::new(b & 15, Quality::ALL[usize::from(b >> 4) % Quality::ALL.len()])
    }

    /// The left hand's voicing in slot `i` (wrapping).
    pub fn voicing(&self, i: usize) -> Voicing {
        let k = i % self.len_slots().max(1);
        grip(self.chord(k), self.grips.get(k).copied().unwrap_or(0))
    }
}

/// The lines' register (head and solos, SPEC §13.15.9).
pub const LINE_LOW: u8 = 58;
pub const LINE_HIGH: u8 = 84;

/// One note of a line: its triplet eighth in the bar (`comp_step` places it), note, velocity and length in triplet
/// eighths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineNote {
    pub slot: u8,
    pub note: u8,
    pub velocity: u8,
    pub len: u8,
}

/// A bar of a line: up to one note per triplet eighth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub notes: [LineNote; COMP_SLOTS as usize],
    pub n: u8,
}

impl Line {
    pub const EMPTY: Line = Line {
        notes: [LineNote {
            slot: 0,
            note: 0,
            velocity: 0,
            len: 0,
        }; COMP_SLOTS as usize],
        n: 0,
    };

    pub fn notes(&self) -> &[LineNote] {
        self.notes.get(..usize::from(self.n)).unwrap_or(&[])
    }
}

const fn slots(list: &[u8]) -> u16 {
    let mut m = 0u16;
    let mut i = 0;
    while i < list.len() {
        m |= 1 << list[i];
        i += 1;
    }
    m
}

/// The head's rhythms (triplet eighths) by place in its 4-bar phrase: a call, its end (a long last note), the answer
/// (calls again), and the breath (one long note, then rest; now and then a pickup into the next phrase).
const HEAD_CALL: [u16; 6] = [
    slots(&[0, 2, 3, 5, 6]),
    slots(&[0, 3, 5, 6, 9]),
    slots(&[2, 3, 5, 6, 8]),
    slots(&[0, 2, 3, 6, 9, 11]),
    slots(&[0, 1, 2, 3, 6]),
    slots(&[0, 3, 6, 8, 9]),
];
const HEAD_END: [u16; 4] = [slots(&[0, 2, 3]), slots(&[0, 3, 5]), slots(&[2, 3, 6]), slots(&[0, 6])];
const HEAD_BREATH: [u16; 4] = [slots(&[0]), slots(&[0]), slots(&[0, 11]), slots(&[2])];

/// Whether triplet eighth `slot` is on a strong beat: 1 and 3 in 4/4, 1 in 3/4.
pub fn strong_slot(slot: u8, beats: u8) -> bool {
    slot == 0 || (beats == 4 && slot == 6)
}

/// The note nearest `near` (ties: the lower) whose pitch class passes `ok`, in `LINE_LOW..=LINE_HIGH`.
fn nearest_line(near: u8, ok: impl Fn(u8) -> bool) -> u8 {
    let mut best = (u8::MAX, near.clamp(LINE_LOW, LINE_HIGH));
    for n in LINE_LOW..=LINE_HIGH {
        let d = n.abs_diff(near);
        if ok(n) && d < best.0 {
            best = (d, n);
        }
    }
    best.1
}

/// `from` moved `steps` notes of `chord`'s scale up (or down), within the line's register.
fn scale_steps(chord: Chord, from: u8, steps: i8) -> u8 {
    let mut n = from.clamp(LINE_LOW, LINE_HIGH);
    let mut left = steps.unsigned_abs();
    while left > 0 {
        let next = if steps > 0 {
            n.saturating_add(1)
        } else {
            n.saturating_sub(1)
        };
        if !(LINE_LOW..=LINE_HIGH).contains(&next) {
            break;
        }
        n = next;
        if chord.in_scale(n) {
            left -= 1;
        }
    }
    n
}

/// A bar of a line (SPEC §13.15.9) on the triplet eighths of `rhythm` (below `beats` × 3): each note follows
/// `contour` (scale steps from `center` on the chord-scale of its beat's chord, `chords`); on a strong beat it is the
/// nearest chord tone (the solos: on every beat), else a scale tone; the note before a chord tone on a beat is now
/// and then its chromatic neighbour (an approach), or with the one before it an enclosure (the scale step above,
/// then the half step below). Each note lasts to the next; the last `last_len` triplet eighths (at most to the
/// bar's end).
#[allow(clippy::too_many_arguments)]
pub fn line_bar(
    rng: &mut GenRng,
    rhythm: u16,
    contour: &[i8],
    chords: [Chord; 4],
    center: u8,
    beats: u8,
    every_beat: bool,
    last_len: u8,
) -> Line {
    let end = (beats.clamp(1, 4) * 3).min(COMP_SLOTS);
    let mut line = Line::EMPTY;
    let mut n = 0usize;
    let mut prev: Option<u8> = None;
    for slot in (0..end).filter(|&p| rhythm & (1 << p) != 0) {
        let chord = chords[usize::from(slot / 3) % 4];
        let c = contour.get(n).copied().unwrap_or(0).clamp(-7, 7);
        let target = scale_steps(chord, center, c);
        let on_beat = if every_beat {
            slot.is_multiple_of(3)
        } else {
            strong_slot(slot, beats)
        };
        let note = if on_beat {
            nearest_line(target, |m| chord.is_chord_tone(m))
        } else {
            // A scale tone, not the note before again.
            let t = nearest_line(target, |m| chord.in_scale(m) && Some(m) != prev);
            if Some(t) == prev { scale_steps(chord, t, 1) } else { t }
        };
        let accent = if slot % 3 == 2 { 6 } else { 0 };
        if let Some(l) = line.notes.get_mut(n) {
            *l = LineNote {
                slot,
                note,
                velocity: 72 + rng.below(16) as u8 + accent,
                len: 1,
            };
        }
        prev = Some(note);
        n += 1;
    }
    line.n = n as u8;
    // Approaches and enclosures into the chord tones on the beats (from notes that aren't such targets themselves).
    let target = |slot: u8| {
        if every_beat {
            slot.is_multiple_of(3)
        } else {
            strong_slot(slot, beats)
        }
    };
    for k in 1..n {
        let (a, b) = (line.notes[k - 1], line.notes[k]);
        let chord = chords[usize::from(b.slot / 3) % 4];
        if !target(b.slot) || target(a.slot) || b.slot - a.slot > 3 {
            continue;
        }
        let below = b.note.saturating_sub(1).max(LINE_LOW);
        let above = (b.note + 1).min(LINE_HIGH);
        let before = line.notes[k.saturating_sub(2)];
        if k >= 2 && !target(before.slot) && before.slot + 3 >= a.slot && rng.chance(20) {
            let up = scale_steps(chord, b.note, 1);
            if up != b.note && below != b.note {
                line.notes[k - 2].note = up;
                line.notes[k - 1].note = below;
            }
        } else if rng.chance(35) {
            let from_below = a.note <= b.note;
            let n2 = if from_below { below } else { above };
            if n2 != b.note {
                line.notes[k - 1].note = n2;
            }
        }
    }
    for k in 0..n {
        let next = line
            .notes
            .get(k + 1)
            .filter(|_| k + 1 < n)
            .map_or_else(|| (line.notes[k].slot + last_len.max(1)).min(end), |x| x.slot);
        line.notes[k].len = next.saturating_sub(line.notes[k].slot).max(1);
    }
    line
}

/// One bar of the head (SPEC §13.15.9) at place `phrase_pos` (0–3) of its 4-bar phrase: a call, its end on a long
/// note, the answer, a breath; chord tones on the strong beats, approach notes and enclosures, around `center`.
pub fn head_bar(rng: &mut GenRng, chords: [Chord; 4], phrase_pos: u32, center: u8, beats: u8) -> Line {
    let (rhythm, last) = match phrase_pos % 4 {
        0 | 2 => (*rng.pick(&HEAD_CALL).unwrap_or(&HEAD_CALL[0]), 3),
        1 => (*rng.pick(&HEAD_END).unwrap_or(&HEAD_END[0]), 12),
        _ => (*rng.pick(&HEAD_BREATH).unwrap_or(&HEAD_BREATH[0]), 6),
    };
    let mask = (1u16 << (beats.clamp(1, 4) * 3)) - 1;
    let rhythm = if rhythm & mask == 0 { 1 } else { rhythm & mask };
    let contour = super::pink::Pink::new().melody(4, 12, rng);
    line_bar(rng, rhythm, &contour.degrees[..12], chords, center, beats, false, last)
}

/// The solos' rhythm per beat (triplet eighths 0–2 of the beat) and weights: two swung 8ths, a triplet, a quarter,
/// the "and" alone, a rest.
const SOLO_BEATS: [(u16, u8); 5] = [(0b101, 50), (0b111, 10), (0b001, 8), (0b100, 12), (0, 20)];

/// One bar of a solo (SPEC §13.15.9): 8th-note lines with triplets and rests, from `contour` (a chaotic generator's
/// scale degrees) over the chord-scales, chord tones on the beats, approaches and enclosures; silent from beat
/// `rest_from` on (a breath between phrases).
pub fn solo_bar(rng: &mut GenRng, contour: &[i8], chords: [Chord; 4], center: u8, beats: u8, rest_from: u8) -> Line {
    let mut rhythm = 0u16;
    for b in 0..beats.clamp(1, 4).min(rest_from) {
        let w: [u8; 5] = core::array::from_fn(|k| SOLO_BEATS[k].1);
        rhythm |= SOLO_BEATS[rng.weighted(&w).min(4)].0 << (3 * b);
    }
    line_bar(rng, rhythm, contour, chords, center, beats, true, 2)
}

/// The bass note of pitch class `pc` nearest `near` in its range (`BASS_LOW..=BASS_HIGH`).
pub fn bass_note(pc: u8, near: u8) -> u8 {
    nearest(pc, near)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seq::clock::{PPQN, STEP_TICKS};
    use crate::seq::hash::{derive, tag};

    fn rng(seed: u32, what: &str) -> GenRng {
        GenRng::new(derive(seed, tag(what), 0))
    }

    /// The changes of seed `s`: AABA (major or minor) or two blues choruses, in a drawn key.
    fn changes(s: u32) -> Changes {
        let mut r = rng(s, "changes");
        let key = r.below(12) as u8;
        match s % 3 {
            0 => aaba(&mut r, key, false),
            1 => aaba(&mut r, key, true),
            _ => {
                let mut c = blues(&mut r, key);
                let second = blues(&mut r, key);
                c.append(&second);
                c
            }
        }
    }

    /// (first slot, length) of each chord.
    fn runs(c: &Changes) -> Vec<(usize, usize)> {
        let mut v = Vec::new();
        let mut i = 0;
        while i < c.len_slots() {
            let n = c.run_len(i);
            v.push((i, n));
            i += n;
        }
        v
    }

    // REQ: GEN-15
    #[test]
    fn qualities_have_their_tones_extensions_and_chord_scales() {
        for q in Quality::ALL {
            let ch = Chord::new(0, q);
            let r = q.rootless();
            assert!(!r.contains(&0), "{q:?}: rootless");
            assert!(r.contains(&q.third()) && r.contains(&q.seventh()), "{q:?}: 3rd and 7th");
            for s in r {
                assert!(
                    s == q.third() || s == q.seventh() || q.extensions().contains(&s),
                    "{q:?}: {s} is 3rd, 7th or extension"
                );
            }
            for &s in q.chord_tones().iter().chain(q.extensions()) {
                assert!(q.scale().contains(s), "{q:?}: {s} in its chord-scale");
            }
            assert!(ch.is_chord_tone(q.third()) && !ch.is_chord_tone(1));
        }
        assert_eq!(Quality::Maj7.scale(), IONIAN);
        assert_eq!(Quality::Min7.scale(), DORIAN_SCALE);
        assert_eq!(Quality::Dom7.scale(), MIXOLYDIAN_SCALE);
        assert_eq!(Quality::Alt.scale(), ALTERED);
        assert_eq!(Quality::HalfDim.scale(), LOCRIAN_NAT2);
        assert_eq!(Quality::Dom7Flat9.scale(), HALF_WHOLE);
        assert_eq!(Quality::Dim7.scale(), WHOLE_HALF);
        assert_eq!(Quality::Dom7Flat9.extensions()[0], 1, "♭9");
        assert_eq!(Quality::Dom7Sharp9.rootless()[2], 3, "♯9");
        assert!(Quality::ALL.iter().filter(|q| q.is_dominant()).count() == 6);
    }

    // REQ: GEN-15
    #[test]
    fn every_two_five_resolves_or_is_substituted_as_drawn() {
        for s in 0..600 {
            let c = changes(s);
            let rs = runs(&c);
            for (k, &(i, _)) in rs.iter().enumerate() {
                let x = c.slot(i);
                let (nx, nn) = rs[(k + 1) % rs.len()];
                let next = c.slot(nx);
                let t = x.target;
                let (root, q) = (x.chord.root, x.chord.quality);
                let resolves = next.chord.root == t;
                match x.func {
                    Func::Two => {
                        assert_eq!(root, (t + 2) % 12, "{s}: ii of {t}");
                        assert!(
                            matches!(next.func, Func::Five | Func::Tritone | Func::Backdoor) && next.target == t,
                            "{s} {k}: ii → V"
                        );
                    }
                    Func::BackdoorFour => {
                        assert_eq!((root, next.func, next.target), ((t + 5) % 12, Func::Backdoor, t), "{s}");
                    }
                    Func::Five | Func::Secondary | Func::Applied => {
                        assert!(
                            q.is_dominant() && root == (t + 7) % 12 && resolves,
                            "{s} {k}: {x:?} → {next:?}"
                        );
                    }
                    Func::Tritone => assert!(q.is_dominant() && root == (t + 1) % 12 && resolves, "{s}: {x:?}"),
                    Func::Backdoor => assert!(q.is_dominant() && root == (t + 10) % 12 && resolves, "{s}: {x:?}"),
                    Func::Tonic | Func::Other => {}
                }
                let _ = nn;
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn the_blues_has_twelve_bars_and_aaba_thirty_two() {
        for s in 0..200 {
            let key = (s % 12) as u8;
            let b = blues(&mut rng(s, "blues"), key);
            assert_eq!(b.bars(), 12, "{s}");
            assert_eq!(b.chord_at(0, 0), b.slot(0).chord);
            assert_eq!(
                (b.chord_at(0, 0).root, b.slot(0).func),
                (key, Func::Tonic),
                "{s}: bar 1 I7"
            );
            assert!(b.chord_at(0, 0).quality.is_dominant());
            assert_eq!(b.chord_at(4, 0).root, (key + 5) % 12, "{s}: bar 5 IV7");
            assert_eq!(b.chord_at(6, 0).root, key, "{s}: bar 7 I7");
            assert!(
                matches!(b.slot(16).func, Func::Two | Func::BackdoorFour),
                "{s}: bar 9 ii"
            );
            assert!(
                matches!(b.slot(18).func, Func::Five | Func::Tritone | Func::Backdoor),
                "{s}: bar 10 V"
            );
            for m in [false, true] {
                let a = aaba(&mut rng(s, "aaba"), key, m);
                assert_eq!(a.bars(), 32, "{s}");
                for sec in [0, 8, 24] {
                    let x = a.slot(sec * SLOTS_PER_BAR);
                    assert_eq!((x.func, x.chord.root), (Func::Tonic, key), "{s}: A starts home");
                }
                assert_ne!(a.chord_at(16, 0).root, key, "{s}: the bridge starts away from home");
                // The A sections share bars 1–2 (substitutions only touch dominants and ii's after them).
                assert_eq!(a.chord_at(0, 0), a.chord_at(8, 0));
                assert_eq!(a.chord_at(0, 0), a.chord_at(24, 0));
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn substitutions_come_at_their_rates() {
        let (mut fives, mut tri, mut back, mut sec, mut miss) = (0, 0, 0, 0, 0);
        for s in 0..1500 {
            let c = changes(s);
            let rs = runs(&c);
            for (k, &(i, n)) in rs.iter().enumerate() {
                match c.slot(i).func {
                    Func::Five => fives += 1,
                    Func::Tritone => (fives, tri) = (fives + 1, tri + 1),
                    Func::Backdoor => (fives, back) = (fives + 1, back + 1),
                    Func::Secondary => sec += 1,
                    Func::Tonic if n >= 4 && rs.get(k + 1).is_some_and(|&(j, _)| c.slot(j).func == Func::Two) => {
                        miss += 1;
                    }
                    _ => {}
                }
            }
        }
        let pct = |a: u32, b: u32| 100.0 * a as f32 / b as f32;
        let (t, b, s) = (pct(tri, fives), pct(back, fives), pct(sec, sec + miss));
        assert!(fives > 5000 && sec + miss > 1500, "{fives} {sec} {miss}");
        assert!((22.0..=28.0).contains(&t), "tritone {t} %");
        assert!((8.0..=12.0).contains(&b), "backdoor {b} %");
        assert!((26.0..=34.0).contains(&s), "secondary {s} %");
    }

    // REQ: GEN-15
    #[test]
    fn changes_are_deterministic_and_the_a_sections_share_theirs() {
        assert_eq!(changes(42), changes(42));
        assert_ne!(changes(42), changes(45));
        let subs = [Func::Tritone, Func::Backdoor, Func::BackdoorFour, Func::Secondary];
        let mut compared = 0;
        for s in 0..200 {
            let c = aaba(&mut rng(s, "aaba"), (s % 12) as u8, s % 2 == 0);
            // A1, A2, A3: bars 1–6 the same chords, where no substitution was drawn.
            for k in 0..12 {
                let a = [0, 16, 48].map(|base| c.slot(base + k));
                if a.iter().any(|x| subs.contains(&x.func)) {
                    continue;
                }
                compared += 1;
                assert!(a[1] == a[0] && a[2] == a[0], "{s} slot {k}: {a:?}");
            }
        }
        assert!(compared > 1500, "{compared}");
    }

    /// Voices every chord change of seed `s`, calling `f(prev, chord, voicing)`.
    fn voice_all(s: u32, mut f: impl FnMut(Option<(Chord, Voicing)>, Chord, Voicing)) {
        let c = changes(s);
        let vs = voice_changes(&c);
        let mut prev = None;
        for (i, _) in runs(&c) {
            let ch = c.slot(i).chord;
            let v = vs[i];
            f(prev, ch, v);
            prev = Some((ch, v));
        }
    }

    // REQ: GEN-15
    #[test]
    fn rootless_voicings_have_no_root_and_move_each_voice_at_most_four_semitones() {
        let (mut changes_seen, mut worst, mut ab) = (0, 0, 0);
        for s in 0..400 {
            voice_all(s, |prev, ch, v| {
                let q = ch.quality;
                for &n in &v.notes {
                    let a = ch.above(n);
                    assert!((LH_LOW..=LH_HIGH).contains(&n), "{s}: {n} in range");
                    assert_ne!(a, 0, "{s}: no root in {ch:?} {v:?}");
                    assert!(
                        a == q.third() || a == q.seventh() || q.extensions().contains(&a),
                        "{s}: {ch:?} {a}"
                    );
                }
                assert!(v.notes.windows(2).all(|w| w[0] < w[1]));
                let first = v.notes[0] % 12;
                let close = v.notes[3] - v.notes[0] < 12;
                ab += u32::from(close && (first == ch.pc(q.third()) || first == ch.pc(q.seventh())));
                if let Some((_, p)) = prev {
                    let m = v
                        .notes
                        .iter()
                        .zip(p.notes)
                        .map(|(&a, b)| a.abs_diff(b))
                        .max()
                        .unwrap_or(0);
                    worst = worst.max(m);
                    changes_seen += 1;
                    assert!(m <= MAX_MOVE, "{s}: {p:?} → {ch:?} {v:?} moves {m}");
                }
            });
        }
        assert!(changes_seen > 5000 && worst > 0, "{changes_seen} {worst}");
        assert!(ab * 10 > changes_seen * 6, "mostly A/B forms: {ab} of {changes_seen}");
        // Without a previous chord: an A or B form near middle C.
        let v = rootless(Chord::new(7, Quality::Dom7), None);
        assert!(v.notes[0] % 12 == 11 || v.notes[0] % 12 == 5, "{v:?}");
    }

    // REQ: GEN-15
    #[test]
    fn a_dominants_seventh_falls_a_step_into_the_next_third() {
        let mut checked = 0;
        for s in 0..400 {
            voice_all(s, |prev, ch, v| {
                let Some((pc, pv)) = prev else { return };
                if !pc.quality.is_dominant() || pc.pc(5) != ch.root {
                    return;
                }
                let sev = pv.notes.iter().copied().find(|n| n % 12 == pc.pc(pc.quality.seventh()));
                let Some(sev) = sev else {
                    panic!("{s}: {pc:?} {pv:?} lacks its 7th")
                };
                let third = ch.pc(ch.quality.third());
                if sev.saturating_sub(2) < LH_LOW {
                    return;
                }
                checked += 1;
                assert!(
                    v.notes
                        .iter()
                        .any(|&n| n % 12 == third && (1..=2).contains(&(sev - n.min(sev)))),
                    "{s}: {pc:?} {pv:?} → {ch:?} {v:?}"
                );
            });
        }
        assert!(checked > 1000, "{checked}");
        // G7 → Cmaj7 by hand: F falls to E.
        let g7 = Chord::new(7, Quality::Dom7);
        let c = Chord::new(0, Quality::Maj7);
        for g in [
            Voicing {
                notes: [53, 57, 59, 64],
            },
            Voicing {
                notes: [59, 64, 65, 69],
            },
        ] {
            let Some(f) = g.notes.iter().find(|n| *n % 12 == 5) else {
                continue;
            };
            let v = rootless(c, Some((g7, g)));
            assert!(v.notes.contains(&(f - 1)), "{g:?} → {v:?}");
        }
    }

    /// Walks every bar of seed `s`, calling `f(bar's beats, next chord, notes)`.
    fn walk_all(s: u32, mut f: impl FnMut([Chord; 4], Chord, [u8; 4])) {
        let c = changes(s);
        let mut r = rng(s, "walk");
        let mut prev = None;
        for bar in 0..c.bars() {
            let beats = c.beats(bar);
            let next = c.chord_at(bar + 1, 0);
            let notes = walk(&mut r, beats, next, prev);
            f(beats, next, notes);
            prev = Some(notes[3]);
        }
    }

    // REQ: GEN-15
    #[test]
    fn walking_bass_has_chord_tones_on_one_and_approaches_each_change() {
        let (mut ones, mut roots, mut approaches) = (0, 0, 0);
        for s in 0..300 {
            walk_all(s, |beats, next, notes| {
                assert_eq!(notes.len(), 4);
                for (i, &n) in notes.iter().enumerate() {
                    assert!((BASS_LOW..=BASS_HIGH).contains(&n), "{s}: {n}");
                    let ch = beats[i];
                    let after = beats.get(i + 1).copied().unwrap_or(next);
                    if i == 0 || beats[i - 1] != ch {
                        assert!(ch.is_chord_tone(n), "{s}: beat {i} {n} in {ch:?}");
                        if i == 0 {
                            ones += 1;
                            roots += u32::from(n % 12 == ch.root);
                        }
                    } else if i == 3 || after != ch {
                        let d = (n % 12 + 12 - after.root) % 12;
                        assert!([1, 2, 10, 11, 5, 7].contains(&d), "{s}: beat {i} {n} → {after:?}");
                        approaches += 1;
                    } else {
                        assert!(ch.in_scale(n), "{s}: middle beat {n} in {ch:?}'s scale");
                    }
                }
            });
        }
        let pct = 100.0 * roots as f32 / ones as f32;
        assert!((70.0..=90.0).contains(&pct), "root on 1: {pct} %");
        assert!(approaches > 10_000, "{approaches}");
    }

    // REQ: GEN-15
    #[test]
    fn walking_bass_moves_mostly_by_step_and_the_two_feel_plays_root_and_fifth() {
        let (mut steps, mut leaps) = (0, 0);
        for s in 0..100 {
            walk_all(s, |_, _, notes| {
                for w in notes.windows(2) {
                    if w[0].abs_diff(w[1]) <= 4 {
                        steps += 1
                    } else {
                        leaps += 1
                    }
                }
            });
        }
        assert!(steps > 3 * leaps, "{steps} {leaps}");
        let c7 = Chord::new(0, Quality::Dom7);
        let f7 = Chord::new(5, Quality::Dom7);
        let [a, b] = two_feel([c7; 4], Some(40));
        assert_eq!((a % 12, b % 12), (0, 7));
        let [a, b] = two_feel([c7, c7, f7, f7], Some(30));
        assert_eq!((a, b % 12), (36, 5));
        assert!([a, b].iter().all(|n| (BASS_LOW..=BASS_HIGH).contains(n)));
    }

    // REQ: GEN-15
    #[test]
    fn comping_plays_one_to_three_stabs_and_fewer_under_the_lead() {
        let mut r = rng(1, "comp");
        let (mut busy, mut free) = (0, 0);
        for _ in 0..2000 {
            for lead in [true, false] {
                let c = comp_bar(&mut r, lead);
                assert!((1..=3).contains(&c.count()), "{c:?}");
                assert!(!(0..4).all(|b| c.has(b * 3)), "never every beat");
                assert_eq!(c.anticipates(), c.hits & (1 << 11) != 0);
                if lead { busy += c.count() } else { free += c.count() }
            }
        }
        assert!(busy * 5 < free * 4, "{busy} {free}");
        assert!(COMP_CELLS.contains(&(1 | 1 << 5)), "Charleston");
    }

    // REQ: GEN-15
    #[test]
    fn swung_off_beats_land_on_the_triplets_third_step() {
        let ticks = |(step, off): (u8, i8)| i32::from(step) * STEP_TICKS as i32 + 2 * i32::from(off);
        let beat = PPQN as i32;
        for b in 0..4 {
            let p = b as u8 * 3;
            assert_eq!(ticks(comp_step(p, 667)), b * beat);
            assert_eq!(
                ticks(comp_step(p + 2, 667)),
                b * beat + 2 * beat / 3,
                "the third triplet"
            );
            assert_eq!(ticks(comp_step(p + 1, 667)), b * beat + beat / 3);
            assert_eq!(ticks(comp_step(p + 2, 500)), b * beat + beat / 2, "straight");
            assert_eq!(
                comp_step(p + 2, 600).0 % 2,
                0,
                "an even step: the sequencer's swing leaves it"
            );
        }
    }

    // REQ: GEN-15
    #[test]
    fn variants_have_their_rates_tempos_and_swing() {
        let mut n = [0u32; 4];
        let mut r = rng(1, "variant");
        for _ in 0..4000 {
            let v = Variant::draw(&mut r, (0, u32::MAX));
            n[Variant::ALL.iter().position(|&x| x == v).unwrap()] += 1;
        }
        // SPEC §13.15.9: medium swing 45 %, up-tempo 20 %, ballad 20 %, bossa 15 %.
        for (k, &w) in [45u8, 20, 20, 15].iter().enumerate() {
            let percent = n[k] as f32 / 40.0;
            assert!(
                (percent - f32::from(w)).abs() < 3.0,
                "{:?} {percent} %",
                Variant::ALL[k]
            );
        }
        // Only the variants that meet a range.
        for _ in 0..200 {
            assert!(matches!(Variant::draw(&mut r, (56, 90)), Variant::Ballad));
            assert!(matches!(Variant::draw(&mut r, (175, 200)), Variant::Up));
        }
        assert_eq!(Variant::Medium.tempo(), (110, 170));
        assert_eq!(
            (Variant::Ballad.tempo(), Variant::Up.tempo(), Variant::Bossa.tempo()),
            ((56, 80), (180, 240), (120, 150))
        );
        // The triplet's third step up to 200 BPM, lighter above, a bossa straight.
        assert_eq!((Variant::Medium.swing(140), Variant::Up.swing(200)), (667, 667));
        assert!(Variant::Up.swing(220) < 667 && Variant::Up.swing(240) == 580);
        assert_eq!(Variant::Bossa.swing(130), 500);
    }

    // REQ: GEN-15
    #[test]
    fn a_chart_keeps_the_changes_and_their_voicings() {
        for s in 0..40 {
            let c = changes(s);
            let chart = Chart::new(&c);
            let v = voice_changes(&c);
            assert_eq!(chart.len_slots(), c.len_slots());
            for (i, vi) in v.iter().enumerate().take(c.len_slots()) {
                assert_eq!(chart.chord(i), c.slot(i).chord, "seed {s} slot {i}");
                assert_eq!(chart.voicing(i), *vi, "seed {s} slot {i}");
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn lines_land_on_chord_tones_and_approach_them() {
        let (mut approaches, mut notes) = (0, 0);
        for s in 0..300 {
            let c = changes(s);
            let mut r = rng(s, "line");
            let bar = r.below(c.bars() as u32) as usize;
            let chords = c.beats(bar);
            let center = 62 + r.below(9) as u8;
            let head = s % 2 == 0;
            let line = if head {
                head_bar(&mut r, chords, s % 4, center, 4)
            } else {
                let contour: Vec<i8> = (0..12).map(|_| r.below(9) as i8 - 4).collect();
                solo_bar(&mut r, &contour, chords, center, 4, 4)
            };
            let ns = line.notes();
            for (k, n) in ns.iter().enumerate() {
                let ch = chords[usize::from(n.slot / 3)];
                let on = if head {
                    strong_slot(n.slot, 4)
                } else {
                    n.slot.is_multiple_of(3)
                };
                assert!((LINE_LOW..=LINE_HIGH).contains(&n.note));
                if on {
                    assert!(ch.is_chord_tone(n.note), "seed {s}: {n:?} on {ch:?}");
                } else if !ch.in_scale(n.note) {
                    // Off its chord's scale only as a half-step approach into the next note, or an enclosure's upper
                    // note in the scale of the chord it leads into.
                    let next = ns.get(k + 1).copied();
                    let half = next.is_some_and(|m| m.note.abs_diff(n.note) == 1);
                    let into = ns
                        .get(k + 2)
                        .is_some_and(|m| chords[usize::from(m.slot / 3)].in_scale(n.note));
                    assert!(half || into, "seed {s}: {n:?} then {next:?}");
                    approaches += 1;
                }
                let end = ns.get(k + 1).map_or(12, |m| m.slot);
                assert!(n.slot + n.len <= end, "seed {s}: notes don't overlap");
                notes += 1;
            }
        }
        assert!(
            approaches * 50 > notes && approaches * 5 < notes,
            "{approaches} approaches in {notes} notes"
        );
    }
}

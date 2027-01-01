// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Harmony (SPEC §13.7, REQ GEN-7): scales by darkness, chords built from the scale, progressions, pad voicing with
//! the least movement, and quantising lines to chord tones on strong steps.

use super::rng::GenRng;

/// A scale as semitone offsets from the root (5 or 7 notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale {
    pub steps: [u8; 7],
    pub len: u8,
}

const fn seven(steps: [u8; 7]) -> Scale {
    Scale { steps, len: 7 }
}

pub const MAJOR: Scale = seven([0, 2, 4, 5, 7, 9, 11]);
pub const MIXOLYDIAN: Scale = seven([0, 2, 4, 5, 7, 9, 10]);
/// The raised fourth: ambient's bright, floating mode (SPEC §13.15.6; no other style draws it).
pub const LYDIAN: Scale = seven([0, 2, 4, 6, 7, 9, 11]);
pub const DORIAN: Scale = seven([0, 2, 3, 5, 7, 9, 10]);
pub const AEOLIAN: Scale = seven([0, 2, 3, 5, 7, 8, 10]);
pub const HARMONIC_MINOR: Scale = seven([0, 2, 3, 5, 7, 8, 11]);
pub const PHRYGIAN: Scale = seven([0, 1, 3, 5, 7, 8, 10]);
pub const MINOR_PENTATONIC: Scale = Scale {
    steps: [0, 3, 5, 7, 10, 0, 0],
    len: 5,
};
pub const MAJOR_PENTATONIC: Scale = Scale {
    steps: [0, 2, 4, 7, 9, 0, 0],
    len: 5,
};

/// A progression: 8 bars, one chord each (scale degrees, 0-based). A 4-chord loop is written twice (`p4`).
pub type Prog = [i8; 8];

/// A 4-chord loop as an 8-bar progression.
pub const fn p4(c: [i8; 4]) -> Prog {
    [c[0], c[1], c[2], c[3], c[0], c[1], c[2], c[3]]
}

/// Major-family progressions for the styles without their own (`Style::major_progressions` empty).
pub const MAJOR_PROGRESSIONS: &[Prog] = &[
    p4([0, 4, 5, 3]),
    p4([5, 3, 0, 4]),
    p4([0, 5, 3, 4]),
    p4([3, 4, 0, 0]),
    p4([0, 2, 3, 4]),
    [1, 4, 0, 5, 1, 4, 0, 0],
    [0, 3, 1, 4, 0, 3, 4, 4],
    p4([3, 0, 4, 5]),
];

/// How likely each chord follows each (row: from degree 0–6, column: to), in the minor and the major family: the
/// moves pop and dance music makes most (i → VI, VII, iv; VI → VII; V → I; …), the diminished chord rarely.
const MINOR_MOVES: [[u8; 7]; 7] = [
    [0, 1, 4, 5, 3, 6, 6],
    [3, 0, 2, 1, 5, 1, 2],
    [3, 0, 0, 4, 1, 5, 5],
    [5, 0, 2, 0, 5, 3, 4],
    [6, 0, 1, 3, 0, 4, 2],
    [4, 0, 3, 4, 3, 0, 6],
    [6, 0, 4, 3, 2, 4, 0],
];
const MAJOR_MOVES: [[u8; 7]; 7] = [
    [0, 3, 2, 6, 6, 5, 0],
    [2, 0, 1, 3, 6, 2, 0],
    [2, 1, 0, 4, 2, 5, 0],
    [5, 2, 1, 0, 6, 3, 0],
    [6, 1, 1, 3, 0, 5, 0],
    [3, 4, 2, 5, 4, 0, 0],
    [5, 0, 1, 0, 1, 2, 0],
];

/// A generated progression (G3, SPEC §13.7): from the home chord, a weighted chain of chord moves; `stay` (0–100)
/// makes a chord repeat more (hypnotic styles). The second half repeats the first, its last chord a cadence back
/// home (V, VII, VI or iv) half the time, else it carries on along the chain.
pub fn generate(rng: &mut GenRng, major: bool, stay: u8) -> Prog {
    let moves = if major { &MAJOR_MOVES } else { &MINOR_MOVES };
    let mut d = 0usize;
    let mut step = |rng: &mut GenRng| {
        let mut row = moves[d];
        row[d] = row[d].saturating_add(stay / 8);
        d = rng.weighted(&row).min(6);
        d as i8
    };
    let mut p = [0i8; 8];
    for slot in &mut p[1..4] {
        *slot = step(rng);
    }
    if rng.chance(50) {
        p.copy_within(0..4, 4);
        p[7] = *rng.pick(&[4, 6, 5, 3]).unwrap_or(&4);
    } else {
        for slot in &mut p[4..] {
            *slot = step(rng);
        }
    }
    p
}

/// A scale for a darkness (0–100), picked by `rng` among the band's (SPEC §13.7).
pub fn scale_for(darkness: u8, rng: &mut GenRng) -> Scale {
    let band: &[Scale] = match darkness {
        0..25 => &[MAJOR, MIXOLYDIAN],
        25..50 => &[DORIAN, MIXOLYDIAN, AEOLIAN],
        50..75 => &[AEOLIAN, DORIAN, HARMONIC_MINOR],
        _ => &[AEOLIAN, PHRYGIAN, HARMONIC_MINOR],
    };
    *rng.pick(band).unwrap_or(&AEOLIAN)
}

impl Scale {
    /// The third above the root is major.
    pub fn is_major(&self) -> bool {
        self.steps[2] == 4
    }

    /// The pentatonic of the same family (for wild leads).
    pub fn pentatonic(&self) -> Scale {
        if self.is_major() {
            MAJOR_PENTATONIC
        } else {
            MINOR_PENTATONIC
        }
    }

    /// Whether pitch class `pc` (0–11, relative to the scale's root) is in the scale.
    pub fn contains(&self, pc: u8) -> bool {
        self.steps[..usize::from(self.len.clamp(1, 7))].contains(&(pc % 12))
    }
}

/// The MIDI note of scale degree `deg` (any integer: octaves wrap) above `root` (a MIDI note), clamped to 0–127.
pub fn degree_to_note(scale: &Scale, root: u8, deg: i32) -> u8 {
    let len = i32::from(scale.len.clamp(1, 7));
    let (oct, idx) = (deg.div_euclid(len), deg.rem_euclid(len));
    let note = i32::from(root) + 12 * oct + i32::from(scale.steps[idx as usize]);
    note.clamp(0, 127) as u8
}

/// The triad on degree `deg`: degrees `deg`, `deg + 2`, `deg + 4`, as semitones above the chord root.
pub fn triad(scale: &Scale, deg: i32) -> [i8; 3] {
    let root = i32::from(degree_to_note(scale, 60, deg));
    [0, 2, 4].map(|k| (i32::from(degree_to_note(scale, 60, deg + k)) - root) as i8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordKind {
    Triad,
    /// Triad + the seventh (degree + 6).
    Seventh,
    /// Root and fifth (and the octave when voiced).
    Power,
    /// The third replaced by the second (degree + 1) or the fourth (degree + 3): open, unresolved.
    Sus2,
    Sus4,
    /// Triad + the ninth (degree + 8).
    Add9,
    /// Seventh + ninth, without the fifth (4 notes): the deep house chord.
    Ninth,
}

impl ChordKind {
    /// SPEC §13.7: sevenths at darkness 25–75, power chords for high-energy drops.
    pub fn for_mood(darkness: u8, energy: u8) -> ChordKind {
        if energy > 80 {
            ChordKind::Power
        } else if (25..=75).contains(&darkness) {
            ChordKind::Seventh
        } else {
            ChordKind::Triad
        }
    }

    /// The chord's degrees above its root degree.
    pub fn degrees(self) -> &'static [i32] {
        match self {
            ChordKind::Triad => &[0, 2, 4],
            ChordKind::Seventh => &[0, 2, 4, 6],
            ChordKind::Power => &[0, 4, 7],
            ChordKind::Sus2 => &[0, 1, 4],
            ChordKind::Sus4 => &[0, 3, 4],
            ChordKind::Add9 => &[0, 2, 4, 8],
            ChordKind::Ninth => &[0, 2, 6, 8],
        }
    }

    /// This kind on degree `deg` of `scale`, or a plainer one where the scale would make it harsh: the colours need
    /// a perfect fifth (power, sus), a perfect fourth (sus4), a major second (sus2) or a major ninth (add9, ninth);
    /// otherwise a triad (a seventh for the ninth).
    pub fn fit(self, scale: &Scale, deg: i32) -> ChordKind {
        let root = i32::from(degree_to_note(scale, 60, deg));
        let above = |k: i32| (i32::from(degree_to_note(scale, 60, deg + k)) - root) % 12;
        let fifth = above(4) == 7;
        let ok = match self {
            ChordKind::Triad | ChordKind::Seventh => true,
            ChordKind::Power => fifth,
            ChordKind::Sus2 => fifth && above(1) == 2,
            ChordKind::Sus4 => fifth && above(3) == 5,
            ChordKind::Add9 | ChordKind::Ninth => above(1) == 2,
        };
        match (ok, self) {
            (true, k) => k,
            (false, ChordKind::Ninth) => ChordKind::Seventh,
            (false, _) => ChordKind::Triad,
        }
    }
}

/// The chord's pitch classes (0–11, absolute: `key` is the scale root's pitch class).
pub fn chord_pitch_classes(scale: &Scale, key: u8, deg: i32, kind: ChordKind) -> ([u8; 4], usize) {
    let mut pcs = [0u8; 4];
    let mut n = 0;
    for &k in kind.degrees() {
        let pc = degree_to_note(scale, 60 + key, deg + k) % 12;
        if !pcs[..n].contains(&pc) {
            pcs[n] = pc;
            n += 1;
        }
    }
    (pcs, n)
}

/// Pad range (SPEC §13.7).
pub const VOICING_LOW: u8 = 52;
pub const VOICING_HIGH: u8 = 76;

/// A close voicing of the pitch classes in 52–76 with the least total movement from `prev` (sorted notes; ties:
/// the lower voicing). Returns the notes, low to high, and their count. The pitch classes are stacked in the order
/// they rise from the first (the root): a ninth sits between the root and the third, not an octave up.
pub fn voice(pcs: &[u8], prev: Option<&[u8]>) -> ([u8; 4], usize) {
    let n = pcs.len().min(4);
    let mut sorted = [0u8; 4];
    sorted[..n].copy_from_slice(&pcs[..n]);
    let first = sorted[0] % 12;
    sorted[..n].sort_unstable_by_key(|&pc| (pc % 12 + 12 - first) % 12);
    let pcs = &sorted[..n];
    let mut best: Option<([u8; 4], i32)> = None;
    // Every inversion (which pitch class is lowest) at every base in range.
    for inv in 0..n {
        for base in VOICING_LOW..=VOICING_HIGH {
            if base % 12 != pcs[inv] % 12 {
                continue;
            }
            let mut v = [0u8; 4];
            let mut last = base;
            v[0] = base;
            for k in 1..n {
                let pc = pcs[(inv + k) % n];
                let mut note = last + 1;
                while note % 12 != pc % 12 {
                    note += 1;
                }
                v[k] = note;
                last = note;
            }
            if v[n - 1] > VOICING_HIGH {
                continue;
            }
            let cost = match prev {
                Some(p) if p.len() == n => v[..n]
                    .iter()
                    .zip(p)
                    .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                    .sum(),
                // Different sizes: compare the lowest notes and the spans.
                Some(p) if !p.is_empty() => {
                    (i32::from(v[0]) - i32::from(p[0])).abs() + (i32::from(v[n - 1]) - i32::from(p[p.len() - 1])).abs()
                }
                _ => (i32::from(v[0]) - 60).abs(),
            };
            if best.is_none_or(|(b, c)| cost < c || (cost == c && v[0] < b[0])) {
                best = Some((v, cost));
            }
        }
    }
    let (v, _) = best.unwrap_or(([60, 64, 67, 0], 0));
    (v, n)
}

/// On strong steps, a degree (relative to the chord root) moves to the nearest chord tone (ties: down).
pub fn quantise(deg: i32, kind: ChordKind, strong: bool) -> i32 {
    if !strong {
        return deg;
    }
    let tones = kind.degrees();
    let mut best = deg;
    let mut dist = i32::MAX;
    // Chord tones in the octaves around `deg` (7 degrees per octave).
    for oct in [-2, -1, 0, 1, 2] {
        for &t in tones {
            let cand = t + 7 * (deg.div_euclid(7) + oct);
            let d = (cand - deg).abs();
            if d < dist || (d == dist && cand < best) {
                (best, dist) = (cand, d);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-7
    #[test]
    fn degrees_wrap_by_octave_and_chords_stay_in_key() {
        // A minor from A3 (57).
        assert_eq!(degree_to_note(&AEOLIAN, 57, 0), 57);
        assert_eq!(degree_to_note(&AEOLIAN, 57, 2), 60); // C
        assert_eq!(degree_to_note(&AEOLIAN, 57, 7), 69); // A an octave up
        assert_eq!(degree_to_note(&AEOLIAN, 57, -1), 55); // G below
        assert_eq!(degree_to_note(&AEOLIAN, 120, 20), 127, "clamped");
        assert_eq!(triad(&AEOLIAN, 0), [0, 3, 7], "i is minor");
        assert_eq!(triad(&AEOLIAN, 2), [0, 4, 7], "III is major");
        assert_eq!(triad(&AEOLIAN, 1), [0, 3, 6], "ii° is diminished");
        // C major's V7 is G B D F.
        let (pcs, n) = chord_pitch_classes(&MAJOR, 0, 4, ChordKind::Seventh);
        assert_eq!(&pcs[..n], &[7, 11, 2, 5]);
        assert_eq!(degree_to_note(&MINOR_PENTATONIC, 60, 5), 72, "5-note scales wrap too");
    }

    // REQ: GEN-7
    #[test]
    fn darkness_picks_the_scale_family() {
        let mut rng = GenRng::new(1);
        for _ in 0..50 {
            assert!(scale_for(10, &mut rng).is_major(), "bright: major family");
            assert!(!scale_for(90, &mut rng).is_major(), "dark: minor family");
        }
        assert_eq!(ChordKind::for_mood(50, 50), ChordKind::Seventh);
        assert_eq!(ChordKind::for_mood(90, 50), ChordKind::Triad);
        assert_eq!(ChordKind::for_mood(50, 90), ChordKind::Power);
    }

    // REQ: GEN-7
    #[test]
    fn colour_chords_have_their_intervals_and_fall_back_where_harsh() {
        let semis = |scale: &Scale, deg: i32, kind: ChordKind| -> Vec<i32> {
            let root = i32::from(degree_to_note(scale, 60, deg));
            kind.degrees()
                .iter()
                .map(|&k| i32::from(degree_to_note(scale, 60, deg + k)) - root)
                .collect()
        };
        // A minor's i: sus2 A B E, sus4 A D E, add9 A C E B, minor 9 A C G B.
        assert_eq!(semis(&AEOLIAN, 0, ChordKind::Sus2), [0, 2, 7]);
        assert_eq!(semis(&AEOLIAN, 0, ChordKind::Sus4), [0, 5, 7]);
        assert_eq!(semis(&AEOLIAN, 0, ChordKind::Add9), [0, 3, 7, 14]);
        assert_eq!(semis(&AEOLIAN, 0, ChordKind::Ninth), [0, 3, 10, 14]);
        for k in [ChordKind::Sus2, ChordKind::Sus4, ChordKind::Add9, ChordKind::Ninth] {
            assert_eq!(k.fit(&AEOLIAN, 0), k, "{k:?} fits A minor's i");
        }
        // Harsh ones fall back: A minor's VI (F) has B above it, a tritone, not a fourth; its ii° (B) has no perfect
        // fifth; Phrygian's i has a minor second, so no ninth; C major's iii (E) has F, a minor ninth.
        assert_eq!(ChordKind::Sus4.fit(&AEOLIAN, 5), ChordKind::Triad);
        assert_eq!(ChordKind::Sus2.fit(&AEOLIAN, 1), ChordKind::Triad);
        assert_eq!(ChordKind::Power.fit(&AEOLIAN, 1), ChordKind::Triad);
        assert_eq!(ChordKind::Add9.fit(&PHRYGIAN, 0), ChordKind::Triad);
        assert_eq!(ChordKind::Ninth.fit(&MAJOR, 2), ChordKind::Seventh);
        // The pitch classes: A minor's i as a minor 9 is A C G B.
        let (pcs, n) = chord_pitch_classes(&AEOLIAN, 9, 0, ChordKind::Ninth);
        assert_eq!(&pcs[..n], &[9, 0, 7, 11]);
        // The 8-bar progressions repeat a 4-chord loop; the shared major list stays in the scale's 7 degrees.
        assert_eq!(p4([0, 5, 3, 4]), [0, 5, 3, 4, 0, 5, 3, 4]);
        assert!(MAJOR_PROGRESSIONS.iter().flatten().all(|d| (0..7).contains(d)));
    }

    // REQ: GEN-7
    #[test]
    fn voicing_moves_least_and_stays_in_range() {
        // C major → A minor → F major → G major, as voiced pads.
        let chords: [[u8; 3]; 4] = [[0, 4, 7], [9, 0, 4], [5, 9, 0], [7, 11, 2]];
        let mut prev: Option<([u8; 4], usize)> = None;
        for c in chords {
            let (v, n) = voice(&c, prev.as_ref().map(|(p, n)| &p[..*n]));
            assert!(
                v[..n].iter().all(|&x| (VOICING_LOW..=VOICING_HIGH).contains(&x)),
                "{v:?}"
            );
            let mut got: Vec<u8> = v[..n].iter().map(|x| x % 12).collect();
            got.sort_unstable();
            let mut want = c.to_vec();
            want.sort_unstable();
            assert_eq!(got, want, "the chord's notes");
            if let Some((p, pn)) = prev {
                let moved: i32 = v[..n]
                    .iter()
                    .zip(&p[..pn])
                    .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                    .sum();
                assert!(moved <= 7, "{p:?} → {v:?}: {moved} semitones");
            }
            prev = Some((v, n));
        }
    }

    // REQ: GEN-7
    #[test]
    fn generated_progressions_start_home_vary_and_follow_the_style() {
        let mut seen = Vec::new();
        let (mut repeats_low, mut repeats_high) = (0, 0);
        for seed in 0..60u32 {
            for major in [false, true] {
                let p = generate(&mut GenRng::new(seed), major, 0);
                assert_eq!(p[0], 0, "{p:?}: starts on the home chord");
                assert!(p.iter().all(|d| (0..7).contains(d)), "{p:?}");
                if !seen.contains(&p) {
                    seen.push(p);
                }
                repeats_low += p.windows(2).filter(|w| w[0] == w[1]).count();
                let q = generate(&mut GenRng::new(seed), major, 100);
                repeats_high += q.windows(2).filter(|w| w[0] == w[1]).count();
            }
        }
        assert!(seen.len() >= 60, "{} different of 120", seen.len());
        assert!(
            repeats_high > repeats_low * 3,
            "stay: {repeats_low} → {repeats_high} repeated chords"
        );
        // The moves the tables make likely: from i, the diminished ii° is rare.
        let to_dim = (0..200u32)
            .map(|s| generate(&mut GenRng::new(s), false, 0))
            .filter(|p| p[1] == 1)
            .count();
        assert!(to_dim < 15, "{to_dim} of 200 start i → ii°");
    }

    // REQ: GEN-7
    #[test]
    fn ninths_are_voiced_close() {
        // A minor's i as add9 (A C E B) and minor 9 (A C G B): within an octave, not spread over two.
        // From A minor 7 voiced C E G A, the least movement: add9 C E A B (4 semitones), minor 9 B C G A (5).
        for (kind, least) in [(ChordKind::Add9, 4), (ChordKind::Ninth, 5)] {
            let (pcs, n) = chord_pitch_classes(&AEOLIAN, 9, 0, kind);
            let (v, vn) = voice(&pcs[..n], None);
            assert!(v[vn - 1] - v[0] < 12, "{kind:?}: {:?}", &v[..vn]);
            let (prev, pn) = voice(&chord_pitch_classes(&AEOLIAN, 9, 0, ChordKind::Seventh).0[..4], None);
            let (v, vn) = voice(&pcs[..n], Some(&prev[..pn]));
            let moved: i32 = v[..vn]
                .iter()
                .zip(&prev[..pn])
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                .sum();
            assert_eq!(moved, least, "{kind:?}: {:?} → {:?}", &prev[..pn], &v[..vn]);
        }
    }

    // REQ: GEN-7
    #[test]
    fn strong_steps_go_to_the_nearest_chord_tone() {
        assert_eq!(quantise(1, ChordKind::Triad, true), 0, "tie between 0 and 2: down");
        assert_eq!(quantise(3, ChordKind::Triad, true), 2, "tie: down");
        assert_eq!(quantise(5, ChordKind::Triad, true), 4);
        assert_eq!(quantise(6, ChordKind::Triad, true), 7, "the root an octave up");
        assert_eq!(quantise(5, ChordKind::Seventh, true), 4);
        assert_eq!(quantise(-1, ChordKind::Triad, true), 0);
        assert_eq!(quantise(3, ChordKind::Triad, false), 3, "weak steps are left");
    }
}

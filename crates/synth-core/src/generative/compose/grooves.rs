// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The composer's side of the styles that play from tables (SPEC §13.15.13, `groove.rs`): which groove and phrases a
//! track takes, and each part's bar. Every choice is on a stream of its own.

use super::*;
use crate::generative::arrange::At;
use crate::generative::groove::{Groove, Phrase, SPAN, TWELVE, Table, Trick};

/// The chord tone `k` of a voicing, counted upwards: past its last tone an octave up.
fn tone(voicing: &[u8], k: i8) -> u8 {
    let n = voicing.len().max(1);
    let k = k.max(0) as usize;
    let low = voicing.get(k % n).copied().unwrap_or(60);
    (usize::from(low) + 12 * (k / n)).min(127) as u8
}

/// A step `by` units later (2 ticks each: about a millisecond). A chord that starts right with the drums and the bass
/// makes eight notes start in one audio block, more work than core 1 has time for.
fn behind(s: Step, by: i8) -> Step {
    Step {
        offset: if s.is_rest() {
            s.offset
        } else {
            s.offset.saturating_add(by)
        },
        ..s
    }
}

impl Composer {
    /// The groove the track plays.
    pub(super) fn groove(&self, t: &Table) -> &'static Groove {
        let i = GenRng::new(derive(self.seed, tag("groove"), 0)).below(t.grooves.len().max(1) as u32);
        &t.grooves[i as usize % t.grooves.len().max(1)]
    }

    /// The phrase of `list` in the two bars `at` is in: the track's own; now and then another for the last two bars of
    /// eight. `None`: the list is empty.
    fn phrase(&self, list: &'static [Phrase], name: &str, at: &At) -> Option<Phrase> {
        let mine = GenRng::new(derive(self.seed, tag(name), 0)).below(list.len().max(1) as u32);
        let turn = at.pos % 8 >= 6
            && GenRng::new(derive(self.seed, tag(name), 1 + at.section as u32 * 64 + at.pos / 8)).chance(50);
        list.get((mine as usize + usize::from(turn)) % list.len().max(1))
            .copied()
    }

    /// The notes of `phrase` in this bar: (step in the bar, note).
    fn in_bar(phrase: Phrase, at: &At) -> impl Iterator<Item = (usize, crate::generative::groove::Note)> {
        let from = (at.pos as usize % 2) * (SPAN / 2);
        phrase
            .iter()
            .filter(move |x| (from..from + SPAN / 2).contains(&usize::from(x.step)))
            .map(move |x| (usize::from(x.step) - from, *x))
    }

    /// The drum lines whose roles play. `roll`: the snare roll into a drop takes the backbeat's place. Jungle cuts
    /// every other bar into beats and shuffles them, and rushes the snare at the end of every fourth.
    pub(super) fn table_drums(&self, out: &mut Pattern, bar: u32, at: &At, t: &Table, roll: bool) {
        let g = self.groove(t);
        let fill = self.fill_bar(at) && !roll && self.plan.plays(Role::Clap, bar);
        let mut order = [0usize, 1, 2, 3];
        if t.trick == Trick::Chop && at.pos % 2 == 1 {
            let mut r = GenRng::new(derive(self.seed, tag("chop"), bar));
            for i in (1..4).rev() {
                order.swap(i, r.below(i as u32 + 1) as usize % 4);
            }
        }
        let snare = |note: u8| matches!(note, SIDE_STICK | SNARE | CLAP);
        for h in g.drums {
            if !self.plan.plays(h.role, bar) || (roll && h.role == Role::Clap) {
                continue;
            }
            let from = (at.pos as usize % 2) * (SPAN / 2);
            let broken = matches!(h.note, KICK | SNARE);
            let steps: [Step; 16] = core::array::from_fn(|i| {
                let k = if broken { order[i / 4 % 4] * 4 + i % 4 } else { i };
                // A fill clears the snares' last beat.
                if h.hits >> (from + k) & 1 == 0 || (fill && i >= 12 && snare(h.note)) {
                    return Step::REST;
                }
                Step {
                    flags: if h.accents >> (from + k) & 1 != 0 { ACCENT } else { 0 },
                    ..Step::note(h.note, h.velocity, 2)
                }
            });
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &steps);
        }
        let rush = t.trick == Trick::Chop && at.pos % 4 == 3 && !roll && self.plan.plays(Role::Clap, bar);
        if fill || rush {
            let mut steps = [Step::REST; 16];
            for (k, st) in steps[12..].iter_mut().enumerate() {
                *st = if self.style.tom_fills {
                    Step::note([50, 47, 45, 43][k], (90 + 10 * k) as u8, 1)
                } else if fill {
                    Step::note(SNARE, (80 + 15 * k) as u8, 1)
                } else if k >= 2 {
                    Step {
                        flags: 1,
                        ..Step::note(SNARE, (62 + 12 * k) as u8, 1)
                    }
                } else {
                    Step::REST
                };
            }
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &steps);
        }
    }

    /// The bass: the track's phrase on the bar's bass degree, the notes above it in the scale. Salsa's last beat is
    /// already the next bar's chord.
    pub(super) fn table_bass(&self, bar: u32, at: &At, t: &Table, bass: i32, key: u8) -> [Step; 16] {
        let bass_root = 33 + (key + 3) % 12;
        let note = |bass: i32, degree: i32| {
            let at_root = harmony::degree_to_note(&self.scale, bass_root, bass);
            let root = if at_root > 47 { at_root - 12 } else { at_root };
            let above = harmony::degree_to_note(&self.scale, bass_root, bass + degree);
            (i16::from(root) + i16::from(above) - i16::from(at_root)).clamp(0, 127) as u8
        };
        if t.trick == Trick::Sequences {
            return self.sequence(0, bar, |d| note(bass, d));
        }
        let mut steps = [Step::REST; 16];
        let Some(phrase) = self.phrase(self.groove(t).bass, "groovebass", at) else {
            return steps;
        };
        let next = if at.pos + 1 < at.len {
            self.chord_at(bar + 1)
        } else {
            self.chord_at(bar)
        };
        for (i, x) in Self::in_bar(phrase, at) {
            let early = t.trick == Trick::Anticipate && i >= 12 && next.key == key;
            let bass = if early { next.bass } else { bass };
            steps[i % 16] = Step::note(
                note(bass, i32::from(x.degree)),
                x.velocity,
                (x.gate * 8).saturating_sub(2),
            );
        }
        steps
    }

    /// Chord hits (the pad's comping, the arp's stabs) on `root`, the intervals in `Pattern::chords` slot `slot`.
    fn chord_hits(phrase: Phrase, at: &At, root: u8, slot: u8, level: i32) -> [Step; 16] {
        let mut steps = [Step::REST; 16];
        for (i, x) in Self::in_bar(phrase, at) {
            steps[i % 16] = Step {
                chord: slot,
                ..Step::note(
                    root,
                    (i32::from(x.velocity) + level).clamp(1, 127) as u8,
                    (x.gate * 8).saturating_sub(3),
                )
            };
        }
        steps
    }

    /// The pad's bar, when the groove has a rhythm for it (else the chord is held).
    pub(super) fn table_comp(&self, at: &At, t: &Table, root: u8) -> Option<[Step; 16]> {
        let phrase = self.phrase(self.groove(t).comp, "groovecomp", at)?;
        Some(Self::chord_hits(phrase, at, root, 1, -18).map(|s| behind(s, 3)))
    }

    /// The arp's bar: stabs, the blues' answers, a sequence, the canon's first voice, or the groove's figure.
    /// `pcs`: the chord's pitch classes, `voicing` the pad's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn table_arp(
        &self,
        out: &mut Pattern,
        bar: u32,
        at: &At,
        t: &Table,
        pcs: &[u8],
        voicing: &[u8],
        chord: (i32, ChordKind, u8),
    ) {
        let low = voicing.first().copied().unwrap_or(60);
        let steps = match t.trick {
            Trick::Sequences => self.sequence(1, bar, |d| voice_tone(pcs, d as u8, 55)),
            Trick::Canon => self.canon(bar, chord),
            Trick::Answer => {
                if at.kind == SectionKind::Solo || at.pos % 4 < 2 {
                    return;
                }
                let mut steps = self.phrase_steps(&self.hook, (at.pos as usize % 2) * 16, chord, 0, 88, (55, 76));
                self.passing_notes(&mut steps, bar, chord.2);
                steps
            }
            _ => {
                let g = self.groove(t);
                if let Some(phrase) = self.phrase(g.stabs, "groovestab", at) {
                    let mut chord = [NO_INTERVAL; 4];
                    for (c, &v) in chord.iter_mut().zip(voicing) {
                        *c = (v - low) as i8;
                    }
                    out.chords[1] = chord;
                    Self::chord_hits(phrase, at, (low + 12).min(96), 2, 0).map(|s| behind(s, 5))
                } else if let Some(phrase) = self.phrase(g.figures, "groovefigure", at) {
                    let mut steps = [Step::REST; 16];
                    for (i, x) in Self::in_bar(phrase, at) {
                        let n = (tone(voicing, x.degree) + 12).min(96);
                        steps[i % 16] = Step::note(n, x.velocity.saturating_sub(8), (x.gate * 8).saturating_sub(3));
                    }
                    steps
                } else {
                    return;
                }
            }
        };
        out.add_track(PART_ARP, StepDiv::Sixteenth, &steps);
    }

    /// The lead's bar where a table takes it over: silent while the blues' answer plays, the canon's second voice.
    /// `None`: the lead is the composer's own (motif, verse, hook).
    pub(super) fn table_lead(&self, bar: u32, at: &At, t: &Table, chord: (i32, ChordKind, u8)) -> Option<[Step; 16]> {
        match t.trick {
            Trick::Answer if at.kind != SectionKind::Solo && at.pos % 4 >= 2 => Some([Step::REST; 16]),
            Trick::Canon => Some(if bar < 2 {
                [Step::REST; 16]
            } else {
                self.canon(bar - 2, chord).map(|s| Step {
                    note: if s.is_rest() { s.note } else { (s.note + 12).min(96) },
                    ..s
                })
            }),
            _ => None,
        }
    }

    /// Berlin school's sequence `k` (0 the bass, 1 the arp) in bar `bar`: a loop of its own length (8 or 16 steps;
    /// 10–15), counted from the track's start, so the two drift apart and meet again; every 8 bars one of its notes is
    /// another. `pitch`: a bass degree or a chord tone as a note.
    fn sequence(&self, k: u32, bar: u32, pitch: impl Fn(i32) -> u8) -> [Step; 16] {
        let mut r = GenRng::new(derive(self.seed, tag("sequence"), k));
        let (len, tones): (usize, &[i32]) = if k == 0 {
            (*r.pick(&[8, 16, 16]).unwrap_or(&16), &[0, 0, 0, 7, 7, 4, 2])
        } else {
            (*r.pick(&[10, 12, 12, 14, 15]).unwrap_or(&12), &[0, 1, 2, 3, 3, 4, 5])
        };
        let mut seq = [None; 16];
        for (i, s) in seq.iter_mut().enumerate() {
            let on = r.chance(80) || i == 0;
            let d = *r.pick(tones).unwrap_or(&0);
            *s = on.then_some(d);
        }
        let mut m = GenRng::new(derive(self.seed, tag("sequence"), 2 + 2 * (bar / 8) + k));
        seq[1 + m.below(len as u32 - 1) as usize % 15] = Some(*m.pick(tones).unwrap_or(&0));
        core::array::from_fn(|i| match seq[(bar as usize * 16 + i) % len] {
            Some(d) => Step::note(pitch(d), if i % 4 == 0 { 100 } else { 82 }, 5),
            None => Step::REST,
        })
    }

    /// The canon's first voice in bar `bar` (the second plays what this one played two bars before, an octave up, on
    /// its own bar's chord): the subject for two bars, its countersubject for two; upside down in every other section.
    fn canon(&self, bar: u32, chord: (i32, ChordKind, u8)) -> [Step; 16] {
        let mut motif = Self::subject(self.seed, u32::from(bar % 4 >= 2));
        if self.plan.at(bar).section % 2 == 1 {
            for d in &mut motif.melody.degrees {
                if *d != Melody::REST {
                    *d = -*d;
                }
            }
        }
        self.phrase_steps(&motif, (bar as usize % 2) * 16, chord, 0, 92, (55, 74))
    }

    /// The canon's subject (0) or countersubject (1): two bars, one per track, moving mostly by step and held to the
    /// next note. The subject is the busier one.
    fn subject(seed: u32, which: u32) -> Motif {
        const RHYTHMS: [[u64; 4]; 2] = [
            [
                0b0101_0101_0101_0101 | 0b0001_0101_1111_0101 << 16,
                0b0101_1101_0101_0001 | 0b0000_0001_0101_1111 << 16,
                0b0101_0101_1100_0001 | 0b0001_0001_0101_0101 << 16,
                0b1111_0101_0001_0001 | 0b0001_0101_0101_0101 << 16,
            ],
            [
                0b0001_0000_0001_0001 | 0b0000_0001_0001_0001 << 16,
                0b0100_0001_0000_0001 | 0b0001_0000_0100_0001 << 16,
                0b0001_0001_0000_0001 | 0b0001_0100_0000_0001 << 16,
                0b0000_0001_0001_0000 | 0b0001_0001_0001_0001 << 16,
            ],
        ];
        let mut r = GenRng::new(derive(seed, tag("subject"), which));
        let hits = *r.pick(&RHYTHMS[which as usize % 2]).unwrap_or(&0x1111_1111);
        let mut melody = Melody::rests(32);
        let mut d = *r.pick(&[0i8, 2, 4]).unwrap_or(&0);
        for (i, slot) in melody.degrees.iter_mut().enumerate().take(32) {
            if hits & (1 << i) == 0 {
                continue;
            }
            *slot = d;
            // A step, now and then a third; back towards the middle from either end.
            let by = if r.chance(80) { 1 } else { 2 };
            let up = if d >= 5 {
                false
            } else if d <= -2 {
                true
            } else {
                r.chance(50)
            };
            d += if up { by } else { -by };
        }
        Motif {
            hits,
            holds: !hits & 0xFFFF_FFFF,
            melody,
        }
    }

    /// The harmony of a blues (`Form::Blues`): one of [`TWELVE`] per track; every chord is the home scale on its own
    /// root, so each is a seventh of its own key. A section of four bars is the form's last four, the turnaround; the
    /// track ends at home.
    pub(super) fn blues_chord(&self, bar: u32) -> BarChord {
        let at = self.plan.at(bar);
        let mut r = GenRng::new(derive(self.seed, tag("twelve"), 0));
        let form = if self.scale.is_major() { r.below(2) } else { r.below(3) };
        let from = if at.len % 12 == 4 { 8 } else { 0 };
        let up = if bar + 1 >= self.bars {
            0
        } else {
            TWELVE[form as usize % 3][((from + at.pos) % 12) as usize]
        };
        BarChord {
            degree: 0,
            kind: self.chord_kind.fit(&self.scale, 0),
            bass: 0,
            key: (self.key + up) % 12,
        }
    }

    /// A slow filter: from `lo` to `hi` and back over `period` bars (a quadratic curve, D-17), at the start of `bar`.
    fn slow_filter(&self, k: u32, bar: u32, period: u32, (lo, hi): (f32, f32)) -> f32 {
        let start = GenRng::new(derive(self.seed, tag("slowfilter"), k)).below(period);
        let p = ((bar + start) % period) as f32 / period as f32;
        let x = (2.0 * p - 1.0).abs();
        lo + (hi - lo) * x * x
    }

    /// What a table does once the bar's parts are written: its sends (bar 0), the drum part's General MIDI map, its
    /// trick's lanes, and the shuffle.
    pub(super) fn table_end(&self, out: &mut Pattern, bar: u32, at: &At, t: &Table) {
        use crate::params::ids;
        if bar == 0 {
            for &(part, id, v) in t.sends {
                self.lane(out, part, id, v, v);
            }
            // Claves, cowbells and cymbals on the engines' kit.
            if !self.plan.drumless() {
                self.lane(out, PART_DRUMS, ids::DRUM_MAP, 1.0, 1.0);
            }
        }
        let filter = |out: &mut Pattern, part: u8, period: u32, range: (f32, f32)| {
            let f = |b: u32| self.slow_filter(u32::from(part), b, period, range);
            self.lane(out, part, ids::FILTER_CUTOFF, f(bar), f(bar + 1));
        };
        match t.trick {
            Trick::Throws => {
                let (from, to) = if at.kind == SectionKind::Breakdown {
                    (0.6, 0.6)
                } else if at.pos % 4 == 3 {
                    (0.2, 0.75)
                } else {
                    (0.2, 0.2)
                };
                self.lane(out, PART_ARP, ids::PART_SEND_DELAY, from, to);
            }
            Trick::Sequences => {
                filter(out, PART_BASS, 24, (250.0, 1_600.0));
                filter(out, PART_ARP, 34, (500.0, 4_500.0));
            }
            Trick::Sweep => filter(out, PART_ARP, 16, (300.0, 3_600.0)),
            Trick::Dust => self.lofi_bar(out, bar, at),
            _ => {}
        }
        if t.shuffle != 0 {
            let used = usize::from(out.n_tracks);
            for tr in out.tracks.iter_mut().take(used).filter(|x| x.part != PART_FX) {
                for (i, st) in tr.steps.iter_mut().take(16).enumerate().filter(|(_, s)| !s.is_rest()) {
                    let late = match i % 4 {
                        0 => 0,
                        2 => t.shuffle,
                        _ => t.shuffle / 2,
                    };
                    st.offset = st.offset.saturating_add(late);
                }
            }
        }
    }

    /// A table's delay time in ms: `beats` quarters, or a third less where that is past the delay line.
    pub(super) fn table_delay_ms(&self, beats: f32) -> f32 {
        let ms = beats * 60_000.0 / self.bpm.max(1) as f32;
        if ms > 370.0 { (ms * 2.0 / 3.0).min(370.0) } else { ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generative::style::StyleId;
    use crate::params::ids;

    const KEYS: [&str; 11] = [
        "reggae",
        "ska",
        "funk",
        "berlin",
        "blues",
        "afro",
        "latin",
        "baroque",
        "triphop",
        "psytrance",
        "jungle",
    ];
    static FACTORY: &[u8] = include_bytes!("../../../../../firmware/assets/factory.bin");

    fn info(i: u8) -> Option<(EngineKind, f32)> {
        crate::storage::library::factory_patch(FACTORY, usize::from(i))
            .map(|p| (EngineKind::of(&p), p.get(ids::FILTER_CUTOFF)))
    }

    /// A track: its composer (before the first bar) and every bar with where it is.
    fn song(style: &str, seed: u32) -> (Composer, Vec<(At, Pattern)>) {
        let id = TrackId::parse(&format!("g3 st={style} s={seed:x}")).unwrap();
        let (mut c, probe) = (Composer::new(&id), Composer::new(&id));
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        let mut out = Vec::new();
        while c.next_bar(&mut p, &mut loads) {
            out.push((probe.plan().at(p.marker.bar), p));
        }
        (probe, out)
    }

    fn part(p: &Pattern, part: u8) -> Option<[Step; 16]> {
        p.tracks()
            .iter()
            .find(|t| t.part == part)
            .map(|t| core::array::from_fn(|i| t.steps[i]))
    }

    /// The steps (bits) with a note.
    fn steps(s: &[Step; 16]) -> u32 {
        (0..16).filter(|&i| !s[i].is_rest()).fold(0, |m, i| m | 1 << i)
    }

    /// The steps a drum note is hit on, at `min` velocity or more.
    fn drum(p: &Pattern, note: u8, min: u8) -> u32 {
        p.tracks()
            .iter()
            .filter(|t| t.part == PART_DRUMS)
            .flat_map(|t| t.steps[..16].iter().enumerate())
            .filter(|(_, s)| !s.is_rest() && s.note == note && s.velocity >= min)
            .fold(0, |m, (i, _)| m | 1 << i)
    }

    fn lane(p: &Pattern, part: u8, id: ParamId) -> Option<(f32, f32)> {
        p.lanes[..usize::from(p.n_lanes)]
            .iter()
            .rev()
            .find(|l| l.part == part && l.id == id)
            .map(|l| (l.from, l.to))
    }

    // REQ: GEN-17
    #[test]
    fn every_table_style_has_its_tempo_and_form_and_loses_no_track_or_lane() {
        for key in KEYS {
            let style = StyleId::from_key(key).unwrap().style();
            let table = style.table.unwrap();
            let mut grooves = vec![false; table.grooves.len()];
            for seed in 1..=12u32 {
                let (c, bars) = song(key, seed);
                let (lo, hi) = (u32::from(style.tempo.0), u32::from(style.tempo.1));
                assert!((lo..=hi).contains(&c.bpm()), "{key} {seed:x}: {} BPM", c.bpm());
                let g = c.groove(table);
                let i = table.grooves.iter().position(|x| core::ptr::eq(x, g)).unwrap();
                grooves[i] = true;
                // A minute and a half to eight minutes.
                let secs = c.bars() * 240 / c.bpm();
                assert!((90..=480).contains(&secs), "{key} {seed:x}: {secs} s");
                for (b, (_, p)) in bars.iter().enumerate() {
                    // A pattern that is full drops what comes next.
                    assert!(
                        usize::from(p.n_tracks) < crate::seq::pattern::MAX_TRACKS,
                        "{key} {seed:x} bar {b}"
                    );
                    assert!(
                        usize::from(p.n_lanes) < crate::seq::pattern::MAX_LANES,
                        "{key} {seed:x} bar {b}"
                    );
                }
                for &(part, id, v) in table.sends {
                    assert_eq!(lane(&bars[0].1, part, id), Some((v, v)), "{key}: {id:?}");
                }
                // The delay stays on its line.
                let ms = c.setup().iter().find(|x| x.1 == ids::DELAY_TIME).unwrap().2;
                assert!((100.0..=375.0).contains(&ms), "{key}: {ms} ms");
            }
            assert!(grooves.iter().all(|&g| g), "{key}: every groove is drawn {grooves:?}");
        }
    }

    // REQ: GEN-17
    #[test]
    fn the_table_styles_fit_core_1_on_the_board() {
        // As `garage_fits_core_1_on_the_board`: the board's costs of the voices the parts that play may sound.
        const BOARD_LIMIT: u32 = 128_000 * 85 / 100 - 37_000;
        for key in KEYS {
            for seed in 1..=16u32 {
                let (mut c, bars) = song(key, seed);
                c.learn(info);
                let set = c.setup();
                let cost = |p: u8| {
                    let voices = set
                        .iter()
                        .find(|x| x.0 == p && x.1 == ids::PART_MAX_VOICES)
                        .map_or(0, |x| x.2 as u32);
                    voices
                        * match c.costs[usize::from(p)] {
                            5_000 => 7_000,
                            10_200 => 10_500,
                            13_100 => 13_300,
                            other => other,
                        }
                };
                for (_, p) in &bars {
                    // The riser's single voice comes on top in a build, as in garage.
                    let sum: u32 = (0..5u8).filter(|&x| part(p, x).is_some()).map(cost).sum();
                    assert!(sum <= BOARD_LIMIT, "{key} {seed:x} bar {}: {sum}", p.marker.bar);
                }
            }
        }
    }

    // REQ: GEN-17
    #[test]
    fn reggae_drops_the_one_and_ska_doubles_its_skank() {
        let mut one_drops = 0;
        for seed in 1..=12u32 {
            let (c, bars) = song("reggae", seed);
            let drops = c.groove(&crate::generative::groove::REGGAE).drums[0].hits & 1 == 0;
            one_drops += u32::from(drops);
            let mut thrown = false;
            for (at, p) in bars.iter().filter(|b| b.0.kind == SectionKind::Groove) {
                if drops {
                    assert_eq!(drum(p, KICK, 1) & 0xFF, 0, "{seed:x}: nothing before 3");
                }
                if let Some(arp) = part(p, PART_ARP) {
                    // The skank on 2 and 4, short, whole chords; the organ out of its way.
                    assert_eq!(steps(&arp) & 0x1010, 0x1010, "{seed:x}");
                    assert!(arp.iter().all(|s| s.is_rest() || (s.chord == 2 && s.gate < 8)));
                    assert!(part(p, PART_PAD).is_none(), "{seed:x}");
                }
                let (from, to) = lane(p, PART_ARP, ids::PART_SEND_DELAY).unwrap();
                assert_eq!(to > from, at.pos % 4 == 3, "{seed:x}: the echo thrown every fourth bar");
                thrown |= to > 0.7;
                // The bass leaves gaps.
                if let Some(b) = part(p, PART_BASS) {
                    assert!(steps(&b).count_ones() <= 7, "{seed:x}");
                }
            }
            assert!(thrown, "{seed:x}");
        }
        assert!((1..12).contains(&one_drops), "{one_drops} one drops of 12");
        for seed in 1..=8u32 {
            let (_, bars) = song("ska", seed);
            for (_, p) in bars.iter().filter(|b| b.0.kind == SectionKind::Chorus) {
                assert_eq!(
                    steps(&part(p, PART_ARP).unwrap()) & 0x4444,
                    0x4444,
                    "{seed:x}: every off-beat"
                );
                assert_eq!(
                    steps(&part(p, PART_BASS).unwrap()),
                    0x1111,
                    "{seed:x}: the bass walks in quarters"
                );
            }
        }
    }

    // REQ: GEN-17
    #[test]
    fn funk_is_on_the_one_and_disco_in_octaves_under_open_hats() {
        for seed in 1..=10u32 {
            let (c, bars) = song("funk", seed);
            let disco = c.groove(&crate::generative::groove::FUNK).drums[0].hits == 0x1111_1111;
            for (_, p) in bars
                .iter()
                .filter(|b| matches!(b.0.kind, SectionKind::Drop | SectionKind::Chorus))
            {
                let b = part(p, PART_BASS).unwrap();
                let low = b[0].note;
                assert!(!b[0].is_rest(), "{seed:x}: on the one");
                assert!(
                    b.iter().any(|s| !s.is_rest() && s.note >= low + 10),
                    "{seed:x}: it jumps"
                );
                if disco {
                    assert_eq!(drum(p, KICK, 1), 0x1111, "{seed:x}");
                    assert_eq!(drum(p, OPEN_HAT, 60) & 0x4444, 0x4444, "{seed:x}");
                } else {
                    assert!(drum(p, SNARE, 1).count_ones() > 2, "{seed:x}: ghost snares");
                }
            }
        }
    }

    // REQ: GEN-17
    #[test]
    fn berlin_school_runs_two_loops_of_different_lengths_without_drums() {
        for seed in 1..=10u32 {
            let (c, bars) = song("berlin", seed);
            assert_eq!(c.plan().form(), Form::Process);
            assert!(bars.iter().all(|(_, p)| part(p, PART_DRUMS).is_none()), "{seed:x}");
            // The steps the arp and the bass play over 8 bars, within which no note is changed.
            let run = |which: u8, from: usize| -> Vec<bool> {
                bars[from..from + 8]
                    .iter()
                    .flat_map(|(_, p)| part(p, which).unwrap().map(|s| !s.is_rest()))
                    .collect()
            };
            let cycle = bars
                .iter()
                .position(|b| b.0.kind == SectionKind::Cycle)
                .unwrap()
                .next_multiple_of(8);
            let loops = |v: &[bool], n: usize| v.windows(n + 1).all(|w| w[0] == w[n]);
            let (bass, arp) = (run(PART_BASS, cycle), run(PART_ARP, cycle));
            assert!(loops(&bass, 16), "{seed:x}: the bass loops in a bar");
            assert!((10..=15).any(|n| loops(&arp, n)), "{seed:x}: the arp in its own length");
            // The filters never stop (the last bar is the breath, with nothing in it).
            for (_, p) in &bars[..bars.len() - 1] {
                for x in [PART_BASS, PART_ARP] {
                    let (a, b) = lane(p, x, ids::FILTER_CUTOFF).unwrap();
                    assert!(a != b && (200.0..=4_500.0).contains(&a), "{seed:x}: {a} {b}");
                }
            }
        }
    }

    // REQ: GEN-17
    #[test]
    fn blues_goes_round_twelve_bars_of_sevenths_calls_and_answers() {
        for seed in 1..=10u32 {
            let (c, bars) = song("blues", seed);
            assert_eq!(c.plan().form(), Form::Blues);
            let (mut calls, mut answers) = (0, 0);
            for (b, (at, p)) in bars.iter().enumerate() {
                let ch = c.chord_at(b as u32);
                let up = (ch.key + 12 - c.key) % 12;
                assert!([0, 5, 7].contains(&up), "{seed:x} bar {b}: {up}");
                // Every chord with a minor seventh; major thirds on a major track.
                let (pcs, n) = harmony::chord_pitch_classes(&c.scale, ch.key, 0, ch.kind);
                let rel: Vec<u8> = pcs[..n].iter().map(|&x| (x + 12 - ch.key) % 12).collect();
                assert!(rel.contains(&10), "{seed:x} bar {b}: {rel:?}");
                assert!(rel.contains(&if c.scale.is_major() { 4 } else { 3 }));
                if at.len % 12 == 0 && b + 1 < bars.len() {
                    let want: &[u8] = match at.pos % 12 {
                        0 | 2 | 3 | 6 | 7 => &[0],
                        1 => &[0, 5],
                        4 | 5 => &[5],
                        8 => &[7],
                        _ => &[0, 5, 7],
                    };
                    assert!(want.contains(&up), "{seed:x}: bar {} of 12 on {up}", at.pos % 12);
                }
                let (lead, arp) = (part(p, PART_LEAD), part(p, PART_ARP));
                let sounds = |x: &Option<[Step; 16]>| x.is_some_and(|s| steps(&s) != 0);
                if at.kind == SectionKind::Groove {
                    assert!(!(sounds(&lead) && sounds(&arp)), "{seed:x} bar {b}: both at once");
                    calls += u32::from(sounds(&lead));
                    answers += u32::from(sounds(&arp));
                }
                // The shuffle: the "and" a triplet late; the chords just behind (`behind`).
                for t in p.tracks() {
                    for (i, s) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        let chord = t.part == PART_PAD && s.chord > 0;
                        let want = [0, 40, 80, 40][i % 4] + if chord { 3 } else { 0 };
                        assert!(
                            t.part == PART_FX || s.offset == want,
                            "{seed:x}: step {i} at {}",
                            s.offset
                        );
                    }
                }
            }
            assert!(calls >= 8 && answers >= 8, "{seed:x}: {calls} calls, {answers} answers");
            assert_eq!(c.chord_at(c.bars() - 1).key, c.key, "{seed:x}: home at the end");
        }
    }

    // REQ: GEN-17
    #[test]
    fn latin_keeps_the_clave_and_its_bass_is_a_beat_ahead() {
        let (mut sides, mut ahead) = ([false; 2], 0);
        for seed in 1..=16u32 {
            let (c, bars) = song("latin", seed);
            for (b, (at, p)) in bars.iter().enumerate() {
                if at.kind != SectionKind::Chorus {
                    continue;
                }
                let clave = drum(p, 75, 1);
                if clave == 0 {
                    // Samba: the surdo on 2 and 4.
                    assert_eq!(drum(p, 45, 1) & 0x0010, 0x0010, "{seed:x}");
                    continue;
                }
                let side = [0x1449, 0x4914].iter().position(|&x| x == clave);
                sides[side.unwrap_or_else(|| panic!("{seed:x}: clave {clave:016b}"))] = true;
                let (now, next) = (c.chord_at(b as u32), c.chord_at(b as u32 + 1));
                if at.pos + 1 < at.len && now.bass != next.bass && now.key == next.key {
                    let pc = |d: i32| harmony::degree_to_note(&c.scale, 24 + now.key, d) % 12;
                    assert_eq!(
                        part(p, PART_BASS).unwrap()[12].note % 12,
                        pc(next.bass),
                        "{seed:x} bar {b}"
                    );
                    ahead += 1;
                }
            }
        }
        assert_eq!(sides, [true, true], "both claves");
        assert!(ahead > 20, "{ahead}");
        // Afrobeat's bell is the same clave; amapiano has none.
        let bells = (1..=10u32)
            .filter(|&s| song("afro", s).1.iter().any(|(_, p)| drum(p, 75, 1) == 0x1449))
            .count();
        assert!((1..10).contains(&bells), "{bells} afrobeat tracks of 10");
    }

    // REQ: GEN-17
    #[test]
    fn baroque_is_a_canon_two_bars_apart() {
        for seed in 1..=10u32 {
            let (c, bars) = song("baroque", seed);
            assert!(bars.iter().all(|(_, p)| part(p, PART_DRUMS).is_none()));
            let (mut same, mut heard) = (0, 0);
            for b in 2..bars.len() {
                let (Some(lead), Some(first)) = (part(&bars[b].1, PART_LEAD), part(&bars[b - 2].1, PART_ARP)) else {
                    continue;
                };
                heard += 1;
                assert_eq!(steps(&lead), steps(&first), "{seed:x} bar {b}: the same rhythm");
                // On the same chord it is the same tune an octave up.
                if c.chord_at(b as u32) == c.chord_at(b as u32 - 2) {
                    same += 1;
                    for i in 0..16 {
                        assert!(
                            lead[i].is_rest() || lead[i].note == first[i].note + 12,
                            "{seed:x} bar {b} step {i}"
                        );
                    }
                }
            }
            assert!(
                heard >= 24,
                "{seed:x}: {heard} bars in canon ({same} on the same chord)"
            );
        }
        // A minuet on request.
        let id = TrackId::parse("g3 st=baroque s=1 m=34").unwrap();
        assert_eq!(Composer::new(&id).steps_per_bar(), 12);
    }

    // REQ: GEN-17
    #[test]
    fn trip_hop_hisses_psytrance_rolls_between_kicks_and_jungle_cuts_its_breaks() {
        for seed in 1..=8u32 {
            let (_, bars) = song("triphop", seed);
            assert!(bars.iter().filter(|(_, p)| part(p, PART_FX).is_some()).count() * 3 > bars.len());

            let (_, bars) = song("psytrance", seed);
            for (_, p) in bars.iter().filter(|b| b.0.kind == SectionKind::Drop) {
                assert_eq!(drum(p, KICK, 1), 0x1111);
                assert_eq!(
                    steps(&part(p, PART_BASS).unwrap()),
                    0xEEEE,
                    "{seed:x}: three after every kick"
                );
                assert!(lane(p, PART_ARP, ids::FILTER_CUTOFF).is_some());
            }

            let (_, bars) = song("jungle", seed);
            let drops: Vec<_> = bars.iter().filter(|b| b.0.kind == SectionKind::Drop).collect();
            if drops.is_empty() {
                continue;
            }
            // The even bars are the break; the odd ones its beats in other orders.
            let set = |odd: u32| {
                let mut v: Vec<u32> = drops
                    .iter()
                    .filter(|(at, _)| at.pos % 2 == odd && at.pos % 4 != 3)
                    .map(|(_, p)| drum(p, KICK, 1))
                    .collect();
                v.sort_unstable();
                v.dedup();
                v.len()
            };
            assert_eq!(set(0), 1, "{seed:x}");
            assert!(set(1) >= 3, "{seed:x}: {} cuts", set(1));
            assert!(
                drops.iter().any(|(_, p)| p
                    .tracks()
                    .iter()
                    .any(|t| t.steps[..16].iter().any(|s| s.ratchet() == 2))),
                "{seed:x}: a rush"
            );
        }
    }

    // REQ: GEN-17
    #[test]
    fn a_shuffles_chords_start_behind_the_drums_and_the_bass() {
        // Eight notes in one audio block were more than core 1 had time for (two dropouts a minute).
        let mut chords = 0;
        for seed in 1..6 {
            for (at, p) in song("blues", seed).1 {
                let Some(pad) = part(&p, PART_PAD) else { continue };
                let others = p.tracks().iter().filter(|t| t.part != PART_PAD);
                for (i, s) in pad.iter().enumerate().filter(|(_, s)| !s.is_rest() && s.chord > 0) {
                    chords += 1;
                    for o in others.clone().map(|t| t.steps[i]).filter(|o| !o.is_rest()) {
                        assert!(o.offset != s.offset, "s={seed} bar {} step {i}", at.pos);
                    }
                }
            }
        }
        assert!(chords > 500, "{chords}");
    }
}

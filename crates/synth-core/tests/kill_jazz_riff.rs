// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Task 022: tests that catch the bugs of dev/mutations/022-jazz-riff.tsv (SPEC §13.15.5, §13.15.9).

use synth_core::generative::jazz::{
    Changes, Chord, Func, Quality, SLOTS_PER_BAR, aaba, blues, two_feel, voice_changes, walk,
};
use synth_core::generative::riff::{Hit, RIFF_SCALES, Riff, power_chord};
use synth_core::generative::rng::GenRng;

/// Do the key moves in slots `0..end` use only a fourth up (+5) or a minor third down (+9)?
/// Returns whether so, and how many key moves there were.
fn related_moves(c: &Changes, end: usize) -> (bool, u32) {
    let mut prev = None;
    let mut moves = 0;
    for i in 0..end {
        let s = c.slot(i);
        if matches!(
            s.func,
            Func::Tonic | Func::Two | Func::Five | Func::Tritone | Func::Backdoor | Func::BackdoorFour
        ) {
            if let Some(p) = prev
                && p != s.target
            {
                moves += 1;
                let d = (usize::from(s.target) + 12 - usize::from(p)) % 12;
                if d != 5 && d != 9 {
                    return (false, moves);
                }
            }
            prev = Some(s.target);
        }
    }
    (true, moves)
}

/// Every note of every voicing in `48..=67` (written out, not the constants).
fn check_register(c: &Changes, seed: u32, key: u8) {
    let v = voice_changes(c);
    for (i, vo) in v.iter().enumerate().take(c.len_slots()) {
        for &n in &vo.notes {
            assert!((48..=67).contains(&n), "{seed} key {key} slot {i}: {n}");
        }
    }
}

/// Each voice moves at most 4 semitones between neighbouring slots.
fn check_moves(c: &Changes, seed: u32, key: u8) {
    let v = voice_changes(c);
    for i in 1..c.len_slots() {
        for k in 0..4 {
            let d = v[i].notes[k].abs_diff(v[i - 1].notes[k]);
            assert!(d <= 4, "{seed} key {key} slot {i} voice {k}: {d}");
        }
    }
}

/// Walk and two-feel notes all in `28..=48`.
fn check_bass(c: &Changes, seed: u32, key: u8) {
    let mut rng = GenRng::new(seed.wrapping_add(0x9e37));
    let mut prev: Option<u8> = None;
    for bar in 0..c.bars() {
        let beats = c.beats(bar);
        let next = c.chord_at((bar + 1) % c.bars(), 0);
        let notes = walk(&mut rng, beats, next, prev);
        for &n in &notes {
            assert!((28..=48).contains(&n), "{seed} key {key} bar {bar}: {n}");
        }
        let tf = two_feel(beats, prev);
        for &n in &tf {
            assert!((28..=48).contains(&n), "{seed} key {key} bar {bar}: {n}");
        }
        prev = Some(notes[3]);
    }
}

/// The beat before a change (and beat 4) approaches the next root by a half step, a scale
/// step or from its fifth: the difference is one of 1, 2, 7, 10, 11, never 5.
fn check_approach(c: &Changes, seed: u32, key: u8) {
    let mut rng = GenRng::new(seed.wrapping_add(0x9e37));
    let mut prev: Option<u8> = None;
    for bar in 0..c.bars() {
        let beats = c.beats(bar);
        let next = c.chord_at((bar + 1) % c.bars(), 0);
        let notes = walk(&mut rng, beats, next, prev);
        for i in 0..4 {
            let starts = i == 0 || beats[i - 1] != beats[i];
            if starts {
                continue;
            }
            let after: Chord = if i == 3 { next } else { beats[i + 1] };
            if i == 3 || after != beats[i] {
                let d = (usize::from(notes[i] % 12) + 12 - usize::from(after.root % 12)) % 12;
                assert!(
                    matches!(d, 1 | 2 | 7 | 10 | 11),
                    "{seed} key {key} bar {bar} beat {i}: {d}"
                );
            }
        }
        prev = Some(notes[3]);
    }
}

// REQ: GEN-15
#[test]
fn changes_move_only_by_fourth_up_or_minor_third_down() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        for minor in [false, true] {
            let key = r.below(12) as u8;
            let c = aaba(&mut r, key, minor);
            let (ok, moves) = related_moves(&c, 12);
            assert!(moves >= 1, "{seed} {minor} key {key}: no key move in the first A");
            assert!(ok, "{seed} {minor} key {key}: move not a fourth up or minor third down");
        }
    }
}

// REQ: GEN-15
#[test]
fn a_minor_two_is_half_diminished() {
    let mut found = 0;
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        let key = r.below(12) as u8;
        let c = aaba(&mut r, key, true);
        for i in 0..c.len_slots() {
            let s = c.slot(i);
            if s.func == Func::Two && s.target == key {
                found += 1;
                assert_eq!(
                    s.chord,
                    Chord::new(key + 2, Quality::HalfDim),
                    "{seed} key {key} slot {i}"
                );
            }
        }
    }
    assert!(found > 0, "no home ii found");
}

// REQ: GEN-15
#[test]
fn the_blues_bars_five_and_six() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        let key = r.below(12) as u8;
        let c = blues(&mut r, key);
        assert_eq!(c.bars(), 12, "{seed}");
        for i in 4 * SLOTS_PER_BAR..4 * SLOTS_PER_BAR + SLOTS_PER_BAR {
            assert_eq!(c.slot(i).chord, Chord::new(key + 5, Quality::Dom7), "{seed} slot {i}");
        }
        for i in 5 * SLOTS_PER_BAR..5 * SLOTS_PER_BAR + SLOTS_PER_BAR {
            let chord = c.slot(i).chord;
            let ok = chord == Chord::new(key + 5, Quality::Dom7) || chord == Chord::new(key + 6, Quality::Dim7);
            assert!(ok, "{seed} slot {i}: {chord:?}");
        }
    }
}

// REQ: GEN-15
#[test]
fn a_major_turnaround_third_is_minor() {
    let mut found = 0;
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        let key = r.below(12) as u8;
        let c = aaba(&mut r, key, false);
        for i in 0..c.len_slots() {
            let s = c.slot(i);
            if s.func == Func::Other && s.chord.root == (key + 4) % 12 {
                found += 1;
                assert_eq!(s.chord.quality, Quality::Min7, "{seed} key {key} slot {i}");
            }
        }
    }
    assert!(found > 0, "no iii found");
}

// REQ: GEN-15
#[test]
fn voicings_stay_in_the_left_hand_register() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        for minor in [false, true] {
            let key = r.below(12) as u8;
            let c = aaba(&mut r, key, minor);
            check_register(&c, seed, key);
            let key2 = r.below(12) as u8;
            let b = blues(&mut r, key2);
            check_register(&b, seed, key2);
        }
    }
}

// REQ: GEN-15
#[test]
fn voiced_changes_move_at_most_four() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        for minor in [false, true] {
            let key = r.below(12) as u8;
            let c = aaba(&mut r, key, minor);
            check_moves(&c, seed, key);
            let key2 = r.below(12) as u8;
            let b = blues(&mut r, key2);
            check_moves(&b, seed, key2);
        }
    }
}

// REQ: GEN-15
#[test]
fn the_bass_stays_in_range() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        for minor in [false, true] {
            let key = r.below(12) as u8;
            let c = aaba(&mut r, key, minor);
            check_bass(&c, seed, key);
            let key2 = r.below(12) as u8;
            let b = blues(&mut r, key2);
            check_bass(&b, seed, key2);
        }
    }
}

// REQ: GEN-15
#[test]
fn the_bass_approaches_by_step_or_fifth() {
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        for minor in [false, true] {
            let key = r.below(12) as u8;
            let c = aaba(&mut r, key, minor);
            check_approach(&c, seed, key);
        }
    }
}

// REQ: GEN-13
#[test]
fn accent_roots_follow_the_rule() {
    let (mut accents, mut root0) = (0u32, 0u32);
    for seed in 0..3000u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        for s in riff.steps {
            if s.hit == Hit::Accent {
                accents += 1;
                if s.interval == 0 {
                    root0 += 1;
                }
            }
        }
    }
    assert!(accents > 5000, "{accents}");
    assert!(
        ((35 * accents)..=(55 * accents)).contains(&(root0 * 100)),
        "{root0} of {accents} accents on the root"
    );
}

// REQ: GEN-13
#[test]
fn accent_counts_cover_two_to_five() {
    let mut seen = [false; 6];
    for seed in 0..1200u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        let count = riff.steps.iter().filter(|s| s.hit == Hit::Accent).count();
        assert!((2..=5).contains(&count), "{seed}: {count} accents");
        seen[count] = true;
    }
    assert!(seen[2], "accent count 2 never drawn");
    assert!(seen[3], "accent count 3 never drawn");
    assert!(seen[4], "accent count 4 never drawn");
    assert!(seen[5], "accent count 5 never drawn");
}

// REQ: GEN-13
#[test]
fn the_first_accent_is_usually_on_step_zero() {
    let mut on_zero = 0;
    for seed in 0..2000u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        if riff.steps[0].hit == Hit::Accent {
            on_zero += 1;
        }
    }
    assert!((1100..=1500).contains(&on_zero), "{on_zero} of 2000 on step 0");
}

// REQ: GEN-13
#[test]
fn the_pedal_is_half_eighths_half_sixteenths() {
    let mut six = 0;
    for seed in 0..2000u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        if riff.sixteenths {
            six += 1;
        }
    }
    assert!((800..=1200).contains(&six), "{six} of 2000 in 16ths");
}

// REQ: GEN-13
#[test]
fn the_variation_redraws_the_last_beat() {
    let (mut changed, mut accented) = (0u32, 0u32);
    for seed in 0..400u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        let v = riff.for_bar(seed, 3);
        if v.steps[12] != riff.steps[12] {
            changed += 1;
        }
        if v.steps[12..16].iter().any(|s| s.hit == Hit::Accent) {
            accented += 1;
        }
    }
    assert!(changed >= 50, "{changed} of 400 variations change step 12");
    assert!(accented >= 50, "{accented} of 400 variations accent the last beat");
}

// REQ: GEN-13
#[test]
fn each_variation_is_its_own() {
    let mut differ = 0;
    for seed in 0..300u32 {
        let mut r = GenRng::new(seed);
        let riff = Riff::generate(&mut r, RIFF_SCALES[(seed % 3) as usize]);
        let a = riff.for_bar(seed, 3);
        let b = riff.for_bar(seed, 7);
        if a.steps != b.steps {
            differ += 1;
        }
    }
    assert!(differ >= 270, "{differ} of 300 seed pairs differ");
}

// REQ: GEN-13
#[test]
fn power_chords_clamp_to_127() {
    assert_eq!(power_chord(125, true), ([125, 127, 127], 3));
    assert_eq!(power_chord(124, true), ([124, 127, 127], 3));
    assert_eq!(power_chord(127, true), ([127, 127, 127], 3));
    assert_eq!(power_chord(125, false), ([125, 127, 127], 2));
    assert_eq!(power_chord(60, true), ([60, 67, 72], 3));
}

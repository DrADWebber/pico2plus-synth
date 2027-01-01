// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Voice allocation and stealing (SPEC §5.5, REQ VOI-4, VOI-5, VOI-6).
//!
//! A pure function over a snapshot of the voices, so it's easy to test. The synth carries out the result.

use crate::NUM_PARTS;
use crate::voice::VoiceState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartMode {
    Poly,
    Mono,
    Legato,
}

/// What the allocator needs to know about one voice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceInfo {
    pub part: u8,
    pub note: u8,
    pub state: VoiceState,
    pub age: u32,
    pub level: f32,
    /// The part of the note waiting for this voice's steal fade to end (`Stealing` only), if any.
    pub pending_part: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartLimits {
    pub mode: PartMode,
    pub max_voices: u8,
    pub reserved: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allocation {
    Free(usize),
    Retrigger(usize),
    Reuse { voice: usize, legato: bool },
    Steal(usize),
}

fn is_active(v: &VoiceInfo) -> bool {
    matches!(v.state, VoiceState::Playing | VoiceState::Released)
}

/// Active voices of `part`, with their indexes.
fn active_of(voices: &[VoiceInfo], part: u8) -> impl Iterator<Item = (usize, &VoiceInfo)> {
    voices
        .iter()
        .enumerate()
        .filter(move |(_, v)| v.part == part && is_active(v))
}

/// Stealing voices that will play a note of `part` when their fade ends, with their indexes.
fn pending_for(voices: &[VoiceInfo], part: u8) -> impl Iterator<Item = (usize, &VoiceInfo)> {
    voices
        .iter()
        .enumerate()
        .filter(move |(_, v)| v.state == VoiceState::Stealing && v.pending_part == Some(part))
}

/// The quietest Released voice among `candidates` (ties: lower index).
fn quietest_released<'a>(candidates: impl Iterator<Item = (usize, &'a VoiceInfo)>) -> Option<usize> {
    candidates
        .filter(|(_, v)| v.state == VoiceState::Released)
        .fold(None, |best: Option<(usize, f32)>, (i, v)| match best {
            Some((_, level)) if level <= v.level => best,
            _ => Some((i, v.level)),
        })
        .map(|(i, _)| i)
}

/// The oldest Playing voice among `candidates` (ties: lower index).
fn oldest_playing<'a>(candidates: impl Iterator<Item = (usize, &'a VoiceInfo)>) -> Option<usize> {
    candidates
        .filter(|(_, v)| v.state == VoiceState::Playing)
        .fold(None, |best: Option<(usize, u32)>, (i, v)| match best {
            Some((_, age)) if age <= v.age => best,
            _ => Some((i, v.age)),
        })
        .map(|(i, _)| i)
}

/// Decide which voice plays a new note for `part`; the first rule that matches wins. `None`: drop the note.
pub fn allocate(voices: &[VoiceInfo], part: u8, note: u8, limits: &[PartLimits; NUM_PARTS]) -> Option<Allocation> {
    let lim = limits.get(usize::from(part))?;

    // 1. Mono/legato: reuse the part's voice.
    if lim.mode != PartMode::Poly
        && let Some((i, v)) = active_of(voices, part).next()
    {
        let legato = lim.mode == PartMode::Legato && v.state == VoiceState::Playing;
        return Some(Allocation::Reuse { voice: i, legato });
    }

    // 2. The same note again on this part.
    if let Some((i, _)) = active_of(voices, part).find(|(_, v)| v.note == note) {
        return Some(Allocation::Retrigger(i));
    }

    // 3. The part is at its own limit: steal one of its own. A voice fading out for one of the part's notes counts
    // towards the limit (it plays that note in 2 ms); if only those are left, the new note replaces a waiting one.
    let used = active_of(voices, part).count() + pending_for(voices, part).count();
    if used >= usize::from(lim.max_voices) {
        let own = quietest_released(active_of(voices, part))
            .or_else(|| oldest_playing(active_of(voices, part)))
            .or_else(|| pending_for(voices, part).next().map(|(i, _)| i));
        if let Some(i) = own {
            return Some(Allocation::Steal(i));
        }
    }

    // 4. A free voice.
    if let Some(i) = voices.iter().position(|v| v.state == VoiceState::Idle) {
        return Some(Allocation::Free(i));
    }

    // 5. The quietest released voice of any part.
    if let Some(i) = quietest_released(voices.iter().enumerate()) {
        return Some(Allocation::Steal(i));
    }

    // 6. The part most over its reserve (the requesting part may always steal from itself).
    let mut best: Option<(u8, i32)> = None;
    for p in 0..NUM_PARTS as u8 {
        let active = active_of(voices, p).count() as i32;
        let reserved = limits.get(usize::from(p)).map_or(0, |l| i32::from(l.reserved));
        let over = active - reserved;
        let candidate = over > 0 || (p == part && active > 0);
        if candidate && best.is_none_or(|(_, b)| over > b) {
            best = Some((p, over));
        }
    }
    let (victim_part, _) = best?;
    oldest_playing(active_of(voices, victim_part)).map(Allocation::Steal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_VOICES;

    const POLY: PartLimits = PartLimits {
        mode: PartMode::Poly,
        max_voices: 16,
        reserved: 0,
    };

    fn limits() -> [PartLimits; NUM_PARTS] {
        [POLY; NUM_PARTS]
    }

    fn idle() -> VoiceInfo {
        VoiceInfo {
            part: 0,
            note: 0,
            state: VoiceState::Idle,
            age: 0,
            level: 0.0,
            pending_part: None,
        }
    }

    fn playing(part: u8, note: u8, age: u32) -> VoiceInfo {
        VoiceInfo {
            part,
            note,
            state: VoiceState::Playing,
            age,
            level: 0.8,
            pending_part: None,
        }
    }

    fn released(part: u8, note: u8, age: u32, level: f32) -> VoiceInfo {
        VoiceInfo {
            part,
            note,
            state: VoiceState::Released,
            age,
            level,
            pending_part: None,
        }
    }

    /// 16 voices: `parts[p]` Playing voices for each part p (ages counting up in voice order), the rest Idle.
    fn filled(parts: &[usize]) -> Vec<VoiceInfo> {
        let mut v = Vec::new();
        for (p, &n) in parts.iter().enumerate() {
            for _ in 0..n {
                let age = v.len() as u32 + 1;
                v.push(playing(p as u8, 30 + age as u8, age));
            }
        }
        v.resize(MAX_VOICES, idle());
        v
    }

    /// Plays note-ons (part, note) in order, applying each allocation; returns the allocations.
    fn script(voices: &mut [VoiceInfo], lim: &[PartLimits; NUM_PARTS], notes: &[(u8, u8)]) -> Vec<Option<Allocation>> {
        let mut age = 1000;
        notes
            .iter()
            .map(|&(part, note)| {
                age += 1;
                let a = allocate(voices, part, note, lim);
                if let Some(Allocation::Free(i) | Allocation::Steal(i) | Allocation::Retrigger(i)) = a {
                    voices[i] = playing(part, note, age);
                }
                a
            })
            .collect()
    }

    // REQ: VOI-4
    #[test]
    fn free_voices_are_used_lowest_first() {
        let mut v = vec![idle(); MAX_VOICES];
        let got = script(&mut v, &limits(), &[(0, 60), (0, 62), (1, 64)]);
        assert_eq!(
            got,
            vec![
                Some(Allocation::Free(0)),
                Some(Allocation::Free(1)),
                Some(Allocation::Free(2))
            ]
        );
    }

    // REQ: VOI-5
    #[test]
    fn released_voice_is_stolen_before_playing() {
        let mut v = filled(&[16]);
        v[9] = released(0, 99, 1, 0.5);
        assert_eq!(allocate(&v, 0, 61, &limits()), Some(Allocation::Steal(9)));
    }

    // REQ: VOI-5
    #[test]
    fn quietest_released_is_chosen() {
        let mut v = filled(&[8, 8]);
        v[3] = released(0, 90, 1, 0.5);
        v[12] = released(1, 91, 2, 0.1);
        v[14] = released(1, 92, 3, 0.1);
        assert_eq!(allocate(&v, 0, 61, &limits()), Some(Allocation::Steal(12)));
    }

    // REQ: VOI-5
    #[test]
    fn oldest_note_of_most_over_part_is_stolen() {
        let v = filled(&[10, 6]);
        let mut lim = limits();
        lim[0].reserved = 2;
        // Part 0 is 8 over, part 1 is 6 over: part 0's oldest (voice 0).
        assert_eq!(allocate(&v, 1, 100, &lim), Some(Allocation::Steal(0)));
    }

    // REQ: VOI-4
    #[test]
    fn reserve_is_never_taken() {
        let v = filled(&[12, 4]);
        let mut lim = limits();
        lim[1].reserved = 4;
        assert_eq!(
            allocate(&v, 1, 100, &lim),
            Some(Allocation::Steal(0)),
            "part 1 takes part 0's oldest"
        );
        assert_eq!(
            allocate(&v, 0, 100, &lim),
            Some(Allocation::Steal(0)),
            "part 0 takes its own oldest"
        );
        // Part 2 is under its own reserve; parts 0 and 1 are exactly at theirs. Part 2 must steal from itself.
        let v = filled(&[11, 4, 1]);
        let mut lim = limits();
        lim[0].reserved = 11;
        lim[1].reserved = 4;
        lim[2].reserved = 4;
        assert_eq!(allocate(&v, 2, 100, &lim), Some(Allocation::Steal(15)));
    }

    // REQ: VOI-4
    #[test]
    fn nothing_to_steal_drops_the_note() {
        let v = filled(&[10, 6]);
        let mut lim = limits();
        lim[0].reserved = 10;
        lim[1].reserved = 6;
        assert_eq!(allocate(&v, 2, 60, &lim), None);
    }

    // REQ: VOI-4
    #[test]
    fn max_voices_steals_own_even_with_idle_voices() {
        let v = filled(&[2]);
        let mut lim = limits();
        lim[0].max_voices = 2;
        assert_eq!(allocate(&v, 0, 100, &lim), Some(Allocation::Steal(0)));
    }

    // REQ: VOI-5
    #[test]
    fn same_note_retriggers() {
        let v = filled(&[3]);
        assert_eq!(allocate(&v, 0, v[1].note, &limits()), Some(Allocation::Retrigger(1)));
        // The same note on another part is a new voice.
        assert_eq!(allocate(&v, 1, v[1].note, &limits()), Some(Allocation::Free(3)));
    }

    // REQ: VOI-6
    #[test]
    fn mono_reuses_and_legato_flag() {
        let mut lim = limits();
        lim[0].mode = PartMode::Mono;
        let mut v = filled(&[1]);
        assert_eq!(
            allocate(&v, 0, 80, &lim),
            Some(Allocation::Reuse {
                voice: 0,
                legato: false
            })
        );
        lim[0].mode = PartMode::Legato;
        assert_eq!(
            allocate(&v, 0, 80, &lim),
            Some(Allocation::Reuse { voice: 0, legato: true })
        );
        v[0].state = VoiceState::Released;
        assert_eq!(
            allocate(&v, 0, 80, &lim),
            Some(Allocation::Reuse {
                voice: 0,
                legato: false
            })
        );
        // No voice yet: a free one.
        assert_eq!(allocate(&v, 1, 80, &lim), Some(Allocation::Free(1)));
    }

    // REQ: VOI-5
    #[test]
    fn stealing_voices_are_skipped() {
        let mut v = filled(&[16]);
        v[0].state = VoiceState::Stealing;
        v[1].state = VoiceState::Stealing;
        // The oldest Playing voice is now voice 2; a Stealing voice is never chosen.
        assert_eq!(allocate(&v, 0, 120, &limits()), Some(Allocation::Steal(2)));
        // Stealing voices don't count towards max_voices.
        let mut lim = limits();
        lim[0].max_voices = 15;
        assert_eq!(allocate(&v, 0, 120, &lim), Some(Allocation::Steal(2)));
        lim[0].max_voices = 14;
        assert_eq!(allocate(&v, 0, 120, &lim), Some(Allocation::Steal(2)));
    }

    // REQ: VOI-4, VOI-5
    #[test]
    fn notes_waiting_for_a_steal_fade_count_towards_max_voices() {
        // Part 0 at max_voices 4: two Released voices, two already fading out for new notes of part 0 (AUD-2).
        let mut v = vec![idle(); MAX_VOICES];
        v[0] = released(0, 60, 1, 0.5);
        v[1] = released(0, 64, 2, 0.3);
        for i in [2, 3] {
            v[i] = released(0, 40 + i as u8, i as u32, 0.4);
            v[i].state = VoiceState::Stealing;
            v[i].pending_part = Some(0);
        }
        let mut lim = limits();
        lim[0].max_voices = 4;
        // 2 active + 2 waiting = 4: steal the quietest Released, not an idle voice.
        assert_eq!(allocate(&v, 0, 70, &lim), Some(Allocation::Steal(1)));
        // Only waiting voices left: the new note replaces a waiting one.
        v[0].state = VoiceState::Stealing;
        v[0].pending_part = Some(0);
        v[1].state = VoiceState::Stealing;
        v[1].pending_part = Some(0);
        assert_eq!(allocate(&v, 0, 70, &lim), Some(Allocation::Steal(0)));
        // A voice fading out for another part's note doesn't count for part 0.
        v[3].pending_part = Some(1);
        assert_eq!(allocate(&v, 0, 70, &lim), Some(Allocation::Free(4)));
    }

    // REQ: VOI-4
    #[test]
    fn bad_part_index_is_none() {
        let v = filled(&[1]);
        assert_eq!(allocate(&v, 8, 60, &limits()), None);
        assert_eq!(allocate(&[], 0, 60, &limits()), None);
    }
}

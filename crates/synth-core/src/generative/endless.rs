// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Endless mode (SPEC §13.11.1, REQ GEN-8): the next track's id from the last one. The seed is derived, and the
//! mood wanders by 1/f steps around the **home** mood (what the user set), so a session drifts slowly and is
//! reproducible from its first id while no button is pressed.

use super::pink::Pink;
use super::rng::GenRng;
use super::{Mood, TrackId};
use crate::seq::hash::{derive, tag};

/// Largest step of energy, darkness, density and chaos per track, and how far each may wander from home.
pub const STEP: i32 = 8;
pub const WANDER: i32 = 15;
/// Largest step of the tempo range per track (BPM), and how far it may wander from home.
pub const TEMPO_STEP: i32 = 4;
pub const TEMPO_WANDER: i32 = 8;

/// The largest value a `Pink` gives (8 rows and the white term, each ±2048).
const PINK_MAX: i32 = 9 * 2048;

#[derive(Clone, Copy, Debug)]
pub struct Endless {
    home: Mood,
    /// One 1/f walk each for energy, darkness, density, chaos and tempo.
    walks: [Pink; 5],
}

impl Endless {
    pub const fn new(home: Mood) -> Self {
        Endless {
            home,
            walks: [Pink::new(); 5],
        }
    }

    pub fn home(&self) -> Mood {
        self.home
    }

    /// A new home (a button changed the energy): the walk goes on from there.
    pub fn set_home(&mut self, home: Mood) {
        self.home = home;
    }

    /// The track after `id`: seed `derive(seed, tag("next"), 0)`, same style, each mood value moved by a 1/f step.
    pub fn next(&mut self, id: &TrackId) -> TrackId {
        let seed = derive(id.seed, tag("next"), 0);
        let mut rng = GenRng::new(seed);
        let mut steps = [0i32; 5];
        for (k, s) in steps.iter_mut().enumerate() {
            let max = if k == 4 { TEMPO_STEP } else { STEP };
            let v = self.walks[k].next(&mut rng);
            *s = (v * max / PINK_MAX).clamp(-max, max);
        }
        let (m, h) = (id.mood, self.home);
        let walk = |cur: u8, home: u8, step: i32| -> u8 {
            let (lo, hi) = ((i32::from(home) - WANDER).max(0), (i32::from(home) + WANDER).min(100));
            (i32::from(cur) + step).clamp(lo, hi) as u8
        };
        // The tempo range: 0 means the style's, so start from that; the width stays the home range's.
        let style = id.style.style().tempo;
        let range = |lo: u8, hi: u8| if lo == 0 { style } else { (lo, hi) };
        let (home_lo, home_hi) = range(h.tempo_min, h.tempo_max);
        let (cur_lo, _) = range(m.tempo_min, m.tempo_max);
        let width = i32::from(home_hi) - i32::from(home_lo);
        let lo_min = (i32::from(home_lo) - TEMPO_WANDER).max(60);
        let lo_max = (i32::from(home_lo) + TEMPO_WANDER).min(200 - width).max(lo_min);
        let lo = (i32::from(cur_lo) + steps[4]).clamp(lo_min, lo_max);
        TrackId {
            version: id.version,
            style: id.style,
            seed,
            mood: Mood {
                energy: walk(m.energy, h.energy, steps[0]),
                darkness: walk(m.darkness, h.darkness, steps[1]),
                density: walk(m.density, h.density, steps[2]),
                chaos: walk(m.chaos, h.chaos, steps[3]),
                tempo_min: lo as u8,
                tempo_max: (lo + width) as u8,
            },
            // A meter holds while the style does (SPEC §13.15.3).
            meter: id.meter,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(first: &str, n: usize) -> Vec<TrackId> {
        let first = TrackId::parse(first).unwrap();
        let mut e = Endless::new(first.mood);
        let mut ids = vec![first];
        for _ in 1..n {
            let next = e.next(ids.last().unwrap());
            ids.push(next);
        }
        ids
    }

    // REQ: GEN-8
    #[test]
    fn an_endless_session_is_reproducible_from_its_first_id() {
        let (a, b) = (chain("g3 s=7 e=70", 40), chain("g3 s=7 e=70", 40));
        assert_eq!(a, b);
        for w in a.windows(2) {
            assert_eq!(w[1].seed, derive(w[0].seed, tag("next"), 0));
            assert_eq!(w[1].style, w[0].style);
        }
        assert_ne!(chain("g3 s=8 e=70", 5), a[..5], "another first id, another session");
    }

    // REQ: GEN-8
    #[test]
    fn the_mood_wanders_slowly_and_stays_near_home() {
        for first in [
            "g3 s=1",
            "g3 s=2 e=0 d=100 n=5 c=97",
            "g3 st=techno s=3 t=190-200",
            "g3 s=4 t=60-64",
        ] {
            let ids = chain(first, 400);
            let home = ids[0].mood;
            let (home_lo, home_hi) = if home.tempo_min == 0 {
                ids[0].style.style().tempo
            } else {
                (home.tempo_min, home.tempo_max)
            };
            let get = |m: &Mood| [m.energy, m.darkness, m.density, m.chaos];
            let mut moved = [false; 4];
            for w in ids.windows(2) {
                let (a, b) = (get(&w[0].mood), get(&w[1].mood));
                for k in 0..4 {
                    let h = i32::from(get(&home)[k]);
                    let (x, y) = (i32::from(a[k]), i32::from(b[k]));
                    assert!((y - x).abs() <= STEP, "{first}: step {x} → {y}");
                    assert!(
                        (y - h).abs() <= WANDER && (0..=100).contains(&y),
                        "{first}: {y} from home {h}"
                    );
                    moved[k] |= x != y;
                }
                let m = w[1].mood;
                assert!(
                    60 <= m.tempo_min && m.tempo_min <= m.tempo_max && m.tempo_max <= 200,
                    "{m:?}"
                );
                assert_eq!(m.tempo_max - m.tempo_min, home_hi - home_lo, "the width stays");
                assert!(
                    (i32::from(m.tempo_min) - i32::from(home_lo)).abs() <= TEMPO_WANDER,
                    "{first}: {m:?}"
                );
                if w[0].mood.tempo_min != 0 {
                    assert!((i32::from(m.tempo_min) - i32::from(w[0].mood.tempo_min)).abs() <= TEMPO_STEP);
                }
                // Every id prints and parses back the same.
                let mut s = String::new();
                w[1].write(&mut s).unwrap();
                assert_eq!(TrackId::parse(&s), Some(w[1]), "{s}");
            }
            assert!(
                moved.iter().all(|&m| m),
                "{first}: every value moves sometimes: {moved:?}"
            );
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! L-system melodies (SPEC §13.6.3, REQ GEN-5). Alphabet `F + - [ ] R H A B`; axiom `A`; a rule set gives A and
//! B their replacements. Expanded `depth` times in place-limited buffers (512 symbols), then read as a phrase: `F`
//! plays the current degree for a step, `R` rests a step, `H` holds the last note a step longer, `+`/`-` move the
//! degree, `[`/`]` push and pop it.

use super::{Melody, Rhythm};

pub const MAX_LEN: usize = 512;

/// The 12 rule sets: (A → …, B → …). Designed for M7.6 (the spec leaves them open): short motifs that grow into
/// phrases with returns (`[ ]`), rests and held notes.
pub const RULES: [(&str, &str); 12] = [
    ("F+FB", "F-A"),
    ("FRF+A", "F-F"),
    ("[F+F]F-B", "FRA"),
    ("F+F-FB", "HFA"),
    ("F[+F]A", "F-FR"),
    ("FF+B", "F--A"),
    ("F+[FA]F", "R-F"),
    ("FHF-B", "F+A+F"),
    ("F[-FB]+F", "FA"),
    ("F+FRB", "-FA"),
    ("[F]+A-F", "FRB"),
    ("F-F+B", "F[+A]R"),
];

/// The string after `depth` expansions of rule set `rules` (cut at 512 symbols), and its length.
pub fn expand(rules: usize, depth: u8) -> ([u8; MAX_LEN], usize) {
    let (a, b) = RULES[rules % RULES.len()];
    let (mut cur, mut next) = ([0u8; MAX_LEN], [0u8; MAX_LEN]);
    cur[0] = b'A';
    let mut len = 1;
    for _ in 0..depth {
        let mut n = 0;
        for &c in &cur[..len] {
            let rep: &[u8] = match c {
                b'A' => a.as_bytes(),
                b'B' => b.as_bytes(),
                _ => core::slice::from_ref(&c),
            };
            for &r in rep {
                if n < MAX_LEN {
                    next[n] = r;
                    n += 1;
                }
            }
        }
        core::mem::swap(&mut cur, &mut next);
        len = n;
    }
    (cur, len)
}

/// A phrase read from the string: hits, held steps (`H`: the note before goes on), degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Phrase {
    pub rhythm: Rhythm,
    pub holds: u64,
    pub melody: Melody,
}

/// `len` steps (≤ 64) read from rule set `rules` expanded `depth` times; `step` is the degree move of `+`/`-`
/// (1, or 2 when chaos > 60). Degrees stay within ±`range`.
pub fn phrase(rules: usize, depth: u8, step: i8, range: i8, len: u8) -> Phrase {
    let (s, n) = expand(rules, depth);
    let len = len.min(64);
    let mut p = Phrase {
        rhythm: Rhythm {
            hits: 0,
            accents: 0,
            len,
        },
        holds: 0,
        melody: Melody::rests(len),
    };
    let (mut deg, mut stack, mut sp) = (0i8, [0i8; 8], 0usize);
    let mut i = 0u8;
    // Read the string, round again if it's shorter than the phrase.
    for &c in s[..n].iter().cycle().take(MAX_LEN * 4) {
        if i >= len {
            break;
        }
        match c {
            b'F' => {
                p.rhythm.hits |= 1 << i;
                p.melody.degrees[usize::from(i)] = deg;
                i += 1;
            }
            b'R' => i += 1,
            b'H' => {
                p.holds |= 1 << i;
                i += 1;
            }
            b'+' => deg = (deg + step).clamp(-range, range),
            b'-' => deg = (deg - step).clamp(-range, range),
            b'[' if sp < 8 => {
                stack[sp] = deg;
                sp += 1;
            }
            b']' if sp > 0 => {
                sp -= 1;
                deg = stack[sp];
            }
            _ => {}
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-5
    #[test]
    fn expansion_gives_the_known_strings_and_stays_within_512() {
        let text = |r, d| {
            let (s, n) = expand(r, d);
            String::from_utf8(s[..n].to_vec()).unwrap()
        };
        assert_eq!(text(0, 0), "A");
        assert_eq!(text(0, 1), "F+FB");
        assert_eq!(text(0, 2), "F+FF-A");
        assert_eq!(text(0, 3), "F+FF-F+FB");
        // Expected values from an independent Python expansion.
        let deep = text(2, 5);
        assert_eq!(deep.len(), 26);
        assert_eq!(&deep[..16], "[F+F]F-FR[F+F]F-");
        for r in 0..RULES.len() {
            for d in 3..=8 {
                assert!(expand(r, d).1 <= MAX_LEN);
            }
        }
    }

    // REQ: GEN-5
    #[test]
    fn a_phrase_plays_rests_holds_and_stays_in_range() {
        // "F+FF-F+FB": degrees 0, 1, 1, 0, 1.
        let p = phrase(0, 3, 1, 4, 5);
        assert_eq!(p.rhythm.hits, 0b11111);
        assert_eq!(&p.melody.degrees[..5], &[0, 1, 1, 0, 1]);
        // Rule set 1 at depth 2 is "FRF+FRF+A"… : a rest at step 1.
        let q = phrase(1, 2, 1, 4, 4);
        assert!(!q.rhythm.hit(1) && q.rhythm.hit(0) && q.rhythm.hit(2));
        // Holds: rule set 3 has H.
        assert_ne!(phrase(3, 4, 1, 4, 32).holds, 0);
        for r in 0..RULES.len() {
            let p = phrase(r, 5, 2, 5, 64);
            assert!(
                p.melody
                    .degrees
                    .iter()
                    .all(|&d| d == Melody::REST || (-5..=5).contains(&d))
            );
            assert!(p.rhythm.hits != 0, "rule set {r} plays something");
        }
    }
}

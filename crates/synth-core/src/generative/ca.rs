// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Elementary cellular automata (SPEC §13.6.3, REQ GEN-5) on a ring of `width` cells (≤ 32) in a `u32`: one
//! generation per bar, the row is a rhythm.

use super::Rhythm;

/// Rules by character: ordered, complex, chaotic.
pub const ORDERED: [u8; 2] = [90, 150];
pub const COMPLEX: [u8; 2] = [110, 54];
pub const CHAOTIC: [u8; 3] = [30, 45, 86];

/// The next generation: cell i = bit `(l << 2 | c << 1 | r)` of `rule`, neighbours wrapping round.
pub fn step(row: u32, rule: u8, width: u8) -> u32 {
    let w = u32::from(width.clamp(1, 32));
    let mask = if w == 32 { u32::MAX } else { (1 << w) - 1 };
    let row = row & mask;
    let mut next = 0;
    for i in 0..w {
        let bit = |j: u32| (row >> (j % w)) & 1;
        let (l, c, r) = (bit(i + w - 1), bit(i), bit(i + 1));
        next |= ((u32::from(rule) >> (l << 2 | c << 1 | r)) & 1) << i;
    }
    next
}

/// A row as a rhythm of `width` steps.
pub fn rhythm(row: u32, width: u8) -> Rhythm {
    let w = width.clamp(1, 32);
    let mask = if w == 32 { u32::MAX } else { (1 << w) - 1 };
    Rhythm {
        hits: u64::from(row & mask),
        accents: 0,
        len: w,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-5
    #[test]
    fn rules_follow_their_formulas() {
        let rot_l = |x: u32| x.rotate_left(1);
        let rot_r = |x: u32| x.rotate_right(1);
        for row in [0x1u32, 0xDEAD_BEEF, 0x8000_0001, 0x1234_5678] {
            // Bit i's left neighbour is bit i − 1 (rot_l brings it to i), right is i + 1.
            assert_eq!(step(row, 90, 32), rot_l(row) ^ rot_r(row), "90 = l ^ r");
            assert_eq!(step(row, 150, 32), rot_l(row) ^ row ^ rot_r(row), "150 = l ^ c ^ r");
            assert_eq!(step(row, 204, 32), row, "204 = identity");
            assert_eq!(step(row, 0, 32), 0, "0 dies");
        }
    }

    // REQ: GEN-5
    #[test]
    fn asymmetric_rule_30_has_its_known_rows() {
        // Cells left to right = bit 13 … 19 (bit i's left neighbour is i − 1).
        let text = |row: u32| {
            (13..20)
                .map(|i| if row >> i & 1 == 1 { '1' } else { '.' })
                .collect::<String>()
        };
        let mut row = 1u32 << 16;
        let mut rows = Vec::new();
        for _ in 0..4 {
            rows.push(text(row));
            row = step(row, 30, 32);
        }
        assert_eq!(rows, ["...1...", "..111..", ".11..1.", "11.1111"]);
    }

    // REQ: GEN-5
    #[test]
    fn rule_90_from_one_cell_is_pascals_triangle_mod_2() {
        // Centre cell 16; generation g: cell 16 + k is C(g, (g + k)/2) mod 2 when g + k is even.
        let mut row = 1u32 << 16;
        for g in 0..15i32 {
            for k in -15..=15i32 {
                let cell = (row >> (16 + k)) & 1;
                let want = if (g + k) % 2 == 0 && k.abs() <= g {
                    let n = (g + k) / 2;
                    // C(g, n) is odd iff n's bits are a subset of g's (Lucas).
                    u32::from(n & g == n)
                } else {
                    0
                };
                assert_eq!(cell, want, "generation {g}, offset {k}");
            }
            row = step(row, 90, 32);
        }
    }
}

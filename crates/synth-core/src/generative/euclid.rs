// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Euclidean rhythms (SPEC §13.6.3, REQ GEN-5): `k` hits spread as evenly as possible over `n` steps.

use super::Rhythm;

/// Step `i` is a hit iff `((i + r) · k) mod n < k` (the Bresenham form of Bjorklund's algorithm). `k ≤ n ≤ 64`.
pub fn generate(k: u8, n: u8, rotation: u8) -> Rhythm {
    let n = n.clamp(1, 64);
    let k = u32::from(k.min(n));
    let (n32, r) = (u32::from(n), u32::from(rotation));
    let mut hits = 0u64;
    for i in 0..n32 {
        if ((i + r) * k) % n32 < k {
            hits |= 1 << i;
        }
    }
    Rhythm {
        hits,
        accents: 0,
        len: n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: &Rhythm) -> String {
        (0..r.len).map(|i| if r.hit(i) { 'x' } else { '.' }).collect()
    }

    // REQ: GEN-5
    #[test]
    fn hits_are_k_and_evenly_spread() {
        assert_eq!(text(&generate(4, 16, 0)), "x...x...x...x...");
        assert_eq!(text(&generate(3, 8, 0)), "x..x..x.");
        assert_eq!(text(&generate(5, 8, 0)), "x.x.xx.x");
        for (k, n) in [(0, 16), (5, 16), (7, 12), (13, 64), (64, 64)] {
            let r = generate(k, n, 3);
            assert_eq!(r.hits.count_ones(), u32::from(k), "{k}/{n}");
            // Even: the gaps between hits differ by at most one step.
            let idx: Vec<u8> = (0..n).filter(|&i| r.hit(i)).collect();
            if idx.len() > 1 {
                let gaps: Vec<u8> = idx.windows(2).map(|w| w[1] - w[0]).collect();
                let (lo, hi) = (gaps.iter().min().unwrap(), gaps.iter().max().unwrap());
                assert!(hi - lo <= 1, "{k}/{n}: {}", text(&r));
            }
        }
        // Rotation shifts the pattern.
        assert_eq!(text(&generate(4, 16, 2)), "..x...x...x...x.");
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! 1/f ("pink") noise by Voss-McCartney (SPEC §13.6.3, REQ GEN-5): 8 rows, row `k` renewed every 2^k steps, plus
//! a white term. Integer only (D-17). Used as a slow random walk over scale degrees.

use super::Melody;
use super::rng::GenRng;

pub const ROWS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pink {
    rows: [i16; ROWS],
    n: u32,
}

/// −2048..=2047.
fn value(rng: &mut GenRng) -> i16 {
    rng.below(4096) as i16 - 2048
}

impl Pink {
    pub const fn new() -> Self {
        Pink { rows: [0; ROWS], n: 0 }
    }

    /// The next value, about −18,400..=18,400.
    pub fn next(&mut self, rng: &mut GenRng) -> i32 {
        self.n = self.n.wrapping_add(1);
        let row = self.n.trailing_zeros() as usize;
        if let Some(r) = self.rows.get_mut(row) {
            *r = value(rng);
        }
        self.rows.iter().map(|&r| i32::from(r)).sum::<i32>() + i32::from(value(rng))
    }

    /// A walk of `len` steps over scale degrees `−range..=range`.
    pub fn melody(&mut self, range: i8, len: u8, rng: &mut GenRng) -> Melody {
        let mut m = Melody::rests(len);
        let range = i32::from(range);
        for d in m.degrees.iter_mut().take(usize::from(len.min(64))) {
            *d = (self.next(rng) * range / 8192).clamp(-range, range) as i8;
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::fft_magnitudes;

    /// Mean power per bin in octave bands (band j: bins N/2^(j+1) .. N/2^j), averaged over consecutive segments of
    /// 16,384 values (Welch): one 16,384-point FFT leaves the low bands (64 bins) ±0.5 dB noisy, too much to judge a
    /// 2–4 dB/octave slope.
    fn band_db(x: &[f32]) -> Vec<f32> {
        let mut power = [0.0_f32; 8];
        let segments = x.as_chunks::<16_384>().0;
        let count = segments.len() as f32;
        for seg in segments {
            let m = fft_magnitudes(seg.as_slice());
            let n = m.len() - 1;
            for (j, p) in power.iter_mut().enumerate() {
                let (lo, hi) = (n >> (j + 2), n >> (j + 1));
                *p += m[lo..hi].iter().map(|v| v * v).sum::<f32>() / (hi - lo) as f32 / count;
            }
        }
        power.iter().map(|p| 10.0 * p.log10()).collect()
    }

    // REQ: GEN-5
    #[test]
    fn power_falls_about_3_db_per_octave_and_white_is_flat() {
        let mut rng = GenRng::new(5);
        let mut pink = Pink::new();
        let x: Vec<f32> = (0..8 * 16_384).map(|_| pink.next(&mut rng) as f32).collect();
        let b = band_db(&x);
        // Bands 2–7 (those the 8 rows cover): each octave down is 2–4 dB louder.
        for j in 1..6 {
            let slope = b[j + 1] - b[j];
            assert!(
                (2.0..=4.0).contains(&slope),
                "octave {}→{}: {slope:.2} dB ({b:?})",
                j + 1,
                j + 2
            );
        }
        let w: Vec<f32> = (0..8 * 16_384).map(|_| f32::from(value(&mut rng))).collect();
        let b = band_db(&w);
        for j in 1..6 {
            assert!((b[j + 1] - b[j]).abs() <= 1.0, "white not flat: {b:?}");
        }
    }

    // REQ: GEN-5, GEN-9
    #[test]
    fn the_walk_stays_in_range_and_repeats_with_its_seed() {
        let walk = |seed| Pink::new().melody(5, 64, &mut GenRng::new(seed));
        let a = walk(1);
        assert!(a.degrees.iter().all(|d| (-5..=5).contains(d)));
        assert_eq!(a, walk(1));
        let distinct = (0..100u32)
            .map(walk)
            .collect::<Vec<_>>()
            .iter()
            .enumerate()
            .filter(|(i, m)| !(0..*i).any(|k| walk(k as u32) == **m))
            .count();
        assert!(distinct >= 95, "{distinct} of 100 seeds distinct");
    }
}

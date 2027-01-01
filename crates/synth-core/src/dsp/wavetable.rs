// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Wavetables: format, factory-table generator and the SRAM pool (SPEC §6.4, REQ ENG-6).
//!
//! A table has `FRAMES` frames. Each frame is stored at `LEVELS` mip levels: level `L` has `512 >> L` samples and
//! holds harmonics up to `(512 >> L) / 4`, so it can be read with linear interpolation without aliasing as long as
//! its top harmonic stays below 0.45·fs. Samples are `i16`.

use super::fastmath::{clamp, sin_cycles};
use super::rng::Rng;

pub const FRAMES: usize = 16;
pub const LEVELS: usize = 7;
/// Samples of level 0.
pub const LEN0: usize = 512;
/// Samples per frame over all levels: 512 + 256 + … + 8.
pub const FRAME_LEN: usize = 1016;
pub const TABLE_LEN: usize = FRAMES * FRAME_LEN;
/// Factory tables (ids 0..NUM_TABLES).
pub const NUM_TABLES: usize = 16;
/// Tables resident at once (SPEC §3.6: 4 × 32 KB).
pub const POOL_SLOTS: usize = 4;

/// Offset of level `l` inside a frame.
pub const fn level_offset(l: usize) -> usize {
    2 * LEN0 - ((2 * LEN0) >> l)
}

/// Number of samples at level `l`.
pub const fn level_len(l: usize) -> usize {
    LEN0 >> l
}

/// Highest harmonic stored at level `l`.
pub const fn level_harmonics(l: usize) -> usize {
    level_len(l) / 4
}

/// The names of the factory tables, in id order (`wt.osc1.table`).
pub const TABLE_NAMES: [&str; NUM_TABLES] = [
    "saw-square",
    "pulse-sweep",
    "sine-saw",
    "vowels",
    "resonant",
    "odd-even",
    "drawbars",
    "primes",
    "comb",
    "brightness",
    "triangle-saw",
    "hollow",
    "tilt-up",
    "growl",
    "noise-band",
    "octaves",
];

/// Amplitude of harmonic `k` (1..=128) at morph position `x` (0..1) for factory table `id`.
fn amplitude(id: usize, k: usize, x: f32, noise: &[[f32; 128]; 2]) -> f32 {
    let kf = k as f32;
    let odd = k % 2 == 1;
    let gauss = |c: f32, w: f32| libm::expf(-(kf - c) * (kf - c) / (2.0 * w * w));
    match id {
        0 => (if odd { 1.0 } else { 1.0 - x }) / kf, // saw → square
        1 => {
            // pulse, duty 50 % → 5 %
            let duty = 0.5 - 0.45 * x;
            sin_cycles(0.5 * kf * duty).abs() / kf
        }
        2 => {
            // sine → saw: harmonics fade in from the bottom
            let top = 1.0 + x * 127.0;
            clamp(top - kf + 1.0, 0.0, 1.0) / kf
        }
        3 => gauss(3.0 + 5.0 * x, 1.5) + 0.5 * gauss(9.0 + 18.0 * x, 3.0) + 0.02 / kf, // vowel-like formants
        4 => (0.3 + 3.0 * gauss(1.0 + 30.0 * x, 1.5)) / kf,                            // resonant peak sweeping up
        5 => (if odd { 1.0 - x } else { x } + 0.05) / kf,                              // odd harmonics → even harmonics
        6 => {
            // organ drawbars: 1, 2, 3, 4, 6, 8, morphing from a soft to a full registration
            let w = |a: f32, b: f32| a + (b - a) * x;
            match k {
                1 => 1.0,
                2 => w(0.2, 0.8),
                3 => w(0.5, 0.7),
                4 => w(0.0, 0.6),
                6 => w(0.0, 0.5),
                8 => w(0.0, 0.5),
                _ => 0.0,
            }
        }
        7 => {
            // primes, fading towards all harmonics
            let prime = matches!(
                k,
                1 | 2 | 3 | 5 | 7 | 11 | 13 | 17 | 19 | 23 | 29 | 31 | 37 | 41 | 43 | 47
            );
            (if prime { 1.0 } else { x * 0.5 }) / kf
        }
        8 => super::fastmath::cos_cycles(0.25 * kf * (0.1 + 0.9 * x)).abs() / kf, // moving comb notches
        9 => libm::powf(kf, -(3.0 - 2.5 * x)),                                    // dark → bright
        10 => {
            // triangle → saw
            if odd { (1.0 - x) / (kf * kf) + x / kf } else { x / kf }
        }
        11 => (if k.is_multiple_of(3) { 1.0 - x } else { 1.0 }) / kf, // every third harmonic fades out
        12 => libm::powf(kf, -1.0 + 0.8 * x) / (1.0 + kf / 64.0),     // spectral tilt upwards
        13 => gauss(2.0 + 12.0 * x, 1.0) + gauss(6.0 + 24.0 * (1.0 - x), 2.0) + 0.01 / kf, // two formants crossing
        14 => (noise[0][k - 1] * (1.0 - x) + noise[1][k - 1] * x) / libm::sqrtf(kf), // fixed random spectra
        15 => {
            // sine → octave stack (1, 2, 4, 8, …)
            if k.is_power_of_two() {
                if k == 1 { 1.0 } else { x / libm::log2f(kf) }
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

/// Phase (in cycles) of harmonic `k` for table `id`. Tables with dense spectra (formants, noise band, tilt) get
/// Schroeder phases (π·k²/N), which spread their energy over the cycle (low crest factor, so they aren't much quieter
/// than the others at the same peak). Tables whose shape matters (saw, square, pulse, triangle …) keep phase 0.
fn phase(id: usize, k: usize) -> f32 {
    match id {
        3 | 4 | 7 | 8 | 9 | 12 | 13 | 14 => (k * k) as f32 / (2.0 * 128.0),
        _ => 0.0,
    }
}

/// Fills `out` (TABLE_LEN samples) with factory table `id` (out of range → silence).
/// Slow (a few million sines); done once per table, never on the audio path.
pub fn generate(id: usize, out: &mut [i16]) {
    let Some(out) = out.get_mut(..TABLE_LEN) else {
        return;
    };
    out.fill(0);
    if id >= NUM_TABLES {
        return;
    }
    let mut rng = Rng::new(0x5EED_0000 + id as u32);
    let mut noise = [[0.0_f32; 128]; 2];
    for row in noise.iter_mut() {
        for v in row.iter_mut() {
            *v = rng.next_f32();
        }
    }
    let mut amps = [0.0_f32; 129];
    for f in 0..FRAMES {
        let x = f as f32 / (FRAMES - 1) as f32;
        for (k, a) in amps.iter_mut().enumerate().skip(1) {
            *a = amplitude(id, k, x, &noise);
        }
        // One gain per frame (from level 0), used for all its levels, so loudness doesn't change between levels.
        let mut scale = 0.0_f32;
        for l in 0..LEVELS {
            let n = level_len(l);
            let mut buf = [0.0_f32; LEN0];
            for (i, b) in buf.iter_mut().take(n).enumerate() {
                let t = i as f32 / n as f32;
                *b = (1..=level_harmonics(l))
                    .map(|k| amps[k] * sin_cycles(k as f32 * t + phase(id, k)))
                    .sum();
            }
            if l == 0 {
                let peak = buf.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
                scale = if peak > 1e-9 { 1.0 / peak } else { 0.0 };
            }
            let base = f * FRAME_LEN + level_offset(l);
            for (i, b) in buf.iter().take(n).enumerate() {
                out[base + i] = (clamp(b * scale, -1.0, 1.0) * 32767.0) as i16;
            }
        }
    }
}

/// Up to `POOL_SLOTS` tables in SRAM, replaced least-recently-used.
pub struct WavetablePool {
    data: [[i16; TABLE_LEN]; POOL_SLOTS],
    ids: [Option<u8>; POOL_SLOTS],
    /// Slots being copied in a block at a time (`start_load`): how many samples are in so far. Voices don't see a
    /// slot until it is complete.
    loading: [Option<usize>; POOL_SLOTS],
    last_used: [u32; POOL_SLOTS],
    clock: u32,
    /// A slot lent out as plain memory (`lend`): not assigned to any table until it is given back.
    lent: Option<usize>,
}

impl Default for WavetablePool {
    fn default() -> Self {
        Self::new()
    }
}

impl WavetablePool {
    pub const fn new() -> Self {
        WavetablePool {
            data: [[0; TABLE_LEN]; POOL_SLOTS],
            ids: [None; POOL_SLOTS],
            loading: [None; POOL_SLOTS],
            last_used: [0; POOL_SLOTS],
            clock: 0,
            lent: None,
        }
    }

    /// The slot holding table `id`, if resident and completely loaded.
    pub fn slot_of(&self, id: u8) -> Option<usize> {
        self.resident(id).filter(|&s| self.loading[s].is_none())
    }

    /// The slot assigned to table `id`, loaded or still loading.
    fn resident(&self, id: u8) -> Option<usize> {
        self.ids.iter().position(|&s| s == Some(id))
    }

    /// Makes table `id` resident and returns its slot. Prefers an empty slot, then the least recently used one
    /// that isn't in `keep`. Returns `(slot, true)` if the slot must be filled (see `fill`).
    pub fn ensure(&mut self, id: u8, keep: &[u8]) -> (usize, bool) {
        self.clock = self.clock.wrapping_add(1);
        if let Some(s) = self.resident(id) {
            self.last_used[s] = self.clock;
            return (s, false);
        }
        // An empty slot, else the least recently used one not in `keep`, else the least recently used; never the
        // lent one (plain loops: the iterator version took 1.9 KB of the board's SRAM).
        let mut best: [Option<usize>; 3] = [None; 3];
        for slot in 0..POOL_SLOTS {
            if Some(slot) == self.lent {
                continue;
            }
            let older = |b: Option<usize>| b.is_none_or(|b| self.last_used[slot] < self.last_used[b]);
            match self.ids[slot] {
                None if best[0].is_none() => best[0] = Some(slot),
                Some(t) if !keep.contains(&t) && older(best[1]) => best[1] = Some(slot),
                _ => {}
            }
            if older(best[2]) {
                best[2] = Some(slot);
            }
        }
        let slot = best[0].or(best[1]).or(best[2]).unwrap_or(0);
        self.ids[slot] = Some(id);
        self.last_used[slot] = self.clock;
        (slot, true)
    }

    /// Lends a slot no table in `keep` needs (an empty one, else the least recently used other one, which is
    /// forgotten) as plain memory: voices never read it and `ensure` never assigns it until [`give_back`]
    /// (Self::give_back). `None` if every slot holds a table in `keep` or one is lent already. (The board plays
    /// audio from it while flash is written, PLAN M6.3.)
    pub fn lend(&mut self, keep: &[u8]) -> Option<(usize, &mut [i16; TABLE_LEN])> {
        if self.lent.is_some() {
            return None;
        }
        let slot = (0..POOL_SLOTS)
            .filter(|&s| self.ids[s].is_none_or(|t| !keep.contains(&t)))
            .min_by_key(|&s| (self.ids[s].is_some(), self.last_used[s]))?;
        self.ids[slot] = None;
        self.loading[slot] = None;
        self.lent = Some(slot);
        Some((slot, self.data.get_mut(slot)?))
    }

    /// Ends [`lend`](Self::lend): the slot is empty and can hold a table again.
    pub fn give_back(&mut self) {
        self.lent = None;
    }

    /// The slot lent out, if any.
    pub fn lent(&self) -> Option<usize> {
        self.lent
    }

    /// Generates table `id` into `slot` (host and tests; the firmware will copy from flash instead, PLAN M4.4).
    pub fn fill(&mut self, slot: usize, id: u8) {
        if let Some(l) = self.loading.get_mut(slot) {
            *l = None;
        }
        if let Some(d) = self.data.get_mut(slot) {
            generate(usize::from(id), d);
        }
    }

    /// Copies prepared table data into `slot` (e.g. from flash).
    pub fn load(&mut self, slot: usize, data: &[i16]) {
        if let (Some(d), Some(src)) = (self.data.get_mut(slot), data.get(..TABLE_LEN)) {
            d.copy_from_slice(src);
            self.loading[slot] = None;
        }
    }

    /// Marks `slot` as loading: voices don't see it until `continue_load` has copied all of it.
    pub fn start_load(&mut self, slot: usize) {
        if let Some(l) = self.loading.get_mut(slot) {
            *l = Some(0);
        }
    }

    /// A slot that is loading, with its table id and the samples copied so far.
    pub fn next_load(&self) -> Option<(usize, u8, usize)> {
        (0..POOL_SLOTS).find_map(|s| Some((s, self.ids[s]?, self.loading[s]?)))
    }

    /// Copies up to `max` more samples of `slot`'s table from `data` (the whole table, `TABLE_LEN` samples).
    /// Returns how many were copied; the slot is complete (visible to voices) once all of it is in.
    pub fn continue_load(&mut self, slot: usize, data: &[i16], max: usize) -> usize {
        let (Some(d), Some(Some(done))) = (self.data.get_mut(slot), self.loading.get(slot).copied()) else {
            return 0;
        };
        let end = (done + max).min(TABLE_LEN);
        let Some(src) = data.get(done..end) else {
            return 0;
        };
        d[done..end].copy_from_slice(src);
        self.loading[slot] = if end == TABLE_LEN { None } else { Some(end) };
        end - done
    }

    /// Table data of `slot` (silence for a bad slot).
    pub fn table(&self, slot: usize) -> &[i16; TABLE_LEN] {
        static SILENT: [i16; TABLE_LEN] = [0; TABLE_LEN];
        self.data.get(slot).unwrap_or(&SILENT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: ENG-6
    #[test]
    fn a_table_loaded_in_pieces_is_hidden_until_complete() {
        let mut pool = WavetablePool::new();
        let data: Vec<i16> = (0..TABLE_LEN).map(|i| (i % 1000) as i16).collect();
        let (slot, fill) = pool.ensure(5, &[]);
        assert!(fill);
        pool.start_load(slot);
        assert_eq!(pool.slot_of(5), None);
        assert_eq!(
            pool.ensure(5, &[]),
            (slot, false),
            "loading counts as resident: not started twice"
        );
        let mut copied = 0;
        while pool.next_load().is_some() {
            assert_eq!(pool.slot_of(5), None, "visible after {copied} samples");
            copied += pool.continue_load(slot, &data, 4000);
        }
        assert_eq!(copied, TABLE_LEN);
        assert_eq!(pool.slot_of(5), Some(slot));
        assert_eq!(&pool.table(slot)[..], &data[..]);
    }

    #[test]
    fn layout_constants_agree() {
        assert_eq!(level_offset(LEVELS - 1) + level_len(LEVELS - 1), FRAME_LEN);
        assert_eq!((0..LEVELS).map(level_len).sum::<usize>(), FRAME_LEN);
        assert_eq!(level_harmonics(0), 128);
        assert_eq!(level_harmonics(6), 2);
        const { assert!(TABLE_LEN * 2 <= 32 * 1024 + 512, "one table is about 32 KB") };
    }

    // REQ: ENG-6
    #[test]
    fn every_factory_table_is_normalised_and_not_silent() {
        let mut t = vec![0i16; TABLE_LEN];
        for id in 0..NUM_TABLES {
            generate(id, &mut t);
            for f in [0, FRAMES - 1] {
                let level0 = &t[f * FRAME_LEN..f * FRAME_LEN + LEN0];
                let peak = level0.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
                assert!(peak > 32_000, "table {id} frame {f}: peak {peak}");
            }
        }
        generate(99, &mut t);
        assert!(t.iter().all(|&v| v == 0));
    }

    // REQ: ENG-6
    #[test]
    fn higher_levels_hold_fewer_harmonics() {
        // Table 0 frame 0 is a saw: at level 3 (64 samples, 16 harmonics) a 64-point DFT shows nothing above 16.
        let mut t = vec![0i16; TABLE_LEN];
        generate(0, &mut t);
        let lvl = 3;
        let n = level_len(lvl);
        let x: Vec<f32> = t[level_offset(lvl)..level_offset(lvl) + n]
            .iter()
            .map(|&v| f32::from(v) / 32767.0)
            .collect();
        let bin = |k: usize| {
            let (mut re, mut im) = (0.0_f32, 0.0_f32);
            for (i, &v) in x.iter().enumerate() {
                let a = core::f32::consts::TAU * (k * i) as f32 / n as f32;
                re += v * a.cos();
                im -= v * a.sin();
            }
            (re * re + im * im).sqrt() / n as f32
        };
        assert!(bin(1) > 0.1 && bin(16) > 0.005);
        for k in 17..32 {
            assert!(bin(k) < 1e-3, "harmonic {k}: {}", bin(k));
        }
    }

    // REQ: ENG-6
    #[test]
    fn pool_is_lru_and_keeps_tables_in_use() {
        let mut p = WavetablePool::new();
        assert_eq!(p.ensure(5, &[]), (0, true));
        assert_eq!(p.ensure(6, &[]), (1, true));
        assert_eq!(p.ensure(7, &[]), (2, true));
        assert_eq!(p.ensure(8, &[]), (3, true));
        assert_eq!(p.ensure(5, &[]), (0, false), "already resident; now the most recent");
        // Full: the least recently used is 6 (slot 1), unless it's in use.
        assert_eq!(p.ensure(9, &[]), (1, true));
        assert_eq!(p.ensure(10, &[7]), (3, true), "7 is in use, so 8 goes");
        assert_eq!(p.slot_of(7), Some(2));
        assert_eq!(p.slot_of(8), None);
        // Everything in use: the least recently used goes anyway.
        let (slot, _) = p.ensure(11, &[5, 9, 7, 10]);
        assert_eq!(slot, 2);
    }
}

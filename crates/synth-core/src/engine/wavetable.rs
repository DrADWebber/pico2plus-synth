// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Wavetable engine: 2 wavetable oscillators with modulatable position, then the shared drive + filter stage
//! (SPEC §6.4, REQ ENG-6).

use super::VoiceCtx;
use super::filter::FilterSection;
use crate::dsp::fastmath::clamp;
use crate::dsp::pitch::note_to_hz;
use crate::dsp::wavetable::{
    FRAME_LEN, FRAMES, LEVELS, TABLE_LEN, WavetablePool, level_harmonics, level_len, level_offset,
};
use crate::modulation::matrix::{Dest, ModValues};
use crate::params::ids;
use crate::patch::Patch;
use crate::{BLOCK, SAMPLE_RATE};

#[derive(Clone, Copy, Debug)]
struct WtOsc {
    phase: f32,
    inc: f32,
    /// Pool slot of this oscillator's table (None: not resident, so silent).
    slot: Option<usize>,
    level: f32,
    /// Mip level for this block.
    mip: usize,
    /// Position 0..1: last block's and this block's, glided across the block.
    pos_from: f32,
    pos_to: f32,
}

impl WtOsc {
    const fn new() -> Self {
        WtOsc {
            phase: 0.0,
            inc: 0.0,
            slot: None,
            level: 0.0,
            mip: 0,
            pos_from: 0.0,
            pos_to: 0.0,
        }
    }

    fn set(&mut self, pool: &WavetablePool, table: f32, hz: f32, pos: f32, level: f32, fresh: bool) {
        self.slot = pool.slot_of(table as u8);
        let hz = clamp(hz, 0.0, 0.45 * SAMPLE_RATE);
        self.inc = hz / SAMPLE_RATE;
        // The lowest mip level whose top harmonic stays below 0.45·fs.
        self.mip = (0..LEVELS)
            .find(|&l| level_harmonics(l) as f32 * hz < 0.45 * SAMPLE_RATE)
            .unwrap_or(LEVELS - 1);
        self.level = level;
        let pos = clamp(pos, 0.0, 1.0);
        self.pos_from = if fresh { pos } else { self.pos_to };
        self.pos_to = pos;
    }

    /// Adds this oscillator into `out`.
    fn render(&mut self, pool: &WavetablePool, out: &mut [f32; BLOCK]) {
        let Some(slot) = self.slot else {
            return;
        };
        if self.level <= 0.0 {
            return;
        }
        let table = pool.table(slot);
        // One compiled loop per mip level: frames are fixed-size arrays, so `k & (N - 1)` needs no bounds check.
        match self.mip {
            0 => self.render_level::<{ level_len(0) }>(table, out),
            1 => self.render_level::<{ level_len(1) }>(table, out),
            2 => self.render_level::<{ level_len(2) }>(table, out),
            3 => self.render_level::<{ level_len(3) }>(table, out),
            4 => self.render_level::<{ level_len(4) }>(table, out),
            5 => self.render_level::<{ level_len(5) }>(table, out),
            _ => self.render_level::<{ level_len(6) }>(table, out),
        }
    }

    /// `render` at a mip level of `N` samples (`N == level_len(self.mip)`).
    #[inline]
    fn render_level<const N: usize>(&mut self, table: &[i16; TABLE_LEN], out: &mut [f32; BLOCK]) {
        let mask = N - 1;
        let off = level_offset(self.mip);
        let frames = |f0: usize| {
            let a = table.get(f0 * FRAME_LEN + off..).and_then(|s| s.first_chunk::<N>());
            let b = table
                .get((f0 + 1) * FRAME_LEN + off..)
                .and_then(|s| s.first_chunk::<N>());
            a.zip(b)
        };
        let scale = self.level / 32767.0;
        // Frame position glides from `pos_from` to `pos_to` across the block, reaching `pos_to` on the last sample.
        let span = (FRAMES - 1) as f32;
        let mut fpos = self.pos_from * span;
        let dfpos = (self.pos_to - self.pos_from) * span / BLOCK as f32;
        let mut cur = (fpos + dfpos).min((FRAMES - 2) as f32) as usize;
        let Some((mut fa, mut fb)) = frames(cur) else {
            return;
        };
        let mut phase = self.phase;
        for o in out.iter_mut() {
            fpos += dfpos;
            let f0 = (fpos as usize).min(FRAMES - 2);
            if f0 != cur {
                if let Some((a, b)) = frames(f0) {
                    (fa, fb) = (a, b);
                }
                cur = f0;
            }
            let frac_frame = fpos - f0 as f32;
            // `phase` is in 0..1, so truncation is the floor (no `libm::floorf`, which is a software routine here).
            let idx = phase * N as f32;
            let i1 = idx as usize;
            let t = idx - i1 as f32;
            // 4-point Hermite (Catmull-Rom): linear interpolation of a table with only 4 samples per period of its
            // top harmonic leaves images just 20–30 dB down (SPEC §12.2).
            // The curve is linear in its 4 points, so blend the two frames' points first and evaluate it once
            // (half the arithmetic of two curves blended afterwards; the M0.4 bench put this voice at ~550 cycles
            // per sample).
            let at = |k: usize| {
                let (a, b) = (f32::from(fa[k & mask]), f32::from(fb[k & mask]));
                a + (b - a) * frac_frame
            };
            let (xm, x0, x1, x2) = (at(i1 + mask), at(i1), at(i1 + 1), at(i1 + 2));
            let c1 = 0.5 * (x1 - xm);
            let c2 = xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
            let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
            *o += (((c3 * t + c2) * t + c1) * t + x0) * scale;
            phase += self.inc;
            if phase >= 1.0 {
                phase -= 1.0;
            }
        }
        self.phase = phase;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WtVoice {
    osc: [WtOsc; 2],
    filter: FilterSection,
    fresh: bool,
}

impl Default for WtVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl WtVoice {
    pub const fn new() -> Self {
        WtVoice {
            osc: [WtOsc::new(); 2],
            filter: FilterSection::new(),
            fresh: true,
        }
    }

    pub fn note_on(&mut self, _p: &Patch, _note: u8, _velocity: f32, legato: bool) {
        if !legato {
            for o in self.osc.iter_mut() {
                o.phase = 0.0;
            }
            self.filter.reset();
            self.fresh = true;
        }
    }

    pub fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx, pool: &WavetablePool) {
        let pitch = ctx.note + m.get(Dest::Pitch);
        let f1 = note_to_hz(pitch + m.get(Dest::Osc1Pitch), ctx.a4_hz);
        let n2 = pitch + p.get(ids::WT_OSC2_SEMI) + p.get(ids::WT_OSC2_FINE) / 100.0 + m.get(Dest::Osc2Pitch);
        let level1 = clamp(p.get(ids::WT_OSC1_LEVEL) + m.get(Dest::Osc1Level), 0.0, 1.0);
        let level2 = clamp(p.get(ids::WT_OSC2_LEVEL) + m.get(Dest::Osc2Level), 0.0, 1.0);
        let pos1 = p.get(ids::WT_OSC1_POS) + m.get(Dest::WtPos1);
        let pos2 = p.get(ids::WT_OSC2_POS) + m.get(Dest::WtPos2);
        let fresh = self.fresh;
        self.osc[0].set(pool, p.get(ids::WT_OSC1_TABLE), f1, pos1, level1, fresh);
        self.osc[1].set(
            pool,
            p.get(ids::WT_OSC2_TABLE),
            note_to_hz(n2, ctx.a4_hz),
            pos2,
            level2,
            fresh,
        );
        self.filter.control(p, m, pitch);
        self.fresh = false;
    }

    pub fn render(&mut self, out: &mut [f32; BLOCK], pool: &WavetablePool) {
        out.fill(0.0);
        for o in self.osc.iter_mut() {
            o.render(pool, out);
        }
        self.filter.process(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::pitch::cents_between;
    use crate::dsp::wavetable::NUM_TABLES;
    use crate::params::ParamId;
    use crate::testkit::{aliasing_db, max_step, mono, pitch_hz, render_patch, rms, top_peaks};

    fn patch(settings: &[(ParamId, f32)]) -> Patch {
        let mut p = Patch::new();
        p.set(ids::ENGINE, 2.0);
        for &(id, v) in settings {
            p.set(id, v);
        }
        p
    }

    fn play(p: &Patch, note: u8, seconds: f32) -> Vec<f32> {
        let m = mono(&render_patch(p, &[(0.0, 10.0, note, 100)], seconds));
        m[m.len() / 2..].to_vec()
    }

    // REQ: ENG-6, ENG-9
    #[test]
    fn wavetable_pitch_is_exact() {
        for (note, hz) in [(24u8, 32.703), (69, 440.0), (96, 2093.0)] {
            let got = pitch_hz(&play(&patch(&[]), note, 1.0)).unwrap();
            assert!(cents_between(hz, got).abs() < 2.0, "note {note}: {got}");
        }
        let osc2 = patch(&[
            (ids::WT_OSC1_LEVEL, 0.0),
            (ids::WT_OSC2_LEVEL, 1.0),
            (ids::WT_OSC2_SEMI, 12.0),
        ]);
        assert!(cents_between(880.0, pitch_hz(&play(&osc2, 69, 1.0)).unwrap()).abs() < 2.0);
    }

    // REQ: ENG-6
    #[test]
    fn position_morphs_the_spectrum() {
        // Table 0: saw at position 0, square (odd harmonics only) at position 1.
        let even = |x: &[f32]| {
            top_peaks(x, 8)
                .iter()
                .filter(|(f, _)| ((f / 220.0).round() as i32) % 2 == 0)
                .count()
        };
        assert!(even(&play(&patch(&[(ids::WT_OSC1_POS, 0.0)]), 57, 1.0)) >= 3);
        assert_eq!(even(&play(&patch(&[(ids::WT_OSC1_POS, 1.0)]), 57, 1.0)), 0);
    }

    // REQ: ENG-6
    #[test]
    fn high_notes_do_not_alias() {
        // Audible-band aliasing (SPEC §12.2), worst over positions 0, 0.5, 1. Measured: saw/square/
        // triangle tables −41 … −44 dB, dense formant/noise tables −31 … −36 dB. The limit is the table format (4
        // samples per period of each level's top harmonic); 8× tables would fix it at twice the SRAM (PLAN, later).
        let mut pool = WavetablePool::new();
        for t in 0..NUM_TABLES {
            let (slot, _) = pool.ensure(t as u8, &[]);
            pool.fill(slot, t as u8);
            for note in [79u8, 91, 103] {
                let f0 = 440.0 * crate::dsp::fastmath::exp2((f32::from(note) - 69.0) / 12.0);
                let worst = [0.0, 0.5, 1.0]
                    .iter()
                    .map(|&pos| {
                        let p = patch(&[
                            (ids::WT_OSC1_TABLE, t as f32),
                            (ids::WT_OSC1_POS, pos),
                            (ids::FILTER_CUTOFF, 20_000.0),
                        ]);
                        aliasing_db(&engine_only(&pool, &p, f32::from(note), 0.4), f0)
                    })
                    .fold(f32::MIN, f32::max);
                let limit = if [0, 2, 10, 11].contains(&t) { -40.0 } else { -30.0 };
                assert!(
                    worst < limit,
                    "table {t} note {note}: aliasing {worst:.1} dB (limit {limit})"
                );
            }
        }
    }

    /// The engine alone (no amp envelope or mixer), `seconds` of output.
    fn engine_only(pool: &WavetablePool, p: &Patch, note: f32, seconds: f32) -> Vec<f32> {
        let mut v = WtVoice::new();
        v.note_on(p, note as u8, 1.0, false);
        let ctx = VoiceCtx { note, a4_hz: 440.0 };
        let mut out = Vec::new();
        for _ in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            v.control(p, &ModValues::new(), &ctx, pool);
            let mut b = [0.0; BLOCK];
            v.render(&mut b, pool);
            out.extend_from_slice(&b);
        }
        out
    }

    // REQ: ENG-6
    #[test]
    fn mip_level_follows_the_pitch() {
        let pool = WavetablePool::new();
        let mut o = WtOsc::new();
        for (hz, level) in [(50.0, 0), (168.0, 0), (169.0, 1), (1000.0, 3), (10_000.0, 6)] {
            o.set(&pool, 0.0, hz, 0.0, 1.0, true);
            assert_eq!(o.mip, level, "{hz} Hz");
        }
    }

    // REQ: ENG-6, AUD-7
    #[test]
    fn position_jumps_glide_without_clicks() {
        let mut pool = WavetablePool::new();
        let (slot, _) = pool.ensure(0, &[]);
        pool.fill(slot, 0);
        let mut v = WtVoice::new();
        let p = patch(&[(ids::FILTER_CUTOFF, 20_000.0)]);
        let ctx = VoiceCtx {
            note: 45.0,
            a4_hz: 440.0,
        };
        let mut run = |p: &Patch, blocks: usize| {
            let mut out = Vec::new();
            for _ in 0..blocks {
                v.control(p, &ModValues::new(), &ctx, &pool);
                let mut b = [0.0; BLOCK];
                v.render(&mut b, &pool);
                out.extend_from_slice(&b);
            }
            out
        };
        let steady = run(&p, 200);
        let jumped = run(&patch(&[(ids::FILTER_CUTOFF, 20_000.0), (ids::WT_OSC1_POS, 1.0)]), 3);
        let mut joined = steady[steady.len() - 2..].to_vec();
        joined.extend_from_slice(&jumped);
        assert!(max_step(&joined) <= 1.2 * max_step(&steady[steady.len() / 2..]));
    }

    // REQ: ENG-6
    #[test]
    fn missing_table_is_silent_and_every_table_plays() {
        let pool = WavetablePool::new(); // nothing resident
        let mut v = WtVoice::new();
        let p = patch(&[]);
        v.control(
            &p,
            &ModValues::new(),
            &VoiceCtx {
                note: 60.0,
                a4_hz: 440.0,
            },
            &pool,
        );
        let mut b = [1.0; BLOCK];
        v.render(&mut b, &pool);
        assert!(b.iter().all(|&x| x == 0.0));
        let mut pool = WavetablePool::new();
        for t in 0..NUM_TABLES {
            let (slot, _) = pool.ensure(t as u8, &[]);
            pool.fill(slot, t as u8);
            let p = patch(&[(ids::WT_OSC1_TABLE, t as f32), (ids::WT_OSC1_POS, 0.5)]);
            let x = engine_only(&pool, &p, 48.0, 0.4);
            assert!(
                rms(&x) > 0.15 && x.iter().all(|v| v.is_finite()),
                "table {t}: RMS {}",
                rms(&x)
            );
        }
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! 4-operator FM (phase modulation) engine (SPEC §6.3, REQ ENG-4).

use super::VoiceCtx;
use crate::dsp::fastmath::{clamp, sin_lookup};
use crate::dsp::pitch::note_to_hz;
use crate::modulation::env::Env;
use crate::modulation::matrix::{Dest, ModValues};
use crate::params::{ParamId, ids};
use crate::patch::Patch;
use crate::{BLOCK, SAMPLE_RATE};

/// Peak modulation index, 4π radians = 2 cycles of phase per unit of modulator output (SPEC §6.3).
const MAX_INDEX_CYCLES: f32 = 2.0;
const OPS: usize = 4;

/// One algorithm: for each operator (index 0 = op 1), a bit mask of the operators that modulate it, and a bit mask
/// of the carriers (bit k = op k + 1). Operators are rendered from 4 down to 1, so modulators come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Algorithm {
    pub modulators: [u8; OPS],
    pub carriers: u8,
}

const fn alg(modulators: [u8; OPS], carriers: u8) -> Algorithm {
    Algorithm { modulators, carriers }
}

// Bits: op1 = 0b0001, op2 = 0b0010, op3 = 0b0100, op4 = 0b1000.
pub const ALGORITHMS: [Algorithm; 8] = [
    alg([0b0010, 0b0100, 0b1000, 0], 0b0001), // 1: 4 → 3 → 2 → 1
    alg([0b0010, 0b1100, 0, 0], 0b0001),      // 2: (3 + 4) → 2 → 1
    alg([0b0110, 0, 0b1000, 0], 0b0001),      // 3: (4 → 3) + 2 → 1
    alg([0b0010, 0, 0b1000, 0], 0b0101),      // 4: 4 → 3, 2 → 1
    alg([0b1000, 0b1000, 0b1000, 0], 0b0111), // 5: 4 → 1, 2, 3
    alg([0, 0b0100, 0b1000, 0], 0b0011),      // 6: 4 → 3 → 2, and 1
    alg([0b1000, 0, 0, 0], 0b0111),           // 7: 4 → 1, and 2, 3
    alg([0, 0, 0, 0], 0b1111),                // 8: no modulation
];

fn op_id(op: usize, field: u16) -> ParamId {
    ParamId(ids::fm_op(op) + field)
}

fn level_dest(op: usize) -> Dest {
    [Dest::FmOp1Level, Dest::FmOp2Level, Dest::FmOp3Level, Dest::FmOp4Level][op]
}

#[derive(Clone, Copy, Debug)]
struct Operator {
    phase: f32,
    inc: f32,
    env: Env,
    /// Output level at the end of the last block and this block (level × envelope), interpolated per sample.
    level_from: f32,
    level_to: f32,
    out: f32,
}

impl Operator {
    const fn new() -> Self {
        Operator {
            phase: 0.0,
            inc: 0.0,
            env: Env::new(),
            level_from: 0.0,
            level_to: 0.0,
            out: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FmVoice {
    ops: [Operator; OPS],
    algorithm: Algorithm,
    /// Index of `algorithm` in `ALGORITHMS` (chooses the compiled render loop).
    alg_index: usize,
    feedback: f32,
    /// Op 4's last two outputs, for feedback.
    fb_history: [f32; 2],
    carrier_gain: f32,
    fresh: bool,
}

impl Default for FmVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl FmVoice {
    pub const fn new() -> Self {
        FmVoice {
            ops: [Operator::new(); OPS],
            algorithm: ALGORITHMS[0],
            alg_index: 0,
            feedback: 0.0,
            fb_history: [0.0; 2],
            carrier_gain: 1.0,
            fresh: true,
        }
    }

    fn set_envelopes(&mut self, p: &Patch) {
        for (n, op) in self.ops.iter_mut().enumerate() {
            op.env.set_attack(p.get(op_id(n, ids::FM_OP_ATTACK)));
            op.env.set_decay(p.get(op_id(n, ids::FM_OP_DECAY)));
            op.env.set_sustain(p.get(op_id(n, ids::FM_OP_SUSTAIN)));
            op.env.set_release(p.get(op_id(n, ids::FM_OP_RELEASE)));
        }
    }

    pub fn note_on(&mut self, p: &Patch, _note: u8, velocity: f32, legato: bool) {
        self.set_envelopes(p);
        if legato {
            return;
        }
        for (n, op) in self.ops.iter_mut().enumerate() {
            let sens = p.get(op_id(n, ids::FM_OP_VELOCITY));
            op.env.gate_on(1.0 - sens + sens * velocity);
            op.phase = 0.0;
        }
        self.fb_history = [0.0; 2];
        self.fresh = true;
    }

    pub fn note_off(&mut self) {
        for op in self.ops.iter_mut() {
            op.env.gate_off();
        }
    }

    pub fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx) {
        self.alg_index = (p.get(ids::FM_ALGORITHM) as usize).min(ALGORITHMS.len() - 1);
        self.algorithm = ALGORITHMS[self.alg_index];
        self.feedback = clamp(p.get(ids::FM_FEEDBACK), 0.0, 1.0);
        let carriers = self.algorithm.carriers.count_ones().max(1);
        self.carrier_gain = 1.0 / carriers as f32;
        let base = note_to_hz(ctx.note + m.get(Dest::Pitch), ctx.a4_hz);
        let fresh = self.fresh;
        for (n, op) in self.ops.iter_mut().enumerate() {
            let fine = crate::dsp::fastmath::exp2(p.get(op_id(n, ids::FM_OP_FINE)) / 1200.0);
            let hz = if p.get(op_id(n, ids::FM_OP_FIXED)) >= 0.5 {
                p.get(op_id(n, ids::FM_OP_FREQ)) * fine
            } else {
                base * p.get(op_id(n, ids::FM_OP_RATIO)) * fine
            };
            op.inc = clamp(hz, 0.0, 0.45 * SAMPLE_RATE) / SAMPLE_RATE;
            let is_carrier = self.algorithm.carriers & (1 << n) != 0;
            let index = if is_carrier { 0.0 } else { m.get(Dest::FmIndex) };
            let level = clamp(
                p.get(op_id(n, ids::FM_OP_LEVEL)) + m.get(level_dest(n)) + index,
                0.0,
                1.0,
            );
            let target = level * op.env.advance_block();
            op.level_from = if fresh { target } else { op.level_to };
            op.level_to = target;
        }
        self.fresh = false;
    }

    pub fn render(&mut self, out: &mut [f32; BLOCK]) {
        // One compiled loop per algorithm: the routing is fixed at compile time instead of testing bits per
        // operator per sample.
        match self.alg_index {
            0 => self.render_alg::<0>(out),
            1 => self.render_alg::<1>(out),
            2 => self.render_alg::<2>(out),
            3 => self.render_alg::<3>(out),
            4 => self.render_alg::<4>(out),
            5 => self.render_alg::<5>(out),
            6 => self.render_alg::<6>(out),
            _ => self.render_alg::<7>(out),
        }
    }

    fn render_alg<const A: usize>(&mut self, out: &mut [f32; BLOCK]) {
        let alg = ALGORITHMS[A];
        // Operator state in locals for the block (written back at the end).
        let mut phase = self.ops.map(|o| o.phase);
        let inc = self.ops.map(|o| o.inc);
        let from = self.ops.map(|o| o.level_from);
        let to = self.ops.map(|o| o.level_to);
        let mut outs = self.ops.map(|o| o.out);
        let mut hist = self.fb_history;
        let fb = self.feedback * 0.5;
        for (i, o) in out.iter_mut().enumerate() {
            let t = (i + 1) as f32 / BLOCK as f32;
            let mut sum = 0.0;
            for n in (0..OPS).rev() {
                let mut modulation = 0.0;
                for (k, &other) in outs.iter().enumerate() {
                    if alg.modulators[n] & (1 << k) != 0 {
                        modulation += other;
                    }
                }
                if n == 3 {
                    modulation += fb * (hist[0] + hist[1]);
                }
                let level = from[n] + (to[n] - from[n]) * t;
                outs[n] = level * sin_lookup(phase[n] + modulation * MAX_INDEX_CYCLES);
                phase[n] += inc[n];
                if phase[n] >= 1.0 {
                    phase[n] -= 1.0;
                }
                if alg.carriers & (1 << n) != 0 {
                    sum += outs[n];
                }
            }
            hist = [outs[3], hist[0]];
            *o = sum * self.carrier_gain;
        }
        for (n, op) in self.ops.iter_mut().enumerate() {
            op.phase = phase[n];
            op.out = outs[n];
        }
        self.fb_history = hist;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::pitch::cents_between;
    use crate::testkit::{energy_db_above, pitch_hz, rms, top_peaks};

    /// FM voice alone (no amp envelope): note 57 (220 Hz), velocity 1, `seconds` of output.
    fn run(p: &Patch, note: f32, seconds: f32) -> Vec<f32> {
        let mut v = FmVoice::new();
        v.note_on(p, note as u8, 1.0, false);
        let ctx = VoiceCtx { note, a4_hz: 440.0 };
        let mut out = Vec::new();
        for _ in 0..(seconds * SAMPLE_RATE) as usize / BLOCK {
            v.control(p, &ModValues::new(), &ctx);
            let mut b = [0.0; BLOCK];
            v.render(&mut b);
            out.extend_from_slice(&b);
        }
        out
    }

    /// Algorithm `alg` (0-based) with the given operator levels; everything else default.
    fn patch(alg: usize, levels: [f32; OPS], extra: &[(ParamId, f32)]) -> Patch {
        let mut p = Patch::new();
        p.set(ids::ENGINE, 1.0);
        p.set(ids::FM_ALGORITHM, alg as f32);
        for (n, &l) in levels.iter().enumerate() {
            p.set(op_id(n, ids::FM_OP_LEVEL), l);
        }
        for &(id, v) in extra {
            p.set(id, v);
        }
        p
    }

    // REQ: ENG-4, ENG-9
    #[test]
    fn carrier_pitch_ratio_and_fixed_frequency() {
        let x = run(&patch(7, [1.0, 0.0, 0.0, 0.0], &[]), 57.0, 0.5);
        assert!(cents_between(220.0, pitch_hz(&x[2400..]).unwrap()).abs() < 1.0);
        let x = run(
            &patch(7, [1.0, 0.0, 0.0, 0.0], &[(op_id(0, ids::FM_OP_RATIO), 2.0)]),
            57.0,
            0.5,
        );
        assert!(cents_between(440.0, pitch_hz(&x[2400..]).unwrap()).abs() < 1.0);
        let fixed = [(op_id(0, ids::FM_OP_FIXED), 1.0), (op_id(0, ids::FM_OP_FREQ), 1000.0)];
        for note in [40.0, 80.0] {
            let x = run(&patch(7, [1.0, 0.0, 0.0, 0.0], &fixed), note, 0.5);
            assert!(cents_between(1000.0, pitch_hz(&x[2400..]).unwrap()).abs() < 1.0);
        }
    }

    // REQ: ENG-4
    #[test]
    fn one_to_one_stack_makes_harmonics() {
        let pure = run(&patch(0, [1.0, 0.0, 0.0, 0.0], &[]), 57.0, 0.5);
        let fm = run(&patch(0, [1.0, 0.5, 0.0, 0.0], &[]), 57.0, 0.5);
        assert!(energy_db_above(&pure, 300.0) < -60.0);
        // A 1:1 stack puts sidebands on every harmonic of the carrier (how strong each is depends on the index).
        let peaks = top_peaks(&fm, 6);
        let mut harmonics: Vec<i32> = Vec::new();
        for (f, _) in &peaks {
            let k = (f / 220.0).round() as i32;
            assert!(
                k >= 1 && (f - 220.0 * k as f32).abs() < 5.0,
                "not a harmonic: {peaks:?}"
            );
            harmonics.push(k);
        }
        harmonics.sort();
        harmonics.dedup();
        assert!(harmonics.len() >= 5, "{peaks:?}");
    }

    // REQ: ENG-4
    #[test]
    fn one_to_two_ratio_gives_odd_harmonics() {
        let fm = run(
            &patch(0, [1.0, 0.4, 0.0, 0.0], &[(op_id(1, ids::FM_OP_RATIO), 2.0)]),
            57.0,
            0.5,
        );
        let peaks = top_peaks(&fm, 3);
        for (f, _) in &peaks {
            let k = (f / 220.0).round() as i32;
            assert!(k % 2 == 1 && (f - 220.0 * k as f32).abs() < 5.0, "{peaks:?}");
        }
    }

    /// Bits of operators that reach op `c` directly.
    fn direct(alg: &Algorithm, c: usize) -> u8 {
        alg.modulators[c]
    }

    // REQ: ENG-4
    #[test]
    fn every_algorithm_routes_as_its_table_says() {
        // Distinct ratios so each operator's contribution is distinguishable.
        let ratios = [
            (op_id(0, ids::FM_OP_RATIO), 1.0),
            (op_id(1, ids::FM_OP_RATIO), 2.0),
            (op_id(2, ids::FM_OP_RATIO), 3.0),
            (op_id(3, ids::FM_OP_RATIO), 5.0),
        ];
        for (a, alg) in ALGORITHMS.iter().enumerate() {
            for c in 0..OPS {
                let mut only = [0.0; OPS];
                only[c] = 1.0;
                let alone = run(&patch(a, only, &ratios), 57.0, 0.1);
                let is_carrier = alg.carriers & (1 << c) != 0;
                assert_eq!(rms(&alone) > 0.1, is_carrier, "alg {} op {} alone", a + 1, c + 1);
                if !is_carrier {
                    continue;
                }
                for m in 0..OPS {
                    if m == c {
                        continue;
                    }
                    let mut both = only;
                    both[m] = 1.0;
                    let with = run(&patch(a, both, &ratios), 57.0, 0.1);
                    let diff: Vec<f32> = with.iter().zip(&alone).map(|(x, y)| x - y).collect();
                    let changes = rms(&diff) > 0.01;
                    let expected = direct(alg, c) & (1 << m) != 0 || alg.carriers & (1 << m) != 0;
                    assert_eq!(changes, expected, "alg {}: op {} with op {}", a + 1, m + 1, c + 1);
                }
                // One level deeper: for each modulator n of carrier c, which ops change n's effect on c.
                for n in (0..OPS).filter(|&n| direct(alg, c) & (1 << n) != 0) {
                    let mut pair = only;
                    pair[n] = 1.0;
                    let base = run(&patch(a, pair, &ratios), 57.0, 0.1);
                    for m in (0..OPS).filter(|&m| m != c && m != n) {
                        let mut three = pair;
                        three[m] = 1.0;
                        let with = run(&patch(a, three, &ratios), 57.0, 0.1);
                        let diff: Vec<f32> = with.iter().zip(&base).map(|(x, y)| x - y).collect();
                        let changes = rms(&diff) > 0.01;
                        let reaches = |target: usize| direct(alg, target) & (1 << m) != 0;
                        let expected = reaches(n) || reaches(c) || alg.carriers & (1 << m) != 0;
                        assert_eq!(
                            changes,
                            expected,
                            "alg {}: op {} via op {} into op {}",
                            a + 1,
                            m + 1,
                            n + 1,
                            c + 1
                        );
                    }
                }
            }
        }
    }

    // REQ: ENG-4
    #[test]
    fn feedback_adds_harmonics() {
        let clean = run(&patch(7, [0.0, 0.0, 0.0, 1.0], &[]), 57.0, 0.5);
        let fb = run(&patch(7, [0.0, 0.0, 0.0, 1.0], &[(ids::FM_FEEDBACK, 0.7)]), 57.0, 0.5);
        assert!(energy_db_above(&fb, 300.0) > energy_db_above(&clean, 300.0) + 30.0);
        assert!(fb.iter().all(|v| v.is_finite()));
    }

    // REQ: ENG-4, MOD-1
    #[test]
    fn operator_envelope_and_velocity() {
        let decaying = [(op_id(0, ids::FM_OP_DECAY), 0.2), (op_id(0, ids::FM_OP_SUSTAIN), 0.0)];
        let x = run(&patch(7, [1.0, 0.0, 0.0, 0.0], &decaying), 57.0, 1.0);
        assert!(rms(&x[..4800]) > 10.0 * rms(&x[x.len() - 4800..]));
        // Velocity sensitivity 1 at velocity 0.5 halves the level.
        let sens = [(op_id(0, ids::FM_OP_VELOCITY), 1.0)];
        let p = patch(7, [1.0, 0.0, 0.0, 0.0], &sens);
        let mut v = FmVoice::new();
        v.note_on(&p, 57, 0.5, false);
        let ctx = VoiceCtx {
            note: 57.0,
            a4_hz: 440.0,
        };
        let mut out = Vec::new();
        for _ in 0..300 {
            v.control(&p, &ModValues::new(), &ctx);
            let mut b = [0.0; BLOCK];
            v.render(&mut b);
            out.extend_from_slice(&b);
        }
        let full = run(&p, 57.0, 0.2);
        assert!((rms(&out[4800..]) / rms(&full[4800..]) - 0.5).abs() < 0.02);
    }

    // REQ: ENG-4, AUD-6
    #[test]
    fn extreme_settings_stay_finite_and_bounded() {
        for a in 0..8 {
            let mut p = patch(a, [1.0; OPS], &[(ids::FM_FEEDBACK, 1.0)]);
            for n in 0..OPS {
                p.set(op_id(n, ids::FM_OP_RATIO), 16.0);
            }
            let x = run(&p, 120.0, 0.2);
            assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.0 + 1e-4));
        }
    }

    // REQ: ENG-4
    #[test]
    fn algorithms_match_the_spec_table() {
        // SPEC §6.3, written as (modulator → target) edges and carriers, independently of ALGORITHMS.
        type Routing = (&'static [(usize, usize)], &'static [usize]);
        let spec: [Routing; 8] = [
            (&[(4, 3), (3, 2), (2, 1)], &[1]),
            (&[(3, 2), (4, 2), (2, 1)], &[1]),
            (&[(4, 3), (3, 1), (2, 1)], &[1]),
            (&[(4, 3), (2, 1)], &[1, 3]),
            (&[(4, 1), (4, 2), (4, 3)], &[1, 2, 3]),
            (&[(4, 3), (3, 2)], &[1, 2]),
            (&[(4, 1)], &[1, 2, 3]),
            (&[], &[1, 2, 3, 4]),
        ];
        for (a, (edges, carriers)) in spec.iter().enumerate() {
            let mut want = Algorithm {
                modulators: [0; OPS],
                carriers: 0,
            };
            for &(from, to) in edges.iter() {
                want.modulators[to - 1] |= 1 << (from - 1);
            }
            for &c in carriers.iter() {
                want.carriers |= 1 << (c - 1);
            }
            assert_eq!(ALGORITHMS[a], want, "algorithm {}", a + 1);
        }
    }
}

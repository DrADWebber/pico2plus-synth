// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Effects (SPEC §7): send effects (chorus, delay, reverb) and the master stage (EQ, limiter).

pub mod chorus;
pub mod delay;
pub mod eq;
pub mod limiter;
pub mod reverb;

use crate::BLOCK;
use crate::modulation::lfo::sync_rate_hz;
use crate::multi::Multi;
use crate::params::ids;

/// On/off crossfade length: 5 ms (REQ FX-3).
const FADE_SAMPLES: f32 = 240.0;

/// An effect whose output stays below this (−100 dBFS) while its input is silent is dying away.
const QUIET: f32 = 1e-5;
/// Silent samples (in and out) before chorus, delay and reverb go to sleep: longer than each one's longest path
/// (chorus line 1024; delay line 24,000; reverb pre-delay 4,808 + all-passes 521 + longest line 2,557), so every
/// sample still inside has been read out, and found quiet, at least once.
const SLEEP_AFTER: [u32; 3] = [2_048, 26_000, 9_600];

/// Sleep state of one effect. Asleep means its lines are all zero, so with silent input its output would be exactly
/// zero and it can be skipped (PLAN M0.4: effects that are on but get no send cost nothing).
#[derive(Clone, Copy, Debug)]
struct Idle {
    asleep: bool,
    /// Samples so far with silent input and quiet output.
    quiet: u32,
}

impl Idle {
    /// A fresh (all-zero) effect is asleep.
    const fn new() -> Self {
        Idle { asleep: true, quiet: 0 }
    }
}

/// The three send buses (stereo), filled by the synth from each part's send levels.
pub struct SendBuses {
    pub chorus: [[f32; BLOCK]; 2],
    pub delay: [[f32; BLOCK]; 2],
    pub reverb: [[f32; BLOCK]; 2],
}

impl Default for SendBuses {
    fn default() -> Self {
        Self::new()
    }
}

impl SendBuses {
    pub const fn new() -> Self {
        SendBuses {
            chorus: [[0.0; BLOCK]; 2],
            delay: [[0.0; BLOCK]; 2],
            reverb: [[0.0; BLOCK]; 2],
        }
    }
}

pub struct FxChain {
    chorus: chorus::Chorus,
    delay: delay::Delay,
    reverb: reverb::Reverb,
    pub eq: eq::Eq3,
    /// Output gain of chorus, delay, reverb (0 = off … 1 = on), moving 1/240 per sample towards `on`.
    gain: [f32; 3],
    on: [bool; 3],
    idle: [Idle; 3],
    first: bool,
}

impl Default for FxChain {
    fn default() -> Self {
        Self::new()
    }
}

impl FxChain {
    pub const fn new() -> Self {
        FxChain {
            chorus: chorus::Chorus::new(),
            delay: delay::Delay::new(),
            reverb: reverb::Reverb::new(),
            eq: eq::Eq3::new(),
            gain: [0.0; 3],
            on: [false; 3],
            idle: [Idle::new(); 3],
            first: true,
        }
    }

    /// Reads the FX and master EQ settings (once per block) and handles switching effects on and off.
    pub fn configure(&mut self, m: &Multi) {
        self.apply_settings(m);
        let on = [
            m.get(ids::CHORUS_ON) >= 0.5,
            m.get(ids::DELAY_ON) >= 0.5,
            m.get(ids::REVERB_ON) >= 0.5,
        ];
        // Coming back on after being fully off: start from silence, not from stale echoes.
        let mut reset = false;
        for (k, &now) in on.iter().enumerate() {
            if now && !self.on[k] && self.gain[k] == 0.0 {
                // In place: `self.reverb = Reverb::new()` built the 61 KB value on the stack first, which overflowed
                // core 1's stack on the board (PLAN M1.6). Settings are re-applied below.
                match k {
                    0 => self.chorus.reset(),
                    1 => self.delay.clear(),
                    _ => self.reverb.clear(),
                }
                self.idle[k] = Idle::new();
                reset = true;
            }
        }
        if reset {
            self.apply_settings(m);
            self.delay.settle();
        }
        if self.first {
            self.gain = on.map(|o| if o { 1.0 } else { 0.0 });
            self.delay.settle();
            self.first = false;
        }
        self.on = on;
    }

    fn apply_settings(&mut self, m: &Multi) {
        let mode = if m.get(ids::CHORUS_MODE) >= 0.5 {
            chorus::Mode::Flanger
        } else {
            chorus::Mode::Chorus
        };
        self.chorus.set(
            mode,
            m.get(ids::CHORUS_RATE),
            m.get(ids::CHORUS_DEPTH),
            m.get(ids::CHORUS_DELAY),
            m.get(ids::CHORUS_FEEDBACK),
        );
        // A synced delay takes its time from master.tempo (the MIDI clock comes in Phase 7).
        let time_ms = match sync_rate_hz(m.get(ids::MASTER_TEMPO), m.get(ids::DELAY_SYNC) as u8) {
            Some(hz) => 1000.0 / hz,
            None => m.get(ids::DELAY_TIME),
        };
        let pingpong = m.get(ids::DELAY_PINGPONG) >= 0.5;
        self.delay
            .set(time_ms, m.get(ids::DELAY_FEEDBACK), m.get(ids::DELAY_DAMPING), pingpong);
        self.reverb.set(
            m.get(ids::REVERB_SIZE),
            m.get(ids::REVERB_DECAY),
            m.get(ids::REVERB_DAMPING),
            m.get(ids::REVERB_PREDELAY),
        );
        self.eq.set(
            m.get(ids::MASTER_EQ_LOW),
            m.get(ids::MASTER_EQ_MID),
            m.get(ids::MASTER_EQ_HIGH),
        );
    }

    /// Adds the three effects' wet outputs to `left`/`right`.
    pub fn process(&mut self, sends: &SendBuses, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]) {
        self.process_timed(sends, left, right, &mut || 0);
    }

    /// [`process`](Self::process), also returning the cycles chorus, delay and reverb took, read from `clock`
    /// (the firmware passes the CPU cycle counter; PLAN M0.4). An effect that is fully off costs nothing.
    pub fn process_timed<C: FnMut() -> u32>(
        &mut self,
        sends: &SendBuses,
        left: &mut [f32; BLOCK],
        right: &mut [f32; BLOCK],
        clock: &mut C,
    ) -> [u32; 3] {
        let mut cycles = [0; 3];
        let t = clock();
        if run(0, self, &sends.chorus, left, right, |fx, input, out| {
            fx.chorus.process_block(input, out)
        }) {
            self.chorus.clear();
        }
        let t1 = clock();
        cycles[0] = t1.wrapping_sub(t);
        if run(1, self, &sends.delay, left, right, |fx, input, out| {
            for i in 0..BLOCK {
                (out[0][i], out[1][i]) = fx.delay.process(input[0][i], input[1][i]);
            }
        }) {
            self.delay.clear();
        }
        let t2 = clock();
        cycles[1] = t2.wrapping_sub(t1);
        if run(2, self, &sends.reverb, left, right, |fx, input, out| {
            fx.reverb.process_block(input, out)
        }) {
            self.reverb.clear();
        }
        cycles[2] = clock().wrapping_sub(t2);
        cycles
    }

    /// Which of chorus, delay, reverb are asleep (for tests).
    #[cfg(test)]
    fn sleeping(&self) -> [bool; 3] {
        self.idle.map(|i| i.asleep)
    }
}

/// Runs effect `k` over the block (the whole block, even the part after a fade-out reaches 0) with its on/off gain moving 1/240 per sample towards on or off, adding its output
/// to `left`/`right`. Skips the effect when it is off and faded out, or asleep with silent input. Returns true when
/// the effect has just gone to sleep: the caller then clears its lines (what is left in them is below −100 dB).
#[inline]
fn run(
    k: usize,
    fx: &mut FxChain,
    bus: &[[f32; BLOCK]; 2],
    left: &mut [f32; BLOCK],
    right: &mut [f32; BLOCK],
    mut effect: impl FnMut(&mut FxChain, &[[f32; BLOCK]; 2], &mut [[f32; BLOCK]; 2]),
) -> bool {
    let on = fx.on[k];
    let target = if on { 1.0 } else { 0.0 };
    let mut g = fx.gain[k];
    if g == 0.0 && !on {
        return false;
    }
    let step = 1.0 / FADE_SAMPLES;
    let silent_in = bus[0].iter().chain(bus[1].iter()).all(|&x| x == 0.0);
    if silent_in && fx.idle[k].asleep {
        // All zero inside and nothing coming in: the output would be exactly zero. Only the gain moves on.
        fx.gain[k] = if g < target {
            (g + step * BLOCK as f32).min(1.0)
        } else {
            (g - step * BLOCK as f32).max(0.0)
        };
        return false;
    }
    fx.idle[k].asleep = false;
    let mut out = [[0.0; BLOCK]; 2];
    effect(fx, bus, &mut out);
    let mut peak = 0.0_f32;
    for i in 0..BLOCK {
        if g < target {
            g = (g + step).min(1.0);
        } else if g > target {
            g = (g - step).max(0.0);
        }
        let (a, b) = (out[0][i], out[1][i]);
        peak = peak.max(a.abs()).max(b.abs());
        left[i] += a * g;
        right[i] += b * g;
    }
    fx.gain[k] = g;
    let idle = &mut fx.idle[k];
    if silent_in && peak < QUIET {
        idle.quiet = idle.quiet.saturating_add(BLOCK as u32);
    } else {
        idle.quiet = 0;
    }
    if idle.quiet >= SLEEP_AFTER[k] {
        *idle = Idle::new();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{max_step, peak, sine};

    /// Runs the chain for `blocks` blocks with `input` (repeating) on every send; returns the wet left output.
    fn run(fx: &mut FxChain, m: &Multi, input: &[f32], blocks: usize, start: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for b in 0..blocks {
            let mut sends = SendBuses::new();
            for i in 0..BLOCK {
                let x = input[(start + b * BLOCK + i) % input.len()];
                for bus in [&mut sends.chorus, &mut sends.delay, &mut sends.reverb] {
                    bus[0][i] = x;
                    bus[1][i] = x;
                }
            }
            let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
            fx.configure(m);
            fx.process(&sends, &mut l, &mut r);
            out.extend_from_slice(&l);
        }
        out
    }

    fn all_off() -> Multi {
        let mut m = Multi::new();
        for id in [ids::CHORUS_ON, ids::DELAY_ON, ids::REVERB_ON] {
            m.set(id, 0.0);
        }
        m
    }

    // REQ: FX-3
    #[test]
    fn bypassed_effects_add_nothing() {
        let mut fx = FxChain::new();
        let out = run(&mut fx, &all_off(), &sine(440.0, 0.5, 0.1), 100, 0);
        assert!(out.iter().all(|&v| v == 0.0));
    }

    // REQ: FX-3, AUD-7
    #[test]
    fn switching_an_effect_crossfades() {
        let mut m = all_off();
        m.set(ids::CHORUS_ON, 1.0);
        m.set(ids::CHORUS_DEPTH, 0.0);
        let input = sine(200.0, 0.5, 1.0);
        let mut fx = FxChain::new();
        let mut out = run(&mut fx, &m, &input, 300, 0);
        let steady = max_step(&out[4800..]);
        // Steady state: the wet output is exactly the input delayed by 8 ms (gain stays at 1, no wobble).
        assert!(
            (4800..out.len()).all(|k| (out[k] - input[k - 384]).abs() < 1e-6),
            "gain wobbles while on"
        );
        let top = peak(&out[4800..]);
        // Switch off near a peak: cutting to 0 there would click (near a zero crossing it wouldn't show).
        let mut blocks = 300;
        while out.last().map_or(0.0, |v| v.abs()) < 0.8 * top {
            out.extend(run(&mut fx, &m, &input, 1, blocks * BLOCK));
            blocks += 1;
        }
        m.set(ids::CHORUS_ON, 0.0);
        let switch = out.len() - 1;
        out.extend(run(&mut fx, &m, &input, 30, blocks * BLOCK));
        assert!(
            max_step(&out[switch..]) <= 1.05 * steady,
            "{} vs {steady}",
            max_step(&out[switch..])
        );
        assert!(out[out.len() - 100..].iter().all(|&v| v == 0.0), "off after 5 ms");
    }

    // REQ: FX-3
    #[test]
    fn re_enabled_delay_starts_empty() {
        let mut m = all_off();
        m.set(ids::DELAY_ON, 1.0);
        m.set(ids::DELAY_FEEDBACK, 0.9);
        let loud = sine(300.0, 0.8, 0.5);
        let mut fx = FxChain::new();
        run(&mut fx, &m, &loud, 400, 0);
        m.set(ids::DELAY_ON, 0.0);
        run(&mut fx, &m, &[0.0], 20, 0);
        m.set(ids::DELAY_ON, 1.0);
        let out = run(&mut fx, &m, &[0.0], 1000, 0);
        assert!(peak(&out) == 0.0, "stale echoes: {}", peak(&out));
    }

    #[test]
    fn effects_with_no_input_sleep() {
        let mut fx = FxChain::new();
        let out = run(&mut fx, &Multi::new(), &[0.0], 10, 0);
        assert_eq!(
            fx.sleeping(),
            [true; 3],
            "all three are on by default, with nothing sent to them"
        );
        assert!(peak(&out) == 0.0);
    }

    // REQ: FX-1
    #[test]
    fn delay_tail_is_not_cut_off_by_sleep() {
        let mut m = all_off();
        m.set(ids::DELAY_ON, 1.0);
        // The longest delay (375 ms; it was 500 ms with every time below scaled by 4/3).
        m.set(ids::DELAY_TIME, 375.0);
        m.set(ids::DELAY_FEEDBACK, 0.5);
        m.set(ids::DELAY_DAMPING, 0.0);
        let mut impulse = vec![0.0; 48_000 * 20];
        impulse[0] = 1.0;
        let mut fx = FxChain::new();
        // 1.687 s: between the 4th (1.5 s) and 5th (1.875 s) echo (silence in and out for 0.19 s), still awake.
        let mut out = run(&mut fx, &m, &impulse, 2_530, 0);
        assert!(!fx.sleeping()[1], "asleep between echoes");
        out.extend(run(&mut fx, &m, &impulse, 900, 2_530 * BLOCK)); // to 2.287 s
        // The 6th echo (2.25 s) is still there: 0.5^5 ≈ 0.03 (×0.5, mono sum split over two sides).
        let echo6 = peak(&out[108_000 - 100..108_000 + 100]);
        assert!(echo6 > 0.005, "6th echo {echo6}");
        // About 17 echoes to fall below −100 dB, then 26,000 quiet samples: asleep by 12 s.
        run(&mut fx, &m, &impulse, 14_570, 3_430 * BLOCK);
        assert!(fx.sleeping()[1], "never went to sleep");
    }

    // REQ: FX-1
    #[test]
    fn reverb_wakes_from_sleep_like_new() {
        let mut m = all_off();
        m.set(ids::REVERB_ON, 1.0);
        m.set(ids::REVERB_DECAY, 1.0);
        let mut fx = FxChain::new();
        run(&mut fx, &m, &sine(300.0, 0.8, 0.2), 300, 0);
        assert!(!fx.sleeping()[2]);
        run(&mut fx, &m, &[0.0], 6_000, 0); // 4 s: tail below −100 dB after about 1.7 s
        assert!(fx.sleeping()[2], "never went to sleep");
        let mut impulse = vec![0.0; 48_000];
        impulse[0] = 1.0;
        let woken = run(&mut fx, &m, &impulse, 1_000, 0);
        let mut fresh = FxChain::new();
        let expected = run(&mut fresh, &m, &impulse, 1_000, 0);
        let worst = woken
            .iter()
            .zip(&expected)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(
            peak(&woken) > 0.01 && worst < 1e-6,
            "differs from a fresh reverb by {worst}"
        );
    }

    // REQ: FX-1
    #[test]
    fn delay_syncs_to_the_tempo() {
        let mut m = all_off();
        m.set(ids::DELAY_ON, 1.0);
        m.set(ids::DELAY_FEEDBACK, 0.0);
        m.set(ids::MASTER_TEMPO, 120.0);
        m.set(ids::DELAY_SYNC, 4.0); // 1/8 at 120 BPM = 250 ms
        let mut impulse = vec![0.0; 48_000];
        impulse[0] = 1.0;
        let mut fx = FxChain::new();
        let out = run(&mut fx, &m, &impulse, 1000, 0);
        let echo = out.iter().position(|v| v.abs() > 0.5).unwrap();
        assert_eq!(echo, 12_000);
    }

    // REQ: FX-1
    #[test]
    fn synced_delay_longer_than_the_line_clamps_instead_of_wrapping() {
        // 1/4. at 80 BPM is 1125 ms (multi 002-ambient), 1/1 at 60 BPM 4 s: both far past the 375 ms line.
        for (bpm, sync) in [(80.0, 8.0), (60.0, 1.0)] {
            let mut m = all_off();
            m.set(ids::DELAY_ON, 1.0);
            m.set(ids::DELAY_FEEDBACK, 0.0);
            m.set(ids::MASTER_TEMPO, bpm);
            m.set(ids::DELAY_SYNC, sync);
            let mut impulse = vec![0.0; 48_000];
            impulse[0] = 1.0;
            let mut fx = FxChain::new();
            let out = run(&mut fx, &m, &impulse, 1000, 0);
            let echoes: Vec<usize> = (0..out.len()).filter(|&i| out[i].abs() > 0.05).collect();
            // One echo, at the longest delay the line holds (375 ms less 2 samples), none earlier.
            assert!(
                !echoes.is_empty() && echoes.iter().all(|&i| (17_997..=18_000).contains(&i)),
                "{bpm} BPM sync {sync}: echoes at {:?}",
                &echoes[..echoes.len().min(5)]
            );
        }
    }
}

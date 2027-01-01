// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SID chip (6581 / 8580), emulated at the output sample rate (PLAN M8.6, REQ ENG-11): not cycle-exact (that is
//! reSID's job, far too heavy here), but the oscillators run on the chip's own 24-bit accumulators advanced by the
//! C64 clocks of each output sample, so pitch, noise and pulse width are the chip's. Written from the public SID
//! documentation (the 6581 data sheet's register map, envelope rates and filter description).

use crate::dsp::fastmath::clamp;

/// The C64's clock (PAL), Hz.
pub const PAL_HZ: f32 = 985_248.0;
pub const NTSC_HZ: f32 = 1_022_727.0;

/// The filter, fitted to a reference emulator (reSIDfp, measured with noise through the low pass at 65 cutoffs and
/// 16 resonances per model; see SPEC §13.16.8): g = tan(π·fc/fs) of our state-variable filter at the 11-bit cutoff
/// 32·i, chosen so that its −6 dB point is the reference's. The 6581 is dark and nearly flat at the bottom, opens up
/// fast in the middle and passes everything above ~$5A0; the 8580 runs close to linearly from ~150 Hz to ~18 kHz.
const G_6581: [f32; 65] = [
    0.0484519, 0.0529094, 0.05768, 0.061137, 0.0630446, 0.0650137, 0.0650137, 0.0666022, 0.0688231, 0.0762258,
    0.0872065, 0.10663, 0.130084, 0.164886, 0.19531, 0.230912, 0.275553, 0.328134, 0.387176, 0.461184, 0.540971,
    0.605982, 0.685556, 0.759279, 0.847543, 0.960347, 1.08802, 1.21524, 1.33728, 1.46499, 1.55644, 1.61801, 1.66282,
    1.75991, 1.97738, 2.24854, 2.54493, 2.89394, 3.2048, 3.39269, 3.61738, 3.86819, 4.24126, 5.13753, 5.67679, 6.15261,
    6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664,
    6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664, 6.36664,
];
const G_8580: [f32; 65] = [
    0.00730364, 0.0168007, 0.02962, 0.0466999, 0.0646818, 0.0824934, 0.0967532, 0.116552, 0.133692, 0.15335, 0.173469,
    0.195488, 0.21273, 0.232137, 0.24907, 0.26225, 0.28088, 0.300415, 0.325447, 0.350129, 0.375441, 0.388568, 0.405782,
    0.414438, 0.427627, 0.449179, 0.479727, 0.507936, 0.534082, 0.55678, 0.575432, 0.588254, 0.597814, 0.613494,
    0.661086, 0.705703, 0.750968, 0.800424, 0.843976, 0.863833, 0.883707, 0.903578, 0.933067, 0.983684, 1.01438,
    1.06712, 1.12494, 1.17702, 1.20359, 1.23465, 1.23759, 1.24053, 1.26528, 1.31096, 1.35851, 1.42668, 1.49506,
    1.54008, 1.57975, 1.67884, 1.82514, 1.99509, 2.21585, 2.41302, 2.49383,
];

/// The damping k (1/Q) per resonance setting, fitted to the same renders: the 6581's filter is overdamped at 0 and
/// only peaks (2–6 dB) from about 12; the 8580's from about 4, up to ~8 dB. As the resonance rises the reference's
/// natural frequency falls (to ~0.65× on the 6581, ~0.85× on the 8580): g is scaled by (k/k₀)^`K_SHIFT`.
const K_6581: [f32; 16] = [
    3.7000, 3.2379, 2.8336, 2.4797, 2.1700, 1.8990, 1.6619, 1.4543, 1.2727, 1.1138, 0.9747, 0.8529, 0.7464, 0.6532,
    0.5716, 0.5002,
];
const K_8580: [f32; 16] = [
    2.0000, 1.8133, 1.6440, 1.4906, 1.3514, 1.2253, 1.1109, 1.0072, 0.9132, 0.8279, 0.7506, 0.6806, 0.6170, 0.5594,
    0.5072, 0.4599,
];

const K_SHIFT: [f32; 2] = [0.25, 0.1];

/// The filter path's gains per model (the 6581's is ~2 dB quieter than its direct path, its high pass 3 dB more;
/// the 8580's 1 dB louder), and the 6581's integrators' soft saturation.
fn filter_gains(model: Model) -> (f32, f32) {
    match model {
        Model::Mos6581 => (0.79, 0.71),
        Model::Mos8580 => (1.12, 1.0),
    }
}

/// The 6581's integrators saturate softly (its "dirty" filter at high resonance and loud input): a cubic,
/// monotonic up to its clamp, under 1.2 % off at a voice's full level.
#[inline]
fn saturate(x: f32) -> f32 {
    let x = clamp(x, -5.0, 5.0);
    x - 0.012 * x * x * x
}

/// The envelope's rate counter: C64 clocks per envelope step for rate 0..15 (the data sheet's attack times, 2 ms to
/// 8 s, over 255 steps at 1 MHz). The counter is 15 bits wide and counts up until it *equals* the period: lower the
/// rate while it is above the new period and it runs on to 0x7FFF and wraps first (the "ADSR delay bug", up to 33 ms).
const RATE_PERIOD: [u32; 16] = [
    9, 32, 63, 95, 149, 220, 267, 313, 392, 977, 1_954, 3_126, 3_907, 11_720, 19_532, 31_251,
];

/// Decay and release step once every n rate periods, n growing as the level falls (the chip's piecewise
/// exponential): 1 above 93, then 2, 4, 8, 16 and 30 below 6 (the breakpoints 93, 54, 26, 14, 6).
fn exp_period(env: u8) -> u8 {
    match env {
        94..=255 => 1,
        55..=93 => 2,
        27..=54 => 4,
        15..=26 => 8,
        7..=14 => 16,
        1..=6 => 30,
        0 => 1,
    }
}

/// The 11-bit cutoff register that puts `model`'s filter at `hz` (the inverse of its cutoff table: the first point
/// at or above, interpolated; the top of the curve where it flattens out).
pub fn cutoff_reg(model: Model, hz: f32) -> u16 {
    let table = match model {
        Model::Mos6581 => &G_6581,
        Model::Mos8580 => &G_8580,
    };
    let g = crate::dsp::fastmath::tan_pi_approx(clamp(hz, 20.0, 0.45 * crate::SAMPLE_RATE) / crate::SAMPLE_RATE);
    let mut lo = table[0];
    if g <= lo {
        return 0;
    }
    for (i, &hi) in table.iter().enumerate().skip(1) {
        if g <= hi {
            let frac = if hi > lo { (g - lo) / (hi - lo) } else { 0.0 };
            return ((i - 1) as f32 * 32.0 + frac * 32.0).min(2047.0) as u16;
        }
        lo = hi;
    }
    // Beyond the curve's top: the first point of its flat end.
    let top = table[table.len() - 1];
    table
        .iter()
        .position(|&x| x >= top)
        .map_or(2047, |i| (i * 32).min(2047) as u16)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Mos6581,
    Mos8580,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    Attack,
    DecaySustain,
    #[default]
    Release,
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    acc: u32,
    noise: u32,
    /// The accumulator's bit 19 last sample (noise clocks on its rise).
    bit19: bool,
    /// The accumulator's top bit last sample (sync).
    msb: bool,
    stage: Stage,
    /// The voice's last two samples (−1..1, before the envelope; the older first) and the next one's correction:
    /// it plays two samples late, for the BLEP.
    held: [f32; 2],
    next: f32,
    /// The envelope's level (0..=255), its 15-bit rate counter and its exponential divider.
    env: u8,
    rate_counter: u16,
    exp_counter: u8,
    gate: bool,
    /// Silent for a while: `held` and `next` weren't kept up.
    stale: bool,
}

impl Voice {
    /// Runs the envelope for `n` C64 clocks: the rate counter ticks at the current stage's period; each tick is a
    /// step up (attack, to 255, then decay) or, through the exponential divider, a step down (decay to the sustain
    /// level, release to 0).
    fn clock_env(&mut self, mut n: u32, ad: u8, sr: u8) {
        loop {
            let period = period_of(self.stage, ad, sr);
            let rc = u32::from(self.rate_counter);
            // Clocks to the next tick: up to the period, or round through 0x8000 when past it.
            let to_go = if rc < period { period - rc } else { 0x8000 - rc + period };
            if n < to_go {
                self.rate_counter = ((rc + n) & 0x7FFF) as u16;
                return;
            }
            n -= to_go;
            self.rate_counter = 0;
            match self.stage {
                Stage::Attack => {
                    self.exp_counter = 0;
                    self.env = self.env.saturating_add(1);
                    if self.env == 0xFF {
                        self.stage = Stage::DecaySustain;
                    }
                }
                Stage::DecaySustain | Stage::Release => {
                    self.exp_counter = self.exp_counter.saturating_add(1);
                    if self.exp_counter >= exp_period(self.env) {
                        self.exp_counter = 0;
                        let floor = if self.stage == Stage::Release {
                            0
                        } else {
                            (sr >> 4) * 17
                        };
                        if self.env > floor {
                            self.env -= 1;
                        }
                    }
                }
            }
        }
    }
}

/// The chip: its 32 registers (as written) and the voices' and filter's state.
#[derive(Clone, Copy, Debug)]
pub struct Sid {
    pub regs: [u8; 32],
    voices: [Voice; 3],
    model: Model,
    /// C64 clocks per output sample (×2^8, for the accumulators).
    clocks: f32,
    low: f32,
    band: f32,
    /// The fraction of a C64 clock carried from sample to sample (the envelopes run on whole clocks).
    clk_frac: f32,
    /// The output stage: the DC blocker's state.
    dc: f32,
    /// Voices muted (bit n: voice n+1), for listening to one voice: they still run (sync, ring, voice 3 reads).
    pub mute: u8,
    /// The filter's coefficients (g, k) for the cutoff, resonance and model in `gk_key` (a `powf` saved per block).
    gk: (f32, f32),
    gk_key: u32,
}

/// The output stage (the C64's audio circuit after the chip): a DC blocker, a one-pole high pass at ~1.2 Hz
/// (measured from a reference's droop on a volume-register square wave). The C64's ~16 kHz low pass is left out:
/// the oscillators' BLEP already rolls their top octave off about as much as the reference does.
const OUT_DC_A: f32 = 1.57e-4; // 1 − e^(−2π·1.2 Hz / 48 kHz)

/// The chip's output level at `render`'s gain 1 per model: a full-envelope single waveform at volume 15 plays at the
/// reference's level (measured: a saw −21.6 dBFS RMS on the 6581, −23.8 on the 8580).
fn level(model: Model) -> f32 {
    match model {
        Model::Mos6581 => 0.144,
        Model::Mos8580 => 0.111,
    }
}

/// A 4-point BLEP (the integrated cubic B-spline minus the step) for a jump of `h` that happened `d` samples (0..1)
/// before this sample: its share of the samples two before, one before, this one and the next, added to `c`.
/// (A 2-point PolyBLEP leaves the saw's aliases at −30 dB at 2 kHz; this one at about −40.)
#[inline]
fn blep(h: f32, d: f32, c: &mut [f32; 4]) {
    // The integrated B-spline from −2 to t, for t in −1..0.
    fn mid(t: f32) -> f32 {
        1.0 / 24.0 + (4.0 * t - 2.0 * t * t * t - 0.75 * t * t * t * t + 2.75) / 6.0
    }
    let d = clamp(d, 0.0, 1.0);
    let e = 1.0 - d;
    c[0] += h * d * d * d * d / 24.0;
    c[1] += h * mid(d - 1.0);
    c[2] -= h * mid(-d);
    c[3] -= h * e * e * e * e / 24.0;
}

/// The level of a combined waveform (two or three of triangle, saw, pulse; ANDed bits here): the 6581's are far
/// quieter than the ANDed bits suggest (measured from a reference above 150 Hz: saw+pulse and all three nearly
/// silent, triangle+saw ~−22 dB and triangle+pulse ~−6 dB under a saw); the 8580's match them.
fn combined_gain(model: Model, ctrl: u8) -> f32 {
    if model == Model::Mos8580 || ctrl & 0x80 != 0 {
        return 1.0;
    }
    match ctrl & 0x70 {
        0x30 => 0.1,
        0x50 => 0.45,
        0x60 | 0x70 => 0.003,
        _ => 1.0,
    }
}

/// The DC level the chip's mixer adds before the master volume (in a voice's full-scale units): large on the 6581,
/// small on the 8580. Writing the volume register then moves the output, which is how "volume register" digis
/// (samples played by rewriting $D418) sound; measured from a reference's 0/15 toggle (0.42 p-p on the 6581,
/// 0.07 on the 8580 at gain 1).
fn mixer_bias(model: Model) -> f32 {
    match model {
        Model::Mos6581 => 2.5,
        Model::Mos8580 => 0.57,
    }
}

/// A soft limit for the rare peaks (resonance, three voices in phase): linear up to 0.75, then a parabola that
/// flattens out at exactly 1.0 (reached at 1.25 and held beyond).
#[inline]
fn soft_clip(x: f32) -> f32 {
    const T: f32 = 0.75;
    let a = clamp(x.abs(), 0.0, 2.0 - T);
    let y = if a <= T {
        a
    } else {
        a - (a - T) * (a - T) / (4.0 * (1.0 - T))
    };
    if x < 0.0 { -y } else { y }
}

/// A voice's 12-bit waveform output (0..4095), before the envelope: its control register, 12-bit pulse width,
/// accumulator, the previous voice's accumulator (ring modulation) and its noise register.
#[inline(always)]
fn wave_of(ctrl: u8, pw: u32, acc: u32, prev: u32, n: u32) -> u32 {
    let mut out = 0xFFF;
    let mut any = false;
    if ctrl & 0x10 != 0 {
        // Triangle: the accumulator folded at its top bit; ring mod XORs that bit with the previous voice's.
        let msb = if ctrl & 0x04 != 0 {
            (acc ^ prev) & 0x80_0000
        } else {
            acc & 0x80_0000
        };
        let t = if msb != 0 { !acc } else { acc };
        out &= (t >> 11) & 0xFFF;
        any = true;
    }
    if ctrl & 0x20 != 0 {
        out &= acc >> 12;
        any = true;
    }
    if ctrl & 0x40 != 0 {
        out &= if (acc >> 12) >= pw { 0xFFF } else { 0 };
        any = true;
    }
    if ctrl & 0x80 != 0 {
        // The 8 noise output bits, from register bits 22, 20, 16, 13, 11, 7, 4, 2.
        let bits = ((n >> 22) & 1) << 11
            | ((n >> 20) & 1) << 10
            | ((n >> 16) & 1) << 9
            | ((n >> 13) & 1) << 8
            | ((n >> 11) & 1) << 7
            | ((n >> 7) & 1) << 6
            | ((n >> 4) & 1) << 5
            | ((n >> 2) & 1) << 4;
        out &= bits;
        any = true;
    }
    if any { out } else { 0 }
}

/// The rate counter's period for a voice's stage.
#[inline(always)]
fn period_of(stage: Stage, ad: u8, sr: u8) -> u32 {
    let rate = match stage {
        Stage::Attack => ad >> 4,
        Stage::DecaySustain => ad & 0x0F,
        Stage::Release => sr & 0x0F,
    };
    RATE_PERIOD.get(usize::from(rate)).copied().unwrap_or(9)
}

impl Sid {
    pub fn new(model: Model, clock_hz: f32) -> Self {
        Sid {
            regs: [0; 32],
            voices: [Voice {
                noise: 0x7F_FFF8,
                ..Voice::default()
            }; 3],
            model,
            clocks: clock_hz / crate::SAMPLE_RATE,
            low: 0.0,
            band: 0.0,
            dc: 0.0,
            clk_frac: 0.0,
            mute: 0,
            gk: (1.0, 1.0),
            gk_key: u32::MAX,
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Plays on as the other model (the registers and the voices' state kept).
    pub fn set_model(&mut self, model: Model) {
        self.model = model;
    }

    /// A register write ($D400 + `reg`).
    pub fn write(&mut self, reg: u8, value: u8) {
        let r = usize::from(reg & 0x1F);
        if let Some(slot) = self.regs.get_mut(r) {
            *slot = value;
        }
        // A control register: the gate's edges start attack or release.
        if let Some(v) = [4usize, 11, 18].iter().position(|&c| c == r) {
            let voice = &mut self.voices[v];
            let gate = value & 1 != 0;
            if gate && !voice.gate {
                voice.stage = Stage::Attack;
            } else if !gate && voice.gate {
                voice.stage = Stage::Release;
            }
            voice.gate = gate;
            if value & 0x08 != 0 {
                // Test bit: the accumulator held at 0, the noise register reset.
                voice.acc = 0;
                voice.noise = 0x7F_FFF8;
            }
        }
    }

    /// Reads: voice 3's oscillator ($D41B) and envelope ($D41C); the rest read 0 (write-only, or the paddles).
    pub fn read(&self, reg: u8) -> u8 {
        match reg & 0x1F {
            0x1B => (self.wave(2) >> 4) as u8,
            0x1C => self.voices[2].env,
            _ => 0,
        }
    }

    /// Voice `v`'s envelope level (0..=255), for players and tests (the chip reads only voice 3's).
    pub fn env(&self, v: usize) -> u8 {
        self.voices.get(v).map_or(0, |voice| voice.env)
    }

    fn reg16(&self, lo: usize) -> u32 {
        u32::from(self.regs[lo]) | u32::from(self.regs[lo + 1]) << 8
    }

    /// Voice `v`'s 12-bit waveform output now (0..4095), before the envelope.
    fn wave(&self, v: usize) -> u32 {
        let base = 7 * v;
        let voice = &self.voices[v];
        wave_of(
            self.regs[base + 4],
            self.reg16(base + 2) & 0xFFF,
            voice.acc,
            self.voices[(v + 2) % 3].acc,
            voice.noise,
        )
    }

    /// Voice `v`'s level (−1..1) at accumulator `acc` when it plays saw, pulse or triangle alone (0 otherwise): the
    /// size of a jump for its PolyBLEP.
    fn single(&self, v: usize, acc: u32) -> f32 {
        let base = 7 * v;
        let ctrl = self.regs[base + 4];
        let w = match ctrl & 0xF0 {
            0x10 => {
                let prev = self.voices[(v + 2) % 3].acc;
                let msb = if ctrl & 0x04 != 0 {
                    (acc ^ prev) & 0x80_0000
                } else {
                    acc & 0x80_0000
                };
                let t = if msb != 0 { !acc } else { acc };
                (t >> 11) & 0xFFF
            }
            0x20 => (acc >> 12) & 0xFFF,
            0x40 => {
                if (acc >> 12) & 0xFFF >= self.reg16(base + 2) & 0xFFF {
                    0xFFF
                } else {
                    0
                }
            }
            _ => return 0.0,
        };
        w as f32 / 2048.0 - 1.0
    }

    /// The filter's coefficients for the registers: g = tan(π·fc/fs) from the model's cutoff table (interpolated
    /// between its points 32 cutoff steps apart), and the damping k for the resonance setting.
    fn filter_gk(&self) -> (f32, f32) {
        let fc = usize::from(self.regs[0x15] & 7) | usize::from(self.regs[0x16]) << 3;
        let (table, damping, shift) = match self.model {
            Model::Mos6581 => (&G_6581, &K_6581, K_SHIFT[0]),
            Model::Mos8580 => (&G_8580, &K_8580, K_SHIFT[1]),
        };
        let (i, frac) = (fc >> 5, (fc & 31) as f32 / 32.0);
        let lo = table.get(i).copied().unwrap_or(1.0);
        let hi = table.get(i + 1).copied().unwrap_or(lo);
        let k = damping.get(usize::from(self.regs[0x17] >> 4)).copied().unwrap_or(1.0);
        let scale = libm::powf(k / damping[0], shift);
        ((lo + (hi - lo) * frac) * scale, k)
    }

    /// Renders a block (added to `left` and `right` equally: the SID is mono), `gain` overall.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32], gain: f32) {
        let n = left.len().min(right.len());
        self.run(n, gain, |i, y| {
            if let (Some(l), Some(r)) = (left.get_mut(i), right.get_mut(i)) {
                *l += y;
                *r += y;
            }
        });
    }

    /// Renders a block added to `out` (one channel). Inlined, with its sample loop, into its caller (the firmware
    /// puts `SidSynth::render`'s caller in SRAM).
    #[inline(always)]
    pub fn render_mono(&mut self, out: &mut [f32], gain: f32) {
        self.run(out.len(), gain, |i, y| {
            if let Some(o) = out.get_mut(i) {
                *o += y;
            }
        });
    }

    /// `n` samples, each handed to `put(i, sample)`.
    #[inline(always)]
    fn run(&mut self, n: usize, gain: f32, mut put: impl FnMut(usize, f32)) {
        let step = |freq: u32, clocks: f32| (freq as f32 * clocks) as u32;
        // A zero-delay-feedback state-variable filter (stable at any cutoff; a Chamberlin one blows up above fs/6).
        // Its coefficients only change with the cutoff, resonance or model registers: kept between blocks.
        let key = u32::from(self.regs[0x15] & 7)
            | u32::from(self.regs[0x16]) << 3
            | u32::from(self.regs[0x17] >> 4) << 11
            | u32::from(self.model == Model::Mos8580) << 15;
        if key != self.gk_key {
            self.gk = self.filter_gk();
            self.gk_key = key;
        }
        let (g, k) = self.gk;
        let (fgain, hp_gain) = filter_gains(self.model);
        // The band pass's level: the SVF's peaks at 1/k; the chips' at about 1/√k when overdamped.
        let bp_gain = libm::sqrtf(k).max(1.0);
        let dirty = self.model == Model::Mos6581;
        let bias = mixer_bias(self.model);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let routing = self.regs[0x17] & 0x07;
        let mode = self.regs[0x18];
        let volume = f32::from(mode & 0x0F) / 15.0 * level(self.model);
        let freqs = [self.reg16(0), self.reg16(7), self.reg16(14)];
        let steps = freqs.map(|f| step(f, self.clocks));
        let ctrls = [self.regs[4], self.regs[11], self.regs[18]];
        let comb = ctrls.map(|c| combined_gain(self.model, c));
        let adsr = [
            (self.regs[5], self.regs[6]),
            (self.regs[12], self.regs[13]),
            (self.regs[19], self.regs[20]),
        ];
        // Fixed for the block: the pulse widths, the envelopes' rate periods (until a stage changes), whether any
        // voice syncs or ring-modulates, and whether the filter has anything to do.
        let pws = [0usize, 1, 2].map(|v| self.reg16(7 * v + 2) & 0xFFF);
        let mut periods = [0usize, 1, 2].map(|v| period_of(self.voices[v].stage, adsr[v].0, adsr[v].1));
        let sync_any = ctrls.iter().any(|&c| c & 0x02 != 0);
        let ring_any = ctrls.iter().any(|&c| c & 0xF4 == 0x14);
        // Each voice's BLEP corrections for this sample (reset per voice, not cleared as a whole: that was a memclr
        // call per sample).
        let mut corr = [[0.0f32; 4]; 3];
        for i in 0..n {
            // The C64 clocks of this sample (20 or 21 on a PAL machine), for the envelopes.
            self.clk_frac += self.clocks;
            let n_clocks = self.clk_frac as u32;
            self.clk_frac -= n_clocks as f32;
            // Oscillators. Saw, pulse and triangle alone are band-limited: each jump in them (the saw's wrap, the
            // pulse's edges, a sync reset, ring modulation flipping the triangle) gets a 4-point BLEP at its
            // fractional position, over the two samples before it and the two after, so the voices play two late.
            let mut msb_d = [None::<f32>; 3]; // where in the sample each top bit flipped (0: at the sample's end)
            for v in 0..3 {
                corr[v] = [0.0; 4];
                let voice = &mut self.voices[v];
                if ctrls[v] & 0x08 != 0 {
                    continue;
                }
                let (old, st) = (voice.acc, steps[v]);
                let nw = old + st; // unwrapped: up to 2^25
                voice.acc = nw & 0xFF_FFFF;
                let at = |edge: u32| (nw - edge) as f32 / st.max(1) as f32;
                let wrapped = nw >= 1 << 24;
                if wrapped {
                    msb_d[v] = Some(at(1 << 24));
                } else if old < 0x80_0000 && nw >= 0x80_0000 {
                    msb_d[v] = Some(at(0x80_0000));
                }
                let c = &mut corr[v];
                match ctrls[v] & 0xF0 {
                    0x20 if wrapped => blep(-2.0, at(1 << 24), c),
                    0x40 => {
                        let p = pws[v] << 12;
                        if p != 0 {
                            if wrapped {
                                blep(-2.0, at(1 << 24), c);
                            }
                            for edge in [p, p + (1 << 24)] {
                                if old < edge && edge <= nw {
                                    blep(2.0, at(edge), c);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                let b19 = voice.acc & 0x08_0000 != 0;
                if b19 && !voice.bit19 {
                    let n = voice.noise;
                    voice.noise = ((n << 1) | (((n >> 22) ^ (n >> 17)) & 1)) & 0x7F_FFFF;
                }
                voice.bit19 = b19;
            }
            // Sync: a voice's accumulator resets when the previous one's top bit rises, at that moment (`d` samples
            // ago: it has run on since).
            for v in 0..3 {
                if !sync_any {
                    break;
                }
                let prev = (v + 2) % 3;
                let prev_msb = self.voices[prev].acc & 0x80_0000 != 0;
                if ctrls[v] & 0x02 != 0 && prev_msb && !self.voices[prev].msb {
                    let d = msb_d[prev].unwrap_or(0.0);
                    let st = steps[v] as f32;
                    let before = self.voices[v].acc.wrapping_sub((st * d) as u32) & 0xFF_FFFF;
                    let after = (st * d) as u32 & 0xFF_FFFF;
                    let h = self.single(v, after) - self.single(v, before);
                    blep(h, d, &mut corr[v]);
                    self.voices[v].acc = after;
                    if before >= 0x80_0000 {
                        msb_d[v] = Some(d);
                    }
                }
            }
            // Ring modulation: the triangle's fold flips with the previous voice's top bit.
            for v in 0..3 {
                if !ring_any {
                    break;
                }
                let prev = (v + 2) % 3;
                let flipped = (self.voices[prev].acc & 0x80_0000 != 0) != self.voices[prev].msb;
                if ctrls[v] & 0xF4 == 0x14 && flipped {
                    // Folded the other way just before: the level mirrored, so the jump is twice the level now.
                    let h = 2.0 * self.single(v, self.voices[v].acc);
                    blep(h, msb_d[prev].unwrap_or(0.0), &mut corr[v]);
                }
            }
            for voice in &mut self.voices {
                voice.msb = voice.acc & 0x80_0000 != 0;
            }
            // Envelopes and the voices' outputs.
            let (mut direct, mut filtered) = (0.0f32, 0.0f32);
            for v in 0..3 {
                let prev_acc = self.voices[(v + 2) % 3].acc;
                let voice = &mut self.voices[v];
                // The envelope: the rate counter runs on to its next tick (the stage's period, or round through
                // 0x8000 when past it); a tick takes `clock_env`.
                let rc = u32::from(voice.rate_counter);
                let period = periods[v];
                let to_go = if rc < period { period - rc } else { 0x8000 - rc + period };
                if n_clocks < to_go {
                    voice.rate_counter = ((rc + n_clocks) & 0x7FFF) as u16;
                } else {
                    voice.clock_env(n_clocks, adsr[v].0, adsr[v].1);
                    periods[v] = period_of(voice.stage, adsr[v].0, adsr[v].1);
                }
                // Silent (released, or decayed to a sustain of 0): nothing to hear, so its waveform isn't made; at the
                // next attack its BLEP pipeline starts again from its level then (2 samples at 1–2 steps of 255).
                if voice.env == 0 && voice.stage != Stage::Attack {
                    voice.stale = true;
                    continue;
                }
                let w = wave_of(ctrls[v], pws[v], voice.acc, prev_acc, voice.noise);
                if voice.stale {
                    // Back from silence: the two samples it plays late are taken as its level now.
                    let level = w as f32 * comb[v] / 2048.0 - 1.0;
                    voice.held = [level; 2];
                    voice.next = 0.0;
                    voice.stale = false;
                }
                // The voice two samples late, with its BLEP corrections.
                let c = corr[v];
                let now = w as f32 * comb[v] / 2048.0 - 1.0 + voice.next + c[2];
                let s = (voice.held[0] + c[0]) * f32::from(voice.env) * (1.0 / 255.0);
                voice.held = [voice.held[1] + c[1], now];
                voice.next = c[3];
                if v == 2 && mode & 0x80 != 0 && routing & 4 == 0 {
                    continue; // voice 3 off (when not filtered)
                }
                if self.mute & (1 << v) != 0 {
                    continue;
                }
                if routing & (1 << v) != 0 {
                    filtered += s;
                } else {
                    direct += s;
                }
            }
            // The filter: low, band and high pass, mixed by the mode bits. `band` and `low` hold its two
            // integrators' states.
            // With nothing routed to it and its states at rest it outputs exactly 0: skipped.
            let mut f = 0.0;
            if routing != 0 || self.low != 0.0 || self.band != 0.0 {
                let v3 = filtered - self.low;
                let v1 = a1 * self.band + a2 * v3;
                let v2 = self.low + a2 * self.band + a3 * v3;
                self.band = 2.0 * v1 - self.band;
                self.low = 2.0 * v2 - self.low;
                if dirty {
                    self.band = saturate(self.band);
                    self.low = saturate(self.low);
                }
                let (low, band) = (v2, v1);
                let high = filtered - k * band - low;
                if mode & 0x10 != 0 {
                    f += low;
                }
                if mode & 0x20 != 0 {
                    f += band * bp_gain;
                }
                if mode & 0x40 != 0 {
                    f += high * hp_gain;
                }
            }
            let out = direct + f * fgain + bias;
            // The output stage: DC blocker, the caller's gain, the soft limit.
            let x = out * volume;
            let ac = x - self.dc;
            self.dc += ac * OUT_DC_A;
            put(i, soft_clip(ac * gain));
        }
        // Keep the states finite (a NaN from outside must not stick) and out of the denormals.
        for s in [&mut self.low, &mut self.band, &mut self.dc] {
            if !s.is_finite() || s.abs() < 1e-20 {
                *s = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(sid: &mut Sid, samples: usize) -> Vec<f32> {
        let mut out = vec![0.0; samples];
        let mut r = vec![0.0; samples];
        for (a, b) in out.chunks_mut(32).zip(r.chunks_mut(32)) {
            sid.render(a, b, 1.0);
        }
        out
    }

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        (ups.len() - 1) as f32 * crate::SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Voice 1 playing `wave` (control bits) at `hz`, attack/decay 0, sustain 15, volume 15.
    fn note(model: Model, wave: u8, hz: f32) -> Sid {
        let mut s = Sid::new(model, PAL_HZ);
        let f = (hz * 16_777_216.0 / PAL_HZ) as u16;
        s.write(0, f as u8);
        s.write(1, (f >> 8) as u8);
        s.write(2, 0x00);
        s.write(3, 0x08); // pulse width 50 %
        s.write(5, 0x00);
        s.write(6, 0xF0);
        s.write(0x18, 0x0F);
        s.write(4, wave | 1);
        s
    }

    // REQ: ENG-11
    #[test]
    fn oscillators_play_at_the_register_pitch() {
        for wave in [0x10, 0x20, 0x40] {
            let mut s = note(Model::Mos8580, wave, 440.0);
            let x = render(&mut s, 24_000);
            let f = freq(&x[2_000..]);
            assert!((f / 440.0 - 1.0).abs() < 0.005, "wave {wave:#x}: {f}");
        }
        // Pulse width: 25 % high.
        let mut s = note(Model::Mos8580, 0x40, 440.0);
        s.write(3, 0x0C); // $C00: high for the top quarter
        let x = render(&mut s, 24_000);
        let high = x[2_000..].iter().filter(|&&v| v > 0.0).count() as f32 / 22_000.0;
        assert!((high - 0.25).abs() < 0.02, "{high}");
        // Noise: no pitch, a wide spectrum (its zero crossings far more often than a 440 Hz tone's).
        let mut s = note(Model::Mos8580, 0x80, 2_000.0);
        let x = render(&mut s, 24_000);
        let crossings = x.windows(2).filter(|w| (w[0] <= 0.0) != (w[1] <= 0.0)).count();
        assert!(crossings > 2_000, "{crossings}");
        assert!(rms(&x) > 0.1 * level(Model::Mos8580));
    }

    // REQ: ENG-11
    #[test]
    fn the_envelope_attacks_decays_to_sustain_and_releases() {
        // Attack 8 (100 ms), decay 4 (114 ms), sustain 8 (136/255), release 2 (48 ms).
        let mut s = note(Model::Mos8580, 0x20, 440.0);
        s.write(5, 0x84);
        s.write(6, 0x82);
        s.write(4, 0x20); // gate off
        s.write(4, 0x21); // gate on
        let mut env = Vec::new();
        for _ in 0..(24_000 / 32) {
            let mut a = [0.0; 32];
            let mut b = [0.0; 32];
            s.render(&mut a, &mut b, 1.0);
            env.push(s.voices[0].env);
        }
        let at = |ms: usize| env[ms * 48 / 32];
        assert!(at(50) > 100 && at(50) < 160, "half way up: {}", at(50));
        // The top at 100 ms at the data sheet's 1 MHz, 101.5 ms on a PAL C64 (block 152 of 32 samples), and decay
        // at once after it.
        let top = (0..env.len()).max_by_key(|&i| (env[i], usize::MAX - i)).unwrap_or(0);
        assert!((150..=153).contains(&top), "the top at block {top}");
        assert!(at(110) < 255, "decaying");
        assert!((at(400) as i32 - 136).abs() <= 2, "sustain: {}", at(400));
        s.write(4, 0x20);
        let mut a = vec![0.0; 9_600];
        let mut b = vec![0.0; 9_600];
        s.render(&mut a, &mut b, 1.0);
        assert_eq!(s.voices[0].env, 0, "released after 200 ms");
    }

    // REQ: ENG-11
    #[test]
    fn the_filter_and_the_volume_shape_the_output() {
        // A saw at 220 Hz: low pass at a low cutoff keeps the fundamental, high pass at a high cutoff thins it.
        let level = |mode: u8, cutoff: u16, route: bool| {
            let mut s = note(Model::Mos8580, 0x20, 220.0);
            s.write(0x15, (cutoff & 7) as u8);
            s.write(0x16, (cutoff >> 3) as u8);
            s.write(0x17, if route { 0x01 } else { 0x00 });
            s.write(0x18, mode | 0x0F);
            rms(&render(&mut s, 12_000)[2_000..])
        };
        let dry = level(0x10, 0, false);
        let lp_low = level(0x10, 40, true);
        let hp_high = level(0x40, 1_500, true);
        assert!(lp_low < dry * 0.8 && lp_low > dry * 0.2, "low pass {lp_low} vs {dry}");
        assert!(hp_high < dry * 0.5, "high pass {hp_high}");
        // And the other way round: high pass at a low cutoff keeps most of it.
        let hp_low = level(0x40, 40, true);
        assert!(hp_low > dry * 0.5, "high pass at a low cutoff {hp_low} vs {dry}");
        // Volume 0 is silence; 15 full.
        let mut s = note(Model::Mos8580, 0x20, 220.0);
        s.write(0x18, 0x00);
        assert!(rms(&render(&mut s, 4_000)) < 1e-6);
        // The 6581's lowest cutoff is far higher than the 8580's (it can't close its filter as far).
        assert!(Sid::new(Model::Mos6581, PAL_HZ).filter_gk().0 > Sid::new(Model::Mos8580, PAL_HZ).filter_gk().0);
    }

    // REQ: ENG-11
    #[test]
    fn sync_ring_and_test_bit() {
        // Hard sync: voice 1 (470 Hz, not a multiple) synced to voice 3 (110 Hz) repeats at 110 Hz.
        let mut s = note(Model::Mos8580, 0x20, 470.0);
        let f3 = (110.0 * 16_777_216.0 / PAL_HZ) as u16;
        s.write(14, f3 as u8);
        s.write(15, (f3 >> 8) as u8);
        s.write(4, 0x23);
        let x = render(&mut s, 24_000);
        // Its period: the autocorrelation is high at 1/110 s (436 samples), lower at voice 1's own 1/470 s (102).
        let corr = |lag: usize| {
            x[2_000..20_000]
                .iter()
                .zip(&x[2_000 + lag..20_000 + lag])
                .map(|(a, b)| a * b)
                .sum::<f32>()
        };
        assert!(corr(436) > corr(102) * 1.2, "{} vs {}", corr(436), corr(102));
        // The test bit silences the oscillator (after it has run a while, so the reset shows).
        let mut s = note(Model::Mos8580, 0x20, 440.0);
        let _ = render(&mut s, 1_037);
        s.write(4, 0x29);
        let x = render(&mut s, 4_800);
        // Held (only the output stage's slow DC blocker moves it) …
        assert!(x[1_000..].windows(2).all(|w| (w[0] - w[1]).abs() < 1e-4), "held");
        // … at zero: the saw's bottom.
        assert_eq!((s.voices[0].acc, s.wave(0)), (0, 0), "reset");
        // Voice 3 off ($D418 bit 7) silences voice 3 unless it is filtered.
        let mut s = Sid::new(Model::Mos8580, PAL_HZ);
        s.write(14, 0x00);
        s.write(15, 0x20);
        s.write(20, 0xF0);
        s.write(18, 0x21);
        s.write(0x18, 0x8F);
        assert!(rms(&minus_idle(&render(&mut s, 4_800), Model::Mos8580, 0x8F)) < 1e-6);
    }

    /// `x` minus what the chip plays with no voice on at volume register `vol` (its mixer's DC step through the
    /// output stage): what the voices added.
    fn minus_idle(x: &[f32], model: Model, vol: u8) -> Vec<f32> {
        let mut idle = Sid::new(model, PAL_HZ);
        idle.write(0x18, vol);
        x.iter().zip(render(&mut idle, x.len())).map(|(a, b)| a - b).collect()
    }

    fn dbfs(x: &[f32]) -> f32 {
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        let ac: Vec<f32> = x.iter().map(|v| v - mean).collect();
        20.0 * rms(&ac).log10()
    }

    // REQ: ENG-11
    #[test]
    fn single_waveforms_play_at_the_reference_level() {
        // Measured from a reference emulator (reSIDfp, 48 kHz): full envelope, volume 15, unfiltered, RMS dBFS.
        for (model, wave, target) in [
            (Model::Mos6581, 0x20, -21.6),
            (Model::Mos6581, 0x40, -16.8),
            (Model::Mos6581, 0x10, -21.4),
            (Model::Mos8580, 0x20, -23.8),
            (Model::Mos8580, 0x40, -19.0),
        ] {
            let mut s = note(model, wave, 220.0);
            let x = render(&mut s, 24_000);
            let l = dbfs(&x[4_800..]);
            assert!((l - target).abs() < 1.5, "{model:?} {wave:#x}: {l} dBFS vs {target}");
        }
    }

    // REQ: ENG-11
    #[test]
    fn the_output_stage_blocks_dc_and_never_clips() {
        // Three narrow pulses (a large DC offset) in phase at full volume, unfiltered (`res_filter` false) or all
        // through a resonant low pass at the players' gain (the worst case for peaks).
        let pulses = |res_filter: bool, gain: f32| {
            let mut s = Sid::new(Model::Mos6581, PAL_HZ);
            for v in 0..3u8 {
                let b = 7 * v;
                s.write(b, 0x00);
                s.write(b + 1, 0x08);
                s.write(b + 2, 0x00);
                s.write(b + 3, 0x0E); // high for 1/8 of the cycle
                s.write(b + 5, 0x00);
                s.write(b + 6, 0xF0);
                s.write(b + 4, 0x41);
            }
            s.write(0x16, 0x20);
            s.write(0x17, if res_filter { 0xF7 } else { 0x00 });
            s.write(0x18, 0x1F);
            let mut x = vec![0.0; 96_000];
            let mut r = vec![0.0; 96_000];
            for (a, b) in x.chunks_mut(32).zip(r.chunks_mut(32)) {
                s.render(a, b, gain);
            }
            x
        };
        let x = pulses(false, 1.0);
        let tail = &x[48_000..];
        let mean = tail.iter().sum::<f32>() / tail.len() as f32;
        assert!(mean.abs() < 0.005, "DC {mean}");
        let x = pulses(true, crate::sid::PLAY_GAIN);
        let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak <= 1.0, "peak {peak}");
        assert!(x.iter().all(|v| v.is_finite()));
        // Small signals pass the limit unchanged; big ones never pass 1.
        assert_eq!(soft_clip(0.5), 0.5);
        assert!((soft_clip(-1.25) + 1.0).abs() < 1e-6 && soft_clip(9.0) == 1.0 && soft_clip(f32::NAN) == 0.0);
        assert!(soft_clip(0.9) > 0.85 && soft_clip(0.9) < 0.9);
    }

    // REQ: ENG-11
    #[test]
    fn muted_voices_are_silent_but_still_run() {
        let mut s = note(Model::Mos8580, 0x20, 440.0);
        s.mute = 1;
        let x = render(&mut s, 4_800);
        assert!(rms(&minus_idle(&x, Model::Mos8580, 0x0F)) < 1e-6);
        assert!(s.voices[0].acc != 0, "the oscillator runs on");
        s.mute = 2;
        assert!(rms(&render(&mut s, 4_800)) > 0.01);
    }

    // REQ: ENG-11
    #[test]
    fn saw_and_pulse_are_band_limited() {
        // At 2093 Hz (C7) a naive saw folds its harmonics back at −13 dB; the reference keeps them below −38 dB.
        for (wave, pw) in [(0x20, 0x08), (0x40, 0x08), (0x40, 0x03)] {
            let mut s = note(Model::Mos8580, wave, 2_093.0);
            s.write(3, pw);
            let x = render(&mut s, 24_000);
            let f0 = f32::from(s.reg16(0) as u16) * PAL_HZ / 16_777_216.0;
            let a = crate::testkit::aliasing_db(&x[4_000..], f0);
            assert!(a < -40.0, "wave {wave:#x} pw {pw:#x}: aliasing {a} dB");
        }
        // Hard sync (voice 1 at 1,500 Hz reset by voice 3 at 440 Hz): the resets are band-limited too.
        let mut s = note(Model::Mos8580, 0x20, 1_500.0);
        let f3 = (440.0 * 16_777_216.0 / PAL_HZ) as u16;
        s.write(14, f3 as u8);
        s.write(15, (f3 >> 8) as u8);
        s.write(4, 0x23);
        let x = render(&mut s, 24_000);
        let f0 = f32::from(f3) * PAL_HZ / 16_777_216.0;
        let a = crate::testkit::aliasing_db(&x[4_000..], f0);
        assert!(a < -35.0, "sync: aliasing {a} dB");
    }

    /// The low pass's response (dB) in 1/12-octave bands from 40 Hz (band centres, Hz): the same noise through the
    /// filter and not, power spectra summed over 4096-sample frames, band by band.
    fn lp_response(model: Model, fc: u16, res: u8) -> Vec<(f32, f32)> {
        let power = |routed: bool| {
            let mut s = note(model, 0x80, 3_800.0);
            s.write(0x15, (fc & 7) as u8);
            s.write(0x16, (fc >> 3) as u8);
            s.write(0x17, res << 4 | u8::from(routed));
            s.write(0x18, 0x1F);
            let x = render(&mut s, 4_800 + 4_096 * 10);
            let mut p = vec![0.0f32; 2_049];
            for frame in x[4_800..].as_chunks::<4_096>().0 {
                for (acc, m) in p.iter_mut().zip(crate::testkit::fft_magnitudes(frame)) {
                    *acc += m * m;
                }
            }
            p
        };
        let (y, x) = (power(true), power(false));
        let bin = crate::SAMPLE_RATE / 4_096.0;
        let mut out = Vec::new();
        let mut lo = 40.0f32;
        while lo < 20_000.0 {
            let hi = lo * 1.059_463_1;
            let ks = ((lo / bin) as usize)..((hi / bin) as usize).max((lo / bin) as usize + 1);
            let (sy, sx): (f32, f32) = ks.map(|k| (y[k], x[k])).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
            out.push(((lo * hi).sqrt(), 10.0 * (sy / sx).log10()));
            lo = hi;
        }
        out
    }

    /// The pass band (the mean over 40–100 Hz) and where the response first falls 6 dB below it.
    fn minus_6db(model: Model, fc: u16) -> f32 {
        let h = lp_response(model, fc, 0);
        let low: Vec<f32> = h.iter().filter(|b| b.0 <= 100.0).map(|b| b.1).collect();
        let pass = low.iter().sum::<f32>() / low.len() as f32;
        h.iter()
            .find(|b| b.0 > 100.0 && b.1 < pass - 6.0)
            .map_or(24_000.0, |b| b.0)
    }

    // REQ: ENG-11
    #[test]
    fn the_filter_cutoffs_follow_the_measured_curves() {
        // −6 dB points (Hz) of the reference (reSIDfp) measured with noise at 11-bit cutoffs, smoothed.
        let points: [(Model, u16, f32); 9] = [
            (Model::Mos6581, 0, 392.0),
            (Model::Mos6581, 512, 2_091.0),
            (Model::Mos6581, 768, 6_103.0),
            (Model::Mos6581, 1_024, 10_539.0),
            (Model::Mos8580, 0, 146.0),
            (Model::Mos8580, 256, 2_020.0),
            (Model::Mos8580, 512, 4_159.0),
            (Model::Mos8580, 1_024, 8_166.0),
            (Model::Mos8580, 1_536, 13_250.0),
        ];
        for (model, fc, want) in points {
            let got = minus_6db(model, fc);
            assert!(
                (got / want).log2().abs() < 0.32,
                "{model:?} FC {fc}: −6 dB at {got} Hz, reference {want}"
            );
        }
        // The 6581 passes everything from about $5A0 up.
        assert!(minus_6db(Model::Mos6581, 1_600) > 18_000.0);
    }

    // REQ: ENG-11
    #[test]
    fn the_resonance_peaks_like_the_measured_chips() {
        // The highest gain (dB over the pass band) at FC $200 (hi byte $40), resonance `res`.
        let peak = |model: Model, res: u8| {
            let h = lp_response(model, 512, res);
            let low: Vec<f32> = h.iter().filter(|b| b.0 <= 100.0).map(|b| b.1).collect();
            let pass = low.iter().sum::<f32>() / low.len() as f32;
            h.iter().map(|b| b.1).fold(f32::MIN, f32::max) - pass
        };
        // Reference: the 6581 overdamped at 0 and still flat at 8, +5..6 dB at 15; the 8580 +3..5 at 8, +7..8 at 15.
        let (a0, a8, a15) = (
            peak(Model::Mos6581, 0),
            peak(Model::Mos6581, 8),
            peak(Model::Mos6581, 15),
        );
        assert!(
            a0 < 0.5 && a8 < 1.0 && (3.0..9.0).contains(&a15),
            "6581: {a0} {a8} {a15}"
        );
        let (b0, b8, b15) = (
            peak(Model::Mos8580, 0),
            peak(Model::Mos8580, 8),
            peak(Model::Mos8580, 15),
        );
        assert!(
            b0 < 0.5 && (1.0..5.5).contains(&b8) && (5.0..10.0).contains(&b15),
            "8580: {b0} {b8} {b15}"
        );
    }

    /// Voice 1's envelope level after each `ms` ms block, for `blocks` blocks.
    fn env_trace(s: &mut Sid, ms: usize, blocks: usize) -> Vec<u8> {
        (0..blocks)
            .map(|_| {
                let n = ms * 48;
                let (mut a, mut b) = (vec![0.0; n], vec![0.0; n]);
                s.render(&mut a, &mut b, 1.0);
                s.voices[0].env
            })
            .collect()
    }

    // REQ: ENG-11
    #[test]
    fn the_release_falls_like_the_measured_chip() {
        // Release 9 from the top (gate off after attack 0, sustain 15). Reference (reSIDfp, peak envelope of a
        // triangle): −6 dB after ~96–150 ms, −20 dB after ~355–385 ms, −40 dB after ~760 ms. A plain exponential at
        // the data sheet's 750 ms has −6 dB near 190 ms; the chip falls in straight runs, fast at first.
        let mut s = note(Model::Mos6581, 0x10, 440.0);
        s.write(6, 0xF9);
        let _ = env_trace(&mut s, 10, 5);
        assert_eq!(s.voices[0].env, 255);
        s.write(4, 0x10);
        let e = env_trace(&mut s, 1, 1_000);
        let first_below = |db: f32| {
            let level = 255.0 * libm::powf(10.0, db / 20.0);
            e.iter().position(|&v| f32::from(v) < level).unwrap_or(9_999)
        };
        let (a, b, c) = (first_below(-6.0), first_below(-20.0), first_below(-40.0));
        assert!((100..=160).contains(&a), "−6 dB after {a} ms");
        assert!((330..=400).contains(&b), "−20 dB after {b} ms");
        assert!((650..=800).contains(&c), "−40 dB after {c} ms");
        assert!(e[999] == 0, "silent after a second");
    }

    // REQ: ENG-11
    #[test]
    fn a_rate_lowered_below_the_counter_delays_the_next_step() {
        // Attack 0 from a fresh counter: the top within ~2.5 ms (255 steps of 9 clocks).
        let mut s = note(Model::Mos8580, 0x10, 440.0);
        let e = env_trace(&mut s, 1, 4);
        assert_eq!(e[2], 255, "{e:?}");
        // The counter left at ~19,700 by release 15 (period 31,251): attack 0 (period 9) has to wait for it to wrap
        // at 0x8000, ~13 ms, before its first step (the ADSR delay bug).
        let mut s = note(Model::Mos8580, 0x10, 440.0);
        s.write(6, 0xFF);
        s.write(4, 0x10);
        let _ = env_trace(&mut s, 20, 1);
        s.write(4, 0x11);
        let e = env_trace(&mut s, 1, 20);
        assert_eq!(e[9], 0, "still waiting after 10 ms: {e:?}");
        assert_eq!(e[17], 255, "up after 18 ms: {e:?}");
    }

    // REQ: ENG-11
    #[test]
    fn volume_register_writes_are_heard() {
        // Voices silent, $D418 toggled 0/15 every two PAL frames (39 ms): the reference swings 0.417 p-p on the
        // 6581, 0.073 on the 8580 (gain 1, after its output stage).
        for (model, want) in [(Model::Mos6581, 0.417), (Model::Mos8580, 0.073)] {
            let mut s = Sid::new(model, PAL_HZ);
            let mut x = Vec::new();
            for i in 0..60 {
                s.write(0x18, if i % 2 == 1 { 0x0F } else { 0x00 });
                let (mut a, mut b) = (vec![0.0; 1_886], vec![0.0; 1_886]);
                s.render(&mut a, &mut b, 1.0);
                x.extend(a);
            }
            let tail = &x[20 * 1_886..];
            let pp = tail.iter().fold(f32::MIN, |m, &v| m.max(v)) - tail.iter().fold(f32::MAX, |m, &v| m.min(v));
            assert!((pp / want - 1.0).abs() < 0.2, "{model:?}: {pp} p-p, reference {want}");
        }
    }

    // REQ: ENG-11
    #[test]
    fn the_6581s_combined_waveforms_are_quiet() {
        // AC level (dB) of voice 1 at 220 Hz, relative to a saw, per model.
        let level = |model: Model, wave: u8| {
            let mut s = note(model, wave, 220.0);
            // (After the DC blocker has settled: a combined waveform is mostly a DC step.)
            let x = render(&mut s, 96_000);
            dbfs(&x[72_000..])
        };
        for model in [Model::Mos6581, Model::Mos8580] {
            let saw = level(model, 0x20);
            let (ts, tp, sp) = (
                level(model, 0x30) - saw,
                level(model, 0x50) - saw,
                level(model, 0x60) - saw,
            );
            if model == Model::Mos6581 {
                // Reference: −22, −6 and below −45 dB.
                assert!(
                    (-28.0..-16.0).contains(&ts) && (-10.0..-2.0).contains(&tp) && sp < -40.0,
                    "{ts} {tp} {sp}"
                );
            } else {
                assert!(ts > -6.0 && tp > -6.0 && sp > -6.0, "8580: {ts} {tp} {sp}");
            }
        }
    }
}

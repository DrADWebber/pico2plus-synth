// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The USB host's receive state machines (firmware/vendor/rp-pio-usb-host/src/rx_pio.rs, PLAN M8.18), modelled
//! cycle by cycle on the PC: the edge detector (8 cycles per bit) triggers the NRZI decoder, which samples D+.
//! The model runs the detector exactly as the PIO program is written, with the delays and the SE0 check from
//! `reply.rs`, and feeds it low-speed packets with jittered edges, as a keyboard's replies arrive through the hub.
//!
//! Pico-PIO-USB's detector (read D+, then D- a cycle later; trigger 3 cycles after a K→J edge) loses packets at
//! edge jitter a compliant receiver must take; ours (both lines at once; at low speed 4 cycles) doesn't.

#[path = "../../../firmware/vendor/rp-pio-usb-host/src/reply.rs"]
#[allow(dead_code)]
mod reply;

/// System clock (Hz) and the edge detector's clock at low speed (8 × 1.5 MHz).
const SYS_HZ: f64 = 192e6;
const DET_DIV: u64 = 16;
const BIT_NS: f64 = 1e9 / 1.5e6;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
    J,
    K,
    Se0,
}

/// The two pins as the PIO reads them (inverted), full-speed polarity: (D+, D-).
fn pins(l: Line) -> (u32, u32) {
    match l {
        Line::J => (0, 1),
        Line::K => (1, 0),
        Line::Se0 => (1, 1),
    }
}

/// Tiny deterministic PRNG (xorshift64*).
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in [-1, 1).
    fn sym(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xa001 } else { crc >> 1 };
        }
    }
    crc ^ 0xffff
}

/// SYNC, DATA0, payload, CRC16.
fn packet(payload: &[u8]) -> Vec<u8> {
    let c = crc16(payload);
    let mut p = vec![reply::SYNC, reply::PID_DATA0];
    p.extend_from_slice(payload);
    p.extend_from_slice(&c.to_le_bytes());
    p
}

/// The line, bit by bit: NRZI with bit stuffing, then an EOP of `se0_bits` bit times and idle J.
fn line(pkt: &[u8], se0_bits: f64) -> (Vec<Line>, f64) {
    let mut out = Vec::new();
    let (mut level, mut ones) = (Line::J, 0);
    let push = |bit: u8, level: &mut Line, out: &mut Vec<Line>| {
        if bit == 0 {
            *level = if *level == Line::J { Line::K } else { Line::J };
        }
        out.push(*level);
    };
    for &byte in pkt {
        for i in 0..8 {
            let bit = (byte >> i) & 1;
            push(bit, &mut level, &mut out);
            ones = if bit == 1 { ones + 1 } else { 0 };
            if ones == 6 {
                push(0, &mut level, &mut out);
                ones = 0;
            }
        }
    }
    (out, se0_bits)
}

/// Edges (time in ns, new level) of a packet starting at `start` ns, each edge moved by up to ±`jitter` ns and the
/// bit time scaled by `1 + clock_error`.
fn edges(bits: &[Line], se0_bits: f64, start: f64, jitter: f64, clock_error: f64, rng: &mut Rng) -> Vec<(f64, Line)> {
    let t_bit = BIT_NS * (1.0 + clock_error);
    let mut ev = vec![(f64::MIN, Line::J)];
    let mut prev = Line::J;
    let mut t = start;
    for &l in bits {
        if l != prev {
            ev.push((t + jitter * rng.sym(), l));
        }
        prev = l;
        t += t_bit;
    }
    ev.push((t + jitter * rng.sym(), Line::Se0));
    ev.push((t + se0_bits * t_bit + jitter * rng.sym(), Line::J));
    ev
}

/// Which edge detector to model.
#[derive(Clone, Copy)]
struct Detector {
    /// Pico-PIO-USB's SE0 check: `in pins, 1` (D+), then `jmp pin` (D-) one cycle later.
    one_pin_se0: bool,
    /// Delays of `mov isr, …` (pin_went_high) and `mov x, …` (pin_still_high).
    delays: (u16, u16),
}

const PICO: Detector = Detector {
    one_pin_se0: true,
    delays: (1, 1),
};
const FRUIT_JAM: Detector = Detector {
    one_pin_se0: false,
    delays: reply::det_delays(true),
};

#[derive(Clone, Copy)]
enum Op {
    IrqWaitEop,
    JmpPin(usize),
    IrqStart(u16),
    IrqTrigger(u16),
    MovXIsr(u16),
    JmpXEop,
    ClearIsr(u16),
    InPins,
    Jmp(usize),
}

/// Decode the packet whose edges are `ev` with the detector clock at `phase` (0..16 system clocks). Returns the
/// bytes the decoder pushed and whether the detector flagged an EOP.
fn receive(det: Detector, ev: &[(f64, Line)], phase: u64) -> (Vec<u8>, bool) {
    use Op::*;
    let (went, mov_x) = det.delays;
    // The program, as in rx_pio.rs (wrap from 9 to 3).
    let prog = [
        IrqWaitEop,
        JmpPin(1),
        IrqStart(1),
        IrqTrigger(1),
        JmpPin(12),
        JmpPin(12),
        JmpPin(12),
        JmpPin(12),
        JmpPin(12),
        JmpPin(12),
        MovXIsr(mov_x),
        JmpXEop,
        ClearIsr(went),
        IrqTrigger(0),
        InPins,
        JmpPin(10),
        Jmp(6),
    ];
    let ns_per_clk = 1e9 / SYS_HZ;
    let end_ns = ev.last().map_or(0.0, |e| e.0) + 3000.0;
    let (mut pc, mut delay, mut isr, mut x) = (1usize, 0u16, 0u32, 0u32);
    let (mut started, mut trigger, mut eop) = (false, false, false);
    // Decoder: program counter, X (last level was K), Y (ones left before a stuffed bit), delay, bits out.
    let (mut dpc, mut dx, mut dy) = (0u8, false, 0u8);
    let mut bits: Vec<u8> = Vec::new();
    let mut i_ev = 0usize;
    let mut hist = [(0u32, 1u32); 3]; // two-clock input synchroniser
    let mut clk = 0u64;
    while (clk as f64) * ns_per_clk < end_ns {
        let t = clk as f64 * ns_per_clk;
        while i_ev + 1 < ev.len() && ev[i_ev + 1].0 <= t {
            i_ev += 1;
        }
        hist = [hist[1], hist[2], pins(ev[i_ev].1)];
        let (dp, dm) = hist[0];
        if (clk + phase).is_multiple_of(DET_DIV) {
            if delay > 0 {
                delay -= 1;
            } else {
                let mut next = pc + 1;
                match prog[pc] {
                    IrqWaitEop => {
                        eop = true;
                        break;
                    }
                    JmpPin(to) => {
                        if dm != 0 {
                            next = to;
                        }
                    }
                    IrqStart(d) => {
                        started = true;
                        delay = d;
                    }
                    IrqTrigger(d) => {
                        trigger = true;
                        delay = d;
                    }
                    MovXIsr(d) => {
                        x = if det.one_pin_se0 { isr } else { reply::det_eop_x(isr) };
                        delay = d;
                    }
                    JmpXEop => {
                        // Pico: `jmp x-- eop` (X ≠ 0); ours: `jmp !x eop` (X = 0).
                        let take = if det.one_pin_se0 { x != 0 } else { x == 0 };
                        x = x.wrapping_sub(u32::from(det.one_pin_se0));
                        if take {
                            next = 0;
                        }
                    }
                    ClearIsr(d) => {
                        isr = if det.one_pin_se0 { 0 } else { u32::MAX };
                        delay = d;
                    }
                    InPins => {
                        isr = if det.one_pin_se0 {
                            dp
                        } else {
                            (isr << 2) | dp | (dm << 1)
                        };
                    }
                    Jmp(to) => next = to,
                }
                pc = if pc == 9 && next == 10 { 3 } else { next };
            }
        }
        // The decoder: one instruction per system clock (usb_nrzi_decoder).
        if started {
            match dpc {
                0 => {
                    dy = 6;
                    dpc = 1;
                }
                1 => {
                    if trigger {
                        trigger = false;
                        dpc = 2;
                    }
                }
                2 => dpc = if dy == 0 { 6 } else { 3 },
                3 => dpc = if dp != 0 { 7 } else { 4 },
                4 => dpc = if !dx { 8 } else { 5 },
                5 => {
                    bits.push(0);
                    dpc = 6;
                }
                6 => {
                    dx = !dx;
                    dpc = 0;
                }
                7 => dpc = if !dx { 5 } else { 8 },
                8 => {
                    bits.push(1);
                    dpc = 9;
                }
                _ => {
                    dy = dy.saturating_sub(1);
                    dpc = 1;
                }
            }
        }
        clk += 1;
    }
    let bytes = bits
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| c.iter().enumerate().fold(0u8, |a, (i, &b)| a | (b << i)))
        .collect();
    (bytes, eop)
}

/// The share of `n` keyboard-sized packets (random payloads) received wrong.
fn failure_rate(det: Detector, n: usize, jitter: f64, clock_error: f64, se0_bits: f64, seed: u64) -> f64 {
    let mut rng = Rng(seed);
    let mut bad = 0;
    for _ in 0..n {
        let payload: Vec<u8> = (0..8).map(|_| rng.next_u64() as u8).collect();
        let pkt = packet(&payload);
        let (bits, se0) = line(&pkt, se0_bits);
        let start = 200.0 + 100.0 * rng.sym();
        let ev = edges(&bits, se0, start, jitter, clock_error, &mut rng);
        let phase = rng.next_u64() % DET_DIV;
        let (got, eop) = receive(det, &ev, phase);
        if !(eop && got == pkt) {
            bad += 1;
        }
    }
    bad as f64 / n as f64
}

// REQ: UI-6
#[test]
fn detector_loops_stay_one_bit_and_low_speed_samples_mid_bit() {
    for ls in [false, true] {
        let (went, mov_x) = reply::det_delays(ls);
        assert_eq!(went + mov_x, 2, "ls {ls}: every loop must stay 8 cycles");
    }
    // Trigger `went + 2` cycles after the edge is seen (0–1 cycle after it happens): full speed as Pico-PIO-USB,
    // low speed in the middle of the bit.
    assert_eq!(reply::det_delays(false).0 + 2, 3);
    assert_eq!(reply::det_delays(true).0 + 2, 4);
}

// REQ: UI-6
#[test]
fn delay_field_is_replaced() {
    // `mov isr, !null [1]` → [2] and [0]; other bits untouched.
    assert_eq!(reply::with_delay(0xa1cb, 2), 0xa2cb);
    assert_eq!(reply::with_delay(0xa1cb, 0), 0xa0cb);
    assert_eq!(reply::with_delay(0x4002, 31), 0x5f02);
}

// REQ: UI-6
#[test]
fn eop_only_when_both_lines_are_low() {
    // Read inverted: J = D- high (0b10 with D+ as bit 0), K = 0b01, SE0 = 0b11, SE1 = 0b00.
    assert_eq!(reply::det_eop_x(0b11), 0);
    for pins in [0b00, 0b01, 0b10] {
        assert_ne!(reply::det_eop_x(pins), 0, "pins {pins:#04b}");
    }
}

// REQ: UI-6
#[test]
fn clean_low_speed_packets_decode_with_either_detector() {
    for det in [PICO, FRUIT_JAM] {
        assert_eq!(failure_rate(det, 200, 0.0, 0.0, 2.0, 1), 0.0);
    }
}

// REQ: UI-6
#[test]
fn jittered_low_speed_packets_decode() {
    // ±100 ns on every edge, so up to ±200 ns between two (a compliant low-speed receiver takes ±152 ns to the next
    // transition, ±200 ns for paired ones): Pico-PIO-USB's detector loses packets, ours ten times fewer.
    let pico = failure_rate(PICO, 400, 100.0, 0.0, 2.0, 7);
    let ours = failure_rate(FRUIT_JAM, 400, 100.0, 0.0, 2.0, 7);
    assert!(pico > 0.03, "Pico-PIO-USB's detector should fail here: {pico}");
    assert!(
        ours < 0.01 && ours * 10.0 < pico,
        "ours: {ours}, Pico-PIO-USB's: {pico}"
    );
}

// REQ: UI-6
#[test]
fn low_speed_clock_tolerance_and_short_eop() {
    // A low-speed device's clock may be 1.5 % off; an EOP may be as short as one bit time (670 ns) at the host.
    for clock_error in [-0.015, 0.015] {
        let r = failure_rate(FRUIT_JAM, 200, 40.0, clock_error, 2.0, 3);
        assert_eq!(r, 0.0, "clock error {clock_error}");
    }
    assert_eq!(failure_rate(FRUIT_JAM, 200, 40.0, 0.0, 1.05, 5), 0.0);
}

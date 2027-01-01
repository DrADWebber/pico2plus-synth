//! Pure rules for the receive path (Fruit Jam addition, fruitjam-synth 26 Nov 2026): what the first decoded bytes
//! of a reply say about it, and how long a receive may run with interrupts off.
//!
//! No hardware access and no dependencies, so the PC tests include this file directly
//! (fruitjam-synth `crates/synth-host/tests/usb_reply.rs`).
//!
//! Why: a reply whose EOP the edge detector misses used to be decoded until an absolute 1.5 ms limit (the idle line
//! decodes as an endless run of 1 bits), with interrupts off, and was then reported as `Babble`. A handshake is
//! complete once its PID byte is in (USB 2.0 §8.4.5: SYNC, PID, EOP), so it never needs the EOP to be classified;
//! a DATA packet can't be longer than the caller's buffer, so its window follows from the buffer's length.

/// The SYNC pattern as the NRZI decoder delivers it.
pub const SYNC: u8 = 0x80;
/// Handshake PIDs a device sends (USB 2.0 table 8-1; NYET is high-speed only).
pub const PID_ACK: u8 = 0xD2;
/// NAK: no data yet (an idle keyboard's usual answer).
pub const PID_NAK: u8 = 0x5A;
/// STALL: the endpoint is halted.
pub const PID_STALL: u8 = 0x1E;
/// DATA0.
pub const PID_DATA0: u8 = 0xC3;
/// DATA1.
pub const PID_DATA1: u8 = 0x4B;

/// What the bytes decoded so far say about a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Early {
    /// Fewer than two bytes, and the first (if any) is SYNC: wait for more.
    Undecided,
    /// SYNC + ACK/NAK/STALL: the packet is complete; only its EOP is still to come.
    Handshake,
    /// SYNC + DATA0/DATA1: payload and CRC16 follow, up to the EOP.
    Data,
    /// No SYNC first (a start caught late, or noise), or a PID no device sends in reply.
    Garbage,
}

/// Classifies a reply from the bytes decoded so far (`[SYNC, PID, ...]`).
#[inline(always)]
pub const fn classify(bytes: &[u8]) -> Early {
    if bytes.is_empty() {
        return Early::Undecided;
    }
    if bytes[0] != SYNC {
        return Early::Garbage;
    }
    if bytes.len() < 2 {
        return Early::Undecided;
    }
    match bytes[1] {
        PID_ACK | PID_NAK | PID_STALL => Early::Handshake,
        PID_DATA0 | PID_DATA1 => Early::Data,
        _ => Early::Garbage,
    }
}

/// Three times one bit time in ns (exact integers: 2000 at low speed, 1.5 Mb/s; 250 at full speed, 12 Mb/s).
#[inline(always)]
const fn bit_ns_x3(ls: bool) -> u32 {
    if ls { 2000 } else { 250 }
}

/// `bits` bit times in whole µs, rounded up.
#[inline(always)]
const fn bits_to_us(bits: u32, ls: bool) -> u32 {
    (bits * bit_ns_x3(ls)).div_ceil(3000)
}

/// Slack added to every receive window (µs): the decoder's latency, the timer's 1 µs steps, the hub's repeater delay.
pub const RX_SLACK_US: u32 = 10;

/// The longest a reply that fits in `max_bytes` (SYNC, PID, payload, CRC16) can take from its start to the end of its
/// EOP, in µs: worst-case bit stuffing (one extra bit per six), the EOP (2 bits of SE0, 1 of J), plus [`RX_SLACK_US`].
/// A receive still running after this has missed its EOP: the caller ends it (Babble) instead of decoding the idle line.
#[inline(always)]
pub const fn packet_window_us(max_bytes: usize, ls: bool) -> u32 {
    let max_bytes: u32 = if max_bytes > 1024 { 1024 } else { max_bytes as u32 };
    let bits = (max_bytes * 8 * 7).div_ceil(6) + 3;
    bits_to_us(bits, ls) + RX_SLACK_US
}

/// How long after a handshake's PID byte arrives the receive waits for its EOP before returning the handshake anyway
/// (µs): the EOP itself (3 bit times) and 3 more bits of margin, so the line is idle again when we return (the next
/// packet, ours, must not collide with the end of this one).
#[inline(always)]
pub const fn handshake_guard_us(ls: bool) -> u32 {
    bits_to_us(6, ls)
}

/// The edge detector's two adjustable delays, `(went_high, mov_x)`: the delay of `mov isr, !null` (the decoder is
/// triggered `went_high + 2` detector cycles after a K→J edge is seen) and of `mov x, !isr` in the same loop. They
/// always add up to 2, so each loop of the program stays 8 cycles (one bit). Full speed keeps Pico-PIO-USB's 1 + 1
/// (trigger 3 cycles after the edge); the low-speed rate triggers 4 cycles after it (Fruit Jam change, 27 Nov 2026):
/// the edge is seen 0–1 cycle late, so the decoder samples 4–5 of 8 into the bit, which leaves about as much room
/// for an early next edge as for a late one.
#[inline(always)]
pub const fn det_delays(ls_rate: bool) -> (u16, u16) {
    if ls_rate { (2, 0) } else { (1, 1) }
}

/// `instr` (a PIO instruction without side-set) with its delay field (bits 12:8) set to `delay` (0..=31).
#[inline(always)]
pub const fn with_delay(instr: u16, delay: u16) -> u16 {
    (instr & !(0x1f << 8)) | ((delay & 0x1f) << 8)
}

/// What the edge detector's `in pins, 2` into an ISR of ones followed by `mov x, !isr` leaves in X for the two line
/// levels `pins` (bit 0 = the lower GPIO, both read inverted): zero, which ends the packet, only for SE0 (both
/// lines low, read as `0b11`).
#[inline(always)]
pub const fn det_eop_x(pins: u32) -> u32 {
    !((u32::MAX << 2) | (pins & 0b11))
}

/// The longest run of quick retries [`next_poll_us`] allows before falling back to the endpoint's interval.
pub const MAX_QUICK_RETRIES: u8 = 3;

/// When to poll an interrupt IN endpoint again, in µs from the start of this poll: after the endpoint's
/// `interval_us`, or after one frame if this poll's reply was garbled (bad CRC, cut off, Babble, or no reply), at
/// most [`MAX_QUICK_RETRIES`] times in a row (`quick_so_far` counts them). A device keeps a report it didn't get an
/// ACK for, but a keyboard may replace it when a key changes: a press garbled through the hub and retried a whole
/// interval (8 ms) later could already have been released (Fruit Jam change, 27 Nov 2026).
#[inline(always)]
pub const fn next_poll_us(interval_us: u32, garbled: bool, quick_so_far: u8) -> u32 {
    if garbled && quick_so_far < MAX_QUICK_RETRIES && interval_us > 1000 {
        1000
    } else {
        interval_us
    }
}

/// Why a receive ended (for the counters in `rx_stats`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The edge detector flagged the EOP.
    EopPio,
    /// Software saw SE0 on the pins (the detector didn't flag it).
    EopSoftware,
    /// A handshake, returned [`handshake_guard_us`] after its PID without a detected EOP.
    HandshakeGuard,
    /// Bytes stopped arriving without an EOP.
    Drained,
    /// More bytes than the buffer holds, or longer than [`packet_window_us`]: reported as Babble.
    Overflow,
}

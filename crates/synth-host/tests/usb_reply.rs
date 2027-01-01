// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The USB host's receive rules (firmware/vendor/rp-pio-usb-host/src/reply.rs, PLAN M8.18): pure code, included
//! here so it is tested on the PC. The firmware's crate builds only for the RP2350.

#[path = "../../../firmware/vendor/rp-pio-usb-host/src/reply.rs"]
#[allow(dead_code)]
mod reply;

use reply::{Early, classify, handshake_guard_us, packet_window_us};

// REQ: UI-6
#[test]
fn handshakes_are_complete_after_sync_and_pid() {
    for pid in [reply::PID_ACK, reply::PID_NAK, reply::PID_STALL] {
        assert_eq!(classify(&[0x80, pid]), Early::Handshake, "pid {pid:#04x}");
        // Whatever the decoder made of the idle line after a missed EOP doesn't change that.
        assert_eq!(
            classify(&[0x80, pid, 0xff, 0xff, 0x7f]),
            Early::Handshake,
            "pid {pid:#04x}"
        );
    }
}

// REQ: UI-6
#[test]
fn data_pids_wait_for_their_payload() {
    assert_eq!(classify(&[0x80, reply::PID_DATA0]), Early::Data);
    assert_eq!(classify(&[0x80, reply::PID_DATA1, 0, 0, 4]), Early::Data);
}

// REQ: UI-6
#[test]
fn too_few_bytes_are_undecided_and_no_sync_is_garbage() {
    assert_eq!(classify(&[]), Early::Undecided);
    assert_eq!(classify(&[0x80]), Early::Undecided);
    // A start caught late decodes from the middle of SYNC or PID.
    assert_eq!(classify(&[0xc0]), Early::Garbage);
    assert_eq!(classify(&[0x40, reply::PID_NAK]), Early::Garbage);
    // PIDs a device never sends in reply (host tokens, PRE, SOF) and broken check nibbles.
    for pid in [0x69, 0xe1, 0x2d, 0xa5, 0x3c, 0x5b, 0x00, 0xff] {
        assert_eq!(classify(&[0x80, pid]), Early::Garbage, "pid {pid:#04x}");
    }
}

// REQ: UI-6
#[test]
fn receive_window_covers_the_longest_packet_that_fits() {
    // A boot keyboard report: 8 bytes of payload, 12 on the wire. At low speed (2/3 µs a bit), with every seventh
    // bit a stuffed one and the EOP: ceil(12 * 8 * 7 / 6) + 3 = 115 bits = 76.7 µs, so 77 + 10 slack.
    assert_eq!(packet_window_us(12, true), 87);
    // The same at full speed (1/12 µs a bit): 115 bits = 9.6 µs → 10 + 10.
    assert_eq!(packet_window_us(12, false), 20);
    // The largest buffer (64-byte payload): 638 bits at low speed = 425.3 µs → 426 + 10. Far below the old 1.5 ms.
    assert_eq!(packet_window_us(68, true), 436);
    // Never less than the packet itself, whatever its size.
    for n in 2..=68usize {
        let bits = u32::try_from(n * 8).unwrap();
        let ls_us = f64::from(bits) * 2.0 / 3.0;
        assert!(f64::from(packet_window_us(n, true)) >= ls_us + 10.0, "{n} bytes");
        assert!(packet_window_us(n, true) <= packet_window_us(n + 1, true));
    }
}

// REQ: UI-6
#[test]
fn handshake_guard_is_a_few_microseconds() {
    // Six bit times: the EOP (3) and as many again. Low speed 4 µs; full speed 0.5 µs, rounded up to 1.
    assert_eq!(handshake_guard_us(true), 4);
    assert_eq!(handshake_guard_us(false), 1);
}

// REQ: UI-6
#[test]
fn huge_buffers_are_capped() {
    // No overflow in the arithmetic: the window stops growing at 1024 bytes.
    assert_eq!(packet_window_us(usize::MAX, true), packet_window_us(1024, true));
    assert!(packet_window_us(1024, true) < 10_000);
}

// REQ: UI-6
#[test]
fn garbled_interrupt_replies_are_polled_again_next_frame() {
    use reply::{MAX_QUICK_RETRIES, next_poll_us};
    // A good reply, NAK or stall: the endpoint's interval (the keyboard's 8 ms).
    assert_eq!(next_poll_us(8000, false, 0), 8000);
    // A garbled one: the next frame, a few times in a row, then the interval again (a babbling device).
    for q in 0..MAX_QUICK_RETRIES {
        assert_eq!(next_poll_us(8000, true, q), 1000, "retry {q}");
    }
    assert_eq!(next_poll_us(8000, true, MAX_QUICK_RETRIES), 8000);
    // Never slower than the interval itself.
    assert_eq!(next_poll_us(1000, true, 0), 1000);
}

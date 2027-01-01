// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB-MIDI 1.0 event packets (SPEC §8.1, REQ MID-1): 4 bytes, cable number and Code Index Number (CIN) in the
//! first, then up to 3 MIDI bytes. The firmware unpacks each packet here and feeds the bytes to `MidiParser`.

/// The MIDI bytes carried by one 4-byte USB-MIDI event packet (empty for reserved CINs). Any cable is accepted.
pub fn packet_bytes(packet: &[u8; 4]) -> &[u8] {
    let len = match packet[0] & 0x0F {
        // Reserved (misc, cable events): nothing to pass on.
        0x0 | 0x1 => 0,
        // Two-byte system common; SysEx ending with two bytes; program change; channel pressure.
        0x2 | 0x6 | 0xC | 0xD => 2,
        // Single-byte system common or SysEx ending with one byte; single byte (real-time).
        0x5 | 0xF => 1,
        // Three-byte system common; SysEx start/continue or ending with three bytes; the other channel messages.
        _ => 3,
    };
    &packet[1..1 + len]
}

/// All event packets in a USB transfer (`data.len()` is a multiple of 4; a trailing partial packet is ignored).
pub fn packets(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.as_chunks::<4>().0.iter().map(packet_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::parser::{MidiMessage, MidiParser};

    // REQ: MID-1
    #[test]
    fn channel_and_system_packets_give_their_bytes() {
        assert_eq!(packet_bytes(&[0x09, 0x90, 60, 100]), &[0x90, 60, 100]); // note on
        assert_eq!(packet_bytes(&[0x0B, 0xB3, 7, 99]), &[0xB3, 7, 99]); // CC
        assert_eq!(packet_bytes(&[0x0C, 0xC0, 5, 0]), &[0xC0, 5]); // program change: 2 bytes
        assert_eq!(packet_bytes(&[0x0D, 0xD0, 64, 0]), &[0xD0, 64]); // channel pressure
        assert_eq!(packet_bytes(&[0x0E, 0xE0, 0, 64]), &[0xE0, 0, 64]); // pitch bend
        assert_eq!(packet_bytes(&[0x0F, 0xF8, 0, 0]), &[0xF8]); // clock
        assert_eq!(packet_bytes(&[0x02, 0xF3, 2, 0]), &[0xF3, 2]); // song select
        assert_eq!(packet_bytes(&[0x03, 0xF2, 1, 2]), &[0xF2, 1, 2]); // song position
        assert_eq!(packet_bytes(&[0x00, 0x90, 60, 100]), &[] as &[u8]); // reserved
        assert_eq!(packet_bytes(&[0x19, 0x90, 60, 100]), &[0x90, 60, 100]); // cable 1
    }

    // REQ: MID-1
    #[test]
    fn a_transfer_feeds_the_parser_including_sysex() {
        // Note on, then a 5-byte SysEx (F0 7D 01 02 F7: start packet, end-with-2 packet), then a clock.
        let usb = [
            0x09, 0x90, 60, 100, //
            0x04, 0xF0, 0x7D, 0x01, //
            0x06, 0x02, 0xF7, 0x00, //
            0x0F, 0xF8, 0x00, 0x00, //
            0x09, 0x90, // partial packet: ignored
        ];
        let mut parser = MidiParser::new();
        let mut sysex = Vec::new();
        let mut got = Vec::new();
        for &b in packets(&usb).flatten() {
            if let Some(m) = parser.push(b) {
                if let MidiMessage::SysEx { .. } = m {
                    // Valid until the next byte is pushed.
                    sysex = parser.sysex_data().to_vec();
                }
                got.push(m);
            }
        }
        assert_eq!(
            got,
            [
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100
                },
                MidiMessage::SysEx { len: 3 },
                MidiMessage::Clock
            ]
        );
        assert_eq!(sysex, [0x7D, 0x01, 0x02]);
    }
}

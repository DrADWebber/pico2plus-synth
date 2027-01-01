// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MIDI byte-stream parser (TASK 002).
//!
//! Turns a stream of MIDI 1.0 bytes into `MidiMessage`s with running status,
//! real-time byte interleaving, and SysEx buffering.

/// Channel messages with their data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiMessage {
    NoteOff { channel: u8, note: u8, velocity: u8 },
    NoteOn { channel: u8, note: u8, velocity: u8 },
    PolyAftertouch { channel: u8, note: u8, value: u8 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    ProgramChange { channel: u8, program: u8 },
    ChannelAftertouch { channel: u8, value: u8 },
    PitchBend { channel: u8, value: i16 },
    SysEx { len: usize },
    MtcQuarterFrame(u8),
    SongPosition(u16),
    SongSelect(u8),
    TuneRequest,
    Clock,
    Start,
    Continue,
    Stop,
    ActiveSensing,
    Reset,
}

/// Maximum SysEx data buffer (data bytes only; status bytes excluded).
/// Large enough for a packed multi dump (2040 bytes → 2332 packed, plus header and checksum; SPEC §8.5).
pub const SYSEX_MAX: usize = 2400;

/// State machine for parsing a MIDI byte stream.
pub struct MidiParser {
    sysex: [u8; SYSEX_MAX],
    sysex_len: usize,
    sysex_ready: usize,
    sysex_overflows: u32,
    /// Whether the current SysEx has overflowed (0xF7 will be ignored).
    sysex_overflowed: bool,
    /// Status byte of the current running status or incomplete message.
    /// 0 = no running status.
    /// 0x80..=0xEF = channel message (running status).
    /// 0xF1/0xF2/0xF3 = system common waiting for data.
    status: u8,
    /// For system-common messages waiting for data bytes: number still needed.
    /// -1 means "not waiting".
    data_remaining: i8,
    /// Buffered first data byte for 2-data-byte channel messages.
    first_data: u8,
    /// Song-position first data byte (collected while waiting for second).
    sp_first: u8,
}

impl MidiParser {
    /// Create a parser with no running status and an empty SysEx buffer.
    pub const fn new() -> Self {
        MidiParser {
            sysex: [0u8; SYSEX_MAX],
            sysex_len: 0,
            sysex_ready: 0,
            sysex_overflows: 0,
            sysex_overflowed: false,
            status: 0,
            data_remaining: -1,
            first_data: 0,
            sp_first: 0,
        }
    }

    /// Push one byte. Returns a completed message, or `None`.
    pub fn push(&mut self, byte: u8) -> Option<MidiMessage> {
        // A completed SysEx is readable only until the next byte arrives.
        self.sysex_ready = 0;

        // Real-time bytes: always returned immediately, never disturb state.
        match byte {
            0xF8 => return Some(MidiMessage::Clock),
            0xFA => return Some(MidiMessage::Start),
            0xFB => return Some(MidiMessage::Continue),
            0xFC => return Some(MidiMessage::Stop),
            0xFE => return Some(MidiMessage::ActiveSensing),
            0xFF => return Some(MidiMessage::Reset),
            _ => {}
        }

        // Undefined real-time bytes: ignore.
        if byte == 0xF9 || byte == 0xFD {
            return None;
        }

        // Status byte (high bit set).
        if byte >= 0x80 {
            // If we were collecting SysEx and this is not 0xF7, drop it.
            if self.status == 0xF0 && byte != 0xF7 {
                if !self.sysex_overflowed {
                    self.sysex_overflows += 1;
                }
                self.sysex_overflowed = false;
                self.status = 0;
                self.data_remaining = -1;
            }

            // 0xF7 during a SysEx: end it and return.
            if byte == 0xF7 && self.status == 0xF0 {
                let returned = !self.sysex_overflowed;
                let len = self.sysex_len;
                self.sysex_len = 0;
                self.sysex_overflowed = false;
                self.status = 0;
                self.data_remaining = -1;
                if returned {
                    self.sysex_ready = len;
                    return Some(MidiMessage::SysEx { len });
                }
                return None;
            }

            // System common / undefined: cancel running status.
            if (0xF1..=0xF7).contains(&byte) {
                self.status = 0;
                self.data_remaining = -1;
            }

            // 0xF4/0xF5: undefined, ignore entirely.
            if byte == 0xF4 || byte == 0xF5 {
                return None;
            }

            // MTC quarter frame (0xF1): 1 data byte follows.
            if byte == 0xF1 {
                self.status = byte;
                self.data_remaining = 1;
                return None;
            }
            // Song position (0xF2): 2 data bytes follow.
            if byte == 0xF2 {
                self.status = byte;
                self.data_remaining = 2;
                return None;
            }
            // Song select (0xF3): 1 data byte follows.
            if byte == 0xF3 {
                self.status = byte;
                self.data_remaining = 1;
                return None;
            }
            // Tuning request (0xF6): 0 data bytes.
            if byte == 0xF6 {
                return Some(MidiMessage::TuneRequest);
            }

            // SysEx start (0xF0): begin collecting data.
            if byte == 0xF0 {
                self.status = 0xF0;
                self.data_remaining = -1;
                self.sysex_len = 0;
                return None;
            }

            // Channel message (0x80–0xEF): set running status.
            if byte <= 0xEF {
                self.status = byte;
                self.data_remaining = -2; // sentinel: fresh 2-byte message
                return None;
            }
        }

        // --- Data byte (byte < 0x80) ---

        // Collecting SysEx data.
        if self.status == 0xF0 {
            if self.sysex_len < SYSEX_MAX {
                self.sysex[self.sysex_len] = byte;
                self.sysex_len += 1;
            } else if !self.sysex_overflowed {
                // First byte past the limit: mark overflow.
                self.sysex_overflows += 1;
                self.sysex_overflowed = true;
            }
            return None;
        }

        // No running status and not waiting for system-common data: ignore.
        if self.status == 0 {
            return None;
        }

        // MTC quarter frame data.
        if self.status == 0xF1 {
            self.data_remaining -= 1;
            if self.data_remaining == 0 {
                self.status = 0;
                self.data_remaining = -1;
                return Some(MidiMessage::MtcQuarterFrame(byte));
            }
            return None;
        }

        // Song select data.
        if self.status == 0xF3 {
            self.data_remaining -= 1;
            if self.data_remaining == 0 {
                self.status = 0;
                self.data_remaining = -1;
                return Some(MidiMessage::SongSelect(byte));
            }
            return None;
        }

        // Song position data (2-byte big-endian).
        if self.status == 0xF2 {
            self.data_remaining -= 1;
            if self.data_remaining == 0 {
                let pos = ((byte as u16) << 7) | (self.sp_first as u16); // LSB first, then MSB
                self.status = 0;
                self.data_remaining = -1;
                return Some(MidiMessage::SongPosition(pos));
            }
            self.sp_first = byte;
            return None;
        }

        // --- Channel message data byte ---
        let channel = self.status & 0x0F;
        let msg_type = self.status & 0xF0;

        match msg_type {
            // 2-data-byte messages
            0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => {
                if self.data_remaining == -2 {
                    // First data byte: buffer it, mark "need 1 more".
                    self.first_data = byte;
                    self.data_remaining = 1;
                    return None;
                }
                // Second (last) data byte: complete the message.
                // Running status is PRESERVED for 2-byte messages.
                let second = byte;
                let note_or_ctrl = self.first_data;
                self.data_remaining = -2; // reset to "fresh"
                match msg_type {
                    0x80 => Some(MidiMessage::NoteOff {
                        channel,
                        note: note_or_ctrl,
                        velocity: second,
                    }),
                    0x90 => {
                        // Note on with velocity 0 → NoteOff.
                        if second == 0 {
                            Some(MidiMessage::NoteOff {
                                channel,
                                note: note_or_ctrl,
                                velocity: 0,
                            })
                        } else {
                            Some(MidiMessage::NoteOn {
                                channel,
                                note: note_or_ctrl,
                                velocity: second,
                            })
                        }
                    }
                    0xA0 => Some(MidiMessage::PolyAftertouch {
                        channel,
                        note: note_or_ctrl,
                        value: second,
                    }),
                    0xB0 => Some(MidiMessage::ControlChange {
                        channel,
                        controller: note_or_ctrl,
                        value: second,
                    }),
                    0xE0 => Some(MidiMessage::PitchBend {
                        channel,
                        value: (((second as i16) << 7) | (self.first_data as i16)) - 8192, // LSB first, then MSB
                    }),
                    _ => None,
                }
            }
            // 1-data-byte messages
            0xC0 | 0xD0 => {
                // Running status is kept: more data bytes are more messages of the same type.
                match msg_type {
                    0xC0 => Some(MidiMessage::ProgramChange { channel, program: byte }),
                    0xD0 => Some(MidiMessage::ChannelAftertouch { channel, value: byte }),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Raw data of the last completed SysEx message.
    pub fn sysex_data(&self) -> &[u8] {
        &self.sysex[..self.sysex_ready]
    }

    /// Number of SysEx overflows encountered so far.
    pub fn sysex_overflows(&self) -> u32 {
        self.sysex_overflows
    }
}

impl Default for MidiParser {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: feed bytes to a new parser and collect all returned messages.
    fn parse_all(bytes: &[u8]) -> Vec<MidiMessage> {
        let mut p = MidiParser::new();
        let mut msgs = Vec::new();
        for &b in bytes {
            if let Some(m) = p.push(b) {
                msgs.push(m);
            }
        }
        msgs
    }

    // REQ: MID-3, MID-4
    #[test]
    fn note_on_and_off() {
        let msgs = parse_all(&[0x90, 0x3C, 0x64, 0x80, 0x3C, 0x40]);
        assert_eq!(
            msgs,
            vec![
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100,
                },
                MidiMessage::NoteOff {
                    channel: 0,
                    note: 60,
                    velocity: 64,
                },
            ]
        );
    }

    // REQ: MID-3, MID-4
    #[test]
    fn note_on_velocity_zero_is_note_off() {
        let msgs = parse_all(&[0x90, 0x3C, 0x00]);
        assert_eq!(
            msgs,
            vec![MidiMessage::NoteOff {
                channel: 0,
                note: 60,
                velocity: 0,
            }]
        );
    }

    // REQ: MID-4
    #[test]
    fn all_channel_message_types_and_channels() {
        let mut p = MidiParser::new();

        // Channel 0: note off
        assert_eq!(p.push(0x80), None);
        assert_eq!(p.push(0x3C), None);
        assert_eq!(
            p.push(0x00),
            Some(MidiMessage::NoteOff {
                channel: 0,
                note: 60,
                velocity: 0,
            })
        );

        // Channel 15: note on
        assert_eq!(p.push(0x9F), None);
        assert_eq!(p.push(0x40), None);
        assert_eq!(
            p.push(0x7F),
            Some(MidiMessage::NoteOn {
                channel: 15,
                note: 64,
                velocity: 127,
            })
        );

        // Channel 0: poly aftertouch
        assert_eq!(p.push(0xA0), None);
        assert_eq!(p.push(0x3C), None);
        assert_eq!(
            p.push(0x64),
            Some(MidiMessage::PolyAftertouch {
                channel: 0,
                note: 60,
                value: 100,
            })
        );

        // Channel 15: CC
        assert_eq!(p.push(0xBF), None);
        assert_eq!(p.push(0x01), None);
        assert_eq!(
            p.push(0x40),
            Some(MidiMessage::ControlChange {
                channel: 15,
                controller: 1,
                value: 64,
            })
        );

        // Channel 0: program change
        assert_eq!(p.push(0xC0), None);
        assert_eq!(
            p.push(0x05),
            Some(MidiMessage::ProgramChange { channel: 0, program: 5 })
        );

        // Channel 15: channel aftertouch
        assert_eq!(p.push(0xDF), None);
        assert_eq!(
            p.push(0x7F),
            Some(MidiMessage::ChannelAftertouch {
                channel: 15,
                value: 127,
            })
        );

        // Channel 7: pitch bend (centre = LSB 0x00, MSB 0x40 → value 0)
        assert_eq!(p.push(0xE7), None);
        assert_eq!(p.push(0x00), None);
        assert_eq!(p.push(0x40), Some(MidiMessage::PitchBend { channel: 7, value: 0 }));
    }

    // REQ: MID-4
    #[test]
    fn pitch_bend_range() {
        let msgs = parse_all(&[0xE0, 0x00, 0x00]);
        assert_eq!(
            msgs,
            vec![MidiMessage::PitchBend {
                channel: 0,
                value: -8192,
            }]
        );

        // Centre: LSB 0x00 first, then MSB 0x40 → raw 8192 → 0
        let msgs = parse_all(&[0xE0, 0x00, 0x40]);
        assert_eq!(msgs, vec![MidiMessage::PitchBend { channel: 0, value: 0 }]);

        let msgs = parse_all(&[0xE0, 0x7F, 0x7F]);
        assert_eq!(
            msgs,
            vec![MidiMessage::PitchBend {
                channel: 0,
                value: 8191,
            }]
        );
    }

    // REQ: MID-3
    #[test]
    fn running_status() {
        // 90 3C 64  → NoteOn ch0, note 60, vel 100
        // 3E 64     → running status: NoteOn ch0, note 62, vel 100
        // 80 40 00  → NoteOff ch0, note 64, vel 0
        let msgs = parse_all(&[0x90, 0x3C, 0x64, 0x3E, 0x64, 0x80, 0x40, 0x00]);
        assert_eq!(
            msgs,
            vec![
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100,
                },
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 62,
                    velocity: 100,
                },
                MidiMessage::NoteOff {
                    channel: 0,
                    note: 64,
                    velocity: 0,
                },
            ]
        );
    }

    // REQ: MID-3
    #[test]
    fn realtime_inside_a_message() {
        // 90 3C F8 64 → Clock, then NoteOn ch0 note 60 vel 100
        let msgs = parse_all(&[0x90, 0x3C, 0xF8, 0x64]);
        assert_eq!(
            msgs,
            vec![
                MidiMessage::Clock,
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100,
                },
            ]
        );
    }

    // REQ: MID-3
    #[test]
    fn realtime_inside_sysex() {
        let bytes: Vec<u8> = vec![0xF0, 0x01, 0x02, 0xFA, 0x03, 0x04, 0xF7];
        let msgs = parse_all(&bytes);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0], MidiMessage::Start);
        assert_eq!(msgs[1], MidiMessage::SysEx { len: 4 });
    }

    // REQ: MID-3
    #[test]
    fn sysex_collects_data() {
        let bytes: Vec<u8> = vec![0xF0, 0x01, 0x02, 0x03, 0xF7];
        let msgs = parse_all(&bytes);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0], MidiMessage::SysEx { len: 3 });
    }

    // REQ: MID-3
    #[test]
    fn sysex_overflow_is_dropped_and_counted() {
        let mut p = MidiParser::new();
        // 0xF0 starts SysEx
        assert_eq!(p.push(0xF0), None);
        // Fill up to SYSEX_MAX bytes
        for i in 0..SYSEX_MAX {
            assert_eq!(p.push((i & 0x7F) as u8), None);
        }
        // 513th byte overflows
        assert_eq!(p.push(0x01), None);
        assert_eq!(p.sysex_overflows(), 1);
        // 0xF7 should not return a SysEx (overflowed)
        assert_eq!(p.push(0xF7), None);
        // Next note should parse fine (no running status after overflow)
        assert_eq!(p.push(0x90), None);
        assert_eq!(p.push(0x3C), None);
        assert_eq!(
            p.push(0x64),
            Some(MidiMessage::NoteOn {
                channel: 0,
                note: 60,
                velocity: 100,
            })
        );
    }

    // REQ: MID-3
    #[test]
    fn status_byte_ends_sysex() {
        let mut p = MidiParser::new();
        assert_eq!(p.push(0xF0), None);
        assert_eq!(p.push(0x01), None);
        assert_eq!(p.push(0x02), None);
        // Non-F7 status byte: ends SysEx without returning, counts overflow
        assert_eq!(p.push(0x90), None);
        assert_eq!(p.sysex_overflows(), 1);
        // Now parsing a NoteOn via running status
        assert_eq!(p.push(0x3C), None);
        assert_eq!(
            p.push(0x64),
            Some(MidiMessage::NoteOn {
                channel: 0,
                note: 60,
                velocity: 100,
            })
        );
    }

    // REQ: MID-3
    #[test]
    fn system_common_cancels_running_status() {
        // NoteOn ch0, then song position, then data byte that would be running status
        let msgs = parse_all(&[0x90, 0x3C, 0x64, 0xF2, 0x00, 0x00, 0x40]);
        assert_eq!(
            msgs,
            vec![
                MidiMessage::NoteOn {
                    channel: 0,
                    note: 60,
                    velocity: 100,
                },
                MidiMessage::SongPosition(0),
            ]
        );
        // 0x40 has no running status, so it's ignored
        assert_eq!(msgs.len(), 2);
    }

    // REQ: MID-3
    #[test]
    fn stray_data_bytes_are_ignored() {
        let msgs = parse_all(&[0x3C, 0x64, 0x90, 0x3C, 0x64]);
        assert_eq!(
            msgs,
            vec![MidiMessage::NoteOn {
                channel: 0,
                note: 60,
                velocity: 100,
            }]
        );
    }

    // REQ: MID-3
    #[test]
    fn random_bytes_never_panic() {
        let mut p = MidiParser::new();
        let mut seed = 1u32;
        for _ in 0..1_000_000 {
            // xorshift32
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let byte = (seed & 0xFF) as u8;
            if let Some(m) = p.push(byte) {
                // (channel, data values) of every message that has them: channel ≤ 15, data ≤ 127.
                let (channel, data): (Option<u8>, [u8; 2]) = match m {
                    MidiMessage::NoteOff {
                        channel,
                        note,
                        velocity,
                    }
                    | MidiMessage::NoteOn {
                        channel,
                        note,
                        velocity,
                    } => (Some(channel), [note, velocity]),
                    MidiMessage::PolyAftertouch { channel, note, value } => (Some(channel), [note, value]),
                    MidiMessage::ControlChange {
                        channel,
                        controller,
                        value,
                    } => (Some(channel), [controller, value]),
                    MidiMessage::ProgramChange { channel, program } => (Some(channel), [program, 0]),
                    MidiMessage::ChannelAftertouch { channel, value } => (Some(channel), [value, 0]),
                    MidiMessage::PitchBend { channel, value } => {
                        assert!((-8192..=8191).contains(&value), "pitch bend {value}");
                        (Some(channel), [0, 0])
                    }
                    MidiMessage::SysEx { len } => {
                        assert!(len <= SYSEX_MAX && p.sysex_data().iter().all(|&b| b <= 127));
                        (None, [0, 0])
                    }
                    MidiMessage::MtcQuarterFrame(v) | MidiMessage::SongSelect(v) => (None, [v, 0]),
                    MidiMessage::SongPosition(pos) => {
                        assert!(pos < 1 << 14, "song position {pos}");
                        (None, [0, 0])
                    }
                    _ => (None, [0, 0]),
                };
                if let Some(ch) = channel {
                    assert!(ch <= 15, "channel {ch} > 15");
                }
                assert!(data.iter().all(|&d| d <= 127), "data {data:?} in {m:?}");
            }
        }
    }

    // REQ: MID-4
    #[test]
    fn pitch_bend_is_lsb_first() {
        // LSB 0x01, MSB 0x40 → raw 8193 → +1; LSB 0x7F, MSB 0x3F → raw 8191 → −1
        assert_eq!(
            parse_all(&[0xE0, 0x01, 0x40]),
            vec![MidiMessage::PitchBend { channel: 0, value: 1 }]
        );
        assert_eq!(
            parse_all(&[0xE0, 0x7F, 0x3F]),
            vec![MidiMessage::PitchBend { channel: 0, value: -1 }]
        );
    }

    // REQ: MID-3
    #[test]
    fn running_status_for_one_byte_messages() {
        assert_eq!(
            parse_all(&[0xC5, 0x01, 0x02]),
            vec![
                MidiMessage::ProgramChange { channel: 5, program: 1 },
                MidiMessage::ProgramChange { channel: 5, program: 2 },
            ]
        );
        assert_eq!(
            parse_all(&[0xD3, 0x10, 0xF8, 0x20]),
            vec![
                MidiMessage::ChannelAftertouch {
                    channel: 3,
                    value: 0x10
                },
                MidiMessage::Clock,
                MidiMessage::ChannelAftertouch {
                    channel: 3,
                    value: 0x20
                },
            ]
        );
    }

    // REQ: MID-3
    #[test]
    fn sysex_data_is_readable_until_the_next_push() {
        let mut p = MidiParser::new();
        for b in [0xF0, 0x7D, 0x4A, 0x53] {
            assert_eq!(p.push(b), None);
        }
        assert_eq!(p.push(0xF7), Some(MidiMessage::SysEx { len: 3 }));
        assert_eq!(p.sysex_data(), &[0x7D, 0x4A, 0x53]);
        p.push(0xF8);
        assert_eq!(p.sysex_data(), &[] as &[u8]);
    }

    // REQ: MID-3
    #[test]
    fn empty_sysex_is_returned() {
        assert_eq!(parse_all(&[0xF0, 0xF7]), vec![MidiMessage::SysEx { len: 0 }]);
    }

    // REQ: MID-3
    #[test]
    fn aborted_sysex_is_not_readable_and_counts_once() {
        let mut p = MidiParser::new();
        for b in [0xF0, 0x01, 0x02] {
            p.push(b);
        }
        assert_eq!(p.push(0x90), None);
        assert_eq!(p.sysex_data(), &[] as &[u8]);
        assert_eq!(p.sysex_overflows(), 1);
        // Too long and then cut short by a status byte: still one drop, not two.
        let mut p = MidiParser::new();
        p.push(0xF0);
        for _ in 0..SYSEX_MAX + 100 {
            p.push(0x01);
        }
        p.push(0x90);
        assert_eq!(p.sysex_overflows(), 1);
    }

    // REQ: MID-4
    #[test]
    fn song_position_is_lsb_first() {
        // LSB 0x00, MSB 0x01 → 128
        assert_eq!(parse_all(&[0xF2, 0x00, 0x01]), vec![MidiMessage::SongPosition(128)]);
    }
}

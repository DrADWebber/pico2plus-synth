// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Events: the one way anything reaches the synth (SPEC §3.4, REQ GEN-1).
//!
//! MIDI, the serial console and (later) the sequencer all produce `Event`s. Core 0 pushes them into an
//! `EventQueue`; the audio core drains it at the start of every block.

use crate::midi::parser::MidiMessage;
use crate::params::ParamId;

/// Who an event is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A MIDI channel (0–15): the router sends it to every part listening on that channel.
    Channel(u8),
    /// One part (0–7), directly.
    Part(u8),
}

/// MIDI clock messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockEvent {
    Tick,
    Start,
    Stop,
    Continue,
}

/// Index of one of the `NUM_PARTS` patch slots that core 0 fills before sending `LoadPatch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatchRef(pub u8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventKind {
    /// Velocity 0 is a note off (MIDI rule).
    NoteOn {
        to: Target,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        to: Target,
        note: u8,
        velocity: u8,
    },
    /// A raw MIDI control change, including 64 (sustain) and 120/121/123 (channel mode).
    Control {
        to: Target,
        cc: u8,
        value: u8,
    },
    /// −8192..=8191.
    PitchBend {
        to: Target,
        value: i16,
    },
    Aftertouch {
        to: Target,
        value: u8,
    },
    Program {
        to: Target,
        bank: u16,
        program: u8,
    },
    /// A parameter in plain units, already range-checked (SPEC §9.1).
    SetParam {
        part: u8,
        id: ParamId,
        value: f32,
    },
    Clock(ClockEvent),
    LoadPatch {
        part: u8,
        patch: PatchRef,
    },
    /// All sound off, now.
    Panic,
    /// Sequencer control: start, stop, tempo … (SPEC §13.5.3).
    Seq(crate::seq::SeqEvent),
}

/// One event. `frame` is the sample offset (0..BLOCK) inside the next block at which it applies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub frame: u8,
    pub kind: EventKind,
}

impl Event {
    /// An event at the start of the next block (frame 0), as MIDI input uses.
    pub const fn now(kind: EventKind) -> Self {
        Event { frame: 0, kind }
    }
}

impl EventKind {
    /// The event for a parsed MIDI message, addressed to its channel; `None` for messages the synth ignores.
    ///
    /// Program change gets bank 0: bank select arrives as CC 0/32, which the router remembers per channel.
    pub fn from_midi(m: &MidiMessage) -> Option<EventKind> {
        use MidiMessage as M;
        let kind = match *m {
            M::NoteOn {
                channel,
                note,
                velocity,
            } => EventKind::NoteOn {
                to: Target::Channel(channel),
                note,
                velocity,
            },
            M::NoteOff {
                channel,
                note,
                velocity,
            } => EventKind::NoteOff {
                to: Target::Channel(channel),
                note,
                velocity,
            },
            M::ControlChange {
                channel,
                controller,
                value,
            } => EventKind::Control {
                to: Target::Channel(channel),
                cc: controller,
                value,
            },
            M::PitchBend { channel, value } => EventKind::PitchBend {
                to: Target::Channel(channel),
                value,
            },
            M::ChannelAftertouch { channel, value } => EventKind::Aftertouch {
                to: Target::Channel(channel),
                value,
            },
            M::ProgramChange { channel, program } => EventKind::Program {
                to: Target::Channel(channel),
                bank: 0,
                program,
            },
            M::Clock => EventKind::Clock(ClockEvent::Tick),
            M::Start => EventKind::Clock(ClockEvent::Start),
            M::Stop => EventKind::Clock(ClockEvent::Stop),
            M::Continue => EventKind::Clock(ClockEvent::Continue),
            M::Reset => EventKind::Panic,
            M::PolyAftertouch { .. }
            | M::SysEx { .. }
            | M::MtcQuarterFrame(_)
            | M::SongPosition(_)
            | M::SongSelect(_)
            | M::TuneRequest
            | M::ActiveSensing => return None,
        };
        Some(kind)
    }
}

/// Core 0 produces, the audio core consumes (single producer, single consumer, no locks).
pub type EventQueue = heapless::spsc::Queue<Event, 256>;

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-1
    #[test]
    fn event_is_small() {
        assert!(
            core::mem::size_of::<Event>() <= 16,
            "{} bytes",
            core::mem::size_of::<Event>()
        );
    }

    // REQ: GEN-1, MID-4
    #[test]
    fn midi_channel_messages_convert() {
        for ch in [0u8, 15] {
            let to = Target::Channel(ch);
            let cases = [
                (
                    MidiMessage::NoteOn {
                        channel: ch,
                        note: 60,
                        velocity: 100,
                    },
                    EventKind::NoteOn {
                        to,
                        note: 60,
                        velocity: 100,
                    },
                ),
                (
                    MidiMessage::NoteOff {
                        channel: ch,
                        note: 61,
                        velocity: 5,
                    },
                    EventKind::NoteOff {
                        to,
                        note: 61,
                        velocity: 5,
                    },
                ),
                (
                    MidiMessage::ControlChange {
                        channel: ch,
                        controller: 74,
                        value: 9,
                    },
                    EventKind::Control { to, cc: 74, value: 9 },
                ),
                (
                    MidiMessage::PitchBend {
                        channel: ch,
                        value: -8192,
                    },
                    EventKind::PitchBend { to, value: -8192 },
                ),
                (
                    MidiMessage::ChannelAftertouch { channel: ch, value: 77 },
                    EventKind::Aftertouch { to, value: 77 },
                ),
            ];
            for (m, want) in cases {
                assert_eq!(EventKind::from_midi(&m), Some(want), "{m:?}");
            }
        }
    }

    // REQ: MID-4
    #[test]
    fn program_change_has_bank_zero() {
        assert_eq!(
            EventKind::from_midi(&MidiMessage::ProgramChange { channel: 3, program: 7 }),
            Some(EventKind::Program {
                to: Target::Channel(3),
                bank: 0,
                program: 7
            })
        );
    }

    // REQ: MID-4
    #[test]
    fn realtime_converts_to_clock() {
        let cases = [
            (MidiMessage::Clock, ClockEvent::Tick),
            (MidiMessage::Start, ClockEvent::Start),
            (MidiMessage::Stop, ClockEvent::Stop),
            (MidiMessage::Continue, ClockEvent::Continue),
        ];
        for (m, c) in cases {
            assert_eq!(EventKind::from_midi(&m), Some(EventKind::Clock(c)));
        }
    }

    // REQ: MID-4
    #[test]
    fn reset_is_panic() {
        assert_eq!(EventKind::from_midi(&MidiMessage::Reset), Some(EventKind::Panic));
    }

    // REQ: GEN-1
    #[test]
    fn other_messages_give_none() {
        let others = [
            MidiMessage::PolyAftertouch {
                channel: 0,
                note: 1,
                value: 2,
            },
            MidiMessage::SysEx { len: 3 },
            MidiMessage::MtcQuarterFrame(1),
            MidiMessage::SongPosition(5),
            MidiMessage::SongSelect(2),
            MidiMessage::TuneRequest,
            MidiMessage::ActiveSensing,
        ];
        for m in others {
            assert_eq!(EventKind::from_midi(&m), None, "{m:?}");
        }
    }

    // REQ: GEN-1
    #[test]
    fn queue_holds_at_least_255_events_and_then_refuses() {
        let mut q = EventQueue::new();
        let mut n = 0u32;
        while q
            .enqueue(Event {
                frame: (n % 32) as u8,
                kind: EventKind::Panic,
            })
            .is_ok()
        {
            n += 1;
            assert!(n <= 256, "queue never refuses");
        }
        assert!(n >= 255, "only {n} events fit");
        for i in 0..n {
            assert_eq!(q.dequeue().map(|e| e.frame), Some((i % 32) as u8));
        }
        assert_eq!(q.dequeue(), None);
    }
}

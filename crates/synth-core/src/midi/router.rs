// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MIDI router: one channel event → actions for the parts listening to it (SPEC §8.2, REQ VOI-7).

use crate::NUM_PARTS;
use crate::event::{EventKind, Target};
use crate::midi::{cc, nrpn::Nrpn};
use crate::multi::{Multi, Part};
use crate::params::{self, ParamId};

/// Something one part must do. The synth carries these out (task 015).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PartAction {
    NoteOn {
        part: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        part: u8,
        note: u8,
        velocity: u8,
    },
    Sustain {
        part: u8,
        on: bool,
    },
    PitchBend {
        part: u8,
        value: i16,
    },
    Aftertouch {
        part: u8,
        value: u8,
    },
    Controller {
        part: u8,
        cc: u8,
        value: u8,
    },
    Program {
        part: u8,
        bank: u16,
        program: u8,
    },
    AllSoundOff {
        part: u8,
    },
    AllNotesOff {
        part: u8,
    },
    ResetControllers {
        part: u8,
    },
    /// A parameter value in plain units, already quantised (from a mapped CC or an NRPN).
    SetParam {
        part: u8,
        id: ParamId,
        value: f32,
    },
}

/// Remembers bank select (CC 0 / CC 32) and NRPN state per MIDI channel.
#[derive(Clone, Copy, Debug)]
pub struct Router {
    bank_msb: [u8; 16],
    bank_lsb: [u8; 16],
    nrpn: [Nrpn; 16],
}

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

/// Which notes and velocities a part must check for an event.
#[derive(Clone, Copy)]
enum Filter {
    None,
    Key(u8),
    KeyAndVelocity(u8, u8),
}

fn in_range(x: u8, (lo, hi): (u8, u8)) -> bool {
    lo <= x && x <= hi
}

impl Router {
    pub const fn new() -> Self {
        Router {
            bank_msb: [0; 16],
            bank_lsb: [0; 16],
            nrpn: [Nrpn::new(); 16],
        }
    }

    /// Calls `out` once per action, parts in index order.
    pub fn route(&mut self, multi: &Multi, kind: &EventKind, out: &mut impl FnMut(PartAction)) {
        // One loop over the parts for every kind of event: `action` (not generic) works out what to do, with part 0
        // as a placeholder, so the loop and `out` are compiled once, not once per kind (PLAN M8.26, pass 3: eight
        // copies were ~4.9 KB of SRAM code on the board).
        if let Some((to, filter, template)) = self.action(kind) {
            each(multi, to, filter, template, out);
        }
    }

    /// The action `kind` asks of each part `to` and `filter` select (`part` 0 in it, set per part by [`each`]), or
    /// `None` if it asks nothing of the parts (bank select, an NRPN still being entered, an invalid value).
    fn action(&mut self, kind: &EventKind) -> Option<(Target, Filter, PartAction)> {
        let part = 0;
        let got = match *kind {
            EventKind::NoteOn { to, note, velocity: 0 } => (
                to,
                Filter::Key(note),
                PartAction::NoteOff {
                    part,
                    note,
                    velocity: 0,
                },
            ),
            EventKind::NoteOn { to, note, velocity } => {
                if note > 127 || velocity > 127 {
                    return None;
                }
                (
                    to,
                    Filter::KeyAndVelocity(note, velocity),
                    PartAction::NoteOn { part, note, velocity },
                )
            }
            EventKind::NoteOff { to, note, velocity } => {
                if note > 127 {
                    return None;
                }
                (to, Filter::Key(note), PartAction::NoteOff { part, note, velocity })
            }
            EventKind::Control { to, cc, value } => {
                if cc > 127 || value > 127 {
                    return None;
                }
                let action = match cc {
                    // Bank select is remembered per channel; it produces no action.
                    0 | 32 => {
                        if let Target::Channel(c) = to {
                            let bank = if cc == 0 {
                                &mut self.bank_msb
                            } else {
                                &mut self.bank_lsb
                            };
                            if let Some(slot) = bank.get_mut(c as usize) {
                                *slot = value;
                            }
                        }
                        return None;
                    }
                    64 => PartAction::Sustain { part, on: value >= 64 },
                    120 => PartAction::AllSoundOff { part },
                    121 => PartAction::ResetControllers { part },
                    123 => PartAction::AllNotesOff { part },
                    // NRPN state is per channel; a part target has no channel, so NRPN CCs to it are ignored.
                    n if Nrpn::is_nrpn_cc(n) => {
                        let Target::Channel(c) = to else {
                            return None;
                        };
                        let (id, value) = self.nrpn.get_mut(c as usize)?.control(cc, value)?;
                        PartAction::SetParam { part, id, value }
                    }
                    _ => match params::by_cc(cc) {
                        Some(d) => PartAction::SetParam {
                            part,
                            id: d.id,
                            value: cc::value_from_cc(d, value),
                        },
                        None => PartAction::Controller { part, cc, value },
                    },
                };
                (to, Filter::None, action)
            }
            EventKind::Program { to, bank, program } => {
                if program > 127 {
                    return None;
                }
                let bank = match to {
                    Target::Channel(c) => {
                        let (&msb, &lsb) = (self.bank_msb.get(c as usize)?, self.bank_lsb.get(c as usize)?);
                        (u16::from(msb) << 7) | u16::from(lsb)
                    }
                    Target::Part(_) => bank,
                };
                (to, Filter::None, PartAction::Program { part, bank, program })
            }
            EventKind::PitchBend { to, value } => (to, Filter::None, PartAction::PitchBend { part, value }),
            EventKind::Aftertouch { to, value } => (to, Filter::None, PartAction::Aftertouch { part, value }),
            EventKind::SetParam { .. }
            | EventKind::Clock(_)
            | EventKind::LoadPatch { .. }
            | EventKind::Panic
            | EventKind::Seq(_) => return None,
        };
        Some(got)
    }
}

impl PartAction {
    /// The same action for part `p`.
    fn for_part(self, p: u8) -> Self {
        let mut a = self;
        match &mut a {
            PartAction::NoteOn { part, .. }
            | PartAction::NoteOff { part, .. }
            | PartAction::Sustain { part, .. }
            | PartAction::PitchBend { part, .. }
            | PartAction::Aftertouch { part, .. }
            | PartAction::Controller { part, .. }
            | PartAction::Program { part, .. }
            | PartAction::AllSoundOff { part }
            | PartAction::AllNotesOff { part }
            | PartAction::ResetControllers { part }
            | PartAction::SetParam { part, .. } => *part = p,
        }
        a
    }
}

/// Calls `out(action.for_part(part))` for each part that `to` and `filter` select.
fn each(multi: &Multi, to: Target, filter: Filter, action: PartAction, out: &mut impl FnMut(PartAction)) {
    match to {
        // A part target bypasses the channel and the ranges.
        Target::Part(p) => {
            if (p as usize) < NUM_PARTS {
                out(action.for_part(p));
            }
        }
        Target::Channel(c) => {
            if c > 15 {
                return;
            }
            for (i, part) in multi.parts.iter().enumerate() {
                if part.channel() == Some(c) && passes(part, filter) {
                    out(action.for_part(i as u8));
                }
            }
        }
    }
}

fn passes(part: &Part, filter: Filter) -> bool {
    match filter {
        Filter::None => true,
        Filter::Key(note) => in_range(note, part.key_range()),
        Filter::KeyAndVelocity(note, velocity) => {
            in_range(note, part.key_range()) && in_range(velocity, part.vel_range())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::ids;

    fn route(router: &mut Router, multi: &Multi, kind: EventKind) -> Vec<PartAction> {
        let mut got = Vec::new();
        router.route(multi, &kind, &mut |a| got.push(a));
        got
    }

    fn on(ch: u8, note: u8, velocity: u8) -> EventKind {
        EventKind::NoteOn {
            to: Target::Channel(ch),
            note,
            velocity,
        }
    }

    fn cc(ch: u8, cc: u8, value: u8) -> EventKind {
        EventKind::Control {
            to: Target::Channel(ch),
            cc,
            value,
        }
    }

    /// A multi with parts 0 and 1 on MIDI channel 0 and every other part off.
    fn two_parts_on_channel_0() -> Multi {
        let mut m = Multi::new();
        for (i, part) in m.parts.iter_mut().enumerate() {
            part.set(ids::PART_CHANNEL, if i < 2 { 1.0 } else { 0.0 });
        }
        m
    }

    // REQ: VOI-3
    #[test]
    fn default_multi_routes_channel_n_to_part_n() {
        let m = Multi::new();
        let mut r = Router::new();
        for ch in 0..8u8 {
            assert_eq!(
                route(&mut r, &m, on(ch, 60, 100)),
                vec![PartAction::NoteOn {
                    part: ch,
                    note: 60,
                    velocity: 100
                }]
            );
        }
        assert!(route(&mut r, &m, on(8, 60, 100)).is_empty());
    }

    // REQ: VOI-7
    #[test]
    fn layered_parts_both_play() {
        let m = two_parts_on_channel_0();
        let got = route(&mut Router::new(), &m, on(0, 60, 100));
        assert_eq!(
            got,
            vec![
                PartAction::NoteOn {
                    part: 0,
                    note: 60,
                    velocity: 100
                },
                PartAction::NoteOn {
                    part: 1,
                    note: 60,
                    velocity: 100
                },
            ]
        );
    }

    // REQ: VOI-7
    #[test]
    fn key_split() {
        let mut m = two_parts_on_channel_0();
        m.parts[0].set(ids::PART_KEY_HIGH, 59.0);
        m.parts[1].set(ids::PART_KEY_LOW, 60.0);
        let mut r = Router::new();
        assert_eq!(
            route(&mut r, &m, on(0, 59, 100)),
            vec![PartAction::NoteOn {
                part: 0,
                note: 59,
                velocity: 100
            }]
        );
        assert_eq!(
            route(&mut r, &m, on(0, 60, 100)),
            vec![PartAction::NoteOn {
                part: 1,
                note: 60,
                velocity: 100
            }]
        );
        let off = EventKind::NoteOff {
            to: Target::Channel(0),
            note: 60,
            velocity: 0,
        };
        assert_eq!(
            route(&mut r, &m, off),
            vec![PartAction::NoteOff {
                part: 1,
                note: 60,
                velocity: 0
            }]
        );
    }

    // REQ: VOI-7
    #[test]
    fn velocity_split() {
        let mut m = two_parts_on_channel_0();
        m.parts[0].set(ids::PART_VEL_HIGH, 63.0);
        m.parts[1].set(ids::PART_VEL_LOW, 64.0);
        let mut r = Router::new();
        assert_eq!(
            route(&mut r, &m, on(0, 60, 63)),
            vec![PartAction::NoteOn {
                part: 0,
                note: 60,
                velocity: 63
            }]
        );
        assert_eq!(
            route(&mut r, &m, on(0, 60, 64)),
            vec![PartAction::NoteOn {
                part: 1,
                note: 60,
                velocity: 64
            }]
        );
    }

    // REQ: VOI-7
    #[test]
    fn note_off_ignores_velocity_range() {
        let mut m = two_parts_on_channel_0();
        m.parts[0].set(ids::PART_VEL_HIGH, 63.0);
        m.parts[1].set(ids::PART_VEL_LOW, 64.0);
        let off = EventKind::NoteOff {
            to: Target::Channel(0),
            note: 60,
            velocity: 127,
        };
        assert_eq!(route(&mut Router::new(), &m, off).len(), 2);
    }

    // REQ: VOI-3
    #[test]
    fn channel_off_part_gets_nothing() {
        let mut m = Multi::new();
        m.parts[2].set(ids::PART_CHANNEL, 0.0);
        assert!(route(&mut Router::new(), &m, on(2, 60, 100)).is_empty());
    }

    // REQ: MID-4
    #[test]
    fn velocity_zero_note_on_is_note_off() {
        let m = Multi::new();
        assert_eq!(
            route(&mut Router::new(), &m, on(1, 60, 0)),
            vec![PartAction::NoteOff {
                part: 1,
                note: 60,
                velocity: 0
            }]
        );
    }

    // REQ: MID-4
    #[test]
    fn sustain_and_mode_messages() {
        let m = Multi::new();
        let mut r = Router::new();
        assert_eq!(
            route(&mut r, &m, cc(0, 64, 63)),
            vec![PartAction::Sustain { part: 0, on: false }]
        );
        assert_eq!(
            route(&mut r, &m, cc(0, 64, 64)),
            vec![PartAction::Sustain { part: 0, on: true }]
        );
        assert_eq!(
            route(&mut r, &m, cc(0, 120, 0)),
            vec![PartAction::AllSoundOff { part: 0 }]
        );
        assert_eq!(
            route(&mut r, &m, cc(0, 121, 0)),
            vec![PartAction::ResetControllers { part: 0 }]
        );
        assert_eq!(
            route(&mut r, &m, cc(0, 123, 0)),
            vec![PartAction::AllNotesOff { part: 0 }]
        );
    }

    // REQ: MID-4
    #[test]
    fn program_change_uses_bank_select() {
        let m = Multi::new();
        let mut r = Router::new();
        assert!(route(&mut r, &m, cc(0, 0, 1)).is_empty());
        assert!(route(&mut r, &m, cc(0, 32, 2)).is_empty());
        let pc = |ch| EventKind::Program {
            to: Target::Channel(ch),
            bank: 0,
            program: 5,
        };
        assert_eq!(
            route(&mut r, &m, pc(0)),
            vec![PartAction::Program {
                part: 0,
                bank: 130,
                program: 5
            }]
        );
        assert_eq!(
            route(&mut r, &m, pc(1)),
            vec![PartAction::Program {
                part: 1,
                bank: 0,
                program: 5
            }]
        );
        let direct = EventKind::Program {
            to: Target::Part(3),
            bank: 9,
            program: 1,
        };
        assert_eq!(
            route(&mut r, &m, direct),
            vec![PartAction::Program {
                part: 3,
                bank: 9,
                program: 1
            }]
        );
    }

    // REQ: VOI-3
    #[test]
    fn part_target_bypasses_channel_and_ranges() {
        let mut m = Multi::new();
        m.parts[4].set(ids::PART_CHANNEL, 0.0);
        m.parts[4].set(ids::PART_KEY_HIGH, 10.0);
        let kind = EventKind::NoteOn {
            to: Target::Part(4),
            note: 100,
            velocity: 1,
        };
        assert_eq!(
            route(&mut Router::new(), &m, kind),
            vec![PartAction::NoteOn {
                part: 4,
                note: 100,
                velocity: 1
            }]
        );
    }

    // REQ: VOI-3
    #[test]
    fn part_target_out_of_range_is_ignored() {
        let kind = EventKind::NoteOn {
            to: Target::Part(8),
            note: 60,
            velocity: 1,
        };
        assert!(route(&mut Router::new(), &Multi::new(), kind).is_empty());
    }

    // REQ: MID-4
    #[test]
    fn pitch_bend_and_aftertouch_reach_every_matched_part() {
        let m = two_parts_on_channel_0();
        let mut r = Router::new();
        let pb = EventKind::PitchBend {
            to: Target::Channel(0),
            value: -100,
        };
        assert_eq!(
            route(&mut r, &m, pb),
            vec![
                PartAction::PitchBend { part: 0, value: -100 },
                PartAction::PitchBend { part: 1, value: -100 }
            ]
        );
        let at = EventKind::Aftertouch {
            to: Target::Channel(0),
            value: 9,
        };
        assert_eq!(route(&mut r, &m, at).len(), 2);
    }

    /// The part number of an action.
    fn part_of(a: &PartAction) -> u8 {
        match *a {
            PartAction::NoteOn { part, .. }
            | PartAction::NoteOff { part, .. }
            | PartAction::Sustain { part, .. }
            | PartAction::PitchBend { part, .. }
            | PartAction::Aftertouch { part, .. }
            | PartAction::Controller { part, .. }
            | PartAction::Program { part, .. }
            | PartAction::AllSoundOff { part }
            | PartAction::AllNotesOff { part }
            | PartAction::ResetControllers { part }
            | PartAction::SetParam { part, .. } => part,
        }
    }

    // REQ: VOI-7
    #[test]
    fn every_kind_of_action_names_each_layered_part() {
        // Parts 2 and 5 on channel 3 (not parts 0 and 1: a placeholder part 0 left in an action would pass).
        let mut m = Multi::new();
        for (i, part) in m.parts.iter_mut().enumerate() {
            part.set(ids::PART_CHANNEL, if i == 2 || i == 5 { 4.0 } else { 0.0 });
        }
        let to = Target::Channel(3);
        let mut r = Router::new();
        let kinds = [
            on(3, 60, 100),
            on(3, 60, 0),
            EventKind::NoteOff {
                to,
                note: 60,
                velocity: 5,
            },
            cc(3, 64, 127),
            cc(3, 120, 0),
            cc(3, 121, 0),
            cc(3, 123, 0),
            cc(3, 70, 10),
            cc(3, 74, 64), // mapped to a parameter (SPEC §8.3)
            EventKind::Program {
                to,
                bank: 0,
                program: 7,
            },
            EventKind::PitchBend { to, value: 300 },
            EventKind::Aftertouch { to, value: 9 },
        ];
        for kind in kinds {
            let parts: Vec<u8> = route(&mut r, &m, kind).iter().map(part_of).collect();
            assert_eq!(parts, vec![2, 5], "{kind:?}");
        }
        // An NRPN's value (number 0/0, data entry MSB) too.
        for (c, v) in [(99, 0), (98, 0)] {
            assert!(route(&mut r, &m, cc(3, c, v)).is_empty());
        }
        let got = route(&mut r, &m, cc(3, 6, 64));
        assert_eq!(got.iter().map(part_of).collect::<Vec<_>>(), vec![2, 5], "{got:?}");
        assert!(matches!(got[0], PartAction::SetParam { .. }));
    }

    // REQ: MID-4
    #[test]
    fn other_ccs_pass_through_as_controller() {
        let m = Multi::new();
        assert_eq!(
            route(&mut Router::new(), &m, cc(3, 70, 10)), // CC 70 isn't mapped to a parameter
            vec![PartAction::Controller {
                part: 3,
                cc: 70,
                value: 10
            }]
        );
    }

    #[test]
    fn bad_values_never_panic() {
        let m = Multi::new();
        let mut r = Router::new();
        for kind in [
            on(16, 60, 1),
            on(0, 200, 1),
            on(0, 60, 200),
            cc(255, 0, 1),
            cc(0, 200, 1),
            cc(0, 0, 200),
        ] {
            assert!(route(&mut r, &m, kind).is_empty(), "{kind:?}");
        }
        let pc = EventKind::Program {
            to: Target::Channel(99),
            bank: 0,
            program: 1,
        };
        assert!(route(&mut r, &m, pc).is_empty());
    }
}

#[cfg(test)]
mod cc_nrpn_tests {
    use super::*;
    use crate::params::{PARAMS, by_key};

    fn route(router: &mut Router, multi: &Multi, ch: u8, cc: u8, value: u8) -> Vec<PartAction> {
        let mut got = Vec::new();
        router.route(
            multi,
            &EventKind::Control {
                to: Target::Channel(ch),
                cc,
                value,
            },
            &mut |a| got.push(a),
        );
        got
    }

    /// The one SetParam that routing a CC on channel 0 (part 0) produces.
    fn set_param(router: &mut Router, multi: &Multi, cc: u8, value: u8) -> Option<(ParamId, f32)> {
        match route(router, multi, 0, cc, value).as_slice() {
            [PartAction::SetParam { part: 0, id, value }] => Some((*id, *value)),
            _ => None,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-4 * b.abs().max(1.0)
    }

    // REQ: MID-5
    #[test]
    fn every_cc_param_reaches_min_and_max() {
        let m = Multi::new();
        let mut r = Router::new();
        for d in PARAMS.iter().filter(|d| d.cc.is_some()) {
            let cc = d.cc.unwrap_or(0);
            let (id, lo) = set_param(&mut r, &m, cc, 0).unwrap();
            assert_eq!(id, d.id);
            assert!(close(lo, d.min), "{}: CC 0 gave {lo}", d.key);
            let (_, hi) = set_param(&mut r, &m, cc, 127).unwrap();
            assert!(close(hi, d.max), "{}: CC 127 gave {hi}", d.key);
        }
    }

    // REQ: MID-5
    #[test]
    fn fixed_cc_map_matches_spec() {
        let map = [
            (7, "part.volume"),
            (10, "part.pan"),
            (72, "env1.release"),
            (73, "env1.attack"),
            (75, "env1.decay"),
            (76, "lfo1.rate"),
            (77, "lfo1.pitch_depth"),
            (71, "filter.resonance"),
            (74, "filter.cutoff"),
            (71, "filter.resonance"),
            (74, "filter.cutoff"),
            (91, "part.send_reverb"),
            (93, "part.send_chorus"),
            (94, "part.send_delay"),
        ];
        for (cc, key) in map {
            assert_eq!(params::by_cc(cc).map(|d| d.key), Some(key), "CC {cc}");
        }
    }

    /// Select an NRPN number on channel 0 and send data MSB/LSB; returns the SetParam of the LSB message.
    fn nrpn(r: &mut Router, m: &Multi, number: u16, msb: u8, lsb: u8) -> Option<(ParamId, f32)> {
        assert!(route(r, m, 0, 99, (number >> 7) as u8).is_empty());
        assert!(route(r, m, 0, 98, (number & 0x7F) as u8).is_empty());
        set_param(r, m, 6, msb)?;
        set_param(r, m, 38, lsb)
    }

    // REQ: MID-5
    #[test]
    fn every_param_reachable_by_nrpn() {
        let m = Multi::new();
        let mut r = Router::new();
        for d in PARAMS {
            let (id, hi) = nrpn(&mut r, &m, d.nrpn, 127, 127).unwrap();
            assert_eq!(id, d.id, "{}", d.key);
            assert!(close(hi, d.max), "{}: max gave {hi}", d.key);
            let (_, lo) = nrpn(&mut r, &m, d.nrpn, 0, 0).unwrap();
            assert!(close(lo, d.min), "{}: min gave {lo}", d.key);
        }
    }

    // REQ: MID-5
    #[test]
    fn nrpn_increment_and_decrement() {
        // amp.level is Linear 0–1, so the value is data / 16383.
        let d = by_key("amp.level").unwrap();
        let mut n = Nrpn::new();
        n.control(99, (d.nrpn >> 7) as u8);
        n.control(98, (d.nrpn & 0x7F) as u8);
        let value = |r: Option<(ParamId, f32)>| r.map(|(_, v)| v).unwrap();
        assert!(close(value(n.control(6, 64)), 8192.0 / 16383.0)); // data = 64 << 7
        assert!(close(value(n.control(96, 0)), 8193.0 / 16383.0));
        assert!(close(value(n.control(97, 0)), 8192.0 / 16383.0));
        // Clamped at both ends.
        n.control(6, 127);
        n.control(38, 127);
        assert!(close(value(n.control(96, 0)), 1.0));
        n.control(6, 0);
        assert!(close(value(n.control(97, 0)), 0.0));
    }

    // REQ: MID-5
    #[test]
    fn increment_without_data_is_ignored() {
        let d = by_key("amp.level").unwrap();
        let mut n = Nrpn::new();
        n.control(99, (d.nrpn >> 7) as u8);
        n.control(98, (d.nrpn & 0x7F) as u8);
        assert_eq!(n.control(96, 0), None);
        assert_eq!(n.control(97, 0), None);
    }

    // REQ: MID-5
    #[test]
    fn null_number_and_rpn_deselect() {
        let d = by_key("amp.level").unwrap();
        let mut n = Nrpn::new();
        assert_eq!(n.control(6, 64), None); // nothing selected yet
        n.control(99, (d.nrpn >> 7) as u8);
        n.control(98, (d.nrpn & 0x7F) as u8);
        assert!(n.control(6, 64).is_some());
        n.control(101, 0); // RPN select deselects the NRPN
        assert_eq!(n.control(6, 64), None);
        n.control(99, 127);
        n.control(98, 127); // 127/127 = none
        assert_eq!(n.control(6, 64), None);
    }

    // REQ: MID-5
    #[test]
    fn unknown_nrpn_does_nothing() {
        let mut n = Nrpn::new();
        n.control(99, 100);
        n.control(98, 1);
        assert_eq!(n.control(6, 64), None);
    }

    // REQ: MID-5
    #[test]
    fn nrpn_state_is_per_channel() {
        let m = Multi::new();
        let mut r = Router::new();
        let d = by_key("amp.level").unwrap();
        route(&mut r, &m, 0, 99, (d.nrpn >> 7) as u8);
        route(&mut r, &m, 0, 98, (d.nrpn & 0x7F) as u8);
        assert!(route(&mut r, &m, 1, 6, 64).is_empty()); // channel 1 has nothing selected
        assert_eq!(route(&mut r, &m, 0, 6, 64).len(), 1);
    }

    // REQ: MID-5
    #[test]
    fn nrpn_ccs_are_not_passed_through() {
        let m = Multi::new();
        let mut r = Router::new();
        for cc in [6, 38, 96, 97, 98, 99, 100, 101] {
            let got = route(&mut r, &m, 0, cc, 1);
            assert!(
                !got.iter().any(|a| matches!(a, PartAction::Controller { .. })),
                "CC {cc}: {got:?}"
            );
        }
    }
}

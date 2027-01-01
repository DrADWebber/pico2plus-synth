// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! pico2plus-synth SysEx (SPEC §8.5, REQ MID-6): `F0 7D 4A 53 <dev> <cmd> <data…> <checksum> F7`.
//!
//! `7D` is the MIDI non-commercial manufacturer id, `4A 53` = "JS". The checksum makes (cmd + data + checksum) a
//! multiple of 128. Binary payloads (patches, multis) are packed 7 bits per byte: each group of up to 7 bytes becomes
//! one byte of their high bits (bit i = byte i's top bit) followed by their low 7 bits.

use crate::event::{Event, EventKind};
use crate::multi::Multi;
use crate::params;
use crate::patch::Patch;
use crate::storage::library::{Library, LibraryError};
use crate::storage::slots::Flash;
use crate::synth::Synth;

pub const HEADER: [u8; 3] = [0x7D, 0x4A, 0x53];
/// "All devices".
pub const ALL: u8 = 0x7F;
/// Room for the largest message (a packed multi dump).
pub const MAX: usize = 2400;

pub mod cmd {
    pub const VERSION_REQUEST: u8 = 0x01;
    pub const VERSION_REPLY: u8 = 0x02;
    pub const PATCH_REQUEST: u8 = 0x10;
    pub const PATCH_DUMP: u8 = 0x11;
    pub const PART_REQUEST: u8 = 0x12;
    pub const PART_DUMP: u8 = 0x13;
    pub const MULTI_REQUEST: u8 = 0x20;
    pub const MULTI_DUMP: u8 = 0x21;
    pub const SET_PARAM: u8 = 0x30;
    pub const STORE: u8 = 0x40;
    pub const ACK: u8 = 0x7E;
    pub const NAK: u8 = 0x7F;
}

/// NAK error codes.
pub mod nak {
    pub const CHECKSUM: u8 = 1;
    pub const UNKNOWN: u8 = 2;
    pub const BAD_ADDRESS: u8 = 3;
    pub const EMPTY: u8 = 4;
    pub const CORRUPT: u8 = 5;
    pub const STORAGE: u8 = 6;
    pub const MALFORMED: u8 = 7;
}

/// Bytes needed to pack `n` bytes.
pub const fn packed_len(n: usize) -> usize {
    n + n.div_ceil(7)
}

/// Packs `src` 7 bits per byte into `dst`; returns the length, or `None` if `dst` is too small.
pub fn pack7(src: &[u8], dst: &mut [u8]) -> Option<usize> {
    let mut o = 0;
    for group in src.chunks(7) {
        let mut high = 0u8;
        for (i, &b) in group.iter().enumerate() {
            high |= (b >> 7) << i;
        }
        *dst.get_mut(o)? = high;
        for (i, &b) in group.iter().enumerate() {
            *dst.get_mut(o + 1 + i)? = b & 0x7F;
        }
        o += 1 + group.len();
    }
    Some(o)
}

/// Unpacks 7-bit data into `dst`; returns the length, or `None` if `dst` is too small or a byte has bit 7 set.
pub fn unpack7(src: &[u8], dst: &mut [u8]) -> Option<usize> {
    let mut o = 0;
    for group in src.chunks(8) {
        let (high, low) = group.split_first()?;
        if group.iter().any(|&b| b > 0x7F) {
            return None;
        }
        for (i, &b) in low.iter().enumerate() {
            *dst.get_mut(o)? = b | (((high >> i) & 1) << 7);
            o += 1;
        }
    }
    Some(o)
}

/// Builds one message (without F0/F7 framing it is `HEADER dev cmd data checksum`).
pub struct Writer {
    buf: [u8; MAX],
    len: usize,
    sum: u32,
    overflow: bool,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub const fn new() -> Self {
        Writer {
            buf: [0; MAX],
            len: 0,
            sum: 0,
            overflow: false,
        }
    }

    /// Starts a message: `F0 7D 4A 53 dev cmd`.
    pub fn start(&mut self, dev: u8, command: u8) {
        self.len = 0;
        self.sum = 0;
        self.overflow = false;
        for b in [0xF0, HEADER[0], HEADER[1], HEADER[2], dev & 0x7F] {
            self.raw(b);
        }
        self.byte(command);
    }

    fn raw(&mut self, b: u8) {
        match self.buf.get_mut(self.len) {
            Some(slot) => {
                *slot = b;
                self.len += 1;
            }
            None => self.overflow = true,
        }
    }

    /// One data byte (0–127; higher bits are dropped).
    pub fn byte(&mut self, b: u8) {
        self.sum += u32::from(b & 0x7F);
        self.raw(b & 0x7F);
    }

    /// A 14-bit value as two bytes, MSB first.
    pub fn u14(&mut self, v: u16) {
        self.byte((v >> 7) as u8);
        self.byte(v as u8);
    }

    /// Binary data, packed 7 bits per byte.
    pub fn packed(&mut self, data: &[u8]) {
        for group in data.chunks(7) {
            let mut high = 0u8;
            for (i, &b) in group.iter().enumerate() {
                high |= (b >> 7) << i;
            }
            self.byte(high);
            for &b in group {
                self.byte(b);
            }
        }
    }

    /// Adds the checksum and F7; returns the whole message (`F0 … F7`), or `None` if it didn't fit.
    pub fn finish(&mut self) -> Option<&[u8]> {
        let checksum = ((128 - (self.sum & 0x7F)) & 0x7F) as u8;
        self.raw(checksum);
        self.raw(0xF7);
        if self.overflow {
            None
        } else {
            Some(&self.buf[..self.len])
        }
    }
}

/// A parsed message for us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message<'a> {
    VersionRequest,
    VersionReply(&'a [u8]),
    PatchRequest { bank: u8, slot: u8 },
    PatchDump { bank: u8, slot: u8, packed: &'a [u8] },
    PartRequest { part: u8 },
    PartDump { part: u8, packed: &'a [u8] },
    MultiRequest { slot: u8 },
    MultiDump { slot: u8, packed: &'a [u8] },
    SetParam { part: u8, id: u16, value: u16 },
    Store { part: u8, bank: u8, slot: u8 },
    Ack { command: u8 },
    Nak { command: u8, code: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not a pico2plus-synth message, or for another device: ignore it.
    NotForUs,
    Checksum {
        command: u8,
    },
    Unknown {
        command: u8,
    },
    Malformed {
        command: u8,
    },
}

/// Parses SysEx data **without** the F0/F7 bytes (what `MidiParser::sysex_data` gives).
pub fn parse(data: &[u8], device: u8) -> Result<Message<'_>, ParseError> {
    if data.len() < 6 || data[..3] != HEADER {
        return Err(ParseError::NotForUs);
    }
    let dev = data[3];
    if dev != device && dev != ALL {
        return Err(ParseError::NotForUs);
    }
    let command = data[4];
    let body = &data[5..data.len() - 1];
    let sum: u32 = data[4..].iter().map(|&b| u32::from(b)).sum();
    if sum & 0x7F != 0 {
        return Err(ParseError::Checksum { command });
    }
    let bad = ParseError::Malformed { command };
    let at = |i: usize| body.get(i).copied().ok_or(bad);
    let u14 = |i: usize| Ok::<u16, ParseError>((u16::from(at(i)?) << 7) | u16::from(at(i + 1)?));
    Ok(match command {
        cmd::VERSION_REQUEST => Message::VersionRequest,
        cmd::VERSION_REPLY => Message::VersionReply(body),
        cmd::PATCH_REQUEST => Message::PatchRequest {
            bank: at(0)?,
            slot: at(1)?,
        },
        cmd::PATCH_DUMP => Message::PatchDump {
            bank: at(0)?,
            slot: at(1)?,
            packed: &body[2..],
        },
        cmd::PART_REQUEST => Message::PartRequest { part: at(0)? },
        cmd::PART_DUMP => Message::PartDump {
            part: at(0)?,
            packed: &body[1..],
        },
        cmd::MULTI_REQUEST => Message::MultiRequest { slot: at(0)? },
        cmd::MULTI_DUMP => Message::MultiDump {
            slot: at(0)?,
            packed: &body[1..],
        },
        cmd::SET_PARAM => Message::SetParam {
            part: at(0)?,
            id: u14(1)?,
            value: u14(3)?,
        },
        cmd::STORE => Message::Store {
            part: at(0)?,
            bank: at(1)?,
            slot: at(2)?,
        },
        cmd::ACK => Message::Ack { command: at(0)? },
        cmd::NAK => Message::Nak {
            command: at(0)?,
            code: at(1)?,
        },
        _ => return Err(ParseError::Unknown { command }),
    })
}

fn nak_code(e: LibraryError) -> u8 {
    match e {
        LibraryError::BadAddress => nak::BAD_ADDRESS,
        LibraryError::Empty => nak::EMPTY,
        LibraryError::Corrupt => nak::CORRUPT,
        LibraryError::Store(_) => nak::STORAGE,
    }
}

/// Everything `respond` works on.
pub struct Context<'a, F: Flash> {
    pub synth: &'a mut Synth,
    pub library: &'a mut Library,
    pub flash: &'a mut F,
    pub device: u8,
}

/// Handles one incoming message; returns the reply to send (if any) from `out`.
pub fn respond<'w, F: Flash>(data: &[u8], cx: &mut Context<'_, F>, out: &'w mut Writer) -> Option<&'w [u8]> {
    let dev = cx.device;
    let reply_nak = |out: &'w mut Writer, command: u8, code: u8| {
        out.start(dev, cmd::NAK);
        out.byte(command);
        out.byte(code);
        out.finish()
    };
    let msg = match parse(data, dev) {
        Ok(m) => m,
        Err(ParseError::NotForUs) => return None,
        Err(ParseError::Checksum { command }) => return reply_nak(out, command, nak::CHECKSUM),
        Err(ParseError::Unknown { command }) => return reply_nak(out, command, nak::UNKNOWN),
        Err(ParseError::Malformed { command }) => return reply_nak(out, command, nak::MALFORMED),
    };
    let ack = |out: &'w mut Writer, command: u8| {
        out.start(dev, cmd::ACK);
        out.byte(command);
        out.finish()
    };
    let mut buf = [0u8; 2048];
    match msg {
        Message::VersionRequest => {
            out.start(dev, cmd::VERSION_REPLY);
            // The project's name (formerly fruitjam-synth; the reply changed with it).
            for b in concat!("pico2plus-synth ", env!("CARGO_PKG_VERSION")).bytes() {
                out.byte(b);
            }
            out.finish()
        }
        Message::PatchRequest { bank, slot } => match cx.library.load_patch(cx.flash, u16::from(bank), slot) {
            Ok(p) => {
                let n = p.to_bytes(&mut buf).ok()?;
                out.start(dev, cmd::PATCH_DUMP);
                out.byte(bank);
                out.byte(slot);
                out.packed(&buf[..n]);
                out.finish()
            }
            Err(e) => reply_nak(out, cmd::PATCH_REQUEST, nak_code(e)),
        },
        Message::PatchDump { bank, slot, packed } => {
            let patch = unpack7(packed, &mut buf).and_then(|n| Patch::from_bytes(&buf[..n]).ok());
            let Some(p) = patch else {
                return reply_nak(out, cmd::PATCH_DUMP, nak::CORRUPT);
            };
            match cx.library.save_patch(cx.flash, u16::from(bank), slot, &p) {
                Ok(()) => ack(out, cmd::PATCH_DUMP),
                Err(e) => reply_nak(out, cmd::PATCH_DUMP, nak_code(e)),
            }
        }
        Message::PartRequest { part } => match cx.synth.patch(usize::from(part)) {
            Some(p) => {
                let n = p.to_bytes(&mut buf).ok()?;
                out.start(dev, cmd::PART_DUMP);
                out.byte(part);
                out.packed(&buf[..n]);
                out.finish()
            }
            None => reply_nak(out, cmd::PART_REQUEST, nak::BAD_ADDRESS),
        },
        Message::PartDump { part, packed } => {
            let patch = unpack7(packed, &mut buf).and_then(|n| Patch::from_bytes(&buf[..n]).ok());
            match (patch, usize::from(part) < crate::NUM_PARTS) {
                (Some(p), true) => {
                    cx.synth.load_patch(usize::from(part), &p);
                    ack(out, cmd::PART_DUMP)
                }
                (None, _) => reply_nak(out, cmd::PART_DUMP, nak::CORRUPT),
                (_, false) => reply_nak(out, cmd::PART_DUMP, nak::BAD_ADDRESS),
            }
        }
        Message::MultiRequest { slot } => match cx.library.load_multi(cx.flash, usize::from(slot)) {
            Ok(m) => {
                let n = m.to_bytes(&mut buf).ok()?;
                out.start(dev, cmd::MULTI_DUMP);
                out.byte(slot);
                out.packed(&buf[..n]);
                out.finish()
            }
            Err(e) => reply_nak(out, cmd::MULTI_REQUEST, nak_code(e)),
        },
        Message::MultiDump { slot, packed } => {
            let multi = unpack7(packed, &mut buf).and_then(|n| Multi::from_bytes(&buf[..n]).ok());
            let Some(m) = multi else {
                return reply_nak(out, cmd::MULTI_DUMP, nak::CORRUPT);
            };
            match cx.library.save_multi(cx.flash, usize::from(slot), &m) {
                Ok(()) => ack(out, cmd::MULTI_DUMP),
                Err(e) => reply_nak(out, cmd::MULTI_DUMP, nak_code(e)),
            }
        }
        Message::SetParam { part, id, value } => {
            // 7F = global (FX, master). No reply: knobs send many of these.
            let id = params::ParamId(id);
            if let Some(d) = params::def(id) {
                let v = params::from_normalised(d, f32::from(value.min(16383)) / 16383.0);
                let part = if part == 0x7F { 0 } else { part };
                cx.synth
                    .handle_event(&Event::now(EventKind::SetParam { part, id, value: v }));
            }
            None
        }
        Message::Store { part, bank, slot } => {
            let Some(p) = cx.synth.patch(usize::from(part)).cloned() else {
                return reply_nak(out, cmd::STORE, nak::BAD_ADDRESS);
            };
            match cx.library.save_patch(cx.flash, u16::from(bank), slot, &p) {
                Ok(()) => ack(out, cmd::STORE),
                Err(e) => reply_nak(out, cmd::STORE, nak_code(e)),
            }
        }
        // Replies from another device: nothing to do.
        Message::VersionReply(_) | Message::Ack { .. } | Message::Nak { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::rng::Rng;
    use crate::params::ids;
    use crate::storage::slots::fake::FakeFlash;

    /// Strips F0/F7, as the MIDI parser does.
    fn inner(msg: &[u8]) -> Vec<u8> {
        msg[1..msg.len() - 1].to_vec()
    }

    struct Rig {
        synth: Box<Synth>,
        library: Library,
        flash: FakeFlash,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                synth: Box::new(Synth::new()),
                library: Library::new(&[]),
                flash: FakeFlash::new(16 * 1024 * 1024),
            }
        }

        fn send(&mut self, msg: &[u8]) -> Option<Vec<u8>> {
            let mut out = Writer::new();
            let mut cx = Context {
                synth: &mut self.synth,
                library: &mut self.library,
                flash: &mut self.flash,
                device: 0,
            };
            respond(&inner(msg), &mut cx, &mut out).map(|r| r.to_vec())
        }
    }

    fn message(command: u8, build: impl FnOnce(&mut Writer)) -> Vec<u8> {
        let mut w = Writer::new();
        w.start(0, command);
        build(&mut w);
        w.finish().unwrap().to_vec()
    }

    // REQ: MID-6
    #[test]
    fn pack_and_unpack_round_trip() {
        let mut rng = Rng::new(3);
        for len in [0usize, 1, 6, 7, 8, 13, 14, 1019, 2040] {
            let src: Vec<u8> = (0..len).map(|_| rng.next_u32() as u8).collect();
            let mut packed = vec![0u8; packed_len(len)];
            assert_eq!(pack7(&src, &mut packed), Some(packed_len(len)));
            assert!(packed.iter().all(|&b| b <= 0x7F));
            let mut back = vec![0u8; len];
            assert_eq!(unpack7(&packed, &mut back), Some(len));
            assert_eq!(back, src);
        }
        assert_eq!(pack7(&[1, 2, 3], &mut [0u8; 3]), None, "too small");
        assert_eq!(unpack7(&[0x80, 1], &mut [0u8; 4]), None, "bit 7 set");
    }

    // REQ: MID-6
    #[test]
    fn checksum_makes_the_sum_a_multiple_of_128_and_is_checked() {
        let msg = message(cmd::PART_REQUEST, |w| w.byte(3));
        assert_eq!((msg[0], msg[msg.len() - 1]), (0xF0, 0xF7));
        let sum: u32 = msg[5..msg.len() - 1].iter().map(|&b| u32::from(b)).sum();
        assert_eq!(sum % 128, 0);
        assert_eq!(parse(&inner(&msg), 0), Ok(Message::PartRequest { part: 3 }));
        let mut bad = inner(&msg);
        bad[5] ^= 1;
        assert_eq!(
            parse(&bad, 0),
            Err(ParseError::Checksum {
                command: cmd::PART_REQUEST
            })
        );
        let mut rig = Rig::new();
        let mut corrupted = msg.clone();
        corrupted[6] ^= 1;
        let reply = rig.send(&corrupted).unwrap();
        assert_eq!(
            parse(&inner(&reply), 0),
            Ok(Message::Nak {
                command: cmd::PART_REQUEST,
                code: nak::CHECKSUM
            })
        );
    }

    // REQ: MID-6
    #[test]
    fn other_devices_and_other_manufacturers_are_ignored() {
        let mut w = Writer::new();
        w.start(5, cmd::VERSION_REQUEST);
        let other_device = w.finish().unwrap().to_vec();
        let mut rig = Rig::new();
        assert_eq!(rig.send(&other_device), None);
        assert_eq!(rig.send(&[0xF0, 0x43, 0x10, 0x00, 0xF7]), None);
        let mut w = Writer::new();
        w.start(ALL, cmd::VERSION_REQUEST);
        assert!(rig.send(w.finish().unwrap()).is_some(), "7F = everyone");
    }

    // REQ: MID-6
    #[test]
    fn version_request_gets_the_version() {
        let reply = Rig::new().send(&message(cmd::VERSION_REQUEST, |_| {})).unwrap();
        match parse(&inner(&reply), 0) {
            Ok(Message::VersionReply(v)) => assert!(v.starts_with(b"pico2plus-synth ")),
            other => panic!("{other:?}"),
        }
    }

    fn sample_patch() -> Patch {
        let mut p = Patch::new();
        p.set_name("SysEx Test");
        p.set(ids::FILTER_CUTOFF, 1234.0);
        // Wavetable: a non-default engine that uses the filter (a patch stores only its engine's values).
        p.set(ids::ENGINE, 2.0);
        p
    }

    fn packed(p: &Patch) -> Vec<u8> {
        let mut buf = [0u8; 1024];
        let n = p.to_bytes(&mut buf).unwrap();
        buf[..n].to_vec()
    }

    // REQ: MID-6
    #[test]
    fn part_dump_loads_the_part_and_part_request_returns_it() {
        let mut rig = Rig::new();
        let p = sample_patch();
        let reply = rig.send(&message(cmd::PART_DUMP, |w| {
            w.byte(2);
            w.packed(&packed(&p));
        }));
        assert_eq!(
            parse(&inner(&reply.unwrap()), 0),
            Ok(Message::Ack {
                command: cmd::PART_DUMP
            })
        );
        assert_eq!(rig.synth.patch(2), Some(&p));
        let reply = rig.send(&message(cmd::PART_REQUEST, |w| w.byte(2))).unwrap();
        let body = inner(&reply);

        let Ok(Message::PartDump { part: 2, packed: data }) = parse(&body, 0) else {
            panic!()
        };
        let mut buf = [0u8; 1024];
        let n = unpack7(data, &mut buf).unwrap();
        assert_eq!(Patch::from_bytes(&buf[..n]).unwrap(), p);
    }

    // REQ: MID-6, PAT-3
    #[test]
    fn patch_dump_stores_and_patch_request_reads_back() {
        let mut rig = Rig::new();
        let p = sample_patch();
        let empty = rig.send(&message(cmd::PATCH_REQUEST, |w| {
            w.byte(1);
            w.byte(9);
        }));
        assert_eq!(
            parse(&inner(&empty.unwrap()), 0),
            Ok(Message::Nak {
                command: cmd::PATCH_REQUEST,
                code: nak::EMPTY
            })
        );
        let ack = rig.send(&message(cmd::PATCH_DUMP, |w| {
            w.byte(1);
            w.byte(9);
            w.packed(&packed(&p));
        }));
        assert_eq!(
            parse(&inner(&ack.unwrap()), 0),
            Ok(Message::Ack {
                command: cmd::PATCH_DUMP
            })
        );
        let reply = rig.send(&message(cmd::PATCH_REQUEST, |w| {
            w.byte(1);
            w.byte(9);
        }));
        let reply = reply.unwrap();
        let body = inner(&reply);
        let Ok(Message::PatchDump {
            bank: 1,
            slot: 9,
            packed: data,
        }) = parse(&body, 0)
        else {
            panic!()
        };
        let mut buf = [0u8; 1024];
        let n = unpack7(data, &mut buf).unwrap();
        assert_eq!(Patch::from_bytes(&buf[..n]).unwrap(), p);
        // The factory bank can't be written.
        let nak = rig.send(&message(cmd::PATCH_DUMP, |w| {
            w.byte(4);
            w.byte(0);
            w.packed(&packed(&p));
        }));
        assert_eq!(
            parse(&inner(&nak.unwrap()), 0),
            Ok(Message::Nak {
                command: cmd::PATCH_DUMP,
                code: nak::BAD_ADDRESS
            })
        );
    }

    // REQ: MID-6
    #[test]
    fn store_saves_a_parts_patch_and_multis_round_trip() {
        let mut rig = Rig::new();
        rig.synth.load_patch(5, &sample_patch());
        let ack = rig.send(&message(cmd::STORE, |w| {
            w.byte(5);
            w.byte(3);
            w.byte(127);
        }));
        assert_eq!(
            parse(&inner(&ack.unwrap()), 0),
            Ok(Message::Ack { command: cmd::STORE })
        );
        assert_eq!(rig.library.load_patch(&rig.flash, 3, 127).unwrap(), sample_patch());
        let mut m = Multi::new();
        m.parts[1].set(ids::PART_TRANSPOSE, -12.0);
        let mut buf = [0u8; 2048];
        let n = m.to_bytes(&mut buf).unwrap();
        let msg = message(cmd::MULTI_DUMP, |w| {
            w.byte(7);
            w.packed(&buf[..n]);
        });
        assert!(msg.len() < MAX);
        assert_eq!(
            parse(&inner(&rig.send(&msg).unwrap()), 0),
            Ok(Message::Ack {
                command: cmd::MULTI_DUMP
            })
        );
        let reply = rig.send(&message(cmd::MULTI_REQUEST, |w| w.byte(7))).unwrap();
        let body = inner(&reply);

        let Ok(Message::MultiDump { slot: 7, packed: data }) = parse(&body, 0) else {
            panic!()
        };
        let n = unpack7(data, &mut buf).unwrap();
        assert_eq!(
            Multi::from_bytes(&buf[..n]).unwrap().parts[1].get(ids::PART_TRANSPOSE),
            -12.0
        );
    }

    // REQ: MID-6, MID-5
    #[test]
    fn set_param_changes_the_patch_without_a_reply() {
        let mut rig = Rig::new();
        let reply = rig.send(&message(cmd::SET_PARAM, |w| {
            w.byte(0);
            w.u14(ids::AMP_LEVEL.0);
            w.u14(16383);
        }));
        assert_eq!(reply, None);
        assert_eq!(rig.synth.patch(0).unwrap().get(ids::AMP_LEVEL), 1.0);
        rig.send(&message(cmd::SET_PARAM, |w| {
            w.byte(0x7F);
            w.u14(ids::MASTER_VOLUME.0);
            w.u14(0);
        }));
        assert_eq!(rig.synth.multi().get(ids::MASTER_VOLUME), 0.0);
    }

    // REQ: MID-6
    #[test]
    fn unknown_truncated_and_random_messages_never_panic() {
        let mut rig = Rig::new();
        let unknown = rig.send(&message(0x55, |_| {})).unwrap();
        assert_eq!(
            parse(&inner(&unknown), 0),
            Ok(Message::Nak {
                command: 0x55,
                code: nak::UNKNOWN
            })
        );
        let mut rng = Rng::new(9);
        for _ in 0..3000 {
            let len = 2 + (rng.next_u32() % 40) as usize;
            let mut msg = vec![0xF0, 0x7D, 0x4A, 0x53, 0x00];
            msg.extend((0..len).map(|_| (rng.next_u32() & 0x7F) as u8));
            msg.push(0xF7);
            let _ = rig.send(&msg);
        }
    }
}

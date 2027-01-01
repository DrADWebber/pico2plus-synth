// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::vec;
use std::vec::Vec;

/// Runs a future that never waits (the mock card answers at once).
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn noise(seed: u32, n: usize) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect()
}

/// CRC16 of a bit stream, one bit at a time (the textbook shift register).
fn ref_crc16(bits: impl Iterator<Item = u8>) -> u16 {
    let mut crc: u16 = 0;
    for bit in bits {
        let feedback = ((crc >> 15) as u8 ^ bit) & 1;
        crc <<= 1;
        if feedback != 0 {
            crc ^= 0x1021;
        }
    }
    crc
}

/// The CRC trailer as the bus would carry it, worked out line by line.
fn ref_trailer(width: BusWidth, data: &[u8]) -> [u8; 8] {
    let mut out = [0u8; 8];
    match width {
        BusWidth::One => {
            let c = ref_crc16(data.iter().flat_map(|&b| (0..8).rev().map(move |i| (b >> i) & 1)));
            out[..2].copy_from_slice(&c.to_be_bytes());
        }
        BusWidth::Four => {
            let mut line_crc = [0u16; 4];
            for (k, c) in line_crc.iter_mut().enumerate() {
                // Line k carries bit k of the high nibble, then of the low nibble, of each byte.
                *c = ref_crc16(data.iter().flat_map(move |&b| [(b >> (4 + k)) & 1, (b >> k) & 1]));
            }
            for j in 0..16 {
                let mut nibble = 0u8;
                for (k, c) in line_crc.iter().enumerate() {
                    nibble |= (((c >> (15 - j)) & 1) as u8) << k;
                }
                out[j / 2] |= if j % 2 == 0 { nibble << 4 } else { nibble };
            }
        }
    }
    out
}

/// Sets bits `hi..=lo` of a big-endian register to `v`.
fn set_bits(reg: &mut [u8], hi: usize, lo: usize, v: u32) {
    let n = reg.len() * 8;
    for b in lo..=hi {
        let byte = (n - 1 - b) / 8;
        let mask = 1u8 << (b % 8);
        if (v >> (b - lo)) & 1 != 0 {
            reg[byte] |= mask;
        } else {
            reg[byte] &= !mask;
        }
    }
}

fn with_crc7(mut reg: [u8; 16]) -> [u8; 16] {
    reg[15] = (crc7(&reg[..15]) << 1) | 1;
    reg
}

fn r48(index: u8, arg: u32) -> [u8; 17] {
    let t = command_token(index, arg);
    let mut r = [0u8; 17];
    r[..6].copy_from_slice(&t);
    r[0] &= 0x3F; // transmission bit 0: card to host
    r[5] = (crc7(&r[..5]) << 1) | 1;
    r
}

// ---------------------------------------------------------------------------------------------------------------
// CRCs and tokens

// REQ: UI-11
#[test]
fn crc7_matches_the_spec_examples() {
    assert_eq!(command_token(0, 0), [0x40, 0, 0, 0, 0, 0x95]);
    assert_eq!(command_token(8, 0x1AA), [0x48, 0, 0, 0x01, 0xAA, 0x87]);
    // SD spec §4.5: CMD17 with argument 0 has CRC7 0101010; its response 0x11000009 00 has 0110011.
    assert_eq!(command_token(17, 0)[5], (0x2A << 1) | 1);
    assert_eq!(crc7(&[0x11, 0x00, 0x00, 0x09, 0x00]), 0x33);
    assert_eq!(command_token(55, 0)[5], 0x65);
    assert_eq!(command_token(41, 0x4000_0000)[5], 0x77);
}

// REQ: UI-11
#[test]
fn crc16_matches_the_spec_example() {
    // SD spec §4.5: 512 bytes of 0xFF give CRC16 0x7FA1. And the usual CRC-16/XMODEM check value.
    assert_eq!(crc16(&[0xFF; 512]), 0x7FA1);
    assert_eq!(crc16(b"123456789"), 0x31C3);
    assert_eq!(data_crc(BusWidth::One, &[0xFF; 512])[..2], [0x7F, 0xA1]);
}

// REQ: UI-11
#[test]
fn four_line_crc_equals_four_separate_crc16s() {
    for (seed, len) in [
        (1, 0),
        (2, 1),
        (3, 3),
        (4, 4),
        (5, 7),
        (6, 8),
        (7, 64),
        (8, 100),
        (9, 512),
        (10, 512),
    ] {
        let data = noise(seed, len);
        assert_eq!(
            data_crc(BusWidth::Four, &data),
            ref_trailer(BusWidth::Four, &data),
            "len {len}"
        );
        assert_eq!(
            data_crc(BusWidth::One, &data),
            ref_trailer(BusWidth::One, &data),
            "len {len}"
        );
    }
    for fill in [0x00, 0xFF, 0x0F, 0xA5] {
        let data = [fill; 512];
        assert_eq!(data_crc(BusWidth::Four, &data), ref_trailer(BusWidth::Four, &data));
    }
    // All ones on each line: each line carries 1024 one bits, so all four line CRCs are equal and the trailer
    // nibbles are all 0 or all F.
    let t = data_crc(BusWidth::Four, &[0xFF; 512]);
    assert!(t.iter().all(|&b| b >> 4 == 0 || b >> 4 == 0xF));
}

// REQ: UI-11
#[test]
fn a_flipped_bit_fails_the_data_crc() {
    let data = noise(42, 512);
    for width in [BusWidth::One, BusWidth::Four] {
        let crc = data_crc(width, &data);
        assert!(check_data_crc(width, &data, &crc));
        for bit in (0..512 * 8).step_by(37) {
            let mut d = data.clone();
            d[bit / 8] ^= 1 << (bit % 8);
            assert!(!check_data_crc(width, &d, &crc), "{width:?} bit {bit}");
        }
        for bit in 0..width.crc_len() * 8 {
            let mut c = crc;
            c[bit / 8] ^= 1 << (bit % 8);
            assert!(!check_data_crc(width, &data, &c), "{width:?} crc bit {bit}");
        }
    }
}

// REQ: UI-11
#[test]
fn responses_are_checked() {
    let ok = r48(17, 0x900);
    assert_eq!(parse_r1(&ok, 17, 0), Ok(0x900));
    assert_eq!(parse_r1(&ok, 18, 0), Err(SdioError::ResponseBad { cmd: 18 }));
    let mut bad = ok;
    bad[5] ^= 0x02;
    assert_eq!(parse_r1(&bad, 17, 0), Err(SdioError::ResponseCrc { cmd: 17 }));
    let mut bad = ok;
    bad[5] &= !1;
    assert_eq!(parse_r1(&bad, 17, 0), Err(SdioError::ResponseBad { cmd: 17 }));
    let mut bad = ok;
    bad[0] |= 0x80;
    assert_eq!(parse_r1(&bad, 17, 0), Err(SdioError::ResponseBad { cmd: 17 }));
    // An all-ones line (no card pulling it) is never a valid response.
    assert!(parse_r1(&[0xFF; 17], 17, 0).is_err());
    let err = r48(17, 0x900 | (1 << 30));
    assert_eq!(
        parse_r1(&err, 17, 0),
        Err(SdioError::CardStatus {
            cmd: 17,
            status: 0x900 | (1 << 30)
        })
    );
    let oor = r48(12, 0x900 | STATUS_OUT_OF_RANGE);
    assert!(parse_r1(&oor, 12, 0).is_err());
    assert!(parse_r1(&oor, 12, STATUS_OUT_OF_RANGE).is_ok());
    assert_eq!(current_state(0x900), STATE_TRAN);

    let r3 = [0x3F, 0xC0, 0xFF, 0x80, 0x00, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let ocr = parse_r3(&r3).unwrap();
    assert!(ocr.ready() && ocr.high_capacity() && ocr.supports_33v());
    assert!(!Ocr(0x00FF_8000).ready());

    assert_eq!(parse_r6(&r48(3, 0x1234_0500)), Ok(0x1234));
    assert!(matches!(
        parse_r6(&r48(3, 0x1234_8500)),
        Err(SdioError::CardStatus { .. })
    ));
    assert_eq!(parse_r7(&r48(8, 0x1AA)), Ok(()));
    assert_eq!(parse_r7(&r48(8, 0x1AB)), Err(SdioError::Voltage));
    assert_eq!(parse_r7(&r48(8, 0x0AA)), Err(SdioError::Voltage));

    let reg = with_crc7([
        0x40, 0x0E, 0, 0x32, 0x5B, 0x59, 0, 0, 0x3B, 0x37, 0x7F, 0x80, 0x0A, 0x40, 0x40, 0,
    ]);
    let mut r2 = [0u8; 17];
    r2[0] = 0x3F;
    r2[1..].copy_from_slice(&reg);
    assert_eq!(parse_r2(&r2, 9), Ok(reg));
    r2[4] ^= 1;
    assert_eq!(parse_r2(&r2, 9), Err(SdioError::ResponseCrc { cmd: 9 }));
}

// REQ: UI-11
#[test]
fn registers_are_decoded() {
    // An 8 GB SDHC card's CSD: version 2, C_SIZE 0x3B37, TRAN_SPEED 25 MHz, classes 0x5B5 (with class 10).
    let csd = Csd([
        0x40, 0x0E, 0x00, 0x32, 0x5B, 0x59, 0x00, 0x00, 0x3B, 0x37, 0x7F, 0x80, 0x0A, 0x40, 0x40, 0x01,
    ]);
    assert_eq!(csd.version(), 1);
    assert_eq!(csd.tran_speed(), 0x32);
    assert_eq!(csd.command_classes(), 0x5B5);
    assert_eq!(csd.blocks(), Some((0x3B37 + 1) * 1024));
    // A 2 GB SDSC card: version 1, READ_BL_LEN 10, C_SIZE 4095, C_SIZE_MULT 7: 4096 · 512 · 1024 bytes.
    let csd = Csd([
        0x00, 0x26, 0x00, 0x32, 0x5F, 0x5A, 0x03, 0xFF, 0xC0, 0x03, 0x80, 0x00, 0x00, 0x00, 0x00, 0x01,
    ]);
    assert_eq!(csd.version(), 0);
    assert_eq!(csd.blocks(), Some(4_194_304));
    // Version 3 (SDUC) and a nonsense block length aren't read.
    assert_eq!(Csd([0x80; 16]).blocks(), None);
    let mut v1 = csd.0;
    v1[5] = 0x5F;
    assert_eq!(Csd(v1).blocks(), None);

    let cid = Cid(*b"\x03SDSU08G\x80\x12\x34\x56\x78\x01\x2A\x01");
    assert_eq!(cid.manufacturer(), 3);
    assert_eq!(&cid.oem(), b"SD");
    assert_eq!(&cid.name(), b"SU08G");
    assert_eq!(cid.revision(), (8, 0));
    assert_eq!(cid.serial(), 0x1234_5678);
    assert_eq!(cid.date(), (2018, 10));

    // SCR: version 2.00 with SD_SPEC3, 1- and 4-bit, CMD23.
    let scr = Scr([0x02, 0x35, 0x80, 0x02, 0, 0, 0, 0]);
    assert_eq!(scr.spec(), 2);
    assert!(scr.four_bit());
    assert!(scr.cmd23());
    let scr = Scr([0x00, 0x31, 0, 0, 0, 0, 0, 0]);
    assert!(!scr.four_bit() && !scr.cmd23());

    let mut st = [0u8; 64];
    st[13] = 0x03;
    st[16] = 0x01;
    let st = SwitchStatus(st);
    assert!(st.high_speed_supported());
    assert_eq!(st.group1_result(), 1);

    let reg = [0xFFu8; 16];
    assert_eq!(bits(&reg, 127, 96), u32::MAX);
    assert_eq!(bits(&reg, 200, 127), 1);
    assert_eq!(bits(&[0x80, 0x01], 15, 15), 1);
    assert_eq!(bits(&[0x80, 0x01], 0, 0), 1);
    assert_eq!(bits(&[0x80, 0x01], 14, 1), 0);
}

// ---------------------------------------------------------------------------------------------------------------
// A simulated card

const STORE: usize = 64;
const RCA: u16 = 0x1234;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Ready,
    Ident,
    Stby,
    Tran,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Nothing,
    Scr,
    Switch { set: bool },
}

struct Mock {
    // What kind of card.
    present: bool,
    v2: bool,
    sdhc: bool,
    four_bit_ok: bool,
    high_speed: bool,
    busy_polls: u32,
    bad_echo: bool,
    cid: [u8; 16],
    csd: [u8; 16],
    // Its state.
    state: State,
    app: bool,
    width: BusWidth,
    hs_on: bool,
    polls: u32,
    pending: Pending,
    reading: Option<(u32, u32)>,
    writing: Option<(u32, u32)>,
    store: Vec<[u8; BLOCK_LEN]>,
    // The host's side.
    host_width: BusWidth,
    host_hz: u32,
    too_fast: bool,
    delay_ms: u32,
    // Faults to inject (counts of the next events to spoil).
    bad_read_crc: u32,
    bad_resp_crc: u32,
    timeouts_on: Option<(u8, u32)>,
    reject_writes: u32,
    /// Error bits the next CMD13 reports (an error found while programming), then cleared.
    program_error: u32,
    // Commands seen (application commands as 100 + index), and their arguments.
    log: Vec<(u8, u32)>,
}

impl Mock {
    fn new(v2: bool, sdhc: bool) -> Mock {
        let mut csd = [0u8; 16];
        if sdhc {
            set_bits(&mut csd, 127, 126, 1);
            set_bits(&mut csd, 69, 48, 0); // 1024 blocks
        } else {
            set_bits(&mut csd, 83, 80, 9);
            set_bits(&mut csd, 73, 62, 255);
            set_bits(&mut csd, 49, 47, 0); // 256 · 4 · 512 bytes = 1024 blocks
        }
        csd[3] = 0x32;
        set_bits(&mut csd, 95, 84, 0x5B5);
        let store = (0..STORE)
            .map(|i| {
                let mut b = [0u8; BLOCK_LEN];
                b.copy_from_slice(&noise(i as u32 + 100, BLOCK_LEN));
                b
            })
            .collect();
        Mock {
            present: true,
            v2,
            sdhc,
            four_bit_ok: true,
            high_speed: true,
            busy_polls: 3,
            bad_echo: false,
            cid: with_crc7(*b"\x03SDSU08G\x80\x12\x34\x56\x78\x01\x2A\x00"),
            csd: with_crc7(csd),
            state: State::Idle,
            app: false,
            width: BusWidth::One,
            hs_on: false,
            polls: 0,
            pending: Pending::Nothing,
            reading: None,
            writing: None,
            store,
            host_width: BusWidth::One,
            host_hz: 0,
            too_fast: false,
            delay_ms: 0,
            bad_read_crc: 0,
            bad_resp_crc: 0,
            timeouts_on: None,
            reject_writes: 0,
            program_error: 0,
            log: Vec::new(),
        }
    }

    fn sdhc() -> Mock {
        Mock::new(true, true)
    }

    fn count(&self, index: u8) -> usize {
        self.log.iter().filter(|(c, _)| *c == index).count()
    }

    fn status(&self) -> u32 {
        let state = match self.state {
            State::Idle => 0,
            State::Ready => 1,
            State::Ident => 2,
            State::Stby => 3,
            State::Tran => 4,
        };
        (state << 9) | STATUS_READY_FOR_DATA | if self.app { 1 << 5 } else { 0 }
    }

    fn block_index(&self, arg: u32) -> Option<u32> {
        let lba = if self.sdhc {
            arg
        } else {
            arg.is_multiple_of(512).then_some(arg / 512)?
        };
        (lba < 1024).then_some(lba)
    }

    fn respond(&mut self, kind: ResponseKind, mut r: [u8; 17], resp: &mut [u8; 17]) {
        if self.bad_resp_crc > 0 && kind != ResponseKind::R3 {
            self.bad_resp_crc -= 1;
            r[5] ^= 0x10;
            r[16] ^= 0x10;
        }
        *resp = r;
    }
}

impl SdBus for Mock {
    async fn set_bus(&mut self, width: BusWidth, hz: u32) -> Result<(), BusError> {
        self.host_width = width;
        self.host_hz = hz;
        let limit = match self.state {
            State::Idle | State::Ready | State::Ident => INIT_HZ,
            _ if self.hs_on => HIGH_SPEED_HZ,
            _ => DEFAULT_SPEED_HZ,
        };
        // The first call comes before CMD0 (state Idle) at INIT_HZ.
        if hz > limit {
            self.too_fast = true;
        }
        Ok(())
    }

    async fn command(
        &mut self,
        token: &[u8; 6],
        kind: ResponseKind,
        _data: DataPhase,
        resp: &mut [u8; 17],
    ) -> Result<(), BusError> {
        if kind == ResponseKind::None && !self.present {
            return Ok(());
        }
        if !self.present || crc7(&token[..5]) != token[5] >> 1 || token[0] & 0xC0 != 0x40 {
            return Err(BusError::Timeout);
        }
        let index = token[0] & 0x3F;
        let arg = u32::from_be_bytes([token[1], token[2], token[3], token[4]]);
        let app = core::mem::take(&mut self.app);
        let logged = if app { 100 + index } else { index };
        self.log.push((logged, arg));
        if let Some((c, n)) = self.timeouts_on
            && c == logged
            && n > 0
        {
            self.timeouts_on = Some((c, n - 1));
            return Err(BusError::Timeout);
        }
        let r = match (app, index) {
            (_, 0) => {
                self.state = State::Idle;
                self.pending = Pending::Nothing;
                self.reading = None;
                self.writing = None;
                self.width = BusWidth::One;
                self.hs_on = false;
                self.polls = 0;
                return Ok(());
            }
            (false, 8) if self.v2 => r48(8, if self.bad_echo { arg & 0xF00 } else { arg & 0xFFF }),
            (_, 55) => {
                self.app = true;
                r48(55, self.status())
            }
            (true, 41) if self.state == State::Idle => {
                let mut ocr = 0x00FF_8000;
                if self.polls >= self.busy_polls {
                    ocr |= 1 << 31;
                    if self.sdhc && arg & Ocr::HCS != 0 {
                        ocr |= Ocr::HCS;
                    }
                    self.state = State::Ready;
                } else {
                    self.polls += 1;
                }
                let mut r = [0u8; 17];
                r[0] = 0x3F;
                r[1..5].copy_from_slice(&u32::to_be_bytes(ocr));
                r[5] = 0xFF;
                r
            }
            (false, 2) if self.state == State::Ready => {
                self.state = State::Ident;
                let mut r = [0u8; 17];
                r[0] = 0x3F;
                r[1..].copy_from_slice(&self.cid);
                r
            }
            (false, 3) if self.state == State::Ident => {
                self.state = State::Stby;
                r48(3, (u32::from(RCA) << 16) | 0x0500)
            }
            (false, 9) if self.state == State::Stby && arg == u32::from(RCA) << 16 => {
                let mut r = [0u8; 17];
                r[0] = 0x3F;
                r[1..].copy_from_slice(&self.csd);
                r
            }
            (false, 7) if arg == u32::from(RCA) << 16 => {
                self.state = State::Tran;
                r48(7, self.status())
            }
            (false, 16) if arg == 512 => r48(16, self.status()),
            (true, 51) if self.state == State::Tran => {
                self.pending = Pending::Scr;
                r48(51, self.status())
            }
            (true, 6) if self.state == State::Tran && self.four_bit_ok => {
                self.width = if arg == 2 { BusWidth::Four } else { BusWidth::One };
                r48(6, self.status())
            }
            (true, 23) => r48(23, self.status()),
            (false, 6) if self.state == State::Tran => {
                let set = arg >> 31 != 0;
                self.pending = Pending::Switch { set };
                r48(6, self.status())
            }
            (false, 13) => r48(13, self.status() | core::mem::take(&mut self.program_error)),
            (false, 12) => {
                self.reading = None;
                self.writing = None;
                r48(12, self.status())
            }
            (false, 17 | 18 | 24 | 25) if self.state == State::Tran => match self.block_index(arg) {
                Some(lba) => {
                    let n = if index == 17 || index == 24 { 1 } else { u32::MAX };
                    if index < 24 {
                        self.reading = Some((lba, n));
                    } else {
                        self.writing = Some((lba, n));
                    }
                    r48(index, self.status())
                }
                None => r48(index, self.status() | (1 << 30)),
            },
            _ => return Err(BusError::Timeout), // illegal: no response
        };
        self.respond(kind, r, resp);
        Ok(())
    }

    async fn read_data(&mut self, data: &mut [u8], crc: &mut [u8; 8], _timeout_ms: u32) -> Result<(), BusError> {
        match core::mem::replace(&mut self.pending, Pending::Nothing) {
            Pending::Scr => {
                // SD 2.00 + SD_SPEC3, 1-bit always, 4-bit if this card can.
                let widths = if self.four_bit_ok { 0x05 } else { 0x01 };
                let scr = [0x02, 0x30 | widths, 0x80, 0x00, 0, 0, 0, 0];
                data.copy_from_slice(scr.get(..data.len()).ok_or(BusError::Hardware)?);
            }
            Pending::Switch { set } => {
                if data.len() != 64 {
                    return Err(BusError::Hardware);
                }
                data.fill(0);
                data[13] = if self.high_speed { 0x03 } else { 0x01 };
                data[16] = if self.high_speed {
                    1
                } else if set {
                    0xF
                } else {
                    0
                };
                if set && self.high_speed {
                    self.hs_on = true;
                }
            }
            Pending::Nothing => {
                let (lba, n) = self.reading.ok_or(BusError::Timeout)?;
                data.copy_from_slice(&self.store[lba as usize % STORE]);
                self.reading = if n > 1 { Some((lba + 1, n - 1)) } else { None };
            }
        }
        *crc = ref_trailer(self.width, data);
        if self.host_width != self.width {
            // The host samples lines the card isn't driving the way it thinks.
            data.iter_mut().for_each(|b| *b ^= 0x5A);
        }
        if self.bad_read_crc > 0 {
            self.bad_read_crc -= 1;
            crc[0] ^= 0x04;
        }
        Ok(())
    }

    async fn write_data(&mut self, data: &[u8], crc: &[u8], _timeout_ms: u32) -> Result<u8, BusError> {
        let (lba, n) = self.writing.ok_or(BusError::Timeout)?;
        let expected = ref_trailer(self.width, data);
        if crc != &expected[..self.width.crc_len()] || data.len() != BLOCK_LEN {
            return Ok(0b101);
        }
        if self.reject_writes > 0 {
            self.reject_writes -= 1;
            return Ok(0b101);
        }
        self.store[lba as usize % STORE].copy_from_slice(data);
        self.writing = if n > 1 { Some((lba + 1, n - 1)) } else { None };
        Ok(0b010)
    }

    async fn wait_busy(&mut self, _timeout_ms: u32) -> Result<(), BusError> {
        Ok(())
    }

    async fn delay_ms(&mut self, ms: u32) {
        self.delay_ms += ms;
    }
}

fn start(mock: &mut Mock, config: InitConfig) -> Result<Card, SdioError> {
    block_on(init(mock, &config))
}

fn read(card: &Card, mock: &mut Mock, lba: u32, n: usize) -> Result<Vec<[u8; BLOCK_LEN]>, SdioError> {
    let mut out = vec![[0u8; BLOCK_LEN]; n];
    block_on(card.read_blocks(mock, lba, &mut out)).map(|()| out)
}

// ---------------------------------------------------------------------------------------------------------------
// Start-up

// REQ: UI-11
#[test]
fn sdhc_card_starts_in_4_bit_high_speed() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let i = card.info;
    assert_eq!((i.rca, i.high_capacity, i.blocks), (RCA, true, 1024));
    assert_eq!((i.width, i.hz, i.high_speed), (BusWidth::Four, HIGH_SPEED_HZ, true));
    assert_eq!(&i.cid.name(), b"SU08G");
    assert!(i.scr.four_bit());
    assert!(!m.too_fast, "clock raised before the card allowed it");
    assert_eq!((m.host_width, m.host_hz), (BusWidth::Four, HIGH_SPEED_HZ));
    assert_eq!(m.count(106), 1, "ACMD6 sent once");
    assert_eq!(m.log.iter().filter(|&&(c, a)| c == 106 && a == 2).count(), 1);
    assert_eq!(m.count(6), 2, "CMD6 check, then switch");
    assert_eq!(m.count(16), 0, "no CMD16 on SDHC");
    assert_eq!(m.count(141), 4, "ACMD41 until ready");
    assert_eq!(m.delay_ms, 3 * ACMD41_POLL_MS);
    // HCS asked for, with the 3.3 V window.
    assert!(m.log.iter().any(|&(c, a)| c == 141 && a == Ocr::HCS | Ocr::VOLTAGE_33));
    assert_eq!(read(&card, &mut m, 5, 1).unwrap()[0], m.store[5]);
}

// REQ: UI-11
#[test]
fn sdsc_cards_use_byte_addresses_and_cmd16() {
    for v2 in [false, true] {
        let mut m = Mock::new(v2, false);
        let card = start(&mut m, InitConfig::DEFAULT).unwrap();
        assert!(!card.info.high_capacity, "v2 {v2}");
        assert_eq!(card.info.blocks, 1024);
        assert_eq!(m.count(16), 1);
        if !v2 {
            // A version 1 card ignores CMD8 and must not be asked for HCS.
            assert!(m.log.iter().all(|&(c, a)| c != 141 || a & Ocr::HCS == 0));
        }
        assert_eq!(card.address(3), 3 * 512);
        assert_eq!(read(&card, &mut m, 3, 2).unwrap(), m.store[3..5].to_vec());
        assert!(m.log.iter().any(|&(c, a)| c == 18 && a == 3 * 512));
    }
}

// REQ: UI-11
#[test]
fn card_without_4_bit_stays_on_one_line() {
    let mut m = Mock::sdhc();
    m.four_bit_ok = false;
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    assert_eq!(card.info.width, BusWidth::One);
    assert_eq!(m.count(106), 0, "no ACMD6");
    assert_eq!(read(&card, &mut m, 7, 3).unwrap(), m.store[7..10].to_vec());
    let data = [[0x11u8; BLOCK_LEN], [0x22; BLOCK_LEN]];
    block_on(card.write_blocks(&mut m, 20, &data)).unwrap();
    assert_eq!(m.store[20..22], data);

    let mut m = Mock::sdhc();
    let card = start(
        &mut m,
        InitConfig {
            four_bit: false,
            ..InitConfig::DEFAULT
        },
    )
    .unwrap();
    assert_eq!((card.info.width, m.count(106)), (BusWidth::One, 0));
}

// REQ: UI-11
#[test]
fn high_speed_only_when_both_sides_can() {
    let mut m = Mock::sdhc();
    m.high_speed = false;
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    assert_eq!((card.info.hz, card.info.high_speed), (DEFAULT_SPEED_HZ, false));
    assert_eq!(m.count(6), 1, "checked, not switched");
    assert!(!m.too_fast);

    let mut m = Mock::sdhc();
    let card = start(
        &mut m,
        InitConfig {
            four_bit: true,
            max_hz: 24_000_000,
        },
    )
    .unwrap();
    assert_eq!((card.info.hz, m.host_hz, m.count(6)), (24_000_000, 24_000_000, 0));
}

// REQ: UI-11
#[test]
fn start_up_failures_are_reported() {
    let mut m = Mock::sdhc();
    m.present = false;
    assert_eq!(start(&mut m, InitConfig::DEFAULT), Err(SdioError::NoCard));

    let mut m = Mock::sdhc();
    m.busy_polls = u32::MAX;
    assert_eq!(start(&mut m, InitConfig::DEFAULT), Err(SdioError::InitTimeout));
    assert_eq!(m.count(141), ACMD41_TRIES as usize);
    assert_eq!(m.delay_ms, (ACMD41_TRIES - 1) * ACMD41_POLL_MS);

    let mut m = Mock::sdhc();
    m.bad_echo = true;
    assert_eq!(start(&mut m, InitConfig::DEFAULT), Err(SdioError::Voltage));

    let mut m = Mock::sdhc();
    m.bad_resp_crc = 1;
    assert_eq!(
        start(&mut m, InitConfig::DEFAULT),
        Err(SdioError::ResponseCrc { cmd: 8 })
    );

    let mut m = Mock::sdhc();
    m.timeouts_on = Some((2, 1));
    assert_eq!(
        start(&mut m, InitConfig::DEFAULT),
        Err(SdioError::Bus(BusError::Timeout))
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Reading and writing

// REQ: UI-11
#[test]
fn blocks_written_read_back() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let one = [noise(7, BLOCK_LEN).try_into().unwrap()];
    block_on(card.write_blocks(&mut m, 2, &one)).unwrap();
    assert_eq!(m.count(24), 1);
    let five: Vec<[u8; BLOCK_LEN]> = (0..5).map(|i| noise(i + 50, BLOCK_LEN).try_into().unwrap()).collect();
    block_on(card.write_blocks(&mut m, 10, &five)).unwrap();
    assert_eq!(m.count(25), 1);
    assert!(
        m.log.iter().any(|&(c, a)| c == 123 && a == 5),
        "ACMD23 with the block count"
    );
    assert_eq!(m.count(12), 1, "CMD12 ends the multi-block write");
    assert_eq!(read(&card, &mut m, 2, 1).unwrap(), one.to_vec());
    assert_eq!(read(&card, &mut m, 10, 5).unwrap(), five);
    assert_eq!(m.count(18), 1);
    assert_eq!(m.count(12), 2, "and the multi-block read");
}

// REQ: UI-11
#[test]
fn data_crc_errors_are_retried() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    m.bad_read_crc = 1;
    assert_eq!(read(&card, &mut m, 4, 3).unwrap(), m.store[4..7].to_vec());
    assert_eq!(m.count(18), 2, "read again after the bad block");

    m.bad_read_crc = 100;
    assert_eq!(read(&card, &mut m, 4, 1), Err(SdioError::DataCrc));
    assert_eq!(m.count(17), TRIES as usize);
}

// REQ: UI-11
#[test]
fn command_timeouts_and_response_crc_errors_are_retried() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    m.timeouts_on = Some((17, 1));
    assert_eq!(read(&card, &mut m, 1, 1).unwrap()[0], m.store[1]);
    assert_eq!(m.count(17), 2);
    m.bad_resp_crc = 1;
    assert_eq!(read(&card, &mut m, 1, 1).unwrap()[0], m.store[1]);
    m.timeouts_on = Some((17, 100));
    assert_eq!(read(&card, &mut m, 1, 1), Err(SdioError::Bus(BusError::Timeout)));
}

// REQ: UI-11
#[test]
fn rejected_writes_are_retried() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let data = [[0xA5u8; BLOCK_LEN]; 3];
    m.reject_writes = 1;
    block_on(card.write_blocks(&mut m, 30, &data)).unwrap();
    assert_eq!(m.store[30..33], data);
    assert_eq!(m.count(25), 2);

    m.reject_writes = 100;
    let err = block_on(card.write_blocks(&mut m, 30, &data[..1]));
    assert_eq!(err, Err(SdioError::WriteRejected { token: 0b101 }));
}

// REQ: UI-11
#[test]
fn a_bus_left_at_the_wrong_width_fails_the_crc() {
    let mut m = Mock::sdhc();
    let mut card = start(&mut m, InitConfig::DEFAULT).unwrap();
    card.info.width = BusWidth::One;
    m.host_width = BusWidth::One;
    assert_eq!(read(&card, &mut m, 0, 1), Err(SdioError::DataCrc));
}

// REQ: UI-11
#[test]
fn requests_past_the_end_send_nothing() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let before = m.log.len();
    assert_eq!(read(&card, &mut m, 1023, 2), Err(SdioError::OutOfRange));
    assert_eq!(read(&card, &mut m, u32::MAX, 1), Err(SdioError::OutOfRange));
    assert_eq!(read(&card, &mut m, 0, 0), Err(SdioError::OutOfRange));
    assert_eq!(
        block_on(card.write_blocks(&mut m, 1024, &[[0; BLOCK_LEN]])),
        Err(SdioError::OutOfRange)
    );
    assert_eq!(m.log.len(), before);
    assert!(read(&card, &mut m, 1023, 1).is_ok());
}

// ---------------------------------------------------------------------------------------------------------------
// Reads kept open (ReadStream)

fn stream_read(s: &mut ReadStream, card: &Card, m: &mut Mock, lba: u32) -> Result<[u8; BLOCK_LEN], SdioError> {
    let mut out = [0u8; BLOCK_LEN];
    block_on(s.read(card, m, lba, &mut out)).map(|()| out)
}

// REQ: UI-11
#[test]
fn reads_that_follow_on_share_one_cmd18() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = ReadStream::new();
    for lba in 10..20 {
        assert_eq!(stream_read(&mut s, &card, &mut m, lba).unwrap(), m.store[lba as usize]);
    }
    assert_eq!(m.count(18), 1, "one CMD18 for ten blocks in a row");
    assert_eq!(m.count(17), 0);
    assert_eq!(m.count(12), 0, "still open");
    assert!(s.is_open());

    // A jump ends it and opens another.
    assert_eq!(stream_read(&mut s, &card, &mut m, 3).unwrap(), m.store[3]);
    assert_eq!((m.count(12), m.count(18)), (1, 2));
    assert_eq!(stream_read(&mut s, &card, &mut m, 4).unwrap(), m.store[4]);
    assert_eq!(m.count(18), 2);

    // Closing sends CMD12 once; the card then takes other commands.
    block_on(s.close(&card, &mut m)).unwrap();
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.count(12), 2);
    assert!(!s.is_open());
    let one = [noise(9, BLOCK_LEN).try_into().unwrap()];
    block_on(card.write_blocks(&mut m, 5, &one)).unwrap();
    assert_eq!(stream_read(&mut s, &card, &mut m, 5).unwrap(), one[0]);
}

// REQ: UI-11
#[test]
fn an_open_read_recovers_from_crc_errors_and_ends_at_the_last_block() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = ReadStream::new();
    assert!(stream_read(&mut s, &card, &mut m, 20).is_ok());
    m.bad_read_crc = 1;
    assert_eq!(stream_read(&mut s, &card, &mut m, 21).unwrap(), m.store[21]);
    assert!(!s.is_open(), "closed after the error");
    assert_eq!(stream_read(&mut s, &card, &mut m, 22).unwrap(), m.store[22]);
    m.bad_read_crc = 100;
    assert_eq!(stream_read(&mut s, &card, &mut m, 30), Err(SdioError::DataCrc));
    m.bad_read_crc = 0;

    // The card's last block (1023) ends the read with CMD12; past the end nothing is sent.
    let before = m.count(12);
    assert_eq!(stream_read(&mut s, &card, &mut m, 1022).unwrap(), m.store[1022 % 64]);
    assert_eq!(stream_read(&mut s, &card, &mut m, 1023).unwrap(), m.store[1023 % 64]);
    assert!(!s.is_open());
    assert_eq!(
        m.count(12),
        before + 1,
        "after the last block (none was open before 1022)"
    );
    let log = m.log.len();
    assert_eq!(stream_read(&mut s, &card, &mut m, 1024), Err(SdioError::OutOfRange));
    assert_eq!(m.log.len(), log);
}

// ---------------------------------------------------------------------------------------------------------------
// Writes kept open (WriteStream)

fn stream_write(s: &mut WriteStream, card: &Card, m: &mut Mock, lba: u32, seed: u32) -> Result<(), SdioError> {
    let data: [u8; BLOCK_LEN] = noise(seed, BLOCK_LEN).try_into().unwrap();
    block_on(s.write(card, m, lba, &data))
}

fn block(seed: u32) -> [u8; BLOCK_LEN] {
    noise(seed, BLOCK_LEN).try_into().unwrap()
}

// REQ: UI-11
#[test]
fn writes_that_follow_on_share_one_cmd25() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = WriteStream::new();
    s.begin(&card, 10, 8).unwrap();
    let log = m.log.len();
    assert!(!s.is_open(), "begin sends nothing");
    assert_eq!(m.log.len(), log);
    for lba in 10..18 {
        stream_write(&mut s, &card, &mut m, lba, lba + 500).unwrap();
    }
    assert_eq!(m.count(25), 1, "one CMD25 for eight blocks in a row");
    assert_eq!(m.count(24), 0);
    assert!(m.log.contains(&(123, 8)), "ACMD23 with the run's length");
    assert_eq!(m.count(12), 0, "still open");
    assert!(s.is_open());
    let status_before = m.count(13);
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.count(12), 1, "CMD12 ends it");
    assert!(m.count(13) > status_before, "and CMD13 checks the card's status");
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.count(12), 1, "closing twice sends nothing more");
    for lba in 10..18u32 {
        assert_eq!(m.store[lba as usize], block(lba + 500));
    }

    // A block outside the announced run opens a write of its own, without a pre-erase.
    let acmd23 = m.count(123);
    stream_write(&mut s, &card, &mut m, 40, 1).unwrap();
    stream_write(&mut s, &card, &mut m, 41, 2).unwrap();
    // A jump back ends it and opens another.
    stream_write(&mut s, &card, &mut m, 20, 3).unwrap();
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.count(123), acmd23);
    assert_eq!((m.count(25), m.count(12)), (3, 3));
    assert_eq!(m.store[40], block(1));
    assert_eq!(m.store[41], block(2));
    assert_eq!(m.store[20], block(3));

    // Reads see what was written, and a write closes nothing it doesn't own.
    assert_eq!(
        read(&card, &mut m, 10, 8).unwrap(),
        (10..18).map(|l| block(l + 500)).collect::<Vec<_>>()
    );
}

// REQ: UI-11
#[test]
fn an_open_write_recovers_from_rejected_blocks() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = WriteStream::new();
    s.begin(&card, 30, 6).unwrap();
    stream_write(&mut s, &card, &mut m, 30, 1).unwrap();
    stream_write(&mut s, &card, &mut m, 31, 2).unwrap();
    m.reject_writes = 1;
    stream_write(&mut s, &card, &mut m, 32, 3).unwrap();
    assert_eq!(s.recovered, 1);
    assert_eq!(s.last_error, Some(SdioError::WriteRejected { token: 0b101 }));
    assert_eq!(m.count(24), 1, "the rejected block written again on its own");
    assert!(!s.is_open());
    // The rest of the run opens a new CMD25, pre-erasing what is left of it.
    stream_write(&mut s, &card, &mut m, 33, 4).unwrap();
    assert!(m.log.contains(&(123, 3)), "ACMD23 for blocks 33–35");
    stream_write(&mut s, &card, &mut m, 34, 5).unwrap();
    stream_write(&mut s, &card, &mut m, 35, 6).unwrap();
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.count(25), 2);
    for (i, lba) in (30..36).enumerate() {
        assert_eq!(m.store[lba], block(i as u32 + 1), "block {lba}");
    }

    // A block the card keeps refusing fails, never silently.
    s.begin(&card, 50, 2).unwrap();
    m.reject_writes = 100;
    assert_eq!(
        stream_write(&mut s, &card, &mut m, 50, 9),
        Err(SdioError::WriteRejected { token: 0b101 })
    );
    assert_ne!(m.store[50], block(9));
}

// REQ: UI-11
#[test]
fn closing_a_write_reports_errors_found_while_programming() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = WriteStream::new();
    s.begin(&card, 5, 2).unwrap();
    stream_write(&mut s, &card, &mut m, 5, 1).unwrap();
    stream_write(&mut s, &card, &mut m, 6, 2).unwrap();
    m.program_error = 1 << 19; // ERROR: a general error while programming
    let r = block_on(s.close(&card, &mut m));
    assert!(
        matches!(r, Err(SdioError::CardStatus { cmd: 13, status }) if status & (1 << 19) != 0),
        "{r:?}"
    );
    assert!(!s.is_open());

    // An open write left by an earlier run reports its error at the next block, not later.
    s.begin(&card, 7, 2).unwrap();
    stream_write(&mut s, &card, &mut m, 7, 1).unwrap();
    m.program_error = 1 << 19;
    assert!(matches!(
        stream_write(&mut s, &card, &mut m, 60, 2),
        Err(SdioError::CardStatus { .. })
    ));
}

// REQ: UI-11
#[test]
fn an_open_write_ends_at_the_cards_last_block() {
    let mut m = Mock::sdhc();
    let card = start(&mut m, InitConfig::DEFAULT).unwrap();
    let mut s = WriteStream::new();
    assert_eq!(s.begin(&card, 1023, 2), Err(SdioError::OutOfRange));
    s.begin(&card, 1022, 2).unwrap();
    stream_write(&mut s, &card, &mut m, 1022, 1).unwrap();
    stream_write(&mut s, &card, &mut m, 1023, 2).unwrap();
    assert!(!s.is_open(), "nothing can follow the last block");
    assert_eq!(m.count(12), 1);
    let log = m.log.len();
    assert_eq!(stream_write(&mut s, &card, &mut m, 1024, 3), Err(SdioError::OutOfRange));
    block_on(s.close(&card, &mut m)).unwrap();
    assert_eq!(m.log.len(), log, "past the end nothing is sent");
    assert_eq!(m.store[1022 % STORE], block(1));
    assert_eq!(m.store[1023 % STORE], block(2));
}

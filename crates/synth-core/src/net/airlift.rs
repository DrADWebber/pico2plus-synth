// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SPI command frames of Adafruit's nina-fw ("AirLift"), the firmware of the Fruit Jam's ESP32-C6 Wi-Fi
//! co-processor (PLAN M8.23, REQ NET-1). Pure bytes: the firmware's driver does the chip select and BUSY handshake
//! and moves the bytes; this writes request frames into a buffer and parses reply frames that arrive in pieces of
//! any size. No heap: a reply's parameters are kept in the caller's buffer.

use super::Writer;

/// First byte of every frame.
pub const START_CMD: u8 = 0xE0;
/// Last byte of every frame (before the padding).
pub const END_CMD: u8 = 0xEE;
/// What nina-fw sends instead of `START_CMD` when it has no handler for a command (`EF 00 EE`).
pub const ERR_CMD: u8 = 0xEF;
/// Set in the command byte of a reply.
pub const REPLY_FLAG: u8 = 0x80;
/// nina-fw's SPI buffer (`SPI_MAX_DMA_LEN`, 4096 − 4): no frame, padding included, may be longer.
pub const MAX_FRAME: usize = 4092;
/// The most parameters a reply may have (a network scan has one per network).
pub const MAX_PARAMS: usize = 64;
/// Bytes other than `START_CMD` skipped before a reply's start (as CircuitPython's `_wait_spi_char`).
pub const MAX_SKIP: u8 = 10;

/// How a parameter's length is sent: one byte, or two bytes big-endian (`SEND_DATA_TCP`, `GET_DATABUF_TCP`,
/// `INSERT_DATABUF` requests, and the `GET_DATABUF_TCP` reply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LenWidth {
    Byte,
    Word,
}

/// Writes the request frame for `cmd` with `params` into `buf`: `E0`, `cmd` (bit 7 cleared), the parameter count,
/// each parameter as its length (1 or 2 bytes, `width`) and its bytes, `EE`, then `00` bytes up to a multiple of 4.
/// Returns the frame's length, or `None` if it doesn't fit in `buf` or in `MAX_FRAME`, a parameter is too long for
/// its length field, or there are more than 255 parameters.
pub fn write_request(buf: &mut [u8], cmd: u8, params: &[&[u8]], width: LenWidth) -> Option<usize> {
    let count = u8::try_from(params.len()).ok()?;
    let mut w = Writer::new(buf);
    w.push(&[START_CMD, cmd & !REPLY_FLAG, count]);
    for p in params {
        match width {
            LenWidth::Byte => w.push(&[u8::try_from(p.len()).ok()?]),
            LenWidth::Word => w.push(&u16::try_from(p.len()).ok()?.to_be_bytes()),
        }
        w.push(p);
    }
    w.push(&[END_CMD]);
    let len = w.finish()?;
    let padded = len.next_multiple_of(4);
    if padded > MAX_FRAME {
        return None;
    }
    buf.get_mut(len..padded)?.fill(0);
    Some(padded)
}

/// Why a reply was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyError {
    /// nina-fw answered `ERR_CMD`: it has no such command.
    ErrCmd,
    /// More than `MAX_SKIP` bytes came before `START_CMD`.
    NoStart,
    /// The command byte (given) isn't the expected command with `REPLY_FLAG`.
    WrongCommand(u8),
    /// The reply announced more than `MAX_PARAMS` parameters (given).
    TooManyParams(u8),
    /// The parameters don't fit in the caller's buffer.
    TooLong,
    /// The byte after the last parameter (given) isn't `END_CMD`.
    NoEnd(u8),
    /// The bytes ended before `END_CMD` (only from `parse`).
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Command,
    Count,
    LenHigh,
    LenLow,
    Data,
    End,
    Done,
    Failed(ReplyError),
}

/// Parses one reply frame, fed in pieces of any size. The parameters' bytes go one after another into the
/// caller's `data` buffer.
pub struct ReplyParser<'d> {
    cmd: u8,
    width: LenWidth,
    data: &'d mut [u8],
    state: State,
    skipped: u8,
    count: u8,
    index: u8,
    left: usize,
    used: usize,
    ends: [usize; MAX_PARAMS],
}

impl<'d> ReplyParser<'d> {
    /// A parser for the reply to `cmd`, whose parameter lengths are `width`; parameters are kept in `data`.
    pub fn new(cmd: u8, width: LenWidth, data: &'d mut [u8]) -> Self {
        ReplyParser {
            cmd,
            width,
            data,
            state: State::Start,
            skipped: 0,
            count: 0,
            index: 0,
            left: 0,
            used: 0,
            ends: [0; MAX_PARAMS],
        }
    }

    /// Reads `input`. `Ok(None)`: all of it was used and the reply isn't complete yet. `Ok(Some(n))`: the reply
    /// ended (its `END_CMD`) after `n` bytes of `input`; the rest is padding (a complete parser returns
    /// `Ok(Some(0))`). `Err`: the reply is refused, and every later call returns the same error.
    pub fn feed(&mut self, input: &[u8]) -> Result<Option<usize>, ReplyError> {
        for (i, &b) in input.iter().enumerate() {
            match self.state {
                State::Done => return Ok(Some(i)),
                State::Failed(e) => return Err(e),
                _ => self.state = self.step(b),
            }
        }
        match self.state {
            State::Done => Ok(Some(input.len())),
            State::Failed(e) => Err(e),
            _ => Ok(None),
        }
    }

    fn step(&mut self, b: u8) -> State {
        match self.state {
            State::Start => match b {
                START_CMD => State::Command,
                ERR_CMD => State::Failed(ReplyError::ErrCmd),
                _ if self.skipped < MAX_SKIP => {
                    self.skipped += 1;
                    State::Start
                }
                _ => State::Failed(ReplyError::NoStart),
            },
            State::Command => {
                if b == self.cmd | REPLY_FLAG {
                    State::Count
                } else {
                    State::Failed(ReplyError::WrongCommand(b))
                }
            }
            State::Count => {
                if usize::from(b) > MAX_PARAMS {
                    return State::Failed(ReplyError::TooManyParams(b));
                }
                self.count = b;
                self.next_param()
            }
            State::LenHigh => {
                self.left = usize::from(b) << 8;
                State::LenLow
            }
            State::LenLow => {
                self.left |= usize::from(b);
                if self.left > self.data.len() - self.used {
                    return State::Failed(ReplyError::TooLong);
                }
                self.end_param_if_full()
            }
            State::Data => {
                if let Some(slot) = self.data.get_mut(self.used) {
                    *slot = b;
                }
                self.used += 1;
                self.left -= 1;
                self.end_param_if_full()
            }
            State::End => {
                if b == END_CMD {
                    State::Done
                } else {
                    State::Failed(ReplyError::NoEnd(b))
                }
            }
            State::Done | State::Failed(_) => self.state,
        }
    }

    /// After a length or a data byte: the next parameter (or the end) once the current one is complete.
    fn end_param_if_full(&mut self) -> State {
        if self.left > 0 {
            return State::Data;
        }
        if let Some(end) = self.ends.get_mut(usize::from(self.index)) {
            *end = self.used;
        }
        self.index += 1;
        self.next_param()
    }

    fn next_param(&self) -> State {
        if self.index == self.count {
            State::End
        } else if self.width == LenWidth::Word {
            State::LenHigh
        } else {
            State::LenLow
        }
    }

    /// The reply is complete (its `END_CMD` has been read).
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// The parameters read completely so far (all of them once `is_done`).
    pub fn count(&self) -> usize {
        usize::from(self.index)
    }

    /// Parameter `i` (from 0), once read completely; `None` otherwise.
    pub fn param(&self, i: usize) -> Option<&[u8]> {
        if i >= self.count() {
            return None;
        }
        let start = if i == 0 { 0 } else { *self.ends.get(i - 1)? };
        let end = *self.ends.get(i)?;
        self.data.get(start..end)
    }
}

/// Parses a whole reply to `cmd` from `bytes` (padding after `END_CMD` is ignored); parameters are kept in `data`.
/// `ReplyError::Truncated` if `bytes` end before `END_CMD`.
pub fn parse<'d>(cmd: u8, width: LenWidth, bytes: &[u8], data: &'d mut [u8]) -> Result<ReplyParser<'d>, ReplyError> {
    let mut p = ReplyParser::new(cmd, width, data);
    match p.feed(bytes)? {
        Some(_) => Ok(p),
        None => Err(ReplyError::Truncated),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a request into a 64-byte buffer filled with 0xAA; returns the buffer and the length.
    fn request(cmd: u8, params: &[&[u8]], width: LenWidth) -> ([u8; 64], Option<usize>) {
        let mut buf = [0xAA; 64];
        let n = write_request(&mut buf, cmd, params, width);
        (buf, n)
    }

    /// Feeds `parts` in order to a new parser for `cmd`; returns each call's result and the parser.
    fn feed_parts<'d>(
        cmd: u8,
        width: LenWidth,
        parts: &[&[u8]],
        data: &'d mut [u8],
    ) -> (Vec<Result<Option<usize>, ReplyError>>, ReplyParser<'d>) {
        let mut p = ReplyParser::new(cmd, width, data);
        let results = parts.iter().map(|part| p.feed(part)).collect();
        (results, p)
    }

    /// The reply to a scan (0x27): three SSIDs, the second empty, then padding. 20 bytes, `END_CMD` at index 16.
    const SCAN: [u8; 20] = [
        0xE0, 0xA7, 0x03, 0x04, b'h', b'o', b'm', b'e', 0x00, 0x06, b'c', b'a', b'f', b'e', b'!', b'!', 0xEE, 0x00,
        0x00, 0x00,
    ];

    // REQ: NET-1
    #[test]
    fn requests_without_params() {
        let (buf, n) = request(0x37, &[], LenWidth::Byte);
        assert_eq!(n, Some(4));
        assert_eq!(&buf[..5], [0xE0, 0x37, 0x00, 0xEE, 0xAA]);
        let (buf, n) = request(0xB7, &[], LenWidth::Byte);
        assert_eq!(n, Some(4));
        assert_eq!(&buf[..4], [0xE0, 0x37, 0x00, 0xEE]);
        let (buf, n) = request(0x20, &[], LenWidth::Word);
        assert_eq!(n, Some(4));
        assert_eq!(&buf[..4], [0xE0, 0x20, 0x00, 0xEE]);
    }

    // REQ: NET-1
    #[test]
    fn requests_with_byte_lengths() {
        let (buf, n) = request(0x11, &[b"net", b"secret12"], LenWidth::Byte);
        assert_eq!(n, Some(20));
        assert_eq!(
            &buf[..21],
            [
                0xE0, 0x11, 0x02, 0x03, b'n', b'e', b't', 0x08, b's', b'e', b'c', b'r', b'e', b't', b'1', b'2', 0xEE,
                0x00, 0x00, 0x00, 0xAA
            ]
        );
        let (buf, n) = request(0x2E, &[&[3]], LenWidth::Byte);
        assert_eq!(n, Some(8));
        assert_eq!(&buf[..9], [0xE0, 0x2E, 0x01, 0x01, 0x03, 0xEE, 0x00, 0x00, 0xAA]);
    }

    // REQ: NET-1
    #[test]
    fn requests_with_word_lengths() {
        let (buf, n) = request(0x44, &[&[3], b"hello"], LenWidth::Word);
        assert_eq!(n, Some(16));
        assert_eq!(
            &buf[..17],
            [
                0xE0, 0x44, 0x02, 0x00, 0x01, 0x03, 0x00, 0x05, b'h', b'e', b'l', b'l', b'o', 0xEE, 0x00, 0x00, 0xAA
            ]
        );
        let (buf, n) = request(0x45, &[&[3], &[0x00, 0x10]], LenWidth::Word);
        assert_eq!(n, Some(12));
        assert_eq!(
            &buf[..13],
            [
                0xE0, 0x45, 0x02, 0x00, 0x01, 0x03, 0x00, 0x02, 0x00, 0x10, 0xEE, 0x00, 0xAA
            ]
        );
        let long = [0x55; 300];
        let mut big = [0xAA; 320];
        assert_eq!(write_request(&mut big, 0x46, &[&long], LenWidth::Word), Some(308));
        assert_eq!(&big[..6], [0xE0, 0x46, 0x01, 0x01, 0x2C, 0x55]);
        assert_eq!(&big[304..309], [0x55, 0xEE, 0x00, 0x00, 0xAA]);
    }

    // REQ: NET-1
    #[test]
    fn requests_are_padded_to_four_bytes() {
        let data = [7u8; 8];
        for (n, len) in [(0, 8), (1, 8), (2, 8), (3, 8), (4, 12), (7, 12), (8, 16)] {
            let (buf, m) = request(0x34, &[&data[..n]], LenWidth::Byte);
            assert_eq!(m, Some(len));
            assert_eq!(buf[4 + n], 0xEE);
            assert!(buf[5 + n..len].iter().all(|&b| b == 0x00));
            assert_eq!(buf[len], 0xAA);
        }
        for (n, len) in [(0, 8), (2, 8), (3, 12), (6, 12), (7, 16)] {
            let (_, m) = request(0x34, &[&data[..n]], LenWidth::Word);
            assert_eq!(m, Some(len));
        }
    }

    // REQ: NET-1
    #[test]
    fn requests_that_dont_fit() {
        let params: [&[u8]; 2] = [b"net", b"secret12"];
        let mut buf = [0u8; 20];
        assert_eq!(write_request(&mut buf[..19], 0x11, &params, LenWidth::Byte), None);
        assert_eq!(write_request(&mut buf[..17], 0x11, &params, LenWidth::Byte), None);
        assert_eq!(write_request(&mut buf, 0x11, &params, LenWidth::Byte), Some(20));
        assert_eq!(write_request(&mut buf[..3], 0x37, &[], LenWidth::Byte), None);
        let mut big = [0u8; 5000];
        let long = [1u8; 4087];
        assert_eq!(
            write_request(&mut big, 0x34, &[&long[..255]], LenWidth::Byte),
            Some(260)
        );
        assert_eq!(write_request(&mut big, 0x34, &[&long[..256]], LenWidth::Byte), None);
        assert_eq!(
            write_request(&mut big, 0x34, &[&long[..256]], LenWidth::Word),
            Some(264)
        );
        assert_eq!(
            write_request(&mut big, 0x34, &[&long[..4086]], LenWidth::Word),
            Some(4092)
        );
        assert_eq!(write_request(&mut big, 0x34, &[&long], LenWidth::Word), None);
        let empty: [&[u8]; 256] = [&[]; 256];
        assert_eq!(write_request(&mut big, 0x34, &empty[..255], LenWidth::Byte), Some(260));
        assert_eq!(write_request(&mut big, 0x34, &empty, LenWidth::Byte), None);
    }

    // REQ: NET-1
    #[test]
    fn a_reply_with_byte_lengths() {
        let bytes = [
            0xE0, 0xA1, 0x03, 0x04, 192, 168, 1, 23, 0x04, 255, 255, 255, 0, 0x04, 192, 168, 1, 1, 0xEE, 0x00,
        ];
        let mut data = [0u8; 16];
        let (results, p) = feed_parts(0x21, LenWidth::Byte, &[&bytes], &mut data);
        assert_eq!(results, vec![Ok(Some(19))]);
        assert!(p.is_done());
        assert_eq!(p.count(), 3);
        assert_eq!(p.param(0), Some(&[192, 168, 1, 23][..]));
        assert_eq!(p.param(1), Some(&[255, 255, 255, 0][..]));
        assert_eq!(p.param(2), Some(&[192, 168, 1, 1][..]));
        assert_eq!(p.param(3), None);
        let mut data = [0u8; 16];
        let p = parse(0xA1, LenWidth::Byte, &bytes, &mut data).unwrap();
        assert_eq!(p.param(2), Some(&[192, 168, 1, 1][..]));
    }

    // REQ: NET-1
    #[test]
    fn replies_with_word_lengths_and_none() {
        let mut data = [0u8; 8];
        let p = parse(
            0x45,
            LenWidth::Word,
            &[0xE0, 0xC5, 0x01, 0x00, 0x05, b'h', b'e', b'l', b'l', b'o', 0xEE, 0x00],
            &mut data,
        )
        .unwrap();
        assert_eq!(p.count(), 1);
        assert_eq!(p.param(0), Some(&b"hello"[..]));
        let mut data = [0u8; 8];
        let p = parse(0x45, LenWidth::Word, &[0xE0, 0xC5, 0x01, 0x00, 0x00, 0xEE], &mut data).unwrap();
        assert_eq!(p.count(), 1);
        assert_eq!(p.param(0), Some(&b""[..]));
        let mut data = [0u8; 300];
        let mut bytes = [0u8; 266];
        bytes[..5].copy_from_slice(&[0xE0, 0xC5, 0x01, 0x01, 0x04]);
        for i in 0..260 {
            bytes[5 + i] = i as u8;
        }
        bytes[265] = 0xEE;
        let p = parse(0x45, LenWidth::Word, &bytes, &mut data).unwrap();
        let p0 = p.param(0).unwrap();
        assert_eq!(p0.len(), 260);
        assert_eq!(p0[259], 3);
        let mut data = [0u8; 8];
        let p = parse(0x2D, LenWidth::Byte, &[0xE0, 0xAD, 0x00, 0xEE], &mut data).unwrap();
        assert!(p.is_done());
        assert_eq!(p.count(), 0);
        assert_eq!(p.param(0), None);
    }

    // REQ: NET-1
    #[test]
    fn every_split_gives_the_same_reply() {
        for k in 0..=20 {
            let mut data = [0u8; 16];
            let (results, p) = feed_parts(0x27, LenWidth::Byte, &[&SCAN[..k], &SCAN[k..]], &mut data);
            let expected = if k <= 16 {
                vec![Ok(None), Ok(Some(17 - k))]
            } else {
                vec![Ok(Some(17)), Ok(Some(0))]
            };
            assert_eq!(results, expected);
            assert_eq!(p.count(), 3);
            assert_eq!(p.param(0), Some(&b"home"[..]));
            assert_eq!(p.param(1), Some(&b""[..]));
            assert_eq!(p.param(2), Some(&b"cafe!!"[..]));
        }
        let mut data = [0u8; 16];
        let mut p = ReplyParser::new(0x27, LenWidth::Byte, &mut data);
        for (i, part) in SCAN.chunks(1).enumerate() {
            let expected = if i < 16 {
                Ok(None)
            } else if i == 16 {
                Ok(Some(1))
            } else {
                Ok(Some(0))
            };
            assert_eq!(p.feed(part), expected);
        }
        assert_eq!(p.param(2), Some(&b"cafe!!"[..]));
    }

    // REQ: NET-1
    #[test]
    fn params_appear_when_complete() {
        let mut data = [0u8; 16];
        let mut p = ReplyParser::new(0x27, LenWidth::Byte, &mut data);
        assert_eq!(p.feed(&SCAN[..7]), Ok(None));
        assert_eq!((p.count(), p.param(0)), (0, None));
        assert_eq!(p.feed(&SCAN[7..8]), Ok(None));
        assert_eq!((p.count(), p.param(0)), (1, Some(&b"home"[..])));
        assert_eq!(p.feed(&SCAN[8..16]), Ok(None));
        assert_eq!((p.count(), p.param(2)), (3, Some(&b"cafe!!"[..])));
        assert!(!p.is_done());
        for k in 0..17 {
            let mut data = [0u8; 16];
            assert_eq!(
                parse(0x27, LenWidth::Byte, &SCAN[..k], &mut data).err(),
                Some(ReplyError::Truncated)
            );
        }
    }

    // REQ: NET-1
    #[test]
    fn leading_bytes_are_skipped() {
        let mut bytes = [0u8; 16];
        bytes[..10].fill(0xFF);
        bytes[10..].copy_from_slice(&[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE]);
        let mut data = [0u8; 8];
        let p = parse(0x20, LenWidth::Byte, &bytes, &mut data).unwrap();
        assert_eq!(p.param(0), Some(&[3][..]));
        let mut data = [0u8; 8];
        let (results, _) = feed_parts(0x20, LenWidth::Byte, &[&bytes[..4], &bytes[4..]], &mut data);
        assert_eq!(results, vec![Ok(None), Ok(Some(12))]);
        let mut bytes = [0u8; 17];
        bytes[..11].fill(0x00);
        bytes[11..].copy_from_slice(&[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE]);
        let mut data = [0u8; 8];
        assert_eq!(
            parse(0x20, LenWidth::Byte, &bytes, &mut data).err(),
            Some(ReplyError::NoStart)
        );
    }

    // REQ: NET-1
    #[test]
    fn refused_replies() {
        let cases: [(&[u8], ReplyError); 6] = [
            (&[0xEF, 0x00, 0xEE, 0x00], ReplyError::ErrCmd),
            (&[0xFF, 0xFF, 0xEF, 0x00, 0xEE], ReplyError::ErrCmd),
            (&[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE], ReplyError::WrongCommand(0xA0)),
            (&[0xE0, 0x21, 0x00, 0xEE], ReplyError::WrongCommand(0x21)),
            (&[0xE0, 0xA1, 0x01, 0x01, 0x03, 0x00], ReplyError::NoEnd(0x00)),
            (&[0xE0, 0xA1, 0x00, 0xEF], ReplyError::NoEnd(0xEF)),
        ];
        for (bytes, err) in cases {
            let mut data = [0u8; 8];
            let (results, _) = feed_parts(0x21, LenWidth::Byte, &[bytes, &[0xE0, 0xA1, 0x00, 0xEE]], &mut data);
            assert_eq!(results, vec![Err(err), Err(err)]);
        }
    }

    // REQ: NET-1
    #[test]
    fn too_many_params_or_bytes() {
        let mut bytes = [0u8; 132];
        bytes[0] = 0xE0;
        bytes[1] = 0xA7;
        bytes[2] = 64;
        for i in 0..64_u8 {
            bytes[3 + 2 * usize::from(i)] = 0x01;
            bytes[4 + 2 * usize::from(i)] = i;
        }
        bytes[131] = 0xEE;
        let mut data = [0u8; 64];
        let p = parse(0x27, LenWidth::Byte, &bytes, &mut data).unwrap();
        assert_eq!(p.count(), 64);
        assert_eq!(p.param(63), Some(&[63][..]));
        bytes[2] = 65;
        let mut data = [0u8; 64];
        assert_eq!(
            parse(0x27, LenWidth::Byte, &bytes, &mut data).err(),
            Some(ReplyError::TooManyParams(65))
        );
        let two = [0xE0, 0xAB, 0x02, 0x02, b'a', b'b', 0x02, b'c', b'd', 0xEE];
        let three = [0xE0, 0xAB, 0x02, 0x02, b'a', b'b', 0x03, b'c', b'd', b'e', 0xEE];
        let mut data = [0u8; 5];
        assert!(parse(0x2B, LenWidth::Byte, &two, &mut data[..4]).is_ok());
        assert_eq!(
            parse(0x2B, LenWidth::Byte, &three, &mut data[..4]).err(),
            Some(ReplyError::TooLong)
        );
        assert_eq!(parse(0x2B, LenWidth::Byte, &three, &mut data).err(), None);
        assert_eq!(
            parse(0x2B, LenWidth::Byte, &three, &mut data).unwrap().param(1),
            Some(&b"cde"[..])
        );
        let mut data = [0u8; 255];
        assert_eq!(
            parse(0x45, LenWidth::Word, &[0xE0, 0xC5, 0x01, 0x01, 0x00], &mut data).err(),
            Some(ReplyError::TooLong)
        );
    }
}

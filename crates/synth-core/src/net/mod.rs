// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Network protocols for network audio (PLAN M8.23, REQ NET-1): an HTTP/1.1 GET client's request writer and
//! response parser (`http`), and SSDP discovery of UPnP media servers (`ssdp`). No heap, no sockets: the firmware's
//! `Net` driver moves the bytes; these only write requests into a buffer and parse what comes back, in pieces of any
//! size.

pub mod airlift;
pub mod airlift_cmd;
pub mod browse;
pub mod didl;
pub mod hls;
pub mod http;
pub mod icy;
pub mod ssdp;
pub mod stations;
pub mod stream;
pub mod ts;
pub mod upnp;

/// Appends bytes to a caller's buffer; remembers when one didn't fit.
pub(crate) struct Writer<'a> {
    buf: &'a mut [u8],
    len: usize,
    full: bool,
}

impl<'a> Writer<'a> {
    pub(crate) fn new(buf: &'a mut [u8]) -> Self {
        Writer {
            buf,
            len: 0,
            full: false,
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        match self.buf.get_mut(self.len..self.len + bytes.len()) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len += bytes.len();
            }
            None => self.full = true,
        }
    }

    /// `n` in decimal, no leading zeros.
    pub(crate) fn push_u32(&mut self, n: u32) {
        let mut digits = [0u8; 10];
        let mut i = digits.len();
        let mut n = n;
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.push(&digits[i..]);
    }

    /// The length written, or `None` if something didn't fit.
    pub(crate) fn finish(self) -> Option<usize> {
        if self.full { None } else { Some(self.len) }
    }
}

/// `line` without one trailing `\r` (a line read up to its `\n`).
pub(crate) fn strip_cr(line: &[u8]) -> &[u8] {
    match line.split_last() {
        Some((b'\r', rest)) => rest,
        _ => line,
    }
}

/// `bytes` without spaces and tabs at either end.
pub(crate) fn trim(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| *b == b' ' || *b == b'\t';
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !is_ws(b)).map_or(start, |e| e + 1);
    &bytes[start..end]
}

/// A header line split at its first `:`: (name, trimmed value). `None` if it has no `:`.
pub(crate) fn split_header(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = line.iter().position(|&b| b == b':')?;
    Some((trim(&line[..colon]), trim(&line[colon + 1..])))
}

/// A decimal number of 1–10 digits that fits a `u32`; anything else is `None`.
pub(crate) fn parse_u32(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 10 {
        return None;
    }
    let mut n: u64 = 0;
    for &d in digits {
        if !d.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u64::from(d - b'0');
    }
    u32::try_from(n).ok()
}

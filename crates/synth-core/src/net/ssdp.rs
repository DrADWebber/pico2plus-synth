// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! SSDP discovery of UPnP media servers (PLAN M8.23, REQ NET-1): the M-SEARCH request sent by UDP to
//! 239.255.255.250:1900, and the parser for one unicast reply datagram (`LOCATION`, `ST`, `USN`).

use heapless::String;

use super::{Writer, split_header, strip_cr};

/// SSDP's multicast group and port.
pub const SSDP_ADDR: [u8; 4] = [239, 255, 255, 250];
pub const SSDP_PORT: u16 = 1900;
/// The search target for media servers.
pub const MEDIA_SERVER: &str = "urn:schemas-upnp-org:device:MediaServer:1";
/// The longest `LOCATION`, `ST` or `USN` value kept.
pub const MAX_FIELD: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SsdpError {
    /// The first line isn't `HTTP/1.1 200` (a NOTIFY, an error status, or not SSDP at all).
    NotAResponse,
    MissingLocation,
    /// A kept value longer than `MAX_FIELD` or with a byte outside 0x20..=0x7E.
    BadField,
}

/// One reply's fields (`ST` and `USN` are empty when missing).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub location: String<MAX_FIELD>,
    pub st: String<MAX_FIELD>,
    pub usn: String<MAX_FIELD>,
}

/// Writes an M-SEARCH for `st` into `out`, with `MX` (the seconds servers may wait before replying) clamped to
/// 1..=5. Returns the length, or `None` if `out` is too small.
pub fn write_msearch(out: &mut [u8], st: &str, mx: u8) -> Option<usize> {
    let mut w = Writer::new(out);
    w.push(b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: ");
    w.push_u32(u32::from(mx.clamp(1, 5)));
    w.push(b"\r\nST: ");
    w.push(st.as_bytes());
    w.push(b"\r\n\r\n");
    w.finish()
}

/// Parses one reply datagram. Lines end in `\r\n` or `\n`; the headers end at the first empty line or the end of
/// the datagram; names ignore case, values are trimmed; a line without `:` is skipped; a repeated header: the last
/// one counts.
pub fn parse_reply(datagram: &[u8]) -> Result<Reply, SsdpError> {
    let mut lines = datagram.split(|&b| b == b'\n').map(strip_cr);
    let first = lines.next().unwrap_or(&[]);
    let rest = first.strip_prefix(b"HTTP/1.1 200").ok_or(SsdpError::NotAResponse)?;
    if rest.first().is_some_and(|&b| b != b' ') {
        return Err(SsdpError::NotAResponse);
    }
    let mut reply = Reply::default();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = split_header(line) else {
            continue;
        };
        let field = if name.eq_ignore_ascii_case(b"location") {
            &mut reply.location
        } else if name.eq_ignore_ascii_case(b"st") {
            &mut reply.st
        } else if name.eq_ignore_ascii_case(b"usn") {
            &mut reply.usn
        } else {
            continue;
        };
        if !value.iter().all(|b| (0x20..=0x7E).contains(b)) {
            return Err(SsdpError::BadField);
        }
        let text = core::str::from_utf8(value).map_err(|_| SsdpError::BadField)?;
        field.clear();
        field.push_str(text).map_err(|_| SsdpError::BadField)?;
    }
    if reply.location.is_empty() {
        return Err(SsdpError::MissingLocation);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: NET-1
    #[test]
    fn the_m_search_is_exact() {
        let want = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
        let mut out = [0u8; 256];
        let n = write_msearch(&mut out, MEDIA_SERVER, 2).unwrap();
        assert_eq!(n, 127);
        assert_eq!(&out[..n], want);
        let want0 = core::str::from_utf8(want).unwrap().replace("MX: 2", "MX: 1");
        let mut out = [0u8; 256];
        let n = write_msearch(&mut out, MEDIA_SERVER, 0).unwrap();
        assert_eq!(&out[..n], want0.as_bytes());
        let want9 = want0.replace("MX: 1", "MX: 5");
        let n = write_msearch(&mut out, MEDIA_SERVER, 9).unwrap();
        assert_eq!(&out[..n], want9.as_bytes());
        assert_eq!(write_msearch(&mut out[..127], MEDIA_SERVER, 2), Some(127));
        assert_eq!(write_msearch(&mut out[..126], MEDIA_SERVER, 2), None);
        assert_eq!(SSDP_ADDR, [239, 255, 255, 250]);
        assert_eq!(SSDP_PORT, 1900);
    }

    // REQ: NET-1
    #[test]
    fn a_reply_gives_location_st_and_usn() {
        const REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nEXT:\r\nlocation:  http://192.168.1.10:8200/rootDesc.xml \r\nSERVER: Linux UPnP/1.0 Example/1.0\r\nst: urn:schemas-upnp-org:device:MediaServer:1\r\nUSN: uuid:00000000-1111-2222-3333-444444444444::urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
        let r = parse_reply(REPLY).unwrap();
        assert_eq!(r.location.as_str(), "http://192.168.1.10:8200/rootDesc.xml");
        assert_eq!(r.st.as_str(), MEDIA_SERVER);
        assert_eq!(
            r.usn.as_str(),
            "uuid:00000000-1111-2222-3333-444444444444::urn:schemas-upnp-org:device:MediaServer:1"
        );
        let r = parse_reply(b"HTTP/1.1 200\nLOCATION: http://a/1\nLOCATION: http://a/2\n\nST: late\n").unwrap();
        assert_eq!(r.location.as_str(), "http://a/2");
        assert!(r.st.is_empty());
        assert!(r.usn.is_empty());
    }

    // REQ: NET-1
    #[test]
    fn other_datagrams_are_refused() {
        let not_a_response: [&[u8]; 6] = [
            b"NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nLOCATION: http://a/\r\n\r\n",
            b"M-SEARCH * HTTP/1.1\r\n\r\n",
            b"HTTP/1.1 404 Not Found\r\nLOCATION: http://a/\r\n\r\n",
            b"HTTP/1.1 200OK\r\nLOCATION: http://a/\r\n\r\n",
            b"HTTP/1.0 200 OK\r\nLOCATION: http://a/\r\n\r\n",
            b"",
        ];
        for d in not_a_response {
            assert_eq!(parse_reply(d), Err(SsdpError::NotAResponse));
        }
        let no_location: [&[u8]; 2] = [
            b"HTTP/1.1 200 OK\r\nST: x\r\n\r\nLOCATION: http://late/\r\n",
            b"HTTP/1.1 200 OK\r\nLOCATION:\r\n",
        ];
        for d in no_location {
            assert_eq!(parse_reply(d), Err(SsdpError::MissingLocation));
        }
    }

    // REQ: NET-1
    #[test]
    fn fields_have_a_size_limit_and_printable_bytes() {
        let ok = format!(
            "HTTP/1.1 200 OK\r\nUSN: {}\r\nLOCATION: http://a/\r\n\r\n",
            "u".repeat(256)
        );
        let r = parse_reply(ok.as_bytes()).unwrap();
        assert_eq!(r.usn.len(), 256);
        let big = format!(
            "HTTP/1.1 200 OK\r\nUSN: {}\r\nLOCATION: http://a/\r\n\r\n",
            "u".repeat(257)
        );
        assert_eq!(parse_reply(big.as_bytes()), Err(SsdpError::BadField));
        assert_eq!(
            parse_reply(b"HTTP/1.1 200 OK\r\nUSN: uuid:a\x01b\r\nLOCATION: http://a/\r\n\r\n"),
            Err(SsdpError::BadField)
        );
        assert_eq!(
            parse_reply(b"HTTP/1.1 200 OK\r\nUSN: uuid:\xC3\xA9\r\nLOCATION: http://a/\r\n\r\n"),
            Err(SsdpError::BadField)
        );
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nUSN: uuid: a b\r\nLOCATION: http://a/\r\n\r\n").unwrap();
        assert_eq!(r.usn.as_str(), "uuid: a b");
    }
}

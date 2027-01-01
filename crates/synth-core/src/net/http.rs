// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! HTTP/1.1 GET for network audio (PLAN M8.23, REQ NET-1): `http://` URLs, the request, and a streaming response
//! parser that takes the bytes in pieces of any size (status line, the headers we use, a body by Content-Length,
//! chunked or up to the connection's close). No heap: the header line buffer and `Location` are fixed arrays.

use heapless::String;

use super::{Writer, parse_u32, split_header, strip_cr, trim};

/// The longest status or header line, in bytes before its `\n` (its `\r` counts).
pub const MAX_LINE: usize = 512;
/// The longest `Location` value kept.
pub const MAX_LOCATION: usize = 256;
/// Redirects a client follows before giving up (the firmware counts them).
pub const MAX_REDIRECTS: u8 = 3;
/// Sent as `User-Agent`: the project's name (formerly fruitjam-synth).
pub const USER_AGENT: &str = "pico2plus-synth";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Not an `http[s]://host[:port][/path]` URL we can fetch (no userinfo, no relative paths).
    BadUrl,
    BadStatusLine,
    /// A status, header or chunk-size line longer than `MAX_LINE`.
    LineTooLong,
    BadContentLength,
    /// `Location` empty, longer than `MAX_LOCATION`, or with a byte outside 0x21..=0x7E.
    BadLocation,
    BadChunkSize,
    /// Chunk data not followed by its line end.
    BadChunkEnd,
    /// The connection closed before the response was complete (`finish`).
    Truncated,
}

/// The parts of an `http://` or `https://` URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Url<'a> {
    /// `https://`: over TLS, which the network chip has to do (the Fruit Jam's does).
    pub tls: bool,
    pub host: &'a str,
    pub port: u16,
    /// From the first `/` on (query included); "/" when the URL has none.
    pub path: &'a str,
}

impl Url<'_> {
    /// The port a URL with this scheme has when it names none.
    fn usual_port(&self) -> u16 {
        if self.tls { 443 } else { 80 }
    }
}

/// `url`'s scheme, in any case (`https`: true), and what follows it. `None`: neither `http://` nor `https://`.
fn scheme(url: &str) -> Option<(bool, &str)> {
    [("http://", false), ("https://", true)]
        .into_iter()
        .find_map(|(s, tls)| {
            let start = url.get(..s.len())?;
            start.eq_ignore_ascii_case(s).then(|| (tls, &url[s.len()..]))
        })
}

/// Splits `http[s]://host[:port][/path]`. The host is letters, digits, `.` and `-`; the port 1..=65535 (default 80, 443);
/// the path bytes 0x21..=0x7E (already percent-encoded).
pub fn parse_url(url: &str) -> Result<Url<'_>, HttpError> {
    let (tls, rest) = scheme(url).ok_or(HttpError::BadUrl)?;
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rfind(':') {
        Some(i) => {
            let port = parse_u32(&authority.as_bytes()[i + 1..])
                .filter(|p| (1..=65535).contains(p))
                .ok_or(HttpError::BadUrl)?;
            (&authority[..i], port as u16)
        }
        None => (authority, if tls { 443 } else { 80 }),
    };
    let host_ok = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    if host.is_empty() || !host.bytes().all(host_ok) {
        return Err(HttpError::BadUrl);
    }
    if !path.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
        return Err(HttpError::BadUrl);
    }
    Ok(Url { tls, host, port, path })
}

/// Writes the GET request for `url` into `out`; returns its length, or `None` if `out` is too small.
pub fn write_get(out: &mut [u8], url: &Url, icy: bool) -> Option<usize> {
    write_get_from(out, url, icy, 0, false)
}

/// [`write_get`] asking for the body from byte `from` on (`Range: bytes=from-`, none when 0): a download picked up
/// again after the connection dropped (a server that ignores it answers 200 with the whole body). `keep`: more requests
/// may follow on the same connection.
pub fn write_get_from(out: &mut [u8], url: &Url, icy: bool, from: u32, keep: bool) -> Option<usize> {
    let mut w = Writer::new(out);
    w.push(b"GET ");
    w.push(url.path.as_bytes());
    w.push(b" HTTP/1.1\r\nHost: ");
    w.push(url.host.as_bytes());
    if url.port != url.usual_port() {
        w.push(b":");
        w.push_u32(u32::from(url.port));
    }
    w.push(b"\r\nUser-Agent: ");
    w.push(USER_AGENT.as_bytes());
    w.push(b"\r\n");
    if icy {
        w.push(b"Icy-MetaData: 1\r\n");
    }
    if from > 0 {
        w.push(b"Range: bytes=");
        w.push_u32(from);
        w.push(b"-\r\n");
    }
    w.push(if keep {
        b"Connection: keep-alive\r\n\r\n"
    } else {
        b"Connection: close\r\n\r\n"
    });
    w.finish()
}

/// A redirect's `Location` as an absolute URL in `out` (its length): `http://…` or `https://…` as it is, `/path` on
/// `base`'s host and port. Anything else (`//host/…`, a relative path) or a result that doesn't fit or isn't a URL
/// `parse_url` accepts is `BadUrl`.
pub fn resolve(location: &str, base: &Url, out: &mut [u8]) -> Result<usize, HttpError> {
    let mut w = Writer::new(out);
    if scheme(location).is_some() {
        w.push(location.as_bytes());
    } else if location.starts_with('/') && !location.starts_with("//") {
        w.push(if base.tls { b"https://" } else { b"http://" });
        w.push(base.host.as_bytes());
        if base.port != base.usual_port() {
            w.push(b":");
            w.push_u32(u32::from(base.port));
        }
        w.push(location.as_bytes());
    } else {
        return Err(HttpError::BadUrl);
    }
    let n = w.finish().ok_or(HttpError::BadUrl)?;
    let text = core::str::from_utf8(&out[..n]).map_err(|_| HttpError::BadUrl)?;
    parse_url(text)?;
    Ok(n)
}

/// What the status line and headers said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// `None` without the header, and always `None` when the body is chunked.
    pub content_length: Option<u32>,
    pub chunked: bool,
    /// `icy-metaint`: the stream's metadata interval in bytes (`None` without the header or if it isn't a number).
    pub icy_metaint: Option<u32>,
    /// `Location` (empty without one).
    pub location: String<MAX_LOCATION>,
}

impl Head {
    const fn new() -> Self {
        Head {
            status: 0,
            content_length: None,
            chunked: false,
            icy_metaint: None,
            location: String::new(),
        }
    }

    /// 301, 302, 303, 307 or 308 with a `Location`.
    pub fn is_redirect(&self) -> bool {
        matches!(self.status, 301 | 302 | 303 | 307 | 308) && !self.location.is_empty()
    }
}

/// What one `feed` call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Input bytes used; the rest belongs to whatever follows the response (or to the next call).
    pub consumed: usize,
    /// Body bytes written to the start of `out`.
    pub written: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Status,
    Headers,
    /// Body bytes: `remaining` of them, or up to the close (`to_close`).
    Body,
    ChunkSize,
    /// `remaining` bytes of the current chunk.
    ChunkData,
    /// The empty line after a chunk's data.
    ChunkEnd,
    Trailers,
    Done,
}

/// The response parser. `feed` it the bytes as they arrive; `head()` is there once the headers are complete.
pub struct Response {
    state: State,
    line: [u8; MAX_LINE],
    line_len: usize,
    head: Head,
    head_done: bool,
    remaining: u32,
    to_close: bool,
    error: Option<HttpError>,
}

impl Default for Response {
    fn default() -> Self {
        Self::new()
    }
}

impl Response {
    pub const fn new() -> Self {
        Response {
            state: State::Status,
            line: [0; MAX_LINE],
            line_len: 0,
            head: Head::new(),
            head_done: false,
            remaining: 0,
            to_close: false,
            error: None,
        }
    }

    /// The status and headers, once the empty line after them has been read.
    pub fn head(&self) -> Option<&Head> {
        if self.head_done { Some(&self.head) } else { None }
    }

    /// The whole response has been read (a body to the close never is).
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// Call when the connection closes: `Ok` if the response is complete (or its body runs to the close), else
    /// the error that stopped it, or `Truncated`.
    pub fn finish(&self) -> Result<(), HttpError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.state == State::Done || (self.state == State::Body && self.to_close) {
            Ok(())
        } else {
            Err(HttpError::Truncated)
        }
    }

    /// Parses `input`, writing body bytes to `out`. Stops when the input is used up, `out` is full, or the response
    /// is done. After an error every call returns that error.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Result<Progress, HttpError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        let (mut i, mut w) = (0, 0);
        while i < input.len() && self.state != State::Done {
            if self.state == State::Body || self.state == State::ChunkData {
                if w == out.len() {
                    break;
                }
                let mut n = (input.len() - i).min(out.len() - w);
                let counted = !(self.state == State::Body && self.to_close);
                if counted {
                    n = n.min(self.remaining as usize);
                }
                out[w..w + n].copy_from_slice(&input[i..i + n]);
                i += n;
                w += n;
                if counted {
                    self.remaining -= n as u32;
                    if self.remaining == 0 {
                        self.state = if self.state == State::Body {
                            State::Done
                        } else {
                            State::ChunkEnd
                        };
                    }
                }
                continue;
            }
            // Every other state reads lines: collect bytes up to `\n`.
            let b = input[i];
            i += 1;
            if b != b'\n' {
                if self.line_len == MAX_LINE {
                    return Err(self.fail(HttpError::LineTooLong));
                }
                self.line[self.line_len] = b;
                self.line_len += 1;
                continue;
            }
            let line = self.line;
            let len = self.line_len;
            self.line_len = 0;
            if let Err(e) = self.on_line(strip_cr(&line[..len])) {
                return Err(self.fail(e));
            }
        }
        Ok(Progress {
            consumed: i,
            written: w,
        })
    }

    fn fail(&mut self, e: HttpError) -> HttpError {
        self.error = Some(e);
        e
    }

    /// One complete line, without its line end.
    fn on_line(&mut self, line: &[u8]) -> Result<(), HttpError> {
        match self.state {
            State::Status => {
                self.head.status = parse_status(line)?;
                self.state = State::Headers;
            }
            State::Headers => match line.first() {
                None => self.end_of_head(),
                Some(b' ' | b'\t') => {} // obsolete line folding: ignored
                Some(_) => {
                    if let Some((name, value)) = split_header(line) {
                        self.header(name, value)?;
                    }
                }
            },
            State::ChunkSize => {
                let size = parse_chunk_size(line)?;
                if size == 0 {
                    self.state = State::Trailers;
                } else {
                    self.remaining = size;
                    self.state = State::ChunkData;
                }
            }
            State::ChunkEnd => {
                if !line.is_empty() {
                    return Err(HttpError::BadChunkEnd);
                }
                self.state = State::ChunkSize;
            }
            State::Trailers => {
                if line.is_empty() {
                    self.state = State::Done;
                }
            }
            State::Body | State::ChunkData | State::Done => {}
        }
        Ok(())
    }

    fn header(&mut self, name: &[u8], value: &[u8]) -> Result<(), HttpError> {
        if name.eq_ignore_ascii_case(b"content-length") {
            let n = parse_u32(value).ok_or(HttpError::BadContentLength)?;
            if self.head.content_length.is_some_and(|c| c != n) {
                return Err(HttpError::BadContentLength);
            }
            self.head.content_length = Some(n);
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            let last = value.rsplit(|&b| b == b',').next().unwrap_or(value);
            self.head.chunked = trim(last).eq_ignore_ascii_case(b"chunked");
        } else if name.eq_ignore_ascii_case(b"location") {
            let printable = value.iter().all(|b| (0x21..=0x7E).contains(b));
            if value.is_empty() || value.len() > MAX_LOCATION || !printable {
                return Err(HttpError::BadLocation);
            }
            let text = core::str::from_utf8(value).map_err(|_| HttpError::BadLocation)?;
            self.head.location.clear();
            self.head.location.push_str(text).map_err(|_| HttpError::BadLocation)?;
        } else if name.eq_ignore_ascii_case(b"icy-metaint") {
            self.head.icy_metaint = parse_u32(value);
        }
        Ok(())
    }

    fn end_of_head(&mut self) {
        self.head_done = true;
        let h = &mut self.head;
        if h.chunked {
            h.content_length = None;
        }
        let no_body = h.status < 200 || h.status == 204 || h.status == 304;
        self.state = if no_body {
            State::Done
        } else if h.chunked {
            State::ChunkSize
        } else {
            match h.content_length {
                Some(0) => State::Done,
                Some(n) => {
                    self.remaining = n;
                    State::Body
                }
                None => {
                    self.to_close = true;
                    State::Body
                }
            }
        };
    }
}

/// `HTTP/1.0`, `HTTP/1.1` or `ICY` (SHOUTcast), a space, a status 100..=599, then the end or a space and a reason.
pub fn parse_status(line: &[u8]) -> Result<u16, HttpError> {
    let rest = line
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| line.strip_prefix(b"HTTP/1.0 "))
        .or_else(|| line.strip_prefix(b"ICY "))
        .ok_or(HttpError::BadStatusLine)?;
    let code = rest.get(..3).ok_or(HttpError::BadStatusLine)?;
    if rest.get(3).is_some_and(|&b| b != b' ') {
        return Err(HttpError::BadStatusLine);
    }
    match parse_u32(code) {
        Some(n) if (100..=599).contains(&n) => Ok(n as u16),
        _ => Err(HttpError::BadStatusLine),
    }
}

/// A chunk-size line: hex digits (either case), then optionally `;` and extensions (ignored); spaces and tabs
/// around the digits are allowed. Empty, another character, or more than `u32::MAX` is `BadChunkSize`.
pub fn parse_chunk_size(line: &[u8]) -> Result<u32, HttpError> {
    let digits = trim(line.split(|&b| b == b';').next().unwrap_or(line));
    if digits.is_empty() {
        return Err(HttpError::BadChunkSize);
    }
    let mut size: u32 = 0;
    for &d in digits {
        let v = match d {
            b'0'..=b'9' => d - b'0',
            b'a'..=b'f' => d - b'a' + 10,
            b'A'..=b'F' => d - b'A' + 10,
            _ => return Err(HttpError::BadChunkSize),
        };
        if size > u32::MAX >> 4 {
            return Err(HttpError::BadChunkSize);
        }
        size = size << 4 | u32::from(v);
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `parts` in order through an `out` buffer of `out_len` bytes. Returns the body, the input bytes
    /// consumed in total, and the first error.
    fn run(p: &mut Response, parts: &[&[u8]], out_len: usize) -> (Vec<u8>, usize, Option<HttpError>) {
        let (mut body, mut used) = (Vec::new(), 0);
        let mut out = vec![0u8; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..10_000 {
                if rest.is_empty() || p.is_done() {
                    break;
                }
                match p.feed(rest, &mut out) {
                    Ok(r) => {
                        body.extend_from_slice(&out[..r.written]);
                        used += r.consumed;
                        rest = &rest[r.consumed..];
                    }
                    Err(e) => return (body, used, Some(e)),
                }
            }
        }
        (body, used, None)
    }

    /// The whole response in one piece, through a 64-byte `out`.
    fn parse(bytes: &[u8]) -> (Response, Vec<u8>, usize, Option<HttpError>) {
        let mut p = Response::new();
        let (body, used, err) = run(&mut p, &[bytes], 64);
        (p, body, used, err)
    }

    fn err_of(bytes: &[u8]) -> Option<HttpError> {
        parse(bytes).3
    }

    const CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\nA;name=val\r\n, world!!!\r\n0\r\nX-Trailer: 1\r\n\r\n";
    const BY_LENGTH: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nhello world";
    const TO_CLOSE: &[u8] = b"ICY 200 OK\r\nicy-metaint: 8192\r\n\r\nstream bytes";

    // REQ: NET-1
    #[test]
    fn urls_are_split_into_host_port_and_path() {
        assert_eq!(
            parse_url("http://ice1.somafm.com/groovesalad-128-mp3"),
            Ok(Url {
                tls: false,
                host: "ice1.somafm.com",
                port: 80,
                path: "/groovesalad-128-mp3",
            })
        );
        assert_eq!(
            parse_url("http://192.168.1.10:8200/MediaItems/22.mp3?x=1"),
            Ok(Url {
                tls: false,
                host: "192.168.1.10",
                port: 8200,
                path: "/MediaItems/22.mp3?x=1",
            })
        );
        assert_eq!(
            parse_url("http://radio.example"),
            Ok(Url {
                tls: false,
                host: "radio.example",
                port: 80,
                path: "/",
            })
        );
        for url in [
            "https:/radio.example/",
            "ftp://radio.example/",
            "http://",
            "http://:80/",
            "http://a:0/",
            "http://a:65536/",
            "http://a:/",
            "http://a b/",
            "http://user@a/",
            "http://a/b c",
            "http://a/b\r\nX: y",
        ] {
            assert_eq!(parse_url(url), Err(HttpError::BadUrl), "{url}");
        }
    }

    // REQ: NET-1
    #[test]
    fn the_get_request_is_exact() {
        let url = parse_url("http://192.168.1.10:8200/a.mp3").unwrap();
        let mut out = [0u8; 256];
        let n = write_get(&mut out, &url, false).unwrap();
        assert_eq!(
            &out[..n],
            b"GET /a.mp3 HTTP/1.1\r\nHost: 192.168.1.10:8200\r\nUser-Agent: pico2plus-synth\r\nConnection: close\r\n\r\n"
        );
        let url = parse_url("http://radio.example/live").unwrap();
        let want = b"GET /live HTTP/1.1\r\nHost: radio.example\r\nUser-Agent: pico2plus-synth\r\nIcy-MetaData: 1\r\nConnection: close\r\n\r\n";
        let mut out = [0u8; 256];
        let n = write_get(&mut out, &url, true).unwrap();
        assert_eq!(n, 108);
        assert_eq!(&out[..n], want);
        assert_eq!(write_get(&mut out[..108], &url, true), Some(108));
        assert_eq!(write_get(&mut out[..107], &url, true), None);
    }

    // REQ: NET-1
    #[test]
    fn status_and_headers_are_read() {
        let (p, body, used, err) =
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nicy-metaint: 16000\r\nX-Other: y\r\n\r\nhello");
        assert_eq!(err, None);
        let h = p.head().unwrap();
        assert_eq!(h.status, 200);
        assert_eq!(h.content_length, Some(5));
        assert!(!h.chunked);
        assert_eq!(h.icy_metaint, Some(16000));
        assert!(h.location.is_empty());
        assert!(!h.is_redirect());
        assert_eq!(body, b"hello");
        assert_eq!(used, 75);
        assert!(p.is_done());
        assert_eq!(p.finish(), Ok(()));
        let (p, body, _, err) = parse(b"HTTP/1.0 200 OK\r\nCONTENT-length:\t3 \r\nIcy-MetaInt: x\r\n\r\nabc");
        assert_eq!(err, None);
        let h = p.head().unwrap();
        assert_eq!(h.content_length, Some(3));
        assert_eq!(h.icy_metaint, None);
        assert_eq!(body, b"abc");
    }

    // REQ: NET-1
    #[test]
    fn status_lines_accepted_and_refused() {
        assert_eq!(parse_status(b"HTTP/1.0 404 Not Found"), Ok(404));
        assert_eq!(parse_status(b"HTTP/1.1 200"), Ok(200));
        assert_eq!(parse_status(b"HTTP/1.1 200 "), Ok(200));
        assert_eq!(parse_status(b"ICY 200 OK"), Ok(200));
        let bad: [&[u8]; 8] = [
            b"HTTP/2 200 OK",
            b"HTTP/1.1 20",
            b"HTTP/1.1 2000 OK",
            b"HTTP/1.1 099 Low",
            b"HTTP/1.1 600 High",
            b"HTTP/1.1  200 OK",
            b"SIP/2.0 200 OK",
            b"",
        ];
        for line in bad {
            assert_eq!(parse_status(line), Err(HttpError::BadStatusLine));
        }
        assert_eq!(err_of(b"HTTP/1.1 2x0 OK\r\n"), Some(HttpError::BadStatusLine));
    }

    // REQ: NET-1
    #[test]
    fn a_chunked_body_is_decoded() {
        let (p, body, used, err) = parse(CHUNKED);
        assert_eq!(err, None);
        assert_eq!(body, b"hello, world!!!");
        assert_eq!(used, CHUNKED.len());
        assert!(p.is_done());
        assert!(p.head().unwrap().chunked);
        assert_eq!(p.finish(), Ok(()));
    }

    // REQ: NET-1
    #[test]
    fn every_split_gives_the_same_body() {
        let cases: [(&[u8], &[u8]); 3] = [
            (CHUNKED, b"hello, world!!!"),
            (BY_LENGTH, b"hello world"),
            (TO_CLOSE, b"stream bytes"),
        ];
        for (whole, want) in cases {
            let (p1, _, _, _) = parse(whole);
            for k in 0..=whole.len() {
                for out_len in [1, 3, 64] {
                    let mut p = Response::new();
                    let (body, used, err) = run(&mut p, &[&whole[..k], &whole[k..]], out_len);
                    assert_eq!(
                        (err, body, used),
                        (None, want.to_vec(), whole.len()),
                        "k={k} out_len={out_len}"
                    );
                    assert_eq!(p.head(), p1.head(), "k={k} out_len={out_len}");
                    assert_eq!(p.is_done(), p1.is_done(), "k={k} out_len={out_len}");
                    assert_eq!(p.finish(), Ok(()), "k={k} out_len={out_len}");
                }
            }
            let parts: Vec<&[u8]> = whole.chunks(1).collect();
            let mut p = Response::new();
            let (body, used, err) = run(&mut p, &parts, 1);
            assert_eq!(
                (err, body, used),
                (None, want.to_vec(), whole.len()),
                "one byte at a time"
            );
            assert_eq!(p.head(), p1.head(), "one byte at a time");
            assert_eq!(p.is_done(), p1.is_done(), "one byte at a time");
            assert_eq!(p.finish(), Ok(()), "one byte at a time");
        }
    }

    // REQ: NET-1
    #[test]
    fn chunk_sizes_in_hex() {
        assert_eq!(parse_chunk_size(b"1F"), Ok(31));
        assert_eq!(parse_chunk_size(b"1f"), Ok(31));
        assert_eq!(parse_chunk_size(b"0000000010"), Ok(16));
        assert_eq!(parse_chunk_size(b"a ; ext=1"), Ok(10));
        assert_eq!(parse_chunk_size(b"FFFFFFFF"), Ok(u32::MAX));
        let bad: [&[u8]; 7] = [b"100000000", b"", b";x", b"g", b"-1", b"1 2", b"0x10"];
        for line in bad {
            assert_eq!(parse_chunk_size(line), Err(HttpError::BadChunkSize));
        }
        assert_eq!(
            err_of(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n"),
            Some(HttpError::BadChunkSize)
        );
    }

    // REQ: NET-1
    #[test]
    fn a_chunk_must_end_with_its_line_end() {
        let mut p = Response::new();
        let (body, _, err) = run(
            &mut p,
            &[
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc",
                b"X\r\n0\r\n\r\n",
            ],
            64,
        );
        assert_eq!(body, b"abc");
        assert_eq!(err, Some(HttpError::BadChunkEnd));
        let mut out = [0u8; 8];
        assert_eq!(p.feed(b"\r\n0\r\n\r\n", &mut out), Err(HttpError::BadChunkEnd));
        assert_eq!(p.finish(), Err(HttpError::BadChunkEnd));
        let (p, body, _, err) = parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\n0\r\n\r\n");
        assert_eq!(err, None);
        assert_eq!(body, b"abc");
        assert!(p.is_done());
    }

    // REQ: NET-1
    #[test]
    fn chunked_wins_over_content_length() {
        let (p, body, _, err) =
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n0\r\n\r\n");
        assert_eq!(err, None);
        let h = p.head().unwrap();
        assert_eq!(h.content_length, None);
        assert!(h.chunked);
        assert_eq!(body, b"abcd");
        assert!(p.is_done());
        for (te, want) in [
            ("gzip, chunked", true),
            ("CHUNKED", true),
            ("chunked, gzip", false),
            ("identity", false),
        ] {
            let bytes = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {te}\r\n\r\n");
            let (p, _, _, err) = parse(bytes.as_bytes());
            assert_eq!(err, None, "{te}");
            assert_eq!(p.head().unwrap().chunked, want, "{te}");
        }
    }

    // REQ: NET-1
    #[test]
    fn empty_and_bodyless_responses_are_done_after_the_head() {
        let heads: [&[u8]; 4] = [
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
            b"HTTP/1.1 204 No Content\r\nContent-Length: 10\r\n\r\n",
            b"HTTP/1.1 304 Not Modified\r\n\r\n",
            b"HTTP/1.1 101 Switching\r\nTransfer-Encoding: chunked\r\n\r\n",
        ];
        for head in heads {
            let mut all = head.to_vec();
            all.extend_from_slice(b"NEXT");
            let (p, body, used, err) = parse(&all);
            assert_eq!(err, None);
            assert!(body.is_empty());
            assert_eq!(used, head.len());
            assert!(p.is_done());
            assert!(p.head().is_some());
        }
    }

    // REQ: NET-1
    #[test]
    fn bytes_after_the_end_are_left_unconsumed() {
        let (p, body, used, err) = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA");
        assert_eq!(err, None);
        assert_eq!(body, b"hello");
        assert_eq!(used, 43);
        assert!(p.is_done());
        let mut all = CHUNKED.to_vec();
        all.extend_from_slice(b"GARBAGE");
        let (_p, body, used, err) = parse(&all);
        assert_eq!(err, None);
        assert_eq!(body, b"hello, world!!!");
        assert_eq!(used, CHUNKED.len());
        let mut p = Response::new();
        let mut out = [0u8; 64];
        let r = p.feed(BY_LENGTH, &mut out).unwrap();
        assert_eq!(r.consumed, BY_LENGTH.len());
        assert_eq!(
            p.feed(b"more", &mut out),
            Ok(Progress {
                consumed: 0,
                written: 0
            })
        );
    }

    // REQ: NET-1
    #[test]
    fn a_closed_connection_is_complete_or_truncated() {
        let (p, body, _, err) = parse(TO_CLOSE);
        assert_eq!(err, None);
        assert_eq!(body, b"stream bytes");
        assert!(!p.is_done());
        assert_eq!(p.finish(), Ok(()));
        let truncated: [&[u8]; 5] = [
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabcd",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Len",
            b"",
        ];
        for bytes in truncated {
            let (p, _, _, err) = parse(bytes);
            assert_eq!(err, None);
            assert_eq!(p.finish(), Err(HttpError::Truncated));
        }
    }

    // REQ: NET-1
    #[test]
    fn bare_lf_line_ends_and_folded_lines() {
        let (p, body, _, err) = parse(b"HTTP/1.1 200 OK\nContent-Length: 2\n\nhi");
        assert_eq!(err, None);
        assert_eq!(body, b"hi");
        assert!(p.is_done());
        let (p, body, _, err) = parse(
            b"HTTP/1.1 200 OK\r\nX-A: 1\r\n  Content-Length: 9\r\n\tmore\r\nNoColonHere\r\nContent-Length: 2\r\n\r\nhi",
        );
        assert_eq!(err, None);
        assert_eq!(body, b"hi");
        assert_eq!(p.head().unwrap().content_length, Some(2));
    }

    // REQ: NET-1
    #[test]
    fn lines_longer_than_max_line_are_an_error() {
        let ok = format!(
            "HTTP/1.1 200 OK\r\nX: {}\r\nContent-Length: 0\r\n\r\n",
            "a".repeat(MAX_LINE - 4)
        );
        let (p, _, _, err) = parse(ok.as_bytes());
        assert_eq!(err, None);
        assert!(p.is_done());
        let long = format!(
            "HTTP/1.1 200 OK\r\nX: {}\r\nContent-Length: 0\r\n\r\n",
            "a".repeat(MAX_LINE - 3)
        );
        assert_eq!(err_of(long.as_bytes()), Some(HttpError::LineTooLong));
    }

    // REQ: NET-1
    #[test]
    fn content_length_must_be_one_number() {
        for v in ["abc", "-1", "", "4294967296", "1 2", "+5"] {
            let bytes = format!("HTTP/1.1 200 OK\r\nContent-Length: {v}\r\n\r\n");
            assert_eq!(err_of(bytes.as_bytes()), Some(HttpError::BadContentLength), "{v}");
        }
        assert_eq!(
            err_of(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n"),
            Some(HttpError::BadContentLength)
        );
        let (p, body, _, err) = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nhi");
        assert_eq!(err, None);
        assert_eq!(body, b"hi");
        assert!(p.is_done());
        let (p, _, _, err) = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 4294967295\r\n\r\n");
        assert_eq!(err, None);
        assert_eq!(p.head().unwrap().content_length, Some(u32::MAX));
    }

    // REQ: NET-1
    #[test]
    fn redirects_carry_their_location() {
        let (p, _, _, err) =
            parse(b"HTTP/1.1 302 Found\r\nLocation: http://b.example/x.mp3\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(err, None);
        let h = p.head().unwrap();
        assert!(h.is_redirect());
        assert_eq!(h.location.as_str(), "http://b.example/x.mp3");
        for status in [301u16, 303, 307, 308] {
            let bytes = format!("HTTP/1.1 {status} Found\r\nLocation: /y\r\n\r\n");
            let (p, _, _, err) = parse(bytes.as_bytes());
            assert_eq!(err, None, "{status}");
            assert!(p.head().unwrap().is_redirect(), "{status}");
        }
        let (p, _, _, err) = parse(b"HTTP/1.1 301 Moved\r\n\r\n");
        assert_eq!(err, None);
        assert!(!p.head().unwrap().is_redirect());
        let (p, _, _, err) = parse(b"HTTP/1.1 200 OK\r\nLocation: /y\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(err, None);
        assert!(!p.head().unwrap().is_redirect());
        let ok = format!(
            "HTTP/1.1 302 Found\r\nLocation: /{}\r\n\r\n",
            "a".repeat(MAX_LOCATION - 1)
        );
        let (p, _, _, err) = parse(ok.as_bytes());
        assert_eq!(err, None);
        assert_eq!(p.head().unwrap().location.len(), MAX_LOCATION);
        let long = format!("HTTP/1.1 302 Found\r\nLocation: /{}\r\n\r\n", "a".repeat(MAX_LOCATION));
        assert_eq!(err_of(long.as_bytes()), Some(HttpError::BadLocation));
        assert_eq!(
            err_of(b"HTTP/1.1 302 Found\r\nLocation:\r\n\r\n"),
            Some(HttpError::BadLocation)
        );
        assert_eq!(
            err_of(b"HTTP/1.1 302 Found\r\nLocation: /a b\r\n\r\n"),
            Some(HttpError::BadLocation)
        );
        assert_eq!(
            err_of(b"HTTP/1.1 302 Found\r\nLocation: /\xC3\xA9\r\n\r\n"),
            Some(HttpError::BadLocation)
        );
    }

    // REQ: NET-1
    #[test]
    fn locations_resolve_against_the_request() {
        let base = parse_url("http://radio.example:8000/live").unwrap();
        let want = "http://radio.example:8000/other?x=1";
        let mut out = [0u8; 64];
        assert_eq!(resolve("/other?x=1", &base, &mut out), Ok(want.len()));
        assert_eq!(&out[..want.len()], want.as_bytes());
        let base = parse_url("http://radio.example:8000/live").unwrap();
        let want = "http://b.example/s";
        let mut out = [0u8; 64];
        assert_eq!(resolve("http://b.example/s", &base, &mut out), Ok(want.len()));
        assert_eq!(&out[..want.len()], want.as_bytes());
        let base = parse_url("http://c.example/").unwrap();
        let want = "http://c.example/p";
        let mut out = [0u8; 64];
        assert_eq!(resolve("/p", &base, &mut out), Ok(want.len()));
        assert_eq!(&out[..want.len()], want.as_bytes());
        let base = parse_url("http://radio.example:8000/live").unwrap();
        for loc in [
            "ftp://b.example/s",
            "relative.mp3",
            "//b.example/s",
            "",
            "http://bad host/",
        ] {
            let mut out = [0u8; 64];
            assert_eq!(resolve(loc, &base, &mut out), Err(HttpError::BadUrl), "{loc}");
        }
        let base = parse_url("http://radio.example:8000/live").unwrap();
        let mut out = [0u8; 64];
        assert_eq!(resolve("/other", &base, &mut out[..30]), Err(HttpError::BadUrl));
        assert_eq!(resolve("/other", &base, &mut out[..31]), Ok(31));
    }

    // REQ: NET-1
    #[test]
    fn https_urls_have_their_own_port_and_stay_secure() {
        for (url, port, path) in [
            ("https://radio.example/live", 443, "/live"),
            ("HTTPS://radio.example:8443", 8_443, "/"),
        ] {
            let host = "radio.example";
            assert_eq!(
                parse_url(url),
                Ok(Url {
                    tls: true,
                    host,
                    port,
                    path
                }),
                "{url}"
            );
        }
        // The usual port isn't in the Host line, any other is.
        let host = |url: &str| {
            let mut out = [0u8; 200];
            let n = write_get(&mut out, &parse_url(url).unwrap(), false).unwrap();
            let text = std::string::String::from_utf8(out[..n].to_vec()).unwrap();
            text.lines().find(|l| l.starts_with("Host:")).unwrap().to_string()
        };
        assert_eq!(host("https://a.example/x"), "Host: a.example");
        assert_eq!(host("https://a.example:80/x"), "Host: a.example:80");
        assert_eq!(host("http://a.example:443/x"), "Host: a.example:443");
        // A redirect may change the scheme; a path keeps it.
        for (base, location, want) in [
            ("http://a.example/x", "https://b.example/s", "https://b.example/s"),
            ("https://a.example/x", "http://b.example/s", "http://b.example/s"),
            ("https://a.example/x", "/y", "https://a.example/y"),
            ("https://a.example:8443/x", "/y", "https://a.example:8443/y"),
        ] {
            let mut out = [0u8; 64];
            let n = resolve(location, &parse_url(base).unwrap(), &mut out).unwrap();
            assert_eq!(&out[..n], want.as_bytes());
        }
    }
}

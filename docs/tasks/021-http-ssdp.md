## Task 021: HTTP response and SSDP parsers for network audio  (PLAN M8.23, REQ NET-1)

### Goal
The first piece of network audio that can be tested on the PC: in `synth-core` (no_std, no heap), an `http://` URL
splitter, the GET request, a **streaming** HTTP/1.1 response parser (status line, the headers we use, a body by
Content-Length, chunked, or up to the close) that copes with the bytes arriving in pieces of any size, and SSDP's
M-SEARCH request and reply parser for finding UPnP media servers. The firmware's network driver (later) moves the
bytes; these only write and parse them. **All the code is given below; your work is the tests**, and a script
plants 20 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 021` in your copy of the tree.

### Read first
- PLAN.md M8.23 (the bullets "HTTP/1.1 GET client" and "UPnP/DLNA: SSDP M-SEARCH") and REQUIREMENTS.md NET-1.
- `crates/synth-core/src/config.rs`, its first 30 lines only (the style of a no-heap parser here, and `heapless::String`).
- Nothing else: there is no network code yet.

### Files
- Create: `crates/synth-core/src/net/mod.rs`, `crates/synth-core/src/net/http.rs`, `crates/synth-core/src/net/ssdp.rs`
  (the code below, then your tests at the end of `http.rs` and `ssdp.rs` in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/lib.rs`: add `pub mod net;` after `pub mod multi;`.
- Your report: `docs/tasks/021-http-ssdp-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/021-http.tsv`.

### Behaviour (what the given code does; your tests check it)
1. **URLs** (`parse_url`): only `http://host[:port][/path]`. Host: letters, digits, `.`, `-`, not empty. Port 1..=65535,
   default 80; `http://a:/` (empty port) is an error. Path from the first `/` (query included), `"/"` if none; its bytes
   must be 0x21..=0x7E (so no spaces, CR or LF can get into a request). Everything else is `HttpError::BadUrl`
   (`https://` too: there is no TLS).
2. **The request** (`write_get`): exactly
   `GET <path> HTTP/1.1\r\nHost: <host>[:<port> only if not 80]\r\nUser-Agent: pico2plus-synth\r\n[Icy-MetaData: 1\r\n]Connection: close\r\n\r\n`;
   `None` if the buffer is too small (a buffer of exactly the request's length is enough).
3. **Lines**: a line ends at `\n`; one `\r` before it is removed. A bare `\n` is accepted as a line end everywhere
   (RFC 9112 allows it). A line longer than `MAX_LINE` (512) bytes before its `\n` (the `\r` counts) is
   `LineTooLong`. Lines are collected in a fixed buffer, so a line split across two `feed` calls is the same line.
4. **Status line** (`parse_status`): `HTTP/1.1 `, `HTTP/1.0 ` or `ICY ` (SHOUTcast radio servers answer
   `ICY 200 OK`), three digits 100..=599, then the end of the line or a space (the reason phrase is optional).
5. **Headers**: names ignore case; values are trimmed of spaces and tabs. A line starting with a space or tab
   (obsolete header folding) is ignored, and so is a line without `:`. Used: `Content-Length` (a decimal `u32`;
   anything else, or two different values, is `BadContentLength`; the same value twice is fine);
   `Transfer-Encoding` (chunked only when its **last** comma-separated coding is `chunked`, any case);
   `Location` (kept in a `heapless::String<256>`; empty, longer than 256, or a byte outside 0x21..=0x7E is
   `BadLocation`); `icy-metaint` (a decimal `u32`, otherwise `None`). Other headers are skipped.
6. **The body** after the empty line:
   - status 1xx, 204 or 304: no body, the response is done (even with Content-Length or chunked);
   - chunked: **chunked wins over Content-Length** (and `content_length` becomes `None`): chunk-size lines are hex
     (either case, leading zeros allowed, spaces/tabs around the digits allowed), `;` and anything after it is an
     extension and ignored; empty, another character or more than `u32::MAX` is `BadChunkSize`; each chunk's data
     must be followed by an empty line (else `BadChunkEnd`); size 0 ends the data; trailer lines are skipped up to
     the empty line, and then the response is done;
   - Content-Length 0: done; Content-Length n: n bytes, then done;
   - neither: the body runs to the connection's close (`is_done()` stays false, `finish()` is `Ok`).
7. **`feed(input, out)`** copies body bytes into `out` and returns `Progress { consumed, written }`. It stops when the
   input is used up, `out` is full, or the response is done; bytes after the end are **not consumed** (they belong to
   whatever comes next). Once done, `feed` consumes nothing. After an error, every call returns that same error, and
   a call that fails reports no progress (bytes it copied are not counted).
8. **`finish()`** (the connection closed): `Ok` if done or the body runs to the close; the stored error if there was
   one; otherwise `Truncated` (headers cut short, fewer bytes than Content-Length, a chunked body without its end).
9. **Redirects**: `Head::is_redirect()` is true for 301, 302, 303, 307, 308 with a non-empty `Location`. `resolve`
   turns a `Location` into an absolute URL in a buffer: `http://…` as it is; `/path` on the request's host and port
   (`:port` only if not 80); `https://`, `//host/…`, relative paths, the empty string, a result that doesn't fit or
   that `parse_url` refuses: `BadUrl`. (The firmware will follow at most `MAX_REDIRECTS` = 3.)
10. **SSDP** (`write_msearch`): exactly
    `M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: "ssdp:discover"\r\nMX: <mx>\r\nST: <st>\r\n\r\n`, MX
    clamped to 1..=5; `None` if the buffer is too small. `parse_reply(datagram)`: the first line must be
    `HTTP/1.1 200` then the end or a space (else `NotAResponse`: NOTIFY, M-SEARCH, 404, `HTTP/1.0`, empty);
    headers up to the first empty line or the datagram's end, names ignore case, values trimmed, a repeated header:
    the last counts; `LOCATION`, `ST`, `USN` kept (each up to 256 bytes of 0x20..=0x7E, else `BadField`); no
    `LOCATION` (or an empty one) is `MissingLocation`; `ST` and `USN` are empty when missing.

### The code (use it as given: `dev/mutations/021-http.tsv` finds its lines by their exact text)
Copy each block into its file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/net/mod.rs` (whole file)

```rust
//! Network protocols for network audio (PLAN M8.23, REQ NET-1): an HTTP/1.1 GET client's request writer and
//! response parser (`http`), and SSDP discovery of UPnP media servers (`ssdp`). No heap, no sockets: the firmware's
//! `Net` driver moves the bytes; these only write requests into a buffer and parse what comes back, in pieces of any
//! size.

pub mod http;
pub mod ssdp;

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
```

#### `crates/synth-core/src/net/http.rs` (then your `mod tests` after it)

```rust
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
/// Sent as `User-Agent`.
pub const USER_AGENT: &str = "pico2plus-synth";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpError {
    /// Not an `http://host[:port][/path]` URL we can fetch (no TLS, no userinfo, no relative paths).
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

/// The parts of an `http://` URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Url<'a> {
    pub host: &'a str,
    pub port: u16,
    /// From the first `/` on (query included); "/" when the URL has none.
    pub path: &'a str,
}

/// Splits `http://host[:port][/path]`. The host is letters, digits, `.` and `-`; the port 1..=65535 (default 80);
/// the path bytes 0x21..=0x7E (already percent-encoded).
pub fn parse_url(url: &str) -> Result<Url<'_>, HttpError> {
    let rest = url.strip_prefix("http://").ok_or(HttpError::BadUrl)?;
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
        None => (authority, 80),
    };
    let host_ok = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
    if host.is_empty() || !host.bytes().all(host_ok) {
        return Err(HttpError::BadUrl);
    }
    if !path.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
        return Err(HttpError::BadUrl);
    }
    Ok(Url { host, port, path })
}

/// Writes the GET request for `url` into `out`; returns its length, or `None` if `out` is too small.
pub fn write_get(out: &mut [u8], url: &Url, icy: bool) -> Option<usize> {
    let mut w = Writer::new(out);
    w.push(b"GET ");
    w.push(url.path.as_bytes());
    w.push(b" HTTP/1.1\r\nHost: ");
    w.push(url.host.as_bytes());
    if url.port != 80 {
        w.push(b":");
        w.push_u32(u32::from(url.port));
    }
    w.push(b"\r\nUser-Agent: ");
    w.push(USER_AGENT.as_bytes());
    w.push(b"\r\n");
    if icy {
        w.push(b"Icy-MetaData: 1\r\n");
    }
    w.push(b"Connection: close\r\n\r\n");
    w.finish()
}

/// A redirect's `Location` as an absolute URL in `out` (its length): `http://…` as it is, `/path` on `base`'s host
/// and port. Anything else (`https://`, `//host/…`, a relative path) or a result that doesn't fit or isn't a URL
/// `parse_url` accepts is `BadUrl`.
pub fn resolve(location: &str, base: &Url, out: &mut [u8]) -> Result<usize, HttpError> {
    let mut w = Writer::new(out);
    if location.starts_with("http://") {
        w.push(location.as_bytes());
    } else if location.starts_with('/') && !location.starts_with("//") {
        w.push(b"http://");
        w.push(base.host.as_bytes());
        if base.port != 80 {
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
```

#### `crates/synth-core/src/net/ssdp.rs` (then your `mod tests` after it)

```rust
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
```

#### `crates/synth-core/src/lib.rs`

Add one line after `pub mod multi;`:

```rust
pub mod net;
```

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test as a byte string (`b"..."`) or with `format!`; no files. Exact values
everywhere: these are bytes and counts, not measurements.

**In `http.rs`, `mod tests`**: start with these helpers and constants, as given:

```rust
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
```

1. `urls_are_split_into_host_port_and_path`: `"http://ice1.somafm.com/groovesalad-128-mp3"` →
   `Url { host: "ice1.somafm.com", port: 80, path: "/groovesalad-128-mp3" }`;
   `"http://192.168.1.10:8200/MediaItems/22.mp3?x=1"` → host `"192.168.1.10"`, port 8200, path
   `"/MediaItems/22.mp3?x=1"`; `"http://radio.example"` → path `"/"`. Each of these is `Err(HttpError::BadUrl)`:
   `"https://radio.example/"`, `"ftp://radio.example/"`, `"http://"`, `"http://:80/"`, `"http://a:0/"`,
   `"http://a:65536/"`, `"http://a:/"`, `"http://a b/"`, `"http://user@a/"`, `"http://a/b c"`, `"http://a/b\r\nX: y"`.
2. `the_get_request_is_exact`: `http://192.168.1.10:8200/a.mp3`, icy off →
   `b"GET /a.mp3 HTTP/1.1\r\nHost: 192.168.1.10:8200\r\nUser-Agent: pico2plus-synth\r\nConnection: close\r\n\r\n"`;
   `http://radio.example/live`, icy on →
   `b"GET /live HTTP/1.1\r\nHost: radio.example\r\nUser-Agent: pico2plus-synth\r\nIcy-MetaData: 1\r\nConnection: close\r\n\r\n"`,
   length 108; into `&mut out[..108]` → `Some(108)`; into `&mut out[..107]` → `None`.
3. `status_and_headers_are_read`: `b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nicy-metaint: 16000\r\nX-Other: y\r\n\r\nhello"`
   → no error; head: status 200, content_length `Some(5)`, chunked false, icy_metaint `Some(16000)`, location `""`,
   `is_redirect()` false; body `b"hello"`; consumed 75; `is_done()`; `finish() == Ok(())`. Then
   `b"HTTP/1.0 200 OK\r\nCONTENT-length:\t3 \r\nIcy-MetaInt: x\r\n\r\nabc"` → content_length `Some(3)`, icy_metaint
   `None`, body `b"abc"`.
4. `status_lines_accepted_and_refused`: `parse_status`: `b"HTTP/1.0 404 Not Found"` → `Ok(404)`; `b"HTTP/1.1 200"` →
   `Ok(200)`; `b"HTTP/1.1 200 "` → `Ok(200)`; `b"ICY 200 OK"` → `Ok(200)`. `Err(BadStatusLine)` for:
   `b"HTTP/2 200 OK"`, `b"HTTP/1.1 20"`, `b"HTTP/1.1 2000 OK"`, `b"HTTP/1.1 099 Low"`, `b"HTTP/1.1 600 High"`,
   `b"HTTP/1.1  200 OK"` (two spaces), `b"SIP/2.0 200 OK"`, `b""`. And through the parser:
   `err_of(b"HTTP/1.1 2x0 OK\r\n") == Some(HttpError::BadStatusLine)`.
5. `a_chunked_body_is_decoded`: `parse(CHUNKED)` → no error, body `b"hello, world!!!"`, consumed `CHUNKED.len()`,
   done, `head().unwrap().chunked`, `finish() == Ok(())`.
6. `every_split_gives_the_same_body`: for each `(whole, want)` of `(CHUNKED, b"hello, world!!!")`,
   `(BY_LENGTH, b"hello world")`, `(TO_CLOSE, b"stream bytes")`: let `p1` be `parse(whole).0`; for **every** `k` in
   `0..=whole.len()` and every `out_len` in `[1, 3, 64]`: a new `Response`, `run(&mut p, &[&whole[..k], &whole[k..]], out_len)`
   gives `(None, want, whole.len())` (error, body, consumed), the same `head()` as `p1`, the same `is_done()` as `p1`,
   and `finish() == Ok(())`. Then once more one byte at a time: `whole.chunks(1)` as the parts, `out_len` 1, same result.
   Put `k` and `out_len` in the assert messages.
7. `chunk_sizes_in_hex`: `parse_chunk_size`: `b"1F"` → 31, `b"1f"` → 31, `b"0000000010"` → 16, `b"a ; ext=1"` → 10,
   `b"FFFFFFFF"` → `u32::MAX`; `Err(BadChunkSize)` for `b"100000000"`, `b""`, `b";x"`, `b"g"`, `b"-1"`, `b"1 2"`,
   `b"0x10"`. Through the parser: `err_of(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n") == Some(BadChunkSize)`.
8. `a_chunk_must_end_with_its_line_end`: one `Response`, fed with `run` in two parts:
   `b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc"` then `b"X\r\n0\r\n\r\n"` → body `b"abc"`, error
   `Some(BadChunkEnd)`. Then on the same parser `p.feed(b"\r\n0\r\n\r\n", &mut out)` (an 8-byte `out`) is still
   `Err(BadChunkEnd)` (errors stay), and `p.finish() == Err(BadChunkEnd)`. And a bare `\n` after the data is fine:
   `parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\n0\r\n\r\n")` → no error, body `b"abc"`, done.
9. `chunked_wins_over_content_length`:
   `b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n0\r\n\r\n"` → no error,
   content_length `None`, chunked true, body `b"abcd"`, done. And `chunked` for these `Transfer-Encoding` values
   (each `format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {te}\r\n\r\n")`): `"gzip, chunked"` true, `"CHUNKED"` true,
   `"chunked, gzip"` false, `"identity"` false.
10. `empty_and_bodyless_responses_are_done_after_the_head`: for each head
    `b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"`, `b"HTTP/1.1 204 No Content\r\nContent-Length: 10\r\n\r\n"`,
    `b"HTTP/1.1 304 Not Modified\r\n\r\n"`, `b"HTTP/1.1 101 Switching\r\nTransfer-Encoding: chunked\r\n\r\n"`: parse the
    head followed by `b"NEXT"` → no error, empty body, consumed == the head's length, done, `head().is_some()`.
11. `bytes_after_the_end_are_left_unconsumed`: `b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA"` → body
    `b"hello"`, consumed 43, done. `CHUNKED` followed by `b"GARBAGE"` → no error, body `b"hello, world!!!"`, consumed
    `CHUNKED.len()`. A parser that has read all of `BY_LENGTH` (one `feed` with a 64-byte `out`):
    `p.feed(b"more", &mut out) == Ok(Progress { consumed: 0, written: 0 })`.
12. `a_closed_connection_is_complete_or_truncated`: `parse(TO_CLOSE)` → body `b"stream bytes"`, not done,
    `finish() == Ok(())`. Each of these gives no error from `parse` but `finish() == Err(Truncated)`:
    `b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabcd"`, `b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel"`,
    `b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n"`, `b"HTTP/1.1 200 OK\r\nContent-Len"`, `b""`.
13. `bare_lf_line_ends_and_folded_lines`: `b"HTTP/1.1 200 OK\nContent-Length: 2\n\nhi"` → body `b"hi"`, done.
    `b"HTTP/1.1 200 OK\r\nX-A: 1\r\n  Content-Length: 9\r\n\tmore\r\nNoColonHere\r\nContent-Length: 2\r\n\r\nhi"` → no
    error, body `b"hi"`, content_length `Some(2)` (the folded lines and the line without `:` are ignored).
14. `lines_longer_than_max_line_are_an_error`: the response `"HTTP/1.1 200 OK\r\nX: " + n × 'a' + "\r\nContent-Length: 0\r\n\r\n"`:
    with `n = MAX_LINE - 4` (the header line is then exactly 512 bytes before its `\n`) → no error, done; with
    `n = MAX_LINE - 3` → `LineTooLong`.
15. `content_length_must_be_one_number`: `Content-Length: {v}` with each `v` of `"abc"`, `"-1"`, `""`, `"4294967296"`,
    `"1 2"`, `"+5"` (each `format!("HTTP/1.1 200 OK\r\nContent-Length: {v}\r\n\r\n")`) → `BadContentLength`; the
    headers `Content-Length: 2` and then `Content-Length: 3` → `BadContentLength`; `Content-Length: 2` twice, then
    body `hi` → no error, body `b"hi"`, done; `Content-Length: 4294967295` → content_length `Some(u32::MAX)`.
16. `redirects_carry_their_location`:
    `b"HTTP/1.1 302 Found\r\nLocation: http://b.example/x.mp3\r\nContent-Length: 0\r\n\r\n"` → `is_redirect()`, location
    `"http://b.example/x.mp3"`. Statuses 301, 303, 307, 308 with `Location: /y` → `is_redirect()`. 301 without Location
    → not a redirect; 200 with `Location: /y` → not a redirect. A Location of exactly `MAX_LOCATION` bytes (`"/"` +
    255 × `'a'`) is kept whole (length 256); one byte more → `BadLocation`; `Location:` empty → `BadLocation`;
    `Location: /a b` → `BadLocation`; `Location: /` followed by the bytes `0xC3 0xA9` → `BadLocation`.
17. `locations_resolve_against_the_request`: base `parse_url("http://radio.example:8000/live")`, a 64-byte `out`:
    `"/other?x=1"` → `"http://radio.example:8000/other?x=1"`; `"http://b.example/s"` → `"http://b.example/s"`;
    `"/p"` on base `http://c.example/` → `"http://c.example/p"` (no `:80`); `Err(BadUrl)` for `"https://b.example/s"`,
    `"relative.mp3"`, `"//b.example/s"`, `""`, `"http://bad host/"`. `"/other"` into `&mut out[..30]` → `Err(BadUrl)`;
    into `&mut out[..31]` → `Ok(31)`.

**In `ssdp.rs`, `mod tests`**:

18. `the_m_search_is_exact`: `write_msearch(&mut out, MEDIA_SERVER, 2)` (256-byte `out`) →
    `b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n"`,
    length 127; MX 0 gives `MX: 1`, MX 9 gives `MX: 5` (with any ST); `&mut out[..127]` → `Some(127)`,
    `&mut out[..126]` → `None`; `SSDP_ADDR == [239, 255, 255, 250]`, `SSDP_PORT == 1900`.
19. `a_reply_gives_location_st_and_usn`: this datagram

    ```rust
    const REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nEXT:\r\nlocation:  http://192.168.1.10:8200/rootDesc.xml \r\nSERVER: Linux UPnP/1.0 Example/1.0\r\nst: urn:schemas-upnp-org:device:MediaServer:1\r\nUSN: uuid:00000000-1111-2222-3333-444444444444::urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
    ```
    gives location `"http://192.168.1.10:8200/rootDesc.xml"`, st `MEDIA_SERVER`, usn
    `"uuid:00000000-1111-2222-3333-444444444444::urn:schemas-upnp-org:device:MediaServer:1"`. And
    `b"HTTP/1.1 200\nLOCATION: http://a/1\nLOCATION: http://a/2\n\nST: late\n"` → location `"http://a/2"`, st `""`,
    usn `""` (bare `\n`, the last LOCATION counts, nothing after the empty line is read).
20. `other_datagrams_are_refused`: `NotAResponse` for
    `b"NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nLOCATION: http://a/\r\n\r\n"`, `b"M-SEARCH * HTTP/1.1\r\n\r\n"`,
    `b"HTTP/1.1 404 Not Found\r\nLOCATION: http://a/\r\n\r\n"`, `b"HTTP/1.1 200OK\r\nLOCATION: http://a/\r\n\r\n"`,
    `b"HTTP/1.0 200 OK\r\nLOCATION: http://a/\r\n\r\n"`, `b""`. `MissingLocation` for
    `b"HTTP/1.1 200 OK\r\nST: x\r\n\r\nLOCATION: http://late/\r\n"` and `b"HTTP/1.1 200 OK\r\nLOCATION:\r\n"`.
21. `fields_have_a_size_limit_and_printable_bytes`: datagrams `b"HTTP/1.1 200 OK\r\nUSN: "` + value +
    `b"\r\nLOCATION: http://a/\r\n\r\n"`: 256 × `'u'` → usn of length 256; 257 × `'u'` → `BadField`; `b"uuid:a\x01b"` →
    `BadField`; `b"uuid:\xC3\xA9"` → `BadField`; `b"uuid: a b"` → usn `"uuid: a b"` (inner spaces kept).

### How you are checked
`dev/mutations/021-http.tsv` lists 20 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the `net::`
tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it as often as
you like: `dev/mutate.sh dev/mutations/021-http.tsv 2>&1 | tail -24`. A line `SURVIVED` names a bug your tests miss:
read that line of the `.tsv` (the text before and after), find which numbered test above should notice it, and
compare your test with the list (a value or an input is probably missing). If a test fails on the given code, your
expected value or input differs from the list above: re-read the item. Three attempts, then stop and report
(AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
Sockets, DNS, the `Net` trait, ICY metadata *parsing* (only `icy-metaint` is read), following redirects (the
firmware's loop), HTTPS, the UPnP device description, SOAP and DIDL-Lite (later steps of M8.23). Don't tick anything
in PLAN.md: M8.23's HTTP bullet also wants the streaming into the MP3 window.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 021` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/lib.rs crates/synth-core/src/net/mod.rs crates/synth-core/src/net/http.rs crates/synth-core/src/net/ssdp.rs
new-tests: 21
tests: urls_are_split_into_host_port_and_path the_get_request_is_exact status_and_headers_are_read status_lines_accepted_and_refused a_chunked_body_is_decoded every_split_gives_the_same_body chunk_sizes_in_hex a_chunk_must_end_with_its_line_end chunked_wins_over_content_length empty_and_bodyless_responses_are_done_after_the_head bytes_after_the_end_are_left_unconsumed a_closed_connection_is_complete_or_truncated bare_lf_line_ends_and_folded_lines lines_longer_than_max_line_are_an_error content_length_must_be_one_number redirects_carry_their_location locations_resolve_against_the_request the_m_search_is_exact a_reply_gives_location_st_and_usn other_datagrams_are_refused fields_have_a_size_limit_and_printable_bytes
expect: cargo test -q -p synth-core --lib net:: 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 21 passed; 0 failed
expect: dev/mutate.sh dev/mutations/021-http.tsv 2>&1 | tail -1 => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

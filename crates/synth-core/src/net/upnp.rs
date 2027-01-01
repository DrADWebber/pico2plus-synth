// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! UPnP media servers for network audio (PLAN M8.23, REQ NET-1): the device description (the server's name and its
//! ContentDirectory control URL), the ContentDirectory `Browse` request, and a streaming reader of its response that
//! hands out the `Result` element's text, which is a DIDL-Lite document, with one level of XML escaping removed.
//! No heap: the description is read from one buffer, the response in pieces of any size.

use heapless::String;

use super::Writer;
use super::http::{Progress, Url, parse_url, resolve};

/// The longest device description read (the firmware reads it whole into a buffer of this size).
pub const MAX_DESCRIPTION: usize = 16 * 1024;
/// The longest server name kept, in bytes (longer names are cut at a character boundary).
pub const MAX_NAME: usize = 64;
/// The longest URL (URLBase, controlURL, the resolved control URL), as `http::MAX_LOCATION`.
pub const MAX_URL: usize = 256;
/// `BrowseReader::feed` needs at least this much room in `out` (one entity decodes to up to 4 bytes).
pub const MIN_OUT: usize = 4;
/// The service whose control URL we want, any version (`…:ContentDirectory:1`, `:2`, …).
pub const CONTENT_DIRECTORY: &[u8] = b"urn:schemas-upnp-org:service:ContentDirectory:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpnpError {
    /// A description longer than `MAX_DESCRIPTION`.
    TooLong,
    /// A tag without its `>`, or a comment without its `-->`.
    BadXml,
    /// No `<service>` whose `serviceType` starts with `CONTENT_DIRECTORY`.
    NoContentDirectory,
    /// The location, URLBase or controlURL can't be made into an `http://` URL of at most `MAX_URL` bytes.
    BadUrl,
    /// `&…;` that isn't one of the five names or a code point (or no `;` within 10 bytes).
    BadEntity,
    /// NumberReturned, TotalMatches or errorCode that isn't a decimal `u32`.
    BadNumber,
    /// A tag inside `Result` other than CDATA: the server didn't escape the DIDL-Lite.
    UnescapedResult,
    /// The server answered with a SOAP fault; its UPnP `errorCode` (0 if it gave none).
    Fault(u32),
    /// `out` shorter than `MIN_OUT`.
    OutTooSmall,
    /// The body ended (`finish`) before `</Envelope>`.
    Truncated,
    /// The response had no `Result`, `NumberReturned` or `TotalMatches`.
    MissingField,
}

/// A media server from its device description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The first `friendlyName` in the document (the root device's), entities decoded; empty if none.
    pub name: String<MAX_NAME>,
    /// The ContentDirectory's control URL, absolute.
    pub control_url: String<MAX_URL>,
}

/// Space, tab, CR, LF.
fn is_xml_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// `bytes` without XML white space at either end.
fn trim_ws(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&b| !is_xml_ws(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|&b| !is_xml_ws(b)).map_or(start, |e| e + 1);
    &bytes[start..end]
}

/// A tag name without its namespace prefix (`s:Envelope` → `Envelope`).
fn local(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b':') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

/// The UTF-8 bytes of the entity `&name;` (`name` without `&` and `;`), and how many there are.
fn decode_entity(name: &[u8]) -> Option<([u8; 4], usize)> {
    let cp = match name {
        b"lt" => 0x3C,
        b"gt" => 0x3E,
        b"amp" => 0x26,
        b"quot" => 0x22,
        b"apos" => 0x27,
        [b'#', b'x' | b'X', hex @ ..] if !hex.is_empty() && hex.len() <= 6 => {
            let mut n = 0u32;
            for &d in hex {
                n = n * 16 + char::from(d).to_digit(16)?;
            }
            n
        }
        [b'#', dec @ ..] if !dec.is_empty() && dec.len() <= 7 => {
            let mut n = 0u32;
            for &d in dec {
                n = n * 10 + char::from(d).to_digit(10)?;
            }
            n
        }
        _ => return None,
    };
    let c = char::from_u32(cp).filter(|&c| c != '\0')?;
    let mut bytes = [0u8; 4];
    let len = c.encode_utf8(&mut bytes).len();
    Some((bytes, len))
}

/// `raw` with its entities decoded into `out`: (bytes written, whether all of it fitted).
fn decode_text(raw: &[u8], out: &mut [u8]) -> Result<(usize, bool), UpnpError> {
    let mut w = Writer::new(out);
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'&' {
            let semi = raw[i..]
                .iter()
                .take(12)
                .position(|&b| b == b';')
                .ok_or(UpnpError::BadEntity)?;
            let (bytes, len) = decode_entity(&raw[i + 1..i + semi]).ok_or(UpnpError::BadEntity)?;
            w.push(&bytes[..len]);
            i += semi + 1;
        } else {
            w.push(&raw[i..i + 1]);
            i += 1;
        }
    }
    let full = w.full;
    Ok((w.len, !full))
}

enum Event<'a> {
    /// A start tag's local name.
    Start(&'a [u8]),
    /// An end tag's (or an empty element's) local name.
    End(&'a [u8]),
    /// The bytes between two tags, undecoded.
    Text(&'a [u8]),
}

/// The next tag or text of `xml` from `*pos`; comments, `<?…?>` and `<!…>` are skipped. `None` at the end.
fn next_event<'a>(xml: &'a [u8], pos: &mut usize) -> Result<Option<Event<'a>>, UpnpError> {
    loop {
        let rest = xml.get(*pos..).unwrap_or(&[]);
        let Some(&first) = rest.first() else {
            return Ok(None);
        };
        if first != b'<' {
            let n = rest.iter().position(|&b| b == b'<').unwrap_or(rest.len());
            *pos += n;
            return Ok(Some(Event::Text(&rest[..n])));
        }
        if rest.starts_with(b"<!--") {
            let end = rest.windows(3).position(|w| w == b"-->").ok_or(UpnpError::BadXml)?;
            *pos += end + 3;
            continue;
        }
        let mut quote = 0u8;
        let mut gt = None;
        for (i, &b) in rest.iter().enumerate().skip(1) {
            if quote != 0 {
                if b == quote {
                    quote = 0;
                }
            } else if b == b'"' || b == b'\'' {
                quote = b;
            } else if b == b'>' {
                gt = Some(i);
                break;
            }
        }
        let gt = gt.ok_or(UpnpError::BadXml)?;
        *pos += gt + 1;
        let inner = &rest[1..gt];
        if inner.first().is_some_and(|&b| b == b'?' || b == b'!') {
            continue;
        }
        let (closing, inner) = match inner.split_first() {
            Some((b'/', after)) => (true, after),
            _ => (false, inner),
        };
        let name_len = inner
            .iter()
            .position(|&b| is_xml_ws(b) || b == b'/')
            .unwrap_or(inner.len());
        let name = local(&inner[..name_len]);
        let empty = inner.last() == Some(&b'/');
        return Ok(Some(if closing || empty {
            Event::End(name)
        } else {
            Event::Start(name)
        }));
    }
}

/// The server's name and ContentDirectory control URL from its device description `xml`, fetched from `location`.
/// A relative controlURL is resolved against `URLBase` when the document has one, otherwise against `location`.
pub fn parse_description(xml: &[u8], location: &str) -> Result<Device, UpnpError> {
    if xml.len() > MAX_DESCRIPTION {
        return Err(UpnpError::TooLong);
    }
    let mut name_raw: Option<&[u8]> = None;
    let mut url_base: &[u8] = b"";
    let mut in_service = false;
    let (mut service_type, mut control): (&[u8], &[u8]) = (b"", b"");
    let mut found: Option<&[u8]> = None;
    let mut open: &[u8] = b"";
    let mut pos = 0;
    while let Some(event) = next_event(xml, &mut pos)? {
        match event {
            Event::Start(name) => {
                open = name;
                if name == b"service" {
                    in_service = true;
                    service_type = b"";
                    control = b"";
                }
            }
            Event::End(name) => {
                if name == b"service" && in_service {
                    if found.is_none() && trim_ws(service_type).starts_with(CONTENT_DIRECTORY) {
                        found = Some(control);
                    }
                    in_service = false;
                }
                open = b"";
            }
            Event::Text(text) => match open {
                b"friendlyName" if name_raw.is_none() => name_raw = Some(text),
                b"URLBase" => url_base = text,
                b"serviceType" if in_service => service_type = text,
                b"controlURL" if in_service => control = text,
                _ => {}
            },
        }
    }
    let control = found.ok_or(UpnpError::NoContentDirectory)?;

    let mut name_buf = [0u8; 4 * MAX_NAME];
    let (len, _) = decode_text(trim_ws(name_raw.unwrap_or(b"")), &mut name_buf)?;
    let text = match core::str::from_utf8(&name_buf[..len]) {
        Ok(s) => s,
        Err(e) => core::str::from_utf8(&name_buf[..e.valid_up_to()]).unwrap_or(""),
    };
    let mut name = String::new();
    for c in text.chars() {
        if name.push(c).is_err() {
            break;
        }
    }

    let mut base_buf = [0u8; MAX_URL];
    let base: &[u8] = match decode_text(trim_ws(url_base), &mut base_buf)? {
        (0, _) => location.as_bytes(),
        (len, true) => &base_buf[..len],
        (_, false) => return Err(UpnpError::BadUrl),
    };
    let mut control_buf = [0u8; MAX_URL];
    let control = match decode_text(trim_ws(control), &mut control_buf)? {
        (len, true) if len > 0 => &control_buf[..len],
        _ => return Err(UpnpError::BadUrl),
    };
    let mut out = [0u8; MAX_URL];
    let len = resolve_control(control, base, &mut out)?;
    let mut control_url = String::new();
    let text = core::str::from_utf8(&out[..len]).map_err(|_| UpnpError::BadUrl)?;
    control_url.push_str(text).map_err(|_| UpnpError::BadUrl)?;
    Ok(Device { name, control_url })
}

/// `control` (absolute `http://…`, `/path`, or relative to the base's folder) as an absolute URL in `out`.
fn resolve_control(control: &[u8], base: &[u8], out: &mut [u8]) -> Result<usize, UpnpError> {
    let bad = |_| UpnpError::BadUrl;
    let base = core::str::from_utf8(base).map_err(|_| UpnpError::BadUrl)?;
    let base = parse_url(base).map_err(bad)?;
    let control = core::str::from_utf8(control).map_err(|_| UpnpError::BadUrl)?;
    if control.starts_with("http://") || control.starts_with('/') {
        return resolve(control, &base, out).map_err(bad);
    }
    if control.contains("://") {
        return Err(UpnpError::BadUrl);
    }
    let path = base.path.split('?').next().unwrap_or("/");
    let folder = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let mut joined = [0u8; MAX_URL];
    let mut w = Writer::new(&mut joined);
    w.push(folder.as_bytes());
    w.push(control.as_bytes());
    let n = w.finish().ok_or(UpnpError::BadUrl)?;
    let joined = core::str::from_utf8(&joined[..n]).map_err(|_| UpnpError::BadUrl)?;
    resolve(joined, &base, out).map_err(bad)
}

/// The SOAP body of a Browse, in pieces (`emit` is called for each).
fn browse_body(object_id: &str, start: u32, count: u32, emit: &mut dyn FnMut(&[u8])) {
    emit(b"<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    emit(b"<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" ");
    emit(b"s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>");
    emit(b"<u:Browse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><ObjectID>");
    for &b in object_id.as_bytes() {
        match b {
            b'&' => emit(b"&amp;"),
            b'<' => emit(b"&lt;"),
            b'>' => emit(b"&gt;"),
            b'"' => emit(b"&quot;"),
            b'\'' => emit(b"&apos;"),
            _ => emit(&[b]),
        }
    }
    emit(b"</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter><StartingIndex>");
    emit(decimal(start, &mut [0u8; 10]));
    emit(b"</StartingIndex><RequestedCount>");
    emit(decimal(count, &mut [0u8; 10]));
    emit(b"</RequestedCount><SortCriteria></SortCriteria></u:Browse></s:Body></s:Envelope>");
}

/// `n` in decimal, in the end of `buf`.
fn decimal(n: u32, buf: &mut [u8; 10]) -> &[u8] {
    let mut i = buf.len();
    let mut n = n;
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[i..]
}

/// Writes the HTTP POST of a ContentDirectory `Browse` (BrowseDirectChildren of `object_id`, `count` entries from
/// `start`) to `control` into `out`; returns its length, or `None` if `out` is too small.
pub fn write_browse(out: &mut [u8], control: &Url, object_id: &str, start: u32, count: u32) -> Option<usize> {
    let mut body_len = 0u32;
    browse_body(object_id, start, count, &mut |piece| body_len += piece.len() as u32);
    let mut w = Writer::new(out);
    w.push(b"POST ");
    w.push(control.path.as_bytes());
    w.push(b" HTTP/1.1\r\nHost: ");
    w.push(control.host.as_bytes());
    if control.port != 80 {
        w.push(b":");
        w.push_u32(u32::from(control.port));
    }
    w.push(b"\r\nUser-Agent: ");
    w.push(super::http::USER_AGENT.as_bytes());
    w.push(b"\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n");
    w.push(b"SOAPACTION: \"urn:schemas-upnp-org:service:ContentDirectory:1#Browse\"\r\nContent-Length: ");
    w.push_u32(body_len);
    w.push(b"\r\nConnection: close\r\n\r\n");
    browse_body(object_id, start, count, &mut |piece| w.push(piece));
    w.finish()
}

/// The counts a Browse answered with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowseCounts {
    pub number_returned: u32,
    pub total_matches: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Between tags.
    Text,
    /// After `<`, up to `>`.
    Tag,
    /// After `&` inside `Result`, up to `;`.
    Entity,
    /// Inside `<![CDATA[` in `Result`, up to `]]>`.
    CData,
}

/// Elements whose text is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    None,
    NumberReturned,
    TotalMatches,
    ErrorCode,
}

/// The longest tag name kept (longer ones are cut, so they match nothing we look for).
const TAG_NAME: usize = 32;
/// The longest number text kept.
const NUMBER: usize = 16;
/// The longest entity name (`#x10FFFF` is 8).
const ENTITY: usize = 10;

/// Reads a Browse response body (a SOAP envelope) in pieces of any size: `Result`'s text goes to `out` with its
/// entities decoded (CDATA copied as it is), and NumberReturned, TotalMatches and a fault's errorCode are kept.
pub struct BrowseReader {
    state: State,
    in_result: bool,
    result_seen: bool,
    field: Field,
    name: [u8; TAG_NAME],
    name_len: usize,
    name_done: bool,
    closing: bool,
    quote: u8,
    last: u8,
    text: [u8; NUMBER],
    text_len: usize,
    entity: [u8; ENTITY],
    entity_len: usize,
    brackets: u8,
    number_returned: Option<u32>,
    total_matches: Option<u32>,
    error_code: Option<u32>,
    done: bool,
    error: Option<UpnpError>,
    /// `&` that doesn't start an entity is passed on as it is ([`BrowseReader::tolerant`]).
    tolerant: bool,
}

/// Free bytes of `out` a tolerant reader needs (an `&` passed on with what followed it: `&` + `ENTITY` + `;`).
const TOLERANT_OUT: usize = ENTITY + 2;

impl Default for BrowseReader {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowseReader {
    pub const fn new() -> Self {
        BrowseReader {
            state: State::Text,
            in_result: false,
            result_seen: false,
            field: Field::None,
            name: [0; TAG_NAME],
            name_len: 0,
            name_done: false,
            closing: false,
            quote: 0,
            last: 0,
            text: [0; NUMBER],
            text_len: 0,
            entity: [0; ENTITY],
            entity_len: 0,
            brackets: 0,
            number_returned: None,
            total_matches: None,
            error_code: None,
            done: false,
            error: None,
            tolerant: false,
        }
    }

    /// A reader that passes `&` not starting a known entity (a server that forgot to escape one, `&nbsp;`, a cut
    /// one) on into `Result`'s text as it is, rather than failing the answer (PLAN M8.34): the DIDL-Lite
    /// reader then keeps it as text. `out` needs [`TOLERANT_OUT`] free bytes rather than `MIN_OUT`.
    pub const fn tolerant() -> Self {
        let mut r = Self::new();
        r.tolerant = true;
        r
    }

    /// True once `</Envelope>` has been read.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The body has ended: the counts, or why there are none.
    pub fn finish(&self) -> Result<BrowseCounts, UpnpError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if !self.done {
            return Err(UpnpError::Truncated);
        }
        match (self.result_seen, self.number_returned, self.total_matches) {
            (true, Some(number_returned), Some(total_matches)) => Ok(BrowseCounts {
                number_returned,
                total_matches,
            }),
            _ => Err(UpnpError::MissingField),
        }
    }

    /// Reads from `input`, writing `Result`'s decoded text to the start of `out`. Stops when the input is used up,
    /// fewer than `MIN_OUT` bytes of `out` are free, or after `</Envelope>` (the bytes after it are not consumed).
    /// After an error every call returns it, and the call that failed reports no progress.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Result<Progress, UpnpError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if out.len() < MIN_OUT {
            self.error = Some(UpnpError::OutTooSmall);
            return Err(UpnpError::OutTooSmall);
        }
        let room = if self.tolerant { TOLERANT_OUT } else { MIN_OUT };
        let (mut consumed, mut written) = (0, 0);
        while consumed < input.len() && !self.done && out.len() - written >= room {
            let b = input[consumed];
            consumed += 1;
            if let Err(e) = self.step(b, out, &mut written) {
                self.error = Some(e);
                return Err(e);
            }
        }
        Ok(Progress { consumed, written })
    }

    fn emit(out: &mut [u8], written: &mut usize, bytes: &[u8]) {
        if let Some(dst) = out.get_mut(*written..*written + bytes.len()) {
            dst.copy_from_slice(bytes);
            *written += bytes.len();
        }
    }

    fn step(&mut self, b: u8, out: &mut [u8], written: &mut usize) -> Result<(), UpnpError> {
        match self.state {
            State::Text => {
                if b == b'<' {
                    self.state = State::Tag;
                    self.name_len = 0;
                    self.name_done = false;
                    self.closing = false;
                    self.quote = 0;
                    self.last = 0;
                } else if self.in_result {
                    if b == b'&' {
                        self.state = State::Entity;
                        self.entity_len = 0;
                    } else {
                        Self::emit(out, written, &[b]);
                    }
                } else if self.field != Field::None {
                    let slot = self.text.get_mut(self.text_len).ok_or(UpnpError::BadNumber)?;
                    *slot = b;
                    self.text_len += 1;
                }
            }
            State::Entity => {
                let name = self.entity.get(..self.entity_len).unwrap_or(&[]);
                if b == b';' {
                    match decode_entity(name) {
                        Some((bytes, len)) => Self::emit(out, written, &bytes[..len]),
                        None if self.tolerant => {
                            Self::emit(out, written, b"&");
                            Self::emit(out, written, name);
                            Self::emit(out, written, b";");
                        }
                        None => return Err(UpnpError::BadEntity),
                    }
                    self.state = State::Text;
                } else if self.tolerant && (self.entity_len == ENTITY || matches!(b, b'<' | b'&') || is_xml_ws(b)) {
                    // Not an entity: the `&` and what followed it as they are, then this byte as text.
                    Self::emit(out, written, b"&");
                    Self::emit(out, written, name);
                    self.state = State::Text;
                    return self.step(b, out, written);
                } else {
                    let slot = self.entity.get_mut(self.entity_len).ok_or(UpnpError::BadEntity)?;
                    *slot = b;
                    self.entity_len += 1;
                }
            }
            State::CData => {
                if b == b']' {
                    if self.brackets == 2 {
                        Self::emit(out, written, b"]");
                    } else {
                        self.brackets += 1;
                    }
                } else if b == b'>' && self.brackets == 2 {
                    self.brackets = 0;
                    self.state = State::Text;
                } else {
                    Self::emit(out, written, &b"]]"[..usize::from(self.brackets)]);
                    Self::emit(out, written, &[b]);
                    self.brackets = 0;
                }
            }
            State::Tag => {
                if self.quote != 0 {
                    if b == self.quote {
                        self.quote = 0;
                    }
                } else if b == b'>' {
                    self.state = State::Text;
                    let empty = self.last == b'/';
                    return self.end_of_tag(empty);
                } else if !self.name_done {
                    if self.name_len == 0 && b == b'/' && !self.closing {
                        self.closing = true;
                    } else if is_xml_ws(b) || b == b'/' {
                        self.name_done = true;
                    } else if self.name_len < TAG_NAME {
                        self.name[self.name_len] = b;
                        self.name_len += 1;
                        if self.in_result && &self.name[..self.name_len] == b"![CDATA[" {
                            self.state = State::CData;
                            self.brackets = 0;
                        }
                    }
                } else if b == b'"' || b == b'\'' {
                    self.quote = b;
                }
                if !is_xml_ws(b) {
                    self.last = b;
                }
            }
        }
        Ok(())
    }

    fn end_of_tag(&mut self, empty: bool) -> Result<(), UpnpError> {
        let full = &self.name[..self.name_len];
        if full.first().is_some_and(|&b| b == b'?' || b == b'!') {
            return if self.in_result {
                Err(UpnpError::UnescapedResult)
            } else {
                Ok(())
            };
        }
        let name = local(full);
        if self.in_result {
            if self.closing && name == b"Result" {
                self.in_result = false;
                return Ok(());
            }
            return Err(UpnpError::UnescapedResult);
        }
        if self.closing {
            if name == b"Envelope" {
                self.done = true;
            } else if name == b"Fault" {
                return Err(UpnpError::Fault(self.error_code.unwrap_or(0)));
            }
            let field = match name {
                b"NumberReturned" => Field::NumberReturned,
                b"TotalMatches" => Field::TotalMatches,
                b"errorCode" => Field::ErrorCode,
                _ => Field::None,
            };
            if field != Field::None && field == self.field {
                let n = super::parse_u32(trim_ws(&self.text[..self.text_len])).ok_or(UpnpError::BadNumber)?;
                match field {
                    Field::NumberReturned => self.number_returned = Some(n),
                    Field::TotalMatches => self.total_matches = Some(n),
                    _ => self.error_code = Some(n),
                }
            }
            self.field = Field::None;
            return Ok(());
        }
        self.field = Field::None;
        if name == b"Result" {
            self.result_seen = true;
            self.in_result = !empty;
        } else if !empty {
            self.field = match name {
                b"NumberReturned" => Field::NumberReturned,
                b"TotalMatches" => Field::TotalMatches,
                b"errorCode" => Field::ErrorCode,
                _ => Field::None,
            };
            self.text_len = 0;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `parts` in order through an `out` buffer of `out_len` bytes. Returns the decoded text, the input bytes
    /// consumed in total, and the first error.
    fn run(r: &mut BrowseReader, parts: &[&[u8]], out_len: usize) -> (Vec<u8>, usize, Option<UpnpError>) {
        let (mut text, mut used) = (Vec::new(), 0);
        let mut out = vec![0u8; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..100_000 {
                if rest.is_empty() || r.is_done() {
                    break;
                }
                match r.feed(rest, &mut out) {
                    Ok(p) => {
                        text.extend_from_slice(&out[..p.written]);
                        used += p.consumed;
                        rest = &rest[p.consumed..];
                    }
                    Err(e) => return (text, used, Some(e)),
                }
            }
        }
        (text, used, None)
    }

    /// A Browse response in the shape minidlna sends, around `result` (already escaped once).
    fn response(result: &str, number: &str, total: &str) -> Vec<u8> {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Result>{result}</Result>\r\n<NumberReturned>{number}</NumberReturned>\r\n<TotalMatches>{total}</TotalMatches>\r\n<UpdateID>0</UpdateID></u:BrowseResponse></s:Body></s:Envelope>\r\n"
        )
        .into_bytes()
    }

    /// The decoded text and the counts (or the error) of `body` fed whole.
    fn browse(body: &[u8]) -> Result<(Vec<u8>, BrowseCounts), UpnpError> {
        let mut r = BrowseReader::new();
        let (text, _, err) = run(&mut r, &[body], 1000);
        match err {
            Some(e) => Err(e),
            None => r.finish().map(|c| (text, c)),
        }
    }

    /// A device description with `device` inside `<root>`.
    fn description(url_base: &str, device: &str) -> std::string::String {
        format!(
            "<?xml version=\"1.0\"?>\r\n<root xmlns=\"urn:schemas-upnp-org:device-1-0\"><specVersion><major>1</major><minor>0</minor></specVersion>{url_base}<device>{device}</device></root>\r\n"
        )
    }

    /// A `<service>` element.
    fn service(kind: &str, control: &str) -> std::string::String {
        format!(
            "<service><serviceType>urn:schemas-upnp-org:service:{kind}</serviceType><serviceId>urn:upnp-org:serviceId:x</serviceId><SCPDURL>/x.xml</SCPDURL><controlURL>{control}</controlURL><eventSubURL>/evt/x</eventSubURL></service>"
        )
    }

    /// The control URL found for a description with this URLBase element and controlURL.
    fn control(location: &str, url_base: &str, url: &str) -> Result<std::string::String, UpnpError> {
        let device = format!(
            "<friendlyName>S</friendlyName><serviceList>{}</serviceList>",
            service("ContentDirectory:1", url)
        );
        parse_description(description(url_base, &device).as_bytes(), location).map(|d| d.control_url.as_str().into())
    }

    const ESCAPED: &str = "&lt;DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"&gt;&lt;container id=\"64$0\" parentID=\"64\" restricted=\"1\" childCount=\"3\"&gt;&lt;dc:title&gt;Rock &amp;amp; Roll&lt;/dc:title&gt;&lt;/container&gt;&lt;item id=\"64$1\" parentID=\"64\" restricted=\"1\"&gt;&lt;dc:title&gt;Song&lt;/dc:title&gt;&lt;res protocolInfo=\"http-get:*:audio/mpeg:*\"&gt;http://192.168.1.10:8200/MediaItems/22.mp3&lt;/res&gt;&lt;/item&gt;&lt;/DIDL-Lite&gt;";
    const DECODED: &str = "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><container id=\"64$0\" parentID=\"64\" restricted=\"1\" childCount=\"3\"><dc:title>Rock &amp; Roll</dc:title></container><item id=\"64$1\" parentID=\"64\" restricted=\"1\"><dc:title>Song</dc:title><res protocolInfo=\"http-get:*:audio/mpeg:*\">http://192.168.1.10:8200/MediaItems/22.mp3</res></item></DIDL-Lite>";

    // REQ: NET-1
    #[test]
    fn a_description_gives_name_and_control_url() {
        let device = format!(
            "<deviceType>urn:schemas-upnp-org:device:MediaServer:1</deviceType><friendlyName>Music &amp; Films</friendlyName><manufacturer>Example</manufacturer><serviceList>{}{}{}</serviceList>",
            service("ConnectionManager:1", "/ctl/ConnectionMgr"),
            service("ContentDirectory:1", "/ctl/ContentDir"),
            service("X_MS_MediaReceiverRegistrar:1", "/ctl/X_MS_MediaReceiverRegistrar"),
        );
        let d = parse_description(
            description("", &device).as_bytes(),
            "http://192.168.1.10:8200/rootDesc.xml",
        )
        .unwrap();
        assert_eq!(d.name.as_str(), "Music & Films");
        assert_eq!(d.control_url.as_str(), "http://192.168.1.10:8200/ctl/ContentDir");
    }

    // REQ: NET-1
    #[test]
    fn the_first_content_directory_in_any_device_wins() {
        let device = format!(
            "<friendlyName>Root</friendlyName><serviceList>{}{}</serviceList><deviceList><device><friendlyName>Inner</friendlyName><serviceList>{}{}</serviceList></device></deviceList><serviceList>{}</serviceList>",
            service("ConnectionManager:1", "/cm"),
            service("ContentDirectoryX:1", "/x"),
            service("AVTransport:1", "/av"),
            service("ContentDirectory:2", "/a"),
            service("ContentDirectory:1", "/b"),
        );
        let d = parse_description(description("", &device).as_bytes(), "http://h:1/d.xml").unwrap();
        assert_eq!(d.name.as_str(), "Root");
        assert_eq!(d.control_url.as_str(), "http://h:1/a");

        let device = format!(
            "<controlURL>/stray</controlURL><serviceList>{}</serviceList>",
            service("ContentDirectory:1", "/cd")
        );
        let d = parse_description(description("", &device).as_bytes(), "http://h/d.xml").unwrap();
        assert_eq!(d.control_url.as_str(), "http://h/cd");
        assert_eq!(d.name.as_str(), "");
    }

    // REQ: NET-1
    #[test]
    fn control_urls_resolve_against_url_base_or_location() {
        let loc = "http://192.168.1.10:8200/desc/root.xml";
        let base = "<URLBase>http://10.0.0.3:8080/base/</URLBase>";
        assert_eq!(
            control(loc, "", "http://10.0.0.2:9000/cd/control").unwrap(),
            std::string::String::from("http://10.0.0.2:9000/cd/control")
        );
        assert_eq!(
            control(loc, "", "/ctl/cd").unwrap(),
            std::string::String::from("http://192.168.1.10:8200/ctl/cd")
        );
        assert_eq!(
            control(loc, "", "cd/control").unwrap(),
            std::string::String::from("http://192.168.1.10:8200/desc/cd/control")
        );
        assert_eq!(
            control("http://h/d/x.xml?v=1/2", "", "rel").unwrap(),
            std::string::String::from("http://h/d/rel")
        );
        assert_eq!(
            control("http://h", "", "rel").unwrap(),
            std::string::String::from("http://h/rel")
        );
        assert_eq!(
            control(loc, base, "/ctl").unwrap(),
            std::string::String::from("http://10.0.0.3:8080/ctl")
        );
        assert_eq!(
            control(loc, base, "cd/control").unwrap(),
            std::string::String::from("http://10.0.0.3:8080/base/cd/control")
        );
        assert_eq!(
            control(loc, "<URLBase> </URLBase>", "cd").unwrap(),
            std::string::String::from("http://192.168.1.10:8200/desc/cd")
        );
        assert_eq!(
            control(loc, "<URLBase/>", "cd").unwrap(),
            std::string::String::from("http://192.168.1.10:8200/desc/cd")
        );

        for c in ["https://h/c", "//h/c", "", "  ", "ftp://h/c", "a b"] {
            assert_eq!(control(loc, "", c), Err(UpnpError::BadUrl));
        }
        assert_eq!(
            control(loc, "<URLBase>ftp://x/</URLBase>", "cd"),
            Err(UpnpError::BadUrl)
        );
        assert_eq!(control("not a url", "", "cd"), Err(UpnpError::BadUrl));
        assert_eq!(control("not a url", "", "http://h/c"), Err(UpnpError::BadUrl));

        let p = std::string::String::from("p").repeat(MAX_URL - 9);
        let long = format!("/{}", p);
        assert_eq!(control("http://h/", "", &long).unwrap().len(), MAX_URL);
        let p = std::string::String::from("p").repeat(MAX_URL - 8);
        let long = format!("/{}", p);
        assert_eq!(control("http://h/", "", &long), Err(UpnpError::BadUrl));
    }

    // REQ: NET-1
    #[test]
    fn namespaces_whitespace_comments_and_entities() {
        let xml = "\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE root>\n<r:root xmlns:r=\"urn:schemas-upnp-org:device-1-0\" note='a>b' other=\"c>d\">\n  <r:device>\n    <!-- a > b <friendlyName>Wrong</friendlyName> <controlURL>/wrong</controlURL> -->\n    <r:friendlyName note='a>Wrong'>\n      Caf&#233; &#x263A; &#X263a; &quot;Q&apos; &lt;&gt;\n    </r:friendlyName>\n    <r:serviceList>\n      <r:service>\n        <r:serviceType>\n          urn:schemas-upnp-org:service:ContentDirectory:1\n        </r:serviceType>\n        <r:controlURL>\n          /ctl/cd?a=1&amp;b=2\n        </r:controlURL>\n      </r:service>\n    </r:serviceList>\n  </r:device>\n</r:root>\n";
        let d = parse_description(xml.as_bytes(), "http://h:8200/root.xml").unwrap();
        assert_eq!(d.name.as_str(), "Caf\u{E9} \u{263A} \u{263A} \"Q' <>");
        assert_eq!(d.control_url.as_str(), "http://h:8200/ctl/cd?a=1&b=2");
    }

    // REQ: NET-1
    #[test]
    fn missing_services_and_bad_xml_are_errors() {
        let cd = service("ContentDirectory:1", "/cd");
        assert_eq!(
            parse_description(
                description(
                    "",
                    &format!("<serviceList>{}</serviceList>", service("ConnectionManager:1", "/cm"))
                )
                .as_bytes(),
                "http://h/d.xml"
            ),
            Err(UpnpError::NoContentDirectory)
        );
        assert_eq!(
            parse_description(b"", "http://h/d.xml"),
            Err(UpnpError::NoContentDirectory)
        );
        for bad in [
            format!("<root>{}<device", cd),
            format!("<root>{}<!-- x", cd),
            format!("<root a=\"x>{}", cd),
        ] {
            assert_eq!(
                parse_description(bad.as_bytes(), "http://h/d.xml"),
                Err(UpnpError::BadXml)
            );
        }
        for name in [
            "&nbsp;",
            "&;",
            "&#;",
            "&#x;",
            "&#0;",
            "&#xD800;",
            "&#x110000;",
            "&#12a;",
            "& amp;",
            "&amp",
            "&abcdefghij;",
        ] {
            let xml = format!("<root><friendlyName>{}</friendlyName>{}</root>", name, cd);
            assert_eq!(
                parse_description(xml.as_bytes(), "http://h/d.xml"),
                Err(UpnpError::BadEntity)
            );
        }
        let xml = format!("<root><friendlyName>&#x10FFFF;&#1114111;</friendlyName>{}</root>", cd);
        assert_eq!(
            parse_description(xml.as_bytes(), "http://h/d.xml")
                .unwrap()
                .name
                .as_str(),
            "\u{10FFFF}\u{10FFFF}"
        );

        let mut exact = format!("<root>{}</root>", cd);
        exact.push_str(&" ".repeat(MAX_DESCRIPTION - exact.len()));
        assert_eq!(exact.len(), MAX_DESCRIPTION);
        assert_eq!(
            parse_description(exact.as_bytes(), "http://h/d.xml")
                .unwrap()
                .control_url
                .as_str(),
            "http://h/cd"
        );
        exact.push(' ');
        assert_eq!(
            parse_description(exact.as_bytes(), "http://h/d.xml"),
            Err(UpnpError::TooLong)
        );
    }

    // REQ: NET-1
    #[test]
    fn long_names_are_cut_at_a_character() {
        let cd = service("ContentDirectory:1", "/cd");
        let name = |text: &str| {
            parse_description(
                format!("<root><friendlyName>{}</friendlyName>{}</root>", text, cd).as_bytes(),
                "http://h/",
            )
            .unwrap()
            .name
            .as_str()
            .to_string()
        };
        assert_eq!(name(&"a".repeat(64)), "a".repeat(64));
        assert_eq!(name(&"a".repeat(70)), "a".repeat(64));
        assert_eq!(name(&format!("{}{}", "a".repeat(63), "\u{E9}")), "a".repeat(63));
        assert_eq!(
            name(&format!("{}{}", "a".repeat(62), "\u{E9}")),
            format!("{}{}", "a".repeat(62), "\u{E9}")
        );
        assert_eq!(name(&"&amp;".repeat(300)), "&".repeat(64));
        assert_eq!(name(""), "");
        assert_eq!(name("First</friendlyName><friendlyName>Second"), "First");
    }

    // REQ: NET-1
    #[test]
    fn the_browse_request_is_exact() {
        let body = "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:Browse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><ObjectID>0</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter><StartingIndex>0</StartingIndex><RequestedCount>50</RequestedCount><SortCriteria></SortCriteria></u:Browse></s:Body></s:Envelope>";
        assert_eq!(body.len(), 452);
        let head = "POST /ctl/ContentDir HTTP/1.1\r\nHost: 192.168.1.10:8200\r\nUser-Agent: pico2plus-synth\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPACTION: \"urn:schemas-upnp-org:service:ContentDirectory:1#Browse\"\r\nContent-Length: 452\r\nConnection: close\r\n\r\n";
        let mut out = [0u8; 1024];
        let n = write_browse(
            &mut out,
            &parse_url("http://192.168.1.10:8200/ctl/ContentDir").unwrap(),
            "0",
            0,
            50,
        )
        .unwrap();
        let want = format!("{}{}", head, body);
        assert_eq!(&out[..n], want.as_bytes());

        let n = write_browse(&mut out, &parse_url("http://server/cd").unwrap(), "0", 0, 50).unwrap();
        assert!(out.starts_with(b"POST /cd HTTP/1.1\r\nHost: server\r\nUser-Agent: pico2plus-synth"));
        let req = core::str::from_utf8(&out[..n]).unwrap();
        assert!(req.starts_with("POST /cd HTTP/1.1\r\nHost: server\r\nUser-Agent: pico2plus-synth"));
        assert!(!req.contains("Host: server:80"));
    }

    // REQ: NET-1
    #[test]
    fn object_ids_are_escaped_and_the_length_counts_the_body() {
        let url = parse_url("http://h:8200/c").unwrap();
        let id = "64$1&<x>\"'";
        let mut out = [0u8; 1024];
        let n = write_browse(&mut out, &url, id, 4_294_967_295, 7).unwrap();
        let req = core::str::from_utf8(&out[..n]).unwrap();
        assert!(req.contains("<ObjectID>64$1&amp;&lt;x&gt;&quot;&apos;</ObjectID>"));
        assert!(req.contains("<StartingIndex>4294967295</StartingIndex><RequestedCount>7</RequestedCount>"));
        let at = req.find("\r\n\r\n").unwrap();
        let (head, body) = (&req[..at], &req[at + 4..]);
        assert!(head.ends_with(&format!("\r\nContent-Length: {}\r\nConnection: close", body.len())));
        assert_eq!(body.len(), 452 + 29 + 9 - 1);

        let mut exact = vec![0u8; n];
        assert_eq!(write_browse(&mut exact, &url, id, 4_294_967_295, 7), Some(n));
        let mut short = vec![0u8; n - 1];
        assert_eq!(write_browse(&mut short, &url, id, 4_294_967_295, 7), None);
    }

    // REQ: NET-1
    #[test]
    fn a_browse_response_gives_its_result_and_counts() {
        let (text, c) = browse(&response(ESCAPED, "2", "7")).unwrap();
        assert_eq!(text, DECODED.as_bytes());
        assert_eq!(
            c,
            BrowseCounts {
                number_returned: 2,
                total_matches: 7
            }
        );

        let (text, c) = browse(&response("", " 0\r\n", "\t4294967295 ")).unwrap();
        assert_eq!(text, b"");
        assert_eq!(
            c,
            BrowseCounts {
                number_returned: 0,
                total_matches: 4_294_967_295
            }
        );

        let b = b"<e:Envelope><e:Body><m:BrowseResponse><m:Result xmlns:dt=\"urn:x\" dt:dt=\"string\">a&gt;b</m:Result><m:TotalMatches>3</m:TotalMatches><m:NumberReturned>1</m:NumberReturned></m:BrowseResponse></e:Body></e:Envelope>";
        let (text, c) = browse(b).unwrap();
        assert_eq!(text, b"a>b");
        assert_eq!(
            c,
            BrowseCounts {
                number_returned: 1,
                total_matches: 3
            }
        );

        let b = b"<Envelope><Result/><NumberReturned>0</NumberReturned><TotalMatches>0</TotalMatches></Envelope>";
        let (text, c) = browse(b).unwrap();
        assert_eq!(text, b"");
        assert_eq!(
            c,
            BrowseCounts {
                number_returned: 0,
                total_matches: 0
            }
        );
    }

    // REQ: NET-1
    #[test]
    fn every_split_gives_the_same_result() {
        let result = format!(
            "{}{}",
            ESCAPED, "&#x263A;&#128512;<![CDATA[<a x=\"\"][>]]b]</a>]]><![CDATA[c]]]]><![CDATA[]]>"
        );
        let want = format!("{}{}", DECODED, "\u{263A}\u{1F600}<a x=\"\"][>]]b]</a>c]]");
        let body = response(&result, "2", "7");
        for at in 0..=body.len() {
            for &out_len in &[MIN_OUT, 1000] {
                let mut r = BrowseReader::new();
                let (text, used, err) = run(&mut r, &[&body[..at], &body[at..]], out_len);
                assert_eq!(err, None);
                assert_eq!(text, want.as_bytes());
                assert_eq!(used, body.len() - 2);
                assert_eq!(
                    r.finish().unwrap(),
                    BrowseCounts {
                        number_returned: 2,
                        total_matches: 7
                    }
                );
            }
        }
        let mut r = BrowseReader::new();
        let parts: Vec<&[u8]> = body.chunks(1).collect();
        let (text, used, err) = run(&mut r, &parts, MIN_OUT);
        assert_eq!(err, None);
        assert_eq!(text, want.as_bytes());
        assert_eq!(used, body.len() - 2);
        assert_eq!(
            r.finish().unwrap(),
            BrowseCounts {
                number_returned: 2,
                total_matches: 7
            }
        );
    }

    // REQ: NET-1
    #[test]
    fn entities_are_decoded_once() {
        let (text, _) = browse(&response(
            "&amp;amp; &lt;x&gt; &quot;&apos; &#65;&#x42;&#X263a; &#128512;&#x10FFFF;",
            "1",
            "1",
        ))
        .unwrap();
        let want = std::string::String::from("&amp; <x> \"' AB\u{263A} \u{1F600}\u{10FFFF}");
        assert_eq!(text, want.as_bytes());

        for e in [
            "&nbsp;",
            "&;",
            "&#;",
            "&#x;",
            "&#0;",
            "&#xD800;",
            "&#x110000;",
            "&#12a;",
            "&#1234567890;",
            "&abcdefghij;",
            "&abcdefghijk;",
            "&lt",
        ] {
            assert_eq!(browse(&response(e, "1", "1")), Err(UpnpError::BadEntity));
        }

        let (text, _) = browse(&response("&#0000065;&#x000041;&#X42;", "1", "1")).unwrap();
        assert_eq!(text, b"AAB");
    }

    // REQ: NET-1
    #[test]
    fn a_tolerant_reader_passes_on_what_is_not_an_entity() {
        // What the strict reader refuses (above), as text: the DIDL-Lite reader keeps it (PLAN M8.34).
        let raw = "&nbsp;|&;|&#0;|&abcdefghij;|&abcdefghijk;|Rock & Roll|&amp;&&lt;|AT&T&";
        let body = response(&format!("{raw}&lt;"), "1", "1");
        for piece in [1, 5, body.len()] {
            let mut r = BrowseReader::tolerant();
            let parts: Vec<&[u8]> = body.chunks(piece).collect();
            let (text, _, err) = run(&mut r, &parts, TOLERANT_OUT);
            assert_eq!(err, None, "pieces of {piece}");
            assert_eq!(
                std::str::from_utf8(&text).unwrap(),
                "&nbsp;|&;|&#0;|&abcdefghij;|&abcdefghijk;|Rock & Roll|&&<|AT&T&<",
                "pieces of {piece}"
            );
            assert_eq!(r.finish().map(|c| c.total_matches), Ok(1));
        }
        // An `&` just before the end of Result (no `;`) too.
        let mut r = BrowseReader::tolerant();
        let (text, _, err) = run(&mut r, &[&response("x &", "0", "0")], 64);
        assert_eq!((std::str::from_utf8(&text).unwrap(), err), ("x &", None));
        assert!(r.finish().is_ok());
    }

    // REQ: NET-1
    #[test]
    fn cdata_is_copied_as_it_is() {
        let r = "x&lt;<![CDATA[<a x=\"\"][>]]b]&amp;</a>]]>&gt;<![CDATA[c]]]]><![CDATA[]]>";
        let (text, _) = browse(&response(r, "1", "1")).unwrap();
        assert_eq!(text, b"x<<a x=\"\"][>]]b]&amp;</a>>c]]");
    }

    // REQ: NET-1
    #[test]
    fn a_fault_gives_its_error_code() {
        let body = b"<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode> 701 </errorCode><errorDescription>No such object</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>\r\n";
        let mut r = BrowseReader::new();
        let mut out = vec![0u8; 1000];
        let (_, _, err) = run(&mut r, &[body], 1000);
        assert_eq!(err, Some(UpnpError::Fault(701)));
        assert_eq!(r.feed(b"<x>", &mut out), Err(UpnpError::Fault(701)));
        assert_eq!(r.finish(), Err(UpnpError::Fault(701)));

        assert_eq!(
            browse(b"<s:Envelope><s:Body><s:Fault><faultstring>x</faultstring></s:Fault></s:Body></s:Envelope>"),
            Err(UpnpError::Fault(0))
        );
    }

    // REQ: NET-1
    #[test]
    fn bad_counts_and_raw_tags_in_result_are_errors() {
        for n in ["x", "", "-1", "1 2", "4294967296", "99999999999", "       0000000001"] {
            assert_eq!(browse(&response("", n, "1")), Err(UpnpError::BadNumber));
            assert_eq!(browse(&response("", "1", n)), Err(UpnpError::BadNumber));
        }
        let (text, c) = browse(&response("", "      0000000001", "1")).unwrap();
        assert_eq!(text, b"");
        assert_eq!(c.number_returned, 1);

        for r in ["<DIDL-Lite/>", "&lt;a&gt;<b>", "<!-- c -->", "<?pi?>", "</Other>"] {
            assert_eq!(browse(&response(r, "1", "1")), Err(UpnpError::UnescapedResult));
        }

        let b = b"<Envelope><Result/><UpdateID>x</UpdateID><NumberReturned>1</NumberReturned><TotalMatches>2</TotalMatches></Envelope>";
        let (_, c) = browse(b).unwrap();
        assert_eq!(
            c,
            BrowseCounts {
                number_returned: 1,
                total_matches: 2
            }
        );
    }

    // REQ: NET-1
    #[test]
    fn missing_parts_truncation_and_bytes_after_the_end() {
        let body = response(ESCAPED, "2", "7");
        let mut r = BrowseReader::new();
        let (text, used, err) = run(&mut r, &[&body[..body.len() - 20]], 1000);
        assert_eq!(err, None);
        assert!(text.len() <= DECODED.len());
        assert_eq!(used, body.len() - 20);
        assert!(!r.is_done());
        assert_eq!(r.finish(), Err(UpnpError::Truncated));
        assert_eq!(BrowseReader::new().finish(), Err(UpnpError::Truncated));

        assert_eq!(
            browse(b"<Envelope><Result>a</Result><NumberReturned>1</NumberReturned></Envelope>"),
            Err(UpnpError::MissingField)
        );
        assert_eq!(
            browse(b"<Envelope><Result>a</Result><TotalMatches>1</TotalMatches></Envelope>"),
            Err(UpnpError::MissingField)
        );
        assert_eq!(
            browse(b"<Envelope><NumberReturned>1</NumberReturned><TotalMatches>1</TotalMatches></Envelope>"),
            Err(UpnpError::MissingField)
        );

        let mut all = body.clone();
        all.extend_from_slice(b"NEXT");
        let mut r = BrowseReader::new();
        let mut out = vec![0u8; 4096];
        let p = r.feed(&all, &mut out).unwrap();
        assert_eq!(p.consumed, body.len() - 2);
        assert_eq!(p.written, DECODED.len());
        assert!(r.is_done());
        assert_eq!(
            r.feed(b"more", &mut out),
            Ok(Progress {
                consumed: 0,
                written: 0
            })
        );
        assert_eq!(
            r.finish().unwrap(),
            BrowseCounts {
                number_returned: 2,
                total_matches: 7
            }
        );

        let mut r = BrowseReader::new();
        let mut out = vec![0u8; 1000];
        assert_eq!(r.feed(&body, &mut out[..MIN_OUT - 1]), Err(UpnpError::OutTooSmall));
        assert_eq!(r.feed(&body, &mut out), Err(UpnpError::OutTooSmall));
    }

    // REQ: NET-1
    #[test]
    fn a_failing_feed_reports_no_progress() {
        let mut r = BrowseReader::new();
        let mut out = vec![0u8; 64];
        let p = r.feed(b"<Envelope><Result>ab", &mut out).unwrap();
        assert_eq!(p.consumed, 20);
        assert_eq!(&out[..p.written], b"ab");
        assert_eq!(r.feed(b"cd&bad;ef", &mut out), Err(UpnpError::BadEntity));
        assert_eq!(r.feed(b"gh", &mut out), Err(UpnpError::BadEntity));
        assert_eq!(r.finish(), Err(UpnpError::BadEntity));
    }
}

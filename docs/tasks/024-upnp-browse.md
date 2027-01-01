## Task 024: UPnP media servers: device description, Browse request and its response  (PLAN M8.23, REQ NET-1)

### Goal
The next piece of network audio that can be tested on the PC, after task 021's HTTP and SSDP: in `synth-core`
(no_std, no heap), (a) read a UPnP media server's **device description** (the XML at SSDP's `LOCATION`) for the
server's name and the absolute URL of its ContentDirectory control point, (b) write the **`Browse` request** (an
HTTP POST with a SOAP body) that lists a folder, a page at a time, and (c) read the **Browse response** in pieces of
any size: its `Result` element (a DIDL-Lite document, escaped once inside the SOAP XML) comes out unescaped, and its
`NumberReturned` and `TotalMatches` counts are kept; a SOAP fault gives its UPnP `errorCode`. Reading DIDL-Lite itself
(titles, `res` URLs) is a separate task. **All the code is given below; your work is the tests**, and a script plants
26 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 024` in your copy of the tree.

### Read first
- PLAN.md M8.23 (the bullet "UPnP/DLNA") and REQUIREMENTS.md NET-1.
- `crates/synth-core/src/net/mod.rs` (`Writer`, `parse_u32`) and, in `crates/synth-core/src/net/http.rs`, only
  `Url`, `parse_url`, `resolve` and `Progress` (this task uses them; don't change them).
- Nothing else.

### Files
- Create: `crates/synth-core/src/net/upnp.rs` (the code below, then your tests at its end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/net/mod.rs`: add the line `pub mod upnp;` right after the line `pub mod ssdp;`
  (nothing else in that file).
- Your report: `docs/tasks/024-upnp-browse-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/024-upnp.tsv`.

### Behaviour (what the given code does; your tests check it)
1. **Description** (`parse_description(xml, location)`): the whole document in one buffer, at most `MAX_DESCRIPTION`
   (16384) bytes (one more is `TooLong`). It walks tags and text: `<?…>` and `<!…>` (DOCTYPE) are skipped up to the
   next `>`, comments up to `-->`; a tag ends at the first `>` **outside** quotes (`'…'` or `"…"`); a tag or comment
   without its end is `BadXml`. Names are compared without their namespace prefix (`r:friendlyName` is
   `friendlyName`). `<x/>` is an empty element. Text values are trimmed of space, tab, CR and LF and then have their
   entities decoded (item 4).
   - **Name**: the **first** `friendlyName` in the document (the root device's comes before embedded devices'), cut to
     at most `MAX_NAME` (64) bytes at a character boundary; empty if there is none.
   - **Service**: the **first** `<service>` (in any device, embedded ones included) whose trimmed `serviceType`
     starts with `urn:schemas-upnp-org:service:ContentDirectory:` (any version; `ContentDirectoryX:1` doesn't count);
     its `controlURL`. None: `NoContentDirectory` (an empty document too).
   - **Control URL**: the base is the document's `URLBase` when it has a non-empty one, else `location`; the base
     must be a URL `http::parse_url` accepts. `http://…` stays as it is; `/path` goes on the base's host and port;
     anything else without `://` is relative to the base path's folder (the path up to its last `/`, ignoring a
     `?query`: base `http://h/d/x.xml?v=1/2` + `rel` → `http://h/d/rel`; base `http://h` + `rel` → `http://h/rel`).
     Empty, `https://`, `ftp://`, `//host/…`, a bad base, a URLBase or controlURL longer than `MAX_URL` (256) bytes, or a
     result that `parse_url` refuses or that is longer than 256 bytes: `BadUrl`.
2. **The request** (`write_browse(out, control, object_id, start, count)`): exactly
   `POST <path> HTTP/1.1\r\nHost: <host>[:<port> only if not 80]\r\nUser-Agent: pico2plus-synth\r\nContent-Type: text/xml; charset="utf-8"\r\nSOAPACTION: "urn:schemas-upnp-org:service:ContentDirectory:1#Browse"\r\nContent-Length: <body length>\r\nConnection: close\r\n\r\n`
   then the body (test 7 gives it whole). The object id is escaped (`&` `<` `>` `"` `'` → `&amp;` `&lt;` `&gt;`
   `&quot;` `&apos;`); `start` and `count` in decimal. `None` if `out` is too small (exactly the length is enough).
3. **The response** (`BrowseReader`): `feed(input, out)` reads the HTTP body (from task 021's `Response`) in pieces
   of any size and returns `Progress { consumed, written }`. Inside `<Result>` (any prefix, any attributes) the text
   goes to `out` with **one** level of entities decoded (so `&amp;amp;` becomes `&amp;`: the DIDL-Lite's own
   escaping stays for the DIDL-Lite reader), and `<![CDATA[ … ]]>` is copied as it is (the CDATA ends at the first
   `]]>`; extra `]` before it are content). Any other tag inside `Result` (an unescaped element, a comment, `<?…?>`,
   a wrong end tag) is `UnescapedResult`. `<Result/>` is an empty result. Outside `Result`, only the text of
   `NumberReturned`, `TotalMatches` and `errorCode` is kept: at most 16 bytes (more is `BadNumber`), trimmed of
   space, tab, CR, LF, then a decimal `u32` of at most 10 digits (else `BadNumber`). `</Fault>` (any prefix) is the
   error `Fault(errorCode)`, `Fault(0)` without an errorCode. `</Envelope>` ends the response: `is_done()`, and the
   bytes after it are **not consumed**; once done, `feed` consumes nothing.
4. **Entities** (both readers): `&lt;` `&gt;` `&amp;` `&quot;` `&apos;`, `&#` + 1–7 decimal digits, `&#x` or `&#X`
   + 1–6 hex digits (either case); the code point must be a Unicode scalar value other than 0 (so not `&#0;`, not
   a surrogate `&#xD800;`, not above `&#x10FFFF;`), and is written as UTF-8 (up to 4 bytes). Anything else, or a
   name longer than 10 bytes before its `;`, is `BadEntity`.
5. **`out` and errors**: `feed` processes a byte only while at least `MIN_OUT` (4) bytes of `out` are free (so a
   decoded entity always fits), and stops when the input is used up, `out` is too full, or the response is done.
   `out` shorter than `MIN_OUT` is `OutTooSmall`. After any error every `feed` and `finish` returns that same error,
   and a `feed` that fails reports no progress.
6. **`finish()`** (the body ended): the stored error if there was one; `Truncated` before `</Envelope>`;
   `MissingField` without a `Result` element, a `NumberReturned` or a `TotalMatches`; else
   `Ok(BrowseCounts { number_returned, total_matches })`.

Decisions behind the code (don't change them): servers normally escape the DIDL-Lite in `Result`; a few wrap it in
CDATA, so CDATA is accepted; servers that put raw DIDL-Lite elements in `Result` break the SOAP schema and are
refused (`UnescapedResult`) rather than guessed at. The description is read whole because it is small (minidlna's is
about 3 KB) and comes once per server.

### The code (use it as given: `dev/mutations/024-upnp.tsv` finds its lines by their exact text)
Copy the block into the new file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/net/upnp.rs` (then your `mod tests` after it)

```rust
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
}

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
        }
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
        let (mut consumed, mut written) = (0, 0);
        while consumed < input.len() && !self.done && out.len() - written >= MIN_OUT {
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
                if b == b';' {
                    let (bytes, len) = decode_entity(&self.entity[..self.entity_len]).ok_or(UpnpError::BadEntity)?;
                    Self::emit(out, written, &bytes[..len]);
                    self.state = State::Text;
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
```

#### `crates/synth-core/src/net/mod.rs`

Add one line after `pub mod ssdp;`:

```rust
pub mod upnp;
```

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test (`b"..."`, `format!`); no files. Exact values everywhere: these are bytes and
counts. In tests, write `std::string::String` for a std string (`String` there is `heapless::String`, from `use
super::*`).

**In `upnp.rs`, `mod tests`**: start with these helpers and constants, as given:

```rust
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
```

1. `a_description_gives_name_and_control_url`: `device` =
   `<deviceType>urn:schemas-upnp-org:device:MediaServer:1</deviceType><friendlyName>Music &amp; Films</friendlyName><manufacturer>Example</manufacturer><serviceList>`
   + `service("ConnectionManager:1", "/ctl/ConnectionMgr")` + `service("ContentDirectory:1", "/ctl/ContentDir")` +
   `service("X_MS_MediaReceiverRegistrar:1", "/ctl/X_MS_MediaReceiverRegistrar")` + `</serviceList>`;
   `parse_description(description("", &device).as_bytes(), "http://192.168.1.10:8200/rootDesc.xml")` → name
   `"Music & Films"`, control URL `"http://192.168.1.10:8200/ctl/ContentDir"`.
2. `the_first_content_directory_in_any_device_wins`: `device` =
   `<friendlyName>Root</friendlyName><serviceList>` + service `ConnectionManager:1` `/cm` + service
   `ContentDirectoryX:1` `/x` + `</serviceList><deviceList><device><friendlyName>Inner</friendlyName><serviceList>` +
   service `AVTransport:1` `/av` + service `ContentDirectory:2` `/a` +
   `</serviceList></device></deviceList><serviceList>` + service `ContentDirectory:1` `/b` + `</serviceList>`, location
   `"http://h:1/d.xml"` → name `"Root"`, control `"http://h:1/a"`. And `device` =
   `<controlURL>/stray</controlURL><serviceList>` + service `ContentDirectory:1` `/cd` + `</serviceList>`, location
   `"http://h/d.xml"` → control `"http://h/cd"`, name `""`.
3. `control_urls_resolve_against_url_base_or_location`: with the `control` helper and `loc` =
   `"http://192.168.1.10:8200/desc/root.xml"`:

   | location | URLBase element | controlURL | result |
   |---|---|---|---|
   | loc | `""` | `http://10.0.0.2:9000/cd/control` | `http://10.0.0.2:9000/cd/control` |
   | loc | `""` | `/ctl/cd` | `http://192.168.1.10:8200/ctl/cd` |
   | loc | `""` | `cd/control` | `http://192.168.1.10:8200/desc/cd/control` |
   | `http://h/d/x.xml?v=1/2` | `""` | `rel` | `http://h/d/rel` |
   | `http://h` | `""` | `rel` | `http://h/rel` |
   | loc | `<URLBase>http://10.0.0.3:8080/base/</URLBase>` | `/ctl` | `http://10.0.0.3:8080/ctl` |
   | loc | the same | `cd/control` | `http://10.0.0.3:8080/base/cd/control` |
   | loc | `<URLBase> </URLBase>` | `cd` | `http://192.168.1.10:8200/desc/cd` |
   | loc | `<URLBase/>` | `cd` | `http://192.168.1.10:8200/desc/cd` |

   `BadUrl` for loc, `""` and each controlURL of `["https://h/c", "//h/c", "", "  ", "ftp://h/c", "a b"]`; for loc,
   `<URLBase>ftp://x/</URLBase>`, `cd`; for location `"not a url"`, `""`, and `cd` or `http://h/c`. Length limit:
   location `"http://h/"`, controlURL `/` + (MAX_URL − 9) × `p` → a URL of exactly `MAX_URL` bytes; `/` +
   (MAX_URL − 8) × `p` → `BadUrl`.
4. `namespaces_whitespace_comments_and_entities`: this document

   ```rust
   let xml = "\u{FEFF}<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE root>\n<r:root xmlns:r=\"urn:schemas-upnp-org:device-1-0\" note='a>b' other=\"c>d\">\n  <r:device>\n    <!-- a > b <friendlyName>Wrong</friendlyName> <controlURL>/wrong</controlURL> -->\n    <r:friendlyName note='a>Wrong'>\n      Caf&#233; &#x263A; &#X263a; &quot;Q&apos; &lt;&gt;\n    </r:friendlyName>\n    <r:serviceList>\n      <r:service>\n        <r:serviceType>\n          urn:schemas-upnp-org:service:ContentDirectory:1\n        </r:serviceType>\n        <r:controlURL>\n          /ctl/cd?a=1&amp;b=2\n        </r:controlURL>\n      </r:service>\n    </r:serviceList>\n  </r:device>\n</r:root>\n";
   ```
   with location `"http://h:8200/root.xml"` → name `"Café ☺ ☺ \"Q' <>"`, control `"http://h:8200/ctl/cd?a=1&b=2"`.
5. `missing_services_and_bad_xml_are_errors` (location `"http://h/d.xml"`, `cd` = `service("ContentDirectory:1", "/cd")`):
   `description("", "<serviceList>" + service ConnectionManager:1 /cm + "</serviceList>")` → `NoContentDirectory`;
   `b""` → `NoContentDirectory`; `"<root>{cd}<device"`, `"<root>{cd}<!-- x"`, `"<root a=\"x>{cd}"` → `BadXml`. Each of
   `["&nbsp;", "&;", "&#;", "&#x;", "&#0;", "&#xD800;", "&#x110000;", "&#12a;", "& amp;", "&amp", "&abcdefghij;"]` as
   the name in `"<root><friendlyName>{name}</friendlyName>{cd}</root>"` → `BadEntity`; the name `&#x10FFFF;&#1114111;`
   → `"\u{10FFFF}\u{10FFFF}"`. Size: `"<root>{cd}</root>"` padded with spaces to exactly `MAX_DESCRIPTION` bytes →
   control `"http://h/cd"`; one space more → `TooLong`.
6. `long_names_are_cut_at_a_character`: friendlyName in `"<root><friendlyName>{text}</friendlyName>{cd}</root>"`,
   location `"http://h/"`: 64 × `a` → 64 × `a`; 70 × `a` → 64 × `a`; 63 × `a` + `é` → 63 × `a` (é is 2 bytes and would
   make 65); 62 × `a` + `é` → all of it; 300 × `&amp;` → 64 × `&`; `""` → `""`. And
   `"<root><friendlyName>First</friendlyName><friendlyName>Second</friendlyName>{cd}</root>"` → `"First"`.
7. `the_browse_request_is_exact`: `write_browse(&mut out /* 1024 */, &parse_url("http://192.168.1.10:8200/ctl/ContentDir").unwrap(), "0", 0, 50)`
   gives exactly `head` + `body`:

   ```rust
   let body = "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:Browse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><ObjectID>0</ObjectID><BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter><StartingIndex>0</StartingIndex><RequestedCount>50</RequestedCount><SortCriteria></SortCriteria></u:Browse></s:Body></s:Envelope>";
   let head = "POST /ctl/ContentDir HTTP/1.1\r\nHost: 192.168.1.10:8200\r\nUser-Agent: pico2plus-synth\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPACTION: \"urn:schemas-upnp-org:service:ContentDirectory:1#Browse\"\r\nContent-Length: 452\r\nConnection: close\r\n\r\n";
   ```
   (`body.len()` is 452: assert it.) With `"http://server/cd"` the request starts
   `"POST /cd HTTP/1.1\r\nHost: server\r\nUser-Agent"` (no `:80`).
8. `object_ids_are_escaped_and_the_length_counts_the_body`: control `"http://h:8200/c"`, object id `"64$1&<x>\"'"`,
   start `4_294_967_295`, count `7`: the text contains `<ObjectID>64$1&amp;&lt;x&gt;&quot;&apos;</ObjectID>` and
   `<StartingIndex>4294967295</StartingIndex><RequestedCount>7</RequestedCount>`; split at the first `"\r\n\r\n"`, the
   head ends with `"\r\nContent-Length: {body.len()}\r\nConnection: close"` and `body.len()` is 452 + 29 + 9 − 1. A
   buffer of exactly the request's length gives `Some(n)`; one byte shorter gives `None`.
9. `a_browse_response_gives_its_result_and_counts`: `browse(&response(ESCAPED, "2", "7"))` → text `DECODED`, counts
   (2, 7). `response("", " 0\r\n", "\t4294967295 ")` → empty text, counts (0, 4294967295). This body →  text `b"a>b"`,
   counts (1, 3):
   `b"<e:Envelope><e:Body><m:BrowseResponse><m:Result xmlns:dt=\"urn:x\" dt:dt=\"string\">a&gt;b</m:Result><m:TotalMatches>3</m:TotalMatches><m:NumberReturned>1</m:NumberReturned></m:BrowseResponse></e:Body></e:Envelope>"`.
   `b"<Envelope><Result/><NumberReturned>0</NumberReturned><TotalMatches>0</TotalMatches></Envelope>"` → empty text,
   counts (0, 0).
10. `every_split_gives_the_same_result`: `result` = `ESCAPED` +
    `&#x263A;&#128512;<![CDATA[<a x="]">]]b]</a>]]><![CDATA[c]]]]>`, `body = response(&result, "2", "7")`, `want` =
    `DECODED` + `☺😀<a x="]">]]b]</a>c]]`. For every split point `at` in `0..=body.len()` and out sizes `MIN_OUT` and
    1000: `run(&mut r, &[&body[..at], &body[at..]], out_len)` gives no error, text `want`, consumed `body.len() - 2`
    (the final `\r\n` is after `</s:Envelope>`), and `finish()` is `Ok` (2, 7). Also one-byte pieces
    (`body.chunks(1)`) with `MIN_OUT` → `want`, no error.
11. `entities_are_decoded_once`: Result
    `&amp;amp; &lt;x&gt; &quot;&apos; &#65;&#x42;&#X263a; &#128512;&#x10FFFF;` → `"&amp; <x> \"' AB☺ 😀\u{10FFFF}"`.
    `BadEntity` for each Result of `["&nbsp;", "&;", "&#;", "&#x;", "&#0;", "&#xD800;", "&#x110000;", "&#12a;",
    "&#1234567890;", "&abcdefghij;", "&abcdefghijk;", "&lt"]`. Result `&#0000065;&#x000041;&#X42;` → `b"AAB"`.
12. `cdata_is_copied_as_it_is`: Result `x&lt;<![CDATA[<a x="]">]]b]&amp;</a>]]>&gt;<![CDATA[c]]]]><![CDATA[]]>` →
    `x<<a x="]">]]b]&amp;</a>>c]]`.
13. `a_fault_gives_its_error_code`: this body, fed with `run` (out 1000) → error `Fault(701)`; then
    `feed(b"<x>", ..)` → `Err(Fault(701))` and `finish()` → `Err(Fault(701))`:

    ```rust
    let body = b"<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode> 701 </errorCode><errorDescription>No such object</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>\r\n";
    ```
    And `b"<s:Envelope><s:Body><s:Fault><faultstring>x</faultstring></s:Fault></s:Body></s:Envelope>"` → `Fault(0)`.
14. `bad_counts_and_raw_tags_in_result_are_errors`: each of `["x", "", "-1", "1 2", "4294967296", "99999999999",
    "       0000000001"]` (the last: 7 spaces + 10 digits = 17 bytes) as NumberReturned (TotalMatches `"1"`), and
    again as TotalMatches (NumberReturned `"1"`), with Result `""` → `BadNumber`. `"      0000000001"` (6 spaces, 16
    bytes) → number_returned 1. Each Result of `["<DIDL-Lite/>", "&lt;a&gt;<b>", "<!-- c -->", "<?pi?>", "</Other>"]`
    → `UnescapedResult`.
    `b"<Envelope><Result/><UpdateID>x</UpdateID><NumberReturned>1</NumberReturned><TotalMatches>2</TotalMatches></Envelope>"`
    → counts (1, 2).
15. `missing_parts_truncation_and_bytes_after_the_end`: `body = response(ESCAPED, "2", "7")`: all but its last 20
    bytes → no error, all consumed, `!is_done()`, `finish()` → `Truncated`; a new reader's `finish()` → `Truncated`.
    `MissingField` for `b"<Envelope><Result>a</Result><NumberReturned>1</NumberReturned></Envelope>"`,
    `b"<Envelope><Result>a</Result><TotalMatches>1</TotalMatches></Envelope>"` and
    `b"<Envelope><NumberReturned>1</NumberReturned><TotalMatches>1</TotalMatches></Envelope>"`. `body` + `b"NEXT"`
    fed once into a 4096-byte `out` → consumed `body.len() - 2`, written `DECODED.len()`, `is_done()`; then
    `feed(b"more", ..)` → `Ok(Progress { consumed: 0, written: 0 })` and `finish()` → `Ok` (2, 7). A new reader:
    `feed(&body, &mut out[..MIN_OUT - 1])` → `OutTooSmall`, and again with the full `out` → `OutTooSmall`.
16. `a_failing_feed_reports_no_progress`: `feed(b"<Envelope><Result>ab", out /* 64 */)` → consumed 20, written
    `b"ab"`; then `feed(b"cd&bad;ef", ..)` → `Err(BadEntity)`; `feed(b"gh", ..)` → `Err(BadEntity)`; `finish()` →
    `Err(BadEntity)`.

### How you are checked
`dev/mutations/024-upnp.tsv` lists 26 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`net::upnp` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it as
often as you like: `dev/mutate.sh dev/mutations/024-upnp.tsv 2>&1 | tail -30`. A line `SURVIVED` names a bug your
tests miss: read that line of the `.tsv` (the text before and after), find which numbered test above should notice
it, and compare your test with the list (a value or an input is probably missing). If a test fails on the given code,
your expected value or input differs from the list above: re-read the item. Three attempts, then stop and report
(AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
The DIDL-Lite reader (titles, containers, `res` URLs and protocolInfo: a separate task), sockets, the `Net` trait,
paging loops (the firmware asks again with `start` + `NumberReturned` until `TotalMatches`), the menu source
*Network*. Don't tick anything in PLAN.md: M8.23's UPnP bullet also wants DIDL-Lite and tests with real servers.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 024` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/net/mod.rs crates/synth-core/src/net/upnp.rs
new-tests: 16
tests: a_description_gives_name_and_control_url the_first_content_directory_in_any_device_wins control_urls_resolve_against_url_base_or_location namespaces_whitespace_comments_and_entities missing_services_and_bad_xml_are_errors long_names_are_cut_at_a_character the_browse_request_is_exact object_ids_are_escaped_and_the_length_counts_the_body a_browse_response_gives_its_result_and_counts every_split_gives_the_same_result entities_are_decoded_once cdata_is_copied_as_it_is a_fault_gives_its_error_code bad_counts_and_raw_tags_in_result_are_errors missing_parts_truncation_and_bytes_after_the_end a_failing_feed_reports_no_progress
expect: cargo test -q -p synth-core --lib net::upnp 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 16 passed; 0 failed
expect: dev/mutate.sh dev/mutations/024-upnp.tsv 2>&1 | tail -1 => == mutations: 26 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

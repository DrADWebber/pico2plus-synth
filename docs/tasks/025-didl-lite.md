## Task 025: DIDL-Lite reader for browsing UPnP media servers  (PLAN M8.23, REQ NET-1)

### Goal
The next piece of network audio that can be tested on the PC: in `synth-core` (no_std, no heap), a **streaming**
reader for DIDL-Lite, the XML a UPnP/DLNA media server (minidlna, Jellyfin, Plex …) sends back when the board asks
what is in a folder (the ContentDirectory `Browse` action). It turns the XML, arriving in pieces of any size, into one
`Entry` per folder (`<container>`) or track (`<item>`): id, parent, title, class, a folder's child count, and for a
track the URL to stream, its MIME type, its duration, and whether we can play it (MP3 over HTTP). **All the code is
given below; your work is the tests**, and a script plants 28 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 025` in your copy of the tree.

### Read first
- PLAN.md M8.23, the bullet "UPnP/DLNA", and REQUIREMENTS.md NET-1.
- `crates/synth-core/src/net/mod.rs` (`parse_u32`, which the code below uses) and the first 120 lines of
  `crates/synth-core/src/net/http.rs` (the style of a parser here).
- Nothing else.

### Files
- Create: `crates/synth-core/src/net/didl.rs` (the code below, then your tests at the end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/net/mod.rs`: add the line `pub mod didl;` directly **before** the line
  `pub mod http;` (change nothing else in that file).
- Your report: `docs/tasks/025-didl-lite-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/025-didl.tsv`.

### What DIDL-Lite looks like
This is what minidlna sends for a folder with one sub-folder and two tracks (here one entry per line; minidlna sends
no line breaks). The SOAP layer around it (a later task) has already been removed, so the reader sees exactly this:

```xml
<DIDL-Lite xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/" xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dlna="urn:schemas-dlna-org:metadata-1-0/">
<container id="1$4" parentID="1" restricted="1" searchable="1" childCount="12"><dc:title>All Music</dc:title><upnp:class>object.container.storageFolder</upnp:class><upnp:storageUsed>-1</upnp:storageUsed></container>
<item id="1$4$0" parentID="1$4" restricted="1"><dc:title>Ain&apos;t No Sunshine</dc:title><upnp:artist>Bill Withers</upnp:artist>…<upnp:class>object.item.audioItem.musicTrack</upnp:class><res size="4210745" duration="0:03:25.000" protocolInfo="http-get:*:audio/mpeg:DLNA.ORG_PN=MP3;…">http://192.168.1.10:8200/MediaItems/22.mp3</res></item>
…
</DIDL-Lite>
```

`protocolInfo` has four `:`-separated fields: protocol (`http-get`), network (`*`), MIME type, extra info.

### Behaviour (what the given code does; your tests check it)
1. **Streaming.** `Reader::feed(input)` reads `input` up to the end of the next entry and returns
   `Ok((consumed, Some(entry)))`, where `consumed` counts the bytes up to and including the `>` that closed the entry;
   the caller passes the rest again. If no entry ends in `input`, it returns `Ok((input.len(), None))`. Splitting the
   input anywhere (even one byte at a time) gives the same entries.
2. **Entries.** An entry starts with a tag named exactly `item` or `container` while not inside another entry, and
   ends with the end tag that closes it (end-tag names are not checked: the reader counts depth). A self-closing
   `<item …/>` or `<container …/>` is a whole entry. Tags with another name outside an entry (`DIDL-Lite`, `desc`)
   are ignored. Inside an entry, `item`/`container` is just an unknown element.
3. **Attributes** of the entry's tag: `id`, `parentID`, `childCount` (exact, case-sensitive names; `xid` or `ID` are
   other attributes). Values in `"` or `'`, spaces (also newlines) allowed around `=`, any order. `childCount` is read
   for containers only: a decimal `u32` after trimming white space, otherwise `None`. A missing `id` or `parentID` is
   empty. An `id` or `parentID` longer than `ID_MAX` (128) bytes after decoding: the whole entry is **skipped** (no
   `Entry` comes out) and the next one is read normally.
4. **Fields** are the entry's *direct* children, matched by their exact qualified name: `dc:title` → `title`,
   `upnp:class` → `class`, `res` → see 6. (`<title>` without `dc:` is not the title.) Their text is trimmed of XML
   white space (space, tab, CR, LF) at both ends and decoded (5). Only text directly inside the field counts: in
   `<dc:title>A<b>B</b>C</dc:title>` the title is `AC`. Elements nested deeper (a `dc:title` inside `upnp:extra`) are
   not fields. Unknown elements are skipped at any depth. Self-closing `<dc:title/>` changes nothing. If a field comes
   twice, the last one counts.
5. **Entities** in attribute values and field text: `&amp; &lt; &gt; &quot; &apos;`, decimal `&#NN;` and hex
   `&#xHH;`/`&#XHH;` with 1–7 digits naming a character other than U+0000 (up to U+10FFFF). Anything else that starts
   with `&` (unknown names, `&#0;`, `&#x110000;`, `&#;`, 8 digits, a `&` without `;` in the next 11 bytes) is kept
   as it is.
6. **`res`** (a track's media): `protocolInfo` gives the protocol (field 1) and the MIME type (field 3; empty if there
   are fewer than 3 fields or it is longer than `MIME_MAX` = 32 bytes), `duration` gives `duration_ms` (7), the text
   is the URL. A res is **playable** if the protocol is exactly `http-get`, the MIME type is `audio/mpeg` or
   `audio/mp3` (any case), and the URL starts with `http://` (exactly, lower case). A URL longer than `URL_MAX` (256)
   bytes after decoding, or whose text was longer than `TEXT_MAX` (512) bytes before decoding, becomes empty (and so
   not playable). **Which res the entry shows:** the first one, unless a later one is playable and the shown one is
   not (then the first playable one). A self-closing `<res …/>` is a res with an empty URL. An item without `res`
   has an empty URL and MIME type, no duration, and is not playable. A `res` nested deeper than a direct child is
   ignored.
7. **Durations** (`parse_duration`): `H:MM:SS` or `H:MM:SS.F…`: 1–3 hour digits, exactly 2 minute digits (≤ 59),
   exactly 2 second digits (≤ 59), and after a `.` one or more digits of which the first three count as milliseconds
   (`.5` = 500 ms, `.1234` = 123 ms). Anything else is `None`.
8. **Sizes.** `title` is cut to `TITLE_MAX` (96) bytes and `class` to `CLASS_MAX` (64), at a character boundary (a
   two-byte `é` that would end at byte 97 is left out). Field text over `TEXT_MAX` bytes is cut there before decoding.
   A tag longer than `TAG_MAX` (768) bytes between `<` and `>` is `Err(TagTooLong)`.
9. **Skipped markup.** `<?xml …?>` and other `<?…>`/`<!…>` tags are ignored. Comments `<!-- … -->` end only at `-->`
   (`--` followed by `>`; `->` or `-- >` don't end them) and may be any length. Inside quotes in a tag, `>` doesn't
   end the tag (`id="a>b"`). CDATA sections are not supported (none of the servers uses them).
10. **Errors and the end.** After an error, every `feed` returns that error, and so does `finish()`. `finish()` (the
    input has ended) is `Ok` between entries (also after text or tags outside entries), otherwise `Err(Truncated)`:
    inside an entry, inside a tag, or inside a comment.

### The code (use it as given: `dev/mutations/025-didl.tsv` finds its lines by their exact text)

#### `crates/synth-core/src/net/didl.rs` (then your `mod tests` after it)

```rust
//! A streaming reader for DIDL-Lite, the XML a UPnP media server's ContentDirectory `Browse` returns (PLAN M8.23,
//! REQ NET-1): one `Entry` per `<container>` or `<item>`, with its id, parent, title and class, a container's child
//! count, and an item's chosen `<res>`: its URL, MIME type and duration, and whether we can play it (MP3 over HTTP).
//!
//! The input is the DIDL-Lite document itself (the SOAP layer has already undone its own escaping once), fed in
//! pieces of any size. Entities in attribute values and text (`&amp; &lt; &gt; &quot; &apos; &#NN; &#xHH;`) are
//! decoded here. No heap: every field has a fixed size (`ID_MAX` …), and a tag longer than `TAG_MAX` is an error.

use heapless::{String, Vec};

use super::parse_u32;

/// The longest tag, from `<` to `>` (not counting them), the reader accepts.
pub const TAG_MAX: usize = 768;
/// The most bytes of text kept from one field's element (a title, a class or a URL), before decoding.
pub const TEXT_MAX: usize = 512;
/// Sizes of the fields of an `Entry`, in bytes of UTF-8.
pub const ID_MAX: usize = 128;
pub const TITLE_MAX: usize = 96;
pub const CLASS_MAX: usize = 64;
pub const URL_MAX: usize = 256;
pub const MIME_MAX: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DidlError {
    /// A tag longer than `TAG_MAX` bytes.
    TagTooLong,
    /// The input ended inside a tag, a comment or an entry (from `finish`).
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Container,
    Item,
}

/// One `<container>` or `<item>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub id: String<ID_MAX>,
    pub parent_id: String<ID_MAX>,
    /// `dc:title`, cut at a character boundary to `TITLE_MAX` bytes.
    pub title: String<TITLE_MAX>,
    /// `upnp:class`, cut like the title.
    pub class: String<CLASS_MAX>,
    /// A container's `childCount`; `None` for items, when missing or not a number.
    pub child_count: Option<u32>,
    /// The chosen `res`: its URL (empty when it had none or it was longer than `URL_MAX`), …
    pub url: String<URL_MAX>,
    /// … the MIME type from its `protocolInfo` (empty when missing or longer than `MIME_MAX`), …
    pub mime: String<MIME_MAX>,
    /// … and its `duration` in milliseconds.
    pub duration_ms: Option<u32>,
    /// The chosen `res` is MP3 over HTTP with a usable URL.
    pub playable: bool,
}

impl Entry {
    pub fn new(kind: Kind) -> Self {
        Entry {
            kind,
            id: String::new(),
            parent_id: String::new(),
            title: String::new(),
            class: String::new(),
            child_count: None,
            url: String::new(),
            mime: String::new(),
            duration_ms: None,
            playable: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Between tags.
    Text,
    /// Inside `<…>`; the quote character of an attribute value we are in, or 0.
    Tag(u8),
    /// Inside `<!-- … -->`; how many `-` in a row were just seen.
    Comment(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    None,
    Title,
    Class,
    Res,
}

pub struct Reader {
    state: State,
    tag: Vec<u8, TAG_MAX>,
    text: Vec<u8, TEXT_MAX>,
    /// More text came than `TEXT_MAX`.
    text_full: bool,
    /// 0 outside an entry; 1 directly inside `<item>`/`<container>`; one more for each open element below it.
    depth: u32,
    field: Field,
    entry: Entry,
    /// The entry has had a `res` (the chosen one is in `entry`).
    has_res: bool,
    /// The entry's id or parent id is too long: it is skipped.
    bad: bool,
    /// The `res` being read: `protocolInfo` says `http-get`, its MIME type, its duration.
    res_http_get: bool,
    res_mime: String<MIME_MAX>,
    res_duration: Option<u32>,
    error: Option<DidlError>,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub fn new() -> Self {
        Reader {
            state: State::Text,
            tag: Vec::new(),
            text: Vec::new(),
            text_full: false,
            depth: 0,
            field: Field::None,
            entry: Entry::new(Kind::Item),
            has_res: false,
            bad: false,
            res_http_get: false,
            res_mime: String::new(),
            res_duration: None,
            error: None,
        }
    }

    /// Reads `input` up to the end of the next entry. Returns how many bytes were consumed (the caller passes the
    /// rest again) and the entry, if one ended; `(input.len(), None)` if none did. After an error, every call returns
    /// that error.
    pub fn feed(&mut self, input: &[u8]) -> Result<(usize, Option<Entry>), DidlError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        for (i, &b) in input.iter().enumerate() {
            match self.byte(b) {
                Ok(Some(entry)) => return Ok((i + 1, Some(entry))),
                Ok(None) => {}
                Err(e) => {
                    self.error = Some(e);
                    return Err(e);
                }
            }
        }
        Ok((input.len(), None))
    }

    /// The input has ended: `Ok` between entries, the stored error, or `Truncated` inside a tag, comment or entry.
    pub fn finish(&self) -> Result<(), DidlError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if self.state != State::Text || self.depth != 0 {
            return Err(DidlError::Truncated);
        }
        Ok(())
    }

    fn byte(&mut self, b: u8) -> Result<Option<Entry>, DidlError> {
        match self.state {
            State::Text => {
                if b == b'<' {
                    self.tag.clear();
                    self.state = State::Tag(0);
                } else if self.field != Field::None && self.depth == 2 && self.text.push(b).is_err() {
                    self.text_full = true;
                }
            }
            State::Tag(q) => {
                if q == 0 && b == b'>' {
                    self.state = State::Text;
                    return Ok(self.end_of_tag());
                }
                let q = if q == 0 && (b == b'"' || b == b'\'') {
                    b
                } else if q == b {
                    0
                } else {
                    q
                };
                self.tag.push(b).map_err(|_| DidlError::TagTooLong)?;
                self.state = if self.tag.as_slice() == b"!--" {
                    State::Comment(0)
                } else {
                    State::Tag(q)
                };
            }
            State::Comment(dashes) => {
                self.state = if b == b'>' && dashes >= 2 {
                    State::Text
                } else if b == b'-' {
                    State::Comment(dashes.saturating_add(1))
                } else {
                    State::Comment(0)
                };
            }
        }
        Ok(None)
    }

    fn end_of_tag(&mut self) -> Option<Entry> {
        let tag = core::mem::take(&mut self.tag);
        match tag.first() {
            None | Some(b'?') | Some(b'!') => return None,
            Some(b'/') => return self.end_tag(),
            _ => {}
        }
        let self_closing = tag.last() == Some(&b'/');
        let name_end = tag.iter().position(|&b| is_space(b) || b == b'/').unwrap_or(tag.len());
        let name = &tag[..name_end];
        if self.depth == 0 {
            let kind = match name {
                b"item" => Kind::Item,
                b"container" => Kind::Container,
                _ => return None,
            };
            self.start_entry(kind, &tag);
            if self_closing {
                return self.end_entry();
            }
            self.depth = 1;
            return None;
        }
        if self_closing {
            if self.depth == 1 && name == b"res" {
                self.start_res(&tag);
                self.end_res();
            }
            return None;
        }
        if self.depth == 1 {
            self.text.clear();
            self.text_full = false;
            self.field = match name {
                b"dc:title" => Field::Title,
                b"upnp:class" => Field::Class,
                b"res" => {
                    self.start_res(&tag);
                    Field::Res
                }
                _ => Field::None,
            };
        }
        self.depth += 1;
        None
    }

    fn end_tag(&mut self) -> Option<Entry> {
        match self.depth {
            0 => None,
            1 => self.end_entry(),
            d => {
                if d == 2 {
                    self.end_field();
                }
                self.depth = d - 1;
                None
            }
        }
    }

    fn start_entry(&mut self, kind: Kind, tag: &[u8]) {
        self.entry = Entry::new(kind);
        self.has_res = false;
        self.field = Field::None;
        let mut scratch: Vec<u8, TEXT_MAX> = Vec::new();
        let id_fits = decode(attr(tag, b"id").unwrap_or(b""), &mut scratch) && scratch.len() <= ID_MAX;
        self.entry.id = to_str(&scratch);
        let parent_fits = decode(attr(tag, b"parentID").unwrap_or(b""), &mut scratch) && scratch.len() <= ID_MAX;
        self.entry.parent_id = to_str(&scratch);
        self.bad = !id_fits || !parent_fits;
        if kind == Kind::Container {
            self.entry.child_count = attr(tag, b"childCount").and_then(|v| parse_u32(xml_trim(v)));
        }
    }

    fn end_entry(&mut self) -> Option<Entry> {
        self.depth = 0;
        self.field = Field::None;
        let entry = core::mem::replace(&mut self.entry, Entry::new(Kind::Item));
        if self.bad { None } else { Some(entry) }
    }

    fn end_field(&mut self) {
        let mut scratch: Vec<u8, TEXT_MAX> = Vec::new();
        match self.field {
            Field::Title => {
                decode(xml_trim(&self.text), &mut scratch);
                self.entry.title = to_str(&scratch);
            }
            Field::Class => {
                decode(xml_trim(&self.text), &mut scratch);
                self.entry.class = to_str(&scratch);
            }
            Field::Res => self.end_res(),
            Field::None => {}
        }
        self.field = Field::None;
    }

    /// A `res` starts: read its attributes.
    fn start_res(&mut self, tag: &[u8]) {
        self.text.clear();
        self.text_full = false;
        let mut info: Vec<u8, TEXT_MAX> = Vec::new();
        decode(attr(tag, b"protocolInfo").unwrap_or(b""), &mut info);
        let mut parts = info.split(|&b| b == b':');
        self.res_http_get = parts.next() == Some(b"http-get");
        let mime = parts.nth(1).unwrap_or(b"");
        self.res_mime = if mime.len() <= MIME_MAX {
            to_str(mime)
        } else {
            String::new()
        };
        self.res_duration = attr(tag, b"duration").and_then(parse_duration);
    }

    /// A `res` ends: its text is the URL. The first `res` is kept, unless a later one is playable and it isn't.
    fn end_res(&mut self) {
        let mut url: Vec<u8, TEXT_MAX> = Vec::new();
        let fits = !self.text_full && decode(xml_trim(&self.text), &mut url) && url.len() <= URL_MAX;
        if !fits {
            url.clear();
        }
        let mp3 = self.res_mime.eq_ignore_ascii_case("audio/mpeg") || self.res_mime.eq_ignore_ascii_case("audio/mp3");
        let playable = self.res_http_get && mp3 && url.starts_with(b"http://");
        if !self.has_res || (playable && !self.entry.playable) {
            self.entry.url = to_str(&url);
            self.entry.mime = self.res_mime.clone();
            self.entry.duration_ms = self.res_duration;
            self.entry.playable = playable;
            self.has_res = true;
        }
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// `bytes` without XML white space (space, tab, CR, LF) at either end.
fn xml_trim(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&b| !is_space(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|&b| !is_space(b)).map_or(start, |e| e + 1);
    &bytes[start..end]
}

/// The raw value of attribute `name` (exact, case-sensitive) in a start tag's text (`name a="1" b='2'`), without its
/// quotes and not yet decoded. `None` if it is missing or the tag is malformed before it.
fn attr<'a>(tag: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut i = tag.iter().position(|&b| is_space(b))?;
    loop {
        while tag.get(i).is_some_and(|&b| is_space(b)) {
            i += 1;
        }
        let start = i;
        while tag.get(i).is_some_and(|&b| !is_space(b) && b != b'=' && b != b'/') {
            i += 1;
        }
        let key = &tag[start..i];
        if key.is_empty() {
            return None;
        }
        while tag.get(i).is_some_and(|&b| is_space(b)) {
            i += 1;
        }
        if tag.get(i) != Some(&b'=') {
            return None;
        }
        i += 1;
        while tag.get(i).is_some_and(|&b| is_space(b)) {
            i += 1;
        }
        let quote = *tag.get(i).filter(|&&q| q == b'"' || q == b'\'')?;
        let value_start = i + 1;
        let len = tag[value_start..].iter().position(|&b| b == quote)?;
        if key == name {
            return Some(&tag[value_start..value_start + len]);
        }
        i = value_start + len + 1;
    }
}

/// Decodes XML entities from `raw` into `out` (cleared first). An unknown or malformed entity is copied as it is.
/// Returns false if `out` filled up (it then holds what fitted).
fn decode(raw: &[u8], out: &mut Vec<u8, TEXT_MAX>) -> bool {
    out.clear();
    let mut i = 0;
    while i < raw.len() {
        let mut utf8 = [0u8; 4];
        let (piece, used): (&[u8], usize) = match entity(&raw[i..]) {
            Some((c, n)) => (c.encode_utf8(&mut utf8).as_bytes(), n),
            None => (&raw[i..i + 1], 1),
        };
        if out.extend_from_slice(piece).is_err() {
            return false;
        }
        i += used;
    }
    true
}

/// The entity at the start of `s` (which starts with `&`): its character and its length including `&` and `;`.
fn entity(s: &[u8]) -> Option<(char, usize)> {
    if s.first() != Some(&b'&') {
        return None;
    }
    let semi = s.iter().take(12).position(|&b| b == b';')?;
    let c = match &s[1..semi] {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        [b'#', b'x' | b'X', hex @ ..] => code_point(hex, 16)?,
        [b'#', dec @ ..] => code_point(dec, 10)?,
        _ => return None,
    };
    Some((c, semi + 1))
}

/// 1–7 digits in `radix` (10 or 16) naming a character other than U+0000.
fn code_point(digits: &[u8], radix: u32) -> Option<char> {
    if digits.is_empty() || digits.len() > 7 {
        return None;
    }
    let mut n: u32 = 0;
    for &d in digits {
        n = n * radix + char::from(d).to_digit(radix)?;
    }
    if n == 0 { None } else { char::from_u32(n) }
}

/// `bytes` as a string of at most `N` bytes: up to the first invalid UTF-8, then cut at a character boundary.
fn to_str<const N: usize>(bytes: &[u8]) -> String<N> {
    let valid = match core::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => core::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or(""),
    };
    let mut end = valid.len().min(N);
    while !valid.is_char_boundary(end) {
        end -= 1;
    }
    let mut s = String::new();
    let _ = s.push_str(&valid[..end]);
    s
}

/// A UPnP `duration`, `H:MM:SS` or `H:MM:SS.F` (1–3 hour digits, hours up to 999; any number of fraction digits, the
/// first three counted), in milliseconds. Anything else is `None`.
pub fn parse_duration(s: &[u8]) -> Option<u32> {
    let mut parts = s.splitn(3, |&b| b == b':');
    let (h, m, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let (sec, frac) = match rest.iter().position(|&b| b == b'.') {
        Some(dot) => (&rest[..dot], Some(&rest[dot + 1..])),
        None => (rest, None),
    };
    if h.len() > 3 || m.len() != 2 || sec.len() != 2 {
        return None;
    }
    let (h, m, sec) = (parse_u32(h)?, parse_u32(m)?, parse_u32(sec)?);
    if m > 59 || sec > 59 {
        return None;
    }
    let mut ms = 0;
    if let Some(frac) = frac {
        if frac.is_empty() || !frac.iter().all(u8::is_ascii_digit) {
            return None;
        }
        for i in 0..3 {
            ms = ms * 10 + frac.get(i).map_or(0, |&d| u32::from(d - b'0'));
        }
    }
    Some(h * 3_600_000 + m * 60_000 + sec * 1000 + ms)
}
```

#### `crates/synth-core/src/net/mod.rs`
Add `pub mod didl;` on its own line directly before `pub mod http;`.

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test as a string or byte string (with `format!` and `.repeat(n)` for long ones); no
files. Exact values everywhere: these are bytes and counts.

Start `mod tests` with these constants and helpers, **exactly as given** (`PAGE` is the minidlna page above, 1342
bytes; the `\` at the end of a line continues the string without the line break):

```rust
    use super::*;

    /// A page as minidlna sends it (one line per entry here for reading; minidlna sends none): a folder, an MP3
    /// track and a FLAC track.
    const PAGE: &[u8] = b"<DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
xmlns:dlna=\"urn:schemas-dlna-org:metadata-1-0/\">\n\
<container id=\"1$4\" parentID=\"1\" restricted=\"1\" searchable=\"1\" childCount=\"12\"><dc:title>All Music</dc:title>\
<upnp:class>object.container.storageFolder</upnp:class><upnp:storageUsed>-1</upnp:storageUsed></container>\n\
<item id=\"1$4$0\" parentID=\"1$4\" restricted=\"1\"><dc:title>Ain&apos;t No Sunshine</dc:title>\
<upnp:artist>Bill Withers</upnp:artist><upnp:album>Just As I Am</upnp:album>\
<upnp:albumArtURI dlna:profileID=\"JPEG_TN\">http://192.168.1.10:8200/AlbumArt/7-22.jpg</upnp:albumArtURI>\
<upnp:class>object.item.audioItem.musicTrack</upnp:class><res size=\"4210745\" duration=\"0:03:25.000\" \
bitrate=\"20000\" sampleFrequency=\"44100\" nrAudioChannels=\"2\" protocolInfo=\"http-get:*:audio/mpeg:\
DLNA.ORG_PN=MP3;DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000\">\
http://192.168.1.10:8200/MediaItems/22.mp3</res></item>\n\
<item id=\"1$4$1\" parentID=\"1$4\" restricted=\"1\"><dc:title>Grandma&apos;s Hands</dc:title>\
<upnp:class>object.item.audioItem.musicTrack</upnp:class><res size=\"21053224\" duration=\"0:02:01.640\" \
protocolInfo=\"http-get:*:audio/x-flac:*\">http://192.168.1.10:8200/MediaItems/23.flac</res></item>\n\
</DIDL-Lite>\n";

    /// Reads `parts` in order, taking every entry. Returns the entries and the first error.
    fn read(r: &mut Reader, parts: &[&[u8]]) -> (std::vec::Vec<Entry>, Option<DidlError>) {
        let mut entries = std::vec::Vec::new();
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..10_000 {
                if rest.is_empty() {
                    break;
                }
                match r.feed(rest) {
                    Ok((used, entry)) => {
                        entries.extend(entry);
                        rest = &rest[used..];
                    }
                    Err(e) => return (entries, Some(e)),
                }
            }
        }
        (entries, None)
    }

    /// The whole input in one piece: the entries, the first error, and `finish()`.
    fn read_all(bytes: &[u8]) -> (std::vec::Vec<Entry>, Option<DidlError>, Result<(), DidlError>) {
        let mut r = Reader::new();
        let (entries, err) = read(&mut r, &[bytes]);
        (entries, err, r.finish())
    }

    /// The one entry of `text`; fails unless there is exactly one, no error, and `finish()` is `Ok`.
    fn one(text: &str) -> Entry {
        let (entries, err, fin) = read_all(text.as_bytes());
        assert_eq!((entries.len(), err, fin), (1, None, Ok(())), "{text}");
        entries[0].clone()
    }

    /// An item with id 9 and parent 7 around `inner`.
    fn item(inner: &str) -> std::string::String {
        format!("<item id=\"9\" parentID=\"7\">{inner}</item>")
    }

    /// A `res` with this `protocolInfo` and URL.
    fn res(info: &str, url: &str) -> std::string::String {
        format!("<res protocolInfo=\"{info}\">{url}</res>")
    }

    fn s<const N: usize>(text: &str) -> String<N> {
        String::try_from(text).unwrap()
    }

    const MP3: &str = "http-get:*:audio/mpeg:*";
    const FLAC: &str = "http-get:*:audio/x-flac:*";
```

1. `a_minidlna_page_gives_its_entries`: `read_all(PAGE)` → error `None`, finish `Ok(())`, and the entries equal this
   array of three `Entry` struct literals (use `s("…")` for the strings):
   - `Container`, id `"1$4"`, parent_id `"1"`, title `"All Music"`, class `"object.container.storageFolder"`,
     child_count `Some(12)`, url `""`, mime `""`, duration_ms `None`, playable `false`;
   - `Item`, id `"1$4$0"`, parent_id `"1$4"`, title `"Ain't No Sunshine"`, class `"object.item.audioItem.musicTrack"`,
     child_count `None`, url `"http://192.168.1.10:8200/MediaItems/22.mp3"`, mime `"audio/mpeg"`, duration_ms
     `Some(205_000)`, playable `true`;
   - `Item`, id `"1$4$1"`, parent_id `"1$4"`, title `"Grandma's Hands"`, class `"object.item.audioItem.musicTrack"`,
     child_count `None`, url `"http://192.168.1.10:8200/MediaItems/23.flac"`, mime `"audio/x-flac"`, duration_ms
     `Some(121_640)`, playable `false`.
2. `one_entry_per_feed`: `PAGE.len() == 1342`. One `Reader`: `r.feed(PAGE)` → consumed 425 and the entry with id
   `"1$4"`; `r.feed(&PAGE[425..])` → 616 and id `"1$4$0"`; `r.feed(&PAGE[425 + 616..])` → 287 and id `"1$4$1"`; the
   rest → `Ok((14, None))`; `r.feed(b"")` → `Ok((0, None))`; `r.finish()` → `Ok(())`. (Compare `(consumed,
   entry.map(|e| e.id))` with `(425, Some(s("1$4")))` and so on.)
3. `every_split_gives_the_same_entries`: `want = read_all(PAGE).0` (3 entries). For **every** `k` in
   `0..=PAGE.len()`: a new `Reader`, `read(&mut r, &[&PAGE[..k], &PAGE[k..]])` equals `(want.clone(), None)` and
   `r.finish() == Ok(())` (put `k` in the assert messages). Then once more with `PAGE.chunks(1)` as the parts: same.
4. `entities_are_decoded` (each `one(…)` with `item(…)` unless said otherwise):
   - title `Rock &amp; Roll &lt;Live&gt; &quot;1&quot; &apos;2&apos; &#233;&#xE9;&#XE9;&#x1F3B5;&#0000066;` →
     `Rock & Roll <Live> "1" '2' ééé🎵B`;
   - title `a&nbsp;b &#0; &#x110000; &#; &#x; &#00000065; & c &amp` → exactly the same text (nothing decoded);
   - `one("<container id=\"64$1&amp;2\" parentID='&#48;'></container>")` → id `"64$1&2"`, parent_id `"0"`;
   - `res(MP3, "http://a/x.mp3?b=1&amp;c=2")` → url `"http://a/x.mp3?b=1&c=2"`, playable;
   - `res("http-get:*:audio&#47;mpeg:*", "http://a/y.mp3")` → mime `"audio/mpeg"`, playable.
5. `the_mp3_res_is_chosen`: with
   `flac = "<res protocolInfo=\"http-get:*:audio/x-flac:*\" duration=\"0:01:00\">http://a/1.flac</res>"` and
   `mp3 = "<res protocolInfo=\"http-get:*:audio/mpeg:*\" duration=\"0:02:00\">http://a/1.mp3</res>"`:
   - flac then mp3 → url `http://a/1.mp3`, mime `audio/mpeg`, duration `Some(120_000)`, playable;
   - mp3 then flac → url `http://a/1.mp3`, duration `Some(120_000)`, playable;
   - `res(MP3, "http://a/first.mp3")` then `res(MP3, "http://a/second.mp3")` → url `http://a/first.mp3`, playable;
   - flac alone → url `http://a/1.flac`, mime `audio/x-flac`, duration `Some(60_000)`, not playable;
   - `res(FLAC, "http://a/2.flac")` then `res(FLAC, "http://a/3.flac")` → url `http://a/2.flac`, not playable;
   - `playable` for `res(info, url)` with these `(info, url, playable)` (loop; put both in the message):
     `("http-get:*:audio/MP3:*", "http://a/1.mp3", true)`, `("http-get:*:Audio/Mpeg:DLNA.ORG_PN=MP3", "http://a/1.mp3", true)`,
     `("http-get:*:audio/mpeg", "http://a/1.mp3", true)`, `("http-get:*:audio/mpeg:*", "\n  http://a/1.mp3\n", true)`,
     `("rtsp-rtp-udp:*:audio/mpeg:*", "http://a/1.mp3", false)`, `("HTTP-GET:*:audio/mpeg:*", "http://a/1.mp3", false)`,
     `("http-get:*:audio/mpeg:*", "https://a/1.mp3", false)`, `("http-get:*:audio/mpeg:*", "HTTP://a/1.mp3", false)`,
     `("http-get:*:audio/mpeg:*", "", false)`, `("http-get:*:audio/mpeg3:*", "http://a/1.mp3", false)`,
     `("http-get:*", "http://a/1.mp3", false)`, `("audio/mpeg", "http://a/1.mp3", false)`;
   - `res("http-get:*:audio/MP3:*", " http://a/1.mp3 ")` → url `http://a/1.mp3`, mime `audio/MP3` (as written);
   - `res("http-get:*", "http://a/1.mp3")` → mime `""`;
   - `<res>http://a/1.mp3</res>` → url `http://a/1.mp3`, mime `""`, not playable;
   - `<dc:title>Silence</dc:title>` (no res) → url `""`, mime `""`, duration `None`, not playable.
6. `durations_in_milliseconds`: `parse_duration` gives `Some(ms)` for `"0:03:25.000"` 205_000, `"1:02:03"` 3_723_000,
   `"0:00:01.5"` 1_500, `"0:00:01.25"` 1_250, `"0:00:00.1234"` 123, `"00:59:00"` 3_540_000, `"999:59:59.999"`
   3_599_999_999; and `None` for `""`, `"1:2:03"`, `"0:60:00"`, `"0:00:60"`, `"0:00:01."`, `"a:00:00"`,
   `"1000:00:00"`, `"0:00:01.x"`, `"-1:00:00"`, `"0:00"`, `"0:00:00:00"`, `":00:00"`, `"0:000:00"`, `"0:00:1.5"`,
   `"0:00:01.2.3"`.
7. `prefixes_quotes_order_and_self_closing`:
   - `one("<container childCount = \"3\" parentID='0' id=\"7\"\n restricted=\"1\"><dc:title>Jazz</dc:title></container>")`
     → `Container`, id `7`, parent_id `0`, child_count `Some(3)`, title `Jazz`;
   - `one("<container id='8' parentID='0'/>")` → `Container`, id `8`, title `""`, child_count `None`;
   - `one("<item id=\"a>b\" parentID=\"0\"/>")` → `Item`, id `a>b`;
   - `one("<item xid=\"1\" ID=\"2\" id=\"3\" parentid=\"4\" parentID=\"5\" childCount=\"4\"></item>")` → id `3`,
     parent_id `5`, child_count `None` (an item);
   - `one("<container parentID=\"0\"></container>")` → id `""`, parent_id `0`;
   - for `childCount` values `"12"` → `Some(12)`, `" 12 "` → `Some(12)`, `"x"`, `"-1"`, `""` → `None`, each in
     `format!("<container id=\"1\" parentID=\"0\" childCount=\"{count}\"></container>")`;
   - `item("<res protocolInfo=\"http-get:*:audio/mpeg:*\" duration=\"0:00:05\"/><dc:title >Five</dc:title >")` → url
     `""`, mime `audio/mpeg`, duration `Some(5_000)`, not playable, title `Five`;
   - `item("<title>No prefix</title><dc:title/><upnp:class>object.item</upnp:class>")` → title `""`, class
     `object.item`;
   - `item("<dc:title>\n  Spaced\tout \r\n</dc:title>")` → title `"Spaced\tout"`.
8. `unknown_elements_comments_and_declarations_are_skipped`: this page (a Rust string with `\` line continuations,
   as `PAGE`; the indentation of the `<dc:title>Outer…` lines is part of the text and doesn't matter):
   ```text
   <?xml version="1.0" encoding="UTF-8"?>
   <!-- <item id="x" parentID="y"> -- not this --><DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/">
   <desc id="d"><dc:title>Desc</dc:title></desc>
   <item id="1" parentID="0">
     <dc:title>Outer</dc:title>
     <upnp:extra a="1>2" b='/'><dc:title>Inner</dc:title><res protocolInfo="http-get:*:audio/mpeg:*">http://a/inner.mp3</res></upnp:extra>
     <!-- <dc:title>Comment</dc:title> -->
     <res protocolInfo="http-get:*:audio/mpeg:*">http://a/outer.mp3</res>
   </item>
   <item id="2" parentID="0"><dc:title>A<b>B</b>C<i/>D</dc:title><x><item id="3"/><res protocolInfo="http-get:*:audio/mpeg:*"/></x></item>
   </DIDL-Lite>
   ```
   → error `None`, finish `Ok(())`, and the entries as `(id, title, url, mime, playable)`:
   `[("1", "Outer", "http://a/outer.mp3", "audio/mpeg", true), ("2", "ACD", "", "", false)]`.
9. `long_fields_are_cut_or_refused` (with `title(t)` = the title of `one(&item(&format!("<dc:title>{t}</dc:title>")))`
   and `url(n) = format!("http://a/{}.mp3", "u".repeat(n - 13))`, a URL of `n` bytes):
   - titles: 96 × `a` → the same; 100 × `a` → 96 × `a`; 95 × `a` + `é` → 95 × `a`; 94 × `a` + `é` → the same;
     600 × `b` → 96 × `b`;
   - `<upnp:class>` of 70 × `c` → 64 × `c`;
   - `res(MP3, &url(256))` → url length 256, playable; `res(MP3, &url(257))` → url `""`, mime `audio/mpeg`, not
     playable; `res(MP3, &format!("http://a/{}&amp;vv.mp3", "u".repeat(240)))` → url length 256, playable;
     `res(MP3, &url(600))` → url `""`, not playable; `res(MP3, &format!("http://a/{}", "&amp;".repeat(110)))` (559
     bytes of text, cut at 512) → url `""`, not playable;
   - `res(MP3, &url(257))` then `res(MP3, "http://a/short.mp3")` → url `http://a/short.mp3`, playable;
   - `res(&format!("http-get:*:audio/{}:*", "x".repeat(26)), "http://a/1.mp3")` → mime length 32; with 27 × `x` →
     mime `""`;
   - `one(&format!("<container id=\"{}\" parentID=\"0\"></container>", "i".repeat(128)))` → id length 128;
   - for `attrs` = `id="<129 × i>" parentID="0"` and `id="1" parentID="<129 × p>"`: `read_all` of
     `format!("<item {attrs}><dc:title>Skipped</dc:title></item><item id=\"ok\" parentID=\"0\"/>")` → error `None`,
     finish `Ok(())`, and the ids of the entries are exactly `["ok"]`.
10. `errors_and_unfinished_input`:
    - `read_all(format!("<x{}>", " ".repeat(TAG_MAX - 1)))` → error `None`, finish `Ok(())`;
    - one `Reader`, `read(&mut r, &[format!("<x{}>", " ".repeat(TAG_MAX)).as_bytes()])` → error
      `Some(DidlError::TagTooLong)`; then `r.feed(b"<item id=\"1\"/>") == Err(DidlError::TagTooLong)` and
      `r.finish() == Err(DidlError::TagTooLong)`;
    - `read_all(format!("<!--{}-->", "z".repeat(2000)))` → error `None`, finish `Ok(())`;
    - `read_all(text)` gives `(number of entries, error, finish)` (loop, `text` in the message):
      `""` → `(0, None, Ok(()))`; `"just text"` → `(0, None, Ok(()))`; `"<item id='1' parentID='0'/>  "` →
      `(1, None, Ok(()))`; `"<item id=\"1\" parentID=\"0\"></item>\n</DIDL-Lite>"` → `(1, None, Ok(()))`;
      `"<item id=\"1\" parentID=\"0\"><dc:title>T</dc:title>"` → `(0, None, Err(Truncated))`;
      `"<item id=\"1\" parentID=\"0\"></item><dc:ti"` → `(1, None, Err(Truncated))`;
      `"<item id=\"1\" parentID=\"0\"></item><a b=\">\""` → `(1, None, Err(Truncated))`;
      `"<!-- open --"` → `(0, None, Err(Truncated))`; `"<!-- closed -- >"` → `(0, None, Err(Truncated))`;
      `"<!-- -> <item id=\"1\" parentID=\"0\"/> -->"` → `(0, None, Ok(()))`;
      `"<!-- a -- b > <item id=\"1\" parentID=\"0\"/> -->"` → `(0, None, Ok(()))`.

### How you are checked
`dev/mutations/025-didl.tsv` lists 28 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`net::didl` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it as
often as you like: `dev/mutate.sh dev/mutations/025-didl.tsv 2>&1 | tail -32`. A line `SURVIVED` names a bug your
tests miss: read that line of the `.tsv` (the text before and after), find which numbered test above should notice
it, and compare your test with the list (a value or an input is probably missing). If a test fails on the given
code, your expected value or input differs from the list above: re-read the item. Three attempts, then stop and
report (AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
The SOAP `Browse` request and response (that is where the DIDL-Lite comes from), the device description, paging,
the menu, sockets. CDATA sections. Don't tick anything in PLAN.md: M8.23's UPnP bullet also wants SOAP and tests
with real captures.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 025` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/net/mod.rs crates/synth-core/src/net/didl.rs
new-tests: 10
tests: a_minidlna_page_gives_its_entries one_entry_per_feed every_split_gives_the_same_entries entities_are_decoded the_mp3_res_is_chosen durations_in_milliseconds prefixes_quotes_order_and_self_closing unknown_elements_comments_and_declarations_are_skipped long_fields_are_cut_or_refused errors_and_unfinished_input
expect: cargo test -q -p synth-core --lib net::didl 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 10 passed; 0 failed
expect: dev/mutate.sh dev/mutations/025-didl.tsv 2>&1 | tail -1 => == mutations: 28 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A streaming reader for DIDL-Lite, the XML a UPnP media server's ContentDirectory `Browse` returns (PLAN M8.23,
//! REQ NET-1): one `Entry` per `<container>` or `<item>`, with its id, parent, title and class, a container's child
//! count, and an item's chosen `<res>`: its URL, MIME type and duration, and whether we can play it (MP3 over HTTP).
//!
//! The input is the DIDL-Lite document itself (the SOAP layer has already undone its own escaping once), fed in
//! pieces of any size. Entities in attribute values and text (`&amp; &lt; &gt; &quot; &apos; &#NN; &#xHH;`) are
//! decoded here. No heap: every field has a fixed size (`ID_MAX` …), and a tag longer than `TAG_MAX` is an error.
//!
//! [`Reader::tolerant`] (what browsing uses, PLAN M8.34) reads on past what one entry gets wrong: a tag
//! longer than `TAG_MAX`, an entry whose elements don't nest (a stray `<` in a title opens an element that never
//! closes), an entry that never closes before the next one starts, an id too long. That entry is given as an
//! [`Entry::unreadable`] stand-in (so the entries after it keep their places) and counted ([`Reader::skipped`]).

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
    /// A stand-in for an entry [`Reader::tolerant`] couldn't read (its other fields are empty).
    pub unreadable: bool,
}

impl Entry {
    pub const fn new(kind: Kind) -> Self {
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
            unreadable: false,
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
    /// Inside a tag longer than `TAG_MAX` (tolerant): up to the next `>`, quotes not counted (they may not pair up).
    LongTag,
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
    /// How good the `res` kept is ([`rank`]).
    rank: u8,
    /// The entry's id or parent id is too long: it is skipped.
    bad: bool,
    /// The `res` being read: `protocolInfo` says `http-get`, its MIME type, its duration.
    res_http_get: bool,
    res_mime: String<MIME_MAX>,
    res_duration: Option<u32>,
    error: Option<DidlError>,
    /// Read on past an entry's faults ([`Reader::tolerant`]).
    tolerant: bool,
    /// Entries left out (tolerant: given as stand-ins).
    skipped: u32,
    /// Something was wrong just now ([`Reader::take_trouble`]).
    trouble: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub const fn new() -> Self {
        Reader {
            state: State::Text,
            tag: Vec::new(),
            text: Vec::new(),
            text_full: false,
            depth: 0,
            field: Field::None,
            entry: Entry::new(Kind::Item),
            has_res: false,
            rank: 0,
            bad: false,
            res_http_get: false,
            res_mime: String::new(),
            res_duration: None,
            error: None,
            tolerant: false,
            skipped: 0,
            trouble: false,
        }
    }

    /// A reader that reads on past an entry it can't read (see the module's text).
    pub const fn tolerant() -> Self {
        let mut r = Self::new();
        r.tolerant = true;
        r
    }

    /// Entries left out so far: those with an id or parent id too long, and (tolerant) those it couldn't read.
    pub fn skipped(&self) -> u32 {
        self.skipped
    }

    /// Whether something went wrong since the last call (tolerant: `feed` returns just after the byte where it
    /// noticed, so the caller's record of the input ends there).
    pub fn take_trouble(&mut self) -> bool {
        core::mem::take(&mut self.trouble)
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
                Ok(None) if self.trouble => return Ok((i + 1, None)),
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
                if self.tag.push(b).is_err() {
                    if !self.tolerant {
                        return Err(DidlError::TagTooLong);
                    }
                    self.trouble = true;
                    self.state = State::LongTag;
                    return Ok(None);
                }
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
            State::LongTag => {
                if b == b'>' {
                    self.state = State::Text;
                    self.long_tag();
                }
            }
        }
        Ok(None)
    }

    /// The end of a tag too long to keep (tolerant): its first `TAG_MAX` bytes are in `tag`. An entry it is in (or
    /// starts) is unreadable; anything else is ignored.
    fn long_tag(&mut self) {
        let tag = core::mem::take(&mut self.tag);
        if self.depth > 0 {
            self.bad = true;
            return;
        }
        if let Some(kind) = entry_kind(tag_name(&tag)) {
            self.start_entry(kind, &tag);
            self.bad = true;
            self.depth = 1;
        }
    }

    fn end_of_tag(&mut self) -> Option<Entry> {
        let tag = core::mem::take(&mut self.tag);
        match tag.first() {
            None | Some(b'?') | Some(b'!') => return None,
            Some(b'/') => return self.end_tag(&tag),
            _ => {}
        }
        let self_closing = tag.last() == Some(&b'/');
        let name = tag_name(&tag);
        if self.tolerant
            && self.depth > 0
            && let Some(kind) = entry_kind(name)
        {
            // An entry starts inside one: the one before never closed. Given as unreadable; this one starts.
            self.bad = true;
            self.trouble = true;
            let before = self.end_entry();
            self.start_entry(kind, &tag);
            if self_closing {
                // Both end here; only one can be given back: this one is counted, not given.
                self.skipped = self.skipped.saturating_add(1);
                self.depth = 0;
            } else {
                self.depth = 1;
            }
            return before;
        }
        if self.depth == 0 {
            let kind = entry_kind(name)?;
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

    fn end_tag(&mut self, tag: &[u8]) -> Option<Entry> {
        if self.tolerant && self.depth > 1 && entry_kind(tag_name(tag.get(1..).unwrap_or(&[]))).is_some() {
            // The entry's end with elements still open (a stray `<` in its text, or a tag left open): unreadable.
            self.bad = true;
            self.trouble = true;
            return self.end_entry();
        }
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
        self.rank = 0;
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
        if !self.bad {
            return Some(entry);
        }
        self.skipped = self.skipped.saturating_add(1);
        self.trouble |= self.tolerant;
        self.tolerant.then(|| {
            let mut stand_in = Entry::new(entry.kind);
            stand_in.unreadable = true;
            stand_in
        })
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

    /// A `res` ends: its text is the URL. The best `res` is kept ([`rank`]), the first of equals.
    fn end_res(&mut self) {
        let mut url: Vec<u8, TEXT_MAX> = Vec::new();
        let fits = !self.text_full && decode(xml_trim(&self.text), &mut url) && url.len() <= URL_MAX;
        if !fits {
            url.clear();
        }
        let rank = if self.res_http_get && url.starts_with(b"http://") {
            rank(&self.res_mime)
        } else {
            0
        };
        let playable = rank > 0;
        if !self.has_res || rank > self.rank {
            self.rank = rank;
            self.entry.url = to_str(&url);
            self.entry.mime = self.res_mime.clone();
            self.entry.duration_ms = self.res_duration;
            self.entry.playable = playable;
            self.has_res = true;
        }
    }
}

/// How well a MIME type suits the player: 0 not playable, 1 the files `audio` decodes (big: they need a fast
/// network), 2 MP3, taken when a server offers a track as both.
fn rank(mime: &str) -> u8 {
    const MP3: [&str; 2] = ["audio/mpeg", "audio/mp3"];
    const AUDIO: [&str; 15] = [
        "audio/flac",
        "audio/x-flac",
        "audio/wav",
        "audio/x-wav",
        "audio/wave",
        "audio/vnd.wave",
        "audio/aiff",
        "audio/x-aiff",
        "audio/mp4",
        "audio/x-mp4",
        "audio/m4a",
        "audio/x-m4a",
        "audio/aac",
        "audio/aacp",
        "audio/vnd.dlna.adts",
    ];
    let one_of = |names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(mime));
    if one_of(&MP3) { 2 } else { u8::from(one_of(&AUDIO)) }
}

/// A tag's name: up to the first white space or `/`.
fn tag_name(tag: &[u8]) -> &[u8] {
    let end = tag.iter().position(|&b| is_space(b) || b == b'/').unwrap_or(tag.len());
    tag.get(..end).unwrap_or(&[])
}

/// The entry an element of this name is, if any.
fn entry_kind(name: &[u8]) -> Option<Kind> {
    match name {
        b"item" => Some(Kind::Item),
        b"container" => Some(Kind::Container),
        _ => None,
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

#[cfg(test)]
mod tests {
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

    // REQ: NET-1
    #[test]
    fn a_minidlna_page_gives_its_entries() {
        let want = [
            Entry {
                kind: Kind::Container,
                id: s("1$4"),
                parent_id: s("1"),
                title: s("All Music"),
                class: s("object.container.storageFolder"),
                child_count: Some(12),
                url: s(""),
                mime: s(""),
                duration_ms: None,
                playable: false,
                unreadable: false,
            },
            Entry {
                kind: Kind::Item,
                id: s("1$4$0"),
                parent_id: s("1$4"),
                title: s("Ain't No Sunshine"),
                class: s("object.item.audioItem.musicTrack"),
                child_count: None,
                url: s("http://192.168.1.10:8200/MediaItems/22.mp3"),
                mime: s("audio/mpeg"),
                duration_ms: Some(205_000),
                playable: true,
                unreadable: false,
            },
            Entry {
                kind: Kind::Item,
                id: s("1$4$1"),
                parent_id: s("1$4"),
                title: s("Grandma's Hands"),
                class: s("object.item.audioItem.musicTrack"),
                child_count: None,
                url: s("http://192.168.1.10:8200/MediaItems/23.flac"),
                mime: s("audio/x-flac"),
                duration_ms: Some(121_640),
                playable: true,
                unreadable: false,
            },
        ];
        let (entries, err, fin) = read_all(PAGE);
        assert_eq!(err, None);
        assert_eq!(fin, Ok(()));
        assert_eq!(entries.as_slice(), want.as_slice());
    }

    // REQ: NET-1
    #[test]
    fn one_entry_per_feed() {
        assert_eq!(PAGE.len(), 1342);
        let mut r = Reader::new();
        let (used, e) = r.feed(PAGE).unwrap();
        assert_eq!((used, e.map(|e| e.id)), (425, Some(s("1$4"))));
        let (used, e) = r.feed(&PAGE[425..]).unwrap();
        assert_eq!((used, e.map(|e| e.id)), (616, Some(s("1$4$0"))));
        let (used, e) = r.feed(&PAGE[425 + 616..]).unwrap();
        assert_eq!((used, e.map(|e| e.id)), (287, Some(s("1$4$1"))));
        assert_eq!(r.feed(&PAGE[425 + 616 + 287..]), Ok((14, None)));
        assert_eq!(r.feed(b""), Ok((0, None)));
        assert_eq!(r.finish(), Ok(()));
    }

    // REQ: NET-1
    #[test]
    fn every_split_gives_the_same_entries() {
        let want = read_all(PAGE).0;
        assert_eq!(want.len(), 3);
        for k in 0..=PAGE.len() {
            let mut r = Reader::new();
            let (entries, err) = read(&mut r, &[&PAGE[..k], &PAGE[k..]]);
            assert_eq!((entries, err), (want.clone(), None), "k = {k}");
            assert_eq!(r.finish(), Ok(()), "k = {k}");
        }
        let mut r = Reader::new();
        let parts: std::vec::Vec<&[u8]> = PAGE.chunks(1).collect();
        let (entries, err) = read(&mut r, &parts);
        assert_eq!((entries, err), (want.clone(), None), "one byte per part");
        assert_eq!(r.finish(), Ok(()));
    }

    // REQ: NET-1
    #[test]
    fn entities_are_decoded() {
        let e = one(&item(
            "<dc:title>Rock &amp; Roll &lt;Live&gt; &quot;1&quot; &apos;2&apos; &#233;&#xE9;&#XE9;&#x1F3B5;&#0000066;</dc:title>",
        ));
        assert_eq!(
            e.title.as_str(),
            "Rock & Roll <Live> \"1\" '2' \u{E9}\u{E9}\u{E9}\u{1F3B5}B"
        );
        let same = "a&nbsp;b &#0; &#x110000; &#; &#x; &#00000065; & c &amp";
        assert_eq!(one(&item(&format!("<dc:title>{same}</dc:title>"))).title.as_str(), same);
        let e = one("<container id=\"64$1&amp;2\" parentID='&#48;'></container>");
        assert_eq!(e.id.as_str(), "64$1&2");
        assert_eq!(e.parent_id.as_str(), "0");
        let e = one(&item(&res(MP3, "http://a/x.mp3?b=1&amp;c=2")));
        assert_eq!(e.url.as_str(), "http://a/x.mp3?b=1&c=2");
        assert!(e.playable);
        let e = one(&item(&res("http-get:*:audio&#47;mpeg:*", "http://a/y.mp3")));
        assert_eq!(e.mime.as_str(), "audio/mpeg");
        assert!(e.playable);
    }

    // REQ: NET-1
    #[test]
    fn the_mp3_res_is_chosen() {
        let flac = "<res protocolInfo=\"http-get:*:audio/x-flac:*\" duration=\"0:01:00\">http://a/1.flac</res>";
        let mp3 = "<res protocolInfo=\"http-get:*:audio/mpeg:*\" duration=\"0:02:00\">http://a/1.mp3</res>";
        let e = one(&item(&format!("{flac}{mp3}")));
        assert_eq!(
            (e.url.as_str(), e.mime.as_str(), e.duration_ms, e.playable),
            ("http://a/1.mp3", "audio/mpeg", Some(120_000), true)
        );
        let e = one(&item(&format!("{mp3}{flac}")));
        assert_eq!(
            (e.url.as_str(), e.duration_ms, e.playable),
            ("http://a/1.mp3", Some(120_000), true)
        );
        let e = one(&item(&format!(
            "{}{}",
            res(MP3, "http://a/first.mp3"),
            res(MP3, "http://a/second.mp3")
        )));
        assert_eq!((e.url.as_str(), e.playable), ("http://a/first.mp3", true));
        let e = one(&item(flac));
        assert_eq!(
            (e.url.as_str(), e.mime.as_str(), e.duration_ms, e.playable),
            ("http://a/1.flac", "audio/x-flac", Some(60_000), true)
        );
        let e = one(&item(&format!(
            "{}{}",
            res(FLAC, "http://a/2.flac"),
            res(FLAC, "http://a/3.flac")
        )));
        assert_eq!((e.url.as_str(), e.playable), ("http://a/2.flac", true));
        for (info, url, playable) in [
            ("http-get:*:audio/MP3:*", "http://a/1.mp3", true),
            ("http-get:*:Audio/Mpeg:DLNA.ORG_PN=MP3", "http://a/1.mp3", true),
            ("http-get:*:audio/mpeg", "http://a/1.mp3", true),
            ("http-get:*:audio/mpeg:*", "\n  http://a/1.mp3\n", true),
            ("rtsp-rtp-udp:*:audio/mpeg:*", "http://a/1.mp3", false),
            ("HTTP-GET:*:audio/mpeg:*", "http://a/1.mp3", false),
            ("http-get:*:audio/mpeg:*", "https://a/1.mp3", false),
            ("http-get:*:audio/mpeg:*", "HTTP://a/1.mp3", false),
            ("http-get:*:audio/mpeg:*", "", false),
            ("http-get:*:audio/mpeg3:*", "http://a/1.mp3", false),
            ("http-get:*:audio/FLAC:*", "http://a/1.flac", true),
            ("http-get:*:audio/x-wav:*", "http://a/1.wav", true),
            ("http-get:*:audio/aiff:*", "http://a/1.aif", true),
            ("http-get:*:audio/mp4:DLNA.ORG_PN=AAC_ISO_320", "http://a/1.m4a", true),
            ("http-get:*:audio/vnd.dlna.adts:*", "http://a/1.aac", true),
            ("http-get:*:audio/x-ms-wma:*", "http://a/1.wma", false),
            ("http-get:*:audio/x-flac:*", "https://a/1.flac", false),
            ("http-get:*", "http://a/1.mp3", false),
            ("audio/mpeg", "http://a/1.mp3", false),
        ] {
            let e = one(&item(&res(info, url)));
            assert_eq!(e.playable, playable, "{info} {url}");
        }
        let e = one(&item(&res("http-get:*:audio/MP3:*", " http://a/1.mp3 ")));
        assert_eq!((e.url.as_str(), e.mime.as_str()), ("http://a/1.mp3", "audio/MP3"));
        let e = one(&item(&res("http-get:*", "http://a/1.mp3")));
        assert_eq!(e.mime.as_str(), "");
        let e = one(&item("<res>http://a/1.mp3</res>"));
        assert_eq!(
            (e.url.as_str(), e.mime.as_str(), e.playable),
            ("http://a/1.mp3", "", false)
        );
        let e = one(&item("<dc:title>Silence</dc:title>"));
        assert_eq!(
            (e.url.as_str(), e.mime.as_str(), e.duration_ms, e.playable),
            ("", "", None, false)
        );
    }

    // REQ: NET-1
    #[test]
    fn durations_in_milliseconds() {
        for (t, ms) in [
            ("0:03:25.000", 205_000u32),
            ("1:02:03", 3_723_000),
            ("0:00:01.5", 1_500),
            ("0:00:01.25", 1_250),
            ("0:00:00.1234", 123),
            ("00:59:00", 3_540_000),
            ("999:59:59.999", 3_599_999_999),
        ] {
            assert_eq!(parse_duration(t.as_bytes()), Some(ms), "{t}");
        }
        for t in [
            "",
            "1:2:03",
            "0:60:00",
            "0:00:60",
            "0:00:01.",
            "a:00:00",
            "1000:00:00",
            "0:00:01.x",
            "-1:00:00",
            "0:00",
            "0:00:00:00",
            ":00:00",
            "0:000:00",
            "0:00:1.5",
            "0:00:01.2.3",
        ] {
            assert_eq!(parse_duration(t.as_bytes()), None, "{t}");
        }
    }

    // REQ: NET-1
    #[test]
    fn prefixes_quotes_order_and_self_closing() {
        let e = one(
            "<container childCount = \"3\" parentID='0' id=\"7\"\n restricted=\"1\"><dc:title>Jazz</dc:title></container>",
        );
        assert_eq!(
            (
                e.kind,
                e.id.as_str(),
                e.parent_id.as_str(),
                e.child_count,
                e.title.as_str()
            ),
            (Kind::Container, "7", "0", Some(3), "Jazz")
        );
        let e = one("<container id='8' parentID='0'/>");
        assert_eq!(
            (e.kind, e.id.as_str(), e.title.as_str(), e.child_count),
            (Kind::Container, "8", "", None)
        );
        let e = one("<item id=\"a>b\" parentID=\"0\"/>");
        assert_eq!((e.kind, e.id.as_str()), (Kind::Item, "a>b"));
        let e = one("<item xid=\"1\" ID=\"2\" id=\"3\" parentid=\"4\" parentID=\"5\" childCount=\"4\"></item>");
        assert_eq!((e.id.as_str(), e.parent_id.as_str(), e.child_count), ("3", "5", None));
        let e = one("<container parentID=\"0\"></container>");
        assert_eq!((e.id.as_str(), e.parent_id.as_str()), ("", "0"));
        for (count, want) in [
            ("12", Some(12u32)),
            (" 12 ", Some(12)),
            ("x", None),
            ("-1", None),
            ("", None),
        ] {
            let e = one(&format!(
                "<container id=\"1\" parentID=\"0\" childCount=\"{count}\"></container>"
            ));
            assert_eq!(e.child_count, want, "{count}");
        }
        let e = one(&item(
            "<res protocolInfo=\"http-get:*:audio/mpeg:*\" duration=\"0:00:05\"/><dc:title >Five</dc:title >",
        ));
        assert_eq!(
            (
                e.url.as_str(),
                e.mime.as_str(),
                e.duration_ms,
                e.playable,
                e.title.as_str()
            ),
            ("", "audio/mpeg", Some(5_000), false, "Five")
        );
        let e = one(&item(
            "<title>No prefix</title><dc:title/><upnp:class>object.item</upnp:class>",
        ));
        assert_eq!((e.title.as_str(), e.class.as_str()), ("", "object.item"));
        let e = one(&item("<dc:title>\n  Spaced\tout \r\n</dc:title>"));
        assert_eq!(e.title.as_str(), "Spaced\tout");
    }

    // REQ: NET-1
    #[test]
    fn unknown_elements_comments_and_declarations_are_skipped() {
        let page = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!-- <item id=\"x\" parentID=\"y\"> -- not this --><DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\">\n\
<desc id=\"d\"><dc:title>Desc</dc:title></desc>\n\
<item id=\"1\" parentID=\"0\">\n\
  <dc:title>Outer</dc:title>\n\
  <upnp:extra a=\"1>2\" b='/'><dc:title>Inner</dc:title><res protocolInfo=\"http-get:*:audio/mpeg:*\">http://a/inner.mp3</res></upnp:extra>\n\
  <!-- <dc:title>Comment</dc:title> -->\n\
  <res protocolInfo=\"http-get:*:audio/mpeg:*\">http://a/outer.mp3</res>\n\
</item>\n\
<item id=\"2\" parentID=\"0\"><dc:title>A<b>B</b>C<i/>D</dc:title><x><item id=\"3\"/><res protocolInfo=\"http-get:*:audio/mpeg:*\"/></x></item>\n\
</DIDL-Lite>\n";
        let (entries, err, fin) = read_all(page.as_bytes());
        assert_eq!(err, None);
        assert_eq!(fin, Ok(()));
        let want: [(&str, &str, &str, &str, bool); 2] = [
            ("1", "Outer", "http://a/outer.mp3", "audio/mpeg", true),
            ("2", "ACD", "", "", false),
        ];
        assert_eq!(entries.len(), 2);
        for (e, w) in entries.iter().zip(want) {
            assert_eq!(
                (
                    e.id.as_str(),
                    e.title.as_str(),
                    e.url.as_str(),
                    e.mime.as_str(),
                    e.playable
                ),
                w
            );
        }
    }

    // REQ: NET-1
    #[test]
    fn long_fields_are_cut_or_refused() {
        let title = |t: &str| {
            one(&item(&format!("<dc:title>{t}</dc:title>")))
                .title
                .as_str()
                .to_string()
        };
        assert_eq!(title(&"a".repeat(96)), "a".repeat(96));
        assert_eq!(title(&"a".repeat(100)), "a".repeat(96));
        assert_eq!(title(&format!("{}{}", "a".repeat(95), "\u{E9}")), "a".repeat(95));
        assert_eq!(
            title(&format!("{}{}", "a".repeat(94), "\u{E9}")),
            format!("{}{}", "a".repeat(94), "\u{E9}")
        );
        assert_eq!(title(&"b".repeat(600)), "b".repeat(96));
        let e = one(&item(&format!("<upnp:class>{}</upnp:class>", "c".repeat(70))));
        assert_eq!(e.class.as_str(), "c".repeat(64));
        let url = |n: usize| format!("http://a/{}.mp3", "u".repeat(n - 13));
        let e = one(&item(&res(MP3, &url(256))));
        assert_eq!((e.url.as_str().len(), e.playable), (256, true));
        let e = one(&item(&res(MP3, &url(257))));
        assert_eq!((e.url.as_str(), e.mime.as_str(), e.playable), ("", "audio/mpeg", false));
        let e = one(&item(&res(MP3, &format!("http://a/{}&amp;vv.mp3", "u".repeat(240)))));
        assert_eq!((e.url.as_str().len(), e.playable), (256, true));
        let e = one(&item(&res(MP3, &url(600))));
        assert_eq!((e.url.as_str(), e.playable), ("", false));
        let e = one(&item(&res(MP3, &format!("http://a/{}", "&amp;".repeat(110)))));
        assert_eq!((e.url.as_str(), e.playable), ("", false));
        let e = one(&item(&format!(
            "{}{}",
            res(MP3, &url(257)),
            res(MP3, "http://a/short.mp3")
        )));
        assert_eq!((e.url.as_str(), e.playable), ("http://a/short.mp3", true));
        let e = one(&item(&res(
            &format!("http-get:*:audio/{}:*", "x".repeat(26)),
            "http://a/1.mp3",
        )));
        assert_eq!(e.mime.as_str().len(), 32);
        let e = one(&item(&res(
            &format!("http-get:*:audio/{}:*", "x".repeat(27)),
            "http://a/1.mp3",
        )));
        assert_eq!(e.mime.as_str(), "");
        let e = one(&format!(
            "<container id=\"{}\" parentID=\"0\"></container>",
            "i".repeat(128)
        ));
        assert_eq!(e.id.as_str().len(), 128);
        for attrs in [
            format!("id=\"{}\" parentID=\"0\"", "i".repeat(129)),
            format!("id=\"1\" parentID=\"{}\"", "p".repeat(129)),
        ] {
            let text = format!("<item {attrs}><dc:title>Skipped</dc:title></item><item id=\"ok\" parentID=\"0\"/>");
            let (entries, err, fin) = read_all(text.as_bytes());
            assert_eq!(err, None, "{attrs}");
            assert_eq!(fin, Ok(()), "{attrs}");
            let ids: std::vec::Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, std::vec!["ok"], "{attrs}");
        }
    }

    /// `bytes` through a tolerant reader in pieces of `piece` bytes: the entries, the first error, `finish()` and
    /// how many were skipped.
    fn read_tolerant(
        bytes: &[u8],
        piece: usize,
    ) -> (std::vec::Vec<Entry>, Option<DidlError>, Result<(), DidlError>, u32) {
        let mut r = Reader::tolerant();
        let parts: std::vec::Vec<&[u8]> = bytes.chunks(piece).collect();
        let (entries, err) = read(&mut r, &parts);
        (entries, err, r.finish(), r.skipped())
    }

    // REQ: NET-1
    #[test]
    fn a_tolerant_reader_gives_a_stand_in_for_an_entry_it_cannot_read() {
        // Anonymised forms of what a media server can send: a stray `<` in a title (escaped once too few), a tag
        // longer than TAG_MAX (an attribute, or a quote that never pairs up after a stray `<`), an id too long, an
        // item that never closes before the next one, and entities, CDATA-like and odd characters that are fine.
        let good = |id: &str, title: &str| {
            format!(
                "<item id=\"{id}\" parentID=\"7\"><dc:title>{title}</dc:title>{}</item>",
                res(MP3, &format!("http://a/{id}.mp3"))
            )
        };
        let page = [
            good("a", "Before"),
            item("<dc:title>Love &lt;3 &amp; <3 you</dc:title><upnp:class>object.item</upnp:class>"),
            good("b", "Tom &amp; Jerry&apos;s \u{e9}\u{1F600} [Live] (feat. X)"),
            format!("<item id=\"c\" parentID=\"7\"><dc:title>T</dc:title><res protocolInfo=\"{MP3}\" x=\"{}\">http://a/c.mp3</res></item>", "v".repeat(TAG_MAX)),
            good("d", "Between"),
            format!("<item id=\"e\" parentID=\"7\"><dc:title>A <b it's {} </dc:title></item>", "w".repeat(TAG_MAX)),
            format!("<item id=\"{}\" parentID=\"7\"><dc:title>Long id</dc:title></item>", "i".repeat(ID_MAX + 1)),
            "<item id=\"f\" parentID=\"7\"><dc:title>Never closed</dc:title>".to_string(),
            good("g", "After"),
            "<container id=\"h\" parentID=\"7\"><dc:title>Unclosed folder".to_string(),
            "<container id=\"k\" parentID=\"7\" childCount=\"2\"><dc:title>Folder</dc:title></container>".to_string(),
        ]
        .concat();
        let text = format!("<DIDL-Lite>{page}</DIDL-Lite>");
        let mut first = None;
        for piece in [1, 3, 64, 256, text.len()] {
            let (entries, err, fin, skipped) = read_tolerant(text.as_bytes(), piece);
            assert_eq!((err, fin, skipped), (None, Ok(()), 6), "pieces of {piece}");
            let seen: std::vec::Vec<(&str, &str, bool, bool)> = entries
                .iter()
                .map(|e| (e.id.as_str(), e.title.as_str(), e.playable, e.unreadable))
                .collect();
            assert_eq!(
                seen,
                std::vec![
                    ("a", "Before", true, false),
                    ("", "", false, true),
                    ("b", "Tom & Jerry's \u{e9}\u{1F600} [Live] (feat. X)", true, false),
                    ("", "", false, true),
                    ("d", "Between", true, false),
                    ("", "", false, true),
                    ("", "", false, true),
                    ("", "", false, true),
                    ("g", "After", true, false),
                    ("", "", false, true),
                    ("k", "Folder", false, false),
                ],
                "pieces of {piece}"
            );
            // The stand-in keeps the entry's kind.
            assert_eq!(entries[9].kind, Kind::Container);
            assert_eq!(first.get_or_insert(entries.clone()), &entries);
        }
        // The strict reader (`new`) stops at the long tag; the tolerant one notices each fault as it reads.
        let (_, err, _) = read_all(text.as_bytes());
        assert_eq!(err, Some(DidlError::TagTooLong));
        let mut r = Reader::tolerant();
        let (n, e) = r.feed(text.as_bytes()).unwrap();
        assert_eq!(e.unwrap().title.as_str(), "Before");
        assert!(!r.take_trouble());
        let rest = &text.as_bytes()[n..];
        let (m, e) = r.feed(rest).unwrap();
        // The stray `<3 you</dc:title>` opened an element: noticed at the item's end, given as a stand-in.
        assert!(e.unwrap().unreadable && r.take_trouble());
        assert!(std::str::from_utf8(&rest[..m]).unwrap().ends_with("</item>"));
        // A tag too long: noticed (and `feed` returns) at the byte that doesn't fit, not at the item's end.
        let start = "<item id=\"c\" parentID=\"7\">";
        let long = format!("{start}<res x=\"{}\">u</res></item>", "v".repeat(TAG_MAX));
        let mut r = Reader::tolerant();
        let (n, e) = r.feed(long.as_bytes()).unwrap();
        assert!(e.is_none() && r.take_trouble());
        assert_eq!(n, start.len() + 1 + TAG_MAX + 1);
        let (_, e) = r.feed(&long.as_bytes()[n..]).unwrap();
        assert!(e.unwrap().unreadable && r.skipped() == 1);
    }

    // REQ: NET-1
    #[test]
    fn errors_and_unfinished_input() {
        let (entries, err, fin) = read_all(format!("<x{}>", " ".repeat(TAG_MAX - 1)).as_bytes());
        assert_eq!((entries.len(), err, fin), (0, None, Ok(())));
        let mut r = Reader::new();
        let (entries, err) = read(&mut r, &[format!("<x{}>", " ".repeat(TAG_MAX)).as_bytes()]);
        assert_eq!((entries.len(), err), (0, Some(DidlError::TagTooLong)));
        assert_eq!(r.feed(b"<item id=\"1\"/>"), Err(DidlError::TagTooLong));
        assert_eq!(r.finish(), Err(DidlError::TagTooLong));
        let (entries, err, fin) = read_all(format!("<!--{}-->", "z".repeat(2000)).as_bytes());
        assert_eq!((entries.len(), err, fin), (0, None, Ok(())));
        type Outcome = (usize, Option<DidlError>, Result<(), DidlError>);
        let cases: [(&str, Outcome); 11] = [
            ("", (0, None, Ok(()))),
            ("just text", (0, None, Ok(()))),
            ("<item id='1' parentID='0'/>  ", (1, None, Ok(()))),
            ("<item id=\"1\" parentID=\"0\"></item>\n</DIDL-Lite>", (1, None, Ok(()))),
            (
                "<item id=\"1\" parentID=\"0\"><dc:title>T</dc:title>",
                (0, None, Err(DidlError::Truncated)),
            ),
            (
                "<item id=\"1\" parentID=\"0\"></item><dc:ti",
                (1, None, Err(DidlError::Truncated)),
            ),
            (
                "<item id=\"1\" parentID=\"0\"></item><a b=\">\"",
                (1, None, Err(DidlError::Truncated)),
            ),
            ("<!-- open --", (0, None, Err(DidlError::Truncated))),
            ("<!-- closed -- >", (0, None, Err(DidlError::Truncated))),
            ("<!-- -> <item id=\"1\" parentID=\"0\"/> -->", (0, None, Ok(()))),
            ("<!-- a -- b > <item id=\"1\" parentID=\"0\"/> -->", (0, None, Ok(()))),
        ];
        for (text, want) in cases {
            let (entries, err, fin) = read_all(text.as_bytes());
            assert_eq!((entries.len(), err, fin), want, "{text}");
        }
    }
}

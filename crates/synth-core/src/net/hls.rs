// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! HLS (RFC 8216) for radio stations (REQ NET-1): the playlists read line by line, which stream of several to take,
//! which segment comes next, and the sound out of a segment ([`super::ts`], or plain AAC/MP3 behind an ID3 tag).
//! [`super::stream::NetStream`] fetches what this asks for.
//!
//! Not supported: encrypted streams, fragmented MP4 (`EXT-X-MAP`), byte ranges, sound in a playlist of its own.

use heapless::{Deque, String};

use super::http::{HttpError, Url, parse_url, resolve};
use super::stream::{Id3Skip, URL_MAX};
use super::ts::{SYNC, TsAudio};

/// Segments known ahead, and how far from a live playlist's end to start (RFC 8216, 6.3.3).
const AHEAD: usize = 6;
const FROM_END: usize = 3;
/// The longest line read whole; of a longer one only its start counts.
const LINE: usize = 400;
/// A live playlist asked for this often without a new segment: the station has stopped.
const STALE_MAX: u8 = 15;
/// Segments in a row that couldn't be had.
const MISSED_MAX: u8 = 3;
/// The most a stream may need (bit/s): above it only if there is nothing less.
const RATE_MAX: u32 = 200_000;

/// Why an HLS stream can't be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HlsError {
    /// Not a playlist, or one without anything to play.
    Playlist,
    Encrypted,
    /// Fragmented MP4 or byte ranges.
    Format,
    /// A segment without AAC or MP3.
    NoSound,
    /// No new segment for a long time, or segments that can't be had.
    Stopped,
}

impl HlsError {
    pub fn name(self) -> &'static str {
        match self {
            HlsError::Playlist => "a playlist with nothing to play",
            HlsError::Encrypted => "the stream is encrypted",
            HlsError::Format => "this kind of HLS stream isn't supported (MP4)",
            HlsError::NoSound => "no AAC or MP3 in the stream",
            HlsError::Stopped => "the station has stopped sending",
        }
    }
}

/// What to fetch next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The address put in `url`, after this many milliseconds.
    Fetch { wait_ms: u32 },
    /// The stream has ended.
    End,
}

/// What the response being read is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Playlist,
    Segment,
}

/// What a segment's first byte said it is.
enum Sound {
    Unknown,
    Ts,
    Plain(Id3Skip),
}

pub struct Hls {
    reading: Reading,
    /// The playlist's own address (a redirect followed): relative ones start from it.
    playlist: String<URL_MAX>,
    /// The bit rate asked for in the station's address (`#audio=128000`; 0: none).
    rate: u32,
    line: String<LINE>,
    lines: u32,
    error: Option<HlsError>,
    /// A list of streams: the best so far, and the attributes of the one whose address comes next.
    best: String<URL_MAX>,
    best_score: u32,
    score: Option<u32>,
    /// A list of segments: the number of the next line's, the next to fetch (`None`: not started), those known.
    number: u64,
    next: Option<u64>,
    queue: Deque<String<URL_MAX>, AHEAD>,
    is_media: bool,
    first: u64,
    target_s: u32,
    ended: bool,
    fresh: bool,
    stale: u8,
    missed: u8,
    /// The segment's body bytes read, those to drop (read before the connection was lost), and its sound's bytes.
    got: u32,
    drop: u32,
    heard: bool,
    sound: Sound,
    ts: TsAudio,
}

impl Default for Hls {
    fn default() -> Self {
        Self::new()
    }
}

impl Hls {
    pub const fn new() -> Self {
        Hls {
            reading: Reading::Playlist,
            playlist: String::new(),
            rate: 0,
            line: String::new(),
            lines: 0,
            error: None,
            best: String::new(),
            best_score: 0,
            score: None,
            number: 0,
            next: None,
            queue: Deque::new(),
            is_media: false,
            first: 0,
            target_s: 0,
            ended: false,
            fresh: false,
            stale: 0,
            missed: 0,
            got: 0,
            drop: 0,
            heard: false,
            sound: Sound::Unknown,
            ts: TsAudio::new(),
        }
    }

    /// A new station; `fragment`: what followed `#` in its address.
    pub fn start(&mut self, fragment: &str) {
        self.rate = fragment
            .strip_prefix("audio=")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        self.next = None;
        self.queue.clear();
        self.stale = 0;
        self.missed = 0;
        self.reading = Reading::Playlist;
        self.begin();
    }

    /// A response is about to come (again, after a lost connection: a segment goes on where it was).
    pub fn begin(&mut self) {
        match self.reading {
            Reading::Playlist => {
                self.line.clear();
                self.lines = 0;
                self.error = None;
                self.best.clear();
                self.best_score = 0;
                self.score = None;
                self.number = 0;
                self.first = 0;
                self.is_media = false;
                self.target_s = 0;
                self.ended = false;
                self.fresh = false;
            }
            Reading::Segment => self.drop = self.got,
        }
    }

    /// The response's bytes: (used, sound written to `out`). `url`: where it came from.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8], url: &str) -> Result<(usize, usize), HlsError> {
        match self.reading {
            Reading::Playlist => {
                if self.lines == 0 && self.line.is_empty() {
                    self.playlist.clear();
                    let _ = self.playlist.push_str(url);
                }
                for &b in input {
                    match b {
                        b'\n' => self.end_line(),
                        b'\r' => {}
                        _ => {
                            let _ = self.line.push(if b.is_ascii() { char::from(b) } else { '?' });
                        }
                    }
                }
                self.error.map_or(Ok((input.len(), 0)), Err)
            }
            Reading::Segment => {
                let skip = (self.drop as usize).min(input.len());
                self.drop -= skip as u32;
                let rest = input.get(skip..).unwrap_or(&[]);
                let Some(&first) = rest.first() else {
                    return Ok((skip, 0));
                };
                if matches!(self.sound, Sound::Unknown) {
                    self.sound = match first {
                        SYNC => Sound::Ts,
                        // An MP4 box's length: never the start of ADTS, MP3 or a tag.
                        0 => return Err(HlsError::Format),
                        _ => Sound::Plain(Id3Skip::new()),
                    };
                }
                let (used, wrote) = match &mut self.sound {
                    Sound::Plain(tags) => tags.feed(rest, out),
                    _ => self.ts.feed(rest, out),
                };
                self.got = self.got.saturating_add(used as u32);
                if wrote > 0 {
                    self.heard = true;
                    self.missed = 0;
                }
                Ok((skip + used, wrote))
            }
        }
    }

    fn end_line(&mut self) {
        let line = core::mem::take(&mut self.line);
        let line = line.trim();
        self.lines += 1;
        if self.lines == 1 {
            if !line.starts_with("#EXTM3U") {
                self.error = Some(HlsError::Playlist);
            }
        } else if self.error.is_some() || line.is_empty() {
        } else if let Some(tag) = line.strip_prefix("#EXT") {
            self.tag(tag);
        } else if !line.starts_with('#') {
            self.address(line);
        }
    }

    fn tag(&mut self, tag: &str) {
        let (name, value) = tag.split_once(':').unwrap_or((tag, ""));
        match name {
            "-X-STREAM-INF" => self.score = Some(score(value)),
            "INF" => self.is_media = true,
            "-X-TARGETDURATION" => {
                self.is_media = true;
                self.target_s = value.trim().parse().unwrap_or(0);
            }
            "-X-MEDIA-SEQUENCE" => {
                self.number = value.trim().parse().unwrap_or(0);
                self.first = self.number;
            }
            "-X-ENDLIST" => self.ended = true,
            "-X-KEY" if !value.contains("METHOD=NONE") => self.error = Some(HlsError::Encrypted),
            "-X-MAP" | "-X-BYTERANGE" => self.error = Some(HlsError::Format),
            _ => {}
        }
    }

    fn address(&mut self, text: &str) {
        if let Some(score) = self.score.take() {
            if score > self.best_score {
                self.best.clear();
                // One too long to keep isn't taken.
                if self.best.push_str(text).is_ok() {
                    self.best_score = score;
                }
            }
            return;
        }
        if !self.is_media {
            return;
        }
        let number = self.number;
        self.number += 1;
        match self.next {
            // Not started: the last few.
            None => {
                if self.queue.len() >= FROM_END {
                    let _ = self.queue.pop_front();
                }
            }
            Some(n) if number < n || self.queue.is_full() => return,
            Some(_) => {}
        }
        let mut s = String::new();
        if s.push_str(text).is_err() {
            self.error = Some(HlsError::Playlist);
            return;
        }
        let _ = self.queue.push_back(s);
        self.fresh = true;
        if self.next.is_some() {
            // (Beyond `n + 1` when segments went by unseen: they are gone.)
            self.next = Some(number + 1);
        }
    }

    /// The response is complete: what comes next, its address put in `url`.
    pub fn finished(&mut self, url: &mut String<URL_MAX>) -> Result<Next, HlsError> {
        let mut wait_ms = 0;
        match self.reading {
            Reading::Playlist => {
                if !self.line.is_empty() {
                    self.end_line();
                }
                if let Some(e) = self.error {
                    return Err(e);
                }
                if !self.is_media {
                    // A list of streams: on to the chosen one's own playlist.
                    if self.best.is_empty() {
                        return Err(HlsError::Playlist);
                    }
                    let mut chosen = core::mem::take(&mut self.best);
                    self.at_rate(&mut chosen);
                    self.put(&chosen, url)?;
                    self.begin();
                    return Ok(Next::Fetch { wait_ms: 0 });
                }
                if self.next.is_none() {
                    if self.ended && self.number - self.first > self.queue.len() as u64 {
                        // A recording, not a live stream: from its start.
                        self.next = Some(self.first);
                        self.queue.clear();
                        self.begin();
                        return Ok(Next::Fetch { wait_ms: 0 });
                    }
                    self.next = Some(self.number);
                } else if self.next.is_some_and(|n| n > self.number) && !self.fresh && !self.ended {
                    // The numbers started again: so do we.
                    self.next = None;
                }
                if self.fresh {
                    self.stale = 0;
                } else if self.ended {
                    return Ok(Next::End);
                } else {
                    self.stale += 1;
                    if self.stale > STALE_MAX {
                        return Err(HlsError::Stopped);
                    }
                    wait_ms = self.target_s.clamp(2, 10) * 500;
                }
            }
            Reading::Segment => {
                if !self.heard && self.missed == 0 {
                    return Err(HlsError::NoSound);
                }
            }
        }
        self.go_on(wait_ms, url)
    }

    /// The segment can't be had (it is gone, or not there yet): on to the next.
    pub fn missed(&mut self, url: &mut String<URL_MAX>) -> Result<Next, HlsError> {
        if self.reading == Reading::Playlist || self.missed >= MISSED_MAX {
            return Err(HlsError::Stopped);
        }
        self.missed += 1;
        self.go_on(500, url)
    }

    /// The next segment known, else the playlist again.
    fn go_on(&mut self, wait_ms: u32, url: &mut String<URL_MAX>) -> Result<Next, HlsError> {
        if let Some(s) = self.queue.pop_front() {
            self.put(&s, url)?;
            self.reading = Reading::Segment;
            self.got = 0;
            self.drop = 0;
            self.heard = false;
            self.sound = Sound::Unknown;
        } else {
            url.clear();
            let _ = url.push_str(&self.playlist);
            self.reading = Reading::Playlist;
            self.begin();
        }
        Ok(Next::Fetch { wait_ms })
    }

    /// `text` as an absolute address (from the playlist's) in `url`.
    fn put(&self, text: &str, url: &mut String<URL_MAX>) -> Result<(), HlsError> {
        let base = parse_url(&self.playlist).map_err(|_| HlsError::Playlist)?;
        let mut to = [0u8; URL_MAX];
        let n = absolute(text, &base, &mut to).map_err(|_| HlsError::Playlist)?;
        let text = core::str::from_utf8(to.get(..n).unwrap_or(&[])).map_err(|_| HlsError::Playlist)?;
        url.clear();
        url.push_str(text).map_err(|_| HlsError::Playlist)
    }

    /// The bit rate the station's address asks for, put in the stream's: servers of one common make name a stream
    /// `…-audio=96000…` (or `%3d`) and have others than the playlist names.
    fn at_rate(&self, text: &mut String<URL_MAX>) {
        if self.rate == 0 {
            return;
        }
        let Some((at, mark)) = ["-audio=", "-audio%3d", "-audio%3D"]
            .iter()
            .find_map(|m| text.find(m).map(|i| (i, m.len())))
        else {
            return;
        };
        let (head, rest) = text.split_at(at + mark);
        let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let mut new: String<URL_MAX> = String::new();
        if core::fmt::write(&mut new, format_args!("{head}{}{tail}", self.rate)).is_ok() {
            *text = new;
        }
    }
}

/// How good a stream of a list is for us, from its attributes; more is better, never 0. Plain AAC or MP3 before
/// HE-AAC (much more work for the processor), that before what has pictures too; then the highest rate up to
/// [`RATE_MAX`], then the lowest above it.
fn score(attributes: &str) -> u32 {
    let rate = attributes
        .split(',')
        .find_map(|a| a.trim().strip_prefix("BANDWIDTH="))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0_u32);
    let kind = if attributes.contains("RESOLUTION=") || attributes.contains("avc1") {
        0
    } else if attributes.contains("mp4a.40.29") {
        1
    } else if attributes.contains("mp4a.40.5") {
        2
    } else {
        3
    };
    let by_rate = if rate <= RATE_MAX {
        RATE_MAX + rate
    } else {
        RATE_MAX.saturating_sub(rate / 1024)
    };
    kind * 1_000_000 + by_rate.max(1)
}

/// `text` as an absolute address: as [`resolve`], and `//host/…` and relative paths too.
fn absolute(text: &str, base: &Url<'_>, out: &mut [u8]) -> Result<usize, HttpError> {
    let mut full: String<URL_MAX> = String::new();
    let mut add = |s: &str| full.push_str(s).map_err(|_| HttpError::BadUrl);
    if text.starts_with("//") {
        add(if base.tls { "https:" } else { "http:" })?;
        add(text)?;
    } else if text.contains("://") || text.starts_with('/') {
        add(text)?;
    } else {
        let path = base.path.split('?').next().unwrap_or("/");
        let mut dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        let mut rest = text;
        loop {
            if let Some(r) = rest.strip_prefix("./") {
                rest = r;
            } else if let Some(r) = rest.strip_prefix("../") {
                rest = r;
                dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
            } else {
                break;
            }
        }
        add(dir)?;
        add("/")?;
        add(rest)?;
    }
    resolve(&full, base, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "http://a.example/live/one/list.m3u8?x=/1";

    fn reads(h: &mut Hls, text: &str, url: &mut String<URL_MAX>) -> Result<Next, HlsError> {
        let from = url.clone();
        for part in text.as_bytes().chunks(5) {
            assert_eq!(h.feed(part, &mut [], &from)?, (part.len(), 0));
        }
        h.finished(url)
    }

    fn hls(fragment: &str) -> (Hls, String<URL_MAX>) {
        let (mut h, mut url) = (Hls::new(), String::new());
        h.start(fragment);
        url.push_str(AT).unwrap();
        (h, url)
    }

    fn media(first: u32, n: u32, end: &str) -> std::string::String {
        let mut s = format!("#EXTM3U\r\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
        for i in first..first + n {
            s += &format!("#EXTINF:6.4, no desc\ns{i}.ts\n");
        }
        s + end
    }

    /// The segment asked for has come (a byte of sound); what is asked for next.
    fn heard(h: &mut Hls, url: &mut String<URL_MAX>) -> Next {
        let from = url.clone();
        let mut out = [0; 4];
        assert_eq!(h.feed(&[0xFF, 0xF1, 1, 2], &mut out, &from), Ok((4, 4)));
        h.finished(url).unwrap()
    }

    const NOW: Result<Next, HlsError> = Ok(Next::Fetch { wait_ms: 0 });

    // REQ: NET-1
    #[test]
    fn the_stream_the_board_plays_best_is_taken() {
        let list = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.5\"\nhe.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=107000,CODECS=\"mp4a.40.2\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:PROGRAM-ID=0,BANDWIDTH=185000,AVERAGE-BANDWIDTH=1,CODECS=\"mp4a.40.2\"\nmid.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=280000,CODECS=\"mp4a.40.2\"\nhigh.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=150000,CODECS=\"avc1.4,mp4a.40.2\",RESOLUTION=640x360\nfilm.m3u8";
        let (mut h, mut url) = hls("");
        assert_eq!(reads(&mut h, list, &mut url), NOW);
        assert_eq!(url.as_str(), "http://a.example/live/one/mid.m3u8");
        // Nothing within the limit: the lowest above it.
        let (mut h, mut url) = hls("");
        let list = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000\nb\n#EXT-X-STREAM-INF:BANDWIDTH=340000\n/c\n";
        assert_eq!(reads(&mut h, list, &mut url), NOW);
        assert_eq!(url.as_str(), "http://a.example/c");
    }

    // REQ: NET-1
    #[test]
    fn a_rate_in_the_stations_address_is_asked_for() {
        let list = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=101760,CODECS=\"mp4a.40.5\"\n\
            https://b.example/r3.isml/r3-audio%3d96000.norewind.m3u8\n";
        for (fragment, rate) in [("audio=128000", "128000"), ("", "96000"), ("audio=x", "96000")] {
            let (mut h, mut url) = hls(fragment);
            assert_eq!(reads(&mut h, list, &mut url), NOW);
            let want = format!("https://b.example/r3.isml/r3-audio%3d{rate}.norewind.m3u8");
            assert_eq!(url.as_str(), want);
        }
    }

    // REQ: NET-1
    #[test]
    fn a_live_stream_starts_near_its_end_and_goes_on_without_gaps_or_repeats() {
        let (mut h, mut url) = hls("");
        assert_eq!(reads(&mut h, &media(100, 5, ""), &mut url), NOW);
        for i in [102, 103, 104] {
            assert_eq!(url.as_str(), format!("http://a.example/live/one/s{i}.ts"));
            assert_eq!(Ok(heard(&mut h, &mut url)), NOW);
        }
        // Nothing new yet: asked again after half a segment; then only what is new.
        assert_eq!(url.as_str(), AT);
        assert_eq!(
            reads(&mut h, &media(100, 5, ""), &mut url),
            Ok(Next::Fetch { wait_ms: 3000 })
        );
        assert_eq!(url.as_str(), AT);
        assert_eq!(reads(&mut h, &media(102, 5, ""), &mut url), NOW);
        for i in [105, 106] {
            assert!(url.ends_with(&format!("/s{i}.ts")), "{url}");
            heard(&mut h, &mut url);
        }
        // Fallen behind: on with the oldest there is.
        assert_eq!(reads(&mut h, &media(110, 5, ""), &mut url), NOW);
        assert!(url.ends_with("/s110.ts"));
        for _ in 0..5 {
            heard(&mut h, &mut url);
        }
        // The station starts its numbers again.
        assert!(matches!(
            reads(&mut h, &media(1, 5, ""), &mut url),
            Ok(Next::Fetch { .. })
        ));
        assert_eq!(reads(&mut h, &media(1, 5, ""), &mut url), NOW);
        assert!(url.ends_with("/s3.ts"));
        // It never goes on.
        for _ in 0..3 {
            heard(&mut h, &mut url);
        }
        let last = (0..20)
            .map(|_| reads(&mut h, &media(1, 5, ""), &mut url))
            .find(|r| r.is_err());
        assert_eq!(last, Some(Err(HlsError::Stopped)));
    }

    // REQ: NET-1
    #[test]
    fn a_recording_plays_from_its_first_segment_to_its_last() {
        let (mut h, mut url) = hls("");
        let list = media(0, 10, "#EXT-X-ENDLIST\n");
        let mut played = Vec::new();
        for _ in 0..30 {
            let next = if url.as_str() == AT {
                reads(&mut h, &list, &mut url).unwrap()
            } else {
                played.push(url.rsplit_once('/').unwrap().1.to_string());
                heard(&mut h, &mut url)
            };
            if next == Next::End {
                break;
            }
        }
        assert_eq!(played, (0..10).map(|i| format!("s{i}.ts")).collect::<Vec<_>>());
    }

    // REQ: NET-1
    #[test]
    fn a_segment_goes_on_after_a_lost_connection_and_a_missing_one_is_passed_over() {
        let (mut h, mut url) = hls("");
        reads(&mut h, &media(0, 3, ""), &mut url).unwrap();
        // Plain AAC behind an ID3 tag of 3 bytes; the connection drops after "ab".
        let body = b"ID3\x04\0\0\0\0\0\x03tagabcdef";
        let mut out = [0; 32];
        assert_eq!(h.feed(&body[..15], &mut out, ""), Ok((15, 2)));
        h.begin();
        let (used, wrote) = h.feed(body, &mut out, "").unwrap();
        assert_eq!((used, &out[..wrote]), (body.len(), &b"cdef"[..]));
        h.finished(&mut url).unwrap();
        assert!(url.ends_with("/s1.ts"));
        assert_eq!(h.missed(&mut url), Ok(Next::Fetch { wait_ms: 500 }));
        assert!(url.ends_with("/s2.ts"));
        // And sound in a transport stream.
        let mut got = Vec::new();
        for part in super::super::ts::tests::segment(b"hello").chunks(50) {
            let (used, wrote) = h.feed(part, &mut out, "").unwrap();
            assert_eq!(used, part.len());
            got.extend_from_slice(&out[..wrote]);
        }
        assert_eq!(got, b"hello");
    }

    // REQ: NET-1
    #[test]
    fn what_cant_be_played_says_why() {
        for (list, why) in [
            ("#EXTINF\nx\n", HlsError::Playlist),
            ("#EXTM3U\n", HlsError::Playlist),
            (
                "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\nx\n",
                HlsError::Encrypted,
            ),
            ("#EXTM3U\n#EXT-X-MAP:URI=\"i.mp4\"\n#EXTINF:1,\nx\n", HlsError::Format),
        ] {
            let (mut h, mut url) = hls("");
            assert_eq!(reads(&mut h, list, &mut url), Err(why), "{list}");
        }
        let (mut h, mut url) = hls("");
        reads(&mut h, &media(0, 3, ""), &mut url).unwrap();
        assert_eq!(h.feed(b"\0\0\0\x18ftyp", &mut [0; 9], ""), Err(HlsError::Format));
        h.feed(&[SYNC; 188], &mut [0; 9], "").unwrap();
        assert_eq!(h.finished(&mut url), Err(HlsError::NoSound));
    }

    // REQ: NET-1
    #[test]
    fn relative_addresses_start_from_the_playlists() {
        let base = parse_url("https://a.example:8443/x/y/z.m3u8?q=/v").unwrap();
        for (text, want) in [
            ("s.ts", "https://a.example:8443/x/y/s.ts"),
            ("./d/s.ts?t=1", "https://a.example:8443/x/y/d/s.ts?t=1"),
            ("../s.ts", "https://a.example:8443/x/s.ts"),
            ("../../../s.ts", "https://a.example:8443/s.ts"),
            ("/s.ts", "https://a.example:8443/s.ts"),
            ("//b.example/s", "https://b.example/s"),
            ("http://c.example/s", "http://c.example/s"),
        ] {
            let mut out = [0; 99];
            let n = absolute(text, &base, &mut out).unwrap();
            assert_eq!(core::str::from_utf8(&out[..n]), Ok(want));
        }
    }
}

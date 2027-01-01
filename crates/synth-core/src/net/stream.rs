// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An MP3 stream over HTTP for the MP3 player (PLAN M8.23, REQ NET-1): the connection plan (the URL, redirects, one
//! reconnect after a drop, a file picked up again where it stopped), the response read in pieces of any size with
//! the ICY metadata of internet radio taken out, and the rule that decides when a player that ran dry plays again.
//! The firmware's Wi-Fi task moves the bytes (`Net`); this decides what they mean. No heap.
//!
//! The firmware's loop, per connection: [`NetStream::url`] → resolve and connect → [`NetStream::request`] → send →
//! read, [`NetStream::feed`] each piece (audio comes out) until it says [`Step::Redirect`] (connect again to the new
//! URL) or [`Step::Done`]; when the far end closes, [`NetStream::closed`]; when it drops or goes quiet,
//! [`NetStream::reconnect`] says whether to try once more.

use heapless::String;

use super::hls::{Hls, HlsError, Next};
use super::http::{self, HttpError, MAX_REDIRECTS, Response, Url, parse_url, resolve};
use super::icy::IcyDemux;
use crate::mp3::id3_len;

/// The longest URL kept (a redirect's target included).
pub const URL_MAX: usize = http::MAX_LOCATION;
/// Body bytes held between the HTTP parser and the ICY demuxer.
const STAGE: usize = 512;
/// Audio bytes a stream must have delivered since its last reconnect before it may reconnect again: two drops in a row
/// without music between them end it.
pub const RECONNECT_PROGRESS: u32 = 64 * 1024;
/// An ID3v2 tag with more than this left to come is jumped over with a new request from its end (`Range`) rather than
/// read and thrown away: a file's cover art can be a megabyte or more (seconds of a slow network before the music).
pub const SKIP_AHEAD: u32 = 16 * 1024;

/// Why a stream ended badly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamError {
    /// Not an `http://` or `https://` URL we can fetch, or a redirect to one.
    BadUrl,
    /// More than `MAX_REDIRECTS` redirects.
    TooManyRedirects,
    /// The server answered with this status (not 200 or 206, and not a redirect).
    Status(u16),
    /// The response broke the protocol.
    Http(HttpError),
    /// The connection dropped (or went quiet) before the end, and no reconnect is left.
    Lost,
    Hls(HlsError),
}

impl StreamError {
    /// A few words for the console and the menu.
    pub fn name(self) -> &'static str {
        match self {
            StreamError::BadUrl => "not an http:// or https:// address",
            StreamError::TooManyRedirects => "too many redirects",
            StreamError::Status(404) => "not found (404)",
            StreamError::Status(_) => "the server refused",
            StreamError::Http(_) => "garbled answer from the server",
            StreamError::Lost => "connection lost",
            StreamError::Hls(e) => e.name(),
        }
    }
}

/// What the caller does after [`NetStream::feed`] or [`NetStream::closed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Keep reading.
    More,
    /// Close the connection and connect to [`NetStream::url`] again (a redirect, its count checked).
    Redirect,
    /// The whole body has come: the stream has ended.
    Done,
    /// Close the connection and connect to the same URL again: the request asks for the file from past a big ID3 tag
    /// ([`NetStream::tag_skipped`] says how much it jumps).
    Reconnect,
    /// An HLS stream's next piece: after `wait_ms`, [`NetStream::request`] again for the new [`NetStream::url`], on
    /// this connection if it is the `same` server's and still open.
    Next { wait_ms: u32, same: bool },
}

/// What one [`NetStream::feed`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Input bytes used (the rest is for the next call).
    pub consumed: usize,
    /// Audio bytes written to the start of `out`.
    pub written: usize,
    pub step: Step,
}

/// One stream: the plan and the current response.
pub struct NetStream {
    url: String<URL_MAX>,
    icy: bool,
    redirects: u8,
    /// Reconnects made so far, and the audio bytes delivered at the last one.
    reconnects: u8,
    delivered_at_reconnect: u32,
    /// The resource's bytes asked for from (`Range`), and the offset of the next body byte of this response.
    from: u32,
    offset: u32,
    /// Body bytes passed on (the resource's offset up to which everything has been delivered, across reconnects).
    delivered: u32,
    /// The whole body's length, from the first response that said (`None`: a live stream, or not said).
    total: Option<u32>,
    resp: Response,
    head_taken: bool,
    demux: IcyDemux,
    stage: [u8; STAGE],
    stage_at: usize,
    stage_end: usize,
    title_changed: bool,
    audio: u64,
    /// The response has ICY metadata (internet radio): its bytes go through the demuxer, else through `tags`.
    radio: bool,
    tags: Id3Skip,
    /// Bytes of ID3 tags jumped over with `Range` ([`Step::Reconnect`]).
    jumped: u32,
    /// The body is an HLS playlist: its stream is fetched piece by piece.
    is_hls: bool,
    hls: Hls,
}

impl Default for NetStream {
    fn default() -> Self {
        Self::new()
    }
}

impl NetStream {
    /// Idle (no URL).
    pub const fn new() -> Self {
        NetStream {
            url: String::new(),
            icy: false,
            redirects: 0,
            reconnects: 0,
            delivered_at_reconnect: 0,
            from: 0,
            offset: 0,
            delivered: 0,
            total: None,
            resp: Response::new(),
            head_taken: false,
            demux: IcyDemux::new(None),
            stage: [0; STAGE],
            stage_at: 0,
            stage_end: 0,
            title_changed: false,
            audio: 0,
            radio: false,
            tags: Id3Skip::new(),
            jumped: 0,
            is_hls: false,
            hls: Hls::new(),
        }
    }

    /// Starts on `url` (`icy`: ask for ICY metadata, as for a radio station). Fails for a URL [`parse_url`] refuses.
    /// `#audio=N` at its end asks an HLS station for N bit/s (`Hls::start`).
    pub fn start(&mut self, url: &str, icy: bool) -> Result<(), StreamError> {
        let (url, fragment) = url.split_once('#').unwrap_or((url, ""));
        parse_url(url).map_err(|_| StreamError::BadUrl)?;
        self.hls.start(fragment);
        self.is_hls = false;
        self.url.clear();
        self.url.push_str(url).map_err(|_| StreamError::BadUrl)?;
        self.icy = icy;
        self.redirects = 0;
        self.reconnects = 0;
        self.delivered_at_reconnect = 0;
        self.from = 0;
        self.delivered = 0;
        self.total = None;
        self.audio = 0;
        self.demux = IcyDemux::new(None);
        self.title_changed = false;
        self.radio = false;
        self.tags = Id3Skip::new();
        self.jumped = 0;
        self.fresh_response();
        Ok(())
    }

    fn fresh_response(&mut self) {
        self.resp = Response::new();
        self.head_taken = false;
        self.offset = 0;
        self.stage_at = 0;
        self.stage_end = 0;
    }

    /// The URL to connect to now (the one started on, or where a redirect pointed).
    pub fn url(&self) -> Url<'_> {
        // Checked when it was stored.
        parse_url(&self.url).unwrap_or(Url {
            tls: false,
            host: "",
            port: 80,
            path: "/",
        })
    }

    /// The URL as text.
    pub fn url_text(&self) -> &str {
        &self.url
    }

    /// Writes the request for a new connection into `out` (its length; `None` if `out` is too small) and gets ready
    /// for its response: a file that dropped part way is asked for from where it stopped.
    pub fn request(&mut self, out: &mut [u8]) -> Option<usize> {
        self.fresh_response();
        self.from = if self.total.is_some() { self.delivered } else { 0 };
        if self.is_hls {
            self.hls.begin();
        }
        let keep = self.is_hls || self.url.contains(".m3u8");
        http::write_get_from(out, &self.url(), self.icy && !self.is_hls, self.from, keep)
    }

    /// The latest ICY title (empty until one came).
    pub fn title(&self) -> &str {
        self.demux.title()
    }

    /// The title changed since the last call.
    pub fn take_title_changed(&mut self) -> bool {
        core::mem::take(&mut self.title_changed)
    }

    /// A live stream (no length: internet radio) rather than a file.
    pub fn is_live(&self) -> bool {
        self.total.is_none()
    }

    /// Audio bytes passed on since `start`.
    pub fn audio_bytes(&self) -> u64 {
        self.audio
    }

    /// The whole body's length, once a response said.
    pub fn total(&self) -> Option<u32> {
        self.total
    }

    /// Bytes of ID3 tags (cover art) left out of the audio: jumped over with `Range` or read and dropped.
    pub fn tag_skipped(&self) -> u32 {
        self.jumped + self.tags.dropped
    }

    /// Reads `input` (bytes from the connection), writing audio to the start of `out`. Stops when the input is used
    /// up, `out` is full, or the step isn't [`Step::More`].
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Result<Progress, StreamError> {
        let (mut consumed, mut written) = (0, 0);
        loop {
            // Staged body bytes on to the demuxer first.
            while self.stage_at < self.stage_end && written < out.len() {
                let stage = self.stage.get(self.stage_at..self.stage_end).unwrap_or(&[]);
                let dst = out.get_mut(written..).unwrap_or(&mut []);
                let (used, wrote) = if self.is_hls {
                    self.hls.feed(stage, dst, &self.url).map_err(StreamError::Hls)?
                } else if self.radio {
                    let p = self.demux.feed(stage, dst);
                    self.title_changed |= p.title_changed;
                    (p.consumed, p.written)
                } else {
                    self.tags.feed(stage, dst)
                };
                self.stage_at += used;
                written += wrote;
                self.audio += wrote as u64;
                if self.tags.left > SKIP_AHEAD && !self.is_hls && !self.radio && self.total.is_some() {
                    // A big tag: ask again from its end. Body bytes already here are inside the tag.
                    let end = self.tags.pos.saturating_add(self.tags.left);
                    self.jumped += self.tags.left;
                    self.tags.jump();
                    self.delivered = self.delivered.max(end);
                    self.stage_at = self.stage_end;
                    return Ok(Progress {
                        consumed,
                        written,
                        step: Step::Reconnect,
                    });
                }
                if used == 0 && wrote == 0 {
                    break;
                }
            }
            if self.stage_at < self.stage_end {
                return Ok(Progress {
                    consumed,
                    written,
                    step: Step::More,
                });
            }
            if self.resp.is_done() {
                let step = self.body_done(true)?;
                return Ok(Progress {
                    consumed,
                    written,
                    step,
                });
            }
            let rest = input.get(consumed..).unwrap_or(&[]);
            if rest.is_empty() {
                return Ok(Progress {
                    consumed,
                    written,
                    step: Step::More,
                });
            }
            let p = self.resp.feed(rest, &mut self.stage).map_err(StreamError::Http)?;
            consumed += p.consumed;
            if !self.head_taken && self.resp.head().is_some() {
                self.head_taken = true;
                if let Some(step) = self.take_head()? {
                    return Ok(Progress {
                        consumed,
                        written,
                        step,
                    });
                }
            }
            // Body bytes the resource had delivered already (a restart answered with 200) are dropped.
            let fresh = p.written.min(self.stage.len());
            let dup = if self.total.is_some() {
                self.delivered.saturating_sub(self.offset).min(fresh as u32) as usize
            } else {
                0
            };
            self.offset += fresh as u32;
            self.delivered += (fresh - dup) as u32;
            self.stage_at = dup;
            self.stage_end = fresh;
            // No sound starts with `#`: a playlist.
            if self.offset == fresh as u32 && self.stage[0] == b'#' && fresh > 0 && !self.radio && !self.is_hls {
                self.is_hls = true;
                self.total = None;
                self.hls.begin();
            }
            if p.consumed == 0 && p.written == 0 && !self.resp.is_done() {
                return Ok(Progress {
                    consumed,
                    written,
                    step: Step::More,
                });
            }
        }
    }

    /// The head of a response has been read: `Some(step)` to stop here (a redirect), `None` to go on with the body.
    fn take_head(&mut self) -> Result<Option<Step>, StreamError> {
        let Some(head) = self.resp.head() else {
            return Ok(None);
        };
        if head.is_redirect() {
            if self.redirects >= MAX_REDIRECTS {
                return Err(StreamError::TooManyRedirects);
            }
            let mut to = [0u8; URL_MAX];
            let n = resolve(&head.location, &self.url(), &mut to).map_err(|_| StreamError::BadUrl)?;
            let text = core::str::from_utf8(to.get(..n).unwrap_or(&[])).map_err(|_| StreamError::BadUrl)?;
            self.url.clear();
            self.url.push_str(text).map_err(|_| StreamError::BadUrl)?;
            self.redirects += 1;
            return Ok(Some(Step::Redirect));
        }
        match head.status {
            206 if self.from > 0 => self.offset = self.from,
            200 | 206 => {
                self.offset = 0;
                if self.total.is_none() && !head.chunked && !self.is_hls {
                    self.total = head.content_length;
                }
            }
            403 | 404 | 410 if self.is_hls => {
                let next = self.hls.missed(&mut self.url).map_err(StreamError::Hls)?;
                return Ok(Some(self.after(next, None)));
            }
            s => return Err(StreamError::Status(s)),
        }
        // A new response's metadata interval (a reconnected radio stream starts its own count).
        let metaint = if self.icy { head.icy_metaint } else { None };
        self.radio = metaint.is_some();
        self.demux = IcyDemux::new(metaint);
        Ok(None)
    }

    /// The body is complete (`open`: the connection may take another request).
    fn body_done(&mut self, open: bool) -> Result<Step, StreamError> {
        if !self.is_hls {
            return Ok(Step::Done);
        }
        let before = self.url.clone();
        let next = self.hls.finished(&mut self.url).map_err(StreamError::Hls)?;
        Ok(self.after(next, open.then_some(before.as_str())))
    }

    /// `next` as a step; `before`: the address the open connection was for.
    fn after(&mut self, next: Next, before: Option<&str>) -> Step {
        self.redirects = 0;
        match next {
            Next::End => Step::Done,
            Next::Fetch { wait_ms } => {
                let server = |u: &str| parse_url(u).map(|u| (u.tls, u.port, u.host.len())).ok();
                let host = |u: &str| parse_url(u).ok().and_then(|p| String::<URL_MAX>::try_from(p.host).ok());
                let same = before.is_some_and(|b| server(b) == server(&self.url) && host(b) == host(&self.url));
                Step::Next { wait_ms, same }
            }
        }
    }

    /// The far end closed the connection after everything it sent was fed: [`Step::Done`] if the body is complete,
    /// else [`StreamError::Lost`] (call [`NetStream::reconnect`]). A live stream never completes. Of an HLS stream only
    /// a piece is complete ([`Step::Next`]).
    pub fn closed(&mut self) -> Result<Step, StreamError> {
        if self.resp.is_done() || (self.is_hls && self.resp.finish().is_ok()) {
            return self.body_done(false);
        }
        match self.total {
            Some(t) if self.delivered >= t => Ok(Step::Done),
            _ => Err(StreamError::Lost),
        }
    }

    /// The connection dropped or went quiet: `true` if one more try is allowed (none made yet, or the last one was
    /// followed by [`RECONNECT_PROGRESS`] bytes of audio); then call [`NetStream::request`] on a new connection.
    pub fn reconnect(&mut self) -> bool {
        let progressed = self.delivered.wrapping_sub(self.delivered_at_reconnect) >= RECONNECT_PROGRESS;
        if self.reconnects > 0 && !progressed {
            return false;
        }
        self.reconnects = self.reconnects.saturating_add(1);
        self.delivered_at_reconnect = self.delivered;
        true
    }
}

/// Takes ID3v2 tags (title, cover art) out of the start of a file's bytes, so the MP3 player's window starts at the
/// first frame: a tag bigger than the window would leave it no frame to find. Passes everything else through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Id3Skip {
    /// A possible tag header being collected (the first bytes, or those right after a tag).
    head: [u8; 10],
    got: u8,
    /// Held header bytes still to be passed on (it was no tag): from `flush` to `got`.
    flush: u8,
    /// Bytes of the tag still to drop.
    left: u32,
    /// Input bytes seen (the file's offset, for a jump past the tag), and those dropped.
    pos: u32,
    dropped: u32,
    /// No more tags can come: everything passes.
    pass: bool,
}

impl Id3Skip {
    pub(super) const fn new() -> Self {
        Id3Skip {
            head: [0; 10],
            got: 0,
            flush: 0,
            left: 0,
            pos: 0,
            dropped: 0,
            pass: false,
        }
    }

    /// The rest of the tag is jumped over: the input next starts at its end (a tag may follow).
    fn jump(&mut self) {
        self.pos = self.pos.saturating_add(self.left);
        self.left = 0;
    }

    /// `input` on to `out` without tags: (input used, bytes written).
    pub(super) fn feed(&mut self, input: &[u8], out: &mut [u8]) -> (usize, usize) {
        let (mut used, mut wrote) = (0, 0);
        loop {
            if self.flush < self.got {
                let held = self
                    .head
                    .get(usize::from(self.flush)..usize::from(self.got))
                    .unwrap_or(&[]);
                let n = held.len().min(out.len() - wrote);
                if let (Some(d), Some(s)) = (out.get_mut(wrote..wrote + n), held.get(..n)) {
                    d.copy_from_slice(s);
                }
                wrote += n;
                self.flush += n as u8;
                if self.flush < self.got {
                    return (used, wrote);
                }
                self.pass = true;
            }
            let rest = input.get(used..).unwrap_or(&[]);
            if rest.is_empty() {
                return (used, wrote);
            }
            if self.pass {
                let n = rest.len().min(out.len() - wrote);
                if let (Some(d), Some(s)) = (out.get_mut(wrote..wrote + n), rest.get(..n)) {
                    d.copy_from_slice(s);
                }
                self.pos = self.pos.saturating_add(n as u32);
                return (used + n, wrote + n);
            }
            if self.left > 0 {
                let n = rest.len().min(self.left as usize);
                self.left -= n as u32;
                self.dropped = self.dropped.saturating_add(n as u32);
                self.pos = self.pos.saturating_add(n as u32);
                used += n;
                continue;
            }
            // Collecting a header: "ID3" and 7 more bytes, or the first byte that shows it isn't one.
            let b = rest.first().copied().unwrap_or(0);
            let at = usize::from(self.got);
            if let Some(h) = self.head.get_mut(at) {
                *h = b;
            }
            self.got += 1;
            self.pos = self.pos.saturating_add(1);
            used += 1;
            let maybe = at >= 3 || b == b"ID3".get(at).copied().unwrap_or(0);
            if !maybe {
                self.flush = 0;
            } else if self.got == 10 {
                let len = id3_len(&self.head);
                if len == 0 {
                    self.flush = 0;
                } else {
                    self.left = (len - 10) as u32;
                    self.dropped = self.dropped.saturating_add(10);
                    self.got = 0;
                    self.flush = 0;
                }
            } else {
                // `flush == got` would mean "nothing held": keep it behind while collecting.
                self.flush = self.got;
            }
        }
    }
}

/// When a stream that ran dry plays again (the firmware's MP3 player, each block): it waits until `resume_at`
/// bytes are buffered ahead of the decoder (or the input has ended), so a slow network gives a few longer gaps rather
/// than many short ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rebuffer {
    resume_at: usize,
    waiting: bool,
    starved: u32,
    /// Times playback ran dry after it had started.
    pub stalls: u32,
}

impl Rebuffer {
    /// Waiting for `resume_at` bytes before the first sound.
    pub const fn new(resume_at: usize) -> Self {
        Rebuffer {
            resume_at,
            waiting: true,
            starved: 0,
            stalls: 0,
        }
    }

    /// One block: `buffered` bytes ahead of the decoder, `ended` (no more input will come), and the decoder's count
    /// of frames it found too little input for. `true`: render the block; `false`: play silence and wait.
    pub fn play(&mut self, buffered: usize, ended: bool, starved: u32) -> bool {
        if starved != self.starved {
            self.starved = starved;
            if !self.waiting && !ended {
                self.waiting = true;
                self.stalls += 1;
            }
        }
        if self.waiting && (buffered >= self.resume_at || ended) {
            self.waiting = false;
        }
        !self.waiting
    }

    /// Waiting for input now.
    pub fn waiting(&self) -> bool {
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// Feeds `parts` through `s` with an `out` of `out_len`: the audio, and the step that stopped it.
    fn run(s: &mut NetStream, parts: &[&[u8]], out_len: usize) -> (Vec<u8>, Result<Step, StreamError>) {
        let mut audio = Vec::new();
        let mut out = vec![0u8; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..100_000 {
                match s.feed(rest, &mut out) {
                    Ok(p) => {
                        audio.extend_from_slice(&out[..p.written]);
                        rest = &rest[p.consumed..];
                        if p.step != Step::More {
                            return (audio, Ok(p.step));
                        }
                        if rest.is_empty() && p.written == 0 {
                            break;
                        }
                    }
                    Err(e) => return (audio, Err(e)),
                }
            }
        }
        (audio, Ok(Step::More))
    }

    fn request(s: &mut NetStream) -> std::string::String {
        let mut buf = [0u8; 512];
        let n = s.request(&mut buf).unwrap();
        std::string::String::from_utf8(buf[..n].to_vec()).unwrap()
    }

    fn started(url: &str, icy: bool) -> NetStream {
        let mut s = NetStream::new();
        s.start(url, icy).unwrap();
        s
    }

    /// An ICY body: `metaint` audio bytes, then a metadata block with `title`, repeated over `audio`.
    fn icy_body(audio: &[u8], metaint: usize, title: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in audio.chunks(metaint) {
            out.extend_from_slice(chunk);
            if chunk.len() == metaint {
                let meta = format!("StreamTitle='{title}';");
                let blocks = meta.len().div_ceil(16);
                out.push(blocks as u8);
                let mut m = meta.into_bytes();
                m.resize(blocks * 16, 0);
                out.extend_from_slice(&m);
            }
        }
        out
    }

    // REQ: NET-1
    #[test]
    fn a_file_by_length_comes_out_whole_and_says_done() {
        let mut s = started("http://192.168.1.10:8200/MediaItems/22.mp3", false);
        let req = request(&mut s);
        assert!(req.starts_with("GET /MediaItems/22.mp3 HTTP/1.1\r\nHost: 192.168.1.10:8200\r\n"));
        assert!(!req.contains("Range") && !req.contains("Icy-MetaData"));
        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nContent-Type: audio/mpeg\r\n\r\n0123456789";
        // Byte by byte, through a 3-byte out.
        let parts: Vec<&[u8]> = resp.chunks(1).collect();
        let (audio, step) = run(&mut s, &parts, 3);
        assert_eq!(audio, b"0123456789");
        assert_eq!(step, Ok(Step::Done));
        assert_eq!(s.total(), Some(10));
        assert!(!s.is_live());
        assert_eq!(s.closed(), Ok(Step::Done));
    }

    // REQ: NET-1
    #[test]
    fn an_hls_station_is_fetched_piece_by_piece() {
        let mut s = started("http://a.example/r.m3u8#audio=128000", true);
        let reply = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let next = |s: &mut NetStream, text: &str| {
            let parts: Vec<&[u8]> = text.as_bytes().chunks(3).collect();
            run(s, &parts, 5)
        };
        let req = request(&mut s);
        assert!(
            req.starts_with("GET /r.m3u8 HTTP/1.1\r\n") && req.contains("keep-alive"),
            "{req}"
        );
        let list = reply("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9\nhttp://b.example/r-audio=96000.m3u8\n");
        let moved = Ok(Step::Next {
            wait_ms: 0,
            same: false,
        });
        assert_eq!(next(&mut s, &list), (vec![], moved));
        assert!(request(&mut s).starts_with("GET /r-audio=128000.m3u8 HTTP/1.1\r\nHost: b.example\r\n"));
        assert!(s.is_live());
        let list = reply("#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\n1.aac\n#EXTINF:4,\n2.aac\n#EXTINF:4,\n3.aac\n");
        let kept = Ok(Step::Next { wait_ms: 0, same: true });
        assert_eq!(next(&mut s, &list), (vec![], kept));
        assert!(request(&mut s).starts_with("GET /1.aac "));
        assert_eq!(next(&mut s, &reply("one")), (b"one".to_vec(), kept));
        // Dropped in the middle: asked for again, and what came before isn't repeated.
        assert!(request(&mut s).starts_with("GET /2.aac "));
        let whole = reply("segment two");
        assert_eq!(next(&mut s, &whole[..whole.len() - 4]).0, b"segment");
        assert_eq!(s.closed(), Err(StreamError::Lost));
        assert!(s.reconnect());
        assert!(request(&mut s).starts_with("GET /2.aac "));
        assert_eq!(next(&mut s, &whole), (b" two".to_vec(), kept));
        // One that is gone is passed over; then the playlist again.
        let _ = request(&mut s);
        let (_, step) = next(&mut s, "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\nno");
        assert_eq!(
            step,
            Ok(Step::Next {
                wait_ms: 500,
                same: false
            })
        );
        assert!(request(&mut s).starts_with("GET /r-audio=128000.m3u8 "));
        // A body up to the close is complete too.
        let (_, step) = next(
            &mut s,
            "HTTP/1.1 200 OK\r\n\r\n#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-ENDLIST",
        );
        assert_eq!((step, s.closed()), (Ok(Step::More), Ok(Step::Done)));
        assert_eq!(s.audio_bytes(), 14);
    }

    // REQ: NET-1
    #[test]
    fn redirects_are_followed_up_to_three_then_refused() {
        let mut s = started("http://radio.example.com/stream", true);
        let _ = request(&mut s);
        let (_, step) = run(
            &mut s,
            &[b"HTTP/1.1 302 Found\r\nLocation: /live.mp3\r\nContent-Length: 0\r\n\r\n"],
            64,
        );
        assert_eq!(step, Ok(Step::Redirect));
        assert_eq!(s.url_text(), "http://radio.example.com/live.mp3");
        let _ = request(&mut s);
        let (_, step) = run(
            &mut s,
            &[b"HTTP/1.1 301 Moved\r\nLocation: http://ice.example.net:8000/a\r\n\r\n"],
            64,
        );
        assert_eq!(step, Ok(Step::Redirect));
        assert_eq!(s.url().host, "ice.example.net");
        assert_eq!(s.url().port, 8000);
        let _ = request(&mut s);
        let (_, step) = run(&mut s, &[b"HTTP/1.1 307 Temp\r\nLocation: /b\r\n\r\n"], 64);
        assert_eq!(step, Ok(Step::Redirect));
        let _ = request(&mut s);
        let (_, step) = run(&mut s, &[b"HTTP/1.1 302 Found\r\nLocation: /c\r\n\r\n"], 64);
        assert_eq!(step, Err(StreamError::TooManyRedirects));
    }

    // REQ: NET-1
    #[test]
    fn a_redirect_to_https_is_followed_and_error_statuses_fail() {
        let mut s = started("http://a.example/x", false);
        let _ = request(&mut s);
        let (_, step) = run(
            &mut s,
            &[b"HTTP/1.1 301 Moved\r\nLocation: https://a.example/x\r\n\r\n"],
            64,
        );
        assert_eq!(step, Ok(Step::Redirect));
        assert_eq!((s.url().tls, s.url().port), (true, 443));
        let mut s = started("http://a.example/x", false);
        let _ = request(&mut s);
        let (audio, step) = run(&mut s, &[b"HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nno!"], 64);
        assert_eq!(step, Err(StreamError::Status(404)));
        assert!(audio.is_empty());
        assert_eq!(
            NetStream::new().start("ftp://a.example/x", false),
            Err(StreamError::BadUrl)
        );
    }

    // REQ: NET-1
    #[test]
    fn icy_metadata_is_taken_out_and_the_title_kept() {
        let mut s = started("http://ice1.somafm.com/groovesalad-128-mp3", true);
        let req = request(&mut s);
        assert!(req.contains("Icy-MetaData: 1\r\n"));
        let audio: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let mut resp = b"ICY 200 OK\r\nicy-metaint: 100\r\ncontent-type: audio/mpeg\r\n\r\n".to_vec();
        resp.extend(icy_body(&audio, 100, "Boards of Canada - Roygbiv"));
        // In 7-byte pieces through a 13-byte out.
        let parts: Vec<&[u8]> = resp.chunks(7).collect();
        let (got, step) = run(&mut s, &parts, 13);
        assert_eq!(got, audio);
        assert_eq!(step, Ok(Step::More));
        assert_eq!(s.title(), "Boards of Canada - Roygbiv");
        assert!(s.take_title_changed());
        assert!(!s.take_title_changed());
        assert!(s.is_live());
        assert_eq!(s.audio_bytes(), 1000);
    }

    // REQ: NET-1
    #[test]
    fn without_icy_asked_the_metadata_header_is_ignored() {
        let mut s = started("http://a.example/x", false);
        let _ = request(&mut s);
        let (got, _) = run(&mut s, &[b"HTTP/1.0 200 OK\r\nicy-metaint: 2\r\n\r\nabcdef"], 64);
        assert_eq!(got, b"abcdef");
    }

    // REQ: NET-1
    #[test]
    fn a_dropped_file_resumes_with_range_and_a_200_answer_skips_what_came() {
        let mut s = started("http://nas:8200/a.mp3", false);
        let _ = request(&mut s);
        let (got, step) = run(&mut s, &[b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123"], 64);
        assert_eq!((got.as_slice(), step), (&b"0123"[..], Ok(Step::More)));
        assert_eq!(s.closed(), Err(StreamError::Lost));
        assert!(s.reconnect());
        let req = request(&mut s);
        assert!(req.contains("Range: bytes=4-\r\n"), "{req}");
        // A server that honours it.
        let (got, step) = run(
            &mut s,
            &[b"HTTP/1.1 206 Partial\r\nContent-Range: bytes 4-9/10\r\nContent-Length: 6\r\n\r\n456789"],
            64,
        );
        assert_eq!((got.as_slice(), step), (&b"456789"[..], Ok(Step::Done)));

        // One that doesn't: the first 4 bytes again are dropped.
        let mut s = started("http://nas:8200/a.mp3", false);
        let _ = request(&mut s);
        let _ = run(&mut s, &[b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123"], 64);
        assert!(s.reconnect());
        let _ = request(&mut s);
        let (got, step) = run(&mut s, &[b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789"], 3);
        assert_eq!((got.as_slice(), step), (&b"456789"[..], Ok(Step::Done)));
    }

    // REQ: NET-1
    #[test]
    fn a_live_stream_reconnects_once_then_only_after_more_music() {
        let mut s = started("http://radio/x", true);
        let _ = request(&mut s);
        let _ = run(&mut s, &[b"ICY 200 OK\r\n\r\nabc"], 64);
        assert!(s.is_live());
        assert_eq!(s.closed(), Err(StreamError::Lost));
        assert!(s.reconnect(), "the first drop reconnects");
        let req = request(&mut s);
        assert!(!req.contains("Range"), "a live stream starts again: {req}");
        let _ = run(&mut s, &[b"ICY 200 OK\r\n\r\nde"], 64);
        assert!(!s.reconnect(), "a second drop with no music between ends it");
        // With enough music after the reconnect, another is allowed.
        let mut s = started("http://radio/x", true);
        let _ = request(&mut s);
        assert!(s.reconnect());
        let _ = request(&mut s);
        let mut resp = b"ICY 200 OK\r\n\r\n".to_vec();
        resp.extend(std::iter::repeat_n(7u8, 2 * RECONNECT_PROGRESS as usize + 10));
        let (got, _) = run(&mut s, &[&resp], 4096);
        assert_eq!(got.len(), 2 * RECONNECT_PROGRESS as usize + 10);
        assert!(s.reconnect());
    }

    // REQ: NET-1
    #[test]
    fn a_chunked_file_is_done_at_its_last_chunk() {
        let mut s = started("http://a/x", false);
        let _ = request(&mut s);
        let (got, step) = run(
            &mut s,
            &[b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"],
            2,
        );
        assert_eq!((got.as_slice(), step), (&b"abcde"[..], Ok(Step::Done)));
        assert_eq!(s.closed(), Ok(Step::Done));
    }

    // REQ: NET-1
    #[test]
    fn garbage_from_the_server_is_an_error_not_a_panic() {
        for junk in [
            &b"\x00\xff\xfe garbage\n\n"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n",
        ] {
            let mut s = started("http://a/x", true);
            let _ = request(&mut s);
            let (_, step) = run(&mut s, &[junk], 8);
            assert!(matches!(step, Err(StreamError::Http(_))), "{step:?}");
        }
    }

    /// An ID3v2.3 tag header for a tag of `size` bytes after it (the size in four 7-bit bytes).
    fn id3_header(size: u32) -> Vec<u8> {
        let mut h = b"ID3\x03\x00\x00".to_vec();
        h.extend([21, 14, 7, 0].map(|shift| ((size >> shift) & 0x7F) as u8));
        h
    }

    fn file_response(body: &[u8]) -> Vec<u8> {
        let mut r = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        r.extend_from_slice(body);
        r
    }

    // REQ: NET-1
    #[test]
    fn id3_tags_at_a_files_start_are_taken_out_in_pieces_of_any_size() {
        let audio: Vec<u8> = [0xFF, 0xFB, 0x90, 0x64].iter().copied().cycle().take(2000).collect();
        // Two small tags in a row (a v2.3 and a v2.4 one), then the frames.
        let mut body = id3_header(300);
        body.extend(std::iter::repeat_n(0xAAu8, 300));
        body.extend(b"ID3\x04\x00\x00\x00\x00\x00\x05");
        body.extend(b"12345");
        body.extend(&audio);
        let resp = file_response(&body);
        for (piece, out_len) in [(1, 3), (7, 13), (4096, 4096)] {
            let mut s = started("http://192.168.1.10:8200/MediaItems/1.mp3", true);
            let _ = request(&mut s);
            let parts: Vec<&[u8]> = resp.chunks(piece).collect();
            let (got, step) = run(&mut s, &parts, out_len);
            assert_eq!(step, Ok(Step::Done), "pieces of {piece}");
            assert!(
                got == audio,
                "pieces of {piece}: {} bytes, starting {:02x?}",
                got.len(),
                &got[..8.min(got.len())]
            );
            assert_eq!(s.tag_skipped(), 310 + 15);
            assert_eq!(s.closed(), Ok(Step::Done));
        }
        // Not a tag: "ID" then something else, or a size byte with its top bit set, passes through whole.
        for body in [
            &b"IDx0123456789"[..],
            b"ID3\x03\x00\x00\x80\x00\x00\x05abc",
            b"I",
            b"ID3",
        ] {
            let mut s = started("http://a/x", false);
            let _ = request(&mut s);
            let resp = file_response(body);
            let parts: Vec<&[u8]> = resp.chunks(1).collect();
            let (got, _) = run(&mut s, &parts, 2);
            if body.len() >= 10 {
                assert_eq!(got, body);
            }
            assert_eq!(s.tag_skipped(), 0);
        }
    }

    // REQ: NET-1
    #[test]
    fn a_big_tag_is_jumped_over_with_range() {
        // The header of a server's 320 kbps MP3 with 854 KB of cover art (11 482 339 bytes in all).
        let header = b"ID3\x03\x00\x00\x00\x35\x2f\x1e";
        let tag = crate::mp3::id3_len(header);
        assert_eq!(tag, 874_408);
        let total = 11_482_339;
        let mut s = started("http://192.168.1.10:8200/MediaItems/7.mp3", true);
        let _ = request(&mut s);
        let mut resp =
            format!("HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {total}\r\n\r\n").into_bytes();
        resp.extend_from_slice(header);
        resp.extend(std::iter::repeat_n(0x55u8, 3000));
        let (got, step) = run(&mut s, &[&resp], 4096);
        assert_eq!(step, Ok(Step::Reconnect));
        assert!(got.is_empty());
        assert_eq!(s.tag_skipped(), tag as u32, "jumped + dropped");
        let req = request(&mut s);
        assert!(req.contains(&format!("Range: bytes={tag}-\r\n")), "{req}");
        let mut resp = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {tag}-{}/{total}\r\nContent-Length: {}\r\n\r\n",
            total - 1,
            total - tag
        )
        .into_bytes();
        resp.extend_from_slice(b"\xff\xfb\x90\x64more");
        let (got, step) = run(&mut s, &[&resp], 4096);
        assert_eq!((got.as_slice(), step), (&b"\xff\xfb\x90\x64more"[..], Ok(Step::More)));

        // A server that ignores Range sends it all again: the tag is dropped as it comes.
        let mut body = id3_header(SKIP_AHEAD + 5000);
        body.extend(std::iter::repeat_n(0x55u8, SKIP_AHEAD as usize + 5000));
        body.extend(b"\xff\xfb\x90\x64");
        let resp = file_response(&body);
        let mut s = started("http://a/x", false);
        let _ = request(&mut s);
        let (got, step) = run(&mut s, &[&resp], 512);
        assert_eq!(step, Ok(Step::Reconnect));
        assert!(got.is_empty());
        let _ = request(&mut s);
        let (got, step) = run(&mut s, &[&resp], 512);
        assert_eq!((got.as_slice(), step), (&b"\xff\xfb\x90\x64"[..], Ok(Step::Done)));
    }

    // REQ: NET-1
    #[test]
    fn a_radio_streams_bytes_are_not_searched_for_tags() {
        let audio = b"ID3\x03\x00\x00\x00\x00\x00\x05abcdefgh".repeat(10);
        let mut resp = b"ICY 200 OK\r\nicy-metaint: 16\r\n\r\n".to_vec();
        resp.extend(icy_body(&audio, 16, "x"));
        let mut s = started("http://radio/x", true);
        let _ = request(&mut s);
        let (got, _) = run(&mut s, &[&resp], 64);
        assert_eq!(got, audio);
    }

    // REQ: NET-1
    #[test]
    fn an_mp3_with_cover_art_bigger_than_the_window_starts_playing() {
        use crate::mp3::{Decoder, MAX_SAMPLES_PER_FRAME, Mp3Player};
        const MARCH: &[u8] = include_bytes!("../../testdata/washington_post.mp3");
        let frames = &MARCH[crate::mp3::id3_len(MARCH)..];
        // 100 KB of "cover art" (bytes a JPEG might hold, sync-like 0xFF included), a chunked answer so it can't be
        // jumped over: it must be read and dropped.
        let art = 100 * 1024;
        let mut body = id3_header(art as u32);
        body.extend((0..art).map(|i| if i % 97 == 0 { 0xFF } else { (i % 251) as u8 }));
        body.extend_from_slice(frames);
        let mut resp = b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for c in body.chunks(4000) {
            resp.extend(format!("{:x}\r\n", c.len()).into_bytes());
            resp.extend_from_slice(c);
            resp.extend(b"\r\n");
        }
        resp.extend(b"0\r\n\r\n");
        let mut s = started("http://192.168.1.10:8200/MediaItems/3.mp3", true);
        let _ = request(&mut s);
        let parts: Vec<&[u8]> = resp.chunks(1536).collect();
        let (got, step) = run(&mut s, &parts, 4096);
        assert_eq!(step, Ok(Step::Done));
        assert_eq!(got.len(), frames.len());
        // The firmware's start: the window filled to 32 KB, then the player looks for a frame.
        let mut window = vec![0u8; 64 * 1024];
        window[..32 * 1024].copy_from_slice(&got[..32 * 1024]);
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let p = Mp3Player::streaming(&mut window, 32 * 1024, false, &mut dec, &mut pcm);
        assert!(p.is_some_and(|p| p.rate > 0 && p.skipped == 0));
    }

    // REQ: NET-1
    #[test]
    fn rebuffer_waits_for_its_level_after_a_stall_and_counts_stalls() {
        let mut r = Rebuffer::new(40_000);
        assert!(!r.play(10_000, false, 0), "silent until the first 40 KB");
        assert!(r.play(40_000, false, 0));
        assert!(r.play(20_000, false, 0), "plays down to the decoder's own limit");
        // The decoder ran low: silence until 40 KB again, not at the first few bytes.
        assert!(!r.play(15_000, false, 1));
        assert_eq!(r.stalls, 1);
        assert!(!r.play(30_000, false, 1));
        assert!(r.play(41_000, false, 1));
        // At the end of the input it plays out what is left.
        assert!(!r.play(1_000, false, 2));
        assert!(r.play(1_000, true, 2));
        assert_eq!(r.stalls, 2);
        // Running low at the very end isn't a stall.
        assert!(r.play(0, true, 3));
        assert_eq!(r.stalls, 2);
    }
}

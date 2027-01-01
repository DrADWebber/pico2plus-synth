// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! ICY metadata of internet radio streams (SHOUTcast/Icecast, PLAN M8.23, REQ NET-1). A client that sends
//! `Icy-MetaData: 1` gets `icy-metaint: N` in the response head; the body is then N audio bytes, one length byte L,
//! L × 16 metadata bytes, N audio bytes, and so on. `IcyDemux` takes the body in pieces of any size, passes the audio
//! bytes on and keeps the latest `StreamTitle`. No heap: one metadata block is kept in a fixed buffer.

use heapless::String;

/// The longest title kept, in bytes of UTF-8.
pub const TITLE_MAX: usize = 128;
/// The bytes of one metadata block kept for reading its title; the rest of a longer block is skipped.
pub const META_KEEP: usize = 512;
/// What starts the title in a metadata block.
const TITLE_KEY: &[u8] = b"StreamTitle='";

/// What one `feed` call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Input bytes used; the rest is for the next call.
    pub consumed: usize,
    /// Audio bytes written to the start of `out`.
    pub written: usize,
    /// A metadata block ended in this call with a `StreamTitle` different from the title before it.
    pub title_changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// `left` audio bytes before the next length byte.
    Audio,
    /// The length byte.
    Length,
    /// `left` metadata bytes of the current block.
    Meta,
}

/// Splits an ICY stream into audio and titles.
pub struct IcyDemux {
    metaint: u32,
    state: State,
    left: u32,
    meta: [u8; META_KEEP],
    meta_len: usize,
    title: String<TITLE_MAX>,
}

impl IcyDemux {
    /// `metaint` is the response's `Head::icy_metaint`: `None` or `Some(0)` means the stream has no metadata and
    /// every byte is audio.
    pub const fn new(metaint: Option<u32>) -> Self {
        let metaint = match metaint {
            Some(n) => n,
            None => 0,
        };
        IcyDemux {
            metaint,
            state: State::Audio,
            left: metaint,
            meta: [0; META_KEEP],
            meta_len: 0,
            title: String::new(),
        }
    }

    /// The latest title (empty until a block with a `StreamTitle` has been read).
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Copies the audio bytes of `input` into `out` and reads the metadata blocks between them. Stops when the input
    /// is used up, or when the next byte is audio and `out` is full. Metadata is consumed even when `out` is full.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Progress {
        let mut title_changed = false;
        if self.metaint == 0 {
            let n = input.len().min(out.len());
            out[..n].copy_from_slice(&input[..n]);
            return Progress {
                consumed: n,
                written: n,
                title_changed,
            };
        }
        let (mut i, mut w) = (0, 0);
        while i < input.len() {
            match self.state {
                State::Audio => {
                    if w == out.len() {
                        break;
                    }
                    let n = (self.left as usize).min(input.len() - i).min(out.len() - w);
                    out[w..w + n].copy_from_slice(&input[i..i + n]);
                    i += n;
                    w += n;
                    self.left -= n as u32;
                    if self.left == 0 {
                        self.state = State::Length;
                    }
                }
                State::Length => {
                    let blocks = u32::from(input[i]);
                    i += 1;
                    if blocks == 0 {
                        self.left = self.metaint;
                        self.state = State::Audio;
                    } else {
                        self.left = blocks * 16;
                        self.meta_len = 0;
                        self.state = State::Meta;
                    }
                }
                State::Meta => {
                    let n = (self.left as usize).min(input.len() - i);
                    let keep = n.min(META_KEEP - self.meta_len);
                    self.meta[self.meta_len..self.meta_len + keep].copy_from_slice(&input[i..i + keep]);
                    self.meta_len += keep;
                    i += n;
                    self.left -= n as u32;
                    if self.left == 0 {
                        if let Some(t) = parse_title(&self.meta[..self.meta_len])
                            && t != self.title
                        {
                            self.title = t;
                            title_changed = true;
                        }
                        self.left = self.metaint;
                        self.state = State::Audio;
                    }
                }
            }
        }
        Progress {
            consumed: i,
            written: w,
            title_changed,
        }
    }
}

/// The `StreamTitle` of one metadata block, or `None` if it has none. The block ends at its first NUL (the
/// padding). The title starts after `StreamTitle='` and ends at the first `';` after that (titles contain quotes:
/// `'Guns N' Roses - Don't Cry'`); without a `';`, at the block's end, less one final `'`. Valid UTF-8 is kept as it
/// is; anything else is read as Latin-1 (ISO-8859-1, what old SHOUTcast servers send). Control characters (below
/// 0x20, and 0x7F) become spaces. Longer than `TITLE_MAX` bytes: cut before the first character that doesn't fit.
pub fn parse_title(block: &[u8]) -> Option<String<TITLE_MAX>> {
    let text = block.split(|&b| b == 0).next().unwrap_or(block);
    let start = find(text, TITLE_KEY)? + TITLE_KEY.len();
    let rest = &text[start..];
    let value = match find(rest, b"';") {
        Some(end) => &rest[..end],
        None => rest.strip_suffix(b"'").unwrap_or(rest),
    };
    let mut title = String::new();
    match core::str::from_utf8(value) {
        Ok(s) => push_chars(&mut title, s.chars()),
        Err(_) => push_chars(&mut title, value.iter().map(|&b| char::from(b))),
    }
    Some(title)
}

fn push_chars(title: &mut String<TITLE_MAX>, chars: impl Iterator<Item = char>) {
    for c in chars {
        let c = if c < ' ' || c == '\u{7F}' { ' ' } else { c };
        if title.push(c).is_err() {
            break;
        }
    }
}

/// Where `needle` first occurs in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `parts` in order through an `out` buffer of `out_len` bytes. Returns the audio, the input bytes
    /// consumed in total, and how many calls reported `title_changed`.
    fn run(d: &mut IcyDemux, parts: &[&[u8]], out_len: usize) -> (Vec<u8>, usize, usize) {
        let (mut audio, mut used, mut changes) = (Vec::new(), 0, 0);
        let mut out = vec![0u8; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..10_000 {
                if rest.is_empty() {
                    break;
                }
                let p = d.feed(rest, &mut out);
                audio.extend_from_slice(&out[..p.written]);
                used += p.consumed;
                changes += usize::from(p.title_changed);
                rest = &rest[p.consumed..];
            }
        }
        (audio, used, changes)
    }

    /// The length byte, then `text` padded with NULs to whole 16-byte blocks.
    fn block(text: &[u8]) -> Vec<u8> {
        let n = text.len().div_ceil(16);
        let mut v = vec![n as u8];
        v.extend_from_slice(text);
        v.resize(1 + 16 * n, 0);
        v
    }

    /// `icy-metaint: 16`: 16 audio bytes, a 2-block title, 16 audio bytes, an empty block, 16 audio bytes, a
    /// 1-block title, 5 audio bytes (the stream stops in the middle of an interval). 104 bytes.
    fn stream() -> Vec<u8> {
        [
            &b"0123456789abcdef"[..],
            &block(b"StreamTitle='One';"),
            b"ghijklmnopqrstuv",
            &[0],
            b"wxyzABCDEFGHIJKL",
            &block(b"StreamTitle='2';"),
            b"MNOPQ",
        ]
        .concat()
    }

    const AUDIO: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

    /// `StreamTitle='` + `middle` + `';`.
    fn titled(middle: &[u8]) -> Vec<u8> {
        [TITLE_KEY, middle, b"';"].concat()
    }

    // REQ: NET-1
    #[test]
    fn no_metaint_passes_every_byte() {
        for metaint in [None, Some(0)] {
            let mut d = IcyDemux::new(metaint);
            let mut out = [0u8; 4];
            let p = d.feed(b"abcdef", &mut out);
            assert_eq!(
                p,
                Progress {
                    consumed: 4,
                    written: 4,
                    title_changed: false
                }
            );
            assert_eq!(&out[..], b"abcd");
            let mut bytes = vec![0, 1];
            bytes.extend_from_slice(&titled(b"x"));
            let parts: Vec<&[u8]> = vec![bytes.as_slice()];
            let (audio, used, changes) = run(&mut d, &parts, 64);
            assert_eq!(audio, bytes);
            assert_eq!(used, bytes.len());
            assert_eq!(changes, 0);
            assert_eq!(d.title(), "");
        }
    }

    // REQ: NET-1
    #[test]
    fn audio_and_metadata_are_separated() {
        let s = stream();
        assert_eq!(s.len(), 104);
        let mut d = IcyDemux::new(Some(16));
        assert_eq!(d.title(), "");
        let (audio, used, changes) = run(&mut d, &[&s[..]], 64);
        assert_eq!(audio, AUDIO);
        assert_eq!(used, 104);
        assert_eq!(changes, 1);
        assert_eq!(d.title(), "2");
    }

    // REQ: NET-1
    #[test]
    fn every_split_gives_the_same_audio_and_title() {
        let s = stream();
        for k in 0..=s.len() {
            for &out_len in &[1usize, 5, 64] {
                let mut d = IcyDemux::new(Some(16));
                let parts = [&s[..k], &s[k..]];
                let (audio, used, _) = run(&mut d, &parts, out_len);
                assert_eq!(audio, AUDIO);
                assert_eq!(used, 104);
                assert_eq!(d.title(), "2");
            }
        }
        let mut d = IcyDemux::new(Some(16));
        let parts: Vec<&[u8]> = s.chunks(1).collect();
        let (audio, used, changes) = run(&mut d, &parts, 1);
        assert_eq!(audio, AUDIO);
        assert_eq!(used, 104);
        assert_eq!(changes, 2);
        assert_eq!(d.title(), "2");
    }

    // REQ: NET-1
    #[test]
    fn an_empty_block_changes_nothing() {
        let mut d = IcyDemux::new(Some(4));
        let (audio, used, changes) = run(&mut d, &[b"abcd\0efgh\0ij"], 64);
        assert_eq!(audio, b"abcdefghij");
        assert_eq!(used, 12);
        assert_eq!(changes, 0);
        assert_eq!(d.title(), "");
    }

    // REQ: NET-1
    #[test]
    fn the_title_is_read_from_the_block() {
        assert_eq!(
            parse_title(b"StreamTitle='Artist - Song';StreamUrl='http://x/';").as_deref(),
            Some("Artist - Song")
        );
        assert_eq!(
            parse_title(b"StreamUrl='http://x/';StreamTitle='B';").as_deref(),
            Some("B")
        );
        assert_eq!(parse_title(b"StreamTitle='';").as_deref(), Some(""));
        assert_eq!(parse_title(b"StreamUrl='http://x/';").as_deref(), None);
        assert_eq!(parse_title(b"").as_deref(), None);
        assert_eq!(parse_title(b"streamtitle='x';").as_deref(), None);
    }

    // REQ: NET-1
    #[test]
    fn quotes_inside_the_title() {
        assert_eq!(
            parse_title(b"StreamTitle='Guns N' Roses - Don't Cry';StreamUrl='';").as_deref(),
            Some("Guns N' Roses - Don't Cry")
        );
        assert_eq!(parse_title(b"StreamTitle='It's';").as_deref(), Some("It's"));
        assert_eq!(parse_title(b"StreamTitle='Two'';").as_deref(), Some("Two'"));
    }

    // REQ: NET-1
    #[test]
    fn a_title_without_its_semicolon() {
        assert_eq!(parse_title(b"StreamTitle='No end'").as_deref(), Some("No end"));
        assert_eq!(parse_title(b"StreamTitle='No end'\0\0\0\0").as_deref(), Some("No end"));
        assert_eq!(parse_title(b"StreamTitle='Open").as_deref(), Some("Open"));
        assert_eq!(parse_title(b"StreamTitle='a'\0b';").as_deref(), Some("a"));
    }

    // REQ: NET-1
    #[test]
    fn latin1_and_control_bytes() {
        assert_eq!(parse_title(b"StreamTitle='Caf\xE9';").as_deref(), Some("Caf\u{E9}"));
        assert_eq!(parse_title(b"StreamTitle='Caf\xC3\xA9';").as_deref(), Some("Caf\u{E9}"));
        assert_eq!(
            parse_title(b"StreamTitle='a\tb\r\nc\x7Fd~';").as_deref(),
            Some("a b  c d~")
        );
    }

    // REQ: NET-1
    #[test]
    fn long_titles_are_cut_at_a_character() {
        let only = |t: &str, n: usize| {
            assert_eq!(t.len(), n);
            assert!(t.bytes().all(|b| b == b'x'));
        };
        let x127 = [b'x'; 127];
        only(parse_title(&titled(&[b'x'; 128])).unwrap().as_str(), 128);
        only(parse_title(&titled(&[b'x'; 129])).unwrap().as_str(), 128);
        let mut with_utf8 = x127.to_vec();
        with_utf8.extend_from_slice("\u{E9}a".as_bytes());
        only(parse_title(&titled(&with_utf8)).unwrap().as_str(), 127);
        let mut with_latin1 = x127.to_vec();
        with_latin1.push(0xE9);
        only(parse_title(&titled(&with_latin1)).unwrap().as_str(), 127);
    }

    // REQ: NET-1
    #[test]
    fn title_changed_only_when_it_changes() {
        let mut d = IcyDemux::new(Some(2));
        let mut out = [0u8; 8];
        let mut check = |audio: &[u8], meta: &[u8], changed: bool, title: &str| {
            let piece = [audio, meta].concat();
            let p = d.feed(&piece, &mut out);
            assert_eq!(p.consumed, piece.len());
            assert_eq!(p.written, 2);
            assert_eq!(p.title_changed, changed);
            assert_eq!(d.title(), title);
        };
        check(b"ab", &block(b"StreamTitle='A';"), true, "A");
        check(b"cd", &block(b"StreamTitle='A';"), false, "A");
        check(b"ef", &block(b"StreamTitle='B';"), true, "B");
        check(b"gh", &block(b"StreamUrl='http://x/';"), false, "B");
        check(b"ij", &block(b"StreamTitle='';"), true, "");
        check(b"kl", &[], false, "");
    }

    // REQ: NET-1
    #[test]
    fn long_blocks_are_skipped_past_what_is_kept() {
        let mut text = b"StreamTitle='Long';".to_vec();
        text.resize(4080, b'z');
        let mut s = Vec::new();
        s.extend_from_slice(b"ab");
        s.push(255);
        s.extend_from_slice(&text);
        s.extend_from_slice(b"cd");
        let mut d = IcyDemux::new(Some(2));
        let (audio, used, changes) = run(&mut d, &[&s[..]], 64);
        assert_eq!(audio, b"abcd");
        assert_eq!(used, s.len());
        assert_eq!(changes, 1);
        assert_eq!(d.title(), "Long");

        let mut late: Vec<u8> = vec![b'p'; 520];
        late.extend_from_slice(b"StreamTitle='Late';");
        let mut s2 = Vec::new();
        s2.extend_from_slice(b"ab");
        s2.extend_from_slice(&block(&late));
        s2.extend_from_slice(b"cd");
        let mut d2 = IcyDemux::new(Some(2));
        let (audio, used, changes) = run(&mut d2, &[&s2[..]], 64);
        assert_eq!(audio, b"abcd");
        assert_eq!(used, s2.len());
        assert_eq!(changes, 0);
        assert_eq!(d2.title(), "");
    }

    // REQ: NET-1
    #[test]
    fn a_full_out_stops_the_audio() {
        let mut s = Vec::new();
        s.extend_from_slice(b"abcd");
        s.extend_from_slice(&block(b"StreamTitle='T';"));
        s.extend_from_slice(b"efgh");
        assert_eq!(s.len(), 25);
        let mut d = IcyDemux::new(Some(4));
        let mut out = [0u8; 8];
        let p = d.feed(&s, &mut out[..0]);
        assert_eq!(
            p,
            Progress {
                consumed: 0,
                written: 0,
                title_changed: false
            }
        );
        let p = d.feed(&s, &mut out[..2]);
        assert_eq!(
            p,
            Progress {
                consumed: 2,
                written: 2,
                title_changed: false
            }
        );
        assert_eq!(&out[..2], b"ab");
        let p = d.feed(&s[2..], &mut out[..2]);
        assert_eq!(
            p,
            Progress {
                consumed: 19,
                written: 2,
                title_changed: true
            }
        );
        assert_eq!(&out[..2], b"cd");
        assert_eq!(d.title(), "T");
        let p = d.feed(&s[21..], &mut out);
        assert_eq!(
            p,
            Progress {
                consumed: 4,
                written: 4,
                title_changed: false
            }
        );
        assert_eq!(&out[..4], b"efgh");
    }
}

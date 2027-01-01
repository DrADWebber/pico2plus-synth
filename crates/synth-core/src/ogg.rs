// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ogg Vorbis files (PLAN M8.27), played as MP3s are (`mp3.rs`): the file's bytes through a window the caller keeps
//! filling (from a card), or all of them in memory; frames from a push decoder; resampled to the synth's rate.
//!
//! The decoder itself is the caller's, behind [`PushDecoder`]: `rustb-vorbis`'s `VorbisPush` needs a heap (on the
//! board a PSRAM arena, `firmware/src/app/arena.rs`), which this crate doesn't have. It takes the bytes from the start
//! of the window and says how many it used; while a packet isn't all there it uses none, so nothing is ever cut
//! off (no look-ahead like the MP3 decoder's `WINDOW_AHEAD` is needed).

use crate::mp3::Resampler;

/// A decoder handed an Ogg Vorbis stream a piece at a time (after its headers).
pub trait PushDecoder {
    /// Decodes the next frame from the start of `data`: the bytes it used (0: the next packet isn't all in `data`)
    /// and the samples per channel it gave (0 with bytes used: none in that frame, or the decoder was finding its
    /// place; go on).
    fn decode(&mut self, data: &[u8]) -> (usize, usize);
    /// The last frame's samples on `channel` (−1..1).
    fn frame(&self, channel: usize) -> &[f32];
    /// Channels in the stream (1 or more; the first two are played).
    fn channels(&self) -> usize;
    /// Its sample rate (Hz).
    fn rate(&self) -> u32;
}

/// The value of the first `key=value` comment (key in any case, as Vorbis comments are), e.g. `TITLE`.
pub fn comment<'c, I>(comments: I, key: &str) -> Option<&'c [u8]>
where
    I: IntoIterator<Item = &'c [u8]>,
{
    let key = key.as_bytes();
    comments.into_iter().find_map(|c| {
        let (k, v) = c.split_at_checked(key.len())?;
        (k.eq_ignore_ascii_case(key) && v.first() == Some(&b'=')).then(|| v.get(1..).unwrap_or(&[]))
    })
}

/// An Ogg Vorbis stream playing through a window of its bytes (the whole file, or a part the caller keeps filling).
pub struct OggPlayer<'a, D: PushDecoder> {
    buf: &'a mut [u8],
    start: usize,
    end: usize,
    eof: bool,
    dec: D,
    /// The current frame's length (samples per channel), and how far it has been used.
    len: usize,
    used: usize,
    stereo: bool,
    resampler: Resampler,
    ended: bool,
    /// The most bytes kept in the window ([`OggPlayer::ahead`]).
    most: usize,
    /// The decoder wants more than there is after `start`: make room for it, whatever it costs.
    short: bool,
    /// Bytes moved to the window's front to make room.
    pub moved: u64,
    /// Frames decoded (with samples).
    pub frames: u32,
    /// Streaming: times a frame was due while the window didn't hold all of its packet (not filled in time).
    pub starved: u32,
}

impl<'a, D: PushDecoder> OggPlayer<'a, D> {
    /// Plays from `buf`, whose bytes `start..filled` follow the headers `dec` was opened with (`eof`: that's the
    /// rest of the file; else keep it filled with [`OggPlayer::fill`]).
    pub fn new(buf: &'a mut [u8], start: usize, filled: usize, eof: bool, dec: D) -> Self {
        let end = filled.min(buf.len());
        let rate = dec.rate();
        let stereo = dec.channels() >= 2;
        OggPlayer {
            buf,
            start: start.min(end),
            end,
            eof,
            dec,
            len: 0,
            used: 0,
            stereo,
            resampler: Resampler::new(rate),
            ended: false,
            most: usize::MAX,
            short: false,
            moved: 0,
            frames: 0,
            starved: 0,
        }
    }

    /// The decoder (its comments, its heap use).
    pub fn decoder(&self) -> &D {
        &self.dec
    }

    /// Bytes in the window not decoded yet.
    pub fn buffered(&self) -> usize {
        self.end - self.start
    }

    /// Keeps at most `most` bytes in the window (more than the longest packet): a format of few bytes a second needs no
    /// more, and the less there is, the shorter the moves (a big one took 37 ms on the board).
    pub fn ahead(mut self, most: usize) -> Self {
        self.most = most;
        self
    }

    /// Is it time to move what is left to the front? Only once the window's end is nearly full and a quarter of it has
    /// been used, or when the decoder is short of data (then little is left): on the board the window is in slow
    /// memory, and moving it for every few bytes that come took more time than decoding.
    fn can_move(&self) -> bool {
        // (Less than a read's worth, at least: a caller that waits for room for one must get it.)
        let full = self.buf.len() - self.end < (self.buf.len() / 8).max(8 * 1_024);
        self.start > 0 && (self.short || (full && self.start >= self.buf.len() / 4))
    }

    /// Room in the window for more (0 once the file has all been read, and while the window's end is full and its first
    /// quarter isn't used up).
    pub fn space(&self) -> usize {
        let end = if self.can_move() { self.buffered() } else { self.end };
        let room = (self.buf.len() - end).min(self.most.saturating_sub(self.buffered()));
        if self.eof { 0 } else { room }
    }

    /// `read` gets the free part of the window ([`OggPlayer::space`] bytes; not to be called without) and returns how
    /// many bytes it put there (0: the file has ended).
    pub fn fill(&mut self, read: impl FnOnce(&mut [u8]) -> usize) {
        let room = self.space();
        if room == 0 {
            return;
        }
        if self.can_move() {
            self.buf.copy_within(self.start..self.end, 0);
            self.moved += (self.end - self.start) as u64;
            (self.start, self.end) = (0, self.end - self.start);
        }
        let n = read(self.buf.get_mut(self.end..self.end + room).unwrap_or(&mut [])).min(room);
        self.end += n;
        self.eof = n == 0;
        self.short = false;
    }

    /// Decodes the next frame with samples; `false` at the end of the stream (or when the window holds too little:
    /// `starved`).
    fn refill(&mut self) -> bool {
        loop {
            let rest = self.buf.get(self.start..self.end).unwrap_or(&[]);
            let (used, samples) = if rest.is_empty() { (0, 0) } else { self.dec.decode(rest) };
            let used = used.min(rest.len());
            if used == 0 {
                // The rest is a packet cut off by the file's end, or one bigger than the whole window: the end.
                if self.eof || (self.start == 0 && self.end == self.buf.len()) {
                    self.ended = true;
                } else {
                    self.starved += 1;
                    self.short = true;
                }
                return false;
            }
            self.start += used;
            if samples > 0 {
                self.len = samples;
                self.used = 0;
                self.frames += 1;
                return true;
            }
        }
    }

    /// The next source frame (left, right).
    #[inline]
    fn next_frame(&mut self) -> Option<(f32, f32)> {
        if self.used >= self.len && !self.refill() {
            return None;
        }
        let i = self.used;
        self.used += 1;
        let l = self.dec.frame(0).get(i).copied().unwrap_or(0.0);
        let r = if self.stereo {
            self.dec.frame(1).get(i).copied().unwrap_or(0.0)
        } else {
            l
        };
        Some((l, r))
    }

    /// The stream has been played to its end (what follows is silence).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Renders `left.len()` samples, added to `left` and `right`, times `gain`.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32], gain: f32) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let mut resampler = self.resampler;
            let (a, b) = resampler.tick(|| self.next_frame());
            self.resampler = resampler;
            *l += a * gain;
            *r += b * gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: ENG-12
    #[test]
    fn comments_are_found_by_key_in_any_case() {
        let c: [&[u8]; 4] = [b"ARTIST=Someone", b"title=A Song", b"TITLE=Second", b"TITLEX=no"];
        assert_eq!(comment(c, "TITLE"), Some(&b"A Song"[..]));
        assert_eq!(comment(c, "artist"), Some(&b"Someone"[..]));
        assert_eq!(comment(c, "ALBUM"), None);
        // A key that is only the start of another, or no `=`, isn't it.
        let c: [&[u8]; 3] = [b"TITLEX=no", b"TITLE", b"TITLE="];
        assert_eq!(comment(c, "TITLE"), Some(&b""[..]));
        assert_eq!(comment([&b"TIT"[..]], "TITLE"), None);
    }

    /// A fake decoder: "packets" of `n` bytes, each the byte value `k` giving `k` samples of value `k` (left) and
    /// `-k` (right); 0 samples for a byte value of 0. A packet is used only when all its `n` bytes are there.
    struct Fake {
        n: usize,
        l: Vec<f32>,
        r: Vec<f32>,
        channels: usize,
    }

    impl PushDecoder for Fake {
        fn decode(&mut self, data: &[u8]) -> (usize, usize) {
            if data.len() < self.n {
                return (0, 0);
            }
            let k = usize::from(data[0]);
            self.l = vec![k as f32; k];
            self.r = vec![-(k as f32); k];
            (self.n, k)
        }
        fn frame(&self, channel: usize) -> &[f32] {
            if channel == 0 { &self.l } else { &self.r }
        }
        fn channels(&self) -> usize {
            self.channels
        }
        fn rate(&self) -> u32 {
            48_000
        }
    }

    fn fake(channels: usize) -> Fake {
        Fake {
            n: 4,
            l: Vec::new(),
            r: Vec::new(),
            channels,
        }
    }

    fn play_all<D: PushDecoder>(
        p: &mut OggPlayer<'_, D>,
        mut between: impl FnMut(&mut OggPlayer<'_, D>),
    ) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for _ in 0..10_000 {
            if p.ended() {
                break;
            }
            between(p);
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            p.render(&mut l, &mut r, 1.0);
            out.extend(l.iter().copied().zip(r.iter().copied()));
        }
        out
    }

    // REQ: ENG-12
    #[test]
    fn frames_play_in_order_and_empty_ones_are_skipped() {
        // Packets 3, 0 (no samples), 5, 2 at 48 kHz: 10 samples, then silence and the end.
        let mut data = [3u8, 9, 9, 9, 0, 9, 9, 9, 5, 9, 9, 9, 2, 9, 9, 9];
        let len = data.len();
        let mut p = OggPlayer::new(&mut data, 0, len, true, fake(2));
        let out = play_all(&mut p, |_| {});
        let left: Vec<f32> = out.iter().map(|s| s.0).take(10).collect();
        assert_eq!(left, [3.0, 3.0, 3.0, 5.0, 5.0, 5.0, 5.0, 5.0, 2.0, 2.0]);
        assert!(out.iter().take(10).all(|s| s.1 == -s.0), "right is channel 1");
        assert!(out[10..].iter().all(|&s| s == (0.0, 0.0)));
        assert!(p.ended() && p.frames == 3 && p.starved == 0);
        // Mono: channel 0 on both sides.
        let mut data = [4u8, 9, 9, 9];
        let mut p = OggPlayer::new(&mut data, 0, 4, true, fake(1));
        let out = play_all(&mut p, |_| {});
        assert!(out.iter().take(4).all(|&s| s == (4.0, 4.0)));
        // A packet cut off by the end of the file ends the stream.
        let mut data = [2u8, 9, 9, 9, 7, 9];
        let mut p = OggPlayer::new(&mut data, 0, 6, true, fake(2));
        play_all(&mut p, |_| {});
        assert!(p.ended() && p.frames == 1);
    }

    // REQ: ENG-12
    #[test]
    fn a_stream_starves_rather_than_ends_and_carries_on_when_filled() {
        let file: Vec<u8> = (0..200u8).flat_map(|i| [i % 7 + 1, 0, 0, 0]).collect();
        let whole = {
            let mut data = file.clone();
            let len = data.len();
            let mut p = OggPlayer::new(&mut data, 0, len, true, fake(2));
            play_all(&mut p, |_| {})
        };
        // Through a 64-byte window (headers of 6 bytes first), in 5-byte reads whenever 8 bytes are free.
        let mut window = [0u8; 64];
        window[..6].copy_from_slice(b"HEADER");
        window[6..40].copy_from_slice(&file[..34]);
        let mut at = 34;
        let mut p = OggPlayer::new(&mut window, 6, 40, false, fake(2));
        let streamed = play_all(&mut p, |p| {
            while p.space() >= 8 {
                p.fill(|dst| {
                    let n = dst.len().min(5).min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert_eq!(p.starved, 0);
        assert!(p.ended());
        assert_eq!(streamed.len(), whole.len());
        assert!(streamed == whole, "the stream differs");
        // Not filled: it starves (not the end), then carries on with nothing lost.
        let mut window = [0u8; 64];
        window[..32].copy_from_slice(&file[..32]);
        let mut at = 32;
        let mut p = OggPlayer::new(&mut window, 0, 32, false, fake(2));
        let mut out = Vec::new();
        for _ in 0..20 {
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            p.render(&mut l, &mut r, 1.0);
            out.extend(l.iter().copied().zip(r.iter().copied()));
        }
        assert!(p.starved > 0 && !p.ended(), "{}", p.starved);
        let frames = p.frames;
        play_all(&mut p, |p| {
            while p.space() > 0 {
                p.fill(|dst| {
                    let n = dst.len().min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert_eq!(p.frames, 200, "{frames} before");
        // A packet bigger than the whole window ends the stream rather than starving for ever.
        let big = Fake { n: 100, ..fake(2) };
        let mut window = [1u8; 64];
        let mut p = OggPlayer::new(&mut window, 0, 64, false, big);
        play_all(&mut p, |_| {});
        assert!(p.ended() && p.frames == 0);
    }

    // REQ: ENG-12
    #[test]
    fn filling_by_small_reads_seldom_moves_the_window() {
        let file: Vec<u8> = (0..20_000u32).flat_map(|i| [(i % 7) as u8 + 1, 0, 0, 0]).collect();
        let mut window = vec![0u8; 4_096];
        window.copy_from_slice(&file[..4_096]);
        let mut at = 4_096;
        let mut p = OggPlayer::new(&mut window, 0, 4_096, false, fake(2));
        play_all(&mut p, |p| {
            if p.space() > 0 {
                p.fill(|dst| {
                    let n = dst.len().min(100).min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert_eq!((p.frames, p.ended()), (20_000, true));
        assert!(p.moved <= 4 * file.len() as u64, "{} bytes moved", p.moved);
    }

    // REQ: ENG-12
    #[test]
    fn a_packet_longer_than_half_the_window_still_gets_room() {
        // Read as from the card: only when there is room for a whole read, which the window's end never has here.
        let file = [3u8; 400];
        let mut window = [0u8; 64];
        window[..60].copy_from_slice(&file[..60]);
        let mut at = 60;
        let mut p = OggPlayer::new(&mut window, 0, 60, false, Fake { n: 50, ..fake(2) });
        for _ in 0..200 {
            if p.space() >= 8 {
                p.fill(|dst| {
                    let n = dst.len().min(8).min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            p.render(&mut l, &mut r, 1.0);
        }
        assert_eq!((p.frames, p.ended()), (8, true));
    }

    // REQ: ENG-12
    #[test]
    fn a_player_told_to_keep_little_ahead_moves_little() {
        let file: Vec<u8> = (0..20_000u32).flat_map(|i| [(i % 7) as u8 + 1, 0, 0, 0]).collect();
        let mut window = vec![0u8; 32 * 1_024];
        window[..500].copy_from_slice(&file[..500]);
        let mut at = 500;
        let mut p = OggPlayer::new(&mut window, 0, 500, false, fake(2)).ahead(1_000);
        play_all(&mut p, |p| {
            assert!(p.buffered() <= 1_000);
            while p.space() > 0 {
                p.fill(|dst| {
                    let n = dst.len().min(file.len() - at);
                    dst[..n].copy_from_slice(&file[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert_eq!((p.frames, p.ended(), p.starved), (20_000, true, 0));
        assert!(p.moved <= file.len() as u64 / 2, "{} bytes moved", p.moved);
    }
}

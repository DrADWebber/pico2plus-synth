// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MP3 files (PLAN M8.7, REQ ENG-12): frames decoded by `nanomp3-core` (a port of minimp3) from a byte slice, then
//! resampled to the synth's rate. On the board core 0 decodes (the file in PSRAM) and core 1 mixes the result
//! (SPEC §3.6).

use nanomp3_core::DecodeError;
/// The decoder (~22 KB, the caller's: on the board it lives in the PSRAM) and the frame buffer length it needs.
pub use nanomp3_core::{Decoder, MAX_SAMPLES_PER_FRAME};

/// A stereo source at its own rate played at `SAMPLE_RATE`, by linear interpolation between its frames.
#[derive(Clone, Copy, Debug)]
pub struct Resampler {
    /// Source frames per output sample.
    step: f32,
    /// Position between `a` and `b` (0..1).
    frac: f32,
    a: (f32, f32),
    b: (f32, f32),
    primed: bool,
}

impl Resampler {
    pub fn new(source_hz: u32) -> Self {
        Resampler {
            step: source_hz.max(1) as f32 / crate::SAMPLE_RATE,
            frac: 0.0,
            a: (0.0, 0.0),
            b: (0.0, 0.0),
            primed: false,
        }
    }

    /// A new source rate (an MP3 may change it between frames; it rarely does).
    pub fn set_rate(&mut self, source_hz: u32) {
        self.step = source_hz.max(1) as f32 / crate::SAMPLE_RATE;
    }

    /// The next output sample, pulling source frames from `next` as needed (`None`: the source has ended, and
    /// silence follows).
    #[inline]
    pub fn tick(&mut self, mut next: impl FnMut() -> Option<(f32, f32)>) -> (f32, f32) {
        if !self.primed {
            self.a = next().unwrap_or((0.0, 0.0));
            self.b = next().unwrap_or((0.0, 0.0));
            self.primed = true;
        }
        let out = (
            self.a.0 + (self.b.0 - self.a.0) * self.frac,
            self.a.1 + (self.b.1 - self.a.1) * self.frac,
        );
        self.frac += self.step;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            self.a = self.b;
            self.b = next().unwrap_or((0.0, 0.0));
        }
        out
    }
}

/// The input the decoder wants ahead of a frame while more is coming: it recognises a frame only once it sees the
/// next one, and skips one cut off at the end as junk.
pub const WINDOW_AHEAD: usize = 16 * 1024;

/// The length of the ID3v2 tag at the start of a file (0: none), from its first 10 bytes: header, then a 28-bit
/// size in 7-bit bytes, plus a 10-byte footer when its flag says so. Streaming skips it (cover art can be bigger than
/// the window, which would then hold no frame).
pub fn id3_len(head: &[u8]) -> usize {
    match head {
        [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] if (a | b | c | d) & 0x80 == 0 => {
            let size = [a, b, c, d].iter().fold(0usize, |n, &&x| (n << 7) | usize::from(x));
            10 + size + if flags & 0x10 != 0 { 10 } else { 0 }
        }
        _ => 0,
    }
}

/// Where the MP3's bytes come from: all of them in memory, or a window the caller keeps filling (from a card).
enum Source<'a> {
    Whole {
        data: &'a [u8],
        pos: usize,
    },
    Window {
        buf: &'a mut [u8],
        start: usize,
        end: usize,
        eof: bool,
    },
}

/// An MP3 playing from a byte slice, or streamed through a window (ID3 tags and junk are skipped by the decoder).
pub struct Mp3Player<'a> {
    src: Source<'a>,
    dec: &'a mut Decoder,
    /// The current frame's samples (interleaved when stereo; the caller's, [`MAX_SAMPLES_PER_FRAME`] long), and how
    /// far they've been used.
    pcm: &'a mut [i16],
    len: usize,
    used: usize,
    stereo: bool,
    resampler: Resampler,
    ended: bool,
    /// What was found, for display: the first frame's rate, channels and bitrate; frames decoded and skipped.
    pub rate: u32,
    pub channels: u8,
    pub bitrate: u32,
    pub frames: u32,
    pub skipped: u32,
    /// Streaming: times a frame was due while the window held too little (the caller didn't fill it in time).
    pub starved: u32,
    /// Streaming: bytes moved to the window's front so far (about the bytes decoded; each byte moved again and
    /// again would cost core 0 the time of a PSRAM copy per byte).
    pub moved: u64,
}

/// Whether the unread part of a `len`-byte window (`start..end`) moves to the front before the next read: once
/// half the window has been decoded (a move of at most half the window, at most once per half a window decoded), or
/// when less than [`WINDOW_AHEAD`] is left to decode (a short move; the decoder needs more).
fn moves(len: usize, start: usize, end: usize) -> bool {
    start > 0 && (start >= len / 2 || end - start < WINDOW_AHEAD)
}

impl<'a> Mp3Player<'a> {
    /// Starts on `data` with the decoder `dec` (a new one, or one reset with `*dec = Decoder::new()`) and the frame
    /// buffer `pcm`; `None` if `data` holds no MP3 frame at all or `pcm` is shorter than [`MAX_SAMPLES_PER_FRAME`].
    pub fn new(data: &'a [u8], dec: &'a mut Decoder, pcm: &'a mut [i16]) -> Option<Self> {
        Self::start(Source::Whole { data, pos: 0 }, dec, pcm)
    }

    /// Streams through `buf`, whose first `filled` bytes the caller has read (`eof`: that's the whole file); keep it
    /// filled with [`Mp3Player::fill`] (at least [`WINDOW_AHEAD`] ahead of the decoder, so `buf` should be several
    /// times that). `None` as for [`Mp3Player::new`].
    pub fn streaming(
        buf: &'a mut [u8],
        filled: usize,
        eof: bool,
        dec: &'a mut Decoder,
        pcm: &'a mut [i16],
    ) -> Option<Self> {
        let end = filled.min(buf.len());
        Self::start(
            Source::Window {
                buf,
                start: 0,
                end,
                eof,
            },
            dec,
            pcm,
        )
    }

    fn start(src: Source<'a>, dec: &'a mut Decoder, pcm: &'a mut [i16]) -> Option<Self> {
        if pcm.len() < MAX_SAMPLES_PER_FRAME {
            return None;
        }
        let mut p = Mp3Player {
            src,
            dec,
            pcm,
            len: 0,
            used: 0,
            stereo: false,
            resampler: Resampler::new(44_100),
            ended: false,
            rate: 0,
            channels: 0,
            bitrate: 0,
            frames: 0,
            skipped: 0,
            starved: 0,
            moved: 0,
        };
        if !p.refill() {
            return None;
        }
        p.resampler = Resampler::new(p.rate);
        Some(p)
    }

    /// Streaming: room in the window that [`Mp3Player::fill`] fills now (0 when the whole file is in memory or has
    /// been read): the free tail, or, when the unread part is due to move to the front ([`moves`]), all that is free.
    /// Never 0 while the decoder would starve: the window is then full or at least [`WINDOW_AHEAD`] ahead.
    pub fn space(&self) -> usize {
        match &self.src {
            Source::Window { buf, start, end, eof } if !eof => {
                if moves(buf.len(), *start, *end) {
                    buf.len() - (end - start)
                } else {
                    buf.len() - end
                }
            }
            _ => 0,
        }
    }

    /// Streaming: the bytes in the window not yet decoded.
    pub fn buffered(&self) -> usize {
        match &self.src {
            Source::Window { start, end, .. } => end - start,
            Source::Whole { data, pos } => data.len().saturating_sub(*pos),
        }
    }

    /// Streaming: `read` gets [`Mp3Player::space`] bytes of the window and returns how many it put there (0: the file
    /// has ended). The unread part moves to the front first when [`moves`] says so: rarely, so a caller that tops the
    /// window up with a few bytes every block (a network stream) doesn't copy the whole window every frame.
    pub fn fill(&mut self, read: impl FnOnce(&mut [u8]) -> usize) {
        if let Source::Window { buf, start, end, eof } = &mut self.src {
            if *eof {
                return;
            }
            if moves(buf.len(), *start, *end) {
                buf.copy_within(*start..*end, 0);
                self.moved = self.moved.wrapping_add((*end - *start) as u64);
                (*start, *end) = (0, *end - *start);
            }
            let n = read(buf.get_mut(*end..).unwrap_or(&mut [])).min(buf.len() - *end);
            *end += n;
            *eof = n == 0;
        }
    }

    /// Decodes the next frame that has audio; `false` at the end of the data (or, streaming, when the window has run
    /// low: `starved`).
    fn refill(&mut self) -> bool {
        loop {
            let (rest, more) = match &self.src {
                Source::Whole { data, pos } => (data.get(*pos..).unwrap_or(&[]), false),
                Source::Window { buf, start, end, eof } => (buf.get(*start..*end).unwrap_or(&[]), !eof),
            };
            if more && rest.len() < WINDOW_AHEAD {
                self.starved += 1;
                return false;
            }
            if rest.is_empty() {
                self.ended = true;
                return false;
            }
            let (consumed, result) = self.dec.decode(rest, self.pcm);
            let step = consumed.max(1).min(rest.len());
            match &mut self.src {
                Source::Whole { pos, .. } => *pos += step,
                Source::Window { start, .. } => *start += step,
            }
            match result {
                Ok(info) if info.samples_produced > 0 => {
                    self.stereo = info.channels.num() == 2;
                    self.len = info.samples_produced;
                    self.used = 0;
                    if self.frames == 0 {
                        self.rate = info.sample_rate;
                        self.channels = info.channels.num();
                        self.bitrate = info.bitrate;
                    } else if info.sample_rate != self.rate {
                        self.rate = info.sample_rate;
                        self.resampler.set_rate(info.sample_rate);
                    }
                    self.frames += 1;
                    return true;
                }
                Ok(_) | Err(DecodeError::ReservoirUnavailable(_)) => {}
                Err(DecodeError::NoFrame) => {
                    if consumed == 0 {
                        self.ended = true;
                        return false;
                    }
                }
                Err(_) => self.skipped += 1,
            }
        }
    }

    /// The next source frame (left, right) as −1..1.
    fn next_frame(&mut self) -> Option<(f32, f32)> {
        if self.used >= self.len && !self.refill() {
            return None;
        }
        let k = if self.stereo { 2 * self.used } else { self.used };
        let l = f32::from(self.pcm.get(k).copied().unwrap_or(0)) / 32_768.0;
        let r = if self.stereo {
            f32::from(self.pcm.get(k + 1).copied().unwrap_or(0)) / 32_768.0
        } else {
            l
        };
        self.used += 1;
        Some((l, r))
    }

    /// The data has been played to its end (what follows is silence).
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

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        (ups.len() - 1) as f32 * crate::SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    // REQ: ENG-12
    #[test]
    fn the_resampler_keeps_pitch_and_length_from_44_1_khz() {
        // 1 s of a 1 kHz tone at 44.1 kHz, left only; right a 500 Hz tone.
        let src: Vec<(f32, f32)> = (0..44_100)
            .map(|i| {
                let t = i as f32 / 44_100.0;
                (
                    (t * 1_000.0 * core::f32::consts::TAU).sin(),
                    (t * 500.0 * core::f32::consts::TAU).sin(),
                )
            })
            .collect();
        let mut it = src.iter().copied();
        let mut pulled = 0usize;
        let mut r = Resampler::new(44_100);
        let out: Vec<(f32, f32)> = (0..48_000)
            .map(|_| {
                r.tick(|| {
                    pulled += 1;
                    it.next()
                })
            })
            .collect();
        let l: Vec<f32> = out.iter().map(|o| o.0).collect();
        let rr: Vec<f32> = out.iter().map(|o| o.1).collect();
        assert!(
            (freq(&l[1_000..47_000]) / 1_000.0 - 1.0).abs() < 0.001,
            "{}",
            freq(&l[1_000..47_000])
        );
        assert!((freq(&rr[1_000..47_000]) / 500.0 - 1.0).abs() < 0.001);
        // One second out used one second in (44,100 frames, give or take the two read ahead).
        assert!(pulled.abs_diff(44_100) <= 2, "{pulled}");
        // Each output is the tone at its own time, to within linear interpolation's error at 1 kHz.
        let err = (1_000..47_000)
            .map(|n| (l[n] - (n as f32 / 48_000.0 * 1_000.0 * core::f32::consts::TAU).sin()).abs())
            .fold(0f32, f32::max);
        assert!(err < 0.01, "{err}");
        // Amplitude kept (linear interpolation loses a little at 1 kHz: under 1 %).
        let peak = l[1_000..47_000].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.99 && peak <= 1.0 + 1e-6, "{peak}");
        // After the source: silence.
        let mut empty = core::iter::empty::<(f32, f32)>();
        let mut r = Resampler::new(44_100);
        assert_eq!(r.tick(|| empty.next()), (0.0, 0.0));
    }

    // REQ: ENG-12
    #[test]
    fn rates_change_and_48_khz_passes_straight_through() {
        let mut n = 0u32;
        let mut r = Resampler::new(48_000);
        let out: Vec<f32> = (0..100)
            .map(|_| {
                r.tick(|| {
                    n += 1;
                    Some((n as f32, 0.0))
                })
                .0
            })
            .collect();
        assert!(
            out.windows(2).all(|w| (w[1] - w[0] - 1.0).abs() < 1e-6),
            "one source frame per sample"
        );
        // 24 kHz: two outputs per source frame.
        let mut n = 0u32;
        let mut r = Resampler::new(24_000);
        for _ in 0..100 {
            r.tick(|| {
                n += 1;
                Some((0.0, 0.0))
            });
        }
        assert!((51..=52).contains(&n), "{n}");
    }

    /// A real MP3 (testdata/README.md): 48 kHz.
    const MARCH: &[u8] = include_bytes!("../testdata/washington_post.mp3");

    fn decode_all(p: &mut Mp3Player<'_>, mut between: impl FnMut(&mut Mp3Player<'_>)) -> Vec<f32> {
        let mut out = Vec::new();
        while !p.ended() {
            between(p);
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            p.render(&mut l, &mut r, 1.0);
            out.extend(l.iter().zip(&r).flat_map(|(a, b)| [*a, *b]));
        }
        out
    }

    // REQ: ENG-12
    #[test]
    fn a_real_mp3_decodes_and_streams_to_the_same_samples() {
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut p = Mp3Player::new(MARCH, &mut dec, &mut pcm).unwrap();
        assert_eq!(p.rate, 48_000);
        let whole = decode_all(&mut p, |_| {});
        let (frames, skipped) = (p.frames, p.skipped);
        // About the file's length in time at 48 kHz (its bitrate gives ~14 s), loud enough, finite.
        let secs = whole.len() as f32 / 2.0 / 48_000.0;
        assert!(frames > 100 && skipped == 0, "{frames} frames, {skipped} skipped");
        let expect = frames as f32 * 1_152.0 / 48_000.0;
        assert!((secs - expect).abs() < 0.01, "{secs} s for {frames} frames");
        let rms = (whole.iter().map(|x| x * x).sum::<f32>() / whole.len() as f32).sqrt();
        assert!(rms > 0.02 && whole.iter().all(|x| x.is_finite()), "{rms}");
        // Streamed through a 48 KB window in odd-sized reads, refilled whenever 4 KB is free: the same samples.
        for chunk in [997usize, 4_096, 20_000] {
            let mut window = vec![0u8; 48 * 1024];
            let first = 40_000.min(MARCH.len());
            window[..first].copy_from_slice(&MARCH[..first]);
            let mut at = first;
            let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
            let mut s = Mp3Player::streaming(&mut window, first, false, &mut dec, &mut pcm).unwrap();
            let streamed = decode_all(&mut s, |s| {
                while s.space() >= 4_096 {
                    s.fill(|dst| {
                        let n = dst.len().min(chunk).min(MARCH.len() - at);
                        dst[..n].copy_from_slice(&MARCH[at..at + n]);
                        at += n;
                        n
                    });
                }
            });
            assert_eq!((s.frames, s.skipped, s.starved), (frames, 0, 0), "chunk {chunk}");
            assert!(streamed == whole, "chunk {chunk}: the stream differs");
        }
        // A window left unfilled starves (and says so) instead of skipping the frames it cut off.
        let mut window = vec![0u8; 48 * 1024];
        window[..40_000].copy_from_slice(&MARCH[..40_000]);
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut s = Mp3Player::streaming(&mut window, 40_000, false, &mut dec, &mut pcm).unwrap();
        let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
        for _ in 0..2_000 {
            s.render(&mut l, &mut r, 1.0);
        }
        assert!(s.starved > 0 && s.skipped == 0 && !s.ended(), "{} starved", s.starved);
        // Filled again, it carries on where it stopped: every frame decoded, none cut off and skipped as junk.
        let mut at = 40_000;
        decode_all(&mut s, |s| {
            while s.space() >= 4_096 {
                s.fill(|dst| {
                    let n = dst.len().min(MARCH.len() - at);
                    dst[..n].copy_from_slice(&MARCH[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert_eq!((s.frames, s.skipped), (frames, 0), "after starving");
    }

    // REQ: NET-1, ENG-12
    #[test]
    fn a_stream_topped_up_every_block_moves_each_byte_about_once() {
        // A network stream on the board: a 64 KB window topped up with the few bytes that came in every block (here
        // 64, faster than this 320 kbps file plays: the network is ahead), so it is always nearly full. Moving the unread part to the front on
        // every frame copied ~60 KB per 1 KB frame through the PSRAM (a 320 kbps stream fell behind).
        // The tag skipped, as the board does (`id3_len`).
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut p = Mp3Player::new(MARCH, &mut dec, &mut pcm).unwrap();
        let whole = decode_all(&mut p, |_| {});
        let mut window = vec![0u8; 64 * 1024];
        let (tag, first) = (id3_len(MARCH), 32 * 1024);
        window[..first].copy_from_slice(&MARCH[tag..tag + first]);
        let mut at = tag + first;
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut s = Mp3Player::streaming(&mut window, first, false, &mut dec, &mut pcm).unwrap();
        let mut most_ahead = 0;
        let streamed = decode_all(&mut s, |s| {
            if s.space() > 0 {
                s.fill(|dst| {
                    let n = dst.len().min(64).min(MARCH.len() - at);
                    dst[..n].copy_from_slice(&MARCH[at..at + n]);
                    at += n;
                    n
                });
            }
            most_ahead = most_ahead.max(s.buffered());
        });
        assert_eq!((s.frames, s.skipped, s.starved), (p.frames, 0, 0));
        assert!(streamed == whole, "the stream differs");
        assert!(most_ahead > 48 * 1024, "the window was kept full: {most_ahead}");
        assert!(
            s.moved <= 2 * (MARCH.len() - tag) as u64,
            "{} bytes moved for {} bytes",
            s.moved,
            MARCH.len()
        );
    }

    // REQ: ENG-12
    #[test]
    fn the_id3_tag_is_measured_and_skipping_it_loses_no_frame() {
        assert_eq!(id3_len(b"ID3\x04\x00\x00\x00\x00\x02\x01xyz"), 10 + 257);
        assert_eq!(id3_len(b"ID3\x04\x00\x10\x00\x00\x00\x05"), 10 + 5 + 10, "footer");
        assert_eq!(id3_len(b"ID3\x04\x00\x00\x80\x00\x00\x05"), 0, "not a size");
        assert_eq!(id3_len(b"\xff\xfb\x90\x64"), 0, "a frame");
        assert_eq!(id3_len(b"ID3"), 0, "too short");
        // The march has a tag: past it the first frame header starts (0xFF, sync bits), and the stream decodes the
        // same frames as the whole file.
        let tag = id3_len(MARCH);
        assert!(tag > 10 && MARCH[tag] == 0xFF && MARCH[tag + 1] & 0xE0 == 0xE0, "{tag}");
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut p = Mp3Player::new(MARCH, &mut dec, &mut pcm).unwrap();
        let whole = decode_all(&mut p, |_| {});
        let mut window = vec![0u8; 48 * 1024];
        let first = 40_000;
        window[..first].copy_from_slice(&MARCH[tag..tag + first]);
        let mut at = tag + first;
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        let mut s = Mp3Player::streaming(&mut window, first, false, &mut dec, &mut pcm).unwrap();
        let streamed = decode_all(&mut s, |s| {
            while s.space() >= 4_096 {
                s.fill(|dst| {
                    let n = dst.len().min(MARCH.len() - at);
                    dst[..n].copy_from_slice(&MARCH[at..at + n]);
                    at += n;
                    n
                });
            }
        });
        assert!(streamed == whole && s.frames == p.frames);
    }

    // REQ: ENG-12
    #[test]
    fn data_without_mp3_frames_is_refused() {
        let (mut dec, mut pcm) = (Decoder::new(), vec![0i16; MAX_SAMPLES_PER_FRAME]);
        assert!(Mp3Player::new(&[], &mut dec, &mut pcm).is_none());
        assert!(Mp3Player::new(&[0u8; 4_000], &mut dec, &mut pcm).is_none());
        let midi = b"MThd\0\0\0\x06 this is a MIDI file, not an MP3";
        assert!(Mp3Player::new(midi, &mut dec, &mut pcm).is_none());
        // A frame buffer too short for a frame is refused (the decoder would panic on it).
        let mut short = [0i16; 100];
        assert!(Mp3Player::new(&[0u8; 4_000], &mut dec, &mut short).is_none());
    }
}

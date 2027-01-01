// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Music files this crate decodes itself (REQ ENG-12): WAV, AIFF, FLAC, AAC and Apple Lossless, told apart by their first bytes.
//! [`AudioDecoder`] is one [`PushDecoder`] for all of them, so one player (`ogg::OggPlayer`) and one function of the
//! firmware play them, from the card, the PSRAM or the network. MP3 and Ogg Vorbis have their own.

use crate::codec::Kernels;
use crate::codec::mp4::{self, M4a};
use crate::flac::{self, Flac, FlacError};
use crate::ogg::PushDecoder;
use crate::wav::{FRAMES, Wav, WavError};

/// The longest FLAC block played: the most the format's "streamable subset" allows at any rate.
pub const MAX_BLOCK: usize = 16_384;

/// The gain music files and streams play at: −1 dB. They are mastered up to full scale, and what the players hand on is
/// 16-bit, so anything more is cut off; the little below leaves room for lossy formats, whose peaks come out somewhat
/// above full scale. (A SID tune is quieter: `sid::PLAY_GAIN`.)
pub const PLAY_GAIN: f32 = 0.891;

/// The decoders' working space (256 KB and a little: the board keeps it in the PSRAM). All zeros is a good one.
pub struct Space {
    work: [[i32; MAX_BLOCK]; 2],
    out: [[f32; MAX_BLOCK]; 2],
    pcm: [[f32; FRAMES]; 2],
    mp4: mp4::Space,
}

impl Space {
    pub const fn new() -> Self {
        Space {
            work: [[0; MAX_BLOCK]; 2],
            out: [[0.0; MAX_BLOCK]; 2],
            pcm: [[0.0; FRAMES]; 2],
            mp4: mp4::Space::new(),
        }
    }
}

impl Default for Space {
    fn default() -> Self {
        Self::new()
    }
}

/// A file's decoder.
// (One at a time, made once.)
#[allow(clippy::large_enum_variant)]
pub enum AudioDecoder<'a> {
    Wav(Wav<'a>),
    Flac(Flac<'a>),
    M4a(M4a<'a>),
}

/// File name extensions (without the dot) of the files [`AudioDecoder`] plays.
pub const EXTENSIONS: [&[u8]; 9] = [
    b"wav", b"aif", b"aiff", b"aifc", b"flac", b"m4a", b"m4b", b"mp4", b"aac",
];

/// Is this one of their names (any case)?
pub fn is_audio_name(name: &[u8]) -> bool {
    let ext = name.rsplit(|&b| b == b'.').next().unwrap_or(&[]);
    ext.len() < name.len() && EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

impl<'a> AudioDecoder<'a> {
    /// Do these first bytes of a file (12 or more) start one of these formats?
    pub fn knows(head: &[u8]) -> bool {
        let head = after_id3(head).1;
        head.starts_with(b"fLaC") || matches!(head.get(..4), Some(b"RIFF" | b"RF64" | b"FORM")) || M4a::knows(head)
    }

    /// The decoder for the file whose first bytes are `head` (a few KB at least), and where in `head` it goes on
    /// from; or why there is none, in words.
    pub fn open(head: &[u8], space: &'a mut Space) -> Result<(Self, usize), &'static str> {
        Self::open_with(head, space, Kernels::PLAIN)
    }

    /// [`AudioDecoder::open`] with the caller's own copies of AAC's inner loops.
    pub fn open_with(head: &[u8], space: &'a mut Space, kernels: Kernels) -> Result<(Self, usize), &'static str> {
        // Some programs put an MP3's tag before a FLAC file.
        let (skipped, head) = after_id3(head);
        let Space { work, out, pcm, mp4 } = space;
        let (decoder, start) = if head.starts_with(b"fLaC") {
            let ([a, b], [l, r]) = (work, out);
            let buffers = flac::Buffers {
                work: [a, b],
                out: [l, r],
            };
            let (f, start) = Flac::open(head, buffers).map_err(|e| match e {
                FlacError::NotFlac => "not a FLAC file this player reads",
                FlacError::Unsupported => "FLAC with more than 24 bits, or very long blocks",
            })?;
            (AudioDecoder::Flac(f), start)
        } else if M4a::knows(head) {
            let ([a, b], [l, r]) = (work, out);
            (AudioDecoder::M4a(M4a::open(head, mp4, [a, b], [l, r], kernels)?), 0)
        } else {
            let (w, start) = Wav::open(head, pcm).map_err(|e| match e {
                WavError::NotWav => "not a WAV, AIFF or FLAC file",
                WavError::Unsupported(_) => "compressed in a way this player doesn't read",
                WavError::NoData => "no samples found at its start",
            })?;
            (AudioDecoder::Wav(w), start)
        };
        Ok((decoder, skipped + start))
    }

    /// The format's name.
    pub fn format(&self) -> &'static str {
        match self {
            AudioDecoder::Wav(_) => "WAV/AIFF",
            AudioDecoder::Flac(_) => "FLAC",
            AudioDecoder::M4a(m) => m.format(),
        }
    }

    /// Is so much of it in few bytes that little need be waiting before it plays?
    pub fn is_small(&self) -> bool {
        matches!(self, AudioDecoder::M4a(m) if m.is_small())
    }

    /// Bits in a sample.
    pub fn bits(&self) -> usize {
        match self {
            AudioDecoder::Wav(w) => w.bits(),
            AudioDecoder::Flac(f) => f.info.bits as usize,
            AudioDecoder::M4a(m) => m.bits(),
        }
    }

    /// Damaged frames left out.
    pub fn damaged(&self) -> u32 {
        match self {
            AudioDecoder::Wav(_) => 0,
            AudioDecoder::Flac(f) => f.damaged,
            AudioDecoder::M4a(m) => m.damaged,
        }
    }
}

/// A comment of the file (`TITLE`, `ARTIST`), if its format has them and they are in `head`.
pub fn comment<'h>(head: &'h [u8], key: &str) -> Option<&'h [u8]> {
    let head = after_id3(head).1;
    if head.starts_with(b"fLaC") {
        flac::comment(head, key)
    } else {
        mp4::comment(head, key)
    }
}

/// The length of the ID3 tag at the start of `head`, and what follows it (a tag longer than `head` is left there).
fn after_id3(head: &[u8]) -> (usize, &[u8]) {
    let n = crate::mp3::id3_len(head);
    head.get(n..).map_or((0, head), |rest| (n, rest))
}

impl PushDecoder for AudioDecoder<'_> {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        match self {
            AudioDecoder::Wav(d) => d.decode(data),
            AudioDecoder::Flac(d) => d.decode(data),
            AudioDecoder::M4a(d) => d.decode(data),
        }
    }

    #[inline]
    fn frame(&self, channel: usize) -> &[f32] {
        match self {
            AudioDecoder::Wav(d) => d.frame(channel),
            AudioDecoder::Flac(d) => d.frame(channel),
            AudioDecoder::M4a(d) => d.frame(channel),
        }
    }

    fn channels(&self) -> usize {
        match self {
            AudioDecoder::Wav(d) => d.channels(),
            AudioDecoder::Flac(d) => d.channels(),
            AudioDecoder::M4a(d) => d.channels(),
        }
    }

    fn rate(&self) -> u32 {
        match self {
            AudioDecoder::Wav(d) => d.rate(),
            AudioDecoder::Flac(d) => d.rate(),
            AudioDecoder::M4a(d) => d.rate(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: ENG-12
    #[test]
    fn a_file_at_full_scale_isnt_cut_off() {
        // 16-bit mono WAV at 44.1 kHz: a square wave from one end of the range to the other.
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        file.extend_from_slice(&44_100u32.to_le_bytes());
        file.extend_from_slice(&88_200u32.to_le_bytes());
        file.extend_from_slice(b"\x02\0\x10\0data");
        file.extend_from_slice(&8_000u32.to_le_bytes());
        for i in 0..4_000 {
            let s = if i / 50 % 2 == 0 { i16::MAX } else { i16::MIN };
            file.extend_from_slice(&s.to_le_bytes());
        }
        let mut space = std::boxed::Box::new(Space::new());
        let (dec, start) = AudioDecoder::open(&file, &mut space).unwrap();
        let mut window = file.clone();
        let len = window.len();
        let mut player = crate::ogg::OggPlayer::new(&mut window, start, len, true, dec);
        let mut peak = 0.0_f32;
        for _ in 0..120 {
            let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
            player.render(&mut l, &mut r, PLAY_GAIN);
            peak = l.iter().fold(peak, |p, x| p.max(x.abs()));
        }
        // Loud, with room for a lossy format's peaks (1 dB above full scale).
        assert!(peak > 0.85 && peak * 1.12 < 1.0, "{peak}");
    }

    const FLAC: &[u8] = include_bytes!("../testdata/stereo16.flac");

    // REQ: ENG-12
    #[test]
    fn the_first_bytes_choose_the_decoder() {
        let mut space = Box::new(Space::new());
        let (d, start) = AudioDecoder::open(FLAC, &mut space).expect("flac");
        assert_eq!(
            (d.format(), d.rate(), d.channels(), d.bits(), start),
            ("FLAC", 44_100, 2, 16, 42)
        );
        // The same after an ID3 tag of 10 + 5 bytes.
        let mut tagged = b"ID3\x04\0\0\0\0\0\x05hello".to_vec();
        tagged.extend(FLAC);
        assert!(AudioDecoder::knows(&tagged));
        assert_eq!(comment(&tagged, "TITLE"), Some(&b"A Test"[..]));
        assert_eq!(AudioDecoder::open(&tagged, &mut space).map(|(_, s)| s).ok(), Some(57));
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xBB\0\0\0\x77\x01\0\x02\0\x10\0data".to_vec();
        wav.extend([4, 0, 0, 0, 0, 0x40, 0, 0xC0]);
        let (mut d, start) = AudioDecoder::open(&wav, &mut space).expect("wav");
        assert_eq!(
            (d.format(), d.rate(), d.channels(), d.bits(), start),
            ("WAV/AIFF", 48_000, 1, 16, 44)
        );
        assert_eq!(d.decode(&wav[44..]), (4, 2));
        assert_eq!(d.frame(0).get(..2), Some(&[0.5, -0.5][..]));
        assert!(!AudioDecoder::knows(b"OggS\0\0\0\0\0\0\0\0") && !AudioDecoder::knows(b""));
        assert!(AudioDecoder::open(b"\xFF\xFB\x90\x64", &mut space).is_err());
    }

    // REQ: ENG-12
    #[test]
    fn names_are_known_by_their_extension() {
        for n in ["a.wav", "b/c.FLAC", "d.Aiff", "e.aif", "f.aifc"] {
            assert!(is_audio_name(n.as_bytes()), "{n}");
        }
        for n in ["wav", "flac", "a.mp3", "a.wave", "a.flac.txt", ""] {
            assert!(!is_audio_name(n.as_bytes()), "{n}");
        }
    }
}

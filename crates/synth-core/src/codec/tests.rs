// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The AAC and Apple Lossless decoders, by files made from calculated sound (`testdata/README.md`).

use super::aac_tables::{Book, SCALE, SPECTRAL};
use super::sbr::{self, Sbr};
use super::sbr_tables::{FREQ, FREQ_FINE};
use super::{aac::FRAME, mp4};
use crate::audio::{AudioDecoder, Space, comment, is_audio_name};
use crate::flac::Bits;
use crate::ogg::{OggPlayer, PushDecoder};

const M4A: &[u8] = include_bytes!("../../testdata/sines.m4a");
const ADTS: &[u8] = include_bytes!("../../testdata/sines.aac");
const WALK16: &[u8] = include_bytes!("../../testdata/walk16.m4a");
const WALK24: &[u8] = include_bytes!("../../testdata/walk24.m4a");

/// All of a file's samples, left and right, given to the decoder at most `window` bytes at a time.
fn decode(d: &[u8], window: usize) -> (Vec<f32>, Vec<f32>, u32) {
    let mut space = Box::new(Space::new());
    let (mut dec, mut at) = AudioDecoder::open(d, &mut space).expect("opens");
    let (mut l, mut r) = (Vec::new(), Vec::new());
    while at < d.len() {
        let (used, n) = dec.decode(&d[at..d.len().min(at.saturating_add(window))]);
        if used == 0 {
            break;
        }
        at += used;
        l.extend(&dec.frame(0)[..n]);
        r.extend(&dec.frame(1)[..n]);
    }
    let damaged = dec.damaged();
    (l, r, damaged)
}

/// The size of the `hz` in `x`.
fn part(x: &[f32], hz: f32, rate: f32) -> f32 {
    let (mut c, mut s) = (0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let a = std::f32::consts::TAU * (hz * i as f32 / rate).fract();
        c += v * a.cos();
        s += v * a.sin();
    }
    2.0 * (c * c + s * s).sqrt() / x.len() as f32
}

// REQ: ENG-12
#[test]
fn every_code_is_complete() {
    let books: Vec<&Book> = SPECTRAL.into_iter().chain([&SCALE, &FREQ, &FREQ_FINE]).collect();
    for (i, b) in books.iter().enumerate() {
        let sum: u64 = b.words.iter().map(|w| 1 << (32 - w.1)).sum();
        assert_eq!(sum, 1 << 32, "book {i}");
        // Each word is found again.
        for &(word, len, symbol) in b.words {
            let d = word.to_be_bytes();
            let mut bits = Bits { data: &d, at: 0 };
            let got = super::aac_tables::symbol(&mut bits, b);
            assert_eq!((got, bits.at), (usize::from(symbol), usize::from(len)), "book {i}");
        }
    }
}

// REQ: ENG-12
#[test]
fn aac_gives_the_sines_it_was_made_from() {
    for (name, d) in [("m4a", M4A), ("aac", ADTS)] {
        let (l, r, damaged) = decode(d, usize::MAX);
        assert_eq!((l.len(), damaged), (14 * FRAME, 0), "{name}");
        // 100 ms after the encoder's delay: whole periods of both.
        let (l, r) = (&l[2048..2048 + 4400], &r[2048..2048 + 4400]);
        for (x, hz, size) in [(l, 441.0, 0.3), (r, 1102.5, 0.2)] {
            let got = part(x, hz, 44_100.0);
            assert!((got - size).abs() < 0.005, "{name} {hz}: {got}");
            let rest: f32 = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32 - got * got / 2.0;
            assert!(rest < 2e-5, "{name} {hz}: {rest} besides it");
        }
        assert!(part(r, 441.0, 44_100.0) < 0.002 && part(l, 1102.5, 44_100.0) < 0.002);
    }
}

// REQ: ENG-12
#[test]
fn aac_starts_a_sudden_sound_in_its_place() {
    let (l, _, _) = decode(M4A, usize::MAX);
    // The burst at 8000 (and the encoder's 1024; it keeps little of so high a sound): hardly any just before it.
    let high = |from: usize, n: usize| {
        let x = &l[from..from + n];
        x.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).powi(2)).sum::<f32>() / n as f32
    };
    let (burst, before) = (high(9024, 40), high(9024 - 600, 400));
    assert!(burst > 0.005 && before < burst / 1000.0, "{burst} {before}");
}

/// The number made by `walk` in the script that made `walk16.m4a` and `walk24.m4a`.
fn walk(n: usize, channels: usize, bits: u32) -> Vec<Vec<i32>> {
    let mut s = 1u32;
    let mut out = vec![Vec::new(); channels];
    for i in 0..n {
        for (c, out) in out.iter_mut().enumerate() {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let tri = (((i * (37 + c * 14)) % 4000) as i32 - 2000).abs() - 1000;
            out.push(if (3000..4500).contains(&i) {
                0
            } else {
                (tri * 8 + (s >> 26) as i32) << (bits - 16) | ((s >> 8) & ((1 << (bits - 16)) - 1)) as i32
            });
        }
    }
    out
}

// REQ: ENG-12
#[test]
fn apple_lossless_is_exact() {
    let (l, r, damaged) = decode(WALK16, usize::MAX);
    assert_eq!(damaged, 0);
    for (got, want) in [l, r].iter().zip(walk(6000, 2, 16)) {
        let got: Vec<i32> = got.iter().map(|v| (v * 32_768.0) as i32).collect();
        assert!(got == want);
    }
    let (l, r, _) = decode(WALK24, usize::MAX);
    let got: Vec<i32> = l.iter().map(|v| (v * 8_388_608.0) as i32).collect();
    assert!(got == walk(5000, 1, 24)[0]);
    assert_eq!(l, r, "mono is heard on both sides");
}

// REQ: ENG-12
#[test]
fn an_index_at_the_end_is_found_and_used_first() {
    // These files have it there. A window that ends in the sound only says where to look.
    let (at, end) = mp4::locate(M4A).expect("found");
    assert_eq!(&M4A[at as usize + 4..][..4], b"moov");
    assert_eq!(end, M4A.len() as u64);
    assert_eq!(mp4::locate(&M4A[..1000]), Some((at, u64::MAX)));
    assert_eq!(mp4::locate(ADTS), None);
    let mut space = Box::new(Space::new());
    let no = AudioDecoder::open(&M4A[..1000], &mut space).map(|_| ());
    assert_eq!(no, Err("its index is at its end: it plays from a card only"));
    // Opened with the index alone, played from the start.
    let index = &M4A[at as usize..];
    assert_eq!(comment(index, "TITLE"), Some(&b"A Test"[..]));
    assert_eq!(comment(index, "ARTIST"), Some(&b"Nobody"[..]));
    let (dec, start) = AudioDecoder::open(index, &mut space).expect("opens");
    assert_eq!((dec.format(), dec.rate(), dec.channels(), start), ("AAC", 44_100, 2, 0));
    let mut window = vec![0; 3000];
    let mut file = M4A;
    let mut player = OggPlayer::new(&mut window, 0, 0, false, dec);
    let mut heard = Vec::new();
    while !player.ended() {
        if player.space() > 0 {
            player.fill(|to| {
                let n = to.len().min(file.len()).min(700);
                to[..n].copy_from_slice(&file[..n]);
                file = &file[n..];
                n
            });
        }
        let (mut l, mut r) = ([0.0; 32], [0.0; 32]);
        player.render(&mut l, &mut r, 1.0);
        heard.extend(l);
        assert!(heard.len() < 20_000);
    }
    assert_eq!((player.frames, player.decoder().damaged()), (14, 0));
    assert!((part(&heard[3000..3000 + 4800], 441.0, 48_000.0) - 0.3).abs() < 0.01);
}

// REQ: ENG-12
#[test]
fn a_file_without_a_list_of_chunks_plays_as_it_lies() {
    let whole = decode(M4A, usize::MAX).0;
    let mut d = M4A.to_vec();
    let at = d.windows(4).position(|w| w == b"stco").expect("a list");
    d[at..at + 4].copy_from_slice(b"free");
    assert!(decode(&d, usize::MAX).0 == whole);
    // A window that cuts packets gives the same.
    assert!(decode(&d, 900).0 == whole && decode(M4A, 900).0 == whole);
}

// REQ: ENG-12
#[test]
fn a_protected_file_says_so() {
    let mut d = M4A.to_vec();
    let at = d.windows(4).position(|w| w == b"mp4a").expect("a description");
    d[at..at + 4].copy_from_slice(b"drms");
    let mut space = Box::new(Space::new());
    assert_eq!(AudioDecoder::open(&d, &mut space).map(|_| ()), Err("copy-protected"));
}

// REQ: ENG-12
#[test]
fn damaged_files_end_and_stay_in_range() {
    let mut s = 7u32;
    let mut random = move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (s >> 8) as usize
    };
    for d in [M4A, ADTS, WALK16, WALK24] {
        for k in 0..60 {
            let mut d = d.to_vec();
            for _ in 0..1 + random() % 12 {
                let at = random() % d.len();
                d[at] = random() as u8;
            }
            if k % 4 == 0 {
                d.truncate(random() % d.len());
            }
            let mut space = Box::new(Space::new());
            let Ok((mut dec, mut at)) = AudioDecoder::open(&d, &mut space) else {
                continue;
            };
            let mut steps = 0;
            while at < d.len() {
                let (used, n) = dec.decode(&d[at..]);
                if used == 0 {
                    break;
                }
                at += used;
                steps += 1;
                assert!(at <= d.len() && steps < 10_000);
                assert!(dec.frame(0)[..n].iter().all(|v| v.abs() <= 1.0));
            }
        }
    }
}

// REQ: ENG-12
#[test]
fn an_mp3_is_not_taken_for_an_aac_stream() {
    let mp3 = include_bytes!("../../testdata/washington_post.mp3");
    for from in [0, 5_000, 100_001] {
        assert!(!AudioDecoder::knows(&mp3[from..from + 65_536]), "{from}");
    }
    assert!(AudioDecoder::knows(ADTS) && AudioDecoder::knows(&ADTS[100..]));
    for n in ["a.m4a", "b.M4B", "c.mp4", "d.aac"] {
        assert!(is_audio_name(n.as_bytes()), "{n}");
    }
}

/// Writes bits, most significant first.
#[derive(Default)]
struct Writer(Vec<bool>);

impl Writer {
    fn put(&mut self, n: usize, v: u32) {
        self.0.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    }

    fn word(&mut self, b: &Book, symbol: usize) {
        let w = b.words.iter().find(|w| usize::from(w.2) == symbol).expect("a word");
        self.put(usize::from(w.1), w.0 >> (32 - w.1));
    }

    fn bytes(&self) -> Vec<u8> {
        let byte = |c: &[bool]| c.iter().enumerate().fold(0, |v, (i, &b)| v | u8::from(b) << (7 - i));
        self.0.chunks(8).map(byte).collect()
    }
}

/// White noise at 22.05 kHz made to 44.1 kHz with one flat envelope of loudness `level` (in 1.5 dB steps), and a tone
/// in the replicated band `tone`. The last of some packets.
fn extended(level: Option<u32>, tone: Option<usize>) -> (Vec<f32>, Vec<f32>) {
    let mut space = Box::new(sbr::Space::new());
    space.set_up();
    let mut s = Sbr::new(44_100, crate::codec::Kernels::PLAIN);
    let mut w = Writer::default();
    // The header: start code 5, stop code 9, the rest as it is when left out.
    w.put(1, 1);
    for (n, v) in [(1, 1), (4, 5), (4, 9), (3, 0), (2, 0), (2, 0)] {
        w.put(n, v);
    }
    // No more data; one fixed envelope in fine bands, nothing over time.
    for (n, v) in [(1, 0), (2, 0), (2, 0), (1, 1), (2, 0)] {
        w.put(n, v);
    }
    let layout = Sbr::bands_of(5, 9, 44_100).expect("a layout");
    let (bands, noises) = (layout.0.len() - 1, layout.1);
    w.put(2 * noises, 0);
    w.put(7, level.unwrap_or(0));
    for _ in 1..bands {
        w.word(&FREQ_FINE, 60);
    }
    // As little noise as can be.
    w.put(5, 30);
    for _ in 1..noises {
        w.word(&FREQ, 31);
    }
    w.put(1, u32::from(tone.is_some()));
    if let Some(t) = tone {
        (0..bands).for_each(|i| w.put(1, u32::from(i == t)));
    }
    w.put(16, 0);
    let data = w.bytes();
    let mut seed = 1u32;
    let mut input = Vec::new();
    let mut out = vec![0.0; 2 * FRAME];
    let mut all = Vec::new();
    for _ in 0..8 {
        for v in out.iter_mut().take(FRAME) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *v = seed as i32 as f32 / 2.0f32.powi(31) * 0.1;
        }
        input.extend(&out[..FRAME]);
        if level.is_some() {
            s.read(&mut Bits { data: &data, at: 0 }, false, false, &mut space);
            assert!(s.seen);
        }
        s.extend(&mut [&mut out[..]], &mut space);
        all.extend(&out);
    }
    (input, all)
}

/// The power of `x` between two frequencies (of 44.1 kHz), by whole-window sines 172 Hz apart.
fn power(x: &[f32], from: f32, to: f32) -> f32 {
    let x = &x[x.len() - 4096..];
    let mut sum = 0.0;
    let mut hz = from;
    while hz < to {
        sum += part(x, hz, 44_100.0).powi(2);
        hz += 44_100.0 / 1024.0;
    }
    sum
}

// REQ: ENG-12
#[test]
fn he_aac_fills_the_upper_octave_as_loud_as_it_is_told() {
    // Nothing said: the same sound at twice the rate, 289 samples late (the filter banks) and 384 (the copying).
    let (input, plain) = extended(None, None);
    let late = (0..1200)
        .max_by_key(|&d| {
            let sum: f32 = (2000..4000).map(|i| input[i] * plain[2 * i + d]).sum();
            (sum * 1e6) as i32
        })
        .expect("some");
    let (mut error, mut size) = (0.0, 0.0);
    for i in 2000..4000 {
        error += (input[i] - plain[2 * i + late]).powi(2);
        size += input[i].powi(2);
    }
    assert!(error < size * 1e-3, "{late}: {error} of {size}");
    assert!(power(&plain, 12_000.0, 15_000.0) < 1e-3 * power(&plain, 5_000.0, 8_000.0));
    // Two envelopes 6 dB apart (4 steps of 1.5 dB): the top follows, the bottom stays.
    let (a, b) = (extended(Some(32), None).1, extended(Some(36), None).1);
    let (low_a, low_b) = (power(&a, 500.0, 3_000.0), power(&b, 500.0, 3_000.0));
    assert!((low_a / low_b - 1.0).abs() < 1e-3, "{low_a} {low_b}");
    let ratio = power(&b, 9_000.0, 13_000.0) / power(&a, 9_000.0, 13_000.0);
    assert!((ratio - 4.0).abs() < 0.1, "{ratio}");
}

// REQ: ENG-12
#[test]
fn he_aac_adds_a_tone_in_the_middle_of_its_band() {
    let edges = Sbr::bands_of(5, 9, 44_100).expect("a layout").0;
    let i = edges.len() / 2;
    let x = extended(Some(24), Some(i)).1;
    let middle = (usize::from(edges[i]) + usize::from(edges[i + 1])) / 2;
    let hz = (middle as f32 + 0.5) * 44_100.0 / 128.0;
    let x = &x[x.len() - 8192..];
    let tone = part(x, hz, 44_100.0);
    for off in [-400.0, -200.0, 200.0, 400.0] {
        assert!(part(x, hz + off, 44_100.0) < tone / 8.0, "{off}");
    }
}

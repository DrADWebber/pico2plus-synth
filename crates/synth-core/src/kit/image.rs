// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A drum kit as a SoundFont image (SPEC §16.5, PLAN M8.28, REQ DRM-1): a one-preset percussion font (bank 128,
//! program 0) that [`crate::sf2::Font::parse`] reads and the SF2 synth plays, so channel 10 plays the kit. The caller
//! feeds the samples role by role, in pieces of any size (the board streams each WAV from the card), straight into
//! the caller's buffer; besides that buffer only one small record per role is kept.
//!
//! Layout (SoundFont 2.01): `RIFF sfbk` { `LIST INFO` { ifil 2.01, isng, INAM = the kit's name }, `LIST sdta`
//! { smpl: the samples one after another, 46 zero frames after each }, `LIST pdta` { phdr, pbag, pmod, pgen, inst,
//! ibag, imod, igen, shdr } }. One preset `Kit` with one zone on instrument 0; that instrument has one zone per
//! role, in the order the samples were given, each zone on its own sample.

use super::{ROLES, Role};
use crate::dsp::fastmath::clamp;
use crate::sf2::op;

/// Zero frames after each sample (SF2 2.01: interpolation reads past a sample's end).
pub const PAD_FRAMES: u32 = 46;
/// The lowest sample rate taken (SPEC §16.5: 8–96 kHz).
pub const MIN_RATE: u32 = 8_000;
/// The highest sample rate taken.
pub const MAX_RATE: u32 = 96_000;
/// The longest kit name kept in `INAM`, in bytes (then one or two NULs: a chunk's length is even).
pub const NAME_MAX: usize = 63;

/// Record sizes in bytes (SF2 2.01 §7).
const PHDR: usize = 38;
const BAG: usize = 4;
const MOD: usize = 10;
const GEN: usize = 4;
const INST: usize = 22;
const SHDR: usize = 46;

/// What went wrong. The call that returns an error writes nothing and changes nothing, except where its line says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// The buffer can't hold what the call must write.
    TooSmall,
    /// The role already has a sample in this image.
    RoleTwice,
    /// A sample rate outside `MIN_RATE..=MAX_RATE`.
    BadRate,
    /// A call out of order: `start_sample` while a sample is open; `push`, `end_sample` or `cancel_sample` with none
    /// open; `finish` with one open.
    Order,
    /// `end_sample` with no frames pushed: the sample is dropped (its role stays free).
    EmptySample,
    /// `finish` with no samples.
    NoSamples,
}

/// One role's sample: where it is in `smpl` (frames) and its zone's settings in SF2 units.
#[derive(Clone, Copy, Debug)]
struct Entry {
    role: Role,
    start: u32,
    end: u32,
    rate: u32,
    attenuation: i16,
    pan: i16,
    tune: i16,
}

const NO_ENTRY: Entry = Entry {
    role: Role::Kick,
    start: 0,
    end: 0,
    rate: 0,
    attenuation: 0,
    pan: 0,
    tune: 0,
};

/// Writes a kit's SF2 image into a buffer: [`KitImage::begin`], then for each role [`KitImage::start_sample`],
/// [`KitImage::push`] any number of times and [`KitImage::end_sample`], then [`KitImage::finish`].
pub struct KitImage<'a> {
    out: &'a mut [u8],
    /// Where the sample data starts in `out`.
    data: usize,
    /// Frames in `smpl` so far (the finished samples and their pads).
    frames: u32,
    entries: [Entry; ROLES],
    count: usize,
    open: Option<Entry>,
}

/// `initialAttenuation` (centibels) from a level in dB: 10 × −dB, rounded, 0..=240. A positive level plays at 0 dB
/// (SF2 attenuation can't be negative); NaN plays at 0 dB.
fn centibels(level_db: f32) -> i16 {
    libm::roundf(clamp(-10.0 * level_db, 0.0, 240.0)) as i16
}

/// `pan` (0.1 % units, −500 = left) from −1..1 (clamped; NaN is the centre).
fn pan_units(pan: f32) -> i16 {
    if pan.is_nan() {
        return 0;
    }
    libm::roundf(clamp(pan, -1.0, 1.0) * 500.0) as i16
}

/// A zone's generators (number, amount) in the order they are written: key range first, sample ID last
/// (SF2 2.01 §8.1). The exclusive class is left out when it is 0 (see [`kept`]).
fn zone_gens(e: &Entry, sample: u16) -> [(u16, u16); 8] {
    let key = u16::from(e.role.key());
    [
        (op::KEY_RANGE as u16, key | key << 8),
        (op::PAN as u16, e.pan as u16),
        (op::ATTENUATION as u16, e.attenuation as u16),
        (op::COARSE_TUNE as u16, e.tune as u16),
        (op::SAMPLE_MODES as u16, 0),
        (op::EXCLUSIVE_CLASS as u16, e.role.choke_group()),
        (op::ROOT_KEY as u16, key),
        (op::SAMPLE_ID as u16, sample),
    ]
}

/// Whether a generator of [`zone_gens`] is written.
fn kept(g: &(u16, u16)) -> bool {
    g.0 != op::EXCLUSIVE_CLASS as u16 || g.1 != 0
}

/// How many generators [`zone_gens`] writes for `e`.
fn gen_count(e: &Entry) -> usize {
    zone_gens(e, 0).iter().filter(|g| kept(g)).count()
}

/// Writes `b` at `at`; `TooSmall` if it doesn't fit.
fn put(out: &mut [u8], at: usize, b: &[u8]) -> Result<(), ImageError> {
    let d = out.get_mut(at..at + b.len()).ok_or(ImageError::TooSmall)?;
    d.copy_from_slice(b);
    Ok(())
}

fn put32(out: &mut [u8], at: usize, v: u32) -> Result<(), ImageError> {
    put(out, at, &v.to_le_bytes())
}

/// Writes one after another (the room has been checked before).
struct Cursor<'b> {
    out: &'b mut [u8],
    at: usize,
}

impl Cursor<'_> {
    fn bytes(&mut self, b: &[u8]) {
        if let Some(d) = self.out.get_mut(self.at..self.at + b.len()) {
            d.copy_from_slice(b);
        }
        self.at += b.len();
    }
    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    /// A 20-byte name field: at most 19 bytes, then NULs.
    fn name(&mut self, s: &[u8]) {
        let mut b = [0u8; 20];
        for (d, c) in b.iter_mut().zip(s.iter().take(19)) {
            *d = *c;
        }
        self.bytes(&b);
    }
    fn chunk(&mut self, id: &[u8; 4], len: usize) {
        self.bytes(id);
        self.u32(len as u32);
    }
}

impl<'a> KitImage<'a> {
    /// Starts an image in `out` for the kit `name` (its first `NAME_MAX` bytes are kept). `TooSmall` if `out` can't
    /// hold the header.
    pub fn begin(out: &'a mut [u8], name: &str) -> Result<KitImage<'a>, ImageError> {
        let name = name.as_bytes();
        let name = name.get(..NAME_MAX).unwrap_or(name);
        // INAM: the name and one or two NULs (an even length).
        let inam = (name.len() + 2) & !1;
        let data = 80 + inam;
        let head = out.get_mut(..data).ok_or(ImageError::TooSmall)?;
        head.fill(0);
        put(head, 0, b"RIFF")?;
        put(head, 8, b"sfbkLIST")?;
        put32(head, 16, 40 + inam as u32)?;
        put(head, 20, b"INFOifil\x04\0\0\0\x02\0\x01\0isng\x08\0\0\0EMU8000\0INAM")?;
        put32(head, 56, inam as u32)?;
        put(head, 60, name)?;
        put(head, 60 + inam, b"LIST")?;
        put(head, 68 + inam, b"sdtasmpl")?;
        Ok(KitImage {
            out,
            data,
            frames: 0,
            entries: [NO_ENTRY; ROLES],
            count: 0,
            open: None,
        })
    }

    /// Opens `role`'s sample: its rate in Hz, its level in dB (−24..0; above 0 plays at 0), its pan (−1 left .. 1
    /// right) and its tuning in semitones (−24..24).
    pub fn start_sample(&mut self, role: Role, rate: u32, level_db: f32, pan: f32, tune: i8) -> Result<(), ImageError> {
        if self.open.is_some() {
            return Err(ImageError::Order);
        }
        if self.entries.iter().take(self.count).any(|e| e.role == role) {
            return Err(ImageError::RoleTwice);
        }
        if !(MIN_RATE..=MAX_RATE).contains(&rate) {
            return Err(ImageError::BadRate);
        }
        self.open = Some(Entry {
            role,
            start: self.frames,
            end: self.frames,
            rate,
            attenuation: centibels(level_db),
            pan: pan_units(pan),
            tune: i16::from(tune.clamp(-24, 24)),
        });
        Ok(())
    }

    /// Adds frames to the open sample (all of them, or none and `TooSmall`).
    pub fn push(&mut self, frames: &[i16]) -> Result<(), ImageError> {
        let Some(e) = self.open.as_mut() else {
            return Err(ImageError::Order);
        };
        let at = self.data + 2 * e.end as usize;
        let d = self
            .out
            .get_mut(at..at + 2 * frames.len())
            .ok_or(ImageError::TooSmall)?;
        for (b, x) in d.as_chunks_mut::<2>().0.iter_mut().zip(frames) {
            *b = x.to_le_bytes();
        }
        e.end += frames.len() as u32;
        Ok(())
    }

    /// Closes the open sample: writes its 46 zero frames and keeps its zone. On `TooSmall` the sample stays open
    /// (`cancel_sample` drops it).
    pub fn end_sample(&mut self) -> Result<(), ImageError> {
        let Some(e) = self.open else {
            return Err(ImageError::Order);
        };
        if e.end == e.start {
            self.open = None;
            return Err(ImageError::EmptySample);
        }
        let at = self.data + 2 * e.end as usize;
        let pad = self
            .out
            .get_mut(at..at + 2 * PAD_FRAMES as usize)
            .ok_or(ImageError::TooSmall)?;
        pad.fill(0);
        // Can't fail: each role once, so at most ROLES entries.
        let slot = self.entries.get_mut(self.count).ok_or(ImageError::RoleTwice)?;
        *slot = e;
        self.count += 1;
        self.frames = e.end + PAD_FRAMES;
        self.open = None;
        Ok(())
    }

    /// Drops the open sample (its frames are written over by the next); its role stays free.
    pub fn cancel_sample(&mut self) -> Result<(), ImageError> {
        self.open.take().map(|_| ()).ok_or(ImageError::Order)
    }

    /// Writes `pdta` after the samples and the chunk sizes; returns the image's length in bytes.
    pub fn finish(self) -> Result<usize, ImageError> {
        if self.open.is_some() {
            return Err(ImageError::Order);
        }
        let zones = self.entries.get(..self.count).unwrap_or(&[]);
        if zones.is_empty() {
            return Err(ImageError::NoSamples);
        }
        let n = zones.len();
        let gens: usize = zones.iter().map(gen_count).sum();
        let body = 4
            + 9 * 8
            + 2 * PHDR
            + 2 * BAG
            + MOD
            + 2 * GEN
            + 2 * INST
            + (n + 1) * BAG
            + MOD
            + (gens + 1) * GEN
            + (n + 1) * SHDR;
        let smpl = 2 * self.frames as usize;
        let pdta = self.data + smpl;
        let end = pdta + 8 + body;
        if end > self.out.len() {
            return Err(ImageError::TooSmall);
        }
        let mut c = Cursor {
            out: self.out,
            at: pdta,
        };
        c.bytes(b"LIST");
        c.u32(body as u32);
        c.bytes(b"pdta");
        // Presets: "Kit" (program 0, bank 128, bag 0), then the terminal record EOP.
        c.chunk(b"phdr", 2 * PHDR);
        c.name(b"Kit");
        c.u16(0);
        c.u16(128);
        c.u16(0);
        c.bytes(&[0; 12]);
        c.name(b"EOP");
        c.u16(0);
        c.u16(0);
        c.u16(1);
        c.bytes(&[0; 12]);
        // The preset's one zone: generator 0, no modulators; then the terminal bag.
        c.chunk(b"pbag", 2 * BAG);
        c.u16(0);
        c.u16(0);
        c.u16(1);
        c.u16(0);
        c.chunk(b"pmod", MOD);
        c.bytes(&[0; MOD]);
        // Its generator: instrument 0; then the terminal generator.
        c.chunk(b"pgen", 2 * GEN);
        c.u16(op::INSTRUMENT as u16);
        c.u16(0);
        c.u32(0);
        // The instrument (bag 0), then the terminal record EOI (bag n).
        c.chunk(b"inst", 2 * INST);
        c.name(b"Kit");
        c.u16(0);
        c.name(b"EOI");
        c.u16(n as u16);
        // A bag per zone: where its generators start; then the terminal bag.
        c.chunk(b"ibag", (n + 1) * BAG);
        let mut g = 0;
        for e in zones {
            c.u16(g);
            c.u16(0);
            g += gen_count(e) as u16;
        }
        c.u16(g);
        c.u16(0);
        c.chunk(b"imod", MOD);
        c.bytes(&[0; MOD]);
        c.chunk(b"igen", (gens + 1) * GEN);
        for (i, e) in zones.iter().enumerate() {
            for (number, amount) in zone_gens(e, i as u16).iter().filter(|g| kept(g)) {
                c.u16(*number);
                c.u16(*amount);
            }
        }
        c.u32(0);
        // Sample headers (unlooped: the loop is the whole sample), then the terminal record EOS.
        c.chunk(b"shdr", (n + 1) * SHDR);
        for e in zones {
            c.name(e.role.name().as_bytes());
            c.u32(e.start);
            c.u32(e.end);
            c.u32(e.start);
            c.u32(e.end);
            c.u32(e.rate);
            c.bytes(&[e.role.key(), 0]);
            c.u16(0);
            c.u16(1);
        }
        c.name(b"EOS");
        c.bytes(&[0; SHDR - 20]);
        // The sizes left open: RIFF, the sdta list, smpl.
        let (out, data) = (c.out, self.data);
        put32(out, 4, (end - 8) as u32)?;
        put32(out, data - 16, (12 + smpl) as u32)?;
        put32(out, data - 4, smpl as u32)?;
        Ok(end)
    }
}

/// The roles a kit image plays (bit [`Role::index`]): those whose key finds a zone in the font's first preset. For
/// [`super::play::gen_key`] (SPEC §16.12) and the drum machine's greyed rows.
pub fn roles_of(font: &crate::sf2::Font) -> u32 {
    let mut has = 0;
    for r in Role::ALL {
        let mut found = false;
        font.each_zone_of(0, r.key(), 100, true, |_| found = true);
        if found {
            has |= 1 << r.index();
        }
    }
    has
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sf2::synth::Sf2Synth;
    use crate::sf2::{Font, MAX_ZONES, Zone};
    use crate::{BLOCK, SAMPLE_RATE};

    /// One role's sample for `build`: role, rate, level (dB), pan, tune (semitones), frames.
    type Sound = (Role, u32, f32, f32, i8, Vec<i16>);

    /// The image of a kit `name` with `sounds`, each pushed in one piece.
    fn build(name: &str, sounds: &[Sound]) -> Vec<u8> {
        let mut buf = vec![0u8; 1 << 20];
        let mut k = KitImage::begin(&mut buf, name).unwrap();
        for (role, rate, level, pan, tune, frames) in sounds {
            k.start_sample(*role, *rate, *level, *pan, *tune).unwrap();
            k.push(frames).unwrap();
            k.end_sample().unwrap();
        }
        let n = k.finish().unwrap();
        buf.truncate(n);
        buf
    }

    /// `n` frames of a sine of `hz` at `rate`, amplitude 16000.
    fn sine(hz: f32, rate: u32, n: usize) -> Vec<i16> {
        (0..n)
            .map(|i| (16_000.0 * (2.0 * core::f32::consts::PI * hz * i as f32 / rate as f32).sin()) as i16)
            .collect()
    }

    /// A role at 0 dB, centre, untuned, with a sine.
    fn plain(role: Role, hz: f32, rate: u32, secs: f32) -> Sound {
        (role, rate, 0.0, 0.0, 0, sine(hz, rate, (secs * rate as f32) as usize))
    }

    /// Renders `secs` of the image through the SF2 synth, playing `notes` (seconds, key) on channel 10 at velocity
    /// 127; (left, right).
    fn play(img: &[u8], notes: &[(f32, u8)], secs: f32) -> (Vec<f32>, Vec<f32>) {
        let mut s = Sf2Synth::new(Font::parse(img).unwrap());
        let (mut l, mut r) = (Vec::new(), Vec::new());
        let blocks = (secs * SAMPLE_RATE) as usize / BLOCK;
        for b in 0..blocks {
            let t = (b * BLOCK) as f32 / SAMPLE_RATE;
            for &(at, key) in notes {
                if at <= t && at > t - BLOCK as f32 / SAMPLE_RATE {
                    s.handle(0x99, key, 127);
                }
            }
            let (mut a, mut c) = ([0.0; BLOCK], [0.0; BLOCK]);
            s.render(&mut a, &mut c);
            l.extend(a);
            r.extend(c);
        }
        (l, r)
    }

    /// Frequency by upward zero crossings.
    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        if ups.len() < 2 {
            return 0.0;
        }
        (ups.len() - 1) as f32 * SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn le16(d: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([d[at], d[at + 1]])
    }

    fn le32(d: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
    }

    /// The body of chunk `id` inside the image's `pdta` list.
    fn pdta_chunk<'a>(img: &'a [u8], id: &[u8; 4]) -> &'a [u8] {
        let mut at = img.windows(4).position(|w| w == b"pdta").unwrap() + 4;
        while at + 8 <= img.len() {
            let len = le32(img, at + 4) as usize;
            if &img[at..at + 4] == id {
                return &img[at + 8..at + 8 + len];
            }
            at += 8 + len;
        }
        panic!("no chunk {id:?}");
    }

    /// The one zone key `key` reaches in the kit preset.
    fn zone(font: &Font<'_>, key: u8) -> Zone {
        let mut out = [Zone {
            gens: [0; crate::sf2::op::COUNT],
            sample: Default::default(),
        }; MAX_ZONES];
        assert_eq!(font.zones(0, key, 127, &mut out), 1, "key {key}");
        out[0]
    }

    // REQ: DRM-1
    #[test]
    fn the_header_is_byte_exact() {
        let img = build("DMX", &[(Role::Kick, 44_100, 0.0, 0.0, 0, vec![1, -1, 2, -2])]);
        assert_eq!(img.len(), 556);
        let mut want = Vec::new();
        want.extend_from_slice(b"RIFF");
        want.extend_from_slice(&548u32.to_le_bytes());
        want.extend_from_slice(b"sfbkLIST");
        want.extend_from_slice(&44u32.to_le_bytes());
        want.extend_from_slice(b"INFOifil\x04\0\0\0\x02\0\x01\0isng\x08\0\0\0EMU8000\0INAM\x04\0\0\0DMX\0");
        want.extend_from_slice(b"LIST");
        want.extend_from_slice(&112u32.to_le_bytes());
        want.extend_from_slice(b"sdtasmpl");
        want.extend_from_slice(&100u32.to_le_bytes());
        want.extend_from_slice(&[1, 0, 0xFF, 0xFF, 2, 0, 0xFE, 0xFF]);
        want.extend_from_slice(&[0; 92]);
        want.extend_from_slice(b"LIST");
        want.extend_from_slice(&364u32.to_le_bytes());
        want.extend_from_slice(b"pdtaphdr");
        want.extend_from_slice(&76u32.to_le_bytes());
        assert_eq!(&img[..want.len()], &want[..]);
    }

    // REQ: DRM-1
    #[test]
    fn the_kit_name_is_cut_and_padded() {
        let kick = || (Role::Kick, 44_100, 0.0, 0.0, 0, vec![5; 8]);
        let img = build("DMX1", &[kick()]);
        assert_eq!(le32(&img, 16), 46);
        assert_eq!(le32(&img, 56), 6);
        assert_eq!(&img[60..70], b"DMX1\0\0LIST");
        assert_eq!(le16(&img, 86), 5, "the first frame");
        let img = build("", &[kick()]);
        assert_eq!(le32(&img, 56), 2);
        assert_eq!(&img[60..66], b"\0\0LIST");
        let long = "a".repeat(70);
        let img = build(&long, &[kick()]);
        assert_eq!(le32(&img, 16), 104);
        assert_eq!(le32(&img, 56), 64);
        assert!(img[60..123].iter().all(|&b| b == b'a'));
        assert_eq!(&img[123..128], b"\0LIST");
        Font::parse(&img).unwrap();
    }

    // REQ: DRM-1
    #[test]
    fn the_pdta_records_are_byte_exact() {
        let img = build(
            "T",
            &[
                (Role::Kick, 44_100, -6.0, 0.5, -2, vec![7; 10]),
                (Role::HatO, 22_050, 0.0, 0.0, 0, vec![9; 6]),
            ],
        );
        let phdr = pdta_chunk(&img, b"phdr");
        assert_eq!(phdr.len(), 76);
        assert_eq!(&phdr[..20], b"Kit\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        assert_eq!((le16(phdr, 20), le16(phdr, 22), le16(phdr, 24)), (0, 128, 0));
        assert_eq!(&phdr[38..41], b"EOP");
        assert_eq!((le16(phdr, 58), le16(phdr, 60), le16(phdr, 62)), (0, 0, 1));
        assert!(
            phdr[26..38]
                .iter()
                .chain(&phdr[41..58])
                .chain(&phdr[64..])
                .all(|&b| b == 0)
        );
        assert_eq!(pdta_chunk(&img, b"pbag"), &[0, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(pdta_chunk(&img, b"pmod"), &[0; 10]);
        assert_eq!(pdta_chunk(&img, b"pgen"), &[41, 0, 0, 0, 0, 0, 0, 0]);
        let inst = pdta_chunk(&img, b"inst");
        assert_eq!(inst.len(), 44);
        assert_eq!((&inst[..4], le16(inst, 20)), (&b"Kit\0"[..], 0));
        assert_eq!((&inst[22..26], le16(inst, 42)), (&b"EOI\0"[..], 2));
        assert_eq!(pdta_chunk(&img, b"ibag"), &[0, 0, 0, 0, 7, 0, 0, 0, 15, 0, 0, 0]);
        assert_eq!(pdta_chunk(&img, b"imod"), &[0; 10]);
        let igen = pdta_chunk(&img, b"igen");
        let gens: Vec<(u16, u16)> = (0..igen.len() / 4)
            .map(|i| (le16(igen, 4 * i), le16(igen, 4 * i + 2)))
            .collect();
        assert_eq!(
            gens,
            vec![
                (43, 0x2424),
                (17, 250),
                (48, 60),
                (51, 0xFFFE),
                (54, 0),
                (58, 36),
                (53, 0),
                (43, 0x2E2E),
                (17, 0),
                (48, 0),
                (51, 0),
                (54, 0),
                (57, 1),
                (58, 46),
                (53, 1),
                (0, 0),
            ]
        );
        let shdr = pdta_chunk(&img, b"shdr");
        assert_eq!(shdr.len(), 138);
        let fields = |h: &[u8]| {
            (
                [le32(h, 20), le32(h, 24), le32(h, 28), le32(h, 32), le32(h, 36)],
                [h[40], h[41]],
                [le16(h, 42), le16(h, 44)],
            )
        };
        assert_eq!(&shdr[..20], b"kick\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        assert_eq!(fields(&shdr[..46]), ([0, 10, 0, 10, 44_100], [36, 0], [0, 1]));
        assert_eq!(&shdr[46..52], b"hat_o\0");
        assert_eq!(fields(&shdr[46..92]), ([56, 62, 56, 62, 22_050], [46, 0], [0, 1]));
        assert_eq!(&shdr[92..96], b"EOS\0");
        assert!(shdr[96..].iter().all(|&b| b == 0));
    }

    // REQ: DRM-1
    #[test]
    fn the_image_parses_as_one_drum_preset() {
        let img = build(
            "Three",
            &[
                (Role::Kick, 44_100, 0.0, 0.0, 0, vec![100; 30]),
                (Role::Snare, 44_100, 0.0, 0.0, 0, vec![200; 20]),
                (Role::HatC, 22_050, 0.0, 0.0, 0, vec![300; 10]),
            ],
        );
        let font = Font::parse(&img).unwrap();
        assert_eq!(font.presets(), 1);
        assert_eq!(font.preset_info(0), (&b"Kit"[..], 0, 128));
        assert_eq!(font.preset(128, 0), Some(0));
        assert_eq!(font.preset(128, 16), Some(0), "every kit program falls back to it");
        assert_eq!(font.frames(), 30 + 20 + 10 + 3 * 46);
        let smpl = font.samples();
        let frame = |i: usize| le16(smpl, 2 * i) as i16;
        assert_eq!((frame(0), frame(29), frame(30), frame(75)), (100, 100, 0, 0));
        assert_eq!((frame(76), frame(95), frame(96), frame(141)), (200, 200, 0, 0));
        assert_eq!((frame(142), frame(151), frame(152), frame(197)), (300, 300, 0, 0));
        for (key, start, end, rate) in [(36, 0, 30, 44_100), (38, 76, 96, 44_100), (42, 142, 152, 22_050)] {
            let z = zone(&font, key);
            assert_eq!(
                (z.sample.start, z.sample.end, z.sample.rate, z.sample.pitch),
                (start, end, rate, key)
            );
        }
        let mut out = [zone(&font, 36); MAX_ZONES];
        assert_eq!(font.zones(0, 37, 127, &mut out), 0, "rim: not in this kit");
        assert_eq!(font.zones(0, 60, 127, &mut out), 0);
    }

    // REQ: DRM-1
    #[test]
    fn level_pan_and_tune_become_generators() {
        use crate::sf2::op;
        let s = |role, level, pan, tune| (role, 32_000, level, pan, tune, vec![1; 4]);
        let img = build(
            "G",
            &[
                s(Role::Kick, -2.96, 0.2019, 30),
                s(Role::Snare, -30.0, -1.5, -30),
                s(Role::Rim, 6.0, f32::NAN, 0),
                s(Role::Clap, f32::NAN, 1.0, 5),
                s(Role::HatP, -24.0, -0.004, -1),
            ],
        );
        let font = Font::parse(&img).unwrap();
        for (key, att, pan, tune, class) in [
            (36, 30, 101, 24, 0),
            (38, 240, -500, -24, 0),
            (37, 0, 0, 0, 0),
            (39, 0, 500, 5, 0),
            (44, 240, -2, -1, 1),
        ] {
            let g = zone(&font, key).gens;
            assert_eq!(
                (
                    g[op::ATTENUATION],
                    g[op::PAN],
                    g[op::COARSE_TUNE],
                    g[op::EXCLUSIVE_CLASS]
                ),
                (att, pan, tune, class),
                "key {key}"
            );
            assert_eq!((g[op::ROOT_KEY], g[op::SAMPLE_MODES]), (i16::from(key), 0));
            assert_eq!(g[op::KEY_RANGE], i16::from(key) * 257);
        }
    }

    // REQ: DRM-1
    #[test]
    fn each_key_plays_its_own_sample() {
        let img = build(
            "K",
            &[
                plain(Role::Kick, 100.0, 44_100, 0.5),
                plain(Role::Snare, 250.0, 44_100, 0.5),
                plain(Role::HatC, 1_000.0, 22_050, 0.5),
            ],
        );
        for (key, hz) in [(36, 100.0), (38, 250.0), (42, 1_000.0)] {
            let (l, _) = play(&img, &[(0.0, key)], 0.4);
            let f = freq(&l[2_400..19_200]);
            assert!((f / hz - 1.0).abs() < 0.01, "key {key}: {f} Hz, want {hz}");
        }
        for key in [35, 37, 41, 60] {
            let (l, _) = play(&img, &[(0.0, key)], 0.1);
            assert!(l.iter().all(|&v| v == 0.0), "key {key} is silent");
        }
    }

    // REQ: DRM-1
    #[test]
    fn samples_play_at_their_own_rate() {
        let img = build(
            "R",
            &[
                plain(Role::Kick, 441.0, 44_100, 0.5),
                plain(Role::Snare, 441.0, 22_050, 0.5),
                plain(Role::Clap, 441.0, 96_000, 0.5),
                plain(Role::Rim, 441.0, 8_000, 0.5),
            ],
        );
        for key in [36, 38, 39, 37] {
            let (l, _) = play(&img, &[(0.0, key)], 0.4);
            let f = freq(&l[2_400..19_200]);
            assert!((f / 441.0 - 1.0).abs() < 0.01, "key {key}: {f} Hz");
        }
    }

    // REQ: DRM-1
    #[test]
    fn the_hats_choke_each_other() {
        let img = build(
            "H",
            &[
                plain(Role::HatO, 2_000.0, 44_100, 1.0),
                plain(Role::HatC, 3_000.0, 44_100, 0.05),
                plain(Role::Kick, 100.0, 44_100, 0.05),
            ],
        );
        // The open hat alone rings to its end (1 s).
        let (l, _) = play(&img, &[(0.0, 46)], 0.5);
        assert!(rms(&l[14_400..19_200]) > 0.1, "rings: {}", rms(&l[14_400..19_200]));
        // A kick doesn't cut it.
        let (l, _) = play(&img, &[(0.0, 46), (0.1, 36)], 0.5);
        assert!(rms(&l[14_400..19_200]) > 0.1, "not choked by the kick");
        // A closed hat does: after the closed hat's own 50 ms, silence.
        let (l, _) = play(&img, &[(0.0, 46), (0.1, 42)], 0.5);
        assert!(rms(&l[14_400..19_200]) < 1e-4, "choked: {}", rms(&l[14_400..19_200]));
    }

    // REQ: DRM-1
    #[test]
    fn level_pan_and_tune_are_heard() {
        let tone = |level, pan, tune| (Role::Kick, 44_100, level, pan, tune, sine(441.0, 44_100, 22_050));
        let measure = |s: Sound| {
            let img = build("L", &[s]);
            let (l, r) = play(&img, &[(0.0, 36)], 0.4);
            (rms(&l[2_400..19_200]), rms(&r[2_400..19_200]), freq(&l[2_400..19_200]))
        };
        let (l0, r0, f0) = measure(tone(0.0, 0.0, 0));
        assert!((l0 / r0 - 1.0).abs() < 0.01, "centre: {l0} {r0}");
        assert!((f0 / 441.0 - 1.0).abs() < 0.01, "{f0}");
        let (l, _, _) = measure(tone(-6.0, 0.0, 0));
        assert!((l / l0 - 0.501).abs() < 0.01, "-6 dB: {}", l / l0);
        let (l, _, _) = measure(tone(6.0, 0.0, 0));
        assert!((l / l0 - 1.0).abs() < 0.01, "+6 dB plays at 0 dB: {}", l / l0);
        let (l, r, _) = measure(tone(0.0, -1.0, 0));
        assert!(r < 0.01 * l, "hard left: {l} {r}");
        let (l, r, _) = measure(tone(0.0, 0.5, 0));
        assert!((r / l - 2.414).abs() < 0.03, "half right: {}", r / l);
        let (_, _, f) = measure(tone(0.0, 0.0, 12));
        assert!((f / 882.0 - 1.0).abs() < 0.01, "+12: {f}");
        let (_, _, f) = measure(tone(0.0, 0.0, -7));
        assert!((f / 294.33 - 1.0).abs() < 0.01, "-7: {f}");
    }

    // REQ: DRM-1
    #[test]
    fn pieces_and_old_buffer_contents_change_nothing() {
        let a: Vec<i16> = (0..100).map(|i| i * 300 - 15_000).collect();
        let b: Vec<i16> = (0..37).map(|i| 1_000 - i * 50).collect();
        let whole = build(
            "P",
            &[
                (Role::Snare, 44_100, -1.0, 0.3, 2, a.clone()),
                (Role::HatC, 22_050, 0.0, 0.0, 0, b.clone()),
            ],
        );
        for piece in [1, 7, 64] {
            let mut buf = vec![0xAAu8; 4_096];
            let mut k = KitImage::begin(&mut buf, "P").unwrap();
            k.start_sample(Role::Snare, 44_100, -1.0, 0.3, 2).unwrap();
            for p in a.chunks(piece) {
                k.push(p).unwrap();
            }
            k.end_sample().unwrap();
            k.start_sample(Role::HatC, 22_050, 0.0, 0.0, 0).unwrap();
            k.push(&[]).unwrap();
            for p in b.chunks(piece) {
                k.push(p).unwrap();
            }
            k.end_sample().unwrap();
            let n = k.finish().unwrap();
            assert_eq!(&buf[..n], &whole[..], "pieces of {piece}");
        }
    }

    // REQ: DRM-1
    #[test]
    fn a_cancelled_sample_leaves_no_trace() {
        let mut buf = vec![0u8; 1 << 16];
        let mut k = KitImage::begin(&mut buf, "C").unwrap();
        k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0).unwrap();
        k.push(&sine(1_000.0, 44_100, 4_410)).unwrap();
        assert_eq!(k.cancel_sample(), Ok(()));
        assert_eq!(k.cancel_sample(), Err(ImageError::Order));
        k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0).unwrap();
        k.push(&sine(200.0, 44_100, 22_050)).unwrap();
        k.end_sample().unwrap();
        let n = k.finish().unwrap();
        let img = &buf[..n];
        let font = Font::parse(img).unwrap();
        assert_eq!(font.frames(), 22_050 + 46);
        let z = zone(&font, 36);
        assert_eq!((z.sample.start, z.sample.end), (0, 22_050));
        let (l, _) = play(img, &[(0.0, 36)], 0.4);
        let f = freq(&l[2_400..19_200]);
        assert!((f / 200.0 - 1.0).abs() < 0.01, "{f}");
    }

    // REQ: DRM-1
    #[test]
    fn calls_out_of_order_are_errors() {
        use ImageError::*;
        let mut buf = vec![0u8; 4_096];
        let mut k = KitImage::begin(&mut buf, "E").unwrap();
        assert_eq!(k.push(&[1]), Err(Order));
        assert_eq!(k.end_sample(), Err(Order));
        assert_eq!(k.cancel_sample(), Err(Order));
        assert_eq!(k.start_sample(Role::Kick, 7_999, 0.0, 0.0, 0), Err(BadRate));
        assert_eq!(k.start_sample(Role::Kick, 96_001, 0.0, 0.0, 0), Err(BadRate));
        assert_eq!(k.start_sample(Role::Kick, 8_000, 0.0, 0.0, 0), Ok(()));
        assert_eq!(k.start_sample(Role::Snare, 8_000, 0.0, 0.0, 0), Err(Order));
        assert_eq!(k.end_sample(), Err(EmptySample));
        assert_eq!(k.push(&[1]), Err(Order), "the empty sample was dropped");
        assert_eq!(k.start_sample(Role::Kick, 96_000, 0.0, 0.0, 0), Ok(()));
        assert_eq!(k.push(&[1, 2, 3]), Ok(()));
        assert_eq!(k.end_sample(), Ok(()));
        assert_eq!(k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0), Err(RoleTwice));
        assert_eq!(k.start_sample(Role::Snare, 44_100, 0.0, 0.0, 0), Ok(()));
        assert_eq!(k.push(&[4]), Ok(()));
        assert_eq!(k.finish(), Err(Order));
        let k = KitImage::begin(&mut buf, "E").unwrap();
        assert_eq!(k.finish(), Err(NoSamples));
        let mut k = KitImage::begin(&mut buf, "E").unwrap();
        k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0).unwrap();
        assert_eq!(k.end_sample(), Err(EmptySample));
        assert_eq!(k.finish(), Err(NoSamples));
        // Every role once: 21 samples fit, and the image parses with a zone on every key.
        let mut big = vec![0u8; 8_192];
        let mut k = KitImage::begin(&mut big, "All").unwrap();
        for r in Role::ALL {
            k.start_sample(r, 44_100, 0.0, 0.0, 0).unwrap();
            k.push(&[i16::from(r.key())]).unwrap();
            k.end_sample().unwrap();
        }
        assert_eq!(k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0), Err(RoleTwice));
        let n = k.finish().unwrap();
        let font = Font::parse(&big[..n]).unwrap();
        for r in Role::ALL {
            let z = zone(&font, r.key());
            assert_eq!(le16(font.samples(), 2 * z.sample.start as usize), u16::from(r.key()));
        }
    }

    // REQ: DRM-1
    #[test]
    fn a_buffer_too_small_is_refused() {
        use ImageError::*;
        let frames = [1i16, -1, 2, -2];
        let run = |size: usize| -> [Result<(), ImageError>; 4] {
            let mut buf = vec![0u8; size];
            let Ok(mut k) = KitImage::begin(&mut buf, "DMX") else {
                return [Err(TooSmall), Ok(()), Ok(()), Ok(())];
            };
            k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0).unwrap();
            let pushed = k.push(&frames);
            let ended = k.end_sample();
            let finished = if ended.is_ok() { k.finish().map(|_| ()) } else { Ok(()) };
            [Ok(()), pushed, ended, finished]
        };
        assert_eq!(run(83), [Err(TooSmall), Ok(()), Ok(()), Ok(())]);
        assert_eq!(run(91), [Ok(()), Err(TooSmall), Err(EmptySample), Ok(())]);
        assert_eq!(run(92), [Ok(()), Ok(()), Err(TooSmall), Ok(())]);
        assert_eq!(run(183), [Ok(()), Ok(()), Err(TooSmall), Ok(())]);
        assert_eq!(run(184), [Ok(()), Ok(()), Ok(()), Err(TooSmall)]);
        assert_eq!(run(555), [Ok(()), Ok(()), Ok(()), Err(TooSmall)]);
        assert_eq!(run(556), [Ok(()), Ok(()), Ok(()), Ok(())]);
        // After a push that doesn't fit, a smaller one still goes in; after a pad that doesn't fit, the sample can be
        // dropped and the image finished without it.
        let mut buf = vec![0u8; 184];
        let mut k = KitImage::begin(&mut buf, "DMX").unwrap();
        k.start_sample(Role::Kick, 44_100, 0.0, 0.0, 0).unwrap();
        assert_eq!(k.push(&[0; 51]), Err(TooSmall));
        assert_eq!(k.push(&[0; 50]), Ok(()));
        assert_eq!(k.end_sample(), Err(TooSmall));
        assert_eq!(k.cancel_sample(), Ok(()));
        assert_eq!(k.finish(), Err(NoSamples));
    }

    // REQ: DRM-6
    #[test]
    fn roles_of_an_image_are_the_roles_put_in() {
        let img = build(
            "Three",
            &[
                plain(Role::Kick, 100.0, 44_100, 0.01),
                plain(Role::HatO, 100.0, 44_100, 0.01),
                plain(Role::Perc, 100.0, 44_100, 0.01),
            ],
        );
        let f = Font::parse(&img).unwrap();
        let want = 1 << Role::Kick.index() | 1 << Role::HatO.index() | 1 << Role::Perc.index();
        assert_eq!(roles_of(&f), want);
        assert_eq!(roles_of(&Font::EMPTY), 0);
    }
}

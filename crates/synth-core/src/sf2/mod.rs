// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! SoundFont 2 (.sf2, PLAN M8.9), read in place from a byte slice (no heap): the RIFF chunks, presets →
//! instruments → zones with their generators, and the sample headers. Written from the SoundFont 2.01 specification
//! (E-mu/Creative, public). [`Font::zones`] gives the zones that play a note: each with its generators merged the
//! way the specification says (an instrument zone's values over its global zone's over the defaults; a preset's
//! values added on top; key and velocity ranges matched at both levels). `synth` plays them.
//!
//! SF3 fonts (MuseScore's: version 3 in `ifil`) parse too, but their samples are Ogg Vorbis streams (sample type
//! bit [`SAMPLE_VORBIS`]; start and end are byte offsets into `smpl`, loops are frames from the sample's start).
//! Zones on them are silent here; [`subset`] decodes the ones a MIDI file needs into an SF2 image (PLAN M8.10).

pub mod subset;
pub mod synth;

/// Generator numbers (SF2 2.01 §8.1.2) the player uses.
pub mod op {
    pub const START_OFFSET: usize = 0;
    pub const END_OFFSET: usize = 1;
    pub const LOOP_START_OFFSET: usize = 2;
    pub const LOOP_END_OFFSET: usize = 3;
    pub const START_COARSE: usize = 4;
    pub const MOD_LFO_TO_PITCH: usize = 5;
    pub const VIB_LFO_TO_PITCH: usize = 6;
    pub const MOD_ENV_TO_PITCH: usize = 7;
    pub const FILTER_FC: usize = 8;
    pub const FILTER_Q: usize = 9;
    pub const MOD_LFO_TO_FILTER: usize = 10;
    pub const MOD_ENV_TO_FILTER: usize = 11;
    pub const END_COARSE: usize = 12;
    pub const MOD_LFO_TO_VOLUME: usize = 13;
    pub const PAN: usize = 17;
    pub const MOD_LFO_DELAY: usize = 21;
    pub const MOD_LFO_FREQ: usize = 22;
    pub const VIB_LFO_DELAY: usize = 23;
    pub const VIB_LFO_FREQ: usize = 24;
    pub const MOD_ENV_DELAY: usize = 25;
    pub const MOD_ENV_ATTACK: usize = 26;
    pub const MOD_ENV_HOLD: usize = 27;
    pub const MOD_ENV_DECAY: usize = 28;
    pub const MOD_ENV_SUSTAIN: usize = 29;
    pub const MOD_ENV_RELEASE: usize = 30;
    pub const KEY_TO_MOD_ENV_HOLD: usize = 31;
    pub const KEY_TO_MOD_ENV_DECAY: usize = 32;
    pub const VOL_ENV_DELAY: usize = 33;
    pub const VOL_ENV_ATTACK: usize = 34;
    pub const VOL_ENV_HOLD: usize = 35;
    pub const VOL_ENV_DECAY: usize = 36;
    pub const VOL_ENV_SUSTAIN: usize = 37;
    pub const VOL_ENV_RELEASE: usize = 38;
    pub const KEY_TO_VOL_ENV_HOLD: usize = 39;
    pub const KEY_TO_VOL_ENV_DECAY: usize = 40;
    pub const INSTRUMENT: usize = 41;
    pub const KEY_RANGE: usize = 43;
    pub const VEL_RANGE: usize = 44;
    pub const LOOP_START_COARSE: usize = 45;
    pub const KEYNUM: usize = 46;
    pub const VELOCITY: usize = 47;
    pub const ATTENUATION: usize = 48;
    pub const LOOP_END_COARSE: usize = 50;
    pub const COARSE_TUNE: usize = 51;
    pub const FINE_TUNE: usize = 52;
    pub const SAMPLE_ID: usize = 53;
    pub const SAMPLE_MODES: usize = 54;
    pub const SCALE_TUNING: usize = 56;
    pub const EXCLUSIVE_CLASS: usize = 57;
    pub const ROOT_KEY: usize = 58;
    pub const COUNT: usize = 61;
}

/// A key or velocity range packed as a generator amount: low byte the lowest, high byte the highest.
pub(crate) const FULL_RANGE: i16 = 0x7F00;

/// The generators' defaults (SF2 2.01 §8.1.3): times −12000 timecents (1 ms), the filter open (13500 cents), the
/// LFOs at 8.176 Hz (0), scale tuning 100 cents a key, the full key and velocity ranges, no overrides (−1).
pub const DEFAULTS: [i16; op::COUNT] = {
    let mut g = [0i16; op::COUNT];
    g[op::FILTER_FC] = 13500;
    g[op::MOD_LFO_DELAY] = -12000;
    g[op::VIB_LFO_DELAY] = -12000;
    let mut i = op::MOD_ENV_DELAY;
    while i <= op::MOD_ENV_RELEASE {
        g[i] = -12000;
        i += 1;
    }
    g[op::MOD_ENV_SUSTAIN] = 0;
    let mut i = op::VOL_ENV_DELAY;
    while i <= op::VOL_ENV_RELEASE {
        g[i] = -12000;
        i += 1;
    }
    g[op::VOL_ENV_SUSTAIN] = 0;
    g[op::KEY_RANGE] = FULL_RANGE;
    g[op::VEL_RANGE] = FULL_RANGE;
    g[op::KEYNUM] = -1;
    g[op::VELOCITY] = -1;
    g[op::SCALE_TUNING] = 100;
    g[op::ROOT_KEY] = -1;
    g
};

/// Generators a preset may not set, or that don't add (they select, or are instrument-only).
fn preset_adds(g: usize) -> bool {
    !matches!(
        g,
        op::START_OFFSET
            | op::END_OFFSET
            | op::LOOP_START_OFFSET
            | op::LOOP_END_OFFSET
            | op::START_COARSE
            | op::END_COARSE
            | op::LOOP_START_COARSE
            | op::LOOP_END_COARSE
            | op::INSTRUMENT
            | op::KEY_RANGE
            | op::VEL_RANGE
            | op::KEYNUM
            | op::VELOCITY
            | op::SAMPLE_ID
            | op::SAMPLE_MODES
            | op::EXCLUSIVE_CLASS
            | op::ROOT_KEY
    ) && g < op::COUNT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sf2Error {
    /// Not a RIFF `sfbk` file, or a chunk the player needs is missing.
    NotSf2,
    /// What was asked for doesn't fit in the memory given (a font subset, PLAN M8.10).
    TooBig,
    /// An SF3 sample's Ogg Vorbis stream could not be read or decoded.
    Decode,
}

/// Sample type bit (`sfSample.sampleType`) of an Ogg Vorbis-compressed SF3 sample.
pub const SAMPLE_VORBIS: u16 = 0x10;

/// A sample header (`shdr`): positions in sample frames into the `smpl` chunk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SampleHeader {
    pub start: u32,
    pub end: u32,
    pub loop_start: u32,
    pub loop_end: u32,
    pub rate: u32,
    pub pitch: u8,
    pub correction: i8,
}

/// A zone that plays a note: the merged generators and its sample.
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub gens: [i16; op::COUNT],
    pub sample: SampleHeader,
}

/// The most zones one note may sound (layers, stereo pairs).
pub const MAX_ZONES: usize = 8;

/// A zone a preset reaches (PLAN M8.12): its preset bag and instrument bag, and the keys and velocities it plays (the preset zone's ranges met with the instrument
/// zone's). [`Font::zone_refs`] lists a preset's once; [`Font::zones_from`] then finds a note's zones from the list
/// instead of walking the whole preset (a piano or a drum kit has hundreds of zones, read from the PSRAM on the
/// board).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoneRef {
    keys: (u8, u8),
    vels: (u8, u8),
    pb: u16,
    ib: u16,
}

impl ZoneRef {
    pub const EMPTY: ZoneRef = ZoneRef {
        keys: (1, 0),
        vels: (1, 0),
        pb: 0,
        ib: 0,
    };
}

/// No bag (a preset or instrument without a global zone).
pub const NO_BAG: u16 = u16::MAX;

/// A packed range as (low, high).
fn range_of(range: i16) -> (u8, u8) {
    let r = range as u16;
    ((r & 0xFF) as u8, (r >> 8) as u8)
}

/// The keys (or velocities) in both ranges.
fn meet(a: (u8, u8), b: (u8, u8)) -> (u8, u8) {
    (a.0.max(b.0), a.1.min(b.1))
}

/// A chunk: where its data starts and its length.
#[derive(Clone, Copy, Debug, Default)]
struct Chunk {
    at: usize,
    len: usize,
}

/// A parsed font.
#[derive(Clone, Copy, Debug)]
pub struct Font<'a> {
    data: &'a [u8],
    smpl: Chunk,
    phdr: Chunk,
    pbag: Chunk,
    pgen: Chunk,
    inst: Chunk,
    ibag: Chunk,
    igen: Chunk,
    shdr: Chunk,
}

fn le16(d: &[u8], at: usize) -> u16 {
    match (d.get(at), d.get(at + 1)) {
        (Some(&a), Some(&b)) => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

fn le32(d: &[u8], at: usize) -> u32 {
    u32::from(le16(d, at)) | u32::from(le16(d, at + 2)) << 16
}

impl<'a> Font<'a> {
    /// A font with nothing in it (no presets, no samples): what a synth starts from before a font is given.
    pub const EMPTY: Font<'a> = {
        const NONE: Chunk = Chunk { at: 0, len: 0 };
        Font {
            data: &[],
            smpl: NONE,
            phdr: NONE,
            pbag: NONE,
            pgen: NONE,
            inst: NONE,
            ibag: NONE,
            igen: NONE,
            shdr: NONE,
        }
    };

    pub fn parse(data: &'a [u8]) -> Result<Font<'a>, Sf2Error> {
        if data.get(..4) != Some(b"RIFF") || data.get(8..12) != Some(b"sfbk") {
            return Err(Sf2Error::NotSf2);
        }
        let mut f = Font {
            data,
            smpl: Chunk::default(),
            phdr: Chunk::default(),
            pbag: Chunk::default(),
            pgen: Chunk::default(),
            inst: Chunk::default(),
            ibag: Chunk::default(),
            igen: Chunk::default(),
            shdr: Chunk::default(),
        };
        // The three LISTs at the top, their chunks inside.
        let end = (8 + le32(data, 4) as usize).min(data.len());
        let mut at = 12;
        while at + 8 <= end {
            let len = le32(data, at + 4) as usize;
            if data.get(at..at + 4) == Some(b"LIST") {
                let list_end = (at + 8 + len).min(end);
                let mut c = at + 12;
                while c + 8 <= list_end {
                    let n = le32(data, c + 4) as usize;
                    let chunk = Chunk {
                        at: c + 8,
                        len: n.min(list_end.saturating_sub(c + 8)),
                    };
                    match data.get(c..c + 4) {
                        Some(b"smpl") => f.smpl = chunk,
                        Some(b"phdr") => f.phdr = chunk,
                        Some(b"pbag") => f.pbag = chunk,
                        Some(b"pgen") => f.pgen = chunk,
                        Some(b"inst") => f.inst = chunk,
                        Some(b"ibag") => f.ibag = chunk,
                        Some(b"igen") => f.igen = chunk,
                        Some(b"shdr") => f.shdr = chunk,
                        _ => {}
                    }
                    c += 8 + n + (n & 1);
                }
            }
            at += 8 + len + (len & 1);
        }
        if f.phdr.len < 38 || f.inst.len < 22 || f.shdr.len < 46 || f.smpl.len == 0 {
            return Err(Sf2Error::NotSf2);
        }
        Ok(f)
    }

    /// Presets in the font (not counting the terminal record).
    pub fn presets(&self) -> usize {
        (self.phdr.len / 38).saturating_sub(1)
    }

    /// Preset `i`'s name, MIDI program and bank.
    pub fn preset_info(&self, i: usize) -> (&'a [u8], u8, u16) {
        let at = self.phdr.at + 38 * i;
        let name = self.data.get(at..at + 20).unwrap_or(&[]);
        let name = name.split(|&b| b == 0).next().unwrap_or(&[]);
        (name, le16(self.data, at + 20) as u8, le16(self.data, at + 22))
    }

    /// The preset for `bank` and `program`: that one, else the same program in bank 0 (128: drum kit 0).
    pub fn preset(&self, bank: u16, program: u8) -> Option<usize> {
        let find =
            |b: u16, p: u8| (0..self.presets()).find(|&i| self.preset_info(i).1 == p && self.preset_info(i).2 == b);
        find(bank, program)
            .or_else(|| if bank == 128 { find(128, 0) } else { find(0, program) })
            .or_else(|| (bank != 128).then(|| find(0, 0)).flatten())
    }

    /// The sample data: 16-bit frames, little-endian.
    pub fn samples(&self) -> &'a [u8] {
        self.data.get(self.smpl.at..self.smpl.at + self.smpl.len).unwrap_or(&[])
    }

    /// Frames in the sample data.
    pub fn frames(&self) -> u32 {
        (self.smpl.len / 2) as u32
    }

    /// Sample `i`'s header; `None` past the end, or for a compressed (SF3) one unless `compressed_too`.
    fn sample_header(&self, i: usize, compressed_too: bool) -> Option<SampleHeader> {
        if i + 1 >= self.shdr.len / 46 {
            return None;
        }
        let at = self.shdr.at + 46 * i;
        let d = self.data;
        if !compressed_too && le16(d, at + 44) & SAMPLE_VORBIS != 0 {
            return None;
        }
        Some(SampleHeader {
            start: le32(d, at + 20),
            end: le32(d, at + 24),
            loop_start: le32(d, at + 28),
            loop_end: le32(d, at + 32),
            rate: le32(d, at + 36),
            pitch: d.get(at + 40).copied().unwrap_or(60),
            correction: d.get(at + 41).copied().unwrap_or(0) as i8,
        })
    }

    /// A bag list's zones: the bag indexes of record `i` of a header chunk (`stride` bytes, the bag index at
    /// `bag_at`), as a range.
    fn bags(&self, hdr: Chunk, stride: usize, bag_at: usize, i: usize) -> core::ops::Range<usize> {
        let a = le16(self.data, hdr.at + stride * i + bag_at) as usize;
        let b = le16(self.data, hdr.at + stride * (i + 1) + bag_at) as usize;
        a..b.max(a)
    }

    /// Applies bag `b`'s generators (from `bags`/`gens`) to `g`; returns the last generator's number (an instrument
    /// or sample ID ends a zone that isn't global).
    fn apply(&self, bags: Chunk, gens: Chunk, b: usize, g: &mut [i16; op::COUNT], add: bool) -> Option<u16> {
        let from = le16(self.data, bags.at + 4 * b) as usize;
        let to = le16(self.data, bags.at + 4 * (b + 1)) as usize;
        let mut last = None;
        for k in from..to.min(gens.len / 4) {
            let at = gens.at + 4 * k;
            let op = le16(self.data, at);
            let amount = le16(self.data, at + 2) as i16;
            if let Some(slot) = g.get_mut(usize::from(op)) {
                if add && preset_adds(usize::from(op)) {
                    *slot = slot.saturating_add(amount);
                } else {
                    *slot = amount;
                }
            }
            last = Some(op);
        }
        last
    }

    /// Whether a packed range holds `x`.
    fn in_range(range: i16, x: u8) -> bool {
        let r = range as u16;
        ((r & 0xFF) as u8..=(r >> 8) as u8).contains(&x)
    }

    /// The keys (or velocities) of a packed range as a 128-bit mask.
    fn range_mask(range: i16) -> u128 {
        let r = range as u16;
        let (lo, hi) = (u32::from(r & 0xFF), u32::from(r >> 8).min(127));
        if lo > hi {
            return 0;
        }
        (u128::MAX >> (127 - (hi - lo))) << lo
    }

    /// Every sample (its header index) that some key of `keys` at some velocity of `vels` (128-bit masks) reaches
    /// on preset `p`, compressed ones too: what [`Font::zones_of`] gives over all those notes, found from the zones'
    /// ranges at once (a subset's plan, PLAN M8.11: fast enough to run beside the audio on the board).
    pub(crate) fn reach(&self, p: usize, keys: u128, vels: u128, mut f: impl FnMut(usize)) {
        let pbags = self.bags(self.phdr, 38, 24, p);
        let mut p_global = [0i16; op::COUNT];
        p_global[op::KEY_RANGE] = FULL_RANGE;
        p_global[op::VEL_RANGE] = FULL_RANGE;
        let mut first = pbags.start;
        if pbags.len() > 1 {
            let mut g = p_global;
            if self.apply(self.pbag, self.pgen, first, &mut g, false) != Some(op::INSTRUMENT as u16) {
                p_global = g;
                first += 1;
            }
        }
        for pb in first..pbags.end {
            let mut pz = p_global;
            if self.apply(self.pbag, self.pgen, pb, &mut pz, false) != Some(op::INSTRUMENT as u16) {
                continue;
            }
            let (pk, pv) = (
                keys & Self::range_mask(pz[op::KEY_RANGE]),
                vels & Self::range_mask(pz[op::VEL_RANGE]),
            );
            if pk == 0 || pv == 0 {
                continue;
            }
            let ins = pz[op::INSTRUMENT] as u16 as usize;
            if ins + 1 >= self.inst.len / 22 {
                continue;
            }
            let ibags = self.bags(self.inst, 22, 20, ins);
            let mut i_global = DEFAULTS;
            let mut ifirst = ibags.start;
            if ibags.len() > 1 {
                let mut g = DEFAULTS;
                if self.apply(self.ibag, self.igen, ifirst, &mut g, false) != Some(op::SAMPLE_ID as u16) {
                    i_global = g;
                    ifirst += 1;
                }
            }
            for ib in ifirst..ibags.end {
                let mut z = i_global;
                if self.apply(self.ibag, self.igen, ib, &mut z, false) != Some(op::SAMPLE_ID as u16) {
                    continue;
                }
                if pk & Self::range_mask(z[op::KEY_RANGE]) == 0 || pv & Self::range_mask(z[op::VEL_RANGE]) == 0 {
                    continue;
                }
                let i = z[op::SAMPLE_ID] as u16 as usize;
                if i + 1 < self.shdr.len / 46 {
                    f(i);
                }
            }
        }
    }

    /// Whether any sample is Ogg Vorbis-compressed (an SF3 font): it plays only through a [`subset`].
    pub fn compressed(&self) -> bool {
        (0..self.shdr.len / 46).any(|i| le16(self.data, self.shdr.at + 46 * i + 44) & SAMPLE_VORBIS != 0)
    }

    /// The zones that play `key` at `velocity` on preset `p`, into `out`; how many. Zones on compressed (SF3)
    /// samples are left out: they can't be played from the font as it is.
    pub fn zones(&self, p: usize, key: u8, velocity: u8, out: &mut [Zone; MAX_ZONES]) -> usize {
        self.zones_of(p, key, velocity, out, false)
    }

    /// [`Font::zones`], with compressed samples' zones too if `compressed_too` (what a subset needs).
    pub(crate) fn zones_of(
        &self,
        p: usize,
        key: u8,
        velocity: u8,
        out: &mut [Zone; MAX_ZONES],
        compressed_too: bool,
    ) -> usize {
        let mut n = 0;
        self.each_zone_of(p, key, velocity, compressed_too, |z| {
            if let Some(slot) = out.get_mut(n) {
                *slot = *z;
                n += 1;
            }
        });
        n
    }

    /// [`Font::zones_of`]'s zones one at a time, in its order (the first `MAX_ZONES`), without the array (PLAN M8.26:
    /// ~1.2 KB of stack under every note on the board).
    pub fn each_zone_of(&self, p: usize, key: u8, velocity: u8, compressed_too: bool, mut f: impl FnMut(&Zone)) {
        let mut n = 0;
        let pbags = self.bags(self.phdr, 38, 24, p);
        // A preset's global zone: its first, when that doesn't end in an instrument.
        let mut p_global = [0i16; op::COUNT];
        p_global[op::KEY_RANGE] = FULL_RANGE;
        p_global[op::VEL_RANGE] = FULL_RANGE;
        let mut first = pbags.start;
        if pbags.len() > 1 {
            let mut g = p_global;
            if self.apply(self.pbag, self.pgen, first, &mut g, false) != Some(op::INSTRUMENT as u16) {
                p_global = g;
                first += 1;
            }
        }
        for pb in first..pbags.end {
            let mut pz = p_global;
            if self.apply(self.pbag, self.pgen, pb, &mut pz, false) != Some(op::INSTRUMENT as u16) {
                continue;
            }
            if !Self::in_range(pz[op::KEY_RANGE], key) || !Self::in_range(pz[op::VEL_RANGE], velocity) {
                continue;
            }
            let ins = pz[op::INSTRUMENT] as u16 as usize;
            if ins + 1 >= self.inst.len / 22 {
                continue;
            }
            let ibags = self.bags(self.inst, 22, 20, ins);
            let mut i_global = DEFAULTS;
            let mut ifirst = ibags.start;
            if ibags.len() > 1 {
                let mut g = DEFAULTS;
                if self.apply(self.ibag, self.igen, ifirst, &mut g, false) != Some(op::SAMPLE_ID as u16) {
                    i_global = g;
                    ifirst += 1;
                }
            }
            for ib in ifirst..ibags.end {
                let mut z = i_global;
                if self.apply(self.ibag, self.igen, ib, &mut z, false) != Some(op::SAMPLE_ID as u16) {
                    continue;
                }
                if !Self::in_range(z[op::KEY_RANGE], key) || !Self::in_range(z[op::VEL_RANGE], velocity) {
                    continue;
                }
                let Some(sample) = self.sample_header(z[op::SAMPLE_ID] as u16 as usize, compressed_too) else {
                    continue;
                };
                // The preset's values add to the instrument's.
                for (g, (zv, pv)) in z.iter_mut().zip(pz.iter()).enumerate() {
                    if preset_adds(g) {
                        *zv = zv.saturating_add(*pv);
                    }
                }
                if n < MAX_ZONES {
                    f(&Zone { gens: z, sample });
                    n += 1;
                }
            }
        }
    }

    /// An instrument's global zone's generators over the defaults (just the defaults if it has none), and its first
    /// bag that isn't the global one.
    fn instrument_global(&self, ibags: core::ops::Range<usize>) -> ([i16; op::COUNT], usize) {
        let mut g = DEFAULTS;
        if ibags.len() > 1 && self.apply(self.ibag, self.igen, ibags.start, &mut g, false) != Some(op::SAMPLE_ID as u16)
        {
            (g, ibags.start + 1)
        } else {
            (DEFAULTS, ibags.start)
        }
    }

    /// Preset `p`'s zones into `out`, in the order [`Font::zones`] finds them (compressed samples' left out): the
    /// preset's global bag ([`NO_BAG`]: none) and how many; `None` if `out` is too small for them.
    pub fn zone_refs(&self, p: usize, out: &mut [ZoneRef]) -> Option<(u16, usize)> {
        let mut n = 0;
        let pbags = self.bags(self.phdr, 38, 24, p);
        let mut p_global = [0i16; op::COUNT];
        p_global[op::KEY_RANGE] = FULL_RANGE;
        p_global[op::VEL_RANGE] = FULL_RANGE;
        let mut pg = NO_BAG;
        let mut first = pbags.start;
        if pbags.len() > 1 {
            let mut g = p_global;
            if self.apply(self.pbag, self.pgen, first, &mut g, false) != Some(op::INSTRUMENT as u16) {
                p_global = g;
                pg = first as u16;
                first += 1;
            }
        }
        for pb in first..pbags.end {
            let mut pz = p_global;
            if self.apply(self.pbag, self.pgen, pb, &mut pz, false) != Some(op::INSTRUMENT as u16) {
                continue;
            }
            let (pk, pv) = (range_of(pz[op::KEY_RANGE]), range_of(pz[op::VEL_RANGE]));
            let ins = pz[op::INSTRUMENT] as u16 as usize;
            if ins + 1 >= self.inst.len / 22 {
                continue;
            }
            let ibags = self.bags(self.inst, 22, 20, ins);
            let (i_global, ifirst) = self.instrument_global(ibags.clone());
            for ib in ifirst..ibags.end {
                let mut z = i_global;
                if self.apply(self.ibag, self.igen, ib, &mut z, false) != Some(op::SAMPLE_ID as u16) {
                    continue;
                }
                let keys = meet(pk, range_of(z[op::KEY_RANGE]));
                let vels = meet(pv, range_of(z[op::VEL_RANGE]));
                if keys.0 > keys.1 || vels.0 > vels.1 {
                    continue;
                }
                if self.sample_header(z[op::SAMPLE_ID] as u16 as usize, false).is_none() {
                    continue;
                }
                *out.get_mut(n)? = ZoneRef {
                    keys,
                    vels,
                    pb: pb as u16,
                    ib: ib as u16,
                };
                n += 1;
            }
        }
        Some((pg, n))
    }

    /// [`Font::zones`] from a preset's [`Font::zone_refs`] (`pg` its global bag): the same zones, in the same order,
    /// reading only the generators of the zones that play the note.
    pub fn zones_from(&self, pg: u16, refs: &[ZoneRef], key: u8, velocity: u8, out: &mut [Zone; MAX_ZONES]) -> usize {
        let mut n = 0;
        self.each_zone_from(pg, refs, key, velocity, |z| {
            if let Some(slot) = out.get_mut(n) {
                *slot = *z;
                n += 1;
            }
        });
        n
    }

    /// [`Font::zones_from`]'s zones one at a time, in its order (the first `MAX_ZONES`), without the array (see
    /// [`Font::each_zone_of`]).
    pub fn each_zone_from(&self, pg: u16, refs: &[ZoneRef], key: u8, velocity: u8, mut f: impl FnMut(&Zone)) {
        let mut n = 0;
        let mut p_global = None;
        for r in refs
            .iter()
            .filter(|r| (r.keys.0..=r.keys.1).contains(&key) && (r.vels.0..=r.vels.1).contains(&velocity))
        {
            let mut pz = *p_global.get_or_insert_with(|| {
                let mut g = [0i16; op::COUNT];
                g[op::KEY_RANGE] = FULL_RANGE;
                g[op::VEL_RANGE] = FULL_RANGE;
                if pg != NO_BAG {
                    self.apply(self.pbag, self.pgen, usize::from(pg), &mut g, false);
                }
                g
            });
            self.apply(self.pbag, self.pgen, usize::from(r.pb), &mut pz, false);
            let ins = pz[op::INSTRUMENT] as u16 as usize;
            let (mut z, _) = self.instrument_global(self.bags(self.inst, 22, 20, ins));
            self.apply(self.ibag, self.igen, usize::from(r.ib), &mut z, false);
            let Some(sample) = self.sample_header(z[op::SAMPLE_ID] as u16 as usize, false) else {
                continue;
            };
            for (g, (zv, pv)) in z.iter_mut().zip(pz.iter()).enumerate() {
                if preset_adds(g) {
                    *zv = zv.saturating_add(*pv);
                }
            }
            if n < MAX_ZONES {
                f(&Zone { gens: z, sample });
                n += 1;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A zone for the test builder: generators (number, amount) and, for instruments, the sample index.
    pub type Gens = Vec<(u16, i16)>;

    /// A test preset: name, program, bank, global gens, zones (gens, instrument).
    pub type Preset = (&'static str, u16, u16, Gens, Vec<(Gens, u16)>);

    /// A font: samples (frames, loop start, loop end, rate, root key, correction), instruments (global gens, zones),
    /// presets (name, program, bank, global gens, zones). Instrument zones end in sampleID, preset zones in
    /// instrument.
    pub struct TestFont {
        pub samples: Vec<(Vec<i16>, u32, u32, u32, u8, i8)>,
        pub instruments: Vec<(Gens, Vec<(Gens, u16)>)>,
        pub presets: Vec<Preset>,
    }

    pub fn build(f: &TestFont) -> Vec<u8> {
        build_as(f, false)
    }

    /// A stand-in for an Ogg Vorbis stream of `frames`, for tests of SF3 handling: one Ogg page header (its
    /// granule position the frame count), then the frames as 16-bit little-endian.
    pub fn fake_ogg(frames: &[i16]) -> Vec<u8> {
        let mut o = b"OggS\0\x04".to_vec();
        o.extend_from_slice(&(frames.len() as u64).to_le_bytes());
        o.resize(27, 0);
        for v in frames {
            o.extend_from_slice(&v.to_le_bytes());
        }
        o
    }

    /// [`build`] as an SF3 font (MuseScore's layout): each sample a [`fake_ogg`] stream, its start and end byte
    /// offsets, its loop counted from its start, its type marked [`SAMPLE_VORBIS`].
    pub fn build_sf3(f: &TestFont) -> Vec<u8> {
        build_as(f, true)
    }

    fn build_as(f: &TestFont, sf3: bool) -> Vec<u8> {
        let chunk = |id: &[u8], body: &[u8]| -> Vec<u8> {
            let mut c = id.to_vec();
            c.extend_from_slice(&(body.len() as u32).to_le_bytes());
            c.extend_from_slice(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let list = |kind: &[u8], parts: Vec<Vec<u8>>| -> Vec<u8> {
            let mut body = kind.to_vec();
            for p in parts {
                body.extend(p);
            }
            chunk(b"LIST", &body)
        };
        // Samples one after another, 46 zero frames after each (as the spec asks).
        let mut smpl = Vec::new();
        let mut shdr = Vec::new();
        for (i, (frames, ls, le, rate, root, corr)) in f.samples.iter().enumerate() {
            let mut h = format!("s{i}").into_bytes();
            h.resize(20, 0);
            let kind: u16 = if sf3 {
                let start = smpl.len() as u32;
                smpl.extend(fake_ogg(frames));
                for v in [start, smpl.len() as u32, *ls, *le, *rate] {
                    h.extend_from_slice(&v.to_le_bytes());
                }
                1 | SAMPLE_VORBIS
            } else {
                let start = (smpl.len() / 2) as u32;
                for v in frames {
                    smpl.extend_from_slice(&v.to_le_bytes());
                }
                smpl.extend(std::iter::repeat_n(0u8, 92));
                for v in [start, start + frames.len() as u32, start + ls, start + le, *rate] {
                    h.extend_from_slice(&v.to_le_bytes());
                }
                1
            };
            h.push(*root);
            h.push(*corr as u8);
            h.extend_from_slice(&[0, 0]);
            h.extend_from_slice(&kind.to_le_bytes());
            shdr.extend(h);
        }
        let mut eos = b"EOS".to_vec();
        eos.resize(46, 0);
        shdr.extend(eos);
        // Bags and generators, global zone first when it has any.
        let zones_of = |global: &Gens, zones: &Vec<(Gens, u16)>, last: u16, bag: &mut Vec<u8>, gens: &mut Vec<u8>| {
            let put = |gs: &Gens, end: Option<u16>, bag: &mut Vec<u8>, gens: &mut Vec<u8>| {
                bag.extend_from_slice(&((gens.len() / 4) as u16).to_le_bytes());
                bag.extend_from_slice(&0u16.to_le_bytes());
                let mut gs = gs.clone();
                // Key range first, velocity range next, as the spec orders them.
                gs.sort_by_key(|(op, _)| match *op {
                    43 => 0,
                    44 => 1,
                    _ => 2,
                });
                for (op, amount) in gs {
                    gens.extend_from_slice(&op.to_le_bytes());
                    gens.extend_from_slice(&amount.to_le_bytes());
                }
                if let Some(e) = end {
                    gens.extend_from_slice(&last.to_le_bytes());
                    gens.extend_from_slice(&e.to_le_bytes());
                }
            };
            if !global.is_empty() {
                put(global, None, bag, gens);
            }
            for (gs, target) in zones {
                put(gs, Some(*target), bag, gens);
            }
        };
        let (mut inst, mut ibag, mut igen) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (global, zones)) in f.instruments.iter().enumerate() {
            let mut h = format!("i{i}").into_bytes();
            h.resize(20, 0);
            h.extend_from_slice(&((ibag.len() / 4) as u16).to_le_bytes());
            inst.extend(h);
            zones_of(global, zones, 53, &mut ibag, &mut igen);
        }
        let mut h = b"EOI".to_vec();
        h.resize(20, 0);
        h.extend_from_slice(&((ibag.len() / 4) as u16).to_le_bytes());
        inst.extend(h);
        ibag.extend_from_slice(&((igen.len() / 4) as u16).to_le_bytes());
        ibag.extend_from_slice(&0u16.to_le_bytes());
        igen.extend_from_slice(&[0; 4]);
        let (mut phdr, mut pbag, mut pgen) = (Vec::new(), Vec::new(), Vec::new());
        for (name, program, bank, global, zones) in &f.presets {
            let mut h = name.as_bytes().to_vec();
            h.resize(20, 0);
            h.extend_from_slice(&program.to_le_bytes());
            h.extend_from_slice(&bank.to_le_bytes());
            h.extend_from_slice(&((pbag.len() / 4) as u16).to_le_bytes());
            h.extend_from_slice(&[0; 12]);
            phdr.extend(h);
            zones_of(global, zones, 41, &mut pbag, &mut pgen);
        }
        let mut h = b"EOP".to_vec();
        h.resize(24, 0);
        h.extend_from_slice(&((pbag.len() / 4) as u16).to_le_bytes());
        h.extend_from_slice(&[0; 12]);
        phdr.extend(h);
        pbag.extend_from_slice(&((pgen.len() / 4) as u16).to_le_bytes());
        pbag.extend_from_slice(&0u16.to_le_bytes());
        pgen.extend_from_slice(&[0; 4]);
        let mods = vec![0u8; 10];
        let body = [
            b"sfbk".to_vec(),
            list(
                b"INFO",
                vec![chunk(b"ifil", if sf3 { &[3, 0, 1, 0] } else { &[2, 0, 1, 0] })],
            ),
            list(b"sdta", vec![chunk(b"smpl", &smpl)]),
            list(
                b"pdta",
                vec![
                    chunk(b"phdr", &phdr),
                    chunk(b"pbag", &pbag),
                    chunk(b"pmod", &mods),
                    chunk(b"pgen", &pgen),
                    chunk(b"inst", &inst),
                    chunk(b"ibag", &ibag),
                    chunk(b"imod", &mods),
                    chunk(b"igen", &igen),
                    chunk(b"shdr", &shdr),
                ],
            ),
        ]
        .concat();
        chunk(b"RIFF", &body)
    }

    /// A 100-frame looped square wave at 32 kHz (320 Hz at its root key 60).
    pub fn square() -> (Vec<i16>, u32, u32, u32, u8, i8) {
        (
            (0..100).map(|i| if i < 50 { 16_000 } else { -16_000 }).collect(),
            0,
            100,
            32_000,
            60,
            0,
        )
    }

    pub fn range(lo: u8, hi: u8) -> i16 {
        (u16::from(lo) | u16::from(hi) << 8) as i16
    }

    // REQ: ENG-13
    #[test]
    fn a_font_parses_and_finds_its_presets() {
        let f = TestFont {
            samples: vec![square()],
            instruments: vec![(vec![], vec![(vec![], 0)])],
            presets: vec![
                ("Piano", 0, 0, vec![], vec![(vec![], 0)]),
                ("Strings", 48, 0, vec![], vec![(vec![], 0)]),
                ("Kit", 0, 128, vec![], vec![(vec![], 0)]),
            ],
        };
        let d = build(&f);
        let font = Font::parse(&d).unwrap();
        assert_eq!(font.presets(), 3);
        assert_eq!(font.preset_info(1), (&b"Strings"[..], 48, 0));
        assert_eq!(font.preset(0, 48), Some(1));
        assert_eq!(font.preset(128, 0), Some(2));
        assert_eq!(font.preset(8, 48), Some(1), "a missing bank falls back to bank 0");
        assert_eq!(font.preset(128, 25), Some(2), "a missing kit falls back to kit 0");
        assert_eq!(font.preset(0, 99), Some(0), "a missing program falls back to program 0");
        assert_eq!(font.frames(), 100 + 46);
        assert_eq!(Font::parse(b"RIFF\0\0\0\0WAVE").err(), Some(Sf2Error::NotSf2));
        // Cut short anywhere: refused or parsed, never a panic, and zones stay within what exists.
        for cut in [12, 40, d.len() / 2, d.len() - 10] {
            if let Ok(f) = Font::parse(&d[..cut]) {
                let mut out = [Zone {
                    gens: DEFAULTS,
                    sample: SampleHeader::default(),
                }; MAX_ZONES];
                for p in 0..f.presets() {
                    let _ = f.zones(p, 60, 100, &mut out);
                }
            }
        }
    }

    // REQ: ENG-13
    #[test]
    fn zones_merge_by_the_rules_and_match_key_and_velocity_ranges() {
        // Instrument: a global zone (attack 1200 tc) and two zones split at key 64; the low one overrides the
        // attack. Preset: coarse tune +2 globally, +1 more in its zone (they add to the instrument's −1), a velocity
        // range 0–99 (a preset range limits too).
        let f = TestFont {
            samples: vec![square(), square()],
            instruments: vec![(
                vec![(op::VOL_ENV_ATTACK as u16, 1200)],
                vec![
                    (
                        vec![
                            (43, range(0, 63)),
                            (op::VOL_ENV_ATTACK as u16, -1200),
                            (op::COARSE_TUNE as u16, -1),
                        ],
                        0,
                    ),
                    (vec![(43, range(64, 127))], 1),
                ],
            )],
            presets: vec![(
                "P",
                0,
                0,
                vec![(op::COARSE_TUNE as u16, 2)],
                vec![(vec![(44, range(0, 99)), (op::COARSE_TUNE as u16, 1)], 0)],
            )],
        };
        let d = build(&f);
        let font = Font::parse(&d).unwrap();
        let mut out = [Zone {
            gens: DEFAULTS,
            sample: SampleHeader::default(),
        }; MAX_ZONES];
        assert_eq!(
            font.zones(0, 60, 100, &mut out),
            0,
            "velocity 100 is out of the preset's range"
        );
        assert_eq!(font.zones(0, 60, 99, &mut out), 1);
        let z = out[0].gens;
        assert_eq!(
            z[op::VOL_ENV_ATTACK],
            -1200,
            "the zone's own value beats the global zone's"
        );
        assert_eq!(
            z[op::COARSE_TUNE],
            -1 + 1,
            "the preset zone's +1 adds; its global +2 is replaced by the zone"
        );
        assert_eq!(z[op::FILTER_FC], 13500, "a default");
        assert_eq!(out[0].sample.start, 0);
        assert_eq!(font.zones(0, 70, 50, &mut out), 1);
        assert_eq!(out[0].gens[op::VOL_ENV_ATTACK], 1200, "the global zone's value");
        assert_eq!(out[0].sample.start, 146, "the second sample");
    }

    // REQ: ENG-13
    #[test]
    fn zone_refs_find_the_same_zones_as_walking_the_preset() {
        // Global zones on both levels, ranges on both (one empty), a zone on a missing sample, a preset on a missing
        // instrument, presets adding to and overriding the instruments' values.
        let f = TestFont {
            samples: vec![square(), square(), square()],
            instruments: vec![
                (
                    vec![(op::VOL_ENV_ATTACK as u16, 1200), (44, range(0, 110))],
                    vec![
                        (vec![(43, range(0, 63)), (op::COARSE_TUNE as u16, -1)], 0),
                        (vec![(43, range(64, 127)), (44, range(0, 80))], 1),
                        (vec![(43, range(50, 70)), (44, range(81, 127))], 2),
                        (vec![(43, range(90, 20))], 0),
                        (vec![(43, range(30, 40))], 9),
                    ],
                ),
                (
                    vec![],
                    vec![(vec![(op::PAN as u16, 300)], 1), (vec![(43, range(30, 40))], 2)],
                ),
            ],
            presets: vec![
                (
                    "A",
                    0,
                    0,
                    vec![(op::COARSE_TUNE as u16, 2), (44, range(10, 120))],
                    vec![
                        (vec![(43, range(0, 99))], 0),
                        (vec![(43, range(60, 127)), (op::FINE_TUNE as u16, 5)], 1),
                    ],
                ),
                ("B", 1, 0, vec![], vec![(vec![(op::PAN as u16, -100)], 1)]),
                ("C", 2, 0, vec![], vec![(vec![], 7), (vec![(44, range(0, 64))], 0)]),
            ],
        };
        for sf3 in [false, true] {
            let d = build_as(&f, sf3);
            let font = Font::parse(&d).unwrap();
            let empty = Zone {
                gens: DEFAULTS,
                sample: SampleHeader::default(),
            };
            let (mut a, mut b) = ([empty; MAX_ZONES], [empty; MAX_ZONES]);
            let mut refs = [ZoneRef::EMPTY; 16];
            let mut found = 0;
            for p in 0..font.presets() {
                let (pg, n) = font.zone_refs(p, &mut refs).unwrap();
                if n > 0 {
                    assert!(
                        font.zone_refs(p, &mut refs[..n - 1]).is_none(),
                        "too small a list is refused"
                    );
                }
                for key in 0..128 {
                    for vel in (0..128).step_by(3).chain([10, 64, 80, 81, 110, 111, 120, 121, 127]) {
                        let n_walk = font.zones(p, key, vel, &mut a);
                        let n_refs = font.zones_from(pg, &refs[..n], key, vel, &mut b);
                        assert_eq!(n_walk, n_refs, "preset {p} key {key} velocity {vel} sf3 {sf3}");
                        for (x, y) in a.iter().zip(b.iter()).take(n_walk) {
                            assert_eq!((x.gens, x.sample), (y.gens, y.sample), "preset {p} key {key} vel {vel}");
                        }
                        found += n_walk;
                    }
                }
            }
            if sf3 {
                assert_eq!(found, 0, "compressed samples' zones are left out by both");
            } else {
                assert!(found > 1000);
            }
        }
    }
}

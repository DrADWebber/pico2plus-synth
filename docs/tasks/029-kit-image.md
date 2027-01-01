## Task 029: a drum kit as a SoundFont image  (PLAN M8.28, REQ DRM-1)

### Goal
The third piece of the sample drum kits (SPEC §16): in `synth-core` (no_std, no heap), a **writer** that builds a
one-preset percussion SoundFont (bank 128, program 0) in a caller's byte buffer, from the kit's samples given role by
role, in pieces of any size (the board will stream each WAV from the card straight into the PSRAM). The existing SF2
parser (`Font::parse`) and SF2 synth then play the kit on MIDI channel 10 with nothing new. **All the code is given
below; your work is the tests**, and a script plants 25 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 029` in your copy of the tree.

### Read first
- SPEC §16.2 (roles and keys) and §16.5 "WAVs and the kit image" (`grep -n '^### 16\.' docs/SPEC.md`).
- `crates/synth-core/src/kit/mod.rs`: `Role`, `Role::key()`, `Role::name()`, `Role::choke_group()`, `ROLES`.
- In `crates/synth-core/src/sf2/mod.rs`: `op` (generator numbers), `Font::parse`, `presets`, `preset_info`, `preset`,
  `frames`, `samples`, `zones`, `Zone`, `SampleHeader`. Only read these; the file is long.
- Nothing else. (`sf2/synth.rs` is used by the test helpers below through `Sf2Synth::new`, `handle`, `render`.)

### Files
- Create: `crates/synth-core/src/kit/image.rs` (the code below, then the test module below at its end).
- Change: `crates/synth-core/src/kit/mod.rs`: add the line `pub mod image;` (and an empty line after it) just
  before the line `/// The number of roles (SPEC §16.2).`. If other `pub mod` lines are already there, put it among
  them in alphabetical order. Leave every other line as it is.
- Your report: `docs/tasks/029-kit-image-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), never `dev/mutations/029-image.tsv`, and
  no code in `sf2/`.

### The image (SoundFont 2.01)
All numbers little-endian. A chunk is a 4-byte id, a 4-byte length (of the body, not counting these 8 bytes), the
body. A LIST chunk's body starts with a 4-byte kind.

| Offset | Bytes | What |
|---|---|---|
| 0 | `RIFF`, u32 = total length − 8, `sfbk` | the file |
| 12 | `LIST`, u32 = 40 + I, `INFO` | the INFO list |
| 24 | `ifil`, 4, then 2, 0, 1, 0 | version 2.01 (u16 major 2, u16 minor 1) |
| 36 | `isng`, 8, `EMU8000\0` | sound engine |
| 52 | `INAM`, u32 = I, the kit's name then NULs | I = the name's length (cut to 63 bytes) + 1 or 2 NULs, so I is even |
| 60 + I | `LIST`, u32 = 12 + 2·F, `sdta` | the sample list |
| 72 + I | `smpl`, u32 = 2·F | F frames of 16-bit samples: each sample, then 46 zero frames |
| 80 + I | the frames | sample data starts here (`data` in the code) |
| 80 + I + 2·F | `LIST`, u32, `pdta`, then 9 chunks | the "hydra" |

The 9 `pdta` chunks, in this order (n = samples, g = instrument generators written):

| Chunk | Record size | Records |
|---|---|---|
| `phdr` | 38: name[20], u16 program, u16 bank, u16 first bag, u32 library, u32 genre, u32 morphology | `Kit` program 0, bank 128, bag 0; then `EOP` with bag 1 (all else 0) |
| `pbag` | 4: u16 first generator, u16 first modulator | (0, 0); terminal (1, 0) |
| `pmod` | 10 | one terminal record of zeros |
| `pgen` | 4: u16 generator, u16 amount | (41 instrument, 0); terminal (0, 0) |
| `inst` | 22: name[20], u16 first bag | `Kit` bag 0; `EOI` bag n |
| `ibag` | 4 | per zone (first generator, 0); terminal (g, 0) |
| `imod` | 10 | one terminal record of zeros |
| `igen` | 4 | each zone's generators (below); terminal (0, 0) |
| `shdr` | 46: name[20], u32 start, end, loop start, loop end, sample rate, u8 original pitch, i8 correction, u16 link, u16 type | per sample: the role's name, start/end in frames from the start of `smpl` (end = one past the last frame), loop = start..end, the sample's rate, pitch = the role's key, 0, 0, type 1 (mono); then `EOS` (all else 0) |

Each zone's generators, in this order (key range first and sample ID last, as SF2 requires); `key` = the role's key:

| Generator | Number | Amount |
|---|---|---|
| keyRange | 43 | low byte key, high byte key (`key \| key << 8`) |
| pan | 17 | 0.1 % units: −1..1 → −500..500 (rounded; NaN → 0) |
| initialAttenuation | 48 | centibels: −10 × level dB, rounded, clamped to 0..=240. **A positive level plays at 0 dB** (SF2 attenuation can't be negative); NaN → 0 |
| coarseTune | 51 | semitones, clamped to −24..=24 (as u16: −2 is 0xFFFE) |
| sampleModes | 54 | 0 (unlooped) |
| exclusiveClass | 57 | `role.choke_group()`; **left out when 0** (so the hats have 8 generators, the rest 7) |
| overridingRootKey | 58 | key |
| sampleID | 53 | the zone's index (0 for the first sample given, 1 for the second …) |

### Behaviour (what the given code does; your tests check it)
1. `KitImage::begin(out, name)` writes the header (zeros where nothing else goes) and returns the writer; `TooSmall`
   if `out` is shorter than `80 + I` bytes.
2. Per role: `start_sample(role, rate, level_db, pan, tune)`, then `push(&[i16])` any number of times (an empty slice
   is fine), then `end_sample()` (writes the 46 zero frames: the buffer may hold old bytes). `cancel_sample()` drops
   the open sample instead (its frames are written over by the next one; its role stays free).
3. `finish()` writes `pdta` after the samples, fills in the three sizes left open (RIFF, sdta LIST, smpl) and returns
   the image's length in bytes. The image then starts at `out[0]`.
4. Errors (`ImageError`), never panics; a call that returns one writes nothing and changes nothing, except:
   `EmptySample` drops the open sample, and `end_sample`'s `TooSmall` leaves the sample open.
   - `Order`: `start_sample` while a sample is open; `push`, `end_sample` or `cancel_sample` with none open;
     `finish` with one open.
   - `RoleTwice`: `start_sample` for a role already in the image (so at most `ROLES` samples).
   - `BadRate`: a rate outside 8,000..=96,000 Hz.
   - `EmptySample`: `end_sample` with no frames pushed.
   - `NoSamples`: `finish` with no samples.
   - `TooSmall`: `begin`, `push` (all frames or none), `end_sample` (the pad) or `finish` (all of `pdta`) doesn't fit.
5. The smallest buffer for an image is its length: for name `DMX` (I = 4) and one 4-frame sample it is 556 bytes
   (`data` = 84, the sample and its pad end at 184, `pdta` is 8 + 364 bytes).

### The code (use it as given: `dev/mutations/029-image.tsv` finds its lines by their exact text)
Copy it into `crates/synth-core/src/kit/image.rs`, then run `cargo fmt --all` (it should change nothing).

```rust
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
```

#### The test module (put it at the end of `image.rs`; helpers given, your tests inside it)

```rust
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

    // Your 13 tests go here.
}
```

### Tests to add (13, each with `// REQ: DRM-1` on the line above `#[test]`)
Put them in the test module after the helpers. `use ImageError::*;` inside a test is fine. "kick(…)" etc. below
means a `Sound` tuple `(Role::Kick, rate, level, pan, tune, frames)`. Exact values are exact (`assert_eq!`);
measured ones have the tolerance given. Render windows are sample indexes of the 48 kHz output: `l[2_400..19_200]`
is 0.05 s to 0.4 s.

1. `the_header_is_byte_exact`: `img = build("DMX", &[(Role::Kick, 44_100, 0.0, 0.0, 0, vec![1, -1, 2, -2])])`.
   `img.len() == 556`, and `img` starts with exactly these bytes (build a `Vec<u8>` `want` and compare
   `&img[..want.len()]`): `b"RIFF"`, 548u32, `b"sfbkLIST"`, 44u32,
   `b"INFOifil\x04\0\0\0\x02\0\x01\0isng\x08\0\0\0EMU8000\0INAM\x04\0\0\0DMX\0"`, `b"LIST"`, 112u32, `b"sdtasmpl"`,
   100u32, the bytes `[1, 0, 0xFF, 0xFF, 2, 0, 0xFE, 0xFF]`, 92 zero bytes, `b"LIST"`, 364u32, `b"pdtaphdr"`, 76u32
   (u32s as `to_le_bytes()`).
2. `the_kit_name_is_cut_and_padded`, each with one sample `(Role::Kick, 44_100, 0.0, 0.0, 0, vec![5; 8])`:
   - name `"DMX1"`: `le32(&img, 16) == 46`, `le32(&img, 56) == 6`, `&img[60..70] == b"DMX1\0\0LIST"`,
     `le16(&img, 86) == 5` (the first frame).
   - name `""`: `le32(&img, 56) == 2`, `&img[60..66] == b"\0\0LIST"`.
   - name `"a".repeat(70)`: `le32(&img, 16) == 104`, `le32(&img, 56) == 64`, `img[60..123]` all `b'a'`,
     `&img[123..128] == b"\0LIST"`, and `Font::parse(&img)` is `Ok`.
3. `the_pdta_records_are_byte_exact`: name `"T"`, `(Role::Kick, 44_100, -6.0, 0.5, -2, vec![7; 10])` and
   `(Role::HatO, 22_050, 0.0, 0.0, 0, vec![9; 6])`. With `pdta_chunk`:
   - `phdr`: length 76; `&phdr[..20]` is `b"Kit"` and 17 NULs; `(le16 at 20, 22, 24) == (0, 128, 0)`;
     `&phdr[38..41] == b"EOP"`; `(le16 at 58, 60, 62) == (0, 0, 1)`; bytes 26..38, 41..58 and 64.. all 0.
   - `pbag == [0, 0, 0, 0, 1, 0, 0, 0]`, `pmod == [0; 10]`, `pgen == [41, 0, 0, 0, 0, 0, 0, 0]`.
   - `inst`: length 44; `(&inst[..4], le16(inst, 20)) == (b"Kit\0", 0)`; `(&inst[22..26], le16(inst, 42)) ==
     (b"EOI\0", 2)`.
   - `ibag == [0, 0, 0, 0, 7, 0, 0, 0, 15, 0, 0, 0]`, `imod == [0; 10]`.
   - `igen` read as `(u16, u16)` pairs is exactly: `(43, 0x2424), (17, 250), (48, 60), (51, 0xFFFE), (54, 0),
     (58, 36), (53, 0), (43, 0x2E2E), (17, 0), (48, 0), (51, 0), (54, 0), (57, 1), (58, 46), (53, 1), (0, 0)`.
   - `shdr`: length 138. Record 0 (bytes 0..46): name `b"kick"` + 16 NULs; the u32s at 20, 24, 28, 32, 36 are
     `[0, 10, 0, 10, 44_100]`; bytes 40, 41 are `[36, 0]`; the u16s at 42, 44 are `[0, 1]`. Record 1 (46..92):
     `&shdr[46..52] == b"hat_o\0"`; u32s `[56, 62, 56, 62, 22_050]`; `[46, 0]`; `[0, 1]`. Then
     `&shdr[92..96] == b"EOS\0"` and `shdr[96..]` all 0.
4. `the_image_parses_as_one_drum_preset`: name `"Three"`, kick 44_100 `vec![100; 30]`, snare 44_100
   `vec![200; 20]`, hat_c 22_050 `vec![300; 10]` (all 0 dB, centre, untuned). `font = Font::parse(&img)`:
   `presets() == 1`; `preset_info(0) == (&b"Kit"[..], 0, 128)`; `preset(128, 0) == Some(0)`;
   `preset(128, 16) == Some(0)`; `frames() == 30 + 20 + 10 + 3 * 46`. Frames of `font.samples()` (as
   `le16(smpl, 2 * i) as i16`): at 0, 29, 30, 75 → 100, 100, 0, 0; at 76, 95, 96, 141 → 200, 200, 0, 0; at 142,
   151, 152, 197 → 300, 300, 0, 0. `zone(&font, key)`'s `(sample.start, sample.end, sample.rate, sample.pitch)`:
   key 36 → (0, 30, 44_100, 36); 38 → (76, 96, 44_100, 38); 42 → (142, 152, 22_050, 42). `font.zones(0, 37, 127,
   ..)` and `font.zones(0, 60, 127, ..)` return 0 (fill the `out` array with copies of `zone(&font, 36)`).
5. `level_pan_and_tune_become_generators`: five roles, each `(role, 32_000, level, pan, tune, vec![1; 4])`, name
   `"G"`. Then `zone(&font, key).gens` gives these values at `op::ATTENUATION`, `op::PAN`, `op::COARSE_TUNE`,
   `op::EXCLUSIVE_CLASS` (use `crate::sf2::op`); and for every key also `gens[op::ROOT_KEY] == key`,
   `gens[op::SAMPLE_MODES] == 0`, `gens[op::KEY_RANGE] == key * 257` (as i16).

   | Role (key) | level | pan | tune | → attenuation, pan, tune, class |
   |---|---|---|---|---|
   | Kick (36) | −2.96 | 0.2019 | 30 | 30, 101, 24, 0 |
   | Snare (38) | −30.0 | −1.5 | −30 | 240, −500, −24, 0 |
   | Rim (37) | 6.0 | `f32::NAN` | 0 | 0, 0, 0, 0 |
   | Clap (39) | `f32::NAN` | 1.0 | 5 | 0, 500, 5, 0 |
   | HatP (44) | −24.0 | −0.004 | −1 | 240, −2, −1, 1 |
6. `each_key_plays_its_own_sample`: `plain(Role::Kick, 100.0, 44_100, 0.5)`, `plain(Role::Snare, 250.0, 44_100,
   0.5)`, `plain(Role::HatC, 1_000.0, 22_050, 0.5)`. For (36, 100 Hz), (38, 250 Hz), (42, 1000 Hz): `(l, _) =
   play(&img, &[(0.0, key)], 0.4)`, `freq(&l[2_400..19_200])` within 1 % of the tone. Keys 35, 37, 41 and 60:
   `play(.., 0.1)` gives `l` all exactly 0.0.
7. `samples_play_at_their_own_rate`: four roles all with a 441 Hz tone, 0.5 s, at different rates: Kick 44_100,
   Snare 22_050, Clap 96_000, Rim 8_000. Each key (36, 38, 39, 37) plays 441 Hz within 1 % (same window as 6).
8. `the_hats_choke_each_other`: `plain(Role::HatO, 2_000.0, 44_100, 1.0)`, `plain(Role::HatC, 3_000.0, 44_100,
   0.05)`, `plain(Role::Kick, 100.0, 44_100, 0.05)`; each case `play(.., 0.5)`, `rms(&l[14_400..19_200])`
   (0.3–0.4 s): key 46 alone → > 0.1; key 46 at 0.0 and key 36 at 0.1 → > 0.1 (a kick doesn't choke); key 46 at 0.0
   and key 42 at 0.1 → < 1e-4 (choked; the closed hat itself ended at 0.15 s).
9. `level_pan_and_tune_are_heard`: one kick `(Role::Kick, 44_100, level, pan, tune, sine(441.0, 44_100, 22_050))`
   per case, key 36 played at 0.0 for 0.4 s; measure `rms` of `l` and of `r` and `freq` of `l`, all over
   `[2_400..19_200]`. Reference (0, 0.0, 0): `l0 / r0` within 0.01 of 1, its freq within 1 % of 441. Level −6 →
   `l / l0` within 0.01 of 0.501. Level +6 → `l / l0` within 0.01 of 1.0. Pan −1 → `r < 0.01 * l`. Pan 0.5 →
   `r / l` within 0.03 of 2.414. Tune 12 → freq within 1 % of 882; tune −7 → within 1 % of 294.33.
10. `pieces_and_old_buffer_contents_change_nothing`: `a: Vec<i16> = (0..100).map(|i| i * 300 - 15_000)`, `b =
    (0..37).map(|i| 1_000 - i * 50)`. `whole = build("P", &[(Role::Snare, 44_100, -1.0, 0.3, 2, a), (Role::HatC,
    22_050, 0.0, 0.0, 0, b)])`. For piece sizes 1, 7 and 64: a buffer `vec![0xAAu8; 4_096]`, the same kit pushed in
    `chunks(piece)` (and one extra `push(&[])` right after the hat's `start_sample`); `&buf[..n] == &whole[..]`.
11. `a_cancelled_sample_leaves_no_trace`: buffer `1 << 16` bytes, name `"C"`. Kick 44_100: push
    `sine(1_000.0, 44_100, 4_410)`; `cancel_sample() == Ok(())`; again `== Err(Order)`. Kick again: push
    `sine(200.0, 44_100, 22_050)`, end, finish. Then `frames() == 22_050 + 46`, key 36's zone has `(start, end) ==
    (0, 22_050)`, and key 36 plays 200 Hz within 1 % (as in 6).
12. `calls_out_of_order_are_errors`: buffer 4_096 bytes, name `"E"`, in this order: `push(&[1])`, `end_sample()`,
    `cancel_sample()` → `Err(Order)`; `start_sample(Kick, 7_999, ..)` and `(Kick, 96_001, ..)` → `Err(BadRate)`;
    `(Kick, 8_000, ..)` → `Ok(())`; `(Snare, 8_000, ..)` → `Err(Order)`; `end_sample()` → `Err(EmptySample)`;
    `push(&[1])` → `Err(Order)`; `(Kick, 96_000, ..)` → `Ok`; `push(&[1, 2, 3])` → `Ok`; `end_sample()` → `Ok`;
    `(Kick, 44_100, ..)` → `Err(RoleTwice)`; `(Snare, 44_100, ..)` → `Ok`; `push(&[4])` → `Ok`; `finish()` →
    `Err(Order)`. A new writer: `finish()` → `Err(NoSamples)`. Another: start Kick, `end_sample()` →
    `Err(EmptySample)`, `finish()` → `Err(NoSamples)`. Then every role: buffer 8_192, each of `Role::ALL` with one
    frame `[r.key() as i16]`; one more Kick → `Err(RoleTwice)`; finish, parse, and for every role the first frame
    of its zone's sample (`le16(font.samples(), 2 * start)`) is its key.
13. `a_buffer_too_small_is_refused`: name `"DMX"`, one Kick 44_100 with the 4 frames of test 1. For a buffer of
    `size` bytes, run `begin`, `start_sample`, `push`, `end_sample` and (only if `end_sample` was `Ok`) `finish`,
    and record `[begin, push, end, finish]` (`Ok(())` for steps not run; when `begin` fails, record
    `[Err(TooSmall), Ok(()), Ok(()), Ok(())]`):

    | size | begin | push | end_sample | finish |
    |---|---|---|---|---|
    | 83 | `Err(TooSmall)` | `Ok` | `Ok` | `Ok` |
    | 91 | `Ok` | `Err(TooSmall)` | `Err(EmptySample)` | `Ok` |
    | 92, 183 | `Ok` | `Ok` | `Err(TooSmall)` | `Ok` |
    | 184, 555 | `Ok` | `Ok` | `Ok` | `Err(TooSmall)` |
    | 556 | `Ok` | `Ok` | `Ok` | `Ok` |

    Then a 184-byte buffer: start Kick, `push(&[0; 51])` → `Err(TooSmall)`, `push(&[0; 50])` → `Ok`, `end_sample()`
    → `Err(TooSmall)`, `cancel_sample()` → `Ok`, `finish()` → `Err(NoSamples)`.

### How you are checked
`dev/mutations/029-image.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`kit::image` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it:
`dev/mutate.sh dev/mutations/029-image.tsv 2>&1 | tail -28`. A line `SURVIVED` names a bug your tests miss: read that
line of the `.tsv` (the text before and after), find which numbered test above should notice it, and compare your
test with the list (a value or an input is probably missing). If a test fails on the given code, your expected value
or input differs from the list above: re-read the item. Three attempts, then stop and report (AGENTS.md "How to
work", 4).

### Dependencies
None (`libm` is already a dependency).

### Not part of this
Reading WAVs (`kit/wav.rs`), kit maps (`kit/map.rs`), the 2 MB limit and cutting long samples, fine tuning, stereo,
loading on the board, `synth-host`. Don't tick anything in PLAN.md (the person does it).

### Done when
`cargo fmt --all`, then `dev/task-check.sh 029` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/mod.rs crates/synth-core/src/kit/image.rs
new-tests: 13
tests: the_header_is_byte_exact the_kit_name_is_cut_and_padded the_pdta_records_are_byte_exact the_image_parses_as_one_drum_preset level_pan_and_tune_become_generators each_key_plays_its_own_sample samples_play_at_their_own_rate the_hats_choke_each_other level_pan_and_tune_are_heard pieces_and_old_buffer_contents_change_nothing a_cancelled_sample_leaves_no_trace calls_out_of_order_are_errors a_buffer_too_small_is_refused
expect: cargo test -q -p synth-core --lib kit::image 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 13 passed; 0 failed
expect: dev/mutate.sh dev/mutations/029-image.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

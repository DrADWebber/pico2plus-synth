// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loading a kit on the board (SPEC §16.5, PLAN M8.30, REQ DRM-1): how much room its image needs and how its samples
//! are cut to fit the 2 MB, where the image goes in the PSRAM, and stepping through the card's kits by name. The
//! board's loader (firmware `drums.rs`) reads the WAVs; this is the arithmetic, tested here.
//!
//! **Fitting:** the image is planned from the WAV files' sizes before any is read (the zip's directory, or the
//! card's, gives them), as if each were 16-bit mono (stereo and 24-bit files are smaller as mono 16-bit, so the
//! estimate is an upper bound for every file of the IV pack). Over [`ROOM`] the samples are cut at [`CUT_S`] with a
//! [`FADE_MS`] fade, then halved in rate once or twice ([`crate::sf2::subset::Halver`], as `sf2::subset` does);
//! still over, the kit is refused. A file the estimate misjudges (8-bit, over 48 kHz) makes the image too small
//! while it is written: the loader then starts again with the next stronger [`Fit`].

use core::cmp::Ordering;

use heapless::String;

use super::image::{MIN_RATE, PAD_FRAMES};
use crate::sf2::subset::Halver;

/// The room for one kit's samples in bytes (SPEC §16.5: 2 MB).
pub const ROOM: usize = 2 << 20;
/// Room for the image's header and preset data on top of the samples (21 zones need ~2 KB).
pub const HEADER: usize = 4096;
/// Samples longer than this are cut when the kit doesn't fit (seconds).
pub const CUT_S: u32 = 2;
/// The fade before a cut (ms).
pub const FADE_MS: u32 = 20;
/// The rate the plan assumes for the cut (the IV pack is 44.1 kHz; 48 kHz is a safe bound for it).
pub const PLAN_RATE: u32 = 48_000;
/// At most this many halvings.
pub const HALVINGS_MAX: u8 = 2;

/// How a kit's samples are made to fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Fit {
    /// Samples longer than `CUT_S` are cut there, with a fade.
    pub cut: bool,
    /// Each sample's rate is halved this many times (not below `MIN_RATE`).
    pub halvings: u8,
}

impl Fit {
    /// The fits in the order they are tried: as they are, cut, cut and halved, cut and quartered.
    pub const ORDER: [Fit; 4] = [
        Fit {
            cut: false,
            halvings: 0,
        },
        Fit { cut: true, halvings: 0 },
        Fit { cut: true, halvings: 1 },
        Fit { cut: true, halvings: 2 },
    ];

    /// The next stronger fit, `None` after the strongest.
    pub fn stronger(self) -> Option<Fit> {
        let i = Fit::ORDER.iter().position(|&f| f == self)?;
        Fit::ORDER.get(i + 1).copied()
    }
}

/// One sample's image bytes (frames and padding) under `fit`, from its WAV file's size in bytes.
pub fn sample_bytes(file_bytes: u32, fit: Fit) -> usize {
    let mut frames = (file_bytes / 2) as usize;
    if fit.cut {
        frames = frames.min((CUT_S * PLAN_RATE) as usize);
    }
    for _ in 0..fit.halvings {
        frames = frames.div_ceil(2);
    }
    2 * (frames + PAD_FRAMES as usize)
}

/// The samples' bytes under `fit`.
pub fn estimate(file_bytes: &[u32], fit: Fit) -> usize {
    file_bytes.iter().map(|&b| sample_bytes(b, fit)).sum()
}

/// The first fit (from `from` on, in `Fit::ORDER`) whose estimate is at most `ROOM`; `None` if none is.
pub fn plan(file_bytes: &[u32], from: Fit) -> Option<Fit> {
    let start = Fit::ORDER.iter().position(|&f| f == from)?;
    Fit::ORDER
        .iter()
        .skip(start)
        .copied()
        .find(|&f| estimate(file_bytes, f) <= ROOM)
}

/// Shapes one sample's frames as `fit` says, as they stream in: the cut and its fade (when the sample is longer than
/// `CUT_S`), then the halvings. Push the frames in pieces of any size, then `finish`.
pub struct Shaper {
    /// Frames taken so far, the most to take (the cut), and where the fade starts.
    taken: u32,
    keep: u32,
    fade_from: u32,
    fade_len: u32,
    halvers: [Halver; HALVINGS_MAX as usize],
    halvings: usize,
    /// Output frames each stage may give at most (input frames halved, rounded up), and has given.
    limit: [u32; HALVINGS_MAX as usize],
    given: [u32; HALVINGS_MAX as usize],
    rate: u32,
}

impl Shaper {
    /// For a sample of `frames` frames at `rate` Hz.
    pub fn new(fit: Fit, rate: u32, frames: u32) -> Shaper {
        let cap = CUT_S.saturating_mul(rate);
        let keep = if fit.cut { frames.min(cap) } else { frames };
        let fade_len = if fit.cut && frames > cap {
            (FADE_MS * rate / 1000).clamp(1, keep.max(1))
        } else {
            0
        };
        // Halve while the rate stays at or above MIN_RATE.
        let mut halvings = 0;
        let mut r = rate;
        while halvings < usize::from(fit.halvings.min(HALVINGS_MAX)) && r / 2 >= MIN_RATE {
            r /= 2;
            halvings += 1;
        }
        let mut limit = [0; HALVINGS_MAX as usize];
        let mut n = keep;
        for l in limit.iter_mut().take(halvings) {
            n = n.div_ceil(2);
            *l = n;
        }
        Shaper {
            taken: 0,
            keep,
            fade_from: keep - fade_len,
            fade_len,
            halvers: [Halver::new(), Halver::new()],
            halvings,
            limit,
            given: [0; HALVINGS_MAX as usize],
            rate: r,
        }
    }

    /// The sample's rate once shaped.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The frames the shaped sample will have.
    pub fn frames(&self) -> u32 {
        match self.halvings {
            0 => self.keep,
            h => self.limit.get(h - 1).copied().unwrap_or(0),
        }
    }

    /// One frame through the halvers from stage `stage` on; writes what comes out to `out` at `*w`.
    fn through(&mut self, stage: usize, x: i16, out: &mut [i16], w: &mut usize) {
        if stage >= self.halvings {
            if let Some(o) = out.get_mut(*w) {
                *o = x;
                *w += 1;
            }
            return;
        }
        let y = self.halvers.get_mut(stage).and_then(|h| h.push(x));
        if let Some(y) = y {
            let (given, limit) = (self.given[stage], self.limit[stage]);
            if given < limit {
                self.given[stage] = given + 1;
                self.through(stage + 1, y, out, w);
            }
        }
    }

    /// Shapes `input` into `out` (at least as long as `input`); returns the frames written.
    pub fn push(&mut self, input: &[i16], out: &mut [i16]) -> usize {
        let mut w = 0;
        for &x in input {
            if self.taken >= self.keep {
                break;
            }
            let i = self.taken;
            self.taken += 1;
            let x = if self.fade_len > 0 && i >= self.fade_from {
                let left = self.keep - i;
                ((i32::from(x) * left as i32) / self.fade_len as i32) as i16
            } else {
                x
            };
            self.through(0, x, out, &mut w);
        }
        w
    }

    /// After the last frames: the halvers emptied into `out` (at least `2 × Halver::DELAY` long); returns the frames
    /// written. A sample shorter than its WAV said (or cut short) is not padded here: the image keeps what came.
    pub fn finish(&mut self, out: &mut [i16]) -> usize {
        let mut w = 0;
        for stage in 0..self.halvings {
            for _ in 0..Halver::DELAY + 1 {
                self.through(stage, 0, out, &mut w);
            }
        }
        w
    }
}

/// Where a kit image goes in the PSRAM: the image of `need` bytes ends at `top` if that leaves `keep` (the image
/// playing, as a byte range) alone, with the loading room (`scratch` bytes) just below it; else it ends where `keep`
/// starts. Returns the image's start (4 KB aligned), or `None` if it doesn't fit above `floor`. Everything from
/// `start − scratch` to the image's end is written while loading.
pub fn place(top: usize, need: usize, scratch: usize, keep: Option<(usize, usize)>, floor: usize) -> Option<usize> {
    let at = |end: usize| -> Option<usize> {
        let start = end.checked_sub(need)? & !0xFFF;
        (start.checked_sub(scratch)? >= floor).then_some(start)
    };
    let overlaps = |lo: usize, hi: usize| keep.is_some_and(|(a, b)| lo < b && a < hi);
    if let Some(s) = at(top)
        && !overlaps(s - scratch, top)
    {
        return Some(s);
    }
    let (a, _) = keep?;
    let s = at(a & !0xFFF)?;
    (!overlaps(s - scratch, s + need)).then_some(s)
}

/// Compares names as the menu sorts them: ignoring ASCII case, then by bytes.
pub fn name_order(a: &str, b: &str) -> Ordering {
    let la = a.bytes().map(|c| c.to_ascii_lowercase());
    let lb = b.bytes().map(|c| c.to_ascii_lowercase());
    la.cmp(lb).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

/// Which name a [`Stepper`] looks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// The next name after the current one (the first, after the last).
    Next,
    /// The one before (the last, before the first).
    Previous,
    /// The first name starting with this letter or after it (the first, if none).
    Letter(u8),
}

/// Steps through names that come one at a time and in any order (a folder's listing), in the menu's order, keeping
/// only the answer: the Kit and Bank rows of the drum machine (SPEC §16.8) go through the card's kits this way
/// without a list in memory.
pub struct Stepper<const N: usize> {
    current: String<N>,
    step: Step,
    best: Option<String<N>>,
    wrap: Option<String<N>>,
}

impl<const N: usize> Stepper<N> {
    /// From `current` (empty: before the first name).
    pub fn new(current: &str, step: Step) -> Self {
        let mut c = String::new();
        for ch in current.chars() {
            if c.push(ch).is_err() {
                break;
            }
        }
        Stepper {
            current: c,
            step,
            best: None,
            wrap: None,
        }
    }

    fn keep(slot: &mut Option<String<N>>, name: &str) {
        let mut s = String::new();
        if s.push_str(name).is_ok() {
            *slot = Some(s);
        }
    }

    /// One name (longer than `N` bytes: left out).
    pub fn offer(&mut self, name: &str) {
        if name.len() > N || name.is_empty() {
            return;
        }
        let cur = self.current.as_str();
        let better =
            |slot: &Option<String<N>>, want: Ordering| slot.as_ref().is_none_or(|b| name_order(name, b) == want);
        match self.step {
            Step::Next => {
                if (cur.is_empty() || name_order(name, cur) == Ordering::Greater) && better(&self.best, Ordering::Less)
                {
                    Self::keep(&mut self.best, name);
                }
                if better(&self.wrap, Ordering::Less) {
                    Self::keep(&mut self.wrap, name);
                }
            }
            Step::Previous => {
                if !cur.is_empty() && name_order(name, cur) == Ordering::Less && better(&self.best, Ordering::Greater) {
                    Self::keep(&mut self.best, name);
                }
                if better(&self.wrap, Ordering::Greater) {
                    Self::keep(&mut self.wrap, name);
                }
            }
            Step::Letter(c) => {
                let first = name.bytes().next().map_or(0, |b| b.to_ascii_lowercase());
                if first >= c.to_ascii_lowercase() && better(&self.best, Ordering::Less) {
                    Self::keep(&mut self.best, name);
                }
                if better(&self.wrap, Ordering::Less) {
                    Self::keep(&mut self.wrap, name);
                }
            }
        }
    }

    /// The name found (`None`: no names were offered).
    pub fn result(&self) -> Option<&str> {
        self.best.as_ref().or(self.wrap.as_ref()).map(String::as_str)
    }

    /// The name found without wrapping (`None` past the first or last): for a list with something before its names
    /// (the drum machine's factory bank before the card's banks).
    pub fn found(&self) -> Option<&str> {
        self.best.as_ref().map(String::as_str)
    }
}

/// The marker before a built-in kit's name (PLAN M10.7, SPEC §16.8, owner): `builtin:TR-909 JGB` is the
/// kit in the firmware's flash whatever the card holds; a plain name is the card's kit, else the built-in one.
pub const BUILTIN_MARK: &str = "builtin:";
/// A built-in kit's name as people read it, `TR-909 JGB (built in)` (the console takes this form too).
pub const BUILTIN_SUFFIX: &str = " (built in)";
/// The 21-column LCD's short form of the suffix: a `+` before the name (`+TR-909 JGB`); `*` stays the Kit row's
/// "shown, not loaded".
pub const BUILTIN_SHORT: &str = "+";

/// Whether `name` names a built-in kit (`builtin:X` or `X (built in)`, any case), and the kit's own name (trimmed).
pub fn builtin_kit(name: &str) -> (bool, &str) {
    let name = name.trim();
    let p = BUILTIN_MARK.len();
    if let (Some(head), Some(rest)) = (name.get(..p), name.get(p..))
        && head.eq_ignore_ascii_case(BUILTIN_MARK)
    {
        return (true, rest.trim());
    }
    let cut = name.len().saturating_sub(BUILTIN_SUFFIX.len());
    if let (Some(rest), Some(tail)) = (name.get(..cut), name.get(cut..))
        && tail.eq_ignore_ascii_case(BUILTIN_SUFFIX)
    {
        return (true, rest.trim());
    }
    (false, name)
}

/// `name` as the drum machine keeps it: `builtin:X` for a built-in kit (either form), else trimmed; cut at `N`
/// bytes.
pub fn kit_key<const N: usize>(name: &str) -> String<N> {
    let (builtin, plain) = builtin_kit(name);
    let mut s = String::new();
    if builtin {
        let _ = s.push_str(BUILTIN_MARK);
    }
    push_cut(&mut s, plain);
    s
}

fn push_cut<const N: usize>(s: &mut String<N>, name: &str) {
    for c in name.chars() {
        if s.push(c).is_err() {
            break;
        }
    }
}

/// Built-in kit `name` (its own name) marked: `builtin:<name>`.
pub fn builtin_key<const N: usize>(name: &str) -> String<N> {
    let mut s = String::new();
    let _ = s.push_str(BUILTIN_MARK);
    push_cut(&mut s, name);
    s
}

fn plain<const N: usize>(name: &str) -> String<N> {
    let mut s = String::new();
    push_cut(&mut s, name);
    s
}

/// A kit's name as shown ([`kit_shown`]).
pub struct KitShown<'a> {
    name: &'a str,
    short: bool,
}

/// A kit's name to show: `X (built in)` for a built-in kit (`short`, the LCD: `+X`), else as it is.
pub fn kit_shown(name: &str, short: bool) -> KitShown<'_> {
    KitShown { name, short }
}

impl core::fmt::Display for KitShown<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match builtin_kit(self.name) {
            (true, n) if self.short => write!(f, "{BUILTIN_SHORT}{n}"),
            (true, n) => write!(f, "{n}{BUILTIN_SUFFIX}"),
            (false, n) => f.write_str(n),
        }
    }
}

/// The drum machine's Kit row (SPEC §16.8, owner): the pick after `current` (a [`kit_key`]). The
/// built-in kits come first, in their own order and marked ([`BUILTIN_MARK`]), then the card's kits in the menu's
/// order ([`Stepper`]); Left/Right step across the two and wrap at both ends. `builtin` lists the built-in kits
/// (each call afresh); `card` offers the card's kit names to
/// the stepper it is given (called at most once: one pass over the card; a board without a card offers none). A
/// letter: the first built-in kit starting with it, else the first card kit from it on, else the first kit.
pub fn step_kit_row<'a, I: Iterator<Item = &'a str>, const N: usize>(
    current: &str,
    step: Step,
    builtin: impl Fn() -> I,
    card: impl FnOnce(&mut Stepper<N>),
) -> Option<String<N>> {
    let (is_builtin, name) = builtin_kit(current);
    let count = builtin().count();
    let at = if is_builtin {
        builtin().position(|k| k.eq_ignore_ascii_case(name))
    } else {
        None
    };
    let nth = |i: usize| builtin().nth(i).map(builtin_key::<N>);
    let last = || count.checked_sub(1).and_then(nth);
    let on_card = if is_builtin { "" } else { name };
    let pass = move |from: &str, step: Step| {
        let mut st = Stepper::new(from, step);
        card(&mut st);
        st
    };
    match step {
        Step::Next => match at {
            Some(i) if i + 1 < count => nth(i + 1),
            Some(_) => pass("", step).result().map(plain).or_else(|| nth(0)),
            None if on_card.is_empty() => nth(0).or_else(|| pass("", step).result().map(plain)),
            None => {
                let st = pass(on_card, step);
                st.found()
                    .map(plain)
                    .or_else(|| nth(0))
                    .or_else(|| st.result().map(plain))
            }
        },
        Step::Previous => match at {
            Some(i) if i > 0 => nth(i - 1),
            Some(_) => pass("", step).result().map(plain).or_else(last),
            None if on_card.is_empty() => pass("", step).result().map(plain).or_else(last),
            None => {
                let st = pass(on_card, step);
                st.found().map(plain).or_else(last).or_else(|| st.result().map(plain))
            }
        },
        Step::Letter(c) => {
            let first = |k: &&str| k.bytes().next().map(|b| b.to_ascii_lowercase()) == Some(c.to_ascii_lowercase());
            if let Some(k) = builtin().find(first) {
                return Some(builtin_key(k));
            }
            let st = pass("", step);
            st.found()
                .map(plain)
                .or_else(|| nth(0))
                .or_else(|| st.result().map(plain))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u32 = 1 << 20;

    // REQ: DRM-1
    #[test]
    fn a_kit_that_fits_is_not_cut() {
        let sizes = [100_000, 200_000, 50_000];
        assert_eq!(plan(&sizes, Fit::default()), Some(Fit::default()));
        assert_eq!(estimate(&sizes, Fit::default()), 350_000 + 3 * 2 * PAD_FRAMES as usize);
    }

    // REQ: DRM-1
    #[test]
    fn over_the_room_long_samples_are_cut_then_rates_halved() {
        // Three 1 MB files: 3 MB as they are; cut at 2 s (192 KB each at 48 kHz) they fit.
        let sizes = [MB, MB, MB];
        assert!(estimate(&sizes, Fit::default()) > ROOM);
        assert_eq!(plan(&sizes, Fit::default()), Some(Fit { cut: true, halvings: 0 }));
        // Twelve of them: 12 × 192 KB = 2.25 MB cut; halved: fits.
        let many = [MB; 12];
        assert_eq!(plan(&many, Fit::default()), Some(Fit { cut: true, halvings: 1 }));
        // Thirty: quartered; a hundred: nothing fits.
        assert_eq!(plan(&[MB; 30], Fit::default()), Some(Fit { cut: true, halvings: 2 }));
        assert_eq!(plan(&[MB; 100], Fit::default()), None);
        // Planning from a stronger fit (after the image turned out too small) skips the weaker ones.
        assert_eq!(
            plan(&sizes, Fit { cut: true, halvings: 1 }),
            Some(Fit { cut: true, halvings: 1 })
        );
        assert_eq!(Fit::default().stronger(), Some(Fit { cut: true, halvings: 0 }));
        assert_eq!(Fit { cut: true, halvings: 2 }.stronger(), None);
    }

    fn shape(fit: Fit, rate: u32, x: &[i16], piece: usize) -> (Vec<i16>, Shaper) {
        let mut s = Shaper::new(fit, rate, x.len() as u32);
        let mut out = Vec::new();
        let mut buf = [0i16; 64];
        for p in x.chunks(piece) {
            let n = s.push(p, &mut buf[..p.len().max(2 * Halver::DELAY + 2)]);
            out.extend_from_slice(&buf[..n]);
        }
        let n = s.finish(&mut buf);
        out.extend_from_slice(&buf[..n]);
        (out, s)
    }

    // REQ: DRM-1
    #[test]
    fn as_they_are_samples_pass_unchanged() {
        let x: Vec<i16> = (0..1000).map(|i| (i * 7 % 2000 - 1000) as i16).collect();
        let (y, s) = shape(Fit::default(), 44_100, &x, 37);
        assert_eq!(y, x);
        assert_eq!(s.rate(), 44_100);
        assert_eq!(s.frames(), 1000);
    }

    // REQ: DRM-1
    #[test]
    fn a_cut_keeps_two_seconds_and_fades_the_last_20_ms() {
        let rate = 8_000;
        let x = vec![10_000_i16; 3 * rate as usize];
        let (y, s) = shape(Fit { cut: true, halvings: 0 }, rate, &x, 50);
        assert_eq!(y.len(), 2 * rate as usize);
        assert_eq!(s.frames(), 2 * rate);
        let fade = (FADE_MS * rate / 1000) as usize;
        // Untouched before the fade, falling through it, near silent at its end.
        assert!(y[..y.len() - fade].iter().all(|&v| v == 10_000));
        let tail = &y[y.len() - fade..];
        assert!(tail.windows(2).all(|w| w[1] <= w[0]));
        assert!(tail[0] > 9_000 && *tail.last().unwrap() <= 10_000 / fade as i16 + 1);
        // A sample shorter than the cut is neither cut nor faded.
        let short = vec![5_000_i16; rate as usize];
        let (y, _) = shape(Fit { cut: true, halvings: 0 }, rate, &short, 64);
        assert_eq!(y, short);
    }

    // REQ: DRM-1
    #[test]
    fn halving_halves_the_rate_and_the_frames_and_keeps_the_level() {
        let rate = 44_100;
        let x = vec![8_000_i16; 4_000];
        let (y, s) = shape(Fit { cut: true, halvings: 1 }, rate, &x, 33);
        assert_eq!(s.rate(), 22_050);
        assert_eq!(y.len(), 2_000);
        assert_eq!(s.frames(), 2_000);
        // A DC level passes the half-band filter (away from the ends).
        assert!(y[100..1900].iter().all(|&v| (v - 8_000).abs() <= 8));
        let (q, s) = shape(Fit { cut: true, halvings: 2 }, rate, &x, 64);
        assert_eq!((s.rate(), q.len()), (11_025, 1_000));
        // Never below the lowest rate an image takes: 22.05 kHz is halved once only.
        let (_, s) = shape(Fit { cut: true, halvings: 2 }, 22_050, &x, 64);
        assert_eq!(s.rate(), 11_025);
        let (_, s) = shape(Fit { cut: true, halvings: 2 }, 16_000, &x, 64);
        assert_eq!(s.rate(), 8_000);
    }

    // REQ: DRM-1
    #[test]
    fn the_image_goes_at_the_top_or_below_the_one_playing() {
        let top = 0x78_E000;
        // Nothing playing: at the top, 4 KB aligned.
        let s = place(top, 500_000, 300_000, None, 0).unwrap();
        assert!(s + 500_000 <= top && top - (s + 500_000) < 4096 && s.is_multiple_of(4096));
        // The playing image at the top: just below it, its scratch below that.
        let keep = (s, s + 500_000);
        let t = place(top, 400_000, 200_000, Some(keep), 0).unwrap();
        assert!(t + 400_000 <= keep.0 && t.is_multiple_of(4096));
        // The playing image lower down, the top free: back at the top.
        let u = place(top, 300_000, 100_000, Some((t, t + 400_000)), 0).unwrap();
        assert!(u >= t + 400_000 && u - 100_000 >= t + 400_000);
        // No room above the floor: refused.
        assert_eq!(place(top, 500_000, 300_000, Some(keep), keep.0 - 600_000), None);
        assert_eq!(place(1000, 2000, 0, None, 0), None);
    }

    fn step_all(names: &[&str], from: &str, step: Step) -> Option<String<48>> {
        let mut s = Stepper::<48>::new(from, step);
        for n in names {
            s.offer(n);
        }
        s.result().map(|r| r.try_into().unwrap())
    }

    // REQ: DRM-1
    #[test]
    fn the_stepper_goes_through_names_in_menu_order_and_wraps() {
        let names = [
            "Roland TR-808",
            "linn LinnDrum",
            "Oberheim DMX",
            "Akai MPC-60",
            "TR-808 Fischer",
        ];
        let next = |from| step_all(&names, from, Step::Next);
        let prev = |from| step_all(&names, from, Step::Previous);
        assert_eq!(next("").unwrap(), "Akai MPC-60");
        assert_eq!(next("Akai MPC-60").unwrap(), "linn LinnDrum");
        assert_eq!(next("linn LinnDrum").unwrap(), "Oberheim DMX");
        assert_eq!(next("TR-808 Fischer").unwrap(), "Akai MPC-60");
        assert_eq!(prev("Akai MPC-60").unwrap(), "TR-808 Fischer");
        assert_eq!(prev("Oberheim DMX").unwrap(), "linn LinnDrum");
        assert_eq!(prev("").unwrap(), "TR-808 Fischer");
        // A name not in the list steps from where it would sort.
        assert_eq!(next("M").unwrap(), "Oberheim DMX");
        // Letters: the first at or after it, any case; past the last: the first.
        assert_eq!(step_all(&names, "", Step::Letter(b'r')).unwrap(), "Roland TR-808");
        assert_eq!(step_all(&names, "", Step::Letter(b'M')).unwrap(), "Oberheim DMX");
        assert_eq!(step_all(&names, "", Step::Letter(b'z')).unwrap(), "Akai MPC-60");
        assert_eq!(step_all(&[], "x", Step::Next), None);
        // Without wrapping: nothing past either end.
        let mut s = Stepper::<48>::new("TR-808 Fischer", Step::Next);
        let mut b = Stepper::<48>::new("Akai MPC-60", Step::Previous);
        for n in names {
            s.offer(n);
            b.offer(n);
        }
        assert_eq!((s.found(), s.result()), (None, Some("Akai MPC-60")));
        assert_eq!((b.found(), b.result()), (None, Some("TR-808 Fischer")));
        // Too long for the stepper: left out.
        assert_eq!(step_all(&["a".repeat(60).as_str()], "", Step::Next), None);
    }

    /// The Kit row from `from`: the built-in kits `builtin`, the card's `card`.
    fn row(builtin: &[&str], card: &[&str], from: &str, step: Step) -> Option<String<48>> {
        step_kit_row::<_, 48>(
            from,
            step,
            || builtin.iter().copied(),
            |st| {
                for n in card {
                    st.offer(n);
                }
            },
        )
    }

    // REQ: DRM-1
    #[test]
    fn the_kit_row_has_the_built_in_kits_first_then_the_cards() {
        // In the blob's order (not sorted), then the card's in the menu's order.
        let builtin = ["TR-909 JGB", "CR-78 oceansonmars", "TR-808 Fischer"];
        let card = ["Roland TR-808", "Akai MPC-60", "TR-909 JGB"];
        let next = |from| row(&builtin, &card, from, Step::Next).unwrap();
        let prev = |from| row(&builtin, &card, from, Step::Previous).unwrap();
        assert_eq!(next(""), "builtin:TR-909 JGB");
        assert_eq!(next("builtin:TR-909 JGB"), "builtin:CR-78 oceansonmars");
        assert_eq!(next("builtin:CR-78 oceansonmars"), "builtin:TR-808 Fischer");
        // Across the boundary both ways, and round at both ends.
        assert_eq!(next("builtin:TR-808 Fischer"), "Akai MPC-60");
        assert_eq!(next("Akai MPC-60"), "Roland TR-808");
        assert_eq!(next("Roland TR-808"), "TR-909 JGB");
        assert_eq!(next("TR-909 JGB"), "builtin:TR-909 JGB");
        assert_eq!(prev("builtin:TR-909 JGB"), "TR-909 JGB");
        assert_eq!(prev("Akai MPC-60"), "builtin:TR-808 Fischer");
        assert_eq!(prev("builtin:CR-78 oceansonmars"), "builtin:TR-909 JGB");
        assert_eq!(prev(""), "TR-909 JGB");
        // The same name on the card and built in are two entries; the readable form is taken too.
        assert_eq!(next("TR-909 JGB (built in)"), "builtin:CR-78 oceansonmars");
        // Letters: a built-in kit first, then the card's from that letter on, else the first kit.
        assert_eq!(
            row(&builtin, &card, "", Step::Letter(b'c')).unwrap(),
            "builtin:CR-78 oceansonmars"
        );
        assert_eq!(row(&builtin, &card, "", Step::Letter(b'r')).unwrap(), "Roland TR-808");
        assert_eq!(
            row(&builtin, &card, "", Step::Letter(b'z')).unwrap(),
            "builtin:TR-909 JGB"
        );
        // No card: the built-in kits alone, round.
        assert_eq!(
            row(&builtin, &[], "builtin:TR-808 Fischer", Step::Next).unwrap(),
            "builtin:TR-909 JGB"
        );
        assert_eq!(
            row(&builtin, &[], "", Step::Previous).unwrap(),
            "builtin:TR-808 Fischer"
        );
        // No built-in kits: the card's as the stepper has them.
        assert_eq!(row(&[], &card, "TR-909 JGB", Step::Next).unwrap(), "Akai MPC-60");
        assert_eq!(row(&[], &card, "Akai MPC-60", Step::Previous).unwrap(), "TR-909 JGB");
        assert_eq!(row(&[], &[], "", Step::Next), None);
    }

    // REQ: DRM-1
    #[test]
    fn built_in_kit_names_are_marked_and_shown() {
        assert_eq!(builtin_kit("builtin:TR-909 JGB"), (true, "TR-909 JGB"));
        assert_eq!(builtin_kit(" BuiltIn: TR-909 JGB "), (true, "TR-909 JGB"));
        assert_eq!(builtin_kit("TR-909 JGB (Built In)"), (true, "TR-909 JGB"));
        assert_eq!(builtin_kit("TR-909 JGB"), (false, "TR-909 JGB"));
        assert_eq!(builtin_kit("builtin"), (false, "builtin"));
        assert_eq!(kit_key::<48>("TR-909 JGB (built in)").as_str(), "builtin:TR-909 JGB");
        assert_eq!(kit_key::<48>(" Linn ").as_str(), "Linn");
        let shown = |n, short| std::format!("{}", kit_shown(n, short));
        assert_eq!(shown("builtin:TR-909 JGB", false), "TR-909 JGB (built in)");
        assert_eq!(shown("builtin:TR-909 JGB", true), "+TR-909 JGB");
        assert_eq!(shown("Linn LinnDrum", true), "Linn LinnDrum");
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Arrangement (SPEC §13.8, REQ GEN-6, GEN-8): a track is a template of sections; each bar has an energy, and each
//! role plays when the energy reaches its threshold (decided every 4 bars, with the spec's overrides).

use super::rng::GenRng;
use super::style::{BassIdiom, Form, KickIdiom, StyleId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Intro,
    Build,
    Drop,
    Breakdown,
    Groove,
    Outro,
    /// The drift form's (SPEC §13.15.4, ambient): layers enter, all play, layers leave. Appended, so the kinds above
    /// keep their numbers in `Marker`.
    Rise,
    Float,
    Ebb,
    /// The song form's (SPEC §13.15.4, PLAN M9.2): pop80, eurodance by chance.
    Verse,
    PreChorus,
    Chorus,
    Bridge,
    Solo,
    /// The process form's (minimal): roles and figures enter, the cycle repeats, the lead phases, all thins out.
    Add,
    Cycle,
    Phase,
    Thin,
    /// The cut-up form's (cutup, PLAN M9.4): 1 or 2 bars cut off from a beat on (SPEC §13.15.4).
    Stop,
    /// The jazz form's (PLAN M9.5, SPEC §13.15.9): the head (in and out), and a chorus of trading fours (4 bars of
    /// the soloist, 4 of the drums). Its solos are `Solo`, its intro `Intro`, its tag ending `Outro`.
    Head,
    Trade,
}

impl SectionKind {
    /// Every kind, in `Marker` order (`kind as u8` indexes it).
    pub const ALL: [SectionKind; 21] = [
        Intro, Build, Drop, Breakdown, Groove, Outro, Rise, Float, Ebb, Verse, PreChorus, Chorus, Bridge, Solo, Add,
        Cycle, Phase, Thin, Stop, Head, Trade,
    ];

    /// The kind of a `Marker::section` number.
    pub fn from_index(i: u8) -> Option<SectionKind> {
        SectionKind::ALL.get(usize::from(i)).copied()
    }

    /// Energy at the section's first and last bar, before the mood's scaling (SPEC §13.8, §13.15.4).
    fn energy(self, form: Form) -> (u32, u32) {
        match self {
            // The song form's intro: 40 (SPEC §13.15.4).
            SectionKind::Intro if form == Form::Song => (40, 40),
            SectionKind::Intro => (30, 45),
            SectionKind::Build => (45, 90),
            SectionKind::Drop => (90, 90),
            SectionKind::Groove => (70, 80),
            SectionKind::Breakdown => (25, 25),
            SectionKind::Outro => (45, 20),
            // Drift: no drops or builds, energy 20–50.
            SectionKind::Rise => (20, 40),
            SectionKind::Float => (45, 50),
            SectionKind::Ebb => (40, 25),
            // Song: verse 55, pre-chorus 55 → 75, chorus 85 (the last +5, `Plan::energy`), bridge 40, solo 80.
            SectionKind::Verse => (55, 55),
            SectionKind::PreChorus => (55, 75),
            SectionKind::Chorus => (85, 85),
            SectionKind::Bridge => (40, 40),
            SectionKind::Solo => (80, 80),
            // Process: swells, not drops (the roles are the form's, `Plan::plays`; this is for the lights).
            SectionKind::Add => (40, 70),
            SectionKind::Cycle => (70, 75),
            SectionKind::Phase => (65, 70),
            SectionKind::Thin => (60, 35),
            // Cut-up: a stop cuts a groove short.
            SectionKind::Stop => (80, 80),
            // Jazz: the head 70, solos 80 (above), trading 85; the tag falls as an outro.
            SectionKind::Head => (70, 70),
            SectionKind::Trade => (85, 85),
        }
    }
}

use SectionKind::{
    Add, Breakdown, Bridge, Build, Chorus, Cycle, Drop, Ebb, Float, Groove, Head, Intro, Outro, Phase, PreChorus, Rise,
    Solo, Stop, Thin, Trade, Verse,
};

/// The most sections a plan has (the cut-up form's drawn template R: up to 20).
pub const MAX_SECTIONS: usize = 20;

/// Template R (SPEC §13.15.4): an intro, then groove, breakdown and drop pieces of 4 or 8 bars, now and then a stop of
/// 1 or 2 bars (never two in a row, never straight after the intro), an outro of 8 last; 12–20 sections, 80–112
/// bars.
pub fn cut_up(rng: &mut GenRng) -> ([(SectionKind, u8); MAX_SECTIONS], usize) {
    let mut out = [(Intro, 0u8); MAX_SECTIONS];
    let intro = if rng.chance(50) { 8 } else { 4 };
    out[0] = (Intro, intro);
    let mut n = 1usize;
    // The pieces' bars (a multiple of 4): 80–104 with the intro and outro; stops add at most 8.
    let target = 80 + 4 * rng.below(7);
    let mut left = target - u32::from(intro) - 8;
    let mut stops = 0u32;
    let mut prev = Intro;
    while left > 0 && n + 1 < MAX_SECTIONS {
        // Room for the outro and every piece left at 8 bars; at least 12 sections with 4-bar pieces.
        let crowded = n + 1 + left.div_ceil(8) as usize + 1 >= MAX_SECTIONS;
        let sparse = n + 1 + (left / 4) as usize <= 12;
        if !crowded && prev != Stop && prev != Intro && stops + 2 <= 8 && rng.chance(25) {
            let len = 1 + rng.below(2) as u8;
            out[n] = (Stop, len);
            stops += u32::from(len);
            prev = Stop;
            n += 1;
            continue;
        }
        let len = if left >= 8 && !sparse && (crowded || rng.chance(40)) {
            8
        } else {
            4.min(left as u8)
        };
        let mut kind = [Groove, Breakdown, Drop][rng.weighted(&[4, 2, 3])];
        if kind == Breakdown && prev == Breakdown {
            kind = Groove;
        }
        out[n] = (kind, len);
        left -= u32::from(len);
        prev = kind;
        n += 1;
    }
    out[n] = (Outro, 8);
    (out, n + 1)
}

/// The jazz form's tag ending (SPEC §13.15.9) in bars of 4/4 (`per` times in the waltz): the last turnaround three
/// times (2 bars each); then the tonic held 2 bars and the breath where the next track loads.
pub const fn jazz_tag(per: u8) -> u8 {
    6 * per + 3
}

/// A jazz track's sections (SPEC §13.15.9), drawn per track: an intro of 4 or 8 bars, the head (`chorus` bars: an
/// AABA of 32, or two 12-bar blues choruses), solo choruses (a section per soloist: the piano's, then in a
/// `quartet` the horn's; 1–2 choruses of an AABA, 3–4 of a blues each; a ballad one chorus in all), trading fours
/// (a head's length, 30 % of swinging tracks with a quartet or 20 % of trios, never in a ballad), the head out, the
/// tag (`jazz_tag`). `per`: bars of the track's meter per 4/4 bar of the changes (the waltz: 2, a chord a bar).
pub fn jazz(
    rng: &mut GenRng,
    chorus: u8,
    blues: bool,
    ballad: bool,
    quartet: bool,
    per: u8,
) -> ([(SectionKind, u8); MAX_SECTIONS], usize) {
    let mut out = [(Intro, 0u8); MAX_SECTIONS];
    let mut n = 0;
    let mut push = |kind: SectionKind, len: u8| {
        if let Some(s) = out.get_mut(n) {
            *s = (kind, len);
            n += 1;
        }
    };
    push(Intro, if rng.chance(50) { 4 } else { 8 } * per);
    let head = if blues { chorus.saturating_mul(2) } else { chorus };
    push(Head, head);
    let soloists = if quartet && !ballad { 2 } else { 1 };
    for _ in 0..soloists {
        let choruses = match (ballad, blues) {
            (true, _) => 1,
            (false, true) => 3 + rng.below(2) as u8,
            (false, false) => 1 + rng.below(2) as u8,
        };
        push(Solo, chorus.saturating_mul(choruses));
    }
    if !ballad && rng.chance(if quartet { 30 } else { 20 }) {
        push(Trade, head);
    }
    push(Head, head);
    push(Outro, jazz_tag(per));
    (out, n)
}

/// The templates (SPEC §13.8): A club, B short, C hypnotic, D long.
pub const TEMPLATES: [&[(SectionKind, u8)]; 4] = [
    &[
        (Intro, 16),
        (Build, 8),
        (Drop, 16),
        (Breakdown, 16),
        (Build, 8),
        (Drop, 16),
        (Outro, 16),
    ],
    &[
        (Intro, 8),
        (Build, 8),
        (Drop, 16),
        (Breakdown, 8),
        (Build, 8),
        (Drop, 16),
        (Outro, 8),
    ],
    &[(Intro, 16), (Groove, 32), (Breakdown, 8), (Groove, 32), (Outro, 16)],
    &[
        (Intro, 32),
        (Build, 16),
        (Drop, 32),
        (Breakdown, 32),
        (Build, 16),
        (Drop, 32),
        (Outro, 32),
    ],
];

/// The drift form's templates (SPEC §13.15.4): S long drift, T two waves.
pub const DRIFT_TEMPLATES: [&[(SectionKind, u8)]; 2] = [
    &[(Intro, 16), (Rise, 32), (Float, 32), (Ebb, 32), (Outro, 16)],
    &[
        (Intro, 8),
        (Rise, 16),
        (Float, 24),
        (Ebb, 16),
        (Rise, 16),
        (Float, 16),
        (Outro, 8),
    ],
];

/// The song form's templates (SPEC §13.15.4): E verse–chorus, F with pre-chorus, G short, H riff.
pub const SONG_TEMPLATES: [&[(SectionKind, u8)]; 4] = [
    &[
        (Intro, 8),
        (Verse, 16),
        (Chorus, 16),
        (Verse, 16),
        (Chorus, 16),
        (Bridge, 8),
        (Chorus, 16),
        (Outro, 8),
    ],
    &[
        (Intro, 8),
        (Verse, 16),
        (PreChorus, 8),
        (Chorus, 16),
        (Verse, 16),
        (PreChorus, 8),
        (Chorus, 16),
        (Solo, 16),
        (Chorus, 16),
        (Outro, 8),
    ],
    &[
        (Intro, 4),
        (Verse, 8),
        (Chorus, 8),
        (Verse, 8),
        (Chorus, 8),
        (Bridge, 8),
        (Chorus, 16),
        (Outro, 4),
    ],
    &[
        (Intro, 8),
        (Verse, 16),
        (Chorus, 8),
        (Verse, 16),
        (Chorus, 8),
        (Solo, 16),
        (Breakdown, 8),
        (Chorus, 16),
        (Outro, 4),
    ],
];

/// The loop form's templates (SPEC §13.15.10, §13.15.12): no builds or drops. U long dub and V two dub-outs (dub
/// techno: grooves drifting for 24–48 bars, breakdowns where kick and bass leave and the stabs echo on); W beat tape
/// and X beat tape with a second break (lo-fi: short loops, a break where the beat drops out). Weighted by
/// `Style::template_bonus`.
pub const LOOP_TEMPLATES: [&[(SectionKind, u8)]; 4] = [
    &[(Intro, 16), (Groove, 32), (Breakdown, 16), (Groove, 48), (Outro, 16)],
    &[
        (Intro, 16),
        (Groove, 24),
        (Breakdown, 8),
        (Groove, 32),
        (Breakdown, 8),
        (Groove, 24),
        (Outro, 16),
    ],
    &[(Intro, 4), (Groove, 16), (Breakdown, 4), (Groove, 16), (Outro, 8)],
    &[
        (Intro, 8),
        (Groove, 16),
        (Breakdown, 8),
        (Groove, 16),
        (Breakdown, 4),
        (Groove, 16),
        (Outro, 8),
    ],
];

/// The blues form's templates (SPEC §13.15.13): choruses of 12 bars behind a four-bar turnaround; long, and slow.
pub const BLUES_TEMPLATES: [&[(SectionKind, u8)]; 2] = [
    &[
        (Intro, 4),
        (Groove, 24),
        (Solo, 24),
        (Breakdown, 12),
        (Solo, 12),
        (Groove, 12),
        (Outro, 12),
    ],
    &[(Intro, 4), (Groove, 12), (Solo, 24), (Groove, 12), (Outro, 12)],
];

/// The process form's templates (SPEC §13.15.4): P arch, Q cycle.
pub const PROCESS_TEMPLATES: [&[(SectionKind, u8)]; 2] = [
    &[
        (Intro, 8),
        (Add, 24),
        (Cycle, 16),
        (Phase, 24),
        (Cycle, 16),
        (Thin, 16),
        (Outro, 8),
    ],
    &[
        (Intro, 4),
        (Add, 16),
        (Cycle, 32),
        (Thin, 8),
        (Add, 16),
        (Cycle, 16),
        (Outro, 4),
    ],
];

/// The process form's roles, in the order an add brings them in (one every 4 bars) and a thin takes them out
/// backwards: the arp's figure, the pad's pulse, the bass, the lead's figure (SPEC §13.15.4).
pub const PROCESS_ORDER: [Role; 4] = [Role::Arp, Role::Pad, Role::Bass, Role::Lead];

/// The drift form's layers (SPEC §13.15.4) and the role each plays: the drone (bass), the pad, the texture (arp)
/// and the fragments (lead). The drone and the pad come in with the intro; a rise brings the others in, one every 8
/// bars; an ebb takes the fragments, the texture and then the drone out, one every 8 bars; the outro leaves the pad.
pub const LAYERS: [Role; 4] = [Role::Bass, Role::Pad, Role::Arp, Role::Lead];
const DRONE: usize = 0;
const PAD: usize = 1;
/// The order an ebb (and an outro) takes the layers out in: the drone last; the pad stays.
const LEAVING: [usize; 3] = [3, 2, DRONE];
/// Bars a layer takes to fade in or out (the intro's drone and pad: the whole intro).
pub const FADE: u32 = 8;

/// The roles of a track (SPEC §13.8 table), in threshold order of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Kick,
    Clap,
    ClosedHat,
    OpenHat,
    Perc,
    Bass,
    Lead,
    Pad,
    Arp,
}

impl Role {
    fn threshold(self) -> i32 {
        match self {
            Role::Kick => 35,
            Role::Clap => 50,
            Role::ClosedHat => 20,
            Role::OpenHat => 60,
            Role::Perc => 55,
            Role::Bass => 40,
            Role::Lead => 65,
            Role::Pad => 0,
            Role::Arp => 50,
        }
    }
}

/// Where a bar is: its section (index, kind, length) and its position in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At {
    pub section: usize,
    pub kind: SectionKind,
    pub pos: u32,
    pub len: u32,
    /// The next section's kind (`None` at the end).
    pub next: Option<SectionKind>,
}

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// The template's sections (`n` of them): a copy, since the cut-up form draws its own.
    sections: [(SectionKind, u8); MAX_SECTIONS],
    n: u8,
    /// The mood's energy scaling: 0.5 + energy/200, in percent (50–100).
    scale: u32,
    density: i32,
    mood_energy: u8,
    /// The style's threshold shifts per role (`Style::role_shift`).
    shift: [i8; 9],
    /// The form (SPEC §13.15.4), and whether the style has no drums to hand over with (Beat `None` or `Soft`):
    /// then an outro's last 8 bars are the pad on the home chord and its last bar starts nothing.
    form: Form,
    drumless: bool,
    /// The process form's order of entry (`PROCESS_ORDER`, or the style's table's).
    order: [Role; 4],
    /// The rhythm guitar's riff (metal, `BassIdiom::Riff`): the arp plays in the song form's verses and solos too.
    riff: bool,
}

impl Plan {
    /// A jazz track's plan (`jazz`'s sections, `Form::Jazz`): the composer plays its roles itself (`plays` isn't
    /// asked); its last bar is the breath of the drumless hand-over (SPEC §13.15.9).
    pub fn jazz(energy: u8, density: u8, sections: &[(SectionKind, u8)]) -> Plan {
        Plan {
            form: Form::Jazz,
            ..Plan::with(sections, energy, density)
        }
    }
}

/// The 16-bar drop of PLAN M7.3 (tests, `--loop`).
const LOOP: &[(SectionKind, u8)] = &[(Drop, 16)];

impl Plan {
    /// Picks a template of `form` (the style's, or the song form a club style drew; SPEC §13.8 and the owner's
    /// choice 4: C likelier at high energy and in Techno; D, 192 bars, only at low energy).
    pub fn new(energy: u8, density: u8, style: StyleId, form: Form, rng: &mut GenRng) -> Plan {
        let e = energy.min(100);
        let s = style.style();
        let b = s.template_bonus;
        let sections = match form {
            Form::Club => {
                let weights = [4 + b[0], 3 + b[1], 2 + e / 25 + b[2], if e < 40 { 2 } else { 0 } + b[3]];
                TEMPLATES[rng.weighted(&weights)]
            }
            Form::Drift => DRIFT_TEMPLATES[rng.weighted(&[1 + b[0], 1 + b[1]])],
            Form::Song => SONG_TEMPLATES[rng.weighted(&s.song_templates)],
            Form::Process => PROCESS_TEMPLATES[rng.weighted(&[1 + b[0], 1 + b[1]])],
            Form::Loop => LOOP_TEMPLATES[rng.weighted(&b)],
            Form::Blues => BLUES_TEMPLATES[rng.weighted(&[1 + e / 25, 3])],
            Form::CutUp | Form::Jazz => &[],
        };
        let mut plan = Plan::with(sections, energy, density);
        if form == Form::CutUp {
            let (cut, n) = cut_up(rng);
            plan.sections = cut;
            plan.n = n as u8;
        }
        Plan {
            shift: s.role_shift,
            form,
            drumless: matches!(s.kick, KickIdiom::None | KickIdiom::Soft),
            riff: s.bass == BassIdiom::Riff,
            order: s.table.map_or(PROCESS_ORDER, |t| t.order),
            ..plan
        }
    }

    /// A single 16-bar drop.
    pub fn loop16(energy: u8, density: u8) -> Plan {
        Plan::with(LOOP, energy, density)
    }

    fn with(sections: &[(SectionKind, u8)], energy: u8, density: u8) -> Plan {
        let mut copy = [(Intro, 0u8); MAX_SECTIONS];
        let n = sections.len().min(MAX_SECTIONS);
        copy[..n].copy_from_slice(&sections[..n]);
        Plan {
            sections: copy,
            n: n as u8,
            scale: 50 + u32::from(energy.min(100)) / 2,
            density: i32::from(density.min(100)),
            mood_energy: energy,
            shift: [0; 9],
            form: Form::Club,
            drumless: false,
            riff: false,
            order: PROCESS_ORDER,
        }
    }

    /// The same sections for another mood energy.
    pub fn with_energy(&self, energy: u8) -> Plan {
        Plan {
            shift: self.shift,
            form: self.form,
            drumless: self.drumless,
            riff: self.riff,
            order: self.order,
            ..Plan::with(self.sections(), energy, self.density as u8)
        }
    }

    pub fn bars(&self) -> u32 {
        self.sections().iter().map(|s| u32::from(s.1)).sum()
    }

    pub fn sections(&self) -> &[(SectionKind, u8)] {
        self.sections.get(..usize::from(self.n)).unwrap_or(&[])
    }

    pub fn form(&self) -> Form {
        self.form
    }

    /// No drums to hand over with (SPEC §13.15.4): the outro ends on the pad's home chord and a bar of breath.
    pub fn drumless(&self) -> bool {
        self.drumless
    }

    /// The drumless hand-over's bar (SPEC §13.15.4; the jazz form's too, §13.15.9): the plan's last, where nothing
    /// starts and the next track loads.
    pub fn is_breath(&self, bar: u32) -> bool {
        let tag = self.form == Form::Jazz && self.at(bar).kind == Outro;
        (self.drumless || tag) && bar + 1 == self.bars()
    }

    /// The drumless hand-over's held home chord: an outro's last 8 bars.
    pub fn is_hold(&self, bar: u32) -> bool {
        let at = self.at(bar);
        self.drumless && at.kind == Outro && at.len - at.pos <= 8
    }

    /// A drift layer (`LAYERS` index) in bar `bar` (SPEC §13.15.4): `None` when silent, else its expression over
    /// the bar (from, to): rising over `FADE` bars after it enters, falling over `FADE` after it leaves, else 1.
    pub fn layer(&self, layer: usize, bar: u32) -> Option<(f32, f32)> {
        // Each layer's last entry and exit before or at `bar`: (bar, fade bars).
        let mut enter: [Option<(u32, u32)>; 4] = [None; 4];
        let mut leave: [Option<(u32, u32)>; 4] = [None; 4];
        let present =
            |e: &[Option<(u32, u32)>; 4], l: &[Option<(u32, u32)>; 4], k: usize| e[k].is_some() && l[k].is_none();
        let mut start = 0u32;
        for (i, &(kind, len)) in self.sections().iter().enumerate() {
            let len = u32::from(len);
            if start > bar {
                break;
            }
            match kind {
                Intro if i == 0 => {
                    enter[DRONE] = Some((start, len.max(1)));
                    enter[PAD] = Some((start, len.max(1)));
                }
                Rise | Float => {
                    // A rise: one missing layer every 8 bars; a float: all that are missing, at once.
                    let mut p = 0;
                    while p < len && start + p <= bar {
                        for k in 0..LAYERS.len() {
                            if !present(&enter, &leave, k) {
                                enter[k] = Some((start + p, FADE));
                                leave[k] = None;
                                if kind == Rise {
                                    break;
                                }
                            }
                        }
                        if kind == Float {
                            break;
                        }
                        p += 8;
                    }
                }
                Ebb => {
                    let mut p = 0;
                    while p < len && start + p <= bar {
                        if let Some(&k) = LEAVING.iter().find(|&&k| present(&enter, &leave, k)) {
                            leave[k] = Some((start + p, FADE));
                        }
                        p += 8;
                    }
                }
                Outro => {
                    // All but the pad go, gone before the outro's last two bars (the pad alone, then the breath).
                    for k in LEAVING {
                        if present(&enter, &leave, k) {
                            leave[k] = Some((start, len.saturating_sub(2).clamp(1, FADE)));
                        }
                    }
                }
                _ => {}
            }
            start += len;
        }
        let (eb, ef) = enter.get(layer).copied().flatten()?;
        if bar < eb {
            return None;
        }
        let ramp = |b0: u32, f: u32, b: u32| (b.saturating_sub(b0) as f32 / f as f32).min(1.0);
        let (mut from, mut to) = (ramp(eb, ef, bar), ramp(eb, ef, bar + 1));
        if let Some((lb, lf)) = leave.get(layer).copied().flatten()
            && bar >= lb
        {
            if bar >= lb + lf {
                return None;
            }
            from *= 1.0 - ramp(lb, lf, bar);
            to *= 1.0 - ramp(lb, lf, bar + 1);
        }
        Some((from, to))
    }

    pub fn at(&self, bar: u32) -> At {
        let mut start = 0;
        let sections = self.sections();
        for (i, &(kind, len)) in sections.iter().enumerate() {
            let len = u32::from(len);
            if bar < start + len || i + 1 == sections.len() {
                return At {
                    section: i,
                    kind,
                    pos: bar.saturating_sub(start).min(len - 1),
                    len,
                    next: sections.get(i + 1).map(|s| s.0),
                };
            }
            start += len;
        }
        At {
            section: 0,
            kind: Drop,
            pos: 0,
            len: 1,
            next: None,
        }
    }

    /// Energy 0–100 of a bar: linear inside its section, scaled by the mood. The song form's last chorus is 5 more.
    pub fn energy(&self, bar: u32) -> u32 {
        let at = self.at(bar);
        let (from, to) = at.kind.energy(self.form);
        let span = at.len.saturating_sub(1).max(1);
        let mut e = from * (span - at.pos.min(span)) / span + to * at.pos.min(span) / span;
        if at.kind == Chorus && self.last_of(Chorus) == Some(at.section) {
            e += 5;
        }
        e * self.scale / 100
    }

    /// The index of the last section of `kind`.
    pub fn last_of(&self, kind: SectionKind) -> Option<usize> {
        self.sections().iter().rposition(|s| s.0 == kind)
    }

    /// The first bar of section `section`.
    pub fn start_of(&self, section: usize) -> u32 {
        self.sections().iter().take(section).map(|s| u32::from(s.1)).sum()
    }

    /// Whether a role plays in a bar: the energy at the start of its 4-bar group reaches the role's threshold
    /// (lowered by density above 50), with the spec's overrides.
    pub fn plays(&self, role: Role, bar: u32) -> bool {
        let at = self.at(bar);
        let group = bar - bar % 4;
        // A group starts no earlier than its section.
        let group = group.max(bar - at.pos);
        let e = self.energy(group) as i32;
        let shift = i32::from(self.shift.get(role as usize).copied().unwrap_or(0));
        let on = e >= role.threshold() + shift - (self.density - 50) / 4;
        // Drumless styles (SPEC §13.15.4): no drum roles (ambient's soft beat is the composer's, in floats); the
        // drift form's layers by `layer`; an outro's last 8 bars the pad alone (on the home chord), its last bar
        // nothing (the breath where the next track loads).
        if self.drumless {
            let drum = matches!(
                role,
                Role::Kick | Role::Clap | Role::ClosedHat | Role::OpenHat | Role::Perc
            );
            if drum || self.is_breath(bar) {
                return false;
            }
            if self.form == Form::Drift {
                return LAYERS
                    .iter()
                    .position(|&r| r == role)
                    .is_some_and(|k| self.layer(k, bar).is_some());
            }
            if self.is_hold(bar) {
                return role == Role::Pad;
            }
        }
        // The process form (SPEC §13.15.4): an intro of the arp's figure; an add brings in a role every 4 bars
        // (`PROCESS_ORDER`), a cycle or a phase has them all, a thin takes one out every 4 bars (the arp stays).
        if self.form == Form::Process {
            let n = match at.kind {
                Intro => 1,
                Add => 1 + at.pos / 4,
                Thin => 4u32.saturating_sub(at.pos / 4).max(1),
                _ => 4,
            };
            return self
                .order
                .iter()
                .position(|&r| r == role)
                .is_some_and(|k| (k as u32) < n);
        }
        // An outro's last 8 bars are the beat alone: no melodic parts (the next track's patches load there, SPEC
        // §13.11.1), and the kick and closed hat always (the next track's bar 0 follows on; without them a long,
        // quiet outro ended in silent bars).
        if at.kind == Outro && at.len - at.pos <= 8 {
            return matches!(role, Role::Kick | Role::ClosedHat);
        }
        // The song form (SPEC §13.15.4): a verse has the drums without the open hat, the bass, the pad (thinned by the
        // composer) and the lead; a pre-chorus adds the arp; a chorus has everything; a bridge half the drums (kick
        // and closed hat), the bass and the pad, the lead only in its second half; a solo all but the arp and perc.
        if self.form == Form::Song {
            use Role::{Arp, Bass, Clap, ClosedHat, Kick, Lead, Pad};
            // Metal's rhythm guitar (the arp) plays its riff in the verses and solos too.
            let riff = self.riff && role == Arp;
            let song = match at.kind {
                Verse => Some(riff || matches!(role, Kick | Clap | ClosedHat | Bass | Lead | Pad)),
                PreChorus => Some(matches!(role, Kick | Clap | ClosedHat | Bass | Lead | Pad | Arp)),
                Chorus => Some(true),
                Bridge => Some(match role {
                    Kick | ClosedHat | Bass | Pad => true,
                    Lead => at.pos >= at.len / 2,
                    _ => false,
                }),
                Solo => Some(riff || !matches!(role, Arp | Role::Perc)),
                _ => None,
            };
            if let Some(on) = song {
                return on;
            }
        }
        match role {
            Role::Kick => on && at.kind != Breakdown && !(at.kind == Build && at.pos + 1 == at.len),
            Role::Bass => on && at.kind != Breakdown,
            Role::Lead => on || (at.kind == Breakdown && e >= 20),
            Role::Pad => on && !(at.kind == Drop && self.mood_energy > 80 && self.density < 40),
            _ => on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-6
    #[test]
    fn templates_sum_and_energy_follows_the_sections() {
        let sums: Vec<u32> = TEMPLATES
            .iter()
            .map(|t| t.iter().map(|s| u32::from(s.1)).sum())
            .collect();
        assert_eq!(sums, [96, 72, 104, 192]);
        let p = Plan::with(TEMPLATES[0], 100, 50);
        assert_eq!(p.bars(), 96);
        assert_eq!((p.energy(0), p.energy(15)), (30, 45), "intro");
        // Builds rise bar by bar.
        let build: Vec<u32> = (16..24).map(|b| p.energy(b)).collect();
        assert!(build.windows(2).all(|w| w[1] > w[0]), "{build:?}");
        assert_eq!(p.energy(30), 90, "drop");
        assert_eq!(p.energy(40), 25, "breakdown");
        assert_eq!(p.at(95).kind, Outro);
        // A calm mood scales it all down.
        assert_eq!(Plan::with(TEMPLATES[0], 0, 50).energy(30), 45);
    }

    // REQ: GEN-6, GEN-8
    #[test]
    fn roles_change_on_4_bar_boundaries_with_the_overrides() {
        for t in TEMPLATES {
            let p = Plan::with(t, 70, 50);
            for role in [
                Role::Kick,
                Role::Clap,
                Role::ClosedHat,
                Role::Bass,
                Role::Lead,
                Role::Pad,
                Role::Arp,
            ] {
                for b in 1..p.bars() {
                    let at = p.at(b);
                    let changed = p.plays(role, b) != p.plays(role, b - 1);
                    // On a 4-bar or section boundary; and the kick's last-bar-of-build drop-out.
                    let ok =
                        b % 4 == 0 || at.pos == 0 || (role == Role::Kick && at.kind == Build && at.pos + 1 == at.len);
                    assert!(!changed || ok, "{role:?} changes at bar {b}");
                }
            }
            for b in 0..p.bars() {
                let at = p.at(b);
                if at.kind == Breakdown {
                    assert!(!p.plays(Role::Kick, b) && !p.plays(Role::Bass, b), "bar {b}");
                }
                if at.kind == Build && at.pos + 1 == at.len {
                    assert!(!p.plays(Role::Kick, b), "kick out in the last bar of a build");
                }
            }
            // The outro's last 8 bars: the beat alone (the next track loads its patches there and follows on).
            for b in p.bars() - 8..p.bars() {
                for role in [Role::Bass, Role::Lead, Role::Pad, Role::Arp] {
                    assert!(!p.plays(role, b), "{role:?} in outro bar {b}");
                }
                assert!(
                    p.plays(Role::Kick, b) && p.plays(Role::ClosedHat, b),
                    "the beat in outro bar {b}"
                );
            }
            // The drop has the kick and the bass.
            let drop = (0..p.bars())
                .find(|&b| p.at(b).kind == Drop || p.at(b).kind == Groove)
                .unwrap();
            assert!(p.plays(Role::Kick, drop + 4) && p.plays(Role::Bass, drop + 4));
        }
    }

    fn sums(t: &[&[(SectionKind, u8)]]) -> Vec<u32> {
        t.iter().map(|t| t.iter().map(|s| u32::from(s.1)).sum()).collect()
    }

    // REQ: GEN-13
    #[test]
    fn song_templates_sum_choruses_peak_and_the_roles_follow_the_sections() {
        // SPEC §13.15.4: E 104, F 128, G 64, H 100 bars.
        assert_eq!(sums(&SONG_TEMPLATES), [104, 128, 64, 100]);
        let all = |p: &Plan, b: u32| {
            [
                Role::Kick,
                Role::Clap,
                Role::ClosedHat,
                Role::OpenHat,
                Role::Perc,
                Role::Bass,
                Role::Lead,
                Role::Pad,
                Role::Arp,
            ]
            .map(|r| p.plays(r, b))
        };
        for (k, t) in SONG_TEMPLATES.iter().enumerate() {
            let p = Plan {
                form: Form::Song,
                ..Plan::with(t, 100, 50)
            };
            let energy = |kind: SectionKind| {
                (0..p.bars())
                    .filter(|&b| p.at(b).kind == kind)
                    .map(|b| p.energy(b))
                    .max()
            };
            let (verse, chorus) = (energy(Verse).unwrap(), energy(Chorus).unwrap());
            assert!(chorus > verse, "template {k}: chorus {chorus}, verse {verse}");
            assert_eq!(p.energy(0), 40, "the song intro");
            // The last chorus is 5 more than the others.
            let last = p.start_of(p.last_of(Chorus).unwrap());
            let first = (0..p.bars()).find(|&b| p.at(b).kind == Chorus).unwrap();
            assert_eq!(p.energy(last), p.energy(first) + 5, "template {k}");
            for b in 0..p.bars() {
                let at = p.at(b);
                let [kick, clap, hat, open, perc, bass, lead, pad, arp] = all(&p, b);
                match at.kind {
                    Verse => assert_eq!(
                        [kick, clap, hat, open, perc, bass, lead, pad, arp],
                        [true, true, true, false, false, true, true, true, false],
                        "verse {b}"
                    ),
                    PreChorus => assert!(arp && lead && kick && !open, "pre-chorus {b}"),
                    Chorus => assert!([kick, clap, hat, open, perc, bass, lead, pad, arp].iter().all(|&x| x)),
                    Bridge => {
                        assert!(kick && hat && pad && !clap && !open && !arp, "bridge {b}");
                        assert_eq!(
                            lead,
                            at.pos >= at.len / 2,
                            "bridge {b}: the lead in its second half only"
                        );
                    }
                    Solo => assert!(lead && kick && !arp, "solo {b}"),
                    _ => {}
                }
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn jazz_templates_play_intro_head_solos_fours_head_out_and_tag() {
        let mut r = GenRng::new(7);
        let mut trades = 0;
        for k in 0..400u32 {
            let (blues, ballad, quartet, per) = (k % 2 == 0, k % 3 == 0, k % 5 < 2, 1 + (k % 7 == 0) as u8);
            let chorus = if blues { 12 } else { 32 } * per;
            let (s, n) = jazz(&mut r, chorus, blues, ballad, quartet, per);
            let s = &s[..n];
            let head = if blues { 2 * chorus } else { chorus };
            assert!(s[0].0 == Intro && [4 * per, 8 * per].contains(&s[0].1), "{s:?}");
            assert_eq!(
                (s[1], s[n - 2], s[n - 1]),
                ((Head, head), (Head, head), (Outro, jazz_tag(per)))
            );
            let solos: Vec<u8> = s.iter().filter(|x| x.0 == Solo).map(|x| x.1).collect();
            assert_eq!(solos.len(), if quartet && !ballad { 2 } else { 1 }, "{s:?}");
            for len in solos {
                let choruses = len / chorus;
                assert_eq!(len % chorus, 0);
                let ok = match (ballad, blues) {
                    (true, _) => choruses == 1,
                    (false, true) => (3..=4).contains(&choruses),
                    (false, false) => (1..=2).contains(&choruses),
                };
                assert!(ok, "{s:?}");
            }
            let t = s.iter().filter(|x| x.0 == Trade).count();
            assert!(t <= 1 && (t == 0 || (!ballad && s[n - 3] == (Trade, head))), "{s:?}");
            trades += t;
            let plan = Plan::jazz(60, 50, s);
            assert!(plan.is_breath(plan.bars() - 1) && !plan.is_breath(plan.bars() - 2));
        }
        assert!((40..120).contains(&trades), "{trades} tracks of 400 trade fours");
    }

    // REQ: GEN-16
    #[test]
    fn loop_templates_have_no_builds_or_drops_and_each_style_draws_its_own() {
        // SPEC §13.15.10–12: U and V long (dub techno), W and X short (lo-fi); intro first, outro last, grooves and
        // breakdowns between, never a build or a drop; the kick and bass leave in a breakdown.
        let sums: Vec<u32> = LOOP_TEMPLATES
            .iter()
            .map(|t| t.iter().map(|s| u32::from(s.1)).sum())
            .collect();
        assert_eq!(sums, [128, 128, 48, 76]);
        for t in LOOP_TEMPLATES {
            assert!(t[0].0 == Intro && t[t.len() - 1].0 == Outro && t.len() >= 5);
            assert!(
                t.iter().all(|s| matches!(s.0, Intro | Groove | Breakdown | Outro)),
                "{t:?}"
            );
        }
        for (style, own) in [(StyleId::DubTechno, [0, 1]), (StyleId::LoFi, [2, 3])] {
            let mut seen = [false; 4];
            for seed in 0..40 {
                let p = Plan::new(60, 50, style, Form::Loop, &mut GenRng::new(seed));
                assert_eq!(p.form(), Form::Loop);
                let k = LOOP_TEMPLATES.iter().position(|t| *t == p.sections()).unwrap();
                seen[k] = true;
                let b = p.start_of(2);
                assert_eq!(p.at(b).kind, Breakdown);
                assert!(!p.plays(Role::Kick, b) && !p.plays(Role::Bass, b), "{style:?}");
            }
            let want: Vec<bool> = (0..4).map(|k| own.contains(&k)).collect();
            assert_eq!(seen.to_vec(), want, "{style:?}");
        }
    }

    // REQ: GEN-13
    #[test]
    fn cut_up_templates_are_drawn_within_their_limits() {
        // SPEC §13.15.4, template R: 12–20 sections, intro first, outro 8 last, pieces of 4 or 8 bars from groove,
        // breakdown and drop, stops of 1 or 2 bars never two in a row (so at most 2 stop bars running) and never in
        // the last 8 bars; 80–112 bars; drawn per track.
        let (mut stops, mut kinds, mut lens) = (0, [0u32; 3], [false; 2]);
        let mut seen = std::collections::HashSet::new();
        for seed in 0..1000u32 {
            let p = Plan::new(60, 50, StyleId::Cutup, Form::CutUp, &mut GenRng::new(seed));
            let s = p.sections();
            assert_eq!(p.form(), Form::CutUp);
            assert!((12..=20).contains(&s.len()), "{seed}: {} sections", s.len());
            assert!((80..=112).contains(&p.bars()), "{seed}: {} bars", p.bars());
            assert_eq!(s[0].0, Intro);
            assert_eq!(s[s.len() - 1], (Outro, 8));
            for w in s.windows(2) {
                assert!(!(w[0].0 == Stop && w[1].0 == Stop), "{seed}: {s:?}");
            }
            for &(kind, len) in &s[1..s.len() - 1] {
                match kind {
                    Stop => {
                        assert!((1..=2).contains(&len));
                        stops += 1;
                    }
                    Groove | Breakdown | Drop => {
                        assert!(len == 4 || len == 8, "{seed}: {s:?}");
                        kinds[[Groove, Breakdown, Drop].iter().position(|&k| k == kind).unwrap_or(0)] += 1;
                        lens[usize::from(len == 8)] = true;
                    }
                    _ => panic!("{seed}: {kind:?}"),
                }
            }
            let last8 = p.bars() - 8;
            assert!((last8..p.bars()).all(|b| p.at(b).kind == Outro));
            seen.insert(format!("{s:?}"));
        }
        assert!(stops > 500 && kinds.iter().all(|&k| k > 500) && lens == [true, true]);
        assert!(seen.len() > 900, "drawn per track: {}", seen.len());
    }

    // REQ: GEN-13
    #[test]
    fn process_templates_sum_and_roles_enter_and_leave_one_by_one() {
        // SPEC §13.15.4: P 112, Q 96 bars.
        assert_eq!(sums(&PROCESS_TEMPLATES), [112, 96]);
        for t in PROCESS_TEMPLATES {
            let p = Plan {
                form: Form::Process,
                drumless: true,
                ..Plan::with(t, 60, 50)
            };
            for b in 0..p.bars() {
                let at = p.at(b);
                if p.is_hold(b) {
                    // The drumless hand-over: the pad alone on the home chord, then the breath.
                    assert!(
                        PROCESS_ORDER
                            .iter()
                            .all(|&r| p.plays(r, b) == (r == Role::Pad && !p.is_breath(b)))
                    );
                    continue;
                }
                let n = PROCESS_ORDER.iter().filter(|&&r| p.plays(r, b)).count() as u32;
                // In order: never a later role without the ones before it.
                let on: Vec<bool> = PROCESS_ORDER.iter().map(|&r| p.plays(r, b)).collect();
                assert!(on.windows(2).all(|w| w[0] || !w[1]), "bar {b}: {on:?}");
                match at.kind {
                    Intro => assert_eq!(n, 1, "intro {b}: the arp's figure"),
                    Add => assert_eq!(n, (1 + at.pos / 4).min(4), "add {b}"),
                    Cycle | Phase => assert_eq!(n, 4, "{:?} {b}", at.kind),
                    Thin => assert_eq!(n, (4 - (at.pos / 4).min(3)), "thin {b}"),
                    _ => {}
                }
                for r in [Role::Kick, Role::Clap, Role::ClosedHat, Role::OpenHat, Role::Perc] {
                    assert!(!p.plays(r, b), "no drums");
                }
            }
        }
        // Every kind has its marker number.
        for (i, k) in SectionKind::ALL.iter().enumerate() {
            assert_eq!(*k as usize, i);
            assert_eq!(SectionKind::from_index(i as u8), Some(*k));
        }
        assert_eq!(SectionKind::from_index(21), None);
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The composer (SPEC §13.9): a track id → one `Pattern` per bar. So far a fixed 16-bar "drop": kick, clap, hats,
//! a bass idiom on the chord root, a pad on the progression's triads and (second half) a lead, steered by the style
//! (§13.14), the seed and the mood's chaos (§13.9 "generator per role"): hats Euclidean / cellular automaton /
//! logistic map, bass with a pink walk, lead melody pink or Hénon over a Euclidean or logistic rhythm. The drum
//! kit's 43 parameters are drawn within the style's ranges. The song plan (sections, energy) comes in M7.8.

use super::arrange::{LAYERS, Plan, Role, SectionKind};
use super::figure::{CELLS, Figure, voice_tone};
use super::harmony::{self, ChordKind, MAJOR_PROGRESSIONS, Prog, Scale};
use super::jazz::{self, Chart, Chord, Line, Variant};
use super::lsystem;
use super::maps::{Henon, Logistic};
use super::orbit::Orbit;
use super::pink::Pink;
use super::riff::{self, Hit, Riff};
use super::rng::GenRng;
#[cfg(test)]
use super::style::TRANCE;
use super::style::{
    BOOM_BAP, BREAKS, BassIdiom, Beat, DUB_BASS, DUB_RIMS, ELECTRO_KICKS, Form, GARAGE_BASS, GARAGE_BEATS, HALF_TIME,
    KickIdiom, KitRanges, Meter, ROCK, Style, TWO_STEP,
};
use super::{Melody, Rhythm, TrackId, ca, euclid};
use crate::NUM_PARTS;
use crate::engine::EngineKind;
use crate::params::ParamId;
use crate::seq::clock::STEP_TICKS;
use crate::seq::hash::{derive, tag};
use crate::seq::pattern::{ACCENT, NO_INTERVAL, Pattern, Step, StepDiv, TIE};

mod grooves;

/// Parts (0-based) of the roles (SPEC §13.8: drums on part 1, bass 2, pad 4).
pub const PART_DRUMS: u8 = 0;
pub const PART_BASS: u8 = 1;
pub const PART_LEAD: u8 = 2;
pub const PART_PAD: u8 = 3;
pub const PART_ARP: u8 = 4;
pub const PART_FX: u8 = 5;

/// Factory patch index (0-based) of the drum kit.
const DRUM_KIT: u8 = 32;

/// Factory patch 006 "Strings" (0-based).
const STRINGS: u8 = 5;

/// Drum notes (SPEC §13.4.1).
const KICK: u8 = 36;
const SNARE: u8 = 38;
const CLAP: u8 = 39;
const CLOSED_HAT: u8 = 42;
const OPEN_HAT: u8 = 46;
/// Perc, pitched (a note the drum map leaves to the perc instrument).
const PERC: u8 = 49;
/// The riser's patch (factory 008, "Noise Sweep").
const RISER: u8 = 7;

/// A whole bar in gate units (1/8 step), less a little so the next chord starts cleanly.
const BAR_GATE: u8 = 126;

/// Voice work per block (cycles, both cores together) a track may plan for (SPEC §13.1.2's rule). Measured on the
/// board (M7.10): 10–12 voices with wavetable pads and all effects took core 1 to 85–90 % and worst blocks over
/// 100 %, so this is set below the spec's 140,000.
pub const VOICE_BUDGET: u32 = 90_000;

/// The kit: every drum parameter (7 instruments × 6) and the kick's drive.
pub const KIT_PARAMS: usize = 43;

pub struct Composer {
    seed: u32,
    style: &'static Style,
    plan: Plan,
    bar: u32,
    bars: u32,
    /// What the composer knows of its patches (`learn`): voice cost and filter cutoff, per part.
    costs: [u32; 6],
    cutoffs: [f32; 6],
    perc: Rhythm,
    bpm: u32,
    swing: u16,
    /// The key's root as a pitch class (0 = C).
    key: u8,
    scale: Scale,
    /// The track's progression and the second one its breakdowns and grooves may take (`chord_at`); whether the
    /// main one stays on one chord (a pedal: no push to the dominant at a build's end).
    progs: [Prog; 2],
    pedal: bool,
    /// The key change (G3): semitones up from bar `lift_from` (the last drop) on; 0 = none.
    lift: u8,
    lift_from: u32,
    kick: Rhythm,
    /// The backbeat: its steps and its note (the clap, or the snare in the broken styles), and ghost snares.
    clap: Rhythm,
    backbeat: u8,
    ghosts: u64,
    /// The acid line (`BassIdiom::Acid`): per 16th, semitones above the chord root (`i8::MIN` = rest) and flags
    /// (bit 0 accent, bit 1 slide).
    acid: [(i8, u8); 16],
    hats: Rhythm,
    kit: [(ParamId, f32); KIT_PARAMS],
    bass_patch: u8,
    pad_patch: u8,
    lead_patch: u8,
    chaos: u8,
    /// Hats: which generator, and its state carried from bar to bar.
    hat_gen: HatGen,
    ca_row: u32,
    ca_rule: u8,
    logistic: Logistic,
    /// Bass walk (chaos > 40).
    pink: Pink,
    pink_rng: GenRng,
    /// The lead's generator and its 2-bar motif.
    lead_gen: LeadGen,
    lead: Motif,
    /// The chord kind by mood (SPEC §13.7); sections outside the drops may colour it (`chord_at`).
    chord_kind: ChordKind,
    /// The pad's last voicing (the next chord moves least from it).
    pad_prev: Option<([u8; 4], usize)>,
    arp_patch: u8,
    arp_rhythm: Rhythm,
    arp_mode: ArpMode,
    /// Endless mode: the next track's tempo, reached by 1 BPM a bar over this track's last bars.
    glide: Option<u32>,
    /// The font set's General MIDI program per part, from the style's lists (`None`: the patch's
    /// `factory_program`); SPEC §13.15.1.
    gm: [Option<u8>; NUM_PARTS],
    /// The bass idiom this track plays (`Style::bass`, or `Style::bass_alt` by its own stream).
    bass_idiom: BassIdiom,
    /// Ambient's soft beat (SPEC §13.15.5): its kick and hat velocities, when the track has it; free time (§13.15.4).
    soft: Option<(u8, u8)>,
    free: bool,
    /// Minimal's figures (arp, lead; SPEC §13.15.5): as each section starts, now, and where each is in its loop.
    fig_start: [Figure; 2],
    figures: [Figure; 2],
    fig_pos: [usize; 2],
    /// The ground bass in 8ths (else quarters).
    ground_8ths: bool,
    /// Eurodance's stab rhythm (16ths).
    stab: u64,
    /// Ambient's fragments: one every `frag_every` bars; the last one (steps, pentatonic steps from its first note,
    /// how many), which may come back on another chord.
    frag_every: u32,
    frag: Option<([u8; 5], [i8; 5], u8)>,
    /// The drift form's tied notes (SPEC §13.15.4): the drone's note, the pad's held chord (degree, kind, key), and
    /// whether the fragments (lead) and texture (arp) have a tied note sounding (free time).
    drone: Option<u8>,
    pad_held: Option<(i32, ChordKind, u8)>,
    tied: [bool; 2],
    /// The track's meter (SPEC §13.15.3): from the id, 4/4 unless asked for.
    meter: Meter,
    /// The song form (SPEC §13.15.4): the hook (one per song, 2 or 4 bars, `hook_bars`), whether verses play the main
    /// progression at half time (else the second one), the bridge's progression (away from home), the solo's
    /// generator.
    hook: Motif,
    hook_bars: u32,
    verse_half: bool,
    bridge: Prog,
    solo_gen: LeadGen,
    /// The process form's phase (SPEC §13.15.4): the lead's rotation against the arp's figure this bar, and every
    /// how many bars it moves on.
    phase_rot: u8,
    phase_every: u32,
    /// The beat this track plays (`Style::kick`, `kick_alt`, or metal's `Thrash` at 160 BPM or more).
    beat: KickIdiom,
    /// Metal's power chords on the riff's accents take the octave too.
    riff_octave: bool,
    /// The cut-up form's part 6 (SPEC §13.15.4): its program in the section playing, and whether it plays hits (else
    /// a one-shot at the section's start).
    fx_program: u8,
    fx_hits: bool,
    /// Jazz (SPEC §13.15.9): its own path (`jazz_bar`).
    jazz: Jazz,
}

/// A jazz track's choices (PLAN M9.5): the variant; the head's changes, voiced (`Chart`, made with the first bar:
/// the voicing search needs ~1.3 KB of stack, kept off `Composer::new`'s path); a 12-bar blues (else an AABA of 32
/// bars), in minor, a quartet (a horn or vibes leads; else the piano); bars of the track per chorus (×2 in the
/// waltz: a slot of the changes a bar) and per vamp (the turnaround of the intro and the tag); where swung "and"s
/// fall (‰ of a beat); the bass's last note.
#[derive(Clone, Copy, Debug)]
struct Jazz {
    variant: Variant,
    chart: Chart,
    blues: bool,
    minor: bool,
    quartet: bool,
    chorus: u32,
    vamp: u32,
    swing: u16,
    bass_prev: Option<u8>,
}

impl Jazz {
    const NONE: Jazz = Jazz {
        variant: Variant::Medium,
        chart: Chart::EMPTY,
        blues: false,
        minor: false,
        quartet: false,
        chorus: 32,
        vamp: 2,
        swing: 667,
        bass_prev: None,
    };
}

/// General MIDI drum notes the jazz beats use (the GS jazz and brush kits have them; the engines' kit maps them to
/// its instruments, `Instrument::of_note`).
const SIDE_STICK: u8 = 37;
/// The brush kit's swirl (an electric snare in the other kits).
const BRUSH_SWIRL: u8 = 40;
const PEDAL_HAT: u8 = 44;
const CRASH: u8 = 49;
const RIDE: u8 = 51;
const TOMS: [u8; 4] = [50, 48, 47, 45];

/// Eurodance's stab rhythms (16ths): the off-beats, and three syncopated ones.
const STABS: [u64; 4] = [
    1 << 2 | 1 << 6 | 1 << 10 | 1 << 14,
    1 | 1 << 3 | 1 << 6 | 1 << 10 | 1 << 12,
    1 << 2 | 1 << 5 | 1 << 8 | 1 << 10 | 1 << 14,
    1 | 1 << 6 | 1 << 8 | 1 << 14,
];

/// Dub techno's chord stabs (16ths, SPEC §13.15.10): one to three a bar, off the beat, for the delay to fill.
const DUB_STABS: [u64; 4] = [
    1 << 2 | 1 << 10,
    1 << 3 | 1 << 11,
    1 << 6 | 1 << 14,
    1 << 2 | 1 << 9 | 1 << 14,
];

/// UK garage's chopped organ stabs (16ths, SPEC §13.15.11): syncopated, around the 2-step.
const GARAGE_STABS: [u64; 4] = [
    1 << 3 | 1 << 6 | 1 << 11 | 1 << 14,
    1 << 2 | 1 << 5 | 1 << 10 | 1 << 13,
    1 << 3 | 1 << 7 | 1 << 10,
    1 | 1 << 3 | 1 << 6 | 1 << 10 | 1 << 13,
];

/// Lo-fi keys' comping (16ths, SPEC §13.15.12): (step, gate in steps) per hit; one rhythm a bar. The chord held, on 1
/// and an anticipation of 3's "and", or on 1, the "a" of 2 and the "and" of 4.
const LOFI_COMPS: [[(u8, u8); 3]; 3] = [
    [(0, 15), (16, 0), (16, 0)],
    [(0, 9), (10, 6), (16, 0)],
    [(0, 6), (7, 6), (14, 2)],
];

/// A rest with the tie flag: ends the track's tied notes there, starts nothing (`seq`).
const RELEASE: Step = Step {
    flags: TIE,
    ..Step::REST
};

/// A bar's harmony (`Composer::chord_at`): the chord's root degree and kind, the bass's degree (the root, or the
/// home chord's root under a pedal, or another chord tone) and the key (the track's, lifted for a last drop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarChord {
    pub degree: i32,
    pub kind: ChordKind,
    pub bass: i32,
    pub key: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArpMode {
    Up,
    Down,
    UpDown,
    Random,
}

/// The lead's melody generator (SPEC §13.9: by rng, weighted by chaos).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeadGen {
    Pink,
    LSystem,
    Henon,
    Orbit,
}

/// A phrase of up to 4 bars (64 steps; the lead's motifs use 2): hits, held steps (the note before goes on), degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Motif {
    hits: u64,
    holds: u64,
    melody: Melody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HatGen {
    Euclid,
    Ca,
    Logistic,
}

/// Jazz's humanising (PLAN M9.5, jazz only): a note's timing moved by up to ±2 units (±4 ticks).
fn human_time(r: &mut GenRng) -> i8 {
    r.below(5) as i8 - 2
}

/// A velocity moved by up to ±`by`.
fn human_velocity(r: &mut GenRng, v: u8, by: u8) -> u8 {
    (i32::from(v) + r.below(2 * u32::from(by) + 1) as i32 - i32::from(by)).clamp(1, 127) as u8
}

/// `lo..=hi` in 1/1000 steps, from `rng` (plain arithmetic: D-17).
fn draw(rng: &mut GenRng, (lo, hi): (f32, f32)) -> f32 {
    lo + (hi - lo) * rng.below(1001) as f32 / 1000.0
}

impl Composer {
    /// Plans the track (cheap): a whole song (SPEC §13.8).
    pub fn new(id: &TrackId) -> Composer {
        Self::build(id, false)
    }

    /// Just a 16-bar drop (the M7.3 loop; tests and `synth-host gen --loop`).
    pub fn loop16(id: &TrackId) -> Composer {
        Self::build(id, true)
    }

    /// The tempo a track will have (what `Composer::new(id).bpm()` gives), without building it: endless mode glides
    /// towards the next track's tempo, and on the board a second composer on core 0's stack overflowed it.
    pub fn tempo_of(id: &TrackId) -> u32 {
        Self::tempo(id, &mut GenRng::new(derive(id.seed, tag("plan"), 0)))
    }

    /// Tempo: from the energy within the range (the mood's, else the style's), ± up to 2 BPM (SPEC §13.8); the plan
    /// stream's first draw.
    fn tempo(id: &TrackId, plan: &mut GenRng) -> u32 {
        let (style, m) = (id.style.style(), &id.mood);
        let (lo, hi) = if style.form == Form::Jazz {
            Self::jazz_variant(id).1
        } else if m.tempo_min > 0 {
            (u32::from(m.tempo_min), u32::from(m.tempo_max.max(m.tempo_min)))
        } else {
            (u32::from(style.tempo.0), u32::from(style.tempo.1))
        };
        let bpm = (lo + (hi - lo) * u32::from(m.energy.min(100)) / 100 + plan.below(5)).saturating_sub(2);
        bpm.clamp(lo, hi)
    }

    /// A jazz track's variant (SPEC §13.15.9: medium swing 45 %, up-tempo 20 %, ballad 20 %, bossa 15 %;
    /// `derive(seed, tag("jazz"), 0)`) and its tempo range. A track id's tempo range that narrows the style's (60–200)
    /// keeps the variants that meet it and their range within it.
    fn jazz_variant(id: &TrackId) -> (Variant, (u32, u32)) {
        let (m, s) = (&id.mood, id.style.style());
        let asked = m.tempo_min > 0 && (m.tempo_min > s.tempo.0 || m.tempo_max < s.tempo.1);
        let range = if asked {
            (u32::from(m.tempo_min), u32::from(m.tempo_max.max(m.tempo_min)))
        } else {
            (0, u32::MAX)
        };
        let v = Variant::draw(&mut GenRng::new(derive(id.seed, tag("jazz"), 0)), range);
        let (lo, hi) = (v.tempo().0.max(range.0), v.tempo().1.min(range.1));
        (v, if lo <= hi { (lo, hi) } else { range })
    }

    /// A jazz track's choices and plan (SPEC §13.15.9), each on its own stream: the blues 35 % of swinging tracks,
    /// minor 70 % of dark ones, the quartet when the lead's program isn't the piano, the form (`arrange::jazz`).
    fn jazz_plan(id: &TrackId, scale: &Scale, gm: &[Option<u8>; NUM_PARTS], bpm: u32, loop16: bool) -> (Jazz, Plan) {
        let (variant, _) = Self::jazz_variant(id);
        let mut r = GenRng::new(derive(id.seed, tag("jazz"), 1));
        let blues = matches!(variant, Variant::Medium | Variant::Up) && r.chance(35);
        let minor = !blues && !scale.is_major() && r.chance(70);
        let quartet = gm.get(usize::from(PART_LEAD)).copied().flatten() != Some(0);
        let per: u32 = if id.meter == Meter::Three4 { 2 } else { 1 };
        let chorus = if blues { 12 } else { 32 } * per;
        let m = &id.mood;
        let plan = if loop16 {
            Plan::jazz(m.energy, m.density, &[(SectionKind::Solo, 16)])
        } else {
            let (sections, n) = super::arrange::jazz(
                &mut GenRng::new(derive(id.seed, tag("arrange"), 0)),
                chorus as u8,
                blues,
                variant == Variant::Ballad,
                quartet,
                per as u8,
            );
            Plan::jazz(m.energy, m.density, sections.get(..n).unwrap_or(&[]))
        };
        let jazz = Jazz {
            variant,
            chart: Chart::EMPTY,
            blues,
            minor,
            quartet,
            chorus,
            vamp: 2 * per,
            swing: variant.swing(bpm),
            bass_prev: None,
        };
        (jazz, plan)
    }

    fn build(id: &TrackId, loop16: bool) -> Composer {
        Self::build_styled(id, id.style.style(), loop16)
    }

    /// `build` with another style's table (tests try one feature at a time).
    fn build_styled(id: &TrackId, style: &'static Style, loop16: bool) -> Composer {
        let seed = id.seed;
        let mut plan = GenRng::new(derive(seed, tag("plan"), 0));
        let m = &id.mood;
        let bpm = Self::tempo(id, &mut plan);
        let swing = style.swing.0 + plan.below(u32::from(style.swing.1 - style.swing.0) + 1) as u16;
        let key = plan.below(12) as u8;
        // Harmony (SPEC §13.7): the scale by darkness (at least the style's), the progression from the scale's
        // family, the chord kind by darkness and energy.
        let darkness = m.darkness.max(style.min_darkness);
        let scale = if style.modes.is_empty() {
            harmony::scale_for(darkness, &mut plan)
        } else {
            // The style's modes, the brighter half below darkness 50 (SPEC §13.15.6).
            let half = (style.modes.len() / 2).max(1);
            let band = if darkness < 50 {
                &style.modes[..half]
            } else {
                &style.modes[half.min(style.modes.len() - 1)..]
            };
            *plan.pick(band).unwrap_or(&style.modes[0])
        };
        let progs: &[Prog] = match (scale.is_major(), style.major_progressions.is_empty()) {
            (false, _) => style.progressions,
            (true, true) => MAJOR_PROGRESSIONS,
            (true, false) => style.major_progressions,
        };
        let main = *plan.pick(progs).unwrap_or(&[0; 8]);
        // The second progression from its own stream (the plan's draws after this one are as before), never the
        // main one when there is a choice.
        let mut chords = GenRng::new(derive(seed, tag("chords"), 0));
        let alt = if progs.len() > 1 {
            let i = chords.below(progs.len() as u32 - 1) as usize;
            let main_i = progs.iter().position(|p| *p == main).unwrap_or(0);
            progs[if i >= main_i { i + 1 } else { i }]
        } else {
            main
        };
        // G3: now and then a generated progression instead (more often at high chaos).
        let generated = u32::from(style.generated) + u32::from(m.chaos.min(100)) / 4;
        let main = if chords.chance(generated) {
            harmony::generate(&mut chords, scale.is_major(), style.stay)
        } else {
            main
        };
        let alt = if chords.chance(generated) {
            harmony::generate(&mut chords, scale.is_major(), style.stay)
        } else {
            alt
        };
        let pedal = main.iter().all(|&d| d == main[0]);
        let chord_kind = if style.plain_chords {
            ChordKind::Triad
        } else if style.bass == BassIdiom::Riff {
            // Metal: power chords (SPEC §13.15.6).
            ChordKind::Power
        } else if style.extended {
            // Dub techno, garage, lo-fi (SPEC §13.15.10–12): a seventh or a ninth, on its own stream.
            if GenRng::new(derive(seed, tag("extended"), 0)).chance(50) {
                ChordKind::Ninth
            } else {
                ChordKind::Seventh
            }
        } else {
            ChordKind::for_mood(darkness, m.energy)
        };
        let mut drums = GenRng::new(derive(seed, tag("hats"), 0));
        let (h0, h1) = style.hat_hits;
        let hat_hits = h0 + drums.below(u32::from(h1 - h0) + 1) as u8;
        let mut hats = euclid::generate(hat_hits, 16, drums.below(4) as u8);
        if matches!(style.kick, KickIdiom::Pop | KickIdiom::DoubleKick) {
            // Straight 8ths (SPEC §13.15.5), whatever the rotation drawn.
            hats = euclid::generate(8, 16, 0);
        }
        match style.kick {
            // Dub techno: the off-beat 8ths only (SPEC §13.15.10).
            KickIdiom::Dub => hats.hits = 0x4444,
            // Lo-fi: 8ths with a 16th or two, from the downbeat (SPEC §13.15.12).
            KickIdiom::BoomBap => hats = euclid::generate(hat_hits, 16, 0),
            _ => {}
        }
        hats.accents = 0x4444; // the off-beat 8ths
        let mut kit_rng = GenRng::new(derive(seed, tag("kit"), 0));
        let mut kit = [(ParamId(0), 0.0); KIT_PARAMS];
        for (n, slot) in kit.iter_mut().enumerate().take(42) {
            let (i, k) = (n / 6, n % 6);
            *slot = (KitRanges::id(i, k), draw(&mut kit_rng, style.kit.params[i][k]));
        }
        kit[42] = (crate::params::ids::DRUM_KICK_DRIVE, draw(&mut kit_rng, style.kit.drive));
        let mut sounds = GenRng::new(derive(seed, tag("sound"), 0));
        let chaos = m.chaos.min(100);
        // Hats by chaos (SPEC §13.9): Euclidean (ordered), a cellular automaton, the logistic map (wild).
        let hat_gen = match chaos {
            _ if matches!(
                style.kick,
                KickIdiom::Pop | KickIdiom::DoubleKick | KickIdiom::Dub | KickIdiom::BoomBap
            ) =>
            {
                HatGen::Euclid
            }
            0..35 => HatGen::Euclid,
            35..70 => HatGen::Ca,
            _ => HatGen::Logistic,
        };
        let mut hat_rng = GenRng::new(derive(seed, tag("hatgen"), 0));
        let ca_rule = if chaos < 50 {
            *hat_rng.pick(&ca::ORDERED).unwrap_or(&90)
        } else {
            *hat_rng.pick(&ca::COMPLEX).unwrap_or(&110)
        };
        let ca_row = hat_rng.next_u32() & 0xFFFF;
        let logistic = Logistic::new(chaos, &mut hat_rng);
        // The lead's 2-bar motif.
        let mut lead_rng = GenRng::new(derive(seed, tag("lead"), 0));
        let weights: [u8; 4] = match chaos {
            0..35 => [4, 4, 0, 2],
            35..70 => [2, 3, 2, 3],
            _ => [0, 2, 4, 4],
        };
        let lead_gen = [LeadGen::Pink, LeadGen::LSystem, LeadGen::Henon, LeadGen::Orbit][lead_rng.weighted(&weights)];
        let lead = Self::motif(lead_gen, chaos, &mut lead_rng);
        // A club style's song (eurodance, PLAN M9.2): by chance, on its own stream, so its club tracks don't move.
        let form = if style.form == Form::Club
            && style.song > 0
            && GenRng::new(derive(seed, tag("form"), 0)).chance(u32::from(style.song))
        {
            Form::Song
        } else {
            style.form
        };
        let arrangement = if loop16 {
            Plan::loop16(m.energy, m.density)
        } else {
            Plan::new(
                m.energy,
                m.density,
                id.style,
                form,
                &mut GenRng::new(derive(seed, tag("arrange"), 0)),
            )
        };
        // G3: the last drop (the song form: the last chorus) lifted a semitone or a tone (tracks with two or more).
        let peak = if arrangement.form() == Form::Song {
            SectionKind::Chorus
        } else {
            SectionKind::Drop
        };
        let drops: (u32, u32) = (0..arrangement.bars()).fold((0, 0), |(n, last), b| {
            let at = arrangement.at(b);
            if at.kind == peak && at.pos == 0 {
                (n + 1, b)
            } else {
                (n, last)
            }
        });
        let (lift, lift_from) = if drops.0 >= 2 && chords.chance(u32::from(style.lift)) {
            (1 + chords.below(2) as u8, drops.1)
        } else {
            (0, u32::MAX)
        };
        // The beat (SPEC §13.14): the kick, the backbeat and ghost snares, by the style's idiom.
        let rhythm = |hits: u64| Rhythm {
            hits,
            accents: 0,
            len: 16,
        };
        let mut beat_rng = GenRng::new(derive(seed, tag("kick"), 0));
        let mut pick = |list: &[Beat]| {
            *beat_rng.pick(list).unwrap_or(&Beat {
                kick: 1,
                snare: 1 << 4 | 1 << 12,
                ghosts: 0,
            })
        };
        // A second beat (chiptune: four on the floor or rock), on its own stream.
        let kick_idiom = match style.kick_alt {
            Some(k) if GenRng::new(derive(seed, tag("kickalt"), 0)).chance(50) => k,
            _ => style.kick,
        };
        let (kick, clap, backbeat, ghosts) = match kick_idiom {
            KickIdiom::FourOnTheFloor => (euclid::generate(4, 16, 0), euclid::generate(2, 16, 4), CLAP, 0),
            KickIdiom::Electro => {
                let hits = *beat_rng.pick(&ELECTRO_KICKS).unwrap_or(&1);
                (rhythm(hits), euclid::generate(2, 16, 4), CLAP, 0)
            }
            KickIdiom::Dub => {
                // The rim on the backbeat role, sparse (SPEC §13.15.10), on its own stream.
                let rim = *GenRng::new(derive(seed, tag("rim"), 0))
                    .pick(&DUB_RIMS)
                    .unwrap_or(&DUB_RIMS[0]);
                (euclid::generate(4, 16, 0), rhythm(rim), SIDE_STICK, 0)
            }
            KickIdiom::TwoStep
            | KickIdiom::Garage
            | KickIdiom::BoomBap
            | KickIdiom::Breaks
            | KickIdiom::HalfTime
            | KickIdiom::Rock
            | KickIdiom::Pop
            | KickIdiom::DoubleKick
            | KickIdiom::Thrash
            | KickIdiom::Chopped => {
                // Metal's rock beat is for its intros and bridges; cutup chops a break (`bar_beat`).
                let b = pick(match kick_idiom {
                    KickIdiom::TwoStep => &TWO_STEP,
                    KickIdiom::Garage => &GARAGE_BEATS,
                    KickIdiom::BoomBap => &BOOM_BAP,
                    KickIdiom::Breaks | KickIdiom::Chopped => &BREAKS,
                    KickIdiom::Rock | KickIdiom::Pop | KickIdiom::DoubleKick | KickIdiom::Thrash => &ROCK,
                    _ => &HALF_TIME,
                });
                (rhythm(b.kick), rhythm(b.snare), SNARE, b.ghosts)
            }
            // Jazz's beats are its own path's (`jazz_bar`), the tables' theirs (`table_drums`).
            KickIdiom::None
            | KickIdiom::Soft
            | KickIdiom::Ride
            | KickIdiom::Brushes
            | KickIdiom::Bossa
            | KickIdiom::Table => (rhythm(0), rhythm(0), CLAP, 0),
        };
        // The new styles' choices (PLAN M9.1), each on its own stream: the old styles' draws don't move.
        let mut idiom = GenRng::new(derive(seed, tag("idiom"), 0));
        let bass_idiom = match style.bass_alt {
            Some(b) if idiom.chance(50) => b,
            _ => style.bass,
        };
        let soft = (style.kick == KickIdiom::Soft && idiom.chance(40))
            .then(|| (30 + idiom.below(21) as u8, 20 + idiom.below(21) as u8));
        let free = idiom.chance(u32::from(style.free));
        let mut fr = GenRng::new(derive(seed, tag("figure"), 0));
        let fig_start: [Figure; 2] = core::array::from_fn(|k| {
            let cell = *fr.pick(&CELLS).unwrap_or(&CELLS[0]);
            let mut f = Figure::new(cell, 2 + fr.below(3) as u8, 8 + fr.below(5) as u8);
            // The lead's figure starts a little later in its loop than its line (a fixed phase).
            if k == 1 {
                f.set_rotation(fr.below(4) as u8);
            }
            f
        });
        let ground_8ths = fr.chance(50);
        // Dub techno's and garage's stabs from their own lists (SPEC §13.15.10–11).
        let stabs: &[u64] = match style.kick {
            KickIdiom::Dub => &DUB_STABS,
            KickIdiom::Garage => &GARAGE_STABS,
            _ => &STABS,
        };
        let stab = *GenRng::new(derive(seed, tag("stabs"), 0))
            .pick(stabs)
            .unwrap_or(&STABS[0]);
        let frag_every = if GenRng::new(derive(seed, tag("fragment"), 0)).chance(50) {
            4
        } else {
            8
        };
        // The acid line: one 16-step pattern per track (a note on the downbeat, then ~2 in 3 steps), around the root.
        let acid = if style.bass == BassIdiom::Acid {
            let mut r = GenRng::new(derive(seed, tag("acid"), 0));
            core::array::from_fn(|i| {
                let hit = i == 0 || r.chance(65);
                let offset = *r.pick(&[0i8, 0, 0, 12, 12, 3, 7, 10, 15]).unwrap_or(&0);
                let flags = u8::from(r.chance(30)) | u8::from(r.chance(25)) << 1;
                if hit { (offset, flags) } else { (i8::MIN, 0) }
            })
        } else {
            [(i8::MIN, 0); 16]
        };
        // The song form's draws (PLAN M9.2), each on its own stream.
        let (hook, hook_bars) = Self::hook(seed);
        let mut song = GenRng::new(derive(seed, tag("song"), 0));
        let verse_half = song.chance(50);
        let solo_gen = if song.chance(50) {
            LeadGen::Orbit
        } else {
            LeadGen::Henon
        };
        let bridge = {
            let mut r = GenRng::new(derive(seed, tag("bridge"), 0));
            let p = harmony::generate(&mut r, scale.is_major(), style.stay);
            // Away from home: the same moves from the fourth or the sixth degree.
            let from = *r.pick(&[3i8, 5]).unwrap_or(&3);
            p.map(|d| (d + from).rem_euclid(7))
        };
        // Metal (PLAN M9.4): at 160 BPM or more the thrash beat.
        let beat = if kick_idiom == KickIdiom::DoubleKick && bpm >= 160 {
            KickIdiom::Thrash
        } else {
            kick_idiom
        };
        let riff_octave = GenRng::new(derive(seed, tag("riffoct"), 0)).chance(50);
        let (fx_program, fx_hits) = Self::fx_mode(seed, style, &arrangement, 0);
        let mut perc_rng = GenRng::new(derive(seed, tag("perc"), 0));
        let perc = euclid::generate(*perc_rng.pick(&[3u8, 5, 7]).unwrap_or(&5), 16, perc_rng.below(16) as u8);
        let gm = Self::gm_choice(seed, style);
        // Jazz (PLAN M9.5): its own plan and choices; the other styles keep theirs.
        let (jazz, arrangement) = if style.form == Form::Jazz {
            Self::jazz_plan(id, &scale, &gm, bpm, loop16)
        } else {
            (Jazz::NONE, arrangement)
        };
        Composer {
            seed,
            style,
            plan: arrangement,
            bar: 0,
            bars: arrangement.bars(),
            costs: [5_000, 13_100, 13_100, 13_100, 13_100, 13_100],
            cutoffs: [6_000.0; 6],
            perc,
            bpm,
            swing,
            key,
            scale,
            progs: [main, alt],
            pedal,
            lift,
            lift_from,
            kick,
            clap,
            backbeat,
            ghosts,
            acid,
            hats,
            kit,
            bass_patch: *sounds.pick(style.bass_patches).unwrap_or(&0),
            pad_patch: *sounds.pick(style.pad_patches).unwrap_or(&2),
            lead_patch: *sounds.pick(style.lead_patches).unwrap_or(&1),
            chaos,
            hat_gen,
            ca_row: if ca_row == 0 { 0x0101 } else { ca_row },
            ca_rule,
            logistic,
            pink: Pink::new(),
            pink_rng: GenRng::new(derive(seed, tag("bass"), 0)),
            lead_gen,
            lead,
            chord_kind,
            pad_prev: None,
            arp_patch: *sounds.pick(style.arp_patches).unwrap_or(&3),
            arp_rhythm: {
                let mut r = GenRng::new(derive(seed, tag("arp"), 0));
                if chaos < 50 {
                    euclid::generate(8 + r.below(5) as u8, 16, r.below(4) as u8)
                } else {
                    let row = r.next_u32() & 0xFFFF;
                    ca::rhythm(ca::step(row | 0x0101, 150, 16) | 0x0001, 16)
                }
            },
            arp_mode: [ArpMode::Up, ArpMode::Down, ArpMode::UpDown, ArpMode::Random]
                [GenRng::new(derive(seed, tag("arpmode"), 0)).below(4) as usize],
            glide: None,
            gm,
            bass_idiom,
            soft,
            free,
            fig_start,
            figures: fig_start,
            fig_pos: [0; 2],
            ground_8ths,
            stab,
            frag_every,
            frag: None,
            drone: None,
            pad_held: None,
            tied: [false; 2],
            meter: id.meter,
            hook,
            hook_bars,
            verse_half,
            bridge,
            solo_gen,
            phase_rot: 0,
            phase_every: 2,
            beat,
            riff_octave,
            fx_program,
            fx_hits,
            jazz,
        }
    }

    /// The cut-up form's part 6 in section `section` (SPEC §13.15.4): a drop plays hits, a groove does 60 % of the
    /// time (the fx list's first program, the orchestra hit), anything else a one-shot (one of the list's others);
    /// on its own stream (`derive(seed, tag("cutfx"), section)`).
    fn fx_mode(seed: u32, style: &Style, plan: &Plan, section: usize) -> (u8, bool) {
        let fx = style.gm.fx;
        let Some(&hit) = fx.first() else {
            return (0, false);
        };
        if plan.form() != Form::CutUp {
            return (hit, false);
        }
        let mut r = GenRng::new(derive(seed, tag("cutfx"), section as u32));
        let kind = plan.sections().get(section).map_or(SectionKind::Intro, |s| s.0);
        let hits = match kind {
            SectionKind::Drop => true,
            SectionKind::Groove => r.chance(60),
            _ => false,
        };
        if hits || fx.len() < 2 {
            (hit, hits)
        } else {
            (*r.pick(&fx[1..]).unwrap_or(&hit), false)
        }
    }

    /// The cut-up form's stop in bar `bar` (SPEC §13.15.4): the step from which nothing starts and everything is cut
    /// (0 the whole bar; 4, 8, 12 after beat 1, 2, 3), `None` outside a stop. A stop's second bar is cut whole.
    pub fn stop_step(&self, bar: u32) -> Option<u8> {
        let at = self.plan.at(bar);
        if self.plan.form() != Form::CutUp || at.kind != SectionKind::Stop {
            return None;
        }
        if at.pos > 0 {
            return Some(0);
        }
        let mut r = GenRng::new(derive(self.seed, tag("stop"), at.section as u32));
        Some(*r.pick(&[0u8, 4, 8, 12]).unwrap_or(&0))
    }

    /// The kick, the backbeat and the ghost snares of bar `bar` (SPEC §13.15.5): the track's, except metal's double
    /// kick (verses 8ths, choruses and solos every 1/16; snare on 2 and 4) and thrash beat (kick and snare
    /// alternating 8ths) in its fast sections (its rock beat elsewhere), and cutup's break cut into quarter-bar pieces
    /// re-ordered per bar (`derive(seed, tag("chop"), bar)`).
    fn bar_beat(&self, bar: u32, kind: SectionKind) -> (Rhythm, Rhythm, u64) {
        let rhythm = |hits: u64| Rhythm {
            hits,
            accents: 0,
            len: 16,
        };
        let fast = matches!(
            kind,
            SectionKind::Verse | SectionKind::PreChorus | SectionKind::Chorus | SectionKind::Solo
        );
        let eighths = 0x5555u64;
        match self.beat {
            KickIdiom::DoubleKick if fast => {
                let kick = if matches!(kind, SectionKind::Chorus | SectionKind::Solo) {
                    0xFFFF
                } else {
                    eighths
                };
                (rhythm(kick), rhythm(1 << 4 | 1 << 12), 0)
            }
            KickIdiom::Thrash if fast => (rhythm(0x1111), rhythm(0x1111 << 2), 0),
            KickIdiom::Chopped => {
                // A permutation of the 4 quarters (Fisher–Yates).
                let mut order = [0u32, 1, 2, 3];
                let mut r = GenRng::new(derive(self.seed, tag("chop"), bar));
                for i in (1..4).rev() {
                    order.swap(i, r.below(i as u32 + 1) as usize % 4);
                }
                let chop = |m: u64| {
                    order
                        .iter()
                        .enumerate()
                        .fold(0u64, |acc, (q, &from)| acc | (m >> (4 * from) & 0xF) << (4 * q))
                };
                (
                    rhythm(chop(self.kick.hits)),
                    rhythm(chop(self.clap.hits)),
                    chop(self.ghosts),
                )
            }
            _ => (self.kick, self.clap, self.ghosts),
        }
    }

    /// Big gated drums (pop80, metal, cutup): the backbeat at 115 and a room on the kit.
    fn big_drums(&self) -> bool {
        matches!(
            self.beat,
            KickIdiom::Pop | KickIdiom::DoubleKick | KickIdiom::Thrash | KickIdiom::Chopped
        )
    }

    /// Metal's riff in bar `bar` (SPEC §13.15.5): one riff per section kind (`derive(seed, tag("riff"), kind)`), in
    /// the mode of the bar's chord root so it stays in the key, varied on every 4th bar of a section.
    fn riff_at(&self, at: &super::arrange::At, degree: i32) -> Riff {
        let mode = riff::mode_at(&self.scale, degree);
        let base = Riff::generate(&mut GenRng::new(derive(self.seed, tag("riff"), at.kind as u32)), mode);
        base.for_bar(derive(self.seed, tag("riff"), 64 + at.section as u32), at.pos)
    }

    /// Chromatic approach notes (`Style::passing`, metal's lead): on a weak step before another note, now and then
    /// (30 %) the semitone below (or above) that note, where it is outside the scale.
    fn passing_notes(&self, steps: &mut [Step; 16], bar: u32, key: u8) {
        let mut r = GenRng::new(derive(self.seed, tag("passing"), bar));
        for i in 0..15 {
            let (now, next) = (steps[i], steps[i + 1]);
            if now.is_rest() || next.is_rest() || !riff::is_weak(i as u8, self.meter) || !r.chance(30) {
                continue;
            }
            let out = |n: u8| !self.scale.contains((n + 12 - key % 12) % 12);
            if let Some(n) = [next.note.saturating_sub(1), next.note.saturating_add(1).min(127)]
                .into_iter()
                .find(|&n| out(n))
            {
                steps[i].note = n;
            }
        }
    }

    /// The song's hook (SPEC §13.15.4): one 2- or 4-bar motif per song from `derive(seed, tag("hook"), 0)`, a pink
    /// (stepwise) line over 4–6 notes a bar, some held; a 4-bar hook repeats its first two bars' rhythm, with a new
    /// last bar.
    fn hook(seed: u32) -> (Motif, u32) {
        let mut r = GenRng::new(derive(seed, tag("hook"), 0));
        let bars: u32 = if r.chance(50) { 2 } else { 4 };
        let bar = |r: &mut GenRng| euclid::generate(4 + r.below(3) as u8, 16, r.below(8) as u8 * 2).hits | 1;
        let mut hits = bar(&mut r) | bar(&mut r) << 16;
        if bars == 4 {
            hits |= (hits & 0xFFFF) << 32 | bar(&mut r) << 48;
        }
        let melody = Pink::new().melody(4, 64, &mut r);
        // A held note: the steps after a hit up to the next one (at most 3), for 40 % of the hits.
        let mut holds = 0u64;
        for i in 0..(16 * bars) as usize {
            if hits & (1 << i) != 0 && r.chance(40) {
                for j in i + 1..(i + 4).min(16 * bars as usize) {
                    if hits & (1 << j) != 0 {
                        break;
                    }
                    holds |= 1 << j;
                }
            }
        }
        (Motif { hits, holds, melody }, bars)
    }

    /// 1/16 steps in a bar of this track (16, or 12 in 3/4 and 6/8).
    pub fn steps_per_bar(&self) -> u8 {
        self.meter.steps()
    }

    /// Ticks in a bar of this track (SPEC §13.15.3).
    pub fn bar_ticks(&self) -> u64 {
        u64::from(self.meter.steps()) * u64::from(crate::seq::clock::STEP_TICKS)
    }

    /// The track's meter.
    pub fn meter(&self) -> Meter {
        self.meter
    }

    /// The font set's program per part (SPEC §13.15.1): one from the style's list per role, each role on its own
    /// stream (`derive(seed, tag("gm"), part)`), so nothing else moves.
    fn gm_choice(seed: u32, style: &Style) -> [Option<u8>; NUM_PARTS] {
        let g = &style.gm;
        let mut out = [None; NUM_PARTS];
        for (part, list) in [
            (PART_DRUMS, g.kit),
            (PART_BASS, g.bass),
            (PART_LEAD, g.lead),
            (PART_PAD, g.pad),
            (PART_ARP, g.arp),
            (PART_FX, g.fx),
        ] {
            let mut r = GenRng::new(derive(seed, tag("gm"), u32::from(part)));
            out[usize::from(part)] = r.pick(list).map(|&p| p & 127);
        }
        out
    }

    /// The General MIDI program part `part` plays in the font set when it loads factory patch `index` (SPEC
    /// §13.15.1): the style's choice for the role, else the patch's `factory_program` (drums: the kit, 0 standard).
    /// The board's program changes, `Needs::from_composer` and the MIDI export all ask this.
    pub fn program(&self, part: u8, index: u8) -> u8 {
        // The cut-up form's part 6: a program per section (SPEC §13.15.4), for the bar written last.
        if part == PART_FX && self.plan.form() == Form::CutUp {
            return self.fx_program;
        }
        // Jazz's kit (SPEC §13.15.9): the GS jazz kit, the brush kit in a ballad (bank 128; a font without them
        // plays kit 0, `Font::preset`).
        if part == PART_DRUMS && self.plan.form() == Form::Jazz {
            return if self.jazz.variant == Variant::Ballad { 40 } else { 32 };
        }
        self.gm
            .get(usize::from(part))
            .copied()
            .flatten()
            .unwrap_or_else(|| crate::midi::smf::factory_program(index))
    }

    /// Whether the bar at `at` has a drum fill: every 8th bar; in the song form at the end of a verse or pre-chorus
    /// before a chorus (SPEC §13.15.4).
    fn fill_bar(&self, at: &super::arrange::At) -> bool {
        if self.plan.form() == Form::Song {
            at.pos + 1 == at.len
                && at.next == Some(SectionKind::Chorus)
                && matches!(at.kind, SectionKind::Verse | SectionKind::PreChorus)
        } else if self.plan.form() == Form::Blues {
            at.pos + 1 == at.len || at.pos % 12 == 11
        } else {
            at.pos % 8 == 7
        }
    }

    /// The SID set's patches (SPEC §13.16.3) for bass, lead, pad and arp: one from the style's list per role (its
    /// default when empty), each role on its own stream (`derive(seed, tag("sid"), role)`), so nothing else moves.
    pub fn sid_patches(&self) -> [u8; 4] {
        let sid = self.style.sid;
        core::array::from_fn(|role| {
            let mut r = GenRng::new(derive(self.seed, tag("sid"), role as u32));
            r.pick(sid.list(role)).copied().unwrap_or(0)
        })
    }

    /// Whether the track has no drums (beat `None` or `Soft`): the SID set then echoes the lead on voice B3.
    pub fn drumless(&self) -> bool {
        self.plan.drumless()
    }

    /// The lead's generator (for tests and display).
    pub fn lead_generator(&self) -> LeadGen {
        self.lead_gen
    }

    /// A 2-bar lead phrase. Pink and Hénon give degrees over a Euclidean (5–7 of 16 per bar; logistic above chaos
    /// 70) rhythm; L-systems and orbits bring their own rhythm.
    fn motif(lead_gen: LeadGen, chaos: u8, rng: &mut GenRng) -> Motif {
        let rhythm = |rng: &mut GenRng| -> u64 {
            let bar = |rng: &mut GenRng| {
                if chaos >= 70 {
                    Logistic::new(chaos, rng).rhythm(0.55, 16).hits
                } else {
                    euclid::generate(5 + rng.below(3) as u8, 16, rng.below(16) as u8).hits
                }
            };
            bar(rng) | bar(rng) << 16
        };
        match lead_gen {
            LeadGen::Pink => Motif {
                hits: rhythm(rng),
                holds: 0,
                melody: Pink::new().melody(4, 32, rng),
            },
            LeadGen::Henon => Motif {
                hits: rhythm(rng),
                holds: 0,
                melody: Henon::new(chaos, rng).melody(32),
            },
            LeadGen::LSystem => {
                let rules = rng.below(lsystem::RULES.len() as u32) as usize;
                let depth = 3 + rng.below(3) as u8;
                let step = if chaos > 60 { 2 } else { 1 };
                let p = lsystem::phrase(rules, depth, step, 5, 32);
                Motif {
                    hits: p.rhythm.hits,
                    holds: p.holds,
                    melody: p.melody,
                }
            }
            LeadGen::Orbit => {
                let mut o = if rng.chance(50) {
                    Orbit::mandelbrot(rng)
                } else {
                    Orbit::julia(rng)
                };
                let (r, m) = o.phrase(32);
                Motif {
                    hits: r.hits,
                    holds: 0,
                    melody: m,
                }
            }
        }
    }

    /// The hats for this bar.
    fn hats(&mut self) -> Rhythm {
        match self.hat_gen {
            HatGen::Euclid => self.hats,
            HatGen::Ca => {
                let r = ca::rhythm(self.ca_row, 16);
                self.ca_row = ca::step(self.ca_row, self.ca_rule, 16);
                if self.ca_row == 0 {
                    // Died out: start again from a single cell.
                    self.ca_row = 1 << 8;
                }
                r
            }
            HatGen::Logistic => self.logistic.rhythm(0.5, 16),
        }
    }

    pub fn bars(&self) -> u32 {
        self.bars
    }

    /// Tempo in BPM.
    pub fn bpm(&self) -> u32 {
        self.bpm
    }

    /// Tells the composer about its patches (the board and the host read them from the factory patches): each one's
    /// engine (for the CPU rule) and filter cutoff (where a build's sweep ends). Without it, the dearest cost and
    /// 6 kHz are assumed.
    pub fn learn(&mut self, info: impl Fn(u8) -> Option<(EngineKind, f32)>) {
        let patches = [
            DRUM_KIT,
            self.bass_patch,
            self.lead_patch,
            self.pad_patch,
            self.arp_patch,
            RISER,
        ];
        for (part, &patch) in patches.iter().enumerate() {
            if let Some((kind, cutoff)) = info(patch) {
                self.costs[part] = match kind {
                    EngineKind::Sub => 7_900,
                    EngineKind::Fm => 10_200,
                    EngineKind::Drum => 5_000,
                    EngineKind::Wavetable => 13_100,
                };
                self.cutoffs[part] = cutoff;
            }
        }
    }

    /// The parts' settings for a track, sent before it starts (not part of the event hash): voice limits per role,
    /// effect sends and volumes (the mix). The limits follow the CPU rule (SPEC §13.1.2): Σ voices × engine cost ≤
    /// `VOICE_BUDGET`, reducing arp, pad, lead, drums, bass (in that order, to a minimum each). The delay and the
    /// reverb's decay (global effects) are their defaults, but dub techno's (SPEC §13.15.10: free time, the dotted
    /// 8th, feedback 0.65, a 6 s reverb); set for every track so a dub track's never stays for the next.
    pub fn setup(&self) -> [(u8, ParamId, f32); 26] {
        use crate::params::ids;
        // (voices, minimum) per part 0–5 (drums: kick, clap and hats at least); the riser has one voice. With every
        // melodic patch a wavetable the minimums cost 88,400.
        // Dub techno, garage and lo-fi (SPEC §13.15.10–12) keep their chords whole (the stabs on the arp, lo-fi's keys
        // on the pad) and give up drums, pad or lead first: fewer drums sound at once, the bass and lead are mono.
        let (mut voices, order): ([(u32, u32); 6], &[usize]) = match self.beat {
            _ if self.style.table.is_some() => {
                // Fixed, as garage's (SPEC §13.15.13): `the_table_styles_fit_core_1_on_the_board`.
                (self.style.table.map_or([1; 6], |t| t.voices).map(|v| (v, v)), &[])
            }
            KickIdiom::Dub => ([(3, 3), (1, 1), (1, 1), (2, 1), (4, 3), (1, 1)], &[3, 2, 0, 1, 4]),
            // Garage at fixed limits, below the rule (PLAN M9.6): with all five parts playing it took
            // core 1 to 95–107 % on the board at 87,000–89,700 planned, because the rule's costs (drum 5,000) are
            // averages and garage's voices all sound at once (bench Run 15: ~7,000 a drum voice, 7,900 sub,
            // 10,500 FM, 13,300 wavetable). Three drums, three subtractive stab voices, and the pad gives way to
            // the stabs (`next_bar`), so at most 65,900 board cycles of voices sound (73,800 with the riser):
            // `garage_fits_core_1_on_the_board`.
            KickIdiom::Garage => ([(3, 3), (1, 1), (1, 1), (1, 1), (3, 3), (1, 1)], &[]),
            KickIdiom::BoomBap => ([(4, 3), (1, 1), (1, 1), (4, 3), (1, 1), (1, 1)], &[0, 3, 2, 1]),
            _ => (
                [(6, 3), (2, 1), (2, 1), (4, 2), (2, 1), (1, 1)],
                &[4, 3, 2, 0, 1, 3, 4, 2],
            ),
        };
        let total = |v: &[(u32, u32); 6]| v.iter().zip(self.costs).map(|(x, c)| x.0 * c).sum::<u32>();
        for &i in order {
            while total(&voices) > VOICE_BUDGET && voices[i].0 > voices[i].1 {
                voices[i].0 -= 1;
            }
        }
        let v = |p: u8| voices[usize::from(p)].0 as f32;
        // A table's own mix (SPEC §13.15.13), else the usual one.
        let mix = |p: u8, usual: f32| {
            let own = self.style.table.and_then(|t| t.mix.iter().find(|m| m.0 == p));
            // The strings (factory 006) are some 8 dB louder than the other pads.
            let loud = p == PART_PAD && self.style.table.is_some() && self.pad_patch == STRINGS;
            let level = own.map_or(usual, |m| m.1) * if loud { 0.4 } else { 1.0 };
            (p, ids::PART_VOLUME, level)
        };
        let default = |id: ParamId| crate::params::def(id).map_or(0.0, |d| d.default);
        // The delay (ms, feedback) and the reverb's decay: dub techno's, a table's, else the defaults.
        let space = if self.beat == KickIdiom::Dub {
            Some((self.dub_delay_ms(), 0.65, 6.0))
        } else {
            self.style
                .table
                .and_then(|t| t.space)
                .map(|(beats, feedback, decay)| (self.table_delay_ms(beats), feedback, decay))
        };
        let (time, feedback, decay) = space.unwrap_or((
            default(ids::DELAY_TIME),
            default(ids::DELAY_FEEDBACK),
            default(ids::REVERB_DECAY),
        ));
        let sync = if space.is_some() { 0.0 } else { default(ids::DELAY_SYNC) };
        [
            (PART_DRUMS, ids::PART_MAX_VOICES, v(PART_DRUMS)),
            (PART_BASS, ids::PART_MAX_VOICES, v(PART_BASS)),
            (PART_LEAD, ids::PART_MAX_VOICES, v(PART_LEAD)),
            (PART_PAD, ids::PART_MAX_VOICES, v(PART_PAD)),
            (PART_ARP, ids::PART_MAX_VOICES, v(PART_ARP)),
            (PART_FX, ids::PART_MAX_VOICES, v(PART_FX)),
            (PART_PAD, ids::PART_SEND_REVERB, 0.35),
            (PART_LEAD, ids::PART_SEND_DELAY, 0.25),
            (PART_ARP, ids::PART_SEND_DELAY, 0.2),
            (PART_FX, ids::PART_SEND_REVERB, 0.4),
            // The mix: drums and bass up front, pads and arps behind (the master limiter shouldn't have to work).
            mix(PART_DRUMS, 0.8),
            mix(PART_BASS, 0.7),
            mix(PART_LEAD, 0.5),
            mix(PART_PAD, 0.4),
            mix(PART_ARP, 0.4),
            mix(PART_FX, 0.45),
            // Expression full (ambient's fades and minimal's swells move it, SPEC §13.15.4).
            (PART_DRUMS, ids::PART_EXPRESSION, 1.0),
            (PART_BASS, ids::PART_EXPRESSION, 1.0),
            (PART_LEAD, ids::PART_EXPRESSION, 1.0),
            (PART_PAD, ids::PART_EXPRESSION, 1.0),
            (PART_ARP, ids::PART_EXPRESSION, 1.0),
            (PART_FX, ids::PART_EXPRESSION, 1.0),
            (PART_FX, ids::DELAY_SYNC, sync),
            (PART_FX, ids::DELAY_TIME, time),
            (PART_FX, ids::DELAY_FEEDBACK, feedback),
            (PART_FX, ids::REVERB_DECAY, decay),
        ]
    }

    /// Endless mode (SPEC §13.11.1): the next track's tempo. The last bars step by 1 BPM a bar, so the next track's
    /// bar 0 (which sets `bpm`) follows on without a jump.
    pub fn glide_to(&mut self, bpm: u32) {
        self.glide = Some(bpm);
    }

    /// Ends the track after `bars` bars, but not before the bar written next (`synth-host gen --bars`; the new
    /// track button: `end_after(0)` makes the next bar the next track's).
    pub fn end_after(&mut self, bars: u32) {
        self.bars = bars.max(self.bar).min(self.bars);
    }

    /// The bar `next_bar` writes next (0-based).
    pub fn bar(&self) -> u32 {
        self.bar
    }

    /// The next section button (SPEC §13.11.2): the bar written next starts the section after the one playing
    /// (the bar before it); after the last section the track ends.
    pub fn skip_section(&mut self) {
        let playing = self.bar.saturating_sub(1);
        let at = self.plan.at(playing);
        let next = playing - at.pos + at.len;
        if next >= self.bars {
            self.end_after(0);
        } else {
            self.bar = next.max(self.bar);
        }
    }

    /// The energy button (SPEC §13.11.2): the same sections, the energy curve scaled for a new mood energy.
    pub fn set_energy(&mut self, energy: u8) {
        self.plan = self.plan.with_energy(energy);
    }

    /// Whether the track's scale is in the major family.
    pub fn scale_is_major(&self) -> bool {
        self.scale.is_major()
    }

    /// The arrangement (sections, energy, roles).
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The drum kit: `SetParam`s for the drum part, sent once the kit patch is loaded (SPEC §13.4.3).
    pub fn kit(&self) -> &[(ParamId, f32); KIT_PARAMS] {
        &self.kit
    }

    /// The harmony of bar `bar` (SPEC §13.7). G2: each section starts its progression from the top; breakdowns
    /// (70 %) and grooves (40 %) take the second progression; a build's last bar is a sus4 on the fifth degree,
    /// resolving into the drop (not over a pedal); outside the drops a section may take a colour from the style's
    /// (breakdowns always, intros, grooves and outros half the time). G3, by the style's chances: intros, grooves and
    /// breakdowns may hold each chord two bars, or put the chord tone nearest home in the bass; a breakdown may move
    /// to the relative major (the major family's progressions from the third degree); a later 8-bar phrase may swap
    /// its 6th or 7th chord for one a third away; a build may hold the bass on the root; the last drop may be lifted.
    pub fn chord_at(&self, bar: u32) -> BarChord {
        if self.plan.form() == Form::Drift {
            return self.drift_chord(bar);
        }
        if self.plan.is_hold(bar) || self.plan.is_breath(bar) {
            // The drumless hand-over (SPEC §13.15.4): the home chord.
            return BarChord {
                degree: 0,
                kind: self.chord_kind.fit(&self.scale, 0),
                bass: 0,
                key: self.key,
            };
        }
        if self.plan.form() == Form::Process {
            return self.process_chord(bar);
        }
        if self.plan.form() == Form::Blues {
            return self.blues_chord(bar);
        }
        let (at, st) = (self.plan.at(bar), self.style);
        let song = self.plan.form() == Form::Song;
        let mut r = GenRng::new(derive(self.seed, tag("chords"), 1 + at.section as u32));
        let (alt_roll, colour_roll) = (r.below(100), r.below(100));
        let colour = *r.pick(st.colours).unwrap_or(&self.chord_kind);
        let (half_roll, rel_roll, pedal_roll, inv_roll) = (r.below(100), r.below(100), r.below(100), r.below(100));
        let calm = matches!(
            at.kind,
            SectionKind::Intro | SectionKind::Groove | SectionKind::Breakdown
        );
        // The song form (SPEC §13.15.4): verses and pre-choruses on the second progression, or the main one at half
        // time; choruses, solos, intro and outro on the main one; the bridge on its own.
        let verse = matches!(at.kind, SectionKind::Verse | SectionKind::PreChorus);
        let alt = match at.kind {
            SectionKind::Breakdown => alt_roll < 70,
            SectionKind::Groove => alt_roll < 40,
            _ if verse => !self.verse_half,
            _ => false,
        };
        let pos = if (calm && half_roll < u32::from(st.half_time)) || (verse && self.verse_half) {
            at.pos / 2
        } else {
            at.pos
        };
        let i = (pos % 8) as usize;
        let relative = at.kind == SectionKind::Breakdown
            && rel_roll < u32::from(st.relative)
            && !self.scale.is_major()
            && harmony::triad(&self.scale, 2) == [0, 4, 7];
        let mut degree = if relative {
            let majors = if st.major_progressions.is_empty() {
                MAJOR_PROGRESSIONS
            } else {
                st.major_progressions
            };
            let p = majors.get(r.below(majors.len() as u32) as usize).unwrap_or(&[0; 8]);
            (2 + i32::from(p[i])) % 7
        } else if at.kind == SectionKind::Bridge {
            i32::from(self.bridge[i])
        } else {
            i32::from(self.progs[usize::from(alt)][i])
        };
        // A later phrase (the 2nd, 4th, …) swaps one chord for the one a third up or down (two notes shared), never a
        // diminished one. Not in a song's choruses: the hook plays the same over the same chords in every one.
        let phrase = at.pos / 8;
        if phrase % 2 == 1 && !self.pedal && !(song && at.kind == SectionKind::Chorus) {
            let mut v = GenRng::new(derive(self.seed, tag("phrase"), at.section as u32 * 64 + phrase));
            let (swap, which, up) = (v.chance(u32::from(st.substitute)), 5 + v.below(2), v.chance(50));
            if swap && at.pos % 8 == which {
                let diminished = |d: i32| harmony::triad(&self.scale, d)[2] != 7;
                let (a, b) = if up { (2, 5) } else { (5, 2) };
                if let Some(d) = [(degree + a) % 7, (degree + b) % 7]
                    .into_iter()
                    .find(|&d| !diminished(d))
                {
                    degree = d;
                }
            }
        }
        let mut kind = match at.kind {
            SectionKind::Breakdown => colour,
            SectionKind::Intro | SectionKind::Groove | SectionKind::Outro if colour_roll < 50 => colour,
            SectionKind::Verse | SectionKind::PreChorus | SectionKind::Bridge if colour_roll < 50 => colour,
            _ => self.chord_kind,
        };
        // A build's last bar, and a pre-chorus's (SPEC §13.15.4): the fifth degree, sus4.
        if matches!(at.kind, SectionKind::Build | SectionKind::PreChorus) && at.pos + 1 == at.len && !self.pedal {
            (degree, kind) = (4, ChordKind::Sus4);
        }
        let kind = kind.fit(&self.scale, degree);
        let bass = if at.kind == SectionKind::Build && pedal_roll < u32::from(st.pedal_bass) {
            0
        } else if calm && inv_roll < u32::from(st.inversions) {
            // The root, third or fifth (those the chord has) nearest the home chord's root.
            let home = |k: i32| {
                let t = (degree + k) % 7;
                (t.min(7 - t), t)
            };
            kind.degrees()
                .iter()
                .filter(|k| [0, 2, 4].contains(*k))
                .map(|&k| home(k))
                .min()
                .map_or(degree, |(_, t)| t)
        } else {
            degree
        };
        let key = if self.lift > 0 && bar >= self.lift_from {
            (self.key + self.lift) % 12
        } else {
            self.key
        };
        BarChord {
            degree,
            kind,
            bass,
            key,
        }
    }

    /// The process form's harmony (SPEC §13.15.4): the chord cycle (the main progression, 2–4 chords) from the top in
    /// each section, a chord for 1 or 2 bars (per section), plain chords, the bass on the root.
    fn process_chord(&self, bar: u32) -> BarChord {
        let at = self.plan.at(bar);
        let hold = 1 + GenRng::new(derive(self.seed, tag("process"), at.section as u32)).below(2);
        let degree = i32::from(self.progs[0][(at.pos / hold % 8) as usize]);
        BarChord {
            degree,
            kind: self.chord_kind.fit(&self.scale, degree),
            bass: degree,
            key: self.key,
        }
    }

    /// The drift form's harmony (SPEC §13.15.4): a pedal for each section (mostly the tonic, else the fifth or the
    /// fourth), over it one chord or two swaying (the pedal's own and one a step or a third away, never diminished),
    /// each held 4 or 8 bars, in the style's colours (sus2, sus4, add9, triads); the outro on the home chord.
    fn drift_chord(&self, bar: u32) -> BarChord {
        let at = self.plan.at(bar);
        let mut r = GenRng::new(derive(self.seed, tag("drift"), at.section as u32));
        let pedal = *r.pick(&[0i32, 0, 0, 0, 4, 4, 3]).unwrap_or(&0);
        let every = if r.chance(50) { 4 } else { 8 };
        let diminished = |d: i32| harmony::triad(&self.scale, d)[2] != 7;
        // The other chord: from one of the style's progressions (degrees above the pedal), never diminished.
        let progs = if self.scale.is_major() && !self.style.major_progressions.is_empty() {
            self.style.major_progressions
        } else {
            self.style.progressions
        };
        let prog = *r.pick(progs).unwrap_or(&[0; 8]);
        let other = prog
            .iter()
            .map(|&k| (pedal + i32::from(k)).rem_euclid(7))
            .find(|&d| d != pedal && !diminished(d))
            .unwrap_or(pedal);
        let sway = r.chance(75);
        let colours = self.style.colours;
        let kinds = [0, 1].map(|_| *r.pick(colours).unwrap_or(&ChordKind::Triad));
        let k = if sway { (at.pos / every % 2) as usize } else { 0 };
        let (degree, pedal) = if at.kind == SectionKind::Outro {
            (0, 0)
        } else {
            ([pedal, other][k], pedal)
        };
        BarChord {
            degree,
            kind: kinds[k].fit(&self.scale, degree),
            bass: pedal,
            key: self.key,
        }
    }

    /// Writes the next bar into `out` and advances. `loads` gets, per part, a factory patch index to load before
    /// the bar plays (first bar only; then send `kit`). `false` once the track is over (nothing written).
    pub fn next_bar(&mut self, out: &mut Pattern, loads: &mut [Option<u8>; NUM_PARTS]) -> bool {
        use crate::params::ids;
        if self.bar >= self.bars {
            return false;
        }
        let bar = self.bar;
        let at = self.plan.at(bar);
        let plan = self.plan;
        let plays = |role| plan.plays(role, bar);
        // A table's drum lines are its own (`table_drums`); the roll and the impact stay.
        let table = self.style.table;
        let drums = |role| table.is_none() && plays(role);
        let pre_drop = at.next == Some(SectionKind::Drop) && at.pos + 1 == at.len;
        out.clear();
        out.steps_per_bar = self.meter.steps();
        out.beat_steps = self.meter.beat_steps();
        out.marker.seed = self.seed;
        out.marker.bar = bar;
        out.marker.section = at.kind as u8;
        out.marker.energy = self.plan.energy(bar) as u8;
        *loads = [None; NUM_PARTS];
        if bar == 0 {
            out.bpm_centi = self.bpm * 100;
            out.swing_permille = self.swing;
        }
        // Gliding to the next track's tempo: k bars before the end the tempo is k BPM from it.
        if let Some(to) = self.glide {
            let k = self.bars - bar;
            let d = to.abs_diff(self.bpm);
            if k < d || (bar == 0 && k <= d) {
                let t = if to > self.bpm { to - k } else { to + k };
                out.bpm_centi = t * 100;
            }
        }
        if bar == 0 {
            for (part, patch) in [
                (PART_DRUMS, DRUM_KIT),
                (PART_BASS, self.bass_patch),
                (PART_LEAD, self.lead_patch),
                (PART_PAD, self.pad_patch),
                (PART_ARP, self.arp_patch),
                (PART_FX, RISER),
            ] {
                loads[usize::from(part)] = Some(patch);
            }
        }
        if self.plan.form() == Form::Drift {
            self.drift_bar(out, bar);
            self.bar += 1;
            return true;
        }
        if self.plan.form() == Form::Jazz {
            // The tag's breath (SPEC §13.15.9): nothing starts; the next track loads here.
            if !self.plan.is_breath(bar) {
                self.jazz_bar(out, bar);
            }
            self.bar += 1;
            return true;
        }
        let drumless = self.plan.drumless();
        // The drumless hand-over's breath (SPEC §13.15.4): nothing starts; the next track loads here.
        if self.plan.is_breath(bar) {
            self.bar += 1;
            return true;
        }
        // Minimal's figures start again with each section (SPEC §13.15.4: growing by addition). In the process form a
        // cycle, a phase and a thin start from the grown figures; a phase as long as its rotations fit in it.
        if at.pos == 0 {
            self.figures = self.fig_start;
            self.fig_pos = [0; 2];
            if self.plan.form() == Form::Process
                && matches!(at.kind, SectionKind::Cycle | SectionKind::Phase | SectionKind::Thin)
            {
                for f in &mut self.figures {
                    while f.grow() {}
                }
            }
            if at.kind == SectionKind::Phase {
                // Every rotation, then at least 2 bars back in phase: len × every ≤ section − every.
                let fit = (at.len.saturating_sub(2) / 2).clamp(2, 12) as u8;
                let f = &mut self.figures[0];
                while f.len() > fit && f.shrink() {}
                let len = u32::from(f.len());
                self.phase_every = if len * 4 + 4 <= at.len { 4 } else { 2 };
            }
        }
        // A new lead motif in every section (SPEC §13.8: motifs per section); a solo's from the chaotic generators.
        if at.pos == 0 && bar > 0 {
            let mut r = GenRng::new(derive(self.seed, tag("lead"), at.section as u32 * 16));
            self.lead = if at.kind == SectionKind::Solo {
                Self::motif(self.solo_gen, self.chaos.max(70), &mut r)
            } else {
                Self::motif(self.lead_gen, self.chaos, &mut r)
            };
        }
        let BarChord {
            degree,
            kind: chord_kind,
            bass,
            key,
        } = self.chord_at(bar);
        // The cut-up form's part 6: a program per section (SPEC §13.15.4), changed where a section starts (not a stop).
        if self.plan.form() == Form::CutUp && at.pos == 0 && bar > 0 && at.kind != SectionKind::Stop {
            let (program, hits) = Self::fx_mode(self.seed, self.style, &self.plan, at.section);
            if program != self.fx_program {
                loads[usize::from(PART_FX)] = Some(RISER);
            }
            (self.fx_program, self.fx_hits) = (program, hits);
        }
        let (kick, clap, ghosts) = self.bar_beat(bar, at.kind);
        // Drums.
        let drum = |r: &Rhythm, note: u8, velocity: u8, accent: bool| -> [Step; 16] {
            core::array::from_fn(|i| {
                if !r.hit(i as u8) {
                    return Step::REST;
                }
                let flags = if accent && r.accents & (1 << i) != 0 { ACCENT } else { 0 };
                Step {
                    flags,
                    ..Step::note(note, velocity, 2)
                }
            })
        };
        if drums(Role::Kick) {
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &drum(&kick, KICK, 115, false));
        }
        if pre_drop && !drumless {
            // The snare roll into a drop: 16ths rising 60 → 127, the last 4 doubled (SPEC §13.8).
            let roll: [Step; 16] = core::array::from_fn(|i| Step {
                flags: if i >= 12 { 1 } else { 0 },
                ..Step::note(SNARE, (60 + 67 * i / 15) as u8, 1)
            });
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &roll);
        } else if drums(Role::Clap) {
            // Pop's big snare (SPEC §13.15.5), metal's and cutup's.
            // Dub techno's rim, quiet.
            let velocity = if self.big_drums() {
                115
            } else if self.beat == KickIdiom::Dub {
                72
            } else {
                100
            };
            let mut clap = drum(&clap, self.backbeat, velocity, false);
            // Ghost snares, quiet, where the backbeat rests.
            for (i, st) in clap.iter_mut().enumerate() {
                if ghosts & (1 << i) != 0 && st.is_rest() {
                    *st = Step::note(SNARE, 45, 1);
                }
            }
            // Every 8th bar a fill: snare on the last 4 steps (electro: down the toms). The song form: at the end of a
            // verse or pre-chorus before a chorus (SPEC §13.15.4).
            if self.fill_bar(&at) && self.beat != KickIdiom::Dub {
                for (k, st) in clap[12..].iter_mut().enumerate() {
                    *st = if self.style.tom_fills {
                        Step::note([50, 47, 45, 43][k], (90 + 10 * k) as u8, 1)
                    } else {
                        Step::note(SNARE, (80 + 15 * k) as u8, 1)
                    };
                }
            }
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &clap);
        }
        if drums(Role::ClosedHat) {
            let mut hats = self.hats();
            hats.accents = 0x4444; // the off-beat 8ths
            // Dub techno's hats muted (SPEC §13.15.10).
            let velocity = if self.beat == KickIdiom::Dub { 45 } else { 70 };
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &drum(&hats, CLOSED_HAT, velocity, true));
        }
        // Open hat on the off-beats; and, on a drop's first beat, the impact.
        let impact = at.kind == SectionKind::Drop && at.pos == 0 && bar > 0 && !drumless;
        // Metal: the open hat as the crash on a section's first beat (SPEC §13.15.5).
        let crash = matches!(self.beat, KickIdiom::DoubleKick | KickIdiom::Thrash) && at.pos == 0 && plays(Role::Kick);
        let impact = impact || crash;
        if drums(Role::OpenHat) || impact {
            let mut oh = [Step::REST; 16];
            if drums(Role::OpenHat) {
                for st in oh.iter_mut().skip(2).step_by(4) {
                    *st = Step::note(OPEN_HAT, 75, 2);
                }
            }
            if impact {
                oh[0] = Step::note(OPEN_HAT, 127, 8);
            }
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &oh);
        }
        if drums(Role::Perc) {
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &drum(&self.perc, PERC, 85, false));
        }
        if let Some(t) = table.filter(|_| !drumless) {
            self.table_drums(out, bar, &at, t, pre_drop);
        }
        // Drum reverb: up in breakdowns, a splash on a drop's impact, else dry (a lane: no note needed).
        let (rv_from, rv_to) = match at.kind {
            SectionKind::Breakdown => (0.3, 0.3),
            _ if impact => (0.45, 0.08),
            // Pop's gated snare: a big room (the font's CC 91 on channel 10); metal's and cutup's too.
            _ if self.big_drums() => (0.3, 0.3),
            // Dub techno's rim in a room.
            _ if self.beat == KickIdiom::Dub => (0.2, 0.2),
            _ => (0.08, 0.08),
        };
        if !drumless {
            self.lane(out, PART_DRUMS, ids::PART_SEND_REVERB, rv_from, rv_to);
        }
        // Metal: the lead's and the rhythm guitar's filters driven from the start (the engines set's drive lock,
        // SPEC §13.15.6; a font ignores it).
        if bar == 0 && self.bass_idiom == BassIdiom::Riff {
            for part in [PART_LEAD, PART_ARP] {
                self.lane(out, part, ids::FILTER_DRIVE, 0.6, 0.6);
            }
        }
        // Bass on the chord root, in A1–G♯2 (33–44), by the style's idiom.
        if plays(Role::Bass) {
            let bass_root = 33 + (key + 3) % 12;
            // Above chaos 40 a pink walk moves the notes off the beat-adjacent steps (−2…+2 scale degrees).
            let walk = self.chaos > 40;
            let mut bass_steps = [Step::REST; 16];
            for (i, st) in bass_steps.iter_mut().enumerate() {
                let note = match self.bass_idiom {
                    BassIdiom::OffBeatRoot if i % 4 == 2 => Some((100, 3)),
                    BassIdiom::Rolling16ths if !kick.hit(i as u8) => Some((if i % 4 == 2 { 105 } else { 85 }, 1)),
                    BassIdiom::Octaves if i % 2 == 0 => Some((if i % 4 == 0 { 105 } else { 90 }, 1)),
                    BassIdiom::Sub if i == 0 => Some((105, 72)),
                    BassIdiom::Sub if i == 10 => Some((95, 40)),
                    BassIdiom::Syncopated if i == 14 => Some((90, 2)),
                    BassIdiom::Syncopated if kick.hit(i as u8) => Some((105, 2)),
                    BassIdiom::Wobble if i == 0 || i == 8 => Some((105, 60)),
                    // Pop's pulse: 8ths on the root (the last one an octave up, below).
                    BassIdiom::Pulse8 if i % 2 == 0 => Some((if i % 8 == 0 { 105 } else { 92 }, 3)),
                    // Chiptune: every 16th, the root and its octave in turn.
                    BassIdiom::PwOctaves => Some((if i % 4 == 0 { 105 } else { 88 }, 1)),
                    _ => None,
                };
                if let Some((velocity, gate)) = note {
                    let off = if walk && i % 8 >= 4 {
                        i32::from(self.pink.melody(2, 1, &mut self.pink_rng).degrees[0])
                    } else {
                        0
                    };
                    let n = harmony::degree_to_note(&self.scale, bass_root, bass + off);
                    let n = if n > 47 { n - 12 } else { n };
                    // Electro's octaves: the off-beat 8ths an octave up; the pulse's last 8th.
                    let up = (self.bass_idiom == BassIdiom::Octaves && i % 4 == 2)
                        || (self.bass_idiom == BassIdiom::Pulse8 && i == 14)
                        || (self.bass_idiom == BassIdiom::PwOctaves && i % 2 == 1);
                    *st = Step::note(if up { n + 12 } else { n }, velocity, gate);
                }
            }
            // The acid line: the track's pattern on this bar's chord root; accents louder, slides held into the next
            // note (the patch glides when notes overlap); the cutoff opens through the section.
            if self.bass_idiom == BassIdiom::Ground {
                bass_steps = self.ground(bar, bass, bass_root);
            }
            // Metal: the riff's roots an octave under the guitar (SPEC §13.15.5).
            if self.bass_idiom == BassIdiom::Riff {
                let (pcs, _) = harmony::chord_pitch_classes(&self.scale, key, degree, chord_kind);
                let r = self.riff_at(&at, degree);
                let guitar = self.riff_steps(&r, 40 + (pcs[0] + 8) % 12);
                for ((st, &n), g) in bass_steps
                    .iter_mut()
                    .zip(r.bass(40 + (pcs[0] + 8) % 12).iter())
                    .zip(guitar)
                {
                    *st = if n == crate::seq::pattern::NO_NOTE {
                        Step::REST
                    } else {
                        Step::note(n, g.velocity.saturating_sub(10), g.gate)
                    };
                }
            }
            if matches!(self.bass_idiom, BassIdiom::DubSub | BassIdiom::Bounce | BassIdiom::Boom) {
                bass_steps = self.groove_bass(bar, bass, bass_root, kick.hits);
            }
            if let Some(t) = table {
                bass_steps = self.table_bass(bar, &at, t, bass, key);
            }
            if self.bass_idiom == BassIdiom::Acid {
                let root = harmony::degree_to_note(&self.scale, bass_root, bass);
                let root = i16::from(if root > 47 { root - 12 } else { root });
                for (st, &(offset, flags)) in bass_steps.iter_mut().zip(self.acid.iter()) {
                    *st = if offset == i8::MIN {
                        Step::REST
                    } else {
                        let n = (root + i16::from(offset)).clamp(24, 84) as u8;
                        Step::note(
                            n,
                            if flags & 1 != 0 { 120 } else { 80 },
                            if flags & 2 != 0 { 10 } else { 4 },
                        )
                    };
                }
                let open = |p: u32| 200.0 + 2_300.0 * p as f32 / at.len.max(1) as f32;
                self.lane(out, PART_BASS, ids::FILTER_CUTOFF, open(at.pos), open(at.pos + 1));
            }
            out.add_track(PART_BASS, StepDiv::Sixteenth, &bass_steps);
            // The wobble: the bass patch's LFO at a beat division for this bar (quarters, 8ths, 8th triplets, 16ths).
            if self.bass_idiom == BassIdiom::Wobble {
                let per_beat = 1 + GenRng::new(derive(self.seed, tag("wobble"), bar)).below(4);
                let hz = (self.bpm * per_beat) as f32 / 60.0;
                self.lane(out, PART_BASS, ids::LFO1_RATE, hz, hz);
            }
        }
        // Lead: the section's 2-bar motif; every 4th bar its last steps are varied (4 + chaos/10 of them).
        let (pcs, n) = harmony::chord_pitch_classes(&self.scale, key, degree, chord_kind);
        let song = self.plan.form() == Form::Song;
        let table_lead = table.and_then(|t| self.table_lead(bar, &at, t, (degree, chord_kind, key)));
        if let Some(lead) = table_lead {
            if plays(Role::Lead) {
                out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
            }
        } else if plays(Role::Lead) && self.style.figures {
            // Minimal: figure 2 in 8ths, an octave over the arp's (SPEC §13.15.6); in a phase, the arp's own figure,
            // rotated (SPEC §13.15.4).
            let lead = if at.kind == SectionKind::Phase {
                self.phase_steps(&pcs[..n], &at)
            } else {
                self.figure_steps(1, &pcs[..n], &at, 67, 2, (85, 72), 12)
            };
            out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
        } else if plays(Role::Lead) && song && matches!(at.kind, SectionKind::Verse | SectionKind::PreChorus) {
            let mut lead = self.verse_steps(&at, (degree, chord_kind, key));
            if self.style.passing {
                self.passing_notes(&mut lead, bar, key);
            }
            out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
        } else if plays(Role::Lead) && song && at.kind == SectionKind::Chorus {
            let mut lead = self.hook_steps(bar, &at, (degree, chord_kind, key));
            if self.style.passing {
                self.passing_notes(&mut lead, bar, key);
            }
            out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
        } else if plays(Role::Lead) {
            let half = (bar % 2) as usize;
            let mut motif = self.lead;
            // A solo: the chaotic generators, wild (SPEC §13.15.4).
            let (lead_gen, chaos) = if at.kind == SectionKind::Solo {
                (self.solo_gen, self.chaos.max(70))
            } else {
                (self.lead_gen, self.chaos)
            };
            if bar % 4 == 3 {
                let mut v = GenRng::new(derive(self.seed, tag("lead"), bar));
                let n = (4 + usize::from(chaos) / 10).min(16);
                let fresh = Self::motif(lead_gen, chaos, &mut v);
                for i in half * 16 + 16 - n..half * 16 + 16 {
                    let bit = 1u64 << i;
                    motif.hits = (motif.hits & !bit) | (fresh.hits & bit);
                    motif.holds = (motif.holds & !bit) | (fresh.holds & bit);
                    motif.melody.degrees[i] = fresh.melody.degrees[i];
                }
            }
            let mut lead = self.phrase_steps(&motif, half * 16, (degree, chord_kind, key), chaos, 95, (60, 84));
            if self.style.passing {
                self.passing_notes(&mut lead, bar, key);
            }
            out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
        }
        // Pad: the voiced chord, the whole bar (in the bars the style's chance gives it).
        let mut pad_rng = GenRng::new(derive(self.seed, tag("pad"), bar));
        let (voicing, vn) = harmony::voice(&pcs[..n], self.pad_prev.as_ref().map(|(p, k)| &p[..*k]));
        // A breakdown always keeps its pad (with no kick or bass it would be empty; a sparse-pad style like electro
        // left silent bars there). The chance is drawn first, as before, so the other styles are unchanged.
        // A song's verse thins the pad (half the bars at most, SPEC §13.15.4).
        let pad_chance = if at.kind == SectionKind::Verse {
            self.style.pad_chance.min(50)
        } else {
            self.style.pad_chance
        };
        // Garage's pad gives way to its stabs (the board's CPU, PLAN M9.6): the stabs carry the chord.
        // So does a table's with stabs.
        let stabs_play = (self.beat == KickIdiom::Garage || table.is_some_and(|t| !self.groove(t).stabs.is_empty()))
            && plays(Role::Arp);
        if plays(Role::Pad)
            && (pad_rng.chance(u32::from(pad_chance)) || at.kind == SectionKind::Breakdown)
            && !stabs_play
        {
            // The chord as the lowest note plus intervals, voiced with the least movement from the last chord.
            let mut chord = [NO_INTERVAL; 4];
            for (c, &v) in chord.iter_mut().zip(&voicing[..vn]) {
                *c = (v - voicing[0]) as i8;
            }
            out.chords[0] = chord;
            let mut pad = [Step::REST; 16];
            pad[0] = Step {
                chord: 1,
                ..Step::note(voicing[0], 80, BAR_GATE)
            };
            if let Some(comp) = table.and_then(|t| self.table_comp(&at, t, voicing[0])) {
                pad = comp;
            } else if self.style.chord_arp {
                // Chiptune's `ChordArp`: the chord on every 8th (the SID set arpeggiates each at 50 Hz), the beats louder.
                for (i, st) in pad.iter_mut().enumerate().step_by(2) {
                    *st = Step {
                        chord: 1,
                        ..Step::note(voicing[0], if self.meter.is_strong(i) { 84 } else { 70 }, 14)
                    };
                }
            } else if self.beat == KickIdiom::BoomBap {
                // Lo-fi's keys (SPEC §13.15.12): one comping rhythm a bar, the chord held to the next hit.
                let comp = *GenRng::new(derive(self.seed, tag("keys"), bar))
                    .pick(&LOFI_COMPS)
                    .unwrap_or(&LOFI_COMPS[0]);
                pad[0] = Step::REST;
                for (step, gate) in comp {
                    if let Some(st) = pad.get_mut(usize::from(step)) {
                        *st = Step {
                            chord: 1,
                            ..Step::note(
                                voicing[0],
                                if step == 0 { 78 } else { 68 },
                                (gate * 8).saturating_sub(2),
                            )
                        };
                    }
                }
            } else if self.style.figures && !self.plan.is_hold(bar) {
                // Minimal's string pulse: the chord on every 8th, the beats accented.
                for (i, st) in pad.iter_mut().enumerate().step_by(2) {
                    *st = Step {
                        chord: 1,
                        flags: if self.meter.is_strong(i) { ACCENT } else { 0 },
                        ..Step::note(voicing[0], 62, 12)
                    };
                }
            }
            out.add_track(PART_PAD, StepDiv::Sixteenth, &pad);
            self.pad_prev = Some((voicing, vn));
        }
        // Arp: the chord's tones an octave above the pad voicing, up/down/up-down/random, on its rhythm.
        if let Some(t) = table {
            if plays(Role::Arp) {
                self.table_arp(out, bar, &at, t, &pcs[..n], &voicing[..vn], (degree, chord_kind, key));
            }
        } else if plays(Role::Arp) && self.bass_idiom == BassIdiom::Riff {
            // Metal: the rhythm guitar's riff on the bar's chord root, E2–D♯3 (SPEC §13.15.5).
            let r = self.riff_at(&at, degree);
            let steps = self.riff_steps(&r, 40 + (pcs[0] + 8) % 12);
            out.chords[3] = if self.riff_octave {
                [0, 7, 12, NO_INTERVAL]
            } else {
                [0, 7, NO_INTERVAL, NO_INTERVAL]
            };
            out.add_track(PART_ARP, StepDiv::Sixteenth, &steps);
        } else if plays(Role::Arp) && self.style.figures {
            // Minimal: figure 1 in 16ths.
            let arp = self.figure_steps(0, &pcs[..n], &at, 55, 1, (82, 66), 6);
            out.add_track(PART_ARP, StepDiv::Sixteenth, &arp);
        } else if plays(Role::Arp) && self.style.stabs {
            // Eurodance: the chord an octave over the pad's voicing, stabbed on the track's rhythm.
            let mut chord = [NO_INTERVAL; 4];
            for (c, &v) in chord.iter_mut().zip(&voicing[..vn]) {
                *c = (v - voicing[0]) as i8;
            }
            out.chords[1] = chord;
            // Dub techno's stabs short (the delay makes them long), garage's chopped.
            let (velocity, gate) = match self.beat {
                KickIdiom::Dub => (92, 2),
                KickIdiom::Garage => (100, 2),
                _ => (95, 3),
            };
            let stabs: [Step; 16] = core::array::from_fn(|i| {
                if self.stab & (1 << i) == 0 {
                    return Step::REST;
                }
                Step {
                    chord: 2,
                    ..Step::note((voicing[0] + 12).min(96), velocity, gate)
                }
            });
            out.add_track(PART_ARP, StepDiv::Sixteenth, &stabs);
        } else if plays(Role::Arp) {
            let tones = vn.max(1);
            let sweep_fill = self.style.chord_arp && self.fill_bar(&at);
            let mut arp_rng = GenRng::new(derive(self.seed, tag("arp"), bar));
            let mut k = 0;
            let arp: [Step; 16] = core::array::from_fn(|i| {
                if !self.arp_rhythm.hit(i as u8) {
                    return Step::REST;
                }
                let idx = match self.arp_mode {
                    ArpMode::Up => k % tones,
                    ArpMode::Down => tones - 1 - k % tones,
                    ArpMode::UpDown => {
                        let p = k % (2 * tones - 1).max(1);
                        if p < tones { p } else { 2 * tones - 2 - p }
                    }
                    ArpMode::Random => arp_rng.below(tones as u32) as usize,
                };
                k += 1;
                // Chiptune: through a fill bar the arp climbs an octave (a semitone or two per beat).
                let sweep = if sweep_fill { (i as u8 * 12) / 16 } else { 0 };
                let note = (voicing[idx.min(vn - 1)] + 12 + sweep).min(96);
                Step::note(note, 80, 2)
            });
            out.add_track(PART_ARP, StepDiv::Sixteenth, &arp);
        }
        // Builds: the pad's and lead's filters open from 300 Hz to the patch's cutoff over the section (a quadratic
        // curve, linear within each bar: plain arithmetic, D-17); the bar after a build sets them back exactly.
        if self.style.swells {
            self.swell(out, bar);
        } else if at.kind == SectionKind::Build {
            let len = at.len as f32;
            let curve = |p: f32, cut: f32| 300.0 + (cut - 300.0) * (p / len) * (p / len);
            for part in [PART_PAD, PART_LEAD] {
                let cut = self.cutoffs[usize::from(part)];
                let (a, b) = (curve(at.pos as f32, cut), curve((at.pos + 1) as f32, cut));
                self.lane(out, part, ids::FILTER_CUTOFF, a, b);
            }
            // The riser: a long noise sweep over the build's last 2 bars, 200 Hz → 2 kHz → 12 kHz.
            if at.pos + 2 == at.len {
                let mut fx = [Step::REST; 16];
                fx[0] = Step::note(48 + self.key, 90, 255);
                out.add_track(PART_FX, StepDiv::Sixteenth, &fx);
                self.lane(out, PART_FX, ids::FILTER_CUTOFF, 200.0, 2_000.0);
            } else if at.pos + 1 == at.len {
                self.lane(out, PART_FX, ids::FILTER_CUTOFF, 2_000.0, 12_000.0);
            }
        } else if at.pos == 0 && bar > 0 && self.plan.at(bar - 1).kind == SectionKind::Build {
            for part in [PART_PAD, PART_LEAD] {
                let cut = self.cutoffs[usize::from(part)];
                self.lane(out, part, ids::FILTER_CUTOFF, cut, cut);
            }
        }
        if self.plan.form() == Form::CutUp {
            self.cut_up_bar(out, bar, &at, kick.hits, (degree, chord_kind, key));
        }
        match self.beat {
            KickIdiom::Dub => self.dub_bar(out, bar),
            KickIdiom::BoomBap => self.lofi_bar(out, bar, &at),
            _ => {}
        }
        if let Some(t) = table {
            self.table_end(out, bar, &at, t);
        }
        // 3/4 and 6/8 (SPEC §13.15.3): bars of 12 steps; what the parts wrote past them never plays.
        let spb = usize::from(self.meter.steps()).min(16);
        let used = usize::from(out.n_tracks);
        for t in out.tracks.iter_mut().take(used) {
            if usize::from(t.len) > spb {
                t.len = spb as u8;
                for st in t.steps.iter_mut().take(16).skip(spb) {
                    *st = Step::REST;
                }
            }
        }
        self.bar += 1;
        true
    }

    /// The rhythm guitar's steps for riff `r` on `root` (a MIDI note): muted notes and power chords (`Pattern::chords`
    /// slot 4). The riff's gates (SPEC §13.15.5: muted 1–2, accents 4–8) read as 3/8 of a step for a muted note and
    /// half a step for an accent, so a muted note lasts 3–6 gate units (under a 16th) and a power chord 2–4 steps, cut
    /// before the next note.
    fn riff_steps(&self, r: &Riff, root: u8) -> [Step; 16] {
        let spb = usize::from(self.meter.steps()).min(16);
        core::array::from_fn(|i| {
            let s = r.steps[i];
            let note = root.saturating_add(s.interval).min(127);
            let next = (i + 1..spb).find(|&j| r.steps[j].hit != Hit::Rest).unwrap_or(spb);
            let room = (next.saturating_sub(i) * 8).saturating_sub(1).clamp(1, 255) as u8;
            match s.hit {
                Hit::Rest => Step::REST,
                Hit::Mute => Step::note(note, s.velocity, (s.gate * 3).min(room)),
                Hit::Accent => Step {
                    chord: 4,
                    ..Step::note(note, s.velocity, (s.gate * 4).min(room))
                },
            }
        })
    }

    /// The cut-up form's own parts of bar `bar` (SPEC §13.15.4), after the others are written: part 6's hits (1–4
    /// power chords or triads on the bar's root, mostly on the kick's steps) or its one-shot at a section's start,
    /// after a stutter of the other parts (the last beat repeats its first 8th, with ratchets) in some grooves and
    /// drops; and the stop: from
    /// its step nothing starts and every note ends there. Nothing on part 6 in the outro (the hand-over).
    fn cut_up_bar(
        &self,
        out: &mut Pattern,
        bar: u32,
        at: &super::arrange::At,
        kick: u64,
        (degree, kind, key): (i32, ChordKind, u8),
    ) {
        // The stutter: the parts written so far (part 6's hits stay as drawn).
        let stutter = matches!(at.kind, SectionKind::Groove | SectionKind::Drop)
            && GenRng::new(derive(self.seed, tag("stutter"), bar)).chance(30);
        if stutter {
            for t in out.tracks.iter_mut().take(usize::from(out.n_tracks)) {
                for (k, ratchet) in [(14usize, 1u8), (15, 2)] {
                    let first = t.steps[k - 2];
                    t.steps[k] = if first.is_rest() {
                        Step::REST
                    } else {
                        Step {
                            flags: (first.flags & !crate::seq::pattern::RATCHET_MASK) | ratchet,
                            ..first
                        }
                    };
                }
            }
        }
        let (pcs, _) = harmony::chord_pitch_classes(&self.scale, key, degree, kind);
        let root = pcs[0];
        let mut fx = [Step::REST; 16];
        if at.kind != SectionKind::Outro {
            if self.fx_hits && at.kind != SectionKind::Intro {
                let mut r = GenRng::new(derive(self.seed, tag("hits"), bar));
                out.chords[2] = if r.chance(60) {
                    [0, 7, 12, NO_INTERVAL]
                } else {
                    let t = harmony::triad(&self.scale, degree);
                    [t[0], t[1], t[2], NO_INTERVAL]
                };
                let kicks: [u8; 16] = core::array::from_fn(|i| i as u8);
                let on_kick = |i: &u8| kick & (1 << i) != 0;
                let n_kicks = kicks.iter().filter(|i| on_kick(i)).count() as u32;
                for _ in 0..1 + r.below(4) {
                    let step = if n_kicks > 0 && r.chance(70) {
                        let k = r.below(n_kicks);
                        kicks
                            .iter()
                            .filter(|i| on_kick(i))
                            .nth(k as usize)
                            .copied()
                            .unwrap_or(0)
                    } else {
                        2 * r.below(8) as u8
                    };
                    if let Some(st) = fx.get_mut(usize::from(step)) {
                        *st = Step {
                            chord: 3,
                            ..Step::note(48 + root, 112, 6)
                        };
                    }
                }
            } else if !self.fx_hits && at.pos == 0 && at.kind != SectionKind::Stop {
                // A voice sings the root; an effect plays where it sounds best, middle C.
                let note = if self.fx_program < 86 { 60 + root } else { 60 };
                fx[0] = Step::note(note, 100, BAR_GATE);
            }
        }
        if fx.iter().any(|s| !s.is_rest()) {
            out.add_track(PART_FX, StepDiv::Sixteenth, &fx);
        }
        let used = usize::from(out.n_tracks);
        if let Some(stop) = self.stop_step(bar) {
            let stop = usize::from(stop);
            for t in out.tracks.iter_mut().take(used) {
                for (i, st) in t.steps.iter_mut().enumerate().take(16) {
                    if i >= stop {
                        *st = Step::REST;
                    } else if !st.is_rest() {
                        st.gate = st.gate.min(((stop - i) * 8 - 1) as u8);
                        st.flags &= !TIE;
                    }
                }
            }
        }
    }

    /// One bar of a phrase (`motif`'s steps `base..base + 16`) on the bar's chord (degree, kind, key), as the lead
    /// plays it: strong steps on chord tones (SPEC §13.7), above chaos 60 the weak ones on the pentatonic, held steps
    /// lengthening the note before, the notes folded into `lo..=hi`.
    fn phrase_steps(
        &self,
        motif: &Motif,
        base: usize,
        (degree, chord_kind, key): (i32, ChordKind, u8),
        chaos: u8,
        velocity: u8,
        (lo, hi): (u8, u8),
    ) -> [Step; 16] {
        let lead_base = 60 + key;
        core::array::from_fn(|i| {
            let k = base + i;
            if k >= 64 || motif.hits & (1 << k) == 0 {
                return Step::REST;
            }
            let d = motif.melody.degrees.get(k).copied().unwrap_or(Melody::REST);
            let d = if d == Melody::REST { 0 } else { i32::from(d) };
            // Strong steps (the beats) land on chord tones (SPEC §13.7).
            let strong = self.meter.is_strong(i);
            let d = harmony::quantise(d, chord_kind, strong);
            let mut n = harmony::degree_to_note(&self.scale, lead_base, degree + d);
            // Wild leads: off the beat, the nearest note of the pentatonic (that is also in the scale).
            if (chaos > 60 || self.style.pentatonic) && !strong {
                let pent = self.scale.pentatonic();
                let ok = |x: u8| {
                    let pc = (x + 12 - key % 12) % 12;
                    pent.contains(pc) && self.scale.contains(pc)
                };
                if let Some(m) = [0i16, -1, 1, -2, 2]
                    .iter()
                    .map(|o| (i16::from(n) + o) as u8)
                    .find(|&x| ok(x))
                {
                    n = m;
                }
            }
            while n > hi {
                n -= 12;
            }
            while n < lo {
                n += 12;
            }
            // Held steps after the note lengthen it (a step is 8 gate units).
            let held = (k + 1..base + 16)
                .take_while(|&j| j < 64 && motif.holds & (1 << j) != 0)
                .count() as u8;
            Step::note(n, velocity, 3 + 8 * held)
        })
    }

    /// A verse's (or pre-chorus's) lead, the singer's part (SPEC §13.15.4): a 4-bar call and answer. Bars 1–2 the
    /// call (the same in every verse: pink steps, 4–6 notes a bar, a breath at its end), bars 3–4 the call with its
    /// last 4–8 steps new (per phrase) and a breath again; short notes, within a tenth.
    fn verse_steps(&self, at: &super::arrange::At, chord: (i32, ChordKind, u8)) -> [Step; 16] {
        let pre = u32::from(at.kind == SectionKind::PreChorus);
        let line = |r: &mut GenRng| {
            let mut bar = || euclid::generate(4 + r.below(3) as u8, 16, r.below(16) as u8).hits;
            let hits = bar() | bar() << 16;
            Motif {
                hits,
                holds: 0,
                melody: Pink::new().melody(3, 32, r),
            }
        };
        let mut m = line(&mut GenRng::new(derive(self.seed, tag("verse"), pre)));
        // The call's breath: its last 4 steps.
        m.hits &= !(0xF << 28);
        if at.pos % 4 >= 2 {
            let mut v = GenRng::new(derive(self.seed, tag("answer"), pre * 64 + at.pos / 4));
            let n = 4 + v.below(5) as usize;
            let fresh = line(&mut v);
            for i in 32 - n..32 {
                let bit = 1u64 << i;
                m.hits = (m.hits & !bit) | (fresh.hits & bit);
                m.melody.degrees[i] = fresh.melody.degrees[i];
            }
            m.hits &= !(0x3 << 30);
        }
        let lo = 60 + chord.2 % 12;
        self.phrase_steps(&m, (at.pos % 2) as usize * 16, chord, 0, 92, (lo, lo + 16))
    }

    /// A chorus bar of the hook (SPEC §13.15.4): the song's one hook on this bar's chord, the same in every chorus;
    /// the last bar of each 8 varies its last steps.
    fn hook_steps(&self, bar: u32, at: &super::arrange::At, chord: (i32, ChordKind, u8)) -> [Step; 16] {
        let base = (at.pos % self.hook_bars.max(1)) as usize * 16;
        let mut m = self.hook;
        if at.pos % 8 == 7 {
            let mut v = GenRng::new(derive(self.seed, tag("hook"), 1 + bar));
            let n = 4 + v.below(5) as usize;
            let fresh = Self::motif(LeadGen::Pink, self.chaos, &mut v);
            for j in 16 - n..16 {
                let (k, bit) = (base + j, 1u64 << (base + j));
                m.hits = (m.hits & !bit) | (fresh.hits >> j & 1) << k;
                m.holds &= !bit;
                m.melody.degrees[k] = fresh.melody.degrees[j];
            }
        }
        self.phrase_steps(&m, base, chord, 0, 100, (60, 84))
    }

    /// A phase bar's lead (SPEC §13.15.4): the arp's figure, an octave up, rotated one note further every
    /// `phase_every` bars until it is back in phase (rotation 0) for the section's last bars.
    fn phase_steps(&mut self, pcs: &[u8], at: &super::arrange::At) -> [Step; 16] {
        let f = self.figures[0];
        let len = u32::from(f.len().max(1));
        let k = at.pos / self.phase_every.max(1);
        let rot = if k < len { k as usize } else { 0 };
        self.phase_rot = rot as u8;
        let pos0 = self.fig_pos[0];
        let spb = usize::from(self.meter.steps());
        let mut out = [Step::REST; 16];
        for (i, st) in out.iter_mut().enumerate().take(spb) {
            let note = voice_tone(pcs, f.tone(pos0 + i + rot), 67);
            let velocity = if self.meter.is_strong(i) { 85 } else { 72 };
            *st = Step::note(note.min(100), velocity, 6);
        }
        out
    }

    /// Minimal's ground bass (SPEC §13.15.5): quarters or 8ths from this bar's bass degree stepwise towards the
    /// next bar's (a neighbour figure when they are the same), in A1–G♯2 as the other idioms.
    fn ground(&self, bar: u32, bass: i32, bass_root: u8) -> [Step; 16] {
        let next = if bar + 1 < self.bars {
            self.chord_at(bar + 1).bass
        } else {
            0
        };
        let d = match (next - bass).rem_euclid(7) {
            x if x > 3 => x - 7,
            x => x,
        };
        // Quarters (6/8: dotted quarters) or 8ths, over the bar's steps (SPEC §13.15.3).
        let spb = i32::from(self.meter.steps());
        let n: i32 = if self.ground_8ths {
            spb / 2
        } else {
            spb / i32::from(self.meter.beat_steps())
        };
        let every = (spb / n.max(1)) as usize;
        let mut out = [Step::REST; 16];
        for k in 0..n {
            let off = if d == 0 {
                [0, 1, 0, -1][(k * 4 / n) as usize]
            } else {
                (2 * d * k + n * d.signum()) / (2 * n)
            };
            let mut note = harmony::degree_to_note(&self.scale, bass_root, bass + off);
            while note > 47 {
                note -= 12;
            }
            while note < 28 {
                note += 12;
            }
            let velocity = if k == 0 { 100 } else { 84 };
            if let Some(st) = out.get_mut(k as usize * every) {
                *st = Step::note(note, velocity, (every * 8 - 2) as u8);
            }
        }
        out
    }

    /// One bar of minimal's figure `k` (0 arp, 1 lead; SPEC §13.15.5) on the chord `pcs`, a note every `every`
    /// 16ths from `low` up: each time the figure has gone round once it grows by a note (addition), or, in
    /// breakdowns and outros, loses one (subtraction).
    #[allow(clippy::too_many_arguments)]
    fn figure_steps(
        &mut self,
        k: usize,
        pcs: &[u8],
        at: &super::arrange::At,
        low: u8,
        every: usize,
        (strong, weak): (u8, u8),
        gate: u8,
    ) -> [Step; 16] {
        // The process form (SPEC §13.15.4): an add grows the figures, a thin shrinks them, the rest keep them.
        let (grow, shrink) = if self.plan.form() == Form::Process {
            (at.kind == SectionKind::Add, at.kind == SectionKind::Thin)
        } else {
            let thin = matches!(at.kind, SectionKind::Breakdown | SectionKind::Outro);
            (!thin, thin)
        };
        let (meter, spb) = (self.meter, usize::from(self.meter.steps()));
        let mut out = [Step::REST; 16];
        for (i, st) in out.iter_mut().enumerate().take(spb).step_by(every.max(1)) {
            let (f, pos) = (&mut self.figures[k], &mut self.fig_pos[k]);
            let note = voice_tone(pcs, f.tone(*pos), low);
            *st = Step::note(note.min(100), if meter.is_strong(i) { strong } else { weak }, gate);
            *pos += 1;
            if *pos >= usize::from(f.len()) {
                *pos = 0;
                if shrink {
                    f.shrink();
                } else if grow {
                    f.grow();
                }
            }
        }
        out
    }

    /// Minimal's swell (SPEC §13.15.4): the melodic parts' expression 0.6 → 1.0 (mid-section) → 0.7 over each
    /// section, and the timpani (part 6) on the section's root at its peak.
    fn swell(&self, out: &mut Pattern, bar: u32) {
        use crate::params::ids;
        let at = self.plan.at(bar);
        // A section ending in the drumless hand-over's breath swells over the bars before it.
        let last = bar - at.pos + at.len - 1;
        let len = at.len.saturating_sub(u32::from(self.plan.is_breath(last))).max(1);
        // The peak on the middle bar's start (an odd length: the bar before the middle).
        let half = (len / 2).max(1);
        let v = |p: u32| {
            if p <= half {
                0.6 + 0.4 * p as f32 / half as f32
            } else {
                1.0 - 0.3 * (p - half) as f32 / (len - half).max(1) as f32
            }
        };
        for part in [PART_BASS, PART_LEAD, PART_PAD, PART_ARP] {
            self.lane(out, part, ids::PART_EXPRESSION, v(at.pos), v(at.pos + 1));
        }
        if at.len >= 8 && at.pos == at.len / 2 && !self.plan.is_hold(bar) {
            let mut fx = [Step::REST; 16];
            fx[0] = Step::note(41 + (self.key + 7) % 12, 100, 24);
            out.add_track(PART_FX, StepDiv::Sixteenth, &fx);
        }
    }

    /// A bar of the drift form (SPEC §13.15.4, ambient). Tracks in a fixed order (their ties hold across bars):
    /// the drone (part 2), the fragments (3), the pad's held chord (4), the texture (5), then a chord tone on the
    /// pad each bar, the fx, and the soft beat. Layers fade in and out by expression lanes; the sends are locked at
    /// bar 0; the outro's last bar is the breath (every tie released, nothing starts).
    fn drift_bar(&mut self, out: &mut Pattern, bar: u32) {
        use crate::params::ids;
        let plan = self.plan;
        let at = plan.at(bar);
        let breath = plan.is_breath(bar);
        let layer = |k: usize| if breath { None } else { plan.layer(k, bar) };
        let BarChord {
            degree,
            kind,
            bass,
            key,
        } = self.chord_at(bar);
        let scale = self.scale;
        let free = self.free;
        let mut rng = GenRng::new(derive(self.seed, tag("drift"), 1000 + bar));
        // Free time: off the grid by up to ±254 ticks (never on it).
        let offset = |rng: &mut GenRng| -> i8 {
            if !free {
                return 0;
            }
            match rng.below(255) as i32 - 127 {
                0 => 1,
                o => o as i8,
            }
        };
        let (pcs, n) = harmony::chord_pitch_classes(&scale, key, degree, kind);
        let (voicing, vn) = harmony::voice(&pcs[..n], self.pad_prev.as_ref().map(|(p, k)| &p[..*k]));
        // The drone: the pedal tied, a new note only when it changes.
        let mut drone = [Step::REST; 16];
        if layer(0).is_some() {
            let root = 45 + (key + 3) % 12;
            let mut note = harmony::degree_to_note(&scale, root, bass);
            while note > 57 {
                note -= 12;
            }
            if self.drone != Some(note) {
                drone[0] = Step {
                    flags: TIE,
                    ..Step::note(note, 72, 255)
                };
                self.drone = Some(note);
            }
        } else if self.drone.take().is_some() || bar == 0 || breath {
            drone[0] = RELEASE;
        }
        // The fragments: 2–5 notes of the mode's pentatonic every 4 or 8 bars, starting on the pentatonic note
        // nearest the chord's root; a fragment may come back on a later chord (40 %).
        let mut lead = [Step::REST; 16];
        if layer(3).is_some() && bar.is_multiple_of(self.frag_every) {
            let frag = match self.frag {
                Some(f) if rng.chance(40) => f,
                _ => {
                    let n = 2 + rng.below(4) as usize;
                    let first = 2 * rng.below(3) as usize;
                    let spacing = (2 + rng.below(3) as usize).min((15 - first) / (n - 1).max(1)).max(1);
                    let mut steps = [0u8; 5];
                    let mut rel = [0i8; 5];
                    for i in 0..n {
                        steps[i] = (first + i * spacing) as u8;
                        if i > 0 {
                            rel[i] = rel[i - 1] + *rng.pick(&[-2i8, -1, 1, 1, 2]).unwrap_or(&1);
                        }
                    }
                    (steps, rel, n as u8)
                }
            };
            self.frag = Some(frag);
            let pent = scale.pentatonic();
            let root = harmony::degree_to_note(&scale, 60 + key, degree);
            let p0 = (0..10)
                .min_by_key(|&i| harmony::degree_to_note(&pent, 60 + key, i).abs_diff(root))
                .unwrap_or(0);
            let (steps, rel, n) = frag;
            for i in 0..usize::from(n).min(5) {
                let mut note = harmony::degree_to_note(&pent, 60 + key, p0 + i32::from(rel[i]));
                while note > 88 {
                    note -= 12;
                }
                while note < 60 {
                    note += 12;
                }
                let velocity = 58 + rng.below(20) as u8;
                if let Some(st) = lead.get_mut(usize::from(steps[i])) {
                    *st = if free {
                        Step {
                            flags: TIE,
                            offset: offset(&mut rng),
                            ..Step::note(note, velocity, 255)
                        }
                    } else {
                        Step::note(note, velocity, 40)
                    };
                }
            }
            self.tied[0] = free;
        } else if (layer(3).is_none() && self.tied[0]) || bar == 0 || breath {
            lead[0] = RELEASE;
            self.tied[0] = false;
        }
        // The pad's chord, held (tied) while it stays.
        let mut pad = [Step::REST; 16];
        if layer(1).is_some() {
            let ident = (degree, kind, key);
            if self.pad_held != Some(ident) {
                let mut chord = [NO_INTERVAL; 4];
                for (c, &v) in chord.iter_mut().zip(&voicing[..vn]) {
                    *c = (v - voicing[0]) as i8;
                }
                out.chords[0] = chord;
                pad[0] = Step {
                    chord: 1,
                    flags: TIE,
                    ..Step::note(voicing[0], 64, 255)
                };
                self.pad_held = Some(ident);
                self.pad_prev = Some((voicing, vn));
            }
        } else if self.pad_held.take().is_some() || bar == 0 || breath {
            pad[0] = RELEASE;
        }
        // The texture: 2–4 of the chord's tones an octave over the pad, on 8ths here and there.
        let mut tex = [Step::REST; 16];
        if layer(2).is_some() {
            let hits = 2 + rng.below(3);
            for _ in 0..hits {
                let i = 2 * rng.below(8) as usize;
                let tone = voicing[rng.below(vn.max(1) as u32) as usize % vn.max(1)];
                let velocity = 45 + rng.below(21) as u8;
                if let Some(st) = tex.get_mut(i) {
                    *st = if free {
                        Step {
                            flags: TIE,
                            offset: offset(&mut rng),
                            ..Step::note((tone + 12).min(96), velocity, 255)
                        }
                    } else {
                        Step::note((tone + 12).min(96), velocity, 24)
                    };
                }
            }
            self.tied[1] = free;
        } else if (self.tied[1] && layer(2).is_none()) || bar == 0 || breath {
            tex[0] = RELEASE;
            self.tied[1] = false;
        }
        out.add_track(PART_BASS, StepDiv::Sixteenth, &drone);
        out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
        out.add_track(PART_PAD, StepDiv::Sixteenth, &pad);
        out.add_track(PART_ARP, StepDiv::Sixteenth, &tex);
        // A chord tone on the pad each bar (rising through the voicing an octave up): the held chord breathes.
        if layer(1).is_some() && vn > 0 {
            let mut tone = [Step::REST; 16];
            let note = (voicing[bar as usize % vn] + 12).min(96);
            tone[0] = Step {
                offset: offset(&mut rng).max(0),
                ..Step::note(note, 44 + rng.below(12) as u8, BAR_GATE)
            };
            out.add_track(PART_PAD, StepDiv::Sixteenth, &tone);
        }
        // The fx: now and then a long sound at a float's start (seashore, breath, a reverse cymbal; a bird, rarely).
        if at.kind == SectionKind::Float
            && at.pos == 0
            && GenRng::new(derive(self.seed, tag("driftfx"), at.section as u32)).chance(50)
        {
            let mut fx = [Step::REST; 16];
            fx[0] = Step::note(60 + key, 50, 255);
            out.add_track(PART_FX, StepDiv::Sixteenth, &fx);
        }
        // The soft beat, in floats only: a kick on 1 and 8th hats, quiet.
        if let Some((kv, hv)) = self.soft
            && at.kind == SectionKind::Float
            && !breath
        {
            let mut kick = [Step::REST; 16];
            kick[0] = Step::note(KICK, kv, 2);
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &kick);
            let hats: [Step; 16] = core::array::from_fn(|i| {
                if i % 2 == 0 {
                    Step::note(CLOSED_HAT, hv, 1)
                } else {
                    Step::REST
                }
            });
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &hats);
        }
        // The space, locked at bar 0: reverb 0.6–0.9 on every layer, delay 0.3–0.6 on the fragments and texture.
        if bar == 0 {
            let mut space = GenRng::new(derive(self.seed, tag("space"), 0));
            for part in [PART_BASS, PART_LEAD, PART_PAD, PART_ARP] {
                let v = draw(&mut space, (0.6, 0.9));
                self.lane(out, part, ids::PART_SEND_REVERB, v, v);
            }
            for part in [PART_LEAD, PART_ARP] {
                let v = draw(&mut space, (0.3, 0.6));
                self.lane(out, part, ids::PART_SEND_DELAY, v, v);
            }
        }
        // The layers' fades; at the breath, every layer's expression back to full for whatever plays next.
        for (k, &role) in LAYERS.iter().enumerate() {
            let part = match role {
                Role::Bass => PART_BASS,
                Role::Lead => PART_LEAD,
                Role::Pad => PART_PAD,
                _ => PART_ARP,
            };
            if breath {
                if part != PART_PAD {
                    self.lane(out, part, ids::PART_EXPRESSION, 1.0, 1.0);
                }
            } else if let Some((from, to)) = layer(k)
                && (from < 1.0 || to < 1.0)
            {
                self.lane(out, part, ids::PART_EXPRESSION, from, to);
            }
        }
    }

    /// Makes the jazz track's chart (the head's changes, voiced as a whole: SPEC §13.15.9) from
    /// `derive(seed, tag("changes"), 0)`. Called with the first bar written, not in `new` (its stack).
    #[inline(never)]
    fn jazz_chart(&mut self) {
        let mut r = GenRng::new(derive(self.seed, tag("changes"), 0));
        let changes = if self.jazz.blues {
            jazz::blues(&mut r, self.key)
        } else {
            jazz::aaba(&mut r, self.key, self.jazz.minor)
        };
        self.jazz.chart = Chart::new(&changes);
    }

    /// Beats in a bar of a jazz track (4, or 3 in the waltz).
    fn jazz_beats(&self) -> u8 {
        self.meter.steps() / 4
    }

    /// The chords of chorus bar `cbar` on each beat, their chart slots, and the slot after the bar (SPEC §13.15.9:
    /// half-bar slots; the waltz plays a slot a bar).
    fn jazz_chords(&self, cbar: u32) -> ([Chord; 4], [usize; 4], usize) {
        let c = &self.jazz.chart;
        let b = cbar as usize;
        let (slots, next) = if self.meter == Meter::Three4 {
            ([b; 4], b + 1)
        } else {
            ([2 * b, 2 * b, 2 * b + 1, 2 * b + 1], 2 * b + 2)
        };
        (slots.map(|s| c.chord(s)), slots, next)
    }

    /// The bar of the changes a jazz track's bar at `at` plays: the intro and the tag the vamp (the chorus's last 2
    /// bars, a turnaround), the other sections the chorus from their top.
    fn jazz_cbar(&self, at: &super::arrange::At) -> u32 {
        let j = &self.jazz;
        match at.kind {
            SectionKind::Intro | SectionKind::Outro => j.chorus.saturating_sub(j.vamp) + at.pos % j.vamp.max(1),
            _ => at.pos % j.chorus.max(1),
        }
    }

    /// Whether chorus bar `cbar` is in an AABA's B section (the bridge).
    fn jazz_in_b(&self, cbar: u32) -> bool {
        let j = &self.jazz;
        !j.blues && (cbar % j.chorus.max(1)) / (j.chorus / 4).max(1) == 2
    }

    /// The head's melody in bar `h` of the head (SPEC §13.15.9): phrases of 4 bars (call, its end, answer, breath);
    /// the A sections (an AABA's A1, A2, A3; a blues' two choruses) play the same notes, written over A1's chords,
    /// but for their last bar, drawn anew for each; the B section its own. `derive(seed, tag("head"), bar of the
    /// phrase it repeats)`.
    fn head_line(&self, h: u32) -> Line {
        let j = &self.jazz;
        let unit = if j.blues { j.chorus } else { j.chorus / 4 }.max(1);
        let (sec, pos) = (h / unit, h % unit);
        let b_section = !j.blues && sec == 2;
        let last = pos + 1 == unit;
        let r = if last {
            1000 + sec
        } else if b_section {
            500 + pos
        } else {
            pos
        };
        let cbar = if last || b_section { h % j.chorus.max(1) } else { pos };
        let (chords, _, _) = self.jazz_chords(cbar);
        let phrase = if b_section { 100 + pos / 4 } else { pos / 4 };
        let center = 62 + (derive(self.seed, tag("headc"), phrase) % 9) as u8;
        let mut rng = GenRng::new(derive(self.seed, tag("head"), r));
        jazz::head_bar(&mut rng, chords, pos % 4, center, self.jazz_beats())
    }

    /// A solo's bar (SPEC §13.15.9): phrases of 2–4 bars, each ending in a breath of 2–6 beats
    /// (`derive(seed, tag("phrase"), section)`, replayed from the section's start), a chaotic generator's contour
    /// (the song form's solo generator, Hénon or orbit) over the chord-scales around a centre per phrase.
    fn solo_line(&self, at: &super::arrange::At, chords: [Chord; 4]) -> Line {
        let beats = self.jazz_beats();
        let mut pr = GenRng::new(derive(self.seed, tag("phrase"), at.section as u32));
        let (mut start, mut rest_from) = (0u32, beats);
        loop {
            let len = 2 + pr.below(3);
            let breath = 2 + pr.below(5) as u8;
            if at.pos < start + len {
                if at.pos + 1 == start + len {
                    rest_from = beats - breath.min(beats - 1);
                }
                break;
            }
            start += len;
        }
        let mut r = GenRng::new(derive(self.seed, tag("solo"), at.section as u32 * 1024 + at.pos));
        let center = 62 + (derive(self.seed, tag("soloc"), at.section as u32 * 1024 + start) % 10) as u8;
        let contour = match self.solo_gen {
            LeadGen::Orbit => {
                let mut o = if r.chance(50) {
                    Orbit::mandelbrot(&mut r)
                } else {
                    Orbit::julia(&mut r)
                };
                o.phrase(12).1
            }
            _ => Henon::new(self.chaos.max(70), &mut r).melody(12),
        };
        jazz::solo_bar(&mut r, &contour.degrees[..12], chords, center, beats, rest_from)
    }

    /// Where a triplet eighth lands in the bar, in ticks (`jazz::comp_step` at the track's swing).
    fn jazz_tick(&self, slot: u8) -> i32 {
        let (step, off) = jazz::comp_step(slot, self.jazz.swing);
        i32::from(step) * STEP_TICKS as i32 + 2 * i32::from(off)
    }

    /// A gate (1/8-step units) from triplet eighth `from` to `to` (to the bar's end past it), `percent` of it.
    fn jazz_gate(&self, from: u8, to: u8, percent: i32) -> u8 {
        let end = i32::from(self.meter.steps()) * STEP_TICKS as i32;
        let to = if to >= 3 * self.jazz_beats() {
            end
        } else {
            self.jazz_tick(to)
        };
        ((to - self.jazz_tick(from)) * percent / 100 / 30).clamp(1, 255) as u8
    }

    /// A line's notes as steps on the swung grid, humanised (jazz only: timing ±2 units, velocity ±5).
    fn line_steps(&self, line: &Line, human: &mut GenRng) -> [Step; 16] {
        let mut steps = [Step::REST; 16];
        for n in line.notes() {
            let (step, off) = jazz::comp_step(n.slot, self.jazz.swing);
            let gate = self.jazz_gate(n.slot, n.slot + n.len, 90);
            if let Some(s) = steps.get_mut(usize::from(step)) {
                *s = Step {
                    offset: off.saturating_add(human_time(human)),
                    ..Step::note(n.note, human_velocity(human, n.velocity, 5), gate)
                };
            }
        }
        steps
    }

    /// A bar of a jazz track (SPEC §13.15.9, PLAN M9.5): who plays depends on the section (intro: the piano's
    /// turnaround vamp, the bass and drums joining in an 8-bar one; head: the melody on the lead; solos: the piano's
    /// right hand, then the horn's; trading fours: 4 bars of the soloist, 4 of the drums; the tag: the vamp three
    /// times with the head's last bars, then the tonic held with a ride swell). The piano comps throughout.
    fn jazz_bar(&mut self, out: &mut Pattern, bar: u32) {
        if self.jazz.chart.len_slots() == 0 {
            self.jazz_chart();
        }
        let plan = self.plan;
        let at = plan.at(bar);
        let j = self.jazz;
        let head_len = if j.blues { 2 * j.chorus } else { j.chorus };
        let tag_hold = 3 * j.vamp;
        let mut human = GenRng::new(derive(self.seed, tag("human"), bar));
        if at.kind == SectionKind::Outro && at.pos >= tag_hold {
            self.jazz_hold(out, at.pos - tag_hold, &mut human);
            return;
        }
        let first_head = plan.sections().iter().position(|s| s.0 == SectionKind::Head);
        let solos_before = plan
            .sections()
            .iter()
            .take(at.section)
            .filter(|s| s.0 == SectionKind::Solo)
            .count();
        let cbar = self.jazz_cbar(&at);
        let (chords, slots, next_slot) = self.jazz_chords(cbar);
        // The lines: the lead's (head, the horn's or the trio piano's solo) and the piano's right hand (its solo in
        // a quartet).
        let (mut lead, mut rh) = (None, None);
        let mut drum_solo = false;
        let mut band = true;
        match at.kind {
            SectionKind::Intro => band = at.len > 2 * j.vamp && at.pos >= at.len / 2,
            SectionKind::Head => lead = Some(self.head_line(at.pos)),
            SectionKind::Outro => lead = Some(self.head_line(head_len - j.vamp + at.pos % j.vamp.max(1))),
            SectionKind::Trade => {
                drum_solo = (at.pos / (2 * j.vamp).max(1)) % 2 == 1;
                if !drum_solo {
                    lead = Some(self.solo_line(&at, chords));
                }
            }
            _ => {
                let line = self.solo_line(&at, chords);
                if solos_before == 0 && j.quartet {
                    rh = Some(line);
                } else {
                    lead = Some(line);
                }
            }
        }
        let lead_playing = lead.is_some_and(|l: Line| l.n > 0) || rh.is_some_and(|l: Line| l.n > 0);
        let mut comp = 0;
        if !drum_solo {
            comp = self.jazz_comp(out, bar, slots, next_slot, lead_playing, &mut human);
            for (part, line) in [(PART_LEAD, lead), (PART_PAD, rh)] {
                if let Some(l) = line {
                    let steps = self.line_steps(&l, &mut human);
                    out.add_track(part, StepDiv::Sixteenth, &steps);
                }
            }
        }
        if !band {
            return;
        }
        if !drum_solo {
            // Two-feel in a ballad (but its solos), the intro, and the first head's A sections.
            let two = (j.variant == Variant::Ballad && at.kind != SectionKind::Solo)
                || at.kind == SectionKind::Intro
                || (at.kind == SectionKind::Head && Some(at.section) == first_head && !self.jazz_in_b(cbar));
            self.jazz_bass(out, bar, chords, self.jazz.chart.chord(next_slot), two, &mut human);
        }
        let fill = at.pos + 1 == at.len && at.kind != SectionKind::Outro;
        let crash = at.pos == 0
            && bar > 0
            && matches!(
                at.kind,
                SectionKind::Head | SectionKind::Solo | SectionKind::Trade | SectionKind::Outro
            );
        self.jazz_drums(out, bar, cbar, drum_solo, fill, crash, comp, &mut human);
    }

    /// The piano's comping (SPEC §13.15.9): `jazz::comp_bar`'s stabs (fewer while a line plays) of the rootless
    /// voicings, each held to the next stab or the next chord change (an anticipation on the "and" of 4 voices the
    /// next bar's chord). Returns the stabs (triplet eighths).
    fn jazz_comp(
        &self,
        out: &mut Pattern,
        bar: u32,
        slots: [usize; 4],
        next_slot: usize,
        lead_playing: bool,
        human: &mut GenRng,
    ) -> u16 {
        let beats = self.jazz_beats();
        let mut r = GenRng::new(derive(self.seed, tag("comp"), bar));
        let mask = (1u16 << (3 * beats)) - 1;
        let mut hits = jazz::comp_bar(&mut r, lead_playing).hits & mask;
        if hits == 0 {
            hits = 1;
        }
        let change = if beats == 4 && slots[2] != slots[0] {
            6
        } else {
            3 * beats
        };
        let mut steps = [Step::REST; 16];
        let mut k = 0usize;
        for p in (0..3 * beats).filter(|&p| hits & (1 << p) != 0) {
            let anticipation = p == 11;
            let slot = if anticipation {
                next_slot
            } else {
                slots[usize::from(p / 3) % 4]
            };
            let v = self.jazz.chart.voicing(slot).notes;
            let next_hit = (p + 1..3 * beats).find(|&q| hits & (1 << q) != 0).unwrap_or(3 * beats);
            // To the next stab or chord change; an anticipation to the bar's end (≤ 4 comping notes at once).
            let to = if p < change { next_hit.min(change) } else { next_hit };
            let gate = self.jazz_gate(p, to, 85);
            let (step, off) = jazz::comp_step(p, self.jazz.swing);
            if let (Some(c), Some(s)) = (out.chords.get_mut(k), steps.get_mut(usize::from(step))) {
                *c = [
                    (v[1] - v[0]) as i8,
                    (v[2] - v[0]) as i8,
                    (v[3] - v[0]) as i8,
                    NO_INTERVAL,
                ];
                *s = Step {
                    chord: k as u8 + 1,
                    offset: off.saturating_add(human_time(human)),
                    ..Step::note(v[0], human_velocity(human, 52 + r.below(16) as u8, 5), gate)
                };
                k += 1;
            }
        }
        out.add_track(PART_PAD, StepDiv::Sixteenth, &steps);
        hits
    }

    /// The bass (SPEC §13.15.9): a bossa's root–fifth (1, the "and" of 2, 3, the "and" of 4); the two-feel (half
    /// notes; the waltz a note a bar); else the walking line (`jazz::walk`, quarters; the waltz takes beats 1, 2 and
    /// the approach).
    fn jazz_bass(
        &mut self,
        out: &mut Pattern,
        bar: u32,
        chords: [Chord; 4],
        next: Chord,
        two: bool,
        human: &mut GenRng,
    ) {
        let beats = self.jazz_beats();
        let prev = self.jazz.bass_prev;
        let mut steps = [Step::REST; 16];
        let mut last = prev.unwrap_or(38);
        let mut put = |steps: &mut [Step; 16], step: usize, note: u8, velocity: u8, gate: u8| {
            if let Some(s) = steps.get_mut(step) {
                *s = Step {
                    offset: human_time(human),
                    ..Step::note(note, human_velocity(human, velocity, 4), gate)
                };
            }
        };
        if self.jazz.variant == Variant::Bossa {
            let fifth = |c: Chord, near: u8| jazz::bass_note(c.pc(c.quality.chord_tones()[2]), near);
            let a = jazz::bass_note(chords[0].root, last);
            let b = fifth(chords[0], a);
            let (c, d) = if chords[2] != chords[0] {
                let c = jazz::bass_note(chords[2].root, b);
                (c, fifth(chords[2], c))
            } else {
                (b, a)
            };
            for (step, note, gate) in [(0, a, 44), (6, b, 14), (8, c, 44), (14, d, 14)] {
                if step < 4 * usize::from(beats) {
                    put(&mut steps, step, note, 84, gate);
                    last = note;
                }
            }
        } else if two {
            let [a, b] = jazz::two_feel(chords, prev);
            if beats == 3 {
                put(&mut steps, 0, a, 84, 88);
                last = a;
            } else {
                put(&mut steps, 0, a, 84, 58);
                put(&mut steps, 8, b, 78, 58);
                last = b;
            }
        } else {
            let mut r = GenRng::new(derive(self.seed, tag("walk"), bar));
            let w = jazz::walk(&mut r, chords, next, prev);
            let picks: &[usize] = if beats == 3 { &[0, 1, 3] } else { &[0, 1, 2, 3] };
            for (b, &i) in picks.iter().enumerate() {
                let note = w[i % 4];
                put(&mut steps, 4 * b, note, if b == 0 { 84 } else { 78 }, 29);
                last = note;
            }
        }
        self.jazz.bass_prev = Some(last);
        out.add_track(PART_BASS, StepDiv::Sixteenth, &steps);
    }

    /// The drums (SPEC §13.15.9) by the track's variant: `Ride` (the spang-a-lang on the swung grid, the hat's foot
    /// on 2 and 4, the kick feathered at ≤ 40 with a bomb now and then, ghost notes ≤ 35 and accents where the piano
    /// leaves room), `Brushes` (the swirl on the beats, taps on 2 and 4), `Bossa` (straight 8th hats, the
    /// cross-stick's 3–2 clave, the kick on 1, the "and" of 2, 3 and the "and" of 4); a fill on a section's last
    /// bar, a crash where one starts; a drum solo's bar (trading fours) of snare, toms and kick.
    #[allow(clippy::too_many_arguments)]
    fn jazz_drums(
        &self,
        out: &mut Pattern,
        bar: u32,
        cbar: u32,
        drum_solo: bool,
        fill: bool,
        crash: bool,
        comp: u16,
        human: &mut GenRng,
    ) {
        let beats = self.jazz_beats();
        let n = 3 * beats;
        let swing = self.jazz.swing;
        let variant = self.jazz.variant;
        let mut r = GenRng::new(derive(self.seed, tag("jdrums"), bar));
        // Time (ride, swirl or hats), the hat's foot, kick, snare, and fills and crashes.
        let mut t = [[Step::REST; 16]; 5];
        let mut hit = |t: &mut [Step; 16], slot: u8, note: u8, velocity: u8, gate: u8| {
            if slot >= n {
                return;
            }
            let (step, offset) = jazz::comp_step(slot, swing);
            if let Some(s) = t.get_mut(usize::from(step)) {
                *s = Step {
                    offset,
                    ..Step::note(note, human_velocity(human, velocity, 4), gate)
                };
            }
        };
        let foot: &[u8] = if beats == 3 { &[3, 6] } else { &[3, 9] };
        for &p in foot {
            let v = if variant == Variant::Ballad { 38 } else { 46 };
            if variant != Variant::Bossa {
                hit(&mut t[1], p, PEDAL_HAT, v, 2);
            }
        }
        if drum_solo {
            for b in 0..beats {
                let p = 3 * b;
                match r.weighted(&[3, 3, 3, 1, 2]) {
                    0 => {
                        for k in 0..3 {
                            let v = 62 + r.below(35) as u8;
                            hit(&mut t[3], p + k, SNARE, v, 2);
                        }
                    }
                    1 => {
                        let (a, b2) = (*r.pick(&TOMS).unwrap_or(&48), *r.pick(&TOMS).unwrap_or(&45));
                        let (va, vb) = (70 + r.below(30) as u8, 64 + r.below(30) as u8);
                        hit(&mut t[4], p, a, va, 3);
                        hit(&mut t[4], p + 2, b2, vb, 3);
                    }
                    2 => {
                        let (va, vb) = (70 + r.below(25) as u8, 60 + r.below(30) as u8);
                        hit(&mut t[2], p, KICK, va, 2);
                        hit(&mut t[3], p + 2, SNARE, vb, 2);
                    }
                    3 => {
                        hit(&mut t[4], p, CRASH, 90, 8);
                        hit(&mut t[2], p, KICK, 85, 2);
                    }
                    _ => {
                        let (va, vb) = (60 + r.below(30) as u8, 50 + r.below(30) as u8);
                        hit(&mut t[3], p, SNARE, va, 2);
                        hit(&mut t[3], p + 2, SNARE, vb, 2);
                    }
                }
            }
        } else {
            match variant {
                Variant::Ballad => {
                    for b in 0..beats {
                        let v = 34 + r.below(11) as u8;
                        hit(&mut t[0], 3 * b, BRUSH_SWIRL, v, 30);
                    }
                    for &p in foot {
                        let v = 44 + r.below(11) as u8;
                        hit(&mut t[3], p, SNARE, v, 2);
                    }
                    for p in [0, 6] {
                        let v = 20 + r.below(11) as u8;
                        hit(&mut t[2], p, KICK, v, 2);
                    }
                }
                Variant::Bossa => {
                    for b in 0..beats {
                        hit(&mut t[0], 3 * b, CLOSED_HAT, 50, 2);
                        hit(&mut t[0], 3 * b + 2, CLOSED_HAT, 38, 2);
                    }
                    let clave: &[u8] = if cbar.is_multiple_of(2) { &[0, 5, 9] } else { &[3, 8] };
                    for &p in clave {
                        hit(&mut t[3], p, SIDE_STICK, 62, 2);
                    }
                    for (p, v) in [(0, 58), (5, 44), (6, 52), (11, 44)] {
                        hit(&mut t[2], p, KICK, v, 3);
                    }
                }
                _ => {
                    // The spang-a-lang: every beat, and the swung "a" of 2 and 4 (in 3/4: of 2).
                    for p in [0u8, 3, 5, 6, 9, 11] {
                        let v = match p % 6 {
                            0 => 62,
                            3 => 70,
                            _ => 52,
                        };
                        hit(&mut t[0], p, RIDE, v, 4);
                    }
                    for b in 0..beats {
                        let v = 22 + r.below(15) as u8;
                        hit(&mut t[2], 3 * b, KICK, v, 2);
                    }
                    if r.chance(15) {
                        let p = 3 * r.below(u32::from(beats)) as u8 + 2;
                        let v = 72 + r.below(17) as u8;
                        hit(&mut t[2], p, KICK, v, 2);
                    }
                    for _ in 0..1 + r.below(3) {
                        let p = 3 * r.below(u32::from(beats)) as u8 + 1 + r.below(2) as u8;
                        // Ghost notes: ≤ 31, ≤ 35 humanised.
                        let v = 18 + r.below(14) as u8;
                        hit(&mut t[3], p, SNARE, v, 1);
                    }
                    if r.chance(50) {
                        // A comping accent where the piano leaves room (call and answer).
                        let p = 3 * r.below(u32::from(beats)) as u8 + 2;
                        if comp & (1 << p) == 0 {
                            let v = 52 + r.below(19) as u8;
                            hit(&mut t[3], p, SNARE, v, 2);
                        }
                    }
                }
            }
            if fill {
                let from = if variant == Variant::Ballad { n - 3 } else { n - 6 };
                for p in from..n {
                    let (step, _) = jazz::comp_step(p, swing);
                    for tr in t.iter_mut().skip(2).take(2) {
                        if let Some(s) = tr.get_mut(usize::from(step)) {
                            *s = Step::REST;
                        }
                    }
                    let i = p - from;
                    if variant == Variant::Ballad {
                        hit(&mut t[4], p, SNARE, 40 + 4 * i, 2);
                    } else {
                        let note = if i < 3 { SNARE } else { TOMS[usize::from(i - 3) % 4] };
                        hit(&mut t[4], p, note, 56 + 6 * i, 2);
                    }
                }
            }
        }
        if crash {
            let soft = variant == Variant::Ballad;
            hit(&mut t[4], 0, CRASH, if soft { 52 } else { 72 }, 8);
            hit(&mut t[2], 0, KICK, if soft { 40 } else { 60 }, 2);
        }
        for steps in &t {
            if steps.iter().any(|s| !s.is_rest()) {
                out.add_track(PART_DRUMS, StepDiv::Sixteenth, steps);
            }
        }
    }

    /// The tag's held tonic (SPEC §13.15.9): in its first bar the piano's voicing of the head's first chord, the
    /// bass's root and the lead's third, held to the breath, with a crash; in both, the ride swelling in 16ths.
    fn jazz_hold(&mut self, out: &mut Pattern, k: u32, human: &mut GenRng) {
        let spb = u32::from(self.meter.steps());
        if k == 0 {
            let gate = ((2 * spb * STEP_TICKS * 49 / 50) / 30).min(255) as u8;
            let chord = self.jazz.chart.chord(0);
            let v = self.jazz.chart.voicing(0).notes;
            out.chords[0] = [
                (v[1] - v[0]) as i8,
                (v[2] - v[0]) as i8,
                (v[3] - v[0]) as i8,
                NO_INTERVAL,
            ];
            let mut pad = [Step::REST; 16];
            pad[0] = Step {
                chord: 1,
                ..Step::note(v[0], human_velocity(human, 60, 4), gate)
            };
            out.add_track(PART_PAD, StepDiv::Sixteenth, &pad);
            let root = jazz::bass_note(chord.root, self.jazz.bass_prev.unwrap_or(38));
            self.jazz.bass_prev = Some(root);
            let mut bass = [Step::REST; 16];
            bass[0] = Step::note(root, human_velocity(human, 80, 4), gate);
            out.add_track(PART_BASS, StepDiv::Sixteenth, &bass);
            let mut lead = [Step::REST; 16];
            let third = chord.pc(chord.quality.third());
            let note = (64..=75).find(|n| n % 12 == third).unwrap_or(67);
            lead[0] = Step::note(note, human_velocity(human, 70, 4), gate);
            out.add_track(PART_LEAD, StepDiv::Sixteenth, &lead);
            let mut crash = [Step::REST; 16];
            crash[0] = Step::note(CRASH, 70, 8);
            out.add_track(PART_DRUMS, StepDiv::Sixteenth, &crash);
        }
        let ride: [Step; 16] = core::array::from_fn(|i| {
            if (i as u32) < spb {
                let v = 30 + (k * spb + i as u32) * 60 / (2 * spb);
                Step::note(RIDE, v.min(127) as u8, 2)
            } else {
                Step::REST
            }
        });
        out.add_track(PART_DRUMS, StepDiv::Sixteenth, &ride);
    }

    /// The bass lines of dub techno, garage and lo-fi (SPEC §13.15.10–12) on the bar's bass degree: dub techno's deep
    /// sub (one of [`DUB_BASS`] per track, E1–E2), garage's bounce (one of [`GARAGE_BASS`] per track, its up-steps an
    /// octave higher, short notes), lo-fi's root with each kick, held to the next hit, and half the bars the fifth as a
    /// pickup on the last 8th. Each choice on its own stream.
    fn groove_bass(&self, bar: u32, bass: i32, bass_root: u8, kick: u64) -> [Step; 16] {
        let low = |n: u8| if n > 47 { n - 12 * ((n - 36) / 12) } else { n };
        let root = low(harmony::degree_to_note(&self.scale, bass_root, bass));
        let mut steps = [Step::REST; 16];
        match self.bass_idiom {
            BassIdiom::DubSub => {
                let line = *GenRng::new(derive(self.seed, tag("dubbass"), 0))
                    .pick(&DUB_BASS)
                    .unwrap_or(&DUB_BASS[0]);
                let n = if root > 40 { root - 12 } else { root };
                for (st, &g) in steps.iter_mut().zip(line.iter()) {
                    if g > 0 {
                        *st = Step::note(n, 100, (g * 8).saturating_sub(2));
                    }
                }
            }
            BassIdiom::Bounce => {
                let (hits, ups) = *GenRng::new(derive(self.seed, tag("garagebass"), 0))
                    .pick(&GARAGE_BASS)
                    .unwrap_or(&GARAGE_BASS[0]);
                for (i, st) in steps.iter_mut().enumerate() {
                    if hits & (1 << i) != 0 {
                        let n = if ups & (1 << i) != 0 { root + 12 } else { root };
                        *st = Step::note(n, if i == 0 { 108 } else { 94 }, 12);
                    }
                }
            }
            BassIdiom::Boom => {
                let pickup = kick & (1 << 14) == 0 && GenRng::new(derive(self.seed, tag("boom"), bar)).chance(50);
                let hits = (kick & 0xFFFF) | 1 | if pickup { 1 << 14 } else { 0 };
                for i in 0..16usize {
                    if hits & (1 << i) == 0 {
                        continue;
                    }
                    let next = (i + 1..16).find(|&j| hits & (1 << j) != 0).unwrap_or(16);
                    let gate = ((next - i) * 8).saturating_sub(2).min(64) as u8;
                    let n = if i == 14 && pickup {
                        low(harmony::degree_to_note(&self.scale, bass_root, bass + 4))
                    } else {
                        root
                    };
                    if let Some(st) = steps.get_mut(i) {
                        *st = Step::note(n, if i == 0 { 100 } else { 90 }, gate);
                    }
                }
            }
            _ => {}
        }
        steps
    }

    /// Dub techno's drift `k` (0 the stabs' cutoff, 1 the delay time) at the start of bar `bar`, 0–1 (SPEC
    /// §13.15.10): the logistic map (chaotic: r 3.7–4 by the mood's chaos, a stream of its own per `k`) gives a value
    /// every 8 bars, glided linearly in between.
    fn dub_drift(&self, k: u32, bar: u32) -> f32 {
        let mut r = GenRng::new(derive(self.seed, tag("dubdrift"), k));
        let mut map = Logistic::new(self.chaos.max(40), &mut r);
        let mut a = map.x;
        for _ in 0..bar / 8 {
            a = map.step();
        }
        let b = map.step();
        a + (b - a) * (bar % 8) as f32 / 8.0
    }

    /// Dub techno's delay time (ms) before its drift: a dotted 8th (3/16), at most 360 ms so the drift's +4 % stays
    /// on the delay line (375 ms).
    fn dub_delay_ms(&self) -> f32 {
        (45_000.0 / self.bpm.max(1) as f32).min(360.0)
    }

    /// Dub techno's space and drift (SPEC §13.15.10): at bar 0 the stabs' sends (delay 0.5, reverb 0.4) and the pad's
    /// reverb (0.6); every bar the stabs' cutoff (350–2,500 Hz) and the delay time (the dotted 8th ± 4 %) follow
    /// [`Self::dub_drift`], so the chords open and close and the echoes smear. The feedback is `setup`'s.
    fn dub_bar(&self, out: &mut Pattern, bar: u32) {
        use crate::params::ids;
        if bar == 0 {
            self.lane(out, PART_ARP, ids::PART_SEND_DELAY, 0.5, 0.5);
            self.lane(out, PART_ARP, ids::PART_SEND_REVERB, 0.4, 0.4);
            self.lane(out, PART_PAD, ids::PART_SEND_REVERB, 0.6, 0.6);
        }
        let cutoff = |b: u32| 350.0 + 2_150.0 * self.dub_drift(0, b);
        self.lane(out, PART_ARP, ids::FILTER_CUTOFF, cutoff(bar), cutoff(bar + 1));
        let base = self.dub_delay_ms();
        let time = |b: u32| base * (0.96 + 0.08 * self.dub_drift(1, b));
        self.lane(out, PART_ARP, ids::DELAY_TIME, time(bar), time(bar + 1));
    }

    /// Lo-fi's dust and looseness (SPEC §13.15.12): vinyl hiss (the riser's noise opened high, quiet: a note every 2
    /// bars, none in the outro's last 8 bars, where the next track loads), and every note's timing loosened, on its
    /// own stream per bar: the snare laid back 8–14 units (16–28 ticks), the kick 0–2, the keys 0–6 late, the rest
    /// (hats, ghosts, bass, lead) ±3.
    fn lofi_bar(&self, out: &mut Pattern, bar: u32, at: &super::arrange::At) {
        use crate::params::ids;
        if bar == 0 {
            self.lane(out, PART_FX, ids::FILTER_CUTOFF, 6_000.0, 6_000.0);
            self.lane(out, PART_FX, ids::FILTER_ENV_AMOUNT, 0.0, 0.0);
            self.lane(out, PART_FX, ids::FILTER_RESONANCE, 0.1, 0.1);
        }
        let hand_over = at.kind == SectionKind::Outro && at.len - at.pos <= 8;
        if bar.is_multiple_of(2) && !hand_over {
            let mut fx = [Step::REST; 16];
            fx[0] = Step::note(84, 30, 255);
            out.add_track(PART_FX, StepDiv::Sixteenth, &fx);
        }
        let mut r = GenRng::new(derive(self.seed, tag("loose"), bar));
        let used = usize::from(out.n_tracks);
        for t in out.tracks.iter_mut().take(used) {
            let part = t.part;
            for st in t.steps.iter_mut().take(16) {
                if st.is_rest() {
                    continue;
                }
                let (lo, hi): (i8, i8) = match (part, st.note) {
                    (PART_DRUMS, SNARE) if st.velocity > 60 => (8, 14),
                    (PART_DRUMS, KICK) => (0, 2),
                    (PART_PAD, _) => (0, 6),
                    (PART_FX, _) => (0, 0),
                    _ => (-3, 3),
                };
                st.offset = lo + r.below((hi - lo) as u32 + 1) as i8;
            }
        }
    }

    /// A lane in this bar's pattern (`from` → `to` over the bar; equal values set the parameter once).
    fn lane(&self, out: &mut Pattern, part: u8, id: ParamId, from: f32, to: f32) {
        use crate::seq::pattern::{Lane, LaneCurve};
        let i = usize::from(out.n_lanes);
        if let Some(l) = out.lanes.get_mut(i) {
            *l = Lane {
                part,
                id,
                from,
                to,
                curve: LaneCurve::Linear,
            };
            out.n_lanes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generative::TrackId;
    use crate::generative::style::StyleId;

    // REQ: GEN-8
    #[test]
    fn a_glide_reaches_the_next_tempo_by_1_bpm_a_bar() {
        for (up, d) in [(true, 6u32), (false, 3), (true, 0)] {
            let mut c = Composer::new(&TrackId::parse("g3 s=9").unwrap());
            let bpm = c.bpm();
            let to = if up { bpm + d } else { bpm - d };
            c.glide_to(to);
            let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
            let mut tempo = Vec::new();
            let mut now = 0;
            while c.next_bar(&mut p, &mut loads) {
                if p.bpm_centi != 0 {
                    now = p.bpm_centi;
                }
                tempo.push(now);
            }
            assert_eq!(tempo[0], bpm * 100);
            // Steps of 1 BPM, the last bar 1 BPM from the next track's (unless there's no change at all).
            assert!(tempo.windows(2).all(|w| w[0].abs_diff(w[1]) <= 100), "{up} {d}");
            let last = *tempo.last().unwrap();
            assert_eq!(last.abs_diff(to * 100), d.min(1) * 100, "{up} {d}: {last}");
            let changed = tempo.windows(2).filter(|w| w[0] != w[1]).count() as u32;
            assert_eq!(changed, d.saturating_sub(1), "{up} {d}");
        }
    }

    // REQ: GEN-10
    #[test]
    fn the_buttons_skip_a_section_end_the_track_and_set_the_energy() {
        let id = TrackId::parse("g3 s=9 e=60").unwrap();
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        let mut c = Composer::new(&id);
        for _ in 0..3 {
            c.next_bar(&mut p, &mut loads);
        }
        // Bar 2 plays (in the first section); the next bar written starts the second section.
        let second = c.plan().sections()[0].1 as u32;
        c.skip_section();
        assert!(c.next_bar(&mut p, &mut loads));
        assert_eq!((p.marker.bar, c.plan().at(p.marker.bar).pos), (second, 0));
        // More energy: the same bar gets more.
        let before = c.plan().energy(second + 1);
        c.set_energy(100);
        assert!(c.plan().energy(second + 1) > before);
        assert_eq!(c.plan().bars(), c.bars(), "the same sections");
        // A new track: no more bars.
        c.end_after(0);
        assert!(!c.next_bar(&mut p, &mut loads));
        // Skipping from the last section ends the track.
        let mut c = Composer::new(&id);
        c.end_after(3);
        for _ in 0..2 {
            c.next_bar(&mut p, &mut loads);
        }
        c.skip_section();
        assert!(!c.next_bar(&mut p, &mut loads));
    }

    /// The bars of the 16-bar drop of a track id.
    fn bars(id: &str) -> Vec<Pattern> {
        all_bars(Composer::loop16(&TrackId::parse(id).unwrap()))
    }

    /// Every bar `c` writes.
    fn all_bars(mut c: Composer) -> Vec<Pattern> {
        let mut out = Vec::new();
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        while c.next_bar(&mut p, &mut loads) {
            out.push(p);
        }
        out
    }

    fn track_of(p: &Pattern, part: u8) -> Option<&crate::seq::pattern::Track> {
        p.tracks().iter().find(|t| t.part == part)
    }

    /// Every bar of a whole track with where it is.
    fn song(id: &str) -> (Composer, Vec<(crate::generative::arrange::At, Pattern)>) {
        let mut c = Composer::new(&TrackId::parse(id).unwrap());
        let probe = Composer::new(&TrackId::parse(id).unwrap());
        let mut out = Vec::new();
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        while c.next_bar(&mut p, &mut loads) {
            out.push((probe.plan().at(p.marker.bar), p));
        }
        (probe, out)
    }

    /// The steps (bit i = 16th i) where the drum part plays `note`.
    fn drum_hits(p: &Pattern, note: u8) -> u64 {
        let mut m = 0;
        for t in p.tracks().iter().filter(|t| t.part == PART_DRUMS) {
            for (i, st) in t.steps[..16].iter().enumerate() {
                if !st.is_rest() && st.note == note {
                    m |= 1 << i;
                }
            }
        }
        m
    }

    // REQ: GEN-12
    #[test]
    fn electro_has_its_tempo_808_kick_toms_cowbell_and_octave_bass() {
        for seed in 1..=8 {
            let id = format!("g3 st=electro s={seed:x}");
            let (c, bars) = song(&id);
            assert!((100..=125).contains(&c.bpm()) && (500..=560).contains(&c.swing), "{id}");
            // The main sections: drops, or grooves in the hypnotic template.
            let main = |at: &crate::generative::arrange::At| matches!(at.kind, SectionKind::Drop | SectionKind::Groove);
            let drops: Vec<_> = bars.iter().filter(|(at, _)| main(at)).collect();
            assert!(!drops.is_empty(), "{id}");
            let kick = drum_hits(&drops[0].1, KICK);
            assert!(ELECTRO_KICKS.contains(&kick), "{id}: kick {kick:016b}");
            // The beat from the first bar, as the 80s records start.
            assert_eq!(drum_hits(&bars[0].1, KICK), kick, "{id}: the kick in bar 0");
            assert_ne!(drum_hits(&bars[0].1, CLAP), 0, "{id}: the clap in bar 0");
            let (mut toms, mut cowbell) = (false, false);
            for (at, p) in &drops {
                assert_eq!(drum_hits(p, KICK), kick, "{id}: one kick pattern per track");
                let clap = drum_hits(p, CLAP);
                if at.pos % 8 == 7 {
                    assert_eq!(clap, 1 << 4, "{id}: fill bar");
                    toms |= [50, 47, 45, 43].iter().all(|&n| drum_hits(p, n) != 0);
                } else {
                    assert_eq!(clap, 1 << 4 | 1 << 12, "{id}: clap on 2 and 4");
                }
                cowbell |= drum_hits(p, PERC) != 0;
                // The bass: 8ths, root then its octave.
                if let Some(t) = track_of(p, PART_BASS) {
                    for i in 0..16 {
                        let st = t.steps[i];
                        assert_eq!(st.is_rest(), i % 2 == 1, "{id}: 8ths");
                        if i % 4 == 2 {
                            assert_eq!(st.note, t.steps[i - 2].note + 12, "{id}: octave");
                        }
                    }
                }
            }
            assert!(toms && cowbell, "{id}: tom fills {toms}, cowbell {cowbell}");
        }
    }

    // REQ: GEN-12
    #[test]
    fn trance_has_its_tempo_off_beat_open_hat_rolling_bass_and_arps() {
        for seed in 1..=8 {
            let id = format!("g3 st=trance s={seed:x}");
            let (c, bars) = song(&id);
            assert!((136..=140).contains(&c.bpm()) && c.swing == 500, "{id}");
            assert!(TRANCE.pad_patches.contains(&c.pad_patch), "{id}");
            let mut arps = 0;
            let main = |at: &crate::generative::arrange::At| matches!(at.kind, SectionKind::Drop | SectionKind::Groove);
            for (at, p) in bars.iter().filter(|(at, _)| main(at)) {
                let kick = drum_hits(p, KICK);
                if kick == 0 {
                    continue;
                }
                assert_eq!(kick, 0x1111, "{id}: four on the floor");
                assert_eq!(
                    drum_hits(p, OPEN_HAT) & 0x4444,
                    0x4444,
                    "{id} bar {}: off-beat open hat",
                    at.pos
                );
                let bass = track_of(p, PART_BASS).expect("bass in a drop");
                let rolling = (0..16).all(|i| bass.steps[i].is_rest() == (kick & 1 << i != 0));
                assert!(rolling, "{id}: bass on every 16th without a kick");
                arps += usize::from(track_of(p, PART_ARP).is_some());
            }
            assert!(arps > 0, "{id}: arps in the drops");
        }
    }

    /// The main sections' bars (drops, grooves in the hypnotic template, or a song's choruses) of a track that have a
    /// kick.
    fn main_bars(id: &str) -> (Composer, Vec<(crate::generative::arrange::At, Pattern)>) {
        let (c, bars) = song(id);
        // A song-form track's main sections are its choruses (PLAN M9.2: eurodance's songs).
        let main = bars
            .into_iter()
            .filter(|(at, p)| {
                matches!(at.kind, SectionKind::Drop | SectionKind::Groove | SectionKind::Chorus)
                    && drum_hits(p, KICK) != 0
            })
            .collect();
        (c, main)
    }

    // REQ: GEN-12
    #[test]
    fn drum_and_bass_has_its_tempo_two_step_and_long_bass() {
        for seed in 1..=8 {
            let id = format!("g3 st=dnb s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((170..=176).contains(&c.bpm()), "{id}: {}", c.bpm());
            assert!(!bars.is_empty(), "{id}");
            for (at, p) in &bars {
                let kick = drum_hits(p, KICK);
                assert!(TWO_STEP.iter().any(|b| b.kick == kick), "{id}: kick {kick:016b}");
                assert_eq!(kick & (1 | 1 << 10), 1 | 1 << 10, "{id}: kick on 1 and the 'and' of 3");
                if at.pos % 8 != 7 {
                    assert_eq!(
                        drum_hits(p, SNARE) & 0xFFFF & !(1 << 7 | 1 << 15),
                        1 << 4 | 1 << 12,
                        "{id}: snare 2, 4"
                    );
                }
                if let Some(t) = track_of(p, PART_BASS) {
                    assert!(t.steps[0].gate >= 64 && !t.steps[0].is_rest(), "{id}: a long note on 1");
                    assert_eq!(
                        t.steps[..16].iter().filter(|s| !s.is_rest()).count(),
                        2,
                        "{id}: two notes"
                    );
                }
            }
        }
    }

    // REQ: GEN-12
    #[test]
    fn breakbeat_has_its_tempo_breaks_ghosts_and_syncopated_bass() {
        let mut ghosts = false;
        for seed in 1..=8 {
            let id = format!("g3 st=breakbeat s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((125..=135).contains(&c.bpm()) && (520..=580).contains(&c.swing), "{id}");
            for (at, p) in &bars {
                let kick = drum_hits(p, KICK);
                let beat = BREAKS.iter().find(|b| b.kick == kick);
                assert!(beat.is_some(), "{id}: kick {kick:016b} is a break");
                if at.pos % 8 != 7 {
                    assert_eq!(drum_hits(p, SNARE), beat.map_or(0, |b| b.snare | b.ghosts), "{id}");
                    // Ghosts are quiet.
                    let t = p
                        .tracks()
                        .iter()
                        .find(|t| t.steps[4].note == SNARE)
                        .expect("the snare track");
                    for (i, st) in t.steps[..16].iter().enumerate() {
                        if beat.is_some_and(|b| b.ghosts & 1 << i != 0) {
                            assert!(st.velocity < 60, "{id}: ghost at {i}");
                            ghosts = true;
                        }
                    }
                }
                if let Some(t) = track_of(p, PART_BASS) {
                    for (i, st) in t.steps[..16].iter().enumerate() {
                        let want = kick & 1 << i != 0 || i == 14;
                        assert_eq!(!st.is_rest(), want, "{id}: bass with the kick, step {i}");
                    }
                }
            }
        }
        assert!(ghosts, "ghost snares somewhere");
    }

    // REQ: GEN-12
    #[test]
    fn dubstep_has_its_tempo_half_time_snare_and_wobble() {
        let mut rates = std::collections::BTreeSet::new();
        for seed in 1..=8 {
            let id = format!("g3 st=dubstep s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((138..=142).contains(&c.bpm()) && c.bass_patch == 20, "{id}");
            assert!(!c.scale.is_major(), "{id}: minor or phrygian");
            for (at, p) in &bars {
                assert_eq!(drum_hits(p, KICK) & 1, 1, "{id}: kick on 1");
                if at.pos % 8 != 7 {
                    assert_eq!(
                        drum_hits(p, SNARE) & (1 << 4 | 1 << 8 | 1 << 12),
                        1 << 8,
                        "{id}: the snare on 3 only"
                    );
                }
                if let Some(t) = track_of(p, PART_BASS) {
                    let on: Vec<usize> = (0..16).filter(|&i| !t.steps[i].is_rest()).collect();
                    assert_eq!(on, [0, 8], "{id}: half-time bass");
                    // The wobble's rate: a beat division at this tempo.
                    let lane = p.lanes[..usize::from(p.n_lanes)]
                        .iter()
                        .find(|l| l.part == PART_BASS && l.id == crate::params::ids::LFO1_RATE)
                        .expect("a wobble lane");
                    let per_beat = lane.from * 60.0 / c.bpm() as f32;
                    assert!(
                        (per_beat - per_beat.round()).abs() < 1e-3 && (1.0..=4.0).contains(&per_beat),
                        "{id}"
                    );
                    rates.insert(per_beat.round() as u32);
                }
            }
        }
        assert_eq!(rates.len(), 4, "every division appears: {rates:?}");
    }

    // REQ: GEN-12
    #[test]
    fn synthwave_has_its_tempo_rock_beat_and_octave_bass() {
        for seed in 1..=8 {
            let id = format!("g3 st=synthwave s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((80..=118).contains(&c.bpm()), "{id}: {}", c.bpm());
            assert!(!bars.is_empty(), "{id}");
            for (at, p) in &bars {
                let kick = drum_hits(p, KICK);
                assert!(ROCK.iter().any(|b| b.kick == kick), "{id}: kick {kick:016b}");
                if at.pos % 8 != 7 {
                    assert_eq!(drum_hits(p, SNARE), 1 << 4 | 1 << 12, "{id}: snare on 2 and 4");
                }
                if let Some(t) = track_of(p, PART_BASS) {
                    for i in (2..16).step_by(4) {
                        assert_eq!(t.steps[i].note, t.steps[i - 2].note + 12, "{id}: octaves");
                    }
                }
            }
        }
    }

    // REQ: GEN-12
    #[test]
    fn italo_has_its_tempo_four_on_the_floor_open_hat_and_octave_bass() {
        for seed in 1..=8 {
            let id = format!("g3 st=italo s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((120..=135).contains(&c.bpm()) && c.swing == 500, "{id}");
            assert!(!bars.is_empty(), "{id}");
            for (at, p) in &bars {
                assert_eq!(drum_hits(p, KICK), 0x1111, "{id}: four on the floor");
                assert_eq!(drum_hits(p, OPEN_HAT) & 0x4444, 0x4444, "{id}: off-beat open hat");
                if at.pos % 8 != 7 {
                    assert_eq!(drum_hits(p, CLAP), 1 << 4 | 1 << 12, "{id}: clap on 2 and 4");
                }
                if let Some(t) = track_of(p, PART_BASS) {
                    for i in (2..16).step_by(4) {
                        assert_eq!(t.steps[i].note, t.steps[i - 2].note + 12, "{id}: octaves");
                    }
                }
            }
        }
    }

    // REQ: GEN-12
    #[test]
    fn acid_has_one_303_line_with_accents_slides_and_an_opening_filter() {
        let (mut accents, mut slides) = (false, false);
        for seed in 1..=8 {
            let id = format!("g3 st=acid s={seed:x}");
            let (c, bars) = main_bars(&id);
            assert!((122..=135).contains(&c.bpm()) && c.bass_patch == 24, "{id}");
            let mut rhythm = None;
            for (at, p) in &bars {
                let Some(t) = track_of(p, PART_BASS) else { continue };
                // One line per track: the same steps (and accents, slides) every bar.
                let shape: Vec<(bool, u8, u8)> = t.steps[..16]
                    .iter()
                    .map(|s| (s.is_rest(), s.velocity, s.gate))
                    .collect();
                assert_eq!(*rhythm.get_or_insert(shape.clone()), shape, "{id}: one pattern");
                assert!(!t.steps[0].is_rest(), "{id}: a note on the downbeat");
                accents |= t.steps[..16].iter().any(|s| !s.is_rest() && s.velocity == 120);
                slides |= t.steps[..16].iter().any(|s| !s.is_rest() && s.gate > 8);
                // The cutoff opens through the section.
                let lane = p.lanes[..usize::from(p.n_lanes)]
                    .iter()
                    .find(|l| l.part == PART_BASS && l.id == crate::params::ids::FILTER_CUTOFF)
                    .expect("a cutoff lane");
                assert!(lane.to > lane.from, "{id}: opening");
                let expect = 200.0 + 2_300.0 * at.pos as f32 / at.len as f32;
                assert!(
                    (lane.from - expect).abs() < 1e-3,
                    "{id}: {} at {}/{}",
                    lane.from,
                    at.pos,
                    at.len
                );
            }
            assert!(rhythm.is_some(), "{id}: the line plays");
        }
        assert!(accents && slides, "accents {accents}, slides {slides}");
    }

    // REQ: GEN-12, GEN-6
    #[test]
    fn no_style_leaves_a_bar_empty_and_electro_pads_are_sparse() {
        let mut pads = [0u32; 2];
        let mut bars_all = [0u32; 2];
        // Every style (house is index 0, electro 2: the pad comparison below).
        for (k, style) in StyleId::ALL.iter().map(|s| s.key()).enumerate() {
            for seed in 1..=12u32 {
                let id = format!("g3 st={style} s={seed:x}");
                let (c, bars) = song(&id);
                for (at, p) in &bars {
                    let notes = p.tracks().iter().any(|t| t.steps[..16].iter().any(|s| !s.is_rest()));
                    // SPEC §13.15.8: the drumless hand-over's breath and the cut-up's whole-bar stop are the only
                    // bars allowed to start nothing.
                    let breath = c.plan().is_breath(p.marker.bar) || c.stop_step(p.marker.bar) == Some(0);
                    assert!(notes || breath, "{id}: bar {} ({:?}) is empty", p.marker.bar, at.kind);
                    if k == 0 || k == 2 {
                        let i = k / 2;
                        pads[i] += u32::from(track_of(p, PART_PAD).is_some());
                        bars_all[i] += 1;
                    }
                }
                let _ = c;
            }
        }
        let share = |i: usize| pads[i] as f32 / bars_all[i] as f32;
        assert!(
            share(1) < share(0) - 0.2,
            "electro pads {} vs house {}",
            share(1),
            share(0)
        );
    }

    // REQ: GEN-12, GEN-6
    #[test]
    fn styles_lean_to_their_templates() {
        let mean = |style: &str| {
            (1..=40u32)
                .map(|s| Composer::new(&TrackId::parse(&format!("g3 st={style} s={s:x} e=50")).unwrap()).bars())
                .sum::<u32>() as f32
                / 40.0
        };
        let (house, electro, trance) = (mean("house"), mean("electro"), mean("trance"));
        assert!(
            electro < house && house < trance,
            "mean bars: electro {electro}, house {house}, trance {trance}"
        );
        // How often a role plays in builds, where the energy rises through the roles' thresholds (over whole tracks
        // the template mix, tested above, hides it; in drops most roles play anyway), over 40 tracks: each style's
        // leanings against House.
        let share = |style: &str, role: crate::generative::arrange::Role| {
            let (mut on, mut all) = (0u32, 0u32);
            for s in 1..=40u32 {
                let c = Composer::new(&TrackId::parse(&format!("g3 st={style} s={s:x} e=50")).unwrap());
                for b in 0..c.bars() {
                    if c.plan().at(b).kind == SectionKind::Build {
                        on += u32::from(c.plan().plays(role, b));
                        all += 1;
                    }
                }
            }
            on as f32 / all as f32
        };
        use crate::generative::arrange::Role;
        assert!(
            share("electro", Role::Perc) > share("house", Role::Perc) + 0.1,
            "electro: more cowbell"
        );
        assert!(
            share("trance", Role::Arp) > share("house", Role::Arp) + 0.1,
            "trance: more arps"
        );
        assert!(
            share("trance", Role::OpenHat) > share("house", Role::OpenHat) + 0.1,
            "trance: the open hat"
        );
    }

    // REQ: GEN-5, GEN-7
    #[test]
    fn a_drop_has_its_roles_in_key_and_in_tempo() {
        let id = TrackId::parse("g3 s=1").unwrap();
        let c = Composer::new(&id);
        assert!((120..=126).contains(&c.bpm()), "house tempo {}", c.bpm());
        let p = bars("g3 s=1");
        assert_eq!(p.len(), 16);
        assert_eq!(p[0].bpm_centi, c.bpm() * 100);
        // A drop: kick, clap and hats (the first three tracks), bass, pad and the rest.
        for part in [PART_BASS, PART_PAD] {
            assert!(track_of(&p[0], part).is_some(), "part {part}");
        }
        // Kick on every beat; 8–12 hats.
        let hits = |t: usize| p[3].tracks[t].steps[..16].iter().filter(|s| !s.is_rest()).count();
        assert_eq!(hits(0), 4);
        assert!((8..=12).contains(&hits(2)));
        // Bass, pad and lead notes are in the track's scale and in their ranges (the pad's is its lowest note).
        let in_key = |n: u8| c.scale.contains((n + 12 - c.key) % 12);
        for bar in &p {
            for (part, range) in [(PART_BASS, 33..=47), (PART_PAD, 52..=76), (PART_LEAD, 60..=84)] {
                for s in track_of(bar, part)
                    .iter()
                    .flat_map(|t| t.steps.iter())
                    .filter(|s| !s.is_rest())
                {
                    assert!(in_key(s.note), "note {} not in key {}", s.note, c.key);
                    assert!(range.contains(&s.note), "part {part}: {} outside {range:?}", s.note);
                }
            }
        }
    }

    // REQ: GEN-9
    #[test]
    fn the_same_id_gives_the_same_bars_and_seeds_differ() {
        let a = bars("g3 s=2a e=70");
        let b = bars("g3 s=2a e=70");
        let same = |x: &Pattern, y: &Pattern| {
            x.bpm_centi == y.bpm_centi
                && x.tracks()
                    .iter()
                    .zip(y.tracks())
                    .all(|(s, t)| s.steps == t.steps && s.part == t.part)
        };
        assert!(a.iter().zip(&b).all(|(x, y)| same(x, y)));
        let others: Vec<Vec<Pattern>> = (0..8).map(|s| bars(&format!("g3 s={s:x}"))).collect();
        let distinct = others
            .iter()
            .enumerate()
            .filter(|(i, x)| !others[..*i].iter().any(|y| same(&x[0], &y[0])))
            .count();
        assert!(distinct >= 6, "only {distinct} of 8 seeds differ");
    }

    // REQ: GEN-3, GEN-12
    #[test]
    fn the_kit_comes_from_the_seed_within_the_styles_ranges() {
        for st in StyleId::ALL {
            let kit =
                |seed: u32| *Composer::new(&TrackId::parse(&format!("g3 st={} s={seed:x}", st.key())).unwrap()).kit();
            let (a, b) = (kit(1), kit(2));
            assert_ne!(a, b, "{}: kits differ between seeds", st.key());
            assert_eq!(a, kit(1), "and repeat");
            let ranges = &st.style().kit;
            for (n, &(id, v)) in a.iter().enumerate() {
                let (lo, hi) = if n < 42 {
                    ranges.params[n / 6][n % 6]
                } else {
                    ranges.drive
                };
                assert!((lo..=hi).contains(&v), "{} {id:?} = {v} not in {lo}..{hi}", st.key());
            }
        }
    }

    // REQ: GEN-5
    #[test]
    fn chaos_changes_the_generators() {
        let at = |c: u32| bars(&format!("g3 s=9 c={c}"));
        let (calm, mid, wild) = (at(0), at(50), at(100));
        // Hats (track 2): fixed at chaos 0; changing from bar to bar at 50 (automaton) and 100 (logistic map).
        let hat_variety = |p: &[Pattern]| {
            let mut seen: Vec<[Step; 16]> = Vec::new();
            for bar in p {
                let mut h = [Step::REST; 16];
                h.copy_from_slice(&bar.tracks[2].steps[..16]);
                if !seen.contains(&h) {
                    seen.push(h);
                }
            }
            seen.len()
        };
        assert_eq!(hat_variety(&calm), 1);
        assert!(hat_variety(&mid) >= 3, "automaton hats: {}", hat_variety(&mid));
        assert!(hat_variety(&wild) >= 8, "logistic hats: {}", hat_variety(&wild));
        // Bass: one pitch per bar when calm; a walk above chaos 40.
        let pitches = |p: &Pattern| {
            let t = track_of(p, PART_BASS).unwrap();
            let mut n: Vec<u8> = t.steps[..16].iter().filter(|s| !s.is_rest()).map(|s| s.note).collect();
            n.sort_unstable();
            n.dedup();
            n.len()
        };
        assert!(calm.iter().all(|p| pitches(p) == 1));
        assert!(wild.iter().any(|p| pitches(p) > 1));
        // Lead (second half): another melody when wild.
        let lead = |p: &[Pattern]| -> Vec<u8> {
            p[8..]
                .iter()
                .flat_map(|b| {
                    track_of(b, PART_LEAD).unwrap().steps[..16]
                        .iter()
                        .map(|s| s.note)
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        assert_ne!(lead(&calm), lead(&wild));
        // Still in key, whatever the chaos.
        let w = Composer::new(&TrackId::parse("g3 s=9 c=100").unwrap());
        for bar in &wild {
            for part in [PART_BASS, PART_LEAD] {
                for st in track_of(bar, part)
                    .iter()
                    .flat_map(|t| t.steps[..16].iter())
                    .filter(|s| !s.is_rest())
                {
                    assert!(w.scale.contains((st.note + 12 - w.key) % 12), "note {}", st.note);
                }
            }
        }
    }

    // REQ: GEN-5
    #[test]
    fn the_lead_uses_all_four_melody_generators_by_chaos() {
        let gens = |c: u32| -> Vec<LeadGen> {
            (0..40u32)
                .map(|s| Composer::new(&TrackId::parse(&format!("g3 s={s:x} c={c}")).unwrap()).lead_generator())
                .collect()
        };
        let (calm, mid, wild) = (gens(0), gens(50), gens(100));
        for g in [LeadGen::Pink, LeadGen::LSystem, LeadGen::Henon, LeadGen::Orbit] {
            assert!(mid.contains(&g), "{g:?} never chosen at chaos 50");
        }
        assert!(!calm.contains(&LeadGen::Henon) && !wild.contains(&LeadGen::Pink));
        // Every generator's lead plays notes, in the lead's range.
        for (s, c) in [(0, 0), (1, 50), (2, 100), (3, 50), (4, 0), (5, 100)] {
            let p = bars(&format!("g3 s={s:x} c={c}"));
            let notes: Vec<u8> = p[8..]
                .iter()
                .flat_map(|b| track_of(b, PART_LEAD).unwrap().steps[..16].to_vec())
                .filter(|st| !st.is_rest())
                .map(|st| st.note)
                .collect();
            assert!(
                !notes.is_empty() && notes.iter().all(|n| (60..=84).contains(n)),
                "{notes:?}"
            );
        }
    }

    // REQ: GEN-8
    #[test]
    fn the_tempo_is_known_without_building_the_track() {
        for id in [
            "g3 s=1",
            "g3 st=dnb s=2 e=90",
            "g3 st=synthwave s=3 e=10 t=80-90",
            "g3 st=acid s=ff e=0",
        ] {
            let id = TrackId::parse(id).unwrap();
            assert_eq!(Composer::tempo_of(&id), Composer::new(&id).bpm(), "{id:?}");
        }
    }

    /// House with none of G3's variations, and with one of them always.
    const PLAIN: Style = Style {
        generated: 0,
        substitute: 0,
        half_time: 0,
        lift: 0,
        relative: 0,
        pedal_bass: 0,
        inversions: 0,
        ..super::super::style::HOUSE
    };
    static NONE: Style = PLAIN;
    static HALF: Style = Style {
        half_time: 100,
        ..PLAIN
    };
    static SWAP: Style = Style {
        substitute: 100,
        ..PLAIN
    };
    static RELATIVE: Style = Style { relative: 100, ..PLAIN };
    static PEDAL: Style = Style {
        pedal_bass: 100,
        ..PLAIN
    };
    static INVERT: Style = Style {
        inversions: 100,
        ..PLAIN
    };
    static LIFT: Style = Style { lift: 100, ..PLAIN };
    static GENERATE: Style = Style {
        generated: 100,
        ..PLAIN
    };

    /// Track `seed` (house, default mood) composed with `a` and with `b`.
    fn pair(seed: u32, a: &'static Style, b: &'static Style) -> (Composer, Composer) {
        let id = TrackId::parse(&format!("g3 s={seed:x}")).unwrap();
        (
            Composer::build_styled(&id, a, false),
            Composer::build_styled(&id, b, false),
        )
    }

    // REQ: GEN-7
    #[test]
    fn g3_variations_each_do_what_they_say() {
        let calm = |k| matches!(k, SectionKind::Intro | SectionKind::Groove | SectionKind::Breakdown);
        let (mut halved, mut swapped, mut relative, mut inverted, mut lifted, mut generated) = (0, 0, 0, 0, 0, 0);
        for seed in 0..30u32 {
            // Half time: a calm section's bar has the chord the plain track has at half its position.
            let (plain, half) = pair(seed, &NONE, &HALF);
            for b in 0..plain.bars {
                let at = plain.plan.at(b);
                let want = if calm(at.kind) {
                    plain.chord_at(b - at.pos + at.pos / 2)
                } else {
                    plain.chord_at(b)
                };
                // (A build's last bar and the section starts are the same either way.)
                assert_eq!(half.chord_at(b).degree, want.degree, "seed {seed} bar {b}");
                halved += usize::from(half.chord_at(b) != plain.chord_at(b));
            }
            // Substitution: in a later phrase one of the 6th and 7th bars moves a third, to a chord that isn't
            // diminished; nothing else changes.
            let (plain, swap) = pair(seed, &NONE, &SWAP);
            for b in 0..plain.bars {
                let (at, p, q) = (plain.plan.at(b), plain.chord_at(b), swap.chord_at(b));
                if p.degree == q.degree {
                    continue;
                }
                swapped += 1;
                assert!(
                    (at.pos / 8) % 2 == 1 && [5, 6].contains(&(at.pos % 8)),
                    "seed {seed} bar {b}"
                );
                assert!(
                    [2, 5].contains(&(q.degree - p.degree).rem_euclid(7)),
                    "seed {seed} bar {b}"
                );
                assert_eq!(
                    harmony::triad(&swap.scale, q.degree)[2],
                    7,
                    "seed {seed} bar {b}: not diminished"
                );
            }
            // The relative major: a breakdown's chords are a major progression from the third degree.
            let (plain, rel) = pair(seed, &NONE, &RELATIVE);
            for b in 0..plain.bars {
                let at = plain.plan.at(b);
                if at.kind == SectionKind::Breakdown && rel.chord_at(b) != plain.chord_at(b) {
                    relative += 1;
                    let d = (rel.chord_at(b).degree - 2).rem_euclid(7) as i8;
                    let majors = super::super::style::HOUSE.major_progressions;
                    assert!(
                        majors.iter().any(|p| p[(at.pos % 8) as usize] == d),
                        "seed {seed} bar {b}"
                    );
                    assert_eq!(harmony::triad(&rel.scale, 2), [0, 4, 7], "III is major");
                } else {
                    assert_eq!(rel.chord_at(b), plain.chord_at(b), "seed {seed} bar {b}");
                }
            }
            // Pedal: the bass stays on the home root through every build.
            let (plain, pedal) = pair(seed, &NONE, &PEDAL);
            for b in 0..plain.bars {
                let (at, p, q) = (plain.plan.at(b), plain.chord_at(b), pedal.chord_at(b));
                assert_eq!(p.bass, p.degree, "plain: the root in the bass");
                let want = if at.kind == SectionKind::Build { 0 } else { p.degree };
                assert_eq!((q.degree, q.bass), (p.degree, want), "seed {seed} bar {b}");
            }
            // Inversions: in calm sections the bass is the chord tone (root, third, fifth) nearest home.
            let (plain, inv) = pair(seed, &NONE, &INVERT);
            for b in 0..plain.bars {
                let (at, q) = (plain.plan.at(b), inv.chord_at(b));
                let near = |d: i32| d.rem_euclid(7).min(7 - d.rem_euclid(7));
                if calm(at.kind) {
                    // (The tones the chord has: a minor 9 has no fifth.)
                    let tones: Vec<i32> = [0, 2, 4]
                        .iter()
                        .filter(|k| q.kind.degrees().contains(k))
                        .map(|k| (q.degree + k) % 7)
                        .collect();
                    assert!(tones.contains(&q.bass), "seed {seed} bar {b}: {q:?}");
                    assert!(
                        tones.iter().all(|&t| near(q.bass) <= near(t)),
                        "seed {seed} bar {b}: {q:?}"
                    );
                    inverted += usize::from(q.bass != q.degree);
                } else {
                    assert_eq!(q.bass, q.degree);
                }
            }
            // The lift: from the last drop's first bar on, the key is 1 or 2 semitones up; before it, unchanged.
            let (plain, lift) = pair(seed, &NONE, &LIFT);
            let drops: Vec<u32> = (0..plain.bars)
                .filter(|&b| plain.plan.at(b).kind == SectionKind::Drop && plain.plan.at(b).pos == 0)
                .collect();
            for b in 0..plain.bars {
                let up = (lift.chord_at(b).key + 12 - plain.key) % 12;
                match drops.as_slice() {
                    [.., last] if drops.len() >= 2 && b >= *last => {
                        assert!([1, 2].contains(&up), "seed {seed} bar {b}: {up}");
                        lifted += 1;
                    }
                    _ => assert_eq!(up, 0, "seed {seed} bar {b}"),
                }
            }
            // Generated progressions start on the home chord; some aren't any of the style's.
            let (_, gen_) = pair(seed, &NONE, &GENERATE);
            assert!(gen_.progs.iter().all(|p| p[0] == 0));
            generated += gen_.progs.iter().filter(|p| !PLAIN.progressions.contains(p)).count();
        }
        for (what, n) in [
            ("halved", halved),
            ("swapped", swapped),
            ("relative", relative),
            ("inverted", inverted),
            ("lifted", lifted),
            ("generated", generated),
        ] {
            assert!(n >= 10, "{what}: {n}");
        }
    }

    // REQ: GEN-7
    #[test]
    fn styles_have_many_progressions_and_sections_vary_the_harmony() {
        use super::super::style::StyleId;
        // Every style: at least 8 minor progressions, some of them 8-bar phrases, all in the scale's 7 degrees, and
        // colours; the styles whose moods reach the major family (darkness under 50) have their own major ones.
        for st in StyleId::ALL {
            let s = st.style();
            assert!(s.progressions.len() >= 8, "{st:?}");
            assert!(
                s.progressions.iter().any(|p| p[..4] != p[4..]),
                "{st:?}: an 8-bar phrase"
            );
            let all = s.progressions.iter().chain(s.major_progressions);
            assert!(all.flatten().all(|d| (0..7).contains(d)), "{st:?}");
            assert!(!s.colours.is_empty(), "{st:?}");
            if s.min_darkness < 50 {
                assert!(s.major_progressions.len() >= 6, "{st:?}");
            }
        }
        // 40 house tracks: breakdowns mostly move through other roots than the drops; every build ends on a sus4 over
        // the fifth degree (where the scale allows it) unless the track sits on a pedal; sections take several
        // colours, each one that suits its chord.
        let (mut with_breakdown, mut differ, mut builds) = (0, 0, 0);
        let mut kinds = Vec::new();
        for seed in 0..40u32 {
            let c = Composer::new(&TrackId::parse(&format!("g3 s={seed:x}")).unwrap());
            let roots = |kind: SectionKind| -> Option<Vec<i32>> {
                let first = (0..c.bars).find(|&b| c.plan.at(b).kind == kind)?;
                Some((first..first + 8).map(|b| c.chord_at(b).degree).collect())
            };
            if let (Some(bd), Some(drop)) = (roots(SectionKind::Breakdown), roots(SectionKind::Drop)) {
                with_breakdown += 1;
                differ += usize::from(bd != drop);
            }
            for b in 0..c.bars {
                let at = c.plan.at(b);
                let BarChord { degree, kind, .. } = c.chord_at(b);
                assert_eq!(
                    kind.fit(&c.scale, degree),
                    kind,
                    "seed {seed} bar {b}: {kind:?} on {degree}"
                );
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
                if at.kind == SectionKind::Build && at.pos + 1 == at.len && !c.pedal {
                    builds += 1;
                    assert_eq!(
                        (degree, kind),
                        (4, ChordKind::Sus4.fit(&c.scale, 4)),
                        "seed {seed} bar {b}"
                    );
                    // The drop starts its progression from the top.
                    let next = c.chord_at(b + 1);
                    assert_eq!(next.degree, i32::from(c.progs[0][0]), "seed {seed} bar {}", b + 1);
                }
            }
        }
        assert!(
            with_breakdown >= 10 && builds >= 10,
            "{with_breakdown} breakdowns, {builds} builds"
        );
        assert!(
            differ * 2 >= with_breakdown,
            "{differ} of {with_breakdown} breakdowns differ from their drop"
        );
        assert!(kinds.len() >= 4, "{kinds:?}");
    }

    // REQ: GEN-7
    #[test]
    fn notes_are_in_the_scale_chord_tones_on_the_beat_and_pads_move_little() {
        // A 16-bar loop and whole tracks (their breakdowns, builds and coloured sections too).
        for (id, whole) in [
            ("g3 s=1", false),
            ("g3 s=2 d=10 e=40", false),
            ("g3 s=3 d=90 c=80", false),
            ("g3 st=techno s=4 c=60 e=90", false),
            ("g3 s=5 d=60 n=80", false),
            ("g3 s=1", true),
            ("g3 s=2 d=10 e=40", true),
            ("g3 st=trance s=6", true),
            ("g3 st=synthwave s=7 d=10", true),
            ("g3 st=dnb s=8 d=40", true),
            ("g3 st=metal s=9", true),
            ("g3 st=metal s=a e=90 c=80", true),
            ("g3 st=dubtechno s=b", true),
            ("g3 st=garage s=c", true),
            ("g3 st=lofi s=e c=60", true),
            ("g3 st=reggae s=1", true),
            ("g3 st=ska s=2", true),
            ("g3 st=funk s=3", true),
            ("g3 st=berlin s=4", true),
            ("g3 st=blues s=5", true),
            ("g3 st=afro s=6", true),
            ("g3 st=latin s=7", true),
            ("g3 st=baroque s=8", true),
            ("g3 st=triphop s=9", true),
            ("g3 st=psytrance s=a", true),
            ("g3 st=jungle s=b", true),
            ("g3 st=latin s=5 c=70", true),
            ("g3 st=blues s=6 d=80", true),
        ] {
            let id = TrackId::parse(id).unwrap();
            let make = || {
                if whole {
                    Composer::new(&id)
                } else {
                    Composer::loop16(&id)
                }
            };
            let c = make();
            let p = all_bars(make());
            let id = &format!("{id:?}");
            let _ = c.key;
            let mut last_pad: Option<Vec<u8>> = None;
            for (b, bar) in p.iter().enumerate() {
                let ch = c.chord_at(b as u32);
                let rel = |n: u8| (n + 12 - ch.key % 12) % 12;
                let (pcs, n) = harmony::chord_pitch_classes(&c.scale, ch.key, ch.degree, ch.kind);
                let chord_tone = |note: u8| pcs[..n].contains(&(note % 12));
                for part in [PART_BASS, PART_LEAD, PART_PAD, PART_ARP] {
                    let Some(t) = track_of(bar, part) else { continue };
                    for (i, st) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        // `Style::passing` (metal, SPEC §13.15.6): chromatic notes on weak steps only.
                        let passing = c.style.passing && super::super::riff::is_weak(i as u8, c.meter);
                        assert!(
                            c.scale.contains(rel(st.note)) || passing,
                            "{id} bar {b} part {part}: {} not in scale",
                            st.note
                        );
                        // Metal's riff (the arp) moves its power chords through the scale, also on the beat.
                        let riff = part == PART_ARP && c.bass_idiom == BassIdiom::Riff;
                        if i % 4 == 0 && part != PART_BASS && !riff {
                            assert!(
                                chord_tone(st.note),
                                "{id} bar {b} part {part} step {i}: {} not a chord tone",
                                st.note
                            );
                        }
                    }
                }
                if let Some(t) = track_of(bar, PART_PAD) {
                    // The chord's first hit (a comping rhythm may start after the beat).
                    let root = t.steps[..16].iter().find(|s| !s.is_rest()).unwrap().note;
                    let mut v: Vec<u8> = bar.chords[0]
                        .iter()
                        .filter(|&&x| x != NO_INTERVAL)
                        .map(|&x| (i16::from(root) + i16::from(x)) as u8)
                        .collect();
                    v.sort_unstable();
                    assert!(v.iter().all(|&x| chord_tone(x)), "{id} bar {b}: pad {v:?}");
                    // SPEC §13.7: a close voicing in 52–76 with the least movement from the last pad chord (where the
                    // range's edge allows less than G1's typical ≤ 7: Gm7 → Cm7 at its bottom takes 8). A cap as a
                    // sanity check: a voicing spread over two octaves moved 23–28 (the add9 bug).
                    let (want, wn) = harmony::voice(&pcs[..n], last_pad.as_deref());
                    assert_eq!(
                        v,
                        want[..wn],
                        "{id} bar {b}: pad {v:?}, least movement {:?}",
                        &want[..wn]
                    );
                    if let Some(prev) = &last_pad
                        && prev.len() == v.len()
                    {
                        let moved: i32 = v
                            .iter()
                            .zip(prev)
                            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                            .sum();
                        assert!(
                            moved <= 16,
                            "{id} bar {b}: pad moved {moved} semitones {prev:?} → {v:?}"
                        );
                    }
                    last_pad = Some(v);
                }
            }
        }
    }

    // REQ: GEN-8
    #[test]
    fn voice_limits_keep_the_cpu_rule() {
        use crate::params::ids;
        for s in 0..20u32 {
            for dear in [false, true] {
                let mut c = Composer::new(&TrackId::parse(&format!("g3 s={s:x} n=90 e=90")).unwrap());
                // Every melodic patch a wavetable (the dearest), or a factory-like mix.
                c.learn(|p| {
                    Some((
                        if p == DRUM_KIT {
                            EngineKind::Drum
                        } else if p == RISER {
                            // A fixed patch: factory 008, subtractive.
                            EngineKind::Sub
                        } else if dear {
                            EngineKind::Wavetable
                        } else {
                            [EngineKind::Sub, EngineKind::Fm, EngineKind::Wavetable][usize::from(p) % 3]
                        },
                        2_000.0,
                    ))
                });
                let set = c.setup();
                let total: u32 = (0..6u8)
                    .map(|part| {
                        let v = set
                            .iter()
                            .find(|x| x.0 == part && x.1 == ids::PART_MAX_VOICES)
                            .unwrap()
                            .2 as u32;
                        v * c.costs[usize::from(part)]
                    })
                    .sum();
                assert!(total <= VOICE_BUDGET, "seed {s} (dear {dear}): {total}");
                // Never below the minimums.
                assert!(set.iter().filter(|x| x.1 == ids::PART_MAX_VOICES).all(|x| x.2 >= 1.0));
                assert!(c.cutoffs.iter().all(|&x| x == 2_000.0), "cutoffs learned");
            }
        }
    }

    // REQ: GEN-6
    #[test]
    fn a_snare_roll_leads_into_every_drop_and_the_kick_rests_in_breakdowns() {
        for s in 0..6u32 {
            let mut c = Composer::new(&TrackId::parse(&format!("g3 s={s:x} e=70")).unwrap());
            let plan = *c.plan();
            let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
            let mut bar = 0;
            while c.next_bar(&mut p, &mut loads) {
                let at = plan.at(bar);
                let roll = p
                    .tracks()
                    .iter()
                    .any(|t| t.steps[..16].iter().all(|st| st.note == SNARE));
                let before_drop = at.next == Some(SectionKind::Drop) && at.pos + 1 == at.len;
                assert_eq!(roll, before_drop, "seed {s} bar {bar} ({:?})", at.kind);
                if at.kind == SectionKind::Breakdown {
                    assert!(
                        !p.tracks().iter().any(|t| t.steps.iter().any(|st| st.note == KICK)),
                        "bar {bar}"
                    );
                }
                bar += 1;
            }
            assert_eq!(bar, plan.bars());
        }
    }

    // REQ: GEN-12
    #[test]
    fn house_and_techno_differ_in_tempo_bass_and_pads() {
        for seed in 0..8u32 {
            let house = Composer::new(&TrackId::parse(&format!("g3 st=house s={seed:x}")).unwrap());
            let techno = Composer::new(&TrackId::parse(&format!("g3 st=techno s={seed:x}")).unwrap());
            assert!((120..=126).contains(&house.bpm()) && (126..=134).contains(&techno.bpm()));
            // Techno's kick is longer and more driven (ranges don't overlap).
            assert!(techno.kit()[1].1 >= house.kit()[1].1 && techno.kit()[42].1 >= house.kit()[42].1);
        }
        // Bass: 4 off-beat notes (house) or the 12 16ths between kicks (techno).
        let notes = |id: &str| {
            let p = bars(id);
            track_of(&p[0], PART_BASS).unwrap().steps[..16]
                .iter()
                .filter(|s| !s.is_rest())
                .count()
        };
        assert_eq!((notes("g3 st=house s=5"), notes("g3 st=techno s=5")), (4, 12));
        // Pads: every bar in house, about 30 % of bars in techno.
        let pad_bars: usize = (0..8)
            .map(|s| {
                bars(&format!("g3 st=techno s={s:x}"))
                    .iter()
                    .filter(|p| track_of(p, PART_PAD).is_some())
                    .count()
            })
            .sum();
        assert!(
            (20..=60).contains(&pad_bars),
            "{pad_bars} of 128 techno bars with a pad"
        );
    }

    // ── PLAN M9.1: sound sets, drumless styles, ambient, minimal, eurodance (SPEC §13.15.8) ──────────────────────

    /// House without its General MIDI lists: every role maps its engine patch, as before M9.1.
    const PLAIN_HOUSE: Style = Style {
        gm: super::super::style::GmLists::NONE,
        ..super::super::style::HOUSE
    };

    fn lanes_of(p: &Pattern) -> &[crate::seq::pattern::Lane] {
        &p.lanes[..usize::from(p.n_lanes)]
    }

    // REQ: GEN-14
    #[test]
    fn font_programs_come_from_each_styles_lists() {
        // 500 tracks per style: every program on a role's list appears, none off it.
        for st in StyleId::ALL {
            let g = &st.style().gm;
            let lists = [
                (PART_DRUMS, g.kit),
                (PART_BASS, g.bass),
                (PART_LEAD, g.lead),
                (PART_PAD, g.pad),
                (PART_ARP, g.arp),
                (PART_FX, g.fx),
            ];
            let mut seen = [[false; 128]; NUM_PARTS];
            for seed in 0..500u32 {
                let gm = Composer::gm_choice(seed, st.style());
                for &(part, list) in &lists {
                    match gm[usize::from(part)] {
                        Some(p) => {
                            assert!(list.contains(&p), "{st:?} part {part}: {p} not on its list");
                            seen[usize::from(part)][usize::from(p)] = true;
                        }
                        None => assert!(list.is_empty(), "{st:?} part {part}"),
                    }
                }
            }
            for &(part, list) in &lists {
                for &p in list {
                    assert!(
                        seen[usize::from(part)][usize::from(p)],
                        "{st:?} part {part}: {p} never chosen"
                    );
                }
            }
        }
        // `program` gives the choice whatever patch the part loads; the drums' kit too.
        let id = TrackId::parse("g3 st=eurodance s=9").unwrap();
        let c = Composer::new(&id);
        for (part, list) in [(PART_DRUMS, EURODANCE_GM.kit), (PART_LEAD, EURODANCE_GM.lead)] {
            assert!(list.contains(&c.program(part, 3)) && c.program(part, 3) == c.program(part, 30));
        }
    }

    const EURODANCE_GM: super::super::style::GmLists = super::super::style::EURODANCE.gm;

    // REQ: GEN-14
    #[test]
    fn an_empty_list_maps_the_patch_and_the_lists_never_move_the_events() {
        use crate::midi::smf::factory_program;
        let id = TrackId::parse("g3 s=5 e=70").unwrap();
        let plain = Composer::build_styled(&id, &PLAIN_HOUSE, false);
        for part in 0..NUM_PARTS as u8 {
            for index in [0u8, 7, 18, 32] {
                assert_eq!(plain.program(part, index), factory_program(index), "part {part}");
            }
        }
        // House with and without its lists: the same bars, note for note (a sound set never changes the events).
        let with = all_bars(Composer::build_styled(&id, &super::super::style::HOUSE, false));
        let without = all_bars(Composer::build_styled(&id, &PLAIN_HOUSE, false));
        assert_eq!(with.len(), without.len());
        assert!(
            with.iter()
                .zip(&without)
                .all(|(a, b)| format!("{a:?}") == format!("{b:?}"))
        );
    }

    /// Note-ons per part (part, bar, note, velocity, step) of a whole track, as written.
    fn notes(bars: &[(crate::generative::arrange::At, Pattern)]) -> Vec<(u8, u32, u8, u8, Step)> {
        let mut out = Vec::new();
        for (_, p) in bars {
            for t in p.tracks() {
                for st in t.steps[..16].iter().filter(|s| !s.is_rest()) {
                    out.push((t.part, p.marker.bar, st.note, st.velocity, *st));
                }
            }
        }
        out
    }

    // REQ: GEN-13
    #[test]
    fn drumless_styles_play_no_drums_and_hand_over_with_a_breath() {
        let mut ambient_tracks = 0;
        for style in ["minimal", "ambient"] {
            for seed in 1..=30u32 {
                let id = format!("g3 st={style} s={seed:x}");
                let (c, bars) = song(&id);
                if c.soft.is_some() {
                    continue;
                }
                ambient_tracks += u32::from(style == "ambient");
                assert!(notes(&bars).iter().all(|n| n.0 != PART_DRUMS), "{id}: a note on part 1");
                // No bar empty but the last, the breath: nothing starts there.
                let last = bars.len() as u32 - 1;
                for (at, p) in &bars {
                    let starts = p.tracks().iter().any(|t| t.steps[..16].iter().any(|s| !s.is_rest()));
                    assert_eq!(
                        starts,
                        p.marker.bar != last,
                        "{id}: bar {} ({:?})",
                        p.marker.bar,
                        at.kind
                    );
                }
                // The bar before it: the pad alone (whatever else is left only releases), on the home chord.
                let hold = &bars[bars.len() - 2].1;
                assert!(
                    hold.tracks()
                        .iter()
                        .filter(|t| t.steps[..16].iter().any(|s| !s.is_rest()))
                        .all(|t| t.part == PART_PAD),
                    "{id}: the hold is the pad's"
                );
                assert_eq!(c.chord_at(last - 1).degree, 0, "{id}: home");
            }
        }
        assert!(
            ambient_tracks >= 10,
            "{ambient_tracks} ambient tracks without the soft beat"
        );
        // The next track's patches load at its bar 0, which follows the breath: in an endless chain the loads come
        // only in that bar (one bar ahead), never while the outro's chord is held.
        let mut c = Composer::new(&TrackId::parse("g3 st=minimal s=3").unwrap());
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        let mut with_loads = Vec::new();
        while c.next_bar(&mut p, &mut loads) {
            if loads.iter().any(|l| l.is_some()) {
                with_loads.push(p.marker.bar);
            }
        }
        assert_eq!(with_loads, [0]);
        assert!(c.plan().is_breath(c.bars() - 1) && !c.plan().is_breath(c.bars() - 2));
    }

    // REQ: GEN-13
    #[test]
    fn ambient_drifts_in_layers_over_pedals_with_fragments_and_space() {
        use crate::generative::arrange::{DRIFT_TEMPLATES, FADE, LAYERS};
        use crate::params::ids;
        let sums: Vec<u32> = DRIFT_TEMPLATES
            .iter()
            .map(|t| t.iter().map(|s| u32::from(s.1)).sum())
            .collect();
        assert_eq!(sums, [128, 104]);
        let (mut soft, mut free, mut lydian, mut templates) = (0, 0, 0, [false; 2]);
        for seed in 1..=24u32 {
            let id = format!("g3 st=ambient s={seed:x} d={}", if seed % 2 == 0 { 20 } else { 70 });
            let (c, bars) = song(&id);
            let plan = c.plan();
            templates[usize::from(plan.bars() == 104)] = true;
            assert!((60..=90).contains(&c.bpm()), "{id}: {} BPM", c.bpm());
            let part_of = |k: usize| match LAYERS[k] {
                Role::Bass => PART_BASS,
                Role::Lead => PART_LEAD,
                Role::Pad => PART_PAD,
                _ => PART_ARP,
            };
            // Layers: in a rise at most one enters per 8 bars, and its expression lane rises over ≥ 8 bars; in an
            // ebb at most one leaves per 8 bars, the drone last.
            for b in 1..plan.bars() {
                let at = plan.at(b);
                let entering: Vec<usize> = (0..4)
                    .filter(|&k| plan.layer(k, b).is_some() && plan.layer(k, b - 1).is_none())
                    .collect();
                if at.kind == SectionKind::Rise {
                    assert!(
                        entering.len() <= 1 && (entering.is_empty() || at.pos % 8 == 0),
                        "{id} bar {b}"
                    );
                    for &k in &entering {
                        let ramp: Vec<f32> = (b..b + FADE)
                            .map(|x| {
                                let lane = lanes_of(&bars[x as usize].1)
                                    .iter()
                                    .find(|l| l.part == part_of(k) && l.id == ids::PART_EXPRESSION)
                                    .copied();
                                lane.map_or(-1.0, |l| l.to)
                            })
                            .collect();
                        assert!(
                            ramp.windows(2).all(|w| w[1] > w[0]) && ramp[0] > 0.0,
                            "{id} bar {b}: {ramp:?}"
                        );
                    }
                }
            }
            for (s, &(kind, len)) in plan.sections().iter().enumerate() {
                if kind != SectionKind::Ebb {
                    continue;
                }
                let start: u32 = plan.sections()[..s].iter().map(|x| u32::from(x.1)).sum();
                let gone = |k: usize| (start..start + u32::from(len)).find(|&b| plan.layer(k, b).is_none());
                let mut left: Vec<(u32, usize)> = (0..4).filter_map(|k| gone(k).map(|b| (b, k))).collect();
                left.sort();
                assert!(
                    left.windows(2).all(|w| w[1].0 >= w[0].0 + 8),
                    "{id}: one by one {left:?}"
                );
                if let Some(drone) = left.iter().position(|x| x.1 == 0) {
                    assert_eq!(drone + 1, left.len(), "{id}: the drone last {left:?}");
                }
                assert!(gone(1).is_none(), "{id}: the pad stays through the ebb");
            }
            // Chords change only every 4 bars at most; the bass holds one note (the pedal) a section.
            let mut last = c.chord_at(0);
            for b in 1..plan.bars() {
                let ch = c.chord_at(b);
                if (ch.degree, ch.kind) != (last.degree, last.kind) {
                    assert_eq!(b % 4, 0, "{id}: chord change at bar {b}");
                }
                last = ch;
            }
            let all = notes(&bars);
            for (s, _) in plan.sections().iter().enumerate() {
                let drones: Vec<u8> = all
                    .iter()
                    .filter(|n| n.0 == PART_BASS && plan.at(n.1).section == s)
                    .map(|n| n.2)
                    .collect();
                assert!(drones.len() <= 1, "{id}: section {s} drone notes {drones:?}");
            }
            // Fragments: at most 5 notes in any 4 bars.
            for w in 0..plan.bars() / 4 {
                let n = all.iter().filter(|n| n.0 == PART_LEAD && n.1 / 4 == w).count();
                assert!(n <= 5, "{id}: {n} lead notes in bars {}–{}", 4 * w, 4 * w + 3);
            }
            // The soft beat: quiet, and in floats only.
            if c.soft.is_some() {
                soft += 1;
                for n in all.iter().filter(|n| n.0 == PART_DRUMS) {
                    assert!(n.3 <= 50 && plan.at(n.1).kind == SectionKind::Float, "{id}: {n:?}");
                }
                assert!(all.iter().any(|n| n.0 == PART_DRUMS));
            }
            // Free time: the fragments and texture off the grid, tied.
            if c.free {
                free += 1;
                for n in all.iter().filter(|n| n.0 == PART_LEAD || n.0 == PART_ARP) {
                    assert!(n.4.offset != 0 && n.4.flags & TIE != 0, "{id}: {n:?}");
                }
            }
            // Space: reverb sends 0.6 or more on every layer at bar 0, delay on the fragments and texture.
            let l0 = lanes_of(&bars[0].1);
            for part in [PART_BASS, PART_LEAD, PART_PAD, PART_ARP] {
                assert!(
                    l0.iter()
                        .any(|l| l.part == part && l.id == ids::PART_SEND_REVERB && l.from >= 0.6),
                    "{id}: reverb on part {part}"
                );
            }
            // Every note in the mode (pad chords too).
            lydian += u32::from(c.scale == crate::generative::harmony::LYDIAN);
            for (_, p) in &bars {
                for t in p.tracks() {
                    for st in t.steps[..16].iter().filter(|s| !s.is_rest()) {
                        let mut ns = vec![st.note];
                        if st.chord > 0 {
                            let ch = p.chords[usize::from(st.chord) - 1];
                            ns.extend(
                                ch.iter()
                                    .filter(|&&i| i != NO_INTERVAL)
                                    .map(|&i| (st.note as i8 + i) as u8),
                            );
                        }
                        for n in ns.into_iter().filter(|_| t.part != PART_DRUMS && t.part != PART_FX) {
                            assert!(c.scale.contains((n + 12 - c.key) % 12), "{id}: {n} not in the mode");
                        }
                    }
                }
            }
        }
        assert!(templates == [true, true], "both drift templates");
        assert!((3..=18).contains(&soft), "{soft} of 24 with the soft beat");
        assert!(free >= 3, "{free} of 24 in free time");
        assert!(lydian >= 2, "{lydian} lydian tracks");
    }

    // REQ: GEN-13
    #[test]
    fn minimal_has_its_figures_ground_bass_pulse_and_swells() {
        use crate::params::ids;
        for seed in 1..=8u32 {
            let id = format!("g3 st=minimal s={seed:x}");
            let (c, bars) = song(&id);
            assert!((96..=144).contains(&c.bpm()));
            assert!(c.plan().drumless() && c.bass_idiom == BassIdiom::Ground);
            let mut grew = false;
            for (at, p) in &bars {
                // The ground: stepwise (a tone at most between neighbours, octaves aside).
                if let Some(t) = track_of(p, PART_BASS) {
                    let ns: Vec<u8> = t.steps[..16].iter().filter(|s| !s.is_rest()).map(|s| s.note).collect();
                    assert!(ns.len() == 4 || ns.len() == 8, "{id}: {ns:?}");
                    for w in ns.windows(2) {
                        let d = (i16::from(w[1]) - i16::from(w[0])).rem_euclid(12);
                        assert!(d.min(12 - d) <= 2, "{id} bar {}: {ns:?}", p.marker.bar);
                    }
                }
                // The arp figure on every 16th, the lead's on every 8th, the pad's pulse on 8ths (not in the hold).
                if let Some(t) = track_of(p, PART_ARP) {
                    assert!(t.steps[..16].iter().all(|s| !s.is_rest()), "{id}");
                }
                if let Some(t) = track_of(p, PART_LEAD) {
                    assert!(t.steps[..16].iter().step_by(2).all(|s| !s.is_rest()));
                }
                if let Some(t) = track_of(p, PART_PAD)
                    && !c.plan().is_hold(p.marker.bar)
                {
                    assert_eq!(t.steps[..16].iter().filter(|s| !s.is_rest()).count(), 8, "{id}: pulse");
                }
                // Addition: a figure longer than the bar's 16 steps shows as the second half differing from the first.
                if let Some(t) = track_of(p, PART_ARP)
                    && at.pos > 0
                {
                    grew |= t.steps[..8]
                        .iter()
                        .map(|s| s.note)
                        .ne(t.steps[8..16].iter().map(|s| s.note));
                }
            }
            assert!(grew, "{id}: the arp's figure grows");
            // Swells: each section's expression rises to its middle, then falls.
            for (s, &(_, len)) in c.plan().sections().iter().enumerate() {
                let curve: Vec<f32> = bars
                    .iter()
                    .filter(|(at, p)| at.section == s && !c.plan().is_breath(p.marker.bar))
                    .filter_map(|(_, p)| {
                        lanes_of(p)
                            .iter()
                            .find(|l| l.part == PART_PAD && l.id == ids::PART_EXPRESSION)
                            .map(|l| l.from)
                    })
                    .collect();
                let peak = curve.iter().cloned().fold(0.0, f32::max);
                assert!(
                    curve[0] < peak && *curve.last().unwrap() < peak,
                    "{id}: section {s} ({len}) {curve:?}"
                );
            }
        }
    }

    // REQ: GEN-13
    #[test]
    fn eurodance_has_its_tempo_four_on_the_floor_off_beat_hats_basses_and_stabs() {
        let mut basses = [false; 2];
        for seed in 1..=10u32 {
            let id = format!("g3 st=eurodance s={seed:x}");
            let (c, main) = main_bars(&id);
            assert!((130..=142).contains(&c.bpm()));
            match c.bass_idiom {
                BassIdiom::OffBeatRoot => basses[0] = true,
                BassIdiom::Octaves => basses[1] = true,
                b => panic!("{id}: {b:?}"),
            }
            assert!(!main.is_empty());
            for (_, p) in &main {
                assert_eq!(drum_hits(p, KICK), 0x1111, "{id}: four on the floor");
            }
            assert!(
                main.iter().any(|(_, p)| drum_hits(p, OPEN_HAT) & 0x4444 == 0x4444),
                "{id}: off-beat open hat"
            );
            assert!(
                main.iter().any(|(_, p)| drum_hits(p, CLAP) == 1 << 4 | 1 << 12),
                "{id}: clap on 2 and 4"
            );
            // Stabs: chords on the arp.
            assert!(
                main.iter()
                    .filter_map(|(_, p)| track_of(p, PART_ARP))
                    .any(|t| t.steps[..16].iter().any(|s| !s.is_rest() && s.chord == 2)),
                "{id}: stabs"
            );
        }
        assert_eq!(basses, [true, true], "both bass idioms");
        assert_eq!(
            super::super::style::EURODANCE.first,
            super::super::style::SoundSet::Engines
        );
        assert_eq!(super::super::style::MINIMAL.first, super::super::style::SoundSet::Font);
    }

    /// The lanes of a bar for `part` and `id`: (from, to).
    fn lanes_for(p: &Pattern, part: u8, id: ParamId) -> Vec<(f32, f32)> {
        p.lanes[..usize::from(p.n_lanes)]
            .iter()
            .filter(|l| l.part == part && l.id == id)
            .map(|l| (l.from, l.to))
            .collect()
    }

    /// Every chord of a track a seventh or a ninth (`Style::extended`; the ninth falls back to a seventh where the
    /// scale has no major ninth).
    fn assert_extended(id: &str, c: &Composer) {
        for b in 0..c.bars() {
            let kind = c.chord_at(b).kind;
            // A build's last bar (garage's club form) is the sus4 on the fifth (SPEC §13.7).
            let at = c.plan().at(b);
            let sus = matches!(at.kind, SectionKind::Build | SectionKind::PreChorus) && at.pos + 1 == at.len;
            assert!(
                matches!(kind, ChordKind::Seventh | ChordKind::Ninth) || (sus && kind == ChordKind::Sus4),
                "{id} bar {b}: {kind:?}"
            );
        }
    }

    // REQ: GEN-16
    #[test]
    fn dub_techno_has_its_tempo_beat_stabs_drifting_space_deep_sub_and_loop_form() {
        use crate::params::ids;
        for seed in 1..=8u32 {
            let id = format!("g3 st=dubtechno s={seed:x}");
            let (c, bars) = song(&id);
            assert!((118..=126).contains(&c.bpm()), "{id}: {}", c.bpm());
            // The loop form: no builds or drops, long (SPEC §13.15.10).
            assert_eq!(c.plan().form(), Form::Loop, "{id}");
            assert!(c.bars() >= 128, "{id}: {} bars", c.bars());
            assert!(
                c.plan()
                    .sections()
                    .iter()
                    .all(|s| !matches!(s.0, SectionKind::Build | SectionKind::Drop)),
                "{id}"
            );
            assert_extended(&id, &c);
            let main: Vec<_> = bars
                .iter()
                .filter(|(at, p)| at.kind == SectionKind::Groove && drum_hits(p, KICK) != 0)
                .collect();
            assert!(main.len() >= 32, "{id}: {} groove bars", main.len());
            for (_, p) in &main {
                assert_eq!(drum_hits(p, KICK), 0x1111, "{id}: four on the floor");
                assert_eq!(drum_hits(p, SNARE) | drum_hits(p, CLAP), 0, "{id}: no snare or clap");
                let rim = drum_hits(p, SIDE_STICK);
                assert!(rim == 0 || DUB_RIMS.contains(&rim), "{id}: rim {rim:016b}");
            }
            // Muted off-beat hats (45, the off-beat accent +20).
            let hats: Vec<_> = main
                .iter()
                .flat_map(|(_, p)| p.tracks().iter().filter(|t| t.part == PART_DRUMS))
                .flat_map(|t| t.steps[..16].iter().enumerate())
                .filter(|(_, s)| !s.is_rest() && s.note == CLOSED_HAT)
                .collect();
            assert!(!hats.is_empty(), "{id}: hats");
            for (i, s) in &hats {
                assert!(i % 4 == 2 && s.velocity <= 45, "{id}: hat on {i} at {}", s.velocity);
            }
            // Stabs: short chords on the arp, one to three a bar.
            let stab_bars = main
                .iter()
                .filter_map(|(_, p)| track_of(p, PART_ARP))
                .inspect(|t| {
                    let n = t.steps[..16].iter().filter(|s| !s.is_rest()).count();
                    assert!((1..=3).contains(&n), "{id}: {n} stabs");
                    assert!(
                        t.steps[..16]
                            .iter()
                            .all(|s| s.is_rest() || (s.chord == 2 && s.gate <= 2))
                    );
                })
                .count();
            assert!(stab_bars >= main.len() / 2, "{id}: stabs in {stab_bars} bars");
            // A deep sub: long notes, at most two a bar, E1–E2.
            for (_, p) in &bars {
                if let Some(t) = track_of(p, PART_BASS) {
                    let notes: Vec<_> = t.steps[..16].iter().filter(|s| !s.is_rest()).collect();
                    assert!((1..=2).contains(&notes.len()), "{id}: {} bass notes", notes.len());
                    assert!(
                        notes.iter().all(|s| (28..=40).contains(&s.note) && s.gate >= 38),
                        "{id}: {notes:?}"
                    );
                }
            }
            // The space: the stabs deep in the delay and reverb, the feedback high, the delay free (not synced).
            let first = &bars[0].1;
            assert!(lanes_for(first, PART_ARP, ids::PART_SEND_DELAY)[0].0 >= 0.5, "{id}");
            assert!(lanes_for(first, PART_ARP, ids::PART_SEND_REVERB)[0].0 >= 0.4, "{id}");
            let set = c.setup();
            let get = |want: ParamId| set.iter().find(|x| x.1 == want).map(|x| x.2);
            assert!(
                get(ids::DELAY_FEEDBACK).unwrap() >= 0.6 && get(ids::DELAY_SYNC) == Some(0.0),
                "{id}"
            );
            // The drift: the stabs' cutoff and the delay time glide from bar to bar (each lane starts where the last
            // one ended), over a wide range for the cutoff, within ±4 % of the dotted 8th for the delay.
            let base = (45_000.0 / c.bpm() as f32).min(360.0);
            for (lane, lo, hi, spread) in [
                (ids::FILTER_CUTOFF, 350.0, 2_500.0, 400.0),
                (ids::DELAY_TIME, base * 0.96, base * 1.04, 1.0),
            ] {
                let all: Vec<(f32, f32)> = bars.iter().map(|(_, p)| lanes_for(p, PART_ARP, lane)[0]).collect();
                for w in all.windows(2) {
                    assert!((w[0].1 - w[1].0).abs() < 1e-3, "{id}: {lane:?} jumps {w:?}");
                }
                let (min, max) = all
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x.0), b.max(x.0)));
                assert!(lo - 1e-3 <= min && max <= hi + 1e-3, "{id}: {lane:?} {min}..{max}");
                assert!(max - min >= spread, "{id}: {lane:?} drifts only {min}..{max}");
                assert!(
                    max <= 375.0 || lane == ids::FILTER_CUTOFF,
                    "{id}: the delay line's 375 ms"
                );
            }
        }
        // Every other style keeps the effects' defaults.
        let c = Composer::new(&TrackId::parse("g3 st=house s=1").unwrap());
        for (_, id, v) in c.setup().iter().filter(|x| x.1.0 >= 1100) {
            assert_eq!(Some(*v), crate::params::def(*id).map(|d| d.default), "house {id:?}");
        }
    }

    // REQ: GEN-16
    #[test]
    fn garage_has_its_tempo_swing_two_step_bounce_bass_chopped_stabs_and_form() {
        let mut forms = [false; 2];
        let mut ghosts = false;
        for seed in 1..=10u32 {
            let id = format!("g3 st=garage s={seed:x}");
            let (c, main) = main_bars(&id);
            assert!((130..=136).contains(&c.bpm()) && (580..=620).contains(&c.swing), "{id}");
            match c.plan().form() {
                Form::Club => forms[0] = true,
                Form::Song => forms[1] = true,
                f => panic!("{id}: {f:?}"),
            }
            assert_extended(&id, &c);
            assert!(!main.is_empty(), "{id}");
            let mut octaves = false;
            for (at, p) in &main {
                // The 2-step: kick on 1, beat 3 skipped, the snare on 2 and 4.
                let kick = drum_hits(p, KICK);
                assert!(GARAGE_BEATS.iter().any(|b| b.kick == kick), "{id}: kick {kick:016b}");
                assert_eq!(kick & (1 | 1 << 8), 1, "{id}: kick on 1, never on 3");
                let snare = drum_hits(p, SNARE);
                if at.pos % 8 != 7 && snare != 0 {
                    assert_eq!(snare & (1 << 4 | 1 << 12), 1 << 4 | 1 << 12, "{id}: snare 2, 4");
                    ghosts |= snare & !(1 << 4 | 1 << 12) != 0;
                }
                // The bounce: syncopated (most notes off the beat), never on beat 3, octave jumps.
                if let Some(t) = track_of(p, PART_BASS) {
                    let hits: Vec<(usize, u8)> = t.steps[..16]
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| !s.is_rest())
                        .map(|(i, s)| (i, s.note))
                        .collect();
                    assert!(hits.iter().all(|&(i, _)| i != 8), "{id}: bass on beat 3");
                    let off = hits.iter().filter(|&&(i, _)| i % 4 != 0).count();
                    assert!(off >= 3 && off * 4 >= hits.len() * 3 - 3, "{id}: {hits:?}");
                    let (lo, hi) = hits.iter().fold((u8::MAX, 0), |(a, b), &(_, n)| (a.min(n), b.max(n)));
                    octaves |= hi >= lo + 12;
                }
            }
            assert!(octaves, "{id}: octave jumps");
            // Chopped stabs: short chords on the arp, off the beat mostly.
            assert!(
                main.iter()
                    .filter_map(|(_, p)| track_of(p, PART_ARP))
                    .any(|t| t.steps[..16]
                        .iter()
                        .any(|s| !s.is_rest() && s.chord == 2 && s.gate == 2)),
                "{id}: stabs"
            );
        }
        assert!(ghosts, "ghost snares");
        assert_eq!(forms, [true, true], "club and song forms");
    }

    // REQ: GEN-16
    #[test]
    fn lofi_has_its_tempo_lazy_swung_boom_bap_keys_simple_bass_hiss_and_loops() {
        let mut pickups = false;
        for seed in 1..=10u32 {
            let id = format!("g3 st=lofi s={seed:x}");
            let (c, bars) = song(&id);
            assert!((72..=90).contains(&c.bpm()) && (580..=660).contains(&c.swing), "{id}");
            assert_eq!(bars[0].1.swing_permille, c.swing, "{id}: the swing is sent");
            // Loops: intro, grooves and breaks, outro; short tapes.
            assert_eq!(c.plan().form(), Form::Loop, "{id}");
            assert!((48..=76).contains(&c.bars()), "{id}: {} bars", c.bars());
            assert!(
                c.plan().sections().iter().all(|s| matches!(
                    s.0,
                    SectionKind::Intro | SectionKind::Groove | SectionKind::Breakdown | SectionKind::Outro
                )),
                "{id}"
            );
            assert_extended(&id, &c);
            let main: Vec<_> = bars
                .iter()
                .filter(|(at, p)| at.kind == SectionKind::Groove && drum_hits(p, KICK) != 0)
                .collect();
            assert!(main.len() >= 16, "{id}");
            let mut loose = 0;
            for (_, p) in &main {
                let kick = drum_hits(p, KICK);
                assert!(BOOM_BAP.iter().any(|b| b.kick == kick), "{id}: kick {kick:016b}");
                for t in p.tracks().iter().filter(|t| t.part == PART_DRUMS) {
                    for (i, s) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        // The snare laid back 16–28 ticks; everything else within ±6 ticks.
                        if s.note == SNARE && s.velocity > 60 {
                            assert!((8..=14).contains(&s.offset), "{id}: snare {i} at {}", s.offset);
                        } else {
                            assert!((-3..=3).contains(&s.offset), "{id}: {} at {}", s.note, s.offset);
                            loose += usize::from(s.offset != 0);
                        }
                    }
                }
                // The keys: the chord, one to three hits, a little late.
                if let Some(t) = track_of(p, PART_PAD) {
                    let hits: Vec<_> = t.steps[..16].iter().filter(|s| !s.is_rest()).collect();
                    assert!((1..=3).contains(&hits.len()), "{id}: {} keys", hits.len());
                    assert!(hits.iter().all(|s| s.chord == 1 && (0..=6).contains(&s.offset)), "{id}");
                }
                // The bass on the kicks (and now and then the fifth on the last 8th).
                if let Some(t) = track_of(p, PART_BASS) {
                    for (i, s) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        assert!(kick & (1 << i) != 0 || i == 14, "{id}: bass on {i}, kick {kick:016b}");
                        pickups |= i == 14 && kick & (1 << 14) == 0;
                        assert!(s.note <= 47, "{id}");
                    }
                }
            }
            assert!(loose * 2 >= main.len(), "{id}: hardly loose ({loose})");
            // Vinyl hiss on part 6, quiet; none where the next track loads.
            let hiss: Vec<_> = bars.iter().filter(|(_, p)| track_of(p, PART_FX).is_some()).collect();
            assert!(hiss.len() * 3 >= bars.len(), "{id}: hiss in {} bars", hiss.len());
            for (at, p) in &hiss {
                assert!(!(at.kind == SectionKind::Outro && at.len - at.pos <= 8), "{id}");
                assert!(
                    track_of(p, PART_FX).unwrap().steps[..16]
                        .iter()
                        .all(|s| s.is_rest() || s.velocity <= 30)
                );
            }
        }
        assert!(pickups, "the fifth as a pickup");
    }

    // REQ: GEN-16
    #[test]
    fn the_new_styles_keep_their_chords_whole_within_the_cpu_rule() {
        use crate::params::ids;
        // SPEC §13.15.10–12: with the factory patches' real engines, dub techno's stabs get 4 voices, garage's at
        // least 3, lo-fi's keys 4 (a seventh or ninth voiced in 4 notes), and the voices stay within the budget.
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        let info = |i: u8| {
            crate::storage::library::factory_patch(FACTORY, usize::from(i))
                .map(|p| (EngineKind::of(&p), p.get(ids::FILTER_CUTOFF)))
        };
        for (style, part, want) in [
            ("dubtechno", PART_ARP, 4),
            ("garage", PART_ARP, 3),
            ("lofi", PART_PAD, 4),
        ] {
            for seed in 1..=24u32 {
                let mut c = Composer::new(&TrackId::parse(&format!("g3 st={style} s={seed:x}")).unwrap());
                c.learn(info);
                let set = c.setup();
                let voices = |p: u8| {
                    set.iter()
                        .find(|x| x.0 == p && x.1 == ids::PART_MAX_VOICES)
                        .map_or(0, |x| x.2 as u32)
                };
                let total: u32 = (0..6u8).map(|p| voices(p) * c.costs[usize::from(p)]).sum();
                assert!(total <= VOICE_BUDGET, "{style} s={seed:x}: {total}");
                assert!(voices(part) >= want, "{style} s={seed:x}: {} voices", voices(part));
            }
        }
    }

    // REQ: GEN-16
    #[test]
    fn garage_fits_core_1_on_the_board() {
        use crate::params::ids;
        // PLAN M9.6: garage took core 1 to 95–107 % on the board (FM stabs, 4 drums, the pad under the
        // stabs) though its plan met the rule. The board's costs a sounding voice (bench Run 15, 8 voices with
        // effects: drum ~7,000, sub 7,900, FM 10,500, wavetable 13,300; mix, effects and master ~37,000 of a
        // ~128,000-cycle block): in every bar, the voices of the parts that play must leave core 1 at 85 % or less.
        const BOARD_LIMIT: u32 = 128_000 * 85 / 100 - 37_000;
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        let info = |i: u8| {
            crate::storage::library::factory_patch(FACTORY, usize::from(i))
                .map(|p| (EngineKind::of(&p), p.get(ids::FILTER_CUTOFF)))
        };
        let board_cost = |rule_cost: u32| match rule_cost {
            5_000 => 7_000,
            10_200 => 10_500,
            13_100 => 13_300,
            c => c,
        };
        let mut worst = 0;
        for seed in 1..=12u32 {
            let id = format!("g3 st=garage s={seed:x}");
            let mut c = Composer::new(&TrackId::parse(&id).unwrap());
            c.learn(info);
            let set = c.setup();
            let cost: Vec<u32> = (0..6u8)
                .map(|p| {
                    let v = set
                        .iter()
                        .find(|x| x.0 == p && x.1 == ids::PART_MAX_VOICES)
                        .map_or(0, |x| x.2 as u32);
                    v * board_cost(c.costs[usize::from(p)])
                })
                .collect();
            for p in all_bars(c) {
                // The pad gives way to the stabs.
                assert!(
                    track_of(&p, PART_PAD).is_none() || track_of(&p, PART_ARP).is_none(),
                    "{id} bar {}: pad under the stabs",
                    p.marker.bar
                );
                let bar: u32 = (0..6u8)
                    .filter(|&part| track_of(&p, part).is_some())
                    .map(|part| cost[usize::from(part)])
                    .sum();
                worst = worst.max(bar);
                assert!(bar <= BOARD_LIMIT, "{id} bar {}: {bar} > {BOARD_LIMIT}", p.marker.bar);
            }
        }
        assert!(worst > 50_000, "every part measured: {worst}");
    }

    /// Lead notes of a bar relative to its chord: (step, semitones above the chord's root, mod 12).
    fn relative_lead(c: &Composer, p: &Pattern) -> Vec<(usize, u8)> {
        let ch = c.chord_at(p.marker.bar);
        let (pcs, _) = harmony::chord_pitch_classes(&c.scale, ch.key, ch.degree, ch.kind);
        track_of(p, PART_LEAD).map_or(Vec::new(), |t| {
            t.steps[..16]
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.is_rest())
                .map(|(i, s)| (i, (s.note + 12 - pcs[0] % 12) % 12))
                .collect()
        })
    }

    static LIFTING_POP: Style = Style {
        lift: 100,
        ..super::super::style::POP80
    };
    static FLAT_POP: Style = Style {
        lift: 0,
        ..super::super::style::POP80
    };

    // REQ: GEN-13
    #[test]
    fn a_song_has_one_hook_in_every_chorus_verses_that_breathe_and_a_lifted_last_chorus() {
        use crate::generative::arrange::SONG_TEMPLATES;
        let mut four_bar_hooks = 0;
        for seed in 1..=24u32 {
            let id = format!("g3 st=pop80 s={seed:x}");
            let (c, bars) = song(&id);
            assert_eq!(c.plan().form(), Form::Song);
            assert!(SONG_TEMPLATES.contains(&c.plan().sections()), "{id}");
            four_bar_hooks += u32::from(c.hook_bars == 4);
            // The hook: every chorus plays it, note for note against the chords, but the last bar of each 8.
            let mut first: Vec<(u32, Vec<(usize, u8)>)> = Vec::new();
            let mut choruses = 0;
            for s in 0..c.plan().sections().len() {
                let mine: Vec<(u32, Vec<(usize, u8)>)> = bars
                    .iter()
                    .filter(|(at, _)| at.section == s && at.kind == SectionKind::Chorus && at.pos % 8 != 7)
                    .map(|(at, p)| (at.pos, relative_lead(&c, p)))
                    .collect();
                if mine.is_empty() {
                    continue;
                }
                choruses += 1;
                assert!(
                    mine.iter().all(|(_, n)| !n.is_empty()),
                    "{id}: the hook in every chorus bar"
                );
                if first.is_empty() {
                    first = mine;
                } else {
                    for ((pa, a), (pb, b)) in first.iter().zip(&mine) {
                        assert_eq!((pa, a), (pb, b), "{id}: chorus {s}");
                    }
                }
            }
            assert!(choruses >= 3, "{id}");
            // Verses: at least a quarter of the steps rests (nothing sounding), within a tenth.
            for s in 0..c.plan().sections().len() {
                let verse: Vec<&Pattern> = bars
                    .iter()
                    .filter(|(at, _)| at.section == s && at.kind == SectionKind::Verse)
                    .map(|(_, p)| p)
                    .collect();
                if verse.is_empty() {
                    continue;
                }
                let (mut sounding, mut notes) = (0u32, Vec::new());
                for p in &verse {
                    let mut on = 0u16;
                    for (i, st) in track_of(p, PART_LEAD).unwrap().steps[..16].iter().enumerate() {
                        if !st.is_rest() {
                            notes.push(st.note);
                            for j in i..(i + usize::from(st.gate).div_ceil(8)).min(16) {
                                on |= 1 << j;
                            }
                        }
                    }
                    sounding += on.count_ones();
                }
                let rests = 1.0 - sounding as f32 / (16 * verse.len()) as f32;
                assert!(rests >= 0.25, "{id}: verse {s} rests {rests}");
                let range = notes.iter().max().unwrap() - notes.iter().min().unwrap();
                assert!(range <= 16, "{id}: verse {s} spans {range}");
            }
            // The chorus is louder than the verse.
            let peak = |k: SectionKind| {
                bars.iter()
                    .filter(|(at, _)| at.kind == k)
                    .map(|(_, p)| p.marker.energy)
                    .max()
            };
            assert!(peak(SectionKind::Chorus) > peak(SectionKind::Verse), "{id}");
        }
        assert!((4..=20).contains(&four_bar_hooks), "{four_bar_hooks} four-bar hooks");
        // The last chorus takes the key lift when the style lifts, and only it.
        for seed in 1..=10u32 {
            let id = TrackId::parse(&format!("g3 st=pop80 s={seed:x}")).unwrap();
            let lifting = Composer::build_styled(&id, &LIFTING_POP, false);
            let flat = Composer::build_styled(&id, &FLAT_POP, false);
            let plan = *lifting.plan();
            let last = plan.last_of(SectionKind::Chorus).unwrap();
            assert!(lifting.lift > 0);
            for b in 0..plan.bars() {
                let at = plan.at(b);
                let up = (lifting.chord_at(b).key + 12 - lifting.key) % 12;
                if at.kind == SectionKind::Chorus && at.section == last {
                    assert_eq!(up, lifting.lift, "seed {seed} bar {b}");
                } else if at.section < last {
                    assert_eq!(up, 0, "seed {seed} bar {b}");
                }
                assert_eq!(flat.chord_at(b).key, flat.key, "seed {seed} bar {b}: no lift");
            }
        }
    }

    // REQ: GEN-13
    #[test]
    fn pop80_has_its_tempo_pop_beat_pulse_bass_fills_and_keys() {
        use super::super::style::{POP80, SoundSet};
        let mut basses = [false; 2];
        for seed in 1..=12u32 {
            let id = format!("g3 st=pop80 s={seed:x}");
            let (c, bars) = song(&id);
            assert!((100..=124).contains(&c.bpm()), "{id}");
            match c.bass_idiom {
                BassIdiom::Pulse8 => basses[0] = true,
                BassIdiom::Octaves => basses[1] = true,
                b => panic!("{id}: {b:?}"),
            }
            let chorus: Vec<&Pattern> = bars
                .iter()
                .filter(|(at, _)| at.kind == SectionKind::Chorus)
                .map(|(_, p)| p)
                .collect();
            for p in &chorus {
                assert_eq!(drum_hits(p, CLOSED_HAT), 0x5555, "{id}: straight 8th hats");
                assert_eq!(drum_hits(p, KICK) & 0x0101, 0x0101, "{id}: kick on 1 and 3");
                assert_eq!(drum_hits(p, SNARE) & 0x1010, 0x1010, "{id}: snare on 2 and 4");
                let big = p
                    .tracks()
                    .iter()
                    .filter(|t| t.part == PART_DRUMS)
                    .flat_map(|t| t.steps[..16].iter())
                    .any(|s| s.note == SNARE && s.velocity >= 110);
                assert!(big, "{id}: the big snare");
                assert!(
                    track_of(p, PART_ARP).is_some_and(|t| t.steps[..16].iter().any(|s| !s.is_rest() && s.chord == 2)),
                    "{id}: keys as chord stabs"
                );
                if c.bass_idiom == BassIdiom::Pulse8 {
                    let t = track_of(p, PART_BASS).unwrap();
                    let on: Vec<usize> = (0..16).filter(|&i| !t.steps[i].is_rest()).collect();
                    assert_eq!(on, [0, 2, 4, 6, 8, 10, 12, 14], "{id}: 8ths");
                    assert_eq!(
                        t.steps[14].note,
                        t.steps[12].note + 12,
                        "{id}: the octave on the last 8th"
                    );
                }
            }
            // Tom fills at the end of each verse or pre-chorus before a chorus, and nowhere else.
            for (at, p) in &bars {
                let toms = drum_hits(p, 50) != 0;
                let before = at.pos + 1 == at.len
                    && at.next == Some(SectionKind::Chorus)
                    && matches!(at.kind, SectionKind::Verse | SectionKind::PreChorus);
                assert_eq!(toms, before, "{id}: bar {} ({:?})", p.marker.bar, at.kind);
            }
            // A pre-chorus ends on the fifth, sus4.
            for b in 0..c.bars() {
                let at = c.plan().at(b);
                if at.kind == SectionKind::PreChorus && at.pos + 1 == at.len && !c.pedal {
                    let ch = c.chord_at(b);
                    assert_eq!((ch.degree, ch.kind), (4, ChordKind::Sus4), "{id}");
                }
            }
        }
        assert_eq!(basses, [true, true], "both bass idioms");
        assert_eq!(POP80.first, SoundSet::Font);
        assert!(
            POP80.gm.arp.contains(&5) && POP80.gm.kit.contains(&16),
            "DX piano, power kit"
        );
    }

    // REQ: GEN-13
    #[test]
    fn minimal_grows_cycles_phases_and_thins_its_figures() {
        use crate::generative::arrange::PROCESS_TEMPLATES;
        let (mut phases, mut thins) = (0, 0);
        for seed in 1..=16u32 {
            let tid = TrackId::parse(&format!("g3 st=minimal s={seed:x}")).unwrap();
            let probe = Composer::new(&tid);
            assert_eq!(probe.plan().form(), Form::Process);
            assert!(PROCESS_TEMPLATES.contains(&probe.plan().sections()));
            let mut c = Composer::new(&tid);
            let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
            // The arp's figure as SPEC §13.15.4 has it: from its cell in an add, one note more per repeat; fully
            // grown in a cycle or a phase, and kept; one note fewer per repeat in a thin.
            let mut model: Option<(Figure, usize)> = None;
            let mut rot: Vec<(u32, u8)> = Vec::new();
            while c.next_bar(&mut p, &mut loads) {
                let bar = p.marker.bar;
                let at = probe.plan().at(bar);
                if at.pos == 0 {
                    model = None;
                    rot.clear();
                }
                let ch = probe.chord_at(bar);
                let (pcs, n) = harmony::chord_pitch_classes(&probe.scale, ch.key, ch.degree, ch.kind);
                if matches!(at.kind, SectionKind::Add | SectionKind::Thin)
                    && let Some(t) = track_of(&p, PART_ARP)
                {
                    let (f, pos) = model.get_or_insert_with(|| {
                        let mut f = probe.fig_start[0];
                        if at.kind == SectionKind::Thin {
                            while f.grow() {}
                        }
                        (f, 0)
                    });
                    for (i, st) in t.steps[..16].iter().enumerate() {
                        let want = voice_tone(&pcs[..n], f.tone(*pos), 55).min(100);
                        assert_eq!(st.note, want, "s={seed:x} bar {bar} step {i} ({:?})", at.kind);
                        *pos += 1;
                        if *pos >= usize::from(f.len()) {
                            *pos = 0;
                            if at.kind == SectionKind::Add {
                                f.grow();
                            } else {
                                f.shrink();
                            }
                        }
                    }
                    if at.pos + 1 == at.len {
                        let (f, _) = model.unwrap();
                        if at.kind == SectionKind::Add {
                            assert_eq!(f.len(), f.max(), "s={seed:x}: grown by the add's end");
                        } else {
                            thins += 1;
                            assert!(f.len() < f.max(), "s={seed:x}: thinned");
                        }
                    }
                }
                if at.kind == SectionKind::Cycle {
                    assert_eq!(c.figures[0].len(), c.figures[0].max(), "s={seed:x}: the cycle's figure");
                }
                if at.kind == SectionKind::Phase {
                    // The lead plays the arp's figure an octave up, `rot` notes ahead.
                    let r = usize::from(c.phase_rot);
                    let (lead, arp) = (track_of(&p, PART_LEAD).unwrap(), track_of(&p, PART_ARP).unwrap());
                    for i in 0..16 - r {
                        assert_eq!(lead.steps[i].note, arp.steps[i + r].note + 12, "s={seed:x} bar {bar}");
                    }
                    rot.push((c.phase_every, c.phase_rot));
                    if at.pos + 1 == at.len {
                        phases += 1;
                        let every = rot[0].0;
                        let len = c.figures[0].len();
                        assert!(every == 2 || every == 4, "every {every}");
                        let want: Vec<u8> = (0..at.len)
                            .map(|p| {
                                if p / every < u32::from(len) {
                                    (p / every) as u8
                                } else {
                                    0
                                }
                            })
                            .collect();
                        let got: Vec<u8> = rot.iter().map(|r| r.1).collect();
                        assert_eq!(got, want, "s={seed:x}: one step further every {every} bars");
                        assert_eq!(got.iter().max(), Some(&(len - 1)), "s={seed:x}: all the way round");
                        assert_eq!(got.last(), Some(&0), "s={seed:x}: back in phase");
                    }
                }
            }
        }
        assert!(phases >= 3 && thins >= 6, "{phases} phases, {thins} thins");
    }

    // REQ: GEN-13
    #[test]
    fn minimal_in_3_4_and_6_8_writes_12_step_bars_on_its_beats() {
        for (m, strong, beat) in [("34", 0x111u64, 4u8), ("68", 0x41, 6)] {
            for seed in 1..=4u32 {
                let id = format!("g3 st=minimal s={seed:x} m={m}");
                let (c, bars) = song(&id);
                for (_, p) in &bars {
                    assert_eq!((p.steps_per_bar, p.beat_steps), (12, beat), "{id}");
                    for t in p.tracks() {
                        assert!(t.len <= 12 && t.steps[12..16].iter().all(|s| s.is_rest()), "{id}");
                    }
                    if let Some(t) = track_of(p, PART_PAD)
                        && !c.plan().is_hold(p.marker.bar)
                    {
                        let accents = (0..12)
                            .filter(|&i| t.steps[i].flags & ACCENT != 0)
                            .fold(0u64, |m, i| m | 1 << i);
                        assert_eq!(accents, strong, "{id}: the pulse's accents on the meter's beats");
                    }
                    if let Some(t) = track_of(p, PART_BASS) {
                        let n = t.steps[..12].iter().filter(|s| !s.is_rest()).count();
                        let quarters = if m == "34" { 3 } else { 2 };
                        assert!(n == quarters || n == 6, "{id}: the ground in {n}");
                    }
                }
                // Its own music (not a 4/4 track cut short), and the hash reads its bars.
                let four = TrackId::parse(&format!("g3 st=minimal s={seed:x}")).unwrap();
                let mine = TrackId::parse(&id).unwrap();
                assert_ne!(
                    crate::generative::event_hash(&mine, 8, |_| None),
                    crate::generative::event_hash(&four, 8, |_| None)
                );
            }
        }
    }

    static CLUB_EURODANCE: Style = Style {
        song: 0,
        ..super::super::style::EURODANCE
    };

    // REQ: GEN-13
    #[test]
    fn eurodance_sometimes_sings_and_its_club_tracks_stay_as_they_were() {
        use crate::generative::arrange::{SONG_TEMPLATES, TEMPLATES};
        let (mut songs, mut clubs) = (0, 0);
        for seed in 1..=40u32 {
            let id = TrackId::parse(&format!("g3 st=eurodance s={seed:x}")).unwrap();
            let c = Composer::new(&id);
            match c.plan().form() {
                Form::Song => {
                    songs += 1;
                    assert!(SONG_TEMPLATES[..3].contains(&c.plan().sections()), "E, F or G");
                }
                _ => {
                    clubs += 1;
                    assert!(TEMPLATES.contains(&c.plan().sections()));
                    // The same bars as eurodance without songs.
                    let with = all_bars(Composer::build_styled(&id, &super::super::style::EURODANCE, false));
                    let without = all_bars(Composer::build_styled(&id, &CLUB_EURODANCE, false));
                    assert_eq!(with.len(), without.len());
                    assert!(
                        with.iter()
                            .zip(&without)
                            .all(|(a, b)| format!("{a:?}") == format!("{b:?}")),
                        "s={seed:x}"
                    );
                }
            }
        }
        assert!(songs >= 5 && clubs >= 20, "{songs} songs, {clubs} club tracks");
    }

    // REQ: GEN-14, ENG-14
    #[test]
    fn chiptune_has_its_tempo_beats_octave_bass_chord_arps_sweeps_pentatonic_lead_and_both_forms() {
        use super::super::style::{CHIPTUNE, SoundSet};
        let (mut beats, mut forms, mut sweeps) = ([false; 2], [false; 2], false);
        for seed in 1..=12u32 {
            let id = format!("g3 st=chiptune s={seed:x}");
            let (c, bars) = song(&id);
            assert!((120..=160).contains(&c.bpm()), "{id}");
            assert_eq!(c.bass_idiom, BassIdiom::PwOctaves);
            forms[usize::from(c.plan().form() == Form::Song)] = true;
            let main: Vec<_> = bars
                .iter()
                .filter(|(at, p)| {
                    matches!(at.kind, SectionKind::Drop | SectionKind::Groove | SectionKind::Chorus)
                        && drum_hits(p, KICK) != 0
                })
                .collect();
            assert!(!main.is_empty(), "{id}");
            for (_, p) in &main {
                let kick = drum_hits(p, KICK);
                if kick == 0x1111 {
                    beats[0] = true;
                } else {
                    assert!(ROCK.iter().any(|b| b.kick == kick), "{id}: kick {kick:016b}");
                    beats[1] = true;
                }
            }
            for (at, p) in &bars {
                // The bass: 16ths, the octave on every second one.
                if let Some(t) = track_of(p, PART_BASS) {
                    let s = &t.steps[..16];
                    if s.iter().all(|x| !x.is_rest()) {
                        for i in (1..16).step_by(2) {
                            assert_eq!(s[i].note, s[i - 1].note + 12, "{id}: bar {}", p.marker.bar);
                        }
                    }
                }
                // ChordArp: the pad's chord on every 8th.
                if let Some(t) = track_of(p, PART_PAD) {
                    for (i, x) in t.steps[..16].iter().enumerate() {
                        assert_eq!(!x.is_rest() && x.chord == 1, i % 2 == 0, "{id}: pad step {i}");
                    }
                }
                // The lead off the beat: on the pentatonic.
                let pent = c.scale.pentatonic();
                let key = c.chord_at(p.marker.bar).key;
                if let Some(t) = track_of(p, PART_LEAD)
                    && !matches!(
                        at.kind,
                        SectionKind::Verse | SectionKind::PreChorus | SectionKind::Chorus
                    )
                {
                    for (i, x) in t.steps[..16].iter().enumerate() {
                        if !x.is_rest() && !c.meter.is_strong(i) {
                            let pc = (x.note + 12 - key % 12) % 12;
                            assert!(
                                pent.contains(pc) || !c.scale.contains(pc),
                                "{id}: lead {} at {i}",
                                x.note
                            );
                        }
                    }
                }
                // An arp in a fill bar climbs: its last note above its first by more than the chord.
                if at.pos % 8 == 7
                    && c.plan().form() == Form::Club
                    && let Some(t) = track_of(p, PART_ARP)
                {
                    let notes: Vec<u8> = t.steps[..16].iter().filter(|x| !x.is_rest()).map(|x| x.note).collect();
                    if notes.len() >= 8 && notes[notes.len() - 1] >= notes[0] + 8 {
                        sweeps = true;
                    }
                }
            }
            // SID patches from the style's lists.
            let sp = c.sid_patches();
            assert!(
                CHIPTUNE.sid.bass.contains(&sp[0]) && CHIPTUNE.sid.lead.contains(&sp[1]),
                "{id}"
            );
            assert!(
                CHIPTUNE.sid.pad.contains(&sp[2]) && CHIPTUNE.sid.arp.contains(&sp[3]),
                "{id}"
            );
        }
        assert_eq!(beats, [true, true], "four on the floor and rock");
        assert_eq!(forms, [true, true], "club and song");
        assert!(sweeps, "an arp sweeping an octave in a fill");
        assert_eq!(CHIPTUNE.first, SoundSet::Sid);
    }

    // REQ: GEN-13
    #[test]
    fn metal_has_its_tempo_riff_form_power_chord_riffs_double_kick_and_thrash() {
        use super::super::arrange::SONG_TEMPLATES;
        use super::super::riff::{ACCENT_ROOTS, PASSING, is_weak};
        use super::super::style::{METAL, SoundSet};
        let (mut thrash, mut double, mut accents, mut chromatic_riff, mut chromatic_lead) = (0, 0, 0, 0, 0);
        let (mut crashes, mut eighths) = (0, 0);
        for seed in 1..=16u32 {
            // Low energy: around 137 BPM (double kick); high: around 190 (thrash).
            let id = format!("g3 st=metal s={seed:x} e={}", if seed % 2 == 0 { 90 } else { 40 });
            let (c, bars) = song(&id);
            let bpm = c.bpm();
            assert!((96..=200).contains(&bpm), "{id}");
            assert_eq!(c.plan().sections(), SONG_TEMPLATES[3], "{id}: template H");
            assert_eq!((c.bass_idiom, c.chord_kind), (BassIdiom::Riff, ChordKind::Power));
            assert_eq!(
                c.beat,
                if bpm >= 160 {
                    KickIdiom::Thrash
                } else {
                    KickIdiom::DoubleKick
                },
                "{id}"
            );
            for (at, p) in &bars {
                let b = p.marker.bar;
                let (kick, snare) = (drum_hits(p, KICK), drum_hits(p, SNARE));
                // (A verse's last bar may have the fill on the snare's last beat.)
                let snare = if at.kind == SectionKind::Verse {
                    snare & 0x0FFF
                } else {
                    snare
                };
                if kick != 0 && matches!(at.kind, SectionKind::Chorus | SectionKind::Verse) {
                    if c.beat == KickIdiom::Thrash {
                        assert_eq!((kick, snare & 0x0FFF), (0x1111, 0x0444), "{id} bar {b}: thrash");
                        thrash += 1;
                    } else if at.kind == SectionKind::Chorus {
                        assert_eq!((kick, snare), (0xFFFF, 1 << 4 | 1 << 12), "{id} bar {b}: double kick");
                        double += 1;
                    } else {
                        assert_eq!((kick, snare), (0x5555, 1 << 4), "{id} bar {b}: verse 8ths");
                        eighths += 1;
                    }
                }
                if at.pos == 0 && kick != 0 {
                    assert!(drum_hits(p, OPEN_HAT) & 1 != 0, "{id} bar {b}: the crash");
                    crashes += 1;
                }
                let ch = c.chord_at(b);
                let (pcs, _) = harmony::chord_pitch_classes(&c.scale, ch.key, ch.degree, ch.kind);
                let root = 40 + (pcs[0] + 8) % 12;
                let in_key = |n: u8| c.scale.contains((n + 12 - ch.key % 12) % 12);
                let guitar = track_of(p, PART_ARP);
                if let Some(t) = guitar {
                    for (i, st) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        let interval = st.note - root;
                        assert!(
                            interval == 0 || ACCENT_ROOTS.contains(&interval),
                            "{id} bar {b}: {interval}"
                        );
                        if st.chord != 0 {
                            // An accent: a power chord (root, fifth and maybe the octave), loud.
                            assert_eq!(st.chord, 4);
                            assert!(p.chords[3][..2] == [0, 7] && st.velocity >= 110, "{id} bar {b}");
                            accents += 1;
                        } else {
                            assert_eq!(interval, 0, "{id} bar {b} step {i}: the muted root");
                        }
                        if PASSING.contains(&interval) || !in_key(st.note) {
                            assert!(is_weak(i as u8, Meter::Four4), "{id} bar {b} step {i}: {interval}");
                            chromatic_riff += 1;
                        }
                    }
                }
                // The bass: the riff an octave down, step for step.
                if let (Some(g), Some(bass)) = (guitar, track_of(p, PART_BASS)) {
                    for (x, y) in g.steps[..16].iter().zip(&bass.steps[..16]) {
                        assert_eq!(x.is_rest(), y.is_rest(), "{id} bar {b}");
                        if !x.is_rest() {
                            assert_eq!(y.note + 12, x.note, "{id} bar {b}");
                        }
                    }
                }
                // The lead: chromatic notes only on weak steps, as approach notes.
                if let Some(t) = track_of(p, PART_LEAD) {
                    for (i, st) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        if !in_key(st.note) {
                            assert!(is_weak(i as u8, Meter::Four4), "{id} bar {b} step {i}");
                            let next = t.steps[i + 1];
                            assert!(!next.is_rest() && next.note.abs_diff(st.note) == 1, "{id} bar {b}");
                            chromatic_lead += 1;
                        }
                    }
                }
            }
        }
        assert!(thrash > 0 && double > 0 && eighths > 0, "{thrash} {double} {eighths}");
        assert!(accents > 300 && crashes > 50, "{accents} {crashes}");
        assert!(
            chromatic_riff > 10 && chromatic_lead > 10,
            "{chromatic_riff} {chromatic_lead}"
        );
        assert!(METAL.passing && METAL.first == SoundSet::Font);
        // The engines' guitars: their filters driven from bar 0.
        let first = &bars("g3 st=metal s=1")[0];
        for part in [PART_LEAD, PART_ARP] {
            assert!(
                lanes_of(first)
                    .iter()
                    .any(|l| l.part == part && l.id == crate::params::ids::FILTER_DRIVE && l.from >= 0.5)
            );
        }
    }

    // REQ: GEN-13
    #[test]
    fn cutup_stops_cuts_hits_stutters_and_chops_its_break() {
        use super::super::style::{CUTUP, CUTUP_FX, SoundSet};
        let (mut stops, mut hit_bars, mut on_kick, mut hits, mut one_shots, mut stutters) = (0, 0, 0, 0, 0, 0);
        let (mut chopped, mut whole) = (0, 0);
        let mut programs = [false; 128];
        for seed in 1..=16u32 {
            let id = format!("g3 st=cutup s={seed:x}");
            let (c, bars) = song(&id);
            assert!((92..=120).contains(&c.bpm()), "{id}");
            assert_eq!(
                (c.plan().form(), c.beat, c.bass_idiom),
                (Form::CutUp, KickIdiom::Chopped, BassIdiom::Syncopated)
            );
            let n = bars.len() as u32;
            let mut run = 0;
            for (k, (at, p)) in bars.iter().enumerate() {
                let b = p.marker.bar;
                let Some(stop) = c.stop_step(b) else {
                    run = 0;
                    continue;
                };
                // A stop: never more than 2 bars, never in the last 8; nothing starts from the stop step on, every
                // note ends by it, and nothing from the bar before still sounds.
                stops += 1;
                run += 1;
                assert!(run <= 2 && b + 8 < n && at.kind == SectionKind::Stop, "{id} bar {b}");
                let stop = u32::from(stop);
                for t in p.tracks() {
                    for (i, st) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                        let i = i as u32;
                        assert!(
                            i < stop && i * 8 + u32::from(st.gate) <= stop * 8,
                            "{id} bar {b} part {}",
                            t.part
                        );
                        assert_eq!(st.flags & TIE, 0);
                    }
                }
                if let Some((_, before)) = k.checked_sub(1).and_then(|j| bars.get(j)) {
                    for t in before.tracks() {
                        for (i, st) in t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()) {
                            assert!(
                                i * 8 + usize::from(st.gate) <= 128 && st.flags & TIE == 0,
                                "{id} bar {b}"
                            );
                        }
                    }
                }
            }
            // Part 6, bar by bar with its program (as the board asks it after each bar).
            let mut c = Composer::new(&TrackId::parse(&id).unwrap());
            let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
            let mut last = None;
            while c.next_bar(&mut p, &mut loads) {
                let (b, at) = (p.marker.bar, c.plan().at(p.marker.bar));
                let program = c.program(PART_FX, RISER);
                assert!(CUTUP_FX.contains(&program));
                programs[usize::from(program)] = true;
                // A program change only where a section starts.
                if loads[usize::from(PART_FX)].is_some() {
                    assert!(at.pos == 0 && last != Some(program), "{id} bar {b}");
                } else {
                    assert!(last.is_none_or(|l| l == program), "{id} bar {b}");
                }
                last = Some(program);
                let kick = drum_hits(&p, KICK);
                if let Some(t) = track_of(&p, PART_FX) {
                    assert_ne!(at.kind, SectionKind::Outro, "{id}: nothing on part 6 in the hand-over");
                    let played: Vec<(usize, &Step)> =
                        t.steps[..16].iter().enumerate().filter(|(_, s)| !s.is_rest()).collect();
                    if program == CUTUP_FX[0] {
                        // Hits: 1–4 power chords or triads on the root, the orchestra hit's program.
                        assert!(
                            (1..=4).contains(&played.len()) || c.stop_step(b).is_some(),
                            "{id} bar {b}"
                        );
                        let chord = p.chords[2];
                        assert!(
                            chord[..3] == [0, 7, 12]
                                || chord[..3] == [0, 3, 7]
                                || chord[..3] == [0, 4, 7]
                                || chord[..3] == [0, 3, 6],
                            "{chord:?}"
                        );
                        for (i, st) in &played {
                            assert_eq!(st.chord, 3);
                            hits += 1;
                            on_kick += u32::from(kick & (1 << i) != 0);
                        }
                        hit_bars += 1;
                    } else {
                        // A one-shot: one note at a section's start.
                        assert!(at.pos == 0 && played.len() == 1 && played[0].0 == 0, "{id} bar {b}");
                        one_shots += 1;
                    }
                }
                // A stutter: the last beat repeats its first 8th (the repeat ratcheted) in every part.
                // (The snare roll into a drop ratchets its whole last beat twice; a stutter its 15th step twice and its
                // 16th three times.)
                let ratcheted = p.tracks().iter().any(|t| {
                    let (a, z) = (t.steps[14], t.steps[15]);
                    (!a.is_rest() && a.ratchet() == 2 && (z.is_rest() || z.ratchet() == 3))
                        || (!z.is_rest() && z.ratchet() == 3)
                });
                if ratcheted && c.stop_step(b).is_none() {
                    stutters += 1;
                    for t in p.tracks().iter().filter(|t| t.part != PART_FX) {
                        for k in [14, 15] {
                            let (a, r) = (t.steps[k - 2], t.steps[k]);
                            assert_eq!((a.is_rest(), a.note), (r.is_rest(), r.note), "{id} bar {b}");
                            assert!(r.is_rest() || r.ratchet() == k as u32 - 12, "{id} bar {b}");
                        }
                    }
                }
                // The chopped break: the bar's kick is the track's break cut in quarters and re-ordered.
                if kick != 0 && !ratcheted && c.stop_step(b).is_none() {
                    let quarters = |m: u64| {
                        let mut q = [0u64; 4];
                        for (k, x) in q.iter_mut().enumerate() {
                            *x = m >> (4 * k) & 0xF;
                        }
                        q.sort_unstable();
                        q
                    };
                    assert_eq!(quarters(kick), quarters(c.kick.hits), "{id} bar {b}");
                    if kick == c.kick.hits {
                        whole += 1;
                    } else {
                        chopped += 1;
                    }
                }
            }
        }
        assert!(
            stops > 10 && hit_bars > 50 && one_shots > 20 && stutters > 10,
            "{stops} {hit_bars} {one_shots} {stutters}"
        );
        assert!(
            chopped > 3 * whole,
            "re-ordered per bar: {chopped} against {whole} as the break"
        );
        assert!(on_kick * 2 > hits, "hits mostly on the kick: {on_kick} of {hits}");
        assert!(programs.iter().filter(|&&x| x).count() >= 6, "programs per section");
        let c = Composer::new(&TrackId::parse("g3 st=cutup s=1").unwrap());
        assert!(BREAKS.iter().any(|b| b.kick == c.kick.hits), "one of the breaks");
        assert_eq!(CUTUP.first, SoundSet::Font);
    }

    // REQ: ENG-14
    #[test]
    fn old_styles_take_the_default_sid_lists_and_the_choice_doesnt_move_the_events() {
        use crate::sid::patch::SidStyle;
        for st in StyleId::ALL {
            let c = Composer::new(&TrackId::parse(&format!("g3 st={} s=5", st.key())).unwrap());
            let sp = c.sid_patches();
            for (role, &p) in sp.iter().enumerate() {
                assert!(st.style().sid.list(role).contains(&p), "{}: role {role}", st.key());
                assert!(usize::from(p) < crate::sid::patch::PATCHES.len());
            }
        }
        assert!(core::ptr::eq(super::super::style::HOUSE.sid, &SidStyle::DEFAULT));
    }

    /// A jazz track's bars, and the composer that wrote them (its chart is made with the first bar).
    fn jazz_song(id: &str) -> (Composer, Vec<(crate::generative::arrange::At, Pattern)>) {
        let mut c = Composer::new(&TrackId::parse(id).unwrap());
        let mut out = Vec::new();
        let (mut p, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
        while c.next_bar(&mut p, &mut loads) {
            out.push((c.plan().at(p.marker.bar), p));
        }
        (c, out)
    }

    /// A bar's notes on `part`: (tick in the bar, notes (a chord expanded), velocity, gate, whether a chord).
    fn jazz_notes(p: &Pattern, part: u8) -> Vec<(i32, Vec<u8>, u8, u8, bool)> {
        let mut out = Vec::new();
        for t in p.tracks().iter().filter(|t| t.part == part) {
            for (i, st) in t.steps[..usize::from(p.steps_per_bar)].iter().enumerate() {
                if st.is_rest() {
                    continue;
                }
                let mut notes = vec![st.note];
                if st.chord > 0 {
                    for &iv in &p.chords[usize::from(st.chord) - 1] {
                        if iv != NO_INTERVAL {
                            notes.push((i16::from(st.note) + i16::from(iv)) as u8);
                        }
                    }
                }
                let tick = i as i32 * STEP_TICKS as i32 + 2 * i32::from(st.offset);
                out.push((tick, notes, st.velocity, st.gate, st.chord > 0));
            }
        }
        out.sort_by_key(|n| n.0);
        out
    }

    /// Seeds of jazz tracks of `variant` (default mood).
    fn jazz_seeds(variant: Variant, n: usize) -> Vec<u32> {
        (0..400u32)
            .filter(|&s| {
                Composer::new(&TrackId::parse(&format!("g3 st=jazz s={s:x}")).unwrap())
                    .jazz
                    .variant
                    == variant
            })
            .take(n)
            .collect()
    }

    // REQ: GEN-15
    #[test]
    fn jazz_draws_its_variants_at_their_rates_with_their_tempos_swing_and_kits() {
        let mut count = [0u32; 4];
        for seed in 0..400u32 {
            let id = TrackId::parse(&format!("g3 st=jazz s={seed:x}")).unwrap();
            let c = Composer::new(&id);
            let v = c.jazz.variant;
            count[Variant::ALL.iter().position(|&x| x == v).unwrap()] += 1;
            let (lo, hi) = v.tempo();
            assert!((lo..=hi).contains(&c.bpm()), "{v:?} at {}", c.bpm());
            assert_eq!(c.bpm(), Composer::tempo_of(&id));
            assert_eq!(c.meter(), Meter::Four4, "the waltz is never drawn");
            assert_eq!(c.plan().form(), Form::Jazz);
            assert_eq!(
                c.program(PART_DRUMS, DRUM_KIT),
                if v == Variant::Ballad { 40 } else { 32 }
            );
            assert_eq!(c.swing, 500, "the pattern stays straight: the swing is in the offsets");
            match v {
                Variant::Bossa => assert_eq!(c.jazz.swing, 500),
                _ if c.bpm() <= 200 => assert_eq!(c.jazz.swing, 667),
                _ => assert!((580..667).contains(&c.jazz.swing), "lighter above 200 BPM"),
            }
        }
        // SPEC §13.15.9: medium swing 45 %, up-tempo 20 %, ballad 20 %, bossa 15 %.
        for (k, &w) in [45u8, 20, 20, 15].iter().enumerate() {
            let percent = count[k] as f32 / 4.0;
            assert!(
                (percent - f32::from(w)).abs() <= 6.0,
                "{:?}: {percent} %",
                Variant::ALL[k]
            );
        }
        // A tempo range in the id keeps the variants that meet it, within it.
        for seed in 0..60u32 {
            let c = Composer::new(&TrackId::parse(&format!("g3 st=jazz s={seed:x} t=100-140")).unwrap());
            assert!(matches!(c.jazz.variant, Variant::Medium | Variant::Bossa));
            assert!((100..=140).contains(&c.bpm()), "{}", c.bpm());
        }
        // The waltz only on request: 12-step bars, a slot of the changes a bar.
        let (c, bars) = jazz_song("g3 st=jazz s=5 m=34");
        assert!(c.meter() == Meter::Three4 && [24, 64].contains(&c.jazz.chorus));
        assert!(bars.iter().all(|(_, p)| p.steps_per_bar == 12));
    }

    // REQ: GEN-15, GEN-8
    #[test]
    fn jazz_plays_intro_head_solos_fours_head_out_and_a_tag_that_breathes() {
        use SectionKind::{Head, Intro, Outro, Solo, Trade};
        let mut trades = 0;
        for seed in 0..24u32 {
            let id = format!("g3 st=jazz s={seed:x}");
            let (c, bars) = jazz_song(&id);
            let s = c.plan().sections();
            let j = c.jazz;
            let head = if j.blues { 24 } else { 32 };
            assert!(s[0].0 == Intro && [4, 8].contains(&s[0].1), "{id}: {s:?}");
            assert_eq!(
                (s[1], s[s.len() - 2], s[s.len() - 1]),
                ((Head, head), (Head, head), (Outro, 9)),
                "{id}"
            );
            let middle = &s[2..s.len() - 2];
            assert!(middle.iter().any(|x| x.0 == Solo), "{id}: {s:?}");
            for &(k, len) in middle {
                assert!(
                    k == Solo && u32::from(len) % j.chorus == 0 || (k, len) == (Trade, head),
                    "{id}: {s:?}"
                );
            }
            for (at, p) in &bars {
                // Trading fours: 4 bars of the soloist, 4 of the drums alone.
                if at.kind == Trade {
                    let drums_only = p.tracks().iter().all(|t| t.part == PART_DRUMS);
                    assert_eq!(drums_only, (at.pos / 4) % 2 == 1, "{id} bar {}", p.marker.bar);
                    trades += 1;
                }
                // The tag: the turnaround three times.
                if at.kind == Outro && at.pos < 6 {
                    assert_eq!(c.jazz_cbar(at), j.chorus - 2 + at.pos % 2);
                }
            }
            // The tonic held into the breath, where nothing starts.
            let (last, held) = (&bars[bars.len() - 1].1, &bars[bars.len() - 3].1);
            assert!(c.plan().is_breath(last.marker.bar) && last.n_tracks == 0, "{id}");
            for part in [PART_PAD, PART_BASS, PART_LEAD] {
                let n = jazz_notes(held, part);
                assert!(n.len() == 1 && n[0].0 == 0 && n[0].3 >= 250, "{id}: part {part} {n:?}");
            }
            assert_eq!(jazz_notes(held, PART_PAD)[0].1, c.jazz.chart.voicing(0).notes.to_vec());
        }
        assert!(trades > 0, "some tracks trade fours");
    }

    // REQ: GEN-15
    #[test]
    fn jazz_comping_is_rootless_sparse_under_the_lead_and_never_on_every_beat() {
        // (stabs, bars) while a line plays and in its rests.
        let (mut busy, mut free) = ((0u32, 0u32), (0u32, 0u32));
        for seed in 0..16u32 {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (at, p) in &bars {
                if at.kind == SectionKind::Outro && at.pos >= 6 {
                    continue;
                }
                let (chords, _, next) = c.jazz_chords(c.jazz_cbar(at));
                let stabs: Vec<_> = jazz_notes(p, PART_PAD).into_iter().filter(|n| n.4).collect();
                if p.tracks().iter().all(|t| t.part == PART_DRUMS) {
                    continue;
                }
                assert!(
                    (1..=3).contains(&stabs.len()),
                    "seed {seed} bar {}: {stabs:?}",
                    p.marker.bar
                );
                assert!(stabs.iter().filter(|n| n.0 % 960 <= 8).count() < 4, "never every beat");
                for (tick, notes, ..) in &stabs {
                    // The "and" of 4 (straight in a bossa) anticipates the next bar's chord.
                    let ch = if *tick >= 3 * 960 + 400 {
                        c.jazz.chart.chord(next)
                    } else {
                        // (Humanised by up to 4 ticks either way.)
                        chords[((*tick + 8) / 960) as usize]
                    };
                    assert!(notes.len() <= 4);
                    for &n in notes {
                        let s = ch.above(n);
                        let q = ch.quality;
                        assert!(
                            s == q.third() || s == q.seventh() || q.extensions().contains(&s),
                            "seed {seed} bar {}: {n} on {ch:?}",
                            p.marker.bar
                        );
                    }
                }
                let lines = [PART_LEAD, PART_PAD]
                    .iter()
                    .any(|&part| jazz_notes(p, part).iter().any(|n| !n.4));
                let acc = if lines { &mut busy } else { &mut free };
                acc.0 += stabs.len() as u32;
                acc.1 += 1;
            }
            // Each voice moves at most 4 semitones from chord to chord within the chorus.
            let ch = &c.jazz.chart;
            for i in 1..ch.len_slots() {
                let (a, b) = (ch.voicing(i - 1).notes, ch.voicing(i).notes);
                assert!(
                    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 4),
                    "seed {seed} slot {i}: {a:?} {b:?}"
                );
            }
        }
        let (b, f) = (busy.0 as f32 / busy.1 as f32, free.0 as f32 / free.1 as f32);
        assert!(b < f - 0.2, "stabs per bar: {b} under the lead, {f} in its rests");
    }

    // REQ: GEN-15
    #[test]
    fn jazz_bass_walks_into_each_change_two_feels_the_first_head_and_bossas_root_fifth() {
        // Semitones between pitch classes (0–6).
        let near = |a: u8, pc: u8| {
            let d = (i16::from(a % 12) - i16::from(pc % 12)).rem_euclid(12) as u8;
            d.min(12 - d)
        };
        let (mut walked, mut two) = (0, 0);
        for seed in jazz_seeds(Variant::Medium, 8)
            .into_iter()
            .chain(jazz_seeds(Variant::Up, 4))
        {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            let first_head = c
                .plan()
                .sections()
                .iter()
                .position(|s| s.0 == SectionKind::Head)
                .unwrap();
            for w in bars.windows(2) {
                let ((at, p), (at2, _)) = (&w[0], &w[1]);
                let b = jazz_notes(p, PART_BASS);
                let cbar = c.jazz_cbar(at);
                let (chords, ..) = c.jazz_chords(cbar);
                if at.kind == SectionKind::Head && at.section == first_head && !c.jazz_in_b(cbar) {
                    let ticks: Vec<i32> = b.iter().map(|n| (n.0 + 8) / 960 * 960).collect();
                    assert_eq!(ticks, [0, 1920], "seed {seed} bar {}: two-feel", p.marker.bar);
                    two += 1;
                }
                if at.kind != SectionKind::Solo || at2.kind != SectionKind::Solo {
                    continue;
                }
                let ticks: Vec<i32> = b.iter().map(|n| (n.0 + 8) / 960 * 960).collect();
                assert_eq!(
                    ticks,
                    [0, 960, 1920, 2880],
                    "seed {seed} bar {}: quarters",
                    p.marker.bar
                );
                assert!(
                    chords[0].is_chord_tone(b[0].1[0]),
                    "seed {seed} bar {}: beat 1",
                    p.marker.bar
                );
                // Into the next chord: a half or whole step, or its fifth, from its root.
                let (next, ..) = c.jazz_chords(c.jazz_cbar(at2));
                let d = near(b[3].1[0], next[0].root);
                assert!(
                    d <= 2 || d == 5,
                    "seed {seed} bar {}: {} into {:?}",
                    p.marker.bar,
                    b[3].1[0],
                    next[0]
                );
                if chords[2] != chords[1] {
                    let d = near(b[1].1[0], chords[2].root);
                    assert!(d <= 2 || d == 5, "seed {seed} bar {}: beat 2", p.marker.bar);
                }
                walked += 1;
            }
        }
        assert!(walked > 100 && two > 20, "{walked} walking bars, {two} two-feel");
        // A bossa: root and fifth on 1, the "and" of 2, 3 and the "and" of 4.
        for seed in jazz_seeds(Variant::Bossa, 3) {
            let (_, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (at, p) in bars.iter().filter(|(at, _)| at.kind == SectionKind::Solo) {
                let ticks: Vec<i32> = jazz_notes(p, PART_BASS).iter().map(|n| (n.0 + 8) / 240 * 240).collect();
                assert_eq!(ticks, [0, 1440, 1920, 3360], "seed {seed} {at:?}");
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn jazz_rides_on_every_beat_with_the_hat_on_2_and_4_and_swings_in_triplets() {
        let hits = |p: &Pattern, note: u8| -> Vec<(i32, u8)> {
            jazz_notes(p, PART_DRUMS)
                .iter()
                .filter(|n| n.1[0] == note)
                .map(|n| (n.0, n.2))
                .collect()
        };
        let (mut swung, mut checked) = (0, 0);
        for seed in jazz_seeds(Variant::Medium, 4) {
            let (_, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (at, p) in &bars {
                if !matches!(at.kind, SectionKind::Head | SectionKind::Solo) {
                    continue;
                }
                let ride: Vec<i32> = hits(p, RIDE).iter().map(|h| h.0).collect();
                assert_eq!(
                    ride,
                    [0, 960, 1600, 1920, 2880, 3520],
                    "seed {seed} bar {}",
                    p.marker.bar
                );
                let hat: Vec<i32> = hits(p, PEDAL_HAT).iter().map(|h| h.0).collect();
                assert_eq!(hat, [960, 2880]);
                for (t, v) in hits(p, KICK) {
                    assert!(t % 960 != 0 || v <= 40 || (at.pos == 0 && t == 0), "feathered: {v}");
                }
                for (t, v) in hits(p, SNARE) {
                    assert!(t % 960 != 320 || v <= 35 || at.pos + 1 == at.len, "ghost {v}");
                }
                checked += 1;
                // The lines' and the comping's swung 8ths: on the triplet's third step.
                for part in [PART_LEAD, PART_PAD] {
                    for n in jazz_notes(p, part) {
                        let in_beat = n.0.rem_euclid(960);
                        if (500..=760).contains(&in_beat) {
                            assert!(
                                (in_beat - 640).abs() <= 4,
                                "seed {seed} bar {}: {in_beat}",
                                p.marker.bar
                            );
                            swung += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 100 && swung > 200, "{checked} bars, {swung} swung 8ths");
        // Lighter above 200 BPM; a bossa straight, its hats on every 8th; a ballad's brushes on every beat.
        for seed in jazz_seeds(Variant::Up, 3) {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            let a = bars
                .iter()
                .find(|(at, _)| at.kind == SectionKind::Solo)
                .map(|(_, p)| hits(p, RIDE)[2].0);
            assert!(a.unwrap() < 1600 || c.bpm() <= 200, "{a:?} at {}", c.bpm());
        }
        for seed in jazz_seeds(Variant::Bossa, 2) {
            let (_, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (_, p) in bars.iter().filter(|(at, _)| at.kind == SectionKind::Solo) {
                let hat: Vec<i32> = hits(p, CLOSED_HAT).iter().map(|h| h.0).collect();
                assert_eq!(hat, (0..8).map(|k| k * 480).collect::<Vec<_>>());
                assert!(!hits(p, SIDE_STICK).is_empty());
            }
        }
        for seed in jazz_seeds(Variant::Ballad, 2) {
            let (_, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (_, p) in bars.iter().filter(|(at, _)| at.kind == SectionKind::Head) {
                let swirl: Vec<i32> = hits(p, BRUSH_SWIRL).iter().map(|h| h.0).collect();
                assert_eq!(swirl, [0, 960, 1920, 2880]);
            }
        }
    }

    // REQ: GEN-15
    #[test]
    fn jazz_heads_repeat_their_a_phrase_but_its_last_bar_and_land_on_chord_tones() {
        // A bar's line, without the humanising: (step, note).
        let line = |p: &Pattern| -> Vec<(usize, u8)> {
            p.tracks()
                .iter()
                .filter(|t| t.part == PART_LEAD)
                .flat_map(|t| {
                    t.steps[..16]
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| !s.is_rest())
                        .map(|(i, s)| (i, s.note))
                })
                .collect()
        };
        let (mut heads, mut varied, mut strong) = (0, 0, 0);
        for seed in 0..30u32 {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            let start = bars.iter().position(|(at, _)| at.kind == SectionKind::Head).unwrap();
            let unit = if c.jazz.blues { 12 } else { 8 };
            let repeats: &[usize] = if c.jazz.blues { &[1] } else { &[1, 3] };
            let bar = |a: usize, k: usize| line(&bars[start + a * unit + k].1);
            for &a in repeats {
                for k in 0..unit - 1 {
                    assert_eq!(bar(0, k), bar(a, k), "seed {seed}: A{} bar {k}", a + 1);
                }
                varied += usize::from(bar(0, unit - 1) != bar(a, unit - 1));
            }
            heads += 1;
            // Chord tones on the strong beats (A1 plays over its own chords).
            for k in 0..unit {
                let (at, p) = &bars[start + k];
                let (chords, ..) = c.jazz_chords(c.jazz_cbar(at));
                for (tick, notes, ..) in jazz_notes(p, PART_LEAD) {
                    if (tick + 4).rem_euclid(1920) <= 8 {
                        let ch = chords[((tick + 8) / 960) as usize];
                        assert!(ch.is_chord_tone(notes[0]), "seed {seed} bar {k}");
                        strong += 1;
                    }
                }
            }
        }
        assert!(
            heads == 30 && varied >= 20 && strong > 100,
            "{varied} varied last bars, {strong} strong notes"
        );
    }

    // REQ: GEN-15
    #[test]
    fn jazz_solos_breathe_stay_on_the_chord_scales_and_land_on_chord_tones() {
        let (mut notes, mut in_scale, mut on_beat, mut breaths, mut bars_n, mut triplets) = (0, 0, 0, 0, 0, 0);
        for seed in 0..12u32 {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            for (at, p) in bars.iter().filter(|(at, _)| at.kind == SectionKind::Solo) {
                let (chords, ..) = c.jazz_chords(c.jazz_cbar(at));
                let line: Vec<_> = [PART_LEAD, PART_PAD]
                    .iter()
                    .flat_map(|&part| jazz_notes(p, part).into_iter().filter(|n| !n.4))
                    .collect();
                bars_n += 1;
                if line.iter().all(|n| n.0 < 1900) {
                    breaths += 1;
                }
                for n in &line {
                    let ch = chords[((n.0 + 8) / 960).clamp(0, 3) as usize];
                    notes += 1;
                    in_scale += usize::from(ch.in_scale(n.1[0]));
                    if n.0.rem_euclid(960) <= 4 || n.0.rem_euclid(960) >= 956 {
                        assert!(
                            ch.is_chord_tone(n.1[0]),
                            "seed {seed} bar {}: {n:?} on {ch:?}",
                            p.marker.bar
                        );
                        on_beat += 1;
                    }
                    if (n.0.rem_euclid(960) - 320).abs() <= 4 {
                        triplets += 1;
                    }
                    assert!((jazz::LINE_LOW..=jazz::LINE_HIGH).contains(&n.1[0]));
                }
            }
        }
        let share = in_scale as f32 / notes as f32;
        assert!(share > 0.8, "{share} of the solo notes in the chord-scale");
        assert!(
            on_beat > 300 && triplets > 20,
            "{on_beat} on the beat, {triplets} triplets"
        );
        assert!(breaths * 8 > bars_n, "{breaths} of {bars_n} bars breathe");
    }

    // REQ: GEN-15
    #[test]
    fn jazz_keeps_within_the_boards_twelve_font_voices() {
        for seed in 0..16u32 {
            let (c, bars) = jazz_song(&format!("g3 st=jazz s={seed:x}"));
            let bar_ticks = c.bar_ticks() as i64;
            // Sounding melodic notes (start, end, comping) over the track; drum hits per tick.
            let mut spans = Vec::new();
            for (_, p) in &bars {
                let at = i64::from(p.marker.bar) * bar_ticks;
                for part in [PART_BASS, PART_LEAD, PART_PAD, PART_ARP, PART_FX] {
                    for (tick, notes, _, gate, chord) in jazz_notes(p, part) {
                        let s = at + i64::from(tick);
                        for _ in &notes {
                            spans.push((s, s + 30 * i64::from(gate), chord));
                        }
                    }
                }
                let drums = jazz_notes(p, PART_DRUMS);
                for n in &drums {
                    assert!(
                        drums.iter().filter(|m| m.0 == n.0).count() <= 4,
                        "seed {seed}: drums at once"
                    );
                }
            }
            for &(s, ..) in &spans {
                let on: Vec<_> = spans.iter().filter(|x| x.0 <= s && s < x.1).collect();
                let comp = on.iter().filter(|x| x.2).count();
                assert!(
                    comp <= 4 && on.len() <= 8,
                    "seed {seed} tick {s}: {comp} comping, {} in all",
                    on.len()
                );
            }
        }
    }

    // REQ: GEN-15, GEN-11
    #[test]
    fn an_endless_jazz_session_keeps_its_variants_tempos() {
        let mut e = crate::generative::endless::Endless::new(Default::default());
        let mut id = TrackId::parse("g3 st=jazz s=1").unwrap();
        let (mut fast, mut slow) = (0, 0);
        for _ in 0..150 {
            id = e.next(&id);
            let mut text = String::new();
            id.write(&mut text).unwrap();
            assert_eq!(TrackId::parse(&text), Some(id), "{text}");
            let bpm = Composer::tempo_of(&id);
            fast += usize::from(bpm > 200);
            slow += usize::from(bpm < 80);
        }
        assert!(
            fast > 5 && slow > 5,
            "{fast} faster than 200 BPM, {slow} slower than 80"
        );
    }
}

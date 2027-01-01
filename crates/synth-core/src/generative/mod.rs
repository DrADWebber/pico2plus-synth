// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Generative EDM (SPEC §13, REQ GEN-5 … GEN-9): a track id (version, seed, mood) → patterns, bar by bar.
//! Everything here follows DECISIONS D-17: integer randomness, plain `f32` arithmetic, so a track is the same on
//! every CPU.

pub mod arrange;
pub mod ca;
pub mod compose;
pub mod endless;
pub mod euclid;
pub mod figure;
pub mod groove;
pub mod harmony;
pub mod jazz;
pub mod lsystem;
pub mod maps;
pub mod orbit;
pub mod pink;
pub mod riff;
pub mod rng;
pub mod style;
pub mod style_grooves;

use style::{Meter, StyleId};

/// The generator version: bump it whenever the output for some id changes (SPEC §13.10).
pub const GEN_VERSION: u16 = 3;

/// What steers the generators: each 0..=100, tempo range in BPM (60..=200, min ≤ max; 0 = the style's range).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mood {
    pub energy: u8,
    pub darkness: u8,
    pub density: u8,
    pub chaos: u8,
    pub tempo_min: u8,
    pub tempo_max: u8,
}

impl Default for Mood {
    fn default() -> Self {
        Mood {
            energy: 60,
            darkness: 50,
            density: 50,
            chaos: 30,
            tempo_min: 0,
            tempo_max: 0,
        }
    }
}

/// A whole track: generator version, style, seed, mood and meter. Text form:
/// `g3 st=house s=0000002a e=60 d=50 n=50 c=30` (plus `t=122-128` when the tempo range isn't the style's, and
/// `m=34` or `m=68` for 3/4 or 6/8, SPEC §13.15.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackId {
    pub version: u16,
    pub style: StyleId,
    pub seed: u32,
    pub mood: Mood,
    /// 4/4 unless the id asks (`m=`): never drawn (owner), and only where the style allows it.
    pub meter: Meter,
}

impl TrackId {
    /// Parses the text form; missing mood keys take the defaults. `None` for anything malformed.
    pub fn parse(s: &str) -> Option<TrackId> {
        let mut words = s.split_whitespace();
        let version = words.next()?.strip_prefix('g')?.parse().ok()?;
        let mut id = TrackId {
            version,
            style: StyleId::House,
            seed: 0,
            mood: Mood::default(),
            meter: Meter::Four4,
        };
        let pct = |v: &str| v.parse::<u8>().ok().filter(|&x| x <= 100);
        for w in words {
            let (k, v) = w.split_once('=')?;
            match k {
                "st" => id.style = StyleId::from_key(v)?,
                "s" => id.seed = u32::from_str_radix(v, 16).ok()?,
                "e" => id.mood.energy = pct(v)?,
                "d" => id.mood.darkness = pct(v)?,
                "n" => id.mood.density = pct(v)?,
                "c" => id.mood.chaos = pct(v)?,
                "t" => {
                    let (lo, hi) = v.split_once('-')?;
                    let (lo, hi) = (lo.parse::<u8>().ok()?, hi.parse::<u8>().ok()?);
                    if !(60..=200).contains(&lo) || !(lo..=200).contains(&hi) {
                        return None;
                    }
                    (id.mood.tempo_min, id.mood.tempo_max) = (lo, hi);
                }
                "m" => {
                    id.meter = [Meter::Three4, Meter::Six8].into_iter().find(|m| m.key() == Some(v))?;
                }
                _ => return None,
            }
        }
        // A meter only for a style that has it (checked last: `st=` may come after `m=`).
        if !id.style.style().meters.contains(&id.meter) {
            return None;
        }
        Some(id)
    }

    pub fn write(&self, w: &mut impl core::fmt::Write) -> core::fmt::Result {
        let m = &self.mood;
        write!(
            w,
            "g{} st={} s={:08x} e={} d={} n={} c={}",
            self.version,
            self.style.key(),
            self.seed,
            m.energy,
            m.darkness,
            m.density,
            m.chaos
        )?;
        if m.tempo_min > 0 {
            write!(w, " t={}-{}", m.tempo_min, m.tempo_max)?;
        }
        if let Some(k) = self.meter.key() {
            write!(w, " m={k}")?;
        }
        Ok(())
    }
}

/// The event hash of the first `bars` bars of a track (SPEC §13.10): the composer and a sequencer alone, exactly as
/// `synth-host gen --hash` and the board play it (kit `SetParam`s at sample 0, then the sequencer's events by
/// sample; stop at the last bar's end; 2 s of tail). `info` is what `Composer::learn` gets (factory patches).
/// Uses ~25 KB of stack: for the host and tests.
pub fn event_hash(id: &TrackId, bars: u32, info: impl Fn(u8) -> Option<(crate::engine::EngineKind, f32)>) -> u32 {
    use crate::event::EventKind;
    use crate::seq::hash::EventHash;
    use crate::seq::pattern::Pattern;
    use crate::seq::{SeqEvent, Sequencer};
    use crate::{BLOCK, NUM_PARTS, SAMPLE_RATE};
    let mut c = compose::Composer::new(id);
    c.learn(info);
    let bars = bars.clamp(1, c.bars());
    let mut seq = Sequencer::new();
    seq.handle(SeqEvent::Start);
    let (mut pattern, mut loads) = (Pattern::new(), [None; NUM_PARTS]);
    let mut hash = EventHash::new();
    let (mut made, mut end, mut stopped) = (0, None::<u64>, false);
    let tail = (2.0 * SAMPLE_RATE) as u64;
    for block in 0u64.. {
        let now = block * BLOCK as u64;
        if made < bars && seq.wants_pattern() && c.next_bar(&mut pattern, &mut loads) {
            if loads[usize::from(compose::PART_DRUMS)].is_some() {
                for &(id, value) in c.kit() {
                    hash.event(
                        now,
                        &EventKind::SetParam {
                            part: compose::PART_DRUMS,
                            id,
                            value,
                        },
                    );
                }
            }
            seq.submit(&pattern);
            made += 1;
        }
        if end.is_none() && block > 0 {
            end = Some(seq.clock().sample_of(u64::from(bars) * c.bar_ticks()));
        }
        if !stopped && end.is_some_and(|e| now + BLOCK as u64 > e) {
            seq.handle(SeqEvent::Stop);
            stopped = true;
        }
        if end.is_some_and(|e| now >= e + tail) {
            break;
        }
        seq.run_block();
        for &(frame, kind) in seq.last_events() {
            hash.event(now + u64::from(frame), &kind);
        }
    }
    hash.value()
}

/// Steps with hits (bit i = step i), accents, length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rhythm {
    pub hits: u64,
    pub accents: u64,
    pub len: u8,
}

/// Scale degrees relative to the chord root, one per step; `REST` for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Melody {
    pub degrees: [i8; 64],
    pub len: u8,
}

impl Melody {
    pub const REST: i8 = i8::MIN;

    pub const fn rests(len: u8) -> Self {
        Melody {
            degrees: [Melody::REST; 64],
            len,
        }
    }
}

impl Rhythm {
    pub fn hit(&self, i: u8) -> bool {
        i < 64 && self.hits & (1 << i) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the board and the host learn about the factory patches (engine, cutoff), from the checked-in image.
    fn factory_info(i: u8) -> Option<(crate::engine::EngineKind, f32)> {
        static FACTORY: &[u8] = include_bytes!("../../../../firmware/assets/factory.bin");
        crate::storage::library::factory_patch(FACTORY, usize::from(i)).map(|p| {
            (
                crate::engine::EngineKind::of(&p),
                p.get(crate::params::ids::FILTER_CUTOFF),
            )
        })
    }

    // REQ: GEN-9
    #[test]
    fn golden_hashes_of_generator_version_3() {
        // SPEC §13.10: these pin GEN_VERSION 3. A change here means the output of an id changed: bump GEN_VERSION
        // and re-pin (never re-pin without the bump). G1 (M7.8) pinned 6120ea86, ff39b2ec, f5db4bb1;
        // G2 (more progressions, harmony per section, chord colours) 1aa32675, 6f570de4, b4dbecc9; G3
        // (generated progressions, phrase substitutions, half-time harmony, the relative major, key
        // lifts, pedal and inverted basses) these; the host's
        // `synth-host gen <id> --bars 32 --hash` gives the same (synth-host test).
        assert_eq!(GEN_VERSION, 3);
        let ids = [
            "g3 s=1",
            "g3 s=2a e=90 d=80 n=70 c=80 t=128-132",
            "g3 st=techno s=ffffffff e=10 d=10 n=20 c=0 t=100-110",
        ];
        let got: Vec<u32> = ids
            .iter()
            .map(|id| event_hash(&TrackId::parse(id).unwrap(), 32, factory_info))
            .collect();
        assert_eq!(got, GOLDEN, "{:08x?}", got);
    }

    const GOLDEN: [u32; 3] = [0x17ce_3265, 0xa847_3b72, 0xb4db_ecc9];

    // REQ: GEN-9, GEN-13
    #[test]
    fn the_old_styles_keep_their_events() {
        // SPEC §13.15.2: pinned, before PLAN M9.1 changed anything. Phase 9 adds styles, sound sets and
        // forms; none of it may change these (a change here means an old style's output changed: see §13.10).
        let got: Vec<u32> = OLD_STYLES
            .iter()
            .map(|(id, _)| event_hash(&TrackId::parse(id).unwrap(), 16, factory_info))
            .collect();
        let want: Vec<u32> = OLD_STYLES.iter().map(|x| x.1).collect();
        assert_eq!(got, want, "{:08x?}", got);
    }

    const OLD_STYLES: [(&str, u32); 10] = [
        ("g3 st=house s=91 e=70 d=40 n=60 c=20", 0xc974_9735),
        ("g3 st=techno s=92 e=80 d=70 n=50 c=50", 0x0eb4_e460),
        ("g3 st=electro s=93 e=60 d=60 n=40 c=30", 0x9675_1601),
        ("g3 st=trance s=94 e=75 d=30 n=70 c=40", 0xf87b_72d0),
        ("g3 st=dnb s=95 e=85 d=60 n=50 c=60", 0x09d5_8bfc),
        ("g3 st=breakbeat s=96 e=65 d=50 n=50 c=70", 0xbf59_7c21),
        ("g3 st=dubstep s=97 e=70 d=80 n=40 c=50", 0xcf98_7efc),
        ("g3 st=synthwave s=98 e=55 d=20 n=60 c=30", 0x5d5c_0eb2),
        ("g3 st=italo s=99 e=65 d=30 n=55 c=25", 0xed00_f5cb),
        ("g3 st=acid s=9a e=75 d=70 n=50 c=80", 0xf9dc_7478),
    ];

    // REQ: GEN-9, GEN-13, GEN-16, GEN-17
    #[test]
    fn the_phase_9_styles_keep_their_events() {
        // Pinned (PLAN M9.6) for every style after acid: the styles of M9.1–M9.5 with the code before
        // M9.6 (their whole tracks' hashes for 4 seeds each were the same before and after it), and M9.6's own. Adding
        // a style must not change these (a change here means a style's output changed: see SPEC §13.10).
        let got: Vec<u32> = PHASE_9_STYLES
            .iter()
            .map(|(id, _)| event_hash(&TrackId::parse(id).unwrap(), 16, factory_info))
            .collect();
        let want: Vec<u32> = PHASE_9_STYLES.iter().map(|x| x.1).collect();
        assert_eq!(got, want, "{:08x?}", got);
        let got: Vec<u32> = TABLE_STYLES
            .iter()
            .map(|(id, _)| event_hash(&TrackId::parse(id).unwrap(), 16, factory_info))
            .collect();
        let want: Vec<u32> = TABLE_STYLES.iter().map(|x| x.1).collect();
        assert_eq!(got, want, "{:08x?}", got);
        // Every style has a pin, here or in one of the other lists.
        for st in super::style::StyleId::ALL {
            let key = format!("st={}", st.key());
            assert!(
                OLD_STYLES
                    .iter()
                    .chain(&PHASE_9_STYLES)
                    .chain(&TABLE_STYLES)
                    .any(|(id, _)| id.split_whitespace().any(|w| w == key)),
                "{st:?} has no pinned hash"
            );
        }
    }

    const PHASE_9_STYLES: [(&str, u32); 11] = [
        ("g3 st=minimal s=1", 0xa32b_a25f),
        ("g3 st=ambient s=1", 0xc801_5e81),
        ("g3 st=eurodance s=1", 0xfb32_fb76),
        ("g3 st=pop80 s=1", 0xe9f4_231d),
        ("g3 st=chiptune s=1", 0x5779_8fb9),
        ("g3 st=metal s=1", 0xabde_a26e),
        ("g3 st=cutup s=1", 0x5988_33cc),
        ("g3 st=jazz s=1", 0x206f_6855),
        ("g3 st=dubtechno s=1", 0x1f21_e8e2),
        ("g3 st=garage s=1", 0x2802_6c67),
        ("g3 st=lofi s=1", 0x0905_9956),
    ];

    /// The table styles (SPEC §13.15.13), pinned when they were written.
    const TABLE_STYLES: [(&str, u32); 11] = [
        ("g3 st=reggae s=1", 0xa291_8667),
        ("g3 st=ska s=1", 0xfcbc_69bb),
        ("g3 st=funk s=1", 0x4678_357a),
        ("g3 st=berlin s=1", 0x596b_7465),
        ("g3 st=blues s=1", 0xee46_0bb6),
        ("g3 st=afro s=1", 0x0f86_9130),
        ("g3 st=latin s=1", 0x547b_176c),
        ("g3 st=baroque s=1", 0xeb38_13b2),
        ("g3 st=triphop s=1", 0xa37b_5199),
        ("g3 st=psytrance s=1", 0xd75e_4ae6),
        ("g3 st=jungle s=1", 0x48ac_5dd8),
    ];

    // REQ: GEN-8
    #[test]
    fn the_mood_steers_energy_scales_and_density() {
        use crate::seq::pattern::Pattern;
        use compose::Composer;
        // Note-ons per bar and active tracks per bar over a whole track, and its tempo and scale.
        let measure = |id: &str| {
            let mut c = Composer::new(&TrackId::parse(id).unwrap());
            let (bpm, major) = (c.bpm(), c.scale_is_major());
            let (mut p, mut loads) = (Pattern::new(), [None; crate::NUM_PARTS]);
            let (mut notes, mut tracks, mut bars) = (0u32, 0u32, 0u32);
            while c.next_bar(&mut p, &mut loads) {
                tracks += u32::from(p.n_tracks);
                notes += p
                    .tracks()
                    .iter()
                    .map(|t| t.steps[..16].iter().filter(|s| !s.is_rest()).count() as u32)
                    .sum::<u32>();
                bars += 1;
            }
            (notes as f32 / bars as f32, tracks as f32 / bars as f32, bpm, major)
        };
        let mean = |mood: &str, f: &dyn Fn((f32, f32, u32, bool)) -> f32| {
            (0..20).map(|s| f(measure(&format!("g3 s={s:x} {mood}")))).sum::<f32>() / 20.0
        };
        let notes = |m| mean(m, &|x| x.0);
        assert!(notes("e=90") > notes("e=20"), "more notes per bar with energy");
        let tempo = |m| mean(m, &|x| x.2 as f32);
        assert!(tempo("e=90") > tempo("e=20"), "faster with energy");
        let minor = |m| mean(m, &|x| if x.3 { 0.0 } else { 1.0 });
        assert!(minor("d=90") > minor("d=10"), "more minor scales when dark");
        let roles = |m| mean(m, &|x| x.1);
        assert!(roles("n=90") > roles("n=10"), "more roles playing with density");
    }

    // REQ: GEN-9, GEN-13
    #[test]
    fn meters_come_only_from_the_id_and_only_where_the_style_has_them() {
        // SPEC §13.15.3: `m=34`/`m=68` round-trip; refused for a style without that meter (wherever `st=` is); no
        // `m=` prints as before; the plan never draws 3/4 or 6/8 on its own.
        for (text, meter) in [
            ("g3 st=minimal s=1 m=34", Meter::Three4),
            ("g3 m=68 st=minimal s=1", Meter::Six8),
        ] {
            let id = TrackId::parse(text).unwrap();
            assert_eq!(id.meter, meter, "{text}");
            let mut s = String::new();
            id.write(&mut s).unwrap();
            assert!(
                s.ends_with(meter.key().map(|k| format!(" m={k}")).unwrap().as_str()),
                "{s}"
            );
            assert_eq!(TrackId::parse(&s), Some(id), "round trip");
            let c = compose::Composer::new(&id);
            assert_eq!((c.meter(), c.steps_per_bar(), c.bar_ticks()), (meter, 12, 2_880));
        }
        for bad in [
            "g3 st=house s=1 m=34",
            "g3 m=68 s=1",
            "g3 st=minimal m=44",
            "g3 st=minimal m=",
        ] {
            assert_eq!(TrackId::parse(bad), None, "{bad:?}");
        }
        let mut s = String::new();
        TrackId::parse("g3 st=minimal s=1").unwrap().write(&mut s).unwrap();
        assert_eq!(s, "g3 st=minimal s=00000001 e=60 d=50 n=50 c=30");
        // 200 minimal ids without `m=`, and the endless chain after one: 4/4, 16 steps in every bar written.
        let mut e = endless::Endless::new(Mood::default());
        for seed in 0..200u32 {
            let id = TrackId::parse(&format!("g3 st=minimal s={seed:x}")).unwrap();
            assert_eq!(id.meter, Meter::Four4);
            assert_eq!(e.next(&id).meter, Meter::Four4);
            let mut c = compose::Composer::new(&id);
            let mut p = crate::seq::pattern::Pattern::new();
            let mut loads = [None; crate::NUM_PARTS];
            for _ in 0..8 {
                assert!(c.next_bar(&mut p, &mut loads));
                assert_eq!(p.steps_per_bar, 16, "{seed}");
            }
        }
        // A meter holds through the endless chain (the style does).
        let id = TrackId::parse("g3 st=minimal s=1 m=68").unwrap();
        assert_eq!(e.next(&id).meter, Meter::Six8);
    }

    // REQ: GEN-9
    #[test]
    fn track_ids_parse_and_print() {
        let id = TrackId::parse("g3 s=2a e=90 d=80 n=70 c=80 t=128-132").unwrap();
        assert_eq!(id.seed, 42);
        assert_eq!(id.mood.energy, 90);
        assert_eq!((id.mood.tempo_min, id.mood.tempo_max), (128, 132));
        let mut s = String::new();
        id.write(&mut s).unwrap();
        assert_eq!(s, "g3 st=house s=0000002a e=90 d=80 n=70 c=80 t=128-132");
        assert_eq!(TrackId::parse(&s), Some(id), "round trip");
        // Missing keys: defaults (house, the style's tempo range).
        let plain = TrackId::parse("g3 s=1").unwrap();
        assert_eq!((plain.mood, plain.style), (Mood::default(), StyleId::House));
        assert_eq!(TrackId::parse("g3 st=techno s=1").unwrap().style, StyleId::Techno);
        let mut s = String::new();
        plain.write(&mut s).unwrap();
        assert_eq!(
            s, "g3 st=house s=00000001 e=60 d=50 n=50 c=30",
            "no t= for the style's range"
        );
        for bad in [
            "",
            "x1 s=1",
            "g3 s=zz",
            "g3 e=101",
            "g3 t=130-120",
            "g3 q=1",
            "g3 s",
            "g3 st=polka",
        ] {
            assert_eq!(TrackId::parse(bad), None, "{bad:?}");
        }
    }
}

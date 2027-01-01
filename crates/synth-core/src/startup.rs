// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What plays at power-up (PLAN M8.24, SPEC §15.7, CFG-1).
//!
//! The `start` entry of `/synth.json` decides (owner, PAT-8 with M8.24): when it names a source the menu
//! knows (`Start::menu_source`) that source starts (a generator, the drum machine, live MIDI through a font or the
//! SID); without one (or with one the board doesn't know) nothing starts by itself: the multi restored from flash
//! (PAT-8) waits for live MIDI through the synth engines. A font source looks for its font: `start.font`, else the
//! first suitable one in `/synth/soundfonts/`; without one it plays through the synth engines.
//!
//! A font is *suitable* when it is a General MIDI font (at least `GM_PRESETS` presets) and the board's PSRAM plan
//! takes it: loaded whole (an SF2 file of at most `Room::whole` bytes), or cut down per track from its preset data
//! (the preset data's image at most `Room::image` bytes, at most `Room::samples` sample headers). The fonts are tried
//! in this order: GeneralUser GS (any file whose name contains `generaluser`), then the other SF2 files, then SF3
//! files (their samples are decoded as they load: slower), each group by name; the first suitable one wins.
//!
//! The firmware lists the folder, then probes the fonts lazily through `choose_font`'s closure (opening a font and
//! copying its preset data takes a while), so a card with GeneralUser on it opens only that one.

use crate::config::Start;
use crate::generative::style::StyleId;
use crate::ui::menu::Source;

/// The fewest presets a General MIDI font has (its 128 melodic programs).
pub const GM_PRESETS: usize = 128;
/// The most fonts in the folder `choose_font` considers (the rest are ignored).
pub const FONTS_MAX: usize = 16;

/// What the board's PSRAM plan takes (the firmware's constants).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Room {
    /// The largest SF2 file loaded whole (with the room kept after it for a MIDI file).
    pub whole: u32,
    /// The largest preset-data image of a font cut down per track.
    pub image: u32,
    /// The most sample headers such a font may have.
    pub samples: u32,
}

/// A font as the firmware probed it (its file size from the listing; the rest from its preset data).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FontInfo {
    pub size: u32,
    pub presets: usize,
    /// The preset data's image (`sf2::subset::Subset::begin`'s length).
    pub image: u32,
    pub samples: u32,
    /// Ogg Vorbis samples.
    pub sf3: bool,
}

/// The font file's group in the order fonts are tried (0 first), or `None` if the name isn't a SoundFont's
/// (`.sf2`, `.sf3`, any case).
pub fn font_rank(name: &str) -> Option<u8> {
    let ext = name.len().checked_sub(4).and_then(|i| name.get(i..))?;
    let sf3 = if ext.eq_ignore_ascii_case(".sf2") {
        false
    } else if ext.eq_ignore_ascii_case(".sf3") {
        true
    } else {
        return None;
    };
    Some(if contains_ignore_case(name, "generaluser") {
        0
    } else if sf3 {
        2
    } else {
        1
    })
}

fn contains_ignore_case(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// `a` is tried before `b` (both SoundFont names): by group, then by name, ignoring case.
fn before(a: &str, b: &str) -> bool {
    let (ra, rb) = (font_rank(a).unwrap_or(u8::MAX), font_rank(b).unwrap_or(u8::MAX));
    if ra != rb {
        return ra < rb;
    }
    let la = a.bytes().map(|c| c.to_ascii_lowercase());
    let lb = b.bytes().map(|c| c.to_ascii_lowercase());
    la.lt(lb)
}

/// The PSRAM plan takes the font (whole, or cut down per track).
pub fn fits(f: &FontInfo, room: &Room) -> bool {
    let whole = !f.sf3 && f.size <= room.whole;
    let cut = f.image <= room.image && f.samples <= room.samples;
    whole || cut
}

/// A General MIDI font the PSRAM plan takes.
pub fn suitable(f: &FontInfo, room: &Room) -> bool {
    f.presets >= GM_PRESETS && fits(f, room)
}

/// The font to start with: the index in `names` (a folder's entries, any files) of the first suitable SoundFont in
/// the order above. `probe(i)` reads font `i` (`None`: not a SoundFont after all, or unreadable); it is called only
/// for SoundFont names, in that order, until one suits. Only the first `FONTS_MAX` names are looked at.
pub fn choose_font(names: &[&str], room: &Room, mut probe: impl FnMut(usize) -> Option<FontInfo>) -> Option<usize> {
    let mut order = [0u8; FONTS_MAX];
    let mut n = 0usize;
    for (i, name) in names.iter().enumerate().take(FONTS_MAX) {
        if font_rank(name).is_none() {
            continue;
        }
        // Insertion sort (16 at most).
        let mut at = n;
        while at > 0 {
            let prev = order.get(at - 1).map_or(0, |&k| usize::from(k));
            if before(name, names.get(prev).copied().unwrap_or("")) {
                if let Some(slot) = order.get_mut(at) {
                    *slot = prev as u8;
                }
                at -= 1;
            } else {
                break;
            }
        }
        if let Some(slot) = order.get_mut(at) {
            *slot = i as u8;
        }
        n += 1;
    }
    order
        .iter()
        .take(n)
        .map(|&k| usize::from(k))
        .find(|&i| probe(i).is_some_and(|f| suitable(&f, room)))
}

/// Which font the start-up source needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FontWant<'a> {
    /// None (engines, SID).
    None,
    /// This one (`start.font`).
    Path(&'a str),
    /// The best in the font folder (`choose_font`).
    Search,
}

/// What to start, before the font is looked for and loaded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StartPlan<'a> {
    /// What plays if the font (when one is wanted) loads.
    pub source: Source,
    /// The generator's style (`start.style`); `None`: as it is.
    pub style: Option<StyleId>,
    pub font: FontWant<'a>,
    /// Something in `start` that was ignored, for the console.
    pub warning: Option<&'static str>,
}

/// The start-up plan from the settings' `start` entry (or its absence).
pub fn plan(start: Option<&Start>) -> StartPlan<'_> {
    // Nothing started: the restored multi, live MIDI through the synth engines (PAT-8).
    let default = StartPlan {
        source: Source::LiveEngines,
        style: None,
        font: FontWant::None,
        warning: None,
    };
    let Some(st) = start else {
        return default;
    };
    let Some(source) = st.menu_source() else {
        return StartPlan {
            warning: Some(
                "start: unknown source or set (generator|live|drums, engines|font|sid): nothing started, live MIDI instead",
            ),
            ..default
        };
    };
    let (style, style_warning) = if st.style.is_empty() {
        (None, None)
    } else {
        match StyleId::ALL
            .into_iter()
            .find(|s| s.key().eq_ignore_ascii_case(&st.style))
        {
            Some(s) => (Some(s), None),
            None => (None, Some("start: unknown style: the generator's own instead")),
        }
    };
    let font = match source {
        Source::GenFont | Source::LiveFont if st.font.is_empty() => FontWant::Search,
        Source::GenFont | Source::LiveFont => FontWant::Path(&st.font),
        _ => FontWant::None,
    };
    StartPlan {
        source,
        style,
        font,
        warning: style_warning,
    }
}

/// What plays once the font was looked for: a font source without a font goes to the synth engines.
pub fn source_after(source: Source, font_loaded: bool) -> Source {
    match source {
        Source::GenFont if !font_loaded => Source::GenEngines,
        Source::LiveFont if !font_loaded => Source::LiveEngines,
        s => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use std::vec::Vec as StdVec;

    /// The board's room (firmware/src/main.rs: LOAD_MAX − SF_MIDI_ROOM, GEN_PDTA_LEN, SF_MARK_MAX).
    const ROOM: Room = Room {
        whole: 0x78_E000 - 0x4_0000,
        image: 256 * 1024,
        samples: 2_000,
    };

    fn sf2(size: u32, presets: usize) -> FontInfo {
        FontInfo {
            size,
            presets,
            image: 120_000,
            samples: 900,
            sf3: false,
        }
    }

    /// The card's folder: names, and per name its probe (`None`: not a font).
    fn pick(entries: &[(&str, Option<FontInfo>)]) -> (Option<usize>, StdVec<usize>) {
        let names: StdVec<&str> = entries.iter().map(|e| e.0).collect();
        let mut probed = StdVec::new();
        let r = choose_font(&names, &ROOM, |i| {
            probed.push(i);
            entries[i].1
        });
        (r, probed)
    }

    // REQ: CFG-1
    #[test]
    fn generaluser_wins_and_is_the_only_font_opened() {
        let entries = [
            ("FluidR3_GM.sf2", Some(sf2(141_000_000, 189))),
            (
                "MuseScore_General.sf3",
                Some(FontInfo {
                    sf3: true,
                    ..sf2(38_000_000, 300)
                }),
            ),
            ("TimGM6mb.sf2", Some(sf2(5_700_000, 129))),
            ("GeneralUser-GS.sf2", Some(sf2(30_800_000, 260))),
        ];
        let (r, probed) = pick(&entries);
        assert_eq!(r, Some(3));
        assert_eq!(probed, [3]);
        // Any spelling.
        assert_eq!(font_rank("GENERALUSER GS v1.471.SF2"), Some(0));
        assert_eq!(font_rank("generaluser_gs.sf3"), Some(0));
    }

    // REQ: CFG-1
    #[test]
    fn without_generaluser_sf2_before_sf3_then_by_name() {
        let entries = [
            (
                "a.sf3",
                Some(FontInfo {
                    sf3: true,
                    ..sf2(30_000_000, 200)
                }),
            ),
            ("Zeta.sf2", Some(sf2(30_000_000, 200))),
            ("alpha.SF2", Some(sf2(30_000_000, 200))),
            ("readme.txt", None),
        ];
        let (r, probed) = pick(&entries);
        assert_eq!(r, Some(2));
        assert_eq!(probed, [2]);
        assert_eq!(font_rank("readme.txt"), None);
        assert_eq!(font_rank("sf2"), None);
        assert_eq!(font_rank(".sf2"), Some(1));
    }

    // REQ: CFG-1
    #[test]
    fn fonts_that_are_not_gm_or_do_not_fit_are_passed_over() {
        let too_few = sf2(1_000_000, 12);
        let big_pdta = FontInfo {
            image: ROOM.image + 1,
            ..sf2(ROOM.whole + 1, 200)
        };
        let many_samples = FontInfo {
            samples: ROOM.samples + 1,
            ..sf2(ROOM.whole + 1, 200)
        };
        let entries = [
            ("GeneralUser-GS.sf2", None),
            ("a.sf2", Some(too_few)),
            ("b.sf2", Some(big_pdta)),
            ("c.sf2", Some(many_samples)),
            (
                "d.sf3",
                Some(FontInfo {
                    sf3: true,
                    ..sf2(2_000_000, 128)
                }),
            ),
        ];
        let (r, probed) = pick(&entries);
        assert_eq!(r, Some(4));
        assert_eq!(probed, [0, 1, 2, 3, 4]);
        // None suits: no font (the engines then).
        let (r, _) = pick(&entries[..4]);
        assert_eq!(r, None);
        assert_eq!(pick(&[]).0, None);
    }

    // REQ: CFG-1
    #[test]
    fn the_plan_takes_a_font_whole_or_cut_down() {
        // Small enough to load whole even with preset data too big to cut down.
        let whole = FontInfo {
            image: ROOM.image * 4,
            ..sf2(ROOM.whole, 128)
        };
        assert!(suitable(&whole, &ROOM));
        assert!(!suitable(
            &FontInfo {
                size: ROOM.whole + 1,
                ..whole
            },
            &ROOM
        ));
        // An SF3 is never loaded whole.
        assert!(!suitable(&FontInfo { sf3: true, ..whole }, &ROOM));
        // Cut down at the limits exactly.
        let cut = FontInfo {
            image: ROOM.image,
            samples: ROOM.samples,
            sf3: true,
            ..sf2(u32::MAX, 128)
        };
        assert!(suitable(&cut, &ROOM));
        assert!(!suitable(
            &FontInfo {
                presets: GM_PRESETS - 1,
                ..cut
            },
            &ROOM
        ));
    }

    // REQ: CFG-1
    #[test]
    fn only_the_first_fonts_are_considered() {
        let names: StdVec<std::string::String> = (0..FONTS_MAX + 4).map(|i| std::format!("f{i:02}.sf2")).collect();
        let mut names: StdVec<&str> = names.iter().map(std::string::String::as_str).collect();
        names[FONTS_MAX + 1] = "GeneralUser.sf2";
        let mut probed = StdVec::new();
        let r = choose_font(&names, &ROOM, |i| {
            probed.push(i);
            (i == FONTS_MAX - 1).then(|| sf2(1_000, 128))
        });
        assert_eq!(r, Some(FONTS_MAX - 1));
        assert_eq!(probed.len(), FONTS_MAX);
        assert!(probed.iter().all(|&i| i < FONTS_MAX));
    }

    fn start(json: &str) -> Settings {
        Settings::parse(json.as_bytes()).expect("parse")
    }

    // REQ: CFG-1, PAT-8
    #[test]
    fn without_a_start_entry_nothing_starts_and_the_restored_multi_waits_for_midi() {
        let s = start("{}");
        let p = plan(s.start.as_ref());
        assert_eq!(
            p,
            StartPlan {
                source: Source::LiveEngines,
                style: None,
                font: FontWant::None,
                warning: None
            }
        );
        assert_eq!(source_after(p.source, false), Source::LiveEngines);
        // No settings file at all: the same.
        assert_eq!(plan(None), p);
    }

    // REQ: CFG-1
    #[test]
    fn a_font_generator_start_falls_back_to_the_engines_without_a_font() {
        let s = start(r#"{"start":{"source":"generator","set":"font"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.font), (Source::GenFont, FontWant::Search));
        assert_eq!(source_after(p.source, false), Source::GenEngines);
        assert_eq!(source_after(p.source, true), Source::GenFont);
    }

    // REQ: CFG-1
    #[test]
    fn a_start_entry_chooses_source_style_and_font() {
        let s = start(r#"{"start":{"source":"generator","set":"sid","style":"Chiptune"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!(
            p,
            StartPlan {
                source: Source::GenSid,
                style: Some(StyleId::Chiptune),
                font: FontWant::None,
                warning: None
            }
        );
        assert_eq!(source_after(p.source, false), Source::GenSid);

        let s = start(r#"{"start":{"source":"generator","set":"font","style":"jazz","font":"/synth/x.sf2"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.style), (Source::GenFont, Some(StyleId::Jazz)));
        assert_eq!(p.font, FontWant::Path("/synth/x.sf2"));

        let s = start(r#"{"start":{"source":"live","set":"font"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.font), (Source::LiveFont, FontWant::Search));
        assert_eq!(source_after(p.source, false), Source::LiveEngines);

        let s = start(r#"{"start":{"source":"generator","set":"engines","style":"techno"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!(
            (p.source, p.style, p.font),
            (Source::GenEngines, Some(StyleId::Techno), FontWant::None)
        );
    }

    // REQ: CFG-1, DRM-4
    #[test]
    fn a_start_entry_can_start_the_drum_machine_without_a_font() {
        let s = start(r#"{"start":{"source":"drums"},"drums":{"kit":"Linn LinnDrum"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.font, p.warning), (Source::Drums, FontWant::None, None));
        assert_eq!(source_after(p.source, false), Source::Drums);
    }

    // REQ: CFG-1
    #[test]
    fn a_settings_file_missing_a_comma_reports_where() {
        // The file tried on the board (PLAN M8.24).
        let text = "{\n  \"start\": { \"source\": \"generator\" \"set\": \"sid\" }\n}\n";
        let e = Settings::parse(text.as_bytes()).expect_err("missing comma");
        // Column 36: the `"` of `"set"`, where the comma should be.
        assert_eq!((e.line, e.column), (2, 36));
    }

    // REQ: CFG-1, PAT-8
    #[test]
    fn a_bad_start_entry_warns_and_falls_back() {
        let s = start(r#"{"start":{"source":"radio","set":"font"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.font), (Source::LiveEngines, FontWant::None));
        assert!(p.warning.is_some());

        let s = start(r#"{"start":{"source":"generator","set":"sid","style":"polka"}}"#);
        let p = plan(s.start.as_ref());
        assert_eq!((p.source, p.style), (Source::GenSid, None));
        assert!(p.warning.is_some());
    }
}

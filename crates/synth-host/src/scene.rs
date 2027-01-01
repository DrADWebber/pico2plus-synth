// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scenes: a few parts with patches and a list of timed events, rendered to audio (SPEC §11.2, REQ DEV-2).

use std::path::Path;

use synth_core::event::{Event, EventKind, Target};
use synth_core::params::{self, ids};
use synth_core::patch::Patch;
use synth_core::seq::SeqEvent;
use synth_core::seq::pattern::{ACCENT, MAX_STEPS, MAX_TRACKS, Pattern, Step, StepDiv};
use synth_core::synth::Synth;
use synth_core::{BLOCK, NUM_PARTS, SAMPLE_RATE};

use crate::patch_toml;

pub struct Scene {
    pub seconds: f32,
    /// (part index, patch, MIDI channel 1–16 if given)
    pub parts: Vec<(usize, Patch, Option<u8>)>,
    /// (time in seconds, event), sorted by time (stable).
    pub events: Vec<(f32, EventKind)>,
    /// A pattern for the sequencer, started at the time given (seconds); it loops to the end (SPEC §13.5).
    pub pattern: Option<(f32, Pattern)>,
}

/// `[pattern]`: tempo (BPM), swing (%), bars, start (s), and `[[pattern.tracks]]` of step strings.
fn parse_pattern(t: &toml::Table) -> Result<(f32, Pattern), String> {
    let what = "[pattern]";
    let mut p = Pattern::new();
    let tempo = number(t, "tempo", what)?;
    if !(40.0..=240.0).contains(&tempo) {
        return Err(format!("{what}: `tempo` = {tempo} must be 40..=240"));
    }
    p.bpm_centi = (tempo * 100.0).round() as u32;
    if t.contains_key("swing") {
        let swing = number(t, "swing", what)?;
        if !(50.0..=75.0).contains(&swing) {
            return Err(format!("{what}: `swing` = {swing} must be 50..=75 (%)"));
        }
        p.swing_permille = (swing * 10.0).round() as u16;
    }
    if t.contains_key("bars") {
        p.bars = int(t, "bars", 1, 4, what)? as u8;
    }
    let start = if t.contains_key("start") {
        number(t, "start", what)?
    } else {
        0.0
    };
    if start.is_nan() || start < 0.0 {
        return Err(format!("{what}: `start` must be >= 0"));
    }
    let tracks = t
        .get("tracks")
        .and_then(toml::Value::as_array)
        .ok_or("[pattern] needs [[pattern.tracks]]")?;
    if tracks.len() > MAX_TRACKS {
        return Err(format!("{what}: at most {MAX_TRACKS} tracks"));
    }
    for (i, tr) in tracks.iter().enumerate() {
        let what = format!("pattern track {i}");
        let tr = tr.as_table().ok_or_else(|| format!("{what} must be a table"))?;
        let part = int(tr, "part", 1, NUM_PARTS as i64, &what)? as u8 - 1;
        let note = int(tr, "note", 0, 127, &what)? as u8;
        let velocity = if tr.contains_key("velocity") {
            int(tr, "velocity", 1, 127, &what)? as u8
        } else {
            100
        };
        let gate = if tr.contains_key("gate") {
            int(tr, "gate", 0, 255, &what)? as u8
        } else {
            4
        };
        let div = match tr.get("div").and_then(toml::Value::as_str).unwrap_or("1/16") {
            "1/8" => StepDiv::Eighth,
            "1/16" => StepDiv::Sixteenth,
            "1/32" => StepDiv::ThirtySecond,
            "1/16t" => StepDiv::SixteenthTriplet,
            d => return Err(format!("{what}: `div` = {d:?} must be 1/8, 1/16, 1/32 or 1/16t")),
        };
        let text = tr
            .get("steps")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("{what}: `steps` must be a string like \"x...x...\""))?;
        // Spaces and `|` are only for reading.
        let steps: Vec<Step> = text
            .chars()
            .filter(|c| !matches!(c, ' ' | '|'))
            .map(|c| match c {
                'x' => Ok(Step::note(note, velocity, gate)),
                'X' => Ok(Step {
                    flags: ACCENT,
                    ..Step::note(note, velocity, gate)
                }),
                '.' => Ok(Step::REST),
                c => Err(format!("{what}: step {c:?} must be x, X or .")),
            })
            .collect::<Result<_, _>>()?;
        if steps.is_empty() || steps.len() > MAX_STEPS {
            return Err(format!("{what}: 1..={MAX_STEPS} steps"));
        }
        p.add_track(part, div, &steps);
    }
    Ok((start, p))
}

pub fn load(path: &Path) -> Result<Scene, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(&text, Path::new(".")).map_err(|e| format!("{}: {e}", path.display()))
}

fn int(t: &toml::Table, key: &str, lo: i64, hi: i64, what: &str) -> Result<i64, String> {
    let v = t
        .get(key)
        .and_then(toml::Value::as_integer)
        .ok_or_else(|| format!("{what}: `{key}` must be an integer"))?;
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{what}: `{key}` = {v} is outside {lo}..={hi}"))
    }
}

fn number(t: &toml::Table, key: &str, what: &str) -> Result<f32, String> {
    match t.get(key) {
        Some(toml::Value::Float(f)) => Ok(*f as f32),
        Some(toml::Value::Integer(i)) => Ok(*i as f32),
        _ => Err(format!("{what}: `{key}` must be a number")),
    }
}

/// Patch paths are relative to `base_dir` (the repository root when run as `synth-host render`).
pub fn parse(text: &str, base_dir: &Path) -> Result<Scene, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {e}"))?;
    let seconds = number(&table, "seconds", "scene")?;
    if seconds.is_nan() || seconds <= 0.0 || seconds > 600.0 {
        return Err(format!("scene: `seconds` = {seconds} must be in 0 < s <= 600"));
    }

    let mut parts = Vec::new();
    if let Some(p) = table.get("parts") {
        let p = p.as_table().ok_or("`parts` must be a table of [parts.N]")?;
        for (n, part) in p {
            let index = n.parse::<usize>().ok().filter(|i| (1..=NUM_PARTS).contains(i));
            let index = index.ok_or_else(|| format!("[parts.{n}]: N must be 1..={NUM_PARTS}"))? - 1;
            let part = part.as_table().ok_or_else(|| format!("[parts.{n}] must be a table"))?;
            let path = part.get("patch").and_then(toml::Value::as_str);
            let patch = match path {
                Some(path) => patch_toml::load(&base_dir.join(path))?,
                None => Patch::new(),
            };
            let channel = match part.get("channel") {
                Some(_) => Some(int(part, "channel", 1, 16, &format!("[parts.{n}]"))? as u8),
                None => None,
            };
            parts.push((index, patch, channel));
        }
    }

    let mut events = Vec::new();
    let list = match table.get("events") {
        Some(e) => e.as_array().ok_or("`events` must be a list of [[events]]")?.clone(),
        None => Vec::new(),
    };
    for (i, ev) in list.iter().enumerate() {
        let what = format!("event {i}");
        let ev = ev.as_table().ok_or_else(|| format!("{what} must be a table"))?;
        let at = number(ev, "at", &what)?;
        if at.is_nan() || at < 0.0 {
            return Err(format!("{what}: `at` must be >= 0"));
        }
        let kinds: Vec<&str> = ["note", "set", "cc"]
            .into_iter()
            .filter(|k| ev.contains_key(*k))
            .collect();
        let extra = ev.keys().find(|k| !["at", "note", "set", "cc"].contains(&k.as_str()));
        if kinds.len() != 1 || extra.is_some() {
            return Err(format!("{what}: needs `at` and exactly one of `note`, `set`, `cc`"));
        }
        let body = ev
            .get(kinds[0])
            .and_then(toml::Value::as_table)
            .ok_or_else(|| format!("{what}: `{}` must be an inline table", kinds[0]))?;
        match kinds[0] {
            "note" => {
                let part = Target::Part(int(body, "part", 1, NUM_PARTS as i64, &what)? as u8 - 1);
                let note = int(body, "key", 0, 127, &what)? as u8;
                let velocity = int(body, "velocity", 1, 127, &what)? as u8;
                let length = number(body, "length", &what)?;
                events.push((
                    at,
                    EventKind::NoteOn {
                        to: part,
                        note,
                        velocity,
                    },
                ));
                events.push((
                    at + length.max(0.0),
                    EventKind::NoteOff {
                        to: part,
                        note,
                        velocity: 0,
                    },
                ));
            }
            "set" => {
                let part = int(body, "part", 1, NUM_PARTS as i64, &what)? as u8 - 1;
                let key = body
                    .get("key")
                    .and_then(toml::Value::as_str)
                    .ok_or_else(|| format!("{what}: `key` must be a string"))?;
                let def = params::by_key(key).ok_or_else(|| format!("{what}: unknown parameter `{key}`"))?;
                let value = body.get("value").ok_or_else(|| format!("{what}: `value` is missing"))?;
                let value = patch_toml::param_value(def, value).map_err(|e| format!("{what}: {e}"))?;
                events.push((
                    at,
                    EventKind::SetParam {
                        part,
                        id: def.id,
                        value,
                    },
                ));
            }
            _ => {
                let channel = int(body, "channel", 1, 16, &what)? as u8 - 1;
                let cc = int(body, "cc", 0, 127, &what)? as u8;
                let value = int(body, "value", 0, 127, &what)? as u8;
                events.push((
                    at,
                    EventKind::Control {
                        to: Target::Channel(channel),
                        cc,
                        value,
                    },
                ));
            }
        }
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let pattern = match table.get("pattern") {
        Some(t) => Some(parse_pattern(t.as_table().ok_or("`pattern` must be a table")?)?),
        None => None,
    };
    Ok(Scene {
        seconds,
        parts,
        events,
        pattern,
    })
}

/// Renders the scene: exactly `round(seconds · 48000)` stereo frames.
pub fn render(scene: &Scene) -> Vec<(f32, f32)> {
    let mut synth = Synth::new();
    for (index, patch, channel) in &scene.parts {
        synth.load_patch(*index, patch);
        if let Some(ch) = channel {
            synth.multi_mut().parts[*index].set(ids::PART_CHANNEL, f32::from(*ch));
        }
    }
    let frames = (scene.seconds * SAMPLE_RATE).round() as usize;
    let mut out = Vec::with_capacity(frames + BLOCK);
    let mut next = 0;
    let mut block = 0usize;
    while out.len() < frames {
        // The pattern starts at the block its time falls in.
        if let Some((start, p)) = &scene.pattern
            && (start * SAMPLE_RATE) as usize / BLOCK == block
        {
            synth.sequencer().submit(p);
            synth.handle_event(&Event::now(EventKind::Seq(SeqEvent::Start)));
        }
        // Events whose time falls inside this block are sent before it (at frame 0).
        while let Some((at, kind)) = scene.events.get(next) {
            if (at * SAMPLE_RATE) as usize / BLOCK > block {
                break;
            }
            synth.handle_event(&Event::now(*kind));
            next += 1;
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        synth.process_block(&mut l, &mut r);
        out.extend(l.iter().zip(r.iter()).map(|(&a, &b)| (a, b)));
        block += 1;
    }
    out.truncate(frames);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-2, GEN-4, GEN-1
    #[test]
    fn a_pattern_plays_in_time() {
        // A kick on every beat at 128 BPM (22,500 samples), decay short enough that each hit ends before the next.
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        let text = "seconds = 2.0\n[parts.1]\npatch = \"patches/factory/033-drum-kit.toml\"\n\
                    [pattern]\ntempo = 128.0\n[[pattern.tracks]]\npart = 1\nnote = 36\nsteps = \"x...x...x...x...\"\n\
                    [[events]]\nat = 0.0\nset = { part = 1, key = \"drum.kick.decay\", value = 0.1 }\n";
        let scene = parse(text, root).unwrap();
        let x: Vec<f32> = render(&scene).iter().map(|f| f.0 + f.1).collect();
        // Onsets: the first non-zero sample after silence.
        let onsets: Vec<usize> = (0..x.len())
            .filter(|&i| {
                x[i] != 0.0 && (i == 0 || x[i - 1] == 0.0) && (i < 64 || x[i - 64..i].iter().all(|v| *v == 0.0))
            })
            .collect();
        assert!(onsets.len() >= 4, "{onsets:?}");
        for w in onsets.windows(2) {
            assert_eq!(w[1] - w[0], 22_500, "onsets {onsets:?}");
        }
    }

    // REQ: GEN-4
    #[test]
    fn the_example_pattern_scene_parses_and_bad_steps_are_errors() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        let s = parse(
            &std::fs::read_to_string(root.join("scenes/pattern.toml")).unwrap(),
            root,
        )
        .unwrap();
        let (start, p) = s.pattern.unwrap();
        assert_eq!(
            (start, p.bpm_centi, p.swing_permille, p.n_tracks),
            (0.0, 12_800, 540, 4)
        );
        assert!(p.tracks[0].steps[0].flags & ACCENT != 0);
        assert_eq!(p.tracks[0].len, 16, "spaces don't count");
        for bad in [
            "seconds = 1.0\n[pattern]\ntempo = 300.0\n[[pattern.tracks]]\npart = 1\nnote = 36\nsteps = \"x\"",
            "seconds = 1.0\n[pattern]\ntempo = 120.0\n[[pattern.tracks]]\npart = 1\nnote = 36\nsteps = \"x?x\"",
            "seconds = 1.0\n[pattern]\ntempo = 120.0",
        ] {
            assert!(parse(bad, root).is_err(), "{bad}");
        }
    }

    const EXAMPLE: &str = r#"
seconds = 4.0
[parts.1]
channel = 1
[[events]]
at = 0.0
note = { part = 1, key = 60, velocity = 100, length = 2.0 }
[[events]]
at = 1.0
set = { part = 1, key = "env1.attack", value = 0.4 }
"#;

    // REQ: DEV-2
    #[test]
    fn parses_the_spec_example() {
        let s = parse(EXAMPLE, Path::new(".")).unwrap();
        assert_eq!(s.seconds, 4.0);
        assert_eq!(s.parts.len(), 1);
        assert_eq!(s.parts[0].0, 0);
        assert_eq!(s.parts[0].2, Some(1));
        assert_eq!(s.events.len(), 3);
        assert_eq!(
            s.events[0],
            (
                0.0,
                EventKind::NoteOn {
                    to: Target::Part(0),
                    note: 60,
                    velocity: 100
                }
            )
        );
        assert!(matches!(s.events[1].1, EventKind::SetParam { part: 0, .. }));
        assert_eq!(
            s.events[2],
            (
                2.0,
                EventKind::NoteOff {
                    to: Target::Part(0),
                    note: 60,
                    velocity: 0
                }
            )
        );
        assert_eq!(render(&s).len(), 192_000);
    }

    // REQ: DEV-2
    #[test]
    fn events_are_sorted() {
        let text = r#"
seconds = 1.0
[[events]]
at = 0.5
cc = { channel = 1, cc = 7, value = 10 }
[[events]]
at = 0.1
cc = { channel = 2, cc = 7, value = 20 }
[[events]]
at = 0.5
cc = { channel = 3, cc = 7, value = 30 }
"#;
        let s = parse(text, Path::new(".")).unwrap();
        let channels: Vec<u8> = s
            .events
            .iter()
            .map(|(_, k)| match k {
                EventKind::Control {
                    to: Target::Channel(c), ..
                } => *c,
                _ => 99,
            })
            .collect();
        assert_eq!(channels, vec![1, 0, 2], "sorted by time, stable for equal times");
    }

    // REQ: DEV-2
    #[test]
    fn bad_event_is_an_error() {
        for text in [
            "seconds = 1.0\n[[events]]\nat = 0.0\nfoo = { part = 1 }",
            "seconds = 1.0\n[[events]]\nat = 0.0\nnote = { part = 1, key = 60, velocity = 100, length = 1.0 }\ncc = { channel = 1, cc = 1, value = 1 }",
            "seconds = 1.0\n[[events]]\nat = 0.0\nnote = { part = 9, key = 60, velocity = 100, length = 1.0 }",
            "seconds = 1.0\n[[events]]\nat = 0.0\nset = { part = 1, key = \"no.such\", value = 1 }",
        ] {
            let err = parse(text, Path::new(".")).err().unwrap_or_default();
            assert!(err.contains("event 0"), "{text}: {err}");
        }
        assert!(parse("seconds = 0.0", Path::new(".")).is_err());
        assert!(parse("seconds = 1.0\n[parts.9]\nchannel = 1", Path::new(".")).is_err());
    }
}

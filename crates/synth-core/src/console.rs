// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Serial console (SPEC §10, REQ UI-3): one command per line; every reply starts with `ok` or `err`.
//!
//! `parse` turns a line into a `Command`; `execute` carries it out against the synth and the library and writes the
//! reply. Both are pure, so they are tested on the PC; the firmware only feeds lines in and sends replies out.

use core::fmt::Write;

use crate::event::{Event, EventKind, Target};
use crate::params::{self, Curve, ParamDef, ParamId, Scope};
use crate::storage::library::{self, Library, LibraryError};
use crate::storage::slots::Flash;
use crate::synth::Synth;
use crate::voice::VoiceState;
use crate::{MAX_VOICES, NUM_PARTS};

pub const HELP: &str = "commands: help, version, stats, voices, parts, get <part|fx|master> <key>, \
set <part|fx|master> <key> <value>, patch <part> <bank> <slot>, save <part> <bank> <slot>, multi load|save|delete <n>, multi load f<n> (factory), \
note <part> <note> <velocity> <ms>, panic, bench";

/// Parts are numbered 1–8 on the console; FX and master parameters use `fx` or `master` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    Part(u8),
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Help,
    Version,
    Stats,
    Voices,
    Parts,
    Get {
        at: Where,
        id: ParamId,
    },
    Set {
        at: Where,
        id: ParamId,
        value: f32,
    },
    Patch {
        part: u8,
        bank: u16,
        slot: u8,
    },
    Save {
        part: u8,
        bank: u16,
        slot: u8,
    },
    MultiLoad(u8),
    /// A factory multi (`multi load f0`).
    FactoryMultiLoad(u8),
    MultiSave(u8),
    /// Empties a user multi slot (`multi delete 14`), not a factory multi; the power-up one too, clearing the record.
    MultiDelete(u8),
    Note {
        part: u8,
        note: u8,
        velocity: u8,
        ms: u32,
    },
    Panic,
    Bench,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleError {
    Empty,
    UnknownCommand,
    /// Wrong number of words; the text says how to use the command.
    Usage(&'static str),
    BadNumber,
    UnknownKey,
    /// A part key with `fx`/`master`, or a global key with a part number.
    WrongScope,
    BadValue,
    OutOfRange,
}

impl ConsoleError {
    pub fn text(&self) -> &'static str {
        match self {
            ConsoleError::Empty => "empty line",
            ConsoleError::UnknownCommand => "unknown command (try help)",
            ConsoleError::Usage(u) => u,
            ConsoleError::BadNumber => "not a number",
            ConsoleError::UnknownKey => "unknown parameter key",
            ConsoleError::WrongScope => "that key belongs to a different place (part 1-8, fx or master)",
            ConsoleError::BadValue => "bad value for this parameter",
            ConsoleError::OutOfRange => "out of range",
        }
    }
}

fn number<T: core::str::FromStr>(s: &str) -> Result<T, ConsoleError> {
    s.parse().map_err(|_| ConsoleError::BadNumber)
}

fn ranged<T: core::str::FromStr + PartialOrd>(s: &str, lo: T, hi: T) -> Result<T, ConsoleError> {
    let v = number(s)?;
    if v < lo || v > hi {
        Err(ConsoleError::OutOfRange)
    } else {
        Ok(v)
    }
}

/// Part 1–8 → index 0–7.
fn part(s: &str) -> Result<u8, ConsoleError> {
    Ok(ranged::<u8>(s, 1, NUM_PARTS as u8)? - 1)
}

fn place(s: &str) -> Result<Where, ConsoleError> {
    match s {
        "fx" | "master" => Ok(Where::Global),
        _ => Ok(Where::Part(part(s)?)),
    }
}

fn key(at: Where, k: &str) -> Result<&'static ParamDef, ConsoleError> {
    let d = params::by_key(k).ok_or(ConsoleError::UnknownKey)?;
    let global = matches!(d.scope, Scope::Fx | Scope::Master);
    if global != (at == Where::Global) {
        return Err(ConsoleError::WrongScope);
    }
    Ok(d)
}

/// A value as typed: a number, an enum name, or on/off/true/false for switches.
pub fn value_from_str(d: &ParamDef, s: &str) -> Result<f32, ConsoleError> {
    let v = match d.curve {
        Curve::Enum(names) => match names.iter().position(|n| *n == s) {
            Some(i) => i as f32,
            None => number::<f32>(s).map_err(|_| ConsoleError::BadValue)?,
        },
        Curve::Bool => match s {
            "on" | "true" | "1" => 1.0,
            "off" | "false" | "0" => 0.0,
            _ => return Err(ConsoleError::BadValue),
        },
        _ => number::<f32>(s)?,
    };
    if !v.is_finite() || v < d.min || v > d.max {
        return Err(ConsoleError::OutOfRange);
    }
    Ok(v)
}

/// Parses one line.
pub fn parse(line: &str) -> Result<Command, ConsoleError> {
    let mut words = line.split_whitespace();
    let Some(first) = words.next() else {
        return Err(ConsoleError::Empty);
    };
    let mut w: [&str; 4] = [""; 4];
    let mut n = 0;
    for word in words {
        if n == w.len() {
            n += 1;
            break;
        }
        w[n] = word;
        n += 1;
    }
    let usage = |text: &'static str, want: usize| {
        if n == want {
            Ok(())
        } else {
            Err(ConsoleError::Usage(text))
        }
    };
    Ok(match first {
        "help" => Command::Help,
        "version" => Command::Version,
        "stats" => Command::Stats,
        "voices" => Command::Voices,
        "parts" => Command::Parts,
        "panic" => Command::Panic,
        "bench" => Command::Bench,
        "get" => {
            usage("usage: get <part|fx|master> <key>", 2)?;
            let at = place(w[0])?;
            Command::Get {
                at,
                id: key(at, w[1])?.id,
            }
        }
        "set" => {
            usage("usage: set <part|fx|master> <key> <value>", 3)?;
            let at = place(w[0])?;
            let d = key(at, w[1])?;
            Command::Set {
                at,
                id: d.id,
                value: value_from_str(d, w[2])?,
            }
        }
        "patch" | "save" => {
            usage("usage: patch|save <part> <bank> <slot>", 3)?;
            let (p, bank, slot) = (
                part(w[0])?,
                ranged::<u16>(w[1], 0, library::FACTORY_BANK)?,
                ranged::<u8>(w[2], 0, 127)?,
            );
            if first == "patch" {
                Command::Patch { part: p, bank, slot }
            } else {
                Command::Save { part: p, bank, slot }
            }
        }
        "multi" => {
            usage("usage: multi load|save|delete <n>", 2)?;
            if let Some(n) = w[1].strip_prefix('f') {
                return match w[0] {
                    "load" => Ok(Command::FactoryMultiLoad(ranged(n, 0, 127)?)),
                    "delete" | "save" => Err(ConsoleError::Usage("factory multis are read-only: multi load f<n>")),
                    _ => Err(ConsoleError::Usage("usage: multi load|save|delete <n>")),
                };
            }
            let slot = ranged::<u8>(w[1], 0, library::MULTI_SLOTS as u8 - 1)?;
            match w[0] {
                "load" => Command::MultiLoad(slot),
                "save" => Command::MultiSave(slot),
                "delete" => Command::MultiDelete(slot),
                _ => return Err(ConsoleError::Usage("usage: multi load|save|delete <n>")),
            }
        }
        "note" => {
            usage("usage: note <part> <note> <velocity> <ms>", 4)?;
            Command::Note {
                part: part(w[0])?,
                note: ranged(w[1], 0, 127)?,
                velocity: ranged(w[2], 1, 127)?,
                ms: ranged(w[3], 1, 60_000)?,
            }
        }
        _ => return Err(ConsoleError::UnknownCommand),
    })
}

/// A note-off the caller must send `ms` milliseconds after a `note` command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteOffLater {
    pub part: u8,
    pub note: u8,
    pub ms: u32,
}

fn library_error(e: LibraryError) -> &'static str {
    match e {
        LibraryError::BadAddress => "bad bank or slot (bank 4 is the read-only factory bank)",
        LibraryError::Empty => "nothing stored there",
        LibraryError::Corrupt => "stored data is corrupt",
        LibraryError::Store(_) => "flash write failed",
    }
}

fn show_value(out: &mut impl Write, d: &ParamDef, v: f32) -> core::fmt::Result {
    match d.curve {
        Curve::Enum(names) => write!(out, "{}", names.get(v as usize).copied().unwrap_or("?")),
        Curve::Bool => write!(out, "{}", if v >= 0.5 { "on" } else { "off" }),
        _ => write!(out, "{v}"),
    }
}

/// Carries out `cmd`, writing the reply (one line, no newline). Returns a note-off to schedule, for `note`.
pub fn execute<F: Flash>(
    cmd: Command,
    synth: &mut Synth,
    lib: &mut Library,
    flash: &mut F,
    out: &mut impl Write,
) -> Result<Option<NoteOffLater>, core::fmt::Error> {
    match cmd {
        Command::Help => write!(out, "ok {HELP}")?,
        Command::Version => write!(out, "ok pico2plus-synth {}", env!("CARGO_PKG_VERSION"))?,
        Command::Stats => {
            let s = synth.stats();
            write!(
                out,
                "ok voices {} parts {:08b} non_finite {}",
                s.voices_active, s.part_activity, s.non_finite
            )?;
        }
        Command::Voices => {
            write!(out, "ok")?;
            for i in 0..MAX_VOICES {
                if let Some((part, note, state, level)) = synth.voice_info(i)
                    && state != VoiceState::Idle
                {
                    write!(out, " {i}:part{}/note{note}/{state:?}/{level:.2}", part + 1)?;
                }
            }
        }
        Command::Parts => {
            write!(out, "ok")?;
            for (i, p) in synth.multi().parts.iter().enumerate() {
                let name = synth.patch(i).map_or("", |p| p.name());
                let ch = p.channel().map_or(0, |c| c + 1);
                write!(
                    out,
                    " {}:ch{ch}/\"{name}\"/vol{:.2}",
                    i + 1,
                    p.get(params::ids::PART_VOLUME)
                )?;
            }
        }
        Command::Get { at, id } => {
            let Some(d) = params::def(id) else { return Ok(None) };
            let v = match at {
                Where::Global => synth.multi().get(id),
                Where::Part(p) if d.scope == Scope::Part => synth.multi().parts[usize::from(p)].get(id),
                Where::Part(p) => synth.patch(usize::from(p)).map_or(0.0, |patch| patch.get(id)),
            };
            write!(out, "ok {} = ", d.key)?;
            show_value(out, d, v)?;
        }
        Command::Set { at, id, value } => {
            let part = match at {
                Where::Part(p) => p,
                Where::Global => 0,
            };
            synth.handle_event(&Event::now(EventKind::SetParam { part, id, value }));
            write!(out, "ok")?;
        }
        Command::Patch { part, bank, slot } => match lib.load_patch(flash, bank, slot) {
            Ok(p) => {
                synth.load_patch(usize::from(part), &p);
                let settings = &mut synth.multi_mut().parts[usize::from(part)];
                settings.set(params::ids::PART_BANK, f32::from(bank));
                settings.set(params::ids::PART_PROGRAM, f32::from(slot));
                write!(out, "ok part {} = \"{}\"", part + 1, p.name())?;
            }
            Err(e) => write!(out, "err {}", library_error(e))?,
        },
        Command::Save { part, bank, slot } => {
            let p = synth.patch(usize::from(part)).cloned().unwrap_or_default();
            match lib.save_patch(flash, bank, slot, &p) {
                Ok(()) => write!(out, "ok saved part {} to {bank}:{slot}", part + 1)?,
                Err(e) => write!(out, "err {}", library_error(e))?,
            }
        }
        Command::MultiLoad(n) => match library::load_multi_into(synth, lib, flash, usize::from(n)) {
            Ok(()) => write!(out, "ok multi {n} loaded")?,
            Err(e) => write!(out, "err {}", library_error(e))?,
        },
        Command::FactoryMultiLoad(n) => match library::load_factory_multi_into(synth, lib, flash, usize::from(n)) {
            Ok(()) => write!(out, "ok factory multi {n} loaded")?,
            Err(e) => write!(out, "err {}", library_error(e))?,
        },
        Command::MultiSave(n) => {
            let m = synth.multi().clone();
            match lib.save_multi(flash, usize::from(n), &m) {
                Ok(()) => write!(out, "ok multi {n} saved")?,
                Err(e) => write!(out, "err {}", library_error(e))?,
            }
        }
        Command::MultiDelete(n) => match lib.delete_multi(flash, usize::from(n)) {
            Ok(false) => write!(out, "ok multi {n} deleted")?,
            Ok(true) => write!(out, "ok multi {n} deleted; nothing is restored at power-up now")?,
            Err(e) => write!(out, "err {}", library_error(e))?,
        },
        Command::Note {
            part,
            note,
            velocity,
            ms,
        } => {
            synth.handle_event(&Event::now(EventKind::NoteOn {
                to: Target::Part(part),
                note,
                velocity,
            }));
            write!(out, "ok")?;
            return Ok(Some(NoteOffLater { part, note, ms }));
        }
        Command::Panic => {
            synth.handle_event(&Event::now(EventKind::Panic));
            write!(out, "ok")?;
        }
        Command::Bench => write!(out, "err bench runs on the board only")?,
    }
    Ok(None)
}

/// Parses and executes one line, writing `ok …` or `err …`.
pub fn run_line<F: Flash>(
    line: &str,
    synth: &mut Synth,
    lib: &mut Library,
    flash: &mut F,
    out: &mut impl Write,
) -> Result<Option<NoteOffLater>, core::fmt::Error> {
    match parse(line) {
        Ok(cmd) => execute(cmd, synth, lib, flash, out),
        Err(ConsoleError::Empty) => Ok(None),
        Err(e) => {
            write!(out, "err {}", e.text())?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::ids;
    use crate::storage::slots::fake::FakeFlash;

    struct Rig {
        synth: Box<Synth>,
        lib: Library,
        flash: FakeFlash,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                synth: Box::new(Synth::new()),
                lib: Library::new(&[]),
                flash: FakeFlash::new(16 * 1024 * 1024),
            }
        }

        fn run(&mut self, line: &str) -> String {
            let mut out = String::new();
            run_line(line, &mut self.synth, &mut self.lib, &mut self.flash, &mut out).unwrap();
            out
        }
    }

    // REQ: UI-3
    #[test]
    fn parses_every_command() {
        assert_eq!(parse("help"), Ok(Command::Help));
        assert_eq!(parse("  stats  "), Ok(Command::Stats));
        assert_eq!(
            parse("set 2 filter.cutoff 1200"),
            Ok(Command::Set {
                at: Where::Part(1),
                id: ids::FILTER_CUTOFF,
                value: 1200.0
            })
        );
        assert_eq!(
            parse("set 1 engine fm"),
            Ok(Command::Set {
                at: Where::Part(0),
                id: ids::ENGINE,
                value: 1.0
            })
        );
        assert_eq!(
            parse("set fx reverb.on off"),
            Ok(Command::Set {
                at: Where::Global,
                id: ids::REVERB_ON,
                value: 0.0
            })
        );
        assert_eq!(
            parse("get master master.volume"),
            Ok(Command::Get {
                at: Where::Global,
                id: ids::MASTER_VOLUME
            })
        );
        assert_eq!(
            parse("patch 8 4 3"),
            Ok(Command::Patch {
                part: 7,
                bank: 4,
                slot: 3
            })
        );
        assert_eq!(
            parse("save 1 0 127"),
            Ok(Command::Save {
                part: 0,
                bank: 0,
                slot: 127
            })
        );
        assert_eq!(parse("multi load 15"), Ok(Command::MultiLoad(15)));
        assert_eq!(parse("multi load f2"), Ok(Command::FactoryMultiLoad(2)));
        assert_eq!(
            parse("note 1 60 100 500"),
            Ok(Command::Note {
                part: 0,
                note: 60,
                velocity: 100,
                ms: 500
            })
        );
    }

    // REQ: UI-3
    #[test]
    fn bad_lines_give_clear_errors() {
        assert_eq!(parse(""), Err(ConsoleError::Empty));
        assert_eq!(parse("dance"), Err(ConsoleError::UnknownCommand));
        assert!(matches!(parse("set 1 filter.cutoff"), Err(ConsoleError::Usage(_))));
        assert!(matches!(parse("get 1 amp.level extra"), Err(ConsoleError::Usage(_))));
        assert_eq!(parse("set 9 amp.level 0.5"), Err(ConsoleError::OutOfRange));
        assert_eq!(parse("set 1 no.such 1"), Err(ConsoleError::UnknownKey));
        assert_eq!(parse("set fx amp.level 1"), Err(ConsoleError::WrongScope));
        assert_eq!(parse("set 1 reverb.on on"), Err(ConsoleError::WrongScope));
        assert_eq!(parse("set 1 engine organ"), Err(ConsoleError::BadValue));
        assert_eq!(parse("set 1 amp.level 7"), Err(ConsoleError::OutOfRange));
        assert_eq!(parse("set 1 amp.level NaN"), Err(ConsoleError::OutOfRange));
        assert_eq!(parse("patch 1 5 0"), Err(ConsoleError::OutOfRange));
        assert_eq!(parse("note 1 60 0 100"), Err(ConsoleError::OutOfRange));
        // `multi delete` (owner): a user slot only; factory multis are read-only.
        assert_eq!(parse("multi delete 14"), Ok(Command::MultiDelete(14)));
        assert_eq!(parse("multi delete 16"), Err(ConsoleError::OutOfRange));
        assert_eq!(
            parse("multi delete f0"),
            Err(ConsoleError::Usage("factory multis are read-only: multi load f<n>"))
        );
        assert_eq!(
            parse("multi erase 1"),
            Err(ConsoleError::Usage("usage: multi load|save|delete <n>"))
        );
    }

    // REQ: UI-3
    #[test]
    fn set_get_and_info_commands() {
        let mut r = Rig::new();
        assert_eq!(r.run("set 3 filter.cutoff 800"), "ok");
        assert_eq!(r.run("get 3 filter.cutoff"), "ok filter.cutoff = 800");
        assert_eq!(r.run("set 3 voice.mode legato"), "ok");
        assert_eq!(r.run("get 3 voice.mode"), "ok voice.mode = legato");
        assert_eq!(r.run("set 2 part.volume 0.25"), "ok");
        assert_eq!(r.run("get 2 part.volume"), "ok part.volume = 0.25");
        assert_eq!(r.run("set master master.tempo 128"), "ok");
        assert_eq!(r.run("get fx master.tempo"), "ok master.tempo = 128");
        assert!(r.run("version").starts_with("ok pico2plus-synth "));
        assert!(r.run("help").starts_with("ok commands: help"));
        assert_eq!(r.run("bench"), "err bench runs on the board only");
        assert!(r.run("parts").contains(" 1:ch1/"));
        assert_eq!(r.run("dance"), "err unknown command (try help)");
        assert_eq!(r.run(""), "");
    }

    // REQ: UI-3
    #[test]
    fn notes_voices_and_panic() {
        let mut r = Rig::new();
        let mut out = String::new();
        let off = run_line("note 2 64 90 250", &mut r.synth, &mut r.lib, &mut r.flash, &mut out).unwrap();
        assert_eq!(
            off,
            Some(NoteOffLater {
                part: 1,
                note: 64,
                ms: 250
            })
        );
        let mut l = [0.0; crate::BLOCK];
        let mut rr = [0.0; crate::BLOCK];
        r.synth.process_block(&mut l, &mut rr);
        assert!(r.run("voices").contains("part2/note64/Playing"));
        assert!(r.run("stats").starts_with("ok voices 1 parts 00000010"));
        assert_eq!(r.run("panic"), "ok");
    }

    // REQ: UI-3, PAT-3
    #[test]
    fn patches_and_multis_through_the_console() {
        let mut r = Rig::new();
        assert_eq!(r.run("patch 1 0 0"), "err nothing stored there");
        r.run("set 1 amp.level 0.42");
        assert_eq!(r.run("save 1 2 10"), "ok saved part 1 to 2:10");
        assert_eq!(
            r.run("save 1 4 0"),
            "err bad bank or slot (bank 4 is the read-only factory bank)"
        );
        r.run("set 1 amp.level 0.9");
        assert_eq!(r.run("patch 1 2 10"), "ok part 1 = \"\"");
        assert_eq!(r.run("get 1 amp.level"), "ok amp.level = 0.42");
        assert_eq!(r.run("multi save 3"), "ok multi 3 saved");
        r.run("set 1 amp.level 0.1");
        assert_eq!(r.run("multi load 3"), "ok multi 3 loaded");
        assert_eq!(
            r.run("get 1 amp.level"),
            "ok amp.level = 0.42",
            "the multi reloads part 1's patch (bank 2, slot 10)"
        );
        assert_eq!(r.run("multi delete 3"), "ok multi 3 deleted");
        assert_eq!(r.run("multi load 3"), "err nothing stored there");
        assert_eq!(r.run("multi delete 3"), "err nothing stored there");
        r.run("multi save 4");
        r.lib.set_last_multi(&mut r.flash, 4).unwrap();
        assert_eq!(
            r.run("multi delete 4"),
            "ok multi 4 deleted; nothing is restored at power-up now",
            "the power-up multi (owner)"
        );
        assert_eq!(r.lib.last_multi(&r.flash), None);
        assert_eq!(r.run("multi load 4"), "err nothing stored there");
    }

    // REQ: UI-3, PAT-3, PAT-2
    #[test]
    fn factory_multi_loads_from_the_real_factory_image() {
        static FACTORY: &[u8] = include_bytes!("../../../firmware/assets/factory.bin");
        let mut r = Rig::new();
        r.lib = Library::new(FACTORY);
        assert!(r.lib.factory_len() >= 32);
        assert_eq!(r.run("multi load f0"), "ok factory multi 0 loaded");
        assert_eq!(r.synth.patch(0).unwrap().name(), "Acid Bass");
        assert_eq!(r.synth.patch(1).unwrap().name(), "Supersaw");
        assert_eq!(r.run("get master master.tempo"), "ok master.tempo = 124");
        assert_eq!(r.run("multi load f99"), "err nothing stored there");
        assert_eq!(r.run("patch 5 4 0"), "ok part 5 = \"Sub Bass\"");
    }
}

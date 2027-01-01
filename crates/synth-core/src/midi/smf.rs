// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Standard MIDI File reader and player (PLAN M8.2, REQ MID-9): types 0 and 1 from a byte slice, no heap. Tracks are
//! merged by time (one cursor each); running status; SysEx and meta events skipped except tempo and end of track.
//! [`SmfPlayer`] turns ticks into samples through the tempo map (integer arithmetic), and [`GmMap`] folds the 16 MIDI
//! channels onto the synth's 8 parts: channel 10 to the drum kit on part 1, the others to parts 2–8 in order of
//! first use, General MIDI programs to factory patches.

use crate::SAMPLE_RATE;
use crate::event::{EventKind, Target};

/// Tracks read at most (a type 1 file with more plays the first 16: one per channel is the usual most). Kept small:
/// on the board the player's state lives in core 0's static RAM.
pub const MAX_TRACKS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmfError {
    /// No `MThd` header, or a malformed one.
    NotSmf,
    /// SMPTE time division (frames per second): not supported.
    Smpte,
}

/// What the reader yields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmfEvent {
    /// A channel message: status byte (with the channel) and its data bytes (`data2` is 0 for one-byte messages).
    Channel { status: u8, data1: u8, data2: u8 },
    /// A tempo change: microseconds per quarter note.
    Tempo(u32),
}

#[derive(Clone, Copy, Debug, Default)]
struct Cursor {
    pos: usize,
    end: usize,
    /// The absolute tick of the event at `pos`.
    tick: u64,
    /// Running status.
    status: u8,
    live: bool,
}

/// A parsed file: its header and a cursor per track.
#[derive(Clone, Copy, Debug)]
pub struct Smf<'a> {
    data: &'a [u8],
    pub format: u16,
    /// Ticks per quarter note.
    pub division: u16,
    tracks: [Cursor; MAX_TRACKS],
    n: usize,
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *d.get(at)?,
        *d.get(at + 1)?,
        *d.get(at + 2)?,
        *d.get(at + 3)?,
    ]))
}

/// A variable-length quantity at `*pos` (at most 4 bytes), moving `*pos` past it.
fn vlq(d: &[u8], pos: &mut usize, end: usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..4 {
        if *pos >= end {
            return None;
        }
        let b = *d.get(*pos)?;
        *pos += 1;
        v = (v << 7) | u32::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

impl<'a> Smf<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Smf<'a>, SmfError> {
        if data.get(..4) != Some(b"MThd") {
            return Err(SmfError::NotSmf);
        }
        let len = be32(data, 4).ok_or(SmfError::NotSmf)? as usize;
        let (format, _ntrks, division) = (
            be16(data, 8).ok_or(SmfError::NotSmf)?,
            be16(data, 10).ok_or(SmfError::NotSmf)?,
            be16(data, 12).ok_or(SmfError::NotSmf)?,
        );
        if len < 6 || format > 2 || division == 0 {
            return Err(SmfError::NotSmf);
        }
        if division & 0x8000 != 0 {
            return Err(SmfError::Smpte);
        }
        let mut smf = Smf {
            data,
            format,
            division,
            tracks: [Cursor::default(); MAX_TRACKS],
            n: 0,
        };
        // The chunks after the header: every MTrk (others skipped), each clamped to the data.
        let mut at = 8usize.saturating_add(len);
        while let (Some(id), Some(clen)) = (data.get(at..at + 4), be32(data, at + 4)) {
            let start = at + 8;
            let end = start.saturating_add(clen as usize).min(data.len());
            if id == b"MTrk" && smf.n < MAX_TRACKS {
                let mut c = Cursor {
                    pos: start,
                    end,
                    ..Cursor::default()
                };
                if let Some(delta) = vlq(data, &mut c.pos, end) {
                    c.tick = u64::from(delta);
                    c.live = true;
                }
                if let Some(slot) = smf.tracks.get_mut(smf.n) {
                    *slot = c;
                    smf.n += 1;
                }
            }
            at = start.saturating_add(clen as usize);
        }
        Ok(smf)
    }

    /// The number of tracks read.
    pub fn tracks(&self) -> usize {
        self.n
    }

    /// The next event of all tracks by time (ties: the lower track first, so a type 1 conductor track's tempo
    /// comes before the notes at the same tick), or `None` at the end.
    pub fn next_event(&mut self) -> Option<(u64, SmfEvent)> {
        loop {
            let i = (0..self.n)
                .filter(|&i| self.tracks.get(i).is_some_and(|c| c.live))
                .min_by_key(|&i| self.tracks.get(i).map_or(u64::MAX, |c| c.tick))?;
            let data = self.data;
            let c = self.tracks.get_mut(i)?;
            let tick = c.tick;
            let event = Self::read(data, c);
            // The next event's time, or the end of the track.
            if c.live {
                match vlq(data, &mut c.pos, c.end) {
                    Some(delta) => c.tick += u64::from(delta),
                    None => c.live = false,
                }
            }
            if let Some(e) = event {
                return Some((tick, e));
            }
        }
    }

    /// The event at the cursor (moving past it); `None` for skipped ones. Stops the track on malformed data.
    fn read(d: &[u8], c: &mut Cursor) -> Option<SmfEvent> {
        let Some(&first) = d.get(c.pos).filter(|_| c.pos < c.end) else {
            c.live = false;
            return None;
        };
        let status = if first & 0x80 != 0 {
            c.pos += 1;
            first
        } else if c.status != 0 {
            c.status
        } else {
            c.live = false;
            return None;
        };
        match status {
            0xFF => {
                let kind = d.get(c.pos).copied();
                c.pos += 1;
                let Some(len) = vlq(d, &mut c.pos, c.end) else {
                    c.live = false;
                    return None;
                };
                let body = c.pos;
                c.pos = c.pos.saturating_add(len as usize);
                match kind {
                    Some(0x2F) => {
                        c.live = false;
                        None
                    }
                    Some(0x51) if len == 3 => Some(SmfEvent::Tempo(
                        u32::from(*d.get(body)?) << 16
                            | u32::from(*d.get(body + 1)?) << 8
                            | u32::from(*d.get(body + 2)?),
                    )),
                    _ => None,
                }
            }
            0xF0 | 0xF7 => {
                match vlq(d, &mut c.pos, c.end) {
                    Some(len) => c.pos = c.pos.saturating_add(len as usize),
                    None => c.live = false,
                }
                None
            }
            0x80..=0xEF => {
                c.status = status;
                let two = !matches!(status & 0xF0, 0xC0 | 0xD0);
                let data1 = *d.get(c.pos).filter(|_| c.pos < c.end)? & 0x7F;
                c.pos += 1;
                let data2 = if two {
                    let v = *d.get(c.pos).filter(|_| c.pos < c.end)? & 0x7F;
                    c.pos += 1;
                    v
                } else {
                    0
                };
                Some(SmfEvent::Channel { status, data1, data2 })
            }
            // System common/real-time bytes don't belong in a file: stop the track.
            _ => {
                c.live = false;
                None
            }
        }
    }
}

/// A file playing: its events at their samples (from the start), through the tempo map. 120 BPM until a tempo event.
#[derive(Clone, Copy, Debug)]
pub struct SmfPlayer<'a> {
    smf: Smf<'a>,
    us_per_quarter: u32,
    /// The tick and sample of the last tempo change.
    base_tick: u64,
    base_sample: u64,
    /// The next channel event, read ahead.
    pending: Option<(u64, SmfEvent)>,
}

impl<'a> SmfPlayer<'a> {
    pub fn new(smf: Smf<'a>) -> Self {
        let mut p = SmfPlayer {
            smf,
            us_per_quarter: 500_000,
            base_tick: 0,
            base_sample: 0,
            pending: None,
        };
        p.pending = p.smf.next_event();
        p
    }

    /// The sample of `tick` at the current tempo (ticks at or after the last tempo change).
    fn sample_of(&self, tick: u64) -> u64 {
        let den = u64::from(self.smf.division.max(1)) * 1_000_000;
        let num = tick
            .saturating_sub(self.base_tick)
            .saturating_mul(u64::from(self.us_per_quarter))
            .saturating_mul(SAMPLE_RATE as u64);
        self.base_sample + num / den
    }

    /// The next channel event before sample `end` as (sample, status, data1, data2), or `None` if there is none
    /// yet (tempo changes on the way are applied). One at a time, so a caller with little room never drops one.
    pub fn next_due(&mut self, end: u64) -> Option<(u64, u8, u8, u8)> {
        while let Some((tick, e)) = self.pending {
            let at = self.sample_of(tick);
            if at >= end {
                return None;
            }
            self.pending = self.smf.next_event();
            match e {
                SmfEvent::Tempo(us) => {
                    self.base_sample = at;
                    self.base_tick = tick;
                    self.us_per_quarter = us.max(1);
                }
                SmfEvent::Channel { status, data1, data2 } => return Some((at, status, data1, data2)),
            }
        }
        None
    }

    /// Calls `f(sample, status, data1, data2)` for every channel event before sample `end`, in order.
    pub fn take_until(&mut self, end: u64, mut f: impl FnMut(u64, u8, u8, u8)) {
        while let Some((at, status, d1, d2)) = self.next_due(end) {
            f(at, status, d1, d2);
        }
    }

    /// No events left.
    pub fn finished(&self) -> bool {
        self.pending.is_none()
    }
}

/// The part the drum channel plays on, and the factory drum kit (0-based) it gets.
pub const DRUM_PART: u8 = 0;
pub const DRUM_KIT: u8 = 32;

/// General MIDI program (0–127) → factory patch (0-based), by GM family of 8.
const GM_FAMILY: [[u8; 8]; 16] = [
    [8, 8, 21, 8, 8, 8, 9, 21],       // piano → FM e-piano, bright keys
    [9, 9, 9, 9, 13, 9, 9, 9],        // chromatic percussion → FM bell, metal perc
    [12, 12, 19, 12, 19, 12, 12, 12], // organ
    [27, 27, 27, 27, 3, 3, 3, 27],    // guitar → plucks
    [0, 10, 10, 10, 28, 18, 24, 26],  // bass
    [5, 5, 5, 5, 22, 22, 3, 5],       // strings
    [5, 22, 2, 2, 17, 17, 17, 9],     // ensemble
    [4, 4, 11, 4, 11, 4, 11, 11],     // brass
    [15, 15, 15, 15, 15, 15, 15, 15], // reed → FM lead
    [1, 1, 1, 1, 1, 1, 1, 1],         // pipe → sub lead
    [6, 16, 1, 1, 6, 15, 16, 25],     // synth lead
    [14, 2, 31, 29, 17, 2, 16, 31],   // synth pad
    [23, 31, 29, 22, 23, 23, 31, 7],  // synth effects
    [27, 27, 27, 27, 27, 3, 9, 15],   // ethnic
    [13, 13, 13, 13, 13, 13, 7, 7],   // percussive
    [7, 7, 7, 7, 7, 7, 7, 7],         // sound effects → noise sweep
];

/// The factory patch for a General MIDI program.
pub fn gm_patch(program: u8) -> u8 {
    let p = usize::from(program & 0x7F);
    GM_FAMILY.get(p / 8).and_then(|f| f.get(p % 8)).copied().unwrap_or(8)
}

/// Factory patch (0-based) → the General MIDI program nearest it: the way back from [`gm_patch`], for playing the
/// generator's parts through a SoundFont (PLAN M8.11). The drum kit is 0 (channel 10's standard kit).
const FACTORY_GM: [u8; 33] = [
    38,  // 001 sub bass → synth bass 1
    81,  // 002 sub lead → saw lead
    89,  // 003 sub pad → warm pad
    45,  // 004 sub pluck → pizzicato strings
    62,  // 005 sub brass → synth brass 1
    50,  // 006 sub strings → synth strings 1
    84,  // 007 sync lead → charang lead
    122, // 008 noise sweep → seashore
    4,   // 009 FM e-piano → electric piano 1
    14,  // 010 FM bell → tubular bells
    39,  // 011 FM bass → synth bass 2
    61,  // 012 FM brass → brass section
    17,  // 013 FM organ → percussive organ
    112, // 014 FM metal perc → tinkle bell
    88,  // 015 FM pad → new age pad
    80,  // 016 FM lead → square lead
    87,  // 017 morph lead → bass + lead
    91,  // 018 vowel pad → choir pad
    38,  // 019 PWM bass → synth bass 1
    16,  // 020 WT organ → drawbar organ
    87,  // 021 growl → bass + lead
    5,   // 022 bright keys → electric piano 2
    49,  // 023 hollow strings → string ensemble 2
    95,  // 024 noise texture → sweep pad
    38,  // 025 acid bass → synth bass 1
    90,  // 026 supersaw → polysynth pad
    39,  // 027 reese → synth bass 2
    46,  // 028 FM pluck → harp
    33,  // 029 FM deep bass → finger bass
    92,  // 030 glass pad → bowed pad
    80,  // 031 WT arp → square lead
    94,  // 032 evolving pad → halo pad
    0,   // 033 drum kit
];

/// The General MIDI program for factory patch `index` (0-based; out of range: 0).
pub fn factory_program(index: u8) -> u8 {
    FACTORY_GM.get(usize::from(index)).copied().unwrap_or(0)
}

/// What a channel message becomes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mapped {
    Event(EventKind),
    /// A program change: load factory patch `index` on `part`.
    Patch {
        part: u8,
        index: u8,
    },
}

/// Folds 16 channels onto 8 parts (channel 10 → part 1 with the drum kit; the others to parts 2–8 as they first
/// play, then sharing).
#[derive(Clone, Copy, Debug)]
pub struct GmMap {
    parts: [u8; 16],
    next: u8,
}

impl Default for GmMap {
    fn default() -> Self {
        Self::new()
    }
}

impl GmMap {
    pub const fn new() -> Self {
        GmMap {
            parts: [0xFF; 16],
            next: 1,
        }
    }

    /// The patches to load before playing: the drum kit, and GM program 0 (piano) on the other parts.
    pub fn start_patches() -> [(u8, u8); 8] {
        core::array::from_fn(|p| (p as u8, if p as u8 == DRUM_PART { DRUM_KIT } else { gm_patch(0) }))
    }

    /// The part channel `ch` (0–15) plays on.
    pub fn part(&mut self, ch: u8) -> u8 {
        let ch = ch & 0x0F;
        if ch == 9 {
            return DRUM_PART;
        }
        let slot = usize::from(ch);
        match self.parts.get(slot).copied() {
            Some(p) if p != 0xFF => p,
            _ => {
                let p = if self.next <= 7 {
                    self.next += 1;
                    self.next - 1
                } else {
                    1 + ch % 7
                };
                if let Some(s) = self.parts.get_mut(slot) {
                    *s = p;
                }
                p
            }
        }
    }

    /// A channel message for the synth; `None` for what isn't played (programs on the drum channel, poly pressure).
    pub fn map(&mut self, status: u8, data1: u8, data2: u8) -> Option<Mapped> {
        let ch = status & 0x0F;
        let part = self.part(ch);
        let to = Target::Part(part);
        Some(Mapped::Event(match status & 0xF0 {
            0x80 => EventKind::NoteOff {
                to,
                note: data1,
                velocity: data2,
            },
            0x90 if data2 == 0 => EventKind::NoteOff {
                to,
                note: data1,
                velocity: 0,
            },
            0x90 => EventKind::NoteOn {
                to,
                note: data1,
                velocity: data2,
            },
            0xB0 => EventKind::Control {
                to,
                cc: data1,
                value: data2,
            },
            0xC0 if ch == 9 => return None,
            0xC0 => {
                return Some(Mapped::Patch {
                    part,
                    index: gm_patch(data1),
                });
            }
            0xD0 => EventKind::Aftertouch { to, value: data1 },
            0xE0 => EventKind::PitchBend {
                to,
                value: ((i16::from(data2) << 7) | i16::from(data1)) - 8192,
            },
            _ => return None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file from (track, [(delta, bytes)]) chunks.
    fn file(format: u16, division: u16, tracks: &[&[(u32, &[u8])]]) -> Vec<u8> {
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(format.to_be_bytes());
        out.extend((tracks.len() as u16).to_be_bytes());
        out.extend(division.to_be_bytes());
        for t in tracks {
            let mut body = Vec::new();
            for &(delta, bytes) in *t {
                let mut v = vec![(delta & 0x7F) as u8];
                let mut d = delta >> 7;
                while d > 0 {
                    v.insert(0, (d & 0x7F) as u8 | 0x80);
                    d >>= 7;
                }
                body.extend(v);
                body.extend_from_slice(bytes);
            }
            out.extend(b"MTrk");
            out.extend((body.len() as u32).to_be_bytes());
            out.extend(body);
        }
        out
    }

    fn all(data: &[u8]) -> Vec<(u64, SmfEvent)> {
        let mut s = Smf::parse(data).unwrap();
        core::iter::from_fn(|| s.next_event()).collect()
    }

    // REQ: MID-9
    #[test]
    fn a_type_0_file_reads_with_running_status_and_skips_sysex_and_meta() {
        let data = file(
            0,
            480,
            &[&[
                (0, &[0xFF, 0x03, 3, b'a', b'b', b'c']),
                (0, &[0xF0, 2, 0x7E, 0xF7]),
                (0, &[0x90, 60, 100]),
                (240, &[62, 90]), // running status
                (240, &[0x80, 60, 0]),
                (0, &[0xC1, 5]),
                (480, &[0xE1, 0x00, 0x40]),
                (0, &[0xFF, 0x2F, 0]),
                (0, &[0x90, 70, 1]), // after the end: not read
            ]],
        );
        let ch = |status, data1, data2| SmfEvent::Channel { status, data1, data2 };
        assert_eq!(
            all(&data),
            [
                (0, ch(0x90, 60, 100)),
                (240, ch(0x90, 62, 90)),
                (480, ch(0x80, 60, 0)),
                (480, ch(0xC1, 5, 0)),
                (960, ch(0xE1, 0, 0x40)),
            ]
        );
    }

    // REQ: MID-9
    #[test]
    fn a_type_1_file_merges_tracks_by_time_conductor_first() {
        let data = file(
            1,
            96,
            &[
                &[
                    (0, &[0xFF, 0x51, 3, 0x07, 0xA1, 0x20]),
                    (192, &[0xFF, 0x51, 3, 0x03, 0xD0, 0x90]),
                ],
                &[(0, &[0x90, 36, 100]), (96, &[0x80, 36, 0]), (96, &[0x90, 38, 100])],
                &[(48, &[0x91, 60, 80]), (200, &[0x81, 60, 0])],
            ],
        );
        let got: Vec<(u64, u8)> = all(&data)
            .iter()
            .map(|&(t, e)| match e {
                SmfEvent::Tempo(_) => (t, 0),
                SmfEvent::Channel { status, .. } => (t, status),
            })
            .collect();
        assert_eq!(
            got,
            [
                (0, 0),
                (0, 0x90),
                (48, 0x91),
                (96, 0x80),
                (192, 0),
                (192, 0x90),
                (248, 0x81)
            ]
        );
        assert_eq!(Smf::parse(&data).unwrap().tracks(), 3);
    }

    // REQ: MID-9
    #[test]
    fn the_player_follows_the_tempo_map_to_the_sample() {
        // 480 PPQN; 120 BPM (500,000 µs), then at beat 2 60 BPM (1,000,000 µs).
        let data = file(
            1,
            480,
            &[
                &[
                    (0, &[0xFF, 0x51, 3, 0x07, 0xA1, 0x20]),
                    (960, &[0xFF, 0x51, 3, 0x0F, 0x42, 0x40]),
                ],
                &[
                    (0, &[0x90, 60, 100]),
                    (480, &[0x90, 61, 100]),
                    (480, &[0x90, 62, 100]),
                    (480, &[0x90, 63, 100]),
                ],
            ],
        );
        let mut p = SmfPlayer::new(Smf::parse(&data).unwrap());
        let mut at = Vec::new();
        p.take_until(u64::MAX, |s, _, n, _| at.push((s, n)));
        // A beat is 24,000 samples at 120 BPM and 48,000 at 60 BPM.
        assert_eq!(at, [(0, 60), (24_000, 61), (48_000, 62), (96_000, 63)]);
        assert!(p.finished());
        // In blocks: nothing before its sample.
        let mut p = SmfPlayer::new(Smf::parse(&data).unwrap());
        let mut n = 0;
        p.take_until(24_000, |s, _, _, _| {
            assert!(s < 24_000);
            n += 1;
        });
        assert_eq!(n, 1);
    }

    // REQ: MID-9
    #[test]
    fn broken_files_are_errors_or_stop_cleanly() {
        assert_eq!(Smf::parse(b"RIFF....").err(), Some(SmfError::NotSmf));
        let mut smpte = file(0, 0xE728, &[&[(0, &[0x90, 60, 100])]]);
        assert_eq!(Smf::parse(&smpte).err(), Some(SmfError::Smpte));
        smpte[13] = 0;
        smpte[12] = 0;
        assert_eq!(Smf::parse(&smpte).err(), Some(SmfError::NotSmf), "division 0");
        // Truncated anywhere: never a panic, and what was read is kept.
        let data = file(
            0,
            96,
            &[&[(0, &[0x90, 60, 100]), (96, &[0x80, 60, 0]), (96, &[0x90, 64, 100])]],
        );
        for cut in 0..data.len() {
            if let Ok(mut s) = Smf::parse(&data[..cut]) {
                while s.next_event().is_some() {}
            }
        }
        // Data with no status yet: the track stops.
        assert_eq!(all(&file(0, 96, &[&[(0, &[60, 100])]])), []);
    }

    // REQ: MID-9
    #[test]
    fn channels_fold_onto_parts_drums_to_the_kit_programs_to_factory_patches() {
        let mut m = GmMap::new();
        assert_eq!(m.part(9), DRUM_PART);
        // First use order: channel 5 → part 2, channel 0 → part 3, … up to part 8, then sharing.
        let order = [5u8, 0, 1, 2, 3, 4, 6];
        for (k, &ch) in order.iter().enumerate() {
            assert_eq!(m.part(ch), 1 + k as u8);
        }
        assert_eq!(m.part(5), 1, "stays");
        assert!((1..=7).contains(&m.part(15)), "shares a melodic part");
        assert_eq!(m.part(15), m.part(15));
        // Messages.
        let mut m = GmMap::new();
        assert_eq!(
            m.map(0x99, 36, 100),
            Some(Mapped::Event(EventKind::NoteOn {
                to: Target::Part(DRUM_PART),
                note: 36,
                velocity: 100
            }))
        );
        assert!(matches!(
            m.map(0x90, 60, 0),
            Some(Mapped::Event(EventKind::NoteOff { .. }))
        ));
        assert_eq!(m.map(0xC9, 5, 0), None, "no programs on the drums");
        assert_eq!(
            m.map(0xC0, 33, 0),
            Some(Mapped::Patch {
                part: 1,
                index: gm_patch(33)
            })
        );
        assert_eq!(
            m.map(0xE0, 0, 0x40),
            Some(Mapped::Event(EventKind::PitchBend {
                to: Target::Part(1),
                value: 0
            }))
        );
        assert!(matches!(
            m.map(0xE0, 0x7F, 0x7F),
            Some(Mapped::Event(EventKind::PitchBend { value: 8191, .. }))
        ));
        // Every GM program maps to a melodic factory patch (not the drum kit) that exists.
        for p in 0..128u8 {
            assert!(gm_patch(p) < 32, "program {p}");
        }
        assert_eq!(gm_patch(0), 8, "piano → FM e-piano");
        assert_eq!(gm_patch(33), 10, "electric bass → FM bass");
        assert_eq!(GmMap::start_patches()[usize::from(DRUM_PART)], (DRUM_PART, DRUM_KIT));
    }

    // REQ: GEN-11, ENG-13
    #[test]
    fn factory_patches_have_general_midi_programs_of_their_kind() {
        // Basses in GM's bass family, pads in its pad family, the kit 0; every one a valid program.
        for i in [0u8, 10, 18, 24, 26, 28] {
            assert!(
                (32..40).contains(&factory_program(i)),
                "bass {i}: {}",
                factory_program(i)
            );
        }
        for i in [2u8, 14, 17, 29, 31] {
            assert!(
                (88..96).contains(&factory_program(i)),
                "pad {i}: {}",
                factory_program(i)
            );
        }
        assert_eq!(factory_program(DRUM_KIT), 0);
        assert_eq!(factory_program(200), 0);
        assert!((0..33).all(|i| factory_program(i) < 128));
    }
}

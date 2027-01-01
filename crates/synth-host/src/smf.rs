// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Standard MIDI File writer (SPEC §13.11.3, REQ GEN-11): a generated track for a DAW. Format 1, 960 PPQN (the
//! sequencer's own ticks, so nothing drifts): track 0 holds the name, tempo and section markers; then one track per
//! part with its role's name, notes on the part's channel (drums on channel 10). `SetParam`s become CCs where the
//! parameter has one; others are left out (and counted).

use synth_core::event::{EventKind, Target};
use synth_core::params;
use synth_core::seq::clock::PPQN;

/// Part → (track name, MIDI channel 0–15).
const PARTS: [(&str, u8); 8] = [
    ("drums", 9),
    ("bass", 1),
    ("lead", 2),
    ("pad", 3),
    ("arp", 4),
    ("fx", 5),
    ("part 7", 6),
    ("part 8", 7),
];

/// A variable-length quantity.
fn vlq(mut n: u32, out: &mut Vec<u8>) {
    let mut bytes = vec![(n & 0x7F) as u8];
    n >>= 7;
    while n > 0 {
        bytes.push((n & 0x7F) as u8 | 0x80);
        n >>= 7;
    }
    out.extend(bytes.iter().rev());
}

/// A track chunk from (tick, message bytes), sorted by tick (stable).
fn chunk(mut events: Vec<(u64, Vec<u8>)>) -> Vec<u8> {
    events.sort_by_key(|e| e.0);
    let mut body = Vec::new();
    let mut last = 0;
    for (tick, msg) in events {
        vlq((tick - last) as u32, &mut body);
        body.extend(msg);
        last = tick;
    }
    body.extend([0x00, 0xFF, 0x2F, 0x00]); // end of track
    let mut out = b"MTrk".to_vec();
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

fn meta(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut m = vec![0xFF, kind];
    vlq(data.len() as u32, &mut m);
    m.extend(data);
    m
}

/// The file bytes, and how many `SetParam`s had no CC (left out). `time_signature` is FF 58's data at bar 0
/// (`Meter::time_signature`: 4/4 `04 02 18 08`, 3/4 `03 02 18 08`, 6/8 `06 03 18 08`; SPEC §13.15.3).
pub fn write(
    name: &str,
    bpm_centi: u32,
    time_signature: [u8; 4],
    markers: &[(u64, &str)],
    events: &[(u64, EventKind)],
) -> (Vec<u8>, usize) {
    let mut conductor = vec![(0, meta(0x03, name.as_bytes()))];
    let us_per_quarter = (6_000_000_000u64 / u64::from(bpm_centi.max(1))) as u32;
    conductor.push((0, meta(0x51, &us_per_quarter.to_be_bytes()[1..])));
    conductor.push((0, meta(0x58, &time_signature)));
    conductor.extend(markers.iter().map(|&(t, m)| (t, meta(0x06, m.as_bytes()))));
    let mut parts: Vec<Vec<(u64, Vec<u8>)>> = vec![Vec::new(); PARTS.len()];
    let mut skipped = 0;
    for &(tick, kind) in events {
        let part_of = |t: Target| match t {
            Target::Part(p) => Some(usize::from(p)),
            Target::Channel(_) => None,
        };
        let (part, msg) = match kind {
            EventKind::NoteOn { to, note, velocity } => (part_of(to), vec![0x90, note, velocity]),
            EventKind::NoteOff { to, note, .. } => (part_of(to), vec![0x80, note, 0]),
            // A part's patch as a GM program (drums: channel 10's kit, no program).
            EventKind::Program { to, program, .. } => match part_of(to) {
                Some(p) if p != 0 => (Some(p), vec![0xC0, program & 0x7F]),
                _ => continue,
            },
            EventKind::SetParam { part, id, value } => {
                let Some(d) = params::def(id) else {
                    continue;
                };
                let Some(cc) = d.cc else {
                    skipped += 1;
                    continue;
                };
                let v = (params::to_normalised(d, value) * 127.0).round().clamp(0.0, 127.0) as u8;
                (Some(usize::from(part)), vec![0xB0, cc, v])
            }
            _ => continue,
        };
        if let Some(p) = part.filter(|&p| p < PARTS.len()) {
            let mut m = msg;
            m[0] |= PARTS[p].1;
            parts[p].push((tick, m));
        }
    }
    let used: Vec<usize> = (0..PARTS.len()).filter(|&p| !parts[p].is_empty()).collect();
    let mut out = b"MThd".to_vec();
    out.extend(6u32.to_be_bytes());
    out.extend(1u16.to_be_bytes()); // format 1
    out.extend((1 + used.len() as u16).to_be_bytes());
    out.extend((PPQN as u16).to_be_bytes());
    out.extend(chunk(conductor));
    for p in used {
        let mut t = std::mem::take(&mut parts[p]);
        t.push((0, meta(0x03, PARTS[p].0.as_bytes())));
        out.extend(chunk(t));
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use synth_core::params::ids;

    /// The chunks of a file: (type, body).
    fn chunks(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + 8 <= b.len() {
            let len = u32::from_be_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
            out.push((
                String::from_utf8_lossy(&b[i..i + 4]).into_owned(),
                b[i + 8..i + 8 + len].to_vec(),
            ));
            i += 8 + len;
        }
        out
    }

    // REQ: GEN-11
    #[test]
    fn a_small_file_has_its_header_tracks_and_notes() {
        let on = |p, n| EventKind::NoteOn {
            to: Target::Part(p),
            note: n,
            velocity: 100,
        };
        let off = |p, n| EventKind::NoteOff {
            to: Target::Part(p),
            note: n,
            velocity: 0,
        };
        let events = [
            (0, on(0, 36)),
            (240, off(0, 36)),
            (960, on(1, 40)),
            (1200, off(1, 40)),
            (
                960,
                EventKind::SetParam {
                    part: 3,
                    id: ids::FILTER_CUTOFF,
                    value: 20_000.0,
                },
            ),
            (
                0,
                EventKind::SetParam {
                    part: 0,
                    id: ids::DRUM_KICK_TUNE,
                    value: 1.0,
                },
            ),
        ];
        let (bytes, skipped) = write("g3 s=1", 12_000, [4, 2, 24, 8], &[(0, "Intro")], &events);
        assert_eq!(skipped, 1, "the drum tune has no CC");
        let c = chunks(&bytes);
        assert_eq!(c[0].0, "MThd");
        assert_eq!(
            c[0].1,
            [0, 1, 0, 4, 0x03, 0xC0],
            "format 1, 4 tracks (conductor, drums, bass, pad), 960 PPQN"
        );
        assert!(c[1..].iter().all(|t| t.0 == "MTrk"));
        // Tempo 120 BPM = 500,000 µs per quarter; marker "Intro".
        assert!(c[1].1.windows(6).any(|w| w == [0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]));
        // The time signature (SPEC §13.15.3): FF 58 04, 4/4.
        assert!(c[1].1.windows(7).any(|w| w == [0xFF, 0x58, 0x04, 4, 2, 24, 8]));
        assert!(c[1].1.windows(5).any(|w| w == b"Intro"));
        // Drums on channel 10: note on 0x99 36; its off 240 ticks later (VLQ 0x81 0x70).
        let drums = &c[2].1;
        assert!(drums.windows(4).any(|w| w == [0x00, 0x99, 36, 100]));
        assert!(drums.windows(5).any(|w| w == [0x81, 0x70, 0x89, 36, 0]));
        // The pad's cutoff as CC 74 at full on channel 4.
        assert!(c[4].1.windows(3).any(|w| w == [0xB3, 74, 127]));
    }
}

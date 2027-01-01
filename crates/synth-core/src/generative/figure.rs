// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Figures (SPEC §13.15.5, REQ GEN-13): minimal's broken-chord cells. A cell of 2–4 chord tones (1-5-8-5, 1-3-5-3,
//! Alberti 1-5-3-5) grows by *addition* (one note per repeat, Glass-like) up to 8–12 notes, shrinks by *subtraction*,
//! and can be rotated (Reich-like phasing, in whole notes). Tones are chord-tone indices: 0 root, 1 third, 2 fifth,
//! 3 the octave, 4 the tenth, 5 the twelfth, 6 two octaves (the composer voices them on each bar's chord).

/// The cells (chord-tone indices): 1-5-8-5, 1-3-5-3, Alberti 1-5-3-5, and 1-5-8 (three notes).
pub const CELLS: [&[u8]; 4] = [&[0, 2, 3, 2], &[0, 1, 2, 1], &[0, 2, 1, 2], &[0, 2, 3]];

/// The longest figure.
pub const MAX_LEN: u8 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Figure {
    /// The whole line the figure is cut from: the cell, then the cell an octave up, and so on (`MAX_LEN` notes).
    line: [u8; MAX_LEN as usize],
    len: u8,
    /// Where it may grow to (`grow`) and shrink to (`shrink`).
    max: u8,
    min: u8,
    rotation: u8,
}

impl Figure {
    /// A figure of the first `start` notes of `cell`'s line (2 ≤ start ≤ max ≤ `MAX_LEN`, each clamped).
    pub fn new(cell: &[u8], start: u8, max: u8) -> Figure {
        let c = cell.len().max(1);
        let line = core::array::from_fn(|i| {
            let tone = cell.get(i % c).copied().unwrap_or(0);
            // Every other repeat of the cell an octave up (3 chord tones higher): the line rises and falls.
            tone + 3 * ((i / c) % 2) as u8
        });
        let max = max.clamp(2, MAX_LEN);
        let start = start.clamp(2, max);
        Figure {
            line,
            len: start,
            max,
            min: start.min(2),
            rotation: 0,
        }
    }

    /// Notes in the figure now.
    pub fn len(&self) -> u8 {
        self.len
    }

    /// Never empty (at least 2 notes); for clippy's `len_without_is_empty`.
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn max(&self) -> u8 {
        self.max
    }

    /// Addition: one more note of the line; `false` at the maximum (nothing changes).
    pub fn grow(&mut self) -> bool {
        if self.len < self.max {
            self.len += 1;
            true
        } else {
            false
        }
    }

    /// Subtraction: one note fewer (the last); `false` at 2 notes.
    pub fn shrink(&mut self) -> bool {
        if self.len > self.min.max(2) {
            self.len -= 1;
            true
        } else {
            false
        }
    }

    /// Rotation (phasing): the figure starts `by` notes later.
    pub fn set_rotation(&mut self, by: u8) {
        self.rotation = by;
    }

    pub fn rotation(&self) -> u8 {
        self.rotation
    }

    /// The tone of the figure's `i`-th note (counting from its start, looping, rotated).
    pub fn tone(&self, i: usize) -> u8 {
        let len = usize::from(self.len.max(1));
        let k = (i + usize::from(self.rotation)) % len;
        self.line.get(k).copied().unwrap_or(0)
    }
}

/// The note for chord tone `tone` (`Figure::tone`) of a chord given as pitch classes (root first, as
/// `harmony::chord_pitch_classes` gives them), the root at or above `low`.
pub fn voice_tone(pcs: &[u8], tone: u8, low: u8) -> u8 {
    let n = pcs.len().clamp(1, 3);
    let root = pcs.first().copied().unwrap_or(0) % 12;
    let first = low + (root + 12 - low % 12) % 12;
    let k = usize::from(tone) % 3;
    let pc = pcs.get(k.min(n - 1)).copied().unwrap_or(root) % 12;
    let above = (pc + 12 - root) % 12;
    (first + above + 12 * (tone / 3)).min(127)
}

#[cfg(test)]
mod tests {
    use super::*;

    // REQ: GEN-13
    #[test]
    fn a_figure_grows_by_one_note_to_its_maximum_and_shrinks_back() {
        let mut f = Figure::new(CELLS[0], 3, 10);
        let mut lens = vec![f.len()];
        while f.grow() {
            lens.push(f.len());
        }
        assert_eq!(lens, (3..=10).collect::<Vec<u8>>(), "one note per repeat");
        assert!(!f.grow() && f.len() == 10);
        // The line: the cell, then the cell an octave up (1-5-8-5, 8-12-15-12, …).
        let tones: Vec<u8> = (0..10).map(|i| f.tone(i)).collect();
        assert_eq!(tones, [0, 2, 3, 2, 3, 5, 6, 5, 0, 2]);
        while f.shrink() {}
        assert_eq!(f.len(), 2, "subtraction down to two notes");
    }

    // REQ: GEN-13
    #[test]
    fn rotation_shifts_the_figure_and_loops() {
        let mut f = Figure::new(CELLS[2], 4, 4);
        let plain: Vec<u8> = (0..8).map(|i| f.tone(i)).collect();
        assert_eq!(plain, [0, 2, 1, 2, 0, 2, 1, 2], "Alberti, looping");
        f.set_rotation(1);
        let rotated: Vec<u8> = (0..4).map(|i| f.tone(i)).collect();
        assert_eq!(rotated, [2, 1, 2, 0]);
        f.set_rotation(4);
        assert_eq!(f.tone(0), 0, "a whole turn is back in phase");
    }

    // REQ: GEN-13
    #[test]
    fn tones_are_voiced_on_the_chord_above_the_floor() {
        // A minor (A C E): root at or above 55 is A3 (57).
        let am = [9, 0, 4];
        assert_eq!(
            [0, 1, 2, 3, 4, 5].map(|t| voice_tone(&am, t, 55)),
            [57, 60, 64, 69, 72, 76]
        );
        // Every tone is a chord tone.
        for t in 0..6 {
            assert!(am.contains(&(voice_tone(&am, t, 40) % 12)));
        }
    }
}

## Task 022: Kill the survivors: jazz changes, voicings and walking bass; metal riffs  (PLAN M9.4, M9.5; REQ GEN-13, GEN-15)

### Goal
The generators `generative/jazz.rs` (the `jazz` style) and `generative/riff.rs` (the `metal` style's rhythm guitar)
have good tests, but 20 small bugs planted in them go unnoticed: every existing test still passes. Write the tests
that catch them. This task has no code to copy: you work out each test from the rule below, and a script decides
whether it works. You don't change the generators or any existing test: only add a new test file.

### Before you start (the person handing over does this)
In the doer's own copy of the tree: `dev/check.sh --quick | tail -1` passes, then `dev/task-start.sh 022`.

### Read first
- SPEC §13.15.5 (riffs: the `Riff` table row) and §13.15.9 (`jazz`: harmony, voicings, walking bass). Only these.
- `crates/synth-core/src/generative/jazz.rs` and `riff.rs`: the public functions listed below and the doc comments
  above them. Their `mod tests` at the end show how they are used (you can't call those helpers: they are private).
- `crates/synth-core/src/generative/rng.rs`: `GenRng::new(seed)`, `below(n)`.

### How you are checked
`dev/mutations/022-jazz-riff.tsv` lists 20 small bugs. Each line is `id  file  find  replace  filter`: the bug
replaces the text `find` with `replace` (`\n` means a line break). `dev/mutate.sh` puts each bug in, runs your test
file, and puts the code back. Today every one **survives**. Your tests must catch (kill) every one, and still pass on
the real code.

Run it as often as you like (it takes about 5 minutes):
`dev/mutate.sh dev/mutations/022-jazz-riff.tsv 2>&1 | grep -v baseline | tail -22`. A line `SURVIVED` names a bug
still unnoticed: read its line in the `.tsv` to see what it changes, find the rule below that it breaks, and write a
test whose expected value is what the **rule** says, so the bug makes it fail.

### Files (change only these; `dev/task-check.sh` fails on any other)
- Create `crates/synth-core/tests/kill_jazz_riff.rs` (an integration test file: it sees only `pub` items, which is
  all you need; no `mod` line anywhere is needed).
- Your report: `docs/tasks/022-kill-jazz-riff-done.md`.
- Never edit `jazz.rs`, `riff.rs`, the `.tsv`, or an existing test.

Start the file with:
```rust
//! Task 022: tests that catch the bugs of dev/mutations/022-jazz-riff.tsv (SPEC §13.15.5, §13.15.9).

use synth_core::generative::jazz::{
    Changes, Chord, Func, Quality, SLOTS_PER_BAR, aaba, blues, two_feel, voice_changes, walk,
};
use synth_core::generative::riff::{Hit, RIFF_SCALES, Riff, power_chord};
use synth_core::generative::rng::GenRng;
```
(Remove any import you don't use: clippy fails on unused imports.)

### The public API you need
```rust
// jazz.rs
pub struct Chord { pub root: u8 /* pitch class 0–11 */, pub quality: Quality }
Chord::new(root, quality)            // root taken % 12, so Chord::new(key + 6, ..) is fine
pub struct Slot { pub chord: Chord, pub func: Func, pub target: u8 }   // one half bar
pub enum Func { Tonic, Two, Five, Tritone, BackdoorFour, Backdoor, Secondary, Applied, Other }
pub fn aaba(rng: &mut GenRng, key: u8, minor: bool) -> Changes       // 32 bars = 64 slots
pub fn blues(rng: &mut GenRng, key: u8) -> Changes                    // 12 bars = 24 slots
Changes::len_slots(), bars(), slot(i), chord_at(bar, beat), beats(bar) -> [Chord; 4]
pub const SLOTS_PER_BAR: usize = 2;
pub fn voice_changes(c: &Changes) -> [Voicing; 64]    // Voicing { pub notes: [u8; 4] } low to high, slot by slot
pub fn walk(rng, beats: [Chord; 4], next: Chord, prev: Option<u8>) -> [u8; 4]   // one bar of walking bass
pub fn two_feel(beats: [Chord; 4], prev: Option<u8>) -> [u8; 2]
// riff.rs
Riff::generate(rng, scale) -> Riff   // Riff { pub steps: [RiffStep; 16], pub scale, pub sixteenths: bool }
RiffStep { pub hit: Hit /* Rest, Mute, Accent */, pub interval: u8, pub velocity: u8, pub gate: u8 }
Riff::for_bar(&self, section_seed: u32, bar: u32) -> Riff
pub fn power_chord(root: u8, octave: bool) -> ([u8; 3], usize)
pub const RIFF_SCALES: [Scale; 3];
```
Generating test material: `let mut r = GenRng::new(seed); let key = r.below(12) as u8; let c = aaba(&mut r, key, false);`
over `for seed in 0..300`; a riff: `Riff::generate(&mut GenRng::new(seed), RIFF_SCALES[(seed % 3) as usize])`.

### The rules (what the code must do)

**Jazz harmony (SPEC §13.15.9 "Harmony").**
1. Chains of ii–V–I go through related keys: from one key to the next, **a fourth up (+5 semitones) or a minor third
   down (+9 semitones, mod 12)**, nothing else. In an `aaba` head, the first A section's first 6 bars (slots 0..12)
   are the home tonic, then one or two ii–V–I units in the next keys. A slot's `target` is the key it belongs to for
   `Func::Tonic`, `Two`, `Five`, `Tritone`, `Backdoor`, `BackdoorFour` (substitutions keep the target). Ignore
   `Secondary`, `Applied` and `Other` slots (their `target` means something else).
2. A minor ii–V–i's ii is **half-diminished** (m7♭5): in `aaba(.., minor = true)`, every slot with `func == Two` and
   `target == key` (the home ii; the B section always ends on it) is `Chord::new(key + 2, Quality::HalfDim)`.
3. The 12-bar blues: bar 5 is **IV7** (`Chord::new(key + 5, Quality::Dom7)`), bar 6 is **IV7 or ♯iv°**
   (`Chord::new(key + 6, Quality::Dim7)`). Bars count from 1; bar n is slots `(n-1)*2` and `(n-1)*2 + 1`.
4. A major turnaround's **iii is a minor seventh**: in a major `aaba`, a slot with `func == Other` whose root is
   `key + 4` is `Quality::Min7`.

**Jazz voicings (SPEC §13.15.9 "Voicings").**
5. The left hand's register is **MIDI 48–67** (around middle C): every note of every voicing of `voice_changes`
   (slots `0..len_slots()`) is in `48..=67`. Write the numbers 48 and 67 in the test, not the constants
   `LH_LOW`/`LH_HIGH` (a bug in a constant moves both).
6. Each voice moves **at most 4 semitones** between neighbouring slots: `notes[k]` of slot i and of slot i − 1, for
   k = 0..4 and i = 1..len_slots(). Again the number 4, not `MAX_MOVE`.

**Walking bass (SPEC §13.15.9 "Bass").**
7. Range **E1–C3 = MIDI 28–48**: every note of `walk` and of `two_feel`. Walk whole changes bar by bar, passing the
   last note on: `prev = Some(notes[3])`, `next = c.chord_at((bar + 1) % c.bars(), 0)`.
8. The beat before a chord change, and beat 4, **approach the next root by a half step, a scale step, or from its
   fifth**. As pitch classes: `(note % 12 + 12 - next_root) % 12` is one of `1, 2, 10, 11` (a step above or below) or
   `7` (the fifth: 7 above the root, which is also 5 below it). Never 5 (a fourth). The beat before a change inside a
   bar is beat 2 (index 1) when `beats[2] != beats[1]`; beat 4 (index 3) always approaches the next bar's chord.

**Riffs (SPEC §13.15.5 and the doc comments in riff.rs).**
9. An accent's power-chord root is **the chord root (interval 0) 35 % of the time**, else drawn from the roots the
   scale allows at that step (0 is among them, so it is drawn a little more often in all). Over many riffs the share
   of accents with `interval == 0` is between 35 % and 55 % (a bug that makes it 60 % first gives far more).
10. A riff has **2 to 5 accents**, and every count 2, 3, 4, 5 occurs (the count is drawn evenly from 2–5, so each
    about a quarter of the riffs).
11. The first accent is on step 0 **60 % of the time** (more in all, as later accents can land on step 0 too, but
    never all riffs). Over 2000 riffs: between 1100 and 1500 have an accent on step 0.
12. The pedal is in **8ths or 16ths, half the riffs each** (`sixteenths`): over 2000 riffs, 800–1200 in 16ths.
13. Every 4th bar (bar 3, 7, 11, … of a section) **varies the whole last beat, steps 12–15**: each of those steps is
    drawn again (the pedal, or an accent at 35 %). So step 12 changes in many variations, and variations have
    accents in steps 12–15.
14. **Each variation is its own**: it is drawn from `(section_seed, bar / 4)`, so bar 3 and bar 7 of one riff
    (`r.for_bar(seed, 3)` and `r.for_bar(seed, 7)`) differ for nearly every seed.
15. **Notes are clamped to 127**: `power_chord(125, true)` is `([125, 127, 127], 3)` (root, fifth, octave, each at
    most 127).

### Rules for the tests
- Each test has `// REQ: GEN-15` (jazz) or `// REQ: GEN-13` (riffs) on the line above `#[test]`, and a name that
  says the rule (`a_minor_two_is_half_diminished`, not `test3`). One test may cover several bugs.
- Fixed loops (`for seed in 0..300`), never `while` waiting for something a bug could stop. Keep each test under a
  second (a few thousand riffs or a few hundred changes is plenty).
- Rates (rules 9–12): count over a fixed set of seeds and assert a range wide enough for chance. If your test fails
  on the real code, your range or your reading of the rule is wrong, not the code: re-read the rule.
- Exact values where the rule is exact (rules 2–8, 15). In an `assert!`, print the seed and the values, so a
  failure says what happened.
- Three attempts per failing test, then stop and report (AGENTS.md "How to work", 4).

### Not part of this
Changing the generators, the existing tests, the pinned hashes or the `.tsv`. Tests for other bugs.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 022` prints `== task check passed`. Put its whole output in your report,
and for each of the 20 bugs: which test kills it and why. Don't tick anything in PLAN.md.

<!-- task-check
files: crates/synth-core/tests/kill_jazz_riff.rs
new-tests: 8
expect: dev/mutate.sh dev/mutations/022-jazz-riff.tsv 2>&1 | tail -1 => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

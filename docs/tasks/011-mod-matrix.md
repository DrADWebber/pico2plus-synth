## Task: Modulation matrix  (PLAN M1.3, `matrix` part)

### Goal
8 patch slots of source → destination × amount, plus the fixed routings (pitch bend, mod-wheel vibrato), worked
out once per block per voice into one array of destination values that engines read (MOD-3, MOD-4).

### Read first
- SPEC §5.4 Modulation matrix, §5.2 (only the `ModValues` paragraph)
- REQUIREMENTS MOD-3, MOD-4
- crates/synth-core/src/params.rs, crates/synth-core/src/patch.rs (tasks 004, 005 must be done)

### Files
- Create: crates/synth-core/src/modulation/matrix.rs
- Change: crates/synth-core/src/modulation/mod.rs (`pub mod matrix;`), crates/synth-core/src/params.rs (rows
  200–225 and their `ids` constants; add at the end of the 200 range, rule 10), docs/PARAMS.md (regenerate with
  `cargo run -p synth-host -- params` if task 006 is done)
- Don't touch: anything else.

### Behaviour
1. **`ModValues` holds offsets, not final values** (this task wins over SPEC §5.2 "already combining patch value"):
   each engine adds the offset to its own patch value, in the destination's unit. Offsets start at 0 each block.
2. Sources (`Src`, values set by the voice each block): None (always 0), Env1, Env2, Env3 (0..1), Lfo1, Lfo2
   (−1..1), Velocity (0..1), Key, ModWheel (0..1), PitchBend (−1..1), Aftertouch, Expression, Cc1, Cc2 (0..1),
   Random (−1..1, fixed per note).
3. `key_source(note)`: `(note − 60) / 60` below 60, `(note − 60) / 67` from 60 up, so 0 → −1, 60 → 0, 127 → +1.
4. Destinations (`Dest`) and `dest_scale` (the offset for `amount = 1`, `source = 1`):

   | Dest | scale | unit |   | Dest | scale | unit |
   |---|---|---|---|---|---|---|
   | Pitch, Osc1Pitch, Osc2Pitch | 48 | semitones | | WtPos1, WtPos2 | 1 | position 0–1 |
   | Osc1Level, Osc2Level, NoiseLevel | 1 | level | | FmIndex, FmOp1Level … FmOp4Level | 1 | level |
   | PulseWidth | 0.45 | duty | | Amp | 1 | gain |
   | Cutoff | 10 | octaves | | Pan | 2 | pan (−1..1) |
   | Resonance | 1 | 0–1 | | Lfo1Rate, Lfo2Rate | 8 | octaves |
   | | | | | FxSend1, FxSend2, FxSend3 | 1 | level |

5. `compute(&self, src, patch, out)`: `out = 0`; for each slot with source ≠ None and dest present:
   `out[dest] += amount × src[source] × dest_scale(dest)`. Then the fixed routings:
   `Pitch += PitchBend × pitch.bend_range` and `Pitch += ModWheel × Lfo1 × lfo1.pitch_depth`.
   (Env2 → cutoff and key tracking come with the filter's parameters in M2.3.)
6. Params, 3 per slot, slot `n` = 1..8 at ids `200 + 3·(n−1)` …:
   `matrix.n.source` (Enum of the source names, default none), `matrix.n.dest` (Enum of the dest names, default
   pitch), `matrix.n.amount` (Linear −1..1, default 0). Then 224 `matrix.cc1` and 225 `matrix.cc2` (Int 0..119,
   defaults 16 and 17: which MIDI CCs feed the Cc1/Cc2 sources). All Patch scope, no `cc`.
   Source names: `none, env1, env2, env3, lfo1, lfo2, velocity, key, modwheel, pitchbend, aftertouch, expression,
   cc1, cc2, random`. Dest names: `pitch, osc1.pitch, osc2.pitch, osc1.level, osc2.level, noise.level,
   pulse.width, cutoff, resonance, wt.pos1, wt.pos2, fm.index, fm.op1.level, fm.op2.level, fm.op3.level,
   fm.op4.level, amp, pan, lfo1.rate, lfo2.rate, fx.send1, fx.send2, fx.send3`.
7. `Matrix::from_patch(&Patch)` reads the 8 slots once (at note-on and when a matrix param changes), so `compute`
   doesn't decode enums every block. Unknown enum indexes → that slot is off.

### Interface
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(u8)]
pub enum Src { None, Env1, Env2, Env3, Lfo1, Lfo2, Velocity, Key, ModWheel, PitchBend, Aftertouch, Expression, Cc1, Cc2, Random }
pub const NUM_SRC: usize = 15;
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[repr(u8)]
pub enum Dest { Pitch, Osc1Pitch, Osc2Pitch, Osc1Level, Osc2Level, NoiseLevel, PulseWidth, Cutoff, Resonance,
                WtPos1, WtPos2, FmIndex, FmOp1Level, FmOp2Level, FmOp3Level, FmOp4Level, Amp, Pan,
                Lfo1Rate, Lfo2Rate, FxSend1, FxSend2, FxSend3 }
pub const NUM_DEST: usize = 23;
pub const NUM_SLOTS: usize = 8;
impl Src  { pub fn from_index(i: u8) -> Option<Self>; }
impl Dest { pub fn from_index(i: u8) -> Option<Self>; }
pub fn dest_scale(d: Dest) -> f32;
pub fn key_source(note: u8) -> f32;
#[derive(Clone, Copy, Debug)] pub struct ModSources { pub values: [f32; NUM_SRC] }
impl ModSources { pub const fn new() -> Self; pub fn set(&mut self, s: Src, v: f32); pub fn get(&self, s: Src) -> f32; }
#[derive(Clone, Copy, Debug)] pub struct ModValues { pub values: [f32; NUM_DEST] }
impl ModValues { pub const fn new() -> Self; pub fn get(&self, d: Dest) -> f32; }
pub struct Matrix { /* [(Src, Dest, f32); NUM_SLOTS] */ }
impl Matrix {
    pub const fn new() -> Self;               // all slots off
    pub fn from_patch(p: &Patch) -> Self;
    pub fn compute(&self, src: &ModSources, p: &Patch, out: &mut ModValues);
}
```

### Tests to add
- `names_match_enums`: the Enum names of `matrix.1.source`/`.dest` have `NUM_SRC`/`NUM_DEST` entries and
  `from_index(i)` exists for each i; out of range → None. // REQ: MOD-3
- `eight_slots_have_params`: by_key finds `matrix.1.source` … `matrix.8.amount` with the ids of behaviour 6. // REQ: MOD-3
- `single_slot`: Lfo1 → Cutoff, amount 0.5, lfo 1.0 → Cutoff offset 5.0; lfo −1 → −5.0. // REQ: MOD-3
- `slots_add_up` (two slots to the same dest), `negative_amount`, `none_source_does_nothing` // REQ: MOD-3
- `offsets_reset_each_compute` // REQ: MOD-3
- `pitch_bend_uses_patch_range`: range 2, bend +1 → +2 semitones, −1 → −2; range 12 → ±12. // REQ: MOD-4
- `mod_wheel_vibrato`: depth 0.5, wheel 1, lfo1 1 → +0.5; wheel 0 → 0. // REQ: MOD-4
- `key_source_endpoints`: 0 → −1, 60 → 0, 127 → +1. // REQ: MOD-4
- `midi_sources_route`: Velocity, Aftertouch, Expression, Cc1, Cc2 each as a slot source → expected offset. // REQ: MOD-4
- `from_patch_reads_changes`: set a slot in the patch, `from_patch`, `compute` reflects it. // REQ: MOD-3

### Dependencies
None.

### Not part of this
Filling the sources (the voice, task 013), engine destinations' effects (engines), Env2 → cutoff and key tracking
(M2.3), smoothing.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `single_slot` fails if `dest_scale` is left out of the sum (tried once).
- PLAN.md: under M1.3 write *matrix done*; tick M1.3 if Env and Lfo are done too.

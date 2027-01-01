## Task: PRNG and LFO  (PLAN M1.3, `Lfo` part)

### Goal
The small deterministic random generator every part of the core uses (D-12), and the per-voice LFO
(MOD-2) that runs once per block.

### Read first
- SPEC §5.3 Envelopes and LFOs (the `Lfo` bullet only)
- REQUIREMENTS MOD-2; DECISIONS D-12
- crates/synth-core/src/modulation/env.rs (task 003; style and the `advance_block` idea)
- docs/tasks/004-param-table.md, rows 120–135 (the order of the shape and sync names)

### Files
- Create: crates/synth-core/src/dsp/rng.rs, crates/synth-core/src/modulation/lfo.rs
- Change: crates/synth-core/src/dsp/mod.rs (`pub mod rng;`), crates/synth-core/src/modulation/mod.rs (`pub mod lfo;`)
- Don't touch: anything else.

### Behaviour
**Rng (xorshift32)**
1. `Rng::new(seed)`; a seed of 0 is replaced by `0x9E37_79B9` (xorshift is stuck at 0).
2. `next_u32`: `x ^= x << 13; x ^= x >> 17; x ^= x << 5` (wrapping shifts on `u32`), returns the new `x`.
3. `next_f32` in 0..1 from the top 24 bits: `(x >> 8) as f32 / 16_777_216.0`. `next_bipolar` = `2 · next_f32 − 1`.

**Lfo** (per block; values −1..=1 before the fade gain)
4. Phase 0..1 advances by `rate · BLOCK / SAMPLE_RATE` per `advance_block`, wrapping with `phase -= 1.0`.
   Rate is clamped to 0.01..=50 Hz.
5. Shapes (the order matches the `lfo1.shape` names `sine, triangle, saw, square, sh`):
   - Sine: `sin(2π·phase)` (`libm::sinf` is fine: once per block).
   - Triangle: 0 at phase 0, +1 at 0.25, 0 at 0.5, −1 at 0.75.
   - Saw (up): `2·phase − 1`.
   - Square: +1 for phase < 0.5, else −1.
   - Sample-and-hold: a new `next_bipolar()` value each time the phase wraps, and at a retriggered note-on.
6. `advance_block()` returns the value for this block, worked out from the phase **before** advancing, times the
   fade gain.
7. Delay and fade-in: after `note_on()`, the gain is 0 for `delay` seconds, then rises linearly from 0 to 1 over
   `fade` seconds (a fade of 0 jumps to 1). Counted in blocks: `delay · CONTROL_RATE` blocks. Times clamped to 0..=5 s.
   `note_on()` always restarts the delay and fade; it resets the phase to 0 only when retrigger is on.
8. `sync_rate_hz(bpm, sync_index)`: the rate for a `lfo1.sync` index. Beats per cycle: 1/1 = 4, 1/2 = 2,
   1/4 = 1, 1/8 = 0.5, 1/16 = 0.25, 1/32 = 0.125; dotted (`1/4.`, `1/8.`, `1/16.`) × 1.5; triplet (`1/4t`,
   `1/8t`, `1/16t`) × 2/3. Rate = `bpm / 60 / beats`. Index 0 (off) or out of range → `None`. The caller sets
   the result with `set_rate` (there is no MIDI clock yet).

### Interface
```rust
// dsp/rng.rs
#[derive(Clone, Copy, Debug)] pub struct Rng(u32);
impl Rng {
    pub const fn new(seed: u32) -> Self;
    #[inline] pub fn next_u32(&mut self) -> u32;
    #[inline] pub fn next_f32(&mut self) -> f32;
    #[inline] pub fn next_bipolar(&mut self) -> f32;
}
// modulation/lfo.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape { Sine, Triangle, Saw, Square, SampleHold }
impl LfoShape { pub fn from_index(i: u8) -> Option<Self>; }
pub struct Lfo { /* phase, rate, shape, delay/fade counters, retrigger, held S&H value, rng */ }
impl Lfo {
    pub const fn new(seed: u32) -> Self;      // sine, 5 Hz, no delay/fade, retrigger on
    pub fn set_shape(&mut self, s: LfoShape);
    pub fn set_rate(&mut self, hz: f32);
    pub fn set_delay(&mut self, seconds: f32);
    pub fn set_fade(&mut self, seconds: f32);
    pub fn set_retrigger(&mut self, on: bool);
    pub fn note_on(&mut self);
    pub fn advance_block(&mut self) -> f32;
    pub fn phase(&self) -> f32;
}
pub fn sync_rate_hz(bpm: f32, sync_index: u8) -> Option<f32>;
```

### Tests to add
- `rng_known_sequence`: seed 1 gives 270369 first. // REQ: GEN-9
- `rng_zero_seed_is_not_stuck`, `rng_ranges_and_mean`: 100,000 `next_f32` all in 0..1, mean 0.5 ± 0.01;
  `next_bipolar` all in −1..1. // REQ: GEN-9
- `lfo_rate_is_accurate`: rate 2 Hz, count wraps over 10 s (15,000 blocks) → 20 (±1); rate 0.5 Hz and 30 Hz the same way, ±2 %. // REQ: MOD-2
- `lfo_shapes_at_quarter_points`: rate 1.5 Hz (1000 blocks per cycle); the values at blocks 0, 250, 500, 750 for
  each shape match behaviour 5 within 0.01. For the square use blocks 100 and 600 (+1, −1) instead: at 500 the
  summed phase may be just under 0.5. // REQ: MOD-2
- `sample_and_hold_changes_only_at_wraps` and `sample_and_hold_is_deterministic` (same seed → same values) // REQ: MOD-2
- `delay_and_fade_timing`: delay 0.5 s, fade 1 s, square shape: gain 0 until block 750 (±1), 0.5 at block 1500
  (±0.01), 1 from block 2250. // REQ: MOD-2
- `retrigger_resets_phase`, `free_running_keeps_phase` // REQ: MOD-2
- `sync_rates`: 120 bpm: 1/4 → 2 Hz, 1/1 → 0.5 Hz, 1/8. → 2.667 Hz, 1/8t → 6 Hz; index 0 and 13 → None. // REQ: MOD-2
- `values_stay_in_range`: every shape, rates 0.01 and 50, 2 s → all finite, |v| ≤ 1. // REQ: MOD-2

### Dependencies
None.

### Not part of this
MIDI clock (Phase 7), the modulation matrix (task 011), wiring into the voice (task 013).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `lfo_rate_is_accurate` fails if the increment uses `SAMPLE_RATE` without `BLOCK` (tried once).
- PLAN.md: under M1.3 write *Lfo done* (tick M1.3 only when Env, Lfo and matrix are all done).

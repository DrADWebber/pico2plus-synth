## Task: Voice and a temporary sine engine  (PLAN M1.4, item 1, and the steal fade of item 4)

### Goal
One playable voice: envelopes, LFOs and matrix around an engine, with amp, constant-power pan and the 2 ms steal
fade. The engine is a temporary sine (deleted in M2.3) so voices, allocation and the synth can be built and tested
before the real engines exist.

### Read first
- SPEC §5.1 Voice, §5.2 Engines, §5.3 (the velocity sentence)
- REQUIREMENTS MOD-1, MOD-4, AUD-7, ENG-9
- crates/synth-core/src/modulation/ (env.rs, lfo.rs, matrix.rs) and dsp/rng.rs (tasks 003, 010, 011 must be done)
- crates/synth-core/src/patch.rs, crates/synth-core/src/testkit.rs (tasks 005, 012), crates/synth-core/src/dsp/pitch.rs

### Files
- Create: crates/synth-core/src/voice.rs, crates/synth-core/src/engine/mod.rs, crates/synth-core/src/engine/sine.rs
- Change: crates/synth-core/src/lib.rs (`pub mod voice; pub mod engine;`)
- Don't touch: modulation/, patch.rs, params.rs.

### Behaviour
**Engine interface** (SPEC §5.2 with one change: `control` also gets a `VoiceCtx`, because the voice, not the
engine, knows transpose, tune, A4 and glide; this task wins over the SPEC)
1. `VoiceCtx { note: f32, a4_hz: f32 }`: `note` is the fractional MIDI note after part transpose and tune
   (`note + transpose + tune_cents / 100`), before the matrix `Pitch` offset.
2. `EngineVoice` is an enum with one variant `Sine(SineVoice)` for now; `EngineVoice::note_on/control/render`
   dispatch with `match`. `EngineKind` (Sub, Fm, Wavetable, Drum) exists, but every kind plays the sine for now.
3. `SineVoice`: frequency = `note_to_hz(ctx.note + m.get(Pitch), ctx.a4_hz)` clamped to 20..=0.45·fs, set in
   `control`; phase in 0..1; `render` writes `libm::sinf(2π·phase)` (amplitude 1) per sample. `note_on` resets the
   phase to 0 unless `legato`. (`sinf` per sample is accepted only because this engine is temporary.)

**Voice**
4. `note_on(patch, part, note, velocity, age, legato)`: stores them; `velocity` 0–127 → 0–1; loads env times from
   `env1..3.*`; `gate_on(level)` with `level = 1 − sens + sens × vel` using each env's `envN.velocity`; LFOs set from
   `lfo1/2.*` and `note_on()`; `Matrix::from_patch`; a new Random source value from the voice's own `Rng`;
   state `Playing`. With `legato` true, envelopes are not retriggered (only the note changes).
5. `note_off()`: `gate_off` on all three envelopes; state `Released`. `is_free()` is true in `Idle`.
6. `control(patch, ctx, midi)` once per block: `advance_block` for env2, env3 and both LFOs; fill `ModSources`
   (Env1 = amp envelope's current value, Velocity, Key, the MIDI values in `midi`, Random); `matrix.compute`;
   `engine.control`. LFO rates: patch rate × 2^(offset) using **last block's** `Lfo1Rate/Lfo2Rate` offsets.
7. `render(left, right)` **adds** into the buses: engine → `out`; per sample: amp envelope `tick()` × gain × pan.
   Gain = `(amp.level + m.Amp).clamp(0, 1)`. Pan = `(amp.pan + ctx_pan + m.Pan).clamp(−1, 1)` where `ctx_pan` is
   the part pan from `MidiState`; constant power: `θ = (pan + 1)·π/4`, left `cos θ`, right `sin θ`. Gain and pan
   gains move linearly from last block's to this block's values across the block (no zipper, AUD-7).
8. When the amp envelope becomes idle in `Released`, the voice becomes `Idle`.
9. **Steal**: `steal(pending)` → state `Stealing`; the output fades linearly to 0 over 96 samples (2 ms) from where
   it is, then the voice is `Idle` with `pending` kept. `take_pending()` returns it once. A `steal(None)` is used
   for all-sound-off (fade, nothing after).
10. A voice never outputs NaN/Inf for any patch values within the table ranges.

### Interface
```rust
// engine/mod.rs
pub enum EngineKind { Sub, Fm, Wavetable, Drum }
#[derive(Clone, Copy, Debug)] pub struct VoiceCtx { pub note: f32, pub a4_hz: f32 }
pub enum EngineVoice { Sine(sine::SineVoice) }
impl EngineVoice {
    pub const fn new() -> Self;
    pub fn note_on(&mut self, p: &Patch, note: u8, velocity: f32, legato: bool);
    pub fn control(&mut self, p: &Patch, m: &ModValues, ctx: &VoiceCtx);
    pub fn render(&mut self, out: &mut [f32; BLOCK]);
}
// voice.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum VoiceState { Idle, Playing, Released, Stealing }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct PendingNote { pub part: u8, pub note: u8, pub velocity: u8, pub age: u32 }
#[derive(Clone, Copy, Debug)]
pub struct MidiState { pub mod_wheel: f32, pub pitch_bend: f32, pub aftertouch: f32, pub expression: f32,
                       pub cc1: f32, pub cc2: f32, pub pan: f32 }   // 0..1 except pitch_bend, pan −1..1
impl MidiState { pub const fn new() -> Self; }   // all 0 except expression = 1 (not `Default`: that would give 0)
pub struct Voice { pub part: u8, pub note: u8, pub velocity: f32, pub age: u32, /* … */ }
impl Voice {
    pub const fn new(seed: u32) -> Self;
    pub fn state(&self) -> VoiceState;
    pub fn is_free(&self) -> bool;
    pub fn level(&self) -> f32;                  // amp envelope value (for "quietest" stealing)
    pub fn note_on(&mut self, p: &Patch, part: u8, note: u8, velocity: u8, age: u32, legato: bool);
    pub fn note_off(&mut self);
    pub fn steal(&mut self, pending: Option<PendingNote>);
    pub fn take_pending(&mut self) -> Option<PendingNote>;
    pub fn control(&mut self, p: &Patch, ctx: &VoiceCtx, midi: &MidiState);
    pub fn render(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]);
}
```

### Tests to add
A helper plays one voice for N seconds (control + render per block) into a `Vec<(f32, f32)>`; measure with the testkit.
- `voice_pitch_is_exact`: notes 24, 60, 69, 96 → within 1 cent of `note_to_hz`; A4 = 432 shifts note 69 to 432 Hz. // REQ: ENG-9
- `transpose_and_tune_in_ctx`: ctx note 69 + 12 → 880 Hz; tune +50 cents → 452.9 Hz ± 1 cent. // REQ: ENG-9
- `velocity_scales_level`: env1.velocity 1: velocity 64 → RMS about half of velocity 127 (ratio 0.504 ± 0.02). // REQ: MOD-1
- `release_reaches_idle`: release 0.1 s → `Idle` within 0.2 s of `note_off`, output 0 after. // REQ: MOD-1
- `constant_power_pan`: pan −1 → right RMS < 1e-4; pan 0 → left = right = 0.7071 × mono; L² + R² equal (± 1 %) for
  pan −1, −0.5, 0, 0.5, 1. // REQ: VOI-3
- `pitch_bend_through_matrix`: `midi.pitch_bend = 1`, range 2 → pitch + 2 semitones ± 1 cent. // REQ: MOD-4
- `mod_wheel_vibrato_moves_pitch`: note 69, wheel 1, depth 1, LFO 5 Hz sine, 1 s: over 20 ms windows the highest
  pitch is ≥ 0.8 semitone above 440 Hz and the lowest ≥ 0.8 below; with wheel 0 every window is within 1 cent. // REQ: MOD-4
- `steal_fade_is_click_free`: a 1 kHz note at full level, `steal(Some(..))` → over the fade, `max_step` ≤
  1.1 × the note's own `max_step`; output is exactly 0 from 96 samples after the steal (allow up to one block of
  delay if the steal takes effect at the next block); `take_pending` then returns the note once. // REQ: AUD-7, VOI-5
- `level_jumps_are_smoothed`: change `amp.level` 1 → 0 between blocks: `max_step` stays ≤ 1.1 × the sine's own. // REQ: AUD-7
- `legato_note_on_keeps_envelope`: a legato note-on during sustain doesn't restart the attack. // REQ: VOI-6
- `extreme_patch_values_stay_finite`: every patch param at its min, then at its max, 0.5 s each → finite. // REQ: AUD-6

### Dependencies
None.

### Not part of this
Voice allocation (task 014), the synth and part buses (task 015), glide (M2.4), the real engines (Phase 2–4).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `steal_fade_is_click_free` fails if `steal` cuts to 0 at once (tried once).
- PLAN.md: tick M1.4 item 1.

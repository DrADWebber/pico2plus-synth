## Task: Synth: events in, stereo blocks out  (PLAN M1.4, items 3–4)

### Goal
The top-level `Synth` that firmware and host both drive: it takes events, routes them to parts, allocates voices,
renders part buses and mixes the master output. After this, 16 notes of sine can be played from MIDI events, and
tests can render a patch with `testkit::render_patch`.

### Read first
- SPEC §4.2 Synth, §3.2 (how firmware calls it), §5.5
- REQUIREMENTS VOI-3, VOI-4, VOI-5, VOI-7, AUD-6, AUD-7, MOD-4, MID-4
- crates/synth-core/src/{event.rs, multi.rs, patch.rs, voice.rs, voice_alloc.rs, midi/router.rs, testkit.rs}
  (tasks 005, 007, 008, 009, 012, 013, 014 must be done)

### Files
- Create: crates/synth-core/src/synth.rs
- Change: crates/synth-core/src/lib.rs (`pub mod synth;`), crates/synth-core/src/testkit.rs (add `render_patch`)
- Don't touch: the files of earlier tasks. If one needs a change, stop and say so in the report.

### Behaviour
1. `Synth` owns: `multi: Multi`, `patches: [Patch; NUM_PARTS]` (one per part), `voices: [Voice; MAX_VOICES]` (seed
   each voice differently, e.g. `i + 1`), a `Router`, per-part `PartState` (sustain on/off, which voices are held
   by sustain, `MidiState` values), an `age` counter.
2. `Synth::new()` is a **`const fn`**, so firmware can keep it in a `static` without building it on a small stack.
   Use `while` loops to fill arrays. No internal references (SPEC §4.2).
3. `load_patch(part, &Patch)` replaces that part's patch (copied). (The `LoadPatch` event with patch slots is
   firmware work, later; in `handle_event` it does nothing yet.) `multi_mut()` gives access to part settings.
4. `handle_event(&Event)`. `Panic` → every voice `steal(None)` (2 ms fade), sustain off. `SetParam` → stored in the
   part's patch, the part, or the multi by scope (`params::scope_index`). Everything else goes through the router;
   the synth carries out each `PartAction`:
   - NoteOn → `voice_alloc::allocate` with each part's `PartLimits` (mode from the patch's `voice.mode`):
     Free/Retrigger/Reuse → `voice.note_on(..)` (Reuse passes its `legato`); Steal → `voice.steal(Some(pending))`;
     `None` → drop. `age` increases by 1 per note-on.
   - NoteOff → the part's voices playing that note: if sustain is on, mark them held; else `note_off()`.
   - Sustain off → `note_off()` every held voice of the part.
   - PitchBend → `midi.pitch_bend = value / 8192`; Aftertouch → `/127`; Controller 1 → mod wheel, 11 → expression,
     `matrix.cc1/cc2` numbers (from the part's patch) → cc1/cc2, all `/127`.
   - SetParam → as above. AllNotesOff → `note_off` every voice of the part (ignores sustain). AllSoundOff →
     `steal(None)` every voice of the part. ResetControllers → wheel 0, bend 0, aftertouch 0, expression 1,
     sustain off (releasing held voices).
   - Program → ignored until patch storage exists (M6); write a comment saying so.
5. `process_block(left, right)` in this order:
   1. Start pending notes: for each voice, `take_pending()` → `note_on` with its part's patch.
   2. For each non-idle voice: `control(patch, ctx, midi)` with `ctx.note = note + part.transpose + part.tune/100`,
      `ctx.a4_hz = master.a4`, `midi.pan = part.pan`.
   3. `render_voices(0..MAX_VOICES, &mut buses)`: clear the buses, each voice renders into its part's bus pair.
   4. Mix: each part bus × `part.volume`, summed, × `master.volume`, then a hard clip to −1..=1 (the limiter comes
      in M2.5). Write into `left`/`right` (overwrite, not add).
   5. Any non-finite sample is replaced by 0 before the output (AUD-6), and counted in `BlockStats`.
6. Events carry `frame`, but MVP applies them all at the start of the block (SPEC §4.2 allows this).
7. `stats()` → `BlockStats { voices_active: u8 (non-idle), part_activity: u8 (bit per part with a non-idle voice),
   non_finite: u32 (total so far) }`.
8. `testkit::render_patch(patch, notes, seconds) -> Vec<(f32, f32)>`: a new `Synth`, the patch on part 0, notes as
   `(start_s, length_s, note, velocity)` sent as `Target::Part(0)` events at the block that contains their time.

### Interface
```rust
pub struct PartBuses { pub left: [[f32; BLOCK]; NUM_PARTS], pub right: [[f32; BLOCK]; NUM_PARTS] }
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockStats { pub voices_active: u8, pub part_activity: u8, pub non_finite: u32 }
pub struct Synth { /* … */ }
impl Synth {
    pub const fn new() -> Self;
    pub fn load_patch(&mut self, part: usize, patch: &Patch);
    pub fn multi(&self) -> &Multi;
    pub fn multi_mut(&mut self) -> &mut Multi;
    pub fn handle_event(&mut self, ev: &Event);
    pub fn process_block(&mut self, left: &mut [f32; BLOCK], right: &mut [f32; BLOCK]);
    pub fn render_voices(&mut self, range: core::ops::Range<usize>, buses: &mut PartBuses);
    pub fn stats(&self) -> BlockStats;
}
// testkit.rs
pub fn render_patch(patch: &Patch, notes: &[(f32, f32, u8, u8)], seconds: f32) -> Vec<(f32, f32)>;
```

### Tests to add
- `sixteen_notes_render_without_nan`: 16 notes on part 0 for 1 s → finite, 16 voices active, peak ≤ 1. // REQ: AUD-6, VOI-4
- `seventeenth_note_steals`: 17 notes → still 16 active, the oldest note's voice was stolen, output finite, and
  `max_step` over the whole render ≤ 1.1 × that of 16 notes without stealing. // REQ: VOI-5, AUD-7
- `layered_parts_use_two_voices_per_note`: parts 0 and 1 on channel 1, one MIDI note → 2 voices. // REQ: VOI-7
- `key_split_plays_the_right_patch`: two parts split at 60, patches differing in `amp.level` → expected RMS each side. // REQ: VOI-7
- `part_transpose_tune_volume_pan`: transpose +12 → pitch × 2; tune −100 → one semitone down; volume 0 → silence;
  pan −1 → right silent. // REQ: VOI-3
- `reserves_are_respected`: part 1 reserve 4 holds 4 notes; part 0 plays 16 more → part 1 still has 4 active. // REQ: VOI-4
- `sustain_pedal_holds_notes`: note off while CC 64 ≥ 64 → still sounding; CC 64 = 0 → releases. // REQ: MID-4, MOD-4
- `all_sound_off_fades_and_all_notes_off_releases`: CC 120 → silent within 2 ms + one block with small
  `max_step`; CC 123 → voices Released. // REQ: MID-4, AUD-7
- `pitch_bend_event_bends`: bend +8191, range 2 → +2 semitones ± 2 cents. // REQ: MOD-4
- `set_param_event_changes_sound`: `SetParam amp.level 0` for part 0 → output fades to silence with no click. // REQ: AUD-7
- `master_volume_and_clip`: master 0 → silence; 16 loud notes in phase → |y| ≤ 1. // REQ: AUD-6
- `synth_new_is_const`: `const S: Synth = Synth::new();` in the test module compiles, and a block rendered from
  `S` is silent and finite. // REQ: AUD-6
- `render_patch_works`: one note of note 69 → pitch 440 Hz ± 1 cent. // REQ: ENG-9

### Dependencies
None.

### Not part of this
FX and sends (Phase 5), the limiter (M2.5), glide and mono note priority (M2.4), patch slots / Program change
(M6), sample-accurate event frames, `render_voices` on two cores (D-7 later).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `reserves_are_respected` fails if `PartLimits.reserved` is always passed as 0 (tried once).
- PLAN.md: tick M1.4 items 3 and 4; tick M1.4 if items 1–2 are ticked.

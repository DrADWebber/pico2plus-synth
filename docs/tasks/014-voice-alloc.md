## Task: Voice allocation and stealing  (PLAN M1.4, item 2)

### Goal
Decide which of the 16 voices plays a new note, sharing voices between parts with per-part limits and reserves
(VOI-4) and stealing in a fixed order when none is free (VOI-5). Pure logic over a summary of the voices, so it is
tested with scripted note sequences and no audio.

### Read first
- SPEC §5.5 Voice allocation
- REQUIREMENTS VOI-4, VOI-5, VOI-6
- crates/synth-core/src/voice.rs (task 013: only `VoiceState`)

### Files
- Create: crates/synth-core/src/voice_alloc.rs
- Change: crates/synth-core/src/lib.rs (`pub mod voice_alloc;`)
- Don't touch: voice.rs.

### Behaviour
`allocate(voices, part, note, limits)` returns what to do, applying the **first** rule that matches. "Active"
means state Playing or Released. Voices in `Stealing` are never chosen and don't count. Ties are broken by the
lower voice index.
1. **Mono/legato** (`limits[part].mode` is Mono or Legato): if the part has an active voice →
   `Reuse { voice, legato }` with `legato = mode == Legato && that voice is Playing`.
2. **Same note again**: an active voice of this part with this note → `Retrigger(voice)`.
3. **Part at its own limit**: if the part's active voices ≥ `max_voices` → `Steal` one of its own: its quietest
   Released voice (lowest `level`), else its oldest Playing (lowest `age`).
4. **Free voice**: the lowest-index `Idle` voice → `Free(voice)`.
5. **Released voices**: the quietest Released voice of any part → `Steal(voice)`.
6. **Most over reserve**: for each part with active voices, `over = active − reserved`. Candidates are parts with
   `over > 0`, plus the requesting part itself if it has any active voice (a part may always steal from itself).
   Take the candidate with the highest `over` (ties: lower part index; the requesting part counts with its real
   `over`, even if ≤ 0), and steal its oldest Playing voice → `Steal(voice)`.
7. Otherwise → `None` (the note is dropped; every other part is at or under its reserve).
8. Never panics; `part ≥ NUM_PARTS` → `None`; works for any `voices.len()` up to `MAX_VOICES`.

### Interface
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum PartMode { Poly, Mono, Legato }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceInfo { pub part: u8, pub note: u8, pub state: VoiceState, pub age: u32, pub level: f32 }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartLimits { pub mode: PartMode, pub max_voices: u8, pub reserved: u8 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allocation { Free(usize), Retrigger(usize), Reuse { voice: usize, legato: bool }, Steal(usize) }
pub fn allocate(voices: &[VoiceInfo], part: u8, note: u8, limits: &[PartLimits; NUM_PARTS]) -> Option<Allocation>;
```

### Tests to add
A helper builds `VoiceInfo` arrays from short descriptions; another plays a script (note-ons with increasing age,
applying each `Allocation` to the array) so sequences read like the scenario.
- `free_voices_are_used_lowest_first` // REQ: VOI-4
- `released_voice_is_stolen_before_playing`, `quietest_released_is_chosen` // REQ: VOI-5
- `oldest_note_of_most_over_part_is_stolen`: part 0 with 10 voices (reserve 2), part 1 with 6 (reserve 0), all
  Playing → part 0's oldest. // REQ: VOI-5
- `reserve_is_never_taken`: part 0 has 12 voices (reserve 0), part 1 has 4 (reserve 4); part 1 asks → part 0's
  oldest; part 0 asks → its own oldest, never part 1's. // REQ: VOI-4
- `nothing_to_steal_drops_the_note`: part 2 (no voices) asks while parts 0/1 sit exactly at their reserves → `None`. // REQ: VOI-4
- `max_voices_steals_own_even_with_idle_voices`: part 0 max 2, playing 2, 14 idle → steals its own oldest. // REQ: VOI-4
- `same_note_retriggers` // REQ: VOI-5
- `mono_reuses_and_legato_flag`: mono → `Reuse { legato: false }`; legato with the voice Playing → `legato: true`;
  legato with the voice Released → `false`. // REQ: VOI-6
- `stealing_voices_are_skipped` // REQ: VOI-5
- `bad_part_index_is_none` // REQ: VOI-4

### Dependencies
None.

### Not part of this
Carrying out the allocation, the 2 ms fade (voice, task 013), sustain pedal, mono note priority stack (M2.4).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `reserve_is_never_taken` fails if the `over > 0` condition is removed (tried once).
- PLAN.md: tick M1.4 item 2.

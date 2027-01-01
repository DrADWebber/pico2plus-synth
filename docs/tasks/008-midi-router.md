## Task: MIDI router: channels → parts  (PLAN M1.2, item 3, first half)

### Goal
Turn one channel event into actions for the parts that listen to it, using each part's channel, key range and
velocity range, so that parts can be layered and split (VOI-7). The synth (task 015) carries the actions out.

### Read first
- SPEC §8.2 Router
- REQUIREMENTS MID-4, VOI-3, VOI-7
- crates/synth-core/src/event.rs (task 007), crates/synth-core/src/multi.rs (task 005)

### Files
- Create: crates/synth-core/src/midi/router.rs
- Change: crates/synth-core/src/midi/mod.rs (`pub mod router;`)
- Don't touch: event.rs, multi.rs, parser.rs.

### Behaviour
1. `route(&mut self, multi, kind, out)` calls `out(action)` once per action, parts in index order. No heap, no
   return list.
2. **Which parts.** `Target::Channel(c)`: every part whose `channel() == Some(c)`. `Target::Part(p)`: only part
   `p` if `p < NUM_PARTS` (else nothing), with **no** key or velocity range check.
3. **NoteOn**: only parts with `key_low ≤ note ≤ key_high` and `vel_low ≤ velocity ≤ vel_high`. Velocity 0 is
   handled as a NoteOff.
4. **NoteOff**: parts on the channel with the note in their key range. The velocity range is **not** checked
   (a note-off's velocity has nothing to do with the note-on's).
5. **Control** (for each matched part):
   - CC 0 / CC 32: remember the bank MSB / LSB for that channel (16 channels); no action.
   - CC 64: `Sustain { on: value >= 64 }`.
   - CC 120: `AllSoundOff`; CC 123: `AllNotesOff`; CC 121: `ResetControllers`.
   - Any other CC: `Controller { cc, value }` (task 009 turns CCs that map to parameters into `SetParam`).
6. **Program**: Channel target → `Program { bank: (msb << 7) | lsb, program }` using the remembered bank of
   that channel (0 at start-up); Part target → the event's own `bank`.
7. **PitchBend**, **Aftertouch**: one action per matched part.
8. Other `EventKind`s (SetParam, Clock, LoadPatch, Panic): no actions; the synth handles them itself.
9. Channels > 15 and notes/values > 127 never panic (ignore the event).

### Interface
```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PartAction {
    NoteOn { part: u8, note: u8, velocity: u8 },
    NoteOff { part: u8, note: u8, velocity: u8 },
    Sustain { part: u8, on: bool },
    PitchBend { part: u8, value: i16 },
    Aftertouch { part: u8, value: u8 },
    Controller { part: u8, cc: u8, value: u8 },
    Program { part: u8, bank: u16, program: u8 },
    AllSoundOff { part: u8 },
    AllNotesOff { part: u8 },
    ResetControllers { part: u8 },
}
pub struct Router { /* bank msb/lsb per channel */ }
impl Router {
    pub const fn new() -> Self;
    pub fn route(&mut self, multi: &Multi, kind: &EventKind, out: &mut impl FnMut(PartAction));
}
```

### Tests to add
A helper collects actions into a `Vec`. Set part channels/ranges with `multi.parts[i].set(ids::PART_CHANNEL, ..)`.
- `default_multi_routes_channel_n_to_part_n` // REQ: VOI-3
- `layered_parts_both_play`: parts 0 and 1 on channel 1 → two NoteOns. // REQ: VOI-7
- `key_split`: part 0 keys 0–59, part 1 keys 60–127 on the same channel → note 59 to part 0 only, 60 to part 1 only. // REQ: VOI-7
- `velocity_split` and `note_off_ignores_velocity_range` // REQ: VOI-7
- `channel_off_part_gets_nothing` // REQ: VOI-3
- `velocity_zero_note_on_is_note_off` // REQ: MID-4
- `sustain_and_mode_messages`: CC 64 at 63/64, CC 120, 121, 123. // REQ: MID-4
- `program_change_uses_bank_select`: CC 0 = 1, CC 32 = 2, program 5 → bank 130; another channel still bank 0. // REQ: MID-4
- `part_target_bypasses_channel_and_ranges`, `part_target_out_of_range_is_ignored` // REQ: VOI-3
- `pitch_bend_and_aftertouch_reach_every_matched_part` // REQ: MID-4
- `other_ccs_pass_through_as_controller` // REQ: MID-4

### Dependencies
None.

### Not part of this
CC → parameter map and NRPN (task 009), carrying out actions (task 015), MIDI clock handling.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `key_split` fails if the key-range check is removed (tried once).
- PLAN.md: under M1.2 item 3 write *router done; CC map and NRPN in task 009* (don't tick yet).

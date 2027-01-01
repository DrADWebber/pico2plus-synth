## Task: Events and the event queue  (PLAN M1.2, item 1)

### Goal
The one event type that every source (USB MIDI, console, later the sequencer) uses to talk to the synth on core 1
(GEN-1), plus the conversion from a parsed MIDI message.

### Read first
- SPEC §3.4 Events
- REQUIREMENTS GEN-1, MID-4
- crates/synth-core/src/midi/parser.rs (task 002 must be done), crates/synth-core/src/params.rs (task 004 must be done)

### Files
- Create: crates/synth-core/src/event.rs
- Change: crates/synth-core/src/lib.rs (`pub mod event;`), crates/synth-core/Cargo.toml (heapless, if task 005
  hasn't added it)
- Don't touch: midi/parser.rs.

### Behaviour
1. Types as in SPEC §3.4, plus:
   - `ClockEvent { Tick, Start, Stop, Continue }`.
   - `PatchRef(pub u8)`: the index of one of `NUM_PARTS` patch slots (the slots themselves are firmware, later).
   - Every type derives `Clone, Copy, Debug, PartialEq`.
2. `Event` is at most 16 bytes (256 of them must fit in 4 KB).
3. `EventKind::from_midi(&MidiMessage) -> Option<EventKind>`, always with `Target::Channel(channel)`:
   - NoteOn, NoteOff, ControlChange → Control, PitchBend, ChannelAftertouch → Aftertouch.
   - ProgramChange → `Program { bank: 0, .. }`. (Bank select arrives as CC 0/32 Control events; the router,
     task 008, remembers it per channel and uses it for Channel targets.)
   - Clock → `Clock(Tick)`, Start/Stop/Continue → the matching `ClockEvent`.
   - Reset (0xFF) → `Panic`.
   - Everything else (PolyAftertouch, SysEx, MTC, song position/select, tune request, active sensing) → `None`.
4. `pub type EventQueue = heapless::spsc::Queue<Event, 256>;` (as in SPEC). Note: depending on the heapless
   version, a `Queue<_, N>` holds N or N − 1 items; the test only relies on "at least 255".

### Interface
```rust
pub enum Target { Channel(u8), Part(u8) }
pub enum ClockEvent { Tick, Start, Stop, Continue }
pub struct PatchRef(pub u8);
pub enum EventKind { /* exactly the SPEC §3.4 variants */ }
pub struct Event { pub frame: u8, pub kind: EventKind }
impl EventKind { pub fn from_midi(m: &MidiMessage) -> Option<EventKind>; }
pub type EventQueue = heapless::spsc::Queue<Event, 256>;
```

### Tests to add
- `event_is_small`: `core::mem::size_of::<Event>() <= 16`. // REQ: GEN-1
- `midi_channel_messages_convert` (each kind, channels 0 and 15, values kept) // REQ: GEN-1, MID-4
- `program_change_has_bank_zero`, `realtime_converts_to_clock`, `reset_is_panic` // REQ: MID-4
- `other_messages_give_none` // REQ: GEN-1
- `queue_holds_at_least_255_events_and_then_refuses`: enqueue until `Err`, count ≥ 255, dequeue gives them back
  in order. // REQ: GEN-1

### Dependencies
`heapless = { version = "0.9", default-features = false }` (agreed; task 005 adds the `serde` feature).

### Not part of this
Routing (task 008), applying events (task 015), patch slots and atomics (firmware, later).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `midi_channel_messages_convert` fails if NoteOn and NoteOff are swapped in `from_midi` (tried once).
- PLAN.md: tick M1.2 item 1.

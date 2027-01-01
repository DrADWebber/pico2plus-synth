## Task: MIDI byte-stream parser  (PLAN M1.2, first item)

### Goal
Turn a stream of MIDI 1.0 bytes (from USB, a UART or a file) into whole messages, robustly, without a heap.

### Read first
- SPEC §8.1 Parser
- REQUIREMENTS MID-3, MID-4
- crates/synth-core/src/lib.rs, crates/synth-core/src/dsp/pitch.rs (style of a module and its tests)

### Files
- Create: crates/synth-core/src/midi/mod.rs (just `pub mod parser;`), crates/synth-core/src/midi/parser.rs
- Change: crates/synth-core/src/lib.rs (add `pub mod midi;`)
- Don't touch: anything else.

### Behaviour
1. `push(byte)` returns `Some(message)` when `byte` completes a message, otherwise `None`.
2. Channel messages: 0x80 note off, 0x90 note on, 0xA0 poly aftertouch, 0xB0 control change, 0xC0 program
   change, 0xD0 channel aftertouch, 0xE0 pitch bend. `channel` is 0–15 (the low nibble). Pitch bend is
   `((msb << 7) | lsb) − 8192`, giving −8192..=8191.
3. **Note on with velocity 0** is returned as `NoteOff { velocity: 0, .. }`.
4. **Running status:** after a channel message, data bytes without a new status byte start another message of
   the same type and channel. System common messages (0xF0–0xF7) cancel running status; real-time bytes don't.
5. **Real-time bytes** (0xF8 clock, 0xFA start, 0xFB continue, 0xFC stop, 0xFE active sensing, 0xFF reset) are
   returned immediately, even in the middle of another message or of a SysEx, and don't disturb it.
   0xF9 and 0xFD are undefined: ignore them.
6. **System common:** 0xF1 MTC quarter frame (1 data byte), 0xF2 song position (2 bytes, 14-bit), 0xF3 song
   select (1 byte), 0xF6 tune request (0 bytes). 0xF4/0xF5 are undefined: ignore them and wait for a status byte.
7. **SysEx:** 0xF0 starts collecting data bytes into a 512-byte buffer (the 0xF0/0xF7 themselves are not
   stored). 0xF7 ends it and returns `SysEx { len }`; the bytes are then readable through `sysex_data()` until
   the next `push`. If more than 512 data bytes arrive, the message is dropped: count it in `sysex_overflows`
   and return nothing at the 0xF7. A status byte other than real-time or 0xF7 during a SysEx ends the SysEx
   without returning it (count it in `sysex_overflows` too) and is then handled as normal.
8. Data bytes with no status to belong to (at start-up, or after a system common message) are ignored.
9. Nothing ever panics, whatever the bytes.

### Interface
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiMessage {
    NoteOff { channel: u8, note: u8, velocity: u8 },
    NoteOn { channel: u8, note: u8, velocity: u8 },          // velocity is never 0 here
    PolyAftertouch { channel: u8, note: u8, value: u8 },
    ControlChange { channel: u8, controller: u8, value: u8 },
    ProgramChange { channel: u8, program: u8 },
    ChannelAftertouch { channel: u8, value: u8 },
    PitchBend { channel: u8, value: i16 },
    SysEx { len: usize },
    MtcQuarterFrame(u8),
    SongPosition(u16),
    SongSelect(u8),
    TuneRequest,
    Clock, Start, Continue, Stop, ActiveSensing, Reset,
}
pub const SYSEX_MAX: usize = 512;
pub struct MidiParser { /* private */ }
impl MidiParser {
    pub const fn new() -> Self;
    pub fn push(&mut self, byte: u8) -> Option<MidiMessage>;
    pub fn sysex_data(&self) -> &[u8];          // data of the last completed SysEx
    pub fn sysex_overflows(&self) -> u32;
}
```
(Clippy may ask for `impl Default`; add one that calls `new()`.)

### Tests to add
In `parser.rs` under `#[cfg(test)]`. A helper `fn parse_all(bytes: &[u8]) -> Vec<MidiMessage>` keeps tests short.
- `note_on_and_off`, `note_on_velocity_zero_is_note_off` // REQ: MID-3, MID-4
- `all_channel_message_types_and_channels` (channel 0 and 15 for each type) // REQ: MID-4
- `pitch_bend_range`: `E0 00 00` → −8192, `E0 00 40` → 0, `E0 7F 7F` → 8191 // REQ: MID-4
- `running_status`: `90 3C 64 3E 64 40 00` → NoteOn 60, NoteOn 62, NoteOff 64 // REQ: MID-3
- `realtime_inside_a_message`: `90 3C F8 64` → Clock, then NoteOn 60 vel 100 // REQ: MID-3
- `realtime_inside_sysex` and `sysex_collects_data` // REQ: MID-3
- `sysex_overflow_is_dropped_and_counted`: 600 data bytes → no SysEx, count 1, next note parses // REQ: MID-3
- `status_byte_ends_sysex` // REQ: MID-3
- `system_common_cancels_running_status` // REQ: MID-3
- `stray_data_bytes_are_ignored` // REQ: MID-3
- `random_bytes_never_panic`: 1,000,000 bytes from a small xorshift32 written in the test (seed 1); also check
  that every returned channel is ≤ 15 and every data value ≤ 127 // REQ: MID-3

### Dependencies
None.

### Not part of this
Routing to parts, CC/NRPN meaning, USB-MIDI packets, SysEx commands (later tasks).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- The running-status test fails if running status is removed (tried once).
- PLAN.md: tick the `midi::parser` item of M1.2.

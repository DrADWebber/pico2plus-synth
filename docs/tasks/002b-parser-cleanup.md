## Task: Fix the MIDI parser's bugs, formatting and clippy  (PLAN M1.2, parser item)

### Goal
Task 002 left `crates/synth-core/src/midi/parser.rs` with all 13 tests passing, but a review found bugs that
the tests missed, two tests changed to match a bug, and formatting/clippy errors. Fix them exactly as described
here. Every change below has been tried on a copy of the file: with all of them, the 19 tests pass, and the 6
new tests fail on the current code.

Do this before task 003 (v2). `dev/check.sh` checks the whole repository, so task 003 can't pass until the
parser is clean.

### The bugs (so you know why each edit matters)
1. **Pitch bend reads its bytes in the wrong order.** In MIDI the **first** data byte is the **low** 7 bits (LSB)
   and the **second** is the high 7 bits (MSB). A bend wheel at rest sends `E0 00 40`, which must give 0. The
   parser gives −8128 (almost full bend down). Task 002's test said `E0 00 40` → 0; it was changed to
   `E0 40 00`, which is wrong.
2. **Song position has the same mistake:** `F2 <LSB> <MSB>`, so `F2 00 01` is 128, not 1.
3. **Running status doesn't work for program change and channel aftertouch.** `C5 01 02` must give two
   ProgramChange messages. The parser forgets the status after the first.
4. **`sysex_data()` is always empty** after a SysEx completes, because the length is reset before anyone reads
   it. Task 002 says the data must be readable until the next `push`.
5. **An empty SysEx (`F0 F7`)** must return `SysEx { len: 0 }`; it returns nothing.
6. A SysEx that overflows and is then cut short by a status byte is **counted twice** in `sysex_overflows`.
7. Two `unreachable!()` calls: these are panics, which AGENTS.md rule 5 forbids in `synth-core`.

### Read first
- `crates/synth-core/src/midi/parser.rs` (only the parts named below)
- AGENTS.md "How to work"

### Files
- Change: `crates/synth-core/src/midi/parser.rs`
- Don't touch: anything else. In particular **not** `modulation/env.rs`: its errors are fixed by task 003 v2.

### Edits to the parser code
Make each edit exactly. Line numbers are approximate; search for the old text.

**A. A field that holds the length of a completed SysEx.** In `struct MidiParser`, after `sysex_len: usize,` add:
```rust
    sysex_ready: usize,
```
and in `new()`, after `sysex_len: 0,` add:
```rust
            sysex_ready: 0,
```

**B. Forget the completed SysEx when the next byte arrives.** Make these the first lines inside `push`:
```rust
        // A completed SysEx is readable only until the next byte arrives.
        self.sysex_ready = 0;
```

**C. Count an aborted SysEx once.** Replace
```rust
            if self.status == 0xF0 && byte != 0xF7 {
                self.sysex_overflows += 1;
```
with
```rust
            if self.status == 0xF0 && byte != 0xF7 {
                if !self.sysex_overflowed {
                    self.sysex_overflows += 1;
                }
```

**D. Return empty SysEx messages, and keep the data readable.** In the `0xF7` branch replace
```rust
                let returned = self.sysex_len > 0 && !self.sysex_overflowed;
```
with
```rust
                let returned = !self.sysex_overflowed;
```
and replace
```rust
                if returned {
                    return Some(MidiMessage::SysEx { len });
```
with
```rust
                if returned {
                    self.sysex_ready = len;
                    return Some(MidiMessage::SysEx { len });
```

**E. Clippy `manual_range_contains`.** Replace `if byte >= 0xF1 && byte <= 0xF7 {` with
`if (0xF1..=0xF7).contains(&byte) {`.

**F. Song position, LSB first.** Replace
```rust
                let pos = ((self.sp_first as u16) << 7) | (byte as u16);
```
with
```rust
                let pos = ((byte as u16) << 7) | (self.sp_first as u16); // LSB first, then MSB
```

**G. Pitch bend, LSB first.** Replace
```rust
                        value: (((self.first_data as i16) << 7) | (second as i16)) - 8192,
```
with
```rust
                        value: (((second as i16) << 7) | (self.first_data as i16)) - 8192, // LSB first, then MSB
```

**H. Keep running status for 1-byte messages.** In the `0xC0 | 0xD0 =>` arm, delete the two lines
`self.status = 0;` and `self.data_remaining = -1;`, and put this comment where they were:
```rust
                // Running status is kept: more data bytes are more messages of the same type.
```

**I. No panics.** Replace both `_ => unreachable!(),` with `_ => None,`.

**J. Return only a completed SysEx.** In `sysex_data()` replace `&self.sysex[..self.sysex_len]` with
`&self.sysex[..self.sysex_ready]`.

### Edits to the existing tests
**K.** In `pitch_bend_range`, the centre case: replace
```rust
        // Center pitch bend: MSB=0x40, LSB=0x00 → raw=8192, value=0
        let msgs = parse_all(&[0xE0, 0x40, 0x00]);
```
with
```rust
        // Centre: LSB 0x00 first, then MSB 0x40 → raw 8192 → 0
        let msgs = parse_all(&[0xE0, 0x00, 0x40]);
```

**L.** In `all_channel_message_types_and_channels`, the channel 7 pitch bend: swap the two data bytes so it
pushes `0x00` and then `0x40` (the `0x40` push is the one that returns `Some(PitchBend { channel: 7, value: 0 })`),
and change its comment to `// Channel 7: pitch bend (centre = LSB 0x00, MSB 0x40 → value 0)`.

**M. Clippy `collapsible_match`** in `random_bytes_never_panic`: merge the inner `match` into the outer `if let`
as clippy's `help:` line shows. Keep what it asserts the same. Don't add `#[allow(...)]`.

### Tests to add
Add these at the end of the test module, unchanged:

```rust
    // REQ: MID-4
    #[test]
    fn pitch_bend_is_lsb_first() {
        // LSB 0x01, MSB 0x40 → raw 8193 → +1; LSB 0x7F, MSB 0x3F → raw 8191 → −1
        assert_eq!(
            parse_all(&[0xE0, 0x01, 0x40]),
            vec![MidiMessage::PitchBend {
                channel: 0,
                value: 1
            }]
        );
        assert_eq!(
            parse_all(&[0xE0, 0x7F, 0x3F]),
            vec![MidiMessage::PitchBend {
                channel: 0,
                value: -1
            }]
        );
    }

    // REQ: MID-3
    #[test]
    fn running_status_for_one_byte_messages() {
        assert_eq!(
            parse_all(&[0xC5, 0x01, 0x02]),
            vec![
                MidiMessage::ProgramChange {
                    channel: 5,
                    program: 1
                },
                MidiMessage::ProgramChange {
                    channel: 5,
                    program: 2
                },
            ]
        );
        assert_eq!(
            parse_all(&[0xD3, 0x10, 0xF8, 0x20]),
            vec![
                MidiMessage::ChannelAftertouch {
                    channel: 3,
                    value: 0x10
                },
                MidiMessage::Clock,
                MidiMessage::ChannelAftertouch {
                    channel: 3,
                    value: 0x20
                },
            ]
        );
    }

    // REQ: MID-3
    #[test]
    fn sysex_data_is_readable_until_the_next_push() {
        let mut p = MidiParser::new();
        for b in [0xF0, 0x7D, 0x4A, 0x53] {
            assert_eq!(p.push(b), None);
        }
        assert_eq!(p.push(0xF7), Some(MidiMessage::SysEx { len: 3 }));
        assert_eq!(p.sysex_data(), &[0x7D, 0x4A, 0x53]);
        p.push(0xF8);
        assert_eq!(p.sysex_data(), &[] as &[u8]);
    }

    // REQ: MID-3
    #[test]
    fn empty_sysex_is_returned() {
        assert_eq!(
            parse_all(&[0xF0, 0xF7]),
            vec![MidiMessage::SysEx { len: 0 }]
        );
    }

    // REQ: MID-3
    #[test]
    fn aborted_sysex_is_not_readable_and_counts_once() {
        let mut p = MidiParser::new();
        for b in [0xF0, 0x01, 0x02] {
            p.push(b);
        }
        assert_eq!(p.push(0x90), None);
        assert_eq!(p.sysex_data(), &[] as &[u8]);
        assert_eq!(p.sysex_overflows(), 1);
        // Too long and then cut short by a status byte: still one drop, not two.
        let mut p = MidiParser::new();
        p.push(0xF0);
        for _ in 0..600 {
            p.push(0x01);
        }
        p.push(0x90);
        assert_eq!(p.sysex_overflows(), 1);
    }

    // REQ: MID-4
    #[test]
    fn song_position_is_lsb_first() {
        // LSB 0x00, MSB 0x01 → 128
        assert_eq!(
            parse_all(&[0xF2, 0x00, 0x01]),
            vec![MidiMessage::SongPosition(128)]
        );
    }
```

### Dependencies
None.

### Done when
- `cargo fmt --all`, then `cargo test -p synth-core midi:: 2>&1 | tail -3` shows **19 passed**.
- `cargo clippy -p synth-core --all-targets -- -D warnings 2>&1 | grep -c parser.rs` prints `0`.
- `grep -c unreachable crates/synth-core/src/midi/parser.rs` prints `0`.
- No other test assertions changed except K and L.
- PLAN.md: tick the `midi::parser` item of M1.2.
- `dev/check.sh --quick` will still fail because of `modulation/env.rs` until task 003 v2 is done. That's
  expected; say so in your report.

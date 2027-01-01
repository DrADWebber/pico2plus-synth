## Task 033: AirLift (nina-fw) SPI frames and reply parser  (PLAN M8.23, REQ NET-1)

### Goal
The first piece of the Wi-Fi driver that can be tested on the PC: in `synth-core` (no_std, no heap), the byte
frames that the Fruit Jam's ESP32-C6 understands. It runs Adafruit's **nina-fw** ("AirLift"), which takes commands
over SPI. This task writes **request frames** into a buffer and **parses reply frames** that arrive in pieces of any
size. The firmware's driver (later) does the SPI, the chip select and the BUSY handshake; task 033b adds the typed
commands (join, DNS, TCP, UDP) on top. **All the code is given below; your work is the tests**, and a script plants
25 small bugs in the given code that your tests must catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 033` in your copy of the tree.

### Read first
- PLAN.md M8.23 (the bullet "`firmware/src/drivers/airlift.rs`") and REQUIREMENTS.md NET-1.
- `crates/synth-core/src/net/mod.rs` (the module list you add one line to, and `Writer`, which the code uses).
- Nothing else. (The sources below were read by the task writer; you don't need the web.)

### Files
- Create: `crates/synth-core/src/net/airlift.rs` (the code below, then your tests at its end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/net/mod.rs`: add the line `pub mod airlift;` directly before the line `pub mod didl;`
  (leave every other line as it is).
- Your report: `docs/tasks/033-airlift-codec-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/033-airlift.tsv`.

### The protocol (from the sources; they are the judge)
Sources: nina-fw `main/CommandHandler.cpp` (`CommandHandlerClass::handle` and one handler per command) and
`main/sketch.ino.cpp` (the 4092-byte SPI buffers, `SPI_MAX_DMA_LEN` = 4096 − 4 in ESP-IDF's `spi_common.h`),
https://github.com/adafruit/nina-fw; CircuitPython's `adafruit_esp32spi.py` (`_send_command`,
`_wait_response_cmd`, `_wait_spi_char`), https://github.com/adafruit/Adafruit_CircuitPython_ESP32SPI.

**A request** (what we send):

| Bytes | What |
|---|---|
| 1 | `0xE0` (START_CMD) |
| 1 | the command number, bit 7 clear (e.g. `0x37` = get firmware version) |
| 1 | the number of parameters P (0..=255) |
| per parameter | its length (**1 byte**, or **2 bytes big-endian** for the "data" commands `0x44`, `0x45`, `0x46`), then its bytes |
| 1 | `0xEE` (END_CMD) |
| 0–3 | padding (we send `0x00`) so the whole frame is a multiple of 4 bytes; nina-fw never reads it |

The whole frame (padding included) must fit nina-fw's buffer: at most 4092 bytes.

**A reply** (what nina-fw sends back):

| Bytes | What |
|---|---|
| 0–10 | bytes before the start, skipped (CircuitPython tries 10 times for the START byte) |
| 1 | `0xE0`, or `0xEF` (ERR_CMD) when nina-fw has no handler for the command: the whole reply is then `EF 00 EE` |
| 1 | the command number **with bit 7 set** (`0x37` → `0xB7`) |
| 1 | the number of parameters |
| per parameter | its length (1 byte; 2 bytes big-endian only in the reply to `0x45`), then its bytes |
| 1 | `0xEE` |
| 0–3 | padding (`0x00`) to a multiple of 4 |

Examples (each is used in a test below): get firmware version `E0 37 00 EE`; its reply `E0 B7 01 06 '3' '.' '3' '.'
'0' 00 EE` (+ 1 byte of padding). Close socket 3 `E0 2E 01 01 03 EE 00 00`. A connect that failed is a reply with no
parameters: `E0 AD 00 EE`.

### Behaviour (what the given code does; your tests check it)
1. `write_request(buf, cmd, params, width)` writes the request frame and returns its length (a multiple of 4,
   padding `0x00` included); bytes of `buf` after that length are not touched. Bit 7 of `cmd` is cleared (`0xB7`
   writes `0x37`). `None` (nothing promised about `buf`) when: the frame with its padding doesn't fit in `buf`; it is
   longer than `MAX_FRAME` (4092); a parameter is longer than 255 bytes with `LenWidth::Byte` or 65535 with
   `LenWidth::Word`; there are more than 255 parameters.
2. `ReplyParser::new(cmd, width, data)` parses the reply to `cmd` (bit 7 of `cmd` is ignored: `0x21` and `0xA1` are
   the same). The parameters' bytes are stored one after another in the caller's buffer `data`.
3. `feed(input)`: `Ok(None)` = every byte used, the reply isn't complete yet; `Ok(Some(n))` = the reply's `0xEE` was
   byte `n − 1` of this `input` (what follows is padding and isn't read); a complete parser returns `Ok(Some(0))` to
   every later call. `Err(e)` = refused; every later call returns the same `Err(e)`.
4. Before `0xE0`: `0xEF` → `ErrCmd`; any other byte is skipped, at most `MAX_SKIP` (10) of them; the 11th → `NoStart`.
5. The byte after `0xE0` must be `cmd | 0x80`, else `WrongCommand(that byte)`. A count above `MAX_PARAMS` (64) →
   `TooManyParams(count)`. A parameter that doesn't fit in what is left of `data` → `TooLong` (checked when its
   length has been read; a parameter that fills `data` exactly is fine). The byte after the last parameter must be
   `0xEE`, else `NoEnd(that byte)`.
6. `count()` is the number of parameters read **completely** so far; `param(i)` is `Some(bytes)` for `i < count()`,
   `None` otherwise. An empty parameter is `Some(&[])`. `is_done()` is true once the `0xEE` has been read.
7. `parse(cmd, width, bytes, data)` feeds `bytes` once: the finished parser, its error, or `Truncated` when `bytes`
   end before the `0xEE`.

### The code (use it as given: `dev/mutations/033-airlift.tsv` finds its lines by their exact text)
Copy each block into its file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/net/airlift.rs` (then your `mod tests` after it)

```rust
//! The SPI command frames of Adafruit's nina-fw ("AirLift"), the firmware of the Fruit Jam's ESP32-C6 Wi-Fi
//! co-processor (PLAN M8.23, REQ NET-1). Pure bytes: the firmware's driver does the chip select and BUSY handshake
//! and moves the bytes; this writes request frames into a buffer and parses reply frames that arrive in pieces of
//! any size. No heap: a reply's parameters are kept in the caller's buffer.

use super::Writer;

/// First byte of every frame.
pub const START_CMD: u8 = 0xE0;
/// Last byte of every frame (before the padding).
pub const END_CMD: u8 = 0xEE;
/// What nina-fw sends instead of `START_CMD` when it has no handler for a command (`EF 00 EE`).
pub const ERR_CMD: u8 = 0xEF;
/// Set in the command byte of a reply.
pub const REPLY_FLAG: u8 = 0x80;
/// nina-fw's SPI buffer (`SPI_MAX_DMA_LEN`, 4096 − 4): no frame, padding included, may be longer.
pub const MAX_FRAME: usize = 4092;
/// The most parameters a reply may have (a network scan has one per network).
pub const MAX_PARAMS: usize = 64;
/// Bytes other than `START_CMD` skipped before a reply's start (as CircuitPython's `_wait_spi_char`).
pub const MAX_SKIP: u8 = 10;

/// How a parameter's length is sent: one byte, or two bytes big-endian (`SEND_DATA_TCP`, `GET_DATABUF_TCP`,
/// `INSERT_DATABUF` requests, and the `GET_DATABUF_TCP` reply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LenWidth {
    Byte,
    Word,
}

/// Writes the request frame for `cmd` with `params` into `buf`: `E0`, `cmd` (bit 7 cleared), the parameter count,
/// each parameter as its length (1 or 2 bytes, `width`) and its bytes, `EE`, then `00` bytes up to a multiple of 4.
/// Returns the frame's length, or `None` if it doesn't fit in `buf` or in `MAX_FRAME`, a parameter is too long for
/// its length field, or there are more than 255 parameters.
pub fn write_request(buf: &mut [u8], cmd: u8, params: &[&[u8]], width: LenWidth) -> Option<usize> {
    let count = u8::try_from(params.len()).ok()?;
    let mut w = Writer::new(buf);
    w.push(&[START_CMD, cmd & !REPLY_FLAG, count]);
    for p in params {
        match width {
            LenWidth::Byte => w.push(&[u8::try_from(p.len()).ok()?]),
            LenWidth::Word => w.push(&u16::try_from(p.len()).ok()?.to_be_bytes()),
        }
        w.push(p);
    }
    w.push(&[END_CMD]);
    let len = w.finish()?;
    let padded = len.next_multiple_of(4);
    if padded > MAX_FRAME {
        return None;
    }
    buf.get_mut(len..padded)?.fill(0);
    Some(padded)
}

/// Why a reply was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyError {
    /// nina-fw answered `ERR_CMD`: it has no such command.
    ErrCmd,
    /// More than `MAX_SKIP` bytes came before `START_CMD`.
    NoStart,
    /// The command byte (given) isn't the expected command with `REPLY_FLAG`.
    WrongCommand(u8),
    /// The reply announced more than `MAX_PARAMS` parameters (given).
    TooManyParams(u8),
    /// The parameters don't fit in the caller's buffer.
    TooLong,
    /// The byte after the last parameter (given) isn't `END_CMD`.
    NoEnd(u8),
    /// The bytes ended before `END_CMD` (only from `parse`).
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Command,
    Count,
    LenHigh,
    LenLow,
    Data,
    End,
    Done,
    Failed(ReplyError),
}

/// Parses one reply frame, fed in pieces of any size. The parameters' bytes go one after another into the
/// caller's `data` buffer.
pub struct ReplyParser<'d> {
    cmd: u8,
    width: LenWidth,
    data: &'d mut [u8],
    state: State,
    skipped: u8,
    count: u8,
    index: u8,
    left: usize,
    used: usize,
    ends: [usize; MAX_PARAMS],
}

impl<'d> ReplyParser<'d> {
    /// A parser for the reply to `cmd`, whose parameter lengths are `width`; parameters are kept in `data`.
    pub fn new(cmd: u8, width: LenWidth, data: &'d mut [u8]) -> Self {
        ReplyParser {
            cmd,
            width,
            data,
            state: State::Start,
            skipped: 0,
            count: 0,
            index: 0,
            left: 0,
            used: 0,
            ends: [0; MAX_PARAMS],
        }
    }

    /// Reads `input`. `Ok(None)`: all of it was used and the reply isn't complete yet. `Ok(Some(n))`: the reply
    /// ended (its `END_CMD`) after `n` bytes of `input`; the rest is padding (a complete parser returns
    /// `Ok(Some(0))`). `Err`: the reply is refused, and every later call returns the same error.
    pub fn feed(&mut self, input: &[u8]) -> Result<Option<usize>, ReplyError> {
        for (i, &b) in input.iter().enumerate() {
            match self.state {
                State::Done => return Ok(Some(i)),
                State::Failed(e) => return Err(e),
                _ => self.state = self.step(b),
            }
        }
        match self.state {
            State::Done => Ok(Some(input.len())),
            State::Failed(e) => Err(e),
            _ => Ok(None),
        }
    }

    fn step(&mut self, b: u8) -> State {
        match self.state {
            State::Start => match b {
                START_CMD => State::Command,
                ERR_CMD => State::Failed(ReplyError::ErrCmd),
                _ if self.skipped < MAX_SKIP => {
                    self.skipped += 1;
                    State::Start
                }
                _ => State::Failed(ReplyError::NoStart),
            },
            State::Command => {
                if b == self.cmd | REPLY_FLAG {
                    State::Count
                } else {
                    State::Failed(ReplyError::WrongCommand(b))
                }
            }
            State::Count => {
                if usize::from(b) > MAX_PARAMS {
                    return State::Failed(ReplyError::TooManyParams(b));
                }
                self.count = b;
                self.next_param()
            }
            State::LenHigh => {
                self.left = usize::from(b) << 8;
                State::LenLow
            }
            State::LenLow => {
                self.left |= usize::from(b);
                if self.left > self.data.len() - self.used {
                    return State::Failed(ReplyError::TooLong);
                }
                self.end_param_if_full()
            }
            State::Data => {
                if let Some(slot) = self.data.get_mut(self.used) {
                    *slot = b;
                }
                self.used += 1;
                self.left -= 1;
                self.end_param_if_full()
            }
            State::End => {
                if b == END_CMD {
                    State::Done
                } else {
                    State::Failed(ReplyError::NoEnd(b))
                }
            }
            State::Done | State::Failed(_) => self.state,
        }
    }

    /// After a length or a data byte: the next parameter (or the end) once the current one is complete.
    fn end_param_if_full(&mut self) -> State {
        if self.left > 0 {
            return State::Data;
        }
        if let Some(end) = self.ends.get_mut(usize::from(self.index)) {
            *end = self.used;
        }
        self.index += 1;
        self.next_param()
    }

    fn next_param(&self) -> State {
        if self.index == self.count {
            State::End
        } else if self.width == LenWidth::Word {
            State::LenHigh
        } else {
            State::LenLow
        }
    }

    /// The reply is complete (its `END_CMD` has been read).
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// The parameters read completely so far (all of them once `is_done`).
    pub fn count(&self) -> usize {
        usize::from(self.index)
    }

    /// Parameter `i` (from 0), once read completely; `None` otherwise.
    pub fn param(&self, i: usize) -> Option<&[u8]> {
        if i >= self.count() {
            return None;
        }
        let start = if i == 0 { 0 } else { *self.ends.get(i - 1)? };
        let end = *self.ends.get(i)?;
        self.data.get(start..end)
    }
}

/// Parses a whole reply to `cmd` from `bytes` (padding after `END_CMD` is ignored); parameters are kept in `data`.
/// `ReplyError::Truncated` if `bytes` end before `END_CMD`.
pub fn parse<'d>(cmd: u8, width: LenWidth, bytes: &[u8], data: &'d mut [u8]) -> Result<ReplyParser<'d>, ReplyError> {
    let mut p = ReplyParser::new(cmd, width, data);
    match p.feed(bytes)? {
        Some(_) => Ok(p),
        None => Err(ReplyError::Truncated),
    }
}
```

#### `crates/synth-core/src/net/mod.rs`
Before the line `pub mod didl;` add:

```rust
pub mod airlift;
```

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test as bytes, written out byte by byte as below; no files. Exact values everywhere
(these are bytes and counts). **Write the expected bytes as numbers (`0xE0`), never with the constants
(`START_CMD`)**: a test that uses the constant can't notice when the constant is wrong. Compare parameters as
`p.param(i)` against `Some(&[..][..])` or `Some(&b"..."[..])`, and errors as `parse(..).err()` against
`Some(ReplyError::...)`. Where an item says "returns `x`", assert it with `assert_eq!`.

**At the end of `airlift.rs`, `#[cfg(test)] mod tests`**: start with these helpers and the constant, as given:

```rust
    use super::*;

    use super::*;

    /// Writes a request into a 64-byte buffer filled with 0xAA; returns the buffer and the length.
    fn request(cmd: u8, params: &[&[u8]], width: LenWidth) -> ([u8; 64], Option<usize>) {
        let mut buf = [0xAA; 64];
        let n = write_request(&mut buf, cmd, params, width);
        (buf, n)
    }

    /// Feeds `parts` in order to a new parser for `cmd`; returns each call's result and the parser.
    fn feed_parts<'d>(
        cmd: u8,
        width: LenWidth,
        parts: &[&[u8]],
        data: &'d mut [u8],
    ) -> (Vec<Result<Option<usize>, ReplyError>>, ReplyParser<'d>) {
        let mut p = ReplyParser::new(cmd, width, data);
        let results = parts.iter().map(|part| p.feed(part)).collect();
        (results, p)
    }

    /// The reply to a scan (0x27): three SSIDs, the second empty, then padding. 20 bytes, `END_CMD` at index 16.
    const SCAN: [u8; 20] = [
        0xE0, 0xA7, 0x03, 0x04, b'h', b'o', b'm', b'e', 0x00, 0x06, b'c', b'a', b'f', b'e', b'!', b'!', 0xEE, 0x00,
        0x00, 0x00,
    ];
```

1. `requests_without_params`: `request(0x37, &[], LenWidth::Byte)` → `Some(4)` and `buf[..5] == [0xE0, 0x37, 0x00,
   0xEE, 0xAA]` (the byte after the frame is untouched). `request(0xB7, &[], Byte)` → `Some(4)`, `buf[..4] == [0xE0,
   0x37, 0x00, 0xEE]` (bit 7 cleared). `request(0x20, &[], Word)` → `Some(4)`, `[0xE0, 0x20, 0x00, 0xEE]`.
2. `requests_with_byte_lengths`: `request(0x11, &[b"net", b"secret12"], Byte)` → `Some(20)`, and `buf[..21]` is
   `E0 11 02 03 'n' 'e' 't' 08 's' 'e' 'c' 'r' 'e' 't' '1' '2' EE 00 00 00 AA` (write it as one array of 21 bytes,
   letters as `b'n'`). `request(0x2E, &[&[3]], Byte)` → `Some(8)`, `buf[..9] == [0xE0, 0x2E, 0x01, 0x01, 0x03, 0xEE,
   0x00, 0x00, 0xAA]`.
3. `requests_with_word_lengths`: `request(0x44, &[&[3], b"hello"], Word)` → `Some(16)`, `buf[..17]` is
   `E0 44 02 00 01 03 00 05 'h' 'e' 'l' 'l' 'o' EE 00 00 AA`. `request(0x45, &[&[3], &[0x00, 0x10]], Word)` →
   `Some(12)`, `buf[..13]` is `E0 45 02 00 01 03 00 02 00 10 EE 00 AA`. Then a 300-byte parameter: `long = [0x55;
   300]`, `big = [0xAA; 320]`, `write_request(&mut big, 0x46, &[&long], Word)` → `Some(308)`, `big[..6] == [0xE0,
   0x46, 0x01, 0x01, 0x2C, 0x55]` (300 = `01 2C`), `big[304..309] == [0x55, 0xEE, 0x00, 0x00, 0xAA]`.
4. `requests_are_padded_to_four_bytes`: `data = [7u8; 8]`. For each `(n, len)` in `[(0, 8), (1, 8), (2, 8), (3, 8),
   (4, 12), (7, 12), (8, 16)]`: `request(0x34, &[&data[..n]], Byte)` → `Some(len)`, `buf[4 + n] == 0xEE`, every byte
   of `buf[5 + n..len]` is `0x00`, `buf[len] == 0xAA`. For each `(n, len)` in `[(0, 8), (2, 8), (3, 12), (6, 12),
   (7, 16)]`: `request(0x34, &[&data[..n]], Word)` → `Some(len)`.
5. `requests_that_dont_fit`: `params: [&[u8]; 2] = [b"net", b"secret12"]` (a 20-byte frame), `buf = [0u8; 20]`:
   `write_request(&mut buf[..19], 0x11, &params, Byte)` → `None`; `&mut buf[..17]` → `None` (the frame fits, its
   padding doesn't); `&mut buf` → `Some(20)`; `write_request(&mut buf[..3], 0x37, &[], Byte)` → `None`. With `big =
   [0u8; 5000]` and `long = [1u8; 4087]`, writing command `0x34` into `&mut big` with one parameter:
   `&long[..255]` Byte → `Some(260)`; `&long[..256]` Byte → `None`; `&long[..256]` Word → `Some(264)`;
   `&long[..4086]` Word → `Some(4092)` (exactly `MAX_FRAME`); `&long` (4087) Word → `None`. Then `empty: [&[u8];
   256] = [&[]; 256]`: `&empty[..255]` (255 empty parameters) Byte → `Some(260)`; `&empty` (256) → `None`.
6. `a_reply_with_byte_lengths`: the reply to "IP address" (`0x21`): `bytes = [0xE0, 0xA1, 0x03, 0x04, 192, 168, 1,
   23, 0x04, 255, 255, 255, 0, 0x04, 192, 168, 1, 1, 0xEE, 0x00]`, `data = [0u8; 16]`. `feed_parts(0x21, Byte,
   &[&bytes], &mut data)` → results `[Ok(Some(19))]`; `is_done()`; `count() == 3`; params 0, 1, 2 are `[192, 168, 1,
   23]`, `[255, 255, 255, 0]`, `[192, 168, 1, 1]`; `param(3) == None`. Then (new `data`) `parse(0xA1, Byte, &bytes,
   &mut data).unwrap()` (the command given with bit 7 set) has `param(2) == Some(&[192, 168, 1, 1][..])`.
7. `replies_with_word_lengths_and_none`: each with a new `data`, through `parse(..).unwrap()`:
   - `[0xE0, 0xC5, 0x01, 0x00, 0x05, b'h', b'e', b'l', b'l', b'o', 0xEE, 0x00]` as `0x45`, Word, `data` of 8 →
     `count() == 1`, `param(0) == Some(&b"hello"[..])`;
   - `[0xE0, 0xC5, 0x01, 0x00, 0x00, 0xEE]` as `0x45`, Word, `data` of 8 → `count() == 1`, `param(0) == Some(&b""[..])`;
   - `[0xE0, 0xC5, 0x01, 0x01, 0x04]` followed by the 260 bytes `0, 1, 2, …` (`(0..260).map(|i| i as u8)`, so they
     wrap after 255) and `0xEE`, as `0x45`, Word, `data` of 300 → `param(0)` has length 260 and its byte 259 is `3`;
   - `[0xE0, 0xAD, 0x00, 0xEE]` as `0x2D`, Byte, `data` of 8 → `is_done()`, `count() == 0`, `param(0) == None`.
8. `every_split_gives_the_same_reply`: for every `k` in `0..=20`, a new `data = [0u8; 16]` and
   `feed_parts(0x27, Byte, &[&SCAN[..k], &SCAN[k..]], &mut data)`: for `k <= 16` the results are `[Ok(None),
   Ok(Some(17 - k))]`, for `k > 16` they are `[Ok(Some(17)), Ok(Some(0))]`; and always `count() == 3`, params
   `b"home"`, `b""`, `b"cafe!!"`. Then one new parser fed `SCAN.chunks(1)` one byte per call (a `for` over
   `.enumerate()`): byte `i` returns `Ok(None)` for `i < 16`, `Ok(Some(1))` for `i == 16`, `Ok(Some(0))` after;
   at the end `param(2) == Some(&b"cafe!!"[..])`.
9. `params_appear_when_complete`: one parser for `0x27`, Byte, `data` of 16: `feed(&SCAN[..7])` → `Ok(None)`, then
   `(count(), param(0)) == (0, None)`; `feed(&SCAN[7..8])` → `Ok(None)`, `(1, Some(b"home"))`; `feed(&SCAN[8..16])` →
   `Ok(None)`, `(count(), param(2)) == (3, Some(b"cafe!!"))`, and `!is_done()`. Then for every `k` in `0..17` (new
   `data` each): `parse(0x27, Byte, &SCAN[..k], &mut data).err() == Some(ReplyError::Truncated)`.
10. `leading_bytes_are_skipped`: `bytes` = ten `0xFF` then `[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE]` (16 bytes; the reply
    to "status", `0x20`). `parse(0x20, Byte, &bytes, ..)` gives `param(0) == Some(&[3][..])`. `feed_parts(0x20, Byte,
    &[&bytes[..4], &bytes[4..]], ..)` → `[Ok(None), Ok(Some(12))]`. Then insert one more byte `0x00` at the front
    (eleven bytes before `0xE0`): `parse` → `NoStart`.
11. `refused_replies`: for each `(bytes, err)` below, a new `data = [0u8; 8]` and `feed_parts(0x21, Byte, &[bytes,
    &[0xE0, 0xA1, 0x00, 0xEE]], &mut data)` returns `[Err(err), Err(err)]` (the error stays, even when a good reply
    follows):

    | bytes | err |
    |---|---|
    | `[0xEF, 0x00, 0xEE, 0x00]` | `ErrCmd` |
    | `[0xFF, 0xFF, 0xEF, 0x00, 0xEE]` | `ErrCmd` |
    | `[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE]` | `WrongCommand(0xA0)` (the reply to another command) |
    | `[0xE0, 0x21, 0x00, 0xEE]` | `WrongCommand(0x21)` (bit 7 missing) |
    | `[0xE0, 0xA1, 0x01, 0x01, 0x03, 0x00]` | `NoEnd(0x00)` |
    | `[0xE0, 0xA1, 0x00, 0xEF]` | `NoEnd(0xEF)` |
12. `too_many_params_or_bytes`: `[0xE0, 0xA7, 64]`, then for `i` in `0..64u8` the two bytes `[0x01, i]`, then `0xEE`:
    `parse(0x27, Byte, .., data of 64)` → `count() == 64`, `param(63) == Some(&[63][..])`. `[0xE0, 0xA7, 65]` →
    `TooManyParams(65)`. With `two = [0xE0, 0xAB, 0x02, 0x02, b'a', b'b', 0x02, b'c', b'd', 0xEE]` and `three =
    [0xE0, 0xAB, 0x02, 0x02, b'a', b'b', 0x03, b'c', b'd', b'e', 0xEE]` as `0x2B`, Byte, and `data = [0u8; 5]`:
    `two` into `&mut data[..4]` is `Ok` (fills it exactly); `three` into `&mut data[..4]` → `TooLong`; `three` into
    `&mut data` (5) → `param(1) == Some(&b"cde"[..])`. Last: `[0xE0, 0xC5, 0x01, 0x01, 0x00]` as `0x45`, Word, `data`
    of 255 → `TooLong` (a 256-byte parameter, refused as soon as its length is read).

### How you are checked
`dev/mutations/033-airlift.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`net::airlift` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it
as often as you like: `dev/mutate.sh dev/mutations/033-airlift.tsv 2>&1 | tail -29`. A line `SURVIVED` names a bug
your tests miss: read that line of the `.tsv` (the text before and after), find which numbered test above should
notice it, and compare your test with the list (a value or an input is probably missing, or you used a constant
instead of the number). If a test fails on the given code, your expected value or input differs from the list above:
re-read the item. Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
The typed commands (task 033b), SPI, chip select, BUSY/ready waits, timeouts, the reset sequence, the `Net` trait,
the firmware. Don't tick anything in PLAN.md: M8.23's driver bullet also wants the firmware side.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 033` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/net/mod.rs crates/synth-core/src/net/airlift.rs
new-tests: 12
tests: requests_without_params requests_with_byte_lengths requests_with_word_lengths requests_are_padded_to_four_bytes requests_that_dont_fit a_reply_with_byte_lengths replies_with_word_lengths_and_none every_split_gives_the_same_reply params_appear_when_complete leading_bytes_are_skipped refused_replies too_many_params_or_bytes
expect: cargo test -q -p synth-core --lib net::airlift 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 12 passed; 0 failed
expect: dev/mutate.sh dev/mutations/033-airlift.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

## Task 023: ICY metadata in internet radio streams  (PLAN M8.23, REQ NET-1)

### Goal
The next piece of internet radio that can be tested on the PC: in `synth-core` (no_std, no heap), a **streaming**
demuxer for SHOUTcast/Icecast "ICY" metadata. Task 021's HTTP parser hands over the response body and
`Head::icy_metaint`; this splits that body into the MP3 audio bytes (for the MP3 player) and the station's
`StreamTitle` (for the screen and Morse), coping with the bytes arriving in pieces of any size. **All the code is
given below; your work is the tests**, and a script plants 24 small bugs in the given code that your tests must
catch.

### Before you start (the person handing over does this)
`dev/task-start.sh 023` in your copy of the tree.

### Read first
- PLAN.md M8.23 (the bullet "Internet radio") and REQUIREMENTS.md NET-1.
- `crates/synth-core/src/net/mod.rs` (the module list you add one line to) and, in `net/http.rs`, `Head` and the
  test helper `run` (the same style of streaming parser and test).
- Nothing else.

### Files
- Create: `crates/synth-core/src/net/icy.rs` (the code below, then your tests at its end in `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/net/mod.rs`: add the line `pub mod icy;` directly after the line `pub mod http;`
  (leave every other line as it is; other `pub mod` lines may be there).
- Your report: `docs/tasks/023-icy-metadata-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/023-icy.tsv`.

### The stream (what the server sends after the response head)
The client asked with `Icy-MetaData: 1` (021's `write_get(.., icy: true)`); the head said `icy-metaint: N`.

| Bytes | What |
|---|---|
| N | audio (MP3) |
| 1 | length byte L (0..=255) |
| L × 16 | metadata: text such as `StreamTitle='Artist - Song';StreamUrl='http://…';`, padded with NUL (0x00) bytes to L × 16; nothing at all when L = 0 |
| N | audio |
| 1 | length byte |
| … | and so on, until the connection closes (it may close in the middle of any part) |

Without `icy-metaint` (or with 0) every byte is audio.

### Behaviour (what the given code does; your tests check it)
1. `IcyDemux::new(metaint)` takes `Head::icy_metaint`. `None` or `Some(0)`: **pass-through**, `feed` copies
   `min(input, out)` bytes and never reads a title.
2. `feed(input, out)` returns `Progress { consumed, written, title_changed }`. Audio bytes go to the start of `out`;
   length bytes and metadata are consumed and never written. It stops when the input is used up, or when the next
   byte is audio and `out` is full; **metadata is consumed even when `out` is full** (so with an empty `out` at a
   length byte, it reads the whole block and then stops). With an empty `out` at an audio byte it consumes nothing.
3. A length byte of 0 is an empty block: nothing to read, the next N bytes are audio again.
4. A block of L × 16 bytes: its first `META_KEEP` (512) bytes are kept and read when the block's last byte has been
   consumed; the rest of a longer block (L × 16 can be 4080) is consumed and dropped.
5. **The title** (`parse_title`, also public): the block ends at its first NUL. The title starts after the exact,
   case-sensitive text `StreamTitle='` (anywhere in the block, `StreamUrl` may come first) and ends at the **first
   `';`** after it, because titles contain quotes (`'Guns N' Roses - Don't Cry'`, which servers send unescaped). With
   no `';`: at the block's end, less one final `'` if there is one. No `StreamTitle='` at all: `None`, and the
   demuxer's title stays as it was.
6. Characters: valid UTF-8 is kept as it is; **anything else is read as Latin-1** (each byte is the character
   U+0000..=U+00FF; old SHOUTcast servers send ISO-8859-1). Control characters (below U+0020, and U+007F) become
   spaces. The title holds at most `TITLE_MAX` (128) bytes of UTF-8: characters are added in order and the first one
   that doesn't fit, and everything after it, is dropped (so a cut never splits a character).
7. `title_changed` is true when a block that ended in this call had a `StreamTitle` different from the title before
   it (a block with the same title, an empty block or a block without `StreamTitle` don't change it; `''` after a
   title is a change, to empty). It is one flag per call: a call that reads two titles reports `true` once, and
   `title()` is then the second.
8. `title()` is `""` until a title has been read.

### The code (use it as given: `dev/mutations/023-icy.tsv` finds its lines by their exact text)
Copy each block into its file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/net/icy.rs` (then your `mod tests` after it)

```rust
//! ICY metadata of internet radio streams (SHOUTcast/Icecast, PLAN M8.23, REQ NET-1). A client that sends
//! `Icy-MetaData: 1` gets `icy-metaint: N` in the response head; the body is then N audio bytes, one length byte L,
//! L × 16 metadata bytes, N audio bytes, and so on. `IcyDemux` takes the body in pieces of any size, passes the audio
//! bytes on and keeps the latest `StreamTitle`. No heap: one metadata block is kept in a fixed buffer.

use heapless::String;

/// The longest title kept, in bytes of UTF-8.
pub const TITLE_MAX: usize = 128;
/// The bytes of one metadata block kept for reading its title; the rest of a longer block is skipped.
pub const META_KEEP: usize = 512;
/// What starts the title in a metadata block.
const TITLE_KEY: &[u8] = b"StreamTitle='";

/// What one `feed` call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Input bytes used; the rest is for the next call.
    pub consumed: usize,
    /// Audio bytes written to the start of `out`.
    pub written: usize,
    /// A metadata block ended in this call with a `StreamTitle` different from the title before it.
    pub title_changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// `left` audio bytes before the next length byte.
    Audio,
    /// The length byte.
    Length,
    /// `left` metadata bytes of the current block.
    Meta,
}

/// Splits an ICY stream into audio and titles.
pub struct IcyDemux {
    metaint: u32,
    state: State,
    left: u32,
    meta: [u8; META_KEEP],
    meta_len: usize,
    title: String<TITLE_MAX>,
}

impl IcyDemux {
    /// `metaint` is the response's `Head::icy_metaint`: `None` or `Some(0)` means the stream has no metadata and
    /// every byte is audio.
    pub fn new(metaint: Option<u32>) -> Self {
        let metaint = metaint.unwrap_or(0);
        IcyDemux {
            metaint,
            state: State::Audio,
            left: metaint,
            meta: [0; META_KEEP],
            meta_len: 0,
            title: String::new(),
        }
    }

    /// The latest title (empty until a block with a `StreamTitle` has been read).
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Copies the audio bytes of `input` into `out` and reads the metadata blocks between them. Stops when the input
    /// is used up, or when the next byte is audio and `out` is full. Metadata is consumed even when `out` is full.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Progress {
        let mut title_changed = false;
        if self.metaint == 0 {
            let n = input.len().min(out.len());
            out[..n].copy_from_slice(&input[..n]);
            return Progress {
                consumed: n,
                written: n,
                title_changed,
            };
        }
        let (mut i, mut w) = (0, 0);
        while i < input.len() {
            match self.state {
                State::Audio => {
                    if w == out.len() {
                        break;
                    }
                    let n = (self.left as usize).min(input.len() - i).min(out.len() - w);
                    out[w..w + n].copy_from_slice(&input[i..i + n]);
                    i += n;
                    w += n;
                    self.left -= n as u32;
                    if self.left == 0 {
                        self.state = State::Length;
                    }
                }
                State::Length => {
                    let blocks = u32::from(input[i]);
                    i += 1;
                    if blocks == 0 {
                        self.left = self.metaint;
                        self.state = State::Audio;
                    } else {
                        self.left = blocks * 16;
                        self.meta_len = 0;
                        self.state = State::Meta;
                    }
                }
                State::Meta => {
                    let n = (self.left as usize).min(input.len() - i);
                    let keep = n.min(META_KEEP - self.meta_len);
                    self.meta[self.meta_len..self.meta_len + keep].copy_from_slice(&input[i..i + keep]);
                    self.meta_len += keep;
                    i += n;
                    self.left -= n as u32;
                    if self.left == 0 {
                        if let Some(t) = parse_title(&self.meta[..self.meta_len])
                            && t != self.title
                        {
                            self.title = t;
                            title_changed = true;
                        }
                        self.left = self.metaint;
                        self.state = State::Audio;
                    }
                }
            }
        }
        Progress {
            consumed: i,
            written: w,
            title_changed,
        }
    }
}

/// The `StreamTitle` of one metadata block, or `None` if it has none. The block ends at its first NUL (the
/// padding). The title starts after `StreamTitle='` and ends at the first `';` after that (titles contain quotes:
/// `'Guns N' Roses - Don't Cry'`); without a `';`, at the block's end, less one final `'`. Valid UTF-8 is kept as it
/// is; anything else is read as Latin-1 (ISO-8859-1, what old SHOUTcast servers send). Control characters (below
/// 0x20, and 0x7F) become spaces. Longer than `TITLE_MAX` bytes: cut before the first character that doesn't fit.
pub fn parse_title(block: &[u8]) -> Option<String<TITLE_MAX>> {
    let text = block.split(|&b| b == 0).next().unwrap_or(block);
    let start = find(text, TITLE_KEY)? + TITLE_KEY.len();
    let rest = &text[start..];
    let value = match find(rest, b"';") {
        Some(end) => &rest[..end],
        None => rest.strip_suffix(b"'").unwrap_or(rest),
    };
    let mut title = String::new();
    match core::str::from_utf8(value) {
        Ok(s) => push_chars(&mut title, s.chars()),
        Err(_) => push_chars(&mut title, value.iter().map(|&b| char::from(b))),
    }
    Some(title)
}

fn push_chars(title: &mut String<TITLE_MAX>, chars: impl Iterator<Item = char>) {
    for c in chars {
        let c = if c < ' ' || c == '\u{7F}' { ' ' } else { c };
        if title.push(c).is_err() {
            break;
        }
    }
}

/// Where `needle` first occurs in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
```

#### `crates/synth-core/src/net/mod.rs`
After the line `pub mod http;` add:

```rust
pub mod icy;
```

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Build every input in the test as a byte string (`b"..."`) or with the helpers; no files. Exact values
everywhere: these are bytes and counts, not measurements. Compare titles as `parse_title(..).as_deref()` against
`Some("...")` / `None`, and the demuxer's as `d.title()` against `"..."`.

**At the end of `icy.rs`, `#[cfg(test)] mod tests`**: start with these helpers and constants, as given:

```rust
    use super::*;

    /// Feeds `parts` in order through an `out` buffer of `out_len` bytes. Returns the audio, the input bytes
    /// consumed in total, and how many calls reported `title_changed`.
    fn run(d: &mut IcyDemux, parts: &[&[u8]], out_len: usize) -> (Vec<u8>, usize, usize) {
        let (mut audio, mut used, mut changes) = (Vec::new(), 0, 0);
        let mut out = vec![0u8; out_len];
        for part in parts {
            let mut rest: &[u8] = part;
            for _ in 0..10_000 {
                if rest.is_empty() {
                    break;
                }
                let p = d.feed(rest, &mut out);
                audio.extend_from_slice(&out[..p.written]);
                used += p.consumed;
                changes += usize::from(p.title_changed);
                rest = &rest[p.consumed..];
            }
        }
        (audio, used, changes)
    }

    /// The length byte, then `text` padded with NULs to whole 16-byte blocks.
    fn block(text: &[u8]) -> Vec<u8> {
        let n = text.len().div_ceil(16);
        let mut v = vec![n as u8];
        v.extend_from_slice(text);
        v.resize(1 + 16 * n, 0);
        v
    }

    /// `icy-metaint: 16`: 16 audio bytes, a 2-block title, 16 audio bytes, an empty block, 16 audio bytes, a
    /// 1-block title, 5 audio bytes (the stream stops in the middle of an interval). 104 bytes.
    fn stream() -> Vec<u8> {
        [
            &b"0123456789abcdef"[..],
            &block(b"StreamTitle='One';"),
            b"ghijklmnopqrstuv",
            &[0],
            b"wxyzABCDEFGHIJKL",
            &block(b"StreamTitle='2';"),
            b"MNOPQ",
        ]
        .concat()
    }

    const AUDIO: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

    /// `StreamTitle='` + `middle` + `';`.
    fn titled(middle: &[u8]) -> Vec<u8> {
        [TITLE_KEY, middle, b"';"].concat()
    }
```

1. `no_metaint_passes_every_byte`: for `metaint` in `[None, Some(0)]`: a new demuxer, `feed(b"abcdef", &mut out)` with
   `out` of 4 bytes → `Progress { consumed: 4, written: 4, title_changed: false }`, `out == *b"abcd"`. Then with the
   same demuxer, `bytes = [0, 1]` followed by `titled(b"x")`: `run(&mut d, &[&bytes], 64)` → `(bytes, bytes.len(), 0)`
   (every byte is audio, even ones that look like a length or a title), and `d.title() == ""`.
2. `audio_and_metadata_are_separated`: `stream().len() == 104`. A new demuxer with `Some(16)`: `title()` is `""`;
   `run(&mut d, &[&stream()], 64)` → `(AUDIO, 104, 1)` (one call read both titles, so **one** change), title `"2"`.
3. `every_split_gives_the_same_audio_and_title`: for every `k` in `0..=104` and every `out_len` in `[1, 5, 64]`, a new
   demuxer (`Some(16)`) and `run(&mut d, &[&s[..k], &s[k..]], out_len)`: audio `AUDIO`, consumed 104, title `"2"`
   (don't assert the change count here: it depends on where the split is). Then the stream one byte per part
   (`s.chunks(1)`) with `out_len` 1: `(AUDIO, 104, 2)` (each block ends in its own call), title `"2"`.
4. `an_empty_block_changes_nothing`: `Some(4)`, `run` of `b"abcd\0efgh\0ij"` with 64 → `(b"abcdefghij", 12, 0)`,
   title `""`.
5. `the_title_is_read_from_the_block`: `parse_title` of
   `b"StreamTitle='Artist - Song';StreamUrl='http://x/';"` → `Some("Artist - Song")`;
   `b"StreamUrl='http://x/';StreamTitle='B';"` → `Some("B")`; `b"StreamTitle='';"` → `Some("")`;
   `b"StreamUrl='http://x/';"` → `None`; `b""` → `None`; `b"streamtitle='x';"` → `None`.
6. `quotes_inside_the_title`: `b"StreamTitle='Guns N' Roses - Don't Cry';StreamUrl='';"` →
   `Some("Guns N' Roses - Don't Cry")`; `b"StreamTitle='It's';"` → `Some("It's")`; `b"StreamTitle='Two'';"` →
   `Some("Two'")`.
7. `a_title_without_its_semicolon`: `b"StreamTitle='No end'"` → `Some("No end")`; `b"StreamTitle='No end'\0\0\0\0"` →
   `Some("No end")`; `b"StreamTitle='Open"` → `Some("Open")`; `b"StreamTitle='a'\0b';"` → `Some("a")` (the block ends
   at the NUL).
8. `latin1_and_control_bytes`: `b"StreamTitle='Caf\xE9';"` → `Some("Caf\u{E9}")` (Latin-1);
   `b"StreamTitle='Caf\xC3\xA9';"` → `Some("Caf\u{E9}")` (UTF-8); `b"StreamTitle='a\tb\r\nc\x7Fd~';"` →
   `Some("a b  c d~")` (tab, CR, LF and DEL become spaces; `~` stays).
9. `long_titles_are_cut_at_a_character`: with `x127 = [b'x'; 127]`, each of these through `parse_title(..).unwrap()`
   gives a title of only `x`s, of the given length in bytes: `titled(&[b'x'; 128])` → 128; `titled(&[b'x'; 129])` →
   128; `titled(x127 followed by "\u{E9}a".as_bytes())` → 127 (é is 2 bytes in UTF-8 and doesn't fit; the `a` after
   it isn't added either); `titled(x127 followed by b"\xE9")` → 127 (Latin-1 é, also 2 bytes once in UTF-8).
10. `title_changed_only_when_it_changes`: `Some(2)`, `out` of 8 bytes, one `feed` per piece, in this order; each
    returns `Progress { consumed: piece.len(), written: 2, title_changed: <changed> }` and then `title()` is <title>:

    | piece | changed | title |
    |---|---|---|
    | `b"ab"` + `block(b"StreamTitle='A';")` | true | `"A"` |
    | `b"cd"` + `block(b"StreamTitle='A';")` | false | `"A"` |
    | `b"ef"` + `block(b"StreamTitle='B';")` | true | `"B"` |
    | `b"gh"` + `block(b"StreamUrl='http://x/';")` | false | `"B"` |
    | `b"ij"` + `block(b"StreamTitle='';")` | true | `""` |
    | `b"kl"` | false | `""` |
11. `long_blocks_are_skipped_past_what_is_kept`: `text` = `b"StreamTitle='Long';"` followed by `b'z'` up to 4080
    bytes (255 × 16, no NUL); stream `b"ab"`, the byte 255, `text`, `b"cd"`; `Some(2)`, `run` with 64 →
    `(b"abcd", its length, 1)`, title `"Long"`. Then 520 × `b'p'` followed by `b"StreamTitle='Late';"` as one
    `block(..)` between `b"ab"` and `b"cd"`: → `(b"abcd", its length, 0)`, title `""` (the title starts after byte
    512, so it isn't kept).
12. `a_full_out_stops_the_audio`: `s` = `b"abcd"` + `block(b"StreamTitle='T';")` + `b"efgh"` (25 bytes), `Some(4)`,
    `out` of 8 bytes. In order: `feed(&s, &mut out[..0])` → `{ consumed: 0, written: 0, title_changed: false }`;
    `feed(&s, &mut out[..2])` → `{ 2, 2, false }`, `out[..2] == *b"ab"`; `feed(&s[2..], &mut out[..2])` →
    `{ 19, 2, true }` (`cd`, then the whole block although `out` is full), `out[..2] == *b"cd"`, title `"T"`;
    `feed(&s[21..], &mut out)` → `{ 4, 4, false }`, `out[..4] == *b"efgh"`.

### How you are checked
`dev/mutations/023-icy.tsv` lists 24 small bugs in the given code. `dev/mutate.sh` puts each one in, runs the
`net::icy` tests, and puts the code back. With the tests above written correctly, **every one is killed**. Run it as
often as you like: `dev/mutate.sh dev/mutations/023-icy.tsv 2>&1 | tail -28`. A line `SURVIVED` names a bug your
tests miss: read that line of the `.tsv` (the text before and after), find which numbered test above should notice
it, and compare your test with the list (a value or an input is probably missing). If a test fails on the given code,
your expected value or input differs from the list above: re-read the item. Three attempts, then stop and report
(AGENTS.md "How to work", 4).

### Dependencies
None (`heapless` is already a dependency of synth-core).

### Not part of this
Sockets, the HTTP request (021 has it), feeding the MP3 player, showing the title, `StreamUrl`, HTML entities or other
escapes in titles, the station list in `/synth.json`, Icecast's in-band Ogg metadata. Don't tick anything in PLAN.md:
M8.23's radio bullet also wants the streaming and the menu source.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 023` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/net/mod.rs crates/synth-core/src/net/icy.rs
new-tests: 12
tests: no_metaint_passes_every_byte audio_and_metadata_are_separated every_split_gives_the_same_audio_and_title an_empty_block_changes_nothing the_title_is_read_from_the_block quotes_inside_the_title a_title_without_its_semicolon latin1_and_control_bytes long_titles_are_cut_at_a_character title_changed_only_when_it_changes long_blocks_are_skipped_past_what_is_kept a_full_out_stops_the_audio
expect: cargo test -q -p synth-core --lib net::icy 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 12 passed; 0 failed
expect: dev/mutate.sh dev/mutations/023-icy.tsv 2>&1 | tail -1 => == mutations: 24 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

## Task: Fix bugs in Patch/Multi, and make parameter lookup fast  (PLAN M1.1)

### Goal
A review of tasks 004/005 found five bugs in `patch.rs`/`multi.rs`, and found that `params::scope_index()`
scans the whole table on every call (too slow: voices will call `get` dozens of times per block). Fix them
exactly as described here. Every change has been tried on a copy of the code: with all of them the tests pass,
and the 7 new behaviour tests fail on the current code.

Do this after task 002b. It doesn't depend on task 003.

### The bugs (so you know why each edit matters)
1. **A part's channel can come back wrong after save/load.** `Multi::to_bytes` only saves part values that
   differ from the *table* default (channel 1), but `from_bytes` starts from each part's *own* default (part i
   is on channel i + 1). So part 4 set to channel 1 is not saved and comes back as channel 4.
2. **Renaming to a shorter name leaves the end of the old name:** "Warm Pad Long" → "Bass" gives "Bass Pad Long".
   Also, "café" gives "caf??" (one `?` per UTF-8 byte); it should be "caf?" (one per character).
3. **`to_bytes` with an empty buffer panics** (`buf[1..]` on an empty slice) instead of returning
   `Err(WireError::BufferTooSmall)`. Both `Patch` and `Multi`.
4. **`Part::channel()` returns 1–16.** Task 005 says 0–15 (MIDI channel numbers), `None` when off. The MIDI
   router (task 008) relies on 0–15.
5. **Four `.expect()` calls** in non-test code: panics, which AGENTS.md rule 5 forbids in `synth-core`.
6. **`scope_index()` is a linear scan.** The table is sorted by id and each scope's rows are contiguous, so the
   index is "position found by binary search − position of the scope's first row".

### Read first
- AGENTS.md "How to work"
- The functions named below in `crates/synth-core/src/params.rs`, `patch.rs`, `multi.rs`

### Files
- Change: `crates/synth-core/src/params.rs`, `crates/synth-core/src/patch.rs`, `crates/synth-core/src/multi.rs`
- Don't touch: anything else.

### Edits in params.rs
**A.** Delete the two unused imports and their `#[allow(unused_imports)]` lines (`use libm::logf;`,
`use libm::powf;`). Keep `use libm::roundf;`.

**B.** The file's second doc line says rows are added at the end of `PARAMS`. That is wrong (rows must stay
sorted by id). Replace it with:
```rust
//! Rows must stay **sorted by id** (`def()` and `scope_index()` use binary search). Add a new row after the last
//! row of its id range, not at the end of the table.
```

**C.** Replace the whole body of `pub fn scope_index(id: ParamId) -> Option<(Scope, usize)>` so the function is:
```rust
pub fn scope_index(id: ParamId) -> Option<(Scope, usize)> {
    let i = PARAMS.binary_search_by(|p| p.id.cmp(&id)).ok()?;
    let scope = PARAMS.get(i)?.scope;
    Some((scope, i - scope_start(scope)))
}
```
and add this function right after it:
```rust
/// Index in `PARAMS` of a scope's first row. The table is sorted by id and the id ranges put the scopes in the
/// order Patch, Part, Fx, Master, so each scope's rows are contiguous (tested by `scopes_are_contiguous_in_order`).
const fn scope_start(scope: Scope) -> usize {
    match scope {
        Scope::Patch => 0,
        Scope::Part => NUM_PATCH_PARAMS,
        Scope::Fx => NUM_PATCH_PARAMS + NUM_PART_PARAMS,
        Scope::Master => NUM_PATCH_PARAMS + NUM_PART_PARAMS + NUM_FX_PARAMS,
    }
}
```

### Edits in patch.rs
**D.** In `Patch::set`, replace
```rust
                let def = params::def(id).expect("scope_index and def must agree");
```
with
```rust
                let Some(def) = params::def(id) else {
                    return false;
                };
```

**E.** Replace the whole of `set_name` with:
```rust
    pub fn set_name(&mut self, n: &str) {
        self.name = [0u8; 16];
        // At most 15 characters, so the name always ends with a 0. One `?` per non-ASCII character.
        for (dst, c) in self.name.iter_mut().take(15).zip(n.chars()) {
            *dst = if c.is_ascii_graphic() || c == ' ' { c as u8 } else { b'?' };
        }
    }
```

**F.** In `to_bytes`, replace
```rust
        let used = postcard::to_slice(&wire, &mut buf[1..]).map_err(|_| WireError::BufferTooSmall)?;
        let wire_len = used.len();
        buf[0] = PATCH_VERSION;
```
with
```rust
        let (version, rest) = buf.split_first_mut().ok_or(WireError::BufferTooSmall)?;
        let wire_len = postcard::to_slice(&wire, rest).map_err(|_| WireError::BufferTooSmall)?.len();
        *version = PATCH_VERSION;
```

### Edits in multi.rs
**G.** In `Part::set` and in `Multi::set` (twice: the Master arm and the Fx arm), replace each
```rust
                let def = params::def(id).expect("scope_index and def must agree");
```
with
```rust
                let Some(def) = params::def(id) else {
                    return false;
                };
```

**H.** Replace the whole of `Part::channel` with:
```rust
    pub fn channel(&self) -> Option<u8> {
        // part.channel is 1–16, or 0 for "off"; MIDI channels are 0–15.
        let ch = self.get(params::ids::PART_CHANNEL) as u8;
        ch.checked_sub(1)
    }
```

**I.** In `Multi::to_bytes`, replace the loop that collects one part's values:
```rust
            let mut vals = heapless::Vec::new();
            let mut pidx = 0usize;
            for p in params::PARAMS.iter() {
                if p.scope != params::Scope::Part {
                    continue;
                }
                if part.values[pidx] != p.default {
                    vals.push((p.id.0, part.values[pidx]))
                        .map_err(|_| WireError::BufferTooSmall)?;
                }
                pidx += 1;
            }
```
with
```rust
            // Compare with this part's own defaults: they differ between parts (part i is on channel i + 1),
            // and `from_bytes` starts from `Part::new(i)`.
            let defaults = Part::new(i);
            let mut vals = heapless::Vec::new();
            for (p, (&v, &d)) in params::part_param_defs().iter().zip(part.values.iter().zip(defaults.values.iter())) {
                if v != d {
                    vals.push((p.id.0, v)).map_err(|_| WireError::BufferTooSmall)?;
                }
            }
```
(The old text may be formatted slightly differently; it's the loop just after
`for (i, part) in self.parts.iter().enumerate() {`.)

**J.** At the end of `Multi::to_bytes`, the same change as F, with `MULTI_VERSION`:
```rust
        let (version, rest) = buf.split_first_mut().ok_or(WireError::BufferTooSmall)?;
        let wire_len = postcard::to_slice(&wire, rest).map_err(|_| WireError::BufferTooSmall)?.len();
        *version = MULTI_VERSION;
```

### Changes to two existing tests (they encoded bugs 2 and 4)
**K.** `patch.rs`, `name_round_trip_and_truncation`: replace
`assert_eq!(p2.name(), "caf??");` with `assert_eq!(p2.name(), "caf?"); // one `?` per non-ASCII character`.

**L.** `multi.rs`, `new_multi_defaults`: replace
`assert_eq!(part.channel(), Some((i + 1) as u8));` with
`assert_eq!(part.channel(), Some(i as u8)); // part i listens on MIDI channel i (0-based)`.

### Tests to add (unchanged, at the end of each file's test module)
In `params.rs`:
```rust
    // REQ: PAT-1
    #[test]
    fn scopes_are_contiguous_in_order() {
        // scope_index() relies on this: all Patch rows, then Part, then Fx, then Master.
        let rank = |s: Scope| match s {
            Scope::Patch => 0,
            Scope::Part => 1,
            Scope::Fx => 2,
            Scope::Master => 3,
        };
        for w in PARAMS.windows(2) {
            assert!(rank(w[0].scope) <= rank(w[1].scope), "{} comes before {}", w[0].key, w[1].key);
        }
    }

    // REQ: PAT-1
    #[test]
    fn scope_index_matches_table_position() {
        // The dense index is the number of earlier rows with the same scope.
        for (pos, p) in PARAMS.iter().enumerate() {
            let earlier = PARAMS[..pos].iter().filter(|q| q.scope == p.scope).count();
            assert_eq!(scope_index(p.id), Some((p.scope, earlier)), "{}", p.key);
        }
        assert_eq!(scope_index(ParamId(9999)), None);
        assert_eq!(scope_index(ParamId(7)), None);
    }
```
In `patch.rs`:
```rust
    // REQ: PAT-1
    #[test]
    fn rename_to_a_shorter_name_clears_the_rest() {
        let mut p = Patch::new();
        p.set_name("Warm Pad Long");
        p.set_name("Bass");
        assert_eq!(p.name(), "Bass");
        assert_eq!(&p.name[4..], &[0u8; 12]);
    }

    // REQ: PAT-1
    #[test]
    fn to_bytes_with_an_empty_buffer_is_an_error() {
        assert_eq!(Patch::new().to_bytes(&mut []), Err(WireError::BufferTooSmall));
    }
```
In `multi.rs`:
```rust
    // REQ: PAT-2, VOI-3
    #[test]
    fn part_channels_survive_save_and_load() {
        // Part 3's own default is channel 4; channel 1 (the table default) must still be saved.
        let mut m = Multi::new();
        m.parts[3].set(params::ids::PART_CHANNEL, 1.0);
        m.parts[0].set(params::ids::PART_CHANNEL, 5.0);
        m.parts[5].set(params::ids::PART_CHANNEL, 0.0); // off
        let mut buf = [0u8; MULTI_MAX_BYTES];
        let n = m.to_bytes(&mut buf).unwrap();
        let back = Multi::from_bytes(&buf[..n]).unwrap();
        for (i, (a, b)) in m.parts.iter().zip(back.parts.iter()).enumerate() {
            assert_eq!(a.channel(), b.channel(), "part {i}");
        }
        assert_eq!(back.parts[3].channel(), Some(0));
        assert_eq!(back.parts[5].channel(), None);
    }

    // REQ: VOI-3
    #[test]
    fn channel_is_zero_based() {
        let mut part = Part::new(0);
        assert_eq!(part.channel(), Some(0)); // part.channel = 1 → MIDI channel 0
        part.set(params::ids::PART_CHANNEL, 16.0);
        assert_eq!(part.channel(), Some(15));
        part.set(params::ids::PART_CHANNEL, 0.0);
        assert_eq!(part.channel(), None);
    }

    // REQ: PAT-2
    #[test]
    fn multi_to_bytes_with_an_empty_buffer_is_an_error() {
        assert_eq!(Multi::new().to_bytes(&mut []), Err(WireError::BufferTooSmall));
    }
```

### Dependencies
None.

### Done when
- `cargo fmt --all`, then `cargo test -p synth-core -- params:: patch:: multi:: 2>&1 | tail -3` shows
  **40 passed**, 0 failed.
- This prints nothing (no panicking calls outside tests):
  `for f in crates/synth-core/src/{params,patch,multi}.rs; do sed '/#\[cfg(test)\]/,$d' $f | grep -n 'expect(\|unwrap()\|unreachable!\|panic!'; done`
- No clippy errors in these three files:
  `cargo clippy -p synth-core --all-targets -- -D warnings 2>&1 | grep -E 'src/(params|patch|multi).rs' | head`
  prints nothing.
- No test assertions changed except K and L.
- `dev/check.sh --quick` passes once tasks 002b and 003 v2 are done too; if it fails only because of
  `modulation/env.rs`, say so in your report.

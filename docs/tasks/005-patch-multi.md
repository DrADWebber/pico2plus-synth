## Task: Patch, Part and Multi, with binary save/load  (PLAN M1.1, item 3)

### Goal
The data that describes one sound (`Patch`) and one performance (`Multi` with 8 `Part`s), stored as values from
the parameter table, and a compact versioned binary form that old and new firmware can both read (PAT-4).

### Read first
- SPEC §9.2 Patch and multi, §9.3 (only the slot sizes: patch 1 KB, multi 2 KB)
- DECISIONS D-9, D-10
- REQUIREMENTS PAT-1, PAT-2, PAT-4, VOI-3
- crates/synth-core/src/params.rs (task 004 must be done)

### Files
- Create: crates/synth-core/src/patch.rs, crates/synth-core/src/multi.rs
- Change: crates/synth-core/src/lib.rs (`pub mod patch; pub mod multi;`), crates/synth-core/Cargo.toml (dependencies below)
- Don't touch: params.rs (if a row seems wrong, say so in the report).

### Behaviour
1. `Patch` holds `name: [u8; 16]` (ASCII, padded with 0) and `values: [f32; NUM_PATCH_PARAMS]` indexed by
   `params::scope_index`. **`values` is private** (the SPEC shows it `pub`; this task wins), so every value is
   always clamped and rounded.
2. `Patch::new()` is a `const fn`: name "Init", every value its table default. (Loop over `params::PARAMS` with
   `while` in the `const fn`.)
3. `get(id)` returns the value; for an id that is not a Patch-scope param it returns 0.0. `set(id, v)` stores
   `params::quantise(def, v)` and returns `true`; for a non-Patch id it changes nothing and returns `false`.
4. `name()` returns the name as `&str` up to the first 0 (non-ASCII bytes → `""`). `set_name(&str)` keeps the
   first 16 bytes of ASCII and replaces other characters with `?`.
5. `Part` is a `values: [f32; NUM_PART_PARAMS]` array (private) with `get`/`set` like `Patch`, and typed helpers.
   (The SPEC lists Part's fields; they are the Part-scope rows of the table, so a value array keeps D-9.)
   `Part::new(index)` is a `const fn`: all defaults, except `part.channel` = `index + 1` (part 0 on channel 1 …).
6. `Multi { name, parts: [Part; NUM_PARTS], fx, master }`; `Multi::new()` is a `const fn` (name "Init",
   `Part::new(i)` for each part, defaults elsewhere). `get(id)`/`set(id, v)` work for Fx and Master ids.
7. **Wire format** (D-10). Byte 0 is the version (`PATCH_VERSION = 1`, `MULTI_VERSION = 1`); the rest is
   `postcard` of:
   - patch: `struct PatchWire { name: [u8; 16], values: heapless::Vec<(u16, f32), WIRE_CAP> }` with only the
     values that differ from the table default; `WIRE_CAP = 160`.
   - multi: `struct MultiWire { name: [u8; 16], values: heapless::Vec<(u8, u16, f32), MULTI_WIRE_CAP> }` where
     the `u8` is the part number (0–7) for Part params and 0 for Fx/Master params; `MULTI_WIRE_CAP = 256`. A part
     value is "default" when it equals `Part::new(that part)`'s value.
8. `to_bytes(&self, buf: &mut [u8]) -> Result<usize, WireError>` writes the version byte and the postcard bytes
   and returns the length. `from_bytes(&[u8]) -> Result<Self, WireError>`:
   - starts from `new()` (so ids missing from the bytes keep their defaults: PAT-4);
   - ignores ids it doesn't know, or of the wrong scope, and part numbers ≥ `NUM_PARTS`;
   - skips non-finite values; clamps the rest through `set`;
   - version 0 or greater than the current version → `Err(WireError::UnsupportedVersion(v))`;
   - empty input or postcard failure → `Err(WireError::Corrupt)`; never panics.
9. Every patch, even with every value away from its default, serialises in ≤ 1024 bytes; every multi in ≤ 2048.

### Interface
```rust
// patch.rs
pub const PATCH_VERSION: u8 = 1;
pub const PATCH_MAX_BYTES: usize = 1024;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WireError { BufferTooSmall, Corrupt, UnsupportedVersion(u8) }
#[derive(Clone, Debug, PartialEq)]
pub struct Patch { pub name: [u8; 16], /* values private */ }
impl Patch {
    pub const fn new() -> Self;
    pub fn get(&self, id: ParamId) -> f32;
    pub fn set(&mut self, id: ParamId, v: f32) -> bool;
    pub fn name(&self) -> &str;
    pub fn set_name(&mut self, name: &str);
    pub fn to_bytes(&self, buf: &mut [u8]) -> Result<usize, WireError>;
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WireError>;
}
// multi.rs
pub const MULTI_VERSION: u8 = 1;
pub const MULTI_MAX_BYTES: usize = 2048;
#[derive(Clone, Debug, PartialEq)] pub struct Part { /* private */ }
impl Part {
    pub const fn new(index: usize) -> Self;
    pub fn get(&self, id: ParamId) -> f32;
    pub fn set(&mut self, id: ParamId, v: f32) -> bool;
    pub fn channel(&self) -> Option<u8>;        // 0–15, None when part.channel = 0
    pub fn key_range(&self) -> (u8, u8);        // (low, high)
    pub fn vel_range(&self) -> (u8, u8);
    pub fn max_voices(&self) -> u8;
    pub fn reserved(&self) -> u8;
}
#[derive(Clone, Debug, PartialEq)]
pub struct Multi { pub name: [u8; 16], pub parts: [Part; NUM_PARTS], /* fx, master private */ }
impl Multi {
    pub const fn new() -> Self;
    pub fn get(&self, id: ParamId) -> f32;      // Fx and Master ids
    pub fn set(&mut self, id: ParamId, v: f32) -> bool;
    pub fn to_bytes(&self, buf: &mut [u8]) -> Result<usize, WireError>;
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WireError>;
}
```
Add `impl Default` calling `new()` where clippy asks.

### Tests to add
A small xorshift32 in the test module gives random values.
- `new_patch_has_table_defaults` // REQ: PAT-1
- `set_clamps_and_rounds`, `wrong_scope_id_is_refused` // REQ: PAT-1
- `name_round_trip_and_truncation` // REQ: PAT-1
- `patch_round_trip`: 100 random patches (random normalised x per param) → bytes → patch: equal. // REQ: PAT-1, PAT-4
- `default_patch_is_tiny`: ≤ 20 bytes. // REQ: PAT-4
- `every_value_changed_fits_1kb` // REQ: PAT-1
- `missing_ids_take_defaults`: bytes made with only `env1.attack` (build a `PatchWire` in the test) → that value
  set, all others default. // REQ: PAT-4
- `unknown_and_wrong_scope_ids_are_ignored`: ids 999 and 1003 in the pairs → ignored, others loaded. // REQ: PAT-4
- `unsupported_versions_are_refused`: versions 0 and 2. // REQ: PAT-4
- `non_finite_values_are_skipped` // REQ: PAT-4
- `random_bytes_never_panic`: 10,000 random byte strings of length 0–64. // REQ: PAT-4
- `buffer_too_small_is_an_error` // REQ: PAT-1
- `new_multi_defaults`: part i on channel i + 1, volume 0.8, full key and velocity range. // REQ: PAT-2, VOI-3
- `part_has_every_voi3_setting`: `by_key` finds channel, volume, pan, transpose, tune, key_low/high,
  vel_low/high and the three sends, all Part scope. // REQ: VOI-3
- `multi_round_trip` (random parts, master) and `every_multi_value_changed_fits_2kb` // REQ: PAT-2, PAT-4

### Dependencies
In crates/synth-core/Cargo.toml:
```toml
serde = { version = "1", default-features = false, features = ["derive"] }
postcard = { version = "1", default-features = false }
heapless = { version = "0.9", default-features = false, features = ["serde"] }
```
(Agreed in AGENTS.md rule 7. If `heapless` is already there from task 007, just add the `serde` feature.)

### Not part of this
TOML patch files (task 016), SysEx 7-bit packing (M6.1), flash slots (M6.2), PARAMS.md (task 006).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed` (this includes the RP2350 build, which proves postcard and
  heapless are used without `std`).
- `missing_ids_take_defaults` fails if `from_bytes` starts from zeros instead of `new()` (tried once).
- PLAN.md: tick M1.1 item 3.

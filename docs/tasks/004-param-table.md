## Task: Parameter table  (PLAN M1.1, items 1–2)

### Goal
The one table of every parameter (D-9), with its first rows, the normalise functions and the table checks. CC,
NRPN, SysEx, the console, TOML patches and PARAMS.md will all read it.

### Read first
- SPEC §9.1 Parameter table
- DECISIONS D-9
- AGENTS.md rule 10 (ids are stable for ever)
- crates/synth-core/src/lib.rs, crates/synth-core/src/dsp/pitch.rs (style)

### Files
- Create: crates/synth-core/src/params.rs
- Change: crates/synth-core/src/lib.rs (add `pub mod params;`)
- Don't touch: anything else. (docs/PARAMS.md is made by task 006.)

### Behaviour
1. Types as in SPEC §9.1, with these differences (this task wins over the SPEC):
   - `def(id)` returns `Option<&'static ParamDef>`: ids arrive from SysEx and flash (PAT-4), and the core must
     not panic on an unknown one.
   - `ParamId`, `Scope`, `Curve`, `Unit` derive `Clone, Copy, Debug, PartialEq` (`ParamId` also `Eq, Ord, Hash`).
2. The rows below, in this order (sorted by id). "Exp" ranges must have `min > 0`. Enum params have `min = 0`,
   `max = count − 1`. Bool params have `min = 0`, `max = 1`. Unit "%" means the value is 0–1 and is shown × 100.

   | id | key | name | scope | curve | min | max | default | unit | cc |
   |---|---|---|---|---|---|---|---|---|---|
   | 0 | `engine` | Engine | Patch | Enum `sub, fm, wavetable, drum` | 0 | 3 | 0 | None | |
   | 1 | `voice.mode` | Voice mode | Patch | Enum `poly, mono, legato` | 0 | 2 | 0 | None | |
   | 2 | `glide.mode` | Glide mode | Patch | Enum `off, always, legato` | 0 | 2 | 0 | None | |
   | 3 | `glide.time` | Glide time | Patch | Exp | 0.001 | 10 | 0.1 | Sec | |
   | 4 | `amp.level` | Amp level | Patch | Linear | 0 | 1 | 0.8 | % | |
   | 5 | `amp.pan` | Pan | Patch | Linear | −1 | 1 | 0 | None | |
   | 6 | `pitch.bend_range` | Pitch-bend range | Patch | Int | 0 | 24 | 2 | Semi | |
   | 100 | `env1.attack` | Amp attack | Patch | Exp | 0.0005 | 20 | 0.005 | Sec | 73 |
   | 101 | `env1.decay` | Amp decay | Patch | Exp | 0.0005 | 20 | 0.3 | Sec | 75 |
   | 102 | `env1.sustain` | Amp sustain | Patch | Linear | 0 | 1 | 0.8 | % | |
   | 103 | `env1.release` | Amp release | Patch | Exp | 0.0005 | 20 | 0.3 | Sec | 72 |
   | 104 | `env1.velocity` | Amp velocity sens. | Patch | Linear | 0 | 1 | 0.7 | % | |
   | 105–109 | `env2.attack` … `env2.velocity` | Filter env … | Patch | as 100–104 | | | 0.005, 0.5, 0.3, 0.5, 0 | | |
   | 110–114 | `env3.attack` … `env3.velocity` | Mod env … | Patch | as 100–104 | | | 0.01, 0.5, 0, 0.5, 0 | | |
   | 120 | `lfo1.shape` | LFO 1 shape | Patch | Enum `sine, triangle, saw, square, sh` | 0 | 4 | 0 | None | |
   | 121 | `lfo1.rate` | LFO 1 rate | Patch | Exp | 0.01 | 50 | 5 | Hz | 76 |
   | 122 | `lfo1.sync` | LFO 1 sync | Patch | Enum `off, 1/1, 1/2, 1/4, 1/8, 1/16, 1/32, 1/4., 1/8., 1/16., 1/4t, 1/8t, 1/16t` | 0 | 12 | 0 | None | |
   | 123 | `lfo1.delay` | LFO 1 delay | Patch | Linear | 0 | 5 | 0 | Sec | |
   | 124 | `lfo1.fade` | LFO 1 fade-in | Patch | Linear | 0 | 5 | 0 | Sec | |
   | 125 | `lfo1.retrigger` | LFO 1 key retrigger | Patch | Bool | 0 | 1 | 1 | None | |
   | 126 | `lfo1.pitch_depth` | Vibrato depth (mod wheel) | Patch | Linear | 0 | 12 | 0.5 | Semi | 77 |
   | 130–135 | `lfo2.shape` … `lfo2.retrigger` | LFO 2 … | Patch | as 120–125, no cc | | | rate default 0.5 | | |
   | 1000 | `part.channel` | MIDI channel (0 = off) | Part | Int | 0 | 16 | 1 | None | |
   | 1001 | `part.bank` | Bank | Part | Int | 0 | 3 | 0 | None | |
   | 1002 | `part.program` | Program | Part | Int | 0 | 127 | 0 | None | |
   | 1003 | `part.volume` | Part volume | Part | Linear | 0 | 1 | 0.8 | % | 7 |
   | 1004 | `part.pan` | Part pan | Part | Linear | −1 | 1 | 0 | None | 10 |
   | 1005 | `part.transpose` | Transpose | Part | Int | −48 | 48 | 0 | Semi | |
   | 1006 | `part.tune` | Fine tune | Part | Linear | −100 | 100 | 0 | Cents | |
   | 1007 | `part.key_low` | Key range low | Part | Int | 0 | 127 | 0 | None | |
   | 1008 | `part.key_high` | Key range high | Part | Int | 0 | 127 | 127 | None | |
   | 1009 | `part.vel_low` | Velocity range low | Part | Int | 1 | 127 | 1 | None | |
   | 1010 | `part.vel_high` | Velocity range high | Part | Int | 1 | 127 | 127 | None | |
   | 1011 | `part.send_chorus` | Chorus send | Part | Linear | 0 | 1 | 0 | % | 93 |
   | 1012 | `part.send_delay` | Delay send | Part | Linear | 0 | 1 | 0 | % | 94 |
   | 1013 | `part.send_reverb` | Reverb send | Part | Linear | 0 | 1 | 0 | % | 91 |
   | 1014 | `part.max_voices` | Max voices | Part | Int | 1 | 16 | 16 | None | |
   | 1015 | `part.reserved` | Reserved voices | Part | Int | 0 | 16 | 0 | None | |
   | 1200 | `master.volume` | Master volume | Master | Linear | 0 | 1 | 0.7 | % | |
   | 1201 | `master.a4` | Tuning (A4) | Master | Linear | 415 | 466 | 440 | Hz | |

3. `nrpn` = `((id / 100) << 7) | (id % 100)` for every row (MSB = group, LSB = index).
4. Curves. `from_normalised(d, x)` clamps `x` to 0..=1 first. `to_normalised(d, v)` clamps `v` to min..=max
   first, and is the inverse of `from_normalised`.
   - Linear: `min + x · (max − min)`.
   - Exp: `min · (max / min)^x` (use `libm::powf`; `to_normalised` uses `libm::logf`).
   - Int, Enum, Bool: linear, then rounded to the nearest whole number.
5. `quantise(d, v)` clamps `v` to min..=max and rounds it for Int, Enum and Bool. A NaN `v` gives the default.
   `Patch::set` (task 005) will use it.
6. Each scope has a dense index (patch values are stored in an array, SPEC §9.2): `scope_index(id)` returns the
   row's scope and its position among the rows of that scope, in table order. `NUM_PATCH_PARAMS`,
   `NUM_PART_PARAMS`, `NUM_FX_PARAMS` (0 for now) and `NUM_MASTER_PARAMS` are `const`s worked out from the table by a
   `const fn` (a `while` loop over the table is allowed in a `const fn`), not typed in by hand.
   `scope_index` must not scan the whole table linearly; binary search on id is enough.
7. A `pub mod ids` with one `pub const` per row, named after the key in upper case with `.` → `_`
   (`ids::ENV1_ATTACK: ParamId = ParamId(100)`), so later code never writes raw numbers.
8. Id ranges by scope: Patch 0–999, Part 1000–1099, Fx 1100–1199, Master 1200–1299.

### Interface
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParamId(pub u16);
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Scope { Patch, Part, Fx, Master }
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Curve { Linear, Exp, Int, Enum(&'static [&'static str]), Bool }
#[derive(Clone, Copy, Debug, PartialEq)] pub enum Unit { None, Hz, Sec, Ms, Semi, Cents, Db, Percent }
pub struct ParamDef { /* fields exactly as SPEC §9.1 */ }
pub static PARAMS: &[ParamDef];
pub const NUM_PATCH_PARAMS: usize; pub const NUM_PART_PARAMS: usize;
pub const NUM_FX_PARAMS: usize;   pub const NUM_MASTER_PARAMS: usize;
pub fn def(id: ParamId) -> Option<&'static ParamDef>;
pub fn by_key(key: &str) -> Option<&'static ParamDef>;
pub fn scope_index(id: ParamId) -> Option<(Scope, usize)>;
pub fn from_normalised(d: &ParamDef, x: f32) -> f32;
pub fn to_normalised(d: &ParamDef, v: f32) -> f32;
pub fn quantise(d: &ParamDef, v: f32) -> f32;
pub mod ids { pub const ENGINE: super::ParamId = super::ParamId(0); /* … one per row */ }
```

### Tests to add
- `ids_are_unique_and_sorted` // REQ: PAT-1
- `keys_are_unique_and_well_formed`: only `a-z 0-9 . _`, no leading/trailing dot. // REQ: PAT-1
- `defaults_are_in_range`, `exp_ranges_have_positive_min`, `enum_and_bool_ranges_match` // REQ: PAT-1
- `ids_are_in_their_scope_range` (behaviour 8) // REQ: PAT-1
- `scope_counts_match_constants`, `scope_index_is_dense`: for each scope, the indexes are 0..N with no gaps. // REQ: PAT-1
- `def_and_by_key_find_every_row`, `unknown_id_and_key_give_none` (ids 7, 999, 65535; key "nope") // REQ: PAT-1
- `normalise_round_trip`: every row, x in {0, 0.25, 0.5, 0.75, 1}: `to_normalised(from_normalised(x))` within
  1e-4 for Linear/Exp; for Int/Enum/Bool `from_normalised(to_normalised(v)) == v` for every whole v in range. // REQ: PAT-1
- `exp_curve_midpoint`: `env1.attack` at x = 0.5 is `sqrt(0.0005 · 20)` within 0.1 %. // REQ: PAT-1
- `quantise_clamps_rounds_and_handles_nan` // REQ: PAT-1
- `nrpn_numbers_are_unique_and_follow_the_formula`, `cc_numbers_are_unique` // REQ: MID-5
- `ids_module_matches_table`: each `ids::X` constant's `def(..).key` is the key it is named after (list them all in the test). // REQ: PAT-1

### Dependencies
None.

### Not part of this
Patch/Part/Multi (task 005), PARAMS.md (task 006), matrix rows 200–299 (task 011), filter/engine rows (M2.3).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `ids_are_unique_and_sorted` fails if two rows are swapped (tried once).
- PLAN.md: tick M1.1 items 1 and 2.

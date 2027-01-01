## Task: CC map and NRPN  (PLAN M1.2, item 3, second half)

### Goal
Every patch parameter can be set over MIDI: the common ones by CC (the `cc` column of the table), all of them by
NRPN (MID-5).

### Read first
- SPEC §8.3 CC map, §8.4 NRPN
- REQUIREMENTS MID-5
- crates/synth-core/src/params.rs, crates/synth-core/src/midi/router.rs (tasks 004 and 008 must be done)

### Files
- Create: crates/synth-core/src/midi/cc.rs, crates/synth-core/src/midi/nrpn.rs
- Change: crates/synth-core/src/midi/mod.rs (`pub mod cc; pub mod nrpn;`), crates/synth-core/src/midi/router.rs
  (new action and the wiring below), crates/synth-core/src/params.rs (add `by_cc` and `by_nrpn` only; no rows)
- Don't touch: anything else.

### Behaviour
1. `params::by_cc(cc) -> Option<&'static ParamDef>` and `params::by_nrpn(n: u16) -> Option<&'static ParamDef>`.
2. `cc::value_from_cc(d, v7) = params::from_normalised(d, v7 as f32 / 127.0)`.
3. New action `PartAction::SetParam { part: u8, id: ParamId, value: f32 }` (plain units, already quantised).
4. In the router, a Control event for a CC that `by_cc` finds becomes `SetParam` for each matched part, instead of
   `Controller`. CCs 0, 32, 64, 120, 121, 123 keep their task-008 meaning; CCs 6, 38, 96, 97, 98, 99, 100, 101
   go to the NRPN state and produce no `Controller` action. All other CCs stay `Controller`.
5. NRPN state, one per channel (16), in `nrpn.rs`:
   - CC 99 sets the number's MSB, CC 98 its LSB. Number 127/127 (0x3FFF) means "none selected".
   - CC 101 or CC 100 (RPN select) sets "none selected" for NRPN (RPNs are not supported yet).
   - CC 6 (data entry MSB): data = `value << 7`; apply. CC 38 (LSB): data = `(msb << 7) | value`; apply.
   - CC 96 (increment) / CC 97 (decrement): data ± 1, clamped to 0..=16383; apply. Only if a data value has been
     set since the number was selected; otherwise ignore.
   - Apply: if `by_nrpn(number)` finds a row, emit `SetParam { id, value: from_normalised(d, data / 16383) }`
     for each matched part. Otherwise nothing.
   - Selecting a new number forgets the data value.
6. Part-scope parameters (e.g. `part.volume` by CC 7) are routed like patch ones; the synth decides where the
   value is stored.

### Interface
```rust
// params.rs
pub fn by_cc(cc: u8) -> Option<&'static ParamDef>;
pub fn by_nrpn(nrpn: u16) -> Option<&'static ParamDef>;
// midi/cc.rs
pub fn value_from_cc(d: &ParamDef, value: u8) -> f32;
// midi/nrpn.rs
pub struct Nrpn { /* number, data, has_data */ }
impl Nrpn {
    pub const fn new() -> Self;
    /// Feed one CC (6, 38, 96–101); returns the parameter and plain value to set, if any.
    pub fn control(&mut self, cc: u8, value: u8) -> Option<(ParamId, f32)>;
}
// router.rs: PartAction::SetParam { part: u8, id: ParamId, value: f32 }
```

### Tests to add
- `every_cc_param_reaches_min_and_max`: for each row with a `cc`, CC value 0 → `min`, 127 → `max` (within 1e-4
  relative), as `SetParam` through the router. // REQ: MID-5
- `fixed_cc_map_matches_spec`: CC 7 → part.volume, 10 → part.pan, 72/73/75 → env1 release/attack/decay,
  76 → lfo1.rate, 77 → lfo1.pitch_depth, 91/93/94 → sends. (71 and 74 come with the filter in M2.3.) // REQ: MID-5
- `every_param_reachable_by_nrpn`: for every row, 99/98 select, 6 = 127 and 38 = 127 → max; 6 = 0, 38 = 0 → min. // REQ: MID-5
- `nrpn_increment_and_decrement`, `increment_without_data_is_ignored` // REQ: MID-5
- `null_number_and_rpn_deselect`, `unknown_nrpn_does_nothing` // REQ: MID-5
- `nrpn_state_is_per_channel` // REQ: MID-5
- `nrpn_ccs_are_not_passed_through` // REQ: MID-5

### Dependencies
None.

### Not part of this
RPN 0 (pitch-bend range by RPN), assignable CC1/CC2 sources (task 011), storing values (task 015).

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `every_param_reachable_by_nrpn` fails if CC 38 is ignored (tried once).
- PLAN.md: tick M1.2 item 3.

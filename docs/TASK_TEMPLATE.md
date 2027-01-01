# Task template

Copy this, fill it in, and give it to whoever (or whichever model) does the work, together with `AGENTS.md`.
Small, concrete tasks work best: one module or one behaviour, with the tests that prove it. A task should need
no more than AGENTS.md, the named SPEC sections and the named source files to be understood.

## Lessons

From running such tasks with a small open-weights model (35 billion parameters), here and in the sister project
fruitjam-emu.

- **Write the tricky part as code, not prose.** The small model transcribes formulas well, but misreads subtle prose
  (in task 003, "aim at 1.2 × level, stop at level" was implemented wrongly). If a detail matters, show it in code.
- **Check the task before handing it over.** Build a reference implementation in a scratch crate and run the
  task's tests against it. The first version of task 003 had a tolerance its own design couldn't
  meet, and an interface name (`next`) that clippy rejects.
- **Name the edge cases** (empty buffer, NaN, renaming to a shorter name, per-part defaults). The small model doesn't
  find them by itself.
- Give tolerances that suit very short times too ("2 % or 1 sample, whichever is larger").
- **The model gets `check.sh` to pass but doesn't check that its tests can fail**, nor that the change does what the
  goal says, and **its reports overclaim**. So a task ends with checks a *script* prints (`<!-- task-check -->`
  below), and the verdict is the last line of `dev/task-check.sh NNN` run by the person, not the report.
- **Give the code and the expected values**, worked out by the task writer from a reference implementation that
  passed `dev/task-check.sh` (kept in `out/reference/NNN/`, not in the tree's sources).
- **Mutation-check the given code**: a `dev/mutations/NNN-*.tsv` (written by the task writer, never edited by the
  doer) plants bugs in the code the task gives; the doer's tests must kill all of them
  (`expect: dev/mutate.sh dev/mutations/NNN-x.tsv 2>&1 | tail -1 => == mutations: N killed, 0 survived, 0 invalid, 0
  timeout`). A mutation's `find` text must occur once in the file, so mutate only lines the task gives verbatim.
  `mutate.sh` can't take an empty `replace` (two tabs in a row collapse when the line is read): to delete a line,
  replace it with a harmless one. A code line no mutation can break (a surviving mutation that changes nothing) is
  redundant: remove it from the given code rather than weakening the mutation list. When you prove a task in a scratch
  copy next to the tree, **delete the whole copy afterwards**: the model once found a leftover reference copy beside
  its work copy and compared against it.
- **"Kill the survivor" tasks test reasoning, not copying**: give the rule (SPEC wording, as code where it is a
  formula) and a mutation file whose survivors the doer's new tests must kill, without touching the code or the
  existing tests.
- Loops in tests have a fixed count (no `while` waiting for something a bug could stop). Exact values where the
  thing is exact (bytes, notes, counts); tolerances only for audio measurements.
- For file formats and protocols, give the byte layout as a table, and build test input byte by byte in the test
  (no files on disk, no captures of copyrighted or private data). Split-at-every-byte tests for streaming parsers.
- Name the exact files. Anything not in `files:` fails the check, so list the module's `mod.rs`, the host's
  `main.rs`, fixtures and `README.md` when the task needs them.

## Safeguards

The full procedure is in [tasks/README.md](tasks/README.md).

The doer works in **its own copy of the tree**, because other work may go on in this one. The person
runs `dev/task-start.sh NNN` in that copy before handing over, and `dev/task-check.sh NNN` there afterwards; the copy's
changes are merged back by hand only when it prints `== task check passed`. Every task ends with this block (an HTML
comment, so it doesn't show when rendered):

```
<!-- task-check
files: <every path the doer may create or change, space separated; a path ending in / allows a whole folder>
new-tests: <at least this many new #[test] fns>
tests: <test fn names that must exist (optional)>
expect: <shell command> => <the exact last line it must print>
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->
```

`docs/PLAN.md` (ticks) and the report `docs/tasks/NNN-name-done.md` are always allowed; the task file, `dev/mutations/`
and the safeguard scripts never. Always failed: an existing test removed or edited (attributes or body), `#[ignore]`
added, a pinned item changed (`generative::tests::the_old_styles_keep_their_events` and its constants; it is also run),
`cargo fmt` not clean (in `firmware/` too if a file there changed). For a count of passing tests use
`cargo test -q -p synth-core --lib <filter> 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` (exactly that
line when all pass, nothing when one fails).

## The template

```markdown
## Task: <short name>  (PLAN M<x.y>)

### Goal
<One or two sentences: what will exist afterwards, and why.>

### Read first
- SPEC §<n.n> <title>
- <source files that already exist and matter>

### Files
- Create: <paths>
- Change: <paths>  (e.g. add `pub mod svf;` to dsp/mod.rs)
- Don't touch: <anything tempting that is out of scope>

### Behaviour
<Numbered list of things a test can check. Give formulas, ranges and tolerances when SPEC doesn't.>
1. ...

### Interface
<The public types and function signatures to provide, as Rust code.>

### Tests to add
<Each test: name → what it asserts. Include the requirement IDs.>

### Dependencies
<New crates allowed, or "none".>

### Not part of this
<What not to do, so the change stays small.>

### Done when
- `cargo fmt --all`, then `dev/task-check.sh NNN` prints `== task check passed`. Put its whole output in your report.
- The new tests fail when the feature's code is taken out (tried once).
- The PLAN.md item, if there is one, ticked.

<!-- task-check
files: <paths>
new-tests: <n>
expect: <command> => <exact last line>
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->
```

## Example

Task 001, as an example of the level of detail (the safeguard block came later).

```markdown
## Task: State-variable filter  (PLAN M2.2)

### Goal
A resonant 12 dB/oct filter block with low-pass, band-pass, high-pass and notch outputs, for the subtractive and
wavetable engines.

### Read first
- SPEC §6.2 State-variable filter
- crates/synth-core/src/dsp/mod.rs, crates/synth-core/src/dsp/pitch.rs (style of a dsp module and its tests)

### Files
- Create: crates/synth-core/src/dsp/svf.rs, crates/synth-core/src/dsp/fastmath.rs
- Change: crates/synth-core/src/dsp/mod.rs (add `pub mod svf;` and `pub mod fastmath;`)
- Don't touch: anything else.

### Behaviour
1. `fastmath::tan_pi_approx(x)` returns tan(π·x) for x in 0..=0.45 with relative error < 0.1 % against
   `libm::tanf`. (A rational approximation, or a 257-point table with linear interpolation, is fine.)
2. `Svf::set(cutoff_hz, resonance)` clamps cutoff to 20..=0.45·SAMPLE_RATE and resonance to 0..=1 and computes
   g, k, a1, a2, a3 as in SPEC §6.2.
3. `Svf::process(x)` runs one sample and returns all four outputs.
4. `Svf::reset()` zeroes the state.

### Interface
pub struct SvfOut { pub low: f32, pub band: f32, pub high: f32, pub notch: f32 }
pub struct Svf { /* private */ }
impl Svf {
    pub const fn new() -> Self;
    pub fn set(&mut self, cutoff_hz: f32, resonance: f32);
    #[inline] pub fn process(&mut self, x: f32) -> SvfOut;
    pub fn reset(&mut self);
}

### Tests to add
(Measure gain by feeding a sine of the test frequency for 0.5 s, skipping the first 0.1 s, and comparing RMS.)
- `tan_approx_is_accurate`: error < 0.1 % at 200 points in 0..=0.45.
- `lowpass_gain_at_cutoff`: the low-pass gain at the cutoff frequency is 1/k. Test r = 0.2945 (k ≈ 1.414,
  gain −3 dB ± 0.5 dB) and r = 0 (k = 2, gain −6 dB ± 0.5 dB) at 100 Hz, 1 kHz and 10 kHz. // REQ: ENG-2
- `lowpass_passes_low_and_cuts_high`: 1 kHz cutoff: 100 Hz within 0.5 dB of unity; 8 kHz at least 30 dB down. // REQ: ENG-2
- `highpass_and_bandpass_and_notch_shapes`: one check each at cutoff/10, cutoff, cutoff×10. // REQ: ENG-2
- `stable_at_full_resonance_while_sweeping`: r = 1, white noise in, cutoff swept 20 Hz → 20 kHz → 20 Hz over
  10 s: every output finite and |y| < 100. // REQ: ENG-2
- `self_oscillates_at_full_resonance`: r = 1, one impulse then silence: output RMS over 0.9..1.0 s > 0.01. // REQ: ENG-2
- `extreme_inputs_are_clamped`: set(0.0, 2.0) and set(1e9, -1.0) give finite output. // REQ: ENG-2

### Dependencies
None (libm is already there).

### Not part of this
Drive/soft clip, coefficient interpolation across the block, the 24 dB ladder.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- The new tests fail when `process` returns its input unchanged (tried once).
- PLAN.md: tick M2.2.
```

Note the second test: writing the example showed that with the SPEC's mapping (`k = 2 − 2·r·0.995`), `r = 0`
gives −6 dB at the cutoff, not the −3 dB that people often expect. Look for this kind of detail in the SPEC before
handing a task over, and put the answer in the task, because a smaller model will not question the SPEC.

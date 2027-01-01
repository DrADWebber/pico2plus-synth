# Task 022 done: kill the survivors of the jazz and riff tests

Done in the doer's copy (`pico2plus-synth-019`), sequential after tasks 019, 020 and 021
(their files are in this task's start snapshot).

## 1. What changed

- `crates/synth-core/tests/kill_jazz_riff.rs` — created: 15 new integration tests (the only file
  changed; the generators, their tests and the `.tsv` are untouched).
- No PLAN.md ticks (the task says not to).
- (A scratch probe file `tests/zz_probe.rs` was used while working to size the loops; it is deleted.)

## 2. Tests added

15 new tests, `// REQ: GEN-15` (jazz, 8 tests) or `// REQ: GEN-13` (riffs, 7 tests):
`changes_move_only_by_fourth_up_or_minor_third_down`, `a_minor_two_is_half_diminished`,
`the_blues_bars_five_and_six`, `a_major_turnaround_third_is_minor`,
`voicings_stay_in_the_left_hand_register`, `voiced_changes_move_at_most_four`,
`the_bass_stays_in_range`, `the_bass_approaches_by_step_or_fifth` (GEN-15);
`accent_roots_follow_the_rule`, `accent_counts_cover_two_to_five`,
`the_first_accent_is_usually_on_step_zero`, `the_pedal_is_half_eighths_half_sixteenths`,
`the_variation_redraws_the_last_beat`, `each_variation_is_its_own`, `power_chords_clamp_to_127`
(GEN-13). All pass on the real code: `test result: ok. 15 passed; 0 failed`.

"Fail without the feature" here means "with each planted bug in": `dev/mutate.sh` puts each of the
20 bugs in and the run fails — see §3, `== mutations: 20 killed, 0 survived, 0 invalid, 0 timeout`.
For the six statistical bugs I also measured, with a scratch probe over 1000 seeds, how many
violations the buggy code produces (so the 300-seed loops are comfortably enough): j-lh-high 126
notes above 67, j-lh-low 118 below 48, j-max-move 146 moves of 5, j-bass-high 23210 notes above 48,
j-bass-low 6794 below 28, j-approach-fifth 32068 approaches by a fourth.

### Which test kills each of the 20 bugs, and why

| Bug (find → replace) | Killed by | Why |
|---|---|---|
| j-next-key-fourth (`(key + 5) % 12` → `(key + 7)`) | `changes_move_only_by_fourth_up_or_minor_third_down` | In the first A section (slots 0..12) the tracked slots' `target` moves only by +5 or +9; the bug gives +7. |
| j-next-key-third (`(key + 9) % 12` → `(key + 3)`) | same | the bug gives +3, not in {5, 9}. |
| j-minor-two (minor ii → `Min7`) | `a_minor_two_is_half_diminished` | every home ii slot (`func == Two`, `target == key`) of a minor `aaba` must be `Chord::new(key + 2, HalfDim)`; at least one is found in every run. |
| j-blues-sharp-four (bar-6 `Dim7` → `HalfDim`) | `the_blues_bars_five_and_six` | bar 6 must be `key + 5` Dom7 or `key + 6` Dim7; HalfDim is neither. |
| j-blues-four (bar-5 `Dom7` → `Min7`) | same | bar 5 must be exactly `Chord::new(key + 5, Dom7)`. |
| j-lh-high (`LH_HIGH` 67 → 69) | `voicings_stay_in_the_left_hand_register` | the test writes the numbers 48 and 67, not the constants; the bug lets grips use 68/69 (probe: 126 notes). |
| j-lh-low (`LH_LOW` 48 → 46) | same | grips can drop to 46/47 (probe: 118 notes). |
| j-bass-high (`BASS_HIGH` 48 → 50) | `the_bass_stays_in_range` | `nearest()` then offers 49/50 to `walk` and `two_feel`; the test checks the literal 28..=48 (probe: 23210 notes). |
| j-bass-low (`BASS_LOW` 28 → 26) | same | `nearest()` can offer 26/27 (probe: 6794 notes). |
| j-approach-fifth (`[7, -5]` → `[5, -7]`) | `the_bass_approaches_by_step_or_fifth` | the approach note's difference from the next root must be in {1, 2, 7, 10, 11}, never 5; the bug's "fifth" candidates are fourths (+5/−7, difference 5) (probe: 32068). |
| j-turnaround-iii (turnaround iii `Min7` → `Maj7`) | `a_major_turnaround_third_is_minor` | in a major `aaba`, a `Func::Other` slot whose root is `key + 4` must be `Min7`. |
| j-max-move (`MAX_MOVE` 4 → 5) | `voiced_changes_move_at_most_four` | each voice moves at most 4 between neighbouring slots (the number, not the constant); the bug makes 5-moves free in `grip_cost` (probe: 146). |
| r-accent-root-rate (`chance(35)` → `chance(60)`) | `accent_roots_follow_the_rule` | over 3000 riffs the share of accents with `interval == 0` must be 35–55 %; the bug gives ≈ 66 %. |
| r-accent-count (`below(4)` → `below(3)`) | `accent_counts_cover_two_to_five` | every count 2, 3, 4, 5 must occur; the bug can only draw 2–4, so count 5 is never seen. |
| r-first-on-one (`chance(60)` → `chance(100)`) | `the_first_accent_is_usually_on_step_zero` | over 2000 riffs, 1100–1500 have an accent on step 0; the bug gives ~all of them. |
| r-sixteenths (`chance(50)` → `chance(0)`) | `the_pedal_is_half_eighths_half_sixteenths` | over 2000 riffs, 800–1200 are in 16ths; the bug gives 0. |
| r-vary-from (`VARY_FROM` 12 → 13) | `the_variation_redraws_the_last_beat` | step 12 is part of the last beat and is redrawn in every variation, so it differs in most of 400; the bug never redraws it (0 of 400). |
| r-vary-accents (`chance(35)` → `chance(0)`) | same | the variation must put accents in steps 12–15 (seen in most of 400); the bug puts none (0 of 400). |
| r-vary-seed (`bar / VARY_EVERY` → `0`) | `each_variation_is_its_own` | `for_bar(seed, 3)` and `for_bar(seed, 7)` differ for nearly every seed (≥ 270 of 300); the bug seeds both with 0, so they are identical (0 of 300). |
| r-fifth-clamp (fifth's `.min(127)` removed) | `power_chords_clamp_to_127` | `power_chord(125, true)` must be `([125, 127, 127], 3)`; the bug gives `([125, 132, 127], 3)` (also 124 and 127). |

## 3. Checks

- `dev/check.sh --quick` last line: `== quick checks passed`.
- `dev/task-check.sh 022` last line: `== task check passed`. Its whole output:

```
ok: 1 files changed, all listed: crates/synth-core/tests/kill_jazz_riff.rs
ok: 15 new tests: a_major_turnaround_third_is_minor, a_minor_two_is_half_diminished, accent_counts_cover_two_to_five, accent_roots_follow_the_rule, changes_move_only_by_fourth_up_or_minor_third_down, each_variation_is_its_own, power_chords_clamp_to_127, the_bass_approaches_by_step_or_fifth, the_bass_stays_in_range, the_blues_bars_five_and_six, the_first_accent_is_usually_on_step_zero, the_pedal_is_half_eighths_half_sixteenths, the_variation_redraws_the_last_beat, voiced_changes_move_at_most_four, voicings_stay_in_the_left_hand_register
ok: `cargo test -q -p synth-core --lib generative::tests::the_old_styles_keep_their_events 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed'` => test result: ok. 1 passed; 0 failed
ok: `dev/mutate.sh dev/mutations/022-jazz-riff.tsv 2>&1 | tail -1` => == mutations: 20 killed, 0 survived, 0 invalid, 0 timeout
ok: `dev/check.sh --quick 2>&1 | tail -1` => == quick checks passed
== task check passed
```

## 4. Tests still failing

None.

## 5. Board checks (rule 12)

None: host-side only.

## 6. Uncertainties and decisions

- The task gives no code, so every test was derived from the rules. Where a rule is statistical
  (9–12), the fixed loop sizes and ranges are the task's own (3000 riffs / 35–55 %, 2000 riffs /
  1100–1500 and 800–1200, 1200 riffs for all four counts); no test fails on the real code.
- Rule 8 ("the beat before a change … is beat 2 (index 1) when `beats[2] != beats[1]`; beat 4
  (index 3)") is implemented as the full set of approach beats the code uses: index 1 when the
  chord changes on beat 3, index 2 when the chord changes on beat 4 without one starting there,
  and always index 3. The real code satisfies the {1, 2, 7, 10, 11} property on all of them.
- `accent_roots_follow_the_rule` avoids floats (the f64 ban covers the package): it asserts
  `root0 * 100` lies in `35 * accents..=55 * accents`.
- Three clippy lints in my test code were fixed (`collapsible_if`, two `needless_range_loop`);
  no test values or inputs changed.

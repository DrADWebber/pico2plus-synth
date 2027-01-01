## Task 031: two mapping-rule fixes in `kit/map.rs`  (PLAN M8.28, REQ DRM-1)

### Goal
Running `synth-host kits` on the IV drum pack showed two wrong choices made by `KitMap::map_by_name` (task 028):
1. **Processed copies win.** A name with no number counts as number 0, so in the TR-606 folder `TR606Kick_OD.wav`
   (an overdriven copy) is sorted before `TR606Kick01.wav` and becomes the kick; the same for the snare, the toms and
   the hats. The MPC-60's `Bassdrum Gated.wav` beats `Bassdrum.wav` the same way (both have no number).
2. **`bell` before `agogo`.** In the Alesis HR-16 folder `Agogo Bell.wav` becomes the `cowbell`, because the
   cowbell rule (with the word `bell`) comes before the rule with `agogo`.

After this task: a name with a **variant word** (`od`, `overdrive`, `dist`, `distorted`, `gated`, `reverse`,
`reversed`, `fx`) sorts after the plain names of its group; `agogo` has its own rule just **before** the cowbell rule;
and the cowbell rule also knows the misspelling `cowbel` (Korg M1 `Cowbel.wav`, MC-303 `78cowbel.wav`). **All the code
changes and all the tests are given below; your work is to put them in place and make the checks pass.** A script
then plants 15 small bugs in the changed lines, and the tests must catch every one.

### Before you start (the person handing over does this)
`dev/task-start.sh 031` in your copy of the tree.

### Read first
- `crates/synth-core/src/kit/map.rs`, only the part between `// Mapping by name (SPEC §16.4)` and `// The map file
  (SPEC §16.3)` (about 300 lines), and the test helpers `map`, `role_of`, `unmapped`, `check` in its test module.
- Nothing else. (SPEC §16.4 is background only; the rules below are what counts.)

### Files
- Change: `crates/synth-core/src/kit/map.rs` (the eight replacements below, then the four tests at the end of its
  test module).
- Your report: `docs/tasks/031-kit-map-rules-done.md`.
- Don't touch: anything else (`dev/task-check.sh` fails on any other file), and never `dev/mutations/031-map-rules.tsv`.
  **Don't change any existing test in `map.rs`**, not even its formatting: the check fails on an edited test. All
  16 existing tests must pass unchanged with the new code (they were checked).

### Behaviour (what the changed code does; the tests check it)
1. **Variant words.** After the machine's words are removed from the start of a name (as before), the name is a
   *variant* when one of its remaining tokens is, ignoring case, one of `VARIANTS`:
   `od overdrive dist distorted gated reverse reversed fx`. Whole tokens only: `Odd`, `Rev`, `Gate`, `Drive`, `Room`
   are not variant words. The folder's name and the machine's words never make a file a variant
   (`FX/Clap 2.wav` is plain; for the machine `"Box FX"`, `Box FX Clap 2.wav` is plain).
2. **New order.** Matched files are sorted by: target (as before), machine-prefixed before generic (as before),
   **plain before variant (new)**, lower number first (as before), then the input order (as before). So the machine's
   own variant (`TR606Kick_OD`) still comes before a generic plain name (`Bassdrum.wav`), but after every one of the
   machine's own plain names. Two variants sort by their numbers.
3. **Agogo.** A new rule `agogo` → `perc` sits directly before the cowbell rule; `agogo` is taken out of the long perc
   rule at the end. So `Agogo Bell.wav` → `perc`, `Agogo Hi.wav` → `perc` (as before).
4. **Bells.** The cowbell rule's words become `cowbell cowbel cow bell cb`. A plain `Bell.wav` stays a `cowbell`
   (in a drum machine a lone "bell" is its cowbell: Linn 9000 `bell`, R8 `Percussion/Bell-01`; task 028's tests pin
   `Hats/Bell.wav` → `cowbell`). `Ride Bell` stays `ride` (the ride rule comes earlier).
5. Everything else is unchanged. In particular a name with no number still counts as 0 (`Kick.wav` before
   `Kick 9.wav`: a test of task 028 pins that), `Hhopen1.wav` stays unmapped (pinned too), and the TR-606's
   `TR606Cymb…` files stay unmapped (`cymb` is no keyword).

### The code (use it as given: `dev/mutations/031-map-rules.tsv` finds the lines by their exact text)
Each step: find the first block in `map.rs` (it occurs exactly once) and replace it with the second. Then run
`cargo fmt --all` (it should change nothing in these parts).

**1.** The size of the rule table (one more rule):
```rust
static RULES: [Rule; 24] = [
```
becomes
```rust
static RULES: [Rule; 25] = [
```

**2.** The cowbell rule:
```rust
    rule(one(Role::Cowbell), &["cowbell", "cow", "bell", "cb"], &[]),
```
becomes (two lines: the new agogo rule, then the cowbell rule with `cowbel`)
```rust
    rule(one(Role::Perc), &["agogo"], &[]),
    rule(one(Role::Cowbell), &["cowbell", "cowbel", "cow", "bell", "cb"], &[]),
```

**3.** The word list of the last rule (the perc rule):
```rust
        &[
            "agogo",
            "block",
            "bongo",
            "triangle",
            "timbale",
            "timb",
            "perc",
            "percussion",
        ],
```
becomes (one line; `cargo fmt` keeps it on one line)
```rust
        &["block", "bongo", "triangle", "timbale", "timb", "perc", "percussion"],
```

**4.** The `Cand` struct and the comment above it:
```rust
/// One file that matched a rule, with its sort key.
#[derive(Clone, Copy)]
struct Cand {
    to: u8,
    generic: bool,
    number: u32,
```
becomes
```rust
/// Words that mark a processed copy of a hit (`TR606Kick_OD`, `Bassdrum Gated`): it sorts after the plain ones.
const VARIANTS: [&str; 8] = [
    "od",
    "overdrive",
    "dist",
    "distorted",
    "gated",
    "reverse",
    "reversed",
    "fx",
];

/// One file that matched a rule, with its sort key.
#[derive(Clone, Copy)]
struct Cand {
    to: u8,
    generic: bool,
    variant: bool,
    number: u32,
```

**5.** The head of `classify_file`:
```rust
/// What `path` (relative to the kit's folder) is: its rule's target, whether its name starts with the machine's
/// words, and its number (the last token of digits, 0 without one).
fn classify_file(path: &str, machine: &[&str]) -> Option<(u8, bool, u32)> {
```
becomes
```rust
/// What `path` (relative to the kit's folder) is: its rule's target, whether its name starts with the machine's
/// words, whether it has a `VARIANTS` word, and its number (the last token of digits, 0 without one).
fn classify_file(path: &str, machine: &[&str]) -> Option<(u8, bool, bool, u32)> {
```

**6.** In `classify_file`, the line
```rust
    let rest = t.get(lead..).unwrap_or(&[]);
```
becomes
```rust
    let rest = t.get(lead..).unwrap_or(&[]);
    let variant = has(rest, &VARIANTS);
```
and its last line
```rust
    Some((to, lead > 0, number))
```
becomes
```rust
    Some((to, lead > 0, variant, number))
```

**7.** In `map_by_name`:
```rust
                Some((to, prefixed, number)) => {
                    let _ = cands.push(Cand {
                        to,
                        generic: !prefixed,
                        number,
```
becomes
```rust
                Some((to, prefixed, variant, number)) => {
                    let _ = cands.push(Cand {
                        to,
                        generic: !prefixed,
                        variant,
                        number,
```

**8.** The sort in `map_by_name`:
```rust
        // Roles before families; the machine's own names first; then the lowest number; then the list's order.
        cands.sort_unstable_by_key(|c| (c.to, c.generic, c.number, c.file));
```
becomes
```rust
        // Roles before families; the machine's own names first; plain before variants; then the lowest number; then
        // the list's order.
        cands.sort_unstable_by_key(|c| (c.to, c.generic, c.variant, c.number, c.file));
```

### Tests to add
Put these four tests at the **end** of the test module of `map.rs` (after the last existing test
`nan_and_out_of_range_values_are_written_tidy`, before the module's closing `}`), as they are. Do not change any
value: each one was checked against the code above. They use the module's existing helpers (`map`, `role_of`,
`check`, `unmapped`) and imports; add no `use` lines.

What they prove: `agogo_is_perc_and_bells_are_cowbells` (rules 3, 4), `the_alesis_hr16_folder` (rule 3 in a real
folder of the IV pack), `the_tr606_folder_plain_before_od` (rules 1, 2 in a real folder: names only),
`variants_sort_after_plain_names` (rules 1, 2: every variant word, whole words, the machine's names first, folder
and machine words don't count, two variants).

**Prove they can fail (do this first):** add the four tests *before* making the eight code changes and run
`cargo test -q -p synth-core --lib kit::map 2>&1 | grep -E 'FAILED|test result' | tail -6`. All four new tests fail
(the 16 old ones pass). Then make the code changes; now all 20 pass. Say this in your report.

```rust
    // REQ: DRM-1
    #[test]
    fn agogo_is_perc_and_bells_are_cowbells() {
        let cases: [(&str, Option<Role>); 13] = [
            ("Agogo Bell.wav", Some(Role::Perc)),
            ("HR16B 037 Hi Agogo Bell.wav", Some(Role::Perc)),
            ("Percussion/Agogo Bell.wav", Some(Role::Perc)),
            ("Wood Block H.wav", Some(Role::Perc)),
            ("Bell.wav", Some(Role::Cowbell)),
            ("Linn 9000 bell.wav", Some(Role::Cowbell)),
            ("Cowbell.wav", Some(Role::Cowbell)),
            ("Cow Bell.wav", Some(Role::Cowbell)),
            ("TR-808Cow.wav", Some(Role::Cowbell)),
            ("Cowbel.wav", Some(Role::Cowbell)),
            ("Percussion/78cowbel.wav", Some(Role::Cowbell)),
            ("CB.wav", Some(Role::Cowbell)),
            ("SR16 Cym_Ride Bell.wav", Some(Role::Ride)),
        ];
        for (path, want) in cases {
            assert_eq!(role_of(path), want, "{path}");
        }
    }

    // REQ: DRM-1
    #[test]
    fn the_alesis_hr16_folder() {
        let files = [
            "Agogo Bell.wav",
            "Bassdrum.wav",
            "Cabasa.wav",
            "Clap.wav",
            "Claves.wav",
            "Closed Hat.wav",
            "Conga H.wav",
            "Conga L.wav",
            "Maracas.wav",
            "Open Hat.wav",
            "Rim.wav",
            "Shaker.wav",
            "Snaredrum.wav",
            "Timbale.wav",
            "Tom-1.wav",
            "Tom-2.wav",
            "Triangle.wav",
            "Wood Block H.wav",
            "Wood Block L.wav",
        ];
        let k = map("Alesis HR-16", &files);
        check(
            &k,
            &[
                (Role::Kick, "Bassdrum.wav", &[]),
                (Role::Snare, "Snaredrum.wav", &[]),
                (Role::Rim, "Rim.wav", &[]),
                (Role::Clap, "Clap.wav", &[]),
                (Role::HatC, "Closed Hat.wav", &[]),
                (Role::HatO, "Open Hat.wav", &[]),
                (Role::TomMid, "Tom-2.wav", &[]),
                (Role::TomHi, "Tom-1.wav", &[]),
                (Role::CongaHi, "Conga H.wav", &[]),
                (Role::CongaLo, "Conga L.wav", &[]),
                (Role::Clave, "Claves.wav", &[]),
                (Role::Shaker, "Cabasa.wav", &["Maracas.wav", "Shaker.wav"]),
                (
                    Role::Perc,
                    "Agogo Bell.wav",
                    &["Timbale.wav", "Triangle.wav", "Wood Block H.wav", "Wood Block L.wav"],
                ),
            ],
        );
        assert!(k.unmapped.is_empty());
    }

    // REQ: DRM-1
    #[test]
    fn the_tr606_folder_plain_before_od() {
        let files = [
            "Bassdrum.wav",
            "Cymbal.wav",
            "Hat Closed.wav",
            "Hat Open.wav",
            "Snaredrum.wav",
            "Tom H.wav",
            "Tom L.wav",
            "TR606Cymb01.wav",
            "TR606Cymb02.wav",
            "TR606Cymb03.wav",
            "TR606Cymb04.wav",
            "TR606Cymb05.wav",
            "TR606Cymb_OD.wav",
            "TR606Hat_C01.wav",
            "TR606Hat_C02.wav",
            "TR606Hat_C03.wav",
            "TR606Hat_C04.wav",
            "TR606Hat_C05.wav",
            "TR606Hat_C_OD.wav",
            "TR606Hat_O01.wav",
            "TR606Hat_O02.wav",
            "TR606Hat_O03.wav",
            "TR606Hat_O04.wav",
            "TR606Hat_O05.wav",
            "TR606Hat_O_OD.wav",
            "TR606Hat_P01.wav",
            "TR606Hat_P02.wav",
            "TR606Hat_P03.wav",
            "TR606Hat_P04.wav",
            "TR606Hat_P05.wav",
            "TR606Hat_P_OD.wav",
            "TR606Kick01.wav",
            "TR606Kick02.wav",
            "TR606Kick03.wav",
            "TR606Kick04.wav",
            "TR606Kick05.wav",
            "TR606Kick_OD.wav",
            "TR606Snare01.wav",
            "TR606Snare02.wav",
            "TR606Snare03.wav",
            "TR606Snare04.wav",
            "TR606Snare05.wav",
            "TR606Snare_OD.wav",
            "TR606TomHi01.wav",
            "TR606TomHi02.wav",
            "TR606TomHi03.wav",
            "TR606TomHi04.wav",
            "TR606TomHi05.wav",
            "TR606TomHi_OD.wav",
            "TR606TomLo01.wav",
            "TR606TomLo02.wav",
            "TR606TomLo03.wav",
            "TR606TomLo04.wav",
            "TR606TomLo05.wav",
            "TR606TomLo_OD.wav",
        ];
        let k = map("Roland TR-606", &files);
        check(
            &k,
            &[
                (
                    Role::Kick,
                    "TR606Kick01.wav",
                    &[
                        "TR606Kick03.wav",
                        "TR606Kick04.wav",
                        "TR606Kick05.wav",
                        "TR606Kick_OD.wav",
                    ],
                ),
                (Role::Kick2, "TR606Kick02.wav", &[]),
                (
                    Role::Snare,
                    "TR606Snare01.wav",
                    &[
                        "TR606Snare03.wav",
                        "TR606Snare04.wav",
                        "TR606Snare05.wav",
                        "TR606Snare_OD.wav",
                    ],
                ),
                (Role::Snare2, "TR606Snare02.wav", &[]),
                (
                    Role::HatC,
                    "TR606Hat_C01.wav",
                    &[
                        "TR606Hat_C02.wav",
                        "TR606Hat_C03.wav",
                        "TR606Hat_C04.wav",
                        "TR606Hat_C05.wav",
                    ],
                ),
                (
                    Role::HatP,
                    "TR606Hat_P01.wav",
                    &[
                        "TR606Hat_P02.wav",
                        "TR606Hat_P03.wav",
                        "TR606Hat_P04.wav",
                        "TR606Hat_P05.wav",
                    ],
                ),
                (
                    Role::HatO,
                    "TR606Hat_O01.wav",
                    &[
                        "TR606Hat_O02.wav",
                        "TR606Hat_O03.wav",
                        "TR606Hat_O04.wav",
                        "TR606Hat_O05.wav",
                    ],
                ),
                (Role::Crash, "Cymbal.wav", &[]),
                (
                    Role::TomLo,
                    "TR606TomLo01.wav",
                    &[
                        "TR606TomLo02.wav",
                        "TR606TomLo03.wav",
                        "TR606TomLo04.wav",
                        "TR606TomLo05.wav",
                    ],
                ),
                (
                    Role::TomHi,
                    "TR606TomHi01.wav",
                    &[
                        "TR606TomHi02.wav",
                        "TR606TomHi03.wav",
                        "TR606TomHi04.wav",
                        "TR606TomHi05.wav",
                    ],
                ),
            ],
        );
        // "Cymb" is no keyword (left to a map file).
        assert_eq!(
            unmapped(&k),
            [
                "TR606Cymb01.wav",
                "TR606Cymb02.wav",
                "TR606Cymb03.wav",
                "TR606Cymb04.wav",
                "TR606Cymb05.wav",
                "TR606Cymb_OD.wav",
            ]
        );
    }

    // REQ: DRM-1
    #[test]
    fn variants_sort_after_plain_names() {
        // The MPC-60's gated hits: the plain kick first, the gated one second; a variant alone still plays.
        let k = map(
            "Akai MPC-60",
            &["Bass.wav", "Bassdrum Gated.wav", "Bassdrum.wav", "Rim Gated.wav"],
        );
        check(
            &k,
            &[
                (Role::Kick, "Bassdrum.wav", &[]),
                (Role::Kick2, "Bassdrum Gated.wav", &[]),
                (Role::Rim, "Rim Gated.wav", &[]),
            ],
        );
        assert_eq!(unmapped(&k), ["Bass.wav"]);
        // Every variant word, in any case, loses to a plain name with a higher number.
        let words = [
            "OD",
            "overdrive",
            "Dist",
            "DISTORTED",
            "gated",
            "Reverse",
            "reversed",
            "FX",
        ];
        for w in words {
            let variant = format!("Clap {w}.wav");
            let k = map("", &[variant.as_str(), "Clap 7.wav"]);
            check(&k, &[(Role::Clap, "Clap 7.wav", &[variant.as_str()])]);
        }
        // Whole words only: these are plain names (no number = 0, so they come first).
        for w in ["Odd", "Rev", "Room", "Drive", "Gate"] {
            let plain = format!("Clap {w}.wav");
            let k = map("", &["Clap 7.wav", plain.as_str()]);
            check(&k, &[(Role::Clap, plain.as_str(), &["Clap 7.wav"])]);
        }
        // The machine's own names still come first: its variant before a generic plain name.
        let k = map("Roland TR-606", &["Bassdrum.wav", "TR606Kick_OD.wav"]);
        check(
            &k,
            &[
                (Role::Kick, "TR606Kick_OD.wav", &[]),
                (Role::Kick2, "Bassdrum.wav", &[]),
            ],
        );
        // Only the name's words after the machine's count, not the folder's or the machine's own.
        let k = map("", &["FX/Clap 2.wav", "Clap 3.wav"]);
        check(&k, &[(Role::Clap, "FX/Clap 2.wav", &["Clap 3.wav"])]);
        let k = map("Box FX", &["Box Clap Gated 1.wav", "Box FX Clap 2.wav"]);
        check(&k, &[(Role::Clap, "Box FX Clap 2.wav", &["Box Clap Gated 1.wav"])]);
        // Two variants: the lower number first.
        let k = map("", &["Clap Gated 2.wav", "Clap OD 1.wav"]);
        check(&k, &[(Role::Clap, "Clap OD 1.wav", &["Clap Gated 2.wav"])]);
    }
```

### How you are checked
`dev/mutations/031-map-rules.tsv` lists 15 small bugs in the changed lines. `dev/mutate.sh` puts each one in, runs
the `kit::map` tests, and puts the code back. With the tests above in place, **every one is killed**. Run it with
`dev/mutate.sh dev/mutations/031-map-rules.tsv 2>&1 | tail -18`. A line `SURVIVED` or `invalid` means a test or a
line of the code differs from this task: compare them with the blocks above, character by character. If a test fails
on the given code, the same. Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
Other keywords (`cymb`, `hhopen`, …), the folder rule (`sds5_misc` → `sd` → snare is a known wrong guess, left to
per-kit map files), `synth-host`, SPEC or PLAN edits. Don't tick anything in PLAN.md (M8.28 has other open items).

### Done when
`cargo fmt --all`, then `dev/task-check.sh 031` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/kit/map.rs
new-tests: 4
tests: agogo_is_perc_and_bells_are_cowbells the_alesis_hr16_folder the_tr606_folder_plain_before_od variants_sort_after_plain_names
expect: cargo test -q -p synth-core --lib kit::map 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 20 passed; 0 failed
expect: dev/mutate.sh dev/mutations/031-map-rules.tsv 2>&1 | tail -1 => == mutations: 15 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->

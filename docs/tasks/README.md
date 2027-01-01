# Tasks

How parts of pico2plus-synth were written by a small open-weights model, one task per session, and how to do it again
(the models: [README](../../README.md), "How it was made").
Give the doer `AGENTS.md` and one task file. Tasks are written with [TASK_TEMPLATE.md](../TASK_TEMPLATE.md); a new one
gets the next free number (034).

**The task files are records.** They stay as they were handed out, with the names, numbers and plans of their day, so
they may disagree with today's code and SPEC. Each `NNN-name-done.md` is the doer's report. **All the tasks below are
done. Don't redo one.**

## Index

| Task | Milestone | What | Done by |
|---|---|---|---|
| [001](001-svf.md) | M2.2 | State-variable filter | small model |
| [002](002-midi-parser.md) | M1.2 | MIDI byte-stream parser | small model, fixed by 002b |
| [002b](002b-parser-cleanup.md) | M1.2 | Fixes to the parser | frontier model |
| [003](003-envelope.md) | M1.3 | ADSR envelope | frontier model, from the task's reference code |
| [004](004-param-table.md) | M1.1 | Parameter table | small model |
| [005](005-patch-multi.md) | M1.1 | Patch, part and multi, with binary save/load | small model, fixed by 005b |
| [005b](005b-patch-multi-fixes.md) | M1.1 | Patch/multi fixes, fast parameter lookup | frontier model |
| [006](006-host-params-doc.md) | M1.1 | `synth-host params` writes PARAMS.md | frontier model |
| [007](007-events.md) | M1.2 | Events and the event queue | frontier model |
| [008](008-midi-router.md) | M1.2 | MIDI router: channels to parts | frontier model |
| [009](009-cc-nrpn.md) | M1.2 | CC map and NRPN | frontier model |
| [010](010-rng-lfo.md) | M1.3 | PRNG and LFO | frontier model |
| [011](011-mod-matrix.md) | M1.3 | Modulation matrix | frontier model |
| [012](012-testkit.md) | M1.5 | Testkit: measuring rendered sound | frontier model |
| [013](013-voice.md) | M1.4 | Voice, steal fade | frontier model |
| [014](014-voice-alloc.md) | M1.4 | Voice allocation and stealing | frontier model |
| [015](015-synth.md) | M1.4 | Synth: events in, stereo blocks out | frontier model |
| [016](016-host-render.md) | M1.5 | `synth-host render`: scenes to WAV | frontier model |
| [017](017-host-analyze.md) | M1.5 | `synth-host analyze`: measure a WAV | frontier model |
| [018](018-sd-multiblock.md) · [report](018-sd-multiblock-done.md) | M8.8, M8.10 | Multi-block SD reads | small model, two bugs fixed in review |
| [019](019-board-checker.md) · [report](019-board-checker-done.md) | M10.1, BRD-1 | Board and shield descriptions, `synth-host board` | small model, 16/16 mutations |
| [020](020-st7567-text.md) · [report](020-st7567-text-done.md) | M10.4, BRD-1 | ST7567 framebuffer and 21 × 8 text | small model, 17/17 |
| [021](021-http-ssdp.md) · [report](021-http-ssdp-done.md) | M8.23, NET-1 | HTTP response and SSDP parsers | small model, 20/20 |
| [022](022-kill-jazz-riff.md) · [report](022-kill-jazz-riff-done.md) | M9.4, M9.5; GEN-13, GEN-15 | Kill the survivors in `jazz.rs` and `riff.rs` | small model, 20/20 |
| [023](023-icy-metadata.md) · [report](023-icy-metadata-done.md) | M8.23, NET-1 | ICY metadata in radio streams | small model, 24/24 |
| [024](024-upnp-browse.md) · [report](024-upnp-browse-done.md) | M8.23, NET-1 | UPnP device description and Browse | small model, 26/26 |
| [025](025-didl-lite.md) · [report](025-didl-lite-done.md) | M8.23, NET-1 | Streaming DIDL-Lite reader | small model, 28/28 |
| [026](026-kill-config-ui.md) · [report](026-kill-config-ui-done.md) | M10.3; CFG-1, UI-12, UI-13 | Kill the survivors in gestures, Morse and settings | small model, 20/20 |
| [027](027-wav-reader.md) · [report](027-wav-reader-done.md) | M8.28, DRM-1 | Streaming WAV reader | small model, 25/25 |
| [028](028-kit-map.md) · [report](028-kit-map-done.md) | M8.28, DRM-1 | Drum kits mapped by file name | small model, 25/25 |
| [028b](028b-kit-map-json.md) · [report](028b-kit-map-json-done.md) | M8.28, DRM-1 | Kit map files (JSON) | small model, 22/22 |
| [029](029-kit-image.md) · [report](029-kit-image-done.md) | M8.28, DRM-1 | A kit as a SoundFont image | small model, 25/25 |
| [030](030-pattern-bank.md) · [report](030-pattern-bank-done.md) | M8.29, DRM-3 | Pattern banks (JSON) | small model, 25/25 |
| [031](031-kit-map-rules.md) · [report](031-kit-map-rules-done.md) | M8.28, DRM-1 | Two mapping-rule fixes | small model, 15/15 |
| [032](032-drum-grid.md) · [report](032-drum-grid-done.md) | M8.32, DRM-5 | Grid editor: state and keys | small model, 25/25 |
| [032b](032b-drum-grid-screen.md) · [report](032b-drum-grid-screen-done.md) | M8.32, DRM-5 | Grid editor: the screen | small model, 20/20 |
| [033](033-airlift-codec.md) · [report](033-airlift-codec-done.md) | M8.23, NET-1 | AirLift (nina-fw) frames | small model, 25/25 |
| [033b](033b-airlift-commands.md) · [report](033b-airlift-commands-done.md) | M8.23, NET-1 | AirLift typed commands | small model, 25/25 |

"n/n" is the number of planted bugs the doer's tests caught ("Mutations", below). The rest of the project was written
without task files ([PLAN.md](../PLAN.md)).

## Safeguards

The small model gets `check.sh` to pass, but it doesn't check that its tests can fail or that the change does what the
goal says, and its reports overclaim. So a task gives the tricky code and the expected values (checked by the task
writer with a reference implementation), and ends with checks a script prints. **The verdict is the last line of
`dev/task-check.sh NNN`, run by the person, not the model's report.**

**The doer works in its own copy of the tree**, because other work may go on in this one:

1. **The person** makes the copy and records its state, just before handing over:
   ```
   rsync -a --exclude=target/ --exclude=/out/ pico2plus-synth/ pico2plus-synth-034/
   cd pico2plus-synth-034 && dev/check.sh --quick | tail -1     # must pass before the task starts
   dev/task-start.sh 034
   ```
   `task-start.sh` writes `out/task/034/start.json`: a hash of every file (build output and `out/` excluded), the hash
   of every existing test (attributes and body), the `#[ignore]` counts, and the pinned items (the constants of
   `generative::tests::the_old_styles_keep_their_events`).
2. The model works in that copy from the task file (AGENTS.md + the task), and ends with `dev/task-check.sh 034`.
3. **The person runs `dev/task-check.sh 034` again** in the copy. Its last line is the verdict:
   `== task check passed` or `== task check FAILED` with one `FAIL:` line per problem. It fails if:
   - a file outside the task's `files:` was created, changed or deleted (`docs/PLAN.md` and the report
     `docs/tasks/NNN-name-done.md` are always allowed; the task file, `dev/mutations/` and the safeguard scripts
     never);
   - an existing test was removed, renamed or edited (its attributes or body), or `#[ignore]` was added;
   - a pinned item changed, or the pinned test fails;
   - there are fewer new tests than `new-tests:`, or a test named in `tests:` is missing;
   - `cargo fmt` isn't clean (root workspace; `firmware/` too when a file there changed);
   - one of the task's `expect:` commands didn't print exactly its line (mutation runs: every planted bug caught).
4. Only then the person merges the copy's changed files (the `ok:` line lists them) into the main tree, and runs
   `dev/check.sh --quick` there.

Every task ends with a `<!-- task-check ... -->` block (`files:`, `new-tests:`, `tests:`, `expect: <command> => <exact
last line>`; TASK_TEMPLATE.md). The task writer proves each task before handing it over: the reference implementation,
added to a copy after `task-start.sh`, must pass `task-check.sh`. Keep references in `out/reference/NNN/` (files at
their repository paths, and `task-check.txt`), not in the sources, and out of the doer's reach.

Several tasks in one copy: run `dev/task-start.sh` for the next task only when the previous one has been checked;
`task-check.sh` then compares a task with the next task's start snapshot.

## Mutations

`dev/mutate.sh dev/mutations/<name>.tsv` applies one planted bug at a time, runs the tests that should notice, restores
the file (checked byte for byte) and prints `killed` / `SURVIVED` / `invalid` per line and
`== mutations: K killed, S survived, I invalid, T timeout` last. `dev/mutate.sh --self-test` checks the runner itself.
The TSV format is in the script's header.

"Kill the survivor" tasks give a rule and a mutation file whose bugs today's tests miss. The doer's new tests must catch
them all without touching the code or the existing tests.

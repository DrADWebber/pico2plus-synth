# Bench results

How much CPU time the synthesizer takes on the board, and what was learned about making it fast. "Run N" means a round
of measurements; the index is at the end.

**Units.** CPU cycles per 32-frame block. At 192 MHz a block is **128,000 cycles** per core. Cycles per block don't
depend on the clock: the render code and its data are in SRAM, so only the budget moves.

**How to measure.** `dev/flash.sh --bin bench` flashes the bench firmware (Fruit Jam), and `dev/serial.sh round` prints
the next complete round. It renders on one core. Each row is 64 blocks after 16 warm-up blocks; the columns after `|`
are the stages of `Synth::process_block_timed` (averages). Patches: factory 3 `sub pad`, 9 `fm epiano`, 18 `wt vowel`,
33 the drum kit. Effects "on" means sends of chorus 25 %, delay 25 % and reverb 30 % from part 0.

**A release keeps these numbers within ±1 % of run 15.** If one moves, find out why first.

## One core: the bench firmware (run 15)

```
patch    notes act fx    avg   worst  load |  ctrl  voices    mix  fxcfg chorus  delay reverb fxoth master
sub pad    8  8  on   100593  101023   78% |  18233   45298   5243   505   7090   8074  13838     9   2302
fm epiano  8  8  on   120883  121006   94% |  32468   51351   5243   505   7090   8074  13840     9   2302
wt vowel   8  8  on   143658  144621  112% |  18226   88371   5243   505   7090   8074  13838     9   2302
drums      7  7  on    85913   87334   67% |  11954   36896   5243   505   7090   8074  13839     9   2302
sequencer (9 tracks, 190 events in 5901 blocks): avg 4538 worst 16936 cycles per block (13% of the budget at worst)
```

- **One core isn't enough** for 8 wavetable voices with effects, which is why the voices are split over both (D-16).
- Fixed cost with effects on: ~37,000 (effects 29,000, mix, master). With no notes and the effects asleep: ~5,950.
- The sequencer row is a dense generated bar (the 9th bar of `g1 s=1`'s first drop), its events not played.

## Both cores: the main firmware (run 12)

8 voices of one part, sends of chorus, delay and reverb at 100 (CC 93/94/91), an 8-note chord held for 20 s (drums: 8
instruments every 250 ms). Loads are of a 4-block buffer (512,000 cycles).

| Engine (patch) | Core 1 average / worst buffer | Core 0's voice job, worst | Underruns |
|---|---|---|---|
| subtractive (003 Sub Pad) | 58 % / 61 % | 28 % | 0 |
| FM (009 E-Piano) | 62 % / 63 % | 31 % | 0 |
| wavetable (018 Vowel Pad) | 74 % / 79 % | 45 % | 0 |
| drums (033 Drum Kit) | 54 % / 61 % | 24 % | 0 |

- **Every engine holds 8 voices with all effects under 80 % per core** (VOI-1). 10 voices, the goal, weren't measured.
- Stress test (AUD-2): wavetable pad, at most 8 voices, a new 8-note chord every 4 s for 10 minutes: core 1 average
  70 %, worst 88 %, 0 underruns.

## Cost of a voice

Control plus render, per voice and block, over the melodic factory patches:

| Engine | Cycles | Weight in `Synth::split_voices` |
|---|---|---|
| Subtractive | 7,800–8,400 (hard sync and supersaw 9,500–9,700) | 8 |
| FM | 10,300–10,500 | 10 |
| Wavetable | 10,500 (one oscillator) to 13,400 (two) | 13 |
| Drum | ~7,000 | 7 |

## Core 0: the file players and the generator's other sound sets

Share of core 0's block time, display on, measured in the main firmware.

| What plays | Core 0 |
|---|---|
| Generator through a SoundFont, 12 voices | 48–54 % |
| Generator through the SID, 2 chips | 54–60 % |
| C64 tune (Wizball) | 33–36 % |
| MP3, 320 kbps, from the card or the network | 67–70 % |
| Internet radio, 128 kbps | 63–66 % |
| AAC, 256 kbps stereo, from the network | 54 % |
| HE-AAC, stereo, from the network | 85 % (**now and then a gap of a few ms**) |
| FLAC, 44.1 kHz, 1.3 Mbit/s, from the network | 36–40 % |
| Ogg Vorbis, 44.1 kHz mono / 32 kHz stereo | 43 % / ~70 % |
| Ogg Vorbis, 44.1 kHz stereo / 48 kHz stereo | 89–91 % / 90–95 % (**may stutter**) |
| MOD / S3M / XM with 18 channels | 24–28 % / 29 % / 39 % |
| Drum machine with a sample kit | 15–18 % |

**The generator through the engines** is the heaviest for core 1. Worst buffers over 2 minutes: garage 87–95 %, lo-fi
88 %, dub techno 72 %, all with 0 underruns. Track changes with the drums on a sample kit go over (RELEASE.md, known
issues).

## Storage speeds

| What | Speed |
|---|---|
| SD bus, 4-bit, 48 MHz, one open read (CMD18) | 17.6–17.9 MB/s |
| The same at 24 MHz / 1-bit | 11.2 / 2.9 MB/s |
| One command per block (CMD17) | 1.5 MB/s |
| SPI mode, 16 MHz | 0.45 MB/s |
| A file on an exFAT card, read and checksummed | ~4.4 MB/s |
| The card as a USB drive: written to / read from | 730 / 881 KB/s |
| A save to flash while playing | 130–250 ms, 0 late buffers |

## What makes it fast

**Code and clock placement**
- **Core 1's code must be in SRAM.** From flash it thrashes the 16 KB XIP cache: 10–30 % slower everywhere, and
  irregular (runs 1 and 2). With fat LTO a function can be inlined into one that `memory.x`'s patterns don't match, so
  check with `llvm-nm` after moving things. `memcpy` and `memmove` count too.
- Even warm in the cache, flash is never faster (run 10, cycles per 32 samples):

  ```
  kernel                       SRAM   flash
  svf                           771    1161
  i16 line read+write          3122    3165
  8-line network (reverb)      4316    4360
  sum 4 KB (loads only)        2569    4321
  saw osc (render_add)         1102    1369
  ```
- The clock trial (run 7) gave the same cycles at 144, 150 and 240 MHz. Loads with effects on, one core:

  | voices | 150 MHz | 144 MHz | 240 MHz |
  |---|---|---|---|
  | sub 8 / 16 | 110 / 174 % | 115 / 181 % | 68 / 109 % |
  | FM 8 / 16 | 129 / 210 % | 135 / 219 % | 80 / 131 % |
  | wavetable 8 / 16 | 152 / 257 % | 159 / 267 % | 95 / 160 % |

**Inner loops** (what each change saved)
- Render block-wise, with **one compiled loop per oscillator shape**, not a call and a `match` per sample (sub voice
  4,912 → 3,140).
- One loop per FM algorithm, operator state in locals, and a 1,024-point sine table with linear interpolation (39
  cycles; the polynomial takes ~60): FM voice 12,405 → 5,951.
- One loop per wavetable mip level, with fixed-size arrays so the 8 table reads need no bounds checks; blend the two
  frames *before* one Hermite curve: wavetable voice 16,100 → 11,160.
- Effects take a whole block at a time. Reverb lines are longer than a block, so copy 32 samples out, run the network,
  and copy back (19,501 → 13,963). The chorus LFO is worked out at both ends of the block and interpolated (10,720 →
  7,182).
- Skip what is silent: sources at level 0, effects with no input, settled envelopes.
- A chain of dependent float adds costs ~2.5 cycles each (the M33 is in order). Independent work interleaved in the loop
  is nearly free.
- `libm::floorf` is done in software but is still faster than convert-and-compare. Where the value can't be negative,
  truncate.

**Per-block work**
- Look parameters up through a compile-time table, not a search.
- Keep envelope curves while their times are unchanged.
- Avoid 64-bit divides: ~25 a block were most of the sequencer's cost (10,188 → 4,538).
- Software `f64` is ruinous (D-4).

**Where the time still is:** the reverb (~14,000; its network loop alone is ~4,300, and the rest is the input stage,
copies and fades), FM control (~4,000 a voice), the wavetable voice (~350 a sample), the delay (~8,000).

## Run index

| Run | What it measured |
|---|---|
| 1, 2 | The baseline with render code in flash, then in SRAM. 16 voices, effects on: sub 265,858 → 232,870; FM 376,528 → 349,350; wavetable 397,630 → 360,217. |
| 3, 4 | Table-driven parameters; block-wise oscillators and envelopes. |
| 5 | FM per-algorithm loops and table sine. |
| 6 | Wavetable per-level loops. 16 voices, effects on: sub 174,469; FM 210,930; wavetable 257,303. |
| 7 | Clock trial: 144, 150 and 240 MHz. |
| 8 | The 192 MHz baseline (D-13): cycles as run 6. |
| 9 | Block-wise reverb and chorus. 16 voices, effects on: sub 161,927; FM 202,393; wavetable 248,774. |
| 10 | SRAM against flash for five kernels. |
| 11 | Drums and the sequencer. |
| 12 | Both cores in the main firmware (VOI-1), and the one-core rows again. |
| 13 | Voice cost per factory patch; the sequencer's divides removed. |
| 14, 15 | After the split of the firmware and the one image for every board, and after the last styles: within ±0.5 % of run 13. Run 15 is the reference. |

## The table styles on the board (GEN-17)

Fruit Jam, `g3 st=<style> s=1` through the synth engines, a minute each (blues 200 s). The highest one-second mean of
core 1's load and its worst block, in % of a block's time. No dropouts.

| Style | Mean | Worst | Style | Mean | Worst |
|---|---|---|---|---|---|
| reggae | 58 | 69 | baroque | 66 | 69 |
| ska | 72 | 86 | triphop | 70 | 76 |
| funk | 75 | 91 | psytrance | 78 | 90 |
| berlin | 75 | 85 | latin | 78 | 87 |
| blues | 80 | 90 | jungle | 86 | 95 |
| afro | 73 | 93 | | | |

Blues had 102 % and two dropouts a minute when its four-note chords started in the same block as the drums and the
bass. The comping chords of all these styles now start 3 ms behind (`compose/grooves.rs`, `behind`); reggae, ska, funk
and afro were measured before that.

## What made AAC fast enough on the board (ENG-12)

The decoder that ran a hundred times faster than real time on a PC first took 253 % of core 0 for AAC and 189 % for
HE-AAC. In the order of what it brought:

- **The window was moved to its front at every read.** It is in the PSRAM, where moving 192 KB takes 37 ms. Now it moves
  when its end is full, and AAC keeps 64 KB at most in it (`ogg.rs`, `can_move`, `ahead`).
- **The transforms worked in the PSRAM.** They copy what they go through to the stack, work there, and write back
  (`aac.rs`, `sound`; `sbr.rs`, `split`, `join`). A line of 8 bytes that isn't in the cache costs ~95 cycles.
- **HE-AAC's filter banks** use two half-size cosine transforms instead of one complex one.
- **Their code was in flash**, unrolled, in the same 16 KB cache as the data. It is an overlay now (`codec::Kernels`,
  D-26): HE-AAC 114 % before, 94 % after.
- **HE-AAC's copied bands aren't stored** but worked out where they are used: 94 % before, 86 % after.
- On the network, the window is filled only while there is sound enough ahead: the Wi-Fi task reading flat out
  otherwise takes core 0 from the decoder.

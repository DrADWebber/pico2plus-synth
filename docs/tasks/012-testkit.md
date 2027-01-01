## Task: Testkit: measuring rendered sound  (PLAN M1.5, item 1, pulled forward)

### Goal
Shared test helpers that measure a rendered signal (pitch, level, DC, clicks, spectrum, decay), so that every
later "listening" test asserts a measured property (D-11) instead of each test writing its own maths. Done before
the voice tasks because they need it. `render_patch` comes later, with the synth (task 015).

### Read first
- SPEC §12.1 testkit, §12.2
- DECISIONS D-11
- crates/synth-core/src/lib.rs, crates/synth-core/src/dsp/svf.rs (its test helper shows the kind of measuring
  this replaces)

### Files
- Create: crates/synth-core/src/testkit.rs
- Change: crates/synth-core/src/lib.rs (`#[cfg(test)] pub mod testkit;`)
- Don't touch: svf.rs and other existing tests (they may move to the testkit later, not now).

### Behaviour
All functions take mono `&[f32]` at `SAMPLE_RATE` unless said otherwise. The module is `#[cfg(test)]`, so `std`,
`Vec` and `f32` methods (`.sqrt()`, `.sin()`) are allowed. Still no `f64` (check.sh bans it in the whole crate).
1. `rms`, `peak` (largest |x|), `dc` (mean), `max_step` (largest |x[i] − x[i−1]|), `db(x) = 20·log10(x)`
   (−200 for x ≤ 1e-10).
2. `assert_finite(x)` panics with the index of the first NaN/Inf.
3. `pitch_hz(x)`: rising zero crossings with linear interpolation between the two samples; skip the first
   crossing; frequency = (number of whole periods) / (time from first to last crossing). Remove the DC first.
   `None` if fewer than 3 crossings. Accuracy needed: ±0.1 cent for a pure sine of 30 Hz – 5 kHz over 0.5 s.
4. `fft_magnitudes(x) -> Vec<f32>`: radix-2 FFT (write it here, no crate) of the first N samples, N = the
   largest power of two ≤ len, capped at 16384, with a Hann window; returns N/2 + 1 magnitudes.
5. `energy_db_above(x, hz)`: 10·log10(energy of bins above `hz` / total energy), from the FFT magnitudes squared.
6. `top_peaks(x, n) -> Vec<(f32, f32)>`: the n largest local maxima of the FFT as (Hz, dB relative to the largest),
   with parabolic interpolation of the frequency; peaks closer than 3 bins to a larger one are skipped.
7. `decay_time(x, db) -> Option<f32>`: the RMS envelope in 10 ms windows; the time (s, from the start of the
   loudest window) until a window first falls `db` (e.g. −60.0) below the loudest; `None` if it never does.
8. `left(&[(f32, f32)])`, `right(...)`, `mono(...)` (average) turn stereo renders into mono `Vec`s.
9. `sine(hz, amp, seconds) -> Vec<f32>`: a test signal (phase kept in 0..1).

### Interface
```rust
pub fn rms(x: &[f32]) -> f32;
pub fn peak(x: &[f32]) -> f32;
pub fn dc(x: &[f32]) -> f32;
pub fn max_step(x: &[f32]) -> f32;
pub fn db(x: f32) -> f32;
pub fn assert_finite(x: &[f32]);
pub fn pitch_hz(x: &[f32]) -> Option<f32>;
pub fn fft_magnitudes(x: &[f32]) -> Vec<f32>;
pub fn energy_db_above(x: &[f32], hz: f32) -> f32;
pub fn top_peaks(x: &[f32], n: usize) -> Vec<(f32, f32)>;
pub fn decay_time(x: &[f32], db: f32) -> Option<f32>;
pub fn left(s: &[(f32, f32)]) -> Vec<f32>;
pub fn right(s: &[(f32, f32)]) -> Vec<f32>;
pub fn mono(s: &[(f32, f32)]) -> Vec<f32>;
pub fn sine(hz: f32, amp: f32, seconds: f32) -> Vec<f32>;
```

### Tests to add
In testkit.rs itself (the helpers must be trusted before other tests use them):
- `rms_peak_dc_of_known_signals`: sine amplitude 1 → rms 0.7071 ± 0.001, peak 1 ± 0.001; constant 0.25 → dc 0.25.
- `max_step_finds_a_click`: a sine with one sample set to +1 → max_step ≈ that jump.
- `pitch_of_sines`: 30, 440, 1000.5, 5000 Hz, 0.5 s → within 0.1 cent (use `dsp::pitch::cents_between`). // REQ: ENG-9
- `pitch_ignores_dc`, `pitch_none_for_silence`.
- `fft_peak_at_sine_frequency`: 1 kHz sine → `top_peaks(.., 1)` at 1000 Hz ± 2 Hz.
- `energy_above_measures_a_small_partial`: 1 kHz at amplitude 1 plus 10 kHz at 0.001 → `energy_db_above(5000)`
  = −60 dB ± 1.
- `decay_time_of_exponential`: a 1 kHz sine with an envelope falling 60 dB in 0.5 s → `decay_time(−60)` = 0.5 s ± 2 %.
- `assert_finite_panics_on_nan` (`#[should_panic]`).

### Dependencies
None.

### Not part of this
`render_patch` (task 015), the host `analyze` command (task 017), moving old tests onto the testkit.

### Done when
- `dev/check.sh --quick` prints `== quick checks passed`.
- `pitch_of_sines` fails if the interpolation between samples is removed (tried once).
- PLAN.md: under M1.5 item 1 write *analysis helpers done; `render_patch` comes with task 015*.

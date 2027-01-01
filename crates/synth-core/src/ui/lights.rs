// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the five NeoPixels show (UI-2, SPEC §13.11.2). Pure rules: the firmware feeds in the codec's state, the
//! part activity, the load and the underrun count, and turns each [`Show`] into a colour.
//!
//! - Pixels 1–4: notes on parts 1–4 (a part with a sounding voice is lit). While a generator or the drum machine
//!   plays they pulse with the beat instead (SPEC §13.11.2), or show the energy/style for a moment after a button.
//! - Pixel 1 shows the codec's state while it is set up, for [`CODEC_SHOW_MS`] after it is ready, and for good if
//!   the set-up failed (there is no sound then, so the notes don't matter).
//! - Pixel 5: core 1's load, the worst buffer of the last check period: green below [`AMBER_PCT`], amber below
//!   [`RED_PCT`], red from there, and red for [`UNDERRUN_HOLD_MS`] after an underrun was counted.

/// Load (% of a buffer's time) from which pixel 5 turns amber, and red.
pub const AMBER_PCT: u32 = 70;
pub const RED_PCT: u32 = 90;
/// How long pixel 5 stays red after an underrun was seen (ms): one click stays visible.
pub const UNDERRUN_HOLD_MS: u32 = 2_000;
/// How long pixel 1 shows the codec's state after a good set-up (ms).
pub const CODEC_SHOW_MS: u32 = 1_000;

/// Pixel 5's colour band.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LoadBand {
    Green,
    Amber,
    Red,
}

/// The band of a load of `cycles` out of `budget` cycles per buffer (no underrun considered).
pub fn load_band(cycles: u32, budget: u32) -> LoadBand {
    let pct = u64::from(cycles) * 100 / u64::from(budget.max(1));
    if pct >= u64::from(RED_PCT) {
        LoadBand::Red
    } else if pct >= u64::from(AMBER_PCT) {
        LoadBand::Amber
    } else {
        LoadBand::Green
    }
}

/// Pixel 5: the load band, held red for [`UNDERRUN_HOLD_MS`] after the underrun count rose.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoadLight {
    /// The underrun count last seen (`None`: not yet: the first update only takes it).
    seen: Option<u32>,
    /// When the last rise was seen (ms).
    latched_at: Option<u32>,
}

impl LoadLight {
    pub const fn new() -> Self {
        LoadLight {
            seen: None,
            latched_at: None,
        }
    }

    /// Once per check: the worst buffer since the last check (`cycles` of `budget`), the running underrun count, and
    /// the time (ms, wrapping). Returns the band to show.
    pub fn update(&mut self, cycles: u32, budget: u32, underruns: u32, now_ms: u32) -> LoadBand {
        if let Some(seen) = self.seen
            && underruns != seen
        {
            self.latched_at = Some(now_ms);
        }
        self.seen = Some(underruns);
        if let Some(t) = self.latched_at {
            if now_ms.wrapping_sub(t) < UNDERRUN_HOLD_MS {
                return LoadBand::Red;
            }
            self.latched_at = None;
        }
        load_band(cycles, budget)
    }
}

/// What one pixel shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Show {
    Off,
    /// The codec's state (setting up, ready, or which error).
    Codec,
    /// Part `part` (0-based): lit while it has a sounding voice.
    Part {
        part: u8,
        lit: bool,
    },
    /// The beat pulse (generator or drum machine).
    Beat,
    /// The energy or style just set by a button (gen mode).
    Value,
    Load(LoadBand),
}

/// The inputs of one refresh.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct State {
    /// Ms since the codec's set-up ended; `None`: still setting it up.
    pub ready_ms: Option<u32>,
    pub codec_ok: bool,
    /// A generator or the drum machine plays (pixels 1–4 pulse with its beat).
    pub beats: bool,
    /// A button just changed the energy or style (pixels 1–4 show it).
    pub value: bool,
    /// A bit per part with a sounding voice (`SynthStats::part_activity`).
    pub parts: u32,
    /// Pixel 5's band ([`LoadLight::update`]).
    pub load: LoadBand,
}

/// The five pixels.
pub fn pixels(s: &State) -> [Show; 5] {
    let Some(ready_ms) = s.ready_ms else {
        return [Show::Codec, Show::Off, Show::Off, Show::Off, Show::Off];
    };
    let mut out = [Show::Off; 5];
    for (i, px) in out.iter_mut().take(4).enumerate() {
        *px = if s.value {
            Show::Value
        } else if s.beats {
            Show::Beat
        } else {
            Show::Part {
                part: i as u8,
                lit: s.parts & (1 << i) != 0,
            }
        };
    }
    if !s.codec_ok || ready_ms < CODEC_SHOW_MS {
        out[0] = Show::Codec;
    }
    out[4] = Show::Load(s.load);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUDGET: u32 = 512_000;

    fn pct(p: u32) -> u32 {
        BUDGET / 100 * p
    }

    fn state() -> State {
        State {
            ready_ms: Some(5_000),
            codec_ok: true,
            beats: false,
            value: false,
            parts: 0,
            load: LoadBand::Green,
        }
    }

    // REQ: UI-2
    #[test]
    fn load_bands_are_green_below_70_amber_below_90_red_from_90() {
        assert_eq!(load_band(pct(0), BUDGET), LoadBand::Green);
        assert_eq!(load_band(pct(69), BUDGET), LoadBand::Green);
        assert_eq!(load_band(pct(70), BUDGET), LoadBand::Amber);
        assert_eq!(load_band(pct(89), BUDGET), LoadBand::Amber);
        assert_eq!(load_band(pct(90), BUDGET), LoadBand::Red);
        assert_eq!(load_band(pct(130), BUDGET), LoadBand::Red);
        // No overflow at the top, no division by zero.
        assert_eq!(load_band(u32::MAX, BUDGET), LoadBand::Red);
        assert_eq!(load_band(0, 0), LoadBand::Green);
    }

    // REQ: UI-2
    #[test]
    fn an_underrun_holds_pixel_5_red_for_two_seconds() {
        let mut l = LoadLight::new();
        // The count found at the first look (underruns before the lights ran) doesn't latch.
        assert_eq!(l.update(pct(10), BUDGET, 3, 0), LoadBand::Green);
        assert_eq!(l.update(pct(10), BUDGET, 3, 240), LoadBand::Green);
        // One more underrun at a light load: red, held for 2 s, then the load's own band.
        assert_eq!(l.update(pct(10), BUDGET, 4, 480), LoadBand::Red);
        assert_eq!(l.update(pct(10), BUDGET, 4, 480 + UNDERRUN_HOLD_MS - 1), LoadBand::Red);
        assert_eq!(l.update(pct(75), BUDGET, 4, 480 + UNDERRUN_HOLD_MS), LoadBand::Amber);
        assert_eq!(l.update(pct(10), BUDGET, 4, 3_000), LoadBand::Green);
        // Another underrun restarts the hold, also across the ms counter's wrap.
        let t = u32::MAX - 100;
        assert_eq!(l.update(pct(10), BUDGET, 5, t), LoadBand::Red);
        assert_eq!(l.update(pct(10), BUDGET, 5, t.wrapping_add(1_000)), LoadBand::Red);
        assert_eq!(
            l.update(pct(10), BUDGET, 5, t.wrapping_add(UNDERRUN_HOLD_MS)),
            LoadBand::Green
        );
    }

    // REQ: UI-2
    #[test]
    fn pixels_1_to_4_follow_parts_1_to_4_and_pixel_5_the_load() {
        let s = State {
            parts: 0b1010_0101,
            load: LoadBand::Amber,
            ..state()
        };
        assert_eq!(
            pixels(&s),
            [
                Show::Part { part: 0, lit: true },
                Show::Part { part: 1, lit: false },
                Show::Part { part: 2, lit: true },
                Show::Part { part: 3, lit: false },
                Show::Load(LoadBand::Amber),
            ]
        );
    }

    // REQ: UI-2
    #[test]
    fn pixel_1_shows_the_codec_at_start_up_and_after_a_failure() {
        let setting_up = State {
            ready_ms: None,
            parts: 0xFF,
            ..state()
        };
        assert_eq!(
            pixels(&setting_up),
            [Show::Codec, Show::Off, Show::Off, Show::Off, Show::Off]
        );
        let just_ready = State {
            ready_ms: Some(CODEC_SHOW_MS - 1),
            parts: 0b11,
            ..state()
        };
        assert_eq!(pixels(&just_ready)[0], Show::Codec);
        assert_eq!(pixels(&just_ready)[1], Show::Part { part: 1, lit: true });
        let later = State {
            ready_ms: Some(CODEC_SHOW_MS),
            ..just_ready
        };
        assert_eq!(pixels(&later)[0], Show::Part { part: 0, lit: true });
        let failed = State {
            codec_ok: false,
            ready_ms: Some(60_000),
            ..later
        };
        assert_eq!(pixels(&failed)[0], Show::Codec);
        assert_eq!(pixels(&failed)[4], Show::Load(LoadBand::Green));
    }

    // REQ: UI-2
    #[test]
    fn a_generator_or_the_drum_machine_pulses_pixels_1_to_4() {
        let s = State {
            beats: true,
            parts: 0b1111,
            load: LoadBand::Red,
            ..state()
        };
        assert_eq!(
            pixels(&s),
            [
                Show::Beat,
                Show::Beat,
                Show::Beat,
                Show::Beat,
                Show::Load(LoadBand::Red)
            ]
        );
        let v = State { value: true, ..s };
        assert_eq!(pixels(&v)[..4], [Show::Value; 4]);
        assert_eq!(pixels(&v)[4], Show::Load(LoadBand::Red));
    }
}

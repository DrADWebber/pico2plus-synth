// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! NRPN (non-registered parameter number) state for one MIDI channel (SPEC §8.4).
//!
//! CC 99/98 select a number (MSB/LSB); CC 6/38 set a 14-bit data value (MSB/LSB); CC 96/97 step it.
//! CC 101/100 select an RPN, which we don't support yet, so they deselect the NRPN.

use crate::params::{self, ParamId};

/// "No number selected" (127/127).
const NONE: u16 = 0x3FFF;
const DATA_MAX: u16 = 16383;

#[derive(Clone, Copy, Debug)]
pub struct Nrpn {
    number: u16,
    data: u16,
    has_data: bool,
}

impl Default for Nrpn {
    fn default() -> Self {
        Self::new()
    }
}

impl Nrpn {
    pub const fn new() -> Self {
        Nrpn {
            number: NONE,
            data: 0,
            has_data: false,
        }
    }

    /// True for the CCs this state machine uses (they never become `Controller` actions).
    pub fn is_nrpn_cc(cc: u8) -> bool {
        matches!(cc, 6 | 38 | 96 | 97 | 98 | 99 | 100 | 101)
    }

    /// Feed one CC (6, 38, 96–101); returns the parameter and plain value to set, if any.
    pub fn control(&mut self, cc: u8, value: u8) -> Option<(ParamId, f32)> {
        let value = u16::from(value & 0x7F);
        match cc {
            99 => self.select((value << 7) | (self.number & 0x7F)),
            98 => self.select((self.number & !0x7F) | value),
            100 | 101 => self.select(NONE),
            6 => {
                self.data = value << 7;
                self.has_data = true;
                return self.apply();
            }
            38 => {
                self.data = (self.data & !0x7F) | value;
                self.has_data = true;
                return self.apply();
            }
            96 | 97 if self.has_data => {
                self.data = if cc == 96 {
                    (self.data + 1).min(DATA_MAX)
                } else {
                    self.data.saturating_sub(1)
                };
                return self.apply();
            }
            _ => {}
        }
        None
    }

    /// Selecting a number forgets the data value.
    fn select(&mut self, number: u16) {
        self.number = number;
        self.data = 0;
        self.has_data = false;
    }

    fn apply(&self) -> Option<(ParamId, f32)> {
        if self.number == NONE {
            return None;
        }
        let d = params::by_nrpn(self.number)?;
        Some((
            d.id,
            params::from_normalised(d, f32::from(self.data) / f32::from(DATA_MAX)),
        ))
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The firmware's USB guard (PLAN M8.12): notices a host that is there while the board's USB doesn't come up, so
//! the watchdog can turn it into a crash record and a restart (and, early after boot, the early-crash safety net's
//! USB bootloader).
//!
//! The firmware samples the USB controller every watchdog tick (`crash.rs`, 50 ms): the SIE_STATUS bits BUS_RESET
//! and SETUP_REC (both stay set until the USB task handles them), the device address (ADDR_ENDP), the bus resets the
//! USB task handled since the board was last addressed, and whether it was ever configured. Every condition needs
//! something only a host does (a bus reset or a SETUP packet), so a board on a charger or a battery never trips:
//! embassy-rp forces VBUS_DETECTED on, so VBUS can't tell a host from a charger.
//!
//! - [`NO_ENUM`]: never configured since boot, a bus reset seen, and the address still 0 for [`ENUM_MS`]: the host
//!   started enumerating and gave up (a host that addresses the board but doesn't configure it, such as a PC's
//!   firmware, doesn't trip it).
//! - [`RESET_STUCK`], [`SETUP_STUCK`]: a bus reset or a SETUP packet left unhandled for [`STUCK_MS`]: the USB task
//!   isn't running. Long enough for blocking work in thread mode (which stops every task for seconds).
//! - [`ENUM_FAILING`]: at least [`FAILING_RESETS`] bus resets since the board was last addressed and the address 0
//!   for [`ENUM_MS`]: a host retrying an enumeration that keeps failing (any time, also after a configured session).
//!
//! A trip is latched: [`Guard::step`] keeps returning it.

/// Never enumerated: see the module docs.
pub const NO_ENUM: u32 = 1;
/// A bus reset not handled for [`STUCK_MS`].
pub const RESET_STUCK: u32 = 2;
/// A SETUP packet not handled for [`STUCK_MS`].
pub const SETUP_STUCK: u32 = 3;
/// Enumeration failing again and again.
pub const ENUM_FAILING: u32 = 4;

/// How long (ms) the address may stay 0 after a bus reset (enumeration takes well under a second).
pub const ENUM_MS: u32 = 8_000;
/// How long (ms) a bus reset or a SETUP packet may wait for the USB task.
pub const STUCK_MS: u32 = 10_000;
/// Bus resets without an address in between that make [`ENUM_FAILING`] (a normal enumeration has one or two).
pub const FAILING_RESETS: u32 = 4;

/// What the firmware read from the USB controller and its USB task, once per tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sample {
    /// Milliseconds since boot (wraps).
    pub now_ms: u32,
    /// SIE_STATUS.BUS_RESET: a bus reset the USB task hasn't handled yet.
    pub bus_reset: bool,
    /// SIE_STATUS.SETUP_REC: a SETUP packet the USB task hasn't read yet.
    pub setup: bool,
    /// The device address (ADDR_ENDP): 0 until the host addresses the board, and after each bus reset.
    pub address: u8,
    /// Bus resets the USB task handled since the board was last addressed (since boot if never).
    pub resets_since_address: u32,
    /// The board was configured at least once since boot.
    pub configured_ever: bool,
}

/// The guard's state (see the module docs).
#[derive(Clone, Copy, Debug, Default)]
pub struct Guard {
    reset_since: Option<u32>,
    setup_since: Option<u32>,
    no_enum_since: Option<u32>,
    failing_since: Option<u32>,
    trip: u32,
}

/// How long `on` has held (ms), with `since` when it started holding.
fn held(since: &mut Option<u32>, on: bool, now: u32) -> u32 {
    if !on {
        *since = None;
        return 0;
    }
    match *since {
        Some(t) => now.wrapping_sub(t),
        None => {
            *since = Some(now);
            0
        }
    }
}

impl Guard {
    pub const fn new() -> Self {
        Self {
            reset_since: None,
            setup_since: None,
            no_enum_since: None,
            failing_since: None,
            trip: 0,
        }
    }

    /// One tick: 0 while USB is fine (or no host is there), else the condition that tripped (latched).
    pub fn step(&mut self, s: &Sample) -> u32 {
        if self.trip != 0 {
            return self.trip;
        }
        let now = s.now_ms;
        let reset_ms = held(&mut self.reset_since, s.bus_reset, now);
        let setup_ms = held(&mut self.setup_since, s.setup, now);
        let reset_seen = s.bus_reset || s.resets_since_address > 0;
        let no_enum = !s.configured_ever && reset_seen && s.address == 0;
        let no_enum_ms = held(&mut self.no_enum_since, no_enum, now);
        let failing = s.resets_since_address >= FAILING_RESETS && s.address == 0;
        let failing_ms = held(&mut self.failing_since, failing, now);
        self.trip = if no_enum_ms >= ENUM_MS {
            NO_ENUM
        } else if reset_ms >= STUCK_MS {
            RESET_STUCK
        } else if setup_ms >= STUCK_MS {
            SETUP_STUCK
        } else if failing_ms >= ENUM_MS {
            ENUM_FAILING
        } else {
            0
        };
        self.trip
    }
}

/// A trip's condition in words (for the crash record).
pub fn describe(trip: u32) -> &'static str {
    match trip {
        NO_ENUM => "never enumerated: a host reset the bus but the board got no address",
        RESET_STUCK => "a bus reset left unhandled: the USB task isn't running",
        SETUP_STUCK => "a control request left unhandled: the USB task isn't running",
        ENUM_FAILING => "enumeration failing: bus resets again and again, no address",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `samples(t)` every 50 ms for `ms`; the first trip and when (ms).
    fn run(ms: u32, samples: impl Fn(u32) -> Sample) -> Option<(u32, u32)> {
        let mut g = Guard::new();
        (0..=ms / 50).map(|i| i * 50).find_map(|t| {
            let trip = g.step(&Sample {
                now_ms: t,
                ..samples(t)
            });
            (trip != 0).then_some((trip, t))
        })
    }

    #[test]
    fn no_host_never_trips() {
        // A charger or a battery: no bus reset, no SETUP, never addressed or configured, for ten minutes.
        assert_eq!(run(600_000, |_| Sample::default()), None);
    }

    #[test]
    fn normal_enumeration_never_trips() {
        // Reset at 1.0 s, addressed at 1.1 s, configured at 1.3 s; later a SETUP now and then, handled at once.
        let trip = run(120_000, |t| Sample {
            bus_reset: t == 1_000,
            setup: t % 5_000 == 0,
            address: if t >= 1_100 { 5 } else { 0 },
            resets_since_address: u32::from((1_000..1_100).contains(&t)),
            configured_ever: t >= 1_300,
            ..Sample::default()
        });
        assert_eq!(trip, None);
    }

    #[test]
    fn addressed_but_not_configured_never_trips() {
        // A PC's firmware (or a host without a driver) enumerates the board but never configures it.
        let trip = run(120_000, |t| Sample {
            address: if t >= 1_100 { 3 } else { 0 },
            resets_since_address: u32::from((1_000..1_100).contains(&t)),
            ..Sample::default()
        });
        assert_eq!(trip, None);
    }

    #[test]
    fn host_gave_up_trips_after_enum_ms() {
        // A bus reset at 1 s, handled, but the board was never addressed: the host gave up.
        let trip = run(30_000, |t| Sample {
            resets_since_address: u32::from(t >= 1_000),
            ..Sample::default()
        });
        assert_eq!(trip, Some((NO_ENUM, 1_000 + ENUM_MS)));
    }

    #[test]
    fn unhandled_bus_reset_trips() {
        // The USB task never runs: the host's bus reset stays pending.
        let trip = run(30_000, |t| Sample {
            bus_reset: t >= 1_000,
            ..Sample::default()
        });
        assert_eq!(trip, Some((NO_ENUM, 1_000 + ENUM_MS)));
        // After a configured session the stuck reset trips on its own.
        let trip = run(30_000, |t| Sample {
            bus_reset: t >= 1_000,
            address: 7,
            configured_ever: true,
            ..Sample::default()
        });
        assert_eq!(trip, Some((RESET_STUCK, 1_000 + STUCK_MS)));
    }

    #[test]
    fn unhandled_setup_trips_but_a_slow_one_doesnt() {
        let base = Sample {
            address: 7,
            configured_ever: true,
            ..Sample::default()
        };
        let trip = run(30_000, |t| Sample {
            setup: t >= 2_000,
            ..base
        });
        assert_eq!(trip, Some((SETUP_STUCK, 2_000 + STUCK_MS)));
        // Blocking work in thread mode holds a SETUP for 9 s: not a trip.
        let trip = run(30_000, |t| Sample {
            setup: (2_000..11_000).contains(&t),
            ..base
        });
        assert_eq!(trip, None);
    }

    #[test]
    fn failing_enumeration_trips_also_after_a_session() {
        // Configured once; later the host resets the board again and again without addressing it.
        let trip = run(60_000, |t| Sample {
            address: if t < 10_000 { 7 } else { 0 },
            resets_since_address: if t < 10_000 { 0 } else { ((t - 10_000) / 500 + 1).min(6) },
            configured_ever: true,
            ..Sample::default()
        });
        // The fourth reset at 11.5 s, then ENUM_MS.
        assert_eq!(trip, Some((ENUM_FAILING, 11_500 + ENUM_MS)));
        // A single reset after a session (a PC shutting down) never trips.
        let trip = run(120_000, |t| Sample {
            address: if t < 10_000 { 7 } else { 0 },
            resets_since_address: u32::from(t >= 10_000),
            configured_ever: true,
            ..Sample::default()
        });
        assert_eq!(trip, None);
    }

    #[test]
    fn trip_is_latched_and_the_clock_may_wrap() {
        let mut g = Guard::new();
        let start = u32::MAX - 3_000;
        let mut tripped_at = None;
        for i in 0..400u32 {
            let now = start.wrapping_add(i * 50);
            let s = Sample {
                now_ms: now,
                bus_reset: true,
                ..Sample::default()
            };
            if g.step(&s) != 0 && tripped_at.is_none() {
                tripped_at = Some(i * 50);
            }
        }
        assert_eq!(tripped_at, Some(ENUM_MS));
        // Everything fine again: still tripped.
        let fine = Sample {
            now_ms: 30_000,
            address: 3,
            configured_ever: true,
            ..Sample::default()
        };
        assert_eq!(g.step(&fine), NO_ENUM);
        assert_ne!(describe(NO_ENUM), describe(ENUM_FAILING));
    }
}

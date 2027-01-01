// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Audio statistics, written by core 1 and read by core 0 (SPEC §3.5). Plain atomics: no locks between the cores.

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub struct Stats {
    /// CPU cycles of the last rendered buffer, and the most since core 0 last read it.
    pub cycles_last: AtomicU32,
    pub cycles_max: AtomicU32,
    /// Buffers whose DMA transfer had already finished when rendering ended: the codec ran dry.
    pub underruns: AtomicU32,
    /// Events core 0 couldn't queue (queue full).
    pub events_dropped: AtomicU32,
    pub voices_active: AtomicU32,
    /// Bit per part that has a sounding voice.
    pub part_activity: AtomicU32,
    /// Blocks rendered since start.
    pub blocks: AtomicU32,
    /// Core 0's share of the voices (D-16): its cycles per buffer, the most since read; and the most core 1 spent
    /// waiting for core 0 in one buffer.
    pub core0_cycles_max: AtomicU32,
    pub wait_cycles_max: AtomicU32,
    /// Blocks with a non-finite sample (a bug upstream; the synth replaces them with silence).
    pub non_finite: AtomicU32,
}

impl Stats {
    pub const fn new() -> Self {
        Stats {
            cycles_last: AtomicU32::new(0),
            cycles_max: AtomicU32::new(0),
            underruns: AtomicU32::new(0),
            events_dropped: AtomicU32::new(0),
            voices_active: AtomicU32::new(0),
            part_activity: AtomicU32::new(0),
            blocks: AtomicU32::new(0),
            non_finite: AtomicU32::new(0),
            core0_cycles_max: AtomicU32::new(0),
            wait_cycles_max: AtomicU32::new(0),
        }
    }

    /// Core 1, after each buffer.
    pub fn record(&self, cycles: u32, blocks: u32, voices: u32, parts: u32, non_finite: u32) {
        self.cycles_last.store(cycles, Relaxed);
        self.cycles_max.fetch_max(cycles, Relaxed);
        self.blocks.fetch_add(blocks, Relaxed);
        self.voices_active.store(voices, Relaxed);
        self.part_activity.store(parts, Relaxed);
        self.non_finite.store(non_finite, Relaxed);
    }

    /// Core 0: the worst buffer since the last call (and resets it).
    pub fn take_cycles_max(&self) -> u32 {
        self.cycles_max.swap(0, Relaxed)
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

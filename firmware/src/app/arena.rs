// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The firmware's only heap (PLAN M8.10, SF3): a bump allocator over a PSRAM region that the SD task hands it while
//! it decodes one SF3 sample's Ogg Vorbis stream (`rustb-vorbis` needs `alloc`), and takes back after. Outside
//! that there is no region and every allocation fails. Core 1 never allocates (it must not touch the PSRAM, SPEC
//! §3.6): an allocation there fails too, as does one past the region's end. A failed allocation is fatal for
//! `Vec` and the like, so the decoder is opened with a setup budget below the region's size
//! (`Vorbis::open_with_max_setup_bytes`): headers too big for it are an error, not a halt.

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

/// The region (addresses), the next free byte and the start of the last block (so the last block can grow or be
/// given back in place), and the most used since it was set.
pub struct Arena {
    start: AtomicUsize,
    end: AtomicUsize,
    next: AtomicUsize,
    last: AtomicUsize,
    peak: AtomicUsize,
}

impl Arena {
    pub const fn new() -> Self {
        Arena {
            start: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            next: AtomicUsize::new(0),
            last: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// Allocations come from `region` until [`Arena::clear`]. Everything allocated before is forgotten, so the
    /// caller must have dropped it.
    #[cfg(feature = "storage-sd")]
    pub fn set(&self, region: &'static mut [u8]) {
        let start = region.as_mut_ptr() as usize;
        self.end.store(0, Ordering::Relaxed);
        self.start.store(start, Ordering::Relaxed);
        self.next.store(start, Ordering::Relaxed);
        self.last.store(0, Ordering::Relaxed);
        self.peak.store(0, Ordering::Relaxed);
        self.end.store(start + region.len(), Ordering::Release);
    }

    /// No region: every allocation fails. (The caller has dropped what it allocated.)
    #[cfg(feature = "storage-sd")]
    pub fn clear(&self) {
        self.end.store(0, Ordering::Release);
        self.start.store(0, Ordering::Relaxed);
        self.next.store(0, Ordering::Relaxed);
    }

    /// The most bytes in use at once since the region was set.
    #[cfg(feature = "storage-sd")]
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    fn on_core0() -> bool {
        matches!(
            embassy_rp::multicore::current_core(),
            embassy_rp::multicore::CoreId::Core0
        )
    }
}

// SAFETY: blocks are handed out from the region one after another (aligned, never overlapping, inside it); only core
// 0 allocates, from the SD task, so the loads and stores below don't race. A block given back or grown in place is
// only ever the last one.
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let end = self.end.load(Ordering::Acquire);
        if end == 0 || !Self::on_core0() {
            return core::ptr::null_mut();
        }
        let next = self.next.load(Ordering::Relaxed);
        let Some(at) = next.checked_next_multiple_of(layout.align()) else {
            return core::ptr::null_mut();
        };
        match at.checked_add(layout.size()) {
            Some(top) if top <= end => {
                self.next.store(top, Ordering::Relaxed);
                self.last.store(at, Ordering::Relaxed);
                let used = top - self.start.load(Ordering::Relaxed);
                if used > self.peak.load(Ordering::Relaxed) {
                    self.peak.store(used, Ordering::Relaxed);
                }
                at as *mut u8
            }
            _ => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // The last block goes back; the rest stays until the region is set again.
        if ptr as usize == self.last.load(Ordering::Relaxed) {
            self.next.store(ptr as usize, Ordering::Relaxed);
            self.last.store(0, Ordering::Relaxed);
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let at = ptr as usize;
        let end = self.end.load(Ordering::Acquire);
        if at == self.last.load(Ordering::Relaxed)
            && end != 0
            && let Some(top) = at.checked_add(new_size)
            && top <= end
        {
            // The last block grows (or shrinks) where it is.
            self.next.store(top, Ordering::Relaxed);
            let used = top - self.start.load(Ordering::Relaxed);
            if used > self.peak.load(Ordering::Relaxed) {
                self.peak.store(used, Ordering::Relaxed);
            }
            return ptr;
        }
        // SAFETY: as `GlobalAlloc::realloc`'s default: a new block, the old bytes copied, the old block given back.
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
            if !new.is_null() {
                core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
            new
        }
    }
}

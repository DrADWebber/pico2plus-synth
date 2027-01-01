#![no_std]
#![doc = include_str!("../README.md")]

mod bus;
mod chip;
mod clock;
mod crc;
mod embassy;
mod encoding;
mod frame_counter;
mod pid;
mod pio_instance;
mod ram;
pub mod reply;
mod rx_driver;
mod rx_pio;
mod tx_driver;
mod tx_pio;

pub use bus::Pulldown;
pub use bus::pre_stats;
pub use embassy::*;
pub use pio_instance::UsbPioInstance;

/// Fruit Jam diagnostics: the step the driver is in, kept in RAM that a reset doesn't clear, so that after a
/// watchdog reset the firmware can say where it hung. 0 = not in a transaction.
pub mod stage {
    use core::mem::MaybeUninit;
    use core::ptr::addr_of_mut;

    #[unsafe(link_section = ".uninit.usb_stage")]
    static mut STAGE: MaybeUninit<u32> = MaybeUninit::uninit();

    pub const TX_PUSH: u32 = 1;
    pub const PRE_STALL: u32 = 2;
    pub const PRE_PUSH: u32 = 3;
    pub const TX_WAIT: u32 = 4;
    pub const RX: u32 = 5;
    pub const SOF_WAIT: u32 = 6;
    /// Inside a pipe operation (control_in, control_out, request_in, request_out), between transactions.
    pub const PIPE_OP: u32 = 7;
    /// Waiting for the bus lock.
    pub const LOCK_WAIT: u32 = 8;

    #[inline(always)]
    pub(crate) fn set(s: u32) {
        // SAFETY: a plain volatile store to a static only this module touches.
        unsafe { addr_of_mut!(STAGE).cast::<u32>().write_volatile(s) }
    }

    /// The last step recorded (garbage after a power-on; meaningful after a watchdog reset).
    pub fn get() -> u32 {
        // SAFETY: a plain volatile load of a static only this module touches.
        unsafe { addr_of_mut!(STAGE).cast::<u32>().read_volatile() }
    }
}

/// Fruit Jam diagnostics (fruitjam-synth, 26 Nov 2026): how receives end, and the longest stretches with interrupts
/// off, so a board run can show whether replies still lose their EOP and what that costs.
pub mod rx_stats {
    use crate::reply::End;
    use core::sync::atomic::{AtomicU32, Ordering};

    /// Receives that ended by: the detector's EOP, software-seen SE0, a handshake's guard (EOP missed), bytes
    /// stopping (no EOP), overflow/over-long (Babble). Indexed by [`End`] in that order.
    pub static ENDS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
    /// Overflows during which software saw SE0 on the pins at least once (the detector missed a real EOP); the rest
    /// had no SE0 at all (a false start, or a line that never returned to idle through SE0).
    pub static OVERFLOW_WITH_SE0: AtomicU32 = AtomicU32::new(0);
    /// The first four bytes of the last overflowed receive (byte 0 in bits 0..8) and how many bytes it decoded.
    pub static LAST_OVERFLOW: AtomicU32 = AtomicU32::new(0);
    /// See [`LAST_OVERFLOW`].
    pub static LAST_OVERFLOW_LEN: AtomicU32 = AtomicU32::new(0);
    /// DATA packets with the toggle we didn't expect: repeats, i.e. the device missed our ACK to the one before.
    pub static DUPLICATES: AtomicU32 = AtomicU32::new(0);
    /// Interrupt IN polls repeated in the next frame after a garbled reply (`reply::next_poll_us`).
    pub static QUICK_RETRIES: AtomicU32 = AtomicU32::new(0);
    /// The first four bytes and the length of the last invalid reply (not a handshake, not valid DATA).
    pub static LAST_INVALID: AtomicU32 = AtomicU32::new(0);
    /// See [`LAST_INVALID`].
    pub static LAST_INVALID_LEN: AtomicU32 = AtomicU32::new(0);
    /// The longest receive (from waiting for the start to returning), µs.
    pub static MAX_RX_US: AtomicU32 = AtomicU32::new(0);
    /// The longest transaction with interrupts off (token, reply, our ACK), µs.
    pub static MAX_IRQ_OFF_US: AtomicU32 = AtomicU32::new(0);

    /// The end counters, in [`End`] order: EOP by the detector, EOP by software, handshake guard, drained, overflow.
    pub fn ends() -> [u32; 5] {
        core::array::from_fn(|i| ENDS[i].load(Ordering::Relaxed))
    }

    /// Zero every counter and maximum.
    pub fn clear() {
        for c in &ENDS {
            c.store(0, Ordering::Relaxed);
        }
        for c in [
            &OVERFLOW_WITH_SE0,
            &DUPLICATES,
            &QUICK_RETRIES,
            &LAST_INVALID,
            &LAST_INVALID_LEN,
            &LAST_OVERFLOW,
            &LAST_OVERFLOW_LEN,
            &MAX_RX_US,
            &MAX_IRQ_OFF_US,
        ] {
            c.store(0, Ordering::Relaxed);
        }
    }

    #[inline(always)]
    pub(crate) fn note_end(end: End, rx_us: u32) {
        let i = match end {
            End::EopPio => 0,
            End::EopSoftware => 1,
            End::HandshakeGuard => 2,
            End::Drained => 3,
            End::Overflow => 4,
        };
        ENDS[i].fetch_add(1, Ordering::Relaxed);
        MAX_RX_US.fetch_max(rx_us, Ordering::Relaxed);
    }

    #[inline(always)]
    pub(crate) fn note_overflow(bytes: &[u8], n: usize, se0_seen: bool) {
        let mut w = 0u32;
        for (i, b) in bytes.iter().take(4).enumerate() {
            w |= u32::from(*b) << (8 * i);
        }
        LAST_OVERFLOW.store(w, Ordering::Relaxed);
        LAST_OVERFLOW_LEN.store(n as u32, Ordering::Relaxed);
        if se0_seen {
            OVERFLOW_WITH_SE0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline(always)]
    pub(crate) fn note_invalid(bytes: &[u8]) {
        let mut w = 0u32;
        for (i, b) in bytes.iter().take(4).enumerate() {
            w |= u32::from(*b) << (8 * i);
        }
        LAST_INVALID.store(w, Ordering::Relaxed);
        LAST_INVALID_LEN.store(bytes.len() as u32, Ordering::Relaxed);
    }

    #[inline(always)]
    pub(crate) fn note_irq_off(us: u32) {
        MAX_IRQ_OFF_US.fetch_max(us, Ordering::Relaxed);
    }
}

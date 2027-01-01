use crate::pio_instance::UsbPioInstance;
use crate::rx_pio::{
    DECODER_PRIME_OSR, DECODER_PRIME_X, DECODER_TRIGGER, DET_MOV_X, DET_WENT_HIGH, IRQ_RX_ALL, IRQ_RX_EOP,
    IRQ_RX_START, usb_edge_detector_program,
};
use crate::{chip, ram};
use embassy_rp::pio::{
    Common, Config as PioConfig, FifoJoin, LoadedProgram, Pin as PioGpioPin, ShiftConfig, ShiftDirection, StateMachine,
};
use embassy_usb_driver::Speed;

/// Edge-detector state-machine clock for full speed: 8x oversample of 12 Mb/s.
const DET_CLOCK_HZ_FS: u32 = 96_000_000;
/// Edge-detector state-machine clock for low speed: 8x oversample of 1.5 Mb/s.
const DET_CLOCK_HZ_LS: u32 = 12_000_000;

/// Maximum time to wait for SOP after arming RX.
///
/// USB low-/full-speed device turnaround is bounded in bit times (USB 2.0
/// §7.1.18.1). This window is intentionally wider than the nominal turnaround to
/// absorb software arm latency and slightly marginal devices.
const RX_SOP_TIMEOUT_US: u32 = 8;
/// The same for a low-speed device (8 × the bit time; behind a hub, plus the hub's repeater delay).
const RX_SOP_TIMEOUT_US_LS: u32 = 40;

/// Maximum idle gap between decoded bytes once a packet has started.
///
/// A full-speed byte is about 0.67 µs on the wire before bit-stuffing; this
/// timeout gives the PIO decoder/FIFO drain path slack while still terminating
/// malformed packets promptly.
const RX_DRAIN_TIMEOUT_US: u32 = 7;
/// The same at low speed (a byte is about 5.3 µs plus stuffing).
const RX_DRAIN_TIMEOUT_US_LS: u32 = 30;
/// The longest a packet may take to arrive, start to EOP, at either speed: an outer bound only. Each receive is
/// bounded by its buffer's length (`reply::packet_window_us`, Fruit Jam change 26 Nov 2026), far below this.
const RX_MAX_PACKET_US: u32 = 1500;

/// Receive-side state: edge detector on SM1 and NRZI decoder on SM2.
pub(crate) struct RxDriver<'d, PIO: UsbPioInstance> {
    /// Edge-detector state machine. Raises packet-start, EOP, and bit-trigger IRQs.
    det_sm: StateMachine<'d, PIO, 1>,
    /// NRZI decoder state machine. Pushes decoded bytes into RX FIFO.
    dec_sm: StateMachine<'d, PIO, 2>,

    /// Loaded programs, retained so [`Self::set_speed`] can rebuild each state
    /// machine's configuration when the device speed changes.
    edge_loaded: LoadedProgram<'d, PIO>,
    dec_loaded: LoadedProgram<'d, PIO>,

    /// Absolute PIO instruction address of the edge detector's EOP wait loop.
    det_jmp_eop: u16,
    /// The edge detector's `mov x, !isr` and `mov isr, !null` (address, encoding without delay): their delays are
    /// set per bit rate in `set_mode` (Fruit Jam addition, 27 Nov 2026).
    det_mov_x: (u16, u16),
    det_went_high: (u16, u16),
    /// Absolute PIO instruction address of the decoder's `start` label.
    dec_jmp_start: u16,

    /// GPIO_BASE-relative pin number for D+.
    dp_pin: u8,
    /// GPIO_BASE-relative pin number for D-.
    dm_pin: u8,
    /// Timeouts for the current bit rate.
    sop_timeout_us: u32,
    drain_timeout_us: u32,
    /// The current bit rate is low speed (direct, or PRE through a hub).
    ls_rate: bool,
    /// Absolute GPIO numbers of D+ and D- (for reading the pins through SIO: the software SE0 check).
    dp_gpio: u8,
    dm_gpio: u8,
}

/// Result classification for one receive attempt.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum RxPacketStatus {
    /// No packet start was observed before [`RX_SOP_TIMEOUT_US`].
    NoReply,
    /// A packet was observed but was not a valid DATA0/DATA1 packet with good CRC16.
    Invalid,
    /// More decoded bytes arrived than the caller's output buffer could hold.
    Overflow,
    /// A DATA0/DATA1 packet with valid CRC16 was received.
    ValidData,
}

impl<'d, PIO: UsbPioInstance> RxDriver<'d, PIO> {
    /// Load RX programs, configure GPIO input inversion, and initialize for full speed.
    pub(crate) fn init(
        pio_common: &mut Common<'d, PIO>,
        det_sm: StateMachine<'d, PIO, 1>,
        dec_sm: StateMachine<'d, PIO, 2>,
        dp: &PioGpioPin<'d, PIO>,
        dm: &PioGpioPin<'d, PIO>,
        gpio_high_window: bool,
    ) -> Self {
        let (dpn, dmn) = (dp.pin(), dm.pin());
        let (dp_gpio, dm_gpio) = (dpn, dmn);
        let dpn = chip::pio_local_pin(dpn, gpio_high_window);
        let dmn = chip::pio_local_pin(dmn, gpio_high_window);

        // RX SMs only read D+/D-. Sharing the PIO block with TX is safe because
        // IRQ flags do not overlap: TX uses flag 0, RX uses flags 1-4.
        let edge_prog = usb_edge_detector_program();
        let edge_loaded = pio_common.load_program(&edge_prog);
        let det_jmp_eop: u16 = edge_loaded.origin as u16;
        let no_delay = |i: usize| (det_jmp_eop + i as u16, crate::reply::with_delay(edge_prog.code[i], 0));
        let (det_mov_x, det_went_high) = (no_delay(DET_MOV_X), no_delay(DET_WENT_HIGH));
        // The edge detector reads D+ and D- together (`in pins, 2`): they must be adjacent GPIOs.
        assert!(dpn.abs_diff(dmn) == 1, "D+ and D- must be adjacent GPIOs");

        let dec_prog = crate::rx_pio::usb_nrzi_decoder_program();
        let dec_loaded = pio_common.load_program(&dec_prog);
        let dec_jmp_start: u16 = dec_loaded.origin as u16;

        let mut this = Self {
            det_sm,
            dec_sm,
            edge_loaded,
            dec_loaded,
            det_jmp_eop,
            det_mov_x,
            det_went_high,
            dec_jmp_start,
            dp_pin: dpn,
            dm_pin: dmn,
            sop_timeout_us: RX_SOP_TIMEOUT_US,
            drain_timeout_us: RX_DRAIN_TIMEOUT_US,
            ls_rate: false,
            dp_gpio,
            dm_gpio,
        };
        this.set_speed(Speed::Full);
        this
    }

    /// Repoint RX sampling for full-speed or direct-root low-speed signalling.
    ///
    /// Low speed uses D- as logical J, so both the edge detector and decoder swap
    /// which physical line they sample.
    pub(crate) fn set_speed(&mut self, speed: Speed) {
        let low = speed == Speed::Low;
        self.set_mode(low, low);
    }

    /// Bit rate (`ls_rate`: 1.5 Mb/s, else 12 Mb/s) and line polarity (`ls_polarity`: D- is J) separately: a
    /// low-speed device behind a full-speed hub replies at the low-speed rate with full-speed polarity.
    /// (Fruit Jam addition, fruitjam-emu, 24 Nov 2026.)
    pub(crate) fn set_mode(&mut self, ls_rate: bool, ls_polarity: bool) {
        let (low, swap) = (ls_rate, ls_polarity);
        self.ls_rate = low;
        self.sop_timeout_us = if low { RX_SOP_TIMEOUT_US_LS } else { RX_SOP_TIMEOUT_US };
        self.drain_timeout_us = if low {
            RX_DRAIN_TIMEOUT_US_LS
        } else {
            RX_DRAIN_TIMEOUT_US
        };

        // Quiesce both SMs while their pin selectors and clock dividers change.
        self.det_sm.set_enable(false);
        self.dec_sm.set_enable(false);

        let mut detcfg = PioConfig::default();
        detcfg.use_program(&self.edge_loaded, &[]);
        detcfg.clock_divider = crate::clock::pio_clkdiv_for(if low { DET_CLOCK_HZ_LS } else { DET_CLOCK_HZ_FS });
        detcfg.shift_in = ShiftConfig {
            threshold: 8,
            direction: ShiftDirection::Left,
            auto_fill: false,
        };
        // The decoder runs from the PIO clock but only advances on decoder IRQs.
        let mut deccfg = PioConfig::default();
        deccfg.use_program(&self.dec_loaded, &[]);
        deccfg.fifo_join = FifoJoin::RxOnly;
        deccfg.shift_in = ShiftConfig {
            threshold: 8,
            direction: ShiftDirection::Right,
            auto_fill: true,
        };
        self.det_sm.set_config(&detcfg);
        self.dec_sm.set_config(&deccfg);

        // FS: jmp_pin = D-. LS polarity mirrors it. in_pin = the lower of the two (`in pins, 2` reads both).
        let (dpn, dmn) = (self.dp_pin, self.dm_pin);
        let (det_in, det_jmp): (u8, u8) = (dpn.min(dmn), if swap { dpn } else { dmn });
        PIO::REGS.sm(1).pinctrl().modify(|w| w.set_in_base(det_in));
        // When the decoder is triggered after a K→J edge (the edge detector's only resync): at full speed 3 cycles
        // of 8 after the edge is seen, as Pico-PIO-USB; at the low-speed rate 4 (Fruit Jam change, 27 Nov 2026):
        // the edge is seen 0–1 cycle late, so 3 samples at 3–4 of 8 and leaves less room for a late next edge than
        // for an early one (`reply::det_delays`; the PC model in synth-host's tests/usb_rx_model.rs takes about 15
        // times the edge jitter with it; on the board, 2/3/4 cycles made no measurable difference). The delay moves
        // between two instructions of the same loop, so every loop stays 8 cycles.
        let (went, mov_x) = crate::reply::det_delays(low);
        for ((addr, instr), delay) in [(self.det_went_high, went), (self.det_mov_x, mov_x)] {
            PIO::REGS
                .instr_mem(addr as usize)
                .write(|w| w.set_instr_mem(crate::reply::with_delay(instr, delay)));
        }
        PIO::REGS.sm(1).execctrl().modify(|w| w.set_jmp_pin(det_jmp));

        let dec_pin: u8 = if swap { dmn } else { dpn };
        PIO::REGS.sm(2).pinctrl().modify(|w| w.set_in_base(dec_pin));
        PIO::REGS.sm(2).execctrl().modify(|w| w.set_jmp_pin(dec_pin));
        unsafe {
            self.dec_sm.exec_instr(DECODER_PRIME_OSR);
            self.dec_sm.exec_instr(DECODER_PRIME_X);
        }

        self.det_sm.set_enable(true);
        self.dec_sm.set_enable(true);
    }

    /// Arm both RX state machines so the next device packet can be captured.
    ///
    /// Called from RAM-resident transaction paths before transmitting an IN token
    /// or OUT/SETUP packet whose handshake must be caught.
    #[inline(always)]
    pub(crate) fn prepare_for_receive(&mut self) {
        ram::pio_sm_disable::<PIO, 1>();
        ram::pio_sm_restart::<PIO, 1>();
        ram::pio_sm_exec_instr::<PIO, 1>(self.det_jmp_eop);
        ram::pio_sm_enable::<PIO, 1>();
        ram::pio_sm_disable::<PIO, 2>();
        ram::pio_sm_clear_fifos::<PIO, 2>();
        ram::pio_sm_restart::<PIO, 2>();
        ram::pio_sm_exec_instr::<PIO, 2>(self.dec_jmp_start);
        ram::pio_sm_exec_instr::<PIO, 2>(DECODER_PRIME_X);
        PIO::REGS
            .irq()
            .write(|w| w.set_irq((1 << IRQ_RX_START) | (1 << DECODER_TRIGGER)));
        ram::pio_sm_enable::<PIO, 2>();
    }

    /// Clear stale RX IRQ flags after the host token is on the wire.
    #[inline(always)]
    pub(crate) fn start_receive(&mut self) {
        PIO::REGS.irq().write(|w| w.set_irq(IRQ_RX_ALL));
    }

    /// Wait (at most `max_us`) until the line is no longer in SE0: the end of an EOP (Fruit Jam addition, 26 Nov
    /// 2026; the handshake's turnaround counts from there).
    #[inline(always)]
    pub(crate) fn wait_se0_end(&self, max_us: u32) {
        let t = ram::now_us();
        // Both inputs are inverted: SE0 (both lines low) reads as both high.
        while crate::chip::gpio_both_high(self.dp_gpio, self.dm_gpio) {
            if ram::now_us().wrapping_sub(t) > max_us {
                break;
            }
        }
    }

    /// Catch and classify the device's reply after [`start_receive`](Self::start_receive).
    ///
    /// Decoded bytes are copied into `out` as `[SYNC, PID, payload..., CRC16]`.
    /// The CRC16 is updated as bytes arrive; when EOP is observed, a valid
    /// DATA0/DATA1 packet can be ACKed immediately by the caller. Overflowed
    /// packets are never reported as valid, preventing ACK of truncated DATA.
    ///
    /// Fruit Jam changes (26 Nov 2026), so a missed EOP never keeps interrupts off for long:
    /// - a handshake (SYNC + ACK/NAK/STALL) is returned at most `reply::handshake_guard_us` after its PID byte,
    ///   EOP or not (reported as `Invalid` with 2 bytes, as before);
    /// - at the low-speed rate, SE0 seen on the pins by software (twice in a row) also ends the packet;
    /// - the whole receive is bounded by `reply::packet_window_us(out.len())` (Overflow, which callers report as
    ///   Babble) instead of 1.5 ms;
    /// - how each receive ended is counted in `rx_stats`.
    // One copy in RAM shared by every caller (it was inlined into five, +4 KB of SRAM: 26 Nov 2026).
    #[unsafe(link_section = ".data.ram_func")]
    #[inline(never)]
    pub(crate) fn receive(&mut self, out: &mut [u8]) -> (usize, RxPacketStatus) {
        crate::stage::set(crate::stage::RX);
        let mut got_start = false;
        let tw = ram::now_us();
        while ram::now_us().wrapping_sub(tw) < self.sop_timeout_us {
            if PIO::REGS.irq().read().irq() & (1 << IRQ_RX_START) != 0 {
                got_start = true;
                break;
            }
        }
        if !got_start {
            return (0, RxPacketStatus::NoReply);
        }

        let ls = self.ls_rate;
        let window_us = crate::reply::packet_window_us(out.len(), ls).min(RX_MAX_PACKET_US);
        let guard_us = crate::reply::handshake_guard_us(ls);
        let (dp_gpio, dm_gpio) = (self.dp_gpio, self.dm_gpio);
        let mut idx = 0usize;
        let mut overflowed = false;
        let mut crc: u16 = 0xffff; // running USB-CRC16 residual (no final XOR)
        let mut td = ram::now_us();
        let t0 = td;
        // When the handshake's PID byte arrived (a handshake is complete without its EOP).
        let mut handshake_at: Option<u32> = None;
        // Software SE0 check (low-speed rate only): consecutive reads with both lines low, and whether any was seen.
        let mut se0_run = 0u32;
        let mut se0_seen = false;
        loop {
            let now = ram::now_us();
            // Absolute limits (Fruit Jam addition): without an EOP (a cut-off packet, noise) the decoder keeps
            // producing bytes from the idle line for ever, and each one resets the idle timeout below — with
            // interrupts off. No reply is longer than the buffer, nor takes longer than such a packet would.
            if idx > out.len() + 4 || now.wrapping_sub(t0) > window_us {
                let n = idx.min(out.len());
                crate::rx_stats::note_overflow(&out[..n], idx, se0_seen);
                crate::rx_stats::note_end(crate::reply::End::Overflow, now.wrapping_sub(tw));
                return (n, RxPacketStatus::Overflow);
            }
            if let Some(w) = ram::pio_sm_try_pull_rx::<PIO, 2>() {
                let b = (w >> 24) as u8;
                if idx < out.len() {
                    out[idx] = b;
                } else {
                    overflowed = true;
                }
                if idx >= 2 {
                    // Inline table CRC update over the RAM-resident table (no flash call).
                    crc = crate::crc::crc16_update(crc, b);
                }
                idx += 1;
                td = ram::now_us();
                if idx == 2 && out.len() >= 2 && crate::reply::classify(&out[..2]) == crate::reply::Early::Handshake {
                    handshake_at = Some(td);
                }
                continue;
            }
            // The FIFO is empty: is the packet over?
            let mut end = None;
            if PIO::REGS.irq().read().irq() & (1 << IRQ_RX_EOP) != 0 {
                end = Some(crate::reply::End::EopPio);
            } else if ls {
                // Both inputs are inverted: SE0 (both lines low) reads as both high.
                if crate::chip::gpio_both_high(dp_gpio, dm_gpio) {
                    se0_seen = true;
                    se0_run += 1;
                    if se0_run >= 2 {
                        end = Some(crate::reply::End::EopSoftware);
                    }
                } else {
                    se0_run = 0;
                }
            }
            if end.is_none()
                && let Some(t) = handshake_at
                && now.wrapping_sub(t) > guard_us
            {
                end = Some(crate::reply::End::HandshakeGuard);
            }
            if let Some(end) = end {
                if end == crate::reply::End::HandshakeGuard {
                    // The handshake is complete; whatever the decoder made of the line after it is not part of it.
                    crate::rx_stats::note_end(end, ram::now_us().wrapping_sub(tw));
                    return (2, RxPacketStatus::Invalid);
                }
                let n = idx.min(out.len());
                crate::rx_stats::note_end(end, ram::now_us().wrapping_sub(tw));
                if overflowed {
                    return (n, RxPacketStatus::Overflow);
                }
                // DATA0/DATA1 are the only device-emitted PIDs the host ACKs on LS/FS
                // bulk/interrupt/control-IN. Handshakes (ACK/NAK/STALL) are terminal.
                // Iso IN also uses DATA0/1 but MUST NOT be handshaken — if iso support
                // is added, use a separate no-ACK receive path.
                let valid_data = n >= 4
                    && crc == crate::crc::USB_CRC16_RESIDUE
                    && (out[1] == crate::pid::USB_PID_DATA0 || out[1] == crate::pid::USB_PID_DATA1);
                let status = if valid_data {
                    RxPacketStatus::ValidData
                } else {
                    RxPacketStatus::Invalid
                };
                return (n, status);
            }
            if now.wrapping_sub(td) > self.drain_timeout_us && handshake_at.is_none() {
                crate::rx_stats::note_end(crate::reply::End::Drained, now.wrapping_sub(tw));
                let status = if overflowed {
                    RxPacketStatus::Overflow
                } else {
                    RxPacketStatus::Invalid
                };
                return (idx.min(out.len()), status);
            }
        }
    }
}

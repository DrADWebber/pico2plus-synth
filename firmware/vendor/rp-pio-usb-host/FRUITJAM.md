Copied from fruitjam-emu `firmware/vendor/rp-pio-usb-host/`, 25 Nov 2026 (DECISIONS D-19): the whole crate, with the changes below.

# Changes made in fruitjam-emu

A copy of `rp-pio-usb-host` 0.1.0 (MIT, https://github.com/gnosek/rp-pio-usb-host), taken from crates.io on
24 Nov 2026. The Fruit Jam's USB-A ports sit behind a full-speed hub (CH334F), and most keyboards and mice are
low-speed, which 0.1.0 doesn't support behind a hub. Added, following Pico-PIO-USB's `send_pre`:

- `encoding::build_pre`: SYNC + PRE (0x3C) at full speed with no EOP, then idle J.
- `TxDriver::transmit_pre`: send PRE, let the player stall holding J (the hub-setup idle), switch SM0 to the
  low-speed clock, send the ordinary packet (full-speed polarity, low-speed rate), switch back.
- `RxDriver::set_mode`: low-speed rate with full-speed polarity, and timeouts for the low-speed rate.
- `Bus::set_pre` / `Bus::send`: PRE mode for a transaction; the ACK after IN data goes through PRE too.
- `PioUsbAllocator::alloc_pipe`: accepts a low-speed split (behind a full-speed hub) as a PRE pipe.
- `TX_WAIT_TIMEOUT_US` raised to 120 µs (a full low-speed packet takes ~70 µs).
- Each PRE transaction starts right after an SOF at a 1 ms frame boundary (`Bus::sof_now`, called by
  `PioPipe::lock_bus`), as Pico-PIO-USB does: without it the keyboard never answered (a long low-speed transaction
  crossing the hub's end-of-frame window).
- After the PRE the bus is released and re-driven from the player's start slot; the ACK to low-speed data waits
  2 µs of turnaround first (as Pico-PIO-USB).
- Every transaction (token, reply, handshake) runs with interrupts off (`critical_section` in `in_reply` and
  `transmit_and_check_ack`), as Pico-PIO-USB and the open upstream PR #2 do: interrupts in the middle made replies
  get missed or ACKed late.
- Bounded waits: the TX FIFO pushes time out; `RxDriver::receive` has an absolute cap (buffer length + 4 bytes,
  1.5 ms). Both used to be able to spin for ever with interrupts off (seen on the board: a reply without a
  detectable EOP made the decoder produce bytes for ever).
- Interrupt/bulk pipes poll at most every 8 ms (bInterval capped): a keyboard polled every ~50 ms lost quick taps.
  (Replaced in fruitjam-synth, 26 Nov 2026: see below.)
- Diagnostics: `pre_stats` (reply counters), `stage` (the step the driver is in, kept across a watchdog reset),
  `Bus::loopback` (decode our own signal).

Seen working 24 Nov 2026: a Dell KB216 (low-speed) through the CH334F, 735 reports in 90 s of typing, 7 errors
(all retried). Open: some quick key taps are lost (the polling rhythm); occasional replies without a detectable EOP.

# Changes made in fruitjam-synth (26 Nov 2026, PLAN M8.18)

The keyboard logged `PipeError(Babble)` steadily while idle: a reply whose EOP the receiver didn't see was decoded
from the idle line until the 1.5 ms cap, with interrupts off. Changes (to port back to fruitjam-emu):

- `src/reply.rs` (new, pure, tested on the PC by fruitjam-synth `crates/synth-host/tests/usb_reply.rs`):
  `classify` (SYNC + ACK/NAK/STALL = complete handshake), `packet_window_us` (the longest a reply fitting the
  buffer can take), `handshake_guard_us` (6 bit times), `End` (why a receive ended).
- `RxDriver::receive`: a handshake is returned at most 4 µs (low speed) after its PID byte even without an EOP
  (as Pico-PIO-USB's `pio_usb_bus_wait_handshake` reads just two bytes); at the low-speed rate, SE0 read twice in a
  row on the pins through SIO also ends a packet; the receive is bounded by `packet_window_us(out.len())` instead of
  1.5 ms. `RxDriver` keeps `ls_rate` and the absolute D+/D- GPIOs; `chip::gpio_input_level` is `#[inline(always)]`
  (RAM code).
- `Bus::in_once` receives into `out.len() + 4` bytes (so a keyboard's window is 87 µs, not 1.5 ms).
- `Bus::set_speed` clears `pre` (RX was left in full-speed mode while `pre` stayed set after a reconnect).
- `pre_stats`: 8 kinds, the 8th Babble (overflows used to be counted by their PID, mostly as NAK); `clear()`.
- `rx_stats` (lib.rs, new): receive ends by kind, overflows with SE0 seen, the last overflow's first bytes, the
  longest receive and the longest interrupts-off transaction (`in_reply`, `transmit_and_check_ack`).
- `PioPipe::request_in`: interrupt pipes poll on a fixed rhythm of bInterval from poll start to poll start, kept
  across calls (`last_poll`), never faster; the 8 ms cap for PRE pipes is gone.

- Later the same day: the ACK after low-speed DATA (PRE) waits for the device's SE0 to end (`RxDriver::wait_se0_end`,
  ≤ 3 µs), then 3 µs; `rx_stats::DUPLICATES` (toggle repeats = ACK missed), `LAST_INVALID`.

# Changes made in fruitjam-synth (27 Nov 2026, PLAN M8.18: garbled low-speed DATA)

To port back to fruitjam-emu (the 26 Nov test switches `LS_SAMPLE_DELAY`/`keys phase` and `OLD_TURNAROUND`/`keys
turnaround` are gone again: the decoder's sampling delay made no difference, and the old and new turnaround both
gave ~2–3 repeats per 8,700 reports; the new one is kept):

- `src/rx_pio.rs`, edge detector: the SE0 check reads D+ and D- at the same instant. Pico-PIO-USB's `in pins, 1`
  (one line) followed a cycle later by `jmp pin` (the other) took a K bit ending between the two reads for an SE0
  and ended the packet early. Now `mov isr, !null` / `in pins, 2` / `mov x, !isr` / `jmp !x eop` (same count and
  timing; X is zero only for SE0). `in_base` is the lower of D+/D- for both polarities; `RxDriver::init` asserts
  that they are adjacent GPIOs. `DET_MOV_X`, `DET_WENT_HIGH`: offsets of the two delayed instructions.
- `src/rx_driver.rs` `set_mode`: at the low-speed rate the detector triggers the decoder 4 cycles after a K→J edge
  (delays 2 + 0 instead of 1 + 1; full speed unchanged), patched into instruction memory per mode.
- `src/reply.rs` (pure, tested by fruitjam-synth `crates/synth-host/tests/usb_rx_model.rs`, a cycle model of both
  state machines): `det_delays`, `with_delay`, `det_eop_x`; and `next_poll_us`/`MAX_QUICK_RETRIES` (tested in
  `usb_reply.rs`).
- `src/chip.rs` `gpio_both_high`: the software SE0 checks (`receive`, `wait_se0_end`) read both lines in one read.
- `src/bus.rs` `in_once` records whether the reply was garbled (bad CRC, cut off, Babble, none); `take_garbled`.
  `src/embassy.rs` `request_in`: an interrupt pipe then polls again in the next frame (at most 3 times in a row)
  instead of a whole interval later, and a Babble there is retried the same way rather than returned.
- `rx_stats`: `LAST_INVALID` keeps 16 bytes (`[AtomicU32; 4]`); `QUICK_RETRIES`.

Measured on the board (Dell KB216 through the CH334F, `keys idle 2`): DATA failures 0.8–1.0 % before (5 % on 26 Nov),
0.08–0.6 % after (it drifts from run to run); what is left is in the hub's own output (a raw capture of the pins showed a 1–2 sample SE0 and then
~8 bit times of idle J in the middle of the reply, the data in between missing), which the quick retry covers.

Worth offering upstream once tidied.

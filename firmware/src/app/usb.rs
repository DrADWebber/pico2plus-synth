// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB (SPEC §10): MIDI in and out, the device's tasks, the USB drive (MSC) and the USB keyboard.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicBool;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering;

#[cfg(feature = "storage-sd")]
use embassy_executor::Spawner;
use embassy_futures::join::join;
#[cfg(feature = "storage-sd")]
use embassy_time::Duration;
use embassy_time::Timer;
use embassy_usb::class::cdc_acm::{Receiver, Sender};
use embassy_usb::class::midi::{Receiver as MidiReceiver, Sender as MidiSender};
use heapless::spsc::Consumer;
use pico2plus_synth_firmware::crash;
use synth_core::event::EventKind;
use synth_core::midi::parser::{MidiMessage, MidiParser};
use synth_core::midi::usb as midi_usb;

use crate::console::{Out, serial_in, serial_out};
#[cfg(feature = "storage-sd")]
use crate::layout::MSC_BLOCKS;
#[cfg(feature = "storage-sd")]
use crate::layout::MSC_BUF_AT;
#[cfg(feature = "storage-sd")]
use crate::sd::CARD_BLOCKS;
#[cfg(feature = "storage-sd")]
use crate::sd::USB_DISK;
#[cfg(feature = "storage-sd")]
use crate::sd::card;
#[cfg(feature = "storage-sd")]
use crate::sd::lent;
use crate::{board, drums, library::send, player::midi_bytes, sf2_player::SF_LIVE, sf2_player::SF_LIVE_IN};
#[cfg(feature = "board-fruitjam")]
use pico2plus_synth_firmware::board_ram::FruitJamRam;
#[cfg(feature = "usb-host")]
use pico2plus_synth_firmware::hal::Keyboard as _;

/// USB MIDI in's parser (its SysEx buffer) and the MIDI file task's player, in the PSRAM for the same reason.
#[unsafe(link_section = ".psram_bss")]
static mut MIDI_IN_PARSER: MaybeUninit<MidiParser> = MaybeUninit::uninit();

/// The menu's keys: the console's `key` and the buttons' (no USB keyboard on this board).
/// The menu's keys: the USB keyboard's, the console's `key` and the buttons' (one queue, `ui_screen` reads it).
#[cfg(feature = "usb-host")]
pub(crate) const KEY_PRESSES: &pico2plus_synth_firmware::hal::KeyQueue =
    <board::Keyboard as pico2plus_synth_firmware::hal::Keyboard>::PRESSES;
#[cfg(not(feature = "usb-host"))]
pub static KEY_PRESSES: embassy_sync::channel::Channel<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    (synth_core::ui::keys::Key, synth_core::ui::keys::Mods),
    16,
> = embassy_sync::channel::Channel::new();

/// USB MIDI in → parser → events for core 1. Also echoed on the console (PLAN M0.5, temporary); clock and active
/// sensing aren't echoed (a DAW sends clock 24 times per beat).
async fn midi_in(rx: &mut MidiReceiver<'static, board::UsbDriver>) -> ! {
    let mut buf = [0u8; 64];
    // SAFETY: only this task touches it; spawned only with the PSRAM up (plain data: see GEN_COMPOSER).
    let parser = unsafe { (*addr_of_mut!(MIDI_IN_PARSER)).write(MidiParser::new()) };
    loop {
        rx.wait_connection().await;
        while let Ok(n) = rx.read_packet(&mut buf).await {
            for bytes in midi_usb::packets(&buf[..n]) {
                for &b in bytes {
                    let Some(m) = parser.push(b) else {
                        continue;
                    };
                    if drums::PLAYING.load(Ordering::Relaxed) && drums_midi(&m) {
                        // Taken by the drum machine (its clock, channel 10).
                    } else if SF_LIVE.load(Ordering::Relaxed) {
                        if let Some(b) = midi_bytes(&m) {
                            let _ = SF_LIVE_IN.try_send(b);
                        }
                    } else if let Some(kind) = EventKind::from_midi(&m) {
                        send(kind);
                    }
                    if !matches!(m, MidiMessage::Clock | MidiMessage::ActiveSensing) {
                        let _ = write!(Out, "midi");
                        for x in bytes {
                            let _ = write!(Out, " {x:02X}");
                        }
                        let _ = write!(Out, "  {m:?}\r\n");
                    }
                }
            }
        }
    }
}

/// USB MIDI in while the drum machine plays (PLAN M8.30): MIDI clock goes to its sequencer, notes and controllers on
/// channel 10 to its kit; true if taken (the rest goes where it always does).
fn drums_midi(m: &MidiMessage) -> bool {
    use synth_core::event::ClockEvent;
    let clock = match m {
        MidiMessage::Clock => Some(ClockEvent::Tick),
        MidiMessage::Start => Some(ClockEvent::Start),
        MidiMessage::Stop => Some(ClockEvent::Stop),
        MidiMessage::Continue => Some(ClockEvent::Continue),
        _ => None,
    };
    if let Some(c) = clock {
        let _ = drums::CLOCK_IN.try_send(c);
        return true;
    }
    use synth_core::kit::play::{LiveTo, live_route};
    match midi_bytes(m) {
        Some((status, d1, d2)) if status & 0x0F == 9 && status & 0xF0 != 0xC0 => {
            // Notes to the pads' synth (in an interrupt, just ahead of core 1), controllers to it and the pattern's.
            match live_route(status) {
                LiveTo::Pads => {
                    let _ = drums::PADS_IN.try_send((status, d1, d2));
                }
                LiveTo::Both => {
                    let _ = drums::PADS_IN.try_send((status, d1, d2));
                    let _ = SF_LIVE_IN.try_send((status, d1, d2));
                }
                LiveTo::Nowhere => {}
            }
            true
        }
        _ => false,
    }
}

/// Core 0: the sequencer's MIDI real-time bytes (clock, start, stop) out on USB MIDI (`clock on`).
pub(crate) async fn midi_out(
    tx: &mut MidiSender<'static, board::UsbDriver>,
    from_core1: &mut Consumer<'static, u8>,
) -> ! {
    loop {
        tx.wait_connection().await;
        loop {
            match from_core1.dequeue().or_else(|| drums::MIDI_OUT.try_receive().ok()) {
                // USB-MIDI: cable 0, CIN 0xF (single byte).
                Some(b) => {
                    if tx.write_packet(&[0x0F, b, 0, 0]).await.is_err() {
                        break;
                    }
                }
                None => Timer::after_micros(500).await,
            }
        }
    }
}

/// The SD card's USB mass-storage function (PLAN M8.8): SCSI over bulk-only transport; its endpoints.
#[cfg(feature = "storage-sd")]
#[inline(always)]
pub(crate) fn msc_function(builder: &mut embassy_usb::Builder<'static, board::UsbDriver>) -> (UsbOut, UsbIn) {
    let mut func = builder.function(MSC_CLASS, MSC_SUBCLASS_SCSI, MSC_PROTOCOL_BOT);
    let mut iface = func.interface();
    let iface_n = iface.interface_number();
    let mut alt = iface.alt_setting(MSC_CLASS, MSC_SUBCLASS_SCSI, MSC_PROTOCOL_BOT, None);
    let eps = (alt.endpoint_bulk_out(None, 64), alt.endpoint_bulk_in(None, 64));
    drop(func);
    // SAFETY: `main` calls this once, so this static is written and borrowed once, for the rest of the program.
    let control = unsafe { (*addr_of_mut!(MSC_CONTROL)).write(MscControl { iface: iface_n }) };
    builder.handler(control);
    eps
}

#[cfg(feature = "usb-host")]
/// The USB keyboard's bus (PLAN M8.18; the board's USB host). Written once in `start_usb_keyboard`.
static mut USB_HOST_BUS: MaybeUninit<board::UsbHostBus> = MaybeUninit::uninit();

#[cfg(feature = "usb-host")]
/// The USB keyboard on the USB-A ports (PLAN M8.18, D-19): their 5 V on and the USB host (`board::UsbHostParts`),
/// and its tasks on core 0's executor. Its presses go to `KEY_PRESSES` (`hal::Keyboard::PRESSES`).
pub(crate) fn start_usb_keyboard(spawner: &Spawner, parts: board::UsbHostParts, ram: FruitJamRam) {
    // Through the console's `Out` (which writes past the ring's wrap).
    board::Keyboard::set_log(|s| {
        let _ = Out.write_str(s);
    });
    // SAFETY: called once, from `main`; the bus is written here before anything borrows it, and lives for ever.
    let bus: &'static board::UsbHostBus = unsafe { (*addr_of_mut!(USB_HOST_BUS)).write(parts.start()) };
    if let Ok(t) = usb_idle(bus, ram) {
        spawner.spawn(t);
    }
    if let Ok(t) = usb_host(bus, ram) {
        spawner.spawn(t);
    }
    if let Ok(t) = usb_key_repeat(ram) {
        spawner.spawn(t);
    }
    board::Keyboard::start_keep_alive_tick();
}

#[cfg(feature = "usb-host")]
#[embassy_executor::task]
async fn usb_idle(bus: &'static board::UsbHostBus, ram: FruitJamRam) {
    let _ = ram;
    board::Keyboard::idle(bus).await;
}

#[cfg(feature = "usb-host")]
#[embassy_executor::task]
pub(crate) async fn usb_host(bus: &'static board::UsbHostBus, ram: FruitJamRam) {
    let _ = ram;
    board::Keyboard::run(bus).await;
}

#[cfg(feature = "usb-host")]
#[embassy_executor::task]
async fn usb_key_repeat(ram: FruitJamRam) {
    let _ = ram;
    board::Keyboard::repeat().await;
}

#[embassy_executor::task]
pub(crate) async fn usb_task(mut usb: embassy_usb::UsbDevice<'static, board::UsbDriver>) {
    // `crash test usb`: USB left idle (the pull-up on, nothing handled), so a host's bus reset trips the USB guard.
    if crash::early_test() == crash::EARLY_TEST_USB {
        core::future::pending::<()>().await;
    }
    usb.run().await;
}

#[embassy_executor::task]
pub(crate) async fn serial_task(
    mut tx: Sender<'static, board::UsbDriver>,
    mut rx: Receiver<'static, board::UsbDriver>,
) {
    join(serial_out(&mut tx), serial_in(&mut rx)).await;
}

#[embassy_executor::task]
pub(crate) async fn midi_in_task(mut rx: MidiReceiver<'static, board::UsbDriver>) {
    midi_in(&mut rx).await;
}

#[embassy_executor::task]
pub(crate) async fn midi_out_task(
    mut tx: MidiSender<'static, board::UsbDriver>,
    mut from_core1: Consumer<'static, u8>,
) {
    midi_out(&mut tx, &mut from_core1).await;
}

/// USB mass storage (PLAN M8.8): class, subclass (SCSI transparent) and protocol (bulk-only transport).
#[cfg(feature = "storage-sd")]
const MSC_CLASS: u8 = 0x08;
#[cfg(feature = "storage-sd")]
const MSC_SUBCLASS_SCSI: u8 = 0x06;
#[cfg(feature = "storage-sd")]
const MSC_PROTOCOL_BOT: u8 = 0x50;

#[cfg(feature = "storage-sd")]
type UsbOut = <board::UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointOut;
#[cfg(feature = "storage-sd")]
type UsbIn = <board::UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointIn;

/// Runs `f`, polling it in a loop for up to 300 µs before waiting the usual way: a packet of a transfer under way
/// comes within microseconds, and the round trip through the interrupt, the waker and the executor cost more than
/// the packet itself (USB mass storage, PLAN M8.8).
#[cfg(feature = "storage-sd")]
async fn soon<F: core::future::Future>(f: F) -> F::Output {
    use core::task::{Context, Poll, Waker};
    let mut f = core::pin::pin!(f);
    let t0 = embassy_time::Instant::now();
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
        if t0.elapsed() > Duration::from_micros(300) {
            return f.await;
        }
    }
}

/// What the PC asked of the lent card (for the console's `sd`): per direction (0 read, 1 write) commands, blocks,
/// and microseconds in card calls and in whole commands (the rest is USB).
#[cfg(feature = "storage-sd")]
pub(crate) struct MscStats([[AtomicU32; 4]; 2]);

#[cfg(feature = "storage-sd")]
pub(crate) static MSC_STATS: MscStats = MscStats([const { [const { AtomicU32::new(0) }; 4] }; 2]);

#[cfg(feature = "storage-sd")]
impl MscStats {
    fn add(&self, dir: usize, blocks: u32, card_us: u64, total_us: u64) {
        if let Some(s) = self.0.get(dir) {
            let values = [1, blocks, card_us as u32, total_us as u32];
            for (a, v) in s.iter().zip(values) {
                a.fetch_add(v, Ordering::Relaxed);
            }
        }
    }

    /// "usb: read 12 commands, 1536 blocks, 0.4 s on the card of 1.0 s; write …".
    pub(crate) fn write_to(&self, w: &mut impl core::fmt::Write) -> core::fmt::Result {
        if self.0.iter().all(|s| s[0].load(Ordering::Relaxed) == 0) {
            return Ok(());
        }
        for (name, s) in ["; usb: read", ", write"].iter().zip(&self.0) {
            let [n, blocks, card, total] = s.each_ref().map(|a| a.load(Ordering::Relaxed));
            let kb_s = u64::from(blocks) * 512 * 1_000 / 1024 / u64::from(total.max(1) / 1_000).max(1);
            write!(
                w,
                "{name} {n} commands, {blocks} blocks, card {} ms of {} ms ({kb_s} KB/s)",
                card / 1_000,
                total / 1_000
            )?;
        }
        Ok(())
    }
}

/// The class requests of bulk-only transport: Get Max LUN (one drive: 0) and the mass-storage reset.
#[cfg(feature = "storage-sd")]
struct MscControl {
    iface: embassy_usb::types::InterfaceNumber,
}

#[cfg(feature = "storage-sd")]
static mut MSC_CONTROL: MaybeUninit<MscControl> = MaybeUninit::uninit();

#[cfg(feature = "storage-sd")]
impl MscControl {
    fn ours(&self, req: &embassy_usb::control::Request) -> bool {
        use embassy_usb::control::{Recipient, RequestType};
        (req.request_type, req.recipient, req.index) == (RequestType::Class, Recipient::Interface, self.iface.0 as u16)
    }
}

/// The PC has configured the board (USB is up): the power-up's card work waits for it (PLAN M8.24, `start_wait`).
#[cfg(feature = "storage-sd")]
pub(crate) static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "storage-sd")]
impl embassy_usb::Handler for MscControl {
    fn configured(&mut self, configured: bool) {
        USB_CONFIGURED.store(configured, Ordering::Relaxed);
        crash::usb_configured(configured);
    }

    // The USB guard (`crash::watch_usb`) counts the bus resets without an address in between.
    fn reset(&mut self) {
        crash::usb_reset();
    }

    fn addressed(&mut self, _addr: u8) {
        crash::usb_addressed();
    }

    fn control_out(
        &mut self,
        req: embassy_usb::control::Request,
        _data: &[u8],
    ) -> Option<embassy_usb::control::OutResponse> {
        use embassy_usb::control::OutResponse;
        if !self.ours(&req) {
            return None;
        }
        Some(if req.request == 0xFF {
            OutResponse::Accepted
        } else {
            OutResponse::Rejected
        })
    }

    fn control_in<'a>(
        &'a mut self,
        req: embassy_usb::control::Request,
        buf: &'a mut [u8],
    ) -> Option<embassy_usb::control::InResponse<'a>> {
        use embassy_usb::control::InResponse;
        if !self.ours(&req) {
            return None;
        }
        match (req.request, buf.first_mut()) {
            (0xFE, Some(b)) => {
                *b = 0;
                Some(InResponse::Accepted(&buf[..1]))
            }
            _ => Some(InResponse::Rejected),
        }
    }
}

#[cfg(feature = "storage-sd")]
/// The SD card as a USB drive (PLAN M8.8): reads the PC's commands, answers them with `synth_core::msc`, and moves
/// blocks between the card and the PC while the card is lent (`USB_DISK`); otherwise the PC sees a drive with no
/// medium in it (like a card reader without a card). A block at a time (512 bytes: 8 packets).
#[embassy_executor::task]
pub(crate) async fn msc_task(mut out: UsbOut, mut inp: UsbIn, ram: FruitJamRam) {
    let _ = ram;
    use embassy_time::Instant;
    use embassy_usb::driver::{Endpoint, EndpointIn, EndpointOut};
    use embedded_sdmmc::Block;
    use pico2plus_synth_firmware::drivers::sd;
    use synth_core::msc::{Action, Cbw, Scsi, Status, csw};
    let mut scsi = Scsi::new();
    let mut packet = [0u8; 64];
    // SAFETY: the buffer region is above LOAD_MAX and below the player area, its own, 4 KB aligned; only this task
    // uses it; each block is written (a valid `Block`) before the slice is made.
    let buf: &mut [Block] = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + MSC_BUF_AT) as *mut Block;
        for i in 0..MSC_BLOCKS {
            p.add(i).write(Block::new());
        }
        core::slice::from_raw_parts_mut(p, MSC_BLOCKS)
    };
    loop {
        out.wait_enabled().await;
        let n = match out.read(&mut packet).await {
            Ok(n) => n,
            Err(_) => continue,
        };
        let Some(cbw) = packet.get(..n).and_then(Cbw::parse) else {
            continue;
        };
        let blocks = USB_DISK
            .load(Ordering::Acquire)
            .then(|| CARD_BLOCKS.load(Ordering::Relaxed));
        let mut reply = [0u8; 36];
        let mut status = Status::Passed;
        let mut moved = 0u32;
        match scsi.command(&cbw.cb, blocks, &mut reply) {
            Action::Reply(len) => {
                let len = len.min(cbw.length as usize);
                if len > 0 && inp.write(reply.get(..len).unwrap_or(&[])).await.is_ok() {
                    moved = len as u32;
                }
            }
            Action::Read { lba, blocks } => {
                // A piece at a time: the card call, then its packets. After a failure the rest are zeros (the PC
                // still gets its bytes) and the command fails.
                let t0 = Instant::now();
                let mut card_us = 0;
                let mut i = 0;
                while i < blocks {
                    let k = (blocks - i).min(MSC_BLOCKS as u32) as usize;
                    let piece = buf.get_mut(..k).unwrap_or(&mut []);
                    let t = Instant::now();
                    let ok =
                        status == Status::Passed && lent().is_some_and(|vm| sd::lent_read(vm, lba + i, piece).is_ok());
                    card_us += t.elapsed().as_micros();
                    if !ok {
                        piece.iter_mut().for_each(|b| b.contents = [0; 512]);
                        status = Status::Failed;
                    }
                    for b in piece.iter() {
                        for chunk in b.contents.chunks(64) {
                            let _ = soon(inp.write(chunk)).await;
                        }
                    }
                    i += k as u32;
                    moved += k as u32 * 512;
                }
                MSC_STATS.add(0, blocks, card_us, t0.elapsed().as_micros());
            }
            Action::Write { lba, blocks } => {
                // One run for the whole command (the SD bus: ACMD23 + one CMD25), fed a piece at a time as the
                // packets come; its end (CMD12 and the card's status) decides the command's status. After a failure
                // the rest of the data is read and dropped.
                let t0 = Instant::now();
                let mut ok = lent().is_some_and(|vm| sd::lent_write_begin(vm, lba, blocks).is_ok());
                let mut card_us = t0.elapsed().as_micros();
                let mut i = 0;
                while i < blocks {
                    let k = (blocks - i).min(MSC_BLOCKS as u32) as usize;
                    let piece = buf.get_mut(..k).unwrap_or(&mut []);
                    for b in piece.iter_mut() {
                        for chunk in b.contents.chunks_mut(64) {
                            let _ = soon(out.read(chunk)).await;
                        }
                    }
                    let t = Instant::now();
                    ok = ok && lent().is_some_and(|vm| sd::lent_write(vm, lba + i, piece).is_ok());
                    card_us += t.elapsed().as_micros();
                    i += k as u32;
                    moved += k as u32 * 512;
                }
                let t = Instant::now();
                let ended = card().is_some_and(|vm| sd::lent_write_end(vm).is_ok());
                card_us += t.elapsed().as_micros();
                MSC_STATS.add(1, blocks, card_us, t0.elapsed().as_micros());
                if !(ok && ended) {
                    status = Status::Failed;
                }
            }
            Action::Done => {}
            Action::Eject => {
                if USB_DISK.swap(false, Ordering::AcqRel) {
                    let _ = write!(Out, "sd: ejected on the PC: the card is back on the board\r\n");
                }
            }
            Action::Fail => {
                status = Status::Failed;
                // The data phase the PC expects: to it, a zero-length packet; from it, read and drop.
                if cbw.length > 0 {
                    if cbw.data_in {
                        let _ = inp.write(&[]).await;
                    } else {
                        let mut left = cbw.length as usize;
                        while left > 0 {
                            match out.read(&mut packet).await {
                                Ok(n) if n > 0 => left = left.saturating_sub(n),
                                _ => break,
                            }
                        }
                    }
                }
            }
        }
        let _ = inp.write(&csw(cbw.tag, cbw.length.saturating_sub(moved), status)).await;
    }
}

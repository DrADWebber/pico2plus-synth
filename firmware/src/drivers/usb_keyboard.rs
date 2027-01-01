// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
// Copied from fruitjam-emu `firmware/src/usb_keyboard.rs` (DECISIONS D-19).
//! The USB keyboard on the USB-A ports (SPEC §14.7, DECISIONS D-19): waits for the board's hub, serves its ports
//! (one keyboard at a time, low-speed through PRE), and turns the boot reports into key presses for the menu
//! (`synth_core::ui::keys::Repeat`, with auto-repeat) in [`KEY_PRESSES`]. Also keeps a log of the last key usages
//! for diagnostics.
//!
//! Changed from fruitjam-emu: presses (`Key`, `Mods`) instead of the held-keys words for an emulated machine; console
//! text through a hook ([`set_log`]: the console lives in the binary); `ECHO` prints the presses (console `keys on`).
//!
//! Spawn tasks running [`PioUsbKeyboard`]'s `idle` (keep-alives), `run` and `repeat` (`hal::Keyboard`) on core 0's
//! executor; `rp_pio_usb_host::Bus` lives in a static.

use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, Ordering};

use embassy_futures::select::{Either, Either4, select, select4};
use embassy_rp::peripherals::PIO1;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb_driver::host::UsbHostController as _;
use embassy_usb_host::BusState;
use embassy_usb_host::class::hub::{HubEvent, HubHandler};
use embassy_usb_host::class::kbd::{KbdEvent, KbdHandler};
use embassy_usb_host::handler::{BusRoute, HandlerEvent};
use rp_pio_usb_host::Bus;
use synth_core::ui::keys::{Key, Mods, Repeat, Revive, Silence, Stuck};

static BUS_STATE: BusState = BusState::new();
/// Echo every key press on the console (console `keys on|off`).
pub static ECHO: AtomicBool = AtomicBool::new(false);
/// The last 20 key usages pressed, and how many were pressed in all (diagnostics).
pub static KEYLOG: [AtomicU8; 20] = [const { AtomicU8::new(0) }; 20];
pub static KEYS_PRESSED: AtomicU32 = AtomicU32::new(0);
/// Keyboard errors since start-up (or `keys stats clear`), and how many of them were Babble (a reply whose end the
/// receiver didn't find in time). For the console's `keys stats`.
pub static ERRORS: AtomicU32 = AtomicU32::new(0);
/// A HID SET_IDLE for the keyboard being served (console `keys idle N`: report every N × 4 ms even without a change,
/// 0 = only on changes, the default). A test load: a steady stream of low-speed DATA packets without typing.
pub static SET_IDLE: embassy_sync::signal::Signal<CriticalSectionRawMutex, u8> = embassy_sync::signal::Signal::new();
/// See [`ERRORS`].
pub static BABBLES: AtomicU32 = AtomicU32::new(0);

/// Key presses for the menu (SPEC §14.3: new keys once, the last held key repeated after 500 ms, then every
/// 33 ms), oldest first. When nobody reads them the oldest are dropped, so a reader sees the latest 16.
pub static KEY_PRESSES: Channel<CriticalSectionRawMutex, (Key, Mods), 16> = Channel::new();

/// The last boot report (modifiers, usages) and the repeat state that turns reports into presses.
struct Keys {
    modifiers: u8,
    usages: [u8; 6],
    repeat: Repeat,
}

static KEYS: Mutex<CriticalSectionRawMutex, RefCell<Keys>> = Mutex::new(RefCell::new(Keys {
    modifiers: 0,
    usages: [0; 6],
    repeat: Repeat::new(),
}));

/// A function that prints console text.
type LogFn = fn(&str);

/// Where console text goes (set by the binary, which owns the console).
static LOG: Mutex<CriticalSectionRawMutex, Cell<Option<LogFn>>> = Mutex::new(Cell::new(None));

/// Sends this module's console messages to `f` (text that doesn't fit may be dropped by it).
pub fn set_log(f: LogFn) {
    LOG.lock(|l| l.set(Some(f)));
}

/// This module's console text (through [`set_log`]'s function; dropped before it is set).
struct Out;

impl core::fmt::Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if let Some(f) = LOG.lock(Cell::get) {
            f(s);
        }
        Ok(())
    }
}

/// Feeds a boot report (or, with `report` `None`, the last one again, for auto-repeat) into the repeat state and
/// queues the presses that come out.
fn feed(report: Option<(u8, &[u8])>) {
    let now_ms = embassy_time::Instant::now().as_millis() as u32;
    let mut presses = heapless::Vec::<(Key, Mods), 6>::new();
    KEYS.lock(|k| {
        let mut k = k.borrow_mut();
        if let Some((modifiers, usages)) = report {
            k.modifiers = modifiers;
            k.usages = [0; 6];
            for (out, &u) in k.usages.iter_mut().zip(usages) {
                *out = u;
            }
        }
        let Keys {
            modifiers,
            usages,
            repeat,
        } = &mut *k;
        repeat.update(*modifiers, usages, now_ms, &mut presses);
    });
    for press in presses {
        if ECHO.load(Ordering::Relaxed) {
            let (key, mods) = press;
            let _ = write!(
                Out,
                "key: {key:?}{}{}\r\n",
                if mods.shift { " shift" } else { "" },
                if mods.ctrl { " ctrl" } else { "" }
            );
        }
        if KEY_PRESSES.try_send(press).is_err() {
            // Full: drop the oldest, so the newest presses are kept.
            let _ = KEY_PRESSES.try_receive();
            let _ = KEY_PRESSES.try_send(press);
        }
    }
}

/// A new boot report: the keys held now.
fn publish(modifiers: u8, usages: &[u8]) {
    feed(Some((modifiers, usages)));
}

/// Remembers a newly pressed key usage for the log.
fn log_key(usage: u8) {
    let n = KEYS_PRESSED.fetch_add(1, Ordering::Relaxed) as usize;
    KEYLOG[n % KEYLOG.len()].store(usage, Ordering::Relaxed);
}

/// The bus, for `keep_alive` (set by `idle`).
static KEEP_ALIVE_BUS: AtomicPtr<Bus<'static, PIO1>> = AtomicPtr::new(core::ptr::null_mut());

/// The keep-alive from an interrupt: TIMER0's alarm 1 (embassy's time driver uses alarm 0), every millisecond on
/// core 0, below the display (P0) and the voice doorbell (P1). Long thread-mode work on core 0 (the composer at a
/// track change, SoundFont planning) blocks the executor for more than 3 ms, and then the hub suspended the keyboard
/// for good (seen on the board, once the generator ran). The bus sits behind a critical-section mutex
/// and `Bus::tick` only `try_lock`s it, so a tick that lands while a transfer holds the bus is skipped (the transfer
/// sends its own SOFs).
pub struct KeepAliveTick;

const TICK_US: u32 = 1000;

impl embassy_rp::interrupt::typelevel::Handler<embassy_rp::interrupt::typelevel::TIMER0_IRQ_1> for KeepAliveTick {
    unsafe fn on_interrupt() {
        let t = embassy_rp::pac::TIMER0;
        t.intr().write(|w| w.set_alarm(1, true));
        t.alarm(1).write_value(t.timerawl().read().wrapping_add(TICK_US));
        keep_alive();
    }
}

/// Starts [`KeepAliveTick`] (after `embassy_rp::init`, whose time driver writes TIMER0's interrupt enables).
pub fn start_keep_alive_tick() {
    use embassy_rp::interrupt::InterruptExt as _;
    let t = embassy_rp::pac::TIMER0;
    t.inte().modify(|w| w.set_alarm(1, true));
    t.alarm(1).write_value(t.timerawl().read().wrapping_add(TICK_US));
    embassy_rp::interrupt::TIMER0_IRQ_1.set_priority(embassy_rp::interrupt::Priority::P2);
    // SAFETY: the handler (KeepAliveTick) is bound in main.rs and only calls `keep_alive`, which is interrupt-safe.
    unsafe { embassy_rp::interrupt::TIMER0_IRQ_1.enable() };
}

/// Sends the USB keep-alive if one is due. Code that blocks core 0's executor for more than a millisecond (SD card
/// transfers: `sd.rs` calls this before each SPI transaction) must call it: without SOFs for 3 ms the hub suspends
/// the keyboard's port, and it never answers again. Core 0 only (thread mode); does nothing before `idle` runs.
pub fn keep_alive() {
    let bus = KEEP_ALIVE_BUS.load(Ordering::Acquire);
    if !bus.is_null() {
        // SAFETY: set once from a `&'static Bus` in `idle`; only read here.
        unsafe { &*bus }.tick();
    }
}

/// Hub ports where a device arrived while a keyboard was served (port, speed), to enumerate after it.
type Waiting = [Option<(u8, embassy_usb_driver::Speed)>; 4];

/// Takes `port` off the waiting list.
fn forget_port(waiting: &mut Waiting, port: u8) {
    for w in waiting.iter_mut() {
        if matches!(w, Some((p, _)) if *p == port) {
            *w = None;
        }
    }
}

/// Whether a configuration descriptor (`cfg`, as enumeration read it) may be a keyboard's: it has a HID boot
/// keyboard interface (class 3, subclass 1, protocol 1), or no interface could be read from it (a garbled or cut
/// read: tried as a keyboard, as before).
fn maybe_keyboard(cfg: &[u8]) -> bool {
    let (mut i, mut interfaces) = (0, 0);
    while let (Some(&len), Some(&kind)) = (cfg.get(i), cfg.get(i + 1)) {
        if len < 2 {
            break;
        }
        if kind == 4 {
            interfaces += 1;
            if cfg.get(i + 5..i + 8) == Some(&[3, 1, 1]) {
                return true;
            }
        }
        i += usize::from(len);
    }
    interfaces == 0
}

/// Why `serve_keyboard` returned.
enum Ended {
    /// Unplugged.
    Gone,
    /// The hub reported this event (for the hub loop to handle).
    Hub(Result<HandlerEvent<HubEvent>, embassy_usb_driver::host::HostError>),
    /// It stopped answering (a run of errors), or couldn't be set up: worth a port reset.
    Errors,
    /// It answers nothing at all (`Silence`: its port suspended, e.g. after a flash write held the bus's keep-alive
    /// off): reset and enumerated again, not counted against the revivals (it was our doing).
    Silent,
}

fn now_ms() -> u32 {
    embassy_time::Instant::now().as_millis() as u32
}

/// The PRE reply counters for [`Silence`]: replies of any kind (data, ACK, NAK, STALL) and polls that got none.
fn replies() -> (u32, u32) {
    let p = rp_pio_usb_host::pre_stats::snapshot();
    (p[2].wrapping_add(p[3]).wrapping_add(p[4]).wrapping_add(p[5]), p[0])
}

/// The good PRE transactions for [`Stuck`]: NAKs and DATA taken (valid DATA less the repeats dropped for their
/// toggle). Garbled replies, repeats and polls with no reply don't count.
fn good() -> u32 {
    let p = rp_pio_usb_host::pre_stats::snapshot();
    p[2].wrapping_add(p[4])
        .wrapping_sub(rp_pio_usb_host::rx_stats::DUPLICATES.load(Ordering::Relaxed))
}

/// What the keyboard's watch found.
enum Verdict {
    /// No reply at all (`Silence`); true: just after a flash session (our doing: not backed off).
    Silent(bool),
    /// No good transaction for `Revive::stuck_ms` (`Stuck`; PLAN M8.18).
    Stuck,
}

/// The keyboard watch's state, kept across `serve_keyboard`'s turns.
struct Watch {
    silence: Silence,
    stuck: Stuck,
    /// When the last flash session ended (its `Silence` verdict is ours, so not backed off); 0: none yet (a session
    /// ending at 0 ms is stored as 1).
    flash_at: u32,
}

/// Returns once the keyboard being served has gone silent or stuck (checked now and every 100 ms). After a flash
/// session a suspended keyboard is reset as soon as it misses a few polls, not after `SILENT_MS` more (PLAN M8.26).
/// Once a reset hasn't helped (`revive`), only the backed-off watchdog resets it again.
async fn watch(w: &mut Watch, revive: &Revive) -> Verdict {
    loop {
        let (answers, unanswered) = replies();
        let now = now_ms();
        if crate::flash_store::ENDED.swap(false, Ordering::Relaxed) {
            w.silence.flash_ended(unanswered, now);
            w.flash_at = now.max(1);
        }
        let after_flash = w.flash_at != 0 && now.wrapping_sub(w.flash_at) < 2_000;
        if w.silence.check(answers, unanswered, now) && (revive.quick() || after_flash) {
            return Verdict::Silent(after_flash);
        }
        if w.stuck.check(good(), now, revive.stuck_ms()) {
            return Verdict::Stuck;
        }
        Timer::after_millis(100).await;
    }
}

/// Registers `info` as a boot keyboard and feeds its reports in until it goes away (or, behind a hub on its `port`,
/// until the hub reports a change for that port or an error, which is printed). Devices arriving on other ports
/// meanwhile go on the `waiting` list (and come off it if they leave again).
async fn serve_keyboard<'d, B, A, const N: usize>(
    alloc: &B,
    info: &embassy_usb_host::handler::EnumerationInfo,
    hub: Option<&mut HubHandler<'d, A, N>>,
    port: u8,
    waiting: &mut Waiting,
    revive: &mut Revive,
) -> Ended
where
    B: embassy_usb_driver::host::UsbHostAllocator<'d>,
    A: embassy_usb_driver::host::UsbHostAllocator<'d>,
{
    // Registration can fail on a garbled reply: try three times, then the step-by-step set-up.
    // (One `kbd`, not an `Option` moved into a second: each took 128 bytes of the task's state.)
    let mut kbd = 'registered: {
        for attempt in 1..=3 {
            match KbdHandler::try_register(alloc, info).await {
                Ok(k) => break 'registered k,
                Err(e) => {
                    let _ = write!(Out, "usb: keyboard registration attempt {attempt} failed ({e:?})\r\n");
                    Timer::after_millis(50).await;
                }
            }
        }
        let _ = write!(Out, "usb: trying the keyboard step by step\r\n");
        raw_keyboard(alloc, info).await;
        return Ended::Errors;
    };
    let _ = write!(Out, "usb: keyboard ready\r\n");
    let mut hub = hub;
    let mut last = [0u8; 6];
    let mut errors = 0u32;
    let (answers, unanswered) = replies();
    let mut w = Watch {
        silence: Silence::new(answers, unanswered, now_ms()),
        stuck: Stuck::new(good(), now_ms()),
        flash_at: 0,
    };
    // (A session that ended before this keyboard was served is no reason to watch it more closely.)
    crate::flash_store::ENDED.store(false, Ordering::Relaxed);
    loop {
        let event = match hub.as_deref_mut() {
            Some(h) => match select4(
                kbd.wait_for_event(),
                h.wait_for_event(),
                SET_IDLE.wait(),
                watch(&mut w, revive),
            )
            .await
            {
                Either4::First(e) => e,
                Either4::Fourth(verdict) => {
                    match verdict {
                        Verdict::Silent(flash) => {
                            let _ = write!(Out, "usb: keyboard silent (suspended?): resetting the bus\r\n");
                            if !flash {
                                revive.reset();
                            }
                        }
                        Verdict::Stuck => {
                            // The same recovery as a replug (and the hub's: a port reset alone didn't always bring a
                            // keyboard back). Backed off while resets don't help (`Revive`).
                            let quiet_ms = revive.stuck_ms();
                            revive.reset();
                            let _ = write!(
                                Out,
                                "usb: keyboard not answering: resetting its port (and the hub; no good reply for \
                                 {quiet_ms} ms, reset {} in a row)\r\n",
                                revive.resets()
                            );
                        }
                    }
                    publish(0, &[]);
                    return Ended::Silent;
                }
                Either4::Second(hub_event) => {
                    let _ = write!(Out, "usb: hub event while serving the keyboard: {hub_event:?}\r\n");
                    match hub_event {
                        Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port: p, speed })) if p != port => {
                            forget_port(waiting, p);
                            if let Some(w) = waiting.iter_mut().find(|w| w.is_none()) {
                                *w = Some((p, speed));
                            }
                            continue;
                        }
                        Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceRemoved { port: p, .. })) if p != port => {
                            // A device that was never served (a mouse keeps its address: not freed here either).
                            forget_port(waiting, p);
                            continue;
                        }
                        Ok(HandlerEvent::NoChange) => continue,
                        _ => {}
                    }
                    publish(0, &[]);
                    return Ended::Hub(hub_event);
                }
                Either4::Third(rate) => {
                    set_idle(alloc, info, rate).await;
                    continue;
                }
            },
            // On the root port (no hub, not the Fruit Jam's own wiring) there is no port to reset: not watched.
            None => match select(kbd.wait_for_event(), SET_IDLE.wait()).await {
                Either::First(e) => e,
                Either::Second(rate) => {
                    set_idle(alloc, info, rate).await;
                    continue;
                }
            },
        };
        match event {
            Ok(HandlerEvent::HandlerEvent(KbdEvent::KeyStatusUpdate(k))) => {
                let mut keys = [0u8; 6];
                for (out, key) in keys.iter_mut().zip(k.keypress) {
                    *out = key.map_or(0, |v| v.get());
                }
                for &u in &keys {
                    if u > 3 && !last.contains(&u) {
                        log_key(u);
                    }
                }
                last = keys;
                publish(k.modifiers, &keys);
                revive.worked();
            }
            Ok(HandlerEvent::HandlerDisconnected) => {
                let _ = write!(Out, "usb: keyboard disconnected\r\n");
                publish(0, &[]);
                return Ended::Gone;
            }
            Ok(HandlerEvent::NoChange) => {}
            Err(e) => {
                // A garbled or cut-off packet: poll again. Only a run of errors means the keyboard has gone.
                errors += 1;
                ERRORS.fetch_add(1, Ordering::Relaxed);
                if matches!(
                    e,
                    embassy_usb_driver::host::HostError::PipeError(embassy_usb_driver::host::PipeError::Babble)
                ) {
                    BABBLES.fetch_add(1, Ordering::Relaxed);
                }
                let _ = write!(Out, "usb: keyboard error {e:?} ({errors} in a row)\r\n");
                if errors >= 50 {
                    publish(0, &[]);
                    return Ended::Errors;
                }
                Timer::after_millis(10).await;
                continue;
            }
        }
        errors = 0;
    }
}

/// Sends HID SET_IDLE(`rate` × 4 ms, all reports, interface 0) to the keyboard (console `keys idle N`).
async fn set_idle<'d, B>(alloc: &B, info: &embassy_usb_host::handler::EnumerationInfo, rate: u8)
where
    B: embassy_usb_driver::host::UsbHostAllocator<'d>,
{
    use embassy_usb_driver::host::{UsbPipe, pipe};
    use embassy_usb_driver::{EndpointInfo, EndpointType};
    let ep0 = EndpointInfo {
        addr: 0.into(),
        ep_type: EndpointType::Control,
        max_packet_size: u16::from(info.device_desc.max_packet_size0),
        interval_ms: 0,
    };
    let r = match alloc.alloc_pipe::<pipe::Control, pipe::InOut>(info.device_address, &ep0, info.split()) {
        Ok(mut ctl) => ctl.control_out(&[0x21, 0x0A, 0, rate, 0, 0, 0, 0], &[]).await,
        Err(_) => Err(embassy_usb_driver::host::PipeError::BadResponse),
    };
    let _ = write!(Out, "kbd: SET_IDLE {rate} (x 4 ms): {r:?}\r\n");
}

/// Boot-keyboard set-up by hand, printing every step (bring-up): configuration descriptor, SET_CONFIGURATION,
/// SET_PROTOCOL(boot), SET_IDLE, then the interrupt IN endpoint's reports.
async fn raw_keyboard<'d, B>(alloc: &B, info: &embassy_usb_host::handler::EnumerationInfo)
where
    B: embassy_usb_driver::host::UsbHostAllocator<'d>,
{
    use embassy_usb_driver::host::{UsbPipe, pipe};
    use embassy_usb_driver::{EndpointInfo, EndpointType};
    let addr = info.device_address;
    let ep0 = EndpointInfo {
        addr: 0.into(),
        ep_type: EndpointType::Control,
        max_packet_size: u16::from(info.device_desc.max_packet_size0),
        interval_ms: 0,
    };
    let mut ctl = match alloc.alloc_pipe::<pipe::Control, pipe::InOut>(addr, &ep0, info.split()) {
        Ok(p) => p,
        Err(e) => {
            let _ = write!(Out, "kbd: control pipe: {e:?}\r\n");
            return;
        }
    };
    let mut cfg = [0u8; 64];
    let r = ctl.control_in(&[0x80, 0x06, 0x00, 0x02, 0, 0, 64, 0], &mut cfg).await;
    let n = r.unwrap_or(0).min(64);
    let _ = write!(Out, "kbd: config descriptor {r:?}: {:02x?}\r\n", &cfg[..n]);
    // Walk the descriptors: the first HID boot-keyboard interface (3/1/1) and its interrupt IN endpoint.
    let (mut iface, mut ep, mut ep_mps, mut ep_interval) = (None, 0u8, 8u16, 10u8);
    let mut i = 0;
    let mut in_kbd = false;
    while i + 1 < n && cfg[i] >= 2 {
        let (len, kind) = (usize::from(cfg[i]), cfg[i + 1]);
        if kind == 4 && i + 7 < n {
            in_kbd = cfg[i + 5] == 3 && cfg[i + 6] == 1 && cfg[i + 7] == 1;
            if in_kbd && iface.is_none() {
                iface = Some(cfg[i + 2]);
            }
        } else if kind == 5 && in_kbd && ep == 0 && i + 6 < n && cfg[i + 2] & 0x80 != 0 {
            ep = cfg[i + 2];
            ep_mps = u16::from_le_bytes([cfg[i + 4], cfg[i + 5]]);
            ep_interval = cfg[i + 6];
        }
        i += len;
    }
    let config_value = cfg[5];
    let _ = write!(
        Out,
        "kbd: config {config_value}, interface {iface:?}, endpoint {ep:#04x} mps {ep_mps} interval {ep_interval}\r\n"
    );
    let Some(iface) = iface else { return };
    let r = ctl.control_out(&[0x00, 0x09, config_value, 0, 0, 0, 0, 0], &[]).await;
    let _ = write!(Out, "kbd: SET_CONFIGURATION {r:?}\r\n");
    let r = ctl.control_out(&[0x21, 0x0B, 0, 0, iface, 0, 0, 0], &[]).await;
    let _ = write!(Out, "kbd: SET_PROTOCOL(boot) {r:?}\r\n");
    let r = ctl.control_out(&[0x21, 0x0A, 0, 0, iface, 0, 0, 0], &[]).await;
    let _ = write!(Out, "kbd: SET_IDLE {r:?}\r\n");
    let epi = EndpointInfo {
        addr: ep.into(),
        ep_type: EndpointType::Interrupt,
        max_packet_size: ep_mps,
        interval_ms: ep_interval,
    };
    let mut int_pipe = match alloc.alloc_pipe::<pipe::Interrupt, pipe::In>(addr, &epi, info.split()) {
        Ok(p) => p,
        Err(e) => {
            let _ = write!(Out, "kbd: interrupt pipe: {e:?}\r\n");
            return;
        }
    };
    let _ = write!(Out, "usb: keyboard ready\r\n");
    let mut last = [0u8; 6];
    loop {
        let mut report = [0u8; 8];
        match int_pipe.request_in(&mut report).await {
            Ok(_) => {
                for &u in &report[2..8] {
                    if u > 3 && !last.contains(&u) {
                        log_key(u);
                    }
                }
                last.copy_from_slice(&report[2..8]);
                publish(report[0], &report[2..8]);
            }
            Err(e) => {
                let _ = write!(Out, "kbd: report error {e:?}\r\n");
                Timer::after_millis(200).await;
            }
        }
    }
}

/// Writes the USB host's receive counters (console `keys stats`; PLAN M8.18): keyboard errors, the replies
/// to low-speed (PRE) transactions by kind, how receives ended, the longest receive and the longest stretch with
/// interrupts off. With `clear`, zeroes them after printing.
pub fn write_stats(w: &mut dyn core::fmt::Write, clear: bool) {
    let p = rp_pio_usb_host::pre_stats::snapshot();
    let e = rp_pio_usb_host::rx_stats::ends();
    let ld = |a: &AtomicU32| a.load(Ordering::Relaxed);
    let _ = write!(
        w,
        "kbd: errors {} (babble {}); PRE replies: none {} invalid {} data {} ack {} nak {} stall {} other {} babble {}\r\n",
        ld(&ERRORS),
        ld(&BABBLES),
        p[0],
        p[1],
        p[2],
        p[3],
        p[4],
        p[5],
        p[6],
        p[7]
    );
    let _ = write!(
        w,
        "kbd: rx ends: eop {} eop-by-software {} handshake-without-eop {} drained {} overflow {} (with SE0 seen {}); \
         last overflow {} bytes, first {:02x?}; last invalid {} bytes, first {:02x?}; repeats (ACK missed) {}; quick retries {}; \
         longest rx {} us, interrupts off {} us\r\n",
        e[0],
        e[1],
        e[2],
        e[3],
        e[4],
        ld(&rp_pio_usb_host::rx_stats::OVERFLOW_WITH_SE0),
        ld(&rp_pio_usb_host::rx_stats::LAST_OVERFLOW_LEN),
        ld(&rp_pio_usb_host::rx_stats::LAST_OVERFLOW).to_le_bytes(),
        ld(&rp_pio_usb_host::rx_stats::LAST_INVALID_LEN),
        ld(&rp_pio_usb_host::rx_stats::LAST_INVALID).to_le_bytes(),
        ld(&rp_pio_usb_host::rx_stats::DUPLICATES),
        ld(&rp_pio_usb_host::rx_stats::QUICK_RETRIES),
        ld(&rp_pio_usb_host::rx_stats::MAX_RX_US),
        ld(&rp_pio_usb_host::rx_stats::MAX_IRQ_OFF_US)
    );
    if clear {
        rp_pio_usb_host::pre_stats::clear();
        rp_pio_usb_host::rx_stats::clear();
        ERRORS.store(0, Ordering::Relaxed);
        BABBLES.store(0, Ordering::Relaxed);
    }
}

/// This driver as the app's `hal::Keyboard` (`board::Keyboard`): the functions above.
pub struct PioUsbKeyboard;

impl crate::hal::Keyboard for PioUsbKeyboard {
    type Bus = Bus<'static, PIO1>;
    const PRESSES: &'static crate::hal::KeyQueue = &KEY_PRESSES;
    #[inline(always)]
    fn set_log(f: fn(&str)) {
        set_log(f);
    }
    #[inline(always)]
    fn start_keep_alive_tick() {
        start_keep_alive_tick();
    }
    #[inline(always)]
    fn keep_alive() {
        keep_alive();
    }
    /// The keep-alive task's body (SOFs every 1 ms while nothing else uses the bus).
    async fn idle(bus: &'static Self::Bus) -> ! {
        KEEP_ALIVE_BUS.store(core::ptr::from_ref(bus).cast_mut(), Ordering::Release);
        bus.idle_task().await;
        loop {
            Timer::after_secs(1).await;
        }
    }
    /// Waits for the board's hub on the root port, enumerates it, then serves its ports: one keyboard at a time.
    async fn run(bus: &'static Self::Bus) -> ! {
        let (mut ctrl, handle) = embassy_usb_host::bus(bus.controller(), &BUS_STATE);
        // The hub to reset and set up again (its speed): the keyboard went silent behind it (`Ended::Silent`), or the
        // hub itself couldn't be set up or kept failing.
        let mut again = None;
        // Resets that haven't brought a working keyboard back: each waits longer (PLAN M8.18).
        let mut revive = Revive::new();
        loop {
            let speed = match again.take() {
                Some(speed) => {
                    // A reset of the whole bus: the hub and (as it is set up again) its ports. A port reset alone
                    // didn't bring the keyboard back once the bus had been idle (on the board: every
                    // enumeration behind the hub timed out).
                    ctrl.controller_mut().bus_reset().await;
                    speed
                }
                None => ctrl.wait_for_connection().await,
            };
            let root_speed = speed;
            let _ = write!(Out, "usb: root device connected, {speed:?}\r\n");
            // The configuration buffers (here and the hub ports') live only across their enumeration: held across
            // more await points, each took 256 bytes of the task's state (`usb_host::POOL`) everywhere.
            let enumerated = {
                let mut cfg = [0u8; 256];
                handle.enumerate(BusRoute::Direct(speed), &mut cfg).await
            };
            let info = match enumerated {
                Ok((info, _)) => info,
                Err(e) => {
                    // Reset the bus and try again (backed off): no new connection comes while the device stays
                    // attached, so waiting for one (as before) lost the keyboard for good.
                    let wait = revive.retry_ms();
                    revive.reset();
                    let _ = write!(
                        Out,
                        "usb: enumeration failed: {e:?}; resetting the bus in {wait} ms\r\n"
                    );
                    Timer::after_millis(u64::from(wait)).await;
                    again = Some(speed);
                    continue;
                }
            };
            let d = &info.device_desc;
            let _ = write!(
                Out,
                "usb: device {:04x}:{:04x} class {:02x} at address {}\r\n",
                d.vendor_id, d.product_id, d.device_class, info.device_address
            );
            let mut hub = match HubHandler::<_, 4>::try_register(&handle, &info).await {
                Ok(hub) => hub,
                Err(e) if info.device_desc.device_class == 0x09 => {
                    // The board's hub, whose set-up failed (a garbled reply): reset and try again (backed off).
                    let wait = revive.retry_ms();
                    revive.reset();
                    let _ = write!(
                        Out,
                        "usb: hub set-up failed ({e:?}); resetting the bus in {wait} ms\r\n"
                    );
                    Timer::after_millis(u64::from(wait)).await;
                    handle.free_address(info.device_address);
                    again = Some(speed);
                    continue;
                }
                Err(e) => {
                    let _ = write!(Out, "usb: not a hub ({e:?}); trying it as a keyboard\r\n");
                    serve_keyboard::<_, _, 4>(
                        &handle,
                        &info,
                        None::<&mut HubHandler<'_, rp_pio_usb_host::PioUsbAllocator<'_, 'static, PIO1>, 4>>,
                        0,
                        &mut [None; 4],
                        &mut revive,
                    )
                    .await;
                    continue;
                }
            };
            let _ = write!(Out, "usb: hub ready\r\n");
            // A hub event for the served keyboard's own port that ended its service: handled next. Devices that
            // arrived on other ports while a keyboard was served (e.g. a mouse next to it, whose arrival at start-up
            // used to end the keyboard's service and be dropped): enumerated after it.
            let mut pending = None;
            let mut waiting: Waiting = [None; 4];
            // A port whose keyboard couldn't be set up (enumerations failed, or it kept failing): tried again at this
            // time, backed off, rather than left dead until it is unplugged (PLAN M8.18).
            // (Port, speed and `now_ms` time: 8 bytes, not an `Instant`'s 16, in the task's state.)
            let mut retry: Option<(u8, embassy_usb_driver::Speed, u32)> = None;
            // Hub errors in a row (an unhandled port change, e.g. the keyboard's port disabled, repeats for ever).
            let mut hub_errors = 0u32;
            'hub: loop {
                let event = match pending.take() {
                    Some(e) => e,
                    None => match waiting.iter_mut().find_map(Option::take) {
                        Some((port, speed)) => Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed })),
                        // One await point for both cases (a smaller task state): with no retry due, only the hub.
                        None => match select(hub.wait_for_event(), async {
                            match retry {
                                Some((port, speed, at)) => {
                                    // Time left to `at` (none if it has passed), wrapping like `now_ms`.
                                    let left = at.wrapping_sub(now_ms());
                                    Timer::after_millis(if left > u32::MAX / 2 { 0 } else { u64::from(left) }).await;
                                    (port, speed)
                                }
                                None => core::future::pending().await,
                            }
                        })
                        .await
                        {
                            Either::First(e) => e,
                            Either::Second((port, speed)) => {
                                let _ = write!(Out, "usb: hub port {}: trying the keyboard again\r\n", port + 1);
                                Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed }))
                            }
                        },
                    },
                };
                if event.is_ok() {
                    hub_errors = 0;
                }
                match event {
                    Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { port, speed })) => {
                        let _ = write!(Out, "usb: hub port {} device, {speed:?}\r\n", port + 1);
                        if retry.is_some_and(|(p, ..)| p == port) {
                            retry = None;
                        }
                        let mut gave_up = true;
                        // Enumeration can fail on a garbled reply; reset the port and try again, up to 5 times.
                        // A keyboard that stops answering (a run of errors) is reset and enumerated again, up to 20
                        // times, rather than lost until it is unplugged.
                        let mut attempt = 0;
                        let mut revivals = 0;
                        while attempt < 5 {
                            attempt += 1;
                            let enumerated = {
                                let mut cfg = [0u8; 256];
                                let r = hub.enumerate_port(&mut cfg, port, speed).await;
                                r.map(|(info, len)| (info, maybe_keyboard(cfg.get(..len).unwrap_or(&[]))))
                            };
                            match enumerated {
                                Ok((info, keyboard)) => {
                                    let d = &info.device_desc;
                                    let _ = write!(
                                        Out,
                                        "usb: device {:04x}:{:04x} class {:02x} at address {}\r\n",
                                        d.vendor_id, d.product_id, d.device_class, info.device_address
                                    );
                                    if !keyboard {
                                        // A mouse, say: left alone (its address stays taken until it is unplugged).
                                        let _ =
                                            write!(Out, "usb: hub port {} is not a keyboard: left alone\r\n", port + 1);
                                        gave_up = false;
                                        break;
                                    }
                                    let ended =
                                        serve_keyboard(&handle, &info, Some(&mut hub), port, &mut waiting, &mut revive)
                                            .await;
                                    if !matches!(ended, Ended::Errors) {
                                        gave_up = false;
                                    }
                                    if let Ended::Hub(e) = ended {
                                        // An event for its own port. A new connection: the port is reset and enumerated
                                        // again (the old address is free: the reset took it from the keyboard). A
                                        // removal frees the address itself, from the hub's table.
                                        if matches!(e, Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceDetected { .. })))
                                        {
                                            handle.free_address(info.device_address);
                                        }
                                        pending = Some(e);
                                        break;
                                    }
                                    if matches!(ended, Ended::Silent) {
                                        handle.free_address(info.device_address);
                                        again = Some(root_speed);
                                        break 'hub;
                                    }
                                    if matches!(ended, Ended::Errors) && revivals < 20 {
                                        revivals += 1;
                                        publish(0, &[]);
                                        handle.free_address(info.device_address);
                                        let _ = write!(
                                            Out,
                                            "usb: keyboard stopped answering: resetting it ({revivals})\r\n"
                                        );
                                        attempt = 0;
                                        Timer::after_millis(100).await;
                                        continue;
                                    }
                                    break;
                                }
                                Err(e) => {
                                    let _ = write!(Out, "usb: port enumeration attempt {attempt} failed: {e:?}\r\n");
                                    Timer::after_millis(100).await;
                                }
                            }
                        }
                        if gave_up {
                            let wait = revive.retry_ms();
                            revive.reset();
                            let _ = write!(
                                Out,
                                "usb: hub port {}: no keyboard set up; trying again in {wait} ms\r\n",
                                port + 1
                            );
                            retry = Some((port, speed, now_ms().wrapping_add(wait)));
                        }
                    }
                    Ok(HandlerEvent::HandlerEvent(HubEvent::DeviceRemoved { address, port })) => {
                        let _ = write!(Out, "usb: hub port {} device removed\r\n", port + 1);
                        forget_port(&mut waiting, port);
                        if retry.is_some_and(|(p, ..)| p == port) {
                            retry = None;
                        }
                        if let Some(a) = address {
                            handle.free_address(a.get());
                        }
                    }
                    Ok(HandlerEvent::HandlerDisconnected) => {
                        let _ = write!(Out, "usb: hub disconnected\r\n");
                        break;
                    }
                    Ok(HandlerEvent::NoChange) => {}
                    Err(e) => {
                        let _ = write!(Out, "usb: hub error {e:?}\r\n");
                        hub_errors += 1;
                        if hub_errors >= 5 {
                            // The same error again and again (a port change the hub handler doesn't clear, such as
                            // a port the hub disabled): set the hub up again from a bus reset (backed off).
                            let wait = revive.retry_ms();
                            revive.reset();
                            let _ = write!(Out, "usb: the hub keeps failing: resetting the bus in {wait} ms\r\n");
                            Timer::after_millis(u64::from(wait)).await;
                            again = Some(root_speed);
                            break 'hub;
                        }
                        Timer::after_millis(100).await;
                    }
                }
            }
            if again.is_some() {
                // The reset takes the hub's address too.
                handle.free_address(info.device_address);
            }
        }
    }
    /// The auto-repeat task's body: the last report again every 10 ms (SPEC §14.3).
    async fn repeat() -> ! {
        let mut ticker = Ticker::every(Duration::from_millis(10));
        loop {
            ticker.next().await;
            feed(None);
        }
    }
    #[inline(always)]
    fn write_stats(out: &mut dyn core::fmt::Write, clear: bool) {
        write_stats(out, clear);
    }
    #[inline(always)]
    fn set_idle(every: u8) {
        SET_IDLE.signal(every);
    }
    #[inline(always)]
    fn set_echo(on: bool) {
        ECHO.store(on, Ordering::Relaxed);
    }
}

//! Async `embassy` integration for sharing the direct PIO USB bus.
//!
//! The wrapper serializes access to the physical root port, provides an idle task
//! for frame keep-alives, and exposes the host-controller/allocator types used by
//! `embassy-usb-host`.

use crate::bus::{Bus as PioUsbBus, Pulldown};
use crate::frame_counter::FrameCounter;
use crate::pio_instance::UsbPioInstance;
use core::marker::PhantomData;
use embassy_rp::Peri;
use embassy_rp::interrupt::typelevel::Binding;
use embassy_rp::peripherals::PIO0;
use embassy_rp::pio::{Instance, InterruptHandler, PioPin};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Timer};
use embassy_usb_driver::host::{
    DeviceEvent, HostError, PipeError, SplitInfo, TimeoutConfig, UsbHostAllocator, UsbHostController, UsbPipe, pipe,
};
use embassy_usb_driver::{EndpointInfo, EndpointType};

const FRAME_INTERVAL_US: u32 = 1000; // 1 ms

/// Shared, interior-mutable bus state referenced by the controller and all pipes.
///
/// Construct once (typically into a `StaticCell`) and hand out a controller via
/// [`Bus::controller`]; pipes obtained through the controller's allocator
/// borrow the same `&'d` shared bus.
pub struct Bus<'d, PIO: UsbPioInstance = PIO0> {
    /// The single physical bus shared by the controller and all allocated pipes.
    bus: Mutex<CriticalSectionRawMutex, PioUsbBus<'d, PIO>>,

    frame_counter: FrameCounter,
}

impl<'d, PIO: UsbPioInstance> Bus<'d, PIO> {
    /// Construct a shared async bus from the raw PIO peripheral, USB pins, and IRQ binding.
    pub fn new<Irq0>(
        pio: Peri<'d, PIO>,
        dp: Peri<'d, impl PioPin>,
        dm: Peri<'d, impl PioPin>,
        irq0: Irq0,
        pulldown: Pulldown,
    ) -> Self
    where
        Irq0: Binding<<PIO as Instance>::Interrupt, InterruptHandler<PIO>>,
    {
        let bus = PioUsbBus::new(pio, dp, dm, irq0, pulldown);
        Self {
            bus: Mutex::new(bus),
            frame_counter: FrameCounter::new(),
        }
    }

    /// Loopback diagnostics for the PRE path (Fruit Jam addition): see `bus::Bus::loopback`.
    pub async fn loopback(&self, mode: u8) -> (usize, [u8; 12]) {
        let mut bus = self.bus.lock().await;
        bus.loopback_mode(mode)
    }

    /// Obtain the root-port controller handle.
    pub fn controller<'a>(&'a self) -> PioUsbController<'a, 'd, PIO> {
        PioUsbController { shared: self }
    }

    /// Perform one non-blocking keep-alive check.
    ///
    /// If an in-flight transfer owns the bus, this frame is skipped because that
    /// transfer itself provides bus activity. [`Self::idle_task`] calls this once
    /// per frame.
    /// One keep-alive (an SOF, or a low-speed EOP) if a frame is due and the bus is free. Public (Fruit Jam addition):
    /// the firmware calls it from code that blocks the executor (SD card transfers), so devices don't suspend.
    pub fn tick(&self) {
        let frame = self.frame_counter.next();
        if let Ok(mut bus) = self.bus.try_lock() {
            bus.keepalive(frame);
        }
    }

    /// Run the keep-alive task for as long as the bus is in use.
    ///
    /// This future never returns. Spawn it once beside the USB host stack so full-speed
    /// devices receive SOFs and low-speed devices receive keep-alive EOPs between
    /// transfers.
    pub async fn idle_task(&self) {
        loop {
            self.tick();
            PioUsbBus::<PIO>::wait_for_next_frame().await;
        }
    }
}

/// A single endpoint pipe; implements [`UsbPipe`].
///
/// Carries the addressing it needs to build tokens at runtime plus its own data-toggle and timeout state.
pub struct PioPipe<'a, 'd, T: pipe::Type, D: pipe::Direction, PIO: UsbPioInstance = PIO0> {
    /// Shared root-port bus used to execute this pipe's transactions.
    shared: &'a Bus<'d, PIO>,
    /// USB device address.
    addr: u8,
    /// Endpoint number without direction bit.
    ep: u8,
    /// Endpoint maximum packet size.
    mps: u16,
    /// Polling interval for interrupt endpoints, in microseconds.
    interval_us: u32,
    /// When this (interrupt) pipe last started a poll: the next starts no sooner than `interval_us` later, whether
    /// the last one was answered with data or NAK (Fruit Jam change, 26 Nov 2026).
    last_poll: Option<Instant>,
    /// Next OUT/IN data toggle (`true` ⇒ DATA1). Initialised to DATA0.
    toggle_data1: bool,
    /// A low-speed device behind a full-speed hub: talk to it through PRE (Fruit Jam addition).
    pre: bool,
    /// Transfer timeouts supplied by the host stack.
    timeout: TimeoutConfig,
    /// Type-level endpoint kind and direction markers.
    _markers: PhantomData<(T, D)>,
}

fn needs_terminating_zlp(len: usize, mps: usize, ensure_transaction_end: bool) -> bool {
    ensure_transaction_end && len != 0 && len.is_multiple_of(mps)
}

impl<'a, 'd: 'a, T: pipe::Type, D: pipe::Direction, PIO: UsbPioInstance> PioPipe<'a, 'd, T, D, PIO> {
    /// Lock the bus for one transfer step. In PRE mode, start a fresh frame first (Fruit Jam addition): sleep
    /// (yielding to other tasks) until just before the next 1 ms boundary, then send the SOF; the low-speed
    /// transaction then runs right after it.
    async fn lock_bus(&self) -> embassy_sync::mutex::MutexGuard<'a, CriticalSectionRawMutex, PioUsbBus<'d, PIO>> {
        crate::stage::set(crate::stage::LOCK_WAIT);
        let mut bus = self.shared.bus.lock().await;
        bus.set_pre(self.pre);
        if self.pre {
            bus.sof_now(self.shared.frame_counter.next());
        }
        crate::stage::set(crate::stage::PIPE_OP);
        bus
    }

    /// Send one OUT packet, retrying NAK/no-response until cancellation.
    async fn request_out_packet(&mut self, data: &[u8]) -> Result<(), PipeError> {
        loop {
            let res = {
                let mut bus = self.lock_bus().await;
                bus.request_out(self.addr, self.ep, data, &mut self.toggle_data1)
            };

            match res {
                Err(PipeError::Timeout) => {
                    Timer::after(Duration::from_micros(self.interval_us as u64)).await;
                }
                _ => return res,
            }
        }
    }
}

impl<'a, 'd: 'a, T: pipe::Type, D: pipe::Direction, PIO: UsbPioInstance> UsbPipe<T, D> for PioPipe<'a, 'd, T, D, PIO> {
    async fn control_in(&mut self, setup: &[u8; 8], buf: &mut [u8]) -> Result<usize, PipeError>
    where
        T: pipe::IsControl,
        D: pipe::IsIn,
    {
        // The trait contract is retry-until-timeout. Keep-alive is emitted at
        // transaction boundaries so retries also preserve the USB frame timebase.
        let deadline = Instant::now() + Duration::from_millis(self.timeout.data_timeout.as_millis() as u64);
        loop {
            let res = {
                let mut bus = self.lock_bus().await;
                bus.control_in(self.addr, self.ep, self.mps, setup, buf)
            };

            match res {
                Err(PipeError::Timeout) if Instant::now() < deadline => {
                    Timer::after(Duration::from_micros(FRAME_INTERVAL_US as u64)).await;
                }
                _ => return res,
            }
        }
    }

    async fn control_out(&mut self, setup: &[u8; 8], buf: &[u8]) -> Result<(), PipeError>
    where
        T: pipe::IsControl,
        D: pipe::IsOut,
    {
        // Same retry-until-timeout contract as `control_in`. No-data control
        // writes use `no_data_timeout`; writes with an OUT data stage use
        // `data_timeout`.
        let timeout = if buf.is_empty() {
            self.timeout.no_data_timeout
        } else {
            self.timeout.data_timeout
        };
        let deadline = Instant::now() + Duration::from_millis(timeout.as_millis() as u64);
        loop {
            let res = {
                let mut bus = self.lock_bus().await;
                bus.control_out(self.addr, self.ep, self.mps, setup, buf)
            };

            match res {
                Err(PipeError::Timeout) if Instant::now() < deadline => {
                    Timer::after(Duration::from_micros(FRAME_INTERVAL_US as u64)).await;
                }
                _ => return res,
            }
        }
    }

    async fn request_in(&mut self, buf: &mut [u8]) -> Result<usize, PipeError>
    where
        D: pipe::IsIn,
    {
        // Interrupt/bulk IN: NAK means no data yet; wait one endpoint polling
        // interval (minimum one frame) and retry. Callers impose cancellation by
        // dropping this future.
        //
        // Interrupt pipes (Fruit Jam change, 26 Nov 2026) poll on a fixed rhythm of the endpoint's bInterval, measured
        // from the start of one poll to the start of the next and kept across calls: never faster than bInterval
        // (each low-speed poll through the hub runs with interrupts off), and not bInterval *plus* the time spent
        // between calls (which made a 24 ms endpoint come to ~50 ms and lose quick key taps).
        let interrupt = T::ep_type() == EndpointType::Interrupt;
        //
        // After a garbled reply an interrupt pipe polls again in the next frame (`reply::next_poll_us`; Fruit Jam
        // change, 27 Nov 2026), and a Babble there is retried the same way rather than returned at once.
        let interval = Duration::from_micros(self.interval_us as u64);
        let mut next = interval;
        let mut quick = 0u8;
        loop {
            if interrupt {
                if let Some(last) = self.last_poll {
                    Timer::at(last + next).await;
                }
                self.last_poll = Some(Instant::now());
            }
            let (res, garbled) = {
                let mut bus = self.lock_bus().await;
                let res = bus.request_in(self.addr, self.ep, buf, &mut self.toggle_data1);
                (res, bus.take_garbled())
            };
            let next_us = crate::reply::next_poll_us(self.interval_us, garbled, quick);
            let quick_retry = interrupt && next_us != self.interval_us;
            next = Duration::from_micros(u64::from(next_us));
            quick = if quick_retry { quick + 1 } else { 0 };
            if quick_retry {
                crate::rx_stats::QUICK_RETRIES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            }

            match res {
                Err(PipeError::Timeout) if interrupt => {}
                Err(PipeError::Babble) if quick_retry => {}
                Err(PipeError::Timeout) => Timer::after(interval).await,
                _ => return res,
            }
        }
    }

    async fn request_out(&mut self, buf: &[u8], ensure_transaction_end: bool) -> Result<(), PipeError>
    where
        D: pipe::IsOut,
    {
        let mps = usize::from(self.mps);
        for chunk in buf.chunks(mps) {
            self.request_out_packet(chunk).await?;
        }
        if buf.is_empty() || needs_terminating_zlp(buf.len(), mps, ensure_transaction_end) {
            self.request_out_packet(&[]).await?;
        }
        Ok(())
    }

    fn set_timeout(&mut self, timeout: TimeoutConfig)
    where
        T: pipe::IsControl,
    {
        self.timeout = timeout;
    }

    fn reset_data_toggle(&mut self)
    where
        T: pipe::IsBulkOrInterrupt,
    {
        self.toggle_data1 = false;
    }
}

/// Pipe allocator handle; implements [`UsbHostAllocator`].
pub struct PioUsbAllocator<'a, 'd, PIO: UsbPioInstance = PIO0> {
    /// Shared root-port bus state.
    shared: &'a Bus<'d, PIO>,
}

// Manual `Clone` (not `#[derive]`): the only field is a shared reference, so cloning
// never touches `PIO` — deriving would spuriously require `PIO: Clone`, which the PIO
// peripheral singleton is not.
impl<'a, 'd, PIO: UsbPioInstance> Clone for PioUsbAllocator<'a, 'd, PIO> {
    fn clone(&self) -> Self {
        Self { shared: self.shared }
    }
}

impl<'a, 'd: 'a, PIO: UsbPioInstance> UsbHostAllocator<'a> for PioUsbAllocator<'a, 'd, PIO> {
    type Pipe<T: pipe::Type, D: pipe::Direction> = PioPipe<'a, 'd, T, D, PIO>;

    fn alloc_pipe<T: pipe::Type, D: pipe::Direction>(
        &self,
        addr: u8,
        endpoint: &EndpointInfo,
        split: Option<SplitInfo>,
    ) -> Result<Self::Pipe<T, D>, HostError> {
        // `split == None` covers root-port devices AND full-speed devices behind a full-speed hub. A low-speed
        // split behind a full-speed hub is legacy PRE (Fruit Jam addition, fruitjam-emu, 24 Nov 2026); a
        // full-speed split would be a high-speed hub's Transaction Translator, which this host can't reach.
        let pre = match split {
            None => false,
            Some(s) if s.device_speed() == embassy_usb_driver::host::SplitSpeed::Low => true,
            Some(_) => {
                return Err(HostError::Other("high-speed Transaction-Translator splits unsupported"));
            }
        };
        if endpoint.ep_type != T::ep_type() {
            return Err(HostError::Other("pipe and endpoint types do not match"));
        }
        if endpoint.ep_type == EndpointType::Isochronous {
            return Err(HostError::Other("isochronous endpoints unsupported"));
        }
        if endpoint.max_packet_size == 0
            || usize::from(endpoint.max_packet_size) > crate::encoding::MAX_DATA_PAYLOAD_BYTES
        {
            return Err(HostError::Other("unsupported endpoint maximum packet size"));
        }
        Ok(PioPipe {
            shared: self.shared,
            addr,
            ep: endpoint.addr.index() as u8,
            mps: endpoint.max_packet_size,
            // The endpoint's own bInterval (at least a frame), on a fixed rhythm (`request_in`). PRE pipes (low-speed
            // keyboards behind the hub) are still capped at 8 ms: with the keyboard's own 24 ms a quick tap was
            // missed on the board (26 Nov 2026: "qwerty" typed fast arrived without the y).
            interval_us: {
                let own = (u32::from(endpoint.interval_ms) * 1000).max(FRAME_INTERVAL_US);
                if pre { own.min(8_000) } else { own }
            },
            last_poll: None,
            toggle_data1: false,
            pre,
            timeout: TimeoutConfig::default(),
            _markers: PhantomData,
        })
    }
}

/// Root-port controller; implements [`UsbHostController`].
pub struct PioUsbController<'a, 'd, PIO: UsbPioInstance = PIO0> {
    /// Shared root-port bus state.
    shared: &'a Bus<'d, PIO>,
}

impl<'a, 'd: 'a, PIO: UsbPioInstance> UsbHostController<'a> for PioUsbController<'a, 'd, PIO> {
    type Allocator = PioUsbAllocator<'a, 'd, PIO>;

    fn allocator(&self) -> Self::Allocator {
        PioUsbAllocator { shared: self.shared }
    }

    async fn wait_for_device_event(&mut self) -> DeviceEvent {
        loop {
            let event = {
                let mut bus = self.shared.bus.lock().await;
                let event = bus.poll_device_event();
                if matches!(event, Some(DeviceEvent::Connected(_))) {
                    bus.bus_reset(&self.shared.frame_counter).await;
                }
                event
            };
            if let Some(event) = event {
                return event;
            }
            PioUsbBus::<PIO>::wait_for_next_frame().await;
        }
    }

    async fn bus_reset(&mut self) {
        let mut bus = self.shared.bus.lock().await;
        bus.bus_reset(&self.shared.frame_counter).await
    }
}

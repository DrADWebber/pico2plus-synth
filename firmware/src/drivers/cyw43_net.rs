// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Pico Plus 2 W's Wi-Fi (the RM2 module's CYW43439; HARDWARE.md "Pico Plus 2 W") as [`hal::Net`], through
//! Embassy's `cyw43` (the chip: join, scan) over gSPI on PIO1 (`cyw43-pio`: WL_ON GPIO23, DATA 24, CS 25, CLK 29)
//! and `embassy-net` (smoltcp: DHCP, DNS, TCP and UDP sockets).
//!
//! Like the AirLift driver it talks to nothing until called: the first call powers the chip, loads its firmware
//! (231 KB, from flash: `vendor/cyw43-firmware`, Infineon's permissive binary licence) and starts two tasks on the
//! caller's executor (core 0): the chip's runner and the network stack's. Sockets are a fixed set of slots: a
//! [`Socket`] is its slot's number. Their byte buffers ([`Buffers`], ~30 KB: `TCP_SLOTS` × (`TCP_RX` + `TCP_TX`),
//! `UDP_SLOTS` × (`UDP_RX` + `UDP_TX`)) are the app's to place (the PSRAM: SRAM has no 30 KB to spare); smoltcp
//! only copies to and from them, so the PSRAM's lack of exclusive accesses doesn't matter. The chip's state (DMA,
//! wakers) and the stack's sockets stay in SRAM statics. Every call is bounded (`hal.rs`); embassy-net's futures can be dropped at any await (no
//! co-processor exchange is left half done), so the time limits are `with_timeout`s.
//!
//! **The W's LED** (WL_GPIO0, the Morse light: owner, PLAN M10.5) is the chip's, so the Wi-Fi task
//! starts the chip at power-up ([`Cyw43Net::power_up`]; joining stays on demand) and the chip's `Control` is shared
//! behind an async mutex ([`SharedControl`]): the Wi-Fi calls (scan, join, leave) and [`Cyw43Led::flush`] (the
//! Morse task's) each lock it. Streams use only the network stack, so the LED follows the Morse while one plays;
//! during a join (≤ 35 s) or a scan (≤ 10 s) the LED waits and then catches up with the last state.

use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicPtr, AtomicU8, Ordering};

use cyw43::{A4, Aligned};
use cyw43_pio::PioSpi;
use embassy_net::tcp::TcpSocket;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address, Stack, StackResources};
use embassy_rp::gpio::Output;
use embassy_rp::peripherals::PIO1;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, with_timeout};

use crate::board_ram::PicoRam;
use crate::hal::{Address, Endpoint, Ipv4, Led, Link, Net, NetError, Socket};

/// The chip's firmware and its country table, in flash (`.rodata`), 4-byte aligned as `cyw43` wants them.
static FIRMWARE: &Aligned<A4, [u8; 231_077]> = &Aligned(*include_bytes!("../../vendor/cyw43-firmware/43439A0.bin"));
static CLM: &[u8] = include_bytes!("../../vendor/cyw43-firmware/43439A0_clm.bin");
/// The RM2's NVRAM settings (as the Pico 2 W's: same module).
static NVRAM: &Aligned<A4, [u8; 742]> = &Aligned(*include_bytes!("../../vendor/cyw43-firmware/nvram_rp2040.bin"));

/// The gSPI bus as the board builds it (PIO1 state machine 0, its DMA channel, CS and the power pin).
pub type Spi = PioSpi<'static, PIO1, 0>;
type Bus = cyw43::SpiBus<Output<'static>, Spi>;

/// TCP connections at once (a stream, a server's description or browse, a spare) and their buffers.
const TCP_SLOTS: usize = 3;
const TCP_RX: usize = 8 * 1024;
const TCP_TX: usize = 1024;
/// UDP sockets (SSDP's search) and their buffers.
const UDP_SLOTS: usize = 1;
const UDP_RX: usize = 2048;
const UDP_TX: usize = 512;
const UDP_META: usize = 8;
/// smoltcp's sockets: the slots, DHCP and DNS.
const SOCKETS: usize = TCP_SLOTS + UDP_SLOTS + 2;

/// How long joining (the chip's own attempt, then DHCP), a DNS look-up, a connection and a write may take.
const JOIN_WAIT: Duration = Duration::from_secs(20);
const DHCP_WAIT: Duration = Duration::from_secs(15);
const DNS_WAIT: Duration = Duration::from_secs(8);
const CONNECT_WAIT: Duration = Duration::from_secs(10);
const WRITE_WAIT: Duration = Duration::from_secs(10);
const SCAN_WAIT: Duration = Duration::from_secs(10);
const START_WAIT: Duration = Duration::from_secs(10);

#[cfg(not(feature = "auto"))]
static mut STATE: MaybeUninit<cyw43::State> = MaybeUninit::uninit();
#[cfg(not(feature = "auto"))]
static mut RESOURCES: MaybeUninit<StackResources<SOCKETS>> = MaybeUninit::uninit();
#[cfg(not(feature = "auto"))]
static mut CONTROL: MaybeUninit<SharedControl> = MaybeUninit::uninit();

/// The chip's `Control`, shared by the Wi-Fi task's calls and the LED ([`Cyw43Led`]); core 0 only.
pub type SharedControl = Mutex<CriticalSectionRawMutex, cyw43::Control<'static>>;

/// The chip's start-up, for the LED: `CHIP_STARTING` until [`Cyw43Net::power_up`] (or the first call) has run.
static CHIP: AtomicU8 = AtomicU8::new(CHIP_STARTING);
const CHIP_STARTING: u8 = 0;
const CHIP_UP: u8 = 1;
const CHIP_FAILED: u8 = 2;
/// The shared `Control` once the chip is up (null before).
static SHARED: AtomicPtr<SharedControl> = AtomicPtr::new(core::ptr::null_mut());

/// The chip didn't start (its firmware didn't load, or no buffers): the LED's Morse goes to the backlight.
pub fn chip_failed() -> bool {
    CHIP.load(Ordering::Acquire) == CHIP_FAILED
}

/// The shared `Control`, once the chip is up.
fn shared() -> Option<&'static SharedControl> {
    if CHIP.load(Ordering::Acquire) != CHIP_UP {
        return None;
    }
    // SAFETY: set once, before `CHIP_UP` (Release), to a `'static` value never moved or written again.
    unsafe { SHARED.load(Ordering::Acquire).as_ref() }
}

/// The sockets' byte buffers (any bytes are a valid value, so memory that was never written serves). In the `auto`
/// build (PLAN M10.6) also the chip's and the stack's state (16.5 KB): there SRAM holds every board's statics, and
/// these buffers are in the PSRAM region only a Pico uses, so the state costs the Fruit Jam no SRAM. Without them
/// (no PSRAM) that build's CYW43 doesn't start.
pub struct Buffers {
    tcp: [([u8; TCP_RX], [u8; TCP_TX]); TCP_SLOTS],
    udp: [([u8; UDP_RX], [u8; UDP_TX]); UDP_SLOTS],
    #[cfg(feature = "auto")]
    state: MaybeUninit<cyw43::State>,
    #[cfg(feature = "auto")]
    resources: MaybeUninit<StackResources<SOCKETS>>,
    #[cfg(feature = "auto")]
    control: MaybeUninit<SharedControl>,
}
/// A UDP slot's packet metadata (receive, send).
type Metas = ([PacketMetadata; UDP_META], [PacketMetadata; UDP_META]);
/// Each UDP slot's metadata, written by `udp_open` before its socket borrows it. In the Pico's board-only SRAM
/// (`board_ram`, memory.x `.board_pico`), so not initialised at start-up: only a [`Cyw43Net`] (built with a
/// `PicoRam`) uses it.
static mut UDP_METAS: [MaybeUninit<Metas>; UDP_SLOTS] = [const { MaybeUninit::uninit() }; UDP_SLOTS];

/// The chip's runner. Its pool (4.4 KB) is in the Pico's board-only SRAM (`board_ram`): spawned only with a `PicoRam`.
#[embassy_executor::task]
async fn chip_task(runner: cyw43::Runner<'static, Bus>, ram: PicoRam) -> ! {
    let _ = ram;
    runner.run().await
}

/// The network stack's runner (its pool in the Pico's board-only SRAM, as `chip_task`'s).
#[embassy_executor::task]
async fn stack_task(mut runner: embassy_net::Runner<'static, cyw43::NetDriver<'static>>, ram: PicoRam) -> ! {
    let _ = ram;
    runner.run().await
}

/// The chip and the stack, once started.
struct Up {
    control: &'static SharedControl,
    stack: Stack<'static>,
}

/// The CYW43439 with embassy-net.
pub struct Cyw43Net {
    /// The power pin and bus until the first call starts the chip.
    parts: Option<(Output<'static>, Spi)>,
    up: Option<Up>,
    /// A join succeeded and no `leave` since.
    joined: bool,
    /// The last start-up failed (`alive`).
    dead: bool,
    tcp: [Option<TcpSocket<'static>>; TCP_SLOTS],
    udp: [Option<(UdpSocket<'static>, Option<Ipv4>)>; UDP_SLOTS],
    /// The sockets' buffers (none: no sockets, `NoSocket`). A slot's are borrowed by its socket only.
    buffers: Option<*mut Buffers>,
    /// The Pico's board-only SRAM is claimed: its tasks' pools and `UDP_METAS` may be used.
    ram: PicoRam,
}

impl Cyw43Net {
    /// The driver (talks to nothing until called). `power` is WL_ON (low: off), `spi` the gSPI bus, `buffers` the
    /// sockets' (none: the chip joins and scans, but opens no socket). Once only (its statics, in the Pico's
    /// board-only SRAM: `ram`).
    pub fn new(power: Output<'static>, spi: Spi, buffers: Option<&'static mut Buffers>, ram: PicoRam) -> Self {
        Cyw43Net {
            parts: Some((power, spi)),
            up: None,
            joined: false,
            dead: false,
            tcp: [const { None }; TCP_SLOTS],
            udp: [const { None }; UDP_SLOTS],
            buffers: buffers.map(core::ptr::from_mut),
            ram,
        }
    }

    /// Starts the chip now (the Wi-Fi task at power-up, for the LED; PLAN M10.5): its firmware loaded, nothing
    /// joined. Whether it is up (`alive` says the same later).
    pub async fn power_up(&mut self) -> bool {
        self.up().await.is_ok()
    }

    /// The chip and stack, started on the first call (bounded by `START_WAIT`).
    async fn up(&mut self) -> Result<&mut Up, NetError> {
        if self.parts.is_some() {
            let up = self.start().await;
            CHIP.store(if up { CHIP_UP } else { CHIP_FAILED }, Ordering::Release);
        }
        self.dead = self.up.is_none();
        self.up.as_mut().ok_or(NetError::NoModule)
    }

    /// `up`'s first time: powers the chip, loads its firmware, starts the tasks; whether it worked.
    async fn start(&mut self) -> bool {
        if let Some((power, spi)) = self.parts.take() {
            // SAFETY: the Wi-Fi task runs on an Embassy executor (core 0's), which is what this needs.
            let spawner = unsafe { embassy_executor::Spawner::for_current_executor() }.await;
            // SAFETY: `parts` is taken once, so the statics are written and borrowed once, for good.
            #[cfg(not(feature = "auto"))]
            let (state, resources, shared) = unsafe {
                (
                    (*addr_of_mut!(STATE)).write(cyw43::State::new()),
                    (*addr_of_mut!(RESOURCES)).write(StackResources::new()),
                    &mut *addr_of_mut!(CONTROL),
                )
            };
            #[cfg(feature = "auto")]
            let Some(b) = self.buffers else {
                return false;
            };
            // SAFETY: `parts` is taken once, so these fields are written and borrowed once, for good; `b` is
            // `'static` and only this driver's, and the sockets borrow only its `tcp`/`udp` fields (disjoint).
            #[cfg(feature = "auto")]
            let (state, resources, shared) = unsafe {
                (
                    (*addr_of_mut!((*b).state)).write(cyw43::State::new()),
                    (*addr_of_mut!((*b).resources)).write(StackResources::new()),
                    &mut *addr_of_mut!((*b).control),
                )
            };
            let ram = self.ram;
            let started = with_timeout(START_WAIT, async {
                let (device, mut control, runner) = cyw43::new(state, power, spi, FIRMWARE, NVRAM).await;
                if let Ok(t) = chip_task(runner, ram) {
                    spawner.spawn(t);
                }
                control.init(CLM).await;
                control.set_power_management(cyw43::PowerManagementMode::None).await;
                (device, control)
            })
            .await;
            let Ok((device, control)) = started else {
                return false;
            };
            let control: &'static SharedControl = shared.write(Mutex::new(control));
            SHARED.store(core::ptr::from_ref(control).cast_mut(), Ordering::Release);
            let seed = u64::from(embassy_rp::clocks::RoscRng.next_u32()) << 32
                | u64::from(embassy_rp::clocks::RoscRng.next_u32());
            let config = embassy_net::Config::dhcpv4(Default::default());
            let (stack, runner) = embassy_net::new(device, config, resources, seed);
            if let Ok(t) = stack_task(runner, self.ram) {
                spawner.spawn(t);
            }
            self.up = Some(Up { control, stack });
        }
        self.up.is_some()
    }

    fn stack(&self) -> Result<Stack<'static>, NetError> {
        self.up.as_ref().map(|u| u.stack).ok_or(NetError::NoModule)
    }

    fn address_now(&self) -> Result<Address, NetError> {
        let c = self.stack()?.config_v4().ok_or(NetError::NotJoined)?;
        let ip = c.address.address().octets();
        let netmask = mask(c.address.prefix_len());
        let gateway = c.gateway.map_or([0; 4], |g| g.octets());
        Ok(Address { ip, netmask, gateway })
    }

    fn tcp_slot(&mut self, s: Socket) -> Result<&mut TcpSocket<'static>, NetError> {
        self.tcp
            .get_mut(usize::from(s.0))
            .and_then(Option::as_mut)
            .ok_or(NetError::Protocol)
    }
}

/// A prefix length as a netmask (`24` → 255.255.255.0).
fn mask(prefix: u8) -> Ipv4 {
    let bits = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    };
    bits.to_be_bytes()
}

fn endpoint(to: Endpoint) -> IpEndpoint {
    let [a, b, c, d] = to.ip;
    IpEndpoint::new(IpAddress::Ipv4(Ipv4Address::new(a, b, c, d)), to.port)
}

impl Net for Cyw43Net {
    const CHIP: Option<&'static str> = Some("CYW43439");
    const FIRMWARE: &'static str = "embassy cyw43";

    async fn version(&mut self, out: &mut [u8]) -> Result<usize, NetError> {
        self.up().await?;
        let text = b"0.7";
        let n = text.len().min(out.len());
        out[..n].copy_from_slice(&text[..n]);
        Ok(n)
    }

    async fn scan(&mut self, found: &mut dyn FnMut(&[u8])) -> Result<usize, NetError> {
        let up = self.up().await?;
        let mut n = 0;
        let _ = with_timeout(SCAN_WAIT, async {
            let mut control = up.control.lock().await;
            let mut scanner = control.scan(Default::default()).await;
            while let Some(bss) = scanner.next().await {
                let len = usize::from(bss.ssid_len).min(bss.ssid.len());
                found(&bss.ssid[..len]);
                n += 1;
            }
        })
        .await;
        Ok(n)
    }

    async fn join(&mut self, ssid: &[u8], passphrase: &[u8]) -> Result<Address, NetError> {
        let ssid = core::str::from_utf8(ssid).map_err(|_| NetError::TooLong)?;
        if ssid.len() > 32 || passphrase.len() > 64 {
            return Err(NetError::TooLong);
        }
        self.up().await?;
        let up = self.up.as_mut().ok_or(NetError::NoModule)?;
        let options = if passphrase.is_empty() {
            cyw43::JoinOptions::new_open()
        } else {
            cyw43::JoinOptions::new(passphrase)
        };
        let control = up.control;
        match with_timeout(JOIN_WAIT, async { control.lock().await.join(ssid, options).await }).await {
            Err(_) => return Err(NetError::Timeout),
            Ok(Err(cyw43::JoinError::NetworkNotFound)) => return Err(NetError::JoinFailed(Link::NoNetwork)),
            Ok(Err(_)) => return Err(NetError::JoinFailed(Link::Failed)),
            Ok(Ok(())) => {}
        }
        let stack = up.stack;
        self.joined = true;
        if with_timeout(DHCP_WAIT, stack.wait_config_up()).await.is_err() {
            return Err(NetError::Timeout);
        }
        self.address_now()
    }

    async fn leave(&mut self) -> Result<(), NetError> {
        let up = self.up().await?;
        up.control.lock().await.leave().await;
        self.joined = false;
        Ok(())
    }

    async fn link(&mut self) -> Result<Link, NetError> {
        if self.up.is_none() {
            return Ok(Link::Down);
        }
        let stack = self.stack()?;
        Ok(match (self.joined, stack.is_link_up(), stack.is_config_up()) {
            (false, _, _) => Link::Down,
            (true, false, _) => Link::Lost,
            (true, true, false) => Link::Joining,
            (true, true, true) => Link::Up,
        })
    }

    async fn address(&mut self) -> Result<Address, NetError> {
        self.address_now()
    }

    async fn resolve(&mut self, host: &[u8]) -> Result<Ipv4, NetError> {
        let host = core::str::from_utf8(host).map_err(|_| NetError::Dns)?;
        let stack = self.stack()?;
        let found = with_timeout(DNS_WAIT, stack.dns_query(host, embassy_net::dns::DnsQueryType::A))
            .await
            .map_err(|_| NetError::Timeout)?
            .map_err(|_| NetError::Dns)?;
        match found.first() {
            Some(IpAddress::Ipv4(a)) => Ok(a.octets()),
            _ => Err(NetError::Dns),
        }
    }

    async fn tcp_connect(&mut self, to: Endpoint) -> Result<Socket, NetError> {
        let stack = self.stack()?;
        if !self.joined {
            return Err(NetError::NotJoined);
        }
        let i = self.tcp.iter().position(Option::is_none).ok_or(NetError::NoSocket)?;
        let buffers = self.buffers.ok_or(NetError::NoSocket)?;
        // SAFETY: `buffers` is `'static` and only this driver's; slot `i` is free, so no socket borrows its buffers;
        // the one made here does until `tcp_close` drops it (or a failed connect below).
        let (rx, tx) = unsafe {
            let b = &mut (*buffers).tcp[i];
            (&mut b.0[..], &mut b.1[..])
        };
        let mut socket = TcpSocket::new(stack, rx, tx);
        socket.set_timeout(Some(Duration::from_secs(30)));
        match with_timeout(CONNECT_WAIT, socket.connect(endpoint(to))).await {
            Ok(Ok(())) => {
                self.tcp[i] = Some(socket);
                Ok(Socket(i as u8))
            }
            Ok(Err(_)) => Err(NetError::Refused),
            Err(_) => Err(NetError::Timeout),
        }
    }

    async fn tcp_write(&mut self, s: Socket, data: &[u8]) -> Result<usize, NetError> {
        if data.is_empty() {
            return Ok(0);
        }
        let socket = self.tcp_slot(s)?;
        match with_timeout(WRITE_WAIT, socket.write(data)).await {
            Ok(Ok(0)) | Ok(Err(_)) => Err(NetError::Closed),
            Ok(Ok(n)) => Ok(n),
            Err(_) => Err(NetError::Timeout),
        }
    }

    async fn tcp_read(&mut self, s: Socket, buf: &mut [u8], wait: Duration) -> Result<usize, NetError> {
        let socket = self.tcp_slot(s)?;
        match with_timeout(wait, socket.read(buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => Err(NetError::Closed),
            Ok(Ok(n)) => Ok(n),
            Err(_) => Err(NetError::Timeout),
        }
    }

    async fn tcp_close(&mut self, s: Socket) -> Result<(), NetError> {
        let Some(slot) = self.tcp.get_mut(usize::from(s.0)) else {
            return Err(NetError::Protocol);
        };
        if let Some(mut socket) = slot.take() {
            socket.close();
            let _ = with_timeout(Duration::from_millis(500), socket.flush()).await;
            socket.abort();
        }
        Ok(())
    }

    async fn udp_open(&mut self, port: u16, group: Option<Ipv4>) -> Result<Socket, NetError> {
        let stack = self.stack()?;
        if !self.joined {
            return Err(NetError::NotJoined);
        }
        let i = self.udp.iter().position(Option::is_none).ok_or(NetError::NoSocket)?;
        let buffers = self.buffers.ok_or(NetError::NoSocket)?;
        // SAFETY: as `tcp_connect`'s: slot `i` is free; its socket borrows the buffers until `udp_close`.
        let (rx_meta, tx_meta, rx, tx) = unsafe {
            let m = (*addr_of_mut!(UDP_METAS))[i]
                .write(([PacketMetadata::EMPTY; UDP_META], [PacketMetadata::EMPTY; UDP_META]));
            let b = &mut (*buffers).udp[i];
            (&mut m.0[..], &mut m.1[..], &mut b.0[..], &mut b.1[..])
        };
        let mut socket = UdpSocket::new(stack, rx_meta, rx, tx_meta, tx);
        socket.bind(port).map_err(|_| NetError::NoSocket)?;
        if let Some([a, b, c, d]) = group {
            stack
                .join_multicast_group(Ipv4Address::new(a, b, c, d))
                .map_err(|_| NetError::NoSocket)?;
        }
        self.udp[i] = Some((socket, group));
        Ok(Socket(i as u8))
    }

    async fn udp_send(&mut self, s: Socket, to: Endpoint, data: &[u8]) -> Result<(), NetError> {
        let (socket, _) = self
            .udp
            .get_mut(usize::from(s.0))
            .and_then(Option::as_mut)
            .ok_or(NetError::Protocol)?;
        match with_timeout(WRITE_WAIT, socket.send_to(data, endpoint(to))).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(NetError::TooLong),
            Err(_) => Err(NetError::Timeout),
        }
    }

    async fn udp_recv(
        &mut self,
        s: Socket,
        buf: &mut [u8],
        wait: Duration,
    ) -> Result<Option<(usize, Endpoint)>, NetError> {
        let (socket, _) = self
            .udp
            .get_mut(usize::from(s.0))
            .and_then(Option::as_mut)
            .ok_or(NetError::Protocol)?;
        match with_timeout(wait, socket.recv_from(buf)).await {
            Ok(Ok((n, meta))) => match meta.endpoint.addr {
                IpAddress::Ipv4(a) => Ok(Some((
                    n,
                    Endpoint {
                        ip: a.octets(),
                        port: meta.endpoint.port,
                    },
                ))),
                #[allow(unreachable_patterns)]
                _ => Ok(None),
            },
            // A datagram longer than the buffer (dropped), or none in time.
            Ok(Err(_)) | Err(_) => Ok(None),
        }
    }

    async fn udp_close(&mut self, s: Socket) -> Result<(), NetError> {
        let Some(slot) = self.udp.get_mut(usize::from(s.0)) else {
            return Err(NetError::Protocol);
        };
        if let Some((mut socket, group)) = slot.take() {
            socket.close();
            if let (Some([a, b, c, d]), Ok(stack)) = (group, self.stack()) {
                let _ = stack.leave_multicast_group(Ipv4Address::new(a, b, c, d));
            }
        }
        Ok(())
    }

    fn alive(&self) -> bool {
        !self.dead
    }

    fn diagnose(&self, out: &mut impl core::fmt::Write) {
        let _ = out.write_str("the CYW43439 didn't start (its firmware didn't load in 10 s)");
    }
}

/// The Plus 2 W's LED (the CYW43439's WL_GPIO0) as the Morse light (owner; SPEC §15.6), with the GFX
/// Pack's backlight `B` if there is one. `set`/`show` only remember the state (they can't wait); [`Cyw43Led::flush`]
/// (the Morse task, after each `show`) sends it to the chip through the shared `Control` (an ioctl through the chip's
/// runner, ~1 ms; it waits while a join or scan holds the chip). The backlight stays steadily on (white) while the
/// chip starts or runs, and sends the Morse itself if the chip didn't start.
pub struct Cyw43Led<B> {
    backlight: Option<B>,
    /// The state asked for, and the one last sent to the chip.
    want: bool,
    sent: Option<bool>,
}

impl<B: Led> Cyw43Led<B> {
    /// The LED (off until the chip is up) and the backlight, if any.
    pub fn new(backlight: Option<B>) -> Self {
        Cyw43Led {
            backlight,
            want: false,
            sent: None,
        }
    }

    /// Sends the last state to the chip's LED, if it changed and the chip is up.
    pub async fn flush(&mut self) {
        let Some(control) = shared() else {
            return;
        };
        if self.sent != Some(self.want) {
            control.lock().await.gpio_set(0, self.want).await;
            self.sent = Some(self.want);
        }
    }
}

impl<B: Led> Led for Cyw43Led<B> {
    fn set(&mut self, on: bool) {
        self.show(on, synth_core::ui::morse::Colour::White);
    }

    fn show(&mut self, on: bool, colour: synth_core::ui::morse::Colour) {
        self.want = on;
        if let Some(b) = &mut self.backlight {
            if chip_failed() {
                b.show(on, colour);
            } else {
                b.show(true, synth_core::ui::morse::Colour::White);
            }
        }
    }
}

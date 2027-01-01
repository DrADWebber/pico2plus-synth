// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Fruit Jam's ESP32-C6 Wi-Fi co-processor running Adafruit's nina-fw ("AirLift"), behind [`Net`] (PLAN M8.23,
//! SPEC §15.3, HARDWARE.md). Every frame is written and parsed by synth-core's host-tested `net::airlift` and
//! `net::airlift_cmd`; this file only moves the bytes.
//!
//! **Wiring:** SPI1 (SCK 30, MOSI 31, MISO 28; mode 0, 8 MHz), chip select 46 by hand, BUSY/ACK 3 (input, pulled up
//! so a missing chip reads as busy and times out). GPIO0/IRQ (23) and reset (22) are not ours: 23 is read by the
//! jack task, and 22 is the codec's reset too (below).
//!
//! **Reset:** the C6 shares its reset with the codec (HARDWARE.md trap), and pulsing it after start-up would wipe the
//! codec's set-up. `main` pulses 22 once at power-up, before the codec is set up; that pulse is also the C6's reset,
//! and its 10 k pull-up on GPIO0 (23) makes it boot nina-fw (not its ROM loader). So this driver never touches
//! reset: it only waits until [`BOOT_MS`] after power-up for nina-fw to have started. A C6 that hangs stays hung
//! until the board restarts (`b`): every call then fails with [`NetError::NoModule`] after at most a second.
//!
//! **Handshake** (as CircuitPython's `adafruit_esp32spi`): for each request and each reply, wait for BUSY low (the C6
//! ready), CS low, wait for BUSY high (the C6 saw CS), clock the bytes, CS high. Every wait is bounded. A reply that
//! never comes leaves nina-fw out of step for one more exchange (it fails with [`NetError::Protocol`]), then it is in
//! step again.
//!
//! **Core 0 time:** the SPI is blocking (no DMA channel needed), at most [`CHUNK`] bytes of a request (~0.3 ms) or
//! [`READ_CHUNK`] of a reply (~1.5 ms) between yields to the executor; a wait for BUSY spins for up to [`SPIN`], then
//! polls a timer. The synth's voices on core 0 render in an interrupt and never wait for this.
//!
//! **Throughput** (board, SomaFM ~143 ms away): a TCP stream gets about one receive window of the C6
//! (~4.3 KB) per round trip, so every await between the data's arrival and its read adds to the round trip. Before,
//! each await cost ~3 ms (the other core-0 tasks run meanwhile) and a read had ~14 of them (~35–50 ms a read), and
//! Wi-Fi power save (nina-fw's default) let the C6 hear the access point only once a beacon: ~16–20 KB/s, under a
//! 128 kbps stream's 16 KB/s at times. Now: spinning waits, a segment per yield, power save off after joining:
//! ~28–30 KB/s from that server, its window's ceiling (4320 B / 143 ms = 30 KB/s; nearer servers give more). A
//! 4 ms poll instead of 10 ms gained nothing measurable (each await still costs a few ms) and was dropped.
//!
//! **Memory:** the driver holds a 256-byte request buffer and a 320-byte reply buffer (network names, small replies);
//! TCP and UDP data are read straight into the caller's buffer.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_futures::yield_now;
use embassy_rp::gpio::{Input, Output};
use embassy_rp::peripherals::SPI1;
use embassy_rp::spi::{self, Blocking, Spi};
use embassy_time::{Duration, Instant, Timer};
use synth_core::net::airlift::{LenWidth, MAX_FRAME, ReplyError, ReplyParser};
use synth_core::net::airlift_cmd::{self as cmd, Mode, Request};

use crate::hal::{Address, Endpoint, Ipv4, Link, Net, NetError, Socket};

/// The SPI clock (CircuitPython's for the Fruit Jam).
pub const SPI_HZ: u32 = 8_000_000;
/// nina-fw has started by this long after power-up (it needs ~750 ms after its reset, which `main` gives within the
/// first ~50 ms).
pub const BOOT_MS: u64 = 1500;
/// The request buffer: the longest request is a TCP send of [`WRITE_MAX`] bytes, or a host name of up to ~245.
const TX_LEN: usize = 256;
/// Bytes one TCP or UDP send passes to nina-fw (its frame: 9 bytes around the data, padded to 4).
pub const WRITE_MAX: usize = TX_LEN - 12;
/// The reply buffer (a scan's network names; everything else is a few bytes).
const RX_LEN: usize = 320;
/// The longest wait for BUSY low before talking to a chip that has answered before (CircuitPython's 10 s); a chip
/// that hasn't (or timed out last time) gets [`READY_PROBE`].
const READY: Duration = Duration::from_secs(10);
const READY_PROBE: Duration = Duration::from_secs(1);
/// The longest wait for BUSY high after CS low.
const ACK: Duration = Duration::from_secs(1);
/// A TCP connect is made inside nina-fw's command (BUSY stays high meanwhile).
const CONNECT_WAIT: Duration = Duration::from_secs(20);
/// Joining, up to an address.
const JOIN_WAIT: Duration = Duration::from_secs(20);
/// After a TCP connect is accepted, until nina-fw reports the socket established.
const ESTABLISH_WAIT: Duration = Duration::from_secs(3);
/// How often a socket is polled for data.
const POLL: Duration = Duration::from_millis(10);
/// How often `tcp_read` asks, while nothing comes, whether the connection was closed (one question per poll
/// otherwise, not three).
const CLOSED_CHECK: Duration = Duration::from_millis(50);
/// Bytes clocked between yields to the executor.
pub const CHUNK: usize = 256;
/// Bytes of a reply read between yields (TCP data: a whole segment, ~1.5 ms at 8 MHz).
const READ_CHUNK: usize = 1536;
/// How long a wait for BUSY spins before it polls a timer.
const SPIN: Duration = Duration::from_micros(300);

/// `tcp_read`'s counts since start-up (wrapping), for `net stats`: `Available` questions asked, and how many of them
/// found nothing waiting.
pub static ASKED: AtomicU32 = AtomicU32::new(0);
pub static EMPTY: AtomicU32 = AtomicU32::new(0);
pub static WAIT_US: AtomicU32 = AtomicU32::new(0);
pub static YIELD_US: AtomicU32 = AtomicU32::new(0);
pub static XFER_US: AtomicU32 = AtomicU32::new(0);

/// The SPI as the board makes it: SPI1, blocking.
pub type Bus = Spi<'static, SPI1, Blocking>;

/// The SPI's settings: mode 0 at [`SPI_HZ`].
pub fn spi_config() -> spi::Config {
    let mut c = spi::Config::default();
    c.frequency = SPI_HZ;
    c
}

/// Chip select low while it lives (high again if a future is dropped mid-exchange).
struct Selected<'a, 'd>(&'a mut Output<'d>);

impl<'a, 'd> Selected<'a, 'd> {
    fn new(cs: &'a mut Output<'d>) -> Self {
        cs.set_low();
        Selected(cs)
    }
}

impl Drop for Selected<'_, '_> {
    fn drop(&mut self) {
        self.0.set_high();
    }
}

/// Waits until BUSY reads `high`, at most `limit`: false if it didn't.
async fn wait_busy(busy: &Input<'_>, high: bool, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        if busy.is_high() == high {
            WAIT_US.fetch_add(start.elapsed().as_micros() as u32, Ordering::Relaxed);
            return true;
        }
        let waited = start.elapsed();
        if waited >= limit {
            return false;
        }
        if waited < SPIN {
            // Most answers come within this: spin rather than give core 0 to the other tasks (an await costs ~3 ms
            // while a stream plays, and a read takes eight of these waits).
            continue;
        }
        // Answers come within microseconds while the chip is idle; a long command (a scan, a connect) takes seconds.
        Timer::after(if waited < Duration::from_millis(2) {
            Duration::from_micros(50)
        } else {
            Duration::from_millis(1)
        })
        .await;
    }
}

/// A refused reply as an error.
fn reply_error(e: ReplyError) -> NetError {
    match e {
        ReplyError::TooLong => NetError::TooLong,
        _ => NetError::Protocol,
    }
}

/// The SPI, its chip select and BUSY.
struct Port<'d> {
    spi: Spi<'d, SPI1, Blocking>,
    cs: Output<'d>,
    busy: Input<'d>,
    /// The chip answered the last exchange.
    alive: bool,
    /// The wait that ran out last (diagnostics for the console).
    stuck: &'static str,
    /// BUSY's pin, for the console (`"GPIO 3"`).
    busy_name: &'static str,
}

impl Port<'_> {
    /// The error for a wait that ran out: no module if it never answered (or stopped answering), else a timeout.
    fn lost(&mut self, at: &'static str) -> NetError {
        self.stuck = at;
        let was = self.alive;
        self.alive = false;
        if was { NetError::Timeout } else { NetError::NoModule }
    }

    /// Sends one request frame.
    async fn send(&mut self, frame: &[u8]) -> Result<(), NetError> {
        let boot = Instant::from_millis(BOOT_MS);
        if Instant::now() < boot {
            Timer::at(boot).await;
        }
        let limit = if self.alive { READY } else { READY_PROBE };
        if !wait_busy(&self.busy, false, limit).await {
            return Err(self.lost("BUSY low before a request"));
        }
        let sel = Selected::new(&mut self.cs);
        if !wait_busy(&self.busy, true, ACK).await {
            drop(sel);
            return Err(self.lost("BUSY high after CS low (request)"));
        }
        for (i, piece) in frame.chunks(CHUNK).enumerate() {
            if i > 0 {
                yield_now().await;
            }
            self.spi.blocking_write(piece).map_err(|_| NetError::Protocol)?;
        }
        drop(sel);
        Ok(())
    }

    /// Reads the reply to `cmd` (waiting at most `limit` for the chip to be ready with it); its parameters in `data`.
    async fn receive<'b>(
        &mut self,
        cmd: u8,
        width: LenWidth,
        data: &'b mut [u8],
        limit: Duration,
    ) -> Result<ReplyParser<'b>, NetError> {
        if !wait_busy(&self.busy, false, limit).await {
            return Err(self.lost("BUSY low before the reply"));
        }
        let sel = Selected::new(&mut self.cs);
        if !wait_busy(&self.busy, true, ACK).await {
            drop(sel);
            return Err(self.lost("BUSY high after CS low (reply)"));
        }
        let mut parser = ReplyParser::new(cmd, width, data);
        let mut chunk = [0u8; 32];
        // Most replies are a few bytes: the first read is short.
        let mut want = 16;
        let (mut read, mut since_yield) = (0usize, 0usize);
        loop {
            if read > MAX_FRAME + chunk.len() {
                return Err(NetError::Protocol);
            }
            if since_yield >= READ_CHUNK {
                since_yield = 0;
                let t = Instant::now();
                yield_now().await;
                YIELD_US.fetch_add(t.elapsed().as_micros() as u32, Ordering::Relaxed);
            }
            let piece = chunk.get_mut(..want).unwrap_or(&mut []);
            let t = Instant::now();
            self.spi.blocking_read(piece).map_err(|_| NetError::Protocol)?;
            XFER_US.fetch_add(t.elapsed().as_micros() as u32, Ordering::Relaxed);
            read += piece.len();
            since_yield += piece.len();
            match parser.feed(piece) {
                Ok(Some(_)) => break,
                Ok(None) => want = chunk.len(),
                Err(e) => return Err(reply_error(e)),
            }
        }
        drop(sel);
        self.alive = true;
        Ok(parser)
    }
}

/// The ESP32-C6 with nina-fw.
pub struct Airlift<'d> {
    port: Port<'d>,
    tx: [u8; TX_LEN],
    rx: [u8; RX_LEN],
}

impl<'d> Airlift<'d> {
    /// The driver on its SPI (made with [`spi_config`]), chip select (an output, high) and BUSY (an input, pulled
    /// up; `busy_name` its pin for the console, `"GPIO 3"`). Talks to nothing until called.
    pub fn new(spi: Spi<'d, SPI1, Blocking>, cs: Output<'d>, busy: Input<'d>, busy_name: &'static str) -> Self {
        Airlift {
            port: Port {
                spi,
                cs,
                busy,
                alive: false,
                stuck: "",
                busy_name,
            },
            tx: [0; TX_LEN],
            rx: [0; RX_LEN],
        }
    }

    /// One request and its reply (parameters in `data`, waiting at most `limit` for it).
    async fn call<'b>(
        port: &mut Port<'d>,
        tx: &mut [u8; TX_LEN],
        req: Request<'_>,
        data: &'b mut [u8],
        limit: Duration,
    ) -> Result<ReplyParser<'b>, NetError> {
        let n = req.write(tx).ok_or(NetError::TooLong)?;
        port.send(tx.get(..n).unwrap_or(&[])).await?;
        port.receive(req.cmd(), req.reply_width(), data, limit).await
    }

    /// A request answered with "done" or not.
    async fn ok(&mut self, req: Request<'_>) -> Result<bool, NetError> {
        let r = Self::call(&mut self.port, &mut self.tx, req, &mut self.rx, READY).await?;
        cmd::reply_ok(&r).ok_or(NetError::Protocol)
    }

    /// A request answered with one byte.
    async fn byte(&mut self, req: Request<'_>) -> Result<u8, NetError> {
        let r = Self::call(&mut self.port, &mut self.tx, req, &mut self.rx, READY).await?;
        cmd::reply_u8(&r).ok_or(NetError::Protocol)
    }

    /// A request answered with a 16-bit number.
    async fn word(&mut self, req: Request<'_>) -> Result<u16, NetError> {
        let r = Self::call(&mut self.port, &mut self.tx, req, &mut self.rx, READY).await?;
        cmd::reply_u16(&r).ok_or(NetError::Protocol)
    }

    /// A free socket.
    async fn socket(&mut self) -> Result<u8, NetError> {
        match self.byte(Request::GetSocket).await? {
            cmd::NO_SOCKET => Err(NetError::NoSocket),
            s => Ok(s),
        }
    }

    /// The TCP socket is established.
    async fn established(&mut self, socket: u8) -> Result<bool, NetError> {
        Ok(self.byte(Request::ClientState { socket }).await? == cmd::SOCKET_ESTABLISHED)
    }

    /// Reads at most `buf.len()` of the `waiting` bytes of `socket` into `buf`: how many came.
    async fn read_into(
        port: &mut Port<'d>,
        tx: &mut [u8; TX_LEN],
        socket: u8,
        waiting: u16,
        buf: &mut [u8],
    ) -> Result<usize, NetError> {
        let max = usize::from(waiting).min(buf.len()).min(usize::from(cmd::MAX_READ));
        let req = Request::Read {
            socket,
            max: max as u16,
        };
        let r = Self::call(port, tx, req, buf, READY).await?;
        Ok(r.param(0).map_or(0, <[u8]>::len))
    }
}

/// arduino-esp32 3.x's "station not started" status (`WiFiType.h`).
const WL_STOPPED: u8 = 254;

/// A `GET_CONN_STATUS` answer as a link state.
fn link_of(status: u8) -> Result<Link, NetError> {
    match status {
        cmd::WL_CONNECTED => Ok(Link::Up),
        cmd::WL_NO_SSID_AVAIL => Ok(Link::NoNetwork),
        cmd::WL_CONNECT_FAILED => Ok(Link::Failed),
        cmd::WL_CONNECTION_LOST => Ok(Link::Lost),
        // nina-fw 3.x (arduino-esp32 3.x) answers WL_STOPPED until the station has started (a scan or a join):
        // seen on the board, as the first `wifi` after start-up.
        cmd::WL_IDLE_STATUS | cmd::WL_DISCONNECTED | cmd::WL_SCAN_COMPLETED | WL_STOPPED => Ok(Link::Down),
        cmd::WL_NO_MODULE => Err(NetError::NoModule),
        _ => Err(NetError::Protocol),
    }
}

impl Airlift<'_> {
    /// Sends `connect` for `socket` and waits until the connection is there; `refused` if it doesn't come to be.
    async fn open(&mut self, socket: u8, connect: Request<'_>, refused: NetError) -> Result<Socket, NetError> {
        let r = Self::call(&mut self.port, &mut self.tx, connect, &mut self.rx, CONNECT_WAIT).await?;
        let accepted = cmd::reply_ok(&r).ok_or(NetError::Protocol)?;
        if accepted {
            let start = Instant::now();
            while start.elapsed() < ESTABLISH_WAIT {
                if self.established(socket).await? {
                    return Ok(Socket(socket));
                }
                Timer::after(POLL).await;
            }
        }
        let _ = self.ok(Request::Close { socket }).await;
        Err(refused)
    }
}

impl Net for Airlift<'_> {
    const CHIP: Option<&'static str> = Some("ESP32-C6");
    const TLS: bool = true;
    const FIRMWARE: &'static str = "nina-fw";

    fn alive(&self) -> bool {
        self.port.alive
    }

    /// BUSY's level now, and the wait that ran out last.
    fn diagnose(&self, out: &mut impl core::fmt::Write) {
        let _ = write!(
            out,
            "BUSY ({}) reads {}; waited in vain for {}",
            self.port.busy_name,
            if self.port.busy.is_high() { "high" } else { "low" },
            self.port.stuck
        );
    }

    async fn version(&mut self, out: &mut [u8]) -> Result<usize, NetError> {
        let r = Self::call(
            &mut self.port,
            &mut self.tx,
            Request::FirmwareVersion,
            &mut self.rx,
            READY,
        )
        .await?;
        let v = cmd::reply_version(&r).ok_or(NetError::Protocol)?.as_bytes();
        let n = v.len().min(out.len());
        out.get_mut(..n)
            .unwrap_or(&mut [])
            .copy_from_slice(v.get(..n).unwrap_or(&[]));
        Ok(n)
    }

    async fn scan(&mut self, found: &mut dyn FnMut(&[u8])) -> Result<usize, NetError> {
        if !self.ok(Request::StartScan).await? {
            return Err(NetError::Protocol);
        }
        // As CircuitPython: the results after ~2 s, asked again (up to 3 times) while there are none. nina-fw scans
        // inside the command, BUSY high for seconds.
        for attempt in 0..3 {
            Timer::after_secs(2).await;
            let r = Self::call(&mut self.port, &mut self.tx, Request::ScanResults, &mut self.rx, READY).await?;
            let n = r.count();
            if n > 0 || attempt == 2 {
                for i in 0..n {
                    if let Some(name) = r.param(i) {
                        found(name);
                    }
                }
                return Ok(n);
            }
        }
        Ok(0)
    }

    async fn join(&mut self, ssid: &[u8], passphrase: &[u8]) -> Result<Address, NetError> {
        let sent = self.ok(Request::Join { ssid, passphrase }).await;
        // The passphrase was in the request buffer: not kept there.
        self.tx.fill(0);
        if !sent? {
            return Err(NetError::JoinFailed(Link::Failed));
        }
        let start = Instant::now();
        loop {
            Timer::after_millis(250).await;
            match self.link().await? {
                Link::Up => {
                    let a = self.address().await?;
                    if a.ip != [0; 4] {
                        // Power save off: with it, the C6 hears the access point once a beacon (~100 ms) and a
                        // stream got ~20 KB/s (board). Without it, more current, but no cap.
                        let _ = self.ok(Request::PowerSave(false)).await;
                        return Ok(a);
                    }
                }
                l @ (Link::NoNetwork | Link::Failed) => return Err(NetError::JoinFailed(l)),
                _ => {}
            }
            if start.elapsed() >= JOIN_WAIT {
                return Err(NetError::Timeout);
            }
        }
    }

    async fn leave(&mut self) -> Result<(), NetError> {
        if self.ok(Request::Disconnect).await? {
            Ok(())
        } else {
            Err(NetError::Protocol)
        }
    }

    async fn link(&mut self) -> Result<Link, NetError> {
        link_of(self.byte(Request::Status).await?)
    }

    async fn address(&mut self) -> Result<Address, NetError> {
        let r = Self::call(&mut self.port, &mut self.tx, Request::IpAddress, &mut self.rx, READY).await?;
        match (cmd::reply_ip(&r, 0), cmd::reply_ip(&r, 1), cmd::reply_ip(&r, 2)) {
            (Some(ip), Some(netmask), Some(gateway)) => Ok(Address { ip, netmask, gateway }),
            _ => Err(NetError::Protocol),
        }
    }

    async fn resolve(&mut self, host: &[u8]) -> Result<Ipv4, NetError> {
        if !self.ok(Request::Resolve(host)).await? {
            return Err(NetError::Dns);
        }
        let r = Self::call(&mut self.port, &mut self.tx, Request::HostAddress, &mut self.rx, READY).await?;
        match cmd::reply_ip(&r, 0) {
            Some([0, 0, 0, 0]) => Err(NetError::Dns),
            Some(ip) => Ok(ip),
            None => Err(NetError::Protocol),
        }
    }

    async fn tcp_connect(&mut self, to: Endpoint) -> Result<Socket, NetError> {
        let socket = self.socket().await?;
        let req = Request::Connect {
            socket,
            ip: to.ip,
            port: to.port,
            mode: Mode::Tcp,
        };
        self.open(socket, req, NetError::Refused).await
    }

    async fn tls_connect(&mut self, host: &[u8], port: u16) -> Result<Socket, NetError> {
        let socket = self.socket().await?;
        let req = Request::ConnectTls { socket, host, port };
        self.open(socket, req, NetError::Secure).await
    }

    async fn tcp_write(&mut self, s: Socket, data: &[u8]) -> Result<usize, NetError> {
        let piece = data.get(..data.len().min(WRITE_MAX)).unwrap_or(&[]);
        if piece.is_empty() {
            return Ok(0);
        }
        let n = usize::from(
            self.word(Request::Send {
                socket: s.0,
                data: piece,
            })
            .await?,
        );
        if n == 0 {
            return Err(if self.established(s.0).await? {
                NetError::Timeout
            } else {
                NetError::Closed
            });
        }
        Ok(n.min(piece.len()))
    }

    async fn tcp_read(&mut self, s: Socket, buf: &mut [u8], wait: Duration) -> Result<usize, NetError> {
        if buf.is_empty() {
            return Ok(0);
        }
        let start = Instant::now();
        let mut check = start + CLOSED_CHECK;
        loop {
            let waiting = self.word(Request::Available { socket: s.0 }).await?;
            ASKED.fetch_add(1, Ordering::Relaxed);
            if waiting > 0 {
                let got = Self::read_into(&mut self.port, &mut self.tx, s.0, waiting, buf).await?;
                if got > 0 {
                    return Ok(got);
                }
            } else {
                EMPTY.fetch_add(1, Ordering::Relaxed);
                let late = start.elapsed() >= wait;
                if late || Instant::now() >= check {
                    check = Instant::now() + CLOSED_CHECK;
                    if !self.established(s.0).await? && self.word(Request::Available { socket: s.0 }).await? == 0 {
                        // Closed, and nothing came in between the two questions.
                        return Err(NetError::Closed);
                    }
                }
            }
            if start.elapsed() >= wait {
                return Err(NetError::Timeout);
            }
            Timer::after(POLL).await;
        }
    }

    async fn tcp_close(&mut self, s: Socket) -> Result<(), NetError> {
        self.ok(Request::Close { socket: s.0 }).await.map(|_| ())
    }

    async fn udp_open(&mut self, port: u16, group: Option<Ipv4>) -> Result<Socket, NetError> {
        let socket = self.socket().await?;
        let req = Request::ListenUdp {
            socket,
            port,
            multicast: group,
        };
        if self.ok(req).await? {
            Ok(Socket(socket))
        } else {
            Err(NetError::Refused)
        }
    }

    async fn udp_send(&mut self, s: Socket, to: Endpoint, data: &[u8]) -> Result<(), NetError> {
        let socket = s.0;
        let dest = Request::Connect {
            socket,
            ip: to.ip,
            port: to.port,
            mode: Mode::Udp,
        };
        if !self.ok(dest).await? {
            return Err(NetError::Refused);
        }
        for piece in data.chunks(WRITE_MAX) {
            if !self.ok(Request::UdpWrite { socket, data: piece }).await? {
                return Err(NetError::Protocol);
            }
        }
        if self.ok(Request::UdpSend { socket }).await? {
            Ok(())
        } else {
            Err(NetError::Refused)
        }
    }

    async fn udp_recv(
        &mut self,
        s: Socket,
        buf: &mut [u8],
        wait: Duration,
    ) -> Result<Option<(usize, Endpoint)>, NetError> {
        let socket = s.0;
        let start = Instant::now();
        loop {
            let waiting = self.word(Request::Available { socket }).await?;
            if waiting > 0 {
                let got = Self::read_into(&mut self.port, &mut self.tx, socket, waiting, buf).await?;
                let r = Self::call(
                    &mut self.port,
                    &mut self.tx,
                    Request::Remote { socket },
                    &mut self.rx,
                    READY,
                )
                .await?;
                let (ip, port) = cmd::reply_remote(&r).ok_or(NetError::Protocol)?;
                // The rest of a datagram longer than `buf` is dropped (else it would come back as the next one).
                let mut left = usize::from(waiting).saturating_sub(got);
                let mut tries = 0;
                while left > 0 && tries < 16 {
                    let n = Self::read_into(&mut self.port, &mut self.tx, socket, left as u16, &mut self.rx).await?;
                    left = left.saturating_sub(n.max(1));
                    tries += 1;
                }
                return Ok(Some((got, Endpoint { ip, port })));
            }
            if start.elapsed() >= wait {
                return Ok(None);
            }
            Timer::after(POLL).await;
        }
    }

    async fn udp_close(&mut self, s: Socket) -> Result<(), NetError> {
        self.ok(Request::Close { socket: s.0 }).await.map(|_| ())
    }
}

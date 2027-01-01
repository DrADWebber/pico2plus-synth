// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The traits board-independent code (`src/app/`, `main.rs`) uses to reach the hardware (SPEC §15.3, PLAN M10.2).
//! A board (`src/boards/<board>.rs`) builds its drivers (`drivers/`) from its pins and hands them over as these
//! traits' implementations, named through type aliases (`board::Audio`, `board::Led`, …): selected at build time,
//! so every call is static (no `dyn`; core 1's audio loop stays as fast as before).
//!
//! - [`AudioOut`]: the sample stream to the DAC (I2S on PIO0 + DMA 0, `drivers::i2s_pio`: the Fruit Jam's
//!   TLV320DAC3100, the Pico Audio Pack's PCM5100A).
//! - [`Led`]: a single status light (Fruit Jam: the red LED, `drivers::gpio_led`; GFX Pack: the RGB backlight,
//!   `drivers::rgb_led`).
//! - [`Pixels`]: a row of colour lights (Fruit Jam: 5 NeoPixels, `drivers::neopixel`).
//! - [`Buttons`]: the board's buttons (Fruit Jam: 3 on GPIO, GFX Pack: 5, `drivers::buttons`).
//! - [`TextDisplay`]: a text grid (Fruit Jam: DVI 80×30, `drivers::dvi`; GFX Pack: the ST7567's 21×8,
//!   `drivers::st7567`).
//! - [`Net`]: the network (Fruit Jam: the ESP32-C6 with nina-fw, `drivers::airlift`; the Pico Plus 2 W: the
//!   CYW43439 through `cyw43` + `embassy-net`, `drivers::cyw43_net`; no network: `drivers::no_net`).
//!
//! - [`AudioControl`]: the DAC's controls beside the sample stream: set-up, the output's mute, the speaker, the
//!   headphone jack and raw registers (Fruit Jam: the TLV320DAC3100 over I2C, `drivers::tlv320`, everything but
//!   the mute; the Audio Pack's PCM5100A, `drivers::pcm5100`: only the mute). What a DAC lacks answers
//!   [`CodecError::NotOnBoard`].
//!
//! - [`Keyboard`]: a keyboard on the USB host ports (Fruit Jam: `drivers::usb_keyboard` on PIO USB, as
//!   `board::Keyboard`); its state is the driver's own, so the functions take no object.
//!
//! Storage (the SD card) is still reached through the Fruit Jam's own driver types (`board::SdSpi`), compiled in by
//! its feature (`storage-sd`); a board without it (the Pico Plus 2) leaves that part of the app out (PLAN M10.4).
//!
//! The network's shape follows what a co-processor that keeps the sockets itself (nina-fw) can do and what
//! `embassy-net` offers: sockets are small handles; reads and receives take their own time limit (a driver's futures
//! need not be cancel-safe: one cut off in the middle of an exchange with a co-processor would leave it half done).
//! Every call ends in bounded time, with [`NetError::NoModule`] or [`NetError::Timeout`] when the chip doesn't
//! answer.

use core::future::Future;

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::Duration;
use smart_leds::RGB8;
use synth_core::ui::keys::{Key, Mods};
use synth_core::ui::text::TextScreen;

/// An IPv4 address, in the order written (`192.168.1.1` is `[192, 168, 1, 1]`).
pub type Ipv4 = [u8; 4];

/// The far end of a socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub ip: Ipv4,
    pub port: u16,
}

/// A socket the driver opened (its own number; only meaningful to the driver that gave it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Socket(pub u8);

/// The network link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not joined (never, or left).
    Down,
    /// Joining or waiting for an address.
    Joining,
    /// Joined, with an address.
    Up,
    /// The network named wasn't found.
    NoNetwork,
    /// Joining failed (most often a wrong passphrase).
    Failed,
    /// Was joined, and the access point went away.
    Lost,
}

impl Link {
    /// A word for the console.
    pub fn name(self) -> &'static str {
        match self {
            Link::Down => "not joined",
            Link::Joining => "joining",
            Link::Up => "joined",
            Link::NoNetwork => "network not found",
            Link::Failed => "join failed",
            Link::Lost => "connection lost",
        }
    }
}

/// Our address, netmask and gateway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub ip: Ipv4,
    pub netmask: Ipv4,
    pub gateway: Ipv4,
}

/// Why a network call failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// The Wi-Fi chip doesn't answer (missing, not booted, or hung).
    NoModule,
    /// The chip answered, but something took longer than its limit.
    Timeout,
    /// The chip's reply made no sense (a garbled frame, or an unexpected answer).
    Protocol,
    /// Not joined to a network.
    NotJoined,
    /// Joining failed (the link says why).
    JoinFailed(Link),
    /// The host name wasn't found.
    Dns,
    /// No free socket.
    NoSocket,
    /// The far end refused or didn't answer the connection.
    Refused,
    /// No secure connection: the server has none there, or the chip doesn't trust its certificate.
    Secure,
    /// The network chip can't do TLS.
    NoTls,
    /// The far end closed the connection (and every byte it sent has been read).
    Closed,
    /// A name, passphrase or buffer too long for the chip.
    TooLong,
}

impl NetError {
    /// A few words for the console.
    pub fn name(self) -> &'static str {
        match self {
            NetError::NoModule => "no answer from the Wi-Fi chip",
            NetError::Timeout => "timed out",
            NetError::Protocol => "garbled reply from the Wi-Fi chip",
            NetError::NotJoined => "not joined to a network",
            NetError::JoinFailed(l) => l.name(),
            NetError::Dns => "host not found",
            NetError::NoSocket => "no free socket",
            NetError::Refused => "connection refused",
            NetError::Secure => "no secure connection (its certificate isn't trusted, or the server isn't there)",
            NetError::NoTls => "https isn't supported on this board: try the station's http:// address",
            NetError::Closed => "connection closed",
            NetError::TooLong => "too long",
        }
    }
}

/// A Wi-Fi network interface with DNS, TCP client sockets and UDP sockets (SPEC §15.3). Futures are not cancel-safe
/// (see the module header): give the time limit instead of dropping them.
// `async fn` in a public trait: the firmware runs one executor per core and calls these from its own tasks, so the
// futures need no `Send` bound (as embedded-io-async).
#[allow(async_fn_in_trait)]
pub trait Net {
    /// The chip's name for the console (`"ESP32-C6"`); `None`: the board has no network chip.
    const CHIP: Option<&'static str>;
    /// The chip does TLS ([`Net::tls_connect`]).
    const TLS: bool = false;
    /// What [`Net::version`] is the version of (`"nina-fw"`).
    const FIRMWARE: &'static str;

    /// The chip's firmware, as text (nina-fw: `"3.3.0"`), written into `out`: its length.
    async fn version(&mut self, out: &mut [u8]) -> Result<usize, NetError>;

    /// Networks in range: `found` is called with each one's name (SSID bytes; not necessarily UTF-8). Returns how
    /// many were found (more than were passed to `found` if the driver's buffer couldn't hold them all).
    async fn scan(&mut self, found: &mut dyn FnMut(&[u8])) -> Result<usize, NetError>;

    /// Joins a WPA2 network and waits (bounded) for an address. The passphrase goes to the chip and nowhere else.
    async fn join(&mut self, ssid: &[u8], passphrase: &[u8]) -> Result<Address, NetError>;

    /// Leaves the network (closes nothing else: close sockets first).
    async fn leave(&mut self) -> Result<(), NetError>;

    /// The link's state.
    async fn link(&mut self) -> Result<Link, NetError>;

    /// Our address (only meaningful while [`Link::Up`]).
    async fn address(&mut self) -> Result<Address, NetError>;

    /// Looks a host name up (a dotted address works too).
    async fn resolve(&mut self, host: &[u8]) -> Result<Ipv4, NetError>;

    /// Opens a TCP connection.
    async fn tcp_connect(&mut self, to: Endpoint) -> Result<Socket, NetError>;

    /// Opens a connection to `host` over TLS, its certificate checked; then as any other. [`NetError::NoTls`] where the
    /// chip can't.
    async fn tls_connect(&mut self, _host: &[u8], _port: u16) -> Result<Socket, NetError> {
        Err(NetError::NoTls)
    }

    /// Sends some of `data`: how many bytes were taken (at least one, unless `data` is empty). Call again for the rest.
    async fn tcp_write(&mut self, s: Socket, data: &[u8]) -> Result<usize, NetError>;

    /// Waits up to `wait` for data and reads what has come, up to `buf.len()`: at least one byte, or
    /// [`NetError::Timeout`], or [`NetError::Closed`] once the far end closed and everything was read.
    async fn tcp_read(&mut self, s: Socket, buf: &mut [u8], wait: Duration) -> Result<usize, NetError>;

    /// Closes the connection (the socket may be given out again).
    async fn tcp_close(&mut self, s: Socket) -> Result<(), NetError>;

    /// Opens a UDP socket receiving on `port`, and on `port` of the multicast group `group` if given (SSDP:
    /// 239.255.255.250:1900). Datagrams sent from it come from `port`, so unicast answers come back to it.
    async fn udp_open(&mut self, port: u16, group: Option<Ipv4>) -> Result<Socket, NetError>;

    /// Sends one datagram to `to`.
    async fn udp_send(&mut self, s: Socket, to: Endpoint, data: &[u8]) -> Result<(), NetError>;

    /// Waits up to `wait` for a datagram: its length (cut to `buf.len()`) and sender, or `None` if none came.
    async fn udp_recv(
        &mut self,
        s: Socket,
        buf: &mut [u8],
        wait: Duration,
    ) -> Result<Option<(usize, Endpoint)>, NetError>;

    /// Closes a UDP socket.
    async fn udp_close(&mut self, s: Socket) -> Result<(), NetError>;

    /// Whether the chip answered the last exchange (a driver that can't tell says yes).
    fn alive(&self) -> bool {
        true
    }

    /// For the console when the chip didn't answer: which line it waited on and what for (no line end).
    fn diagnose(&self, out: &mut impl core::fmt::Write) {
        let _ = out.write_str("no answer");
    }
}

/// The audio output: interleaved stereo frames as 32-bit words (left in the high half, as `app::audio` packs them),
/// sent by DMA at `SAMPLE_RATE`. Owned by core 1. The associated functions without `self` read or start the
/// transfer while a [`AudioOut::write`] future holds the object (`busy`), or from SRAM code with interrupts off while
/// core 0 writes flash (`hold_start`): implementations make them `#[inline(always)]` and touch only registers.
pub trait AudioOut {
    /// Starts sending `frames`; the future ends when the last word has been taken. Dropping it while
    /// [`AudioOut::busy`] is false aborts nothing.
    fn write<'a>(&'a mut self, frames: &'a [u32]) -> impl Future<Output = ()> + 'a;

    /// Whether a transfer is still running.
    fn busy() -> bool;

    /// Starts sending `frames` words from `at` without the future (core 1's flash-hold loop, `flash_hold`).
    ///
    /// # Safety
    /// Core 1, no transfer running, `at` valid for `frames` words until [`AudioOut::busy`] is false again.
    unsafe fn hold_start(at: *const u32, frames: usize);
}

/// One status light (Morse and the heartbeat, UI-13).
pub trait Led {
    fn set(&mut self, on: bool);
    /// Lit or dark in `colour`, the colour of the message's kind (SPEC §15.6); a light of one colour (the Fruit
    /// Jam's red LED) ignores it.
    #[inline(always)]
    fn show(&mut self, on: bool, colour: synth_core::ui::morse::Colour) {
        let _ = colour;
        self.set(on);
    }
}

/// A row of colour lights (the Fruit Jam's NeoPixels).
#[allow(async_fn_in_trait)]
pub trait Pixels {
    /// How many.
    const COUNT: usize;
    /// Shows `colours` (`COUNT` of them).
    async fn write(&mut self, colours: &[RGB8]);
}

/// The board's buttons, numbered from 0.
pub trait Buttons {
    /// How many.
    const COUNT: usize;
    /// Button `i` is held down now.
    fn is_down(&self, i: usize) -> bool;
    /// The same without the object (start-up's "held at power-up" check, while the buttons' task owns them).
    fn peek(i: usize) -> bool;
}

/// A text display: a grid of character cells (synth-core's `ui::text`), shown until changed. The app writes an
/// 80 × 30 [`TextScreen`]; a display shows the `COLS` × `ROWS` cells at its top left (the Fruit Jam's DVI all of
/// them, the GFX Pack's LCD 21 × 8: SPEC §15.4).
pub trait TextDisplay {
    /// The cells it shows across.
    const COLS: usize;
    /// The rows it shows.
    const ROWS: usize;
    /// The text the display shows: cells written here appear on the next frame.
    ///
    /// # Safety
    /// One writer, on one core; the display may show a row half old, half new for one frame (tearing).
    unsafe fn screen(&self) -> &'static mut TextScreen;
    /// Blanks the display (to save the CPU or the panel) or shows it again.
    fn blank(&self, on: bool);
    /// Whether it is blanked.
    fn blanked(&self) -> bool;
    /// The display's own counters for the console's `stats` (no line end).
    fn write_stats(&self, out: &mut impl core::fmt::Write);
    /// Shows what was written to [`TextDisplay::screen`] since the last call, for a display that isn't scanned out
    /// by itself (the ST7567 over SPI); the DVI's scan-out reads the screen every frame, so it does nothing there.
    /// Called by the screen's task (core 0) after it changed the screen.
    #[inline(always)]
    fn flush(&self) {}
    /// The columns shown now (`COLS`; the `auto` build's display, chosen at start-up, says which). Under 80, the
    /// menu draws its 21 × 8 layout (`Menu::draw_small`, PLAN M10.3).
    #[inline(always)]
    fn cols(&self) -> usize {
        Self::COLS
    }
}

/// What the headphone jack holds (a codec's headset detection: [`AudioControl::jack`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Jack {
    Empty,
    Headphones,
    /// Headphones with a microphone (a 4-contact plug).
    Headset,
}

impl Jack {
    pub fn name(self) -> &'static str {
        match self {
            Jack::Empty => "nothing",
            Jack::Headphones => "headphones",
            Jack::Headset => "headset (with mic)",
        }
    }
}

/// Why a DAC control failed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CodecError {
    /// No answer at the codec's address.
    NoAnswer,
    /// It answered, but a register read back wrong.
    Readback,
    /// A transfer didn't finish in time.
    Timeout,
    /// This board's DAC hasn't got that control (the PCM5100A has no speaker, jack detection or registers).
    NotOnBoard,
}

/// The DAC's controls beside the sample stream ([`AudioOut`]): its set-up, the whole output's mute, the speaker
/// amplifier, the headphone jack's detection and its registers (console `codec`, for bring-up). A DAC implements
/// what it has; the defaults answer [`CodecError::NotOnBoard`] (the Fruit Jam's TLV320DAC3100: all but `mute`; the
/// Audio Pack's PCM5100A: only `mute`, its MUTE line).
pub trait AudioControl {
    /// Set-up stages, run once I2S runs ([`AudioControl::step`] 1, 2, … `STAGES`); none by default.
    const STAGES: usize = 0;

    /// Set-up stage `stage` (from 1).
    fn step(&mut self, stage: usize) -> impl Future<Output = Result<(), CodecError>> {
        let _ = stage;
        async { Err(CodecError::NotOnBoard) }
    }

    /// Mutes or plays the whole output (the PCM5100A's MUTE line).
    fn mute(&mut self, muted: bool) -> Result<(), CodecError> {
        let _ = muted;
        Err(CodecError::NotOnBoard)
    }

    /// Turns the headphone jack's detection on (read with [`AudioControl::jack`]).
    fn detect_on(&mut self) -> impl Future<Output = Result<(), CodecError>> {
        async { Err(CodecError::NotOnBoard) }
    }

    /// What is in the headphone jack.
    fn jack(&mut self) -> impl Future<Output = Result<Jack, CodecError>> {
        async { Err(CodecError::NotOnBoard) }
    }

    /// Mutes or plays the speaker amplifier (the headphones stay on).
    fn speaker_mute(&mut self, mute: bool) -> impl Future<Output = Result<(), CodecError>> {
        let _ = mute;
        async { Err(CodecError::NotOnBoard) }
    }

    /// Whether the codec holds the speaker on now, read back, with the register's value that says so (for the
    /// console when it was found wrong).
    fn speaker_on(&mut self) -> impl Future<Output = Result<(bool, u8), CodecError>> {
        async { Err(CodecError::NotOnBoard) }
    }

    /// Reads register `reg` of page `page`.
    fn read(&mut self, page: u8, reg: u8) -> impl Future<Output = Result<u8, CodecError>> {
        let _ = (page, reg);
        async { Err(CodecError::NotOnBoard) }
    }

    /// Writes `value` to register `reg` of page `page`.
    fn write(&mut self, page: u8, reg: u8, value: u8) -> impl Future<Output = Result<(), CodecError>> {
        let _ = (page, reg, value);
        async { Err(CodecError::NotOnBoard) }
    }
}

/// The menu's key queue: presses (with auto-repeat) oldest first, read by the screen's task.
pub type KeyQueue = Channel<CriticalSectionRawMutex, (Key, Mods), 16>;

/// A keyboard on the USB host ports (SPEC §14.7): one per board, its state in the driver's statics, so the
/// functions take no object. Start-up gives it the board's bus ([`Keyboard::Bus`], in a static) and runs
/// [`Keyboard::idle`], [`Keyboard::run`] and [`Keyboard::repeat`] in tasks on core 0's executor.
#[allow(async_fn_in_trait)]
pub trait Keyboard {
    /// The USB host bus it is served on.
    type Bus: 'static;
    /// Where its presses go.
    const PRESSES: &'static KeyQueue;
    /// Sends its console messages to `f`.
    fn set_log(f: fn(&str));
    /// Starts the interrupt that keeps the bus alive while core 0's thread mode is busy.
    fn start_keep_alive_tick();
    /// Sends the bus's keep-alive if one is due (code that holds core 0's thread mode for more than a millisecond).
    fn keep_alive();
    /// The keep-alive task's body.
    async fn idle(bus: &'static Self::Bus) -> !;
    /// The task that finds and serves the keyboard.
    async fn run(bus: &'static Self::Bus) -> !;
    /// The auto-repeat task's body.
    async fn repeat() -> !;
    /// The host's counters for the console's `keys stats` (zeroed after printing with `clear`).
    fn write_stats(out: &mut dyn core::fmt::Write, clear: bool);
    /// Asks the keyboard to report every `every` × 4 ms even without a change (0: only on changes).
    fn set_idle(every: u8);
    /// Echoes every press on the console.
    fn set_echo(on: bool);
}

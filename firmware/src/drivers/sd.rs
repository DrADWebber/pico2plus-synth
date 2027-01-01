// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The microSD card (PLAN M8.1, M8.21): the native 4-bit SD bus (PIO2 + DMA, `sdio.rs`, SPEC §14.11) when the
//! card answers on it, else SPI0 on GPIO 34 (SCK), 35 (MOSI), 36 (MISO), CS on 39 (HARDWARE.md); FAT via
//! `embedded-sdmmc`, or read-only exFAT through `synth_core::fs::exfat` when no FAT volume is found (PLAN M8.16,
//! UI-9; the fallback as in fruitjam-emu's `sd.rs`). Core 0 only; blocking, so the audio on core 1 is never held
//! up, and core 0's voice job (an interrupt) still runs in between.
//!
//! The card is started when it is first needed after card detect (GPIO 33) changed, after an error, or after
//! `eject`; between those it stays started (SPEC §14.11.5). The SD bus is tried first; a card that was put into SPI
//! mode answers only on SPI until it is pulled (powered off), so a failed SD-bus start falls back to SPI.

use core::cell::{Cell, RefCell, UnsafeCell};
use core::fmt::Write;
use core::ops::ControlFlow;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use embassy_embedded_hal::shared_bus::blocking::spi::SpiDevice;
use embassy_rp::gpio::Output;
use embassy_rp::peripherals::SPI0;
use embassy_rp::spi::{Blocking, Spi};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};
use embedded_sdmmc::{
    Block, BlockDevice, BlockIdx, DirEntry, LfnBuffer, Mode, RawDirectory, RawFile, RawVolume, SdCard, ShortFileName,
    TimeSource, Timestamp, VolumeIdx, VolumeManager,
};
use synth_core::fs::exfat::{self, Exfat, ExfatError};
use synth_core::fs::sdio::{BusWidth, SdioError};

use crate::big_stack::on_big_stack;
use crate::drivers::sdio::{self, SdBlockError, SdioCard};

/// Runs `f` on the PSRAM's big stack (`crate::big_stack`, PLAN M8.26): the card's file systems (exFAT's directory
/// walk, `embedded-sdmmc`) and block reads take ~3 KB of stack, under every file the SD task opens or reads.
/// `None` only if `f` didn't run (never: `on_big_stack` always calls it).
fn on_big<R>(f: impl FnOnce() -> R) -> Option<R> {
    let mut f = Some(f);
    let mut r = None;
    on_big_stack(&mut || {
        if let Some(f) = f.take() {
            r = Some(f());
        }
    });
    r
}

/// SPI clock while the card starts up (the SD spec's limit before initialisation), and after.
pub const INIT_HZ: u32 = 400_000;
pub const RUN_HZ: u32 = 16_000_000;

/// No real-time clock: files written would get this date (we only read for now).
pub struct NoClock;

impl TimeSource for NoClock {
    fn get_timestamp(&self) -> Timestamp {
        Timestamp {
            year_since_1970: 56,
            zero_indexed_month: 0,
            zero_indexed_day: 0,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }
}

/// CRC-32 (IEEE 802.3, as zip and `crc32` on a PC), fed in pieces.
#[derive(Clone, Copy, Debug)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub const fn new() -> Self {
        Crc32(0xFFFF_FFFF)
    }

    pub fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 ^= u32::from(b);
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }

    pub fn value(&self) -> u32 {
        !self.0
    }
}

/// What can go wrong, for the console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdError {
    /// No card answered (or it isn't an SD card).
    NoCard,
    /// No FAT or exFAT volume on it.
    NoVolume,
    NotFound,
    /// The path names a folder where a file was wanted (or a file where a folder was).
    NotAFile,
    NotAFolder,
    Read,
    Write,
    /// `eject` was given: no card work until a card is inserted or `eject` is given again.
    Ejected,
    /// `sd writetest` needs a FAT card (exFAT can't be written here).
    NotFat,
    /// `sd writetest` on a card without FAT: no MBR gap before the first partition to test in (or it isn't empty).
    NoGap,
}

/// Card-detect changes seen by the watcher (`app::sd`): the card is started anew after each.
pub static CARD_GEN: AtomicU32 = AtomicU32::new(0);
/// `sd nospi`: a failed SD-bus start does not fall back to SPI (bring-up: SPI mode is left only by pulling the card).
pub static NO_SPI: AtomicBool = AtomicBool::new(false);
/// `eject` was given (cleared by the next insertion, or `eject` again).
pub static EJECTED: AtomicBool = AtomicBool::new(false);
/// A deadline for block reads (ms since boot, 0: none), set around the power-up's synchronous card work (PLAN M8.24):
/// once it has passed every read fails, so whatever walks the card (a corrupt one included) ends with an error
/// instead of keeping core 0 (and so USB) busy, the watchdog fed by each transfer.
static READ_DEADLINE: AtomicU32 = AtomicU32::new(0);
/// A read refused because of [`READ_DEADLINE`] since it was set.
static DEADLINE_HIT: AtomicBool = AtomicBool::new(false);

/// Sets (`Some(ms from now)`) or clears (`None`) the read deadline; clearing returns whether it refused a read.
pub fn read_deadline(ms: Option<u32>) -> bool {
    let at = ms.map_or(0, |ms| crate::crash::now_ms().wrapping_add(ms).max(1));
    READ_DEADLINE.store(at, Ordering::Relaxed);
    DEADLINE_HIT.swap(false, Ordering::Relaxed)
}

/// Whether the read deadline is set and has passed.
fn past_deadline() -> bool {
    let at = READ_DEADLINE.load(Ordering::Relaxed);
    if at == 0 || (crate::crash::now_ms().wrapping_sub(at) as i32) < 0 {
        return false;
    }
    DEADLINE_HIT.store(true, Ordering::Relaxed);
    true
}

/// How the card is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not started (or gone).
    None,
    Spi,
    SdBus,
}

/// The card as `embedded-sdmmc`'s block device: the SD bus or SPI, whichever started (see the module header).
pub struct Device<'a> {
    bus: &'a Bus,
    spi: SdCard<CardSpi<'a>, embassy_time::Delay>,
    sdio: RefCell<SdioCard>,
    link: Cell<Link>,
    /// The [`CARD_GEN`] this start belongs to, the card's size, and where in `sdio::PROBE_STEPS` the next SD-bus
    /// start begins (raised after read errors: 25 MHz, then 1 bit, then SPI).
    seen: Cell<u32>,
    size: Cell<u64>,
    step: Cell<usize>,
    /// SPI only until the next insertion (the card was put into SPI mode, or `sd spi`).
    spi_only: Cell<bool>,
    /// A run of writes was announced ([`Device::write_begin`]) and not yet ended: block writes go into its open
    /// CMD25 (SD bus).
    run: Cell<bool>,
}

impl Device<'_> {
    /// One block read straight into `out` on the SD bus, as `BlockDevice::read` does it (the same checks and
    /// counts). PLAN M8.26: through a `Block` it was 512 more bytes of core 0's stack under every exFAT read.
    fn read_one(&self, lba: u32, out: &mut [u8; 512]) -> Result<(), SdBlockError> {
        if self.link.get() != Link::SdBus {
            return self.read_one_spi(lba, out);
        }
        if past_deadline() {
            // Not the card's fault: it stays started.
            return Err(SdBlockError(SdioError::Bus(synth_core::fs::sdio::BusError::Timeout)));
        }
        crate::crash::alive();
        if !sdio::card_in_slot() {
            self.drop_card();
            return Err(SdBlockError(SdioError::NoCard));
        }
        let mut c = self
            .sdio
            .try_borrow_mut()
            .map_err(|_| SdBlockError(SdioError::NoCard))?;
        let r = c.read(lba, out).map_err(SdBlockError);
        drop(c);
        if r.is_err() {
            self.failed();
        }
        r
    }

    /// `read_one` over SPI (or with no card): through a `Block`, in a frame of its own.
    #[inline(never)]
    fn read_one_spi(&self, lba: u32, out: &mut [u8; 512]) -> Result<(), SdBlockError> {
        let mut b = [Block::new()];
        self.read(&mut b, BlockIdx(lba))?;
        out.copy_from_slice(&b[0].contents);
        Ok(())
    }

    /// How the card is reached now.
    pub fn link(&self) -> Link {
        self.link.get()
    }

    /// Forgets the started card (gone, ejected, or failing); the pins go back to SPI0.
    pub fn drop_card(&self) {
        if let Ok(mut c) = self.sdio.try_borrow_mut() {
            c.stop();
        }
        self.run.set(false);
        self.link.set(Link::None);
    }

    /// After a failed read or write: start again, a step slower on the SD bus.
    fn failed(&self) {
        if self.link.get() == Link::SdBus && sdio::card_in_slot() {
            let info = self.sdio.try_borrow().ok().and_then(|c| c.info());
            let next = match info {
                Some((i, _)) if i.high_speed => 2,
                Some((i, _)) if i.width == BusWidth::Four => 3,
                _ => sdio::PROBE_STEPS.len(),
            };
            self.step.set(next.max(self.step.get()));
            if next >= sdio::PROBE_STEPS.len() {
                self.spi_only.set(true);
            }
        }
        self.drop_card();
    }

    /// Starts the card if it isn't (see the module header); its size in bytes.
    pub fn start(&self) -> Result<u64, SdError> {
        if EJECTED.load(Ordering::Acquire) {
            self.drop_card();
            return Err(SdError::Ejected);
        }
        if !sdio::card_in_slot() {
            self.drop_card();
            return Err(SdError::NoCard);
        }
        let generation = CARD_GEN.load(Ordering::Acquire);
        if generation != self.seen.get() {
            self.seen.set(generation);
            self.drop_card();
            self.step.set(0);
            self.spi_only.set(false);
        }
        if self.link.get() != Link::None {
            return Ok(self.size.get());
        }
        if !self.spi_only.get() && self.step.get() < sdio::PROBE_STEPS.len() {
            let started = self
                .sdio
                .try_borrow_mut()
                .map_err(|_| SdError::NoCard)?
                .start(self.step.get());
            if let Ok(info) = started {
                self.size.set(u64::from(info.blocks) * 512);
                self.link.set(Link::SdBus);
                return Ok(self.size.get());
            }
        }
        if NO_SPI.load(Ordering::Relaxed) {
            return Err(SdError::NoCard);
        }
        // SPI mode (from any state, CMD0 with CS low): the card stays in it until it is powered off.
        self.spi_only.set(true);
        self.bus.lock(|b| b.borrow_mut().set_frequency(INIT_HZ));
        self.spi.mark_card_uninit();
        let size = self.spi.num_bytes().map_err(|_| SdError::NoCard)?;
        self.bus.lock(|b| b.borrow_mut().set_frequency(RUN_HZ));
        self.size.set(size);
        self.link.set(Link::Spi);
        Ok(size)
    }

    /// Moves the card to SPI mode (`sd spi`): until it is pulled.
    pub fn use_spi(&self) -> Result<u64, SdError> {
        if self.link.get() != Link::Spi {
            self.drop_card();
            self.spi_only.set(true);
        }
        self.start()
    }

    /// Tries the SD bus again from `sdio::PROBE_STEPS[step]` (`sd bus`: 0, `sd bus 24`: 2, `sd bus 1bit`: 3): only a card that has not been in SPI mode since it was powered answers.
    pub fn retry_sd_bus(&self, step: usize) -> Result<u64, SdError> {
        self.drop_card();
        self.spi_only.set(false);
        self.step.set(step);
        self.start()
    }

    /// One line for the console's `sd`: link, width, clock, size, counters.
    pub fn describe(&self, w: &mut impl Write) -> core::fmt::Result {
        match self.link.get() {
            Link::None => w.write_str("not started")?,
            Link::Spi => write!(w, "SPI {} MHz", RUN_HZ / 1_000_000)?,
            Link::SdBus => match self.sdio.try_borrow().ok().and_then(|c| c.info()) {
                Some((info, hz)) => sdio::mode_text(w, &info, hz)?,
                None => w.write_str("SD bus")?,
            },
        }
        if self.link.get() != Link::None {
            write!(w, ", {} MB", self.size.get() / 1_048_576)?;
        }
        if let Ok(c) = self.sdio.try_borrow() {
            write!(w, "; SD bus blocks read {}, failed reads {}", c.blocks_read, c.errors)?;
            if let Some(e) = c.last_error {
                write!(w, ", last start failed: {e:?}")?;
            }
            let (n, e) = c.recovered();
            if n > 0 || e.is_some() {
                write!(w, ", recovered {n}, last read error {e:?}")?;
            }
            let (written, failed, recovered, e) = c.write_counts();
            if written > 0 || failed > 0 {
                write!(w, ", blocks written {written}, failed writes {failed}")?;
            }
            if recovered > 0 || e.is_some() {
                write!(w, ", recovered writes {recovered}, last write error {e:?}")?;
            }
        }
        if NO_SPI.load(Ordering::Relaxed) {
            w.write_str("; no SPI fallback")?;
        }
        if self.spi_only.get() {
            w.write_str("; SPI only until the card is pulled")?;
        }
        Ok(())
    }

    /// The speed test (`sd speed`): `blocks` blocks from `lba` into `buf`, `per` blocks per command (0: one at a
    /// time through the open read, as the file systems read); the time in microseconds. SD bus only.
    pub fn speed(&self, lba: u32, blocks: u32, per: usize, buf: &mut [[u8; 512]]) -> Result<u64, SdError> {
        if self.link.get() != Link::SdBus {
            return Err(SdError::Read);
        }
        let mut c = self.sdio.try_borrow_mut().map_err(|_| SdError::Read)?;
        let t0 = embassy_time::Instant::now();
        let mut done = 0u32;
        while done < blocks {
            crate::crash::alive();
            sdio::keep_alive();
            let n = per.clamp(1, buf.len()).min((blocks - done) as usize);
            let chunk = buf.get_mut(..n).unwrap_or(&mut []);
            let r = match chunk.first_mut() {
                Some(b) if per == 0 => c.read(lba + done, b),
                _ => c.read_many(lba + done, chunk),
            };
            r.map_err(|_| SdError::Read)?;
            done += n as u32;
        }
        Ok(t0.elapsed().as_micros())
    }

    /// Announces a run of `n` block writes from `lba` (the PC's write(10)): on the SD bus they share one CMD25
    /// (ACMD23 pre-erases `n`) until [`write_end`](Self::write_end); on SPI each [`BlockDevice::write`] call is its own
    /// CMD25.
    pub fn write_begin(&self, lba: u32, n: u32) -> Result<(), SdBlockError> {
        let r = match self.link.get() {
            Link::SdBus => self
                .sdio
                .try_borrow_mut()
                .map_err(|_| SdBlockError(SdioError::NoCard))?
                .write_begin(lba, n)
                .map_err(SdBlockError),
            Link::Spi => Ok(()),
            Link::None => Err(SdBlockError(SdioError::NoCard)),
        };
        match r {
            Ok(()) => self.run.set(self.link.get() == Link::SdBus),
            Err(_) => self.failed(),
        }
        r
    }

    /// Ends the run: on the SD bus CMD12 and the card's status; an error here means the run's blocks may not all be
    /// written.
    pub fn write_end(&self) -> Result<(), SdBlockError> {
        if !self.run.replace(false) {
            return match self.link.get() {
                Link::None => Err(SdBlockError(SdioError::NoCard)),
                _ => Ok(()),
            };
        }
        let r = match self.link.get() {
            Link::SdBus => self
                .sdio
                .try_borrow_mut()
                .map_err(|_| SdBlockError(SdioError::NoCard))?
                .write_end()
                .map_err(SdBlockError),
            _ => Err(SdBlockError(SdioError::NoCard)),
        };
        if r.is_err() {
            self.failed();
        }
        r
    }
}

impl BlockDevice for Device<'_> {
    type Error = SdBlockError;

    fn read(&self, blocks: &mut [Block], start: BlockIdx) -> Result<(), Self::Error> {
        if past_deadline() {
            // Not the card's fault: it stays started.
            return Err(SdBlockError(SdioError::Bus(synth_core::fs::sdio::BusError::Timeout)));
        }
        crate::crash::alive();
        if !sdio::card_in_slot() {
            self.drop_card();
            return Err(SdBlockError(SdioError::NoCard));
        }
        let r = match self.link.get() {
            Link::SdBus => {
                let mut c = self
                    .sdio
                    .try_borrow_mut()
                    .map_err(|_| SdBlockError(SdioError::NoCard))?;
                blocks
                    .iter_mut()
                    .enumerate()
                    .try_for_each(|(i, b)| c.read(start.0.wrapping_add(i as u32), &mut b.contents))
                    .map_err(SdBlockError)
            }
            Link::Spi => self
                .spi
                .read(blocks, start)
                .map_err(|_| SdBlockError(SdioError::DataCrc)),
            Link::None => Err(SdBlockError(SdioError::NoCard)),
        };
        if r.is_err() {
            self.failed();
        }
        r
    }

    fn write(&self, blocks: &[Block], start: BlockIdx) -> Result<(), Self::Error> {
        crate::crash::alive();
        if !sdio::card_in_slot() {
            self.drop_card();
            return Err(SdBlockError(SdioError::NoCard));
        }
        let r = match self.link.get() {
            Link::SdBus => {
                let mut c = self
                    .sdio
                    .try_borrow_mut()
                    .map_err(|_| SdBlockError(SdioError::NoCard))?;
                let at = |i: usize| start.0.wrapping_add(i as u32);
                match blocks {
                    _ if self.run.get() => blocks
                        .iter()
                        .enumerate()
                        .try_for_each(|(i, b)| c.write_next(at(i), &b.contents)),
                    [one] => c.write(start.0, &one.contents),
                    // Several blocks (the FAT layer's): a run of their own, ended before returning.
                    _ => c.write_begin(start.0, blocks.len() as u32).and_then(|()| {
                        let r = blocks
                            .iter()
                            .enumerate()
                            .try_for_each(|(i, b)| c.write_next(at(i), &b.contents));
                        let end = c.write_end();
                        r.and(end)
                    }),
                }
                .map_err(SdBlockError)
            }
            Link::Spi => self
                .spi
                .write(blocks, start)
                .map_err(|_| SdBlockError(SdioError::WriteRejected { token: 0 })),
            Link::None => Err(SdBlockError(SdioError::NoCard)),
        };
        if r.is_err() {
            self.failed();
        }
        r
    }

    fn num_blocks(&self) -> Result<embedded_sdmmc::BlockCount, Self::Error> {
        Ok(embedded_sdmmc::BlockCount(
            u32::try_from(self.size.get() / 512).unwrap_or(u32::MAX),
        ))
    }
}

/// The SPI bus the card hangs on.
pub type Bus = Mutex<NoopRawMutex, RefCell<Spi<'static, SPI0, Blocking>>>;

/// The card's SPI device, with the USB keyboard's keep-alive before each transaction ([`KeepAlive`]).
pub type CardSpi<'a> = KeepAlive<SpiDevice<'a, NoopRawMutex, Spi<'static, SPI0, Blocking>, Output<'static>>>;

/// The card's SPI device, sending the USB keep-alive before each transaction (a command, or a 512-byte block):
/// card work blocks the executor, and without SOFs for 3 ms the USB hub suspends the keyboard
/// (`usb_keyboard::keep_alive`). Copied from fruitjam-emu's `firmware/src/sd.rs` (DECISIONS D-19).
pub struct KeepAlive<D>(D);

impl<D: embedded_hal::spi::ErrorType> embedded_hal::spi::ErrorType for KeepAlive<D> {
    type Error = D::Error;
}

impl<D: embedded_hal::spi::SpiDevice<u8>> embedded_hal::spi::SpiDevice<u8> for KeepAlive<D> {
    fn transaction(&mut self, operations: &mut [embedded_hal::spi::Operation<'_, u8>]) -> Result<(), Self::Error> {
        #[cfg(feature = "usb-host")]
        crate::drivers::usb_keyboard::keep_alive();
        crate::crash::alive();
        self.0.transaction(operations)
    }
}

/// The card and its FAT layer (made once, by the task that owns the bus; see [`volume_manager`]).
pub type Volumes<'a> = VolumeManager<Device<'a>, NoClock>;

/// The bus for `spi` (made with [`INIT_HZ`]).
pub fn bus(spi: Spi<'static, SPI0, Blocking>) -> Bus {
    Mutex::new(RefCell::new(spi))
}

/// The card's SPI device on `bus` with chip select `cs` (see [`CardSpi`]).
fn card_spi<'a>(bus: &'a Bus, cs: Output<'static>) -> CardSpi<'a> {
    KeepAlive(SpiDevice::new(bus, cs))
}

/// The card on `bus` with chip select `cs` (high: deselected), or on the SD bus through `sdio`.
pub fn volume_manager<'a>(bus: &'a Bus, cs: Output<'static>, sdio: SdioCard) -> Volumes<'a> {
    let device = Device {
        bus,
        spi: SdCard::new(card_spi(bus, cs), embassy_time::Delay),
        sdio: RefCell::new(sdio),
        link: Cell::new(Link::None),
        seen: Cell::new(CARD_GEN.load(Ordering::Acquire)),
        size: Cell::new(0),
        step: Cell::new(0),
        spi_only: Cell::new(false),
        run: Cell::new(false),
    };
    VolumeManager::new(device, NoClock)
}

/// Starts the card if it isn't started (see [`Device::start`]); its size in bytes.
fn start(_bus: &Bus, vm: &Volumes<'_>) -> Result<u64, SdError> {
    vm.device(|d| d.start())
}

/// Whether `part` names the entry: its long name or its 8.3 name, ignoring case.
fn matches(part: &str, short: &ShortFileName, long: Option<&str>) -> bool {
    if long.is_some_and(|l| l.eq_ignore_ascii_case(part)) {
        return true;
    }
    let mut s = heapless::String::<16>::new();
    write!(s, "{short}").is_ok() && s.as_str().eq_ignore_ascii_case(part)
}

/// The entry of `dir` that `part` names.
fn find(vm: &Volumes<'_>, dir: RawDirectory, part: &str) -> Result<DirEntry, SdError> {
    let mut storage = [0u8; 256];
    let mut lfn = LfnBuffer::new(&mut storage);
    let mut found = None;
    vm.iterate_dir_lfn(dir, &mut lfn, |e, long| {
        if !e.attributes.is_volume() && matches(part, &e.name, long) {
            found = Some(e.clone());
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    })
    .map_err(|_| SdError::Read)?;
    found.ok_or(SdError::NotFound)
}

/// The folder at `path` (`/`-separated, long or 8.3 names, any case; empty: the root) in `vol`.
fn open_folder(vm: &Volumes<'_>, vol: RawVolume, path: &str) -> Result<RawDirectory, SdError> {
    let mut dir = vm.open_root_dir(vol).map_err(|_| SdError::Read)?;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let next = match find(vm, dir, part) {
            Ok(e) if e.attributes.is_directory() => vm.open_dir(dir, e.name).map_err(|_| SdError::Read),
            Ok(_) => Err(SdError::NotAFolder),
            Err(e) => Err(e),
        };
        let _ = vm.close_dir(dir);
        dir = next?;
    }
    Ok(dir)
}

/// The card as an exFAT block device (raw 512-byte reads through [`read_block`]).
struct Card<'a, 'b>(&'a Volumes<'b>);

impl exfat::BlockDevice for Card<'_, '_> {
    fn read_block(&mut self, lba: u32, out: &mut [u8; 512]) -> Result<(), exfat::BlockError> {
        read_block(self.0, lba, out).map_err(|_| exfat::BlockError)
    }
}

/// The exFAT volume on the card, looked for when `embedded-sdmmc` finds no FAT volume (mounted anew at each
/// access, so a swapped card is seen: two block reads).
fn mount_exfat(vm: &Volumes<'_>) -> Result<Exfat, SdError> {
    Exfat::mount(&mut Card(vm)).map_err(|_| SdError::NoVolume)
}

fn exfat_error(e: ExfatError) -> SdError {
    match e {
        ExfatError::NotExfat | ExfatError::Unsupported => SdError::NoVolume,
        ExfatError::BadPath | ExfatError::NotFound => SdError::NotFound,
        ExfatError::NotADirectory => SdError::NotAFolder,
        ExfatError::IsADirectory => SdError::NotAFile,
        ExfatError::Corrupt | ExfatError::Io => SdError::Read,
    }
}

/// The open exFAT file (one at a time; ~0.6 KB here rather than in every future that holds an [`OpenFile`]), with
/// the number of the [`OpenFile`] it belongs to. Used in place through [`exfat_slot`]: taking it out of a `Cell` for
/// each read and putting it back made ~1.6 KB of copies on core 0's stack under a font's sample loads (PLAN M8.12).
struct ExfatSlot(UnsafeCell<Option<(u32, exfat::File)>>);

// SAFETY: the slot is only reached through `exfat_slot`, which hands out one `&mut` at a time (`EXFAT_BUSY`).
unsafe impl Sync for ExfatSlot {}

static EXFAT_FILE: ExfatSlot = ExfatSlot(UnsafeCell::new(None));
/// Set while [`exfat_slot`] lends [`EXFAT_FILE`] out.
static EXFAT_BUSY: AtomicBool = AtomicBool::new(false);
static EXFAT_SERIAL: Mutex<CriticalSectionRawMutex, Cell<u32>> = Mutex::new(Cell::new(0));

/// Runs `f` on [`EXFAT_FILE`] in place; `None` if it is already in use (core 0's thread mode is its only user, and
/// never across an `await`, so that would be a nested call).
fn exfat_slot<R>(f: impl FnOnce(&mut Option<(u32, exfat::File)>) -> R) -> Option<R> {
    if EXFAT_BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // SAFETY: the flag was clear and is now set: no other reference to the slot exists until it is cleared below.
    let r = f(unsafe { &mut *EXFAT_FILE.0.get() });
    EXFAT_BUSY.store(false, Ordering::Release);
    Some(r)
}

/// Runs `f` on the open exFAT file numbered `serial` (an error if it was replaced or closed).
fn with_exfat_file<R>(serial: u32, f: impl FnOnce(&mut exfat::File) -> R) -> Result<R, SdError> {
    exfat_slot(|slot| match slot {
        Some((n, file)) if *n == serial => Ok(f(file)),
        _ => Err(SdError::Read),
    })
    .unwrap_or(Err(SdError::Read))
}

/// Lists the folder at `path` (empty: the root): `out(name, size, is_dir)` per entry, the long name where there is
/// one. Returns the card's size in bytes.
pub fn list(
    bus: &Bus,
    vm: &Volumes<'_>,
    path: &str,
    out: impl FnMut(&dyn core::fmt::Display, u32, bool),
) -> Result<u64, SdError> {
    on_big(|| list_here(bus, vm, path, out)).unwrap_or(Err(SdError::Read))
}

/// [`list`], on the stack it is called on.
fn list_here(
    bus: &Bus,
    vm: &Volumes<'_>,
    path: &str,
    mut out: impl FnMut(&dyn core::fmt::Display, u32, bool),
) -> Result<u64, SdError> {
    let size = start(bus, vm)?;
    let Ok(vol) = vm.open_raw_volume(VolumeIdx(0)) else {
        let fs = mount_exfat(vm)?;
        return fs
            .list(&mut Card(vm), path, |name, size, dir| {
                out(&name, u32::try_from(size).unwrap_or(u32::MAX), dir)
            })
            .map(|()| size)
            .map_err(exfat_error);
    };
    let result = open_folder(vm, vol, path).and_then(|dir| {
        let mut storage = [0u8; 256];
        let mut lfn = LfnBuffer::new(&mut storage);
        let r = vm.iterate_dir_lfn(dir, &mut lfn, |e, long| {
            if !e.attributes.is_volume() && e.name.base_name() != b"." && e.name.base_name() != b".." {
                match long {
                    Some(l) => out(&l, e.size, e.attributes.is_directory()),
                    None => out(&e.name, e.size, e.attributes.is_directory()),
                }
            }
            ControlFlow::Continue(())
        });
        let _ = vm.close_dir(dir);
        r.map_err(|_| SdError::Read)
    });
    let _ = vm.close_volume(vol);
    result.map(|()| size)
}

/// A file opened for reading (raw handles: it stays open across `await`s while it streams). Close it with
/// [`OpenFile::close`].
pub struct OpenFile {
    inner: Inner,
    pub len: u32,
}

enum Inner {
    Fat {
        vol: RawVolume,
        file: RawFile,
    },
    /// The file is in [`EXFAT_FILE`] under this number.
    Exfat(u32),
}

impl OpenFile {
    /// Opens the file at `path` (`/`-separated, long or 8.3 names, any case).
    pub fn open(bus: &Bus, vm: &Volumes<'_>, path: &str) -> Result<OpenFile, SdError> {
        on_big(|| Self::open_here(bus, vm, path)).unwrap_or(Err(SdError::Read))
    }

    /// [`open`](Self::open), on the stack it is called on.
    fn open_here(bus: &Bus, vm: &Volumes<'_>, path: &str) -> Result<OpenFile, SdError> {
        start(bus, vm)?;
        let Ok(vol) = vm.open_raw_volume(VolumeIdx(0)) else {
            let fs = mount_exfat(vm)?;
            let file = fs.open(&mut Card(vm), path).map_err(exfat_error)?;
            let len = u32::try_from(file.len()).unwrap_or(u32::MAX);
            let serial = EXFAT_SERIAL.lock(|c| {
                let n = c.get().wrapping_add(1);
                c.set(n);
                n
            });
            if exfat_slot(|c| *c = Some((serial, file))).is_none() {
                return Err(SdError::Read);
            }
            return Ok(OpenFile {
                inner: Inner::Exfat(serial),
                len,
            });
        };
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let file = open_folder(vm, vol, folder).and_then(|dir| {
            let f = match find(vm, dir, name) {
                Ok(e) if e.attributes.is_directory() => Err(SdError::NotAFile),
                Ok(e) => vm
                    .open_file_in_dir(dir, e.name, Mode::ReadOnly)
                    .map_err(|_| SdError::Read),
                Err(e) => Err(e),
            };
            let _ = vm.close_dir(dir);
            f
        });
        match file {
            Ok(file) => {
                let len = vm.file_length(file).unwrap_or(0);
                Ok(OpenFile {
                    inner: Inner::Fat { vol, file },
                    len,
                })
            }
            Err(e) => {
                let _ = vm.close_volume(vol);
                Err(e)
            }
        }
    }

    /// Reads the next bytes into `buf`; how many (0 at the end).
    pub fn read(&self, vm: &Volumes<'_>, buf: &mut [u8]) -> Result<usize, SdError> {
        on_big(|| self.read_here(vm, buf)).unwrap_or(Err(SdError::Read))
    }

    /// [`read`](Self::read), on the stack it is called on.
    fn read_here(&self, vm: &Volumes<'_>, buf: &mut [u8]) -> Result<usize, SdError> {
        match self.inner {
            Inner::Fat { file, .. } => {
                if vm.file_eof(file).unwrap_or(true) {
                    return Ok(0);
                }
                vm.read(file, buf).map_err(|_| SdError::Read)
            }
            Inner::Exfat(serial) => with_exfat_file(serial, |f| f.read(&mut Card(vm), buf))?.map_err(exfat_error),
        }
    }

    /// Moves to byte `offset` from the start.
    pub fn seek(&self, vm: &Volumes<'_>, offset: u32) -> Result<(), SdError> {
        on_big(|| self.seek_here(vm, offset)).unwrap_or(Err(SdError::Read))
    }

    /// [`seek`](Self::seek), on the stack it is called on.
    fn seek_here(&self, vm: &Volumes<'_>, offset: u32) -> Result<(), SdError> {
        match self.inner {
            Inner::Fat { file, .. } => vm
                .file_seek_from_start(file, offset.min(self.len))
                .map_err(|_| SdError::Read),
            Inner::Exfat(serial) => with_exfat_file(serial, |f| f.seek(u64::from(offset))),
        }
    }

    pub fn close(self, vm: &Volumes<'_>) {
        on_big(|| self.close_here(vm));
    }

    /// [`close`](Self::close), on the stack it is called on.
    fn close_here(self, vm: &Volumes<'_>) {
        match self.inner {
            Inner::Fat { vol, file } => {
                let _ = vm.close_file(file);
                let _ = vm.close_volume(vol);
            }
            Inner::Exfat(serial) => {
                exfat_slot(|c| {
                    if c.as_ref().is_some_and(|(n, _)| *n == serial) {
                        *c = None;
                    }
                });
            }
        }
    }
}

/// The blocks [`FastFile`] reads per multi-block command (8 KB: the mass-storage task's buffer).
const RUN: usize = 8;

/// A file opened for fast reading (PLAN M8.8, M8.10): the FAT32 layout it sits on, the file's first cluster and
/// where in its chain the reads are, and the last FAT block read. The reads go straight to the card — the
/// unaligned head and tail through single blocks, the whole blocks between in runs of up to [`RUN`] blocks that
/// stay inside one cluster (or run on across clusters that follow each other on the card), each run one
/// `Device::read` call (one CMD18 on SPI, a shared open CMD18 on the SD bus) — instead of `VolumeManager`'s
/// one-block cache. `buf` holds the run's blocks (the mass-storage task's 4 KB in the PSRAM, free while the card
/// is not lent to the PC).
pub struct FastFile {
    /// The file (and its volume): the length, and what [`close`](Self::close) releases.
    open: OpenFile,
    part_lba: u32,
    reserved: u32,
    fats: u32,
    fat_size: u32,
    spc: u32,
    first_cluster: u32,
    cluster: u32,
    chain_idx: u32,
    fat_first: Option<u32>,
    fat_block: [u8; 512],
    buf: &'static mut [Block],
}

impl FastFile {
    /// Opens the file at `path` for fast reading: a FAT32 volume only (the card is FAT32, M8.8); anything else is
    /// an error, and the caller uses the old path.
    pub fn open(bus: &Bus, vm: &Volumes<'_>, path: &str, buf: &'static mut [Block]) -> Result<FastFile, SdError> {
        on_big(|| Self::open_here(bus, vm, path, buf)).unwrap_or(Err(SdError::Read))
    }

    /// [`open`](Self::open), on the stack it is called on.
    fn open_here(bus: &Bus, vm: &Volumes<'_>, path: &str, buf: &'static mut [Block]) -> Result<FastFile, SdError> {
        start(bus, vm)?;
        // One 512-byte stack buffer, used in turn for the MBR, the boot sector and the directory entry's block.
        let mut b = [0u8; 512];
        // The partition's first LBA (MBR entry 0) and the FAT boot sector (the volume's first block), checked for
        // a FAT32 volume before anything else is opened.
        read_block(vm, 0, &mut b)?;
        if b[510..] != [0x55, 0xAA] {
            return Err(SdError::Read);
        }
        let part_lba = u32::from_le_bytes(b[0x1C6..0x1CA].try_into().unwrap());
        read_block(vm, part_lba, &mut b)?;
        let spc = u32::from(b[0x0D]);
        let reserved = u32::from(u16::from_le_bytes([b[0x0E], b[0x0F]]));
        // NumFATs is one byte (0x11 starts RootEntCnt).
        let fats = u32::from(b[0x10]);
        let fat_size = u32::from_le_bytes(b[0x24..0x28].try_into().unwrap());
        let root = u32::from_le_bytes(b[0x2C..0x30].try_into().unwrap());
        // FAT32 only: RootEntCnt (0x11) and FATSz16 (0x16) are 0 on FAT32 and not on FAT12/16 (whose bytes at
        // 0x24.. are other fields), and the exFAT boot sector has 0 bytes per sector here.
        let fat32 = part_lba > 0
            && u16::from_le_bytes([b[11], b[12]]) == 512
            && spc.is_power_of_two()
            && u16::from_le_bytes([b[0x11], b[0x12]]) == 0
            && u16::from_le_bytes([b[0x16], b[0x17]]) == 0
            && fats != 0
            && fat_size != 0
            && (2..0x0FFF_FFF8).contains(&root);
        if !fat32 {
            return Err(SdError::NotFat);
        }
        // The file's first cluster (its directory entry): a volume of its own, closed before the file is opened
        // (only one volume can be open).
        let vol = vm.open_raw_volume(VolumeIdx(0)).map_err(|_| SdError::NoVolume)?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        // Folder and volume are closed on every path, errors too: a volume left open makes every later card
        // command fail (the old-path fallback included).
        let entry = open_folder(vm, vol, folder).and_then(|dir| {
            let e = find(vm, dir, name);
            let _ = vm.close_dir(dir);
            e
        });
        let _ = vm.close_volume(vol);
        let entry = entry?;
        if entry.attributes.is_directory() {
            return Err(SdError::NotAFile);
        }
        // The file's first cluster: the high (20) and low (26) 16-bit words of its short entry, little-endian
        // (`ClusterId` keeps its number private).
        read_block(vm, entry.entry_block.0, &mut b)?;
        let e = b
            .get(entry.entry_offset as usize..entry.entry_offset as usize + 32)
            .ok_or(SdError::Read)?;
        let first_cluster =
            (u16::from_le_bytes([e[20], e[21]]) as u32) << 16 | u16::from_le_bytes([e[26], e[27]]) as u32;
        if !(2..0x0FFF_FFF8).contains(&first_cluster) {
            return Err(SdError::Read);
        }
        Ok(FastFile {
            open: OpenFile::open_here(bus, vm, path)?,
            part_lba,
            reserved,
            fats,
            fat_size,
            spc,
            first_cluster,
            cluster: first_cluster,
            chain_idx: 0,
            fat_first: None,
            fat_block: [0; 512],
            buf,
        })
    }

    pub fn len(&self) -> u32 {
        self.open.len
    }

    pub fn is_empty(&self) -> bool {
        self.open.len == 0
    }

    /// Reads `out` from `offset` (less at the end of the file): see the struct's docs for how it is read.
    pub fn read_at(&mut self, vm: &Volumes<'_>, offset: u32, out: &mut [u8]) -> Result<(), SdError> {
        on_big(|| self.read_at_here(vm, offset, out)).unwrap_or(Err(SdError::Read))
    }

    /// [`read_at`](Self::read_at), on the stack it is called on.
    fn read_at_here(&mut self, vm: &Volumes<'_>, offset: u32, out: &mut [u8]) -> Result<(), SdError> {
        let end = offset
            .min(self.open.len)
            .saturating_add(u32::try_from(out.len()).unwrap_or(u32::MAX))
            .min(self.open.len);
        let cluster_bytes = self.spc * 512;
        let mut pos = offset;
        let mut o = 0usize;
        while pos < end {
            let c = self.cluster_at(pos / cluster_bytes, vm)?;
            let in_cluster = (pos % cluster_bytes) as usize;
            let bi = (in_cluster / 512) as u32;
            let bo = in_cluster % 512;
            let lba = self.part_lba + self.reserved + self.fats * self.fat_size + (c - 2) * self.spc;
            let take = (end - pos) as usize;
            if bo != 0 || take < 512 {
                // An unaligned head, or the last partial block: one block read.
                self.block_at(vm, lba + bi)?;
                let n = take.min(512 - bo);
                out[o..o + n].copy_from_slice(&self.buf[0].contents[bo..bo + n]);
                pos += n as u32;
                o += n;
                continue;
            }
            // Aligned: a run of whole blocks that stays in this cluster (or runs on across the next if it follows).
            let next = self.next_cluster(vm, c)?;
            let in_cluster_blocks = self.spc as usize - bi as usize;
            let avail = if next == c.wrapping_add(1) {
                in_cluster_blocks + self.spc as usize
            } else {
                in_cluster_blocks
            };
            let run = take.div_ceil(512).min(RUN).min(avail);
            self.run_at(vm, lba + bi, run)?;
            let mut left = take.min(run * 512);
            for b in self.buf.iter().take(run) {
                let n = left.min(512);
                out[o..o + n].copy_from_slice(&b.contents[..n]);
                o += n;
                left -= n;
            }
            pos += (run * 512).min(take) as u32;
        }
        Ok(())
    }

    /// Ends the fast read (closes the file).
    pub fn close(self, vm: &Volumes<'_>) {
        self.open.close(vm);
    }

    /// One block at `lba`, into `buf[0]`.
    fn block_at(&mut self, vm: &Volumes<'_>, lba: u32) -> Result<(), SdError> {
        vm.device(|d| d.read(&mut self.buf[0..1], BlockIdx(lba)))
            .map_err(|_| SdError::Read)
    }

    /// `run` consecutive blocks from `lba` (up to [`RUN`]), into `buf`.
    fn run_at(&mut self, vm: &Volumes<'_>, lba: u32, run: usize) -> Result<(), SdError> {
        vm.device(|d| d.read(self.buf.get_mut(..run).unwrap_or(&mut []), BlockIdx(lba)))
            .map_err(|_| SdError::Read)
    }

    /// The file's cluster at index `ci` in its chain: walking on from where the reads are, or from the first
    /// cluster (a seek backwards).
    fn cluster_at(&mut self, ci: u32, vm: &Volumes<'_>) -> Result<u32, SdError> {
        if ci < self.chain_idx {
            self.cluster = self.first_cluster;
            self.chain_idx = 0;
        }
        while self.chain_idx < ci {
            let next = self.next_cluster(vm, self.cluster)?;
            if !(2..0x0FFF_FFF8).contains(&next) {
                return Err(SdError::Read);
            }
            self.cluster = next;
            self.chain_idx += 1;
        }
        Ok(self.cluster)
    }

    /// The cluster after `c` in the chain (its FAT entry; the FAT's block is kept, 128 entries to a block).
    fn next_cluster(&mut self, vm: &Volumes<'_>, c: u32) -> Result<u32, SdError> {
        if self.fat_first.is_some_and(|f| c / 128 == f / 128) {
            let off = ((c % 128) * 4) as usize;
            return Ok(u32::from_le_bytes(self.fat_block[off..off + 4].try_into().unwrap()) & 0x0FFF_FFFF);
        }
        self.block_at(vm, self.part_lba + self.reserved + c / 128)?;
        self.fat_first = Some((c / 128) * 128);
        self.fat_block = self.buf[0].contents;
        let off = ((c % 128) * 4) as usize;
        Ok(u32::from_le_bytes(self.fat_block[off..off + 4].try_into().unwrap()) & 0x0FFF_FFFF)
    }
}

/// An open card file as an archive's reader (`synth_core::fs::archive::ReadAt`, SPEC §14.10): a seek (skipped when
/// the reads follow on) and a read per call; short reads are fine. Each read also tells the watchdog that core 0's
/// thread mode lives (a big tar.gz inflates for seconds between `await`s).
pub struct ArchiveReader<'a, 'b> {
    pub vm: &'a Volumes<'b>,
    pub file: &'a OpenFile,
    /// Where the file's position is (`u64::MAX`: unknown, seek first).
    pos: u64,
}

impl<'a, 'b> ArchiveReader<'a, 'b> {
    pub fn new(vm: &'a Volumes<'b>, file: &'a OpenFile) -> Self {
        ArchiveReader {
            vm,
            file,
            pos: u64::MAX,
        }
    }
}

impl synth_core::fs::archive::ReadAt for ArchiveReader<'_, '_> {
    fn size(&self) -> u64 {
        u64::from(self.file.len)
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, synth_core::fs::archive::ReadError> {
        use synth_core::fs::archive::ReadError;
        crate::crash::alive();
        if offset >= self.size() {
            return Ok(0);
        }
        let seek = offset != self.pos;
        self.pos = u64::MAX;
        if seek {
            let at = u32::try_from(offset).map_err(|_| ReadError)?;
            self.file.seek(self.vm, at).map_err(|_| ReadError)?;
        }
        let n = self.file.read(self.vm, buf).map_err(|_| ReadError)?;
        self.pos = offset + n as u64;
        Ok(n)
    }
}

/// Reads the file at `path` through `f`, a piece at a time (a 512-byte buffer). Returns its length.
pub fn read(bus: &Bus, vm: &Volumes<'_>, path: &str, f: impl FnMut(&[u8])) -> Result<u32, SdError> {
    on_big(|| read_here(bus, vm, path, f)).unwrap_or(Err(SdError::Read))
}

/// [`read`], on the stack it is called on.
fn read_here(bus: &Bus, vm: &Volumes<'_>, path: &str, mut f: impl FnMut(&[u8])) -> Result<u32, SdError> {
    let file = OpenFile::open_here(bus, vm, path)?;
    let mut buf = [0u8; 512];
    let mut total = 0u32;
    let result = loop {
        match file.read_here(vm, &mut buf) {
            Ok(0) => break Ok(total),
            Ok(n) => {
                f(buf.get(..n).unwrap_or(&[]));
                total += n as u32;
            }
            Err(e) => break Err(e),
        }
    };
    file.close(vm);
    result
}

/// Reads the whole file at `path` into `buf` if it fits: (its length, the bytes read). A file longer than `buf` is
/// not read at all (its length tells). Bounded by `buf`, whatever length the card's directory claims.
pub fn read_into(bus: &Bus, vm: &Volumes<'_>, path: &str, buf: &mut [u8]) -> Result<(u32, usize), SdError> {
    on_big(|| read_into_here(bus, vm, path, buf)).unwrap_or(Err(SdError::Read))
}

/// [`read_into`], on the stack it is called on.
fn read_into_here(bus: &Bus, vm: &Volumes<'_>, path: &str, buf: &mut [u8]) -> Result<(u32, usize), SdError> {
    let file = OpenFile::open_here(bus, vm, path)?;
    let len = file.len;
    let want = usize::try_from(len).unwrap_or(usize::MAX);
    let mut got = 0usize;
    let result = if want > buf.len() {
        Ok((len, 0))
    } else {
        // Each pass reads at least one byte, or ends.
        loop {
            let rest = buf.get_mut(got..want).unwrap_or(&mut []);
            if rest.is_empty() {
                break Ok((len, got));
            }
            match file.read(vm, rest) {
                Ok(0) => break Ok((len, got)),
                Ok(n) => got += n,
                Err(e) => break Err(e),
            }
        }
    };
    file.close(vm);
    result
}

/// The card-detect generation ([`CARD_GEN`]) of the card lent to the PC by [`blocks`].
static LENT_GEN: AtomicU32 = AtomicU32::new(u32::MAX);

/// Starts the card up for block access (the PC's, as a USB drive: PLAN M8.8) and returns its size in blocks. It
/// stays on the link it started on: the SD bus (reads and writes, PLAN M8.8's speed item) unless it can't start
/// there.
pub fn blocks(bus: &Bus, vm: &Volumes<'_>) -> Result<u32, SdError> {
    on_big(|| blocks_here(bus, vm)).unwrap_or(Err(SdError::NoCard))
}

/// [`blocks`], on the stack it is called on.
fn blocks_here(bus: &Bus, vm: &Volumes<'_>) -> Result<u32, SdError> {
    let generation = CARD_GEN.load(Ordering::Acquire);
    start(bus, vm)?;
    LENT_GEN.store(generation, Ordering::Release);
    vm.device(|c| c.num_blocks()).map(|n| n.0).map_err(|_| SdError::NoCard)
}

/// For the PC's commands while the card is lent: the card started again if an error dropped it, but only the card
/// that was lent (a card pulled or swapped since fails every command until the card is lent again).
fn lent_ready(vm: &Volumes<'_>) -> Result<(), SdError> {
    if CARD_GEN.load(Ordering::Acquire) != LENT_GEN.load(Ordering::Acquire) {
        return Err(SdError::NoCard);
    }
    vm.device(|d| d.start()).map(|_| ())
}

/// The PC reads `blocks.len()` blocks from `lba` (on the SD bus through the open CMD18, so consecutive commands share
/// it; on SPI one CMD18).
pub fn lent_read(vm: &Volumes<'_>, lba: u32, blocks: &mut [Block]) -> Result<(), SdError> {
    on_big(|| lent_read_here(vm, lba, blocks)).unwrap_or(Err(SdError::Read))
}

/// [`lent_read`], on the stack it is called on.
fn lent_read_here(vm: &Volumes<'_>, lba: u32, blocks: &mut [Block]) -> Result<(), SdError> {
    lent_ready(vm)?;
    vm.device(|d| d.read(blocks, BlockIdx(lba))).map_err(|_| SdError::Read)
}

/// The PC's write(10) of `n` blocks from `lba` begins (see [`Device::write_begin`]); the blocks follow with
/// [`lent_write`], and [`lent_write_end`] says whether they were all written.
pub fn lent_write_begin(vm: &Volumes<'_>, lba: u32, n: u32) -> Result<(), SdError> {
    on_big(|| lent_write_begin_here(vm, lba, n)).unwrap_or(Err(SdError::Write))
}

/// [`lent_write_begin`], on the stack it is called on.
fn lent_write_begin_here(vm: &Volumes<'_>, lba: u32, n: u32) -> Result<(), SdError> {
    lent_ready(vm)?;
    vm.device(|d| d.write_begin(lba, n)).map_err(|_| SdError::Write)
}

pub fn lent_write(vm: &Volumes<'_>, lba: u32, blocks: &[Block]) -> Result<(), SdError> {
    on_big(|| lent_write_here(vm, lba, blocks)).unwrap_or(Err(SdError::Write))
}

/// [`lent_write`], on the stack it is called on.
fn lent_write_here(vm: &Volumes<'_>, lba: u32, blocks: &[Block]) -> Result<(), SdError> {
    lent_ready(vm)?;
    vm.device(|d| d.write(blocks, BlockIdx(lba)))
        .map_err(|_| SdError::Write)
}

pub fn lent_write_end(vm: &Volumes<'_>) -> Result<(), SdError> {
    on_big(|| vm.device(|d| d.write_end()).map_err(|_| SdError::Write)).unwrap_or(Err(SdError::Write))
}

/// `sd writetest` (PLAN M8.21): on a **FAT** card only, writes `/SDTEST.BIN` (the only file it creates or
/// overwrites; 1 MB of pseudo-random bytes), reads it back and compares CRC-32s. Returns (bytes, CRC-32, write ms,
/// read ms, the CRC read back). A check of the write path (writes are allowed without it since PLAN M8.8's speed
/// item); on an exFAT card see [`gap_write_test`]. `buf` is the work buffer (the caller's: 4 KB on core 0's stack
/// was too much, PLAN M8.12). Not inlined: its frame stays out of the console's `sd`.
#[inline(never)]
pub fn write_test(bus: &Bus, vm: &Volumes<'_>, buf: &mut [u8; 4096]) -> Result<(u32, u32, u64, u64, u32), SdError> {
    const NAME: &str = "SDTEST.BIN";
    const LEN: u32 = 1 << 20;
    start(bus, vm)?;
    let vol = vm.open_raw_volume(VolumeIdx(0)).map_err(|_| SdError::NotFat)?;
    let mut crc = Crc32::new();
    let t0 = embassy_time::Instant::now();
    let written = (|| {
        let root = vm.open_root_dir(vol).map_err(|_| SdError::Write)?;
        let file = vm.open_file_in_dir(root, NAME, Mode::ReadWriteCreateOrTruncate);
        let _ = vm.close_dir(root);
        let file = file.map_err(|_| SdError::Write)?;
        let mut x = 0x1234_5678u32;
        let mut r = Ok(());
        for _ in 0..LEN / buf.len() as u32 {
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *b = x as u8;
            }
            crc.update(buf);
            if vm.write(file, buf).is_err() {
                r = Err(SdError::Write);
                break;
            }
        }
        if vm.close_file(file).is_err() {
            r = r.and(Err(SdError::Write));
        }
        r
    })();
    let _ = vm.close_volume(vol);
    written?;
    let write_ms = t0.elapsed().as_millis();
    let t1 = embassy_time::Instant::now();
    let mut back = Crc32::new();
    let n = read(bus, vm, NAME, |d| back.update(d))?;
    let read_ms = t1.elapsed().as_millis();
    Ok((n, crc.value(), write_ms, read_ms, back.value()))
}

/// Reads block `lba` (512 bytes) into `out`.
pub fn read_block(vm: &Volumes<'_>, lba: u32, out: &mut [u8; 512]) -> Result<(), SdError> {
    vm.device(|c| c.read_one(lba, out)).map_err(|_| SdError::Read)
}

/// What [`gap_write_test`] found.
#[derive(Clone, Copy, Debug)]
pub struct GapTest {
    /// The blocks used (`lba..lba + blocks`), all zeros before and after.
    pub lba: u32,
    pub blocks: u32,
    /// Microseconds: the first [`GAP_SINGLE`] blocks written one at a time (CMD24), the rest as one run (CMD25),
    /// all read back, and the zeros written back.
    pub single_us: u64,
    pub run_us: u64,
    pub read_us: u64,
    pub restore_us: u64,
    /// Blocks read back different from what was written, and blocks not zero after the restore.
    pub wrong: u32,
    pub not_restored: u32,
}

/// Blocks [`gap_write_test`] writes one at a time, and in all.
pub const GAP_SINGLE: u32 = 64;
pub const GAP_BLOCKS: u32 = 2048;

/// The test pattern of block `lba` (xorshift, seeded by the block number).
fn gap_pattern(lba: u32, out: &mut [u8; 512]) {
    let mut x = lba.wrapping_mul(0x9E37_79B9) | 1;
    for b in out.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
}

/// `sd writetest` on a card without a FAT volume (PLAN M8.8): writes in the unused gap between the MBR and the
/// first partition, which only a raw write could touch: [`GAP_BLOCKS`] blocks half-way into the gap, used only if
/// the MBR is valid (not GPT), the gap holds them twice over, and they all read as zeros; they are zeros again
/// afterwards. Single blocks (CMD24) and one run (CMD25, as the PC's writes), read back and compared. `buf` is the
/// work buffer (at least 1 block).
pub fn gap_write_test(bus: &Bus, vm: &Volumes<'_>, buf: &mut [Block]) -> Result<GapTest, SdError> {
    start(bus, vm)?;
    let mut mbr = [0u8; 512];
    read_block(vm, 0, &mut mbr)?;
    if mbr[510..] != [0x55, 0xAA] {
        return Err(SdError::NoGap);
    }
    let mut first = u32::MAX;
    for e in mbr[446..510].as_chunks::<16>().0 {
        let kind = e[4];
        let lba = u32::from_le_bytes([e[8], e[9], e[10], e[11]]);
        if kind == 0xEE {
            return Err(SdError::NoGap);
        }
        if kind != 0 && lba > 0 {
            first = first.min(lba);
        }
    }
    let at = (first / 2) & !63;
    if first == u32::MAX || at < 64 || at + GAP_BLOCKS > first || buf.is_empty() {
        return Err(SdError::NoGap);
    }
    let chunk = buf.len().min(64);
    let blocks = buf.get_mut(..chunk).unwrap_or(&mut []);
    let n = |i: u32| (GAP_BLOCKS - i).min(chunk as u32) as usize;
    let read = |i: u32, blocks: &mut [Block]| {
        let k = n(i);
        let part = blocks.get_mut(..k).unwrap_or(&mut []);
        vm.device(|d| d.read(part, BlockIdx(at + i)))
            .map_err(|_| SdError::Read)
            .map(|()| k as u32)
    };
    // Only zeros may be written over.
    let mut i = 0;
    while i < GAP_BLOCKS {
        let k = read(i, blocks)?;
        if blocks
            .iter()
            .take(k as usize)
            .any(|b| b.contents.iter().any(|&x| x != 0))
        {
            return Err(SdError::NoGap);
        }
        i += k;
    }
    let mut t = GapTest {
        lba: at,
        blocks: GAP_BLOCKS,
        single_us: 0,
        run_us: 0,
        read_us: 0,
        restore_us: 0,
        wrong: 0,
        not_restored: 0,
    };
    let write_run = |zeros: bool, from: u32, blocks: &mut [Block]| -> Result<(), SdError> {
        vm.device(|d| d.write_begin(at + from, GAP_BLOCKS - from))
            .map_err(|_| SdError::Write)?;
        let mut i = from;
        let mut r = Ok(());
        while i < GAP_BLOCKS && r.is_ok() {
            let k = n(i);
            for (j, b) in blocks.iter_mut().take(k).enumerate() {
                if zeros {
                    b.contents = [0; 512];
                } else {
                    gap_pattern(at + i + j as u32, &mut b.contents);
                }
            }
            r = vm
                .device(|d| d.write(blocks.get(..k).unwrap_or(&[]), BlockIdx(at + i)))
                .map_err(|_| SdError::Write);
            i += k as u32;
        }
        let end = vm.device(|d| d.write_end()).map_err(|_| SdError::Write);
        r.and(end)
    };
    let t0 = embassy_time::Instant::now();
    let mut one = [Block::new()];
    for i in 0..GAP_SINGLE {
        gap_pattern(at + i, &mut one[0].contents);
        vm.device(|d| d.write(&one, BlockIdx(at + i)))
            .map_err(|_| SdError::Write)?;
    }
    t.single_us = t0.elapsed().as_micros();
    let t0 = embassy_time::Instant::now();
    let written = write_run(false, GAP_SINGLE, blocks);
    t.run_us = t0.elapsed().as_micros();
    let t0 = embassy_time::Instant::now();
    let mut i = 0;
    let mut want = [0u8; 512];
    while written.is_ok() && i < GAP_BLOCKS {
        let k = read(i, blocks)?;
        for (j, b) in blocks.iter().take(k as usize).enumerate() {
            gap_pattern(at + i + j as u32, &mut want);
            t.wrong += u32::from(b.contents != want);
        }
        i += k;
    }
    t.read_us = t0.elapsed().as_micros();
    // Zeros back, whatever happened (as one run, then checked).
    let t0 = embassy_time::Instant::now();
    let restored = write_run(true, 0, blocks);
    t.restore_us = t0.elapsed().as_micros();
    written?;
    restored?;
    let mut i = 0;
    while i < GAP_BLOCKS {
        let k = read(i, blocks)?;
        t.not_restored += blocks
            .iter()
            .take(k as usize)
            .filter(|b| b.contents.iter().any(|&x| x != 0))
            .count() as u32;
        i += k;
    }
    Ok(t)
}

/// Writes `n` bytes as `1.2 MB`-style text.
pub fn size_text(w: &mut impl Write, n: u32) -> core::fmt::Result {
    match n {
        0..1024 => write!(w, "{n} B"),
        1024..1_048_576 => write!(w, "{:.1} KB", n as f32 / 1024.0),
        _ => write!(w, "{:.1} MB", n as f32 / 1_048_576.0),
    }
}

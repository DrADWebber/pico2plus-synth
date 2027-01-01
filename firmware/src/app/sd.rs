// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SD card (PLAN M8.2, M8.13): the SD task, its commands, file lists, the USB drive's card hand-over and the
//! card-detect watch.

use core::fmt::Write as _;
#[cfg(feature = "storage-sd")]
use core::mem::MaybeUninit;
#[cfg(feature = "storage-sd")]
use core::ptr::addr_of_mut;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicPtr;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::AtomicU32;
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
use crate::settings;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
#[cfg(feature = "storage-sd")]
use embassy_time::Timer;
#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
use pico2plus_synth_firmware::big_stack::on_big_stack;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::is_playable;
#[cfg(feature = "storage-sd")]
use synth_core::ui::announce::ErrorWord;
#[cfg(feature = "storage-sd")]
use synth_core::ui::menu::START;

#[cfg(feature = "storage-sd")]
use crate::PSRAM_ID;
#[cfg(feature = "storage-sd")]
use crate::board;
use crate::console::Out;
#[cfg(feature = "storage-sd")]
use crate::console::say;
#[cfg(feature = "storage-sd")]
use crate::layout::LOAD_MAX;
#[cfg(feature = "storage-sd")]
use crate::layout::TEXT_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::TEXT_LEN;
#[cfg(feature = "storage-sd")]
use crate::layout::msc_blocks;
#[cfg(feature = "storage-sd")]
use crate::loader::ArcFail;
#[cfg(feature = "storage-sd")]
use crate::loader::MIDI_EXTS;
#[cfg(feature = "storage-sd")]
use crate::loader::archive_ws;
#[cfg(feature = "storage-sd")]
use crate::loader::has_ext;
#[cfg(feature = "storage-sd")]
use crate::loader::load_big;
#[cfg(feature = "storage-sd")]
use crate::loader::load_font;
#[cfg(feature = "storage-sd")]
use crate::loader::load_gen;
#[cfg(feature = "storage-sd")]
use crate::loader::play_at;
#[cfg(feature = "storage-sd")]
use crate::loader::play_from_archive;
#[cfg(feature = "storage-sd")]
use crate::loader::split_archive;
#[cfg(feature = "storage-sd")]
use crate::loader::start_loaded;
#[cfg(feature = "storage-sd")]
use crate::loader::with_archive;
#[cfg(feature = "storage-sd")]
use crate::morse_led;
#[cfg(feature = "storage-sd")]
use crate::player::MP3_STREAMING;
#[cfg(feature = "storage-sd")]
use crate::player::OggFrom;
#[cfg(feature = "storage-sd")]
use crate::player::PLAY_CMD;
#[cfg(feature = "storage-sd")]
use crate::player::PlayCmd;
#[cfg(feature = "storage-sd")]
use crate::player::play_mp3;
#[cfg(feature = "storage-sd")]
use crate::player::play_ogg;
#[cfg(feature = "storage-sd")]
use crate::player::stop_files;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_ABORT;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_FIRST;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::LOAD_ABORTED;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_BIG;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MIDI_ROOM;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::sf_midi_at;
#[cfg(feature = "storage-sd")]
use crate::start::FONT_DIR;
#[cfg(feature = "storage-sd")]
use crate::start::START_BUDGET_MS;
#[cfg(feature = "storage-sd")]
use crate::start::check_start;
#[cfg(feature = "storage-sd")]
use crate::start::find_font;
#[cfg(feature = "storage-sd")]
use crate::start::finish_start;
#[cfg(feature = "storage-sd")]
use crate::start::start_up;
#[cfg(feature = "storage-sd")]
use crate::start::start_wait;
#[cfg(feature = "storage-sd")]
use crate::start::take_start;
#[cfg(feature = "storage-sd")]
use crate::usb::MSC_STATS;
use crate::{
    drums, netaudio, player::STOP_FILE, sf2_player::FONT_LOADING, sf2_player::GEN_LOAD, sf2_player::LOAD_BUSY,
    sf2_player::LOAD_FAILED, sf2_player::LOAD_REQUESTED, sf2_player::SD_GEN, ui_screen,
};
#[cfg(feature = "board-fruitjam")]
use pico2plus_synth_firmware::board_ram::FruitJamRam;
#[cfg(any(feature = "board-pico-plus2", feature = "board-pico-plus2-w"))]
use pico2plus_synth_firmware::board_ram::PicoRam;

/// A path on the card: `/`-separated, long or 8.3 names, any case (`MP3/Get Down.mp3`); a file in an archive as
/// `archive:inner/name` (SPEC §14.10). As long as the menu's paths.
pub(crate) type Path = heapless::String<{ synth_core::ui::menu::PATH_MAX }>;

/// Console → the SD card task (PLAN M8.1).
// Without a card (`storage-sd` off) the no-card task refuses these without reading their paths (`nocard_task`).
#[cfg_attr(not(feature = "storage-sd"), allow(dead_code))]
pub(crate) enum SdCmd {
    /// List a folder (empty: the root).
    List(Path),
    Crc(Path),
    /// Play a file: an MP3 (`.MP3`, M8.7) streams from the card; a MIDI file (PLAN M8.2), a module (`.MOD`, M8.4)
    /// or a SID tune (`.SID`, M8.6) is loaded into the PSRAM first.
    Play(Path),
    /// Lend the card to the PC as a USB drive, or take it back (PLAN M8.8).
    Usb(bool),
    /// Load a SoundFont into the PSRAM (PLAN M8.9): MIDI files play through it from then on.
    Font(Path),
    /// List a folder into the menu (SPEC §14.7, `Action::List`).
    Browse(Path),
    /// The card itself (PLAN M8.21): `sd`, `sd speed`, `sd writetest`, `sd spi`, `sd bus`, `eject`.
    #[cfg(feature = "storage-sd")]
    Card(CardCmd),
    /// The drum machine's kits and banks (PLAN M8.30, `dm …`).
    Drum(drums::Card),
    /// Play the network stream `netaudio::play_url` named (PLAN M8.23): the MP3 player is this task's, the card
    /// isn't needed (taken while the card is lent to the PC too).
    Net,
}

/// Console `sd …` and `eject` (PLAN M8.21).
#[derive(Clone, Copy)]
#[cfg(feature = "storage-sd")]
pub(crate) enum CardCmd {
    Info,
    Speed,
    WriteTest,
    Spi,
    /// Start on the SD bus again from this step of `sdio::PROBE_STEPS`.
    Bus(usize),
    Eject,
}

pub(crate) static SD_CMD: Signal<ThreadModeRawMutex, SdCmd> = Signal::new();

#[cfg(feature = "storage-sd")]
/// The card and its bus, made once by the SD task (statics, so the mass-storage task can reach the card too).
static mut SD_BUS: MaybeUninit<pico2plus_synth_firmware::drivers::sd::Bus> = MaybeUninit::uninit();
// In the PSRAM (PLAN M8.13): only the SD and mass-storage tasks use it, from thread mode, after PSRAM init.
#[cfg(feature = "storage-sd")]
#[unsafe(link_section = ".psram_bss")]
static mut SD_VOLUMES: MaybeUninit<pico2plus_synth_firmware::drivers::sd::Volumes<'static>> = MaybeUninit::uninit();
#[cfg(feature = "storage-sd")]
/// The card for the mass-storage task (null until the SD task has made it).
static SD_CARD: AtomicPtr<pico2plus_synth_firmware::drivers::sd::Volumes<'static>> =
    AtomicPtr::new(core::ptr::null_mut());

/// The card is lent to the PC (PLAN M8.8): the PC reads and writes its blocks, the board leaves it alone. Its size
/// in blocks while it is.
pub(crate) static USB_DISK: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "storage-sd")]
pub(crate) static CARD_BLOCKS: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "storage-sd")]
/// The card, for the mass-storage task while it is lent to the PC.
pub(crate) fn card() -> Option<&'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>> {
    let p = SD_CARD.load(Ordering::Acquire);
    // SAFETY: the SD task wrote it once into a static (it lives for ever) before publishing the pointer. Everything
    // runs on core 0's executor, and each use is a synchronous call (no `await` inside), so uses never overlap; while
    // USB_DISK is set the SD task does no card work, so the PC's raw block access and the board's FAT work never mix.
    (!p.is_null()).then(|| unsafe { &*p })
}

#[cfg(feature = "storage-sd")]
/// The card while it is still lent (`usb off` in the middle of a command fails the rest of it).
pub(crate) fn lent() -> Option<&'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>> {
    card().filter(|_| USB_DISK.load(Ordering::Acquire))
}

/// Asks the SD task to lend the card to the PC or take it back (a file streaming from it stops first).
pub(crate) fn request_usb(on: bool) {
    if on {
        STOP_FILE.store(true, Ordering::Relaxed);
    }
    SD_CMD.signal(SdCmd::Usb(on));
}

/// Text written into a buffer (in the PSRAM), cut short when it is full.
#[cfg(feature = "storage-sd")]
pub(crate) struct PsramText {
    pub(crate) buf: &'static mut [u8],
    pub(crate) len: usize,
}

#[cfg(feature = "storage-sd")]
impl PsramText {
    pub(crate) fn as_str(&self) -> &str {
        let b = self.buf.get(..self.len).unwrap_or(&[]);
        // Cut back to a whole character (a long name may have been cut in the middle of one).
        let mut n = b.len();
        while n > 0 && core::str::from_utf8(b.get(..n).unwrap_or(&[])).is_err() {
            n -= 1;
        }
        core::str::from_utf8(b.get(..n).unwrap_or(&[])).unwrap_or("")
    }

    fn full(&self) -> bool {
        self.len + 64 >= self.buf.len()
    }
}

#[cfg(feature = "storage-sd")]
impl core::fmt::Write for PsramText {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        if let (Some(dst), Some(src)) = (self.buf.get_mut(self.len..self.len + n), s.as_bytes().get(..n)) {
            dst.copy_from_slice(src);
            self.len += n;
        }
        Ok(())
    }
}

/// The SD task's right to the archive workspace (one, made in `sd_task`): a borrow of it is the workspace's borrow.
#[cfg(feature = "storage-sd")]
pub(crate) struct ArchiveSlot(());

#[cfg(feature = "storage-sd")]
/// The microSD card (PLAN M8.1): console `ls [folder]` lists a folder (long names), `crc <file>` reads a file back and prints
/// its length and CRC-32 (compare `crc32 <file>` on the PC). The card is started up anew for each command.
#[embassy_executor::task]
pub(crate) async fn sd_task(
    spi: board::SdSpi,
    cs: board::SdChipSelect,
    sdio_card: pico2plus_synth_firmware::drivers::sdio::SdioCard,
    ram: FruitJamRam,
) {
    let _ = ram;
    use pico2plus_synth_firmware::drivers::sd;
    // SAFETY: this task runs once; the statics are written here before anything reads them (the mass-storage task
    // only through SD_CARD, published after).
    let (bus, vm) = unsafe {
        let bus: &'static sd::Bus = (*addr_of_mut!(SD_BUS)).write(sd::bus(spi));
        let vm: &'static sd::Volumes<'static> =
            (*addr_of_mut!(SD_VOLUMES)).write(sd::volume_manager(bus, cs, sdio_card));
        (bus, vm)
    };
    SD_CARD.store(core::ptr::from_ref(vm).cast_mut(), Ordering::Release);
    // A big font's path (`SF_BIG`).
    let mut big_font = Path::new();
    // Power-up (PLAN M8.24): USB first, then the card work, which is synchronous (the SD task's future stays small)
    // and bounded by a read deadline: a slow or corrupt card can't keep the board off USB.
    let skip = start_wait().await;
    sd::read_deadline(Some(START_BUDGET_MS));
    check_start(bus, vm);
    if !pico2plus_synth_firmware::drivers::sdio::card_in_slot() {
        morse_led::error(ErrorWord::NoSd);
    }
    embassy_futures::yield_now().await;
    // The archive workspace (`archive_ws`).
    let mut ws = ArchiveSlot(());
    // Play without being asked (PLAN M8.24), unless button 3 was held.
    start_up(bus, vm, skip);
    if sd::read_deadline(None) {
        let _ = write!(
            Out,
            "start: the card took more than {} s: its reads were stopped (a damaged card? check it on a PC)\r\n",
            START_BUDGET_MS / 1000
        );
        ui_screen::menu_error(format_args!("start: the card took too long: check it on a PC"));
        morse_led::error(ErrorWord::Sd);
    }
    // The card-detect change the start folder was last looked for after.
    let mut checked = sd::CARD_GEN.load(Ordering::Acquire);
    loop {
        // Done with any font command (or the request was replaced by another command): see `FONT_LOADING`.
        FONT_LOADING.store(false, Ordering::Release);
        let cmd = match embassy_futures::select::select(SD_CMD.wait(), SD_GEN.wait()).await {
            embassy_futures::select::Either::First(cmd) => {
                // No await since the wait: the generator hasn't looked in between.
                FONT_LOADING.store(matches!(cmd, SdCmd::Font(_)), Ordering::Release);
                cmd
            }
            embassy_futures::select::Either::Second(what) => {
                // A generated track's samples (PLAN M8.11), if still wanted.
                if GEN_LOAD
                    .compare_exchange(LOAD_REQUESTED, LOAD_BUSY, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    let r = if GEN_ABORT.load(Ordering::Acquire) {
                        LOAD_ABORTED
                    } else if !SF_BIG.load(Ordering::Acquire) || USB_DISK.load(Ordering::Acquire) {
                        LOAD_FAILED
                    } else {
                        Apart(load_gen(bus, vm, &big_font, what & 1, what & GEN_FIRST != 0)).await
                    };
                    GEN_LOAD.store(r, Ordering::Release);
                }
                continue;
            }
        };
        // Another card (or the same one again): look for its start folder before anything lists it.
        let generation = sd::CARD_GEN.load(Ordering::Acquire);
        if generation != checked && !USB_DISK.load(Ordering::Acquire) {
            checked = generation;
            check_start(bus, vm);
        }
        if let SdCmd::Card(what) = cmd {
            Apart(card_command(bus, vm, what)).await;
            continue;
        }
        if let SdCmd::Usb(on) = cmd {
            if on {
                stop_files().await;
                match sd::blocks(bus, vm) {
                    Ok(n) => {
                        CARD_BLOCKS.store(n, Ordering::Relaxed);
                        USB_DISK.store(true, Ordering::Release);
                        let _ = write!(
                            Out,
                            "sd: the card ({} MB) is on USB: a drive on the PC. Eject it there, then double-tap button \
                             1 (or `usb off`) to give it back\r\n",
                            u64::from(n) / 2048
                        );
                    }
                    Err(e) => {
                        let _ = write!(Out, "sd: can't lend the card: {e:?}\r\n");
                    }
                }
            } else if USB_DISK.swap(false, Ordering::AcqRel) {
                let _ = write!(Out, "sd: the card is back on the board\r\n");
                check_start(bus, vm);
            }
            continue;
        }
        if let SdCmd::Net = cmd {
            Apart(netaudio::play_net()).await;
            continue;
        }
        if USB_DISK.load(Ordering::Acquire) {
            let _ = write!(
                Out,
                "sd: the card is on USB (eject it on the PC, then double-tap button 1 or `usb off`)\r\n"
            );
            ui_screen::menu_error(format_args!("the card is on USB (usb off to take it back)"));
            if let SdCmd::Browse(_) = cmd {
                ui_screen::end_listing();
            }
            continue;
        }
        let start = take_start(&cmd);
        Apart(sd_command(bus, vm, &cmd, &mut big_font, &mut ws)).await;
        if let Some((source, style)) = start {
            finish_start(source, style);
        }
    }
}

/// The SD task's stand-in on a board without a card (`storage-flash`, PLAN M10.4): it plays network streams
/// (`SdCmd::Net`, the MP3 player is this task's), says the card's commands need a card, and fails a generated track's
/// sample load at once (no SoundFont without a card).
#[cfg(any(not(feature = "storage-sd"), feature = "auto"))]
#[embassy_executor::task]
pub(crate) async fn nocard_task(ram: PicoRam) {
    let _ = ram;
    use embassy_futures::select::{Either, select};
    // The settings in flash (PLAN M10.3), the card's file's stand-in; on the PSRAM's big stack (the parser's frame).
    on_big_stack(&mut || settings::load_without_card());
    // No card here: the menu's lists say so, and a SoundFont source takes the built-in font by itself (PLAN M10.7).
    ui_screen::set_card(synth_core::ui::menu::CardState::Out);
    // The built-in sounds (PLAN M10.7): `start` from the flash settings, with the built-in font and kits.
    #[cfg(feature = "sounds")]
    Apart(crate::sounds::start_without_card()).await;
    loop {
        FONT_LOADING.store(false, Ordering::Release);
        let got = select(SD_CMD.wait(), SD_GEN.wait()).await;
        FONT_LOADING.store(matches!(got, Either::First(SdCmd::Font(_))), Ordering::Release);
        match got {
            Either::First(SdCmd::Net) => Apart(netaudio::play_net()).await,
            // With the built-in sounds: `sf` loads the built-in font (the only one here), the drum machine's
            // commands use the built-in kits.
            #[cfg(feature = "sounds")]
            Either::First(SdCmd::Font(name)) => {
                if !name.is_empty() && !synth_core::sounds::is_builtin_font(&name) {
                    let _ = write!(
                        Out,
                        "sf: no card on this board: the built-in font instead of {name}\r\n"
                    );
                }
                Apart(crate::sounds::load_font()).await;
            }
            #[cfg(feature = "sounds")]
            Either::First(SdCmd::Drum(c)) => Apart(crate::drums::nocard_command(&c)).await,
            Either::First(cmd) => {
                let _ = write!(Out, "no card on this board: files, fonts and kits need one\r\n");
                ui_screen::menu_error(format_args!("no card on this board"));
                if let SdCmd::Browse(_) = cmd {
                    ui_screen::end_listing();
                }
            }
            Either::Second(_) => {
                if GEN_LOAD
                    .compare_exchange(LOAD_REQUESTED, LOAD_BUSY, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    GEN_LOAD.store(LOAD_FAILED, Ordering::Release);
                }
            }
        }
    }
}

/// A future polled through a function of its own (PLAN M8.12): LTO inlines the polls of `async fn`s into their
/// caller's, and the inlined temporaries of every branch add up in one big frame on core 0's stack, under the
/// deepest calls. Wrapped, the callee's frame is there only while it runs.
pub(crate) struct Apart<F>(pub(crate) F);

impl<F: core::future::Future> core::future::Future for Apart<F> {
    type Output = F::Output;

    #[inline(never)]
    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        // SAFETY: structural pinning: the inner future is never moved out of (or replaced in) the pinned `Apart`.
        unsafe { self.map_unchecked_mut(|a| &mut a.0) }.poll(cx)
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task's commands but the card's own and USB (`SdCmd::Browse`, `List`, `Play`, `Font`, `Crc`), polled apart
/// ([`Apart`]): inlined, their temporaries made the task's frame 5.2 KB, under every generated track's sample load
/// (PLAN M8.12).
async fn sd_command(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    cmd: &SdCmd,
    big_font: &mut Path,
    ws: &mut ArchiveSlot,
) {
    match cmd {
        SdCmd::Usb(_) | SdCmd::Card(_) | SdCmd::Net => {}
        SdCmd::Drum(c) => Apart(drums::sd_command(bus, vm, c, ws)).await,
        SdCmd::Browse(path) => sd_browse(bus, vm, path, ws),
        SdCmd::List(path) => Apart(sd_list(bus, vm, path, ws)).await,
        SdCmd::Play(name) => Apart(sd_play(bus, vm, name, big_font, ws)).await,
        SdCmd::Font(name) => Apart(sd_font(bus, vm, name, big_font)).await,
        SdCmd::Crc(name) => sd_crc(bus, vm, name),
    }
}

#[cfg(feature = "storage-sd")]
/// `SdCmd::Browse`: a folder or an archive listed into the menu. Each of `sd_command`'s arms is a function of its
/// own (PLAN M8.26): inlined, their temporaries added up in one frame under every SD command.
/// Another page of a big list (SPEC §14.4 "Pages") is the same command for the same path: every entry is read again
/// (a folder's directory, a `.zip`'s central directory, a `.tar.gz` inflated from its start) and the menu keeps the
/// page's names (`Menu::begin_listing` of the folder it shows keeps the page asked for).
#[inline(never)]
fn sd_browse(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    path: &Path,
    ws: &mut ArchiveSlot,
) {
    use pico2plus_synth_firmware::drivers::sd;
    if let Some((outer, _)) = split_archive(path) {
        // An archive's playable files, like a folder's (SPEC §14.10).
        let r = match archive_ws(ws) {
            Some(ws) => ui_screen::list_into(path, |add| {
                with_archive(bus, vm, ws, outer, |a, rd, ws| {
                    a.list(rd, ws, |e| {
                        if let (false, Ok(n)) = (e.name_truncated, core::str::from_utf8(e.name)) {
                            add(n, false);
                        }
                        true
                    })
                    .map_err(ArcFail::from)
                })
            }),
            None => Err(ArcFail::NoPsram),
        };
        if let Err(e) = r {
            let _ = write!(Out, "sd: /{path}: {e}\r\n");
            ui_screen::end_listing();
            ui_screen::menu_error(format_args!("{e}: {outer}"));
        }
        return;
    }
    // Straight into the menu (in the PSRAM): the listing runs inside the FAT layer, synchronously, so
    // nothing else uses the menu meanwhile.
    let r = ui_screen::list_into(path, |add| {
        sd::list(bus, vm, path, |name, _, dir| {
            let mut n = ui_screen::Name::new();
            let _ = write!(n, "{name}");
            add(n.as_str(), dir);
        })
    });
    if let Err(e) = r {
        let _ = write!(Out, "sd: /{path}: {e:?}\r\n");
        ui_screen::menu_error(format_args!("/{path}: {e:?}"));
        if is_start(path) && !check_start(bus, vm) {
            // The start folder has gone (another card): the root instead.
            SD_CMD.signal(SdCmd::Browse(Path::new()));
        }
    }
}

#[cfg(feature = "storage-sd")]
/// `SdCmd::List`: a folder or an archive listed on the console.
async fn sd_list(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    path: &Path,
    ws: &mut ArchiveSlot,
) {
    use pico2plus_synth_firmware::drivers::sd;
    // Collected into the PSRAM first (the listing runs inside the FAT layer, where we can't wait for the
    // serial port; SRAM has no room for long names), then printed.
    // SAFETY: the text region is above LOAD_MAX and below the stream window; only this task uses it, one
    // command at a time.
    let buf = unsafe {
        core::slice::from_raw_parts_mut((pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut u8, TEXT_LEN)
    };
    let mut text = PsramText { buf, len: 0 };
    if let Some((outer, _)) = split_archive(path) {
        // An archive's files (SPEC §14.10), the playable ones marked.
        let t0 = embassy_time::Instant::now();
        let r = match archive_ws(ws) {
            Some(ws) => with_archive(bus, vm, ws, outer, |a, rd, ws| {
                a.list(rd, ws, |e| {
                    let mut s: heapless::String<12> = heapless::String::new();
                    let _ = sd::size_text(&mut s, u32::try_from(e.size()).unwrap_or(u32::MAX));
                    let mark = if is_playable(e.name) { '*' } else { ' ' };
                    let name = core::str::from_utf8(e.name).unwrap_or("(name not UTF-8)");
                    let cut = if e.name_truncated { "..." } else { "" };
                    let _ = write!(text, "  {s:<10}{mark} {name}{cut}\r\n");
                    true
                })
                .map(|n| (n, a.format()))
                .map_err(ArcFail::from)
            }),
            None => Err(ArcFail::NoPsram),
        };
        match r {
            Ok((n, format)) => {
                let mut line: heapless::String<240> = heapless::String::new();
                let _ = write!(
                    line,
                    "sd: /{outer} ({format:?}): {n} files (* plays), listed in {} ms\r\n",
                    t0.elapsed().as_millis()
                );
                say(&line).await;
                say(text.as_str()).await;
                if text.full() {
                    say("  … (more than fit)\r\n").await;
                }
            }
            Err(e) => {
                let _ = write!(Out, "sd: /{path}: {e}\r\n");
            }
        }
        return;
    }
    let mut count = 0u32;
    let r = sd::list(bus, vm, path, |name, size, dir| {
        count += 1;
        let _ = write!(text, "  ");
        if dir {
            // As wide as the longest size and its space ("1010.8 KB " ran into the name: PLAN M8.34).
            let _ = write!(text, "<dir>     ");
        } else {
            let mut s: heapless::String<12> = heapless::String::new();
            let _ = sd::size_text(&mut s, size);
            let _ = write!(text, "{s:<9} ");
        }
        let _ = write!(text, "{name}{}\r\n", if dir { "/" } else { "" });
    });
    match r {
        Ok(bytes) => {
            let mut line: heapless::String<160> = heapless::String::new();
            let _ = write!(line, "sd: card {} MB, /{path}: {count} entries\r\n", bytes / 1_048_576);
            say(&line).await;
            say(text.as_str()).await;
            if text.full() {
                say("  … (more than fit)\r\n").await;
            }
        }
        Err(e) => {
            let _ = write!(Out, "sd: /{path}: {e:?}\r\n");
            if is_start(path) && !check_start(bus, vm) {
                SD_CMD.signal(SdCmd::List(Path::new()));
            }
        }
    }
}

#[cfg(feature = "storage-sd")]
/// `SdCmd::Play`: a file played from the card.
async fn sd_play(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    name: &Path,
    big_font: &mut Path,
    ws: &mut ArchiveSlot,
) {
    use pico2plus_synth_firmware::drivers::sd;
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "sd: no PSRAM to play {name} with\r\n");
        return;
    }
    ui_screen::set_file_name(name);
    // Stop a file that is playing from the PSRAM before overwriting it; the generator through the font or the SID
    // first (`stop_files` alone ended its player and the synth engines took over).
    if crate::sf2_player::SF_GEN.load(Ordering::Acquire) {
        crate::generator::stop_generator().await;
    }
    stop_files().await;
    if let Some((outer, inner)) = split_archive(name) {
        Apart(play_from_archive(bus, vm, archive_ws(ws), big_font, name, outer, inner)).await;
        return;
    }
    let ext = name.as_bytes().get(name.len().saturating_sub(4)..).unwrap_or(&[]);
    let audio = synth_core::audio::is_audio_name(name.as_bytes());
    if audio || ext.eq_ignore_ascii_case(b".ogg") {
        match sd::OpenFile::open(bus, vm, name) {
            Ok(file) => {
                let _ = write!(Out, "sd: {name}: streaming\r\n");
                if audio {
                    Apart(crate::audio_player::play_audio(vm, OggFrom::Card(&file), name)).await;
                } else {
                    Apart(play_ogg(vm, OggFrom::Card(&file), name)).await;
                }
                file.close(vm);
            }
            Err(e) => {
                let _ = write!(Out, "sd: {name}: {e:?}\r\n");
                ui_screen::menu_error(format_args!("{name}: {e:?}"));
            }
        }
        return;
    }
    if ext.eq_ignore_ascii_case(b".mp3") {
        match sd::OpenFile::open(bus, vm, name) {
            Ok(file) => {
                let _ = write!(Out, "sd: {name}: streaming\r\n");
                Apart(play_mp3(vm, &file)).await;
                file.close(vm);
            }
            Err(e) => {
                let _ = write!(Out, "sd: {name}: {e:?}\r\n");
                ui_screen::menu_error(format_args!("{name}: {e:?}"));
            }
        }
        return;
    }
    // A MIDI file goes after a loaded SoundFont, to play through it; anything else goes at the start,
    // over the font (which is then gone).
    let midi = has_ext(name.as_bytes(), &MIDI_EXTS);
    if midi && SF_BIG.load(Ordering::Acquire) {
        SF_LEN.store(0, Ordering::Release);
        if let Some((at, len)) = Apart(load_big(bus, vm, big_font, name, None)).await {
            PLAY_CMD.signal(PlayCmd::Psram { at, len });
        }
        return;
    }
    let at = play_at(midi);
    // SAFETY: the PSRAM was found, and the player (its only other user) has stopped.
    let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
    // Files go below the players' own regions (`LOAD_MAX`); a longer one is cut short.
    let mem = mem.get_mut(at..LOAD_MAX).unwrap_or(&mut []);
    let mut len = 0usize;
    let r = sd::read(bus, vm, name, |d| {
        if let Some(dst) = mem.get_mut(len..len + d.len()) {
            dst.copy_from_slice(d);
            len += d.len();
        }
    });
    match r {
        Ok(n) => {
            if len < n as usize {
                let _ = write!(Out, "sd: {name}: {n} bytes, only the first {len} fit in PSRAM\r\n");
            } else {
                let _ = write!(Out, "sd: {name}: {n} bytes into PSRAM\r\n");
            }
            start_loaded(name.as_bytes(), at, len);
        }
        Err(e) => {
            let _ = write!(Out, "sd: {name}: {e:?}\r\n");
            ui_screen::menu_error(format_args!("{name}: {e:?}"));
        }
    }
}

#[cfg(feature = "storage-sd")]
/// `SdCmd::Font`: a SoundFont loaded.
async fn sd_font(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    name: &Path,
    big_font: &mut Path,
) {
    use pico2plus_synth_firmware::drivers::sd;
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "sf: no PSRAM to load {name} into\r\n");
        return;
    }
    stop_files().await;
    SF_LEN.store(0, Ordering::Release);
    // `sf builtin` (PLAN M10.7): the built-in font, copied from flash.
    #[cfg(feature = "sounds")]
    if synth_core::sounds::is_builtin_font(name) {
        SF_BIG.store(false, Ordering::Release);
        crate::sounds::load_font().await;
        return;
    }
    // A bare `sf` (an empty path): the font start-up would choose (SPEC §15.7). Probing uses the loading area,
    // which nothing reads now (files stopped, SF_LEN 0) and which loading the font overwrites anyway.
    let found;
    let name = if name.is_empty() {
        match find_font(bus, vm) {
            Some(path) => {
                found = path;
                &found
            }
            None => {
                // The card has none: the built-in font (PLAN M10.7), if the flash holds it.
                #[cfg(feature = "sounds")]
                if crate::sounds::present() {
                    let _ = write!(Out, "sf: no suitable SoundFont in /{FONT_DIR}: the built-in font\r\n");
                    SF_BIG.store(false, Ordering::Release);
                    crate::sounds::load_font().await;
                    return;
                }
                let _ = write!(Out, "sf: no suitable SoundFont in /{FONT_DIR}\r\n");
                ui_screen::menu_error(format_args!("no suitable SoundFont in /{FONT_DIR}"));
                return;
            }
        }
    } else {
        name
    };
    ui_screen::set_font_name(name);
    let size = match sd::OpenFile::open(bus, vm, name) {
        Ok(f) => {
            let n = f.len as usize;
            f.close(vm);
            // A card font, not the flash copy: the generator may take over on the engines now (`FONT_LOADING`).
            FONT_LOADING.store(false, Ordering::Release);
            n
        }
        Err(e) => {
            let _ = write!(Out, "sf: {name}: {e:?}\r\n");
            // Not on the card (or no card): the built-in font (PLAN M10.7), if the flash holds it.
            #[cfg(feature = "sounds")]
            if crate::sounds::present() {
                let _ = write!(Out, "sf: the built-in font instead\r\n");
                SF_BIG.store(false, Ordering::Release);
                crate::sounds::load_font().await;
                return;
            }
            ui_screen::menu_error(format_args!("{name}: {e:?}"));
            return;
        }
    };
    // An SF3 font (Ogg Vorbis samples) always goes the big fonts' way: its samples are decoded as a
    // MIDI file needs them.
    let sf3 = name.len() >= 4
        && name
            .get(name.len() - 4..)
            .is_some_and(|e| e.eq_ignore_ascii_case(".sf3"));
    if !sf3 && sf_midi_at(size) + SF_MIDI_ROOM <= LOAD_MAX && !Apart(load_font(bus, vm, name)).await {
        SF_BIG.store(false, Ordering::Release);
    } else if check_big_font(bus, vm, name) {
        *big_font = name.clone();
        SF_BIG.store(true, Ordering::Release);
    }
    if SF_LEN.load(Ordering::Acquire) == 0 && !SF_BIG.load(Ordering::Acquire) {
        ui_screen::menu_error(format_args!("{name}: not loaded (the console says why)"));
    }
}

#[cfg(feature = "storage-sd")]
/// `SdCmd::Crc`: a file's CRC-32.
#[inline(never)]
fn sd_crc(
    bus: &'static pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &'static pico2plus_synth_firmware::drivers::sd::Volumes<'static>,
    name: &Path,
) {
    use pico2plus_synth_firmware::drivers::sd;
    let mut crc = sd::Crc32::new();
    let t0 = embassy_time::Instant::now();
    // The fast way (FAT32): 4 KB pieces through the text region (one command at a time, as `sd speed`),
    // else the old way.
    let buf = msc_blocks();
    // Why the old way was taken (None: the fast way), shown on the result line.
    let mut slow: Option<sd::SdError> = None;
    let r = match sd::FastFile::open(bus, vm, name, buf) {
        Ok(mut f) => {
            // SAFETY: the text region is above LOAD_MAX and below the stream window; only this task uses
            // it, one command at a time (as `sd speed`).
            let chunk = unsafe {
                core::slice::from_raw_parts_mut((pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut u8, 4096)
            };
            let mut result = Ok(f.len());
            let mut len = 0u32;
            while len < f.len() {
                let want = (4096u32).min(f.len() - len) as usize;
                if f.read_at(vm, len, chunk.get_mut(..want).unwrap_or(&mut [])).is_err() {
                    result = Err(sd::SdError::Read);
                    break;
                }
                crc.update(chunk.get(..want).unwrap_or(&[]));
                len += want as u32;
            }
            f.close(vm);
            result
        }
        Err(e) => {
            slow = Some(e);
            sd::read(bus, vm, name, |d| crc.update(d))
        }
    };
    match r {
        Ok(n) => {
            let ms = t0.elapsed().as_millis().max(1);
            let _ = write!(
                Out,
                "sd: {name}: {n} bytes, crc32 {:08x}, {} ms ({} KB/s)",
                crc.value(),
                ms,
                u64::from(n) / ms
            );
            let _ = match slow {
                None => write!(Out, ", multi-block\r\n"),
                Some(e) => write!(Out, ", block by block ({e:?})\r\n"),
            };
        }
        Err(e) => {
            let _ = write!(Out, "sd: {name}: {e:?}\r\n");
        }
    }
}

#[cfg(feature = "storage-sd")]
/// A font file on the card read in place (seek, then read until the buffer is full), for `sf2::subset`: through
/// [`sd::FastFile`](pico2plus_synth_firmware::drivers::sd::FastFile) where there is one (the multi-block reads, PLAN M8.8),
/// else the old way.
pub(crate) struct CardSource<'a, 'b> {
    pub(crate) vm: &'a pico2plus_synth_firmware::drivers::sd::Volumes<'b>,
    pub(crate) file: Option<&'a pico2plus_synth_firmware::drivers::sd::OpenFile>,
    pub(crate) fast: Option<&'a mut pico2plus_synth_firmware::drivers::sd::FastFile>,
    /// The next `fill`'s offset in the file (the fast way; the slow way keeps it in the `RawFile`).
    pub(crate) pos: u32,
}

#[cfg(feature = "storage-sd")]
impl CardSource<'_, '_> {
    /// Moves to byte `at` (fast: just the position; slow: a seek).
    pub(crate) fn at(&mut self, at: u32) -> bool {
        match self.fast.as_mut() {
            Some(_) => {
                self.pos = at;
                true
            }
            None => self.file.is_some_and(|f| f.seek(self.vm, at).is_ok()),
        }
    }

    /// Fills `buf` from where the file is.
    pub(crate) fn fill(&mut self, buf: &mut [u8]) -> bool {
        match self.fast.as_mut() {
            Some(f) => {
                let mut n = 0;
                while n < buf.len() {
                    let Some(space) = f.len().checked_sub(self.pos) else {
                        break;
                    };
                    let want = (buf.len() - n).min(space as usize);
                    let piece = buf.get_mut(n..n + want).unwrap_or(&mut []);
                    if f.read_at(self.vm, self.pos, piece).is_err() {
                        return false;
                    }
                    self.pos += want as u32;
                    n += want;
                }
                n == buf.len()
            }
            None => {
                let Some(file) = self.file else {
                    return false;
                };
                let mut n = 0;
                while n < buf.len() {
                    match file.read(self.vm, buf.get_mut(n..).unwrap_or(&mut [])) {
                        Ok(0) | Err(_) => return false,
                        Ok(k) => n += k,
                    }
                }
                true
            }
        }
    }
}

#[cfg(feature = "storage-sd")]
impl synth_core::sf2::subset::Source for CardSource<'_, '_> {
    fn read_at(&mut self, at: u32, buf: &mut [u8]) -> bool {
        self.at(at) && self.fill(buf)
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task: `sf` with a font too big for the PSRAM, or an SF3 (PLAN M8.10): checks it is a SoundFont (its preset data
/// copied into the PSRAM and parsed) and says how it will be used. Returns whether it is one.
fn check_big_font(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    name: &str,
) -> bool {
    use synth_core::sf2::subset::Subset;
    let file = match pico2plus_synth_firmware::drivers::sd::OpenFile::open(bus, vm, name) {
        Ok(f) => f,
        Err(e) => {
            let _ = write!(Out, "sf: {name}: {e:?}\r\n");
            return false;
        }
    };
    // SAFETY: no file is playing (stopped by the caller) and SF_LEN is 0, so nothing reads the loading area.
    let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
    let area = mem.get_mut(..LOAD_MAX - SF_MIDI_ROOM).unwrap_or(&mut []);
    let r = {
        let mut src = CardSource {
            vm,
            file: Some(&file),
            fast: None,
            pos: 0,
        };
        Subset::begin(&mut src, area)
    };
    let size = file.len;
    file.close(vm);
    match r.and_then(|s| synth_core::sf2::Font::parse(area.get(..s.len()).unwrap_or(&[]))) {
        Ok(font) => {
            let _ = write!(
                Out,
                "sf: {name}: {} MB, {} presets{}: too big for the PSRAM, so each MIDI file played (and each \
                 generated track, `sf gen on`) gets only the samples it needs (halved in rate where that is still too much)\r\n",
                size / 1_048_576,
                font.presets(),
                if font.compressed() {
                    ", SF3 (Ogg Vorbis samples, decoded as they load)"
                } else {
                    ""
                }
            );
            true
        }
        Err(e) => {
            let _ = write!(Out, "sf: {name} is not a SoundFont ({e:?})\r\n");
            false
        }
    }
}

/// Where a MIDI file of `len` bytes (at most `SF_MIDI_ROOM`) goes when it plays through a big font: at the top of
/// the loading area.
#[cfg(feature = "storage-sd")]
pub(crate) fn big_midi_at(len: usize) -> usize {
    (LOAD_MAX - len.min(SF_MIDI_ROOM)) & !0xFFF
}

/// The card has the start folder (`/synth`, SPEC §14.4): file lists and a bare `ls` start there. Checked when the
/// SD task starts, when the card comes back from USB, and when listing the start folder fails.
pub static HAS_START: AtomicBool = AtomicBool::new(false);

/// `path` (as the SD task gets it, no `/` at the start) is the start folder.
#[cfg(feature = "storage-sd")]
pub(crate) fn is_start(path: &str) -> bool {
    path.trim_end_matches('/')
        .eq_ignore_ascii_case(START.trim_start_matches('/'))
}

#[cfg(feature = "storage-sd")]
/// Console `eject` and the menu's *Eject the card* (PLAN M8.21): stops card work (an MP3 stream ends; loads fail
/// at their next block, as the card refuses reads), and the SD task says when the card is safe to remove. Again,
/// or a card inserted, takes it back.
pub fn eject() {
    use pico2plus_synth_firmware::drivers::sd;
    if sd::EJECTED.swap(false, Ordering::AcqRel) {
        let _ = write!(Out, "sd: the card is back\r\n");
        ui_screen::set_card(synth_core::ui::menu::CardState::In);
        return;
    }
    if USB_DISK.load(Ordering::Acquire) {
        let _ = write!(Out, "sd: the card is on USB: eject it on the PC, then `usb off`\r\n");
        return;
    }
    sd::EJECTED.store(true, Ordering::Release);
    if MP3_STREAMING.load(Ordering::Relaxed) {
        STOP_FILE.store(true, Ordering::Relaxed);
    }
    ui_screen::set_card(synth_core::ui::menu::CardState::Ejected);
    SD_CMD.signal(SdCmd::Card(CardCmd::Eject));
}

#[cfg(feature = "storage-sd")]
/// Watches card detect (the slot's switch, PLAN M8.21) every 50 ms; a level that holds for 3 looks is a change. Pulled: an MP3
/// stream stops, loads fail at their next block (`sd.rs` reads the pin before each), players already in the PSRAM
/// play on, and the menu says "no card". Inserted: the card is started at its next use (SD bus, else SPI) and a file
/// list showing is read again. Nothing but the count while the card is on USB (the PC's).
#[embassy_executor::task]
pub(crate) async fn card_watch_task(
    detect: pico2plus_synth_firmware::drivers::sdio::CardDetect<'static>,
    ram: FruitJamRam,
) {
    let _ = ram;
    use pico2plus_synth_firmware::drivers::sd;
    use synth_core::ui::menu::CardState;
    let mut present = detect.card_present();
    let mut same = 0u8;
    if !present {
        ui_screen::set_card(CardState::Out);
    }
    loop {
        Timer::after_millis(50).await;
        let now = detect.card_present();
        if now == present {
            same = 0;
            continue;
        }
        same += 1;
        if same < 3 {
            continue;
        }
        same = 0;
        present = now;
        sd::CARD_GEN.fetch_add(1, Ordering::AcqRel);
        if USB_DISK.load(Ordering::Acquire) {
            continue;
        }
        if present {
            sd::EJECTED.store(false, Ordering::Release);
            let _ = write!(Out, "sd: card inserted\r\n");
            ui_screen::set_card(CardState::In);
        } else {
            if MP3_STREAMING.load(Ordering::Relaxed) {
                STOP_FILE.store(true, Ordering::Relaxed);
            }
            let _ = write!(Out, "sd: card removed\r\n");
            ui_screen::set_card(CardState::Out);
        }
    }
}

#[cfg(feature = "storage-sd")]
/// `sd …` and `eject` in the SD task (PLAN M8.21).
async fn card_command(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    what: CardCmd,
) {
    let mut line: heapless::String<512> = heapless::String::new();
    card_text(bus, vm, what, &mut line);
    say(&line).await;
}

#[cfg(feature = "storage-sd")]
/// [`card_command`]'s work, written into `line`. A plain function (PLAN M8.12): inside the `async fn` the inlined
/// card calls of every branch added up to a 4.4 KB frame on core 0's stack.
#[inline(never)]
fn card_text(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    what: CardCmd,
    line: &mut heapless::String<512>,
) {
    use pico2plus_synth_firmware::drivers::{sd, sdio};
    let usb = USB_DISK.load(Ordering::Acquire);
    match what {
        CardCmd::Info => {
            let started = if usb { Ok(0) } else { vm.device(|d| d.start()) };
            let _ = write!(line, "sd: ");
            let _ = vm.device(|d| d.describe(line));
            if let Err(e) = started {
                let _ = write!(line, " ({e:?})");
            }
            let _ = write!(
                line,
                "; card detect: {} (changes {}){}{}",
                if sdio::card_in_slot() { "card in" } else { "no card" },
                sd::CARD_GEN.load(Ordering::Relaxed),
                if sd::EJECTED.load(Ordering::Relaxed) {
                    ", ejected"
                } else {
                    ""
                },
                if usb { ", on USB" } else { "" },
            );
            let _ = MSC_STATS.write_to(line);
            let _ = write!(line, "\r\n");
        }
        CardCmd::Speed => {
            if usb || vm.device(|d| d.start()).is_err() || vm.device(|d| d.link()) != sd::Link::SdBus {
                let _ = write!(line, "sd speed: the card is not on the SD bus (see `sd`)\r\n");
            } else {
                // SAFETY: the text region is above LOAD_MAX and below the stream window; only this task uses it,
                // one command at a time (as `ls`).
                let buf = unsafe {
                    core::slice::from_raw_parts_mut(
                        (pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut [u8; 512],
                        TEXT_LEN / 512,
                    )
                };
                // 2 MB from 16 MB in (reads only).
                const LBA: u32 = 32_768;
                const BLOCKS: u32 = 4096;
                let _ = write!(line, "sd speed (2 MB):");
                for (name, per) in [("CMD17 each", 1usize), ("open read", 0), ("CMD18 x32", 32)] {
                    match vm.device(|d| d.speed(LBA, BLOCKS, per, buf)) {
                        Ok(us) => {
                            let kb_s = u64::from(BLOCKS) * 512 * 1_000_000 / 1024 / us.max(1);
                            let _ = write!(line, " {name} {kb_s} KB/s;");
                        }
                        Err(e) => {
                            let _ = write!(line, " {name} failed ({e:?});");
                        }
                    }
                }
                let _ = write!(line, "\r\n");
            }
        }
        CardCmd::WriteTest => {
            if usb {
                let _ = write!(line, "sd writetest: the card is on USB\r\n");
            } else if PSRAM_ID.load(Ordering::Relaxed) == 0 {
                let _ = write!(line, "sd writetest: no PSRAM for its buffer\r\n");
            } else {
                // SAFETY: the text region is above LOAD_MAX and below the stream window; only this task uses it,
                // one command at a time (as `sd speed`); 4 KB of its 16 KB, aligned (the PSRAM's base and TEXT_AT).
                let buf = unsafe { &mut *((pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut [u8; 4096]) };
                match sd::write_test(bus, vm, buf) {
                    Ok((n, crc, w_ms, r_ms, back)) => {
                        let _ = write!(
                            line,
                            "sd writetest /SDTEST.BIN: {n} bytes, crc32 {crc:08x} written in {w_ms} ms, read back {back:08x} \
                             in {r_ms} ms: {}\r\n",
                            if back == crc { "same" } else { "DIFFERENT" },
                        );
                    }
                    Err(sd::SdError::NotFat) => {
                        // No FAT volume: raw writes in the empty gap before the first partition instead.
                        // SAFETY: the text region is above LOAD_MAX and below the stream window; only this task uses
                        // it, one command at a time (as `sd speed`); each block is written before the slice is made.
                        let buf = unsafe {
                            let p = (pico2plus_synth_firmware::psram::BASE + TEXT_AT) as *mut embedded_sdmmc::Block;
                            for i in 0..TEXT_LEN / 512 {
                                p.add(i).write(embedded_sdmmc::Block::new());
                            }
                            core::slice::from_raw_parts_mut(p, TEXT_LEN / 512)
                        };
                        match sd::gap_write_test(bus, vm, buf) {
                            Ok(t) => {
                                let kb_s =
                                    |blocks: u32, us: u64| u64::from(blocks) * 512 * 1_000_000 / 1024 / us.max(1);
                                let _ = write!(
                                    line,
                                    "sd writetest (no FAT: the empty gap before the partition, blocks {}..{}): \
                                     single {} KB/s, run {} KB/s, read back {} KB/s, zeros back {} KB/s; {} wrong, \
                                     {} not zero after: {}\r\n",
                                    t.lba,
                                    t.lba + t.blocks,
                                    kb_s(sd::GAP_SINGLE, t.single_us),
                                    kb_s(t.blocks - sd::GAP_SINGLE, t.run_us),
                                    kb_s(t.blocks, t.read_us),
                                    kb_s(t.blocks, t.restore_us),
                                    t.wrong,
                                    t.not_restored,
                                    if t.wrong == 0 && t.not_restored == 0 {
                                        "pass"
                                    } else {
                                        "FAIL"
                                    },
                                );
                            }
                            Err(e) => {
                                let _ = write!(
                                    line,
                                    "sd writetest: no FAT volume, and no empty gap to test in ({e:?})\r\n"
                                );
                            }
                        }
                    }
                    Err(e) => {
                        let _ = write!(line, "sd writetest: {e:?}\r\n");
                    }
                }
            }
        }
        CardCmd::Spi | CardCmd::Bus(_) if usb => {
            let _ = write!(line, "sd: the card is on USB\r\n");
        }
        CardCmd::Spi | CardCmd::Bus(_) => {
            let r = vm.device(|d| match what {
                CardCmd::Bus(step) => d.retry_sd_bus(step),
                _ => d.use_spi(),
            });
            let _ = write!(line, "sd: ");
            let _ = vm.device(|d| d.describe(line));
            if let Err(e) = r {
                let _ = write!(line, " ({e:?})");
            }
            let _ = write!(line, "\r\n");
        }
        CardCmd::Eject => {
            vm.device(|d| d.drop_card());
            let _ = write!(
                line,
                "sd: safe to remove the card (`eject` again, or a card inserted, takes it back)\r\n"
            );
        }
    }
}

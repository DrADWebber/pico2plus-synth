// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Network audio (PLAN M8.23, NET-1, SPEC §15.8): MP3 streams over HTTP (`play http://…`), internet radio (the
//! `radio` stations of `/synth.json`, their ICY titles shown as the title) and UPnP/DLNA media servers (an SSDP
//! search, the ContentDirectory `Browse`), behind the console's `net` and `radio` and the menu's *Network* source.
//!
//! **Two tasks on core 0.** The Wi-Fi task (`wifi.rs`) owns the ESP32-C6: it searches and browses, and while a stream
//! plays it reads it from TCP into a byte ring in the PSRAM, the HTTP and ICY framing taken off by
//! `synth_core::net::stream`. The SD task owns the MP3 player's window and decoder, as for an MP3 on the card
//! (`play_mp3`): [`play_net`] moves the ring's bytes into the window each block and decodes. The SD task never waits
//! for the network: an empty ring is silence. When the window runs low the player waits for [`RESUME`] bytes
//! (`Rebuffer`), so a slow network gives a gap and a console line. A dropped or silent connection is tried again once
//! (a file from where it stopped, with `Range`), again only after 64 KB more; after that the player plays out what
//! it has and stops, with a console line.
//!
//! **Memory.** Everything big is in the PSRAM at `NET_AT` (68 KB, nothing else uses it; core 1 never reads it): the
//! ring, the parsers, the folder listed last, the servers. SRAM: the ring's counters, the request slot, the URL.

use core::cell::{Cell, RefCell};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
#[cfg(feature = "net-airlift")]
use pico2plus_synth_firmware::drivers::airlift;
/// The AirLift driver's read counters for `net stats`; other network drivers keep none (they read 0).
#[cfg(not(feature = "net-airlift"))]
mod airlift {
    use core::sync::atomic::AtomicU32;
    pub static ASKED: AtomicU32 = AtomicU32::new(0);
    pub static EMPTY: AtomicU32 = AtomicU32::new(0);
    pub static WAIT_US: AtomicU32 = AtomicU32::new(0);
    pub static YIELD_US: AtomicU32 = AtomicU32::new(0);
    pub static XFER_US: AtomicU32 = AtomicU32::new(0);
}
use heapless::String;
use pico2plus_synth_firmware::hal::{Endpoint, Link, Net, NetError, Socket};
use synth_core::config::Station;
use synth_core::net::browse::{
    self, BrowsePipe, Dir, EntryKind, Locations, PageFetch, Place, RADIO, Servers, Trail, display_name,
};
use synth_core::net::didl::{self, Entry, Kind};
use synth_core::net::http::{self, Response, Url, parse_url};
use synth_core::net::stream::{NetStream, Rebuffer, Step, URL_MAX};
use synth_core::net::{ssdp, stations, upnp};
use synth_core::ui::menu::{MAX_ENTRIES, NAME_MAX, NetPage};

use crate::{
    Member, console::OUT, console::Out, generator::stop_generator, layout::MP3_DEC_AT, layout::MP3_PCM_AT,
    layout::NET_AT, layout::NET_LEN, layout::STREAM_AT, layout::STREAM_LEN, ovl, pcm::feed_pcm_from, pcm::report_pcm,
    player::MIDI_PLAYING, player::MP3_DECODER, player::NET_START, player::STOP_FILE, player::claim_overlay,
    player::stop_files, sd::Path, sd::SD_CMD, sd::SdCmd, ui_screen,
};

/// The byte ring between the Wi-Fi task and the player (a power of two): ~0.4 s of a 320 kbps stream on top of the
/// player's 64 KB window.
const RING_LEN: usize = 16 * 1024;
/// TCP reads, requests, a device description.
const RX_LEN: usize = 1536;
/// The stream's TCP reads: as much as one nina-fw read gives (`airlift_cmd::MAX_READ`).
const SRX_LEN: usize = 4096;
const TX_LEN: usize = 1024;
const DESC_LEN: usize = 8 * 1024;
/// Bytes in the player's window before the first sound and after a stall (2 s of a 128 kbps stream; the decoder
/// itself needs 16 KB ahead, `mp3::WINDOW_AHEAD`).
pub const RESUME: usize = 32 * 1024;
/// [`RESUME`] for a WAV, AIFF or FLAC file, several times an MP3's bytes a second: ~1 s of a CD's FLAC.
const RESUME_BIG: usize = 128 * 1024;
/// How long the first audio may take (joining, DNS, connecting, a slow server).
const START_WAIT: Duration = Duration::from_secs(60);
/// A connection with no data for this long is taken as dropped.
const QUIET: Duration = Duration::from_secs(10);
/// A second request on a connection unanswered for this long: a new connection.
const KEPT_QUIET: Duration = Duration::from_millis(2500);
/// How long an SSDP search listens for servers.
const SEARCH: Duration = Duration::from_millis(3000);
/// The UDP port the search is sent from (the answers come back to it).
const SEARCH_PORT: u16 = 50_000;
/// Waits for the next piece of a description or a `Browse` answer, once it has started.
const READ_WAIT: Duration = Duration::from_secs(10);
/// Waits for the first byte of a device description (a server that doesn't answer in this time is left out of the
/// search, but one found before stays listed).
const DESCRIBE_WAIT: Duration = Duration::from_secs(10);
/// Waits for the first byte of a `Browse` answer: a NAS waking its disks, or building a big folder's list, can take
/// half a minute. A `Browse` that fails is asked once more (with this wait again).
const BROWSE_WAIT: Duration = Duration::from_secs(30);
/// After this long without an answer the console and the menu say the server is slow (still waiting).
const SLOW_NOTE: Duration = Duration::from_secs(4);

/// What plays from a server, for the next track: the server's control URL, the folder's object id, the track's place
/// in it (the server's index), the folder's first entry's fingerprint (`PageFetch::head`).
struct Playing {
    on: bool,
    control: String<{ upnp::MAX_URL }>,
    folder: String<{ didl::ID_MAX }>,
    index: u32,
    head: Option<u32>,
}

/// The Wi-Fi task's own (after the ring, at `NET_AT + RING_LEN`).
pub struct Room {
    stream: NetStream,
    pipe: BrowsePipe,
    resp: Response,
    dir: Dir,
    servers: Servers,
    locations: Locations,
    trail: Trail,
    /// The fingerprint of the first entry of the server folder listed last (`PageFetch::head`).
    head: Option<u32>,
    playing: Playing,
    /// The stream's TCP reads (kept while the ring is full), and everything else's.
    srx: [u8; SRX_LEN],
    rx: [u8; RX_LEN],
    tx: [u8; TX_LEN],
    desc: [u8; DESC_LEN],
}

impl Room {
    const fn new() -> Self {
        Room {
            stream: NetStream::new(),
            pipe: BrowsePipe::new(),
            resp: Response::new(),
            dir: Dir::new(),
            servers: Servers::new(),
            locations: Locations::new(),
            trail: Trail::new(),
            head: None,
            playing: Playing {
                on: false,
                control: String::new(),
                folder: String::new(),
                index: 0,
                head: None,
            },
            srx: [0; SRX_LEN],
            rx: [0; RX_LEN],
            tx: [0; TX_LEN],
            desc: [0; DESC_LEN],
        }
    }
}

const ROOM_AT: usize = NET_AT + RING_LEN;
/// After `Room`: the Wi-Fi task's network-audio future ([`InPsram`]).
const FUTURE_AT: usize = (ROOM_AT + core::mem::size_of::<Room>()).next_multiple_of(16);
const FUTURE_LEN: usize = NET_AT + NET_LEN - FUTURE_AT;
const _: () = assert!(RING_LEN.is_power_of_two() && NET_AT.is_multiple_of(16) && ROOM_AT.is_multiple_of(16));
const _: () = assert!(FUTURE_AT + 4096 <= NET_AT + NET_LEN);

/// A new `Room`, in flash: copied into the PSRAM once (built in place it would be ~40 KB on core 0's stack).
static ROOM_INIT: Room = Room::new();

/// The Wi-Fi task, once at its start: its `Room` in the PSRAM, or `None` without the PSRAM (no network audio).
pub fn room() -> Option<&'static mut Room> {
    if !pico2plus_synth_firmware::psram::ready() {
        return None;
    }
    // SAFETY: the region is above LOAD_MAX and below the SoundFont generator's sequencer (`layout`'s consts), its own,
    // 16-byte aligned and big enough (the asserts); only the Wi-Fi task uses it, and calls this once. `Room` is plain
    // data (arrays, integers, heapless strings and vectors; no Drop), so a bitwise copy of a new one is a new one.
    let room = unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + ROOM_AT) as *mut Room;
        core::ptr::copy_nonoverlapping(&raw const ROOM_INIT, p, 1);
        &mut *p
    };
    READY.store(true, Ordering::Release);
    Some(room)
}

/// A future kept at `FUTURE_AT` in the PSRAM rather than in its task's state: the Wi-Fi task's network-audio work
/// ([`serve`], ~2.7 KB of nested futures: searching, browsing, streaming) would otherwise sit in SRAM for good, out of
/// core 0's stack room. One at a time (only the Wi-Fi task makes them, one after the other).
pub struct InPsram<F: Future> {
    at: *mut F,
    done: bool,
}

impl<F: Future> InPsram<F> {
    fn new(f: F) -> Self {
        const { assert!(core::mem::size_of::<F>() <= FUTURE_LEN && core::mem::align_of::<F>() <= 16) };
        let at = (pico2plus_synth_firmware::psram::BASE + FUTURE_AT) as *mut F;
        // SAFETY: the slot is inside the network region (above LOAD_MAX, nobody else's), aligned and big enough (the
        // assert above); only the Wi-Fi task makes these, and the one before was dropped (it isn't `Clone`, and is
        // awaited to its end or dropped before the next is made).
        unsafe { at.write(f) };
        InPsram { at, done: false }
    }
}

impl<F: Future> Future for InPsram<F> {
    type Output = F::Output;

    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut core::task::Context<'_>) -> core::task::Poll<F::Output> {
        let this = self.get_mut();
        // SAFETY: the future was written at `at` by `new` and is never moved from there (pinned in place) until it is
        // dropped there, once, after it is done (or by `Drop`).
        unsafe {
            let r = core::pin::Pin::new_unchecked(&mut *this.at).poll(cx);
            if r.is_ready() {
                core::ptr::drop_in_place(this.at);
                this.done = true;
            }
            r
        }
    }
}

impl<F: Future> Drop for InPsram<F> {
    fn drop(&mut self) {
        if !self.done {
            // SAFETY: still there and not yet dropped (`done` is clear).
            unsafe { core::ptr::drop_in_place(self.at) };
        }
    }
}

/// Runs `f` on the PSRAM's big stack: the parsers, inlined, have frames of several KB (a `Browse` answer's ~4.7 KB),
/// which core 0's own stack can't spare.
#[inline(never)]
fn on_big_stack(f: &mut dyn FnMut()) {
    pico2plus_synth_firmware::big_stack::on_big_stack(f);
}

/// The Wi-Fi task, after each wake-up: [`serve`] with its future in the PSRAM.
pub fn serve_apart<'a, N: Net>(chip: &'a mut N, room: &'a mut Room) -> InPsram<impl Future<Output = ()> + 'a> {
    InPsram::new(serve(chip, room))
}

// ### The ring (the Wi-Fi task writes, the SD task reads; both on core 0's executor)

/// Bytes written and read so far (wrapping).
static HEAD: AtomicU32 = AtomicU32::new(0);
static TAIL: AtomicU32 = AtomicU32::new(0);

fn ring_len() -> usize {
    HEAD.load(Ordering::Acquire).wrapping_sub(TAIL.load(Ordering::Acquire)) as usize
}

fn ring_free() -> usize {
    RING_LEN.saturating_sub(ring_len())
}

/// The Wi-Fi task: `f` gets the free bytes that follow each other in the ring and returns how many it wrote.
fn ring_write<R>(f: impl FnOnce(&mut [u8]) -> (usize, R)) -> R {
    let head = HEAD.load(Ordering::Relaxed);
    let at = head as usize % RING_LEN;
    let n = ring_free().min(RING_LEN - at);
    // SAFETY: the ring is the first RING_LEN bytes of the network region (above LOAD_MAX, nobody else's); these `n`
    // bytes are free (behind TAIL), so the SD task doesn't read them until HEAD has moved past them (Release below),
    // and nothing else writes the ring.
    let free =
        unsafe { core::slice::from_raw_parts_mut((pico2plus_synth_firmware::psram::BASE + NET_AT + at) as *mut u8, n) };
    let (written, r) = f(free);
    HEAD.store(head.wrapping_add(written.min(n) as u32), Ordering::Release);
    r
}

/// The SD task: up to `dst.len()` bytes out of the ring; how many.
fn ring_read(dst: &mut [u8]) -> usize {
    let mut done = 0;
    while done < dst.len() {
        let tail = TAIL.load(Ordering::Relaxed);
        let at = tail as usize % RING_LEN;
        let n = ring_len().min(RING_LEN - at).min(dst.len() - done);
        if n == 0 {
            break;
        }
        // SAFETY: as `ring_write`: these `n` bytes were written before HEAD moved past them (Acquire in `ring_len`),
        // and the Wi-Fi task doesn't write them again until TAIL has moved past them (Release below).
        let src = unsafe {
            core::slice::from_raw_parts((pico2plus_synth_firmware::psram::BASE + NET_AT + at) as *const u8, n)
        };
        if let Some(d) = dst.get_mut(done..done + n) {
            d.copy_from_slice(src);
        }
        TAIL.store(tail.wrapping_add(n as u32), Ordering::Release);
        done += n;
    }
    done
}

// ### The stream's state between the two tasks

/// No stream.
const IDLE: u8 = 0;
/// The SD task wants the stream at `URL` (it reset the ring).
const ASKED: u8 = 1;
/// The Wi-Fi task streams into the ring.
const RUNNING: u8 = 2;
/// The Wi-Fi task stopped writing (the body ended, or it failed: `FAILED`).
const ENDED: u8 = 3;
/// The SD task stopped playing: the Wi-Fi task closes and goes `IDLE`.
const STOPPING: u8 = 4;
static STATE: AtomicU8 = AtomicU8::new(IDLE);
static FAILED: AtomicBool = AtomicBool::new(false);
/// A network stream plays (the menu's status line: *Network*).
pub static PLAYING: AtomicBool = AtomicBool::new(false);
/// The Wi-Fi task has its `Room` (the PSRAM is up).
static READY: AtomicBool = AtomicBool::new(false);
/// Wakes the Wi-Fi task: a request, a stream asked for or stopped, the next track.
pub static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// A server's track ended by itself: play the folder's next one.
static NEXT: AtomicBool = AtomicBool::new(false);
/// What plays is a server's track (`Room::playing` says which): the next one follows it.
pub static SERVER_TRACK: AtomicBool = AtomicBool::new(false);
/// The stream to play and its name.
static URL: Mutex<CriticalSectionRawMutex, RefCell<String<URL_MAX>>> = Mutex::new(RefCell::new(String::new()));
static TITLE: Mutex<CriticalSectionRawMutex, RefCell<String<NAME_MAX>>> = Mutex::new(RefCell::new(String::new()));
/// `/synth.json`'s `radio` list (in the PSRAM, read once at start-up).
static STATIONS: Mutex<CriticalSectionRawMutex, Cell<&'static [Station]>> = Mutex::new(Cell::new(&[]));

/// A request for the Wi-Fi task (the latest wins).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    None,
    /// List a folder, into the menu or onto the console: a server folder's entries `start .. start + count` (a page,
    /// PLAN M8.34); `from_end`: the page ends there, so its last entries are kept if not all fit.
    List {
        menu: bool,
        start: u32,
        count: u32,
        from_end: bool,
    },
    /// Play a track or station by its *Network* path (from the menu or the console).
    Play {
        menu: bool,
    },
    /// Print the stations on the console.
    Stations,
}
static REQUEST: Mutex<CriticalSectionRawMutex, RefCell<(Ask, Path)>> =
    Mutex::new(RefCell::new((Ask::None, String::new())));

fn ask(what: Ask, path: &str) {
    let ok = REQUEST.lock(|r| {
        let mut r = r.borrow_mut();
        r.1.clear();
        r.0 = what;
        r.1.push_str(path).is_ok()
    });
    if ok {
        WAKE.signal(());
    } else {
        REQUEST.lock(|r| r.borrow_mut().0 = Ask::None);
        complain(
            matches!(what, Ask::List { menu: true, .. } | Ask::Play { menu: true }),
            "path too long",
        );
    }
}

fn take_request() -> Option<(Ask, Path)> {
    REQUEST.lock(|r| {
        let mut r = r.borrow_mut();
        let what = core::mem::replace(&mut r.0, Ask::None);
        (what != Ask::None).then(|| (what, r.1.clone()))
    })
}

/// The SD task at start-up: the stations from `/synth.json`.
pub fn set_stations(stations: &'static [Station]) {
    STATIONS.lock(|s| s.set(stations));
}

/// The board's network chip does TLS (`Net::TLS`).
static TLS: AtomicBool = AtomicBool::new(false);

/// The Wi-Fi task at start-up: what its chip can do.
pub fn set_tls(can: bool) {
    TLS.store(can, Ordering::Relaxed);
}

/// The stations of `/synth.json`.
fn own_stations() -> &'static [Station] {
    STATIONS.lock(Cell::get)
}

/// Every station, name and address: those of `/synth.json`, then the built-in ones this board can play.
fn all_stations() -> impl Iterator<Item = (&'static str, &'static str)> {
    stations::all(own_stations(), TLS.load(Ordering::Relaxed))
}

/// The menu's `Action::NetList` (`start` 0, `count` `MAX_ENTRIES`) and `Action::NetPage`.
pub fn menu_list(path: &str, start: u32, count: u32, from_end: bool) {
    if !READY.load(Ordering::Acquire) {
        ui_screen::end_listing();
        ui_screen::menu_error(format_args!("no network audio (no PSRAM)"));
        return;
    }
    ask(
        Ask::List {
            menu: true,
            start,
            count,
            from_end,
        },
        path,
    );
}

/// The menu's `Action::NetPlay`.
pub fn menu_play(path: &str) {
    ask(Ask::Play { menu: true }, path);
}

/// Plays `url` (`http://` only) as `title`: the SD task stops what plays and starts the stream. `false` (with a
/// console line) if it can't.
pub fn play_url(url: &str, title: &str) -> bool {
    start_stream(url, title, false)
}

/// [`play_url`]; `server`: a server's track (`Room::playing`), followed by the folder's next one when it ends.
fn start_stream(url: &str, title: &str, server: bool) -> bool {
    let complain = |msg: core::fmt::Arguments| {
        let _ = write!(Out, "net: {msg}\r\n");
        ui_screen::menu_error(msg);
    };
    if !READY.load(Ordering::Acquire) {
        complain(format_args!("no network audio (no PSRAM)"));
        return false;
    }
    if parse_url(url).is_err() {
        complain(format_args!("not an http:// or https:// address we can fetch"));
        return false;
    }
    let fits = URL.lock(|u| {
        let mut u = u.borrow_mut();
        u.clear();
        u.push_str(url).is_ok()
    });
    if !fits {
        complain(format_args!("address too long"));
        return false;
    }
    let name = display_name(title);
    TITLE.lock(|t| *t.borrow_mut() = name);
    SERVER_TRACK.store(server, Ordering::Relaxed);
    // A file playing (an MP3 from the card holds the SD task) stops first.
    STOP_FILE.store(true, Ordering::Relaxed);
    SD_CMD.signal(SdCmd::Net);
    true
}

/// The stream that played last, from its start: `Room::playing` still says where in its folder a server's track is.
pub fn play_again() {
    if READY.load(Ordering::Acquire) && URL.lock(|u| !u.borrow().is_empty()) {
        STOP_FILE.store(true, Ordering::Relaxed);
        SD_CMD.signal(SdCmd::Net);
    }
}

/// Console `net [ls [path]|play <path>|next]`.
pub fn command(rest: &str) {
    if !READY.load(Ordering::Acquire) {
        let _ = write!(Out, "net: no network audio (no PSRAM)\r\n");
        return;
    }
    let rest = rest.trim();
    let (word, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    match word {
        "" | "ls" => {
            // `net ls <path> @<n>`: the page from the server's entry n.
            let (path, start) = match arg.trim().rsplit_once(" @") {
                Some((p, n)) if n.parse::<u32>().is_ok() => (p.trim(), n.parse().unwrap_or(0)),
                _ => (arg.trim(), 0),
            };
            let what = Ask::List {
                menu: false,
                start,
                count: MAX_ENTRIES as u32,
                from_end: false,
            };
            ask(what, if path.is_empty() { "/" } else { path });
        }
        "play" if !arg.trim().is_empty() => ask(Ask::Play { menu: false }, arg.trim()),
        "stats" => print_stats(),
        "next" => {
            NEXT.store(true, Ordering::Relaxed);
            WAKE.signal(());
        }
        _ => {
            let _ = write!(
                Out,
                "err net [ls [/server/folder [@n]]|play </server/folder/track>|next|stats] (`net` searches for media servers)\r\n"
            );
        }
    }
}

/// Console `radio [n|name]`: the stations (those of `/synth.json` first), or play one.
pub fn radio(rest: &str) {
    let rest = rest.trim();
    if rest.is_empty() {
        ask(Ask::Stations, "");
        return;
    }
    let station = match rest.parse::<usize>() {
        Ok(n) => n.checked_sub(1).and_then(|i| all_stations().nth(i)),
        Err(_) => all_stations().find(|(name, _)| name.eq_ignore_ascii_case(rest)),
    };
    match station {
        Some((name, url)) => {
            let _ = play_url(url, name);
        }
        None => {
            let _ = write!(Out, "err radio [n|name] (1..={})\r\n", all_stations().count());
        }
    }
}

// ### The SD task: playing the stream

/// Waits up to `wait` for the Wi-Fi task to have left the ring alone (`IDLE`).
async fn reader_idle(wait: Duration) -> bool {
    let t0 = Instant::now();
    WAKE.signal(());
    while STATE.load(Ordering::Acquire) != IDLE {
        if t0.elapsed() > wait {
            return false;
        }
        Timer::after_millis(10).await;
    }
    true
}

/// Tells the Wi-Fi task the stream is over (it closes the connection; the SD task doesn't wait).
fn stop_reader() {
    match STATE.swap(STOPPING, Ordering::AcqRel) {
        IDLE | ENDED => STATE.store(IDLE, Ordering::Release),
        _ => WAKE.signal(()),
    }
}

/// The SD task (`SdCmd::Net`): plays the stream `play_url` named through the MP3 player, as `play_mp3` plays a file
/// from the card, until it ends, fails or is stopped (`STOP_FILE`). Then, for a server's track that ended by itself,
/// the next one.
pub async fn play_net() {
    use synth_core::mp3::{Decoder, MAX_SAMPLES_PER_FRAME, Mp3Player};
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let title = TITLE.lock(|t| t.borrow().clone());
    stop_files().await;
    ui_screen::set_file_name(&title);
    if !reader_idle(Duration::from_secs(25)).await {
        let _ = write!(
            Out,
            "net: the Wi-Fi task is still busy with the last stream: try again\r\n"
        );
        return;
    }
    let Some(overlay) = claim_overlay(Member::Mp3).await else {
        return;
    };
    // SAFETY: as `play_mp3` (the same regions, used the same way, one player at a time in this task): the window,
    // decoder and frame buffer are above LOAD_MAX and below the PSRAM ring, apart, aligned and big enough (its
    // asserts); every other file player was stopped (`stop_files`). The decoder is a bitwise copy of a new one, the
    // frame buffer zeroed before it is borrowed.
    let (window, dec, frame) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE;
        let window = core::slice::from_raw_parts_mut((base + STREAM_AT) as *mut u8, STREAM_LEN);
        let dec = (base + MP3_DEC_AT) as *mut Decoder;
        core::ptr::copy_nonoverlapping(&raw const MP3_DECODER, dec, 1);
        let frame = (base + MP3_PCM_AT) as *mut i16;
        core::ptr::write_bytes(frame, 0, MAX_SAMPLES_PER_FRAME);
        (
            window,
            &mut *dec,
            core::slice::from_raw_parts_mut(frame, MAX_SAMPLES_PER_FRAME),
        )
    };
    HEAD.store(0, Ordering::Relaxed);
    TAIL.store(0, Ordering::Relaxed);
    FAILED.store(false, Ordering::Relaxed);
    STOP_FILE.store(false, Ordering::Relaxed);
    STATE.store(ASKED, Ordering::Release);
    WAKE.signal(());
    PLAYING.store(true, Ordering::Relaxed);
    let _ = write!(Out, "net: {title}: connecting\r\n");
    // The window filled to `RESUME` first (or what there is, if the stream ends sooner).
    let t0 = Instant::now();
    let mut filled = 0;
    let mut stopped = false;
    loop {
        filled += ring_read(window.get_mut(filled..).unwrap_or(&mut []));
        if filled >= RESUME || (STATE.load(Ordering::Acquire) == ENDED && ring_len() == 0) {
            break;
        }
        if STOP_FILE.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        if t0.elapsed() > START_WAIT {
            let _ = write!(Out, "net: no audio after {} s: stopping\r\n", START_WAIT.as_secs());
            stopped = true;
            break;
        }
        Timer::after_millis(20).await;
    }
    let head = window.get(..filled).unwrap_or(&[]);
    if !stopped && synth_core::audio::AudioDecoder::knows(head) {
        // That player has its own code to load.
        drop(overlay);
        let natural = play_net_audio(head, &title).await;
        PLAYING.store(false, Ordering::Relaxed);
        if natural {
            NEXT.store(true, Ordering::Relaxed);
            WAKE.signal(());
        }
        return;
    }
    let ended = STATE.load(Ordering::Acquire) == ENDED && ring_len() == 0;
    let player = if stopped || filled == 0 {
        None
    } else {
        Mp3Player::streaming(window, filled, ended, dec, frame)
    };
    let Some(mut player) = player else {
        if !stopped && !FAILED.load(Ordering::Relaxed) {
            let _ = write!(
                Out,
                "net: no audio this player reads in the stream (an Ogg station?)\r\n"
            );
            ui_screen::menu_error(format_args!("can't play this stream (Ogg?)"));
        }
        stop_reader();
        PLAYING.store(false, Ordering::Relaxed);
        return;
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let _ = write!(
        Out,
        "net: playing ({} Hz, {} channel(s), {} kbps) after {} ms\r\n",
        player.rate,
        player.channels,
        player.bitrate,
        t0.elapsed().as_millis()
    );
    let mut rebuffer = Rebuffer::new(RESUME);
    let mut stalls = 0;
    let report = feed_pcm_from(false, NET_START, |l, r| {
        if ring_len() > 0 && player.space() > 0 {
            player.fill(ring_read);
        }
        let input_ended = STATE.load(Ordering::Acquire) == ENDED && ring_len() == 0;
        if input_ended && player.space() > 0 {
            // Marks the window's end: the player plays out what it holds.
            player.fill(|_| 0);
        }
        let buffered = player.buffered();
        if rebuffer.play(buffered, input_ended, player.starved) {
            ovl::mp3_render(&mut player, l, r, synth_core::audio::PLAY_GAIN);
        }
        if rebuffer.stalls != stalls {
            stalls = rebuffer.stalls;
            let _ = write!(
                Out,
                "net: the stream is slow: silence until {} KB are in\r\n",
                RESUME / 1024
            );
        }
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    PLAYING.store(false, Ordering::Relaxed);
    let failed = FAILED.load(Ordering::Relaxed);
    let natural = !report.stopped && !failed;
    stop_reader();
    let _ = write!(
        Out,
        "net: {} frames, {} skipped, ran dry {} times, {} KB moved in the window\r\n",
        player.frames,
        player.skipped,
        rebuffer.stalls,
        player.moved / 1024
    );
    report_pcm("net", report);
    if natural {
        NEXT.store(true, Ordering::Relaxed);
        WAKE.signal(());
    }
}

/// [`play_net`] for a file `synth_core::audio` decodes (`head`: what has come of it so far): the same, through the bigger window
/// of `audio_player`. `true`: it ended by itself.
async fn play_net_audio(head: &[u8], title: &str) -> bool {
    let Some(_overlay) = claim_overlay(Member::Aac).await else {
        stop_reader();
        return false;
    };
    crate::audio_player::make_room().await;
    // SAFETY: the PSRAM is up (`READY`), every other file player was stopped (`play_net`), no font reaches in (just
    // seen to), and this is the SD task. `head` is in the stream window, apart from both.
    let (window, space) = unsafe { crate::audio_player::room() };
    let Some(to) = window.get_mut(..head.len()) else {
        stop_reader();
        return false;
    };
    to.copy_from_slice(head);
    let mut filled = head.len();
    // An MP4 file's index is read before anything is heard: as much of it as the window holds.
    if let Some((_, end)) = synth_core::codec::mp4::locate(head) {
        let end = usize::try_from(end).unwrap_or(usize::MAX).min(window.len());
        let t0 = Instant::now();
        while filled < end && t0.elapsed() < START_WAIT && !STOP_FILE.load(Ordering::Relaxed) {
            let n = ring_read(window.get_mut(filled..).unwrap_or(&mut []));
            filled += n;
            if n == 0 {
                if STATE.load(Ordering::Acquire) == ENDED && ring_len() == 0 {
                    break;
                }
                Timer::after_millis(5).await;
            }
        }
    }
    let Some((dec, start)) = crate::audio_player::open(window.get(..filled).unwrap_or(&[]), space, title) else {
        stop_reader();
        return false;
    };
    let resume = if dec.is_small() { RESUME } else { RESUME_BIG };
    let most = crate::audio_player::ahead(&dec);
    let mut player = synth_core::ogg::OggPlayer::new(window, start, filled, false, dec).ahead(most);
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let mut rebuffer = Rebuffer::new(resume);
    let mut stalls = 0;
    let report = feed_pcm_from(false, NET_START, |l, r| {
        // The window is filled only while there is sound enough ahead (or little in the window): the Wi-Fi task reads
        // flat out until it is full (256 KB), and took so much of core 0 that the first seconds had gaps.
        let calm = crate::pcm::big_ahead() >= NET_START * 3 / 4 || player.buffered() < resume;
        if calm && ring_len() > 0 && player.space() > 0 {
            player.fill(ring_read);
        }
        let input_ended = STATE.load(Ordering::Acquire) == ENDED && ring_len() == 0;
        if input_ended && player.space() > 0 {
            // Marks the window's end: the player plays out what it holds.
            player.fill(|_| 0);
        }
        if rebuffer.play(player.buffered(), input_ended, player.starved) {
            player.render(l, r, synth_core::audio::PLAY_GAIN);
        }
        if rebuffer.stalls != stalls {
            stalls = rebuffer.stalls;
            let _ = write!(
                Out,
                "net: the stream is slow: silence until {} KB are in\r\n",
                resume / 1024
            );
        }
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    stop_reader();
    crate::audio_player::report(&player);
    let natural = !report.stopped && !FAILED.load(Ordering::Relaxed);
    report_pcm("net", report);
    natural
}

// ### The Wi-Fi task

/// The Wi-Fi task, after each wake-up: the requests waiting, the next track, a stream asked for.
async fn serve(chip: &mut impl Net, room: &mut Room) {
    loop {
        if let Some((what, path)) = take_request() {
            handle(chip, room, what, &path).await;
        } else if NEXT.swap(false, Ordering::Relaxed) {
            next(chip, room).await;
        } else if STATE.load(Ordering::Acquire) == ASKED {
            stream(chip, room).await;
        } else {
            if STATE.load(Ordering::Acquire) == STOPPING {
                STATE.store(IDLE, Ordering::Release);
            }
            return;
        }
    }
}

/// While a stream plays: a request, the next track or a console `wifi` command, between two reads.
async fn side(chip: &mut impl Net, room: &mut Room) {
    if let Some((what, path)) = take_request() {
        handle(chip, room, what, &path).await;
    }
    if NEXT.swap(false, Ordering::Relaxed) {
        next(chip, room).await;
    }
    crate::wifi::poll_command(chip).await;
}

async fn handle(chip: &mut impl Net, room: &mut Room, what: Ask, path: &str) {
    match what {
        Ask::List {
            menu,
            start,
            count,
            from_end,
        } => list(chip, room, path, menu, (start, count, from_end)).await,
        Ask::Play { menu } => play_path(room, path, menu),
        Ask::Stations => print_stations().await,
        Ask::None => {}
    }
}

/// A failure, on the console and (`menu`) on the menu's status line.
fn complain(menu: bool, msg: &str) {
    let _ = write!(Out, "net: {msg}\r\n");
    if menu {
        ui_screen::end_listing();
        ui_screen::menu_error(format_args!("{msg}"));
    }
}

/// Plays the track or station at `path` (a *Network* path: `/Internet radio/<station>`, `/<server>/…/<track>`).
fn play_path(room: &mut Room, path: &str, menu: bool) {
    if path.split('/').find(|p| !p.is_empty()) == Some(RADIO) {
        let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        match stations::by_menu_name(own_stations(), TLS.load(Ordering::Relaxed), name) {
            Some((name, url)) => {
                room.playing.on = false;
                let _ = play_url(url, name);
            }
            None => complain(menu, "no such station"),
        }
        return;
    }
    let Room {
        trail,
        servers,
        dir,
        playing,
        head,
        ..
    } = room;
    match trail.track(path, servers, dir) {
        Ok(e) => {
            let control = match trail.place() {
                Place::Folder { server } => servers.get(server).map(|s| s.control.as_str()),
                _ => None,
            };
            playing.on = false;
            if let Some(c) = control {
                playing.control.clear();
                playing.folder.clear();
                playing.on = playing.control.push_str(c).is_ok() && playing.folder.push_str(trail.id()).is_ok();
                playing.index = e.index;
                playing.head = *head;
            }
            let _ = start_stream(e.target, e.name, playing.on);
        }
        Err(e) => complain(menu, e.name()),
    }
}

/// Lists the *Network* folder `path`: into the menu (`menu`) or onto the console. A server folder: its page of the
/// server's entries `start .. start + count` (`from_end`: the last of them that fit, `browse::Dir::set_keep_last`).
async fn list(chip: &mut impl Net, room: &mut Room, path: &str, menu: bool, window: (u32, u32, bool)) {
    // Each folder on the way that isn't listed yet is listed first (its first page), so a path is found from
    // anywhere (before, only from the folder listed last or its parent).
    let mut lists = 0;
    let place = loop {
        match room.trail.enter(path, &room.servers, &room.dir) {
            Ok(browse::Step::Here(p)) => break p,
            Ok(browse::Step::ListFirst(Place::Folder { server })) if lists <= browse::DEPTH_MAX => {
                lists += 1;
                room.dir.clear();
                let listed = browse_folder(chip, room, server, menu, (0, MAX_ENTRIES as u32, false)).await;
                room.trail.set_listed(listed.is_ok());
                if let Err(e) = listed {
                    complain(menu, e);
                    return;
                }
            }
            Ok(browse::Step::ListFirst(_)) => {
                complain(menu, browse::PathError::TooDeep.name());
                return;
            }
            Err(browse::PathError::NotFound) => {
                // Which name isn't in which folder, and whether only its first page was looked through.
                let mut msg: String<200> = String::new();
                let _ = room.trail.write_not_found(path, &room.dir, &mut msg);
                complain(menu, &msg);
                return;
            }
            Err(e) => {
                complain(menu, e.name());
                return;
            }
        }
    };
    room.dir.clear();
    let mut page = NetPage::default();
    let listed = match place {
        Place::Root => {
            // The radio folder is listed even when no server is found (or the network can't be reached).
            if let Err(e) = discover(chip, room).await {
                let _ = write!(Out, "net: no media servers: {e}\r\n");
            }
            // (Without a network and stations of one's own the list stays empty: the menu then says how to join one.)
            if !own_stations().is_empty() || chip.link().await == Ok(Link::Up) {
                room.dir.push(RADIO, EntryKind::Folder, "", 0);
            }
            for i in 0..room.servers.len() {
                if let Some(s) = room.servers.get(i) {
                    room.dir.push(&s.name, EntryKind::Folder, "", i as u32);
                }
            }
            Ok(())
        }
        Place::Radio => {
            for (i, (name, url)) in all_stations().enumerate() {
                room.dir.push(name, EntryKind::Track, url, i as u32);
            }
            Ok(())
        }
        Place::Folder { server } => browse_folder(chip, room, server, menu, window).await.map(|p| page = p),
    };
    if !matches!(place, Place::Folder { .. }) {
        // The top and the radio folder: one page, what the menu doesn't show is left out.
        page.hidden = room.dir.more();
    }
    if let Err(e) = listed {
        room.trail.set_listed(false);
        complain(menu, e);
        return;
    }
    room.trail.set_listed(true);
    let dir = &room.dir;
    if menu {
        ui_screen::net_listing(path, page, |add| {
            for e in (0..dir.len()).filter_map(|i| dir.get(i)) {
                add(e.name, e.kind == EntryKind::Folder, e.kind != EntryKind::Other);
            }
        });
    } else {
        // `say` waits for room in the console's 1 KB buffer (a page of 128 names is several KB; `write!(Out, …)`
        // dropped what didn't fit: PLAN M8.34). `net ls` is typed there, so someone is reading.
        for e in (0..dir.len()).filter_map(|i| dir.get(i)) {
            say("  ").await;
            say(e.name).await;
            say(match e.kind {
                EntryKind::Folder => "/\r\n",
                EntryKind::Track => "\r\n",
                EntryKind::Other => "  (can't be played)\r\n",
            })
            .await;
        }
        let mut line: String<96> = String::new();
        let _ = write!(line, ": {} entries", dir.len());
        if page.first > 0 || page.more {
            let _ = write!(line, " from @{}", page.first);
        }
        if page.total > 0 {
            let _ = write!(line, " of {}", page.total);
        }
        say("net: ").await;
        say(path).await;
        say(&line).await;
        if page.more {
            line.clear();
            let _ = write!(line, " @{})", page.first.saturating_add(dir.len() as u32));
            say(" (more: net ls ").await;
            say(path).await;
            say(&line).await;
        } else if page.hidden {
            say(" (more not shown)").await;
        }
        say("\r\n").await;
    }
}

/// Console `radio`: the stations, numbered (more than the console's buffer holds, so it waits for room).
async fn print_stations() {
    let mut n: String<16> = String::new();
    for (i, (name, url)) in all_stations().enumerate() {
        n.clear();
        let _ = write!(n, "radio: {} ", i + 1);
        for part in [n.as_str(), name, " (", url, ")\r\n"] {
            say(part).await;
        }
    }
    say("radio: `radio <n>` plays one; the menu: Source Network, ").await;
    say(RADIO).await;
    say("\r\n").await;
}

/// Text to the console, waiting for room (`console::say` is the card builds' only).
async fn say(text: &str) {
    OUT.write_all(text.as_bytes()).await;
}

/// A new request (the menu moved on, or a console command) is waiting: a slow answer is given up for it.
fn request_waiting() -> bool {
    REQUEST.lock(|r| r.borrow().0 != Ask::None)
}

/// One TCP read of a description or a `Browse` answer: up to `first` for its first byte (`started` false), then up
/// to [`READ_WAIT`]. Waits in 1 s steps, giving up for a newer request; after [`SLOW_NOTE`] says once that `who` is
/// slow (`menu`: on the menu's status line too).
async fn read_answer(
    chip: &mut impl Net,
    s: Socket,
    buf: &mut [u8],
    started: bool,
    first: Duration,
    who: &str,
    menu: bool,
) -> Result<usize, NetError> {
    let limit = if started { READ_WAIT } else { first };
    let t0 = Instant::now();
    let mut noted = started;
    loop {
        match chip.tcp_read(s, buf, Duration::from_secs(1)).await {
            Err(NetError::Timeout) => {}
            other => return other,
        }
        if t0.elapsed() >= limit || request_waiting() {
            return Err(NetError::Timeout);
        }
        if !noted && t0.elapsed() >= SLOW_NOTE {
            noted = true;
            let _ = write!(
                Out,
                "net: waiting for {who} (up to {} s: waking its disks?)\r\n",
                limit.as_secs()
            );
            if menu {
                ui_screen::menu_error(format_args!("waiting for {who}..."));
            }
        }
    }
}

/// Resolves a URL's host and connects.
async fn connect(chip: &mut impl Net, url: &Url<'_>) -> Result<Socket, NetError> {
    if url.tls {
        return chip.tls_connect(url.host.as_bytes(), url.port).await;
    }
    let ip = chip.resolve(url.host.as_bytes()).await?;
    chip.tcp_connect(Endpoint { ip, port: url.port }).await
}

/// Sends all of `data`.
async fn send_all(chip: &mut impl Net, s: Socket, mut data: &[u8]) -> Result<(), NetError> {
    while !data.is_empty() {
        let n = chip.tcp_write(s, data).await?;
        data = data.get(n.max(1)..).unwrap_or(&[]);
    }
    Ok(())
}

/// Searches for media servers (SSDP, ~3 s) and reads each one's description into `room.servers`.
async fn discover(chip: &mut impl Net, room: &mut Room) -> Result<(), &'static str> {
    if !crate::wifi::ensure_joined(chip).await {
        return Err("not joined to a network");
    }
    // Servers found before stay listed (in their places) when they don't answer this time: a NAS asleep or busy
    // answers the search late or not at all. A new one is added; one answering again is kept once.
    room.locations.clear();
    let sock = chip.udp_open(SEARCH_PORT, None).await.map_err(NetError::name)?;
    let n = ssdp::write_msearch(&mut room.tx, ssdp::MEDIA_SERVER, 2).unwrap_or(0);
    let to = Endpoint {
        ip: ssdp::SSDP_ADDR,
        port: ssdp::SSDP_PORT,
    };
    let t0 = Instant::now();
    let mut sent = 0u64;
    while t0.elapsed() < SEARCH {
        // Twice, 0.5 s apart (UDP may be lost).
        if sent < 2 && t0.elapsed() >= Duration::from_millis(500 * sent) {
            let _ = chip.udp_send(sock, to, room.tx.get(..n).unwrap_or(&[])).await;
            sent += 1;
        }
        match chip.udp_recv(sock, &mut room.rx, Duration::from_millis(200)).await {
            Ok(Some((len, _))) => {
                let Room { rx, locations, .. } = &mut *room;
                on_big_stack(&mut || {
                    if let Ok(r) = ssdp::parse_reply(rx.get(..len).unwrap_or(&[])) {
                        locations.add(&r.location);
                    }
                });
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }
    let _ = chip.udp_close(sock).await;
    for i in 0..room.locations.len() {
        let mut loc: String<{ ssdp::MAX_FIELD }> = String::new();
        let _ = loc.push_str(room.locations.iter().nth(i).unwrap_or(""));
        if let Err(e) = describe(chip, room, &loc).await {
            let _ = write!(Out, "net: {loc}: {e}\r\n");
        }
    }
    let _ = write!(
        Out,
        "net: {} media server(s) ({} answered the search)\r\n",
        room.servers.len(),
        room.locations.len()
    );
    Ok(())
}

/// Reads the device description at `location` and adds its server (name, ContentDirectory control URL).
async fn describe(chip: &mut impl Net, room: &mut Room, location: &str) -> Result<(), &'static str> {
    let url = parse_url(location).map_err(|_| "not an http:// location")?;
    let n = http::write_get(&mut room.tx, &url, false).ok_or("location too long")?;
    let s = connect(chip, &url).await.map_err(NetError::name)?;
    let read = read_description(chip, room, s, n).await;
    let _ = chip.tcp_close(s).await;
    let len = read?;
    if room.resp.head().map(|h| h.status) != Some(200) {
        return Err("the server refused its description");
    }
    let Room { desc, servers, .. } = &mut *room;
    let mut found = false;
    on_big_stack(&mut || {
        if let Ok(dev) = upnp::parse_description(desc.get(..len).unwrap_or(&[]), location) {
            servers.add(&dev.name, &dev.control_url);
            found = true;
        }
    });
    if found {
        Ok(())
    } else {
        Err("no ContentDirectory in its description")
    }
}

/// Sends the request in `room.tx[..n]` and reads the answer's body into `room.desc`: its length.
async fn read_description(chip: &mut impl Net, room: &mut Room, s: Socket, n: usize) -> Result<usize, &'static str> {
    send_all(chip, s, room.tx.get(..n).unwrap_or(&[]))
        .await
        .map_err(NetError::name)?;
    room.resp = Response::new();
    let mut len = 0;
    let mut started = false;
    loop {
        let got = match read_answer(chip, s, &mut room.rx, started, DESCRIBE_WAIT, "a server", false).await {
            Ok(k) => k,
            Err(NetError::Closed) => break,
            Err(e) => return Err(e.name()),
        };
        started = true;
        let Room { resp, rx, desc, .. } = &mut *room;
        let mut input = rx.get(..got).unwrap_or(&[]);
        while !input.is_empty() && !resp.is_done() {
            let p = resp
                .feed(input, desc.get_mut(len..).unwrap_or(&mut []))
                .map_err(|_| "garbled answer")?;
            len += p.written;
            input = input.get(p.consumed..).unwrap_or(&[]);
            if p.consumed == 0 {
                return Err("description too long");
            }
        }
        if resp.is_done() {
            break;
        }
    }
    Ok(len)
}

/// Where `browse_page` puts the entries the page keeps.
enum Sink<'a> {
    /// Into the folder listed (`room.dir`).
    Dir,
    /// The first MP3 (URL, title, index).
    FirstTrack(&'a mut Option<(String<{ didl::URL_MAX }>, String<{ didl::TITLE_MAX }>, u32)>),
}

/// The server a `Browse` asks, for the console and the menu's "waiting for …".
struct Asking<'a> {
    control: &'a str,
    name: &'a str,
    menu: bool,
}

/// One `Browse` of the folder `id`, the request `fetch` asks for (`PageFetch::ask`): the entries the page keeps go
/// to `sink`. One that fails (no answer in [`BROWSE_WAIT`], a dropped connection) is asked once more, unless a newer
/// request is waiting; the entries of the failed try are cleared first.
async fn browse_page(
    chip: &mut impl Net,
    room: &mut Room,
    at: &Asking<'_>,
    id: &str,
    fetch: &mut PageFetch,
    (start, count): (u32, u32),
    mut sink: Sink<'_>,
) -> Result<upnp::BrowseCounts, &'static str> {
    let first = browse_once(chip, room, at, id, fetch, (start, count), &mut sink).await;
    let Err(e) = first else {
        return first;
    };
    if request_waiting() {
        return Err(e);
    }
    let _ = write!(Out, "net: {}: {e}: asking once more\r\n", at.name);
    match &mut sink {
        Sink::Dir => room.dir.drop_from(start),
        Sink::FirstTrack(found) => **found = None,
    }
    fetch.retry();
    browse_once(chip, room, at, id, fetch, (start, count), &mut sink).await
}

async fn browse_once(
    chip: &mut impl Net,
    room: &mut Room,
    at: &Asking<'_>,
    id: &str,
    fetch: &mut PageFetch,
    (start, count): (u32, u32),
    sink: &mut Sink<'_>,
) -> Result<upnp::BrowseCounts, &'static str> {
    let url = parse_url(at.control).map_err(|_| "the server's control URL isn't http://")?;
    let n = upnp::write_browse(&mut room.tx, &url, id, start, count).ok_or("folder id too long")?;
    let s = connect(chip, &url).await.map_err(NetError::name)?;
    let read = read_browse(chip, room, s, n, fetch, sink, at).await;
    let _ = chip.tcp_close(s).await;
    report_trouble(&room.pipe, at.name);
    read?;
    room.pipe.finish().map_err(browse::BrowseError::name)
}

/// For an answer with entries that couldn't be read (each listed as `browse::UNREADABLE`) or that failed: how many,
/// and the listing's text just before the first fault, so the board shows what the parser refused (PLAN M8.34).
/// The console only (library names show here; never written to a log); dropped when its buffer is full.
fn report_trouble(pipe: &BrowsePipe, who: &str) {
    let text = pipe.trouble();
    if text.is_empty() {
        return;
    }
    let _ = write!(
        Out,
        "net: {who}: {} unreadable entries; the listing before the first fault ({} bytes): ",
        pipe.skipped(),
        text.len()
    );
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            let _ = Out.write_char(if c.is_control() { '.' } else { c });
        }
        for _ in chunk.invalid() {
            let _ = Out.write_char('?');
        }
    }
    let _ = write!(Out, "\r\n");
}

async fn read_browse(
    chip: &mut impl Net,
    room: &mut Room,
    s: Socket,
    n: usize,
    fetch: &mut PageFetch,
    sink: &mut Sink<'_>,
    at: &Asking<'_>,
) -> Result<(), &'static str> {
    send_all(chip, s, room.tx.get(..n).unwrap_or(&[]))
        .await
        .map_err(NetError::name)?;
    room.pipe.reset();
    let mut started = false;
    loop {
        let got = match read_answer(chip, s, &mut room.rx, started, BROWSE_WAIT, at.name, at.menu).await {
            Ok(k) => k,
            Err(NetError::Closed) => return Ok(()),
            Err(NetError::Timeout) if !started => return Err("no answer: the server is asleep or busy"),
            Err(e) => return Err(e.name()),
        };
        started = true;
        let Room { pipe, rx, dir, .. } = &mut *room;
        let mut on_entry = |e: &Entry| {
            let Some(index) = fetch.entry(e) else {
                return;
            };
            match sink {
                Sink::Dir => {
                    dir.push_didl(e, index);
                }
                Sink::FirstTrack(found) => {
                    if found.is_none() && e.kind == Kind::Item && e.playable {
                        **found = Some((e.url.clone(), e.title.clone(), index));
                    }
                }
            }
        };
        let input = rx.get(..got).unwrap_or(&[]);
        let mut fed = Ok(());
        on_big_stack(&mut || fed = pipe.feed(input, &mut on_entry));
        fed.map_err(browse::BrowseError::name)?;
        if pipe.is_done() {
            return Ok(());
        }
    }
}

/// Lists server `server`'s folder the trail is at into `room.dir`: the page of its entries `start .. start + count`
/// in the server's order (`PageFetch`, PLAN M8.34; `from_end`: the last of them that fit), and what the menu says
/// of it (its `first`: where the entries kept start).
async fn browse_folder(
    chip: &mut impl Net,
    room: &mut Room,
    server: usize,
    menu: bool,
    (start, count, from_end): (u32, u32, bool),
) -> Result<NetPage, &'static str> {
    if !crate::wifi::ensure_joined(chip).await {
        return Err("not joined to a network");
    }
    let mut control: String<{ upnp::MAX_URL }> = String::new();
    let mut name: String<NAME_MAX> = String::new();
    let mut id: String<{ didl::ID_MAX }> = String::new();
    if let Some(s) = room.servers.get(server) {
        let _ = control.push_str(&s.control);
        let _ = name.push_str(&s.name);
    }
    let _ = id.push_str(room.trail.id());
    let at = Asking {
        control: &control,
        name: &name,
        menu,
    };
    room.dir.set_keep_last(from_end);
    let mut fetch = PageFetch::new(&id, room.head, start, count);
    while let Some(window) = fetch.ask(room.dir.more()) {
        let c = browse_page(chip, room, &at, &id, &mut fetch, window, Sink::Dir).await?;
        fetch.answered(c);
    }
    room.head = fetch.head();
    Ok(fetch.page(&room.dir))
}

/// The track after the one that ended, in the same folder of the same server: the first MP3 after its index in the
/// server's order, whatever page the menu shows (asked for by index, `browse::NEXT_WINDOWS` pages at most).
async fn next(chip: &mut impl Net, room: &mut Room) {
    if !room.playing.on || !SERVER_TRACK.load(Ordering::Relaxed) {
        return;
    }
    let control = room.playing.control.clone();
    let folder = room.playing.folder.clone();
    let at = Asking {
        control: &control,
        name: "the server",
        menu: false,
    };
    let mut first = room.playing.index.saturating_add(1);
    'windows: for _ in 0..browse::NEXT_WINDOWS {
        let mut fetch = PageFetch::new(&folder, room.playing.head, first, MAX_ENTRIES as u32);
        while let Some(window) = fetch.ask(false) {
            let mut found = None;
            match browse_page(
                chip,
                room,
                &at,
                &folder,
                &mut fetch,
                window,
                Sink::FirstTrack(&mut found),
            )
            .await
            {
                Ok(c) => {
                    if let Some((url, title, index)) = found {
                        room.playing.index = index;
                        let _ = start_stream(&url, &title, true);
                        return;
                    }
                    fetch.answered(c);
                }
                Err(e) => {
                    let _ = write!(Out, "net: the next track: {e}\r\n");
                    break 'windows;
                }
            }
        }
        if fetch.ended() {
            break;
        }
        first = first.saturating_add(MAX_ENTRIES as u32);
    }
    let _ = write!(Out, "net: the end of the folder\r\n");
    room.playing.on = false;
}

/// What a stream came to.
enum Outcome {
    /// The whole body came (a file).
    Done,
    /// The SD task stopped it.
    Stopped,
    Failed(&'static str),
}

/// The Wi-Fi task: streams `URL` into the ring until it ends, fails or the SD task stops it.
async fn stream(chip: &mut impl Net, room: &mut Room) {
    if STATE
        .compare_exchange(ASKED, RUNNING, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let url = URL.lock(|u| u.borrow().clone());
    let outcome = run_stream(chip, room, &url).await;
    match outcome {
        Outcome::Done => {
            let _ = write!(
                Out,
                "net: the whole stream has come ({} KB)\r\n",
                room.stream.audio_bytes() / 1024
            );
        }
        Outcome::Stopped => {}
        Outcome::Failed(why) => {
            FAILED.store(true, Ordering::Relaxed);
            let _ = write!(Out, "net: {why}: the stream stops\r\n");
            crate::morse_led::error(synth_core::ui::announce::ErrorWord::Wifi);
            ui_screen::menu_error(format_args!("network: {why}"));
        }
    }
    // ENDED for the SD task to play out what is left; if it stopped meanwhile, nobody waits for that.
    if STATE
        .compare_exchange(RUNNING, ENDED, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        STATE.store(IDLE, Ordering::Release);
    }
}

fn stopping() -> bool {
    STATE.load(Ordering::Acquire) != RUNNING
}

/// A new ICY title: shown as what plays, and on the console.
fn new_title(title: &str) {
    let name = display_name(title);
    ui_screen::set_file_name(&name);
    let _ = write!(Out, "radio: {title}\r\n");
}

/// The stream's reading over the last [`STATS_EVERY`] (console `net stats`).
#[derive(Clone, Copy, Default)]
struct ReadStats {
    /// How long the window was (ms; 0: no figures yet).
    ms: u32,
    /// TCP bytes read, reads that brought some, reads that timed out.
    bytes: u32,
    reads: u32,
    timeouts: u32,
    /// Time inside `tcp_read`, waiting for room in the ring, and in everything else (µs).
    read_us: u32,
    full_us: u32,
    /// The driver's `Available` questions, and those that found nothing.
    asked: u32,
    empty: u32,
    wait_us: u32,
    yield_us: u32,
    xfer_us: u32,
}

const STATS_EVERY: Duration = Duration::from_secs(10);
static STATS: Mutex<CriticalSectionRawMutex, Cell<ReadStats>> = Mutex::new(Cell::new(ReadStats {
    ms: 0,
    bytes: 0,
    reads: 0,
    timeouts: 0,
    read_us: 0,
    full_us: 0,
    asked: 0,
    empty: 0,
    wait_us: 0,
    yield_us: 0,
    xfer_us: 0,
}));

/// The stream's figures being counted (the Wi-Fi task).
struct Counting {
    t0: Instant,
    now: ReadStats,
    asked0: u32,
    empty0: u32,
    wait0: u32,
    yield0: u32,
    xfer0: u32,
}

impl Counting {
    fn new() -> Self {
        Counting {
            t0: Instant::now(),
            now: ReadStats::default(),
            asked0: airlift::ASKED.load(Ordering::Relaxed),
            empty0: airlift::EMPTY.load(Ordering::Relaxed),
            wait0: airlift::WAIT_US.load(Ordering::Relaxed),
            yield0: airlift::YIELD_US.load(Ordering::Relaxed),
            xfer0: airlift::XFER_US.load(Ordering::Relaxed),
        }
    }

    /// Publishes the window once it is [`STATS_EVERY`] long, and starts the next.
    fn tick(&mut self) {
        let ms = self.t0.elapsed().as_millis();
        if ms < STATS_EVERY.as_millis() {
            return;
        }
        let asked = airlift::ASKED.load(Ordering::Relaxed);
        let empty = airlift::EMPTY.load(Ordering::Relaxed);
        let mut w = self.now;
        w.ms = ms as u32;
        w.asked = asked.wrapping_sub(self.asked0);
        w.empty = empty.wrapping_sub(self.empty0);
        w.wait_us = airlift::WAIT_US.load(Ordering::Relaxed).wrapping_sub(self.wait0);
        w.yield_us = airlift::YIELD_US.load(Ordering::Relaxed).wrapping_sub(self.yield0);
        w.xfer_us = airlift::XFER_US.load(Ordering::Relaxed).wrapping_sub(self.xfer0);
        STATS.lock(|c| c.set(w));
        *self = Counting::new();
    }
}

fn us_since(t: Instant) -> u32 {
    t.elapsed().as_micros() as u32
}

/// Console `net stats`: the stream's reading over the last 10 s.
fn print_stats() {
    let w = STATS.lock(Cell::get);
    if w.ms == 0 {
        let _ = write!(Out, "net: no stream figures yet (10 s after a stream starts)\r\n");
        return;
    }
    let ms = w.ms.max(1);
    let rest = (ms * 1000).saturating_sub(w.read_us + w.full_us);
    let _ = write!(
        Out,
        "net: {} B/s; {} reads/s, {} B per read, {} us per read ({} timed out); {} of {} asks empty; time: reading {}%, ring full {}%, other {}%\r\n",
        u64::from(w.bytes) * 1000 / u64::from(ms),
        u64::from(w.reads) * 1000 / u64::from(ms),
        w.bytes / w.reads.max(1),
        w.read_us / (w.reads + w.timeouts).max(1),
        w.timeouts,
        w.empty,
        w.asked,
        w.read_us / (ms * 10),
        w.full_us / (ms * 10),
        rest / (ms * 10),
    );
    let _ = write!(
        Out,
        "net: driver: busy waits {} ms, yields {} ms, SPI reads {} ms (of {} ms)\r\n",
        w.wait_us / 1000,
        w.yield_us / 1000,
        w.xfer_us / 1000,
        ms
    );
}

/// Waits before an HLS stream's next request; a stop ends it.
async fn pause(ms: u32) {
    let t0 = Instant::now();
    while !stopping() && t0.elapsed() < Duration::from_millis(u64::from(ms)) {
        Timer::after_millis(50).await;
    }
}

async fn run_stream(chip: &mut impl Net, room: &mut Room, url: &str) -> Outcome {
    if let Err(e) = room.stream.start(url, true) {
        return Outcome::Failed(e.name());
    }
    // An HLS stream's pieces come over one connection, as long as the server keeps it. (Over TLS the Wi-Fi chip
    // sometimes never hands over the answer to a second request: `KEPT_QUIET`, then a connection for each.)
    let mut open: Option<Socket> = None;
    let mut keep = true;
    'connection: loop {
        if stopping() {
            if let Some(s) = open.take() {
                let _ = chip.tcp_close(s).await;
            }
            return Outcome::Stopped;
        }
        // After a drop the network itself may have gone: join again (one status question while it is still joined).
        if open.is_none() && !crate::wifi::ensure_joined(chip).await {
            return Outcome::Failed("not joined to a network");
        }
        let kept = open.is_some();
        let connected = match open.take() {
            Some(s) => Ok(s),
            None => connect(chip, &room.stream.url()).await,
        };
        let s = match connected {
            Ok(s) => s,
            Err(e) => {
                if !matches!(e, NetError::NotJoined | NetError::NoTls) && room.stream.reconnect() {
                    let _ = write!(Out, "net: connecting failed ({}): once more\r\n", e.name());
                    Timer::after_secs(1).await;
                    continue 'connection;
                }
                return Outcome::Failed(e.name());
            }
        };
        let Some(n) = room.stream.request(&mut room.tx) else {
            let _ = chip.tcp_close(s).await;
            return Outcome::Failed("address too long");
        };
        let lost = if let Err(e) = send_all(chip, s, room.tx.get(..n).unwrap_or(&[])).await {
            if kept {
                let _ = chip.tcp_close(s).await;
                continue 'connection;
            }
            e.name()
        } else {
            let (mut at, mut end) = (0, 0);
            let mut heard = Instant::now();
            let mut answered = false;
            let mut count = Counting::new();
            loop {
                count.tick();
                if stopping() {
                    let _ = chip.tcp_close(s).await;
                    return Outcome::Stopped;
                }
                side(chip, room).await;
                if at == end {
                    if ring_free() < RX_LEN {
                        // The player is behind: TCP holds the rest meanwhile.
                        let t = Instant::now();
                        Timer::after_millis(10).await;
                        count.now.full_us += us_since(t);
                        continue;
                    }
                    let t = Instant::now();
                    // No more than the ring takes now, so what was read goes on at once.
                    let into = room.srx.get_mut(..ring_free().min(SRX_LEN)).unwrap_or(&mut []);
                    let got = chip.tcp_read(s, into, Duration::from_millis(200)).await;
                    count.now.read_us += us_since(t);
                    match got {
                        Ok(k) => {
                            (at, end) = (0, k);
                            heard = Instant::now();
                            answered = true;
                            count.now.bytes += k as u32;
                            count.now.reads += 1;
                        }
                        Err(NetError::Timeout) => {
                            count.now.timeouts += 1;
                            if kept && !answered && heard.elapsed() > KEPT_QUIET {
                                keep = false;
                                let _ = chip.tcp_close(s).await;
                                continue 'connection;
                            }
                            if heard.elapsed() > QUIET {
                                break "no data for 10 s";
                            }
                            continue;
                        }
                        Err(_) if kept && !answered => {
                            // The server had closed the connection meanwhile: a new one, nothing lost.
                            let _ = chip.tcp_close(s).await;
                            continue 'connection;
                        }
                        Err(NetError::Closed) => match room.stream.closed() {
                            Ok(Step::Next { wait_ms, .. }) => {
                                let _ = chip.tcp_close(s).await;
                                pause(wait_ms).await;
                                continue 'connection;
                            }
                            Ok(_) => {
                                let _ = chip.tcp_close(s).await;
                                return Outcome::Done;
                            }
                            Err(synth_core::net::stream::StreamError::Lost) => break "the server closed the connection",
                            Err(e) => {
                                let _ = chip.tcp_close(s).await;
                                return Outcome::Failed(e.name());
                            }
                        },
                        Err(e) => break e.name(),
                    }
                }
                if ring_free() == 0 {
                    let t = Instant::now();
                    Timer::after_millis(10).await;
                    count.now.full_us += us_since(t);
                    continue;
                }
                let Room { stream, srx, .. } = &mut *room;
                let input = srx.get(at..end).unwrap_or(&[]);
                let mut fed = Err(synth_core::net::stream::StreamError::Lost);
                on_big_stack(&mut || {
                    fed = ring_write(|free| match stream.feed(input, free) {
                        Ok(p) => (p.written, Ok(p)),
                        Err(e) => (0, Err(e)),
                    });
                });
                let p = match fed {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = chip.tcp_close(s).await;
                        return Outcome::Failed(e.name());
                    }
                };
                at += p.consumed;
                if room.stream.take_title_changed() {
                    new_title(room.stream.title());
                }
                match p.step {
                    Step::More => {
                        if p.consumed == 0 && p.written == 0 {
                            embassy_futures::yield_now().await;
                        }
                    }
                    Step::Redirect => {
                        let _ = chip.tcp_close(s).await;
                        let _ = write!(Out, "net: redirected to {}\r\n", room.stream.url_text());
                        continue 'connection;
                    }
                    Step::Reconnect => {
                        let _ = chip.tcp_close(s).await;
                        let _ = write!(
                            Out,
                            "net: skipping {} KB of tags (cover art) at the file's start\r\n",
                            room.stream.tag_skipped() / 1024
                        );
                        continue 'connection;
                    }
                    Step::Next { wait_ms, same } => {
                        if same && keep {
                            open = Some(s);
                        } else {
                            let _ = chip.tcp_close(s).await;
                        }
                        pause(wait_ms).await;
                        continue 'connection;
                    }
                    Step::Done => {
                        let _ = chip.tcp_close(s).await;
                        return Outcome::Done;
                    }
                }
            }
        };
        let _ = chip.tcp_close(s).await;
        if stopping() {
            return Outcome::Stopped;
        }
        if room.stream.reconnect() {
            let _ = write!(Out, "net: {lost}: connecting again\r\n");
            Timer::after_millis(500).await;
            continue 'connection;
        }
        return Outcome::Failed(lost);
    }
}

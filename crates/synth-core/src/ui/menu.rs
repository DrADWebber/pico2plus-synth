// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The on-screen menu (REQ UI-8; SPEC §14.4–14.5, DECISIONS D-20): a state machine fed with key presses, folder
//! listings and a status snapshot, which draws itself into the `TextScreen` and tells the firmware what to do
//! (`Action`). It never touches the card, the display or the players, so it is tested here on the PC. Modelled on
//! fruitjam-emu's `menu.rs` (its file list, sorting and path handling).
//!
//! The firmware, on each key press: `key` → run the action → `draw`. About 10 times a second: `tick` with a fresh
//! `Status` and the time (it expires errors after 5 s and tells the menu whether a SoundFont is loaded and
//! something plays), then `draw`. On `Action::List(path)` it lists that folder through
//! `begin_listing`/`add`/`end_listing`; a failure is reported with `error`. After any action it checks `is_open`
//! (picking a file or starting a source closes the menu, and the action says what to do, not `Closed`).

use core::fmt::Write as _;

use heapless::String;

use super::announce::{LEVEL_DEFAULT, Level as MorseLevel};
use super::keys::{Key, Mods};
use super::morse::Lamp;
use super::text::{BAR, COLS, RowColour, STATUS, TITLE, TextScreen, WARN};
use crate::config::SSID_MAX;
use crate::fs::archive::{is_archive_name, is_playable};
use crate::generative::Mood;
use crate::generative::arrange::SectionKind;
use crate::generative::style::StyleId;

pub(crate) mod small;
pub use small::{SMALL_COLS, SMALL_ROWS};

/// The suggested start folder on the card (SPEC §14.4): file lists open here when it exists (`Menu::set_start`).
pub const START: &str = "/synth";
/// Entries in a file list's page. A bigger card folder or archive is shown a page at a time: moving past either end
/// of a page lists it again for the next page or the one before (SPEC §14.4 "Pages"). A *Network* server folder is
/// paged too, by the server's own index (`Action::NetPage`, `NetPage`).
pub const MAX_ENTRIES: usize = 128;
/// Bytes of a name kept (longer ones are shown cut and can't be opened).
pub const NAME_MAX: usize = 48;
/// Bytes of a path on the card.
pub const PATH_MAX: usize = 192;
/// How long an error stays on the bottom line.
pub const ERROR_MS: u32 = 5_000;
/// After Space starts or stops, how long the menu trusts its own toggle over the firmware's snapshot (which lags:
/// the generator starts at its next bar).
pub const PLAYING_HOLD_MS: u32 = 2_000;
/// The SoundFont synth's voices, at most (`sf2::synth::MAX_VOICES`).
pub const FONT_VOICES_MAX: u8 = 32;
/// The SoundFont synth's voices at start (the firmware's `SF_VOICES`).
pub const FONT_VOICES_DEFAULT: u8 = 12;

/// A path on the card: "/", "/music", "/music/a.mid".
pub type Path = String<PATH_MAX>;

/// What plays.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// The generator through the synth engines.
    GenEngines,
    /// The generator through the SoundFont.
    GenFont,
    /// Live MIDI through the synth engines.
    LiveEngines,
    /// Live MIDI through the SoundFont.
    LiveFont,
    /// The generator through the SID chip (SPEC §13.16, PLAN M9.3).
    GenSid,
    /// Live MIDI through the SID chip.
    LiveSid,
    /// A file from the card.
    File,
    /// The drum machine (SPEC §16.8): a kit played by patterns from a bank.
    Drums,
    /// Network audio (PLAN M8.23): music on UPnP/DLNA media servers and internet radio, browsed like folders.
    Network,
}

impl Source {
    pub const ALL: [Source; 9] = [
        Source::GenEngines,
        Source::GenFont,
        Source::GenSid,
        Source::LiveEngines,
        Source::LiveFont,
        Source::LiveSid,
        Source::Network,
        Source::File,
        Source::Drums,
    ];

    /// As on the Source row.
    pub fn name(self) -> &'static str {
        match self {
            Source::GenEngines => "Generator (synth engines)",
            Source::GenFont => "Generator (SoundFont)",
            Source::LiveEngines => "Live MIDI (synth engines)",
            Source::LiveFont => "Live MIDI (SoundFont)",
            Source::GenSid => "Generator (SID)",
            Source::LiveSid => "Live MIDI (SID)",
            Source::File => "File",
            Source::Drums => "Drum machine",
            Source::Network => "Network (servers, radio)",
        }
    }

    /// As in the title and the status line.
    pub fn short(self) -> &'static str {
        match self {
            Source::GenEngines => "Generator (engines)",
            Source::GenFont => "Generator (SoundFont)",
            Source::LiveEngines => "Live MIDI (engines)",
            Source::LiveFont => "Live MIDI (SoundFont)",
            Source::GenSid => "Generator (SID)",
            Source::LiveSid => "Live MIDI (SID)",
            Source::File => "File",
            Source::Drums => "Drum machine",
            Source::Network => "Network",
        }
    }

    pub fn is_generator(self) -> bool {
        matches!(self, Source::GenEngines | Source::GenFont | Source::GenSid)
    }

    /// Needs a loaded SoundFont.
    pub fn needs_font(self) -> bool {
        matches!(self, Source::GenFont | Source::LiveFont)
    }
}

/// Which files a file list shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListKind {
    /// Files to play: `.mid .midi .smf .mod .s3m .xm .it .sid .mp3 .ogg .wav .aif .aiff .aifc .flac`.
    Play,
    /// SoundFonts: `.sf2 .sf3` (plus an entry "Off (synth engines)", and at the list's top the built-in font when the
    /// firmware has one: `Menu::set_builtin_font`).
    Font,
    /// The *Network* source's folders (PLAN M8.23): radio stations, media servers and their folders, as the firmware
    /// lists them (no extension filter; entries it can't play are added with `add_greyed`).
    Net,
}

impl ListKind {
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            ListKind::Play => &[
                "mid", "midi", "smf", "mod", "s3m", "xm", "it", "sid", "mp3", "ogg", "wav", "aif", "aiff", "aifc",
                "flac",
            ],
            ListKind::Font => &["sf2", "sf3"],
            ListKind::Net => &[],
        }
    }
}

/// *Display* (SPEC §14.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayMode {
    /// Blanked when core 0 is busy (default).
    Auto,
    /// Never blanked: underruns possible.
    On,
    /// Status lines only, the menu on a key.
    Status,
    /// Blank until a key.
    Off,
}

impl DisplayMode {
    pub const ALL: [DisplayMode; 4] = [
        DisplayMode::Auto,
        DisplayMode::On,
        DisplayMode::Status,
        DisplayMode::Off,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DisplayMode::Auto => "auto (blank when busy)",
            DisplayMode::On => "on (underruns possible)",
            DisplayMode::Status => "status (menu on a key)",
            DisplayMode::Off => "off (blank until a key)",
        }
    }
}

/// *Pause for menu* (D-20).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PauseMode {
    Off,
    /// Only when the display was blanked by load (default).
    WhenNeeded,
    Always,
}

impl PauseMode {
    pub const ALL: [PauseMode; 3] = [PauseMode::Off, PauseMode::WhenNeeded, PauseMode::Always];

    pub fn name(self) -> &'static str {
        match self {
            PauseMode::Off => "off",
            PauseMode::WhenNeeded => "when needed",
            PauseMode::Always => "always",
        }
    }
}

/// *Speaker* (`spk`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpeakerMode {
    Auto,
    On,
    Off,
}

impl SpeakerMode {
    pub const ALL: [SpeakerMode; 3] = [SpeakerMode::Auto, SpeakerMode::On, SpeakerMode::Off];

    pub fn name(self) -> &'static str {
        match self {
            SpeakerMode::Auto => "auto",
            SpeakerMode::On => "on",
            SpeakerMode::Off => "off",
        }
    }
}

/// A changed setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setting {
    Display(DisplayMode),
    PauseForMenu(PauseMode),
    /// 1..=`FONT_VOICES_MAX` (`sf voices`).
    FontVoices(u8),
    Speaker(SpeakerMode),
    /// 1 or 2 (`sid chips`).
    SidChips(u8),
    /// `sid model`: false 6581, true 8580.
    Sid8580(bool),
    /// `morse off|errors|on|all` (UI-13, SPEC §15.6).
    Morse(MorseLevel),
}

/// The drum machine's rows (SPEC §16.8): what the firmware must do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DrumAction {
    /// Show the next (+1) or previous (−1) kit on the card on the Kit row (by name; not loaded yet).
    KitStep(i8),
    /// Show the first kit whose name starts with this letter or a later one.
    KitJump(u8),
    /// Load the kit the Kit row shows.
    LoadKit,
    /// Show the next or previous bank (`Factory`, then `/synth/patterns/*.json`) on the Bank row.
    BankStep(i8),
    /// Load the bank the Bank row shows.
    LoadBank,
    /// Play this pattern (0-based) from the next pattern on.
    Pattern(u8),
    /// Play this chain (1-based; 0: none) from the next pattern on.
    Chain(u8),
    /// Tempo (BPM, `kit::play::TEMPO_MIN..=TEMPO_MAX`).
    Tempo(u16),
    /// Swing (%, 50–75).
    Swing(u8),
    /// The Edit row: open the grid editor (SPEC §16.9).
    Edit,
    /// The Pads row: play the kit from the keyboard (SPEC §16.13).
    Pads,
    /// The generator's Drums row (*Generator (synth engines)*, SPEC §16.12): its drums from its own engine to the
    /// drum machine's kit, or back.
    GenKit,
}

/// The drum machine as the firmware last saw it (`Status::drum`).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct DrumInfo {
    /// The kit loaded (empty: none), and the one the Kit row shows (empty: the loaded one).
    pub kit: String<NAME_MAX>,
    pub kit_pick: String<NAME_MAX>,
    /// The bank loaded, and the one the Bank row shows (empty: the loaded one).
    pub bank: String<NAME_MAX>,
    pub bank_pick: String<NAME_MAX>,
    /// The pattern picked or playing (0-based), how many the bank has, its name.
    pub pattern: u8,
    pub patterns: u8,
    pub pattern_name: String<NAME_MAX>,
    /// The chain (1-based; 0: none), how many the bank has, its name.
    pub chain: u8,
    pub chains: u8,
    pub chain_name: String<NAME_MAX>,
    /// The tempo (BPM) and swing (%) playing or set.
    pub bpm: u16,
    pub swing: u8,
    /// A kit or bank is loading.
    pub loading: bool,
    /// The generator plays its drums on the kit (SPEC §16.12; wanted, whether or not it plays now).
    pub gen_kit: bool,
}

/// What the firmware must do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    /// Play this source (the menu has closed). `Source::File` never comes here (it opens the file list).
    Start(Source),
    /// The home style changed (used from the next track).
    SetStyle(StyleId),
    /// The home mood changed (used from the next track).
    SetMood(Mood),
    NewTrack,
    NextSection,
    Stop,
    /// List this folder into the menu (`begin_listing`/`add`/`end_listing`).
    List(Path),
    /// Play this file, the player chosen by its extension (the menu has closed).
    Play(Path),
    /// List this *Network* folder into the menu (PLAN M8.23; `begin_listing` with `ListKind::Net`, `add`,
    /// `add_greyed`, `end_listing`): `/` the top (radio and servers), `/Internet radio`, `/<server>/<folder>/…`.
    NetList(Path),
    /// Another page of the *Network* folder shown (PLAN M8.34): its entries `start .. start + count` in the server's
    /// order (`count` ≤ `MAX_ENTRIES`), listed as `NetList` does, with `Menu::net_page` before `end_listing`.
    /// (`NetList` is its first page: `start` 0, `count` `MAX_ENTRIES`.) `from_end`: the page must end at `start +
    /// count` (the page before the one shown, End): when not all of it fits (long URLs fill the firmware's
    /// `net::browse::Dir`), its last entries are kept (`Dir::set_keep_last`) and `Menu::net_page` says where they
    /// start, so the next page back asks from there and the walk back misses nothing.
    NetPage {
        path: Path,
        start: u32,
        count: u32,
        from_end: bool,
    },
    /// Play this *Network* track or station (the menu has closed).
    NetPlay(Path),
    /// Play the stream that played last again: a server's track (the folder goes on after it) or a station.
    NetAgain,
    /// Load this SoundFont (the menu has closed).
    LoadFont(Path),
    /// No SoundFont: back to the synth engines (the menu has closed).
    FontOff,
    /// Load the built-in font from flash, as `sf builtin` (PLAN M10.7; the menu has closed), then start this
    /// SoundFont source if one is given (it needed the font).
    LoadBuiltinFont(Option<Source>),
    Setting(Setting),
    /// The menu opened (pause the file player if the setting says so).
    Opened,
    /// The menu closed by F12 or Escape (resume).
    Closed,
    /// Eject the card, or take it back after an eject (PLAN M8.21; the menu has closed).
    Eject,
    /// The drum machine's rows (SPEC §16.8).
    Drum(DrumAction),
}

/// What the firmware says of the *Network* page it lists (`Menu::net_page`, PLAN M8.34).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct NetPage {
    /// The server's index of the page's first entry (the entries follow in the server's order).
    pub first: u32,
    /// The folder's entries as far as known (0: unknown; then End has no page to go to).
    pub total: u32,
    /// Entries follow this page (Down past its end lists them).
    pub more: bool,
    /// Entries were left out that no page can show (a server that ignores `StartingIndex`): "(more not shown)".
    pub hidden: bool,
}

/// The Wi-Fi link as the firmware last saw it (`NetState::link`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NetLink {
    /// Not joined (never tried, left with `wifi off`, or the last join failed: `NetState::error`).
    Down,
    /// A join is under way.
    Joining,
    /// Joined.
    Up,
}

/// Why the *Network* page's top is empty (`NetState::reason`), the first that holds, in this order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NetReason {
    /// The board has no Wi-Fi chip (a Pico Plus 2 without W, a board with `net = none`).
    NoWifi,
    /// No `wifi.ssid` in the settings in use.
    NotSetUp,
    /// Set but not joined, or the join failed.
    NotJoined,
    /// A join is under way.
    Joining,
    /// Joined, but no media server answered and there are no radio stations.
    NoServers,
}

/// What the firmware knows of the network, for the empty *Network* top (`Menu::net_state_mut`). The
/// Wi-Fi task fills it in; the menu only reads it. The SSID is shown only on the "Joining" line; the password is
/// never here.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NetState {
    /// The board has a Wi-Fi chip (`Net::CHIP`).
    pub chip: bool,
    /// The settings' `wifi.ssid` (empty: none set).
    pub ssid: String<SSID_MAX>,
    pub link: NetLink,
    /// The last join's error ("": none, or it worked).
    pub error: &'static str,
}

impl Default for NetState {
    fn default() -> Self {
        Self::new()
    }
}

impl NetState {
    /// A chip (until the Wi-Fi task says otherwise), no network set, not joined.
    pub const fn new() -> Self {
        NetState {
            chip: true,
            ssid: String::new(),
            link: NetLink::Down,
            error: "",
        }
    }

    /// The first reason that holds (the order of `NetReason`).
    pub fn reason(&self) -> NetReason {
        if !self.chip {
            NetReason::NoWifi
        } else if self.ssid.is_empty() {
            NetReason::NotSetUp
        } else {
            match self.link {
                NetLink::Down => NetReason::NotJoined,
                NetLink::Joining => NetReason::Joining,
                NetLink::Up => NetReason::NoServers,
            }
        }
    }

    /// "Joining <ssid>...": the SSID's printable ASCII as it is, anything else as `?` (the fonts are ASCII).
    fn joining_line(&self) -> String<48> {
        let mut line: String<48> = String::new();
        let _ = line.push_str("Joining ");
        for &b in self.ssid.as_bytes() {
            let _ = line.push(if (b' '..=b'~').contains(&b) { char::from(b) } else { '?' });
        }
        let _ = line.push_str("...");
        line
    }

    /// The lines the empty *Network* top shows instead of "(nothing here)", each through `line`, in order: the
    /// 80 × 30 screen's (`small` false) or the 21 × 8 LCD's (at most 5 lines of 20 cells, from column 1; the SSID and the error
    /// may be cut with `~` there).
    pub fn empty_lines(&self, small: bool, line: &mut dyn FnMut(&[u8])) {
        let texts: &[&[u8]] = match (self.reason(), small) {
            (NetReason::NoWifi, false) => &[b"No Wi-Fi on this board"],
            (NetReason::NoWifi, true) => &[b"No Wi-Fi on board"],
            (NetReason::NotSetUp, false) => &[
                b"Wi-Fi not set up:",
                b"config set wifi.ssid NAME",
                b"config set wifi.password PW",
                b"config save, wifi join",
            ],
            (NetReason::NotSetUp, true) => &[
                b"No Wi-Fi set up:",
                b"config set wifi.ssid",
                b"+ wifi.password",
                b"config save",
                b"then wifi join",
            ],
            (NetReason::NotJoined, false) => &[b"Wi-Fi not joined: wifi join"],
            (NetReason::NotJoined, true) => &[b"Not joined to Wi-Fi:", b"wifi join"],
            (NetReason::Joining, _) => &[],
            (NetReason::NoServers, false) => &[
                b"No media servers found, no radio stations:",
                b"config set radio.1 URL NAME",
            ],
            (NetReason::NoServers, true) => &[b"No servers/stations", b"config set radio.1", b"URL NAME"],
        };
        for t in texts {
            line(t);
        }
        match self.reason() {
            NetReason::Joining => line(self.joining_line().as_bytes()),
            NetReason::NotJoined if !self.error.is_empty() => {
                let mut l: String<80> = String::new();
                if small {
                    let _ = l.push_str(self.error);
                } else {
                    let _ = write!(l, "(last try: {})", self.error);
                }
                line(l.as_bytes());
            }
            _ => {}
        }
    }
}

/// The card as the firmware last saw it (PLAN M8.21): `set_card`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardState {
    In,
    /// No card in the slot.
    Out,
    /// Ejected (`eject`): safe to remove.
    Ejected,
}

/// A snapshot of what plays, which the firmware fills about 10 times a second.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Status {
    pub playing: Option<Source>,
    /// The file playing (its name).
    pub file: String<NAME_MAX>,
    /// The SoundFont loaded (its name; empty = none).
    pub font: String<NAME_MAX>,
    /// The generator's home style and mood.
    pub style: StyleId,
    pub mood: Mood,
    pub track: u32,
    pub bar: u16,
    pub bars: u16,
    pub section: Option<SectionKind>,
    pub bpm: u16,
    pub core0_pct: u8,
    pub core1_pct: u8,
    pub late_blocks: u32,
    pub paused: bool,
    /// The firmware's version and build date (`v0.1.0 2001-02-03 14:03`), at the left of the bottom line, cut at a
    /// space where the key hints leave less room.
    pub version: &'static str,
    /// The drum machine (SPEC §16.8).
    pub drum: DrumInfo,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            playing: None,
            file: String::new(),
            font: String::new(),
            style: StyleId::House,
            mood: Mood::default(),
            track: 0,
            bar: 0,
            bars: 0,
            section: None,
            bpm: 0,
            core0_pct: 0,
            core1_pct: 0,
            late_blocks: 0,
            paused: false,
            version: "",
            drum: DrumInfo::default(),
        }
    }
}

/// A file list entry (its four flags in one byte: 128 entries live in the PSRAM's full 64 KB `.psram_bss`).
#[derive(Clone, Copy, Debug)]
struct Name {
    bytes: [u8; NAME_MAX],
    len: u8,
    flags: u8,
}

/// `Name::flags`: a folder.
const DIR: u8 = 1;
/// An archive (`.zip`, `.tgz`, `.gz`; SPEC §14.10): listed and opened like a folder (`DIR` is set too).
const ARCHIVE: u8 = 2;
/// Longer than `NAME_MAX`: shown cut, can't be opened.
const CUT: u8 = 4;
/// Shown greyed, can't be played (a *Network* entry that isn't an MP3).
const GREYED: u8 = 8;

impl Name {
    const EMPTY: Name = Name {
        bytes: [0; NAME_MAX],
        len: 0,
        flags: 0,
    };

    fn dir(&self) -> bool {
        self.flags & DIR != 0
    }

    fn archive(&self) -> bool {
        self.flags & ARCHIVE != 0
    }

    fn cut(&self) -> bool {
        self.flags & CUT != 0
    }

    fn greyed(&self) -> bool {
        self.flags & GREYED != 0
    }

    fn new(text: &str, dir: bool) -> Self {
        let mut n = Name::EMPTY;
        let len = text.len().min(NAME_MAX);
        if let (Some(d), Some(s)) = (n.bytes.get_mut(..len), text.as_bytes().get(..len)) {
            d.copy_from_slice(s);
        }
        n.len = u8::try_from(len).unwrap_or(0);
        if dir {
            n.flags |= DIR;
        }
        if text.len() > NAME_MAX {
            n.flags |= CUT;
        }
        n
    }

    fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

/// `a` sorts before `b`: folders first, then by name ignoring ASCII case, then by the bytes. A strict order, so
/// names that differ only in case keep their places and pages never skip or repeat one.
fn before(a: &Name, b: &Name) -> bool {
    if a.dir() != b.dir() {
        return a.dir();
    }
    fn lower(n: &Name) -> impl Iterator<Item = u8> + '_ {
        n.as_bytes().iter().map(u8::to_ascii_lowercase)
    }
    lower(a).cmp(lower(b)).then(a.as_bytes().cmp(b.as_bytes())) == core::cmp::Ordering::Less
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    match name.rsplit_once('.') {
        Some((_, ext)) => extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)),
        None => false,
    }
}

/// `folder` + `/` + `name` (one `/` between them; none after an archive's `:`); false if it doesn't fit.
fn join(folder: &Path, name: &[u8]) -> Option<Path> {
    let mut p = folder.clone();
    if !p.ends_with('/') && !p.ends_with(':') {
        p.push('/').ok()?;
    }
    p.push_str(core::str::from_utf8(name).ok()?).ok()?;
    Some(p)
}

/// The folder above `path` ("/a/b" → "/a", "/a/" → "/", "/" → None).
fn parent(path: &Path) -> Option<Path> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let up = trimmed.rsplit_once('/').map_or("", |(up, _)| up);
    let mut p = Path::new();
    p.push_str(if up.is_empty() { "/" } else { up }).ok()?;
    Some(p)
}

fn root() -> Path {
    let mut p = Path::new();
    let _ = p.push('/');
    p
}

/// `v` moved `delta` places through `all`, wrapping.
fn cycle<T: Copy + PartialEq>(all: &[T], v: T, delta: isize) -> T {
    let n = all.len().cast_signed();
    let at = all.iter().position(|&x| x == v).unwrap_or(0).cast_signed();
    let to = (at + delta).rem_euclid(n.max(1)).cast_unsigned();
    all.get(to).copied().unwrap_or(v)
}

/// A main-screen item's name in one word (Morse).
fn item_word(i: Item) -> &'static str {
    match i {
        Item::Source => "Source",
        Item::Style => "Style",
        Item::Energy => "Energy",
        Item::Chaos => "Chaos",
        Item::Darkness => "Darkness",
        Item::Density => "Density",
        Item::Tempo | Item::DrumTempo => "Tempo",
        Item::GenDrums => "Drums",
        Item::Kit => "Kit",
        Item::Bank => "Bank",
        Item::Pattern => "Pattern",
        Item::Chain => "Chain",
        Item::Swing => "Swing",
        Item::Edit => "Edit",
        Item::Pads => "Pads",
        Item::NewTrack => "Track",
        Item::NextSection => "Section",
        Item::PlayFile => "Play",
        Item::SoundFont => "Font",
        Item::Stop => "Stop",
        Item::Settings => "Settings",
        Item::Eject => "Eject",
    }
}

/// A setting's name in one word (Morse).
fn setting_word(r: SettingRow) -> &'static str {
    match r {
        SettingRow::Display => "Display",
        SettingRow::Pause => "Pause",
        SettingRow::Voices => "Voices",
        SettingRow::Speaker => "Speaker",
        SettingRow::SidChips => "Chips",
        SettingRow::SidModel => "Model",
        SettingRow::Morse => "Morse",
    }
}

fn clamp_i32(x: i32, lo: i32, hi: i32) -> i32 {
    x.max(lo).min(hi)
}

fn style_name(s: StyleId) -> &'static str {
    match s {
        StyleId::House => "House",
        StyleId::Techno => "Techno",
        StyleId::Electro => "Electro",
        StyleId::Trance => "Trance",
        StyleId::DrumAndBass => "Drum and bass",
        StyleId::Breakbeat => "Breakbeat",
        StyleId::Dubstep => "Dubstep",
        StyleId::Synthwave => "Synthwave",
        StyleId::Italo => "Italo disco",
        StyleId::Acid => "Acid",
        StyleId::Minimal => "Minimal",
        StyleId::Ambient => "Ambient",
        StyleId::Eurodance => "Eurodance",
        StyleId::Pop80 => "80s pop",
        StyleId::Chiptune => "Chiptune",
        StyleId::Metal => "Metal",
        StyleId::Cutup => "Cut-up",
        StyleId::Jazz => "Jazz (nice)",
        StyleId::DubTechno => "Dub techno",
        StyleId::Garage => "UK garage",
        StyleId::LoFi => "Lo-fi hip-hop",
        StyleId::Reggae => "Reggae and dub",
        StyleId::Ska => "Ska",
        StyleId::Funk => "Funk and disco",
        StyleId::Berlin => "Berlin school",
        StyleId::Blues => "Blues and boogie",
        StyleId::Afro => "Afrobeat, amapiano",
        StyleId::Latin => "Salsa and samba",
        StyleId::Baroque => "Baroque",
        StyleId::TripHop => "Trip-hop",
        StyleId::Psytrance => "Psytrance",
        StyleId::Jungle => "Jungle",
    }
}

fn section_name(s: SectionKind) -> &'static str {
    match s {
        SectionKind::Intro => "intro",
        SectionKind::Build => "build",
        SectionKind::Drop => "drop",
        SectionKind::Breakdown => "breakdown",
        SectionKind::Groove => "groove",
        SectionKind::Outro => "outro",
        SectionKind::Rise => "rise",
        SectionKind::Float => "float",
        SectionKind::Ebb => "ebb",
        SectionKind::Verse => "verse",
        SectionKind::PreChorus => "pre-chorus",
        SectionKind::Chorus => "chorus",
        SectionKind::Bridge => "bridge",
        SectionKind::Solo => "solo",
        SectionKind::Add => "add",
        SectionKind::Cycle => "cycle",
        SectionKind::Phase => "phase",
        SectionKind::Thin => "thin",
        SectionKind::Stop => "stop",
        SectionKind::Head => "head",
        SectionKind::Trade => "fours",
    }
}

/// The tempo range in BPM a mood asks for (its own, or the style's when it is 0).
fn tempo_range(mood: &Mood, style: StyleId) -> (u8, u8) {
    if mood.tempo_min == 0 || mood.tempo_max == 0 {
        style.style().tempo
    } else {
        (mood.tempo_min, mood.tempo_max)
    }
}

pub const TEMPO_MIN: u8 = 60;
pub const TEMPO_MAX: u8 = 200;

/// A page turn in a card list (`Menu::page_turn`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    Next,
    Back,
    First,
    Last,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    Main,
    Files(ListKind),
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Source,
    Style,
    Energy,
    Chaos,
    Darkness,
    Density,
    Tempo,
    GenDrums,
    Kit,
    Bank,
    Pattern,
    Chain,
    DrumTempo,
    Swing,
    Edit,
    Pads,
    NewTrack,
    NextSection,
    PlayFile,
    SoundFont,
    Stop,
    Settings,
    Eject,
}

impl Item {
    /// Left/Right change this row's value (`Menu::change`); keep the two in step.
    fn steps(self) -> bool {
        matches!(
            self,
            Item::Source
                | Item::Style
                | Item::Energy
                | Item::Chaos
                | Item::Darkness
                | Item::Density
                | Item::Tempo
                | Item::GenDrums
                | Item::Kit
                | Item::Bank
                | Item::Pattern
                | Item::Chain
                | Item::DrumTempo
                | Item::Swing
        )
    }
}

const ITEMS: [Item; 23] = [
    Item::Source,
    Item::Style,
    Item::Energy,
    Item::Chaos,
    Item::Darkness,
    Item::Density,
    Item::Tempo,
    Item::GenDrums,
    Item::Kit,
    Item::Bank,
    Item::Pattern,
    Item::Chain,
    Item::DrumTempo,
    Item::Swing,
    Item::Edit,
    Item::Pads,
    Item::NewTrack,
    Item::NextSection,
    Item::PlayFile,
    Item::SoundFont,
    Item::Stop,
    Item::Settings,
    Item::Eject,
];

/// The rows shown only for the generator sources.
fn generator_only(i: Item) -> bool {
    matches!(
        i,
        Item::Style | Item::Energy | Item::Chaos | Item::Darkness | Item::Density | Item::Tempo
    )
}

/// The rows shown only for the drum machine (SPEC §16.8).
fn drums_only(i: Item) -> bool {
    matches!(
        i,
        Item::Kit | Item::Bank | Item::Pattern | Item::Chain | Item::DrumTempo | Item::Swing | Item::Edit | Item::Pads
    )
}

/// The drum machine's numbers as the menu keeps them (from `Status::drum`, and its own changes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DrumRows {
    pattern: u8,
    patterns: u8,
    chain: u8,
    chains: u8,
    bpm: u16,
    swing: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingRow {
    Display,
    Pause,
    Voices,
    Speaker,
    SidChips,
    SidModel,
    Morse,
}

const SETTING_ROWS: [SettingRow; 7] = [
    SettingRow::Display,
    SettingRow::Pause,
    SettingRow::Voices,
    SettingRow::Speaker,
    SettingRow::SidChips,
    SettingRow::SidModel,
    SettingRow::Morse,
];

/// The first screen row of the main screen's items and of the settings.
const FIRST_ITEM_ROW: usize = 2;
/// File lists: "(more above: Up)" on row 2, entries on rows 3..=24, "(more below: Down)" (the *Network* list: "(more
/// not shown)") on 25, help on 26.
const LIST_ROW: usize = 3;
const LIST_ROWS: usize = 22;
const MORE_ROW: usize = 25;
const HELP_ROW: usize = 26;
/// Status lines (§14.5).
const STATUS_ROW: usize = 27;
/// The column of the values on the main screen.
const VALUE_COL: usize = 22;
/// The bottom line while the built-in font loads (`LoadBuiltinFont`, ~2 s), until it is in or this long (ms) has gone.
const FONT_LOADING_MS: u32 = 10_000;
const FONT_LOADING_TEXT: &str = "Loading the built-in font...";
/// A *Network* entry that can't be played: dark grey on the menu's blue.
const GREYED_COLOUR: RowColour = RowColour { fg: 0x49, bg: 0x02 };

pub struct Menu {
    open: bool,
    screen: Screen,
    cursor: usize,
    /// The first list line on screen.
    top: usize,
    /// On the Source row.
    source: Source,
    /// The last source started (Space starts it again).
    last: Option<Source>,
    last_file: Path,
    playing: bool,
    font_loaded: bool,
    /// The built-in font's name (`set_builtin_font`; empty: the firmware has none).
    builtin: &'static str,
    /// The SoundFont source that opened the font list (it needed a font): started after the built-in font loads.
    font_for: Option<Source>,
    /// The built-in font asked for (`LoadBuiltinFont`) and not in yet: since then (ms), shown on the bottom line.
    font_loading: Option<u32>,
    style: StyleId,
    mood: Mood,
    display: DisplayMode,
    pause: PauseMode,
    voices: u8,
    speaker: SpeakerMode,
    sid_chips: u8,
    sid_8580: bool,
    morse: MorseLevel,
    /// The light Morse is sent on, for the setting's label (`set_morse_lamp`).
    lamp: Lamp,
    /// The list being shown, and the folder each kind of list showed last.
    kind: ListKind,
    folder: Path,
    play_folder: Path,
    font_folder: Path,
    net_folder: Path,
    /// Where file lists start (`set_start`; empty: the card's root).
    start: Path,
    entries: [Name; MAX_ENTRIES],
    count: usize,
    /// Names after this page: Down past its end lists the next page.
    more: bool,
    /// Names before this page (a card list's page after the first).
    prev: bool,
    /// The page being listed: without `from_end`, the first names (after `bound`, if set: the next page); with it,
    /// the last ones (before `bound`, if set: the page before).
    bound: Option<Name>,
    from_end: bool,
    /// A *Network* page (asked for, then as the firmware listed it): the server's index of its first entry and the
    /// folder's entries (0: unknown); entries were left out that no page shows.
    net_first: u32,
    net_total: u32,
    net_hidden: bool,
    listing: bool,
    /// The folder `up_folder` left, for the bar once the folder above is listed (empty: none).
    left: String<NAME_MAX>,
    error: String<COLS>,
    error_since: u32,
    now_ms: u32,
    /// Until then `playing` is the menu's own (`set_playing`).
    playing_until: u32,
    card: CardState,
    /// The network as the Wi-Fi task last saw it (`net_state_mut`): why the *Network* top is empty.
    net_state: NetState,
    drum: DrumRows,
    /// Until then `drum` is the menu's own (a change not yet in the firmware's snapshot).
    drum_until: u32,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    /// Closed; settings at their defaults; the home mood `Mood::default()` until the first `tick`.
    pub const fn new() -> Self {
        Menu {
            open: false,
            screen: Screen::Main,
            cursor: 0,
            top: 0,
            source: Source::GenEngines,
            last: None,
            last_file: String::new(),
            playing: false,
            font_loaded: false,
            builtin: "",
            font_for: None,
            font_loading: None,
            style: StyleId::House,
            // Mood::default(), which isn't const.
            mood: Mood {
                energy: 60,
                darkness: 50,
                density: 50,
                chaos: 30,
                tempo_min: 0,
                tempo_max: 0,
            },
            display: DisplayMode::Auto,
            pause: PauseMode::WhenNeeded,
            voices: FONT_VOICES_DEFAULT,
            speaker: SpeakerMode::Auto,
            // The owner's defaults: two chips, 6581.
            sid_chips: 2,
            sid_8580: false,
            morse: LEVEL_DEFAULT,
            lamp: Lamp::RedLed,
            kind: ListKind::Play,
            folder: String::new(),
            play_folder: String::new(),
            font_folder: String::new(),
            net_folder: String::new(),
            start: String::new(),
            entries: [Name::EMPTY; MAX_ENTRIES],
            count: 0,
            more: false,
            prev: false,
            bound: None,
            from_end: false,
            net_first: 0,
            net_total: 0,
            net_hidden: false,
            listing: false,
            left: String::new(),
            error: String::new(),
            error_since: 0,
            now_ms: 0,
            playing_until: 0,
            card: CardState::In,
            net_state: NetState::new(),
            drum: DrumRows {
                pattern: 0,
                patterns: 0,
                chain: 0,
                chains: 0,
                bpm: 120,
                swing: 50,
            },
            drum_until: 0,
        }
    }

    /// The card went (pulled or ejected) or came back (PLAN M8.21). Gone: the file list empties and says why.
    /// Back while a file list shows: it is read again (the action to run; the list waits for it).
    pub fn set_card(&mut self, state: CardState) -> Option<Action> {
        let was = core::mem::replace(&mut self.card, state);
        // The *Network* list has nothing on the card.
        if self.screen == Screen::Files(ListKind::Net) {
            return None;
        }
        if state != CardState::In {
            self.cursor = if matches!(self.screen, Screen::Files(_)) {
                0
            } else {
                self.cursor
            };
            self.top = 0;
            self.count = 0;
            self.more = false;
            self.prev = false;
            self.listing = false;
            return None;
        }
        if was != CardState::In && matches!(self.screen, Screen::Files(_)) {
            self.start_listing();
            return Some(Action::List(self.folder.clone()));
        }
        None
    }

    pub fn card(&self) -> CardState {
        self.card
    }

    /// The network's state for the empty *Network* top: the Wi-Fi task changes it (the chip, the
    /// SSID set, the link and the last join's error) and asks for a redraw.
    pub fn net_state_mut(&mut self) -> &mut NetState {
        &mut self.net_state
    }

    pub fn net_state(&self) -> &NetState {
        &self.net_state
    }

    /// The Wi-Fi task joined, or radio stations were set: an empty *Network* top on show is listed
    /// again (the action to run), so the servers and the radio folder appear without leaving it. Anything else:
    /// `None`.
    pub fn net_relist(&mut self) -> Option<Action> {
        if !self.open
            || self.screen != Screen::Files(ListKind::Net)
            || self.listing
            || self.count != 0
            || !self.net_top()
        {
            return None;
        }
        self.start_listing();
        Some(Action::NetList(self.folder.clone()))
    }

    /// The *Network* list shows its top (`/`), where the radio folder and the servers are.
    fn net_top(&self) -> bool {
        matches!(self.folder.as_str(), "" | "/")
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The kind of list an `Action::List` is for (what the firmware passes to `begin_listing`).
    pub fn list_kind(&self) -> ListKind {
        self.kind
    }

    /// The light the board sends Morse on (the Morse setting's label names it; default the Fruit Jam's red LED).
    pub fn set_morse_lamp(&mut self, lamp: Lamp) {
        self.lamp = lamp;
    }

    /// The built-in font's name (PLAN M10.7: a `--sounds` image's flash holds one; empty: none, the default). The
    /// font list then offers it first at its top, and without a card a SoundFont source loads it by itself.
    pub fn set_builtin_font(&mut self, name: &'static str) {
        self.builtin = name;
    }

    /// Sets a setting without an action (the firmware's values at start).
    pub fn set_setting(&mut self, s: Setting) {
        match s {
            Setting::Display(d) => self.display = d,
            Setting::PauseForMenu(p) => self.pause = p,
            Setting::FontVoices(v) => self.voices = v.clamp(1, FONT_VOICES_MAX),
            Setting::Speaker(m) => self.speaker = m,
            Setting::SidChips(n) => self.sid_chips = n.clamp(1, 2),
            Setting::Sid8580(m) => self.sid_8580 = m,
            Setting::Morse(l) => self.morse = l,
        }
    }

    /// The firmware's snapshot and the time, about 10 times a second: whether a SoundFont is loaded and something
    /// plays; the home style and mood (taken only while the menu is closed, so they don't jump while edited);
    /// an error expires `ERROR_MS` after it was reported.
    pub fn tick(&mut self, status: &Status, now_ms: u32) {
        self.now_ms = now_ms;
        self.font_loaded = !status.font.is_empty();
        if self.font_loaded
            || self
                .font_loading
                .is_some_and(|t| now_ms.wrapping_sub(t) >= FONT_LOADING_MS)
        {
            self.font_loading = None;
        }
        // After the menu started or stopped something, its own toggle counts until the firmware has caught up.
        if now_ms.wrapping_sub(self.playing_until).cast_signed() >= 0 {
            self.playing = status.playing.is_some();
            // Whatever started it (the settings, the console), Space starts it again. A file's path isn't known here.
            if let Some(s) = status.playing.filter(|&s| s != Source::File) {
                self.last = Some(s);
            }
        }
        if !self.open {
            self.style = status.style;
            self.mood = status.mood;
        }
        if now_ms.wrapping_sub(self.drum_until).cast_signed() >= 0 {
            let d = &status.drum;
            self.drum = DrumRows {
                pattern: d.pattern,
                patterns: d.patterns,
                chain: d.chain,
                chains: d.chains,
                bpm: d.bpm,
                swing: d.swing,
            };
        }
        if !self.error.is_empty() && now_ms.wrapping_sub(self.error_since) >= ERROR_MS {
            self.error.clear();
        }
    }

    /// The menu is open and its bar is on a row that takes Left/Right (the main screen's value rows: Source, Style,
    /// the mood, Tempo, Gen drums, the drum machine's Kit, Bank, Pattern, Chain, Tempo, Swing; every setting). The
    /// GFX Pack's A/B long step there instead of paging (`gesture::MenuAction::resolve`, SPEC §15.5).
    pub fn steps_here(&self) -> bool {
        self.open
            && match self.screen {
                Screen::Main => self.current_item().is_some_and(Item::steps),
                Screen::Settings => self.cursor < SETTING_ROWS.len(),
                Screen::Files(_) => false,
            }
    }

    /// A key press. Returns what the firmware must do, if anything.
    pub fn key(&mut self, key: Key, mods: Mods) -> Option<Action> {
        if !self.open {
            return match key {
                Key::F12 | Key::Enter => {
                    self.open = true;
                    self.screen = Screen::Main;
                    self.cursor = 0;
                    self.top = 0;
                    Some(Action::Opened)
                }
                Key::Char(b'n' | b'N') => Some(Action::NewTrack),
                Key::Char(b's' | b'S') => Some(Action::NextSection),
                Key::Char(b' ') => self.space(),
                _ => None,
            };
        }
        let step = if mods.shift { 1 } else { 5 };
        if let Some(turn) = self.page_turn(key) {
            return self.turn_page(turn);
        }
        match key {
            Key::F12 => self.close(),
            Key::Escape => self.back(),
            Key::Enter => self.enter(),
            Key::Backspace => self.up_folder(),
            Key::Char(b' ') => self.space(),
            Key::Up => self.move_bar(-1, true),
            Key::Down => self.move_bar(1, true),
            Key::PageUp => self.move_bar(-(LIST_ROWS.cast_signed()), false),
            Key::PageDown => self.move_bar(LIST_ROWS.cast_signed(), false),
            Key::Home => self.move_bar(isize::MIN / 2, false),
            Key::End => self.move_bar(isize::MAX / 2, false),
            Key::Left => self.change(-1, step),
            Key::Right => self.change(1, step),
            Key::Char(c) if c.is_ascii_alphanumeric() => {
                if self.screen == Screen::Main && self.current_item() == Some(Item::Kit) {
                    return Some(Action::Drum(DrumAction::KitJump(c)));
                }
                self.jump(c);
                None
            }
            _ => None,
        }
    }

    /// The folder file lists start in (SPEC §14.4): `START` (`/synth`) when the card has it, else `/`. The firmware
    /// sets it whenever it (re)checks the card; a change forgets the folders the lists showed last (they were on
    /// another card, or under a start folder that has gone). Backspace still goes above it, up to `/`.
    pub fn set_start(&mut self, path: &str) {
        let path = if path == "/" { "" } else { path };
        if self.start.as_str() == path {
            return;
        }
        self.start.clear();
        if self.start.push_str(path).is_err() {
            self.start.clear();
        }
        self.play_folder.clear();
        self.font_folder.clear();
    }

    fn start_folder(&self) -> Path {
        if self.start.is_empty() {
            root()
        } else {
            self.start.clone()
        }
    }

    /// The platform starts sending the folder `path` for a list of `kind`. The folder the list shows already (an
    /// `Action::List` for another page of it): that page; another folder: its first page.
    pub fn begin_listing(&mut self, path: &str, kind: ListKind) {
        let mut p = Path::new();
        if p.push_str(path).is_err() || p.is_empty() {
            p = root();
        }
        let same = self.screen == Screen::Files(kind) && self.folder == p;
        self.kind = kind;
        self.screen = Screen::Files(kind);
        match kind {
            ListKind::Play => self.play_folder = p.clone(),
            ListKind::Font => self.font_folder = p.clone(),
            ListKind::Net => self.net_folder = p.clone(),
        }
        self.folder = p;
        if same {
            // The folder asked for (`up_folder`'s): the bar still goes to the folder left.
            let left = core::mem::take(&mut self.left);
            self.page_listing();
            self.left = left;
        } else {
            self.start_listing();
        }
    }

    /// One folder entry. Files without one of the list's extensions, and hidden names, are left out; the rest
    /// are kept sorted (folders first, by name ignoring case), the `MAX_ENTRIES` of the page being listed. In a play list,
    /// archives (`.zip .tgz .gz`, SPEC §14.10) are kept as folders; inside an archive (the folder ends in `:`) only
    /// playable files (`fs::archive::is_playable`).
    pub fn add(&mut self, name: &str, is_dir: bool) {
        if name.is_empty() || name.starts_with('.') {
            return;
        }
        if self.kind == ListKind::Net {
            self.push_net(Name::new(name, is_dir));
            return;
        }
        let archive = !is_dir && self.kind == ListKind::Play && !self.in_archive() && is_archive_name(name.as_bytes());
        if self.in_archive() {
            if is_dir || !is_playable(name.as_bytes()) {
                return;
            }
        } else if !is_dir && !archive && !has_extension(name, self.kind.extensions()) {
            return;
        }
        let mut entry = Name::new(name, is_dir || archive);
        if archive {
            entry.flags |= ARCHIVE;
        }
        self.insert(entry);
    }

    /// A *Network* entry the firmware can't play (by its MIME type): listed greyed; Enter on it says why.
    pub fn add_greyed(&mut self, name: &str) {
        if name.is_empty() || name.starts_with('.') {
            return;
        }
        let mut entry = Name::new(name, false);
        entry.flags |= GREYED;
        self.push_net(entry);
    }

    /// A *Network* entry: kept in the order it comes (the server's order, which its pages and the next track
    /// follow), up to `MAX_ENTRIES`; more are left out ("(more not shown)").
    fn push_net(&mut self, entry: Name) {
        match self.entries.get_mut(self.count) {
            Some(slot) => {
                *slot = entry;
                self.count += 1;
            }
            None => self.net_hidden = true,
        }
    }

    /// The *Network* page being listed (call before `end_listing`): where it starts in the server's order, the
    /// folder's size, and whether entries follow it. Without a call the page is the folder's only one.
    pub fn net_page(&mut self, page: NetPage) {
        if !self.listing || self.screen != Screen::Files(ListKind::Net) {
            return;
        }
        self.net_first = page.first;
        self.net_total = page.total;
        self.prev = page.first > 0;
        self.more = page.more;
        self.net_hidden |= page.hidden && !page.more;
    }

    /// Keeps `entry` in its sorted place among the page's `MAX_ENTRIES`: the first ones (after `bound`), or with
    /// `from_end` the last ones (before `bound`).
    fn insert(&mut self, entry: Name) {
        if let Some(b) = &self.bound {
            let off_page = if self.from_end {
                !before(&entry, b) // on a page after this one
            } else {
                !before(b, &entry) // on a page before this one
            };
            if off_page {
                return;
            }
        }
        if self.from_end && self.count >= MAX_ENTRIES {
            self.prev = true;
            match self.entries.first() {
                // The first one makes room.
                Some(first) if before(first, &entry) => {
                    self.entries.copy_within(1.., 0);
                    self.count = MAX_ENTRIES - 1;
                }
                _ => return,
            }
        }
        if self.count >= MAX_ENTRIES {
            self.more = true;
            match self.entries.last() {
                Some(last) if before(&entry, last) => self.count = MAX_ENTRIES - 1,
                _ => return,
            }
        }
        let count = self.count.min(MAX_ENTRIES - 1);
        let at = self
            .entries
            .get(..count)
            .and_then(|e| e.iter().position(|e| before(&entry, e)))
            .unwrap_or(count);
        self.entries.copy_within(at..count, at + 1);
        if let Some(slot) = self.entries.get_mut(at) {
            *slot = entry;
        }
        self.count = count + 1;
    }

    /// The listing is complete (or failed: then the list is what came, maybe nothing). A page before another, or the
    /// last page (End): the bar on its last line; a next page: on its first entry.
    pub fn end_listing(&mut self) {
        let was = core::mem::replace(&mut self.listing, false);
        if !was || !matches!(self.screen, Screen::Files(_)) {
            return;
        }
        if self.from_end {
            if self.bound.is_some() {
                self.more = true; // (the page it came back from)
            }
            self.cursor = self.lines().saturating_sub(1);
        } else if self.bound.is_some() && self.screen == Screen::Files(ListKind::Font) && self.count > 0 {
            self.cursor = self.font_extra(); // past the font list's "Off" (and the built-in font)
        } else if !self.left.is_empty() {
            // Up from a folder: the bar on it.
            let left = core::mem::take(&mut self.left);
            if let Some(line) =
                (0..self.lines()).find(|&l| self.entry(l).is_some_and(|e| e.as_bytes() == left.as_bytes()))
            {
                self.cursor = line;
            }
        }
        self.scroll();
    }

    /// Something went wrong: shown on the bottom line in `WARN` colours for `ERROR_MS`; the menu stays as it is.
    pub fn error(&mut self, msg: &str) {
        self.font_loading = None;
        self.error.clear();
        for c in msg.chars() {
            if self.error.push(c).is_err() {
                break;
            }
        }
        self.error_since = self.now_ms;
    }

    fn close(&mut self) -> Option<Action> {
        self.open = false;
        Some(Action::Closed)
    }

    /// The file list shows an archive's entries (its folder is `archive:`).
    fn in_archive(&self) -> bool {
        matches!(self.screen, Screen::Files(_)) && self.folder.ends_with(':')
    }

    fn back(&mut self) -> Option<Action> {
        match self.screen {
            Screen::Main => self.close(),
            // Back goes up a folder, as Backspace, until the list's top (the GFX Pack's buttons have no Backspace:
            // the owner couldn't get from a server back to *Internet radio*); there it leaves.
            Screen::Files(kind)
                if (self.in_archive() || !self.list_top()) && (kind == ListKind::Net || self.card == CardState::In) =>
            {
                self.up_folder()
            }
            Screen::Files(kind) => {
                self.screen = Screen::Main;
                let item = match kind {
                    ListKind::Play => Item::PlayFile,
                    ListKind::Font => Item::SoundFont,
                    ListKind::Net => Item::Source,
                };
                self.cursor = self.item_index(item);
                None
            }
            Screen::Settings => {
                self.screen = Screen::Main;
                self.cursor = self.item_index(Item::Settings);
                None
            }
        }
    }

    /// What the menu just started or stopped, trusted over the firmware's snapshot for `PLAYING_HOLD_MS`.
    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.playing_until = self.now_ms.wrapping_add(PLAYING_HOLD_MS);
    }

    /// Space, and a button's `MenuAction::StopStart`: stops what plays, or plays the last again (nothing yet: the
    /// generator).
    fn space(&mut self) -> Option<Action> {
        if self.playing {
            self.set_playing(false);
            return Some(Action::Stop);
        }
        let first = if self.source.is_generator() && (self.font_loaded || !self.source.needs_font()) {
            self.source
        } else {
            Source::GenEngines
        };
        let action = match self.last.unwrap_or(first) {
            Source::File if !self.last_file.is_empty() => Action::Play(self.last_file.clone()),
            Source::Network => Action::NetAgain,
            Source::File => return None,
            s => Action::Start(s),
        };
        self.set_playing(true);
        Some(action)
    }

    /// The main screen's items for the source on the Source row.
    fn items(&self) -> ([Item; ITEMS.len()], usize) {
        let mut out = [Item::Source; ITEMS.len()];
        let mut n = 0;
        let drums = self.source == Source::Drums;
        for &i in ITEMS.iter().filter(|&&i| {
            (self.source.is_generator() || !generator_only(i))
                && (drums || !drums_only(i))
                && !(drums && matches!(i, Item::NewTrack | Item::NextSection))
                && (i != Item::GenDrums || self.source == Source::GenEngines)
        }) {
            if let Some(slot) = out.get_mut(n) {
                *slot = i;
                n += 1;
            }
        }
        (out, n)
    }

    fn item_index(&self, item: Item) -> usize {
        let (items, n) = self.items();
        items
            .get(..n)
            .and_then(|i| i.iter().position(|&x| x == item))
            .unwrap_or(0)
    }

    /// The highlighted line as one word for Morse (UI-13, SPEC §15.6): an item's or a setting's name, or a file
    /// list's entry; `None` with the menu closed.
    pub fn morse_item(&self) -> Option<&str> {
        if !self.open {
            return None;
        }
        match self.screen {
            Screen::Main => self.current_item().map(item_word),
            Screen::Settings => SETTING_ROWS.get(self.cursor).map(|&r| setting_word(r)),
            Screen::Files(_) => Some(self.entry(self.cursor).map_or(
                if self.builtin_line() && self.cursor == 0 {
                    "Builtin"
                } else {
                    "Off"
                },
                |n| core::str::from_utf8(n.as_bytes()).unwrap_or(""),
            )),
        }
    }

    fn current_item(&self) -> Option<Item> {
        let (items, n) = self.items();
        items.get(..n)?.get(self.cursor).copied()
    }

    /// Lines on the current screen.
    fn lines(&self) -> usize {
        match self.screen {
            Screen::Main => self.items().1,
            Screen::Settings => SETTING_ROWS.len(),
            Screen::Files(ListKind::Play | ListKind::Net) => self.count,
            Screen::Files(ListKind::Font) => self.count + self.font_extra(),
        }
    }

    /// The font list shows the built-in font on its first line (PLAN M10.7): the firmware has one, and the list is at
    /// its top (its start folder), or there is no card (nothing else to pick).
    fn builtin_line(&self) -> bool {
        self.screen == Screen::Files(ListKind::Font)
            && !self.builtin.is_empty()
            && (self.card != CardState::In || self.folder == self.start_folder())
    }

    /// The font list's lines before its entries: the built-in font (`builtin_line`) and "Off".
    fn font_extra(&self) -> usize {
        1 + usize::from(self.builtin_line())
    }

    /// The file list entry on list line `line` (None for the built-in font and "Off" in the font list).
    fn entry(&self, line: usize) -> Option<&Name> {
        let i = match self.screen {
            Screen::Files(ListKind::Font) => line.checked_sub(self.font_extra())?,
            _ => line,
        };
        self.entries.get(..self.count)?.get(i)
    }

    fn move_bar(&mut self, delta: isize, wrap: bool) -> Option<Action> {
        let lines = self.lines();
        if lines == 0 {
            self.cursor = 0;
            return None;
        }
        let last = (lines - 1).cast_signed();
        let to = self.cursor.cast_signed().saturating_add(delta);
        let wraps = wrap && self.screen_is_menu();
        let to = if wraps && to < 0 {
            last
        } else if wraps && to > last {
            0
        } else {
            to.clamp(0, last)
        };
        self.cursor = to.cast_unsigned();
        self.scroll();
        None
    }

    fn screen_is_menu(&self) -> bool {
        matches!(self.screen, Screen::Main | Screen::Settings)
    }

    fn scroll(&mut self) {
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + LIST_ROWS {
            self.top = self.cursor + 1 - LIST_ROWS;
        }
    }

    /// Left/Right on the bar's value.
    fn change(&mut self, dir: i32, step: i32) -> Option<Action> {
        match self.screen {
            Screen::Main => {
                let field = match self.current_item()? {
                    Item::Source => {
                        self.source = cycle(&Source::ALL, self.source, dir as isize);
                        return None;
                    }
                    Item::Style => {
                        self.style = cycle(&StyleId::ALL, self.style, dir as isize);
                        return Some(Action::SetStyle(self.style));
                    }
                    Item::Tempo => {
                        let (lo, hi) = tempo_range(&self.mood, self.style);
                        let width = i32::from(hi.saturating_sub(lo));
                        let d = if step == 1 { 1 } else { 2 };
                        let lo = clamp_i32(
                            i32::from(lo) + dir * d,
                            i32::from(TEMPO_MIN),
                            i32::from(TEMPO_MAX) - width,
                        );
                        self.mood.tempo_min = u8::try_from(lo).unwrap_or(TEMPO_MIN);
                        self.mood.tempo_max = u8::try_from(lo + width).unwrap_or(TEMPO_MAX);
                        return Some(Action::SetMood(self.mood));
                    }
                    Item::GenDrums => return Some(Action::Drum(DrumAction::GenKit)),
                    Item::Kit => return Some(Action::Drum(DrumAction::KitStep(dir.signum() as i8))),
                    Item::Bank => return Some(Action::Drum(DrumAction::BankStep(dir.signum() as i8))),
                    Item::Pattern | Item::Chain | Item::DrumTempo | Item::Swing => {
                        return self.change_drum(dir, step);
                    }
                    Item::Energy => &mut self.mood.energy,
                    Item::Chaos => &mut self.mood.chaos,
                    Item::Darkness => &mut self.mood.darkness,
                    Item::Density => &mut self.mood.density,
                    _ => return None,
                };
                *field = u8::try_from(clamp_i32(i32::from(*field) + dir * step, 0, 100)).unwrap_or(0);
                Some(Action::SetMood(self.mood))
            }
            Screen::Settings => {
                let d = dir as isize;
                let s = match SETTING_ROWS.get(self.cursor)? {
                    SettingRow::Display => Setting::Display(cycle(&DisplayMode::ALL, self.display, d)),
                    SettingRow::Pause => Setting::PauseForMenu(cycle(&PauseMode::ALL, self.pause, d)),
                    SettingRow::Voices => {
                        let v = clamp_i32(i32::from(self.voices) + dir * step, 1, i32::from(FONT_VOICES_MAX));
                        Setting::FontVoices(u8::try_from(v).unwrap_or(1))
                    }
                    SettingRow::Speaker => Setting::Speaker(cycle(&SpeakerMode::ALL, self.speaker, d)),
                    SettingRow::SidChips => Setting::SidChips(3 - self.sid_chips.clamp(1, 2)),
                    SettingRow::SidModel => Setting::Sid8580(!self.sid_8580),
                    SettingRow::Morse => Setting::Morse(cycle(&MorseLevel::ALL, self.morse, d)),
                };
                self.set_setting(s);
                Some(Action::Setting(s))
            }
            // Left inside an archive: back to its folder.
            Screen::Files(_) if dir < 0 && self.in_archive() => self.up_folder(),
            Screen::Files(_) => None,
        }
    }

    /// Left/Right on the drum machine's number rows: pattern and chain step by one and wrap, tempo by 5 (Shift: 1),
    /// swing by 1; each change is sent at once.
    fn change_drum(&mut self, dir: i32, step: i32) -> Option<Action> {
        use crate::kit::play::{SWING_MAX, SWING_MIN, TEMPO_MAX, TEMPO_MIN};
        let item = self.current_item()?;
        let d = &mut self.drum;
        let action = match item {
            Item::Pattern => {
                if d.patterns == 0 {
                    return None;
                }
                let n = i32::from(d.patterns);
                d.pattern = (i32::from(d.pattern) + dir.signum()).rem_euclid(n) as u8;
                DrumAction::Pattern(d.pattern)
            }
            Item::Chain => {
                let n = i32::from(d.chains) + 1;
                d.chain = (i32::from(d.chain) + dir.signum()).rem_euclid(n) as u8;
                DrumAction::Chain(d.chain)
            }
            Item::DrumTempo => {
                let bpm = clamp_i32(
                    i32::from(d.bpm) + dir * step,
                    i32::from(TEMPO_MIN),
                    i32::from(TEMPO_MAX),
                );
                d.bpm = u16::try_from(bpm).unwrap_or(TEMPO_MIN);
                DrumAction::Tempo(d.bpm)
            }
            Item::Swing => {
                let s = clamp_i32(
                    i32::from(d.swing) + dir.signum(),
                    i32::from(SWING_MIN),
                    i32::from(SWING_MAX),
                );
                d.swing = u8::try_from(s).unwrap_or(SWING_MIN);
                DrumAction::Swing(d.swing)
            }
            _ => return None,
        };
        self.drum_until = self.now_ms.wrapping_add(PLAYING_HOLD_MS);
        Some(Action::Drum(action))
    }

    fn enter(&mut self) -> Option<Action> {
        match self.screen {
            Screen::Main => match self.current_item()? {
                Item::Source => self.start(self.source),
                Item::NewTrack => Some(Action::NewTrack),
                Item::NextSection => Some(Action::NextSection),
                Item::PlayFile => self.open_list(ListKind::Play),
                Item::SoundFont => {
                    self.font_for = None;
                    self.open_list(ListKind::Font)
                }
                Item::Stop => {
                    self.set_playing(false);
                    Some(Action::Stop)
                }
                Item::Settings => {
                    self.screen = Screen::Settings;
                    self.cursor = 0;
                    None
                }
                Item::Eject => {
                    self.open = false;
                    Some(Action::Eject)
                }
                Item::GenDrums => Some(Action::Drum(DrumAction::GenKit)),
                Item::Kit => Some(Action::Drum(DrumAction::LoadKit)),
                Item::Bank => Some(Action::Drum(DrumAction::LoadBank)),
                Item::Edit => Some(Action::Drum(DrumAction::Edit)),
                Item::Pads => Some(Action::Drum(DrumAction::Pads)),
                _ => None,
            },
            Screen::Settings => match SETTING_ROWS.get(self.cursor)? {
                SettingRow::Voices => None,
                _ => self.change(1, 1),
            },
            Screen::Files(kind) => {
                if self.listing {
                    return None;
                }
                let Some(e) = self.entry(self.cursor).copied() else {
                    if kind == ListKind::Font && self.builtin_line() && self.cursor == 0 {
                        return Some(self.load_builtin(self.font_for));
                    }
                    if kind == ListKind::Font && self.cursor + 1 == self.font_extra() {
                        self.open = false;
                        self.font_loaded = false;
                        return Some(Action::FontOff);
                    }
                    return None;
                };
                if e.cut() {
                    self.error("name too long");
                    return None;
                }
                if e.greyed() {
                    self.error("can't play it: not a format this player reads");
                    return None;
                }
                let Some(mut path) = join(&self.folder, e.as_bytes()) else {
                    self.error("path too long");
                    return None;
                };
                if e.archive() && path.push(':').is_err() {
                    self.error("path too long");
                    return None;
                }
                if e.dir() {
                    self.folder = path.clone();
                    self.start_listing();
                    return Some(self.list_action(path));
                }
                self.open = false;
                match kind {
                    ListKind::Net => {
                        self.last = Some(Source::Network);
                        self.last_file = path.clone();
                        self.set_playing(true);
                        Some(Action::NetPlay(path))
                    }
                    ListKind::Play => {
                        self.last = Some(Source::File);
                        self.last_file = path.clone();
                        self.set_playing(true);
                        Some(Action::Play(path))
                    }
                    ListKind::Font => Some(Action::LoadFont(path)),
                }
            }
        }
    }

    /// Enter on the Source row.
    fn start(&mut self, s: Source) -> Option<Action> {
        if s == Source::File {
            return self.open_list(ListKind::Play);
        }
        if s == Source::Network {
            return self.open_list(ListKind::Net);
        }
        if s.needs_font() && !self.font_loaded {
            // No card but a built-in font (PLAN M10.7, owner): nothing to pick, so it loads by itself.
            if !self.builtin.is_empty() && self.card != CardState::In {
                return Some(self.load_builtin(Some(s)));
            }
            let a = self.open_list(ListKind::Font);
            self.font_for = Some(s);
            return a;
        }
        self.last = Some(s);
        self.set_playing(true);
        self.open = false;
        Some(Action::Start(s))
    }

    /// The built-in font, then `then` (a SoundFont source that needed it): the menu closes, the bottom line says it
    /// loads until the font is in.
    fn load_builtin(&mut self, then: Option<Source>) -> Action {
        self.open = false;
        self.font_for = None;
        self.font_loading = Some(self.now_ms);
        if let Some(s) = then {
            self.last = Some(s);
            self.set_playing(true);
        }
        Action::LoadBuiltinFont(then)
    }

    fn open_list(&mut self, kind: ListKind) -> Option<Action> {
        let folder = match kind {
            ListKind::Play => &self.play_folder,
            ListKind::Font => &self.font_folder,
            ListKind::Net => &self.net_folder,
        };
        self.folder = if !folder.is_empty() {
            folder.clone()
        } else if kind == ListKind::Net {
            root()
        } else {
            self.start_folder()
        };
        self.kind = kind;
        self.screen = Screen::Files(kind);
        self.start_listing();
        if kind != ListKind::Net && self.card != CardState::In {
            // No card to read (owner: a Pico's list waited for ever on "Reading the card..." while its
            // no-card task played a stream): the list says so at once; the font list keeps "Off" and the built-in
            // font.
            self.listing = false;
            return None;
        }
        Some(self.list_action(self.folder.clone()))
    }

    /// The action that lists `path` for the list shown: `NetList` in the *Network* list, else `List`.
    fn list_action(&self, path: Path) -> Action {
        if self.screen == Screen::Files(ListKind::Net) {
            Action::NetList(path)
        } else {
            Action::List(path)
        }
    }

    /// A new folder (or the same one opened again): its first page.
    fn start_listing(&mut self) {
        self.bound = None;
        self.from_end = false;
        self.net_first = 0;
        self.net_total = 0;
        self.page_listing();
    }

    /// Waits for the page set by `bound` and `from_end`.
    fn page_listing(&mut self) {
        self.left.clear();
        self.cursor = 0;
        self.top = 0;
        self.count = 0;
        self.more = false;
        self.prev = if self.kind == ListKind::Net {
            self.net_first > 0
        } else {
            self.bound.is_some() && !self.from_end
        };
        self.net_hidden = false;
        self.listing = true;
    }

    /// The page a key turns to in a file list (`None`: the key moves the bar as usual): Down or Page Down on the
    /// last line with names after the page, the next page; Up or Page Up on the first line with names before it,
    /// the page before; Home or End, the folder's first or last page (when this isn't it; a *Network* folder whose
    /// size the server didn't say has no End).
    fn page_turn(&self, key: Key) -> Option<Turn> {
        if !matches!(self.screen, Screen::Files(_)) || self.listing {
            return None;
        }
        let last = self.cursor + 1 >= self.lines();
        let end_known = self.kind != ListKind::Net || self.net_total > 0;
        match key {
            Key::Down | Key::PageDown if last && self.more => Some(Turn::Next),
            Key::Up | Key::PageUp if self.cursor == 0 && self.prev => Some(Turn::Back),
            Key::Home if self.prev => Some(Turn::First),
            Key::End if self.more && end_known => Some(Turn::Last),
            _ => None,
        }
    }

    /// A *Network* folder's other page (`page_turn`): an index window of the server's order. The next page starts
    /// after the last entry shown; the page before ends before the first; End is the last `MAX_ENTRIES`.
    fn turn_net_page(&mut self, turn: Turn) -> Option<Action> {
        const PAGE: u32 = MAX_ENTRIES as u32;
        let shown = u32::try_from(self.count).unwrap_or(PAGE);
        let (start, count) = match turn {
            Turn::Next => (self.net_first.saturating_add(shown), PAGE),
            Turn::Back => {
                let start = self.net_first.saturating_sub(PAGE);
                (start, self.net_first - start)
            }
            Turn::First => (0, PAGE),
            Turn::Last => (self.net_total.saturating_sub(PAGE), PAGE),
        };
        self.bound = None;
        self.from_end = matches!(turn, Turn::Back | Turn::Last);
        self.net_first = start;
        self.page_listing();
        Some(Action::NetPage {
            path: self.folder.clone(),
            start,
            count,
            from_end: self.from_end,
        })
    }

    /// Lists the folder again for another page (`page_turn`).
    fn turn_page(&mut self, turn: Turn) -> Option<Action> {
        if self.kind == ListKind::Net {
            return self.turn_net_page(turn);
        }
        let page = self.entries.get(..self.count).unwrap_or(&[]);
        let (first, last) = (page.first().copied(), page.last().copied());
        (self.bound, self.from_end) = match turn {
            Turn::Next => (last, false),
            Turn::Back => (first, true),
            Turn::First => (None, false),
            Turn::Last => (None, true),
        };
        self.page_listing();
        Some(self.list_action(self.folder.clone()))
    }

    /// Backspace (and Back below the list's top): the folder above, not above the card's root; the bar lands on the
    /// folder (or archive) just left once the folder above is listed.
    fn up_folder(&mut self) -> Option<Action> {
        if !matches!(self.screen, Screen::Files(_)) {
            return None;
        }
        let up = parent(&self.folder)?;
        let trimmed = self.folder.trim_end_matches('/').trim_end_matches(':');
        // After the last `/` or `:` (a plain loop: `str::rsplit`'s generic code lands in the firmware's RAM).
        let mut from = 0;
        for (i, &b) in trimmed.as_bytes().iter().enumerate() {
            if b == b'/' || b == b':' {
                from = i + 1;
            }
        }
        let name = trimmed.get(from..).unwrap_or("");
        let mut left: String<NAME_MAX> = String::new();
        let _ = left.push_str(name);
        self.folder = up.clone();
        self.start_listing();
        self.left = left;
        Some(self.list_action(up))
    }

    /// The list shows its top, where Back leaves it: `/`, and for card lists also the folder lists
    /// start in (`set_start`).
    fn list_top(&self) -> bool {
        let at = self.folder.trim_end_matches('/');
        at.is_empty()
            || (self.kind != ListKind::Net && !self.start.is_empty() && at == self.start.trim_end_matches('/'))
    }

    /// A letter or digit in a file list: the next entry after the bar starting with it (wrapping).
    fn jump(&mut self, c: u8) {
        if !matches!(self.screen, Screen::Files(_)) {
            return;
        }
        let lines = self.lines();
        let c = c.to_ascii_lowercase();
        for i in 1..=lines {
            let at = (self.cursor + i) % lines;
            let first = self.entry(at).and_then(|e| e.as_bytes().first().copied());
            if first.map(|b| b.to_ascii_lowercase()) == Some(c) {
                self.cursor = at;
                self.scroll();
                return;
            }
        }
    }

    /// Draws the whole screen: the menu if open, and the status lines (rows 27–29) always. When closed every
    /// other row is blank.
    pub fn draw(&self, status: &Status, screen: &mut TextScreen) {
        screen.clear();
        if self.open {
            self.draw_menu(status, screen);
        }
        self.draw_status(status, screen);
    }

    fn bar(&self, screen: &mut TextScreen, row: usize, selected: bool) {
        if selected {
            screen.set_colour(row, BAR);
            screen.put(row, 1, b">");
        }
    }

    fn draw_menu(&self, status: &Status, screen: &mut TextScreen) {
        let mut line: String<COLS> = String::new();
        screen.set_colour(0, TITLE);
        screen.put(0, 1, b"pico2plus-synth");
        match self.screen {
            Screen::Main => {
                let _ = write!(line, "{}", self.source.short());
                if self.source.is_generator() {
                    let _ = write!(line, " - {}", style_name(self.style));
                }
            }
            Screen::Files(ListKind::Play) => {
                let _ = line.push_str("Play a file");
            }
            Screen::Files(ListKind::Font) => {
                let _ = line.push_str("SoundFont");
            }
            Screen::Files(ListKind::Net) => {
                let _ = line.push_str("Network");
            }
            Screen::Settings => {
                let _ = line.push_str("Settings");
            }
        }
        let _ = line.push(' ');
        screen.put_right(0, line.as_bytes());
        match self.screen {
            Screen::Main => self.draw_main(status, screen),
            Screen::Files(kind) => self.draw_files(kind, screen),
            Screen::Settings => self.draw_settings(screen),
        }
    }

    /// A main-screen item's label, value and hint (the 80 × 30 screen's; the 21 × 8 one cuts them).
    fn item_text(&self, item: Item, status: &Status) -> (&'static str, String<COLS>, &'static str) {
        let mut value: String<COLS> = String::new();
        let (label, hint): (&'static str, &'static str) = match item {
            Item::Source => {
                let _ = value.push_str(self.source.name());
                ("Source", "")
            }
            Item::Style => {
                let _ = value.push_str(style_name(self.style));
                ("Style", "")
            }
            Item::Energy => {
                let _ = write!(value, "{}", self.mood.energy);
                ("Energy", "")
            }
            Item::Chaos => {
                let _ = write!(value, "{}", self.mood.chaos);
                ("Chaos (temperature)", "")
            }
            Item::Darkness => {
                let _ = write!(value, "{}", self.mood.darkness);
                ("Darkness", "")
            }
            Item::Density => {
                let _ = write!(value, "{}", self.mood.density);
                ("Density", "")
            }
            Item::Tempo => {
                let (lo, hi) = tempo_range(&self.mood, self.style);
                let _ = write!(value, "{lo}-{hi} BPM");
                ("Tempo", "")
            }
            Item::GenDrums => {
                let d = &status.drum;
                kit_value(item, status, false, &mut value);
                ("Drums", if d.gen_kit { "Enter: own" } else { "Enter: kit" })
            }
            Item::Kit => {
                kit_value(item, status, false, &mut value);
                ("Kit", if status.drum.loading { "loading..." } else { "" })
            }
            Item::Bank => {
                let d = &status.drum;
                let pick = !d.bank_pick.is_empty() && d.bank_pick != d.bank;
                let _ = value.push_str(if pick { d.bank_pick.as_str() } else { d.bank.as_str() });
                ("Bank", "")
            }
            Item::Pattern => {
                if self.drum.patterns == 0 {
                    let _ = value.push_str("(none)");
                } else {
                    let _ = write!(value, "{}/{}", u16::from(self.drum.pattern) + 1, self.drum.patterns);
                    if self.drum.pattern == status.drum.pattern {
                        let _ = write!(value, "  {}", status.drum.pattern_name);
                    }
                }
                ("Pattern", "")
            }
            Item::Chain => {
                if self.drum.chain == 0 {
                    let _ = value.push_str("off");
                } else {
                    let _ = write!(value, "{}/{}", self.drum.chain, self.drum.chains);
                    if self.drum.chain == status.drum.chain {
                        let _ = write!(value, "  {}", status.drum.chain_name);
                    }
                }
                ("Chain", "")
            }
            Item::DrumTempo => {
                let _ = write!(value, "{} BPM", self.drum.bpm);
                ("Tempo", "")
            }
            Item::Swing => {
                let _ = write!(value, "{} %", self.drum.swing);
                ("Swing", "")
            }
            Item::Edit => ("Edit...", "grid"),
            Item::Pads => ("Pads...", "keys"),
            Item::NewTrack => ("New track", "N"),
            Item::NextSection => ("Next section", "S"),
            Item::PlayFile => {
                let f = if self.play_folder.is_empty() {
                    self.start_folder()
                } else {
                    self.play_folder.clone()
                };
                let _ = value.push_str(&f);
                ("Play a file...", "")
            }
            Item::SoundFont => {
                // The built-in font loaded, or the one a SoundFont source loads by itself (no card; owner):
                // "(built in)".
                let built_in = crate::sounds::is_builtin_font(&status.font)
                    || (status.font.is_empty() && !self.builtin.is_empty() && self.card != CardState::In);
                let f = if built_in {
                    "(built in)"
                } else if status.font.is_empty() {
                    "(none)"
                } else {
                    &status.font
                };
                let _ = value.push_str(f);
                ("SoundFont...", "")
            }
            Item::Stop => ("Stop", "Space"),
            Item::Settings => ("Settings...", ""),
            Item::Eject if self.card == CardState::Ejected => ("Take the card back", ""),
            Item::Eject => ("Eject the card", ""),
        };
        (label, value, hint)
    }

    fn draw_main(&self, status: &Status, screen: &mut TextScreen) {
        let (items, n) = self.items();
        for (i, &item) in items.iter().take(n).enumerate() {
            let row = FIRST_ITEM_ROW + i;
            self.bar(screen, row, i == self.cursor);
            let (label, value, hint) = self.item_text(item, status);
            screen.put(row, 3, label.as_bytes());
            // A kit or bank shown but not loaded: `*` before it and what loads it after it (SPEC §16.8).
            let mut col = VALUE_COL;
            if self.pick_pending(item, status) {
                col += screen.put(row, col, b"*");
            }
            col += screen.put(row, col, value.as_bytes());
            if self.pick_pending(item, status) && !status.drum.loading {
                screen.put(row, col, b" (Enter loads)");
            }
            screen.put_right(row, hint.as_bytes());
        }
        let help: &[u8] = match self.current_item() {
            Some(Item::Kit) => b"Left/Right choose a kit, Enter/select loads it  Up/Down move  Esc back",
            Some(Item::Bank) => b"Left/Right choose a bank, Enter/select loads it  Up/Down move  Esc back",
            _ => b"Up/Down move  Left/Right change (Shift: by 1)  Enter pick  Esc back",
        };
        screen.put(HELP_ROW, 1, help);
    }

    /// The drum machine's Kit or Bank row shows a kit or bank that isn't the loaded one (Left/Right only shows;
    /// Enter loads it, SPEC §16.8).
    fn pick_pending(&self, item: Item, status: &Status) -> bool {
        let d = &status.drum;
        match item {
            Item::Kit => !d.kit_pick.is_empty() && d.kit_pick != d.kit,
            Item::Bank => !d.bank_pick.is_empty() && d.bank_pick != d.bank,
            _ => false,
        }
    }

    fn draw_files(&self, kind: ListKind, screen: &mut TextScreen) {
        let net = kind == ListKind::Net;
        let n = screen.put(1, 1, if net { b"Network " } else { b"Folder " });
        screen.put(1, 1 + n, self.folder.as_bytes());
        let lines = self.lines();
        if self.listing {
            if net && self.net_top() && self.net_state.link == NetLink::Joining {
                screen.put(LIST_ROW, 3, self.net_state.joining_line().as_bytes());
            } else {
                let text: &[u8] = if net {
                    b"Asking the network..."
                } else {
                    b"Reading the card..."
                };
                screen.put(LIST_ROW, 3, text);
            }
        } else {
            for i in 0..LIST_ROWS {
                let line = self.top + i;
                if line >= lines {
                    break;
                }
                let row = LIST_ROW + i;
                self.bar(screen, row, line == self.cursor);
                match self.entry(line) {
                    Some(e) => {
                        if e.greyed() && line != self.cursor {
                            screen.set_colour(row, GREYED_COLOUR);
                        }
                        let n = screen.put(row, 3, e.as_bytes());
                        if e.dir() {
                            screen.put(row, 3 + n, b"/");
                        }
                    }
                    None if self.builtin_line() && line == 0 => {
                        let mut text: String<COLS> = String::new();
                        let _ = write!(text, "Built-in font ({})", self.builtin);
                        screen.put(row, 3, text.as_bytes());
                    }
                    None => {
                        screen.put(row, 3, b"Off (synth engines)");
                    }
                }
            }
            if self.count == 0 && net && self.net_top() {
                // Why the top is empty, and what to do.
                let mut row = LIST_ROW;
                self.net_state.empty_lines(false, &mut |text| {
                    screen.put(row, 3, text);
                    row += 1;
                });
            } else if self.count == 0 && !(kind == ListKind::Font && self.builtin_line() && self.card != CardState::In)
            {
                // (Without a card the built-in font is all the font list has: no "(no card)" under it.)
                let row = if kind == ListKind::Font {
                    LIST_ROW + self.font_extra()
                } else {
                    LIST_ROW
                };
                let text: &[u8] = match self.card {
                    _ if net => b"(nothing here)",
                    CardState::In => b"(no files here)",
                    CardState::Out => b"(no card)",
                    CardState::Ejected => b"(card ejected: safe to remove)",
                };
                screen.put(row, 3, text);
            }
            if self.prev && self.top == 0 {
                screen.put(LIST_ROW - 1, 3, b"(more above: Up)");
            }
            if (self.more || self.net_hidden) && self.top + LIST_ROWS >= lines {
                let text: &[u8] = if self.more {
                    b"(more below: Down)"
                } else {
                    b"(more not shown)"
                };
                screen.put(MORE_ROW, 3, text);
            }
        }
        screen.put(
            HELP_ROW,
            1,
            b"Up/Down move  Enter open  Backspace up a folder  a-z jump  Esc back",
        );
    }

    /// A setting's label and value (the 80 × 30 screen's).
    fn setting_text(&self, row: SettingRow) -> (&'static str, String<COLS>) {
        let mut value: String<COLS> = String::new();
        let label = match row {
            SettingRow::Display => {
                let _ = value.push_str(self.display.name());
                "Display"
            }
            SettingRow::Pause => {
                let _ = value.push_str(self.pause.name());
                "Pause for menu"
            }
            SettingRow::Voices => {
                let _ = write!(value, "{}", self.voices);
                "SoundFont voices"
            }
            SettingRow::Speaker => {
                let _ = value.push_str(self.speaker.name());
                "Speaker"
            }
            SettingRow::SidChips => {
                let _ = write!(value, "{}", self.sid_chips);
                "SID chips"
            }
            SettingRow::SidModel => {
                let _ = value.push_str(if self.sid_8580 { "8580" } else { "6581" });
                "SID model"
            }
            SettingRow::Morse => {
                let _ = value.push_str(self.morse.name());
                self.lamp.setting_label()
            }
        };
        (label, value)
    }

    fn draw_settings(&self, screen: &mut TextScreen) {
        for (i, row) in SETTING_ROWS.iter().enumerate() {
            let r = FIRST_ITEM_ROW + i;
            self.bar(screen, r, i == self.cursor);
            let (label, value) = self.setting_text(*row);
            screen.put(r, 3, label.as_bytes());
            screen.put(r, VALUE_COL, value.as_bytes());
        }
        screen.put(HELP_ROW, 1, b"Up/Down move  Left/Right/Enter change  Esc back");
    }

    fn draw_status(&self, status: &Status, screen: &mut TextScreen) {
        let mut line: String<COLS> = String::new();
        match status.playing {
            None => {
                let _ = line.push_str(" Stopped");
            }
            Some(Source::File) => {
                let _ = write!(line, " > File  {}", status.file);
                if status.paused {
                    let _ = line.push_str("  paused");
                }
            }
            Some(s) if s.is_generator() => {
                let _ = write!(
                    line,
                    " > {}  {}  track {:08x}  bar {}/{}",
                    s.short(),
                    style_name(status.style),
                    status.track,
                    status.bar,
                    status.bars
                );
                if let Some(sec) = status.section {
                    let _ = write!(line, "  {}", section_name(sec));
                }
                let _ = write!(line, "  {} BPM", status.bpm);
            }
            Some(Source::Network) => {
                let _ = write!(line, " > Network  {}", status.file);
                if status.paused {
                    let _ = line.push_str("  paused");
                }
            }
            Some(Source::Drums) => {
                let d = &status.drum;
                let _ = write!(
                    line,
                    " > Drum machine  {}  {} ({}/{})",
                    crate::kit::load::kit_shown(&d.kit, false),
                    d.pattern_name,
                    u16::from(d.pattern) + 1,
                    d.patterns
                );
                if d.chain != 0 {
                    let _ = write!(line, "  chain {}", d.chain_name);
                }
                let _ = write!(line, "  {} BPM  swing {}%", d.bpm, d.swing);
            }
            Some(s) => {
                let _ = write!(line, " > {}", s.short());
            }
        }
        screen.set_colour(STATUS_ROW, STATUS);
        screen.put(STATUS_ROW, 0, line.as_bytes());

        line.clear();
        let _ = write!(
            line,
            " core 0 {}%  core 1 {}%  late {}",
            status.core0_pct, status.core1_pct, status.late_blocks
        );
        if !status.font.is_empty() {
            let _ = write!(line, "  font {}", status.font);
        }
        screen.set_colour(STATUS_ROW + 1, STATUS);
        screen.put(STATUS_ROW + 1, 0, line.as_bytes());

        let last = STATUS_ROW + 2;
        if self.error.is_empty() && self.font_loading.is_some() {
            screen.set_colour(last, STATUS);
            screen.put(last, 1, FONT_LOADING_TEXT.as_bytes());
        } else if self.error.is_empty() {
            screen.set_colour(last, STATUS);
            let hints: &[u8] = if self.open {
                b"F12 close   Space stop/start "
            } else {
                b"F12 menu   N new track   S next section   Space stop/start "
            };
            screen.put_right(last, hints);
            let room = COLS.saturating_sub(hints.len() + 3);
            screen.put(last, 1, fit_words(status.version, room).as_bytes());
        } else {
            screen.set_colour(last, WARN);
            screen.put(last, 1, self.error.as_bytes());
        }
    }
}

/// `text` if it has at most `room` bytes, else its words that fit (cut before a space; nothing if none fits).
fn fit_words(text: &str, room: usize) -> &str {
    if text.len() <= room {
        return text;
    }
    let head = text.get(..=room).unwrap_or("");
    head.rfind(' ').and_then(|i| text.get(..i)).unwrap_or("")
}

/// The Gen drums and Kit rows' value (`short`: the LCD's form): a built-in kit is marked (`kit::load::kit_shown`,
/// owner).
fn kit_value(item: Item, status: &Status, short: bool, value: &mut String<COLS>) {
    use crate::kit::load::kit_shown;
    let d = &status.drum;
    let pick = item == Item::Kit && !d.kit_pick.is_empty() && d.kit_pick != d.kit;
    let _ = match item {
        Item::GenDrums if !d.gen_kit => value.write_str("own"),
        Item::GenDrums if d.kit.is_empty() => value.write_str("kit (none: dm kit)"),
        Item::Kit if pick => write!(value, "{}", kit_shown(&d.kit_pick, short)),
        Item::Kit if d.kit.is_empty() => value.write_str("(none: pick one)"),
        _ => write!(value, "{}", kit_shown(&d.kit, short)),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::text::ROWS;

    const NO: Mods = Mods {
        shift: false,
        ctrl: false,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
    };

    fn press(m: &mut Menu, k: Key) -> Option<Action> {
        m.key(k, NO)
    }

    fn opened() -> Menu {
        let mut m = Menu::new();
        assert_eq!(press(&mut m, Key::F12), Some(Action::Opened));
        m
    }

    fn path(s: &str) -> Path {
        let mut p = Path::new();
        p.push_str(s).unwrap();
        p
    }

    fn row_text(s: &TextScreen, row: usize) -> std::string::String {
        s.cells[row].iter().map(|&c| char::from(c & 0x7F)).collect()
    }

    fn screen_has(s: &TextScreen, text: &str) -> bool {
        (0..ROWS).any(|r| row_text(s, r).contains(text))
    }

    /// Back until the main screen, each folder on the way listed empty (Back goes up a folder below the list's top).
    fn leave_list(m: &mut Menu) {
        for _ in 0..12 {
            let kind = m.kind;
            match press(m, Key::Escape) {
                Some(Action::List(p)) => list(m, &p, kind, &[]),
                Some(Action::NetList(p)) => list(m, &p, ListKind::Net, &[]),
                _ => {}
            }
            if !matches!(m.screen, Screen::Files(_)) {
                return;
            }
        }
        panic!("Back never left the list");
    }

    /// Moves the bar on the main screen to `label`'s row.
    fn bar_to(m: &mut Menu, label: &str) {
        let mut s = TextScreen::new();
        for _ in 0..20 {
            m.draw(&Status::default(), &mut s);
            let row = FIRST_ITEM_ROW + m.cursor;
            if row_text(&s, row)[3..].starts_with(label) {
                return;
            }
            press(m, Key::Down);
        }
        panic!("no row {label}");
    }

    fn list(m: &mut Menu, folder: &str, kind: ListKind, names: &[(&str, bool)]) {
        m.begin_listing(folder, kind);
        for &(n, d) in names {
            m.add(n, d);
        }
        m.end_listing();
    }

    fn names(m: &Menu) -> std::vec::Vec<std::string::String> {
        m.entries[..m.count]
            .iter()
            .map(|e| std::string::String::from_utf8(e.as_bytes().to_vec()).unwrap())
            .collect()
    }

    // REQ: UI-8
    #[test]
    fn opening_and_closing() {
        let mut m = Menu::new();
        assert!(!m.is_open());
        assert_eq!(press(&mut m, Key::Up), None);
        assert_eq!(press(&mut m, Key::F12), Some(Action::Opened));
        assert!(m.is_open());
        assert_eq!(press(&mut m, Key::F12), Some(Action::Closed));
        assert!(!m.is_open());
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Opened));
        assert_eq!(press(&mut m, Key::Escape), Some(Action::Closed));
        assert!(!m.is_open());
        // Closed: n, s and Space do their thing without opening.
        assert_eq!(press(&mut m, Key::Char(b'n')), Some(Action::NewTrack));
        assert_eq!(press(&mut m, Key::Char(b'S')), Some(Action::NextSection));
        assert_eq!(
            press(&mut m, Key::Char(b' ')),
            Some(Action::Start(Source::GenEngines)),
            "nothing played yet"
        );
        assert!(!m.is_open());
        // Escape from a sub-screen goes back, not out.
        press(&mut m, Key::F12);
        bar_to(&mut m, "Settings...");
        press(&mut m, Key::Enter);
        assert_eq!(press(&mut m, Key::Escape), None);
        assert!(m.is_open());
        assert_eq!(m.screen, Screen::Main);
    }

    // REQ: UI-8
    #[test]
    fn bar_moves_and_wraps_on_the_main_screen_only() {
        let mut m = opened();
        assert_eq!(m.cursor, 0);
        press(&mut m, Key::Up);
        // 14: the generator's rows include Drums (SPEC §16.12).
        assert_eq!(m.cursor, 14, "wraps to the last item (Eject)");
        press(&mut m, Key::Down);
        assert_eq!(m.cursor, 0, "wraps to the first");
        press(&mut m, Key::End);
        assert_eq!(m.cursor, 14);
        press(&mut m, Key::Home);
        assert_eq!(m.cursor, 0);
        press(&mut m, Key::Down);
        press(&mut m, Key::Down);
        assert_eq!(m.cursor, 2);

        // A list doesn't wrap; PageDown moves a page.
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        let many: std::vec::Vec<std::string::String> = (0..40).map(|i| std::format!("f{i:02}.mid")).collect();
        m.begin_listing("/", ListKind::Play);
        for n in &many {
            m.add(n, false);
        }
        m.end_listing();
        press(&mut m, Key::Up);
        assert_eq!(m.cursor, 0);
        press(&mut m, Key::PageDown);
        assert_eq!(m.cursor, LIST_ROWS);
        assert_eq!(m.top, 1, "scrolled to keep the bar on screen");
        press(&mut m, Key::End);
        assert_eq!(m.cursor, 39);
        press(&mut m, Key::Down);
        assert_eq!(m.cursor, 39);
    }

    // REQ: UI-8
    #[test]
    fn space_starts_again_what_played_whatever_started_it() {
        // Nothing yet: the generator.
        let mut m = Menu::new();
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Start(Source::GenEngines)));
        // Started at power-up, or from the console.
        for (source, again) in [
            (Source::GenSid, Action::Start(Source::GenSid)),
            (Source::Drums, Action::Start(Source::Drums)),
            (Source::Network, Action::NetAgain),
        ] {
            let mut m = Menu::new();
            let playing = Status {
                playing: Some(source),
                ..Status::default()
            };
            m.tick(&playing, 5000);
            assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Stop));
            m.tick(&Status::default(), 5000 + 2 * PLAYING_HOLD_MS);
            assert_eq!(press(&mut m, Key::Char(b' ')), Some(again));
        }
    }

    // REQ: UI-8
    #[test]
    fn space_trusts_its_own_toggle_until_the_firmware_catches_up() {
        let mut m = opened();
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Start(Source::GenEngines)));
        // The generator takes a moment to start: the next snapshot still says nothing plays.
        m.tick(&Status::default(), 100);
        assert_eq!(
            press(&mut m, Key::Char(b' ')),
            Some(Action::Stop),
            "stops what was just started"
        );
        // And the other way: a snapshot right after the stop still says it plays.
        let playing = Status {
            playing: Some(Source::GenEngines),
            ..Status::default()
        };
        m.tick(&playing, 200);
        assert_eq!(
            press(&mut m, Key::Char(b' ')),
            Some(Action::Start(Source::GenEngines)),
            "starts again"
        );
        // Once the hold is over, the firmware's word counts again.
        m.tick(&Status::default(), 200 + PLAYING_HOLD_MS);
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Start(Source::GenEngines)));
    }

    // REQ: UI-8
    #[test]
    fn source_changes_and_start() {
        let mut m = opened();
        assert_eq!(press(&mut m, Key::Left), None);
        assert_eq!(
            m.source,
            Source::Drums,
            "wraps (the drum machine is the last source, after File)"
        );
        press(&mut m, Key::Left);
        assert_eq!(m.source, Source::File);
        press(&mut m, Key::Right);
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::GenEngines);
        press(&mut m, Key::Right);
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::GenSid);
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::LiveEngines);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Start(Source::LiveEngines)));
        assert!(!m.is_open(), "starting closes the menu");
        // Space stops, then starts the last source again.
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Stop));
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Start(Source::LiveEngines)));
        // File as a source opens the play list.
        press(&mut m, Key::F12);
        press(&mut m, Key::Right);
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::LiveSid);
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::Network, "Network comes before File");
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::File);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        assert_eq!(m.screen, Screen::Files(ListKind::Play));
    }

    // REQ: UI-8
    #[test]
    fn mood_values_clamp_and_send_set_mood_with_the_right_field() {
        let mut m = opened();
        let start = m.mood;
        bar_to(&mut m, "Energy");
        let mut last = None;
        for _ in 0..10 {
            last = press(&mut m, Key::Right);
        }
        let want = Mood { energy: 100, ..start };
        assert_eq!(last, Some(Action::SetMood(want)));
        assert_eq!(
            m.key(Key::Left, SHIFT),
            Some(Action::SetMood(Mood { energy: 99, ..start }))
        );
        bar_to(&mut m, "Chaos (temperature)");
        press(&mut m, Key::Left);
        assert_eq!(m.mood.chaos, start.chaos - 5);
        for _ in 0..30 {
            press(&mut m, Key::Left);
        }
        assert_eq!(m.mood.chaos, 0);
        assert_eq!(m.mood.energy, 99, "other fields untouched");
        bar_to(&mut m, "Darkness");
        press(&mut m, Key::Right);
        assert_eq!(m.mood.darkness, start.darkness + 5);
        bar_to(&mut m, "Density");
        assert_eq!(
            press(&mut m, Key::Left),
            Some(Action::SetMood(Mood {
                energy: 99,
                chaos: 0,
                darkness: start.darkness + 5,
                density: start.density - 5,
                ..start
            }))
        );
        bar_to(&mut m, "Style");
        assert_eq!(press(&mut m, Key::Right), Some(Action::SetStyle(StyleId::Techno)));
        assert_eq!(press(&mut m, Key::Left), Some(Action::SetStyle(StyleId::House)));
        // Wraps to the last style (Acid until PLAN M9.1 added styles after it).
        let last = StyleId::ALL[StyleId::ALL.len() - 1];
        assert_eq!(press(&mut m, Key::Left), Some(Action::SetStyle(last)));
    }

    // REQ: UI-8
    #[test]
    fn tempo_moves_both_ends_and_stays_in_60_to_200() {
        let mut m = opened();
        bar_to(&mut m, "Tempo");
        let (lo, hi) = StyleId::House.style().tempo;
        assert_eq!(
            press(&mut m, Key::Right),
            Some(Action::SetMood(Mood {
                tempo_min: lo + 2,
                tempo_max: hi + 2,
                ..Mood::default()
            }))
        );
        for _ in 0..100 {
            press(&mut m, Key::Right);
        }
        assert_eq!((m.mood.tempo_min, m.mood.tempo_max), (200 - (hi - lo), 200));
        for _ in 0..100 {
            press(&mut m, Key::Left);
        }
        assert_eq!((m.mood.tempo_min, m.mood.tempo_max), (60, 60 + (hi - lo)));
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, &std::format!("60-{} BPM", 60 + (hi - lo))));
    }

    // REQ: UI-8
    #[test]
    fn generator_rows_hidden_for_files_and_live_midi() {
        let mut m = opened();
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "Energy") && screen_has(&s, "Tempo"));
        press(&mut m, Key::Left);
        press(&mut m, Key::Left);
        assert_eq!(m.source, Source::File);
        m.draw(&Status::default(), &mut s);
        for hidden in ["Style", "Energy", "Chaos", "Darkness", "Density", "Tempo"] {
            assert!(!screen_has(&s, hidden), "{hidden} shown for files");
        }
        assert!(screen_has(&s, "Play a file..."));
        assert_eq!(
            m.items().1,
            8,
            "Source, Play a file, SoundFont, New track, Next section, Stop, Settings, Eject"
        );
        press(&mut m, Key::Up);
        assert_eq!(m.cursor, 7, "wraps over the shorter list");
    }

    // REQ: UI-13
    #[test]
    fn morse_item_names_the_highlighted_line_in_one_word() {
        let m = Menu::new();
        assert_eq!(m.morse_item(), None, "closed");
        let mut m = opened();
        assert_eq!(m.morse_item(), Some("Source"));
        bar_to(&mut m, "Play a file...");
        assert_eq!(m.morse_item(), Some("Play"));
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Play, &[("My Song.mid", false), ("songs", true)]);
        assert_eq!(m.morse_item(), Some("songs"), "folders first");
        press(&mut m, Key::Down);
        assert_eq!(m.morse_item(), Some("My Song.mid"));
        press(&mut m, Key::Escape);
        bar_to(&mut m, "Settings...");
        press(&mut m, Key::Enter);
        assert_eq!(m.morse_item(), Some("Display"));
        press(&mut m, Key::Up);
        assert_eq!(m.morse_item(), Some("Morse"));
        press(&mut m, Key::F12);
        assert_eq!(m.morse_item(), None, "closed again");
    }

    // REQ: UI-8
    #[test]
    fn file_list_filtered_folders_first_sorted_ignoring_case() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(
            &mut m,
            "/",
            ListKind::Play,
            &[
                ("zeta.MOD", false),
                ("readme.txt", false),
                ("Beta.mid", false),
                ("songs", true),
                ("alpha.sid", false),
                (".hidden.mid", false),
                ("Albums", true),
                ("noext", false),
                ("x.mp3", false),
                ("font.sf2", false),
                ("y.OGG", false),
                ("z.Flac", false),
                ("z.wav", false),
            ],
        );
        assert_eq!(
            names(&m),
            [
                "Albums",
                "songs",
                "alpha.sid",
                "Beta.mid",
                "x.mp3",
                "y.OGG",
                "z.Flac",
                "z.wav",
                "zeta.MOD"
            ]
        );
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Albums/"));
        assert!(!screen_has(&s, "readme"));

        // The font list takes only SoundFonts, with "Off" first.
        press(&mut m, Key::Escape);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        list(
            &mut m,
            "/",
            ListKind::Font,
            &[("a.mid", false), ("GM.SF2", false), ("b.sf3", false), ("fonts", true)],
        );
        assert_eq!(names(&m), ["fonts", "b.sf3", "GM.SF2"]);
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Off (synth engines)"));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::FontOff));
        assert!(!m.is_open());
    }

    // REQ: UI-8
    #[test]
    fn list_of_129_shows_128_and_offers_the_next_page() {
        // (Before paging this was `list_of_129_keeps_128_and_says_more`: t128 couldn't be reached and
        // the end said "(more not shown)". Now it is on the next page.)
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        m.begin_listing("/", ListKind::Play);
        // Backwards, so that every later one sorts first and must push the last out.
        for i in (0..=MAX_ENTRIES).rev() {
            m.add(&std::format!("t{i:03}.mid"), false);
        }
        m.end_listing();
        assert_eq!(m.count, MAX_ENTRIES);
        assert!(m.more && !m.prev);
        let n = names(&m);
        assert_eq!(n[0], "t000.mid");
        assert_eq!(n[127], "t127.mid", "t128 is on the next page");
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(!screen_has(&s, "(more below: Down)"), "only at the end of the list");
        assert!(!screen_has(&s, "(more above: Up)"), "the first page");
        assert!(!screen_has(&s, "(more not shown)"));
        for _ in 0..5 {
            assert_eq!(press(&mut m, Key::PageDown), None);
        }
        assert_eq!(m.cursor, 5 * LIST_ROWS);
        bar_to_last(&mut m);
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, MORE_ROW).contains("(more below: Down)"));
        assert_eq!(press(&mut m, Key::Down), Some(Action::List(path("/"))));
        m.begin_listing("/", ListKind::Play);
        for i in (0..=MAX_ENTRIES).rev() {
            m.add(&std::format!("t{i:03}.mid"), false);
        }
        m.end_listing();
        assert_eq!(names(&m), ["t128.mid"]);
        assert!(!m.more && m.prev);
        // Exactly 128: one page.
        m.begin_listing("/a", ListKind::Play);
        for i in 0..MAX_ENTRIES {
            m.add(&std::format!("t{i:03}.mid"), false);
        }
        m.end_listing();
        assert!(!m.more && !m.prev);
        assert_eq!(press(&mut m, Key::End), None);
        assert_eq!(press(&mut m, Key::Down), None);
        assert_eq!(m.cursor, MAX_ENTRIES - 1);
    }

    /// Down to the page's last line (without turning the page).
    fn bar_to_last(m: &mut Menu) {
        while m.cursor + 1 < m.lines() {
            assert_eq!(press(m, Key::Down), None, "inside a page: no listing");
        }
    }

    /// Answers the menu's `Action::List(folder)` as the firmware does: `begin_listing`, every name in the card's
    /// order, `end_listing`.
    fn serve(m: &mut Menu, folder: &str, kind: ListKind, names: &[(std::string::String, bool)]) {
        m.begin_listing(folder, kind);
        for (n, d) in names {
            m.add(n, *d);
        }
        m.end_listing();
    }

    /// `names` in the list's order (folders first, ignoring case, then by the bytes), as `before` keeps them.
    fn sorted(names: &[(std::string::String, bool)]) -> std::vec::Vec<std::string::String> {
        let mut v: std::vec::Vec<(bool, std::string::String, std::string::String)> = names
            .iter()
            .map(|(n, d)| (!d, n.to_ascii_lowercase(), n.clone()))
            .collect();
        v.sort();
        v.into_iter().map(|(_, _, n)| n).collect()
    }

    /// From the page shown, Down past the end of each page until the last: every page's names in order.
    fn walk_forward(
        m: &mut Menu,
        folder: &str,
        kind: ListKind,
        all: &[(std::string::String, bool)],
    ) -> std::vec::Vec<std::string::String> {
        let mut seen = names(m);
        for _ in 0..20 {
            bar_to_last(m);
            match press(m, Key::Down) {
                Some(Action::List(p)) => {
                    assert_eq!(p.as_str(), folder);
                    serve(m, folder, kind, all);
                    assert!(m.prev, "a next page has names before it");
                    assert_eq!(
                        m.entry(m.cursor).map(|e| e.as_bytes()),
                        Some(m.entries[0].as_bytes()),
                        "the bar on the first entry"
                    );
                    seen.extend(names(m));
                }
                None => {
                    assert!(!m.more, "the last page");
                    return seen;
                }
                a => panic!("{a:?}"),
            }
        }
        panic!("too many pages");
    }

    /// Up past the first line of each page until the first: every page's names, first page first.
    fn walk_back(
        m: &mut Menu,
        folder: &str,
        kind: ListKind,
        all: &[(std::string::String, bool)],
    ) -> std::vec::Vec<std::string::String> {
        let mut pages = std::vec![names(m)];
        for _ in 0..20 {
            while m.cursor > 0 {
                assert_eq!(press(m, Key::Up), None, "inside a page: no listing");
            }
            match press(m, Key::Up) {
                Some(Action::List(p)) => {
                    assert_eq!(p.as_str(), folder);
                    serve(m, folder, kind, all);
                    assert!(m.more, "a page before another has names after it");
                    assert_eq!(m.cursor, m.lines() - 1, "the bar on its last line");
                    pages.push(names(m));
                }
                None => {
                    assert!(!m.prev, "the first page");
                    pages.reverse();
                    return pages.concat();
                }
                a => panic!("{a:?}"),
            }
        }
        panic!("too many pages");
    }

    // REQ: UI-8
    #[test]
    fn pages_go_through_a_big_folder_each_name_once_forwards_and_back() {
        // 300 files and 20 folders in a muddled order, some names the same but for case, files of other kinds.
        let mut all: std::vec::Vec<(std::string::String, bool)> = (0..300)
            .map(|i| (std::format!("track{:03}.mid", (i * 7) % 300), false))
            .collect();
        for i in [5, 126, 127, 200, 299] {
            all.push((std::format!("TRACK{i:03}.mid"), false));
            all.push((std::format!("Track{i:03}.mid"), false));
        }
        for i in 0..20 {
            all.push((std::format!("dir{:02}", (i * 3) % 20), true));
            all.push((std::format!("notes{i}.txt"), false));
        }
        let playable: std::vec::Vec<(std::string::String, bool)> =
            all.iter().filter(|(n, _)| !n.ends_with(".txt")).cloned().collect();
        let want = sorted(&playable);
        assert_eq!(want.len(), 330);
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        serve(&mut m, "/", ListKind::Play, &all);
        assert!(m.more && !m.prev && m.count == MAX_ENTRIES);
        let fwd = walk_forward(&mut m, "/", ListKind::Play, &all);
        assert_eq!(fwd, want, "forwards: every name once, in order");
        let back = walk_back(&mut m, "/", ListKind::Play, &all);
        assert_eq!(back, want, "back: every name once, in order");
        // End: the last page, the bar on its last name; Home: the first page, on its first.
        assert_eq!(press(&mut m, Key::End), Some(Action::List(path("/"))));
        serve(&mut m, "/", ListKind::Play, &all);
        assert!(!m.more && m.prev);
        assert_eq!(names(&m).last(), want.last());
        assert_eq!(m.count, MAX_ENTRIES, "the last page is a whole one");
        assert_eq!(m.cursor, MAX_ENTRIES - 1);
        assert_eq!(press(&mut m, Key::End), None, "already there");
        assert_eq!(press(&mut m, Key::PageUp), None, "Page Up inside the page");
        assert_eq!(press(&mut m, Key::Home), Some(Action::List(path("/"))));
        serve(&mut m, "/", ListKind::Play, &all);
        assert_eq!(names(&m)[..], want[..MAX_ENTRIES]);
        assert_eq!(m.cursor, 0);
        // Page Down at a page's end turns too.
        assert_eq!(press(&mut m, Key::PageDown), None);
        bar_to_last(&mut m);
        assert_eq!(press(&mut m, Key::PageDown), Some(Action::List(path("/"))));
        serve(&mut m, "/", ListKind::Play, &all);
        assert_eq!(names(&m)[0], want[MAX_ENTRIES]);
        // The firmware lists another folder than the one asked for (the start folder went): its first page.
        serve(&mut m, "/b", ListKind::Play, &all);
        assert_eq!(names(&m)[..], want[..MAX_ENTRIES]);
        assert!(!m.prev);
        // A folder opened again starts at its first page.
        walk_forward(&mut m, "/b", ListKind::Play, &all);
        // Closed and opened again (Back would go up to `/` now).
        press(&mut m, Key::F12);
        press(&mut m, Key::F12);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/b"))));
        serve(&mut m, "/b", ListKind::Play, &all);
        assert_eq!(names(&m)[..], want[..MAX_ENTRIES]);
    }

    // REQ: UI-8
    #[test]
    fn names_differing_only_in_case_are_never_skipped_at_a_page_end() {
        // 127 names sort before the two `b`s, so the page ends between "B.mid" and "b.mid".
        let mut all: std::vec::Vec<(std::string::String, bool)> = std::vec::Vec::new();
        all.push(("b.mid".into(), false));
        all.push(("B.mid".into(), false));
        for i in (0..127).rev() {
            all.push((std::format!("a{i:03}.mid"), false));
        }
        all.push(("c.MID".into(), false));
        all.push(("C.mid".into(), false));
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        serve(&mut m, "/", ListKind::Play, &all);
        assert_eq!(names(&m)[127], "B.mid", "page 1 ends with B (its bytes sort first)");
        let fwd = walk_forward(&mut m, "/", ListKind::Play, &all);
        assert_eq!(&fwd[126..], ["a126.mid", "B.mid", "b.mid", "C.mid", "c.MID"]);
        assert_eq!(fwd, sorted(&all));
        assert_eq!(walk_back(&mut m, "/", ListKind::Play, &all), sorted(&all));
    }

    // REQ: UI-8, UI-10
    #[test]
    fn folders_and_archives_come_first_across_page_boundaries() {
        // 150 folders and archives (more than a page), then 60 files.
        let mut all: std::vec::Vec<(std::string::String, bool)> = std::vec::Vec::new();
        for i in 0..60 {
            all.push((std::format!("aaa{i:02}.mod"), false));
        }
        for i in 0..120 {
            all.push((std::format!("zdir{i:03}"), true));
        }
        for i in 0..30 {
            all.push((std::format!("pack{i:02}.ZIP"), false));
        }
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        serve(&mut m, "/", ListKind::Play, &all);
        assert!(m.entries[..m.count].iter().all(|e| e.dir()), "page 1: folders only");
        let fwd = walk_forward(&mut m, "/", ListKind::Play, &all);
        assert_eq!(fwd.len(), 210);
        assert!(fwd[..30].iter().all(|n| n.starts_with("pack")));
        assert!(fwd[30..150].iter().all(|n| n.starts_with("zdir")));
        assert!(
            fwd[150..].iter().all(|n| n.starts_with("aaa")),
            "files after every folder"
        );
        // Page 2 starts with the last folders; an archive on it still opens like a folder.
        let page2 = names(&m);
        assert!(page2[0].starts_with("zdir") && page2.last().unwrap().starts_with("aaa"));
        assert_eq!(walk_back(&mut m, "/", ListKind::Play, &all), fwd);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/pack00.ZIP:"))));
    }

    // REQ: UI-8, UI-10
    #[test]
    fn an_archive_with_more_than_a_page_of_files_pages_too() {
        // As the firmware lists a `.zip` (its central directory again per page) or a `.tar.gz` (inflated again per
        // page): every entry each time, in the archive's order; only playable files are kept.
        let mut all: std::vec::Vec<(std::string::String, bool)> = std::vec::Vec::new();
        for i in 0..200 {
            let j = (i * 13) % 200;
            all.push((
                std::format!("mods/{}{j:03}.xm", if j % 2 == 0 { "Song" } else { "song" }),
                false,
            ));
            all.push((std::format!("docs/readme{j:03}.txt"), false));
        }
        for i in 0..50 {
            all.push((std::format!("sid/tune{i:02}.sid"), false));
        }
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(&mut m, "/music", ListKind::Play, &[("big.zip", false)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/big.zip:"))));
        serve(&mut m, "/music/big.zip:", ListKind::Play, &all);
        assert!(m.more);
        let fwd = walk_forward(&mut m, "/music/big.zip:", ListKind::Play, &all);
        let playable: std::vec::Vec<_> = all.iter().filter(|(n, _)| !n.ends_with(".txt")).cloned().collect();
        assert_eq!(fwd, sorted(&playable));
        assert_eq!(fwd.len(), 250);
        // An entry on the last page plays from the archive.
        press(&mut m, Key::End);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::Play(path("/music/big.zip:sid/tune49.sid")))
        );
        // Opened again: the archive's first page; back on page 1 and Backspace leaves the archive.
        press(&mut m, Key::Enter);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/big.zip:"))));
        serve(&mut m, "/music/big.zip:", ListKind::Play, &all);
        assert_eq!(names(&m)[0], "mods/Song000.xm");
        assert!(!m.prev);
        assert_eq!(
            walk_back(&mut m, "/music/big.zip:", ListKind::Play, &all)[..],
            fwd[..MAX_ENTRIES]
        );
        assert_eq!(press(&mut m, Key::Backspace), Some(Action::List(path("/music"))));
    }

    // REQ: UI-8
    #[test]
    fn the_font_list_pages_past_its_off_line() {
        let all: std::vec::Vec<(std::string::String, bool)> =
            (0..150).map(|i| (std::format!("f{i:03}.sf2"), false)).collect();
        let mut m = opened();
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        serve(&mut m, "/", ListKind::Font, &all);
        assert_eq!(m.lines(), MAX_ENTRIES + 1, "Off and a page");
        press(&mut m, Key::End);
        serve(&mut m, "/", ListKind::Font, &all);
        assert_eq!(m.cursor, m.lines() - 1);
        assert_eq!(m.entry(m.cursor).unwrap().as_bytes(), b"f149.sf2");
        press(&mut m, Key::Home);
        serve(&mut m, "/", ListKind::Font, &all);
        assert_eq!(m.cursor, 0, "on Off");
        assert_eq!(walk_forward(&mut m, "/", ListKind::Font, &all), sorted(&all));
        assert_eq!(m.entry(m.cursor - 21).unwrap().as_bytes(), b"f128.sf2");
        // A next page puts the bar on its first font, not on Off.
        let mut m2 = opened();
        bar_to(&mut m2, "SoundFont...");
        press(&mut m2, Key::Enter);
        serve(&mut m2, "/", ListKind::Font, &all);
        bar_to_last(&mut m2);
        assert!(press(&mut m2, Key::Down).is_some());
        serve(&mut m2, "/", ListKind::Font, &all);
        assert_eq!(m2.cursor, 1);
        assert_eq!(m2.entry(1).unwrap().as_bytes(), b"f128.sf2");
        // Up to Off, then Up again: the page before, on its last font.
        press(&mut m2, Key::Up);
        assert_eq!(m2.cursor, 0);
        assert!(press(&mut m2, Key::Up).is_some());
        serve(&mut m2, "/", ListKind::Font, &all);
        assert_eq!(m2.entry(m2.cursor).unwrap().as_bytes(), b"f127.sf2");
    }

    /// The firmware's side of a *Network* listing (`netaudio::list`), from a simulated server: the page the action
    /// asks for into the menu.
    fn serve_net(
        m: &mut Menu,
        a: Option<Action>,
        sim: &crate::net::browse::sim::Sim,
        head: &mut Option<u32>,
        dir: &mut crate::net::browse::Dir,
    ) {
        use crate::net::browse::EntryKind;
        let (folder, start, count, from_end) = match a {
            Some(Action::NetList(p)) => (p, 0, MAX_ENTRIES as u32, false),
            Some(Action::NetPage {
                path,
                start,
                count,
                from_end,
            }) => (path, start, count, from_end),
            other => panic!("not a listing: {other:?}"),
        };
        let page = sim.list_page(head, start, count, from_end, dir);
        m.begin_listing(&folder, ListKind::Net);
        for e in (0..dir.len()).filter_map(|i| dir.get(i)) {
            match e.kind {
                EntryKind::Other => m.add_greyed(e.name),
                k => m.add(e.name, k == EntryKind::Folder),
            }
        }
        m.net_page(page);
        m.end_listing();
    }

    // REQ: NET-1, UI-8, BRD-1
    #[test]
    fn a_network_folder_pages_by_the_servers_index_forwards_and_back() {
        use crate::net::browse::{Dir, sim::Sim};
        let sim = Sim::folder(300);
        // The server's order (not sorted), as the menu must show it.
        let order: std::vec::Vec<std::string::String> = sim.items.iter().map(|i| i.1.clone()).collect();
        let (mut head, mut dir) = (None, Dir::new());
        let mut m = on_network();
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/"))));
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        let a = press(&mut m, Key::Enter);
        assert_eq!(a, Some(Action::NetList(path("/NAS"))));
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!(names(&m), order[..128]);
        assert!(m.more && !m.prev && m.net_total == 300);
        let st = Status::default();
        let mut s = TextScreen::new();
        // Forwards: Down past each page's end, the bar on the next page's first entry.
        let mut seen = names(&m);
        for (start, len) in [(128, 128), (256, 44)] {
            bar_to_last(&mut m);
            m.draw(&st, &mut s);
            assert!(row_text(&s, MORE_ROW).contains("(more below: Down)"));
            let a = press(&mut m, Key::Down);
            assert_eq!(
                a,
                Some(Action::NetPage {
                    path: path("/NAS"),
                    start,
                    count: 128,
                    from_end: false
                })
            );
            serve_net(&mut m, a, &sim, &mut head, &mut dir);
            assert_eq!((m.cursor, m.count, m.prev), (0, len, true));
            m.draw(&st, &mut s);
            assert!(row_text(&s, LIST_ROW - 1).contains("(more above: Up)"));
            seen.extend(names(&m));
        }
        assert_eq!(seen, order, "every entry once, in the server's order");
        assert!(!m.more && !m.net_hidden);
        bar_to_last(&mut m);
        assert_eq!(press(&mut m, Key::Down), None, "the folder's end");
        // The 21 × 8 counter: names before the last page only.
        m.draw_small(&st, &mut s);
        assert!(row_text(&s, 0)[..SMALL_COLS].ends_with("<44/44"));
        // Back: Up past each page's first line, the bar on the page before's last line.
        let mut back = std::vec![names(&m)];
        for (start, count) in [(128, 128), (0, 128)] {
            while m.cursor > 0 {
                assert_eq!(press(&mut m, Key::Up), None);
            }
            let a = press(&mut m, Key::Up);
            assert_eq!(
                a,
                Some(Action::NetPage {
                    path: path("/NAS"),
                    start,
                    count,
                    from_end: true
                })
            );
            serve_net(&mut m, a, &sim, &mut head, &mut dir);
            assert_eq!(m.cursor, m.count - 1);
            back.push(names(&m));
        }
        back.reverse();
        assert_eq!(back.concat(), order);
        assert_eq!(press(&mut m, Key::Up), None, "inside the first page");
        m.draw_small(&st, &mut s);
        assert!(
            row_text(&s, 0)[..SMALL_COLS].ends_with("127/128>"),
            "page 1, the bar one up from its end"
        );
        // End: the last 128 entries; Page Up from its top: the 44 before them, not overlapping; Home: the first page.
        let a = press(&mut m, Key::End);
        assert_eq!(
            a,
            Some(Action::NetPage {
                path: path("/NAS"),
                start: 172,
                count: 128,
                from_end: true
            })
        );
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!(names(&m), order[172..]);
        assert_eq!(m.cursor, 127);
        assert_eq!(press(&mut m, Key::End), None, "the last page: End moves the bar");
        while m.cursor > 0 {
            assert_eq!(press(&mut m, Key::PageUp), None, "Page Up inside the page");
        }
        let a = press(&mut m, Key::PageUp);
        assert_eq!(
            a,
            Some(Action::NetPage {
                path: path("/NAS"),
                start: 44,
                count: 128,
                from_end: true
            })
        );
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!(names(&m), order[44..172]);
        let a = press(&mut m, Key::Home);
        assert_eq!(
            a,
            Some(Action::NetPage {
                path: path("/NAS"),
                start: 0,
                count: 128,
                from_end: false
            })
        );
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!((names(&m), m.cursor), (order[..128].to_vec(), 0));
        // Play a track on page 2: its index is the server's, and the next track is found past the page's end.
        bar_to_last(&mut m);
        let a = press(&mut m, Key::Down);
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        bar_to_last(&mut m);
        let name = names(&m).last().unwrap().clone();
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetPlay(path(&std::format!("/NAS/{name}"))))
        );
        let e = dir.find(&name).unwrap();
        assert_eq!(e.index, 255);
        let (index, title) = sim.next_track(head, e.index).unwrap();
        assert_eq!(
            (index, title.as_str()),
            (256, order[256].as_str()),
            "on page 3, which no page listed"
        );
        // Opened again from the main screen: the folder's first page.
        press(&mut m, Key::F12);
        bar_to(&mut m, "Source");
        let a = press(&mut m, Key::Enter);
        assert_eq!(a, Some(Action::NetList(path("/NAS"))));
        assert!(!m.prev);
    }

    // REQ: NET-1, UI-8
    #[test]
    fn a_network_page_of_a_server_without_starting_index_says_more_not_shown() {
        use crate::net::browse::{Dir, sim::Sim};
        let mut sim = Sim::folder(300);
        sim.ignore_start = true;
        let (mut head, mut dir) = (None, Dir::new());
        let mut m = on_network();
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        let a = press(&mut m, Key::Enter);
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!(m.count, 32);
        assert!(m.net_hidden && !m.more && !m.prev);
        bar_to_last(&mut m);
        assert_eq!(press(&mut m, Key::Down), None, "no page to turn to");
        assert_eq!(press(&mut m, Key::End), None);
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, MORE_ROW).contains("(more not shown)"));
        // A server that gives no total: no End (nothing to aim at), Down still pages.
        let mut sim = Sim::folder(300);
        sim.total = Some(0);
        let a = press(&mut m, Key::Backspace);
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        assert_eq!(a, Some(Action::NetList(path("/"))));
        let a = press(&mut m, Key::Enter);
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert!(m.more && m.net_total == 0);
        assert_eq!(press(&mut m, Key::End), None);
        assert_eq!(m.cursor, 127, "End moved the bar only");
        assert!(matches!(
            press(&mut m, Key::Down),
            Some(Action::NetPage { start: 128, .. })
        ));
    }

    // REQ: NET-1, UI-8, BRD-1
    #[test]
    fn a_network_folder_with_long_urls_pages_back_without_a_gap() {
        use crate::net::browse::{Dir, sim::Sim};
        // ~240-byte URLs: the firmware's 8 KB of ids and URLs holds ~34 entries, so pages come out short.
        let mut sim = Sim::folder(300);
        sim.url_pad = 200;
        let order: std::vec::Vec<std::string::String> = sim.items.iter().map(|i| i.1.clone()).collect();
        let (mut head, mut dir) = (None, Dir::new());
        let mut m = on_network();
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        let a = press(&mut m, Key::Enter);
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert!(m.count < 64, "a short page: {}", m.count);
        let mut seen = names(&m);
        for _ in 0..20 {
            bar_to_last(&mut m);
            let Some(a) = press(&mut m, Key::Down) else { break };
            serve_net(&mut m, Some(a), &sim, &mut head, &mut dir);
            seen.extend(names(&m));
        }
        assert_eq!(seen, order, "forwards: every entry once");
        // Back: each page ends just before the one shown, however few of its entries fit.
        let mut back = std::vec![names(&m)];
        for _ in 0..20 {
            while m.cursor > 0 {
                press(&mut m, Key::Up);
            }
            let Some(a) = press(&mut m, Key::Up) else { break };
            assert!(matches!(a, Action::NetPage { from_end: true, .. }));
            serve_net(&mut m, Some(a), &sim, &mut head, &mut dir);
            assert_eq!(m.cursor, m.count - 1);
            back.push(names(&m));
        }
        back.reverse();
        assert_eq!(back.concat(), order, "backwards: every entry once");
        assert!(!m.prev && m.net_first == 0);
        // End: the folder's last entries, however few fit.
        let a = press(&mut m, Key::End);
        serve_net(&mut m, a, &sim, &mut head, &mut dir);
        assert_eq!(names(&m), order[300 - m.count..]);
        assert!(!m.more && m.prev);
    }

    // REQ: UI-8
    #[test]
    fn a_network_folder_without_pages_says_more_not_shown() {
        // (Was `the_network_list_is_not_paged`; PLAN M8.34 pages server folders, `net_page`. A listing that says
        // nothing of pages, as the top and the radio folder, is the folder's only page.)
        let mut m = on_network();
        m.begin_listing("/", ListKind::Net);
        for i in 0..=MAX_ENTRIES {
            m.add(&std::format!("Track {i:03}"), false);
        }
        m.end_listing();
        assert!(m.net_hidden && !m.more && !m.prev);
        assert_eq!(m.count, MAX_ENTRIES);
        bar_to_last(&mut m);
        assert_eq!(press(&mut m, Key::Down), None, "nothing to page to");
        assert_eq!(press(&mut m, Key::End), None);
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, MORE_ROW).contains("(more not shown)"));
        m.draw_small(&Status::default(), &mut s);
        assert!(row_text(&s, 0)[..SMALL_COLS].ends_with("128/128"));
    }

    // REQ: UI-8, BRD-1
    #[test]
    fn both_layouts_show_that_a_page_has_more() {
        let all: std::vec::Vec<(std::string::String, bool)> =
            (0..260).map(|i| (std::format!("m{i:03}.mod"), false)).collect();
        let st = Status::default();
        let mut s = TextScreen::new();
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        serve(&mut m, "/", ListKind::Play, &all);
        // Page 1: below only, at its end.
        m.draw(&st, &mut s);
        assert!(!screen_has(&s, "(more above: Up)") && !screen_has(&s, "(more below: Down)"));
        m.draw_small(&st, &mut s);
        assert!(
            row_text(&s, 0)[..SMALL_COLS].ends_with(" 1/128>"),
            "{:?}",
            row_text(&s, 0)
        );
        bar_to_last(&mut m);
        m.draw(&st, &mut s);
        assert!(row_text(&s, MORE_ROW).contains("(more below: Down)"));
        assert!(!screen_has(&s, "(more above: Up)"));
        m.draw_small(&st, &mut s);
        assert!(row_text(&s, 0)[..SMALL_COLS].ends_with(" 128/128>"));
        // Page 2: above at its top, below at its end.
        press(&mut m, Key::Down);
        serve(&mut m, "/", ListKind::Play, &all);
        m.draw(&st, &mut s);
        assert!(row_text(&s, LIST_ROW - 1).contains("(more above: Up)"));
        assert!(row_text(&s, LIST_ROW).contains("m128.mod"));
        assert!(!screen_has(&s, "(more below: Down)"));
        m.draw_small(&st, &mut s);
        assert!(
            row_text(&s, 0)[..SMALL_COLS].ends_with(" <1/128>"),
            "{:?}",
            row_text(&s, 0)
        );
        for _ in 0..LIST_ROWS {
            press(&mut m, Key::Down);
        }
        m.draw(&st, &mut s);
        assert!(
            !screen_has(&s, "(more above: Up)"),
            "scrolled away from the top: not said"
        );
        // The last page, 4 names (fewer than the small screen's 5): above only.
        press(&mut m, Key::End);
        serve(&mut m, "/", ListKind::Play, &all);
        press(&mut m, Key::Home);
        serve(&mut m, "/", ListKind::Play, &all);
        walk_forward(&mut m, "/", ListKind::Play, &all);
        assert_eq!(m.count, 4);
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "(more above: Up)") && !screen_has(&s, "(more below: Down)"));
        m.draw_small(&st, &mut s);
        assert!(
            row_text(&s, 0)[..SMALL_COLS].ends_with(" <4/4"),
            "{:?}",
            row_text(&s, 0)
        );
        // Listing: no hints.
        press(&mut m, Key::Home);
        m.draw(&st, &mut s);
        assert!(!screen_has(&s, "(more"));
        m.draw_small(&st, &mut s);
        assert!(!row_text(&s, 0).contains('<') && !row_text(&s, 0).contains('>'));
    }

    // REQ: UI-8
    #[test]
    fn letter_jumps_to_the_next_name() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(
            &mut m,
            "/",
            ListKind::Play,
            &[
                ("b1.mid", false),
                ("A.mid", false),
                ("b2.mid", false),
                ("c.mid", false),
                ("Bdir", true),
            ],
        );
        // Bdir, A.mid, b1, b2, c
        press(&mut m, Key::Char(b'b'));
        assert_eq!(m.cursor, 2);
        press(&mut m, Key::Char(b'B'));
        assert_eq!(m.cursor, 3);
        press(&mut m, Key::Char(b'b'));
        assert_eq!(m.cursor, 0, "wraps to the folder");
        press(&mut m, Key::Char(b'z'));
        assert_eq!(m.cursor, 0, "no match: stays");
    }

    // REQ: UI-10
    #[test]
    fn archives_list_as_folders_and_open_like_one() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(
            &mut m,
            "/music",
            ListKind::Play,
            &[
                ("b.mod", false),
                ("Songs.ZIP", false),
                ("set.tgz", false),
                ("dir", true),
                ("x.txt", false),
            ],
        );
        assert_eq!(
            names(&m),
            ["dir", "set.tgz", "Songs.ZIP", "b.mod"],
            "archives sort with the folders"
        );
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "Songs.ZIP/"));
        press(&mut m, Key::Down);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/Songs.ZIP:"))));
        // Inside: playable files only (no folders, MP3s, nested archives or other files; Ogg Vorbis files are
        // played from the PSRAM), names with folders.
        list(
            &mut m,
            "/music/Songs.ZIP:",
            ListKind::Play,
            &[
                ("a/one.xm", false),
                ("two.MOD", false),
                ("in.zip", false),
                ("x.mp3", false),
                ("d", true),
                ("y.ogg", false),
            ],
        );
        assert_eq!(names(&m), ["a/one.xm", "two.MOD", "y.ogg"]);
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "a/one.xm") && !screen_has(&s, "a/one.xm/"));
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::Play(path("/music/Songs.ZIP:a/one.xm")))
        );
        assert!(!m.is_open());
        // Back in: the menu remembers the archive; Backspace, Left and Escape each return to its folder.
        press(&mut m, Key::Enter);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/Songs.ZIP:"))));
        for k in [Key::Backspace, Key::Left, Key::Escape] {
            list(&mut m, "/music/Songs.ZIP:", ListKind::Play, &[("two.MOD", false)]);
            assert_eq!(press(&mut m, k), Some(Action::List(path("/music"))), "{k:?}");
            assert!(m.is_open());
        }
        // In a folder, Left does nothing; Escape (Back) goes up a folder, and at the top to the main screen
        // (before, it left from any folder).
        list(&mut m, "/music", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Left), None);
        assert_eq!(press(&mut m, Key::Escape), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.screen, Screen::Main);
        // SoundFont lists don't show archives.
        m.begin_listing("/", ListKind::Font);
        m.add("fonts.zip", false);
        m.add("a.sf2", false);
        m.end_listing();
        assert_eq!(names(&m), ["a.sf2"]);
    }

    // REQ: UI-10
    #[test]
    fn archive_path_too_long_is_refused() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        let folder = std::format!("/{}", "f".repeat(PATH_MAX - 7));
        list(&mut m, &folder, ListKind::Play, &[("a.zip", false)]);
        // folder + "/a.zip" fills PATH_MAX exactly: no room for the ':'.
        assert_eq!(folder.len() + 6, PATH_MAX);
        assert_eq!(press(&mut m, Key::Enter), None);
        assert!(m.error.contains("too long"));
        assert!(m.is_open());
    }

    // REQ: UI-8
    #[test]
    fn lists_start_in_the_start_folder_and_can_go_above_it() {
        let mut m = opened();
        m.set_start(START);
        bar_to(&mut m, "Play a file...");
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "/synth"));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Play, &[("mods", true)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth/mods"))));
        list(&mut m, "/synth/mods", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Backspace), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Play, &[]);
        assert_eq!(
            press(&mut m, Key::Backspace),
            Some(Action::List(path("/"))),
            "above the start folder"
        );
        list(&mut m, "/", ListKind::Play, &[]);
        // The SoundFont list starts there too.
        press(&mut m, Key::Escape);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true)]);
        // Setting the same start again keeps the remembered folders; the card without it: back to `/`.
        press(&mut m, Key::Escape);
        m.set_start(START);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))), "remembered");
        press(&mut m, Key::Escape);
        m.set_start("/");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Play, &[("music", true)]);
        press(&mut m, Key::Enter);
        leave_list(&mut m);
        m.set_start(START);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::List(path("/synth"))),
            "a new start forgets"
        );
    }

    // REQ: UI-8
    #[test]
    fn backspace_goes_up_and_stops_at_the_root() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Play, &[("music", true)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music"))));
        list(&mut m, "/music", ListKind::Play, &[("house", true)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/house"))));
        list(&mut m, "/music/house", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Backspace), Some(Action::List(path("/music"))));
        list(&mut m, "/music/", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Backspace), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Play, &[]);
        assert_eq!(press(&mut m, Key::Backspace), None);
        assert_eq!(press(&mut m, Key::Backspace), None);
        assert!(m.is_open());
        // The play item remembers the last folder.
        press(&mut m, Key::Escape);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
    }

    // REQ: UI-8
    #[test]
    fn play_and_load_font_paths_joined_right() {
        for (folder, want) in [("/", "/x.mid"), ("/a/", "/a/x.mid"), ("/a/b", "/a/b/x.mid")] {
            let mut m = opened();
            bar_to(&mut m, "Play a file...");
            press(&mut m, Key::Enter);
            list(&mut m, folder, ListKind::Play, &[("x.mid", false)]);
            assert_eq!(press(&mut m, Key::Enter), Some(Action::Play(path(want))));
            assert!(!m.is_open(), "picking a file closes the menu");
            // Space stops it and plays it again.
            assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Stop));
            assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Play(path(want))));
        }
        let mut m = opened();
        bar_to(&mut m, "SoundFont...");
        press(&mut m, Key::Enter);
        list(&mut m, "/sf", ListKind::Font, &[("GM.sf2", false)]);
        press(&mut m, Key::Down); // past "Off"
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadFont(path("/sf/GM.sf2"))));
        assert!(!m.is_open());
        // A name too long to keep can't be opened (it would be the wrong path).
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        let long = std::format!("{}.mid", "n".repeat(NAME_MAX));
        list(&mut m, "/", ListKind::Play, &[(&long, false)]);
        assert_eq!(press(&mut m, Key::Enter), None);
        assert_eq!(m.error.as_str(), "name too long");
    }

    // REQ: UI-8
    #[test]
    fn list_kind_follows_the_list_opened() {
        let mut m = opened();
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        assert_eq!(m.list_kind(), ListKind::Font);
        press(&mut m, Key::Escape);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        assert_eq!(m.list_kind(), ListKind::Play);
    }

    // REQ: UI-8
    #[test]
    fn soundfont_source_without_a_font_opens_the_font_list() {
        let mut m = opened();
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::GenFont);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        assert_eq!(m.screen, Screen::Files(ListKind::Font));
        assert!(m.is_open());
        // With a font loaded it starts.
        let mut st = Status::default();
        st.font.push_str("GM.sf2").unwrap();
        m.tick(&st, 0);
        press(&mut m, Key::Escape);
        bar_to(&mut m, "Source");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Start(Source::GenFont)));
    }

    /// The SoundFont row's text on the 80 × 30 screen and on the 21 × 8 one.
    fn font_rows(m: &mut Menu, st: &Status) -> (std::string::String, std::string::String) {
        bar_to(m, "SoundFont...");
        let mut s = TextScreen::new();
        m.draw(st, &mut s);
        let big = row_text(&s, FIRST_ITEM_ROW + m.cursor);
        m.draw_small(st, &mut s);
        let small = (0..8)
            .map(|r| row_text(&s, r))
            .find(|r| r.contains("Font "))
            .expect("the LCD shows the Font row");
        (big, small)
    }

    fn font_status(name: &str) -> Status {
        let mut st = Status::default();
        st.font.push_str(name).unwrap();
        st
    }

    // REQ: UI-8
    #[test]
    fn builtin_font_first_at_the_font_lists_top_only() {
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        m.set_start("/synth");
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true), ("GM.sf2", false)]);
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Built-in font (TimGM6mb)"));
        assert!(row_text(&s, LIST_ROW + 1).contains("Off (synth engines)"));
        assert!(row_text(&s, LIST_ROW + 2).contains("fonts/"));
        assert!(row_text(&s, LIST_ROW + 3).contains("GM.sf2"));
        m.draw_small(&Status::default(), &mut s);
        assert!(row_text(&s, 1).contains("Built-in (TimGM6mb)"));
        assert!(row_text(&s, 2).contains("Off (engines)"));
        assert_eq!(m.morse_item(), Some("Builtin"));
        // A sub-folder: not there.
        press(&mut m, Key::Down);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth/fonts"))));
        list(&mut m, "/synth/fonts", ListKind::Font, &[("a.sf2", false)]);
        m.draw(&Status::default(), &mut s);
        assert!(!screen_has(&s, "Built-in"));
        assert!(row_text(&s, LIST_ROW).contains("Off (synth engines)"));
        assert!(row_text(&s, LIST_ROW + 1).contains("a.sf2"));
        m.draw_small(&Status::default(), &mut s);
        assert!(!screen_has(&s, "Built-in"));
        assert_eq!(press(&mut m, Key::Down), None);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::LoadFont(path("/synth/fonts/a.sf2")))
        );
        // Back at the top it is first again; Enter loads it (the SoundFont row opened the list: nothing to start).
        press(&mut m, Key::F12);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth/fonts"))));
        list(&mut m, "/synth/fonts", ListKind::Font, &[("a.sf2", false)]);
        assert_eq!(press(&mut m, Key::Escape), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true), ("GM.sf2", false)]);
        press(&mut m, Key::Home);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadBuiltinFont(None)));
        assert!(!m.is_open());
        // A long name is cut on the LCD.
        let mut m = opened();
        m.set_builtin_font("TimGM6mb General MIDI");
        bar_to(&mut m, "SoundFont...");
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Font, &[]);
        m.draw_small(&Status::default(), &mut s);
        assert_eq!(row_text(&s, 1).trim_end(), ">Built-in (TimGM6mb ~");
    }

    // REQ: UI-8
    #[test]
    fn no_builtin_font_entry_without_one() {
        let mut m = opened();
        m.set_start("/synth");
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true)]);
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Off (synth engines)"));
        assert!(!screen_has(&s, "Built-in"));
        m.draw_small(&Status::default(), &mut s);
        assert!(!screen_has(&s, "Built-in"));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::FontOff));
        // No card either: "(none)", and a SoundFont source opens the (empty) list as before.
        let mut m = opened();
        m.set_card(CardState::Out);
        let (big, small) = font_rows(&mut m, &Status::default());
        assert!(big.contains("(none)") && small.contains("(none)"), "{big} / {small}");
        bar_to(&mut m, "Source");
        press(&mut m, Key::Right);
        assert_eq!(press(&mut m, Key::Enter), None, "no card: nothing to read");
        assert_eq!(m.screen, Screen::Files(ListKind::Font));
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "(no card)"));
        assert!(!screen_has(&s, "Built-in"));
    }

    // REQ: UI-8
    #[test]
    fn card_lists_without_a_card_say_so_at_once() {
        // Owner: a Pico (no card slot) waited for ever on "Reading the card..." (its no-card task was
        // playing a stream and never answered the listing).
        for (state, text, small_text) in [
            (CardState::Out, "(no card)", "(no card)"),
            (CardState::Ejected, "(card ejected: safe to remove)", "(card ejected)"),
        ] {
            for (row, kind, first) in [
                ("Play a file...", ListKind::Play, LIST_ROW),
                ("SoundFont...", ListKind::Font, LIST_ROW + 1),
            ] {
                let mut m = opened();
                m.set_card(state);
                bar_to(&mut m, row);
                assert_eq!(press(&mut m, Key::Enter), None, "{row}: no listing asked for");
                assert_eq!(m.screen, Screen::Files(kind));
                assert!(!m.listing);
                let mut s = TextScreen::new();
                m.draw(&Status::default(), &mut s);
                assert!(row_text(&s, first).contains(text), "{row}: {}", row_text(&s, first));
                assert!(!screen_has(&s, "Reading"));
                m.draw_small(&Status::default(), &mut s);
                assert!(screen_has(&s, small_text));
                assert!(!screen_has(&s, "Reading"));
                // Back leaves the list.
                assert_eq!(press(&mut m, Key::Escape), None);
                assert_eq!(m.screen, Screen::Main);
            }
        }
        // The card back: the list reads it as before.
        let mut m = opened();
        m.set_card(CardState::Out);
        m.set_card(CardState::In);
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
    }

    // REQ: UI-8
    #[test]
    fn soundfont_row_shows_built_in_without_a_card_or_when_loaded() {
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        // A card, nothing loaded: "(none)"; a card font: its name; the built-in font loaded: "(built in)".
        let (big, small) = font_rows(&mut m, &Status::default());
        assert!(big.contains("(none)") && small.contains("(none)"), "{big} / {small}");
        let (big, small) = font_rows(&mut m, &font_status("GM.sf2"));
        assert!(big.contains("GM.sf2") && small.contains("GM.sf2"), "{big} / {small}");
        let (big, small) = font_rows(&mut m, &font_status("builtin"));
        assert!(
            big.contains("(built in)") && small.contains("(built in)"),
            "{big} / {small}"
        );
        assert!(!big.contains("TimGM6mb") && !small.contains("TimGM6mb"));
        // No card: "(built in)", loaded or not.
        m.set_card(CardState::Out);
        let (big, small) = font_rows(&mut m, &Status::default());
        assert!(
            big.contains("(built in)") && small.contains("(built in)"),
            "{big} / {small}"
        );
        let (big, _) = font_rows(&mut m, &font_status("builtin"));
        assert!(big.contains("(built in)"), "{big}");
    }

    // REQ: UI-8
    #[test]
    fn builtin_font_list_without_a_card() {
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        m.set_card(CardState::Out);
        bar_to(&mut m, "SoundFont...");
        // Nothing to read: no listing asked for (its "no card" error would cover the list's bottom line).
        assert_eq!(press(&mut m, Key::Enter), None);
        assert_eq!(m.screen, Screen::Files(ListKind::Font));
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Built-in font (TimGM6mb)"));
        assert!(row_text(&s, LIST_ROW + 1).contains("Off (synth engines)"));
        assert!(!screen_has(&s, "no card"));
        assert!(!screen_has(&s, "Reading"));
        m.draw_small(&Status::default(), &mut s);
        assert!(row_text(&s, 1).contains("Built-in (TimGM6mb)"));
        assert!(!screen_has(&s, "no card"));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadBuiltinFont(None)));
        // The card pulled while the list shows: the same.
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        bar_to(&mut m, "SoundFont...");
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Font, &[("GM.sf2", false)]);
        assert_eq!(m.set_card(CardState::Out), None);
        m.draw(&Status::default(), &mut s);
        assert!(row_text(&s, LIST_ROW).contains("Built-in font (TimGM6mb)"));
        assert!(!screen_has(&s, "GM.sf2"));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadBuiltinFont(None)));
    }

    // REQ: UI-8
    #[test]
    fn soundfont_source_without_a_card_loads_the_builtin_font_then_starts() {
        for (rights, source) in [(1, Source::GenFont), (4, Source::LiveFont)] {
            let mut m = opened();
            m.set_builtin_font("TimGM6mb");
            m.set_card(CardState::Out);
            m.tick(&Status::default(), 1_000);
            for _ in 0..rights {
                press(&mut m, Key::Right);
            }
            assert_eq!(m.source, source);
            // No list: the built-in font, then the source.
            assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadBuiltinFont(Some(source))));
            assert!(!m.is_open());
            assert_eq!(m.screen, Screen::Main);
            // The bottom line says it loads, on both layouts.
            let mut s = TextScreen::new();
            m.draw(&Status::default(), &mut s);
            assert!(row_text(&s, ROWS - 1).contains("Loading the built-in font..."));
            m.draw_small(&Status::default(), &mut s);
            assert!(row_text(&s, 7).contains("Loading font..."));
            // Until it is in.
            m.tick(&font_status("builtin"), 3_000);
            m.draw(&Status::default(), &mut s);
            assert!(!screen_has(&s, "Loading"));
        }
        // A font that never comes: the line goes after 10 s.
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        m.set_card(CardState::Out);
        m.tick(&Status::default(), 1_000);
        press(&mut m, Key::Right);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::LoadBuiltinFont(Some(Source::GenFont)))
        );
        let mut s = TextScreen::new();
        m.tick(&Status::default(), 10_999);
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "Loading"));
        m.tick(&Status::default(), 11_000);
        m.draw(&Status::default(), &mut s);
        assert!(!screen_has(&s, "Loading"));
    }

    // REQ: UI-8
    #[test]
    fn soundfont_source_with_a_card_opens_the_list_and_the_builtin_entry_starts_it() {
        let mut m = opened();
        m.set_builtin_font("TimGM6mb");
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::GenFont);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        assert_eq!(m.screen, Screen::Files(ListKind::Font));
        list(&mut m, "/", ListKind::Font, &[("GM.sf2", false)]);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::LoadBuiltinFont(Some(Source::GenFont)))
        );
        assert!(!m.is_open());
        // The card's fonts can still be picked (as before: the source is started again once it is in).
        press(&mut m, Key::F12);
        bar_to(&mut m, "Source");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Font, &[("GM.sf2", false)]);
        press(&mut m, Key::Down);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadFont(path("/GM.sf2"))));
        // The SoundFont row's list doesn't start anything.
        press(&mut m, Key::F12);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Font, &[("GM.sf2", false)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::LoadBuiltinFont(None)));
    }

    // REQ: UI-8
    #[test]
    fn error_shown_in_warn_colours_and_cleared_after_5_s() {
        let mut m = opened();
        let st = Status::default();
        m.tick(&st, 1_000);
        m.error("can't open /x.mid");
        let mut s = TextScreen::new();
        m.draw(&st, &mut s);
        assert!(row_text(&s, 29).contains("can't open /x.mid"));
        assert_eq!(s.colours[29], WARN);
        assert!(m.is_open(), "the menu stays open");
        m.tick(&st, 5_999);
        m.draw(&st, &mut s);
        assert!(row_text(&s, 29).contains("can't open"));
        m.tick(&st, 6_000);
        m.draw(&st, &mut s);
        assert!(!row_text(&s, 29).contains("can't open"));
        assert_eq!(s.colours[29], STATUS);
        assert!(row_text(&s, 29).contains("F12 close"));
    }

    // REQ: UI-8
    #[test]
    fn settings_cycle_and_send_actions() {
        let mut m = opened();
        bar_to(&mut m, "Settings...");
        press(&mut m, Key::Enter);
        assert_eq!(m.screen, Screen::Settings);
        let display: std::vec::Vec<_> = (0..4).map(|_| press(&mut m, Key::Right)).collect();
        assert_eq!(
            display,
            [
                DisplayMode::On,
                DisplayMode::Status,
                DisplayMode::Off,
                DisplayMode::Auto
            ]
            .map(|d| Some(Action::Setting(Setting::Display(d))))
        );
        assert_eq!(
            press(&mut m, Key::Left),
            Some(Action::Setting(Setting::Display(DisplayMode::Off)))
        );
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::Setting(Setting::PauseForMenu(PauseMode::Always)))
        );
        assert_eq!(
            press(&mut m, Key::Right),
            Some(Action::Setting(Setting::PauseForMenu(PauseMode::Off)))
        );
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Right),
            Some(Action::Setting(Setting::FontVoices(FONT_VOICES_DEFAULT + 5)))
        );
        for _ in 0..20 {
            press(&mut m, Key::Right);
        }
        assert_eq!(m.voices, FONT_VOICES_MAX);
        for _ in 0..20 {
            press(&mut m, Key::Left);
        }
        assert_eq!(m.key(Key::Right, SHIFT), Some(Action::Setting(Setting::FontVoices(2))));
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Left),
            Some(Action::Setting(Setting::Speaker(SpeakerMode::Off)))
        );
        // The SID's chips (2 by default) and model (6581), each toggled (PLAN M9.3).
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Right), Some(Action::Setting(Setting::SidChips(1))));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Setting(Setting::SidChips(2))));
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Left), Some(Action::Setting(Setting::Sid8580(true))));
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "SID model") && screen_has(&s, "8580"));
        // How much Morse the red LED sends (UI-13): changes by default, cycled.
        press(&mut m, Key::Down);
        assert!(screen_has(&s, "Morse (red LED)") && screen_has(&s, "changes"));
        assert_eq!(
            press(&mut m, Key::Right),
            Some(Action::Setting(Setting::Morse(MorseLevel::All)))
        );
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::Setting(Setting::Morse(MorseLevel::Off)))
        );
        press(&mut m, Key::Down);
        assert_eq!(m.cursor, 0, "settings wrap");
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "off (blank until a key)"));
    }

    // REQ: UI-13, BRD-1
    #[test]
    fn the_morse_setting_names_the_boards_light() {
        use crate::ui::morse::Lamp;
        let shown = |lamp: Option<Lamp>| {
            let mut m = opened();
            if let Some(l) = lamp {
                m.set_morse_lamp(l);
            }
            bar_to(&mut m, "Settings...");
            press(&mut m, Key::Enter);
            let mut s = TextScreen::new();
            m.draw(&Status::default(), &mut s);
            [
                "Morse (red LED)",
                "Morse (backlight)",
                "Morse (LED)",
                "Morse (no light)",
            ]
            .into_iter()
            .filter(|t| screen_has(&s, t))
            .collect::<std::vec::Vec<_>>()
        };
        assert_eq!(shown(None), ["Morse (red LED)"], "the Fruit Jam's, by default");
        assert_eq!(shown(Some(Lamp::Backlight)), ["Morse (backlight)"]);
        assert_eq!(shown(Some(Lamp::BoardLed)), ["Morse (LED)"]);
        assert_eq!(shown(Some(Lamp::WirelessLed)), ["Morse (LED)"]);
        assert_eq!(shown(Some(Lamp::None)), ["Morse (no light)"]);
        assert_eq!(Lamp::RedLed.on_text(), "on the red LED");
        assert_eq!(Lamp::BoardLed.on_text(), "on the Plus 2's LED");
        assert_eq!(Lamp::WirelessLed.on_text(), "on the Plus 2 W's LED");
        assert_eq!(Lamp::Backlight.on_text(), "on the GFX Pack's backlight");
    }

    // REQ: UI-8
    #[test]
    fn draw_puts_status_on_27_to_29_and_nothing_else_when_closed() {
        let mut m = Menu::new();
        let mut st = Status {
            playing: Some(Source::GenEngines),
            style: StyleId::House,
            track: 0x7f3a_1c2e,
            bar: 17,
            bars: 96,
            section: Some(SectionKind::Build),
            bpm: 124,
            core0_pct: 54,
            core1_pct: 71,
            ..Status::default()
        };
        let mut s = TextScreen::new();
        s.put(5, 5, b"left over");
        m.draw(&st, &mut s);
        for r in 0..STATUS_ROW {
            assert!(s.row_is_blank(r), "row {r} not blank while closed");
        }
        assert_eq!(
            row_text(&s, 27).trim_end(),
            " > Generator (engines)  House  track 7f3a1c2e  bar 17/96  build  124 BPM"
        );
        assert!(row_text(&s, 28).starts_with(" core 0 54%  core 1 71%  late 0"));
        assert!(row_text(&s, 29).contains("F12 menu"));
        assert!((27..30).all(|r| s.colours[r] == STATUS));

        st.playing = Some(Source::File);
        st.file.push_str("song.xm").unwrap();
        st.paused = true;
        m.draw(&st, &mut s);
        assert_eq!(row_text(&s, 27).trim_end(), " > File  song.xm  paused");

        press(&mut m, Key::F12);
        m.draw(&st, &mut s);
        assert_eq!(s.colours[0], TITLE);
        assert_eq!(s.colours[FIRST_ITEM_ROW], BAR);
        assert!(row_text(&s, 0).contains("pico2plus-synth"));
        assert!(row_text(&s, 2).starts_with(" > Source"));
        assert_eq!(&row_text(&s, 2)[VALUE_COL..VALUE_COL + 9], "Generator");
        assert!(!s.row_is_blank(27));
    }

    // REQ: UI-8
    #[test]
    fn version_shows_on_the_bottom_line_cut_to_fit_the_hints() {
        let mut m = Menu::new();
        let mut s = TextScreen::new();
        let st = Status {
            version: "v0.1.0 2001-02-03 14:03",
            ..Status::default()
        };
        // Closed: the long hints leave room for the version and date, not the time.
        m.draw(&st, &mut s);
        let row = row_text(&s, ROWS - 1);
        assert!(
            row.starts_with(" v0.1.0 2001-02-03 ") && !row.contains("14:03"),
            "{row}"
        );
        assert!(row.ends_with("Space stop/start "), "{row}");
        // Open: all of it.
        press(&mut m, Key::F12);
        m.draw(&st, &mut s);
        assert!(row_text(&s, ROWS - 1).starts_with(" v0.1.0 2001-02-03 14:03 "));
        assert_eq!(fit_words("abc def", 2), "");
        assert_eq!(fit_words("abc def", 6), "abc");
    }

    // REQ: UI-8
    #[test]
    fn tick_takes_the_home_mood_only_while_closed() {
        let mut m = Menu::new();
        assert_eq!(m.mood, Mood::default());
        let st = Status {
            style: StyleId::Acid,
            mood: Mood {
                energy: 10,
                ..Mood::default()
            },
            ..Status::default()
        };
        m.tick(&st, 0);
        assert_eq!((m.style, m.mood.energy), (StyleId::Acid, 10));
        press(&mut m, Key::F12);
        bar_to(&mut m, "Energy");
        press(&mut m, Key::Right);
        m.tick(&st, 100);
        assert_eq!(m.mood.energy, 15, "not overwritten while open");
    }

    // REQ: UI-8, UI-11
    #[test]
    fn a_pulled_card_empties_the_list_and_an_inserted_one_refreshes_it() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        assert!(matches!(press(&mut m, Key::Enter), Some(Action::List(_))));
        list(&mut m, "/synth", ListKind::Play, &[("a.mid", false), ("mods", true)]);
        assert_eq!(m.count, 2);

        assert_eq!(m.set_card(CardState::Out), None);
        assert_eq!(m.count, 0, "the listing empties");
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "(no card)"));
        assert!(!screen_has(&s, "a.mid"));
        assert_eq!(press(&mut m, Key::Enter), None, "nothing to open");

        // Back in: the same folder is read again.
        assert_eq!(m.set_card(CardState::In), Some(Action::List(path("/synth"))));
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "Reading the card..."));
        list(&mut m, "/synth", ListKind::Play, &[("b.mod", false)]);
        assert_eq!(names(&m), ["b.mod"]);
        assert_eq!(m.set_card(CardState::In), None, "no change, no refresh");

        // On the main screen nothing needs reading. (Back from /synth goes up to `/` first.)
        leave_list(&mut m);
        m.set_card(CardState::Out);
        assert_eq!(m.set_card(CardState::In), None);
    }

    // REQ: UI-8, UI-11
    #[test]
    fn eject_item_ejects_and_takes_the_card_back() {
        let mut m = opened();
        bar_to(&mut m, "Eject the card");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Eject));
        assert!(!m.is_open(), "the menu closes");
        m.set_card(CardState::Ejected);
        assert_eq!(m.card(), CardState::Ejected);
        assert_eq!(press(&mut m, Key::F12), Some(Action::Opened));
        bar_to(&mut m, "Take the card back");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Eject));

        // An ejected card's list says it is safe to remove.
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        m.set_card(CardState::Ejected);
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "(card ejected: safe to remove)"));
    }

    /// The menu with the drum machine on the Source row (Left from the first source wraps to it).
    fn drum_menu() -> Menu {
        let mut m = opened();
        press(&mut m, Key::Left);
        assert_eq!(m.source, Source::Drums);
        m
    }

    fn drum_status() -> Status {
        let mut st = Status::default();
        let d = &mut st.drum;
        d.kit.push_str("Oberheim DMX").unwrap();
        d.bank.push_str("Factory").unwrap();
        d.pattern = 2;
        d.patterns = 34;
        d.pattern_name.push_str("House 3").unwrap();
        d.chains = 4;
        d.bpm = 124;
        d.swing = 54;
        st
    }

    // REQ: DRM-4, UI-8
    #[test]
    fn the_drum_machine_has_its_own_rows() {
        let mut m = drum_menu();
        let mut s = TextScreen::new();
        m.tick(&drum_status(), 0);
        m.draw(&drum_status(), &mut s);
        for row in [
            "Kit", "Bank", "Pattern", "Chain", "Tempo", "Swing", "Edit...", "Pads...",
        ] {
            assert!(screen_has(&s, row), "{row}");
        }
        for hidden in ["Style", "Energy", "New track", "Next section"] {
            assert!(!screen_has(&s, hidden), "{hidden} shown for the drum machine");
        }
        assert!(screen_has(&s, "Oberheim DMX") && screen_has(&s, "3/34  House 3"));
        assert!(screen_has(&s, "124 BPM") && screen_has(&s, "54 %") && screen_has(&s, "off"));
        // The other sources don't show them.
        press(&mut m, Key::Right);
        m.draw(&drum_status(), &mut s);
        assert!(!screen_has(&s, "Swing") && !screen_has(&s, "Kit "));
        // Enter on the Source row starts it; Space then stops and starts it again.
        press(&mut m, Key::Left);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Start(Source::Drums)));
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Stop));
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Start(Source::Drums)));
    }

    /// What the GFX Pack's button `b` with `g` sends `m` now, as the firmware's glue does (SPEC §15.5).
    fn gfx_press(m: &mut Menu, b: usize, g: crate::ui::gesture::Gesture) -> Option<Option<Action>> {
        use crate::ui::gesture::{Layout, MenuAction};
        match Layout::Five.action(b, g)?.resolve(m.steps_here())? {
            MenuAction::Key(k) => Some(press(m, k)),
            _ => None,
        }
    }

    // REQ: DRM-4, UI-8, UI-12
    #[test]
    fn b_long_steps_the_kit_and_bank_rows_on_the_gfx_pack_and_c_loads() {
        use crate::ui::gesture::Gesture::{Long, Short};
        const A: usize = 0;
        const B: usize = 1;
        const C: usize = 2;
        let mut m = drum_menu();
        bar_to(&mut m, "Kit");
        assert!(m.steps_here());
        // B long: the next kit is shown; A long the previous; C loads the one shown. (Held on there is no repeat:
        // `holding_b_steps_once_on_kit_and_source`.)
        assert_eq!(
            gfx_press(&mut m, B, Long),
            Some(Some(Action::Drum(DrumAction::KitStep(1))))
        );
        assert_eq!(
            gfx_press(&mut m, A, Long),
            Some(Some(Action::Drum(DrumAction::KitStep(-1))))
        );
        assert_eq!(
            gfx_press(&mut m, C, Short),
            Some(Some(Action::Drum(DrumAction::LoadKit)))
        );
        assert!(m.is_open());
        bar_to(&mut m, "Bank");
        assert_eq!(
            gfx_press(&mut m, B, Long),
            Some(Some(Action::Drum(DrumAction::BankStep(1))))
        );
        assert_eq!(
            gfx_press(&mut m, C, Short),
            Some(Some(Action::Drum(DrumAction::LoadBank)))
        );
        // Any other row that takes Left/Right steps too: Tempo up by 5 (the menu's own tempo, 120).
        bar_to(&mut m, "Tempo");
        assert_eq!(
            gfx_press(&mut m, B, Long),
            Some(Some(Action::Drum(DrumAction::Tempo(125))))
        );
        // A row without a value: B long pages as before (the bar moves down, nothing is sent), and held on does
        // nothing.
        bar_to(&mut m, "Edit...");
        assert!(!m.steps_here());
        let before = m.cursor;
        assert_eq!(gfx_press(&mut m, B, Long), Some(None));
        assert!(m.cursor > before, "paged from {before} to {}", m.cursor);
        // The settings step as well; the closed menu doesn't.
        let mut m = Menu::new();
        assert!(!m.steps_here());
        press(&mut m, Key::F12);
        bar_to(&mut m, "Settings...");
        assert!(!m.steps_here());
        press(&mut m, Key::Enter);
        assert!(m.steps_here());
        assert!(matches!(gfx_press(&mut m, B, Long), Some(Some(Action::Setting(_)))));
    }

    /// The GFX Pack's button `b` pressed and held for each of `holds` (ms, a release of 200 ms after each) through its
    /// own detector, each gesture sent to `m` as the firmware's glue does: what the menu returned for each (a gesture
    /// that resolved to nothing is left out).
    fn gfx_holds(m: &mut Menu, b: usize, holds: &[u32]) -> std::vec::Vec<Option<Action>> {
        use crate::ui::gesture::{Layout, SAMPLE_MS};
        let mut d = Layout::Five.detector(b);
        let mut out = std::vec::Vec::new();
        let mut t = 0_u32;
        let mut runs = std::vec![(false, 50_u32)];
        for &h in holds {
            runs.extend([(true, h), (false, 200)]);
        }
        runs.push((false, 600));
        for (level, ms) in runs {
            for _ in 0..ms / SAMPLE_MS {
                if let Some(g) = d.tick(level, t) {
                    out.extend(gfx_press(m, b, g));
                }
                t += SAMPLE_MS;
            }
        }
        out
    }

    // REQ: UI-12, DRM-4
    #[test]
    fn holding_b_steps_once_on_kit_and_source() {
        const B: usize = 1;
        let next_kit = || Some(Action::Drum(DrumAction::KitStep(1)));
        // Owner: one step per long press however long it is held; release to step again.
        let mut m = drum_menu();
        bar_to(&mut m, "Kit");
        for hold in [1000, 3000] {
            assert_eq!(gfx_holds(&mut m, B, &[hold]), [next_kit()], "Kit held {hold} ms");
        }
        assert_eq!(gfx_holds(&mut m, B, &[3000, 1000]), [next_kit(), next_kit()]);
        // Source (9 entries; a step only changes what the row shows, so nothing is returned).
        let mut m = opened();
        assert!(m.steps_here());
        let before = m.source;
        let mut n = 0;
        for hold in [1000, 3000] {
            assert_eq!(gfx_holds(&mut m, B, &[hold]), [None], "Source held {hold} ms");
            n += 1;
            assert_eq!(m.source, cycle(&Source::ALL, before, n), "Source held {hold} ms");
        }
        assert_eq!(gfx_holds(&mut m, B, &[1000, 1000]), [None, None]);
        assert_eq!(m.source, cycle(&Source::ALL, before, n + 2));
    }

    // REQ: DRM-4, DRM-5, DRM-8, UI-8
    #[test]
    fn kit_and_bank_rows_step_through_the_card_and_load_on_enter() {
        let mut m = drum_menu();
        bar_to(&mut m, "Kit");
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::KitStep(1))));
        assert_eq!(press(&mut m, Key::Left), Some(Action::Drum(DrumAction::KitStep(-1))));
        assert_eq!(
            press(&mut m, Key::Char(b'l')),
            Some(Action::Drum(DrumAction::KitJump(b'l')))
        );
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Drum(DrumAction::LoadKit)));
        assert!(m.is_open(), "loading a kit keeps the menu open");
        // The kit shown but not loaded says so.
        let mut st = drum_status();
        st.drum.kit_pick.push_str("Linn LinnDrum").unwrap();
        let mut s = TextScreen::new();
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "Linn LinnDrum") && screen_has(&s, "Enter loads"));
        bar_to(&mut m, "Bank");
        assert_eq!(m.key(Key::Right, SHIFT), Some(Action::Drum(DrumAction::BankStep(1))));
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Drum(DrumAction::LoadBank)));
        // Letters elsewhere do nothing on the main screen.
        assert_eq!(press(&mut m, Key::Char(b'l')), None);
        // Edit: the grid editor (PLAN M8.32).
        bar_to(&mut m, "Edit...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Drum(DrumAction::Edit)));
        // Pads: the kit from the keyboard (SPEC §16.13).
        bar_to(&mut m, "Pads...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::Drum(DrumAction::Pads)));
    }

    /// The drum machine's status with the Kit row showing `kit` and the Bank row `bank` (not loaded yet).
    fn picked(kit: &str, bank: &str) -> Status {
        let mut st = drum_status();
        st.drum.kit_pick.push_str(kit).unwrap();
        st.drum.bank_pick.push_str(bank).unwrap();
        st
    }

    // REQ: DRM-4, UI-8
    #[test]
    fn kit_and_bank_rows_say_that_enter_loads_them() {
        let mut m = drum_menu();
        let mut s = TextScreen::new();
        let row = |m: &Menu, s: &TextScreen| row_text(s, FIRST_ITEM_ROW + m.cursor);
        for (label, help, pick, loaded) in [
            (
                "Kit",
                "Left/Right choose a kit, Enter/select loads it",
                "Linn LinnDrum",
                "Oberheim DMX",
            ),
            (
                "Bank",
                "Left/Right choose a bank, Enter/select loads it",
                "dnb.json",
                "Factory",
            ),
        ] {
            bar_to(&mut m, label);
            // Nothing picked: the help line says how the row works; the row shows the loaded one, unmarked.
            m.draw(&drum_status(), &mut s);
            assert!(
                row_text(&s, HELP_ROW).contains(help),
                "{label}: {:?}",
                row_text(&s, HELP_ROW)
            );
            assert!(
                row(&m, &s).contains(loaded) && !row(&m, &s).contains('*'),
                "{:?}",
                row(&m, &s)
            );
            assert!(!screen_has(&s, "(Enter loads)"));
            // Picked, not loaded: marked, and says Enter loads it.
            m.draw(&picked("Linn LinnDrum", "dnb.json"), &mut s);
            let want = std::format!("*{pick} (Enter loads)");
            assert!(row(&m, &s).contains(&want), "{label}: {:?}", row(&m, &s));
            // While it loads: the spinner's text, not the hint (Kit), and once loaded the mark is gone.
            let mut done = picked("Linn LinnDrum", "dnb.json");
            done.drum.kit.clear();
            done.drum.kit.push_str("Linn LinnDrum").unwrap();
            done.drum.bank.clear();
            done.drum.bank.push_str("dnb.json").unwrap();
            m.draw(&done, &mut s);
            assert!(
                row(&m, &s).contains(pick) && !row(&m, &s).contains('*'),
                "{:?}",
                row(&m, &s)
            );
            assert!(!screen_has(&s, "(Enter loads)"));
            assert!(row_text(&s, HELP_ROW).contains(help));
        }
        // Elsewhere the usual help line.
        bar_to(&mut m, "Pattern");
        m.draw(&picked("Linn LinnDrum", "dnb.json"), &mut s);
        assert!(row_text(&s, HELP_ROW).contains("Left/Right change (Shift: by 1)  Enter pick"));
        // Loading: no "(Enter loads)" on the Kit row.
        bar_to(&mut m, "Kit");
        let mut st = picked("Linn LinnDrum", "Factory");
        st.drum.loading = true;
        m.draw(&st, &mut s);
        assert!(row(&m, &s).contains("*Linn LinnDrum") && row(&m, &s).contains("loading..."));
        assert!(!screen_has(&s, "(Enter loads)"));
    }

    // REQ: DRM-4, UI-8, BRD-1
    #[test]
    fn built_in_kits_are_marked_on_the_kit_row() {
        // Owner: a kit from flash says so, `(built in)` on the big screen, `+` on the LCD.
        let mut m = drum_menu();
        let mut s = TextScreen::new();
        bar_to(&mut m, "Kit");
        let row = |m: &Menu, s: &TextScreen| row_text(s, FIRST_ITEM_ROW + m.cursor);
        let mut st = drum_status();
        st.drum.kit.clear();
        st.drum.kit.push_str("builtin:TR-909 JGB").unwrap();
        m.draw(&st, &mut s);
        assert!(row(&m, &s).contains("TR-909 JGB (built in)"), "{:?}", row(&m, &s));
        assert!(!screen_has(&s, "builtin:"));
        m.draw_small(&st, &mut s);
        let r = small_bar_row(&s);
        assert!(row_text(&s, r).contains("+TR-909 JGB"), "{:?}", row_text(&s, r));
        // Picked, not loaded: still `*` before it, and the built-in mark.
        let picked = picked("builtin:CR-78 oceansonmars", "Factory");
        m.draw(&picked, &mut s);
        assert!(
            row(&m, &s).contains("*CR-78 oceansonmars (built in) (Enter loads)"),
            "{:?}",
            row(&m, &s)
        );
        m.draw_small(&picked, &mut s);
        let r = small_bar_row(&s);
        assert!(row_text(&s, r).contains("*+CR-78"), "{:?}", row_text(&s, r));
        // The card's kit of the same name: unmarked, and not the loaded built-in one.
        let mut card = st.clone();
        card.drum.kit_pick.push_str("TR-909 JGB").unwrap();
        m.draw(&card, &mut s);
        assert!(row(&m, &s).contains("*TR-909 JGB (Enter loads)"), "{:?}", row(&m, &s));
        // The engines generator's Drums row too.
        let m = opened();
        st.drum.gen_kit = true;
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "TR-909 JGB (built in)") && !screen_has(&s, "builtin:"));
    }

    // REQ: DRM-4, UI-8, BRD-1
    #[test]
    fn kit_and_bank_rows_say_that_enter_loads_them_on_the_small_layout() {
        let mut m = drum_menu();
        let mut s = TextScreen::new();
        for (label, pick) in [("Kit", "*Linn Linn~"), ("Bank", "*dnb.json")] {
            bar_to(&mut m, label);
            m.draw_small(&drum_status(), &mut s);
            let r = small_bar_row(&s);
            assert!(!row_text(&s, r).contains('*'), "{:?}", row_text(&s, r));
            assert!(row_text(&s, 7).starts_with(" c0 "), "{:?}", row_text(&s, 7));
            // Picked: `*` before the name, row 7 says what loads it (the GFX Pack's C is select).
            m.draw_small(&picked("Linn LinnDrum", "dnb.json"), &mut s);
            let r = small_bar_row(&s);
            assert_eq!(&row_text(&s, r)[..SMALL_COLS], std::format!(">{label:<9}{pick:<11}"));
            // And that B long steps (was `*: Enter/C loads it`).
            assert_eq!(row_text(&s, 7).trim_end(), "*:Blong next, C loads");
            // An error wins over the hint.
            m.error("no kit");
            m.draw_small(&picked("Linn LinnDrum", "dnb.json"), &mut s);
            assert!(row_text(&s, 7).starts_with("no kit"));
            m.error("");
        }
        // The bar elsewhere: the loads again, the marks stay.
        bar_to(&mut m, "Pattern");
        m.draw_small(&picked("Linn LinnDrum", "dnb.json"), &mut s);
        assert!(row_text(&s, 7).starts_with(" c0 "), "{:?}", row_text(&s, 7));
    }

    // REQ: DRM-4, UI-8
    #[test]
    fn pattern_chain_tempo_and_swing_change_in_their_ranges() {
        let mut m = drum_menu();
        m.tick(&drum_status(), 0);
        bar_to(&mut m, "Pattern");
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::Pattern(3))));
        // The snapshot lags: the menu keeps its own number meanwhile.
        m.tick(&drum_status(), 100);
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::Pattern(4))));
        for _ in 0..4 {
            press(&mut m, Key::Left);
        }
        assert_eq!(
            press(&mut m, Key::Left),
            Some(Action::Drum(DrumAction::Pattern(33))),
            "wraps"
        );
        bar_to(&mut m, "Chain");
        assert_eq!(
            press(&mut m, Key::Left),
            Some(Action::Drum(DrumAction::Chain(4))),
            "wraps to the last"
        );
        assert_eq!(
            press(&mut m, Key::Right),
            Some(Action::Drum(DrumAction::Chain(0))),
            "then off"
        );
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::Chain(1))));
        bar_to(&mut m, "Tempo");
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::Tempo(129))));
        assert_eq!(m.key(Key::Left, SHIFT), Some(Action::Drum(DrumAction::Tempo(128))));
        let mut last = None;
        for _ in 0..40 {
            last = press(&mut m, Key::Right);
        }
        assert_eq!(last, Some(Action::Drum(DrumAction::Tempo(200))));
        for _ in 0..40 {
            last = press(&mut m, Key::Left);
        }
        assert_eq!(last, Some(Action::Drum(DrumAction::Tempo(60))));
        bar_to(&mut m, "Swing");
        assert_eq!(press(&mut m, Key::Right), Some(Action::Drum(DrumAction::Swing(55))));
        for _ in 0..30 {
            last = press(&mut m, Key::Right);
        }
        assert_eq!(last, Some(Action::Drum(DrumAction::Swing(75))));
        for _ in 0..30 {
            last = press(&mut m, Key::Left);
        }
        assert_eq!(last, Some(Action::Drum(DrumAction::Swing(50))));
        // Once the hold is over the firmware's numbers count again.
        m.tick(&drum_status(), 10 * PLAYING_HOLD_MS);
        assert_eq!(m.drum.swing, 54);
        // A bank without patterns: the Pattern row does nothing.
        m.tick(&Status::default(), 20 * PLAYING_HOLD_MS);
        bar_to(&mut m, "Pattern");
        assert_eq!(press(&mut m, Key::Right), None);
    }

    // REQ: DRM-4, UI-8
    #[test]
    fn the_status_line_shows_the_drum_machine() {
        let m = Menu::new();
        let mut st = drum_status();
        st.playing = Some(Source::Drums);
        let mut s = TextScreen::new();
        m.draw(&st, &mut s);
        let line = row_text(&s, STATUS_ROW);
        assert!(
            line.contains("> Drum machine  Oberheim DMX  House 3 (3/34)  124 BPM  swing 54%"),
            "{line}"
        );
        st.drum.chain = 2;
        st.drum.chain_name.push_str("House set").unwrap();
        m.draw(&st, &mut s);
        assert!(row_text(&s, STATUS_ROW).contains("chain House set"));
    }

    // REQ: GEN-15, UI-8
    #[test]
    fn every_style_name_fits_its_column_and_jazz_is_nice() {
        // SPEC §13.15.7: the widest style name fits from the value column on.
        for st in StyleId::ALL {
            assert!(VALUE_COL + style_name(st).len() <= COLS, "{st:?}");
        }
        assert_eq!(style_name(StyleId::Jazz), "Jazz (nice)");
    }

    /// The menu on the Source row with *Network* chosen.
    fn on_network() -> Menu {
        let mut m = opened();
        while m.source != Source::Network {
            press(&mut m, Key::Right);
        }
        m
    }

    /// A network state: the chip, the SSID set ("" none), the link and the last join's error.
    fn net(chip: bool, ssid: &str, link: NetLink, error: &'static str) -> NetState {
        let mut n = NetState::new();
        n.chip = chip;
        n.ssid.push_str(ssid).unwrap();
        n.link = link;
        n.error = error;
        n
    }

    /// The *Network* list's rows (`small`: the 21 × 8 layout's list rows 1–5; else the 80 × 30 list's rows from
    /// `LIST_ROW`), trimmed, after listing `folder` with `names` under `state`.
    fn net_rows(
        state: &NetState,
        folder: &str,
        names: &[(&str, bool)],
        small: bool,
    ) -> std::vec::Vec<std::string::String> {
        let mut m = on_network();
        press(&mut m, Key::Enter);
        *m.net_state_mut() = state.clone();
        list(&mut m, folder, ListKind::Net, names);
        let mut s = TextScreen::new();
        let rows = if small {
            m.draw_small(&Status::default(), &mut s);
            1..6
        } else {
            m.draw(&Status::default(), &mut s);
            LIST_ROW..LIST_ROW + 6
        };
        let cut = if small { SMALL_COLS } else { COLS };
        rows.map(|r| row_text(&s, r)[..cut].trim().trim_start_matches('>').trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    }

    // REQ: NET-1, UI-8
    #[test]
    fn the_empty_network_top_says_why_on_the_big_screen() {
        let cases: [(NetState, &[&str]); 7] = [
            (net(false, "Home", NetLink::Up, ""), &["No Wi-Fi on this board"]),
            (
                net(true, "", NetLink::Down, ""),
                &[
                    "Wi-Fi not set up:",
                    "config set wifi.ssid NAME",
                    "config set wifi.password PW",
                    "config save, wifi join",
                ],
            ),
            // No network set beats an old link state.
            (net(true, "", NetLink::Up, ""), &["Wi-Fi not set up:"]),
            (net(true, "Home", NetLink::Down, ""), &["Wi-Fi not joined: wifi join"]),
            (
                net(true, "Home", NetLink::Down, "timed out"),
                &["Wi-Fi not joined: wifi join", "(last try: timed out)"],
            ),
            (net(true, "Home", NetLink::Joining, ""), &["Joining Home..."]),
            (
                net(true, "Home", NetLink::Up, ""),
                &[
                    "No media servers found, no radio stations:",
                    "config set radio.1 URL NAME",
                ],
            ),
        ];
        for (state, want) in cases {
            let got = net_rows(&state, "/", &[], false);
            assert!(got.len() >= want.len(), "{state:?}: {got:?}");
            assert_eq!(got[..want.len()], *want, "{state:?}");
            assert!(!got.iter().any(|t| t.contains("(nothing here)")), "{state:?}");
        }
    }

    // REQ: NET-1, UI-8
    #[test]
    fn the_empty_network_top_says_why_on_the_lcd() {
        let cases: [(NetState, &[&str]); 6] = [
            (net(false, "", NetLink::Down, ""), &["No Wi-Fi on board"]),
            (
                net(true, "", NetLink::Down, ""),
                &[
                    "No Wi-Fi set up:",
                    "config set wifi.ssid",
                    "+ wifi.password",
                    "config save",
                    "then wifi join",
                ],
            ),
            (
                net(true, "Home", NetLink::Down, ""),
                &["Not joined to Wi-Fi:", "wifi join"],
            ),
            (
                net(true, "Home", NetLink::Down, "no answer from the Wi-Fi chip"),
                &["Not joined to Wi-Fi:", "wifi join", "no answer from the ~"],
            ),
            // A long SSID is cut with `~` in the 21st cell; bytes the font lacks show as `?`.
            (
                net(true, "A very long network\u{e9}", NetLink::Joining, ""),
                &["Joining A very long~"],
            ),
            (
                net(true, "Home", NetLink::Up, ""),
                &["No servers/stations", "config set radio.1", "URL NAME"],
            ),
        ];
        for (state, want) in cases {
            let got = net_rows(&state, "/", &[], true);
            assert_eq!(got, *want, "{state:?}");
            assert!(got.iter().all(|t| t.len() <= SMALL_COLS));
        }
        // The SSID's non-ASCII bytes as `?` (here on the big screen, which has room for it all).
        let got = net_rows(&net(true, "Caf\u{e9}", NetLink::Joining, ""), "/", &[], false);
        assert_eq!(got[0], "Joining Caf??...");
    }

    // REQ: NET-1, UI-8
    #[test]
    fn a_network_list_with_entries_or_below_the_top_is_unchanged() {
        let states = [
            net(false, "", NetLink::Down, ""),
            net(true, "", NetLink::Down, ""),
            net(true, "Home", NetLink::Down, "timed out"),
            net(true, "Home", NetLink::Joining, ""),
            net(true, "Home", NetLink::Up, ""),
        ];
        for small in [false, true] {
            // The radio folder (listed with or without a server, joined or not): only it.
            for st in &states {
                assert_eq!(
                    net_rows(st, "/", &[("Internet radio", true)], small),
                    ["Internet radio/"]
                );
                // An empty folder below the top still says "(nothing here)".
                assert_eq!(net_rows(st, "/NAS/Empty", &[], small), ["(nothing here)"]);
            }
        }
    }

    /// The name under the bar.
    fn at_bar(m: &Menu) -> std::string::String {
        std::string::String::from_utf8(m.entry(m.cursor).unwrap().as_bytes().to_vec()).unwrap()
    }

    // REQ: NET-1, UI-8
    #[test]
    fn back_goes_up_the_network_list_to_its_top_then_leaves() {
        let mut m = on_network();
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/"))));
        list(&mut m, "/", ListKind::Net, &[("NAS", true), ("Internet radio", true)]);
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetList(path("/Internet radio")))
        );
        list(&mut m, "/Internet radio", ListKind::Net, &[("Groove Salad", false)]);
        // Back (Escape: the GFX Pack's D, the gesture layer's back) goes up, the bar on the folder left.
        assert_eq!(press(&mut m, Key::Escape), Some(Action::NetList(path("/"))));
        assert_eq!(m.screen, Screen::Files(ListKind::Net));
        list(&mut m, "/", ListKind::Net, &[("NAS", true), ("Internet radio", true)]);
        assert_eq!(at_bar(&m), "Internet radio");
        // So the other branch is reached with buttons only.
        press(&mut m, Key::Up);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/NAS"))));
        list(&mut m, "/NAS", ListKind::Net, &[("Music", true)]);
        assert_eq!(press(&mut m, Key::Escape), Some(Action::NetList(path("/"))));
        list(&mut m, "/", ListKind::Net, &[("NAS", true), ("Internet radio", true)]);
        assert_eq!(at_bar(&m), "NAS");
        // At the top Back leaves for the main screen, and the list opens at the top again.
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.screen, Screen::Main);
        assert!(m.is_open());
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/"))));
    }

    // REQ: UI-8
    #[test]
    fn back_goes_up_a_card_list_to_its_top_then_leaves() {
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Play, &[("demo", true), ("music", true)]);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music"))));
        list(
            &mut m,
            "/music",
            ListKind::Play,
            &[("a.mid", false), ("house", true), ("techno", true)],
        );
        while at_bar(&m) != "house" {
            press(&mut m, Key::Down);
        }
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/music/house"))));
        list(&mut m, "/music/house", ListKind::Play, &[("b.mid", false)]);
        assert_eq!(press(&mut m, Key::Escape), Some(Action::List(path("/music"))));
        list(
            &mut m,
            "/music",
            ListKind::Play,
            &[("a.mid", false), ("house", true), ("techno", true)],
        );
        assert_eq!(at_bar(&m), "house");
        assert_eq!(press(&mut m, Key::Escape), Some(Action::List(path("/"))));
        list(&mut m, "/", ListKind::Play, &[("demo", true), ("music", true)]);
        assert_eq!(at_bar(&m), "music");
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.screen, Screen::Main);

        // The start folder is a top too (Backspace still goes above it); the SoundFont list goes up as well.
        m.set_start(START);
        bar_to(&mut m, "SoundFont...");
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true)]);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::List(path("/synth/fonts"))));
        list(&mut m, "/synth/fonts", ListKind::Font, &[("a.sf2", false)]);
        assert_eq!(press(&mut m, Key::Escape), Some(Action::List(path("/synth"))));
        list(&mut m, "/synth", ListKind::Font, &[("fonts", true)]);
        assert_eq!(at_bar(&m), "fonts");
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.screen, Screen::Main);

        // No card: nothing to list above, Back leaves.
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        list(&mut m, "/synth", ListKind::Play, &[("mods", true)]);
        press(&mut m, Key::Enter);
        list(&mut m, "/synth/mods", ListKind::Play, &[]);
        m.set_card(CardState::Out);
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.screen, Screen::Main);
    }

    // REQ: NET-1, UI-8
    #[test]
    fn an_empty_network_top_is_listed_again_when_asked_and_nothing_else() {
        let mut m = on_network();
        assert_eq!(m.net_relist(), None, "not on the Network list");
        press(&mut m, Key::Enter);
        assert_eq!(m.net_relist(), None, "already listing");
        list(&mut m, "/", ListKind::Net, &[]);
        assert_eq!(m.net_relist(), Some(Action::NetList(path("/"))));
        assert!(m.listing);
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        assert_eq!(m.net_relist(), None, "not empty");
        press(&mut m, Key::Enter);
        list(&mut m, "/NAS", ListKind::Net, &[]);
        assert_eq!(m.net_relist(), None, "below the top");
        press(&mut m, Key::Backspace);
        list(&mut m, "/", ListKind::Net, &[]);
        press(&mut m, Key::F12);
        assert!(!m.is_open());
        assert_eq!(m.net_relist(), None, "the menu is closed");
    }

    // REQ: NET-1, UI-8
    #[test]
    fn the_network_top_says_joining_while_it_is_listed() {
        for small in [false, true] {
            let mut m = on_network();
            assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/"))));
            let mut s = TextScreen::new();
            let draw = |m: &Menu, s: &mut TextScreen| {
                if small {
                    m.draw_small(&Status::default(), s);
                } else {
                    m.draw(&Status::default(), s);
                }
            };
            draw(&m, &mut s);
            assert!(screen_has(&s, "Asking the net"));
            *m.net_state_mut() = net(true, "Home", NetLink::Joining, "");
            draw(&m, &mut s);
            assert!(screen_has(&s, "Joining Home..."));
            assert!(!screen_has(&s, "Asking the net"));
        }
    }

    // REQ: NET-1, UI-8
    #[test]
    fn the_network_source_browses_like_folders_and_plays() {
        let mut m = on_network();
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/"))));
        assert_eq!(m.screen, Screen::Files(ListKind::Net));
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "Asking the network..."));
        // No extension filter: stations and servers as the firmware lists them.
        // (In the firmware's order: the menu keeps it, PLAN M8.34.)
        list(&mut m, "/", ListKind::Net, &[("Internet radio", true), ("NAS", true)]);
        assert_eq!(names(&m), ["Internet radio", "NAS"]);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetList(path("/Internet radio")))
        );
        list(
            &mut m,
            "/Internet radio",
            ListKind::Net,
            &[("Drone Zone", false), ("Groove Salad", false)],
        );
        assert_eq!(names(&m), ["Drone Zone", "Groove Salad"]);
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetPlay(path("/Internet radio/Groove Salad")))
        );
        assert!(!m.is_open());
        // Space stops it and plays it again.
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::Stop));
        assert_eq!(press(&mut m, Key::Char(b' ')), Some(Action::NetAgain));
        // Reopened, the list is where it was; Backspace goes up, not above the top.
        press(&mut m, Key::F12);
        bar_to(&mut m, "Source");
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetList(path("/Internet radio")))
        );
        assert_eq!(press(&mut m, Key::Backspace), Some(Action::NetList(path("/"))));
        assert_eq!(press(&mut m, Key::Backspace), None);
        // Escape goes back to the Source row.
        assert_eq!(press(&mut m, Key::Escape), None);
        assert_eq!(m.current_item(), Some(Item::Source));
    }

    // REQ: NET-1, UI-8
    #[test]
    fn network_entries_that_are_not_mp3_are_greyed_and_refused() {
        let mut m = on_network();
        press(&mut m, Key::Enter);
        m.begin_listing("/NAS/Music", ListKind::Net);
        m.add("Albums", true);
        m.add_greyed("Lossless");
        m.add("Song", false);
        m.end_listing();
        assert_eq!(names(&m), ["Albums", "Lossless", "Song"]);
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), None, "a greyed entry doesn't play");
        let mut s = TextScreen::new();
        m.draw(&Status::default(), &mut s);
        assert!(screen_has(&s, "can't play it"));
        press(&mut m, Key::Down);
        m.draw(&Status::default(), &mut s);
        assert_eq!(
            s.colours[LIST_ROW + 1],
            GREYED_COLOUR,
            "greyed when the bar is elsewhere"
        );
        assert_eq!(
            press(&mut m, Key::Enter),
            Some(Action::NetPlay(path("/NAS/Music/Song")))
        );
        // Enter on a folder lists it in the Network list, not on the card.
        let mut m = on_network();
        press(&mut m, Key::Enter);
        list(&mut m, "/NAS", ListKind::Net, &[("Music", true)]);
        assert_eq!(press(&mut m, Key::Enter), Some(Action::NetList(path("/NAS/Music"))));
    }

    // REQ: NET-1, UI-8
    #[test]
    fn the_card_coming_and_going_leaves_the_network_list_alone() {
        let mut m = on_network();
        press(&mut m, Key::Enter);
        list(&mut m, "/", ListKind::Net, &[("NAS", true)]);
        assert_eq!(m.set_card(CardState::Out), None);
        assert_eq!(names(&m), ["NAS"]);
        assert_eq!(m.set_card(CardState::In), None);
        let mut status = Status {
            playing: Some(Source::Network),
            ..Status::default()
        };
        status.file.push_str("Boards of Canada - Roygbiv").unwrap();
        let mut s = TextScreen::new();
        m.draw(&status, &mut s);
        assert!(row_text(&s, STATUS_ROW).starts_with(" > Network  Boards of Canada - Roygbiv"));
    }

    // REQ: DRM-6, UI-8
    #[test]
    fn the_engines_generator_has_a_drums_row_for_the_kit() {
        let mut m = opened();
        assert_eq!(m.source, Source::GenEngines);
        let mut s = TextScreen::new();
        let mut st = drum_status();
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "Drums") && screen_has(&s, "own") && screen_has(&s, "Enter: kit"));
        // On: the drum machine's kit by name.
        st.drum.gen_kit = true;
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "Oberheim DMX") && screen_has(&s, "Enter: own"));
        st.drum.kit.clear();
        m.draw(&st, &mut s);
        assert!(screen_has(&s, "kit (none: dm kit)"));
        // Enter, Left and Right switch between them (the firmware keeps which).
        bar_to(&mut m, "Drums");
        for k in [Key::Enter, Key::Right, Key::Left] {
            assert_eq!(press(&mut m, k), Some(Action::Drum(DrumAction::GenKit)));
        }
        // Only for the synth engines' generator.
        let mut m = opened();
        press(&mut m, Key::Right);
        assert_eq!(m.source, Source::GenFont);
        m.draw(&st, &mut s);
        assert!(!screen_has(&s, "Drums"));
        let m = drum_menu();
        m.draw(&drum_status(), &mut s);
        assert!(!screen_has(&s, "Drums"));
    }

    /// FNV-1a over every cell and row colour of an 80 × 30 screen.
    fn screen_hash(s: &TextScreen) -> u32 {
        let mut h: u32 = 0x811C_9DC5;
        let mut eat = |b: u8| h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        for (cells, colour) in s.cells.iter().zip(s.colours.iter()) {
            cells.iter().for_each(|&c| eat(c));
            eat(colour.fg);
            eat(colour.bg);
        }
        h
    }

    fn copy(s: &TextScreen) -> TextScreen {
        TextScreen {
            cells: s.cells,
            colours: s.colours,
        }
    }

    /// The screens of a few menu states (closed and playing, the main screen, the bar moved, Settings, a long file
    /// list at its end, an error, the drum machine's rows), drawn by `draw` (80 × 30) or `draw_small` (21 × 8).
    fn sample_screens(small: bool) -> std::vec::Vec<TextScreen> {
        let draw = |m: &Menu, st: &Status, s: &mut TextScreen| {
            if small {
                m.draw_small(st, s);
            } else {
                m.draw(st, s);
            }
        };
        let mut out = std::vec::Vec::new();
        let mut s = TextScreen::new();
        let mut st = Status {
            playing: Some(Source::GenEngines),
            style: StyleId::Techno,
            track: 0x1234_ABCD,
            bar: 17,
            bars: 96,
            bpm: 128,
            core0_pct: 41,
            core1_pct: 73,
            late_blocks: 2,
            version: "v0.9.0 2000-01-01 10:00",
            ..Default::default()
        };
        st.font.push_str("GeneralUser-GS.sf2").unwrap();
        let mut m = Menu::new();
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        press(&mut m, Key::F12);
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        for _ in 0..5 {
            press(&mut m, Key::Down);
        }
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        bar_to(&mut m, "Settings...");
        press(&mut m, Key::Enter);
        press(&mut m, Key::Down);
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        press(&mut m, Key::Escape);
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        m.begin_listing("/synth/midi", ListKind::Play);
        for i in 0..40 {
            m.add(&std::format!("a rather long file name number {i:02}.mid"), i % 7 == 0);
        }
        m.end_listing();
        press(&mut m, Key::End);
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        m.error("the card could not be read: try again");
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        let mut m = drum_menu();
        draw(&m, &drum_status(), &mut s);
        out.push(copy(&s));
        // The Kit row showing a kit not loaded yet, with the bar on it.
        bar_to(&mut m, "Kit");
        let mut st = drum_status();
        st.drum.kit_pick.push_str("Linn LinnDrum").unwrap();
        draw(&m, &st, &mut s);
        out.push(copy(&s));
        out
    }

    // REQ: UI-8, BRD-1
    #[test]
    fn the_80_by_30_screen_is_unchanged_by_the_small_layout() {
        // Hashes of `Menu::draw`'s output taken before the 21 × 8 layout was added (PLAN M10.3). The
        // last seven taken again for the title "pico2plus-synth" (was "fruitjam-synth"; nothing else),
        // and the first five for another date in the sample version.
        let got: std::vec::Vec<u32> = sample_screens(false).iter().map(screen_hash).collect();
        assert_eq!(
            got,
            [
                0xf285_d161,
                0xed14_674c,
                0x5571_32ac,
                0xf8f6_37a4,
                0x839c_1f88,
                0x122a_fa14,
                0xee68_d1c3,
                // Added: the Kit row with a kit picked, not loaded (`*`, "(Enter loads)", its help).
                0x4c03_d840
            ]
        );
    }

    /// The bar's row on a 21 × 8 screen (the only `BAR` row; it must be one of the list's rows 1–5).
    fn small_bar_row(s: &TextScreen) -> usize {
        let bars: std::vec::Vec<usize> = (0..ROWS).filter(|&r| s.colours[r] == BAR).collect();
        assert_eq!(bars.len(), 1, "one selected row: {bars:?}");
        assert!((1..=5).contains(&bars[0]), "row {}", bars[0]);
        assert_eq!(s.cells[bars[0]][0], b'>');
        bars[0]
    }

    // REQ: BRD-1, UI-8
    #[test]
    fn the_small_layout_stays_in_its_21_by_8_corner() {
        use crate::ui::text::{COLS as SCREEN_COLS, NORMAL};
        let screens = sample_screens(true);
        assert_eq!(screens.len(), 8);
        for (k, s) in screens.iter().enumerate() {
            for r in 0..ROWS {
                let from = if r < SMALL_ROWS { SMALL_COLS } else { 0 };
                assert!(
                    s.cells[r][from..SCREEN_COLS].iter().all(|&c| c == b' '),
                    "screen {k} row {r}: {:?}",
                    row_text(s, r)
                );
                if r >= SMALL_ROWS {
                    assert_eq!(s.colours[r], NORMAL, "screen {k} row {r}");
                }
            }
            assert_eq!(s.colours[0], TITLE, "screen {k}");
            assert_eq!(s.colours[6], STATUS, "screen {k}");
            assert!(!row_text(s, 0).trim().is_empty(), "screen {k}: a title");
        }
        // The 80 × 30 draw of the same states fills more than the corner.
        assert!(sample_screens(false).iter().any(|s| !s.row_is_blank(27)));
    }

    // REQ: BRD-1, UI-8
    #[test]
    fn the_selected_line_is_always_on_the_small_screen() {
        let mut s = TextScreen::new();
        let st = Status::default();
        // The main screen, down through every item and round again.
        let mut m = opened();
        let n = m.items().1;
        assert!(n > 5, "more items than a page");
        for step in 0..n + 3 {
            m.draw_small(&st, &mut s);
            let row = small_bar_row(&s);
            let want = small::label_of(m.current_item().unwrap(), false);
            assert!(
                row_text(&s, row)[1..].starts_with(want),
                "step {step}: {:?}",
                row_text(&s, row)
            );
            assert!(
                row_text(&s, 0).contains(&std::format!("{}/{n}", m.cursor + 1)),
                "{:?}",
                row_text(&s, 0)
            );
            press(&mut m, Key::Down);
        }
        // A long file list: down to the end (and past it), up again, End, Home.
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        m.begin_listing("/synth/midi", ListKind::Play);
        for i in 0..40 {
            m.add(&std::format!("song{i:02}.mid"), false);
        }
        m.end_listing();
        let check = |m: &Menu, s: &mut TextScreen| {
            m.draw_small(&st, s);
            let row = small_bar_row(s);
            let want = std::format!("song{:02}.mid", m.cursor);
            assert!(
                row_text(s, row)[1..].starts_with(&want),
                "{want}: {:?}",
                row_text(s, row)
            );
            assert!(row_text(s, 0)[..SMALL_COLS].ends_with(&std::format!("{}/40", m.cursor + 1)));
        };
        for _ in 0..45 {
            check(&m, &mut s);
            press(&mut m, Key::Down);
        }
        assert_eq!(m.cursor, 39);
        for _ in 0..45 {
            check(&m, &mut s);
            press(&mut m, Key::Up);
        }
        press(&mut m, Key::End);
        check(&m, &mut s);
        press(&mut m, Key::PageUp);
        check(&m, &mut s);
        press(&mut m, Key::Home);
        check(&m, &mut s);
        // Settings too.
        leave_list(&mut m);
        bar_to(&mut m, "Settings...");
        press(&mut m, Key::Enter);
        for _ in 0..SETTING_ROWS.len() + 2 {
            m.draw_small(&st, &mut s);
            small_bar_row(&s);
            press(&mut m, Key::Down);
        }
    }

    // REQ: BRD-1, UI-8
    #[test]
    fn long_names_are_cut_cleanly_on_the_small_screen() {
        let mut s = TextScreen::new();
        let st = Status::default();
        let mut m = opened();
        bar_to(&mut m, "Play a file...");
        press(&mut m, Key::Enter);
        let long = "a very long name for a MIDI file.mid";
        let fits = "exactly-20-chars.mid";
        assert_eq!(fits.len(), 20);
        list(
            &mut m,
            "/synth/a folder with a long name/and another one",
            ListKind::Play,
            &[(long, false), (fits, false), ("exactly-20-chars-abc", true)],
        );
        m.draw_small(&st, &mut s);
        let rows: std::vec::Vec<std::string::String> = (0..SMALL_ROWS)
            .map(|r| row_text(&s, r)[..SMALL_COLS].to_string())
            .collect();
        // Sorted: the folder first, then the files.
        assert_eq!(rows[1], ">exactly-20-chars-ab~", "20 + '/' is one too many");
        assert_eq!(rows[2], " a very long name fo~");
        assert_eq!(rows[3], " exactly-20-chars.mid", "fits: no '~'");
        // The title keeps the folder's end.
        assert_eq!(rows[0], "~name/and another one");
        // A long error on the last row, cut the same way.
        m.error("the card could not be read: try again later");
        m.draw_small(&st, &mut s);
        assert_eq!(s.colours[7], WARN);
        assert_eq!(&row_text(&s, 7)[..SMALL_COLS], "the card could not b~");
    }

    // REQ: BRD-1, UI-8
    #[test]
    fn the_small_status_lines_fit() {
        let mut s = TextScreen::new();
        let mut st = Status::default();
        let m = Menu::new();
        m.draw_small(&st, &mut s);
        assert_eq!(&row_text(&s, 6)[..SMALL_COLS], " Stopped             ");
        assert_eq!(&row_text(&s, 7)[..SMALL_COLS], " c0 0% c1 0% L0      ");
        st.playing = Some(Source::GenEngines);
        st.style = StyleId::Techno;
        st.bpm = 128;
        st.core0_pct = 100;
        st.core1_pct = 100;
        st.late_blocks = 4_000_000_000;
        st.track = 0xDEAD_BEEF;
        st.bar = 17;
        st.bars = 96;
        m.draw_small(&st, &mut s);
        assert_eq!(&row_text(&s, 6)[..SMALL_COLS], ">Gen eng Techno 128  ");
        assert_eq!(&row_text(&s, 7)[..SMALL_COLS], " c0 100% c1 100% L40~");
        assert_eq!(s.colours[6], STATUS);
        assert_eq!(s.colours[7], STATUS);
        // Closed, the list's rows say what plays.
        assert!(row_text(&s, 3).contains("track deadbeef"));
        assert!(row_text(&s, 4).contains("bar 17/96"));
        // A file with a long name.
        st.playing = Some(Source::File);
        st.file.push_str("a song with a very long name.mid").unwrap();
        m.draw_small(&st, &mut s);
        assert_eq!(&row_text(&s, 6)[..SMALL_COLS], ">a song with a very ~");
    }
}

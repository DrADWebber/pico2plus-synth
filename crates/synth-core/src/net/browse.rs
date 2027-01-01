// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The menu's *Network* source (PLAN M8.23, REQ NET-1): UPnP media servers and internet radio browsed like folders.
//! The menu shows paths of names (`/Internet radio/Groove Salad`, `/NAS/Music/Album/Track`); this keeps what those
//! names stand for: the servers found (`Servers`), the folder listed last with each entry's object id or URL
//! (`Dir`), and the object ids of the folders the menu went through to get there (`Trail`). `BrowsePipe` reads a
//! ContentDirectory `Browse` answer (HTTP, then SOAP, then DIDL-Lite) in pieces of any size. No heap.
//!
//! The menu moves one folder at a time (Enter: one down, Backspace: one up), so a path is always the trail, the
//! trail less some levels, or the trail plus one name from the folder listed last.
//!
//! **Pages** (PLAN M8.34). A server folder is listed a page at a time in the server's own order: the menu asks for an
//! index window (`Action::NetPage`), and [`PageFetch`] asks the server for it with `Browse`'s `StartingIndex` and
//! `RequestedCount`, `PAGE` entries a request, and says what the page is ([`NetPage`]) from `NumberReturned` and
//! `TotalMatches`. The next track ([`Dir`]'s `index`) is looked up by index the same way, so it doesn't matter which
//! page the menu shows. Servers that get it wrong: a `TotalMatches` of 0 (allowed: "not known") or one that the
//! answers prove wrong is not trusted (the folder ends at the first short or empty answer); a server that ignores
//! `StartingIndex` (it answers from its first entry again, which [`PageFetch`] knows by its fingerprint) is read by
//! the places in its answer, and what it never sends is "(more not shown)". Every page is bounded: at most
//! `ENTRIES_MAX` entries and `ASKS_MAX` requests.

use heapless::{String, Vec};

use super::didl::{self, DidlError, Entry, Kind};
use super::http::{HttpError, Response};
use super::ssdp::MAX_FIELD;
use super::upnp::{BrowseCounts, BrowseReader, MAX_URL, UpnpError};
use crate::ui::menu::{MAX_ENTRIES, NAME_MAX, NetPage};

/// The folder of the radio stations at the top of the *Network* list.
pub const RADIO: &str = "Internet radio";
/// Media servers kept.
pub const SERVERS_MAX: usize = 8;
/// Entries kept of one folder (the menu shows no more).
pub const ENTRIES_MAX: usize = MAX_ENTRIES;
/// Bytes for the entries' object ids and URLs together.
pub const ARENA: usize = 8 * 1024;
/// Folder levels below a server.
pub const DEPTH_MAX: usize = 8;
/// Entries asked for per `Browse` (a quarter of the menu's page).
pub const PAGE: u32 = 32;
/// `Browse` requests for one page at most (a server that answers a few entries at a time gives a shorter page; the
/// next page goes on from it).
pub const ASKS_MAX: u16 = 16;
/// A server's top folder.
pub const ROOT_ID: &str = "0";

/// `raw` as a menu name: control characters as spaces, `/` (the menu's separator) as `-`, no leading `.` (the menu
/// hides those) or spaces, cut to `NAME_MAX` bytes at a character boundary; `(no title)` when nothing is left.
pub fn display_name(raw: &str) -> String<NAME_MAX> {
    let mut out = String::new();
    for c in raw.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).chars() {
        let c = match c {
            '/' => '-',
            c if c.is_control() => ' ',
            c => c,
        };
        if out.push(c).is_err() {
            break;
        }
    }
    let end = out.trim_end().len();
    out.truncate(end);
    if out.is_empty() {
        let _ = out.push_str("(no title)");
    }
    out
}

/// `name` with ` (n)` after it, cut so the whole fits `NAME_MAX`.
fn numbered(name: &str, n: usize) -> String<NAME_MAX> {
    let mut suffix: String<8> = String::new();
    let _ = core::fmt::write(&mut suffix, format_args!(" ({n})"));
    let mut room = NAME_MAX - suffix.len();
    while !name.is_char_boundary(room.min(name.len())) {
        room -= 1;
    }
    let mut out = String::new();
    let _ = out.push_str(name.get(..room.min(name.len())).unwrap_or(""));
    let _ = out.push_str(&suffix);
    out
}

/// What a folder entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A server's folder (its target is the object id), a server, or the radio folder.
    Folder,
    /// A track we can play (its target is the URL).
    Track,
    /// Anything else (listed greyed; its target is the URL, if any).
    Other,
}

/// One entry of [`Dir`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirEntry<'a> {
    pub name: &'a str,
    pub kind: EntryKind,
    /// The object id (a folder) or the URL (a track).
    pub target: &'a str,
    /// The entry's place in the server's own order (for the next track).
    pub index: u32,
}

/// The folder listed last: names as the menu shows them (unique), and what each stands for.
pub struct Dir {
    names: [[u8; NAME_MAX]; ENTRIES_MAX],
    name_len: [u8; ENTRIES_MAX],
    kinds: [EntryKind; ENTRIES_MAX],
    at: [u16; ENTRIES_MAX],
    len: [u16; ENTRIES_MAX],
    index: [u32; ENTRIES_MAX],
    count: usize,
    arena: [u8; ARENA],
    used: usize,
    more: bool,
    /// A page that ends where it was asked to (the page before, End: `Dir::set_keep_last`).
    keep_last: bool,
}

impl Default for Dir {
    fn default() -> Self {
        Self::new()
    }
}

impl Dir {
    pub const fn new() -> Self {
        Dir {
            names: [[0; NAME_MAX]; ENTRIES_MAX],
            name_len: [0; ENTRIES_MAX],
            kinds: [EntryKind::Other; ENTRIES_MAX],
            at: [0; ENTRIES_MAX],
            len: [0; ENTRIES_MAX],
            index: [0; ENTRIES_MAX],
            count: 0,
            arena: [0; ARENA],
            used: 0,
            more: false,
            keep_last: false,
        }
    }

    /// Empty, keeping the first entries again (`set_keep_last` off).
    pub fn clear(&mut self) {
        self.count = 0;
        self.used = 0;
        self.more = false;
        self.keep_last = false;
    }

    /// `true`: what doesn't fit makes room by dropping the first entries kept (a page that must end where it was
    /// asked to: the page before one shown, or End), so the entries kept are the window's last ones and
    /// [`Dir::first_index`] says where they start. `false` (the default): the first ones are kept, and an entry
    /// that doesn't fit ends the page there (what follows is the next page's).
    pub fn set_keep_last(&mut self, on: bool) {
        self.keep_last = on;
    }

    /// The server's index of the first entry kept.
    pub fn first_index(&self) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        self.index.first().copied()
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Entries were left out (the folder had more than fit).
    pub fn more(&self) -> bool {
        self.more
    }

    /// Says entries were left out (a server folder with more than were asked for).
    pub fn set_more(&mut self) {
        self.more = true;
    }

    /// Keeps only the first `len` entries (a page whose `Browse` failed part way is taken out before it is asked for
    /// again).
    pub fn truncate(&mut self, len: usize) {
        if len >= self.count {
            return;
        }
        self.count = len;
        self.used = match len.checked_sub(1) {
            Some(last) => {
                usize::from(self.at.get(last).copied().unwrap_or(0))
                    + usize::from(self.len.get(last).copied().unwrap_or(0))
            }
            None => 0,
        };
        self.more = false;
    }

    /// Takes out the entries from the server's index `index` on: a request whose `Browse` failed part way, asked for
    /// again (by index, not by count: with [`Dir::set_keep_last`] the failed try may have dropped first entries).
    pub fn drop_from(&mut self, index: u32) {
        let keep = self
            .index
            .get(..self.count)
            .map_or(0, |ix| ix.partition_point(|&i| i < index));
        self.truncate(keep);
    }

    /// Entry `i`.
    pub fn get(&self, i: usize) -> Option<DirEntry<'_>> {
        if i >= self.count {
            return None;
        }
        let name = self.names.get(i)?.get(..usize::from(*self.name_len.get(i)?))?;
        let at = usize::from(*self.at.get(i)?);
        let target = self.arena.get(at..at + usize::from(*self.len.get(i)?))?;
        Some(DirEntry {
            name: core::str::from_utf8(name).ok()?,
            kind: *self.kinds.get(i)?,
            target: core::str::from_utf8(target).ok()?,
            index: *self.index.get(i)?,
        })
    }

    /// The entry the menu shows as `name`.
    pub fn find(&self, name: &str) -> Option<DirEntry<'_>> {
        (0..self.count).filter_map(|i| self.get(i)).find(|e| e.name == name)
    }

    /// Adds an entry named `raw` (made a [`display_name`], and numbered ` (2)`, ` (3)` … when the folder has that
    /// name already). `false` (and [`Dir::more`]) when it doesn't fit.
    /// Once an entry hasn't fit, none after it is kept either (the entries kept stay one run of the server's
    /// order); with [`Dir::set_keep_last`] the first entries make room instead.
    pub fn push(&mut self, raw: &str, kind: EntryKind, target: &str, index: u32) -> bool {
        if self.keep_last && target.len() <= ARENA {
            self.make_room(target.len());
        }
        if self.more || self.count >= ENTRIES_MAX || self.used + target.len() > ARENA {
            self.more = true;
            return false;
        }
        let base = display_name(raw);
        let mut name = base.clone();
        let mut n = 2;
        while self.find(&name).is_some() {
            name = numbered(&base, n);
            n += 1;
            if n > ENTRIES_MAX + 1 {
                return false;
            }
        }
        let i = self.count;
        let (Some(slot), Some(dst)) = (
            self.names.get_mut(i),
            self.arena.get_mut(self.used..self.used + target.len()),
        ) else {
            return false;
        };
        if let Some(d) = slot.get_mut(..name.len()) {
            d.copy_from_slice(name.as_bytes());
        }
        dst.copy_from_slice(target.as_bytes());
        self.name_len[i] = name.len() as u8;
        self.kinds[i] = kind;
        self.at[i] = self.used as u16;
        self.len[i] = target.len() as u16;
        self.index[i] = index;
        self.used += target.len();
        self.count += 1;
        true
    }

    /// Drops the first entries until one more with a target of `len` bytes fits.
    fn make_room(&mut self, len: usize) {
        let mut k = 0;
        let mut cut = 0;
        while k < self.count && (self.count - k >= ENTRIES_MAX || self.used - cut + len > ARENA) {
            cut += usize::from(self.len.get(k).copied().unwrap_or(0));
            k += 1;
        }
        if k == 0 {
            return;
        }
        let n = self.count;
        self.arena.copy_within(cut..self.used, 0);
        self.names.copy_within(k..n, 0);
        self.name_len.copy_within(k..n, 0);
        self.kinds.copy_within(k..n, 0);
        self.at.copy_within(k..n, 0);
        self.len.copy_within(k..n, 0);
        self.index.copy_within(k..n, 0);
        for at in self.at.iter_mut().take(n - k) {
            *at = at.saturating_sub(cut as u16);
        }
        self.count = n - k;
        self.used -= cut;
    }

    /// Adds a DIDL-Lite entry: a container as a folder, a playable item as a track, anything else greyed (an entry
    /// the reader couldn't read as [`UNREADABLE`]).
    pub fn push_didl(&mut self, e: &Entry, index: u32) -> bool {
        if e.unreadable {
            return self.push(UNREADABLE, EntryKind::Other, "", index);
        }
        match e.kind {
            Kind::Container => self.push(&e.title, EntryKind::Folder, &e.id, index),
            Kind::Item if e.playable => self.push(&e.title, EntryKind::Track, &e.url, index),
            Kind::Item => self.push(&e.title, EntryKind::Other, &e.url, index),
        }
    }
}

/// The name shown for an entry of a server's folder that couldn't be read ([`didl::Reader::tolerant`]).
pub const UNREADABLE: &str = "(unreadable entry)";

/// A media server: its name for the menu and its ContentDirectory control URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String<NAME_MAX>,
    pub control: String<MAX_URL>,
}

/// The servers found (the last search's).
pub struct Servers {
    list: Vec<Server, SERVERS_MAX>,
}

impl Default for Servers {
    fn default() -> Self {
        Self::new()
    }
}

impl Servers {
    pub const fn new() -> Self {
        Servers { list: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&Server> {
        self.list.get(i)
    }

    /// The server the menu shows as `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.list.iter().position(|s| s.name == name)
    }

    /// Adds a server (its `friendlyName`, `Server` if empty): a menu name of its own (never [`RADIO`], numbered when
    /// taken). The same control URL twice (a server answering on two addresses' searches) is kept once. `false` if
    /// full or already there.
    pub fn add(&mut self, friendly: &str, control: &str) -> bool {
        if self.list.iter().any(|s| s.control == control) {
            return false;
        }
        let mut c = String::new();
        if c.push_str(control).is_err() {
            return false;
        }
        let base = display_name(if friendly.trim().is_empty() { "Server" } else { friendly });
        let mut name = base.clone();
        let mut n = 2;
        while name == RADIO || self.find(&name).is_some() {
            name = numbered(&base, n);
            n += 1;
        }
        self.list.push(Server { name, control: c }).is_ok()
    }
}

/// The device descriptions an SSDP search pointed to (`LOCATION`), each once.
pub struct Locations {
    list: Vec<String<MAX_FIELD>, SERVERS_MAX>,
}

impl Default for Locations {
    fn default() -> Self {
        Self::new()
    }
}

impl Locations {
    pub const fn new() -> Self {
        Locations { list: Vec::new() }
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// `false` if it was there already or there is no room.
    pub fn add(&mut self, location: &str) -> bool {
        if self.list.iter().any(|l| l == location) {
            return false;
        }
        let mut l = String::new();
        l.push_str(location).is_ok() && self.list.push(l).is_ok()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// Where a *Network* list path points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `/`: the radio folder and the servers.
    Root,
    /// `/Internet radio`.
    Radio,
    /// A folder of server `server` (its object id: [`Trail::id`]).
    Folder { server: usize },
}

/// Why a path can't be followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    /// No server of that name (the search found it no more).
    NoServer,
    /// A name on the way that its folder's listing (the first page) doesn't have as a folder
    /// ([`Trail::write_not_found`] says which and where); for a track, a name not in the folder listed last.
    NotFound,
    /// Deeper than `DEPTH_MAX`, or an id too long.
    TooDeep,
    /// A folder, not a track.
    NotATrack,
    /// Not a format the player reads.
    NotPlayable,
}

impl PathError {
    pub fn name(self) -> &'static str {
        match self {
            PathError::NoServer => "server not found: search again (the Network list's top)",
            PathError::NotFound => "not in the folder listed last: list its folder first",
            PathError::TooDeep => "folders too deep",
            PathError::NotATrack => "a folder, not a track",
            PathError::NotPlayable => "can't play it: not a format this player reads",
        }
    }
}

/// What [`Trail::enter`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// At the path: list this place.
    Here(Place),
    /// On the way: list this place (the trail's folder now), mark it listed, and call `enter` again.
    ListFirst(Place),
}

/// Where the menu is in the *Network* list: the radio folder, or a server and the folders below it (name and id).
pub struct Trail {
    at: Place,
    names: Vec<String<NAME_MAX>, DEPTH_MAX>,
    ids: Vec<String<{ didl::ID_MAX }>, DEPTH_MAX>,
    /// The [`Dir`] holds this place's listing.
    listed: bool,
}

impl Default for Trail {
    fn default() -> Self {
        Self::new()
    }
}

/// A path's names (empty ones dropped).
fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|p| !p.is_empty())
}

impl Trail {
    pub const fn new() -> Self {
        Trail {
            at: Place::Root,
            names: Vec::new(),
            ids: Vec::new(),
            listed: false,
        }
    }

    /// Where it is.
    pub fn place(&self) -> Place {
        self.at
    }

    /// The object id of the server's folder it is at ([`ROOT_ID`] at a server's top).
    pub fn id(&self) -> &str {
        self.ids.last().map_or(ROOT_ID, String::as_str)
    }

    /// The [`Dir`] now holds this place's listing (call after listing it; any move clears it).
    pub fn set_listed(&mut self, listed: bool) {
        self.listed = listed;
    }

    fn go(&mut self, at: Place) {
        self.at = at;
        self.names.clear();
        self.ids.clear();
        self.listed = false;
    }

    /// Follows the folder `path` from where the trail is (the menu's `Action::NetList`, `net ls`), one level per
    /// call: [`Step::Here`] when the trail is at `path` (list it), or [`Step::ListFirst`] when the trail has moved
    /// as far as it can and needs the place it is at listed before the next name can be looked up (list it into
    /// `dir`, [`Trail::set_listed`], and call again with the same path). `dir` is the folder listed last, where a
    /// new name one level down is looked up. So any path is reached from anywhere (before, only from
    /// the folder listed last or its parent), as long as each name on the way is in the first page its folder
    /// gives (the caller lists one page).
    pub fn enter(&mut self, path: &str, servers: &Servers, dir: &Dir) -> Result<Step, PathError> {
        let mut it = parts(path);
        let Some(first) = it.next() else {
            self.go(Place::Root);
            return Ok(Step::Here(Place::Root));
        };
        if first == RADIO {
            if it.next().is_some() {
                return Err(PathError::NotFound);
            }
            self.go(Place::Radio);
            return Ok(Step::Here(Place::Radio));
        }
        let server = servers.find(first).ok_or(PathError::NoServer)?;
        let here = Place::Folder { server };
        let mut rest: Vec<&str, { DEPTH_MAX + 1 }> = Vec::new();
        for p in it {
            rest.push(p).map_err(|_| PathError::TooDeep)?;
        }
        if self.at != here {
            self.go(here);
        }
        let same = self
            .names
            .iter()
            .zip(rest.iter())
            .take_while(|(a, b)| a.as_str() == **b)
            .count();
        if same < self.names.len() {
            // Up to the folder both paths share.
            self.names.truncate(same);
            self.ids.truncate(same);
            self.listed = false;
        }
        if rest.len() == same {
            return Ok(Step::Here(here));
        }
        if !self.listed {
            return Ok(Step::ListFirst(here));
        }
        let name = rest.get(same).copied().unwrap_or("");
        let e = dir.find(name).ok_or(PathError::NotFound)?;
        if e.kind != EntryKind::Folder {
            return Err(PathError::NotFound);
        }
        let mut n = String::new();
        let mut id = String::new();
        if n.push_str(e.name).is_err() || id.push_str(e.target).is_err() {
            return Err(PathError::TooDeep);
        }
        self.names.push(n).map_err(|_| PathError::TooDeep)?;
        self.ids.push(id).map_err(|_| PathError::TooDeep)?;
        self.listed = false;
        Ok(if rest.len() == same + 1 {
            Step::Here(here)
        } else {
            Step::ListFirst(here)
        })
    }

    /// What `net ls` and the menu say for a [`PathError::NotFound`] from [`Trail::enter`] with the same `path` and
    /// `dir` (before: "not found: go back and list it again", wrong once any path is walked): the name
    /// its folder doesn't have and the folder, and whether only part of the folder was looked through (the listing
    /// is one page: `ENTRIES_MAX` entries, fewer when their names fill the arena):
    /// `"Jazz" isn't in /NAS/Music`, `"Jazz" isn't in the first 128 entries of /NAS/Music`,
    /// `"x.mp3" in /NAS/Music is a track, not a folder`.
    pub fn write_not_found(&self, path: &str, dir: &Dir, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        let radio = parts(path).next() == Some(RADIO);
        // The trail stopped in the folder before the name it couldn't find (part 0 is the server).
        let k = if radio { 1 } else { 1 + self.names.len() };
        let name = parts(path).nth(k).unwrap_or("");
        // The folder: the path up to that name.
        let (mut start, mut pos, mut i) = (path.len(), 0, 0);
        for seg in path.split('/') {
            if !seg.is_empty() {
                if i == k {
                    start = pos;
                    break;
                }
                i += 1;
            }
            pos += seg.len() + 1;
        }
        let folder = path.get(..start).unwrap_or(path).trim_end_matches('/');
        if radio {
            return write!(out, "\"{name}\" isn't a folder: /{RADIO} has only stations");
        }
        if dir.find(name).is_some() {
            return write!(out, "\"{name}\" in {folder} is a track, not a folder");
        }
        let n = dir.len();
        let first = dir.first_index().unwrap_or(0);
        if first > 0 {
            let last = first.saturating_add(u32::try_from(n).unwrap_or(u32::MAX));
            write!(
                out,
                "\"{name}\" isn't in entries {}-{last} of {folder}",
                first.saturating_add(1)
            )
        } else if dir.more() || n >= ENTRIES_MAX {
            write!(out, "\"{name}\" isn't in the first {n} entries of {folder}")
        } else {
            write!(out, "\"{name}\" isn't in {folder}")
        }
    }

    /// The track at `path` (the menu's `Action::NetPlay`), in the folder listed last: its entry. A station is looked up
    /// with [`station`] instead (its folder is [`RADIO`]).
    pub fn track<'d>(&self, path: &str, servers: &Servers, dir: &'d Dir) -> Result<DirEntry<'d>, PathError> {
        let (folder, name) = path.trim_end_matches('/').rsplit_once('/').unwrap_or(("", path));
        let mut it = parts(folder);
        let here = match it.next() {
            None => return Err(PathError::NotFound),
            Some(RADIO) => Place::Radio,
            Some(first) => Place::Folder {
                server: servers.find(first).ok_or(PathError::NoServer)?,
            },
        };
        let deeper: Vec<&str, { DEPTH_MAX + 1 }> = it.take(DEPTH_MAX + 1).collect();
        let same_folder = self.at == here
            && self.listed
            && deeper.len() == self.names.len()
            && deeper.iter().zip(self.names.iter()).all(|(a, b)| *a == b.as_str());
        if !same_folder {
            return Err(PathError::NotFound);
        }
        let e = dir.find(name).ok_or(PathError::NotFound)?;
        match e.kind {
            EntryKind::Track => Ok(e),
            EntryKind::Folder => Err(PathError::NotATrack),
            EntryKind::Other => Err(PathError::NotPlayable),
        }
    }
}

/// Why a `Browse` answer couldn't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseError {
    Http(HttpError),
    Upnp(UpnpError),
    Didl(DidlError),
    /// An HTTP status other than 200 (and no SOAP fault to say more).
    Status(u16),
}

impl BrowseError {
    pub fn name(self) -> &'static str {
        match self {
            BrowseError::Http(_) => "garbled HTTP answer",
            BrowseError::Upnp(UpnpError::Fault(_)) => "the server refused (SOAP fault)",
            BrowseError::Upnp(UpnpError::Truncated) | BrowseError::Didl(DidlError::Truncated) => "answer cut short",
            BrowseError::Upnp(_) | BrowseError::Didl(_) => "garbled folder listing",
            BrowseError::Status(_) => "the server refused",
        }
    }
}

/// An entry's fingerprint: its folder's object id and its own (FNV-1a), to know a server's first entry again.
pub fn fingerprint(folder: &str, id: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in folder.bytes().chain([0]).chain(id.bytes()) {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

/// One page of a server folder: the entries `first .. first + count` in the server's order, asked for `PAGE` at a
/// time. Drive it with [`PageFetch::ask`] (the next `Browse`'s `StartingIndex` and `RequestedCount`),
/// [`PageFetch::entry`] for each entry of the answer (its index, if the page keeps it) and [`PageFetch::answered`]
/// with the answer's counts; then [`PageFetch::page`] says what the menu shows.
#[derive(Clone, Debug)]
pub struct PageFetch {
    folder: u32,
    first: u32,
    end: u32,
    /// The next index to ask for, and the request out.
    next: u32,
    asked: (u32, u32),
    /// Entries of the answer read so far.
    pos: u32,
    asks: u16,
    /// The folder's first entry's fingerprint (from an answer from index 0, now or before).
    head: Option<u32>,
    /// The server ignores `StartingIndex`: the answer's places are the indices; it sent this many.
    reach: Option<u32>,
    total: u32,
    /// The last answer had all that was asked; the folder ended (a short or empty answer, not contradicted).
    full: bool,
    ended: bool,
}

impl PageFetch {
    /// The page of `count` (1 ..= `ENTRIES_MAX`) entries from `first` of folder `folder` (its object id); `head`: what
    /// [`PageFetch::head`] gave for the folder before, if anything.
    pub fn new(folder: &str, head: Option<u32>, first: u32, count: u32) -> Self {
        let count = count.clamp(1, ENTRIES_MAX as u32);
        PageFetch {
            folder: fingerprint(folder, ""),
            first,
            end: first.saturating_add(count),
            next: first,
            asked: (first, 0),
            pos: 0,
            asks: 0,
            head,
            reach: None,
            total: 0,
            full: false,
            ended: false,
        }
    }

    /// The next `Browse` to send (`StartingIndex`, `RequestedCount`), or `None`: the page is complete. `dir_full`:
    /// the entries kept have filled the [`Dir`] (its arena), so the page ends there. Asking again before
    /// [`PageFetch::answered`] gives the same request (a try that failed).
    pub fn ask(&mut self, dir_full: bool) -> Option<(u32, u32)> {
        if self.ended || self.reach.is_some() || dir_full || self.asks >= ASKS_MAX || self.next >= self.end {
            return None;
        }
        self.asked = (self.next, (self.end - self.next).min(PAGE));
        self.pos = 0;
        Some(self.asked)
    }

    /// The request is sent again (its first try failed; the entries kept from it were taken out).
    pub fn retry(&mut self) {
        self.pos = 0;
    }

    /// An entry of the answer, in its order: its index in the folder, if the page keeps it.
    pub fn entry(&mut self, e: &Entry) -> Option<u32> {
        let pos = self.pos;
        self.pos = self.pos.saturating_add(1);
        let start = self.asked.0;
        // (An unreadable entry has no id to know the folder's first entry by.)
        if pos == 0 && !e.unreadable {
            let print = self.print(&e.id);
            if start == 0 {
                self.head = Some(print);
            } else if self.head == Some(print) {
                // The folder's first entry again: the server ignores StartingIndex.
                self.reach = Some(0);
            }
        }
        let index = match &mut self.reach {
            Some(reach) => {
                *reach = self.pos;
                pos
            }
            None => start.saturating_add(pos),
        };
        // (Ignored StartingIndex: the places before the request's are the entries seen already.)
        (start <= index && index < self.end).then_some(index)
    }

    fn print(&self, id: &str) -> u32 {
        let mut h = self.folder;
        for b in id.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        h
    }

    /// The answer has ended with these counts.
    pub fn answered(&mut self, c: BrowseCounts) {
        self.asks = self.asks.saturating_add(1);
        self.total = c.total_matches;
        if self.reach.is_some() {
            return;
        }
        let (start, count) = self.asked;
        let got = c.number_returned.max(self.pos);
        self.next = start.saturating_add(got);
        self.full = got >= count;
        // Ended: nothing came, or fewer than asked and TotalMatches says no more (a total of 0 or one already passed
        // is no reason to go on, a bigger one is tried: the next answer is short or empty).
        self.ended = got == 0 || (!self.full && self.total <= self.next);
    }

    /// The folder's first entry's fingerprint, to give to the folder's next `PageFetch` (and the next track's).
    pub fn head(&self) -> Option<u32> {
        self.head
    }

    /// The folder's end was reached (the next track looks no further).
    pub fn ended(&self) -> bool {
        self.ended || self.reach.is_some_and(|r| r <= self.end)
    }

    /// The index after the last one asked for and answered.
    pub fn next(&self) -> u32 {
        self.next
    }

    /// The page as the menu shows it: `dir`'s entries, from its first one's index (the window's first, or later
    /// when `dir` kept the window's last entries: [`Dir::set_keep_last`]).
    pub fn page(&self, dir: &Dir) -> NetPage {
        let first = dir.first_index().unwrap_or(self.first);
        let kept = dir.len();
        let last = first.saturating_add(u32::try_from(kept).unwrap_or(u32::MAX));
        if let Some(reach) = self.reach {
            // Only what one answer gives can be shown; the rest is "(more not shown)": TotalMatches says there is
            // more, or (no total) the server stopped at the count asked for.
            let more = reach > last;
            let cut = if self.total > 0 {
                self.total > reach
            } else {
                reach == self.asked.1
            };
            return NetPage {
                first,
                total: reach,
                more,
                hidden: !more && cut,
            };
        }
        if self.ended {
            // The folder's end was read, but entries before it that didn't fit (a full arena) are the next page's.
            // Asked past the end (nothing came from `first` on): the end is no later than `first`, and TotalMatches
            // says where if it is no later either (PLAN M8.34: "0 entries from @128 of 128").
            let past = self.next == self.first && self.total > 0 && self.total <= self.first;
            return NetPage {
                first,
                total: if past { self.total } else { self.next.max(last) },
                more: last < self.next,
                hidden: false,
            };
        }
        // Stopped at the page's end, a full arena or `ASKS_MAX`: a TotalMatches that the answers didn't prove wrong
        // says whether more follow; else assume they do (the next page may be empty).
        let credible = self.total > 0 && self.total >= self.next;
        NetPage {
            first,
            total: if credible { self.total } else { 0 },
            more: !credible || self.total > last,
            hidden: false,
        }
    }
}

/// Index windows of `ENTRIES_MAX` the next track looks through after the one that ended (non-MP3 entries between).
pub const NEXT_WINDOWS: usize = 2;

/// Bytes between the stages.
const STAGE: usize = 256;
/// Bytes of the DIDL-Lite kept to show where an answer first went wrong ([`BrowsePipe::trouble`]).
pub const TROUBLE_LEN: usize = 256;

/// Reads one `Browse` answer, as it comes from the connection: HTTP (`Response`), the SOAP envelope (`BrowseReader`),
/// the DIDL-Lite in it (`didl::Reader`); each entry goes to a callback. Both XML readers are tolerant (PLAN M8.34):
/// an entry that can't be read is given as [`Entry::unreadable`] and counted ([`BrowsePipe::skipped`])
/// rather than failing the page, and the DIDL-Lite just before the first fault is kept ([`BrowsePipe::trouble`]).
pub struct BrowsePipe {
    resp: Response,
    soap: BrowseReader,
    didl: didl::Reader,
    body: [u8; STAGE],
    xml: [u8; STAGE],
    /// The last `TROUBLE_LEN` bytes of DIDL-Lite read (a ring), all bytes read so far …
    recent: [u8; TROUBLE_LEN],
    read: usize,
    /// … and a copy of them, in order, from the first fault of this answer (`trouble_len` bytes; 0: none).
    trouble: [u8; TROUBLE_LEN],
    trouble_len: usize,
}

impl Default for BrowsePipe {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowsePipe {
    pub const fn new() -> Self {
        BrowsePipe {
            resp: Response::new(),
            soap: BrowseReader::tolerant(),
            didl: didl::Reader::tolerant(),
            body: [0; STAGE],
            xml: [0; STAGE],
            recent: [0; TROUBLE_LEN],
            read: 0,
            trouble: [0; TROUBLE_LEN],
            trouble_len: 0,
        }
    }

    /// Ready for a new answer.
    pub fn reset(&mut self) {
        self.resp = Response::new();
        self.soap = BrowseReader::tolerant();
        self.didl = didl::Reader::tolerant();
        self.read = 0;
        self.trouble_len = 0;
    }

    /// Entries of this answer that couldn't be read (given as [`Entry::unreadable`]).
    pub fn skipped(&self) -> u32 {
        self.didl.skipped()
    }

    /// The DIDL-Lite read just before this answer's first fault (an entry skipped, or a DIDL-Lite error that ended
    /// it; for a SOAP error the envelope's text it was in), up to [`TROUBLE_LEN`] bytes; empty if there was none. For
    /// the console only: it holds the library's names.
    pub fn trouble(&self) -> &[u8] {
        self.trouble.get(..self.trouble_len).unwrap_or(&[])
    }

    /// The first fault of the answer: the ring, in order, into `trouble`.
    fn note_trouble(&mut self) {
        if self.trouble_len != 0 {
            return;
        }
        let n = self.read.min(TROUBLE_LEN);
        for i in 0..n {
            let at = (self.read - n + i) % TROUBLE_LEN;
            if let (Some(d), Some(&b)) = (self.trouble.get_mut(i), self.recent.get(at)) {
                *d = b;
            }
        }
        // At least one byte, so that a fault at the very start still counts as noted.
        self.trouble_len = n.max(1);
    }

    /// Feeds the HTTP body's piece `body.0 .. body.1` of `self.body` through the SOAP and DIDL-Lite readers.
    fn feed_body(&mut self, (mut from, to): (usize, usize), entry: &mut dyn FnMut(&Entry)) -> Result<(), BrowseError> {
        while from < to && !self.soap.is_done() {
            let body = self.body.get(from..to).unwrap_or(&[]);
            let s = match self.soap.feed(body, &mut self.xml) {
                Ok(s) => s,
                Err(e) => {
                    // The SOAP text the reader failed in (it reports no progress, so its DIDL-Lite never came).
                    if self.trouble_len == 0 {
                        let n = body.len().min(TROUBLE_LEN);
                        if let (Some(d), Some(src)) = (self.trouble.get_mut(..n), body.get(..n)) {
                            d.copy_from_slice(src);
                        }
                        self.trouble_len = n.max(1);
                    }
                    return Err(BrowseError::Upnp(e));
                }
            };
            from += s.consumed;
            let mut at = 0;
            while at < s.written {
                let xml = self.xml.get(at..s.written).unwrap_or(&[]);
                let (n, e) = match self.didl.feed(xml) {
                    Ok(r) => r,
                    Err(e) => {
                        self.note_trouble();
                        return Err(BrowseError::Didl(e));
                    }
                };
                let to = at + n;
                remember(&mut self.recent, &mut self.read, self.xml.get(at..to).unwrap_or(&[]));
                if self.didl.take_trouble() {
                    self.note_trouble();
                }
                if let Some(e) = e {
                    entry(&e);
                }
                at = to;
            }
            if s.consumed == 0 && s.written == 0 {
                break;
            }
        }
        Ok(())
    }

    /// The answer has been read to its end (`</Envelope>`, or the HTTP body's).
    pub fn is_done(&self) -> bool {
        self.soap.is_done() || self.resp.is_done()
    }

    /// Reads `input`; `entry` gets each container and item as it ends.
    pub fn feed(&mut self, input: &[u8], entry: &mut dyn FnMut(&Entry)) -> Result<(), BrowseError> {
        let mut i = 0;
        while i < input.len() && !self.is_done() {
            let p = self
                .resp
                .feed(input.get(i..).unwrap_or(&[]), &mut self.body)
                .map_err(BrowseError::Http)?;
            i += p.consumed;
            self.feed_body((0, p.written), entry)?;
            if p.consumed == 0 {
                break;
            }
        }
        Ok(())
    }

    /// The answer has ended (or the connection closed): the counts, or why there are none.
    pub fn finish(&self) -> Result<BrowseCounts, BrowseError> {
        let status = self.resp.head().map_or(0, |h| h.status);
        match self.soap.finish() {
            Ok(c) if status == 200 => Ok(c),
            Err(e @ UpnpError::Fault(_)) => Err(BrowseError::Upnp(e)),
            _ if status != 200 && status != 0 => Err(BrowseError::Status(status)),
            Ok(c) => Ok(c),
            Err(e) => Err(BrowseError::Upnp(e)),
        }
    }
}

/// `xml` was read by the DIDL-Lite reader: into the ring `recent` (`read`: the bytes read before).
fn remember(recent: &mut [u8; TROUBLE_LEN], read: &mut usize, xml: &[u8]) {
    for &b in xml {
        if let Some(slot) = recent.get_mut(*read % TROUBLE_LEN) {
            *slot = b;
        }
        *read = read.wrapping_add(1);
    }
}

/// A simulated media server for the paging tests (here and in the menu's): a folder in the server's own order,
/// answering `Browse` requests as bytes, as MiniDLNA would, or as servers that get paging wrong do.
#[cfg(test)]
pub(crate) mod sim {
    use super::*;
    use std::format;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    pub const CONTROL: &str = "http://10.0.0.2:8200/ctl/ContentDir";
    pub const FOLDER: &str = "1$7";

    pub struct Sim {
        /// (id, title, kind: 0 folder, 1 MP3, 2 WMA)
        pub items: StdVec<(StdString, StdString, u8)>,
        /// Answers from the first entry whatever `StartingIndex` says.
        pub ignore_start: bool,
        /// Answers everything from where it starts, whatever `RequestedCount` says.
        pub ignore_count: bool,
        /// `TotalMatches` instead of the true count.
        pub total: Option<u32>,
        /// Bytes added to each item's URL (long URLs fill the `Dir`'s arena before `ENTRIES_MAX`).
        pub url_pad: usize,
        /// The requests, as (StartingIndex, RequestedCount) read from their bytes.
        pub asked: core::cell::RefCell<StdVec<(u32, u32)>>,
    }

    impl Sim {
        /// `n` entries in an order that isn't sorted by name: every 10th a WMA (greyed), entry 3 a folder.
        pub fn folder(n: u32) -> Sim {
            let items = (0..n)
                .map(|i| {
                    let kind = if i == 3 {
                        0
                    } else if i % 10 == 9 {
                        2
                    } else {
                        1
                    };
                    (format!("{FOLDER}${i}"), format!("Tune {:03}", (i * 7) % n), kind)
                })
                .collect();
            Sim {
                items,
                ignore_start: false,
                ignore_count: false,
                total: None,
                url_pad: 0,
                asked: core::cell::RefCell::new(StdVec::new()),
            }
        }

        fn number(req: &str, tag: &str) -> u32 {
            let open = format!("<{tag}>");
            let at = req.find(&open).unwrap() + open.len();
            let end = req[at..].find('<').unwrap();
            req[at..at + end].parse().unwrap()
        }

        /// The answer to a request (its bytes, as `write_browse` made them), over HTTP with a Content-Length.
        pub fn answer(&self, request: &[u8]) -> StdVec<u8> {
            let req = core::str::from_utf8(request).unwrap();
            let (start, count) = (Self::number(req, "StartingIndex"), Self::number(req, "RequestedCount"));
            self.asked.borrow_mut().push((start, count));
            let from = if self.ignore_start { 0 } else { start as usize };
            let n = self.items.len();
            let to = if self.ignore_count {
                n
            } else {
                (from + count as usize).min(n)
            };
            let mut didl = StdString::from(
                "&lt;DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"&gt;",
            );
            let pad = "p".repeat(self.url_pad);
            for (k, (id, title, kind)) in self.items.iter().enumerate().take(to).skip(from) {
                didl.push_str(&match kind {
                    0 => format!("&lt;container id=\"{id}\" parentID=\"{FOLDER}\"&gt;&lt;dc:title&gt;{title}&lt;/dc:title&gt;&lt;/container&gt;"),
                    1 => format!("&lt;item id=\"{id}\" parentID=\"{FOLDER}\"&gt;&lt;dc:title&gt;{title}&lt;/dc:title&gt;&lt;res protocolInfo=\"http-get:*:audio/mpeg:*\"&gt;http://10.0.0.2:8200/MediaItems/{k}{pad}.mp3&lt;/res&gt;&lt;/item&gt;"),
                    _ => format!("&lt;item id=\"{id}\" parentID=\"{FOLDER}\"&gt;&lt;dc:title&gt;{title}&lt;/dc:title&gt;&lt;res protocolInfo=\"http-get:*:audio/x-ms-wma:*\"&gt;http://10.0.0.2:8200/MediaItems/{k}{pad}.flac&lt;/res&gt;&lt;/item&gt;"),
                });
            }
            didl.push_str("&lt;/DIDL-Lite&gt;");
            let returned = to.saturating_sub(from);
            let total = self.total.unwrap_or(n as u32);
            let body = format!(
                "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Result>{didl}</Result><NumberReturned>{returned}</NumberReturned><TotalMatches>{total}</TotalMatches><UpdateID>1</UpdateID></u:BrowseResponse></s:Body></s:Envelope>"
            );
            let mut out = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
            out.extend_from_slice(body.as_bytes());
            out
        }

        /// One `Browse`, as the firmware sends and reads it: each entry to `entry`; the counts.
        fn browse(&self, start: u32, count: u32, entry: &mut dyn FnMut(&Entry)) -> BrowseCounts {
            let mut req = [0u8; 1024];
            let url = crate::net::http::parse_url(CONTROL).unwrap();
            let n = crate::net::upnp::write_browse(&mut req, &url, FOLDER, start, count).unwrap();
            let bytes = self.answer(&req[..n]);
            let mut p = BrowsePipe::new();
            for part in bytes.chunks(500) {
                p.feed(part, entry).unwrap();
            }
            p.finish().unwrap()
        }

        /// A page into `dir`, as the firmware's `browse_folder` lists it.
        pub fn list(&self, head: &mut Option<u32>, start: u32, count: u32, dir: &mut Dir) -> NetPage {
            self.list_page(head, start, count, false, dir)
        }

        /// [`Sim::list`] of a page that ends where it was asked to (`from_end`: `Dir::set_keep_last`).
        pub fn list_page(
            &self,
            head: &mut Option<u32>,
            start: u32,
            count: u32,
            from_end: bool,
            dir: &mut Dir,
        ) -> NetPage {
            dir.clear();
            dir.set_keep_last(from_end);
            let mut f = PageFetch::new(FOLDER, *head, start, count);
            while let Some((s, n)) = f.ask(dir.more()) {
                let c = self.browse(s, n, &mut |e| {
                    if let Some(i) = f.entry(e) {
                        dir.push_didl(e, i);
                    }
                });
                f.answered(c);
            }
            *head = f.head();
            f.page(dir)
        }

        /// The next track after index `after`, as the firmware's `next` looks for it: (index, title).
        pub fn next_track(&self, head: Option<u32>, after: u32) -> Option<(u32, StdString)> {
            let mut first = after.saturating_add(1);
            for _ in 0..NEXT_WINDOWS {
                let mut f = PageFetch::new(FOLDER, head, first, ENTRIES_MAX as u32);
                let mut found = None;
                while found.is_none() {
                    let Some((s, n)) = f.ask(false) else { break };
                    let c = self.browse(s, n, &mut |e| {
                        if let Some(i) = f.entry(e)
                            && found.is_none()
                            && e.kind == Kind::Item
                            && e.playable
                        {
                            found = Some((i, StdString::from(e.title.as_str())));
                        }
                    });
                    f.answered(c);
                }
                if found.is_some() {
                    return found;
                }
                if f.ended() {
                    return None;
                }
                first = first.saturating_add(ENTRIES_MAX as u32);
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String as StdString;
    use std::vec::Vec as StdVec;

    // REQ: NET-1
    #[test]
    fn names_are_made_fit_for_the_menu() {
        assert_eq!(display_name("AC/DC - Back in Black").as_str(), "AC-DC - Back in Black");
        assert_eq!(display_name("  .hidden\tname ").as_str(), "hidden name");
        assert_eq!(display_name("").as_str(), "(no title)");
        assert_eq!(display_name("...").as_str(), "(no title)");
        // Cut at a character boundary.
        let long = "é".repeat(40);
        let d = display_name(&long);
        assert_eq!(d.len(), 48);
        assert!(d.chars().all(|c| c == 'é'));
        assert_eq!(numbered(&"x".repeat(48), 2).as_str(), format!("{} (2)", "x".repeat(44)));
    }

    // REQ: NET-1
    #[test]
    fn a_folder_keeps_unique_names_and_their_targets() {
        let mut d = Dir::new();
        assert!(d.push("Song", EntryKind::Track, "http://h/1.mp3", 0));
        assert!(d.push("Song", EntryKind::Track, "http://h/2.mp3", 1));
        assert!(d.push("Song", EntryKind::Other, "http://h/3.flac", 2));
        assert!(d.push("Albums", EntryKind::Folder, "64$1", 3));
        assert_eq!(d.len(), 4);
        assert_eq!(d.find("Song").unwrap().target, "http://h/1.mp3");
        assert_eq!(d.find("Song (2)").unwrap().target, "http://h/2.mp3");
        let e = d.find("Song (3)").unwrap();
        assert_eq!((e.kind, e.index), (EntryKind::Other, 2));
        assert_eq!(d.get(3).unwrap().name, "Albums");
        assert!(d.get(4).is_none());
        d.clear();
        assert!(d.is_empty() && d.find("Song").is_none());
    }

    // REQ: NET-1
    #[test]
    fn a_full_folder_says_more() {
        let mut d = Dir::new();
        for i in 0..ENTRIES_MAX + 5 {
            d.push(&format!("t{i}"), EntryKind::Track, "u", i as u32);
        }
        assert_eq!(d.len(), ENTRIES_MAX);
        assert!(d.more());
        let mut d = Dir::new();
        let url = "x".repeat(250);
        let mut n = 0;
        while d.push(&format!("t{n}"), EntryKind::Track, &url, n) {
            n += 1;
        }
        assert_eq!(n as usize, ARENA / 250);
        assert!(d.more());
        // Once one hasn't fit, a shorter one after it isn't kept either: a page is one run of the server's order.
        assert!(!d.push("short", EntryKind::Track, "u", n));
        assert_eq!(d.len(), n as usize);
    }

    // REQ: NET-1
    #[test]
    fn a_folder_kept_from_its_end_drops_its_first_entries_to_make_room() {
        let mut d = Dir::new();
        d.set_keep_last(true);
        let url = |i: u32| format!("http://h/{i:03}/{}", "x".repeat(240));
        for i in 0..100 {
            assert!(d.push(&format!("t{i}"), EntryKind::Track, &url(i), 1000 + i));
        }
        let n = d.len() as u32;
        assert_eq!(n as usize, ARENA / url(0).len());
        assert_eq!(d.first_index(), Some(1100 - n));
        assert!(!d.more());
        for k in 0..n {
            let e = d.get(k as usize).unwrap();
            let i = 100 - n + k;
            assert_eq!(
                (e.name, e.target, e.index),
                (format!("t{i}").as_str(), url(i).as_str(), 1000 + i)
            );
        }
        // Short targets: the count is the limit, the last `ENTRIES_MAX` kept.
        for i in 100..400 {
            assert!(d.push(&format!("t{i}"), EntryKind::Track, "u", 1000 + i));
        }
        assert_eq!(d.len(), ENTRIES_MAX);
        assert_eq!(d.first_index(), Some(1400 - ENTRIES_MAX as u32));
        assert_eq!(d.get(ENTRIES_MAX - 1).unwrap().name, "t399");
        // `clear` keeps the first entries again.
        d.clear();
        assert_eq!(d.first_index(), None);
        for i in 0..ENTRIES_MAX as u32 + 1 {
            d.push(&format!("t{i}"), EntryKind::Track, "u", i);
        }
        assert_eq!((d.first_index(), d.more()), (Some(0), true));
    }

    // REQ: NET-1
    #[test]
    fn servers_get_their_own_names_and_come_once() {
        let mut sv = Servers::new();
        assert!(sv.add("NAS", "http://10.0.0.2:8200/ctl/ContentDir"));
        assert!(!sv.add("NAS", "http://10.0.0.2:8200/ctl/ContentDir"));
        assert!(sv.add("NAS", "http://10.0.0.3:8096/cd"));
        assert!(sv.add(RADIO, "http://10.0.0.4/cd"));
        assert!(sv.add("", "http://10.0.0.5/cd"));
        let names: StdVec<&str> = (0..sv.len()).map(|i| sv.get(i).unwrap().name.as_str()).collect();
        assert_eq!(names, ["NAS", "NAS (2)", "Internet radio (2)", "Server"]);
        assert_eq!(sv.find("NAS (2)"), Some(1));
        let mut loc = Locations::new();
        assert!(loc.add("http://a/d.xml") && !loc.add("http://a/d.xml") && loc.add("http://b/d.xml"));
        assert_eq!(loc.iter().collect::<StdVec<_>>(), ["http://a/d.xml", "http://b/d.xml"]);
    }

    fn servers() -> Servers {
        let mut sv = Servers::new();
        sv.add("NAS", "http://10.0.0.2:8200/ctl/ContentDir");
        sv
    }

    fn listing(entries: &[(&str, EntryKind, &str)]) -> Dir {
        let mut d = Dir::new();
        for (i, (n, k, t)) in entries.iter().enumerate() {
            d.push(n, *k, t, i as u32);
        }
        d
    }

    // REQ: NET-1
    #[test]
    fn the_trail_follows_the_menu_down_and_up() {
        let sv = servers();
        let nas = Place::Folder { server: 0 };
        let mut t = Trail::new();
        assert_eq!(t.enter("/", &sv, &Dir::new()), Ok(Step::Here(Place::Root)));
        assert_eq!(
            t.enter("/Internet radio", &sv, &Dir::new()),
            Ok(Step::Here(Place::Radio))
        );
        assert_eq!(t.enter("/Nope", &sv, &Dir::new()), Err(PathError::NoServer));
        assert_eq!(t.enter("/NAS", &sv, &Dir::new()), Ok(Step::Here(nas)));
        assert_eq!(t.id(), ROOT_ID);
        // The server's top listed: Music is in it.
        t.set_listed(true);
        let top = listing(&[("Music", EntryKind::Folder, "1"), ("Video", EntryKind::Folder, "2")]);
        assert_eq!(t.enter("/NAS/Music", &sv, &top), Ok(Step::Here(nas)));
        assert_eq!(t.id(), "1");
        // Not yet listed: one deeper asks for the listing first, without moving.
        let music = listing(&[
            ("Albums", EntryKind::Folder, "1$7"),
            ("x.mp3", EntryKind::Track, "http://u"),
        ]);
        assert_eq!(t.enter("/NAS/Music/Albums", &sv, &music), Ok(Step::ListFirst(nas)));
        assert_eq!(t.id(), "1");
        t.set_listed(true);
        assert_eq!(t.enter("/NAS/Music/x.mp3", &sv, &music), Err(PathError::NotFound));
        assert_eq!(t.enter("/NAS/Music/Gone", &sv, &music), Err(PathError::NotFound));
        assert_eq!(t.enter("/NAS/Music/Albums", &sv, &music), Ok(Step::Here(nas)));
        assert_eq!(t.id(), "1$7");
        // Up (Backspace), and the same folder again.
        assert_eq!(t.enter("/NAS/Music", &sv, &Dir::new()), Ok(Step::Here(nas)));
        assert_eq!(t.id(), "1");
        assert_eq!(t.enter("/NAS/Music", &sv, &Dir::new()), Ok(Step::Here(nas)));
        assert_eq!(t.enter("/NAS", &sv, &Dir::new()), Ok(Step::Here(nas)));
        assert_eq!(t.id(), ROOT_ID);
    }

    /// Follows `path` as the firmware's `net ls` does: each `ListFirst` lists the trail's folder from `tree`.
    fn walk_to(t: &mut Trail, path: &str, sv: &Servers, tree: &[(&str, Dir)]) -> (Result<Place, PathError>, usize) {
        let mut dir = Dir::new();
        for lists in 0..=DEPTH_MAX + 1 {
            match t.enter(path, sv, &dir) {
                Ok(Step::Here(p)) => return (Ok(p), lists),
                Ok(Step::ListFirst(_)) => {
                    dir = Dir::new();
                    if let Some((_, d)) = tree.iter().find(|(id, _)| *id == t.id()) {
                        for e in (0..d.len()).filter_map(|i| d.get(i)) {
                            dir.push(e.name, e.kind, e.target, 0);
                        }
                    }
                    t.set_listed(true);
                }
                Err(e) => return (Err(e), lists),
            }
        }
        (Err(PathError::TooDeep), DEPTH_MAX + 2)
    }

    // REQ: NET-1
    #[test]
    fn a_folder_is_found_from_anywhere_by_listing_the_way() {
        // PLAN M10.6: `net ls /NAS/Music` right after `net`, or a sibling of the folder listed
        // last, said "not found: go back and list it again". Now the trail lists each folder on the way.
        let sv = servers();
        let nas = Place::Folder { server: 0 };
        let tree = [
            (
                ROOT_ID,
                listing(&[("Music", EntryKind::Folder, "1"), ("Video", EntryKind::Folder, "2")]),
            ),
            (
                "1",
                listing(&[
                    ("All Music", EntryKind::Folder, "1$1"),
                    ("Recently Added", EntryKind::Folder, "1$2"),
                    ("x.mp3", EntryKind::Track, "http://u"),
                ]),
            ),
            ("1$1", listing(&[("a.mp3", EntryKind::Track, "http://a")])),
        ];
        let mut t = Trail::new();
        // From the top (nothing listed): the server's top, then Music, two listings on the way.
        assert_eq!(walk_to(&mut t, "/NAS/Music/All Music", &sv, &tree), (Ok(nas), 2));
        assert_eq!(t.id(), "1$1");
        // A sibling of the folder listed last: up to Music, listed, then down.
        assert_eq!(walk_to(&mut t, "/NAS/Music/Recently Added", &sv, &tree), (Ok(nas), 1));
        assert_eq!(t.id(), "1$2");
        // Another branch from the top; from the radio folder; a name that isn't there.
        assert_eq!(walk_to(&mut t, "/NAS/Video", &sv, &tree), (Ok(nas), 1));
        assert_eq!(t.id(), "2");
        assert_eq!(walk_to(&mut t, "/Internet radio", &sv, &tree), (Ok(Place::Radio), 0));
        assert_eq!(walk_to(&mut t, "/NAS/Music", &sv, &tree), (Ok(nas), 1));
        assert_eq!(t.id(), "1");
        assert_eq!(
            walk_to(&mut t, "/NAS/Music/Nope/Deeper", &sv, &tree).0,
            Err(PathError::NotFound)
        );
        assert_eq!(
            walk_to(&mut t, "/NAS/Music/x.mp3", &sv, &tree).0,
            Err(PathError::NotFound)
        );
    }

    /// `Trail::write_not_found` after `walk_to(path)` failed with `NotFound` (the `Dir` the walk listed last is
    /// rebuilt from `tree` at the trail's folder).
    fn not_found(path: &str, tree: &[(&str, Dir)]) -> std::string::String {
        let sv = servers();
        let mut t = Trail::new();
        assert_eq!(walk_to(&mut t, path, &sv, tree).0, Err(PathError::NotFound), "{path}");
        let mut dir = Dir::new();
        if let Some((_, d)) = tree.iter().find(|(id, _)| *id == t.id()) {
            for e in (0..d.len()).filter_map(|i| d.get(i)) {
                dir.push(e.name, e.kind, e.target, e.index);
            }
            if d.more() {
                dir.set_more();
            }
        }
        let mut out = std::string::String::new();
        t.write_not_found(path, &dir, &mut out).unwrap();
        out
    }

    // REQ: NET-1
    #[test]
    fn not_found_says_which_name_isnt_in_which_folder() {
        // "not found: go back and list it again" was wrong once `net ls` walks any path.
        let names: std::vec::Vec<std::string::String> =
            (0..ENTRIES_MAX).map(|i| std::format!("Album {i:03}")).collect();
        let mut big = Dir::new();
        for (i, n) in names.iter().enumerate() {
            assert!(big.push(n, EntryKind::Folder, "1$9", i as u32));
        }
        // A server that has more than one page: the listing says so.
        big.set_more();
        let tree = [
            (
                ROOT_ID,
                listing(&[("Music", EntryKind::Folder, "1"), ("Big", EntryKind::Folder, "2")]),
            ),
            (
                "1",
                listing(&[
                    ("All Music", EntryKind::Folder, "1$1"),
                    ("x.mp3", EntryKind::Track, "http://u"),
                ]),
            ),
            ("2", big),
        ];
        assert_eq!(not_found("/NAS/Nope", &tree), "\"Nope\" isn't in /NAS");
        assert_eq!(
            not_found("/NAS/Music/Nope/Deeper", &tree),
            "\"Nope\" isn't in /NAS/Music"
        );
        assert_eq!(not_found("/NAS//Music/Nope/", &tree), "\"Nope\" isn't in /NAS//Music");
        assert_eq!(
            not_found("/NAS/Music/x.mp3", &tree),
            "\"x.mp3\" in /NAS/Music is a track, not a folder"
        );
        assert_eq!(
            not_found("/NAS/Big/Album 200", &tree),
            "\"Album 200\" isn't in the first 128 entries of /NAS/Big"
        );
        assert_eq!(
            not_found("/Internet radio/Jazz", &tree),
            "\"Jazz\" isn't a folder: /Internet radio has only stations"
        );
        // A later page listed (the menu's Down past the end), then a name looked up in it.
        let sv = servers();
        let mut t = Trail::new();
        assert!(t.enter("/NAS", &sv, &Dir::new()).is_ok());
        t.set_listed(true);
        let mut page = Dir::new();
        page.push("Late", EntryKind::Folder, "7", 128);
        page.push("Later", EntryKind::Folder, "8", 129);
        assert_eq!(t.enter("/NAS/Gone", &sv, &page), Err(PathError::NotFound));
        let mut out = std::string::String::new();
        t.write_not_found("/NAS/Gone", &page, &mut out).unwrap();
        assert_eq!(out, "\"Gone\" isn't in entries 129-130 of /NAS");
    }

    // REQ: NET-1
    #[test]
    fn a_track_is_found_only_in_the_folder_listed_last() {
        let sv = servers();
        let mut t = Trail::new();
        assert!(t.enter("/NAS", &sv, &Dir::new()).is_ok());
        t.set_listed(true);
        let d = listing(&[
            ("Song", EntryKind::Track, "http://h/1.mp3"),
            ("Film", EntryKind::Other, "http://h/1.mkv"),
            ("Sub", EntryKind::Folder, "9"),
        ]);
        assert_eq!(t.track("/NAS/Song", &sv, &d).unwrap().target, "http://h/1.mp3");
        assert_eq!(t.track("/NAS/Film", &sv, &d), Err(PathError::NotPlayable));
        assert_eq!(t.track("/NAS/Sub", &sv, &d), Err(PathError::NotATrack));
        assert_eq!(t.track("/NAS/Nothing", &sv, &d), Err(PathError::NotFound));
        assert_eq!(t.track("/NAS/Sub/Song", &sv, &d), Err(PathError::NotFound));
        t.set_listed(false);
        assert_eq!(t.track("/NAS/Song", &sv, &d), Err(PathError::NotFound));
    }

    const DIDL: &str = "&lt;DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\"&gt;\
&lt;container id=\"64$0\" parentID=\"64\" restricted=\"1\" childCount=\"3\"&gt;&lt;dc:title&gt;Rock &amp;amp; Roll&lt;/dc:title&gt;&lt;upnp:class&gt;object.container.storageFolder&lt;/upnp:class&gt;&lt;/container&gt;\
&lt;item id=\"64$1\" parentID=\"64\" restricted=\"1\"&gt;&lt;dc:title&gt;Song&lt;/dc:title&gt;&lt;upnp:class&gt;object.item.audioItem.musicTrack&lt;/upnp:class&gt;&lt;res protocolInfo=\"http-get:*:audio/mpeg:DLNA.ORG_PN=MP3\" duration=\"0:03:15.000\"&gt;http://192.168.1.10:8200/MediaItems/22.mp3&lt;/res&gt;&lt;/item&gt;\
&lt;item id=\"64$2\" parentID=\"64\" restricted=\"1\"&gt;&lt;dc:title&gt;Lossless&lt;/dc:title&gt;&lt;res protocolInfo=\"http-get:*:audio/x-ms-wma:*\"&gt;http://192.168.1.10:8200/MediaItems/23.flac&lt;/res&gt;&lt;/item&gt;\
&lt;/DIDL-Lite&gt;";

    /// A minidlna-style answer to a Browse, as it comes over HTTP (chunked, as minidlna sends it with HTTP/1.1).
    fn answer(didl: &str, returned: u32, total: u32) -> StdVec<u8> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Result>{didl}</Result><NumberReturned>{returned}</NumberReturned><TotalMatches>{total}</TotalMatches><UpdateID>7</UpdateID></u:BrowseResponse></s:Body></s:Envelope>\r\n"
        );
        let mut out = b"HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nTransfer-Encoding: chunked\r\nServer: Linux UPnP/1.0 MiniDLNA/1.3.0\r\n\r\n".to_vec();
        for chunk in body.as_bytes().chunks(700) {
            out.extend(format!("{:x}\r\n", chunk.len()).bytes());
            out.extend_from_slice(chunk);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
        out
    }

    /// Each entry's kind, title and whether it plays.
    type Got = StdVec<(Kind, StdString, bool)>;

    fn read(bytes: &[u8], piece: usize) -> (Got, Result<BrowseCounts, BrowseError>) {
        let mut p = BrowsePipe::new();
        let mut got = StdVec::new();
        for part in bytes.chunks(piece) {
            if let Err(e) = p.feed(part, &mut |e| got.push((e.kind, e.title.as_str().into(), e.playable))) {
                return (got, Err(e));
            }
        }
        (got, p.finish())
    }

    // REQ: NET-1
    #[test]
    fn a_browse_answer_gives_its_entries_in_any_pieces() {
        let bytes = answer(DIDL, 3, 40);
        for piece in [1, 3, 64, 1000, bytes.len()] {
            let (got, counts) = read(&bytes, piece);
            assert_eq!(
                got,
                [
                    (Kind::Container, "Rock & Roll".into(), false),
                    (Kind::Item, "Song".into(), true),
                    (Kind::Item, "Lossless".into(), false),
                ],
                "pieces of {piece}"
            );
            assert_eq!(
                counts,
                Ok(BrowseCounts {
                    number_returned: 3,
                    total_matches: 40
                })
            );
        }
        // Into a folder: one folder, one track, one greyed.
        let mut d = Dir::new();
        let mut p = BrowsePipe::new();
        let mut i = 0;
        p.feed(&bytes, &mut |e| {
            d.push_didl(e, i);
            i += 1;
        })
        .unwrap();
        assert!(p.is_done());
        assert_eq!(d.find("Rock & Roll").unwrap().target, "64$0");
        assert_eq!(d.find("Song").unwrap().kind, EntryKind::Track);
        assert_eq!(d.find("Lossless").unwrap().kind, EntryKind::Other);
    }

    // REQ: NET-1
    #[test]
    fn a_failed_page_is_taken_out_before_it_is_asked_again() {
        let mut d = Dir::new();
        d.push("Albums", EntryKind::Folder, "1$7", 0);
        d.push("Song", EntryKind::Track, "http://h/1.mp3", 1);
        // The second page's try breaks off after one entry …
        d.push("Song", EntryKind::Track, "http://h/2.mp3", 2);
        d.truncate(2);
        assert_eq!(d.len(), 2);
        // … and asked again, its entries come back under the same names (no "Song (2)" left over).
        assert!(d.push("Song", EntryKind::Track, "http://h/2.mp3", 2));
        assert!(d.push("Other", EntryKind::Track, "http://h/3.mp3", 3));
        assert_eq!(d.find("Song (2)").unwrap().target, "http://h/2.mp3");
        assert_eq!(d.find("Other").unwrap().target, "http://h/3.mp3");
        assert_eq!(d.get(1).unwrap().target, "http://h/1.mp3");
        d.truncate(9);
        assert_eq!(d.len(), 4);
        d.truncate(0);
        assert!(d.is_empty());
        assert!(d.push("New", EntryKind::Folder, "x", 0));
        assert_eq!(d.get(0).unwrap().target, "x");
        // A page kept from its end: the failed try (from index 40) has pushed earlier entries out; taking it out by
        // index leaves the run before it, and the retry ends the page where it should.
        let url = |i: u32| format!("http://h/{i:03}/{}", "x".repeat(240));
        let mut d = Dir::new();
        d.set_keep_last(true);
        for i in 0..50 {
            d.push(&format!("t{i}"), EntryKind::Track, &url(i), i);
        }
        let first = d.first_index().unwrap();
        assert!(first > 10, "the try dropped the first entries");
        d.drop_from(40);
        assert_eq!(ids(&d), (first..40).collect::<StdVec<_>>());
        for i in 40..50 {
            d.push(&format!("t{i}"), EntryKind::Track, &url(i), i);
        }
        assert_eq!(ids(&d), (first..50).collect::<StdVec<_>>());
        d.drop_from(0);
        assert!(d.is_empty());
    }

    /// A MiniDLNA 1.3 music item as it lists one (names changed): one MP3 `res` with DLNA flags, cover art as an
    /// `upnp:albumArtURI` with its own namespace, an apostrophe and an `&` in the title.
    const MINIDLNA_ITEM: &str = "&lt;item id=\"1$FF0$64$0$F4$0\" parentID=\"1$FF0\" restricted=\"1\" refID=\"64$0$F4$0\"&gt;&lt;dc:title&gt;Track's Name (feat. Singer One &amp;amp; Singer Two)&lt;/dc:title&gt;&lt;upnp:class&gt;object.item.audioItem.musicTrack&lt;/upnp:class&gt;&lt;dc:creator&gt;Artist &amp;amp; Band&lt;/dc:creator&gt;&lt;upnp:artist&gt;Artist &amp;amp; Band&lt;/upnp:artist&gt;&lt;upnp:album&gt;Album&lt;/upnp:album&gt;&lt;res size=\"11482339\" duration=\"0:04:25.198\" bitrate=\"320000\" sampleFrequency=\"44100\" nrAudioChannels=\"2\" protocolInfo=\"http-get:*:audio/mpeg:DLNA.ORG_PN=MP3;DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000\"&gt;http://192.168.1.10:8200/MediaItems/74310.mp3&lt;/res&gt;&lt;upnp:albumArtURI dlna:profileID=\"JPEG_TN\" xmlns:dlna=\"urn:schemas-dlna-org:metadata-1-0/\"&gt;http://192.168.1.10:8200/AlbumArt/12-74310.jpg&lt;/upnp:albumArtURI&gt;&lt;/item&gt;";

    // REQ: NET-1
    #[test]
    fn a_minidlna_music_page_lists_its_mp3s_as_playable() {
        // A full page of 32 such items (~1 KB each), answered with a Content-Length as MiniDLNA 1.3 does.
        let mut didl = StdString::from(
            "&lt;DIDL-Lite xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\" xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" xmlns:dlna=\"urn:schemas-dlna-org:metadata-1-0/\"&gt;",
        );
        for _ in 0..32 {
            didl.push_str(MINIDLNA_ITEM);
        }
        didl.push_str("&lt;/DIDL-Lite&gt;");
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Result>{didl}</Result>\n<NumberReturned>32</NumberReturned>\n<TotalMatches>40</TotalMatches>\n<UpdateID>3</UpdateID></u:BrowseResponse></s:Body></s:Envelope>\r\n"
        );
        let mut bytes = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nConnection: close\r\nContent-Length: {}\r\nServer: Linux DLNADOC/1.50 UPnP/1.0 MiniDLNA/1.3.3\r\nEXT:\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        let mut entries = StdVec::new();
        let mut p = BrowsePipe::new();
        for part in bytes.chunks(1536) {
            p.feed(part, &mut |e| entries.push(e.clone())).unwrap();
        }
        assert_eq!(
            p.finish(),
            Ok(BrowseCounts {
                number_returned: 32,
                total_matches: 40
            })
        );
        assert_eq!(entries.len(), 32);
        let e = &entries[0];
        assert_eq!(e.title.as_str(), "Track's Name (feat. Singer One & Singer Two)");
        assert!(e.playable);
        assert_eq!(e.mime.as_str(), "audio/mpeg");
        assert_eq!(e.url.as_str(), "http://192.168.1.10:8200/MediaItems/74310.mp3");
        assert_eq!(e.duration_ms, Some(265_198));
        // Into the menu's folder: the same name 32 times becomes 32 tracks, numbered.
        let mut d = Dir::new();
        for (i, e) in entries.iter().enumerate() {
            d.push_didl(e, i as u32);
        }
        assert_eq!(
            d.find("Track's Name (feat. Singer One & Singer Two)").unwrap().kind,
            EntryKind::Track
        );
        assert_eq!(d.len(), 32);
    }

    // REQ: NET-1
    #[test]
    fn faults_cut_answers_and_garbage_are_errors() {
        let fault = b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 300\r\n\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>701</errorCode></UPnPError></detail></s:Fault></s:Body></s:Envelope>";
        let (got, r) = read(fault, 17);
        assert!(got.is_empty());
        assert_eq!(r, Err(BrowseError::Upnp(UpnpError::Fault(701))));
        let bytes = answer(DIDL, 3, 3);
        let (_, r) = read(&bytes[..bytes.len() / 2], 50);
        assert!(r.is_err());
        let (_, r) = read(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n", 5);
        assert_eq!(r, Err(BrowseError::Status(404)));
        let (_, r) = read(b"\xff\xfe\x00 not http at all\r\n\r\n", 4);
        assert!(r.is_err());
    }

    use super::sim::Sim;

    /// The ids of a page, in order.
    fn ids(d: &Dir) -> StdVec<u32> {
        (0..d.len()).map(|i| d.get(i).unwrap().index).collect()
    }

    // REQ: NET-1, UI-8
    #[test]
    fn a_page_asks_the_server_for_its_index_window() {
        let sim = Sim::folder(300);
        let mut d = Dir::new();
        let mut head = None;
        let p = sim.list(&mut head, 0, ENTRIES_MAX as u32, &mut d);
        // Read back from the requests' bytes: StartingIndex and RequestedCount, a quarter page each.
        assert_eq!(*sim.asked.borrow(), [(0, 32), (32, 32), (64, 32), (96, 32)]);
        // NumberReturned and TotalMatches: the page and the folder.
        assert_eq!(
            p,
            NetPage {
                first: 0,
                total: 300,
                more: true,
                hidden: false
            }
        );
        assert_eq!(ids(&d), (0..128).collect::<StdVec<_>>());
        assert!(head.is_some());
        // The server's order, not sorted by name.
        assert_eq!(d.get(1).unwrap().name, "Tune 007");
        assert_eq!(d.get(3).unwrap().kind, EntryKind::Folder);
        assert_eq!(d.get(9).unwrap().kind, EntryKind::Other);
        // The last page: 44 entries, the folder's end.
        sim.asked.borrow_mut().clear();
        let p = sim.list(&mut head, 256, 128, &mut d);
        assert_eq!(*sim.asked.borrow(), [(256, 32), (288, 32)]);
        assert_eq!((p.first, p.total, p.more), (256, 300, false));
        assert_eq!(ids(&d), (256..300).collect::<StdVec<_>>());
        // A page before another: only up to where that one starts.
        sim.asked.borrow_mut().clear();
        sim.list(&mut head, 100, 72, &mut d);
        assert_eq!(*sim.asked.borrow(), [(100, 32), (132, 32), (164, 8)]);
        assert_eq!(ids(&d), (100..172).collect::<StdVec<_>>());
    }

    /// Every page of `sim` forwards (each from where the last ended) and back (each up to where the last began), as the
    /// menu turns them; the indices seen, in the order shown.
    fn walk(sim: &Sim) -> (StdVec<u32>, StdVec<u32>) {
        let mut d = Dir::new();
        let mut head = None;
        let mut fwd = StdVec::new();
        let mut start = 0;
        for _ in 0..20 {
            let p = sim.list(&mut head, start, ENTRIES_MAX as u32, &mut d);
            fwd.extend(ids(&d));
            if !p.more {
                break;
            }
            start = p.first + d.len() as u32;
        }
        // Back from the last page.
        let mut pages = std::vec![ids(&d)];
        let mut first = start;
        while first > 0 && pages.len() < 20 {
            let s = first.saturating_sub(ENTRIES_MAX as u32);
            let p = sim.list_page(&mut head, s, first - s, true, &mut d);
            pages.push(ids(&d));
            first = p.first;
        }
        pages.reverse();
        (fwd, pages.concat())
    }

    // REQ: NET-1, UI-8
    #[test]
    fn pages_of_a_300_entry_folder_show_each_entry_once_forwards_and_back() {
        let every: StdVec<u32> = (0..300).collect();
        let (fwd, back) = walk(&Sim::folder(300));
        assert_eq!(fwd, every);
        assert_eq!(back, every);
        // A server that sends everything whatever RequestedCount says: the same pages.
        let mut sim = Sim::folder(300);
        sim.ignore_count = true;
        let (fwd, back) = walk(&sim);
        assert_eq!(fwd, every);
        assert_eq!(back, every);
    }

    // REQ: NET-1, UI-8
    #[test]
    fn long_urls_make_shorter_pages_and_the_walk_back_still_sees_every_entry_once() {
        // ~240-byte URLs: about 34 entries fill the 8 KB arena, far fewer than a page's 128.
        let every: StdVec<u32> = (0..300).collect();
        for ignore_count in [false, true] {
            let mut sim = Sim::folder(300);
            sim.url_pad = 200;
            sim.ignore_count = ignore_count;
            let (fwd, back) = walk(&sim);
            assert_eq!(fwd, every);
            assert_eq!(back, every, "back: each page ends just before the one after it");
        }
        // The page before index 128, from its end: the window's last entries, and where they start.
        let mut sim = Sim::folder(300);
        sim.url_pad = 200;
        let (mut d, mut head) = (Dir::new(), None);
        let p = sim.list_page(&mut head, 0, 128, true, &mut d);
        let kept = d.len() as u32;
        assert!((20..60).contains(&kept), "{kept} entries fit");
        assert_eq!(ids(&d), (128 - kept..128).collect::<StdVec<_>>());
        assert_eq!((p.first, p.total, p.more), (128 - kept, 300, true));
        assert!(
            d.get(0)
                .unwrap()
                .target
                .ends_with(&format!("{}{}.mp3", 128 - kept, "p".repeat(200)))
        );
    }

    // REQ: NET-1, UI-8
    #[test]
    fn a_server_that_ignores_starting_index_never_shows_an_entry_twice() {
        // It honours RequestedCount: every answer is its first 32 entries.
        let mut sim = Sim::folder(300);
        sim.ignore_start = true;
        let mut d = Dir::new();
        let mut head = None;
        let p = sim.list(&mut head, 0, 128, &mut d);
        assert_eq!(ids(&d), (0..32).collect::<StdVec<_>>(), "the first answer only, once");
        assert_eq!(sim.asked.borrow().len(), 2, "the second answer gave it away");
        assert_eq!(
            p,
            NetPage {
                first: 0,
                total: 32,
                more: false,
                hidden: true
            }
        );
        // The next track by its place in the answer, up to what the server gives; then the end (no loop).
        assert_eq!(sim.next_track(head, 4), Some((5, "Tune 035".into())));
        assert_eq!(sim.next_track(head, 8), Some((10, "Tune 070".into())), "past the WMA");
        sim.asked.borrow_mut().clear();
        assert_eq!(sim.next_track(head, 31), None);
        assert_eq!(sim.asked.borrow().len(), 1);
        // A page asked for beyond (an old menu page): empty, "more not shown", not the first entries again.
        let p = sim.list(&mut head, 128, 128, &mut d);
        assert!(d.is_empty() && !p.more && p.hidden);
        // Without the first entry's fingerprint (an unknown folder) it can't be told, but it stays bounded.
        sim.asked.borrow_mut().clear();
        sim.list(&mut None, 128, 128, &mut d);
        assert!(sim.asked.borrow().len() <= 4 && d.len() <= ENTRIES_MAX);
        // It also ignores RequestedCount (sends all 300 each time): every page is right.
        sim.ignore_count = true;
        let (fwd, back) = walk(&sim);
        assert_eq!(fwd, (0..300).collect::<StdVec<_>>());
        assert_eq!(back, fwd);
        assert_eq!(sim.next_track(head, 200), Some((201, "Tune 207".into())));
    }

    // REQ: NET-1, UI-8
    #[test]
    fn a_total_of_zero_or_a_wrong_one_is_not_trusted() {
        let every: StdVec<u32> = (0..300).collect();
        for total in [0, 1000, 100, 1] {
            let mut sim = Sim::folder(300);
            sim.total = Some(total);
            let (fwd, back) = walk(&sim);
            assert_eq!(fwd, every, "TotalMatches {total}");
            assert_eq!(back, every, "TotalMatches {total}");
            // Each page is bounded; the last one ends at the first short answer.
            let mut d = Dir::new();
            sim.asked.borrow_mut().clear();
            let p = sim.list(&mut None, 256, 128, &mut d);
            assert_eq!((d.len(), p.more, p.total), (44, false, 300), "TotalMatches {total}");
            assert!(sim.asked.borrow().len() <= 3);
            // Past the end: an empty page that knows it is past the end.
            let p = sim.list(&mut None, 900, 128, &mut d);
            assert!(d.is_empty() && !p.more && !p.hidden && p.first == 900);
            assert_eq!(sim.next_track(None, 297), Some((298, "Tune 286".into())));
            assert_eq!(sim.next_track(None, 298), None, "the last is a WMA: the end");
        }
        // A folder exactly a page long with no total: one more request finds the end.
        let mut sim = Sim::folder(128);
        sim.total = Some(0);
        let mut d = Dir::new();
        let p = sim.list(&mut None, 0, 128, &mut d);
        assert_eq!(
            (d.len(), p.more, p.total),
            (128, true, 0),
            "unknown: maybe more, no End"
        );
        let p = sim.list(&mut None, 128, 128, &mut d);
        assert_eq!((d.len(), p.more, p.total), (0, false, 128));
    }

    // REQ: NET-1, UI-8
    #[test]
    fn past_the_end_the_total_is_the_servers() {
        // Board: `net ls … @128` on a 3-entry folder said "0 entries from @128 of 128".
        let sim = Sim::folder(3);
        let mut d = Dir::new();
        for start in [3, 128, 100_000] {
            let p = sim.list(&mut None, start, 128, &mut d);
            assert_eq!((d.len(), p.first, p.total, p.more), (0, start, 3, false), "@{start}");
        }
        // Without a total the end is known only to be no later than where nothing came (as before).
        let mut sim = Sim::folder(3);
        sim.total = Some(0);
        let p = sim.list(&mut None, 128, 128, &mut d);
        assert_eq!((d.len(), p.total, p.more), (0, 128, false));
    }

    /// A folder of 40 whose entries 5, 6 and 7 have titles (as sent inside the SOAP envelope, so escaped once more
    /// than the DIDL-Lite) that a server can get wrong: a stray `<`, an `&` not escaped at all, a tag too long.
    fn faulty_folder() -> Sim {
        let mut sim = Sim::folder(40);
        sim.items[5].1 = "Love &lt;3 you".into();
        sim.items[6].1 = "Rock & Roll &nbsp;&#;".into();
        sim.items[7].1 = format!("Long &lt;b x='{}'&gt; tag", "y".repeat(900));
        sim
    }

    // REQ: NET-1
    #[test]
    fn an_entry_that_cannot_be_read_is_skipped_in_its_place() {
        // Board: pages of a big MiniDLNA folder from @14505 failed "garbled folder listing" every time.
        let sim = faulty_folder();
        let mut d = Dir::new();
        let p = sim.list(&mut None, 0, 128, &mut d);
        assert_eq!((d.len(), p.total, p.more), (40, 40, false));
        assert_eq!(
            ids(&d),
            (0..40).collect::<StdVec<_>>(),
            "the entries after keep their places"
        );
        let e = |i: usize| d.get(i).map(|e| (e.name, e.kind)).unwrap();
        assert_eq!(e(5), (UNREADABLE, EntryKind::Other));
        assert_eq!(e(6), ("Rock & Roll &nbsp;&#;", EntryKind::Track));
        assert_eq!(e(7).0, "(unreadable entry) (2)");
        assert_eq!(e(8), ("Tune 016", EntryKind::Track));
        // From a later page, the next track steps over them.
        assert_eq!(sim.next_track(None, 4), Some((6, "Rock & Roll &nbsp;&#;".into())));
        assert_eq!(sim.next_track(None, 6), Some((8, "Tune 016".into())));
    }

    // REQ: NET-1
    #[test]
    fn the_pipe_counts_unreadable_entries_and_keeps_the_text_before_the_first() {
        let sim = faulty_folder();
        let mut req = [0u8; 1024];
        let url = crate::net::http::parse_url(sim::CONTROL).unwrap();
        let n = crate::net::upnp::write_browse(&mut req, &url, sim::FOLDER, 0, 40).unwrap();
        let bytes = sim.answer(&req[..n]);
        let mut p = BrowsePipe::new();
        for piece in [1, 7, 500, bytes.len()] {
            p.reset();
            let mut titles: StdVec<std::string::String> = StdVec::new();
            for part in bytes.chunks(piece) {
                p.feed(part, &mut |e| {
                    titles.push(if e.unreadable {
                        "?".into()
                    } else {
                        e.title.as_str().into()
                    })
                })
                .unwrap();
            }
            assert_eq!(p.finish().map(|c| (c.number_returned, c.total_matches)), Ok((40, 40)));
            assert_eq!(titles.len(), 40);
            assert_eq!((&titles[5][..], &titles[7][..]), ("?", "?"));
            assert_eq!(p.skipped(), 2, "pieces of {piece}");
            let t = std::str::from_utf8(p.trouble()).unwrap();
            assert!(t.len() <= TROUBLE_LEN && t.len() > 100, "{t}");
            assert!(
                t.contains("<dc:title>Love <3 you</dc:title>") && t.ends_with("</item>"),
                "{t}"
            );
        }
        // A new answer starts with nothing noted.
        p.reset();
        assert_eq!((p.skipped(), p.trouble().len()), (0, 0));
        // An error that ends the answer is noted too (here a `<` the server didn't escape inside Result).
        let body = "<s:Envelope><s:Body><u:BrowseResponse><Result>&lt;DIDL-Lite&gt;&lt;item id=\"1\" parentID=\"0\"&gt;&lt;dc:title&gt;Fine&lt;/dc:title&gt;&lt;/item&gt;<b></Result></u:BrowseResponse></s:Body></s:Envelope>";
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        assert!(p.feed(answer.as_bytes(), &mut |_| {}).is_err());
        assert!(
            std::str::from_utf8(p.trouble())
                .unwrap()
                .contains("&lt;/item&gt;<b></Result>")
        );
    }

    // REQ: NET-1
    #[test]
    fn the_next_track_is_found_by_index_across_pages() {
        let sim = Sim::folder(300);
        let mut d = Dir::new();
        let mut head = None;
        // Page 2 listed; a track on it plays: its index is the server's.
        sim.list(&mut head, 128, 128, &mut d);
        let e = d.find("Tune 186").unwrap();
        assert_eq!((e.index, e.kind), (198, EntryKind::Track));
        assert_eq!(
            sim.next_track(head, e.index),
            Some((200, "Tune 200".into())),
            "199 is a WMA"
        );
        // The last of page 1 (the menu shows page 2 or 1: no matter): the next is page 2's first.
        sim.asked.borrow_mut().clear();
        assert_eq!(sim.next_track(head, 127), Some((128, "Tune 296".into())));
        assert_eq!(*sim.asked.borrow(), [(128, 32)], "one request from its index");
        // Over the end of page 2 into page 3, which no page listed.
        assert_eq!(sim.next_track(head, 255), Some((256, "Tune 292".into())));
        assert_eq!(sim.next_track(head, 297), Some((298, "Tune 286".into())));
        assert_eq!(sim.next_track(head, 298), None);
    }
}

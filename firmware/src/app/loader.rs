// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loading from the card (PLAN M8.9, M8.11, M8.18): archives, big files and fonts into the PSRAM, and the generator's
//! font areas.

#[cfg(feature = "storage-sd")]
use core::fmt::Write as _;
#[cfg(feature = "storage-sd")]
use core::ptr::addr_of;
#[cfg(feature = "storage-sd")]
use core::ptr::addr_of_mut;
use core::sync::atomic::Ordering;

use embassy_time::Timer;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::Archive;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::ArchiveError;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::Workspace;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::is_archive_name;
#[cfg(feature = "storage-sd")]
use synth_core::fs::archive::member_refusal;

#[cfg(feature = "storage-sd")]
use crate::PSRAM_ID;
#[cfg(feature = "storage-sd")]
use crate::audio::PCM_LATE;
#[cfg(feature = "storage-sd")]
use crate::audio_player::play_audio;
#[cfg(feature = "storage-sd")]
use crate::console::Out;
#[cfg(feature = "storage-sd")]
use crate::layout::LOAD_MAX;
#[cfg(feature = "storage-sd")]
use crate::layout::STREAM_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::STREAM_LEN;
#[cfg(feature = "storage-sd")]
use crate::layout::msc_blocks;
#[cfg(feature = "storage-sd")]
use crate::player::OGG_AT;
#[cfg(feature = "storage-sd")]
use crate::player::OggFrom;
#[cfg(feature = "storage-sd")]
use crate::player::PLAY_CMD;
#[cfg(feature = "storage-sd")]
use crate::player::PlayCmd;
#[cfg(feature = "storage-sd")]
use crate::player::play_ogg;
#[cfg(feature = "storage-sd")]
use crate::sd::Apart;
#[cfg(feature = "storage-sd")]
use crate::sd::ArchiveSlot;
#[cfg(feature = "storage-sd")]
use crate::sd::CardSource;
#[cfg(feature = "storage-sd")]
use crate::sd::big_midi_at;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::ARENA;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_ABORT;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_AREA_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_NEEDS;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_PDTA_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_SF3;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::GEN_SUBSET;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::LOAD_ABORTED;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::LOAD_DONE;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::LOAD_FAILED;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::LOAD_TOO_BIG;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_BIG;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MARK_AT;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MARK_MAX;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_MIDI_ROOM;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_NEEDS_AT;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_TMP_AT;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF_TMP_LEN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF3_HEAP_MIN;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF3_HEAP_SPARE;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::SF3_ROOM;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::gen_area_len;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::gen_pdta_at;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::sf_midi_at;
#[cfg(feature = "storage-sd")]
use crate::ui_screen;
use crate::{audio::PCM_ON, pcm::BIG_HEAD, pcm::BIG_TAIL, sf2_player::SF_GEN, sf2_player::SF_GEN_RING};
#[cfg(feature = "storage-sd")]
use synth_core::audio::is_audio_name;

/// The SD task: the archive reader's working memory (SPEC §14.10, ~48 KB), zeroed afresh for each command. It lives
/// in the MP3 stream window (`STREAM_AT`), which only `play_mp3` uses otherwise, also in the SD task and never while
/// an archive is read (`.psram_bss` has no 48 KB left). None without PSRAM.
#[cfg(feature = "storage-sd")]
pub(crate) fn archive_ws(_slot: &mut ArchiveSlot) -> Option<&mut Workspace> {
    const _: () = assert!(
        core::mem::size_of::<Workspace>() <= STREAM_LEN && STREAM_AT.is_multiple_of(core::mem::align_of::<Workspace>())
    );
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        return None;
    }
    // SAFETY: the PSRAM is set up (PSRAM_ID); the window is above LOAD_MAX, aligned and big enough (the assert); its
    // only other user is `play_mp3`, in this same task, which never runs while the one `ArchiveSlot` is borrowed;
    // all-zero bytes are a valid `Workspace` (integers and arrays; miniz_oxide's `DecompressorOxide::new` is all
    // zeros: SPEC §14.10).
    Some(unsafe {
        let p = (pico2plus_synth_firmware::psram::BASE + STREAM_AT) as *mut Workspace;
        core::ptr::write_bytes(p, 0, 1);
        &mut *p
    })
}

/// `archive:inner` (or a bare archive name, `inner` empty) → the archive's card path and the name inside it.
#[cfg(feature = "storage-sd")]
pub(crate) fn split_archive(path: &str) -> Option<(&str, &str)> {
    let (outer, inner) = path.split_once(':').unwrap_or((path, ""));
    is_archive_name(outer.as_bytes()).then_some((outer, inner))
}

#[cfg(feature = "storage-sd")]
/// Why a file in an archive didn't list or load: the card, or the archive (its `message()`).
pub(crate) enum ArcFail {
    Sd(pico2plus_synth_firmware::drivers::sd::SdError),
    Archive(ArchiveError),
    NoPsram,
}

#[cfg(feature = "storage-sd")]
impl core::fmt::Display for ArcFail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ArcFail::Sd(e) => write!(f, "{e:?}"),
            ArcFail::Archive(e @ ArchiveError::TooBig { size }) => write!(f, "{} ({} KB)", e.message(), size / 1024),
            ArcFail::Archive(e) => f.write_str(e.message()),
            ArcFail::NoPsram => f.write_str("no PSRAM"),
        }
    }
}

#[cfg(feature = "storage-sd")]
impl From<ArchiveError> for ArcFail {
    fn from(e: ArchiveError) -> Self {
        ArcFail::Archive(e)
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task: opens the archive `outer` on the card and calls `f` with it and its reader.
pub(crate) fn with_archive<R>(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    ws: &mut Workspace,
    outer: &str,
    f: impl FnOnce(
        &Archive<'_>,
        &mut pico2plus_synth_firmware::drivers::sd::ArchiveReader<'_, '_>,
        &mut Workspace,
    ) -> Result<R, ArcFail>,
) -> Result<R, ArcFail> {
    use pico2plus_synth_firmware::drivers::sd;
    let file = sd::OpenFile::open(bus, vm, outer).map_err(ArcFail::Sd)?;
    let mut rd = sd::ArchiveReader::new(vm, &file);
    let file_name = outer.rsplit('/').next().unwrap_or(outer);
    let r = Archive::open(&mut rd, ws, file_name.as_bytes())
        .map_err(ArcFail::from)
        .and_then(|a| f(&a, &mut rd, ws));
    file.close(vm);
    r
}

#[cfg(feature = "storage-sd")]
/// The SD task: extracts `inner` from the archive `outer` (empty: its first playable file) into `mem`, at the offset
/// `place` gives for the entry's name and size (None: it doesn't fit). Writes the entry's name into `name` and
/// returns where the data is, its length and the name's length.
#[allow(clippy::too_many_arguments)]
fn archive_extract(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    ws: &mut Workspace,
    outer: &str,
    inner: &str,
    mem: &mut [u8],
    name: &mut [u8; synth_core::fs::archive::NAME_MAX],
    place: impl FnOnce(&[u8], u64) -> Option<usize>,
) -> Result<(usize, usize, usize), ArcFail> {
    with_archive(bus, vm, ws, outer, |a, rd, ws| {
        let (loc, n) = if inner.is_empty() {
            a.first_playable(rd, ws, name)?
        } else {
            let n = inner.len().min(name.len());
            name[..n].copy_from_slice(&inner.as_bytes()[..n]);
            (a.find(rd, ws, inner.as_bytes())?, n)
        };
        let at = place(&name[..n], loc.size).ok_or(ArchiveError::TooBig { size: loc.size })?;
        let len = a.extract(rd, ws, &loc, mem.get_mut(at..).unwrap_or(&mut []))?;
        Ok((at, len, n))
    })
}

/// Does `name` end in one of `exts` (with their dots), any case?
#[cfg(feature = "storage-sd")]
pub(crate) fn has_ext(name: &[u8], exts: &[&[u8]]) -> bool {
    exts.iter().any(|e| {
        name.get(name.len().saturating_sub(e.len())..)
            .is_some_and(|x| x.eq_ignore_ascii_case(e))
    })
}

#[cfg(feature = "storage-sd")]
pub(crate) const MIDI_EXTS: [&[u8]; 3] = [b".mid", b".midi", b".smf"];

/// Where a file to play goes in the PSRAM: a MIDI file after a loaded SoundFont, to play through it; anything else
/// at the start, over the font (which is then gone).
#[cfg(feature = "storage-sd")]
pub(crate) fn play_at(midi: bool) -> usize {
    let font_len = SF_LEN.load(Ordering::Acquire) as usize;
    if midi && font_len > 0 {
        sf_midi_at(font_len)
    } else {
        if font_len > 0 {
            SF_LEN.store(0, Ordering::Release);
            let _ = write!(Out, "sf: the SoundFont is unloaded (another file takes its place)\r\n");
        }
        0
    }
}

/// Starts the player for `name`, loaded into the PSRAM at `at` (`play_at`), by its extension.
#[cfg(feature = "storage-sd")]
pub(crate) fn start_loaded(name: &[u8], at: usize, len: usize) {
    PLAY_CMD.signal(if has_ext(name, &[b".mod", b".s3m", b".xm", b".it"]) {
        PlayCmd::ModPsram(len)
    } else if has_ext(name, &[b".sid"]) {
        PlayCmd::SidPsram(len)
    } else {
        PlayCmd::Psram { at, len }
    });
}

#[cfg(feature = "storage-sd")]
/// The SD task: `play archive[:inner]` (PLAN M8.20, SPEC §14.10). Extracts the entry (no `inner`: the first playable
/// one) into the PSRAM where `play` loads files, then plays it by its name's extension; a MIDI file with a big font
/// loaded goes the big font's way. The inflating blocks core 0's executor (the watchdog is fed by each card read).
pub(crate) async fn play_from_archive(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    ws: Option<&mut Workspace>,
    big_font: &str,
    path: &str,
    outer: &str,
    inner: &str,
) {
    // Refused before anything is extracted (an MP3 would be loaded into the PSRAM, then not play).
    if let Some(why) = member_refusal(inner.as_bytes()) {
        let _ = write!(Out, "sd: {path}: {why}\r\n");
        ui_screen::menu_error(format_args!("{why}"));
        return;
    }
    let t0 = embassy_time::Instant::now();
    let big = SF_BIG.load(Ordering::Acquire);
    let mut midi = false;
    let mut name = [0u8; synth_core::fs::archive::NAME_MAX];
    let r = match ws {
        Some(ws) => {
            // SAFETY: the PSRAM was found (a workspace exists), and the player, its only other user, has stopped.
            let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
            let mem = mem.get_mut(..LOAD_MAX).unwrap_or(&mut []);
            archive_extract(bus, vm, ws, outer, inner, mem, &mut name, |n, size| {
                let size = usize::try_from(size).ok()?;
                midi = has_ext(n, &MIDI_EXTS);
                if has_ext(n, &[b".ogg"]) || is_audio_name(n) {
                    // Below the player's window and heap.
                    (size <= OGG_AT).then(|| play_at(false))
                } else if midi && big {
                    SF_LEN.store(0, Ordering::Release);
                    (size <= SF_MIDI_ROOM).then(|| big_midi_at(size))
                } else if size <= LOAD_MAX {
                    Some(play_at(midi))
                } else {
                    None
                }
            })
        }
        None => Err(ArcFail::NoPsram),
    };
    match r {
        Ok((at, len, n)) => {
            let bytes = name.get(..n).unwrap_or(&[]);
            let entry = core::str::from_utf8(bytes).unwrap_or("?");
            let _ = write!(
                Out,
                "sd: {outer}: {entry}, {len} bytes into PSRAM in {} ms\r\n",
                t0.elapsed().as_millis()
            );
            ui_screen::set_file_name(entry);
            if has_ext(bytes, &[b".ogg"]) {
                Apart(play_ogg(vm, OggFrom::Psram(len), entry)).await;
            } else if is_audio_name(bytes) {
                Apart(play_audio(vm, OggFrom::Psram(len), entry)).await;
            } else if midi && big {
                if let Some((at, len)) = load_big(bus, vm, big_font, path, Some(len)).await {
                    PLAY_CMD.signal(PlayCmd::Psram { at, len });
                }
            } else {
                start_loaded(bytes, at, len);
            }
        }
        Err(e) => {
            let _ = write!(Out, "sd: {path}: {e}\r\n");
            ui_screen::menu_error(format_args!("{e}: {}", if inner.is_empty() { outer } else { inner }));
        }
    }
}

#[cfg(feature = "storage-sd")]
/// The SD task: a MIDI file and the big font cut down to its needs (PLAN M8.10). The file goes at the top of the
/// loading area, the font image below it (from 0, as a whole font would be); `SF_LEN` is set to the image. Each
/// sample is read in 4 KB pieces with a turn for the other tasks between; halved ones through `Halver`. Returns
/// where the MIDI file is, and its length. `loaded`: the MIDI file is already in place (that many bytes at
/// [`big_midi_at`], extracted from an archive), `midi_name` only names it.
pub(crate) async fn load_big(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    font_name: &str,
    midi_name: &str,
    loaded: Option<usize>,
) -> Option<(usize, usize)> {
    use pico2plus_synth_firmware::drivers::sd;
    use synth_core::sf2::subset::{Needs, Subset};
    let t0 = embassy_time::Instant::now();
    // SAFETY: no file is playing (the caller stopped it) and SF_LEN is 0: nothing else reads the loading area. The
    // text area's parts are apart (the consts), only this task uses the text area, one command at a time; a zeroed
    // `Needs` is `Needs::NONE` (plain integers), written in place rather than built on the stack.
    let (mem, needs, tmp, mark) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE;
        let needs = (base + SF_NEEDS_AT) as *mut Needs;
        core::ptr::write_bytes(needs, 0, 1);
        (
            pico2plus_synth_firmware::psram::bytes(),
            &mut *needs,
            core::slice::from_raw_parts_mut((base + SF_TMP_AT) as *mut u8, SF_TMP_LEN),
            core::slice::from_raw_parts_mut((base + SF_MARK_AT) as *mut u32, SF_MARK_MAX),
        )
    };
    // The MIDI file, at the top (from an archive: already there, `loaded` bytes at `big_midi_at`).
    let (midi_len, ok, area, top) = if let Some(midi_len) = loaded {
        let (area, top) = mem
            .get_mut(..LOAD_MAX)
            .unwrap_or(&mut [])
            .split_at_mut(big_midi_at(midi_len));
        (midi_len, true, area, top)
    } else {
        let midi_file = match sd::OpenFile::open(bus, vm, midi_name) {
            Ok(f) => f,
            Err(e) => {
                let _ = write!(Out, "sd: {midi_name}: {e:?}\r\n");
                return None;
            }
        };
        let midi_len = midi_file.len as usize;
        if midi_len > SF_MIDI_ROOM {
            let _ = write!(Out, "sd: {midi_name}: {midi_len} bytes, more than {SF_MIDI_ROOM}\r\n");
            midi_file.close(vm);
            return None;
        }
        let (area, top) = mem
            .get_mut(..LOAD_MAX)
            .unwrap_or(&mut [])
            .split_at_mut(big_midi_at(midi_len));
        let mut src = CardSource {
            vm,
            file: Some(&midi_file),
            fast: None,
            pos: 0,
        };
        let ok = src.fill(top.get_mut(..midi_len).unwrap_or(&mut []));
        midi_file.close(vm);
        (midi_len, ok, area, top)
    };
    let midi: &'static [u8] = top.get(..midi_len).unwrap_or(&[]);
    let smf = match synth_core::midi::smf::Smf::parse(midi) {
        Ok(smf) if ok => smf,
        _ => {
            let _ = write!(Out, "sd: {midi_name}: not a playable MIDI file\r\n");
            return None;
        }
    };
    needs.from_smf(smf);
    // The font: its preset data, the plan, then the samples — the fast way (FAT32) when the file is on a FAT32
    // volume, else the old one.
    let buf = msc_blocks();
    let mut ff: Option<sd::FastFile> = None;
    let mut file: Option<sd::OpenFile> = None;
    match sd::FastFile::open(bus, vm, font_name, buf) {
        Ok(f) => ff = Some(f),
        Err(_) => match sd::OpenFile::open(bus, vm, font_name) {
            Ok(f) => file = Some(f),
            Err(e) => {
                let _ = write!(Out, "sf: {font_name}: {e:?}\r\n");
                return None;
            }
        },
    }
    let mut src = CardSource {
        vm,
        file: file.as_ref(),
        fast: ff.as_mut(),
        pos: 0,
    };
    let mut s = match Subset::begin(&mut src, area) {
        Ok(s) if s.samples() <= SF_MARK_MAX => s,
        Ok(s) => {
            let _ = write!(
                Out,
                "sf: {font_name}: {} samples, more than {SF_MARK_MAX}\r\n",
                s.samples()
            );
            if let Some(f) = ff {
                f.close(vm);
            }
            if let Some(f) = file {
                f.close(vm);
            }
            return None;
        }
        Err(e) => {
            let _ = write!(Out, "sf: {font_name}: {e:?}\r\n");
            if let Some(f) = ff {
                f.close(vm);
            }
            if let Some(f) = file {
                f.close(vm);
            }
            return None;
        }
    };
    // An SF3 font (Ogg Vorbis samples): the top SF3_ROOM of the area holds each stream as it is read, and the
    // decoder's heap after it (`arena`); the image gets the rest.
    let sf3 = synth_core::sf2::Font::parse(area.get(..s.len()).unwrap_or(&[])).is_ok_and(|f| f.compressed());
    let (area, sf3_room) = if sf3 {
        let at = area.len().saturating_sub(SF3_ROOM);
        area.split_at_mut(at)
    } else {
        (area, &mut [][..])
    };
    if let Err(e) = s.plan(&mut src, tmp, area, needs, mark) {
        let _ = write!(
            Out,
            "sf: {midi_name} needs more of {font_name} than fits in the PSRAM, even at half rate ({e:?})\r\n"
        );
        if let Some(f) = ff {
            f.close(vm);
        }
        if let Some(f) = file {
            f.close(vm);
        }
        return None;
    }
    let _ = write!(
        Out,
        "sf: {midi_name}: loading {} of {} samples ({} at half rate), {} KB{} ...\r\n",
        s.kept,
        s.samples().saturating_sub(1),
        s.halved,
        s.sample_bytes / 1024,
        if sf3 { ", decoding Ogg Vorbis" } else { "" }
    );
    let t_plan = t0.elapsed().as_millis();
    let r = copy_samples(&mut src, &s, area, mark, tmp, sf3_room, None).await;
    if let Some(f) = ff {
        f.close(vm);
    }
    if let Some(f) = file {
        f.close(vm);
    }
    let (ogg_bytes, arena_peak) = match r {
        Ok((o, p, _)) => (o, p),
        Err(e) => {
            let _ = write!(Out, "sf: {font_name}: {e}\r\n");
            return None;
        }
    };
    let ms = t0.elapsed().as_millis().max(1);
    if sf3 {
        let _ = write!(
            Out,
            "sf: {} KB of Ogg Vorbis decoded; the decoder's heap peaked at {} of {} KB\r\n",
            ogg_bytes / 1024,
            arena_peak / 1024,
            SF3_ROOM / 1024
        );
    }
    SF_LEN.store(s.len() as u32, Ordering::Release);
    let _ = write!(
        Out,
        "sf: loaded in {} ms ({} ms for the preset data and the plan; {} KB/s); the image is {} KB\r\n",
        ms,
        t_plan,
        s.sample_bytes as u64 / ms,
        s.len() / 1024
    );
    Some((big_midi_at(midi_len), midi_len))
}

#[cfg(feature = "storage-sd")]
/// The SD task: a generated track's font subset (PLAN M8.11), from `GEN_NEEDS` into area `area`, as `load_big` does
/// it for a MIDI file but in pieces short enough to run while the previous track plays: the preset data copied from
/// the copy made at the session's first track (`first`: made now, from the card), the plan in steps, the samples
/// 4 KB at a time. Returns the `LOAD_…` result; `say` prints progress lines (the first track's).
pub(crate) async fn load_gen(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    font_name: &str,
    area: u8,
    first: bool,
) -> u8 {
    let t0 = embassy_time::Instant::now();
    let file = match pico2plus_synth_firmware::drivers::sd::OpenFile::open(bus, vm, font_name) {
        Ok(f) => f,
        Err(e) => {
            let _ = write!(Out, "sf gen: {font_name}: {e:?}\r\n");
            return LOAD_FAILED;
        }
    };
    let mut src = CardSource {
        vm,
        file: Some(&file),
        fast: None,
        pos: 0,
    };
    let r = load_gen_from(&mut src, area, first, t0).await;
    file.close(vm);
    r
}

#[cfg(feature = "storage-sd")]
/// [`load_gen`] with the font open.
async fn load_gen_from(src: &mut CardSource<'_, '_>, area: u8, first: bool, t0: embassy_time::Instant) -> u8 {
    use synth_core::sf2::subset::Subset;
    let late0 = PCM_LATE.load(Ordering::Relaxed);
    // SAFETY: the generator wrote GEN_NEEDS before asking and leaves it alone until we answer; GEN_SUBSET is only
    // this task's. The PSRAM regions below are apart (the consts): area `area` is not the one playing (the generator
    // asks for it only once `play_gen_sf2` has left it, `GEN_SWAP`), the preset data copy and the SF3 room are ours,
    // the text area is this task's (one command at a time).
    let (mem, needs, sub, tmp, mark) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE;
        (
            pico2plus_synth_firmware::psram::bytes(),
            (*addr_of!(GEN_NEEDS)).assume_init_ref(),
            &mut *addr_of_mut!(GEN_SUBSET),
            core::slice::from_raw_parts_mut((base + SF_TMP_AT) as *mut u8, SF_TMP_LEN),
            core::slice::from_raw_parts_mut((base + SF_MARK_AT) as *mut u32, SF_MARK_MAX),
        )
    };
    if first {
        // The preset data, once per session (blocking: nothing plays yet). The areas' size depends on SF3.
        GEN_SF3.store(false, Ordering::Release);
        let at = gen_pdta_at(true);
        let pdta = mem.get_mut(at..at + GEN_PDTA_LEN).unwrap_or(&mut []);
        let mut src2 = CardSource {
            vm: src.vm,
            file: src.file,
            fast: None,
            pos: 0,
        };
        let s = match Subset::begin(&mut src2, pdta) {
            Ok(s) if s.samples() <= SF_MARK_MAX => s,
            Ok(s) => {
                let _ = write!(Out, "sf gen: {} samples, more than {SF_MARK_MAX}\r\n", s.samples());
                return LOAD_FAILED;
            }
            Err(e) => {
                let _ = write!(
                    Out,
                    "sf gen: the font's preset data ({e:?}; at most {} KB)\r\n",
                    GEN_PDTA_LEN / 1024
                );
                return LOAD_FAILED;
            }
        };
        let sf3 = synth_core::sf2::Font::parse(pdta.get(..s.len()).unwrap_or(&[])).is_ok_and(|f| f.compressed());
        // Moved to its place for this kind of font (SF3: lower, below the decoding room).
        let to = gen_pdta_at(sf3);
        if to != at {
            mem.copy_within(at..at + s.len(), to);
        }
        GEN_SF3.store(sf3, Ordering::Release);
        sub.write(s);
    }
    // SAFETY: written above at the session's first track (the generator asks for that one first).
    let s0 = unsafe { sub.assume_init_ref() };
    let mut s = *s0;
    let sf3 = GEN_SF3.load(Ordering::Acquire);
    let len = gen_area_len(sf3);
    let (low, high) = mem.split_at_mut(gen_pdta_at(sf3));
    let (a0, a1) = low.split_at_mut(len);
    // The other area: the playing track's image (none at a session's first track), to copy shared samples from.
    let other_len = GEN_AREA_LEN
        .get(usize::from(area ^ 1))
        .map_or(0, |l| l.load(Ordering::Acquire) as usize);
    let (area_mem, other) = if area == 0 { (a0, &*a1) } else { (a1, &*a0) };
    let other = other.get(..other_len).unwrap_or(&[]);
    let (pdta, high) = high.split_at_mut(GEN_PDTA_LEN.min(high.len()));
    let pdta = pdta.get(..s.len()).unwrap_or(&[]);
    let sf3_room = high.get_mut(..SF3_ROOM).unwrap_or(&mut []);
    let stop = || GEN_ABORT.load(Ordering::Relaxed);
    // The preset data, in pieces.
    for (d, from) in area_mem.chunks_mut(16 * 1024).zip(pdta.chunks(16 * 1024)) {
        d.get_mut(..from.len()).unwrap_or(&mut []).copy_from_slice(from);
        embassy_futures::yield_now().await;
    }
    if stop() {
        return LOAD_ABORTED;
    }
    // The plan, in steps (an SF3 sample's length is read from the end of its stream: one read each).
    ring_first().await;
    if s.mark_needed(area_mem, needs, mark).is_err() {
        return LOAD_FAILED;
    }
    let mut src2 = CardSource {
        vm: src.vm,
        file: src.file,
        fast: None,
        pos: 0,
    };
    for i in 0..s.samples() {
        if s.stream_frames(&mut src2, tmp, area_mem, mark, i).is_err() {
            let _ = write!(Out, "sf gen: sample {i}: its Ogg stream's length isn't readable\r\n");
            return LOAD_FAILED;
        }
        if mark.get(i).is_some_and(|&m| m != 0) && sf3 {
            ring_first().await;
        }
        if stop() {
            return LOAD_ABORTED;
        }
    }
    ring_first().await;
    if s.layout(area_mem, mark).is_err() {
        return LOAD_TOO_BIG;
    }
    let t_plan = t0.elapsed().as_millis();
    if first {
        let _ = write!(
            Out,
            "sf gen: loading {} samples ({} at half rate), {} KB{} ...\r\n",
            s.kept,
            s.halved,
            s.sample_bytes / 1024,
            if sf3 { ", decoding Ogg Vorbis" } else { "" }
        );
    }
    let reused = match copy_samples(src, &s, area_mem, mark, tmp, sf3_room, Some((first, other))).await {
        Ok((_, _, reused)) => reused,
        Err("stopped") => return LOAD_ABORTED,
        Err(e) => {
            let _ = write!(Out, "sf gen: {e}\r\n");
            return LOAD_FAILED;
        }
    };
    if let Some(l) = GEN_AREA_LEN.get(usize::from(area)) {
        l.store(s.len() as u32, Ordering::Release);
    }
    let ms = t0.elapsed().as_millis().max(1);
    let _ = write!(
        Out,
        "sf gen: track samples in area {area}: {} of {} samples ({} at half rate), {} KB, image {} of {} KB, in {} ms \
         ({} ms to plan; {} KB/s; {} KB copied from the playing track's); late ring blocks meanwhile {}\r\n",
        s.kept,
        s.samples().saturating_sub(1),
        s.halved,
        s.sample_bytes / 1024,
        s.len() / 1024,
        len / 1024,
        ms,
        t_plan,
        s.sample_bytes as u64 / ms,
        reused / 1024,
        PCM_LATE.load(Ordering::Relaxed).wrapping_sub(late0)
    );
    LOAD_DONE
}

/// A generated track's background load (PLAN M8.11) lets the audio go first: before each piece (`GEN_PIECE` bytes, or
/// a decoded Vorbis packet) it waits until the font player's ring is nearly full, for at most 10 ms, or 100 ms while
/// the ring is under half full (a 4 KB read holds core 0 for ~8 ms, while the player renders 8 blocks, 5 ms of audio,
/// per turn: without this the ring ran dry; waiting always for a full ring made an SF3 track take minutes, as the
/// player at 80–100 % of core 0 seldom fills it). Returns at once while nothing plays (the first track).
pub(crate) async fn ring_first() {
    let target = SF_GEN_RING.load(Ordering::Relaxed);
    for i in 0..200 {
        let ahead = BIG_HEAD
            .load(Ordering::Acquire)
            .wrapping_sub(BIG_TAIL.load(Ordering::Acquire));
        if !SF_GEN.load(Ordering::Relaxed)
            || !PCM_ON.load(Ordering::Relaxed)
            || ahead + 8 >= target
            || (i >= 20 && 2 * ahead >= target)
        {
            return;
        }
        Timer::after_micros(500).await;
    }
}

/// A generated track's samples are read this much at a time (a MIDI file's, before it plays, 4 KB).
#[cfg(feature = "storage-sd")]
const GEN_PIECE: usize = 1024;

#[cfg(feature = "storage-sd")]
/// The SD task: the samples a planned subset `s` keeps, read from the font (`src`) into its image (`area`): each in
/// 4 KB pieces with a turn for the other tasks between, halved ones through `Halver` (`tmp` holds a piece), SF3 ones
/// decoded (`sf3_room`). For a generated track (`track`: `Some((show progress, the playing track's image))`), samples
/// that image holds are copied from it, and it stops early once `GEN_ABORT` is set. Returns the Ogg Vorbis bytes
/// decoded, the decoder's heap peak and the bytes copied from the other image, or what went wrong.
async fn copy_samples(
    src: &mut CardSource<'_, '_>,
    s: &synth_core::sf2::subset::Subset,
    area: &mut [u8],
    mark: &[u32],
    tmp: &mut [u8],
    sf3_room: &mut [u8],
    track: Option<(bool, &[u8])>,
) -> Result<(usize, usize, usize), &'static str> {
    use synth_core::sf2::subset::{Halver, PAD_FRAMES};
    let (mut ogg_bytes, mut arena_peak, mut reused) = (0usize, 0usize, 0usize);
    let stopped = || track.is_some() && GEN_ABORT.load(Ordering::Relaxed);
    let progress = track.is_some_and(|t| t.0);
    let other = track.map_or(&[][..], |t| t.1);
    // The first track loads while nothing plays: 4 KB pieces then too.
    let piece_len = if track.is_some_and(|t| !t.0) { GEN_PIECE } else { 4096 };
    let mut shown = embassy_time::Instant::now();
    for i in 0..s.samples() {
        let Some(c) = s.copy(area, mark, i) else {
            continue;
        };
        if stopped() {
            return Err("stopped");
        }
        if progress && shown.elapsed().as_millis() >= 2000 {
            shown = embassy_time::Instant::now();
            let pct = (c.to.saturating_sub(s.sample_range().start) * 100) / s.sample_bytes.max(1);
            let _ = write!(Out, "sf gen: loading the first track's samples: {pct} %\r\n");
            ui_screen::menu_error(format_args!("loading the first track's samples: {pct} %"));
        }
        if track.is_some() {
            ring_first().await;
        }
        // Already in the playing track's image (a generated track's drum kit, a program both use): copied from
        // there, not read or decoded again.
        if let Some(r) = s.reuse(area, other, i) {
            let n = r.len();
            for (k, piece) in other.get(r).unwrap_or(&[]).chunks(16 * 1024).enumerate() {
                let at = c.to + k * 16 * 1024;
                if let Some(d) = area.get_mut(at..at + piece.len()) {
                    d.copy_from_slice(piece);
                }
                ring_first().await;
            }
            if let Some(d) = area.get_mut(c.to + n..c.to + n + 2 * PAD_FRAMES as usize) {
                d.fill(0);
            }
            reused += n;
            continue;
        }
        if !src.at(c.from) {
            return Err("a seek failed");
        }
        if c.vorbis {
            let peak = Apart(decode_sf3(&mut *src, &c, area, &mut *sf3_room, track.is_some())).await?;
            ogg_bytes += c.len;
            arena_peak = arena_peak.max(peak);
        } else if c.halve {
            let mut h = Halver::new();
            let (mut o, end) = (c.to, c.to + c.len.div_ceil(4) * 2);
            let mut put = |y: i16, o: &mut usize| {
                if *o + 2 <= end
                    && let Some(d) = area.get_mut(*o..*o + 2)
                {
                    d.copy_from_slice(&y.to_le_bytes());
                }
                *o += 2;
            };
            let mut left = c.len;
            while left > 0 {
                let n = left.min(tmp.len()).min(piece_len);
                let piece = tmp.get_mut(..n).unwrap_or(&mut []);
                if !src.fill(piece) {
                    let _ = write!(
                        Out,
                        "sf: sample {i}: a read at {} of {} bytes failed\r\n",
                        c.from, c.len
                    );
                    return Err("a read failed");
                }
                for &b in piece.as_chunks::<2>().0 {
                    if let Some(y) = h.push(i16::from_le_bytes(b)) {
                        put(y, &mut o);
                    }
                }
                left -= n;
                if track.is_some() {
                    ring_first().await;
                } else {
                    embassy_futures::yield_now().await;
                }
            }
            for _ in 0..Halver::DELAY {
                if let Some(y) = h.push(0) {
                    put(y, &mut o);
                }
            }
            let pad = c.to + c.len.div_ceil(4) * 2;
            // Its padding: zero frames (the rest of the image isn't cleared).
            if let Some(d) = area.get_mut(pad..pad + 2 * PAD_FRAMES as usize) {
                d.fill(0);
            }
        } else {
            for piece in area
                .get_mut(c.to..c.to + c.len)
                .unwrap_or(&mut [])
                .chunks_mut(piece_len)
            {
                if !src.fill(piece) {
                    let _ = write!(
                        Out,
                        "sf: sample {i}: a read at {} of {} bytes failed\r\n",
                        c.from, c.len
                    );
                    return Err("a read failed");
                }
                embassy_futures::yield_now().await;
            }
            if let Some(d) = area.get_mut(c.to + c.len..c.to + c.len + 2 * PAD_FRAMES as usize) {
                d.fill(0);
            }
        }
    }
    Ok((ogg_bytes, arena_peak, reused))
}

#[cfg(feature = "storage-sd")]
/// The SD task: one SF3 sample (PLAN M8.10): its Ogg Vorbis stream read from where the font file is (`c.len` bytes,
/// at the start of `room`, 4 KB at a time), then decoded into the image (`area`) as `c` says, with the rest of
/// `room` as the decoder's heap (`ARENA`, given back after) and a turn for the other tasks between pieces. The
/// heap's peak, or what went wrong.
async fn decode_sf3(
    src: &mut CardSource<'_, '_>,
    c: &synth_core::sf2::subset::SampleCopy,
    area: &mut [u8],
    room: &mut [u8],
    track: bool,
) -> Result<usize, &'static str> {
    use synth_core::sf2::subset::SampleWriter;
    let heap_at = c.len.next_multiple_of(8);
    if heap_at + SF3_HEAP_MIN > room.len() {
        return Err("too long a stream for the room set aside for decoding");
    }
    let (ogg, heap) = room.split_at_mut(heap_at);
    let ogg = ogg.get_mut(..c.len).unwrap_or(&mut []);
    for piece in ogg.chunks_mut(if track { GEN_PIECE } else { 4096 }) {
        if !src.fill(piece) {
            return Err("a read failed");
        }
        if track {
            ring_first().await;
        } else {
            embassy_futures::yield_now().await;
        }
    }
    let mut w = SampleWriter::new(c, area).map_err(|_| "no room in the image")?;
    let budget = heap.len() - SF3_HEAP_SPARE;
    // SAFETY: `heap` is PSRAM nothing else uses while this runs (the top of the loading area, apart from `ogg` and
    // the image); the decoder's blocks live in it only until `ARENA.clear()` below, after the decoder is dropped.
    // Only this task (core 0) allocates.
    ARENA.set(unsafe { core::slice::from_raw_parts_mut(heap.as_mut_ptr(), heap.len()) });
    // The output buffer and the decoder (a few KB) in the heap too, so that the task's future (static SRAM) does
    // not hold them across the awaits.
    let mut buf = alloc::vec![0i16; 512];
    let opened = rustb_vorbis::Vorbis::open_with_max_setup_bytes(ogg, rustb_vorbis::Pi::default(), budget)
        .map(alloc::boxed::Box::new);
    let result = match opened {
        Ok(mut v) => {
            let mut stopped = false;
            loop {
                let n = v.get_samples_short(&mut [&mut buf[..]]);
                if n == 0 {
                    break;
                }
                w.push(area, buf.get(..n).unwrap_or(&[]));
                if track {
                    ring_first().await;
                } else {
                    embassy_futures::yield_now().await;
                }
                // A generated track's load that is no longer wanted (PLAN M8.11).
                if GEN_ABORT.load(Ordering::Relaxed) {
                    stopped = true;
                    break;
                }
            }
            if stopped {
                Err("stopped")
            } else {
                w.finish(area);
                Ok(ARENA.peak())
            }
        }
        Err(_) => Err("not an Ogg Vorbis stream this decoder reads (or its headers need more heap)"),
    };
    drop(buf);
    ARENA.clear();
    result
}

#[cfg(feature = "storage-sd")]
/// The SD task: reads a SoundFont from the card into the start of the PSRAM (PLAN M8.9), 4 KB at a time with a
/// turn for the other tasks between, the fast way (the multi-block reads, PLAN M8.8) when the file is on a FAT32
/// volume, checks it parses and sets `SF_LEN`. A font bigger than the room below the players' regions
/// (`LOAD_MAX`, less room for a MIDI file) is refused before it is read (M8.10 loads big ones by what a song
/// needs). Returns whether the font turned out to be an SF3 (Ogg Vorbis samples: not loaded, it goes the big
/// fonts' way).
pub(crate) async fn load_font(
    bus: &pico2plus_synth_firmware::drivers::sd::Bus,
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    name: &str,
) -> bool {
    use pico2plus_synth_firmware::drivers::sd;
    const MIDI_ROOM: usize = SF_MIDI_ROOM;
    // The fast way (FAT32) when possible, else the old one.
    let buf = msc_blocks();
    let mut ff: Option<sd::FastFile> = None;
    let mut file: Option<sd::OpenFile> = None;
    match sd::FastFile::open(bus, vm, name, buf) {
        Ok(f) => ff = Some(f),
        Err(_) => match sd::OpenFile::open(bus, vm, name) {
            Ok(f) => file = Some(f),
            Err(e) => {
                let _ = write!(Out, "sf: {name}: {e:?}\r\n");
                return false;
            }
        },
    }
    let size = match (&ff, file.as_ref()) {
        (Some(f), _) => f.len(),
        (None, Some(f)) => f.len,
        _ => 0,
    } as usize;
    if sf_midi_at(size) + MIDI_ROOM > LOAD_MAX {
        let _ = write!(
            Out,
            "sf: {name}: {} KB, more than fits in the PSRAM ({} KB; big fonts are PLAN M8.10)\r\n",
            size / 1024,
            (LOAD_MAX - MIDI_ROOM) / 1024
        );
        if let Some(f) = ff {
            f.close(vm);
        }
        if let Some(f) = file {
            f.close(vm);
        }
        return false;
    }
    let _ = write!(Out, "sf: loading {name} ({} KB) into the PSRAM ...\r\n", size / 1024);
    let t0 = embassy_time::Instant::now();
    // SAFETY: the PSRAM was found, no file is playing (stopped by the caller) and SF_LEN is 0, so nothing reads
    // this region; it is below LOAD_MAX (checked above).
    let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
    let mut len = 0usize;
    let result = loop {
        let Some(buf) = mem.get_mut(len..(len + 4096).min(size)) else {
            break Ok(());
        };
        if buf.is_empty() {
            break Ok(());
        }
        let n = match (&mut ff, file.as_ref()) {
            (Some(f), _) => {
                // `read_at` fills all of `want` (the file is not over yet: `len < size`).
                let want = (buf.len() as u32).min(f.len() - len as u32) as usize;
                f.read_at(vm, len as u32, buf.get_mut(..want).unwrap_or(&mut []))
                    .map(|()| want)
                    .map_err(|_| sd::SdError::Read)
            }
            (None, Some(f)) => f.read(vm, buf),
            _ => Err(sd::SdError::Read),
        };
        match n {
            Ok(0) => break Ok(()),
            Ok(n) => len += n,
            Err(e) => break Err(e),
        }
        embassy_futures::yield_now().await;
    };
    if let Some(f) = ff {
        f.close(vm);
    }
    if let Some(f) = file {
        f.close(vm);
    }
    let ms = t0.elapsed().as_millis().max(1);
    if let Err(e) = result {
        let _ = write!(Out, "sf: {name}: {e:?} after {len} bytes\r\n");
        return false;
    }
    if len < size {
        let _ = write!(Out, "sf: {name}: only {len} of {size} bytes read\r\n");
        return false;
    }
    match synth_core::sf2::Font::parse(mem.get(..len).unwrap_or(&[])) {
        Ok(font) if font.compressed() => {
            let _ = write!(
                Out,
                "sf: {name} has Ogg Vorbis samples (SF3): they are decoded as MIDI files need them\r\n"
            );
            return true;
        }
        Ok(font) => {
            SF_LEN.store(len as u32, Ordering::Release);
            let _ = write!(
                Out,
                "sf: loaded {name}: {} presets, {} KB of samples, {} ms ({} KB/s); MIDI files play through it \
                 (`sf off`: the factory patches)\r\n",
                font.presets(),
                font.samples().len() / 1024,
                ms,
                len as u64 / ms
            );
        }
        Err(e) => {
            let _ = write!(Out, "sf: {name} is not a SoundFont ({e:?})\r\n");
        }
    }
    false
}

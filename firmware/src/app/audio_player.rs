// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The music files `synth_core::audio` decodes (WAV, AIFF, FLAC, AAC, Apple Lossless; REQ ENG-12): played in the SD task as an Ogg Vorbis
//! file is (`player::play_ogg`), streamed from the card, from the PSRAM (a file out of an archive) or from the network
//! (`netaudio::play_net`, which fills the window itself).

use core::fmt::Write as _;
#[cfg(feature = "storage-sd")]
use core::sync::atomic::Ordering;

#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::overlay::Member;
use pico2plus_synth_firmware::overlay::call as ovl;
use synth_core::audio::{AudioDecoder, Space};
use synth_core::ogg::{OggPlayer, PushDecoder};

use crate::console::Out;
use crate::layout::LOAD_MAX;
use crate::ui_screen;

/// The window a file plays through, and after it the decoders' space: at the top of the loading area, where the Ogg
/// Vorbis player's are (a SoundFont reaching into them is unloaded first, [`make_room`]).
pub(crate) const AUDIO_AT: usize = (LOAD_MAX - 0x10_0000) & !0xFFFF;
pub(crate) const WINDOW_LEN: usize = 0x4_0000;
const SPACE_AT: usize = AUDIO_AT + WINDOW_LEN;

const _: () = assert!(SPACE_AT + core::mem::size_of::<Space>() <= LOAD_MAX && core::mem::align_of::<Space>() <= 4096);
// Below the Wi-Fi driver's buffers on a board with them.
#[cfg(feature = "net-cyw43")]
const _: () = assert!(SPACE_AT + core::mem::size_of::<Space>() <= crate::layout::WIFI_BUF_AT);

/// Blocks in the PSRAM ring before a file from the card is heard: 256 ms. A FLAC block (4096 samples, or more) is
/// decoded in one go.
#[cfg(feature = "storage-sd")]
const START: u32 = 384;

/// Unloads a SoundFont that reaches into the window (the generator may be playing through it: stopped first).
pub(crate) async fn make_room() {
    use crate::sf2_player::SF_LEN;
    use core::sync::atomic::Ordering;
    if SF_LEN.load(Ordering::Acquire) as usize > AUDIO_AT {
        crate::generator::stop_generator().await;
        SF_LEN.store(0, Ordering::Release);
        let _ = write!(Out, "sf: the SoundFont is unloaded (this file needs its room)\r\n");
    }
}

/// The window, and the decoders' space, zeroed.
///
/// # Safety
/// The PSRAM is up; every other file player has stopped, no SoundFont reaches in ([`make_room`]), and nothing is
/// loaded and no Ogg Vorbis file played while the two are in use: both are the SD task's work, so it holds for a
/// caller in that task.
pub(crate) unsafe fn room() -> (&'static mut [u8], &'static mut Space) {
    let base = pico2plus_synth_firmware::psram::BASE;
    // SAFETY: the two regions are inside the loading area, apart and aligned (the consts above), and the caller's
    // alone (its promise). All zeros is a valid `Space` (numbers only).
    unsafe {
        let space = (base + SPACE_AT) as *mut Space;
        core::ptr::write_bytes(space, 0, 1);
        (
            core::slice::from_raw_parts_mut((base + AUDIO_AT) as *mut u8, WINDOW_LEN),
            &mut *space,
        )
    }
}

/// Opens the decoder for the file that starts `head`, and says what it is: the title goes to the screen. The caller
/// holds the overlay's `Member::Aac` for as long as it decodes.
/// `None`: it can't be played, and the user has been told why.
pub(crate) fn open<'a>(head: &[u8], space: &'a mut Space, name: &str) -> Option<(AudioDecoder<'a>, usize)> {
    let (dec, start) = match AudioDecoder::open_with(head, space, ovl::AAC) {
        Ok(d) => d,
        Err(why) => {
            let _ = write!(Out, "audio: {name}: {why}\r\n");
            ui_screen::menu_error(format_args!("{name}: {why}"));
            return None;
        }
    };
    let text = |key| synth_core::audio::comment(head, key).and_then(|v| core::str::from_utf8(v).ok());
    let title = text("TITLE").filter(|t| !t.is_empty());
    let _ = write!(
        Out,
        "audio: playing \"{}\" by {} ({}, {} Hz, {} channel(s), {} bits)\r\n",
        title.unwrap_or(name),
        text("ARTIST").unwrap_or("?"),
        dec.format(),
        dec.rate(),
        dec.channels(),
        dec.bits()
    );
    if let Some(t) = title.filter(|t| !t.contains('/')) {
        ui_screen::set_file_name(t);
    }
    Some((dec, start))
}

/// The most of a file to keep in the window: 64 KB of AAC (2 s or more), all it holds of the formats with several times
/// as many bytes a second.
pub(crate) fn ahead(dec: &AudioDecoder<'_>) -> usize {
    if dec.is_small() { 64 * 1024 } else { usize::MAX }
}

/// The closing console line.
pub(crate) fn report(player: &OggPlayer<'_, AudioDecoder<'_>>) {
    let _ = write!(
        Out,
        "audio: {} blocks, {} damaged, window ran low {} times\r\n",
        player.frames,
        player.decoder().damaged(),
        player.starved
    );
}

/// Bytes read from the card at once.
#[cfg(feature = "storage-sd")]
const READ: usize = 8 * 1024;

/// Fills the window from where the file is: the bytes read, and whether that was the rest of it.
#[cfg(feature = "storage-sd")]
fn read_window(
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    file: &pico2plus_synth_firmware::drivers::sd::OpenFile,
    window: &mut [u8],
) -> (usize, bool) {
    let mut filled = 0;
    while filled < window.len() {
        let to = window.len().min(filled + READ);
        let n = file
            .read(vm, window.get_mut(filled..to).unwrap_or(&mut []))
            .unwrap_or(0);
        if n == 0 {
            return (filled, true);
        }
        filled += n;
    }
    (filled, false)
}

/// Core 0 (the SD task): plays a file once through, from the card through the window (8 KB reads) or, extracted from
/// an archive, from the PSRAM.
#[cfg(feature = "storage-sd")]
pub(crate) async fn play_audio(
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    from: crate::player::OggFrom<'_>,
    name: &str,
) {
    use crate::player::{MIDI_PLAYING, MP3_STREAMING, OGG_AT, OggFrom};
    // An archive's file is at most `OGG_AT` long (`play_from_archive`), so it is below the window too.
    const _: () = assert!(OGG_AT <= AUDIO_AT);
    if let OggFrom::Card(_) = from {
        make_room().await;
    }
    let Some(_overlay) = crate::player::claim_overlay(Member::Aac).await else {
        return;
    };
    // SAFETY: the caller checked PSRAM_ID and stopped the other players (`stop_files`); this is the SD task.
    let (window, space) = unsafe { room() };
    let (window, card) = match from {
        OggFrom::Card(f) => (window, Some(f)),
        // SAFETY: the file's bytes, below the window (above), which only this function uses until it returns.
        OggFrom::Psram(len) => (
            unsafe {
                core::slice::from_raw_parts_mut(pico2plus_synth_firmware::psram::BASE as *mut u8, len.min(AUDIO_AT))
            },
            None,
        ),
    };
    let (mut filled, mut eof) = (window.len(), true);
    if let Some(file) = card {
        (filled, eof) = read_window(vm, file, window);
    }
    // An MP4 file's index may be at its end: there first, then back to the start.
    let mut index = None;
    if let Some(file) = card
        && let Some((at, _)) = synth_core::codec::mp4::locate(window.get(..filled).unwrap_or(&[]))
        && at >= filled as u64
        && let Ok(at) = u32::try_from(at)
        && file.seek(vm, at).is_ok()
    {
        index = Some(read_window(vm, file, window).0);
    }
    let Some((dec, start)) = open(window.get(..index.unwrap_or(filled)).unwrap_or(&[]), space, name) else {
        return;
    };
    if let Some(file) = card
        && index.is_some()
    {
        if file.seek(vm, 0).is_err() {
            return;
        }
        (filled, eof) = read_window(vm, file, window);
    }
    let most = ahead(&dec);
    let mut player = OggPlayer::new(window, start, filled, eof, dec).ahead(most);
    MIDI_PLAYING.store(true, Ordering::Release);
    crate::generator::stop_generator().await;
    MP3_STREAMING.store(card.is_some(), Ordering::Relaxed);
    let pcm = crate::pcm::feed_pcm_from(false, START, |l, r| {
        if let Some(file) = card
            && player.space() >= READ
        {
            player.fill(|dst| {
                let n = dst.len().min(READ);
                file.read(vm, dst.get_mut(..n).unwrap_or(&mut [])).unwrap_or(0)
            });
        }
        player.render(l, r, synth_core::audio::PLAY_GAIN);
        !player.ended()
    })
    .await;
    MP3_STREAMING.store(false, Ordering::Relaxed);
    MIDI_PLAYING.store(false, Ordering::Release);
    report(&player);
    crate::pcm::report_pcm("audio", pcm);
}

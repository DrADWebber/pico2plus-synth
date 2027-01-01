// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file players on core 0 (PLAN M8.2, M8.4, M8.6, M8.7, M8.27): MIDI files, the trackers, MP3 and Ogg Vorbis, and
//! the play commands.

use core::fmt::Write as _;
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::big_stack::on_big_stack;
use pico2plus_synth_firmware::overlay;
use pico2plus_synth_firmware::overlay::Member;
#[cfg(feature = "storage-sd")]
use pico2plus_synth_firmware::overlay::call as ovl;
use synth_core::BLOCK;
use synth_core::event::EventKind;
use synth_core::midi::parser::MidiMessage;

use crate::console::Out;
#[cfg(feature = "storage-sd")]
use crate::drums;
#[cfg(feature = "storage-sd")]
use crate::layout::LOAD_MAX;
#[cfg(feature = "storage-sd")]
use crate::layout::MP3_DEC_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::MP3_PCM_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::PLAYER_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::PLAYER_LEN;
#[cfg(feature = "storage-sd")]
use crate::layout::STREAM_AT;
#[cfg(feature = "storage-sd")]
use crate::layout::STREAM_LEN;
use crate::pcm::BIG_BLOCKS;
#[cfg(feature = "storage-sd")]
use crate::pcm::feed_pcm;
#[cfg(feature = "storage-sd")]
use crate::pcm::feed_pcm_from;
#[cfg(feature = "storage-sd")]
use crate::pcm::report_pcm;
use crate::sd::Apart;
#[cfg(feature = "storage-sd")]
use crate::sf2_player::ARENA;
use crate::sf2_player::{SF_LEN, play_gen_sf2, play_sf2, play_sf2_live};
#[cfg(feature = "storage-sd")]
use crate::sid_player::play_sid;
use crate::sid_player::{SID_MIDI, play_gen_sid, play_sid_live, play_sid_midi};
use crate::{audio::STATS, generator::stop_generator, library::load_patch, library::send, ui_screen};

/// A MIDI file built in for trying the player without a card: `synth-host gen "g1 st=electro s=1" --midi
/// firmware/assets/demo.mid` (made by synth-host, not by hand).
static DEMO_MID: &[u8] = include_bytes!("../../assets/demo.mid");

/// Console → the MIDI file player (PLAN M8.2).
pub(crate) enum PlayCmd {
    Demo,
    /// The MIDI file loaded into the PSRAM: at this offset (0, or after a SoundFont), this many bytes.
    #[cfg(feature = "storage-sd")]
    Psram {
        at: usize,
        len: usize,
    },
    /// The same for a ProTracker module (PLAN M8.4) and a C64 SID tune (M8.6).
    #[cfg(feature = "storage-sd")]
    ModPsram(usize),
    #[cfg(feature = "storage-sd")]
    SidPsram(usize),
    /// Play USB MIDI in through the SoundFont (PLAN M8.9) until stopped.
    SfLive,
    /// Play the generator's patterns through the SoundFont (PLAN M8.11) until it stops.
    SfGen,
    /// The same through the SID (PLAN M9.3), and USB MIDI in on the SID.
    SidGen,
    SidLive,
    /// The drum machine (PLAN M8.30): the loaded kit played by the bank's patterns until stopped.
    #[cfg(feature = "storage-sd")]
    Drums,
    /// The generator's drums on the kit (PLAN M8.33, SPEC §16.12) while it plays on the synth engines.
    #[cfg(feature = "storage-sd")]
    GenKit,
    Stop,
}

pub(crate) static PLAY_CMD: Signal<ThreadModeRawMutex, PlayCmd> = Signal::new();

/// Stop the file playing through `feed_pcm` (console `stop`, `gen`, another `play`): the MP3 stream runs in the SD
/// task, which doesn't take `PLAY_CMD`. Cleared when a file starts.
pub(crate) static STOP_FILE: AtomicBool = AtomicBool::new(false);

/// The menu is open and wants the file playing held (*Pause for menu*, SPEC §14.6): the players that feed the PCM
/// ring through `feed_pcm` stop rendering (the ring runs dry to silence) and carry on where they stopped once it is
/// clear. The generator and the live players are never held. `PAUSE_HELD`: a player is holding now.
pub(crate) static PLAYER_PAUSED: AtomicBool = AtomicBool::new(false);

pub(crate) static PAUSE_HELD: AtomicBool = AtomicBool::new(false);

/// An MP3 streams from the card: the SD task is in `play_mp3` and takes no other command until it ends.
pub(crate) static MP3_STREAMING: AtomicBool = AtomicBool::new(false);

/// Stops whatever file is playing (and waits until it has).
pub(crate) async fn stop_files() {
    STOP_FILE.store(true, Ordering::Relaxed);
    PLAY_CMD.signal(PlayCmd::Stop);
    while MIDI_PLAYING.load(Ordering::Acquire) {
        Timer::after_millis(2).await;
    }
}

/// A file is playing (MIDI, MOD, SID or MP3) and its data is in use (the SD task waits for it to stop before loading another
/// file into the PSRAM).
pub(crate) static MIDI_PLAYING: AtomicBool = AtomicBool::new(false);

/// Claims the code overlay for a player (PLAN M8.22, `overlay::claim`), copying its member in: waits up to 2 s for
/// the previous player to let go (it has been told to stop). `None` (and a message) if it doesn't.
pub(crate) async fn claim_overlay(m: Member) -> Option<overlay::Claim> {
    for _ in 0..1000 {
        match overlay::claim(m) {
            Ok(c) => return Some(c),
            Err(overlay::Refused::NotThread | overlay::Refused::Layout) => break,
            Err(_) => Timer::after_millis(2).await,
        }
    }
    let _ = write!(
        Out,
        "overlay: can't load {m:?} ({:?} is still in use)\r\n",
        overlay::loaded()
    );
    None
}

/// A channel message as its MIDI bytes (status, data 1, data 2) for the SoundFont synth; `None` for the rest.
pub(crate) fn midi_bytes(m: &MidiMessage) -> Option<(u8, u8, u8)> {
    Some(match *m {
        MidiMessage::NoteOff {
            channel,
            note,
            velocity,
        } => (0x80 | channel, note, velocity),
        MidiMessage::NoteOn {
            channel,
            note,
            velocity,
        } => (0x90 | channel, note, velocity),
        MidiMessage::PolyAftertouch { channel, note, value } => (0xA0 | channel, note, value),
        MidiMessage::ControlChange {
            channel,
            controller,
            value,
        } => (0xB0 | channel, controller, value),
        MidiMessage::ProgramChange { channel, program } => (0xC0 | channel, program, 0),
        MidiMessage::ChannelAftertouch { channel, value } => (0xD0 | channel, value, 0),
        MidiMessage::PitchBend { channel, value } => {
            let v = (i32::from(value) + 8192).clamp(0, 16_383) as u16;
            (0xE0 | channel, (v & 0x7F) as u8, (v >> 7) as u8)
        }
        _ => return None,
    })
}

/// Core 0: plays a Standard MIDI File through the synth (PLAN M8.2): the reader, tempo map and General MIDI mapping
/// of `synth_core::midi::smf`; events go into the event queue as their block comes (block accuracy, 0.67 ms). Stops
/// a generated session first.
#[embassy_executor::task]
pub(crate) async fn midi_file_task() {
    loop {
        let data: &'static [u8] = match PLAY_CMD.wait().await {
            PlayCmd::Demo => DEMO_MID,
            #[cfg(feature = "storage-sd")]
            // SAFETY: the SD task wrote `len` bytes there and leaves the PSRAM alone while MIDI_PLAYING is set.
            PlayCmd::Psram { at, len } => unsafe { pico2plus_synth_firmware::psram::bytes() }
                .get(at..at + len)
                .unwrap_or(&[]),
            #[cfg(feature = "storage-sd")]
            PlayCmd::ModPsram(len) => {
                // SAFETY: as for `Psram` (writable: an XM's samples are decoded in place, an IT's after the file).
                let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
                if synth_core::it::It::knows(mem) {
                    Apart(play_it(mem, len)).await;
                    continue;
                }
                let data = mem.get_mut(..len).unwrap_or(&mut []);
                if data.starts_with(b"Extended Module: ") {
                    Apart(play_xm(data)).await;
                } else {
                    Apart(play_mod(data)).await;
                }
                continue;
            }
            #[cfg(feature = "storage-sd")]
            PlayCmd::SidPsram(len) => {
                Apart(play_sid(len)).await;
                continue;
            }
            PlayCmd::SfLive => {
                Apart(play_sf2_live()).await;
                continue;
            }
            PlayCmd::SfGen => {
                Apart(play_gen_sf2()).await;
                continue;
            }
            PlayCmd::SidGen => {
                Apart(play_gen_sid()).await;
                continue;
            }
            PlayCmd::SidLive => {
                Apart(play_sid_live()).await;
                continue;
            }
            #[cfg(feature = "storage-sd")]
            PlayCmd::Drums => {
                Apart(drums::play()).await;
                continue;
            }
            #[cfg(feature = "storage-sd")]
            PlayCmd::GenKit => {
                Apart(drums::gen_kit_play()).await;
                continue;
            }
            PlayCmd::Stop => continue,
        };
        if SID_MIDI.load(Ordering::Relaxed) {
            Apart(play_sid_midi(data)).await;
            continue;
        }
        if SF_LEN.load(Ordering::Acquire) > 0 {
            Apart(play_sf2(data)).await;
            continue;
        }
        Apart(play_smf(data)).await;
    }
}

/// Core 0: a MIDI file through the synth's engines (the General MIDI mapping of `synth_core::midi::smf`), as
/// `midi_file_task` describes; polled apart from the task ([`Apart`]), like the other players.
async fn play_smf(data: &'static [u8]) {
    use synth_core::midi::smf::{GmMap, Mapped, Smf, SmfPlayer};
    let smf = match Smf::parse(data) {
        Ok(smf) => smf,
        Err(e) => {
            let _ = write!(Out, "midi: not a playable MIDI file ({e:?})\r\n");
            ui_screen::menu_error(format_args!("not a playable MIDI file ({e:?})"));
            return;
        }
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let _ = write!(
        Out,
        "midi: playing ({} tracks, {} ticks per quarter)\r\n",
        smf.tracks(),
        smf.division
    );
    // SAFETY: only this task touches it; spawned only with the PSRAM up (plain data: see GEN_COMPOSER).
    let player = unsafe { (*addr_of_mut!(SMF_PLAYER)).write(SmfPlayer::new(smf)) };
    let mut map = GmMap::new();
    for (part, index) in GmMap::start_patches() {
        load_patch(part, index).await;
    }
    let start = u64::from(STATS.blocks.load(Ordering::Relaxed)) * BLOCK as u64;
    let mut stopped = false;
    STOP_FILE.store(false, Ordering::Relaxed);
    while !player.finished() {
        if STOP_FILE.swap(false, Ordering::Relaxed) {
            stopped = true;
            break;
        }
        if let Some(cmd) = PLAY_CMD.try_take() {
            // Stop, or another file: stop this one (a new one is signalled again by its sender).
            stopped = true;
            if let PlayCmd::Demo = cmd {
                PLAY_CMD.signal(PlayCmd::Demo);
            }
            break;
        }
        let now = u64::from(STATS.blocks.load(Ordering::Relaxed)) * BLOCK as u64 - start;
        // Due events (up to a block ahead: they land in the next block core 1 renders), one at a time.
        while let Some((_, status, d1, d2)) = player.next_due(now + BLOCK as u64) {
            match map.map(status, d1, d2) {
                Some(Mapped::Event(kind)) => send(kind),
                Some(Mapped::Patch { part, index }) => load_patch(part, index).await,
                None => {}
            }
        }
        Timer::after_micros(500).await;
    }
    if stopped {
        send(EventKind::Panic);
    }
    MIDI_PLAYING.store(false, Ordering::Release);
    let _ = write!(Out, "midi: {}\r\n", if stopped { "stopped" } else { "finished" });
}

/// Core 0: plays a ProTracker module (PLAN M8.4) once through: `synth_core::tracker` renders it here, from the
/// PSRAM, into `PCM`, which core 1 adds to its output. Stops a generated session first; a `PLAY_CMD` stops it.
#[cfg(feature = "storage-sd")]
async fn play_mod(data: &'static [u8]) {
    if let Ok(m) = synth_core::s3m::S3m::parse(data) {
        Apart(play_s3m(m)).await;
        return;
    }
    let Some(_overlay) = claim_overlay(Member::Mod).await else {
        return;
    };
    // The module and its player are made in a function of their own (PLAN M8.26: their temporaries, ~2 KB, were in
    // this poll's frame under every block's render).
    let mut player = None;
    let Some((channels, song_len)) = new_mod_player(data, &mut player) else {
        return;
    };
    let Some(player) = player.as_mut() else {
        return;
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let title = data.get(..20).unwrap_or(&[]);
    let title = title.split(|&b| b == 0).next().unwrap_or(&[]);
    let _ = write!(
        Out,
        "mod: playing \"{}\" ({} channels, {} positions)\r\n",
        core::str::from_utf8(title).unwrap_or("?").trim(),
        channels,
        song_len
    );
    let report = feed_pcm(true, |l, r| {
        ovl::mod_render(player, l, r);
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("mod", report);
}

/// `play_mod`'s player: the module parsed (or why not, printed) and its player put into `slot`; the module's
/// channels and song length.
#[inline(never)]
#[cfg(feature = "storage-sd")]
fn new_mod_player(data: &'static [u8], slot: &mut Option<synth_core::tracker::ModPlayer<'static>>) -> Option<(u8, u8)> {
    use synth_core::tracker::{ModPlayer, Module};
    match Module::parse(data) {
        Ok(m) => {
            let info = (m.channels, m.song_len);
            *slot = Some(ModPlayer::new(m));
            Some(info)
        }
        Err(e) => {
            let _ = write!(Out, "mod: not a playable module ({e:?})\r\n");
            None
        }
    }
}

/// Core 0: plays a Scream Tracker 3 module (PLAN M8.5) once through, as `play_mod`. Its player (32 channels:
/// ~2.6 KB) lives in the PSRAM: in the task's future it would come out of core 0's stack.
#[cfg(feature = "storage-sd")]
async fn play_s3m(m: synth_core::s3m::S3m<'static>) {
    let Some(_overlay) = claim_overlay(Member::S3m).await else {
        return;
    };
    use synth_core::s3m::{MAX_CHANNELS, S3mChannel, S3mPlayer};
    // The channels (~2.6 KB) at the area's start, the player after them: neither is built on core 0's stack (the
    // channels are written one at a time; a whole player by value overflowed it, PLAN M8.5).
    const PLAYER: usize = 0x3000;
    const _: () = assert!(MAX_CHANNELS * core::mem::size_of::<S3mChannel>() <= PLAYER);
    const _: () = assert!(PLAYER + core::mem::size_of::<S3mPlayer<'static>>() <= PLAYER_LEN);
    const _: () =
        assert!(core::mem::align_of::<S3mChannel>() <= 16 && core::mem::align_of::<S3mPlayer<'static>>() <= 16);
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let _ = write!(
        Out,
        "s3m: playing \"{}\" ({} channels, {} orders)\r\n",
        core::str::from_utf8(m.title).unwrap_or("?").trim(),
        m.channels(),
        m.song_len()
    );
    // SAFETY: the player region is above LOAD_MAX and below the text area, aligned (16 KB) and big enough (the assert
    // above); only this function uses it, while MIDI_PLAYING keeps the SD task from loading another file. `write`
    // doesn't drop what was there (an earlier player: plain data borrowing the PSRAM, no Drop).
    let player = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE + PLAYER_AT;
        let ch = base as *mut S3mChannel;
        for i in 0..MAX_CHANNELS {
            ch.add(i).write(S3mChannel::default());
        }
        let p = (base + PLAYER) as *mut S3mPlayer<'static>;
        p.write(S3mPlayer::new(m, &mut *ch.cast::<[S3mChannel; MAX_CHANNELS]>()));
        &mut *p
    };
    let report = feed_pcm(true, |l, r| {
        ovl::s3m_render(player, l, r);
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("s3m", report);
}

/// Core 0: plays a FastTracker 2 module (PLAN M8.5) once through, as `play_mod`. Its index, 32 channels and the
/// player itself live in the PSRAM player area (several KB: they would come out of core 0's stack); its samples are
/// decoded in place in the loaded file.
#[cfg(feature = "storage-sd")]
async fn play_xm(data: &'static mut [u8]) {
    use synth_core::xm::{MAX_CHANNELS, Xm, XmChannel, XmIndex, XmPlayer};
    const INDEX: usize = 0;
    const CHANNELS: usize = 0x800;
    const PLAYER: usize = 0x3000;
    const _: () = assert!(core::mem::size_of::<XmIndex>() <= CHANNELS - INDEX);
    const _: () = assert!(MAX_CHANNELS * core::mem::size_of::<XmChannel>() <= PLAYER - CHANNELS);
    const _: () = assert!(PLAYER + core::mem::size_of::<XmPlayer<'static>>() <= PLAYER_LEN);
    const _: () = assert!(core::mem::align_of::<XmPlayer<'static>>() <= 16 && core::mem::align_of::<XmChannel>() <= 16);
    // SAFETY: the player area is above LOAD_MAX and below the text area, 16 KB aligned; its three parts are apart
    // and big enough (the asserts above), each written with a valid value before it is borrowed; only this function
    // uses the area, while MIDI_PLAYING keeps the SD task from loading another file. `write` doesn't drop what was
    // there (plain data, no Drop).
    let (index, channels, player_at) = unsafe {
        let base = pico2plus_synth_firmware::psram::BASE + PLAYER_AT;
        let index = (base + INDEX) as *mut XmIndex;
        index.write(XmIndex::new());
        let ch = (base + CHANNELS) as *mut XmChannel;
        for i in 0..MAX_CHANNELS {
            ch.add(i).write(XmChannel::default());
        }
        (
            &mut *index,
            core::slice::from_raw_parts_mut(ch, MAX_CHANNELS),
            (base + PLAYER) as *mut XmPlayer<'static>,
        )
    };
    let m = match Xm::parse(data, index) {
        Ok(m) => m,
        Err(e) => {
            let _ = write!(Out, "xm: not a playable module ({e:?})\r\n");
            return;
        }
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let _ = write!(
        Out,
        "xm: playing \"{}\" ({} channels, {} orders, {} instruments)\r\n",
        core::str::from_utf8(m.title).unwrap_or("?").trim(),
        m.channels,
        m.song_len,
        m.instruments
    );
    // SAFETY: as above.
    let player = unsafe {
        player_at.write(XmPlayer::new(m, channels));
        &mut *player_at
    };
    let report = feed_pcm(true, |l, r| {
        // XM's block (~9 KB of code) stays in flash: bigger than the overlay region (PLAN M8.22).
        player.render(l, r);
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    report_pcm("xm", report);
}

/// A new Impulse Tracker player's space, in flash: copied into the PSRAM (20 KB: never on core 0's stack).
#[cfg(feature = "storage-sd")]
static IT_STATE: synth_core::it::ItState = synth_core::it::ItState::new();

/// Core 0: plays an Impulse Tracker module once through, as `play_mod`: the file is `mem[..len]`, its compressed
/// samples are unpacked after it, up to the space for the player's state at `AUDIO_AT` (which a WAV's or Ogg Vorbis
/// file's player uses otherwise, never at the same time). Its code stays in flash, as XM's.
#[cfg(feature = "storage-sd")]
async fn play_it(mem: &'static mut [u8], len: usize) {
    use crate::audio_player::AUDIO_AT;
    use synth_core::it::{ItPlayer, ItState};
    const _: () = assert!(AUDIO_AT + core::mem::size_of::<ItState>() <= LOAD_MAX);
    const _: () = assert!(AUDIO_AT.is_multiple_of(core::mem::align_of::<ItState>()));
    let (mem, _) = mem.split_at_mut(AUDIO_AT);
    // SAFETY: the state's place is inside the loading area, aligned (the asserts) and after `mem`; only this function
    // uses it, while MIDI_PLAYING (and before it, this task's being busy) keeps the SD task from loading another
    // file. It is a bitwise copy of a new one, made before it is borrowed.
    let state = unsafe {
        let state = (pico2plus_synth_firmware::psram::BASE + AUDIO_AT) as *mut ItState;
        core::ptr::copy_nonoverlapping(&raw const IT_STATE, state, 1);
        &mut *state
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let mut player = match ItPlayer::new(mem, len, state) {
        Ok(p) => p,
        Err(e) => {
            MIDI_PLAYING.store(false, Ordering::Release);
            let _ = write!(Out, "it: not a playable module ({e:?})\r\n");
            ui_screen::menu_error(format_args!("not a playable module ({e:?})"));
            return;
        }
    };
    let _ = write!(
        Out,
        "it: playing \"{}\" ({} orders, {} instruments, {} samples)\r\n",
        core::str::from_utf8(player.m.title).unwrap_or("?").trim(),
        player.m.orders,
        player.m.instruments,
        player.m.sample_count
    );
    let report = feed_pcm(true, |l, r| {
        player.render(l, r);
        !player.ended()
    })
    .await;
    MIDI_PLAYING.store(false, Ordering::Release);
    let _ = write!(Out, "it: at most {} voices at once\r\n", player.peak_voices);
    report_pcm("it", report);
}

/// A new decoder, in flash: copied into the PSRAM for each file (built in place there would mean ~22 KB on core 0's
/// stack on the way).
pub(crate) static MP3_DECODER: synth_core::mp3::Decoder = synth_core::mp3::Decoder::new();

#[cfg(feature = "storage-sd")]
/// Core 0 (the SD task, which owns the card): streams an MP3 (PLAN M8.7) from the card once through. The file is
/// read into a 64 KB window in the PSRAM a few KB at a time as it plays (the card gives ~600 KB/s; a 320 kbps MP3
/// takes 40); `synth_core::mp3` decodes it, the decoder and its frame buffer in the PSRAM too, into `PCM` (as
/// `play_mod`). Any file size.
pub(crate) async fn play_mp3(
    vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>,
    file: &pico2plus_synth_firmware::drivers::sd::OpenFile,
) {
    let Some(_overlay) = claim_overlay(Member::Mp3).await else {
        return;
    };
    use synth_core::mp3::{Decoder, MAX_SAMPLES_PER_FRAME, Mp3Player};
    const _: () = assert!(core::mem::size_of::<Decoder>() <= MP3_PCM_AT - MP3_DEC_AT);
    const _: () = assert!(MP3_PCM_AT + 2 * MAX_SAMPLES_PER_FRAME <= pico2plus_synth_firmware::psram::BSS_AT);
    // Reads of at most this much at a time: ~13 ms of the card each, ahead of the PSRAM ring's 341 ms.
    const READ: usize = 8 * 1024;
    // SAFETY: the window, decoder and frame buffer regions are above LOAD_MAX and below the PSRAM ring, apart,
    // aligned (64 KB and 32 KB boundaries) and big enough (the asserts above); only this function uses them, and
    // the caller stopped every other file player (MIDI_PLAYING clear) first. The decoder is a bitwise copy of a new
    // one (plain data: arrays and integers, no Drop), and the frame buffer is zeroed before it is borrowed.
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
    // Past an ID3v2 tag (cover art can be bigger than the window), then the window full to start with (or the whole
    // file).
    let mut head = [0u8; 10];
    let got = file.read(vm, &mut head).unwrap_or(0);
    let tag = synth_core::mp3::id3_len(head.get(..got).unwrap_or(&[]));
    let _ = file.seek(vm, tag as u32);
    let mut filled = 0;
    let mut eof = false;
    while filled < window.len() && !eof {
        let to = window.len().min(filled + READ);
        let n = file
            .read(vm, window.get_mut(filled..to).unwrap_or(&mut []))
            .unwrap_or(0);
        filled += n;
        eof = n == 0;
    }
    let Some(mut player) = Mp3Player::streaming(window, filled, eof, dec, frame) else {
        let _ = write!(Out, "mp3: no MP3 frames in the file\r\n");
        ui_screen::menu_error(format_args!("no MP3 frames in the file"));
        return;
    };
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let _ = write!(
        Out,
        "mp3: playing ({} Hz, {} channel(s), {} kbps, {} KB)\r\n",
        player.rate,
        player.channels,
        player.bitrate,
        file.len / 1024
    );
    MP3_STREAMING.store(true, Ordering::Relaxed);
    let report = feed_pcm_from(false, MP3_START, |l, r| {
        if player.space() >= READ {
            player.fill(|dst| {
                let n = dst.len().min(READ);
                file.read(vm, dst.get_mut(..n).unwrap_or(&mut [])).unwrap_or(0)
            });
        }
        ovl::mp3_render(&mut player, l, r, synth_core::audio::PLAY_GAIN);
        !player.ended()
    })
    .await;
    MP3_STREAMING.store(false, Ordering::Relaxed);
    MIDI_PLAYING.store(false, Ordering::Release);
    let _ = write!(
        Out,
        "mp3: {} frames, {} skipped, window ran low {} times, {} KB moved in the window\r\n",
        player.frames,
        player.skipped,
        player.starved,
        player.moved / 1024
    );
    report_pcm("mp3", report);
}

/// An Ogg Vorbis file's room (PLAN M8.27), at the top of the loading area (a SoundFont reaching into it is unloaded
/// first): its stream window, which must hold all three headers at the start (cover art in the comments can take
/// 100 KB and more), then the decoder's heap (`ARENA`): the setup header's codebooks and the comments (at most
/// `OGG_HEAP_LEN - OGG_HEAP_SPARE`), then its state (per channel) and scratch.
#[cfg(feature = "storage-sd")]
const OGG_WINDOW_LEN: usize = 0x4_0000;
#[cfg(feature = "storage-sd")]
const OGG_HEAP_LEN: usize = 0xC_0000;
#[cfg(feature = "storage-sd")]
const OGG_HEAP_SPARE: usize = 192 * 1024;

#[cfg(feature = "storage-sd")]
pub(crate) const OGG_AT: usize = (LOAD_MAX - OGG_WINDOW_LEN - OGG_HEAP_LEN) & !0xFFFF;

/// Samples a second (rate times channels, at most 2) an Ogg Vorbis file can have and still leave core 0 room
/// (PLAN M8.27, measured: 32 kHz stereo 69 %, 44.1 kHz mono 43 %, 44.1 kHz stereo 89–92 % with late blocks; the
/// decoder is held up by the PSRAM, where its buffers and tables are). Above it the file plays with a warning.
#[cfg(feature = "storage-sd")]
const OGG_SAFE_RATE: usize = 64_000;
/// Blocks in the PSRAM ring before an Ogg Vorbis file is heard (`feed_pcm_from`): 256 ms.
#[cfg(feature = "storage-sd")]
const OGG_START: u32 = 384;
/// Blocks in the PSRAM ring before an MP3 from the card is heard (`feed_pcm_from`): 85 ms. A frame's decoding takes
/// ~22 blocks' time in one block, which a 16-block start couldn't cover (a late block at the start).
#[cfg(feature = "storage-sd")]
const MP3_START: u32 = 128;
/// [`MP3_START`] for a network stream: the whole ring (341 ms). For its first second the Wi-Fi task reads flat out
/// (the window and the ring fill to 80 KB from the 32 KB the player started with) and takes core 0 from the
/// decoder: with 16 blocks a 320 kbps stream had 37–65 late blocks, all between blocks 24 and 336; with 128 still 33;
/// with 384 none, but the ring fell to 3 blocks (board).
pub(crate) const NET_START: u32 = BIG_BLOCKS;

/// `rustb-vorbis`'s push decoder (in `ARENA`) as `synth_core::ogg`'s.
#[cfg(feature = "storage-sd")]
struct OggDec(alloc::boxed::Box<rustb_vorbis::VorbisPush>);

#[cfg(feature = "storage-sd")]
impl synth_core::ogg::PushDecoder for OggDec {
    fn decode(&mut self, data: &[u8]) -> (usize, usize) {
        let f = self.0.decode_frame(data);
        (f.bytes_used, f.samples)
    }
    fn frame(&self, channel: usize) -> &[f32] {
        self.0.frame(channel)
    }
    fn channels(&self) -> usize {
        self.0.info().channels
    }
    fn rate(&self) -> u32 {
        self.0.info().sample_rate
    }
}

#[cfg(feature = "storage-sd")]
/// Where an Ogg Vorbis file's bytes come from: the card (streamed), or the PSRAM (the first `len` bytes: a file
/// extracted from an archive).
pub(crate) enum OggFrom<'a> {
    Card(&'a pico2plus_synth_firmware::drivers::sd::OpenFile),
    Psram(usize),
}

#[cfg(feature = "storage-sd")]
/// Core 0 (the SD task): plays an Ogg Vorbis file (PLAN M8.27) once through, as `play_mp3`: streamed from the card
/// through a window at `OGG_AT` (8 KB reads), or from the PSRAM; `rustb-vorbis` decodes it (push API) with its heap
/// in the PSRAM (`ARENA`, given back after), `synth_core::ogg` resamples into `PCM`. The decoder's code stays in
/// flash (no overlay member: its packet decoder is one 21 KB function after inlining, more than the region holds, and
/// the time goes to the PSRAM data anyway: PLAN M8.27).
pub(crate) async fn play_ogg(vm: &pico2plus_synth_firmware::drivers::sd::Volumes<'_>, from: OggFrom<'_>, name: &str) {
    use synth_core::ogg::{OggPlayer, PushDecoder, comment};
    const _: () = assert!(OGG_AT + OGG_WINDOW_LEN + OGG_HEAP_LEN <= LOAD_MAX);
    const READ: usize = 8 * 1024;
    if let OggFrom::Card(_) = from
        && SF_LEN.load(Ordering::Acquire) as usize > OGG_AT
    {
        // The generator may be playing through it.
        stop_generator().await;
        SF_LEN.store(0, Ordering::Release);
        let _ = write!(
            Out,
            "sf: the SoundFont is unloaded (an Ogg Vorbis file needs its room)\r\n"
        );
    }
    // SAFETY: the PSRAM is up (the caller checked PSRAM_ID); the window and heap are inside the loading area, apart
    // (the assert above), above a file loaded from an archive (`Psram(len)`, len ≤ OGG_AT, checked by the caller)
    // and above any SoundFont left (checked just above); only this function uses them while it runs (the SD task,
    // which loads nothing else meanwhile; the other players stopped: `stop_files`). The heap's blocks live only
    // until `ARENA.clear()` below, after the player (and its decoder) is dropped.
    let (window, heap) = unsafe {
        let mem = pico2plus_synth_firmware::psram::bytes();
        let (low, high) = mem.split_at_mut(OGG_AT);
        let (window, rest) = high.split_at_mut(OGG_WINDOW_LEN);
        let window = match from {
            OggFrom::Card(_) => window,
            OggFrom::Psram(len) => low.get_mut(..len).unwrap_or(&mut []),
        };
        (window, rest.get_mut(..OGG_HEAP_LEN).unwrap_or(&mut []))
    };
    let (mut filled, mut eof) = (window.len(), true);
    if let OggFrom::Card(file) = from {
        filled = 0;
        eof = false;
        while filled < window.len() && !eof {
            let to = window.len().min(filled + READ);
            let n = file
                .read(vm, window.get_mut(filled..to).unwrap_or(&mut []))
                .unwrap_or(0);
            filled += n;
            eof = n == 0;
        }
    }
    let budget = heap.len() - OGG_HEAP_SPARE;
    ARENA.set(heap);
    let mut opened = None;
    // On the PSRAM stack: the headers' parsing and the decoder's struct (moved into the heap) are big.
    on_big_stack(&mut || {
        opened = Some(
            rustb_vorbis::VorbisPush::open_with_max_setup_bytes(
                window.get(..filled).unwrap_or(&[]),
                rustb_vorbis::Pi::default(),
                budget,
            )
            .map(|(v, used)| (alloc::boxed::Box::new(v), used)),
        )
    });
    let (dec, start) = match opened {
        Some(Ok((v, used))) => (OggDec(v), used),
        Some(Err(e)) => {
            ARENA.clear();
            let why = if e == rustb_vorbis::VorbisError::NeedMoreData {
                "its headers are bigger than the window (256 KB) or cut off"
            } else {
                "not an Ogg Vorbis stream this decoder reads (or its headers need more heap)"
            };
            let _ = write!(Out, "ogg: {name}: {why} ({e:?})\r\n");
            ui_screen::menu_error(format_args!("{name}: {why}"));
            return;
        }
        None => {
            ARENA.clear();
            return;
        }
    };
    let setup_heap = ARENA.peak();
    {
        let tags = || dec.0.comments().iter().map(alloc::vec::Vec::as_slice);
        fn text(v: &[u8]) -> &str {
            core::str::from_utf8(v).unwrap_or("?")
        }
        let title = comment(tags(), "TITLE").map(text);
        let _ = write!(
            Out,
            "ogg: playing \"{}\" by {} ({} Hz, {} channel(s), {} KB, headers {} B, heap {} KB)\r\n",
            title.unwrap_or(name),
            comment(tags(), "ARTIST").map(text).unwrap_or("?"),
            dec.rate(),
            dec.channels(),
            match from {
                OggFrom::Card(f) => f.len as usize,
                OggFrom::Psram(len) => len,
            } / 1024,
            start,
            setup_heap / 1024
        );
        if let Some(t) = title.filter(|t| !t.is_empty() && !t.contains('/')) {
            ui_screen::set_file_name(t);
        }
        if dec.rate() as usize * dec.channels().min(2) > OGG_SAFE_RATE {
            let _ = write!(
                Out,
                "ogg: {} Hz with {} channels takes ~90 % of core 0 here and may stutter (mono, or stereo up to 32 kHz, \
                 plays safely)\r\n",
                dec.rate(),
                dec.channels()
            );
        }
    }
    let mut player = OggPlayer::new(window, start, filled, eof, dec);
    MIDI_PLAYING.store(true, Ordering::Release);
    stop_generator().await;
    let card = match from {
        OggFrom::Card(f) => Some(f),
        OggFrom::Psram(_) => None,
    };
    MP3_STREAMING.store(card.is_some(), Ordering::Relaxed);
    // A long start (256 ms of the ring's 341): the decoder keeps only ~10 % ahead of the audio.
    let report = feed_pcm_from(false, OGG_START, |l, r| {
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
    let (frames, starved) = (player.frames, player.starved);
    drop(player);
    let _ = write!(
        Out,
        "ogg: {frames} frames, window ran low {starved} times, heap {} KB\r\n",
        ARENA.peak() / 1024
    );
    ARENA.clear();
    report_pcm("ogg", report);
}

#[unsafe(link_section = ".psram_bss")]
static mut SMF_PLAYER: MaybeUninit<synth_core::midi::smf::SmfPlayer<'static>> = MaybeUninit::uninit();

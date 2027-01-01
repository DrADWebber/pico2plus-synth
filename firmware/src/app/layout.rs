// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The PSRAM's layout (SPEC §14.7): where each player, buffer and loading area lives.

use synth_core::fs::archive::Workspace;

use crate::audio::PcmBlock;
#[cfg(feature = "auto")]
use crate::board;
use crate::pcm::BIG_BLOCKS;

/// Where a SID tune's C64 lives in the PSRAM (the file itself is loaded at 0): its 64 KB of RAM, then the frame's
/// SID writes.
#[cfg(feature = "storage-sd")]
pub(crate) const SID_RAM_AT: usize = 4 * 1024 * 1024;

#[cfg(feature = "storage-sd")]
pub(crate) const SID_WRITES_AT: usize = SID_RAM_AT + 0x1_0000;

/// The MP3 decoder's region at the top of the PSRAM (the decoder, ~22 KB, then the frame buffer), and the most a
/// loaded file may take below it.
pub(crate) const MP3_DEC_AT: usize = pico2plus_synth_firmware::psram::BSS_AT - 0x1_0000;

pub(crate) const MP3_PCM_AT: usize = MP3_DEC_AT + 0x8000;

/// The players' audio ahead of `PCM` (`BIG_BLOCKS` blocks below the decoder), and the most a loaded file may take
/// below that.
pub(crate) const BIG_AT: usize = MP3_DEC_AT - BIG_BLOCKS as usize * core::mem::size_of::<PcmBlock>();

/// The MP3 stream's window (M8.7: the file is read into it as it plays), and text the SD task collects (a folder's
/// listing) before printing it.
pub(crate) const STREAM_AT: usize = BIG_AT - STREAM_LEN;

pub(crate) const STREAM_LEN: usize = 0x1_0000;

/// The drum machine's second SoundFont synth, for the live pads (`drums.rs`): the stream window's top 16 KB, above
/// the archive workspace (`archive_ws`, which the SD task uses while the drum machine plays, loading a kit). An MP3
/// streams only once every file player stopped (`sd_play`), so never while the drum machine plays.
pub(crate) const DM_LIVE_AT: usize = STREAM_AT + STREAM_LEN - DM_LIVE_LEN;

pub(crate) const DM_LIVE_LEN: usize = 0x4000;

const _: () = assert!(core::mem::size_of::<Workspace>() <= DM_LIVE_AT - STREAM_AT && DM_LIVE_AT.is_multiple_of(16));

pub(crate) const TEXT_AT: usize = STREAM_AT - TEXT_LEN;

pub(crate) const TEXT_LEN: usize = 0x4000;

/// A file player's own state when it is too big for SRAM (the S3M player's 32 channels).
pub(crate) const PLAYER_AT: usize = TEXT_AT - PLAYER_LEN;

pub(crate) const PLAYER_LEN: usize = 0x4000;

/// The mass-storage task's block buffer ([`MSC_BLOCKS`] blocks: in SRAM it would come out of core 0's stack).
pub(crate) const MSC_BUF_AT: usize = PLAYER_AT - MSC_BLOCKS * 512;

/// Blocks the mass-storage task moves per card call (4 KB): on SPI each piece is one CMD18 or CMD25; on the SD bus
/// the pieces of a command share one open CMD18 or CMD25 anyway.
pub(crate) const MSC_BLOCKS: usize = 8;

/// The generator's own sequencer while it plays through a SoundFont (PLAN M8.11; ~15 KB, two patterns).
pub(crate) const SF_SEQ_AT: usize = MSC_BUF_AT - SF_SEQ_LEN;

pub(crate) const SF_SEQ_LEN: usize = 0x8000;

/// Network audio's own room (PLAN M8.23, `netaudio.rs`): the stream's byte ring, and the Wi-Fi task's parsers, the
/// folder listed last and the media servers.
pub(crate) const NET_AT: usize = SF_SEQ_AT - NET_LEN;

pub(crate) const NET_LEN: usize = 0x1_1000;

pub(crate) const LOAD_MAX: usize = NET_AT;

/// The drum machine's card bank text and its grid editor (`drums.rs`): the loading area's top 64 KB (a bank is
/// ~20 KB).
pub(crate) const BANK_LEN: usize = 0x1_0000;

pub(crate) const BANK_AT: usize = LOAD_MAX - BANK_LEN;

/// The Pico Plus 2 W's Wi-Fi driver's buffers (`cyw43_net::Buffers`, PLAN M10.4: the socket buffers and, in the
/// `auto` build, `cyw43::State`, the network stack's resources and the control Mutex): the 64 KB just below the
/// drum machine's bank. Where they are used (a Pico) nothing else is there: the built-in font (an SF2 copied whole)
/// ends below the MIDI room (`sounds.rs`), the kits end at or below them (`kit_top`), and the MIDI room, the Ogg
/// window and the SID's C64 are the card's, unused without one. On the Fruit Jam (`auto` build) the driver doesn't
/// run and the room is the kits'. (They used to be at offset 0, where the built-in font went: PLAN
/// M10.7.)
#[cfg(feature = "net-cyw43")]
pub(crate) const WIFI_BUF_LEN: usize = 0x1_0000;

#[cfg(feature = "net-cyw43")]
pub(crate) const WIFI_BUF_AT: usize = BANK_AT - WIFI_BUF_LEN;

#[cfg(feature = "net-cyw43")]
const _: () = assert!(
    core::mem::size_of::<pico2plus_synth_firmware::drivers::cyw43_net::Buffers>() <= WIFI_BUF_LEN
        && core::mem::align_of::<pico2plus_synth_firmware::drivers::cyw43_net::Buffers>() <= 4096
        && WIFI_BUF_AT.is_multiple_of(4096)
);

/// Whether the PSRAM regions `a` and `b` (offset, length) share no byte.
#[cfg(feature = "net-cyw43")]
const fn apart(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 + a.1 <= b.0 || b.0 + b.1 <= a.0
}

// The Wi-Fi buffers share no byte with any region a board with the driver uses: every fixed region of this file
// (the players' regions above `LOAD_MAX`, `.psram_bss`, the drum machine's bank) ...
#[cfg(feature = "net-cyw43")]
const _: () = {
    let wifi = (WIFI_BUF_AT, WIFI_BUF_LEN);
    let others = [
        (BANK_AT, BANK_LEN),
        (NET_AT, NET_LEN),
        (SF_SEQ_AT, SF_SEQ_LEN),
        (MSC_BUF_AT, MSC_BLOCKS * 512),
        (PLAYER_AT, PLAYER_LEN),
        (TEXT_AT, TEXT_LEN),
        (STREAM_AT, STREAM_LEN),
        (DM_LIVE_AT, DM_LIVE_LEN),
        (BIG_AT, MP3_DEC_AT - BIG_AT),
        (MP3_DEC_AT, pico2plus_synth_firmware::psram::BSS_AT - MP3_DEC_AT),
        (
            pico2plus_synth_firmware::psram::BSS_AT,
            pico2plus_synth_firmware::psram::BSS_LEN,
        ),
    ];
    let mut i = 0;
    while i < others.len() {
        assert!(apart(wifi, others[i]));
        i += 1;
    }
    assert!(WIFI_BUF_AT + WIFI_BUF_LEN <= LOAD_MAX);
};
// ... the built-in font (copied whole, `sounds::load_font_here`: below the MIDI room, `sounds::FONT_MAX`) ...
#[cfg(all(feature = "net-cyw43", feature = "sounds"))]
const _: () = assert!(LOAD_MAX - crate::sf2_player::SF_MIDI_ROOM <= WIFI_BUF_AT);
// ... and the card's regions only where no card runs: without `storage-sd` there are none; in the `auto` build the
// buffers are used only on a Pico (`wifi_buffers`), where the card's code never runs, and the kits stop below them
// (`kit_top`). A build with the card and the driver but not `auto` would need a place of its own.
#[cfg(all(feature = "net-cyw43", feature = "storage-sd", not(feature = "auto")))]
compile_error!("the Wi-Fi buffers' PSRAM room is free only without a card (layout.rs): give this build its own");

/// Where kit images end (`kit::load::place`): below the Wi-Fi buffers on a Pico in the `auto` build, else below the
/// bank (the Fruit Jam's layout is that of a build without the Wi-Fi driver).
#[cfg(feature = "storage-sd")]
pub(crate) fn kit_top() -> usize {
    #[cfg(all(feature = "net-cyw43", feature = "auto"))]
    if board::found().is_pico() {
        return WIFI_BUF_AT;
    }
    BANK_AT
}

/// The Wi-Fi driver's buffers in the PSRAM, if it is up (in the `auto` build only on a Pico: on the Fruit Jam this
/// region is where files load).
#[cfg(feature = "net-cyw43")]
pub(crate) fn wifi_buffers() -> Option<&'static mut pico2plus_synth_firmware::drivers::cyw43_net::Buffers> {
    #[cfg(feature = "auto")]
    if !board::found().is_pico() {
        return None;
    }
    // SAFETY: once (main's start-up); the region is the driver's alone where it runs (the asserts above), inside the mapped
    // PSRAM, and any bytes are a valid `Buffers` (byte arrays).
    pico2plus_synth_firmware::psram::ready().then(|| unsafe {
        &mut *((pico2plus_synth_firmware::psram::BASE + WIFI_BUF_AT)
            as *mut pico2plus_synth_firmware::drivers::cyw43_net::Buffers)
    })
}

#[cfg(feature = "storage-sd")]
/// The mass-storage task's block buffer (`MSC_BLOCKS` blocks, at `MSC_BUF_AT`), as the fast reads' work space:
/// free while the card is not lent to the PC (the SD task's file commands are refused while it is).
pub(crate) fn msc_blocks() -> &'static mut [embedded_sdmmc::Block] {
    // SAFETY: the region is above LOAD_MAX and below the player area, its own, 4 KB aligned (the consts); only
    // this task uses it here, one command at a time, and while it does the card is not lent (USB_DISK is clear,
    // checked before any file command runs).
    let p = (pico2plus_synth_firmware::psram::BASE + MSC_BUF_AT) as *mut embedded_sdmmc::Block;
    unsafe { &mut *core::slice::from_raw_parts_mut(p, MSC_BLOCKS) }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The codec's speaker modes and the headphone jack (PLAN M8.1), through `hal::AudioControl`: on a board whose DAC
//! hasn't got them (`board::codec_controls()` false: the Pico's PCM5100A) the console's `spk` and `codec` say so.

use core::fmt::Write as _;
#[cfg(feature = "audio-tlv320")]
use core::sync::atomic::Ordering;
use core::sync::atomic::{AtomicBool, AtomicU8};

use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
#[cfg(feature = "audio-tlv320")]
use embassy_time::Timer;

use crate::board;
use crate::console::Out;
#[cfg(feature = "board-fruitjam")]
use pico2plus_synth_firmware::board_ram::FruitJamRam;
#[cfg(feature = "audio-tlv320")]
use pico2plus_synth_firmware::hal::{AudioControl, Jack};

/// Speaker mode (console `spk`): 0 auto (off while the codec detects something in the headphone jack), 1 on, 2 off.
/// Auto by default (owner, once the codec's jack detection worked: `Codec::detect_on`). Buttons 2 and 3
/// together switch it on and off by hand.
pub(crate) static SPK_MODE: AtomicU8 = AtomicU8::new(0);

/// Set by `spk` with no argument: the jack task prints what it sees.
pub(crate) static SPK_REPORT: AtomicBool = AtomicBool::new(false);

/// Console `codec P R [V]` → the jack task (which owns the codec).
pub(crate) static CODEC_CMD: Signal<ThreadModeRawMutex, (u8, u8, Option<u8>)> = Signal::new();

/// Whether the board's DAC has the speaker, jack and register controls (`board::codec_controls`); if not, says so
/// for the console's `what` (`spk`, `codec`).
pub(crate) fn controls(what: &str) -> bool {
    let on = board::codec_controls();
    if !on {
        let _ = write!(Out, "{what}: not on this board\r\n");
    }
    on
}

#[cfg(feature = "audio-tlv320")]
/// Speaker off while headphones are in (console `spk auto`, the default), or as `spk on|off` says: the codec's
/// headset detection, read 4 times a second. Prints each change of the jack.
#[embassy_executor::task]
pub(crate) async fn jack_task(mut codec: board::Codec, irq: board::JackIrq, ram: FruitJamRam) {
    let _ = ram;
    // Through `hal::AudioControl` (by its path: the driver's own methods of the same names would win).
    let _ = AudioControl::detect_on(&mut codec).await;
    let (mut last, mut muted) = (None, None);
    loop {
        // The jack's line (`board::JackIrq`) isn't watched for changes any more: jack detection polls the codec, and
        // the ESP32-C6 drives the same line (nina-fw's IRQ: high while a socket has data), which printed a line per
        // toggle while streaming. Its level is still shown when a report is asked for (`spk`) or the jack changes.
        // Console `codec P R [V]`: read (or write) a codec register, for bring-up.
        if let Some((page, reg, value)) = CODEC_CMD.try_take() {
            if let Some(v) = value {
                let ok = AudioControl::write(&mut codec, page, reg, v).await.is_ok();
                let _ = write!(
                    Out,
                    "codec: p{page} r{reg:#04x} <- {v:#04x} {}\r\n",
                    if ok { "ok" } else { "failed" }
                );
            }
            match AudioControl::read(&mut codec, page, reg).await {
                Ok(v) => {
                    let _ = write!(Out, "codec: p{page} r{reg:#04x} = {v:#04x} ({v:#010b})\r\n");
                }
                Err(e) => {
                    let _ = write!(Out, "codec: p{page} r{reg:#04x} read failed: {e:?}\r\n");
                }
            }
        }
        let jack = AudioControl::jack(&mut codec).await.ok();
        let mode = SPK_MODE.load(Ordering::Relaxed);
        let mute = match mode {
            1 => false,
            2 => true,
            _ => matches!(jack, Some(Jack::Headphones | Jack::Headset)),
        };
        if muted != Some(mute) && AudioControl::speaker_mute(&mut codec, mute).await.is_ok() {
            muted = Some(mute);
        } else if muted == Some(mute) {
            // Check the codec really holds it (owner: once in ~20 plugs the speaker kept playing although
            // the mute was written): put it right and say so, to find out when and why.
            if let Ok((on, v)) = AudioControl::speaker_on(&mut codec).await
                && on == mute
                && AudioControl::speaker_mute(&mut codec, mute).await.is_ok()
            {
                let _ = write!(Out, "spk: speaker register was {v:#04x}, set again (jack {jack:?})\r\n");
            }
        }
        if jack != last || SPK_REPORT.swap(false, Ordering::Relaxed) {
            let mode = ["auto", "on", "off"].get(usize::from(mode)).copied().unwrap_or("?");
            let _ = write!(
                Out,
                "spk: jack {}, speaker {} ({mode}); {} {}\r\n",
                jack.map_or("unreadable", Jack::name),
                board::JACK_IRQ_NAME,
                if mute { "off" } else { "on" },
                if irq.is_high() { "high" } else { "low" }
            );
            last = jack;
        }
        Timer::after_millis(250).await;
    }
}

// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The built-in sounds (PLAN M10.7, DECISIONS D-30, SPEC §16.14; feature `sounds`): a General MIDI SoundFont and
//! drum kits in the sounds blob that `synth-host uf2 --sounds` puts in flash at `synth_core::sounds::FLASH_AT`.
//!
//! Nothing plays from flash (a flash save turns XIP off, SPEC §3.6): the font (a plain SF2) is copied whole into the
//! PSRAM's loading area, as a card font loaded whole (`SF_LEN`), so live MIDI, MIDI files and the font generator
//! use it unchanged; a kit is copied to where a card kit's image goes (`drums::builtin`). **The card
//! wins** (`synth_core::sounds::pick`): on the Fruit Jam these are the fallback when the card has no font or not
//! that kit; on a board without a card (the Picos) they are the only fonts and kits, through the no-card task.

#[cfg(not(feature = "storage-sd"))]
compile_error!("the `sounds` feature needs the card code (`storage-sd`): build it into `auto` (dev/check.sh --sounds)");

use core::fmt::Write as _;
use core::sync::atomic::Ordering;

use synth_core::sounds::{BUILTIN_FONT, Blob, BlobError, Entry, FLASH_AT, FLASH_LEN, Kind};

use crate::PSRAM_ID;
use crate::console::Out;
use crate::layout::LOAD_MAX;
use crate::player::stop_files;
use crate::sf2_player::{SF_BIG, SF_LEN, SF_MIDI_ROOM};
use crate::ui_screen;

/// The flash region the blob may take.
fn region() -> &'static [u8] {
    // SAFETY: XIP flash this firmware never writes (the store is at 14 MiB, the program below the blob); read only from
    // core 0's thread mode, between awaits, never while a flash write has XIP off (writes run in thread mode too).
    unsafe { core::slice::from_raw_parts(FLASH_AT as *const u8, FLASH_LEN as usize) }
}

/// The blob, if the flash holds a valid one (its header and table of contents: a few µs).
pub(crate) fn blob() -> Option<Blob<'static>> {
    Blob::parse(region()).ok()
}

/// Whether the built-in sounds are there.
pub(crate) fn present() -> bool {
    blob().is_some()
}

/// The built-in kit called `name` (any case).
pub(crate) fn kit(name: &str) -> Option<Entry<'static>> {
    blob()?.kit(name)
}

/// The built-in kits' names, in order (none without the blob).
pub(crate) fn kit_names() -> impl Iterator<Item = &'static str> {
    blob()
        .into_iter()
        .flat_map(|b| (0..b.count()).filter_map(move |i| b.entry(i)))
        .filter(|e| e.kind == Kind::Kit)
        .map(|e| e.name)
}

/// `version` and `sf status`: what is built in, and the credits line.
pub(crate) fn report() {
    match Blob::parse(region()) {
        Ok(b) => {
            let _ = write!(Out, "sounds: built in:");
            if let Some(f) = b.font() {
                let _ = write!(Out, " font {} ({} KB)", f.name, f.data.len() / 1024);
            }
            for (i, k) in b.kits().enumerate() {
                let _ = write!(Out, "{} {}", if i == 0 { "; kits" } else { "," }, k.name);
            }
            let _ = write!(Out, "\r\n{}\r\n", b.credits());
        }
        Err(BlobError::Magic) => {
            let _ = write!(
                Out,
                "sounds: none in flash (`dev/flash.sh --sounds` puts them there)\r\n"
            );
        }
        Err(e) => {
            let _ = write!(Out, "sounds: the built-in sounds in flash are refused ({e:?})\r\n");
        }
    }
}

/// The longest font the blob may hold: what fits below `LOAD_MAX` with the room for a MIDI file after it, as a
/// card font loaded whole (`synth_core::sounds::FONT_MAX`, which `synth-host sounds build` checks).
const _: () = assert!(
    crate::sf2_player::sf_midi_at(synth_core::sounds::FONT_MAX) + SF_MIDI_ROOM <= LOAD_MAX
        && synth_core::sounds::FONT_MAX <= FLASH_LEN as usize
);

/// Copies the built-in font (a plain SF2, owner: no decoding) whole into the start of the PSRAM and
/// publishes it as a font loaded whole (`SF_LEN`), as a card font. The caller's task is the SD task, or the no-card
/// task. 16 KB at a time from flash, its CRC worked out on the way, a turn for the other tasks after each piece.
pub(crate) async fn load_font() -> bool {
    let r = load_font_here().await;
    if let Err(e) = r {
        let _ = write!(Out, "sf: the built-in font: {e}\r\n");
        ui_screen::menu_error(format_args!("built-in font: {e}"));
    }
    // The SoundFont source the menu chose with it (no card, owner), if any.
    ui_screen::after_builtin_font(r.is_ok());
    r.is_ok()
}

async fn load_font_here() -> Result<(), &'static str> {
    let blob = blob().ok_or("no built-in sounds in flash")?;
    let font = blob.font().ok_or("the built-in sounds have no font")?;
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        return Err("no PSRAM");
    }
    if font.data.len() > synth_core::sounds::FONT_MAX {
        return Err("too big for the PSRAM");
    }
    stop_files().await;
    SF_LEN.store(0, Ordering::Release);
    SF_BIG.store(false, Ordering::Release);
    let _ = write!(
        Out,
        "sf: copying the built-in font {} ({} KB) into the PSRAM ...\r\n",
        font.name,
        font.data.len() / 1024
    );
    let t0 = embassy_time::Instant::now();
    // SAFETY: no file is playing (stopped above) and SF_LEN is 0, so nothing reads the loading area; the font ends
    // below LOAD_MAX less the MIDI room (FONT_MAX, asserted above), as a card font loaded whole.
    let mem = unsafe { pico2plus_synth_firmware::psram::bytes() };
    let image = mem.get_mut(..font.data.len()).ok_or("no room in the PSRAM")?;
    let mut crc = synth_core::storage::crc::Crc32::default();
    for (to, from) in image.chunks_mut(16 * 1024).zip(font.data.chunks(16 * 1024)) {
        to.copy_from_slice(from);
        crc.update(from);
        embassy_futures::yield_now().await;
    }
    if crc.finish() != font.crc {
        return Err("damaged in flash (CRC): flash the --sounds image again");
    }
    let parsed = synth_core::sf2::Font::parse(image).map_err(|_| "not a SoundFont")?;
    if parsed.compressed() {
        return Err("an SF3 (Ogg Vorbis samples): rebuild the blob with the SF2 (dev/make-sounds.sh)");
    }
    let presets = parsed.presets();
    SF_LEN.store(font.data.len() as u32, Ordering::Release);
    ui_screen::set_font_name(BUILTIN_FONT);
    let _ = write!(
        Out,
        "sf: loaded the built-in font: {presets} presets, {} KB in {} ms; MIDI files, live MIDI (`sf live`) and the \
         font generator use it\r\n",
        font.data.len() / 1024,
        t0.elapsed().as_millis()
    );
    Ok(())
}

/// The no-card task, once after the settings: the start-up of SPEC §15.7 on a board without a card, with the
/// built-in sounds: the drum machine's settings, then `start` (a font source gets the built-in font; the drum
/// machine and the generator's kit drums get the built-in kits through the no-card task's drum commands).
#[cfg(feature = "auto")]
pub(crate) async fn start_without_card() {
    use synth_core::startup::{plan, source_after};
    use synth_core::ui::menu::Source;
    let Some(settings) = crate::settings::current() else {
        return;
    };
    crate::drums::settings(settings.drums.as_ref());
    crate::drums::gen_kit_settings(settings.start.as_ref().is_some_and(|s| s.kit_drums()));
    let p = plan(settings.start.as_ref());
    if let Some(w) = p.warning {
        let _ = write!(Out, "{w}\r\n");
    }
    if settings.start.is_none() {
        return;
    }
    let from = synth_core::sounds::start_font(p.font, false, present());
    let loaded = from == synth_core::sounds::From::BuiltIn && load_font().await;
    let style = p
        .style
        .and_then(|s| synth_core::generative::style::StyleId::ALL.iter().position(|&x| x == s))
        .map_or(0, |k| k as u8 + 1);
    let source = source_after(p.source, loaded);
    if source != p.source || matches!(source, Source::GenFont | Source::LiveFont) {
        let _ = write!(Out, "start: {source:?} (the built-in sounds; no card)\r\n");
    }
    crate::start::go_start(source, style);
}

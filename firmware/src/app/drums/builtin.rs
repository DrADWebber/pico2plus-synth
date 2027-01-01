// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The drum machine's built-in kits (PLAN M10.7, DECISIONS D-30, SPEC §16.14; feature `sounds`).
//!
//! A built-in kit is a kit image made on the PC (`synth-host sounds build`: what `load_kit` would write from the
//! kit's WAVs), copied from flash into the PSRAM where a card kit goes (`load::place` below `layout::kit_top()`), then published
//! as `load_kit` publishes one (beside a playing kit: taken at its next downbeat). **The card wins**: on the Fruit Jam
//! `load_kit_here` comes here only when the card has no such kit (no map or folder, or no card in the slot). On a
//! board without a card the no-card task runs the drum machine's card commands here ([`nocard_command`]): kits are
//! the built-in ones, banks the factory bank and the User bank in flash.
//!
//! This duplicates the outer steps of `load_kit`, `load_bank` and `start_here` rather than changing them, so that
//! the image without the feature stays byte for byte the same (PLAN M10.7).

use super::*;

/// The last kit [`here`] loaded came from flash (`load_kit` keeps its name marked, `builtin:`).
pub(super) static FROM_FLASH: AtomicBool = AtomicBool::new(false);

/// The image's place, length, fit and roles, as `load_kit_here` returns them: built-in kit `name` copied into the
/// PSRAM (beside the kit playing, `playing`), 16 KB at a time with the player's ring kept full between.
pub(super) async fn here(name: &str, playing: bool) -> Result<(usize, usize, Fit, usize), &'static str> {
    let e = crate::sounds::kit(name).ok_or("not on the card, and not a built-in kit")?;
    if !e.check() {
        return Err("the built-in kit is damaged in flash (CRC): flash the --sounds image again");
    }
    let len = e.data.len();
    let keep = playing.then(|| {
        let at = KIT_AT.load(Ordering::Acquire) as usize;
        (at, at + KIT_LEN.load(Ordering::Acquire) as usize)
    });
    let start = load::place(kit_top(), len, 0, keep, 0).ok_or("no room in the PSRAM")?;
    // A SoundFont loaded whole reaching here goes (as for a card kit).
    if SF_LEN.load(Ordering::Acquire) as usize > start {
        SF_LEN.store(0, Ordering::Release);
        let _ = write!(Out, "sf: the SoundFont is unloaded (the drum kit takes its place)\r\n");
    }
    let t0 = embassy_time::Instant::now();
    for (k, piece) in e.data.chunks(16 * 1024).enumerate() {
        let at = start + k * 16 * 1024;
        psram()
            .get_mut(at..at + piece.len())
            .ok_or("no room in the PSRAM")?
            .copy_from_slice(piece);
        ring_full().await;
    }
    let img = psram().get(start..start + len).unwrap_or(&[]);
    let roles = Font::parse(img)
        .map(|f| synth_core::kit::image::roles_of(&f).count_ones() as usize)
        .map_err(|_| "the built-in kit isn't a kit image")?;
    TIMES[0].store(0, Ordering::Relaxed);
    TIMES[1].store(t0.elapsed().as_millis() as u32, Ordering::Relaxed);
    TIMES[2].store(0, Ordering::Relaxed);
    let _ = write!(Out, "dm: {name}: the built-in kit\r\n");
    FROM_FLASH.store(true, Ordering::Relaxed);
    Ok((start, len, Fit::default(), roles))
}

#[cfg(feature = "auto")]
/// `load_kit` without a card: loads built-in kit `name` and publishes it. Returns whether it loaded.
async fn load(name: &str) -> bool {
    // Every kit here is built in: the marker (`builtin:`) or the readable form, as the plain name.
    let name = synth_core::kit::load::builtin_kit(name).1;
    let t0 = embassy_time::Instant::now();
    let playing = PLAYING.load(Ordering::Relaxed);
    if !playing {
        // The generator through the font or the SID first (as `load_kit`: no engines takeover).
        if SF_GEN.load(Ordering::Acquire) {
            stop_generator().await;
        }
        stop_files().await;
    } else {
        for _ in 0..500 {
            if !SWAP.load(Ordering::Acquire) {
                break;
            }
            Timer::after_millis(10).await;
        }
        if SWAP.load(Ordering::Acquire) {
            let _ = write!(Out, "dm: the last kit isn't taken yet: try again\r\n");
            return false;
        }
        PCM_AHEAD.store(AHEAD_LOADING, Ordering::Relaxed);
        ring_full().await;
    }
    LOADING.store(true, Ordering::Relaxed);
    ui_screen::redraw_soon();
    let r = here(name, playing).await;
    LOADING.store(false, Ordering::Relaxed);
    PCM_AHEAD.store(0, Ordering::Relaxed);
    match r {
        Ok((at, len, _, roles)) => {
            let sum = checksum(psram().get(at..at + len).unwrap_or(&[]));
            if playing && PLAYING.load(Ordering::Acquire) {
                NEXT_AT.store(at as u32, Ordering::Release);
                NEXT_LEN.store(len as u32, Ordering::Release);
                KIT_SUM.store(sum, Ordering::Release);
                SWAP.store(true, Ordering::Release);
            } else {
                KIT_AT.store(at as u32, Ordering::Release);
                KIT_LEN.store(len as u32, Ordering::Release);
                KIT_SUM.store(sum, Ordering::Release);
            }
            // The kit's own name, as the blob has it, marked as every kit from flash is (owner).
            let own = crate::sounds::kit(name).map_or(name, |e| e.name);
            let key: String<NAME_MAX> = synth_core::kit::load::builtin_key(own);
            let shown = synth_core::kit::load::kit_shown(&key, false);
            with_state(|s| s.kit = key.clone());
            let _ = write!(
                Out,
                "dm: kit {shown}: {roles} roles, {} KB, loaded in {} ms\r\n",
                len / 1024,
                t0.elapsed().as_millis()
            );
            true
        }
        Err(e) => {
            let _ = write!(Out, "dm: kit {name}: {e}\r\n");
            ui_screen::menu_error(format_args!("{name}: {e}"));
            false
        }
    }
}

#[cfg(feature = "auto")]
/// `load_bank` without a card: the factory bank (`path` empty) or the User bank in flash; a card path is refused.
async fn load_bank(path: &Path) {
    if !path.is_empty() && path.as_str() != USER {
        let _ = write!(Out, "dm: /{path}: no card on this board (banks: factory, user)\r\n");
        ui_screen::menu_error(format_args!("no card: banks are Factory and User"));
        return;
    }
    EDITING.store(false, Ordering::Release);
    if BANK_DIRTY.swap(false, Ordering::Relaxed) {
        let _ = write!(Out, "dm: the edits to the bank were not saved: dropped\r\n");
    }
    if path.is_empty() {
        BANK_TEXT_LEN.store(0, Ordering::Release);
    } else {
        if !PLAYING.load(Ordering::Relaxed) {
            stop_generator().await;
            stop_files().await;
        }
        let buf = psram().get_mut(BANK_AT..BANK_AT + BANK_TEXT_MAX).unwrap_or(&mut []);
        let len = match DRUM_BANK_STORE.read(&QspiFlash::reader(), buf) {
            Ok(Some(n)) => n,
            Ok(None) => {
                let _ = write!(
                    Out,
                    "dm: no User bank saved yet (Ctrl+S in the grid editor saves one)\r\n"
                );
                ui_screen::menu_error(format_args!("no User bank saved yet"));
                return;
            }
            Err(_) => {
                let _ = write!(Out, "dm: the User bank in flash is too long\r\n");
                return;
            }
        };
        let text = buf.get(..len).unwrap_or(&[]);
        let ok = core::str::from_utf8(text)
            .ok()
            .is_some_and(|src| bank::pattern_count(src).is_ok_and(|n| n > 0) && bank::chain_count(src).is_ok());
        if !ok {
            let _ = write!(Out, "dm: the User bank is not a bank\r\n");
            ui_screen::menu_error(format_args!("User bank: not a bank"));
            return;
        }
        BANK_SUM.store(checksum(text), Ordering::Release);
        BANK_TEXT_LEN.store(len as u32, Ordering::Release);
    }
    let Some(src) = bank_src() else {
        return;
    };
    with_state(|s| {
        set_bank(s, src);
        s.bank = path.clone();
        s.bank_pick.clear();
    });
    let _ = write!(
        Out,
        "dm: bank {}: {} patterns, {} chains\r\n",
        if path.is_empty() { FACTORY } else { path.as_str() },
        bank::pattern_count(src).unwrap_or(0),
        bank::chain_count(src).unwrap_or(0)
    );
}

#[cfg(feature = "auto")]
/// The kit to load when none is named: the one playing or wanted, else the first built-in kit.
fn kit_or_first() -> String<NAME_MAX> {
    let name = with_state(|s| {
        if s.kit.is_empty() {
            s.kit_want.clone()
        } else {
            s.kit.clone()
        }
    })
    .unwrap_or_default();
    if !name.is_empty() {
        // Marked (a wanted kit from the settings may be a plain name): every kit here is built in.
        return synth_core::kit::load::builtin_key(synth_core::kit::load::builtin_kit(&name).1);
    }
    crate::sounds::kit_names()
        .next()
        .map(synth_core::kit::load::builtin_key)
        .unwrap_or_default()
}

#[cfg(feature = "auto")]
/// `start_here` without a card: the bank made ready (the factory or User bank again if written over), the kit
/// (the wanted one, else the first built-in kit), then play.
async fn start() {
    START_PENDING.store(false, Ordering::Relaxed);
    if PLAYING.load(Ordering::Relaxed) {
        return;
    }
    // Any generator, then any file (as `start_here`).
    stop_generator().await;
    stop_files().await;
    let (bank, want) = with_state(|s| (s.bank.clone(), s.bank_pick.clone())).unwrap_or_default();
    if !bank_intact() {
        let _ = write!(Out, "dm: reading the bank again\r\n");
        load_bank(&bank).await;
    } else if bank.is_empty() && BANK_TEXT_LEN.load(Ordering::Relaxed) == 0 && want.as_str() == USER {
        load_bank(&want).await;
    }
    if kit_font(true).is_none() {
        let name = kit_or_first();
        if name.is_empty() {
            let _ = write!(Out, "dm: no kit: no card and no built-in kits\r\n");
            ui_screen::menu_error(format_args!("no kit: no card, no built-in kits"));
            EDIT_WANT.store(false, Ordering::Relaxed);
            return;
        }
        if !load(&name).await {
            EDIT_WANT.store(false, Ordering::Relaxed);
            return;
        }
    }
    PLAY_CMD.signal(PlayCmd::Drums);
}

#[cfg(feature = "auto")]
/// `Card::StepKit` without a card: the next built-in kit, in their own order, marked as with a card (the Kit row
/// shows "(built in)" on each, as the SoundFont row does without a card; owner).
fn step_kit(step: Step) {
    let from = with_state(|s| {
        if s.kit_pick.is_empty() {
            s.kit.clone()
        } else {
            s.kit_pick.clone()
        }
    })
    .unwrap_or_default();
    match synth_core::kit::load::step_kit_row::<_, NAME_MAX>(&from, step, crate::sounds::kit_names, |_| {}) {
        Some(k) => {
            with_state(|s| s.kit_pick = k);
        }
        None => ui_screen::menu_error(format_args!("no built-in kits")),
    }
}

#[cfg(feature = "auto")]
/// `Card::StepBank` without a card: Factory and User (when one is saved), round.
fn step_bank() {
    let from = with_state(|s| {
        if s.bank_pick.is_empty() {
            s.bank.clone()
        } else {
            s.bank_pick.clone()
        }
    })
    .unwrap_or_default();
    let saved = DRUM_BANK_STORE.newest(&QspiFlash::reader()).is_some();
    let mut pick = Path::new();
    let _ = pick.push_str(if from.as_str() != USER && saved { USER } else { FACTORY });
    with_state(|s| s.bank_pick = pick);
}

/// The built-in kits on the console (`dm kits`; on the Fruit Jam after the card's).
pub(super) fn list(text: &mut impl core::fmt::Write) {
    for k in crate::sounds::kit_names() {
        let _ = write!(text, "  {k}  (built in)\r\n");
    }
    let _ = write!(
        text,
        "  (a built-in kit even if the card has one so named: dm kit builtin:<name>, or dm kit <name> (built in))\r\n"
    );
}

#[cfg(feature = "auto")]
/// `Card::Map` for a built-in kit: its roles.
fn show(name: &str) {
    let name = synth_core::kit::load::builtin_kit(name).1;
    match crate::sounds::kit(name).and_then(|e| Font::parse(e.data).ok().map(|f| (e.name, f))) {
        Some((n, f)) => {
            let m = synth_core::kit::image::roles_of(&f);
            let _ = write!(Out, "dm: {n} (built in):");
            for r in Role::ALL.iter().filter(|r| m & (1 << r.index()) != 0) {
                let _ = write!(Out, " {}", r.name());
            }
            let _ = write!(Out, "\r\n");
        }
        None => {
            let _ = write!(Out, "dm: {name}: not a built-in kit (`dm kits` lists them)\r\n");
        }
    }
}

#[cfg(feature = "auto")]
/// The no-card task: the drum machine's card commands on a board without a card, with the built-in kits.
pub async fn nocard_command(c: &Card) {
    if PSRAM_ID.load(Ordering::Relaxed) == 0 {
        let _ = write!(Out, "dm: no PSRAM\r\n");
        return;
    }
    // A start that a later command took the place of (as `sd_command`).
    if START_PENDING.swap(false, Ordering::Relaxed) && !matches!(c, Card::Start) {
        start().await;
    }
    match c {
        Card::Kit(name) => {
            if load(name).await {
                with_state(|s| s.kit_pick.clear());
            }
            if GEN_KIT_WANT.load(Ordering::Relaxed) && GEN_ON.load(Ordering::Relaxed) && !SF_GEN.load(Ordering::Acquire)
            {
                PLAY_CMD.signal(PlayCmd::GenKit);
            }
        }
        Card::Bank(path) => load_bank(path).await,
        Card::StepKit(step) => step_kit(*step),
        Card::StepBank(_) => step_bank(),
        Card::Kits => {
            let _ = write!(Out, "dm: no card; the built-in kits:\r\n");
            list(&mut Out);
        }
        Card::Map(name) => show(name),
        Card::Start => start().await,
        Card::Save => crate::sd::Apart(save_bank()).await,
        Card::GenKit(name) => {
            // Every kit here is built in: kept marked, as `load` keeps it, so the check below finds it loaded.
            let name = if name.is_empty() {
                kit_or_first()
            } else {
                synth_core::kit::load::builtin_key(synth_core::kit::load::builtin_kit(name).1)
            };
            if name.is_empty() {
                let _ = write!(Out, "gen: no kit: no card and no built-in kits\r\n");
                GEN_KIT_WANT.store(false, Ordering::Relaxed);
                return;
            }
            let loaded = with_state(|s| s.kit.eq_ignore_ascii_case(&name)).unwrap_or(false) && kit_font(true).is_some();
            if !loaded && !load(&name).await {
                GEN_KIT_WANT.store(false, Ordering::Relaxed);
                return;
            }
            if GEN_ON.load(Ordering::Relaxed) && !SF_GEN.load(Ordering::Acquire) && GEN_KIT_WANT.load(Ordering::Relaxed)
            {
                PLAY_CMD.signal(PlayCmd::GenKit);
            }
        }
    }
    ui_screen::redraw_soon();
}

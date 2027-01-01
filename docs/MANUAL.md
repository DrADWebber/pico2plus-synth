# pico2plus-synth user manual

For version 1.0.0. This manual is for someone with a board in front of them. To build the firmware, see the
[README](../README.md#building).

**Contents**

1. [Quick start](#1-quick-start)
2. [Buttons](#2-buttons)
3. [The screen and the menu](#3-the-screen-and-the-menu)
4. [The generator](#4-the-generator)
5. [SoundFonts](#5-soundfonts)
6. [The drum machine](#6-the-drum-machine)
7. [Playing files](#7-playing-files)
8. [Network audio](#8-network-audio)
9. [Playing it over USB MIDI](#9-playing-it-over-usb-midi)
10. [Saving your work](#10-saving-your-work)
11. [The microSD card](#11-the-microsd-card)
12. [Settings](#12-settings)
13. [Lights and Morse code](#13-lights-and-morse-code)
14. [The serial console](#14-the-serial-console)
15. [Troubleshooting](#15-troubleshooting)
16. [Reference: patches and patterns](#16-reference-patches-and-patterns)

## Which board do you have?

| | Adafruit Fruit Jam | Pico Plus 2 W + Omnibus + Audio Pack + GFX Pack |
|---|---|---|
| Sound | headphone jack, speaker | the Audio Pack's jack |
| Screen | HDMI/DVI monitor | 21 × 8 character LCD |
| Controls | 3 buttons, USB keyboard, [serial console](#14-the-serial-console) | 5 buttons (A–E), BOOT, [serial console](#14-the-serial-console) |
| Lights | 5 NeoPixels, red LED | the board's LED |
| microSD card | yes | no |
| Files (MIDI, modules, SID, MP3, AAC, Ogg, FLAC, WAV) | yes | no |
| SoundFonts and sample kits | from the card, or built in | built in only |
| Wi-Fi: radio and media servers | yes | yes |

"Built in" means the `--sounds` firmware, which carries one SoundFont and four drum kits. The ordinary firmware has
neither.

The plain Pico Plus 2 (no Wi-Fi), and a Pico with the Audio Pack but no GFX Pack, are also supported but haven't been
tested. Without the GFX Pack there is no screen, so you control the board by typing commands over its USB-C cable:
see [Pico without the GFX Pack](#pico-without-the-gfx-pack).

## 1. Quick start

### Install the firmware

1. Put the board in BOOT mode: hold **button 1** (on a Pico: **BOOT**), press and release **Reset**, then let go. A
   USB drive called `RP2350` appears on your computer.
2. Copy one of these onto the drive. The board restarts by itself.
   - `pico2plus-synth.uf2`: works on every supported board. Download it from the
     [releases](https://github.com/DrADWebber/pico2plus-synth/releases).
   - `pico2plus-synth-sounds.uf2`: the same, plus the built-in SoundFont and drum kits. This one you
     [build yourself](../README.md#built-in-sounds), because the sounds have licences of their own.

Saved patches, multis and drum patterns are kept when you install new firmware.

### First sound on the Fruit Jam

- **Without a screen:** plug in headphones and hold **button 1** for a second. The generator starts. Hold it again
  to stop.
- **With a screen:** connect a monitor and a USB keyboard. Press **F12** for the menu, then **Enter** on *Source*.

### First sound on the Pico

Plug headphones or a speaker into the Audio Pack and hold **C**. The generator starts. Hold **C** again to stop.
The same works for whatever plays, a radio station or a track too: it starts again from its beginning.

### Recipes

In these, "select" is **Enter** on a keyboard or **C** on the GFX Pack. "Change" is **Left/Right** on a keyboard,
or a **long press of A or B** on the GFX Pack. Each long press is one step: let go before the next.

| To | Do this |
|---|---|
| Play generated music | *Source*: change to *Generator (synth engines)*, select. |
| Play it through a SoundFont | *Source*: change to *Generator (SoundFont)*, select. On the Pico the built-in font loads by itself in about 2 seconds. On the Fruit Jam, pick a font if none is loaded. |
| Change the style | *Style*: change it. It applies from the next track. Select *New track* to hear it sooner. |
| Play the drum machine | *Source*: change to *Drum machine*, select. Then *Kit*: change until you see the kit you want, and **select to load it**. |
| Use a sampled kit in generated music | Load a kit as above. Then *Source*: *Generator (synth engines)*, and set the *Drums* row to the kit. |
| Play a radio station | Set up Wi-Fi ([section 8](#8-network-audio)). *Source*: *Network*, select, open *Internet radio*, select a station. |
| Play a file (Fruit Jam) | *Play a file…*, then select a file. |
| Stop everything | *Stop* in the menu, **Space** on a keyboard, **C** held on the GFX Pack, or **button 1** on the Fruit Jam. |

## 2. Buttons

### Fruit Jam

What buttons 2 and 3 do depends on what is playing.

| Button | Nothing, live MIDI or a file | Generator | Drum machine |
|---|---|---|---|
| **1** short | all sound off | all sound off | all sound off |
| **1** double (within 0.4 s) | lend the card to the computer, or take it back | same | same |
| **1** long (1 s) | start the generator | stop the generator | stop the patterns |
| **2** short | previous factory patch on part 1 | new track at the next bar | next pattern |
| **2** long (0.6 s) | — | next style | — |
| **3** short | next factory patch on part 1 | next section | play a fill once |
| **3** long (0.6 s) | repeat the status in Morse | energy +20 (after 100: 20) | repeat the status in Morse |
| **2 + 3** together | speaker on or off | same | same |

Two more at start-up:
- **Hold 3 while powering up**: ignore the card's settings and start nothing. Use this if a bad settings file causes
  trouble.
- **Hold 1 while pressing Reset**: BOOT mode, for new firmware.

### Pico with the GFX Pack

A long press acts after 0.6 s, while you are still holding. A double press is two short presses within 0.3 s.

| Button | Short | Long | Double |
|---|---|---|---|
| **A** | up | on a row with a value: the previous value. In a list: page up | — |
| **B** | down | on a row with a value: the next value. In a list: page down | — |
| **C** | select. With the menu closed: open it | stop what plays, or play it again | — |
| **D** | back. In a list: up a folder, then out of the list | go to the first line | — |
| **E** | send the status in Morse | send it slowly (8 words a minute) | next Morse speed |
| **BOOT** | as E | as E | as E |

- **E also mutes the sound while you hold it**, because it shares a wire with the Audio Pack's mute. Use BOOT for the
  same jobs without the mute.
- A button that is already down at power-up is ignored until you let go.

### Pico without the GFX Pack

With no screen, use the **[serial console](#14-the-serial-console)** over the USB-C cable. It controls everything:

| To | Type |
|---|---|
| Start generated music, or stop it | `gen`, `stop` |
| Play it through the built-in SoundFont | `sf builtin`, then `sf gen on`, then `gen` |
| Play a style | `gen g3 st=techno` (add `s=2a` or another hex number for a different track) |
| Play the drum machine | `dm kits`, then `dm kit TR-909 JGB`, then `dm start` |
| Play the built-in SoundFont over USB MIDI | `sf builtin`, then `sf live` |
| Play a radio station | `radio 1` (after [setting up Wi-Fi](#8-network-audio)) |

You can also have it start by itself at power-up, with no cable to a computer: see [section 12](#12-settings).

**The BOOT button** does the basics through the menu you can't see:

| Press | Menu closed | Menu open |
|---|---|---|
| short | — | next item |
| long (0.6 s) | open the menu, on *Source* | select |
| double | send the status in Morse | back, or close the menu |

So two long presses start the generator. BOOT can't change values such as the source, style or kit. To hear where you
are in the menu, type `morse all`: each item's name is then sent on the LED as you move.

## 3. The screen and the menu

### Keyboard (Fruit Jam)

| Key | Menu closed | Menu open |
|---|---|---|
| **F12** | open the menu | close it |
| **Enter** | open the menu | select |
| **Escape** | — | back. In a list: up a folder, then out of the list |
| **Up/Down** | — | move |
| **Left/Right** | — | change the value. With Shift: in steps of 1 |
| **PgUp/PgDn, Home/End** | — | page, or jump to the start or end |
| **Backspace** | — | in a list: up a folder |
| a letter or digit | **N**: new track. **S**: next section | in a list, or on the *Kit* row: jump to that letter |
| **Space** | stop, or play the last source again | same |

One boot-protocol keyboard works at a time, plugged straight into the board. If the display is blank, the first key
only wakes it.

### The main screen

The rows you see depend on the source:

```
 pico2plus-synth                                    Generator (engines) - House

 > Source             Generator (synth engines)
   Style              House
   Energy             60
   Chaos (temperature)30
   Darkness           50
   Density            50
   Tempo              120-126 BPM
   Drums              own                                             Enter: kit
   New track                                                                   N
   Next section                                                                S
   Play a file...     /
   SoundFont...       (built in)
   Stop                                                                    Space
   Settings...
   Eject the card
```

The GFX Pack shows the same menu, five rows at a time. The top right says where you are in the list:

```
Gen eng House    1/15
>Source   Generator ~
 Style    House
 Energy   60
 Chaos    30
 Darkness 50
>Gen eng Techno 128
 c0 12% c1 48% L0
```

`~` means the text was cut to fit.

| Row | Shown for | What it does |
|---|---|---|
| *Source* | always | What plays. Change it, then **select to start it**. Changing it alone starts nothing. |
| *Style* | generators | The kind of music ([list](#generator-styles)). |
| *Energy*, *Chaos*, *Darkness*, *Density* | generators | The mood, 0–100 ([section 4](#4-the-generator)). |
| *Tempo* | generators | The tempo range for new tracks. |
| *Drums* | *Generator (synth engines)* | `own`, or the sampled kit that is loaded. |
| *Kit*, *Bank* | drum machine | Shows kits or banks. **Select loads the one shown.** |
| *Pattern*, *Chain*, *Tempo*, *Swing* | drum machine | Change at once ([section 6](#6-the-drum-machine)). |
| *Edit…*, *Pads…* | drum machine | The grid editor, and playing the kit from the keyboard. |
| *New track*, *Next section* | all but the drum machine | For the generator. |
| *Play a file…* | always | The card's files. |
| *SoundFont…* | always | Pick a font, or *Off*. `(built in)` is the built-in one, `(none)` means there isn't one. |
| *Stop* | always | Stops whatever plays. |
| *Settings…* | always | [Settings](#the-settings-screen). |
| *Eject the card* | always | Makes the card safe to remove. It becomes *Take the card back*. |

### The sources

| Source | What plays |
|---|---|
| *Generator (synth engines)* | Generated music on the board's own synthesizer. |
| *Generator (SoundFont)* | Generated music on General MIDI instruments. |
| *Generator (SID)* | Generated music on an emulated SID chip. |
| *Live MIDI (synth engines)* | What you play over USB MIDI, on the synthesizer. The status line says *Stopped*: that is normal. |
| *Live MIDI (SoundFont)* | The same, on a General MIDI font. |
| *Live MIDI (SID)* | The same, on the SID. |
| *Network (servers, radio)* | Internet radio and media servers. |
| *File* | A file from the card. |
| *Drum machine* | Sampled kits and patterns. |

### The status lines

With the menu closed, the bottom of the screen shows what plays, the load on each processor core, `late` (audio
blocks that came late: 0 is good) and the firmware version. The LCD's last row is the same in short: `c0` and `c1`
are the loads and `L` the late blocks.

### The Settings screen

| Setting | Values |
|---|---|
| *Display* | `auto` (default): goes blank when the processor is busy, so the sound comes first. `status`: works like `auto`. `on`: never blank, but the sound may drop out. `off`: blank until a key. |
| *Pause for menu* | Whether a file pauses while the menu is open: `off`, `when needed` (default), `always`. |
| *SoundFont voices* | 1–24 notes at once (default 12). The menu goes up to 32, but anything above 24 counts as 24. Lower it if a font crackles. |
| *Speaker* | `auto` (default: off while headphones are in), `on`, `off`. Fruit Jam only. |
| *SID chips* | 1 or 2. |
| *SID model* | 6581 or 8580. |
| *Morse* | `off`, `errors`, `changes` (default), `all`. |

These last until the board restarts. To keep Morse settings, see [section 12](#12-settings).

## 4. The generator

The generator composes complete tracks, one after another with no gap, in [32 styles](#generator-styles). Each track has a
new random seed, so you won't hear the same one twice unless you ask for it.

**The mood:**

| Control | Low | High |
|---|---|---|
| *Energy* | calm | driving |
| *Chaos (temperature)* | predictable | wild |
| *Darkness* | bright | dark |
| *Density* | sparse | busy |

Style, mood and tempo changes apply **from the next track**. To hear them sooner, choose *New track* (it starts at
the next bar). *Next section* jumps ahead within the track.

**Track ids.** Every track has an id, printed on the console:

```
g3 st=techno s=2a e=70 d=50 n=50 c=30 t=124-126
```

That is the generator version, style, seed, energy, darkness, density, chaos and tempo range. Type `gen` and the id
to hear the same track again, note for note:

```
gen g3 st=techno s=2a e=70 d=50 n=50 c=30 t=124-126
```

**Sampled drums.** *Generator (synth engines)* can play its drums on a sampled kit. Load a kit in the drum machine,
then switch the *Drums* row from `own` to the kit. On the console: `gen kit TR-909 JGB`, and `gen kit off` to go back.
If the kit lacks a sound, the nearest one it has is
used instead. The SoundFont and SID generators always use their own drums.

**Start it at power-up:** see [section 12](#12-settings).

### Generator styles

All 32, in the order the *Style* row shows them. The key is for track ids and settings. Each track picks its tempo from
the range, unless you set *Tempo*.

| | Style | Key | BPM |
|---|---|---|---|
| 1 | House | `house` | 120–126 |
| 2 | Techno | `techno` | 126–134 |
| 3 | Electro | `electro` | 100–125 |
| 4 | Trance | `trance` | 136–140 |
| 5 | Drum and bass | `dnb` | 170–176 |
| 6 | Breakbeat | `breakbeat` | 125–135 |
| 7 | Dubstep | `dubstep` | 138–142 |
| 8 | Synthwave | `synthwave` | 80–118 |
| 9 | Italo disco | `italo` | 120–135 |
| 10 | Acid | `acid` | 122–135 |
| 11 | Minimal | `minimal` | 96–144 |
| 12 | Ambient | `ambient` | 60–90 |
| 13 | Eurodance | `eurodance` | 130–142 |
| 14 | 80s pop | `pop80` | 100–124 |
| 15 | Chiptune | `chiptune` | 120–160 |
| 16 | Metal | `metal` | 96–200 |
| 17 | Cut-up | `cutup` | 92–120 |
| 18 | Jazz (nice) | `jazz` | 60–200 |
| 19 | Dub techno | `dubtechno` | 118–126 |
| 20 | UK garage | `garage` | 130–136 |
| 21 | Lo-fi hip-hop | `lofi` | 72–90 |
| 22 | Reggae and dub | `reggae` | 70–90 |
| 23 | Ska | `ska` | 110–180 |
| 24 | Funk and disco | `funk` | 105–125 |
| 25 | Berlin school | `berlin` | 90–130 |
| 26 | Blues and boogie | `blues` | 70–160 |
| 27 | Afrobeat, amapiano | `afro` | 100–118 |
| 28 | Salsa and samba | `latin` | 88–110 |
| 29 | Baroque | `baroque` | 72–104 |
| 30 | Trip-hop | `triphop` | 75–95 |
| 31 | Psytrance | `psytrance` | 140–148 |
| 32 | Jungle | `jungle` | 160–170 |

Styles with two names play one or the other, a whole track at a time. Ska, blues, salsa and baroque sound best
through a SoundFont.

## 5. SoundFonts

A SoundFont gives you General MIDI instruments: piano, strings, guitars, drum kits and so on.

- **Built in:** the `--sounds` firmware includes TimGM6mb. On a Pico it loads by itself when a source needs it. On the
  Fruit Jam it is the first entry in *SoundFont…*.
- **From the card (Fruit Jam):** put `.sf2` or `.sf3` files in `/synth/soundfonts/` and choose one in *SoundFont…*.
  For MIDI files and the generator, use a General MIDI font with at least 128 presets. Very large fonts work: the
  board loads only what each song needs. At power-up, if you haven't named a font, it looks for GeneralUser GS
  first, then other `.sf2` files, then `.sf3`.

*Off* in the list goes back to the synth engines.

## 6. The drum machine

Choose *Drum machine* as the source and select it. Anything else playing stops.

### Pick a kit

1. Go to *Kit* and change it. A `*` means the kit is shown but **not loaded yet**.
2. Select to load it. If a pattern is playing, the new kit comes in at the next downbeat.

Built-in kits come first, marked `(built in)`. On the LCD the mark is a `+`:

```
Drums            2/14
 Source   Drum machi~
>Kit      *+TR-909 J~
 Bank     Factory
 Pattern  (none)
 Chain    off
 Stopped
*:Blong next, C loads
```

The built-in kits are *TR-909 JGB*, *TR-808 Fischer*, *CR-78 oceansonmars* and *Oberheim DX oceansonmars*.

### Patterns

| Row | What it does |
|---|---|
| *Bank* | `Factory`, `User` (your saved patterns), or a bank file from the card. Select loads it. |
| *Pattern* | The next pattern starts when the current one ends. |
| *Chain* | Plays several patterns in order. `off` repeats one pattern. |
| *Tempo* | 60–200 BPM. Replaces the pattern's own tempo. |
| *Swing* | 50–75 %. Replaces the pattern's own swing. |

`dm tempo off` and `dm swing off` on the console go back to the patterns' own values.

### The grid editor

*Edit…* opens the pattern as a grid, with one row per drum and one column per step. It needs a keyboard. What you
change is heard straight away.

| Key | Does |
|---|---|
| arrows, **Tab** / **Shift+Tab** | move; next or previous 16 steps |
| **Enter** or **X** | hit on or off |
| **Shift+X**, **O** | accent, soft hit |
| **1**–**9** | how hard the hit is |
| **P** | chance of playing: 100, 75, 50, 25 % |
| **R** | repeats within the step: 1–4 |
| **,** **.** | play the hit earlier or later (**<** **>**: in finer steps) |
| **Backspace** or **Delete** | clear the step (with Shift: the whole row) |
| **M**, **S** | mute or solo the row |
| **+** **-** | pattern length, up to 64 steps |
| **Space** | start or stop |
| **PgUp** / **PgDn** | previous or next pattern |
| **Ctrl+N** | new pattern, a copy of this one |
| **Ctrl+C**, **Ctrl+V** | copy, paste a pattern |
| **[** **]** | tempo down or up by 1 (with Ctrl: by 5) |
| **{** **}** | swing down or up by 1 % |
| **T** | tap the tempo |
| **Z** | undo, up to 16 times |
| **F1**–**F12** | play the first 12 drums live (with Shift: accent) |
| **Shift+R** | record on or off: F1–F12 hits are written into the pattern |
| **Ctrl+S** | save as the *User* bank |
| **Escape** | back to the menu. It asks about unsaved changes |

Saving stops the drums for a moment (about 0.2 s).

On the GFX Pack the editor opens too, but its buttons can't move sideways. They are useful only for looking: A and B
move up and down, a long press of A or B changes the pattern, C switches a hit on or off, and D goes back.

### Pads

*Pads…* turns the computer keyboard into drum pads. Shift plays an accent, **Space** starts or stops the pattern,
and **Escape** goes back.

| Key | Z | X | C | V | B | N | M | , | . | / |
|---|---|---|---|---|---|---|---|---|---|---|
| Drum | kick | kick 2 | snare | snare 2 | rim | clap | closed hat | pedal hat | open hat | crash |

| Key | A | S | D | F | G | H | J | K | L | ; | ' |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Drum | ride | low tom | mid tom | high tom | high conga | low conga | cowbell | clave | shaker | tambourine | other |

Expect 12–25 ms between the key and the sound.

You can also play the kit from any MIDI device: USB MIDI **channel 10** plays it over the pattern. After you stop the
patterns (button 1 long, or `dm stop`) the pads keep working.

### Your own kits (Fruit Jam)

Put a folder of WAV files in `/synth/kits/`. The folder's name is the kit's name, and file names such as
`Kick01.wav` or `snare.wav` decide which drum each one is. A kit can hold up to 400 WAVs and 2 MB of samples; bigger
kits are shortened to fit. For full control, add a map file ([section 11](#11-the-microsd-card)).

For ready-made kits, run `dev/get-kits.sh` from this repository. It prepares the freely licensed TR-808, TR-909,
CR-78, Oberheim DX and TR-606 kits in `out/kits/`, with their maps, ready to copy to the card.

## 7. Playing files

*Fruit Jam only.* Choose *Play a file…*.

| Type | Files | Plays through |
|---|---|---|
| MIDI | `.mid` `.midi` `.smf` | the loaded SoundFont, or the synth engines without one |
| Tracker modules | `.mod` `.s3m` `.xm` `.it` | their own samples |
| SID tunes | `.sid` | the SID chip |
| Audio | `.mp3` `.m4a` `.m4b` `.mp4` `.aac` `.ogg` `.flac` `.wav` `.aif` `.aiff` `.aifc` | — |

- **Archives:** `.zip`, `.tgz` and `.gz` files open like folders. Everything but MP3 can be played from inside them.
- Lists show 128 entries at a time. Keep going down for more.
- While a music file (MP3, AAC, Ogg, FLAC, WAV) plays from the card, stop it before you browse the card again.
- Ogg files in stereo can stutter. If one does, use an MP3 or FLAC of it.
- `.m4a` files hold AAC or Apple Lossless sound; both play. Files bought with copy protection don't. HE-AAC plays in
  full, HE-AAC v2 in mono. HE-AAC in stereo takes nearly all the processor has: a short gap may be heard now and then.
- FLAC files can have up to 24 bits, and WAV and AIFF files up to 32. Any sample rate is converted to 48 kHz. With more than two
  channels, you hear the first two.
- WAV files must be uncompressed (or A-law or µ-law).
- File names over 48 characters can't be opened from the menu.

## 8. Network audio

The board plays internet radio and music from media servers (UPnP/DLNA) on your network. It plays
**MP3, AAC (`.m4a`, `.aac`), FLAC, Apple Lossless, WAV and AIFF over `http://`**, and on the Fruit Jam over `https://`
too. Ogg streams don't work. HLS stations (addresses ending in `.m3u8`) work if they send plain AAC or MP3: not
encrypted ones, nor those in MP4 pieces.

About seventy stations are built in: the BBC's, NTS, Radio Paradise, FIP, KEXP, SomaFM and others, under *Internet
radio* once the board is on the network. On a Pico the few that need `https://` are left out. Your own stations, set as
below, come first. If a built-in station no longer plays, its address has probably changed: look up the new one and set
it as your own. The BBC's are the streams it offers worldwide, so a programme it may not send abroad (some sport) can be
missing.

### Set up Wi-Fi

**With a card:** add this to `/synth.json` and restart:

```json
{
  "wifi":  { "ssid": "YOUR-NETWORK", "password": "YOUR-PASSWORD" },
  "radio": [ { "name": "Groove Salad", "url": "http://ice1.somafm.com/groovesalad-128-mp3" } ]
}
```

**Without a card:** type this on the [serial console](#14-the-serial-console):

```
config set wifi.ssid YOUR-NETWORK
config set wifi.password YOUR-PASSWORD
config set radio.1 http://ice1.somafm.com/groovesalad-128-mp3 Groove Salad
config save
wifi join
```

You can add up to 16 stations: `radio.2`, `radio.3` and so on. The board joins the network the first time it needs it,
so `wifi` says *not joined* until then.

### Listen

Select *Network (servers, radio)*.
- **Internet radio** lists your stations, then the built-in ones. The status line shows what's on.
- **Your media servers** are listed by name. Open folders as on the card. When a track ends, the next one in its
  folder plays. Items in other formats are grey. When a server offers a track as MP3 and as something else, the board
  takes the MP3.

FLAC and WAV files need a much faster connection than MP3 (about 100 KB a second for a CD's FLAC, 180 KB for its
WAV). The Fruit Jam's Wi-Fi may be too slow for them: if a track keeps pausing, play it from the card.

If the list is empty, it says why: no Wi-Fi on the board, not set up, not joined, or no servers and stations found.

On the Fruit Jam, stations of 128 kbps work best: at 256 or 320 kbps, distant ones may pause. A slow stream goes quiet while it catches up. A dropped connection is tried once more, and a stream that gives no
sound for 60 seconds is stopped. **Space**, or **C** held, stops it,
and plays the last station or track again from its beginning (there is no pause).

## 9. Playing it over USB MIDI

Connect the board to a computer. It appears as a MIDI device called **pico2plus-synth**, with no driver. The Fruit
Jam's USB-A ports take a computer keyboard, not a MIDI keyboard: connect that to the computer and send its notes on.

| Source | How it responds |
|---|---|
| *Live MIDI (synth engines)* | 8 parts, each on its own channel, with up to 8 notes at once. |
| *Live MIDI (SoundFont)* | A General MIDI synth. Channel 10 is drums. |
| *Live MIDI (SID)* | The SID chip. Channels 1–5 play its voices (1–2 with one chip), and channel 10 is drums. |
| *Drum machine* | Channel 10 plays the kit. |

**Controllers on the synth engines:**

| CC | Controls | CC | Controls |
|---|---|---|---|
| 1 | modulation (vibrato) | 73 | attack |
| 7 | volume | 74 | filter cutoff |
| 10 | pan | 75 | decay |
| 11 | expression | 76, 77 | vibrato speed, depth |
| 64 | sustain pedal | 91 | reverb |
| 71 | filter resonance | 93 | chorus |
| 72 | release | 94 | delay |

Pitch bend and aftertouch work too. A program change picks a [factory patch](#factory-patches), whatever bank you
send; load your own patches with the `patch` command. Every other parameter is an NRPN: see [PARAMS.md](PARAMS.md).
SysEx is ignored in 1.0.

**Clock:** `clock on` sends MIDI clock while the generator or drum machine plays. `follow on` makes the board follow
the computer's clock.

## 10. Saving your work

Everything is saved in the board's own memory, never on the card. It survives power cuts and new firmware.

| What | How to save | How to load |
|---|---|---|
| A patch (one sound) | `save <part> <bank> <slot>` | `patch <part> <bank> <slot>` |
| A multi (all 8 parts and the effects) | `multi save <n>` | `multi load <n>` |
| Drum patterns | **Ctrl+S** in the grid editor, or `dm save` | the *Bank* row: `User` |
| Settings | `config save` | at every start |

- Parts are 1–8. Banks 0–3 are yours, with slots 0–127. Bank 4 is the factory bank, and can't be changed.
- You have 16 multis, 0–15. The four factory ones load with `multi load f0` to `multi load f3`.
- **The multi you used last comes back at power-up.** `multi delete <n>` empties a slot; if that was the last one
  used, nothing is restored.
- There is one *User* drum bank. Saving replaces it.

## 11. The microSD card

*Fruit Jam only.* FAT and exFAT cards both work. The board never writes to the card. Everything is optional:

```
/synth.json              settings
/synth/
  soundfonts/            .sf2 and .sf3 fonts
  midi/  mods/  sid/     any folders you like for music
  kits/                  drum kits: a folder of WAVs each, or zips
    maps/<kit>.json      kit maps: which WAV is which drum
  patterns/*.json        drum pattern banks
```

The formats of kit maps and pattern banks are in [SPEC.md](SPEC.md) §16.3 and §16.6.

**Copy files without taking the card out:**
1. Double-press **button 1**, or type `usb on`. The card appears on your computer as a drive.
2. Copy your files.
3. Eject the drive on the computer. The board takes the card back.

Don't reset the board while the computer is writing.

**Take the card out:** choose *Eject the card* first.

## 12. Settings

Settings are read at power-up: from `/synth.json` if the card has one, otherwise from the board's memory. All are
optional.

```json
{
  "wifi":  { "ssid": "YOUR-NETWORK", "password": "YOUR-PASSWORD" },
  "start": { "source": "generator", "set": "font", "style": "house" },
  "radio": [ { "name": "Groove Salad", "url": "http://ice1.somafm.com/groovesalad-128-mp3" } ],
  "drums": { "kit": "TR-909 JGB", "bank": "User" },
  "morse": { "wpm": 12, "send": "changes", "repeat": 60 }
}
```

| In `/synth.json` | On the console | Meaning |
|---|---|---|
| `wifi` | `wifi.ssid`, `wifi.password` | Your network. The password is never shown. |
| `start` → `source` | `start.source` | What starts at power-up: `generator`, `live` or `drums`. Leave it out and nothing starts. |
| `start` → `set` | `start.set` | What it plays on: `engines`, `font` or `sid`. |
| `start` → `style` | `start.style` | A [generator style](#generator-styles), by its key. |
| `start` → `font` | `start.font` | A font's path on the card, or `builtin`. Left out: the first suitable font. |
| `start` → `drums` | `start.drums` | `kit`: the generator's drums use the sampled kit below. |
| `radio` | `radio.1`, `radio.2` … | Stations. On the console: the URL, then the name. The URL is left out to remove one. |
| `drums` | `drums.kit`, `drums.bank` | The drum machine's first kit and bank. `User` is your saved bank. |
| `morse` → `wpm` | `morse.wpm` | Speed, 8–25 words a minute. |
| `morse` → `send` | `morse.send` | `off`, `errors`, `changes` or `all`. |
| `morse` → `repeat` | `morse.repeat` | Seconds before the status is sent again, 0 (never) to 3600. |
| — | `board`, `packs` | Override the board detection (below). |

**On the console:** `config` shows everything, `config set <key> <value>` changes one, `config save` keeps the
changes and `config clear` forgets them.

**Example: start generated music on the Pico at power-up**, through the built-in font:

```
config set start.source generator
config set start.set font
config save
```

**If the board guesses itself wrong**, tell it. `board` is `auto`, `fruitjam`, `pico-plus2` or `pico-plus2-w`.
`packs` is `auto`, `none`, `audio`, `gfx` or `audio,gfx`. Then `config save` and restart. `version` shows what it
found.

## 13. Lights and Morse code

### NeoPixels (Fruit Jam)

| Pixel | Shows |
|---|---|
| 1–4 | Notes on parts 1–4. |
| 1–4, with the generator | The beat, in the section's colour: intro blue, build yellow, drop red, breakdown purple, groove orange, outro green. After a button press they show the new energy or style for a second. |
| 1–4, with the drum machine | The beat, in white. |
| 1, at start-up | The sound chip: blue, then green when it's ready. If it stays yellow, magenta or red, there is no sound. |
| 5 | Processor load: green, amber, red. Red for 2 seconds after the sound drops out. |

### Morse code

The board sends its status in Morse, so you can use it without a screen: on the Fruit Jam's red LED, or the Pico's
own LED. Between messages the light blips every 2 seconds.

| Sent | Means |
|---|---|
| `GE` `GF` `GS` | generator on the engines, font, SID |
| `LF` `LS` | live MIDI on the font, SID |
| `P` | playing a file |
| `D` | drum machine |
| `N` `R` | network, radio |
| `U` | the card is lent to the computer |
| `I` | nothing is playing, or live MIDI on the engines |
| a name | the style, font, file or station |
| `ERR NOSD`, `ERR SD` | no card, or the card doesn't answer |
| `ERR NOFONT` | no font loaded |
| `ERR WIFI` | Wi-Fi or a stream failed |
| `ERR CRASH` | the board restarted after a crash |
| `ERR CODEC`, `ERR PSRAM` | the sound chip or extra memory didn't start |

It repeats after a minute with no change. On the console, `morse` sends it now, `morse off` silences it and
`morse wpm 15` sets the speed.

#### How to read it

Each letter is a set of short and long flashes:

- **●** is a short flash.
- **▬** is a long flash, three times as long.
- A short pause separates letters, and a longer one separates words.

At the normal speed (12 words a minute) a short flash lasts 0.08 seconds and a long one 0.24. The pause between letters
is 0.4 seconds, and between words 0.9.

| | Flashes | | Flashes |
|---|---|---|---|
| **A** | ● ▬ | **N** | ▬ ● |
| **B** | ▬ ● ● ● | **O** | ▬ ▬ ▬ |
| **C** | ▬ ● ▬ ● | **P** | ● ▬ ▬ ● |
| **D** | ▬ ● ● | **Q** | ▬ ▬ ● ▬ |
| **E** | ● | **R** | ● ▬ ● |
| **F** | ● ● ▬ ● | **S** | ● ● ● |
| **G** | ▬ ▬ ● | **T** | ▬ |
| **H** | ● ● ● ● | **U** | ● ● ▬ |
| **I** | ● ● | **V** | ● ● ● ▬ |
| **J** | ● ▬ ▬ ▬ | **W** | ● ▬ ▬ |
| **K** | ▬ ● ▬ | **X** | ▬ ● ● ▬ |
| **L** | ● ▬ ● ● | **Y** | ▬ ● ▬ ▬ |
| **M** | ▬ ▬ | **Z** | ▬ ▬ ● ● |

| | Flashes | | Flashes |
|---|---|---|---|
| **0** | ▬ ▬ ▬ ▬ ▬ | **5** | ● ● ● ● ● |
| **1** | ● ▬ ▬ ▬ ▬ | **6** | ▬ ● ● ● ● |
| **2** | ● ● ▬ ▬ ▬ | **7** | ▬ ▬ ● ● ● |
| **3** | ● ● ● ▬ ▬ | **8** | ▬ ▬ ▬ ● ● |
| **4** | ● ● ● ● ▬ | **9** | ▬ ▬ ▬ ▬ ● |

**Example:** `GE` (the generator on the synth engines) is long long short, a pause, then one short flash:
▬ ▬ ● &nbsp; ●

**The codes you'll see most:**

| Code | Flashes | Means |
|---|---|---|
| `GE` | ▬ ▬ ● &nbsp; ● | generator, engines |
| `GF` | ▬ ▬ ● &nbsp; ● ● ▬ ● | generator, SoundFont |
| `GS` | ▬ ▬ ● &nbsp; ● ● ● | generator, SID |
| `LF` | ● ▬ ● ● &nbsp; ● ● ▬ ● | live MIDI, SoundFont |
| `LS` | ● ▬ ● ● &nbsp; ● ● ● | live MIDI, SID |
| `P` | ● ▬ ▬ ● | playing a file |
| `D` | ▬ ● ● | drum machine |
| `N` | ▬ ● | network |
| `R` | ● ▬ ● | radio |
| `U` | ● ● ▬ | card lent to the computer |
| `I` | ● ● | idle, or live MIDI on the engines |
| `ERR` | ● &nbsp; ● ▬ ● &nbsp; ● ▬ ● | something is wrong: the next word says what |

**Tips:**

- **You don't need to learn it all.** The first word is normally what the board is doing, or `ERR`. The style or file name
  comes after it.
- **To hear it again**, press E on the GFX Pack, or hold button 3 on the Fruit Jam while the generator is off.
- **Too fast?** Hold E to send it slowly once, or type `morse wpm 8`. Mostly the pauses get longer, so each letter is easier to pick out.
- A single very short blip every 2 seconds isn't a letter. It only shows the board is running.

## 14. The serial console

Every board can be controlled by typing commands on a computer. The USB cable you use for power and MIDI also carries
a serial port, so there is nothing extra to connect. On a Pico without a screen, this is the main way to control it.

**Connect:**

| Computer | Port | How |
|---|---|---|
| Windows | `COM3` or similar (see Device Manager, *Ports*) | PuTTY: *Serial*, then under *Terminal* set *Local echo* and *Local line editing* to *Force on* |
| Linux | `/dev/ttyACM0` | any serial terminal, such as `screen /dev/ttyACM0` |
| macOS | `/dev/cu.usbmodem…` | the same |
| Any, with the Arduino IDE | pick it under *Port* | the Serial Monitor, with *New Line* |
| Linux, macOS or WSL2, from this repository | found for you | `dev/serial.sh ask "version"` |

Any speed works. Type a command and press Enter. `version` is a good first test and `help` lists every command. Errors
start with `err`.

The board doesn't show what you type and has no Backspace, so a terminal that lets you edit a line before sending it is
easiest. Others, such as `screen`, work too: just type carefully.

**`b` and Enter restarts the board into BOOT mode**, ready for new firmware. Press Reset to come back.

Only one program can use the port at a time: close the terminal before you run `dev/flash.sh`.

| Area | Commands |
|---|---|
| Play | `gen` (**starts a new random track**), `gen <track id>`, `gen stop`, `gen kit on\|off\|<kit>`, `stop`, `panic` |
| While generating | `next` (new track), `section`, `style`, `energy`, `tempo <40-240>`, `len <bars>` (length of new tracks; 0: whole tracks), `hash` |
| Files | `ls [folder]`, `play <file>`, `play http://…`, `eject`, `usb on\|off`, `crc <file>` |
| SoundFont | `sf [path]`, `sf builtin`, `sf off`, `sf status`, `sf live`, `sf gen on\|off`, `sf voices <n>` |
| SID | `sid`, `sid live`, `sid gen on\|off`, `sid midi on\|off`, `sid chips 1\|2`, `sid model 6581\|8580` |
| Drums | `dm` (status), `dm kits`, `dm kit <name>`, `dm bank <file>\|factory\|user`, `dm pat <n>`, `dm chain <n>\|off`, `dm tempo <n>\|off`, `dm swing <n>\|off`, `dm start`, `dm stop`, `dm next`, `dm fill`, `dm edit`, `dm pads`, `dm save`, `dm map <kit>` |
| Sounds | `patch <part> <bank> <slot>`, `save <part> <bank> <slot>`, `multi load [f]<n>`, `multi save <n>`, `multi delete <n>`, `multi list` |
| Network | `wifi`, `wifi scan`, `wifi join`, `wifi off`, `radio [n\|name]`, `net`, `net ls <folder>`, `net play <track>`, `net next`, `net stats` |
| Settings | `config`, `config get <key>`, `config set <key> <value>`, `config save`, `config clear` |
| MIDI | `clock on\|off`, `follow on\|off` |
| Show | `version`, `stats on\|off`, `display on\|off\|auto\|status`, `morse …`, `spk auto\|on\|off` |
| Keyboard | `key <name>…` sends menu keys: `key up down enter`. `keys stats` shows the USB keyboard. |
| System | `crash` (the last crash), `crash clear`, `b` (restart into BOOT mode), and `sd`, `psram`, `stack`, `overlay`, `gpio`, `codec` for diagnosis |

On the Fruit Jam, where a kit is both on the card and built in, `dm kit <name>` loads the card's. Add `(built in)` to
the name for the other.

## 15. Troubleshooting

| Problem | Try |
|---|---|
| No sound | Fruit Jam: is pixel 1 green at start-up? Try `spk on`, or unplug the headphones to hear the speaker. Pico: let go of E, which mutes. |
| Clicks or dropouts | Set *Display* to `auto` and lower *SoundFont voices*. |
| A click as a new generated track starts, with a sampled kit on its drums | A known issue in 1.0. Set the *Drums* row to `own` to avoid it. |
| *SoundFont* says `(none)`, or there are no kits | There is no card and the firmware is the one without sounds. Build and install `pico2plus-synth-sounds.uf2` ([README](../README.md#built-in-sounds)). |
| The *Kit* row changes but the sound doesn't | Select to load the kit shown. |
| I changed *Source* and nothing happened | Select to start it. |
| The keyboard does nothing | Plug it straight into the board, not through a hub. Keyboards with a hub inside don't work. If it stops, wait a few seconds: the board reconnects it. If it doesn't come back, unplug it and plug it in again. |
| Wi-Fi or radio doesn't work | `wifi` shows the state, `wifi scan` the networks. Check the name and password. On the Fruit Jam, the Wi-Fi chip needs Adafruit's AirLift firmware (nina-fw 3.x). |
| A station won't play | It must be an MP3, AAC or FLAC stream, or an HLS one of plain AAC or MP3. A Pico plays `http://` addresses only. |
| A media server's folder shows no files | Try another of its views: some list only folders. |
| `version` says `board unknown` | Unplug the board for a few seconds and try again. If it stays, install that board's own UF2. |
| The board hangs or crashes at start | Fruit Jam: hold button 3 at power-up to skip the settings. `crash` shows what happened. After three crashes in a row the board goes into BOOT mode, ready for new firmware. |

## 16. Reference: patches and patterns

### Factory patches

Load one with `patch <part> 4 <slot>`, for example `patch 1 4 8` for FM E-Piano. On the Fruit Jam, buttons 2 and 3
step through them when nothing is generating.

| Slot | Patch | Slot | Patch | Slot | Patch | Slot | Patch |
|---|---|---|---|---|---|---|---|
| 0 | Sub Bass | 11 | FM Brass | 22 | Hollow Strings | 33 | 808-style kit |
| 1 | Saw Lead | 12 | FM Organ | 23 | Noise Texture | 34 | 909-style kit |
| 2 | Warm Pad | 13 | Metal Perc | 24 | Acid Bass | 35 | 606-style kit |
| 3 | Pluck | 14 | FM Pad | 25 | Supersaw | 36 | CR-78-style kit |
| 4 | Brass | 15 | FM Lead | 26 | Reese Bass | 37 | Dub Chord |
| 5 | Strings | 16 | Morph Lead | 27 | FM Pluck | 38 | Lo-fi Keys |
| 6 | Sync Lead | 17 | Vowel Pad | 28 | Deep FM Bass | 39 | Garage Organ |
| 7 | Noise Sweep | 18 | Sweep Bass | 29 | Glass Pad | 40 | Garage Keys |
| 8 | FM E-Piano | 19 | Drawbar Organ | 30 | Arp Keys | | |
| 9 | FM Bell | 20 | Growl | 31 | Evolving Pad | | |
| 10 | FM Bass | 21 | Bright Keys | 32 | Drum Kit | | |

### Factory multis

| Load with | Name |
|---|---|
| `multi load f0` | Club Starter |
| `multi load f1` | Ambient |
| `multi load f2` | Keys Split |
| `multi load f3` | Layered Lead |

### Factory drum patterns

| No. | Pattern | No. | Pattern | No. | Pattern |
|---|---|---|---|---|---|
| 1 | House 1 | 13 | Hip-hop 3 (lazy) | 25 | New wave 2 (post-punk) |
| 2 | House 2 (deep) | 14 | Breakbeat 1 | 26 | Funk 1 |
| 3 | House 3 (jack) | 15 | Breakbeat 2 (big beat) | 27 | Funk 2 |
| 4 | Techno 1 | 16 | Garage (2-step) | 28 | Bossa |
| 5 | Techno 2 (Detroit) | 17 | Garage (4x4 skip) | 29 | Afro 6/8 |
| 6 | Techno 3 (warehouse) | 18 | Drum & bass 1 | 30 | 6/8 Ballad |
| 7 | Electro 1 | 19 | Drum & bass 2 (roller) | 31 | Fill 1 (snare roll) |
| 8 | Electro 2 (robot) | 20 | Synth-pop 1 | 32 | Fill 2 (toms) |
| 9 | Miami bass 1 | 21 | Synth-pop 2 | 33 | Fill 3 (clap build) |
| 10 | Miami bass 2 | 22 | Italo 1 | 34 | Fill 4 (stop) |
| 11 | Hip-hop 1 (boom bap) | 23 | Italo 2 | | |
| 12 | Hip-hop 2 | 24 | New wave 1 | | |

Chains: 1 House set, 2 Techno set, 3 Electro set, 4 Breaks set.

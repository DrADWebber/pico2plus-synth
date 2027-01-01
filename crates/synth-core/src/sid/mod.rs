// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! C64 SID tunes (PLAN M8.6, REQ ENG-11): PSID/RSID files, a 6502 to run them ([`cpu`]) and the SID chip
//! ([`chip`]). The tune's play routine runs once a frame (50 Hz PAL, 60 Hz NTSC, or the CIA timer when its speed bit
//! says so); its SID writes are kept with their cycle in the frame and applied at the matching sample.
//!
//! On the board core 0 runs the CPU (the C64's 64 KB live in PSRAM) and core 1 renders the chip (SPEC §3.6); on the
//! PC [`SidPlayer`] does both.

pub mod chip;
pub mod cpu;
pub mod patch;
pub mod synth;

use chip::{Model, NTSC_HZ, PAL_HZ, Sid};
use cpu::{Bus, Cpu};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidError {
    /// Not a PSID/RSID file, or a malformed header.
    NotSid,
    /// The tune doesn't fit in memory at its load address.
    TooBig,
}

/// A parsed .sid file.
#[derive(Clone, Copy, Debug)]
pub struct SidFile<'a> {
    /// The C64 code and data, loaded at `load`.
    pub payload: &'a [u8],
    pub load: u16,
    pub init: u16,
    pub play: u16,
    pub songs: u16,
    pub start_song: u16,
    /// Bit n set: song n+1 is timed by the CIA, not the frame (songs past 32 share bit 31).
    pub speed: u32,
    pub rsid: bool,
    pub ntsc: bool,
    pub model: Model,
    pub name: [u8; 32],
    pub author: [u8; 32],
    pub released: [u8; 32],
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

impl<'a> SidFile<'a> {
    pub fn parse(data: &'a [u8]) -> Result<SidFile<'a>, SidError> {
        let rsid = match data.get(..4) {
            Some(b"PSID") => false,
            Some(b"RSID") => true,
            _ => return Err(SidError::NotSid),
        };
        let version = be16(data, 4).ok_or(SidError::NotSid)?;
        let offset = usize::from(be16(data, 6).ok_or(SidError::NotSid)?);
        if !(1..=4).contains(&version) || offset < 0x76 {
            return Err(SidError::NotSid);
        }
        let speed = data
            .get(0x12..0x16)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or(SidError::NotSid)?;
        let text = |at: usize| {
            let mut t = [0u8; 32];
            if let Some(src) = data.get(at..at + 32) {
                t.copy_from_slice(src);
            }
            t
        };
        let flags = if version >= 2 { be16(data, 0x76).unwrap_or(0) } else { 0 };
        let mut load = be16(data, 8).ok_or(SidError::NotSid)?;
        let mut payload = data.get(offset..).ok_or(SidError::NotSid)?;
        if load == 0 {
            // The load address is the payload's first two bytes (little-endian, as in a C64 .prg).
            let (&lo, &hi) = (
                payload.first().ok_or(SidError::NotSid)?,
                payload.get(1).ok_or(SidError::NotSid)?,
            );
            load = u16::from_le_bytes([lo, hi]);
            payload = payload.get(2..).unwrap_or(&[]);
        }
        let songs = be16(data, 0x0E).ok_or(SidError::NotSid)?.max(1);
        let init = be16(data, 0x0A).ok_or(SidError::NotSid)?;
        Ok(SidFile {
            payload,
            load,
            init: if init == 0 { load } else { init },
            play: be16(data, 0x0C).ok_or(SidError::NotSid)?,
            songs,
            start_song: be16(data, 0x10).ok_or(SidError::NotSid)?.clamp(1, songs),
            speed,
            rsid,
            ntsc: (flags >> 2) & 3 == 2,
            model: if (flags >> 4) & 3 == 2 {
                Model::Mos8580
            } else {
                Model::Mos6581
            },
            name: text(0x16),
            author: text(0x36),
            released: text(0x56),
        })
    }
}

/// The gain the players (`synth-host sid`, the board) render at: the chip at gain 1 plays at a reference
/// emulator's level (peaks of real tunes up to ~0.7), so +3 dB; the chip's soft limit takes the rare louder peak.
pub const PLAY_GAIN: f32 = 1.4;

/// SID writes a frame's buffer should hold (a busy tune writes ~25–100; more are dropped).
pub const MAX_WRITES: usize = 512;

/// One SID write: (cycle in the frame, register, value).
pub type Write = (u32, u8, u8);

/// The C64 as the tune sees it: RAM, the SID at $D400 (while I/O is banked in), CIA 1's timer A latch.
pub struct C64<'m> {
    pub ram: &'m mut [u8],
    /// The CPU's cycle in the current frame (set before each instruction).
    pub now: u32,
    /// SID writes this frame (the caller's buffer, [`MAX_WRITES`] long: on the board it lives in the PSRAM with the
    /// RAM).
    pub writes: &'m mut [Write],
    pub n_writes: usize,
    /// Reads of $D41B/$D41C see the chip's voice 3 as of the frame's start.
    osc3: u8,
    env3: u8,
    cia_latch: u16,
}

impl C64<'_> {
    /// I/O at $D000 (the CPU port at $01: CHAREN with LORAM or HIRAM).
    fn io(&self) -> bool {
        matches!(self.ram.get(1).copied().unwrap_or(0x37) & 7, 5..=7)
    }
}

impl Bus for C64<'_> {
    fn read(&mut self, addr: u16) -> u8 {
        if (0xD400..0xD800).contains(&addr) && self.io() {
            return match addr & 0x1F {
                0x1B => self.osc3,
                0x1C => self.env3,
                _ => 0,
            };
        }
        if (addr == 0xDC04 || addr == 0xDC05) && self.io() {
            return if addr == 0xDC04 {
                self.cia_latch as u8
            } else {
                (self.cia_latch >> 8) as u8
            };
        }
        self.ram.get(usize::from(addr)).copied().unwrap_or(0)
    }

    fn write(&mut self, addr: u16, value: u8) {
        if (0xD400..0xD800).contains(&addr) && self.io() {
            if let Some(w) = self.writes.get_mut(self.n_writes) {
                *w = (self.now, (addr & 0x1F) as u8, value);
                self.n_writes += 1;
            }
            return;
        }
        if (addr == 0xDC04 || addr == 0xDC05) && self.io() {
            self.cia_latch = if addr == 0xDC04 {
                (self.cia_latch & 0xFF00) | u16::from(value)
            } else {
                (self.cia_latch & 0x00FF) | u16::from(value) << 8
            };
            return;
        }
        if let Some(b) = self.ram.get_mut(usize::from(addr)) {
            *b = value;
        }
    }
}

/// Where a called routine returns to (an address the tune never runs: we stop when the PC gets there).
const SENTINEL: u16 = 0xFFF0;
/// The KERNAL's interrupt exits: restore Y, X, A, then RTI (we have no ROM, so a stub in RAM).
const KERNAL_EXITS: [u16; 2] = [0xEA31, 0xEA81];
/// Cycles a routine may run at most (a stuck tune must not hang the player): init 2 s, play a frame's worth.
const INIT_CAP: u64 = 2_000_000;
const PLAY_CAP: u64 = 40_000;

/// A tune playing.
pub struct SidPlayer<'m> {
    pub cpu: Cpu,
    pub c64: C64<'m>,
    pub sid: Sid,
    play: u16,
    cia_timed: bool,
    ntsc: bool,
    clocks_per_sample: f32,
    /// Samples left in the current frame, and its fraction carried.
    left: u32,
    carry: f32,
    /// The frame's writes not yet applied (index into `c64.writes`), and the frame's samples so far.
    next_write: usize,
    frame_pos: u32,
    /// A routine didn't return within its cap (the tune is stuck or not a player we can run).
    pub stuck: u32,
    /// Frames played (calls of the play routine or interrupts).
    pub frames: u32,
}

impl<'m> SidPlayer<'m> {
    /// Loads `file` into `ram` (64 KB), runs its init for `song` (1-based; 0 = the file's start song). `writes` holds a
    /// frame's SID writes ([`MAX_WRITES`] long; must not be empty).
    pub fn new(file: &SidFile<'_>, ram: &'m mut [u8], writes: &'m mut [Write], song: u16) -> Result<Self, SidError> {
        let end = usize::from(file.load) + file.payload.len();
        if ram.len() < 0x10000 || end > 0x10000 || writes.is_empty() {
            return Err(SidError::TooBig);
        }
        ram.fill(0);
        if let Some(dst) = ram.get_mut(usize::from(file.load)..end) {
            dst.copy_from_slice(file.payload);
        }
        // The CPU port: BASIC, KERNAL and I/O in (all RAM here; only I/O matters).
        ram[1] = 0x37;
        for exit in KERNAL_EXITS {
            let a = usize::from(exit);
            ram[a..a + 6].copy_from_slice(&[0x68, 0xA8, 0x68, 0xAA, 0x68, 0x40]); // PLA TAY PLA TAX PLA RTI
        }
        let song = if song == 0 {
            file.start_song
        } else {
            song.min(file.songs)
        };
        let bit = u32::from(song - 1).min(31);
        let clock = if file.ntsc { NTSC_HZ } else { PAL_HZ };
        let mut p = SidPlayer {
            cpu: Cpu::new(),
            c64: C64 {
                ram,
                now: 0,
                writes,
                n_writes: 0,
                osc3: 0,
                env3: 0,
                cia_latch: 0,
            },
            sid: Sid::new(file.model, clock),
            play: file.play,
            cia_timed: file.rsid || file.speed & (1 << bit) != 0,
            ntsc: file.ntsc,
            clocks_per_sample: clock / crate::SAMPLE_RATE,
            left: 0,
            carry: 0.0,
            next_write: 0,
            frame_pos: 0,
            stuck: 0,
            frames: 0,
        };
        p.cpu.a = (song - 1) as u8;
        p.call(file.init, INIT_CAP);
        // Init's SID writes take effect at once.
        for i in 0..p.c64.n_writes {
            if let Some(&(_, r, v)) = p.c64.writes.get(i) {
                p.sid.write(r, v);
            }
        }
        p.c64.n_writes = 0;
        Ok(p)
    }

    /// Runs the routine at `addr` until it returns (to the sentinel), at most `cap` cycles.
    fn call(&mut self, addr: u16, cap: u64) {
        let ret = SENTINEL.wrapping_sub(1);
        self.cpu.push(&mut self.c64, (ret >> 8) as u8);
        self.cpu.push(&mut self.c64, ret as u8);
        self.cpu.pc = addr;
        self.run(cap);
    }

    /// An interrupt into the tune's handler: through the KERNAL's vector at $0314 (it saves A, X, Y and ends with
    /// a jump to $EA31) while the KERNAL is banked in, else the hardware vector at $FFFE (ends with RTI).
    fn interrupt(&mut self, cap: u64) {
        let kernal = self.c64.ram.get(1).copied().unwrap_or(0) & 2 != 0;
        self.cpu.push(&mut self.c64, (SENTINEL >> 8) as u8);
        self.cpu.push(&mut self.c64, SENTINEL as u8);
        self.cpu.push(&mut self.c64, self.cpu.p & !0x10);
        let vector = if kernal {
            self.cpu.push(&mut self.c64, self.cpu.a);
            self.cpu.push(&mut self.c64, self.cpu.x);
            self.cpu.push(&mut self.c64, self.cpu.y);
            0x0314
        } else {
            0xFFFE
        };
        let lo = self.c64.read(vector);
        let hi = self.c64.read(vector + 1);
        self.cpu.pc = u16::from_le_bytes([lo, hi]);
        self.cpu.p |= 0x04;
        self.run(cap);
    }

    fn run(&mut self, cap: u64) {
        let start = self.cpu.cycles;
        while self.cpu.pc != SENTINEL {
            if self.cpu.cycles - start > cap {
                self.stuck = self.stuck.saturating_add(1);
                self.cpu.s = 0xFF;
                return;
            }
            self.c64.now = (self.cpu.cycles - start) as u32;
            self.cpu.step(&mut self.c64);
        }
    }

    /// C64 clocks per frame: the CIA timer's latch (set by the tune), or the video frame.
    fn frame_cycles(&self) -> u32 {
        if self.cia_timed && self.c64.cia_latch > 0 {
            u32::from(self.c64.cia_latch) + 1
        } else if self.ntsc {
            17_045
        } else {
            19_656 // 312 lines × 63 cycles
        }
    }

    fn start_frame(&mut self) {
        self.frames = self.frames.wrapping_add(1);
        self.c64.n_writes = 0;
        self.c64.osc3 = self.sid.read(0x1B);
        self.c64.env3 = self.sid.read(0x1C);
        self.cpu.s = 0xFF;
        if self.play == 0 {
            self.interrupt(PLAY_CAP);
        } else {
            self.call(self.play, PLAY_CAP);
        }
        let samples = self.frame_cycles() as f32 / self.clocks_per_sample + self.carry;
        self.left = samples as u32;
        self.carry = samples - self.left as f32;
        self.next_write = 0;
        self.frame_pos = 0;
    }

    /// Renders `left.len()` samples (added to both channels).
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32], gain: f32) {
        let mut i = 0;
        while i < left.len() {
            if self.left == 0 {
                self.start_frame();
                if self.left == 0 {
                    self.left = 1;
                }
            }
            // Writes due by now.
            while self.next_write < self.c64.n_writes {
                let Some(&(cycle, r, v)) = self.c64.writes.get(self.next_write) else {
                    break;
                };
                if (cycle as f32 / self.clocks_per_sample) as u32 > self.frame_pos {
                    break;
                }
                self.sid.write(r, v);
                self.next_write += 1;
            }
            // Up to the next write, the frame's end or the buffer's end.
            let next_at = self
                .c64
                .writes
                .get(self.next_write)
                .filter(|_| self.next_write < self.c64.n_writes)
                .map_or(u32::MAX, |w| (w.0 as f32 / self.clocks_per_sample) as u32);
            let n = (left.len() - i)
                .min(self.left as usize)
                .min(next_at.saturating_sub(self.frame_pos).max(1) as usize);
            if let (Some(l), Some(r)) = (left.get_mut(i..i + n), right.get_mut(i..i + n)) {
                self.sid.render(l, r, gain);
            }
            i += n;
            self.left -= n as u32;
            self.frame_pos += n as u32;
        }
    }

    /// Frames per second the tune is called at.
    pub fn frame_hz(&self) -> f32 {
        let clock = if self.ntsc { NTSC_HZ } else { PAL_HZ };
        clock / self.frame_cycles() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PSID v2 file: header fields, then `code` loaded at $1000 (init at $1000, play at `play`).
    fn psid(code: &[u8], play: u16, speed: u32, flags: u16) -> Vec<u8> {
        let mut d = vec![0u8; 0x7C];
        d[..4].copy_from_slice(b"PSID");
        d[4..6].copy_from_slice(&2u16.to_be_bytes());
        d[6..8].copy_from_slice(&0x7Cu16.to_be_bytes());
        d[8..10].copy_from_slice(&0u16.to_be_bytes()); // load address from the data
        d[0x0A..0x0C].copy_from_slice(&0x1000u16.to_be_bytes());
        d[0x0C..0x0E].copy_from_slice(&play.to_be_bytes());
        d[0x0E..0x10].copy_from_slice(&3u16.to_be_bytes());
        d[0x10..0x12].copy_from_slice(&2u16.to_be_bytes());
        d[0x12..0x16].copy_from_slice(&speed.to_be_bytes());
        d[0x16..0x16 + 9].copy_from_slice(b"Test Tune");
        d[0x36..0x36 + 6].copy_from_slice(b"Tester");
        d[0x76..0x78].copy_from_slice(&flags.to_be_bytes());
        d.extend([0x00, 0x10]); // $1000, little-endian
        d.extend(code);
        d
    }

    /// Init: volume 15, voice 1 saw at frequency $1D00 (~440 Hz), AD 0, SR $F0, gate; store song number at $2000.
    /// Play ($1100): INC $D401 (pitch up a notch each frame) and count frames at $2001.
    fn tune() -> Vec<u8> {
        let mut code = vec![
            0x8D, 0x00, 0x20, // STA $2000 (the song number)
            0xA9, 0x0F, 0x8D, 0x18, 0xD4, // LDA #$0F; STA $D418
            0xA9, 0x00, 0x8D, 0x00, 0xD4, // freq lo
            0xA9, 0x1D, 0x8D, 0x01, 0xD4, 0x8D, 0x02, 0x20, // freq hi, also kept at $2002
            0xA9, 0x00, 0x8D, 0x05, 0xD4, 0xA9, 0xF0, 0x8D, 0x06, 0xD4, // AD, SR
            0xA9, 0x21, 0x8D, 0x04, 0xD4, // saw + gate
            0x60, // RTS
        ];
        code.resize(0x100, 0xEA);
        // $1100: INC $2002; LDA $2002; STA $D401; INC $2001; RTS
        code.extend([
            0xEE, 0x02, 0x20, 0xAD, 0x02, 0x20, 0x8D, 0x01, 0xD4, 0xEE, 0x01, 0x20, 0x60,
        ]);
        code
    }

    fn freq(x: &[f32]) -> f32 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        (ups.len() - 1) as f32 * crate::SAMPLE_RATE / (ups[ups.len() - 1] - ups[0]) as f32
    }

    // REQ: ENG-11
    #[test]
    fn a_psid_header_parses() {
        let data = psid(&tune(), 0x1100, 0, 0x0024); // PAL, 8580
        let f = SidFile::parse(&data).unwrap();
        assert_eq!(
            (f.load, f.init, f.play, f.songs, f.start_song),
            (0x1000, 0x1000, 0x1100, 3, 2)
        );
        assert!(!f.rsid && !f.ntsc);
        assert_eq!(f.model, Model::Mos8580);
        assert_eq!(&f.name[..9], b"Test Tune");
        assert_eq!(f.payload.len(), tune().len());
        assert_eq!(SidFile::parse(b"MThd....").err(), Some(SidError::NotSid));
        let mut bad = data.clone();
        bad[6..8].copy_from_slice(&0x10u16.to_be_bytes());
        assert_eq!(
            SidFile::parse(&bad).err(),
            Some(SidError::NotSid),
            "data offset inside the header"
        );
    }

    // REQ: ENG-11
    #[test]
    fn init_and_play_run_and_their_writes_sound() {
        let data = psid(&tune(), 0x1100, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let mut p = SidPlayer::new(&f, &mut ram, &mut w, 0).unwrap();
        assert_eq!(p.c64.ram[0x2000], 1, "init got song 2 (A = 1)");
        assert!((p.frame_hz() - 50.12).abs() < 0.1, "PAL frames: {}", p.frame_hz());
        // One second: 50 frames, each raising the pitch register.
        let (mut l, mut r) = (vec![0.0; 48_000], vec![0.0; 48_000]);
        for (a, b) in l.chunks_mut(32).zip(r.chunks_mut(32)) {
            p.render(a, b, 1.0);
        }
        let frames = p.c64.ram[0x2001];
        assert!((49..=51).contains(&frames), "{frames} frames");
        assert_eq!(p.sid.regs[1], 0x1D + frames, "the last frame's pitch");
        assert_eq!(p.stuck, 0);
        // The sound follows: in the first frame (960 samples) $1E00 (~451 Hz), late near $1D00 + 50.
        let hz = |hi: u8| f32::from(u16::from(hi) << 8) * PAL_HZ / 16_777_216.0;
        let early = freq(&l[60..940]);
        assert!((early / hz(0x1E) - 1.0).abs() < 0.02, "{early} vs {}", hz(0x1E));
        let late = freq(&l[44_000..47_000]);
        assert!(late > early * 1.5, "{late}");
    }

    // REQ: ENG-11
    #[test]
    fn writes_land_at_their_cycle_in_the_frame() {
        // Play: gate off at once, then ~9,800 cycles of loop (half a frame), then gate on.
        let mut code = tune();
        code.truncate(0x100);
        code.extend([
            0xA9, 0x20, 0x8D, 0x04, 0xD4, // gate off
            0xA2, 0x07, // LDX #7
            0xA0, 0x00, // loop: LDY #0
            0x88, 0xD0, 0xFD, // DEY; BNE  (256 × 5 cycles)
            0xCA, 0xD0, 0xF8, // DEX; BNE
            0xA9, 0x21, 0x8D, 0x04, 0xD4, // gate on
            0x60,
        ]);
        let data = psid(&code, 0x1100, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let mut p = SidPlayer::new(&f, &mut ram, &mut w, 1).unwrap();
        let (mut l, mut r) = (vec![0.0; 960], vec![0.0; 960]);
        p.render(&mut l, &mut r, 1.0);
        assert_eq!(p.c64.n_writes, 2);
        let (on_cycle, _, _) = p.c64.writes[1];
        assert!((8_500..9_500).contains(&on_cycle), "{on_cycle}");
        // Gate on lands at that cycle's sample: attack 2 ms from there; before it the release from the gate off.
        let at = (on_cycle as f32 / (PAL_HZ / crate::SAMPLE_RATE)) as usize;
        let peak = |a: usize, b: usize| l[a..b].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(
            peak(at + 120, at + 300) > 2.0 * peak(at - 150, at - 10),
            "attack after the write"
        );
    }

    // REQ: ENG-11
    #[test]
    fn interrupt_driven_and_cia_timed_tunes() {
        // play = 0: init sets the KERNAL vector $0314 to $1100; the handler ends with JMP $EA31.
        let init_extra = [0xA9, 0x00, 0x8D, 0x14, 0x03, 0xA9, 0x11, 0x8D, 0x15, 0x03];
        let mut code2 = init_extra.to_vec();
        code2.extend(&tune()[..0x25]); // the original init (STA $2000 … RTS)
        code2.resize(0x100, 0xEA);
        code2.extend([0xEE, 0x01, 0x20, 0x4C, 0x31, 0xEA]); // INC $2001; JMP $EA31
        let data = psid(&code2, 0x0000, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let mut p = SidPlayer::new(&f, &mut ram, &mut w, 1).unwrap();
        let (mut l, mut r) = (vec![0.0; 9_600], vec![0.0; 9_600]);
        p.render(&mut l, &mut r, 1.0);
        assert!(
            (9..=11).contains(&p.c64.ram[0x2001]),
            "{} interrupts in 0.2 s",
            p.c64.ram[0x2001]
        );
        assert_eq!(p.stuck, 0, "the KERNAL exit returned");
        // CIA-timed (speed bit for song 1): init sets the timer to $2700 (≈ 98.5 Hz).
        let mut code3 = vec![0xA9, 0x00, 0x8D, 0x04, 0xDC, 0xA9, 0x27, 0x8D, 0x05, 0xDC];
        code3.extend(&tune()[..0x25]);
        code3.resize(0x100, 0xEA);
        code3.extend(&tune()[0x100..]);
        let data = psid(&code3, 0x1100, 1, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let mut p = SidPlayer::new(&f, &mut ram, &mut w, 1).unwrap();
        assert!((p.frame_hz() - PAL_HZ / 9_985.0).abs() < 0.5, "{}", p.frame_hz());
        let (mut l, mut r) = (vec![0.0; 48_000], vec![0.0; 48_000]);
        p.render(&mut l, &mut r, 1.0);
        let calls = p.c64.ram[0x2001];
        assert!((97..=100).contains(&calls), "{calls} calls in a second");
    }

    // REQ: ENG-11
    #[test]
    fn a_stuck_tune_is_cut_off_and_banked_out_io_is_ram() {
        // Play loops forever: the cap stops it every frame.
        let mut code = tune();
        code.truncate(0x100);
        code.extend([0x4C, 0x00, 0x11]); // JMP $1100
        let data = psid(&code, 0x1100, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let mut p = SidPlayer::new(&f, &mut ram, &mut w, 1).unwrap();
        let (mut l, mut r) = (vec![0.0; 4_800], vec![0.0; 4_800]);
        p.render(&mut l, &mut r, 1.0);
        assert!(p.stuck >= 4, "{}", p.stuck);
        assert!(l.iter().all(|v| v.is_finite()));
        // $01 = $34 (all RAM): a write to $D418 goes to RAM, not the SID.
        let code = vec![0xA9, 0x34, 0x85, 0x01, 0xA9, 0x0F, 0x8D, 0x18, 0xD4, 0x60];
        let data = psid(&code, 0x1009, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        let mut w = [(0, 0, 0); MAX_WRITES];
        let p = SidPlayer::new(&f, &mut ram, &mut w, 1).unwrap();
        assert_eq!(p.sid.regs[0x18], 0);
        assert_eq!(p.c64.ram[0xD418], 0x0F);
    }
    // REQ: ENG-11
    #[test]
    fn the_write_buffer_is_the_callers_and_a_short_one_drops_extra_writes() {
        // The board keeps the buffer in the PSRAM: any length works, none is refused.
        let data = psid(&tune(), 0x1100, 0, 0x0024);
        let f = SidFile::parse(&data).unwrap();
        let mut ram = vec![0u8; 0x10000];
        assert!(SidPlayer::new(&f, &mut ram, &mut [], 1).is_err());
        let mut short = [(0, 0, 0); 2];
        let mut p = SidPlayer::new(&f, &mut ram, &mut short, 1).unwrap();
        let (mut l, mut r) = (vec![0.0; 4_800], vec![0.0; 4_800]);
        p.render(&mut l, &mut r, 1.0);
        assert!(p.c64.n_writes <= 2);
        assert!(l.iter().all(|v| v.is_finite()));
    }
}

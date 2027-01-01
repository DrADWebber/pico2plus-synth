// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sound out of an MPEG transport stream (ISO/IEC 13818-1), as HLS stations send it (REQ NET-1): the first AAC
//! (ADTS) or MP3 stream of the first programme, as the plain file the players know. Works on pieces of any size.

/// A packet's length and its first byte.
const PACKET: usize = 188;
pub const SYNC: u8 = 0x47;

/// The demultiplexer. A new segment may start anywhere in the bytes; the tables are read again whenever they come.
pub struct TsAudio {
    packet: [u8; PACKET],
    len: usize,
    /// The sound of the packet just read, still to be passed on: `packet[at..end]`.
    at: usize,
    end: usize,
    /// The programme map's packets, and the sound's.
    map: Option<u16>,
    audio: Option<u16>,
    /// Bytes of a PES header still to skip in the next packets.
    skip: usize,
    /// A PES packet of the sound has started (until then its packets are the middle of one we haven't seen).
    started: bool,
}

impl Default for TsAudio {
    fn default() -> Self {
        Self::new()
    }
}

impl TsAudio {
    pub const fn new() -> Self {
        TsAudio {
            packet: [0; PACKET],
            len: 0,
            at: 0,
            end: 0,
            map: None,
            audio: None,
            skip: 0,
            started: false,
        }
    }

    /// `input` in, sound to the start of `out`: (input used, bytes written). Stops when either runs out.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> (usize, usize) {
        let (mut used, mut wrote) = (0, 0);
        loop {
            if self.at < self.end {
                let from = self.packet.get(self.at..self.end).unwrap_or(&[]);
                let to = out.get_mut(wrote..).unwrap_or(&mut []);
                let n = from.len().min(to.len());
                if n == 0 {
                    return (used, wrote);
                }
                to[..n].copy_from_slice(&from[..n]);
                self.at += n;
                wrote += n;
                continue;
            }
            let rest = input.get(used..).unwrap_or(&[]);
            if rest.is_empty() {
                return (used, wrote);
            }
            if self.len == 0 && rest[0] != SYNC {
                // Out of step (a damaged stream): on to the next packet's start.
                used += rest.iter().position(|&b| b == SYNC).unwrap_or(rest.len());
                continue;
            }
            let n = (PACKET - self.len).min(rest.len());
            if let Some(to) = self.packet.get_mut(self.len..self.len + n) {
                to.copy_from_slice(&rest[..n]);
            }
            self.len += n;
            used += n;
            if self.len == PACKET {
                self.len = 0;
                self.read_packet();
            }
        }
    }

    /// A whole packet is in `packet`: the tables are read, the sound's bytes are marked (`at..end`).
    fn read_packet(&mut self) {
        let p = &self.packet;
        let pid = u16::from(p[1] & 0x1F) << 8 | u16::from(p[2]);
        let starts = p[1] & 0x40 != 0;
        // The adaptation field, then the payload (if any).
        let mut at = 4;
        if p[3] & 0x20 != 0 {
            at += 1 + usize::from(p[4]);
        }
        if p[3] & 0x10 == 0 || at >= PACKET {
            return;
        }
        let body = p.get(at..).unwrap_or(&[]);
        if pid == 0 {
            if let Some(map) = section(body, starts).and_then(first_program) {
                self.map = Some(map);
            }
        } else if Some(pid) == self.map {
            if let Some(audio) = section(body, starts).and_then(first_sound) {
                if self.audio != Some(audio) {
                    self.started = false;
                }
                self.audio = Some(audio);
            }
        } else if Some(pid) == self.audio {
            if starts {
                // 00 00 01, the stream id, the length (2), flags (2), how much more header there is.
                let [0, 0, 1, _, _, _, _, _, more, ..] = *body else {
                    self.started = false;
                    return;
                };
                self.started = true;
                self.skip = 9 + usize::from(more);
            }
            if self.started {
                let skip = self.skip.min(body.len());
                self.skip -= skip;
                self.at = at + skip;
                self.end = PACKET;
            }
        }
    }
}

/// The table section that starts in this packet (they fit in one, for a radio station), without its checksum.
fn section(body: &[u8], starts: bool) -> Option<&[u8]> {
    if !starts {
        return None;
    }
    let s = body.get(1 + usize::from(*body.first()?)..)?;
    let len = usize::from(*s.get(1)? & 0x0F) << 8 | usize::from(*s.get(2)?);
    s.get(..(3 + len).checked_sub(4)?)
}

fn pid_at(s: &[u8], at: usize) -> Option<u16> {
    Some(u16::from(*s.get(at)? & 0x1F) << 8 | u16::from(*s.get(at + 1)?))
}

/// The association table: the first programme's map (programme 0 is the network's own table).
fn first_program(s: &[u8]) -> Option<u16> {
    if s.first() != Some(&0x00) {
        return None;
    }
    s.get(8..)?
        .as_chunks::<4>()
        .0
        .iter()
        .find(|e| e[0] != 0 || e[1] != 0)
        .and_then(|e| pid_at(e, 2))
}

/// The programme's map: its first AAC (ADTS) or MPEG audio stream.
fn first_sound(s: &[u8]) -> Option<u16> {
    if s.first() != Some(&0x02) {
        return None;
    }
    let len12 = |at: usize| Some(usize::from(*s.get(at)? & 0x0F) << 8 | usize::from(*s.get(at + 1)?));
    let mut at = 12 + len12(10)?;
    loop {
        let kind = *s.get(at)?;
        if matches!(kind, 0x03 | 0x04 | 0x0F) {
            return pid_at(s, at + 1);
        }
        at += 5 + len12(at + 3)?;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// One packet: `body` behind as much stuffing as it needs.
    fn packet(pid: u16, starts: bool, body: &[u8]) -> Vec<u8> {
        let mut p = vec![SYNC, (u8::from(starts) << 6) | (pid >> 8) as u8, pid as u8, 0x10];
        let room = PACKET - 4 - body.len();
        if room > 0 {
            p[3] = 0x30;
            p.push((room - 1) as u8);
            p.resize(4 + room, 0xFF);
        }
        p.extend_from_slice(body);
        assert_eq!(p.len(), PACKET);
        p
    }

    fn table(id: u8, after: &[u8]) -> Vec<u8> {
        let len = after.len() + 5 + 4;
        let mut s = vec![0, id, 0xB0 | (len >> 8) as u8, len as u8, 0, 1, 0xC1, 0, 0];
        s.extend_from_slice(after);
        s.extend_from_slice(&[0; 4]);
        s
    }

    /// A segment with `sound` in PES packets of 500 bytes on stream 0x22, after the tables and beside other streams.
    pub fn segment(sound: &[u8]) -> Vec<u8> {
        let mut out = packet(0, true, &table(0, &[0, 0, 0xE0, 0x10, 0, 1, 0xE0, 0x20]));
        // The map: a timed-metadata stream (with a descriptor), then AAC.
        out.extend(packet(
            0x20,
            true,
            &table(
                2,
                &[
                    0xE0, 0x22, 0xF0, 0, 0x15, 0xE0, 0x21, 0xF0, 2, 9, 9, 0x0F, 0xE0, 0x22, 0xF0, 0,
                ],
            ),
        ));
        for block in sound.chunks(500) {
            let mut pes = vec![0, 0, 1, 0xC0, 0, 0, 0x80, 0x80, 5, 1, 2, 3, 4, 5];
            pes.extend_from_slice(block);
            for (i, part) in pes.chunks(184).enumerate() {
                out.extend(packet(0x22, i == 0, part));
                out.extend(packet(0x21, true, &[0, 0, 1, 0xBD, 0, 0, 0x80, 0, 0, 77]));
            }
        }
        out
    }

    fn all(ts: &mut TsAudio, data: &[u8], piece: usize, room: usize) -> Vec<u8> {
        let (mut got, mut out) = (Vec::new(), vec![0; room]);
        for part in data.chunks(piece) {
            let mut rest = part;
            loop {
                let (used, wrote) = ts.feed(rest, &mut out);
                got.extend_from_slice(&out[..wrote]);
                rest = &rest[used..];
                if used == 0 && wrote == 0 {
                    break;
                }
            }
            assert!(rest.is_empty());
        }
        got
    }

    // REQ: NET-1
    #[test]
    fn the_sound_comes_out_whole_whatever_the_pieces() {
        let sound: Vec<u8> = (0..3000u32).map(|i| (i * 7 + i / 256) as u8).collect();
        let data = segment(&sound);
        for (piece, room) in [(1, 1), (100, 7), (188, 64), (data.len(), 4096)] {
            assert_eq!(all(&mut TsAudio::new(), &data, piece, room), sound, "{piece} {room}");
        }
    }

    // REQ: NET-1
    #[test]
    fn damage_costs_only_what_it_hits() {
        let sound: Vec<u8> = (0..3000u32).map(|i| (i % 70) as u8).collect();
        let mut data = segment(&sound);
        // A packet cut short: the next one is lost with it at most, then it is in step again.
        data.drain(188 * 6 + 20..188 * 6 + 80);
        let got = all(&mut TsAudio::new(), &data, 333, 333);
        assert!(got.len() > 2400 && got.ends_with(&sound[2500..]), "{}", got.len());
        // Noise, and tables with lengths past their end, don't panic.
        let mut x = 1u32;
        let mut noise = segment(&sound);
        for b in noise.iter_mut() {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if x >> 28 == 0 {
                *b = (x >> 16) as u8;
            }
        }
        let _ = all(&mut TsAudio::new(), &noise, 97, 50);
    }
}

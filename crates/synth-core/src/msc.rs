// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB mass storage, the protocol side (PLAN M8.8): the bulk-only transport's command and status wrappers (CBW,
//! CSW) and the SCSI commands a PC needs to use a block device (the SD card) as a drive. No hardware here: the
//! firmware reads the wrappers off the USB endpoints, asks [`Scsi::command`] what to do, and moves the data.
//! Written from the USB Mass Storage Class Bulk-Only Transport 1.0 and SCSI (SPC/SBC) command descriptions.

/// The card's block size.
pub const BLOCK_SIZE: u32 = 512;

/// A command block wrapper: what the PC asks for (31 bytes, signature "USBC").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cbw {
    pub tag: u32,
    /// Bytes the PC expects to move in the data phase.
    pub length: u32,
    /// The data phase goes to the PC (IN), else from it.
    pub data_in: bool,
    pub lun: u8,
    pub cb: [u8; 16],
}

impl Cbw {
    pub fn parse(b: &[u8]) -> Option<Cbw> {
        if b.len() != 31 || b.get(..4) != Some(b"USBC") {
            return None;
        }
        let le = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let cb_len = usize::from(b[14] & 0x1F).clamp(1, 16);
        let mut cb = [0u8; 16];
        cb[..cb_len].copy_from_slice(&b[15..15 + cb_len]);
        Some(Cbw {
            tag: le(4),
            length: le(8),
            data_in: b[12] & 0x80 != 0,
            lun: b[13] & 0x0F,
            cb,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Passed = 0,
    Failed = 1,
    PhaseError = 2,
}

/// A command status wrapper: how it went (13 bytes, signature "USBS").
pub fn csw(tag: u32, residue: u32, status: Status) -> [u8; 13] {
    let mut c = [0u8; 13];
    c[..4].copy_from_slice(b"USBS");
    c[4..8].copy_from_slice(&tag.to_le_bytes());
    c[8..12].copy_from_slice(&residue.to_le_bytes());
    c[12] = status as u8;
    c
}

/// What the firmware does for a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Send the first `n` bytes of the reply buffer, then the status.
    Reply(usize),
    /// Send `blocks` blocks from block `lba`.
    Read { lba: u32, blocks: u32 },
    /// Receive `blocks` blocks and write them from block `lba`.
    Write { lba: u32, blocks: u32 },
    /// No data: just the status (passed).
    Done,
    /// The PC ejected the drive: give the card back to the board (status passed).
    Eject,
    /// The command failed (the sense says why): skip any data phase, status failed.
    Fail,
}

/// The SCSI side: the last error's sense for REQUEST SENSE.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scsi {
    /// Sense key, additional sense code, its qualifier.
    sense: (u8, u8, u8),
}

const NOT_READY: (u8, u8, u8) = (0x02, 0x3A, 0x00); // medium not present
const ILLEGAL: (u8, u8, u8) = (0x05, 0x20, 0x00); // invalid command
const OUT_OF_RANGE: (u8, u8, u8) = (0x05, 0x21, 0x00); // LBA out of range
const BAD_FIELD: (u8, u8, u8) = (0x05, 0x24, 0x00); // invalid field in CDB

impl Scsi {
    pub const fn new() -> Self {
        Scsi { sense: (0, 0, 0) }
    }

    fn fail(&mut self, sense: (u8, u8, u8)) -> Action {
        self.sense = sense;
        Action::Fail
    }

    /// The command block `cb` on a drive of `blocks` blocks (`None`: no medium, the board has the card). Replies
    /// are written into `reply`.
    pub fn command(&mut self, cb: &[u8; 16], blocks: Option<u32>, reply: &mut [u8; 36]) -> Action {
        let be32 = |i: usize| u32::from_be_bytes([cb[i], cb[i + 1], cb[i + 2], cb[i + 3]]);
        let be16 = |i: usize| u32::from(u16::from_be_bytes([cb[i], cb[i + 1]]));
        *reply = [0; 36];
        let op = cb[0];
        // REQUEST SENSE reports (and clears) the last error; every other command starts with a clean one.
        if op != 0x03 {
            self.sense = (0, 0, 0);
        }
        match op {
            // TEST UNIT READY.
            0x00 => match blocks {
                Some(_) => Action::Done,
                None => self.fail(NOT_READY),
            },
            // REQUEST SENSE: fixed format, 18 bytes.
            0x03 => {
                let (key, asc, ascq) = self.sense;
                reply[0] = 0x70;
                reply[2] = key;
                reply[7] = 10;
                reply[12] = asc;
                reply[13] = ascq;
                self.sense = (0, 0, 0);
                Action::Reply(18.min(usize::from(cb[4])))
            }
            // INQUIRY: a removable direct-access device (no vital product data pages).
            0x12 => {
                if cb[1] & 1 != 0 {
                    return self.fail(BAD_FIELD);
                }
                reply[1] = 0x80;
                reply[2] = 0x04;
                reply[3] = 0x02;
                reply[4] = 31;
                reply[8..16].copy_from_slice(b"FruitJam");
                reply[16..32].copy_from_slice(b"SD card         ");
                reply[32..36].copy_from_slice(b"1.0 ");
                Action::Reply(36.min(be16(3) as usize))
            }
            // MODE SENSE (6) and (10): no pages, not write protected.
            0x1A => {
                reply[0] = 3;
                Action::Reply(4.min(usize::from(cb[4])))
            }
            0x5A => {
                reply[1] = 6;
                Action::Reply(8.min(be16(7) as usize))
            }
            // START STOP UNIT: eject (LoEj without Start) gives the card back.
            0x1B => {
                if cb[4] & 0x03 == 0x02 {
                    Action::Eject
                } else {
                    Action::Done
                }
            }
            // PREVENT ALLOW MEDIUM REMOVAL, VERIFY (10), SYNCHRONIZE CACHE (10): nothing to do.
            0x1E | 0x2F | 0x35 => Action::Done,
            // READ CAPACITY (10): the last block and the block size.
            0x25 => match blocks {
                Some(n) => {
                    reply[..4].copy_from_slice(&n.saturating_sub(1).to_be_bytes());
                    reply[4..8].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
                    Action::Reply(8)
                }
                None => self.fail(NOT_READY),
            },
            // READ FORMAT CAPACITIES: one formatted capacity (or "no medium").
            0x23 => {
                reply[3] = 8;
                let (n, kind) = match blocks {
                    Some(n) => (n, 0x02),
                    None => (u32::MAX, 0x03),
                };
                reply[4..8].copy_from_slice(&n.to_be_bytes());
                reply[8] = kind;
                reply[9..12].copy_from_slice(&BLOCK_SIZE.to_be_bytes()[1..]);
                Action::Reply(12.min(be16(7) as usize))
            }
            // READ (10), WRITE (10).
            0x28 | 0x2A => {
                let Some(n) = blocks else {
                    return self.fail(NOT_READY);
                };
                let (lba, count) = (be32(2), be16(7));
                if u64::from(lba) + u64::from(count) > u64::from(n) {
                    return self.fail(OUT_OF_RANGE);
                }
                if op == 0x28 {
                    Action::Read { lba, blocks: count }
                } else {
                    Action::Write { lba, blocks: count }
                }
            }
            _ => self.fail(ILLEGAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cbw(tag: u32, length: u32, data_in: bool, cb: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"USBC");
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&length.to_le_bytes());
        b.push(if data_in { 0x80 } else { 0 });
        b.push(0);
        b.push(cb.len() as u8);
        let mut c = [0u8; 16];
        c[..cb.len()].copy_from_slice(cb);
        b.extend_from_slice(&c);
        b
    }

    fn run(s: &mut Scsi, cb: &[u8], blocks: Option<u32>) -> (Action, [u8; 36]) {
        let mut full = [0u8; 16];
        full[..cb.len()].copy_from_slice(cb);
        let mut reply = [0u8; 36];
        (s.command(&full, blocks, &mut reply), reply)
    }

    // REQ: UI-7
    #[test]
    fn wrappers_parse_and_build() {
        let b = cbw(0x1234_5678, 512, true, &[0x28, 0, 0, 0, 0, 5, 0, 0, 1, 0]);
        let c = Cbw::parse(&b).unwrap();
        assert_eq!((c.tag, c.length, c.data_in, c.lun), (0x1234_5678, 512, true, 0));
        assert_eq!(&c.cb[..10], &[0x28, 0, 0, 0, 0, 5, 0, 0, 1, 0]);
        assert!(Cbw::parse(&b[..30]).is_none(), "31 bytes");
        let mut bad = b.clone();
        bad[0] = b'X';
        assert!(Cbw::parse(&bad).is_none(), "signature");
        let s = csw(0x1234_5678, 7, Status::Failed);
        assert_eq!(&s[..4], b"USBS");
        assert_eq!(&s[4..8], &0x1234_5678u32.to_le_bytes());
        assert_eq!(&s[8..12], &7u32.to_le_bytes());
        assert_eq!(s[12], 1);
    }

    // REQ: UI-7
    #[test]
    fn a_pc_sees_a_removable_drive_of_the_cards_size() {
        let mut s = Scsi::new();
        let (a, r) = run(&mut s, &[0x12, 0, 0, 0, 36, 0], None);
        assert_eq!(a, Action::Reply(36));
        assert_eq!((r[0], r[1] & 0x80, r[4]), (0, 0x80, 31), "direct access, removable");
        assert_eq!(&r[8..16], b"FruitJam");
        // A 15.9 GB card (31,116,288 blocks): the last block and 512 bytes a block, big-endian.
        let (a, r) = run(&mut s, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], Some(31_116_288));
        assert_eq!(a, Action::Reply(8));
        assert_eq!(&r[..4], &31_116_287u32.to_be_bytes());
        assert_eq!(&r[4..8], &[0, 0, 2, 0]);
        let (a, r) = run(&mut s, &[0x23, 0, 0, 0, 0, 0, 0, 0, 12, 0], Some(1000));
        assert_eq!(a, Action::Reply(12));
        assert_eq!(
            (&r[4..8], r[8], &r[9..12]),
            (&1000u32.to_be_bytes()[..], 2, &[0u8, 2, 0][..])
        );
        // Replies are cut to what the PC asked for.
        assert_eq!(run(&mut s, &[0x12, 0, 0, 0, 5, 0], None).0, Action::Reply(5));
        assert_eq!(run(&mut s, &[0x1A, 0, 0x3F, 0, 192, 0], None).0, Action::Reply(4));
    }

    // REQ: UI-7
    #[test]
    fn reads_and_writes_in_range_and_no_medium_while_the_board_has_it() {
        let mut s = Scsi::new();
        let read = [0x28, 0, 0, 0, 0, 0x10, 0, 0, 8, 0];
        assert_eq!(run(&mut s, &read, Some(1000)).0, Action::Read { lba: 16, blocks: 8 });
        let write = [0x2A, 0, 0, 0, 0x03, 0xE0, 0, 0, 8, 0];
        assert_eq!(run(&mut s, &write, Some(1000)).0, Action::Write { lba: 992, blocks: 8 });
        // Past the end: failed, and REQUEST SENSE says "LBA out of range" (then clears).
        assert_eq!(run(&mut s, &write, Some(999)).0, Action::Fail);
        let (a, r) = run(&mut s, &[0x03, 0, 0, 0, 18, 0], Some(999));
        assert_eq!((a, r[2], r[12]), (Action::Reply(18), 0x05, 0x21));
        assert_eq!(run(&mut s, &[0x03, 0, 0, 0, 18, 0], Some(999)).1[2], 0, "cleared");
        // While the board has the card: not ready, "medium not present"; reads and capacity fail.
        assert_eq!(run(&mut s, &[0, 0, 0, 0, 0, 0], None).0, Action::Fail);
        let (_, r) = run(&mut s, &[0x03, 0, 0, 0, 18, 0], None);
        assert_eq!((r[2], r[12]), (0x02, 0x3A));
        assert_eq!(run(&mut s, &read, None).0, Action::Fail);
        assert_eq!(run(&mut s, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], None).0, Action::Fail);
        assert_eq!(run(&mut s, &[0, 0, 0, 0, 0, 0], Some(1)).0, Action::Done, "ready");
        // A command that passes clears an earlier error: the sense is about the last command.
        assert_eq!(run(&mut s, &read, None).0, Action::Fail);
        assert_eq!(run(&mut s, &[0, 0, 0, 0, 0, 0], Some(1)).0, Action::Done);
        assert_eq!(run(&mut s, &[0x03, 0, 0, 0, 18, 0], Some(1)).1[2], 0, "no error left");
    }

    // REQ: UI-7
    #[test]
    fn eject_gives_the_card_back_and_unknown_commands_fail() {
        let mut s = Scsi::new();
        assert_eq!(run(&mut s, &[0x1B, 0, 0, 0, 0x02, 0], Some(1)).0, Action::Eject);
        assert_eq!(run(&mut s, &[0x1B, 0, 0, 0, 0x01, 0], Some(1)).0, Action::Done, "start");
        for op in [0x1E, 0x2F, 0x35] {
            assert_eq!(run(&mut s, &[op, 0, 0, 0, 0, 0], Some(1)).0, Action::Done);
        }
        assert_eq!(run(&mut s, &[0xA0, 0, 0, 0, 0, 0], Some(1)).0, Action::Fail);
        assert_eq!(
            run(&mut s, &[0x03, 0, 0, 0, 18, 0], Some(1)).1[12],
            0x20,
            "invalid command"
        );
        assert_eq!(
            run(&mut s, &[0x12, 1, 0x80, 0, 36, 0], Some(1)).0,
            Action::Fail,
            "no VPD pages"
        );
    }
}

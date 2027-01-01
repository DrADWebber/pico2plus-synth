// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The SD card's native bus (1- or 4-bit "SD mode", often called SDIO) without the hardware: UI-11, SPEC §14.11,
//! DECISIONS D-22.
//!
//! The firmware's PIO + DMA driver moves raw bits; everything that can be worked out on a PC lives here:
//!
//! - **CRCs:** CRC7 of the 48-bit command and response tokens, CRC16 of a data block on one line, and the four
//!   CRC16s of a block on the 4-bit bus at once ([`crc16_4bit`]: interleaving four streams nibble by nibble turns
//!   their CRC16 polynomial G(y) = y¹⁶ + y¹² + y⁵ + 1 into one 64-bit CRC with G(x⁴) = x⁶⁴ + x⁴⁸ + x²⁰ + 1 over the
//!   bytes as sent, and that polynomial is sparse enough to take 32 data bits per step with four shifts).
//! - **Tokens:** [`command_token`] builds a command; `parse_*` check a response (start, transmission and end bits,
//!   command index, CRC7, the card's error bits) and take it apart.
//! - **Registers:** [`Ocr`], [`Cid`], [`Csd`] (capacity of SDSC, SDHC and SDXC cards), [`Scr`] (bus widths) and
//!   the CMD6 [`SwitchStatus`] (high speed).
//! - **The card:** [`init`] runs the start-up sequence (CMD0, CMD8, ACMD41, CMD2, CMD3, CMD9, CMD7, CMD16 for SDSC,
//!   ACMD51, ACMD6 to 4 bits, CMD6 to high speed) over any [`SdBus`]; [`Card::read_blocks`] and
//!   [`Card::write_blocks`] move 512-byte blocks (CMD17/18, CMD24/25 with ACMD23 and CMD12), check every CRC and
//!   retry after errors.
//!
//! The functions are `async` so that the firmware's bus can wait for its DMA on an interrupt instead of spinning;
//! everything here is plain `core` (no executor), allocation-free and panic-free on any bytes from the card.

/// Bytes in a data block (SDHC and SDXC fix it; SDSC cards are set to it with CMD16).
pub const BLOCK_LEN: usize = 512;

/// Clock while the card starts up (the SD spec's 100–400 kHz identification range).
pub const INIT_HZ: u32 = 400_000;
/// Default speed: up to 25 MHz once the card is identified.
pub const DEFAULT_SPEED_HZ: u32 = 25_000_000;
/// High speed (after CMD6): up to 50 MHz.
pub const HIGH_SPEED_HZ: u32 = 50_000_000;

/// How long a card may take to send a read block (SD spec: 100 ms for SDHC/SDXC).
pub const READ_TIMEOUT_MS: u32 = 100;
/// How long a card may stay busy after a written block (SD spec: 250 ms SDHC, 500 ms SDXC).
pub const WRITE_TIMEOUT_MS: u32 = 500;
/// ACMD41 is repeated every [`ACMD41_POLL_MS`] this many times (1 s, the spec's limit) before giving up.
pub const ACMD41_TRIES: u32 = 100;
pub const ACMD41_POLL_MS: u32 = 10;
/// Attempts per read or write request (the first plus two retries after an error).
pub const TRIES: u32 = 3;

/// Command indices (SD Physical Layer Simplified Specification, §4.7.4).
pub mod cmd {
    pub const GO_IDLE_STATE: u8 = 0;
    pub const ALL_SEND_CID: u8 = 2;
    pub const SEND_RELATIVE_ADDR: u8 = 3;
    pub const SWITCH_FUNC: u8 = 6;
    pub const SELECT_CARD: u8 = 7;
    pub const SEND_IF_COND: u8 = 8;
    pub const SEND_CSD: u8 = 9;
    pub const SEND_CID: u8 = 10;
    pub const STOP_TRANSMISSION: u8 = 12;
    pub const SEND_STATUS: u8 = 13;
    pub const SET_BLOCKLEN: u8 = 16;
    pub const READ_SINGLE_BLOCK: u8 = 17;
    pub const READ_MULTIPLE_BLOCK: u8 = 18;
    pub const WRITE_BLOCK: u8 = 24;
    pub const WRITE_MULTIPLE_BLOCK: u8 = 25;
    pub const APP_CMD: u8 = 55;
    /// Application commands (sent after [`APP_CMD`]).
    pub const ACMD_SET_BUS_WIDTH: u8 = 6;
    pub const ACMD_SET_WR_BLK_ERASE_COUNT: u8 = 23;
    pub const ACMD_SD_SEND_OP_COND: u8 = 41;
    pub const ACMD_SEND_SCR: u8 = 51;
}

// ---------------------------------------------------------------------------------------------------------------
// CRCs

/// CRC7 (x⁷ + x³ + 1, initial 0) of `bytes`, as in command and response tokens and the CID/CSD registers.
pub fn crc7(bytes: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for &b in bytes {
        let mut x = b;
        for _ in 0..8 {
            let feedback = ((crc >> 6) ^ (x >> 7)) & 1;
            crc = (crc << 1) & 0x7F;
            if feedback != 0 {
                crc ^= 0x09;
            }
            x <<= 1;
        }
    }
    crc
}

/// CRC16 (x¹⁶ + x¹² + x⁵ + 1, initial 0, "XMODEM") of `data` as sent on one data line (the 1-bit bus).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        let mut x = ((crc >> 8) as u8) ^ b;
        x ^= x >> 4;
        let x = u16::from(x);
        crc = (crc << 8) ^ (x << 12) ^ (x << 5) ^ x;
    }
    crc
}

/// The four CRC16s of `data` sent on the 4-bit bus (each byte as two nibbles, high first; bit k of a nibble on
/// DATk), packed as the bus sends them after the data: `crc16_4bit(data).to_be_bytes()` are the 8 trailer bytes
/// (16 nibbles; nibble j carries bit 15 − j of each line's CRC16).
///
/// It is the CRC of the whole byte stream with G(x⁴) = x⁶⁴ + x⁴⁸ + x²⁰ + 1 (see the module notes). A 32-bit word
/// `t` times x⁶⁴ reduces to `u·x⁴⁸ + u·x²⁰ + u` with `u = t ^ (t >> 16)`, so each word costs a few shifts.
pub fn crc16_4bit(data: &[u8]) -> u64 {
    let mut crc: u64 = 0;
    let (words, rest) = data.as_chunks::<4>();
    for w in words {
        let t = (crc >> 32) ^ u64::from(u32::from_be_bytes(*w));
        let u = t ^ (t >> 16);
        crc = (crc << 32) ^ (u << 48) ^ (u << 20) ^ u;
    }
    for &b in rest {
        let t = (crc >> 56) ^ u64::from(b);
        crc = (crc << 8) ^ (t << 48) ^ (t << 20) ^ t;
    }
    crc
}

/// Data lines in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusWidth {
    One,
    Four,
}

impl BusWidth {
    /// Bytes of CRC after a data block on this bus (16 bits per line).
    pub const fn crc_len(self) -> usize {
        match self {
            BusWidth::One => 2,
            BusWidth::Four => 8,
        }
    }
}

/// The CRC trailer of `data` on a bus of `width`, in `out[..width.crc_len()]` (the rest is zero).
pub fn data_crc(width: BusWidth, data: &[u8]) -> [u8; 8] {
    match width {
        BusWidth::Four => crc16_4bit(data).to_be_bytes(),
        BusWidth::One => {
            let c = crc16(data).to_be_bytes();
            [c[0], c[1], 0, 0, 0, 0, 0, 0]
        }
    }
}

/// True if `crc[..width.crc_len()]` is the right trailer for `data`.
pub fn check_data_crc(width: BusWidth, data: &[u8], crc: &[u8; 8]) -> bool {
    let n = width.crc_len();
    data_crc(width, data).get(..n) == crc.get(..n)
}

// ---------------------------------------------------------------------------------------------------------------
// Command and response tokens

/// The 48-bit command token: start bit 0, transmission bit 1, `index`, `arg`, CRC7, end bit 1 (sent MSB first).
pub fn command_token(index: u8, arg: u32) -> [u8; 6] {
    let a = arg.to_be_bytes();
    let mut t = [0x40 | (index & 0x3F), a[0], a[1], a[2], a[3], 0];
    t[5] = (crc7(&t[..5]) << 1) | 1;
    t
}

/// The response a command expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseKind {
    None,
    /// Card status.
    R1,
    /// R1, then the card may hold DAT0 low while busy (the caller waits with [`SdBus::wait_busy`]).
    R1b,
    /// 136 bits: CID or CSD.
    R2,
    /// OCR (no CRC).
    R3,
    /// Published RCA.
    R6,
    /// Interface condition (CMD8).
    R7,
}

impl ResponseKind {
    /// Bytes of the raw response, start bit to end bit.
    pub const fn bytes(self) -> usize {
        match self {
            ResponseKind::None => 0,
            ResponseKind::R2 => 17,
            _ => 6,
        }
    }
}

/// What follows a command on the data lines (the bus arms its receiver before sending the command, as the first
/// block may start a couple of clocks after the response).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataPhase {
    None,
    /// `blocks` blocks of `len` bytes from the card (ends with CMD12 when `blocks` > 1).
    Read {
        len: u16,
        blocks: u32,
    },
    /// Blocks to the card.
    Write {
        blocks: u32,
    },
}

/// Card status bits that mean an error (R1, SD spec §4.10.1): OUT_OF_RANGE, ADDRESS_ERROR, BLOCK_LEN_ERROR,
/// ERASE_SEQ_ERROR, ERASE_PARAM, WP_VIOLATION, LOCK_UNLOCK_FAILED, COM_CRC_ERROR, ILLEGAL_COMMAND, CARD_ECC_FAILED,
/// CC_ERROR, ERROR, CSD_OVERWRITE, WP_ERASE_SKIP, AKE_SEQ_ERROR.
pub const STATUS_ERRORS: u32 = 0xFDF9_8008;
/// OUT_OF_RANGE: set by CMD12 after a multi-block read that ran to the card's last block (not an error there).
pub const STATUS_OUT_OF_RANGE: u32 = 1 << 31;
/// READY_FOR_DATA.
pub const STATUS_READY_FOR_DATA: u32 = 1 << 8;

/// The CURRENT_STATE field of a card status (4 = transfer, 5 = sending data, 6 = receiving, 7 = programming).
pub const fn current_state(status: u32) -> u8 {
    ((status >> 9) & 0xF) as u8
}

/// The transfer state, where the card waits for read and write commands.
pub const STATE_TRAN: u8 = 4;

/// What the hardware reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusError {
    /// No response, no data start bit, or the card stayed busy past the timeout.
    Timeout,
    /// The PIO or DMA failed (FIFO overrun, the bus not set up).
    Hardware,
}

/// What can go wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdioError {
    Bus(BusError),
    /// No card answered the start-up commands.
    NoCard,
    /// A response with a bad CRC7 (`cmd` is the command it answered).
    ResponseCrc {
        cmd: u8,
    },
    /// A response with bad start, transmission or end bits, or the wrong command index.
    ResponseBad {
        cmd: u8,
    },
    /// The card reported an error bit (or, for CMD3, one of its three) in its status.
    CardStatus {
        cmd: u8,
        status: u32,
    },
    /// The card refused 2.7–3.6 V (CMD8 echo wrong, or the OCR lacks 3.2–3.4 V).
    Voltage,
    /// ACMD41 never reported "ready" within a second.
    InitTimeout,
    /// A register that makes no sense (zero capacity, unknown CSD version).
    BadRegister,
    /// A data block whose CRC16 didn't match.
    DataCrc,
    /// The card answered a written block with this CRC status (0b101 CRC error, 0b110 write error).
    WriteRejected {
        token: u8,
    },
    /// Blocks past the end of the card, or none at all.
    OutOfRange,
}

impl From<BusError> for SdioError {
    fn from(e: BusError) -> Self {
        SdioError::Bus(e)
    }
}

impl SdioError {
    /// Text for the console.
    pub const fn message(self) -> &'static str {
        match self {
            SdioError::Bus(BusError::Timeout) => "SD bus: timeout",
            SdioError::Bus(BusError::Hardware) => "SD bus: hardware error",
            SdioError::NoCard => "no SD card",
            SdioError::ResponseCrc { .. } => "SD response CRC error",
            SdioError::ResponseBad { .. } => "bad SD response",
            SdioError::CardStatus { .. } => "SD card reported an error",
            SdioError::Voltage => "SD card refuses 3.3 V",
            SdioError::InitTimeout => "SD card never became ready",
            SdioError::BadRegister => "bad SD card register",
            SdioError::DataCrc => "SD data CRC error",
            SdioError::WriteRejected { .. } => "SD card rejected a write",
            SdioError::OutOfRange => "past the end of the SD card",
        }
    }
}

/// Checks a 48-bit response's frame: start and transmission bits 0, `index` (0x3F for R2/R3), end bit 1, and its
/// CRC7 if `crc` (R3 has none). Returns the 32 bits between index and CRC.
fn check48(raw: &[u8; 17], cmd: u8, index: u8, crc: bool) -> Result<u32, SdioError> {
    if raw[0] & 0xC0 != 0 || raw[0] & 0x3F != index || raw[5] & 1 != 1 {
        return Err(SdioError::ResponseBad { cmd });
    }
    if crc && crc7(&raw[..5]) != raw[5] >> 1 {
        return Err(SdioError::ResponseCrc { cmd });
    }
    Ok(u32::from_be_bytes([raw[1], raw[2], raw[3], raw[4]]))
}

/// An R1 response to `cmd`: the card status, or an error if any of `STATUS_ERRORS & !ignore` is set.
pub fn parse_r1(raw: &[u8; 17], cmd: u8, ignore: u32) -> Result<u32, SdioError> {
    let status = check48(raw, cmd, cmd, true)?;
    if status & STATUS_ERRORS & !ignore != 0 {
        return Err(SdioError::CardStatus { cmd, status });
    }
    Ok(status)
}

/// An R3 response (ACMD41): the OCR.
pub fn parse_r3(raw: &[u8; 17]) -> Result<Ocr, SdioError> {
    check48(raw, cmd::ACMD_SD_SEND_OP_COND, 0x3F, false).map(Ocr)
}

/// An R6 response (CMD3): the card's relative address.
pub fn parse_r6(raw: &[u8; 17]) -> Result<u16, SdioError> {
    let arg = check48(raw, cmd::SEND_RELATIVE_ADDR, cmd::SEND_RELATIVE_ADDR, true)?;
    // Bits 15, 14, 13 are COM_CRC_ERROR, ILLEGAL_COMMAND and ERROR.
    if arg & 0xE000 != 0 {
        return Err(SdioError::CardStatus {
            cmd: cmd::SEND_RELATIVE_ADDR,
            status: arg,
        });
    }
    Ok((arg >> 16) as u16)
}

/// The CMD8 argument: 2.7–3.6 V (bits 11:8 = 1) and the check pattern 0xAA.
pub const IF_COND_ARG: u32 = 0x1AA;

/// An R7 response (CMD8): the card must echo [`IF_COND_ARG`].
pub fn parse_r7(raw: &[u8; 17]) -> Result<(), SdioError> {
    let arg = check48(raw, cmd::SEND_IF_COND, cmd::SEND_IF_COND, true)?;
    if arg & 0xFFF != IF_COND_ARG {
        return Err(SdioError::Voltage);
    }
    Ok(())
}

/// An R2 response (CID or CSD): 0x3F, then the 16-byte register whose last byte is its CRC7 and end bit.
pub fn parse_r2(raw: &[u8; 17], cmd: u8) -> Result<[u8; 16], SdioError> {
    if raw[0] != 0x3F || raw[16] & 1 != 1 {
        return Err(SdioError::ResponseBad { cmd });
    }
    if crc7(&raw[1..16]) != raw[16] >> 1 {
        return Err(SdioError::ResponseCrc { cmd });
    }
    let mut reg = [0u8; 16];
    reg.copy_from_slice(&raw[1..17]);
    Ok(reg)
}

// ---------------------------------------------------------------------------------------------------------------
// Registers

/// Bits `hi..=lo` (≤ 32 of them) of a big-endian register (`reg[0]` holds its top 8 bits). Bits outside `reg`
/// read as 0.
pub fn bits(reg: &[u8], hi: usize, lo: usize) -> u32 {
    let n = reg.len() * 8;
    let mut v: u32 = 0;
    let mut b = hi;
    loop {
        let bit = if b < n {
            reg.get((n - 1 - b) / 8)
                .map_or(0, |byte| u32::from((byte >> (b % 8)) & 1))
        } else {
            0
        };
        v = (v << 1) | bit;
        if b <= lo {
            break;
        }
        b -= 1;
    }
    v
}

/// Operating conditions (ACMD41's R3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ocr(pub u32);

impl Ocr {
    /// 3.2–3.3 V and 3.3–3.4 V, the voltages the board offers.
    pub const VOLTAGE_33: u32 = 0x0030_0000;
    /// Host Capacity Support (ACMD41 argument) / Card Capacity Status (response).
    pub const HCS: u32 = 1 << 30;
    /// Power-up done.
    pub const fn ready(self) -> bool {
        self.0 & (1 << 31) != 0
    }
    /// SDHC/SDXC (block addressing), valid once [`ready`](Self::ready).
    pub const fn high_capacity(self) -> bool {
        self.0 & Self::HCS != 0
    }
    pub const fn supports_33v(self) -> bool {
        self.0 & Self::VOLTAGE_33 != 0
    }
}

/// Card identification (CMD2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cid(pub [u8; 16]);

impl Cid {
    pub fn manufacturer(&self) -> u8 {
        self.0[0]
    }
    /// OEM id, two ASCII characters.
    pub fn oem(&self) -> [u8; 2] {
        [self.0[1], self.0[2]]
    }
    /// Product name, five ASCII characters.
    pub fn name(&self) -> [u8; 5] {
        [self.0[3], self.0[4], self.0[5], self.0[6], self.0[7]]
    }
    /// Revision (major, minor).
    pub fn revision(&self) -> (u8, u8) {
        (self.0[8] >> 4, self.0[8] & 0xF)
    }
    pub fn serial(&self) -> u32 {
        bits(&self.0, 55, 24)
    }
    /// Manufacturing (year, month).
    pub fn date(&self) -> (u16, u8) {
        (2000 + bits(&self.0, 19, 12) as u16, bits(&self.0, 11, 8) as u8)
    }
}

/// Card-specific data (CMD9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csd(pub [u8; 16]);

impl Csd {
    /// 0: version 1 (SDSC), 1: version 2 (SDHC/SDXC), 2: version 3 (SDUC).
    pub fn version(&self) -> u8 {
        bits(&self.0, 127, 126) as u8
    }
    /// Command classes; class 10 (bit 10) is CMD6, needed for high speed.
    pub fn command_classes(&self) -> u16 {
        bits(&self.0, 95, 84) as u16
    }
    /// TRAN_SPEED: 0x32 is 25 MHz, 0x5A 50 MHz.
    pub fn tran_speed(&self) -> u8 {
        self.0[3]
    }
    /// Capacity in 512-byte blocks, or `None` for a version this doesn't read (SDUC, over 2 TB) or zero.
    pub fn blocks(&self) -> Option<u64> {
        let blocks = match self.version() {
            0 => {
                let c_size = u64::from(bits(&self.0, 73, 62));
                let mult = bits(&self.0, 49, 47);
                let read_bl_len = bits(&self.0, 83, 80);
                // (C_SIZE + 1) · 2^(C_SIZE_MULT + 2) · 2^READ_BL_LEN bytes; READ_BL_LEN is 9, 10 or 11.
                if !(9..=11).contains(&read_bl_len) {
                    return None;
                }
                ((c_size + 1) << (mult + 2 + read_bl_len)) >> 9
            }
            1 => (u64::from(bits(&self.0, 69, 48)) + 1) * 1024,
            _ => return None,
        };
        Some(blocks)
    }
}

/// SD configuration register (ACMD51, 8 bytes read on the data lines).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scr(pub [u8; 8]);

impl Scr {
    /// SD_SPEC: 0 is version 1.0–1.01, 1 is 1.10, 2 is 2.00 and later (see SD_SPEC3/4/X).
    pub fn spec(&self) -> u8 {
        bits(&self.0, 59, 56) as u8
    }
    /// SD_BUS_WIDTHS bit 2.
    pub fn four_bit(&self) -> bool {
        bits(&self.0, 50, 50) != 0
    }
    /// CMD_SUPPORT bit 1: CMD23 (SET_BLOCK_COUNT).
    pub fn cmd23(&self) -> bool {
        bits(&self.0, 33, 33) != 0
    }
}

/// The 64-byte status a CMD6 sends on the data lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwitchStatus(pub [u8; 64]);

impl SwitchStatus {
    /// The CMD6 argument: check (`set` false) or switch to high speed (function 1 of group 1), others unchanged.
    pub const fn arg(set: bool) -> u32 {
        if set { 0x80FF_FFF1 } else { 0x00FF_FFF1 }
    }
    /// Group 1 supports function 1 (bit 401).
    pub fn high_speed_supported(&self) -> bool {
        self.0[13] & 0x02 != 0
    }
    /// The function group 1 is (or would be) switched to (bits 379:376; 0xF means it can't).
    pub fn group1_result(&self) -> u8 {
        self.0[16] & 0x0F
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The bus and the card

/// The hardware: the firmware drives the PIO and DMA, the tests a simulated card. All bytes are raw bus bits, MSB
/// (first bit on the wire) first; nothing here checks CRCs (the card logic does).
#[allow(async_fn_in_trait)]
pub trait SdBus {
    /// Sets the bus width and clock (Hz, at most). The first call after power-on also sends the 74 start-up
    /// clocks with CMD high.
    async fn set_bus(&mut self, width: BusWidth, hz: u32) -> Result<(), BusError>;
    /// Sends `token` and, unless `kind` is [`ResponseKind::None`], receives the response into
    /// `resp[..kind.bytes()]` (64 clocks at most, else `Timeout`). `data` says what the data lines do next.
    async fn command(
        &mut self,
        token: &[u8; 6],
        kind: ResponseKind,
        data: DataPhase,
        resp: &mut [u8; 17],
    ) -> Result<(), BusError>;
    /// Receives one data block: waits up to `timeout_ms` for the start bit, then `data.len()` bytes and the CRC
    /// trailer into `crc[..width.crc_len()]`.
    async fn read_data(&mut self, data: &mut [u8], crc: &mut [u8; 8], timeout_ms: u32) -> Result<(), BusError>;
    /// Sends one data block (start bit, `data`, `crc`, end bit) and returns the card's 3-bit CRC status
    /// (0b010 accepted). The caller then waits with [`wait_busy`](Self::wait_busy).
    async fn write_data(&mut self, data: &[u8], crc: &[u8], timeout_ms: u32) -> Result<u8, BusError>;
    /// Waits while the card holds DAT0 low (busy), up to `timeout_ms`.
    async fn wait_busy(&mut self, timeout_ms: u32) -> Result<(), BusError>;
    async fn delay_ms(&mut self, ms: u32);
}

/// Choices for [`init`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitConfig {
    /// Use the 4-bit bus if the card can.
    pub four_bit: bool,
    /// The fastest clock to use; high speed (CMD6) is tried only if it is at least [`HIGH_SPEED_HZ`].
    pub max_hz: u32,
}

impl InitConfig {
    pub const DEFAULT: InitConfig = InitConfig {
        four_bit: true,
        max_hz: HIGH_SPEED_HZ,
    };
}

impl Default for InitConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What [`init`] found out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardInfo {
    pub rca: u16,
    /// SDHC/SDXC: block addresses; otherwise (SDSC) byte addresses.
    pub high_capacity: bool,
    /// Capacity in 512-byte blocks (at most 2³²: the block address is 32 bits).
    pub blocks: u32,
    pub width: BusWidth,
    /// The clock asked of the bus.
    pub hz: u32,
    pub high_speed: bool,
    pub ocr: Ocr,
    pub cid: Cid,
    pub csd: Csd,
    pub scr: Scr,
}

/// A started card in the transfer state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub info: CardInfo,
}

/// Sends command `index` with `arg` and returns the raw response.
async fn send<B: SdBus>(
    bus: &mut B,
    index: u8,
    arg: u32,
    kind: ResponseKind,
    data: DataPhase,
) -> Result<[u8; 17], SdioError> {
    let mut resp = [0u8; 17];
    bus.command(&command_token(index, arg), kind, data, &mut resp).await?;
    Ok(resp)
}

/// Sends an R1 command and returns the status (errors other than `ignore` refused).
async fn send_r1<B: SdBus>(bus: &mut B, index: u8, arg: u32, data: DataPhase, ignore: u32) -> Result<u32, SdioError> {
    let resp = send(bus, index, arg, ResponseKind::R1, data).await?;
    parse_r1(&resp, index, ignore)
}

/// CMD55 (for card `rca`) then application command `acmd`; returns ACMD's raw response.
async fn send_app<B: SdBus>(
    bus: &mut B,
    rca: u16,
    acmd: u8,
    arg: u32,
    kind: ResponseKind,
    data: DataPhase,
) -> Result<[u8; 17], SdioError> {
    send_r1(bus, cmd::APP_CMD, u32::from(rca) << 16, DataPhase::None, 0).await?;
    send(bus, acmd, arg, kind, data).await
}

/// Reads one data block of `out.len()` bytes and checks its CRC.
async fn read_checked<B: SdBus>(bus: &mut B, width: BusWidth, out: &mut [u8]) -> Result<(), SdioError> {
    let mut crc = [0u8; 8];
    bus.read_data(out, &mut crc, READ_TIMEOUT_MS).await?;
    if !check_data_crc(width, out, &crc) {
        return Err(SdioError::DataCrc);
    }
    Ok(())
}

/// Starts the card (SPEC §14.11.3): identifies it, selects it, and switches to 4 bits and high speed if both
/// sides can. On an error the firmware falls back to SPI mode (D-22).
pub async fn init<B: SdBus>(bus: &mut B, config: &InitConfig) -> Result<Card, SdioError> {
    bus.set_bus(BusWidth::One, INIT_HZ).await?;
    send(bus, cmd::GO_IDLE_STATE, 0, ResponseKind::None, DataPhase::None).await?;

    // CMD8: version 2.00 cards answer (and may be SDHC); version 1 cards stay silent.
    let v2 = match send(bus, cmd::SEND_IF_COND, IF_COND_ARG, ResponseKind::R7, DataPhase::None).await {
        Ok(resp) => {
            parse_r7(&resp)?;
            true
        }
        Err(SdioError::Bus(BusError::Timeout)) => false,
        Err(e) => return Err(e),
    };

    let arg41 = Ocr::VOLTAGE_33 | if v2 { Ocr::HCS } else { 0 };
    let mut tries = 0;
    let ocr = loop {
        let resp = send_app(
            bus,
            0,
            cmd::ACMD_SD_SEND_OP_COND,
            arg41,
            ResponseKind::R3,
            DataPhase::None,
        )
        .await;
        let ocr = match resp {
            Ok(resp) => parse_r3(&resp)?,
            Err(SdioError::Bus(BusError::Timeout)) => return Err(SdioError::NoCard),
            Err(e) => return Err(e),
        };
        if ocr.ready() {
            break ocr;
        }
        tries += 1;
        if tries >= ACMD41_TRIES {
            return Err(SdioError::InitTimeout);
        }
        bus.delay_ms(ACMD41_POLL_MS).await;
    };
    if !ocr.supports_33v() {
        return Err(SdioError::Voltage);
    }
    let high_capacity = v2 && ocr.high_capacity();

    let resp = send(bus, cmd::ALL_SEND_CID, 0, ResponseKind::R2, DataPhase::None).await?;
    let cid = Cid(parse_r2(&resp, cmd::ALL_SEND_CID)?);

    // CMD3 may publish address 0, which can't be selected: ask again.
    let mut rca = 0;
    for _ in 0..3 {
        let resp = send(bus, cmd::SEND_RELATIVE_ADDR, 0, ResponseKind::R6, DataPhase::None).await?;
        rca = parse_r6(&resp)?;
        if rca != 0 {
            break;
        }
    }
    if rca == 0 {
        return Err(SdioError::ResponseBad {
            cmd: cmd::SEND_RELATIVE_ADDR,
        });
    }
    let rca_arg = u32::from(rca) << 16;

    let resp = send(bus, cmd::SEND_CSD, rca_arg, ResponseKind::R2, DataPhase::None).await?;
    let csd = Csd(parse_r2(&resp, cmd::SEND_CSD)?);
    let blocks = csd.blocks().filter(|&b| b > 0).ok_or(SdioError::BadRegister)?;
    let blocks = u32::try_from(blocks).unwrap_or(u32::MAX);

    // Data transfer mode: up to 25 MHz.
    let mut hz = DEFAULT_SPEED_HZ.min(config.max_hz);
    bus.set_bus(BusWidth::One, hz).await?;
    let resp = send(bus, cmd::SELECT_CARD, rca_arg, ResponseKind::R1b, DataPhase::None).await?;
    parse_r1(&resp, cmd::SELECT_CARD, 0)?;
    bus.wait_busy(WRITE_TIMEOUT_MS).await?;
    if !high_capacity {
        send_r1(bus, cmd::SET_BLOCKLEN, BLOCK_LEN as u32, DataPhase::None, 0).await?;
    }

    let mut scr = Scr([0; 8]);
    let read = DataPhase::Read { len: 8, blocks: 1 };
    let resp = send_app(bus, rca, cmd::ACMD_SEND_SCR, 0, ResponseKind::R1, read).await?;
    parse_r1(&resp, cmd::ACMD_SEND_SCR, 0)?;
    read_checked(bus, BusWidth::One, &mut scr.0).await?;

    let mut width = BusWidth::One;
    if config.four_bit && scr.four_bit() {
        let resp = send_app(bus, rca, cmd::ACMD_SET_BUS_WIDTH, 2, ResponseKind::R1, DataPhase::None).await?;
        parse_r1(&resp, cmd::ACMD_SET_BUS_WIDTH, 0)?;
        width = BusWidth::Four;
        bus.set_bus(width, hz).await?;
    }

    // High speed: CMD6 exists from SD 1.10 on, in command class 10.
    let mut high_speed = false;
    if config.max_hz >= HIGH_SPEED_HZ && scr.spec() >= 1 && csd.command_classes() & (1 << 10) != 0 {
        let mut status = SwitchStatus([0; 64]);
        let read = DataPhase::Read { len: 64, blocks: 1 };
        send_r1(bus, cmd::SWITCH_FUNC, SwitchStatus::arg(false), read, 0).await?;
        read_checked(bus, width, &mut status.0).await?;
        if status.high_speed_supported() {
            send_r1(bus, cmd::SWITCH_FUNC, SwitchStatus::arg(true), read, 0).await?;
            read_checked(bus, width, &mut status.0).await?;
            if status.group1_result() == 1 {
                high_speed = true;
                hz = HIGH_SPEED_HZ;
                bus.set_bus(width, hz).await?;
            }
        }
    }

    Ok(Card {
        info: CardInfo {
            rca,
            high_capacity,
            blocks,
            width,
            hz,
            high_speed,
            ocr,
            cid,
            csd,
            scr,
        },
    })
}

impl Card {
    /// The address argument for block `lba` (bytes on SDSC cards).
    pub fn address(&self, lba: u32) -> u32 {
        if self.info.high_capacity {
            lba
        } else {
            lba.wrapping_mul(BLOCK_LEN as u32)
        }
    }

    fn check_range(&self, lba: u32, n: usize) -> Result<u32, SdioError> {
        let n = u32::try_from(n).map_err(|_| SdioError::OutOfRange)?;
        match lba.checked_add(n) {
            Some(end) if n > 0 && end <= self.info.blocks => Ok(n),
            _ => Err(SdioError::OutOfRange),
        }
    }

    /// The card status (CMD13).
    pub async fn status<B: SdBus>(&self, bus: &mut B) -> Result<u32, SdioError> {
        send_r1(
            bus,
            cmd::SEND_STATUS,
            u32::from(self.info.rca) << 16,
            DataPhase::None,
            0,
        )
        .await
    }

    /// After an error: stops any transfer (CMD12, errors ignored), waits for the card, and checks it is back in
    /// the transfer state.
    async fn recover<B: SdBus>(&self, bus: &mut B) -> Result<(), SdioError> {
        let _ = send(bus, cmd::STOP_TRANSMISSION, 0, ResponseKind::R1b, DataPhase::None).await;
        bus.wait_busy(WRITE_TIMEOUT_MS).await?;
        let status = self.status(bus).await?;
        if current_state(status) != STATE_TRAN {
            return Err(SdioError::CardStatus {
                cmd: cmd::SEND_STATUS,
                status,
            });
        }
        Ok(())
    }

    /// CMD12 after a multi-block transfer.
    async fn stop<B: SdBus>(&self, bus: &mut B) -> Result<(), SdioError> {
        let resp = send(bus, cmd::STOP_TRANSMISSION, 0, ResponseKind::R1b, DataPhase::None).await?;
        parse_r1(&resp, cmd::STOP_TRANSMISSION, STATUS_OUT_OF_RANGE)?;
        bus.wait_busy(WRITE_TIMEOUT_MS).await?;
        Ok(())
    }

    /// Reads `out.len()` blocks from `lba` (CMD17 for one, CMD18 + CMD12 for more), checking every CRC; retried
    /// [`TRIES`] times in all after errors.
    pub async fn read_blocks<B: SdBus>(
        &self,
        bus: &mut B,
        lba: u32,
        out: &mut [[u8; BLOCK_LEN]],
    ) -> Result<(), SdioError> {
        let n = self.check_range(lba, out.len())?;
        let mut last = SdioError::OutOfRange;
        for _ in 0..TRIES {
            match self.read_once(bus, lba, n, out).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = e;
                    if let Err(e) = self.recover(bus).await {
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    async fn read_once<B: SdBus>(
        &self,
        bus: &mut B,
        lba: u32,
        n: u32,
        out: &mut [[u8; BLOCK_LEN]],
    ) -> Result<(), SdioError> {
        let data = DataPhase::Read {
            len: BLOCK_LEN as u16,
            blocks: n,
        };
        let index = if n == 1 {
            cmd::READ_SINGLE_BLOCK
        } else {
            cmd::READ_MULTIPLE_BLOCK
        };
        send_r1(bus, index, self.address(lba), data, 0).await?;
        for block in out.iter_mut() {
            read_checked(bus, self.info.width, block).await?;
        }
        if n > 1 {
            self.stop(bus).await?;
        }
        Ok(())
    }

    /// Writes `data` to the blocks from `lba` (CMD24 for one; ACMD23, CMD25 and CMD12 for more), waiting for the
    /// card after each block and checking its status at the end; retried [`TRIES`] times in all after errors.
    pub async fn write_blocks<B: SdBus>(
        &self,
        bus: &mut B,
        lba: u32,
        data: &[[u8; BLOCK_LEN]],
    ) -> Result<(), SdioError> {
        let n = self.check_range(lba, data.len())?;
        let mut last = SdioError::OutOfRange;
        for _ in 0..TRIES {
            match self.write_once(bus, lba, n, data).await {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = e;
                    if let Err(e) = self.recover(bus).await {
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    async fn write_once<B: SdBus>(
        &self,
        bus: &mut B,
        lba: u32,
        n: u32,
        data: &[[u8; BLOCK_LEN]],
    ) -> Result<(), SdioError> {
        let phase = DataPhase::Write { blocks: n };
        if n == 1 {
            send_r1(bus, cmd::WRITE_BLOCK, self.address(lba), phase, 0).await?;
        } else {
            // Pre-erase hint: lets the card prepare all n blocks at once (faster, and harmless if ignored).
            let resp = send_app(
                bus,
                self.info.rca,
                cmd::ACMD_SET_WR_BLK_ERASE_COUNT,
                n,
                ResponseKind::R1,
                DataPhase::None,
            )
            .await?;
            parse_r1(&resp, cmd::ACMD_SET_WR_BLK_ERASE_COUNT, 0)?;
            send_r1(bus, cmd::WRITE_MULTIPLE_BLOCK, self.address(lba), phase, 0).await?;
        }
        let len = self.info.width.crc_len();
        for block in data {
            let crc = data_crc(self.info.width, block);
            let token = bus
                .write_data(block, crc.get(..len).unwrap_or(&[]), WRITE_TIMEOUT_MS)
                .await?;
            if token != 0b010 {
                return Err(SdioError::WriteRejected { token });
            }
            bus.wait_busy(WRITE_TIMEOUT_MS).await?;
        }
        if n > 1 {
            self.stop(bus).await?;
        }
        // Errors found while programming (write protection, ECC) show in the next status.
        self.status(bus).await?;
        Ok(())
    }
}

/// A multi-block read kept open while the reads follow on (SPEC §14.11.7): the file systems read one block at a time,
/// and a CMD17 per block waits the card's access time every time; here the first read sends CMD18 (to the card's
/// last block) and the next ones, while their blocks follow on, only take the next block off the bus (the bus stops
/// the clock while nobody reads). A jump, a write or [`ReadStream::close`] ends it with CMD12.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadStream {
    /// The block the open read delivers next (`None`: no read open).
    next: Option<u32>,
    /// Errors recovered from (the block was then read again with `read_blocks`), and the last of them.
    pub recovered: u32,
    pub last_error: Option<SdioError>,
}

impl ReadStream {
    pub const fn new() -> Self {
        ReadStream {
            next: None,
            recovered: 0,
            last_error: None,
        }
    }

    /// Whether a multi-block read is open (the card is not in the transfer state: close it before other commands).
    pub fn is_open(&self) -> bool {
        self.next.is_some()
    }

    /// Reads block `lba` into `out`, from the open read if it is next, else after closing it and opening one at
    /// `lba`. After an error the read is closed and the block read with [`Card::read_blocks`] (and its retries).
    pub async fn read<B: SdBus>(
        &mut self,
        card: &Card,
        bus: &mut B,
        lba: u32,
        out: &mut [u8; BLOCK_LEN],
    ) -> Result<(), SdioError> {
        card.check_range(lba, 1)?;
        if self.next != Some(lba) {
            self.close(card, bus).await?;
            let data = DataPhase::Read {
                len: BLOCK_LEN as u16,
                blocks: card.info.blocks - lba,
            };
            if let Err(e) = send_r1(bus, cmd::READ_MULTIPLE_BLOCK, card.address(lba), data, 0).await {
                self.note(e);
                let _ = card.recover(bus).await;
                return card
                    .read_blocks(bus, lba, core::array::from_mut(out))
                    .await
                    .map_err(|_| e);
            }
        }
        self.next = None;
        match read_checked(bus, card.info.width, out).await {
            Ok(()) => {
                // After the card's last block the read is over (CMD12 still due, which `close` sends).
                self.next = Some(lba.wrapping_add(1)).filter(|&n| n < card.info.blocks);
                if self.next.is_none() {
                    card.stop(bus).await?;
                }
                Ok(())
            }
            Err(e) => {
                self.note(e);
                card.recover(bus).await?;
                card.read_blocks(bus, lba, core::array::from_mut(out)).await
            }
        }
    }

    /// Ends the open read (CMD12, then the card is ready for other commands). Nothing to do if none is open.
    pub async fn close<B: SdBus>(&mut self, card: &Card, bus: &mut B) -> Result<(), SdioError> {
        if self.next.take().is_some()
            && let Err(e) = card.stop(bus).await
        {
            card.recover(bus).await.map_err(|_| e)?;
        }
        Ok(())
    }

    fn note(&mut self, e: SdioError) {
        self.recovered = self.recovered.wrapping_add(1);
        self.last_error = Some(e);
    }

    /// Forgets the open read without a command (the card was started anew, or has gone).
    pub fn forget(&mut self) {
        self.next = None;
    }
}

/// A multi-block write kept open while the writes follow on (SPEC §14.11.4): the PC's write(10) arrives a few
/// packets at a time, and a CMD24 per block waits the card's programming time every time; here [`WriteStream::begin`]
/// announces the run (its first block and length, for ACMD23's pre-erase count), the first write sends ACMD23 and
/// CMD25, and the next ones, while their blocks follow on, only send the block, check its CRC status (0b010) and wait
/// out busy. [`WriteStream::close`] sends CMD12 and then CMD13: its result is the run's (errors the card found while
/// programming show there), so a caller reports success only after `close`.
///
/// After an error the stream is closed (CMD12, and the card's status must be clean: an earlier block that failed
/// while programming fails the write) and the block is written again with [`Card::write_blocks`] (CMD24 and its
/// retries; counted in `recovered`); the next block opens a new CMD25.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteStream {
    /// The block the open write takes next (`None`: no write open).
    next: Option<u32>,
    /// The run announced by `begin` (`start..end`): a write opened inside it pre-erases up to `end`.
    start: u32,
    end: u32,
    /// Errors recovered from (the block was then written with `write_blocks`), and the last of them.
    pub recovered: u32,
    pub last_error: Option<SdioError>,
}

impl WriteStream {
    pub const fn new() -> Self {
        WriteStream {
            next: None,
            start: 0,
            end: 0,
            recovered: 0,
            last_error: None,
        }
    }

    /// Whether a multi-block write is open (the card is receiving: close it before other commands).
    pub fn is_open(&self) -> bool {
        self.next.is_some()
    }

    /// Announces a run of `n` blocks from `lba` (sends nothing; an open write that this run doesn't continue is
    /// closed at the first write). `OutOfRange` if the run doesn't fit on the card.
    pub fn begin(&mut self, card: &Card, lba: u32, n: u32) -> Result<(), SdioError> {
        card.check_range(lba, n as usize)?;
        self.start = lba;
        self.end = lba + n;
        Ok(())
    }

    /// Writes `data` to block `lba`: into the open write if `lba` is next, else after closing it and opening one at
    /// `lba` (pre-erasing up to the announced end). Busy is waited out before it returns.
    pub async fn write<B: SdBus>(
        &mut self,
        card: &Card,
        bus: &mut B,
        lba: u32,
        data: &[u8; BLOCK_LEN],
    ) -> Result<(), SdioError> {
        card.check_range(lba, 1)?;
        if self.next != Some(lba) {
            self.close(card, bus).await?;
            if !(self.start..self.end).contains(&lba) {
                // Not in the announced run: a run of its own, no pre-erase.
                self.start = lba;
                self.end = lba + 1;
            }
            if let Err(e) = self.open(card, bus, lba).await {
                return self.redo(card, bus, lba, data, e).await;
            }
        }
        self.next = None;
        let len = card.info.width.crc_len();
        let crc = data_crc(card.info.width, data);
        let sent = match bus
            .write_data(data, crc.get(..len).unwrap_or(&[]), WRITE_TIMEOUT_MS)
            .await
        {
            Ok(0b010) => bus.wait_busy(WRITE_TIMEOUT_MS).await.map_err(SdioError::from),
            Ok(token) => Err(SdioError::WriteRejected { token }),
            Err(e) => Err(SdioError::from(e)),
        };
        match sent {
            Ok(()) => {
                self.next = lba.checked_add(1).filter(|&n| n < card.info.blocks);
                if self.next.is_none() {
                    // The card's last block: nothing can follow, so end the write now.
                    card.stop(bus).await?;
                    card.status(bus).await?;
                }
                Ok(())
            }
            Err(e) => self.redo(card, bus, lba, data, e).await,
        }
    }

    /// ACMD23 (if more than one block is announced) and CMD25 at `lba`.
    async fn open<B: SdBus>(&mut self, card: &Card, bus: &mut B, lba: u32) -> Result<(), SdioError> {
        let n = self.end.saturating_sub(lba).max(1);
        if n > 1 {
            let resp = send_app(
                bus,
                card.info.rca,
                cmd::ACMD_SET_WR_BLK_ERASE_COUNT,
                n,
                ResponseKind::R1,
                DataPhase::None,
            )
            .await?;
            parse_r1(&resp, cmd::ACMD_SET_WR_BLK_ERASE_COUNT, 0)?;
        }
        send_r1(
            bus,
            cmd::WRITE_MULTIPLE_BLOCK,
            card.address(lba),
            DataPhase::Write { blocks: n },
            0,
        )
        .await?;
        self.next = Some(lba);
        Ok(())
    }

    /// After error `e` at block `lba`: ends the write (the blocks before must have been programmed cleanly), then
    /// writes the block on its own with [`Card::write_blocks`].
    async fn redo<B: SdBus>(
        &mut self,
        card: &Card,
        bus: &mut B,
        lba: u32,
        data: &[u8; BLOCK_LEN],
        e: SdioError,
    ) -> Result<(), SdioError> {
        self.next = None;
        self.recovered = self.recovered.wrapping_add(1);
        self.last_error = Some(e);
        card.recover(bus).await?;
        card.write_blocks(bus, lba, core::array::from_ref(data)).await
    }

    /// Ends the open write: CMD12, busy, then CMD13, whose error bits (a block that failed while programming) fail
    /// it. Nothing to do if none is open.
    pub async fn close<B: SdBus>(&mut self, card: &Card, bus: &mut B) -> Result<(), SdioError> {
        if self.next.take().is_none() {
            return Ok(());
        }
        let stopped = card.stop(bus).await;
        let status = card.status(bus).await;
        match (stopped, status) {
            (Ok(_), Ok(s)) if current_state(s) == STATE_TRAN => Ok(()),
            (Ok(_), Ok(s)) => {
                card.recover(bus).await?;
                Err(SdioError::CardStatus {
                    cmd: cmd::SEND_STATUS,
                    status: s,
                })
            }
            (Err(e), _) | (_, Err(e)) => {
                let _ = card.recover(bus).await;
                Err(e)
            }
        }
    }

    /// Forgets the open write without a command (the card was started anew, or has gone).
    pub fn forget(&mut self) {
        self.next = None;
    }
}

#[cfg(test)]
mod tests;

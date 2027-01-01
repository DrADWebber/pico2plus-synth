// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A 6502 (the C64's 6510 without its I/O port), for running SID tunes (PLAN M8.6, REQ ENG-11): every documented
//! opcode, decimal mode, the base cycle counts plus the page-crossing and branch-taken extras. Undocumented opcodes
//! run as 2-cycle no-ops (counted in `illegal`). Written from the public 6502 documentation.

/// The memory the CPU sees (the C64's RAM, with the SID and CIA in their places).
pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, value: u8);
}

const C: u8 = 0x01;
const Z: u8 = 0x02;
const I: u8 = 0x04;
const D: u8 = 0x08;
const B: u8 = 0x10;
const U: u8 = 0x20;
const V: u8 = 0x40;
const N: u8 = 0x80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub s: u8,
    pub p: u8,
    pub pc: u16,
    /// Cycles run since made.
    pub cycles: u64,
    /// Undocumented opcodes met (run as no-ops).
    pub illegal: u32,
}

#[derive(Clone, Copy)]
enum Mode {
    Imp,
    Acc,
    Imm,
    Zp,
    Zpx,
    Zpy,
    Abs,
    Abx,
    Aby,
    Ind,
    Izx,
    Izy,
    Rel,
}

#[derive(Clone, Copy)]
enum Op {
    Adc,
    And,
    Asl,
    Bcc,
    Bcs,
    Beq,
    Bit,
    Bmi,
    Bne,
    Bpl,
    Brk,
    Bvc,
    Bvs,
    Clc,
    Cld,
    Cli,
    Clv,
    Cmp,
    Cpx,
    Cpy,
    Dec,
    Dex,
    Dey,
    Eor,
    Inc,
    Inx,
    Iny,
    Jmp,
    Jsr,
    Lda,
    Ldx,
    Ldy,
    Lsr,
    Nop,
    Ora,
    Pha,
    Php,
    Pla,
    Plp,
    Rol,
    Ror,
    Rti,
    Rts,
    Sbc,
    Sec,
    Sed,
    Sei,
    Sta,
    Stx,
    Sty,
    Tax,
    Tay,
    Tsx,
    Txa,
    Txs,
    Tya,
    Ill,
}

/// (operation, mode, base cycles) per opcode.
const fn decode(op: u8) -> (Op, Mode, u8) {
    use Mode::*;
    use Op::*;
    match op {
        0x69 => (Adc, Imm, 2),
        0x65 => (Adc, Zp, 3),
        0x75 => (Adc, Zpx, 4),
        0x6D => (Adc, Abs, 4),
        0x7D => (Adc, Abx, 4),
        0x79 => (Adc, Aby, 4),
        0x61 => (Adc, Izx, 6),
        0x71 => (Adc, Izy, 5),
        0x29 => (And, Imm, 2),
        0x25 => (And, Zp, 3),
        0x35 => (And, Zpx, 4),
        0x2D => (And, Abs, 4),
        0x3D => (And, Abx, 4),
        0x39 => (And, Aby, 4),
        0x21 => (And, Izx, 6),
        0x31 => (And, Izy, 5),
        0x0A => (Asl, Acc, 2),
        0x06 => (Asl, Zp, 5),
        0x16 => (Asl, Zpx, 6),
        0x0E => (Asl, Abs, 6),
        0x1E => (Asl, Abx, 7),
        0x90 => (Bcc, Rel, 2),
        0xB0 => (Bcs, Rel, 2),
        0xF0 => (Beq, Rel, 2),
        0x24 => (Bit, Zp, 3),
        0x2C => (Bit, Abs, 4),
        0x30 => (Bmi, Rel, 2),
        0xD0 => (Bne, Rel, 2),
        0x10 => (Bpl, Rel, 2),
        0x00 => (Brk, Imp, 7),
        0x50 => (Bvc, Rel, 2),
        0x70 => (Bvs, Rel, 2),
        0x18 => (Clc, Imp, 2),
        0xD8 => (Cld, Imp, 2),
        0x58 => (Cli, Imp, 2),
        0xB8 => (Clv, Imp, 2),
        0xC9 => (Cmp, Imm, 2),
        0xC5 => (Cmp, Zp, 3),
        0xD5 => (Cmp, Zpx, 4),
        0xCD => (Cmp, Abs, 4),
        0xDD => (Cmp, Abx, 4),
        0xD9 => (Cmp, Aby, 4),
        0xC1 => (Cmp, Izx, 6),
        0xD1 => (Cmp, Izy, 5),
        0xE0 => (Cpx, Imm, 2),
        0xE4 => (Cpx, Zp, 3),
        0xEC => (Cpx, Abs, 4),
        0xC0 => (Cpy, Imm, 2),
        0xC4 => (Cpy, Zp, 3),
        0xCC => (Cpy, Abs, 4),
        0xC6 => (Dec, Zp, 5),
        0xD6 => (Dec, Zpx, 6),
        0xCE => (Dec, Abs, 6),
        0xDE => (Dec, Abx, 7),
        0xCA => (Dex, Imp, 2),
        0x88 => (Dey, Imp, 2),
        0x49 => (Eor, Imm, 2),
        0x45 => (Eor, Zp, 3),
        0x55 => (Eor, Zpx, 4),
        0x4D => (Eor, Abs, 4),
        0x5D => (Eor, Abx, 4),
        0x59 => (Eor, Aby, 4),
        0x41 => (Eor, Izx, 6),
        0x51 => (Eor, Izy, 5),
        0xE6 => (Inc, Zp, 5),
        0xF6 => (Inc, Zpx, 6),
        0xEE => (Inc, Abs, 6),
        0xFE => (Inc, Abx, 7),
        0xE8 => (Inx, Imp, 2),
        0xC8 => (Iny, Imp, 2),
        0x4C => (Jmp, Abs, 3),
        0x6C => (Jmp, Ind, 5),
        0x20 => (Jsr, Abs, 6),
        0xA9 => (Lda, Imm, 2),
        0xA5 => (Lda, Zp, 3),
        0xB5 => (Lda, Zpx, 4),
        0xAD => (Lda, Abs, 4),
        0xBD => (Lda, Abx, 4),
        0xB9 => (Lda, Aby, 4),
        0xA1 => (Lda, Izx, 6),
        0xB1 => (Lda, Izy, 5),
        0xA2 => (Ldx, Imm, 2),
        0xA6 => (Ldx, Zp, 3),
        0xB6 => (Ldx, Zpy, 4),
        0xAE => (Ldx, Abs, 4),
        0xBE => (Ldx, Aby, 4),
        0xA0 => (Ldy, Imm, 2),
        0xA4 => (Ldy, Zp, 3),
        0xB4 => (Ldy, Zpx, 4),
        0xAC => (Ldy, Abs, 4),
        0xBC => (Ldy, Abx, 4),
        0x4A => (Lsr, Acc, 2),
        0x46 => (Lsr, Zp, 5),
        0x56 => (Lsr, Zpx, 6),
        0x4E => (Lsr, Abs, 6),
        0x5E => (Lsr, Abx, 7),
        0xEA => (Nop, Imp, 2),
        0x09 => (Ora, Imm, 2),
        0x05 => (Ora, Zp, 3),
        0x15 => (Ora, Zpx, 4),
        0x0D => (Ora, Abs, 4),
        0x1D => (Ora, Abx, 4),
        0x19 => (Ora, Aby, 4),
        0x01 => (Ora, Izx, 6),
        0x11 => (Ora, Izy, 5),
        0x48 => (Pha, Imp, 3),
        0x08 => (Php, Imp, 3),
        0x68 => (Pla, Imp, 4),
        0x28 => (Plp, Imp, 4),
        0x2A => (Rol, Acc, 2),
        0x26 => (Rol, Zp, 5),
        0x36 => (Rol, Zpx, 6),
        0x2E => (Rol, Abs, 6),
        0x3E => (Rol, Abx, 7),
        0x6A => (Ror, Acc, 2),
        0x66 => (Ror, Zp, 5),
        0x76 => (Ror, Zpx, 6),
        0x6E => (Ror, Abs, 6),
        0x7E => (Ror, Abx, 7),
        0x40 => (Rti, Imp, 6),
        0x60 => (Rts, Imp, 6),
        0xE9 => (Sbc, Imm, 2),
        0xE5 => (Sbc, Zp, 3),
        0xF5 => (Sbc, Zpx, 4),
        0xED => (Sbc, Abs, 4),
        0xFD => (Sbc, Abx, 4),
        0xF9 => (Sbc, Aby, 4),
        0xE1 => (Sbc, Izx, 6),
        0xF1 => (Sbc, Izy, 5),
        0x38 => (Sec, Imp, 2),
        0xF8 => (Sed, Imp, 2),
        0x78 => (Sei, Imp, 2),
        0x85 => (Sta, Zp, 3),
        0x95 => (Sta, Zpx, 4),
        0x8D => (Sta, Abs, 4),
        0x9D => (Sta, Abx, 5),
        0x99 => (Sta, Aby, 5),
        0x81 => (Sta, Izx, 6),
        0x91 => (Sta, Izy, 6),
        0x86 => (Stx, Zp, 3),
        0x96 => (Stx, Zpy, 4),
        0x8E => (Stx, Abs, 4),
        0x84 => (Sty, Zp, 3),
        0x94 => (Sty, Zpx, 4),
        0x8C => (Sty, Abs, 4),
        0xAA => (Tax, Imp, 2),
        0xA8 => (Tay, Imp, 2),
        0xBA => (Tsx, Imp, 2),
        0x8A => (Txa, Imp, 2),
        0x9A => (Txs, Imp, 2),
        0x98 => (Tya, Imp, 2),
        _ => (Ill, Imp, 2),
    }
}

impl Cpu {
    pub const fn new() -> Self {
        Cpu {
            a: 0,
            x: 0,
            y: 0,
            s: 0xFF,
            p: U | I,
            pc: 0,
            cycles: 0,
            illegal: 0,
        }
    }

    fn flag(&mut self, f: u8, on: bool) {
        if on {
            self.p |= f;
        } else {
            self.p &= !f;
        }
    }

    fn nz(&mut self, v: u8) {
        self.flag(Z, v == 0);
        self.flag(N, v & 0x80 != 0);
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    fn fetch16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.fetch(bus);
        let hi = self.fetch(bus);
        u16::from_le_bytes([lo, hi])
    }

    pub fn push(&mut self, bus: &mut impl Bus, v: u8) {
        bus.write(0x0100 | u16::from(self.s), v);
        self.s = self.s.wrapping_sub(1);
    }

    pub fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.s = self.s.wrapping_add(1);
        bus.read(0x0100 | u16::from(self.s))
    }

    /// The operand's address for `mode` (and whether indexing crossed a page).
    fn address(&mut self, bus: &mut impl Bus, mode: Mode) -> (u16, bool) {
        let cross = |base: u16, a: u16| base & 0xFF00 != a & 0xFF00;
        match mode {
            Mode::Zp => (u16::from(self.fetch(bus)), false),
            Mode::Zpx => (u16::from(self.fetch(bus).wrapping_add(self.x)), false),
            Mode::Zpy => (u16::from(self.fetch(bus).wrapping_add(self.y)), false),
            Mode::Abs => (self.fetch16(bus), false),
            Mode::Abx => {
                let b = self.fetch16(bus);
                let a = b.wrapping_add(u16::from(self.x));
                (a, cross(b, a))
            }
            Mode::Aby => {
                let b = self.fetch16(bus);
                let a = b.wrapping_add(u16::from(self.y));
                (a, cross(b, a))
            }
            Mode::Ind => {
                // The 6502's page-wrap bug: JMP ($xxFF) takes the high byte from $xx00.
                let p = self.fetch16(bus);
                let lo = bus.read(p);
                let hi = bus.read((p & 0xFF00) | u16::from((p as u8).wrapping_add(1)));
                (u16::from_le_bytes([lo, hi]), false)
            }
            Mode::Izx => {
                let z = self.fetch(bus).wrapping_add(self.x);
                let lo = bus.read(u16::from(z));
                let hi = bus.read(u16::from(z.wrapping_add(1)));
                (u16::from_le_bytes([lo, hi]), false)
            }
            Mode::Izy => {
                let z = self.fetch(bus);
                let lo = bus.read(u16::from(z));
                let hi = bus.read(u16::from(z.wrapping_add(1)));
                let b = u16::from_le_bytes([lo, hi]);
                let a = b.wrapping_add(u16::from(self.y));
                (a, cross(b, a))
            }
            Mode::Imm => {
                let a = self.pc;
                self.pc = self.pc.wrapping_add(1);
                (a, false)
            }
            Mode::Rel => {
                let off = self.fetch(bus) as i8;
                (self.pc.wrapping_add(off as u16), false)
            }
            Mode::Imp | Mode::Acc => (0, false),
        }
    }

    fn adc(&mut self, v: u8) {
        let c = u16::from(self.p & C);
        if self.p & D != 0 {
            // Decimal (the NMOS 6502: N and V from the binary-ish intermediate, Z from the binary sum).
            let bin = u16::from(self.a) + u16::from(v) + c;
            let mut lo = u16::from(self.a & 0x0F) + u16::from(v & 0x0F) + c;
            let mut hi = u16::from(self.a >> 4) + u16::from(v >> 4);
            if lo > 9 {
                lo += 6;
                hi += 1;
            }
            let t = ((hi << 4) | (lo & 0x0F)) as u8;
            self.flag(N, t & 0x80 != 0);
            self.flag(V, (!(self.a ^ v) & (self.a ^ t) & 0x80) != 0);
            if hi > 9 {
                hi += 6;
            }
            self.flag(C, hi > 15);
            self.flag(Z, bin as u8 == 0);
            self.a = ((hi << 4) | (lo & 0x0F)) as u8;
        } else {
            let sum = u16::from(self.a) + u16::from(v) + c;
            let r = sum as u8;
            self.flag(C, sum > 0xFF);
            self.flag(V, (!(self.a ^ v) & (self.a ^ r) & 0x80) != 0);
            self.a = r;
            self.nz(r);
        }
    }

    fn sbc(&mut self, v: u8) {
        if self.p & D != 0 {
            let c = i16::from(self.p & C);
            let bin = i16::from(self.a) - i16::from(v) - (1 - c);
            let mut lo = i16::from(self.a & 0x0F) - i16::from(v & 0x0F) - (1 - c);
            let mut hi = i16::from(self.a >> 4) - i16::from(v >> 4);
            if lo < 0 {
                lo -= 6;
                hi -= 1;
            }
            if hi < 0 {
                hi -= 6;
            }
            let r = bin as u8;
            self.flag(C, bin >= 0);
            self.flag(V, ((self.a ^ v) & (self.a ^ r) & 0x80) != 0);
            self.nz(r);
            self.a = (((hi << 4) | (lo & 0x0F)) & 0xFF) as u8;
        } else {
            self.adc(!v);
        }
    }

    fn compare(&mut self, r: u8, v: u8) {
        self.flag(C, r >= v);
        self.nz(r.wrapping_sub(v));
    }

    /// Runs one instruction; returns its cycles.
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let opcode = self.fetch(bus);
        let (op, mode, base) = decode(opcode);
        let mut cycles = u32::from(base);
        let (addr, crossed) = self.address(bus, mode);
        // Reads pay a cycle for crossing a page; read-modify-writes and stores have it in their base count.
        let read_extra = u32::from(crossed && matches!(mode, Mode::Abx | Mode::Aby | Mode::Izy));
        let branch = |cpu: &mut Cpu, cond: bool| -> u32 {
            if cond {
                let extra = 1 + u32::from(cpu.pc & 0xFF00 != addr & 0xFF00);
                cpu.pc = addr;
                extra
            } else {
                0
            }
        };
        match op {
            Op::Adc => {
                let v = bus.read(addr);
                self.adc(v);
                cycles += read_extra;
            }
            Op::Sbc => {
                let v = bus.read(addr);
                self.sbc(v);
                cycles += read_extra;
            }
            Op::And | Op::Ora | Op::Eor | Op::Lda | Op::Ldx | Op::Ldy | Op::Cmp | Op::Cpx | Op::Cpy | Op::Bit => {
                let v = bus.read(addr);
                cycles += read_extra;
                match op {
                    Op::And => {
                        self.a &= v;
                        self.nz(self.a);
                    }
                    Op::Ora => {
                        self.a |= v;
                        self.nz(self.a);
                    }
                    Op::Eor => {
                        self.a ^= v;
                        self.nz(self.a);
                    }
                    Op::Lda => {
                        self.a = v;
                        self.nz(v);
                    }
                    Op::Ldx => {
                        self.x = v;
                        self.nz(v);
                    }
                    Op::Ldy => {
                        self.y = v;
                        self.nz(v);
                    }
                    Op::Cmp => self.compare(self.a, v),
                    Op::Cpx => self.compare(self.x, v),
                    Op::Cpy => self.compare(self.y, v),
                    _ => {
                        self.flag(Z, self.a & v == 0);
                        self.flag(N, v & 0x80 != 0);
                        self.flag(V, v & 0x40 != 0);
                    }
                }
            }
            Op::Asl | Op::Lsr | Op::Rol | Op::Ror | Op::Inc | Op::Dec => {
                let v = if let Mode::Acc = mode { self.a } else { bus.read(addr) };
                let c_in = self.p & C;
                let r = match op {
                    Op::Asl => {
                        self.flag(C, v & 0x80 != 0);
                        v << 1
                    }
                    Op::Lsr => {
                        self.flag(C, v & 1 != 0);
                        v >> 1
                    }
                    Op::Rol => {
                        self.flag(C, v & 0x80 != 0);
                        (v << 1) | c_in
                    }
                    Op::Ror => {
                        self.flag(C, v & 1 != 0);
                        (v >> 1) | (c_in << 7)
                    }
                    Op::Inc => v.wrapping_add(1),
                    _ => v.wrapping_sub(1),
                };
                self.nz(r);
                if let Mode::Acc = mode {
                    self.a = r;
                } else {
                    bus.write(addr, r);
                }
            }
            Op::Sta => bus.write(addr, self.a),
            Op::Stx => bus.write(addr, self.x),
            Op::Sty => bus.write(addr, self.y),
            Op::Bcc => cycles += branch(self, self.p & C == 0),
            Op::Bcs => cycles += branch(self, self.p & C != 0),
            Op::Beq => cycles += branch(self, self.p & Z != 0),
            Op::Bne => cycles += branch(self, self.p & Z == 0),
            Op::Bmi => cycles += branch(self, self.p & N != 0),
            Op::Bpl => cycles += branch(self, self.p & N == 0),
            Op::Bvc => cycles += branch(self, self.p & V == 0),
            Op::Bvs => cycles += branch(self, self.p & V != 0),
            Op::Jmp => self.pc = addr,
            Op::Jsr => {
                let ret = self.pc.wrapping_sub(1);
                self.push(bus, (ret >> 8) as u8);
                self.push(bus, ret as u8);
                self.pc = addr;
            }
            Op::Rts => {
                let lo = self.pull(bus);
                let hi = self.pull(bus);
                self.pc = u16::from_le_bytes([lo, hi]).wrapping_add(1);
            }
            Op::Rti => {
                self.p = (self.pull(bus) & !B) | U;
                let lo = self.pull(bus);
                let hi = self.pull(bus);
                self.pc = u16::from_le_bytes([lo, hi]);
            }
            Op::Brk => {
                let ret = self.pc.wrapping_add(1);
                self.push(bus, (ret >> 8) as u8);
                self.push(bus, ret as u8);
                self.push(bus, self.p | B | U);
                self.p |= I;
                let lo = bus.read(0xFFFE);
                let hi = bus.read(0xFFFF);
                self.pc = u16::from_le_bytes([lo, hi]);
            }
            Op::Pha => self.push(bus, self.a),
            Op::Php => self.push(bus, self.p | B | U),
            Op::Pla => {
                self.a = self.pull(bus);
                self.nz(self.a);
            }
            Op::Plp => self.p = (self.pull(bus) & !B) | U,
            Op::Clc => self.flag(C, false),
            Op::Sec => self.flag(C, true),
            Op::Cld => self.flag(D, false),
            Op::Sed => self.flag(D, true),
            Op::Cli => self.flag(I, false),
            Op::Sei => self.flag(I, true),
            Op::Clv => self.flag(V, false),
            Op::Dex => {
                self.x = self.x.wrapping_sub(1);
                self.nz(self.x);
            }
            Op::Dey => {
                self.y = self.y.wrapping_sub(1);
                self.nz(self.y);
            }
            Op::Inx => {
                self.x = self.x.wrapping_add(1);
                self.nz(self.x);
            }
            Op::Iny => {
                self.y = self.y.wrapping_add(1);
                self.nz(self.y);
            }
            Op::Tax => {
                self.x = self.a;
                self.nz(self.x);
            }
            Op::Tay => {
                self.y = self.a;
                self.nz(self.y);
            }
            Op::Tsx => {
                self.x = self.s;
                self.nz(self.x);
            }
            Op::Txa => {
                self.a = self.x;
                self.nz(self.a);
            }
            Op::Txs => self.s = self.x,
            Op::Tya => {
                self.a = self.y;
                self.nz(self.a);
            }
            Op::Nop => {}
            Op::Ill => self.illegal = self.illegal.saturating_add(1),
        }
        self.cycles += u64::from(cycles);
        cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>);

    impl Bus for Ram {
        fn read(&mut self, addr: u16) -> u8 {
            self.0[usize::from(addr)]
        }
        fn write(&mut self, addr: u16, value: u8) {
            self.0[usize::from(addr)] = value;
        }
    }

    /// Runs `code` at $1000 until BRK (vector $FFFE → $2000, which holds a stop marker); returns the CPU and RAM.
    fn run(code: &[u8], setup: impl FnOnce(&mut Cpu, &mut Ram)) -> (Cpu, Ram) {
        let mut ram = Ram(vec![0; 65536]);
        ram.0[0x1000..0x1000 + code.len()].copy_from_slice(code);
        ram.0[0xFFFE] = 0x00;
        ram.0[0xFFFF] = 0x20;
        let mut cpu = Cpu::new();
        cpu.pc = 0x1000;
        setup(&mut cpu, &mut ram);
        for _ in 0..10_000 {
            if cpu.pc == 0x2000 {
                break;
            }
            cpu.step(&mut ram);
        }
        (cpu, ram)
    }

    // REQ: ENG-11
    #[test]
    fn loads_stores_and_addressing_modes() {
        // LDA #$12; STA $40; LDX #$03; LDA $3D,X ($40); STA $0300,X; LDY #$04; LDA ($50),Y; BRK
        let (cpu, ram) = run(
            &[
                0xA9, 0x12, 0x85, 0x40, 0xA2, 0x03, 0xB5, 0x3D, 0x9D, 0x00, 0x03, 0xA0, 0x04, 0xB1, 0x50, 0x00,
            ],
            |_, r| {
                r.0[0x50] = 0x00;
                r.0[0x51] = 0x30;
                r.0[0x3004] = 0x99;
            },
        );
        assert_eq!(ram.0[0x40], 0x12);
        assert_eq!(ram.0[0x0303], 0x12);
        assert_eq!((cpu.a, cpu.x, cpu.y), (0x99, 3, 4));
        assert!(cpu.p & N != 0 && cpu.p & Z == 0);
        // (zp,X) and the JMP ($xxFF) page bug.
        let (cpu, _) = run(&[0xA2, 0x02, 0xA1, 0x60, 0x6C, 0xFF, 0x30], |_, r| {
            r.0[0x62] = 0x00;
            r.0[0x63] = 0x40;
            r.0[0x4000] = 0x55;
            r.0[0x30FF] = 0x00;
            r.0[0x3000] = 0x20; // the bug: high byte from $3000, so → $2000 (stop)
            r.0[0x3100] = 0x50;
            // Where a JMP without the bug would go: code that leaves a different mark.
            r.0[0x5000] = 0xA9;
            r.0[0x5001] = 0xEE;
        });
        assert_eq!((cpu.a, cpu.pc), (0x55, 0x2000));
    }

    // REQ: ENG-11
    #[test]
    fn arithmetic_sets_carry_overflow_and_decimal_results() {
        let adc = |a: u8, v: u8, c: bool, d: bool| {
            let mut code = vec![if c { 0x38 } else { 0x18 }];
            if d {
                code.push(0xF8);
            }
            code.extend([0xA9, a, 0x69, v, 0x00]);
            let (cpu, _) = run(&code, |_, _| {});
            (cpu.a, cpu.p & C != 0, cpu.p & V != 0)
        };
        assert_eq!(adc(0x50, 0x50, false, false), (0xA0, false, true), "signed overflow");
        assert_eq!(adc(0xFF, 0x01, false, false), (0x00, true, false));
        assert_eq!(adc(0x09, 0x01, false, true), (0x10, false, false), "BCD 9 + 1");
        assert_eq!(adc(0x99, 0x01, false, true), (0x00, true, false), "BCD 99 + 1");
        assert_eq!(adc(0x45, 0x37, true, true).0, 0x83, "BCD 45 + 37 + 1");
        let sbc = |a: u8, v: u8, c: bool, d: bool| {
            let mut code = vec![if c { 0x38 } else { 0x18 }];
            if d {
                code.push(0xF8);
            }
            code.extend([0xA9, a, 0xE9, v, 0x00]);
            let (cpu, _) = run(&code, |_, _| {});
            (cpu.a, cpu.p & C != 0)
        };
        assert_eq!(sbc(0x50, 0x30, true, false), (0x20, true));
        assert_eq!(sbc(0x30, 0x50, true, false), (0xE0, false), "borrow");
        assert_eq!(sbc(0x10, 0x01, true, true), (0x09, true), "BCD 10 − 1");
        assert_eq!(sbc(0x00, 0x01, true, true), (0x99, false), "BCD 0 − 1");
        // Shifts and rotates through carry; compare.
        let (cpu, _) = run(&[0x38, 0xA9, 0x81, 0x6A, 0x00], |_, _| {}); // SEC; LDA #$81; ROR A
        assert_eq!((cpu.a, cpu.p & C != 0), (0xC0, true));
        let (cpu, _) = run(&[0xA9, 0x40, 0xC9, 0x40, 0x00], |_, _| {}); // CMP equal
        assert!(cpu.p & Z != 0 && cpu.p & C != 0);
    }

    // REQ: ENG-11
    #[test]
    fn branches_subroutines_stack_and_interrupt_return() {
        // A loop: LDX #5; loop: DEX; BNE loop; then JSR sub; BRK. sub: LDA #$42; RTS.
        let (cpu, _) = run(&[0xA2, 0x05, 0xCA, 0xD0, 0xFD, 0x20, 0x00, 0x11, 0x00], |_, r| {
            r.0[0x1100] = 0xA9;
            r.0[0x1101] = 0x42;
            r.0[0x1102] = 0x60;
        });
        assert_eq!((cpu.x, cpu.a), (0, 0x42));
        // PHA/PLA/PHP/PLP and RTI.
        let (cpu, _) = run(&[0xA9, 0x77, 0x48, 0xA9, 0x00, 0x68, 0x00], |_, _| {});
        assert_eq!(cpu.a, 0x77);
        // An interrupt frame by hand: push $20,$00 and status, RTI → $2000.
        let (cpu, _) = run(&[0xA9, 0x20, 0x48, 0xA9, 0x00, 0x48, 0xA9, 0xC3, 0x48, 0x40], |_, _| {});
        assert_eq!(cpu.pc, 0x2000);
        assert_eq!(cpu.p & (C | Z | V | N), C | Z | V | N);
    }

    // REQ: ENG-11
    #[test]
    fn cycle_counts_include_page_crossings_and_taken_branches() {
        let cycles = |code: &[u8], setup: fn(&mut Cpu)| {
            let mut ram = Ram(vec![0; 65536]);
            ram.0[0x10F0..0x10F0 + code.len()].copy_from_slice(code);
            let mut cpu = Cpu::new();
            cpu.pc = 0x10F0;
            setup(&mut cpu);
            cpu.step(&mut ram)
        };
        assert_eq!(cycles(&[0xBD, 0x80, 0x30], |c| c.x = 0x10), 4, "LDA abs,X same page");
        assert_eq!(cycles(&[0xBD, 0xF8, 0x30], |c| c.x = 0x10), 5, "LDA abs,X crosses");
        assert_eq!(cycles(&[0x9D, 0xF8, 0x30], |c| c.x = 0x10), 5, "STA abs,X always 5");
        assert_eq!(cycles(&[0xD0, 0x02], |c| c.p &= !Z), 3, "BNE taken");
        assert_eq!(cycles(&[0xD0, 0x02], |c| c.p |= Z), 2, "BNE not taken");
        assert_eq!(cycles(&[0xD0, 0x20], |c| c.p &= !Z), 4, "BNE taken across a page");
        assert_eq!(cycles(&[0x20, 0x00, 0x20], |_| {}), 6, "JSR");
        assert_eq!(cycles(&[0xFE, 0x00, 0x20], |_| {}), 7, "INC abs,X");
        // Undocumented opcodes are 2-cycle no-ops, counted.
        let mut ram = Ram(vec![0; 65536]);
        ram.0[0] = 0x02;
        let mut cpu = Cpu::new();
        assert_eq!(cpu.step(&mut ram), 2);
        assert_eq!(cpu.illegal, 1);
    }
}

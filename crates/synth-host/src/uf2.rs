// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `synth-host uf2`: firmware ELF → UF2 for the RP2350's drag-and-drop bootloader (PLAN M0.2).
//!
//! The UF2 format and constants follow the pico-sdk (`boot/uf2.h`) and picotool (`elf2uf2.cpp`):
//! 512-byte blocks, each carrying 256 bytes for one flash page, with the RP2350 Arm-secure family id.
//! (The `elf2uf2-rs` crate only knows the RP2040, hence this small converter.)

use std::collections::BTreeMap;

const MAGIC_START0: u32 = 0x0A32_4655;
const MAGIC_START1: u32 = 0x9E5D_5157;
const MAGIC_END: u32 = 0x0AB1_6F30;
const FLAG_FAMILY_ID_PRESENT: u32 = 0x0000_2000;
const FLAG_EXTENSION_FLAGS_PRESENT: u32 = 0x0000_8000;
pub const RP2350_ARM_S_FAMILY_ID: u32 = 0xE48B_FF59;
const ABSOLUTE_FAMILY_ID: u32 = 0xE48B_FF57;
const EXTENSION_RP2_IGNORE_BLOCK: u32 = 0x9957_E304;
const PAGE: u32 = 256;
/// Where picotool puts the RP2350-E10 workaround block by default (the last page of 16 MB of flash).
const ABS_BLOCK_ADDR: u32 = 0x1100_0000 - PAGE;

const FLASH: core::ops::Range<u32> = 0x1000_0000..0x1100_0000;
const SRAM: core::ops::Range<u32> = 0x2000_0000..0x2008_2000;

/// What the converter found in the ELF.
#[derive(Debug, PartialEq)]
pub struct Image {
    /// Flash page address → 256 bytes.
    pub pages: BTreeMap<u32, [u8; PAGE as usize]>,
    /// Bytes loaded into flash (code, constants, initial values of `.data`).
    pub flash_bytes: u32,
    /// Bytes of SRAM taken by statics (`.data`, `.bss`, `.uninit`, the code overlay once: its members share their
    /// addresses, PLAN M8.22); the stacks come on top.
    pub ram_bytes: u32,
    /// Software double-precision routines linked in (`__aeabi_d…`): signs of slow f64 maths on the M33.
    pub soft_f64: Vec<String>,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| "ELF file is truncated".to_string())
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "ELF file is truncated".to_string())
}

/// Reads the loadable segments (by load address) and the RAM sections of a 32-bit little-endian Arm ELF.
pub fn read_elf(elf: &[u8]) -> Result<Image, String> {
    if elf.get(0..4) != Some(b"\x7fELF".as_slice()) || elf.get(4) != Some(&1) || elf.get(5) != Some(&1) {
        return Err("not a 32-bit little-endian ELF file".to_string());
    }
    if u16_at(elf, 0x12)? != 40 {
        return Err("not an Arm ELF file".to_string());
    }
    let (phoff, phentsize, phnum) = (
        u32_at(elf, 0x1C)? as usize,
        usize::from(u16_at(elf, 0x2A)?),
        usize::from(u16_at(elf, 0x2C)?),
    );
    let mut image = Image {
        pages: BTreeMap::new(),
        flash_bytes: 0,
        ram_bytes: 0,
        soft_f64: Vec::new(),
    };
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let (p_type, offset, paddr, filesz) = (
            u32_at(elf, ph)?,
            u32_at(elf, ph + 4)? as usize,
            u32_at(elf, ph + 12)?,
            u32_at(elf, ph + 16)?,
        );
        if p_type != 1 || filesz == 0 {
            continue; // not PT_LOAD, or nothing stored in the file (e.g. .bss)
        }
        let end = paddr.checked_add(filesz).ok_or("segment address overflows")?;
        if !FLASH.contains(&paddr) || end > FLASH.end {
            return Err(format!("segment at {paddr:#010x}..{end:#010x} is not in flash"));
        }
        let data = elf
            .get(offset..offset + filesz as usize)
            .ok_or("ELF file is truncated")?;
        for (k, byte) in data.iter().enumerate() {
            let addr = paddr + k as u32;
            image.pages.entry(addr & !(PAGE - 1)).or_insert([0; PAGE as usize])[(addr % PAGE) as usize] = *byte;
        }
        image.flash_bytes += filesz;
    }
    let (shoff, shentsize, shnum) = (
        u32_at(elf, 0x20)? as usize,
        usize::from(u16_at(elf, 0x2E)?),
        usize::from(u16_at(elf, 0x30)?),
    );
    // SRAM ranges of the sections: overlapping ones (the code overlay's members) count once.
    let mut ram: Vec<(u32, u32)> = Vec::new();
    for i in 0..shnum {
        let sh = shoff + i * shentsize;
        let (sh_type, flags, addr) = (u32_at(elf, sh + 4)?, u32_at(elf, sh + 8)?, u32_at(elf, sh + 12)?);
        let (offset, size, link) = (
            u32_at(elf, sh + 16)? as usize,
            u32_at(elf, sh + 20)?,
            u32_at(elf, sh + 24)? as usize,
        );
        if flags & 0x2 != 0 && SRAM.contains(&addr) {
            ram.push((addr, addr.saturating_add(size))); // SHF_ALLOC section placed in SRAM
        }
        if sh_type == 2 {
            // SHT_SYMTAB: look for software double-precision routines.
            let str_off = u32_at(elf, shoff + link * shentsize + 16)? as usize;
            for sym in (offset..offset + size as usize).step_by(16) {
                let start = str_off + u32_at(elf, sym)? as usize;
                let sym_size = u32_at(elf, sym + 8)?;
                let end = elf
                    .get(start..)
                    .and_then(|b| b.iter().position(|&c| c == 0))
                    .map_or(start, |e| start + e);
                let name = String::from_utf8_lossy(elf.get(start..end).unwrap_or_default()).into_owned();
                if sym_size > 0 && name.starts_with("__aeabi_d") && !image.soft_f64.contains(&name) {
                    image.soft_f64.push(name);
                }
            }
        }
    }
    ram.sort_unstable();
    let mut covered_to = 0u32;
    for (start, end) in ram {
        let start = start.max(covered_to);
        if end > start {
            image.ram_bytes += end - start;
            covered_to = end;
        }
    }
    if image.pages.is_empty() {
        return Err("no loadable segments in flash".to_string());
    }
    Ok(image)
}

fn block(target: u32, block_no: u32, num_blocks: u32, flags: u32, family: u32, data: &[u8]) -> [u8; 512] {
    let mut b = [0u8; 512];
    for (k, word) in [
        MAGIC_START0,
        MAGIC_START1,
        flags,
        target,
        PAGE,
        block_no,
        num_blocks,
        family,
    ]
    .iter()
    .enumerate()
    {
        b[k * 4..k * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    b[32..32 + data.len()].copy_from_slice(data);
    b[508..512].copy_from_slice(&MAGIC_END.to_le_bytes());
    b
}

/// The UF2 file. With `abs_block`, a first block for erratum RP2350-E10 is added, as `picotool --abs-block` does.
pub fn to_uf2(image: &Image, abs_block: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if abs_block {
        let mut data = [0xEFu8; PAGE as usize + 4];
        data[PAGE as usize..].copy_from_slice(&EXTENSION_RP2_IGNORE_BLOCK.to_le_bytes());
        let flags = FLAG_FAMILY_ID_PRESENT | FLAG_EXTENSION_FLAGS_PRESENT;
        out.extend_from_slice(&block(ABS_BLOCK_ADDR, 0, 2, flags, ABSOLUTE_FAMILY_ID, &data));
    }
    let n = image.pages.len() as u32;
    for (i, (addr, page)) in image.pages.iter().enumerate() {
        out.extend_from_slice(&block(
            *addr,
            i as u32,
            n,
            FLAG_FAMILY_ID_PRESENT,
            RP2350_ARM_S_FAMILY_ID,
            page,
        ));
    }
    out
}

/// Adds the built-in sounds' blob (PLAN M10.7, `synth-host sounds build`) to the image at its own place in flash
/// (`synth_core::sounds::FLASH_AT`), apart from the program; refused if the program's pages reach it (the overlays'
/// bytes at 12 MiB lie after it), if it is longer than its region or if it isn't a valid blob.
pub fn add_sounds(image: &mut Image, blob: &[u8]) -> Result<(), String> {
    use synth_core::sounds::{Blob, FLASH_AT, FLASH_LEN};
    let parsed = Blob::parse(blob).map_err(|e| format!("not a sounds blob: {e:?}"))?;
    parsed
        .verify()
        .map_err(|e| format!("the sounds blob is damaged: {e:?}"))?;
    let region = FLASH_AT..FLASH_AT + FLASH_LEN;
    if blob.len() > FLASH_LEN as usize {
        return Err(format!(
            "the sounds blob ({} bytes) is longer than its {} MiB",
            blob.len(),
            FLASH_LEN >> 20
        ));
    }
    if let Some(a) = image.pages.keys().find(|&&a| a < region.end && a + PAGE > region.start) {
        return Err(format!(
            "the program reaches 0x{a:08X}, inside the sounds' region at 0x{:08X}: no room for them",
            region.start
        ));
    }
    for (k, piece) in blob.chunks(PAGE as usize).enumerate() {
        let mut page = [0xFFu8; PAGE as usize];
        page[..piece.len()].copy_from_slice(piece);
        image.pages.insert(FLASH_AT + k as u32 * PAGE, page);
    }
    Ok(())
}

/// `synth-host uf2 <firmware.elf> -o <out.uf2> [--abs-block] [--sounds <blob>]`
pub fn run(args: &[String]) -> Result<(), String> {
    let usage = "usage: synth-host uf2 <firmware.elf> -o <out.uf2> [--abs-block] [--sounds <blob>]";
    let mut rest: Vec<&String> = args.iter().collect();
    let mut sounds = None;
    if let Some(i) = rest.iter().position(|a| *a == "--sounds") {
        sounds = Some(rest.get(i + 1).ok_or(usage)?.to_string());
        rest.drain(i..i + 2);
    }
    let (elf_path, out_path, abs) = match rest[..] {
        [elf, flag, out] if flag == "-o" => (elf, out, false),
        [elf, flag, out, abs] if flag == "-o" && abs == "--abs-block" => (elf, out, true),
        _ => return Err(usage.to_string()),
    };
    let elf = std::fs::read(elf_path).map_err(|e| format!("cannot read {elf_path}: {e}"))?;
    let mut image = read_elf(&elf).map_err(|e| format!("{elf_path}: {e}"))?;
    if !image.soft_f64.is_empty() {
        return Err(format!(
            "{elf_path}: software double-precision routines are linked in ({}): some code does f64 maths, which is \
             very slow on the Cortex-M33 (often a libm function such as exp2f/sinf/cosf/tanf). No UF2 written.",
            image.soft_f64.join(", ")
        ));
    }
    let mut extra = String::new();
    if let Some(path) = sounds {
        let blob = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
        add_sounds(&mut image, &blob)?;
        extra = format!(
            "; built-in sounds {:.1} KB at 0x{:08X}",
            blob.len() as f64 / 1024.0,
            synth_core::sounds::FLASH_AT
        );
    }
    let uf2 = to_uf2(&image, abs);
    std::fs::write(out_path, &uf2).map_err(|e| format!("cannot write {out_path}: {e}"))?;
    println!(
        "wrote {out_path}: {} blocks; flash {:.1} KB of 14336 KB; static RAM {:.1} KB of 520 KB (stacks not included){extra}",
        uf2.len() / 512,
        f64::from(image.flash_bytes) / 1024.0,
        f64::from(image.ram_bytes) / 1024.0
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal Arm ELF: one PT_LOAD of `data` at `paddr`, plus one 1000-byte SRAM section (.bss-like).
    fn tiny_elf(paddr: u32, data: &[u8]) -> Vec<u8> {
        elf_with_ram(paddr, data, &[(0x2000_0100, 1000)])
    }

    /// [`tiny_elf`] with these SRAM sections (address, size).
    fn elf_with_ram(paddr: u32, data: &[u8], ram: &[(u32, u32)]) -> Vec<u8> {
        let mut e = vec![0u8; 0x34];
        e[0..4].copy_from_slice(b"\x7fELF");
        e[4] = 1; // 32-bit
        e[5] = 1; // little-endian
        e[0x12..0x14].copy_from_slice(&40u16.to_le_bytes()); // Arm
        let phoff = e.len() as u32;
        e[0x1C..0x20].copy_from_slice(&phoff.to_le_bytes());
        e[0x2A..0x2C].copy_from_slice(&32u16.to_le_bytes());
        e[0x2C..0x2E].copy_from_slice(&1u16.to_le_bytes());
        let data_off = phoff + 32;
        let mut ph = [0u8; 32];
        for (k, v) in [1u32, data_off, paddr, paddr, data.len() as u32, data.len() as u32]
            .iter()
            .enumerate()
        {
            ph[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        e.extend_from_slice(&ph);
        e.extend_from_slice(data);
        let shoff = e.len() as u32;
        e[0x20..0x24].copy_from_slice(&shoff.to_le_bytes());
        e[0x2E..0x30].copy_from_slice(&40u16.to_le_bytes());
        e[0x30..0x32].copy_from_slice(&(ram.len() as u16).to_le_bytes());
        for &(addr, size) in ram {
            let mut sh = [0u8; 40];
            sh[8..12].copy_from_slice(&2u32.to_le_bytes()); // SHF_ALLOC
            sh[12..16].copy_from_slice(&addr.to_le_bytes());
            sh[20..24].copy_from_slice(&size.to_le_bytes());
            e.extend_from_slice(&sh);
        }
        e
    }

    #[test]
    fn overlapping_sram_sections_count_once() {
        // Two overlay members at one address (300 and 500 bytes), a section after them, one overlapping the end.
        let ram = [
            (0x2000_0800, 300),
            (0x2000_0800, 500),
            (0x2000_1000, 100),
            (0x2000_1050, 100),
        ];
        let image = read_elf(&elf_with_ram(0x1000_0000, &[1], &ram)).unwrap();
        assert_eq!(image.ram_bytes, 500 + 180);
    }

    fn word(b: &[u8], i: usize) -> u32 {
        u32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
    }

    #[test]
    fn blocks_have_the_rp2350_layout() {
        // 300 bytes starting 16 bytes into a page: two pages.
        let data: Vec<u8> = (0..300u32).map(|i| i as u8).collect();
        let image = read_elf(&tiny_elf(0x1000_0010, &data)).unwrap();
        assert_eq!((image.flash_bytes, image.ram_bytes), (300, 1000));
        let uf2 = to_uf2(&image, false);
        assert_eq!(uf2.len(), 2 * 512);
        let b0 = &uf2[..512];
        assert_eq!(
            [
                word(b0, 0),
                word(b0, 1),
                word(b0, 2),
                word(b0, 3),
                word(b0, 4),
                word(b0, 5),
                word(b0, 6),
                word(b0, 7)
            ],
            [
                MAGIC_START0,
                MAGIC_START1,
                FLAG_FAMILY_ID_PRESENT,
                0x1000_0000,
                256,
                0,
                2,
                RP2350_ARM_S_FAMILY_ID
            ]
        );
        assert_eq!(word(b0, 127), MAGIC_END);
        assert_eq!(&b0[32..48], &[0u8; 16]); // padding before the data
        assert_eq!(b0[48], 0);
        assert_eq!(b0[49], 1);
        let b1 = &uf2[512..];
        assert_eq!((word(b1, 3), word(b1, 5)), (0x1000_0100, 1));
        assert_eq!(b1[32], (256 - 16) as u8); // byte 240 of the data
    }

    #[test]
    fn abs_block_comes_first() {
        let image = read_elf(&tiny_elf(0x1000_0000, &[1, 2, 3])).unwrap();
        let uf2 = to_uf2(&image, true);
        assert_eq!(uf2.len(), 2 * 512);
        let b0 = &uf2[..512];
        assert_eq!(
            (word(b0, 3), word(b0, 6), word(b0, 7)),
            (0x10FF_FF00, 2, ABSOLUTE_FAMILY_ID)
        );
        assert_eq!(word(b0, 2), FLAG_FAMILY_ID_PRESENT | FLAG_EXTENSION_FLAGS_PRESENT);
        assert!(b0[32..32 + 256].iter().all(|&x| x == 0xEF));
        assert_eq!(word(&b0[32 + 256..], 0), EXTENSION_RP2_IGNORE_BLOCK);
        assert_eq!(word(&uf2[512..], 7), RP2350_ARM_S_FAMILY_ID);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(read_elf(b"not an elf").is_err());
        assert!(
            read_elf(&tiny_elf(0x2000_0000, &[1]))
                .unwrap_err()
                .contains("not in flash")
        );
        let mut truncated = tiny_elf(0x1000_0000, &[1, 2, 3]);
        truncated.truncate(0x40);
        assert!(read_elf(&truncated).is_err());
    }

    // REQ: BRD-1
    #[test]
    fn the_sounds_go_at_their_own_address_apart_from_the_program() {
        use synth_core::sounds::{FLASH_AT, Kind, blob_len, write};
        let data = vec![9u8; 700];
        let entries = [(Kind::Kit, "k", &data[..])];
        let mut blob = vec![0; blob_len(&entries)];
        write(&entries, &mut blob).unwrap();
        let mut image = read_elf(&tiny_elf(0x1000_0000, &[1, 2, 3, 4])).unwrap();
        let before: Vec<u32> = image.pages.keys().copied().collect();
        add_sounds(&mut image, &blob).unwrap();
        // The program's pages are as they were; the blob's follow at FLASH_AT, its last page padded with 0xFF.
        assert!(before.iter().all(|a| image.pages.contains_key(a)));
        let n = blob.len().div_ceil(256);
        assert_eq!(image.pages.len(), before.len() + n);
        assert_eq!(&image.pages[&FLASH_AT][..8], b"FJSOUNDS");
        let last = image.pages[&(FLASH_AT + (n as u32 - 1) * 256)];
        assert_eq!(last[255], 0xFF);
        // A program reaching the region, or a damaged blob, is refused.
        let mut big = read_elf(&tiny_elf(FLASH_AT - 256, &[0; 512])).unwrap();
        assert!(add_sounds(&mut big, &blob).unwrap_err().contains("reaches"));
        let mut bad = blob.clone();
        let at = bad.len() - 8;
        bad[at] ^= 1;
        assert!(add_sounds(&mut image, &bad).is_err());
    }
}

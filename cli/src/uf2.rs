//! ELF -> UF2. Takes the loadable segments in flash (by physical address) and splits
//! them into 256-byte UF2 blocks.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use object::elf::{EM_RISCV, PT_LOAD};
use object::read::elf::{ElfFile32, FileHeader, ProgramHeader};
use object::{Object, ObjectSection};

pub const RP2040: u32 = 0xe48b_ff56;
pub const RP2350_ARM_S: u32 = 0xe48b_ff59;
pub const RP2350_RISCV: u32 = 0xe48b_ff5a;

const FLASH: std::ops::Range<u32> = 0x1000_0000..0x1400_0000;
const PAGE: u32 = 256;
const FLAG_FAMILY_ID: u32 = 0x0000_2000;

/// The chip an ELF was built for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Chip {
    Rp2040,
    Rp2350,
}

/// An ELF's flash contents and what it says about the chip.
pub struct Elf {
    is_riscv: bool,
    /// From the Arm core in `.ARM.attributes`; `None` if the ELF doesn't say.
    arm_chip: Option<Chip>,
    /// Flash page address -> 256 bytes of content
    pages: BTreeMap<u32, [u8; PAGE as usize]>,
}

pub fn parse(data: &[u8]) -> Result<Elf> {
    let elf = ElfFile32::<object::Endianness>::parse(data).context("not a 32-bit ELF file")?;
    let endian = elf.endian();
    let header = elf.elf_header();
    let is_riscv = header.e_machine(endian) == EM_RISCV;
    let arm_chip = elf
        .section_by_name(".ARM.attributes")
        .and_then(|s| s.data().ok())
        .and_then(cpu_arch)
        .and_then(|arch| match arch {
            // v6-M, v6S-M: Cortex-M0+
            11 | 12 => Some(Chip::Rp2040),
            // v8-M baseline / mainline: Cortex-M33
            16 | 17 => Some(Chip::Rp2350),
            _ => None,
        });

    let mut pages = BTreeMap::new();
    for ph in header.program_headers(endian, data)? {
        if ph.p_type(endian) != PT_LOAD || ph.p_filesz(endian) == 0 {
            continue;
        }
        let start = ph.p_paddr(endian);
        if !FLASH.contains(&start) {
            continue;
        }
        let bytes = ph
            .data(endian, data)
            .map_err(|()| anyhow::anyhow!("invalid segment data"))?;
        let len = u32::try_from(bytes.len()).context("ELF segment exceeds 4 GiB")?;
        let end = start
            .checked_add(len)
            .context("ELF segment address overflow")?;
        if end > FLASH.end {
            bail!("segment 0x{start:08x}..0x{end:08x} is outside flash");
        }
        for (addr, &b) in (start..end).zip(bytes) {
            let page = pages
                .entry(addr & !(PAGE - 1))
                .or_insert([0u8; PAGE as usize]);
            page[(addr % PAGE) as usize] = b;
        }
    }
    if pages.is_empty() {
        bail!("ELF has no data in flash (0x10000000..)");
    }
    Ok(Elf {
        is_riscv,
        arm_chip,
        pages,
    })
}

/// Reads an unsigned LEB128 number (7 bits per byte, high bit: more bytes follow).
fn uleb128(data: &mut &[u8]) -> Option<u32> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let (&b, rest) = data.split_first()?;
        *data = rest;
        value |= u32::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn skip_string(data: &mut &[u8]) -> Option<()> {
    let end = data.iter().position(|&b| b == 0)?;
    *data = &data[end + 1..];
    Some(())
}

/// `Tag_CPU_arch` from the "aeabi" build attributes (ARM ELF ABI, "Build Attributes").
fn cpu_arch(section: &[u8]) -> Option<u32> {
    const TAG_FILE: u8 = 1;
    const TAG_CPU_ARCH: u32 = 6;
    let mut data = section.strip_prefix(b"A")?;
    while data.len() >= 4 {
        let len = u32::from_le_bytes(data[..4].try_into().ok()?) as usize;
        let sub = data.get(4..len)?;
        data = &data[len..];
        let Some(mut attrs) = sub.strip_prefix(b"aeabi\0") else {
            continue;
        };
        // Only the file-wide attributes: tag, size (including both), attributes.
        if attrs.first() != Some(&TAG_FILE) {
            continue;
        }
        let size = u32::from_le_bytes(attrs.get(1..5)?.try_into().ok()?) as usize;
        attrs = attrs.get(5..size)?;
        while !attrs.is_empty() {
            let tag = uleb128(&mut attrs)?;
            match tag {
                TAG_CPU_ARCH => return uleb128(&mut attrs),
                // Tag_CPU_raw_name, Tag_CPU_name, and odd tags above 32: strings.
                4 | 5 => skip_string(&mut attrs)?,
                t if t > 32 && t % 2 == 1 => skip_string(&mut attrs)?,
                // Tag_compatibility: a number and a string.
                32 => {
                    uleb128(&mut attrs)?;
                    skip_string(&mut attrs)?;
                }
                _ => {
                    uleb128(&mut attrs)?;
                }
            }
        }
    }
    None
}

impl Elf {
    /// Picks the family ID from the ELF and, for `unprobe run`, the chip on the BOOTSEL drive
    /// (`Some(true)`: RP2040). Refuses an ELF built for the other chip: it would be written
    /// but couldn't start.
    pub fn family(&self, board_rp2040: Option<bool>) -> Result<u32> {
        let hint = "The board stays in BOOTSEL. (`--family` skips this check.)";
        match (board_rp2040, self.arm_chip) {
            (Some(true), Some(Chip::Rp2350)) => bail!(
                "this ELF is built for the RP2350 (Cortex-M33), but the board is an RP2040 \
                 (e.g. a Pico W). Plug in the RP2350 board, or build for the RP2040: in Rust for \
                 thumbv6m-none-eabi with embassy-rp's `rp2040` feature, in C with an RP2040 \
                 PICO_BOARD (pico, pico_w). {hint}"
            ),
            (Some(false), Some(Chip::Rp2040)) => bail!(
                "this ELF is built for the RP2040 (Cortex-M0+), but the board is an RP2350 \
                 (e.g. a Pico 2). Plug in the RP2040 board, or build for the RP2350: in Rust for \
                 thumbv8m.main-none-eabihf with embassy-rp's `rp235xa` feature, in C with an \
                 RP2350 PICO_BOARD (pico2, pico2_w). {hint}"
            ),
            (Some(true), _) if self.is_riscv => {
                bail!("this is a RISC-V ELF, but the board is an RP2040 (Arm only). {hint}")
            }
            _ => {}
        }
        let rp2040 = board_rp2040.unwrap_or(self.arm_chip == Some(Chip::Rp2040));
        Ok(if rp2040 {
            RP2040
        } else if self.is_riscv {
            RP2350_RISCV
        } else {
            RP2350_ARM_S
        })
    }

    /// The flash contents as UF2 blocks of 512 bytes (256 bytes of data each).
    pub fn to_uf2(&self, family: u32) -> Result<Vec<u8>> {
        let total = u32::try_from(self.pages.len()).context("too many flash pages")?;
        let mut out = Vec::with_capacity(self.pages.len() * 512);
        for (block_no, (addr, page)) in (0u32..).zip(self.pages.iter()) {
            for word in [
                0x0A32_4655, // magic start 0
                0x9E5D_5157, // magic start 1
                FLAG_FAMILY_ID,
                *addr,
                PAGE,
                block_no,
                total,
                family,
            ] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(page);
            out.resize(out.len() + 476 - PAGE as usize, 0);
            out.extend_from_slice(&0x0AB1_6F30u32.to_le_bytes()); // magic end
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EM_ARM: u16 = 40;
    const SHT_STRTAB: u32 = 3;
    const SHT_ARM_ATTRIBUTES: u32 = 0x7000_0003;

    fn len32(n: usize) -> u32 {
        u32::try_from(n).unwrap()
    }

    /// `.ARM.attributes` with `Tag_CPU_arch = arch`, after a CPU name like a real one.
    fn attributes(arch: u8) -> Vec<u8> {
        let mut attrs = vec![5];
        attrs.extend_from_slice(b"Cortex-M\0");
        attrs.extend_from_slice(&[6, arch]);
        let mut file = vec![1];
        file.extend_from_slice(&(5 + len32(attrs.len())).to_le_bytes());
        file.extend_from_slice(&attrs);
        let mut sub = b"aeabi\0".to_vec();
        sub.extend_from_slice(&file);
        let mut section = b"A".to_vec();
        section.extend_from_slice(&(4 + len32(sub.len())).to_le_bytes());
        section.extend_from_slice(&sub);
        section
    }

    /// A minimal little-endian ELF32: one `PT_LOAD` segment per `(paddr, data)`, and an
    /// `.ARM.attributes` section if `attrs` is given.
    fn elf(machine: u16, segments: &[(u32, &[u8])], attrs: Option<&[u8]>) -> Vec<u8> {
        let phoff = 52;
        let mut data_off = phoff + 32 * segments.len();
        let mut body = Vec::new();
        let mut phdrs = Vec::new();
        for &(paddr, bytes) in segments {
            let size = len32(bytes.len());
            for v in [1, len32(data_off), paddr, paddr, size, size, 5, 4] {
                phdrs.extend_from_slice(&v.to_le_bytes());
            }
            body.extend_from_slice(bytes);
            data_off += bytes.len();
        }
        // Sections: null, .ARM.attributes, .shstrtab.
        let mut sections = Vec::new();
        let (mut shoff, mut shnum) = (0, 0u16);
        if let Some(attrs) = attrs {
            let names = b"\0.ARM.attributes\0.shstrtab\0";
            let attrs_off = data_off;
            let names_off = attrs_off + attrs.len();
            body.extend_from_slice(attrs);
            body.extend_from_slice(names);
            // The section headers have to be 4-byte aligned.
            let pad = (4 - (names_off + names.len()) % 4) % 4;
            body.resize(body.len() + pad, 0);
            shoff = len32(names_off + names.len() + pad);
            shnum = 3;
            sections.extend_from_slice(&[0; 40]);
            for (name, kind, off, size) in [
                (1, SHT_ARM_ATTRIBUTES, attrs_off, attrs.len()),
                (17, SHT_STRTAB, names_off, names.len()),
            ] {
                for v in [name, kind, 0, 0, len32(off), len32(size), 0, 0, 1, 0] {
                    sections.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        let mut out = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        for v in [2, machine] {
            // ET_EXEC, e_machine
            out.extend_from_slice(&v.to_le_bytes());
        }
        // e_version, e_entry, e_phoff, e_shoff, e_flags
        for v in [1, 0x1000_0000, len32(phoff), shoff, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let phnum = u16::try_from(segments.len()).unwrap();
        // e_ehsize, e_phentsize, e_phnum, e_shentsize, e_shnum, e_shstrndx
        for v in [52, 32, phnum, 40, shnum, shnum.saturating_sub(1)] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&phdrs);
        out.extend_from_slice(&body);
        out.extend_from_slice(&sections);
        out
    }

    fn word(block: &[u8], index: usize) -> u32 {
        u32::from_le_bytes(block[index * 4..index * 4 + 4].try_into().unwrap())
    }

    #[test]
    fn uleb128_values() {
        let mut data: &[u8] = &[0x7f, 0x80, 0x01, 0xe5, 0x8e, 0x26];
        assert_eq!(uleb128(&mut data), Some(127));
        assert_eq!(uleb128(&mut data), Some(128));
        assert_eq!(uleb128(&mut data), Some(624_485));
        assert_eq!(data, b"");
        // Ends while more bytes are announced.
        assert_eq!(uleb128(&mut &[0x80u8][..]), None);
    }

    #[test]
    fn cpu_arch_from_attributes() {
        assert_eq!(cpu_arch(&attributes(17)), Some(17));
        assert_eq!(cpu_arch(&attributes(12)), Some(12));
        assert_eq!(cpu_arch(b"not attributes"), None);
    }

    #[test]
    fn uf2_splits_into_blocks() {
        let data: Vec<u8> = (0..=255).chain(0..44).collect();
        let uf2 = parse(&elf(EM_ARM, &[(0x1000_0000, &data)], None))
            .unwrap()
            .to_uf2(RP2040)
            .unwrap();
        assert_eq!(uf2.len(), 2 * 512);
        for (i, block) in (0u32..).zip(uf2.chunks(512)) {
            assert_eq!(word(block, 0), 0x0A32_4655);
            assert_eq!(word(block, 1), 0x9E5D_5157);
            assert_eq!(word(block, 2), FLAG_FAMILY_ID);
            assert_eq!(word(block, 3), 0x1000_0000 + 256 * i);
            assert_eq!(word(block, 4), 256);
            assert_eq!(word(block, 5), i);
            assert_eq!(word(block, 6), 2);
            assert_eq!(word(block, 7), RP2040);
            assert_eq!(word(block, 127), 0x0AB1_6F30);
        }
        assert_eq!(&uf2[32..288], &data[..256]);
        // The rest of the last page is zero.
        assert_eq!(&uf2[512 + 32..512 + 32 + 44], &data[256..]);
        assert!(uf2[512 + 32 + 44..512 + 288].iter().all(|&b| b == 0));
    }

    #[test]
    fn uf2_merges_segments_sharing_a_page_and_skips_ram() {
        let a = [0xaa; 16];
        let b = [0xbb; 16];
        let ram = [0xcc; 16];
        let segments: &[(u32, &[u8])] =
            &[(0x1000_0000, &a), (0x1000_00f8, &b), (0x2000_0000, &ram)];
        let uf2 = parse(&elf(EM_ARM, segments, None))
            .unwrap()
            .to_uf2(RP2350_ARM_S)
            .unwrap();
        // Pages 0x10000000 and 0x10000100 (the second segment crosses into it); RAM is skipped.
        assert_eq!(uf2.len(), 2 * 512);
        assert_eq!(&uf2[32..48], &a);
        assert_eq!(&uf2[32 + 0xf8..32 + 0x100], &b[..8]);
        assert_eq!(&uf2[512 + 32..512 + 40], &b[8..]);
    }

    #[test]
    fn parse_rejects_bad_images() {
        let err = parse(&elf(EM_ARM, &[(0x2000_0000, &[1; 4])], None))
            .err()
            .unwrap();
        assert!(err.to_string().contains("no data in flash"), "{err}");
        let err = parse(&elf(EM_ARM, &[(0x13ff_fffe, &[1; 4])], None))
            .err()
            .unwrap();
        assert!(err.to_string().contains("outside flash"), "{err}");
        assert!(parse(b"not an elf").is_err());
    }

    #[test]
    fn family_from_elf_and_board() {
        let flash: &[(u32, &[u8])] = &[(0x1000_0000, &[0; 4])];
        let m0 = elf(EM_ARM, flash, Some(&attributes(12)));
        let m33 = elf(EM_ARM, flash, Some(&attributes(17)));
        let unknown = elf(EM_ARM, flash, None);
        let riscv = elf(EM_RISCV, flash, None);

        assert_eq!(parse(&m0).unwrap().family(None).unwrap(), RP2040);
        assert_eq!(parse(&m33).unwrap().family(None).unwrap(), RP2350_ARM_S);
        assert_eq!(parse(&riscv).unwrap().family(None).unwrap(), RP2350_RISCV);
        assert_eq!(parse(&m0).unwrap().family(Some(true)).unwrap(), RP2040);
        assert_eq!(
            parse(&m33).unwrap().family(Some(false)).unwrap(),
            RP2350_ARM_S
        );
        // The ELF doesn't say: the board decides.
        assert_eq!(parse(&unknown).unwrap().family(Some(true)).unwrap(), RP2040);
        assert_eq!(
            parse(&unknown).unwrap().family(Some(false)).unwrap(),
            RP2350_ARM_S
        );
        assert_eq!(parse(&unknown).unwrap().family(None).unwrap(), RP2350_ARM_S);
    }

    #[test]
    fn family_refuses_the_other_chip() {
        let flash: &[(u32, &[u8])] = &[(0x1000_0000, &[0; 4])];
        let m0 = elf(EM_ARM, flash, Some(&attributes(12)));
        let m33 = elf(EM_ARM, flash, Some(&attributes(17)));
        let riscv = elf(EM_RISCV, flash, None);
        let err = parse(&m33)
            .unwrap()
            .family(Some(true))
            .unwrap_err()
            .to_string();
        assert!(err.contains("built for the RP2350"), "{err}");
        let err = parse(&m0)
            .unwrap()
            .family(Some(false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("built for the RP2040"), "{err}");
        let err = parse(&riscv)
            .unwrap()
            .family(Some(true))
            .unwrap_err()
            .to_string();
        assert!(err.contains("RISC-V"), "{err}");
    }
}

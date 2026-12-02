//! The firmware as one flat image to write to flash: the loadable parts of its ELF
//! file, placed by their load addresses, gaps filled with `0xFF` (erased flash),
//! padded to whole pages.

/// Where the RP2350's flash starts in its address space.
pub const FLASH_START: u32 = 0x1000_0000;
/// Where the settings start: the firmware must end before this (see `memory.x`).
pub const SETTINGS_START: u32 = FLASH_START + 0x1F_0000;
/// How big the settings area is.
pub const SETTINGS_SIZE: u32 = 0x1_0000;
/// The flash's page: the boot ROM writes and reads whole pages only.
pub const PAGE: usize = 256;

/// A flat image, and the address its first byte goes to.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    /// Where the first byte goes.
    pub base: u32,
    /// What to write.
    pub bytes: Vec<u8>,
}

impl Image {
    /// As embedded in a program: the base address (4 bytes, little-endian), then
    /// the bytes.
    pub fn to_embedded(&self) -> Vec<u8> {
        let mut out = self.base.to_le_bytes().to_vec();
        out.extend_from_slice(&self.bytes);
        out
    }

    /// Back from [`to_embedded`](Self::to_embedded). `None` if it's too short.
    pub fn from_embedded(embedded: &[u8]) -> Option<Self> {
        let (base, bytes) = embedded.split_first_chunk::<4>()?;
        Some(Self { base: u32::from_le_bytes(*base), bytes: bytes.to_vec() })
    }

    /// As a UF2 file, to drag onto the board's boot drive (hold BOOTSEL while
    /// plugging in): one 512-byte block per page, as `picotool uf2 convert` makes.
    pub fn to_uf2(&self) -> Vec<u8> {
        /// UF2's magic numbers, and "the family ID is present".
        const MAGIC: [u32; 2] = [0x0A32_4655, 0x9E5D_5157];
        const MAGIC_END: u32 = 0x0AB1_6F30;
        const FLAG_FAMILY: u32 = 0x2000;
        /// RP2350, Arm, secure: what the boot ROM takes for this board.
        const FAMILY_RP2350_ARM_S: u32 = 0xE48B_FF59;

        let pages = self.bytes.len().div_ceil(PAGE);
        let mut out = Vec::with_capacity(pages * 512);
        for (i, page) in self.bytes.chunks(PAGE).enumerate() {
            let header = [
                MAGIC[0],
                MAGIC[1],
                FLAG_FAMILY,
                self.base + (i * PAGE) as u32,
                PAGE as u32,
                i as u32,
                pages as u32,
                FAMILY_RP2350_ARM_S,
            ];
            for word in header {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(page);
            out.resize(out.len() + PAGE - page.len(), 0xFF); // a short last page
            out.resize(out.len() + 476 - PAGE, 0); // the rest of the block's data area
            out.extend_from_slice(&MAGIC_END.to_le_bytes());
        }
        out
    }

    /// Padded with `0xFF` (erased flash) to whole pages, so it's written and read
    /// back exactly as it is.
    pub fn pad_to_pages(&mut self) {
        self.bytes.resize(self.bytes.len().div_ceil(PAGE) * PAGE, 0xFF);
    }
}

/// The loadable parts of a 32-bit little-endian ELF file (as the firmware build
/// makes), as one image. Errors say what's wrong in a few words.
pub fn image(elf: &[u8]) -> Result<Image, String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        Ok(u16::from_le_bytes(elf.get(at..at + 2).ok_or("cut short")?.try_into().unwrap()))
    };
    let u32_at = |at: usize| -> Result<u32, String> {
        Ok(u32::from_le_bytes(elf.get(at..at + 4).ok_or("cut short")?.try_into().unwrap()))
    };
    if elf.get(..4) != Some(b"\x7fELF".as_slice()) {
        return Err("not an ELF file".into());
    }
    if elf.get(4) != Some(&1) || elf.get(5) != Some(&1) {
        return Err("not a 32-bit little-endian ELF file".into());
    }
    let (ph_offset, ph_size, ph_count) =
        (u32_at(0x1C)? as usize, u16_at(0x2A)? as usize, u16_at(0x2C)? as usize);

    // (load address, bytes) of each loadable segment with something in the file.
    let mut parts = Vec::new();
    for i in 0..ph_count {
        let at = ph_offset + i * ph_size;
        const PT_LOAD: u32 = 1;
        if u32_at(at)? != PT_LOAD {
            continue;
        }
        let (offset, load_addr, file_size) =
            (u32_at(at + 4)? as usize, u32_at(at + 12)?, u32_at(at + 16)? as usize);
        if file_size == 0 {
            continue; // .bss and the like: nothing to write
        }
        let bytes = elf.get(offset..offset + file_size).ok_or("a segment runs past the end")?;
        parts.push((load_addr, bytes));
    }
    let base = parts.iter().map(|(a, _)| *a).min().ok_or("nothing to load")?;
    let end = parts.iter().map(|(a, b)| *a as u64 + b.len() as u64).max().unwrap_or(0);
    if base < FLASH_START || end > SETTINGS_START as u64 {
        return Err(format!(
            "loads at {base:#010x}..{end:#010x}, outside the firmware's flash \
             ({FLASH_START:#010x}..{SETTINGS_START:#010x})"
        ));
    }
    let mut bytes = vec![0xFF; (end - base as u64) as usize];
    for (addr, part) in parts {
        let from = (addr - base) as usize;
        bytes[from..from + part.len()].copy_from_slice(part);
    }
    Ok(Image { base, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny ELF file with these (type, load address, data) segments.
    fn elf(segments: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; 0x34];
        out[..4].copy_from_slice(b"\x7fELF");
        (out[4], out[5]) = (1, 1);
        let ph_offset = out.len();
        out[0x1C..0x20].copy_from_slice(&(ph_offset as u32).to_le_bytes());
        out[0x2A..0x2C].copy_from_slice(&32u16.to_le_bytes());
        out[0x2C..0x2E].copy_from_slice(&(segments.len() as u16).to_le_bytes());
        let data_start = ph_offset + 32 * segments.len();
        let mut data = Vec::new();
        for (kind, addr, bytes) in segments {
            let mut ph = [0u8; 32];
            ph[0..4].copy_from_slice(&kind.to_le_bytes());
            ph[4..8].copy_from_slice(&((data_start + data.len()) as u32).to_le_bytes());
            ph[8..12].copy_from_slice(&0x2000_0000u32.to_le_bytes()); // where it runs: ignored
            ph[12..16].copy_from_slice(&addr.to_le_bytes()); // where it's loaded: used
            ph[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&ph);
            data.extend_from_slice(bytes);
        }
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn segments_by_load_address_gaps_erased() {
        let file = elf(&[
            (1, FLASH_START + 4, &[3, 4]),
            (1, FLASH_START, &[1, 2]),
            (2, FLASH_START + 100, &[9]), // not loadable: left out
        ]);
        let image = image(&file).unwrap();
        assert_eq!(image, Image { base: FLASH_START, bytes: vec![1, 2, 0xFF, 0xFF, 3, 4] });
    }

    #[test]
    fn padded_to_whole_pages_and_back() {
        let mut image = Image { base: FLASH_START, bytes: vec![1; 2 * PAGE + 3] };
        image.pad_to_pages();
        assert_eq!(image.bytes.len(), 3 * PAGE);
        assert!(image.bytes[2 * PAGE + 3..].iter().all(|&b| b == 0xFF));
        assert_eq!(Image::from_embedded(&image.to_embedded()), Some(image));
        assert_eq!(Image::from_embedded(&[1, 2]), None);
    }

    #[test]
    fn uf2_is_one_block_per_page() {
        let image = Image { base: FLASH_START, bytes: vec![7; PAGE + 3] };
        let uf2 = image.to_uf2();
        assert_eq!(uf2.len(), 2 * 512);
        let word = |block: usize, i: usize| {
            u32::from_le_bytes(uf2[block * 512 + 4 * i..][..4].try_into().unwrap())
        };
        // Second block: its address, size, number, count, family; data; end magic.
        assert_eq!(
            [word(1, 3), word(1, 4), word(1, 5), word(1, 6), word(1, 7)],
            [FLASH_START + PAGE as u32, PAGE as u32, 1, 2, 0xE48B_FF59]
        );
        assert_eq!(&uf2[512 + 32..512 + 35], [7, 7, 7]);
        assert_eq!(uf2[512 + 35], 0xFF, "a short last page is filled as erased");
        assert_eq!(word(1, 127), 0x0AB1_6F30);
    }

    #[test]
    fn refuses_what_is_not_firmware() {
        assert!(image(b"hello").is_err());
        assert!(image(&elf(&[])).is_err(), "nothing to load");
        let into_settings = elf(&[(1, SETTINGS_START - 1, &[1, 2])]);
        assert!(image(&into_settings).unwrap_err().contains("outside"));
    }

    /// The real firmware, if it has been built: one image starting at the start of
    /// flash, well clear of the settings.
    #[test]
    fn the_firmware_fits() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../firmware/target/thumbv8m.main-none-eabihf/release/magicbar-firmware"
        );
        let Ok(file) = std::fs::read(path) else { return };
        let image = image(&file).unwrap();
        assert_eq!(image.base, FLASH_START);
        assert!(image.bytes.len() < (SETTINGS_START - FLASH_START) as usize);
    }
}

//! Builds the firmware into the CLI, so `magicbar usb flash` writes the firmware that
//! matches this CLI.
//!
//! Takes the firmware's ELF file from `$MAGICBAR_FIRMWARE`, or where `cargo build
//! --release` in `firmware/` leaves it, and embeds it as a flat image
//! (`$OUT_DIR/firmware.bin`: the load address, 4 bytes little-endian, then the
//! bytes). Without one the file is empty, and `flash` explains how to get one.

#[path = "src/elf.rs"]
#[allow(dead_code)]
mod elf;

use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("firmware.bin");
    println!("cargo::rerun-if-env-changed=MAGICBAR_FIRMWARE");
    let path = std::env::var_os("MAGICBAR_FIRMWARE").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../firmware/target/thumbv8m.main-none-eabihf/release/magicbar-firmware")
    });
    // Rebuilt firmware: embed it again.
    println!("cargo::rerun-if-changed={}", path.display());

    let embedded = match std::fs::read(&path) {
        Ok(file) => match elf::image(&file) {
            Ok(image) => {
                let mut bytes = image.base.to_le_bytes().to_vec();
                bytes.extend_from_slice(&image.bytes);
                bytes
            }
            Err(why) => panic!("{}: {why}", path.display()),
        },
        // No firmware built: the CLI works, but can't flash.
        Err(_) => Vec::new(),
    };
    std::fs::write(&out, embedded).unwrap();
}

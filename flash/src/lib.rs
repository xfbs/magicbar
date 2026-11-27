//! Flashing a magicbar, shared by the CLI (`magicbar usb flash`) and the web app:
//!
//! - [`Image`]: the firmware as one flat image, from its ELF file
//! - [`embed`]: for build scripts, build the firmware and embed it in a program
//! - [`write`](mod@write) (feature `picoboot`): erase, write, check and restart over PICOBOOT
//!
//! Getting the board into boot mode, and the USB (or WebUSB) transport, are the
//! program's.

pub mod embed;
mod image;
#[cfg(feature = "picoboot")]
pub mod write;

pub use image::{FLASH_START, Image, PAGE, SETTINGS_SIZE, SETTINGS_START, image};

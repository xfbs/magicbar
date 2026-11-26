//! Everything in magicbar above the hardware: drawing, input and (soon) apps.
//!
//! `no_std`, so the firmware and the simulator run the same code. The hardware side
//! feeds in button states and the time, and gets back pixels.
//!
//! - [`scene`]: slots, scrolling messages, animations
//! - [`input`]: turns raw button states into presses, long presses and repeats
//! - [`demo`]: built-in demo, until the app manager exists
#![cfg_attr(not(test), no_std)]

pub mod demo;
mod framebuffer;
pub mod input;
pub mod scene;

pub use embedded_graphics::pixelcolor::{Rgb888, RgbColor};
pub use framebuffer::Framebuffer;

/// Matrix width in pixels.
pub const WIDTH: usize = 53;
/// Matrix height in pixels.
pub const HEIGHT: usize = 11;

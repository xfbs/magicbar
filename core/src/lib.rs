//! Everything in magicbar above the hardware: input, apps, drawing.
//!
//! `no_std`, so the firmware and the simulator run the same code. The hardware side
//! feeds in button states and the time, and gets back pixels:
//!
//! ```text
//! pins ─► input::Buttons ─► events ─► app::Manager ─► Framebuffer ─► display
//! ```
//!
//! - [`input`]: raw button states into presses, long presses and repeats
//! - [`app`]: the `App` trait, and the manager (switching, menu, notifications)
//! - [`apps`]: the built-in apps
//! - [`settings`], [`menu`]: what apps let you change, and the menu that changes it
//! - [`time`], [`zone`]: wall clock, calendar, time zones with daylight saving
//! - [`persist`]: saving settings across reboots
//! - [`identity`]: the device's key pair
//! - [`net`]: Wi-Fi credentials and status, as plain data
//! - [`ntp`]: SNTP packets (network time)
//! - [`scene`], [`text`]: drawing helpers
#![cfg_attr(not(test), no_std)]

pub mod app;
pub mod apps;
pub mod effects;
mod framebuffer;
pub mod identity;
pub mod input;
pub mod levels;
pub mod logring;
pub mod menu;
pub mod net;
pub mod ntp;
pub mod persist;
pub mod scene;
pub mod settings;
pub mod sound;
pub mod text;
pub mod time;
pub mod zone;

pub use embedded_graphics::pixelcolor::{Rgb888, RgbColor};
pub use framebuffer::Framebuffer;

/// Matrix width in pixels.
pub const WIDTH: usize = 53;
/// Matrix height in pixels.
pub const HEIGHT: usize = 11;

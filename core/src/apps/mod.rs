//! The built-in apps.
//!
//! - [`clock::Clock`]: the time, and the date on C
//! - [`alarm::Alarm`]: daily alarm with snooze; takes over the screen while ringing
//! - [`pomodoro::Pomodoro`]: work / break cycles
//! - [`timer::Timer`]: countdown with a chime
//! - [`network::Network`]: Wi-Fi state, network, address, signal
//! - [`status::Status`]: coloured slots (demo data until the server exists)
//! - [`life::Life`]: Game of Life, the first ambient app

pub mod alarm;
pub mod clock;
pub mod countdown;
pub mod life;
pub mod network;
pub mod pomodoro;
pub mod status;
pub mod timer;

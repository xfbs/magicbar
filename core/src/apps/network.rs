//! Network: how Wi-Fi and the server connection are doing.
//!
//! ```text
//!  ▁▃▅▇  home  192.168.2.204  -54 dBm      signal bars, then details (scrolling)
//! ```
//!
//! - Connected: bars show signal strength, green
//! - Joining / getting an address: bars animate, amber
//! - Failed (retrying): red, with the reason
//! - No network set / starting: dim
//! - After the Wi-Fi details, if a server is set: `server ok`, `server: connecting`,
//!   or `server: <why it failed>`

use core::fmt::Write as _;

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::app::{App, Ctx};
use crate::net::{ServerState, ServerStatus, WifiState, WifiStatus};
use crate::text::{self, SMALL_FONT};
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

const GREEN: Rgb888 = Rgb888::new(0, 200, 40);
const AMBER: Rgb888 = Rgb888::new(255, 140, 0);
const RED: Rgb888 = Rgb888::new(255, 30, 0);
const DIM: Rgb888 = Rgb888::new(50, 50, 50);
const TEXT_DIM: Rgb888 = Rgb888::new(120, 120, 120);

/// Left edge of the text area (right of the bars).
const TEXT_X: i32 = 10;
/// Top of the 5×8 text cells: capitals on rows 3..=8, like the clock's date.
const TEXT_Y: i32 = 2;
/// Scroll speed, pixels per second.
const SCROLL_PX_PER_S: u64 = 20;
/// Gap between the end of the text and its next lap.
const SCROLL_GAP: i32 = 15;

/// The Network app.
#[derive(Debug, Default)]
pub struct Network;

impl Network {
    /// The app.
    pub fn new() -> Self {
        Self
    }
}

/// How many of the 4 bars a signal strength earns.
fn bars_for(rssi: i16) -> u8 {
    match rssi {
        -55.. => 4,
        -67..=-56 => 3,
        -75..=-68 => 2,
        _ => 1,
    }
}

/// The bars: which are lit, and their colour.
fn bars(wifi: &WifiStatus, now_ms: u64) -> (u8, Rgb888) {
    match wifi.state {
        WifiState::Connected => (wifi.rssi.map_or(4, bars_for), GREEN),
        // Filling up, over and over, while it works on it.
        WifiState::Connecting { .. } | WifiState::Joined => (((now_ms / 300) % 5) as u8, AMBER),
        WifiState::Retrying { .. } => (4, RED),
        WifiState::Off | WifiState::Starting => (0, DIM),
    }
}

/// The server part of the details: empty if no server is set.
fn server_details(server: &ServerStatus, out: &mut heapless::String<128>) {
    if server.address.is_empty() {
        return;
    }
    match &server.state {
        ServerState::Off => {}
        ServerState::Connecting => {
            let _ = out.push_str("  server: connecting");
        }
        ServerState::Connected => {
            let _ = out.push_str("  server ok");
            if !server.code.is_empty() {
                let _ = write!(out, "  login code {}", server.code);
            }
        }
        ServerState::Retrying { reason } => {
            let _ = write!(out, "  server: {reason}");
        }
    }
}

/// What to say, and in which colour.
fn details(wifi: &WifiStatus) -> (heapless::String<128>, Rgb888) {
    let mut s = heapless::String::new();
    let ssid = wifi.ssid.as_str();
    let color = match &wifi.state {
        WifiState::Starting => {
            let _ = s.push_str("starting");
            TEXT_DIM
        }
        WifiState::Off => {
            let _ = s.push_str("no wifi");
            TEXT_DIM
        }
        WifiState::Connecting { .. } => {
            let _ = write!(s, "joining {ssid}");
            AMBER
        }
        WifiState::Joined => {
            let _ = write!(s, "{ssid}: getting address");
            AMBER
        }
        WifiState::Retrying { reason } => {
            let _ = write!(s, "{ssid}: {reason}");
            RED
        }
        WifiState::Connected => {
            let _ = write!(s, "{ssid}");
            if let Some([a, b, c, d]) = wifi.ip {
                let _ = write!(s, "  {a}.{b}.{c}.{d}");
            }
            if let Some(rssi) = wifi.rssi {
                let _ = write!(s, "  {rssi} dBm");
            }
            GREEN
        }
    };
    (s, color)
}

/// Four bars, 2 to 8 pixels tall, standing on row 9.
fn draw_bars(lit: u8, color: Rgb888, fb: &mut Framebuffer) {
    for i in 0..4u8 {
        let height = 2 * u32::from(i + 1);
        let bar = Rectangle::new(Point::new(1 + 2 * i32::from(i), 10 - height as i32), Size::new(1, height));
        let Ok(()) = fb.fill_solid(&bar, if i < lit { color } else { DIM });
    }
}

/// `line` in the text area: as is if it fits, else scrolling round and round.
fn draw_details(line: &str, color: Rgb888, now_ms: u64, fb: &mut Framebuffer) {
    let area = Rectangle::new(Point::new(TEXT_X, 0), Size::new((WIDTH as i32 - TEXT_X) as u32, HEIGHT as u32));
    let mut clipped = fb.clipped(&area);
    let width = text::width_in(&SMALL_FONT, line);
    if width <= area.size.width as i32 {
        let Ok(()) = text::draw_in(&SMALL_FONT, line, color, Point::new(TEXT_X, TEXT_Y), &mut clipped);
        return;
    }
    let lap = width + SCROLL_GAP;
    let offset = (now_ms * SCROLL_PX_PER_S / 1000 % lap as u64) as i32;
    for x in [TEXT_X - offset, TEXT_X - offset + lap] {
        let Ok(()) = text::draw_in(&SMALL_FONT, line, color, Point::new(x, TEXT_Y), &mut clipped);
    }
}

impl App for Network {
    fn name(&self) -> &str {
        "NETWORK"
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let (lit, bar_color) = bars(ctx.wifi, ctx.now_ms);
        draw_bars(lit, bar_color, fb);
        let (mut line, color) = details(ctx.wifi);
        server_details(ctx.server, &mut line);
        draw_details(&line, color, ctx.now_ms, fb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Reason, Ssid};
    use crate::time::WallClock;

    fn status(state: WifiState, rssi: Option<i16>) -> WifiStatus {
        WifiStatus { state, ssid: Ssid::try_from("home").unwrap(), ip: Some([192, 168, 2, 204]), rssi }
    }

    fn draw(wifi: &WifiStatus, now_ms: u64) -> Framebuffer {
        let clock = WallClock::new();
        let ctx = Ctx::new(now_ms, &clock);
        let ctx = Ctx { wifi, ..ctx };
        let mut fb = Framebuffer::new();
        Network::new().render(&ctx, &mut fb);
        fb
    }

    /// How many bars are lit in `color` (checked at the bottom row of each bar).
    fn lit_bars(fb: &Framebuffer, color: Rgb888) -> usize {
        (0..4).filter(|i| fb.pixel(1 + 2 * i, 9) == color).count()
    }

    #[test]
    fn bars_follow_the_signal() {
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-50)), 0), GREEN), 4);
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-60)), 0), GREEN), 3);
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-80)), 0), GREEN), 1);
        let fb = draw(&status(WifiState::Connected, Some(-50)), 0);
        println!("{}", fb.to_ascii());
    }

    #[test]
    fn joining_animates() {
        let joining = status(WifiState::Connecting { attempt: 1 }, None);
        let counts: Vec<usize> = (0..5).map(|i| lit_bars(&draw(&joining, i * 300), AMBER)).collect();
        assert_eq!(counts, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn failure_is_red_with_the_reason() {
        let failed = status(WifiState::Retrying { reason: Reason::try_from("wrong password?").unwrap() }, None);
        assert_eq!(details(&failed).0.as_str(), "home: wrong password?");
        assert_eq!(lit_bars(&draw(&failed, 0), RED), 4);
    }

    #[test]
    fn long_details_scroll_short_ones_stay() {
        let connected = status(WifiState::Connected, Some(-54));
        assert_eq!(details(&connected).0.as_str(), "home  192.168.2.204  -54 dBm");
        assert_ne!(draw(&connected, 0), draw(&connected, 1000), "scrolls");
        let off = WifiStatus { state: WifiState::Off, ..Default::default() };
        assert_eq!(draw(&off, 0), draw(&off, 1000), "fits: still");
    }

    #[test]
    fn server_state_follows_the_wifi_details() {
        let mut line = heapless::String::new();
        server_details(&ServerStatus::new(), &mut line);
        assert_eq!(line.as_str(), "", "no server set: nothing");
        let address = crate::net::Address::try_from("magicbar.example:7700").unwrap();
        for (state, text) in [
            (ServerState::Connecting, "  server: connecting"),
            (ServerState::Connected, "  server ok"),
            (ServerState::Retrying { reason: Reason::try_from("no route").unwrap() }, "  server: no route"),
        ] {
            let mut line = heapless::String::new();
            server_details(&ServerStatus { address: address.clone(), state, code: Default::default() }, &mut line);
            assert_eq!(line.as_str(), text);
        }
    }

    #[test]
    fn login_code_shows_when_connected() {
        let mut line = heapless::String::new();
        let status = ServerStatus {
            address: crate::net::Address::try_from("magicbar.example").unwrap(),
            state: ServerState::Connected,
            code: crate::net::LoginCode::try_from("7Q2K-M9XD-4H6P").unwrap(),
        };
        server_details(&status, &mut line);
        assert_eq!(line.as_str(), "  server ok  login code 7Q2K-M9XD-4H6P");
    }

    #[test]
    fn text_stays_right_of_the_bars() {
        let connected = status(WifiState::Connected, Some(-54));
        for now in (0..10_000).step_by(250) {
            let fb = draw(&connected, now);
            for y in 0..HEIGHT {
                for x in 8..TEXT_X as usize {
                    assert_eq!(fb.pixel(x, y), Rgb888::new(0, 0, 0), "gap at {x},{y} at {now} ms");
                }
            }
        }
    }
}

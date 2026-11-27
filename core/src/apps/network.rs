//! Network: how Wi-Fi and the server connection are doing. Four screens; C goes to
//! the next (and from the last back to the first), swiping left.
//!
//! ```text
//!  1 overview     ▁▃▅▇  ▤                 Wi-Fi bars and the server, by colour
//!  2 wifi         ▁▃▅▇  home  192.168.2.204  -54 dBm      (scrolling)
//!  3 server       ▤  connected  magicbar.example:7700     (scrolling)
//!  4 login code   🔒 7Q2K-M9XD-4H6P                       (scrolling)
//! ```
//!
//! Colours: green connected, amber working on it (a ripple runs through the bars, the
//! server icon pulses), red failed (retrying; the reason is on its screen), dim off
//! or not set.
//!
//! Coming back to the app starts at the overview.

use core::fmt::Write as _;

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::app::{App, Ctx, SLIDE_MS, swipe_offset};
use crate::effects;
use crate::input::{Button, Event, Press};
use crate::net::{ServerState, ServerStatus, WifiState, WifiStatus};
use crate::text::{self, SMALL_FONT};
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

const GREEN: Rgb888 = Rgb888::new(0, 200, 40);
const AMBER: Rgb888 = Rgb888::new(255, 140, 0);
const RED: Rgb888 = Rgb888::new(255, 30, 0);
const GOLD: Rgb888 = Rgb888::new(255, 190, 40);
const DIM: Rgb888 = Rgb888::new(50, 50, 50);
const TEXT_DIM: Rgb888 = Rgb888::new(120, 120, 120);

/// Left edge of the text area (right of the icon).
const TEXT_X: i32 = 10;
/// Top of the 5×8 text cells: capitals on rows 3..=8, like the clock's date.
const TEXT_Y: i32 = 2;
/// Scroll speed, pixels per second.
const SCROLL_PX_PER_S: u64 = 20;
/// Gap between the end of the text and its next lap.
const SCROLL_GAP: i32 = 15;
/// On the overview: where the Wi-Fi bars and the server icon go.
const OVERVIEW_WIFI_X: i32 = 17;
const OVERVIEW_SERVER_X: i32 = 29;

/// The server icon: two stacked units, 7 × 7.
const SERVER_ICON: [&str; 7] =
    ["#######", "#.....#", "#######", ".......", "#######", "#.....#", "#######"];
/// The lock icon, 7 × 8.
const LOCK_ICON: [&str; 8] =
    ["..###..", ".#...#.", ".#...#.", "#######", "###.###", "###.###", "#######", "......."];

/// The screens, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Wi-Fi bars and the server icon.
    Overview,
    /// Network name, address, signal.
    Wifi,
    /// Server state and address.
    Server,
    /// The login code.
    Code,
}

const PAGES: [Page; 4] = [Page::Overview, Page::Wifi, Page::Server, Page::Code];

/// The Network app.
#[derive(Debug)]
pub struct Network {
    page: usize,
    /// When the current page appeared (its text scrolls from the start).
    since_ms: u64,
    /// The page swiping out, and when the swipe started.
    swipe: Option<(usize, u64, u64)>,
}

impl Default for Network {
    fn default() -> Self {
        Self::new()
    }
}

impl Network {
    /// The app, on the overview.
    pub fn new() -> Self {
        Self { page: 0, since_ms: 0, swipe: None }
    }

    /// The screen showing (or coming in).
    pub fn page(&self) -> Page {
        PAGES[self.page]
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

/// While joining, each bar pulses this much later than the one before: a ripple
/// running left to right.
const RIPPLE_STEP_MS: u64 = 200;

/// Each bar's colour, left to right.
fn bars(wifi: &WifiStatus, now_ms: u64) -> [Rgb888; 4] {
    let lit = |n: u8, color| core::array::from_fn(|i| if i < usize::from(n) { color } else { DIM });
    match wifi.state {
        WifiState::Connected => lit(wifi.rssi.map_or(4, bars_for), GREEN),
        // Working on it: a ripple through all four.
        WifiState::Connecting { .. } | WifiState::Joined => core::array::from_fn(|i| {
            let behind = 4 * effects::PULSE_MS - i as u64 * RIPPLE_STEP_MS; // never < 0
            let level = effects::pulse(now_ms + behind, effects::PULSE_MS, effects::PULSE_LOW);
            effects::scaled(AMBER, level)
        }),
        WifiState::Retrying { .. } => lit(4, RED),
        WifiState::Off | WifiState::Starting => lit(0, DIM),
    }
}

/// The server icon's colour: pulsing while connecting.
fn server_color(server: &ServerStatus, now_ms: u64) -> Rgb888 {
    if server.address.is_empty() {
        return DIM;
    }
    match server.state {
        ServerState::Connected => GREEN,
        ServerState::Connecting => {
            effects::scaled(AMBER, effects::pulse(now_ms, effects::PULSE_MS, effects::PULSE_LOW))
        }
        ServerState::Off => DIM,
        ServerState::Retrying { .. } => RED,
    }
}

/// The Wi-Fi screen's text, and its colour.
fn wifi_details(wifi: &WifiStatus) -> (heapless::String<128>, Rgb888) {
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

/// The server screen's text, and its colour.
fn server_details(server: &ServerStatus) -> (heapless::String<128>, Rgb888) {
    let mut s = heapless::String::new();
    if server.address.is_empty() {
        let _ = s.push_str("no server");
        return (s, TEXT_DIM);
    }
    let address = server.address.as_str();
    let color = match &server.state {
        ServerState::Off => {
            let _ = write!(s, "waiting for wifi  {address}");
            TEXT_DIM
        }
        ServerState::Connecting => {
            let _ = write!(s, "connecting  {address}");
            AMBER
        }
        ServerState::Connected => {
            let _ = write!(s, "connected  {address}");
            GREEN
        }
        ServerState::Retrying { reason } => {
            let _ = write!(s, "{reason}  {address}");
            RED
        }
    };
    (s, color)
}

/// The login code screen's text, and its colour.
fn code_details(server: &ServerStatus) -> (heapless::String<128>, Rgb888) {
    let mut s = heapless::String::new();
    let color = if !server.code.is_empty() {
        let _ = s.push_str(&server.code);
        GOLD
    } else if server.address.is_empty() {
        let _ = s.push_str("no server");
        TEXT_DIM
    } else {
        let _ = s.push_str("no code yet");
        TEXT_DIM
    };
    (s, color)
}

/// Four bars, 2 to 8 pixels tall, standing on row 9, from `x`.
fn draw_bars(x: i32, colors: [Rgb888; 4], fb: &mut Framebuffer) {
    for (i, color) in colors.into_iter().enumerate() {
        let height = 2 * (i as u32 + 1);
        let bar =
            Rectangle::new(Point::new(x + 2 * i as i32, 10 - height as i32), Size::new(1, height));
        let Ok(()) = fb.fill_solid(&bar, color);
    }
}

/// A small picture (`#` lit) with its top left at `x`, `y`.
fn draw_icon(rows: &[&str], x: i32, y: i32, color: Rgb888, fb: &mut Framebuffer) {
    for (dy, row) in rows.iter().enumerate() {
        for (dx, c) in row.bytes().enumerate() {
            if c == b'#' {
                let (px, py) = (x + dx as i32, y + dy as i32);
                if (0..WIDTH as i32).contains(&px) && (0..HEIGHT as i32).contains(&py) {
                    fb.set(px as usize, py as usize, color);
                }
            }
        }
    }
}

/// `line` in the text area: as is if it fits, else scrolling round and round
/// (from its start at `elapsed_ms` 0).
fn draw_details(line: &str, color: Rgb888, elapsed_ms: u64, fb: &mut Framebuffer) {
    let area = Rectangle::new(
        Point::new(TEXT_X, 0),
        Size::new((WIDTH as i32 - TEXT_X) as u32, HEIGHT as u32),
    );
    let mut clipped = fb.clipped(&area);
    let width = text::width_in(&SMALL_FONT, line);
    if width <= area.size.width as i32 {
        let Ok(()) =
            text::draw_in(&SMALL_FONT, line, color, Point::new(TEXT_X, TEXT_Y), &mut clipped);
        return;
    }
    let lap = width + SCROLL_GAP;
    let offset = (elapsed_ms * SCROLL_PX_PER_S / 1000 % lap as u64) as i32;
    for x in [TEXT_X - offset, TEXT_X - offset + lap] {
        let Ok(()) = text::draw_in(&SMALL_FONT, line, color, Point::new(x, TEXT_Y), &mut clipped);
    }
}

/// Draw one screen; its text has been showing for `elapsed_ms`.
fn draw_page(page: Page, ctx: &Ctx, elapsed_ms: u64, fb: &mut Framebuffer) {
    let now_ms = ctx.now_ms;
    match page {
        Page::Overview => {
            draw_bars(OVERVIEW_WIFI_X, bars(ctx.wifi, now_ms), fb);
            draw_icon(&SERVER_ICON, OVERVIEW_SERVER_X, 2, server_color(ctx.server, now_ms), fb);
        }
        Page::Wifi => {
            draw_bars(1, bars(ctx.wifi, now_ms), fb);
            let (line, color) = wifi_details(ctx.wifi);
            draw_details(&line, color, elapsed_ms, fb);
        }
        Page::Server => {
            draw_icon(&SERVER_ICON, 1, 2, server_color(ctx.server, now_ms), fb);
            let (line, color) = server_details(ctx.server);
            draw_details(&line, color, elapsed_ms, fb);
        }
        Page::Code => {
            let (line, color) = code_details(ctx.server);
            draw_icon(&LOCK_ICON, 1, 2, if ctx.server.code.is_empty() { DIM } else { GOLD }, fb);
            draw_details(&line, color, elapsed_ms, fb);
        }
    }
}

impl App for Network {
    fn name(&self) -> &str {
        "NETWORK"
    }

    fn shown(&mut self, ctx: &Ctx) {
        *self = Self { since_ms: ctx.now_ms, ..Self::new() };
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        if event == (Event { button: Button::C, press: Press::Short }) {
            self.swipe = Some((self.page, self.since_ms, ctx.now_ms));
            self.page = (self.page + 1) % PAGES.len();
            self.since_ms = ctx.now_ms;
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let now_ms = ctx.now_ms;
        let elapsed = now_ms.saturating_sub(self.since_ms);
        match self.swipe {
            Some((from, from_since, started)) if now_ms.saturating_sub(started) < SLIDE_MS => {
                // The old screen goes out to the left, the new one comes in from the right.
                let offset = swipe_offset(now_ms.saturating_sub(started), WIDTH);
                let mut old = Framebuffer::new();
                draw_page(PAGES[from], ctx, now_ms.saturating_sub(from_since), &mut old);
                let mut new = Framebuffer::new();
                draw_page(PAGES[self.page], ctx, 0, &mut new);
                fb.blit(&old, -offset);
                fb.blit(&new, WIDTH as i32 - offset);
            }
            _ => {
                self.swipe = None;
                draw_page(PAGES[self.page], ctx, elapsed, fb);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Address, LoginCode, Reason, Ssid};
    use crate::time::WallClock;

    fn status(state: WifiState, rssi: Option<i16>) -> WifiStatus {
        WifiStatus {
            state,
            ssid: Ssid::try_from("home").unwrap(),
            ip: Some([192, 168, 2, 204]),
            rssi,
        }
    }

    fn server(state: ServerState, code: &str) -> ServerStatus {
        ServerStatus {
            address: Address::try_from("magicbar.example:7700").unwrap(),
            state,
            code: LoginCode::try_from(code).unwrap(),
        }
    }

    /// Draw `page` (no swipe) at `now_ms`, the page having appeared at 0.
    fn draw_with(page: Page, wifi: &WifiStatus, srv: &ServerStatus, now_ms: u64) -> Framebuffer {
        let clock = WallClock::new();
        let ctx = Ctx { wifi, server: srv, ..Ctx::new(now_ms, &clock) };
        let mut fb = Framebuffer::new();
        draw_page(page, &ctx, now_ms, &mut fb);
        fb
    }

    fn draw(wifi: &WifiStatus, now_ms: u64) -> Framebuffer {
        draw_with(Page::Wifi, wifi, &ServerStatus::new(), now_ms)
    }

    /// How many bars from `x` are lit in `color` (checked at the bottom row of each bar).
    fn lit_bars_at(fb: &Framebuffer, x: usize, color: Rgb888) -> usize {
        (0..4).filter(|i| fb.pixel(x + 2 * i, 9) == color).count()
    }

    fn lit_bars(fb: &Framebuffer, color: Rgb888) -> usize {
        lit_bars_at(fb, 1, color)
    }

    fn press_c(app: &mut Network, now_ms: u64) {
        let clock = WallClock::new();
        app.handle(Event { button: Button::C, press: Press::Short }, &Ctx::new(now_ms, &clock));
    }

    #[test]
    fn c_steps_through_the_screens_and_round() {
        let mut app = Network::new();
        let mut seen = vec![app.page()];
        for i in 0..4 {
            press_c(&mut app, i * 1000);
            seen.push(app.page());
        }
        assert_eq!(seen, [Page::Overview, Page::Wifi, Page::Server, Page::Code, Page::Overview]);

        press_c(&mut app, 9000);
        let clock = WallClock::new();
        app.shown(&Ctx::new(10_000, &clock));
        assert_eq!(app.page(), Page::Overview, "coming back starts at the overview");
    }

    #[test]
    fn overview_shows_both_by_colour() {
        let wifi = status(WifiState::Connected, Some(-60));
        let fb = draw_with(Page::Overview, &wifi, &server(ServerState::Connected, ""), 0);
        assert_eq!(lit_bars_at(&fb, OVERVIEW_WIFI_X as usize, GREEN), 3);
        assert_eq!(fb.pixel(OVERVIEW_SERVER_X as usize, 2), GREEN);
        println!("{}", fb.to_ascii());

        let failed =
            server(ServerState::Retrying { reason: Reason::try_from("no route").unwrap() }, "");
        assert_eq!(
            draw_with(Page::Overview, &wifi, &failed, 0).pixel(OVERVIEW_SERVER_X as usize, 2),
            RED
        );
        let none = ServerStatus::new();
        assert_eq!(
            draw_with(Page::Overview, &wifi, &none, 0).pixel(OVERVIEW_SERVER_X as usize, 2),
            DIM
        );
        let connecting = server(ServerState::Connecting, "");
        let icon = |t| {
            draw_with(Page::Overview, &wifi, &connecting, t).pixel(OVERVIEW_SERVER_X as usize, 2)
        };
        assert_eq!(icon(0), AMBER, "pulses while connecting: full…");
        assert_eq!(icon(500), effects::scaled(AMBER, effects::PULSE_LOW), "…to half, never off");
    }

    #[test]
    fn bars_follow_the_signal() {
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-50)), 0), GREEN), 4);
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-60)), 0), GREEN), 3);
        assert_eq!(lit_bars(&draw(&status(WifiState::Connected, Some(-80)), 0), GREEN), 1);
    }

    #[test]
    fn joining_ripples_through_the_bars() {
        use embedded_graphics::pixelcolor::RgbColor;
        let joining = status(WifiState::Connecting { attempt: 1 }, None);
        // Each bar's brightness (red channel, at its foot), frames 16 ms apart.
        let bar = |t: u64, i: usize| draw(&joining, t).pixel(1 + 2 * i, 9).r();
        for t in (0..2000).step_by(16) {
            for i in 0..4 {
                assert!(bar(t, i) >= AMBER.r() / 2 - 1, "never below half: bar {i} at {t}");
            }
            // Each bar does what the one before did, a step later.
            if t >= RIPPLE_STEP_MS {
                assert_eq!(bar(t, 1), bar(t - RIPPLE_STEP_MS, 0), "a ripple, at {t}");
            }
            if t >= 16 {
                assert!(bar(t, 0).abs_diff(bar(t - 16, 0)) <= 12, "smooth, at {t}");
            }
        }
    }

    #[test]
    fn failure_is_red_with_the_reason() {
        let failed = status(
            WifiState::Retrying { reason: Reason::try_from("wrong password?").unwrap() },
            None,
        );
        assert_eq!(wifi_details(&failed).0.as_str(), "home: wrong password?");
        assert_eq!(lit_bars(&draw(&failed, 0), RED), 4);
    }

    #[test]
    fn long_details_scroll_short_ones_stay() {
        let connected = status(WifiState::Connected, Some(-54));
        assert_eq!(wifi_details(&connected).0.as_str(), "home  192.168.2.204  -54 dBm");
        assert_ne!(draw(&connected, 0), draw(&connected, 1000), "scrolls");
        let off = WifiStatus { state: WifiState::Off, ..Default::default() };
        assert_eq!(draw(&off, 0), draw(&off, 1000), "fits: still");
    }

    #[test]
    fn server_screen_says_how_it_is() {
        assert_eq!(server_details(&ServerStatus::new()).0.as_str(), "no server");
        for (state, text, color) in [
            (ServerState::Off, "waiting for wifi  magicbar.example:7700", TEXT_DIM),
            (ServerState::Connecting, "connecting  magicbar.example:7700", AMBER),
            (ServerState::Connected, "connected  magicbar.example:7700", GREEN),
            (
                ServerState::Retrying { reason: Reason::try_from("no route").unwrap() },
                "no route  magicbar.example:7700",
                RED,
            ),
        ] {
            let (line, c) = server_details(&server(state, ""));
            assert_eq!((line.as_str(), c), (text, color));
        }
    }

    #[test]
    fn code_screen_shows_the_code() {
        assert_eq!(
            code_details(&server(ServerState::Connected, "7Q2K-M9XD-4H6P")).0.as_str(),
            "7Q2K-M9XD-4H6P"
        );
        assert_eq!(code_details(&server(ServerState::Connected, "")).0.as_str(), "no code yet");
        assert_eq!(code_details(&ServerStatus::new()).0.as_str(), "no server");
        let wifi = status(WifiState::Connected, Some(-50));
        let fb = draw_with(Page::Code, &wifi, &server(ServerState::Connected, "7Q2K-M9XD-4H6P"), 0);
        assert_eq!(fb.pixel(3, 2), GOLD, "the lock");
        println!("{}", fb.to_ascii());
    }

    #[test]
    fn swipe_shows_both_then_settles() {
        let clock = WallClock::new();
        let wifi = status(WifiState::Connected, Some(-50));
        let srv = server(ServerState::Connected, "7Q2K-M9XD-4H6P");
        let mut app = Network::new();
        press_c(&mut app, 1000);
        let render = |app: &mut Network, now_ms| {
            let ctx = Ctx { wifi: &wifi, server: &srv, ..Ctx::new(now_ms, &clock) };
            let mut fb = Framebuffer::new();
            app.render(&ctx, &mut fb);
            fb
        };
        let start = render(&mut app, 1000);
        assert_eq!(start, draw_with(Page::Overview, &wifi, &srv, 1000), "starts as the old screen");
        let middle = render(&mut app, 1000 + SLIDE_MS / 3);
        assert_ne!(middle, start);
        let settled = render(&mut app, 1000 + SLIDE_MS);
        assert_eq!(
            settled,
            draw_with(Page::Wifi, &wifi, &srv, SLIDE_MS).clone(),
            "then the new one"
        );
    }

    #[test]
    fn text_stays_right_of_the_icons() {
        let connected = status(WifiState::Connected, Some(-54));
        let srv = server(ServerState::Connected, "7Q2K-M9XD-4H6P");
        for page in [Page::Wifi, Page::Server, Page::Code] {
            for now in (0..10_000).step_by(250) {
                let fb = draw_with(page, &connected, &srv, now);
                for y in 0..HEIGHT {
                    for x in 8..TEXT_X as usize {
                        assert_eq!(
                            fb.pixel(x, y),
                            Rgb888::new(0, 0, 0),
                            "{page:?}: gap at {x},{y} at {now} ms"
                        );
                    }
                }
            }
        }
    }
}

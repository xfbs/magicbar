//! The board's apps in a web page: `magicbar-core` (the apps, the manager, the
//! effects) compiled to WebAssembly, the same code as on the board. The website's
//! `<led-panel>` drives it: it says which buttons are held and when, and paints the
//! 53 × 11 colours it gets back.
//!
//! ```js
//! import init, { Panel } from "/panel/magicbar-panel.js";
//! await init();
//! const panel = new Panel(Date.now(), -new Date().getTimezoneOffset());
//! panel.set_button("c", true);                 // held…
//! const rgb = panel.frame(performance.now());  // 53 × 11 × 3 bytes
//! ```

use magicbar_core::app::Manager;
use magicbar_core::apps::{
    alarm::Alarm, clock::Clock, life::Life, network::Network, pomodoro::Pomodoro, status::Status,
    timer::Timer,
};
use magicbar_core::input::{Button, Buttons};
use magicbar_core::net::{Ssid, WifiState, WifiStatus};
use magicbar_core::{Framebuffer, HEIGHT, RgbColor, WIDTH};
use wasm_bindgen::prelude::*;

const APPS: usize = 7;

/// The board, in a page.
#[wasm_bindgen]
pub struct Panel {
    manager: Manager<'static, APPS>,
    buttons: Buttons,
    /// Which buttons are held, by their place in `Button::ALL`.
    held: [bool; Button::ALL.len()],
    fb: Framebuffer,
    /// The page's clock when the panel was made: frames count from there.
    start_ms: f64,
}

#[wasm_bindgen]
impl Panel {
    /// A board showing the clock, set to `unix_ms` (`Date.now()`) in a zone
    /// `utc_offset_min` ahead of UTC (`-new Date().getTimezoneOffset()`).
    #[wasm_bindgen(constructor)]
    pub fn new(unix_ms: f64, utc_offset_min: i32, start_ms: f64) -> Panel {
        // The apps live as long as the page: the manager borrows them for good.
        let seed = (js_sys::Math::random() * f64::from(u32::MAX)) as u32;
        let apps: [&'static mut dyn magicbar_core::app::App; APPS] = [
            Box::leak(Box::new(Clock::new())),
            Box::leak(Box::new(Alarm::new())),
            Box::leak(Box::new(Timer::new())),
            Box::leak(Box::new(Pomodoro::new())),
            Box::leak(Box::new(Status::new())),
            Box::leak(Box::new(Network::new())),
            Box::leak(Box::new(Life::new(seed))),
        ];
        let mut manager = Manager::new(apps, 0);
        manager.clock_mut().set(0, unix_ms as i64);
        manager.clock_mut().set_utc_offset_min(utc_offset_min);
        // Something for the Network app to show.
        manager.set_wifi(WifiStatus {
            state: WifiState::Connected,
            ssid: Ssid::try_from("magicbar.org").unwrap_or_default(),
            ip: Some([192, 168, 1, 23]),
            rssi: Some(-52),
        });
        Panel {
            manager,
            buttons: Buttons::new(),
            held: [false; Button::ALL.len()],
            fb: Framebuffer::new(),
            start_ms,
        }
    }

    /// Hold (`down`) or let go of a button: `a`, `b`, `c`, `d`, `sleep`,
    /// `volume-up`, `volume-down`, `brightness-up`, `brightness-down`.
    pub fn set_button(&mut self, name: &str, down: bool) {
        let button = match name {
            "a" => Button::A,
            "b" => Button::B,
            "c" => Button::C,
            "d" => Button::D,
            "sleep" => Button::Sleep,
            "volume-up" => Button::VolumeUp,
            "volume-down" => Button::VolumeDown,
            "brightness-up" => Button::BrightnessUp,
            "brightness-down" => Button::BrightnessDown,
            _ => return,
        };
        if let Some(i) = Button::ALL.iter().position(|&b| b == button) {
            self.held[i] = down;
        }
    }

    /// The display at `now_ms` (`performance.now()`): 53 × 11 pixels, row by row,
    /// 3 bytes (red, green, blue) each. Call once per animation frame.
    pub fn frame(&mut self, now_ms: f64) -> Vec<u8> {
        let now = (now_ms - self.start_ms).max(0.0) as u64;
        let held = self.held;
        let manager = &mut self.manager;
        self.buttons.poll(
            now,
            |b| Button::ALL.iter().position(|&x| x == b).is_some_and(|i| held[i]),
            |event| manager.handle(event, now),
        );
        self.manager.render(now, &self.buttons, &mut self.fb);
        let _ = self.manager.take_sound(); // no sound on the page (yet)

        // The board starts at half brightness, which is about right on a desk; on a
        // screen, that's full. Lower steps dim the page too.
        let level = (self.manager.brightness() * 2.0).min(1.0);
        let mut out = Vec::with_capacity(WIDTH * HEIGHT * 3);
        for row in self.fb.pixels() {
            for c in row {
                for v in [c.r(), c.g(), c.b()] {
                    out.push((f32::from(v) * level) as u8);
                }
            }
        }
        out
    }
}

/// Nothing to start: the page makes a `Panel`.
fn main() {}

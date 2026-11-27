//! Draws magicbar in a window, LED by LED, using the same code as the board.
//!
//! Keys stand in for the board's buttons:
//!
//! | Key           | Button          |
//! | ------------- | --------------- |
//! | `A` `B` `C` `D` | A, B, C, D    |
//! | `S`           | sleep           |
//! | `N`           | (simulator only) a test notification |
//! | `W`           | (simulator only) next fake Wi-Fi state |
//! | `+` / `-`     | volume          |
//! | `Up` / `Down` | brightness      |
//! | `Esc`         | quits           |

use std::time::Instant;

use magicbar_core::app::Manager;
use magicbar_core::apps::{
    alarm::Alarm, clock::Clock, life::Life, network::Network, pomodoro::Pomodoro, status::Status,
    timer::Timer,
};
use magicbar_core::input::{Button, Buttons};
use magicbar_core::net::{Reason, Ssid, WifiState, WifiStatus};
use magicbar_core::sound::Player;
use magicbar_core::{Framebuffer, HEIGHT, Rgb888, RgbColor, WIDTH};
use minifb::{Key, Window, WindowOptions};

/// Window pixels per LED.
const CELL: usize = 16;
/// Radius of an LED, in window pixels.
const LED_RADIUS: f32 = 6.0;
/// Colour of an unlit LED, so the grid stays visible.
const OFF: u32 = 0x0018_1818;

/// The key that stands in for `button`.
fn key_for(button: Button) -> Key {
    match button {
        Button::A => Key::A,
        Button::B => Key::B,
        Button::C => Key::C,
        Button::D => Key::D,
        Button::Sleep => Key::S,
        Button::VolumeUp => Key::Equal,
        Button::VolumeDown => Key::Minus,
        Button::BrightnessUp => Key::Up,
        Button::BrightnessDown => Key::Down,
    }
}

fn main() {
    let (w, h) = (WIDTH * CELL, HEIGHT * CELL);
    let mut window = Window::new("magicbar", w, h, WindowOptions::default()).expect("open window");
    window.set_target_fps(60);

    let start = Instant::now();
    let mut buttons = Buttons::new();
    let mut clock = Clock::new();
    let mut alarm = Alarm::new();
    let mut timer = Timer::new();
    let mut pomodoro = Pomodoro::new();
    let mut status = Status::new();
    let mut network = Network::new();
    let mut life = Life::new(std::process::id());
    let mut manager = Manager::new(
        [&mut clock, &mut alarm, &mut timer, &mut pomodoro, &mut status, &mut network, &mut life],
        0,
    );
    // No audio: notes are printed instead.
    let mut player = Player::new();
    // The Mac's clock and time zone stand in for the CLI / server.
    let local = chrono::Local::now();
    manager.clock_mut().set(0, local.timestamp_millis());
    manager.clock_mut().set_utc_offset_min(local.offset().local_minus_utc() / 60);
    let mut notifications = 0;
    let mut wifi_state = FAKE_WIFI_STATES - 1; // connected
    let mut volume = manager.volume();
    let mut fb = Framebuffer::new();
    let mut pixels = vec![0u32; w * h];
    let mask = led_mask();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let now_ms = start.elapsed().as_millis() as u64;
        buttons.poll(
            now_ms,
            |b| window.is_key_down(key_for(b)),
            |event| {
                println!("{:?} {:?}", event.button, event.press);
                manager.handle(event, now_ms);
            },
        );
        if window.is_key_pressed(Key::W, minifb::KeyRepeat::No) {
            wifi_state = (wifi_state + 1) % FAKE_WIFI_STATES;
            println!("fake wifi: {:?}", fake_wifi(wifi_state).state);
        }
        manager.set_wifi(fake_wifi(wifi_state));
        if window.is_key_pressed(Key::N, minifb::KeyRepeat::No) {
            notifications += 1;
            manager.notify(&format!("test notification {notifications}"), Rgb888::new(255, 200, 0));
        }
        if manager.volume() != volume {
            volume = manager.volume();
            println!("volume {:.0}%", volume * 100.0);
        }

        manager.render(now_ms, &buttons, &mut fb);
        if let Some(sound) = manager.take_sound() {
            player.start(sound, now_ms);
        }
        player.poll(now_ms, |play| {
            println!(
                "♪ {} Hz, {} ms (voice {})",
                play.note.freq_hz, play.note.length_ms, play.voice
            )
        });
        draw_leds(&fb, manager.brightness(), &mask, &mut pixels);
        window.update_with_buffer(&pixels, w, h).expect("draw window");
    }
}

/// How many fake Wi-Fi states `W` cycles through.
const FAKE_WIFI_STATES: usize = 6;

/// Fake Wi-Fi status number `n`, for trying the Network app.
fn fake_wifi(n: usize) -> WifiStatus {
    let ssid = Ssid::try_from("home").unwrap();
    let state = match n {
        0 => WifiState::Starting,
        1 => WifiState::Off,
        2 => WifiState::Connecting { attempt: 1 },
        3 => WifiState::Retrying { reason: Reason::try_from("wrong password?").unwrap() },
        4 => WifiState::Joined,
        _ => WifiState::Connected,
    };
    let connected = state == WifiState::Connected;
    WifiStatus {
        ssid: if state == WifiState::Off { Ssid::new() } else { ssid },
        ip: connected.then_some([192, 168, 2, 204]),
        rssi: connected.then_some(-54),
        state,
    }
}

/// For one LED cell, how much each window pixel is covered (0.0..=1.0), antialiased.
fn led_mask() -> Vec<f32> {
    let c = CELL as f32 / 2.0;
    (0..CELL * CELL)
        .map(|i| {
            let (x, y) = ((i % CELL) as f32 + 0.5, (i / CELL) as f32 + 0.5);
            let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
            (LED_RADIUS + 0.5 - d).clamp(0.0, 1.0)
        })
        .collect()
}

/// Paint every LED as a round dot.
fn draw_leds(fb: &Framebuffer, brightness: f32, mask: &[f32], out: &mut [u32]) {
    let row_len = WIDTH * CELL;
    let off = [OFF >> 16, OFF >> 8, OFF].map(|v| (v & 0xff) as f32);
    for (y, row) in fb.pixels().iter().enumerate() {
        for (x, &color) in row.iter().enumerate() {
            let lit = [color.r(), color.g(), color.b()].map(|v| v as f32 * brightness);
            // Unlit LEDs show as dim grey; lit ones replace that with their colour.
            let rgb = [0, 1, 2].map(|k| off[k].max(lit[k]));
            for (i, &cover) in mask.iter().enumerate() {
                let (cx, cy) = (i % CELL, i / CELL);
                let channel = |k: usize| (rgb[k] * cover) as u32;
                out[(y * CELL + cy) * row_len + x * CELL + cx] =
                    channel(0) << 16 | channel(1) << 8 | channel(2);
            }
        }
    }
}

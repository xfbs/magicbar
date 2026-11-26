//! Draws magicbar in a window, LED by LED, using the same code as the board.
//!
//! Keys stand in for the board's buttons:
//!
//! | Key           | Button          |
//! | ------------- | --------------- |
//! | `A` `B` `C` `D` | A, B, C, D    |
//! | `S`           | sleep (for now: test notification) |
//! | `+` / `-`     | volume          |
//! | `Up` / `Down` | brightness      |
//! | `Esc`         | quits           |

use std::time::Instant;

use magicbar_core::app::Manager;
use magicbar_core::apps::{clock::Clock, life::Life, status::Status, timer::Timer};
use magicbar_core::input::{Button, Buttons, Press};
use magicbar_core::sound::Player;
use magicbar_core::{Framebuffer, HEIGHT, Rgb888, RgbColor, WIDTH};
use minifb::{Key, Window, WindowOptions};

/// Window pixels per LED.
const CELL: usize = 16;
/// Radius of an LED, in window pixels.
const LED_RADIUS: f32 = 6.0;
/// Colour of an unlit LED, so the grid stays visible.
const OFF: u32 = 0x0018_1818;
/// Brightness change per press or repeat.
const BRIGHTNESS_STEP: f32 = 0.05;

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
    let mut timer = Timer::new();
    let mut status = Status::new();
    let mut life = Life::new(std::process::id());
    let mut manager = Manager::new([&mut clock, &mut timer, &mut status, &mut life], 0);
    // No audio: notes are printed instead.
    let mut player = Player::new();
    // The Mac's clock and time zone stand in for the CLI / server.
    let local = chrono::Local::now();
    manager.clock_mut().set(0, local.timestamp_millis());
    manager.clock_mut().set_utc_offset_min(local.offset().local_minus_utc() / 60);
    let mut notifications = 0;
    let mut brightness: f32 = 1.0;
    let mut fb = Framebuffer::new();
    let mut pixels = vec![0u32; w * h];
    let mask = led_mask();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let now_ms = start.elapsed().as_millis() as u64;
        buttons.poll(now_ms, |b| window.is_key_down(key_for(b)), |event| {
            println!("{:?} {:?}", event.button, event.press);
            match (event.button, event.press) {
                (Button::BrightnessUp, Press::Down | Press::Repeat) => brightness = (brightness + BRIGHTNESS_STEP).min(1.0),
                (Button::BrightnessDown, Press::Down | Press::Repeat) => brightness = (brightness - BRIGHTNESS_STEP).max(0.0),
                (Button::Sleep, Press::Short) => {
                    notifications += 1;
                    manager.notify(&format!("test notification {notifications}"), Rgb888::new(255, 200, 0));
                }
                _ => manager.handle(event, now_ms),
            }
        });

        manager.render(now_ms, &buttons, &mut fb);
        if let Some(sound) = manager.take_sound() {
            player.start(sound, now_ms);
        }
        player.poll(now_ms, |play| println!("♪ {} Hz, {} ms (voice {})", play.note.freq_hz, play.note.length_ms, play.voice));
        draw_leds(&fb, brightness, &mask, &mut pixels);
        window.update_with_buffer(&pixels, w, h).expect("draw window");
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
                out[(y * CELL + cy) * row_len + x * CELL + cx] = channel(0) << 16 | channel(1) << 8 | channel(2);
            }
        }
    }
}

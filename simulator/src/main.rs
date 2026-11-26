//! Draws magicbar scenes in a window, LED by LED, using the same rendering as the board.
//!
//! Keys (mirroring the board's buttons):
//! - `A` / Space: next demo
//! - `B`: scroll a test message
//! - `Up` / `Down`: brightness
//! - `Esc`: quit

use std::time::Instant;

use magicbar_scene::{Framebuffer, HEIGHT, Rgb888, RgbColor, Scene, WIDTH, demo};
use minifb::{Key, KeyRepeat, Window, WindowOptions};

/// Window pixels per LED.
const CELL: usize = 16;
/// Radius of an LED, in window pixels.
const LED_RADIUS: f32 = 6.0;
/// Colour of an unlit LED, so the grid stays visible.
const OFF: u32 = 0x0018_1818;

fn main() {
    let (w, h) = (WIDTH * CELL, HEIGHT * CELL);
    let mut window = Window::new("magicbar", w, h, WindowOptions::default()).expect("open window");
    window.set_target_fps(60);

    let start = Instant::now();
    let mut demo_index = 0;
    let mut scene: Scene = demo::scene(demo_index);
    let mut brightness: f32 = 1.0;
    let mut fb = Framebuffer::new();
    let mut pixels = vec![0u32; w * h];
    let mask = led_mask();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        for key in window.get_keys_pressed(KeyRepeat::No) {
            match key {
                Key::A | Key::Space => {
                    demo_index = (demo_index + 1) % demo::COUNT;
                    scene = demo::scene(demo_index);
                }
                Key::B => scene.show_message("test message", Rgb888::new(255, 255, 0)),
                _ => {}
            }
        }
        for key in window.get_keys_pressed(KeyRepeat::Yes) {
            match key {
                Key::Up => brightness = (brightness + 0.1).min(1.0),
                Key::Down => brightness = (brightness - 0.1).max(0.0),
                _ => {}
            }
        }

        let now_ms = start.elapsed().as_millis() as u64;
        let Ok(()) = scene.render(now_ms, &mut fb);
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

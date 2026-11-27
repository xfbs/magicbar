//! Drawing a countdown: `MM:SS` and a bar along the bottom row that shrinks. Shared by
//! the Timer and Pomodoro apps.

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::text;
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// `left_ms` as `MM:SS`, rounded up: a 5-minute countdown shows 05:00 at the start
/// and 00:01 in its last second, never 00:00.
pub fn draw_time(left_ms: u64, color: Rgb888, fb: &mut Framebuffer) {
    let secs = left_ms.div_ceil(1000) as u32;
    let (mm, ss) = (text::two_digits(secs / 60), text::two_digits(secs % 60));
    let Ok(()) = text::draw_digit_groups(&[&mm, &ss], color, fb);
}

/// A bar along the bottom row: `left_ms` of `total_ms`, full width when all is left.
pub fn draw_bar(left_ms: u64, total_ms: u64, color: Rgb888, fb: &mut Framebuffer) {
    let width = (left_ms.min(total_ms) * WIDTH as u64).div_ceil(total_ms.max(1)) as u32;
    let bar = Rectangle::new(Point::new(0, HEIGHT as i32 - 1), Size::new(width, 1));
    let Ok(()) = fb.fill_solid(&bar, color);
}

/// `color` at a quarter of its brightness, e.g. for a bar under bright digits.
pub fn dim(color: Rgb888) -> Rgb888 {
    Rgb888::new(color.r() / 4, color.g() / 4, color.b() / 4)
}

//! Clock: the time as `HH:MM:SS`. C shows the date for a few seconds.
//!
//! Until the time is set, shows blinking dashes.

use embedded_graphics::prelude::Point;

use crate::app::{App, Ctx};
use crate::input::{Button, Event, Press};
use crate::text::{self, FONT, SMALL_FONT};
use crate::{Framebuffer, Rgb888, WIDTH};

/// How long the date stays up after pressing C.
const DATE_MS: u64 = 3000;
/// Warm white: easy on the eyes on a desk.
const COLOR: Rgb888 = Rgb888::new(255, 170, 60);
/// Top of the time's character cells. In the 6×10 font digits start one row below
/// the cell top and are 7 rows tall, so they cover rows 2..=8: centred.
const TIME_Y: i32 = 1;
/// Colon dots, relative to `TIME_Y`: either side of the digits' middle row.
const COLON_DY: [i32; 2] = [3, 5];
/// From one digit pair to the next: two 6-pixel cells plus 4 columns for the colon
/// (blank, blank, dot, blank, counting the cell's own spacing column).
const PAIR_STRIDE: i32 = 16;
/// Width of `HH:MM:SS` drawn this way (the last cell's spacing column not counted).
const TIME_WIDTH: i32 = 2 * PAIR_STRIDE + 11;
/// Top of the date's cells. 5×8 capitals cover rows 3..=8, sharing the time's
/// bottom row so switching between them doesn't jump.
const DATE_Y: i32 = 2;

/// The clock app.
#[derive(Debug, Default)]
pub struct Clock {
    /// Show the date until then (ms since boot).
    date_until_ms: u64,
}

impl Clock {
    /// A clock showing the time.
    pub fn new() -> Self {
        Self::default()
    }
}

impl App for Clock {
    fn name(&self) -> &str {
        "CLOCK"
    }

    fn shown(&mut self, _ctx: &Ctx) {
        self.date_until_ms = 0;
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        if event == (Event { button: Button::C, press: Press::Short }) {
            self.date_until_ms = ctx.now_ms + DATE_MS;
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let Some(t) = ctx.local_time() else {
            // Not set: blink, like a microwave after a power cut.
            if ctx.now_ms % 1000 < 500 {
                draw_pairs(["--", "--", "--"], fb);
            }
            return;
        };

        if ctx.now_ms < self.date_until_ms {
            let mut line: heapless::String<16> = heapless::String::new();
            let _ = core::fmt::write(&mut line, format_args!("{} {} {}", t.weekday_name(), t.day, t.month_name()));
            let Ok(()) = text::draw_centered_in(&SMALL_FONT, &line, COLOR, 0, DATE_Y, fb);
        } else {
            let mut pairs: [heapless::String<2>; 3] = Default::default();
            for (pair, value) in pairs.iter_mut().zip([t.hour, t.minute, t.second]) {
                let _ = core::fmt::write(pair, format_args!("{value:02}"));
            }
            draw_pairs(pairs.each_ref().map(|p| p.as_str()), fb);
        }
    }
}

/// Three two-character groups as `AA:BB:CC`, centred, with single-pixel colons
/// (the font's own colon is a heavy blob).
fn draw_pairs(pairs: [&str; 3], fb: &mut Framebuffer) {
    let x0 = (WIDTH as i32 - TIME_WIDTH) / 2;
    for (i, pair) in pairs.into_iter().enumerate() {
        let x = x0 + i as i32 * PAIR_STRIDE;
        let Ok(()) = text::draw_in(&FONT, pair, COLOR, Point::new(x, TIME_Y), fb);
        if i < 2 {
            for dy in COLON_DY {
                fb.set((x + 13) as usize, (TIME_Y + dy) as usize, COLOR);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::WallClock;

    /// 2023-11-14 22:13:20 UTC, a Tuesday.
    const UNIX_MS: i64 = 1_700_000_000_000;

    fn draw(clock: &mut Clock, wall: &WallClock, now_ms: u64) -> Framebuffer {
        let mut fb = Framebuffer::new();
        clock.render(&Ctx { now_ms, clock: wall }, &mut fb);
        fb
    }

    fn set_clock() -> WallClock {
        let mut wall = WallClock::new();
        wall.set(0, UNIX_MS);
        wall
    }

    #[test]
    fn shows_the_time() {
        let fb = draw(&mut Clock::new(), &set_clock(), 0);
        println!("{}", fb.to_ascii());
        assert!(fb.lit_count() > 0);
    }

    #[test]
    fn date_after_c_then_back_to_time() {
        let wall = set_clock();
        let mut clock = Clock::new();
        let time = draw(&mut clock, &wall, 0);
        clock.handle(Event { button: Button::C, press: Press::Short }, &Ctx { now_ms: 0, clock: &wall });

        let date = draw(&mut clock, &wall, 0);
        println!("{}", date.to_ascii());
        assert_ne!(date, time);
        // A second later the time has changed too, so compare against a fresh render.
        let back = draw(&mut clock, &wall, DATE_MS);
        let mut fresh = Clock::new();
        assert_eq!(back, draw(&mut fresh, &wall, DATE_MS));
    }

    #[test]
    fn blinks_when_not_set() {
        let wall = WallClock::new();
        let mut clock = Clock::new();
        assert!(draw(&mut clock, &wall, 0).lit_count() > 0);
        assert_eq!(draw(&mut clock, &wall, 600).lit_count(), 0);
    }

    #[test]
    fn widest_date_fits() {
        assert!(text::width_in(&SMALL_FONT, "WED 30 SEP") <= WIDTH as i32);
    }

    #[test]
    fn time_is_centred() {
        let fb = draw(&mut Clock::new(), &set_clock(), 0);
        let lit_columns: Vec<usize> = (0..WIDTH).filter(|&x| (0..crate::HEIGHT).any(|y| fb.pixel(x, y) != Rgb888::new(0, 0, 0))).collect();
        let (first, last) = (lit_columns[0], *lit_columns.last().unwrap());
        assert!((first as i32 - (WIDTH - 1 - last) as i32).abs() <= 1, "margins {first} and {}", WIDTH - 1 - last);
    }
}

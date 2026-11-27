//! Clock: the time as `HH:MM:SS` (or `HH:MM`). C shows the date for a few seconds.
//!
//! Digits fade out as they change (an [`Afterglow`]), and so do the time and the date
//! as they swap. Until the time is set, shows pulsing dashes.
//!
//! Settings: `SECS` (show seconds), `24H` (off: 12-hour, no AM/PM).

use crate::app::{App, Ctx};
use crate::effects::{self, Afterglow};
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Value};
use crate::text::{self, SMALL_FONT};
use crate::{Framebuffer, Rgb888};

/// How long the date stays up after pressing C.
const DATE_MS: u64 = 3000;
/// Warm white: easy on the eyes on a desk.
const COLOR: Rgb888 = Rgb888::new(255, 170, 60);
/// Top of the date's cells. 5×8 capitals cover rows 3..=8, sharing the time's
/// bottom row so switching between them doesn't jump.
const DATE_Y: i32 = 2;

/// The clock app.
#[derive(Debug)]
pub struct Clock {
    /// Show the date until then (ms since boot).
    date_until_ms: u64,
    seconds: bool,
    hour24: bool,
    glow: Afterglow,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    /// A 24-hour clock with seconds.
    pub fn new() -> Self {
        Self { date_until_ms: 0, seconds: true, hour24: true, glow: Afterglow::new() }
    }
}

const SETTINGS: &[Setting] =
    &[Setting { label: "SECS", kind: Kind::Toggle }, Setting { label: "24H", kind: Kind::Toggle }];

impl Settings for Clock {
    fn list(&self) -> &'static [Setting] {
        SETTINGS
    }

    fn get(&self, index: usize) -> Value {
        Value::Toggle(if index == 0 { self.seconds } else { self.hour24 })
    }

    fn set(&mut self, index: usize, value: Value) {
        if let Value::Toggle(on) = value {
            match index {
                0 => self.seconds = on,
                _ => self.hour24 = on,
            }
        }
    }
}

impl App for Clock {
    fn name(&self) -> &str {
        "CLOCK"
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }

    fn shown(&mut self, _ctx: &Ctx) {
        self.date_until_ms = 0;
        self.glow.reset();
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        if event == (Event { button: Button::C, press: Press::Short }) {
            self.date_until_ms = ctx.now_ms + DATE_MS;
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let Some(t) = ctx.local_time() else {
            // Not set: the dashes pulse, asking for the time (like a microwave after a
            // power cut, only gentler).
            self.glow.reset();
            let groups: &[&str] = if self.seconds { &["--", "--", "--"] } else { &["--", "--"] };
            let level = effects::pulse(ctx.now_ms, effects::PULSE_MS, effects::PULSE_LOW);
            let Ok(()) = text::draw_digit_groups(groups, effects::scaled(COLOR, level), fb);
            return;
        };

        if ctx.now_ms < self.date_until_ms {
            let mut line: heapless::String<16> = heapless::String::new();
            let _ = core::fmt::write(
                &mut line,
                format_args!("{} {} {}", t.weekday_name(), t.day, t.month_name()),
            );
            let Ok(()) = text::draw_centered_in(&SMALL_FONT, &line, COLOR, 0, DATE_Y, fb);
        } else {
            let hour = if self.hour24 {
                t.hour
            } else {
                // 0 → 12, 13 → 1.
                (t.hour + 11) % 12 + 1
            };
            let [h, m, s] = [hour, t.minute, t.second].map(|v| text::two_digits(v.into()));
            let groups: &[&str] = if self.seconds { &[&h, &m, &s] } else { &[&h, &m] };
            let Ok(()) = text::draw_digit_groups(groups, COLOR, fb);
        }
        self.glow.apply(ctx.now_ms, fb);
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
        clock.render(&Ctx::new(now_ms, wall), &mut fb);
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
        clock.handle(Event { button: Button::C, press: Press::Short }, &Ctx::new(0, &wall));

        let date = draw(&mut clock, &wall, 0);
        println!("{}", date.to_ascii());
        assert_ne!(date, time);
        // A second later the time has changed too, so compare against a fresh render.
        let back = draw(&mut clock, &wall, DATE_MS);
        let mut fresh = Clock::new();
        assert_eq!(back, draw(&mut fresh, &wall, DATE_MS));
    }

    #[test]
    fn changing_digits_fade_out() {
        use crate::effects::GLOW_MS;
        let wall = set_clock(); // 22:13:20, then :21 at 1000 ms
        let mut clock = Clock::new();
        for t in (0..1000).step_by(16) {
            draw(&mut clock, &wall, t);
        }
        let changed = draw(&mut clock, &wall, 1000);
        let fresh = draw(&mut Clock::new(), &wall, 1000);
        println!("{}", changed.to_ascii());
        assert!(changed.lit_count() > fresh.lit_count(), "the old 0 still glows");

        let mut t = 1000;
        let mut settled = changed;
        while t < 1000 + GLOW_MS {
            t += 16;
            settled = draw(&mut clock, &wall, t);
        }
        assert_eq!(settled, draw(&mut Clock::new(), &wall, t), "and is gone after the fade");
    }

    #[test]
    fn pulses_when_not_set() {
        use embedded_graphics::pixelcolor::RgbColor;
        let wall = WallClock::new();
        let mut clock = Clock::new();
        let brightest = |fb: &Framebuffer| {
            (0..crate::HEIGHT)
                .flat_map(|y| (0..crate::WIDTH).map(move |x| (x, y)))
                .map(|(x, y)| fb.pixel(x, y).r())
                .max()
                .unwrap()
        };
        let levels: Vec<u8> =
            (0..=1000).step_by(16).map(|t| brightest(&draw(&mut clock, &wall, t))).collect();
        assert_eq!(levels[0], COLOR.r(), "full");
        let half = levels[levels.len() / 2];
        assert!(half.abs_diff(COLOR.r() / 2) <= 3, "down to half, never dark: {half}");
        assert!(levels.windows(2).all(|w| w[0].abs_diff(w[1]) <= 12), "smooth: {levels:?}");
    }

    #[test]
    fn settings_change_the_display() {
        // A second apart, so nothing from the frame before is still fading.
        let wall = set_clock(); // 22:13:20
        let mut clock = Clock::new();
        let full = draw(&mut clock, &wall, 0);
        clock.set(0, Value::Toggle(false));
        let no_secs = draw(&mut clock, &wall, 1000);
        assert!(no_secs.lit_count() < full.lit_count());
        clock.set(1, Value::Toggle(false));
        let twelve = draw(&mut clock, &wall, 2000);
        println!("{}", twelve.to_ascii());
        assert_ne!(twelve, no_secs, "22 → 10");
        for s in SETTINGS {
            assert!(crate::settings::fits(s), "{}", s.label);
        }
    }

    #[test]
    fn widest_date_fits() {
        assert!(text::width_in(&SMALL_FONT, "WED 30 SEP") <= crate::WIDTH as i32);
    }

    #[test]
    fn time_is_centred() {
        let fb = draw(&mut Clock::new(), &set_clock(), 0);
        use crate::WIDTH;
        let lit_columns: Vec<usize> = (0..WIDTH)
            .filter(|&x| (0..crate::HEIGHT).any(|y| fb.pixel(x, y) != Rgb888::new(0, 0, 0)))
            .collect();
        let (first, last) = (lit_columns[0], *lit_columns.last().unwrap());
        assert!(
            (first as i32 - (WIDTH - 1 - last) as i32).abs() <= 1,
            "margins {first} and {}",
            WIDTH - 1 - last
        );
    }
}

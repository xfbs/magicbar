//! Timer: counts down, then chimes, even while another app is showing.
//!
//! | Button       | Stopped           | Running | Paused | Editing              |
//! | ------------ | ----------------- | ------- | ------ | -------------------- |
//! | C            | start             | pause   | resume | save                 |
//! | D            | –                 | reset   | reset  | cancel               |
//! | hold C       | edit the duration | –       | –      | –                    |
//! | A / B        | (switch apps)     | (switch apps) | (switch apps) | −/+ 1 minute, hold to repeat |
//!
//! The remaining time shows as `MM:SS` with a bar along the bottom row that shrinks.

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::app::{Alert, App, Ctx};
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::sound::Sound;
use crate::text;
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// Duration until changed.
const DEFAULT_MIN: u32 = 5;
/// Longest duration (two digits of minutes).
const MAX_MIN: u32 = 99;
/// Counting down, and the bar.
const COLOR: Rgb888 = Rgb888::new(80, 200, 255);
/// The bar is dimmer than the digits.
const BAR_COLOR: Rgb888 = Rgb888::new(20, 50, 64);
/// Editing: a different colour, so it's clear the buttons do something else.
const EDIT_COLOR: Rgb888 = Rgb888::new(255, 170, 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Stopped,
    Running { ends_ms: u64 },
    Paused { left_ms: u64 },
    Editing { minutes: u32 },
}

/// The timer app.
#[derive(Debug)]
pub struct Timer {
    minutes: u32,
    state: State,
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

impl Timer {
    /// Stopped, set to 5 minutes.
    pub fn new() -> Self {
        Self {
            minutes: DEFAULT_MIN,
            state: State::Stopped,
        }
    }

    fn duration_ms(&self) -> u64 {
        u64::from(self.minutes) * 60_000
    }

    /// Time left at `now_ms`.
    fn left_ms(&self, now_ms: u64) -> u64 {
        match self.state {
            State::Stopped => self.duration_ms(),
            State::Running { ends_ms } => ends_ms.saturating_sub(now_ms),
            State::Paused { left_ms } => left_ms,
            State::Editing { minutes } => u64::from(minutes) * 60_000,
        }
    }
}

const SETTINGS: &[Setting] = &[Setting {
    label: "MINS",
    kind: Kind::Number {
        min: 1,
        max: MAX_MIN as i32,
        step: 1,
        format: format_number,
    },
}];

fn format_number(n: i32) -> Text {
    let mut out = Text::new();
    let _ = core::fmt::write(&mut out, format_args!("{n}"));
    out
}

/// The duration, also editable in the app (hold C). In the menu so it is saved.
impl Settings for Timer {
    fn list(&self) -> &'static [Setting] {
        SETTINGS
    }

    fn get(&self, _index: usize) -> Value {
        Value::Number(self.minutes as i32)
    }

    fn set(&mut self, _index: usize, value: Value) {
        if let Value::Number(n) = value {
            self.minutes = n.clamp(1, MAX_MIN as i32) as u32;
        }
    }
}

impl App for Timer {
    fn name(&self) -> &str {
        "TIMER"
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }

    fn captures_input(&self) -> bool {
        matches!(self.state, State::Editing { .. })
    }

    fn holds_c(&self) -> bool {
        self.state == State::Stopped
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        let now = ctx.now_ms;
        self.state = match (self.state, event.button, event.press) {
            (State::Stopped, Button::C, Press::Short) => State::Running {
                ends_ms: now + self.duration_ms(),
            },
            (State::Stopped, Button::C, Press::Long) => State::Editing { minutes: self.minutes },

            (State::Running { ends_ms }, Button::C, Press::Short) => State::Paused {
                left_ms: ends_ms.saturating_sub(now),
            },
            (State::Paused { left_ms }, Button::C, Press::Short) => State::Running { ends_ms: now + left_ms },
            (State::Running { .. } | State::Paused { .. }, Button::D, Press::Short) => State::Stopped,

            (State::Editing { minutes }, Button::A, Press::Down | Press::Repeat) => State::Editing {
                minutes: minutes.saturating_sub(1).max(1),
            },
            (State::Editing { minutes }, Button::B, Press::Down | Press::Repeat) => State::Editing {
                minutes: (minutes + 1).min(MAX_MIN),
            },
            // Saving takes a fresh tap of C: the rest of the hold that started editing
            // (its repeats and release) can't produce one, so it never saves early.
            (State::Editing { minutes }, Button::C, Press::Short) => {
                self.minutes = minutes;
                State::Stopped
            }
            (State::Editing { .. }, Button::D, Press::Short) => State::Stopped,

            (state, _, _) => state,
        };
    }

    fn tick(&mut self, ctx: &Ctx) -> Option<Alert> {
        match self.state {
            State::Running { ends_ms } if ctx.now_ms >= ends_ms => {
                self.state = State::Stopped;
                Some(Alert {
                    text: "TIME UP",
                    color: COLOR,
                    sound: Some(Sound::Chime),
                })
            }
            _ => None,
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let now = ctx.now_ms;
        let left_ms = self.left_ms(now);
        // Round up: shows 05:00 at the start and 00:01 in the last second, never 00:00.
        let secs = left_ms.div_ceil(1000) as u32;
        let (mm, ss) = (text::two_digits(secs / 60), text::two_digits(secs % 60));

        let (color, visible) = match self.state {
            State::Editing { .. } => (EDIT_COLOR, true),
            // Paused: blink.
            State::Paused { .. } => (COLOR, now % 1000 < 600),
            _ => (COLOR, true),
        };
        if visible {
            let Ok(()) = text::draw_digit_groups(&[&mm, &ss], color, fb);
        }

        if matches!(self.state, State::Running { .. } | State::Paused { .. }) {
            let width = (left_ms * WIDTH as u64).div_ceil(self.duration_ms().max(1)) as u32;
            let bar = Rectangle::new(Point::new(0, HEIGHT as i32 - 1), Size::new(width, 1));
            let Ok(()) = fb.fill_solid(&bar, BAR_COLOR);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::WallClock;

    static CLOCK: WallClock = WallClock::new();

    fn ctx(now_ms: u64) -> Ctx<'static> {
        Ctx::new(now_ms, &CLOCK)
    }

    fn press(t: &mut Timer, button: Button, press: Press, now: u64) {
        t.handle(Event { button, press }, &ctx(now));
    }

    fn short(t: &mut Timer, button: Button, now: u64) {
        press(t, button, Press::Short, now);
    }

    #[test]
    fn runs_down_and_alerts_once() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 1000);
        assert_eq!(t.left_ms(1000), 5 * 60_000);
        assert!(t.tick(&ctx(1000 + 5 * 60_000 - 1)).is_none());
        let alert = t.tick(&ctx(1000 + 5 * 60_000)).expect("alert");
        assert_eq!(alert.sound, Some(Sound::Chime));
        assert_eq!(t.state, State::Stopped, "ready to go again");
        assert!(t.tick(&ctx(1000 + 6 * 60_000)).is_none(), "only once");
    }

    #[test]
    fn pause_keeps_the_time_left() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        short(&mut t, Button::C, 60_000); // pause with 4 min left
        assert_eq!(t.left_ms(1_000_000), 4 * 60_000);
        assert!(t.tick(&ctx(10 * 60_000)).is_none(), "paused timers don't go off");
        short(&mut t, Button::C, 1_000_000); // resume
        assert_eq!(t.left_ms(1_000_000 + 60_000), 3 * 60_000);
    }

    #[test]
    fn d_resets() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        short(&mut t, Button::D, 10_000);
        assert_eq!(t.state, State::Stopped);
        assert_eq!(t.left_ms(20_000), 5 * 60_000);
    }

    #[test]
    fn edit_with_a_and_b_then_save() {
        let mut t = Timer::new();
        press(&mut t, Button::C, Press::Long, 0);
        assert!(t.captures_input());
        // The rest of the hold neither saves nor cancels.
        press(&mut t, Button::C, Press::Repeat, 100);
        press(&mut t, Button::C, Press::Up, 200);
        assert!(t.captures_input());

        press(&mut t, Button::B, Press::Down, 300);
        for _ in 0..3 {
            press(&mut t, Button::B, Press::Repeat, 400);
        }
        press(&mut t, Button::A, Press::Down, 500);
        short(&mut t, Button::C, 600);
        assert!(!t.captures_input());
        assert_eq!(t.minutes, 5 + 4 - 1);
    }

    #[test]
    fn edit_cancel_keeps_the_old_duration() {
        let mut t = Timer::new();
        press(&mut t, Button::C, Press::Long, 0);
        press(&mut t, Button::B, Press::Down, 100);
        short(&mut t, Button::D, 200);
        assert_eq!(t.minutes, DEFAULT_MIN);
        assert!(!t.captures_input());
    }

    #[test]
    fn edit_stays_in_range() {
        let mut t = Timer::new();
        press(&mut t, Button::C, Press::Long, 0);
        for _ in 0..20 {
            press(&mut t, Button::A, Press::Repeat, 0);
        }
        short(&mut t, Button::C, 0);
        assert_eq!(t.minutes, 1);
        press(&mut t, Button::C, Press::Long, 0);
        for _ in 0..200 {
            press(&mut t, Button::B, Press::Repeat, 0);
        }
        short(&mut t, Button::C, 0);
        assert_eq!(t.minutes, MAX_MIN);
    }

    #[test]
    fn no_editing_while_running() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        press(&mut t, Button::C, Press::Long, 1000);
        assert!(!t.captures_input());
    }

    #[test]
    fn shows_time_left_and_bar() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        let mut fb = Framebuffer::new();
        t.render(&ctx(150_000), &mut fb); // half way
        println!("{}", fb.to_ascii());
        let bar = (0..WIDTH).filter(|&x| fb.pixel(x, HEIGHT - 1) != Rgb888::new(0, 0, 0)).count();
        assert_eq!(bar, WIDTH.div_ceil(2));
    }
}

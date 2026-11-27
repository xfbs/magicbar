//! Timer: counts down, then chimes, even while another app is showing.
//!
//! | Button       | Stopped           | Running | Paused | Editing              |
//! | ------------ | ----------------- | ------- | ------ | -------------------- |
//! | C            | start             | pause   | resume | save                 |
//! | D            | –                 | reset   | reset  | cancel               |
//! | hold C       | edit the duration | –       | –      | –                    |
//! | A / B        | (switch apps)     | (switch apps) | (switch apps) | +/− 1 minute, hold to repeat |
//!
//! The remaining time shows as `MM:SS` with a bar along the bottom row that shrinks.

use crate::app::{Alert, App, Ctx};
use crate::apps::countdown;
use crate::effects::{self, Afterglow, Crossfade};
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::sound::Sound;
use crate::{Framebuffer, Rgb888};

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
    Running {
        ends_ms: u64,
    },
    /// `since_ms`: when it was paused, so the pulse starts at full.
    Paused {
        left_ms: u64,
        since_ms: u64,
    },
    Editing {
        minutes: u32,
    },
}

/// The paused digits pulse like everything else that waits.
const PAUSE_PULSE_MS: u64 = effects::PULSE_MS;
const PAUSE_LOW: u8 = effects::PULSE_LOW;

/// The timer app.
#[derive(Debug)]
pub struct Timer {
    minutes: u32,
    state: State,
    glow: Afterglow,
    fade: Crossfade,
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
            glow: Afterglow::new(),
            fade: Crossfade::new(),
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
            State::Paused { left_ms, .. } => left_ms,
            State::Editing { minutes } => u64::from(minutes) * 60_000,
        }
    }
}

const SETTINGS: &[Setting] = &[Setting {
    label: "MINS",
    kind: Kind::Number { min: 1, max: MAX_MIN as i32, step: 1, format: format_number },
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

    fn stays_on(&self) -> bool {
        matches!(self.state, State::Running { .. } | State::Paused { .. })
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        let now = ctx.now_ms;
        let before = self.state;
        self.state = match (self.state, event.button, event.press) {
            (State::Stopped, Button::C, Press::Short) => {
                State::Running { ends_ms: now + self.duration_ms() }
            }
            (State::Stopped, Button::C, Press::Long) => State::Editing { minutes: self.minutes },

            (State::Running { ends_ms }, Button::C, Press::Short) => {
                State::Paused { left_ms: ends_ms.saturating_sub(now), since_ms: now }
            }
            (State::Paused { left_ms, .. }, Button::C, Press::Short) => {
                State::Running { ends_ms: now + left_ms }
            }
            (State::Running { .. } | State::Paused { .. }, Button::D, Press::Short) => {
                State::Stopped
            }

            (State::Editing { minutes }, Button::A, Press::Down | Press::Repeat) => {
                State::Editing { minutes: (minutes + 1).min(MAX_MIN) }
            }
            (State::Editing { minutes }, Button::B, Press::Down | Press::Repeat) => {
                State::Editing { minutes: minutes.saturating_sub(1).max(1) }
            }
            // Saving takes a fresh tap of C: the rest of the hold that started editing
            // (its repeats and release) can't produce one, so it never saves early.
            (State::Editing { minutes }, Button::C, Press::Short) => {
                self.minutes = minutes;
                State::Stopped
            }
            (State::Editing { .. }, Button::D, Press::Short) => State::Stopped,

            (state, _, _) => state,
        };
        // A new kind of state crossfades in; pausing and resuming don't (the digits
        // pulse), nor do the minutes changing while editing (they're live).
        let quiet = matches!(
            (before, self.state),
            (State::Running { .. }, State::Paused { .. })
                | (State::Paused { .. }, State::Running { .. })
                | (State::Editing { .. }, State::Editing { .. })
        );
        if core::mem::discriminant(&before) != core::mem::discriminant(&self.state) && !quiet {
            self.fade.start(now);
        }
    }

    fn tick(&mut self, ctx: &Ctx) -> Option<Alert> {
        match self.state {
            State::Running { ends_ms } if ctx.now_ms >= ends_ms => {
                self.state = State::Stopped;
                self.fade.start(ctx.now_ms);
                Some(Alert {
                    repeat: true,
                    passing: false,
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
        let (color, visible) = match self.state {
            State::Editing { .. } => (EDIT_COLOR, true),
            // Paused: the digits pulse, dimming to half and back.
            State::Paused { since_ms, .. } => (
                effects::scaled(COLOR, effects::pulse(now - since_ms, PAUSE_PULSE_MS, PAUSE_LOW)),
                true,
            ),
            _ => (COLOR, true),
        };
        if visible {
            countdown::draw_time(left_ms, color, fb);
        }
        if matches!(self.state, State::Running { .. } | State::Paused { .. }) {
            countdown::draw_bar(left_ms, self.duration_ms(), BAR_COLOR, fb);
        }
        // Digits fade out as they change. Not while editing: A/B repeat too fast for
        // ghosts to be anything but a blur.
        if matches!(self.state, State::Editing { .. }) {
            self.glow.reset();
        } else {
            self.glow.apply(now, fb);
        }
        self.fade.apply(now, fb);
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

    /// Frames every 16 ms from `from` to `to`; the last one.
    fn frames(t: &mut Timer, from: u64, to: u64) -> Framebuffer {
        let mut fb = Framebuffer::new();
        let mut now = from;
        while now <= to {
            fb = Framebuffer::new();
            t.render(&ctx(now), &mut fb);
            now += 16;
        }
        fb
    }

    #[test]
    fn digits_fade_while_running_not_while_editing() {
        let mut t = Timer::new();
        short(&mut t, Button::C, 0); // start: 05:00, then 04:59 at 1000 ms
        frames(&mut t, 0, 992);
        let changed = frames(&mut t, 1008, 1008);
        let mut fresh = Framebuffer::new();
        t.glow.reset();
        t.render(&ctx(1008), &mut fresh);
        assert!(changed.lit_count() > fresh.lit_count(), "the old digits still glow");

        // Editing: A changes the minutes, and nothing of the old value lingers.
        short(&mut t, Button::C, 2000); // pause
        press(&mut t, Button::C, Press::Long, 2100);
        frames(&mut t, 2100, 2400);
        press(&mut t, Button::A, Press::Down, 2416);
        let edited = frames(&mut t, 2416, 2416);
        let mut clean = Framebuffer::new();
        t.glow.reset();
        t.render(&ctx(2416), &mut clean);
        assert_eq!(edited, clean, "no ghosts while editing");
    }

    #[test]
    fn paused_digits_dim_and_brighten_again() {
        use embedded_graphics::pixelcolor::RgbColor;
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        short(&mut t, Button::C, 3000); // pause
        // The brightest channel in each frame, 16 ms apart, over one pulse.
        let mut levels = Vec::new();
        let mut now = 3000;
        while now <= 3000 + PAUSE_PULSE_MS {
            let fb = frames(&mut t, now, now);
            let red = (0..crate::HEIGHT - 1) // above the bar
                .flat_map(|y| (0..crate::WIDTH).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let c = fb.pixel(x, y);
                    c.r().max(c.g()).max(c.b())
                })
                .max()
                .unwrap_or(0);
            levels.push(red);
            now += 16;
        }
        let (first, middle, last) = (levels[0], levels[levels.len() / 2], *levels.last().unwrap());
        assert!(first >= 250 && last >= 240, "full at both ends: {first}, {last}");
        assert!(middle.abs_diff(PAUSE_LOW) <= 4, "half way down to {PAUSE_LOW}: {middle}");
        let biggest_step = levels.windows(2).map(|w| w[0].abs_diff(w[1])).max().unwrap();
        assert!(biggest_step <= 40, "fades both ways, no jumps: {levels:?}");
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

        press(&mut t, Button::A, Press::Down, 300);
        for _ in 0..3 {
            press(&mut t, Button::A, Press::Repeat, 400);
        }
        press(&mut t, Button::B, Press::Down, 500);
        short(&mut t, Button::C, 600);
        assert!(!t.captures_input());
        assert_eq!(t.minutes, 5 + 4 - 1);
    }

    #[test]
    fn edit_cancel_keeps_the_old_duration() {
        let mut t = Timer::new();
        press(&mut t, Button::C, Press::Long, 0);
        press(&mut t, Button::A, Press::Down, 100);
        short(&mut t, Button::D, 200);
        assert_eq!(t.minutes, DEFAULT_MIN);
        assert!(!t.captures_input());
    }

    #[test]
    fn edit_stays_in_range() {
        let mut t = Timer::new();
        press(&mut t, Button::C, Press::Long, 0);
        for _ in 0..20 {
            press(&mut t, Button::B, Press::Repeat, 0);
        }
        short(&mut t, Button::C, 0);
        assert_eq!(t.minutes, 1);
        press(&mut t, Button::C, Press::Long, 0);
        for _ in 0..200 {
            press(&mut t, Button::A, Press::Repeat, 0);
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
        use crate::{HEIGHT, WIDTH};
        let mut t = Timer::new();
        short(&mut t, Button::C, 0);
        let mut fb = Framebuffer::new();
        t.render(&ctx(150_000), &mut fb); // half way
        println!("{}", fb.to_ascii());
        let bar = (0..WIDTH).filter(|&x| fb.pixel(x, HEIGHT - 1) != Rgb888::new(0, 0, 0)).count();
        assert_eq!(bar, WIDTH.div_ceil(2));
    }
}

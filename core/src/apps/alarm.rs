//! Alarm: one daily alarm, with snooze.
//!
//! Settings (menu): `ACTIVE`, `TIME`, `DAYS` (daily / weekdays / weekends), `SNOOZE`
//! (minutes).
//!
//! **Hold C stops the alarm**, ringing or snoozed. Short presses can't, so a sleepy
//! tap only ever snoozes.
//!
//! | State    | Screen                                   | tap C         | hold C        |
//! | -------- | ---------------------------------------- | ------------- | ------------- |
//! | waiting  | alarm time (dim when off), days as dots  | turn on / off | –             |
//! | snoozed  | time until it rings again, in blue       | –             | stop snoozing |
//! | ringing  | takes over the screen (see below)        |               |               |
//!
//! While ringing it [takes over](App::is_ringing) the screen and buttons, whatever app
//! is showing: any short press of A–D or SLEEP snoozes, holding C dismisses. It
//! gives up after [`MAX_RING_MS`]. Either way the manager then shows this app, so
//! after a snooze the countdown and the way to stop it are right there.

use embedded_graphics::prelude::*;

use crate::app::{App, Ctx};
use crate::effects::{Afterglow, Crossfade};
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::text;
use crate::time::days_from_civil;
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// Rings at most this long, then stops by itself.
pub const MAX_RING_MS: u64 = 10 * 60_000;

const ON_COLOR: Rgb888 = Rgb888::new(255, 170, 60);
const OFF_COLOR: Rgb888 = Rgb888::new(50, 50, 50);
const SNOOZE_COLOR: Rgb888 = Rgb888::new(80, 120, 255);
const RING_COLOR: Rgb888 = Rgb888::new(255, 255, 255);
const RING_FLASH: Rgb888 = Rgb888::new(90, 0, 0);

/// Which days it rings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Days {
    /// Every day.
    Daily,
    /// Monday to Friday.
    Weekdays,
    /// Saturday and Sunday.
    Weekends,
}

const DAYS: [Days; 3] = [Days::Daily, Days::Weekdays, Days::Weekends];

impl Days {
    /// Whether it rings on `weekday` (Monday = 0).
    pub fn includes(self, weekday: u8) -> bool {
        match self {
            Days::Daily => true,
            Days::Weekdays => weekday < 5,
            Days::Weekends => weekday >= 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Ringing { since_ms: u64 },
    Snoozed { until_ms: u64 },
}

/// The alarm app.
#[derive(Debug)]
pub struct Alarm {
    on: bool,
    hour: u8,
    minute: u8,
    days: Days,
    snooze_min: u8,
    state: State,
    /// The local day (days since 1970) it last went off, so it rings once a day.
    last_rang_day: Option<i64>,
    glow: Afterglow,
    fade: Crossfade,
}

impl Default for Alarm {
    fn default() -> Self {
        Self::new()
    }
}

impl Alarm {
    /// Off, set to 07:00 on weekdays, 9 minutes snooze.
    pub fn new() -> Self {
        Self {
            on: false,
            hour: 7,
            minute: 0,
            days: Days::Weekdays,
            snooze_min: 9,
            state: State::Waiting,
            last_rang_day: None,
            glow: Afterglow::new(),
            fade: Crossfade::new(),
        }
    }

    fn snooze(&mut self, now_ms: u64) {
        self.state = State::Snoozed { until_ms: now_ms + u64::from(self.snooze_min) * 60_000 };
    }

    /// Whether it should start ringing now, by the clock.
    fn due(&self, ctx: &Ctx) -> Option<i64> {
        let t = ctx.local_time()?;
        let today = days_from_civil(t.year, t.month, t.day);
        let due = self.on
            && self.days.includes(t.weekday)
            && (t.hour, t.minute) == (self.hour, self.minute)
            && self.last_rang_day != Some(today);
        due.then_some(today)
    }
}

const SETTINGS: &[Setting] = &[
    Setting { label: "ACTIVE", kind: Kind::Toggle },
    Setting { label: "TIME", kind: Kind::Time },
    Setting { label: "DAYS", kind: Kind::Choice(&["DAILY", "WKDAY", "WKEND"]) },
    Setting {
        label: "SNOOZE",
        kind: Kind::Number { min: 1, max: 30, step: 1, format: format_minutes },
    },
];

/// `9` → `9M`.
fn format_minutes(minutes: i32) -> Text {
    let mut out = Text::new();
    let _ = core::fmt::write(&mut out, format_args!("{minutes}M"));
    out
}

impl Settings for Alarm {
    fn list(&self) -> &'static [Setting] {
        SETTINGS
    }

    fn get(&self, index: usize) -> Value {
        match index {
            0 => Value::Toggle(self.on),
            1 => Value::Time { hour: self.hour, minute: self.minute },
            2 => Value::Choice(DAYS.iter().position(|&d| d == self.days).unwrap_or(0)),
            _ => Value::Number(self.snooze_min.into()),
        }
    }

    fn set(&mut self, index: usize, value: Value) {
        match (index, value) {
            (0, Value::Toggle(on)) => self.on = on,
            (1, Value::Time { hour, minute }) => {
                (self.hour, self.minute) = (hour, minute);
                // A new time may be later today: let it ring again.
                self.last_rang_day = None;
            }
            (2, Value::Choice(i)) => self.days = DAYS.get(i).copied().unwrap_or(Days::Daily),
            (3, Value::Number(n)) => self.snooze_min = n.clamp(1, 30) as u8,
            _ => {}
        }
    }
}

impl App for Alarm {
    fn name(&self) -> &str {
        "ALARM"
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }

    fn is_ringing(&self) -> bool {
        matches!(self.state, State::Ringing { .. })
    }

    fn holds_c(&self) -> bool {
        matches!(self.state, State::Ringing { .. } | State::Snoozed { .. })
    }

    fn stays_on(&self) -> bool {
        matches!(self.state, State::Snoozed { .. })
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        let press = (self.state, event.button, event.press);
        match press {
            (State::Ringing { .. } | State::Snoozed { .. }, Button::C, Press::Long) => {
                if matches!(self.state, State::Snoozed { .. }) {
                    self.fade.start(ctx.now_ms); // from the countdown back to the alarm
                }
                self.state = State::Waiting
            }
            (
                State::Ringing { .. },
                Button::A | Button::B | Button::C | Button::D | Button::Sleep,
                Press::Short,
            ) => self.snooze(ctx.now_ms),
            (State::Waiting, Button::C, Press::Short) => {
                self.on = !self.on;
                self.fade.start(ctx.now_ms);
            }
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &Ctx) -> Option<crate::app::Alert> {
        let now = ctx.now_ms;
        match self.state {
            State::Waiting => {
                if let Some(today) = self.due(ctx) {
                    self.last_rang_day = Some(today);
                    self.state = State::Ringing { since_ms: now };
                }
            }
            State::Snoozed { until_ms } if now >= until_ms => {
                self.state = State::Ringing { since_ms: now }
            }
            State::Ringing { since_ms } if now.saturating_sub(since_ms) >= MAX_RING_MS => {
                self.state = State::Waiting
            }
            _ => {}
        }
        None
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let now = ctx.now_ms;
        let (h, m) = (text::two_digits(self.hour.into()), text::two_digits(self.minute.into()));
        match self.state {
            State::Ringing { .. } => {
                // Background flashes dark red twice a second; the time stays bright.
                if now % 500 < 250 {
                    let Ok(()) = fb.clear(RING_FLASH);
                }
                let Ok(()) = text::draw_digit_groups(&[&h, &m], RING_COLOR, fb);
                // A hard flash: urgent, not smeared by the glow.
                self.glow.reset();
                return;
            }
            State::Snoozed { until_ms } => {
                let secs = until_ms.saturating_sub(now).div_ceil(1000) as u32;
                let (mm, ss) = (text::two_digits(secs / 60), text::two_digits(secs % 60));
                let Ok(()) = text::draw_digit_groups(&[&mm, &ss], SNOOZE_COLOR, fb);
            }
            State::Waiting => {
                // The time at full either way; the days below show whether it's on.
                let Ok(()) = text::draw_digit_groups(&[&h, &m], ON_COLOR, fb);
                // Monday..Sunday along the bottom row.
                let x0 = (WIDTH - 13) / 2;
                for day in 0..7u8 {
                    let lit = self.on && self.days.includes(day);
                    let c = if lit { ON_COLOR } else { OFF_COLOR };
                    let Ok(()) =
                        Pixel(Point::new((x0 + 2 * day as usize) as i32, HEIGHT as i32 - 1), c)
                            .draw(fb);
                }
            }
        }
        // The snooze countdown's digits fade out as they change; turning it on or off
        // crossfades.
        self.glow.apply(now, fb);
        self.fade.apply(now, fb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::fits;
    use crate::time::{DateTime, WallClock};

    /// A clock reading `weekday` (Monday = 0) at `hour:minute`, at `now_ms` = 0.
    /// 2026-11-23 is a Monday.
    fn clock_at(weekday: u8, hour: u8, minute: u8) -> WallClock {
        let mut c = WallClock::new();
        let t =
            DateTime { year: 2026, month: 11, day: 23 + weekday, hour, minute, second: 0, weekday };
        c.set_local(0, &t);
        c
    }

    fn ctx(clock: &WallClock, now_ms: u64) -> Ctx<'_> {
        Ctx::new(now_ms, clock)
    }

    fn on_at_seven() -> Alarm {
        let mut a = Alarm::new();
        a.set(0, Value::Toggle(true));
        a
    }

    fn press(a: &mut Alarm, button: Button, press: Press, clock: &WallClock, now: u64) {
        a.handle(Event { button, press }, &ctx(clock, now));
    }

    #[test]
    fn settings_fit() {
        for s in SETTINGS {
            assert!(fits(s), "{}", s.label);
        }
    }

    #[test]
    fn rings_at_the_time_on_a_weekday() {
        let mut a = on_at_seven();
        let before = clock_at(0, 6, 59);
        a.tick(&ctx(&before, 0));
        assert!(!a.is_ringing());
        let at = clock_at(0, 7, 0);
        a.tick(&ctx(&at, 0));
        assert!(a.is_ringing());
    }

    #[test]
    fn not_on_weekends_or_when_off() {
        let mut a = on_at_seven();
        a.tick(&ctx(&clock_at(5, 7, 0), 0)); // Saturday
        assert!(!a.is_ringing());
        let mut off = Alarm::new();
        off.tick(&ctx(&clock_at(0, 7, 0), 0));
        assert!(!off.is_ringing());
    }

    #[test]
    fn once_per_day() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::C, Press::Long, &clock, 1000); // dismiss
        assert!(!a.is_ringing());
        a.tick(&ctx(&clock, 30_000)); // still 07:00
        assert!(!a.is_ringing(), "not again the same minute");
        let tuesday = clock_at(1, 7, 0);
        a.tick(&ctx(&tuesday, 0));
        assert!(a.is_ringing(), "next day");
    }

    #[test]
    fn any_button_snoozes_then_it_rings_again() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::B, Press::Short, &clock, 1000);
        assert!(!a.is_ringing());
        a.tick(&ctx(&clock, 1000 + 9 * 60_000 - 1));
        assert!(!a.is_ringing());
        a.tick(&ctx(&clock, 1000 + 9 * 60_000));
        assert!(a.is_ringing(), "snooze over");
    }

    #[test]
    fn holding_c_dismisses_without_snoozing_on_the_way() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::C, Press::Down, &clock, 100);
        assert!(a.is_ringing(), "Down alone does nothing");
        press(&mut a, Button::C, Press::Long, &clock, 600);
        assert_eq!(a.state, State::Waiting, "dismissed, not snoozed");
    }

    #[test]
    fn holding_d_is_not_a_dismiss() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::D, Press::Long, &clock, 600);
        assert!(a.is_ringing(), "a long D is not a dismiss");
    }

    #[test]
    fn hold_c_stops_a_snooze_but_short_presses_dont() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::A, Press::Short, &clock, 0); // snooze
        for b in [Button::A, Button::B, Button::C, Button::D] {
            press(&mut a, b, Press::Short, &clock, 1000);
        }
        assert!(matches!(a.state, State::Snoozed { .. }), "short presses leave it snoozed");
        assert!(a.holds_c());
        press(&mut a, Button::C, Press::Long, &clock, 2000);
        assert_eq!(a.state, State::Waiting);
        assert_eq!(a.get(0), Value::Toggle(true), "still on for tomorrow");
        assert!(!a.holds_c());
        a.tick(&ctx(&clock, 60 * 60_000));
        assert!(!a.is_ringing());
    }

    #[test]
    fn gives_up_eventually() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        a.tick(&ctx(&clock, MAX_RING_MS));
        assert!(!a.is_ringing());
    }

    #[test]
    fn changing_the_time_allows_another_ring_today() {
        let mut a = on_at_seven();
        let clock = clock_at(0, 7, 0);
        a.tick(&ctx(&clock, 0));
        press(&mut a, Button::C, Press::Long, &clock, 0);
        a.set(1, Value::Time { hour: 7, minute: 30 });
        a.tick(&ctx(&clock_at(0, 7, 30), 0));
        assert!(a.is_ringing());
    }

    #[test]
    fn c_toggles_when_waiting() {
        let mut a = Alarm::new();
        let clock = WallClock::new();
        press(&mut a, Button::C, Press::Short, &clock, 0);
        assert_eq!(a.get(0), Value::Toggle(true));
    }

    #[test]
    fn ringing_flashes_hard_snooze_fades() {
        let mut a = on_at_seven();
        let at = clock_at(0, 7, 0);
        a.tick(&ctx(&at, 0));
        assert!(a.is_ringing());
        let draw = |a: &mut Alarm, now: u64| {
            let mut fb = Framebuffer::new();
            a.render(&ctx(&at, now), &mut fb);
            fb
        };
        let mut now = 0;
        while now < 250 {
            assert_eq!(draw(&mut a, now).pixel(0, 0), RING_FLASH, "flash on");
            now += 16;
        }
        assert_eq!(draw(&mut a, 256).pixel(0, 0), Rgb888::new(0, 0, 0), "and off at once");

        // Snoozed: the countdown's digits fade as they change.
        press(&mut a, Button::A, Press::Short, &at, 300);
        let mut now = 300;
        while now < 1300 {
            draw(&mut a, now);
            now += 16;
        }
        let changed = draw(&mut a, 1316);
        a.glow.reset();
        let fresh = draw(&mut a, 1316);
        assert!(changed.lit_count() > fresh.lit_count(), "the old digits still glow");
    }

    #[test]
    fn off_shows_the_time_at_full_and_turning_on_crossfades() {
        let at = clock_at(0, 6, 0);
        let mut a = Alarm::new(); // off
        let draw = |a: &mut Alarm, now: u64| {
            let mut fb = Framebuffer::new();
            a.render(&ctx(&at, now), &mut fb);
            fb
        };
        let off = draw(&mut a, 0);
        assert!(off.pixels().iter().flatten().any(|&p| p == ON_COLOR), "the time at full");
        press(&mut a, Button::C, Press::Short, &at, 1000);
        assert!(a.on);
        assert_eq!(draw(&mut a, 1000), off, "off first…");
        let on = draw(&mut a, 1000 + crate::effects::CROSSFADE_MS);
        assert_ne!(on, off, "…then on (the days lit)");
    }

    #[test]
    fn screens() {
        let clock = clock_at(0, 6, 0);
        let mut a = on_at_seven();
        let mut fb = Framebuffer::new();
        a.render(&ctx(&clock, 0), &mut fb);
        println!("{}", fb.to_ascii());
        // Weekday dots: Monday lit, Sunday not.
        let x0 = (WIDTH - 13) / 2;
        assert_eq!(fb.pixel(x0, HEIGHT - 1), ON_COLOR);
        assert_eq!(fb.pixel(x0 + 12, HEIGHT - 1), OFF_COLOR);
    }
}

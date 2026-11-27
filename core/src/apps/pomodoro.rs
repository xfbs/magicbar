//! Pomodoro: work, short break, work, … and a long break after every few rounds.
//!
//! ```text
//!           ●●○○              top row: work sessions done this cycle
//!        25:00                time left, coloured by phase
//! ████████████████            bottom row: progress through the phase
//! ```
//!
//! | Button | Tap                    | Hold                                   |
//! | ------ | ---------------------- | -------------------------------------- |
//! | C      | start / pause / resume | reset the cycle (back to work, 0 done) |
//! | D      | skip to the next phase | (menu)                                 |
//!
//! At the end of a phase: one chime and a passing notification ("BREAK", "LONG
//! BREAK", "FOCUS") that scrolls by once and needs no dismissing; a press clears it
//! and still counts, so starting work after a break takes one press of C. With `AUTO` on `BREAK` (the default) breaks start by themselves but work
//! waits for C, so a break never silently turns into work while you're away.
//!
//! Settings: `WORK`, `SHORT`, `LONG` (minutes), `ROUNDS` (work sessions before the
//! long break), `AUTO` (`BREAK` / `ALL` / `OFF`).

use embedded_graphics::prelude::*;

use crate::app::{Alert, App, Ctx};
use crate::apps::countdown;
use crate::effects::{self, Afterglow, Crossfade};
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::sound::Sound;
use crate::{Framebuffer, Rgb888, WIDTH};

/// The paused digits pulse like everything else that waits.
const PAUSE_PULSE_MS: u64 = effects::PULSE_MS;
const PAUSE_LOW: u8 = effects::PULSE_LOW;
/// One breath of the current round's dot during a work session…
const BREATH_MS: u64 = 2000;
/// …down to this (255 = full). Paused, it stays where it is.
const BREATH_LOW: u8 = 128;
const WORK_COLOR: Rgb888 = Rgb888::new(255, 60, 40); // tomato
const SHORT_COLOR: Rgb888 = Rgb888::new(0, 200, 60);
const LONG_COLOR: Rgb888 = Rgb888::new(40, 120, 255);
const DOT_OFF: Rgb888 = Rgb888::new(40, 40, 40);

/// The phases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Focus.
    Work,
    /// A short break between work sessions.
    ShortBreak,
    /// The long break after the last round.
    LongBreak,
}

impl Phase {
    fn color(self) -> Rgb888 {
        match self {
            Phase::Work => WORK_COLOR,
            Phase::ShortBreak => SHORT_COLOR,
            Phase::LongBreak => LONG_COLOR,
        }
    }

    /// What the notification says when this phase begins.
    fn announcement(self) -> &'static str {
        match self {
            Phase::Work => "FOCUS",
            Phase::ShortBreak => "BREAK",
            Phase::LongBreak => "LONG BREAK",
        }
    }
}

/// When to start the next phase without waiting for C.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auto {
    /// Breaks start by themselves; work waits for C.
    Breaks,
    /// Everything starts by itself.
    All,
    /// Nothing does.
    Off,
}

const AUTO: [Auto; 3] = [Auto::Breaks, Auto::All, Auto::Off];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    /// Waiting for C.
    Idle,
    Running {
        ends_ms: u64,
    },
    Paused {
        left_ms: u64,
        /// When it was paused, so the pulse starts at full.
        since_ms: u64,
    },
}

/// The Pomodoro app.
#[derive(Debug)]
pub struct Pomodoro {
    phase: Phase,
    run: Run,
    /// Work sessions finished in this cycle.
    done: u8,
    work_min: u8,
    short_min: u8,
    long_min: u8,
    rounds: u8,
    auto: Auto,
    glow: Afterglow,
    fade: Crossfade,
}

impl Default for Pomodoro {
    fn default() -> Self {
        Self::new()
    }
}

impl Pomodoro {
    /// 25 / 5 / 15 minutes, 4 rounds, breaks start by themselves.
    pub fn new() -> Self {
        Self {
            phase: Phase::Work,
            run: Run::Idle,
            done: 0,
            work_min: 25,
            short_min: 5,
            long_min: 15,
            rounds: 4,
            auto: Auto::Breaks,
            glow: Afterglow::new(),
            fade: Crossfade::new(),
        }
    }

    fn duration_ms(&self, phase: Phase) -> u64 {
        let min = match phase {
            Phase::Work => self.work_min,
            Phase::ShortBreak => self.short_min,
            Phase::LongBreak => self.long_min,
        };
        u64::from(min) * 60_000
    }

    fn left_ms(&self, now_ms: u64) -> u64 {
        match self.run {
            Run::Idle => self.duration_ms(self.phase),
            Run::Running { ends_ms } => ends_ms.saturating_sub(now_ms),
            Run::Paused { left_ms, .. } => left_ms,
        }
    }

    /// Move to the next phase, counting a finished work session. Starts it if `start`.
    fn advance(&mut self, now_ms: u64, start: bool) {
        self.fade.start(now_ms);
        self.phase = match self.phase {
            Phase::Work => {
                self.done = self.done.saturating_add(1);
                if self.done >= self.rounds { Phase::LongBreak } else { Phase::ShortBreak }
            }
            Phase::ShortBreak => Phase::Work,
            Phase::LongBreak => {
                self.done = 0;
                Phase::Work
            }
        };
        self.run = if start {
            Run::Running { ends_ms: now_ms + self.duration_ms(self.phase) }
        } else {
            Run::Idle
        };
    }

    /// Whether the phase just begun should start by itself.
    fn auto_starts(&self, phase: Phase) -> bool {
        match self.auto {
            Auto::All => true,
            Auto::Breaks => phase != Phase::Work,
            Auto::Off => false,
        }
    }
}

const SETTINGS: &[Setting] = &[
    Setting { label: "WORK", kind: minutes(90) },
    Setting { label: "SHORT", kind: minutes(30) },
    Setting { label: "LONG", kind: minutes(60) },
    Setting {
        label: "ROUNDS",
        kind: Kind::Number { min: 1, max: 8, step: 1, format: format_plain },
    },
    Setting { label: "AUTO", kind: Kind::Choice(&["BREAK", "ALL", "OFF"]) },
];

const fn minutes(max: i32) -> Kind {
    Kind::Number { min: 1, max, step: 1, format: format_minutes }
}

fn format_minutes(n: i32) -> Text {
    let mut out = Text::new();
    let _ = core::fmt::write(&mut out, format_args!("{n}M"));
    out
}

fn format_plain(n: i32) -> Text {
    let mut out = Text::new();
    let _ = core::fmt::write(&mut out, format_args!("{n}"));
    out
}

impl Settings for Pomodoro {
    fn list(&self) -> &'static [Setting] {
        SETTINGS
    }

    fn get(&self, index: usize) -> Value {
        match index {
            0 => Value::Number(self.work_min.into()),
            1 => Value::Number(self.short_min.into()),
            2 => Value::Number(self.long_min.into()),
            3 => Value::Number(self.rounds.into()),
            _ => Value::Choice(AUTO.iter().position(|&a| a == self.auto).unwrap_or(0)),
        }
    }

    fn set(&mut self, index: usize, value: Value) {
        match (index, value) {
            (0, Value::Number(n)) => self.work_min = n.clamp(1, 90) as u8,
            (1, Value::Number(n)) => self.short_min = n.clamp(1, 30) as u8,
            (2, Value::Number(n)) => self.long_min = n.clamp(1, 60) as u8,
            (3, Value::Number(n)) => self.rounds = n.clamp(1, 8) as u8,
            (4, Value::Choice(i)) => self.auto = AUTO.get(i).copied().unwrap_or(Auto::Breaks),
            _ => {}
        }
    }
}

/// Which kind of `Run`: 0 idle, 1 running, 2 paused.
fn run_kind(run: Run) -> u8 {
    match run {
        Run::Idle => 0,
        Run::Running { .. } => 1,
        Run::Paused { .. } => 2,
    }
}

/// Between running and paused: the digits' pulse shows it, no crossfade.
fn pause_or_resume(before: u8, after: u8) -> bool {
    matches!((before, after), (1, 2) | (2, 1))
}

impl App for Pomodoro {
    fn name(&self) -> &str {
        "POMODORO"
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }

    fn holds_c(&self) -> bool {
        true // reset the cycle
    }

    fn stays_on(&self) -> bool {
        self.run != Run::Idle
    }

    fn handle(&mut self, event: Event, ctx: &Ctx) {
        let now = ctx.now_ms;
        let before = (self.phase, self.done, run_kind(self.run));
        match (event.button, event.press, self.run) {
            (Button::C, Press::Short, Run::Idle) => {
                self.run = Run::Running { ends_ms: now + self.duration_ms(self.phase) };
            }
            (Button::C, Press::Short, Run::Running { ends_ms }) => {
                self.run = Run::Paused { left_ms: ends_ms.saturating_sub(now), since_ms: now };
            }
            (Button::C, Press::Short, Run::Paused { left_ms, .. }) => {
                self.run = Run::Running { ends_ms: now + left_ms };
            }
            (Button::C, Press::Long, _) => {
                (self.phase, self.run, self.done) = (Phase::Work, Run::Idle, 0);
            }
            // Skipping keeps going if it was going; a skipped phase counts as done.
            (Button::D, Press::Short, run) => self.advance(now, run != Run::Idle),
            _ => {}
        }
        // A new state crossfades in; pausing and resuming don't (the digits pulse).
        let after = (self.phase, self.done, run_kind(self.run));
        if after != before && !pause_or_resume(before.2, after.2) {
            self.fade.start(now);
        }
    }

    fn tick(&mut self, ctx: &Ctx) -> Option<Alert> {
        let Run::Running { ends_ms } = self.run else {
            return None;
        };
        if ctx.now_ms < ends_ms {
            return None;
        }
        let next = match self.phase {
            Phase::Work if self.done + 1 >= self.rounds => Phase::LongBreak,
            Phase::Work => Phase::ShortBreak,
            _ => Phase::Work,
        };
        self.advance(ctx.now_ms, self.auto_starts(next));
        Some(Alert {
            text: self.phase.announcement(),
            color: self.phase.color(),
            sound: Some(Sound::Chime),
            repeat: false,
            // The app shows the phase anyway: nothing to acknowledge.
            passing: true,
        })
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let now = ctx.now_ms;
        let color = self.phase.color();
        let left = self.left_ms(now);

        let (digits, visible) = match self.run {
            // Not started: at full; the missing bar shows nothing is counting.
            Run::Idle => (color, true),
            // Paused: the digits pulse, dimming to half and back.
            Run::Paused { since_ms, .. } => (
                effects::scaled(color, effects::pulse(now - since_ms, PAUSE_PULSE_MS, PAUSE_LOW)),
                true,
            ),
            Run::Running { .. } => (color, true),
        };
        if visible {
            countdown::draw_time(left, digits, fb);
        }
        if self.run != Run::Idle {
            countdown::draw_bar(left, self.duration_ms(self.phase), countdown::dim(color), fb);
        }

        // Rounds along the top row: done ones lit, the current work session's
        // breathing, the rest grey.
        let n = usize::from(self.rounds);
        let x0 = (WIDTH - (2 * n - 1)) / 2;
        let done = usize::from(self.done);
        for i in 0..n {
            let c = match (i.cmp(&done), self.phase, self.run) {
                (core::cmp::Ordering::Less, _, _) => WORK_COLOR,
                (
                    core::cmp::Ordering::Equal,
                    Phase::Work,
                    Run::Running { .. } | Run::Paused { .. },
                ) => {
                    // By how far into the session it is: from full at the start, and
                    // standing still while paused, so pausing and resuming never jump.
                    let into = self.duration_ms(Phase::Work).saturating_sub(left);
                    effects::scaled(WORK_COLOR, effects::pulse(into, BREATH_MS, BREATH_LOW))
                }
                _ => DOT_OFF,
            };
            let Ok(()) = Pixel(Point::new((x0 + 2 * i) as i32, 0), c).draw(fb);
        }
        // Digits fade out as they change; a new state crossfades in.
        self.glow.apply(now, fb);
        self.fade.apply(now, fb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::fits;
    use crate::time::WallClock;

    static CLOCK: WallClock = WallClock::new();

    fn ctx(now_ms: u64) -> Ctx<'static> {
        Ctx::new(now_ms, &CLOCK)
    }

    fn tap(p: &mut Pomodoro, button: Button, now: u64) {
        p.handle(Event { button, press: Press::Short }, &ctx(now));
    }

    /// Run the current phase to its end; returns the alert.
    fn finish(p: &mut Pomodoro, now: &mut u64) -> Alert {
        let Run::Running { ends_ms } = p.run else { panic!("not running: {:?}", p.run) };
        *now = ends_ms;
        p.tick(&ctx(*now)).expect("phase ended")
    }

    #[test]
    fn settings_fit() {
        for s in SETTINGS {
            assert!(fits(s), "{}", s.label);
        }
    }

    #[test]
    fn a_full_cycle_with_default_auto() {
        let mut p = Pomodoro::new();
        let mut now = 0;
        let mut phases = Vec::new();
        tap(&mut p, Button::C, now); // start work
        for _ in 0..8 {
            let alert = finish(&mut p, &mut now);
            phases.push(alert.text);
            assert!(!alert.repeat, "a single chime");
            if p.run == Run::Idle {
                tap(&mut p, Button::C, now); // work waits for C
            }
        }
        assert_eq!(
            phases,
            ["BREAK", "FOCUS", "BREAK", "FOCUS", "BREAK", "FOCUS", "LONG BREAK", "FOCUS"]
        );
        assert_eq!(p.done, 0, "a new cycle after the long break");
    }

    #[test]
    fn breaks_start_by_themselves_work_waits() {
        let mut p = Pomodoro::new();
        let mut now = 0;
        tap(&mut p, Button::C, now);
        finish(&mut p, &mut now);
        assert!(matches!(p.run, Run::Running { .. }), "the break started");
        finish(&mut p, &mut now);
        assert_eq!((p.phase, p.run), (Phase::Work, Run::Idle), "work waits");
    }

    #[test]
    fn auto_all_and_off() {
        let mut all = Pomodoro::new();
        all.set(4, Value::Choice(1));
        let mut now = 0;
        tap(&mut all, Button::C, now);
        finish(&mut all, &mut now);
        finish(&mut all, &mut now);
        assert!(matches!(all.run, Run::Running { .. }), "work started by itself");

        let mut off = Pomodoro::new();
        off.set(4, Value::Choice(2));
        let mut now = 0;
        tap(&mut off, Button::C, now);
        finish(&mut off, &mut now);
        assert_eq!((off.phase, off.run), (Phase::ShortBreak, Run::Idle), "the break waits too");
    }

    #[test]
    fn pause_keeps_the_time() {
        let mut p = Pomodoro::new();
        tap(&mut p, Button::C, 0);
        tap(&mut p, Button::C, 60_000); // pause, 24 min left
        assert!(p.tick(&ctx(100 * 60_000)).is_none(), "paused never ends");
        tap(&mut p, Button::C, 100 * 60_000);
        assert_eq!(p.left_ms(100 * 60_000), 24 * 60_000);
    }

    #[test]
    fn d_skips_and_hold_c_resets() {
        let mut p = Pomodoro::new();
        tap(&mut p, Button::C, 0);
        tap(&mut p, Button::D, 1000); // skip work
        assert_eq!((p.phase, p.done), (Phase::ShortBreak, 1));
        assert!(matches!(p.run, Run::Running { .. }), "kept going");
        p.handle(Event { button: Button::C, press: Press::Long }, &ctx(2000));
        assert_eq!((p.phase, p.run, p.done), (Phase::Work, Run::Idle, 0));
        tap(&mut p, Button::D, 3000); // skip while idle: stays idle
        assert_eq!((p.phase, p.run), (Phase::ShortBreak, Run::Idle));
    }

    #[test]
    fn fewer_rounds_reach_the_long_break_sooner() {
        let mut p = Pomodoro::new();
        p.set(3, Value::Number(2));
        let mut now = 0;
        tap(&mut p, Button::C, now);
        assert_eq!(finish(&mut p, &mut now).text, "BREAK");
        finish(&mut p, &mut now);
        tap(&mut p, Button::C, now);
        assert_eq!(finish(&mut p, &mut now).text, "LONG BREAK");
    }

    /// Through the manager: what pressing buttons on the board does.
    #[test]
    fn one_press_starts_work_after_a_break() {
        use crate::app::Manager;
        use crate::input::Buttons;

        let mut p = Pomodoro::new();
        p.set(0, Value::Number(1)); // WORK 1M
        p.set(1, Value::Number(1)); // SHORT 1M
        let mut life = crate::apps::life::Life::new(1);
        let mut m = Manager::new([&mut p, &mut life], 0);
        let frame = |m: &mut Manager<'_, 2>, now| {
            let mut fb = Framebuffer::new();
            m.render(now, &Buttons::new(), &mut fb);
        };
        let tap = |m: &mut Manager<'_, 2>, button, now| {
            for press in [Press::Down, Press::Short, Press::Up] {
                m.handle(Event { button, press }, now);
            }
        };

        tap(&mut m, Button::C, 0); // start work
        frame(&mut m, 60_000); // work over: "BREAK", the break starts by itself
        assert_eq!(m.notification_count(), 1);
        frame(&mut m, 65_000); // scrolled by
        assert_eq!(m.notification_count(), 0, "a passing notification goes by itself");

        frame(&mut m, 120_000); // break over: "FOCUS", work waits
        assert_eq!(m.notification_count(), 1);
        tap(&mut m, Button::C, 121_000); // one press: clears it *and* starts work
        assert_eq!(m.notification_count(), 0);
        drop(m);
        assert_eq!(p.phase, Phase::Work);
        assert!(matches!(p.run, Run::Running { .. }), "work started with that same press");
    }

    #[test]
    fn digits_fade_as_they_change() {
        let mut p = Pomodoro::new();
        tap(&mut p, Button::C, 0); // 25:00, then 24:59 at 1000 ms
        let draw = |p: &mut Pomodoro, now: u64| {
            let mut fb = Framebuffer::new();
            p.render(&ctx(now), &mut fb);
            fb
        };
        let mut now = 0;
        while now < 1000 {
            draw(&mut p, now);
            now += 16;
        }
        let changed = draw(&mut p, 1008);
        p.glow.reset();
        let fresh = draw(&mut p, 1008);
        assert!(changed.lit_count() > fresh.lit_count(), "the old digits still glow");
    }

    #[test]
    fn screen() {
        let mut p = Pomodoro::new();
        p.done = 2;
        tap(&mut p, Button::C, 0);
        let mut fb = Framebuffer::new();
        p.render(&ctx(5 * 60_000 + 100), &mut fb); // 20 min left
        println!("{}", fb.to_ascii());
        let x0 = (WIDTH - 7) / 2;
        let dots: Vec<bool> = (0..4).map(|i| fb.pixel(x0 + 2 * i, 0) != DOT_OFF).collect();
        assert_eq!(dots, [true, true, true, false], "2 done + the current one");
    }

    #[test]
    fn a_reset_crossfades() {
        let mut p = Pomodoro::new();
        let draw = |p: &mut Pomodoro, now: u64| {
            let mut fb = Framebuffer::new();
            p.render(&ctx(now), &mut fb);
            fb
        };
        tap(&mut p, Button::C, 0);
        let mut t = 0;
        while t <= 60_000 {
            draw(&mut p, t);
            t += 1000;
        }
        let running = draw(&mut p, 60_016); // 24:00, bar a little shorter
        p.handle(Event { button: Button::C, press: Press::Long }, &ctx(60_032));
        assert_eq!(p.run, Run::Idle);
        assert_eq!(draw(&mut p, 60_032), running, "the running screen first…");
        let half = draw(&mut p, 60_032 + effects::CROSSFADE_MS / 2);
        let after = draw(&mut p, 60_032 + effects::CROSSFADE_MS + 400);
        assert!(half != running && half != after, "…a blend…");
        let mut fresh = Pomodoro::new();
        assert_eq!(after, draw(&mut fresh, 60_032 + effects::CROSSFADE_MS + 400), "…then idle");
    }

    #[test]
    fn the_current_dot_breathes_and_freezes_when_paused() {
        use embedded_graphics::pixelcolor::RgbColor;
        let mut p = Pomodoro::new();
        tap(&mut p, Button::C, 0); // work session 1: its dot is the first
        let x0 = (WIDTH - 7) / 2;
        let dot = |p: &mut Pomodoro, now: u64| {
            let mut fb = Framebuffer::new();
            p.render(&ctx(now), &mut fb);
            fb.pixel(x0, 0).r()
        };
        // After the start's crossfade, a whole breath: down, and full again.
        let start = effects::CROSSFADE_MS;
        let levels: Vec<u8> = (start..=BREATH_MS).step_by(16).map(|t| dot(&mut p, t)).collect();
        let middle = dot(&mut p, BREATH_MS / 2);
        assert_eq!(dot(&mut p, BREATH_MS), WORK_COLOR.r(), "full at the start of each breath");
        let low = effects::scaled(WORK_COLOR, BREATH_LOW).r();
        assert!(middle.abs_diff(low) <= 2, "down to {low} half way: {middle}");
        let biggest_step = levels.windows(2).map(|w| w[0].abs_diff(w[1])).max().unwrap();
        assert!(biggest_step <= 12, "slow and smooth: {levels:?}");

        // Paused part-way through a breath: it stays exactly there…
        let before = dot(&mut p, BREATH_MS + 300);
        tap(&mut p, Button::C, BREATH_MS + 300);
        let paused = dot(&mut p, BREATH_MS + 300);
        assert_eq!(paused, before, "no jump on pause");
        assert_eq!(dot(&mut p, BREATH_MS + 5000), paused, "still while paused");
        // …and carries on from there.
        tap(&mut p, Button::C, BREATH_MS + 6000);
        let resumed = dot(&mut p, BREATH_MS + 6000);
        assert_eq!(resumed, paused, "no jump on resume");
        assert_ne!(dot(&mut p, BREATH_MS + 6200), resumed, "breathing again");
    }
}

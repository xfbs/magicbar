//! Apps, and the manager that switches between them and owns the overlays.
//!
//! Input goes through the manager in a fixed order (see `PLAN.md`, Flows):
//!
//! 1. **Notification** showing: C dismisses it, every other press is swallowed
//! 2. **Menu** open: D closes it (the menu itself is a stub for now)
//! 3. **App view**: A / B switch apps, holding C opens the menu, and everything else
//!    on A–D goes to the app: C (short) and D (all presses)
//!
//! Once the manager or an overlay uses a press, the rest of that press (repeats, the
//! release) is swallowed too, so closing something never leaks a stray `Up` into the
//! app underneath.
//!
//! Side buttons (sleep, volume, brightness) are ignored here; the hardware side
//! handles them.

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::input::{Button, Buttons, Event, Press};
use crate::text::{self, Marquee};
use crate::time::{DateTime, WallClock};
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// What an app can know about the system. Grows as the system does (settings, …).
#[derive(Clone, Copy, Debug)]
pub struct Ctx<'c> {
    /// Milliseconds since boot.
    pub now_ms: u64,
    /// Real time, if known.
    pub clock: &'c WallClock,
}

impl Ctx<'_> {
    /// Local date and time now, if the clock has been set.
    pub fn local_time(&self) -> Option<DateTime> {
        self.clock.local(self.now_ms)
    }
}

/// Something that fills the screen and reacts to buttons.
pub trait App {
    /// Shown when switching to the app. Up to 8 characters fit.
    fn name(&self) -> &str;

    /// The app became visible.
    fn shown(&mut self, _ctx: &Ctx) {}

    /// A button event meant for the app: C short presses, and all of D.
    fn handle(&mut self, _event: Event, _ctx: &Ctx) {}

    /// Draw the app. `fb` is black when this is called.
    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer);
}

/// How long the app name stays up after switching.
pub const NAME_MS: u64 = 1000;
/// How long the name takes to slide in.
pub const SLIDE_MS: u64 = 150;
/// The menu closes after this long without a press.
pub const MENU_TIMEOUT_MS: u64 = 30_000;
/// After this long without a press, go back to the home app (the first one).
pub const IDLE_HOME_MS: u64 = 5 * 60_000;
/// Notifications waiting at most; the oldest is dropped when full.
pub const MAX_NOTIFICATIONS: usize = 8;

/// Progress below which the hold bar is not drawn, so short presses don't flash it
/// (about 150 ms of a 700 ms hold).
const HOLD_BAR_MIN: u32 = 56;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    App,
    Menu,
}

/// An app switch in progress: the new app's name slides in, then the app shows.
#[derive(Clone, Copy, Debug)]
struct Switch {
    started_ms: u64,
    /// Slides in from the right (next) or the left (previous).
    from_right: bool,
}

/// Owns the apps and decides what is on screen.
pub struct Manager<'a, const N: usize> {
    apps: [&'a mut dyn App; N],
    current: usize,
    mode: Mode,
    switch: Option<Switch>,
    notifications: heapless::Deque<Marquee, MAX_NOTIFICATIONS>,
    last_input_ms: u64,
    /// Buttons whose current press was used up; ignored until released.
    swallowed: [bool; 4],
    clock: WallClock,
}

impl<'a, const N: usize> Manager<'a, N> {
    /// Start on the first app, which is also the home app.
    pub fn new(apps: [&'a mut dyn App; N], now_ms: u64) -> Self {
        const { assert!(N > 0, "need at least one app") };
        let manager = Self {
            apps,
            current: 0,
            mode: Mode::App,
            switch: None,
            notifications: heapless::Deque::new(),
            last_input_ms: now_ms,
            swallowed: [false; 4],
            clock: WallClock::new(),
        };
        manager.apps[0].shown(&Ctx { now_ms, clock: &manager.clock });
        manager
    }

    /// The wall clock, shared by all apps.
    pub fn clock(&self) -> &WallClock {
        &self.clock
    }

    /// The wall clock, to set the time or time zone.
    pub fn clock_mut(&mut self) -> &mut WallClock {
        &mut self.clock
    }

    /// Name of the app in front.
    pub fn current_name(&self) -> &str {
        self.apps[self.current].name()
    }

    /// Whether the menu is open.
    pub fn in_menu(&self) -> bool {
        self.mode == Mode::Menu
    }

    /// Notifications waiting, including the one showing.
    pub fn notification_count(&self) -> usize {
        self.notifications.len()
    }

    /// Show a notification over everything until it is dismissed with C.
    pub fn notify(&mut self, text: &str, color: Rgb888) {
        if self.notifications.is_full() {
            self.notifications.pop_front();
        }
        let _ = self.notifications.push_back(Marquee::new(text, color));
    }

    /// Route a button event (see the module docs for the order).
    pub fn handle(&mut self, event: Event, now_ms: u64) {
        let index = match event.button {
            Button::A => 0,
            Button::B => 1,
            Button::C => 2,
            Button::D => 3,
            _ => return,
        };
        self.last_input_ms = now_ms;

        if self.swallowed[index] {
            if event.press == Press::Up {
                self.swallowed[index] = false;
            }
            return;
        }
        // Use up the rest of this press, unless it just ended.
        let mut swallow = || self.swallowed[index] = event.press != Press::Up;

        if !self.notifications.is_empty() {
            // C stays live until its short press dismisses; other buttons are used up.
            if event == (Event { button: Button::C, press: Press::Short }) {
                self.notifications.pop_front();
                swallow();
            } else if event.button != Button::C {
                swallow();
            }
            return;
        }

        match self.mode {
            Mode::Menu => {
                if event == (Event { button: Button::D, press: Press::Short }) {
                    swallow();
                    self.mode = Mode::App;
                }
            }
            Mode::App => match (event.button, event.press) {
                (Button::A, Press::Short) => self.switch_by(N - 1, false, now_ms),
                (Button::B, Press::Short) => self.switch_by(1, true, now_ms),
                (Button::A | Button::B, _) => {}
                (Button::C, Press::Long) => {
                    swallow();
                    self.mode = Mode::Menu;
                }
                _ => self.apps[self.current].handle(event, &Ctx { now_ms, clock: &self.clock }),
            },
        }
    }

    fn switch_by(&mut self, step: usize, from_right: bool, now_ms: u64) {
        if N == 1 {
            return;
        }
        self.current = (self.current + step) % N;
        self.switch = Some(Switch {
            started_ms: now_ms,
            from_right,
        });
        self.apps[self.current].shown(&Ctx { now_ms, clock: &self.clock });
    }

    /// Draw the screen at `now_ms`. `buttons` is for the hold-C progress bar.
    pub fn render(&mut self, now_ms: u64, buttons: &Buttons, fb: &mut Framebuffer) {
        let idle = now_ms.saturating_sub(self.last_input_ms);
        if self.mode == Mode::Menu && idle >= MENU_TIMEOUT_MS {
            self.mode = Mode::App;
        }
        if idle >= IDLE_HOME_MS && self.current != 0 {
            self.current = 0;
            self.switch = None;
            self.mode = Mode::App;
            self.apps[0].shown(&Ctx { now_ms, clock: &self.clock });
        }

        let Ok(()) = fb.clear(Rgb888::BLACK);
        if let Some(notification) = self.notifications.front_mut() {
            let Ok(_) = notification.render(now_ms, true, fb);
            return;
        }

        match self.mode {
            Mode::Menu => {
                let Ok(()) = text::draw_centered("MENU", Rgb888::WHITE, 0, fb);
            }
            Mode::App => {
                match self.switch {
                    Some(s) if now_ms.saturating_sub(s.started_ms) < NAME_MS => {
                        let left = SLIDE_MS.saturating_sub(now_ms.saturating_sub(s.started_ms));
                        let dx = (WIDTH as u64 * left / SLIDE_MS) as i32;
                        let dx = if s.from_right { dx } else { -dx };
                        let Ok(()) = text::draw_centered(self.apps[self.current].name(), Rgb888::WHITE, dx, fb);
                    }
                    _ => {
                        self.switch = None;
                        self.apps[self.current].render(&Ctx { now_ms, clock: &self.clock }, fb);
                    }
                }
                if let Some(progress) = buttons.hold_progress(Button::C, now_ms) {
                    draw_hold_bar(progress, fb);
                }
            }
        }
    }
}

/// A "keep holding" bar along the bottom row, `progress` in `0..=256`.
fn draw_hold_bar(progress: u32, fb: &mut Framebuffer) {
    if progress < HOLD_BAR_MIN {
        return;
    }
    let width = (progress.min(256) as usize * WIDTH).div_ceil(256);
    let bar = Rectangle::new(Point::new(0, HEIGHT as i32 - 1), Size::new(width as u32, 1));
    let Ok(()) = fb.fill_solid(&bar, Rgb888::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RgbColor;

    /// Records what it receives; fills the screen with its colour.
    struct Rec {
        name: &'static str,
        color: Rgb888,
        events: Vec<Event>,
        shown: u32,
    }

    impl Rec {
        fn new(name: &'static str, color: Rgb888) -> Self {
            Self { name, color, events: Vec::new(), shown: 0 }
        }
    }

    impl App for Rec {
        fn name(&self) -> &str {
            self.name
        }
        fn shown(&mut self, _: &Ctx) {
            self.shown += 1;
        }
        fn handle(&mut self, event: Event, _: &Ctx) {
            self.events.push(event);
        }
        fn render(&mut self, _: &Ctx, fb: &mut Framebuffer) {
            let Ok(()) = fb.clear(self.color);
        }
    }

    fn ev(button: Button, press: Press) -> Event {
        Event { button, press }
    }

    fn short(m: &mut Manager<'_, 2>, button: Button, now: u64) {
        for press in [Press::Down, Press::Short, Press::Up] {
            m.handle(ev(button, press), now);
        }
    }

    fn screen(m: &mut Manager<'_, 2>, now: u64) -> Framebuffer {
        let mut fb = Framebuffer::new();
        m.render(now, &Buttons::new(), &mut fb);
        fb
    }

    #[test]
    fn a_and_b_switch_with_the_name_first() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        assert_eq!(screen(&mut m, 0).pixel(0, 0), Rgb888::RED);

        short(&mut m, Button::B, 100);
        assert_eq!(m.current_name(), "Y");
        let fb = screen(&mut m, 100 + SLIDE_MS + 10);
        assert_ne!(fb.pixel(0, 0), Rgb888::GREEN, "name, not the app");
        assert_eq!(screen(&mut m, 100 + NAME_MS).pixel(0, 0), Rgb888::GREEN);

        short(&mut m, Button::A, 5000);
        assert_eq!(m.current_name(), "X", "wraps around");
        drop(m);
        assert_eq!(x.shown, 2);
        assert_eq!(y.shown, 1);
        assert!(x.events.is_empty() && y.events.is_empty(), "A/B never reach apps");
    }

    #[test]
    fn closing_the_menu_does_not_leak_the_release() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::C, Press::Long), 0);
        short(&mut m, Button::D, 100);
        assert!(!m.in_menu());
        drop(m);
        assert!(x.events.is_empty(), "D up stayed with the menu: {:?}", x.events);
    }

    #[test]
    fn opening_the_menu_keeps_the_rest_of_the_hold() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::C, Press::Down), 0);
        m.handle(ev(Button::C, Press::Long), 700);
        m.handle(ev(Button::C, Press::Repeat), 800);
        m.handle(ev(Button::C, Press::Up), 900);
        // The next press works normally again.
        short(&mut m, Button::D, 1000);
        assert!(!m.in_menu());
        drop(m);
        let got: Vec<_> = x.events.iter().map(|e| (e.button, e.press)).collect();
        assert_eq!(got, [(Button::C, Press::Down)], "only the start of the hold reached the app");
    }

    #[test]
    fn c_short_and_d_go_to_the_app() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        short(&mut m, Button::C, 0);
        short(&mut m, Button::D, 0);
        drop(m);
        let got: Vec<_> = x.events.iter().map(|e| (e.button, e.press)).collect();
        assert!(got.contains(&(Button::C, Press::Short)));
        assert!(got.contains(&(Button::D, Press::Short)));
    }

    #[test]
    fn hold_c_opens_menu_and_d_closes_it() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::C, Press::Down), 0);
        m.handle(ev(Button::C, Press::Long), 700);
        assert!(m.in_menu());
        short(&mut m, Button::B, 800);
        assert_eq!(m.current_name(), "X", "A/B don't switch apps in the menu");
        short(&mut m, Button::D, 900);
        assert!(!m.in_menu());
        drop(m);
        assert!(!x.events.iter().any(|e| e.press == Press::Long), "long C is the manager's");
    }

    #[test]
    fn menu_times_out() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::C, Press::Long), 0);
        screen(&mut m, MENU_TIMEOUT_MS - 1);
        assert!(m.in_menu());
        screen(&mut m, MENU_TIMEOUT_MS);
        assert!(!m.in_menu());
    }

    #[test]
    fn notification_swallows_input_until_c() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.notify("one", Rgb888::WHITE);
        m.notify("two", Rgb888::WHITE);
        assert_ne!(screen(&mut m, 0).pixel(0, 0), Rgb888::RED, "notification covers the app");

        short(&mut m, Button::B, 0);
        short(&mut m, Button::D, 0);
        assert_eq!(m.current_name(), "X");
        short(&mut m, Button::C, 0);
        assert_eq!(m.notification_count(), 1);
        short(&mut m, Button::C, 0);
        assert_eq!(m.notification_count(), 0);
        assert_eq!(screen(&mut m, 0).pixel(0, 0), Rgb888::RED);
        drop(m);
        assert!(x.events.is_empty(), "nothing leaked to the app");
    }

    #[test]
    fn notifications_drop_the_oldest_when_full() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        for _ in 0..MAX_NOTIFICATIONS + 3 {
            m.notify("n", Rgb888::WHITE);
        }
        assert_eq!(m.notification_count(), MAX_NOTIFICATIONS);
    }

    #[test]
    fn idle_goes_home() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        short(&mut m, Button::B, 0);
        screen(&mut m, IDLE_HOME_MS - 1);
        assert_eq!(m.current_name(), "Y");
        screen(&mut m, IDLE_HOME_MS);
        assert_eq!(m.current_name(), "X");
    }

    #[test]
    fn side_buttons_are_ignored() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.notify("n", Rgb888::WHITE);
        short(&mut m, Button::Sleep, 0);
        short(&mut m, Button::BrightnessUp, 0);
        assert_eq!(m.notification_count(), 1);
    }
}

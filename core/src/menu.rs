//! The settings menu: browse and edit the current app's settings, then `SYSTEM`.
//!
//! ```text
//! browse:  A / B  next / previous (hold to scroll)
//!          C      toggle flips; anything else opens the editor; SYSTEM › opens it
//!          D      back (from SYSTEM), or close the menu
//! edit:    A / B  up / down: change the value (hold to repeat)
//!          C      next field, or save after the last one
//!          D      cancel
//! ```
//!
//! Browse screen: `LABEL  VALUE` on one line (5×8 font), dots along the bottom row for
//! where you are. Edit screen: the value large, the field being edited pulsing.

use embedded_graphics::prelude::*;

use crate::effects;
use crate::input::{Button, Event, Press};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::text::{self, FONT, SMALL_FONT, Sep};
use crate::time::{DateTime, WallClock};
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// Labels, and the dots for other items.
const LABEL_COLOR: Rgb888 = Rgb888::new(200, 200, 200);
/// Values, and the dot for the current item.
const VALUE_COLOR: Rgb888 = Rgb888::new(255, 170, 60);
const DOT_COLOR: Rgb888 = Rgb888::new(40, 40, 40);
/// Top of the browse line's cells (5×8 capitals cover rows 3..=8).
const LINE_Y: i32 = 2;

/// Settings everyone has: the clock.
pub struct System<'c> {
    /// The clock to read and set.
    pub clock: &'c mut WallClock,
    /// Now, in ms since boot.
    pub now_ms: u64,
    /// Whether to set the clock from network time servers (NTP).
    pub ntp: &'c mut bool,
    /// Set when an action is chosen (`LOGOUT ALL`, `CODE NEW`), for the firmware.
    pub action: &'c mut Option<SystemAction>,
}

/// Things the system menu can ask the firmware to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemAction {
    /// Drop every login (through the server).
    LogoutAll,
    /// Ask the server for a new login code.
    NewCode,
}

const SYSTEM: &[Setting] = &[
    Setting { label: "TIME", kind: Kind::Time },
    Setting { label: "DATE", kind: Kind::Date },
    Setting {
        label: "UTC",
        kind: Kind::Number { min: -12 * 60, max: 14 * 60, step: 15, format: format_utc_offset },
    },
    Setting { label: "NTP", kind: Kind::Toggle },
    Setting { label: "LOGOUT", kind: Kind::Action("ALL") },
    Setting { label: "CODE", kind: Kind::Action("NEW") },
];

/// Minutes from UTC as `+1`, `-3:30`, `+5:45`, `0`.
pub(crate) fn format_utc_offset(minutes: i32) -> Text {
    let mut out = Text::new();
    let sign = if minutes < 0 { '-' } else { '+' };
    let (h, m) = (minutes.abs() / 60, minutes.abs() % 60);
    let _ = match (minutes, m) {
        (0, _) => out.push('0').map_err(|_| core::fmt::Error),
        (_, 0) => core::fmt::write(&mut out, format_args!("{sign}{h}")),
        _ => core::fmt::write(&mut out, format_args!("{sign}{h}:{m:02}")),
    };
    out
}

impl System<'_> {
    /// Local time now, or midnight on 1 January 2026 if the clock isn't set yet.
    fn local(&self) -> DateTime {
        self.clock.local(self.now_ms).unwrap_or(DateTime {
            year: 2026,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 3,
        })
    }
}

impl Settings for System<'_> {
    fn list(&self) -> &'static [Setting] {
        SYSTEM
    }

    fn get(&self, index: usize) -> Value {
        let t = self.local();
        match index {
            0 => Value::Time { hour: t.hour, minute: t.minute },
            1 => Value::Date { year: t.year, month: t.month, day: t.day },
            2 => Value::Number(self.clock.utc_offset_min(self.now_ms)),
            3 => Value::Toggle(*self.ntp),
            _ => Value::Toggle(false), // actions
        }
    }

    fn set(&mut self, index: usize, value: Value) {
        let mut t = self.local();
        match value {
            Value::Time { hour, minute } if index == 0 => {
                (t.hour, t.minute, t.second) = (hour, minute, 0);
                self.clock.set_local(self.now_ms, &t);
            }
            Value::Date { year, month, day } if index == 1 => {
                (t.year, t.month, t.day) = (year, month, day);
                self.clock.set_local(self.now_ms, &t);
            }
            // Keeps the moment in time; only the local reading changes. A fixed offset:
            // this drops any daylight-saving rule (`magicbar time sync` sets one).
            Value::Number(minutes) if index == 2 => self.clock.set_utc_offset_min(minutes),
            Value::Toggle(on) if index == 3 => *self.ntp = on,
            Value::Toggle(true) if index == 4 => *self.action = Some(SystemAction::LogoutAll),
            Value::Toggle(true) if index == 5 => *self.action = Some(SystemAction::NewCode),
            _ => {}
        }
    }
}

/// Where the menu finds settings.
pub struct Sources<'s> {
    /// The current app's, if it has any.
    pub app: Option<&'s mut dyn Settings>,
    /// The system's.
    pub system: &'s mut dyn Settings,
}

impl<'s> Sources<'s> {
    fn app_len(&self) -> usize {
        self.app.as_ref().map_or(0, |a| a.list().len())
    }

    /// The settings and index behind `item`, if it is a setting.
    fn target(&mut self, item: Item) -> Option<(&mut (dyn Settings + 's), usize)> {
        match item {
            Item::App(i) => self.app.as_deref_mut().map(|s| (s, i)),
            Item::System(i) => Some((&mut *self.system, i)),
            Item::OpenSystem => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// The app's settings, then `SYSTEM ›`.
    Main,
    /// The system settings.
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    App(usize),
    System(usize),
    OpenSystem,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edit {
    value: Value,
    field: u8,
}

/// What the manager should do after a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Keep the menu open.
    Open,
    /// Close it.
    Close,
}

/// The menu's state: which page and item, and the value being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Menu {
    page: Page,
    cursor: usize,
    edit: Option<Edit>,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    /// At the first item of the main page.
    pub const fn new() -> Self {
        Self { page: Page::Main, cursor: 0, edit: None }
    }

    /// Whether a value is being edited.
    pub fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Where the menu is (page, line, editing or not): when this changes, the
    /// screen shows something else.
    pub fn view(&self) -> u32 {
        let page = u32::from(self.page == Page::System);
        (page << 31) | ((self.cursor as u32) << 1) | u32::from(self.edit.is_some())
    }

    fn len(&self, src: &Sources) -> usize {
        match self.page {
            Page::Main => src.app_len() + 1,
            Page::System => src.system.list().len(),
        }
    }

    fn item(&self, src: &Sources) -> Item {
        match self.page {
            Page::Main if self.cursor < src.app_len() => Item::App(self.cursor),
            Page::Main => Item::OpenSystem,
            Page::System => Item::System(self.cursor),
        }
    }

    /// React to a press.
    pub fn handle(&mut self, event: Event, src: &mut Sources) -> Outcome {
        let item = self.item(src);
        let n = self.len(src);
        let press = (event.button, event.press);

        if let Some(edit) = &mut self.edit {
            let Some((settings, i)) = src.target(item) else {
                self.edit = None;
                return Outcome::Open;
            };
            let kind = settings.list()[i].kind;
            match press {
                (Button::A, Press::Down | Press::Repeat) => edit.value.adjust(&kind, edit.field, 1),
                (Button::B, Press::Down | Press::Repeat) => {
                    edit.value.adjust(&kind, edit.field, -1)
                }
                (Button::C, Press::Short) if edit.field + 1 < edit.value.fields() => {
                    edit.field += 1
                }
                (Button::C, Press::Short) => {
                    settings.set(i, edit.value);
                    self.edit = None;
                }
                (Button::D, Press::Short) => self.edit = None,
                _ => {}
            }
            return Outcome::Open;
        }

        match press {
            (Button::A, Press::Down | Press::Repeat) => self.cursor = (self.cursor + 1) % n,
            (Button::B, Press::Down | Press::Repeat) => self.cursor = (self.cursor + n - 1) % n,
            (Button::C, Press::Short) => match src.target(item) {
                None => {
                    self.page = Page::System;
                    self.cursor = 0;
                }
                Some((settings, i)) => match (settings.list()[i].kind, settings.get(i)) {
                    (Kind::Action(_), _) => settings.set(i, Value::Toggle(true)),
                    (_, Value::Toggle(on)) => settings.set(i, Value::Toggle(!on)),
                    (_, value) => self.edit = Some(Edit { value, field: 0 }),
                },
            },
            (Button::D, Press::Short) => match self.page {
                Page::System => {
                    self.page = Page::Main;
                    self.cursor = src.app_len(); // back on `SYSTEM ›`
                }
                Page::Main => return Outcome::Close,
            },
            _ => {}
        }
        Outcome::Open
    }

    /// Draw the menu. `fb` is black when this is called.
    pub fn render(&self, now_ms: u64, src: &mut Sources, fb: &mut Framebuffer) {
        let item = self.item(src);
        let n = self.len(src);
        let target = src.target(item);

        if let (Some(edit), Some((settings, i))) = (self.edit, target.as_ref()) {
            let kind = settings.list()[*i].kind;
            draw_editor(&edit, &kind, now_ms, fb);
            return;
        }

        let (label, value): (&str, Text) = match target {
            Some((settings, i)) => {
                let setting = settings.list()[i];
                (setting.label, settings.get(i).show(&setting.kind))
            }
            None => ("SYSTEM", Text::try_from(">").unwrap_or_default()),
        };
        let Ok(()) = text::draw_in(&SMALL_FONT, label, LABEL_COLOR, Point::new(1, LINE_Y), fb);
        let x = WIDTH as i32 - text::width_in(&SMALL_FONT, &value);
        let Ok(()) = text::draw_in(&SMALL_FONT, &value, VALUE_COLOR, Point::new(x, LINE_Y), fb);
        draw_position(self.cursor, n, fb);
    }
}

/// The value large, the field being edited pulsing (never out of sight).
fn draw_editor(edit: &Edit, kind: &Kind, now_ms: u64, fb: &mut Framebuffer) {
    match edit.value.groups() {
        Some(groups) => {
            let sep = if matches!(edit.value, Value::Date { .. }) { Sep::Dot } else { Sep::Colon };
            let field = edit.field as usize;
            // Everything but the field (separators included), at full…
            let others: heapless::Vec<&str, 3> = groups
                .iter()
                .enumerate()
                .map(|(f, g)| if f == field { "  " } else { g.as_str() })
                .collect();
            let Ok(()) = text::draw_digit_groups_with(&others, sep, VALUE_COLOR, fb);
            // …and the field on its own, pulsing.
            let only: heapless::Vec<&str, 3> = groups
                .iter()
                .enumerate()
                .map(|(f, g)| if f == field { g.as_str() } else { "  " })
                .collect();
            let mut field_fb = Framebuffer::new();
            let Ok(()) = text::draw_digit_groups_with(&only, sep, VALUE_COLOR, &mut field_fb);
            let level = effects::pulse(now_ms, effects::PULSE_MS, effects::PULSE_LOW);
            let dimmed = effects::scaled(VALUE_COLOR, level);
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    // Separators are already there, at full.
                    if field_fb.pixel(x, y) != Rgb888::BLACK && fb.pixel(x, y) == Rgb888::BLACK {
                        fb.set(x, y, dimmed);
                    }
                }
            }
        }
        None => {
            let shown = edit.value.show(kind);
            let Ok(()) = text::draw_centered_in(&FONT, &shown, VALUE_COLOR, 0, text::DIGITS_Y, fb);
        }
    }
}

/// One dot per item along the bottom row, the current one lit.
fn draw_position(cursor: usize, n: usize, fb: &mut Framebuffer) {
    if n < 2 {
        return;
    }
    let x0 = (WIDTH - (2 * n - 1)) / 2;
    for i in 0..n {
        let color = if i == cursor { VALUE_COLOR } else { DOT_COLOR };
        fb.set(x0 + 2 * i, HEIGHT - 1, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::fits;

    /// Two settings: a toggle and a choice.
    struct Fake {
        on: bool,
        choice: usize,
    }

    const FAKE: &[Setting] = &[
        Setting { label: "SECS", kind: Kind::Toggle },
        Setting { label: "MODE", kind: Kind::Choice(&["A", "B", "C"]) },
    ];

    impl Settings for Fake {
        fn list(&self) -> &'static [Setting] {
            FAKE
        }
        fn get(&self, index: usize) -> Value {
            match index {
                0 => Value::Toggle(self.on),
                _ => Value::Choice(self.choice),
            }
        }
        fn set(&mut self, index: usize, value: Value) {
            match (index, value) {
                (0, Value::Toggle(on)) => self.on = on,
                (1, Value::Choice(c)) => self.choice = c,
                _ => panic!("wrong value {value:?} for {index}"),
            }
        }
    }

    fn short(menu: &mut Menu, button: Button, src: &mut Sources) -> Outcome {
        let mut out = Outcome::Open;
        for press in [Press::Down, Press::Short, Press::Up] {
            if menu.handle(Event { button, press }, src) == Outcome::Close {
                out = Outcome::Close;
            }
        }
        out
    }

    #[test]
    fn system_settings_fit_the_line() {
        for s in SYSTEM {
            assert!(fits(s), "{}", s.label);
        }
    }

    #[test]
    fn utc_offsets() {
        let f = |m| format_utc_offset(m).as_str().to_owned();
        assert_eq!(f(0), "0");
        assert_eq!(f(60), "+1");
        assert_eq!(f(-210), "-3:30");
        assert_eq!(f(345), "+5:45");
    }

    #[test]
    fn toggle_flips_and_choice_edits() {
        let mut fake = Fake { on: false, choice: 0 };
        let mut clock = WallClock::new();
        let mut system = System { clock: &mut clock, now_ms: 0, ntp: &mut true, action: &mut None };
        let mut src = Sources { app: Some(&mut fake), system: &mut system };
        let mut menu = Menu::new();

        short(&mut menu, Button::C, &mut src); // SECS: flip
        assert!(!menu.is_editing());

        short(&mut menu, Button::A, &mut src); // → MODE
        short(&mut menu, Button::C, &mut src); // edit
        assert!(menu.is_editing());
        short(&mut menu, Button::A, &mut src);
        short(&mut menu, Button::A, &mut src);
        short(&mut menu, Button::C, &mut src); // save
        assert!(!menu.is_editing());

        short(&mut menu, Button::C, &mut src); // edit again…
        short(&mut menu, Button::A, &mut src);
        short(&mut menu, Button::D, &mut src); // …and cancel
        assert!(fake.on);
        assert_eq!(fake.choice, 2);
    }

    #[test]
    fn system_page_and_back_out() {
        let mut clock = WallClock::new();
        let mut system = System { clock: &mut clock, now_ms: 0, ntp: &mut true, action: &mut None };
        let mut src = Sources { app: None, system: &mut system };
        let mut menu = Menu::new();
        assert_eq!(menu.item(&src), Item::OpenSystem, "no app settings: SYSTEM first");
        short(&mut menu, Button::C, &mut src);
        assert_eq!(menu.item(&src), Item::System(0));
        assert_eq!(short(&mut menu, Button::D, &mut src), Outcome::Open, "back to main");
        assert_eq!(menu.item(&src), Item::OpenSystem);
        assert_eq!(short(&mut menu, Button::D, &mut src), Outcome::Close);
    }

    #[test]
    fn set_the_time_on_the_device() {
        let mut clock = WallClock::new();
        clock.set_utc_offset_min(60);
        let mut system =
            System { clock: &mut clock, now_ms: 5000, ntp: &mut true, action: &mut None };
        let mut src = Sources { app: None, system: &mut system };
        let mut menu = Menu::new();
        short(&mut menu, Button::C, &mut src); // SYSTEM
        short(&mut menu, Button::C, &mut src); // edit TIME (starts at 00:00, unset)
        for _ in 0..7 {
            short(&mut menu, Button::A, &mut src); // hours → 07
        }
        short(&mut menu, Button::C, &mut src); // → minutes
        short(&mut menu, Button::B, &mut src); // 00 → 59 (wraps)
        short(&mut menu, Button::C, &mut src); // save
        let t = clock.local(5000).expect("clock is set now");
        assert_eq!((t.hour, t.minute, t.second), (7, 59, 0));
        assert_eq!((t.year, t.month, t.day), (2026, 1, 1), "default date");
    }

    #[test]
    fn set_the_date_keeps_the_time() {
        let mut clock = WallClock::new();
        let start =
            DateTime { year: 2026, month: 3, day: 10, hour: 14, minute: 20, second: 0, weekday: 0 };
        clock.set_local(0, &start);
        let mut system = System { clock: &mut clock, now_ms: 0, ntp: &mut true, action: &mut None };
        let mut src = Sources { app: None, system: &mut system };
        let mut menu = Menu::new();
        short(&mut menu, Button::C, &mut src); // SYSTEM
        short(&mut menu, Button::A, &mut src); // → DATE
        short(&mut menu, Button::C, &mut src); // edit: day
        short(&mut menu, Button::A, &mut src); // 11
        short(&mut menu, Button::C, &mut src); // month
        short(&mut menu, Button::C, &mut src); // year
        short(&mut menu, Button::C, &mut src); // save
        let t = clock.local(0).unwrap();
        assert_eq!((t.day, t.month, t.hour, t.minute), (11, 3, 14, 20));
    }

    #[test]
    fn the_field_being_edited_pulses_and_stays_in_sight() {
        use embedded_graphics::pixelcolor::RgbColor;
        let edit = Edit { value: Value::Time { hour: 7, minute: 45 }, field: 1 };
        // Brightest pixel in the left half (hours) and the right half (minutes).
        let halves = |now: u64| {
            let mut fb = Framebuffer::new();
            draw_editor(&edit, &Kind::Time, now, &mut fb);
            let max_in = |xs: core::ops::Range<usize>| {
                xs.flat_map(|x| (0..HEIGHT).map(move |y| (x, y)))
                    .map(|(x, y)| fb.pixel(x, y).g())
                    .max()
                    .unwrap()
            };
            (max_in(0..WIDTH / 2 - 1), max_in(WIDTH / 2 + 2..WIDTH))
        };
        let full = VALUE_COLOR.g();
        let frames: Vec<(u8, u8)> = (0..=1000).step_by(16).map(halves).collect();
        assert!(frames.iter().all(|&(hours, _)| hours == full), "the other field steady");
        let minutes: Vec<u8> = frames.iter().map(|&(_, m)| m).collect();
        assert_eq!(minutes[0], full);
        let low = minutes[minutes.len() / 2];
        assert!(low.abs_diff(full / 2) <= 3, "down to half, never gone: {low}");
        assert!(minutes.windows(2).all(|w| w[0].abs_diff(w[1]) <= 12), "smooth: {minutes:?}");
    }

    #[test]
    fn browse_screen() {
        let mut fake = Fake { on: true, choice: 1 };
        let mut clock = WallClock::new();
        let mut system = System { clock: &mut clock, now_ms: 0, ntp: &mut true, action: &mut None };
        let mut src = Sources { app: Some(&mut fake), system: &mut system };
        let mut fb = Framebuffer::new();
        Menu::new().render(0, &mut src, &mut fb);
        println!("{}", fb.to_ascii());
        assert!(fb.lit_count() > 0);

        let mut menu = Menu::new();
        short(&mut menu, Button::A, &mut src);
        short(&mut menu, Button::A, &mut src); // SYSTEM
        short(&mut menu, Button::C, &mut src);
        short(&mut menu, Button::A, &mut src); // DATE
        short(&mut menu, Button::C, &mut src); // edit
        let mut fb = Framebuffer::new();
        menu.render(0, &mut src, &mut fb);
        println!("{}", fb.to_ascii());
    }
}

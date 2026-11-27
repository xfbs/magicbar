//! Apps, and the manager that switches between them and owns the overlays.
//!
//! Input goes through the manager in a fixed order (see `PLAN.md`, Flows):
//!
//! 0. **Ringing** app (an alarm): it gets A–D and SLEEP, and the screen, whatever
//!    app is current. BRIGHT± / VOL± still work. While it rings the alarm sound
//!    repeats and the volume is at least a ramp from 30 % to full over a minute
//! 1. **Login question** (`LOGIN? laptop`, from the server): hold C accepts, tap D
//!    declines, other presses are swallowed; nobody answering in 2 minutes declines
//! 2. **Notification** showing: C dismisses it, every other press is swallowed. A
//!    *passing* one (e.g. Pomodoro's "BREAK") scrolls once and goes by itself, and a
//!    press clears it and still reaches the app
//! 3. **Menu** open: everything goes to the [menu]
//! 4. **App view**: A / B switch apps, holding D opens the menu, and everything else
//!    on A–D goes to the app: all of C (tap: its action, hold: its "strong" action)
//!    and D except holding it. While an app [captures input](App::captures_input)
//!    (e.g. editing a value), it gets all of A–D
//!
//! Once the manager or an overlay uses a press, the rest of that press (repeats, the
//! release) is swallowed too, so closing something never leaks a stray `Up` into the
//! app underneath.
//!
//! Every app is [ticked](App::tick) every frame, visible or not, so a timer can go off
//! in the background. What it raises becomes a notification, with a sound that
//! repeats until dismissed; the hardware side plays [`Manager::take_sound`].
//!
//! The side buttons are the system's, whatever is showing:
//!
//! - **BRIGHT± / VOL±** step [`brightness`](Manager::brightness) and
//!   [`volume`](Manager::volume) (16 steps; hold to repeat) and show a level overlay
//!   on top of everything. Volume changes pop at the new volume. The hardware side
//!   applies both levels every frame
//! - **SLEEP** turns the display off. While it is off, the first press of any button
//!   only wakes it, and an alert wakes it by itself

use embedded_graphics::prelude::*;

use crate::effects;
use crate::input::{Button, Buttons, Event, Press};
use crate::levels::{self, Level};
use crate::menu::{self, Menu, Outcome, Sources, SystemAction};
use crate::net::{ServerStatus, WifiStatus};
use crate::persist::{self, Key, Snapshot};
use crate::settings::{Kind, Setting, Settings, Text, Value};
use crate::sound::Sound;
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
    /// How Wi-Fi is doing.
    pub wifi: &'c WifiStatus,
    /// How the server connection is doing.
    pub server: &'c ServerStatus,
}

/// Wi-Fi status for contexts made without one (tests, the simulator).
static NO_WIFI: WifiStatus = WifiStatus::new();
static NO_SERVER: ServerStatus = ServerStatus::new();

impl<'c> Ctx<'c> {
    /// A context with no Wi-Fi status (still starting), e.g. for tests.
    pub fn new(now_ms: u64, clock: &'c WallClock) -> Self {
        Self { now_ms, clock, wifi: &NO_WIFI, server: &NO_SERVER }
    }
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

    /// A button event meant for the app: C short presses, and all of D. Everything on
    /// A–D while [`captures_input`](Self::captures_input) is true.
    fn handle(&mut self, _event: Event, _ctx: &Ctx) {}

    /// The app's settings, shown first in the menu. Usually `Some(self)`.
    fn settings(&mut self) -> Option<&mut dyn Settings> {
        None
    }

    /// Whether the app is ringing (an alarm going off). A ringing app takes over the
    /// screen and A–D + SLEEP, whatever app is current, until it stops; the manager
    /// plays the alarm sound and wakes the display.
    fn is_ringing(&self) -> bool {
        false
    }

    /// Whether holding C does something right now (e.g. the timer's edit, stopping an
    /// alarm). The manager then shows the hold bar while C is held, as it always does
    /// for D and the menu.
    fn holds_c(&self) -> bool {
        false
    }

    /// Whether the app wants all of A–D right now, e.g. while editing a value with
    /// A / B. App switching and the menu are off meanwhile, so release it promptly.
    fn captures_input(&self) -> bool {
        false
    }

    /// Whether the app is busy with something worth watching (a countdown running
    /// or paused): the display then stays on it instead of going back to the home app
    /// after [`IDLE_HOME_MS`] without a press.
    fn stays_on(&self) -> bool {
        false
    }

    /// Called every frame for every app, visible or not. Return an alert to interrupt
    /// whatever is showing (e.g. a timer that ran out).
    fn tick(&mut self, _ctx: &Ctx) -> Option<Alert> {
        None
    }

    /// Draw the app. `fb` is black when this is called.
    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer);
}

/// Something an app raises from [`App::tick`]: shown as a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alert {
    /// The message.
    pub text: &'static str,
    /// Its colour.
    pub color: Rgb888,
    /// Played when it shows…
    pub sound: Option<Sound>,
    /// …and repeated until dismissed (for a minute at most), or played just once.
    pub repeat: bool,
    /// Passing: scrolls across once and goes by itself, and doesn't use up button
    /// presses (they clear it and still reach the app). For news that the app shows
    /// anyway; something you mustn't miss waits to be dismissed instead.
    pub passing: bool,
}

/// How long the app name stays up after switching.
pub const NAME_MS: u64 = 1000;
/// How long the swipe takes: the old screen slides out as the new name slides in.
pub const SLIDE_MS: u64 = 250;
/// The menu closes after this long without a press.
pub const MENU_TIMEOUT_MS: u64 = 30_000;
/// After this long without a press, go back to the home app (the first one), unless
/// the app showing [stays on](App::stays_on). Counted from the last press or the
/// last moment the app was busy, whichever is later.
pub const IDLE_HOME_MS: u64 = 5 * 60_000;
/// Notifications waiting at most; the oldest is dropped when full.
pub const MAX_NOTIFICATIONS: usize = 8;
/// A notification's sound repeats this often while it shows…
pub const SOUND_REPEAT_MS: u64 = 5000;
/// …this many times at most (about a minute), then it stays quiet.
pub const SOUND_REPEATS: u8 = 12;

/// A login question nobody answers goes away after this long (the server waits 125 s).
pub const LOGIN_PROMPT_MS: u64 = 120_000;
const LOGIN_COLOR: Rgb888 = Rgb888::new(255, 170, 60);

/// Volume pops come at most this often while holding VOL±.
pub const POP_EVERY_MS: u64 = 150;
/// The alarm sound repeats this often while ringing.
pub const ALARM_SOUND_EVERY_MS: u64 = 1000;
/// While ringing, the volume is at least this…
pub const ALARM_MIN_VOLUME: f32 = 0.3;
/// …rising to full over this long, whatever the volume setting.
pub const ALARM_RAMP_MS: u64 = 60_000;

/// Progress below which the hold bar is not drawn, so short presses don't flash it
/// (about 150 ms of a 700 ms hold).
const HOLD_BAR_MIN: u32 = 56;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    App,
    Menu,
}

/// An app switch in progress: what was on screen swipes out, the new app's name
/// swipes in, stays a moment, then the app shows.
#[derive(Clone, Debug)]
struct Switch {
    started_ms: u64,
    /// The name comes in from above (next app, A: everything moves down) or from
    /// below (previous, B: everything moves up).
    from_above: bool,
    /// The screen when the switch started, to swipe out.
    from: Framebuffer,
}

/// How far a swipe over `distance` pixels has got at `elapsed` ms, `0..=distance`,
/// easing out (fast
/// start, gentle stop).
pub(crate) fn swipe_offset(elapsed: u64, distance: usize) -> i32 {
    let t = elapsed.min(SLIDE_MS) * 1000 / SLIDE_MS; // 0..=1000
    let rest = 1000 - t;
    let eased = 1000 - rest * rest * rest / 1_000_000; // ease-out cubic
    (distance as u64 * eased / 1000) as i32
}

/// What's on screen, to notice when it changes to something else (and crossfade).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    App(usize),
    /// An app switch: the name swipes in.
    Switching,
    /// [`Menu::view`].
    Menu(u32),
    /// Its number, so the next one in the queue counts as a change too.
    Notification(u32),
    /// The question's id.
    Login(u32),
    Ringing,
}

/// How long the screen takes to crossfade to something else.
pub const SCREEN_FADE_MS: u64 = 200;
/// How long the display takes to fade out when going to sleep, or back in.
pub const SLEEP_FADE_MS: u64 = 300;

/// A notification waiting or showing.
#[derive(Clone, Debug)]
struct Notification {
    /// Numbered as they come, so each counts as something new on screen.
    number: u32,
    marquee: Marquee,
    passing: bool,
    sound: Option<Sound>,
    sounds_left: u8,
    next_sound_ms: u64,
}

/// Queue a notification, dropping the oldest when full.
fn push_notification(
    queue: &mut heapless::Deque<Notification, MAX_NOTIFICATIONS>,
    counter: &mut u32,
    text: &str,
    color: Rgb888,
    sound: Option<Sound>,
    plays: u8,
    passing: bool,
) {
    if queue.is_full() {
        queue.pop_front();
    }
    *counter = counter.wrapping_add(1);
    let _ = queue.push_back(Notification {
        number: *counter,
        marquee: Marquee::new(text, color),
        passing,
        sound,
        sounds_left: if sound.is_some() { plays } else { 0 },
        next_sound_ms: 0,
    });
}

/// Someone wants to log in: asked on the screen until answered.
#[derive(Clone, Debug)]
struct LoginPrompt {
    id: u32,
    marquee: Marquee,
    since_ms: u64,
}

/// One setting, from [`Manager::entry`]: for the CLI, which lists and changes them by
/// name without knowing any app.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'s> {
    /// The app's name, or `SYSTEM`.
    pub app: &'s str,
    /// What it is.
    pub setting: Setting,
    /// Its value now.
    pub value: Value,
}

/// Why [`Manager::set_entry`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetError {
    /// No setting with that app and label.
    Unknown,
    /// The value doesn't fit the setting.
    Invalid,
}

/// Name of the system's settings in [`Manager::entry`].
pub const SYSTEM: &str = "SYSTEM";

fn format_plain(n: i32) -> Text {
    let mut out = Text::new();
    let _ = core::fmt::write(&mut out, format_args!("{n}"));
    out
}

/// The system settings the CLI sees (the clock itself is set with its own request).
const SYSTEM_SETTINGS: &[(&str, Setting)] = &[
    (
        "UTC",
        Setting {
            label: "UTC",
            kind: Kind::Number {
                min: -12 * 60,
                max: 14 * 60,
                step: 15,
                format: menu::format_utc_offset,
            },
        },
    ),
    (
        "BRIGHT",
        Setting {
            label: "BRIGHT",
            kind: Kind::Number {
                min: levels::MIN_BRIGHTNESS as i32,
                max: levels::STEPS as i32,
                step: 1,
                format: format_plain,
            },
        },
    ),
    (
        "VOLUME",
        Setting {
            label: "VOLUME",
            kind: Kind::Number { min: 0, max: levels::STEPS as i32, step: 1, format: format_plain },
        },
    ),
    ("NTP", Setting { label: "NTP", kind: Kind::Toggle }),
];

/// Owns the apps and decides what is on screen.
pub struct Manager<'a, const N: usize> {
    apps: [&'a mut dyn App; N],
    current: usize,
    mode: Mode,
    switch: Option<Switch>,
    notifications: heapless::Deque<Notification, MAX_NOTIFICATIONS>,
    /// The last notification's number.
    notification_count: u32,
    /// What's on screen this frame, and what was on screen the frame before.
    screen: Screen,
    shown_screen: Option<Screen>,
    /// The frame shown last (before overlays), to crossfade from.
    shown: Framebuffer,
    /// A crossfade in progress: the frame it started from, and when.
    fade: Option<(Framebuffer, u64)>,
    /// Values changing in the menu fade out (only within one view of it: moving to
    /// another line crossfades instead), and the view it's for.
    menu_glow: effects::Afterglow,
    menu_glow_view: Option<u32>,
    /// Sound for the hardware side to play next.
    sound: Option<Sound>,
    last_input_ms: u64,
    /// The last moment the app showing was busy ([`App::stays_on`]).
    last_busy_ms: u64,
    menu: Menu,
    /// What `render` drew last, for swiping it out.
    last_frame: Framebuffer,
    /// Buttons whose current press was used up; ignored until released.
    swallowed: [bool; Button::ALL.len()],
    clock: WallClock,
    wifi: WifiStatus,
    server: ServerStatus,
    /// Whether to set the clock from NTP (the firmware does the network part).
    ntp: bool,
    /// A system action chosen in the menu, for the firmware.
    action: Option<SystemAction>,
    login_prompt: Option<LoginPrompt>,
    login_answer: Option<(u32, bool)>,
    /// Brightness step, `MIN_BRIGHTNESS..=STEPS`.
    brightness: u8,
    /// Volume step, `0..=STEPS`.
    volume: u8,
    display_on: bool,
    /// When `display_on` last changed, to fade out or in (`None`: no fade).
    display_changed_ms: Option<u64>,
    /// The brightness / volume overlay.
    overlay: levels::Overlay,
    last_pop_ms: Option<u64>,
    /// When the current ringing started, if something is ringing.
    ringing_since_ms: Option<u64>,
    next_alarm_sound_ms: u64,
    /// `now_ms` of the last render, for the alarm volume ramp.
    last_render_ms: u64,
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
            notification_count: 0,
            screen: Screen::App(0),
            shown_screen: None,
            shown: Framebuffer::new(),
            fade: None,
            menu_glow: effects::Afterglow::new(),
            menu_glow_view: None,
            sound: None,
            last_input_ms: now_ms,
            last_busy_ms: now_ms,
            menu: Menu::new(),
            last_frame: Framebuffer::new(),
            swallowed: [false; Button::ALL.len()],
            clock: WallClock::new(),
            wifi: WifiStatus::new(),
            server: ServerStatus::new(),
            ntp: true,
            action: None,
            login_prompt: None,
            login_answer: None,
            brightness: levels::STEPS / 2,
            volume: levels::STEPS / 2,
            display_on: true,
            display_changed_ms: None,
            overlay: levels::Overlay::new(),
            last_pop_ms: None,
            ringing_since_ms: None,
            next_alarm_sound_ms: 0,
            last_render_ms: now_ms,
        };
        manager.apps[0].shown(&Ctx {
            now_ms,
            clock: &manager.clock,
            wifi: &manager.wifi,
            server: &manager.server,
        });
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

    /// Ask on the screen whether `name` may log in (question `id`, from the server).
    pub fn ask_login(&mut self, id: u32, name: &str, now_ms: u64) {
        let mut text: heapless::String<64> = heapless::String::new();
        let _ = core::fmt::write(&mut text, format_args!("LOGIN? {name}  hold C: yes  D: no"));
        self.login_prompt =
            Some(LoginPrompt { id, marquee: Marquee::new(&text, LOGIN_COLOR), since_ms: now_ms });
        self.wake(now_ms);
        self.sound = Some(Sound::Chime);
    }

    /// The answer to a login question, once given: (question id, accepted). A question
    /// nobody answers just goes away (the server notices).
    pub fn take_login_answer(&mut self) -> Option<(u32, bool)> {
        self.login_answer.take()
    }

    /// Turn the display on, fading in, if it was off. Anything left of the level
    /// overlay from before it went to sleep is gone.
    fn wake(&mut self, now_ms: u64) {
        if !self.display_on {
            self.display_on = true;
            self.display_changed_ms = Some(now_ms);
            self.overlay.hide();
        }
    }

    /// Whether a login question is showing.
    pub fn asking_login(&self) -> bool {
        self.login_prompt.is_some()
    }

    /// A system action chosen in the menu (`LOGOUT ALL`, `CODE NEW`), if any. The
    /// firmware says how it went (with [`Manager::notify`]): it needs the server.
    pub fn take_action(&mut self) -> Option<SystemAction> {
        self.action.take()
    }

    /// Whether the clock should be set from network time (NTP). On by default.
    pub fn ntp_enabled(&self) -> bool {
        self.ntp
    }

    /// Tell apps how the server connection is doing (the firmware calls this every
    /// frame).
    pub fn set_server(&mut self, status: ServerStatus) {
        self.server = status;
    }

    /// Tell apps how Wi-Fi is doing (the firmware calls this every frame).
    pub fn set_wifi(&mut self, status: WifiStatus) {
        self.wifi = status;
    }

    /// Display brightness, `0.0..=1.0`. Never 0: [`display_on`](Self::display_on)
    /// says whether to show anything at all.
    pub fn brightness(&self) -> f32 {
        f32::from(self.brightness) / f32::from(levels::STEPS)
    }

    /// Speaker volume, `0.0..=1.0`. While an alarm rings, at least the alarm ramp
    /// (see [`ALARM_MIN_VOLUME`]), so a muted device still wakes you.
    pub fn volume(&self) -> f32 {
        let set = f32::from(self.volume) / f32::from(levels::STEPS);
        match self.ringing_since_ms {
            Some(since) => set.max(self.alarm_volume(since)),
            None => set,
        }
    }

    /// The alarm's volume floor: rising from [`ALARM_MIN_VOLUME`] to full over
    /// [`ALARM_RAMP_MS`] since ringing started, as of the last render.
    fn alarm_volume(&self, since_ms: u64) -> f32 {
        let ringing_ms = self.last_render_ms.saturating_sub(since_ms).min(ALARM_RAMP_MS);
        ALARM_MIN_VOLUME + (1.0 - ALARM_MIN_VOLUME) * ringing_ms as f32 / ALARM_RAMP_MS as f32
    }

    /// Everything to keep across reboots: each app's settings (under `APP/LABEL`),
    /// then brightness and volume (under `SYS/…`). The time and the time zone are
    /// saved separately (see [`persist`]).
    pub fn snapshot(&mut self) -> Snapshot {
        let mut out = Snapshot::new();
        for app in self.apps.iter_mut() {
            // `name` borrows the app, `settings` borrows it mutably: copy the name.
            let name: heapless::String<16> =
                heapless::String::try_from(app.name()).unwrap_or_default();
            if let Some(settings) = app.settings() {
                for (i, setting) in settings.list().iter().enumerate() {
                    let _ = out.push((persist::key(&name, setting.label), settings.get(i)));
                }
            }
        }
        // The time zone is saved separately, as text (see `persist::ZONE_KEY`).
        for (name, value) in [("BRIGHT", self.brightness.into()), ("VOLUME", self.volume.into())] {
            let _ = out.push((persist::key("SYS", name), Value::Number(value)));
        }
        let _ = out.push((persist::key("SYS", "NTP"), Value::Toggle(self.ntp)));
        out
    }

    /// Put back a value from [`snapshot`](Self::snapshot). Unknown keys and values
    /// of the wrong kind are ignored.
    pub fn restore(&mut self, key: Key, value: Value) {
        let number = |v: Value| match v {
            Value::Number(n) => Some(n),
            _ => None,
        };
        if key == persist::key("SYS", "UTC") {
            if let Some(n) = number(value) {
                self.clock.set_utc_offset_min(n.clamp(-12 * 60, 14 * 60));
            }
            return;
        }
        if key == persist::key("SYS", "BRIGHT") {
            if let Some(n) = number(value) {
                self.brightness =
                    n.clamp(levels::MIN_BRIGHTNESS.into(), levels::STEPS.into()) as u8;
            }
            return;
        }
        if key == persist::key("SYS", "NTP") {
            if let Value::Toggle(on) = value {
                self.ntp = on;
            }
            return;
        }
        if key == persist::key("SYS", "VOLUME") {
            if let Some(n) = number(value) {
                self.volume = n.clamp(0, levels::STEPS.into()) as u8;
            }
            return;
        }
        for app in self.apps.iter_mut() {
            let name: heapless::String<16> =
                heapless::String::try_from(app.name()).unwrap_or_default();
            let Some(settings) = app.settings() else { continue };
            let list = settings.list();
            if let Some(i) = list.iter().position(|s| persist::key(&name, s.label) == key) {
                if value.fits(&list[i].kind) {
                    settings.set(i, value);
                }
                return;
            }
        }
    }

    /// Setting number `n`: every app's settings in order, then the system's (time
    /// zone, brightness, volume). `None` past the last one.
    // By index: returning a borrow from inside an `iter_mut` loop doesn't pass the
    // borrow checker (yet).
    #[allow(clippy::needless_range_loop)]
    pub fn entry(&mut self, mut n: usize) -> Option<Entry<'_>> {
        for i in 0..N {
            let count = self.apps[i].settings().map_or(0, |s| s.list().len());
            if n < count {
                let settings = self.apps[i].settings()?;
                let (setting, value) = (settings.list()[n], settings.get(n));
                return Some(Entry { app: self.apps[i].name(), setting, value });
            }
            n -= count;
        }
        let &(_, setting) = SYSTEM_SETTINGS.get(n)?;
        let value = match setting.label {
            "UTC" => Value::Number(self.clock.utc_offset_min(self.last_render_ms)),
            "BRIGHT" => Value::Number(self.brightness.into()),
            "NTP" => Value::Toggle(self.ntp),
            _ => Value::Number(self.volume.into()),
        };
        Some(Entry { app: SYSTEM, setting, value })
    }

    /// Change a setting by app name (or [`SYSTEM`]) and label, ignoring case.
    pub fn set_entry(&mut self, app: &str, label: &str, value: Value) -> Result<(), SetError> {
        if app.eq_ignore_ascii_case(SYSTEM) {
            let (name, setting) = SYSTEM_SETTINGS
                .iter()
                .find(|(_, s)| s.label.eq_ignore_ascii_case(label))
                .ok_or(SetError::Unknown)?;
            if !value.fits(&setting.kind) {
                return Err(SetError::Invalid);
            }
            self.restore(persist::key("SYS", name), value);
            return Ok(());
        }
        for app_ in self.apps.iter_mut() {
            if !app_.name().eq_ignore_ascii_case(app) {
                continue;
            }
            let settings = app_.settings().ok_or(SetError::Unknown)?;
            let list = settings.list();
            let index = list
                .iter()
                .position(|s| s.label.eq_ignore_ascii_case(label))
                .ok_or(SetError::Unknown)?;
            if !value.fits(&list[index].kind) {
                return Err(SetError::Invalid);
            }
            settings.set(index, value);
            return Ok(());
        }
        Err(SetError::Unknown)
    }

    /// The app that is ringing, if any.
    fn ringing(&self) -> Option<usize> {
        self.apps.iter().position(|app| app.is_ringing())
    }

    /// Whether the display is on. When off, [`render`](Self::render) draws black.
    pub fn display_on(&self) -> bool {
        self.display_on
    }

    fn step_brightness(&mut self, delta: i8, now_ms: u64) {
        self.brightness = self
            .brightness
            .saturating_add_signed(delta)
            .clamp(levels::MIN_BRIGHTNESS, levels::STEPS);
        self.overlay.show(Level::Brightness, self.brightness, now_ms);
    }

    fn step_volume(&mut self, delta: i8, now_ms: u64) {
        self.volume = self.volume.saturating_add_signed(delta).min(levels::STEPS);
        self.overlay.show(Level::Volume, self.volume, now_ms);
        let pop_due = self.last_pop_ms.is_none_or(|last| now_ms >= last + POP_EVERY_MS);
        if self.volume > 0 && pop_due {
            self.sound = Some(Sound::Pop);
            self.last_pop_ms = Some(now_ms);
        }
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
        push_notification(
            &mut self.notifications,
            &mut self.notification_count,
            text,
            color,
            None,
            0,
            false,
        );
    }

    /// Like [`notify`](Self::notify), with a sound that repeats until dismissed.
    pub fn notify_with_sound(&mut self, text: &str, color: Rgb888, sound: Sound) {
        push_notification(
            &mut self.notifications,
            &mut self.notification_count,
            text,
            color,
            Some(sound),
            SOUND_REPEATS,
            false,
        );
    }

    /// A sound to play now, if any. Call every frame, after [`render`](Self::render).
    pub fn take_sound(&mut self) -> Option<Sound> {
        self.sound.take()
    }

    /// Route a button event (see the module docs for the order).
    pub fn handle(&mut self, event: Event, now_ms: u64) {
        let index = event.button as usize;
        if self.swallowed[index] {
            if event.press == Press::Up {
                self.swallowed[index] = false;
            }
            return;
        }

        // Display off: the first press only wakes it.
        if !self.display_on {
            if event.press == Press::Down {
                self.wake(now_ms);
                self.last_input_ms = now_ms;
                self.swallowed[index] = true;
            }
            return;
        }

        // A login question: hold C accepts, tap D declines, the rest is swallowed.
        if self.ringing().is_none()
            && let Some(prompt) = &self.login_prompt
            && matches!(event.button, Button::A | Button::B | Button::C | Button::D | Button::Sleep)
        {
            self.last_input_ms = now_ms;
            let answer = match (event.button, event.press) {
                (Button::C, Press::Long) => Some(true),
                (Button::D, Press::Short) => Some(false),
                _ => None,
            };
            if let Some(accepted) = answer {
                self.login_answer = Some((prompt.id, accepted));
                self.login_prompt = None;
                let text = if accepted { "LOGGED IN" } else { "DECLINED" };
                push_notification(
                    &mut self.notifications,
                    &mut self.notification_count,
                    text,
                    LOGIN_COLOR,
                    None,
                    0,
                    true,
                );
                // Answered: the rest of this press mustn't reach whatever is underneath.
                self.swallowed[index] = event.press != Press::Up;
            }
            return;
        }

        // A ringing alarm gets A–D and SLEEP, whatever is showing. Once it stops (snooze
        // or dismiss), the rest of that press is used up, and its app comes to the
        // front: after a snooze, the countdown and the way to stop it are right there.
        if let Some(r) = self.ringing()
            && matches!(event.button, Button::A | Button::B | Button::C | Button::D | Button::Sleep)
        {
            self.last_input_ms = now_ms;
            self.apps[r].handle(
                event,
                &Ctx { now_ms, clock: &self.clock, wifi: &self.wifi, server: &self.server },
            );
            if !self.apps[r].is_ringing() {
                self.swallowed[index] = event.press != Press::Up;
                self.current = r;
                self.mode = Mode::App;
                self.switch = None;
                self.apps[r].shown(&Ctx {
                    now_ms,
                    clock: &self.clock,
                    wifi: &self.wifi,
                    server: &self.server,
                });
            }
            return;
        }

        // Side buttons: the system's, whatever is showing.
        match (event.button, event.press) {
            (Button::BrightnessUp, Press::Down | Press::Repeat) => {
                return self.step_brightness(1, now_ms);
            }
            (Button::BrightnessDown, Press::Down | Press::Repeat) => {
                return self.step_brightness(-1, now_ms);
            }
            (Button::VolumeUp, Press::Down | Press::Repeat) => return self.step_volume(1, now_ms),
            (Button::VolumeDown, Press::Down | Press::Repeat) => {
                return self.step_volume(-1, now_ms);
            }
            (Button::Sleep, Press::Short) => {
                // Fades out, overlay and all.
                self.display_on = false;
                self.display_changed_ms = Some(now_ms);
                return;
            }
            (
                Button::Sleep
                | Button::BrightnessUp
                | Button::BrightnessDown
                | Button::VolumeUp
                | Button::VolumeDown,
                _,
            ) => {
                return;
            }
            _ => {}
        }
        self.last_input_ms = now_ms;

        // Use up the rest of this press, unless it just ended.
        let mut swallow = || self.swallowed[index] = event.press != Press::Up;

        if self.notifications.front().is_some_and(|n| n.passing) {
            // A passing notification: any press clears it and goes on as usual.
            if event.press == Press::Down {
                self.notifications.pop_front();
            }
        } else if !self.notifications.is_empty() {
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
                let outcome = {
                    let mut system = menu::System {
                        clock: &mut self.clock,
                        now_ms,
                        ntp: &mut self.ntp,
                        action: &mut self.action,
                    };
                    let mut sources =
                        Sources { app: self.apps[self.current].settings(), system: &mut system };
                    self.menu.handle(event, &mut sources)
                };
                if outcome == Outcome::Close {
                    swallow();
                    self.mode = Mode::App;
                }
            }
            Mode::App if self.apps[self.current].captures_input() => {
                self.apps[self.current].handle(
                    event,
                    &Ctx { now_ms, clock: &self.clock, wifi: &self.wifi, server: &self.server },
                );
            }
            Mode::App => match (event.button, event.press) {
                // A: next app, up the list (it slides in from above, everything moves
                // down); B: previous, the other way.
                // A: up the list, the next app comes from above.
                (Button::A, Press::Short) => self.switch_by(1, true, now_ms),
                (Button::B, Press::Short) => self.switch_by(N - 1, false, now_ms),
                (Button::A | Button::B, _) => {}
                (Button::D, Press::Long) => {
                    swallow();
                    self.mode = Mode::Menu;
                    self.menu = Menu::new();
                    self.menu_glow_view = None;
                }
                _ => self.apps[self.current].handle(
                    event,
                    &Ctx { now_ms, clock: &self.clock, wifi: &self.wifi, server: &self.server },
                ),
            },
        }
    }

    fn switch_by(&mut self, step: usize, from_above: bool, now_ms: u64) {
        if N == 1 {
            return;
        }
        self.current = (self.current + step) % N;
        self.switch =
            Some(Switch { started_ms: now_ms, from_above, from: self.last_frame.clone() });
        self.apps[self.current].shown(&Ctx {
            now_ms,
            clock: &self.clock,
            wifi: &self.wifi,
            server: &self.server,
        });
    }

    /// Draw the screen at `now_ms`. `buttons` is for the hold progress bar.
    pub fn render(&mut self, now_ms: u64, buttons: &Buttons, fb: &mut Framebuffer) {
        self.last_render_ms = now_ms;
        self.draw(now_ms, buttons, fb);
        self.crossfade(now_ms, fb);
        let (brightness, volume) = (self.brightness, self.volume);
        let value = |level| match level {
            Level::Brightness => brightness,
            Level::Volume => volume,
        };
        self.overlay.render(now_ms, value, fb);
        // Going to sleep or waking: fade the whole display out or in.
        let fading = self.display_changed_ms.map(|since| now_ms.saturating_sub(since));
        match fading {
            Some(into) if into < SLEEP_FADE_MS => {
                let t = effects::ease((into * 256 / SLEEP_FADE_MS) as u16);
                let level = if self.display_on { t } else { 256 - t };
                *fb = effects::mix_frames(&Framebuffer::new(), fb, level);
            }
            _ => {
                self.display_changed_ms = None;
                if !self.display_on {
                    let Ok(()) = fb.clear(Rgb888::BLACK);
                }
            }
        }
        self.last_frame.clone_from(fb);
    }

    /// If the screen now shows something else than last frame, blend from the old
    /// frame into the new one over [`SCREEN_FADE_MS`]. Not for an alarm going off
    /// (it should be sudden), nor for an app switch (it swipes).
    fn crossfade(&mut self, now_ms: u64, fb: &mut Framebuffer) {
        if self.shown_screen != Some(self.screen) {
            let first = self.shown_screen.is_none();
            self.shown_screen = Some(self.screen);
            self.fade = (!first && !matches!(self.screen, Screen::Ringing | Screen::Switching))
                .then(|| (self.shown.clone(), now_ms));
        }
        if let Some((from, since)) = &self.fade {
            let elapsed = now_ms.saturating_sub(*since);
            if elapsed >= SCREEN_FADE_MS {
                self.fade = None;
            } else {
                let t = effects::ease((elapsed * 256 / SCREEN_FADE_MS) as u16);
                *fb = effects::mix_frames(from, fb, t);
            }
        }
        self.shown.clone_from(fb);
    }

    fn draw(&mut self, now_ms: u64, buttons: &Buttons, fb: &mut Framebuffer) {
        let idle = now_ms.saturating_sub(self.last_input_ms);
        if self.mode == Mode::Menu && idle >= MENU_TIMEOUT_MS {
            self.mode = Mode::App;
        }
        // Back to the home app after a while, but not away from something running.
        if self.apps[self.current].stays_on() {
            self.last_busy_ms = now_ms;
        }
        let quiet = now_ms.saturating_sub(self.last_input_ms.max(self.last_busy_ms));
        if quiet >= IDLE_HOME_MS && self.current != 0 {
            self.current = 0;
            self.switch = None;
            self.mode = Mode::App;
            self.apps[0].shown(&Ctx {
                now_ms,
                clock: &self.clock,
                wifi: &self.wifi,
                server: &self.server,
            });
        }

        let ctx = Ctx { now_ms, clock: &self.clock, wifi: &self.wifi, server: &self.server };
        let mut alerted = false;
        for app in self.apps.iter_mut() {
            if let Some(alert) = app.tick(&ctx) {
                let plays = if alert.repeat { SOUND_REPEATS } else { 1 };
                push_notification(
                    &mut self.notifications,
                    &mut self.notification_count,
                    alert.text,
                    alert.color,
                    alert.sound,
                    plays,
                    alert.passing,
                );
                alerted = true;
            }
        }
        if alerted {
            self.wake(now_ms);
        }

        let Ok(()) = fb.clear(Rgb888::BLACK);
        match self.ringing() {
            Some(r) => {
                self.screen = Screen::Ringing;
                if !self.display_on {
                    // At once, no fade: it has to wake you.
                    self.display_on = true;
                    self.display_changed_ms = None;
                }
                self.ringing_since_ms.get_or_insert(now_ms);
                if now_ms >= self.next_alarm_sound_ms {
                    self.sound = Some(Sound::Alarm);
                    self.next_alarm_sound_ms = now_ms + ALARM_SOUND_EVERY_MS;
                }
                self.apps[r].render(
                    &Ctx { now_ms, clock: &self.clock, wifi: &self.wifi, server: &self.server },
                    fb,
                );
                if self.apps[r].holds_c()
                    && let Some(progress) = buttons.hold_progress(Button::C, now_ms)
                {
                    draw_hold_bar(progress, fb);
                }
                return;
            }
            None => {
                self.ringing_since_ms = None;
                self.next_alarm_sound_ms = 0;
            }
        }

        if let Some(prompt) = &mut self.login_prompt {
            if now_ms.saturating_sub(prompt.since_ms) >= LOGIN_PROMPT_MS {
                self.login_prompt = None; // nobody answered: the server says so
            } else {
                self.screen = Screen::Login(prompt.id);
                let Ok(_) = prompt.marquee.render(now_ms, true, fb);
                if let Some(progress) = buttons.hold_progress(Button::C, now_ms) {
                    draw_hold_bar(progress, fb);
                }
                return;
            }
        }

        if let Some(n) = self.notifications.front_mut() {
            if let Some(sound) = n.sound
                && n.sounds_left > 0
                && now_ms >= n.next_sound_ms
            {
                self.sound = Some(sound);
                n.sounds_left -= 1;
                n.next_sound_ms = now_ms + SOUND_REPEAT_MS;
            }
            let passing = n.passing;
            let Ok(showing) = n.marquee.render(now_ms, !passing, fb);
            if showing {
                self.screen = Screen::Notification(n.number);
                return;
            }
            // A passing notification has scrolled off: done, show what's underneath.
            self.notifications.pop_front();
        }

        match self.mode {
            Mode::Menu => {
                let view = self.menu.view();
                self.screen = Screen::Menu(view);
                let mut system = menu::System {
                    clock: &mut self.clock,
                    now_ms,
                    ntp: &mut self.ntp,
                    action: &mut self.action,
                };
                let mut sources =
                    Sources { app: self.apps[self.current].settings(), system: &mut system };
                self.menu.render(now_ms, &mut sources, fb);
                // A value changing in place fades out; a new line or view starts afresh.
                if self.menu_glow_view != Some(view) {
                    self.menu_glow.reset();
                    self.menu_glow_view = Some(view);
                }
                self.menu_glow.apply(now_ms, fb);
            }
            Mode::App => {
                match &self.switch {
                    Some(s) if now_ms.saturating_sub(s.started_ms) < NAME_MS => {
                        self.screen = Screen::Switching;
                        let offset = swipe_offset(now_ms.saturating_sub(s.started_ms), HEIGHT);
                        // Name from above: everything moves down, and vice versa.
                        let dir = if s.from_above { 1 } else { -1 };
                        fb.blit_y(&s.from, dir * offset);
                        let mut name = Framebuffer::new();
                        let Ok(()) = text::draw_centered(
                            self.apps[self.current].name(),
                            Rgb888::WHITE,
                            0,
                            &mut name,
                        );
                        fb.blit_y(&name, -dir * (HEIGHT as i32 - offset));
                    }
                    _ => {
                        self.screen = Screen::App(self.current);
                        self.switch = None;
                        self.apps[self.current].render(
                            &Ctx {
                                now_ms,
                                clock: &self.clock,
                                wifi: &self.wifi,
                                server: &self.server,
                            },
                            fb,
                        );
                    }
                }
                let app = &self.apps[self.current];
                if !app.captures_input() {
                    let held = buttons.hold_progress(Button::D, now_ms).or(app
                        .holds_c()
                        .then(|| buttons.hold_progress(Button::C, now_ms))
                        .flatten());
                    if let Some(progress) = held {
                        draw_hold_bar(progress, fb);
                    }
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
    // Grows smoothly: its end pixel brightens as the hold goes on.
    effects::draw_bar(HEIGHT - 1, u64::from(progress.min(256)) * WIDTH as u64, Rgb888::WHITE, fb);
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
        // Then the name crossfades into the app.
        screen(&mut m, 100 + NAME_MS);
        assert_eq!(screen(&mut m, 100 + NAME_MS + SCREEN_FADE_MS).pixel(0, 0), Rgb888::GREEN);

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
        m.handle(ev(Button::D, Press::Long), 0);
        m.handle(ev(Button::D, Press::Up), 50);
        short(&mut m, Button::D, 100);
        assert!(!m.in_menu());
        drop(m);
        assert!(x.events.is_empty(), "D up stayed with the menu: {:?}", x.events);
    }

    #[test]
    fn opening_the_menu_keeps_the_rest_of_the_hold() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::D, Press::Down), 0);
        m.handle(ev(Button::D, Press::Long), 700);
        m.handle(ev(Button::D, Press::Repeat), 800);
        m.handle(ev(Button::D, Press::Up), 900);
        assert!(m.in_menu(), "the rest of the hold didn't close it again");
        // The next press works normally again.
        short(&mut m, Button::D, 1000);
        assert!(!m.in_menu());
        drop(m);
        let got: Vec<_> = x.events.iter().map(|e| (e.button, e.press)).collect();
        assert_eq!(got, [(Button::D, Press::Down)], "only the start of the hold reached the app");
    }

    #[test]
    fn a_goes_to_the_next_app_b_to_the_previous() {
        let (mut x, mut y, mut z) =
            (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN), Rec::new("Z", Rgb888::BLUE));
        let mut m = Manager::new([&mut x, &mut y, &mut z], 0);
        for press in [Press::Down, Press::Short, Press::Up] {
            m.handle(ev(Button::A, press), 0);
        }
        assert_eq!(m.current_name(), "Y", "A: next");
        for _ in 0..2 {
            for press in [Press::Down, Press::Short, Press::Up] {
                m.handle(ev(Button::B, press), 0);
            }
        }
        assert_eq!(m.current_name(), "Z", "B twice: previous, wrapping round");
    }

    #[test]
    fn swipe_moves_the_old_screen_out_and_the_name_in() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("YY", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        screen(&mut m, 0); // all red
        short(&mut m, Button::A, 100);

        // A: everything moves down. Part way: red still at the bottom, gone from the
        // top where the name comes in.
        let mid = screen(&mut m, 100 + SLIDE_MS / 4);
        assert_eq!(mid.pixel(0, HEIGHT - 1), Rgb888::RED);
        assert_eq!(mid.pixel(0, 0), Rgb888::BLACK);

        // Done: no red left, just the name.
        let done = screen(&mut m, 100 + SLIDE_MS);
        assert!(done.pixels().iter().flatten().all(|&p| p != Rgb888::RED));
        assert!(done.pixels().iter().flatten().any(|&p| p == Rgb888::WHITE));
    }

    #[test]
    fn b_swipes_the_other_way() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        screen(&mut m, 0);
        short(&mut m, Button::B, 100);
        let mid = screen(&mut m, 100 + SLIDE_MS / 4);
        assert_eq!(mid.pixel(0, HEIGHT - 1), Rgb888::BLACK, "red moved up");
        assert_eq!(mid.pixel(0, 0), Rgb888::RED);
    }

    #[test]
    fn swipe_eases_out() {
        for distance in [WIDTH, HEIGHT] {
            assert_eq!(swipe_offset(0, distance), 0);
            assert_eq!(swipe_offset(SLIDE_MS, distance), distance as i32);
            assert_eq!(swipe_offset(SLIDE_MS * 2, distance), distance as i32);
            let quarter = swipe_offset(SLIDE_MS / 4, distance);
            assert!(quarter > distance as i32 / 4, "fast start: {quarter} of {distance}");
        }
    }

    #[test]
    fn c_and_short_d_go_to_the_app() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        short(&mut m, Button::C, 0);
        short(&mut m, Button::D, 0);
        m.handle(ev(Button::C, Press::Down), 100);
        m.handle(ev(Button::C, Press::Long), 800);
        assert!(!m.in_menu(), "holding C is the app's");
        drop(m);
        let got: Vec<_> = x.events.iter().map(|e| (e.button, e.press)).collect();
        assert!(got.contains(&(Button::C, Press::Short)));
        assert!(got.contains(&(Button::D, Press::Short)));
        assert!(got.contains(&(Button::C, Press::Long)));
    }

    #[test]
    fn hold_d_opens_menu_and_d_closes_it() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::D, Press::Down), 0);
        m.handle(ev(Button::D, Press::Long), 700);
        m.handle(ev(Button::D, Press::Up), 750);
        assert!(m.in_menu());
        short(&mut m, Button::B, 800);
        assert_eq!(m.current_name(), "X", "A/B don't switch apps in the menu");
        short(&mut m, Button::D, 900);
        assert!(!m.in_menu());
        drop(m);
        assert!(!x.events.iter().any(|e| e.press == Press::Long), "long D is the manager's");
    }

    #[test]
    fn menu_times_out() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::D, Press::Long), 0);
        screen(&mut m, MENU_TIMEOUT_MS - 1);
        assert!(m.in_menu());
        screen(&mut m, MENU_TIMEOUT_MS);
        assert!(!m.in_menu());
    }

    #[test]
    fn the_screen_crossfades_to_something_else() {
        use embedded_graphics::pixelcolor::RgbColor;
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        let app = screen(&mut m, 0);
        assert_eq!(app.pixel(0, 0), Rgb888::RED, "the first frame: nothing to fade from");

        // A notification: starts as the app, blends, ends as the notification.
        m.notify("hello", Rgb888::WHITE);
        assert_eq!(screen(&mut m, 1000), app, "the old screen first");
        let half = screen(&mut m, 1000 + SCREEN_FADE_MS / 2).pixel(0, 0);
        assert!(half.r() > 0 && half.r() < 255, "half way: {half:?}");
        let note = screen(&mut m, 1000 + SCREEN_FADE_MS);
        assert_eq!(note.pixel(0, 0), Rgb888::BLACK, "then only the notification");

        // The menu too: open it, and it fades in from the notification's screen.
        short(&mut m, Button::C, 2000); // dismiss
        screen(&mut m, 2000);
        screen(&mut m, 2000 + SCREEN_FADE_MS);
        m.handle(ev(Button::D, Press::Down), 3000);
        m.handle(ev(Button::D, Press::Long), 3000);
        assert_eq!(screen(&mut m, 3000).pixel(0, 0), Rgb888::RED, "the app, as the menu opens");
        assert_ne!(screen(&mut m, 3000 + SCREEN_FADE_MS).pixel(0, 0), Rgb888::RED, "the menu");
    }

    #[test]
    fn values_changing_in_the_menu_glow() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::D, Press::Down), 0);
        m.handle(ev(Button::D, Press::Long), 0);
        m.handle(ev(Button::D, Press::Up), 0);
        short(&mut m, Button::C, 100); // SYSTEM
        for _ in 0..3 {
            short(&mut m, Button::A, 100); // TIME → DATE → UTC → NTP
        }
        // Let every crossfade and glow settle.
        let mut t = 100;
        while t < 1500 {
            screen(&mut m, t);
            t += 16;
        }
        let on = screen(&mut m, 1500);

        short(&mut m, Button::C, 1516); // NTP ON → OFF
        let changed = screen(&mut m, 1516);
        let mut later = Framebuffer::new();
        let mut t = 1516;
        while t < 1516 + 1000 {
            later = screen(&mut m, t);
            t += 16;
        }
        assert_ne!(on, later, "the value changed");
        let lit_in_both = |a: &Framebuffer, b: &Framebuffer| {
            (0..HEIGHT)
                .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                .filter(|&(x, y)| a.pixel(x, y) != Rgb888::BLACK || b.pixel(x, y) != Rgb888::BLACK)
                .count()
        };
        assert!(
            changed.lit_count() > later.lit_count()
                && changed.lit_count() <= lit_in_both(&on, &later),
            "right after: the new value, with the old one still glowing"
        );

        // Another line: no ghosts of this one, once the crossfade is done.
        short(&mut m, Button::A, 3000);
        let mut t = 3000;
        let mut settled = Framebuffer::new();
        while t <= 3000 + SCREEN_FADE_MS + 16 {
            settled = screen(&mut m, t);
            t += 16;
        }
        let mut again = Framebuffer::new();
        while t <= 4500 {
            again = screen(&mut m, t);
            t += 16;
        }
        assert_eq!(settled, again, "nothing left fading after the move");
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
        screen(&mut m, 0); // crossfading back to the app…
        assert_eq!(screen(&mut m, SCREEN_FADE_MS).pixel(0, 0), Rgb888::RED, "…then the app");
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
    fn a_running_countdown_keeps_the_display() {
        use crate::apps::pomodoro::Pomodoro;
        let mut home = Rec::new("X", Rgb888::RED);
        let mut pomodoro = Pomodoro::new();
        let mut m = Manager::new([&mut home, &mut pomodoro], 0);
        short(&mut m, Button::A, 0);
        assert_eq!(m.current_name(), "POMODORO");
        short(&mut m, Button::C, 1000); // start a 25-minute session
        let minute = 60_000;
        for t in (1000..20 * minute).step_by(10_000) {
            screen(&mut m, t);
        }
        assert_eq!(m.current_name(), "POMODORO", "20 minutes, no press: still there");

        short(&mut m, Button::C, 20 * minute); // pause
        screen(&mut m, 27 * minute);
        assert_eq!(m.current_name(), "POMODORO", "paused counts as busy too");

        // Reset (hold C): idle now, and 5 minutes from here it goes home.
        m.handle(ev(Button::C, Press::Down), 28 * minute);
        m.handle(ev(Button::C, Press::Long), 28 * minute + 500);
        m.handle(ev(Button::C, Press::Up), 28 * minute + 600);
        screen(&mut m, 28 * minute + 600);
        screen(&mut m, 28 * minute + 600 + IDLE_HOME_MS - 1);
        assert_eq!(m.current_name(), "POMODORO");
        screen(&mut m, 28 * minute + 600 + IDLE_HOME_MS);
        assert_eq!(m.current_name(), "X", "then home");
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

    /// Captures input while `capturing`; raises an alert at `alert_at`.
    struct Special {
        capturing: bool,
        alert_at: Option<u64>,
        events: Vec<Event>,
    }

    impl App for Special {
        fn name(&self) -> &str {
            "S"
        }
        fn captures_input(&self) -> bool {
            self.capturing
        }
        fn handle(&mut self, event: Event, _: &Ctx) {
            self.events.push(event);
        }
        fn tick(&mut self, ctx: &Ctx) -> Option<Alert> {
            match self.alert_at {
                Some(at) if ctx.now_ms >= at => {
                    self.alert_at = None;
                    Some(Alert {
                        text: "ALERT",
                        color: Rgb888::WHITE,
                        sound: Some(Sound::Chime),
                        repeat: true,
                        passing: false,
                    })
                }
                _ => None,
            }
        }
        fn render(&mut self, _: &Ctx, _: &mut Framebuffer) {}
    }

    #[test]
    fn capturing_app_gets_a_b_and_long_d() {
        let mut s = Special { capturing: true, alert_at: None, events: Vec::new() };
        let mut x = Rec::new("X", Rgb888::RED);
        let mut m = Manager::new([&mut s, &mut x], 0);
        m.handle(ev(Button::B, Press::Short), 0);
        m.handle(ev(Button::D, Press::Long), 0);
        assert_eq!(m.current_name(), "S", "no switch");
        assert!(!m.in_menu(), "no menu");
        drop(m);
        assert_eq!(s.events.len(), 2);
    }

    #[test]
    fn background_app_alerts_with_repeating_sound() {
        let mut x = Rec::new("X", Rgb888::RED);
        let mut s = Special { capturing: false, alert_at: Some(1000), events: Vec::new() };
        let mut m = Manager::new([&mut x, &mut s], 0);
        screen_of(&mut m, 999);
        assert_eq!(m.notification_count(), 0);

        screen_of(&mut m, 1000);
        assert_eq!(m.notification_count(), 1, "alert from the app not showing");
        assert_eq!(m.take_sound(), Some(Sound::Chime));
        assert_eq!(m.take_sound(), None, "taken");

        screen_of(&mut m, 1000 + SOUND_REPEAT_MS - 1);
        assert_eq!(m.take_sound(), None);
        screen_of(&mut m, 1000 + SOUND_REPEAT_MS);
        assert_eq!(m.take_sound(), Some(Sound::Chime), "repeats");

        let mut plays = 2;
        for i in 2..SOUND_REPEATS as u64 + 5 {
            screen_of(&mut m, 1000 + i * SOUND_REPEAT_MS);
            plays += usize::from(m.take_sound().is_some());
        }
        assert_eq!(plays, SOUND_REPEATS as usize, "gives up eventually");

        m.handle(ev(Button::C, Press::Short), 100_000);
        screen_of(&mut m, 200_000);
        assert_eq!(m.take_sound(), None, "dismissed: quiet");
    }

    fn screen_of<const N: usize>(m: &mut Manager<'_, N>, now: u64) -> Framebuffer {
        let mut fb = Framebuffer::new();
        m.render(now, &Buttons::new(), &mut fb);
        fb
    }

    #[test]
    fn menu_end_to_end_with_the_clock() {
        use crate::apps::clock::Clock;
        let mut clock = Clock::new();
        let mut x = Rec::new("X", Rgb888::RED);
        let mut m = Manager::new([&mut clock, &mut x], 0);

        m.handle(ev(Button::D, Press::Down), 0);
        m.handle(ev(Button::D, Press::Long), 700);
        m.handle(ev(Button::D, Press::Up), 800);
        assert!(m.in_menu());

        // SECS is first: flip it off.
        for press in [Press::Down, Press::Short, Press::Up] {
            m.handle(ev(Button::C, press), 1000);
        }
        // A, A → SYSTEM; C opens it; C edits TIME; A → 01 h; C, C saves.
        let presses = [Button::A, Button::A, Button::C, Button::C, Button::A, Button::C, Button::C];
        for button in presses {
            for press in [Press::Down, Press::Short, Press::Up] {
                m.handle(ev(button, press), 2000);
            }
        }
        // D, D: back to main, then close.
        for _ in 0..2 {
            for press in [Press::Down, Press::Short, Press::Up] {
                m.handle(ev(Button::D, press), 3000);
            }
        }
        assert!(!m.in_menu());
        let t = m.clock().local(2000).expect("time set from the menu");
        assert_eq!((t.hour, t.minute), (1, 0));
        drop(m);
        assert_eq!(clock.get(0), crate::settings::Value::Toggle(false), "seconds turned off");
    }

    fn two_apps<'a>(x: &'a mut Rec, y: &'a mut Rec) -> Manager<'a, 2> {
        Manager::new([x, y], 0)
    }

    /// A manager with [X, alarm], X current, the alarm on for 07:00 weekdays and
    /// the clock at Monday 07:00 at `now_ms` = 0.
    fn alarm_setup<'a>(x: &'a mut Rec, alarm: &'a mut crate::apps::alarm::Alarm) -> Manager<'a, 2> {
        use crate::time::DateTime;
        alarm.set(0, crate::settings::Value::Toggle(true));
        let mut m = Manager::new([x, alarm], 0);
        let monday_7 =
            DateTime { year: 2026, month: 11, day: 23, hour: 7, minute: 0, second: 0, weekday: 0 };
        m.clock_mut().set_local(0, &monday_7);
        m
    }

    #[test]
    fn ringing_takes_over_screen_input_and_notifications() {
        let mut x = Rec::new("X", Rgb888::RED);
        let mut alarm = crate::apps::alarm::Alarm::new();
        let mut m = alarm_setup(&mut x, &mut alarm);
        m.notify("n", Rgb888::WHITE);
        short(&mut m, Button::Sleep, 0); // display off
        assert!(!m.display_on());

        let fb = screen(&mut m, 100);
        assert!(m.display_on(), "woken");
        assert!(
            fb.pixels().iter().flatten().any(|&p| p == Rgb888::new(255, 255, 255)),
            "alarm time shown"
        );
        assert_eq!(m.take_sound(), Some(Sound::Alarm));
        assert_eq!(m.current_name(), "X", "current app unchanged underneath");

        // B snoozes instead of switching apps, and its release doesn't reach X.
        short(&mut m, Button::B, 200);
        assert_eq!(m.current_name(), "ALARM", "snooze shows the alarm app");
        assert_eq!(m.notification_count(), 1, "notification still waiting");
        screen(&mut m, 300);
        assert_eq!(m.take_sound(), None, "quiet while snoozed");
        drop(m);
        assert!(x.events.is_empty(), "nothing leaked to X: {:?}", x.events);
    }

    #[test]
    fn alarm_sound_repeats_and_volume_ramps_from_a_floor() {
        let mut x = Rec::new("X", Rgb888::RED);
        let mut alarm = crate::apps::alarm::Alarm::new();
        let mut m = alarm_setup(&mut x, &mut alarm);
        for _ in 0..levels::STEPS {
            m.handle(ev(Button::VolumeDown, Press::Repeat), 0);
        }
        assert_eq!(m.volume(), 0.0);

        screen(&mut m, 0);
        assert_eq!(m.take_sound(), Some(Sound::Alarm));
        assert_eq!(m.volume(), ALARM_MIN_VOLUME, "muted, but the alarm is audible");
        screen(&mut m, ALARM_SOUND_EVERY_MS - 1);
        assert_eq!(m.take_sound(), None);
        screen(&mut m, ALARM_SOUND_EVERY_MS);
        assert_eq!(m.take_sound(), Some(Sound::Alarm));
        screen(&mut m, ALARM_RAMP_MS);
        assert_eq!(m.volume(), 1.0, "full after the ramp");

        // VOL± still work while ringing (and don't snooze).
        m.handle(ev(Button::VolumeUp, Press::Down), ALARM_RAMP_MS);
        screen(&mut m, ALARM_RAMP_MS + 10);
        assert_eq!(m.take_sound(), Some(Sound::Pop));

        // Holding C dismisses; volume back to the setting.
        m.handle(ev(Button::C, Press::Down), ALARM_RAMP_MS + 100);
        m.handle(ev(Button::C, Press::Long), ALARM_RAMP_MS + 600);
        m.handle(ev(Button::C, Press::Up), ALARM_RAMP_MS + 700);
        screen(&mut m, ALARM_RAMP_MS + 800);
        assert_eq!(m.volume(), 1.0 / f32::from(levels::STEPS));
        assert_eq!(m.current_name(), "ALARM");
    }

    #[test]
    fn entries_list_apps_then_system_and_set_by_name() {
        use crate::apps::alarm::Alarm;
        let mut alarm = Alarm::new();
        let mut x = Rec::new("X", Rgb888::RED);
        let mut m = Manager::new([&mut x, &mut alarm], 0);

        let mut names = Vec::new();
        let mut n = 0;
        while let Some(e) = m.entry(n) {
            names.push(format!("{} {}", e.app, e.setting.label));
            n += 1;
        }
        assert_eq!(
            names,
            [
                "ALARM ACTIVE",
                "ALARM TIME",
                "ALARM DAYS",
                "ALARM SNOOZE",
                "SYSTEM UTC",
                "SYSTEM BRIGHT",
                "SYSTEM VOLUME",
                "SYSTEM NTP"
            ]
        );

        assert_eq!(m.set_entry("alarm", "time", Value::Time { hour: 6, minute: 45 }), Ok(()));
        assert_eq!(m.entry(1).unwrap().value, Value::Time { hour: 6, minute: 45 });
        assert_eq!(m.set_entry("alarm", "time", Value::Toggle(true)), Err(SetError::Invalid));
        assert_eq!(
            m.set_entry("alarm", "snooze", Value::Number(99)),
            Err(SetError::Invalid),
            "out of range"
        );
        assert_eq!(m.set_entry("alarm", "nope", Value::Toggle(true)), Err(SetError::Unknown));
        assert_eq!(
            m.set_entry("x", "anything", Value::Toggle(true)),
            Err(SetError::Unknown),
            "app without settings"
        );
        assert_eq!(m.set_entry("system", "volume", Value::Number(3)), Ok(()));
        assert_eq!(m.volume(), 3.0 / f32::from(levels::STEPS));
        assert_eq!(m.set_entry("system", "utc", Value::Number(330)), Ok(()));
        assert_eq!(m.clock().utc_offset_min(0), 330);
        assert!(m.ntp_enabled());
        assert_eq!(m.set_entry("system", "ntp", Value::Toggle(false)), Ok(()));
        assert!(!m.ntp_enabled());
        assert!(
            m.snapshot().contains(&(persist::key("SYS", "NTP"), Value::Toggle(false))),
            "saved"
        );
    }

    #[test]
    fn login_question_accept_with_hold_c() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        short(&mut m, Button::Sleep, 0); // display off: the question wakes it
        m.ask_login(7, "laptop", 100);
        assert!(m.display_on());
        assert_eq!(m.take_sound(), Some(Sound::Chime));
        assert_ne!(screen(&mut m, 2000).pixel(0, 0), Rgb888::RED, "the question covers the app");

        short(&mut m, Button::B, 3000); // ignored: no app switch
        short(&mut m, Button::C, 3100); // a tap isn't an answer
        assert_eq!(m.current_name(), "X");
        assert!(m.asking_login());

        m.handle(ev(Button::C, Press::Down), 4000);
        m.handle(ev(Button::C, Press::Long), 4500);
        m.handle(ev(Button::C, Press::Up), 4600);
        assert_eq!(m.take_login_answer(), Some((7, true)));
        assert!(!m.asking_login());
        drop(m);
        assert!(x.events.is_empty(), "nothing reached the app: {:?}", x.events);
    }

    #[test]
    fn login_question_decline_or_ignore() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.ask_login(1, "laptop", 0);
        short(&mut m, Button::D, 100);
        assert_eq!(m.take_login_answer(), Some((1, false)));

        m.ask_login(2, "laptop", 1000);
        screen(&mut m, 1000 + LOGIN_PROMPT_MS - 1);
        assert!(m.asking_login());
        screen(&mut m, 1000 + LOGIN_PROMPT_MS);
        assert!(!m.asking_login(), "gone after 2 minutes");
        assert_eq!(m.take_login_answer(), None, "no answer: the server says so");
    }

    #[test]
    fn logout_all_from_the_menu() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = Manager::new([&mut x, &mut y], 0);
        m.handle(ev(Button::D, Press::Long), 0); // menu: X has no settings, so SYSTEM first
        m.handle(ev(Button::D, Press::Up), 10);
        short(&mut m, Button::C, 100); // open SYSTEM
        for _ in 0..4 {
            short(&mut m, Button::A, 200); // TIME → DATE → UTC → NTP → LOGOUT
        }
        assert_eq!(m.take_action(), None);
        short(&mut m, Button::C, 300);
        assert_eq!(m.take_action(), Some(SystemAction::LogoutAll));
    }

    #[test]
    fn brightness_steps_and_never_goes_dark() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = two_apps(&mut x, &mut y);
        let step = 1.0 / f32::from(levels::STEPS);
        assert_eq!(m.brightness(), 0.5);
        m.handle(ev(Button::BrightnessUp, Press::Down), 0);
        assert_eq!(m.brightness(), 0.5 + step);
        for _ in 0..levels::STEPS {
            m.handle(ev(Button::BrightnessDown, Press::Repeat), 0);
        }
        assert_eq!(m.brightness(), f32::from(levels::MIN_BRIGHTNESS) * step, "dimmest, not off");
        m.handle(ev(Button::BrightnessDown, Press::Up), 0);
        assert_eq!(m.current_name(), "X");
    }

    #[test]
    fn level_overlay_covers_everything_then_goes() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = two_apps(&mut x, &mut y);
        m.notify("n", Rgb888::WHITE);
        m.handle(ev(Button::VolumeUp, Press::Down), 1000);
        // Column 40 is in the bar; the scrolling "n" only gets there after 3 s.
        let bar = |m: &mut Manager<'_, 2>, now| {
            use embedded_graphics::pixelcolor::RgbColor;
            let c = screen(m, now).pixel(40, 5);
            c.r().max(c.g()).max(c.b())
        };
        let full = {
            let mut fb = Framebuffer::new();
            levels::draw_overlay(Level::Volume, m.volume, &mut fb);
            let c = fb.pixel(40, 5);
            use embedded_graphics::pixelcolor::RgbColor;
            c.r().max(c.g()).max(c.b())
        };
        assert_eq!(bar(&mut m, 1000), 0, "fades in: nothing yet…");
        let rising = bar(&mut m, 1000 + SCREEN_FADE_MS / 2);
        assert!(rising > 0 && rising < full, "…part way: {rising}");
        assert_eq!(
            bar(&mut m, 1000 + SCREEN_FADE_MS),
            full,
            "…then the bar, over the notification"
        );
        assert_eq!(m.notification_count(), 1, "notification still there underneath");

        // Pressing again keeps it up, without fading in again.
        m.handle(ev(Button::VolumeDown, Press::Down), 1500);
        assert!(bar(&mut m, 1500) > 0, "still up");

        let until = 1500 + levels::OVERLAY_MS;
        let falling = bar(&mut m, until - SCREEN_FADE_MS / 2);
        assert!(falling > 0 && falling < full, "fades out: {falling}");
        assert_eq!(bar(&mut m, until), 0, "overlay gone, notification back");
    }

    #[test]
    fn volume_pops_but_not_too_often_and_not_at_zero() {
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = two_apps(&mut x, &mut y);
        m.handle(ev(Button::VolumeUp, Press::Down), 0);
        assert_eq!(m.take_sound(), Some(Sound::Pop));
        m.handle(ev(Button::VolumeUp, Press::Repeat), 100);
        assert_eq!(m.take_sound(), None, "too soon");
        m.handle(ev(Button::VolumeUp, Press::Repeat), 200);
        assert_eq!(m.take_sound(), Some(Sound::Pop));
        assert_eq!(m.volume(), 0.5 + 3.0 / f32::from(levels::STEPS));

        for i in 0..u64::from(levels::STEPS) {
            m.handle(ev(Button::VolumeDown, Press::Repeat), 1000 + i * 1000);
            if m.volume() == 0.0 {
                assert_eq!(m.take_sound(), None, "silent at zero");
                break;
            }
            m.take_sound();
        }
        assert_eq!(m.volume(), 0.0);
    }

    #[test]
    fn sleep_fades_out_and_the_waking_press_does_nothing_else() {
        use embedded_graphics::pixelcolor::RgbColor;
        let (mut x, mut y) = (Rec::new("X", Rgb888::RED), Rec::new("Y", Rgb888::GREEN));
        let mut m = two_apps(&mut x, &mut y);
        short(&mut m, Button::Sleep, 0);
        assert!(!m.display_on());
        assert_eq!(screen(&mut m, 0).pixel(0, 0), Rgb888::RED, "fades out from the app…");
        let dimming = screen(&mut m, SLEEP_FADE_MS / 2).pixel(0, 0).r();
        assert!(dimming > 0 && dimming < 255, "…through dimmer: {dimming}…");
        assert_eq!(screen(&mut m, SLEEP_FADE_MS).lit_count(), 0, "…to dark");

        short(&mut m, Button::B, 1000);
        assert!(m.display_on());
        assert_eq!(m.current_name(), "X", "B only woke the display");
        assert_eq!(screen(&mut m, 1000).lit_count(), 0, "fades in from dark…");
        let brightening = screen(&mut m, 1000 + SLEEP_FADE_MS / 2).pixel(0, 0).r();
        assert!(brightening > 0 && brightening < 255, "…through dimmer: {brightening}…");
        assert_eq!(screen(&mut m, 1000 + SLEEP_FADE_MS).pixel(0, 0), Rgb888::RED, "…to the app");

        short(&mut m, Button::Sleep, 2000);
        short(&mut m, Button::Sleep, 3000);
        assert!(m.display_on(), "SLEEP wakes too, without going straight back to sleep");
    }

    #[test]
    fn alert_wakes_the_display() {
        let mut x = Rec::new("X", Rgb888::RED);
        let mut s = Special { capturing: false, alert_at: Some(1000), events: Vec::new() };
        let mut m = Manager::new([&mut x, &mut s], 0);
        short(&mut m, Button::Sleep, 0);
        screen_of(&mut m, 500);
        assert!(!m.display_on());
        let fb = screen_of(&mut m, 1000);
        assert!(m.display_on());
        assert_eq!(m.notification_count(), 1);
        assert!(fb.lit_count() > 0 || m.take_sound().is_some());
    }
}

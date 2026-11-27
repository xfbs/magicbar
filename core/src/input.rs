//! Turns raw button states into events: press, short press, long press, repeat.
//!
//! Call [`Buttons::poll`] every frame with the time and which buttons are held.
//! Each button goes through the same steps:
//!
//! ```text
//! held ─20 ms─► Down ─┬─ released before 700 ms ─► Short, Up
//!                     └─ held 700 ms ─► Long ─► Repeat every 100 ms ─► … ─► Up
//! ```
//!
//! - **Short** and **Long** are exclusive: a press is one or the other, never both
//! - **Down** fires at once, for things that should react immediately (editing values)
//! - **Repeat** is for holding to change a value quickly
//! - Changes shorter than 20 ms are contact bounce and are ignored

/// Debounce time: a change must last this long to count.
pub const DEBOUNCE_MS: u64 = 20;
/// How long a button must be held for a long press.
pub const LONG_MS: u64 = 500;
/// Time between repeats once a long press has fired.
pub const REPEAT_MS: u64 = 50;

/// The buttons on the Galactic Unicorn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    /// Previous / left / minus.
    A,
    /// Next / right / plus.
    B,
    /// OK / do it. Hold for the menu.
    C,
    /// Back / cancel.
    D,
    /// Display on and off.
    Sleep,
    /// Volume up.
    VolumeUp,
    /// Volume down.
    VolumeDown,
    /// Brightness up.
    BrightnessUp,
    /// Brightness down.
    BrightnessDown,
}

impl Button {
    /// Every button.
    pub const ALL: [Button; 9] = [
        Button::A,
        Button::B,
        Button::C,
        Button::D,
        Button::Sleep,
        Button::VolumeUp,
        Button::VolumeDown,
        Button::BrightnessUp,
        Button::BrightnessDown,
    ];
}

/// What happened to a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Pressed (debounced). Always comes first.
    Down,
    /// Released before a long press. Exclusive with `Long`.
    Short,
    /// Held for [`LONG_MS`]. Fires once per press.
    Long,
    /// Still held after a long press, every [`REPEAT_MS`].
    Repeat,
    /// Released. Always comes last.
    Up,
}

/// One button event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Which button.
    pub button: Button,
    /// What happened.
    pub press: Press,
}

#[derive(Clone, Copy, Debug, Default)]
struct State {
    /// Debounced state.
    held: bool,
    /// Last raw reading and when it started.
    raw: bool,
    raw_since: u64,
    /// When the debounced press began.
    down_since: u64,
    long_fired: bool,
    next_repeat: u64,
}

/// Debounce and press detection for all buttons.
#[derive(Debug, Default)]
pub struct Buttons {
    states: [State; Button::ALL.len()],
}

impl Buttons {
    /// All buttons released.
    pub fn new() -> Self {
        Self::default()
    }

    /// Read every button and report what happened since the last call.
    ///
    /// `is_held` gives the raw state of a button; `emit` receives the events in order.
    /// Call often (every frame): timing is only as precise as the polling.
    pub fn poll(
        &mut self,
        now_ms: u64,
        is_held: impl Fn(Button) -> bool,
        mut emit: impl FnMut(Event),
    ) {
        for button in Button::ALL {
            let s = &mut self.states[button as usize];
            let mut send = |press| emit(Event { button, press });

            let raw = is_held(button);
            if raw != s.raw {
                s.raw = raw;
                s.raw_since = now_ms;
            }

            if s.raw != s.held && now_ms.saturating_sub(s.raw_since) >= DEBOUNCE_MS {
                s.held = s.raw;
                if s.held {
                    s.down_since = now_ms;
                    s.long_fired = false;
                    send(Press::Down);
                } else {
                    if !s.long_fired {
                        send(Press::Short);
                    }
                    send(Press::Up);
                }
            }

            if s.held {
                let held_for = now_ms.saturating_sub(s.down_since);
                if !s.long_fired && held_for >= LONG_MS {
                    s.long_fired = true;
                    s.next_repeat = now_ms + REPEAT_MS;
                    send(Press::Long);
                } else if s.long_fired && now_ms >= s.next_repeat {
                    s.next_repeat += REPEAT_MS;
                    send(Press::Repeat);
                }
            }
        }
    }

    /// Whether `button` is held (debounced).
    pub fn is_held(&self, button: Button) -> bool {
        self.states[button as usize].held
    }

    /// How far a press of `button` is towards a long press, `0..256`, or `None` if it
    /// is not held or the long press already fired. For drawing a "hold" progress bar.
    pub fn hold_progress(&self, button: Button, now_ms: u64) -> Option<u32> {
        let s = &self.states[button as usize];
        if !s.held || s.long_fired {
            return None;
        }
        let held_for = now_ms.saturating_sub(s.down_since).min(LONG_MS);
        Some((held_for * 256 / LONG_MS) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds a held/released timeline for button C into `Buttons`, polling every 10 ms.
    /// `held` says whether C is held at a given time.
    fn run(until_ms: u64, held: impl Fn(u64) -> bool) -> Vec<(u64, Press)> {
        let mut buttons = Buttons::new();
        let mut events = Vec::new();
        for now in (0..=until_ms).step_by(10) {
            buttons.poll(
                now,
                |b| b == Button::C && held(now),
                |e| {
                    assert_eq!(e.button, Button::C);
                    events.push((now, e.press));
                },
            );
        }
        events
    }

    fn presses(events: &[(u64, Press)]) -> Vec<Press> {
        events.iter().map(|&(_, p)| p).collect()
    }

    #[test]
    fn short_press() {
        let events = run(500, |t| (100..300).contains(&t));
        assert_eq!(presses(&events), [Press::Down, Press::Short, Press::Up]);
        assert_eq!(events[0].0, 120, "down after debounce");
    }

    #[test]
    fn long_press_has_no_short() {
        // Held well past the long-press time; repeats depend on timing, so skip them.
        let events = run(LONG_MS + 1000, |t| (100..LONG_MS + 400).contains(&t));
        let without_repeats: Vec<Press> =
            presses(&events).into_iter().filter(|&p| p != Press::Repeat).collect();
        assert_eq!(without_repeats, [Press::Down, Press::Long, Press::Up]);
        assert_eq!(events[1].0, 120 + LONG_MS);
    }

    #[test]
    fn repeats_while_held() {
        let events = run(2000, |t| t >= 100);
        let repeats: Vec<u64> =
            events.iter().filter(|e| e.1 == Press::Repeat).map(|e| e.0).collect();
        let first = 120 + LONG_MS + REPEAT_MS;
        assert_eq!(repeats[0], first);
        assert!(repeats.windows(2).all(|w| w[1] - w[0] == REPEAT_MS));
        assert_eq!(repeats.len() as u64, (2000 - first) / REPEAT_MS + 1);
    }

    #[test]
    fn bounce_is_ignored() {
        // 10 ms blips, shorter than the debounce time.
        let events = run(500, |t| t == 100 || t == 200 || t == 300);
        assert!(events.is_empty());
    }

    #[test]
    fn bounce_on_release_does_not_split_the_press() {
        // Held 100..400, with a 10 ms dropout at 250.
        let events = run(600, |t| (100..400).contains(&t) && t != 250);
        assert_eq!(presses(&events), [Press::Down, Press::Short, Press::Up]);
    }

    #[test]
    fn hold_progress_fills_then_stops() {
        let mut b = Buttons::new();
        let held = |btn| btn == Button::C;
        assert_eq!(b.hold_progress(Button::C, 0), None);
        for now in (0..=400).step_by(10) {
            b.poll(now, held, |_| {});
        }
        let half = b.hold_progress(Button::C, 20 + LONG_MS / 2).unwrap();
        assert!((120..=136).contains(&half), "about half: {half}");
        for now in (400..=1000).step_by(10) {
            b.poll(now, held, |_| {});
        }
        assert_eq!(b.hold_progress(Button::C, 1000), None, "long press fired");
        assert!(b.is_held(Button::C));
    }

    #[test]
    fn buttons_are_independent() {
        let mut b = Buttons::new();
        let mut events = Vec::new();
        for now in (0..=300).step_by(10) {
            let held = |btn| match btn {
                Button::A => (0..100).contains(&now),
                Button::D => (50..200).contains(&now),
                _ => false,
            };
            b.poll(now, held, |e| events.push(e));
        }
        let of = |btn| {
            events.iter().filter(|e: &&Event| e.button == btn).map(|e| e.press).collect::<Vec<_>>()
        };
        assert_eq!(of(Button::A), [Press::Down, Press::Short, Press::Up]);
        assert_eq!(of(Button::D), [Press::Down, Press::Short, Press::Up]);
        assert!(of(Button::B).is_empty());
    }
}

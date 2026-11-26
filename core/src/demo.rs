//! Built-in demo, so the board and the simulator behave the same before the app
//! manager exists.
//!
//! - A / B: previous / next demo scene
//! - C: short press scrolls a message; hold for a long press (with a progress bar)

use embedded_graphics::pixelcolor::{Rgb888, RgbColor};
use embedded_graphics::prelude::DrawTarget;

use crate::input::{Button, Buttons, Event, Press};
use crate::scene::{Anim, Scene, Slot, draw_hold_bar};

/// The demo: a scene that buttons can change.
pub struct Demo {
    index: usize,
    scene: Scene,
}

impl Default for Demo {
    fn default() -> Self {
        Self::new()
    }
}

impl Demo {
    /// Start at the first demo scene.
    pub fn new() -> Self {
        Self { index: 0, scene: scene(0) }
    }

    /// Which demo scene is showing.
    pub fn index(&self) -> usize {
        self.index
    }

    /// React to a button event.
    pub fn handle(&mut self, event: Event) {
        match (event.button, event.press) {
            (Button::A, Press::Short) => self.go_to(self.index + COUNT - 1),
            (Button::B, Press::Short) => self.go_to(self.index + 1),
            (Button::C, Press::Short) => self.scene.show_message("short press", Rgb888::new(255, 255, 0)),
            (Button::C, Press::Long) => self.scene.show_message("long press", Rgb888::new(0, 255, 255)),
            _ => {}
        }
    }

    fn go_to(&mut self, index: usize) {
        self.index = index % COUNT;
        self.scene = scene(self.index);
    }

    /// Draw the demo at `now_ms`, with a progress bar while C is held.
    pub fn render<D>(&mut self, now_ms: u64, buttons: &Buttons, target: &mut D) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb888>,
    {
        self.scene.render(now_ms, target)?;
        if let Some(progress) = buttons.hold_progress(Button::C, now_ms) {
            draw_hold_bar(progress, target)?;
        }
        Ok(())
    }
}

/// Passing.
pub const GREEN: Rgb888 = Rgb888::new(0, 200, 40);
/// Running.
pub const AMBER: Rgb888 = Rgb888::new(255, 140, 0);
/// Failed.
pub const RED: Rgb888 = Rgb888::new(255, 0, 0);
/// Queued.
pub const BLUE: Rgb888 = Rgb888::new(0, 80, 255);

/// How many demos there are.
pub const COUNT: usize = 4;

/// Demo `index` (wraps around).
pub fn scene(index: usize) -> Scene {
    let mut scene = Scene::new();
    match index % COUNT {
        // A few pipelines, one running, one failed.
        0 => scene.set_slots(&[
            Slot::new(GREEN, Anim::Solid),
            Slot::new(GREEN, Anim::Solid),
            Slot::new(AMBER, Anim::Pulse),
            Slot::new(RED, Anim::Blink),
            Slot::new(BLUE, Anim::Solid),
        ]),
        // The same, interrupted by a message.
        1 => {
            scene = self::scene(0);
            scene.show_message("hello from magicbar", Rgb888::WHITE);
        }
        // Many slots.
        2 => {
            let colors = [GREEN, GREEN, AMBER, GREEN, RED, GREEN, BLUE, GREEN, GREEN, AMBER];
            let slots: heapless::Vec<Slot, 10> = colors
                .iter()
                .map(|&c| Slot::new(c, if c == AMBER { Anim::Pulse } else { Anim::Solid }))
                .collect();
            scene.set_slots(&slots);
        }
        // Everything is fine.
        _ => scene.set_slots(&[Slot::new(GREEN, Anim::Pulse)]),
    }
    scene
}

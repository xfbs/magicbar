//! Status: coloured slots, one per thing being watched (pipelines, deploys, …).
//!
//! Shows built-in demo data until the server can send real slots. C cycles through
//! the demo sets.

use crate::app::{App, Ctx};
use crate::input::{Button, Event, Press};
use crate::scene::{Anim, Scene, Slot};
use crate::{Framebuffer, Rgb888};

/// Passing.
pub const GREEN: Rgb888 = Rgb888::new(0, 200, 40);
/// Running.
pub const AMBER: Rgb888 = Rgb888::new(255, 140, 0);
/// Failed.
pub const RED: Rgb888 = Rgb888::new(255, 0, 0);
/// Queued.
pub const BLUE: Rgb888 = Rgb888::new(0, 80, 255);

const DEMOS: usize = 3;

/// The status app.
pub struct Status {
    demo: usize,
    scene: Scene,
}

impl Default for Status {
    fn default() -> Self {
        Self::new()
    }
}

impl Status {
    /// Start with the first demo set.
    pub fn new() -> Self {
        Self {
            demo: 0,
            scene: demo(0),
        }
    }
}

impl App for Status {
    fn name(&self) -> &str {
        "STATUS"
    }

    fn handle(&mut self, event: Event, _ctx: &Ctx) {
        if event == (Event { button: Button::C, press: Press::Short }) {
            self.demo = (self.demo + 1) % DEMOS;
            self.scene = demo(self.demo);
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        let Ok(()) = self.scene.render(ctx.now_ms, fb);
    }
}

/// Demo set `index`.
fn demo(index: usize) -> Scene {
    let mut scene = Scene::new();
    match index {
        // A few pipelines, one running, one failed.
        0 => scene.set_slots(&[
            Slot::new(GREEN, Anim::Solid),
            Slot::new(GREEN, Anim::Solid),
            Slot::new(AMBER, Anim::Pulse),
            Slot::new(RED, Anim::Blink),
            Slot::new(BLUE, Anim::Solid),
        ]),
        // Many slots.
        1 => {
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

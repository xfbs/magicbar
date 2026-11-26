//! Built-in demo scenes, so the board and the simulator show the same thing before
//! anything is connected.

use embedded_graphics::pixelcolor::{Rgb888, RgbColor};

use crate::{Anim, Scene, Slot};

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

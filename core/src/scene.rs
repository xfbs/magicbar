//! A row of coloured [`Slot`]s (one per thing being watched), with animations.
//!
//! Time is passed in as milliseconds since boot; the scene keeps no clock of its own.

use crate::{HEIGHT, Rgb888, WIDTH};
use embedded_graphics::{prelude::*, primitives::Rectangle};

/// Most slots a scene holds.
pub const MAX_SLOTS: usize = 16;
/// Empty columns between slots.
const SLOT_GAP: usize = 1;

/// How a slot animates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anim {
    /// Steady colour.
    Solid,
    /// Fades between dim and full, every 2 s.
    Pulse,
    /// Alternates between full and dim, every second.
    Blink,
}

/// One block of colour, e.g. one pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// Colour at full intensity.
    pub color: Rgb888,
    /// Animation applied to the colour.
    pub anim: Anim,
}

impl Slot {
    /// A slot with the given colour and animation.
    pub const fn new(color: Rgb888, anim: Anim) -> Self {
        Self { color, anim }
    }

    /// The colour to draw at `now_ms`.
    fn color_at(&self, now_ms: u64) -> Rgb888 {
        let level = match self.anim {
            Anim::Solid => 256,
            Anim::Pulse => {
                // Triangle wave, 25 % to 100 %.
                let phase = (now_ms % 2000) as u32;
                let tri = if phase < 1000 { phase } else { 2000 - phase };
                64 + tri * 192 / 1000
            }
            Anim::Blink => {
                if now_ms % 1000 < 500 {
                    256
                } else {
                    32
                }
            }
        };
        scale(self.color, level)
    }
}

/// Slots side by side, sharing the display width.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    slots: heapless::Vec<Slot, MAX_SLOTS>,
}

impl Scene {
    /// An empty, dark scene.
    pub const fn new() -> Self {
        Self {
            slots: heapless::Vec::new(),
        }
    }

    /// The slots, left to right.
    pub fn slots(&self) -> &[Slot] {
        &self.slots
    }

    /// Replace all slots. Slots past [`MAX_SLOTS`] are dropped.
    pub fn set_slots(&mut self, slots: &[Slot]) {
        self.slots.clear();
        for slot in slots.iter().take(MAX_SLOTS) {
            let _ = self.slots.push(*slot);
        }
    }

    /// Draw the scene as it looks at `now_ms`. Clears the target first.
    pub fn render<D>(&mut self, now_ms: u64, target: &mut D) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb888>,
    {
        target.clear(Rgb888::BLACK)?;

        let n = self.slots.len();
        for (i, slot) in self.slots.iter().enumerate() {
            let (x, width) = slot_span(i, n);
            let area = Rectangle::new(Point::new(x as i32, 0), Size::new(width as u32, HEIGHT as u32));
            target.fill_solid(&area, slot.color_at(now_ms))?;
        }
        Ok(())
    }
}

/// Left edge and width of slot `i` of `n`, sharing the width evenly with gaps between.
fn slot_span(i: usize, n: usize) -> (usize, usize) {
    let start = i * WIDTH / n;
    let end = (i + 1) * WIDTH / n;
    let gap = if i + 1 < n { SLOT_GAP } else { 0 };
    (start, (end - start).saturating_sub(gap).max(1))
}

/// Multiply a colour by `level / 256`.
fn scale(c: Rgb888, level: u32) -> Rgb888 {
    let s = |v: u8| ((v as u32 * level) >> 8) as u8;
    Rgb888::new(s(c.r()), s(c.g()), s(c.b()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Framebuffer;

    const GREEN: Rgb888 = Rgb888::GREEN;
    const RED: Rgb888 = Rgb888::RED;

    fn rendered(scene: &mut Scene, now_ms: u64) -> Framebuffer {
        let mut fb = Framebuffer::new();
        scene.render(now_ms, &mut fb).unwrap();
        fb
    }

    #[test]
    fn empty_scene_is_dark() {
        let fb = rendered(&mut Scene::new(), 0);
        assert!(fb.pixels().iter().flatten().all(|&p| p == Rgb888::BLACK));
    }

    #[test]
    fn one_slot_fills_the_display() {
        let mut scene = Scene::new();
        scene.set_slots(&[Slot::new(GREEN, Anim::Solid)]);
        let fb = rendered(&mut scene, 0);
        assert!(fb.pixels().iter().flatten().all(|&p| p == GREEN));
    }

    #[test]
    fn slots_cover_the_width_with_gaps() {
        for n in 1..=MAX_SLOTS {
            let spans: Vec<_> = (0..n).map(|i| slot_span(i, n)).collect();
            assert_eq!(spans[0].0, 0, "n={n}");
            let (x, w) = spans[n - 1];
            assert_eq!(x + w, WIDTH, "n={n}: last slot reaches the right edge");
            for pair in spans.windows(2) {
                let ((x0, w0), (x1, _)) = (pair[0], pair[1]);
                assert_eq!(x0 + w0 + SLOT_GAP, x1, "n={n}: one-column gap");
            }
        }
    }

    #[test]
    fn two_slots_draw_their_colours() {
        let mut scene = Scene::new();
        scene.set_slots(&[Slot::new(GREEN, Anim::Solid), Slot::new(RED, Anim::Solid)]);
        let fb = rendered(&mut scene, 0);
        assert_eq!(fb.pixel(0, 5), GREEN);
        assert_eq!(fb.pixel(25, 5), Rgb888::BLACK, "gap");
        assert_eq!(fb.pixel(52, 5), RED);
    }

    #[test]
    fn too_many_slots_are_dropped() {
        let mut scene = Scene::new();
        scene.set_slots(&[Slot::new(GREEN, Anim::Solid); MAX_SLOTS + 5]);
        assert_eq!(scene.slots().len(), MAX_SLOTS);
    }

    #[test]
    fn pulse_and_blink_change_over_time() {
        let pulse = Slot::new(GREEN, Anim::Pulse);
        assert_ne!(pulse.color_at(0), pulse.color_at(1000));
        assert_eq!(pulse.color_at(1000), GREEN);
        let blink = Slot::new(RED, Anim::Blink);
        assert_eq!(blink.color_at(0), RED);
        assert_ne!(blink.color_at(600), RED);
    }
}

//! What magicbar shows, and how it is drawn onto the 53×11 matrix.
//!
//! A [`Scene`] is a row of coloured [`Slot`]s (one per thing being watched),
//! optionally interrupted by a scrolling [`Scene::show_message`]. It draws onto any
//! `embedded-graphics` target, so the same code runs on the board and in the simulator.
//!
//! Time is passed in as milliseconds since boot; the scene keeps no clock of its own.

use crate::{HEIGHT, Rgb888, WIDTH};
use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    prelude::*,
    primitives::Rectangle,
    text::{Baseline, Text},
};

/// Most slots a scene holds.
pub const MAX_SLOTS: usize = 16;
/// Longest message, in bytes; longer text is cut off.
pub const MAX_TEXT: usize = 128;

/// Scroll speed of messages, in pixels per second.
const SCROLL_PX_PER_S: u64 = 25;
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

/// A message scrolling across the whole display.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Message {
    text: heapless::String<MAX_TEXT>,
    color: Rgb888,
    /// When it started scrolling; set on the first frame drawn.
    started_ms: Option<u64>,
}

/// Everything on the display.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    slots: heapless::Vec<Slot, MAX_SLOTS>,
    message: Option<Message>,
}

impl Scene {
    /// An empty, dark scene.
    pub const fn new() -> Self {
        Self {
            slots: heapless::Vec::new(),
            message: None,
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

    /// Scroll `text` across the display once, replacing any message already showing.
    /// Text past [`MAX_TEXT`] bytes is cut off.
    pub fn show_message(&mut self, text: &str, color: Rgb888) {
        let mut stored = heapless::String::new();
        for c in text.chars() {
            if stored.push(c).is_err() {
                break;
            }
        }
        self.message = Some(Message {
            text: stored,
            color,
            started_ms: None,
        });
    }

    /// Whether a message is scrolling.
    pub fn has_message(&self) -> bool {
        self.message.is_some()
    }

    /// Draw the scene as it looks at `now_ms`. Clears the target first.
    pub fn render<D>(&mut self, now_ms: u64, target: &mut D) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb888>,
    {
        target.clear(Rgb888::BLACK)?;

        if let Some(message) = &mut self.message {
            let started = *message.started_ms.get_or_insert(now_ms);
            let scrolled = (now_ms.saturating_sub(started) * SCROLL_PX_PER_S / 1000) as i32;
            let text_width = (message.text.chars().count() * FONT_6X10.character_size.width as usize) as i32;
            let x = WIDTH as i32 - scrolled;
            if x + text_width > 0 {
                let style = MonoTextStyle::new(&FONT_6X10, message.color);
                Text::with_baseline(&message.text, Point::new(x, 0), style, Baseline::Top).draw(target)?;
                return Ok(());
            }
            // Scrolled off the left edge: done, fall through to the slots.
            self.message = None;
        }

        let n = self.slots.len();
        for (i, slot) in self.slots.iter().enumerate() {
            let (x, width) = slot_span(i, n);
            let area = Rectangle::new(Point::new(x as i32, 0), Size::new(width as u32, HEIGHT as u32));
            target.fill_solid(&area, slot.color_at(now_ms))?;
        }
        Ok(())
    }
}

/// Progress below which [`draw_hold_bar`] draws nothing, so ordinary short presses
/// don't flash a bar (about 150 ms of a 700 ms hold).
const HOLD_BAR_MIN: u32 = 56;

/// Draw a "keep holding" bar along the bottom row, `progress` in `0..=256` filling it
/// left to right. Draws nothing for very short holds.
pub fn draw_hold_bar<D>(progress: u32, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb888>,
{
    if progress < HOLD_BAR_MIN {
        return Ok(());
    }
    let width = (progress.min(256) as usize * WIDTH).div_ceil(256);
    let bar = Rectangle::new(Point::new(0, HEIGHT as i32 - 1), Size::new(width as u32, 1));
    target.fill_solid(&bar, Rgb888::WHITE)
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

    #[test]
    fn message_hides_slots_then_scrolls_away() {
        let mut scene = Scene::new();
        scene.set_slots(&[Slot::new(GREEN, Anim::Solid)]);
        scene.show_message("hi", Rgb888::WHITE);

        // Starts just off the right edge: nothing visible, slots hidden.
        let fb = rendered(&mut scene, 10_000);
        assert!(fb.pixels().iter().flatten().all(|&p| p == Rgb888::BLACK));

        // Half way, some text is lit.
        let fb = rendered(&mut scene, 11_000);
        assert!(fb.pixels().iter().flatten().any(|&p| p == Rgb888::WHITE));
        assert!(scene.has_message());

        // (53 + 12) px at 25 px/s is 2.6 s: gone, slots back.
        let fb = rendered(&mut scene, 12_700);
        assert!(!scene.has_message());
        assert_eq!(fb.pixel(0, 0), GREEN);
    }

    #[test]
    fn long_message_is_cut_off() {
        let mut scene = Scene::new();
        let long = "x".repeat(MAX_TEXT + 50);
        scene.show_message(&long, Rgb888::WHITE);
        assert_eq!(scene.message.as_ref().unwrap().text.len(), MAX_TEXT);
    }
}

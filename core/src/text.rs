//! Text on the matrix: centred labels and scrolling text.

use embedded_graphics::{
    mono_font::{
        MonoFont, MonoTextStyle,
        ascii::{FONT_5X8, FONT_6X10},
    },
    prelude::*,
    text::{Baseline, Text},
};

use crate::{Rgb888, WIDTH};

/// The standard font: 6×10, so about 9 characters fit across.
pub const FONT: MonoFont<'static> = FONT_6X10;
/// A smaller font, 5×8: 10 characters fit across.
pub const SMALL_FONT: MonoFont<'static> = FONT_5X8;
/// Longest scrolling text, in bytes; longer text is cut off.
pub const MAX_TEXT: usize = 128;
/// Scroll speed, in pixels per second.
pub const SCROLL_PX_PER_S: u64 = 25;

/// Width of `text` in pixels, in the standard font.
pub fn width(text: &str) -> i32 {
    width_in(&FONT, text)
}

/// Width of `text` in pixels, in `font`.
pub fn width_in(font: &MonoFont, text: &str) -> i32 {
    (text.chars().count() * (font.character_size.width + font.character_spacing) as usize) as i32
}

/// Draw `text` centred horizontally in the standard font, shifted right by `dx`.
pub fn draw_centered<D>(text: &str, color: Rgb888, dx: i32, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb888>,
{
    draw_centered_in(&FONT, text, color, dx, 0, target)
}

/// Draw `text` centred horizontally in `font`, shifted right by `dx`, top at `y`.
pub fn draw_centered_in<D>(
    font: &MonoFont,
    text: &str,
    color: Rgb888,
    dx: i32,
    y: i32,
    target: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb888>,
{
    let x = (WIDTH as i32 - width_in(font, text)) / 2 + dx;
    draw_in(font, text, color, Point::new(x, y), target)
}

/// Draw `text` in the standard font with its left edge at `x`.
pub fn draw_at<D>(text: &str, color: Rgb888, x: i32, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb888>,
{
    draw_in(&FONT, text, color, Point::new(x, 0), target)
}

/// Draw `text` in `font` with its top-left corner at `at`.
pub fn draw_in<D>(font: &MonoFont, text: &str, color: Rgb888, at: Point, target: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb888>,
{
    let style = MonoTextStyle::new(font, color);
    Text::with_baseline(text, at, style, Baseline::Top).draw(target)?;
    Ok(())
}

/// Text that scrolls in from the right and out to the left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marquee {
    pub(crate) text: heapless::String<MAX_TEXT>,
    color: Rgb888,
    /// When scrolling started; set on the first frame drawn.
    started_ms: Option<u64>,
}

impl Marquee {
    /// Scrolling `text`, cut off after [`MAX_TEXT`] bytes.
    pub fn new(text: &str, color: Rgb888) -> Self {
        let mut stored = heapless::String::new();
        for c in text.chars() {
            if stored.push(c).is_err() {
                break;
            }
        }
        Self {
            text: stored,
            color,
            started_ms: None,
        }
    }

    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Pixels from entering on the right to leaving on the left.
    fn pass_len(&self) -> u64 {
        (WIDTH as i32 + width(&self.text)) as u64
    }

    /// Draw at `now_ms`. With `repeat`, starts over after leaving the screen.
    /// Returns `false` once a non-repeating marquee has scrolled off (nothing drawn).
    pub fn render<D>(&mut self, now_ms: u64, repeat: bool, target: &mut D) -> Result<bool, D::Error>
    where
        D: DrawTarget<Color = Rgb888>,
    {
        let started = *self.started_ms.get_or_insert(now_ms);
        let mut scrolled = now_ms.saturating_sub(started) * SCROLL_PX_PER_S / 1000;
        if repeat {
            scrolled %= self.pass_len();
        } else if scrolled >= self.pass_len() {
            return Ok(false);
        }
        draw_at(&self.text, self.color, WIDTH as i32 - scrolled as i32, target)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Framebuffer, RgbColor};

    fn lit(fb: &Framebuffer) -> bool {
        fb.pixels().iter().flatten().any(|&p| p != Rgb888::BLACK)
    }

    #[test]
    fn once_then_done() {
        let mut m = Marquee::new("hi", Rgb888::WHITE);
        let mut fb = Framebuffer::new();
        assert!(m.render(0, false, &mut fb).unwrap());
        assert!(!lit(&fb), "starts off the right edge");

        let mut fb = Framebuffer::new();
        assert!(m.render(1000, false, &mut fb).unwrap());
        assert!(lit(&fb));

        // (53 + 12) px at 25 px/s = 2.6 s.
        assert!(!m.render(2600, false, &mut Framebuffer::new()).unwrap());
    }

    #[test]
    fn repeat_comes_back() {
        let mut m = Marquee::new("hi", Rgb888::WHITE);
        m.render(0, true, &mut Framebuffer::new()).unwrap();
        let mut fb = Framebuffer::new();
        assert!(m.render(2600 + 1000, true, &mut fb).unwrap());
        assert!(lit(&fb), "second pass visible");
    }

    #[test]
    fn long_text_is_cut_off() {
        let long = "x".repeat(MAX_TEXT + 50);
        assert_eq!(Marquee::new(&long, Rgb888::WHITE).text().len(), MAX_TEXT);
    }
}

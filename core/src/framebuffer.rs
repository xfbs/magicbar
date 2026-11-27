use embedded_graphics::{pixelcolor::Rgb888, prelude::*};

use crate::{HEIGHT, WIDTH};

/// A plain 53×11 RGB framebuffer. Apps draw into it; the firmware then copies it to
/// the display driver with [`Framebuffer::draw_to`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pixels: [[Rgb888; WIDTH]; HEIGHT],
}

impl Framebuffer {
    /// An all-black framebuffer.
    pub const fn new() -> Self {
        Self { pixels: [[Rgb888::BLACK; WIDTH]; HEIGHT] }
    }

    /// Rows of pixels, top to bottom.
    pub fn pixels(&self) -> &[[Rgb888; WIDTH]; HEIGHT] {
        &self.pixels
    }

    /// The pixel at column `x`, row `y`. Panics if out of range.
    pub fn pixel(&self, x: usize, y: usize) -> Rgb888 {
        self.pixels[y][x]
    }

    /// Set the pixel at column `x`, row `y`. Panics if out of range.
    pub fn set(&mut self, x: usize, y: usize, color: Rgb888) {
        self.pixels[y][x] = color;
    }

    /// Copy `src` onto this one, shifted right by `dx` (left if negative). Pixels
    /// shifted off the edge are dropped; uncovered ones are left as they are.
    pub fn blit(&mut self, src: &Framebuffer, dx: i32) {
        for (y, row) in src.pixels.iter().enumerate() {
            for (x, &color) in row.iter().enumerate() {
                if let Ok(to @ 0..WIDTH) = usize::try_from(x as i32 + dx) {
                    self.pixels[y][to] = color;
                }
            }
        }
    }

    /// Copy `src` onto this one, shifted down by `dy` (up if negative). Rows shifted
    /// off the edge are dropped; uncovered ones are left as they are.
    pub fn blit_y(&mut self, src: &Framebuffer, dy: i32) {
        for (y, row) in src.pixels.iter().enumerate() {
            if let Ok(to @ 0..HEIGHT) = usize::try_from(y as i32 + dy) {
                self.pixels[to] = *row;
            }
        }
    }

    /// Copy every pixel onto another target, e.g. the display driver's buffer.
    pub fn draw_to<D>(&self, target: &mut D) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Rgb888>,
    {
        target.draw_iter(self.pixels.iter().enumerate().flat_map(|(y, row)| {
            row.iter()
                .enumerate()
                .map(move |(x, &color)| Pixel(Point::new(x as i32, y as i32), color))
        }))
    }
}

#[cfg(test)]
impl Framebuffer {
    /// How many pixels are not black.
    pub fn lit_count(&self) -> usize {
        self.pixels.iter().flatten().filter(|&&p| p != Rgb888::BLACK).count()
    }

    /// The screen as text, `#` for lit pixels: handy for checking layouts in tests.
    pub fn to_ascii(&self) -> std::string::String {
        let mut out = std::string::String::new();
        for row in &self.pixels {
            out.extend(row.iter().map(|&p| if p == Rgb888::BLACK { '.' } else { '#' }));
            out.push('\n');
        }
        out
    }
}

impl Default for Framebuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl OriginDimensions for Framebuffer {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Framebuffer {
    type Color = Rgb888;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(p, color) in pixels {
            if let (Ok(x @ 0..WIDTH), Ok(y @ 0..HEIGHT)) =
                (usize::try_from(p.x), usize::try_from(p.y))
            {
                self.pixels[y][x] = color;
            }
        }
        Ok(())
    }
}

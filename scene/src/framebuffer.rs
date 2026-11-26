use embedded_graphics::{pixelcolor::Rgb888, prelude::*};

use crate::{HEIGHT, WIDTH};

/// A plain 53×11 RGB framebuffer, for the simulator and tests.
///
/// The firmware draws into the driver's own framebuffer instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pixels: [[Rgb888; WIDTH]; HEIGHT],
}

impl Framebuffer {
    /// An all-black framebuffer.
    pub const fn new() -> Self {
        Self {
            pixels: [[Rgb888::BLACK; WIDTH]; HEIGHT],
        }
    }

    /// Rows of pixels, top to bottom.
    pub fn pixels(&self) -> &[[Rgb888; WIDTH]; HEIGHT] {
        &self.pixels
    }

    /// The pixel at column `x`, row `y`. Panics if out of range.
    pub fn pixel(&self, x: usize, y: usize) -> Rgb888 {
        self.pixels[y][x]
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
            if let (Ok(x @ 0..WIDTH), Ok(y @ 0..HEIGHT)) = (usize::try_from(p.x), usize::try_from(p.y)) {
                self.pixels[y][x] = color;
            }
        }
        Ok(())
    }
}

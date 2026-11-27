//! Small visual effects apps can share.
//!
//! - [`Afterglow`]: pixels that go dark fade out instead of switching off, like an
//!   old phosphor or filament display

use embedded_graphics::pixelcolor::RgbColor;

use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// How long a pixel takes to fade from full to dark.
pub const GLOW_MS: u64 = 350;

const BLACK: Rgb888 = Rgb888::new(0, 0, 0);

/// Pixels that go dark fade out over [`GLOW_MS`] instead of switching off; pixels
/// that light up do so at once. Keep one per app and pass every frame through
/// [`apply`](Self::apply).
///
/// The fade is linear in value. The display's gamma correction should make that
/// look roughly even to the eye.
#[derive(Clone, Debug)]
pub struct Afterglow {
    /// Each pixel's colour when it was last lit.
    color: Framebuffer,
    /// How much of it is left, 255 (full) to 0 (dark).
    level: [[u8; WIDTH]; HEIGHT],
    /// When the last frame was, and the part of a level step not yet taken (in
    /// units of 1/`GLOW_MS`), so the fade takes exactly `GLOW_MS` whatever the frame
    /// rate.
    last_ms: Option<u64>,
    carry: u64,
}

impl Default for Afterglow {
    fn default() -> Self {
        Self::new()
    }
}

impl Afterglow {
    /// Nothing glowing.
    pub fn new() -> Self {
        Self { color: Framebuffer::new(), level: [[0; WIDTH]; HEIGHT], last_ms: None, carry: 0 }
    }

    /// Forget what was glowing (e.g. when the app comes to the front again).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Mix what's still fading into this frame: `fb` holds what the app drew at
    /// `now_ms`, and afterwards what to show.
    pub fn apply(&mut self, now_ms: u64, fb: &mut Framebuffer) {
        let elapsed = self.last_ms.map_or(GLOW_MS, |last| now_ms.saturating_sub(last));
        self.last_ms = Some(now_ms);
        // How far every glowing pixel fades this frame, out of 255.
        let total = elapsed.min(GLOW_MS) * 255 + self.carry;
        let step = (total / GLOW_MS).min(255) as u8;
        self.carry = if elapsed >= GLOW_MS { 0 } else { total % GLOW_MS };

        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let drawn = fb.pixel(x, y);
                if drawn != BLACK {
                    // Lit now: full, and remembered for when it goes dark.
                    self.color.set(x, y, drawn);
                    self.level[y][x] = 255;
                    continue;
                }
                let level = self.level[y][x].saturating_sub(step);
                self.level[y][x] = level;
                if level > 0 {
                    fb.set(x, y, scale(self.color.pixel(x, y), level));
                }
            }
        }
    }
}

/// `color` at `level`/255 of its brightness.
fn scale(color: Rgb888, level: u8) -> Rgb888 {
    let f = |c: u8| (u16::from(c) * u16::from(level) / 255) as u8;
    Rgb888::new(f(color.r()), f(color.g()), f(color.b()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WARM: Rgb888 = Rgb888::new(255, 170, 60);

    /// A frame with one pixel lit, or none.
    fn frame(lit: bool) -> Framebuffer {
        let mut fb = Framebuffer::new();
        if lit {
            fb.set(3, 4, WARM);
        }
        fb
    }

    /// Run frames 16 ms apart from `from` to `to`, the pixel `lit` or not; the last
    /// frame shown.
    fn run(glow: &mut Afterglow, from: u64, to: u64, lit: bool) -> Framebuffer {
        let mut shown = Framebuffer::new();
        let mut t = from;
        while t <= to {
            shown = frame(lit);
            glow.apply(t, &mut shown);
            t += 16;
        }
        shown
    }

    #[test]
    fn a_pixel_going_dark_fades_out() {
        let mut glow = Afterglow::new();
        run(&mut glow, 0, 1000, true);
        let just_after = run(&mut glow, 1016, 1016, false).pixel(3, 4);
        assert!(just_after != BLACK && just_after.r() < 255, "dimmer, not off: {just_after:?}");

        let halfway = run(&mut glow, 1032, 1000 + GLOW_MS / 2, false).pixel(3, 4);
        assert!((100..160).contains(&halfway.r()), "about half: {halfway:?}");
        // Same colour, just dimmer: warm white stays warm.
        let ratio = |c: Rgb888| u32::from(c.g()) * 100 / u32::from(c.r());
        assert!(ratio(halfway).abs_diff(ratio(WARM)) <= 2, "{halfway:?}");

        let gone = run(&mut glow, 1000 + GLOW_MS / 2 + 16, 1000 + GLOW_MS + 16, false);
        assert_eq!(gone.pixel(3, 4), BLACK, "gone after {GLOW_MS} ms");
    }

    #[test]
    fn the_fade_takes_as_long_at_any_frame_rate() {
        for frame_ms in [5, 16, 33, 100] {
            let mut glow = Afterglow::new();
            glow.apply(0, &mut frame(true));
            let mut t = 0;
            let mut last_lit = 0;
            while t < 2 * GLOW_MS {
                t += frame_ms;
                let mut fb = frame(false);
                glow.apply(t, &mut fb);
                if fb.pixel(3, 4) != BLACK {
                    last_lit = t;
                }
            }
            // Lit on the last frame before GLOW_MS, dark from the first one after.
            assert!(
                last_lit < GLOW_MS && last_lit + frame_ms >= GLOW_MS,
                "{frame_ms} ms frames: last lit at {last_lit}"
            );
        }
    }

    #[test]
    fn lighting_up_is_immediate() {
        let mut glow = Afterglow::new();
        run(&mut glow, 0, 100, false);
        assert_eq!(run(&mut glow, 116, 116, true).pixel(3, 4), WARM);
    }

    #[test]
    fn nothing_lingers_after_a_gap_or_a_reset() {
        let mut glow = Afterglow::new();
        run(&mut glow, 0, 100, true);
        // Not drawn for a while (another app was showing): nothing left over.
        assert_eq!(run(&mut glow, 5000, 5000, false).lit_count(), 0);

        run(&mut glow, 6000, 6100, true);
        glow.reset();
        assert_eq!(run(&mut glow, 6116, 6116, false).lit_count(), 0);
    }
}

//! Brightness and volume: 16 steps each, and the overlay shown while changing them.
//!
//! ```text
//! ☼  ████████████████░░░░░░░░░░░░░░░░    icon, then a 32-pixel bar (1 per step)
//! ```

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::{Framebuffer, Rgb888};

/// Steps from off (or dimmest) to full.
pub const STEPS: u8 = 32;
/// Dimmest brightness step: never fully dark, so the board doesn't look switched off.
pub const MIN_BRIGHTNESS: u8 = 1;
/// How long the overlay stays after the last change.
pub const OVERLAY_MS: u64 = 1500;

/// Which level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Display brightness.
    Brightness,
    /// Speaker volume.
    Volume,
}

const ICON_X: i32 = 5;
const ICON_Y: i32 = 2;
const BAR_X: i32 = 16;
const BAR_Y: i32 = 3;
const BAR_HEIGHT: u32 = 5;
const STEP_WIDTH: u32 = 1;
const BAR_OFF: Rgb888 = Rgb888::new(25, 25, 25);

const SUN: [&str; 7] = [
    "...#...", //
    ".#...#.", //
    "..###..", //
    "#.###.#", //
    "..###..", //
    ".#...#.", //
    "...#...", //
];
const SPEAKER: [&str; 7] = [
    "..#....", //
    ".##..#.", //
    "###...#", //
    "###...#", //
    "###...#", //
    ".##..#.", //
    "..#....", //
];
const MUTED: [&str; 7] = [
    "..#....", //
    ".##....", //
    "###.#.#", //
    "###..#.", //
    "###.#.#", //
    ".##....", //
    "..#....", //
];

impl Level {
    fn color(self) -> Rgb888 {
        match self {
            Level::Brightness => Rgb888::new(255, 200, 60),
            Level::Volume => Rgb888::new(80, 200, 255),
        }
    }
}

/// Draw the overlay for `level` at `value` (`0..=STEPS`) over the whole screen.
pub fn draw_overlay(level: Level, value: u8, fb: &mut Framebuffer) {
    let Ok(()) = fb.clear(Rgb888::BLACK);
    let color = level.color();
    let icon = match level {
        Level::Brightness => &SUN,
        Level::Volume if value == 0 => &MUTED,
        Level::Volume => &SPEAKER,
    };
    for (dy, row) in icon.iter().enumerate() {
        for (dx, c) in row.chars().enumerate() {
            if c == '#' {
                fb.set(ICON_X as usize + dx, ICON_Y as usize + dy, color);
            }
        }
    }

    let full = u32::from(STEPS) * STEP_WIDTH;
    let lit = u32::from(value.min(STEPS)) * STEP_WIDTH;
    let bar = |x: u32, width: u32| {
        Rectangle::new(Point::new(BAR_X + x as i32, BAR_Y), Size::new(width, BAR_HEIGHT))
    };
    let Ok(()) = fb.fill_solid(&bar(0, full), BAR_OFF);
    let Ok(()) = fb.fill_solid(&bar(0, lit), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WIDTH;

    fn lit_in_bar(fb: &Framebuffer, color: Rgb888) -> usize {
        (BAR_X as usize..WIDTH).filter(|&x| fb.pixel(x, BAR_Y as usize) == color).count()
    }

    #[test]
    fn bar_shows_the_level() {
        let mut fb = Framebuffer::new();
        draw_overlay(Level::Volume, STEPS / 2, &mut fb);
        println!("{}", fb.to_ascii());
        assert_eq!(
            lit_in_bar(&fb, Level::Volume.color()),
            (STEPS / 2) as usize * STEP_WIDTH as usize
        );

        draw_overlay(Level::Brightness, STEPS, &mut fb);
        println!("{}", fb.to_ascii());
        assert_eq!(
            lit_in_bar(&fb, Level::Brightness.color()),
            STEPS as usize * STEP_WIDTH as usize
        );
    }

    #[test]
    fn fits_and_is_centred() {
        let right = BAR_X as usize + (STEPS as usize * STEP_WIDTH as usize);
        assert!(right <= WIDTH);
        assert_eq!(ICON_X as usize, WIDTH - right, "same margin both sides");
    }

    #[test]
    fn muted_icon_at_zero() {
        let (mut zero, mut one) = (Framebuffer::new(), Framebuffer::new());
        draw_overlay(Level::Volume, 0, &mut zero);
        draw_overlay(Level::Volume, 1, &mut one);
        let icon = |fb: &Framebuffer| {
            (0..7).map(|y| fb.pixels()[ICON_Y as usize + y][..12].to_vec()).collect::<Vec<_>>()
        };
        assert_ne!(icon(&zero), icon(&one));
    }
}

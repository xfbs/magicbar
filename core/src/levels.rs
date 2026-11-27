//! Brightness and volume: 32 steps each, and the [`Overlay`] shown while changing
//! them.
//!
//! ```text
//! ☼  ████████████████░░░░░░░░░░░░░░░░    icon, then a 32-pixel bar (1 per step)
//! ```
//!
//! The overlay fades in over the screen and out again; each step of the bar fades
//! on or off as the value changes; switching between brightness and volume
//! crossfades.

use embedded_graphics::{prelude::*, primitives::Rectangle};

use crate::effects;
use crate::{Framebuffer, Rgb888};

/// Steps from off (or dimmest) to full.
pub const STEPS: u8 = 32;
/// Dimmest brightness step: never fully dark, so the board doesn't look switched off.
pub const MIN_BRIGHTNESS: u8 = 1;
/// How long the overlay stays after the last change.
pub const OVERLAY_MS: u64 = 1500;
/// How long the overlay takes to fade in or out, or over to the other level.
pub const OVERLAY_FADE_MS: u64 = 200;
/// How long a step of the bar takes to fade on or off.
pub const STEP_FADE_MS: u64 = 150;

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
    let steps = core::array::from_fn(|i| if i < usize::from(value) { 255 } else { 0 });
    draw(level, value, &steps, fb);
}

/// Draw the overlay with each step of the bar at its own brightness (255: on).
fn draw(level: Level, value: u8, steps: &[u8; STEPS as usize], fb: &mut Framebuffer) {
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
    for (i, &on) in steps.iter().enumerate() {
        let x = BAR_X + (i as u32 * STEP_WIDTH) as i32;
        let step = Rectangle::new(Point::new(x, BAR_Y), Size::new(STEP_WIDTH, BAR_HEIGHT));
        let t = u16::from(on) * 256 / 255; // 0..=255 onto 0..=256
        let Ok(()) = fb.fill_solid(&step, effects::mix(BAR_OFF, color, t));
    }
}

/// The brightness / volume overlay: shown while a level changes, and for
/// [`OVERLAY_MS`] after.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    shown: Option<Shown>,
}

#[derive(Clone, Debug)]
struct Shown {
    level: Level,
    /// When it appeared (to fade in) and until when it stays (to fade out).
    since_ms: u64,
    until_ms: u64,
    /// Each step's brightness, moving towards on or off.
    steps: [u8; STEPS as usize],
    last_ms: u64,
    /// The overlay as last drawn, and a crossfade from it to the other level.
    last: Framebuffer,
    switch: Option<(Framebuffer, u64)>,
}

impl Overlay {
    /// Nothing showing.
    pub fn new() -> Self {
        Self { shown: None }
    }

    /// Show `level`, now at `value`, or keep showing it. It fades in only if it
    /// wasn't up; it crossfades if it was up for the other level.
    pub fn show(&mut self, level: Level, value: u8, now_ms: u64) {
        let target = |i: usize| if i < usize::from(value) { 255 } else { 0 };
        match &mut self.shown {
            Some(s) if now_ms < s.until_ms => {
                if s.level != level {
                    // The bar starts where the other level is: the crossfade moves it.
                    s.switch = Some((s.last.clone(), now_ms));
                    s.steps = core::array::from_fn(target);
                    s.level = level;
                }
                s.until_ms = now_ms + OVERLAY_MS;
            }
            _ => {
                self.shown = Some(Shown {
                    level,
                    since_ms: now_ms,
                    until_ms: now_ms + OVERLAY_MS,
                    steps: core::array::from_fn(target),
                    last_ms: now_ms,
                    last: Framebuffer::new(),
                    switch: None,
                })
            }
        }
    }

    /// Take it away at once.
    pub fn hide(&mut self) {
        self.shown = None;
    }

    /// Draw it over `fb` (the screen underneath), with `value` the current level of
    /// whichever it shows: `value(Level::Brightness)` etc.
    pub fn render(&mut self, now_ms: u64, value: impl Fn(Level) -> u8, fb: &mut Framebuffer) {
        let Some(s) = &mut self.shown else { return };
        if now_ms >= s.until_ms {
            self.shown = None;
            return;
        }
        let v = value(s.level);

        // Each step on its way to on or off.
        let elapsed = now_ms.saturating_sub(s.last_ms).min(STEP_FADE_MS);
        s.last_ms = now_ms;
        let change = (elapsed * 255 / STEP_FADE_MS).max(u64::from(elapsed > 0)) as u8;
        for (i, step) in s.steps.iter_mut().enumerate() {
            *step = if i < usize::from(v) {
                step.saturating_add(change)
            } else {
                step.saturating_sub(change)
            };
        }

        let mut overlay = Framebuffer::new();
        draw(s.level, v, &s.steps, &mut overlay);
        // Over to the other level?
        if let Some((from, since)) = &s.switch {
            let into = now_ms.saturating_sub(*since);
            if into >= OVERLAY_FADE_MS {
                s.switch = None;
            } else {
                let t = effects::ease((into * 256 / OVERLAY_FADE_MS) as u16);
                overlay = effects::mix_frames(from, &overlay, t);
            }
        }
        s.last.clone_from(&overlay);

        // Fading in as it appears and out as it goes, over the screen beneath.
        let edge = (now_ms - s.since_ms).min(s.until_ms - now_ms).min(OVERLAY_FADE_MS);
        let t = effects::ease((edge * 256 / OVERLAY_FADE_MS) as u16);
        *fb = effects::mix_frames(fb, &overlay, t);
    }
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

    /// The overlay at `now`, over a black screen, with both levels at `value`.
    fn frame(o: &mut Overlay, now: u64, value: u8) -> Framebuffer {
        let mut fb = Framebuffer::new();
        o.render(now, |_| value, &mut fb);
        fb
    }

    /// Frames every 16 ms from `from` to `to`; the last one.
    fn run(o: &mut Overlay, from: u64, to: u64, value: u8) -> Framebuffer {
        let mut fb = Framebuffer::new();
        let mut now = from;
        while now <= to {
            fb = frame(o, now, value);
            now += 16;
        }
        fb
    }

    /// Step `i`'s pixel in the bar.
    fn step(fb: &Framebuffer, i: usize) -> Rgb888 {
        fb.pixel(BAR_X as usize + i * STEP_WIDTH as usize, BAR_Y as usize)
    }

    #[test]
    fn steps_fade_on_and_off() {
        let color = Level::Volume.color();
        let mut o = Overlay::new();
        o.show(Level::Volume, 10, 0);
        let settled = run(&mut o, 0, 400, 10);
        assert_eq!(step(&settled, 9), color, "the 10th step on");
        assert_eq!(step(&settled, 10), BAR_OFF, "the 11th off");

        // One step up: it fades on…
        o.show(Level::Volume, 11, 416);
        let start = frame(&mut o, 432, 11);
        assert!(step(&start, 10) != BAR_OFF && step(&start, 10) != color, "fading on");
        let on = run(&mut o, 448, 432 + STEP_FADE_MS, 11);
        assert_eq!(step(&on, 10), color, "…and is on");

        // …and down again: it fades off.
        o.show(Level::Volume, 10, 700);
        let fading = frame(&mut o, 716, 10);
        assert!(step(&fading, 10) != BAR_OFF && step(&fading, 10) != color, "fading off");
        let off = run(&mut o, 732, 716 + STEP_FADE_MS, 10);
        assert_eq!(step(&off, 10), BAR_OFF, "…and is off");
    }

    #[test]
    fn switching_levels_crossfades() {
        let mut o = Overlay::new();
        o.show(Level::Brightness, 8, 0);
        let sun = run(&mut o, 0, 400, 8);
        o.show(Level::Volume, 8, 416);
        assert_eq!(frame(&mut o, 416, 8), sun, "the brightness overlay first…");
        let half = frame(&mut o, 416 + OVERLAY_FADE_MS / 2, 8);
        assert_ne!(half, sun);
        let speaker = run(&mut o, 432 + OVERLAY_FADE_MS / 2, 432 + OVERLAY_FADE_MS, 8);
        let mut plain = Framebuffer::new();
        draw_overlay(Level::Volume, 8, &mut plain);
        assert_ne!(half, plain, "…a blend half way…");
        assert_eq!(speaker, plain, "…then the volume overlay");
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

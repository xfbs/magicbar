//! Small visual effects apps can share.
//!
//! - [`Afterglow`]: pixels that go dark fade out instead of switching off, like an
//!   old phosphor or filament display
//! - [`pulse`]: a brightness that falls and rises smoothly, e.g. for something paused
//! - [`mix`]: a colour part-way between two, for crossfades
//! - [`ease`]: a gentle start and a gentle arrival (smoothstep), for any of these
//! - [`draw_bar`]: a bar along a row whose end pixel lights partly, so it grows and
//!   shrinks smoothly
//! - [`Crossfade`]: an app's screen blending from how it looked to how it looks now,
//!   when its state changes (e.g. a reset)

use embedded_graphics::pixelcolor::RgbColor;

use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// How long a pixel glows after going dark. Its value halves every [`HALF_LIFE_MS`],
/// and whatever is left at the end goes dark.
pub const GLOW_MS: u64 = 500;
/// How long the glow takes to halve in value. The display's gamma (2.2) makes the
/// light halve about twice as fast: a quick drop, then a faint lingering tail, like
/// a phosphor screen.
pub const HALF_LIFE_MS: u64 = 100;

const BLACK: Rgb888 = Rgb888::new(0, 0, 0);
/// Never lit, or dark for longer than the glow lasts.
const DONE: u16 = u16::MAX;

/// The glow's level (255 = full) by milliseconds since the pixel went dark.
const CURVE: [u8; GLOW_MS as usize] = curve();

/// 255 · 2^(−t / HALF_LIFE_MS) for t = 0, 1, … ms, in 16.16 fixed point: each
/// millisecond multiplies by [`per_ms`].
const fn curve() -> [u8; GLOW_MS as usize] {
    let per_ms = per_ms(HALF_LIFE_MS);
    let mut out = [0u8; GLOW_MS as usize];
    let mut level: u64 = 255 << 16;
    let mut t = 0;
    while t < GLOW_MS as usize {
        out[t] = ((level + (1 << 15)) >> 16) as u8; // rounded
        level = (level * per_ms) >> 16;
        t += 1;
    }
    out
}

/// 2^(−1/`half_life`) in 16.16 fixed point: the factor that, applied once per
/// millisecond, halves a value every `half_life` ms. Found by bisection, since
/// there's no `powf` at compile time.
const fn per_ms(half_life: u64) -> u64 {
    let (mut lo, mut hi) = (1u64 << 15, 1u64 << 16);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        // mid^half_life, in 16.16
        let mut power: u64 = 1 << 16;
        let mut i = 0;
        while i < half_life {
            power = (power * mid) >> 16;
            i += 1;
        }
        if power > 1 << 15 { hi = mid } else { lo = mid }
    }
    hi
}

/// How long an app's [`Crossfade`] takes.
pub const CROSSFADE_MS: u64 = 200;

/// An app's screen blending over [`CROSSFADE_MS`] from how it looked to how it looks
/// now, when its state changes (a reset, a new phase): call [`start`](Self::start)
/// then, and pass every frame through [`apply`](Self::apply).
#[derive(Clone, Debug, Default)]
pub struct Crossfade {
    /// The frame shown last.
    last: Framebuffer,
    /// The frame it's blending from, and since when.
    from: Option<(Framebuffer, u64)>,
}

impl Crossfade {
    /// Nothing to blend.
    pub fn new() -> Self {
        Self { last: Framebuffer::new(), from: None }
    }

    /// The state just changed: blend from the last frame shown.
    pub fn start(&mut self, now_ms: u64) {
        self.from = Some((self.last.clone(), now_ms));
    }

    /// Blend `fb` (what the app drew at `now_ms`) while a crossfade is under way.
    pub fn apply(&mut self, now_ms: u64, fb: &mut Framebuffer) {
        if let Some((from, since)) = &self.from {
            let into = now_ms.saturating_sub(*since);
            if into >= CROSSFADE_MS {
                self.from = None;
            } else {
                *fb = mix_frames(from, fb, ease((into * 256 / CROSSFADE_MS) as u16));
            }
        }
        self.last.clone_from(fb);
    }
}

/// Pixels that go dark fade out like a phosphor screen (see [`HALF_LIFE_MS`]) and
/// are gone after [`GLOW_MS`]; pixels that light up do so at once. Keep one per app
/// and pass every frame through [`apply`](Self::apply).
#[derive(Clone, Debug)]
pub struct Afterglow {
    /// Each pixel's colour when it was last lit.
    color: Framebuffer,
    /// How long each pixel has been dark, in ms ([`DONE`]: long enough).
    dark_ms: [[u16; WIDTH]; HEIGHT],
    /// When the last frame was.
    last_ms: Option<u64>,
}

impl Default for Afterglow {
    fn default() -> Self {
        Self::new()
    }
}

impl Afterglow {
    /// Nothing glowing.
    pub fn new() -> Self {
        Self { color: Framebuffer::new(), dark_ms: [[DONE; WIDTH]; HEIGHT], last_ms: None }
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
        let elapsed = elapsed.min(GLOW_MS) as u16;

        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let drawn = fb.pixel(x, y);
                if drawn != BLACK {
                    // Lit now: remembered for when it goes dark.
                    self.color.set(x, y, drawn);
                    self.dark_ms[y][x] = 0;
                    continue;
                }
                let dark = self.dark_ms[y][x].saturating_add(elapsed);
                self.dark_ms[y][x] = dark;
                if let Some(&level) = CURVE.get(usize::from(dark)) {
                    fb.set(x, y, scale(self.color.pixel(x, y), level));
                }
            }
        }
    }
}

/// The usual pulse: one a second, between full and half. Anything that pulses to
/// say "waiting" or "this one" uses it, so they all feel alike.
pub const PULSE_MS: u64 = 1000;
/// The usual pulse's lowest point (255 = full): half, never dark.
pub const PULSE_LOW: u8 = 128;

/// Brightness (255 = full) for a smooth pulse between full and `low`: full at
/// `elapsed_ms` 0, down to `low` half a `period_ms` later, full again after a whole
/// one. Symmetric, with gentle turns at both ends (smoothstep). Use with [`scaled`].
pub fn pulse(elapsed_ms: u64, period_ms: u64, low: u8) -> u8 {
    let depth = u32::from(255 - low);
    low + (u32::from(full_pulse(elapsed_ms, period_ms)) * depth / 255) as u8
}

/// [`pulse`] all the way down to dark.
fn full_pulse(elapsed_ms: u64, period_ms: u64) -> u8 {
    let period = period_ms.max(2);
    let half = period / 2;
    let into = elapsed_ms % period;
    // 0 at full, 256 at dark, back to 0: a triangle, eased.
    let x = (into.min(period - into).min(half) * 256 / half) as u16;
    (255 - u32::from(ease(x)) * 255 / 256) as u8
}

/// Progress `t` (0..=256) eased: slow to start, slow to arrive (smoothstep,
/// 3t² − 2t³). Still 0..=256.
pub fn ease(t: u16) -> u16 {
    let t = u64::from(t.min(256));
    (t * t * (3 * 256 - 2 * t) / (256 * 256)) as u16
}

/// A colour `t`/256 of the way from `from` to `to` (0: `from`, 256: `to`).
pub fn mix(from: Rgb888, to: Rgb888, t: u16) -> Rgb888 {
    let t = i32::from(t.min(256));
    let f = |a: u8, b: u8| (i32::from(a) + (i32::from(b) - i32::from(a)) * t / 256) as u8;
    Rgb888::new(f(from.r(), to.r()), f(from.g(), to.g()), f(from.b(), to.b()))
}

/// Two whole frames mixed, `t`/256 of the way from `from` to `to`: a crossfade.
pub fn mix_frames(from: &Framebuffer, to: &Framebuffer, t: u16) -> Framebuffer {
    let mut out = Framebuffer::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            out.set(x, y, mix(from.pixel(x, y), to.pixel(x, y), t));
        }
    }
    out
}

/// A bar from the left along `row`, `length` long in 1/256ths of a pixel: whole
/// pixels lit, and the next one at the brightness of what's left over. As the length
/// changes, that pixel brightens or dims steadily instead of jumping.
pub fn draw_bar(row: usize, length: u64, color: Rgb888, fb: &mut Framebuffer) {
    let length = length.min(WIDTH as u64 * 256);
    let whole = (length / 256) as usize;
    for x in 0..whole {
        fb.set(x, row, color);
    }
    let part = (length % 256) as u8;
    if part > 0 && whole < WIDTH {
        fb.set(whole, row, scale(color, part));
    }
}

/// `color` at `level`/255 of its brightness.
pub fn scaled(color: Rgb888, level: u8) -> Rgb888 {
    scale(color, level)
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
    fn ease_starts_and_arrives_gently() {
        assert_eq!((ease(0), ease(128), ease(256)), (0, 128, 256));
        assert!(ease(16) < 16 && ease(240) > 240, "slow at both ends");
        assert!((0..256).all(|t| ease(t) <= ease(t + 1)), "never goes back");
    }

    #[test]
    fn crossfade_blends_from_the_last_frame() {
        let (mut old, mut new) = (Framebuffer::new(), Framebuffer::new());
        old.set(0, 0, WARM);
        new.set(1, 0, WARM);
        let mut c = Crossfade::new();
        let mut fb = old.clone();
        c.apply(0, &mut fb);
        c.start(100);
        let mut fb = new.clone();
        c.apply(100, &mut fb);
        assert_eq!(fb, old, "the old frame first");
        let mut fb = new.clone();
        c.apply(100 + CROSSFADE_MS / 2, &mut fb);
        assert!(fb.pixel(0, 0) != BLACK && fb.pixel(1, 0) != BLACK, "both, half way");
        let mut fb = new.clone();
        c.apply(100 + CROSSFADE_MS, &mut fb);
        assert_eq!(fb, new, "then the new one");
    }

    #[test]
    fn bars_end_in_a_partly_lit_pixel() {
        let row = |length: u64| {
            let mut fb = Framebuffer::new();
            draw_bar(10, length, WARM, &mut fb);
            (0..WIDTH).map(|x| fb.pixel(x, 10)).collect::<Vec<_>>()
        };
        let half_way = row(3 * 256 + 128);
        assert_eq!(&half_way[..3], [WARM; 3]);
        assert_eq!(half_way[3], scale(WARM, 128), "the fourth pixel half lit");
        assert_eq!(half_way[4], BLACK);
        assert_eq!(row(0).iter().filter(|&&c| c != BLACK).count(), 0);
        assert_eq!(row(u64::MAX), vec![WARM; WIDTH], "never past the edge");
    }

    #[test]
    fn mix_goes_from_one_colour_to_the_other() {
        let (a, b) = (Rgb888::new(0, 200, 100), Rgb888::new(200, 0, 100));
        assert_eq!(mix(a, b, 0), a);
        assert_eq!(mix(a, b, 256), b);
        assert_eq!(mix(a, b, 128), Rgb888::new(100, 100, 100));
        assert_eq!(mix(BLACK, WARM, 128), Rgb888::new(127, 85, 30), "fading in");
    }

    #[test]
    fn pulse_is_smooth_and_symmetric() {
        let period = 1000;
        assert_eq!(pulse(0, period, 0), 255, "starts full");
        assert_eq!(pulse(period / 2, period, 0), 0, "dark half way");
        assert_eq!(pulse(period, period, 0), 255, "full again");
        for t in 0..=period / 2 {
            assert_eq!(pulse(t, period, 0), pulse(period - t, period, 0), "symmetric at {t}");
        }
        let levels: Vec<u8> = (0..=period / 2).step_by(16).map(|t| pulse(t, period, 0)).collect();
        assert!(levels.windows(2).all(|w| w[1] <= w[0]), "falls steadily: {levels:?}");
        // No jumps: at 60 frames a second, at most ~1/7 of the range per frame…
        assert!(levels.windows(2).all(|w| w[0] - w[1] <= 36), "{levels:?}");
        // …and gentle at the turns.
        assert!(255 - pulse(16, period, 0) <= 4 && pulse(period / 2 - 16, period, 0) <= 4);

        // With a floor: between full and it.
        assert_eq!(pulse(0, period, 128), 255);
        assert_eq!(pulse(period / 2, period, 128), 128);
        assert!((0..period).all(|t| pulse(t, period, 128) >= 128));
    }

    #[test]
    fn the_factor_follows_the_half_life() {
        // 2^(-1/70) · 65536 ≈ 64890.3; a touch more, since every fixed-point step
        // rounds down (the curve test checks the halving itself).
        assert!(per_ms(70).abs_diff(64890) <= 3, "{}", per_ms(70));
        assert!(per_ms(100).abs_diff(65083) <= 3, "{}", per_ms(100));
        assert!(per_ms(100) > per_ms(70), "a longer half-life fades slower");
    }

    #[test]
    fn the_curve_halves_every_half_life() {
        assert_eq!(CURVE[0], 255);
        let half = HALF_LIFE_MS as usize;
        assert!(CURVE[half].abs_diff(128) <= 1, "{}", CURVE[half]);
        assert!(CURVE[2 * half].abs_diff(64) <= 1, "{}", CURVE[2 * half]);
        assert!(CURVE.windows(2).all(|w| w[1] <= w[0]), "never brightens");
        assert!(*CURVE.last().unwrap() < 16, "only a faint tail is cut off at the end");
    }

    #[test]
    fn a_pixel_going_dark_fades_out() {
        let mut glow = Afterglow::new();
        run(&mut glow, 0, 1000, true);
        let just_after = run(&mut glow, 1016, 1016, false).pixel(3, 4);
        assert!(just_after != BLACK && just_after.r() < 255, "dimmer, not off: {just_after:?}");

        // A quick drop: about half after one half-life, and dim soon after…
        let half = run(&mut glow, 1032, 1000 + HALF_LIFE_MS, false).pixel(3, 4);
        assert!(half.r().abs_diff(128) <= 4, "about half: {half:?}");
        // …in the same colour, just dimmer: warm white stays warm.
        let ratio = |c: Rgb888| u32::from(c.g()) * 100 / u32::from(c.r());
        assert!(ratio(half).abs_diff(ratio(WARM)) <= 2, "{half:?}");
        let tail = run(&mut glow, 1000 + HALF_LIFE_MS + 16, 1000 + GLOW_MS / 2, false).pixel(3, 4);
        assert!(tail != BLACK && tail.r() < 64, "a faint tail: {tail:?}");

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

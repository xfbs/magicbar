//! Life: Conway's Game of Life on the whole display, edges wrapping around.
//!
//! Cells are coloured by age, so new growth stands out from stable shapes. When the
//! board dies out, settles into a short loop, or has run a while, it starts over
//! from a random pattern. C starts over at once.

use crate::app::{App, Ctx};
use crate::input::{Button, Event, Press};
use crate::{Framebuffer, HEIGHT, Rgb888, WIDTH};

/// Time per generation.
const STEP_MS: u64 = 150;
/// Start over after this many generations even if things are still moving.
const MAX_GENERATIONS: u32 = 600;
/// Share of cells alive in a fresh pattern, out of 256.
const DENSITY: u32 = 80;

/// Cell ages; 0 is dead.
type Cells = [[u8; WIDTH]; HEIGHT];

/// The Life app.
pub struct Life {
    cells: Cells,
    generation: u32,
    last_step_ms: u64,
    /// Fingerprints of the last two generations, to notice loops of period 1 and 2.
    recent: [u64; 2],
    rng: u32,
}

impl Life {
    /// A random starting pattern from `seed`.
    pub fn new(seed: u32) -> Self {
        let mut life = Self {
            cells: [[0; WIDTH]; HEIGHT],
            generation: 0,
            last_step_ms: 0,
            recent: [0; 2],
            rng: seed | 1,
        };
        life.reseed();
        life
    }

    fn random(&mut self) -> u32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn reseed(&mut self) {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                self.cells[y][x] = u8::from(self.random() % 256 < DENSITY);
            }
        }
        self.generation = 0;
        self.recent = [0; 2];
    }

    fn step(&mut self) {
        let old = self.cells;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let mut neighbours = 0;
                for dy in [HEIGHT - 1, 0, 1] {
                    for dx in [WIDTH - 1, 0, 1] {
                        if (dx, dy) != (0, 0) && old[(y + dy) % HEIGHT][(x + dx) % WIDTH] > 0 {
                            neighbours += 1;
                        }
                    }
                }
                let age = old[y][x];
                self.cells[y][x] = match (age > 0, neighbours) {
                    (true, 2 | 3) => age.saturating_add(1),
                    (false, 3) => 1,
                    _ => 0,
                };
            }
        }
        self.generation += 1;

        let print = fingerprint(&self.cells);
        let dead = self.cells.iter().flatten().all(|&c| c == 0);
        if dead || self.recent.contains(&print) || self.generation >= MAX_GENERATIONS {
            self.reseed();
        } else {
            self.recent = [self.recent[1], print];
        }
    }
}

/// Which cells are alive, hashed (FNV-1a over the alive bits).
fn fingerprint(cells: &Cells) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &cell in cells.iter().flatten() {
        hash ^= u64::from(cell > 0);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Colour for a cell of `age`: bright green when born, cooling to blue and violet.
fn color(age: u8) -> Rgb888 {
    match age {
        0 => Rgb888::new(0, 0, 0),
        1 => Rgb888::new(120, 255, 120),
        2..=3 => Rgb888::new(0, 200, 120),
        4..=8 => Rgb888::new(0, 110, 200),
        _ => Rgb888::new(70, 0, 160),
    }
}

impl App for Life {
    fn name(&self) -> &str {
        "LIFE"
    }

    fn shown(&mut self, ctx: &Ctx) {
        self.last_step_ms = ctx.now_ms;
    }

    fn handle(&mut self, event: Event, _ctx: &Ctx) {
        if event == (Event { button: Button::C, press: Press::Short }) {
            self.reseed();
        }
    }

    fn render(&mut self, ctx: &Ctx, fb: &mut Framebuffer) {
        // Catch up at most one generation per frame, so a long pause doesn't fast-forward.
        if ctx.now_ms.saturating_sub(self.last_step_ms) >= STEP_MS {
            self.last_step_ms = ctx.now_ms;
            self.step();
        }
        for (y, row) in self.cells.iter().enumerate() {
            for (x, &age) in row.iter().enumerate() {
                fb.set(x, y, color(age));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Life {
        let mut life = Life::new(1);
        life.cells = [[0; WIDTH]; HEIGHT];
        life
    }

    fn alive(life: &Life) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for (y, row) in life.cells.iter().enumerate() {
            for (x, &cell) in row.iter().enumerate() {
                if cell > 0 {
                    out.push((x, y));
                }
            }
        }
        out
    }

    #[test]
    fn blinker_oscillates() {
        let mut life = empty();
        life.cells[5][10..13].fill(1);
        life.step();
        assert_eq!(alive(&life), [(11, 4), (11, 5), (11, 6)]);
    }

    #[test]
    fn edges_wrap() {
        let mut life = empty();
        // Vertical blinker across the top/bottom edge.
        life.cells[HEIGHT - 1][0] = 1;
        life.cells[0][0] = 1;
        life.cells[1][0] = 1;
        life.step();
        assert_eq!(alive(&life), [(0, 0), (1, 0), (WIDTH - 1, 0)]);
    }

    #[test]
    fn dead_board_starts_over() {
        let mut life = empty();
        life.step();
        assert!(!alive(&life).is_empty());
        assert_eq!(life.generation, 0);
    }

    #[test]
    fn still_life_starts_over() {
        let mut life = empty();
        // A block never changes: the second identical generation triggers a reseed.
        for (x, y) in [(5, 5), (6, 5), (5, 6), (6, 6)] {
            life.cells[y][x] = 1;
        }
        life.step();
        assert_eq!(life.generation, 1);
        life.step();
        assert_eq!(life.generation, 0, "reseeded");
    }

    #[test]
    fn ages_count_up() {
        let mut life = empty();
        for (x, y) in [(5, 5), (6, 5), (5, 6), (6, 6)] {
            life.cells[y][x] = 1;
        }
        life.step();
        assert_eq!(life.cells[5][5], 2);
    }
}

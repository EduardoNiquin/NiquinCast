//! Pictures that move as those of a film, a game and a document do, made up
//! and the same every time, to see what a codec makes of them.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "places and colours are computed as real numbers, none below zero or beyond what they become"
)]

use std::f64::consts::TAU;
use std::sync::OnceLock;
use std::thread;

use cast_frame::Size;

/// The side of the textures, which repeat.
const SIDE: usize = 1024;

/// How long a scene of the film lasts, in sixtieths of a second, which is what
/// all that moves here is timed by.
const SCENE: u32 = 60;

/// Something that moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Clip {
    /// Soft pictures with grain that is new in every frame, over which the
    /// camera pans and zooms slowly, and a cut every second.
    Film,
    /// A detailed world that goes by at 15 pixels a frame, pillars in front
    /// of it that go by faster, and what a game writes over it, which stands
    /// still.
    Game,
    /// Letters of thin strokes that scroll by at three pixels a frame, and
    /// turn a page every second.
    Text,
}

impl Clip {
    pub(super) const ALL: [Self; 3] = [Self::Film, Self::Game, Self::Text];

    /// The pixels of frame `index`, blue, green, red and a byte that says
    /// nothing, of a picture of `size`. Everything moves as fast at any
    /// `frame_rate`, so that at a higher one it moves less from one frame to
    /// the next.
    pub(super) fn pixels(self, size: Size, index: u32, frame_rate: u32) -> Vec<u8> {
        let [width, height] = [size.width, size.height].map(|side| usize::try_from(side).unwrap());
        // Made before the threads are, which would each wait for it.
        let world = world();
        let moment = Moment {
            index,
            time: f64::from(index) * f64::from(SCENE) / f64::from(frame_rate),
        };
        let mut pixels = vec![0; width * height * 4];
        let rows = height.div_ceil(thread::available_parallelism().map_or(1, usize::from));
        thread::scope(|threads| {
            for (part, pixels) in pixels.chunks_mut(rows * width * 4).enumerate() {
                threads.spawn(move || {
                    for (row, pixels) in pixels.chunks_exact_mut(width * 4).enumerate() {
                        let y = part * rows + row;
                        for (x, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let colour = self.colour(world, x, y, (width, height), moment);
                            pixel[..3].copy_from_slice(&colour);
                        }
                    }
                });
            }
        });
        pixels
    }

    fn colour(
        self,
        world: &[[u8; 3]],
        x: usize,
        y: usize,
        (width, height): (usize, usize),
        Moment { index, time }: Moment,
    ) -> [u8; 3] {
        let (left, top) = (real(x), real(y));
        let scene = (time / f64::from(SCENE)) as u32;
        match self {
            Self::Film => {
                let since = time % f64::from(SCENE);
                let zoom = 0.4 + since * 0.0008;
                let begins = f64::from(scene * 311);
                let sampled = sample(
                    world,
                    begins + left * zoom + since * 1.3,
                    begins * 1.7 + top * zoom + since * 0.35,
                );
                let grain = i32::from(hash(x, y, index).to_le_bytes()[0] % 13) - 6;
                sampled.map(|value| shifted(value, grain))
            }
            Self::Game => {
                let is_written = y > height - 60 && x > 40 && x < width / 3;
                if is_written && is_stroke(x / 2, y / 2) {
                    return [235; 3];
                }
                let pillar = left + time * 27.0;
                if pillar.rem_euclid(700.0) < 90.0 {
                    return sample(world, pillar * 1.5, top * 1.5).map(|value| value / 2);
                }
                let sway = (time / 20.0).sin() * 40.0;
                // The nearer the ground, the faster it goes by.
                let near = 0.6 + top / real(height);
                sample(
                    world,
                    left * near + time * 15.25 * near,
                    top * near + sway + real(SIDE),
                )
            }
            Self::Text => {
                let page = usize::try_from(scene).unwrap() * height;
                let row = y + page + (3.0 * time) as usize;
                let is_margin = x < 60 || x + 60 > width;
                if !is_margin && is_stroke(x, row) {
                    // Words in colours, as an editor has them.
                    match hash(x / 48, row / 16, 5) % 4 {
                        0 => [40, 30, 30],
                        1 => [190, 60, 20],
                        2 => [30, 110, 20],
                        _ => [30, 20, 180],
                    }
                } else {
                    [250, 252, 252]
                }
            }
        }
    }
}

/// When a frame is.
#[derive(Clone, Copy)]
struct Moment {
    /// How many came before it.
    index: u32,
    /// Sixtieths of a second since the first.
    time: f64,
}

/// A picture with something of every size in it, as those of the world have:
/// large shapes, edges, and fine detail over them.
fn world() -> &'static [[u8; 3]] {
    static WORLD: OnceLock<Vec<[u8; 3]>> = OnceLock::new();
    WORLD.get_or_init(|| {
        let at = |x: usize, y: usize| -> [u8; 3] {
            // Cells with edges, each of a colour of its own.
            let bent = 12.0 * (real(y) * TAU / 128.0).sin();
            let cell = |place: f64| (place.rem_euclid(real(SIDE)) / 64.0) as usize;
            let tile = hash(cell(real(x) + bent), cell(real(y)), 7).to_le_bytes();
            // Smooth in some cells, as a wall is, and rough in others, as
            // leaves are.
            let roughness = f64::from(tile[3]) / 128.0;
            let rough: f64 = [(256, 60.0), (64, 34.0), (16, 30.0), (4, 40.0), (2, 45.0)]
                .iter()
                .map(|&(size, weight)| (soft(x, y, size) - 0.5) * weight * roughness)
                .sum();
            [0, 1, 2].map(|part| {
                let base = 70.0 + f64::from(tile[part]) * 0.4;
                (base + rough).clamp(0.0, 255.0) as u8
            })
        };
        (0..SIDE * SIDE)
            .map(|place| at(place % SIDE, place / SIDE))
            .collect()
    })
}

/// Noise that changes smoothly from one point of a grid of `size` pixels to
/// the next, from 0 to 1.
fn soft(x: usize, y: usize, size: usize) -> f64 {
    let points = SIDE / size;
    let (column, row) = (x / size, y / size);
    let (right, down) = (real(x % size) / real(size), real(y % size) / real(size));
    let point = |column: usize, row: usize| {
        let seed = u32::try_from(size).unwrap();
        f64::from(hash(column % points, row % points, seed) & 0xFFFF) / 65_535.0
    };
    let above = point(column, row) * (1.0 - right) + point(column + 1, row) * right;
    let below = point(column, row + 1) * (1.0 - right) + point(column + 1, row + 1) * right;
    above * (1.0 - down) + below * down
}

/// The colour of `world` between its pixels.
fn sample(world: &[[u8; 3]], x: f64, y: f64) -> [u8; 3] {
    let (left, top) = (x.floor(), y.floor());
    let (right, down) = (x - left, y - top);
    let (column, row) = (left as usize, top as usize);
    let at = |column: usize, row: usize| world[row % SIDE * SIDE + column % SIDE];
    let corners = [
        (at(column, row), (1.0 - right) * (1.0 - down)),
        (at(column + 1, row), right * (1.0 - down)),
        (at(column, row + 1), (1.0 - right) * down),
        (at(column + 1, row + 1), right * down),
    ];
    [0, 1, 2].map(|part| {
        let sum: f64 = corners
            .iter()
            .map(|(colour, weight)| f64::from(colour[part]) * weight)
            .sum();
        sum.round() as u8
    })
}

/// Whether a pixel is part of a letter: strokes a pixel wide, in cells of 8
/// by 16 pixels, some of which are empty.
fn is_stroke(x: usize, y: usize) -> bool {
    let (column, row) = (x % 8, y % 16);
    let letter = hash(x / 8, y / 16, 3);
    if letter.is_multiple_of(6) || column >= 6 || !(3..13).contains(&row) {
        return false;
    }
    let [upright, across, slanted, _] = letter.to_le_bytes();
    column == usize::from(upright % 6)
        || row == 3 + usize::from(across % 10)
        || row == 3 + usize::from(across / 10 % 10)
        || (slanted.is_multiple_of(2) && row - 3 == column + usize::from(slanted % 4))
}

fn shifted(value: u8, by: i32) -> u8 {
    u8::try_from((i32::from(value) + by).clamp(0, 255)).unwrap()
}

fn real(place: usize) -> f64 {
    f64::from(u32::try_from(place).unwrap())
}

/// A number that looks like chance, the same for the same three.
fn hash(x: usize, y: usize, seed: u32) -> u32 {
    let [x, y] = [x, y].map(|place| u32::try_from(place).unwrap());
    let mut state = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE35));
    state ^= state >> 15;
    state = state.wrapping_mul(0x2C1B_3C6D);
    state ^= state >> 12;
    state = state.wrapping_mul(0x297A_2D39);
    state ^ state >> 15
}

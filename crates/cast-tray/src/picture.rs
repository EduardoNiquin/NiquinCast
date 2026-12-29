//! The picture of the icon, drawn in the size that a desktop wants.
//!
//! It is that of `packaging/icon/niquincast.svg`, which is three shapes. A
//! desktop is given its pixels, because a name alone would not say whether
//! somebody is there.

/// The side of the drawing.
const SIDE: f32 = 64.0;

/// A colour, from 0 to 255.
type Colour = [f32; 3];

const GROUND: Colour = [29.0, 95.0, 174.0];
const STREAM: Colour = [127.0, 212.0, 255.0];
const COMPUTER: Colour = [255.0, 255.0, 255.0];
/// The dot that says that somebody is there, and what sets it off.
const DOT: Colour = [255.0, 138.0, 0.0];
const AROUND_DOT: Colour = [20.0, 24.0, 30.0];

/// A picture of `size` by `size` pixels: red, green, blue and how opaque it
/// is, a byte each, row after row. With a dot if somebody `is_watched`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "an icon is some dozens of pixels wide, and a colour is from 0 to 255"
)]
pub(crate) fn drawn(size: u16, is_watched: bool) -> Vec<u8> {
    let scale = f32::from(size) / SIDE;
    let mut pixels = Vec::with_capacity(4 * usize::from(size) * usize::from(size));
    for y in 0..size {
        for x in 0..size {
            let at = ((f32::from(x) + 0.5) / scale, (f32::from(y) + 0.5) / scale);
            let mut colour = [0.0; 3];
            let mut opaque = 0.0;
            // How far outside of each shape this is, in the order they are
            // drawn over one another.
            let shapes = [
                (ground(at), GROUND),
                (stroke(at, (20.0, 18.0), (44.0, 46.0), 8.5), STREAM),
                (stroke(at, (20.0, 16.0), (20.0, 48.0), 8.0), COMPUTER),
                (stroke(at, (44.0, 16.0), (44.0, 48.0), 8.0), COMPUTER),
            ];
            let dot = [(disc(at, 18.0), AROUND_DOT), (disc(at, 14.0), DOT)];
            let dot = dot.into_iter().filter(|_| is_watched);
            for (outside, over) in shapes.into_iter().chain(dot) {
                // Half a pixel on either side of the edge is in between.
                let covered = (0.5 - outside * scale).clamp(0.0, 1.0);
                let total = covered + opaque * (1.0 - covered);
                if total > 0.0 {
                    for (under, over) in colour.iter_mut().zip(over) {
                        *under = (over * covered + *under * opaque * (1.0 - covered)) / total;
                    }
                }
                opaque = total;
            }
            pixels.extend(colour.map(|part: f32| part.round() as u8));
            pixels.push((opaque * 255.0).round() as u8);
        }
    }
    pixels
}

/// How far `at` is outside of the ground, a square with round corners.
fn ground((x, y): (f32, f32)) -> f32 {
    const HALF: f32 = 28.0;
    const CORNER: f32 = 13.0;
    let beyond = |at: f32| (at - SIDE / 2.0).abs() - (HALF - CORNER);
    let (x, y) = (beyond(x), beyond(y));
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - CORNER
}

/// How far `at` is outside of a stroke `width` wide with round ends.
fn stroke(at: (f32, f32), from: (f32, f32), to: (f32, f32), width: f32) -> f32 {
    let along = (to.0 - from.0, to.1 - from.1);
    let away = (at.0 - from.0, at.1 - from.1);
    let length = along.0 * along.0 + along.1 * along.1;
    let part = ((away.0 * along.0 + away.1 * along.1) / length).clamp(0.0, 1.0);
    (away.0 - part * along.0).hypot(away.1 - part * along.1) - width / 2.0
}

/// How far `at` is outside of the disc of the dot, in the corner below.
fn disc((x, y): (f32, f32), radius: f32) -> f32 {
    const CENTER: f32 = 46.0;
    (x - CENTER).hypot(y - CENTER) - radius
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_icon_of_the_program() {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/icon/niquincast.png"
        );
        let icon = image::open(file).unwrap().to_rgba8();
        assert_eq!(icon.dimensions(), (256, 256));

        let drawn = drawn(256, false);

        // The edges are smoothed otherwise by whoever draws them.
        let differ = |(one, other): (&[u8], &[u8])| {
            // What is not seen has no colour.
            let seen = |pixel: &[u8]| {
                let opaque = u32::from(pixel[3]);
                [0, 1, 2, 3].map(|part| u32::from(pixel[part]) * opaque / 255)
            };
            let parts = seen(one).into_iter().zip(seen(other));
            parts
                .into_iter()
                .any(|(one, other)| one.abs_diff(other) > 40)
        };
        let pixels = icon.as_raw().chunks(4).zip(drawn.chunks(4));
        let different = pixels.filter(|&pair| differ(pair)).count();
        assert!(different < 256 * 256 / 500, "{different} pixels differ");
    }

    #[test]
    fn somebody_who_is_there_is_seen_in_the_smallest_of_them() {
        let [alone, watched] = [false, true].map(|is_watched| drawn(16, is_watched));

        assert_eq!(alone.len(), 16 * 16 * 4);
        let pixels = alone.chunks(4).zip(watched.chunks(4));
        let changed = pixels.filter(|(one, other)| one != other).count();
        assert!(changed > 16 * 16 / 5, "{changed} pixels change");
        let is_dot = |pixel: &&[u8]| pixel[0] > 240 && pixel[2] < 40;
        assert_eq!(alone.chunks(4).filter(is_dot).count(), 0);
        assert!(watched.chunks(4).filter(is_dot).count() >= 16);
    }
}

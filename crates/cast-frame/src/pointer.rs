//! The pointer of the machine a picture is of, where it is no part of the
//! picture.

use std::fmt;
use std::sync::Arc;

use crate::{Place, Size};

/// Bytes of a pixel: red, green, blue and alpha.
const PIXEL: usize = 4;

/// What there is to say of a pointer that is no part of the picture.
///
/// Nothing is said of one that is drawn into the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PointerNews {
    /// There is none to be seen over the picture: a program has hidden it,
    /// or it is somewhere else. Not every desktop says which.
    Unseen,
    /// A program has hidden it, and moving it does not bring it back: it is
    /// held where it is, as games do, until it is said to be at a place.
    /// Only those who can move it are told so: it takes a move to know.
    Held,
    /// There is one to be seen, and it looks like this from now on.
    Looks(PointerShape),
    /// It is to be seen at this place in the picture. That is said again of
    /// one that was not seen, also where it was before.
    At(Place),
    /// It is where the one who is told has moved it. Only those who can move
    /// it are told so: a source of pictures does not know who did.
    Following,
}

/// What a pointer looks like. A clone shares its pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct PointerShape {
    size: Size,
    hotspot: (u32, u32),
    pixels: Arc<[u8]>,
}

impl PointerShape {
    /// The most pixels a side has: four times as many as a pointer mostly
    /// has on a desktop that is not scaled.
    pub const MOST_SIDE: u32 = 128;

    /// A shape of `size` that points with the pixel at `hotspot`, counted
    /// from its left and top edges. Its `pixels` are red, green, blue and
    /// alpha, a byte each, the colours not multiplied by alpha, in rows from
    /// top to bottom with nothing between them.
    ///
    /// None when the size is empty or beyond [`MOST_SIDE`](Self::MOST_SIDE),
    /// when the hotspot is outside of it, or when there are not as many
    /// pixels.
    #[must_use]
    pub fn new(size: Size, hotspot: (u32, u32), pixels: Vec<u8>) -> Option<Self> {
        let fits = |side: u32| (1..=Self::MOST_SIDE).contains(&side);
        let is_inside = hotspot.0 < size.width && hotspot.1 < size.height;
        let is_whole = pixels.len() == length(size);
        (fits(size.width) && fits(size.height) && is_inside && is_whole).then(|| Self {
            size,
            hotspot,
            pixels: pixels.into(),
        })
    }

    /// The same, of a shape that may be larger than one can be: it is then
    /// shrunk to what it can be.
    #[must_use]
    pub fn shrunk(size: Size, hotspot: (u32, u32), pixels: Vec<u8>) -> Option<Self> {
        let largest = size.width.max(size.height);
        if largest <= Self::MOST_SIDE {
            return Self::new(size, hotspot, pixels);
        }
        if pixels.len() != length(size) {
            return None;
        }
        let shrink = |side: u32| proportion(side, largest, Self::MOST_SIDE).max(1);
        let to = Size::new(shrink(size.width), shrink(size.height));
        Self::new(to, moved(hotspot, size, to), resampled(&pixels, size, to))
    }

    /// How large it is, in pixels.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The pixel it points with, from its left and top edges.
    #[must_use]
    pub const fn hotspot(&self) -> (u32, u32) {
        self.hotspot
    }

    /// Its pixels, as [`new`](Self::new) takes them.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// How large it is `factor` times as large, as far as a shape can be that
    /// small or large.
    #[must_use]
    pub fn scaled_size(&self, factor: f32) -> Size {
        let most = f64::from(Self::MOST_SIDE);
        let largest = f64::from(self.size.width.max(self.size.height));
        let factor = f64::from(factor).min(most / largest);
        Size::new(
            side(f64::from(self.size.width) * factor),
            side(f64::from(self.size.height) * factor),
        )
    }

    /// The same shape, of the [`scaled_size`](Self::scaled_size) for
    /// `factor`.
    #[must_use]
    pub fn scaled(&self, factor: f32) -> Self {
        let to = self.scaled_size(factor);
        if to == self.size {
            return self.clone();
        }
        Self {
            size: to,
            hotspot: moved(self.hotspot, self.size, to),
            pixels: resampled(&self.pixels, self.size, to).into(),
        }
    }
}

impl fmt::Debug for PointerShape {
    /// Leaves its pixels out, of which there are thousands.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PointerShape")
            .field("size", &self.size)
            .field("hotspot", &self.hotspot)
            .finish_non_exhaustive()
    }
}

/// The newest there is to say of a pointer, until somebody asks: how it
/// looks and where it is each replace what was said of it before, and one
/// that is not seen is at no place.
#[derive(Debug, Default)]
pub struct UntoldPointer {
    /// That it is unseen or held, or how it looks.
    look: Option<PointerNews>,
    /// Where it is.
    place: Option<PointerNews>,
}

impl UntoldPointer {
    /// Adds `news`, in place of what they make old.
    pub fn add(&mut self, news: PointerNews) {
        match news {
            place @ (PointerNews::At(_) | PointerNews::Following) => self.place = Some(place),
            look @ PointerNews::Looks(_) => self.look = Some(look),
            unseen @ (PointerNews::Unseen | PointerNews::Held) => {
                self.look = Some(unseen);
                self.place = None;
            }
        }
    }

    /// Takes what is to be told next: how it looks before where it is.
    pub fn take(&mut self) -> Option<PointerNews> {
        self.look.take().or_else(|| self.place.take())
    }

    /// Whether there is nothing to tell.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.look.is_none() && self.place.is_none()
    }
}

/// Bytes of the pixels of a shape of `size`, which is a small one.
fn length(size: Size) -> usize {
    let count = |pixels: u32| usize::try_from(pixels).unwrap_or(usize::MAX);
    count(size.width)
        .saturating_mul(count(size.height))
        .saturating_mul(PIXEL)
}

/// A side of `length` pixels, in whole ones, of which it has one at least.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "what is cast is a whole number from one to the most a side has"
)]
fn side(length: f64) -> u32 {
    length
        .round()
        .clamp(1.0, f64::from(PointerShape::MOST_SIDE)) as u32
}

/// The pixel that shows, in a picture of `to`, what the one at `hotspot`
/// shows in the same one of `from`.
fn moved(hotspot: (u32, u32), from: Size, to: Size) -> (u32, u32) {
    let along = |at: u32, from: u32, to: u32| proportion(at, from, to).min(to - 1);
    (
        along(hotspot.0, from.width, to.width),
        along(hotspot.1, from.height, to.height),
    )
}

/// What `part` of `from` is of `to`, in whole ones.
fn proportion(part: u32, from: u32, to: u32) -> u32 {
    let of_to = u64::from(part) * u64::from(to) / u64::from(from);
    u32::try_from(of_to).unwrap_or(u32::MAX)
}

/// `pixels` of a picture of `from`, as one of `to`: each pixel is the
/// average of what it covers.
///
/// A colour counts by how opaque it is, so that the edge of a shape does not
/// take on the colour, mostly black, of the pixels nobody sees beside it.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an average of bytes is a byte"
)]
fn resampled(pixels: &[u8], from: Size, to: Size) -> Vec<u8> {
    let rows = coverage(from.height, to.height);
    let columns = coverage(from.width, to.width);
    let stride = length(Size::new(from.width, 1));

    let mut resampled = Vec::with_capacity(length(to));
    for row in &rows {
        for column in &columns {
            let mut colour = [0.0; 3];
            let (mut alpha, mut covered) = (0.0, 0.0);
            for &(y, height) in row {
                for &(x, width) in column {
                    let start = y * stride + x * PIXEL;
                    let area = height * width;
                    let opaque = area * f64::from(pixels[start + 3]);
                    for (sum, &part) in colour.iter_mut().zip(&pixels[start..start + 3]) {
                        *sum += opaque * f64::from(part);
                    }
                    alpha += opaque;
                    covered += area;
                }
            }
            let seen = if alpha > 0.0 { alpha } else { 1.0 };
            resampled.extend(colour.map(|sum| (sum / seen).round() as u8));
            resampled.push((alpha / covered).round() as u8);
        }
    }
    resampled
}

/// For each of `to` pixels along a side, which of the `from` pixels of the
/// same side it covers, and how much of each.
fn coverage(from: u32, to: u32) -> Vec<Vec<(usize, f64)>> {
    let step = f64::from(from) / f64::from(to);
    (0..to)
        .map(|pixel| {
            let start = f64::from(pixel) * step;
            let end = start + step;
            (0..from)
                .map(|source| {
                    let left = f64::from(source).max(start);
                    let right = (f64::from(source) + 1.0).min(end);
                    (source, right - left)
                })
                // What rounding leaves of a pixel next to it is none of it.
                .filter(|(_, part)| *part > 1e-9)
                .filter_map(|(source, part)| Some((usize::try_from(source).ok()?, part)))
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// A shape of rows of pixels, that points with the one at `hotspot`.
    fn shape<const W: usize>(rows: &[[[u8; 4]; W]], hotspot: (u32, u32)) -> PointerShape {
        let size = Size::new(
            u32::try_from(W).unwrap(),
            u32::try_from(rows.len()).unwrap(),
        );
        let pixels = rows.as_flattened().as_flattened().to_vec();
        PointerShape::new(size, hotspot, pixels).unwrap()
    }

    #[test]
    fn a_shape_is_made_of_its_pixels_and_points_with_one_of_them() {
        let most = PointerShape::MOST_SIDE;
        let blank = |width, height| vec![0; length(Size::new(width, height))];
        let new = |width, height, hotspot, pixels| {
            PointerShape::new(Size::new(width, height), hotspot, pixels).is_some()
        };

        assert!(new(2, 3, (1, 2), blank(2, 3)));
        assert!(new(most, most, (0, 0), blank(most, most)));

        assert!(!new(2, 3, (2, 0), blank(2, 3)), "it points beside itself");
        assert!(!new(2, 3, (0, 3), blank(2, 3)), "it points below itself");
        assert!(!new(2, 3, (0, 0), blank(2, 2)), "a row is missing");
        assert!(!new(0, 3, (0, 0), blank(0, 3)), "it is empty");
        assert!(!new(most + 1, 1, (0, 0), blank(most + 1, 1)));
    }

    #[test]
    fn a_shape_that_is_too_large_is_shrunk_and_still_points_with_the_same_part() {
        // Twice as wide as it may be, and left as it is once it fits.
        let size = Size::new(2 * PointerShape::MOST_SIDE, 64);
        let pixels = RED.repeat(length(size) / PIXEL);

        let shrunk = PointerShape::shrunk(size, (100, 32), pixels.clone()).unwrap();

        assert_eq!(shrunk.size(), Size::new(PointerShape::MOST_SIDE, 32));
        assert_eq!(shrunk.hotspot(), (50, 16));
        assert!(shrunk.pixels().chunks(PIXEL).all(|pixel| pixel == RED));
        assert!(PointerShape::shrunk(size, (0, 0), vec![0; 3]).is_none());
        let small = Size::new(64, 64);
        let fits = PointerShape::shrunk(small, (5, 6), pixels[..length(small)].to_vec());
        assert_eq!(fits.unwrap().size(), small);
    }

    #[test]
    fn half_a_shape_is_the_average_of_what_each_pixel_covers() {
        let whole = shape(
            &[
                [RED, RED, BLUE, BLUE],
                [RED, RED, BLUE, BLUE],
                [RED, BLUE, CLEAR, CLEAR],
                [RED, BLUE, CLEAR, CLEAR],
            ],
            (3, 1),
        );

        let half = whole.scaled(0.5);

        assert_eq!(half.size(), Size::new(2, 2));
        assert_eq!(half.hotspot(), (1, 0));
        let expected = [RED, BLUE, [128, 0, 128, 255], CLEAR].concat();
        assert_eq!(half.pixels(), expected);
    }

    #[test]
    fn the_edge_of_a_shape_keeps_its_colour() {
        // Half of the pixel is red and half is nothing: it is half as
        // opaque, and as red as before.
        let edge = shape(&[[RED, CLEAR]], (0, 0)).scaled(0.5);

        assert_eq!(edge.pixels(), [255, 0, 0, 128]);
    }

    #[test]
    fn a_shape_made_larger_has_the_same_parts() {
        let shape = shape(&[[RED, BLUE]], (1, 0));

        let larger = shape.scaled(2.0);

        assert_eq!(larger.size(), Size::new(4, 2));
        assert_eq!(larger.hotspot(), (2, 0));
        let row = [RED, RED, BLUE, BLUE].concat();
        assert_eq!(larger.pixels(), row.repeat(2));
        assert_eq!(shape.scaled(1.0), shape);
    }

    #[test]
    fn a_shape_is_never_scaled_to_nothing_or_beyond_what_it_can_be() {
        let shape = shape(
            &[[RED, BLUE], [RED, BLUE], [RED, BLUE], [RED, BLUE]],
            (0, 3),
        );

        assert_eq!(shape.scaled(0.001).size(), Size::new(1, 1));
        let largest = shape.scaled(1_000.0);
        assert_eq!(largest.size(), Size::new(64, PointerShape::MOST_SIDE));
        assert!(largest.hotspot().1 < largest.size().height);
    }

    #[test]
    fn only_the_newest_of_what_is_untold_is_told_its_look_first() {
        let at = |x| PointerNews::At(Place { x, y: 0 });
        let looks = PointerNews::Looks(shape(&[[RED]], (0, 0)));
        let mut untold = UntoldPointer::default();
        assert!(untold.is_empty());

        for news in [PointerNews::Unseen, at(1), looks.clone(), at(2)] {
            untold.add(news);
        }

        assert_eq!(untold.take(), Some(looks));
        assert!(!untold.is_empty());
        assert_eq!(untold.take(), Some(at(2)));
        assert_eq!(untold.take(), None);
        assert!(untold.is_empty());
    }

    #[test]
    fn a_pointer_that_is_seen_no_more_is_not_told_to_be_somewhere() {
        for unseen in [PointerNews::Unseen, PointerNews::Held] {
            let mut untold = UntoldPointer::default();

            untold.add(PointerNews::At(Place { x: 1, y: 0 }));
            untold.add(unseen.clone());

            assert_eq!(untold.take(), Some(unseen));
            assert_eq!(untold.take(), None);
        }
    }
}

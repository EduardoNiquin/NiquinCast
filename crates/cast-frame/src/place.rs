//! Where in a picture something is, whatever size the picture is shown at.

use crate::Size;

/// Into how many parts a side of a picture is divided.
const PARTS: f64 = 65_536.0;

/// A place in a picture, as shares of its width and height: how many of
/// 65,536 parts lie to the left of it and above it. Every place there is
/// lies in the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Parts of the width, from the left edge.
    pub x: u16,
    /// Parts of the height, from the top edge.
    pub y: u16,
}

impl Place {
    /// The place `x` pixels from the left edge and `y` from the top edge of
    /// a picture of `size`, or none when that is outside it.
    #[must_use]
    pub fn at(x: f64, y: f64, size: Size) -> Option<Self> {
        Some(Self {
            x: share(x, size.width)?,
            y: share(y, size.height)?,
        })
    }

    /// The place in a picture of `size` that is nearest to `x` pixels from
    /// the left edge and `y` from the top edge: the one there, or one at an
    /// edge of the picture. None when the picture is empty.
    #[must_use]
    pub fn nearest(x: f64, y: f64, size: Size) -> Option<Self> {
        let last = |side: u32| f64::from(side.saturating_sub(1));
        let x = x.max(0.0).min(last(size.width));
        let y = y.max(0.0).min(last(size.height));
        Self::at(x, y, size)
    }

    /// How many pixels this place is from the left and from the top edge of
    /// a picture of `size`.
    ///
    /// In a picture of the size it was made for, of up to 65,536 pixels a
    /// side, it lies in the pixel it was made from.
    #[must_use]
    pub fn within(self, size: Size) -> (f64, f64) {
        let pixels = |share: u16, side: u32| f64::from(share) * f64::from(side) / PARTS;
        (pixels(self.x, size.width), pixels(self.y, size.height))
    }
}

/// `pixels` as a share of `side`, or none when they are outside it.
///
/// Rounded up: rounded down, the edge between two pixels would become a
/// place in the one before it.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "what is cast is a whole number between zero and the largest there is"
)]
fn share(pixels: f64, side: u32) -> Option<u16> {
    let side = f64::from(side);
    let inside = pixels >= 0.0 && pixels < side;
    inside.then(|| (pixels * PARTS / side).ceil().min(f64::from(u16::MAX)) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_lies_in_the_pixel_it_was_made_from() {
        for side in [1, 90, 720, 1_080, 1_366, 1_440, 1_920, 2_560, 3_840, 7_680] {
            let size = Size::new(side, side);
            for pixel in (0..side).map(f64::from) {
                // At its edge, inside it, and close to the next one.
                for x in [pixel, pixel + 0.5, pixel + 0.85] {
                    let (back, _) = Place::at(x, 0.0, size).unwrap().within(size);

                    assert!(
                        back >= pixel && back < pixel + 1.0,
                        "{x} of {side} came back as {back}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_place_is_the_same_part_of_a_picture_of_any_size() {
        let place = Place::at(480.0, 540.0, Size::new(1_920, 1_080)).unwrap();

        assert_eq!(
            place,
            Place {
                x: 16_384,
                y: 32_768
            }
        );
        assert_eq!(place.within(Size::new(2_560, 1_440)), (640.0, 720.0));
    }

    #[test]
    fn what_is_outside_a_picture_is_no_place_in_it() {
        let size = Size::new(1_920, 1_080);

        for (x, y) in [
            (-0.1, 5.0),
            (1_920.0, 5.0),
            (5.0, -1.0),
            (5.0, 1_080.0),
            (f64::NAN, 5.0),
        ] {
            assert_eq!(Place::at(x, y, size), None, "{x}, {y}");
        }
        assert_eq!(Place::at(0.0, 0.0, Size::new(0, 0)), None);
    }

    #[test]
    fn the_nearest_place_to_what_is_outside_a_picture_is_at_its_edge() {
        let size = Size::new(1_920, 1_080);
        let last = Place::at(1_919.0, 1_079.0, size);

        for (x, y, expected) in [
            (-5.0, 540.0, Place::at(0.0, 540.0, size)),
            (960.0, -0.1, Place::at(960.0, 0.0, size)),
            (5_000.0, 1_080.0, last),
            (12.0, 34.0, Place::at(12.0, 34.0, size)),
        ] {
            assert!(expected.is_some());
            assert_eq!(Place::nearest(x, y, size), expected, "{x}, {y}");
        }
        assert_eq!(Place::nearest(0.0, 0.0, Size::new(0, 0)), None);
    }
}

//! Where the points of a desktop are for `SendInput`.

use cast_frame::{Place, Size};

use crate::Point;

/// The smallest rectangle that all displays of a desktop fit in, in their
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WholeDesktop {
    /// Its left edge, from that of the primary display. Below zero when a
    /// display stands to the left of it.
    pub(super) x: i32,
    /// The same of its top edge.
    pub(super) y: i32,
    pub(super) size: Size,
}

impl WholeDesktop {
    /// Where `point` is, as shares of the whole: the nearest pixel there is.
    /// None on a desktop without displays.
    ///
    /// Windows takes 65,536 parts of each side and rounds down to a pixel,
    /// so the shares are rounded up, as those of a [`Place`] are. Zero is
    /// never said: some versions of Windows do not move the pointer there,
    /// as Chromium found out, and one part is less than any pixel.
    pub(super) fn place_of(self, point: Point) -> Option<Place> {
        let from = |edge: i32, at: f32| f64::from(at).floor() - f64::from(edge);
        let place = Place::nearest(from(self.x, point.x), from(self.y, point.y), self.size)?;
        Some(Place {
            x: place.x.max(1),
            y: place.y.max(1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixel that Windows makes of a share of a side. Its documentation
    /// has 65,535 as the last pixel, and programs that measured it found
    /// that it divides by 65,536: both have to lead to the same one.
    fn pixels(share: u16, side: u32) -> [u32; 2] {
        [65_536, 65_535].map(|parts| {
            let pixel = u64::from(share) * u64::from(side) / parts;
            u32::try_from(pixel).unwrap()
        })
    }

    #[test]
    #[allow(
        clippy::cast_precision_loss,
        reason = "no pixel here is beyond what a float counts exactly"
    )]
    fn every_pixel_of_a_desktop_is_reached() {
        for side in [1_u32, 768, 1_080, 1_366, 1_920, 3_640, 5_760, 7_680, 15_360] {
            let desktop = WholeDesktop {
                x: -700,
                y: 40,
                size: Size::new(side, side),
            };
            for pixel in 0..side {
                // At its edge, and close to the next one.
                for part in [0.0, 0.9] {
                    let at = pixel as f32 + part;
                    let point = Point {
                        x: at - 700.0,
                        y: at + 40.0,
                    };

                    let place = desktop.place_of(point).unwrap();

                    assert_ne!(place.x, 0);
                    assert_eq!(pixels(place.x, side), [pixel; 2], "{at} of {side}");
                    assert_eq!(place.x, place.y);
                }
            }
        }
    }

    #[test]
    fn a_point_beside_every_display_is_at_the_edge_of_the_desktop() {
        let desktop = WholeDesktop {
            x: -1_920,
            y: 0,
            size: Size::new(4_480, 1_440),
        };
        let place = desktop.place_of(Point {
            x: -5_000.0,
            y: 9_000.0,
        });

        let Place { x, y } = place.unwrap();

        assert_eq!(pixels(x, 4_480), [0; 2]);
        assert_eq!(pixels(y, 1_440), [1_439; 2]);
    }

    #[test]
    fn a_desktop_without_displays_has_no_places() {
        let desktop = WholeDesktop {
            x: 0,
            y: 0,
            size: Size::new(0, 0),
        };

        assert_eq!(desktop.place_of(Point { x: 0.0, y: 0.0 }), None);
    }
}

//! What a desktop says of its pointer, made into news: only what is new is
//! told, and all of it to begin with.

use cast_frame::{Place, PointerNews, PointerShape, Size};

/// What was last made known of a pointer.
#[derive(Debug, Default)]
pub(super) struct Told {
    look: Option<PointerNews>,
    /// Its place, while it is to be seen.
    place: Option<Place>,
}

impl Told {
    /// What there is to tell of a pointer that is `seen` with a shape, and
    /// points at a pixel of a picture of `size`, or that is not seen.
    ///
    /// One that points beside the picture, and reaches into it, is at the
    /// edge of it.
    pub(super) fn news(
        &mut self,
        seen: Option<(&PointerShape, (i32, i32))>,
        size: Size,
    ) -> Vec<PointerNews> {
        let look = seen.map_or(PointerNews::Unseen, |(shape, _)| {
            PointerNews::Looks(shape.clone())
        });
        let look = (self.look.as_ref() != Some(&look)).then_some(look);
        if let Some(look) = &look {
            self.look = Some(look.clone());
        }

        let place = seen.and_then(|(_, (x, y))| Place::nearest(x.into(), y.into(), size));
        let is_new = place != self.place;
        self.place = place;
        let place = place.filter(|_| is_new).map(PointerNews::At);
        look.into_iter().chain(place).collect()
    }
}

/// Whether nothing is to be seen of a pointer with these `pixels`, whose
/// fourth byte says how opaque each is. Programs hide a pointer that way too.
pub(super) fn is_blank(pixels: &[u8]) -> bool {
    pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Size = Size::new(200, 100);

    fn shape(shade: u8) -> PointerShape {
        PointerShape::new(Size::new(1, 1), (0, 0), vec![shade, 0, 0, 255]).unwrap()
    }

    fn at(x: f64, y: f64) -> PointerNews {
        PointerNews::At(Place::at(x, y, PICTURE).unwrap())
    }

    #[test]
    fn all_is_told_to_begin_with_and_then_what_is_new() {
        let (arrow, bar) = (shape(1), shape(2));
        let looks = |shape: &PointerShape| PointerNews::Looks(shape.clone());
        let mut told = Told::default();

        for (seen, expected) in [
            (None, vec![PointerNews::Unseen]),
            (None, vec![]),
            (Some((&arrow, (5, 6))), vec![looks(&arrow), at(5.0, 6.0)]),
            (Some((&arrow, (5, 6))), vec![]),
            (Some((&bar, (5, 6))), vec![looks(&bar)]),
            (Some((&bar, (7, 6))), vec![at(7.0, 6.0)]),
            (None, vec![PointerNews::Unseen]),
            // Where it was before, too: nobody was told that it stayed.
            (Some((&bar, (7, 6))), vec![looks(&bar), at(7.0, 6.0)]),
            (Some((&bar, (-3, 100))), vec![at(0.0, 99.0)]),
        ] {
            assert_eq!(told.news(seen, PICTURE), expected, "{seen:?}");
        }
    }

    #[test]
    fn a_shape_with_a_pixel_to_be_seen_is_not_blank() {
        assert!(is_blank(&[]));
        assert!(is_blank(&[255, 255, 255, 0, 1, 2, 3, 0]));
        assert!(!is_blank(&[0, 0, 0, 0, 0, 0, 0, 1]));
    }
}

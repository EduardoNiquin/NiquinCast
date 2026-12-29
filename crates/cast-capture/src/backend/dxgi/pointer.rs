//! What Windows says of the pointer, made into what a client is told.
//!
//! Windows says it with the pictures of a display, or between them: where
//! the upper left corner of the pointer is, and how it is drawn once that
//! has changed. Both are in pixels of the display as its user sees it,
//! whatever its scale and however it is turned, as the pictures are once
//! they stand upright.

use cast_frame::{PointerNews, PointerShape, Size};

use super::shape::Drawing;
use crate::Region;
use crate::backend::pointer::{Told, is_blank};

/// What changed of the pointer.
#[derive(Debug, Clone, Default)]
pub(super) struct Update {
    /// Where its upper left corner is, if it lies over the picture. A
    /// pointer that is hidden, on another display, or drawn into the picture
    /// does not.
    pub(super) corner: Option<(i32, i32)>,
    /// How it is drawn, if that is new.
    pub(super) drawing: Option<Drawing>,
}

/// The pointer over a display, as far as Windows has told since the display
/// was asked for.
#[derive(Debug)]
pub(super) struct Pointer {
    corner: Option<(i32, i32)>,
    /// How it looks, or none if it is blank.
    shape: Option<PointerShape>,
    /// The pixel it points with, in the size Windows draws it.
    hotspot: (i32, i32),
    told: Told,
}

impl Pointer {
    pub(super) fn new() -> Self {
        Self {
            corner: None,
            // It may be said where it is before how it looks.
            shape: Some(clear()),
            hotspot: (0, 0),
            told: Told::default(),
        }
    }

    /// Learns from an `update`, if there is one, over a picture that is of
    /// `size` when it stands upright, and returns what is new.
    ///
    /// When it does not lie over the picture, `in_picture` is asked which
    /// pixel of the picture it points at all the same, if it is drawn into
    /// it. Such a pointer is told as one that is there and cannot be seen:
    /// the picture shows it already. Told as unseen, it would be taken for
    /// one that a program holds, once a move does not bring it back.
    pub(super) fn follow(
        &mut self,
        update: Option<Update>,
        size: Size,
        in_picture: impl FnOnce() -> Option<(i32, i32)>,
    ) -> Vec<PointerNews> {
        if let Some(update) = update {
            self.corner = update.corner;
            if let Some(drawing) = update.drawing {
                self.draw(&drawing);
            }
        }

        let drawn = clear();
        let seen = match self.corner {
            Some((x, y)) => {
                let (right, down) = self.hotspot;
                let points_at = (x.saturating_add(right), y.saturating_add(down));
                self.shape.as_ref().map(|shape| (shape, points_at))
            }
            None => in_picture().map(|points_at| (&drawn, points_at)),
        };
        self.told.news(seen, size)
    }

    /// Takes the looks of `drawing`. One that cannot be read changes nothing.
    fn draw(&mut self, drawing: &Drawing) {
        let size = drawing.shown();
        let shape = drawing.pixels().and_then(|pixels| {
            if is_blank(&pixels) {
                return Some(None);
            }
            let inside = |at: i32, side: u32| u32::try_from(at).unwrap_or(0).min(side - 1);
            let hotspot = (
                inside(drawing.hotspot.0, size.width),
                inside(drawing.hotspot.1, size.height),
            );
            PointerShape::shrunk(size, hotspot, pixels).map(Some)
        });
        tracing::debug!(
            kind = ?drawing.kind,
            ?size,
            hotspot = ?drawing.hotspot,
            is_read = shape.is_some(),
            "the pointer changed its look"
        );
        if let Some(shape) = shape {
            self.shape = shape;
            self.hotspot = drawing.hotspot;
        }
    }
}

/// The pixel of the picture of `region` that the place `(x, y)` of the
/// desktop is in, if it is there.
pub(super) fn within(region: Region, (x, y): (i32, i32)) -> Option<(i32, i32)> {
    let inside = |at: i32, edge: i32, side: u32| {
        let pixels = at.checked_sub(edge)?;
        let is_inside = u32::try_from(pixels).is_ok_and(|pixels| pixels < side);
        is_inside.then_some(pixels)
    };
    let Region { size, .. } = region;
    Some((
        inside(x, region.x, size.width)?,
        inside(y, region.y, size.height)?,
    ))
}

/// The looks of a pointer of which nothing is to be seen.
fn clear() -> PointerShape {
    PointerShape::new(Size::new(1, 1), (0, 0), vec![0; 4])
        .expect("a pixel that points with itself is a shape")
}

#[cfg(test)]
mod tests {
    use cast_frame::Place;

    use super::super::shape::Kind;
    use super::*;

    const PICTURE: Size = Size::new(200, 100);
    const WHITE: [u8; 4] = [255; 4];

    /// A pointer of `size`, all of it `pixel`.
    fn drawing(size: Size, hotspot: (i32, i32), pixel: [u8; 4]) -> Drawing {
        let pixels = usize::try_from(size.width * size.height).unwrap();
        Drawing {
            kind: Kind::Colour,
            size,
            pitch: size.width * 4,
            hotspot,
            bytes: pixel.repeat(pixels),
        }
    }

    fn there(corner: (i32, i32), drawing: Option<Drawing>) -> Update {
        Update {
            corner: Some(corner),
            drawing,
        }
    }

    /// What `pointer` tells of an `update`, when it is not drawn into the
    /// picture.
    fn told(pointer: &mut Pointer, update: Update) -> Vec<PointerNews> {
        pointer.follow(Some(update), PICTURE, || None)
    }

    fn at(x: f64, y: f64) -> PointerNews {
        PointerNews::At(Place::at(x, y, PICTURE).unwrap())
    }

    fn white(size: Size, hotspot: (u32, u32)) -> PointerNews {
        let pixels = usize::try_from(size.width * size.height).unwrap();
        PointerNews::Looks(PointerShape::new(size, hotspot, WHITE.repeat(pixels)).unwrap())
    }

    #[test]
    fn a_pointer_is_where_it_points_and_not_where_its_corner_is() {
        let mut pointer = Pointer::new();
        let size = Size::new(8, 4);

        let first = told(
            &mut pointer,
            there((50, 40), Some(drawing(size, (3, 2), WHITE))),
        );
        let moved = told(&mut pointer, there((-3, 98), None));
        let unchanged = pointer.follow(None, PICTURE, || None);

        assert_eq!(first, [white(size, (3, 2)), at(53.0, 42.0)]);
        assert_eq!(moved, [at(0.0, 99.0)]);
        assert_eq!(unchanged, []);
    }

    #[test]
    fn a_pointer_that_is_shrunk_is_still_where_it_points() {
        let mut pointer = Pointer::new();
        let large = drawing(Size::new(256, 256), (100, 60), WHITE);

        let news = told(&mut pointer, there((-10, 0), Some(large)));

        assert_eq!(news, [white(Size::new(128, 128), (50, 30)), at(90.0, 60.0)]);
    }

    #[test]
    fn a_pointer_that_is_hidden_or_blank_is_not_seen_and_comes_back_as_it_was() {
        let size = Size::new(2, 2);
        let mut pointer = Pointer::new();
        // Nothing said to begin with: there is none.
        assert_eq!(
            pointer.follow(None, PICTURE, || None),
            [PointerNews::Unseen]
        );
        told(
            &mut pointer,
            there((5, 5), Some(drawing(size, (0, 0), WHITE))),
        );

        assert_eq!(told(&mut pointer, Update::default()), [PointerNews::Unseen]);
        assert_eq!(told(&mut pointer, Update::default()), []);
        let back = told(&mut pointer, there((5, 5), None));
        assert_eq!(back, [white(size, (0, 0)), at(5.0, 5.0)]);

        let blank = drawing(size, (0, 0), [0; 4]);
        let hidden = pointer.follow(Some(there((5, 5), Some(blank))), PICTURE, || {
            panic!("it lies over the picture")
        });
        assert_eq!(hidden, [PointerNews::Unseen]);
        assert_eq!(told(&mut pointer, there((6, 5), None)), []);
    }

    #[test]
    fn a_pointer_drawn_into_the_picture_is_there_and_shows_nothing() {
        let mut pointer = Pointer::new();
        let size = Size::new(2, 2);
        told(
            &mut pointer,
            there((5, 5), Some(drawing(size, (0, 0), WHITE))),
        );

        let into = pointer.follow(Some(Update::default()), PICTURE, || Some((7, 5)));
        let moved = pointer.follow(None, PICTURE, || Some((8, 5)));
        let hidden = pointer.follow(None, PICTURE, || None);
        let back = told(&mut pointer, there((8, 5), None));

        assert_eq!(into, [PointerNews::Looks(clear()), at(7.0, 5.0)]);
        assert!(is_blank(clear().pixels()));
        assert_eq!(moved, [at(8.0, 5.0)]);
        assert_eq!(hidden, [PointerNews::Unseen]);
        assert_eq!(back, [white(size, (0, 0)), at(8.0, 5.0)]);
    }

    #[test]
    fn a_pointer_whose_looks_cannot_be_read_keeps_those_it_had() {
        let unreadable = || {
            let mut drawing = drawing(Size::new(2, 2), (1, 1), WHITE);
            drawing.bytes.pop();
            Some(drawing)
        };
        let mut pointer = Pointer::new();

        // There all the same, so that nobody takes it to be hidden.
        let news = told(&mut pointer, there((5, 5), unreadable()));
        assert_eq!(news, [PointerNews::Looks(clear()), at(5.0, 5.0)]);

        let size = Size::new(3, 3);
        told(
            &mut pointer,
            there((5, 5), Some(drawing(size, (2, 0), WHITE))),
        );
        assert_eq!(told(&mut pointer, there((5, 5), unreadable())), []);
    }

    #[test]
    fn a_place_on_another_display_is_none_in_the_picture() {
        let region = Region {
            x: 100,
            y: -50,
            size: PICTURE,
        };

        for (place, expected) in [
            ((100, -50), Some((0, 0))),
            ((299, 49), Some((199, 99))),
            ((99, 0), None),
            ((300, 0), None),
            ((150, -51), None),
            ((150, 50), None),
            ((i32::MIN, 0), None),
        ] {
            assert_eq!(within(region, place), expected, "{place:?}");
        }
    }
}

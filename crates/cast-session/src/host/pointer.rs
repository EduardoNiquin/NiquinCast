//! What a host tells its client of its pointer, where that is no part of
//! the picture.

use cast_frame::{Place, PointerNews, PointerShape};
use cast_proto::HostPointer;

use super::asked::Asked;

/// The pointer of a host, as its client was told of it.
#[derive(Debug, Default)]
pub(super) struct ToldPointer {
    shapes: Shapes,
    /// Where it is.
    place: Option<Place>,
    /// Where the client has asked for it, if it may move it.
    asked: Option<Asked>,
    /// Whether the client was told a place, and not yet that the pointer
    /// follows it again.
    is_elsewhere: bool,
}

impl ToldPointer {
    /// Nothing told yet, to a client that moves the pointer to what it has
    /// `asked` for, if it may.
    pub(super) fn to(asked: Option<Asked>) -> Self {
        Self {
            asked,
            ..Self::default()
        }
    }

    /// What the client is to be told of `news`: nothing of a pointer that
    /// goes on being where the client itself has moved it.
    pub(super) fn tell(&mut self, news: PointerNews) -> Option<HostPointer> {
        match news {
            PointerNews::Unseen => Some(HostPointer::Unseen),
            PointerNews::Looks(shape) => Some(self.shapes.told(shape)),
            PointerNews::At(place) => {
                self.place = Some(place);
                let asked = self.asked.as_ref();
                let was_elsewhere = self.is_elsewhere;
                self.is_elsewhere = asked.is_none_or(|asked| asked.is_not_for(place));
                if self.is_elsewhere {
                    Some(HostPointer::At(place))
                } else {
                    was_elsewhere.then_some(HostPointer::Following)
                }
            }
            // No source of pictures knows whom its pointer follows.
            PointerNews::Following => None,
        }
    }

    /// Takes note that the client moves the pointer no more, and returns
    /// what it is to be told: from now on, it only sees where it is.
    pub(super) fn only_watched(&mut self) -> Option<HostPointer> {
        self.asked = None;
        self.place.map(HostPointer::At)
    }
}

/// The shapes a client has, the one used last first, each with the number it
/// has there.
#[derive(Debug, Default)]
struct Shapes(Vec<(u8, PointerShape)>);

impl Shapes {
    /// How to tell a client that the pointer looks like `shape`: by its
    /// number if the client has it, and otherwise with a number that stood
    /// for none, or for the shape that was not used for longest.
    fn told(&mut self, shape: PointerShape) -> HostPointer {
        if let Some(known) = self.0.iter().position(|(_, known)| *known == shape) {
            self.0[..=known].rotate_right(1);
            let (number, _) = self.0[0];
            return HostPointer::Looks { number };
        }
        let free = u8::try_from(self.0.len())
            .ok()
            .filter(|&number| number < HostPointer::SHAPES);
        let number = free
            .or_else(|| self.0.pop().map(|(number, _)| number))
            .unwrap_or_default();
        self.0.insert(0, (number, shape.clone()));
        HostPointer::LooksNew { number, shape }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use cast_frame::Size;

    use super::*;

    const SCREEN: Size = Size::new(100, 100);

    /// A shape that can be told from others by `shade`.
    fn shape(shade: u8) -> PointerShape {
        PointerShape::new(Size::new(1, 1), (0, 0), vec![shade, 0, 0, 255]).unwrap()
    }

    /// The number a client is told of a shape, and whether it is sent.
    fn told(pointer: &mut ToldPointer, shade: u8) -> (u8, bool) {
        match pointer.tell(PointerNews::Looks(shape(shade))) {
            Some(HostPointer::Looks { number }) => (number, false),
            Some(HostPointer::LooksNew { number, shape: new }) => {
                assert_eq!(new, shape(shade));
                (number, true)
            }
            other => panic!("the look of the pointer was not told: {other:?}"),
        }
    }

    #[test]
    fn a_shape_is_sent_once_and_goes_by_its_number_after_that() {
        let mut pointer = ToldPointer::default();

        assert_eq!(told(&mut pointer, 10), (0, true));
        assert_eq!(told(&mut pointer, 20), (1, true));
        assert_eq!(told(&mut pointer, 10), (0, false));
        assert_eq!(pointer.tell(PointerNews::Unseen), Some(HostPointer::Unseen));
        assert_eq!(told(&mut pointer, 20), (1, false));
    }

    #[test]
    fn a_shape_beyond_those_a_client_keeps_takes_the_number_that_was_not_used_for_longest() {
        let mut pointer = ToldPointer::default();
        for shade in 0..HostPointer::SHAPES {
            assert_eq!(told(&mut pointer, shade), (shade, true));
        }
        // The first is used again, so the second is the oldest.
        assert_eq!(told(&mut pointer, 0), (0, false));

        assert_eq!(told(&mut pointer, 200), (1, true));

        assert_eq!(told(&mut pointer, 0), (0, false));
        assert_eq!(told(&mut pointer, 2), (2, false));
        assert_eq!(told(&mut pointer, 1), (3, true));
    }

    #[test]
    fn a_client_that_only_watches_is_told_every_place() {
        let mut pointer = ToldPointer::to(None);
        let place = Place::at(5.0, 5.0, SCREEN).unwrap();

        let told = pointer.tell(PointerNews::At(place));

        assert_eq!(told, Some(HostPointer::At(place)));
    }

    #[test]
    fn a_client_is_not_told_what_it_did_itself_until_it_only_watches() {
        let asked = Asked::on(SCREEN);
        let mut pointer = ToldPointer::to(Some(asked.clone()));
        let own = Place::at(5.0, 5.0, SCREEN).unwrap();
        let elsewhere = Place::at(50.0, 5.0, SCREEN).unwrap();
        asked.add(own, Instant::now());

        assert_eq!(pointer.tell(PointerNews::At(own)), None);
        let moved = pointer.tell(PointerNews::At(elsewhere));
        assert_eq!(moved, Some(HostPointer::At(elsewhere)));
        // It is told once that the pointer is its own again.
        let next = Place::at(7.0, 5.0, SCREEN).unwrap();
        for place in [own, next] {
            asked.add(place, Instant::now());
        }
        let following = pointer.tell(PointerNews::At(own));
        assert_eq!(following, Some(HostPointer::Following));
        assert_eq!(pointer.tell(PointerNews::At(next)), None);
        assert_eq!(pointer.tell(PointerNews::At(own)), None);

        assert_eq!(pointer.only_watched(), Some(HostPointer::At(own)));
        let back = pointer.tell(PointerNews::At(own));
        assert_eq!(back, Some(HostPointer::At(own)));
    }
}

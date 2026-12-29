//! What a host says of its pointer, on its way to the window that shows it.
//!
//! The thread that receives hears of it, and the one that presents tells the
//! renderer. Only the newest waits between the two.

use std::sync::{Mutex, MutexGuard, PoisonError};

use cast_frame::{PointerNews, PointerShape, UntoldPointer};
use cast_proto::HostPointer;

/// The pointer of the host, until the renderer is told of it.
#[derive(Debug, Default)]
pub(super) struct HeardPointer(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// The shapes the host has sent, each at its number. There are no more
    /// than the protocol has numbers for.
    shapes: Vec<Option<PointerShape>>,
    untold: UntoldPointer,
}

/// A host named a shape by a number that stands for none.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct NeverSent;

impl HeardPointer {
    /// Takes note of what the host said.
    ///
    /// # Errors
    ///
    /// Returns [`NeverSent`] when the pointer looks like a shape the host has
    /// not sent.
    pub(super) fn heard(&self, said: HostPointer) -> Result<(), NeverSent> {
        let mut state = self.state();
        let news = match said {
            HostPointer::Unseen => PointerNews::Unseen,
            HostPointer::Held => PointerNews::Held,
            HostPointer::At(place) => PointerNews::At(place),
            HostPointer::Following => PointerNews::Following,
            HostPointer::Looks { number } => {
                let known = state.shapes.get(usize::from(number)).cloned().flatten();
                PointerNews::Looks(known.ok_or(NeverSent)?)
            }
            HostPointer::LooksNew { number, shape } => {
                let number = usize::from(number);
                if state.shapes.len() <= number {
                    state.shapes.resize(number + 1, None);
                }
                state.shapes[number] = Some(shape.clone());
                PointerNews::Looks(shape)
            }
        };
        state.untold.add(news);
        Ok(())
    }

    /// Takes what the renderer is to be told next, if there is anything.
    pub(super) fn next(&self) -> Option<PointerNews> {
        self.state().untold.take()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Place, Size};

    use super::*;

    /// A shape that can be told from others by `shade`.
    fn shape(shade: u8) -> PointerShape {
        PointerShape::new(Size::new(1, 1), (0, 0), vec![shade, 0, 0, 255]).unwrap()
    }

    #[test]
    fn a_shape_is_known_by_its_number_until_the_number_stands_for_another() {
        let pointer = HeardPointer::default();
        let new = |number, shade| HostPointer::LooksNew {
            number,
            shape: shape(shade),
        };
        let looks = |said| {
            pointer.heard(said).unwrap();
            pointer.next()
        };

        assert_eq!(looks(new(0, 10)), Some(PointerNews::Looks(shape(10))));
        assert_eq!(looks(new(5, 50)), Some(PointerNews::Looks(shape(50))));
        let first = HostPointer::Looks { number: 0 };
        assert_eq!(looks(first.clone()), Some(PointerNews::Looks(shape(10))));
        assert_eq!(looks(new(0, 11)), Some(PointerNews::Looks(shape(11))));
        assert_eq!(looks(first), Some(PointerNews::Looks(shape(11))));
        for number in [3, 6] {
            let said = HostPointer::Looks { number };
            assert_eq!(pointer.heard(said), Err(NeverSent), "{number}");
        }
    }

    #[test]
    fn only_the_newest_waits() {
        let pointer = HeardPointer::default();
        let at = |x| Place { x, y: 0 };

        pointer.heard(HostPointer::Held).unwrap();
        for x in 0..10 {
            pointer.heard(HostPointer::At(at(x))).unwrap();
        }

        assert_eq!(pointer.next(), Some(PointerNews::Held));
        assert_eq!(pointer.next(), Some(PointerNews::At(at(9))));
        assert_eq!(pointer.next(), None);
    }
}

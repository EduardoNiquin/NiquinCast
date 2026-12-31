//! Which pointer is seen over the picture: that of this machine, that of the
//! host, or neither.

use std::time::{Duration, Instant};

use cast_frame::{Place, PointerNews, PointerShape};

/// How long a pointer that has moved waits for a frame to be drawn with. A
/// picture shown for its sake alone may take the refresh of a frame that
/// comes right after it; a little more than a refresh is little to wait for
/// a pointer that somebody else moves.
const PATIENCE: Duration = Duration::from_millis(20);

/// The pointers of both machines, as far as they concern the picture.
#[derive(Debug, Default)]
pub(super) struct Pointer {
    /// Whether that of this machine was last seen over the picture.
    is_over: bool,
    /// Whether it moves that of the host.
    controls: bool,
    /// What that of the host looks like.
    look: Look,
    /// Where something else than this machine has moved that of the host,
    /// until this machine moves it.
    place: Option<Place>,
    /// Whether a program of the host holds that of the host.
    is_held: bool,
    /// Since when the window shows something else than what this says.
    outdated: Option<Instant>,
}

/// What the pointer of a host looks like.
#[derive(Debug, Default)]
enum Look {
    /// As the picture shows it, which it is part of.
    #[default]
    InThePicture,
    /// There is none to be seen.
    Unseen,
    Shape(PointerShape),
}

/// What the pointer of this machine looks like where it is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Own<'a> {
    /// As the pointer of a window does.
    Plain,
    /// It is not seen: that of the host is, or there is none to be seen.
    Hidden,
    /// As that of the host does, which goes where it goes.
    Shape(&'a PointerShape),
}

impl Pointer {
    /// Takes note that the user has moved that of this machine, or done
    /// something with it, and that it is over the picture now or not.
    pub(super) fn moved(&mut self, is_over: bool, now: Instant) {
        self.change(now, |pointer| {
            pointer.is_over = is_over;
            if is_over && pointer.controls {
                pointer.place = None;
            }
        });
    }

    /// Takes note of whether it moves that of the host. A host that it moves
    /// no longer has to say anew that a program holds its own.
    pub(super) fn controls_host(&mut self, controls: bool) {
        self.controls = controls;
        self.is_held &= controls;
    }

    /// Takes note of what became of that of the host.
    pub(super) fn host(&mut self, news: PointerNews, now: Instant) {
        self.change(now, |pointer| match news {
            PointerNews::Unseen => pointer.look = Look::Unseen,
            PointerNews::Held => {
                pointer.look = Look::Unseen;
                pointer.is_held = true;
                pointer.place = None;
            }
            PointerNews::Looks(shape) => pointer.look = Look::Shape(shape),
            PointerNews::At(place) => {
                pointer.place = Some(place);
                pointer.is_held = false;
            }
            PointerNews::Following => pointer.place = None,
        });
    }

    /// Whether the window is to hold the mouse for the program that holds
    /// that of the host. A hand that has left the picture is not caught.
    pub(super) const fn wants_the_mouse(&self) -> bool {
        self.controls && self.is_held && self.is_over
    }

    /// Where something else than this machine has moved that of the host.
    pub(super) const fn place(&self) -> Option<Place> {
        self.place
    }

    /// How that of this machine is shown.
    pub(super) const fn own(&self) -> Own<'_> {
        if !self.controls || !self.is_over {
            return Own::Plain;
        }
        match &self.look {
            Look::Shape(shape) if self.place.is_none() => Own::Shape(shape),
            Look::InThePicture | Look::Unseen | Look::Shape(_) => Own::Hidden,
        }
    }

    /// What of that of the host is to be drawn over the picture, and where.
    pub(super) const fn drawn(&self) -> Option<(&PointerShape, Place)> {
        match (&self.look, self.place) {
            (Look::Shape(shape), Some(place)) => Some((shape, place)),
            _ => None,
        }
    }

    /// Whether the window shows something else than what this says.
    pub(super) const fn is_outdated(&self) -> bool {
        self.outdated.is_some()
    }

    /// Whether the window has to be painted again for it, since no frame has
    /// come to be drawn with, where nobody knows when one would.
    pub(super) fn is_overdue(&self, now: Instant) -> bool {
        self.outdated
            .is_some_and(|since| now.saturating_duration_since(since) >= PATIENCE)
    }

    /// Takes note that the window shows it as it is.
    pub(super) const fn is_drawn(&mut self) {
        self.outdated = None;
    }

    /// Makes `change`, and takes note if something else is to be drawn now.
    fn change(&mut self, now: Instant, change: impl FnOnce(&mut Self)) {
        let drawn = |pointer: &Self| pointer.drawn().map(|(shape, at)| (shape.clone(), at));
        let before = drawn(self);
        change(self);
        if drawn(self) != before {
            self.outdated.get_or_insert(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::*;

    const HERE: Place = Place { x: 1, y: 2 };

    fn shape() -> PointerShape {
        PointerShape::new(Size::new(1, 1), (0, 0), vec![255; 4]).unwrap()
    }

    /// A pointer over the picture of a host it controls or not, which has
    /// told `news` of its own.
    fn over(controls: bool, news: impl IntoIterator<Item = PointerNews>) -> Pointer {
        let now = Instant::now();
        let mut pointer = Pointer::default();
        pointer.controls_host(controls);
        pointer.moved(true, now);
        for news in news {
            pointer.host(news, now);
        }
        pointer
    }

    #[test]
    fn a_hand_that_moves_the_host_sees_its_pointer_at_once_where_the_hand_is() {
        let looks = PointerNews::Looks(shape());
        let mut pointer = over(true, [looks]);

        assert_eq!(pointer.own(), Own::Shape(&shape()));
        assert_eq!(pointer.drawn(), None);

        // Beside the picture it is the pointer of a window like any other.
        pointer.moved(false, Instant::now());
        assert_eq!(pointer.own(), Own::Plain);
    }

    #[test]
    fn a_pointer_that_somebody_else_moves_is_drawn_until_the_hand_moves_it() {
        let news = [PointerNews::Looks(shape()), PointerNews::At(HERE)];
        let mut pointer = over(true, news);

        assert_eq!(pointer.own(), Own::Hidden);
        assert_eq!(pointer.drawn(), Some((&shape(), HERE)));
        // It moves beside the picture, which is nothing to the host.
        pointer.moved(false, Instant::now());
        assert_eq!(pointer.own(), Own::Plain);
        assert_eq!(pointer.drawn(), Some((&shape(), HERE)));

        pointer.moved(true, Instant::now());
        assert_eq!(pointer.own(), Own::Shape(&shape()));
        assert_eq!(pointer.drawn(), None);

        // This was said before the host heard of that, and the next after.
        pointer.host(PointerNews::At(HERE), Instant::now());
        pointer.host(PointerNews::Following, Instant::now());
        assert_eq!(pointer.own(), Own::Shape(&shape()));
        assert_eq!(pointer.drawn(), None);
    }

    #[test]
    fn one_that_only_watches_sees_both() {
        let news = [PointerNews::Looks(shape()), PointerNews::At(HERE)];
        let mut pointer = over(false, news);

        pointer.moved(true, Instant::now());

        assert_eq!(pointer.own(), Own::Plain);
        assert_eq!(pointer.drawn(), Some((&shape(), HERE)));
    }

    #[test]
    fn a_pointer_that_the_host_hides_is_seen_nowhere() {
        let news = [
            PointerNews::Looks(shape()),
            PointerNews::At(HERE),
            PointerNews::Unseen,
        ];
        for controls in [true, false] {
            assert_eq!(over(controls, news.clone()).drawn(), None);
        }
        assert_eq!(over(true, news).own(), Own::Hidden);
    }

    #[test]
    fn a_pointer_that_is_held_wants_the_mouse_of_a_hand_that_is_over_it() {
        let held = [
            PointerNews::Looks(shape()),
            PointerNews::At(HERE),
            PointerNews::Held,
        ];
        assert!(!over(false, held.clone()).wants_the_mouse());
        assert!(!over(true, [PointerNews::Unseen]).wants_the_mouse());

        let now = Instant::now();
        let mut pointer = over(true, held);
        assert!(pointer.wants_the_mouse());
        assert_eq!(pointer.own(), Own::Hidden);
        assert_eq!(pointer.place(), None, "that was before");
        pointer.moved(false, now);
        assert!(!pointer.wants_the_mouse());
        pointer.moved(true, now);

        // It takes a place to end it, and not only a look.
        pointer.host(PointerNews::Looks(shape()), now);
        assert!(pointer.wants_the_mouse());
        pointer.host(PointerNews::At(HERE), now);
        assert!(!pointer.wants_the_mouse());
        assert_eq!(pointer.place(), Some(HERE));
    }

    #[test]
    fn a_mouse_that_was_held_is_not_caught_again_by_the_next_control() {
        let mut pointer = over(true, [PointerNews::Held]);
        assert!(pointer.wants_the_mouse());

        // The connection was lost, and another stream begins.
        pointer.controls_host(false);
        pointer.controls_host(true);

        assert!(!pointer.wants_the_mouse());
    }

    #[test]
    fn a_pointer_that_is_part_of_the_picture_is_the_only_one_seen() {
        assert_eq!(over(true, []).own(), Own::Hidden);
        assert_eq!(over(false, []).own(), Own::Plain);
        assert_eq!(over(true, []).drawn(), None);
    }

    #[test]
    fn a_pointer_that_moves_waits_a_little_for_a_frame() {
        let mut pointer = over(false, [PointerNews::Looks(shape())]);
        let start = Instant::now();
        assert!(!pointer.is_overdue(start + PATIENCE), "nothing is drawn");

        pointer.host(PointerNews::At(HERE), start);
        // One that goes on moving does not put it off.
        let further = Place { x: 9, ..HERE };
        pointer.host(PointerNews::At(further), start + PATIENCE / 2);

        assert!(!pointer.is_overdue(start + PATIENCE / 2));
        assert!(pointer.is_overdue(start + PATIENCE));
        pointer.is_drawn();
        assert!(!pointer.is_overdue(start + 2 * PATIENCE));
        pointer.host(PointerNews::At(further), start);
        assert!(!pointer.is_overdue(start + 2 * PATIENCE), "nothing changed");
    }
}

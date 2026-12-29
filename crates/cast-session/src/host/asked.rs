//! Whether it is its client that moves the pointer of a host.
//!
//! The thread that listens moves the pointer for the client; the source of
//! the frames tells the one that streams where the pointer is, a little
//! later. A pointer that is where the client has asked for it is no news to
//! the client, whose own is there already.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cast_frame::Place;

use super::shown::Shown;

/// How long ago a client may have asked for the place its pointer is seen
/// at. A desktop says where the pointer is within a refresh; this leaves
/// room for one that is busy.
const LATELY: Duration = Duration::from_secs(1);

/// The most places that are remembered: more than a mouse reports in
/// [`LATELY`], as a client is not to have more kept than that.
const MOST: usize = 1_024;

/// How far from the place asked for the pointer may be seen, in the units of
/// the desktop. Desktops say it in whole pixels.
const NEAR: f64 = 2.0;

/// Where a client has asked for the pointer lately. A clone is the same.
#[derive(Debug, Clone)]
pub(super) struct Asked {
    /// What the client sees of the desktop.
    screen: Shown,
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    /// The places, the newest last, and when each was asked for. The newest
    /// stays however old it is: it is where the pointer has to be.
    places: VecDeque<(Instant, Place)>,
    /// Whether something else has moved the pointer since the client did.
    is_moved: bool,
}

impl Asked {
    /// Nothing asked for yet, on a desktop of which the client sees `screen`.
    pub(super) fn on(screen: Shown) -> Self {
        Self {
            screen,
            state: Arc::default(),
        }
    }

    /// Takes note that the client asks for the pointer at `place`. To be
    /// said before the desktop is told, which may answer at once.
    pub(super) fn add(&self, place: Place, now: Instant) {
        let mut state = self.state();
        state.is_moved = false;
        state.places.push_back((now, place));
        while state.places.len() > MOST
            || state.places.len() > 1
                && state
                    .places
                    .front()
                    .is_some_and(|(asked, _)| now.saturating_duration_since(*asked) > LATELY)
        {
            state.places.pop_front();
        }
    }

    /// When the client asked for a place for the first time at `start` or
    /// after, if it did, as far as is remembered.
    pub(super) fn first_since(&self, start: Instant) -> Option<Instant> {
        let state = self.state();
        let mut asked = state.places.iter().map(|&(asked, _)| asked);
        asked.find(|&asked| asked >= start)
    }

    /// Forgets all of it: the client moves the pointer to no place any more.
    pub(super) fn forget(&self) {
        *self.state() = State::default();
    }

    /// Whether a pointer seen at `place` was moved there by something else
    /// than the client.
    ///
    /// Once it was, it is so for every place until the client moves it
    /// again, one the client was at before among them.
    pub(super) fn is_not_for(&self, place: Place) -> bool {
        let screen = self.screen.now().size;
        let mut state = self.state();
        let near = |asked: Place| {
            let ((x, y), (at_x, at_y)) = (place.within(screen), asked.within(screen));
            (x - at_x).abs() <= NEAR && (y - at_y).abs() <= NEAR
        };
        if !state.places.iter().any(|(_, asked)| near(*asked)) {
            state.is_moved = true;
        }
        state.is_moved
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state consistent, so it is usable even if
        // a thread panicked while holding it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
impl Asked {
    /// Nothing asked for yet, by a client that sees a display of `size`.
    pub(super) fn on_display_of(size: cast_frame::Size) -> Self {
        Self::on(Shown::from(cast_capture::Region { x: 0, y: 0, size }))
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::*;

    const SCREEN: Size = Size::new(2_560, 1_440);

    fn at(x: f64, y: f64) -> Place {
        Place::at(x, y, SCREEN).unwrap()
    }

    #[test]
    fn a_pointer_on_its_way_through_what_was_asked_for_is_the_clients() {
        let asked = Asked::on_display_of(SCREEN);
        let start = Instant::now();
        for step in 0..20 {
            asked.add(at(100.0 * f64::from(step), 50.4), start);
        }

        // Late, some left out, and in whole pixels.
        for x in [100.0, 400.0, 900.0, 1_900.0] {
            assert!(!asked.is_not_for(at(x, 50.0)), "at {x}");
        }
    }

    #[test]
    fn a_pointer_anywhere_else_was_moved_by_something_else_until_the_client_does() {
        let asked = Asked::on_display_of(SCREEN);
        let now = Instant::now();
        assert!(asked.is_not_for(at(5.0, 5.0)), "nobody asked for it");
        asked.add(at(100.0, 100.0), now);
        assert!(!asked.is_not_for(at(100.0, 100.0)));

        assert!(asked.is_not_for(at(104.0, 100.0)));
        // Back where the client had it: the client does not know.
        assert!(asked.is_not_for(at(100.0, 100.0)));

        asked.add(at(101.0, 100.0), now);
        assert!(!asked.is_not_for(at(101.0, 100.0)));
    }

    #[test]
    fn a_pointer_stays_where_the_client_left_it_and_not_where_it_was_long_ago() {
        let asked = Asked::on_display_of(SCREEN);
        let start = Instant::now();
        asked.add(at(100.0, 100.0), start);
        asked.add(at(200.0, 100.0), start + 2 * LATELY);

        assert!(!asked.is_not_for(at(200.0, 100.0)));
        assert!(asked.is_not_for(at(100.0, 100.0)));
    }

    #[test]
    fn no_more_is_remembered_than_may_be() {
        let asked = Asked::on_display_of(SCREEN);
        let now = Instant::now();

        for _ in 0..3 * MOST {
            asked.add(at(1.0, 1.0), now);
        }

        assert_eq!(asked.state().places.len(), MOST);
    }

    #[test]
    fn a_client_that_moves_the_pointer_no_more_has_asked_for_nothing() {
        let asked = Asked::on_display_of(SCREEN);
        asked.add(at(100.0, 100.0), Instant::now());

        asked.forget();

        assert!(asked.is_not_for(at(100.0, 100.0)));
    }
}

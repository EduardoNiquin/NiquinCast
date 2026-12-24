//! The control a client has over the machine of its host.

use cast_capture::{Capturer, Region};
use cast_frame::Place;
use cast_input::{Injector, InputError, Point};

/// What a client controls: the pointer, over the part of the desktop that
/// the client is shown.
pub(super) struct Control {
    /// None once the desktop takes no more input.
    injector: Option<Box<dyn Injector>>,
    screen: Region,
}

impl Control {
    /// Control through `injector` over what `capturer` shows, or none when
    /// that is no part of the desktop.
    pub(super) fn over(capturer: &dyn Capturer, injector: Box<dyn Injector>) -> Option<Self> {
        let Some(screen) = capturer.region() else {
            tracing::warn!(
                "it is not known which part of the desktop is shown: the client does not control it"
            );
            return None;
        };
        Some(Self {
            injector: Some(injector),
            screen,
        })
    }

    /// Moves the pointer to what the client sees at `place`.
    ///
    /// # Errors
    ///
    /// Returns an [`InputError`] when the desktop takes no more input.
    /// After that nothing is moved, and that is no error: the client may
    /// not have heard yet.
    pub(super) fn point_at(&mut self, place: Place) -> Result<(), InputError> {
        let Some(injector) = &mut self.injector else {
            return Ok(());
        };
        let moved = injector.move_pointer(on_desktop(self.screen, place));
        if moved.is_err() {
            self.injector = None;
        }
        moved
    }
}

/// The point of the desktop that a picture of `screen` shows at `place`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a desktop is far smaller than what this loses precision at"
)]
fn on_desktop(screen: Region, place: Place) -> Point {
    let (right, down) = place.within(screen.size);
    Point {
        x: (f64::from(screen.x) + right) as f32,
        y: (f64::from(screen.y) + down) as f32,
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Size;

    use super::*;

    #[test]
    fn a_place_in_the_picture_is_one_on_the_display_it_shows() {
        let screen = Region {
            x: 1_080,
            y: -40,
            size: Size::new(2_560, 1_440),
        };
        // The picture is shown at half the size.
        let shown = Size::new(1_280, 720);

        for (x, y, expected) in [
            (
                0.0,
                0.0,
                Point {
                    x: 1_080.0,
                    y: -40.0,
                },
            ),
            (
                640.0,
                360.0,
                Point {
                    x: 2_360.0,
                    y: 680.0,
                },
            ),
        ] {
            let place = Place::at(x, y, shown).unwrap();
            assert_eq!(on_desktop(screen, place), expected);
        }
    }

    #[test]
    fn the_last_pixel_of_the_picture_is_the_last_of_the_display() {
        let size = Size::new(2_560, 1_440);
        let screen = Region {
            x: 1_080,
            y: 0,
            size,
        };

        let place = Place::at(2_559.0, 1_439.0, size).unwrap();
        let Point { x, y } = on_desktop(screen, place);

        assert_eq!((x.floor(), y.floor()), (3_639.0, 1_439.0));
    }
}

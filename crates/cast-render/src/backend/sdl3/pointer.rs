//! Where the pointer is, and whether the window shows it.

use cast_frame::Place;

/// The pointer of this machine, as far as it concerns the picture.
#[derive(Debug, Default)]
pub(super) struct Pointer {
    /// Where in the picture it was last seen, unless that was outside.
    over: Option<Place>,
    /// Whether nobody has asked for that place yet.
    is_new: bool,
    /// Whether it is to be hidden over the picture.
    hidden: bool,
}

impl Pointer {
    /// Takes note that it has moved to `place` in the picture, or outside.
    pub(super) fn moved_to(&mut self, place: Option<Place>) {
        self.over = place;
        self.is_new = true;
    }

    /// Where in the picture it has moved to since the last call.
    pub(super) fn take(&mut self) -> Option<Place> {
        std::mem::take(&mut self.is_new)
            .then_some(self.over)
            .flatten()
    }

    /// Hides it over the picture from now on, or no longer.
    pub(super) fn hide(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Whether the window shows it where it is.
    pub(super) const fn is_shown(&self) -> bool {
        !self.hidden || self.over.is_none()
    }
}

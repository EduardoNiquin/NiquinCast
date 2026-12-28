//! Whether the window shows the pointer where it is.

/// The pointer of this machine, as far as it concerns the picture.
#[derive(Debug, Default)]
pub(super) struct Pointer {
    /// Whether it was last seen over the picture.
    is_over: bool,
    /// Whether it is to be hidden over the picture.
    hidden: bool,
}

impl Pointer {
    /// Takes note that it has moved, and is over the picture now or not.
    pub(super) fn moved(&mut self, is_over: bool) {
        self.is_over = is_over;
    }

    /// Hides it over the picture from now on, or no longer.
    pub(super) fn hide(&mut self, hidden: bool) {
        self.hidden = hidden;
    }

    /// Whether the window shows it where it is.
    pub(super) const fn is_shown(&self) -> bool {
        !self.hidden || !self.is_over
    }
}

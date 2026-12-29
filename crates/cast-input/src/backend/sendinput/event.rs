//! What this program puts into the input of Windows, one event at a time.

use cast_frame::{Button, Place};

/// Something a mouse or a keyboard says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    /// The pointer goes to this place of the whole desktop, all displays
    /// together.
    Place(Place),
    /// The mouse was moved by so many counts.
    Motion { right: i32, down: i32 },
    /// The wheel was turned away from the user, in 1/120 of a notch.
    WheelUp(i32),
    /// The wheel was tilted, or a second one turned, to the right.
    WheelRight(i32),
    /// Something went down.
    Down(Contact),
    /// Something came up.
    Up(Contact),
}

/// What closes when a finger presses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Contact {
    /// A button of the mouse, by where it is and not by what it is for: the
    /// left one selects unless the user has swapped it with the right one.
    Button(Button),
    Key(Stroke),
}

/// How a keyboard tells one key from the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stroke {
    /// By its scan code, of the first set.
    Scan {
        code: u8,
        /// Whether 0xE0 goes before it.
        extended: bool,
    },
    /// The pause key. 0xE1 goes before its code, which no program can say:
    /// Windows takes it by name.
    Pause,
}

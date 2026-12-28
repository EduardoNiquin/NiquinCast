//! What a host says of its pointer.

use cast_frame::{Place, PointerShape};

/// What a host says of its pointer, which is no part of its picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPointer {
    /// There is none to be seen over the picture.
    Unseen,
    /// A program holds it, hidden, and the client's moves do not bring it
    /// back: until the client is told a place, how far its user moves the
    /// mouse is what counts.
    Held,
    /// There is one to be seen, and it looks like the shape that was sent
    /// as `number` last.
    Looks {
        /// The number of the shape, below [`SHAPES`](Self::SHAPES).
        number: u8,
    },
    /// There is one to be seen, and it looks like `shape`, which `number`
    /// stands for from now on.
    LooksNew {
        /// The number of the shape, below [`SHAPES`](Self::SHAPES).
        number: u8,
        /// What it looks like.
        shape: PointerShape,
    },
    /// It is at this place in the picture, and it was not the client that
    /// has moved it there, or a program held it until now.
    At(Place),
    /// It is where the client has moved it, after it was somewhere else.
    ///
    /// The client cannot know that by itself: a place it is told may have
    /// been sent before the host heard of its last move.
    Following,
}

impl HostPointer {
    /// How many shapes have a number at the same time: those a client keeps.
    /// Enough for the ones a desktop goes back and forth between and for the
    /// steps of the two that move, as an hourglass does.
    pub const SHAPES: u8 = 64;
}

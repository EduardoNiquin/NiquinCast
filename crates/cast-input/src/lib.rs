//! Input: moves the pointer of this machine for whoever controls it.

pub mod backend;

/// A place on the desktop, in the units in which the desktop arranges its
/// displays: a display of twice the scale has half as many of them as
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// From the left edge of the desktop.
    pub x: f32,
    /// From the top edge of the desktop.
    pub y: f32,
}

/// What moves the pointer of a machine.
pub trait Injector: Send {
    /// Moves the pointer to `place`, as the hand of the machine's user
    /// would, and does not wait for the desktop to have done so.
    ///
    /// A desktop may accept no input for a while, as when its displays
    /// change. The pointer then stays where it is, and that is no error:
    /// the next place will do.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Ended`] once the desktop no longer lets this
    /// program move the pointer, at every later call too.
    fn move_pointer(&mut self, place: Point) -> Result<(), InputError>;
}

/// Reasons why input can fail.
#[derive(Debug, thiserror::Error)]
pub enum InputError {
    /// This build has no way of moving the pointer of this system.
    #[error("this build cannot move the pointer of this system")]
    Unavailable,
    /// The user did not allow the pointer to be moved.
    #[error("the pointer was not handed over: its user said no")]
    Refused,
    /// The desktop no longer lets the pointer be moved.
    #[error("the desktop no longer lets the pointer be moved")]
    Ended,
    /// The input backend reported a failure.
    #[error("the input backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

//! Input: moves the pointer of this machine, presses its keys and holds
//! gamepads for whoever controls it.

pub mod backend;
mod gamepads;

use cast_frame::{Motion, Switch, Wheel};

pub use self::gamepads::{Gamepads, OnRumble};

/// A place on the desktop, in the units in which the desktop arranges its
/// displays. On Linux a display of twice the scale has half as many of them
/// as pixels; on Windows they are its pixels, whatever its scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// From the left edge of the desktop, or on Windows of its primary
    /// display.
    pub x: f32,
    /// From the top edge, likewise.
    pub y: f32,
}

/// One thing the hand of a machine's user could do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    /// Moves the pointer there.
    MoveTo(Point),
    /// Moves the pointer by so many units of the desktop, or tells a program
    /// that holds it how far the hand has gone. A Linux desktop makes nothing
    /// more of it when the hand is fast. Windows moves the pointer as its
    /// user has set it for a mouse, and tells a program that reads the mouse
    /// itself how far it went.
    MoveBy(Motion),
    /// Turns the wheel, over what the pointer points at.
    Scroll(Wheel),
    /// Presses a button or a key, which stays down until it is let go of.
    Press(Switch),
    /// Lets go of a button or a key that was pressed.
    Release(Switch),
}

/// What acts on a machine as the hand of its user would.
pub trait Injector: Send {
    /// Does `action`, after those before it, and does not wait for the
    /// desktop to have done so. Says whether it was done.
    ///
    /// An action is left out, which is no error, when the machine has no
    /// such button or key, and while the desktop accepts no input, as when
    /// its displays change or it shows what no program may touch: done
    /// later, it would come as a surprise. The release of what was pressed
    /// is never lost: it is made up for once the desktop accepts input again.
    ///
    /// # Errors
    ///
    /// Returns [`InputError::Ended`] once the desktop no longer lets this
    /// program act, at every later call too. The desktop then lets go by
    /// itself of what was pressed.
    fn inject(&mut self, action: Action) -> Result<bool, InputError>;
}

/// Reasons why input can fail.
#[derive(Debug, thiserror::Error)]
pub enum InputError {
    /// This build has no way of acting on this system.
    #[error("this build cannot move the pointer or press the keys of this system")]
    Unavailable,
    /// The user did not allow the pointer and the keyboard to be used.
    #[error("the pointer and the keyboard were not both handed over: their user said no")]
    Refused,
    /// The desktop no longer lets the pointer and the keyboard be used.
    #[error("the desktop no longer lets the pointer and the keyboard be used")]
    Ended,
    /// This build has no way of making gamepads on this system.
    #[error("this build cannot make gamepads on this system")]
    NoGamepads,
    /// The user this program runs as may not make gamepads.
    #[error(
        "gamepads need the right to read and write `/dev/uinput`, which the udev rule in \
         `packaging/linux/60-niquincast-uinput.rules` gives to the user of the machine"
    )]
    GamepadsForbidden(#[source] std::io::Error),
    /// The input backend reported a failure.
    #[error("the input backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

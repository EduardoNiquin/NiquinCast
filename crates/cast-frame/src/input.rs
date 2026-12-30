//! What a user does to a picture they are shown, on its way to the machine
//! the picture is of.

use crate::{Pad, PadSlot, Place};

/// One thing a user did.
///
/// What they do is told in the order they did it: a button goes down where
/// the pointer was moved to before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// They moved the pointer to this place in the picture.
    Pointer(Place),
    /// They moved the mouse, while a program holds the pointer where it is:
    /// what counts then is how far.
    Motion(Motion),
    /// They turned the wheel, or moved their fingers over a touchpad.
    Wheel(Wheel),
    /// They pressed a button or a key, and hold it down from now on.
    Down(Switch),
    /// They let go of a button or a key.
    Up(Switch),
    /// They hold one of their gamepads like this from now on, or it is not
    /// there any more: unplugged, or out of reach. The first time is when
    /// it was plugged in.
    Pad(PadSlot, Option<Pad>),
    /// They hold nothing down any more, whatever they did before, and their
    /// gamepads rest: what they do now is meant for something else.
    LetGo,
    /// They asked for the next of the displays of that machine, in the place
    /// of the one that the picture is of.
    NextDisplay,
}

/// What is either held down or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Switch {
    /// A button of the pointer.
    Button(Button),
    /// A key of the keyboard.
    Key(Key),
}

/// A button of the pointer, by what it is for: a system may have the left
/// and the right one swapped for its user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Button {
    /// The one that selects.
    Left,
    /// The one that asks what can be done.
    Right,
    /// The wheel, pressed.
    Middle,
    /// The one that goes a page back.
    Back,
    /// The one that goes a page forward.
    Forward,
}

/// A key, by its place on the keyboard and not by what it writes: which
/// letter that is, is for the layout of the machine that is typed on.
///
/// It is the number that the USB HID usage tables give the key on their
/// page of keyboards, 0x07.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key(pub u8);

/// How far a mouse was moved, in parts of what it counts in, before any
/// desktop makes a fast hand go further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Motion {
    /// To the right, or to the left if it is negative.
    pub right: i32,
    /// Down, or up if it is negative.
    pub down: i32,
}

impl Motion {
    /// The parts of one count: those that Wayland has, which gives a
    /// touchpad and a mouse of high resolution less than one at a time.
    pub const COUNT: i16 = 256;

    /// How far this and what came `next` go together.
    #[must_use]
    pub const fn and(self, next: Self) -> Self {
        Self {
            right: self.right.saturating_add(next.right),
            down: self.down.saturating_add(next.down),
        }
    }
}

/// How far a wheel was turned, in parts of a notch.
///
/// A wheel of high resolution, and a touchpad, turn by less than a notch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wheel {
    /// To see what is further right, or further left if it is negative.
    pub right: i16,
    /// To see what is further down, or further up if it is negative.
    pub down: i16,
}

impl Wheel {
    /// The parts of one notch.
    pub const NOTCH: i16 = 120;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motions_add_up_as_far_as_can_be_told() {
        let motion = |right, down| Motion { right, down };

        assert_eq!(motion(3, -5).and(motion(-1, -2)), motion(2, -7));
        assert_eq!(
            motion(i32::MAX, i32::MIN).and(motion(1, -1)),
            motion(i32::MAX, i32::MIN)
        );
    }
}

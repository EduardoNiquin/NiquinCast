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

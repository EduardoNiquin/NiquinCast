//! A gamepad in the hands of a user, on its way to the machine they play on,
//! and what that machine has them feel.
//!
//! Every gamepad is told as one of the Xbox 360, which games know best: its
//! sticks, its triggers and its fifteen buttons, by their place.

/// Which of the gamepads of a client: as many as four people play with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PadSlot(u8);

impl PadSlot {
    /// The most gamepads a client has.
    pub const COUNT: usize = 4;

    /// All of them.
    pub const ALL: [Self; Self::COUNT] = [Self(0), Self(1), Self(2), Self(3)];

    /// The one that travels as `number`, if there is one.
    #[must_use]
    pub fn numbered(number: u8) -> Option<Self> {
        Self::ALL.get(usize::from(number)).copied()
    }

    /// The number it travels as, from 0.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// Its place in an array of [`COUNT`](Self::COUNT).
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// How a gamepad is held at one moment. The default is one at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pad {
    /// The buttons that are down.
    pub buttons: PadButtons,
    /// The left stick.
    pub left: Stick,
    /// The right stick.
    pub right: Stick,
    /// How far the left trigger is pulled: 255 is all the way.
    pub left_trigger: u8,
    /// How far the right trigger is pulled.
    pub right_trigger: u8,
}

impl Pad {
    /// Whether nobody holds anything on it.
    #[must_use]
    pub fn is_at_rest(&self) -> bool {
        *self == Self::default()
    }
}

/// Where a stick is, over the whole range of the type. A stick that nobody
/// touches is near the middle and seldom in it: how near counts as untouched
/// is for the game to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stick {
    /// To the right, or to the left if it is negative.
    pub x: i16,
    /// Down, or up if it is negative.
    pub y: i16,
}

/// A button of a gamepad, by its place and not by what is printed on it.
///
/// The number of each is that of its bit in [`PadButtons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadButton {
    /// The lowest of the four under the right thumb: A on an Xbox.
    South = 0,
    /// The one to the right: B.
    East = 1,
    /// The one to the left: X.
    West = 2,
    /// The highest: Y.
    North = 3,
    /// The small one left of the middle.
    Back = 4,
    /// The one in the middle, with the logo.
    Guide = 5,
    /// The small one right of the middle.
    Start = 6,
    /// The left stick, pressed.
    LeftStick = 7,
    /// The right stick, pressed.
    RightStick = 8,
    /// The one above the left trigger.
    LeftShoulder = 9,
    /// The one above the right trigger.
    RightShoulder = 10,
    /// The cross, up.
    Up = 11,
    /// The cross, down.
    Down = 12,
    /// The cross, to the left.
    Left = 13,
    /// The cross, to the right.
    Right = 14,
}

/// Which buttons of a gamepad are down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadButtons(u16);

impl PadButtons {
    /// The bits that are those of a [`PadButton`].
    const KNOWN: u16 = 0x7FFF;

    /// The buttons whose bits are set in `bits`, or none if one of them is
    /// that of no button.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if bits & !Self::KNOWN == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// A bit for each button, set if it is down.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// These, but with `button` down or up.
    #[must_use]
    pub const fn with(self, button: PadButton, down: bool) -> Self {
        let bit = 1 << button as u16;
        Self(if down { self.0 | bit } else { self.0 & !bit })
    }

    /// Whether `button` is down.
    #[must_use]
    pub const fn is_down(self, button: PadButton) -> bool {
        self.0 & (1 << button as u16) != 0
    }
}

/// How strongly the two motors of a gamepad turn. The default is not at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rumble {
    /// The heavy one, that shakes slowly.
    pub strong: u16,
    /// The light one, that shakes fast.
    pub weak: u16,
}

impl Rumble {
    /// Whether neither of them turns.
    #[must_use]
    pub fn is_still(self) -> bool {
        self == Self::default()
    }

    /// The stronger of this and `other`, motor by motor.
    #[must_use]
    pub fn or_stronger(self, other: Self) -> Self {
        Self {
            strong: self.strong.max(other.strong),
            weak: self.weak.max(other.weak),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_a_slot_for_each_number_below_their_count_and_no_other() {
        for (index, slot) in PadSlot::ALL.into_iter().enumerate() {
            assert_eq!(slot.index(), index);
            assert_eq!(PadSlot::numbered(slot.number()), Some(slot));
        }
        assert_eq!(PadSlot::numbered(4), None);
        assert_eq!(PadSlot::numbered(u8::MAX), None);
    }

    #[test]
    fn a_button_goes_down_and_up_without_the_others() {
        let held = PadButtons::default().with(PadButton::South, true);

        let both = held.with(PadButton::Right, true);

        assert_eq!(both.bits(), 0x4001);
        assert!(both.is_down(PadButton::South) && both.is_down(PadButton::Right));
        assert!(!both.is_down(PadButton::Left));
        assert_eq!(both.with(PadButton::Right, false), held);
        assert_eq!(held.with(PadButton::South, true), held);
    }

    #[test]
    fn a_bit_of_no_button_is_not_taken() {
        assert_eq!(PadButtons::from_bits(0x7FFF).unwrap().bits(), 0x7FFF);
        assert_eq!(PadButtons::from_bits(0x8000), None);
    }

    #[test]
    fn a_pad_with_anything_held_is_not_at_rest() {
        let pulled = Pad {
            right_trigger: 1,
            ..Pad::default()
        };

        assert!(Pad::default().is_at_rest());
        assert!(!pulled.is_at_rest());
    }
}

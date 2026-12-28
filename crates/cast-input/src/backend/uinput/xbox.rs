//! What a wired gamepad of the Xbox 360 is to Linux, as its driver there
//! (`xpad`) tells it.

use cast_frame::{Pad, PadButton, PadButtons};
use evdev::{
    AbsInfo, AbsoluteAxisCode, AbsoluteAxisEvent, BusType, InputEvent, InputId, KeyCode, KeyEvent,
    UinputAbsSetup,
};

/// Its name, by which some games know it.
pub(super) const NAME: &str = "Microsoft X-Box 360 pad";

/// The buttons that are keys to Linux. What it calls north and west are the
/// letters Y and X, and on this gamepad they are the other way around.
const BUTTONS: [(PadButton, KeyCode); 11] = [
    (PadButton::South, KeyCode::BTN_SOUTH),
    (PadButton::East, KeyCode::BTN_EAST),
    (PadButton::West, KeyCode::BTN_NORTH),
    (PadButton::North, KeyCode::BTN_WEST),
    (PadButton::Back, KeyCode::BTN_SELECT),
    (PadButton::Guide, KeyCode::BTN_MODE),
    (PadButton::Start, KeyCode::BTN_START),
    (PadButton::LeftStick, KeyCode::BTN_THUMBL),
    (PadButton::RightStick, KeyCode::BTN_THUMBR),
    (PadButton::LeftShoulder, KeyCode::BTN_TL),
    (PadButton::RightShoulder, KeyCode::BTN_TR),
];

/// By how much its driver says a stick may be off the middle untouched. The
/// kernel only passes it on to games.
const STICK_FLAT: i32 = 128;

/// The vendor, the product and the version of its USB device.
pub(super) fn id() -> InputId {
    InputId::new(BusType::BUS_USB, 0x045E, 0x028E, 0x0114)
}

/// The keys it has.
pub(super) fn keys() -> impl Iterator<Item = KeyCode> {
    BUTTONS.into_iter().map(|(_, key)| key)
}

/// The axes it has.
///
/// The driver has the kernel leave out what a stick trembles. Here that is
/// not asked for: what the client says of a stick is done as it is.
pub(super) fn axes() -> [UinputAbsSetup; 8] {
    let axis = |code, least, most, flat| {
        UinputAbsSetup::new(code, AbsInfo::new(0, least, most, 0, flat, 0))
    };
    let stick = |code| axis(code, i16::MIN.into(), i16::MAX.into(), STICK_FLAT);
    let trigger = |code| axis(code, 0, u8::MAX.into(), 0);
    let cross = |code| axis(code, -1, 1, 0);
    [
        stick(AbsoluteAxisCode::ABS_X),
        stick(AbsoluteAxisCode::ABS_Y),
        trigger(AbsoluteAxisCode::ABS_Z),
        stick(AbsoluteAxisCode::ABS_RX),
        stick(AbsoluteAxisCode::ABS_RY),
        trigger(AbsoluteAxisCode::ABS_RZ),
        cross(AbsoluteAxisCode::ABS_HAT0X),
        cross(AbsoluteAxisCode::ABS_HAT0Y),
    ]
}

/// All that it says when it is held as `pad`. The kernel passes on what is
/// new of it.
pub(super) fn events(pad: Pad) -> Vec<InputEvent> {
    let buttons = pad.buttons;
    let keys = BUTTONS.map(|(button, key)| *KeyEvent::new(key, buttons.is_down(button).into()));
    let axes = [
        (AbsoluteAxisCode::ABS_X, pad.left.x.into()),
        (AbsoluteAxisCode::ABS_Y, pad.left.y.into()),
        (AbsoluteAxisCode::ABS_Z, pad.left_trigger.into()),
        (AbsoluteAxisCode::ABS_RX, pad.right.x.into()),
        (AbsoluteAxisCode::ABS_RY, pad.right.y.into()),
        (AbsoluteAxisCode::ABS_RZ, pad.right_trigger.into()),
        (
            AbsoluteAxisCode::ABS_HAT0X,
            along(buttons, PadButton::Left, PadButton::Right),
        ),
        (
            AbsoluteAxisCode::ABS_HAT0Y,
            along(buttons, PadButton::Up, PadButton::Down),
        ),
    ]
    .map(|(axis, value)| *AbsoluteAxisEvent::new(axis, value));
    [&keys[..], &axes].concat()
}

/// Where the cross is between two of its ends that face each other.
fn along(buttons: PadButtons, less: PadButton, more: PadButton) -> i32 {
    i32::from(buttons.is_down(more)) - i32::from(buttons.is_down(less))
}

#[cfg(test)]
mod tests {
    use cast_frame::Stick;

    use super::*;

    /// What of `pad` is not as on one at rest, as code and value.
    fn told_of(pad: Pad) -> Vec<(u16, i32)> {
        let rest = events(Pad::default());
        events(pad)
            .iter()
            .zip(&rest)
            .filter(|(told, rest)| told.value() != rest.value())
            .map(|(told, _)| (told.code(), told.value()))
            .collect()
    }

    #[test]
    fn a_pad_at_rest_has_every_button_up_and_every_axis_at_nought() {
        let events = events(Pad::default());

        assert_eq!(events.len(), 19);
        assert!(events.iter().all(|event| event.value() == 0));
    }

    #[test]
    fn every_button_is_the_one_the_driver_of_a_real_pad_tells() {
        // The codes of `linux/input-event-codes.h`, with the names the
        // driver uses.
        for (button, code, value) in [
            (PadButton::South, 0x130, 1),         // BTN_A
            (PadButton::East, 0x131, 1),          // BTN_B
            (PadButton::West, 0x133, 1),          // BTN_X
            (PadButton::North, 0x134, 1),         // BTN_Y
            (PadButton::LeftShoulder, 0x136, 1),  // BTN_TL
            (PadButton::RightShoulder, 0x137, 1), // BTN_TR
            (PadButton::Back, 0x13A, 1),          // BTN_SELECT
            (PadButton::Start, 0x13B, 1),         // BTN_START
            (PadButton::Guide, 0x13C, 1),         // BTN_MODE
            (PadButton::LeftStick, 0x13D, 1),     // BTN_THUMBL
            (PadButton::RightStick, 0x13E, 1),    // BTN_THUMBR
            (PadButton::Left, 0x10, -1),          // ABS_HAT0X
            (PadButton::Right, 0x10, 1),
            (PadButton::Up, 0x11, -1), // ABS_HAT0Y
            (PadButton::Down, 0x11, 1),
        ] {
            let pad = Pad {
                buttons: PadButtons::default().with(button, true),
                ..Pad::default()
            };
            assert_eq!(told_of(pad), [(code, value)], "{button:?}");
        }
    }

    #[test]
    fn sticks_and_triggers_are_told_as_they_are_over_their_whole_range() {
        let pad = Pad {
            left: Stick {
                x: i16::MIN,
                y: i16::MAX,
            },
            right: Stick { x: 1, y: -1 },
            left_trigger: 1,
            right_trigger: u8::MAX,
            ..Pad::default()
        };

        let expected = [
            (0, -32_768), // ABS_X
            (1, 32_767),  // ABS_Y
            (2, 1),       // ABS_Z
            (3, 1),       // ABS_RX
            (4, -1),      // ABS_RY
            (5, 255),     // ABS_RZ
        ];
        assert_eq!(told_of(pad), expected);
    }
}

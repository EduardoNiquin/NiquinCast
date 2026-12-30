//! Binary encoding of what a user does: an [`Input`], tag included.

use cast_frame::{Button, Input, Key, Motion, Place, Switch, Wheel};

use super::{Reader, pad};
use crate::ProtoError;

const TAG_POINTER: u8 = 0x09;
const TAG_WHEEL: u8 = 0x0A;
const TAG_BUTTON: u8 = 0x0B;
const TAG_KEY: u8 = 0x0C;
const TAG_LET_GO: u8 = 0x0D;
const TAG_MOTION: u8 = 0x0E;
const TAG_NEXT_DISPLAY: u8 = 0x17;

const BUTTON_LEFT: u8 = 0x00;
const BUTTON_RIGHT: u8 = 0x01;
const BUTTON_MIDDLE: u8 = 0x02;
const BUTTON_BACK: u8 = 0x03;
const BUTTON_FORWARD: u8 = 0x04;

pub(super) fn encode(input: Input) -> Vec<u8> {
    match input {
        Input::Pointer(Place { x, y }) => {
            [&[TAG_POINTER][..], &x.to_le_bytes(), &y.to_le_bytes()].concat()
        }
        Input::Motion(Motion { right, down }) => {
            [&[TAG_MOTION][..], &right.to_le_bytes(), &down.to_le_bytes()].concat()
        }
        Input::Wheel(Wheel { right, down }) => {
            [&[TAG_WHEEL][..], &right.to_le_bytes(), &down.to_le_bytes()].concat()
        }
        Input::Down(switch) => encode_switch(switch, true),
        Input::Up(switch) => encode_switch(switch, false),
        Input::Pad(slot, held) => pad::encode(slot, held),
        Input::LetGo => vec![TAG_LET_GO],
        Input::NextDisplay => vec![TAG_NEXT_DISPLAY],
    }
}

fn encode_switch(switch: Switch, down: bool) -> Vec<u8> {
    let (tag, which) = match switch {
        Switch::Button(button) => (TAG_BUTTON, button_id(button)),
        Switch::Key(Key(usage)) => (TAG_KEY, usage),
    };
    vec![tag, which, u8::from(down)]
}

/// Reads the fields of the input that `tag` announces.
pub(super) fn decode(tag: u8, reader: &mut Reader<'_>) -> Result<Input, ProtoError> {
    let switch = match tag {
        TAG_POINTER => {
            let x = u16::from_le_bytes(reader.array()?);
            let y = u16::from_le_bytes(reader.array()?);
            return Ok(Input::Pointer(Place { x, y }));
        }
        TAG_MOTION => {
            let right = i32::from_le_bytes(reader.array()?);
            let down = i32::from_le_bytes(reader.array()?);
            return Ok(Input::Motion(Motion { right, down }));
        }
        TAG_WHEEL => {
            let right = i16::from_le_bytes(reader.array()?);
            let down = i16::from_le_bytes(reader.array()?);
            return Ok(Input::Wheel(Wheel { right, down }));
        }
        pad::TAG_PAD => return pad::decode(reader),
        pad::TAG_PAD_GONE => return pad::decode_gone(reader),
        TAG_LET_GO => return Ok(Input::LetGo),
        TAG_NEXT_DISPLAY => return Ok(Input::NextDisplay),
        TAG_BUTTON => Switch::Button(button_from_id(reader.u8()?)?),
        TAG_KEY => Switch::Key(Key(reader.u8()?)),
        tag => return Err(ProtoError::UnknownMessage(tag)),
    };
    Ok(if reader.yes_or_no()? {
        Input::Down(switch)
    } else {
        Input::Up(switch)
    })
}

const fn button_id(button: Button) -> u8 {
    match button {
        Button::Left => BUTTON_LEFT,
        Button::Right => BUTTON_RIGHT,
        Button::Middle => BUTTON_MIDDLE,
        Button::Back => BUTTON_BACK,
        Button::Forward => BUTTON_FORWARD,
    }
}

const fn button_from_id(id: u8) -> Result<Button, ProtoError> {
    match id {
        BUTTON_LEFT => Ok(Button::Left),
        BUTTON_RIGHT => Ok(Button::Right),
        BUTTON_MIDDLE => Ok(Button::Middle),
        BUTTON_BACK => Ok(Button::Back),
        BUTTON_FORWARD => Ok(Button::Forward),
        _ => Err(ProtoError::UnknownButton(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    /// Checks that `input` travels as `expected`, and that no byte of it
    /// can be left out or added.
    fn travels_as(input: Input, expected: &[u8]) {
        let message = Message::Input(input);

        assert_eq!(message.encode(), expected);
        assert_eq!(Message::decode(expected.to_vec()), Ok(message));
        assert_eq!(
            Message::decode([expected, &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
        for length in 1..expected.len() {
            assert_eq!(
                Message::decode(expected[..length].to_vec()),
                Err(ProtoError::Truncated),
                "{length} bytes of {input:?}"
            );
        }
    }

    #[test]
    fn a_pointer_has_the_documented_layout() {
        let place = Place {
            x: 0x0102,
            y: 0x0A0B,
        };

        travels_as(Input::Pointer(place), &[0x09, 0x02, 0x01, 0x0B, 0x0A]);
    }

    #[test]
    fn a_motion_has_the_documented_layout_in_both_directions() {
        let motion = Motion {
            right: 0x0102_0304,
            down: -2,
        };

        travels_as(
            Input::Motion(motion),
            &[0x0E, 0x04, 0x03, 0x02, 0x01, 0xFE, 0xFF, 0xFF, 0xFF],
        );
    }

    #[test]
    fn a_wheel_has_the_documented_layout_in_both_directions() {
        let turned = |right, down| Input::Wheel(Wheel { right, down });

        travels_as(turned(0, Wheel::NOTCH), &[0x0A, 0, 0, 120, 0]);
        travels_as(turned(-2, 0x0102), &[0x0A, 0xFE, 0xFF, 0x02, 0x01]);
    }

    #[test]
    fn a_button_has_the_documented_layout() {
        for (button, id) in [
            (Button::Left, 0),
            (Button::Right, 1),
            (Button::Middle, 2),
            (Button::Back, 3),
            (Button::Forward, 4),
        ] {
            let button = Switch::Button(button);
            travels_as(Input::Down(button), &[0x0B, id, 1]);
            travels_as(Input::Up(button), &[0x0B, id, 0]);
        }
    }

    #[test]
    fn a_key_has_the_documented_layout_whatever_key_it_is() {
        for usage in 0..=u8::MAX {
            let key = Switch::Key(Key(usage));
            travels_as(Input::Down(key), &[0x0C, usage, 1]);
            travels_as(Input::Up(key), &[0x0C, usage, 0]);
        }
    }

    #[test]
    fn letting_go_and_asking_for_another_display_are_their_tags_and_nothing_else() {
        travels_as(Input::LetGo, &[0x0D]);
        travels_as(Input::NextDisplay, &[0x17]);
    }

    #[test]
    fn what_no_user_can_do_is_an_error() {
        for (bytes, error) in [
            (vec![0x0B, 5, 1], ProtoError::UnknownButton(5)),
            (vec![0x0B, 0, 2], ProtoError::NeitherYesNorNo(2)),
            (vec![0x0C, 4, 0xFF], ProtoError::NeitherYesNorNo(0xFF)),
            (vec![0x0F], ProtoError::UnknownMessage(0x0F)),
        ] {
            assert_eq!(Message::decode(bytes), Err(error));
        }
    }
}

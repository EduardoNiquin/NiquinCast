//! Binary encoding of what concerns gamepads, tags included: how one is
//! held, that it is gone, and how strongly it is to rumble.

use cast_frame::{Input, Pad, PadButtons, PadSlot, Rumble, Stick};

use super::Reader;
use crate::ProtoError;

pub(super) const TAG_PAD: u8 = 0x14;
pub(super) const TAG_PAD_GONE: u8 = 0x15;
pub(super) const TAG_RUMBLE: u8 = 0x16;

/// Encodes that the gamepad at `slot` is held as `held`, or is gone.
pub(super) fn encode(slot: PadSlot, held: Option<Pad>) -> Vec<u8> {
    let Some(pad) = held else {
        return vec![TAG_PAD_GONE, slot.number()];
    };
    let mut bytes = vec![TAG_PAD, slot.number()];
    bytes.extend(pad.buttons.bits().to_le_bytes());
    for along in [pad.left.x, pad.left.y, pad.right.x, pad.right.y] {
        bytes.extend(along.to_le_bytes());
    }
    bytes.extend([pad.left_trigger, pad.right_trigger]);
    bytes
}

/// Reads the fields after [`TAG_PAD`].
pub(super) fn decode(reader: &mut Reader<'_>) -> Result<Input, ProtoError> {
    let slot = slot(reader)?;
    let buttons = u16::from_le_bytes(reader.array()?);
    let buttons = PadButtons::from_bits(buttons).ok_or(ProtoError::UnknownPadButtons(buttons))?;
    let pad = Pad {
        buttons,
        left: stick(reader)?,
        right: stick(reader)?,
        left_trigger: reader.u8()?,
        right_trigger: reader.u8()?,
    };
    Ok(Input::Pad(slot, Some(pad)))
}

/// Reads the field after [`TAG_PAD_GONE`].
pub(super) fn decode_gone(reader: &mut Reader<'_>) -> Result<Input, ProtoError> {
    Ok(Input::Pad(slot(reader)?, None))
}

pub(super) fn encode_rumble(slot: PadSlot, rumble: Rumble) -> Vec<u8> {
    let [strong, weak] = [rumble.strong, rumble.weak].map(u16::to_le_bytes);
    [&[TAG_RUMBLE, slot.number()][..], &strong, &weak].concat()
}

/// Reads the fields after [`TAG_RUMBLE`].
pub(super) fn decode_rumble(reader: &mut Reader<'_>) -> Result<(PadSlot, Rumble), ProtoError> {
    let slot = slot(reader)?;
    let strong = u16::from_le_bytes(reader.array()?);
    let weak = u16::from_le_bytes(reader.array()?);
    Ok((slot, Rumble { strong, weak }))
}

fn slot(reader: &mut Reader<'_>) -> Result<PadSlot, ProtoError> {
    let number = reader.u8()?;
    PadSlot::numbered(number).ok_or(ProtoError::UnknownPad(number))
}

fn stick(reader: &mut Reader<'_>) -> Result<Stick, ProtoError> {
    let x = i16::from_le_bytes(reader.array()?);
    let y = i16::from_le_bytes(reader.array()?);
    Ok(Stick { x, y })
}

#[cfg(test)]
mod tests {
    use cast_frame::PadButton;

    use super::*;
    use crate::Message;

    /// Checks that `message` travels as `expected`, and that no byte of it
    /// can be left out or added.
    fn travels_as(message: &Message, expected: &[u8]) {
        assert_eq!(message.encode(), expected);
        assert_eq!(Message::decode(expected.to_vec()).as_ref(), Ok(message));
        assert_eq!(
            Message::decode([expected, &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
        for length in 1..expected.len() {
            assert_eq!(
                Message::decode(expected[..length].to_vec()),
                Err(ProtoError::Truncated),
                "{length} bytes of {message:?}"
            );
        }
    }

    #[test]
    fn a_pad_has_the_documented_layout() {
        let held = Pad {
            buttons: PadButtons::default()
                .with(PadButton::East, true)
                .with(PadButton::Right, true),
            left: Stick { x: 1, y: -2 },
            right: Stick {
                x: i16::MIN,
                y: i16::MAX,
            },
            left_trigger: 7,
            right_trigger: 255,
        };

        #[rustfmt::skip]
        let expected = [
            0x14, // tag
            2, // slot
            0x02, 0x40, // buttons
            0x01, 0x00, 0xFE, 0xFF, // left stick
            0x00, 0x80, 0xFF, 0x7F, // right stick
            7, 255, // triggers
        ];
        travels_as(
            &Message::Input(Input::Pad(PadSlot::ALL[2], Some(held))),
            &expected,
        );
    }

    #[test]
    fn a_pad_that_is_gone_is_its_tag_and_its_slot() {
        let gone = Message::Input(Input::Pad(PadSlot::ALL[3], None));

        travels_as(&gone, &[0x15, 3]);
    }

    #[test]
    fn a_rumble_has_the_documented_layout() {
        let rumble = Rumble {
            strong: 0x0102,
            weak: 0xFFFE,
        };

        travels_as(
            &Message::Rumble(PadSlot::ALL[1], rumble),
            &[0x16, 1, 0x02, 0x01, 0xFE, 0xFF],
        );
    }

    #[test]
    fn a_pad_that_no_client_has_is_an_error() {
        let mut held = Message::Input(Input::Pad(PadSlot::ALL[0], Some(Pad::default()))).encode();
        held[3] = 0x80;

        for (bytes, error) in [
            (held, ProtoError::UnknownPadButtons(0x8000)),
            (vec![0x14, 4], ProtoError::UnknownPad(4)),
            (vec![0x15, 0xFF], ProtoError::UnknownPad(0xFF)),
            (vec![0x16, 4, 0, 0, 0, 0], ProtoError::UnknownPad(4)),
        ] {
            assert_eq!(Message::decode(bytes), Err(error));
        }
    }
}

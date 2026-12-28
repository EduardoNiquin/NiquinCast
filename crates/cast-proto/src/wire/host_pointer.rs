//! Binary encoding of what a host says of its pointer: a [`HostPointer`],
//! tag included.

use cast_frame::{Place, PointerShape, Size};

use super::Reader;
use crate::{HostPointer, ProtoError};

const TAG_UNSEEN: u8 = 0x20;
const TAG_LOOKS: u8 = 0x21;
const TAG_LOOKS_NEW: u8 = 0x22;
const TAG_AT: u8 = 0x23;
const TAG_FOLLOWING: u8 = 0x24;
const TAG_HELD: u8 = 0x25;

/// The tags of these messages.
pub(super) const TAGS: std::ops::RangeInclusive<u8> = TAG_UNSEEN..=TAG_HELD;

pub(super) fn encode(pointer: &HostPointer) -> Vec<u8> {
    match pointer {
        HostPointer::Unseen => vec![TAG_UNSEEN],
        HostPointer::Looks { number } => vec![TAG_LOOKS, *number],
        HostPointer::LooksNew { number, shape } => {
            let (size, hotspot) = (shape.size(), shape.hotspot());
            let sides = [size.width, size.height, hotspot.0, hotspot.1].map(side);
            [&[TAG_LOOKS_NEW, *number], &sides[..], shape.pixels()].concat()
        }
        HostPointer::At(Place { x, y }) => {
            [&[TAG_AT][..], &x.to_le_bytes(), &y.to_le_bytes()].concat()
        }
        HostPointer::Following => vec![TAG_FOLLOWING],
        HostPointer::Held => vec![TAG_HELD],
    }
}

/// A length within a shape, of which the longest fits.
fn side(length: u32) -> u8 {
    const { assert!(PointerShape::MOST_SIDE <= 0xFF) };
    u8::try_from(length).unwrap_or(u8::MAX)
}

/// Reads the fields of the message that `tag`, one of [`TAGS`], announces.
pub(super) fn decode(tag: u8, reader: &mut Reader<'_>) -> Result<HostPointer, ProtoError> {
    match tag {
        TAG_UNSEEN => Ok(HostPointer::Unseen),
        TAG_LOOKS => {
            let number = number(reader)?;
            Ok(HostPointer::Looks { number })
        }
        TAG_LOOKS_NEW => {
            let number = number(reader)?;
            let [width, height, x, y] = reader.array()?.map(u32::from);
            let pixels = reader.rest().to_vec();
            let shape = PointerShape::new(Size::new(width, height), (x, y), pixels)
                .ok_or(ProtoError::Misshapen)?;
            Ok(HostPointer::LooksNew { number, shape })
        }
        TAG_AT => {
            let x = u16::from_le_bytes(reader.array()?);
            let y = u16::from_le_bytes(reader.array()?);
            Ok(HostPointer::At(Place { x, y }))
        }
        TAG_FOLLOWING => Ok(HostPointer::Following),
        TAG_HELD => Ok(HostPointer::Held),
        tag => Err(ProtoError::UnknownMessage(tag)),
    }
}

fn number(reader: &mut Reader<'_>) -> Result<u8, ProtoError> {
    let number = reader.u8()?;
    if number < HostPointer::SHAPES {
        Ok(number)
    } else {
        Err(ProtoError::NoSuchShape(number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    /// Checks that `pointer` travels as `expected`.
    fn travels_as(pointer: HostPointer, expected: &[u8]) {
        let message = Message::HostPointer(pointer);

        assert_eq!(message.encode(), expected);
        assert_eq!(Message::decode(expected.to_vec()), Ok(message));
    }

    #[test]
    fn what_a_host_says_of_its_pointer_has_the_documented_layout() {
        let place = Place {
            x: 0x0102,
            y: 0x0A0B,
        };
        for (pointer, expected) in [
            (HostPointer::Unseen, &[0x20][..]),
            (HostPointer::Looks { number: 63 }, &[0x21, 63]),
            (HostPointer::At(place), &[0x23, 0x02, 0x01, 0x0B, 0x0A]),
            (HostPointer::Following, &[0x24]),
            (HostPointer::Held, &[0x25]),
        ] {
            travels_as(pointer, expected);

            assert_eq!(
                Message::decode([expected, &[0]].concat()),
                Err(ProtoError::TrailingBytes)
            );
            for length in 1..expected.len() {
                assert_eq!(
                    Message::decode(expected[..length].to_vec()),
                    Err(ProtoError::Truncated)
                );
            }
        }
    }

    #[test]
    fn a_shape_has_the_documented_layout() {
        let pixels = vec![1, 2, 3, 4, 5, 6, 7, 8];
        let shape = PointerShape::new(Size::new(1, 2), (0, 1), pixels).unwrap();

        #[rustfmt::skip]
        let expected = [
            0x22, // tag
            0x05, // number
            1, 2, // width, height
            0, 1, // hotspot
            1, 2, 3, 4, // the first pixel: red, green, blue, alpha
            5, 6, 7, 8,
        ];
        travels_as(HostPointer::LooksNew { number: 5, shape }, &expected);
    }

    #[test]
    fn the_largest_shape_travels_whole() {
        let side = PointerShape::MOST_SIDE;
        let pixels = vec![7; 4 * 128 * 128];
        let shape = PointerShape::new(Size::new(side, side), (side - 1, 0), pixels).unwrap();
        let message = Message::HostPointer(HostPointer::LooksNew { number: 0, shape });

        assert_eq!(Message::decode(message.encode()), Ok(message));
    }

    #[test]
    fn what_is_no_shape_is_an_error() {
        for (bytes, error) in [
            (vec![0x21, 64], ProtoError::NoSuchShape(64)),
            (
                vec![0x22, 64, 1, 1, 0, 0, 1, 2, 3, 4],
                ProtoError::NoSuchShape(64),
            ),
            (vec![0x22, 0, 1, 1, 0], ProtoError::Truncated),
            // A pixel short, a byte too many, and a hotspot outside.
            (vec![0x22, 0, 1, 2, 0, 0, 1, 2, 3, 4], ProtoError::Misshapen),
            (
                vec![0x22, 0, 1, 1, 0, 0, 1, 2, 3, 4, 5],
                ProtoError::Misshapen,
            ),
            (vec![0x22, 0, 1, 1, 1, 0, 1, 2, 3, 4], ProtoError::Misshapen),
            (vec![0x26], ProtoError::UnknownMessage(0x26)),
        ] {
            assert_eq!(Message::decode(bytes), Err(error));
        }
    }
}

//! Binary encoding of a [`SoundPacket`], after its tag.

use cast_frame::EncodedSound;

use super::{Reader, micros};
use crate::{ProtoError, SoundPacket};

/// The most bytes that a piece of sound takes, which are those that its
/// length tells. Encoders make far less: a frame that is not compressed is
/// 3,840 bytes.
const MOST: usize = u16::MAX as usize;

/// Writes `packet` at the end of `bytes`.
pub(super) fn encode(packet: &SoundPacket, bytes: &mut Vec<u8>) {
    let SoundPacket { sound, before } = packet;
    // What does not fit is no sound of this protocol, and is left out: the
    // decoder says that the rest is none.
    let data = &sound.data[..sound.data.len().min(MOST)];
    let len = u16::try_from(data.len()).unwrap_or(u16::MAX);

    bytes.extend_from_slice(&sound.number.to_le_bytes());
    bytes.extend_from_slice(&micros(sound.pts));
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(data);
    if let Some(before) = before {
        bytes.extend_from_slice(&micros(before.pts));
        bytes.extend_from_slice(&before.data);
    }
}

/// Reads a packet up to the end of its message.
pub(super) fn decode(reader: &mut Reader<'_>) -> Result<SoundPacket, ProtoError> {
    let number = u64::from_le_bytes(reader.array()?);
    let pts = reader.time()?;
    let len = u16::from_le_bytes(reader.array()?);
    let data = reader.bytes(usize::from(len))?;
    let sound = EncodedSound {
        number,
        pts,
        data: data.to_vec().into(),
    };
    if reader.remaining.is_empty() {
        let before = None;
        return Ok(SoundPacket { sound, before });
    }
    let before = EncodedSound {
        number: number.checked_sub(1).ok_or(ProtoError::TrailingBytes)?,
        pts: reader.time()?,
        data: std::mem::take(&mut reader.remaining).to_vec().into(),
    };
    Ok(SoundPacket {
        sound,
        before: Some(before),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::{decode, encode};
    use super::*;
    use crate::Message;

    fn piece(number: u64, micros: u64, data: &[u8]) -> EncodedSound {
        EncodedSound {
            number,
            pts: Duration::from_micros(micros),
            data: data.to_vec().into(),
        }
    }

    fn message(sound: EncodedSound, before: Option<EncodedSound>) -> Message {
        Message::Sound(SoundPacket { sound, before })
    }

    #[test]
    fn sound_has_the_documented_layout() {
        let sound = piece(0x0102_0304_0506_0708, 0x0A0B_0C0D, &[7, 8, 9]);
        let before = piece(0x0102_0304_0506_0707, 0x0A0B_0C0C, &[5, 6]);

        #[rustfmt::skip]
        let expected = [
            0x11, // tag
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // number
            0x0D, 0x0C, 0x0B, 0x0A, 0, 0, 0, 0, // captured
            0x03, 0x00, // length
            7, 8, 9, // data
            0x0C, 0x0C, 0x0B, 0x0A, 0, 0, 0, 0, // the one before: captured
            5, 6, // its data
        ];
        let alone = message(sound.clone(), None);
        let both = message(sound, Some(before));
        assert_eq!(encode(&alone), expected[..22]);
        assert_eq!(encode(&both), expected);
        assert_eq!(decode(expected[..22].to_vec()), Ok(alone));
        assert_eq!(decode(expected.to_vec()), Ok(both));
    }

    #[test]
    fn sound_that_is_cut_short_is_an_error() {
        let whole = encode(&message(piece(1, 2, &[7, 8]), Some(piece(0, 1, &[]))));

        // Without what comes after the first piece it is whole again.
        let alone = 1 + 8 + 8 + 2 + 2;
        for len in (1..whole.len()).filter(|len| *len != alone) {
            assert_eq!(
                decode(whole[..len].to_vec()),
                Err(ProtoError::Truncated),
                "of {len} bytes"
            );
        }
        assert!(decode(whole[..alone].to_vec()).is_ok());
    }

    #[test]
    fn nothing_comes_before_the_first_piece() {
        let bytes = encode(&message(piece(0, 2, &[7]), Some(piece(0, 1, &[6]))));

        assert_eq!(decode(bytes), Err(ProtoError::TrailingBytes));
    }

    #[test]
    fn a_piece_too_long_to_tell_its_length_is_cut() {
        let long = piece(1, 2, &vec![7; MOST + 1]);
        let cut = piece(1, 2, &vec![7; MOST]);

        assert_eq!(decode(encode(&message(long, None))), Ok(message(cut, None)));
    }
}

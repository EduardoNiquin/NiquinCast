//! Binary encoding of [`Message`]. Integers are little-endian.

use std::time::Duration;

use cast_frame::{Codec, EncodedFrame};

use crate::{Message, ProtoError, VideoPacket};

const TAG_HELLO: u8 = 0x01;
const TAG_VIDEO: u8 = 0x02;

/// Opens every greeting, so a stray connection is rejected immediately.
const MAGIC: [u8; 4] = *b"NQCT";

const FLAG_KEYFRAME: u8 = 0b0000_0001;

const CODEC_RAW: u8 = 0x00;

/// Bytes before the payload: tag, sequence, timestamp, flags and codec.
const VIDEO_HEADER_LEN: usize = 1 + 8 + 8 + 1 + 1;

pub(crate) fn encode(message: &Message) -> Vec<u8> {
    match message {
        Message::Hello { version } => {
            let mut bytes = vec![TAG_HELLO];
            bytes.extend_from_slice(&MAGIC);
            bytes.extend_from_slice(&version.to_le_bytes());
            bytes
        }
        Message::Video(VideoPacket { sequence, frame }) => {
            // Timestamps beyond the range of the wire field cannot occur in
            // practice (584,000 years); saturate rather than fail.
            let pts_micros = u64::try_from(frame.pts.as_micros()).unwrap_or(u64::MAX);
            let flags = if frame.keyframe { FLAG_KEYFRAME } else { 0 };

            let mut bytes = Vec::with_capacity(VIDEO_HEADER_LEN + frame.data.len());
            bytes.push(TAG_VIDEO);
            bytes.extend_from_slice(&sequence.to_le_bytes());
            bytes.extend_from_slice(&pts_micros.to_le_bytes());
            bytes.push(flags);
            bytes.push(codec_id(frame.codec));
            bytes.extend_from_slice(&frame.data);
            bytes
        }
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Message, ProtoError> {
    let mut reader = Reader { remaining: bytes };

    match reader.u8()? {
        TAG_HELLO => {
            if reader.array::<4>()? != MAGIC {
                return Err(ProtoError::BadMagic);
            }
            let version = u16::from_le_bytes(reader.array()?);
            if !reader.remaining.is_empty() {
                return Err(ProtoError::TrailingBytes);
            }
            Ok(Message::Hello { version })
        }
        TAG_VIDEO => {
            let sequence = u64::from_le_bytes(reader.array()?);
            let pts = Duration::from_micros(u64::from_le_bytes(reader.array()?));
            let keyframe = reader.u8()? & FLAG_KEYFRAME != 0;
            let codec = codec_from_id(reader.u8()?)?;
            let frame = EncodedFrame {
                codec,
                keyframe,
                pts,
                data: reader.remaining.to_vec(),
            };
            Ok(Message::Video(VideoPacket { sequence, frame }))
        }
        tag => Err(ProtoError::UnknownMessage(tag)),
    }
}

const fn codec_id(codec: Codec) -> u8 {
    match codec {
        Codec::Raw => CODEC_RAW,
    }
}

const fn codec_from_id(id: u8) -> Result<Codec, ProtoError> {
    match id {
        CODEC_RAW => Ok(Codec::Raw),
        _ => Err(ProtoError::UnknownCodec(id)),
    }
}

/// Consumes a message front to back.
struct Reader<'a> {
    remaining: &'a [u8],
}

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], ProtoError> {
        let (head, rest) = self
            .remaining
            .split_first_chunk::<N>()
            .ok_or(ProtoError::Truncated)?;
        self.remaining = rest;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, ProtoError> {
        self.array::<1>().map(|[byte]| byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(keyframe: bool, data: Vec<u8>) -> Message {
        let pts = Duration::from_micros(16_667);
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe,
            pts,
            data,
        };
        Message::Video(VideoPacket {
            sequence: 0x0102_0304_0506_0708,
            frame,
        })
    }

    #[test]
    fn hello_round_trips() {
        let message = Message::Hello { version: 0x1234 };

        assert_eq!(decode(&encode(&message)), Ok(message));
    }

    #[test]
    fn video_round_trips() {
        for message in [video(true, vec![9, 8, 7]), video(false, Vec::new())] {
            assert_eq!(decode(&encode(&message)), Ok(message));
        }
    }

    #[test]
    fn the_version_is_the_one_the_protocol_document_names() {
        // Spelled out: a new version is a decision, and the document has
        // to say what changed.
        assert_eq!(crate::PROTOCOL_VERSION, 4);
    }

    #[test]
    fn flag_bits_that_mean_nothing_yet_are_ignored() {
        let flags_at = VIDEO_HEADER_LEN - 2;
        for (flags, keyframe) in [(0xFE, false), (0xFF, true)] {
            let mut bytes = encode(&video(false, vec![1]));
            bytes[flags_at] = flags;

            assert_eq!(decode(&bytes), Ok(video(keyframe, vec![1])));
        }
    }

    #[test]
    fn hello_has_the_documented_layout() {
        let bytes = encode(&Message::Hello { version: 0x1234 });

        assert_eq!(bytes, [0x01, b'N', b'Q', b'C', b'T', 0x34, 0x12]);
    }

    #[test]
    fn video_has_the_documented_layout() {
        let bytes = encode(&video(true, vec![0xAA, 0xBB]));

        let expected = [
            0x02, // tag
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // sequence
            0x1B, 0x41, 0, 0, 0, 0, 0, 0,    // timestamp: 16,667 µs
            0x01, // flags: keyframe
            0x00, // codec: raw
            0xAA, 0xBB, // payload
        ];
        assert_eq!(bytes, expected);
        assert_eq!(VIDEO_HEADER_LEN, expected.len() - 2);
    }

    #[test]
    fn sub_microsecond_precision_is_dropped() {
        let pts = Duration::from_nanos(1_999);
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts,
            data: Vec::new(),
        };
        let message = Message::Video(VideoPacket { sequence: 0, frame });

        let Ok(Message::Video(packet)) = decode(&encode(&message)) else {
            panic!("a video message must decode as video");
        };
        assert_eq!(packet.frame.pts, Duration::from_micros(1));
    }

    #[test]
    fn invalid_messages_are_rejected() {
        let hello = encode(&Message::Hello { version: 1 });
        let video = encode(&video(true, Vec::new()));

        assert_eq!(decode(&[]), Err(ProtoError::Truncated));
        assert_eq!(decode(&[0x7F]), Err(ProtoError::UnknownMessage(0x7F)));
        assert_eq!(
            decode(&hello[..hello.len() - 1]),
            Err(ProtoError::Truncated)
        );
        assert_eq!(
            decode(&[&hello[..], &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
        assert_eq!(
            decode(&video[..video.len() - 1]),
            Err(ProtoError::Truncated)
        );

        let mut wrong_magic = hello.clone();
        wrong_magic[1] = b'X';
        assert_eq!(decode(&wrong_magic), Err(ProtoError::BadMagic));

        let mut wrong_codec = video.clone();
        *wrong_codec.last_mut().unwrap() = 0xFF;
        assert_eq!(decode(&wrong_codec), Err(ProtoError::UnknownCodec(0xFF)));
    }
}

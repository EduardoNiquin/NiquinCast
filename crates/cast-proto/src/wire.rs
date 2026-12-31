//! Binary encoding of [`Message`]. Integers are little-endian.

mod host_pointer;
mod input;
mod pad;
mod pairing;
mod sound;

use std::num::NonZeroU16;
use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Payload};

use crate::{Message, PROTOCOL_VERSION, ProtoError, Refusal, VideoPacket, Window};

const TAG_HELLO: u8 = 0x01;
const TAG_VIDEO: u8 = 0x02;
const TAG_KEYFRAME_REQUEST: u8 = 0x03;
const TAG_PING: u8 = 0x04;
const TAG_PONG: u8 = 0x05;
const TAG_DECODE_RATE: u8 = 0x06;
const TAG_MISSING: u8 = 0x07;
const TAG_CONTROL: u8 = 0x08;
const TAG_REFUSED: u8 = 0x10;
const TAG_SOUND: u8 = 0x11;
const TAG_DISPLAY_RATE: u8 = 0x18;
// The other tags are those of what a user does, in `input`, of their
// gamepads, in `pad`, of what a host says of its pointer, in
// `host_pointer`, and of how two machines pair, in `pairing`.

/// Opens every greeting, so a stray connection is rejected immediately.
/// This, the tag before it and the version after it are read by every
/// version of the protocol there will be, and never change.
const MAGIC: [u8; 4] = *b"NQCT";

const FLAG_KEYFRAME: u8 = 0b0000_0001;

const CODEC_RAW: u8 = 0x00;
const CODEC_H264: u8 = 0x01;
const CODEC_HEVC: u8 = 0x02;

const REFUSED_BUSY: u8 = 0x00;
const REFUSED_NO_SCREEN: u8 = 0x01;
const REFUSED_REPLACED: u8 = 0x02;
const REFUSED_UNPAIRED: u8 = 0x03;
const REFUSED_NOT_INVITING: u8 = 0x04;
const REFUSED_WRONG_CODE: u8 = 0x05;
const REFUSED_SCREEN_LOST: u8 = 0x06;
const REFUSED_RIGHTS_CHANGED: u8 = 0x07;

/// Bytes before the payload: tag, sequence, the frame it is independent
/// from, the two times, flags and codec.
const VIDEO_HEADER_LEN: usize = 1 + 8 + 8 + 8 + 8 + 1 + 1;

pub(crate) fn encode(message: &Message) -> Vec<u8> {
    match message {
        Message::Hello {
            version,
            codecs,
            window,
        } => {
            // The count is one byte. There are fewer codecs than it can
            // tell, and one named twice says nothing new: what does not
            // fit is left out rather than refused.
            let count = u8::try_from(codecs.len()).unwrap_or(u8::MAX);

            let mut bytes = vec![TAG_HELLO];
            bytes.extend_from_slice(&MAGIC);
            bytes.extend_from_slice(&version.to_le_bytes());
            bytes.push(count);
            bytes.extend(
                codecs
                    .iter()
                    .take(usize::from(count))
                    .map(|&codec| codec_id(codec)),
            );
            if let Some(Window { number, age }) = window {
                bytes.extend_from_slice(&number.to_le_bytes());
                bytes.extend_from_slice(&micros(*age));
            }
            bytes
        }
        Message::Video(packet) => {
            let VideoPacket {
                sequence,
                independent_from,
                sent,
                frame,
            } = packet;
            let flags = if frame.keyframe { FLAG_KEYFRAME } else { 0 };

            let mut bytes = Vec::with_capacity(VIDEO_HEADER_LEN + frame.data.len());
            bytes.push(TAG_VIDEO);
            bytes.extend_from_slice(&sequence.to_le_bytes());
            bytes.extend_from_slice(&independent_from.to_le_bytes());
            bytes.extend_from_slice(&micros(frame.pts));
            bytes.extend_from_slice(&micros(*sent));
            bytes.push(flags);
            bytes.push(codec_id(frame.codec));
            bytes.extend_from_slice(&frame.data);
            bytes
        }
        Message::Sound(packet) => {
            let mut bytes = vec![TAG_SOUND];
            sound::encode(packet, &mut bytes);
            bytes
        }
        Message::KeyframeRequest => vec![TAG_KEYFRAME_REQUEST],
        Message::Missing { since } => [&[TAG_MISSING][..], &since.to_le_bytes()].concat(),
        Message::Ping { asked } => [&[TAG_PING][..], &micros(*asked)].concat(),
        Message::DecodeRate { most } => {
            // No limit travels as none at all: a rate of zero means
            // nothing else.
            let most = most.map_or(0, NonZeroU16::get);
            [&[TAG_DECODE_RATE][..], &most.to_le_bytes()].concat()
        }
        Message::DisplayRate { refreshes } => {
            // As above.
            let refreshes = refreshes.map_or(0, NonZeroU16::get);
            [&[TAG_DISPLAY_RATE][..], &refreshes.to_le_bytes()].concat()
        }
        Message::Pong {
            asked,
            heard,
            answered,
        } => {
            let times = [micros(*asked), micros(*heard), micros(*answered)];
            [&[TAG_PONG][..], times.as_flattened()].concat()
        }
        Message::Control { allowed } => vec![TAG_CONTROL, u8::from(*allowed)],
        Message::Input(input) => input::encode(*input),
        Message::Rumble(slot, rumble) => pad::encode_rumble(*slot, *rumble),
        Message::Refused(refusal) => vec![TAG_REFUSED, refusal_id(*refusal)],
        Message::HostPointer(pointer) => host_pointer::encode(pointer),
        Message::Pairing(pairing) => pairing::encode(pairing),
    }
}

/// A time as it travels: in whole microseconds.
///
/// One beyond the range of the field cannot occur in practice (584,000
/// years); it saturates rather than fail.
fn micros(time: Duration) -> [u8; 8] {
    u64::try_from(time.as_micros())
        .unwrap_or(u64::MAX)
        .to_le_bytes()
}

pub(crate) fn decode(bytes: Vec<u8>) -> Result<Message, ProtoError> {
    let mut reader = Reader { remaining: &bytes };

    match reader.u8()? {
        TAG_HELLO => decode_hello(&mut reader),
        TAG_VIDEO => {
            let sequence = u64::from_le_bytes(reader.array()?);
            let independent_from = u64::from_le_bytes(reader.array()?);
            if independent_from > sequence {
                return Err(ProtoError::IndependentOfLaterFrames);
            }
            let pts = reader.time()?;
            let sent = reader.time()?;
            let keyframe = reader.u8()? & FLAG_KEYFRAME != 0;
            let codec = codec_from_id(reader.u8()?)?;
            // The rest is the payload, which stays in the message.
            let header = bytes.len() - reader.remaining.len();
            let frame = EncodedFrame {
                codec,
                keyframe,
                pts,
                data: Payload::after(bytes, header),
            };
            Ok(Message::Video(VideoPacket {
                sequence,
                independent_from,
                sent,
                frame,
            }))
        }
        TAG_SOUND => sound::decode(&mut reader).map(Message::Sound),
        TAG_KEYFRAME_REQUEST => reader.finished(Message::KeyframeRequest),
        TAG_MISSING => {
            let since = u64::from_le_bytes(reader.array()?);
            reader.finished(Message::Missing { since })
        }
        TAG_PING => {
            let asked = reader.time()?;
            reader.finished(Message::Ping { asked })
        }
        TAG_DECODE_RATE => {
            let most = NonZeroU16::new(u16::from_le_bytes(reader.array()?));
            reader.finished(Message::DecodeRate { most })
        }
        TAG_DISPLAY_RATE => {
            let refreshes = NonZeroU16::new(u16::from_le_bytes(reader.array()?));
            reader.finished(Message::DisplayRate { refreshes })
        }
        TAG_PONG => {
            let asked = reader.time()?;
            let heard = reader.time()?;
            let answered = reader.time()?;
            reader.finished(Message::Pong {
                asked,
                heard,
                answered,
            })
        }
        TAG_CONTROL => {
            let allowed = reader.yes_or_no()?;
            reader.finished(Message::Control { allowed })
        }
        pad::TAG_RUMBLE => {
            let (slot, rumble) = pad::decode_rumble(&mut reader)?;
            reader.finished(Message::Rumble(slot, rumble))
        }
        TAG_REFUSED => {
            let refusal = refusal_from_id(reader.u8()?)?;
            reader.finished(Message::Refused(refusal))
        }
        pairing::TAG_SHARE => {
            let share = pairing::decode_share(&mut reader)?;
            reader.finished(Message::Pairing(share))
        }
        pairing::TAG_PROOF => {
            let proof = pairing::decode_proof(&mut reader)?;
            reader.finished(Message::Pairing(proof))
        }
        pairing::TAG_FOUND_THROUGH => {
            pairing::decode_found_through(&mut reader).map(Message::Pairing)
        }
        tag if host_pointer::TAGS.contains(&tag) => {
            let pointer = host_pointer::decode(tag, &mut reader)?;
            reader.finished(Message::HostPointer(pointer))
        }
        tag => {
            let input = input::decode(tag, &mut reader)?;
            reader.finished(Message::Input(input))
        }
    }
}

/// Reads what follows the tag of a greeting.
fn decode_hello(reader: &mut Reader<'_>) -> Result<Message, ProtoError> {
    if reader.array::<4>()? != MAGIC {
        return Err(ProtoError::BadMagic);
    }
    let version = u16::from_le_bytes(reader.array()?);
    // What follows the version belongs to that version. Read by
    // the rules of another, it would be an error that hides the
    // real one: the versions differ.
    if version != PROTOCOL_VERSION {
        return Ok(Message::Hello {
            version,
            codecs: Vec::new(),
            window: None,
        });
    }
    let count = reader.u8()?;
    let codecs = (0..count)
        .map(|_| codec_from_id(reader.u8()?))
        .collect::<Result<_, _>>()?;
    let window = if reader.remaining.is_empty() {
        None
    } else {
        Some(Window {
            number: u64::from_le_bytes(reader.array()?),
            age: reader.time()?,
        })
    };
    reader.finished(Message::Hello {
        version,
        codecs,
        window,
    })
}

const fn codec_id(codec: Codec) -> u8 {
    match codec {
        Codec::Raw => CODEC_RAW,
        Codec::H264 => CODEC_H264,
        Codec::Hevc => CODEC_HEVC,
    }
}

const fn codec_from_id(id: u8) -> Result<Codec, ProtoError> {
    match id {
        CODEC_RAW => Ok(Codec::Raw),
        CODEC_H264 => Ok(Codec::H264),
        CODEC_HEVC => Ok(Codec::Hevc),
        _ => Err(ProtoError::UnknownCodec(id)),
    }
}

const fn refusal_id(refusal: Refusal) -> u8 {
    match refusal {
        Refusal::Busy => REFUSED_BUSY,
        Refusal::NoScreen => REFUSED_NO_SCREEN,
        Refusal::Replaced => REFUSED_REPLACED,
        Refusal::Unpaired => REFUSED_UNPAIRED,
        Refusal::NotInviting => REFUSED_NOT_INVITING,
        Refusal::WrongCode => REFUSED_WRONG_CODE,
        Refusal::ScreenLost => REFUSED_SCREEN_LOST,
        Refusal::RightsChanged => REFUSED_RIGHTS_CHANGED,
    }
}

const fn refusal_from_id(id: u8) -> Result<Refusal, ProtoError> {
    match id {
        REFUSED_BUSY => Ok(Refusal::Busy),
        REFUSED_NO_SCREEN => Ok(Refusal::NoScreen),
        REFUSED_REPLACED => Ok(Refusal::Replaced),
        REFUSED_UNPAIRED => Ok(Refusal::Unpaired),
        REFUSED_NOT_INVITING => Ok(Refusal::NotInviting),
        REFUSED_WRONG_CODE => Ok(Refusal::WrongCode),
        REFUSED_SCREEN_LOST => Ok(Refusal::ScreenLost),
        REFUSED_RIGHTS_CHANGED => Ok(Refusal::RightsChanged),
        _ => Err(ProtoError::UnknownRefusal(id)),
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

    fn bytes(&mut self, len: usize) -> Result<&[u8], ProtoError> {
        let (head, rest) = self
            .remaining
            .split_at_checked(len)
            .ok_or(ProtoError::Truncated)?;
        self.remaining = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, ProtoError> {
        self.array::<1>().map(|[byte]| byte)
    }

    fn yes_or_no(&mut self) -> Result<bool, ProtoError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(ProtoError::NeitherYesNorNo(other)),
        }
    }

    /// Everything that is left.
    fn rest(&mut self) -> &[u8] {
        std::mem::take(&mut self.remaining)
    }

    fn time(&mut self) -> Result<Duration, ProtoError> {
        self.array()
            .map(u64::from_le_bytes)
            .map(Duration::from_micros)
    }

    /// `message`, of which every field has been read, unless bytes are left
    /// over.
    fn finished(&self, message: Message) -> Result<Message, ProtoError> {
        if self.remaining.is_empty() {
            Ok(message)
        } else {
            Err(ProtoError::TrailingBytes)
        }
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
            data: data.into(),
        };
        Message::Video(VideoPacket {
            sequence: 0x0102_0304_0506_0708,
            independent_from: 0x0102_0304_0506_0700,
            sent: Duration::from_millis(20),
            frame,
        })
    }

    fn hello(codecs: &[Codec]) -> Message {
        Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: codecs.to_vec(),
            window: None,
        }
    }

    #[test]
    fn hello_round_trips() {
        for message in [hello(&[Codec::Hevc, Codec::H264, Codec::Raw]), hello(&[])] {
            assert_eq!(decode(encode(&message)), Ok(message));
        }
    }

    #[test]
    fn a_keyframe_request_is_its_tag_and_nothing_else() {
        let bytes = encode(&Message::KeyframeRequest);

        assert_eq!(bytes, [0x03]);
        assert_eq!(decode(bytes), Ok(Message::KeyframeRequest));
        assert_eq!(decode(vec![0x03, 0x00]), Err(ProtoError::TrailingBytes));
    }

    #[test]
    fn a_report_of_missing_frames_is_its_tag_and_the_first_one() {
        let message = Message::Missing {
            since: 0x0102_0304_0506_0708,
        };

        let bytes = encode(&message);

        #[rustfmt::skip]
        let expected = [
            0x07, // tag
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // since
        ];
        assert_eq!(bytes, expected);
        assert_eq!(decode(bytes.clone()), Ok(message));
        assert_eq!(decode(bytes[..8].to_vec()), Err(ProtoError::Truncated));
        assert_eq!(
            decode([&bytes[..], &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
    }

    #[test]
    fn a_frame_independent_of_frames_after_itself_is_an_error() {
        let mut bytes = encode(&video(false, vec![1]));
        // Independent from one past its own number.
        bytes[9..17].copy_from_slice(&0x0102_0304_0506_0709_u64.to_le_bytes());

        assert_eq!(decode(bytes), Err(ProtoError::IndependentOfLaterFrames));
    }

    #[test]
    fn a_frame_may_be_independent_from_its_own_number_or_any_before_it() {
        for independent_from in [0, 1, 0x0102_0304_0506_0708] {
            let mut bytes = encode(&video(false, vec![1]));
            bytes[9..17].copy_from_slice(&u64::to_le_bytes(independent_from));

            let Ok(Message::Video(packet)) = decode(bytes) else {
                panic!("a video message must decode as video");
            };
            assert_eq!(packet.independent_from, independent_from);
        }
    }

    #[test]
    fn a_ping_and_its_pong_have_the_documented_layouts() {
        let asked = Duration::from_micros(0x0102_0304);
        let heard = Duration::from_micros(0x0A0B_0C0D_0E0F);
        let answered = Duration::from_micros(0x0A0B_0C0D_0E1F);
        let question = Message::Ping { asked };
        let answer = Message::Pong {
            asked,
            heard,
            answered,
        };

        #[rustfmt::skip]
        let expected_question = [
            0x04, // tag
            0x04, 0x03, 0x02, 0x01, 0, 0, 0, 0, // asked
        ];
        #[rustfmt::skip]
        let expected_answer = [
            0x05, // tag
            0x04, 0x03, 0x02, 0x01, 0, 0, 0, 0, // asked
            0x0F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A, 0, 0, // heard
            0x1F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A, 0, 0, // answered
        ];
        assert_eq!(encode(&question), expected_question);
        assert_eq!(encode(&answer), expected_answer);
        assert_eq!(decode(expected_question.to_vec()), Ok(question));
        assert_eq!(decode(expected_answer.to_vec()), Ok(answer));
    }

    #[test]
    fn whether_a_client_may_control_is_a_yes_or_a_no() {
        for (allowed, expected) in [(false, [0x08, 0x00]), (true, [0x08, 0x01])] {
            let message = Message::Control { allowed };

            assert_eq!(encode(&message), expected);
            assert_eq!(decode(expected.to_vec()), Ok(message));
        }
        assert_eq!(decode(vec![0x08, 2]), Err(ProtoError::NeitherYesNorNo(2)));
        assert_eq!(decode(vec![0x08]), Err(ProtoError::Truncated));
        assert_eq!(decode(vec![0x08, 1, 0]), Err(ProtoError::TrailingBytes));
    }

    #[test]
    fn a_refusal_is_its_tag_and_its_reason() {
        for (refusal, reason) in [
            (Refusal::Busy, 0x00),
            (Refusal::NoScreen, 0x01),
            (Refusal::Replaced, 0x02),
            (Refusal::Unpaired, 0x03),
            (Refusal::NotInviting, 0x04),
            (Refusal::WrongCode, 0x05),
            (Refusal::ScreenLost, 0x06),
            (Refusal::RightsChanged, 0x07),
        ] {
            let message = Message::Refused(refusal);

            assert_eq!(encode(&message), [0x10, reason]);
            assert_eq!(decode(vec![0x10, reason]), Ok(message));
        }
        assert_eq!(decode(vec![0x10, 8]), Err(ProtoError::UnknownRefusal(8)));
        assert_eq!(decode(vec![0x10]), Err(ProtoError::Truncated));
        assert_eq!(decode(vec![0x10, 0, 0]), Err(ProtoError::TrailingBytes));
    }

    #[test]
    fn a_ping_and_a_pong_are_exactly_their_fields() {
        let time = Duration::ZERO;
        let pong = Message::Pong {
            asked: time,
            heard: time,
            answered: time,
        };
        for message in [Message::Ping { asked: time }, pong] {
            let bytes = encode(&message);

            assert_eq!(
                decode(bytes[..bytes.len() - 1].to_vec()),
                Err(ProtoError::Truncated)
            );
            assert_eq!(
                decode([&bytes[..], &[0]].concat()),
                Err(ProtoError::TrailingBytes)
            );
        }
    }

    #[test]
    fn a_decode_rate_has_the_documented_layout() {
        let most = NonZeroU16::new(0x0124);
        let limited = Message::DecodeRate { most };
        let unlimited = Message::DecodeRate { most: None };

        #[rustfmt::skip]
        let expected_limited = [
            0x06, // tag
            0x24, 0x01, // most: 292 frames a second
        ];
        let expected_unlimited = [0x06, 0x00, 0x00];
        assert_eq!(encode(&limited), expected_limited);
        assert_eq!(encode(&unlimited), expected_unlimited);
        assert_eq!(decode(expected_limited.to_vec()), Ok(limited));
        assert_eq!(decode(expected_unlimited.to_vec()), Ok(unlimited));
    }

    #[test]
    fn a_decode_rate_is_exactly_its_field() {
        let bytes = encode(&Message::DecodeRate {
            most: NonZeroU16::new(40),
        });

        assert_eq!(decode(bytes[..2].to_vec()), Err(ProtoError::Truncated));
        assert_eq!(
            decode([&bytes[..], &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
    }

    #[test]
    fn a_display_rate_has_the_documented_layout_and_nothing_after_it() {
        let refreshes = NonZeroU16::new(0x0124);
        let known = Message::DisplayRate { refreshes };
        let unknown = Message::DisplayRate { refreshes: None };

        #[rustfmt::skip]
        let expected_known = [
            0x18, // tag
            0x24, 0x01, // refreshes: 292 a second
        ];
        let expected_unknown = [0x18, 0x00, 0x00];
        assert_eq!(encode(&known), expected_known);
        assert_eq!(encode(&unknown), expected_unknown);
        assert_eq!(decode(expected_known.to_vec()), Ok(known));
        assert_eq!(decode(expected_unknown.to_vec()), Ok(unknown));

        assert_eq!(
            decode(expected_known[..2].to_vec()),
            Err(ProtoError::Truncated)
        );
        assert_eq!(
            decode([&expected_known[..], &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
    }

    #[test]
    fn video_round_trips() {
        for message in [video(true, vec![9, 8, 7]), video(false, Vec::new())] {
            assert_eq!(decode(encode(&message)), Ok(message));
        }
    }

    #[test]
    fn the_payload_of_a_video_message_stays_where_it_lies_in_the_message() {
        let bytes = encode(&video(true, vec![1, 2, 3]));
        let payload_at = bytes.as_ptr().wrapping_add(VIDEO_HEADER_LEN);

        let Ok(Message::Video(packet)) = decode(bytes) else {
            panic!("a video message must decode as video");
        };

        assert_eq!(*packet.frame.data, [1, 2, 3]);
        assert_eq!(
            packet.frame.data.as_ptr(),
            payload_at,
            "the payload was copied"
        );
    }

    #[test]
    fn the_version_is_the_one_the_protocol_document_names() {
        // Spelled out: a new version is a decision, and the document has
        // to say what changed.
        assert_eq!(PROTOCOL_VERSION, 20);
    }

    #[test]
    fn flag_bits_that_mean_nothing_yet_are_ignored() {
        let flags_at = VIDEO_HEADER_LEN - 2;
        for (flags, keyframe) in [(0xFE, false), (0xFF, true)] {
            let mut bytes = encode(&video(false, vec![1]));
            bytes[flags_at] = flags;

            assert_eq!(decode(bytes), Ok(video(keyframe, vec![1])));
        }
    }

    #[test]
    fn hello_has_the_documented_layout() {
        let bytes = encode(&hello(&[Codec::Hevc, Codec::H264, Codec::Raw]));

        let expected = [
            0x01, // tag
            b'N', b'Q', b'C', b'T', // magic
            0x14, 0x00, // version
            0x03, // number of codecs
            0x02, 0x01, 0x00, // HEVC, H.264, raw
        ];
        assert_eq!(bytes, expected);
    }

    /// The greeting of a client that shows raw pixels, in a window.
    fn hello_of_a_window() -> Message {
        Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: vec![Codec::Raw],
            window: Some(Window {
                number: 0x0102_0304_0506_0708,
                age: Duration::from_millis(20),
            }),
        }
    }

    #[test]
    fn the_hello_of_a_window_ends_with_which_one_it_is() {
        let bytes = encode(&hello_of_a_window());

        let expected = [
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // number
            0x20, 0x4E, 0, 0, 0, 0, 0, 0, // age: 20,000 µs
        ];
        assert_eq!(
            bytes,
            [&encode(&hello(&[Codec::Raw]))[..], &expected].concat()
        );
        assert_eq!(decode(bytes.clone()), Ok(hello_of_a_window()));
        // All of it or nothing, and nothing after it.
        for len in bytes.len() - 15..bytes.len() {
            assert_eq!(decode(bytes[..len].to_vec()), Err(ProtoError::Truncated));
        }
        assert_eq!(
            decode([&bytes[..], &[0]].concat()),
            Err(ProtoError::TrailingBytes)
        );
    }

    #[test]
    fn a_greeting_begins_as_every_version_reads_it() {
        // Builds of other versions tell by these bytes that the versions
        // differ, those already out there among them: a change here leaves
        // their users without a reason.
        let bytes = encode(&hello(&[Codec::Raw]));

        assert_eq!(bytes[..5], [0x01, b'N', b'Q', b'C', b'T']);
        assert_eq!(bytes[5..7], PROTOCOL_VERSION.to_le_bytes());
    }

    #[test]
    fn a_greeting_of_another_version_is_read_no_further_than_its_version() {
        let other = [0x01, b'N', b'Q', b'C', b'T', 0x34, 0x12];
        let expected = Message::Hello {
            version: 0x1234,
            codecs: Vec::new(),
            window: None,
        };

        // Whatever that version puts after its number, or nothing at all:
        // read by the rules of this one it would be an error, and the
        // error would hide that the versions differ.
        for rest in [&[][..], &[0x09, 0xFF, 0xFF][..]] {
            let bytes = [&other[..], rest].concat();

            assert_eq!(decode(bytes), Ok(expected.clone()));
        }
    }

    #[test]
    fn more_codecs_than_the_count_can_tell_are_left_out() {
        let many = vec![Codec::Raw; usize::from(u8::MAX) + 1];

        let bytes = encode(&hello(&many));

        assert_eq!(decode(bytes), Ok(hello(&many[..usize::from(u8::MAX)])));
    }

    #[test]
    fn video_has_the_documented_layout() {
        let bytes = encode(&video(true, vec![0xAA, 0xBB]));

        let expected = [
            0x02, // tag
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // sequence
            0x00, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // independent from
            0x1B, 0x41, 0, 0, 0, 0, 0, 0, // captured: 16,667 µs
            0x20, 0x4E, 0, 0, 0, 0, 0, 0,    // sent: 20,000 µs
            0x01, // flags: keyframe
            0x00, // codec: raw
            0xAA, 0xBB, // payload
        ];
        assert_eq!(bytes, expected);
        assert_eq!(VIDEO_HEADER_LEN, expected.len() - 2);
    }

    #[test]
    fn every_codec_has_its_documented_identifier() {
        for (codec, identifier) in [(Codec::Raw, 0x00), (Codec::H264, 0x01), (Codec::Hevc, 0x02)] {
            assert_eq!(codec_id(codec), identifier);
            assert_eq!(codec_from_id(identifier), Ok(codec));
        }
    }

    #[test]
    fn sub_microsecond_precision_is_dropped() {
        let pts = Duration::from_nanos(1_999);
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts,
            data: Vec::new().into(),
        };
        let message = Message::Video(VideoPacket {
            sequence: 0,
            independent_from: 0,
            sent: Duration::from_nanos(2_999),
            frame,
        });

        let Ok(Message::Video(packet)) = decode(encode(&message)) else {
            panic!("a video message must decode as video");
        };
        assert_eq!(packet.frame.pts, Duration::from_micros(1));
        assert_eq!(packet.sent, Duration::from_micros(2));
    }

    #[test]
    fn invalid_messages_are_rejected() {
        let hello = encode(&hello(&[Codec::Raw]));
        let video = encode(&video(true, Vec::new()));

        assert_eq!(decode(Vec::new()), Err(ProtoError::Truncated));
        assert_eq!(decode(vec![0x7F]), Err(ProtoError::UnknownMessage(0x7F)));
        assert_eq!(
            decode(hello[..hello.len() - 1].to_vec()),
            Err(ProtoError::Truncated)
        );
        assert_eq!(
            decode([&hello[..], &[0]].concat()),
            Err(ProtoError::Truncated)
        );
        assert_eq!(
            decode(video[..video.len() - 1].to_vec()),
            Err(ProtoError::Truncated)
        );

        let mut wrong_magic = hello.clone();
        wrong_magic[1] = b'X';
        assert_eq!(decode(wrong_magic), Err(ProtoError::BadMagic));

        for mut wrong_codec in [video, hello] {
            *wrong_codec.last_mut().unwrap() = 0xFF;
            assert_eq!(decode(wrong_codec), Err(ProtoError::UnknownCodec(0xFF)));
        }
    }
}

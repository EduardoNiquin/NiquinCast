//! Hardware-free codec that stores pixels uncompressed.
//!
//! It stands in for a real codec in tests, CI and pipeline diagnostics.
//!
//! Bitstream, integers in little-endian order:
//!
//! | Field | Type | Meaning |
//! |---|---|---|
//! | width | `u32` | Frame width in pixels |
//! | height | `u32` | Frame height in pixels |
//! | format | `u8` | Pixel format tag: 0 for BGRA, 1 for BGRX |
//! | pixels | bytes | Rows from top to bottom, without padding |

use cast_frame::{Codec, EncodedFrame, Frame, FrameBuffer, FrameError, Payload, PixelFormat, Size};

use crate::{CodecError, Decoder, Encoder, Target};

const HEADER_LEN: usize = 9;
const FORMAT_TAG_BGRA8: u8 = 0;
const FORMAT_TAG_BGRX8: u8 = 1;

/// Encoder for [`Codec::Raw`].
#[derive(Debug)]
pub struct RawEncoder;

impl Encoder for RawEncoder {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    /// Every frame of this codec is a keyframe already.
    fn request_keyframe(&mut self) {}

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        let FrameBuffer::Cpu(buffer) = frame.buffer() else {
            return Err(CodecError::UnsupportedFrame(
                "the raw codec carries packed pixels and no others",
            ));
        };
        let size = frame.size();

        let mut data = Vec::with_capacity(HEADER_LEN + buffer.data().len());
        data.extend_from_slice(&size.width.to_le_bytes());
        data.extend_from_slice(&size.height.to_le_bytes());
        data.push(format_tag(buffer.format()));
        buffer.rows().for_each(|row| data.extend_from_slice(row));

        Ok(EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts: frame.pts(),
            data: data.into(),
        })
    }

    /// Every frame of this codec is the picture as it is.
    fn can_refine(&self) -> bool {
        false
    }

    /// A frame of this codec takes what its pixels take, whatever the
    /// rate: it keeps to none.
    fn target(&self) -> Option<Target> {
        None
    }

    /// Nothing to keep to: frames stay the pixels they were.
    fn retarget(&mut self, _target: Target) {}
}

/// Decoder for [`Codec::Raw`].
#[derive(Debug)]
pub struct RawDecoder;

impl Decoder for RawDecoder {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    /// The pixels stay where they arrived: the frame that is returned holds
    /// the memory of the one that was given.
    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        if frame.codec != Codec::Raw {
            return Err(CodecError::AnotherCodec {
                expected: Codec::Raw,
                given: frame.codec,
            });
        }

        let truncated = CodecError::MalformedBitstream("the header is truncated");
        let Some((width, rest)) = frame.data.split_first_chunk::<4>() else {
            return Err(truncated);
        };
        let Some((height, rest)) = rest.split_first_chunk::<4>() else {
            return Err(truncated);
        };
        let Some((&tag, pixels)) = rest.split_first() else {
            return Err(truncated);
        };

        let size = Size::new(u32::from_le_bytes(*width), u32::from_le_bytes(*height));
        let format = format_from_tag(tag)
            .ok_or(CodecError::MalformedBitstream("unknown pixel format tag"))?;

        // Checked before the frame is made: a header that does not match the
        // pixels behind it costs nothing, and nothing is ever made of a size
        // the header claims rather than of the bytes that were received.
        let expected = Frame::packed_len(size, format)?;
        if pixels.len() != expected {
            return Err(FrameError::PackedLengthMismatch {
                actual: pixels.len(),
                expected,
            }
            .into());
        }
        let (buffer, start) = frame.data.into_parts();
        let pixels = Payload::after(buffer, start + HEADER_LEN);
        let frame = Frame::from_packed_payload(size, format, pixels, frame.pts)?;
        Ok(Some(frame))
    }
}

const fn format_tag(format: PixelFormat) -> u8 {
    match format {
        PixelFormat::Bgra8 => FORMAT_TAG_BGRA8,
        PixelFormat::Bgrx8 => FORMAT_TAG_BGRX8,
    }
}

const fn format_from_tag(tag: u8) -> Option<PixelFormat> {
    match tag {
        FORMAT_TAG_BGRA8 => Some(PixelFormat::Bgra8),
        FORMAT_TAG_BGRX8 => Some(PixelFormat::Bgrx8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use cast_frame::FrameError;

    use super::*;

    const PTS: Duration = Duration::from_millis(33);

    fn encoded(data: Vec<u8>) -> EncodedFrame {
        EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts: PTS,
            data: data.into(),
        }
    }

    #[test]
    fn a_raw_frame_keeps_to_no_rate_however_low_it_is_told() {
        let frame = Frame::from_packed(Size::new(2, 2), PixelFormat::Bgrx8, (0..16).collect(), PTS)
            .unwrap();
        let before = RawEncoder.encode(&frame).unwrap();
        let mut encoder = RawEncoder;

        encoder.retarget(Target {
            bitrate: std::num::NonZeroU32::MIN,
            frame_rate: std::num::NonZeroU32::MIN,
        });
        let after = encoder.encode(&frame).unwrap();

        assert_eq!(encoder.target(), None);
        assert_eq!(after, before);
    }

    #[test]
    fn round_trip_preserves_the_frame_and_drops_padding() {
        for format in [PixelFormat::Bgra8, PixelFormat::Bgrx8] {
            let size = Size::new(1, 2);
            let padded = vec![1, 2, 3, 4, 0xEE, 0xEE, 0xEE, 0xEE, 5, 6, 7, 8];
            let frame = Frame::from_cpu(size, format, 8, padded, PTS).unwrap();

            let encoded = RawEncoder.encode(&frame).unwrap();
            let decoded = RawDecoder.decode(encoded.clone()).unwrap().unwrap();

            assert!(encoded.keyframe);
            assert_eq!(decoded.size(), size);
            assert_eq!(decoded.pts(), PTS);
            let FrameBuffer::Cpu(buffer) = decoded.buffer() else {
                panic!("the raw codec decoded to something other than packed pixels");
            };
            assert_eq!(buffer.format(), format);
            assert_eq!(buffer.data(), [1, 2, 3, 4, 5, 6, 7, 8]);
        }
    }

    #[test]
    fn a_raw_frame_is_as_fine_as_it_gets_at_once() {
        let mut encoder = RawEncoder;
        assert!(!encoder.can_refine(), "before the first frame");

        let frame = Frame::from_packed(Size::new(1, 1), PixelFormat::Bgrx8, vec![1; 4], PTS);
        encoder.encode(&frame.unwrap()).unwrap();

        assert!(!encoder.can_refine(), "after a frame");
    }

    #[test]
    fn the_pixels_are_decoded_where_they_arrived() {
        // A frame as it lies in a message, after the header of the message.
        let message_header = [0xEE; 3];
        let frame = Frame::from_packed(Size::new(2, 1), PixelFormat::Bgra8, vec![7; 8], PTS);
        let bitstream = RawEncoder.encode(&frame.unwrap()).unwrap().data;
        let message = [&message_header[..], &bitstream].concat();
        let pixels = message
            .as_ptr()
            .wrapping_add(message_header.len() + HEADER_LEN);
        let arrived = EncodedFrame {
            data: Payload::after(message, message_header.len()),
            ..encoded(Vec::new())
        };

        let decoded = RawDecoder.decode(arrived).unwrap().unwrap();

        let FrameBuffer::Cpu(buffer) = decoded.buffer() else {
            panic!("the raw codec decoded to something other than packed pixels");
        };
        assert_eq!(buffer.data(), [7; 8]);
        assert_eq!(buffer.data().as_ptr(), pixels, "the pixels were copied");
    }

    #[test]
    fn a_picture_in_planes_is_not_encoded() {
        let planes = Frame::from_yuv420(Size::new(2, 2), vec![0; 6], PTS).unwrap();

        let error = RawEncoder.encode(&planes).unwrap_err();

        assert!(
            matches!(error, CodecError::UnsupportedFrame(_)),
            "the frame was refused with {error:?}"
        );
    }

    #[test]
    fn a_frame_of_another_codec_is_refused() {
        let frame = EncodedFrame {
            codec: Codec::Hevc,
            ..encoded(vec![0; HEADER_LEN])
        };

        let error = RawDecoder.decode(frame).unwrap_err();

        assert!(
            matches!(
                error,
                CodecError::AnotherCodec {
                    expected: Codec::Raw,
                    given: Codec::Hevc
                }
            ),
            "the frame was refused with {error:?}"
        );
    }

    #[test]
    fn truncated_header_is_rejected() {
        let error = RawDecoder
            .decode(encoded(vec![0; HEADER_LEN - 1]))
            .unwrap_err();

        assert!(matches!(error, CodecError::MalformedBitstream(_)));
    }

    #[test]
    fn unknown_pixel_format_is_rejected() {
        let mut data = RawEncoder
            .encode(
                &Frame::from_packed(Size::new(1, 1), PixelFormat::Bgra8, vec![0; 4], PTS).unwrap(),
            )
            .unwrap()
            .data
            .to_vec();
        data[HEADER_LEN - 1] = 0xFF;

        let error = RawDecoder.decode(encoded(data)).unwrap_err();

        assert!(matches!(error, CodecError::MalformedBitstream(_)));
    }

    fn bitstream(width: u32, height: u32, pixel_bytes: usize) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        data.push(FORMAT_TAG_BGRA8);
        data.resize(HEADER_LEN + pixel_bytes, 0);
        data
    }

    #[test]
    fn pixel_data_shorter_or_longer_than_the_header_announces_is_rejected() {
        for pixel_bytes in [0, 15, 17] {
            let error = RawDecoder
                .decode(encoded(bitstream(2, 2, pixel_bytes)))
                .unwrap_err();

            assert!(
                matches!(
                    error,
                    CodecError::Frame(FrameError::PackedLengthMismatch { .. })
                ),
                "{pixel_bytes} pixel bytes for a 2x2 frame gave {error:?}"
            );
        }
        assert!(RawDecoder.decode(encoded(bitstream(2, 2, 16))).is_ok());
    }

    #[test]
    fn a_header_announcing_an_impossible_size_is_rejected() {
        let error = RawDecoder
            .decode(encoded(bitstream(u32::MAX, u32::MAX, 4)))
            .unwrap_err();

        assert!(matches!(
            error,
            CodecError::Frame(FrameError::TooLarge(_) | FrameError::PackedLengthMismatch { .. })
        ));
    }

    #[test]
    fn a_header_announcing_an_empty_frame_is_rejected() {
        let error = RawDecoder.decode(encoded(bitstream(0, 2, 0))).unwrap_err();

        assert!(matches!(error, CodecError::Frame(FrameError::EmptySize)));
    }
}

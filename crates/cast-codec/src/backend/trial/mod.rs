//! A decoder tried with a keyframe that the program brings along.
//!
//! A decoder that opens may still decode nothing, and some say only with
//! their first picture where they make it. The keyframes are the first
//! frames of the streams in `testdata`, which says how those are made.

use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, FrameBuffer};

use crate::{CodecError, Decoder};

/// How often the keyframe is given: a decoder that is a frame late has a
/// picture the second time.
const TIMES: u32 = 2;

/// Has `decoder` decode a keyframe of its codec, and says where its picture
/// is.
pub(super) fn of(decoder: &mut dyn Decoder) -> Result<&'static str, TrialError> {
    let codec = decoder.codec();
    let data: &[u8] = match codec {
        Codec::H264 => include_bytes!("keyframe.h264.bin"),
        Codec::Hevc => include_bytes!("keyframe.hevc.bin"),
        Codec::Raw => return Err(TrialError::NoKeyframe),
    };
    for time in 0..TIMES {
        let keyframe = EncodedFrame {
            codec,
            keyframe: true,
            pts: Duration::from_millis(16) * time,
            data: data.to_vec().into(),
        };
        if let Some(picture) = decoder.decode(keyframe)? {
            return Ok(match picture.buffer() {
                FrameBuffer::Gpu(_) => "its pictures stay on the graphics card",
                FrameBuffer::Cpu(_) | FrameBuffer::Yuv420(_) => "its pictures come in memory",
            });
        }
    }
    Err(TrialError::NoPicture)
}

/// Why a decoder that was tried is of no use.
#[derive(Debug, thiserror::Error)]
pub(super) enum TrialError {
    #[error("there is no keyframe to try it with")]
    NoKeyframe,
    #[error("it made no picture of a keyframe")]
    NoPicture,
    #[error(transparent)]
    Failed(#[from] CodecError),
}

#[cfg(test)]
mod tests {
    use cast_frame::{Frame, Size};

    use super::*;

    /// A decoder that has a picture from the frame numbered `ready` on.
    struct Late {
        given: u32,
        ready: u32,
    }

    impl Decoder for Late {
        fn codec(&self) -> Codec {
            Codec::H264
        }

        fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
            assert!(frame.keyframe && !frame.data.is_empty());
            self.given += 1;
            let size = Size::new(2, 2);
            let picture = || Frame::from_yuv420(size, vec![0; 6], frame.pts).unwrap();
            Ok((self.given > self.ready).then(picture))
        }
    }

    #[test]
    fn a_decoder_may_be_a_frame_late_and_no_later() {
        let tried = |ready| of(&mut Late { given: 0, ready });

        assert_eq!(tried(0).unwrap(), "its pictures come in memory");
        assert_eq!(tried(1).unwrap(), "its pictures come in memory");
        assert!(matches!(tried(2), Err(TrialError::NoPicture)));
    }

    #[test]
    #[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
    fn the_keyframes_are_those_of_the_streams_decoders_are_tested_with() {
        let first = |codec| super::super::testdata::stream(codec).unwrap().remove(0);

        assert_eq!(
            *first(Codec::H264).data,
            *include_bytes!("keyframe.h264.bin")
        );
        assert_eq!(
            *first(Codec::Hevc).data,
            *include_bytes!("keyframe.hevc.bin")
        );
    }
}

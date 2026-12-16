//! Decoding in software, with the decoders FFmpeg has.
//!
//! Which codecs those are depends on how the FFmpeg of the system was
//! built, so each one is tried.

use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, Size, Yuv420Buffer};

use super::ffi;
use crate::{CodecError, Decoder};

/// The codecs FFmpeg may have a decoder for, most wanted first.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// Decodes a video codec on the processor.
pub(in crate::backend) struct SoftwareDecoder {
    codec: Codec,
    decoder: ffi::Decoder,
}

impl SoftwareDecoder {
    /// A decoder of every codec this FFmpeg decodes, most wanted first.
    pub(in crate::backend) fn every() -> Vec<Self> {
        CODECS.iter().filter_map(|&codec| Self::of(codec)).collect()
    }

    /// A decoder of `codec`, if FFmpeg has one.
    fn of(codec: Codec) -> Option<Self> {
        let stream = match codec {
            Codec::Hevc => ffi::Stream::Hevc,
            Codec::H264 => ffi::Stream::H264,
            Codec::Raw => return None,
        };
        match ffi::Decoder::open(stream) {
            Ok(decoder) => Some(Self { codec, decoder }),
            Err(failure) => {
                // A build of FFmpeg without a decoder is nothing to report.
                tracing::debug!(?codec, %failure, "this FFmpeg does not decode a codec");
                None
            }
        }
    }
}

impl Decoder for SoftwareDecoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<Frame>, CodecError> {
        if frame.codec != self.codec {
            return Err(CodecError::AnotherCodec {
                expected: self.codec,
                given: frame.codec,
            });
        }
        let decoded = self.decoder.decode(&frame.data, micros(frame.pts));
        match decoded.map_err(Failure::Decode)? {
            Some(picture) => frame_of(&picture).map(Some),
            // A decoder that is a frame late. Its picture comes with the
            // next frame.
            None => Ok(None),
        }
    }
}

/// Copies `picture` into a frame of its own.
fn frame_of(picture: &ffi::Decoded<'_>) -> Result<Frame, CodecError> {
    if !picture.is_yuv420() {
        return Err(Failure::Layout.into());
    }
    let pts = picture.pts_micros().ok_or(Failure::Untimed)?;
    let pts = Duration::from_micros(pts);
    let size = Size::new(picture.width(), picture.height());
    let chroma = Yuv420Buffer::chroma_size_of(size);

    let mut data = Vec::with_capacity(Frame::yuv420_len(size)?);
    for (index, plane) in [size, chroma, chroma].into_iter().enumerate() {
        let (columns, rows) = (length(plane.width), length(plane.height));
        let plane = picture.plane(index, columns, rows).ok_or(Failure::Layout)?;
        plane.rows().for_each(|row| data.extend_from_slice(row));
    }
    Ok(Frame::from_yuv420(size, data, pts)?)
}

/// A timestamp as FFmpeg counts it. One too far off to count cannot occur
/// in practice (292,000 years); it saturates rather than fail.
fn micros(pts: Duration) -> i64 {
    i64::try_from(pts.as_micros()).unwrap_or(i64::MAX)
}

/// A number of columns or rows as a length in memory. One that does not
/// fit there is of a picture no plane can hold.
fn length(count: u32) -> usize {
    usize::try_from(count).unwrap_or(usize::MAX)
}

/// Why no picture came of a frame.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("the decoder failed")]
    Decode(#[source] ffi::Error),
    #[error("the decoder made a picture without the time it is shown at")]
    Untimed,
    #[error("the decoder made a picture in a layout that cannot be shown")]
    Layout,
}

impl From<Failure> for CodecError {
    fn from(failure: Failure) -> Self {
        Self::Backend(Box::new(failure))
    }
}

#[cfg(test)]
mod tests;

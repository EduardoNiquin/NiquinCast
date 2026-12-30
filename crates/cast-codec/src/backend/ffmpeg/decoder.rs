//! Decoding with the decoders FFmpeg has: on the graphics card where it
//! can, on the processor where it cannot.
//!
//! Which codecs FFmpeg decodes depends on how the FFmpeg of the system was
//! built, so each one is tried. Whether the card decodes a stream FFmpeg
//! finds out from its first frame, and falls back to the processor.

use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Frame, GpuDevice, Size};

use super::{ffi, micros};
use crate::backend::decoding::MOST_PIXELS;
use crate::{CodecError, Decoder};

/// Decodes a video codec with FFmpeg.
pub(in crate::backend) struct FfmpegDecoder {
    codec: Codec,
    decoder: ffi::Decoder,
    place: Place,
}

impl FfmpegDecoder {
    /// A decoder of `codec`, on `device` if it can be opened there, and on
    /// the processor otherwise. Fails when this build of FFmpeg has none.
    pub(in crate::backend) fn of(
        codec: Codec,
        device: Option<&GpuDevice>,
    ) -> Result<Self, NoDecoder> {
        Self::within(MOST_PIXELS, codec, device)
    }

    /// The same, for pictures of up to `most_pixels`.
    fn within(
        most_pixels: u32,
        codec: Codec,
        device: Option<&GpuDevice>,
    ) -> Result<Self, NoDecoder> {
        let stream = match codec {
            Codec::Hevc => ffi::Stream::Hevc,
            Codec::H264 => ffi::Stream::H264,
            Codec::Raw => return Err(NoDecoder::NotACodec),
        };
        let open = |device| ffi::Decoder::open(stream, device, most_pixels);
        let opened = match device {
            Some(device) => open(Some(device)).or_else(|failure| {
                tracing::warn!(?codec, %failure, "the graphics card cannot be shared with a decoder: it decodes on the processor");
                open(None)
            }),
            None => open(None),
        };
        Ok(Self {
            codec,
            decoder: opened?,
            place: Place::default(),
        })
    }
}

impl Decoder for FfmpegDecoder {
    fn codec(&self) -> Codec {
        self.codec
    }

    fn begin_anew(&mut self) {
        self.decoder.forget_the_stream();
    }

    /// The bitstream is handed to FFmpeg in the memory it came in, which
    /// FFmpeg frees when it is done with it.
    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        if frame.codec != self.codec {
            return Err(CodecError::AnotherCodec {
                expected: self.codec,
                given: frame.codec,
            });
        }
        let Self {
            codec,
            decoder,
            place,
        } = self;
        let (memory, start) = frame.data.into_parts();
        let decoded = decoder.decode(memory, start, micros(frame.pts));
        // A decoder that is a frame late has no picture for its first
        // frame. Its picture comes with the next one.
        let Some(picture) = decoded.map_err(Failure::Decode)? else {
            return Ok(None);
        };
        let pts = Duration::from_micros(picture.pts_micros().ok_or(Failure::Untimed)?);
        let size = Size::new(picture.width(), picture.height());
        let on_card = picture.on_card().map_err(Failure::Decode)?;
        place.note(*codec, on_card.is_some());
        match on_card {
            Some(on_card) => Ok(Some(Frame::from_gpu(size, on_card, pts)?)),
            None => frame_of(&picture, size, pts).map(Some),
        }
    }
}

/// Where a decoder made its last picture, which it says when it changes:
/// at the first picture, and when the card gives up on a stream.
#[derive(Debug, Default)]
struct Place {
    /// On the graphics card or not. None before the first picture.
    on_card: Option<bool>,
}

impl Place {
    fn note(&mut self, codec: Codec, on_card: bool) {
        if self.on_card == Some(on_card) {
            return;
        }
        self.on_card = Some(on_card);
        if on_card {
            tracing::info!(?codec, "decoding on the graphics card");
        } else {
            tracing::info!(?codec, "decoding on the processor");
        }
    }
}

/// Copies `picture`, of `size` and shown at `pts`, into a frame of its
/// own.
fn frame_of(picture: &ffi::Decoded<'_>, size: Size, pts: Duration) -> Result<Frame, CodecError> {
    let planes = picture.yuv420().ok_or(Failure::Layout)?;

    let mut data = Vec::with_capacity(Frame::yuv420_len(size)?);
    for plane in planes {
        plane.rows().for_each(|row| data.extend_from_slice(row));
    }
    Ok(Frame::from_yuv420(size, data, pts)?)
}

/// Why FFmpeg has no decoder.
#[derive(Debug, thiserror::Error)]
pub(in crate::backend) enum NoDecoder {
    #[error("raw pixels are no codec of FFmpeg's")]
    NotACodec,
    #[error("this FFmpeg does not decode it")]
    Refused(#[from] ffi::Error),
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

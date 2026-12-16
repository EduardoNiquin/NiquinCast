//! Video encoding and decoding.
//!
//! Codecs are configured for zero frame delay: every call consumes one frame
//! and produces one frame. Encoders must not reorder or buffer frames.

pub mod backend;

use cast_frame::{Codec, EncodedFrame, Frame, FrameError};

/// Compresses raw frames.
pub trait Encoder: Send {
    /// The format of the frames this encoder produces.
    fn codec(&self) -> Codec;

    /// Makes the next frame a keyframe: one that can be decoded without any
    /// frame before it.
    fn request_keyframe(&mut self);

    /// Encodes `frame` and returns its bitstream.
    ///
    /// # Errors
    ///
    /// Returns a [`CodecError`] when the frame cannot be encoded.
    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError>;
}

/// Decompresses encoded frames.
pub trait Decoder: Send {
    /// The format of the frames this decoder takes.
    fn codec(&self) -> Codec;

    /// Decodes `frame` back into pixels.
    ///
    /// # Errors
    ///
    /// Returns a [`CodecError`] when the bitstream cannot be decoded.
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Frame, CodecError>;
}

/// Reasons why encoding or decoding can fail.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// The bitstream does not follow the codec's format.
    #[error("malformed bitstream: {0}")]
    MalformedBitstream(&'static str),
    /// The frame is of a codec this decoder does not take.
    #[error("a decoder of {expected:?} was given a frame of {given:?}")]
    AnotherCodec {
        /// The codec the decoder takes.
        expected: Codec,
        /// The codec of the frame.
        given: Codec,
    },
    /// The decoded pixels do not form a valid frame.
    #[error("the decoded frame is invalid")]
    Frame(#[from] FrameError),
    /// The frame is of a kind this encoder does not take.
    #[error("the frame cannot be encoded: {0}")]
    UnsupportedFrame(&'static str),
    /// The codec backend reported a failure.
    #[error("the codec backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

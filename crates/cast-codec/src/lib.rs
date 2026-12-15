//! Video encoding and decoding.
//!
//! Codecs are configured for zero frame delay: every call consumes one frame
//! and produces one frame. Encoders must not reorder or buffer frames.

pub mod backend;

use cast_frame::{EncodedFrame, Frame, FrameError};

/// Compresses raw frames.
pub trait Encoder: Send {
    /// Encodes `frame` and returns its bitstream.
    ///
    /// # Errors
    ///
    /// Returns a [`CodecError`] when the frame cannot be encoded.
    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError>;
}

/// Decompresses encoded frames.
pub trait Decoder: Send {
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
    /// The decoded pixels do not form a valid frame.
    #[error("the decoded frame is invalid")]
    Frame(#[from] FrameError),
}

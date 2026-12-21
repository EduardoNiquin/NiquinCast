//! Compressed frames.

use std::time::Duration;

use crate::Payload;

/// Compression format of an [`EncodedFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// Uncompressed pixels, for trying everything else without a codec.
    Raw,
    /// H.264, also called AVC.
    H264,
    /// H.265, also called HEVC.
    Hevc,
}

/// One frame as produced by an encoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    /// Format of [`data`](Self::data).
    pub codec: Codec,
    /// Whether the frame can be decoded without any earlier frame.
    pub keyframe: bool,
    /// Presentation timestamp: time since the start of the stream.
    pub pts: Duration,
    /// The compressed bitstream. It may lie at the end of the message it
    /// arrived in, and the memory after it may have room to spare, which a
    /// decoder that reads past the end of a bitstream needs.
    pub data: Payload,
}

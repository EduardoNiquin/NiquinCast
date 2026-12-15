//! Compressed frames.

use std::time::Duration;

/// Compression format of an [`EncodedFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// Uncompressed pixels. Used by tests and pipeline diagnostics.
    Raw,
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
    /// The compressed bitstream.
    pub data: Vec<u8>,
}

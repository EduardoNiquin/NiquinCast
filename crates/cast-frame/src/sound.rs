//! Compressed sound.

use std::time::Duration;

use crate::Payload;

/// A piece of sound as produced by an encoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedSound {
    /// How many pieces the encoder made before this one. A number that is
    /// skipped is a piece that was lost: a pause of the sound skips none.
    pub number: u64,
    /// When its first sample was captured: time since the start of the
    /// stream, on the clock that the pictures of the stream go by.
    pub pts: Duration,
    /// The compressed bitstream.
    pub data: Payload,
}

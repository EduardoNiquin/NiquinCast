//! The codecs of FFmpeg.
//!
//! FFmpeg is the one interface to the encoders of every graphics card, of
//! which this backend uses those of NVIDIA cards so far, and it brings
//! decoders that need no hardware.

mod ffi;
mod nvenc;
mod software;
#[cfg(test)]
mod testdata;

use std::time::Duration;

use cast_frame::Codec;

pub(super) use self::nvenc::{NvencEncoder, usable};
pub(super) use self::software::SoftwareDecoder;

/// The video codecs this backend knows, most wanted first: the ones a card
/// may encode and FFmpeg may decode.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// A timestamp as FFmpeg counts it. One too far off to count cannot occur
/// in practice (292,000 years); it saturates rather than fail.
fn micros(pts: Duration) -> i64 {
    i64::try_from(pts.as_micros()).unwrap_or(i64::MAX)
}

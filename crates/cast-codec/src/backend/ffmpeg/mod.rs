//! The decoders of FFmpeg: in software everywhere, and on the graphics
//! card where FFmpeg can share it with a renderer.

mod decoder;
mod ffi;

use std::time::Duration;

use cast_frame::Codec;

pub(super) use self::decoder::FfmpegDecoder;

/// The video codecs this backend decodes, most wanted first.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// A timestamp as FFmpeg counts it. One too far off to count cannot occur
/// in practice (292,000 years); it saturates rather than fail.
fn micros(pts: Duration) -> i64 {
    i64::try_from(pts.as_micros()).unwrap_or(i64::MAX)
}

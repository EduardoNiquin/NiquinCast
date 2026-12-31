//! What a stream of H.264 may ask of its decoder: level 5.2.
//!
//! A stream says how much it asks for by its level. Level 6 came years after
//! the others, and a decoder may refuse it before it looks at a picture:
//! `OpenH264`, which decodes for clients on Fedora, knows no level above 5.2
//! (ADR 0066). An encoder writes the level that what it is opened for calls
//! for, so it is opened for no more than that one has.

use std::num::NonZeroU32;

use cast_frame::{Codec, Size};

/// The macroblocks a second that a decoder of level 5.2 decodes (table A-1 of
/// the standard).
const MACROBLOCKS_A_SECOND: u32 = 2_073_600;

/// The side of a macroblock.
const MACROBLOCK: u32 = 16;

/// The macroblocks of a picture of `size`.
pub(super) fn macroblocks(size: Size) -> u32 {
    size.width
        .div_ceil(MACROBLOCK)
        .saturating_mul(size.height.div_ceil(MACROBLOCK))
        .max(1)
}

/// The frames a second to open an encoder of `codec` for, whose pictures are
/// of `size` and come `frame_rate` times a second: that many, or what level 5.2
/// has.
///
/// The encoder is given the others as well, and the bitrate that gives each
/// frame its share. A decoder that keeps up with them does not mind the level;
/// for one that does not, its client says so (ADR 0035).
pub(super) fn frame_rate_for(codec: Codec, size: Size, frame_rate: NonZeroU32) -> NonZeroU32 {
    if codec != Codec::H264 {
        return frame_rate;
    }
    NonZeroU32::new(MACROBLOCKS_A_SECOND / macroblocks(size))
        .map_or(NonZeroU32::MIN, |most| frame_rate.min(most))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_is_opened_for_no_more_frames_than_level_5_2_has() {
        let asked = NonZeroU32::new(165).unwrap();
        let opened =
            |codec, width, height| frame_rate_for(codec, Size::new(width, height), asked).get();

        assert_eq!(opened(Codec::H264, 1920, 1080), 165);
        assert_eq!(opened(Codec::H264, 2560, 1440), 144);
        assert_eq!(opened(Codec::H264, 3840, 2160), 64);
        // As much as a picture of any size has.
        assert_eq!(opened(Codec::H264, u32::MAX, u32::MAX), 1);

        // HEVC has a level for each, which its decoders know.
        assert_eq!(opened(Codec::Hevc, 3840, 2160), 165);
    }
}

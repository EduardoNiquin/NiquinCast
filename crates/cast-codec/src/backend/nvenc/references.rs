//! How many pictures a session keeps to refer back to.
//!
//! The more it keeps, the older a frame that the client lost may be when it
//! is left out of what later frames refer to, instead of being answered with
//! a keyframe (ADR 0036). But a decoder has to keep as many, and a stream of
//! H.264 says how much it asks of its decoder by its level: NVENC signals the
//! one that these pictures call for.

use cast_frame::{Codec, Size};

/// The most pictures a stream of either codec may refer back to.
const MOST: u32 = 16;

/// The macroblocks that a decoder of H.264 keeps at level 5.2 (table A-1 of
/// the standard). Level 6 came years later, and a decoder may refuse it
/// before it looks at a picture: `OpenH264`, which decodes for clients on
/// Fedora, knows no level above 5.2 (ADR 0066).
const KEPT_MACROBLOCKS: u32 = 184_320;

/// The side of a macroblock.
const MACROBLOCK: u32 = 16;

/// The pictures of `size` that a session of `codec` keeps.
pub(super) fn kept(codec: Codec, size: Size) -> u32 {
    if codec != Codec::H264 {
        return MOST;
    }
    let macroblocks = size
        .width
        .div_ceil(MACROBLOCK)
        .saturating_mul(size.height.div_ceil(MACROBLOCK))
        .max(1);
    (KEPT_MACROBLOCKS / macroblocks).clamp(1, MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_keeps_what_a_decoder_of_level_5_2_has_room_for() {
        let kept = |width, height| kept(Codec::H264, Size::new(width, height));

        assert_eq!(kept(1280, 720), 16);
        // 1,080 rows are 68 macroblocks, the last of them half used.
        assert_eq!(kept(1920, 1080), 16);
        // 13 would call for level 6.
        assert_eq!(kept(2560, 1440), 12);
        assert_eq!(kept(3840, 2160), 5);
        // The largest square NVENC takes, which is beyond that level anyway.
        assert_eq!(kept(4096, 4096), 2);
    }

    #[test]
    fn hevc_keeps_as_many_at_any_size() {
        for size in [Size::new(1280, 720), Size::new(3840, 2160)] {
            assert_eq!(kept(Codec::Hevc, size), 16);
        }
    }
}

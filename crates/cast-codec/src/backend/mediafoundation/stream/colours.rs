//! What a stream says of its colours, which H.264 and HEVC write alike.

use super::bits::BitWriter;

/// `video_format`: none in particular.
const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
/// `colour_primaries`: those of BT.709, which sRGB shares.
const PRIMARIES_BT709: u32 = 1;
/// `transfer_characteristics`: sRGB, as a screen has it.
const TRANSFER_SRGB: u32 = 13;
/// `matrix_coefficients`: BT.601, as NVENC's streams say it.
const MATRIX_BT601: u32 = 5;

/// Writes into the sequence parameter set `set` in which colours its pictures
/// are: BT.601 in limited range, made of a screen's sRGB.
pub(super) fn write(set: &mut BitWriter) {
    set.flag(true);
    set.number(VIDEO_FORMAT_UNSPECIFIED, 3);
    // Limited range.
    set.flag(false);
    set.flag(true);
    set.number(PRIMARIES_BT709, 8);
    set.number(TRANSFER_SRGB, 8);
    set.number(MATRIX_BT601, 8);
}

//! A short stream in each codec, for testing decoders where there is no
//! card to encode one.
//!
//! The streams are kept beside this file. A machine with an NVIDIA card
//! makes them anew with the test that is ignored in `nvenc/tests.rs`.

#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
mod decoded;

use std::time::Duration;

use cast_frame::Size;
#[cfg(feature = "nvenc")]
use cast_frame::{Codec, EncodedFrame};

#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
pub(super) use self::decoded::{assert_each_is_as_it_went_in, pictures, stream};

/// Size of the pictures of a stream.
pub(super) const SIZE: Size = Size::new(256, 144);

/// Number of frames in a stream: a keyframe and two that depend on it.
pub(super) const FRAMES: u32 = 3;

/// A colour, in what a screen holds and in what a video stream does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Color {
    /// Blue, green, red and a byte that means nothing.
    pub(super) bgrx: [u8; 4],
    /// Brightness, blue chroma and red chroma: BT.601 in limited range.
    pub(super) yuv: [u8; 3],
}

const BLUE: Color = Color {
    bgrx: [255, 0, 0, 0],
    yuv: [41, 240, 110],
};
const GREEN: Color = Color {
    bgrx: [0, 255, 0, 0],
    yuv: [145, 54, 34],
};
const RED: Color = Color {
    bgrx: [0, 0, 255, 0],
    yuv: [81, 90, 240],
};
const WHITE: Color = Color {
    bgrx: [255, 255, 255, 0],
    yuv: [235, 128, 128],
};

/// The colours of the quarters of picture `index`: top left, top right,
/// bottom left, bottom right. They move on by one with every picture, so
/// that each frame has something to say.
pub(super) fn quarters(index: u32) -> [Color; 4] {
    let mut colors = [BLUE, GREEN, RED, WHITE];
    colors.rotate_right(usize::try_from(index % 4).unwrap());
    colors
}

/// The brightness a video stream holds for a pixel of a screen: BT.601 in
/// limited range.
#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
pub(super) fn luma_of([blue, green, red, _]: [u8; 4]) -> u8 {
    let weighted = 66 * u32::from(red) + 129 * u32::from(green) + 25 * u32::from(blue);
    u8::try_from(((weighted + 128) >> 8) + 16).unwrap()
}

/// The time of picture `index`.
pub(super) fn pts_of(index: u32) -> Duration {
    Duration::from_millis(u64::from(index) * 16)
}

/// Picture `index` as a screen would hold it.
#[cfg(feature = "nvenc")]
pub(super) fn picture(index: u32) -> cast_frame::Frame {
    let colors = quarters(index);
    let quarter =
        |x: u32, y: u32| usize::from(y >= SIZE.height / 2) * 2 + usize::from(x >= SIZE.width / 2);
    let pixels = (0..SIZE.height)
        .flat_map(|y| (0..SIZE.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| colors[quarter(x, y)].bgrx)
        .collect();
    cast_frame::Frame::from_packed(SIZE, cast_frame::PixelFormat::Bgrx8, pixels, pts_of(index))
        .unwrap()
}

/// The name of the file a stream of `codec` is kept in.
#[cfg(feature = "nvenc")]
pub(super) fn file_of(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "quarters.h264.bin",
        Codec::Hevc => "quarters.hevc.bin",
        Codec::Raw => panic!("no stream of raw pixels is kept"),
    }
}

/// `frames` as [`stream`] reads them: for each, whether it is a keyframe,
/// its length and its bytes.
#[cfg(feature = "nvenc")]
pub(super) fn kept(frames: &[EncodedFrame]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.push(u8::from(frame.keyframe));
        bytes.extend_from_slice(&u32::try_from(frame.data.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(&frame.data);
    }
    bytes
}

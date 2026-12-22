//! A short stream in each codec, for testing decoders where there is no
//! card to encode one.
//!
//! The streams are kept beside this file. A machine with an NVIDIA card
//! makes them anew with the test that is ignored in `nvenc/tests.rs`.

use std::time::Duration;

use cast_frame::{Codec, EncodedFrame, Size};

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

/// The stream of `codec` that is kept here, if one is.
#[cfg(feature = "ffmpeg")]
pub(super) fn stream(codec: Codec) -> Option<Vec<EncodedFrame>> {
    let kept: &[u8] = match codec {
        Codec::H264 => include_bytes!("quarters.h264.bin"),
        Codec::Hevc => include_bytes!("quarters.hevc.bin"),
        Codec::Raw => return None,
    };
    let mut rest = kept;
    let mut frames = Vec::new();
    while let Some((&keyframe, after)) = rest.split_first() {
        let (len, after) = after.split_first_chunk::<4>().unwrap();
        let (data, after) = after.split_at(usize::try_from(u32::from_le_bytes(*len)).unwrap());
        frames.push(EncodedFrame {
            codec,
            keyframe: keyframe != 0,
            pts: pts_of(u32::try_from(frames.len()).unwrap()),
            data: data.to_vec().into(),
        });
        rest = after;
    }
    Some(frames)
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

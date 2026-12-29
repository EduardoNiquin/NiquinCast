//! The streams that are kept, and what a decoder has to make of them.

use cast_frame::{Codec, EncodedFrame, Frame, FrameBuffer};

use super::{Color, FRAMES, SIZE, pts_of, quarters};
use crate::Decoder;

/// The stream of `codec` that is kept here, if one is.
pub(in crate::backend) fn stream(codec: Codec) -> Option<Vec<EncodedFrame>> {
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

/// The sample at column `x` and row `y` of a plane `columns` wide.
fn sample(plane: &[u8], columns: u32, x: u32, y: u32) -> u8 {
    plane[usize::try_from(y * columns + x).unwrap()]
}

/// What `frame` holds at the middle of each quarter, as brightness and the
/// two of chroma.
fn quarters_of(frame: &Frame) -> [[u8; 3]; 4] {
    let FrameBuffer::Yuv420(planes) = frame.buffer() else {
        panic!("a video codec decoded to something other than planes");
    };
    let size = frame.size();
    let chroma = planes.chroma_size();
    let middles = [(1, 1), (3, 1), (1, 3), (3, 3)];
    middles.map(|(column, row)| {
        let (x, y) = (size.width * column / 4, size.height * row / 4);
        let (chroma_x, chroma_y) = (chroma.width * column / 4, chroma.height * row / 4);
        [
            sample(planes.luma(), size.width, x, y),
            sample(planes.chroma_blue(), chroma.width, chroma_x, chroma_y),
            sample(planes.chroma_red(), chroma.width, chroma_x, chroma_y),
        ]
    })
}

/// Whether what was decoded is the colour that was encoded, as near as a
/// codec that loses a little keeps it.
fn close(decoded: [u8; 3], color: Color) -> bool {
    decoded
        .iter()
        .zip(color.yuv)
        .all(|(&decoded, encoded)| decoded.abs_diff(encoded) <= 4)
}

/// The pictures `decoder` makes of the stream kept for its codec, each with
/// the number of the picture it is, going by its time.
pub(in crate::backend) fn pictures(decoder: &mut dyn Decoder) -> Vec<(u32, Frame)> {
    let stream = stream(decoder.codec()).unwrap();
    let numbered = |frame: Frame| {
        let number = (0..FRAMES).find(|&index| pts_of(index) == frame.pts());
        (
            number.expect("a picture came back with a time no frame had"),
            frame,
        )
    };
    stream
        .into_iter()
        .filter_map(|encoded| decoder.decode(encoded).unwrap())
        .map(numbered)
        .collect()
}

/// Asserts that every picture `decoder` made of its codec's stream is the
/// one of its time as it went in.
pub(in crate::backend) fn assert_each_is_as_it_went_in(pictures: &[(u32, Frame)], codec: Codec) {
    for (number, frame) in pictures {
        assert_eq!(frame.size(), SIZE);
        let came_back = quarters_of(frame);
        let went_in = quarters(*number);
        assert!(
            came_back
                .iter()
                .zip(went_in)
                .all(|(&came_back, color)| close(came_back, color)),
            "picture {number} of {codec:?} came back as {came_back:?}"
        );
    }
}

//! These read the streams kept in `testdata`, so they need no card.

use cast_frame::FrameBuffer;

use super::super::testdata::{self, Color};
use super::*;

/// The decoder of `codec`, in a build of FFmpeg that has one.
fn decoder(codec: Codec) -> Option<SoftwareDecoder> {
    SoftwareDecoder::every()
        .into_iter()
        .find(|decoder| decoder.codec() == codec)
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

#[test]
fn this_build_decodes_h264() {
    // Every system this is built for has a decoder of it. Of HEVC, not
    // every one does.
    assert!(decoder(Codec::H264).is_some());
}

#[test]
fn no_decoder_is_made_for_raw_pixels() {
    assert!(SoftwareDecoder::of(Codec::Raw).is_none());
}

/// The pictures `decoder` makes of the stream kept for its codec, each with
/// the number of the picture it is, going by its time.
fn pictures(decoder: &mut SoftwareDecoder) -> Vec<(u32, Frame)> {
    let stream = testdata::stream(decoder.codec()).unwrap();
    let numbered = |frame: Frame| {
        let number = (0..testdata::FRAMES).find(|&index| testdata::pts_of(index) == frame.pts());
        (
            number.expect("a picture came back with a time no frame had"),
            frame,
        )
    };
    stream
        .iter()
        .filter_map(|encoded| decoder.decode(encoded).unwrap())
        .map(numbered)
        .collect()
}

#[test]
fn every_picture_that_comes_back_is_the_one_of_its_time_as_it_went_in() {
    for mut decoder in SoftwareDecoder::every() {
        let codec = decoder.codec();

        let pictures = pictures(&mut decoder);

        for (number, frame) in &pictures {
            assert_eq!(frame.size(), testdata::SIZE);
            let came_back = quarters_of(frame);
            let went_in = testdata::quarters(*number);
            assert!(
                came_back
                    .iter()
                    .zip(went_in)
                    .all(|(&came_back, color)| close(came_back, color)),
                "picture {number} of {codec:?} came back as {came_back:?}"
            );
        }
    }
}

#[test]
fn pictures_come_in_order_and_at_most_a_frame_late() {
    for mut decoder in SoftwareDecoder::every() {
        let codec = decoder.codec();

        let numbers: Vec<u32> = pictures(&mut decoder)
            .iter()
            .map(|(number, _)| *number)
            .collect();

        // All of them, or all but the last, which a decoder that is a
        // frame late still holds.
        let on_time: Vec<u32> = (0..testdata::FRAMES).collect();
        assert!(
            numbers == on_time || numbers == on_time[..on_time.len() - 1],
            "the pictures of {codec:?} came back as {numbers:?}"
        );
    }
}

#[test]
fn a_frame_of_another_codec_is_refused() {
    let mut decoder = decoder(Codec::H264).unwrap();
    let frame = EncodedFrame {
        codec: Codec::Hevc,
        keyframe: true,
        pts: Duration::ZERO,
        data: Vec::new(),
    };

    let error = decoder.decode(&frame).unwrap_err();

    assert!(
        matches!(
            error,
            CodecError::AnotherCodec {
                expected: Codec::H264,
                given: Codec::Hevc
            }
        ),
        "the frame was refused with {error:?}"
    );
}

#[test]
fn bytes_that_are_no_stream_are_an_error_and_the_decoder_goes_on_after_them() {
    let mut decoder = decoder(Codec::H264).unwrap();
    let stream = testdata::stream(Codec::H264).unwrap();
    let noise = EncodedFrame {
        data: vec![0x5A; 64],
        ..stream[0].clone()
    };

    let error = decoder.decode(&noise).unwrap_err();
    let after = pictures(&mut decoder);

    assert!(
        matches!(error, CodecError::Backend(_)),
        "the noise was refused with {error:?}"
    );
    assert!(
        after.len() >= 2,
        "{} pictures followed the noise",
        after.len()
    );
}

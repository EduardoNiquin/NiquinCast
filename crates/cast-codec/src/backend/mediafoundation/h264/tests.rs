use super::*;

/// The parameter sets NVENC made for 1920×1080, as it made them.
const SEQUENCE: &str =
    "67640033ac2b0880f0044fcb80b5010d05400000fa000075303800001e84800411aef2e0f8e1508c";
const PICTURE: &str = "68eb8f2c";

/// The bytes `hex` writes out.
pub(in super::super) fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn annex_b(units: &[&[u8]]) -> Vec<u8> {
    units
        .iter()
        .flat_map(|unit| [&[0, 0, 0, 1][..], unit].concat())
        .collect()
}

fn kinds(stream: &[u8]) -> Vec<u8> {
    units(stream).map(|unit| kind_of(unit.bytes)).collect()
}

#[test]
fn units_are_found_after_start_codes_of_either_length() {
    let stream = [0, 0, 1, 0x67, 0xAA, 0, 0, 0, 1, 0x68, 0, 0, 1, 0x65, 0x88];

    let found: Vec<(usize, &[u8])> = units(&stream)
        .map(|unit| (unit.start_code.len(), unit.bytes))
        .collect();

    let expected: [(usize, &[u8]); 3] = [(3, &[0x67, 0xAA]), (4, &[0x68]), (3, &[0x65, 0x88])];
    assert_eq!(found, expected);
    assert_eq!(units(&[1, 2, 3]).count(), 0);
}

#[test]
fn the_sets_of_a_keyframe_are_marked_and_the_rest_of_it_stays_as_it_was() {
    let slice = [0x65, 0x88, 0x84, 0x00, 0x10];
    let frame = annex_b(&[&bytes(SEQUENCE), &bytes(PICTURE), &slice]);

    let finished = Stream::default().finish(&frame).unwrap();

    let (_, marked) = Sequence::read_and_marked(&bytes(SEQUENCE)).unwrap();
    assert!(finished.keyframe);
    assert_eq!(finished.data, annex_b(&[&marked, &bytes(PICTURE), &slice]));
}

#[test]
fn a_keyframe_without_sets_gets_those_of_the_stream_after_what_begins_the_frame() {
    let mut stream = Stream::default();
    stream
        .read_header(&annex_b(&[&bytes(SEQUENCE), &bytes(PICTURE)]))
        .unwrap();

    let finished = stream
        .finish(&annex_b(&[&[0x09, 0x10], &[0x65, 0x88, 0x84]]))
        .unwrap();

    assert_eq!(kinds(&finished.data), [9, 7, 8, 5]);
    // A frame that is no keyframe needs none.
    let after = stream.finish(&annex_b(&[&[0x41, 0x9A, 0x24]])).unwrap();
    assert!(!after.keyframe);
    assert_eq!(kinds(&after.data), [1]);
}

#[test]
fn a_keyframe_of_a_stream_that_never_had_sets_is_an_error() {
    let frame = annex_b(&[&[0x65, 0x88, 0x84]]);

    assert_eq!(Stream::default().finish(&frame), Err(Malformed));
}

#[test]
fn a_set_takes_the_place_of_the_one_of_the_same_number() {
    let mut stream = Stream::default();
    let sets = annex_b(&[&bytes(SEQUENCE), &bytes(PICTURE)]);

    stream.read_header(&sets).unwrap();
    stream.read_header(&sets).unwrap();

    assert_eq!((stream.sequences.len(), stream.pictures.len()), (1, 1));
}

/// The stream a card made that is kept for the tests of decoders.
#[cfg(feature = "ffmpeg")]
fn kept() -> Vec<cast_frame::EncodedFrame> {
    use super::super::super::testdata;
    testdata::stream(cast_frame::Codec::H264).unwrap()
}

#[cfg(feature = "ffmpeg")]
#[test]
fn the_quantizer_of_each_frame_of_a_real_stream_is_read() {
    let mut stream = Stream::default();

    let read: Vec<(bool, Option<u32>)> = kept()
        .iter()
        .map(|frame| stream.finish(&frame.data).unwrap())
        .map(|finished| (finished.keyframe, finished.quantizer))
        .collect();

    // As FFmpeg's `trace_headers` reads them: 26 and four less.
    assert_eq!(
        read,
        [(true, Some(22)), (false, Some(22)), (false, Some(22))]
    );
}

#[cfg(feature = "ffmpeg")]
#[test]
fn a_decoder_makes_the_same_pictures_of_a_real_stream_that_was_put_right() {
    use cast_frame::{Codec, FrameBuffer};

    let pictures = |frames: Vec<cast_frame::EncodedFrame>| {
        let mut decoder = super::super::super::decoders(None)
            .into_iter()
            .find(|decoder| decoder.codec() == Codec::H264)
            .unwrap();
        frames
            .into_iter()
            .filter_map(|frame| decoder.decode(frame).unwrap())
            .map(|picture| match picture.buffer() {
                FrameBuffer::Yuv420(planes) => (picture.size(), planes.luma().to_vec()),
                _ => panic!("a video codec decoded to something other than planes"),
            })
            .collect::<Vec<_>>()
    };
    let mut stream = Stream::default();
    let finished = kept()
        .into_iter()
        .map(|frame| cast_frame::EncodedFrame {
            data: stream.finish(&frame.data).unwrap().data.into(),
            ..frame
        })
        .collect();

    let made = pictures(finished);

    // Fedora's decoder is one picture late.
    assert!(made.len() >= kept().len() - 1, "{} pictures", made.len());
    assert_eq!(made, pictures(kept()));
}

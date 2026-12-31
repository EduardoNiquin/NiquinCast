use super::*;

/// The parameter sets NVENC made for 1920×1080, as it made them.
const SEQUENCE: &str =
    "67640033ac2b0880f0044fcb80b5010d05400000fa000075303800001e84800411aef2e0f8e1508c";
const PICTURE: &str = "68eb8f2c";

/// The parameter sets NVENC made for 256×144 in HEVC, as it made them.
const HEVC_VIDEO: &str = "40010c01ffff01600000030090000003000003003f84302400";
pub(super) const HEVC_SEQUENCE: &str = "42010101600000030090000003000003003fa008080a1f139610d2\
     90846410d55555543016a021a0a080000003008000001e3002ef288001e8480041188000";
pub(super) const HEVC_PICTURE: &str = "4401c0f7c0cc9000";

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

/// The first byte of each unit of `stream`.
fn beginnings(stream: &[u8]) -> Vec<u8> {
    units(stream).map(|unit| unit.bytes[0]).collect()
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

    let finished = Stream::of(Codec::H264).finish(&frame).unwrap();

    let mut other = Stream::of(Codec::H264);
    let marked = other.sets.keep(7, &bytes(SEQUENCE)).unwrap();
    assert!(finished.keyframe);
    assert_eq!(finished.data, annex_b(&[marked, &bytes(PICTURE), &slice]));
}

#[test]
fn a_keyframe_without_sets_gets_those_of_the_stream_after_what_begins_the_frame() {
    let mut stream = Stream::of(Codec::H264);
    stream
        .read_header(&annex_b(&[&bytes(SEQUENCE), &bytes(PICTURE)]))
        .unwrap();

    let finished = stream
        .finish(&annex_b(&[&[0x09, 0x10], &[0x65, 0x88, 0x84]]))
        .unwrap();

    assert_eq!(beginnings(&finished.data), [0x09, 0x67, 0x68, 0x65]);
    // A frame that is no keyframe needs none.
    let after = stream.finish(&annex_b(&[&[0x41, 0x9A, 0x24]])).unwrap();
    assert!(!after.keyframe);
    assert_eq!(beginnings(&after.data), [0x41]);
}

#[test]
fn a_keyframe_of_a_stream_that_never_had_sets_is_an_error() {
    let frame = annex_b(&[&[0x65, 0x88, 0x84]]);

    assert_eq!(Stream::of(Codec::H264).finish(&frame), Err(Malformed));
}

#[test]
fn a_set_takes_the_place_of_the_one_of_the_same_number() {
    for (codec, sets) in [
        (Codec::H264, &[SEQUENCE, PICTURE][..]),
        (Codec::Hevc, &[HEVC_VIDEO, HEVC_SEQUENCE, HEVC_PICTURE]),
    ] {
        let mut stream = Stream::of(codec);
        let units: Vec<Vec<u8>> = sets.iter().map(|set| bytes(set)).collect();
        let units: Vec<&[u8]> = units.iter().map(Vec::as_slice).collect();

        // None while one is missing.
        stream.read_header(&annex_b(&units[1..])).unwrap();
        assert_eq!(stream.sets.all(), None);
        stream.read_header(&annex_b(&units)).unwrap();
        stream.read_header(&annex_b(&units)).unwrap();

        let all = stream.sets.all().unwrap();
        assert_eq!(all.len(), sets.len());
        // In the order in which they say something of one another.
        for (set, given) in all.iter().zip(&units) {
            assert_eq!(set[0], given[0]);
        }
    }
}

#[test]
fn a_keyframe_of_hevc_that_came_without_sets_gets_them_too() {
    let sets = [HEVC_VIDEO, HEVC_SEQUENCE, HEVC_PICTURE].map(bytes);
    let mut stream = Stream::of(Codec::Hevc);
    stream
        .read_header(&annex_b(&sets.each_ref().map(Vec::as_slice)))
        .unwrap();

    // A picture that begins the stream anew, in either way there is, and one
    // that another picture may come before.
    for slice in [0x26, 0x28, 0x2A] {
        let finished = stream
            .finish(&annex_b(&[&[0x46, 0x01, 0x50], &[slice, 0x01, 0xAF, 0x13]]))
            .unwrap();
        assert!(finished.keyframe);
        assert_eq!(beginnings(&finished.data), [0x46, 0x40, 0x42, 0x44, slice]);
    }
    let after = stream.finish(&annex_b(&[&[0x02, 0x01, 0xD0]])).unwrap();
    assert!(!after.keyframe);
    assert_eq!(beginnings(&after.data), [0x02]);
}

/// The stream of `codec` a card made that is kept for the tests of decoders.
#[cfg(feature = "ffmpeg")]
fn kept(codec: Codec) -> Vec<cast_frame::EncodedFrame> {
    use super::super::super::testdata;
    testdata::stream(codec).unwrap()
}

#[cfg(feature = "ffmpeg")]
#[test]
fn the_quantizer_of_each_frame_of_a_real_stream_is_read() {
    for codec in [Codec::H264, Codec::Hevc] {
        let mut stream = Stream::of(codec);

        let read: Vec<(bool, Option<u32>)> = kept(codec)
            .iter()
            .map(|frame| stream.finish(&frame.data).unwrap())
            .map(|finished| (finished.keyframe, finished.quantizer))
            .collect();

        // As FFmpeg's `trace_headers` reads them: 26 and four less.
        assert_eq!(
            read,
            [(true, Some(22)), (false, Some(22)), (false, Some(22))],
            "{codec:?}"
        );
    }
}

/// The decoder of `codec` that this machine has, if any: Fedora's FFmpeg has
/// none of HEVC.
#[cfg(feature = "ffmpeg")]
fn decoder(codec: Codec) -> Option<Box<dyn crate::Decoder>> {
    super::super::super::decoders(None)
        .into_iter()
        .find(|decoder| decoder.codec() == codec)
}

#[cfg(feature = "ffmpeg")]
#[test]
fn a_decoder_makes_the_same_pictures_of_a_real_stream_that_was_put_right() {
    use cast_frame::FrameBuffer;

    let pictures = |codec, frames: Vec<cast_frame::EncodedFrame>| {
        let mut decoder = decoder(codec).unwrap();
        frames
            .into_iter()
            .filter_map(|frame| decoder.decode(frame).unwrap())
            .map(|picture| match picture.buffer() {
                FrameBuffer::Yuv420(planes) => (picture.size(), planes.luma().to_vec()),
                _ => panic!("a video codec decoded to something other than planes"),
            })
            .collect::<Vec<_>>()
    };
    for codec in [Codec::H264, Codec::Hevc] {
        if decoder(codec).is_none() {
            assert_ne!(codec, Codec::H264, "every system decodes it");
            continue;
        }
        let mut stream = Stream::of(codec);
        let finished = kept(codec)
            .into_iter()
            .map(|frame| cast_frame::EncodedFrame {
                data: stream.finish(&frame.data).unwrap().data.into(),
                ..frame
            })
            .collect();

        let made = pictures(codec, finished);

        // Fedora's decoder is one picture late.
        assert!(
            made.len() >= kept(codec).len() - 1,
            "{} pictures of {codec:?}",
            made.len()
        );
        assert_eq!(made, pictures(codec, kept(codec)), "{codec:?}");
    }
}

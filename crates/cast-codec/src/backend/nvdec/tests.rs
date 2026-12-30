//! What the card decodes, against the streams kept in `testdata`. Those
//! that decode need an NVIDIA card, and are run by hand on a machine that
//! has one: `cargo test -p cast-codec --all-features -- --ignored nvdec`.

use cast_frame::FrameBuffer;

use super::super::testdata::{self, assert_each_is_as_it_went_in, pictures};
use super::*;

/// The codecs a host sends.
const CODECS: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// A decoder of `codec` whose pictures go to memory.
fn into_memory(codec: Codec) -> NvdecDecoder {
    let card = Card::open(None).expect("needs an NVIDIA card");
    card.decoder(codec).expect("the card decodes both codecs")
}

#[test]
fn chroma_is_taken_apart_into_its_two_planes() {
    let mut planes = [0; 6];

    unweave(&[1, 10, 2, 20, 3, 30], &mut planes);

    assert_eq!(planes, [1, 2, 3, 10, 20, 30]);
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn every_frame_gives_its_own_picture_as_it_went_in() {
    for codec in CODECS {
        let mut decoder = into_memory(codec);

        let pictures = pictures(&mut decoder);

        // One for each, and none a frame late.
        let numbers: Vec<u32> = pictures.iter().map(|(number, _)| *number).collect();
        let all: Vec<u32> = (0..testdata::FRAMES).collect();
        assert_eq!(numbers, all, "{codec:?}");
        assert_each_is_as_it_went_in(&pictures, codec);
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_shared_card_keeps_the_pictures_which_outlive_their_decoder() {
    let renderers = Device::open().expect("needs an NVIDIA card");
    let shared = renderers.gpu_device();
    for codec in CODECS {
        let mut decoder = Card::open(Some(&shared)).unwrap().decoder(codec).unwrap();
        let frames: Vec<Frame> = testdata::stream(codec)
            .unwrap()
            .into_iter()
            .map(|frame| decoder.decode(frame).unwrap().unwrap())
            .collect();
        drop(decoder);

        for (index, frame) in (0..).zip(&frames) {
            let FrameBuffer::Gpu(picture) = frame.buffer() else {
                panic!("a picture for a renderer on the card left it");
            };
            assert_eq!(picture.device().context(), shared.context());
            assert_eq!(frame.size(), testdata::SIZE);
            assert_eq!(frame.pts(), testdata::pts_of(index));
            // The middle of the first quarter, still there.
            let mut sample = [0];
            let (x, y) = (testdata::SIZE.width / 4, testdata::SIZE.height / 4);
            let place = picture.address()
                + u64::from(y) * u64::try_from(picture.pitch()).unwrap()
                + u64::from(x);
            renderers
                .read(place, picture.pitch(), 1, &mut sample)
                .unwrap();
            let [color, ..] = testdata::quarters(index);
            assert!(
                sample[0].abs_diff(color.yuv[0]) <= 4,
                "picture {index} of {codec:?} holds {sample:?}"
            );
        }
    }
}

#[cfg(feature = "nvenc")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_that_is_too_small_for_the_card_is_refused_for_that() {
    use std::num::NonZeroU32;

    use super::super::{nvenc, testdata::pts_of};
    use crate::{Encoder, Target};

    let target = Target {
        bitrate: NonZeroU32::new(2_000_000).unwrap(),
        frame_rate: NonZeroU32::new(60).unwrap(),
    };
    let size = cast_frame::Size::new(160, 90);
    let pixels = vec![0x40; 160 * 90 * 4];
    let format = cast_frame::PixelFormat::Bgrx8;
    let picture = Frame::from_packed(size, format, pixels, pts_of(0)).unwrap();
    let card = nvenc::Device::open().expect("needs an NVIDIA card");
    let mut encoder = nvenc::NvencEncoder::of(Codec::Hevc, target, card).unwrap();
    let frame = encoder.encode(&picture).unwrap();

    let refused = into_memory(Codec::Hevc).decode(frame).unwrap_err();

    let why = cast_core::app::chain(&refused);
    assert!(why.contains("the card decodes no pictures of"), "{why}");
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_decoder_that_begins_anew_waits_for_the_keyframe_of_the_other_stream() {
    for codec in CODECS {
        let mut decoder = into_memory(codec);
        let stream = testdata::stream(codec).unwrap();
        decoder.decode(stream[0].clone()).unwrap();

        decoder.begin_anew();

        decoder.decode(stream[1].clone()).unwrap_err();
        assert_each_is_as_it_went_in(&pictures(&mut decoder), codec);
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_frame_of_another_codec_is_refused() {
    let frame = testdata::stream(Codec::Hevc).unwrap().remove(0);

    let refused = into_memory(Codec::H264).decode(frame);

    assert!(
        matches!(
            refused,
            Err(CodecError::AnotherCodec {
                expected: Codec::H264,
                given: Codec::Hevc
            })
        ),
        "got {refused:?}"
    );
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn bytes_that_are_no_stream_are_an_error_and_a_keyframe_goes_on_after_them() {
    for codec in CODECS {
        let mut decoder = into_memory(codec);
        let noise = EncodedFrame {
            data: vec![0x5A; 64].into(),
            ..testdata::stream(codec).unwrap().remove(0)
        };

        let refused = decoder.decode(noise);
        let after = pictures(&mut decoder);

        assert!(
            matches!(refused, Err(CodecError::Backend(_))),
            "{codec:?}: got {refused:?}"
        );
        assert_eq!(after.len(), 3, "{codec:?}");
        assert_each_is_as_it_went_in(&after, codec);
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_frame_that_depends_on_none_that_came_is_an_error() {
    for codec in CODECS {
        let orphan = testdata::stream(codec).unwrap().remove(1);

        let refused = into_memory(codec).decode(orphan);

        assert!(
            matches!(refused, Err(CodecError::Backend(_))),
            "{codec:?}: got {refused:?}"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_frame_that_arrived_damaged_is_an_error() {
    for codec in CODECS {
        let mut decoder = into_memory(codec);
        let mut frames = testdata::stream(codec).unwrap();
        // The keyframe, whose slice holds noise from its middle on.
        let (mut data, _) = frames.remove(0).data.into_parts();
        let middle = data.len() / 2;
        data[middle..].fill(0x5A);
        let damaged = EncodedFrame {
            data: data.into(),
            ..testdata::stream(codec).unwrap().remove(0)
        };

        let refused = decoder.decode(damaged);

        assert!(refused.is_err(), "{codec:?}: got {refused:?}");
    }
}

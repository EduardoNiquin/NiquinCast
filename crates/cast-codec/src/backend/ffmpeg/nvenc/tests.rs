//! Most of these need an NVIDIA card, and are run by hand on a machine
//! that has one: `cargo test -p cast-codec --features ffmpeg -- --ignored`.

use super::*;

const NEEDS_A_CARD: &str = "needs an NVIDIA card";

const SIZE: Size = Size::new(1280, 720);
const FRAME_RATE: u32 = 60;

fn target(bitrate: u32) -> Target {
    Target {
        bitrate: NonZeroU32::new(bitrate).unwrap(),
        frame_rate: NonZeroU32::new(FRAME_RATE).unwrap(),
    }
}

fn encoder(codec: Codec, bitrate: u32) -> NvencEncoder {
    NvencEncoder::of(codec, target(bitrate)).unwrap()
}

/// The time of frame `index` of a stream.
fn pts_of(index: u32) -> Duration {
    Duration::from_secs(1) * index / FRAME_RATE
}

/// A frame whose every pixel is what `pixel` says of its column, its row
/// and the frame's place in the stream.
fn frame(size: Size, index: u32, pixel: impl Fn(u32, u32, u32) -> [u8; 4]) -> Frame {
    let pixels = (0..size.height)
        .flat_map(|y| (0..size.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y, index))
        .collect();
    Frame::from_packed(size, PixelFormat::Bgrx8, pixels, pts_of(index)).unwrap()
}

/// Stripes that move a little with every frame, as a window that is
/// dragged does.
fn moving(x: u32, y: u32, index: u32) -> [u8; 4] {
    let shade = |value: u32| u8::try_from(value % 256).unwrap();
    [
        shade(x + 4 * index),
        shade(y + 2 * index),
        shade(x / 8 + y / 8),
        0,
    ]
}

/// The same picture in every frame, as a desktop nobody touches.
fn still(x: u32, y: u32, _index: u32) -> [u8; 4] {
    moving(x, y, 0)
}

/// Noise that is new in every frame: the most a picture can cost.
fn noise(x: u32, y: u32, index: u32) -> [u8; 4] {
    let mut state = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA6B))
        .wrapping_add(index.wrapping_mul(0xC2B2_AE35));
    state ^= state >> 15;
    state = state.wrapping_mul(0x2C1B_3C6D);
    state ^= state >> 12;
    let [blue, green, red, _] = state.to_le_bytes();
    [blue, green, red, 0]
}

/// The first `count` frames of a stream of `pixel`, encoded.
fn stream(
    encoder: &mut NvencEncoder,
    count: u32,
    pixel: impl Fn(u32, u32, u32) -> [u8; 4] + Copy,
) -> Vec<EncodedFrame> {
    (0..count)
        .map(|index| encoder.encode(&frame(SIZE, index, pixel)).unwrap())
        .collect()
}

/// The kinds of the units an encoded frame is made of, by the number its
/// codec gives each kind.
fn units(frame: &EncodedFrame) -> Vec<u8> {
    let kind = |header: u8| match frame.codec {
        Codec::H264 => header & 0x1F,
        Codec::Hevc => (header >> 1) & 0x3F,
        Codec::Raw => panic!("raw pixels are not made of units"),
    };
    // Every unit follows the bytes 0, 0, 1.
    frame
        .data
        .windows(4)
        .filter(|window| window[..3] == [0, 0, 1])
        .map(|window| kind(window[3]))
        .collect()
}

/// What tells a decoder how to read a stream, and a picture that needs no
/// other: together, a place where a stream can be picked up.
struct Kinds {
    parameter_sets: &'static [u8],
    whole_pictures: &'static [u8],
}

const fn kinds_of(codec: Codec) -> Kinds {
    match codec {
        Codec::H264 => Kinds {
            parameter_sets: &[7, 8],
            whole_pictures: &[5],
        },
        Codec::Hevc => Kinds {
            parameter_sets: &[32, 33, 34],
            whole_pictures: &[19, 20],
        },
        Codec::Raw => panic!("raw pixels are not made of units"),
    }
}

/// Whether a stream can be picked up at `frame`, going by what is in it.
fn starts_a_stream(frame: &EncodedFrame) -> bool {
    let kinds = kinds_of(frame.codec);
    let units = units(frame);
    kinds.parameter_sets.iter().all(|set| units.contains(set))
        && units.iter().any(|unit| kinds.whole_pictures.contains(unit))
}

/// Whether `frame` has nothing of what starts a stream.
fn depends_on_earlier_frames(frame: &EncodedFrame) -> bool {
    let kinds = kinds_of(frame.codec);
    let starters = [kinds.parameter_sets, kinds.whole_pictures].concat();
    !units(frame).iter().any(|unit| starters.contains(unit))
}

fn megabits(frames: &[EncodedFrame]) -> f64 {
    let bytes: usize = frames.iter().map(|frame| frame.data.len()).sum();
    let seconds = f64::from(u32::try_from(frames.len()).unwrap()) / f64::from(FRAME_RATE);
    f64::from(u32::try_from(bytes).unwrap()) * 8.0 / seconds / 1e6
}

#[test]
fn nvenc_encodes_the_video_codecs_and_not_raw_pixels() {
    let target = target(1_000_000);

    assert!(NvencEncoder::of(Codec::Raw, target).is_none());
    for codec in CODECS {
        let encoder = NvencEncoder::of(codec, target).unwrap();
        assert_eq!(encoder.codec(), codec);
    }
}

#[test]
fn the_encoder_may_run_ahead_of_its_rate_by_what_one_frame_takes() {
    assert_eq!(buffer_of(target(20_000_000)), 333_333);
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn the_card_of_this_machine_encodes_every_codec_nvenc_has() {
    assert_eq!(usable(), CODECS, "{NEEDS_A_CARD}");
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_stream_starts_with_a_frame_it_can_be_picked_up_at_and_goes_on_from_there() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);

        let frames = stream(&mut encoder, 8, moving);

        assert!(frames[0].keyframe && starts_a_stream(&frames[0]));
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame.codec, codec);
            assert_eq!(frame.pts, pts_of(u32::try_from(index).unwrap()));
            assert!(
                !frame.data.is_empty(),
                "frame {index} of {codec:?} is empty"
            );
        }
        for (index, frame) in frames.iter().enumerate().skip(1) {
            assert!(
                !frame.keyframe && depends_on_earlier_frames(frame),
                "frame {index} of {codec:?} is made of {:?}",
                units(frame)
            );
        }
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_keyframe_that_is_asked_for_is_the_next_frame_and_no_other() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 3, moving);

        encoder.request_keyframe();
        let asked_for = encoder.encode(&frame(SIZE, 3, moving)).unwrap();
        let after = encoder.encode(&frame(SIZE, 4, moving)).unwrap();

        assert!(asked_for.keyframe && starts_a_stream(&asked_for));
        assert!(!after.keyframe && depends_on_earlier_frames(&after));
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_that_does_not_change_costs_next_to_nothing() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 20_000_000);

        let frames = stream(&mut encoder, 180, still);

        // Once the picture is there, which takes more than one frame: the
        // first ones may not run ahead of the rate.
        let rate = megabits(&frames[60..]);
        assert!(
            rate < 1.0,
            "a still picture in {codec:?} took {rate:.2} Mbit/s"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_that_is_all_new_keeps_to_the_rate() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 20_000_000);

        let frames = stream(&mut encoder, 120, noise);

        let rate = megabits(&frames);
        assert!(
            (10.0..22.0).contains(&rate),
            "noise in {codec:?} took {rate:.2} Mbit/s of the 20 it may"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn frames_of_another_size_start_the_stream_anew() {
    let smaller = Size::new(640, 480);
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 2, moving);

        let resized = encoder.encode(&frame(smaller, 2, moving)).unwrap();
        let after = encoder.encode(&frame(smaller, 3, moving)).unwrap();

        assert!(resized.keyframe && starts_a_stream(&resized));
        assert!(!after.keyframe && depends_on_earlier_frames(&after));
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_size_the_card_cannot_encode_is_an_error_and_the_encoder_goes_on_after_it() {
    let mut encoder = encoder(Codec::H264, 10_000_000);
    // Wider than H.264 goes on any card.
    let too_wide = frame(Size::new(8192, 16), 0, still);

    let error = encoder.encode(&too_wide).unwrap_err();
    let after = encoder.encode(&frame(SIZE, 1, moving)).unwrap();

    let CodecError::Backend(cause) = &error else {
        panic!("the frame was refused with {error:?}");
    };
    assert_eq!(
        cause.to_string(),
        "no hardware encoder could be opened for frames of 8192x16"
    );
    assert!(after.keyframe && starts_a_stream(&after));
}

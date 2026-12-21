//! Most of these need an NVIDIA card, and are run by hand on a machine
//! that has one: `cargo test -p cast-codec --features ffmpeg -- --ignored`.

use super::super::testdata;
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
    NvencEncoder::of(codec, target(bitrate), None).unwrap()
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

    assert!(NvencEncoder::of(Codec::Raw, target, None).is_none());
    for codec in CODECS {
        let encoder = NvencEncoder::of(codec, target, None).unwrap();
        assert_eq!(encoder.codec(), codec);
    }
}

#[test]
fn the_encoder_may_run_ahead_of_its_rate_by_what_one_frame_takes() {
    assert_eq!(buffer_of(target(20_000_000)), 333_333);
}

#[test]
fn a_frame_rate_other_than_the_one_a_session_was_opened_for_is_kept_to_by_the_bitrate() {
    let opened = NonZeroU32::new(60).unwrap();
    let at = |bitrate, frame_rate| Target {
        bitrate: NonZeroU32::new(bitrate).unwrap(),
        frame_rate: NonZeroU32::new(frame_rate).unwrap(),
    };

    assert_eq!(for_frame_rate(at(2_000_000, 60), opened), 2_000_000);
    // Half the frames, each twice as large.
    assert_eq!(for_frame_rate(at(2_000_000, 30), opened), 4_000_000);
    // A desktop at 165 frames a second: each one smaller.
    assert_eq!(for_frame_rate(at(2_000_000, 240), opened), 500_000);
    assert_eq!(for_frame_rate(at(u32::MAX, 1), opened), u32::MAX);
    assert_eq!(for_frame_rate(at(1, 240), opened), 1);
}

#[test]
fn the_floor_on_quality_is_the_one_the_card_is_given() {
    let given: Vec<String> = OPTIONS
        .iter()
        .filter(|(name, _)| *name == c"qmin")
        .map(|(_, value)| value.to_string_lossy().into_owned())
        .collect();

    assert_eq!(given, [FLOOR.to_string()]);
}

#[test]
fn the_quantizer_of_a_frame_is_one_more_than_ffmpeg_reports() {
    assert_eq!(quantizer_of(FLOOR - 1), FLOOR);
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

/// A desktop: a flat background, a grid of thin lines and a block of
/// strokes as thin as text.
fn desktop(x: u32, y: u32, _index: u32) -> [u8; 4] {
    let in_text = (100..700).contains(&x) && (100..500).contains(&y);
    if x.is_multiple_of(64) || y.is_multiple_of(64) {
        [200, 200, 200, 0]
    } else if in_text && (x / 2 + y / 3).is_multiple_of(5) && y % 12 < 8 {
        [20, 20, 20, 0]
    } else {
        [60, 90, 120, 0]
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_still_picture_is_refined_until_it_is_as_fine_as_the_floor_lets_it_be() {
    /// More than the card took at this rate when it was measured: 20 for a
    /// screen four times as large.
    const PATIENCE: u32 = 60;
    for codec in CODECS {
        // Little to spend on each frame: the first one has to be coarse.
        let mut encoder = encoder(codec, 2_000_000);
        assert!(!encoder.can_refine(), "{codec:?} before the first frame");

        encoder.encode(&frame(SIZE, 0, desktop)).unwrap();
        assert!(
            encoder.can_refine(),
            "the first frame of {codec:?} was fine"
        );
        let refined = (1..PATIENCE).find(|&index| {
            encoder.encode(&frame(SIZE, index, desktop)).unwrap();
            !encoder.can_refine()
        });
        let after: Vec<bool> = (PATIENCE..PATIENCE + 5)
            .map(|index| {
                encoder.encode(&frame(SIZE, index, desktop)).unwrap();
                encoder.can_refine()
            })
            .collect();

        assert!(refined.is_some(), "{codec:?} never got as fine as it may");
        assert_eq!(after, [false; 5], "{codec:?} after it did");
    }
}

/// The brightness a video stream holds for a pixel of a screen: BT.601 in
/// limited range.
fn luma_of([blue, green, red, _]: [u8; 4]) -> u8 {
    let weighted = 66 * u32::from(red) + 129 * u32::from(green) + 25 * u32::from(blue);
    u8::try_from(((weighted + 128) >> 8) + 16).unwrap()
}

/// How close the brightness of `decoded` is to that of picture `index` of
/// `pixel`, in decibels: the more, the closer. Above 40 the eye does not
/// tell them apart.
fn closeness(decoded: &Frame, index: u32, pixel: impl Fn(u32, u32, u32) -> [u8; 4]) -> f64 {
    let FrameBuffer::Yuv420(planes) = decoded.buffer() else {
        panic!("a video codec decoded to something other than planes");
    };
    let size = decoded.size();
    let positions = (0..size.height).flat_map(|y| (0..size.width).map(move |x| (x, y)));
    let squared: u64 = positions
        .zip(planes.luma())
        .map(|((x, y), &decoded)| u64::from(decoded.abs_diff(luma_of(pixel(x, y, index)))).pow(2))
        .sum();
    let samples = u64::from(size.width) * u64::from(size.height);
    // Counted in hundredths, which is as fine as this needs to tell.
    let hundredths = u32::try_from(squared * 100 / samples).unwrap();
    let mean = f64::from(hundredths.max(1)) / 100.0;
    10.0 * (255.0_f64.powi(2) / mean).log10()
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn what_the_card_encodes_comes_back_as_good_as_the_same_picture() {
    use super::super::decoder::FfmpegDecoder;

    type Picture = fn(u32, u32, u32) -> [u8; 4];
    let pictures: [(&str, Picture); 2] = [("a desktop", desktop), ("stripes that move", moving)];
    // Only the codecs this machine also decodes can be looked at.
    for mut decoder in FfmpegDecoder::every(None) {
        let codec = crate::Decoder::codec(&decoder);
        for (name, pixel) in pictures {
            let mut encoder = encoder(codec, 20_000_000);

            let decoded: Vec<Frame> = stream(&mut encoder, 30, pixel)
                .into_iter()
                .filter_map(|frame| crate::Decoder::decode(&mut decoder, frame).unwrap())
                .collect();

            // The last ones: by then the encoder has caught up with the
            // picture, which its first frames may not run ahead to.
            for frame in &decoded[20..] {
                // A decoder keeps the time of a picture to the microsecond.
                let shown_at = |index: &u32| pts_of(*index).as_micros() == frame.pts().as_micros();
                let index = (0..30).find(shown_at).unwrap();
                let closeness = closeness(frame, index, pixel);
                assert!(
                    closeness >= 45.0,
                    "frame {index} of {name} in {codec:?} came back {closeness:.1} dB close"
                );
            }
        }
    }
}

/// A frame of `pixel` as a capturer that copies the screen onto `card`
/// makes it: its picture on the card, red first.
#[cfg(target_os = "linux")]
fn on_card(
    card: &ffi::CardDevice,
    size: Size,
    index: u32,
    pixel: impl Fn(u32, u32, u32) -> [u8; 4],
) -> Frame {
    let rgbx: Vec<u8> = (0..size.height)
        .flat_map(|y| (0..size.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let [blue, green, red, _] = pixel(x, y, index);
            [red, green, blue, 0]
        })
        .collect();
    let picture = ffi::uploaded(card, size.width, size.height, &rgbx).unwrap();
    Frame::from_gpu(size, picture, pts_of(index)).unwrap()
}

#[test]
fn an_encoder_without_a_card_takes_no_picture_on_one() {
    let encoder = encoder(Codec::H264, 1_000_000);

    assert!(!Encoder::takes_gpu_pictures(&encoder));
}

/// A picture on a card the encoder was not given, which no card is asked
/// about: the encoder refuses it before it opens anything.
#[cfg(target_os = "linux")]
#[test]
fn a_picture_on_a_card_the_encoder_was_not_given_is_refused() {
    use std::sync::Arc;

    let elsewhere = cast_frame::GpuDevice::new(0x1000, Arc::new(()));
    let picture = GpuPicture::new(elsewhere, 0xA000, 5120, Box::new(()));
    let frame = Frame::from_gpu(SIZE, picture, Duration::ZERO).unwrap();
    let mut encoder = encoder(Codec::H264, 1_000_000);

    let refused = encoder.encode(&frame);

    assert!(
        matches!(refused, Err(CodecError::UnsupportedFrame(_))),
        "got {refused:?}"
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_on_the_card_comes_back_as_good_as_the_same_picture_in_memory() {
    use super::super::decoder::FfmpegDecoder;

    let card = ffi::CardDevice::open().unwrap();
    // Only the codecs this machine also decodes can be looked at.
    for mut decoder in FfmpegDecoder::every(None) {
        let codec = crate::Decoder::codec(&decoder);
        let mut encoder = NvencEncoder::of(codec, target(20_000_000), Some(card.clone())).unwrap();
        assert!(Encoder::takes_gpu_pictures(&encoder));

        let decoded: Vec<Frame> = (0..30)
            .map(|index| {
                encoder
                    .encode(&on_card(&card, SIZE, index, moving))
                    .unwrap()
            })
            .filter_map(|frame| crate::Decoder::decode(&mut decoder, frame).unwrap())
            .collect();

        // Colours that came out swapped would be far from the picture.
        for frame in &decoded[20..] {
            let shown_at = |index: &u32| pts_of(*index).as_micros() == frame.pts().as_micros();
            let index = (0..30).find(shown_at).unwrap();
            let closeness = closeness(frame, index, moving);
            assert!(
                closeness >= 45.0,
                "frame {index} on the card in {codec:?} came back {closeness:.1} dB close"
            );
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn frames_on_the_card_and_in_memory_take_turns_in_one_stream() {
    let card = ffi::CardDevice::open().unwrap();
    for codec in usable() {
        let mut encoder = NvencEncoder::of(codec, target(8_000_000), Some(card.clone())).unwrap();

        let made: Vec<EncodedFrame> = (0..6)
            .map(|index| {
                let frame = if index < 3 {
                    on_card(&card, SIZE, index, moving)
                } else {
                    frame(SIZE, index, moving)
                };
                encoder.encode(&frame).unwrap()
            })
            .collect();

        // A change of place opens the encoder anew, from a keyframe.
        assert_eq!(keyframes_among(&made), [0, 3], "{codec:?}");
        // A picture on the card is kept and encoded again, as a host does
        // with a screen that stands still.
        let kept = on_card(&card, SIZE, 9, still);
        let again: Vec<EncodedFrame> = (0..3).map(|_| encoder.encode(&kept).unwrap()).collect();
        assert_eq!(keyframes_among(&again), [0], "{codec:?}");
    }
}

/// Makes anew the streams that decoders are tested with where there is no
/// card. To be run when what the card is asked for changes, and only then:
///
/// ```text
/// CAST_REMAKE_TESTDATA=1 cargo test -p cast-codec --features ffmpeg -- --ignored the_streams
/// ```
///
/// Without that variable it does nothing, so that running every ignored
/// test does not replace what the decoders are held to with whatever the
/// encoder makes that day.
#[test]
#[ignore = "needs an NVIDIA card, and writes into the source tree"]
fn the_streams_that_decoders_are_tested_with_are_made() {
    if std::env::var_os("CAST_REMAKE_TESTDATA").is_none() {
        return;
    }
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/backend/ffmpeg/testdata");
    for codec in CODECS {
        let mut encoder = encoder(codec, 2_000_000);

        let frames: Vec<EncodedFrame> = (0..testdata::FRAMES)
            .map(|index| encoder.encode(&testdata::picture(index)).unwrap())
            .collect();

        assert!(frames[0].keyframe && !frames[1].keyframe && !frames[2].keyframe);
        let file = format!("{directory}/{}", testdata::file_of(codec));
        std::fs::write(file, testdata::kept(&frames)).unwrap();
    }
}

/// The frames of `frames` that start a stream, by their place.
fn keyframes_among(frames: &[EncodedFrame]) -> Vec<usize> {
    let starts = |(_, frame): &(usize, &EncodedFrame)| frame.keyframe || starts_a_stream(frame);
    frames
        .iter()
        .enumerate()
        .filter(starts)
        .map(|(index, _)| index)
        .collect()
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_new_rate_is_kept_to_from_the_next_frame_at_the_cost_of_a_keyframe() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 20_000_000);
        let before: Vec<EncodedFrame> = (0..60)
            .map(|index| encoder.encode(&frame(SIZE, index, noise)).unwrap())
            .collect();

        encoder.retarget(target(10_000_000));
        let after: Vec<EncodedFrame> = (60..180)
            .map(|index| encoder.encode(&frame(SIZE, index, noise)).unwrap())
            .collect();

        let (was, is) = (megabits(&before), megabits(&after[1..]));
        assert!(
            (14.0..22.0).contains(&was) && (5.0..11.0).contains(&is),
            "noise in {codec:?} took {was:.2} Mbit/s of 20 and then {is:.2} of 10"
        );
        // FFmpeg starts the card's rate control anew, from a keyframe.
        let keyframes = keyframes_among(&[before, after].concat());
        assert_eq!(keyframes, [0, 60], "{codec:?}");
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_source_that_gives_half_the_frames_gets_frames_twice_as_large() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        let before = stream(&mut encoder, 60, noise);

        encoder.retarget(Target {
            frame_rate: NonZeroU32::new(FRAME_RATE / 2).unwrap(),
            ..target(10_000_000)
        });
        let after: Vec<EncodedFrame> = (60..120)
            .map(|index| encoder.encode(&frame(SIZE, index, noise)).unwrap())
            .collect();

        let bytes = |frames: &[EncodedFrame]| {
            let total: usize = frames.iter().map(|frame| frame.data.len()).sum();
            f64::from(u32::try_from(total / frames.len()).unwrap())
        };
        let grown = bytes(&after[1..]) / bytes(&before[1..]);
        assert!(
            (1.6..2.4).contains(&grown),
            "a frame of noise in {codec:?} grew {grown:.2} times"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn the_rate_the_encoder_keeps_to_already_changes_nothing() {
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 3, moving);

        encoder.retarget(target(10_000_000));
        let after = encoder.encode(&frame(SIZE, 3, moving)).unwrap();

        assert_eq!(encoder.target(), Some(target(10_000_000)));
        assert!(!after.keyframe && depends_on_earlier_frames(&after));
    }
}

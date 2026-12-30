//! Most of these need an NVIDIA card, and are run by hand on a machine
//! that has one:
//! `cargo test -p cast-codec --all-features -- --ignored nvenc`.

#[cfg(all(target_os = "linux", feature = "nvdec"))]
mod motion;
#[cfg(all(target_os = "linux", feature = "nvdec"))]
mod quality;

use super::super::testdata;
use super::*;

const SIZE: Size = Size::new(1280, 720);
const FRAME_RATE: u32 = 60;

fn target(bitrate: u32) -> Target {
    Target {
        bitrate: NonZeroU32::new(bitrate).unwrap(),
        frame_rate: NonZeroU32::new(FRAME_RATE).unwrap(),
    }
}

/// The card of this machine, which these tests need: one context for all
/// of them, as a host has one.
fn device() -> Device {
    static DEVICE: std::sync::OnceLock<Device> = std::sync::OnceLock::new();
    DEVICE
        .get_or_init(|| Device::open().expect("needs an NVIDIA card"))
        .clone()
}

fn encoder(codec: Codec, bitrate: u32) -> NvencEncoder {
    NvencEncoder::of(codec, target(bitrate), device()).unwrap()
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
    Frame::from_packed(size, cast_frame::PixelFormat::Bgrx8, pixels, pts_of(index)).unwrap()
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

/// The same desktop, with a line of its text that changes every four
/// frames, as typing does.
fn typing(x: u32, y: u32, index: u32) -> [u8; 4] {
    let line = (200..212).contains(&y) && (100..700).contains(&x);
    if line && (x / 3 + index / 4).is_multiple_of(4) {
        [20, 20, 20, 0]
    } else {
        desktop(x, y, index)
    }
}

/// Frames `range` of a stream of `pixel`, encoded.
fn stream(
    encoder: &mut NvencEncoder,
    range: std::ops::Range<u32>,
    pixel: impl Fn(u32, u32, u32) -> [u8; 4] + Copy,
) -> Vec<EncodedFrame> {
    range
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
#[ignore = "needs an NVIDIA card"]
fn nvenc_encodes_the_video_codecs_and_not_raw_pixels() {
    let _alone = alone();
    let device = device();

    assert!(NvencEncoder::of(Codec::Raw, target(1_000_000), device.clone()).is_none());
    for codec in CODECS {
        try_out(&device, codec).unwrap();
        let encoder = NvencEncoder::of(codec, target(1_000_000), device.clone()).unwrap();
        assert_eq!(encoder.codec(), codec);
        assert!(Encoder::takes_gpu_pictures(&encoder));
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_stream_starts_with_a_frame_it_can_be_picked_up_at_and_goes_on_from_there() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);

        let frames = stream(&mut encoder, 0..8, moving);

        assert!(frames[0].keyframe && starts_a_stream(&frames[0]));
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame.codec, codec);
            assert_eq!(frame.pts, pts_of(u32::try_from(index).unwrap()));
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
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 0..3, moving);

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
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 20_000_000);

        let frames = stream(&mut encoder, 0..180, still);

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
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 20_000_000);

        let frames = stream(&mut encoder, 0..120, noise);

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
    let _alone = alone();
    let smaller = Size::new(640, 480);
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 0..2, moving);

        let resized = encoder.encode(&frame(smaller, 2, moving)).unwrap();
        let after = encoder.encode(&frame(smaller, 3, moving)).unwrap();

        assert!(resized.keyframe && starts_a_stream(&resized));
        assert!(!after.keyframe && depends_on_earlier_frames(&after));
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_size_the_card_cannot_encode_is_an_error_and_the_encoder_goes_on_after_it() {
    let _alone = alone();
    let mut encoder = encoder(Codec::H264, 10_000_000);
    // Smaller than H.264 goes on any card.
    let too_small = frame(Size::new(16, 16), 0, still);

    let error = encoder.encode(&too_small).unwrap_err();
    let after = encoder.encode(&frame(SIZE, 1, moving)).unwrap();

    let CodecError::Backend(cause) = &error else {
        panic!("the frame was refused with {error:?}");
    };
    assert_eq!(
        cause.to_string(),
        "no hardware encoder could be opened for frames of 16x16"
    );
    assert!(after.keyframe && starts_a_stream(&after));
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_still_picture_is_refined_until_it_is_fine() {
    /// More than the card took at this rate when it was measured: 20 for a
    /// screen four times as large.
    const PATIENCE: u32 = 60;
    let _alone = alone();
    for codec in CODECS {
        // Little to spend on each frame: the first one has to be coarse.
        let mut encoder = encoder(codec, 2_000_000);
        assert!(!encoder.can_refine(), "{codec:?} before the first frame");

        encoder.encode(&frame(SIZE, 0, desktop)).unwrap();
        assert!(
            encoder.can_refine(),
            "the first frame of {codec:?} was fine"
        );
        // Once as fine as it may be, a frame or two after it can be a
        // little coarser while the card's rate control catches up with
        // what the refinement spent; frames from `PATIENCE` on are not.
        let fine: Vec<bool> = (1..PATIENCE)
            .map(|index| {
                encoder.encode(&frame(SIZE, index, desktop)).unwrap();
                !encoder.can_refine()
            })
            .collect();
        let refined = fine.iter().position(|&fine| fine);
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

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_new_rate_is_kept_to_from_the_next_frame_without_a_keyframe() {
    let _alone = alone();
    for codec in CODECS {
        // Rates the card can keep to: at 10 Mbit/s noise of this size
        // takes more in H.264 than its coarsest quantizer lets it shed.
        let mut encoder = encoder(codec, 40_000_000);
        let before = stream(&mut encoder, 0..60, noise);

        encoder.retarget(target(20_000_000));
        let after = stream(&mut encoder, 60..180, noise);

        let (was, is) = (megabits(&before), megabits(&after[10..]));
        assert!(
            (28.0..42.0).contains(&was) && (12.0..21.0).contains(&is),
            "noise in {codec:?} took {was:.2} Mbit/s of 40 and then {is:.2} of 20"
        );
        // The card's own interface goes on with the stream as it was.
        let keyframes = keyframes_among(&[before.clone(), after.clone()].concat());
        assert_eq!(keyframes, [0], "{codec:?}");
        // And the frame of the change is no larger than one of those after
        // it may be.
        let largest_after = after[1..].iter().map(|frame| frame.data.len()).max();
        assert!(
            Some(after[0].data.len()) <= largest_after,
            "{codec:?}: the frame of the change took {} bytes",
            after[0].data.len()
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_source_that_gives_half_the_frames_gets_frames_twice_as_large() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        let before = stream(&mut encoder, 0..60, noise);

        encoder.retarget(Target {
            frame_rate: NonZeroU32::new(FRAME_RATE / 2).unwrap(),
            ..target(10_000_000)
        });
        let after = stream(&mut encoder, 60..120, noise);

        let bytes = |frames: &[EncodedFrame]| {
            let total: usize = frames.iter().map(|frame| frame.data.len()).sum();
            f64::from(u32::try_from(total / frames.len()).unwrap())
        };
        let grown = bytes(&after[10..]) / bytes(&before[10..]);
        assert!(
            (1.6..2.4).contains(&grown),
            "a frame of noise in {codec:?} grew {grown:.2} times"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn the_rate_the_encoder_keeps_to_already_changes_nothing() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 10_000_000);
        stream(&mut encoder, 0..3, moving);

        encoder.retarget(target(10_000_000));
        let after = encoder.encode(&frame(SIZE, 3, moving)).unwrap();

        assert_eq!(encoder.target(), Some(target(10_000_000)));
        assert!(!after.keyframe && depends_on_earlier_frames(&after));
    }
}

/// Frame `index` of the host's test pattern at 1080p, as `cast-capture`'s
/// synthetic source makes it: blue the column, green the row and red the
/// frame, each a step further with every frame.
fn test_pattern(index: u32) -> Frame {
    let size = Size::new(1920, 1080);
    let phase = index.to_le_bytes()[0];
    let shade = |position: u32| position.to_le_bytes()[0].wrapping_add(phase);
    let row: Vec<u8> = (0..size.width)
        .flat_map(|x| [shade(x), 0, phase, u8::MAX])
        .collect();
    // Rows differ only in their green, so there are 256 of them; copied
    // whole, a frame is made fast enough without optimizations.
    let rows: Vec<Vec<u8>> = (0..=u8::MAX)
        .map(|green| {
            let mut row = row.clone();
            for pixel in row.as_chunks_mut::<4>().0 {
                pixel[1] = green;
            }
            row
        })
        .collect();
    let mut pixels = Vec::with_capacity(row.len() * 1080);
    for y in 0..size.height {
        pixels.extend_from_slice(&rows[usize::from(shade(y))]);
    }
    Frame::from_packed(size, cast_frame::PixelFormat::Bgrx8, pixels, pts_of(index)).unwrap()
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_cut_in_the_rate_is_kept_to_from_the_first_second_after_it() {
    let _alone = alone();
    for codec in CODECS {
        // The rate a stream starts at is the most it may take; it is cut
        // from there.
        for opened in [8_000_000, 20_000_000] {
            let mut encoder = encoder(codec, opened);
            let mut next = 0;
            let mut seconds_of = |encoder: &mut NvencEncoder, frames: u32| {
                let made: Vec<EncodedFrame> = (next..next + frames)
                    .map(|index| encoder.encode(&test_pattern(index)).unwrap())
                    .collect();
                next += frames;
                made
            };
            let mut made = seconds_of(&mut encoder, 30);
            for (from, to) in [(8_000_000, 2_000_000), (2_500_000, 1_000_000)] {
                encoder.retarget(target(from));
                made.extend(seconds_of(&mut encoder, FRAME_RATE));
                encoder.retarget(target(to));
                let after = seconds_of(&mut encoder, 2 * FRAME_RATE);

                let asked = f64::from(to) / 1e6;
                for (second, frames) in after
                    .chunks(usize::try_from(FRAME_RATE).unwrap())
                    .enumerate()
                {
                    let spent = megabits(frames);
                    assert!(
                        (0.75 * asked..1.25 * asked).contains(&spent),
                        "{codec:?} opened at {opened}, cut from {from} to {to}: \
                         {spent:.2} Mbit/s in second {second} after the cut"
                    );
                }
                made.extend(after);
            }
            assert_eq!(keyframes_among(&made), [0], "{codec:?} opened at {opened}");
        }
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_lost_frame_and_those_after_it_are_left_out_of_what_the_next_one_refers_to() {
    let _alone = alone();
    let total =
        |frames: &[EncodedFrame]| frames.iter().map(|frame| frame.data.len()).sum::<usize>();
    for codec in CODECS {
        let mut encoder = encoder(codec, 4_000_000);
        stream(&mut encoder, 0..30, typing);
        // The same stream, recovering with a keyframe instead.
        let mut asked = self::encoder(codec, 4_000_000);
        stream(&mut asked, 0..30, typing);
        asked.request_keyframe();
        let with_a_keyframe = stream(&mut asked, 30..40, typing);
        drop(asked);

        // Frame 20 was lost, and the host hears of it after frame 29.
        assert!(encoder.forget(pts_of(20)), "{codec:?}");
        let after = stream(&mut encoder, 30..40, typing);

        // No keyframe: the next frame refers to one before frame 20, which
        // the client has, and the stream costs less than it would have
        // with a keyframe.
        assert_eq!(keyframes_among(&with_a_keyframe), [0]);
        assert_eq!(keyframes_among(&after), Vec::<usize>::new(), "{codec:?}");
        let (recovering, keyframe) = (total(&after), total(&with_a_keyframe));
        assert!(
            recovering < keyframe,
            "{codec:?}: ten frames from the one after the loss took {recovering} bytes, {} the first; \
             with a keyframe {keyframe}, {} the first",
            after[0].data.len(),
            with_a_keyframe[0].data.len()
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn the_card_is_let_make_pictures_finer_again_half_a_second_after_a_loss() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 4_000_000);
        let floor = |encoder: &NvencEncoder| encoder.session.as_ref().unwrap().floor;
        stream(&mut encoder, 0..10, typing);
        assert_eq!(floor(&encoder), floor::FLOOR);

        assert!(encoder.forget(pts_of(8)), "{codec:?}");
        let mut after = stream(&mut encoder, 10..40, typing);
        assert_eq!(floor(&encoder), FINE, "{codec:?}");

        after.extend(stream(&mut encoder, 40..45, typing));
        assert_eq!(floor(&encoder), floor::FLOOR, "{codec:?}");
        // In the session that runs.
        assert_eq!(keyframes_among(&after), Vec::<usize>::new(), "{codec:?}");
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_frame_is_left_out_only_while_one_before_it_is_still_referred_to() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 4_000_000);
        stream(&mut encoder, 0..40, typing);
        let references = encoder.session.as_ref().unwrap().references;

        // Known, but the oldest of those it refers to: nothing before it.
        let oldest = 40 - references;
        assert!(!encoder.forget(pts_of(oldest)), "{codec:?}");
        // Older than any it refers to, or never made.
        assert!(!encoder.forget(pts_of(3)), "{codec:?}");
        assert!(!encoder.forget(Duration::from_secs(3600)), "{codec:?}");
        // The one after the oldest has one before it.
        assert!(encoder.forget(pts_of(oldest + 1)), "{codec:?}");
        // And frames left out are no longer among those it can leave out.
        assert!(!encoder.forget(pts_of(oldest + 2)), "{codec:?}");
    }
}

#[test]
#[ignore = "needs an NVIDIA card"]
fn a_keyframe_starts_what_can_be_left_out_anew() {
    let _alone = alone();
    for codec in CODECS {
        let mut encoder = encoder(codec, 4_000_000);
        stream(&mut encoder, 0..10, typing);

        encoder.request_keyframe();
        stream(&mut encoder, 10..12, typing);

        // A client that lost the keyframe has nothing before it to go on
        // from: that takes another keyframe.
        assert!(!encoder.forget(pts_of(10)), "{codec:?}");
        assert!(!encoder.forget(pts_of(9)), "{codec:?}");
        assert!(encoder.forget(pts_of(11)), "{codec:?}");
    }
}

/// The brightness a video stream holds for a pixel of a screen: BT.601 in
/// limited range.
#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
fn luma_of([blue, green, red, _]: [u8; 4]) -> u8 {
    let weighted = 66 * u32::from(red) + 129 * u32::from(green) + 25 * u32::from(blue);
    u8::try_from(((weighted + 128) >> 8) + 16).unwrap()
}

/// How close the brightness of `decoded` is to that of picture `index` of
/// `pixel`, in decibels: the more, the closer. Above 40 the eye does not
/// tell them apart.
#[cfg(feature = "ffmpeg")]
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

/// The decoders of this machine of the codecs the card encodes: FFmpeg's,
/// and those of the card itself.
#[cfg(feature = "ffmpeg")]
fn decoders() -> Vec<Box<dyn crate::Decoder>> {
    let found = CODECS.into_iter().filter_map(|codec| {
        let decoder = super::super::ffmpeg::FfmpegDecoder::of(codec, None).ok()?;
        Some(Box::new(decoder) as Box<dyn crate::Decoder>)
    });
    #[cfg(all(target_os = "linux", feature = "nvdec"))]
    let found = {
        let card = super::super::nvdec::Card::open(None).expect("needs an NVIDIA card");
        let on_the_card = CODECS.into_iter().filter_map(move |codec| {
            let decoder = card.decoder(codec).ok()?;
            Some(Box::new(decoder) as Box<dyn crate::Decoder>)
        });
        found.chain(on_the_card)
    };
    found.collect()
}

/// The place in its stream of the frame `decoded` is a picture of.
#[cfg(feature = "ffmpeg")]
fn index_of(decoded: &Frame) -> u32 {
    // A decoder keeps the time of a picture to the microsecond.
    let shown_at = |index: &u32| pts_of(*index).as_micros() == decoded.pts().as_micros();
    (0..1000).find(shown_at).unwrap()
}

#[cfg(feature = "ffmpeg")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn what_the_card_encodes_comes_back_as_good_as_the_same_picture() {
    type Picture = fn(u32, u32, u32) -> [u8; 4];
    let _alone = alone();
    let pictures: [(&str, Picture); 2] = [("a desktop", desktop), ("stripes that move", moving)];
    // Only the codecs this machine also decodes can be looked at.
    for mut decoder in decoders() {
        let codec = decoder.codec();
        for (name, pixel) in pictures {
            let mut encoder = encoder(codec, 20_000_000);

            let decoded: Vec<Frame> = stream(&mut encoder, 0..30, pixel)
                .into_iter()
                .filter_map(|frame| decoder.decode(frame).unwrap())
                .collect();

            // The last ones: by then the encoder has caught up with the
            // picture, which its first frames may not run ahead to.
            for frame in &decoded[20..] {
                let index = index_of(frame);
                let closeness = closeness(frame, index, pixel);
                assert!(
                    closeness >= 45.0,
                    "frame {index} of {name} in {codec:?} came back {closeness:.1} dB close"
                );
            }
        }
    }
}

/// 1440p with 16 pictures kept is of level 6, which `OpenH264` refuses
/// before it looks at a picture (ADR 0066).
#[cfg(feature = "ffmpeg")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_stream_of_a_large_picture_is_decoded_by_whatever_decodes_its_codec() {
    let _alone = alone();
    for size in [Size::new(2560, 1440), Size::new(3840, 2160)] {
        for mut decoder in decoders() {
            let codec = decoder.codec();
            let mut encoder = encoder(codec, 20_000_000);

            let decoded = (0..3)
                .map(|index| encoder.encode(&frame(size, index, moving)).unwrap())
                .filter_map(|frame| decoder.decode(frame).unwrap())
                .count();

            // One is still held by a decoder that is a frame late.
            assert!(decoded >= 2, "{decoded} pictures of {size:?} in {codec:?}");
        }
    }
}

/// The pictures a decoder makes of `frames`, as the brightness of each.
#[cfg(feature = "ffmpeg")]
fn pictures_of(
    decoder: &mut dyn crate::Decoder,
    frames: impl IntoIterator<Item = EncodedFrame>,
) -> Vec<(u32, Vec<u8>)> {
    frames
        .into_iter()
        .filter_map(|frame| decoder.decode(frame).unwrap())
        .map(|picture| {
            let FrameBuffer::Yuv420(planes) = picture.buffer() else {
                panic!("a video codec decoded to something other than planes");
            };
            (index_of(&picture), planes.luma().to_vec())
        })
        .collect()
}

#[cfg(feature = "ffmpeg")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_decoder_that_never_got_the_lost_frames_decodes_those_after_them_whole() {
    let _alone = alone();
    // Among them, on Fedora, OpenH264, which gives up on a stream of H.264
    // whose frames leave a gap its parameters do not allow.
    for (mut whole, mut lossy) in decoders().into_iter().zip(decoders()) {
        let codec = whole.codec();
        let mut encoder = encoder(codec, 4_000_000);
        let before = stream(&mut encoder, 0..30, typing);
        // Frames 20 to 29 never reach the client.
        assert!(encoder.forget(pts_of(20)));
        let after = stream(&mut encoder, 30..45, typing);

        let all = pictures_of(whole.as_mut(), [before.clone(), after.clone()].concat());
        let without = pictures_of(
            lossy.as_mut(),
            before[..20].iter().cloned().chain(after.iter().cloned()),
        );

        // Every picture after the loss is the one a decoder that had every
        // frame makes: none is damaged, and none is missing.
        let shown: Vec<u32> = without.iter().map(|(index, _)| *index).collect();
        let expected: Vec<u32> = (0..20).chain(30..45).collect();
        // A decoder that is a frame late has the last one still.
        assert!(
            shown == expected || shown == expected[..expected.len() - 1],
            "{codec:?} showed {shown:?}"
        );
        for (index, luma) in &without {
            let (_, of_all) = all.iter().find(|(shown, _)| shown == index).unwrap();
            assert!(luma == of_all, "picture {index} of {codec:?} differs");
        }
    }
}

/// A frame of `pixel` as a capturer that copies the screen onto `device`
/// makes it: its picture on the card, red first.
#[cfg(target_os = "linux")]
fn on_card(
    device: &Device,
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
    let width = usize::try_from(size.width).unwrap();
    let height = usize::try_from(size.height).unwrap();
    let picture = cuda::uploaded(device, width, height, &rgbx);
    Frame::from_gpu(size, picture, pts_of(index)).unwrap()
}

/// A picture that has no edges, whatever size it is shown at: a share of the
/// width in blue, and one of the height in green.
fn gradient(size: Size) -> impl Fn(u32, u32, u32) -> [u8; 4] + Copy {
    move |x, y, _| {
        let shade = |at, side| u8::try_from(at * 255 / side).unwrap();
        [shade(x, size.width), shade(y, size.height), 90, 0]
    }
}

#[cfg(all(target_os = "linux", feature = "ffmpeg"))]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_screen_wider_than_the_card_encodes_is_shown_whole_in_a_smaller_picture() {
    let _alone = alone();
    let device = device();
    let (screen, fitted) = (Size::new(5_120, 1_440), Size::new(4_096, 1_152));
    let mut decoders = decoders();
    let decoder = decoders.iter_mut().find(|it| it.codec() == Codec::H264);
    let decoder = decoder.expect("needs a decoder of H.264");
    let mut encoder = NvencEncoder::of(Codec::H264, target(20_000_000), device.clone()).unwrap();

    let made: Vec<EncodedFrame> = (0..12)
        .map(|index| {
            let frame = if index < 6 {
                frame(screen, index, gradient(screen))
            } else {
                on_card(&device, screen, index, gradient(screen))
            };
            encoder.encode(&frame).unwrap()
        })
        .collect();

    // One stream: by the time it is encoded the picture is in memory.
    assert_eq!(keyframes_among(&made), [0]);
    let shown = made
        .into_iter()
        .filter_map(|frame| decoder.decode(frame).unwrap());
    let mut count = 0;
    for frame in shown {
        assert_eq!(frame.size(), fitted);
        let closeness = closeness(&frame, index_of(&frame), gradient(fitted));
        assert!(closeness >= 40.0, "it came back {closeness:.1} dB close");
        count += 1;
    }
    assert!(count >= 10, "{count} were shown");
    // The same encoder takes a screen that fits as it is.
    let small = encoder.encode(&frame(SIZE, 12, moving)).unwrap();
    assert!(small.keyframe);
}

/// How long a wide screen takes to be made smaller, which says something in a
/// build for release alone.
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_screen_is_made_smaller_well_within_a_frame() {
    let _alone = alone();
    let mut encoder = encoder(Codec::H264, 20_000_000);
    let screen = Size::new(5_120, 1_440);
    let frame = frame(screen, 0, gradient(screen));
    encoder.encode(&frame).unwrap();

    let mut taken: Vec<Duration> = (0..60)
        .map(|_| {
            let began = std::time::Instant::now();
            encoder.shrunk(&frame).unwrap().unwrap();
            began.elapsed()
        })
        .collect();

    taken.sort();
    let (median, longest) = (taken[30], taken[59]);
    if !cfg!(debug_assertions) {
        assert!(
            median < Duration::from_millis(16),
            "{median:?} in the median, {longest:?} at the most"
        );
    }
}

/// A picture on a card the encoder was not given: the encoder refuses it
/// before it opens anything.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_on_a_card_the_encoder_was_not_given_is_refused() {
    use std::sync::Arc;

    use cast_frame::{GpuDevice, GpuLayout, GpuPicture};

    let _alone = alone();

    let elsewhere = GpuDevice::new(0x1000, Arc::new(()));
    let picture = GpuPicture::new(elsewhere, GpuLayout::Rgbx, 0xA000, 5120, Box::new(()));
    let frame = Frame::from_gpu(SIZE, picture, Duration::ZERO).unwrap();
    let mut encoder = encoder(Codec::H264, 1_000_000);

    let refused = encoder.encode(&frame);

    assert!(
        matches!(refused, Err(CodecError::UnsupportedFrame(_))),
        "got {refused:?}"
    );
}

#[cfg(all(target_os = "linux", feature = "ffmpeg"))]
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_on_the_card_comes_back_as_good_as_the_same_picture_in_memory() {
    let _alone = alone();
    let device = device();
    // Only the codecs this machine also decodes can be looked at.
    for mut decoder in decoders() {
        let codec = decoder.codec();
        let mut encoder = NvencEncoder::of(codec, target(20_000_000), device.clone()).unwrap();

        let decoded: Vec<Frame> = (0..30)
            .map(|index| {
                encoder
                    .encode(&on_card(&device, SIZE, index, moving))
                    .unwrap()
            })
            .filter_map(|frame| decoder.decode(frame).unwrap())
            .collect();

        // Colours that came out swapped would be far from the picture.
        for frame in &decoded[20..] {
            let index = index_of(frame);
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
    let _alone = alone();
    let device = device();
    for codec in CODECS {
        let mut encoder = NvencEncoder::of(codec, target(8_000_000), device.clone()).unwrap();

        let made: Vec<EncodedFrame> = (0..6)
            .map(|index| {
                let frame = if index < 3 {
                    on_card(&device, SIZE, index, moving)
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
        let kept = on_card(&device, SIZE, 9, still);
        let again: Vec<EncodedFrame> = (0..3).map(|_| encoder.encode(&kept).unwrap()).collect();
        assert_eq!(keyframes_among(&again), [0], "{codec:?}");
    }
}

/// Makes anew the streams that decoders are tested with where there is no
/// card. To be run when what the card is asked for changes, and only then:
///
/// ```text
/// CAST_REMAKE_TESTDATA=1 cargo test -p cast-codec --all-features -- --ignored the_streams
/// ```
///
/// Without that variable it does nothing, so that running every ignored
/// test does not replace what the decoders are held to with whatever the
/// encoder makes that day.
#[test]
#[ignore = "needs an NVIDIA card, and writes into the source tree"]
fn the_streams_that_decoders_are_tested_with_are_made() {
    let _alone = alone();
    if std::env::var_os("CAST_REMAKE_TESTDATA").is_none() {
        return;
    }
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/backend/testdata");
    for codec in CODECS {
        let mut encoder = encoder(codec, 2_000_000);

        let frames: Vec<EncodedFrame> = (0..testdata::FRAMES)
            .map(|index| encoder.encode(&testdata::picture(index)).unwrap())
            .collect();

        assert!(frames[0].keyframe && !frames[1].keyframe && !frames[2].keyframe);
        let file = format!("{directory}/{}", testdata::file_of(codec));
        std::fs::write(file, testdata::kept(&frames)).unwrap();
        // What a program tries its decoders with is the first of them.
        let keyframe = testdata::file_of(codec).replace("quarters", "keyframe");
        std::fs::write(format!("{directory}/../trial/{keyframe}"), &*frames[0].data).unwrap();
    }
}

//! Windows' own encoder, which works in software, is driven through the
//! same code as a card's, where Windows has it: all but how a card's
//! encoder says whose turn it is, and pictures on the card.
//!
//! The rest needs a graphics card with an encoder, and is run by hand on a
//! machine that has one:
//! `cargo test -p cast-codec --all-features -- --ignored mediafoundation`,
//! or the program that builds, with `--ignored mediafoundation`.

#[cfg(feature = "ffmpeg")]
mod quality;

use std::num::NonZeroU32;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::{Codec, EncodedFrame, Frame, PixelFormat, Size};
use windows::Win32::Media::MediaFoundation::{MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT};

use super::library::Library;
use super::rate::Rate;
use super::references::Order;
use super::session::{Session, Transform};
use super::settings::Settings;
use super::stream::Finished;
use super::transform::{Mft, MftError, Setup, format_of};
use super::turns::Event;
use super::{Device, MediaFoundationEncoder};
use crate::{Encoder, Target};

const SIZE: Size = Size::new(1280, 720);
const FRAME_RATE: u32 = 60;

/// Set where Windows is known to have Media Foundation and its encoder, as
/// on CI: a test that found neither there would otherwise pass unseen.
const REQUIRED: &str = "CAST_REQUIRES_MEDIA_FOUNDATION";

fn target(bitrate: u32) -> Target {
    Target {
        bitrate: NonZeroU32::new(bitrate).unwrap(),
        frame_rate: NonZeroU32::new(FRAME_RATE).unwrap(),
    }
}

/// The time of frame `index` of a stream.
fn pts_of(index: u32) -> Duration {
    Duration::from_secs(1) * index / FRAME_RATE
}

/// A pixel of a picture: what is in its column and its row of a frame.
type Picture = fn(u32, u32, u32) -> [u8; 4];

/// Frame `index` of a stream of `picture`.
fn frame(size: Size, index: u32, picture: Picture) -> Frame {
    let pixels = (0..size.height)
        .flat_map(|y| (0..size.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| picture(x, y, index))
        .collect();
    Frame::from_packed(size, PixelFormat::Bgrx8, pixels, pts_of(index)).unwrap()
}

/// Stripes that move a little with every frame, as a window that is
/// dragged does.
fn moving(x: u32, y: u32, index: u32) -> [u8; 4] {
    let shade = |value: u32| value.to_le_bytes()[0];
    [
        shade(x + 4 * index),
        shade(y + 2 * index),
        shade(x / 8 + y / 8),
        0,
    ]
}

/// A desktop: a flat background, a grid of thin lines and a block of
/// strokes as thin as text, one line of which changes every four frames, as
/// typing does.
fn typing(x: u32, y: u32, index: u32) -> [u8; 4] {
    let in_text = (100..700).contains(&x) && (100..500).contains(&y);
    let is_typed = in_text && (200..212).contains(&y);
    if x.is_multiple_of(64) || y.is_multiple_of(64) {
        [200, 200, 200, 0]
    } else if is_typed && (x / 3 + index / 4).is_multiple_of(4)
        || in_text && (x / 2 + y / 3).is_multiple_of(5) && y % 12 < 8
    {
        [20, 20, 20, 0]
    } else {
        [60, 90, 120, 0]
    }
}

/// The same desktop when nobody types.
fn desktop(x: u32, y: u32, _index: u32) -> [u8; 4] {
    typing(x, y, 0)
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
    state.to_le_bytes()
}

/// The kinds of the units a frame of `codec` is made of.
fn kinds(codec: Codec, data: &[u8]) -> Vec<u8> {
    data.windows(4)
        .filter(|window| window[..3] == [0, 0, 1])
        .map(|window| match codec {
            Codec::Hevc => window[3] >> 1 & 0x3F,
            _ => window[3] & 0x1F,
        })
        .collect()
}

/// Whether a stream of `codec` can be picked up at a frame, by what is in it:
/// every parameter set, and slices that refer to nothing.
fn starts_a_stream(codec: Codec, data: &[u8]) -> bool {
    let kinds = kinds(codec, data);
    let (sets, begins) = match codec {
        Codec::Hevc => (&[32, 33, 34][..], 16..=21),
        _ => (&[7, 8][..], 5..=5),
    };
    sets.iter().all(|set| kinds.contains(set)) && kinds.iter().any(|kind| begins.contains(kind))
}

/// How close the brightness of `decoded` is to that of picture `index` of
/// `picture`, in decibels: the more, the closer. Above 40 the eye does not
/// tell them apart.
#[cfg(feature = "ffmpeg")]
fn closeness(decoded: &Frame, picture: Picture) -> f64 {
    use cast_frame::FrameBuffer;

    let FrameBuffer::Yuv420(planes) = decoded.buffer() else {
        panic!("a video codec decoded to something other than planes");
    };
    // A decoder keeps the time of a picture to the microsecond.
    let index = (0..1000)
        .find(|&index| pts_of(index).as_micros() == decoded.pts().as_micros())
        .unwrap();
    let given = frame(decoded.size(), index, picture);
    let FrameBuffer::Cpu(pixels) = given.buffer() else {
        unreachable!("made of packed pixels");
    };
    let mut expected = vec![0; Frame::yuv420_len(decoded.size()).unwrap()];
    super::nv12::convert(pixels, decoded.size(), &mut expected);
    let squared: u64 = planes
        .luma()
        .iter()
        .zip(&expected)
        .map(|(is, was)| u64::from(is.abs_diff(*was)).pow(2))
        .sum();
    let samples = u64::try_from(planes.luma().len()).unwrap();
    let hundredths = u32::try_from(squared * 100 / samples).unwrap();
    10.0 * (255.0_f64.powi(2) * 100.0 / f64::from(hundredths.max(1))).log10()
}

/// This machine's decoder of `codec`, whose pictures come in memory.
#[cfg(feature = "ffmpeg")]
fn decoder(codec: Codec) -> Box<dyn crate::Decoder> {
    super::super::decoders(None)
        .into_iter()
        .find(|decoder| decoder.codec() == codec)
        .unwrap()
}

/// The pictures that this machine's decoder makes of `frames`, all of one
/// codec.
#[cfg(feature = "ffmpeg")]
fn decoded(frames: Vec<EncodedFrame>) -> Vec<Frame> {
    let mut decoder = decoder(frames[0].codec);
    frames
        .into_iter()
        .filter_map(|frame| decoder.decode(frame).unwrap())
        .collect()
}

/// Windows' own encoder, which does its work when it is called, made to say
/// whose turn it is as one that works on its own does.
struct OnCall {
    encoder: Mft,
    says: Sender<Event>,
}

impl Transform for OnCall {
    type Error = MftError;

    fn request_keyframe(&mut self) -> Result<(), MftError> {
        self.encoder.request_keyframe()
    }

    fn order(&mut self, order: Order) -> Result<(), MftError> {
        self.encoder.order(order)
    }

    fn set_bitrate(&mut self, bitrate: u32) -> Result<(), MftError> {
        self.encoder.set_bitrate(bitrate)
    }

    fn give(&mut self, frame: &Frame, number: u64) -> Result<(), MftError> {
        self.encoder.give(frame, number)?;
        self.says.send(Event::HasFrame).unwrap();
        Ok(())
    }

    fn take(&mut self) -> Result<Option<(Vec<u8>, u64)>, MftError> {
        let taken = self.encoder.take()?;
        let next = if taken.is_some() {
            Event::WantsPicture
        } else {
            Event::HasFrame
        };
        self.says.send(next).unwrap();
        Ok(taken)
    }
}

/// A stream at `bitrate` on Windows' own encoder. None where this Windows
/// lacks it, and nobody said that it has it.
fn in_software(size: Size, bitrate: u32) -> Option<Session<OnCall>> {
    let is_required = std::env::var_os(REQUIRED).is_some();
    let library = match Library::get() {
        Ok(library) => library,
        Err(failure) if is_required => panic!("{failure}"),
        Err(_) => return None,
    };
    let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    let encoders = library.encoders(format_of(Codec::H264), flags, None);
    let activation = encoders.unwrap().into_iter().next();
    assert!(
        activation.is_some() || !is_required,
        "Media Foundation is here, without an encoder of H.264"
    );
    let setup = Setup {
        codec: Codec::H264,
        size,
        frame_rate: target(bitrate).frame_rate,
        rate: Rate::of(target(bitrate), target(bitrate).frame_rate),
        settings: Settings::of(Codec::H264),
        long_term: false,
    };
    let encoder = Mft::open(library, activation?, None, &setup).unwrap();
    let header = encoder.header();
    encoder.start().unwrap();
    let (says, events) = mpsc::channel();
    says.send(Event::WantsPicture).unwrap();
    let encoder = OnCall { encoder, says };
    Some(Session::new(Codec::H264, encoder, events, &header, false).unwrap())
}

#[test]
fn windows_own_encoder_makes_a_frame_of_every_picture_and_a_keyframe_when_asked() {
    let size = Size::new(640, 360);
    let Some(mut session) = in_software(size, 8_000_000) else {
        return;
    };

    let made: Vec<Finished> = (0..30)
        .map(|index| {
            session
                .encode(&frame(size, index, moving), index == 20)
                .unwrap_or_else(|failure| panic!("picture {index}: {failure:?}"))
        })
        .collect();

    for (index, frame) in made.iter().enumerate() {
        let is_asked_for = index == 0 || index == 20;
        assert_eq!(frame.keyframe, is_asked_for, "frame {index}");
        assert_eq!(
            starts_a_stream(Codec::H264, &frame.data),
            is_asked_for,
            "frame {index}"
        );
        assert!(
            frame.quantizer.is_some(),
            "how fine frame {index} is was not read, of units {:?}",
            kinds(Codec::H264, &frame.data)
        );
    }
    #[cfg(feature = "ffmpeg")]
    {
        let frames = (0..).zip(made).map(|(index, made)| EncodedFrame {
            codec: Codec::H264,
            keyframe: made.keyframe,
            pts: pts_of(index),
            data: made.data.into(),
        });
        let pictures = decoded(frames.collect());
        // All of them: the stream says that nothing is held back.
        assert_eq!(pictures.len(), 30);
        for (index, picture) in pictures.iter().enumerate().skip(10) {
            let closeness = closeness(picture, moving);
            assert!(
                closeness >= 30.0,
                "picture {index} came back {closeness:.1} dB close"
            );
        }
    }
}

#[test]
fn windows_own_encoder_goes_on_without_a_keyframe_at_a_new_rate() {
    let size = Size::new(640, 360);
    let Some(mut session) = in_software(size, 8_000_000) else {
        return;
    };
    let mut bytes = |rate: Option<u32>, indices: std::ops::Range<u32>| {
        if let Some(rate) = rate {
            session.set_bitrate(rate).unwrap();
        }
        let first = indices.start;
        let made: Vec<Finished> = indices
            .map(|index| session.encode(&frame(size, index, noise), false).unwrap())
            .collect();
        let keyframes = made.iter().filter(|frame| frame.keyframe).count();
        assert_eq!(keyframes, usize::from(first == 0), "from frame {first}");
        made.iter().map(|frame| frame.data.len()).sum::<usize>()
    };

    let before = bytes(None, 0..60);
    bytes(Some(3_000_000), 60..70);
    let after = bytes(None, 70..130);

    assert!(
        after * 3 < before * 2,
        "a second took {before} bytes at 8 Mbit/s and {after} at 3"
    );
}

/// A picture that no encoder takes, whatever its level, is made smaller. What
/// it becomes has the shape it had, with the same on its left and its right.
#[test]
fn windows_own_encoder_is_given_a_picture_that_is_too_large_as_large_as_it_takes() {
    let size = Size::new(17_920, 640);
    let Some(mut session) = in_software(size, 8_000_000) else {
        return;
    };

    let made = session.encode(&frame(size, 0, halves), false).unwrap();

    assert!(made.keyframe);
    #[cfg(feature = "ffmpeg")]
    assert_halves_of(
        size,
        EncodedFrame {
            codec: Codec::H264,
            keyframe: true,
            pts: pts_of(0),
            data: made.data.into(),
        },
    );
}

/// Blue on the left of a picture 16,384 or 17,920 wide, and white on the right.
fn halves(x: u32, _y: u32, _index: u32) -> [u8; 4] {
    if x < 8_192 {
        [255, 0, 0, 0]
    } else {
        [255, 255, 255, 0]
    }
}

/// Fails unless `made`, the first frame of a stream, is a picture of `halves`
/// of the shape of `size`, and no larger.
#[cfg(feature = "ffmpeg")]
fn assert_halves_of(size: Size, made: EncodedFrame) {
    use cast_frame::FrameBuffer;

    use super::super::fitting::fitting;

    let picture = decoded(vec![made]).remove(0);
    let is = picture.size();

    assert!(is.width <= size.width, "{is:?}");
    assert_eq!(is, fitting(size, is), "the shape of {size:?} is lost");
    let FrameBuffer::Yuv420(planes) = picture.buffer() else {
        panic!("a video codec decoded to something other than planes");
    };
    let (width, height) = (is.width as usize, is.height as usize);
    let row = &planes.luma()[height / 2 * width..][..width];
    let (left, right) = (row[width / 8], row[width * 7 / 8]);
    // Blue and white, as `testdata` has them.
    assert!(
        left.abs_diff(41) <= 4 && right.abs_diff(235) <= 4,
        "{left} on the left and {right} on the right"
    );
}

/// The card of this machine, which the tests below need: one for all of
/// them, as a host has one.
fn device() -> Device {
    static DEVICE: OnceLock<Device> = OnceLock::new();
    DEVICE
        .get_or_init(|| match Device::open() {
            Ok(device) => device,
            Err(failure) => panic!("needs a card that Media Foundation encodes on: {failure:?}"),
        })
        .clone()
}

/// The codecs that the card encodes, of which one at the least is tested.
fn codecs() -> Vec<Codec> {
    let known = [Codec::Hevc, Codec::H264].into_iter();
    known
        .filter(|codec| device().name(*codec).is_some())
        .collect()
}

/// An encoder of `codec` on the card, which keeps no long-term references.
fn on_the_card(codec: Codec, bitrate: u32) -> MediaFoundationEncoder {
    MediaFoundationEncoder::new(device(), codec, target(bitrate), false)
}

/// Frames `range` of a stream of `picture`, encoded.
fn stream(
    encoder: &mut MediaFoundationEncoder,
    range: std::ops::Range<u32>,
    picture: Picture,
) -> Vec<EncodedFrame> {
    range
        .map(|index| {
            encoder
                .encode(&frame(SIZE, index, picture))
                .unwrap_or_else(|failure| panic!("frame {index}: {failure:?}"))
        })
        .collect()
}

fn megabits(frames: &[EncodedFrame]) -> f64 {
    let bytes: usize = frames.iter().map(|frame| frame.data.len()).sum();
    let seconds = f64::from(u32::try_from(frames.len()).unwrap()) / f64::from(FRAME_RATE);
    f64::from(u32::try_from(bytes).unwrap()) * 8.0 / seconds / 1e6
}

/// The places among `frames` of those a stream can be picked up at.
fn keyframes_among(frames: &[EncodedFrame]) -> Vec<usize> {
    let starts = |(_, frame): &(usize, &EncodedFrame)| {
        frame.keyframe || starts_a_stream(frame.codec, &frame.data)
    };
    let found = frames.iter().enumerate().filter(starts);
    found.map(|(index, _)| index).collect()
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_card_does_everything_it_is_asked_for() {
    let refused = codecs().into_iter().map(|codec| {
        let setup = Setup {
            codec,
            size: SIZE,
            frame_rate: target(1).frame_rate,
            rate: Rate::of(target(10_000_000), target(1).frame_rate),
            settings: Settings::of(codec),
            // Windows describes them for no other.
            long_term: codec == Codec::H264,
        };
        (codec, device().refused_of(&setup).unwrap())
    });

    // Not a fault of this program where it fails: it says what this card
    // cannot do, which ADR 0058 leaves open for the cards nobody tried.
    let refused: Vec<_> = refused.collect();
    assert!(
        refused.iter().all(|(_, refused)| refused.is_empty()),
        "{refused:?}"
    );
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_card_makes_a_frame_of_every_picture_and_a_keyframe_only_when_asked() {
    for codec in codecs() {
        let mut encoder = on_the_card(codec, 10_000_000);

        let mut made = stream(&mut encoder, 0..60, moving);
        encoder.request_keyframe();
        made.extend(stream(&mut encoder, 60..120, moving));

        assert_eq!(keyframes_among(&made), [0, 60], "{codec:?}");
        for (index, frame) in (0..).zip(&made) {
            assert_eq!(frame.pts, pts_of(index));
            // One slice, as NVENC makes: a decoder on a processor may take
            // several for work it can share out, which costs it time.
            let slices = kinds(codec, &frame.data)
                .into_iter()
                .filter(|kind| match codec {
                    Codec::Hevc => *kind < 32,
                    _ => matches!(kind, 1 | 5),
                });
            assert_eq!(slices.count(), 1, "slices of frame {index} in {codec:?}");
        }
    }
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_still_picture_costs_next_to_nothing_once_it_is_fine() {
    for codec in codecs() {
        for bitrate in [2_000_000, 8_000_000] {
            let mut encoder = on_the_card(codec, bitrate);
            assert!(!encoder.can_refine());

            let first = stream(&mut encoder, 0..1, desktop);
            let was_coarse = encoder.can_refine();
            stream(&mut encoder, 1..120, desktop);
            let refines: Vec<bool> = (120..180)
                .map(|index| {
                    stream(&mut encoder, index..index + 1, desktop);
                    encoder.can_refine()
                })
                .collect();
            let after = stream(&mut encoder, 180..240, desktop);

            assert!(
                was_coarse || first[0].data.len() < 100_000,
                "{codec:?}: a first frame of {} bytes says it is as fine as any",
                first[0].data.len()
            );
            let still = refines.iter().filter(|&&refines| refines).count();
            assert_eq!(
                still, 0,
                "{codec:?}: frames of 60 at {bitrate} that could be finer"
            );
            let rate = megabits(&after);
            assert!(
                rate < 0.5,
                "{codec:?}: a still picture took {rate:.2} Mbit/s"
            );
        }
    }
}

/// Encodes a second of a picture that costs more than a small rate, from
/// frame `first` on, after `encoder` was asked for `asked` bits a second.
/// It is asked for less in proportion while it spends more, each time it
/// has made ten frames since, as `cast-session` asks one that overspends.
fn second_at(encoder: &mut MediaFoundationEncoder, first: u32, asked: u32) -> Vec<EncodedFrame> {
    const JUDGED_BY: u32 = 10;
    let mut made = Vec::new();
    let mut told = asked;
    encoder.retarget(target(told));
    for place in (first..first + FRAME_RATE).step_by(JUDGED_BY as usize) {
        let few = stream(encoder, place..place + JUDGED_BY, noise_in_a_corner);
        let over = megabits(&few) * 1e6 / f64::from(told);
        if over > 1.0 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a bitrate below the one that was asked for"
            )]
            let less = (f64::from(asked) / over) as u32;
            told = less;
            encoder.retarget(target(told));
        }
        made.extend(few);
    }
    made
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_card_keeps_to_a_cut_in_its_rate_without_a_keyframe() {
    for codec in codecs() {
        let mut encoder = on_the_card(codec, 20_000_000);
        let mut made = stream(&mut encoder, 0..60, moving);
        let mut spent = Vec::new();

        for (place, asked) in (1..).zip([8_000_000, 4_000_000, 2_000_000]) {
            let after = second_at(&mut encoder, place * 60, asked);
            let by_tens: Vec<f64> = after.chunks(10).map(megabits).collect();
            spent.push((f64::from(asked) / 1e6, by_tens));
            made.extend(after);
        }

        assert!(
            spent.iter().all(|(asked, by_tens)| {
                let second = by_tens.iter().sum::<f64>() / 6.0;
                (0.5 * asked..1.25 * asked).contains(&second)
            }),
            "{codec:?}: asked for and spent, by sixths of the second after, in Mbit/s: {spent:.2?}"
        );
        assert_eq!(keyframes_among(&made), [0], "{codec:?}");
    }
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_bitrate_that_grows_starts_the_stream_anew_only_where_it_has_no_room() {
    for codec in codecs() {
        let mut encoder = on_the_card(codec, 2_000_000);
        let mut made = Vec::new();

        // Up to seven quarters of the first is within the stream.
        for (place, bitrate) in (0..).zip([2_000_000, 3_500_000, 4_000_000, 7_000_000, 20_000_000])
        {
            encoder.retarget(target(bitrate));
            made.extend(stream(&mut encoder, place * 10..(place + 1) * 10, moving));
        }

        assert_eq!(keyframes_among(&made), [0, 20, 40], "{codec:?}");
    }
}

/// What ended a real stream after seconds: an encoder that dies of one of
/// its changes of rate. Here one that dies shows as a keyframe nobody asked
/// for, the first of the stream that takes over.
#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on, and five minutes for each codec"]
fn a_rate_that_changes_for_minutes_under_frames_that_come_when_they_like() {
    const PICTURES: u32 = 8;
    for codec in codecs() {
        let size = Size::new(1920, 1080);
        let pictures: Vec<Frame> = (0..PICTURES)
            .map(|index| frame(size, index, moving))
            .collect();
        let mut encoder = on_the_card(codec, 12_000_000);
        let started = Instant::now();
        let (mut made, mut changes) = (0, 0);

        while started.elapsed() < Duration::from_mins(5) {
            let [chance, more, ..] = noise(made, changes, 0);
            if started.elapsed().as_secs() > u64::from(changes) {
                changes += 1;
                // From 2 to 20 Mbit/s, for all of which the stream has room.
                encoder.retarget(target(2_000_000 + 70_000 * u32::from(chance)));
            }
            // Most come more or less on time, some at once, some after a pause.
            thread::sleep(Duration::from_millis(match chance % 8 {
                0 => 0,
                1 => 120,
                _ => u64::from(more % 20),
            }));
            let picture = &pictures[usize::try_from(made % PICTURES).unwrap()];
            let frame = encoder.encode(picture).unwrap_or_else(|failure| {
                panic!("{codec:?}: frame {made}, after {changes} changes: {failure:?}")
            });
            assert_eq!(
                frame.keyframe,
                made == 0,
                "{codec:?}: frame {made}, after {changes} changes"
            );
            made += 1;
        }
        assert!(
            changes >= 299,
            "{codec:?}: only {changes} changes, over {made} frames"
        );
    }
}

/// A desktop with a corner of noise, new in every frame: more than a small
/// rate carries at its finest, and less than no quantizer can shed.
fn noise_in_a_corner(x: u32, y: u32, index: u32) -> [u8; 4] {
    if x < 320 && y < 180 {
        noise(x, y, index)
    } else {
        desktop(x, y, index)
    }
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn frames_of_another_size_start_the_stream_anew_and_odd_ones_are_refused() {
    for codec in codecs() {
        let smaller = Size::new(640, 480);
        let mut encoder = on_the_card(codec, 10_000_000);
        stream(&mut encoder, 0..2, moving);

        let resized = encoder.encode(&frame(smaller, 2, moving)).unwrap();
        let after = encoder.encode(&frame(smaller, 3, moving)).unwrap();
        let odd = encoder.encode(&frame(Size::new(641, 480), 4, moving));

        assert_eq!(keyframes_among(&[resized, after]), [0], "{codec:?}");
        assert!(
            matches!(odd, Err(crate::CodecError::UnsupportedFrame(_))),
            "got {odd:?}"
        );
    }
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on, and keeps long-term references"]
fn a_card_leaves_a_lost_frame_out_without_a_keyframe() {
    let mut encoder = MediaFoundationEncoder::new(device(), Codec::H264, target(4_000_000), true);
    let before = stream(&mut encoder, 0..70, typing);

    // Frame 50 was lost, and the host hears of it after frame 69.
    assert!(
        encoder.forget(pts_of(50)),
        "the card keeps no long-term references"
    );
    let after = stream(&mut encoder, 70..100, typing);

    assert_eq!(keyframes_among(&before), [0]);
    assert_eq!(keyframes_among(&after), Vec::<usize>::new());
    #[cfg(feature = "ffmpeg")]
    {
        use cast_frame::FrameBuffer;

        let luma = |picture: &Frame| match picture.buffer() {
            FrameBuffer::Yuv420(planes) => (picture.pts(), planes.luma().to_vec()),
            _ => panic!("a video codec decoded to something other than planes"),
        };
        let whole = decoded([before.clone(), after.clone()].concat());
        // Frames 50 to 69 never reach the client.
        let lossy = decoded([before[..50].to_vec(), after].concat());

        // Every picture after the loss is the one a decoder that had every
        // frame makes.
        assert_eq!(lossy.len(), 80);
        for picture in &lossy {
            let (pts, seen) = luma(picture);
            let whole = whole.iter().map(luma).find(|(shown, _)| *shown == pts);
            assert!(
                whole.is_some_and(|(_, whole)| whole == seen),
                "the picture at {pts:?} differs"
            );
        }
    }
}

#[cfg(feature = "ffmpeg")]
#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn what_a_card_encodes_comes_back_as_good_as_the_same_picture() {
    for codec in codecs() {
        let pictures: [(&str, Picture); 2] =
            [("a desktop", desktop), ("stripes that move", moving)];
        for (name, picture) in pictures {
            let mut encoder = on_the_card(codec, 20_000_000);

            let pictures = decoded(stream(&mut encoder, 0..60, picture));

            assert_eq!(pictures.len(), 60, "{name} in {codec:?}");
            // The last ones: by then the encoder has caught up with the picture.
            for shown in &pictures[50..] {
                let closeness = closeness(shown, picture);
                assert!(
                    closeness >= 40.0,
                    "{name} in {codec:?} at {:?} came back {closeness:.1} dB close",
                    shown.pts()
                );
            }
        }
    }
}

/// Frame `index` of a stream of `picture`, on the card.
fn on_card(size: Size, index: u32, picture: Picture) -> Frame {
    put_on_the_card(&frame(size, index, picture))
}

/// `made`, a picture in memory, as a capturer that puts the screen on the
/// card makes it: the second of two NV12 textures.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn put_on_the_card(made: &Frame) -> Frame {
    use cast_frame::{FrameBuffer, GpuPicture};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

    let size = made.size();
    let FrameBuffer::Cpu(pixels) = made.buffer() else {
        panic!("a picture that is not in memory");
    };
    let mut planes = vec![0; Frame::yuv420_len(size).unwrap()];
    super::nv12::convert(pixels, size, &mut planes);
    let description = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 2,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let black = vec![0; planes.len()];
    let slice_of = |bytes: &[u8]| D3D11_SUBRESOURCE_DATA {
        pSysMem: bytes.as_ptr().cast(),
        SysMemPitch: size.width,
        SysMemSlicePitch: 0,
    };
    let contents = [slice_of(&black), slice_of(&planes)];
    let mut texture = None;
    // SAFETY: the description and the contents, one for each of the two
    // textures and as long as its format takes, live through the call, and
    // the texture is written where it is asked for.
    unsafe {
        device().gpu_device().device().CreateTexture2D(
            &raw const description,
            Some(contents.as_ptr()),
            Some(&raw mut texture),
        )
    }
    .unwrap();
    let picture = GpuPicture::new(texture.unwrap(), 1, Box::new(()));
    Frame::from_gpu(size, picture, made.pts()).unwrap()
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_picture_on_the_card_is_encoded_where_it_is_in_the_stream_that_runs() {
    for codec in codecs() {
        let mut encoder = on_the_card(codec, 20_000_000);

        let made: Vec<EncodedFrame> = (0..60)
            .map(|index| {
                // From memory first, and from the card from frame 30 on.
                let frame = if index < 30 {
                    frame(SIZE, index, moving)
                } else {
                    on_card(SIZE, index, moving)
                };
                encoder
                    .encode(&frame)
                    .unwrap_or_else(|failure| panic!("{codec:?}: frame {index}: {failure:?}"))
            })
            .collect();

        assert_eq!(keyframes_among(&made), [0], "{codec:?}");
        #[cfg(feature = "ffmpeg")]
        for shown in &decoded(made)[50..] {
            let closeness = closeness(shown, moving);
            assert!(
                closeness >= 40.0,
                "{codec:?}: the picture at {:?} came back {closeness:.1} dB close",
                shown.pts()
            );
        }
    }
}

#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_picture_on_the_card_becomes_a_frame_before_the_next_one_comes() {
    for codec in codecs() {
        let size = Size::new(1920, 1080);
        let pictures = [0, 1, 2, 3].map(|index| on_card(size, index, moving));
        let mut encoder = on_the_card(codec, 20_000_000);
        let started = Instant::now();

        // As a screen gives them, one every sixtieth of a second: a card that
        // is given them back to back does not get to rest, and is faster.
        let mut took: Vec<Duration> = (0..300)
            .map(|index| {
                thread::sleep((started + pts_of(index)).saturating_duration_since(Instant::now()));
                let given = Instant::now();
                encoder.encode(&pictures[index as usize % 4]).unwrap();
                given.elapsed()
            })
            .collect();

        took.sort();
        let (median, slow) = (took[150], took[285]);
        assert!(
            median < pts_of(1),
            "{codec:?}: half of the frames took {median:?} at most, 95 of 100 {slow:?}"
        );
    }
}

/// As wide as a texture can be, which is more than most cards encode. What
/// the card does take is not made smaller, and passes too.
#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on"]
fn a_picture_wider_than_the_card_encodes_is_made_smaller_wherever_it_is() {
    let size = Size::new(16_384, 640);
    for codec in codecs() {
        for picture in [frame(size, 0, halves), on_card(size, 0, halves)] {
            let made = on_the_card(codec, 20_000_000).encode(&picture);

            let made = made.unwrap_or_else(|failure| panic!("{codec:?}: {failure:?}"));
            assert!(made.keyframe);
            #[cfg(feature = "ffmpeg")]
            assert_halves_of(size, made);
        }
    }
}

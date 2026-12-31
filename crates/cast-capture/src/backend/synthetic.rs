//! Hardware-free capturer that generates a deterministic test pattern.
//!
//! It stands in for a real display in tests and CI.

use std::num::NonZeroU32;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use cast_frame::{Frame, PixelFormat, Place, PointerNews, PointerShape, Size, UntoldPointer};

use crate::{CaptureError, Captured, Capturer, Pictures};

const MICROS_PER_SECOND: u64 = 1_000_000;
const BYTES_PER_PIXEL: usize = PixelFormat::Bgra8.bytes_per_pixel();

/// Settings of a [`SyntheticCapturer`].
#[derive(Debug, Clone, Copy)]
pub struct SyntheticConfig {
    /// Dimensions of the generated frames.
    pub size: Size,
    /// Frames generated per second.
    pub frame_rate: NonZeroU32,
    /// Number of frames after which the source ends; `None` never ends.
    pub frame_limit: Option<u64>,
}

/// Generates [`test_pattern`] frames at a fixed rate.
///
/// Its time starts when it is first asked for a frame or for its epoch, so
/// that no frame is owed for what it took to set a stream up. From then on
/// no frame is ever skipped: when the consumer falls behind, the pending
/// frames are delivered late and back to back, unless it was told to
/// [leave them out](Self::leaving_out_late_frames).
#[derive(Debug)]
pub struct SyntheticCapturer {
    config: SyntheticConfig,
    next_index: u64,
    /// When its time started, once it has.
    epoch: OnceLock<Instant>,
    /// The pointer, if it plays one.
    pointer: Option<PlayedPointer>,
    leaves_out_late_frames: bool,
    /// The most frames a second it gives, if fewer than it makes.
    most: Option<NonZeroU32>,
    /// What became of its pictures since somebody asked.
    pictures: Pictures,
}

/// The pointer of a [`SyntheticCapturer`].
#[derive(Debug, Default)]
struct PlayedPointer {
    untold: UntoldPointer,
    /// The frame it moves with next.
    next_index: u64,
}

impl SyntheticCapturer {
    /// Creates a capturer that has not produced any frame yet.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::InvalidConfig`] when the frame size is empty,
    /// or too large for a frame to be addressed in memory.
    pub fn new(config: SyntheticConfig) -> Result<Self, CaptureError> {
        if config.size.is_empty() {
            return Err(CaptureError::InvalidConfig(
                "the frame size must not be empty",
            ));
        }
        if frame_len(config.size).is_none() {
            return Err(CaptureError::InvalidConfig("the frame size is too large"));
        }
        Ok(Self {
            config,
            next_index: 0,
            epoch: OnceLock::new(),
            pointer: None,
            leaves_out_late_frames: false,
            most: None,
            pictures: Pictures::default(),
        })
    }

    /// Plays a pointer too, which is no part of the frames: with each frame,
    /// just before it, it does what [`test_pointer`] says.
    #[must_use]
    pub fn with_pointer(mut self) -> Self {
        self.pointer = Some(PlayedPointer::default());
        self
    }

    /// Leaves out the frames whose successor is due already, as a screen
    /// does: a consumer that falls behind then sees fewer frames instead of
    /// older ones. They count towards the limit.
    #[must_use]
    pub fn leaving_out_late_frames(mut self) -> Self {
        self.leaves_out_late_frames = true;
        self
    }

    /// The newest frame that is due after `elapsed` of its time.
    fn due_after(&self, elapsed: Duration) -> u64 {
        let frame_rate = u128::from(self.config.frame_rate.get());
        let due = elapsed.as_micros() * frame_rate / u128::from(MICROS_PER_SECOND);
        u64::try_from(due).unwrap_or(u64::MAX)
    }

    /// Whether the frame at `index` is one of those it gives, which are as far
    /// apart from each other as they can be.
    fn is_given(&self, index: u64) -> bool {
        let Some(most) = self.most else { return true };
        let given_before = |index: u64| {
            u128::from(index) * u128::from(most.get()) / u128::from(self.config.frame_rate.get())
        };
        index == 0 || given_before(index) > given_before(index - 1)
    }

    fn pts_of(&self, index: u64) -> Duration {
        let frame_rate = u64::from(self.config.frame_rate.get());
        Duration::from_micros(index.saturating_mul(MICROS_PER_SECOND) / frame_rate)
    }
}

impl Capturer for SyntheticCapturer {
    fn epoch(&self) -> Instant {
        *self.epoch.get_or_init(Instant::now)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        if self.leaves_out_late_frames {
            let due = self.due_after(self.epoch().elapsed());
            let late = due.saturating_sub(self.next_index);
            self.next_index += late;
            self.pictures.shown += late;
            self.pictures.missed += late;
        }
        while !self.is_given(self.next_index) {
            self.next_index += 1;
            self.pictures.shown += 1;
            self.pictures.beyond_rate += 1;
        }
        let index = self.next_index;
        if self.config.frame_limit.is_some_and(|limit| index >= limit) {
            return Ok(Captured::Ended);
        }

        let pts = self.pts_of(index);
        let due = self.epoch() + pts;
        if due.saturating_duration_since(Instant::now()) > timeout {
            std::thread::sleep(timeout);
            return Ok(Captured::TimedOut);
        }
        // A sleep may return slightly early on some platforms; a frame must
        // never be delivered ahead of its timestamp.
        while let Some(remaining) = due.checked_duration_since(Instant::now())
            && !remaining.is_zero()
        {
            std::thread::sleep(remaining);
        }

        if let Some(pointer) = &mut self.pointer
            && let Some(news) = pointer.news(index, self.config.size)
        {
            return Ok(Captured::Pointer(news));
        }

        self.next_index += 1;
        self.pictures.shown += 1;
        let pixels = test_pattern(self.config.size, index);
        let frame = Frame::from_packed(self.config.size, PixelFormat::Bgra8, pixels, pts)?;
        Ok(Captured::Frame(frame))
    }

    fn pictures(&mut self) -> Option<Pictures> {
        Some(std::mem::take(&mut self.pictures))
    }

    fn keep_to_rate(&mut self, most: Option<NonZeroU32>) {
        self.most = most.filter(|most| *most < self.config.frame_rate);
    }

    fn frame_rate(&self) -> Option<NonZeroU32> {
        Some(self.most.unwrap_or(self.config.frame_rate))
    }
}

impl PlayedPointer {
    /// What there is still to say of it before the frame at `index`, of
    /// `size`.
    fn news(&mut self, index: u64, size: Size) -> Option<PointerNews> {
        // Of frames that were left out too: its look may have changed there.
        for index in self.next_index..=index {
            for news in test_pointer(size, index) {
                self.untold.add(news);
            }
        }
        self.next_index = index + 1;
        self.untold.take()
    }
}

/// How many frames the pointer of the test pattern keeps each of its looks.
pub const POINTER_KEEPS_ITS_LOOK: u64 = 60;

/// What the pointer of the test pattern does with the frame at `frame_index`,
/// of `size`.
///
/// It goes along the diagonal, a hundredth of it a frame, and starts over at
/// its end. It is an arrow, then the bar of a text, then there is none to be
/// seen, and so on, each for [`POINTER_KEEPS_ITS_LOOK`] frames.
#[must_use]
pub fn test_pointer(size: Size, frame_index: u64) -> Vec<PointerNews> {
    const STEPS: u8 = 100;

    let look = match frame_index / POINTER_KEEPS_ITS_LOOK % 3 {
        0 => PointerNews::Looks(arrow()),
        1 => PointerNews::Looks(bar()),
        _ => PointerNews::Unseen,
    };
    let is_new = frame_index.is_multiple_of(POINTER_KEEPS_ITS_LOOK);
    let step = u8::try_from(frame_index % u64::from(STEPS)).unwrap_or_default();
    let along = |side: u32| f64::from(side) * f64::from(step) / f64::from(STEPS);
    let place = Place::nearest(along(size.width), along(size.height), size)
        .filter(|_| look != PointerNews::Unseen);

    let look = is_new.then_some(look);
    look.into_iter().chain(place.map(PointerNews::At)).collect()
}

/// A white triangle with a black edge, that points with its upper left
/// corner.
fn arrow() -> PointerShape {
    const SIDE: u32 = 24;
    drawn(Size::new(SIDE, SIDE), (0, 0), |x, y| {
        (x + y < SIDE).then_some(x == 0 || y == 0 || x + y == SIDE - 1)
    })
}

/// An upright white bar with a black edge, that points with its middle.
fn bar() -> PointerShape {
    let size = Size::new(5, 24);
    drawn(size, (2, 12), |x, y| {
        Some(x == 0 || y == 0 || x == size.width - 1 || y == size.height - 1)
    })
}

/// A shape of which `is_edge` says for each pixel whether it belongs to
/// the edge, or none for one that is not part of it.
fn drawn(
    size: Size,
    hotspot: (u32, u32),
    is_edge: impl Fn(u32, u32) -> Option<bool>,
) -> PointerShape {
    let pixels = (0..size.height)
        .flat_map(|y| (0..size.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| match is_edge(x, y) {
            Some(true) => [0, 0, 0, u8::MAX],
            Some(false) => [u8::MAX; 4],
            None => [0; 4],
        })
        .collect();
    PointerShape::new(size, hotspot, pixels).expect("a small shape that points with a part of it")
}

/// Packed BGRA pixels of the test pattern for the frame at `frame_index`.
///
/// The pattern is a diagonal gradient that shifts by one step per frame, so
/// every frame differs from its neighbours and any pixel can be predicted.
#[must_use]
pub fn test_pattern(size: Size, frame_index: u64) -> Vec<u8> {
    let phase = frame_index.to_le_bytes()[0];
    let shade = |position: u32| position.to_le_bytes()[0].wrapping_add(phase);

    // Blue depends only on the column, so it is computed once and reused by
    // every row. Together with the exact reservation this is about twenty
    // times faster than building the frame pixel by pixel.
    let blues: Vec<u8> = (0..size.width).map(shade).collect();
    // Only a hint: a size too large to reserve fails when the frame grows.
    let mut pixels = Vec::with_capacity(frame_len(size).unwrap_or_default());
    for y in 0..size.height {
        let green = shade(y);
        for &blue in &blues {
            pixels.extend_from_slice(&[blue, green, phase, u8::MAX]);
        }
    }
    pixels
}

/// Bytes in one frame of `size`, unless that many cannot be addressed.
fn frame_len(size: Size) -> Option<usize> {
    let width = usize::try_from(size.width).ok()?;
    let height = usize::try_from(size.height).ok()?;
    width.checked_mul(height)?.checked_mul(BYTES_PER_PIXEL)
}

#[cfg(test)]
mod tests {
    use cast_frame::FrameBuffer;

    use super::*;

    const SIZE: Size = Size::new(3, 2);
    /// Longer than any frame of these tests takes to be due.
    const PATIENCE: Duration = Duration::from_secs(10);

    fn capturer_at(frames_per_second: u32, frame_limit: Option<u64>) -> SyntheticCapturer {
        SyntheticCapturer::new(SyntheticConfig {
            size: SIZE,
            frame_rate: NonZeroU32::new(frames_per_second).unwrap(),
            frame_limit,
        })
        .unwrap()
    }

    fn capturer(frame_limit: Option<u64>) -> SyntheticCapturer {
        // A high rate keeps the paced tests fast.
        capturer_at(1000, frame_limit)
    }

    /// The next frame of `capturer`, which must come.
    fn frame(capturer: &mut SyntheticCapturer) -> Frame {
        match capturer.next_frame(PATIENCE).unwrap() {
            Captured::Frame(frame) => frame,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    #[test]
    fn source_ends_after_the_frame_limit() {
        let mut capturer = capturer(Some(2));

        frame(&mut capturer);
        frame(&mut capturer);

        for _ in 0..2 {
            let ended = capturer.next_frame(PATIENCE).unwrap();
            assert!(matches!(ended, Captured::Ended), "got {ended:?}");
        }
    }

    #[test]
    fn a_source_that_is_to_give_fewer_frames_gives_them_evenly() {
        let mut capturer = capturer_at(1000, Some(20));
        capturer.keep_to_rate(NonZeroU32::new(400));
        assert_eq!(capturer.frame_rate(), NonZeroU32::new(400));

        let given: Vec<u128> = (0..8)
            .map(|_| frame(&mut capturer).pts().as_millis())
            .collect();

        assert_eq!(given, [0, 3, 5, 8, 10, 13, 15, 18]);
        let pictures = capturer.pictures().unwrap();
        assert_eq!((pictures.shown, pictures.beyond_rate), (19, 11));

        capturer.keep_to_rate(None);
        assert_eq!(capturer.frame_rate(), NonZeroU32::new(1000));
        assert_eq!(frame(&mut capturer).pts().as_millis(), 19);
    }

    #[test]
    fn frames_carry_the_test_pattern_and_evenly_spaced_timestamps() {
        let mut capturer = capturer(None);

        for index in 0..3 {
            let frame = frame(&mut capturer);
            let FrameBuffer::Cpu(buffer) = frame.buffer() else {
                panic!("the test pattern is something other than packed pixels");
            };

            assert_eq!(frame.size(), SIZE);
            assert_eq!(frame.pts(), Duration::from_millis(index));
            assert_eq!(buffer.data(), test_pattern(SIZE, index));
        }
    }

    #[test]
    fn frames_are_not_delivered_ahead_of_their_timestamp() {
        let mut capturer = capturer(None);

        frame(&mut capturer);
        let last = frame(&mut capturer);

        assert!(capturer.epoch().elapsed() >= last.pts());
    }

    #[test]
    fn time_starts_with_the_first_frame_that_is_asked_for() {
        let mut capturer = capturer(None);
        // What it takes to set a stream up is not time owed in frames.
        std::thread::sleep(Duration::from_millis(20));

        let asked = Instant::now();
        let first = frame(&mut capturer);

        assert_eq!(first.pts(), Duration::ZERO);
        assert!(capturer.epoch() >= asked);
        assert_eq!(capturer.epoch(), capturer.epoch());
    }

    #[test]
    fn time_starts_when_the_epoch_is_asked_for_before_any_frame() {
        let mut capturer = capturer_at(20, None);

        let epoch = capturer.epoch();
        frame(&mut capturer);
        // The second frame is due a twentieth of a second after the epoch,
        // whenever the first one was asked for.
        let second = frame(&mut capturer);

        assert_eq!(capturer.epoch(), epoch);
        assert!(epoch.elapsed() >= second.pts());
        assert_eq!(second.pts(), Duration::from_millis(50));
    }

    #[test]
    fn a_wait_for_a_frame_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(20);
        // The second frame is due a whole second after the first: no pause
        // of a busy machine makes it due while this test looks.
        let mut capturer = capturer_at(1, None);
        frame(&mut capturer);

        let started = Instant::now();
        let nothing = capturer.next_frame(TIMEOUT).unwrap();
        let waited = started.elapsed();

        assert!(matches!(nothing, Captured::TimedOut), "got {nothing:?}");
        assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
    }

    #[test]
    fn a_pointer_does_its_part_before_each_frame_and_changes_no_frame() {
        let mut plain = capturer(Some(3));
        let mut with_pointer = capturer(Some(3)).with_pointer();

        for index in 0..3 {
            for expected in test_pointer(SIZE, index) {
                let captured = with_pointer.next_frame(PATIENCE).unwrap();
                assert!(
                    matches!(&captured, Captured::Pointer(news) if *news == expected),
                    "got {captured:?} instead of {expected:?}"
                );
            }
            let (plain, played) = (frame(&mut plain), frame(&mut with_pointer));
            assert_eq!(played.pts(), plain.pts());
        }

        let ended = with_pointer.next_frame(PATIENCE).unwrap();
        assert!(matches!(ended, Captured::Ended), "got {ended:?}");
    }

    #[test]
    fn a_consumer_that_falls_behind_misses_frames_only_where_it_was_asked_for() {
        let late_by = Duration::from_millis(100);
        for leaves_out in [false, true] {
            let mut capturer = capturer_at(100, None);
            if leaves_out {
                capturer = capturer.leaving_out_late_frames();
            }
            capturer.epoch();
            std::thread::sleep(late_by);

            let Captured::Frame(frame) = capturer.next_frame(PATIENCE).unwrap() else {
                panic!("a frame was due");
            };

            // The tenth is due by now, or a later one.
            let pictures = capturer.pictures().unwrap();
            if leaves_out {
                assert!(frame.pts() >= late_by, "frame of {:?}", frame.pts());
                assert!(pictures.missed >= 10, "{pictures:?}");
            } else {
                assert_eq!(frame.pts(), Duration::ZERO);
                assert_eq!(pictures.missed, 0);
            }
            assert_eq!(pictures.shown, pictures.missed + 1);
        }
    }

    #[test]
    fn frames_that_are_left_out_count_towards_the_limit() {
        let mut capturer = capturer_at(100, Some(5)).leaving_out_late_frames();
        capturer.epoch();
        std::thread::sleep(Duration::from_millis(60));

        let given = capturer.next_frame(PATIENCE).unwrap();

        assert!(matches!(given, Captured::Ended), "got {given:?}");
    }

    #[test]
    fn the_pointer_keeps_what_it_did_in_frames_that_were_left_out() {
        let size = Size::new(200, 100);
        let mut played = PlayedPointer::default();
        while played.news(0, size).is_some() {}

        // Its look changes at 60, which is among them.
        let mut told = Vec::new();
        while let Some(news) = played.news(70, size) {
            told.push(news);
        }

        assert!(told.contains(&PointerNews::Looks(bar())), "{told:?}");
        assert!(
            told.iter().any(|news| matches!(news, PointerNews::At(_))),
            "{told:?}"
        );
        assert_eq!(played.news(70, size), None);
    }

    #[test]
    fn the_pointer_goes_across_the_picture_and_changes_its_look() {
        let size = Size::new(200, 100);
        let look = |index| match &test_pointer(size, index)[..] {
            [PointerNews::Looks(shape), PointerNews::At(_)] => Some(shape.size()),
            [PointerNews::Unseen] => None,
            other => panic!("the look of the pointer is missing: {other:?}"),
        };

        assert_eq!(look(0), Some(Size::new(24, 24)));
        assert_eq!(look(POINTER_KEEPS_ITS_LOOK), Some(Size::new(5, 24)));
        assert_eq!(look(2 * POINTER_KEEPS_ITS_LOOK), None);
        assert_eq!(look(3 * POINTER_KEEPS_ITS_LOOK), Some(Size::new(24, 24)));
        let halfway = Place::at(100.0, 50.0, size).unwrap();
        assert_eq!(test_pointer(size, 50), [PointerNews::At(halfway)]);
    }

    #[test]
    fn pattern_changes_from_frame_to_frame() {
        assert_ne!(test_pattern(SIZE, 0), test_pattern(SIZE, 1));
        assert_eq!(test_pattern(Size::new(1, 1), 7), [7, 7, 7, 255]);
    }

    #[test]
    fn pattern_is_a_diagonal_gradient_in_bgra_order() {
        #[rustfmt::skip]
        let expected = [
            // x = 0        x = 1         x = 2
            1, 1, 1, 255,   2, 1, 1, 255,   3, 1, 1, 255, // y = 0
            1, 2, 1, 255,   2, 2, 1, 255,   3, 2, 1, 255, // y = 1
        ];

        assert_eq!(test_pattern(SIZE, 1), expected);
    }

    #[test]
    fn pattern_wraps_instead_of_overflowing() {
        let pixels = test_pattern(Size::new(300, 1), 255);

        assert_eq!(pixels[..4], [255, 255, 255, 255]);
        assert_eq!(pixels[4..8], [0, 255, 255, 255]);
        assert_eq!(pixels.len(), 300 * 4);
    }

    #[test]
    fn a_size_too_large_to_address_is_rejected() {
        let config = SyntheticConfig {
            size: Size::new(u32::MAX, u32::MAX),
            frame_rate: NonZeroU32::MIN,
            frame_limit: None,
        };

        assert!(matches!(
            SyntheticCapturer::new(config),
            Err(CaptureError::InvalidConfig(_))
        ));
    }

    #[test]
    fn empty_size_is_rejected() {
        let config = SyntheticConfig {
            size: Size::new(0, 2),
            frame_rate: NonZeroU32::MIN,
            frame_limit: None,
        };

        assert!(matches!(
            SyntheticCapturer::new(config),
            Err(CaptureError::InvalidConfig(_))
        ));
    }
}

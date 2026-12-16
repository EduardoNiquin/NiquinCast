//! Hardware-free capturer that generates a deterministic test pattern.
//!
//! It stands in for a real display in tests and CI.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use cast_frame::{Frame, PixelFormat, Size};

use crate::{CaptureError, Captured, Capturer};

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
/// No frame is ever skipped: when the consumer falls behind, the pending
/// frames are delivered late and back to back.
#[derive(Debug)]
pub struct SyntheticCapturer {
    config: SyntheticConfig,
    next_index: u64,
    /// Set when the first frame is requested, so setup time is not counted.
    started: Option<Instant>,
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
            started: None,
        })
    }

    fn pts_of(&self, index: u64) -> Duration {
        let frame_rate = u64::from(self.config.frame_rate.get());
        Duration::from_micros(index.saturating_mul(MICROS_PER_SECOND) / frame_rate)
    }
}

impl Capturer for SyntheticCapturer {
    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        let index = self.next_index;
        if self.config.frame_limit.is_some_and(|limit| index >= limit) {
            return Ok(Captured::Ended);
        }

        let pts = self.pts_of(index);
        let due = *self.started.get_or_insert_with(Instant::now) + pts;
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

        self.next_index += 1;
        let pixels = test_pattern(self.config.size, index);
        let frame = Frame::from_packed(self.config.size, PixelFormat::Bgra8, pixels, pts)?;
        Ok(Captured::Frame(frame))
    }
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
    fn frames_carry_the_test_pattern_and_evenly_spaced_timestamps() {
        let mut capturer = capturer(None);

        for index in 0..3 {
            let frame = frame(&mut capturer);
            let FrameBuffer::Cpu(buffer) = frame.buffer();

            assert_eq!(frame.size(), SIZE);
            assert_eq!(frame.pts(), Duration::from_millis(index));
            assert_eq!(buffer.data(), test_pattern(SIZE, index));
        }
    }

    #[test]
    fn frames_are_not_delivered_ahead_of_their_timestamp() {
        let mut capturer = capturer(None);
        let started = Instant::now();

        frame(&mut capturer);
        let last = frame(&mut capturer);

        assert!(started.elapsed() >= last.pts());
    }

    #[test]
    fn a_wait_for_a_frame_ends_when_its_time_is_up() {
        const TIMEOUT: Duration = Duration::from_millis(20);
        // The second frame is due a quarter of a second after the first.
        const INTERVAL: Duration = Duration::from_millis(250);
        let mut capturer = capturer_at(4, None);
        frame(&mut capturer);

        let started = Instant::now();
        let nothing = capturer.next_frame(TIMEOUT).unwrap();
        let waited = started.elapsed();

        assert!(matches!(nothing, Captured::TimedOut), "got {nothing:?}");
        assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
        assert!(waited < INTERVAL, "the wait lasted {waited:?}");
        // The frame is still to come, and is the one that was due.
        assert_eq!(frame(&mut capturer).pts(), INTERVAL);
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

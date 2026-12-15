//! Hardware-free capturer that generates a deterministic test pattern.
//!
//! It stands in for a real display in tests and CI.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use cast_frame::{Frame, PixelFormat, Size};

use crate::{CaptureError, Capturer};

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
    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError> {
        let index = self.next_index;
        if self.config.frame_limit.is_some_and(|limit| index >= limit) {
            return Ok(None);
        }

        let pts = self.pts_of(index);
        let due = *self.started.get_or_insert_with(Instant::now) + pts;
        // A sleep may return slightly early on some platforms; a frame must
        // never be delivered ahead of its timestamp.
        while let Some(remaining) = due.checked_duration_since(Instant::now())
            && !remaining.is_zero()
        {
            std::thread::sleep(remaining);
        }

        self.next_index += 1;
        let pixels = test_pattern(self.config.size, index);
        Ok(Some(Frame::from_packed(
            self.config.size,
            PixelFormat::Bgra8,
            pixels,
            pts,
        )?))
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

    fn capturer(frame_limit: Option<u64>) -> SyntheticCapturer {
        // A high rate keeps the paced tests fast.
        let frame_rate = NonZeroU32::new(1000).unwrap();
        SyntheticCapturer::new(SyntheticConfig {
            size: SIZE,
            frame_rate,
            frame_limit,
        })
        .unwrap()
    }

    #[test]
    fn source_ends_after_the_frame_limit() {
        let mut capturer = capturer(Some(2));

        assert!(capturer.next_frame().unwrap().is_some());
        assert!(capturer.next_frame().unwrap().is_some());
        assert!(capturer.next_frame().unwrap().is_none());
        assert!(capturer.next_frame().unwrap().is_none());
    }

    #[test]
    fn frames_carry_the_test_pattern_and_evenly_spaced_timestamps() {
        let mut capturer = capturer(None);

        for index in 0..3 {
            let frame = capturer.next_frame().unwrap().unwrap();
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

        capturer.next_frame().unwrap();
        let last = capturer.next_frame().unwrap().unwrap();

        assert!(started.elapsed() >= last.pts());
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

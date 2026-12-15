//! Helpers shared by the end-to-end test files.

#![allow(dead_code, reason = "each test file uses only part of these helpers")]

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cast_capture::backend::synthetic::{SyntheticCapturer, SyntheticConfig, test_pattern};
use cast_codec::Encoder;
use cast_codec::backend::raw::RawEncoder;
use cast_frame::{Frame, FrameBuffer, PixelFormat, Size};
use cast_proto::{Message, VideoPacket};
use cast_render::{RenderError, Renderer};
use cast_session::HostPipeline;
use cast_transport::Connection;

pub(crate) const SIZE: Size = Size::new(16, 9);
/// High enough to keep the paced tests fast; one frame per millisecond.
pub(crate) const FRAME_RATE: NonZeroU32 = NonZeroU32::new(1000).unwrap();

/// What the renderer was asked to present, copied out of the frame.
pub(crate) struct Presented {
    pub(crate) size: Size,
    pub(crate) pts: Duration,
    pub(crate) pixels: Vec<u8>,
}

/// Keeps every presented frame so the test can inspect it afterwards.
#[derive(Default)]
pub(crate) struct RecordingRenderer {
    pub(crate) presented: Arc<Mutex<Vec<Presented>>>,
}

impl Renderer for RecordingRenderer {
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError> {
        let FrameBuffer::Cpu(buffer) = frame.buffer();
        let pixels = buffer.rows().flatten().copied().collect();
        let presented = Presented {
            size: frame.size(),
            pts: frame.pts(),
            pixels,
        };
        self.presented.lock().unwrap().push(presented);
        Ok(())
    }
}

/// A source of the synthetic test pattern.
pub(crate) fn synthetic_capturer(frame_limit: Option<u64>) -> SyntheticCapturer {
    let config = SyntheticConfig {
        size: SIZE,
        frame_rate: FRAME_RATE,
        frame_limit,
    };
    SyntheticCapturer::new(config).unwrap()
}

/// A host that streams the synthetic test pattern through the raw codec.
pub(crate) fn synthetic_host(connection: Connection, frame_limit: Option<u64>) -> HostPipeline {
    let capturer = synthetic_capturer(frame_limit);
    HostPipeline::new(Box::new(capturer), Box::new(RawEncoder), connection)
}

/// The index of the synthetic frame each of `presented` shows, by its
/// timestamp.
pub(crate) fn frame_indices(presented: &[Presented]) -> Vec<u64> {
    presented
        .iter()
        .map(|frame| u64::try_from(frame.pts.as_millis()).unwrap())
        .collect()
}

/// The timestamp the synthetic host gives to the frame at `index`.
pub(crate) fn pts_of(index: u64) -> Duration {
    Duration::from_millis(index)
}

/// The video message the synthetic host sends for the frame at `index`.
pub(crate) fn video_message(index: u64) -> Vec<u8> {
    let pixels = test_pattern(SIZE, index);
    let frame = Frame::from_packed(SIZE, PixelFormat::Bgra8, pixels, pts_of(index)).unwrap();
    let frame = RawEncoder.encode(&frame).unwrap();
    Message::Video(VideoPacket {
        sequence: index,
        frame,
    })
    .encode()
}

/// Checks that `presented` are exactly the synthetic frames at `indices`.
pub(crate) fn assert_presented(presented: &[Presented], indices: &[u64]) {
    let timestamps: Vec<Duration> = presented.iter().map(|frame| frame.pts).collect();
    let expected: Vec<Duration> = indices.iter().copied().map(pts_of).collect();
    assert_eq!(timestamps, expected, "the wrong frames were presented");

    for (frame, &index) in presented.iter().zip(indices) {
        assert_eq!(frame.size, SIZE, "frame {index} changed size");
        assert_eq!(
            frame.pixels,
            test_pattern(SIZE, index),
            "frame {index} was altered"
        );
    }
}

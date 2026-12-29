//! The capturer of the primary display of Windows.

use std::time::{Duration, Instant};

use cast_frame::GpuDevice;

use super::desktop::PrimaryDisplay;
use super::follow::Follower;
use crate::{CaptureError, Captured, Capturer, Pictures, Region};

/// Captures the primary display.
#[derive(Debug)]
pub(in crate::backend) struct DxgiCapturer {
    display: Follower<PrimaryDisplay>,
    /// What the timestamps of its frames count from.
    epoch: Instant,
}

impl DxgiCapturer {
    /// Starts to capture the primary display: onto `device` where the
    /// display is on that card and the card converts its pictures, in
    /// memory otherwise.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when Windows does not hand out the
    /// display, as while the desktop is locked.
    pub(in crate::backend) fn open(device: Option<&GpuDevice>) -> Result<Self, CaptureError> {
        let epoch = Instant::now();
        let display = Follower::start(PrimaryDisplay::new(device.cloned(), epoch), epoch)?;
        Ok(Self { display, epoch })
    }
}

impl Capturer for DxgiCapturer {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.display.next_frame(timeout)
    }

    fn region(&self) -> Option<Region> {
        self.display.region()
    }

    fn pictures(&mut self) -> Option<Pictures> {
        Some(self.display.pictures())
    }

    fn keep_to_memory(&mut self) {
        self.display.keep_to_memory();
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::{Frame, FrameBuffer, PointerNews};

    use super::super::testing;
    use super::*;

    const PATIENCE: Duration = Duration::from_secs(5);

    /// The next frame, and what was told of the pointer before it.
    fn next(capturer: &mut DxgiCapturer) -> (Vec<PointerNews>, Frame) {
        let mut news = Vec::new();
        // More than anybody moves a mouse meanwhile.
        for _ in 0..100_000 {
            match capturer.next_frame(PATIENCE).unwrap() {
                Captured::Pointer(told) => news.push(told),
                Captured::Frame(frame) => return (news, frame),
                other => panic!("expected a frame, got {other:?}"),
            }
        }
        panic!("the pointer changed without end");
    }

    /// Shows nothing and changes nothing on the desktop, but reads it:
    ///
    /// ```text
    /// cargo test -p cast-capture --features dxgi -- --ignored dxgi::capturer
    /// ```
    #[test]
    #[ignore = "needs a desktop that is not locked"]
    fn the_primary_display_is_captured_in_memory() {
        let mut capturer = DxgiCapturer::open(None).unwrap();

        // The first one comes also of a screen that stands still.
        let (news, frame) = next(&mut capturer);

        // Whether there is a pointer is said from the start.
        assert!(matches!(news[..], [_, ..]), "nothing was said of it");
        assert!(matches!(frame.buffer(), FrameBuffer::Cpu(_)));
        assert!(frame.pts() <= capturer.epoch().elapsed());
        let region = capturer.region().unwrap();
        assert_eq!((region.x, region.y), (0, 0));
        // Pixels of the display, whatever its scale.
        assert_eq!(region.size, frame.size());
    }

    #[test]
    #[ignore = "needs a desktop that is not locked, on a graphics card with a video processor"]
    fn the_primary_display_is_captured_on_its_card_and_in_memory_once_asked() {
        let device = GpuDevice::new(testing::hardware_card());
        let mut capturer = DxgiCapturer::open(Some(&device)).unwrap();
        let (_, frame) = next(&mut capturer);
        assert!(
            matches!(frame.buffer(), FrameBuffer::Gpu(_)),
            "got {:?}",
            frame.buffer()
        );

        capturer.keep_to_memory();

        let (_, frame) = next(&mut capturer);
        assert!(matches!(frame.buffer(), FrameBuffer::Cpu(_)));
    }
}

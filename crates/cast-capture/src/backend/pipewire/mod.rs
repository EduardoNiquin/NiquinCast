//! The screen of a Linux desktop, through its portal and PipeWire.
//!
//! The desktop decides what a program may see. This capturer asks the
//! portal for a screen, which makes the desktop ask its user the first
//! time, and then follows the PipeWire stream in which the desktop shows
//! that screen. The pointer is part of the picture.
//!
//! A desktop sends a picture when the screen changes, not at a fixed rate:
//! a screen that stands still sends nothing, and capturing it times out.
//!
//! # Threads
//!
//! PipeWire calls back on a thread of this capturer that runs its loop.
//! There each picture is copied out of the memory PipeWire lends and left
//! for the next call to `next_frame`: in memory, or, given an encoder's
//! card, on that card (ADR 0031). Only the newest picture waits. A second
//! thread carries the few messages exchanged with the portal.

mod card;
mod frames;
mod picture;
mod portal;
mod stream;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cast_frame::GpuDevice;

use self::frames::Frames;
use self::portal::Shared;
use self::stream::Following;
use crate::{CaptureError, Captured, Capturer};

/// Captures a screen that the user of the desktop agreed to share.
#[derive(Debug)]
pub(super) struct PipewireCapturer {
    frames: Arc<Frames>,
    /// What the timestamps of its frames count from.
    epoch: Instant,
    // Declared in the order they have to end: first the thread that reads
    // the stream, then the session that feeds it.
    following: Following,
    _shared: Shared,
}

impl PipewireCapturer {
    /// Asks the desktop for a screen and starts to capture it: onto
    /// `device` where the desktop lends its screen on that card, in memory
    /// otherwise.
    ///
    /// The desktop asks its user which screen to share, and this call waits
    /// for the answer. The answer is remembered in the file `memory`, so
    /// that the same screen is shared the next time without a question.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError::Refused`] when the user says no, and another
    /// [`CaptureError`] when the portal or PipeWire cannot be reached.
    pub(super) fn open(memory: &Path, device: Option<&GpuDevice>) -> Result<Self, CaptureError> {
        let frames = Arc::new(Frames::new());
        let (shared, source) = Shared::ask(memory, Arc::clone(&frames))?;
        let epoch = Instant::now();
        let following = Following::start(source, Arc::clone(&frames), epoch, device.cloned())?;
        Ok(Self {
            frames,
            epoch,
            following,
            _shared: shared,
        })
    }
}

impl Capturer for PipewireCapturer {
    fn epoch(&self) -> Instant {
        self.epoch
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Captured, CaptureError> {
        self.frames.take(timeout)
    }

    fn keep_to_memory(&mut self) {
        self.following.keep_to_memory();
    }
}

#[cfg(test)]
mod tests {
    use self::stream::Source;
    use super::*;

    /// Follows a video node of the session's own PipeWire, without the
    /// portal and so without a question to the user.
    ///
    /// A test cannot bring such a node along, so this one runs only when
    /// asked. Something has to offer video first, for instance:
    ///
    /// ```text
    /// gst-launch-1.0 videotestsrc ! video/x-raw,format=BGRx ! pipewiresink
    /// ```
    ///
    /// and the test is told the id that `pw-cli ls Node` shows for it:
    ///
    /// ```text
    /// CAST_PIPEWIRE_NODE=<id> cargo test -p cast-capture --features pipewire -- --ignored
    /// ```
    #[test]
    #[ignore = "needs a video node in PipeWire, named by CAST_PIPEWIRE_NODE"]
    fn frames_arrive_from_a_node_of_pipewire() {
        const PATIENCE: Duration = Duration::from_secs(5);
        let node = std::env::var("CAST_PIPEWIRE_NODE")
            .expect("CAST_PIPEWIRE_NODE is not set")
            .parse()
            .expect("CAST_PIPEWIRE_NODE is not a node id");
        let frames = Arc::new(Frames::new());
        let source = Source { remote: None, node };
        let _following =
            Following::start(source, Arc::clone(&frames), Instant::now(), None).unwrap();

        let mut last = None;
        for _ in 0..3 {
            let frame = match frames.take(PATIENCE).unwrap() {
                Captured::Frame(frame) => frame,
                other => panic!("expected a frame, got {other:?}"),
            };
            assert!(!frame.size().is_empty());
            // Time goes on from one frame to the next.
            assert!(last.is_none_or(|last| frame.pts() > last));
            last = Some(frame.pts());
        }
    }
}

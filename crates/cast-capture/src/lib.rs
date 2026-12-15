//! Screen capture: produces raw frames for the encoder.

pub mod backend;

use cast_frame::{Frame, FrameError};

/// A source of raw frames.
pub trait Capturer: Send {
    /// Blocks until the next frame is available and returns it.
    ///
    /// Returns `Ok(None)` once the source has ended; it will produce no more
    /// frames.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when the frame cannot be captured.
    fn next_frame(&mut self) -> Result<Option<Frame>, CaptureError>;
}

/// Reasons why capture can fail.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// The capturer was configured with values it cannot work with.
    #[error("invalid capture configuration: {0}")]
    InvalidConfig(&'static str),
    /// The captured pixels do not form a valid frame.
    #[error("the captured frame is invalid")]
    Frame(#[from] FrameError),
}

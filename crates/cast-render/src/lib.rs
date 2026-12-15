//! Presentation of decoded frames.

pub mod backend;

use cast_frame::Frame;

/// A surface that shows frames to the user.
pub trait Renderer: Send {
    /// Presents `frame`, replacing the one shown before.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the frame cannot be presented.
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError>;
}

/// Reasons why presentation can fail.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// The graphics backend reported a failure.
    #[error("the render backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

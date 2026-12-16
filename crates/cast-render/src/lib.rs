//! Presentation of decoded frames.

pub mod backend;

use cast_frame::Frame;

/// A surface that shows frames to the user.
///
/// A renderer is used on the thread that made it and stays there: a window
/// belongs to one thread, on most systems the first of the program.
pub trait Renderer {
    /// Presents `frame`, replacing the one shown before.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the frame cannot be presented.
    fn present(&mut self, frame: &Frame) -> Result<(), RenderError>;

    /// Lets the surface react to what the user and the system did to it
    /// since the last call, and says whether it is still open.
    ///
    /// It has to be called many times a second, also while no frame arrives:
    /// a window that nobody attends to stops answering, and the system takes
    /// its program for a hung one.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the surface fails.
    fn attend(&mut self) -> Result<SurfaceState, RenderError>;

    /// Shows `caption` next to the picture, in place of the one before: a
    /// line that says how the stream is doing.
    ///
    /// A surface with no place for a line of text shows none, and that is
    /// what a renderer does unless it says otherwise.
    ///
    /// # Errors
    ///
    /// Returns a [`RenderError`] when the surface fails.
    fn caption(&mut self, _caption: &str) -> Result<(), RenderError> {
        Ok(())
    }
}

/// What became of a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceState {
    /// It is there to show frames.
    Open,
    /// The user closed it. Every later call reports the same.
    Closed,
}

/// Reasons why presentation can fail.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// The graphics backend reported a failure.
    #[error("the render backend failed")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

//! Renderer that discards every frame.
//!
//! It lets a client pipeline run without a display, as tests and CI need.

use cast_frame::Frame;

use crate::{RenderError, Renderer, SurfaceState};

/// Accepts frames and shows nothing.
#[derive(Debug, Default)]
pub struct NullRenderer;

impl Renderer for NullRenderer {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }

    fn attend(&mut self) -> Result<SurfaceState, RenderError> {
        Ok(SurfaceState::Open)
    }
}

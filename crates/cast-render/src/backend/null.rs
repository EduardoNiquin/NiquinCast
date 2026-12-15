//! Renderer that discards every frame.
//!
//! It lets a client pipeline run without a display: in tests, CI and
//! benchmarks that measure everything up to presentation.

use cast_frame::Frame;

use crate::{RenderError, Renderer};

/// Accepts frames and shows nothing.
#[derive(Debug, Default)]
pub struct NullRenderer;

impl Renderer for NullRenderer {
    fn present(&mut self, _frame: &Frame) -> Result<(), RenderError> {
        Ok(())
    }
}

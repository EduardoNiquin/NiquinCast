//! A system that does not say when the frames of a window reach the
//! screen, as far as SDL lets a program ask.
//!
//! SDL draws with OpenGL or Vulkan there, and hands out nothing that keeps
//! the time of the frames it shows. Wayland has a protocol that does
//! (`wp_presentation`), which SDL does not use.

use sdl3::render::WindowCanvas;

use super::screen::Statistics;

/// None: frames are not numbered.
pub(super) const fn last_present(_canvas: &WindowCanvas) -> Option<u32> {
    None
}

/// None: nothing is said.
pub(super) const fn statistics(_canvas: &WindowCanvas) -> Option<Statistics> {
    None
}

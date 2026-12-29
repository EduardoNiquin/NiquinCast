//! A system that does not say when the frames of a window reach the
//! screen, as far as SDL lets a program ask.

use sdl3::render::WindowCanvas;

use super::screen::Screen;

/// Says nothing.
#[derive(Debug)]
pub(super) struct Feedback;

impl Feedback {
    /// Whether a picture that does not wait for the display is whole is not
    /// known.
    pub(super) const IS_ALWAYS_WHOLE: bool = false;

    pub(super) const fn of(_canvas: &WindowCanvas) -> Self {
        Self
    }

    pub(super) const fn before_present(&mut self) {}

    /// None: pictures are not numbered.
    pub(super) const fn last_present(&self, _canvas: &WindowCanvas) -> Option<u32> {
        None
    }

    pub(super) const fn tell(&mut self, _canvas: &WindowCanvas, _screen: &mut Screen) {}
}

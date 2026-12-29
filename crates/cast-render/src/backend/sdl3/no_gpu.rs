//! A system on which no decoder decodes onto the graphics card, so there is
//! no device to share and no picture on the card to show.

use cast_frame::{GpuDevice, GpuPicture, Size};
use sdl3::render::{Texture, WindowCanvas};

use crate::RenderError;

/// None: no decoder on this system decodes onto the graphics card.
pub(super) const fn device(_canvas: &WindowCanvas) -> Option<GpuDevice> {
    None
}

/// What is kept between two pictures that are copied into one texture:
/// nothing.
pub(super) struct Link;

impl Link {
    pub(super) const fn new() -> Self {
        Self
    }
}

/// Refuses: this system has no picture on the card, so nobody hands one to a
/// renderer.
pub(super) fn copy(
    _picture: &GpuPicture,
    _size: Size,
    _texture: &Texture,
    _link: &mut Link,
) -> Result<(), RenderError> {
    Err(RenderError::Backend(
        "a picture on the graphics card of this system cannot be shown".into(),
    ))
}

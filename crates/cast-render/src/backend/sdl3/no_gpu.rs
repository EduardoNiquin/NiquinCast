//! A system on which no decoder decodes onto the graphics card, so there is
//! no device to share and no picture on the card to show.

use cast_frame::{GpuDevice, GpuPicture, Size};
use sdl3::render::{Texture, WindowCanvas};

use crate::RenderError;

/// None: no decoder on this system decodes onto the graphics card.
pub(super) const fn device(_canvas: &WindowCanvas) -> Option<GpuDevice> {
    None
}

/// Refuses: what a picture on the card is on this system is made for an
/// encoder (ADR 0031), and no decoder hands one to a renderer.
pub(super) fn copy(
    _picture: &GpuPicture,
    _size: Size,
    _texture: &Texture,
) -> Result<(), RenderError> {
    Err(RenderError::Backend(
        "a picture on the graphics card of this system cannot be shown".into(),
    ))
}

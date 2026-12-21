//! A system on which no picture is held on the graphics card, so there is
//! no device to share and no such picture to show.

use cast_frame::{GpuDevice, GpuPicture, Size};
use sdl3::render::{Texture, WindowCanvas};

use crate::RenderError;

/// None: no decoder on this system decodes onto the graphics card.
pub(super) const fn device(_canvas: &WindowCanvas) -> Option<GpuDevice> {
    None
}

/// Never reached: no picture on the graphics card exists on this system.
pub(super) const fn copy(
    picture: &GpuPicture,
    _size: Size,
    _texture: &Texture,
) -> Result<(), RenderError> {
    match *picture {}
}

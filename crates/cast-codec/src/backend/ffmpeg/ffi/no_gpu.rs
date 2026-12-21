//! A system on which no decoder decodes onto the graphics card.

use std::ptr::NonNull;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::Error;

/// Never reached: there is no device on this system.
pub(super) const fn device_context(device: &GpuDevice) -> Result<NonNull<av::AVBufferRef>, Error> {
    match *device {}
}

/// None: a decoder on this system leaves every picture in memory.
#[allow(
    clippy::unnecessary_wraps,
    reason = "the same as on a system where reading a picture on the card can fail"
)]
pub(super) const fn picture(_frame: &av::AVFrame) -> Result<Option<GpuPicture>, Error> {
    Ok(None)
}

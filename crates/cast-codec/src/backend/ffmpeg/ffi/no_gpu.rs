//! A system on which no decoder decodes onto the graphics card.

use std::ptr::NonNull;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::Error;

/// Refuses: what a device is on this system is for an encoder (ADR 0031),
/// and no decoder here decodes onto one. The decoder decodes on the
/// processor instead.
pub(super) fn device_context(_device: &GpuDevice) -> Result<NonNull<av::AVBufferRef>, Error> {
    Err(Error {
        doing: "sharing the graphics card with a decoder",
        code: av::AVERROR(av::ENOSYS),
    })
}

/// None: a decoder on this system leaves every picture in memory.
#[allow(
    clippy::unnecessary_wraps,
    reason = "the same as on a system where reading a picture on the card can fail"
)]
pub(super) const fn picture(_frame: &av::AVFrame) -> Result<Option<GpuPicture>, Error> {
    Ok(None)
}

//! A system on which no encoder takes pictures on the graphics card yet.

use std::ptr::NonNull;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::Error;

/// The graphics card the encoders take pictures on. This system has none
/// yet.
#[derive(Debug, Clone)]
pub(crate) enum CardDevice {}

impl CardDevice {
    /// Fails: no encoder on this system takes pictures on the card.
    pub(crate) fn open() -> Result<Self, Error> {
        Err(Error {
            doing: "opening the graphics card for an encoder",
            code: av::AVERROR(av::ENOSYS),
        })
    }

    /// Never reached: there is no such device.
    pub(crate) const fn gpu_device(&self) -> GpuDevice {
        match *self {}
    }

    /// Never reached: there is no such device.
    pub(crate) const fn holds(&self, _picture: &GpuPicture) -> bool {
        match *self {}
    }
}

/// A picture on the card as the encoder takes it. This system has none.
pub(crate) enum CardPicture {}

impl CardPicture {
    /// Never reached: there is no device to make one on.
    pub(crate) const fn new(device: &CardDevice, _width: u32, _height: u32) -> Result<Self, Error> {
        match *device {}
    }

    /// Never reached: there is no such picture.
    pub(crate) const fn frames(&self) -> NonNull<av::AVBufferRef> {
        match *self {}
    }

    /// Never reached: there is no such picture.
    pub(crate) const fn fill(
        &mut self,
        _picture: &GpuPicture,
        _pts_micros: i64,
        _keyframe: bool,
    ) -> Result<(), Error> {
        match *self {}
    }

    /// Never reached: there is no such picture.
    pub(crate) const fn frame(&self) -> NonNull<av::AVFrame> {
        match *self {}
    }

    /// Never reached: there is no such picture.
    pub(crate) const fn clear(&mut self) {
        match *self {}
    }
}

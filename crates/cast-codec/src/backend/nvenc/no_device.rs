//! A system on which NVENC has no device to encode on yet: Windows, where
//! it will be a device of Direct3D 11 (M4).

use std::ffi::c_void;

use cast_frame::{GpuDevice, GpuPicture};

use super::session::CardResource;

/// The graphics card NVENC encodes on. This system has none yet.
#[derive(Debug, Clone)]
pub(crate) enum Device {}

impl Device {
    /// The type of device NVENC would be opened on: never reached.
    pub(super) const TYPE: u32 = 0;

    /// Fails: NVENC encodes on no device of this system yet.
    pub(crate) fn open() -> Result<Self, DeviceError> {
        Err(DeviceError)
    }

    /// Never reached: there is no such device.
    pub(crate) const fn gpu_device(&self) -> GpuDevice {
        match *self {}
    }

    /// Never reached: there is no such device.
    pub(crate) const fn holds(&self, _picture: &GpuPicture) -> bool {
        match *self {}
    }

    /// Never reached: there is no such device.
    pub(super) const fn handle(&self) -> *mut c_void {
        match *self {}
    }

    /// Never reached: there is no such device.
    pub(super) const fn current(&self) -> Current {
        match *self {}
    }

    /// Nothing: no picture on the card is taken on this system.
    pub(super) const fn resource_of(_picture: &GpuPicture) -> Option<CardResource> {
        None
    }
}

/// What would keep the device current on a thread: never made.
pub(super) enum Current {}

/// Why the card could not be opened: it never can, on this system yet.
#[derive(Debug, thiserror::Error)]
#[error("NVENC encodes on no device of this system yet")]
pub(crate) struct DeviceError;

//! A system on which NVENC has no device to encode on yet: Windows, where
//! it will be a device of Direct3D 11 (M4).

use std::ffi::c_void;
use std::ptr;

use cast_frame::{GpuDevice, GpuPicture, Size};

use super::session::CardResource;

/// The type of device NVENC would be opened on: none.
pub(super) const DEVICE_TYPE: u32 = 0;

/// The graphics card NVENC encodes on. None is ever made on this system:
/// [`open`](Self::open) fails.
#[derive(Debug, Clone)]
pub(crate) struct Device {
    _never_made: (),
}

#[allow(
    clippy::unused_self,
    reason = "the same functions as the device of Linux, which needs what it is given"
)]
impl Device {
    /// Fails: NVENC encodes on no device of this system yet.
    pub(crate) const fn open() -> Result<Self, DeviceError> {
        Err(DeviceError)
    }

    /// Never called: no device is made.
    pub(crate) fn gpu_device(&self) -> GpuDevice {
        unreachable!("no device for NVENC is made on this system")
    }

    /// Whether `picture` is on this device: never.
    pub(crate) const fn holds(&self, _picture: &GpuPicture) -> bool {
        false
    }

    /// Nothing: no device is made.
    pub(super) const fn handle(&self) -> *mut c_void {
        ptr::null_mut()
    }

    /// Nothing to make current.
    pub(super) const fn current(&self) -> Current {
        Current
    }
}

/// Nothing: no picture on the card is taken on this system.
pub(super) const fn resource_of(_picture: &GpuPicture) -> Option<CardResource> {
    None
}

/// Fails: there is no picture on the card to read.
pub(super) const fn read(
    _device: &Device,
    _picture: &GpuPicture,
    _size: Size,
    _to: &mut Vec<u8>,
) -> Result<(), DeviceError> {
    Err(DeviceError)
}

/// What keeps the device current on a thread: nothing, as there is none.
pub(super) struct Current;

/// Why the card could not be opened: it never can, on this system yet.
#[derive(Debug, thiserror::Error)]
#[error("NVENC encodes on no device of this system yet")]
pub(crate) struct DeviceError;

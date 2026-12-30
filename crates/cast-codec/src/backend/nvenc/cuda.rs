//! The graphics card of Linux, as NVENC encodes on it: a context of CUDA,
//! and pictures in memory of it (ADR 0031, ADR 0036).

use std::ptr;

use cast_frame::{GpuLayout, GpuPicture, Size};

use super::api;
use super::session::CardResource;

pub(crate) use super::super::cuda::{Device, DeviceError};

/// The type of device NVENC is opened on.
pub(super) const DEVICE_TYPE: u32 = api::DEVICE_TYPE_CUDA;

/// What NVENC registers to read `picture`: memory of CUDA. None for a
/// picture whose pixels lie as no capturer lays them.
pub(super) fn resource_of(picture: &GpuPicture) -> Option<CardResource> {
    let format = match picture.layout() {
        // Rows of red, green, blue and a byte of nothing, which NVENC calls
        // ABGR, a word of four with red in its lowest byte.
        GpuLayout::Rgbx => api::BUFFER_FORMAT_ABGR,
        // What a decoder makes: no host streams that.
        GpuLayout::Nv12 { .. } => return None,
    };
    let pointer = usize::try_from(picture.address()).ok()?;
    Some(CardResource {
        kind: api::RESOURCE_TYPE_CUDA_DEVICE_POINTER,
        resource: ptr::with_exposed_provenance_mut(pointer),
        pitch: u32::try_from(picture.pitch()).ok()?,
        format,
    })
}

/// Copies the pixels of `picture`, one of `size` in memory of `device`, into
/// `to`, one row after the other: red first, four bytes each.
pub(super) fn read(
    device: &Device,
    picture: &GpuPicture,
    size: Size,
    to: &mut Vec<u8>,
) -> Result<(), DeviceError> {
    let [row, rows] = [size.width * 4, size.height].map(|n| usize::try_from(n).unwrap_or(0));
    to.resize(row * rows, 0);
    device.read(picture.address(), picture.pitch(), rows, to)
}

/// A picture on the card of `device` that holds `rgbx`: `height` rows of
/// `width` pixels, four bytes each, one row after the other. What a
/// capturer would have copied there, for the tests of the encoder.
#[cfg(test)]
#[allow(
    unsafe_code,
    reason = "the memory of the card is reached only through the CUDA driver"
)]
pub(super) fn uploaded(device: &Device, width: usize, height: usize, rgbx: &[u8]) -> GpuPicture {
    use std::ffi::c_uint;
    use std::sync::OnceLock;

    use super::super::cuda::{Copy2d, CuResult, MEMORY_DEVICE, MEMORY_HOST};

    /// Memory of the card, freed when this goes.
    struct Memory {
        address: u64,
        free: unsafe extern "C" fn(u64) -> CuResult,
    }
    impl Drop for Memory {
        fn drop(&mut self) {
            // SAFETY: the memory was allocated below and is freed once.
            unsafe { (self.free)(self.address) };
        }
    }
    // SAFETY: memory of the card may be freed from any thread.
    unsafe impl Send for Memory {}
    // SAFETY: as above.
    unsafe impl Sync for Memory {}

    static LIBRARY: OnceLock<libloading::Library> = OnceLock::new();
    // SAFETY: as in `Driver::load`; kept for good, as the driver is.
    let library =
        LIBRARY.get_or_init(|| unsafe { libloading::Library::new("libcuda.so.1") }.unwrap());
    // SAFETY: the functions of the driver, with the signatures `cuda.h`
    // gives them.
    let (allocate, copy, free) = unsafe {
        (
            *library
                .get::<unsafe extern "C" fn(*mut u64, *mut usize, usize, usize, c_uint) -> CuResult>(
                    b"cuMemAllocPitch_v2\0",
                )
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(*const Copy2d) -> CuResult>(b"cuMemcpy2D_v2\0")
                .unwrap(),
            *library
                .get::<unsafe extern "C" fn(u64) -> CuResult>(b"cuMemFree_v2\0")
                .unwrap(),
        )
    };
    let row = width * 4;
    let (mut address, mut pitch) = (0, 0);
    let _current = device.current();
    // SAFETY: the context is current on this thread, for the memory to be of
    // it and the copy to reach it.
    unsafe {
        assert_eq!(
            allocate(&raw mut address, &raw mut pitch, row, height, 16),
            0
        );
        let copy_in = Copy2d {
            src_memory_type: MEMORY_HOST,
            src_host: rgbx.as_ptr().cast(),
            src_pitch: row,
            dst_memory_type: MEMORY_DEVICE,
            dst_device: address,
            dst_pitch: pitch,
            width_in_bytes: row,
            height,
            ..Copy2d::default()
        };
        assert_eq!(copy(&raw const copy_in), 0);
    }
    let memory = Memory { address, free };
    GpuPicture::new(
        device.gpu_device(),
        GpuLayout::Rgbx,
        address,
        pitch,
        Box::new(memory),
    )
}

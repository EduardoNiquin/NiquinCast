//! Decoding on the graphics card of Windows, through Direct3D 11.
//!
//! The decoder is given the device of the renderer, and decodes into
//! textures of its own on it. A picture leaves the decoder as a slice of
//! those textures, which stays the picture's until it is dropped.

use std::ffi::c_int;
use std::ptr::NonNull;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::core::Interface;

use super::{Error, OwnedFrame, check, out_of_memory};

/// A device context of FFmpeg's for `device`, for a decoder to own.
pub(super) fn device_context(device: &GpuDevice) -> Result<NonNull<av::AVBufferRef>, Error> {
    let doing = "sharing the graphics card with the decoder";
    // SAFETY: allocates a context of a type FFmpeg knows, and returns null
    // when it cannot.
    let made = unsafe { av::av_hwdevice_ctx_alloc(av::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA) };
    let buffer = OwnedBuffer(out_of_memory(doing, made)?);
    // SAFETY: the buffer holds a device context of Direct3D 11, which
    // nothing else holds yet and which is not initialized, which is when
    // its fields are the caller's to set.
    unsafe {
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "the buffer's bytes are a device context, which FFmpeg allocated as one"
        )]
        let context = &mut *(*buffer.0.as_ptr()).data.cast::<av::AVHWDeviceContext>();
        let direct3d = &mut *context.hwctx.cast::<av::AVD3D11VADeviceContext>();
        // FFmpeg releases the device when the context goes, whether or
        // not it was initialized: it is given a reference of its own. The
        // rest it finds from the device, and it locks its own calls.
        direct3d.device = device.device().clone().into_raw().cast();
    }
    // SAFETY: the context is allocated and filled in.
    check(doing, unsafe {
        av::av_hwdevice_ctx_init(buffer.0.as_ptr())
    })?;
    Ok(buffer.give_up())
}

/// The picture `frame` holds on the graphics card, if it holds one there.
pub(super) fn picture(frame: &av::AVFrame) -> Result<Option<GpuPicture>, Error> {
    if frame.format != av::AVPixelFormat::AV_PIX_FMT_D3D11 as c_int {
        return Ok(None);
    }
    // The texture, and as a number the slice of it that the picture is in.
    let raw = frame.data[0].cast();
    let slice = u32::try_from(frame.data[1].addr()).map_err(|_| Error {
        doing: "reading where a picture is on the graphics card",
        code: av::AVERROR(av::EINVAL),
    })?;
    // SAFETY: a frame of this format holds a texture of Direct3D 11 in its
    // first place, alive while the frame is. The clone is a reference of
    // its own.
    let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }
        .ok_or(Error {
            doing: "reading where a picture is on the graphics card",
            code: av::AVERROR(av::EINVAL),
        })?
        .clone();
    // The decoder writes no other picture to the slice while a reference
    // to this one is held.
    // SAFETY: the frame holds a picture, which the clone refers to as well.
    let clone = unsafe { av::av_frame_clone(frame) };
    let held = Held {
        _frame: OwnedFrame(out_of_memory("keeping a picture", clone)?),
    };
    Ok(Some(GpuPicture::new(texture, slice, Box::new(held))))
}

/// A reference to a buffer of FFmpeg's, given up when it is dropped.
struct OwnedBuffer(NonNull<av::AVBufferRef>);

impl OwnedBuffer {
    /// The reference, for whoever takes it over.
    fn give_up(self) -> NonNull<av::AVBufferRef> {
        let reference = self.0;
        std::mem::forget(self);
        reference
    }
}

impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        let mut reference = self.0.as_ptr();
        // SAFETY: the reference is FFmpeg's and nothing else holds it.
        unsafe { av::av_buffer_unref(&raw mut reference) };
    }
}

/// A frame kept only so that its picture stays where it is, until it is
/// dropped.
struct Held {
    _frame: OwnedFrame,
}

// SAFETY: nothing reads or writes the frame through this, which only frees
// it, and FFmpeg counts the references to a picture atomically, so it may
// be freed on any thread.
unsafe impl Send for Held {}
// SAFETY: as above: there is nothing to share.
unsafe impl Sync for Held {}

//! Pictures as an encoder takes them, and the bytes of the frames it makes.

#![allow(
    unsafe_code,
    reason = "every function in this module calls into Media Foundation or Direct3D"
)]

use std::slice;

use cast_frame::{Frame, FrameBuffer, GpuDevice, GpuPicture, Size};
use windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::{IMF2DBuffer, IMFMediaBuffer, IMFSample};
use windows::core::Interface;

use super::call::{CallError, called};
use super::library::Library;
use super::nv12;
use super::transform::MftError;

/// The pictures an encoder takes.
pub(super) struct Pictures {
    pub(super) library: &'static Library,
    /// The card they may be on, which is the one it encodes on. None for an
    /// encoder that works in software.
    pub(super) device: Option<GpuDevice>,
    pub(super) size: Size,
}

impl Pictures {
    /// The picture that `frame` holds, as the encoder takes it.
    pub(super) fn buffer_of(&self, frame: &Frame) -> Result<IMFMediaBuffer, MftError> {
        if frame.size() != self.size {
            return Err(MftError::Unsupported("a picture of another size"));
        }
        match frame.buffer() {
            FrameBuffer::Cpu(pixels) => {
                let len = nv12::len_of(self.size)
                    .ok_or(MftError::Unsupported("a picture of odd width or height"))?;
                let buffer = self.library.memory(len)?;
                with_bytes(&buffer, |bytes| {
                    nv12::convert(pixels, self.size, bytes);
                })?;
                // SAFETY: a call on an object that is alive, which has as
                // many bytes, all written.
                called("IMFMediaBuffer::SetCurrentLength", unsafe {
                    buffer.SetCurrentLength(len)
                })?;
                Ok(buffer)
            }
            FrameBuffer::Gpu(picture) => self.surface_of(picture),
            FrameBuffer::Yuv420(_) => Err(MftError::Unsupported(
                "the encoder takes packed pixels, or pictures on its own card",
            )),
        }
    }

    /// The picture on the card that `picture` is, which has to be on the
    /// encoder's own and of the size of its stream.
    fn surface_of(&self, picture: &GpuPicture) -> Result<IMFMediaBuffer, MftError> {
        let texture = picture.texture();
        // SAFETY: a call on an object that is alive.
        let on = called("ID3D11Texture2D::GetDevice", unsafe { texture.GetDevice() })?;
        if self.device.as_ref().is_none_or(|own| *own.device() != on) {
            return Err(MftError::Unsupported(
                "a picture on another card than the encoder's",
            ));
        }
        let mut description = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: as above; the description is written where it is asked
        // for.
        unsafe { texture.GetDesc(&raw mut description) };
        if description.Format != DXGI_FORMAT_NV12 || picture.slice() >= description.ArraySize {
            return Err(MftError::Unsupported(
                "a picture on the card that is not NV12",
            ));
        }
        // An encoder is told the size of its pictures once, and reads
        // textures by it: from one that is larger it may read other rows.
        if Size::new(description.Width, description.Height) != self.size {
            return Err(MftError::Unsupported(
                "a picture in a texture larger than it",
            ));
        }
        let buffer = self.library.surface(texture, picture.slice())?;
        // A buffer that is a texture begins with a length of zero, which
        // some encoders take for an empty picture.
        let flat: IMF2DBuffer = called("QueryInterface(IMF2DBuffer)", buffer.cast())?;
        // SAFETY: calls on objects that are alive.
        unsafe {
            let len = called(
                "IMF2DBuffer::GetContiguousLength",
                flat.GetContiguousLength(),
            )?;
            called(
                "IMFMediaBuffer::SetCurrentLength",
                buffer.SetCurrentLength(len),
            )?;
        }
        Ok(buffer)
    }
}

/// The bytes of all that `sample` holds.
pub(super) fn bytes_of(sample: &IMFSample) -> Result<Vec<u8>, MftError> {
    // SAFETY: a call on an object that is alive.
    let buffer = called("IMFSample::ConvertToContiguousBuffer", unsafe {
        sample.ConvertToContiguousBuffer()
    })?;
    // SAFETY: as above.
    let len = called("IMFMediaBuffer::GetCurrentLength", unsafe {
        buffer.GetCurrentLength()
    })?;
    let mut data = with_bytes(&buffer, |bytes| bytes.to_vec())?;
    data.truncate(usize::try_from(len).unwrap_or(usize::MAX));
    if data.is_empty() {
        return Err(MftError::Empty);
    }
    Ok(data)
}

/// Hands `with` the memory of `buffer`, all there is of it.
fn with_bytes<T>(
    buffer: &IMFMediaBuffer,
    with: impl FnOnce(&mut [u8]) -> T,
) -> Result<T, CallError> {
    let mut start = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: a call on an object that is alive, which writes where its
    // memory is and how long.
    called("IMFMediaBuffer::Lock", unsafe {
        buffer.Lock(&raw mut start, Some(&raw mut len), None)
    })?;
    let bytes = if start.is_null() {
        &mut [][..]
    } else {
        // SAFETY: the buffer says that this many bytes are there. They are
        // this side's alone until it is unlocked below: the buffer is
        // either not yet given to anybody or was given over by the encoder.
        unsafe { slice::from_raw_parts_mut(start, usize::try_from(len).unwrap_or(0)) }
    };
    let made = with(bytes);
    // SAFETY: the buffer was locked above, once, and `bytes` is not used
    // any more.
    called("IMFMediaBuffer::Unlock", unsafe { buffer.Unlock() })?;
    Ok(made)
}

//! Pictures as an encoder takes them, and the bytes of the frames it makes.

#![allow(
    unsafe_code,
    reason = "every function in this module calls into Media Foundation or Direct3D"
)]

use std::slice;

use cast_frame::{CpuBuffer, Frame, FrameBuffer, GpuDevice, GpuPicture, PixelFormat, Size};
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::{IMF2DBuffer, IMFMediaBuffer, IMFSample};
use windows::core::Interface;

use super::call::{CallError, called};
use super::library::Library;
use super::nv12;
use super::scaler::Scaler;
use super::transform::MftError;
use crate::backend::fitting::{Order, Shrinker};

/// The pictures an encoder takes.
pub(super) struct Pictures {
    library: &'static Library,
    /// The card they may be on, which is the one it encodes on. None for an
    /// encoder that works in software.
    device: Option<GpuDevice>,
    /// The size of those that come.
    from: Size,
    /// The size of those it takes, no larger.
    size: Size,
    /// What makes them fit, once one came: in memory, and on the card.
    shrinker: Option<Shrinker>,
    scaler: Option<Scaler>,
}

impl Pictures {
    /// Pictures of `size` for an encoder that takes them as they are.
    pub(super) const fn new(
        library: &'static Library,
        device: Option<GpuDevice>,
        size: Size,
    ) -> Self {
        Self {
            library,
            device,
            from: size,
            size,
            shrinker: None,
            scaler: None,
        }
    }

    /// The card they may be on.
    pub(super) const fn device(&self) -> Option<&GpuDevice> {
        self.device.as_ref()
    }

    /// The size of those the encoder takes.
    pub(super) const fn size(&self) -> Size {
        self.size
    }

    /// Has them made as large as `size` from now on.
    pub(super) fn make_fit(&mut self, size: Size) {
        if size != self.from {
            let from = self.from;
            tracing::info!(?from, to = ?size, "the picture is larger than the card encodes: it is made smaller");
        }
        self.size = size;
    }

    /// The picture that `frame` holds, as the encoder takes it.
    pub(super) fn buffer_of(&mut self, frame: &Frame) -> Result<IMFMediaBuffer, MftError> {
        if frame.size() != self.from {
            return Err(MftError::Unsupported("a picture of another size"));
        }
        match frame.buffer() {
            FrameBuffer::Cpu(pixels) if self.from == self.size => self.converted(pixels),
            FrameBuffer::Cpu(pixels) => {
                let (from, to) = (self.from, self.size);
                let shrinker = self.shrinker.get_or_insert_with(|| Shrinker::new(from, to));
                let smaller = shrinker
                    .shrink(pixels.data(), pixels.stride(), Order::BlueFirst)
                    .and_then(|smaller| {
                        Frame::from_packed(to, PixelFormat::Bgrx8, smaller, frame.pts()).ok()
                    });
                match smaller.as_ref().map(Frame::buffer) {
                    Some(FrameBuffer::Cpu(pixels)) => self.converted(pixels),
                    _ => Err(MftError::Unsupported(
                        "a picture with fewer pixels than its size says",
                    )),
                }
            }
            FrameBuffer::Gpu(picture) => {
                let device = self.check(picture)?;
                if self.from == self.size {
                    return self.surface(picture.texture(), picture.slice());
                }
                let scaler = match &mut self.scaler {
                    Some(scaler) => scaler,
                    none => none.insert(Scaler::new(&device, self.from, self.size)?),
                };
                let smaller = scaler.scale(picture)?.clone();
                self.surface(&smaller, 0)
            }
            FrameBuffer::Yuv420(_) => Err(MftError::Unsupported(
                "the encoder takes packed pixels, or pictures on its own card",
            )),
        }
    }

    /// `pixels`, of the size the encoder takes, turned into NV12.
    fn converted(&self, pixels: &CpuBuffer) -> Result<IMFMediaBuffer, MftError> {
        let len = nv12::len_of(self.size)
            .ok_or(MftError::Unsupported("a picture of odd width or height"))?;
        let buffer = self.library.memory(len)?;
        with_bytes(&buffer, |bytes| {
            nv12::convert(pixels, self.size, bytes);
        })?;
        // SAFETY: a call on an object that is alive, which has as many bytes,
        // all written.
        called("IMFMediaBuffer::SetCurrentLength", unsafe {
            buffer.SetCurrentLength(len)
        })?;
        Ok(buffer)
    }

    /// Fails unless `picture` is on the encoder's own card, which it returns,
    /// and of the size of those that come.
    fn check(&self, picture: &GpuPicture) -> Result<GpuDevice, MftError> {
        let texture = picture.texture();
        // SAFETY: a call on an object that is alive.
        let on = called("ID3D11Texture2D::GetDevice", unsafe { texture.GetDevice() })?;
        let own = self.device.as_ref().filter(|own| *own.device() == on);
        let own = own.ok_or(MftError::Unsupported(
            "a picture on another card than the encoder's",
        ))?;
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
        if Size::new(description.Width, description.Height) != self.from {
            return Err(MftError::Unsupported(
                "a picture in a texture larger than it",
            ));
        }
        Ok(own.clone())
    }

    /// The picture in `slice` of `texture`, which has the size the encoder
    /// takes.
    fn surface(&self, texture: &ID3D11Texture2D, slice: u32) -> Result<IMFMediaBuffer, MftError> {
        let buffer = self.library.surface(texture, slice)?;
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

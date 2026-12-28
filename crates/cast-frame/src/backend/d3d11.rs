//! Pictures on the graphics card of Windows: textures of Direct3D 11.

use std::fmt;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

/// The graphics card on which pictures are decoded and shown: a device of
/// Direct3D 11.
///
/// A renderer hands out the device it draws with, and a decoder that
/// decodes on it makes pictures the renderer shows without their leaving
/// the card.
#[derive(Clone)]
pub struct GpuDevice {
    device: ID3D11Device,
}

impl GpuDevice {
    /// Wraps `device`, which has to be safe to use from several threads at
    /// once: made without `D3D11_CREATE_DEVICE_SINGLETHREADED`, and with its
    /// immediate context protected for it (`ID3D11Multithread`). A decoder
    /// works on a thread of its own.
    #[must_use]
    pub const fn new(device: ID3D11Device) -> Self {
        Self { device }
    }

    /// The device.
    #[must_use]
    pub const fn device(&self) -> &ID3D11Device {
        &self.device
    }
}

impl fmt::Debug for GpuDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuDevice").finish_non_exhaustive()
    }
}

/// A picture held on the graphics card: one slice of an array of NV12
/// textures of Direct3D 11, as a decoder of video makes it, or a capturer
/// for an encoder.
///
/// NV12 is the layout of [`Yuv420Buffer`](crate::Yuv420Buffer) with the two
/// planes of chroma woven into one. The textures may be larger than the
/// picture, which starts at their top left corner.
pub struct GpuPicture {
    texture: ID3D11Texture2D,
    slice: u32,
    /// Keeps the slice for this picture: nothing is written to it while
    /// this lives.
    _owner: Box<dyn Send + Sync>,
}

impl GpuPicture {
    /// The picture in `slice` of `texture`, which stays there for as long
    /// as `owner` lives.
    #[must_use]
    pub fn new(texture: ID3D11Texture2D, slice: u32, owner: Box<dyn Send + Sync>) -> Self {
        Self {
            texture,
            slice,
            _owner: owner,
        }
    }

    /// The array of textures the picture is in.
    #[must_use]
    pub const fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// The slice of the array that holds the picture.
    #[must_use]
    pub const fn slice(&self) -> u32 {
        self.slice
    }
}

impl fmt::Debug for GpuPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuPicture")
            .field("slice", &self.slice)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        D3D11CreateDevice,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

    use super::*;
    use crate::{Frame, FrameBuffer, FrameError, Size};

    /// An array of two NV12 textures of 64 by 64 pixels, on the graphics
    /// card that Windows draws with in software, which every machine has.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn texture() -> ID3D11Texture2D {
        let mut device = None;
        // SAFETY: asks for a device with no adapter, no software module
        // and no context; the device is written where it is asked for.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                None,
            )
        }
        .unwrap();
        let device: ID3D11Device = device.unwrap();

        let description = D3D11_TEXTURE2D_DESC {
            Width: 64,
            Height: 64,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: the description lives through the call, no initial data
        // is given, and the texture is written where it is asked for.
        unsafe { device.CreateTexture2D(&raw const description, None, Some(&raw mut texture)) }
            .unwrap();
        texture.unwrap()
    }

    /// Says when it is dropped.
    struct Owner(Arc<AtomicBool>);

    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_frame_on_the_graphics_card_keeps_its_slice_until_it_is_dropped() {
        let dropped = Arc::new(AtomicBool::new(false));
        let owner = Box::new(Owner(Arc::clone(&dropped)));
        let picture = GpuPicture::new(texture(), 1, owner);

        let frame = Frame::from_gpu(Size::new(64, 48), picture, Duration::ZERO).unwrap();

        let FrameBuffer::Gpu(picture) = frame.buffer() else {
            panic!("a picture on the graphics card came back as something else");
        };
        assert_eq!(picture.slice(), 1);
        assert_eq!(frame.size(), Size::new(64, 48));
        assert!(!dropped.load(Ordering::SeqCst));
        drop(frame);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn a_frame_on_the_graphics_card_cannot_be_empty() {
        let picture = GpuPicture::new(texture(), 0, Box::new(()));

        let refused = Frame::from_gpu(Size::new(0, 48), picture, Duration::ZERO);

        assert!(matches!(refused, Err(FrameError::EmptySize)));
    }
}

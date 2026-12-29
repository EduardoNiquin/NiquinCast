//! Pictures on the graphics card of Windows, for SDL's renderer that draws
//! with Direct3D 11: the one it picks there.
//!
//! A decoder decodes on the device of the renderer, into textures of its
//! own. A picture is copied from there into the texture of the window,
//! which the card does without the processor.

use std::ptr;

use cast_frame::{GpuDevice, GpuPicture, Size};
use sdl3::render::{Texture, WindowCanvas};
use sdl3::sys::properties::SDL_GetPointerProperty;
use sdl3::sys::render::{
    SDL_GetRendererProperties, SDL_GetTextureProperties, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
    SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows::core::{Interface, PCWSTR};

use super::backend;
use crate::RenderError;

/// Keeps the library `device` is made of loaded for as long as the process
/// runs. SDL loads it for its window and unloads it when the window is
/// gone, and whoever was handed the device may let go of it after that: a
/// call into a library that is no longer there.
#[allow(unsafe_code, reason = "Windows is reached only through unsafe calls")]
fn keep_loaded(device: &ID3D11Device) -> windows::core::Result<()> {
    let within = ptr::from_ref(device.vtable()).cast();
    let mut library = HMODULE::default();
    // SAFETY: with these flags the name is not read: it is an address in
    // the library, here that of the methods of a device that is alive. The
    // handle is written where it is asked for.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            PCWSTR(within),
            &raw mut library,
        )
    }
}

/// The device SDL draws with, protected for use from several threads.
/// None when SDL draws with something else than Direct3D 11.
#[allow(
    unsafe_code,
    reason = "SDL hands out its device as a raw pointer, and Direct3D is reached through unsafe calls"
)]
pub(super) fn device(canvas: &WindowCanvas) -> Option<GpuDevice> {
    // SAFETY: the renderer lives as long as its canvas. Its properties are
    // SDL's to keep.
    let properties = unsafe { SDL_GetRendererProperties(canvas.raw()) };
    // SAFETY: reads a property by its name, which ends with a zero. A
    // renderer that does not draw with Direct3D 11 has none: null.
    let raw = unsafe {
        SDL_GetPointerProperty(
            properties,
            SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
            ptr::null_mut(),
        )
    };
    // SAFETY: what SDL keeps under this name is a device of Direct3D 11,
    // alive while its renderer is. The clone is a reference of its own.
    let device = unsafe { ID3D11Device::from_raw_borrowed(&raw) }?.clone();
    keep_loaded(&device).ok()?;

    // SDL made the device for several threads when it was told to
    // (`SDL_RENDER_DIRECT3D_THREADSAFE`). The context it draws with is the
    // one a decoder works with: protected, each of its calls waits for one
    // that another thread is making.
    // SAFETY: a call on a device that is alive.
    let context = unsafe { device.GetImmediateContext() }.ok()?;
    let protection: ID3D11Multithread = context.cast().ok()?;
    // SAFETY: a call on a context that is alive. It says whether the
    // context was protected before, which does not matter.
    let _was_protected = unsafe { protection.SetMultithreadProtected(true) };
    Some(GpuDevice::new(device))
}

/// What is kept between two pictures that are copied into one texture:
/// nothing, on this system.
pub(super) struct Link;

impl Link {
    pub(super) const fn new() -> Self {
        Self
    }
}

/// Copies the picture of `size` that `picture` holds into `texture`, an
/// NV12 texture that SDL made on the same device.
#[allow(
    unsafe_code,
    reason = "SDL hands out its texture as a raw pointer, and Direct3D is reached through unsafe calls"
)]
pub(super) fn copy(
    picture: &GpuPicture,
    size: Size,
    texture: &Texture,
    _link: &mut Link,
) -> Result<(), RenderError> {
    // SAFETY: the texture is alive while it is borrowed. Its properties
    // are SDL's to keep.
    let properties = unsafe { SDL_GetTextureProperties(texture.raw()) };
    // SAFETY: reads a property by its name, which ends with a zero.
    let raw = unsafe {
        SDL_GetPointerProperty(
            properties,
            SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
            ptr::null_mut(),
        )
    };
    // SAFETY: what SDL keeps under this name is a texture of Direct3D 11,
    // alive while the texture of SDL is, which is borrowed.
    let target = unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }.ok_or(Refusal::NotDirect3D)?;
    let source = picture.texture();

    // SAFETY: calls on textures that are alive.
    let device = unsafe { target.GetDevice() }.map_err(backend)?;
    // SAFETY: as above.
    if unsafe { source.GetDevice() }.map_err(backend)? != device {
        return Err(Refusal::AnotherDevice.into());
    }
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the description is written where it is asked for.
    unsafe { source.GetDesc(&raw mut description) };
    // NV12 is copied in squares of two by two pixels. The textures of a
    // decoder are larger than their pictures, and SDL rounds its own up.
    let (right, bottom) = (even(size.width), even(size.height));
    let fits = description.Format == DXGI_FORMAT_NV12
        && picture.slice() < description.ArraySize
        && right <= description.Width
        && bottom <= description.Height;
    if !fits {
        return Err(Refusal::Layout.into());
    }

    let region = D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right,
        bottom,
        back: 1,
    };
    // SAFETY: a call on a device that is alive.
    let context = unsafe { device.GetImmediateContext() }.map_err(backend)?;
    // SAFETY: both textures are on this device and NV12, the region lies
    // within the source, as checked, and within the target, which SDL made
    // as large as the picture rounded up to even. The region lives through
    // the call. The card does the copy after whatever it was asked before
    // on this context, including the decoding of the picture.
    unsafe {
        context.CopySubresourceRegion(
            target,
            0,
            0,
            0,
            0,
            source,
            picture.slice(),
            Some(&raw const region),
        );
    }
    Ok(())
}

/// `length` rounded up to the next even number.
const fn even(length: u32) -> u32 {
    length.saturating_add(1) & !1
}

/// Why a picture on the graphics card cannot be shown.
#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("the window does not draw with Direct3D 11")]
    NotDirect3D,
    #[error("the picture is on another device than the window's")]
    AnotherDevice,
    #[error("the picture is not in NV12, or not where its texture says")]
    Layout,
}

impl From<Refusal> for RenderError {
    fn from(refusal: Refusal) -> Self {
        backend(refusal)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{MutexGuard, PoisonError};
    use std::time::Duration;

    use cast_frame::Frame;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
        D3D11CreateDevice,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    use super::super::tests::{PLAIN, SDL};
    use super::super::{Opening, Pacing, Sdl3Renderer};
    use super::*;
    use crate::Renderer;

    /// Sides of the pictures, in pixels.
    const SIDE: u32 = 64;

    /// A colour as a video stream holds it: brightness, then the blue and
    /// the red difference of chroma.
    type Yuv = [u8; 3];

    const BLACK: Yuv = [16, 128, 128];
    const QUARTERS: [Yuv; 4] = [
        [41, 240, 110],
        [145, 54, 34],
        [81, 90, 240],
        [235, 128, 128],
    ];

    /// A window that draws with Direct3D 11, on the card that draws in
    /// software, which every machine has. It waits for the display, as a
    /// client's window does unless it is told otherwise.
    struct Window {
        renderer: Sdl3Renderer,
        /// Keeps the other tests away from SDL, until SDL has shut down.
        _alone: MutexGuard<'static, ()>,
    }

    impl Window {
        fn open() -> Self {
            let alone = SDL.lock().unwrap_or_else(PoisonError::into_inner);
            sdl3::hint::set("SDL_VIDEO_DRIVER", "windows");
            sdl3::hint::set("SDL_RENDER_DRIVER", "direct3d11");
            sdl3::hint::set("SDL_RENDER_DIRECT3D11_WARP", "1");
            Self {
                renderer: Sdl3Renderer::open_with_size(
                    "test",
                    Size::new(SIDE, SIDE),
                    Opening {
                        pacing: Pacing::Display,
                        ..PLAIN
                    },
                )
                .unwrap(),
                _alone: alone,
            }
        }

        fn device(&self) -> ID3D11Device {
            self.renderer.gpu_device().unwrap().device().clone()
        }

        /// What the texture of the window holds, as NV12.
        #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
        fn shown(&self) -> Vec<u8> {
            let picture = self.renderer.picture.as_ref().unwrap();
            // SAFETY: as in `copy`.
            let properties = unsafe { SDL_GetTextureProperties(picture.texture.raw()) };
            // SAFETY: as in `copy`.
            let raw = unsafe {
                SDL_GetPointerProperty(
                    properties,
                    SDL_PROP_TEXTURE_D3D11_TEXTURE_POINTER,
                    ptr::null_mut(),
                )
            };
            // SAFETY: as in `copy`.
            let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }.unwrap();
            read(&self.device(), texture)
        }
    }

    /// An array of NV12 textures on `device`, a picture in each slice.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn textures(device: &ID3D11Device, slices: &[Vec<u8>]) -> ID3D11Texture2D {
        let description = D3D11_TEXTURE2D_DESC {
            Width: SIDE,
            Height: SIDE,
            MipLevels: 1,
            ArraySize: u32::try_from(slices.len()).unwrap(),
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
        let contents: Vec<D3D11_SUBRESOURCE_DATA> = slices
            .iter()
            .map(|slice| D3D11_SUBRESOURCE_DATA {
                pSysMem: slice.as_ptr().cast(),
                SysMemPitch: SIDE,
                SysMemSlicePitch: 0,
            })
            .collect();
        let mut texture = None;
        // SAFETY: the description and every slice it is filled from live
        // through the call, and each slice holds the two planes of a
        // picture of its size. The texture is written where it is asked.
        unsafe {
            device.CreateTexture2D(
                &raw const description,
                Some(contents.as_ptr()),
                Some(&raw mut texture),
            )
        }
        .unwrap();
        texture.unwrap()
    }

    /// The first slice of `texture`, read back to memory as NV12: rows of
    /// brightness, then rows of the two colours woven together.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn read(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Vec<u8> {
        let mut description = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the description is written where it is asked for.
        unsafe { texture.GetDesc(&raw mut description) };
        description.ArraySize = 1;
        description.Usage = D3D11_USAGE_STAGING;
        description.BindFlags = 0;
        description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0.cast_unsigned();
        description.MiscFlags = 0;
        let mut staging = None;
        // SAFETY: as in `textures`, without contents.
        unsafe { device.CreateTexture2D(&raw const description, None, Some(&raw mut staging)) }
            .unwrap();
        let staging = staging.unwrap();
        // SAFETY: calls on a device that is alive.
        let context = unsafe { device.GetImmediateContext() }.unwrap();
        // SAFETY: both textures are on this device, NV12, and of one size.
        unsafe { context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, None) };

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging texture can be read by the processor, and
        // where it is mapped is written where it is asked for.
        unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }.unwrap();
        let pitch = usize::try_from(mapped.RowPitch).unwrap();
        let (columns, rows) = (
            usize::try_from(description.Width).unwrap(),
            usize::try_from(description.Height).unwrap(),
        );
        // Brightness, then the colours: half as many rows, at one pitch.
        let mut picture = Vec::with_capacity(columns * rows * 3 / 2);
        for row in 0..rows + rows / 2 {
            // SAFETY: the mapping holds every row of both planes, `pitch`
            // bytes apart, until it is unmapped below.
            let samples = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(row * pitch), columns)
            };
            picture.extend_from_slice(samples);
        }
        // SAFETY: the texture was mapped above, and nothing it lent is
        // used from here on.
        unsafe { context.Unmap(&staging, 0) };
        picture
    }

    /// A picture in NV12 with one colour in each quarter: top left, top
    /// right, bottom left, bottom right.
    fn quarters(colors: [Yuv; 4]) -> Vec<u8> {
        let quarter =
            |x: u32, y: u32, side: u32| usize::from(y >= side / 2) * 2 + usize::from(x >= side / 2);
        let brightness =
            (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| colors[quarter(x, y, SIDE)][0]));
        let half = SIDE / 2;
        let colour = (0..half).flat_map(|y| {
            (0..half).flat_map(move |x| {
                let [_, blue, red] = colors[quarter(x, y, half)];
                [blue, red]
            })
        });
        brightness.chain(colour).collect()
    }

    /// What an NV12 picture holds at the middle of each quarter.
    fn middles(picture: &[u8]) -> [Yuv; 4] {
        let side = usize::try_from(SIDE).unwrap();
        [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(column, row)| {
            let (x, y) = (side * column / 4, side * row / 4);
            let colour = side * side + (y / 2) * side + (x / 2) * 2;
            [picture[y * side + x], picture[colour], picture[colour + 1]]
        })
    }

    #[test]
    fn the_window_shares_the_device_it_draws_with() {
        let window = Window::open();

        assert!(window.renderer.gpu_device().is_some());
    }

    #[test]
    fn a_picture_on_the_card_is_shown_from_its_own_slice() {
        let mut window = Window::open();
        let slices = [quarters([BLACK; 4]), quarters(QUARTERS)];
        let texture = textures(&window.device(), &slices);
        let picture = GpuPicture::new(texture, 1, Box::new(()));
        let frame = Frame::from_gpu(Size::new(SIDE, SIDE), picture, Duration::ZERO).unwrap();

        window.renderer.present(&frame).unwrap();

        assert_eq!(middles(&window.shown()), QUARTERS);
    }

    /// The card that draws in software, apart from the window's.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn another_card() -> ID3D11Device {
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
        device.unwrap()
    }

    #[test]
    fn a_picture_on_another_card_is_refused() {
        let mut window = Window::open();
        let texture = textures(&another_card(), &[quarters(QUARTERS)]);
        let picture = GpuPicture::new(texture, 0, Box::new(()));
        let frame = Frame::from_gpu(Size::new(SIDE, SIDE), picture, Duration::ZERO).unwrap();

        let refused = window.renderer.present(&frame);

        assert!(matches!(refused, Err(RenderError::Backend(_))));
    }
}

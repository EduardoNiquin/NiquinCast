//! Screens made for tests: a colour in each quarter, on a card of
//! Direct3D 11.

use cast_frame::{GpuPicture, Size};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};

/// The size of the screens: wider than high, so that one that is turned
/// can be told, and with rows that a card pads.
pub(super) const SIZE: Size = Size::new(140, 60);

/// The colour of each quarter of a screen, blue first: top left, top right,
/// bottom left, bottom right. They are blue, green, red and white.
pub(super) const QUARTERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];

/// The same in a stream, by BT.601 in limited range: brightness, then the
/// blue and the red difference of chroma.
pub(super) const QUARTERS_NV12: [[u8; 3]; 4] = [
    [41, 240, 110],
    [145, 54, 34],
    [81, 90, 240],
    [235, 128, 128],
];

/// The card that Windows draws with in software, which every machine has.
pub(super) fn software_card() -> ID3D11Device {
    card(D3D_DRIVER_TYPE_WARP)
}

/// The graphics card of this machine.
pub(super) fn hardware_card() -> ID3D11Device {
    card(D3D_DRIVER_TYPE_HARDWARE)
}

#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn card(kind: D3D_DRIVER_TYPE) -> ID3D11Device {
    let mut device = None;
    // SAFETY: asks for a device with no adapter, no software module and no
    // context; the device is written where it is asked for.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )
    }
    .expect("D3D11CreateDevice");
    device.expect("no device was made")
}

/// A texture of [`SIZE`] on `device` as Windows hands out a screen, with
/// [`QUARTERS`] on it.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
pub(super) fn quarters(device: &ID3D11Device) -> ID3D11Texture2D {
    let pixels: Vec<u8> = (0..SIZE.height)
        .flat_map(|y| (0..SIZE.width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let right = usize::from(x >= SIZE.width / 2);
            let below = usize::from(y >= SIZE.height / 2);
            let [blue, green, red] = QUARTERS[below * 2 + right];
            [blue, green, red, 255]
        })
        .collect();
    let description = D3D11_TEXTURE2D_DESC {
        Width: SIZE.width,
        Height: SIZE.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let contents = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: SIZE.width * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: the description and the pixels, as many as it calls for, live
    // through the call; the texture is written where it is asked for.
    unsafe {
        device.CreateTexture2D(
            &raw const description,
            Some(&raw const contents),
            Some(&raw mut texture),
        )
    }
    .expect("CreateTexture2D of a screen");
    texture.expect("no texture was made")
}

/// The colour at the middle of each quarter of a picture of `size` in
/// memory, whose rows have no padding.
pub(super) fn middles_of_bgrx(pixels: &[u8], size: Size) -> [[u8; 3]; 4] {
    middles(size).map(|(x, y)| {
        let start = (y * length(size.width) + x) * 4;
        [pixels[start], pixels[start + 1], pixels[start + 2]]
    })
}

/// What `picture`, of `size` on the card, holds at the middle of each
/// quarter.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
pub(super) fn middles_of_nv12(picture: &GpuPicture, size: Size) -> [[u8; 3]; 4] {
    let texture = picture.texture();
    // SAFETY: a call on a texture that is alive.
    let device = unsafe { texture.GetDevice() }.expect("GetDevice");
    // SAFETY: a call on a device that is alive.
    let context = unsafe { device.GetImmediateContext() }.expect("GetImmediateContext");
    let mut description = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: the description is written where it is asked for.
    unsafe { texture.GetDesc(&raw mut description) };
    assert_eq!(description.Format, DXGI_FORMAT_NV12);
    assert!(picture.slice() < description.ArraySize);
    assert!(description.Width >= size.width && description.Height >= size.height);
    let lines = length(description.Height);
    description.ArraySize = 1;
    description.Usage = D3D11_USAGE_STAGING;
    description.BindFlags = 0;
    description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0.cast_unsigned();
    let mut staging = None;
    // SAFETY: the description lives through the call, and the texture is
    // written where it is asked for.
    unsafe { device.CreateTexture2D(&raw const description, None, Some(&raw mut staging)) }
        .expect("CreateTexture2D of NV12 to read");
    let staging = staging.expect("no texture was made");
    // SAFETY: both textures are on this device, NV12, and of one size.
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, picture.slice(), None);
    };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: the texture can be read by the processor, and where it is
    // mapped is written where it is asked for.
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }
        .expect("Map of NV12");
    let pitch = length(mapped.RowPitch);
    // Brightness, then the two colours woven together: half as many rows.
    // SAFETY: the mapping holds every row of both planes, `pitch` bytes
    // apart, until it is unmapped below; the bytes are copied before.
    let bytes = unsafe {
        std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * (lines + lines / 2))
    }
    .to_vec();
    // SAFETY: the texture was mapped above, and what it lent is used no
    // more.
    unsafe { context.Unmap(&staging, 0) };
    middles(size).map(|(x, y)| {
        let colour = (lines + y / 2) * pitch + x / 2 * 2;
        [bytes[y * pitch + x], bytes[colour], bytes[colour + 1]]
    })
}

/// Fails unless each colour is the one expected, give or take what
/// rounding costs.
pub(super) fn assert_close(found: [[u8; 3]; 4], expected: [[u8; 3]; 4]) {
    let close = found
        .as_flattened()
        .iter()
        .zip(expected.as_flattened())
        .all(|(found, expected)| found.abs_diff(*expected) <= 2);
    assert!(close, "found {found:?}, expected {expected:?}");
}

/// The middle of each quarter of a picture of `size`: top left, top right,
/// bottom left, bottom right.
fn middles(size: Size) -> [(usize, usize); 4] {
    [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(column, row)| {
        (
            length(size.width) * column / 4,
            length(size.height) * row / 4,
        )
    })
}

fn length(side: u32) -> usize {
    usize::try_from(side).expect("a side fits in memory")
}

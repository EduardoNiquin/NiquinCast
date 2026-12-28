//! Reads pictures off the graphics card into memory.

use cast_frame::Size;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use super::failed::{CallFailed, failed};
use super::turn;

/// Reads pictures of one size, four bytes a pixel, through a texture the
/// processor may look into.
#[derive(Debug)]
pub(super) struct Reader {
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    size: Size,
}

impl Reader {
    /// Reads pictures of `size` that are on `device`.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    pub(super) fn new(device: &ID3D11Device, size: Size) -> Result<Self, CallFailed> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
            MiscFlags: 0,
        };
        let mut staging = None;
        // SAFETY: the description lives through the call, no initial data
        // is given, and the texture is written where it is asked for.
        unsafe { device.CreateTexture2D(&raw const description, None, Some(&raw mut staging)) }
            .map_err(failed("ID3D11Device::CreateTexture2D(staging)"))?;
        // SAFETY: a call on a device that is alive.
        let context = unsafe { device.GetImmediateContext() }
            .map_err(failed("ID3D11Device::GetImmediateContext"))?;
        Ok(Self {
            context,
            staging: staging.expect("a call that succeeds writes what it was asked for"),
            size,
        })
    }

    /// Hands the rows of `picture` to `take`, with how many bytes apart
    /// they start, and returns what it makes of them. None when the card
    /// says something of its memory that cannot be.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    pub(super) fn read<T>(
        &self,
        picture: &ID3D11Texture2D,
        take: impl FnOnce(&[u8], usize) -> Option<T>,
    ) -> Result<Option<T>, CallFailed> {
        // SAFETY: both textures are on the device of this context, of one
        // size and one layout: a reader is made for the size of its
        // pictures, and Windows hands out screens in this layout alone.
        // Were they not, the call would do nothing.
        unsafe { self.context.CopyResource(&self.staging, picture) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the texture can be read by the processor. Where it is
        // mapped is written where it is asked for, once the copy is done.
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
        }
        .map_err(failed("ID3D11DeviceContext::Map"))?;

        let taken = usize::try_from(mapped.RowPitch).ok().and_then(|pitch| {
            let held = turn::held(pitch, self.size)?;
            // SAFETY: the mapping holds every row of the picture, `pitch`
            // bytes apart, until it is unmapped below, which is after the
            // last use of these bytes.
            let rows = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), held) };
            take(rows, pitch)
        });
        // SAFETY: the texture was mapped above, and what it lent is used no
        // more.
        unsafe { self.context.Unmap(&self.staging, 0) };
        Ok(taken)
    }
}

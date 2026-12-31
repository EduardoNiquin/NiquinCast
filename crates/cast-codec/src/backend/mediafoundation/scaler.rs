//! Makes pictures on the graphics card smaller, for an encoder that takes
//! none as large.
//!
//! The video processor of the card does it, as it does for the capturer that
//! made the pictures.

#![allow(
    unsafe_code,
    reason = "every function in this module calls into Direct3D"
)]

use std::mem::ManuallyDrop;
use std::slice;

use cast_frame::{GpuDevice, GpuPicture, Size};
use windows::Win32::Foundation::{E_POINTER, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::call::{CallError, called};

/// Where `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` keeps the range of its values,
/// counted in bits. All before it is zero for BT.601.
const RANGE_SHIFT: u32 = 4;

/// The colours of a stream, which stay as they are: BT.601 in limited range.
static COLORS: D3D11_VIDEO_PROCESSOR_COLOR_SPACE = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    _bitfield: D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235.0.cast_unsigned() << RANGE_SHIFT,
};

/// Pictures a second, by which a processor chooses how to work.
const RATE: DXGI_RATIONAL = DXGI_RATIONAL {
    Numerator: 60,
    Denominator: 1,
};

/// Makes NV12 pictures of one size smaller, one at a time.
pub(super) struct Scaler {
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    capabilities: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// What the smaller picture is written to, over the one before.
    made: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
}

impl Scaler {
    /// Makes pictures of `from` as large as `to`, on `device`.
    pub(super) fn new(device: &GpuDevice, from: Size, to: Size) -> Result<Self, CallError> {
        let device = device.device();
        let video: ID3D11VideoDevice = called("QueryInterface(ID3D11VideoDevice)", device.cast())?;
        // SAFETY: a call on a device that is alive.
        let context = called("ID3D11Device::GetImmediateContext", unsafe {
            device.GetImmediateContext()
        })?;
        let context: ID3D11VideoContext =
            called("QueryInterface(ID3D11VideoContext)", context.cast())?;
        let conversion = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: RATE,
            InputWidth: from.width,
            InputHeight: from.height,
            OutputFrameRate: RATE,
            OutputWidth: to.width,
            OutputHeight: to.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: the description lives through the call.
        let capabilities = called(
            "ID3D11VideoDevice::CreateVideoProcessorEnumerator",
            unsafe { video.CreateVideoProcessorEnumerator(&raw const conversion) },
        )?;
        // SAFETY: a call on a device that is alive, with capabilities it
        // gave. Every processor has the first way of converting rates.
        let processor = called("ID3D11VideoDevice::CreateVideoProcessor", unsafe {
            video.CreateVideoProcessor(&capabilities, 0)
        })?;
        set_up(&context, &processor, from, to);
        let made = target(device, to)?;
        let view = view_to(&video, &capabilities, &made)?;
        Ok(Self {
            video,
            context,
            capabilities,
            processor,
            made,
            view,
        })
    }

    /// `picture` made smaller, which is one of the size this was made for. It
    /// is written over by the next.
    pub(super) fn scale(&self, picture: &GpuPicture) -> Result<&ID3D11Texture2D, CallError> {
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(self.view_of(picture)?)),
            ..D3D11_VIDEO_PROCESSOR_STREAM::default()
        };
        // SAFETY: the processor and both views are of one device and made
        // for one another's sizes. The one stream there is lives through
        // the call, and refers to no pictures before or after its own.
        let scaled = unsafe {
            self.context
                .VideoProcessorBlt(&self.processor, &self.view, 0, slice::from_ref(&stream))
        };
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        called("ID3D11VideoContext::VideoProcessorBlt", scaled)?;
        Ok(&self.made)
    }

    /// `picture` as the processor reads it.
    fn view_of(&self, picture: &GpuPicture) -> Result<ID3D11VideoProcessorInputView, CallError> {
        const CALL: &str = "ID3D11VideoDevice::CreateVideoProcessorInputView";
        let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            // The format of the texture itself.
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: picture.slice(),
                },
            },
        };
        let mut view = None;
        // SAFETY: the texture is alive, and so are the capabilities, of the
        // same device. The description lives through the call, and the view
        // is written where it is asked for.
        called(CALL, unsafe {
            self.video.CreateVideoProcessorInputView(
                picture.texture(),
                &self.capabilities,
                &raw const description,
                Some(&raw mut view),
            )
        })?;
        called(CALL, view.ok_or_else(|| E_POINTER.into()))
    }
}

/// Tells `processor` what it does, once for all pictures: makes ones of `from`
/// as large as `to`, and nothing else to them.
fn set_up(context: &ID3D11VideoContext, processor: &ID3D11VideoProcessor, from: Size, to: Size) {
    let (whole, smaller) = (rectangle(from), rectangle(to));
    // SAFETY: calls on a processor that is alive and on the context of its
    // device, about the first stream, which every processor has. What they
    // are given lives through each.
    unsafe {
        context.VideoProcessorSetStreamFrameFormat(
            processor,
            0,
            D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        );
        // Left alone, a driver may sharpen or brighten what it scales.
        context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
        context.VideoProcessorSetStreamColorSpace(processor, 0, &raw const COLORS);
        context.VideoProcessorSetOutputColorSpace(processor, &raw const COLORS);
        context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&raw const whole));
        context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&raw const smaller));
        context.VideoProcessorSetOutputTargetRect(processor, true, Some(&raw const smaller));
    }
}

/// A texture for pictures of `size`, which the processor writes and an encoder
/// reads.
fn target(device: &ID3D11Device, size: Size) -> Result<ID3D11Texture2D, CallError> {
    const CALL: &str = "ID3D11Device::CreateTexture2D(NV12)";
    let description = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        // What a video processor needs of a texture it writes to.
        BindFlags: D3D11_BIND_RENDER_TARGET.0.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: the description lives through the call, no initial data is
    // given, and the texture is written where it is asked for.
    called(CALL, unsafe {
        device.CreateTexture2D(&raw const description, None, Some(&raw mut texture))
    })?;
    called(CALL, texture.ok_or_else(|| E_POINTER.into()))
}

/// `texture` as a processor of these `capabilities` writes to it.
fn view_to(
    video: &ID3D11VideoDevice,
    capabilities: &ID3D11VideoProcessorEnumerator,
    texture: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorOutputView, CallError> {
    const CALL: &str = "ID3D11VideoDevice::CreateVideoProcessorOutputView";
    let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
        },
    };
    let mut view = None;
    // SAFETY: as for the view of a picture.
    called(CALL, unsafe {
        video.CreateVideoProcessorOutputView(
            texture,
            capabilities,
            &raw const description,
            Some(&raw mut view),
        )
    })?;
    called(CALL, view.ok_or_else(|| E_POINTER.into()))
}

/// All of a picture of `size`.
fn rectangle(size: Size) -> RECT {
    let edge = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
    RECT {
        left: 0,
        top: 0,
        right: edge(size.width),
        bottom: edge(size.height),
    }
}

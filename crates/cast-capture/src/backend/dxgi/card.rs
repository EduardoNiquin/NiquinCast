//! Copies pictures of the screen on the graphics card, as an encoder of
//! video takes them.
//!
//! An encoder takes NV12 in the colours of BT.601 and in limited range, as
//! every stream has them (`docs/protocol.md`). The video processor of the
//! card turns the pixels of a screen into that, and a picture that lies on
//! its side upright, in one pass.

use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex, PoisonError};

use cast_frame::{GpuPicture, Size};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CAPS,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255,
    D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_ROTATION,
    D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
    D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::failed::{CallFailed, failed};
use super::turn::Turn;
use crate::backend::SCREEN_FRAME_RATE;

/// Where `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` keeps the range of its values,
/// counted in bits. Before it come, a bit each: what the output is for,
/// zero for playback; the range of RGB, zero for the full one; the matrix
/// of YUV, zero for BT.601; and zero for no extended YUV.
const RANGE_SHIFT: u32 = 4;

/// A screen: RGB of the full range.
static SCREEN_COLORS: D3D11_VIDEO_PROCESSOR_COLOR_SPACE = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    _bitfield: D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255.0.cast_unsigned() << RANGE_SHIFT,
};

/// A stream: BT.601 in limited range.
static STREAM_COLORS: D3D11_VIDEO_PROCESSOR_COLOR_SPACE = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    _bitfield: D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235.0.cast_unsigned() << RANGE_SHIFT,
};

/// Turns pictures of a screen, all of one size, into pictures an encoder on
/// the same device takes.
#[derive(Debug)]
pub(super) struct Converter {
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    capabilities: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    pool: Arc<Pool>,
}

impl Converter {
    /// Converts pictures of `size` that need `turn` to stand upright, on
    /// `device`.
    ///
    /// Fails on a card that has no video processor, as the one that Windows
    /// draws with in software, or whose processor lacks something of this.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    pub(super) fn new(device: &ID3D11Device, size: Size, turn: Turn) -> Result<Self, CardError> {
        let video: ID3D11VideoDevice = device
            .cast()
            .map_err(failed("ID3D11Device::QueryInterface(ID3D11VideoDevice)"))?;
        // SAFETY: a call on a device that is alive.
        let context: ID3D11VideoContext = unsafe { device.GetImmediateContext() }
            .map_err(failed("ID3D11Device::GetImmediateContext"))?
            .cast()
            .map_err(failed(
                "ID3D11DeviceContext::QueryInterface(ID3D11VideoContext)",
            ))?;

        let shown = turn.upright(size);
        let held = Size::new(even(shown.width), even(shown.height));
        let rate = DXGI_RATIONAL {
            Numerator: SCREEN_FRAME_RATE.get(),
            Denominator: 1,
        };
        let conversion = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: size.width,
            InputHeight: size.height,
            OutputFrameRate: rate,
            OutputWidth: held.width,
            OutputHeight: held.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: the description lives through the call.
        let capabilities = unsafe { video.CreateVideoProcessorEnumerator(&raw const conversion) }
            .map_err(failed("ID3D11VideoDevice::CreateVideoProcessorEnumerator"))?;
        check(&capabilities, turn)?;
        // SAFETY: a call on a device that is alive, with capabilities it
        // gave. Every processor has the first way of converting rates.
        let processor = unsafe { video.CreateVideoProcessor(&capabilities, 0) }
            .map_err(failed("ID3D11VideoDevice::CreateVideoProcessor"))?;
        set_up(&context, &processor, size, held, turn);

        Ok(Self {
            pool: Arc::new(Pool {
                device: device.clone(),
                size: held,
                free: Mutex::new(Vec::new()),
            }),
            video,
            context,
            capabilities,
            processor,
        })
    }

    /// Converts `picture`, a texture of the size this was made for, into
    /// one that nothing is written to while the picture returned lives.
    ///
    /// The card does so after all it was asked before on this device, and
    /// before all it is asked later: an encoder need not wait for it.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    pub(super) fn convert(&self, picture: &ID3D11Texture2D) -> Result<GpuPicture, CallFailed> {
        let target = match self.pool.take() {
            Some(target) => target,
            None => self.target()?,
        };
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(self.view_of(picture)?)),
            ..D3D11_VIDEO_PROCESSOR_STREAM::default()
        };
        // SAFETY: the processor and both views are of one device and made
        // for one another's sizes. The one stream there is lives through
        // the call, and refers to no pictures before or after its own.
        let converted = unsafe {
            self.context.VideoProcessorBlt(
                &self.processor,
                &target.view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        let texture = target.texture.clone();
        let lease = Lease {
            pool: Arc::clone(&self.pool),
            target: Some(target),
        };
        converted.map_err(failed("ID3D11VideoContext::VideoProcessorBlt"))?;
        Ok(GpuPicture::new(texture, 0, Box::new(lease)))
    }

    /// `picture` as the processor reads it.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn view_of(
        &self,
        picture: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorInputView, CallFailed> {
        let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            // The format of the texture itself.
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut view = None;
        // SAFETY: the texture is alive, and so are the capabilities, of the
        // same device. The description lives through the call, and the view
        // is written where it is asked for.
        unsafe {
            self.video.CreateVideoProcessorInputView(
                picture,
                &self.capabilities,
                &raw const description,
                Some(&raw mut view),
            )
        }
        .map_err(failed("ID3D11VideoDevice::CreateVideoProcessorInputView"))?;
        Ok(view.expect("a call that succeeds writes what it was asked for"))
    }

    /// A new texture to convert into.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn target(&self) -> Result<Target, CallFailed> {
        let Pool { device, size, .. } = &*self.pool;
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
        // SAFETY: the description lives through the call, no initial data
        // is given, and the texture is written where it is asked for.
        unsafe { device.CreateTexture2D(&raw const description, None, Some(&raw mut texture)) }
            .map_err(failed("ID3D11Device::CreateTexture2D(NV12)"))?;
        let texture: ID3D11Texture2D =
            texture.expect("a call that succeeds writes what it was asked for");

        let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        // SAFETY: as for the view of a picture.
        unsafe {
            self.video.CreateVideoProcessorOutputView(
                &texture,
                &self.capabilities,
                &raw const description,
                Some(&raw mut view),
            )
        }
        .map_err(failed("ID3D11VideoDevice::CreateVideoProcessorOutputView"))?;
        Ok(Target {
            texture,
            view: view.expect("a call that succeeds writes what it was asked for"),
        })
    }
}

/// Fails unless a processor of these `capabilities` reads a screen, writes
/// NV12 and does `turn`.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn check(capabilities: &ID3D11VideoProcessorEnumerator, turn: Turn) -> Result<(), CardError> {
    let does = |format: DXGI_FORMAT, what: i32| {
        // SAFETY: a call on capabilities that are alive.
        unsafe { capabilities.CheckVideoProcessorFormat(format) }
            .map(|does| does & what.cast_unsigned() != 0)
            .map_err(failed(
                "ID3D11VideoProcessorEnumerator::CheckVideoProcessorFormat",
            ))
    };
    if !does(
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0,
    )? {
        return Err(CardError::Lacks("read the pixels of a screen"));
    }
    if !does(
        DXGI_FORMAT_NV12,
        D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0,
    )? {
        return Err(CardError::Lacks("write NV12"));
    }
    if turn == Turn::None {
        return Ok(());
    }

    let mut has = D3D11_VIDEO_PROCESSOR_CAPS::default();
    // SAFETY: as above; they are written where they are asked for.
    unsafe { capabilities.GetVideoProcessorCaps(&raw mut has) }.map_err(failed(
        "ID3D11VideoProcessorEnumerator::GetVideoProcessorCaps",
    ))?;
    let turns = D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION
        .0
        .cast_unsigned();
    if has.FeatureCaps & turns == 0 {
        return Err(CardError::Lacks("turn a picture"));
    }
    Ok(())
}

/// Tells `processor` what it converts, once for all pictures: ones of
/// `size` that need `turn`, into the top left corner of textures of `held`.
#[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
fn set_up(
    context: &ID3D11VideoContext,
    processor: &ID3D11VideoProcessor,
    size: Size,
    held: Size,
    turn: Turn,
) {
    let whole = rectangle(size);
    let upright = rectangle(turn.upright(size));
    let target = rectangle(held);
    // SAFETY: calls on a processor that is alive and on the context of its
    // device, about the first stream, which every processor has. What they
    // are given lives through each.
    unsafe {
        context.VideoProcessorSetStreamFrameFormat(
            processor,
            0,
            D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        );
        // Left alone, a driver may sharpen or brighten what it converts.
        context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
        context.VideoProcessorSetStreamColorSpace(processor, 0, &raw const SCREEN_COLORS);
        context.VideoProcessorSetOutputColorSpace(processor, &raw const STREAM_COLORS);
        // Pixel for pixel, also where a side is odd and its texture is not.
        context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&raw const whole));
        context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&raw const upright));
        context.VideoProcessorSetOutputTargetRect(processor, true, Some(&raw const target));
        if turn != Turn::None {
            context.VideoProcessorSetStreamRotation(processor, 0, true, rotation_for(turn));
        }
    }
}

const fn rotation_for(turn: Turn) -> D3D11_VIDEO_PROCESSOR_ROTATION {
    match turn {
        Turn::None => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
        Turn::Quarter => D3D11_VIDEO_PROCESSOR_ROTATION_90,
        Turn::Half => D3D11_VIDEO_PROCESSOR_ROTATION_180,
        Turn::ThreeQuarters => D3D11_VIDEO_PROCESSOR_ROTATION_270,
    }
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

/// `length` rounded up to the next even number: NV12 has one colour for
/// each square of two by two pixels.
const fn even(length: u32) -> u32 {
    length.saturating_add(1) & !1
}

/// A texture that pictures are converted into.
#[derive(Debug)]
struct Target {
    texture: ID3D11Texture2D,
    /// The texture as the processor writes to it.
    view: ID3D11VideoProcessorOutputView,
}

/// The textures of a converter that hold no picture now.
///
/// There are as many in all as pictures were held at once: a few, unless
/// someone keeps them.
#[derive(Debug)]
struct Pool {
    device: ID3D11Device,
    size: Size,
    free: Mutex<Vec<Target>>,
}

impl Pool {
    fn take(&self) -> Option<Target> {
        self.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
    }
}

/// Holds the texture of one picture, and gives it back to its pool when the
/// picture goes.
struct Lease {
    pool: Arc<Pool>,
    target: Option<Target>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(target) = self.target.take() {
            self.pool
                .free
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(target);
        }
    }
}

/// Why pictures cannot be converted on a graphics card.
#[derive(Debug, thiserror::Error)]
pub(super) enum CardError {
    #[error(transparent)]
    Call(#[from] CallFailed),
    #[error("the video processor of the graphics card does not {0}")]
    Lacks(&'static str),
}

#[cfg(test)]
mod tests {
    use super::super::testing::{self, QUARTERS_NV12, SIZE};
    use super::*;

    #[test]
    fn a_card_that_cannot_convert_says_which_call_failed() {
        // By its documentation the software card has no video device.
        if let Err(failure) = Converter::new(&testing::software_card(), SIZE, Turn::None) {
            let said = failure.to_string();
            assert!(said.contains("ID3D11Video"), "{said}");
        }
    }

    /// Needs the video processor of a real card, and shows nothing:
    ///
    /// ```text
    /// cargo test -p cast-capture --features dxgi -- --ignored dxgi::card
    /// ```
    #[test]
    #[ignore = "needs a graphics card with a video processor"]
    fn the_colours_of_a_screen_become_those_of_a_stream() {
        let device = testing::hardware_card();
        let screen = testing::quarters(&device);
        let converter = Converter::new(&device, SIZE, Turn::None).unwrap();

        let picture = converter.convert(&screen).unwrap();

        testing::assert_close(testing::middles_of_nv12(&picture, SIZE), QUARTERS_NV12);
    }

    #[test]
    #[ignore = "needs a graphics card with a video processor that turns"]
    fn a_picture_that_lies_on_its_side_is_converted_upright() {
        let device = testing::hardware_card();
        let screen = testing::quarters(&device);
        let converter = Converter::new(&device, SIZE, Turn::Quarter).unwrap();

        let picture = converter.convert(&screen).unwrap();

        let [top_left, top_right, bottom_left, bottom_right] = QUARTERS_NV12;
        let turned = [bottom_left, top_left, bottom_right, top_right];
        let upright = Turn::Quarter.upright(SIZE);
        testing::assert_close(testing::middles_of_nv12(&picture, upright), turned);
    }

    #[test]
    #[ignore = "needs a graphics card with a video processor"]
    fn a_picture_that_is_kept_is_not_written_over() {
        let device = testing::hardware_card();
        let screen = testing::quarters(&device);
        let converter = Converter::new(&device, SIZE, Turn::None).unwrap();

        let kept = converter.convert(&screen).unwrap();
        let next = converter.convert(&screen).unwrap();
        assert_ne!(kept.texture(), next.texture());

        // Let go of, its texture is used again.
        let texture = next.texture().clone();
        drop(next);
        assert_eq!(converter.convert(&screen).unwrap().texture(), &texture);
    }
}

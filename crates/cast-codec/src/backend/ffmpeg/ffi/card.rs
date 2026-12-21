//! Encoding from the graphics card of Linux: pictures in memory of CUDA,
//! which NVENC reads where they are (ADR 0031).
//!
//! FFmpeg makes the context of CUDA, which the encoder encodes with and a
//! capturer copies the screen into. A picture is memory of that context
//! that the capturer owns: FFmpeg is handed where it lies, and gives it
//! back when the frame of it is encoded.

use std::ffi::c_int;
use std::fmt;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::{Error, OwnedFrame, check, fitting, out_of_memory};

/// How the pixels of a picture on the card lie: what a capturer copies
/// there (`GpuPicture`), red first.
const LAYOUT: av::AVPixelFormat = av::AVPixelFormat::AV_PIX_FMT_RGB0;

/// The graphics card through CUDA, for the encoders that take pictures on
/// it. Clones share one context.
#[derive(Clone)]
pub(crate) struct CardDevice {
    device: Arc<OwnedBuffer>,
}

impl CardDevice {
    /// Makes a context of CUDA on the first card, through FFmpeg.
    pub(crate) fn open() -> Result<Self, Error> {
        let mut device = ptr::null_mut();
        // SAFETY: asks for a device of a type FFmpeg knows, on the card it
        // picks, with no options; the device is written where it is asked
        // for, and nothing is written when the call fails.
        let made = unsafe {
            av::av_hwdevice_ctx_create(
                &raw mut device,
                av::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA,
                ptr::null(),
                ptr::null_mut(),
                0,
            )
        };
        check("opening the graphics card through CUDA", made)?;
        let device = out_of_memory("opening the graphics card through CUDA", device)?;
        Ok(Self {
            device: Arc::new(OwnedBuffer(device)),
        })
    }

    /// The device as a capturer is given it: the context, and what keeps
    /// it.
    pub(crate) fn gpu_device(&self) -> GpuDevice {
        let owner: Arc<dyn Send + Sync> = self.device.clone();
        GpuDevice::new(self.context(), owner)
    }

    /// Whether `picture` is in memory of this card's context.
    pub(crate) fn holds(&self, picture: &GpuPicture) -> bool {
        picture.device().context() == self.context()
    }

    /// The context of CUDA, as a number.
    fn context(&self) -> usize {
        // SAFETY: the buffer holds a device context of FFmpeg's, of the
        // type CUDA, whose specific part is a CUDA device context. Neither
        // changes while the buffer lives.
        let context = unsafe {
            #[allow(
                clippy::cast_ptr_alignment,
                reason = "the buffer's bytes are a device context, which FFmpeg allocated as one"
            )]
            let device = (*self.device.0.as_ptr())
                .data
                .cast::<av::AVHWDeviceContext>();
            (*(*device).hwctx.cast::<av::AVCUDADeviceContext>()).cuda_ctx
        };
        // Handed to the CUDA driver by whoever is given the device.
        context.expose_provenance()
    }
}

impl fmt::Debug for CardDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CardDevice")
            .field("context", &format_args!("{:#x}", self.context()))
            .finish()
    }
}

/// A picture on the card as the encoder takes it: a frame of FFmpeg that
/// points at memory a capturer filled, for frames of one size.
pub(crate) struct CardPicture {
    /// What the frames are: of the size, on the card, and laid out as
    /// [`LAYOUT`]. The encoder is opened for it.
    frames: OwnedBuffer,
    frame: OwnedFrame,
    width: c_int,
    height: c_int,
}

// SAFETY: FFmpeg ties neither a frame nor a context of frames to a
// thread, and this one is reached only through `&self` and `&mut self`.
unsafe impl Send for CardPicture {}

impl CardPicture {
    /// A picture of `width` by `height` pixels on the card of `device`.
    pub(crate) fn new(device: &CardDevice, width: u32, height: u32) -> Result<Self, Error> {
        let doing = "describing pictures on the graphics card";
        let (width, height) = (fitting(doing, width)?, fitting(doing, height)?);
        // SAFETY: allocates a context of frames on a device that is alive,
        // and returns null when it cannot.
        let frames = unsafe { av::av_hwframe_ctx_alloc(device.device.0.as_ptr()) };
        let frames = OwnedBuffer(out_of_memory(doing, frames)?);
        // SAFETY: the buffer holds a context of frames that is not
        // initialized yet, when its fields are the caller's to set.
        unsafe {
            #[allow(
                clippy::cast_ptr_alignment,
                reason = "the buffer's bytes are a context of frames, which FFmpeg allocated as one"
            )]
            let context = (*frames.0.as_ptr()).data.cast::<av::AVHWFramesContext>();
            (*context).format = av::AVPixelFormat::AV_PIX_FMT_CUDA;
            (*context).sw_format = LAYOUT;
            (*context).width = width;
            (*context).height = height;
        }
        // SAFETY: the context of frames is described and not initialized.
        let initialized = unsafe { av::av_hwframe_ctx_init(frames.0.as_ptr()) };
        check(doing, initialized)?;
        Ok(Self {
            frames,
            frame: OwnedFrame::new(doing)?,
            width,
            height,
        })
    }

    /// The context of frames the encoder is opened with.
    pub(crate) const fn frames(&self) -> NonNull<av::AVBufferRef> {
        self.frames.0
    }

    /// Points the frame at `picture`, and marks it as shown `pts_micros`
    /// into the stream and as a keyframe or not.
    ///
    /// The frame does not keep the picture: it is to be encoded while the
    /// picture is borrowed, and [`clear`](Self::clear)ed after.
    pub(crate) fn fill(
        &mut self,
        picture: &GpuPicture,
        pts_micros: i64,
        keyframe: bool,
    ) -> Result<(), Error> {
        let doing = "pointing the encoder at a picture on the graphics card";
        let pitch = c_int::try_from(picture.pitch()).map_err(|_| Error {
            doing,
            code: av::AVERROR(av::EINVAL),
        })?;
        let row = i64::from(self.width) * 4;
        if i64::from(pitch) < row {
            return Err(Error {
                doing,
                code: av::AVERROR(av::EINVAL),
            });
        }
        self.clear();
        let address = usize::try_from(picture.address()).map_err(|_| Error {
            doing,
            code: av::AVERROR(av::EINVAL),
        })?;
        let pixels = ptr::without_provenance_mut::<u8>(address);
        // SAFETY: wraps the address in a buffer that FFmpeg counts
        // references of and never frees: freeing is the capturer's.
        let reference =
            unsafe { av::av_buffer_create(pixels, 0, Some(not_ours), ptr::null_mut(), 0) };
        let reference = out_of_memory(doing, reference)?;
        // SAFETY: takes a new reference to a context of frames that lives.
        let frames = unsafe { av::av_buffer_ref(self.frames.0.as_ptr()) };
        let frames = match out_of_memory(doing, frames) {
            Ok(frames) => frames,
            Err(failure) => {
                let mut reference = reference.as_ptr();
                // SAFETY: the buffer was made above and nothing else holds
                // it.
                unsafe { av::av_buffer_unref(&raw mut reference) };
                return Err(failure);
            }
        };
        // SAFETY: the frame is allocated, empty after `clear`, and not
        // shared. It takes over both references.
        let frame = unsafe { self.frame.0.as_mut() };
        frame.format = av::AVPixelFormat::AV_PIX_FMT_CUDA as c_int;
        frame.width = self.width;
        frame.height = self.height;
        frame.data[0] = pixels;
        frame.linesize[0] = pitch;
        frame.buf[0] = reference.as_ptr();
        frame.hw_frames_ctx = frames.as_ptr();
        frame.pts = pts_micros;
        frame.pict_type = if keyframe {
            av::AVPictureType::AV_PICTURE_TYPE_I
        } else {
            av::AVPictureType::AV_PICTURE_TYPE_NONE
        };
        Ok(())
    }

    /// The frame, as the encoder is given it.
    pub(crate) const fn frame(&self) -> NonNull<av::AVFrame> {
        self.frame.0
    }

    /// Lets go of the picture the frame points at.
    pub(crate) fn clear(&mut self) {
        // SAFETY: the frame is allocated and not shared; unreferencing an
        // empty one does nothing.
        unsafe { av::av_frame_unref(self.frame.0.as_ptr()) };
    }
}

/// What FFmpeg calls when the last reference to a picture goes: nothing,
/// as the memory is the capturer's.
unsafe extern "C" fn not_ours(_opaque: *mut std::ffi::c_void, _data: *mut u8) {}

/// A reference of FFmpeg's to a buffer, given up when it is dropped.
struct OwnedBuffer(NonNull<av::AVBufferRef>);

// SAFETY: FFmpeg counts the references to a buffer atomically, and the
// device and frame contexts these buffers hold may be used from any
// thread: FFmpeg makes the context of CUDA current wherever it works.
unsafe impl Send for OwnedBuffer {}
// SAFETY: as above; nothing reached through `&self` changes the buffer.
unsafe impl Sync for OwnedBuffer {}

impl Drop for OwnedBuffer {
    fn drop(&mut self) {
        let mut buffer = self.0.as_ptr();
        // SAFETY: this reference was taken from FFmpeg and is given up
        // once.
        unsafe { av::av_buffer_unref(&raw mut buffer) };
    }
}

/// A picture on the card of `device` that holds `rgbx`: `height` rows of
/// `width` pixels, four bytes each, one row after the other. What a
/// capturer would have copied there, for the tests of the encoder.
#[cfg(test)]
pub(crate) fn uploaded(
    device: &CardDevice,
    width: u32,
    height: u32,
    rgbx: &[u8],
) -> Result<GpuPicture, Error> {
    /// A frame of FFmpeg's on the card, which keeps its memory.
    struct Held(#[allow(dead_code, reason = "kept for its memory, never read")] OwnedFrame);
    // SAFETY: the frame is only kept, never read through this, and FFmpeg
    // frees its memory from any thread.
    unsafe impl Send for Held {}
    // SAFETY: as above.
    unsafe impl Sync for Held {}

    let doing = "putting a picture on the graphics card";
    let place = CardPicture::new(device, width, height)?;
    let on_card = OwnedFrame::new(doing)?;
    // SAFETY: takes memory from the pool of a context of frames that lives
    // into a frame that is allocated and empty.
    check(doing, unsafe {
        av::av_hwframe_get_buffer(place.frames.0.as_ptr(), on_card.0.as_ptr(), 0)
    })?;
    let in_memory = OwnedFrame::new(doing)?;
    // SAFETY: the frame is allocated and not shared.
    unsafe {
        let raw = &mut *in_memory.0.as_ptr();
        raw.format = LAYOUT as c_int;
        raw.width = fitting(doing, width)?;
        raw.height = fitting(doing, height)?;
    }
    // SAFETY: the frame says what it is to hold and has no buffer yet.
    check(doing, unsafe {
        av::av_frame_get_buffer(in_memory.0.as_ptr(), 0)
    })?;
    let row = usize::try_from(width).unwrap() * 4;
    // SAFETY: the frame was just given a buffer of `height` rows that are
    // `linesize` apart, each at least `row` bytes long.
    unsafe {
        let raw = &*in_memory.0.as_ptr();
        let stride = usize::try_from(raw.linesize[0]).unwrap();
        for (index, pixels) in rgbx.chunks_exact(row).enumerate() {
            ptr::copy_nonoverlapping(pixels.as_ptr(), raw.data[0].add(index * stride), row);
        }
    }
    // SAFETY: both frames are allocated and of the same size and layout,
    // one in memory and one on the card.
    check(doing, unsafe {
        av::av_hwframe_transfer_data(on_card.0.as_ptr(), in_memory.0.as_ptr(), 0)
    })?;
    // SAFETY: the frame is allocated and holds a picture on the card.
    let (address, pitch) = unsafe {
        let raw = &*on_card.0.as_ptr();
        (
            raw.data[0].addr() as u64,
            usize::try_from(raw.linesize[0]).unwrap(),
        )
    };
    Ok(GpuPicture::new(
        device.gpu_device(),
        address,
        pitch,
        Box::new(Held(on_card)),
    ))
}

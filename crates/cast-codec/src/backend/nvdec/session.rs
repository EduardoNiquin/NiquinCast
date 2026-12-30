//! A stream decoded on the card: the calls into NVDEC, behind types that
//! keep its rules.
//!
//! NVDEC's parser takes each encoded frame apart and calls back, on the
//! same thread and before it returns: when the stream says what its
//! pictures are, when one is to be decoded, and when one is to be shown.

#![allow(
    unsafe_code,
    reason = "every function in this module is a call into NVDEC's C interface, or is called by it"
)]

use std::ffi::{c_int, c_short, c_uint, c_ulong, c_void};
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use cast_frame::{Codec, Size};

use super::super::cuda::{Device, DeviceError};
use super::api::{self, DisplayInfo, Rectangle, VideoFormat};
use super::library::Interface;
use crate::backend::decoding::MOST_PIXELS;

/// Pictures a stream lends at a time: one on its way to the renderer, one
/// waiting for it, one being shown, and the one just made.
const PICTURES_LENT: c_ulong = 4;

/// Units of a timestamp in a second: microseconds.
const CLOCK_RATE: c_uint = 1_000_000;

/// The number NVDEC knows `codec` by, if it is one a host may send.
const fn number_of(codec: Codec) -> Option<c_int> {
    match codec {
        Codec::Hevc => Some(api::CODEC_HEVC),
        Codec::H264 => Some(api::CODEC_H264),
        Codec::Raw => None,
    }
}

/// Whether the card of `device` decodes streams of `codec` as a host makes
/// them: colour at half the size and 8 bits a sample.
pub(super) fn decodes(
    interface: &Interface,
    device: &Device,
    codec: Codec,
) -> Result<bool, DeviceError> {
    let Some(codec) = number_of(codec) else {
        return Ok(false);
    };
    let _current = device.current();
    let caps = capabilities(interface, device, codec)?;
    Ok(caps.is_supported != 0 && caps.output_formats & (1 << api::SURFACE_NV12) != 0)
}

/// What the card of `device`, whose context is current, says of the streams of
/// `codec` that a host makes.
fn capabilities(
    interface: &Interface,
    device: &Device,
    codec: c_int,
) -> Result<api::DecodeCaps, DeviceError> {
    let mut caps = api::DecodeCaps::asked_of(codec);
    // SAFETY: the context of the card is current, and the structure, which
    // says what is asked and takes the answer, lives through the call.
    let asked = unsafe { (interface.functions.capabilities)(&raw mut caps) };
    device.check("asking the card what it decodes", asked)?;
    Ok(caps)
}

/// Refuses pictures that are coded as `coded` if the card, which says `caps` of
/// their codec, takes none so small. Asked for a decoder of them it says only
/// that a value is wrong.
fn large_enough(coded: Size, caps: &api::DecodeCaps) -> Result<(), SessionError> {
    let least = Size::new(caps.min_width.into(), caps.min_height.into());
    if coded.width < least.width || coded.height < least.height {
        return Err(SessionError::TooSmall { coded, least });
    }
    Ok(())
}

/// A stream being decoded, from its first frame on.
pub(super) struct Stream {
    parser: api::Parser,
    /// What the callbacks of the parser work with, which holds a pointer to
    /// it: made by `Box::into_raw`, and given back when this goes.
    state: *mut State,
}

// SAFETY: NVDEC ties a parser to no thread, and this one, like the state
// its callbacks reach, is used only through `&mut self`.
unsafe impl Send for Stream {}

impl Stream {
    /// Readies the parser for a stream of `codec`. The decoder on the card
    /// is made when the stream has said what its pictures are.
    pub(super) fn open(
        interface: &'static Interface,
        device: &Device,
        codec: Codec,
    ) -> Result<Self, SessionError> {
        let codec = number_of(codec).ok_or(SessionError::NotACodec)?;
        let mut stream = Self {
            parser: ptr::null_mut(),
            state: Box::into_raw(Box::new(State {
                interface,
                device: device.clone(),
                decoder: None,
                shown: None,
                failure: None,
            })),
        };
        let mut params = api::ParserParams {
            codec,
            // Until the stream says how many it needs.
            decode_surfaces: 1,
            clock_rate: CLOCK_RATE,
            error_threshold: 0,
            display_delay: 0,
            flags: 0,
            reserved1: [0; 4],
            user: stream.state.cast(),
            on_sequence: Some(on_sequence),
            on_decode: Some(on_decode),
            on_display: Some(on_display),
            reserved2: [ptr::null_mut(); 8],
        };
        // SAFETY: the parameters live through the call. The state they
        // point to lives until the parser is destroyed.
        let made =
            unsafe { (interface.functions.create_parser)(&raw mut stream.parser, &raw mut params) };
        device.check("making a parser for the stream", made)?;
        Ok(stream)
    }

    /// Decodes the frame whose bitstream is `data`, shown at `pts`, and
    /// lends its picture.
    pub(super) fn decode(&mut self, data: &[u8], pts: Duration) -> Result<Picture, SessionError> {
        // SAFETY: the state lives as long as `self`, and is reached only
        // from here and from the callbacks below, which are over when
        // `parse` returns.
        let (interface, device) = unsafe {
            let state = &mut *self.state;
            state.shown = None;
            state.failure = None;
            (state.interface, state.device.clone())
        };
        let mut packet = api::Packet {
            flags: api::PACKET_TIMESTAMP | api::PACKET_END_OF_PICTURE,
            size: c_ulong::try_from(data.len()).map_err(|_| SessionError::TooLarge)?,
            data: data.as_ptr(),
            timestamp: i64::try_from(pts.as_micros()).unwrap_or(i64::MAX),
        };
        let _current = device.current();
        // SAFETY: the parser is alive, and the packet and the bytes it
        // points to live through the call. No reference to the state is
        // held while the callbacks use it.
        let parsed = unsafe { (interface.functions.parse)(self.parser, &raw mut packet) };
        // SAFETY: as above: the callbacks are over.
        let state = unsafe { &mut *self.state };
        // Why a callback refused says more than that the parser stopped.
        if let Some(failure) = state.failure.take() {
            return Err(failure);
        }
        device.check("taking a frame apart", parsed)?;
        let shown = state.shown.take().ok_or(SessionError::NoPicture)?;
        let decoder = state.decoder.as_ref().ok_or(SessionError::NoPicture)?;
        decoder.lend(&shown)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the state lives until the end of this function.
        let (interface, device) = unsafe {
            let state = &*self.state;
            (state.interface, state.device.clone())
        };
        let _current = device.current();
        if !self.parser.is_null() {
            // SAFETY: the parser was made by this library, and nothing uses
            // it after this.
            unsafe { (interface.functions.destroy_parser)(self.parser) };
        }
        // SAFETY: the box was given up when this was made, and the parser
        // that pointed to it is gone.
        drop(unsafe { Box::from_raw(self.state) });
    }
}

/// What the callbacks of a parser work with.
struct State {
    interface: &'static Interface,
    device: Device,
    /// The decoder for what the stream last said its pictures are.
    decoder: Option<Arc<CardDecoder>>,
    /// The picture the last frame has to show.
    shown: Option<DisplayInfo>,
    /// Why a callback refused to go on.
    failure: Option<SessionError>,
}

/// The stream says what its pictures are: at its start, and when that
/// changes. Returns how many pictures the parser may count on.
///
/// # Safety
///
/// `user` is the [`State`] of the stream, which nothing else uses
/// meanwhile, and `format` is alive.
unsafe extern "C" fn on_sequence(user: *mut c_void, format: *mut VideoFormat) -> c_int {
    // SAFETY: as the caller promises.
    let (state, format) = unsafe { (&mut *user.cast::<State>(), &*format) };
    if let Some(decoder) = &state.decoder
        && decoder.format == *format
    {
        return c_int::from(format.decode_surfaces.max(1));
    }
    // Gone before the next one is made, unless a picture of it is lent.
    state.decoder = None;
    match CardDecoder::open(state.interface, &state.device, format) {
        Ok(decoder) => {
            state.decoder = Some(Arc::new(decoder));
            c_int::from(format.decode_surfaces.max(1))
        }
        Err(failure) => {
            state.failure = Some(failure);
            0
        }
    }
}

/// A picture is to be decoded.
///
/// # Safety
///
/// `user` is the [`State`] of the stream, which nothing else uses
/// meanwhile, and `picture` describes a picture for its decoder.
unsafe extern "C" fn on_decode(user: *mut c_void, picture: *mut c_void) -> c_int {
    // SAFETY: as the caller promises.
    let state = unsafe { &mut *user.cast::<State>() };
    let Some(decoder) = &state.decoder else {
        return 0;
    };
    // SAFETY: the decoder is alive, its context is current, as `decode`
    // made it, and the parser made the description for it.
    let asked = unsafe { (state.interface.functions.decode)(decoder.raw, picture) };
    match state.device.check("decoding a picture", asked) {
        Ok(()) => 1,
        Err(failure) => {
            state.failure = Some(failure.into());
            0
        }
    }
}

/// A picture is to be shown.
///
/// # Safety
///
/// `user` is the [`State`] of the stream, which nothing else uses
/// meanwhile. `info` is alive, or null at the end of a stream.
unsafe extern "C" fn on_display(user: *mut c_void, info: *mut DisplayInfo) -> c_int {
    // SAFETY: as the caller promises.
    let (state, info) = unsafe { (&mut *user.cast::<State>(), info.as_ref()) };
    if let Some(info) = info {
        state.shown = Some(*info);
    }
    1
}

/// A decoder on the card, for pictures of one format.
struct CardDecoder {
    raw: api::Decoder,
    format: VideoFormat,
    size: Size,
    interface: &'static Interface,
    device: Device,
}

// SAFETY: NVDEC ties a decoder to no thread, only to its context, which is
// made current around every call: FFmpeg gives back its pictures on
// whatever thread lets go of them.
unsafe impl Send for CardDecoder {}
// SAFETY: as above, and the driver locks its own calls.
unsafe impl Sync for CardDecoder {}

impl CardDecoder {
    /// Opens a decoder for pictures of `format`. The context of `device` is
    /// current.
    fn open(
        interface: &'static Interface,
        device: &Device,
        format: &VideoFormat,
    ) -> Result<Self, SessionError> {
        let size = accepted(format)?;
        let coded = Size::new(format.coded_width, format.coded_height);
        large_enough(coded, &capabilities(interface, device, format.codec)?)?;
        let mut info = api::CreateInfo {
            width: c_ulong::from(format.coded_width),
            height: c_ulong::from(format.coded_height),
            decode_surfaces: c_ulong::from(format.decode_surfaces.max(1)),
            codec: format.codec,
            chroma_format: format.chroma_format,
            creation_flags: api::PREFER_CUVID,
            bit_depth_minus_8: 0,
            intra_only: 0,
            max_width: c_ulong::from(format.coded_width),
            max_height: c_ulong::from(format.coded_height),
            reserved1: 0,
            display_area: short(format.display_area).ok_or(SessionError::TooLarge)?,
            output_format: api::SURFACE_NV12,
            deinterlace_mode: 0,
            // What is shown comes out as large as it is.
            target_width: c_ulong::from(size.width),
            target_height: c_ulong::from(size.height),
            output_surfaces: PICTURES_LENT,
            lock: ptr::null_mut(),
            target_area: api::ShortRectangle::default(),
            histogram: 0,
            features: 0,
            reserved2: [0; 3],
        };
        let mut raw = ptr::null_mut();
        // SAFETY: the context is current, the description lives through the
        // call, and the decoder is written where it is asked.
        let made = unsafe { (interface.functions.create_decoder)(&raw mut raw, &raw mut info) };
        device.check("opening a decoder on the card", made)?;
        Ok(Self {
            raw,
            format: *format,
            size,
            interface,
            device: device.clone(),
        })
    }

    /// Lends the picture that `shown` names, once the card has made it. The
    /// context is current.
    fn lend(self: &Arc<Self>, shown: &DisplayInfo) -> Result<Picture, SessionError> {
        let mut params = api::ProcessingParams::whole_picture();
        let (mut address, mut pitch) = (0, 0);
        // SAFETY: the decoder is alive and was given this picture to
        // decode. Where the picture is goes where it is asked.
        let mapped = unsafe {
            (self.interface.functions.map)(
                self.raw,
                shown.picture,
                &raw mut address,
                &raw mut pitch,
                &raw mut params,
            )
        };
        self.device
            .check("taking a picture from the card", mapped)?;
        // Owned from here on: whatever fails below, it is given back.
        let lent = Lent {
            decoder: Arc::clone(self),
            address,
        };
        if self.is_damaged(shown.picture)? {
            return Err(SessionError::Damaged);
        }
        Ok(Picture {
            size: self.size,
            pts: Duration::from_micros(u64::try_from(shown.timestamp).unwrap_or(0)),
            address,
            pitch: usize::try_from(pitch).map_err(|_| SessionError::TooLarge)?,
            lent,
        })
    }

    /// Whether the card made up some of `picture`, for what its bitstream
    /// did not say.
    fn is_damaged(&self, picture: c_int) -> Result<bool, SessionError> {
        let mut status = api::DecodeStatus {
            status: 0,
            reserved: [0; 31],
            reserved_pointers: [ptr::null_mut(); 8],
        };
        // SAFETY: the decoder is alive, and the answer is written where it
        // is asked.
        let asked =
            unsafe { (self.interface.functions.status)(self.raw, picture, &raw mut status) };
        self.device
            .check("asking how a picture was decoded", asked)?;
        Ok(matches!(
            status.status,
            api::STATUS_ERROR | api::STATUS_CONCEALED
        ))
    }
}

impl Drop for CardDecoder {
    fn drop(&mut self) {
        let _current = self.device.current();
        // SAFETY: the decoder was made by this library, and every picture it
        // lent was given back: each held it alive.
        unsafe { (self.interface.functions.destroy_decoder)(self.raw) };
    }
}

/// A decoded picture, in memory of the card that the decoder lends: rows of
/// brightness, then rows of the two of chroma woven into one (NV12).
pub(super) struct Picture {
    pub(super) size: Size,
    pub(super) pts: Duration,
    /// Where the top row starts (`CUdeviceptr`).
    pub(super) address: u64,
    pub(super) pitch: usize,
    /// Keeps the memory for the picture.
    pub(super) lent: Lent,
}

/// Memory of a decoder's that holds a picture, given back when this goes.
pub(super) struct Lent {
    decoder: Arc<CardDecoder>,
    address: u64,
}

impl Drop for Lent {
    fn drop(&mut self) {
        let CardDecoder {
            raw,
            interface,
            device,
            ..
        } = &*self.decoder;
        let _current = device.current();
        // SAFETY: the decoder is alive, and lent this picture, which is
        // given back once. What the card was asked to do with it before
        // comes before what it is used for next: both are in the order of
        // the context.
        let returned = unsafe { (interface.functions.unmap)(*raw, self.address) };
        if let Err(failure) = device.check("giving a picture back", returned) {
            tracing::warn!(%failure, "a picture on the card was not given back to its decoder");
        }
    }
}

/// The size of the pictures of a stream of `format`, if this side decodes it.
fn accepted(format: &VideoFormat) -> Result<Size, SessionError> {
    if format.chroma_format != api::CHROMA_420
        || format.luma_depth_minus_8 != 0
        || format.chroma_depth_minus_8 != 0
    {
        return Err(SessionError::Samples);
    }
    let shown = size_of(format.display_area).ok_or(SessionError::TooLarge)?;
    let coded = Size::new(format.coded_width, format.coded_height);
    // The card is asked for room for both, and a stream may say of either
    // what it likes.
    let is_too_large =
        |size: Size| u64::from(size.width) * u64::from(size.height) > u64::from(MOST_PIXELS);
    if is_too_large(coded) || is_too_large(shown) {
        return Err(SessionError::TooLarge);
    }
    Ok(shown)
}

/// The size of `area`. None if it is no size a picture has.
fn size_of(area: Rectangle) -> Option<Size> {
    let length = |from: c_int, to: c_int| {
        let length = u32::try_from(to.checked_sub(from)?).ok()?;
        (length > 0).then_some(length)
    };
    Some(Size::new(
        length(area.left, area.right)?,
        length(area.top, area.bottom)?,
    ))
}

/// `area` as a decoder is told it.
fn short(area: Rectangle) -> Option<api::ShortRectangle> {
    let short = |side: c_int| c_short::try_from(side).ok();
    Some(api::ShortRectangle {
        left: short(area.left)?,
        top: short(area.top)?,
        right: short(area.right)?,
        bottom: short(area.bottom)?,
    })
}

/// Why a stream could not be decoded on the card.
#[derive(Debug, thiserror::Error)]
pub(in crate::backend) enum SessionError {
    /// NVDEC does not decode this kind of stream.
    #[error("NVDEC decodes no such codec")]
    NotACodec,
    /// The size of the frame or of its picture is none a stream has.
    #[error("the frame or its picture is larger than any the card takes")]
    TooLarge,
    /// The pictures are smaller than any the card takes of their codec.
    #[error(
        "the card decodes no pictures of {}x{} in this codec, but from {}x{} on",
        coded.width, coded.height, least.width, least.height
    )]
    TooSmall { coded: Size, least: Size },
    /// The pictures hold more than a screen is streamed with.
    #[error("the pictures are not of 8 bits a sample with colour at half the size")]
    Samples,
    /// The frame held nothing the card could make a picture of.
    #[error("no picture came of the frame")]
    NoPicture,
    /// Some of the picture is not what was encoded.
    #[error("the card could not decode the whole picture")]
    Damaged,
    /// A call into the driver failed.
    #[error(transparent)]
    Card(#[from] DeviceError),
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn area(left: c_int, top: c_int, right: c_int, bottom: c_int) -> Rectangle {
        Rectangle {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_picture_is_as_large_as_the_part_of_it_that_is_shown() {
        // 1080 rows are coded as 1088.
        assert_eq!(size_of(area(0, 0, 1920, 1080)), Some(Size::new(1920, 1080)));
        assert_eq!(size_of(area(8, 2, 1288, 722)), Some(Size::new(1280, 720)));
    }

    #[test]
    fn a_picture_smaller_than_the_card_takes_either_way_is_refused_with_the_least() {
        let mut caps = api::DecodeCaps::asked_of(api::CODEC_HEVC);
        // As an RTX 3060 Ti says of HEVC.
        (caps.min_width, caps.min_height) = (144, 144);

        assert!(large_enough(Size::new(144, 144), &caps).is_ok());
        for (width, height) in [(160, 96), (96, 160)] {
            let refused = large_enough(Size::new(width, height), &caps).unwrap_err();
            let why = refused.to_string();
            assert!(why.contains(&format!("{width}x{height}")), "{why}");
            assert!(why.contains("from 144x144 on"), "{why}");
        }
    }

    #[test]
    fn a_stream_of_larger_pictures_than_a_decoder_is_to_make_is_refused() {
        let accepted = |(coded_width, coded_height), display_area| {
            accepted(&VideoFormat {
                codec: api::CODEC_HEVC,
                frame_rate: [60, 1],
                progressive_sequence: 1,
                luma_depth_minus_8: 0,
                chroma_depth_minus_8: 0,
                decode_surfaces: 17,
                coded_width,
                coded_height,
                display_area,
                chroma_format: api::CHROMA_420,
                bitrate: 0,
                aspect_ratio: [16, 9],
                signal: [0; 4],
                header_length: 0,
            })
        };

        let of_8k = accepted((7_680, 4_352), area(0, 0, 7_680, 4_320));
        assert_eq!(of_8k.unwrap(), Size::new(7_680, 4_320));
        let beyond = [
            accepted((16_384, 8_192), area(0, 0, 16_384, 8_192)),
            // One that lies about the part that is shown.
            accepted((1_920, 1_088), area(0, 0, 32_000, 32_000)),
            accepted((c_uint::MAX, c_uint::MAX), area(0, 0, 1_920, 1_080)),
        ];
        for refused in beyond {
            assert!(
                matches!(refused, Err(SessionError::TooLarge)),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn a_part_that_holds_nothing_is_no_picture() {
        assert_eq!(size_of(area(0, 0, 0, 1080)), None);
        assert_eq!(size_of(area(0, 1080, 1920, 0)), None);
        assert_eq!(size_of(area(c_int::MIN, 0, c_int::MAX, 1)), None);
    }

    #[test]
    fn a_part_beyond_what_a_decoder_can_be_told_is_refused() {
        assert_eq!(
            short(area(0, 0, 1920, 1080)),
            Some(api::ShortRectangle {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080
            })
        );
        assert_eq!(short(area(0, 0, 40_000, 1080)), None);
    }
}

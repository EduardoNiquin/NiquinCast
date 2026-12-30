//! The part of NVDEC's own interface that the decoder calls: `cuviddec.h`
//! and `nvcuvid.h` of version 13.0 of NVIDIA's Video Codec SDK, as FFmpeg's
//! nv-codec-headers carry them (ADR 0060).
//!
//! Written by hand, field by field as the headers lay them out on 64-bit
//! Linux. Fields that are never touched are kept as numbers, so that each
//! structure has its size, which the tests hold it to. The driver's library
//! has no version to ask for: the structures only ever grew into what they
//! keep in reserve.

use std::ffi::{c_int, c_longlong, c_short, c_uint, c_ulong, c_void};
use std::ptr;

use super::super::cuda::CuResult;

/// `CUvideoparser`: what takes a stream apart into pictures.
pub(super) type Parser = *mut c_void;
/// `CUvideodecoder`: what decodes them on the card.
pub(super) type Decoder = *mut c_void;

/// `cudaVideoCodec_H264` and `cudaVideoCodec_HEVC`.
pub(super) const CODEC_H264: c_int = 4;
pub(super) const CODEC_HEVC: c_int = 8;
/// `cudaVideoChromaFormat_420`.
pub(super) const CHROMA_420: c_int = 1;
/// `cudaVideoSurfaceFormat_NV12`.
pub(super) const SURFACE_NV12: c_int = 0;
/// `cudaVideoCreate_PreferCUVID`: on the decoding engine of the card.
pub(super) const PREFER_CUVID: c_ulong = 4;

/// `CUVID_PKT_TIMESTAMP`: the packet says when its picture is shown.
pub(super) const PACKET_TIMESTAMP: c_ulong = 0x02;
/// `CUVID_PKT_ENDOFPICTURE`: the packet holds exactly one frame. Without
/// it, the parser waits for the next one to know where this one ends.
pub(super) const PACKET_END_OF_PICTURE: c_ulong = 0x08;

/// `cuvidDecodeStatus_Error` and `cuvidDecodeStatus_Error_Concealed`.
pub(super) const STATUS_ERROR: c_int = 8;
pub(super) const STATUS_CONCEALED: c_int = 9;

/// `CUVIDDECODECAPS`: a kind of stream, and what the card says of it.
#[repr(C)]
#[derive(Default)]
pub(super) struct DecodeCaps {
    codec: c_int,
    chroma_format: c_int,
    bit_depth_minus_8: c_uint,
    reserved1: [c_uint; 3],
    pub(super) is_supported: u8,
    engines: u8,
    /// A bit for each format it hands pictures out in.
    pub(super) output_formats: u16,
    max_width: c_uint,
    max_height: c_uint,
    max_macroblocks: c_uint,
    /// The least a picture may measure, as it is coded.
    pub(super) min_width: u16,
    pub(super) min_height: u16,
    histogram: [u8; 4],
    statistics: [u8; 4],
    reserved3: [c_uint; 9],
}

impl DecodeCaps {
    /// Asks about streams of `codec` with colour at half the size and 8
    /// bits a sample.
    pub(super) fn asked_of(codec: c_int) -> Self {
        Self {
            codec,
            chroma_format: CHROMA_420,
            ..Self::default()
        }
    }
}

/// A rectangle of a picture, as `CUVIDDECODECREATEINFO` holds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ShortRectangle {
    pub(super) left: c_short,
    pub(super) top: c_short,
    pub(super) right: c_short,
    pub(super) bottom: c_short,
}

/// `CUVIDDECODECREATEINFO`: the decoder that is wanted.
#[repr(C)]
pub(super) struct CreateInfo {
    pub(super) width: c_ulong,
    pub(super) height: c_ulong,
    /// Pictures the decoder keeps to decode later ones from.
    pub(super) decode_surfaces: c_ulong,
    pub(super) codec: c_int,
    pub(super) chroma_format: c_int,
    pub(super) creation_flags: c_ulong,
    pub(super) bit_depth_minus_8: c_ulong,
    pub(super) intra_only: c_ulong,
    pub(super) max_width: c_ulong,
    pub(super) max_height: c_ulong,
    pub(super) reserved1: c_ulong,
    /// The part of a decoded picture that is shown.
    pub(super) display_area: ShortRectangle,
    pub(super) output_format: c_int,
    pub(super) deinterlace_mode: c_int,
    /// What the part shown is scaled to.
    pub(super) target_width: c_ulong,
    pub(super) target_height: c_ulong,
    /// Pictures that are lent at a time.
    pub(super) output_surfaces: c_ulong,
    pub(super) lock: *mut c_void,
    pub(super) target_area: ShortRectangle,
    pub(super) histogram: c_ulong,
    pub(super) features: c_ulong,
    pub(super) reserved2: [c_ulong; 3],
}

/// `CUVIDPROCPARAMS`: how a decoded picture is handed out.
#[repr(C)]
pub(super) struct ProcessingParams {
    pub(super) progressive_frame: c_int,
    second_field: c_int,
    top_field_first: c_int,
    unpaired_field: c_int,
    reserved_flags: c_uint,
    reserved_zero: c_uint,
    raw_input: u64,
    raw_input_pitch: c_uint,
    raw_input_format: c_uint,
    raw_output: u64,
    raw_output_pitch: c_uint,
    reserved1: c_uint,
    /// The stream of CUDA it is done in: null for that of the context,
    /// which keeps the order of all that is asked of it.
    output_stream: *mut c_void,
    reserved: [c_uint; 46],
    reserved2: [*mut c_void; 2],
}

impl ProcessingParams {
    /// A whole picture, in the order of the context.
    pub(super) const fn whole_picture() -> Self {
        Self {
            progressive_frame: 1,
            second_field: 0,
            top_field_first: 0,
            unpaired_field: 0,
            reserved_flags: 0,
            reserved_zero: 0,
            raw_input: 0,
            raw_input_pitch: 0,
            raw_input_format: 0,
            raw_output: 0,
            raw_output_pitch: 0,
            reserved1: 0,
            output_stream: ptr::null_mut(),
            reserved: [0; 46],
            reserved2: [ptr::null_mut(); 2],
        }
    }
}

/// `CUVIDGETDECODESTATUS`: how the decoding of a picture went.
#[repr(C)]
pub(super) struct DecodeStatus {
    pub(super) status: c_int,
    pub(super) reserved: [c_uint; 31],
    pub(super) reserved_pointers: [*mut c_void; 8],
}

/// A rectangle of a picture, as `CUVIDEOFORMAT` holds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rectangle {
    pub(super) left: c_int,
    pub(super) top: c_int,
    pub(super) right: c_int,
    pub(super) bottom: c_int,
}

/// `CUVIDEOFORMAT`: what a stream says its pictures are.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct VideoFormat {
    pub(super) codec: c_int,
    pub(super) frame_rate: [c_uint; 2],
    pub(super) progressive_sequence: u8,
    pub(super) luma_depth_minus_8: u8,
    pub(super) chroma_depth_minus_8: u8,
    /// Pictures the decoder has to keep for the stream to decode.
    pub(super) decode_surfaces: u8,
    /// Size of what is coded, in whole blocks.
    pub(super) coded_width: c_uint,
    pub(super) coded_height: c_uint,
    /// The part of it that is shown.
    pub(super) display_area: Rectangle,
    pub(super) chroma_format: c_int,
    pub(super) bitrate: c_uint,
    pub(super) aspect_ratio: [c_int; 2],
    pub(super) signal: [u8; 4],
    pub(super) header_length: c_uint,
}

/// `PFNVIDSEQUENCECALLBACK`: the stream says what it is, or changes it.
pub(super) type OnSequence = unsafe extern "C" fn(*mut c_void, *mut VideoFormat) -> c_int;
/// `PFNVIDDECODECALLBACK`: a picture is to be decoded. What describes it,
/// `CUVIDPICPARAMS`, is handed on as it is.
pub(super) type OnDecode = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
/// `PFNVIDDISPLAYCALLBACK`: a picture is to be shown.
pub(super) type OnDisplay = unsafe extern "C" fn(*mut c_void, *mut DisplayInfo) -> c_int;

/// `CUVIDPARSERPARAMS`: the parser that is wanted.
#[repr(C)]
pub(super) struct ParserParams {
    pub(super) codec: c_int,
    pub(super) decode_surfaces: c_uint,
    /// Units of a timestamp in a second.
    pub(super) clock_rate: c_uint,
    pub(super) error_threshold: c_uint,
    /// Pictures that wait before they are shown, for the card to have work
    /// in advance.
    pub(super) display_delay: c_uint,
    pub(super) flags: c_uint,
    pub(super) reserved1: [c_uint; 4],
    /// Handed to every callback.
    pub(super) user: *mut c_void,
    pub(super) on_sequence: Option<OnSequence>,
    pub(super) on_decode: Option<OnDecode>,
    pub(super) on_display: Option<OnDisplay>,
    pub(super) reserved2: [*mut c_void; 8],
}

/// `CUVIDSOURCEDATAPACKET`: a piece of a stream.
#[repr(C)]
pub(super) struct Packet {
    pub(super) flags: c_ulong,
    pub(super) size: c_ulong,
    pub(super) data: *const u8,
    pub(super) timestamp: c_longlong,
}

/// `CUVIDPARSERDISPINFO`: a picture to show.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct DisplayInfo {
    /// Which of the decoder's pictures.
    pub(super) picture: c_int,
    progressive_frame: c_int,
    top_field_first: c_int,
    repeat_first_field: c_int,
    pub(super) timestamp: c_longlong,
}

/// The functions of the library that are called.
pub(super) struct Functions {
    /// `cuvidGetDecoderCaps`.
    pub(super) capabilities: unsafe extern "C" fn(*mut DecodeCaps) -> CuResult,
    /// `cuvidCreateDecoder`.
    pub(super) create_decoder: unsafe extern "C" fn(*mut Decoder, *mut CreateInfo) -> CuResult,
    /// `cuvidDestroyDecoder`.
    pub(super) destroy_decoder: unsafe extern "C" fn(Decoder) -> CuResult,
    /// `cuvidDecodePicture`.
    pub(super) decode: unsafe extern "C" fn(Decoder, *mut c_void) -> CuResult,
    /// `cuvidGetDecodeStatus`.
    pub(super) status: unsafe extern "C" fn(Decoder, c_int, *mut DecodeStatus) -> CuResult,
    /// `cuvidMapVideoFrame64`.
    pub(super) map: unsafe extern "C" fn(
        Decoder,
        c_int,
        *mut u64,
        *mut c_uint,
        *mut ProcessingParams,
    ) -> CuResult,
    /// `cuvidUnmapVideoFrame64`.
    pub(super) unmap: unsafe extern "C" fn(Decoder, u64) -> CuResult,
    /// `cuvidCreateVideoParser`.
    pub(super) create_parser: unsafe extern "C" fn(*mut Parser, *mut ParserParams) -> CuResult,
    /// `cuvidParseVideoData`.
    pub(super) parse: unsafe extern "C" fn(Parser, *mut Packet) -> CuResult,
    /// `cuvidDestroyVideoParser`.
    pub(super) destroy_parser: unsafe extern "C" fn(Parser) -> CuResult,
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    /// As the headers' own fields add up on 64-bit Linux.
    #[test]
    fn every_structure_has_the_size_of_the_drivers() {
        assert_eq!(size_of::<DecodeCaps>(), 88);
        assert_eq!(size_of::<CreateInfo>(), 176);
        assert_eq!(size_of::<ProcessingParams>(), 264);
        assert_eq!(size_of::<DecodeStatus>(), 192);
        assert_eq!(size_of::<VideoFormat>(), 64);
        assert_eq!(size_of::<ParserParams>(), 136);
        assert_eq!(size_of::<Packet>(), 32);
        assert_eq!(size_of::<DisplayInfo>(), 24);
    }

    #[test]
    fn the_fields_that_are_read_and_set_lie_where_the_driver_looks() {
        assert_eq!(offset_of!(DecodeCaps, is_supported), 24);
        assert_eq!(offset_of!(DecodeCaps, output_formats), 26);
        assert_eq!(offset_of!(DecodeCaps, min_width), 40);
        assert_eq!(offset_of!(DecodeCaps, min_height), 42);
        assert_eq!(offset_of!(CreateInfo, display_area), 80);
        assert_eq!(offset_of!(CreateInfo, output_format), 88);
        assert_eq!(offset_of!(CreateInfo, output_surfaces), 112);
        assert_eq!(offset_of!(ProcessingParams, output_stream), 56);
        assert_eq!(offset_of!(VideoFormat, decode_surfaces), 15);
        assert_eq!(offset_of!(VideoFormat, display_area), 24);
        assert_eq!(offset_of!(VideoFormat, chroma_format), 40);
        assert_eq!(offset_of!(ParserParams, user), 40);
        assert_eq!(offset_of!(ParserParams, on_display), 64);
        assert_eq!(offset_of!(Packet, timestamp), 24);
        assert_eq!(offset_of!(DisplayInfo, timestamp), 16);
    }
}

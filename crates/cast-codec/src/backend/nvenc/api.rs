//! The part of NVENC's own interface that the encoder calls: version 13.0
//! of `nvEncodeAPI.h`, NVIDIA's header, which FFmpeg's nv-codec-headers
//! carry (ADR 0036).
//!
//! Written by hand, field by field as the header lays them out on a
//! 64-bit system, which Linux and Windows lay out alike. Fields that are
//! never touched are kept as bytes, so that each structure has its size.
//! The tests hold every size, alignment and offset to what a compiler
//! made of the header itself.

use std::ffi::{c_char, c_int, c_void};

/// What every call returns: `NVENCSTATUS`.
pub(super) type Status = c_int;

/// `NV_ENC_SUCCESS`.
pub(super) const SUCCESS: Status = 0;

/// `NVENCAPI_MAJOR_VERSION` and `NVENCAPI_MINOR_VERSION` of the interface
/// these structures are of: a driver that serves this version or a later
/// one takes them.
pub(super) const MAJOR_VERSION: u32 = 13;
pub(super) const MINOR_VERSION: u32 = 0;

/// `NVENCAPI_VERSION`, as a session is opened with it.
pub(super) const API_VERSION: u32 = MAJOR_VERSION | (MINOR_VERSION << 24);

/// The version a structure is marked with, `NVENCAPI_STRUCT_VERSION`:
/// the interface's, the structure's own, and a mark the driver checks.
const fn struct_version(own: u32) -> u32 {
    API_VERSION | (own << 16) | (0x7 << 28)
}

/// The same, for the structures that carry the bit the driver takes for
/// their newer layout.
const fn newer_struct_version(own: u32) -> u32 {
    struct_version(own) | (1 << 31)
}

pub(super) const FUNCTION_LIST_VER: u32 = struct_version(2);
pub(super) const OPEN_SESSION_VER: u32 = struct_version(1);
pub(super) const CAPS_PARAM_VER: u32 = struct_version(1);
pub(super) const INITIALIZE_PARAMS_VER: u32 = newer_struct_version(7);
pub(super) const CONFIG_VER: u32 = newer_struct_version(9);
pub(super) const PRESET_CONFIG_VER: u32 = newer_struct_version(5);
pub(super) const RECONFIGURE_PARAMS_VER: u32 = newer_struct_version(2);
pub(super) const CREATE_INPUT_BUFFER_VER: u32 = struct_version(2);
pub(super) const CREATE_BITSTREAM_BUFFER_VER: u32 = struct_version(1);
pub(super) const LOCK_INPUT_BUFFER_VER: u32 = struct_version(1);
pub(super) const REGISTER_RESOURCE_VER: u32 = struct_version(5);
pub(super) const MAP_INPUT_RESOURCE_VER: u32 = struct_version(4);
pub(super) const PIC_PARAMS_VER: u32 = newer_struct_version(7);
pub(super) const LOCK_BITSTREAM_VER: u32 = newer_struct_version(2);

/// `GUID`: how the interface names codecs and presets.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Guid {
    pub(super) data1: u32,
    pub(super) data2: u16,
    pub(super) data3: u16,
    pub(super) data4: [u8; 8],
}

/// `NV_ENC_CODEC_H264_GUID`.
pub(super) const CODEC_H264: Guid = Guid {
    data1: 0x6bc8_2762,
    data2: 0x4e63,
    data3: 0x4ca4,
    data4: [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf],
};

/// `NV_ENC_CODEC_HEVC_GUID`.
pub(super) const CODEC_HEVC: Guid = Guid {
    data1: 0x790c_dc88,
    data2: 0x4522,
    data3: 0x4d7b,
    data4: [0x94, 0x25, 0xbd, 0xa9, 0x97, 0x5f, 0x76, 0x03],
};

/// `NV_ENC_PRESET_P1_GUID`: the fastest preset.
pub(super) const PRESET_P1: Guid = Guid {
    data1: 0xfc0a_8d3e,
    data2: 0x45f8,
    data3: 0x4cf8,
    data4: [0x80, 0xc7, 0x29, 0x88, 0x71, 0x59, 0x0e, 0xbf],
};

/// `NV_ENC_DEVICE_TYPE_CUDA`.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only the device of Linux, CUDA, uses it so far")
)]
pub(super) const DEVICE_TYPE_CUDA: u32 = 1;
/// `NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY`.
pub(super) const TUNING_ULTRA_LOW_LATENCY: u32 = 3;
/// `NV_ENC_PARAMS_RC_VBR`.
pub(super) const RC_VBR: u32 = 1;
/// `NV_ENC_MULTI_PASS_DISABLED`.
pub(super) const MULTI_PASS_DISABLED: u32 = 0;
/// `NV_ENC_TWO_PASS_QUARTER_RESOLUTION`: each picture is first encoded at half
/// its width and height, to find out what it will cost.
pub(super) const MULTI_PASS_QUARTER: u32 = 1;
/// `NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME`.
pub(super) const FRAME_FIELD_MODE_FRAME: u32 = 1;
/// `NVENC_INFINITE_GOPLENGTH`.
pub(super) const INFINITE_GOP: u32 = 0xffff_ffff;
/// `NV_ENC_BUFFER_FORMAT_ARGB`: a word of alpha, red, green and blue,
/// which lie in memory blue first.
pub(super) const BUFFER_FORMAT_ARGB: u32 = 0x0100_0000;
/// `NV_ENC_BUFFER_FORMAT_ABGR`: the same, red first in memory.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only the device of Linux, CUDA, uses it so far")
)]
pub(super) const BUFFER_FORMAT_ABGR: u32 = 0x1000_0000;
/// `NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR`.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only the device of Linux, CUDA, uses it so far")
)]
pub(super) const RESOURCE_TYPE_CUDA_DEVICE_POINTER: u32 = 1;
/// `NV_ENC_INPUT_IMAGE`.
pub(super) const BUFFER_USAGE_INPUT_IMAGE: u32 = 0;
/// `NV_ENC_PIC_STRUCT_FRAME`.
pub(super) const PIC_STRUCT_FRAME: u32 = 1;
/// `NV_ENC_PIC_FLAG_FORCEIDR`.
pub(super) const PIC_FLAG_FORCE_IDR: u32 = 0x2;
/// `NV_ENC_PIC_TYPE_I` and `NV_ENC_PIC_TYPE_IDR`: pictures that refer to
/// none before them.
pub(super) const PIC_TYPE_I: u32 = 2;
pub(super) const PIC_TYPE_IDR: u32 = 3;

/// `NV_ENC_CAPS_WIDTH_MAX` and `NV_ENC_CAPS_HEIGHT_MAX`.
pub(super) const CAPS_WIDTH_MAX: u32 = 16;
pub(super) const CAPS_HEIGHT_MAX: u32 = 17;
/// `NV_ENC_CAPS_SUPPORT_REF_PIC_INVALIDATION`.
pub(super) const CAPS_REFERENCE_INVALIDATION: u32 = 28;

/// The VUI's `video_format`: unspecified.
pub(super) const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
/// The VUI's `colour_primaries`: BT.709, as a screen's are.
pub(super) const PRIMARIES_BT709: u32 = 1;
/// The VUI's `transfer_characteristics`: sRGB (IEC 61966-2-1).
pub(super) const TRANSFER_SRGB: u32 = 13;
/// The VUI's `matrix_coefficients`: BT.601 (BT.470 BG), which NVENC turns
/// packed pixels into YUV with.
pub(super) const MATRIX_BT601: u32 = 5;

/// The table of the interface's functions, `NV_ENCODE_API_FUNCTION_LIST`,
/// which the library fills. Those that are never called are kept as
/// pointers of no type.
#[repr(C)]
pub(super) struct FunctionList {
    pub(super) version: u32,
    reserved: u32,
    unused_before_caps: [*mut c_void; 7],
    pub(super) get_encode_caps:
        Option<unsafe extern "C" fn(*mut c_void, Guid, *mut CapsParam, *mut c_int) -> Status>,
    unused_before_initialize: [*mut c_void; 3],
    pub(super) initialize_encoder:
        Option<unsafe extern "C" fn(*mut c_void, *mut InitializeParams) -> Status>,
    pub(super) create_input_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut CreateInputBuffer) -> Status>,
    pub(super) destroy_input_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    pub(super) create_bitstream_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut CreateBitstreamBuffer) -> Status>,
    pub(super) destroy_bitstream_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    pub(super) encode_picture: Option<unsafe extern "C" fn(*mut c_void, *mut PicParams) -> Status>,
    pub(super) lock_bitstream:
        Option<unsafe extern "C" fn(*mut c_void, *mut LockBitstream) -> Status>,
    pub(super) unlock_bitstream: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    pub(super) lock_input_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut LockInputBuffer) -> Status>,
    pub(super) unlock_input_buffer:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    unused_before_map: [*mut c_void; 4],
    pub(super) map_input_resource:
        Option<unsafe extern "C" fn(*mut c_void, *mut MapInputResource) -> Status>,
    pub(super) unmap_input_resource:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    pub(super) destroy_encoder: Option<unsafe extern "C" fn(*mut c_void) -> Status>,
    pub(super) invalidate_ref_frames: Option<unsafe extern "C" fn(*mut c_void, u64) -> Status>,
    pub(super) open_encode_session_ex:
        Option<unsafe extern "C" fn(*mut OpenSessionParams, *mut *mut c_void) -> Status>,
    pub(super) register_resource:
        Option<unsafe extern "C" fn(*mut c_void, *mut RegisterResource) -> Status>,
    pub(super) unregister_resource:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> Status>,
    pub(super) reconfigure_encoder:
        Option<unsafe extern "C" fn(*mut c_void, *mut ReconfigureParams) -> Status>,
    unused_before_last_error: [*mut c_void; 4],
    pub(super) get_last_error_string: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    unused_before_preset: [*mut c_void; 1],
    pub(super) get_encode_preset_config_ex:
        Option<unsafe extern "C" fn(*mut c_void, Guid, Guid, u32, *mut PresetConfig) -> Status>,
    unused_after: [*mut c_void; 3],
    reserved2: [*mut c_void; 275],
}

/// `NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS`.
#[repr(C)]
pub(super) struct OpenSessionParams {
    pub(super) version: u32,
    pub(super) device_type: u32,
    pub(super) device: *mut c_void,
    reserved: *mut c_void,
    pub(super) api_version: u32,
    reserved1: [u32; 253],
    reserved2: [*mut c_void; 64],
}

/// `NV_ENC_CAPS_PARAM`.
#[repr(C)]
pub(super) struct CapsParam {
    pub(super) version: u32,
    pub(super) caps_to_query: u32,
    reserved: [u32; 62],
}

/// `NV_ENC_INITIALIZE_PARAMS`.
#[repr(C)]
pub(super) struct InitializeParams {
    pub(super) version: u32,
    pub(super) encode_guid: Guid,
    pub(super) preset_guid: Guid,
    pub(super) encode_width: u32,
    pub(super) encode_height: u32,
    pub(super) dar_width: u32,
    pub(super) dar_height: u32,
    pub(super) frame_rate_num: u32,
    pub(super) frame_rate_den: u32,
    pub(super) enable_encode_async: u32,
    pub(super) enable_ptd: u32,
    /// `reportSliceOffsets` and the flags after it, a bit each.
    flags: u32,
    priv_data_size: u32,
    reserved: u32,
    priv_data: *mut c_void,
    pub(super) encode_config: *mut Config,
    pub(super) max_encode_width: u32,
    pub(super) max_encode_height: u32,
    /// `maxMEHintCountsPerBlock`.
    me_hint_counts: [[u32; 4]; 2],
    pub(super) tuning_info: u32,
    rest: [u8; 1660],
}

/// `NV_ENC_QP`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Qp {
    pub(super) inter_p: u32,
    pub(super) inter_b: u32,
    pub(super) intra: u32,
}

/// `NV_ENC_RC_PARAMS`.
#[repr(C)]
pub(super) struct RcParams {
    pub(super) version: u32,
    pub(super) rate_control_mode: u32,
    pub(super) const_qp: Qp,
    pub(super) average_bit_rate: u32,
    pub(super) max_bit_rate: u32,
    pub(super) vbv_buffer_size: u32,
    pub(super) vbv_initial_delay: u32,
    /// `enableMinQP` and the flags after it: see `RC_*`.
    pub(super) flags: u32,
    pub(super) min_qp: Qp,
    pub(super) max_qp: Qp,
    pub(super) initial_rc_qp: Qp,
    temporal_layer_idx_mask: u32,
    temporal_layer_qp: [u8; 8],
    target_quality: u8,
    target_quality_lsb: u8,
    pub(super) lookahead_depth: u16,
    low_delay_key_frame_scale: u8,
    dc_qp_index_offsets: [i8; 3],
    qp_map_mode: u32,
    pub(super) multi_pass: u32,
    rest: [u8; 24],
}

/// Bits of [`RcParams::flags`].
pub(super) const RC_ENABLE_MIN_QP: u32 = 1 << 0;
pub(super) const RC_ENABLE_INITIAL_QP: u32 = 1 << 2;
pub(super) const RC_ENABLE_LOOKAHEAD: u32 = 1 << 5;
pub(super) const RC_ZERO_REORDER_DELAY: u32 = 1 << 9;

/// `NV_ENC_CONFIG_H264_VUI_PARAMETERS`, which HEVC's are too.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(super) struct Vui {
    pub(super) overscan_info_present_flag: u32,
    pub(super) overscan_info: u32,
    pub(super) video_signal_type_present_flag: u32,
    pub(super) video_format: u32,
    pub(super) video_full_range_flag: u32,
    pub(super) colour_description_present_flag: u32,
    pub(super) colour_primaries: u32,
    pub(super) transfer_characteristics: u32,
    pub(super) colour_matrix: u32,
    pub(super) chroma_sample_location_flag: u32,
    pub(super) chroma_sample_location_top: u32,
    pub(super) chroma_sample_location_bot: u32,
    pub(super) bitstream_restriction_flag: u32,
    pub(super) timing_info_present_flag: u32,
    pub(super) num_unit_in_ticks: u32,
    pub(super) time_scale: u32,
    reserved: [u32; 12],
}

/// `NV_ENC_CONFIG_H264`, as far as the encoder sets it.
#[repr(C, align(8))]
pub(super) struct H264Config {
    /// `enableTemporalSVC` and the flags after it: see `H264_*`.
    pub(super) flags: u32,
    pub(super) level: u32,
    pub(super) idr_period: u32,
    separate_colour_plane_flag: u32,
    disable_deblocking_filter_idc: u32,
    num_temporal_layers: u32,
    sps_id: u32,
    pps_id: u32,
    adaptive_transform_mode: u32,
    fmo_mode: u32,
    bdirect_mode: u32,
    entropy_coding_mode: u32,
    stereo_mode: u32,
    intra_refresh_period: u32,
    intra_refresh_cnt: u32,
    pub(super) max_num_ref_frames: u32,
    pub(super) slice_mode: u32,
    pub(super) slice_mode_data: u32,
    pub(super) vui: Vui,
    rest: [u8; 1608],
}

/// Bits of [`H264Config::flags`].
pub(super) const H264_OUTPUT_PICTURE_TIMING_SEI: u32 = 1 << 5;
pub(super) const H264_DISABLE_SPS_PPS: u32 = 1 << 7;
pub(super) const H264_REPEAT_SPS_PPS: u32 = 1 << 12;

/// `NV_ENC_CONFIG_HEVC`, as far as the encoder sets it.
#[repr(C, align(8))]
pub(super) struct HevcConfig {
    pub(super) level: u32,
    pub(super) tier: u32,
    min_cu_size: u32,
    max_cu_size: u32,
    /// `useConstrainedIntraPred` and the flags after it: see `HEVC_*`.
    pub(super) flags: u32,
    pub(super) idr_period: u32,
    intra_refresh_period: u32,
    intra_refresh_cnt: u32,
    pub(super) max_num_ref_frames_in_dpb: u32,
    ltr_num_frames: u32,
    vps_id: u32,
    sps_id: u32,
    pps_id: u32,
    pub(super) slice_mode: u32,
    pub(super) slice_mode_data: u32,
    max_temporal_layers_minus1: u32,
    pub(super) vui: Vui,
    rest: [u8; 1384],
}

/// Bits of [`HevcConfig::flags`].
pub(super) const HEVC_OUTPUT_PICTURE_TIMING_SEI: u32 = 1 << 3;
pub(super) const HEVC_DISABLE_SPS_PPS: u32 = 1 << 6;
pub(super) const HEVC_REPEAT_SPS_PPS: u32 = 1 << 7;

/// `NV_ENC_CODEC_CONFIG`: what is said of one codec.
#[repr(C)]
pub(super) union CodecConfig {
    pub(super) h264: std::mem::ManuallyDrop<H264Config>,
    pub(super) hevc: std::mem::ManuallyDrop<HevcConfig>,
    reserved: [u32; 320],
}

/// `NV_ENC_CONFIG`.
#[repr(C)]
pub(super) struct Config {
    pub(super) version: u32,
    pub(super) profile_guid: Guid,
    pub(super) gop_length: u32,
    pub(super) frame_interval_p: i32,
    mono_chrome_encoding: u32,
    pub(super) frame_field_mode: u32,
    mv_precision: u32,
    pub(super) rc_params: RcParams,
    pub(super) codec: CodecConfig,
    reserved: [u32; 278],
    reserved2: [*mut c_void; 64],
}

/// `NV_ENC_PRESET_CONFIG`.
#[repr(C)]
pub(super) struct PresetConfig {
    pub(super) version: u32,
    reserved: u32,
    pub(super) preset_cfg: Config,
    reserved1: [u32; 256],
    reserved2: [*mut c_void; 64],
}

/// `NV_ENC_RECONFIGURE_PARAMS`.
#[repr(C)]
pub(super) struct ReconfigureParams {
    pub(super) version: u32,
    reserved: u32,
    pub(super) re_init_encode_params: InitializeParams,
    /// `resetEncoder` and `forceIDR`, a bit each: none is set, so that the
    /// stream goes on as it was.
    flags: u32,
    reserved2: u32,
}

/// `NV_ENC_CREATE_INPUT_BUFFER`.
#[repr(C)]
pub(super) struct CreateInputBuffer {
    pub(super) version: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    memory_heap: u32,
    pub(super) buffer_fmt: u32,
    reserved: u32,
    pub(super) input_buffer: *mut c_void,
    sys_mem_buffer: *mut c_void,
    reserved1: [u32; 58],
    reserved2: [*mut c_void; 63],
}

/// `NV_ENC_CREATE_BITSTREAM_BUFFER`.
#[repr(C)]
pub(super) struct CreateBitstreamBuffer {
    pub(super) version: u32,
    size: u32,
    memory_heap: u32,
    reserved: u32,
    pub(super) bitstream_buffer: *mut c_void,
    bitstream_buffer_ptr: *mut c_void,
    reserved1: [u32; 58],
    reserved2: [*mut c_void; 64],
}

/// `NV_ENC_LOCK_INPUT_BUFFER`.
#[repr(C)]
pub(super) struct LockInputBuffer {
    pub(super) version: u32,
    /// `doNotWait`, a bit: never set.
    flags: u32,
    pub(super) input_buffer: *mut c_void,
    pub(super) buffer_data_ptr: *mut c_void,
    pub(super) pitch: u32,
    reserved1: [u32; 251],
    reserved2: [*mut c_void; 64],
}

/// `NV_ENC_REGISTER_RESOURCE`.
#[repr(C)]
pub(super) struct RegisterResource {
    pub(super) version: u32,
    pub(super) resource_type: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pitch: u32,
    sub_resource_index: u32,
    pub(super) resource_to_register: *mut c_void,
    pub(super) registered_resource: *mut c_void,
    pub(super) buffer_format: u32,
    pub(super) buffer_usage: u32,
    input_fence_point: *mut c_void,
    chroma_offset: [u32; 2],
    chroma_offset_in: [u32; 2],
    reserved1: [u32; 244],
    reserved2: [*mut c_void; 61],
}

/// `NV_ENC_MAP_INPUT_RESOURCE`.
#[repr(C)]
pub(super) struct MapInputResource {
    pub(super) version: u32,
    sub_resource_index: u32,
    input_resource: *mut c_void,
    pub(super) registered_resource: *mut c_void,
    pub(super) mapped_resource: *mut c_void,
    pub(super) mapped_buffer_fmt: u32,
    reserved1: [u32; 251],
    reserved2: [*mut c_void; 63],
}

/// `NV_ENC_PIC_PARAMS`.
#[repr(C)]
pub(super) struct PicParams {
    pub(super) version: u32,
    pub(super) input_width: u32,
    pub(super) input_height: u32,
    pub(super) input_pitch: u32,
    pub(super) encode_pic_flags: u32,
    pub(super) frame_idx: u32,
    pub(super) input_time_stamp: u64,
    input_duration: u64,
    pub(super) input_buffer: *mut c_void,
    pub(super) output_bitstream: *mut c_void,
    completion_event: *mut c_void,
    pub(super) buffer_fmt: u32,
    pub(super) picture_struct: u32,
    picture_type: u32,
    /// `codecPicParams` and what follows it: nothing of it is set.
    rest: [u8; 3284],
}

/// `NV_ENC_LOCK_BITSTREAM`.
#[repr(C)]
pub(super) struct LockBitstream {
    pub(super) version: u32,
    /// `doNotWait` and the flags after it: none is set.
    flags: u32,
    pub(super) output_bitstream: *mut c_void,
    slice_offsets: *mut u32,
    frame_idx: u32,
    hw_encode_status: u32,
    num_slices: u32,
    pub(super) bitstream_size_in_bytes: u32,
    pub(super) output_time_stamp: u64,
    output_duration: u64,
    pub(super) bitstream_buffer_ptr: *mut c_void,
    pub(super) picture_type: u32,
    picture_struct: u32,
    pub(super) frame_avg_qp: u32,
    rest: [u8; 1468],
}

/// A structure of the interface with every field zero, as the interface
/// asks of the fields a caller does not set.
///
/// Every type here is plain data, for which zero is a valid value: numbers,
/// pointers, and functions that may be missing.
#[allow(
    unsafe_code,
    reason = "every field of a structure of the interface may be zero"
)]
pub(super) fn zeroed<T: PlainData>() -> T {
    // SAFETY: `PlainData` is implemented only by the structures of this
    // module, all of whose fields are numbers, raw pointers, optional
    // function pointers or arrays and unions of those, for which every
    // byte zero is a value.
    unsafe { std::mem::zeroed() }
}

/// The structures [`zeroed`] may make.
pub(super) trait PlainData {}

impl PlainData for FunctionList {}
impl PlainData for Vui {}
impl PlainData for OpenSessionParams {}
impl PlainData for CapsParam {}
impl PlainData for InitializeParams {}
impl PlainData for Config {}
impl PlainData for PresetConfig {}
impl PlainData for ReconfigureParams {}
impl PlainData for CreateInputBuffer {}
impl PlainData for CreateBitstreamBuffer {}
impl PlainData for LockInputBuffer {}
impl PlainData for RegisterResource {}
impl PlainData for MapInputResource {}
impl PlainData for PicParams {}
impl PlainData for LockBitstream {}

#[cfg(test)]
mod tests;

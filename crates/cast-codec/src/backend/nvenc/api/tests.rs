//! The structures of the interface, held to what a compiler made of the
//! header: `nvEncodeAPI.h` of FFmpeg's nv-codec-headers at the tag
//! `n13.0.19.0` (and `n13.1.15.0`, whose layouts are the same), compiled
//! by GCC 15 for x86-64 with a program that prints `sizeof`, `alignof`,
//! `offsetof`, the bit each flag sets, and the value of each constant.
//! ADR 0036 says how to make the numbers again.

use std::mem::{align_of, offset_of, size_of};

use super::*;

/// Size and alignment of `T`.
fn shape<T>() -> (usize, usize) {
    (size_of::<T>(), align_of::<T>())
}

#[test]
fn every_structure_has_the_size_and_alignment_of_the_header() {
    assert_eq!(shape::<Guid>(), (16, 4));
    assert_eq!(shape::<FunctionList>(), (2552, 8));
    assert_eq!(shape::<OpenSessionParams>(), (1552, 8));
    assert_eq!(shape::<CapsParam>(), (256, 4));
    assert_eq!(shape::<InitializeParams>(), (1800, 8));
    assert_eq!(shape::<Qp>(), (12, 4));
    assert_eq!(shape::<RcParams>(), (128, 4));
    assert_eq!(shape::<Vui>(), (112, 4));
    assert_eq!(shape::<H264Config>(), (1792, 8));
    assert_eq!(shape::<HevcConfig>(), (1560, 8));
    assert_eq!(shape::<CodecConfig>(), (1792, 8));
    assert_eq!(shape::<Config>(), (3584, 8));
    assert_eq!(shape::<PresetConfig>(), (5128, 8));
    assert_eq!(shape::<ReconfigureParams>(), (1816, 8));
    assert_eq!(shape::<CreateInputBuffer>(), (776, 8));
    assert_eq!(shape::<CreateBitstreamBuffer>(), (776, 8));
    assert_eq!(shape::<LockInputBuffer>(), (1544, 8));
    assert_eq!(shape::<RegisterResource>(), (1536, 8));
    assert_eq!(shape::<MapInputResource>(), (1544, 8));
    assert_eq!(shape::<PicParams>(), (3360, 8));
    assert_eq!(shape::<LockBitstream>(), (1544, 8));
}

#[test]
fn every_function_called_is_where_the_header_puts_it() {
    let offsets = [
        offset_of!(FunctionList, get_encode_caps),
        offset_of!(FunctionList, initialize_encoder),
        offset_of!(FunctionList, create_input_buffer),
        offset_of!(FunctionList, destroy_input_buffer),
        offset_of!(FunctionList, create_bitstream_buffer),
        offset_of!(FunctionList, destroy_bitstream_buffer),
        offset_of!(FunctionList, encode_picture),
        offset_of!(FunctionList, lock_bitstream),
        offset_of!(FunctionList, unlock_bitstream),
        offset_of!(FunctionList, lock_input_buffer),
        offset_of!(FunctionList, unlock_input_buffer),
        offset_of!(FunctionList, map_input_resource),
        offset_of!(FunctionList, unmap_input_resource),
        offset_of!(FunctionList, destroy_encoder),
        offset_of!(FunctionList, invalidate_ref_frames),
        offset_of!(FunctionList, open_encode_session_ex),
        offset_of!(FunctionList, register_resource),
        offset_of!(FunctionList, unregister_resource),
        offset_of!(FunctionList, reconfigure_encoder),
        offset_of!(FunctionList, get_last_error_string),
        offset_of!(FunctionList, get_encode_preset_config_ex),
    ];

    assert_eq!(
        offsets,
        [
            64, 96, 104, 112, 120, 128, 136, 144, 152, 160, 168, 208, 216, 224, 232, 240, 248, 256,
            264, 304, 320
        ]
    );
}

#[test]
fn every_field_of_the_session_and_its_setup_is_where_the_header_puts_it() {
    let offsets = [
        offset_of!(OpenSessionParams, device_type),
        offset_of!(OpenSessionParams, device),
        offset_of!(OpenSessionParams, api_version),
        offset_of!(CapsParam, caps_to_query),
        offset_of!(InitializeParams, encode_guid),
        offset_of!(InitializeParams, preset_guid),
        offset_of!(InitializeParams, encode_width),
        offset_of!(InitializeParams, encode_height),
        offset_of!(InitializeParams, dar_width),
        offset_of!(InitializeParams, dar_height),
        offset_of!(InitializeParams, frame_rate_num),
        offset_of!(InitializeParams, frame_rate_den),
        offset_of!(InitializeParams, enable_encode_async),
        offset_of!(InitializeParams, enable_ptd),
        offset_of!(InitializeParams, encode_config),
        offset_of!(InitializeParams, max_encode_width),
        offset_of!(InitializeParams, max_encode_height),
        offset_of!(InitializeParams, tuning_info),
    ];
    assert_eq!(
        offsets,
        [
            4, 8, 24, 4, 4, 20, 36, 40, 44, 48, 52, 56, 60, 64, 88, 96, 100, 136
        ]
    );
}

#[test]
fn every_field_of_the_configuration_is_where_the_header_puts_it() {
    let offsets = [
        offset_of!(RcParams, rate_control_mode),
        offset_of!(RcParams, const_qp),
        offset_of!(RcParams, average_bit_rate),
        offset_of!(RcParams, max_bit_rate),
        offset_of!(RcParams, vbv_buffer_size),
        offset_of!(RcParams, vbv_initial_delay),
        offset_of!(RcParams, flags),
        offset_of!(RcParams, min_qp),
        offset_of!(RcParams, max_qp),
        offset_of!(RcParams, initial_rc_qp),
        offset_of!(RcParams, lookahead_depth),
        offset_of!(RcParams, multi_pass),
    ];
    assert_eq!(offsets, [4, 8, 20, 24, 28, 32, 36, 40, 52, 64, 90, 100]);

    let offsets = [
        offset_of!(Vui, video_signal_type_present_flag),
        offset_of!(Vui, video_format),
        offset_of!(Vui, video_full_range_flag),
        offset_of!(Vui, colour_description_present_flag),
        offset_of!(Vui, colour_primaries),
        offset_of!(Vui, transfer_characteristics),
        offset_of!(Vui, colour_matrix),
        offset_of!(Vui, bitstream_restriction_flag),
        offset_of!(Vui, time_scale),
    ];
    assert_eq!(offsets, [8, 12, 16, 20, 24, 28, 32, 48, 60]);

    let offsets = [
        offset_of!(H264Config, flags),
        offset_of!(H264Config, level),
        offset_of!(H264Config, idr_period),
        offset_of!(H264Config, max_num_ref_frames),
        offset_of!(H264Config, slice_mode),
        offset_of!(H264Config, slice_mode_data),
        offset_of!(H264Config, vui),
    ];
    assert_eq!(offsets, [0, 4, 8, 60, 64, 68, 72]);

    let offsets = [
        offset_of!(HevcConfig, level),
        offset_of!(HevcConfig, tier),
        offset_of!(HevcConfig, flags),
        offset_of!(HevcConfig, idr_period),
        offset_of!(HevcConfig, max_num_ref_frames_in_dpb),
        offset_of!(HevcConfig, slice_mode),
        offset_of!(HevcConfig, slice_mode_data),
        offset_of!(HevcConfig, vui),
    ];
    assert_eq!(offsets, [0, 4, 16, 20, 32, 52, 56, 64]);

    let offsets = [
        offset_of!(Config, profile_guid),
        offset_of!(Config, gop_length),
        offset_of!(Config, frame_interval_p),
        offset_of!(Config, frame_field_mode),
        offset_of!(Config, rc_params),
        offset_of!(Config, codec),
        offset_of!(PresetConfig, preset_cfg),
        offset_of!(ReconfigureParams, re_init_encode_params),
        offset_of!(ReconfigureParams, flags),
    ];
    assert_eq!(offsets, [4, 20, 24, 32, 40, 168, 8, 8, 1808]);
}

#[test]
fn every_field_of_the_buffers_and_pictures_is_where_the_header_puts_it() {
    let offsets = [
        offset_of!(CreateInputBuffer, width),
        offset_of!(CreateInputBuffer, height),
        offset_of!(CreateInputBuffer, buffer_fmt),
        offset_of!(CreateInputBuffer, input_buffer),
        offset_of!(CreateBitstreamBuffer, bitstream_buffer),
        offset_of!(LockInputBuffer, input_buffer),
        offset_of!(LockInputBuffer, buffer_data_ptr),
        offset_of!(LockInputBuffer, pitch),
    ];
    assert_eq!(offsets, [4, 8, 16, 24, 16, 8, 16, 24]);

    let offsets = [
        offset_of!(RegisterResource, resource_type),
        offset_of!(RegisterResource, width),
        offset_of!(RegisterResource, height),
        offset_of!(RegisterResource, pitch),
        offset_of!(RegisterResource, resource_to_register),
        offset_of!(RegisterResource, registered_resource),
        offset_of!(RegisterResource, buffer_format),
        offset_of!(RegisterResource, buffer_usage),
        offset_of!(MapInputResource, registered_resource),
        offset_of!(MapInputResource, mapped_resource),
        offset_of!(MapInputResource, mapped_buffer_fmt),
    ];
    assert_eq!(offsets, [4, 8, 12, 16, 24, 32, 40, 44, 16, 24, 32]);

    let offsets = [
        offset_of!(PicParams, input_width),
        offset_of!(PicParams, input_height),
        offset_of!(PicParams, input_pitch),
        offset_of!(PicParams, encode_pic_flags),
        offset_of!(PicParams, frame_idx),
        offset_of!(PicParams, input_time_stamp),
        offset_of!(PicParams, input_buffer),
        offset_of!(PicParams, output_bitstream),
        offset_of!(PicParams, buffer_fmt),
        offset_of!(PicParams, picture_struct),
        offset_of!(LockBitstream, output_bitstream),
        offset_of!(LockBitstream, bitstream_size_in_bytes),
        offset_of!(LockBitstream, output_time_stamp),
        offset_of!(LockBitstream, bitstream_buffer_ptr),
        offset_of!(LockBitstream, picture_type),
        offset_of!(LockBitstream, frame_avg_qp),
    ];
    assert_eq!(
        offsets,
        [4, 8, 12, 16, 20, 24, 40, 48, 64, 68, 8, 36, 40, 56, 64, 72]
    );
}

#[test]
fn every_flag_is_the_bit_the_header_gives_it() {
    let rate_control = [
        RC_ENABLE_MIN_QP,
        RC_ENABLE_INITIAL_QP,
        RC_ENABLE_LOOKAHEAD,
        RC_ZERO_REORDER_DELAY,
    ];
    assert_eq!(rate_control, [1 << 0, 1 << 2, 1 << 5, 1 << 9]);

    let h264 = [
        H264_OUTPUT_PICTURE_TIMING_SEI,
        H264_DISABLE_SPS_PPS,
        H264_REPEAT_SPS_PPS,
    ];
    assert_eq!(h264, [1 << 5, 1 << 7, 1 << 12]);

    let hevc = [
        HEVC_OUTPUT_PICTURE_TIMING_SEI,
        HEVC_DISABLE_SPS_PPS,
        HEVC_REPEAT_SPS_PPS,
    ];
    assert_eq!(hevc, [1 << 3, 1 << 6, 1 << 7]);
}

#[test]
fn every_version_is_the_one_the_header_of_13_0_gives() {
    assert_eq!(API_VERSION, 13);
    let versions = [
        FUNCTION_LIST_VER,
        OPEN_SESSION_VER,
        CAPS_PARAM_VER,
        INITIALIZE_PARAMS_VER,
        CONFIG_VER,
        PRESET_CONFIG_VER,
        RECONFIGURE_PARAMS_VER,
        CREATE_INPUT_BUFFER_VER,
        CREATE_BITSTREAM_BUFFER_VER,
        LOCK_INPUT_BUFFER_VER,
        REGISTER_RESOURCE_VER,
        MAP_INPUT_RESOURCE_VER,
        PIC_PARAMS_VER,
        LOCK_BITSTREAM_VER,
    ];

    assert_eq!(
        versions,
        [
            1_879_179_277,
            1_879_113_741,
            1_879_113_741,
            4_026_990_605,
            4_027_121_677,
            4_026_859_533,
            4_026_662_925,
            1_879_179_277,
            1_879_113_741,
            1_879_113_741,
            1_879_375_885,
            1_879_310_349,
            4_026_990_605,
            4_026_662_925,
        ]
    );
}

#[test]
fn every_constant_is_the_value_the_header_gives() {
    let values = [
        DEVICE_TYPE_CUDA,
        TUNING_ULTRA_LOW_LATENCY,
        RC_VBR,
        MULTI_PASS_DISABLED,
        MULTI_PASS_QUARTER,
        FRAME_FIELD_MODE_FRAME,
        INFINITE_GOP,
        BUFFER_FORMAT_ARGB,
        BUFFER_FORMAT_ABGR,
        RESOURCE_TYPE_CUDA_DEVICE_POINTER,
        BUFFER_USAGE_INPUT_IMAGE,
        PIC_STRUCT_FRAME,
        PIC_FLAG_FORCE_IDR,
        PIC_TYPE_I,
        PIC_TYPE_IDR,
        CAPS_REFERENCE_INVALIDATION,
        VIDEO_FORMAT_UNSPECIFIED,
        PRIMARIES_BT709,
        TRANSFER_SRGB,
        MATRIX_BT601,
    ];

    assert_eq!(
        values,
        [
            1,
            3,
            1,
            0,
            1,
            1,
            4_294_967_295,
            16_777_216,
            268_435_456,
            1,
            0,
            1,
            2,
            2,
            3,
            28,
            5,
            1,
            13,
            5
        ]
    );
    assert_eq!(SUCCESS, 0);
}

#[test]
fn every_guid_is_the_one_the_header_gives() {
    let bytes = |guid: Guid| {
        use std::fmt::Write;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&guid.data1.to_be_bytes());
        bytes.extend_from_slice(&guid.data2.to_be_bytes());
        bytes.extend_from_slice(&guid.data3.to_be_bytes());
        bytes.extend_from_slice(&guid.data4);
        bytes.iter().fold(String::new(), |mut text, byte| {
            write!(text, "{byte:02x}").unwrap();
            text
        })
    };

    assert_eq!(bytes(CODEC_H264), "6bc827624e634ca4aa851e50f321f6bf");
    assert_eq!(bytes(CODEC_HEVC), "790cdc8845224d7b9425bda9975f7603");
    assert_eq!(bytes(PRESET_P1), "fc0a8d3e45f84cf880c7298871590ebf");
}

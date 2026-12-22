//! These read the streams kept in `testdata`, so they need no card.

use cast_frame::FrameBuffer;

use super::super::super::testdata::{self, Color};
use super::*;

/// The decoder of `codec`, in a build of FFmpeg that has one.
fn decoder(codec: Codec) -> Option<FfmpegDecoder> {
    FfmpegDecoder::every(None)
        .into_iter()
        .find(|decoder| decoder.codec() == codec)
}

/// The sample at column `x` and row `y` of a plane `columns` wide.
fn sample(plane: &[u8], columns: u32, x: u32, y: u32) -> u8 {
    plane[usize::try_from(y * columns + x).unwrap()]
}

/// What `frame` holds at the middle of each quarter, as brightness and the
/// two of chroma.
fn quarters_of(frame: &Frame) -> [[u8; 3]; 4] {
    let FrameBuffer::Yuv420(planes) = frame.buffer() else {
        panic!("a video codec decoded to something other than planes");
    };
    let size = frame.size();
    let chroma = planes.chroma_size();
    let middles = [(1, 1), (3, 1), (1, 3), (3, 3)];
    middles.map(|(column, row)| {
        let (x, y) = (size.width * column / 4, size.height * row / 4);
        let (chroma_x, chroma_y) = (chroma.width * column / 4, chroma.height * row / 4);
        [
            sample(planes.luma(), size.width, x, y),
            sample(planes.chroma_blue(), chroma.width, chroma_x, chroma_y),
            sample(planes.chroma_red(), chroma.width, chroma_x, chroma_y),
        ]
    })
}

/// Whether what was decoded is the colour that was encoded, as near as a
/// codec that loses a little keeps it.
fn close(decoded: [u8; 3], color: Color) -> bool {
    decoded
        .iter()
        .zip(color.yuv)
        .all(|(&decoded, encoded)| decoded.abs_diff(encoded) <= 4)
}

#[test]
fn this_build_decodes_h264() {
    // Every system this is built for has a decoder of it. Of HEVC, not
    // every one does.
    assert!(decoder(Codec::H264).is_some());
}

#[test]
fn no_decoder_is_made_for_raw_pixels() {
    assert!(FfmpegDecoder::of(Codec::Raw, None).is_none());
}

/// The pictures `decoder` makes of the stream kept for its codec, each with
/// the number of the picture it is, going by its time.
fn pictures(decoder: &mut FfmpegDecoder) -> Vec<(u32, Frame)> {
    let stream = testdata::stream(decoder.codec()).unwrap();
    let numbered = |frame: Frame| {
        let number = (0..testdata::FRAMES).find(|&index| testdata::pts_of(index) == frame.pts());
        (
            number.expect("a picture came back with a time no frame had"),
            frame,
        )
    };
    stream
        .into_iter()
        .filter_map(|encoded| decoder.decode(encoded).unwrap())
        .map(numbered)
        .collect()
}

/// Asserts that every picture `decoder` made of its codec's stream is the
/// one of its time as it went in.
fn assert_each_is_as_it_went_in(pictures: &[(u32, Frame)], codec: Codec) {
    for (number, frame) in pictures {
        assert_eq!(frame.size(), testdata::SIZE);
        let came_back = quarters_of(frame);
        let went_in = testdata::quarters(*number);
        assert!(
            came_back
                .iter()
                .zip(went_in)
                .all(|(&came_back, color)| close(came_back, color)),
            "picture {number} of {codec:?} came back as {came_back:?}"
        );
    }
}

#[test]
fn every_picture_that_comes_back_is_the_one_of_its_time_as_it_went_in() {
    for mut decoder in FfmpegDecoder::every(None) {
        let codec = decoder.codec();

        let pictures = pictures(&mut decoder);

        assert_each_is_as_it_went_in(&pictures, codec);
    }
}

#[test]
fn pictures_come_in_order_and_at_most_a_frame_late() {
    for mut decoder in FfmpegDecoder::every(None) {
        let codec = decoder.codec();

        let numbers: Vec<u32> = pictures(&mut decoder)
            .iter()
            .map(|(number, _)| *number)
            .collect();

        // All of them, or all but the last, which a decoder that is a
        // frame late still holds.
        let on_time: Vec<u32> = (0..testdata::FRAMES).collect();
        assert!(
            numbers == on_time || numbers == on_time[..on_time.len() - 1],
            "the pictures of {codec:?} came back as {numbers:?}"
        );
    }
}

#[test]
fn a_frame_of_another_codec_is_refused() {
    let mut decoder = decoder(Codec::H264).unwrap();
    let frame = EncodedFrame {
        codec: Codec::Hevc,
        keyframe: true,
        pts: Duration::ZERO,
        data: Vec::new().into(),
    };

    let error = decoder.decode(frame).unwrap_err();

    assert!(
        matches!(
            error,
            CodecError::AnotherCodec {
                expected: Codec::H264,
                given: Codec::Hevc
            }
        ),
        "the frame was refused with {error:?}"
    );
}

#[test]
fn bytes_that_are_no_stream_are_an_error_and_the_decoder_goes_on_after_them() {
    let mut decoder = decoder(Codec::H264).unwrap();
    let stream = testdata::stream(Codec::H264).unwrap();
    let noise = EncodedFrame {
        data: vec![0x5A; 64].into(),
        ..stream[0].clone()
    };

    let error = decoder.decode(noise).unwrap_err();
    let after = pictures(&mut decoder);

    assert!(
        matches!(error, CodecError::Backend(_)),
        "the noise was refused with {error:?}"
    );
    assert!(
        after.len() >= 2,
        "{} pictures followed the noise",
        after.len()
    );
}

/// Windows has a graphics card that draws in software on every machine,
/// and decodes no video. A decoder given it has to decode all the same.
#[cfg(target_os = "windows")]
mod on_a_card_that_decodes_no_video {
    use cast_frame::GpuDevice;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
        ID3D11Multithread,
    };
    use windows::core::Interface;

    use super::*;

    /// The card that draws in software, set up as a renderer sets up the
    /// one it shares: for several threads.
    #[allow(unsafe_code, reason = "Direct3D is reached only through unsafe calls")]
    fn software_card() -> GpuDevice {
        let mut device = None;
        // SAFETY: asks for a device with no adapter, no software module and
        // no context; the device is written where it is asked for.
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
        let device: ID3D11Device = device.unwrap();
        // SAFETY: calls on a device and a context that are alive.
        unsafe {
            let protection: ID3D11Multithread =
                device.GetImmediateContext().unwrap().cast().unwrap();
            let _was_protected = protection.SetMultithreadProtected(true);
        }
        GpuDevice::new(device)
    }

    #[test]
    fn a_decoder_decodes_on_the_processor_and_every_picture_is_right() {
        let card = software_card();

        let decoders = FfmpegDecoder::every(Some(&card));

        let codecs: Vec<Codec> = decoders.iter().map(Decoder::codec).collect();
        assert_eq!(codecs, [Codec::Hevc, Codec::H264]);
        for mut decoder in decoders {
            let codec = decoder.codec();

            let pictures = pictures(&mut decoder);

            assert_eq!(pictures.len(), usize::try_from(testdata::FRAMES).unwrap());
            assert_each_is_as_it_went_in(&pictures, codec);
        }
    }
}

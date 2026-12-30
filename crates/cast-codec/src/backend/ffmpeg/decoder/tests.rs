//! These read the streams kept in `testdata`, so they need no card.

use super::super::super::testdata::{self, assert_each_is_as_it_went_in, pictures};
use super::*;

/// The decoder of `codec`, in a build of FFmpeg that has one.
fn decoder(codec: Codec) -> Option<FfmpegDecoder> {
    FfmpegDecoder::of(codec, None).ok()
}

/// A decoder of every codec this FFmpeg decodes, on `device` where it is
/// given one.
fn every(device: Option<&GpuDevice>) -> Vec<FfmpegDecoder> {
    let of = |codec| FfmpegDecoder::of(codec, device).ok();
    [Codec::Hevc, Codec::H264]
        .into_iter()
        .filter_map(of)
        .collect()
}

#[test]
fn this_build_decodes_h264() {
    // Every system this is built for has a decoder of it. Of HEVC, not
    // every one does.
    assert!(decoder(Codec::H264).is_some());
}

#[test]
fn no_decoder_is_made_for_raw_pixels() {
    assert!(FfmpegDecoder::of(Codec::Raw, None).is_err());
}

#[test]
fn every_picture_that_comes_back_is_the_one_of_its_time_as_it_went_in() {
    for mut decoder in every(None) {
        let codec = decoder.codec();

        let pictures = pictures(&mut decoder);

        assert_each_is_as_it_went_in(&pictures, codec);
    }
}

#[test]
fn pictures_come_in_order_and_at_most_a_frame_late() {
    for mut decoder in every(None) {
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
fn no_picture_of_the_stream_before_comes_after_another_has_begun() {
    for mut decoder in every(None) {
        let codec = decoder.codec();
        let stream = testdata::stream(codec).unwrap();
        for frame in &stream {
            decoder.decode(frame.clone()).unwrap();
        }

        decoder.begin_anew();
        let later = |frame: &EncodedFrame| EncodedFrame {
            pts: frame.pts + Duration::from_secs(10),
            ..frame.clone()
        };
        let made: Vec<Duration> = stream
            .iter()
            .filter_map(|frame| decoder.decode(later(frame)).unwrap())
            .map(|picture| picture.pts())
            .collect();

        assert!(made.len() >= 2, "{codec:?}: {made:?}");
        assert_eq!(made[0], Duration::from_secs(10), "{codec:?}");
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

#[test]
fn a_stream_of_larger_pictures_than_a_decoder_is_to_make_is_refused() {
    let stream = testdata::stream(Codec::H264).unwrap();
    let mut decoder = decoder(Codec::H264).unwrap();
    let size = pictures(&mut decoder)[0].1.size();
    let within = |most_pixels| {
        let mut decoder = FfmpegDecoder::within(most_pixels, Codec::H264, None).unwrap();
        let frames = stream.iter().cloned();
        let made: Vec<_> = frames.map(|frame| decoder.decode(frame)).collect();
        made.iter()
            .filter(|made| matches!(made, Ok(Some(_))))
            .count()
    };
    let pixels = size.width * size.height;

    // FFmpeg counts a little of what is around them.
    assert!(within(2 * pixels) >= 2);
    assert_eq!(within(pixels / 2), 0);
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

        let decoders = every(Some(&card));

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

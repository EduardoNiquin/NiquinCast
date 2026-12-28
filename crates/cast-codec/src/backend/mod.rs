//! Codec implementations.

#[cfg(all(target_os = "linux", any(feature = "nvdec", feature = "nvenc")))]
mod cuda;
#[cfg(feature = "ffmpeg")]
mod ffmpeg;
#[cfg(all(target_os = "linux", feature = "nvdec"))]
mod nvdec;
#[cfg(feature = "nvenc")]
mod nvenc;
pub mod raw;
#[cfg(test)]
#[cfg(any(feature = "ffmpeg", feature = "nvdec", feature = "nvenc"))]
mod testdata;

use cast_frame::{Codec, GpuDevice};

use crate::{Decoder, Encoder, Target};

/// The video codecs a decoder is looked for, most wanted first.
const DECODED: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// The encoders of this machine's hardware.
#[derive(Debug, Clone)]
pub struct Hardware {
    codecs: Vec<Codec>,
    /// The graphics card its encoders encode on, and take pictures on.
    #[cfg(feature = "nvenc")]
    device: Option<nvenc::Device>,
}

impl Hardware {
    /// Finds out which codecs the hardware of this machine encodes, by
    /// trying each on the graphics card it opens for them. That takes a
    /// moment, and is done once.
    ///
    /// A build without a backend, like a machine without such hardware,
    /// finds none.
    #[must_use]
    pub fn probe() -> Self {
        #[cfg(feature = "nvenc")]
        {
            let device = nvenc::Device::open()
                .inspect_err(|failure| {
                    tracing::info!(%failure, "this machine has no graphics card that NVENC encodes on");
                })
                .ok();
            let codecs = device.as_ref().map_or_else(Vec::new, nvenc::usable);
            // A card that encodes nothing is not held.
            let device = device.filter(|_| !codecs.is_empty());
            Self { codecs, device }
        }
        #[cfg(not(feature = "nvenc"))]
        Self { codecs: Vec::new() }
    }

    /// The codecs that were found, most wanted first.
    #[must_use]
    pub fn codecs(&self) -> &[Codec] {
        &self.codecs
    }

    /// The graphics card the encoders of this hardware take pictures on,
    /// if they take any: a capturer that puts its pictures there spares
    /// them the way through memory (ADR 0031).
    #[must_use]
    pub fn gpu_device(&self) -> Option<GpuDevice> {
        #[cfg(feature = "nvenc")]
        {
            self.device.as_ref().map(nvenc::Device::gpu_device)
        }
        #[cfg(not(feature = "nvenc"))]
        None
    }

    /// An encoder of each codec that was found, most wanted first, for a
    /// stream of `target`. An encoder holds nothing of the hardware until
    /// it encodes.
    #[must_use]
    pub fn encoders(&self, target: Target) -> Vec<Box<dyn Encoder>> {
        #[cfg(feature = "nvenc")]
        {
            let Some(device) = &self.device else {
                return Vec::new();
            };
            let encoder = |codec: &Codec| {
                let encoder = nvenc::NvencEncoder::of(*codec, target, device.clone())?;
                Some(Box::new(encoder) as Box<dyn Encoder>)
            };
            self.codecs.iter().filter_map(encoder).collect()
        }
        #[cfg(not(feature = "nvenc"))]
        {
            let _ = target;
            Vec::new()
        }
    }
}

/// A decoder for every video codec this build decodes on this machine, most
/// wanted first. Which codecs those are depends on the system and on its
/// graphics card.
///
/// Given the graphics card a renderer draws with, a decoder decodes on it
/// where the card decodes the stream, and its pictures stay there for the
/// renderer to show. Elsewhere it decodes on the processor.
///
/// Without a card given, every picture comes in memory. On Linux an NVIDIA
/// card that nobody shares decodes it all the same.
///
/// A build without a backend has none.
#[must_use]
pub fn decoders(device: Option<&GpuDevice>) -> Vec<Box<dyn Decoder>> {
    #[cfg(all(target_os = "linux", feature = "nvdec"))]
    let card = nvdec::Card::open(device)
        .inspect_err(|failure| {
            tracing::info!(%failure, "this machine has no graphics card that NVDEC decodes on");
        })
        .ok();
    let decoder = |codec: &Codec| -> Option<Box<dyn Decoder>> {
        #[cfg(all(target_os = "linux", feature = "nvdec"))]
        if let Some(decoder) = card.as_ref().and_then(|card| card.decoder(*codec)) {
            return Some(Box::new(decoder));
        }
        #[cfg(feature = "ffmpeg")]
        if let Some(decoder) = ffmpeg::FfmpegDecoder::of(*codec, device) {
            return Some(Box::new(decoder));
        }
        let _ = (codec, device);
        None
    };
    DECODED.iter().filter_map(decoder).collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn a_build_with_ffmpeg_has_a_decoder_of_h264_and_none_of_raw_pixels() {
        let codecs: Vec<Codec> = decoders(None)
            .iter()
            .map(|decoder| decoder.codec())
            .collect();

        // Every system this is built for decodes H.264. Raw pixels have a
        // decoder of their own, which is not found here.
        assert!(codecs.contains(&Codec::H264), "found {codecs:?}");
        assert!(!codecs.contains(&Codec::Raw), "found {codecs:?}");
        // One of each, whatever decodes it, for a host to choose from.
        let known: Vec<Codec> = DECODED
            .into_iter()
            .filter(|codec| codecs.contains(codec))
            .collect();
        assert_eq!(codecs, known);
    }

    #[test]
    fn a_machine_says_what_it_encodes_whether_or_not_it_has_a_card() {
        let target = Target {
            bitrate: NonZeroU32::new(2_000_000).unwrap(),
            frame_rate: NonZeroU32::new(60).unwrap(),
        };

        #[cfg(feature = "nvenc")]
        let _alone = nvenc::alone();
        // Where there is no card this is the way every start of a host
        // goes: asking must fail quietly, encoder by encoder.
        let hardware = Hardware::probe();

        let known = [Codec::Hevc, Codec::H264];
        let found = hardware.codecs();
        assert!(
            found.iter().all(|codec| known.contains(codec)),
            "found {found:?}"
        );
        let made: Vec<Codec> = hardware
            .encoders(target)
            .iter()
            .map(|encoder| encoder.codec())
            .collect();
        assert_eq!(made, found);
        // Where it found any, they take pictures on the card it holds.
        assert_eq!(hardware.gpu_device().is_some(), !found.is_empty());
    }

    /// On Windows FFmpeg is built for this program, so what it decodes is
    /// this project's to keep: both codecs a host may want.
    #[cfg(all(target_os = "windows", feature = "ffmpeg"))]
    #[test]
    fn the_ffmpeg_built_for_windows_decodes_hevc_and_h264() {
        let codecs: Vec<Codec> = decoders(None)
            .iter()
            .map(|decoder| decoder.codec())
            .collect();

        assert_eq!(codecs, [Codec::Hevc, Codec::H264]);
    }
}

//! Codec implementations.

#[cfg(feature = "ffmpeg")]
mod ffmpeg;
pub mod raw;

use std::num::NonZeroU32;

use cast_frame::{Codec, GpuDevice};

use crate::{Decoder, Encoder};

/// What a stream is encoded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// Bits per second the stream may take.
    pub bitrate: NonZeroU32,
    /// Frames per second its source is expected to give.
    pub frame_rate: NonZeroU32,
}

/// The encoders of this machine's hardware.
#[derive(Debug, Clone)]
pub struct Hardware {
    codecs: Vec<Codec>,
}

impl Hardware {
    /// Finds out which codecs the hardware of this machine encodes, by
    /// trying each. That takes a moment, and is done once.
    ///
    /// A build without a backend, like a machine without such hardware,
    /// finds none.
    #[must_use]
    pub fn probe() -> Self {
        #[cfg(feature = "ffmpeg")]
        let codecs = ffmpeg::usable();
        #[cfg(not(feature = "ffmpeg"))]
        let codecs = Vec::new();
        Self { codecs }
    }

    /// The codecs that were found, most wanted first.
    #[must_use]
    pub fn codecs(&self) -> &[Codec] {
        &self.codecs
    }

    /// An encoder of each codec that was found, most wanted first, for a
    /// stream of `target`. An encoder holds nothing of the hardware until
    /// it encodes.
    #[must_use]
    pub fn encoders(&self, target: Target) -> Vec<Box<dyn Encoder>> {
        #[cfg(feature = "ffmpeg")]
        {
            let encoder = |codec: &Codec| {
                let encoder = ffmpeg::NvencEncoder::of(*codec, target)?;
                Some(Box::new(encoder) as Box<dyn Encoder>)
            };
            self.codecs.iter().filter_map(encoder).collect()
        }
        #[cfg(not(feature = "ffmpeg"))]
        {
            let _ = target;
            Vec::new()
        }
    }
}

/// A decoder for every video codec this build decodes on this machine, most
/// wanted first. Which codecs those are depends on the system.
///
/// Given the graphics card a renderer draws with, a decoder decodes on it
/// where the card decodes the stream, and its pictures stay there for the
/// renderer to show. Elsewhere, and without a card, it decodes on the
/// processor.
///
/// A build without a backend has none.
#[must_use]
pub fn decoders(device: Option<&GpuDevice>) -> Vec<Box<dyn Decoder>> {
    #[cfg(feature = "ffmpeg")]
    {
        let boxed = |decoder| Box::new(decoder) as Box<dyn Decoder>;
        ffmpeg::FfmpegDecoder::every(device)
            .into_iter()
            .map(boxed)
            .collect()
    }
    #[cfg(not(feature = "ffmpeg"))]
    {
        let _ = device;
        Vec::new()
    }
}

#[cfg(all(test, feature = "ffmpeg"))]
mod tests {
    use super::*;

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
    }

    #[test]
    fn a_machine_says_what_it_encodes_whether_or_not_it_has_a_card() {
        let target = Target {
            bitrate: NonZeroU32::new(2_000_000).unwrap(),
            frame_rate: NonZeroU32::new(60).unwrap(),
        };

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
    }

    /// On Windows FFmpeg is built for this program, so what it decodes is
    /// this project's to keep: both codecs a host may want.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_ffmpeg_built_for_windows_decodes_hevc_and_h264() {
        let codecs: Vec<Codec> = decoders(None)
            .iter()
            .map(|decoder| decoder.codec())
            .collect();

        assert_eq!(codecs, [Codec::Hevc, Codec::H264]);
    }
}

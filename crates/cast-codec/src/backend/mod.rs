//! Codec implementations.

#[cfg(feature = "ffmpeg")]
mod ffmpeg;
pub mod raw;

use std::num::NonZeroU32;

use cast_frame::Codec;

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
/// A build without a backend has none.
#[must_use]
pub fn decoders() -> Vec<Box<dyn Decoder>> {
    #[cfg(feature = "ffmpeg")]
    {
        let boxed = |decoder| Box::new(decoder) as Box<dyn Decoder>;
        ffmpeg::SoftwareDecoder::every()
            .into_iter()
            .map(boxed)
            .collect()
    }
    #[cfg(not(feature = "ffmpeg"))]
    {
        Vec::new()
    }
}

#[cfg(all(test, feature = "ffmpeg"))]
mod tests {
    use super::*;

    #[test]
    fn a_build_with_ffmpeg_has_a_decoder_of_h264_and_none_of_raw_pixels() {
        let codecs: Vec<Codec> = decoders().iter().map(|decoder| decoder.codec()).collect();

        // Every system this is built for decodes H.264. Raw pixels have a
        // decoder of their own, which is not found here.
        assert!(codecs.contains(&Codec::H264), "found {codecs:?}");
        assert!(!codecs.contains(&Codec::Raw), "found {codecs:?}");
    }

    /// On Windows FFmpeg is built for this program, so what it decodes is
    /// this project's to keep: both codecs a host may want.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_ffmpeg_built_for_windows_decodes_hevc_and_h264() {
        let codecs: Vec<Codec> = decoders().iter().map(|decoder| decoder.codec()).collect();

        assert_eq!(codecs, [Codec::Hevc, Codec::H264]);
    }
}

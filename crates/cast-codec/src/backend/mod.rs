//! Codec implementations.

#[cfg(all(feature = "ffmpeg", target_os = "linux"))]
mod ffmpeg;
pub mod raw;

use std::num::NonZeroU32;

use cast_frame::Codec;

use crate::Encoder;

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
    /// A build without a backend for this system, like a machine without
    /// such hardware, finds none.
    #[must_use]
    pub fn probe() -> Self {
        #[cfg(all(feature = "ffmpeg", target_os = "linux"))]
        let codecs = ffmpeg::usable();
        #[cfg(not(all(feature = "ffmpeg", target_os = "linux")))]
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
        #[cfg(all(feature = "ffmpeg", target_os = "linux"))]
        {
            let encoder = |codec: &Codec| {
                let encoder = ffmpeg::NvencEncoder::of(*codec, target)?;
                Some(Box::new(encoder) as Box<dyn Encoder>)
            };
            self.codecs.iter().filter_map(encoder).collect()
        }
        #[cfg(not(all(feature = "ffmpeg", target_os = "linux")))]
        {
            let _ = target;
            Vec::new()
        }
    }
}

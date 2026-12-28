//! Sound as it is between capture and playback: 48 kHz, in stereo, cut into
//! frames of 10 ms.

use std::time::Duration;

/// Samples of each channel in a second.
pub const SAMPLE_RATE: u32 = 48_000;

/// Samples of each channel in a frame.
pub const FRAME_LEN: usize = 480;

/// How long a frame lasts.
pub const FRAME_TIME: Duration = Duration::from_millis(10);

/// One sample of the left channel and one of the right, each from -1 to 1.
pub type Stereo = [f32; 2];

/// What a sound card is given when there is nothing to play.
pub const SILENCE: Stereo = [0.0; 2];

/// The samples of 10 ms of sound: what an encoder takes at a time.
pub type Frame = [Stereo; FRAME_LEN];

/// A frame of sound, and when it was captured.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// When its first sample was captured, on the clock of the stream.
    pub pts: Duration,
    /// Its samples.
    pub samples: Box<Frame>,
}

/// The largest sample of either channel, whatever its sign.
pub(crate) fn peak(samples: &[Stereo]) -> f32 {
    samples
        .as_flattened()
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

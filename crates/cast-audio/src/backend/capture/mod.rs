//! What the capturers of real systems have in common, whatever the system:
//! they are given samples in blocks on a thread of their own, and leave
//! frames for whoever asks for the next one.

mod cutter;
mod queue;

use std::time::Duration;

pub(super) use self::cutter::Cutter;
pub(super) use self::queue::Queue;
use crate::sound::SAMPLE_RATE;

/// How long `samples` of each channel last.
pub(super) fn lasting(samples: usize) -> Duration {
    let samples = u32::try_from(samples).unwrap_or(u32::MAX);
    Duration::from_secs(samples.into()) / SAMPLE_RATE
}

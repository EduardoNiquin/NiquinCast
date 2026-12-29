//! The clock of a host's stream, as its source reads it and as its client
//! is told.

use std::time::{Duration, Instant};

use cast_frame::EncodedFrame;

use crate::clock::StreamClock;

/// The clock of a stream whose client may ask what it reads before there is
/// a source to count from.
#[derive(Debug, Clone, Copy)]
pub(super) struct HostClock {
    /// Counts from the epoch of the source, as the timestamps of its frames
    /// do.
    pub(super) source: StreamClock,
    /// Counts from no later than the first thing the client may ask.
    pub(super) told: StreamClock,
    /// How far the second is ahead of the first.
    ahead: Duration,
}

impl HostClock {
    /// The clock of a source whose frames count from `epoch`, for a client
    /// that may ask from `since` on.
    pub(super) fn of(epoch: Instant, since: Instant) -> Self {
        let told = StreamClock::counting_from(since.min(epoch));
        Self {
            source: StreamClock::counting_from(epoch),
            told,
            ahead: told.at(epoch),
        }
    }

    /// `frame`, with its timestamp as the client is to read it.
    pub(super) fn stamped(self, frame: EncodedFrame) -> EncodedFrame {
        EncodedFrame {
            pts: self.told_of(frame.pts),
            ..frame
        }
    }

    /// What the client is to read of something the source stamped `pts`.
    pub(super) fn told_of(self, pts: Duration) -> Duration {
        pts.saturating_add(self.ahead)
    }
}

#[cfg(test)]
mod tests {
    use cast_frame::Codec;

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// What a client is told of a frame captured `pts` after the epoch.
    fn told_of(clock: HostClock, pts: Duration) -> Duration {
        let frame = EncodedFrame {
            codec: Codec::Raw,
            keyframe: true,
            pts,
            data: Vec::new().into(),
        };
        clock.stamped(frame).pts
    }

    #[test]
    fn a_client_that_asked_before_there_was_a_source_and_its_frames_share_one_clock() {
        let greeted = Instant::now();
        let epoch = greeted + 300 * MS;

        let clock = HostClock::of(epoch, greeted);

        // The question came 5 ms after the greeting, and a frame was
        // captured 20 ms after the source began.
        assert_eq!(clock.told.at(greeted + 5 * MS), 5 * MS);
        assert_eq!(told_of(clock, 20 * MS), 320 * MS);
        assert_eq!(clock.told.at(epoch + 20 * MS), 320 * MS);
    }

    #[test]
    fn a_source_that_was_there_first_is_what_the_clock_counts_from() {
        let epoch = Instant::now();

        let clock = HostClock::of(epoch, epoch + 300 * MS);

        assert_eq!(told_of(clock, 20 * MS), 20 * MS);
        assert_eq!(clock.told.at(epoch + 20 * MS), 20 * MS);
    }
}

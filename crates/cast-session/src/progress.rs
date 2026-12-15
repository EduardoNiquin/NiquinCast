//! Periodic measurement of how a stream is flowing.

use std::time::{Duration, Instant};

use cast_core::metrics::{self, Unit};

const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Counts the frames of a stream and yields its rates once per interval.
///
/// A window closes when a frame arrives after the interval has elapsed, so a
/// stalled stream reports nothing until it flows again.
#[derive(Debug)]
pub(crate) struct Progress {
    window_started: Instant,
    frames: u64,
    bytes: u64,
}

/// Rates of a stream measured over one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rates {
    pub(crate) frames_per_second: f64,
    pub(crate) bits_per_second: f64,
}

impl Progress {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            window_started: now,
            frames: 0,
            bytes: 0,
        }
    }

    /// Counts a frame of `bytes` bytes that passed at `now`. Returns the rates
    /// of the window when this frame closes it.
    pub(crate) fn frame(&mut self, bytes: usize, now: Instant) -> Option<Rates> {
        self.frames += 1;
        self.bytes = self
            .bytes
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));

        let elapsed = now.saturating_duration_since(self.window_started);
        if elapsed < REPORT_INTERVAL {
            return None;
        }
        let rates = Rates::over(self.frames, self.bytes, elapsed);
        *self = Self::starting_at(now);
        Some(rates)
    }
}

impl Rates {
    fn over(frames: u64, bytes: u64, elapsed: Duration) -> Self {
        let seconds = elapsed.as_secs_f64();
        Self {
            frames_per_second: approximate(frames) / seconds,
            bits_per_second: approximate(bytes) * 8.0 / seconds,
        }
    }

    /// Records the rates as the metrics `<stream>.fps` and `<stream>.bitrate`.
    pub(crate) fn record(self, stream: &str) {
        metrics::record(
            &format!("{stream}.fps"),
            self.frames_per_second,
            Unit::FramesPerSecond,
        );
        metrics::record(
            &format!("{stream}.bitrate"),
            self.bits_per_second,
            Unit::BitsPerSecond,
        );
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "a rate does not need more than 53 bits"
)]
fn approximate(count: u64) -> f64 {
    count as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_reported_when_a_frame_closes_the_window() {
        let start = Instant::now();
        let mut progress = Progress::starting_at(start);

        assert_eq!(
            progress.frame(1_000, start + Duration::from_millis(400)),
            None
        );
        assert_eq!(
            progress.frame(1_000, start + Duration::from_millis(800)),
            None
        );
        let rates = progress.frame(2_000, start + Duration::from_secs(2));

        assert_eq!(
            rates,
            Some(Rates {
                frames_per_second: 1.5,
                bits_per_second: 16_000.0
            })
        );
    }

    #[test]
    fn each_window_counts_only_its_own_frames() {
        let start = Instant::now();
        let mut progress = Progress::starting_at(start);
        progress.frame(9_999, start + Duration::from_secs(1));

        let rates = progress.frame(500, start + Duration::from_secs(2));

        assert_eq!(
            rates,
            Some(Rates {
                frames_per_second: 1.0,
                bits_per_second: 4_000.0
            })
        );
    }
}

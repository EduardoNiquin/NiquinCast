//! Periodic measurement of how a stream is flowing.

use std::time::{Duration, Instant};

use cast_core::metrics::{self, Unit};

const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Counts the frames of a stream and yields its rates once per interval.
///
/// A window closes when a frame is counted after the interval has elapsed, so
/// a stream where nothing happens reports nothing until it moves again.
#[derive(Debug)]
pub(crate) struct Progress {
    window_started: Instant,
    frames: u64,
    bytes: u64,
    skipped: u64,
}

/// What a stream moved each second, measured over one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PerSecond {
    /// Frames that went through.
    pub(crate) frames: f64,
    /// Size of the frames that went through.
    pub(crate) bits: f64,
    /// Frames left out on purpose.
    pub(crate) skipped: f64,
}

impl Progress {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            window_started: now,
            frames: 0,
            bytes: 0,
            skipped: 0,
        }
    }

    /// Counts a frame of `bytes` bytes that went through at `now`. Returns
    /// the rates of the window when this frame closes it.
    pub(crate) fn frame(&mut self, bytes: usize, now: Instant) -> Option<PerSecond> {
        self.frames += 1;
        self.bytes = self
            .bytes
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
        self.close_window_if_due(now)
    }

    /// Counts a frame that was left out at `now`. Returns the rates of the
    /// window when this frame closes it.
    pub(crate) fn skipped(&mut self, now: Instant) -> Option<PerSecond> {
        self.skipped += 1;
        self.close_window_if_due(now)
    }

    fn close_window_if_due(&mut self, now: Instant) -> Option<PerSecond> {
        let elapsed = now.saturating_duration_since(self.window_started);
        if elapsed < REPORT_INTERVAL {
            return None;
        }

        let seconds = elapsed.as_secs_f64();
        let rates = PerSecond {
            frames: approximate(self.frames) / seconds,
            bits: approximate(self.bytes) * 8.0 / seconds,
            skipped: approximate(self.skipped) / seconds,
        };
        *self = Self::starting_at(now);
        Some(rates)
    }
}

impl PerSecond {
    /// Records what went through as the metrics `<stream>.fps` and
    /// `<stream>.bitrate`.
    pub(crate) fn record(self, stream: &str) {
        metrics::record(&format!("{stream}.fps"), self.frames, Unit::FramesPerSecond);
        metrics::record(&format!("{stream}.bitrate"), self.bits, Unit::BitsPerSecond);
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
        assert_eq!(progress.skipped(start + Duration::from_millis(600)), None);
        assert_eq!(
            progress.frame(1_000, start + Duration::from_millis(800)),
            None
        );
        let rates = progress.frame(2_000, start + Duration::from_secs(2));

        let expected = PerSecond {
            frames: 1.5,
            bits: 16_000.0,
            skipped: 0.5,
        };
        assert_eq!(rates, Some(expected));
    }

    #[test]
    fn a_skipped_frame_closes_the_window_too() {
        let start = Instant::now();
        let mut progress = Progress::starting_at(start);

        let rates = progress.skipped(start + Duration::from_secs(1)).unwrap();

        assert!(rates.frames.abs() < f64::EPSILON);
        assert!((rates.skipped - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn each_window_counts_only_its_own_frames() {
        let start = Instant::now();
        let mut progress = Progress::starting_at(start);
        progress.frame(9_999, start + Duration::from_secs(1));
        progress.skipped(start + Duration::from_millis(1_500));

        let rates = progress.frame(500, start + Duration::from_secs(2)).unwrap();

        // The skipped frame belongs to the second window, the large one does not.
        assert!((rates.frames - 1.0).abs() < f64::EPSILON);
        assert!((rates.bits - 4_000.0).abs() < f64::EPSILON);
        assert!((rates.skipped - 1.0).abs() < f64::EPSILON);
    }
}

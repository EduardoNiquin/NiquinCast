//! What a host says, once a second, about the stream it sends.

use std::time::{Duration, Instant};

use cast_core::metrics::{self, Unit};

use crate::measure::{self, REPORT_INTERVAL, Span};

/// How long a frame spent in each stage of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stages {
    /// From its capture until the pipeline had it.
    pub(crate) capture: Duration,
    /// Being encoded.
    pub(crate) encode: Duration,
    /// Being handed to the transport, which makes a host wait while the
    /// connection has no room.
    pub(crate) send: Duration,
}

/// Measures a stream over one window at a time.
///
/// A window closes when a frame is counted after the interval has elapsed,
/// so a stream where nothing happens reports nothing until it moves again.
#[derive(Debug)]
pub(crate) struct Window {
    started: Instant,
    frames: u64,
    bytes: u64,
    skipped: u64,
    capture: Span,
    encode: Span,
    send: Span,
    /// From the capture of a frame until the transport had it.
    latency: Span,
}

/// How a stream went over one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Report {
    /// Frames sent each second.
    pub(crate) fps: f64,
    /// Bits sent each second.
    pub(crate) bitrate: f64,
    /// Frames left out each second.
    pub(crate) skipped: f64,
    /// What each stage took on average, if any frame was sent.
    pub(crate) stages: Option<Stages>,
    /// From capture to the transport: the average, and the slowest frame.
    pub(crate) latency: Option<(Duration, Duration)>,
}

impl Window {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            started: now,
            frames: 0,
            bytes: 0,
            skipped: 0,
            capture: Span::default(),
            encode: Span::default(),
            send: Span::default(),
            latency: Span::default(),
        }
    }

    /// Counts a frame of `bytes` bytes that the transport had at `now`,
    /// after `stages`. Returns the report of the window when this frame
    /// closes it.
    pub(crate) fn frame(&mut self, bytes: usize, stages: Stages, now: Instant) -> Option<Report> {
        self.frames += 1;
        self.bytes = self
            .bytes
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
        self.capture.add(stages.capture);
        self.encode.add(stages.encode);
        self.send.add(stages.send);
        self.latency
            .add(stages.capture + stages.encode + stages.send);
        self.close_if_due(now)
    }

    /// Counts a frame that was left out at `now`. Returns the report of the
    /// window when this frame closes it.
    pub(crate) fn skipped(&mut self, now: Instant) -> Option<Report> {
        self.skipped += 1;
        self.close_if_due(now)
    }

    fn close_if_due(&mut self, now: Instant) -> Option<Report> {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed < REPORT_INTERVAL {
            return None;
        }

        let stages = || {
            Some(Stages {
                capture: self.capture.mean()?,
                encode: self.encode.mean()?,
                send: self.send.mean()?,
            })
        };
        let report = Report {
            fps: measure::per_second(self.frames, elapsed),
            bitrate: measure::per_second(self.bytes.saturating_mul(8), elapsed),
            skipped: measure::per_second(self.skipped, elapsed),
            stages: stages(),
            latency: self.latency.mean().zip(self.latency.longest()),
        };
        *self = Self::starting_at(now);
        Some(report)
    }
}

impl Report {
    /// Records the report as the metrics of a host, and says it in one
    /// line of the log.
    pub(crate) fn publish(&self) {
        metrics::record("host.fps", self.fps, Unit::FramesPerSecond);
        metrics::record("host.bitrate", self.bitrate, Unit::BitsPerSecond);
        metrics::record("host.skipped", self.skipped, Unit::FramesPerSecond);
        if let Some((mean, longest)) = self.latency {
            metrics::duration("host.latency", mean);
            metrics::duration("host.latency.max", longest);
        }
        if let Some(stages) = self.stages {
            metrics::duration("host.latency.capture", stages.capture);
            metrics::duration("host.latency.encode", stages.encode);
            metrics::duration("host.latency.send", stages.send);
        }

        tracing::info!(
            fps = measure::tenths(self.fps),
            mbit = measure::tenths(self.bitrate / 1e6),
            skipped = measure::tenths(self.skipped),
            latency_ms = self.latency.map(|(mean, _)| measure::millis(mean)),
            capture_ms = self.stages.map(|stages| measure::millis(stages.capture)),
            encode_ms = self.stages.map(|stages| measure::millis(stages.encode)),
            send_ms = self.stages.map(|stages| measure::millis(stages.send)),
            "host stream"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn stages(capture: u32, encode: u32, send: u32) -> Stages {
        Stages {
            capture: capture * MS,
            encode: encode * MS,
            send: send * MS,
        }
    }

    #[test]
    fn a_report_is_made_when_a_frame_closes_the_window() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);

        assert_eq!(window.frame(1_000, stages(1, 2, 3), start + 400 * MS), None);
        assert_eq!(window.skipped(start + 600 * MS), None);
        assert_eq!(window.frame(1_000, stages(1, 2, 3), start + 800 * MS), None);
        let report = window.frame(2_000, stages(4, 5, 12), start + 2_000 * MS);

        let expected = Report {
            fps: 1.5,
            bitrate: 16_000.0,
            skipped: 0.5,
            stages: Some(stages(2, 3, 6)),
            latency: Some((11 * MS, 21 * MS)),
        };
        assert_eq!(report, Some(expected));
    }

    #[test]
    fn a_skipped_frame_closes_the_window_too_and_has_no_stages() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);

        let report = window.skipped(start + 1_000 * MS).unwrap();

        assert!(report.fps.abs() < f64::EPSILON);
        assert!((report.skipped - 1.0).abs() < f64::EPSILON);
        assert_eq!(report.stages, None);
        assert_eq!(report.latency, None);
    }

    #[test]
    fn each_window_counts_only_its_own_frames() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);
        window.frame(9_999, stages(50, 50, 50), start + 1_000 * MS);
        window.skipped(start + 1_500 * MS);

        let report = window
            .frame(500, stages(1, 1, 1), start + 2_000 * MS)
            .unwrap();

        // The skipped frame belongs to the second window, the large and
        // slow one does not.
        assert!((report.fps - 1.0).abs() < f64::EPSILON);
        assert!((report.bitrate - 4_000.0).abs() < f64::EPSILON);
        assert!((report.skipped - 1.0).abs() < f64::EPSILON);
        assert_eq!(report.latency, Some((3 * MS, 3 * MS)));
    }
}

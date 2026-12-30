//! What a host says, once a second, about the stream it sends.

use std::num::NonZeroU16;
use std::time::{Duration, Instant};

use cast_core::metrics::{self, Unit};

use super::rate::Asked;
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

impl Stages {
    /// Those of a frame that waited for `capture` before the pipeline had it
    /// at `taken`, and was `encoded` and `sent` after that.
    pub(crate) fn of(capture: Duration, taken: Instant, encoded: Instant, sent: Instant) -> Self {
        Self {
            capture,
            encode: encoded.saturating_duration_since(taken),
            send: sent.saturating_duration_since(encoded),
        }
    }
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
    keyframes: u64,
    /// Frames sent that recovered from frames the client lost, without a
    /// keyframe.
    recoveries: u64,
    /// Bytes of the largest frame sent.
    largest: usize,
    capture: Span,
    encode: Span,
    send: Span,
    /// From the capture of a frame until the transport had it.
    latency: Span,
    /// What the encoder was last asked for, if it keeps to a bitrate.
    asked: Option<Asked>,
    /// The most frames a second the client is sent, if it said so.
    client_most: Option<NonZeroU16>,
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
    /// Keyframes sent each second.
    pub(crate) keyframes: f64,
    /// Frames sent each second that recovered from frames the client
    /// lost, without a keyframe.
    pub(crate) recoveries: f64,
    /// Bytes of the largest frame sent, if any was.
    pub(crate) largest: Option<usize>,
    /// What each stage took on average, if any frame was sent.
    pub(crate) stages: Option<Stages>,
    /// From capture to the transport: the average, and the slowest frame.
    pub(crate) latency: Option<(Duration, Duration)>,
    /// What the encoder was asked for at the end of the window, if it
    /// keeps to a bitrate.
    pub(crate) asked: Option<Asked>,
    /// The most frames a second the client was sent at the end of the
    /// window, if it said so: why fewer frames are sent than the source
    /// gives.
    pub(crate) client_most: Option<NonZeroU16>,
}

impl Window {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self {
            started: now,
            frames: 0,
            bytes: 0,
            skipped: 0,
            keyframes: 0,
            recoveries: 0,
            largest: 0,
            capture: Span::default(),
            encode: Span::default(),
            send: Span::default(),
            latency: Span::default(),
            asked: None,
            client_most: None,
        }
    }

    /// Takes note of what the encoder is asked for now. It outlives the
    /// window, as what it was asked for goes on.
    pub(crate) fn asked(&mut self, asked: Asked) {
        self.asked = Some(asked);
    }

    /// Takes note of the most frames a second the client is sent now, if
    /// it said so. It outlives the window, as what it said holds.
    pub(crate) fn client_most(&mut self, most: Option<NonZeroU16>) {
        self.client_most = most;
    }

    /// Counts a frame of `bytes` bytes, a keyframe or not as `keyframe`
    /// says, that the transport had at `now`, after `stages`. Returns the
    /// report of the window when this frame closes it.
    pub(crate) fn frame(
        &mut self,
        bytes: usize,
        keyframe: bool,
        stages: Stages,
        now: Instant,
    ) -> Option<Report> {
        self.frames += 1;
        self.keyframes += u64::from(keyframe);
        self.largest = self.largest.max(bytes);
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

    /// Counts a frame that is sent, with [`frame`](Self::frame), as one that
    /// recovers from frames the client lost if `recovered` says so; and
    /// says so again.
    pub(crate) fn recovered(&mut self, recovered: bool) -> bool {
        self.recoveries += u64::from(recovered);
        recovered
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
            keyframes: measure::per_second(self.keyframes, elapsed),
            recoveries: measure::per_second(self.recoveries, elapsed),
            largest: (self.frames > 0).then_some(self.largest),
            stages: stages(),
            latency: self.latency.mean().zip(self.latency.longest()),
            asked: self.asked,
            client_most: self.client_most,
        };
        *self = Self {
            asked: self.asked,
            client_most: self.client_most,
            ..Self::starting_at(now)
        };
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
        metrics::record("host.keyframes", self.keyframes, Unit::FramesPerSecond);
        metrics::record("host.recoveries", self.recoveries, Unit::FramesPerSecond);
        if let Some((mean, longest)) = self.latency {
            metrics::duration("host.latency", mean);
            metrics::duration("host.latency.max", longest);
        }
        if let Some(stages) = self.stages {
            metrics::duration("host.latency.capture", stages.capture);
            metrics::duration("host.latency.encode", stages.encode);
            metrics::duration("host.latency.send", stages.send);
        }
        let target = self.asked.map(|asked| asked.target);
        let carried = self.asked.and_then(|asked| asked.carried);
        if let Some(target) = target {
            let bits = f64::from(target.bitrate.get());
            let frames = f64::from(target.frame_rate.get());
            metrics::record("host.asked.bitrate", bits, Unit::BitsPerSecond);
            metrics::record("host.asked.fps", frames, Unit::FramesPerSecond);
        }
        if let Some(carried) = carried {
            metrics::record("host.carried", bits(carried), Unit::BitsPerSecond);
        }
        let client_fps = self.client_most.map(NonZeroU16::get);
        if let Some(frames) = client_fps {
            metrics::record("host.client.fps", f64::from(frames), Unit::FramesPerSecond);
        }

        tracing::info!(
            fps = measure::tenths(self.fps),
            mbit = measure::tenths(self.bitrate / 1e6),
            skipped = measure::tenths(self.skipped),
            keyframes = measure::tenths(self.keyframes),
            recoveries = measure::tenths(self.recoveries),
            largest_kb = self.largest.map(kilobytes),
            asked_mbit = target.map(|target| megabits(u64::from(target.bitrate.get()))),
            asked_fps = target.map(|target| target.frame_rate.get()),
            carried_mbit = carried.map(megabits),
            client_fps,
            latency_ms = self.latency.map(|(mean, _)| measure::millis(mean)),
            capture_ms = self.stages.map(|stages| measure::millis(stages.capture)),
            encode_ms = self.stages.map(|stages| measure::millis(stages.encode)),
            send_ms = self.stages.map(|stages| measure::millis(stages.send)),
            "host stream"
        );
    }
}

/// `value` bits a second, as a metric records them.
#[allow(
    clippy::cast_precision_loss,
    reason = "a rate does not need more than 53 bits"
)]
fn bits(value: u64) -> f64 {
    value as f64
}

/// `value` bits a second in megabits a second, to a tenth.
fn megabits(value: u64) -> f64 {
    measure::tenths(bits(value) / 1e6)
}

/// `bytes` in kilobytes of a thousand bytes, to a tenth.
fn kilobytes(bytes: usize) -> f64 {
    measure::tenths(bits(u64::try_from(bytes).unwrap_or(u64::MAX)) / 1e3)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use cast_codec::Target;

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

        let frame = stages(1, 2, 3);
        assert_eq!(window.frame(3_000, true, frame, start + 400 * MS), None);
        assert_eq!(window.skipped(start + 600 * MS), None);
        window.recovered(true);
        window.recovered(false);
        assert_eq!(window.frame(1_000, false, frame, start + 800 * MS), None);
        let report = window.frame(2_000, false, stages(4, 5, 12), start + 2_000 * MS);

        let expected = Report {
            fps: 1.5,
            bitrate: 24_000.0,
            skipped: 0.5,
            keyframes: 0.5,
            recoveries: 0.5,
            largest: Some(3_000),
            stages: Some(stages(2, 3, 6)),
            latency: Some((11 * MS, 21 * MS)),
            asked: None,
            client_most: None,
        };
        assert_eq!(report, Some(expected));
    }

    #[test]
    fn a_report_says_what_the_encoder_was_last_asked_for_and_keeps_saying_it() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);
        let asked = |megabits: u32, carried| Asked {
            target: Target {
                bitrate: NonZeroU32::new(megabits * 1_000_000).unwrap(),
                frame_rate: NonZeroU32::new(60).unwrap(),
            },
            carried,
        };
        window.asked(asked(20, None));
        window.asked(asked(2, Some(2_500_000)));

        let first = window.frame(1_000, false, stages(1, 1, 1), start + 1_000 * MS);
        let second = window.frame(1_000, false, stages(1, 1, 1), start + 2_000 * MS);

        let said = |report: Option<Report>| report.unwrap().asked;
        assert_eq!(said(first), Some(asked(2, Some(2_500_000))));
        assert_eq!(said(second), Some(asked(2, Some(2_500_000))));
    }

    #[test]
    fn a_report_says_how_many_frames_the_client_is_sent_at_the_most_and_keeps_saying_it() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);
        window.client_most(NonZeroU16::new(40));

        let first = window.frame(1_000, false, stages(1, 1, 1), start + 1_000 * MS);
        let second = window.frame(1_000, false, stages(1, 1, 1), start + 2_000 * MS);
        window.client_most(None);
        let third = window.frame(1_000, false, stages(1, 1, 1), start + 3_000 * MS);

        let said = |report: Option<Report>| report.unwrap().client_most;
        assert_eq!(said(first), NonZeroU16::new(40));
        assert_eq!(said(second), NonZeroU16::new(40));
        assert_eq!(said(third), None);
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
        assert_eq!(report.largest, None);
    }

    #[test]
    fn each_window_counts_only_its_own_frames() {
        let start = Instant::now();
        let mut window = Window::starting_at(start);
        window.frame(9_999, true, stages(50, 50, 50), start + 1_000 * MS);
        window.skipped(start + 1_500 * MS);

        let report = window
            .frame(500, false, stages(1, 1, 1), start + 2_000 * MS)
            .unwrap();

        // The skipped frame belongs to the second window, the large and
        // slow one does not.
        assert!((report.fps - 1.0).abs() < f64::EPSILON);
        assert!((report.bitrate - 4_000.0).abs() < f64::EPSILON);
        assert!((report.skipped - 1.0).abs() < f64::EPSILON);
        assert!(report.keyframes.abs() < f64::EPSILON);
        assert_eq!(report.largest, Some(500));
        assert_eq!(report.latency, Some((3 * MS, 3 * MS)));
    }
}

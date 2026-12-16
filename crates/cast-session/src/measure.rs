//! The arithmetic of what a stream is measured by.

use std::time::Duration;

/// How long the two pipelines measure before they report: one window.
pub(crate) const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// How long one stage took, over the frames that went through it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Span {
    total: Duration,
    longest: Duration,
    frames: u32,
}

impl Span {
    /// Counts a frame that took `took`.
    pub(crate) fn add(&mut self, took: Duration) {
        self.total = self.total.saturating_add(took);
        self.longest = self.longest.max(took);
        self.frames = self.frames.saturating_add(1);
    }

    /// What a frame took on average, if any was counted.
    pub(crate) fn mean(&self) -> Option<Duration> {
        self.total.checked_div(self.frames)
    }

    /// What the slowest frame took, if any was counted.
    pub(crate) fn longest(&self) -> Option<Duration> {
        (self.frames > 0).then_some(self.longest)
    }
}

/// How many of `count` there were each second, when they took `elapsed`.
#[allow(
    clippy::cast_precision_loss,
    reason = "a rate does not need more than 53 bits"
)]
pub(crate) fn per_second(count: u64, elapsed: Duration) -> f64 {
    count as f64 / elapsed.as_secs_f64()
}

/// `time` in milliseconds, to a tenth: as fine as a reader can use.
pub(crate) fn millis(time: Duration) -> f64 {
    tenths(time.as_secs_f64() * 1_000.0)
}

/// `value` to one decimal place.
pub(crate) fn tenths(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_stage_no_frame_went_through_took_no_time_at_all() {
        let span = Span::default();

        assert_eq!(span.mean(), None);
        assert_eq!(span.longest(), None);
    }

    #[test]
    fn a_stage_is_known_by_its_average_and_by_its_slowest_frame() {
        let mut span = Span::default();
        for took in [2 * MS, 9 * MS, 4 * MS] {
            span.add(took);
        }

        assert_eq!(span.mean(), Some(5 * MS));
        assert_eq!(span.longest(), Some(9 * MS));
    }

    #[test]
    fn a_rate_is_a_count_over_the_seconds_it_took() {
        let rate = per_second(30, Duration::from_millis(500));

        assert!((rate - 60.0).abs() < f64::EPSILON);
    }

    #[test]
    fn times_are_reported_in_milliseconds_to_a_tenth() {
        assert!((millis(Duration::from_micros(12_345)) - 12.3).abs() < f64::EPSILON);
        assert!((tenths(59.96) - 60.0).abs() < f64::EPSILON);
    }
}

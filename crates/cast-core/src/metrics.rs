//! Metrics emitted as structured log events.
//!
//! A metric is an `INFO` event with the target [`TARGET`] and the fields
//! `metric`, `value` and `unit`, so it lands in the JSON log file next to the
//! events that explain it and can be extracted by filtering on the target.
//! Measurements go through [`record`], elapsed times through [`duration`] and
//! whole quantities through [`count`].
//!
//! These helpers are meant for low-frequency measurements. Per-frame values
//! must be aggregated by the caller before being recorded.

use std::time::{Duration, Instant};

/// Log target shared by every metric event.
pub const TARGET: &str = "cast::metrics";

/// Unit of a recorded value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Elapsed time in milliseconds.
    Milliseconds,
    /// Size in bytes.
    Bytes,
    /// Throughput in bits per second.
    BitsPerSecond,
    /// Rate in frames per second.
    FramesPerSecond,
}

impl Unit {
    /// Stable identifier written to the log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Milliseconds => "ms",
            Self::Bytes => "bytes",
            Self::BitsPerSecond => "bps",
            Self::FramesPerSecond => "fps",
        }
    }
}

/// Unit written for the metrics recorded by [`count`].
const COUNT_UNIT: &str = "count";

/// Records a single measurement.
pub fn record(name: &str, value: f64, unit: Unit) {
    tracing::info!(target: TARGET, metric = name, value, unit = unit.as_str());
}

/// Records an elapsed time in milliseconds.
pub fn duration(name: &str, value: Duration) {
    record(name, value.as_secs_f64() * 1000.0, Unit::Milliseconds);
}

/// Records a whole quantity, such as a number of frames, without rounding.
pub fn count(name: &str, value: u64) {
    tracing::info!(target: TARGET, metric = name, value, unit = COUNT_UNIT);
}

/// Measures the time between its creation and its drop, then records it in
/// milliseconds under the given metric name.
#[must_use = "the timer records when it is dropped; bind it to a variable"]
#[derive(Debug)]
pub struct Timer {
    name: &'static str,
    started: Instant,
}

impl Timer {
    /// Starts timing the metric called `name`.
    pub fn start(name: &'static str) -> Self {
        Self {
            name,
            started: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        duration(self.name, self.started.elapsed());
    }
}

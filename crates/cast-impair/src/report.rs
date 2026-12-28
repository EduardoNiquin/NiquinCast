//! What a relay did with the datagrams it was given, and how it says so.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cast_core::metrics::{self, Unit};

use crate::relay::Way;

/// What a relay did with the datagrams of one way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Datagrams that reached the relay. Those of them that are counted
    /// nowhere else are on their way, or could not be sent on.
    pub taken: u64,
    /// Datagrams that crossed the link and were sent on.
    pub forwarded: u64,
    /// The bytes of those datagrams.
    pub forwarded_bytes: u64,
    /// Datagrams the link lost.
    pub lost: u64,
    /// Datagrams dropped because the queue before the link was full.
    pub overflowed: u64,
}

/// What a relay did each way.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// From the client to the host.
    pub to_host: Counts,
    /// From the host to the client.
    pub to_client: Counts,
}

/// The counts of one way, kept while the relay runs.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    taken: AtomicU64,
    forwarded: AtomicU64,
    forwarded_bytes: AtomicU64,
    lost: AtomicU64,
    overflowed: AtomicU64,
}

impl Counters {
    pub(crate) fn taken(&self) {
        self.taken.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn forwarded(&self, bytes: usize) {
        self.forwarded.fetch_add(1, Ordering::Relaxed);
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        self.forwarded_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn lost(&self) {
        self.lost.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn overflowed(&self) {
        self.overflowed.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn read(&self) -> Counts {
        Counts {
            taken: self.taken.load(Ordering::Relaxed),
            forwarded: self.forwarded.load(Ordering::Relaxed),
            forwarded_bytes: self.forwarded_bytes.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            overflowed: self.overflowed.load(Ordering::Relaxed),
        }
    }
}

impl Counts {
    /// What happened after `earlier`, counted up to these.
    fn since(&self, earlier: &Self) -> Self {
        Self {
            taken: self.taken.saturating_sub(earlier.taken),
            forwarded: self.forwarded.saturating_sub(earlier.forwarded),
            forwarded_bytes: self.forwarded_bytes.saturating_sub(earlier.forwarded_bytes),
            lost: self.lost.saturating_sub(earlier.lost),
            overflowed: self.overflowed.saturating_sub(earlier.overflowed),
        }
    }

    /// Whether no datagram went any way at all.
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Records these as the metrics of one way over `elapsed`.
    fn record_window(&self, way: Way, elapsed: Duration) {
        let name = |what: &str| format!("link.{}.{what}", way.name());
        metrics::count(&name("forwarded"), self.forwarded);
        metrics::record(
            &name("bitrate"),
            per_second(self.forwarded_bytes.saturating_mul(8), elapsed),
            Unit::BitsPerSecond,
        );
        metrics::count(&name("lost"), self.lost);
        metrics::count(&name("overflowed"), self.overflowed);
    }

    /// Records these as the metrics of one way over the life of a relay.
    fn record_totals(&self, way: Way) {
        let name = |what: &str| format!("link.{}.total.{what}", way.name());
        metrics::count(&name("forwarded"), self.forwarded);
        metrics::count(&name("forwarded_bytes"), self.forwarded_bytes);
        metrics::count(&name("lost"), self.lost);
        metrics::count(&name("overflowed"), self.overflowed);
    }
}

impl Totals {
    /// What happened after `earlier`, counted up to these.
    pub(crate) fn since(&self, earlier: &Self) -> Self {
        Self {
            to_host: self.to_host.since(&earlier.to_host),
            to_client: self.to_client.since(&earlier.to_client),
        }
    }

    /// Whether no datagram went either way.
    pub(crate) fn is_empty(&self) -> bool {
        self.to_host.is_empty() && self.to_client.is_empty()
    }

    /// Says what the link did over the last `elapsed`, in the metrics and
    /// in one line of the log.
    pub(crate) fn publish_window(&self, elapsed: Duration) {
        self.to_host.record_window(Way::ToHost, elapsed);
        self.to_client.record_window(Way::ToClient, elapsed);
        let mbit = |counts: &Counts| {
            tenths(per_second(counts.forwarded_bytes.saturating_mul(8), elapsed) / 1e6)
        };
        tracing::info!(
            to_client = self.to_client.forwarded,
            to_client_mbit = mbit(&self.to_client),
            to_client_lost = self.to_client.lost,
            to_client_overflowed = self.to_client.overflowed,
            to_host = self.to_host.forwarded,
            to_host_mbit = mbit(&self.to_host),
            to_host_lost = self.to_host.lost,
            to_host_overflowed = self.to_host.overflowed,
            "link"
        );
    }

    /// Says what the link did in all, in the metrics and in one line of the
    /// log.
    pub(crate) fn publish_totals(&self) {
        self.to_host.record_totals(Way::ToHost);
        self.to_client.record_totals(Way::ToClient);
        tracing::info!(
            to_client = self.to_client.forwarded,
            to_client_bytes = self.to_client.forwarded_bytes,
            to_client_lost = self.to_client.lost,
            to_client_overflowed = self.to_client.overflowed,
            to_host = self.to_host.forwarded,
            to_host_bytes = self.to_host.forwarded_bytes,
            to_host_lost = self.to_host.lost,
            to_host_overflowed = self.to_host.overflowed,
            "the link stopped"
        );
    }
}

/// How many of `count` there were each second, when they took `elapsed`.
#[allow(
    clippy::cast_precision_loss,
    reason = "a rate does not need more than 53 bits"
)]
fn per_second(count: u64, elapsed: Duration) -> f64 {
    count as f64 / elapsed.as_secs_f64()
}

/// `value` to one decimal place.
fn tenths(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(forwarded: u64, lost: u64, overflowed: u64) -> Counts {
        Counts {
            taken: forwarded + lost + overflowed,
            forwarded,
            forwarded_bytes: forwarded * 1_000,
            lost,
            overflowed,
        }
    }

    #[test]
    fn a_window_holds_what_happened_since_the_one_before() {
        let earlier = Totals {
            to_host: counts(10, 0, 1),
            to_client: counts(100, 2, 3),
        };
        let now = Totals {
            to_host: counts(12, 0, 1),
            to_client: counts(150, 3, 7),
        };

        let window = now.since(&earlier);

        assert_eq!(window.to_host, counts(2, 0, 0));
        assert_eq!(window.to_client, counts(50, 1, 4));
        assert!(!window.is_empty());
        assert!(now.since(&now).is_empty());
    }

    #[test]
    fn a_rate_is_a_count_over_the_seconds_it_took() {
        assert!((per_second(3_000, Duration::from_millis(1_500)) - 2_000.0).abs() < 1e-9);
        assert!((tenths(2.345) - 2.3).abs() < 1e-9);
    }
}

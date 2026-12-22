//! The share of its packets a connection is seen to lose, which decides how
//! much parity its messages get.

use std::time::{Duration, Instant};

/// How long a period of measuring lasts. The share is taken over the
/// period in progress and the one before it, one to two seconds: hundreds
/// of packets of a stream, and recent enough that losses which have
/// stopped, as those of a stream that overshot its link, stop costing
/// parity within two seconds.
const PERIOD: Duration = Duration::from_secs(1);

/// The share of its packets a connection is taken to lose until it has sent
/// [`WARM_UP`] of them: one in a hundred. Its first frames go before a
/// loss can have been seen, and the first of them is a keyframe, which
/// costs most to lose.
const PRIOR: f64 = 0.01;

/// Packets a connection sends before what it measured alone counts: a
/// couple of seconds of a stream of a few megabits a second.
const WARM_UP: u64 = 500;

/// What a connection has counted of its packets since it began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// Packets sent.
    pub(super) sent: u64,
    /// Packets found lost.
    pub(super) lost: u64,
}

/// The share of packets lost, recently.
#[derive(Debug, Default)]
pub(super) struct LossEstimate {
    /// The counts at the start of the period before the one in progress,
    /// from which the share is taken.
    since: Counts,
    /// When the period in progress started, and the counts then.
    current: Option<(Instant, Counts)>,
}

impl LossEstimate {
    /// Takes the counts of the connection at `now`, and returns the share
    /// of the packets sent over the last one to two periods that were
    /// lost.
    pub(super) fn observe(&mut self, counts: Counts, now: Instant) -> f64 {
        match self.current {
            Some((started, at_start)) if now.saturating_duration_since(started) >= PERIOD => {
                self.since = at_start;
                self.current = Some((now, counts));
            }
            Some(_) => {}
            None => self.current = Some((now, counts)),
        }
        let sent = counts.sent.saturating_sub(self.since.sent);
        let lost = counts.lost.saturating_sub(self.since.lost);
        let count = |n: u64| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
        let measured = if sent == 0 {
            0.0
        } else {
            (count(lost) / count(sent)).min(1.0)
        };
        if counts.sent < WARM_UP {
            measured.max(PRIOR)
        } else {
            measured
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(sent: u64, lost: u64) -> Counts {
        Counts { sent, lost }
    }

    #[test]
    fn a_connection_that_loses_nothing_loses_no_share_once_it_has_warmed_up() {
        let mut estimate = LossEstimate::default();

        let nothing_lost = estimate.observe(counts(WARM_UP, 0), Instant::now());

        assert!(nothing_lost.abs() < 1e-12, "{nothing_lost}");
    }

    #[test]
    fn a_connection_that_has_just_begun_is_taken_to_lose_a_little() {
        let mut estimate = LossEstimate::default();

        let at_first = estimate.observe(Counts::default(), Instant::now());
        let clean_start = estimate.observe(counts(WARM_UP - 1, 0), Instant::now());
        let bad_start = estimate.observe(counts(100, 10), Instant::now());

        assert!((at_first - PRIOR).abs() < 1e-12, "{at_first}");
        assert!((clean_start - PRIOR).abs() < 1e-12, "{clean_start}");
        assert!((bad_start - 0.1).abs() < 1e-9, "{bad_start}");
    }

    #[test]
    fn the_share_is_that_of_the_packets_lost_among_those_sent() {
        let mut estimate = LossEstimate::default();

        let share = estimate.observe(counts(1_000, 20), Instant::now());

        assert!((share - 0.02).abs() < 1e-9, "{share}");
    }

    #[test]
    fn losses_of_long_ago_are_forgotten() {
        let start = Instant::now();
        let at = |tenths: u32| start + PERIOD * tenths / 10;
        let mut estimate = LossEstimate::default();

        // A bad start, then a clean path.
        estimate.observe(counts(0, 0), at(0));
        estimate.observe(counts(1_000, 100), at(2));
        let after_a_period = estimate.observe(counts(1_000, 100), at(10));
        assert!((after_a_period - 0.1).abs() < 1e-9, "{after_a_period}");
        let later = estimate.observe(counts(2_000, 100), at(18));
        assert!((later - 0.05).abs() < 1e-9, "{later}");

        // Two periods on, only the clean path is left.
        let clean = estimate.observe(counts(3_000, 100), at(20));
        assert!(clean.abs() < 1e-12, "{clean}");
    }
}

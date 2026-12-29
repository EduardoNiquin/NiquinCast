//! When an output played what WASAPI hands out.
//!
//! WASAPI dates the first sample of a packet by the performance counter of
//! Windows. That tells a packet that waited, because this program was late
//! to take it, from one that was just played. A driver may get it wrong,
//! and then the moment the packet is taken has to do.

use std::time::Duration;

/// How much of the counter WASAPI counts in: 100 ns.
const STEPS_PER_SECOND: u128 = 10_000_000;

/// The longest that a packet waits before it is lost, which is how much
/// WASAPI is asked to keep. One that is said to be older is not.
pub(super) const KEPT: Duration = Duration::from_millis(200);

/// How long ago the counter read `first`, in the steps of WASAPI, now that
/// it reads `ticks` and counts `per_second` of them. None if it has yet to.
pub(super) fn since(first: u64, ticks: i64, per_second: i64) -> Option<Duration> {
    let ticks = u128::try_from(ticks).ok()?;
    let per_second = u128::try_from(per_second).ok().filter(|&rate| rate > 0)?;
    let now = ticks * STEPS_PER_SECOND / per_second;
    let steps = now.checked_sub(first.into())?;
    let nanos = u64::try_from(steps * 100).ok()?;
    Some(Duration::from_nanos(nanos))
}

/// When the last sample of a packet was captured, on the clock that reads
/// `now`. The packet lasts for `lasting`, and its first sample was captured
/// `since` ago, if that is known.
pub(super) fn end(now: Duration, since: Option<Duration>, lasting: Duration) -> Duration {
    // WASAPI hands out sound that is about to be played, so the end of a
    // packet may be still to come. What was captured was captured by now.
    let waited = since.map(|since| since.saturating_sub(lasting));
    match waited {
        Some(waited) if waited <= KEPT => now.saturating_sub(waited),
        _ => now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const NOW: Duration = Duration::from_secs(10);
    /// A packet of the usual length.
    const LASTING: Duration = Duration::from_millis(10);

    #[test]
    fn the_counter_is_read_in_the_steps_of_wasapi() {
        // A month at the ten million a second that Windows counts, and at
        // the three billion of a counter that is the processor's.
        for per_second in [10_000_000, 3_000_000_000] {
            let ticks = 30 * 86_400 * per_second;
            let first = 30 * 86_400 * 10_000_000 - 120_000;

            assert_eq!(since(first, ticks, per_second), Some(12 * MS));
        }
    }

    #[test]
    fn a_date_that_makes_no_sense_is_none() {
        assert_eq!(since(101, 100, 10_000_000), None);
        assert_eq!(since(0, 100, 0), None);
        assert_eq!(since(0, -1, 10_000_000), None);
    }

    #[test]
    fn a_packet_that_waited_is_dated_when_it_was_played() {
        assert_eq!(
            end(NOW, Some(35 * MS), LASTING),
            Duration::from_millis(9_975)
        );
    }

    #[test]
    fn no_packet_ends_after_now() {
        assert_eq!(end(NOW, Some(2 * MS), LASTING), NOW);
    }

    #[test]
    fn a_packet_without_a_date_that_can_be_true_was_played_just_now() {
        for since in [None, Some(Duration::from_secs(3_600))] {
            assert_eq!(end(NOW, since, LASTING), NOW, "{since:?}");
        }
    }
}

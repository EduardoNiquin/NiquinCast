//! When a display refreshes.

use std::time::{Duration, Instant};

/// The fewest and the most times a second a display is taken to refresh.
/// A length of a refresh outside of them was measured wrong.
const REFRESHES_A_SECOND: (u32, u32) = (20, 1_000);

/// How long after a refresh whose time is known the ones to come are counted
/// from it. What is said of the length of one is right to about a ten
/// thousandth, so by then they are off by a tenth of a millisecond.
const KNOWN_FOR: Duration = Duration::from_secs(1);

/// When a display refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refreshes {
    /// When one refresh came.
    one: Instant,
    /// How long a refresh lasts.
    every: Duration,
}

impl Refreshes {
    /// Refreshes that last `every`, one of which came at `one`. None if no
    /// display refreshes that often or that seldom.
    pub(crate) fn new(one: Instant, every: Duration) -> Option<Self> {
        let (fewest, most) = REFRESHES_A_SECOND;
        let plausible = Duration::from_secs(1) / most..=Duration::from_secs(1) / fewest;
        plausible.contains(&every).then_some(Self { one, every })
    }

    /// How long a refresh lasts.
    pub(super) const fn every(self) -> Duration {
        self.every
    }

    /// Whether they are still known at `now`: the system says when one came
    /// only of those that showed something new.
    pub(super) fn are_known_at(self, now: Instant) -> bool {
        now.saturating_duration_since(self.one) <= KNOWN_FOR
    }

    /// The first refresh at `after` or later.
    pub(super) fn first_after(self, after: Instant) -> Option<Instant> {
        let every = self.every.as_nanos();
        if let Some(since) = after.checked_duration_since(self.one) {
            let refreshes = since.as_nanos().div_ceil(every);
            self.one.checked_add(nanos(refreshes * every)?)
        } else {
            let before = self.one.duration_since(after).as_nanos();
            self.one.checked_sub(nanos(before / every * every)?)
        }
    }

    /// How many refreshes `later` is after `earlier`, to the nearest.
    pub(super) fn between(self, earlier: Instant, later: Instant) -> u32 {
        let since = later.saturating_duration_since(earlier) + self.every / 2;
        u32::try_from(since.as_nanos() / self.every.as_nanos()).unwrap_or(u32::MAX)
    }
}

fn nanos(nanos: u128) -> Option<Duration> {
    u64::try_from(nanos).ok().map(Duration::from_nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_next_refresh_is_counted_from_one_that_came() {
        let start = Instant::now() + Duration::from_secs(1);
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();

        assert_eq!(refreshes.first_after(start), Some(start));
        assert_eq!(refreshes.first_after(start + MS), Some(start + 10 * MS));
        assert_eq!(
            refreshes.first_after(start + 25 * MS),
            Some(start + 30 * MS)
        );
        let before = |time: Duration| start.checked_sub(time).unwrap();
        assert_eq!(
            refreshes.first_after(before(25 * MS)),
            Some(before(20 * MS))
        );
        assert_eq!(
            refreshes.first_after(before(20 * MS)),
            Some(before(20 * MS))
        );
    }

    #[test]
    fn a_refresh_no_display_has_is_refused() {
        let now = Instant::now();

        assert_eq!(Refreshes::new(now, Duration::ZERO), None);
        assert_eq!(Refreshes::new(now, 100 * MS), None);
        assert!(Refreshes::new(now, 6_944 * Duration::from_micros(1)).is_some());
    }

    #[test]
    fn refreshes_are_counted_to_the_nearest() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();

        assert_eq!(refreshes.between(start, start + 4 * MS), 0);
        assert_eq!(refreshes.between(start, start + 9 * MS), 1);
        assert_eq!(refreshes.between(start, start + 21 * MS), 2);
        assert_eq!(refreshes.between(start + MS, start), 0);
    }

    #[test]
    fn a_refresh_of_long_ago_says_nothing_of_those_to_come() {
        let start = Instant::now();
        let refreshes = Refreshes::new(start, 10 * MS).unwrap();

        assert!(refreshes.are_known_at(start + 900 * MS));
        assert!(!refreshes.are_known_at(start + 1_100 * MS));
    }
}

//! When the screen showed a picture.
//!
//! Windows dates each picture it hands out by its performance counter, at
//! the moment the desktop was last drawn. That is earlier than the moment
//! the picture is taken, by as long as it waited to be.

use std::time::Duration;

/// What the performance counter of Windows read, and how fast it counts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Counter {
    pub(super) now: i64,
    pub(super) per_second: i64,
}

impl Counter {
    /// How long ago it read `ticks`: not at all, if it has yet to.
    fn since(self, ticks: i64) -> Duration {
        let passed = u128::try_from(self.now.saturating_sub(ticks)).unwrap_or(0);
        let per_second = u128::try_from(self.per_second).unwrap_or(0).max(1);
        let nanos = passed * 1_000_000_000 / per_second;
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

/// The timestamp of a picture handed out when the clock of the source reads
/// `now` and the counter `counter`, which Windows says the screen last
/// showed something new in at `presented`. None when there is no new
/// picture, and the pointer alone has moved.
///
/// The `first` picture of a display is what it shows by then, new or not,
/// and is dated now: its own date may be from long ago.
pub(super) fn timestamp(
    presented: i64,
    first: bool,
    now: Duration,
    counter: Counter,
) -> Option<Duration> {
    if first {
        return Some(now);
    }
    // Zero means that the picture did not change.
    (presented != 0).then(|| now.saturating_sub(counter.since(presented)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_secs(10);
    /// A counter of ten million ticks a second, as Windows has, on a
    /// machine that has run for a month.
    const COUNTER: Counter = Counter {
        now: 30 * 86_400 * 10_000_000,
        per_second: 10_000_000,
    };

    #[test]
    fn a_picture_is_dated_when_the_screen_showed_it() {
        let three_ms_ago = COUNTER.now - 30_000;

        let dated = timestamp(three_ms_ago, false, NOW, COUNTER);

        assert_eq!(dated, Some(Duration::from_millis(9_997)));
    }

    #[test]
    fn a_pointer_that_moved_is_no_picture() {
        assert_eq!(timestamp(0, false, NOW, COUNTER), None);
    }

    #[test]
    fn the_first_picture_is_dated_when_it_is_handed_out() {
        // A screen that stood still for a minute, or that says nothing.
        for presented in [COUNTER.now - 600_000_000, 0] {
            assert_eq!(timestamp(presented, true, NOW, COUNTER), Some(NOW));
        }
    }

    #[test]
    fn no_date_is_before_the_source_began_or_after_now() {
        let before = COUNTER.now - 600_000_000;
        assert_eq!(timestamp(before, false, NOW, COUNTER), Some(Duration::ZERO));
        let ahead = COUNTER.now + 1;
        assert_eq!(timestamp(ahead, false, NOW, COUNTER), Some(NOW));
        let stopped = Counter {
            per_second: 0,
            ..COUNTER
        };
        assert_eq!(timestamp(COUNTER.now, false, NOW, stopped), Some(NOW));
    }
}

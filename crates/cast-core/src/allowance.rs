//! How many bytes may pass in a time: a rate, with room for some that come at
//! once.

use std::time::{Duration, Instant};

/// Bytes of the headers of IP and UDP, which each datagram has on its way
/// beside what it carries. A small one is little else.
pub const DATAGRAM_HEADERS: usize = 28;

/// Lets bytes pass at a rate, and as many at once as the rate carries in some
/// time.
///
/// It lends: a message passes whole while there is any room, and those after
/// it wait until what it took is made up for. So one that is larger than the
/// room passes too.
#[derive(Debug, Clone)]
pub struct Allowance {
    bytes_per_second: u64,
    /// How far ahead of the rate it may run.
    room: Duration,
    /// When all that has passed would have, at the rate.
    even_at: Instant,
}

impl Allowance {
    /// One of `bytes_per_second`, whose `room` is there from `now` on.
    #[must_use]
    pub fn new(bytes_per_second: u64, room: Duration, now: Instant) -> Self {
        Self {
            bytes_per_second: bytes_per_second.max(1),
            room,
            even_at: now,
        }
    }

    /// Has `bytes` pass at `now`.
    ///
    /// # Errors
    ///
    /// Returns how long it takes until some may pass again, if none may now.
    pub fn take(&mut self, bytes: usize, now: Instant) -> Result<(), Duration> {
        let wait = self.wait(now);
        if !wait.is_zero() {
            return Err(wait);
        }
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(self.bytes_per_second);
        let takes = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
        self.even_at = self.even_at.max(now) + takes;
        Ok(())
    }

    /// How long it takes from `now` until some may pass, which is nothing if
    /// they may.
    #[must_use]
    pub fn wait(&self, now: Instant) -> Duration {
        let ahead = self.even_at.saturating_duration_since(now);
        ahead.saturating_sub(self.room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// How many messages of 1,000 bytes pass at `now`.
    fn at_once(allowance: &mut Allowance, now: Instant) -> usize {
        (0..1_000)
            .take_while(|_| allowance.take(1_000, now).is_ok())
            .count()
    }

    #[test]
    fn what_comes_at_once_passes_up_to_the_room_and_then_by_the_rate() {
        let start = Instant::now();
        let mut allowance = Allowance::new(100_000, 100 * MS, start);

        // The room, and the one that is lent.
        assert_eq!(at_once(&mut allowance, start), 11);
        assert_eq!(allowance.take(1_000, start), Err(10 * MS));
        assert_eq!(at_once(&mut allowance, start + 10 * MS), 1);
        assert_eq!(at_once(&mut allowance, start + 60 * MS), 5);
        // A time without any gives no more than the room.
        assert_eq!(at_once(&mut allowance, start + 60_000 * MS), 11);
    }

    #[test]
    fn over_a_time_no_more_passes_than_the_rate_and_the_room() {
        let start = Instant::now();
        let mut allowance = Allowance::new(100_000, 100 * MS, start);

        let passed: usize = (0..10_000)
            .map(|ms| at_once(&mut allowance, start + ms * MS))
            .sum();

        // Ten seconds of 100 messages, and the room.
        assert!((1_000..=1_011).contains(&passed), "{passed}");
    }

    #[test]
    fn a_message_larger_than_the_room_passes_and_is_made_up_for() {
        let start = Instant::now();
        let mut allowance = Allowance::new(1_000, MS, start);

        assert_eq!(allowance.take(2_000, start), Ok(()));
        assert_eq!(allowance.wait(start), 1_999 * MS);
    }
}

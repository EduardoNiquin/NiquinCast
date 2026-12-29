//! For how long a client goes on trying to get back to its host, and how
//! often.

use std::time::{Duration, Instant};

/// How long a client goes without a stream, in all, before it gives up: long
/// enough for a router or a host to start again, and for a user to walk from
/// one network to another. After that whoever sat there has left, or knows.
const MOST_WITHOUT: Duration = Duration::from_mins(5);

/// The wait after the first attempt that failed. Each after it is twice as
/// long, up to the longest.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// How long a stream has to last for what went before it to be forgotten. A
/// host that loses every stream again within seconds would otherwise have
/// its client come back for ever.
const LASTED: Duration = Duration::from_mins(1);

/// What is left of the patience of a client whose connection was lost.
#[derive(Debug)]
pub(super) struct Patience {
    /// Since when there has been no stream.
    since: Instant,
    /// How long there was none before that.
    before: Duration,
    /// How long to wait after the next attempt, if it fails.
    wait: Duration,
}

impl Patience {
    /// That of a client which loses its first stream at `now`.
    pub(super) const fn from(now: Instant) -> Self {
        Self {
            since: now,
            before: Duration::ZERO,
            wait: FIRST_WAIT,
        }
    }

    /// None at all.
    #[cfg(test)]
    pub(super) fn used_up(now: Instant) -> Self {
        Self {
            before: MOST_WITHOUT,
            ..Self::from(now)
        }
    }

    /// Takes note that the connection was lost again at `now`. `greeted` says
    /// since when there was a stream, if there was one since.
    pub(super) fn lost_again(&mut self, greeted: Option<Instant>, now: Instant) {
        let Some(greeted) = greeted else { return };
        if now.saturating_duration_since(greeted) >= LASTED {
            *self = Self::from(now);
        } else {
            self.before += greeted.saturating_duration_since(self.since);
            self.since = now;
        }
    }

    /// Whether it is over at `now`.
    pub(super) fn is_over(&self, now: Instant) -> bool {
        self.before + now.saturating_duration_since(self.since) >= MOST_WITHOUT
    }

    /// Until when to wait after an attempt that failed at `now`.
    pub(super) fn next_attempt(&mut self, now: Instant) -> Instant {
        let wait = self.wait;
        self.wait = (2 * wait).min(LONGEST_WAIT);
        now + wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_client_waits_longer_and_longer_between_two_attempts_up_to_a_limit() {
        let lost = Instant::now();
        let mut patience = Patience::from(lost);

        let waits: Vec<_> = (0..6).map(|_| patience.next_attempt(lost) - lost).collect();

        let millis = [500, 1_000, 2_000, 4_000, 5_000, 5_000];
        assert_eq!(waits, millis.map(Duration::from_millis));
    }

    #[test]
    fn a_client_gives_up_after_five_minutes_without_a_stream() {
        let lost = Instant::now();
        let mut patience = Patience::from(lost);
        // Connected to and lost again before it was greeted: no stream.
        patience.lost_again(None, lost + 100 * SECOND);

        assert!(!patience.is_over(lost + 299 * SECOND));
        assert!(patience.is_over(lost + 300 * SECOND));
    }

    #[test]
    fn streams_that_are_lost_again_at_once_use_the_patience_up() {
        let mut now = Instant::now();
        let mut patience = Patience::from(now);
        let mut streams = 0;

        while !patience.is_over(now) {
            now += 10 * SECOND;
            let greeted = now;
            now += 5 * SECOND;
            patience.lost_again(Some(greeted), now);
            streams += 1;
        }

        // What counts is the time without one: ten seconds each time.
        assert_eq!(streams, 30);
        assert_eq!(patience.next_attempt(now), now + FIRST_WAIT);
    }

    #[test]
    fn a_stream_that_lasted_has_the_patience_begin_anew() {
        let lost = Instant::now();
        let mut patience = Patience::from(lost);
        patience.next_attempt(lost);

        let greeted = lost + 290 * SECOND;
        let again = greeted + LASTED;
        patience.lost_again(Some(greeted), again);

        assert!(!patience.is_over(again + 299 * SECOND));
        assert_eq!(patience.next_attempt(again), again + FIRST_WAIT);
    }
}

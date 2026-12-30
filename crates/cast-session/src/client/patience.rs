//! For how long a client goes on trying to get back to its host, and how
//! often.

use std::time::{Duration, Instant};

/// How long after it lost its stream a client goes on trying to get one that
/// lasts: long enough for a router or a host to start again, and for a user to
/// walk from one network to another. After that whoever sat there has left, or
/// knows.
const MOST: Duration = Duration::from_mins(5);

/// The wait before the first attempt, unless it is made at once, or after it.
/// Each after it is twice as long, up to the longest.
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// How long a stream has to last for what went before it to be forgotten. One
/// that is lost sooner is no better than an attempt that failed: a host that
/// greets and falls over, or whoever lets the greeting through and nothing
/// after it, would otherwise have the client come back at once, and for ever.
const LASTED: Duration = Duration::from_mins(1);

/// What is left of the patience of a client whose connection was lost.
#[derive(Debug)]
pub(super) struct Patience {
    /// Since when there has been no stream that lasted.
    since: Instant,
    /// How long to wait after the next attempt, if it fails.
    wait: Duration,
}

impl Patience {
    /// That of a client which loses its first stream at `now`.
    pub(super) const fn from(now: Instant) -> Self {
        Self {
            since: now,
            wait: FIRST_WAIT,
        }
    }

    /// None at all.
    #[cfg(test)]
    pub(super) fn used_up(now: Instant) -> Self {
        Self {
            since: now.checked_sub(MOST).unwrap(),
            ..Self::from(now)
        }
    }

    /// Takes note that a connection was lost at `now`, and says when to try to
    /// get another: at once if there was a stream on it that lasted, since the
    /// host had `greeted` the client.
    pub(super) fn lost(&mut self, greeted: Option<Instant>, now: Instant) -> Instant {
        if greeted.is_some_and(|at| now.saturating_duration_since(at) >= LASTED) {
            *self = Self::from(now);
            now
        } else {
            self.next_attempt(now)
        }
    }

    /// Whether it is over at `now`.
    pub(super) fn is_over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= MOST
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
        patience.lost(None, lost + 100 * SECOND);

        assert!(!patience.is_over(lost + 299 * SECOND));
        assert!(patience.is_over(lost + 300 * SECOND));
    }

    #[test]
    fn streams_that_do_not_last_are_waited_for_ever_longer_and_use_the_patience_up() {
        let first = Instant::now();
        let mut now = first;
        let mut patience = Patience::from(now);
        let mut waits = Vec::new();

        while !patience.is_over(now) {
            let greeted = now;
            now += 59 * SECOND;
            let next = patience.lost(Some(greeted), now);
            waits.push(next - now);
            now = next;
        }

        assert_eq!(waits[..4], [1, 2, 4, 8].map(|times| times * FIRST_WAIT));
        // As long as they were, they count as time without one.
        assert_eq!(waits.len(), 5);
    }

    #[test]
    fn a_stream_that_lasted_has_the_patience_begin_anew() {
        let lost = Instant::now();
        let mut patience = Patience::from(lost);
        patience.next_attempt(lost);

        let greeted = lost + 290 * SECOND;
        let again = greeted + LASTED;
        let next = patience.lost(Some(greeted), again);

        assert_eq!(next, again, "it goes at once");
        assert!(!patience.is_over(again + 299 * SECOND));
        assert_eq!(patience.next_attempt(again), again + FIRST_WAIT);
    }
}

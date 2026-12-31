//! Tells when a connection is falling behind: when a message sent now
//! would wait behind earlier ones instead of leaving at once.
//!
//! Two things show that messages are being produced faster than the
//! connection carries them:
//!
//! - **More in flight than the path holds, or datagrams that wait for QUIC
//!   to take them.** QUIC sends what the congestion window allows; the rest
//!   waits at the sender, and a message sent now would wait behind it. A
//!   message counts as in flight for a round trip after it left, until it
//!   may have been acknowledged. What waits and leaves within a moment does
//!   not count: a large message on its way over a fast path is no queue
//!   (ADR 0086).
//! - **A round trip well above the shortest seen.** Packets are waiting in a
//!   queue somewhere along the path.

use std::time::{Duration, Instant};

/// How far above the shortest round trip, beyond a quarter of it, the current
/// one may be before it counts as a queue. It covers ordinary jitter and the
/// delay a peer is allowed before acknowledging.
const ROUND_TRIP_SLACK: Duration = Duration::from_millis(50);

/// How far back the shortest round trip is remembered. Long enough to span a
/// period of queueing, short enough to follow a route that changed.
const FLOOR_WINDOW: Duration = Duration::from_secs(10);

/// What a connection currently knows about what it sent and its path.
#[derive(Debug, Clone, Copy)]
pub(super) struct PathState {
    /// Bytes of datagrams handed to the connection that wait for QUIC to
    /// take them, behind more than it holds.
    pub(super) waiting: u64,
    /// How many bytes may wait and still have left within a moment.
    pub(super) leaves_soon: u64,
    /// Bytes of the messages that left less than a round trip ago, which
    /// may not have been acknowledged yet.
    pub(super) in_flight: u64,
    /// How many may be in flight, counted so, before any waits.
    pub(super) may_be_in_flight: u64,
    /// The round trip of the packet sent last of those acknowledged: what
    /// the path takes now, which a smoothed round trip says only after many
    /// more packets.
    pub(super) round_trip: Duration,
}

/// Judges, from one state of the path to the next, whether messages queue.
#[derive(Debug, Default)]
pub(super) struct Queueing {
    round_trip: RoundTripFloor,
}

impl Queueing {
    /// Whether messages are queueing instead of arriving, on a connection
    /// whose path is in the state `path` at `now`.
    pub(super) fn is_backed_up(&mut self, path: PathState, now: Instant) -> bool {
        let floor = self.round_trip.observe(path.round_trip, now);
        if path.waiting > path.leaves_soon {
            return true;
        }
        // With nothing in flight nothing of ours is queueing, whatever the
        // path looks like: sending is also what measures it again.
        if path.in_flight == 0 {
            return false;
        }
        let waiting_to_be_sent = path.in_flight > path.may_be_in_flight;
        let queued_on_the_path = path.round_trip > floor + floor / 4 + ROUND_TRIP_SLACK;
        waiting_to_be_sent || queued_on_the_path
    }
}

/// The shortest round trip seen recently: what the path takes when nothing
/// is queueing on it.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RoundTripFloor {
    /// The shortest sample of the period in progress, and when it started.
    current: Option<(Instant, Duration)>,
    /// The shortest sample of the period before it.
    previous: Option<Duration>,
}

impl RoundTripFloor {
    /// Takes a sample and returns the shortest of the last one to two
    /// periods of [`FLOOR_WINDOW`].
    pub(super) fn observe(&mut self, sample: Duration, now: Instant) -> Duration {
        let current = match self.current {
            Some((started, shortest)) if now.saturating_duration_since(started) < FLOOR_WINDOW => {
                (started, shortest.min(sample))
            }
            Some((_, shortest)) => {
                self.previous = Some(shortest);
                (now, sample)
            }
            None => (now, sample),
        };
        self.current = Some(current);
        self.previous
            .map_or(current.1, |previous| previous.min(current.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALM: PathState = PathState {
        waiting: 0,
        leaves_soon: 1_000,
        in_flight: 1_000,
        may_be_in_flight: 10_000,
        round_trip: Duration::from_millis(100),
    };

    #[test]
    fn nothing_in_flight_is_never_a_queue() {
        let mut queueing = Queueing::default();
        let now = Instant::now();
        let idle = PathState {
            in_flight: 0,
            ..CALM
        };
        let slow = PathState {
            round_trip: CALM.round_trip * 10,
            may_be_in_flight: 0,
            ..idle
        };

        assert!(!queueing.is_backed_up(idle, now));
        assert!(!queueing.is_backed_up(slow, now));
    }

    #[test]
    fn datagrams_that_wait_to_leave_are_a_queue_until_they_have_left() {
        let mut queueing = Queueing::default();
        let now = Instant::now();
        let waiting = PathState {
            waiting: 1_200,
            ..CALM
        };

        assert!(queueing.is_backed_up(waiting, now));
        assert!(!queueing.is_backed_up(CALM, now));
    }

    #[test]
    fn datagrams_that_will_have_left_in_a_moment_are_no_queue() {
        let waiting = PathState {
            waiting: CALM.leaves_soon,
            ..CALM
        };

        assert!(!Queueing::default().is_backed_up(waiting, Instant::now()));
    }

    #[test]
    fn more_in_flight_than_there_may_be_is_a_queue() {
        let mut queueing = Queueing::default();
        let now = Instant::now();
        let full = PathState {
            in_flight: 10_000,
            ..CALM
        };
        let over = PathState {
            in_flight: 10_001,
            ..CALM
        };

        assert!(!queueing.is_backed_up(full, now));
        assert!(queueing.is_backed_up(over, now));
    }

    #[test]
    fn a_round_trip_well_above_the_shortest_seen_is_a_queue() {
        let mut queueing = Queueing::default();
        let now = Instant::now();
        assert!(!queueing.is_backed_up(CALM, now));

        let slightly_slower = PathState {
            round_trip: CALM.round_trip + Duration::from_millis(60),
            ..CALM
        };
        let much_slower = PathState {
            round_trip: CALM.round_trip * 2,
            ..CALM
        };

        assert!(!queueing.is_backed_up(slightly_slower, now));
        assert!(queueing.is_backed_up(much_slower, now));
    }

    #[test]
    fn the_shortest_recent_round_trip_is_the_reference() {
        let mut floor = RoundTripFloor::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let millis = Duration::from_millis;

        assert_eq!(floor.observe(millis(40), at(0)), millis(40));
        // A queue on the path inflates the samples; the floor stays.
        assert_eq!(floor.observe(millis(300), at(1)), millis(40));
        assert_eq!(floor.observe(millis(300), at(11)), millis(40));
        // Two periods later the old floor is forgotten: the route changed.
        assert_eq!(floor.observe(millis(300), at(21)), millis(300));
        assert_eq!(floor.observe(millis(90), at(22)), millis(90));
    }
}

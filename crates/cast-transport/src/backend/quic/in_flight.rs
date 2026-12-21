//! Tracks the unreliable messages in transit, to tell when a connection is
//! falling behind.
//!
//! A message is in flight from the moment it is handed over for sending until
//! the peer acknowledges all of it. Two things show that messages are being
//! produced faster than the connection carries them:
//!
//! - **More in flight than the congestion window.** The window is what QUIC
//!   allows on the network at once; whatever exceeds it waits at the sender.
//! - **A round trip well above the shortest seen.** Packets are waiting in a
//!   queue somewhere along the path.

use std::time::{Duration, Instant};

use tokio::task::JoinSet;

/// How far above the shortest round trip, beyond a quarter of it, the current
/// one may be before it counts as a queue. It covers ordinary jitter and the
/// delay a peer is allowed before acknowledging.
const ROUND_TRIP_SLACK: Duration = Duration::from_millis(50);

/// How far back the shortest round trip is remembered. Long enough to span a
/// period of queueing, short enough to follow a route that changed.
const FLOOR_WINDOW: Duration = Duration::from_secs(10);

/// What a connection currently measures about its path.
#[derive(Debug, Clone, Copy)]
pub(super) struct PathState {
    /// Estimated round trip time.
    pub(super) round_trip: Duration,
    /// Bytes QUIC allows on the network at once.
    pub(super) congestion_window: u64,
}

/// The unreliable messages the peer has not fully acknowledged yet.
#[derive(Default)]
pub(super) struct InFlight {
    bytes: u64,
    /// One task per message. Each yields the size of its message once the
    /// peer has acknowledged all of it, or the connection has ended.
    acknowledgements: JoinSet<u64>,
    round_trip: RoundTripFloor,
}

impl InFlight {
    /// Counts a message of `len` bytes as in flight until `acknowledged`
    /// completes.
    ///
    /// Must run inside the runtime.
    pub(super) fn track(
        &mut self,
        len: usize,
        acknowledged: impl Future<Output = ()> + Send + 'static,
    ) {
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        self.acknowledgements.spawn(async move {
            acknowledged.await;
            len
        });
        self.bytes = self.bytes.saturating_add(len);
        self.forget_acknowledged();
    }

    /// The bytes of the messages that are not acknowledged yet, as last
    /// counted.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Waits until every message is acknowledged or the connection ends.
    pub(super) async fn drain(&mut self) {
        while self.acknowledgements.join_next().await.is_some() {}
        self.bytes = 0;
    }

    /// Whether messages are queueing instead of arriving, on a connection
    /// whose path is in the state `path` at `now`.
    pub(super) fn is_backed_up(&mut self, path: PathState, now: Instant) -> bool {
        self.forget_acknowledged();

        let floor = self.round_trip.observe(path.round_trip, now);
        // With nothing in flight nothing of ours is queueing, whatever the
        // path looks like: sending is also what measures it again.
        if self.bytes == 0 {
            return false;
        }

        let waiting_to_be_sent = self.bytes > path.congestion_window;
        let queued_on_the_path = path.round_trip > floor + floor / 4 + ROUND_TRIP_SLACK;
        waiting_to_be_sent || queued_on_the_path
    }

    fn forget_acknowledged(&mut self) {
        while let Some(finished) = self.acknowledgements.try_join_next() {
            if let Ok(len) = finished {
                self.bytes = self.bytes.saturating_sub(len);
            }
        }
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
    use tokio::sync::oneshot;

    use super::*;

    const CALM: PathState = PathState {
        round_trip: Duration::from_millis(100),
        congestion_window: 10_000,
    };

    /// Messages that are acknowledged when the test says so.
    struct Scenario {
        runtime: tokio::runtime::Runtime,
        in_flight: InFlight,
        now: Instant,
    }

    impl Scenario {
        fn new() -> Self {
            Self {
                runtime: tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap(),
                in_flight: InFlight::default(),
                now: Instant::now(),
            }
        }

        /// Sends a message; passing the returned handle to
        /// [`acknowledge`](Self::acknowledge) acknowledges it.
        fn send(&mut self, len: usize) -> oneshot::Sender<()> {
            let (acknowledge, acknowledged) = oneshot::channel::<()>();
            let _context = self.runtime.enter();
            self.in_flight.track(len, async {
                let _ = acknowledged.await;
            });
            acknowledge
        }

        fn acknowledge(&mut self, message: oneshot::Sender<()>) {
            drop(message);
            // Lets the task that watches the message notice.
            self.runtime.block_on(tokio::task::yield_now());
        }

        fn is_backed_up(&mut self, path: PathState) -> bool {
            self.in_flight.is_backed_up(path, self.now)
        }
    }

    #[test]
    fn nothing_in_flight_is_never_a_queue() {
        let mut scenario = Scenario::new();
        let congested_path = PathState {
            round_trip: CALM.round_trip * 10,
            congestion_window: 0,
        };

        assert!(!scenario.is_backed_up(CALM));
        assert!(!scenario.is_backed_up(congested_path));
    }

    #[test]
    fn what_fits_in_the_congestion_window_is_not_a_queue() {
        let mut scenario = Scenario::new();
        let _first = scenario.send(4_000);
        let _second = scenario.send(6_000);

        assert!(!scenario.is_backed_up(CALM));
    }

    #[test]
    fn more_than_the_congestion_window_is_a_queue_until_it_is_acknowledged() {
        let mut scenario = Scenario::new();
        let first = scenario.send(4_000);
        let _second = scenario.send(6_001);
        assert!(scenario.is_backed_up(CALM));

        scenario.acknowledge(first);

        assert!(!scenario.is_backed_up(CALM));
    }

    #[test]
    fn a_round_trip_well_above_the_shortest_seen_is_a_queue() {
        let mut scenario = Scenario::new();
        let _message = scenario.send(1);
        assert!(!scenario.is_backed_up(CALM));

        let slightly_slower = PathState {
            round_trip: CALM.round_trip + Duration::from_millis(60),
            ..CALM
        };
        let much_slower = PathState {
            round_trip: CALM.round_trip * 2,
            ..CALM
        };

        assert!(!scenario.is_backed_up(slightly_slower));
        assert!(scenario.is_backed_up(much_slower));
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

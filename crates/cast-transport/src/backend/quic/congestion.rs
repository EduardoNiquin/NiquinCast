//! A congestion controller for a stream that is watched as it happens.
//!
//! QUIC's own controllers are made for transfers. They take every lost
//! packet for a full queue and cut their window by a third, and they grow it
//! back by the round trip. On a path that loses a few packets in a thousand
//! without being full, with a round trip of a quarter of a second, that
//! keeps a stream far below what the path carries (ADR 0019).
//!
//! This one goes by delay instead. It holds a rate, and allows in flight
//! twice what that rate carries in the shortest round trip. A lost packet
//! alone does not lower it: it goes down by a little once per round trip
//! while packets queue, or while many are lost, and it goes up while the
//! window is what holds the sender back, or while the sender uses half the
//! rate or more. A sender that follows the rate, as a host does, never
//! fills the window, and finds out that the path carries more by using
//! what it is given (ADR 0027).

use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use quinn::congestion::{Controller, ControllerFactory};
use quinn_proto::RttEstimator;

use super::queueing::RoundTripFloor;

/// What the round trip is taken to be before it is measured: what QUIC
/// takes it to be.
const INITIAL_ROUND_TRIP: Duration = Duration::from_millis(333);

/// The rate a connection starts at, in bytes per second: 1 Mbit/s, below
/// any stream of a screen worth watching.
const INITIAL_RATE: u64 = 125_000;

/// The rate it never goes below, in bytes per second: 128 kbit/s.
const LEAST_RATE: u64 = 16_000;

/// The window, in packets, that it never goes below.
const LEAST_WINDOW_PACKETS: u64 = 4;

/// How many times what the rate carries in the shortest round trip may be
/// in flight. The rest is room for a frame that leaves at once, for
/// acknowledgements that wait, and for a round trip that varies.
const HEADROOM: u64 = 2;

/// How far the smoothed round trip may be above the shortest one before
/// packets are taken to queue. Less than a frame of a slow link takes to go
/// through it is not a queue.
pub(super) const QUEUE_LIMIT: Duration = Duration::from_millis(30);

/// The share of lost bytes in a round trip, as a fraction, that is taken
/// for a full queue: one in ten. Fewer are the path, not the stream.
const LOSS_LIMIT: (u64, u64) = (1, 10);

/// The fewest bytes lost in a round trip that are taken for a full queue:
/// three of the smallest packets QUIC sends. A queue that overflows loses
/// packets in a row; one lost in a round trip that carried little, as while
/// the connection is set up, is no queue.
const LEAST_LOSS: u64 = 3 * 1_200;

/// What the rate is multiplied by, as a fraction, after a round trip with
/// a queue or with too many losses.
const BACK_OFF: (u64, u64) = (85, 100);

/// What it is multiplied by after a round trip in which the window held the
/// sender back, once it has been too high.
const GROWTH: (u64, u64) = (105, 100);

/// The share of the rate, as a fraction, that a sender has to use in a
/// round trip for the rate to grow without the window holding it back. The
/// rate then stays within twice what the sender uses, so that it never runs
/// far ahead of what the path was shown to carry.
const USED_TO_GROW: (u64, u64) = (1, 2);

/// The shortest a round of measuring lasts. On a local network a round
/// trip is a millisecond, too short to grow or back off by.
const SHORTEST_ROUND: Duration = Duration::from_millis(50);

/// What the controller believes the path carries, and what it learns in the
/// round trip in progress.
#[derive(Debug, Clone)]
struct Estimate {
    /// Bytes a second the path is believed to carry.
    rate: u64,
    /// Whether the rate has never been too high. Until it is, it doubles
    /// each round trip in which the window held the sender back.
    starting: bool,
    /// The smoothed round trip.
    round_trip: Duration,
    /// The shortest recent round trip: the path without a queue.
    shortest: RoundTripFloor,
    /// The shortest recent round trip, as last seen.
    floor: Duration,
    round: Round,
}

/// What happened in one round trip.
#[derive(Debug, Clone, Copy)]
struct Round {
    started: Instant,
    acknowledged: u64,
    lost: u64,
    /// Whether the path marked a packet as having met a queue.
    marked: bool,
    /// Whether the window was full when acknowledgements came.
    held_back: bool,
}

impl Estimate {
    fn starting_at(now: Instant) -> Self {
        Self {
            rate: INITIAL_RATE,
            starting: true,
            round_trip: INITIAL_ROUND_TRIP,
            shortest: RoundTripFloor::default(),
            floor: INITIAL_ROUND_TRIP,
            round: Round::starting_at(now),
        }
    }

    /// The bytes that may be in flight, for packets of `mtu` bytes.
    fn window(&self, mtu: u64) -> u64 {
        window(self.rate, self.floor, mtu)
    }

    /// Takes note of `bytes` acknowledged at `now`, of a packet sent at
    /// `sent`. `round_trip` is the smoothed round trip after it.
    fn acknowledged(&mut self, bytes: u64, sent: Instant, now: Instant, round_trip: Duration) {
        self.round.acknowledged = self.round.acknowledged.saturating_add(bytes);
        self.round_trip = round_trip;
        let sample = now.saturating_duration_since(sent);
        self.floor = self.shortest.observe(sample, now);
    }

    /// Takes note that the window was full when the last acknowledgements
    /// came.
    fn held_back(&mut self) {
        self.round.held_back = true;
    }

    /// Takes note of `bytes` that were lost, or of a packet that the path
    /// marked as having met a queue if `bytes` is nothing.
    fn lost(&mut self, bytes: u64) {
        if bytes == 0 {
            self.round.marked = true;
        }
        self.round.lost = self.round.lost.saturating_add(bytes);
    }

    /// Everything sent for a while was lost: the path was cut off. It is
    /// found again from the least rate.
    fn lost_everything(&mut self, now: Instant) {
        self.rate = LEAST_RATE;
        self.starting = true;
        self.round = Round::starting_at(now);
    }

    /// Ends the round at `now` if it has lasted a round trip, and changes
    /// the rate by what happened in it.
    fn end_round_if_due(&mut self, now: Instant) {
        let lasted = now.saturating_duration_since(self.round.started);
        if lasted < self.round_trip.max(SHORTEST_ROUND) {
            return;
        }

        let Round {
            acknowledged,
            lost,
            marked,
            held_back,
            ..
        } = self.round;
        let queued = self.round_trip.saturating_sub(self.floor) > QUEUE_LIMIT;
        let losing = lost >= LEAST_LOSS
            && lost.saturating_mul(LOSS_LIMIT.1)
                > acknowledged
                    .saturating_add(lost)
                    .saturating_mul(LOSS_LIMIT.0);
        let used = per_second(acknowledged, lasted).saturating_mul(USED_TO_GROW.1)
            >= self.rate.saturating_mul(USED_TO_GROW.0);
        if queued || losing || marked {
            let mut rate = scale(self.rate, BACK_OFF);
            // A rate that doubled until the window it gave was too much for
            // the path is far above what the path carries, which is what
            // came through while the window was full.
            if std::mem::replace(&mut self.starting, false) && held_back {
                rate = rate.min(per_second(acknowledged, lasted));
            }
            self.rate = rate.max(LEAST_RATE);
        } else if held_back || used {
            let growth = if self.starting { (2, 1) } else { GROWTH };
            self.rate = scale(self.rate, growth);
        }
        self.round = Round::starting_at(now);
    }
}

impl Round {
    const fn starting_at(now: Instant) -> Self {
        Self {
            started: now,
            acknowledged: 0,
            lost: 0,
            marked: false,
            held_back: false,
        }
    }
}

/// The window that lets `rate` through a path whose shortest round trip is
/// `round_trip`, for packets of `mtu` bytes.
fn window(rate: u64, round_trip: Duration, mtu: u64) -> u64 {
    let micros = u64::try_from(round_trip.as_micros()).unwrap_or(u64::MAX);
    let carried = rate.saturating_mul(micros) / 1_000_000;
    carried
        .saturating_mul(HEADROOM)
        .max(mtu.saturating_mul(LEAST_WINDOW_PACKETS))
}

/// `bytes` over `time`, a second at a time.
fn per_second(bytes: u64, time: Duration) -> u64 {
    let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX).max(1);
    bytes.saturating_mul(1_000_000) / micros
}

/// `value` multiplied by the fraction `by`, and changed by at least one if
/// the fraction is not one.
fn scale(value: u64, (numerator, denominator): (u64, u64)) -> u64 {
    let scaled = value.saturating_mul(numerator) / denominator;
    match numerator.cmp(&denominator) {
        std::cmp::Ordering::Greater => scaled.max(value.saturating_add(1)),
        std::cmp::Ordering::Less => scaled.min(value.saturating_sub(1)),
        std::cmp::Ordering::Equal => scaled,
    }
}

/// The controller of one connection.
#[derive(Debug, Clone)]
pub(super) struct RealTimeController {
    estimate: Estimate,
    mtu: u64,
    /// Bytes acknowledged by the batch of acknowledgements in progress.
    batch: u64,
}

impl RealTimeController {
    /// A controller that has found its path to carry `bytes_per_second`.
    #[cfg(test)]
    pub(super) fn found(bytes_per_second: u64) -> Self {
        let mut estimate = Estimate::starting_at(Instant::now());
        estimate.rate = bytes_per_second;
        estimate.starting = false;
        Self {
            estimate,
            mtu: 1_200,
            batch: 0,
        }
    }

    /// Bits a second the path is found to carry: the rate, once it has
    /// been too high for the path. Until then it is a guess that grows.
    pub(super) fn carried(&self) -> Option<u64> {
        let Estimate { rate, starting, .. } = self.estimate;
        (!starting).then(|| rate.saturating_mul(8))
    }
}

impl Controller for RealTimeController {
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        _app_limited: bool,
        rtt: &RttEstimator,
    ) {
        self.batch = self.batch.saturating_add(bytes);
        self.estimate.acknowledged(bytes, sent, now, rtt.get());
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        _app_limited: bool,
        _largest_packet_num_acked: Option<u64>,
    ) {
        // What was in flight before these acknowledgements came: if the
        // window had no room for another packet, it held the sender back.
        let before = in_flight.saturating_add(std::mem::take(&mut self.batch));
        if before.saturating_add(self.mtu) > self.window() {
            self.estimate.held_back();
        }
        self.estimate.end_round_if_due(now);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        _sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        if is_persistent_congestion {
            self.estimate.lost_everything(now);
        } else {
            self.estimate.lost(lost_bytes);
        }
    }

    fn on_mtu_update(&mut self, new_mtu: u16) {
        self.mtu = u64::from(new_mtu);
    }

    fn window(&self) -> u64 {
        self.estimate.window(self.mtu)
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        window(INITIAL_RATE, INITIAL_ROUND_TRIP, self.mtu)
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Makes a [`RealTimeController`] for each connection.
#[derive(Debug)]
pub(super) struct RealTimeControllers;

impl ControllerFactory for RealTimeControllers {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        Box::new(RealTimeController {
            estimate: Estimate::starting_at(now),
            mtu: u64::from(current_mtu),
            batch: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const MTU: u64 = 1_200;
    /// The round trip of the link to the laptop.
    const FAR: Duration = Duration::from_millis(270);

    /// A controller fed by hand, one round trip at a time.
    struct Path {
        estimate: Estimate,
        now: Instant,
    }

    impl Path {
        /// A path whose round trip is `round_trip` without a queue.
        fn new(round_trip: Duration) -> Self {
            let now = Instant::now();
            let mut path = Self {
                estimate: Estimate::starting_at(now),
                now,
            };
            path.acknowledge(MTU, round_trip);
            path
        }

        /// A packet of `bytes` acknowledged now, with the smoothed round
        /// trip at `round_trip`.
        fn acknowledge(&mut self, bytes: u64, round_trip: Duration) {
            let sent = self.now.checked_sub(round_trip).unwrap();
            self.estimate
                .acknowledged(bytes, sent, self.now, round_trip);
        }

        /// One round trip in which `bytes` were acknowledged, over packets
        /// that took `round_trip`, and the window was full if `held_back`.
        fn round(&mut self, bytes: u64, round_trip: Duration, held_back: bool) {
            self.acknowledge(bytes, round_trip);
            if held_back {
                self.estimate.held_back();
            }
            self.now += round_trip;
            self.acknowledge(0, round_trip);
            self.estimate.end_round_if_due(self.now);
        }

        fn rate(&self) -> u64 {
            self.estimate.rate
        }
    }

    #[test]
    fn a_connection_starts_with_room_for_a_megabit_over_its_round_trip() {
        let path = Path::new(FAR);

        // 1 Mbit/s for 270 ms, twice.
        assert_eq!(path.estimate.window(MTU), 67_500);
    }

    #[test]
    fn the_window_never_closes_below_a_few_packets() {
        let path = Path::new(MS);

        assert_eq!(path.estimate.window(MTU), 4 * MTU);
    }

    #[test]
    fn the_rate_doubles_each_round_trip_that_the_window_holds_the_sender_back() {
        let mut path = Path::new(FAR);

        path.round(10_000, FAR, true);
        assert_eq!(path.rate(), 2 * INITIAL_RATE);
        path.round(10_000, FAR, true);
        assert_eq!(path.rate(), 4 * INITIAL_RATE);
    }

    #[test]
    fn a_window_with_room_to_spare_does_not_grow() {
        let mut path = Path::new(FAR);

        path.round(10_000, FAR, false);

        assert_eq!(path.rate(), INITIAL_RATE);
    }

    /// A round trip's worth of the rate, as a share `numerator` of
    /// `denominator`.
    fn share_of_a_round(rate: u64, (numerator, denominator): (u64, u64)) -> u64 {
        rate * u64::try_from(FAR.as_millis()).unwrap() / 1_000 * numerator / denominator
    }

    #[test]
    fn a_sender_that_uses_half_the_rate_makes_it_grow_without_filling_the_window() {
        let mut path = Path::new(FAR);
        path.round(10_000, FAR + 40 * MS, true);
        let found = path.rate();

        path.round(share_of_a_round(found, (11, 20)), FAR, false);

        assert_eq!(path.rate(), found * 105 / 100);
    }

    #[test]
    fn a_sender_that_uses_less_than_half_the_rate_leaves_it_as_it_is() {
        let mut path = Path::new(FAR);
        path.round(10_000, FAR + 40 * MS, true);
        let found = path.rate();

        path.round(share_of_a_round(found, (2, 5)), FAR, false);

        assert_eq!(path.rate(), found);
    }

    #[test]
    fn a_sender_that_uses_the_rate_while_packets_queue_still_slows_it_down() {
        let mut path = Path::new(FAR);
        path.round(10_000, FAR + 40 * MS, true);
        let found = path.rate();

        path.round(share_of_a_round(found, (1, 1)), FAR + 40 * MS, false);

        assert_eq!(path.rate(), found * 85 / 100);
    }

    #[test]
    fn what_the_path_carries_is_known_once_the_rate_was_too_high() {
        let controller = Arc::new(RealTimeControllers).build(Instant::now(), 1_200);
        let path = Path::new(FAR);
        let mut found = Path::new(FAR);
        found.round(10_000, FAR + 40 * MS, true);
        let carried = |estimate: &Estimate| {
            RealTimeController {
                estimate: estimate.clone(),
                mtu: MTU,
                batch: 0,
            }
            .carried()
        };

        assert_eq!(carried(&path.estimate), None);
        assert_eq!(carried(&found.estimate), Some(found.rate() * 8));
        // What QUIC is given is the same controller.
        let controller = controller.into_any().downcast::<RealTimeController>();
        assert_eq!(controller.unwrap().carried(), None);
    }

    #[test]
    fn a_few_lost_packets_change_nothing() {
        let mut path = Path::new(FAR);

        // One packet in a hundred, which no full queue loses.
        path.estimate.lost(1_200);
        path.round(118_800, FAR, true);

        assert_eq!(path.rate(), 2 * INITIAL_RATE);
    }

    #[test]
    fn a_packet_lost_in_a_round_trip_that_carried_little_changes_nothing() {
        let mut path = Path::new(FAR);

        // One in five, while the connection was being set up.
        path.estimate.lost(1_200);
        path.round(3_600, FAR, true);

        assert_eq!(path.rate(), 2 * INITIAL_RATE);
    }

    #[test]
    fn many_lost_packets_slow_the_stream_down_by_a_little() {
        let mut path = Path::new(FAR);

        path.estimate.lost(12_000);
        path.round(88_000, FAR, true);

        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
    }

    #[test]
    fn a_packet_marked_by_a_queue_slows_the_stream_down() {
        let mut path = Path::new(FAR);

        path.estimate.lost(0);
        path.round(1_000_000, FAR, true);

        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
    }

    #[test]
    fn a_queue_slows_the_stream_down_once_a_round_trip() {
        let mut path = Path::new(FAR);
        let queued = FAR + 40 * MS;

        // More came through than the rate: it was not too far above.
        path.round(1_000_000, queued, true);
        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
        path.round(10_000, queued, true);
        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100 * 85 / 100);
    }

    #[test]
    fn a_start_that_overshot_falls_to_what_came_through() {
        let mut path = Path::new(FAR);
        let queued = FAR + 40 * MS;

        path.round(10_000, queued, true);

        // The packet of the first round trip and these, over 310 ms.
        assert_eq!(path.rate(), (MTU + 10_000) * 1_000 / 310);
    }

    #[test]
    fn a_start_that_met_a_queue_it_did_not_fill_only_slows_down() {
        let mut path = Path::new(FAR);

        path.round(10_000, FAR + 40 * MS, false);

        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
    }

    #[test]
    fn a_round_trip_that_varies_a_little_is_no_queue() {
        let mut path = Path::new(FAR);

        path.round(10_000, FAR + 25 * MS, true);

        assert_eq!(path.rate(), 2 * INITIAL_RATE);
    }

    #[test]
    fn once_the_rate_was_too_high_it_grows_slowly() {
        let mut path = Path::new(FAR);
        path.round(10_000, FAR + 40 * MS, true);
        let after_the_queue = path.rate();

        path.round(10_000, FAR, true);

        assert_eq!(path.rate(), after_the_queue * 105 / 100);
    }

    #[test]
    fn a_round_lasts_a_round_trip() {
        let mut path = Path::new(FAR);
        path.estimate.held_back();

        path.now += FAR.saturating_sub(MS);
        path.estimate.end_round_if_due(path.now);
        assert_eq!(path.rate(), INITIAL_RATE);

        path.now += MS;
        path.estimate.end_round_if_due(path.now);
        assert_eq!(path.rate(), 2 * INITIAL_RATE);
    }

    #[test]
    fn a_round_on_a_local_network_lasts_long_enough_to_measure() {
        let mut path = Path::new(MS);
        path.estimate.held_back();

        path.now += 10 * MS;
        path.estimate.end_round_if_due(path.now);
        assert_eq!(path.rate(), INITIAL_RATE);

        path.now += SHORTEST_ROUND;
        path.estimate.end_round_if_due(path.now);
        assert_eq!(path.rate(), 2 * INITIAL_RATE);
    }

    #[test]
    fn the_rate_never_falls_below_the_least() {
        let mut path = Path::new(FAR);

        // Long enough for the shortest round trip to be forgotten, from
        // a sender that uses too little of the rate to make it grow then.
        for _ in 0..100 {
            path.round(1_000, FAR + 100 * MS, false);
        }

        assert_eq!(path.rate(), LEAST_RATE);
    }

    #[test]
    fn a_path_that_was_cut_off_is_found_again_from_the_least_rate() {
        let mut path = Path::new(FAR);
        path.round(10_000, FAR + 40 * MS, true);

        path.estimate.lost_everything(path.now);
        assert_eq!(path.rate(), LEAST_RATE);
        path.round(10_000, FAR, true);

        assert_eq!(path.rate(), 2 * LEAST_RATE);
    }

    #[test]
    fn scaling_always_changes_a_value() {
        assert_eq!(scale(10, (105, 100)), 11);
        assert_eq!(scale(10, (85, 100)), 8);
        assert_eq!(scale(1, (85, 100)), 0);
        assert_eq!(scale(10, (2, 1)), 20);
    }
}

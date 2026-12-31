//! A congestion controller for a stream that is watched as it happens.
//!
//! QUIC's own controllers are made for transfers. They take every lost
//! packet for a full queue and cut their window by a third, and they grow it
//! back by the round trip. On a path that loses a few packets in a thousand
//! without being full, with a round trip of a quarter of a second, that
//! keeps a stream far below what the path carries (ADR 0019).
//!
//! This one goes by delay instead. It holds a rate, and allows in flight
//! twice what that rate carries in the shortest round trip, or what it
//! carries in the round trip there is where that is longer. A lost packet
//! alone does not lower it: it goes down once per round trip while packets
//! queue, or while many are lost, by a little or to what came through the
//! queue, and it goes up while the window is what holds the sender back, or
//! while the sender uses half the rate or more. While the sender uses less,
//! a round trip that took long says nothing, and nor does what a path hands
//! out late because it stood still for a moment. A sender that follows the
//! rate, as a host does, never fills the window, and finds out that the
//! path carries more by using what it is given (ADR 0027, ADR 0037). The
//! tests in `tests/simulated.rs` run it on paths of many kinds (ADR 0086).

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use quinn::congestion::{Controller, ControllerFactory};
use quinn_proto::RttEstimator;

use super::config::MAX_ACK_DELAY;
use super::loss::{Runs, Told};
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

/// The fewest bytes acknowledged, of packets that met a queue, by which the
/// rate that came through the queue is judged: four of the smallest packets
/// QUIC sends. Fewer are a keyframe's last packets, or a round trip that
/// jittered, and say nothing of the path.
const LEAST_QUEUED: u64 = 4 * 1_200;

/// How long packets have to have come through a queue for the rate that they
/// came at to halve the one that is held: twice as long to come down to a
/// quarter. A path that carries a tenth for 50 ms, as a radio does now and
/// then, looks like one that got ten times narrower until those are over. On
/// a path whose round trip is long one round trip tells them apart (ADR
/// 0086).
const TO_HALVE: Duration = Duration::from_millis(25);

/// The share, as a fraction, of the bytes that a queue holds for as long as
/// a packet waited that have to have come through meanwhile. A path that
/// stood still for a moment, as a radio and its peer do, hands out what came
/// to it after that, late and with little ahead of it: that is no queue, and
/// the rate it comes at says nothing of what the path carries (ADR 0086).
const EXPLAINED: (u64, u64) = (3, 4);

/// How long a packet may have waited at the most for that to be asked. On a
/// link that got narrower a rate measured too high explains nothing either,
/// and what waits longer than this is in the way whatever made it wait.
const LONGEST_STILL: Duration = Duration::from_millis(250);

/// The bytes acknowledged together that say how long the path was busy have
/// to be more than these: one packet. A peer acknowledges every second
/// packet at once and lets one alone wait for a moment, which is not the
/// path's doing.
const LONE: u64 = 1_200;

/// How long the path may at least take to carry what is still in flight for
/// a queue on it to be taken as drained: little enough not to count as one
/// although the rate be above what the path carries.
const DRAINED: Duration = Duration::from_millis(25);

/// What the controller believes the path carries, and what it learns in the
/// round trip in progress.
#[derive(Debug, Clone)]
struct Estimate {
    /// Bytes a second the path is believed to carry.
    rate: u64,
    /// Bytes a second it is known not to carry more than, if that is known.
    ceiling: Option<u64>,
    /// Whether the rate has never been too high. Until it is, it doubles
    /// each round trip in which the window held the sender back.
    starting: bool,
    /// The smoothed round trip.
    round_trip: Duration,
    /// The shortest recent round trip: the path without a queue.
    shortest: RoundTripFloor,
    /// The shortest recent round trip, as last seen.
    floor: Duration,
    /// The round trip of the packet sent last of those acknowledged, and
    /// when it was sent: what the path is like now, where the smoothed
    /// round trip is what it was like over the last few. The shortest one
    /// once the queue that packet met has drained.
    newest: Option<(Instant, Duration)>,
    /// The batch of acknowledgements in progress.
    batch: Batch,
    /// When the batch of acknowledgements before it came.
    last_batch: Option<Instant>,
    /// What came through, to tell a queue from a path that stood still.
    came: Came,
    round: Round,
    /// Whether the window held the sender back in the round trip before
    /// the one in progress: what is acknowledged in this one then left
    /// while the window was full.
    held_back_before: bool,
}

/// The acknowledgements that came together, as QUIC hands them over.
#[derive(Debug, Clone, Copy, Default)]
struct Batch {
    bytes: u64,
    /// When the packet sent first of them was sent, and its bytes.
    oldest: Option<(Instant, u64)>,
    /// When the packet sent last of them was sent, and whether it met a
    /// queue on its way.
    newest: Option<(Instant, bool)>,
}

/// What has come through the path, by when it was acknowledged.
#[derive(Debug, Clone, Default)]
struct Came {
    bytes: u64,
    /// When each batch was acknowledged, and the bytes that had come with
    /// it, from the last one before the newest packet of a batch was sent.
    batches: VecDeque<(Instant, u64)>,
}

/// The longest that a packet waited, of those not acknowledged alone, and
/// the bytes that came through from when it was sent until it was
/// acknowledged.
#[derive(Debug, Clone, Copy)]
struct Waited {
    time: Duration,
    came: u64,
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
    /// The acknowledgements of packets that met a queue on their way.
    queued: Option<Queued>,
    waited: Waited,
}

/// The acknowledgements, in one round trip, of packets that met a queue.
///
/// A packet that met a queue found the path busy when it came, and kept it
/// busy until it left: since the acknowledgements before it, the path did
/// nothing but carry it and those queued ahead of it. Its acknowledgement
/// comes back as long after theirs as that took, so the bytes of such
/// acknowledgements over the time since the ones before them are what the
/// path carries. A path that stood idle while the sender held back was busy
/// only from when the first packet after that came to it. A machine that
/// held the acknowledgements up for longer than a round trip of the path
/// gives no such time, and nor does a packet acknowledged alone.
#[derive(Debug, Clone, Copy, Default)]
struct Queued {
    bytes: u64,
    /// The time they took since the acknowledgements before each of them.
    busy: Duration,
}

impl Estimate {
    /// What is believed at `now` of a path of which nothing is known, but that
    /// it carries no more than `ceiling` if there is one.
    fn starting_at(now: Instant, ceiling: Option<u64>) -> Self {
        Self {
            rate: INITIAL_RATE,
            ceiling,
            starting: true,
            round_trip: INITIAL_ROUND_TRIP,
            shortest: RoundTripFloor::default(),
            floor: INITIAL_ROUND_TRIP,
            newest: None,
            batch: Batch::default(),
            last_batch: None,
            came: Came::default(),
            round: Round::starting_at(now),
            held_back_before: false,
        }
    }

    /// The bytes that may be in flight, for packets of `mtu` bytes.
    ///
    /// The shortest round trip is one that nothing held up. On a short path
    /// what is acknowledged takes several times as long, for the radio, the
    /// two machines and the time a peer lets pass, and a window for the
    /// shortest one lets through a fraction of the rate (ADR 0086). So it
    /// also holds what the rate carries in the round trip there is, up to
    /// what [`unacknowledged_for`](Self::unacknowledged_for) says: a queue
    /// it makes then stays below [`QUEUE_LIMIT`].
    fn window(&self, mtu: u64) -> u64 {
        // The rate cannot grow past a ceiling to make the window of a short
        // path hold what waits to be acknowledged. That is all the time there.
        let round_trip = if self.ceiling.is_some() {
            self.floor.max(MAX_ACK_DELAY)
        } else {
            self.floor
        };
        let there_is = self.round_trip.min(self.unacknowledged_for());
        window(self.rate, round_trip, mtu).max(carried_in(there_is, self.rate))
    }

    /// How long a packet may go unacknowledged on a path without a queue:
    /// the shortest round trip, and the time a peer may let pass.
    fn unacknowledged_for(&self) -> Duration {
        self.floor + MAX_ACK_DELAY
    }

    /// Takes note of `bytes` acknowledged at `now`, of a packet sent at
    /// `sent`. `round_trip` is the smoothed round trip after it.
    fn acknowledged(&mut self, bytes: u64, sent: Instant, now: Instant, round_trip: Duration) {
        self.round.acknowledged = self.round.acknowledged.saturating_add(bytes);
        self.round_trip = round_trip;
        let sample = now.saturating_duration_since(sent);
        self.floor = self.shortest.observe(sample, now);
        if self.newest.is_none_or(|(newest, _)| sent >= newest) {
            self.newest = Some((sent, sample));
        }
        let queued = sample.saturating_sub(self.floor) > QUEUE_LIMIT;
        self.batch.bytes = self.batch.bytes.saturating_add(bytes);
        if self.batch.oldest.is_none_or(|(oldest, _)| sent < oldest) {
            self.batch.oldest = Some((sent, bytes));
        }
        if self.batch.newest.is_none_or(|(newest, _)| sent >= newest) {
            self.batch.newest = Some((sent, queued));
        }
    }

    /// Takes note that the acknowledgements that came at `now` are all
    /// there.
    fn batch_ended(&mut self, now: Instant) {
        let Batch {
            bytes,
            oldest,
            newest,
        } = std::mem::take(&mut self.batch);
        // An acknowledgement of nothing tells nothing of the path.
        if bytes == 0 {
            return;
        }
        if let Some((sent, _)) = newest {
            let came = self.came.since(sent, bytes, now);
            let time = now
                .saturating_duration_since(sent)
                .saturating_sub(self.floor);
            if bytes > LONE && time >= self.round.waited.time {
                self.round.waited = Waited { time, came };
            }
        }
        let queued = newest.is_some_and(|(_, queued)| queued);
        let Some(last) = self.last_batch.replace(now) else {
            return;
        };
        // Acknowledgements that came more than a round trip of the path
        // after those before them waited for something else: a machine
        // that held the sender or its peer up, as Windows does (ADR 0024).
        let since_last = now.saturating_duration_since(last);
        if !queued || bytes <= LONE || since_last > self.floor {
            return;
        }
        // A path that had nothing left to carry when the first of these
        // packets came to it stood idle until then. That one would have
        // come back after the shortest round trip, and the path was busy
        // with the others since.
        match oldest.map(|(sent, bytes)| (sent + self.floor, bytes)) {
            Some((back, first)) if back > last => self.round.queued(
                bytes.saturating_sub(first),
                now.saturating_duration_since(back),
            ),
            _ => self.round.queued(bytes, since_last),
        }
    }

    /// Takes note that `bytes` are still in flight after the last
    /// acknowledgements.
    ///
    /// The packets that made a queue are acknowledged once they have left
    /// it, and a path holds what it carries in a round trip without a
    /// queue. With less than that in flight the queue is gone, however long
    /// the last packet acknowledged waited in it, and the next will meet
    /// none. Waiting for its acknowledgement to say so would hold a stream
    /// back for a round trip, and for as long as the queue once was if that
    /// one acknowledgement is lost (ADR 0052).
    fn still_in_flight(&mut self, bytes: u64) {
        // Half a round trip, because the rate may be twice what the path
        // carries. While it doubles it may be more.
        let drained = if self.starting {
            DRAINED
        } else {
            DRAINED.max(self.floor / 2)
        };
        if bytes <= carried_in(drained, self.rate)
            && let Some((_, round_trip)) = &mut self.newest
        {
            *round_trip = self.floor;
        }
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
        self.held_back_before = false;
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
            queued: through_a_queue,
            waited,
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
        // Packets that waited in a queue left it at the rate the path
        // carries. A rate far above it, as one that grew while the sender
        // used half of it, or doubled at the start, or one that the path
        // narrowed under, comes down to it at once instead of a little each
        // round trip while the queue fills.
        let carried = through_a_queue
            .filter(|queued| waited.in_a_queue_that_left_at(queued.rate()))
            .and_then(|queued| queued.lowers(self.rate))
            .filter(|&carried| carried < self.rate);
        // A sender that leaves most of the rate unused did not make a queue
        // by it. Unless enough came through one to tell, what held its few
        // packets up is something else, and nothing would ever bring the rate
        // of a screen that stands still up again (ADR 0086).
        let queued = queued && (used || held_back || carried.is_some());
        if queued || losing || marked {
            let mut rate = scale(self.rate, BACK_OFF);
            if let Some(carried) = carried
                && carried < rate
            {
                tracing::debug!(
                    from_bits = self.rate.saturating_mul(8),
                    to_bits = carried.saturating_mul(8),
                    round_trip_ms = self.round_trip.as_millis(),
                    floor_ms = self.floor.as_millis(),
                    "the rate comes down to what came through a queue"
                );
                rate = carried;
            }
            // A rate that doubled until the window it gave was too much for
            // the path is far above what the path carries. On a path that
            // loses packets instead of queueing them, nothing above says
            // what that is: it is what came through in a round trip whose
            // packets left while the window was full, as they did if the
            // window held the sender back in the round trip before this one
            // too. After a round trip with room in the window, what is
            // acknowledged is what the sender chose to send: the packets
            // that set a connection up, while its first keyframe fills the
            // window, are no measure of the path.
            let started = std::mem::replace(&mut self.starting, false);
            if started && carried.is_none() && held_back && self.held_back_before {
                rate = rate.min(per_second(acknowledged, lasted));
            }
            self.rate = rate.max(LEAST_RATE);
        } else if held_back || used {
            let growth = if self.starting { (2, 1) } else { GROWTH };
            self.rate = scale(self.rate, growth);
        }
        // More than is let through need not be tried to be found too much.
        if let Some(ceiling) = self.ceiling
            && self.rate >= ceiling
        {
            self.rate = ceiling.max(LEAST_RATE);
            self.starting = false;
        }
        tracing::trace!(
            rate = self.rate,
            starting = self.starting,
            acknowledged,
            lasted_ms = lasted.as_millis(),
            through_a_queue = through_a_queue.and_then(Queued::rate),
            round_trip_ms = self.round_trip.as_millis(),
            floor_ms = self.floor.as_millis(),
            lost,
            queued,
            losing,
            held_back,
            used,
            "a round trip of the congestion controller"
        );
        self.held_back_before = held_back;
        self.round = Round::starting_at(now);
    }

    /// The round trip of the packet sent last of those acknowledged, if any
    /// was, or the shortest once the queue it met has drained.
    fn newest(&self) -> Option<Duration> {
        self.newest.map(|(_, round_trip)| round_trip)
    }
}

impl Came {
    /// Takes note of `bytes` acknowledged at `now`, and returns how many
    /// were since `sent`, these included.
    fn since(&mut self, sent: Instant, bytes: u64, now: Instant) -> u64 {
        while self.batches.get(1).is_some_and(|(at, _)| *at <= sent) {
            self.batches.pop_front();
        }
        let before = self.batches.front().filter(|(at, _)| *at <= sent);
        let before = before.map_or(0, |(_, came)| *came);
        self.bytes = self.bytes.saturating_add(bytes);
        self.batches.push_back((now, self.bytes));
        self.bytes.saturating_sub(before)
    }
}

impl Waited {
    /// Whether a queue that left at `rate` is what the packet waited in:
    /// then as much came through ahead of it as leaves in that time.
    fn in_a_queue_that_left_at(self, rate: Option<u64>) -> bool {
        let explains = |rate| {
            self.came.saturating_mul(EXPLAINED.1)
                >= carried_in(self.time, rate).saturating_mul(EXPLAINED.0)
        };
        self.time > LONGEST_STILL || rate.is_none_or(explains)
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
            queued: None,
            waited: Waited {
                time: Duration::ZERO,
                came: 0,
            },
        }
    }

    /// Takes note of `bytes` acknowledged, of packets that met a queue,
    /// `busy` after the acknowledgements before them.
    fn queued(&mut self, bytes: u64, busy: Duration) {
        let queued = self.queued.get_or_insert_default();
        queued.bytes = queued.bytes.saturating_add(bytes);
        queued.busy = queued.busy.saturating_add(busy);
    }
}

impl Queued {
    /// What a rate of `held` comes down to by what came through the queue, if
    /// enough did to tell: no further than by half for each [`TO_HALVE`].
    fn lowers(self, held: u64) -> Option<u64> {
        let halvings = self.busy.as_millis() / TO_HALVE.as_millis();
        let halvings = u32::try_from(halvings).unwrap_or(u32::MAX);
        let lowest = held.checked_shr(halvings).unwrap_or(0);
        self.rate().map(|carried| carried.max(lowest))
    }

    /// Bytes a second that came through the queue, if enough did to tell.
    fn rate(self) -> Option<u64> {
        (self.bytes >= LEAST_QUEUED && !self.busy.is_zero())
            .then(|| per_second(self.bytes, self.busy))
    }
}

/// The window that lets `rate` through a path whose shortest round trip is
/// `round_trip`, for packets of `mtu` bytes.
fn window(rate: u64, round_trip: Duration, mtu: u64) -> u64 {
    carried_in(round_trip, rate)
        .saturating_mul(HEADROOM)
        .max(mtu.saturating_mul(LEAST_WINDOW_PACKETS))
}

/// The bytes that `rate` carries in `time`.
fn carried_in(time: Duration, rate: u64) -> u64 {
    let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
    rate.saturating_mul(micros) / 1_000_000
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
    /// The runs of packets lost in a row, which only the controller is
    /// told of: what sizes parity (ADR 0040).
    runs: Runs,
}

impl RealTimeController {
    /// A controller that has found its path to carry `bytes_per_second`.
    #[cfg(test)]
    pub(super) fn found(bytes_per_second: u64) -> Self {
        let mut estimate = Estimate::starting_at(Instant::now(), None);
        estimate.rate = bytes_per_second;
        estimate.starting = false;
        Self {
            estimate,
            mtu: 1_200,
            batch: 0,
            runs: Runs::default(),
        }
    }

    /// Bits a second the path is found to carry: the rate, once it has
    /// been too high for the path. Until then it is a guess that grows.
    pub(super) fn carried(&self) -> Option<u64> {
        let Estimate { rate, starting, .. } = self.estimate;
        (!starting).then(|| rate.saturating_mul(8))
    }

    /// The round trip of the packet sent last of those acknowledged: how
    /// long the path takes now, queue included, or without it once it has
    /// drained. None before the first acknowledgement.
    pub(super) fn newest_round_trip(&self) -> Option<Duration> {
        self.estimate.newest()
    }

    /// The bytes that may be unacknowledged without any of them waiting at
    /// this end, counted for as long as a peer may take to say that they
    /// came: what the window lets out, or what the rate carries in that time.
    pub(super) fn may_be_unacknowledged(&self) -> u64 {
        self.window()
            .max(self.carries_in(self.estimate.unacknowledged_for()))
    }

    /// The bytes the path is believed to carry in `time`.
    pub(super) fn carries_in(&self, time: Duration) -> u64 {
        carried_in(time, self.estimate.rate)
    }

    /// What it was told of the packets lost and acknowledged so far.
    pub(super) fn told(&self) -> Told {
        self.runs.told()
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
        self.runs.acknowledged(sent, bytes);
    }

    fn on_end_acks(
        &mut self,
        now: Instant,
        in_flight: u64,
        _app_limited: bool,
        largest_packet_num_acked: Option<u64>,
    ) {
        // What was in flight before these acknowledgements came: if the
        // window had no room for another packet, it held the sender back.
        let before = in_flight.saturating_add(std::mem::take(&mut self.batch));
        if before.saturating_add(self.mtu) > self.window() {
            self.estimate.held_back();
        }
        self.runs.batch_ended(largest_packet_num_acked);
        self.estimate.batch_ended(now);
        self.estimate.still_in_flight(in_flight);
        self.estimate.end_round_if_due(now);
    }

    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        is_persistent_congestion: bool,
        lost_bytes: u64,
    ) {
        self.runs.lost(sent, lost_bytes);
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
#[derive(Debug, Default)]
pub(super) struct RealTimeControllers {
    /// Bytes a second that no path of theirs carries more than, if there is
    /// such a limit.
    pub(super) ceiling: Option<u64>,
}

impl ControllerFactory for RealTimeControllers {
    fn build(self: Arc<Self>, now: Instant, current_mtu: u16) -> Box<dyn Controller> {
        Box::new(RealTimeController {
            estimate: Estimate::starting_at(now, self.ceiling),
            mtu: u64::from(current_mtu),
            batch: 0,
            runs: Runs::default(),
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
                estimate: Estimate::starting_at(now, None),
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
            self.estimate.batch_ended(self.now);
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
    fn the_rate_grows_to_a_ceiling_and_no_further_and_is_what_the_path_carries() {
        let mut path = Path::new(50 * MS);
        path.estimate.ceiling = Some(3 * INITIAL_RATE);
        for _ in 0..100 {
            path.round(1_000_000, 50 * MS, true);
        }

        assert_eq!(path.rate(), 3 * INITIAL_RATE);
        assert!(!path.estimate.starting);
    }

    #[test]
    fn a_ceiling_leaves_room_on_a_short_path_for_what_waits_to_be_acknowledged() {
        let mut path = Path::new(MS);
        path.estimate.rate = 2_500_000;
        assert_eq!(path.estimate.window(MTU), 5_000);

        path.estimate.ceiling = Some(2_500_000);

        assert_eq!(path.estimate.window(MTU), 125_000);
        path.estimate.floor = FAR;
        assert_eq!(path.estimate.window(MTU), 1_350_000);
    }

    #[test]
    fn a_window_on_a_short_path_holds_what_its_round_trip_takes_now_but_no_queue() {
        let mut path = Path::new(5 * MS);
        path.estimate.rate = 2_500_000;
        assert_eq!(path.estimate.window(MTU), 25_000);

        // What two machines and a radio add to the shortest round trip.
        path.estimate.round_trip = 15 * MS;
        assert_eq!(path.estimate.window(MTU), 37_500);
        path.estimate.round_trip = 200 * MS;
        assert_eq!(path.estimate.window(MTU), 75_000);
    }

    #[test]
    fn a_path_that_was_slow_for_a_moment_halves_the_rate_at_the_most() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // 48 ms of a queue at 100 kB a second, a fifth of the rate.
        for _ in 0..2 {
            path.now += 24 * MS;
            path.acknowledge(2 * MTU, FAR + 40 * MS);
        }
        path.now += FAR + 40 * MS;
        path.acknowledge(0, FAR + 40 * MS);
        path.estimate.end_round_if_due(path.now);

        assert_eq!(path.rate(), 2 * INITIAL_RATE);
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
        let controller = Arc::new(RealTimeControllers::default()).build(Instant::now(), 1_200);
        let path = Path::new(FAR);
        let mut found = Path::new(FAR);
        found.round(10_000, FAR + 40 * MS, true);
        let carried = |estimate: &Estimate| {
            RealTimeController {
                estimate: estimate.clone(),
                mtu: MTU,
                batch: 0,
                runs: Runs::default(),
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
    fn the_controller_counts_the_runs_of_packets_lost_in_a_row() {
        let sent = Instant::now();
        // Five packets, found lost three and two at a time: the two by the
        // acknowledgements right after those that found the three, or later.
        let told = |acknowledgements_between: u64| {
            let mut controller = Arc::new(RealTimeControllers::default()).build(sent, 1_200);
            controller.on_end_acks(sent + FAR, 0, false, Some(6));
            controller.on_congestion_event(sent + FAR, sent, false, 3_600);
            for number in 0..acknowledgements_between {
                controller.on_end_acks(sent + FAR, 0, false, Some(8 + number));
            }
            controller.on_congestion_event(sent + FAR, sent, false, 2_400);

            let controller = controller.into_any().downcast::<RealTimeController>();
            controller.unwrap().told()
        };
        let runs = |lost: &[u64]| {
            let mut runs = Runs::default();
            for (number, &bytes) in (0..).zip(lost) {
                runs.batch_ended(Some(2 * number));
                runs.batch_ended(Some(2 * number + 1));
                runs.lost(sent, bytes);
            }
            runs.told()
        };

        assert_eq!(told(1), runs(&[6_000]));
        assert_eq!(told(2), runs(&[3_600, 2_400]));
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

        // More came through than the rate, each time: it was not too far
        // above.
        path.round(1_000_000, queued, true);
        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
        path.round(1_000_000, queued, true);
        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100 * 85 / 100);
    }

    #[test]
    fn a_start_that_overshot_a_path_that_loses_falls_to_what_came_through() {
        let mut path = Path::new(FAR);
        path.round(60_000, FAR, true);
        assert_eq!(path.rate(), 2 * INITIAL_RATE);

        // One packet in eight lost, of those that left while the window
        // was full, and no queue to say what the path carries.
        path.estimate.lost(6_000);
        path.round(40_000, FAR, true);

        // 15% less would have been 212 kB a second.
        assert_eq!(path.rate(), 40_000 * 1_000 / 270);
    }

    #[test]
    fn a_window_filled_before_anything_came_back_says_nothing_of_the_path() {
        let mut path = Path::new(FAR);

        // A keyframe filled the window, and all that came back in that
        // round trip were the packets that set the connection up, late.
        path.round(300, FAR + 40 * MS, true);

        // Taken for what the path carries, they made the least rate of it.
        assert_eq!(path.rate(), INITIAL_RATE * 85 / 100);
    }

    #[test]
    fn a_start_that_filled_a_queue_falls_to_what_came_through_it_not_to_what_a_round_trip_held() {
        let mut path = Path::new(FAR);
        path.round(60_000, FAR, true);
        path.round(120_000, FAR, true);
        assert_eq!(path.rate(), 4 * INITIAL_RATE);

        // The last packets of a burst leave a queue at 250 kB a second, and
        // nothing follows them for the rest of the round trip.
        for _ in 0..25 {
            path.now += Duration::from_micros(9_600);
            path.acknowledge(2 * MTU, FAR + 100 * MS);
        }
        path.estimate.held_back();
        path.now += 200 * MS;
        path.acknowledge(0, FAR + 100 * MS);
        path.estimate.end_round_if_due(path.now);

        // Over the whole round trip they were 136 kB a second.
        assert_eq!(path.rate(), 250_000);
    }

    #[test]
    fn a_late_round_trip_that_carried_little_neither_slows_a_stream_nor_ends_its_start() {
        let mut path = Path::new(FAR);

        path.round(10_000, FAR + 40 * MS, false);

        assert_eq!(path.rate(), INITIAL_RATE);
        assert!(path.estimate.starting);
    }

    /// The packets of 2 Mbit/s, one every 4.8 ms, that waited `waited` in
    /// a queue and are acknowledged as they leave it: what ends a round.
    fn through_a_queue(path: &mut Path, packets: u32, waited: Duration) {
        for _ in 0..packets / 2 {
            path.now += Duration::from_micros(9_600);
            path.acknowledge(2 * MTU, FAR + waited);
        }
        path.estimate.end_round_if_due(path.now);
    }

    /// A rate of 4 Mbit/s, found once the start was over.
    fn found_at_four_megabits(path: &mut Path) {
        path.estimate.rate = 4 * INITIAL_RATE;
        path.estimate.starting = false;
    }

    #[test]
    fn a_rate_far_above_the_path_comes_down_to_what_came_through_its_queue() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        through_a_queue(&mut path, 100, 100 * MS);

        // 250 kB a second, where 15% less would have been 425.
        assert_eq!(path.rate(), 250_000);
    }

    #[test]
    fn a_start_that_met_a_queue_with_room_in_the_window_falls_to_what_came_through_it() {
        let mut path = Path::new(FAR);
        path.estimate.rate = 4 * INITIAL_RATE;

        through_a_queue(&mut path, 100, 100 * MS);

        assert_eq!(path.rate(), 250_000);
        assert!(!path.estimate.starting);
    }

    #[test]
    fn a_path_that_stood_idle_between_two_queues_is_not_taken_for_a_slower_one() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // A queue, then half a second in which the sender held back and
        // the queue drained: the next packet met none. Then a queue again.
        for _ in 0..25 {
            path.now += Duration::from_micros(9_600);
            path.acknowledge(2 * MTU, FAR + 100 * MS);
        }
        path.now += 500 * MS;
        path.acknowledge(MTU, FAR);
        through_a_queue(&mut path, 50, 100 * MS);

        assert_eq!(path.rate(), 250_000);
    }

    #[test]
    fn a_path_was_busy_with_a_burst_only_from_when_the_burst_came_to_it() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // 200 ms in which nothing came back, and then the first packets of
        // a burst, acknowledged together: the last of them waited for the
        // others to leave at 250 kB a second.
        path.now += 200 * MS;
        for place in (0..20_u32).rev() {
            let waited = Duration::from_micros(4_800) * (19 - place);
            let sent = path.now.checked_sub(FAR + waited).unwrap();
            path.estimate
                .acknowledged(MTU, sent, path.now, FAR + 100 * MS);
        }
        path.estimate.batch_ended(path.now);
        through_a_queue(&mut path, 60, 100 * MS);

        assert_eq!(path.rate(), 250_000);
    }

    #[test]
    fn packets_acknowledged_alone_say_nothing_of_what_the_path_carries() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // What sets a connection up is a few bytes at a time, each of which
        // the peer answers when it is ready to.
        for _ in 0..3 {
            path.now += 150 * MS;
            path.acknowledge(200, FAR + 200 * MS);
        }
        through_a_queue(&mut path, 100, 100 * MS);

        assert_eq!(path.rate(), 250_000);
    }

    #[test]
    fn acknowledgements_held_up_for_longer_than_a_round_trip_say_nothing_of_the_path() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // A machine that paused for 400 ms, and handed over what came
        // meanwhile: a queue of its own making, not the path's.
        for _ in 0..4 {
            path.now += 400 * MS;
            path.acknowledge(10 * MTU, FAR + 400 * MS);
        }
        path.estimate.end_round_if_due(path.now);

        assert_eq!(path.rate(), 4 * INITIAL_RATE);
    }

    /// The rate, of 16 MB a second before, once a path of 5 ms stood still
    /// for `still`: two packets were sent every 8 ms meanwhile, and they are
    /// acknowledged every 2 ms after it.
    fn rate_after_standing_still(still: Duration) -> u64 {
        let mut path = Path::new(5 * MS);
        path.estimate.rate = 16_000_000;
        path.estimate.starting = false;
        let mut sent = path.now;
        path.now += still;
        for _ in 0..still.as_millis() / 8 {
            path.acknowledge(2 * MTU, path.now - sent);
            sent += 8 * MS;
            path.now += 2 * MS;
        }
        path.estimate.end_round_if_due(path.now);
        path.rate()
    }

    #[test]
    fn what_comes_after_a_path_stood_still_is_not_taken_for_a_queue() {
        // The first waited for 115 ms, and nothing came ahead of it. A queue
        // that leaves at 1.2 MB a second would have held 138 kB.
        assert_eq!(rate_after_standing_still(120 * MS), 16_000_000);
    }

    #[test]
    fn a_packet_that_waited_for_long_was_in_a_queue_whatever_came_ahead_of_it() {
        // 74 ms of it, for two halvings.
        assert_eq!(rate_after_standing_still(304 * MS), 4_000_000);
    }

    #[test]
    fn a_queue_of_a_few_packets_says_nothing_of_what_the_path_carries() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // Three packets of a keyframe that waited; the round lasts long
        // enough for the smoothed round trip to say that packets queue.
        through_a_queue(&mut path, 3, 100 * MS);
        path.now += FAR + 100 * MS;
        let sent = path.now.checked_sub(FAR).unwrap();
        path.estimate
            .acknowledged(MTU, sent, path.now, FAR + 100 * MS);
        path.estimate.batch_ended(path.now);
        path.estimate.end_round_if_due(path.now);

        assert_eq!(path.rate(), 4 * INITIAL_RATE);
    }

    #[test]
    fn packets_that_met_no_queue_say_nothing_of_what_the_path_carries() {
        let mut path = Path::new(FAR);
        found_at_four_megabits(&mut path);

        // The smoothed round trip still says that packets queue, but these
        // came straight through: the sender was what set their pace.
        for _ in 0..100 {
            path.now += Duration::from_micros(4_800);
            let sent = path.now.checked_sub(FAR).unwrap();
            path.estimate
                .acknowledged(MTU, sent, path.now, FAR + 100 * MS);
            path.estimate.batch_ended(path.now);
        }
        path.estimate.end_round_if_due(path.now);

        assert_eq!(path.rate(), 4 * INITIAL_RATE * 85 / 100);
    }

    #[test]
    fn the_newest_round_trip_is_that_of_the_last_packet_sent_of_those_acknowledged() {
        let mut path = Path::new(FAR);
        assert_eq!(path.estimate.newest(), Some(FAR));
        let start = path.now;

        // A packet that waited in a queue, and one sent after the queue
        // drained, which the smoothed round trip does not see yet.
        path.now += 600 * MS;
        path.acknowledge(MTU, 600 * MS);
        assert_eq!(path.estimate.newest(), Some(600 * MS));
        path.now += FAR;
        path.acknowledge(MTU, FAR);
        assert_eq!(path.estimate.newest(), Some(FAR));

        // One sent before it that comes later tells nothing newer.
        let sent = start + 100 * MS;
        path.estimate.acknowledged(MTU, sent, path.now, 600 * MS);
        assert_eq!(path.estimate.newest(), Some(FAR));
    }

    /// The newest round trip after a packet waited 330 ms in a queue, with
    /// as much in flight as the rate carries in `in_flight`.
    fn newest_after_a_queue(starting: bool, in_flight: Duration) -> Option<Duration> {
        let mut path = Path::new(FAR);
        path.estimate.starting = starting;
        path.now += 600 * MS;
        path.acknowledge(MTU, 600 * MS);
        let bytes = carried_in(in_flight, path.rate());
        path.estimate.still_in_flight(bytes);
        path.estimate.newest()
    }

    #[test]
    fn the_round_trip_of_a_queue_is_forgotten_once_less_is_in_flight_than_the_path_holds() {
        assert_eq!(newest_after_a_queue(false, 136 * MS), Some(600 * MS));
        assert_eq!(newest_after_a_queue(false, 134 * MS), Some(FAR));
    }

    #[test]
    fn a_rate_that_is_still_a_guess_says_little_of_what_the_path_holds() {
        assert_eq!(newest_after_a_queue(true, 26 * MS), Some(600 * MS));
        assert_eq!(newest_after_a_queue(true, 24 * MS), Some(FAR));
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

        for _ in 0..100 {
            path.estimate.lost(12_000);
            path.round(1_000, FAR, true);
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

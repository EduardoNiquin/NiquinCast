//! The unreliable messages of one connection: cut into datagrams, with the
//! parity its losses call for, and what is known of how it carries them.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::code::{self, Encoder, Shape};
use super::config::MAX_ACK_DELAY;
use super::congestion::RealTimeController;
use super::fragment::HEADER_LEN;
use super::line::Line;
use super::loss::{Counts, LossEstimate, Losses};
use super::outgoing::Outgoing;
use super::patience::while_acknowledging;
use super::queueing::{PathState, Queueing};
use super::repair::Kept;
use crate::TransportError;

/// How often the state of the path is written to the log, while somebody
/// asks whether the connection is congested.
const PATH_LOG_INTERVAL: Duration = Duration::from_secs(1);

/// How soon what waits for QUIC has to have left for the next message not to
/// be held back for it. A host looks again at a connection that was
/// congested after 5 ms, and takes some more to encode the frame it held:
/// one that is let go now reaches a sender that has nothing left to send
/// (ADR 0086).
const SOON: Duration = Duration::from_millis(8);

/// How often a close looks whether every datagram has left.
const DRAIN_INTERVAL: Duration = Duration::from_millis(2);

/// What sends the unreliable messages of a connection.
pub(super) struct Datagrams {
    line: Line,
    /// The datagrams of messages that have yet to leave.
    outgoing: Outgoing,
    /// What was sent, for the peer to ask for again.
    kept: Arc<Mutex<Kept>>,
    /// What QUIC says it has room for in its buffer of datagrams to send
    /// when that buffer is empty.
    empty_buffer: usize,
    /// The number of the next message.
    next_message: u32,
    encoder: Encoder,
    loss: LossEstimate,
    /// The share of the bytes of datagrams that is messages.
    carried: Carried,
    queueing: Queueing,
    /// What the path was last seen to lose.
    losses: Losses,
    /// When the state of the path was last written to the log.
    path_logged: Instant,
}

impl Datagrams {
    pub(super) fn new(line: Line, outgoing: Outgoing, kept: Arc<Mutex<Kept>>) -> Self {
        let empty_buffer = line.connection.datagram_send_buffer_space();
        Self {
            line,
            outgoing,
            kept,
            empty_buffer,
            next_message: 0,
            encoder: Encoder::default(),
            loss: LossEstimate::default(),
            carried: Carried::default(),
            queueing: Queueing::default(),
            losses: Losses {
                share: 0.0,
                run: 1.0,
            },
            path_logged: Instant::now(),
        }
    }

    /// Cuts `message` into datagrams, with the parity the loss of the path
    /// calls for, and queues them behind those of the messages before it.
    pub(super) async fn send(&mut self, message: &[u8]) -> Result<(), TransportError> {
        let line = &self.line;
        let Some(largest) = line.connection.max_datagram_size() else {
            // The connection has ended, or the peer broke the mapping.
            return Err(line.takes_no_datagrams());
        };
        let path = line.connection.stats().path;
        let counts = Counts {
            sent: path.sent_packets,
            lost: path.lost_packets,
            told: controller_of(&line.connection).map_or_default(|controller| controller.told()),
        };
        let losses = self.loss.observe(counts, Instant::now());
        self.losses = losses;
        let room = largest.saturating_sub(HEADER_LEN);
        let shape = Shape::cut(message.len(), room, |data| code::parity_for(data, losses)).ok_or(
            TransportError::MessageTooLarge {
                len: message.len(),
                limit: room.saturating_mul(usize::from(u16::MAX)),
            },
        )?;
        let number = self.next_message;
        let datagrams = self.encoder.fragments(number, message, shape);
        self.keep(number, &datagrams, shape);
        self.next_message = number.wrapping_add(1);
        // What was sent again since the last message took room too.
        let repaired = usize::try_from(self.outgoing.take_repaired()).unwrap_or(usize::MAX);
        self.carried
            .sent(message.len(), shape.wire_len().saturating_add(repaired));

        let Self { line, outgoing, .. } = self;
        match while_acknowledging(line, outgoing.send(number, datagrams)).await? {
            Ok(()) => Ok(()),
            Err(_) => Err(line.failure().unwrap_or(TransportError::Closed)),
        }
    }

    /// Keeps the `datagrams` of message `number`, cut in `shape`, for the peer
    /// to ask for again.
    fn keep(&self, number: u32, datagrams: &[Bytes], shape: Shape) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.keep(number, datagrams.to_vec(), shape.data);
    }

    /// Whether a message sent now would wait behind earlier ones.
    pub(super) fn is_congested(&mut self) -> bool {
        // The next send says how the connection ended.
        if self.line.connection.close_reason().is_some() {
            return false;
        }

        let now = Instant::now();
        let path = self.line.connection.stats().path;
        // What QUIC holds back for a moment as it paces its packets is not
        // counted: `in_flight` says when it is more than the path takes.
        let waiting = self.outgoing.waiting();
        let in_flight = |on_its_way| self.outgoing.in_flight(now, on_its_way);
        let Some(controller) = controller_of(&self.line.connection) else {
            return false;
        };
        let state = state_of(&controller, path.rtt, waiting, in_flight);
        let backed_up = self.queueing.is_backed_up(state, now);
        // What the path is like explains most of what a stream does on it,
        // and it is the sending side that knows.
        if now.saturating_duration_since(self.path_logged) >= PATH_LOG_INTERVAL {
            self.path_logged = now;
            tracing::debug!(
                round_trip_ms = path.rtt.as_millis(),
                newest_round_trip_ms = state.round_trip.as_millis(),
                congestion_window = path.cwnd,
                waiting,
                in_flight = state.in_flight,
                may_be_in_flight = state.may_be_in_flight,
                backed_up,
                lost_packets = path.lost_packets,
                sent_packets = path.sent_packets,
                congestion_events = path.congestion_events,
                carried_share = self.carried.share(),
                loss_share = self.losses.share,
                loss_run = self.losses.run,
                "the path"
            );
        }
        backed_up
    }

    /// What the congestion controller of the connection found the path to
    /// carry, less what the parity and the headers of datagrams take of it.
    pub(super) fn capacity(&self) -> Option<u64> {
        let controller = controller_of(&self.line.connection)?;
        messages_carried(&controller, &self.carried)
    }

    /// Waits until every datagram has left, or the connection has ended.
    pub(super) async fn drained(&self) {
        let Self { line, outgoing, .. } = self;
        let left = || {
            outgoing.waiting() == 0
                && line.connection.datagram_send_buffer_space() >= self.empty_buffer
        };
        while !left() && line.connection.close_reason().is_none() {
            tokio::time::sleep(DRAIN_INTERVAL).await;
        }
    }
}

/// How the bytes of the datagrams of the last messages divide between the
/// messages and what was added to them: parity and headers.
#[derive(Debug)]
struct Carried {
    /// Bytes of messages, the older ones counting less.
    messages: u64,
    /// Bytes of their datagrams, alike.
    datagrams: u64,
}

impl Default for Carried {
    /// Nothing added, until a message says otherwise.
    fn default() -> Self {
        Self {
            messages: 1,
            datagrams: 1,
        }
    }
}

impl Carried {
    /// Each message sent takes away this share of what the ones before it
    /// count: about the last hundred count, a second and a half of a
    /// stream of 60 a second.
    const FORGET: u64 = 64;

    /// Takes note of a message of `len` bytes sent in `wire_len` bytes of
    /// datagrams.
    fn sent(&mut self, len: usize, wire_len: usize) {
        let count = |bytes: usize| u64::try_from(bytes).unwrap_or(u64::MAX);
        let forget = |sum: u64| sum - sum / Self::FORGET;
        self.messages = forget(self.messages).saturating_add(count(len));
        self.datagrams = forget(self.datagrams).saturating_add(count(wire_len));
    }

    /// The share of `bits` that is messages.
    fn of(&self, bits: u64) -> u64 {
        let messages = u128::from(self.messages.min(self.datagrams));
        let share = u128::from(bits) * messages / u128::from(self.datagrams.max(1));
        u64::try_from(share).unwrap_or(u64::MAX)
    }

    /// The same share, for the log.
    fn share(&self) -> f64 {
        let count = |n: u64| f64::from(u32::try_from(n >> 10).unwrap_or(u32::MAX));
        if self.datagrams < 1 << 10 {
            return 1.0;
        }
        count(self.messages) / count(self.datagrams)
    }
}

/// The state of a path for [`Queueing`], as `controller` found it: with a
/// smoothed round trip of `smoothed`, `waiting` bytes that QUIC has yet to
/// take, and what `in_flight` says of the bytes that left within a time.
pub(super) fn state_of(
    controller: &RealTimeController,
    smoothed: Duration,
    waiting: u64,
    in_flight: impl FnOnce(Duration) -> u64,
) -> PathState {
    // The round trip of the last packet acknowledged, not the smoothed one: a
    // host that holds its frames back while packets queue sends little, and
    // the smoothed round trip, which only moves as packets are acknowledged,
    // would keep a queue that has drained for seconds (ADR 0037).
    let round_trip = controller.newest_round_trip().unwrap_or(smoothed);
    PathState {
        waiting,
        leaves_soon: controller.carries_in(SOON),
        // What left less than a round trip ago, and the time a peer may wait
        // before it acknowledges, may not have been acknowledged.
        in_flight: in_flight(round_trip + MAX_ACK_DELAY),
        may_be_in_flight: controller.may_be_unacknowledged(),
        round_trip,
    }
}

/// What a connection whose congestion controller is `controller` carries of
/// messages, when `carried` says how much of its bytes were messages.
fn messages_carried(controller: &RealTimeController, carried: &Carried) -> Option<u64> {
    controller.carried().map(|bits| carried.of(bits))
}

/// The round trip of the last packet acknowledged on `connection`. The time
/// that the peer let pass before it said so is part of it.
pub(super) fn newest_round_trip(connection: &quinn::Connection) -> Option<Duration> {
    controller_of(connection)?.newest_round_trip()
}

/// The congestion controller of `connection` as it is now. Every connection
/// of this transport is given one of these.
fn controller_of(connection: &quinn::Connection) -> Option<Box<RealTimeController>> {
    connection.congestion_state().into_any().downcast().ok()
}

#[cfg(test)]
mod tests {
    use quinn::congestion::ControllerFactory;

    use super::*;
    use crate::backend::quic::congestion::RealTimeControllers;

    #[test]
    fn what_a_connection_carries_of_messages_is_its_rate_less_what_was_added() {
        let mut carried = Carried::default();
        assert_eq!(carried.of(1_000_000), 1_000_000);

        // Messages of four datagrams and three of parity, long enough for
        // the start to be forgotten.
        for _ in 0..1_000 {
            carried.sent(4_000, 7_000);
        }

        let share = carried.of(7_000_000);
        assert!((3_990_000..=4_010_000).contains(&share), "{share}");
    }

    #[test]
    fn a_connection_says_it_carries_what_its_controller_found_less_what_was_added() {
        let mut carried = Carried::default();
        for _ in 0..1_000 {
            carried.sent(4_000, 8_000);
        }
        let found = RealTimeController::found(1_000_000);
        let starting = Arc::new(RealTimeControllers::default()).build(Instant::now(), 1_200);
        let starting = starting
            .into_any()
            .downcast::<RealTimeController>()
            .unwrap();

        let messages = messages_carried(&found, &carried).unwrap();

        assert!((3_990_000..=4_010_000).contains(&messages), "{messages}");
        assert_eq!(messages_carried(&starting, &carried), None);
    }
}

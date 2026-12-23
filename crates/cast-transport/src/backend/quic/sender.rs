//! The sending half of a QUIC connection.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::congestion::Controller;
use quinn::{SendStream, WriteError};

use super::code::{self, Encoder, Shape};
use super::config::{MAX_ACK_DELAY, MAX_MESSAGE_LEN};
use super::congestion::RealTimeController;
use super::fragment::HEADER_LEN;
use super::link::{CLOSE_ABORTED, Link, RELIABLE_STREAM, Violation};
use super::loss::{Counts, LossEstimate, Losses};
use super::outgoing::Outgoing;
use super::queueing::{PathState, Queueing};
use super::repair::Kept;
use crate::{Delivery, MessageSender, TransportError};

const NOT_TAKING: Violation = "the peer stopped taking data";
const NOT_ACKNOWLEDGING: Violation = "the peer stopped acknowledging data";
const NO_DATAGRAMS: Violation = "the peer takes no datagrams";

/// How often the state of the path is written to the log, while somebody
/// asks whether the connection is congested.
const PATH_LOG_INTERVAL: Duration = Duration::from_secs(1);

/// How often a close looks whether every datagram has left.
const DRAIN_INTERVAL: Duration = Duration::from_millis(2);

pub(super) struct QuicSender {
    link: Arc<Link>,
    /// The stream of reliable messages, opened by the first of them.
    reliable: Option<SendStream>,
    /// The datagrams of unreliable messages that have yet to leave.
    outgoing: Outgoing,
    /// What was sent, for the peer to ask for again.
    kept: Arc<Mutex<Kept>>,
    /// What QUIC says it has room for in its buffer of datagrams to send
    /// when that buffer is empty.
    empty_buffer: usize,
    /// The number of the next unreliable message.
    next_message: u32,
    encoder: Encoder,
    loss: LossEstimate,
    /// The share of the bytes of datagrams that is messages.
    carried: Carried,
    queueing: Queueing,
    /// What the path was last seen to lose.
    losses: Losses,
    closed: bool,
    /// When the state of the path was last written to the log.
    path_logged: Instant,
}

impl QuicSender {
    pub(super) fn new(link: Arc<Link>, outgoing: Outgoing, kept: Arc<Mutex<Kept>>) -> Self {
        let empty_buffer = link.connection.datagram_send_buffer_space();
        Self {
            link,
            reliable: None,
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
            closed: false,
            path_logged: Instant::now(),
        }
    }

    fn send_reliable(&mut self, message: Vec<u8>) -> Result<(), TransportError> {
        let too_large = || TransportError::MessageTooLarge {
            len: message.len(),
            limit: MAX_MESSAGE_LEN,
        };
        let length = u32::try_from(message.len()).map_err(|_| too_large())?;
        let mut chunks = [
            Bytes::copy_from_slice(&length.to_le_bytes()),
            Bytes::from(message),
        ];

        let Self { link, reliable, .. } = self;
        link.endpoint.runtime.block_on(async {
            let mut stream = match reliable.take() {
                Some(stream) => stream,
                None => open_reliable(link).await?,
            };
            let written = write_all(link, &mut stream, &mut chunks).await;
            *reliable = Some(stream);
            written?.map_err(|error| write_error(link, error))
        })
    }

    /// Cuts `message` into datagrams, with the parity the loss of the path
    /// calls for, and queues them behind those of the messages before it.
    fn send_datagrams(&mut self, message: &[u8]) -> Result<(), TransportError> {
        let link = &self.link;
        let Some(largest) = link.connection.max_datagram_size() else {
            // The connection has ended, or the peer broke the mapping.
            return Err(match link.failure() {
                Some(failure) => failure,
                None if link.connection.close_reason().is_some() => TransportError::Closed,
                None => link.give_up(NO_DATAGRAMS),
            });
        };
        let path = link.connection.stats().path;
        let counts = Counts {
            sent: path.sent_packets,
            lost: path.lost_packets,
            lost_bytes: path.lost_bytes,
            runs: runs_lost(link.connection.congestion_state()).unwrap_or(0),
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
        let datagrams = self.encoder.fragments(self.next_message, message, shape);
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.keep(
            self.next_message,
            datagrams.clone(),
            shape.data,
            Instant::now(),
        );
        drop(kept);
        self.next_message = self.next_message.wrapping_add(1);
        // What was sent again since the last message took room too.
        let repaired = usize::try_from(self.outgoing.take_repaired()).unwrap_or(usize::MAX);
        self.carried
            .sent(message.len(), shape.wire_len().saturating_add(repaired));

        let Self { link, outgoing, .. } = self;
        link.endpoint.runtime.block_on(async {
            match while_acknowledging(link, outgoing.send(datagrams)).await? {
                Ok(()) => Ok(()),
                Err(_) => Err(link.failure().unwrap_or(TransportError::Closed)),
            }
        })
    }
}

impl MessageSender for QuicSender {
    fn send(&mut self, delivery: Delivery, message: Vec<u8>) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if message.len() > MAX_MESSAGE_LEN {
            return Err(TransportError::MessageTooLarge {
                len: message.len(),
                limit: MAX_MESSAGE_LEN,
            });
        }
        match delivery {
            Delivery::Reliable => self.send_reliable(message),
            Delivery::Unreliable => self.send_datagrams(&message),
        }
    }

    fn is_congested(&mut self) -> bool {
        // The next send says how the connection ended.
        if self.link.connection.close_reason().is_some() {
            return false;
        }

        let now = Instant::now();
        let path = self.link.connection.stats().path;
        // The round trip of the last packet acknowledged, not the smoothed
        // one: a host that holds its frames back while packets queue sends
        // little, and the smoothed round trip, which only moves as packets
        // are acknowledged, would keep a queue that has drained for seconds
        // (ADR 0037).
        let round_trip =
            newest_round_trip(self.link.connection.congestion_state()).unwrap_or(path.rtt);
        // What QUIC holds back for a moment as it paces its packets is not
        // counted: the window holds back what is more than it allows in
        // flight, which `in_flight` says.
        let waiting = self.outgoing.waiting();
        // What left less than a round trip ago, and the time a peer may
        // wait before it acknowledges, may not have been acknowledged.
        let in_flight = self.outgoing.in_flight(now, round_trip + MAX_ACK_DELAY);
        let state = PathState {
            waiting,
            in_flight,
            congestion_window: path.cwnd,
            round_trip,
        };
        let backed_up = self.queueing.is_backed_up(state, now);
        // What the path is like explains most of what a stream does on it,
        // and it is the sending side that knows.
        if now.saturating_duration_since(self.path_logged) >= PATH_LOG_INTERVAL {
            self.path_logged = now;
            tracing::debug!(
                round_trip_ms = path.rtt.as_millis(),
                newest_round_trip_ms = round_trip.as_millis(),
                congestion_window = path.cwnd,
                waiting,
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
    fn capacity(&self) -> Option<u64> {
        messages_carried(self.link.connection.congestion_state(), &self.carried)
    }

    fn close(&mut self) -> Result<(), TransportError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }

        let empty_buffer = self.empty_buffer;
        let Self {
            link,
            reliable,
            outgoing,
            ..
        } = self;
        link.endpoint.runtime.block_on(async {
            // The end of the reliable stream is how the peer learns that this
            // is an orderly close: the frame that closes the connection
            // travels once and may be lost. The stream is opened for that
            // alone if nothing reliable was ever sent.
            let ending = match reliable.take() {
                Some(stream) => Ok(stream),
                None => open_reliable(link).await,
            };

            // Closing a QUIC connection discards what is still in transit.
            // Every datagram leaves first, and the end of the reliable
            // stream after them: once the peer has acknowledged it, what
            // left before it has had its chance to arrive.
            let delivery = async {
                let left = || {
                    outgoing.waiting() == 0
                        && link.connection.datagram_send_buffer_space() >= empty_buffer
                };
                while !left() && link.connection.close_reason().is_none() {
                    tokio::time::sleep(DRAIN_INTERVAL).await;
                }
                if let Ok(mut stream) = ending {
                    let _ = stream.finish();
                    let _ = stream.stopped().await;
                }
            };
            let _ = while_acknowledging(link, delivery).await;
        });

        // A connection that was lost stays lost: closing it now would only
        // hide how it ended.
        if let Some(failure) = link.failure() {
            return Err(failure);
        }
        link.close_in_order();
        Ok(())
    }
}

impl Drop for QuicSender {
    /// A sender dropped without being closed tells the peer right away that
    /// the connection is lost, even while the receiving half lives on.
    fn drop(&mut self) {
        if !self.closed {
            self.link.connection.close(CLOSE_ABORTED, b"dropped");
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

/// What a connection whose congestion controller is `controller` carries of
/// messages, when `carried` says how much of its bytes were messages.
fn messages_carried(controller: Box<dyn Controller>, carried: &Carried) -> Option<u64> {
    // Every connection of this transport is given this controller.
    let controller = controller
        .into_any()
        .downcast::<RealTimeController>()
        .ok()?;
    controller.carried().map(|bits| carried.of(bits))
}

/// The round trip of the last packet acknowledged, by `controller`.
fn newest_round_trip(controller: Box<dyn Controller>) -> Option<Duration> {
    let controller = controller
        .into_any()
        .downcast::<RealTimeController>()
        .ok()?;
    controller.newest_round_trip()
}

/// The runs of packets `controller` saw lost in a row, as [`Counts`] holds
/// them.
fn runs_lost(controller: Box<dyn Controller>) -> Option<u128> {
    let controller = controller
        .into_any()
        .downcast::<RealTimeController>()
        .ok()?;
    Some(controller.runs_lost())
}

/// Waits for one step of a send that needs the peer to take data: a stream
/// to open, or room for some bytes.
///
/// A step that takes longer than the peer may stall ends the connection.
async fn taken<T>(link: &Link, step: impl Future<Output = T>) -> Result<T, TransportError> {
    let waited = tokio::time::timeout(link.stall_timeout, step).await;
    waited.map_err(|_| link.give_up(NOT_TAKING))
}

/// Waits for `step`, which ends once the peer has acknowledged enough of
/// what it was sent.
///
/// The time it takes has no limit: a slow link needs as long as it needs.
/// What has one is the time the peer may go without acknowledging anything,
/// after which the connection ends. A peer that vanishes ends the wait
/// sooner, through the idle timeout.
async fn while_acknowledging<T>(
    link: &Link,
    step: impl Future<Output = T>,
) -> Result<T, TransportError> {
    tokio::pin!(step);
    let mut seen = link.acknowledgements();
    loop {
        if let Ok(done) = tokio::time::timeout(link.stall_timeout, &mut step).await {
            return Ok(done);
        }
        let acknowledgements = link.acknowledgements();
        if acknowledgements == seen {
            return Err(link.give_up(NOT_ACKNOWLEDGING));
        }
        seen = acknowledgements;
    }
}

/// Opens the stream that carries every reliable message.
async fn open_reliable(link: &Link) -> Result<SendStream, TransportError> {
    let opened = taken(link, link.connection.open_uni()).await?;
    let mut stream = opened.map_err(|end| link.error(&end))?;
    let announced = taken(link, stream.write_all(&[RELIABLE_STREAM])).await?;
    announced.map_err(|error| write_error(link, error))?;
    Ok(stream)
}

/// Writes all of `chunks` on `stream`, at the pace the peer takes them.
///
/// Returns what the stream said, or the error of a peer that was given up
/// on: every part that is taken gives the peer its time again.
async fn write_all(
    link: &Link,
    stream: &mut SendStream,
    mut chunks: &mut [Bytes],
) -> Result<Result<(), WriteError>, TransportError> {
    while !chunks.is_empty() {
        match taken(link, stream.write_chunks(chunks)).await? {
            Ok(written) => chunks = &mut chunks[written.chunks..],
            Err(error) => return Ok(Err(error)),
        }
    }
    Ok(Ok(()))
}

fn write_error(link: &Link, error: WriteError) -> TransportError {
    match error {
        WriteError::ConnectionLost(end) => link.error(&end),
        other => TransportError::Lost(other.to_string()),
    }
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
        let starting = Arc::new(RealTimeControllers).build(Instant::now(), 1_200);

        let messages = messages_carried(Box::new(found), &carried).unwrap();

        assert!((3_990_000..=4_010_000).contains(&messages), "{messages}");
        assert_eq!(messages_carried(starting, &carried), None);
    }
}

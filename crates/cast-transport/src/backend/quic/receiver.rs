//! The receiving half of a QUIC connection.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use quinn::{ReadError, ReadExactError, RecvStream};
use tokio::sync::mpsc;

use super::assembly::{Assembly, OVERSIZED};
use super::code;
use super::config::MAX_ACK_DELAY;
use super::link::{Fate, Link, RELIABLE_STREAM, Violation};
use crate::{MessageReceiver, ReceiveLimits, Received, TransportError};

/// What the delay of a path may vary by, beyond its round trip.
const JITTER: Duration = Duration::from_millis(50);

const TRUNCATED: Violation = "the peer cut a reliable message short";
const ABANDONED: Violation = "the peer abandoned its reliable stream";
const DUPLICATED: Violation = "the peer opened a second reliable stream";
const UNKNOWN_KIND: Violation = "the peer opened a stream of an unknown kind";

/// What the background task reports to the receiver.
pub(super) enum Event {
    /// A message, and when the last of it was read off the connection.
    Message(Vec<u8>, Instant),
    /// The connection ended in an orderly way.
    Ended,
    /// The connection ended any other way, for the reason given.
    Lost(String),
}

pub(super) struct QuicReceiver {
    /// Keeps the connection open while this half is alive.
    link: Arc<Link>,
    events: mpsc::Receiver<Event>,
    /// How the connection ended, once it has: in order, or lost for the
    /// reason given. Every later call reports the same.
    end: Option<Result<(), String>>,
}

impl QuicReceiver {
    pub(super) fn new(link: Arc<Link>, events: mpsc::Receiver<Event>) -> Self {
        Self {
            link,
            events,
            end: None,
        }
    }
}

impl MessageReceiver for QuicReceiver {
    fn recv(&mut self, timeout: Duration) -> Result<Received, TransportError> {
        let event = match &self.end {
            Some(Ok(())) => return Ok(Received::Ended),
            Some(Err(reason)) => return Err(TransportError::Lost(reason.clone())),
            None if timeout.is_zero() => match self.events.try_recv() {
                Ok(event) => Some(event),
                // Answered from what is already here. A wait of no length
                // through the runtime would still cost a tick of its clock
                // and a trip to its thread, for every frame of a host.
                Err(mpsc::error::TryRecvError::Empty) => return Ok(Received::TimedOut),
                Err(mpsc::error::TryRecvError::Disconnected) => None,
            },
            None => {
                let Self { link, events, .. } = self;
                // The timer has to be created inside the runtime that drives
                // it. A message that is already waiting wins over a timeout
                // that has run out: the queue is looked at first.
                let waited = async { tokio::time::timeout(timeout, events.recv()).await };
                match link.endpoint.runtime.block_on(waited) {
                    Ok(event) => event,
                    Err(_) => return Ok(Received::TimedOut),
                }
            }
        };

        let end = match event {
            Some(Event::Message(message, arrived)) => {
                return Ok(Received::Message(message, arrived));
            }
            Some(Event::Ended) => Ok(()),
            Some(Event::Lost(reason)) => Err(reason),
            None => Err("the connection is no longer being read".to_owned()),
        };
        self.end = Some(end.clone());
        match end {
            Ok(()) => Ok(Received::Ended),
            Err(reason) => Err(TransportError::Lost(reason)),
        }
    }
}

/// Reads everything the peer sends and reports it through `events`, until the
/// connection ends.
///
/// All streams and datagrams are read by this one task, in the order their
/// data arrives. Unreliable messages are put together from their datagrams
/// and handed on as each completes: those that reach this machine in order
/// are delivered in order, and one overtakes another only while that other
/// is incomplete.
///
/// A violation by the peer is also left in `fate`, for the sending half.
pub(super) async fn run(
    connection: quinn::Connection,
    events: mpsc::Sender<Event>,
    limits: ReceiveLimits,
    fate: Arc<Fate>,
) {
    let reliable = Arc::new(ReliableStream::default());
    let mut reads = FuturesUnordered::new();
    let mut assembly = Assembly::new(limits);
    // Now, rather than when the first message that lost datagrams waits.
    if limits.unreliable > 0 {
        code::warm_up();
    }

    let end = loop {
        let deadline = assembly.next_deadline();
        tokio::select! {
            // Finishing what is in flight comes before admitting more.
            biased;
            Some(()) = reads.next(), if !reads.is_empty() => {}
            accepted = connection.accept_uni() => match accepted {
                Ok(stream) => {
                    let reader = Reader {
                        connection: connection.clone(),
                        events: events.clone(),
                        reliable: Arc::clone(&reliable),
                        fate: Arc::clone(&fate),
                        limits,
                    };
                    reads.push(reader.read(stream));
                }
                Err(error) => break error,
            },
            // After the streams: a peer's first reliable message and its
            // first datagram may come in one packet, and the greeting
            // that opens a connection is a reliable message.
            datagram = connection.read_datagram() => match datagram {
                Ok(datagram) => take(&connection, &mut assembly, &datagram, &events, &fate).await,
                Err(error) => break error,
            },
            () = sleep_until(deadline), if deadline.is_some() => {
                assembly.give_up_stale(Instant::now());
            }
        }
    };

    // What arrived before the connection ended can still be read.
    while let Some(Ok(datagram)) = connection.read_datagram().now_or_never() {
        take(&connection, &mut assembly, &datagram, &events, &fate).await;
    }
    while reads.next().await.is_some() {}

    // The frame that closes a connection travels once and may be lost. A
    // peer that finished its reliable stream was closing in an orderly way,
    // however the connection ended afterwards.
    let finished_in_order = reliable.finished.load(Ordering::Relaxed) && !fate.is_a_violation();
    let event = match fate.of(&end) {
        Ok(()) => Event::Ended,
        Err(_) if finished_in_order => Event::Ended,
        Err(reason) => Event::Lost(reason),
    };
    // Nobody is listening if the receiver is already gone.
    let _ = events.send(event).await;
}

/// Puts `datagram` towards its message, and hands the message on through
/// `events` if it is complete.
///
/// A message whose datagrams stop arriving is given up after
/// [`patience`].
async fn take(
    connection: &quinn::Connection,
    assembly: &mut Assembly,
    datagram: &Bytes,
    events: &mpsc::Sender<Event>,
    fate: &Fate,
) {
    let patience = patience(connection.rtt());
    let now = Instant::now();
    match assembly.take(datagram, now, patience) {
        Ok(None) => {}
        // Waiting for a place in the queue bounds how many messages are
        // held when the receiver falls behind. Meanwhile QUIC holds what
        // else arrives, and drops the oldest of it beyond its buffer.
        // Nobody is listening if the receiver is already gone.
        Ok(Some(message)) => {
            let _ = events.send(Event::Message(message, now)).await;
        }
        Err(violation) => {
            fate.disconnect(connection, violation);
        }
    }
}

/// How long a message is waited for after the last of its datagrams that
/// arrived, on a path whose round trip is `round_trip`.
///
/// The datagrams of a message leave one after another, as the congestion
/// window lets them. The longest a sender stops between two of them is
/// when every datagram in flight was lost: it learns of it after a probe
/// timeout, a round trip and the time a peer may wait before it
/// acknowledges, and the probe may be lost too. Three of those, and as
/// much again as a path's delay varies, cover it. A message that completes
/// later than that is still taken; one given up is only freed.
fn patience(round_trip: Duration) -> Duration {
    3 * (round_trip + MAX_ACK_DELAY) + JITTER
}

/// Sleeps until `deadline`, or for ever if there is none.
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
        None => std::future::pending().await,
    }
}

/// What is known about the peer's stream of reliable messages.
#[derive(Default)]
struct ReliableStream {
    /// The peer opened it. It may do so once.
    opened: AtomicBool,
    /// The peer ended it, which it does when it closes the connection.
    finished: AtomicBool,
}

/// Reads one incoming stream.
struct Reader {
    connection: quinn::Connection,
    events: mpsc::Sender<Event>,
    reliable: Arc<ReliableStream>,
    fate: Arc<Fate>,
    limits: ReceiveLimits,
}

impl Reader {
    /// Reads `stream` to its end. A violation closes the connection.
    async fn read(self, mut stream: RecvStream) {
        let mut kind = [0];
        if stream.read_exact(&mut kind).await.is_err() {
            // Given up, or cut by the end of the connection, before saying
            // what it carried.
            return;
        }

        let outcome = match kind[0] {
            // A side that accepts none of a class does not wait for one to
            // end, or keep a place for it.
            RELIABLE_STREAM if self.limits.reliable == 0 => Err(OVERSIZED),
            RELIABLE_STREAM if self.reliable.opened.swap(true, Ordering::Relaxed) => {
                Err(DUPLICATED)
            }
            RELIABLE_STREAM => self.read_reliable(&mut stream).await,
            _ => Err(UNKNOWN_KIND),
        };
        if let Err(violation) = outcome {
            self.fate.disconnect(&self.connection, violation);
        }
    }

    async fn read_reliable(&self, stream: &mut RecvStream) -> Result<(), Violation> {
        loop {
            let mut length = [0; 4];
            match stream.read_exact(&mut length).await {
                Ok(()) => {}
                // The sender finished the stream between two messages.
                Err(ReadExactError::FinishedEarly(0)) => {
                    self.reliable.finished.store(true, Ordering::Relaxed);
                    return Ok(());
                }
                Err(error) => return reliable_failure(&error),
            }
            let length = usize::try_from(u32::from_le_bytes(length)).map_err(|_| OVERSIZED)?;
            if length > self.limits.reliable {
                return Err(OVERSIZED);
            }

            let mut message = Vec::with_capacity(length.saturating_add(self.limits.tailroom));
            message.resize(length, 0);
            if let Err(error) = stream.read_exact(&mut message).await {
                return reliable_failure(&error);
            }
            let event = Event::Message(message, Instant::now());
            if self.events.send(event).await.is_err() {
                return Ok(());
            }
        }
    }
}

/// A reliable stream may be cut short only by the end of the connection.
fn reliable_failure(error: &ReadExactError) -> Result<(), Violation> {
    match error {
        ReadExactError::ReadError(ReadError::ConnectionLost(_)) => Ok(()),
        ReadExactError::FinishedEarly(_) => Err(TRUNCATED),
        ReadExactError::ReadError(_) => Err(ABANDONED),
    }
}

//! The receiving half of a QUIC connection.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use quinn::{ReadError, ReadExactError, RecvStream};
use tokio::sync::mpsc;

use super::assembly::{Assembly, MALFORMED, MOST_REQUESTS, OVERSIZED, Timing};
use super::code;
use super::config::{MAX_ACK_DELAY, NUMBER_LEN};
use super::fragment::{BEAT, PROMPT, REQUEST, Request};
use super::inbox::{End, Inbox};
use super::line::{Line, RELIABLE_STREAM, Violation};
use super::link::Endpoint;
use super::outgoing::Outgoing;
use super::queue::Event;
use super::repair::Kept;
use crate::{MessageReceiver, ReceiveLimits, Received, TransportError};

/// What a path is given to deliver what it reordered, beyond an eighth of
/// its round trip.
const REORDER: Duration = Duration::from_millis(10);

const TRUNCATED: Violation = "the peer cut a reliable message short";
const ABANDONED: Violation = "the peer abandoned its reliable stream";
const DUPLICATED: Violation = "the peer opened a second reliable stream";
const UNKNOWN_KIND: Violation = "the peer opened a stream of an unknown kind";

pub(super) struct QuicReceiver {
    /// Keeps the connection open while this half is alive.
    _open: Arc<dyn Send + Sync>,
    events: mpsc::Receiver<Event>,
    /// How the connection ended, once it has: in order, or lost for the
    /// reason given. Every later call reports the same.
    end: Option<Result<(), String>>,
    /// Whose runtime times the waits. Declared last, because it is what the
    /// connection runs on.
    endpoint: Arc<Endpoint>,
}

impl QuicReceiver {
    /// The receiving half of the connection that `open` keeps open and whose
    /// `events` these are.
    pub(super) fn new(
        open: Arc<dyn Send + Sync>,
        endpoint: Arc<Endpoint>,
        events: mpsc::Receiver<Event>,
    ) -> Self {
        Self {
            _open: open,
            events,
            end: None,
            endpoint,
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
                let Self {
                    endpoint, events, ..
                } = self;
                // The timer has to be created inside the runtime that drives
                // it. A message that is already waiting wins over a timeout
                // that has run out: the queue is looked at first.
                let waited = async { tokio::time::timeout(timeout, events.recv()).await };
                match endpoint.runtime.block_on(waited) {
                    Ok(event) => event,
                    Err(_) => return Ok(Received::TimedOut),
                }
            }
        };

        let end = match event {
            Some(Event::Message(message)) => {
                return Ok(Received::Message(message.bytes, message.arrived));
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

/// Reads everything the peer sends by `line` and leaves it in `inbox`, until
/// the connection ends, and then how it did.
///
/// All streams and datagrams are read by this one task, in the order their
/// data arrives. Unreliable messages are put together from their datagrams
/// and handed on as each completes: those that reach this machine in order
/// are delivered in order, and one overtakes another only while that other
/// is incomplete.
///
/// A violation by the peer is also left in the fate of `line`, for the
/// sending half.
pub(super) async fn run(line: Line, inbox: Inbox, limits: ReceiveLimits, repairs: Repairs) {
    let connection = &line.connection;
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
                        line: line.clone(),
                        inbox: inbox.clone(),
                        reliable: Arc::clone(&reliable),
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
                Ok(datagram) => {
                    take(&line, &mut assembly, &repairs, &datagram, &inbox).await;
                }
                Err(error) => break error,
            },
            () = sleep_until(deadline), if deadline.is_some() => {
                let timing = timing(connection.rtt());
                for request in assembly.tick(Instant::now(), timing) {
                    // A request that finds no room is lost, as one on the
                    // path would be, and made again.
                    let _ = connection.send_datagram(Bytes::from(request.datagram()));
                }
            }
        }
    };

    // What arrived before the connection ended can still be read.
    while let Some(Ok(datagram)) = connection.read_datagram().now_or_never() {
        take(&line, &mut assembly, &repairs, &datagram, &inbox).await;
    }
    while reads.next().await.is_some() {}

    // The frame that closes a connection travels once and may be lost. A
    // peer that finished its reliable stream was closing in an orderly way,
    // however the connection ended afterwards.
    let finished_in_order =
        reliable.finished.load(Ordering::Relaxed) && !line.fate.is_a_violation();
    let end = match line.fate.of(&end) {
        Ok(()) => End::InOrder,
        Err(_) if finished_in_order => End::InOrder,
        Err(reason) if line.fate.is_for_good(&end) => End::Broken(reason),
        Err(reason) => End::Lost(reason),
    };
    inbox.end(end).await;
}

/// What a side keeps of what it sent, and where it sends again what its
/// peer asks for.
pub(super) struct Repairs {
    pub(super) kept: Arc<Mutex<Kept>>,
    pub(super) outgoing: Outgoing,
}

/// Takes a datagram: puts a fragment towards its message, and leaves the
/// message in `inbox` if it is complete; leaves a prompt message there,
/// which is complete, and a beat; or answers a request for fragments.
async fn take(
    line: &Line,
    assembly: &mut Assembly,
    repairs: &Repairs,
    datagram: &Bytes,
    inbox: &Inbox,
) {
    let limits = assembly.limits();
    let timing = timing(line.connection.rtt());
    let now = Instant::now();
    let taken = match datagram.first() {
        Some(&REQUEST) => answer(repairs, datagram, now, timing).map(|()| None),
        Some(&PROMPT) => prompt(&datagram[1..], limits).map(Some),
        Some(&BEAT) => inbox.beat(&datagram[1..]).map(|()| None),
        _ => assembly.take(datagram, now, timing),
    };
    match taken {
        Ok(None) => {}
        // Waiting for a place in the queue bounds how much is held when the receiver falls behind. Meanwhile QUIC holds what
        // else arrives, and drops the oldest of it beyond its buffer.
        Ok(Some(message)) => inbox.leave(message, now).await,
        Err(violation) => {
            line.fate.disconnect(&line.connection, violation);
        }
    }
}

/// The prompt message in `bytes`, if this side accepts one of its size.
fn prompt(bytes: &[u8], limits: ReceiveLimits) -> Result<Vec<u8>, Violation> {
    if limits.unreliable == 0 || bytes.len() > limits.unreliable {
        return Err(OVERSIZED);
    }
    let mut message = Vec::with_capacity(bytes.len().saturating_add(limits.tailroom));
    message.extend_from_slice(bytes);
    Ok(message)
}

/// Sends again what the request in `datagram` asks for, if it is kept.
fn answer(
    repairs: &Repairs,
    datagram: &[u8],
    now: Instant,
    timing: Timing,
) -> Result<(), Violation> {
    let request = Request::read(datagram).ok_or(MALFORMED)?;
    // As long as its receiver may still ask, and once more.
    let keep = (u32::from(MOST_REQUESTS) + 2) * timing.retry;
    let mut kept = repairs.kept.lock().unwrap_or_else(PoisonError::into_inner);
    let datagrams = kept.answer(&request, now, keep)?;
    drop(kept);
    let found = datagrams.len();
    // What leaves, and not what was found: an answer is dropped when too
    // many wait, and a datagram QUIC refuses is said so where it is given.
    let queued = if datagrams.is_empty() || !repairs.outgoing.repair(datagrams) {
        0
    } else {
        found
    };
    tracing::debug!(
        number = request.message,
        asked = request.places.len(),
        found,
        queued,
        "fragments were asked for again"
    );
    Ok(())
}

/// When a receiver on a path whose round trip is `round_trip` asks for
/// what a message lacks.
///
/// What a message lacks is known to have been sent once a later message
/// arrives: the path is then given an eighth of a round trip and 10 ms to
/// deliver what it reordered, as QUIC gives an eighth to declare a packet
/// lost. A message nothing more of which comes, and one asked for already,
/// waits a round trip, the time a peer may wait before it acknowledges,
/// and as much again for reordering: the repair has had its time.
fn timing(round_trip: Duration) -> Timing {
    let reorder = round_trip / 8 + REORDER;
    Timing {
        reorder,
        retry: round_trip + MAX_ACK_DELAY + reorder,
    }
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
    line: Line,
    inbox: Inbox,
    reliable: Arc<ReliableStream>,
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
            self.line.fate.disconnect(&self.line.connection, violation);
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

            let mut number = [0; NUMBER_LEN];
            if self.inbox.numbers_messages()
                && let Err(error) = stream.read_exact(&mut number).await
            {
                return reliable_failure(&error);
            }
            let mut message = Vec::with_capacity(length.saturating_add(self.limits.tailroom));
            message.resize(length, 0);
            if let Err(error) = stream.read_exact(&mut message).await {
                return reliable_failure(&error);
            }
            let number = u64::from_le_bytes(number);
            self.inbox.leave_reliable(number, message).await?;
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

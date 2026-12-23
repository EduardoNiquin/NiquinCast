//! The unreliable messages a connection has yet to send: each one whole and
//! in the order it was handed over, given to QUIC a datagram at a time as
//! QUIC has room for it.
//!
//! QUIC holds datagrams that the congestion window keeps from leaving in a
//! buffer of its own, and when that buffer is full it drops the oldest to
//! make room for a new one: part of a message would be lost to make room
//! for the next. So it is given no more than its buffer holds, and the rest
//! of a message waits here, whole, with the messages after it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::SendDatagramError;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use super::config::SEND_QUEUE_CAPACITY;
use super::repair::Kept;

/// Answers to requests for fragments that may wait to leave. Beyond them a
/// receiver asks again.
const REPAIRS_WAITING: usize = 64;

/// The sending end of the queue of a connection, shared by its sending
/// half and the task that answers requests for fragments.
#[derive(Debug, Clone)]
pub(super) struct Outgoing {
    messages: mpsc::Sender<Message>,
    repairs: mpsc::Sender<Vec<Bytes>>,
    counters: Arc<Counters>,
}

/// The number of a message, and its datagrams.
type Message = (u32, Vec<Bytes>);

/// The most messages remembered as having left, enough for a round trip
/// of a stream of a few hundred messages a second.
const REMEMBERED: usize = 1_024;

/// What the task that hands datagrams to QUIC tells the sending half.
#[derive(Debug)]
struct Counters {
    /// Bytes of datagrams handed over and not yet given to QUIC.
    waiting: AtomicU64,
    /// Bytes of datagrams sent again since the sending half last asked.
    repaired: AtomicU64,
    /// When the last datagram of each message was given to QUIC, and the
    /// bytes of its datagrams, the oldest first.
    given: Mutex<VecDeque<(Instant, u64)>>,
}

/// The connection ended, and with it the task that sent its datagrams.
#[derive(Debug)]
pub(super) struct Ended;

impl Outgoing {
    /// Starts the task that sends the datagrams of `connection` on
    /// `runtime`, telling `kept` as each one leaves, and returns the queue
    /// that feeds it.
    pub(super) fn start(
        connection: quinn::Connection,
        kept: Arc<Mutex<Kept>>,
        runtime: &Runtime,
    ) -> Self {
        let (messages, queue) = mpsc::channel(SEND_QUEUE_CAPACITY);
        let (repairs, repairs_queue) = mpsc::channel(REPAIRS_WAITING);
        let counters = Arc::new(Counters {
            waiting: AtomicU64::new(0),
            repaired: AtomicU64::new(0),
            given: Mutex::default(),
        });
        runtime.spawn(feed(
            connection,
            queue,
            repairs_queue,
            kept,
            Arc::clone(&counters),
        ));
        Self {
            messages,
            repairs,
            counters,
        }
    }

    /// Queues datagrams sent again, ahead of the messages that wait. Drops
    /// them if as many as [`REPAIRS_WAITING`] answers wait already: their
    /// receiver asks again. Returns whether they were queued.
    pub(super) fn repair(&self, datagrams: Vec<Bytes>) -> bool {
        let bytes = datagrams.iter().map(len).sum();
        let queued = self.repairs.try_send(datagrams).is_ok();
        if queued {
            self.counters.waiting.fetch_add(bytes, Ordering::Relaxed);
            self.counters.repaired.fetch_add(bytes, Ordering::Relaxed);
        }
        queued
    }

    /// Bytes of datagrams sent again since the last call.
    pub(super) fn take_repaired(&self) -> u64 {
        self.counters.repaired.swap(0, Ordering::Relaxed)
    }

    /// Queues the datagrams of message `number`, behind those of the
    /// messages before it. Waits while [`SEND_QUEUE_CAPACITY`] messages wait already.
    ///
    /// # Errors
    ///
    /// Returns [`Ended`] when the connection has ended.
    pub(super) async fn send(&self, number: u32, datagrams: Vec<Bytes>) -> Result<(), Ended> {
        let bytes = datagrams.iter().map(len).sum();
        let place = self.messages.reserve().await.map_err(|_| Ended)?;
        self.counters.waiting.fetch_add(bytes, Ordering::Relaxed);
        place.send((number, datagrams));
        Ok(())
    }

    /// Bytes of datagrams handed over that QUIC has not been given yet.
    pub(super) fn waiting(&self) -> u64 {
        self.counters.waiting.load(Ordering::Relaxed)
    }

    /// Bytes of the messages whose last datagram QUIC was given less than
    /// `on_its_way` before `now`: what may not have been acknowledged yet.
    pub(super) fn in_flight(&self, now: Instant, on_its_way: Duration) -> u64 {
        let mut given = self.counters.lock();
        while given
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= on_its_way)
        {
            given.pop_front();
        }
        given.iter().map(|(_, bytes)| bytes).sum()
    }
}

/// Gives QUIC the datagrams of each message in `queue`, in order, each one
/// once QUIC has room for it, until the connection ends.
async fn feed(
    connection: quinn::Connection,
    mut queue: mpsc::Receiver<Message>,
    mut repairs: mpsc::Receiver<Vec<Bytes>>,
    kept: Arc<Mutex<Kept>>,
    counters: Arc<Counters>,
) {
    loop {
        let (number, datagrams) = tokio::select! {
            biased;
            Some(datagrams) = repairs.recv() => (None, datagrams),
            message = queue.recv() => match message {
                Some((number, datagrams)) => (Some(number), datagrams),
                None => return,
            },
        };
        let bytes: u64 = datagrams.iter().map(len).sum();
        for datagram in datagrams {
            // What is sent again goes ahead of the rest of a message.
            while number.is_some()
                && let Ok(again) = repairs.try_recv()
            {
                let again_bytes = again.iter().map(len).sum();
                if !give(&connection, again, &counters).await {
                    return stop(&mut queue, &counters);
                }
                counters.left(again_bytes);
            }
            if !give(&connection, vec![datagram], &counters).await {
                return stop(&mut queue, &counters);
            }
            if let Some(number) = number {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.left(number, Instant::now());
            }
        }
        counters.left(bytes);
    }
}

/// Gives QUIC `datagrams`, each once it has room for it. Returns false
/// once the connection has ended.
async fn give(connection: &quinn::Connection, datagrams: Vec<Bytes>, counters: &Counters) -> bool {
    for datagram in datagrams {
        let bytes = len(&datagram);
        let given = connection.send_datagram_wait(datagram).await;
        counters.waiting.fetch_sub(bytes, Ordering::Relaxed);
        match given {
            Ok(()) => {}
            // Every message is cut for the least that QUIC requires of a
            // path, and QUIC looks for no larger packets (ADR 0037): this
            // is not expected. The datagram is lost, as one the path
            // dropped would be, and so is every answer that repeats it.
            Err(SendDatagramError::TooLarge) => {
                tracing::warn!(
                    bytes,
                    "a datagram was larger than the path carries, and was lost"
                );
            }
            // The connection has ended: nothing more leaves.
            Err(_) => return false,
        }
    }
    true
}

/// Stops taking messages, once the connection has ended.
fn stop(queue: &mut mpsc::Receiver<Message>, counters: &Counters) {
    queue.close();
    counters.waiting.store(0, Ordering::Relaxed);
}

impl Counters {
    /// Takes note that `bytes` of datagrams left now.
    fn left(&self, bytes: u64) {
        let mut given = self.lock();
        if given.len() >= REMEMBERED {
            given.pop_front();
        }
        given.push_back((Instant::now(), bytes));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(Instant, u64)>> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The length of `datagram`, as the counters count it.
fn len(datagram: &Bytes) -> u64 {
    u64::try_from(datagram.len()).unwrap_or(u64::MAX)
}

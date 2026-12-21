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

/// The sending end of the queue of a connection.
#[derive(Debug)]
pub(super) struct Outgoing {
    messages: mpsc::Sender<Vec<Bytes>>,
    counters: Arc<Counters>,
}

/// The most messages remembered as having left, enough for a round trip
/// of a stream of a few hundred messages a second.
const REMEMBERED: usize = 1_024;

/// What the task that hands datagrams to QUIC tells the sending half.
#[derive(Debug)]
struct Counters {
    /// Bytes of datagrams handed over and not yet given to QUIC.
    waiting: AtomicU64,
    /// When the last datagram of each message was given to QUIC, and the
    /// bytes of its datagrams, the oldest first.
    given: Mutex<VecDeque<(Instant, u64)>>,
}

/// The connection ended, and with it the task that sent its datagrams.
#[derive(Debug)]
pub(super) struct Ended;

impl Outgoing {
    /// Starts the task that sends the datagrams of `connection` on
    /// `runtime`, and returns the queue that feeds it.
    pub(super) fn start(connection: quinn::Connection, runtime: &Runtime) -> Self {
        let (messages, queue) = mpsc::channel(SEND_QUEUE_CAPACITY);
        let counters = Arc::new(Counters {
            waiting: AtomicU64::new(0),
            given: Mutex::default(),
        });
        runtime.spawn(feed(connection, queue, Arc::clone(&counters)));
        Self { messages, counters }
    }

    /// Queues the datagrams of one message, behind those of the messages
    /// before it. Waits while [`SEND_QUEUE_CAPACITY`] messages wait already.
    ///
    /// # Errors
    ///
    /// Returns [`Ended`] when the connection has ended.
    pub(super) async fn send(&self, datagrams: Vec<Bytes>) -> Result<(), Ended> {
        let bytes = datagrams.iter().map(len).sum();
        let place = self.messages.reserve().await.map_err(|_| Ended)?;
        self.counters.waiting.fetch_add(bytes, Ordering::Relaxed);
        place.send(datagrams);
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
    mut queue: mpsc::Receiver<Vec<Bytes>>,
    counters: Arc<Counters>,
) {
    while let Some(datagrams) = queue.recv().await {
        let message: u64 = datagrams.iter().map(len).sum();
        for datagram in datagrams {
            let bytes = len(&datagram);
            let given = connection.send_datagram_wait(datagram).await;
            counters.waiting.fetch_sub(bytes, Ordering::Relaxed);
            match given {
                Ok(()) => {}
                // The path carries smaller datagrams than when the message
                // was cut, which QUIC learns as it goes. This one is lost,
                // as one the path dropped would be.
                Err(SendDatagramError::TooLarge) => {
                    tracing::debug!(bytes, "a datagram grew too large for the path");
                }
                // The connection has ended: nothing more leaves.
                Err(_) => {
                    queue.close();
                    counters.waiting.store(0, Ordering::Relaxed);
                    return;
                }
            }
        }
        let mut given = counters.lock();
        if given.len() >= REMEMBERED {
            given.pop_front();
        }
        given.push_back((Instant::now(), message));
    }
}

impl Counters {
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<(Instant, u64)>> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The length of `datagram`, as the counters count it.
fn len(datagram: &Bytes) -> u64 {
    u64::try_from(datagram.len()).unwrap_or(u64::MAX)
}

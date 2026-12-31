//! The unreliable messages a connection has yet to send: each one whole and
//! in the order it was handed over, given to QUIC a datagram at a time as
//! QUIC has room for it.
//!
//! QUIC holds datagrams that the congestion window keeps from leaving in a
//! buffer of its own, and when that buffer is full it drops the oldest to
//! make room for a new one: part of a message would be lost to make room
//! for the next. So it is given no more than its buffer holds, and the rest
//! of a message waits here, whole, with the messages after it.
//!
//! Prompt messages wait in a queue of their own, and go ahead of the rest.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::SendDatagramError;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use super::config::{PROMPT_QUEUE_CAPACITY, SEND_QUEUE_CAPACITY};
use super::repair::Kept;

/// Answers to requests for fragments that may wait to leave. Beyond them a
/// receiver asks again.
const REPAIRS_WAITING: usize = 64;

/// The sending end of the queue of a connection, shared by its sending
/// half, those that send prompt messages and the task that answers requests
/// for fragments.
#[derive(Debug, Clone)]
pub(super) struct Outgoing {
    messages: mpsc::Sender<Message>,
    repairs: mpsc::Sender<Vec<Bytes>>,
    prompts: mpsc::Sender<Bytes>,
    counters: Arc<Counters>,
}

/// The receiving ends of the same queues.
struct Queues {
    messages: mpsc::Receiver<Message>,
    repairs: mpsc::Receiver<Vec<Bytes>>,
    prompts: mpsc::Receiver<Bytes>,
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
    given: Mutex<Given>,
}

/// When the last datagram of each message was given to QUIC, and the bytes
/// of its datagrams, the oldest first.
#[derive(Debug, Default)]
pub(super) struct Given(VecDeque<(Instant, u64)>);

impl Given {
    /// Takes note that `bytes` of datagrams left at `now`.
    pub(super) fn left(&mut self, bytes: u64, now: Instant) {
        if self.0.len() >= REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((now, bytes));
    }

    /// Bytes of the messages that left less than `on_its_way` before `now`,
    /// and forgets the others.
    pub(super) fn in_flight(&mut self, now: Instant, on_its_way: Duration) -> u64 {
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= on_its_way)
        {
            self.0.pop_front();
        }
        self.0.iter().map(|(_, bytes)| bytes).sum()
    }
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
        runtime: &Handle,
    ) -> Self {
        let (messages, messages_queue) = mpsc::channel(SEND_QUEUE_CAPACITY);
        let (repairs, repairs_queue) = mpsc::channel(REPAIRS_WAITING);
        let (prompts, prompts_queue) = mpsc::channel(PROMPT_QUEUE_CAPACITY);
        let counters = Arc::new(Counters {
            waiting: AtomicU64::new(0),
            repaired: AtomicU64::new(0),
            given: Mutex::default(),
        });
        let queues = Queues {
            messages: messages_queue,
            repairs: repairs_queue,
            prompts: prompts_queue,
        };
        runtime.spawn(feed(connection, queues, kept, Arc::clone(&counters)));
        Self {
            messages,
            repairs,
            prompts,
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

    /// Queues the datagram of a prompt message ahead of all else. Drops it
    /// if [`PROMPT_QUEUE_CAPACITY`] wait already. Nothing counts it: neither
    /// as waiting nor as in flight.
    ///
    /// # Errors
    ///
    /// Returns [`Ended`] when the connection has ended.
    pub(super) fn prompt(&self, datagram: Bytes) -> Result<(), Ended> {
        match self.prompts.try_send(datagram) {
            Ok(()) | Err(TrySendError::Full(_)) => Ok(()),
            Err(TrySendError::Closed(_)) => Err(Ended),
        }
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
        self.counters.lock().in_flight(now, on_its_way)
    }
}

/// Gives QUIC the datagrams of each message in `queues`, in order, each one
/// once QUIC has room for it, until the connection ends.
async fn feed(
    connection: quinn::Connection,
    mut queues: Queues,
    kept: Arc<Mutex<Kept>>,
    counters: Arc<Counters>,
) {
    loop {
        let (number, datagrams) = tokio::select! {
            biased;
            Some(prompt) = queues.prompts.recv() => {
                if !hand_over(&connection, prompt).await {
                    return stop(&mut queues, &counters);
                }
                continue;
            }
            Some(datagrams) = queues.repairs.recv() => (None, datagrams),
            message = queues.messages.recv() => match message {
                Some((number, datagrams)) => (Some(number), datagrams),
                None => return,
            },
        };
        let bytes: u64 = datagrams.iter().map(len).sum();
        for datagram in datagrams {
            while let Ok(prompt) = queues.prompts.try_recv() {
                if !hand_over(&connection, prompt).await {
                    return stop(&mut queues, &counters);
                }
            }
            // What is sent again goes ahead of the rest of a message.
            while number.is_some()
                && let Ok(again) = queues.repairs.try_recv()
            {
                let again_bytes = again.iter().map(len).sum();
                if !give(&connection, again, &counters).await {
                    return stop(&mut queues, &counters);
                }
                counters.left(again_bytes);
            }
            if !give(&connection, vec![datagram], &counters).await {
                return stop(&mut queues, &counters);
            }
            if let Some(number) = number {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.left(number, Instant::now());
            }
        }
        counters.left(bytes);
    }
}

/// Gives QUIC `datagrams`, which were counted as waiting, each once it has
/// room for it. Returns false once the connection has ended.
async fn give(connection: &quinn::Connection, datagrams: Vec<Bytes>, counters: &Counters) -> bool {
    for datagram in datagrams {
        let bytes = len(&datagram);
        let given = hand_over(connection, datagram).await;
        counters.waiting.fetch_sub(bytes, Ordering::Relaxed);
        if !given {
            return false;
        }
    }
    true
}

/// Gives QUIC `datagram` once it has room for it. Returns false once the
/// connection has ended.
async fn hand_over(connection: &quinn::Connection, datagram: Bytes) -> bool {
    let bytes = len(&datagram);
    match connection.send_datagram_wait(datagram).await {
        Ok(()) => true,
        // Every message is cut for the least that QUIC requires of a path,
        // and QUIC looks for no larger packets (ADR 0037): this is not
        // expected. The datagram is lost, as one the path dropped would be,
        // and so is every answer that repeats it.
        Err(SendDatagramError::TooLarge) => {
            tracing::warn!(
                bytes,
                "a datagram was larger than the path carries, and was lost"
            );
            true
        }
        // The connection has ended: nothing more leaves.
        Err(_) => false,
    }
}

/// Stops taking messages, once the connection has ended.
fn stop(queues: &mut Queues, counters: &Counters) {
    queues.messages.close();
    queues.prompts.close();
    counters.waiting.store(0, Ordering::Relaxed);
}

impl Counters {
    /// Takes note that `bytes` of datagrams left now.
    fn left(&self, bytes: u64) {
        self.lock().left(bytes, Instant::now());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Given> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The length of `datagram`, as the counters count it.
fn len(datagram: &Bytes) -> u64 {
    u64::try_from(datagram.len()).unwrap_or(u64::MAX)
}

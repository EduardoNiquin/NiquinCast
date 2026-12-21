//! One way through the link: a queue, the link that takes datagrams from
//! it at its rate, and the far end that sends them on once their delay is
//! over.
//!
//! Each part is a thread of its own. The one that receives never waits for
//! the link, so that the relay sees, and counts, what the queue drops.

use std::cmp::Reverse;
use std::collections::binary_heap::PeekMut;
use std::collections::{BinaryHeap, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::conditions::{Conditions, Jitter};
use crate::relay::{Filter, Way};
use crate::report::Counters;

/// How often every thread of a lane checks whether it should stop.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// The largest datagram UDP carries. A smaller buffer would cut larger
/// datagrams short on some systems and make receiving them fail on others.
const MAX_DATAGRAM: usize = 65_535;

/// One way through the link, before it starts.
pub(crate) struct Lane {
    pub(crate) way: Way,
    /// With the losses of this way.
    pub(crate) conditions: Conditions,
    pub(crate) jitter: Option<Jitter>,
    /// What the link carries each second, which may change while it runs.
    pub(crate) rate: Arc<AtomicU32>,
    /// Where datagrams of this way arrive.
    pub(crate) entrance: UdpSocket,
    pub(crate) exit: Exit,
    pub(crate) client: Arc<Client>,
    pub(crate) filter: Arc<Filter>,
    pub(crate) counters: Arc<Counters>,
    pub(crate) stopped: Arc<AtomicBool>,
}

/// Where a lane sends what it carries.
pub(crate) enum Exit {
    /// To the host, to which the socket is connected.
    Host(UdpSocket),
    /// To the client the relay serves.
    Client(UdpSocket),
}

/// The client a relay serves: the last one it heard from.
#[derive(Debug, Default)]
pub(crate) struct Client(Mutex<Option<SocketAddr>>);

impl Lane {
    /// Starts the threads of the lane and adds them to `threads`. They run
    /// until the lane is stopped.
    pub(crate) fn start(self, threads: &mut Vec<JoinHandle<()>>) -> io::Result<()> {
        let Self {
            way,
            conditions,
            jitter,
            rate,
            entrance,
            exit,
            client,
            filter,
            counters,
            stopped,
        } = self;
        let queue = Arc::new(Queue::holding(conditions.queue_bytes));
        let (on_the_way, arriving) = mpsc::channel();
        let name = |part: &str| format!("link {} {part}", way.name());

        let receiving = {
            let (client, queue, counters, stopped) = (
                Arc::clone(&client),
                Arc::clone(&queue),
                Arc::clone(&counters),
                Arc::clone(&stopped),
            );
            move || {
                receive(
                    way, &entrance, &client, &*filter, &queue, &counters, &stopped,
                );
            }
        };
        threads.push(thread::Builder::new().name(name("in")).spawn(receiving)?);

        let carrying = {
            let (counters, stopped) = (Arc::clone(&counters), Arc::clone(&stopped));
            move || {
                carry(
                    &queue,
                    conditions,
                    &rate,
                    jitter,
                    &on_the_way,
                    &counters,
                    &stopped,
                );
            }
        };
        threads.push(thread::Builder::new().name(name("link")).spawn(carrying)?);

        // Sent on in the order they were taken, a datagram waits for those
        // before it, however much sooner it is due.
        let reorder = jitter.is_some_and(|jitter| jitter.reorders);
        let delivering = move || {
            if reorder {
                deliver_by_due(&arriving, &exit, &client, &counters, &stopped);
            } else {
                deliver(&arriving, &exit, &client, &counters, &stopped);
            }
        };
        threads.push(thread::Builder::new().name(name("out")).spawn(delivering)?);
        Ok(())
    }
}

impl Client {
    fn heard_from(&self, address: SocketAddr) {
        let mut current = self.lock();
        if *current != Some(address) {
            *current = Some(address);
            tracing::info!(%address, "a client is heard from");
        }
    }

    fn address(&self) -> Option<SocketAddr> {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, Option<SocketAddr>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Exit {
    fn send(&self, datagram: &[u8], client: &Client) -> io::Result<usize> {
        match self {
            Self::Host(socket) => socket.send(datagram),
            Self::Client(socket) => match client.address() {
                Some(address) => socket.send_to(datagram, address),
                None => Err(ErrorKind::NotConnected.into()),
            },
        }
    }
}

/// Datagrams that wait for the link, up to a number of bytes.
struct Queue {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
    capacity: usize,
}

#[derive(Default)]
struct Waiting {
    datagrams: VecDeque<Vec<u8>>,
    bytes: usize,
}

impl Queue {
    fn holding(capacity: usize) -> Self {
        Self {
            waiting: Mutex::default(),
            arrived: Condvar::new(),
            capacity,
        }
    }

    /// Adds `datagram` at the end, unless it does not fit behind those
    /// already waiting. Returns whether it did.
    fn push(&self, datagram: &[u8]) -> bool {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let fits = waiting.bytes.saturating_add(datagram.len()) <= self.capacity;
        if !fits && !waiting.datagrams.is_empty() {
            return false;
        }
        waiting.bytes = waiting.bytes.saturating_add(datagram.len());
        waiting.datagrams.push_back(datagram.to_vec());
        self.arrived.notify_one();
        true
    }

    /// Takes the first datagram, waiting at most `patience` for one.
    fn pop(&self, patience: Duration) -> Option<Vec<u8>> {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut waiting, _) = self
            .arrived
            .wait_timeout_while(waiting, patience, |waiting| waiting.datagrams.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        let datagram = waiting.datagrams.pop_front()?;
        waiting.bytes -= datagram.len();
        Some(datagram)
    }
}

/// A datagram the link has taken, and when it reaches the other end.
struct InTransit {
    due: Instant,
    datagram: Vec<u8>,
}

/// Queues every datagram that arrives at `entrance`, or drops it when the
/// queue is full.
fn receive(
    way: Way,
    entrance: &UdpSocket,
    client: &Client,
    filter: &Filter,
    queue: &Queue,
    counters: &Counters,
    stopped: &AtomicBool,
) {
    let mut buffer = vec![0; MAX_DATAGRAM];
    while !stopped.load(Ordering::Relaxed) {
        let (len, sender) = match entrance.recv_from(&mut buffer) {
            Ok(received) => received,
            // The time to look at `stopped` again.
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            // Most likely word that an earlier datagram found nobody at
            // its address. A connected socket says so on every system, and
            // on Windows any socket does. The socket goes on working.
            Err(error) => {
                tracing::debug!(way = way.name(), %error, "a receive failed");
                continue;
            }
        };
        let datagram = &buffer[..len];
        if way == Way::ToHost {
            client.heard_from(sender);
        }
        if filter(way, datagram) && !queue.push(datagram) {
            counters.overflowed();
        }
    }
}

/// Takes datagrams from `queue` one after another, each holding the link
/// for as long as its size takes at the link's rate when it is taken, and
/// hands those the link does not lose to the far end.
fn carry(
    queue: &Queue,
    conditions: Conditions,
    rate: &AtomicU32,
    jitter: Option<Jitter>,
    on_the_way: &mpsc::Sender<InTransit>,
    counters: &Counters,
    stopped: &AtomicBool,
) {
    let mut link_free_at = Instant::now();
    let mut taken = 0_u64;
    while !stopped.load(Ordering::Relaxed) {
        let Some(datagram) = queue.pop(POLL_INTERVAL) else {
            continue;
        };
        let airtime = airtime(datagram.len(), rate.load(Ordering::Relaxed));
        if conditions.loss.is_some_and(|loss| loss.loses(taken)) {
            counters.lost();
        } else {
            let delay =
                conditions.delay + jitter.map_or(Duration::ZERO, |jitter| jitter.extra(taken));
            let in_transit = InTransit {
                due: Instant::now() + delay,
                datagram,
            };
            if on_the_way.send(in_transit).is_err() {
                return;
            }
        }
        taken = taken.wrapping_add(1);

        link_free_at = link_free_at.max(Instant::now()) + airtime;
        if !sleep_until(link_free_at, stopped) {
            return;
        }
    }
}

/// Sends each datagram on once it is due.
fn deliver(
    arriving: &mpsc::Receiver<InTransit>,
    exit: &Exit,
    client: &Client,
    counters: &Counters,
    stopped: &AtomicBool,
) {
    loop {
        let in_transit = match arriving.recv_timeout(POLL_INTERVAL) {
            Ok(in_transit) => in_transit,
            Err(RecvTimeoutError::Timeout) if !stopped.load(Ordering::Relaxed) => continue,
            Err(_) => return,
        };
        if !sleep_until(in_transit.due, stopped) {
            return;
        }
        match exit.send(&in_transit.datagram, client) {
            Ok(_) => counters.forwarded(in_transit.datagram.len()),
            // Nobody at the other end yet, or any more: what a network
            // does then is lose the datagram, and so does the relay.
            Err(error) => tracing::debug!(%error, "a datagram could not be sent on"),
        }
    }
}

/// Like [`deliver`], on a link where a datagram may overtake another: sends
/// each once it is due, the earliest first, whatever the order they were
/// taken in. Those due at the same moment keep it.
fn deliver_by_due(
    arriving: &mpsc::Receiver<InTransit>,
    exit: &Exit,
    client: &Client,
    counters: &Counters,
    stopped: &AtomicBool,
) {
    // When each is due and in what order it came, earliest first.
    let mut waiting: BinaryHeap<Reverse<(Instant, u64, Vec<u8>)>> = BinaryHeap::new();
    let mut came = 0_u64;
    loop {
        let now = Instant::now();
        while let Some(first) = waiting.peek_mut()
            && first.0.0 <= now
        {
            let Reverse((_, _, datagram)) = PeekMut::pop(first);
            match exit.send(&datagram, client) {
                Ok(_) => counters.forwarded(datagram.len()),
                // Lost, as `deliver` loses it.
                Err(error) => tracing::debug!(%error, "a datagram could not be sent on"),
            }
        }
        let patience = waiting
            .peek()
            .map_or(POLL_INTERVAL, |Reverse((due, _, _))| {
                due.saturating_duration_since(now).min(POLL_INTERVAL)
            });
        match arriving.recv_timeout(patience) {
            Ok(InTransit { due, datagram }) => {
                waiting.push(Reverse((due, came, datagram)));
                came = came.wrapping_add(1);
            }
            Err(RecvTimeoutError::Timeout) if !stopped.load(Ordering::Relaxed) => {}
            Err(_) => return,
        }
    }
}

/// How long a datagram of `len` bytes holds a link that carries
/// `bytes_per_second`, which is never zero.
fn airtime(len: usize, bytes_per_second: u32) -> Duration {
    const NANOS_IN_ONE: u64 = 1_000_000_000;
    let len = u64::try_from(len).unwrap_or(u64::MAX);
    Duration::from_nanos(len.saturating_mul(NANOS_IN_ONE) / u64::from(bytes_per_second.max(1)))
}

/// Sleeps until `deadline`, a little at a time. Returns false if `stopped`
/// was set first.
fn sleep_until(deadline: Instant, stopped: &AtomicBool) -> bool {
    loop {
        if stopped.load(Ordering::Relaxed) {
            return false;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        thread::sleep(left.min(POLL_INTERVAL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_datagram_holds_the_link_for_as_long_as_its_size_takes() {
        assert_eq!(airtime(1_000, 250_000), Duration::from_millis(4));
        assert_eq!(airtime(0, 250_000), Duration::ZERO);
    }

    #[test]
    fn a_queue_drops_what_does_not_fit_behind_what_waits() {
        let queue = Queue::holding(2_000);

        assert!(queue.push(&[1; 1_500]));
        assert!(!queue.push(&[2; 600]));
        assert!(queue.push(&[3; 500]));
        assert!(!queue.push(&[4; 1]));

        assert_eq!(queue.pop(Duration::ZERO), Some(vec![1; 1_500]));
        assert!(queue.push(&[5; 1_500]));
        assert_eq!(queue.pop(Duration::ZERO), Some(vec![3; 500]));
        assert_eq!(queue.pop(Duration::ZERO), Some(vec![5; 1_500]));
        assert_eq!(queue.pop(Duration::ZERO), None);
    }

    #[test]
    fn a_datagram_larger_than_the_queue_enters_it_when_nothing_waits() {
        let queue = Queue::holding(100);

        assert!(queue.push(&[1; 1_000]));
        assert!(!queue.push(&[2; 1]));
        assert_eq!(queue.pop(Duration::ZERO), Some(vec![1; 1_000]));
    }
}

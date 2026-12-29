//! One way through the link: a queue, the link that takes datagrams from
//! it at its rate, and the far end that sends them on once their delay is
//! over.
//!
//! Each part is a thread of its own. The one that receives never waits for
//! the link, so that the relay sees, and counts, what the queue drops.
//!
//! The link keeps its own time. Its thread sleeps while a datagram holds
//! it, and wakes later than it asked to: on Windows a sleep of two
//! milliseconds lasts two and a half. The datagram that waited meanwhile
//! starts when the link was free, not when the thread came back, so a link
//! carries its rate however late its thread runs.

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

/// How often the threads of a lane that carry and deliver check whether they
/// should stop. The one that receives is woken for it.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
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
    /// The only one whose datagrams are taken from the host's side.
    pub(crate) host: SocketAddr,
    pub(crate) filter: Arc<Filter>,
    /// Whether this way is cut, which may change while it runs.
    pub(crate) cut: Arc<AtomicBool>,
    pub(crate) counters: Arc<Counters>,
    pub(crate) stopped: Arc<AtomicBool>,
}

/// Where a lane sends what it carries.
pub(crate) enum Exit {
    /// To the host, at its address.
    Host(UdpSocket, SocketAddr),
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
            host,
            filter,
            cut,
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
                let from = match way {
                    Way::ToHost => Source::Clients(&client),
                    Way::ToClient => Source::Host(host),
                };
                let carried = |datagram: &[u8]| {
                    !cut.load(Ordering::Relaxed) && filter(way, datagram)
                };
                receive(&entrance, &from, carried, &queue, &counters, &stopped);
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

/// Whose datagrams a lane takes.
enum Source<'a> {
    /// Those of any client, the last of which is noted.
    Clients(&'a Client),
    /// Those of the host at this address, and nobody else's.
    Host(SocketAddr),
}

impl Source<'_> {
    fn way(&self) -> Way {
        match self {
            Self::Clients(_) => Way::ToHost,
            Self::Host(_) => Way::ToClient,
        }
    }

    /// Whether a datagram of `sender` is taken.
    fn takes(&self, sender: SocketAddr) -> bool {
        match self {
            Self::Clients(client) => {
                client.heard_from(sender);
                true
            }
            // An IPv6 address may come back with a scope it was not given.
            Self::Host(host) => (sender.ip(), sender.port()) == (host.ip(), host.port()),
        }
    }
}

impl Exit {
    fn send(&self, datagram: &[u8], client: &Client) -> io::Result<usize> {
        match self {
            Self::Host(socket, host) => socket.send_to(datagram, *host),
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
    datagrams: VecDeque<Arrival>,
    bytes: usize,
}

/// A datagram in the queue, and when it came.
struct Arrival {
    at: Instant,
    datagram: Vec<u8>,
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
        waiting.datagrams.push_back(Arrival {
            at: Instant::now(),
            datagram: datagram.to_vec(),
        });
        self.arrived.notify_one();
        true
    }

    /// Takes the first datagram, waiting at most `patience` for one.
    fn pop(&self, patience: Duration) -> Option<Arrival> {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut waiting, _) = self
            .arrived
            .wait_timeout_while(waiting, patience, |waiting| waiting.datagrams.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        let arrival = waiting.datagrams.pop_front()?;
        waiting.bytes -= arrival.datagram.len();
        Some(arrival)
    }
}

/// When a link is free to take the next datagram.
struct Link {
    free_at: Instant,
}

impl Link {
    fn free_from(now: Instant) -> Self {
        Self { free_at: now }
    }

    /// Takes a datagram of `len` bytes that came at `arrived`, at a rate of
    /// `bytes_per_second`, and returns when the link started to carry it:
    /// when it came, or when the one before it was through.
    fn take(&mut self, arrived: Instant, len: usize, bytes_per_second: u32) -> Instant {
        let start = self.free_at.max(arrived);
        self.free_at = start + airtime(len, bytes_per_second);
        start
    }
}

/// A datagram the link has taken, and when it reaches the other end.
struct InTransit {
    due: Instant,
    datagram: Vec<u8>,
}

/// Queues every datagram that arrives at `entrance` and is `carried`, or
/// drops it when the queue is full.
fn receive(
    entrance: &UdpSocket,
    from: &Source<'_>,
    carried: impl Fn(&[u8]) -> bool,
    queue: &Queue,
    counters: &Counters,
    stopped: &AtomicBool,
) {
    let way = from.way();
    let mut buffer = vec![0; MAX_DATAGRAM];
    loop {
        let received = entrance.recv_from(&mut buffer);
        // What wakes this thread to stop is nobody's datagram.
        if stopped.load(Ordering::Relaxed) {
            return;
        }
        let (len, sender) = match received {
            Ok(received) => received,
            // Most likely word that an earlier datagram found nobody at
            // its address, which Windows gives to whoever receives next.
            // The socket goes on working.
            Err(error) => {
                tracing::debug!(way = way.name(), %error, "a receive failed");
                continue;
            }
        };
        let datagram = &buffer[..len];
        if !from.takes(sender) || !carried(datagram) {
            continue;
        }
        counters.taken();
        if !queue.push(datagram) {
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
    let mut link = Link::free_from(Instant::now());
    let mut taken = 0_u64;
    while !stopped.load(Ordering::Relaxed) {
        let Some(Arrival { at, datagram }) = queue.pop(POLL_INTERVAL) else {
            continue;
        };
        let started = link.take(at, datagram.len(), rate.load(Ordering::Relaxed));
        if conditions.loss.is_some_and(|loss| loss.loses(taken)) {
            counters.lost();
        } else {
            let delay =
                conditions.delay + jitter.map_or(Duration::ZERO, |jitter| jitter.extra(taken));
            let in_transit = InTransit {
                due: started + delay,
                datagram,
            };
            if on_the_way.send(in_transit).is_err() {
                return;
            }
        }
        taken = taken.wrapping_add(1);

        if !sleep_until(link.free_at, stopped) {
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
    use std::num::NonZeroU32;

    use super::*;

    /// A link of 250 KB a second, that delays and loses nothing.
    const QUARTER_MEGABYTE: Conditions = Conditions {
        bytes_per_second: NonZeroU32::new(250_000).unwrap(),
        delay: Duration::ZERO,
        queue_bytes: 0,
        loss: None,
    };

    #[test]
    fn a_datagram_holds_the_link_for_as_long_as_its_size_takes() {
        let rate = QUARTER_MEGABYTE.bytes_per_second.get();
        assert_eq!(airtime(1_000, rate), Duration::from_millis(4));
        assert_eq!(airtime(0, rate), Duration::ZERO);
    }

    #[test]
    fn a_queue_drops_what_does_not_fit_behind_what_waits() {
        let queue = Queue::holding(2_000);

        assert!(queue.push(&[1; 1_500]));
        assert!(!queue.push(&[2; 600]));
        assert!(queue.push(&[3; 500]));
        assert!(!queue.push(&[4; 1]));

        assert_eq!(popped(&queue), Some(vec![1; 1_500]));
        assert!(queue.push(&[5; 1_500]));
        assert_eq!(popped(&queue), Some(vec![3; 500]));
        assert_eq!(popped(&queue), Some(vec![5; 1_500]));
        assert_eq!(popped(&queue), None);
    }

    #[test]
    fn a_datagram_larger_than_the_queue_enters_it_when_nothing_waits() {
        let queue = Queue::holding(100);

        assert!(queue.push(&[1; 1_000]));
        assert!(!queue.push(&[2; 1]));
        assert_eq!(popped(&queue), Some(vec![1; 1_000]));
    }

    #[test]
    fn a_datagram_that_waited_starts_when_the_link_was_free_however_late_it_is_taken() {
        // Both came a second ago, and the thread of the link takes them only
        // now. A datagram of 1000 bytes holds this link for 4 ms.
        let start = a_second_ago();
        let mut link = Link::free_from(start);
        let ms = Duration::from_millis;

        assert_eq!(
            link.take(start, 1_000, QUARTER_MEGABYTE.bytes_per_second.get()),
            start
        );
        // The second came while the first held the link.
        assert_eq!(
            link.take(
                start + ms(1),
                1_000,
                QUARTER_MEGABYTE.bytes_per_second.get()
            ),
            start + ms(4)
        );
        assert_eq!(link.free_at, start + ms(8));
    }

    #[test]
    fn a_datagram_that_finds_the_link_free_starts_when_it_came() {
        let start = a_second_ago();
        let mut link = Link::free_from(start);
        let came = start + Duration::from_millis(20);

        assert_eq!(
            link.take(came, 1_000, QUARTER_MEGABYTE.bytes_per_second.get()),
            came
        );
        assert_eq!(link.free_at, came + Duration::from_millis(4));
    }

    fn a_second_ago() -> Instant {
        Instant::now().checked_sub(Duration::from_secs(1)).unwrap()
    }

    /// The datagram that `queue` gives first, if it has one.
    fn popped(queue: &Queue) -> Option<Vec<u8>> {
        queue.pop(Duration::ZERO).map(|arrival| arrival.datagram)
    }
}

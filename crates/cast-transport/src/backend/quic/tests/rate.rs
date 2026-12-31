//! How soon a stream that heeds congestion reaches the rate of its link,
//! and whether it keeps it.
//!
//! The stream, its link and both of its ends run on this machine, which
//! sometimes holds them all up at once: the Windows runner of CI was seen
//! to, for 40 to 430 ms several times a second, for seconds on end. Every
//! packet it holds up comes back late, and a round trip later by more than
//! [`QUEUE_LIMIT`] is what the controller takes for a queue. A run that the
//! machine held up for that long and that fails is measured again
//! (ADR 0024).

use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_identity::Identity;

use super::slow_link::{Conditions, Loss, QUEUE_BYTES, SlowLink, Totals};
use super::{LOCALHOST, ROOMY, accept, connect, next};
use crate::backend::quic::QuicListener;
use crate::backend::quic::congestion::QUEUE_LIMIT;
use crate::{Connection, Delivery};

/// The link between the Fedora host and the laptop, as measured on
/// 2026-12-21: a round trip of 270 ms. It carries 4.8 Mbit/s, more than a
/// connection starts with, so that the rate it finds is the link's.
///
/// About two packets in a thousand were lost there. Losing that many here
/// costs Cubic little, while on the real link it sent 27 frames of 60: the
/// real one is worse in ways this relay does not copy. Five in a thousand
/// bring Cubic here to what it did there, or below.
const DISTANT: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(600_000).unwrap(),
    delay: Duration::from_millis(135),
    queue_bytes: QUEUE_BYTES,
    loss: Some(Loss {
        one_in: NonZeroU64::new(200).unwrap(),
        in_bursts_of: NonZeroU64::MIN,
        scattered: false,
    }),
};

/// A source like a host's: a message every frame, of a size that adds up
/// to four fifths of what the link carries once the transport has added
/// its parity. On a path that loses one packet in 200, a message of four
/// datagrams gets two of parity: 7.6 kB in all, as a message of 8 kB took
/// on a stream.
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
const MESSAGE_LEN: usize = 5_000;
/// The first message is a keyframe, sixteen times as large, as a stream
/// starts: 80 kB, as large as it was before the transport added parity.
const KEYFRAME_LEN: usize = 16 * MESSAGE_LEN;

/// How long the stream runs, and how long it is given to find its rate.
const DURATION: Duration = Duration::from_secs(8);
const RAMP: Duration = Duration::from_secs(3);

/// How many runs a stream is given, at most, while the machine holds it up.
pub(super) const ATTEMPTS: usize = 3;

/// How often the thread that watches the machine wakes.
const TICK: Duration = Duration::from_millis(1);

/// What a source saw of its stream, and the age of each message that
/// arrived.
struct Run {
    /// When each message was offered, from the start, and whether it was
    /// sent.
    offered: Vec<(Duration, bool)>,
    /// When each message that arrived was sent, and how old it was then.
    arrived: Vec<(Duration, Duration)>,
    /// The longest this machine held the run up.
    longest_pause: Duration,
}

impl Run {
    /// Streams through a link in `conditions` for [`DURATION`].
    fn through(conditions: Conditions) -> Self {
        let (mut host, client, _link) = connected_through(conditions);
        let pauses = Pauses::watch();
        let started = Instant::now();
        let reader = thread::spawn(move || ages(client, started));

        let mut offered = Vec::new();
        let mut due = started;
        while started.elapsed() < DURATION {
            let at = started.elapsed();
            let send = !host.sender.is_congested();
            if send {
                let len = if offered.is_empty() {
                    KEYFRAME_LEN
                } else {
                    MESSAGE_LEN
                };
                let mut message = vec![0; len];
                let stamp = u64::try_from(at.as_micros()).unwrap();
                message[..8].copy_from_slice(&stamp.to_le_bytes());
                host.sender.send(Delivery::Unreliable, message).unwrap();
            }
            offered.push((at, send));
            due += FRAME_INTERVAL;
            thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        host.sender.close().unwrap();
        let arrived = reader.join().unwrap();
        Self {
            offered,
            arrived,
            longest_pause: pauses.longest(),
        }
    }

    /// The share of the messages offered after `since` that were sent.
    fn sent_share_after(&self, since: Duration) -> f64 {
        let offered: Vec<bool> = self
            .offered
            .iter()
            .filter(|(at, _)| *at >= since)
            .map(|(_, sent)| *sent)
            .collect();
        let sent = offered.iter().filter(|sent| **sent).count();
        count(sent) / count(offered.len())
    }

    /// The median age of the messages sent after `since`.
    fn median_age_after(&self, since: Duration) -> Duration {
        let mut ages: Vec<Duration> = self
            .arrived
            .iter()
            .filter(|(sent, _)| *sent >= since)
            .map(|(_, age)| *age)
            .collect();
        ages.sort();
        ages[ages.len() / 2]
    }
}

/// Streams through a link in `conditions` until a run passes `check`, and
/// fails with what `check` found wrong otherwise.
///
/// A run that fails is measured again only if the machine held it up for
/// longer than [`QUEUE_LIMIT`], and at most [`ATTEMPTS`] runs are made.
fn measure(conditions: Conditions, check: impl Fn(&Run) -> Result<(), String>) {
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let run = Run::through(conditions);
        let Err(failure) = check(&run) else {
            return;
        };
        let pause = run.longest_pause;
        failures.push(format!(
            "{failure}, and the machine held the run up for {pause:?}"
        ));
        if pause <= QUEUE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

/// A thread that sees how long this machine holds it up: it sleeps for a
/// [`TICK`] at a time and notes how late it wakes.
pub(super) struct Pauses {
    watching: Arc<AtomicBool>,
    thread: JoinHandle<Duration>,
}

impl Pauses {
    pub(super) fn watch() -> Self {
        let watching = Arc::new(AtomicBool::new(true));
        let thread = {
            let watching = Arc::clone(&watching);
            thread::spawn(move || {
                let mut longest = Duration::ZERO;
                while watching.load(Ordering::Relaxed) {
                    let asleep = Instant::now();
                    thread::sleep(TICK);
                    longest = longest.max(asleep.elapsed().saturating_sub(TICK));
                }
                longest
            })
        };
        Self { watching, thread }
    }

    /// Stops watching, and returns the longest the thread was held up.
    pub(super) fn longest(self) -> Duration {
        self.watching.store(false, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

/// A host and a client connected through a link in `conditions`.
pub(super) fn connected_through(conditions: Conditions) -> (Connection, Connection, SlowLink) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::with(listener.local_address(), conditions);

    let client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let host = accept(&mut listener);
    (host, client, link)
}

/// Reads every message until the end of the stream: when each was sent,
/// by the stamp it carries, and how old it was when it arrived.
fn ages(mut client: Connection, started: Instant) -> Vec<(Duration, Duration)> {
    let mut ages = Vec::new();
    while let Some(message) = next(&mut client) {
        let stamp = u64::from_le_bytes(*message.first_chunk().unwrap());
        let sent = Duration::from_micros(stamp);
        ages.push((sent, started.elapsed().saturating_sub(sent)));
    }
    ages
}

#[expect(clippy::cast_precision_loss, reason = "counts of a few hundred")]
fn count(items: usize) -> f64 {
    items as f64
}

/// Whether the share `sent` of the frames is at least `least`, and what it
/// was if not.
fn sent_at_least(sent: f64, least: f64) -> Result<(), String> {
    if sent >= least {
        Ok(())
    } else {
        Err(format!("{:.0}% of the frames were sent", sent * 100.0))
    }
}

#[test]
fn a_stream_finds_the_rate_of_a_distant_link_that_loses_packets_and_keeps_it() {
    measure(DISTANT, |run| {
        // The link has room for all of it, and a fifth more. Cubic sent a
        // third.
        sent_at_least(run.sent_share_after(RAMP), 0.9)
    });
}

#[test]
fn a_stream_through_a_link_narrower_than_it_keeps_its_frames_current() {
    // Room for five frames in eight.
    let narrow = Conditions {
        bytes_per_second: NonZeroU32::new(300_000).unwrap(),
        ..DISTANT
    };
    measure(narrow, |run| {
        // Cubic sent two frames in five. A controller that overdrives the
        // link sends many, and they wait long.
        sent_at_least(run.sent_share_after(RAMP), 0.45)?;
        let age = run.median_age_after(RAMP);
        if age < narrow.delay + Duration::from_millis(115) {
            Ok(())
        } else {
            Err(format!("a frame took {age:?} to arrive"))
        }
    });
}

/// A link of 1 Mbit/s, 300 ms there and back, whose queue a burst at the
/// start of a connection fills with as long again: the window allows twice
/// what the path carries in a round trip.
const QUEUEING: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(125_000).unwrap(),
    delay: Duration::from_millis(150),
    queue_bytes: QUEUE_BYTES,
    loss: None,
};

/// A frame that, with the parity the transport adds to a message of one
/// datagram, makes a stream of half of what [`QUEUEING`] carries. The
/// controller slows down by 15% each round trip while the queue of the
/// burst drains, four or five times over, and what is left of its rate has
/// to carry the stream: at a kilobyte a frame, 97% of the link, this
/// measured how far the controller had backed off instead of how soon the
/// connection stops holding frames back.
const SMALL_FRAME_LEN: usize = 500;

/// How long the link has carried nothing to the client before its queue is
/// taken to have drained. While the burst waits there, a datagram of it
/// leaves the link every 8 ms.
const QUIET: Duration = Duration::from_millis(100);

/// What a source like a host's, of small frames, saw of a link once a queue
/// on it had drained.
struct AfterTheQueue {
    /// The share of its frames that were sent.
    sent_in_all: f64,
    /// The share of its frames that were sent in the last second.
    sent: f64,
    /// Bits a second the connection found the path to carry, at the end.
    capacity: Option<u64>,
    longest_pause: Duration,
    /// What the link did from the start, which says whether a datagram got
    /// lost in it.
    relayed: Totals,
}

impl AfterTheQueue {
    /// Fills the queue of [`QUEUEING`], waits until it has drained and the
    /// connection says that nothing waits, and streams small frames for two
    /// seconds. If `answer_is_lost`, the link loses the first datagram that
    /// comes back: the acknowledgement of the first frame.
    fn run(answer_is_lost: bool) -> Self {
        let (mut host, mut client, link) = connected_through(QUEUEING);
        let reader = thread::spawn(move || while next(&mut client).is_some() {});
        let pauses = Pauses::watch();

        for _ in 0..30 {
            host.sender
                .send(Delivery::Unreliable, vec![0; MESSAGE_LEN])
                .unwrap();
        }
        // The connection alone does not say when: it holds nothing back
        // once nothing it sent is in flight, and before the first packets
        // of the burst come back late, while most of the burst still waits
        // for the link.
        let filled = Instant::now();
        let mut carried = (link.carried_to_clients(), Instant::now());
        while host.sender.is_congested() || carried.1.elapsed() < QUIET {
            assert!(filled.elapsed() < DURATION, "the queue never drained");
            thread::sleep(FRAME_INTERVAL);
            let so_far = link.carried_to_clients();
            if so_far != carried.0 {
                carried = (so_far, Instant::now());
            }
        }

        if answer_is_lost {
            link.lose_next_to_host();
        }
        let started = Instant::now();
        let mut offered = Vec::new();
        let mut due = started;
        while started.elapsed() < Duration::from_secs(2) {
            let send = !host.sender.is_congested();
            if send {
                host.sender
                    .send(Delivery::Unreliable, vec![0; SMALL_FRAME_LEN])
                    .unwrap();
            }
            offered.push((started.elapsed(), send));
            due += FRAME_INTERVAL;
            thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let capacity = host.sender.capacity();
        host.sender.close().unwrap();
        reader.join().unwrap();
        assert!(link.has_lost_to_host(), "nothing came back to be lost");
        let relayed = link.totals();

        let sent_since = |since: Duration| {
            let offered = || offered.iter().filter(|(at, _)| *at >= since);
            count(offered().filter(|(_, sent)| *sent).count()) / count(offered().count())
        };
        Self {
            sent_in_all: sent_since(Duration::ZERO),
            sent: sent_since(Duration::from_secs(1)),
            capacity,
            longest_pause: pauses.longest(),
            relayed,
        }
    }
}

/// Streams once the queue of a link has drained, until the share of its
/// frames that `share` takes of a run is nine in ten, and fails otherwise.
/// A run that the machine held up is made again, as by [`measure`].
fn measure_after_the_queue(answer_is_lost: bool, share: impl Fn(&AfterTheQueue) -> f64) {
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let run = AfterTheQueue::run(answer_is_lost);
        let Err(failure) = sent_at_least(share(&run), 0.9) else {
            return;
        };
        let (capacity, pause) = (run.capacity, run.longest_pause);
        failures.push(format!(
            "{failure}, the path was found to carry {capacity:?} bits a second of messages, and \
             the machine held the run up for {pause:?}; the relay did {:?}",
            run.relayed
        ));
        if pause <= QUEUE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

#[test]
fn a_connection_whose_queue_drained_carries_every_frame_again_within_a_second() {
    // The smoothed round trip stays where the queue left it until packets
    // that met no queue are acknowledged, and a source that holds frames
    // back while the connection is congested sends few: it was one frame a
    // smoothed round trip, for seconds (ADR 0037).
    measure_after_the_queue(false, |run| run.sent);
}

#[test]
fn a_queue_that_drained_holds_no_frame_back_although_the_first_answer_after_it_is_lost() {
    // The round trip of the last packet of the queue stood until the first
    // after it was acknowledged. With that acknowledgement lost, the source
    // sent one frame in the time the queue had taken, and one more in the
    // round trip after it (ADR 0052).
    measure_after_the_queue(true, |run| run.sent_in_all);
}

/// A link of 20 Mbit/s, 5 ms there and back: a short one, which a stream of
/// a large screen fills.
const NEAR: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(2_500_000).unwrap(),
    delay: Duration::from_micros(2_500),
    queue_bytes: QUEUE_BYTES,
    loss: None,
};

/// The share of the frames sent, once the stream has had [`RAMP`], of a
/// source that asks for three fifths of what the connection says it carries,
/// and the longest this machine held it up. The first second asks for more
/// than the link carries, so that the connection finds its limit.
fn sent_share_near() -> (f64, Duration) {
    let (mut host, mut client, _link) = connected_through(NEAR);
    let reader = thread::spawn(move || while next(&mut client).is_some() {});
    let pauses = Pauses::watch();

    let started = Instant::now();
    let mut offered = Vec::new();
    let mut due = started;
    while started.elapsed() < RAMP + Duration::from_secs(3) {
        let at = started.elapsed();
        let link = u64::from(NEAR.bytes_per_second.get()) * 8;
        let asked = match host.sender.capacity() {
            Some(carried) if at > Duration::from_secs(1) => carried * 3 / 5,
            _ => link * 2,
        };
        let send = !host.sender.is_congested();
        if send {
            let len = usize::try_from(asked / 8 / 60).unwrap();
            host.sender
                .send(Delivery::Unreliable, vec![0; len])
                .unwrap();
        }
        offered.push((at, send));
        due += FRAME_INTERVAL;
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    host.sender.close().unwrap();
    reader.join().unwrap();

    let settled = || offered.iter().filter(|(at, _)| *at >= RAMP);
    let sent = settled().filter(|(_, sent)| *sent).count();
    (count(sent) / count(settled().count()), pauses.longest())
}

#[test]
fn a_stream_over_a_short_link_leaves_out_no_frame_that_the_link_carries() {
    // What left counts as in flight for the round trip and the 25 ms a peer
    // may take to acknowledge it, and the window was for the round trip
    // alone, twice: every other frame was held back (ADR 0086).
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let (sent, pause) = sent_share_near();
        let Err(failure) = sent_at_least(sent, 0.9) else {
            return;
        };
        failures.push(format!(
            "{failure}, and the machine held the run up for {pause:?}"
        ));
        if pause <= QUEUE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

//! What a connection says it carries, before and after a stream finds out.

use std::num::NonZeroU32;
use std::thread;
use std::time::{Duration, Instant};

use cast_identity::Identity;

use super::rate::{ATTEMPTS, Pauses};
use super::slow_link::{Conditions, QUEUE_BYTES, SlowLink};
use super::{LOCALHOST, ROOMY, accept, connect, next};
use crate::backend::quic::QuicListener;
use crate::backend::quic::congestion::QUEUE_LIMIT;
use crate::{Connection, Delivery};

/// A link of 2 Mbit/s, 40 ms there and back.
const NARROW: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(250_000).unwrap(),
    delay: Duration::from_millis(20),
    queue_bytes: QUEUE_BYTES,
    loss: None,
};

/// A source of about 3.8 Mbit/s: more than the link carries.
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
const MESSAGE_LEN: usize = 8_000;

/// How long the source streams.
const DURATION: Duration = Duration::from_secs(3);

/// A host and a client connected through a link in `conditions`.
fn connected_through(conditions: Conditions) -> (Connection, Connection, SlowLink) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::with(listener.local_address(), conditions);

    let client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let host = accept(&mut listener);
    (host, client, link)
}

/// What a stream through [`NARROW`] found: what the connection said it
/// carries before and after, and the longest the machine held it up.
struct Found {
    before: Option<u64>,
    after: Option<u64>,
    longest_pause: Duration,
}

impl Found {
    fn run() -> Self {
        let (mut host, mut client, _link) = connected_through(NARROW);
        let reader = thread::spawn(move || while next(&mut client).is_some() {});
        let pauses = Pauses::watch();
        let before = host.sender.capacity();

        let started = Instant::now();
        let mut due = started;
        while started.elapsed() < DURATION {
            if !host.sender.is_congested() {
                host.sender
                    .send(Delivery::Unreliable, vec![0; MESSAGE_LEN])
                    .unwrap();
            }
            due += FRAME_INTERVAL;
            thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        let after = host.sender.capacity();
        host.sender.close().unwrap();
        reader.join().unwrap();
        Self {
            before,
            after,
            longest_pause: pauses.longest(),
        }
    }
}

#[test]
fn a_connection_knows_what_its_link_carries_once_a_stream_has_found_its_limit() {
    // A machine that holds the stream up for longer than the controller
    // takes for a queue makes the link look narrower; such a run is made
    // again (ADR 0024).
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let found = Found::run();
        // Nothing was sent yet: the start is a guess.
        assert_eq!(found.before, None);
        // The controller goes up and down around what the link carries, by
        // a fifth at the most; a machine that is busy may make it look
        // narrower.
        let megabits = found.after.map(|bits| bits / 100_000);
        if megabits.is_some_and(|tenths| (8..=30).contains(&tenths)) {
            return;
        }
        let pause = found.longest_pause;
        failures.push(format!(
            "a link of 2 Mbit/s was found to carry {megabits:?} tenths of a megabit, \
             and the machine held the run up for {pause:?}"
        ));
        if pause <= QUEUE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

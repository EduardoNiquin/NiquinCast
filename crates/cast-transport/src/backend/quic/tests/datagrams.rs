//! Unreliable messages in datagrams: a message that lost no more datagrams
//! than its parity is rebuilt at once, and one that lost more is asked for.

use std::num::{NonZeroU32, NonZeroU64};
use std::ops::RangeInclusive;
use std::thread;
use std::time::{Duration, Instant};

use super::rate::{ATTEMPTS, Pauses, connected_through};
use super::slow_link::{Conditions, Loss, QUEUE_BYTES, SlowLink};
use super::{LOCALHOST, ROOMY, SETTLE, accept, connect, next, pattern, receive_all};
use crate::backend::quic::congestion::QUEUE_LIMIT;
use crate::backend::quic::{Identity, QuicListener};
use crate::{Connection, Delivery};

/// A host and a client connected through a fast link that loses what it is
/// told to, once the connection has settled.
fn connected_through_a_lossy_link() -> (Connection, Connection, SlowLink) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::to(listener.local_address(), 10_000_000);
    let client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let host = accept(&mut listener);
    thread::sleep(SETTLE);
    (host, client, link)
}

#[test]
fn messages_that_lost_datagrams_arrive_whole() {
    let (mut host, mut client, link) = connected_through_a_lossy_link();
    // Three datagrams of a thousand bytes, whatever the path carries: a
    // connection that has just begun gives them one of parity. What parity
    // does not rebuild is asked for.
    let small = pattern(3_000, 2);
    // About eighty datagrams.
    let large = pattern(100_000, 3);

    link.lose(&[0, 3]);
    host.sender
        .send(Delivery::Unreliable, small.clone())
        .unwrap();
    // A burst, in a message of eighty datagrams.
    thread::sleep(SETTLE);
    link.lose(&[10, 11, 12, 13, 14]);
    host.sender
        .send(Delivery::Unreliable, large.clone())
        .unwrap();
    host.sender.close().unwrap();

    let received = receive_all(&mut client);
    assert!(
        received == [small, large],
        "{} messages arrived, of {:?} bytes",
        received.len(),
        received.iter().map(Vec::len).collect::<Vec<_>>()
    );
}

#[test]
fn a_message_that_lost_more_than_its_parity_is_asked_for_until_it_arrives() {
    let (mut host, mut client, link) = connected_through_a_lossy_link();
    // Three datagrams and one of parity, of which three are lost: the
    // client asks for two once the next message arrives, whose four are
    // the places after them, of which one is lost again, and then for more.
    let message = pattern(3_000, 1);
    let next = pattern(3_000, 2);
    link.lose(&[0, 1, 2, 8]);

    for sent in [&message, &next] {
        host.sender
            .send(Delivery::Unreliable, sent.clone())
            .unwrap();
    }

    // Both are waited for before the host closes, and in any order. The
    // second follows at once: should the parity of the first be lost too,
    // as Windows loses a datagram of the relay now and then, the client
    // hears of the first by the second, while the host still keeps it.
    let mut received = [super::message(&mut client), super::message(&mut client)];
    received.sort_unstable();
    let mut sent = [message, next];
    sent.sort_unstable();
    assert!(received == sent, "a message was altered");
    host.sender.close().unwrap();
}

#[test]
fn a_message_is_cut_into_datagrams_that_every_path_carries() {
    // The least UDP payload that QUIC requires of a path: a larger one,
    // which the loopback interface carries, may be taken back after a burst
    // of losses, and every datagram cut for it would be lost.
    const EVERY_PATH: usize = 1_200;
    let (mut host, mut client, link) = connected_through_a_lossy_link();
    let large = pattern(100_000, 4);

    host.sender
        .send(Delivery::Unreliable, large.clone())
        .unwrap();
    host.sender.close().unwrap();

    assert_eq!(receive_all(&mut client), vec![large]);
    let sizes = link.datagrams_from_host();
    let largest = sizes.iter().max().copied().unwrap_or(0);
    assert!(
        largest <= EVERY_PATH,
        "the host sent a datagram of {largest} bytes, among {} of them",
        sizes.len()
    );
}

/// A message of eight datagrams: a frame of 1080p at a few megabits a
/// second.
const EIGHT_DATAGRAMS: usize = 9_000;

/// How long a stream sends before its datagrams are counted: past the 500
/// packets after which a connection's own losses alone count, and a period
/// of measuring them; or past a change of the losses of its link.
const SETTLING: Duration = Duration::from_secs(2);

/// How long the datagrams of a stream are counted.
const COUNTING: Duration = Duration::from_secs(2);

/// The datagrams sent for each message of eight where its parity covers a
/// run of five: five more, and up to as many as its data where the machine
/// makes QUIC find more lost than the link loses.
const A_RUN_COVERED: RangeInclusive<f64> = 12.5..=16.5;

/// The same where losses fall apart: two more, or three or four where the
/// machine makes QUIC find more lost.
const NO_RUN_COVERED: RangeInclusive<f64> = 9.5..=12.0;

/// A fast link, 100 ms there and back, that loses as `loss` says. QUIC finds
/// a packet lost once it is an eighth of a round trip late: over a short one,
/// that is every packet a busy machine holds up.
fn losing(loss: Option<Loss>) -> Conditions {
    Conditions {
        bytes_per_second: NonZeroU32::new(10_000_000).unwrap(),
        delay: Duration::from_millis(50),
        queue_bytes: QUEUE_BYTES,
        loss,
    }
}

/// One in 50 of the host's datagrams lost, `run` in a row.
fn one_in_fifty_in_runs_of(run: u64) -> Loss {
    Loss {
        one_in: NonZeroU64::new(50).unwrap(),
        in_bursts_of: NonZeroU64::new(run).unwrap(),
        scattered: true,
    }
}

/// Sends messages of eight datagrams, sixty a second, for `duration`, and
/// returns how many datagrams of a kilobyte or more the host sent through
/// `link` for each: the message's own, its parity, and what was asked for
/// again.
fn datagrams_per_message(host: &mut Connection, link: &SlowLink, duration: Duration) -> f64 {
    let before = link.fragments_from_host();
    let started = Instant::now();
    let mut due = started;
    let mut messages = 0_u32;
    while started.elapsed() < duration {
        host.sender
            .send(Delivery::Unreliable, vec![7; EIGHT_DATAGRAMS])
            .unwrap();
        messages += 1;
        due += Duration::from_micros(16_667);
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    let datagrams = link.fragments_from_host() - before;
    f64::from(u32::try_from(datagrams).unwrap()) / f64::from(messages)
}

/// Makes `run` until the datagrams it says the host sent for each message,
/// in each of its parts, are in `expected`. A machine that holds the stream
/// up makes its acknowledgements late, and QUIC then takes a run of packets
/// that were not lost for lost: such a run is made again (ADR 0024).
fn sends_for_each_message<const PARTS: usize>(
    expected: &[RangeInclusive<f64>; PARTS],
    run: impl Fn(&mut Connection, &SlowLink) -> [f64; PARTS],
    conditions: Conditions,
) {
    let mut failures = Vec::new();
    for _ in 0..ATTEMPTS {
        let (mut host, mut client, link) = connected_through(conditions);
        let reader = thread::spawn(move || while next(&mut client).is_some() {});
        let pauses = Pauses::watch();
        let sent = run(&mut host, &link);
        host.sender.close().unwrap();
        reader.join().unwrap();
        if expected
            .iter()
            .zip(&sent)
            .all(|(range, sent)| range.contains(sent))
        {
            return;
        }
        let pause = pauses.longest();
        failures.push(format!(
            "{sent:.2?} datagrams were sent for each message of eight, \
             and the machine held the run up for {pause:?}"
        ));
        if pause <= QUEUE_LIMIT {
            break;
        }
    }
    panic!("{}", failures.join("; then "));
}

/// What a stream that has settled sends for each message.
fn settled(host: &mut Connection, link: &SlowLink) -> f64 {
    datagrams_per_message(host, link, SETTLING);
    datagrams_per_message(host, link, COUNTING)
}

#[test]
fn a_path_that_loses_in_runs_gets_parity_for_a_whole_run() {
    let in_fives = losing(Some(one_in_fifty_in_runs_of(5)));
    let run = |host: &mut Connection, link: &SlowLink| [settled(host, link)];
    sends_for_each_message(&[A_RUN_COVERED], run, in_fives);
}

#[test]
fn a_path_that_loses_packets_apart_gets_no_parity_for_runs() {
    let apart = losing(Some(one_in_fifty_in_runs_of(1)));
    let run = |host: &mut Connection, link: &SlowLink| [settled(host, link)];
    sends_for_each_message(&[NO_RUN_COVERED], run, apart);
}

#[test]
fn runs_of_losses_that_stop_stop_costing_parity_within_seconds() {
    // Runs of five in every 250 datagrams for seconds, then one alone in
    // every 50, at places that differ from one period to the next.
    let places = |run: usize, period: usize| -> Vec<usize> {
        (0..10_000 / period)
            .flat_map(|index| {
                let first = index * period + (index * 37) % (period - run);
                first..first + run
            })
            .collect()
    };
    let run = |host: &mut Connection, link: &SlowLink| {
        link.lose(&places(5, 250));
        let in_runs = settled(host, link);
        link.lose(&places(1, 50));
        [in_runs, settled(host, link)]
    };
    sends_for_each_message(&[A_RUN_COVERED, NO_RUN_COVERED], run, losing(None));
}

//! Checks of the QUIC transport over the loopback interface.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

mod hostile;
mod raw_peer;
mod slow_link;
mod stalled;

use self::slow_link::SlowLink;
use super::config::{MAX_MESSAGE_LEN, WAITING_CLIENTS};
use super::{Identity, QuicListener, connect};
use crate::testing::{PATIENCE, bounded};
use crate::{Connection, Delivery, ReceiveLimits, Received, TransportError};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Room for any message this transport sends.
const ROOMY: ReceiveLimits = ReceiveLimits {
    reliable: MAX_MESSAGE_LEN,
    unreliable: MAX_MESSAGE_LEN,
};

/// A host and a client connected to each other, in that order.
fn connected() -> (Connection, Connection) {
    connected_to_a_host_accepting(ROOMY)
}

/// Like [`connected`], with a host that accepts messages within `limits`.
fn connected_to_a_host_accepting(limits: ReceiveLimits) -> (Connection, Connection) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    // Clients are admitted in the background, so connecting first is fine,
    // and a connection that fails does not leave `accept` waiting forever.
    let client = connect(address, fingerprint, ROOMY).unwrap();
    let host = accept(&mut listener);
    (host, client)
}

/// Messages sent by the test of their order.
const ORDERED_MESSAGES: u8 = 16;

/// What a slow link carries each way, in bytes per second.
const SLOW_LINK_SPEED: u32 = 250_000;

/// A host and a client connected through a link far slower than either.
fn connected_through_a_slow_link() -> (Connection, Connection, SlowLink) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::to(listener.local_address(), SLOW_LINK_SPEED);

    let client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let host = accept(&mut listener);
    (host, client, link)
}

/// Bytes that differ along the message, so a reordered or cut one is noticed.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| index.to_le_bytes()[0] ^ seed)
        .collect()
}

/// Sends `messages` as unreliable and closes, on another thread: a sender
/// waits when the receiver falls behind, so one thread cannot do both.
fn send_in_background(
    mut connection: Connection,
    messages: Vec<Vec<u8>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for message in messages {
            connection
                .sender
                .send(Delivery::Unreliable, message)
                .unwrap();
        }
        connection.sender.close().unwrap();
    })
}

/// Waits for something that happens in the background, within reason.
fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Waits for a client of `listener`, which must arrive.
fn accept(listener: &mut QuicListener) -> Connection {
    let accepted = listener.accept(PATIENCE).unwrap();
    accepted.expect("no client arrived")
}

/// Waits for what `connection` receives next.
fn recv(connection: &mut Connection) -> Result<Received, TransportError> {
    connection.receiver.recv(PATIENCE)
}

/// The next message `connection` receives, or `None` at its orderly end.
fn next(connection: &mut Connection) -> Option<Vec<u8>> {
    match recv(connection) {
        Ok(Received::Message(message)) => Some(message),
        Ok(Received::Ended) => None,
        other => panic!("expected a message or an orderly end, got {other:?}"),
    }
}

/// The next message `connection` receives, which must arrive.
fn message(connection: &mut Connection) -> Vec<u8> {
    next(connection).expect("the connection ended instead of delivering a message")
}

fn receive_all(connection: &mut Connection) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| next(connection)).collect()
}

#[test]
fn reliable_messages_arrive_once_and_in_order() {
    let (mut host, mut client) = connected();
    let sent: Vec<Vec<u8>> = (0..50).map(|seed| pattern(1_000, seed)).collect();

    for message in &sent {
        host.sender
            .send(Delivery::Reliable, message.clone())
            .unwrap();
    }
    host.sender.close().unwrap();

    assert_eq!(receive_all(&mut client), sent);
}

#[test]
fn unreliable_messages_arrive_whole() {
    let (host, mut client) = connected();
    let mut sent: Vec<Vec<u8>> = (0..50).map(|seed| pattern(100_000, seed)).collect();

    let sender = send_in_background(host, sent.clone());
    let mut received = receive_all(&mut client);
    sender.join().unwrap();

    // Nothing is lost on the loopback interface, but order is not promised.
    received.sort();
    sent.sort();
    assert!(
        received == sent,
        "{} of {} messages arrived intact",
        received.len(),
        sent.len()
    );
}

#[test]
fn unreliable_messages_are_delivered_in_the_order_they_were_sent() {
    let (host, mut client) = connected();
    // Large and small messages alternate, as keyframes and the frames after
    // them do. A small one must not get ahead of the large one before it.
    //
    // All of them together fit in the buffer of a socket: a datagram dropped
    // by a busy machine would be sent again, and arrive out of order.
    let sent: Vec<Vec<u8>> = (0..ORDERED_MESSAGES)
        .map(|number| pattern(if number % 2 == 0 { 5_000 } else { 100 }, number))
        .collect();

    let sender = send_in_background(host, sent.clone());
    let received = receive_all(&mut client);
    sender.join().unwrap();

    // The first byte of the pattern is its seed, which numbers the messages.
    let order: Vec<u8> = received.iter().map(|message| message[0]).collect();
    assert_eq!(
        order,
        (0..ORDERED_MESSAGES).collect::<Vec<u8>>(),
        "messages were reordered or lost"
    );
    assert!(received == sent, "a message was altered");
}

#[test]
fn a_wait_for_a_message_ends_when_its_time_is_up() {
    const TIMEOUT: Duration = Duration::from_millis(50);
    let (mut host, mut client) = connected();

    let (outcome, waited, mut client) = bounded(move || {
        let started = Instant::now();
        let outcome = client.receiver.recv(TIMEOUT);
        (outcome, started.elapsed(), client)
    });

    assert_eq!(outcome.unwrap(), Received::TimedOut);
    assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
    // The connection is as good as before.
    host.sender.send(Delivery::Reliable, vec![7]).unwrap();
    assert_eq!(message(&mut client), [7]);
}

#[test]
fn a_message_that_is_waiting_is_taken_without_any_time_to_wait() {
    let (mut host, mut client) = connected();

    host.sender.send(Delivery::Reliable, vec![7]).unwrap();

    // Asked again and again without ever waiting, until it has arrived.
    let mut taken = None;
    assert!(
        eventually(|| {
            taken = Some(client.receiver.recv(Duration::ZERO));
            !matches!(taken, Some(Ok(Received::TimedOut)))
        }),
        "the message never arrived"
    );
    assert!(
        matches!(&taken, Some(Ok(Received::Message(message))) if message == &[7]),
        "receiving gave {taken:?}"
    );
}

#[test]
fn a_wait_for_a_client_ends_when_its_time_is_up() {
    const TIMEOUT: Duration = Duration::from_millis(50);
    let identity = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();

    let (nobody, waited, mut listener) = bounded(move || {
        let mut listener = listener;
        let started = Instant::now();
        let nobody = listener.accept(TIMEOUT);
        (nobody, started.elapsed(), listener)
    });

    assert!(nobody.unwrap().is_none(), "a client arrived from nowhere");
    assert!(waited >= TIMEOUT, "the wait ended after {waited:?}");
    // The listener is as good as before.
    let _client = connect(listener.local_address(), identity.fingerprint(), ROOMY).unwrap();
    accept(&mut listener);
}

#[test]
fn messages_flow_in_both_directions() {
    let (mut host, mut client) = connected();

    client
        .sender
        .send(Delivery::Reliable, b"from the client".to_vec())
        .unwrap();
    host.sender
        .send(Delivery::Reliable, b"from the host".to_vec())
        .unwrap();

    assert_eq!(message(&mut host), b"from the client");
    assert_eq!(message(&mut client), b"from the host");
}

#[test]
fn empty_and_large_messages_arrive_intact() {
    let (mut host, mut client) = connected();
    let large = pattern(3 * 1024 * 1024, 0x5A);

    host.sender.send(Delivery::Reliable, Vec::new()).unwrap();
    host.sender.send(Delivery::Reliable, large.clone()).unwrap();
    assert_eq!(message(&mut client), Vec::<u8>::new());
    assert!(
        message(&mut client) == large,
        "the reliable message changed"
    );

    host.sender.send(Delivery::Unreliable, Vec::new()).unwrap();
    assert_eq!(message(&mut client), Vec::<u8>::new());
    host.sender
        .send(Delivery::Unreliable, large.clone())
        .unwrap();
    assert!(
        message(&mut client) == large,
        "the unreliable message changed"
    );
}

#[test]
fn an_orderly_close_is_seen_by_both_halves_of_the_peer() {
    let (mut host, mut client) = connected();

    host.sender.close().unwrap();

    assert_eq!(next(&mut client), None);
    assert_eq!(next(&mut client), None);
    let after = client.sender.send(Delivery::Reliable, vec![1]);
    assert!(
        matches!(after, Err(TransportError::Closed)),
        "sending gave {after:?}"
    );
}

#[test]
fn sending_after_closing_fails() {
    let (mut host, _client) = connected();

    host.sender.close().unwrap();
    assert!(
        host.sender.close().is_ok(),
        "closing twice must be harmless"
    );

    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        assert!(matches!(
            host.sender.send(delivery, vec![1]),
            Err(TransportError::Closed)
        ));
    }
}

#[test]
fn dropping_the_sender_alone_ends_the_connection() {
    let (host, mut client) = connected();
    let Connection { sender, receiver } = host;
    let (report, at_client) = mpsc::channel();
    thread::spawn(move || report.send(recv(&mut client)));

    drop(sender);

    // The receiving half is still alive, and must not keep the client waiting.
    let at_client = at_client.recv_timeout(Duration::from_secs(3));
    assert!(
        matches!(at_client, Ok(Err(TransportError::Lost(_)))),
        "the client got {at_client:?}"
    );
    drop(receiver);
}

#[test]
fn a_peer_dropped_without_closing_is_reported_as_lost() {
    let (host, mut client) = connected();

    drop(host);

    let outcome = recv(&mut client);
    assert!(
        matches!(outcome, Err(TransportError::Lost(_))),
        "receiving gave {outcome:?}"
    );
}

#[test]
fn a_host_with_another_identity_is_refused() {
    let actual = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &actual, ROOMY).unwrap();
    let expected = Identity::generate().unwrap().fingerprint();

    let outcome = connect(listener.local_address(), expected, ROOMY);

    // The failure names both identities, so the user can tell what happened.
    let Err(TransportError::Connect(reason)) = outcome else {
        panic!("connecting gave {outcome:?}");
    };
    assert!(
        reason.contains(&actual.fingerprint().to_string())
            && reason.contains(&expected.to_string()),
        "unhelpful reason: {reason}"
    );
}

#[test]
fn connecting_to_an_address_where_nobody_listens_fails() {
    // Bind and release a port to learn one that is free.
    let address = std::net::UdpSocket::bind(LOCALHOST)
        .unwrap()
        .local_addr()
        .unwrap();
    let anyone = Identity::generate().unwrap().fingerprint();

    let outcome = connect(address, anyone, ROOMY);

    assert!(
        matches!(outcome, Err(TransportError::Connect(_))),
        "connecting gave {outcome:?}"
    );
}

#[test]
fn a_message_larger_than_this_transport_sends_is_refused_by_the_sender() {
    let (mut host, _client) = connected();

    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        let outcome = host.sender.send(delivery, vec![0; MAX_MESSAGE_LEN + 1]);

        assert!(
            matches!(
                outcome,
                Err(TransportError::MessageTooLarge { len, limit: MAX_MESSAGE_LEN })
                    if len == MAX_MESSAGE_LEN + 1
            ),
            "sending gave {outcome:?}"
        );
    }
    assert!(host.sender.send(Delivery::Reliable, vec![0; 1_000]).is_ok());
}

#[test]
fn a_message_within_the_limit_of_its_class_is_accepted() {
    let limits = ReceiveLimits {
        reliable: 1_000,
        unreliable: 2_000,
    };
    let (mut host, mut client) = connected_to_a_host_accepting(limits);

    for (delivery, len) in [(Delivery::Reliable, 1_000), (Delivery::Unreliable, 2_000)] {
        client.sender.send(delivery, vec![7; len]).unwrap();

        assert_eq!(message(&mut host), vec![7; len]);
    }
}

#[test]
fn a_peer_that_sends_a_message_over_the_limit_of_its_class_is_disconnected() {
    let limits = ReceiveLimits {
        reliable: 1_000,
        unreliable: 2_000,
    };
    for (delivery, len) in [(Delivery::Reliable, 1_001), (Delivery::Unreliable, 2_001)] {
        // Only the host has the low limits, so the client sends without
        // objection.
        let (mut host, mut client) = connected_to_a_host_accepting(limits);

        client.sender.send(delivery, vec![0; len]).unwrap();

        let at_host = recv(&mut host);
        assert!(
            matches!(&at_host, Err(TransportError::Lost(reason)) if reason.contains("size limit")),
            "the host received {at_host:?}"
        );
        let at_client = recv(&mut client);
        assert!(
            matches!(at_client, Err(TransportError::Lost(_))),
            "the client got {at_client:?}"
        );
    }
}

#[test]
fn a_side_that_accepts_nothing_of_a_class_still_takes_the_other() {
    let limits = ReceiveLimits {
        reliable: 1_000,
        unreliable: 0,
    };
    let (mut host, mut client) = connected_to_a_host_accepting(limits);

    client.sender.send(Delivery::Reliable, vec![7]).unwrap();
    assert_eq!(message(&mut host), [7]);
    client.sender.send(Delivery::Unreliable, vec![7]).unwrap();

    let at_host = recv(&mut host);
    assert!(
        matches!(&at_host, Err(TransportError::Lost(reason)) if reason.contains("size limit")),
        "the host received {at_host:?}"
    );
}

#[test]
fn a_client_that_left_while_it_waited_is_not_accepted() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();

    drop(connect(address, identity.fingerprint(), ROOMY).unwrap());
    let mut patient = connect(address, identity.fingerprint(), ROOMY).unwrap();
    patient
        .sender
        .send(Delivery::Reliable, b"still here".to_vec())
        .unwrap();

    let mut host = accept(&mut listener);
    assert_eq!(message(&mut host), b"still here");
}

#[test]
fn a_slow_receiver_slows_the_sender_instead_of_losing_messages() {
    let (host, mut client) = connected();
    let sent: Vec<Vec<u8>> = (0..200).map(|seed| pattern(50_000, seed)).collect();

    let sender = send_in_background(host, sent.clone());
    // Far more is sent than the queues hold, so the sender has to wait here.
    thread::sleep(Duration::from_millis(200));
    assert!(
        !sender.is_finished(),
        "the sender did not wait for the receiver"
    );

    assert_eq!(receive_all(&mut client).len(), sent.len());
    sender.join().unwrap();
}

#[test]
fn an_orderly_close_delivers_what_a_slow_link_still_holds() {
    let (host, mut client, _link) = connected_through_a_slow_link();
    // More than the link carries in a second, handed over all at once.
    let sent: Vec<Vec<u8>> = (0..10).map(|seed| pattern(30_000, seed)).collect();

    let sender = send_in_background(host, sent.clone());
    let mut received = receive_all(&mut client);
    sender.join().unwrap();

    // A link that is full drops packets, so the order is not promised.
    received.sort();
    assert!(
        received == sent,
        "{} of {} messages arrived intact",
        received.len(),
        sent.len()
    );
}

#[test]
fn closing_towards_a_peer_that_vanished_fails() {
    let (mut host, client) = connected();

    drop(client);
    // Once the receiving half has noticed, the sending half knows too.
    assert!(matches!(recv(&mut host), Err(TransportError::Lost(_))));

    let outcome = host.sender.close();
    assert!(
        matches!(outcome, Err(TransportError::Lost(_))),
        "closing gave {outcome:?}"
    );
}

#[test]
fn a_peer_that_stops_reading_congests_the_connection_until_it_catches_up() {
    let (mut host, mut client) = connected();
    assert!(!host.sender.is_congested(), "congested before sending");

    // Messages this small are delivered at once. What runs out is the number
    // of unread messages the peer accepts.
    let mut sent = 0;
    while !host.sender.is_congested() {
        assert!(sent < 1_000, "the connection never became congested");
        host.sender
            .send(Delivery::Unreliable, vec![0; 100])
            .unwrap();
        sent += 1;
    }

    for _ in 0..sent {
        message(&mut client);
    }
    assert!(
        eventually(|| !host.sender.is_congested()),
        "still congested after the peer caught up"
    );
}

#[test]
fn a_sender_that_heeds_congestion_keeps_a_slow_link_current() {
    const MESSAGE_LEN: usize = 10_000;
    /// Eight times what the link carries.
    const INTERVAL: Duration = Duration::from_millis(5);
    const DURATION: Duration = Duration::from_secs(3);

    let (mut host, mut client, _link) = connected_through_a_slow_link();
    let started = Instant::now();
    // Each message says when it was sent, so the receiver can tell its age.
    let reader = thread::spawn(move || {
        let mut ages = Vec::new();
        while let Some(message) = next(&mut client) {
            let sent_after = u64::from_le_bytes(*message.first_chunk().unwrap());
            ages.push(
                started
                    .elapsed()
                    .saturating_sub(Duration::from_micros(sent_after)),
            );
        }
        ages
    });

    let (mut sent, mut skipped) = (0, 0);
    while started.elapsed() < DURATION {
        if host.sender.is_congested() {
            skipped += 1;
        } else {
            let mut message = vec![0; MESSAGE_LEN];
            let sent_after = u64::try_from(started.elapsed().as_micros()).unwrap();
            message[..8].copy_from_slice(&sent_after.to_le_bytes());
            host.sender.send(Delivery::Unreliable, message).unwrap();
            sent += 1;
        }
        thread::sleep(INTERVAL);
    }
    host.sender.close().unwrap();
    let ages = reader.join().unwrap();
    let oldest = ages.iter().max().unwrap();

    assert_eq!(ages.len(), sent, "messages were lost");
    assert!(skipped > 0, "the excess went unnoticed");
    // Sending everything would have left the last message twenty seconds
    // behind; the link alone needs 40 ms per message.
    assert!(
        *oldest < Duration::from_secs(1),
        "a message took {oldest:?} to arrive"
    );
    // The link has room for 75 messages in that time. Most of the gap is the
    // connection finding out how fast the link is.
    assert!(
        sent >= 15,
        "only {sent} messages were sent: the link went unused"
    );
}

#[test]
fn clients_wait_their_turn_and_the_excess_is_turned_away() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    // Nobody accepts yet: the clients connect anyway and wait.
    let mut clients: Vec<Connection> = (0..=WAITING_CLIENTS)
        .map(|_| connect(address, fingerprint, ROOMY).unwrap())
        .collect();

    // One more than can wait: the last one finds its connection closed.
    let turned_away = recv(&mut clients.pop().unwrap());
    assert!(
        matches!(&turned_away, Err(TransportError::Lost(reason)) if reason.contains("waiting")),
        "the extra client received {turned_away:?}"
    );

    // The others are served in the order they arrived.
    for (number, client) in (0u8..).zip(&mut clients) {
        client
            .sender
            .send(Delivery::Reliable, vec![number])
            .unwrap();
    }
    for number in (0u8..).take(WAITING_CLIENTS) {
        let mut host = accept(&mut listener);
        assert_eq!(next(&mut host), Some(vec![number]));
    }
}

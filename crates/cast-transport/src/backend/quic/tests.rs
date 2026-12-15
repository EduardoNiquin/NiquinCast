//! Checks of the QUIC transport over the loopback interface.

use std::net::{Ipv4Addr, SocketAddr};
use std::thread;

use super::*;
use crate::Delivery;

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// A host and a client connected to each other, in that order.
fn connected() -> (Connection, Connection) {
    connected_with_host_limit(MAX_MESSAGE_LEN)
}

fn connected_with_host_limit(max_message_len: usize) -> (Connection, Connection) {
    let identity = Identity::generate().unwrap();
    let mut listener =
        QuicListener::bind_with_limit(LOCALHOST, &identity, max_message_len).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    let client = thread::spawn(move || connect(address, fingerprint).unwrap());
    let host = listener.accept().unwrap();
    (host, client.join().unwrap())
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
        connection.sender.close();
    })
}

fn receive_all(connection: &mut Connection) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();
    while let Some(message) = connection.receiver.recv().unwrap() {
        messages.push(message);
    }
    messages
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
    host.sender.close();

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
    let sent: Vec<Vec<u8>> = (0..64)
        .map(|number| pattern(if number % 2 == 0 { 20_000 } else { 100 }, number))
        .collect();

    let sender = send_in_background(host, sent.clone());
    let received = receive_all(&mut client);
    sender.join().unwrap();

    // The first byte of the pattern is its seed, which numbers the messages.
    let order: Vec<u8> = received.iter().map(|message| message[0]).collect();
    assert_eq!(
        order,
        (0..64).collect::<Vec<u8>>(),
        "messages were reordered or lost"
    );
    assert!(received == sent, "a message was altered");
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

    assert_eq!(host.receiver.recv().unwrap().unwrap(), b"from the client");
    assert_eq!(client.receiver.recv().unwrap().unwrap(), b"from the host");
}

#[test]
fn empty_and_large_messages_arrive_intact() {
    let (mut host, mut client) = connected();
    let large = pattern(3 * 1024 * 1024, 0x5A);

    host.sender.send(Delivery::Reliable, Vec::new()).unwrap();
    host.sender.send(Delivery::Reliable, large.clone()).unwrap();
    assert_eq!(client.receiver.recv().unwrap().unwrap(), Vec::<u8>::new());
    assert!(
        client.receiver.recv().unwrap().unwrap() == large,
        "the reliable message changed"
    );

    host.sender.send(Delivery::Unreliable, Vec::new()).unwrap();
    assert_eq!(client.receiver.recv().unwrap().unwrap(), Vec::<u8>::new());
    host.sender
        .send(Delivery::Unreliable, large.clone())
        .unwrap();
    assert!(
        client.receiver.recv().unwrap().unwrap() == large,
        "the unreliable message changed"
    );
}

#[test]
fn an_orderly_close_is_seen_by_both_halves_of_the_peer() {
    let (mut host, mut client) = connected();

    host.sender.close();

    assert_eq!(client.receiver.recv().unwrap(), None);
    assert_eq!(client.receiver.recv().unwrap(), None);
    let after = client.sender.send(Delivery::Reliable, vec![1]);
    assert!(
        matches!(after, Err(TransportError::Closed)),
        "sending gave {after:?}"
    );
}

#[test]
fn sending_after_closing_fails() {
    let (mut host, _client) = connected();

    host.sender.close();
    host.sender.close();

    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        assert!(matches!(
            host.sender.send(delivery, vec![1]),
            Err(TransportError::Closed)
        ));
    }
}

#[test]
fn a_peer_dropped_without_closing_is_reported_as_lost() {
    let (host, mut client) = connected();

    drop(host);

    let outcome = client.receiver.recv();
    assert!(
        matches!(outcome, Err(TransportError::Lost(_))),
        "receiving gave {outcome:?}"
    );
}

#[test]
fn a_host_with_another_identity_is_refused() {
    let actual = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &actual).unwrap();
    let expected = Identity::generate().unwrap().fingerprint();

    let outcome = connect(listener.local_address(), expected);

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

    let outcome = connect(address, anyone);

    assert!(
        matches!(outcome, Err(TransportError::Connect(_))),
        "connecting gave {outcome:?}"
    );
}

#[test]
fn a_message_over_the_limit_is_refused_by_the_sender() {
    let (mut host, _client) = connected_with_host_limit(1_000);

    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        let outcome = host.sender.send(delivery, vec![0; 1_001]);

        assert!(matches!(
            outcome,
            Err(TransportError::MessageTooLarge {
                len: 1_001,
                limit: 1_000
            })
        ));
    }
    assert!(host.sender.send(Delivery::Reliable, vec![0; 1_000]).is_ok());
}

#[test]
fn a_peer_that_sends_a_message_over_the_limit_is_disconnected() {
    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        // Only the host has the low limit, so the client sends without objection.
        let (mut host, mut client) = connected_with_host_limit(1_000);

        client.sender.send(delivery, vec![0; 1_001]).unwrap();

        let at_host = host.receiver.recv();
        assert!(
            matches!(&at_host, Err(TransportError::Lost(reason)) if reason.contains("size limit")),
            "the host received {at_host:?}"
        );
        let at_client = client.receiver.recv();
        assert!(
            matches!(at_client, Err(TransportError::Lost(_))),
            "the client got {at_client:?}"
        );
    }
}

#[test]
fn a_slow_receiver_slows_the_sender_instead_of_losing_messages() {
    let (host, mut client) = connected();
    let sent: Vec<Vec<u8>> = (0..200).map(|seed| pattern(50_000, seed)).collect();

    let sender = send_in_background(host, sent.clone());
    // Far more is sent than the queues hold, so the sender has to wait here.
    thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        !sender.is_finished(),
        "the sender did not wait for the receiver"
    );

    assert_eq!(receive_all(&mut client).len(), sent.len());
    sender.join().unwrap();
}

#[test]
fn clients_wait_their_turn_and_the_excess_is_turned_away() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    // Nobody accepts yet: the clients connect anyway and wait.
    let mut clients: Vec<Connection> = (0..=WAITING_CLIENTS)
        .map(|_| connect(address, fingerprint).unwrap())
        .collect();

    // One more than can wait: the last one finds its connection closed.
    let turned_away = clients.pop().unwrap().receiver.recv();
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
        let mut host = listener.accept().unwrap();
        assert_eq!(host.receiver.recv().unwrap(), Some(vec![number]));
    }
}

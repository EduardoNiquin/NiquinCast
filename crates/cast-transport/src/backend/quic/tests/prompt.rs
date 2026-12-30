//! Prompt messages: ahead of what waits, and lost for good when they are
//! lost.

use std::thread;
use std::time::Duration;

use cast_identity::Identity;

use super::raw_peer::RawPeer;
use super::{
    LOCALHOST, ROOMY, SETTLE, accept, connected, eventually, message, pattern, receive_all, recv,
};
use super::{connect, connected_through_a_slow_link, slow_link::SlowLink};
use crate::backend::quic::QuicListener;
use crate::backend::quic::config::transport;
use crate::backend::quic::fragment::PROMPT;
use crate::testing::bounded;
use crate::{Delivery, ReceiveLimits, TransportError};

#[test]
fn a_prompt_message_arrives_as_it_was_sent() {
    let (host, mut client) = connected();
    let mut prompt = host.sender.prompt();

    for sent in [pattern(300, 7), Vec::new()] {
        prompt.send(sent.clone()).unwrap();
        assert_eq!(message(&mut client), sent);
    }
}

#[test]
fn a_prompt_message_does_not_wait_behind_a_large_one() {
    let (mut host, mut client, _link) = connected_through_a_slow_link();
    let mut prompt = host.sender.prompt();
    // Two seconds of what the link carries.
    let large = pattern(500_000, 1);

    host.sender
        .send(Delivery::Unreliable, large.clone())
        .unwrap();
    thread::sleep(SETTLE);
    prompt.send(vec![7]).unwrap();

    assert_eq!(message(&mut client), [7]);
    assert!(message(&mut client) == large, "the large one was altered");
}

#[test]
fn a_prompt_message_that_is_lost_is_not_sent_again_nor_rebuilt() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let link = SlowLink::to(listener.local_address(), 10_000_000);
    let mut client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let mut host = accept(&mut listener);
    let mut prompt = host.sender.prompt();
    thread::sleep(SETTLE);

    // Of a size that the link counts.
    link.lose(&[1]);
    let sent: Vec<_> = (0..4).map(|seed| pattern(1_100, seed)).collect();
    for message in &sent {
        prompt.send(message.clone()).unwrap();
        // Each in a packet of its own, in time for a request to be made.
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(SETTLE);
    host.sender.close().unwrap();

    let received = receive_all(&mut client);
    let expected = [&sent[0], &sent[2], &sent[3]];
    assert!(
        received.iter().eq(expected),
        "{} messages arrived",
        received.len()
    );
}

#[test]
fn prompt_messages_neither_wait_nor_congest_a_connection_that_carries_nothing() {
    let (host, _client, link) = connected_through_a_slow_link();
    let mut prompt = host.sender.prompt();
    thread::sleep(SETTLE);
    link.stop_carrying_to_clients();

    // Far more than the window lets out, and than QUIC holds.
    let mut host = bounded(move || {
        for _ in 0..1_000 {
            prompt.send(vec![0; 1_000]).unwrap();
            // Some of them have to be taken to be counted as in flight.
            thread::yield_now();
        }
        host.sender.prompt().send(vec![0]).unwrap();
        host
    });

    assert!(!host.sender.is_congested());
}

#[test]
fn a_prompt_message_is_no_larger_than_a_datagram() {
    let (host, mut client) = connected();
    let mut prompt = host.sender.prompt();

    let Err(TransportError::MessageTooLarge { len, limit }) = prompt.send(vec![0; 1_200]) else {
        panic!("a message larger than a packet was taken");
    };
    assert_eq!(len, 1_200);
    assert!(limit > 1_000, "only {limit} bytes are taken");

    prompt.send(pattern(limit, 1)).unwrap();
    assert_eq!(message(&mut client), pattern(limit, 1));
}

#[test]
fn prompt_messages_end_with_their_connection() {
    let (mut host, client) = connected();
    let mut prompt = host.sender.prompt();
    host.sender.close().unwrap();
    assert!(matches!(prompt.send(vec![1]), Err(TransportError::Closed)));
    drop(client);

    let (host, client) = connected();
    let mut prompt = host.sender.prompt();
    drop(client);
    assert!(
        eventually(|| matches!(prompt.send(vec![1]), Err(TransportError::Lost(_)))),
        "a connection that was lost still takes messages"
    );
}

#[test]
fn a_prompt_message_does_not_outlive_the_sender_that_was_dropped() {
    let (host, mut client) = connected();
    let _prompt = host.sender.prompt();

    drop(host);

    assert!(matches!(recv(&mut client), Err(TransportError::Lost(_))));
}

#[test]
fn a_side_takes_no_prompt_message_beyond_what_it_accepts() {
    let limits = |unreliable| ReceiveLimits {
        reliable: 1_000,
        unreliable,
        tailroom: 0,
    };
    // The second is over the limit by a byte.
    for (limits, len) in [(limits(0), 0), (limits(100), 101)] {
        let identity = Identity::generate().unwrap();
        let mut listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
        let address = listener.local_address();
        let peer = RawPeer::connect(address, identity.fingerprint(), transport(ROOMY));
        let mut host = accept(&mut listener);

        peer.datagram(&[&[PROMPT][..], &pattern(len, 0)].concat());

        let received = recv(&mut host);
        assert!(
            matches!(&received, Err(TransportError::BrokenRules(rule)) if rule.contains("size limit")),
            "the host received {received:?}"
        );
    }
}

#[test]
fn a_prompt_message_has_the_room_after_it_that_was_asked_for() {
    const TAILROOM: usize = 64;
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let limits = ReceiveLimits {
        tailroom: TAILROOM,
        ..ROOMY
    };
    let mut client = connect(listener.local_address(), identity.fingerprint(), limits).unwrap();
    let host = accept(&mut listener);

    host.sender.prompt().send(pattern(300, 0)).unwrap();

    let message = message(&mut client);
    assert!(message.capacity() - message.len() >= TAILROOM);
}

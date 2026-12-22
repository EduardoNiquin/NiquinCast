//! Unreliable messages in datagrams: a message that lost no more datagrams
//! than its parity is rebuilt at once, and one that lost more is asked for.

use std::thread;

use super::slow_link::SlowLink;
use super::{LOCALHOST, ROOMY, SETTLE, accept, connect, pattern, receive_all};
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
    // client asks for two, of which one is lost again, and then for more.
    let message = pattern(3_000, 1);
    link.lose(&[0, 1, 2, 5]);

    host.sender
        .send(Delivery::Unreliable, message.clone())
        .unwrap();
    // Only the first of the next is lost: the client knows then that the
    // first one came short, and the second needs nothing.
    thread::sleep(SETTLE);
    let next = pattern(3_000, 2);
    host.sender
        .send(Delivery::Unreliable, next.clone())
        .unwrap();
    host.sender.close().unwrap();

    let received = receive_all(&mut client);
    assert!(
        received == [message, next],
        "{} messages arrived, of {:?} bytes",
        received.len(),
        received.iter().map(Vec::len).collect::<Vec<_>>()
    );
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

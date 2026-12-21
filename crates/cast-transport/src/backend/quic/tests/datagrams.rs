//! Unreliable messages in datagrams: what is lost is not sent again, and a
//! message that lost no more datagrams than its parity is rebuilt at once.

use std::thread;

use super::slow_link::SlowLink;
use super::{LOCALHOST, ROOMY, SETTLE, accept, connect, pattern, receive_all};
use crate::backend::quic::{Identity, QuicListener};
use crate::{Connection, Delivery};

/// A host and a client connected through a fast link that loses what it is
/// told to, once the connection has found the size of the datagrams the
/// path carries.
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
fn a_message_that_lost_datagrams_is_rebuilt_and_none_is_sent_again() {
    let (mut host, mut client, link) = connected_through_a_lossy_link();
    // Three datagrams of a thousand bytes, whatever the path carries.
    let first = pattern(3_000, 1);
    let second = pattern(3_000, 2);
    // About eighty datagrams.
    let third = pattern(100_000, 3);

    // A message that loses more datagrams than its parity is lost, and
    // nothing is sent again. A connection that has just begun gives one of
    // three datagrams two of parity.
    link.lose(&[0, 1, 2]);
    host.sender.send(Delivery::Unreliable, first).unwrap();
    // One that loses fewer is rebuilt.
    thread::sleep(SETTLE);
    link.lose(&[0]);
    host.sender
        .send(Delivery::Unreliable, second.clone())
        .unwrap();
    // A burst, in a message large enough for parity to cover it.
    thread::sleep(SETTLE);
    link.lose(&[10, 11, 12, 13, 14]);
    host.sender
        .send(Delivery::Unreliable, third.clone())
        .unwrap();
    host.sender.close().unwrap();

    let received = receive_all(&mut client);
    assert!(
        received == [second, third],
        "{} messages arrived, of {:?} bytes",
        received.len(),
        received.iter().map(Vec::len).collect::<Vec<_>>()
    );
}

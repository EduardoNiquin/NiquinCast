//! How a host treats a peer that does not follow the rules of this transport.
//!
//! The peer here is a bare QUIC connection, free to open any stream and to
//! end it any way.

use std::time::Duration;

use super::raw_peer::RawPeer;
use super::{LOCALHOST, ROOMY, accept, message, next, recv};
use crate::backend::quic::config::transport;
use crate::backend::quic::link::{RELIABLE_STREAM, SINGLE_MESSAGE_STREAM};
use crate::backend::quic::{Identity, QuicListener};
use crate::{Connection, ReceiveLimits, TransportError};

/// A host and a raw peer connected to it.
fn host_and_raw_peer() -> (Connection, RawPeer) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();

    let peer = RawPeer::connect(
        listener.local_address(),
        identity.fingerprint(),
        transport(ROOMY),
    );
    (accept(&mut listener), peer)
}

/// A stream carrying one unreliable message.
fn single(message: &[u8]) -> Vec<u8> {
    [&[SINGLE_MESSAGE_STREAM], message].concat()
}

/// Checks that the host drops the peer and names `violation` on both halves.
fn assert_disconnected_for(host: &mut Connection, violation: &str) {
    let received = recv(host);
    assert!(
        matches!(&received, Err(TransportError::Lost(reason)) if reason.contains(violation)),
        "receiving gave {received:?}"
    );
    let sent = host.sender.send(crate::Delivery::Reliable, vec![1]);
    assert!(
        matches!(&sent, Err(TransportError::Lost(reason)) if reason.contains(violation)),
        "sending gave {sent:?}"
    );
}

#[test]
fn a_stream_of_an_unknown_kind_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&[0x7F, 1, 2, 3]);

    assert_disconnected_for(&mut host, "unknown kind");
}

#[test]
fn a_second_reliable_stream_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&[RELIABLE_STREAM]);
    peer.stream(&[RELIABLE_STREAM]);

    assert_disconnected_for(&mut host, "second reliable stream");
}

#[test]
fn a_reliable_message_cut_short_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();
    let announces_ten_bytes = [RELIABLE_STREAM, 10, 0, 0, 0, 1, 2, 3];

    peer.stream(&announces_ten_bytes);

    assert_disconnected_for(&mut host, "cut a reliable message short");
}

#[test]
fn an_abandoned_reliable_stream_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();
    let one_whole_message = [RELIABLE_STREAM, 1, 0, 0, 0, 42];

    let stream = peer.open(&one_whole_message);
    // Once the message is out, the host is inside the stream, waiting for
    // the next one. A stream given up before that would just be ignored.
    assert_eq!(message(&mut host), [42]);
    peer.abandon(stream);

    assert_disconnected_for(&mut host, "abandoned its reliable stream");
}

#[test]
fn unreliable_messages_that_never_complete_are_ignored() {
    let (mut host, peer) = host_and_raw_peer();

    // Nothing at all, not even what the stream carries.
    peer.stream(&[]);
    // Given up half-way, which the unreliable class allows.
    peer.abandon(peer.open(&single(b"half of a mess")));
    peer.stream(&single(b"whole"));

    assert_eq!(message(&mut host), b"whole");
}

#[test]
fn a_peer_that_leaves_without_a_word_is_lost() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&single(b"last words"));
    // What QUIC itself sends for a connection that is simply dropped.
    peer.vanish();

    assert_eq!(message(&mut host), b"last words");
    let ending = recv(&mut host);
    let Err(TransportError::Lost(reason)) = ending else {
        panic!("the connection ended with {ending:?}");
    };
    // And every later call says so again, for the same reason.
    let again = recv(&mut host);
    assert!(
        matches!(&again, Err(TransportError::Lost(repeated)) if *repeated == reason),
        "asked again, the connection ended with {again:?}"
    );
}

#[test]
fn a_client_that_nobody_has_accepted_cannot_have_megabytes_held_for_it() {
    // What a host of this program accepts: small reliable messages only.
    let limits = ReceiveLimits {
        reliable: 64 * 1024,
        unreliable: 0,
        tailroom: 0,
    };
    let identity = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
    // It waits to be accepted, and nobody reads what it sends meanwhile.
    let peer = RawPeer::connect(
        listener.local_address(),
        identity.fingerprint(),
        transport(ROOMY),
    );

    let let_in = peer.send_all_it_can(Duration::from_millis(500));

    // As many messages as may wait to be taken, and the little QUIC allows
    // on top of what it promises. Without a limit it is megabytes.
    assert!(
        let_in <= 2 * 8 * limits.reliable,
        "the host let {let_in} bytes in from a client it had not accepted"
    );
}

#[test]
fn a_peer_that_ended_its_reliable_stream_left_in_an_orderly_way() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&single(b"last words"));
    peer.stream(&[RELIABLE_STREAM]);
    // As when the frame that closes the connection is lost on the way.
    peer.vanish();

    assert_eq!(message(&mut host), b"last words");
    assert_eq!(next(&mut host), None);
}

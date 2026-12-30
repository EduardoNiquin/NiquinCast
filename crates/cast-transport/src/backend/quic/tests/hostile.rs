//! How a host treats a peer that does not follow the rules of this transport.
//!
//! The peer here is a bare QUIC connection, free to open any stream and to
//! end it any way.

use std::time::Duration;

use cast_identity::Identity;

use super::raw_peer::RawPeer;
use super::{LOCALHOST, ROOMY, accept, message, next, recv};
use crate::backend::quic::QuicListener;
use crate::backend::quic::code::{Encoder, Shape};
use crate::backend::quic::config::transport;
use crate::backend::quic::direct::Direct;
use crate::backend::quic::fragment::{BEAT, HEADER_LEN, Request};
use crate::backend::quic::line::RELIABLE_STREAM;
use crate::backend::quic::repair::MOST_KEPT;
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

/// A host that looks for direct paths, and a raw peer that said it would
/// and asks for none.
fn host_with_ways_and_raw_peer() -> (Connection, RawPeer) {
    let identity = Identity::generate().unwrap();
    let nowhere = Direct::within_this_machine(Vec::new(), 0);
    let mut listener =
        QuicListener::bind_with_direct_paths(LOCALHOST, &identity, ROOMY, nowhere, |_| true)
            .unwrap();

    let peer = RawPeer::connect_and_ask_for_no_path(
        listener.local_address(),
        identity.fingerprint(),
        transport(ROOMY),
    );
    (accept(&mut listener), peer)
}

/// Reliable message `number`, as it goes over a connection that may move.
fn numbered(number: u64, message: &[u8]) -> Vec<u8> {
    let len = u32::try_from(message.len()).unwrap();
    [&len.to_le_bytes()[..], &number.to_le_bytes(), message].concat()
}

/// A beat that says that its sender took `taken` reliable messages.
fn beat(taken: u64) -> Vec<u8> {
    let (number, over) = (0_u32.to_le_bytes(), 0_u32.to_le_bytes());
    [&[BEAT][..], &number, &taken.to_le_bytes(), &over].concat()
}

/// The datagrams of unreliable message `number`, cut as a sender of this
/// transport cuts it into datagrams of 1,200 bytes, without parity.
fn datagrams(number: u32, message: &[u8]) -> Vec<Vec<u8>> {
    let shape = Shape::cut(message.len(), 1_200 - HEADER_LEN, |_| 0).unwrap();
    let datagrams = Encoder::default().fragments(number, message, shape);
    datagrams.iter().map(|datagram| datagram.to_vec()).collect()
}

/// Sends unreliable message `number` whole, as a peer of this transport
/// would.
fn send_whole(peer: &RawPeer, number: u32, message: &[u8]) {
    for datagram in datagrams(number, message) {
        peer.datagram(&datagram);
    }
}

/// Checks that the host drops the peer and names `violation` on both halves.
fn assert_disconnected_for(host: &mut Connection, violation: &str) {
    let received = recv(host);
    assert!(
        matches!(&received, Err(TransportError::BrokenRules(rule)) if rule.contains(violation)),
        "receiving gave {received:?}"
    );
    let sent = host.sender.send(crate::Delivery::Reliable, vec![1]);
    assert!(
        matches!(&sent, Err(TransportError::BrokenRules(rule)) if rule.contains(violation)),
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

    // One stream may be open at a time: the first one ends, which frees
    // its place, but it was the reliable stream all the same.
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

    // Many messages short of their last datagram, which the unreliable
    // class allows, then one that is whole.
    for number in 0..200 {
        let first = datagrams(number, &[7; 2_000]).swap_remove(0);
        peer.datagram(&first);
    }
    send_whole(&peer, 200, b"whole");

    assert_eq!(message(&mut host), b"whole");
}

#[test]
fn a_datagram_that_is_no_fragment_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();

    peer.datagram(b"no header");

    assert_disconnected_for(&mut host, "no fragment of a message");
}

#[test]
fn fragments_of_one_message_that_disagree_disconnect_the_peer() {
    let (mut host, peer) = host_and_raw_peer();
    let first = datagrams(0, &[1; 2_000]).swap_remove(0);
    let another = datagrams(0, &[1; 3_000]).swap_remove(1);

    peer.datagram(&first);
    peer.datagram(&another);

    assert_disconnected_for(&mut host, "disagree");
}

#[test]
fn a_stream_that_ends_before_saying_what_it_carries_frees_its_place() {
    let (mut host, peer) = host_and_raw_peer();

    // The one stream there may be, ended: the peer may open another.
    peer.stream(&[]);
    peer.stream(&[RELIABLE_STREAM, 1, 0, 0, 0, 42]);

    assert_eq!(message(&mut host), [42]);
}

#[test]
fn a_peer_that_leaves_without_a_word_is_lost() {
    let (mut host, peer) = host_and_raw_peer();

    send_whole(&peer, 0, b"last words");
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
fn what_a_peer_says_when_it_leaves_is_told_in_plain_characters_alone() {
    let (mut host, peer) = host_and_raw_peer();

    peer.leaves_saying("bye\x1b[2J\u{9b}\0\r\nforged \u{202e}line".as_bytes());

    let ending = recv(&mut host);
    let Err(TransportError::Lost(reason)) = ending else {
        panic!("the connection ended with {ending:?}");
    };
    assert!(
        reason.contains(r"bye\u{1b}[2J\u{9b}\u{0}\u{d}\u{a}forged \u{202e}line"),
        "{reason}"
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

    send_whole(&peer, 0, b"last words");
    peer.stream(&[RELIABLE_STREAM]);
    // As when the frame that closes the connection is lost on the way.
    peer.vanish();

    assert_eq!(message(&mut host), b"last words");
    assert_eq!(next(&mut host), None);
}

#[test]
fn a_request_for_a_message_never_sent_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();
    let request = Request {
        message: 0,
        places: vec![0],
    };

    peer.datagram(&request.datagram());

    assert_disconnected_for(&mut host, "never sent");
}

#[test]
fn a_request_that_does_not_add_up_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();
    host.sender
        .send(crate::Delivery::Unreliable, vec![1; 100])
        .unwrap();
    let request = Request {
        message: 0,
        places: vec![0],
    };

    // One byte short of the place it names.
    let datagram = request.datagram();
    peer.datagram(&datagram[..datagram.len() - 1]);

    assert_disconnected_for(&mut host, "no fragment of a message");
}

#[test]
fn a_request_for_a_message_no_longer_kept_costs_nothing() {
    let (mut host, peer) = host_and_raw_peer();
    for _ in 0..=MOST_KEPT {
        host.sender
            .send(crate::Delivery::Unreliable, vec![1; 100])
            .unwrap();
    }
    let request = Request {
        message: 0,
        places: vec![0],
    };

    peer.datagram(&request.datagram());
    peer.stream(&[RELIABLE_STREAM, 1, 0, 0, 0, 42]);

    // The connection goes on, after both.
    assert_eq!(message(&mut host), [42]);
    let after = host.receiver.recv(Duration::from_millis(300));
    assert!(
        matches!(after, Ok(crate::Received::TimedOut)),
        "receiving gave {after:?}"
    );
}

#[test]
fn a_reliable_message_that_comes_again_is_taken_once() {
    let (mut host, peer) = host_with_ways_and_raw_peer();
    let first = numbered(0, b"first");

    let sent = [
        &[RELIABLE_STREAM][..],
        &first,
        &first,
        &numbered(1, b"second"),
    ]
    .concat();
    let _open = peer.open(&sent);

    assert_eq!(next(&mut host), Some(b"first".to_vec()));
    assert_eq!(next(&mut host), Some(b"second".to_vec()));
}

#[test]
fn a_reliable_message_left_out_disconnects_the_peer() {
    let (mut host, peer) = host_with_ways_and_raw_peer();

    let sent = [&[RELIABLE_STREAM][..], &numbered(1, b"second")].concat();
    let _open = peer.open(&sent);

    assert_disconnected_for(&mut host, "left out a reliable message");
}

#[test]
fn a_beat_that_takes_what_was_never_sent_disconnects_the_peer() {
    let (mut host, peer) = host_with_ways_and_raw_peer();

    peer.datagram(&beat(1));

    assert_disconnected_for(&mut host, "took a message never sent");
}

#[test]
fn a_beat_of_another_length_disconnects_the_peer() {
    let (mut host, peer) = host_with_ways_and_raw_peer();
    let mut long = beat(0);
    long.push(0);

    peer.datagram(&long);

    assert_disconnected_for(&mut host, "malformed beat");
}

#[test]
fn a_beat_over_a_connection_that_has_one_way_disconnects_the_peer() {
    let (mut host, peer) = host_and_raw_peer();

    peer.datagram(&beat(0));

    assert_disconnected_for(&mut host, "no fragment of a message");
}

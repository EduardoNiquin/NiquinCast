//! How a host treats a peer that does not follow the rules of this transport.
//!
//! The peer here is a bare QUIC connection, free to open any stream and to
//! end it any way.

use std::net::SocketAddr;

use quinn::{SendStream, VarInt};
use tokio::runtime::Runtime;

use super::LOCALHOST;
use crate::backend::quic::link::{RELIABLE_STREAM, SINGLE_MESSAGE_STREAM};
use crate::backend::quic::{Identity, QuicListener, SERVER_NAME, tls};
use crate::{Connection, TransportError};

/// A client that speaks QUIC but none of this transport's rules.
struct RawPeer {
    runtime: Runtime,
    connection: quinn::Connection,
    /// Kept so the connection stays up until the peer is dropped.
    endpoint: quinn::Endpoint,
}

impl RawPeer {
    /// Opens a stream and writes `bytes` on it.
    fn open(&self, bytes: &[u8]) -> SendStream {
        self.runtime.block_on(async {
            let mut stream = self.connection.open_uni().await.unwrap();
            stream.write_all(bytes).await.unwrap();
            stream
        })
    }

    /// Sends a stream that holds `bytes` and nothing else.
    fn stream(&self, bytes: &[u8]) {
        let mut stream = self.open(bytes);
        stream.finish().unwrap();
        // Until the host has all of it, so that streams arrive in order.
        let _ = self.runtime.block_on(stream.stopped());
    }

    /// Gives up `stream` half-way.
    fn abandon(&self, mut stream: SendStream) {
        let _context = self.runtime.enter();
        stream.reset(VarInt::from_u32(0)).unwrap();
    }

    /// Leaves the way a dropped connection does: with no code and no reason.
    fn vanish(self) {
        self.connection.close(VarInt::from_u32(0), b"");
        self.runtime.block_on(self.endpoint.wait_idle());
    }
}

/// A host and a raw peer connected to it.
fn host_and_raw_peer() -> (Connection, RawPeer) {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity).unwrap();
    let (config, _refused) = tls::client(identity.fingerprint()).unwrap();

    // With a thread of its own, so that what the peer does keeps travelling
    // after the call that did it has returned.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (endpoint, connection) = runtime.block_on(async {
        let any_port = SocketAddr::from(([0, 0, 0, 0], 0));
        let endpoint = quinn::Endpoint::client(any_port).unwrap();
        let connecting = endpoint.connect_with(config, listener.local_address(), SERVER_NAME);
        let connection = connecting.unwrap().await.unwrap();
        (endpoint, connection)
    });

    let peer = RawPeer {
        runtime,
        connection,
        endpoint,
    };
    (listener.accept().unwrap(), peer)
}

/// A stream carrying one unreliable message.
fn single(message: &[u8]) -> Vec<u8> {
    [&[SINGLE_MESSAGE_STREAM], message].concat()
}

/// Checks that the host drops the peer and names `violation` on both halves.
fn assert_disconnected_for(host: &mut Connection, violation: &str) {
    let received = host.receiver.recv();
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
    assert_eq!(host.receiver.recv().unwrap().unwrap(), [42]);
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

    assert_eq!(host.receiver.recv().unwrap().unwrap(), b"whole");
}

#[test]
fn a_peer_that_leaves_without_a_word_is_lost() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&single(b"last words"));
    // What QUIC itself sends for a connection that is simply dropped.
    peer.vanish();

    assert_eq!(host.receiver.recv().unwrap().unwrap(), b"last words");
    let ending = host.receiver.recv();
    assert!(
        matches!(ending, Err(TransportError::Lost(_))),
        "the connection ended with {ending:?}"
    );
}

#[test]
fn a_peer_that_ended_its_reliable_stream_left_in_an_orderly_way() {
    let (mut host, peer) = host_and_raw_peer();

    peer.stream(&single(b"last words"));
    peer.stream(&[RELIABLE_STREAM]);
    // As when the frame that closes the connection is lost on the way.
    peer.vanish();

    assert_eq!(host.receiver.recv().unwrap().unwrap(), b"last words");
    assert_eq!(host.receiver.recv().unwrap(), None);
}

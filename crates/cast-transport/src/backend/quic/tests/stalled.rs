//! How a host treats a peer that keeps its connection alive but stops
//! taking or acknowledging what it is sent.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_identity::Identity;
use quinn::{TransportConfig, VarInt};

use super::raw_peer::RawPeer;
use super::slow_link::SlowLink;
use super::{LOCALHOST, ROOMY, SLOW_LINK_SPEED, accept, connect, pattern, receive_all, recv};
use crate::backend::quic::QuicListener;
use crate::testing::{PATIENCE, bounded};
use crate::{Connection, Delivery, Listener, TransportError};

/// How long the host of these tests lets a peer stall. Far less than the
/// silence after which a peer is gone, so the two cannot be confused.
const IMPATIENCE: Duration = Duration::from_secs(1);

/// Listens as a host that gives up on a stalled peer after [`IMPATIENCE`].
fn impatient_listener() -> (QuicListener, Identity) {
    let identity = Identity::generate().unwrap();
    let listener =
        QuicListener::bind_with_stall_timeout(LOCALHOST, &identity, ROOMY, IMPATIENCE).unwrap();
    (listener, identity)
}

/// An impatient host and a raw peer that runs QUIC as `transport` says.
fn impatient_host_and_peer(transport: TransportConfig) -> (Connection, RawPeer) {
    let (mut listener, identity) = impatient_listener();
    let peer = RawPeer::connect(
        listener.local_address(),
        identity.fingerprint(),
        Arc::new(transport),
    );
    (accept(&mut listener), peer)
}

/// Checks that `outcome` is the error of a peer given up on for `reason`,
/// and that the receiving half of `host` says the same.
fn assert_given_up(outcome: &Result<(), TransportError>, host: &mut Connection, reason: &str) {
    assert!(
        matches!(outcome, Err(TransportError::Lost(said)) if said.contains(reason)),
        "the wait ended with {outcome:?}"
    );
    let received = recv(host);
    assert!(
        matches!(&received, Err(TransportError::Lost(said)) if said.contains(reason)),
        "receiving gave {received:?}"
    );
}

// Unreliable messages travel in datagrams, which need no stream and no
// room in one: a peer can only stall them by acknowledging nothing.

#[test]
fn a_peer_that_lets_no_stream_open_is_given_up_on() {
    let mut transport = TransportConfig::default();
    transport.max_concurrent_uni_streams(VarInt::from_u32(0));
    let (mut host, _peer) = impatient_host_and_peer(transport);

    let (outcome, waited, mut host) = bounded(move || {
        let started = Instant::now();
        let outcome = host.sender.send(Delivery::Reliable, vec![1]);
        (outcome, started.elapsed(), host)
    });

    assert_given_up(&outcome, &mut host, "stopped taking data");
    assert!(waited >= IMPATIENCE, "gave up after {waited:?}");
}

#[test]
fn a_peer_that_takes_none_of_a_message_is_given_up_on() {
    // Room for the start of a message, which the peer then never reads.
    let mut transport = TransportConfig::default();
    transport.stream_receive_window(VarInt::from_u32(1_000));
    let (mut host, _peer) = impatient_host_and_peer(transport);

    let (outcome, waited, mut host) = bounded(move || {
        let started = Instant::now();
        let outcome = host.sender.send(Delivery::Reliable, vec![1; 50_000]);
        (outcome, started.elapsed(), host)
    });

    assert_given_up(&outcome, &mut host, "stopped taking data");
    assert!(waited >= IMPATIENCE, "gave up after {waited:?}");
}

#[test]
fn a_peer_that_acknowledges_nothing_is_given_up_on_by_a_sender_of_unreliable_messages() {
    let (mut listener, identity) = impatient_listener();
    // Fast: this link is here to lose one of its ways, not to be slow.
    let link = SlowLink::to(listener.local_address(), 10_000_000);
    let peer = RawPeer::connect(
        link.address(),
        identity.fingerprint(),
        Arc::new(TransportConfig::default()),
    );
    let mut host = accept(&mut listener);
    peer.keep_talking(Duration::from_millis(50));
    link.stop_carrying_to_clients();

    // More than the congestion window lets out, and the queue holds,
    // until a send has to wait for room.
    let (outcome, waited, mut host) = bounded(move || {
        let started = Instant::now();
        let outcome = loop {
            if let Err(failure) = host.sender.send(Delivery::Unreliable, vec![1; 100_000]) {
                break Err(failure);
            }
        };
        (outcome, started.elapsed(), host)
    });

    assert_given_up(&outcome, &mut host, "stopped acknowledging data");
    assert!(waited >= IMPATIENCE, "gave up after {waited:?}");
}

#[test]
fn a_peer_that_takes_a_message_slowly_is_waited_for() {
    const MESSAGE_LEN: usize = 68_000;
    const WINDOW: u32 = 8_000;
    // Bytes the peer takes at a time, and how often: three seconds for the
    // part of the message that does not fit in the window.
    const PACE: usize = 1_000;
    const INTERVAL: Duration = Duration::from_millis(50);

    let mut transport = TransportConfig::default();
    transport.stream_receive_window(VarInt::from_u32(WINDOW));
    let (mut host, peer) = impatient_host_and_peer(transport);

    let sending = std::thread::spawn(move || {
        let started = Instant::now();
        let sent = host.sender.send(Delivery::Reliable, vec![1; MESSAGE_LEN]);
        // The host goes back with the result: dropping it here would cut
        // off what the peer has not taken yet.
        (sent, started.elapsed(), host)
    });
    // The message, its length and the byte that says what the stream
    // carries.
    let len = MESSAGE_LEN + 4 + 1;
    let taken = bounded(move || peer.take_a_stream_slowly(len, PACE, INTERVAL));

    let (sent, waited, _host) = sending.join().unwrap();
    assert!(sent.is_ok(), "sending gave {sent:?}");
    assert_eq!(taken, len);
    assert!(
        waited > 2 * IMPATIENCE,
        "the send took {waited:?}: the peer was not slow enough to tell"
    );
}

#[test]
fn a_peer_that_stops_acknowledging_is_given_up_on_at_the_close() {
    let (mut listener, identity) = impatient_listener();
    // Fast: this link is here to lose one of its ways, not to be slow.
    let link = SlowLink::to(listener.local_address(), 10_000_000);
    let peer = RawPeer::connect(
        link.address(),
        identity.fingerprint(),
        Arc::new(TransportConfig::default()),
    );
    let mut host = accept(&mut listener);

    // The peer goes on talking, so the connection is never silent, but
    // nothing the host sends reaches it any more.
    peer.keep_talking(Duration::from_millis(50));
    link.stop_carrying_to_clients();
    host.sender
        .send(Delivery::Unreliable, vec![1; 10_000])
        .unwrap();

    let (outcome, mut host) = bounded(move || {
        let outcome = host.sender.close();
        (outcome, host)
    });

    assert_given_up(&outcome, &mut host, "stopped acknowledging data");
}

#[test]
fn a_delivery_that_takes_long_is_waited_for_at_the_close() {
    // Three seconds of the link, several times what a stalled peer gets.
    const MESSAGE_LEN: usize = 3 * SLOW_LINK_SPEED as usize;

    let (mut listener, identity) = impatient_listener();
    let link = SlowLink::to(listener.local_address(), SLOW_LINK_SPEED);
    let mut client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    let mut host = accept(&mut listener);
    let sent = pattern(MESSAGE_LEN, 7);

    let closing = std::thread::spawn({
        let message = sent.clone();
        move || {
            host.sender.send(Delivery::Unreliable, message).unwrap();
            let started = Instant::now();
            (host.sender.close(), started.elapsed())
        }
    });
    let received = receive_all(&mut client);

    let (closed, waited) = closing.join().unwrap();
    assert!(closed.is_ok(), "closing gave {closed:?}");
    assert_eq!(received, [sent]);
    assert!(
        waited > 2 * IMPATIENCE,
        "the close took {waited:?}: the link was not slow enough to tell"
    );
}

#[test]
fn a_peer_that_takes_a_message_slowly_is_hung_up_on_from_another_thread() {
    // A byte every tenth of a second: hours for the message, and never still.
    const INTERVAL: Duration = Duration::from_millis(100);
    let mut transport = TransportConfig::default();
    transport.stream_receive_window(VarInt::from_u32(8));
    let (mut listener, identity) = impatient_listener();
    let peer = RawPeer::connect(
        listener.local_address(),
        identity.fingerprint(),
        Arc::new(transport),
    );
    let accepted = listener.accept(PATIENCE).expect("no client arrived");
    let Connection { mut sender, .. } = accepted.connection;
    let taking = thread::spawn(move || peer.take_a_stream_slowly(usize::MAX, 1, INTERVAL));
    let sending = thread::spawn(move || {
        let sent = sender.send(Delivery::Reliable, vec![1; 50_000]);
        (sent, sender.close())
    });
    thread::sleep(2 * IMPATIENCE);
    assert!(!sending.is_finished(), "the peer was not slow enough");

    let hung_up = Instant::now();
    accepted.hang_up.hang_up();

    let (sent, after) = bounded(move || sending.join().unwrap());
    let took = hung_up.elapsed();
    for outcome in [sent, after] {
        assert!(
            matches!(outcome, Err(TransportError::Lost(_))),
            "got {outcome:?}"
        );
    }
    assert!(took < IMPATIENCE, "it took {took:?}");
    bounded(move || taking.join().unwrap());
}

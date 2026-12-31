//! Checks of the QUIC transport over the loopback interface.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

mod arriving;
mod capacity;
mod datagrams;
mod hostile;
mod prompt;
mod rate;
mod raw_peer;
mod simulated;
mod slow_link;
mod socket_buffers;
mod stalled;

use cast_identity::{Fingerprint, Identity};

use self::slow_link::SlowLink;
use super::QuicListener;
use super::assembly::{MOST_PARTIAL, MOST_REQUESTS};
use super::config::{
    MAX_ACK_DELAY, MAX_CONCURRENT_STREAMS, MAX_MESSAGE_LEN, PROMPT_QUEUE_CAPACITY,
    RECEIVE_QUEUE_CAPACITY, SEND_QUEUE_CAPACITY, STALL_TIMEOUT, WAITING_FROM_ONE_ADDRESS,
};
use super::fragment::{FRAGMENT, HEADER_LEN, MOST_ASKED, PROMPT, REQUEST};
use super::line::{CLOSE_ABORTED, CLOSE_DONE, CLOSE_VIOLATION, RELIABLE_STREAM};
use super::repair::{KEPT_BYTES, MOST_KEPT};
use crate::testing::{PATIENCE, bounded};
use crate::{Connection, Delivery, Listener, ReceiveLimits, Received, TransportError};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Connects to the host at `address`, as a client of this crate does that
/// the host has never seen.
fn connect(
    address: SocketAddr,
    host: Fingerprint,
    limits: ReceiveLimits,
) -> Result<Connection, TransportError> {
    let identity = Identity::generate().unwrap();
    super::connect([address], host, &identity, limits)
}

/// Room for any message this transport sends.
const ROOMY: ReceiveLimits = ReceiveLimits {
    reliable: MAX_MESSAGE_LEN,
    unreliable: MAX_MESSAGE_LEN,
    tailroom: 0,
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

/// Time for a host to act on what a client just did, where a test has no
/// way of seeing that it has. Far longer than a packet takes on the
/// loopback interface.
const SETTLE: Duration = Duration::from_millis(500);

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
    let accepted = listener.accept(PATIENCE);
    accepted.expect("no client arrived").connection
}

/// Waits for what `connection` receives next.
fn recv(connection: &mut Connection) -> Result<Received, TransportError> {
    connection.receiver.recv(PATIENCE)
}

/// The next message `connection` receives, or `None` at its orderly end.
fn next(connection: &mut Connection) -> Option<Vec<u8>> {
    match recv(connection) {
        Ok(Received::Message(message, _)) => Some(message),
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
fn either_side_can_be_hung_up_on_by_what_its_sender_gives() {
    for of_the_host in [true, false] {
        let (mut host, mut client) = connected();
        let one = if of_the_host { &host } else { &client };

        one.sender.hang_up().hang_up();

        for end in [&mut host, &mut client] {
            let received = recv(end);
            assert!(
                matches!(received, Err(TransportError::Lost(_))),
                "{received:?}"
            );
        }
    }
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
        matches!(&taken, Some(Ok(Received::Message(message, _))) if message == &[7]),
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

    assert!(nobody.is_none(), "a client arrived from nowhere");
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
fn a_message_arrived_when_it_came_however_late_it_is_taken() {
    const LATE: Duration = Duration::from_millis(200);
    let (mut host, mut client) = connected();
    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        let sent = Instant::now();
        host.sender.send(delivery, vec![7]).unwrap();

        std::thread::sleep(LATE);
        let taken = Instant::now();
        let Ok(Received::Message(_, arrived)) = recv(&mut client) else {
            panic!("the message did not arrive");
        };

        // Long before it was taken: the two ends are in one process.
        assert!(sent <= arrived, "{delivery:?}");
        assert!(arrived + LATE / 2 <= taken, "{delivery:?}");
    }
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
    let Connection {
        sender, receiver, ..
    } = host;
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
fn a_host_is_told_which_identity_each_client_proved() {
    let host = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &host, ROOMY).unwrap();
    let address = [listener.local_address()];
    let [first, second] = [(); 2].map(|()| Identity::generate().unwrap());

    // The first one comes back: it is known again.
    for client in [&first, &second, &first] {
        let _connection = super::connect(address, host.fingerprint(), client, ROOMY).unwrap();

        let accepted = listener.accept(PATIENCE).expect("no client arrived");

        assert_eq!(accepted.client, client.fingerprint());
    }
}

#[test]
fn a_host_with_another_identity_is_refused() {
    let actual = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &actual, ROOMY).unwrap();
    let expected = Identity::generate().unwrap().fingerprint();

    let outcome = connect(listener.local_address(), expected, ROOMY);

    // The failure names both identities, so the user can tell what happened.
    let Err(failure @ TransportError::AnotherHost { .. }) = outcome else {
        panic!("connecting gave {outcome:?}");
    };
    let reason = failure.to_string();
    assert!(
        reason.contains(&actual.fingerprint().to_string())
            && reason.contains(&expected.to_string()),
        "unhelpful reason: {reason}"
    );
}

#[test]
fn a_client_that_knows_no_host_yet_learns_which_identity_answered() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let own = Identity::generate().unwrap();

    let met = super::meet([listener.local_address()], &own, ROOMY);

    let (mut client, proved) = met.unwrap();
    assert_eq!(proved, identity.fingerprint());
    let mut accepted = listener.accept(PATIENCE).expect("no client arrived");
    assert_eq!(accepted.client, own.fingerprint());
    let sender = &mut client.sender;
    sender.send(Delivery::Reliable, b"hello".to_vec()).unwrap();
    assert_eq!(message(&mut accepted.connection), b"hello");
}

#[test]
fn connecting_to_an_address_where_nobody_listens_fails() {
    // A socket that takes what it is sent and never answers. It is kept
    // for the whole test, so that nothing else can come to listen there.
    let silent = std::net::UdpSocket::bind(LOCALHOST).unwrap();
    let address = silent.local_addr().unwrap();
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
        tailroom: 0,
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
        tailroom: 0,
    };
    for (delivery, len) in [(Delivery::Reliable, 1_001), (Delivery::Unreliable, 2_001)] {
        // Only the host has the low limits, so the client sends without
        // objection. The stream of a reliable message holds no more than
        // the largest one the host accepts: the client may hear that it
        // was disconnected before the rest of a larger one has left.
        let (mut host, mut client) = connected_to_a_host_accepting(limits);

        let _ = client.sender.send(delivery, vec![0; len]);

        let at_host = recv(&mut host);
        assert!(
            matches!(&at_host, Err(TransportError::BrokenRules(rule)) if rule.contains("size limit")),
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
        tailroom: 0,
    };
    let (mut host, mut client) = connected_to_a_host_accepting(limits);

    client.sender.send(Delivery::Reliable, vec![7]).unwrap();
    assert_eq!(message(&mut host), [7]);
    client.sender.send(Delivery::Unreliable, vec![7]).unwrap();

    let at_host = recv(&mut host);
    assert!(
        matches!(&at_host, Err(TransportError::BrokenRules(rule)) if rule.contains("size limit")),
        "the host received {at_host:?}"
    );
}

#[test]
fn a_side_that_accepts_nothing_of_a_class_does_not_take_an_empty_message_either() {
    let no_unreliable = ReceiveLimits {
        reliable: 1_000,
        unreliable: 0,
        tailroom: 0,
    };
    let no_reliable = ReceiveLimits {
        reliable: 0,
        unreliable: 1_000,
        tailroom: 0,
    };
    for (limits, refused) in [
        (no_unreliable, Delivery::Unreliable),
        (no_reliable, Delivery::Reliable),
    ] {
        let (mut host, mut client) = connected_to_a_host_accepting(limits);

        // The host may refuse the message before the client is done
        // sending it. The client then learns why at once.
        match client.sender.send(refused, Vec::new()) {
            Ok(()) => {}
            Err(TransportError::Lost(reason)) if reason.contains("size limit") => {}
            Err(other) => panic!("sending a message as {refused:?} failed with {other:?}"),
        }

        let at_host = recv(&mut host);
        assert!(
            matches!(&at_host, Err(TransportError::BrokenRules(rule)) if rule.contains("size limit")),
            "the host received {at_host:?} of a message sent as {refused:?}"
        );
    }
}

#[test]
fn a_message_comes_with_the_room_after_it_that_the_limits_ask_for() {
    const TAILROOM: usize = 64;
    let limits = ReceiveLimits {
        tailroom: TAILROOM,
        ..ROOMY
    };
    let (mut host, mut client) = connected_to_a_host_accepting(limits);

    for delivery in [Delivery::Reliable, Delivery::Unreliable] {
        for len in [0, 1, 100_000] {
            let sent = pattern(len, 3);
            client.sender.send(delivery, sent.clone()).unwrap();

            let received = message(&mut host);

            assert!(received == sent, "a message of {len} bytes changed");
            let room = received.capacity() - received.len();
            assert!(
                room >= TAILROOM,
                "a {delivery:?} message of {len} bytes came with {room} bytes of room"
            );
        }
    }
}

#[test]
fn a_message_the_receiver_accepts_is_sent_whole_while_the_receiver_takes_nothing() {
    let (mut host, mut client) = connected();
    // Enough to fill what waits for the host, which takes nothing yet: the
    // next message has to wait in its stream.
    let waiting: Vec<Vec<u8>> = (0..2 * RECEIVE_QUEUE_CAPACITY)
        .map(|seed| pattern(10, u8::try_from(seed).unwrap()))
        .collect();
    for message in &waiting {
        client
            .sender
            .send(Delivery::Unreliable, message.clone())
            .unwrap();
    }
    thread::sleep(SETTLE);
    // More than QUIC lets a stream hold by default, 1.25 MB.
    let large = pattern(3 * 1024 * 1024, 0xA5);

    let (sent, _client) = bounded({
        let large = large.clone();
        move || (client.sender.send(Delivery::Unreliable, large), client)
    });

    assert!(sent.is_ok(), "sending gave {sent:?}");
    let mut received: Vec<Vec<u8>> = (0..=waiting.len()).map(|_| message(&mut host)).collect();
    let mut expected = waiting;
    expected.push(large);
    received.sort();
    expected.sort();
    assert!(received == expected, "the messages changed on the way");
}

#[test]
fn a_connection_dropped_by_this_side_did_not_end_in_order() {
    let (host, _client) = connected();
    let Connection {
        sender,
        mut receiver,
        ..
    } = host;

    // Dropped, not closed: the peer is told that the connection is lost,
    // and the half of this side that still lives is told no less.
    drop(sender);

    let ending = receiver.recv(PATIENCE);
    assert!(
        matches!(&ending, Err(TransportError::Lost(reason)) if reason.contains("dropped")),
        "the connection ended with {ending:?}"
    );
}

#[test]
fn a_connection_closed_by_this_side_ended_in_order() {
    let (mut host, _client) = connected();

    host.sender.close().unwrap();

    assert_eq!(next(&mut host), None);
}

#[test]
fn a_client_that_left_while_it_waited_is_not_accepted() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let leaving = connect(address, identity.fingerprint(), ROOMY).unwrap();
    let mut patient = connect(address, identity.fingerprint(), ROOMY).unwrap();
    patient
        .sender
        .send(Delivery::Reliable, b"still here".to_vec())
        .unwrap();

    // Nobody arrives after the first client leaves: it is still in the
    // queue, ahead of the other, when the host accepts.
    drop(leaving);
    thread::sleep(SETTLE);

    let mut host = accept(&mut listener);
    assert_eq!(message(&mut host), b"still here");
}

#[test]
fn a_slow_receiver_slows_the_sender_of_reliable_messages_instead_of_losing_them() {
    // What a client of this program accepts of reliable messages.
    let limits = ReceiveLimits {
        reliable: 64 * 1024,
        ..ROOMY
    };
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let mut client = connect(listener.local_address(), identity.fingerprint(), limits).unwrap();
    let mut host = accept(&mut listener);
    let sent: Vec<Vec<u8>> = (0..200).map(|seed| pattern(50_000, seed)).collect();

    let sender = thread::spawn({
        let sent = sent.clone();
        move || {
            for message in sent {
                host.sender.send(Delivery::Reliable, message).unwrap();
            }
            host.sender.close().unwrap();
        }
    });
    // Far more is sent than the queues hold, so the sender has to wait here.
    thread::sleep(Duration::from_millis(200));
    assert!(
        !sender.is_finished(),
        "the sender did not wait for the receiver"
    );

    assert!(receive_all(&mut client) == sent, "messages were lost");
    sender.join().unwrap();
}

#[test]
fn a_slow_receiver_loses_unreliable_messages_instead_of_slowing_the_sender() {
    let (host, mut client) = connected();
    let sent: Vec<Vec<u8>> = (0..50).map(|seed| pattern(50_000, seed)).collect();

    // Sent and closed while the receiver takes nothing: nothing waits for
    // it, so the sender is done first.
    let sender = send_in_background(host, sent.clone());
    bounded(move || sender.join().unwrap());

    // What it holds is bounded, and what it has is whole.
    let received = receive_all(&mut client);
    assert!(
        received.len() < sent.len(),
        "a receiver that took nothing was held all {} messages",
        received.len()
    );
    for message in &received {
        assert!(sent.contains(message), "a message changed on the way");
    }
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
fn a_sender_faster_than_its_connection_congests_it_until_what_it_sent_has_left() {
    let (mut host, _client) = connected();
    assert!(!host.sender.is_congested(), "congested before sending");

    // Faster than the congestion window lets through. The peer reads
    // nothing all along: unreliable messages do not wait for it.
    let mut sent = 0;
    while !host.sender.is_congested() {
        assert!(sent < 1_000, "the connection never became congested");
        host.sender
            .send(Delivery::Unreliable, vec![0; 1_000])
            .unwrap();
        sent += 1;
    }

    assert!(
        eventually(|| !host.sender.is_congested()),
        "still congested once nothing more was sent"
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

/// Checks that `outcome` is what a client gets when the host has no place
/// for it.
fn assert_refused(outcome: &Result<Connection, TransportError>) {
    assert!(
        matches!(outcome, Err(TransportError::Connect(reason)) if reason.contains("refused")),
        "connecting gave {outcome:?}"
    );
}

#[test]
fn clients_wait_their_turn_and_the_excess_is_refused() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    // Nobody accepts yet: the clients connect anyway and wait.
    let mut clients: Vec<Connection> = (0..WAITING_FROM_ONE_ADDRESS)
        .map(|_| connect(address, fingerprint, ROOMY).unwrap())
        .collect();

    // One more than can wait is refused before it gets a connection.
    assert_refused(&connect(address, fingerprint, ROOMY));

    // The others are served in the order they arrived.
    for (number, client) in (0u8..).zip(&mut clients) {
        client
            .sender
            .send(Delivery::Reliable, vec![number])
            .unwrap();
    }
    for number in (0u8..).take(WAITING_FROM_ONE_ADDRESS) {
        let mut host = accept(&mut listener);
        assert_eq!(next(&mut host), Some(vec![number]));
    }
}

#[test]
fn clients_that_arrive_together_get_no_more_places_than_there_are() {
    let identity = Identity::generate().unwrap();
    let listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();

    // A place is taken from the moment a client starts to connect, not from
    // the moment it has connected: these all start before any has finished.
    let arriving: Vec<_> = (0..2 * WAITING_FROM_ONE_ADDRESS)
        .map(|_| thread::spawn(move || connect(address, fingerprint, ROOMY)))
        .collect();
    let outcomes: Vec<_> = arriving
        .into_iter()
        .map(|client| client.join().unwrap())
        .collect();

    let connected = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    assert_eq!(connected, WAITING_FROM_ONE_ADDRESS);
    for outcome in outcomes.iter().filter(|outcome| outcome.is_err()) {
        assert_refused(outcome);
    }
}

#[test]
fn a_client_that_left_frees_its_place_for_another() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();
    let mut clients: Vec<Connection> = (0..WAITING_FROM_ONE_ADDRESS)
        .map(|_| connect(address, fingerprint, ROOMY).unwrap())
        .collect();

    // The first to arrive leaves; the host learns of it a moment later.
    drop(clients.remove(0));
    let mut newcomer = None;
    assert!(
        eventually(|| {
            newcomer = connect(address, fingerprint, ROOMY).ok();
            newcomer.is_some()
        }),
        "the place was never freed"
    );
    clients.extend(newcomer);

    // Those still here are served in the order they arrived.
    for (number, client) in (0u8..).zip(&mut clients) {
        client
            .sender
            .send(Delivery::Reliable, vec![number])
            .unwrap();
    }
    for number in (0u8..).take(WAITING_FROM_ONE_ADDRESS) {
        let mut host = accept(&mut listener);
        assert_eq!(next(&mut host), Some(vec![number]));
    }
}

#[test]
fn a_listener_that_is_dropped_turns_away_who_waits_and_who_arrives() {
    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    let address = listener.local_address();
    let fingerprint = identity.fingerprint();
    let mut served = connect(address, fingerprint, ROOMY).unwrap();
    let mut host = accept(&mut listener);
    let mut waiting = connect(address, fingerprint, ROOMY).unwrap();

    // A client has connected a moment before its host has: without the
    // pause this client could still be connecting, which is another test.
    thread::sleep(SETTLE);
    drop(listener);

    let told = recv(&mut waiting);
    assert!(
        matches!(&told, Err(TransportError::Lost(reason)) if reason.contains("stopped listening")),
        "the client that waited received {told:?}"
    );
    assert_refused(&connect(address, fingerprint, ROOMY));

    // The connection that was accepted is as good as before.
    host.sender.send(Delivery::Reliable, vec![1]).unwrap();
    assert_eq!(message(&mut served), [1]);
    served.sender.send(Delivery::Reliable, vec![2]).unwrap();
    assert_eq!(message(&mut host), [2]);
}

#[test]
fn a_client_still_connecting_when_the_listener_is_dropped_is_turned_away() {
    // So slow that each of the client's packets holds the link for a
    // second: the handshake stays unfinished that long after it began.
    const BYTES_PER_SECOND: u32 = 1_200;

    // With another connection that keeps the socket open after the listener
    // is gone, and without one: then the socket goes with the listener.
    for another_is_served in [true, false] {
        let identity = Identity::generate().unwrap();
        let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
        let fingerprint = identity.fingerprint();
        let _served = another_is_served.then(|| {
            let client = connect(listener.local_address(), fingerprint, ROOMY).unwrap();
            (client, accept(&mut listener))
        });
        let link = SlowLink::to(listener.local_address(), BYTES_PER_SECOND);
        let address = link.address();

        let arriving = thread::spawn(move || {
            let mut client = connect(address, fingerprint, ROOMY)?;
            recv(&mut client)
        });
        // The host has answered twice: it asked the client to prove its
        // address, then began the handshake and held a place for it.
        assert!(
            eventually(|| link.datagrams_from_host().len() >= 2),
            "the handshake never began"
        );
        drop(listener);

        // Told by the host, not left to find out from the silence that
        // follows. QUIC carries the host's words only once a connection is
        // made: before that it says no more than that the host ended it.
        let told = arriving.join().unwrap();
        let reason = match &told {
            Err(TransportError::Lost(reason) | TransportError::Connect(reason)) => reason,
            other => panic!("the client that was connecting got {other:?}"),
        };
        assert!(
            reason.contains("stopped listening") || reason.contains("aborted by peer"),
            "the client that was connecting was told: {reason}"
        );
    }
}

#[test]
fn a_first_packet_is_answered_with_less_than_a_handshake() {
    // A first packet of QUIC is 1200 bytes or more. One that asks the
    // sender to prove its address is a fraction of that.
    const SMALL: usize = 300;

    let identity = Identity::generate().unwrap();
    let mut listener = QuicListener::bind(LOCALHOST, &identity, ROOMY).unwrap();
    // Fast: this link is here to see what crosses it, not to be slow.
    let link = SlowLink::to(listener.local_address(), 10_000_000);

    let _client = connect(link.address(), identity.fingerprint(), ROOMY).unwrap();
    accept(&mut listener);

    let first_answer = link.datagrams_from_host()[0];
    assert!(
        first_answer < SMALL,
        "the host answered an address it had not checked with {first_answer} bytes"
    );
}

#[test]
fn the_numbers_of_the_mapping_are_the_ones_the_protocol_document_gives() {
    // Spelled out, not read from the code under test: a value that changes
    // here has to change in `docs/protocol.md`, with the version it names.
    assert_eq!(super::tls::ALPN, b"niquincast/6");
    assert_eq!(RELIABLE_STREAM, 0x00);
    assert_eq!(
        [CLOSE_DONE, CLOSE_ABORTED, CLOSE_VIOLATION].map(u64::from),
        [1, 2, 3]
    );
    assert_eq!(MAX_MESSAGE_LEN, 64 * 1024 * 1024);
    assert_eq!(MAX_CONCURRENT_STREAMS, 1);
    assert_eq!(STALL_TIMEOUT, Duration::from_secs(10));
    assert_eq!(HEADER_LEN, 15);
    assert_eq!((FRAGMENT, REQUEST, PROMPT), (0x00, 0x01, 0x02));
    assert_eq!(MOST_ASKED, 512);
    assert_eq!(MOST_REQUESTS, 5);
    assert_eq!((MOST_KEPT, KEPT_BYTES), (64, 8 * 1024 * 1024));
    assert_eq!(MOST_PARTIAL, 64);
    assert_eq!(MAX_ACK_DELAY, Duration::from_millis(25));
    assert_eq!((RECEIVE_QUEUE_CAPACITY, SEND_QUEUE_CAPACITY), (8, 8));
    assert_eq!(PROMPT_QUEUE_CAPACITY, 8);
}

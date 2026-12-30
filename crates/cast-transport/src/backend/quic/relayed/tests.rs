use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Instant;

use bytes::Bytes;
use cast_impair::{Conditions, Way, port_of_its_own};
use quinn::AsyncUdpSocket;
use quinn::udp::Transmit;
use tokio::io::DuplexStream;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use super::super::direct::tests::{NOBODY, counted, honest, stun_server_that_says};
use super::*;
use crate::backend::quic::config::INTRODUCED_CLIENTS;
use crate::backend::quic::{Introducer, QuicListener, connect_introduced};
use crate::testing::{PATIENCE, bounded};
use crate::{Accepted, Delivery, HangUp, Introduced, Listener, Received};

const LOCALHOST: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

const LIMITS: ReceiveLimits = ReceiveLimits {
    reliable: 64 * 1024,
    unreliable: 256 * 1024,
    tailroom: 0,
};

/// As much as nothing here needs.
const PLENTY: u64 = 1_000_000_000;

/// Long enough for somebody who is let in to be there.
const A_MOMENT: Duration = Duration::from_millis(300);

/// Somebody who carries datagrams between two ends until this is dropped.
struct Carrier {
    /// Bytes that were carried, both ways.
    carried: Arc<AtomicU64>,
    /// Held by each of the two ways that is in use.
    in_use: Arc<()>,
    runtime: Option<Runtime>,
}

impl Carrier {
    /// The two ends of a relay that lets `rate` bits a second through.
    fn between_two(rate: u64) -> (Self, Relay, Relay) {
        let runtime = Endpoint::runtime().unwrap();
        let bytes = Arc::new(AtomicU64::new(0));
        let in_use = Arc::new(());
        let lane = || {
            let (enter, mut entered) = mpsc::channel::<Bytes>(32);
            let (leave, left) = mpsc::channel(256);
            let bytes = Arc::clone(&bytes);
            let in_use = Arc::clone(&in_use);
            runtime.spawn(async move {
                while let Some(datagram) = entered.recv().await {
                    let len = u64::try_from(datagram.len()).unwrap();
                    bytes.fetch_add(len, Ordering::Relaxed);
                    let _ = leave.try_send(datagram);
                }
                drop(in_use);
            });
            (enter, left)
        };
        let ((to_host, at_host), (to_client, at_client)) = (lane(), lane());
        let end = |outgoing, incoming| Relay {
            outgoing,
            incoming,
            rate,
        };
        let ends = (end(to_client, at_host), end(to_host, at_client));
        let carrier = Self {
            carried: bytes,
            in_use,
            runtime: Some(runtime),
        };
        (carrier, ends.0, ends.1)
    }

    fn carried(&self) -> u64 {
        self.carried.load(Ordering::Relaxed)
    }
}

impl Drop for Carrier {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// A host that is found through somebody, and that knows whoever comes, or
/// nobody.
struct Host {
    listener: QuicListener,
    introducer: Introducer,
    identity: Identity,
}

impl Host {
    fn that(knows: bool, direct: Option<Direct>) -> Self {
        let identity = Identity::generate().unwrap();
        let listener = QuicListener::bind(LOCALHOST, &identity, LIMITS).unwrap();
        let introducer = listener.introducer(&identity, direct, move |_| knows);
        Self {
            introducer: introducer.unwrap(),
            listener,
            identity,
        }
    }

    fn meets(&self, client: Fingerprint, relay: Relay) {
        self.introducer
            .introduce(client, Introduced::<DuplexStream>::Relay(relay));
    }

    fn accepted(&mut self) -> Accepted {
        self.listener.accept(PATIENCE).expect("no client arrived")
    }
}

/// What becomes of `client`, which expects `host` at the other end of `relay`.
fn connected(
    relay: Relay,
    host: Fingerprint,
    client: &Identity,
    direct: Option<&Direct>,
) -> Result<Connection, TransportError> {
    let introduced = Introduced::<DuplexStream>::Relay(relay);
    connect_introduced(introduced, host, client, LIMITS, direct)
}

/// A client and its host with a relay between them.
struct Pair {
    client: Connection,
    host: Connection,
    hang_up: Box<dyn HangUp>,
    carrier: Carrier,
}

impl Pair {
    fn connected(rate: u64, host: Option<Direct>, client: Option<&Direct>) -> Self {
        let mut host = Host::that(true, host);
        let (carrier, at_host, at_client) = Carrier::between_two(rate);
        let who = Identity::generate().unwrap();
        host.meets(who.fingerprint(), at_host);
        let client = connected(at_client, host.identity.fingerprint(), &who, client).unwrap();
        let accepted = host.accepted();
        assert_eq!(accepted.client, who.fingerprint());
        Self {
            client,
            host: accepted.connection,
            hang_up: accepted.hang_up,
            carrier,
        }
    }

    /// Two that find no direct path: nobody is where the client is told that
    /// it is seen.
    fn kept_apart(rate: u64) -> Self {
        let nowhere = Direct::within_this_machine(vec![stun_server_that_says(|_| NOBODY)], 0);
        Self::connected(rate, Some(honest()), Some(&nowhere))
    }

    /// Two that find a direct path which takes `delay` each way, and the
    /// link it goes by.
    fn beside_a_path(delay: Duration) -> (Self, cast_impair::Relay) {
        let kept = port_of_its_own().unwrap();
        let conditions = Conditions {
            bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
            delay,
            queue_bytes: 1024 * 1024,
            loss: None,
        };
        let path = cast_impair::Relay::start(LOCALHOST, kept, conditions).unwrap();
        let ends = [path.address(), path.address_of_the_client().unwrap()];
        let [SocketAddr::V4(to_host), SocketAddr::V4(to_client)] = ends else {
            unreachable!("both are on IPv4");
        };
        // The link leads to the end that the host keeps, and to no other.
        let of_the_host = stun_server_that_says(move |end| {
            if end.port() == kept.port() {
                to_host
            } else {
                NOBODY
            }
        });
        let of_the_host = Direct::within_this_machine(vec![of_the_host], kept.port());
        let of_the_client = stun_server_that_says(move |_| to_client);
        let of_the_client = Direct::within_this_machine(vec![of_the_client], 0);
        (
            Self::connected(PLENTY, Some(of_the_host), Some(&of_the_client)),
            path,
        )
    }

    /// Whether both sides say that they go by the relay, or do not.
    fn is_relayed(&self) -> Option<bool> {
        let [client, host] = [&self.client, &self.host].map(|end| end.route.is_relayed());
        (client == host).then_some(client)
    }

    /// Says a word each way, which arrives.
    fn talks(&mut self) {
        says(&mut self.client, &mut self.host);
        says(&mut self.host, &mut self.client);
    }
}

fn says(from: &mut Connection, to: &mut Connection) {
    let word = b"a word".to_vec();
    from.sender.send(Delivery::Reliable, word.clone()).unwrap();
    let heard = to.receiver.recv(PATIENCE);
    assert!(
        matches!(&heard, Ok(Received::Message(heard, _)) if *heard == word),
        "{heard:?}"
    );
}

fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn two_that_nothing_but_a_relay_joins_are_connected_through_it_and_say_so() {
    let mut pair = Pair::kept_apart(PLENTY);

    pair.talks();
    // Longer than the first search takes, which finds nothing.
    thread::sleep(Duration::from_millis(1_500));
    pair.talks();

    assert_eq!(pair.is_relayed(), Some(true));
    pair.client.sender.close().unwrap();
    assert!(matches!(
        pair.host.receiver.recv(PATIENCE),
        Ok(Received::Ended)
    ));
}

#[test]
fn a_side_that_looks_for_no_path_asks_nobody_and_the_stream_stays_with_the_relay() {
    let (looks, asked) = counted();
    let looks = Some(looks);
    for (host, client, told) in [
        (None, looks.clone(), [true, false]),
        (looks.clone(), None, [false, true]),
        (None, None, [false, false]),
    ] {
        let mut pair = Pair::connected(PLENTY, host, client.as_ref());

        pair.talks();
        // Longer than it takes to find the path that there is.
        thread::sleep(Duration::from_millis(500));
        pair.talks();

        assert_eq!(pair.is_relayed(), Some(true));
        let going = [&pair.client, &pair.host].map(|end| end.route.now());
        assert_eq!(going.map(|going| going.is_path_declined), told);
        assert_eq!(asked.load(Ordering::Relaxed), 0, "somebody was asked");
    }

    // Where both look, the first thing they do is to ask.
    let _pair = Pair::connected(PLENTY, looks.clone(), looks.as_ref());
    assert!(eventually(|| asked.load(Ordering::Relaxed) > 0));
}

#[test]
fn a_connection_leaves_the_relay_for_a_direct_path_and_comes_back_when_that_dies() {
    let (mut pair, path) = Pair::beside_a_path(Duration::from_millis(2));
    pair.talks();

    assert!(eventually(|| pair.is_relayed() == Some(false)), "it stays");
    pair.talks();
    assert!(!pair.host.sender.was_interrupted());

    for way in [Way::ToHost, Way::ToClient] {
        path.cut(way);
    }
    assert!(eventually(|| pair.is_relayed() == Some(true)), "it is gone");
    assert!(pair.host.sender.was_interrupted());
    pair.talks();

    for way in [Way::ToHost, Way::ToClient] {
        path.mend(way);
    }
    assert!(eventually(|| pair.is_relayed() == Some(false)), "it stays");
    pair.talks();
}

#[test]
fn a_direct_path_that_takes_a_little_longer_than_the_relay_is_worth_it_and_a_long_one_is_not() {
    let (pair, _path) = Pair::beside_a_path(Duration::from_millis(5));
    assert!(eventually(|| pair.is_relayed() == Some(false)), "it stays");

    let (pair, path) = Pair::beside_a_path(Duration::from_millis(60));
    // It was looked at, and answered.
    assert!(eventually(|| path.totals().to_client.forwarded > 5));
    thread::sleep(Duration::from_millis(1_500));
    assert_eq!(pair.is_relayed(), Some(true));
}

#[test]
fn whoever_is_at_the_other_end_of_a_relay_in_the_place_of_the_host_is_refused() {
    let another = Host::that(true, Some(honest()));
    let expected = Identity::generate().unwrap().fingerprint();
    let (_carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    let client = Identity::generate().unwrap();
    another.meets(client.fingerprint(), at_host);

    let refused = connected(at_client, expected, &client, Some(&honest())).unwrap_err();

    let proved = another.identity.fingerprint().to_string();
    assert!(refused.to_string().contains(&proved), "{refused}");
}

#[test]
fn a_client_that_the_host_does_not_know_is_not_let_in_by_a_relay() {
    let mut host = Host::that(false, Some(honest()));
    let (_carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    let client = Identity::generate().unwrap();
    host.meets(client.fingerprint(), at_host);

    // It is done with the handshake before the host turns it away.
    let met = connected(
        at_client,
        host.identity.fingerprint(),
        &client,
        Some(&honest()),
    );

    assert!(host.listener.accept(A_MOMENT).is_none());
    if let Ok(mut client) = met {
        let lost = bounded(move || client.receiver.recv(PATIENCE));
        assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
    }
}

#[test]
fn whoever_proves_another_identity_than_was_introduced_is_not_let_in_by_a_relay() {
    let mut host = Host::that(true, Some(honest()));
    let (_carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    host.meets(Identity::generate().unwrap().fingerprint(), at_host);

    let client = Identity::generate().unwrap();
    let _met = connected(
        at_client,
        host.identity.fingerprint(),
        &client,
        Some(&honest()),
    );

    assert!(host.listener.accept(A_MOMENT).is_none());
}

#[test]
fn a_client_that_comes_by_many_relays_and_says_nothing_keeps_no_other_out() {
    let mut host = Host::that(true, Some(honest()));
    let silent = Identity::generate().unwrap().fingerprint();
    // More than there are places for clients that are being met.
    let _held: Vec<_> = (0..2 * INTRODUCED_CLIENTS)
        .map(|_| {
            let (carrier, at_host, at_client) = Carrier::between_two(PLENTY);
            host.meets(silent, at_host);
            (carrier, at_client)
        })
        .collect();

    let another = Identity::generate().unwrap();
    let (_carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    host.meets(another.fingerprint(), at_host);
    let fingerprint = host.identity.fingerprint();
    let _client = connected(at_client, fingerprint, &another, Some(&honest())).unwrap();

    assert_eq!(host.accepted().client, another.fingerprint());
}

#[test]
fn a_client_that_leaves_the_relay_before_it_is_met_can_come_again_at_once() {
    let mut host = Host::that(true, Some(honest()));
    let client = Identity::generate().unwrap();
    let (carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    host.meets(client.fingerprint(), at_host);
    thread::sleep(A_MOMENT);

    drop((carrier, at_client));

    let left_at = Instant::now();
    let fingerprint = host.identity.fingerprint();
    // The host finds out in a moment, and not when it has waited in vain.
    thread::sleep(A_MOMENT);
    let (_carrier, at_host, at_client) = Carrier::between_two(PLENTY);
    host.meets(client.fingerprint(), at_host);
    let _client = connected(at_client, fingerprint, &client, Some(&honest())).unwrap();
    assert_eq!(host.accepted().client, client.fingerprint());
    assert!(left_at.elapsed() < HANDSHAKE_TIMEOUT / 2);
}

#[test]
fn a_relay_is_let_go_of_by_both_once_their_connection_is_over() {
    let mut pair = Pair::kept_apart(PLENTY);
    pair.talks();
    let Pair {
        client,
        host,
        hang_up,
        carrier,
    } = pair;
    assert_eq!(Arc::strong_count(&carrier.in_use), 3);

    drop((client, host, hang_up));

    assert!(eventually(|| Arc::strong_count(&carrier.in_use) == 1));
}

#[test]
fn a_client_that_is_hung_up_on_is_gone_from_the_relay_too() {
    let mut pair = Pair::kept_apart(PLENTY);
    pair.talks();

    pair.hang_up.hang_up();

    let Pair { mut client, .. } = pair;
    let lost = bounded(move || client.receiver.recv(PATIENCE));
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
}

#[test]
fn a_socket_over_a_relay_takes_no_more_than_the_rate_and_says_when_it_takes_more() {
    // 1,000 bytes a millisecond, headers and all, and a tenth of a second of
    // them at once.
    let (outgoing, mut left) = mpsc::channel(1_000);
    let relay = Relay {
        outgoing,
        incoming: mpsc::channel(1).1,
        rate: 8_000_000,
    };
    let socket = Arc::new(Socket::over(relay));
    let transmit = Transmit {
        destination: PEER,
        ecn: None,
        contents: &[7; 1_000 - DATAGRAM_HEADERS],
        segment_size: None,
        src_ip: None,
    };
    let sent = |most: usize| {
        (0..most)
            .take_while(|_| socket.try_send(&transmit).is_ok())
            .count()
    };

    let began_at = Instant::now();
    let at_once = sent(500);
    let took = usize::try_from(began_at.elapsed().as_millis()).unwrap();
    assert!((100..=102 + took).contains(&at_once), "{at_once}");
    let refused = socket.try_send(&transmit).map_err(|error| error.kind());
    assert_eq!(refused, Err(std::io::ErrorKind::WouldBlock));

    let runtime = Endpoint::runtime().unwrap();
    let mut poller = Arc::clone(&socket).create_io_poller();
    let writable = runtime.block_on(async {
        let writable = std::future::poll_fn(|context| poller.as_mut().poll_writable(context));
        tokio::time::timeout(PATIENCE, writable).await
    });
    assert!(matches!(writable, Ok(Ok(()))));
    assert_eq!(sent(1), 1);
    assert_eq!(left.try_recv().unwrap(), transmit.contents);
}

#[test]
fn a_side_that_has_much_to_say_keeps_to_the_rate_of_the_relay() {
    const RATE: u64 = 4_000_000;
    let mut pair = Pair::kept_apart(RATE);
    let mut receiver = pair.client.receiver;
    thread::spawn(move || while receiver.recv(PATIENCE).is_ok() {});

    // As a host sends that does not keep to a rate: whenever it is told that
    // there is room, at a pace of far more than there is.
    let sender = &mut pair.host.sender;
    let mut found = None;
    let (started, before) = (Instant::now(), pair.carrier.carried());
    while started.elapsed() < Duration::from_secs(3) {
        if !sender.is_congested() {
            sender.send(Delivery::Unreliable, vec![7; 20_000]).unwrap();
        }
        found = sender.capacity().or(found);
        thread::sleep(Duration::from_millis(2));
    }
    let carried = (pair.carrier.carried() - before) * 8;

    // The room there is at the start is a tenth of a second, and the client
    // has something to say too.
    let seconds = started.elapsed().as_millis() + 250;
    let most = u128::from(RATE) * seconds / 1_000;
    assert!(u128::from(carried) <= most, "{carried} of {most}");
    assert!(u128::from(carried) > most / 2, "{carried} of {most}");
    // An encoder that asks is told to stay within it.
    assert!(found.is_some_and(|found| found <= RATE), "{found:?}");
}

#[test]
fn quic_leaves_room_in_the_rate_for_the_headers_that_count_too() {
    let relay = Relay {
        outgoing: mpsc::channel(1).0,
        incoming: mpsc::channel(1).1,
        // A thousand datagrams of 1,200 bytes a second.
        rate: 8 * 1_228_000,
    };

    assert_eq!(ceiling(&relay), 1_200_000);
}

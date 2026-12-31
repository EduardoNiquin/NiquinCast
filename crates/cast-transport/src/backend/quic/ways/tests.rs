mod again;
mod meddler;
mod router;
mod standstill;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_core::going::By;
use cast_identity::{Fingerprint, Identity};
use cast_impair::{Conditions, Relay, Way, port_of_its_own};

use self::meddler::Meddler;
use super::beat::Beat;
use super::{Farewell, Ways};
use crate::backend::quic::direct::tests::{NOBODY, honest, stun_server_that_says};
use crate::backend::quic::direct::{self, Direct, Found, Searched};
use crate::backend::quic::line::{CLOSE_ABORTED, CLOSE_MOVED};
use crate::backend::quic::link::{Aside, Endpoint};
use crate::backend::quic::queue::Queue;
use crate::backend::quic::{QuicListener, SERVER_NAME, connect_directly, tls};
use crate::testing::{PATIENCE, bounded};
use crate::{
    Connection, Delivery, HangUp, Listener, MessageReceiver, MessageSender, ReceiveLimits,
    Received, TransportError,
};

const LOCALHOST: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

const LIMITS: ReceiveLimits = ReceiveLimits {
    reliable: 64 * 1024,
    unreliable: 256 * 1024,
    tailroom: 0,
};

/// Both ways of a link.
const BOTH: [Way; 2] = [Way::ToHost, Way::ToClient];

/// Longer than a path that died takes to be noticed on a machine that has
/// much else to do, and shorter than the silence after which QUIC gives up a
/// connection.
const NOTICED: Duration = Duration::from_secs(4);

/// A link that takes `delay` each way.
fn link(delay: Duration) -> Conditions {
    Conditions {
        bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
        delay,
        queue_bytes: 1024 * 1024,
        loss: None,
    }
}

/// Has `relay` carry nothing, either way.
fn cut(relay: &Relay) {
    relay.cut(Way::ToHost);
    relay.cut(Way::ToClient);
}

/// Has `relay` carry again, both ways.
fn mend(relay: &Relay) {
    relay.mend(Way::ToHost);
    relay.mend(Way::ToClient);
}

/// A host and its client, with two links between them that a test may cut:
/// the one of the address the client was given, and a shorter one between
/// where a STUN server says the two are.
struct Machines {
    host: Connection,
    client: Connection,
    first: Relay,
    path: Relay,
    /// Stands between the direct path and the host.
    meddler: Meddler,
    /// What ends the connection at the host.
    hang_up: Box<dyn HangUp>,
    /// Whether the host knows the client.
    known: Arc<AtomicBool>,
    /// How often each side asked where the internet sees it.
    asked: Asked,
    /// Where the client may come again.
    listener: QuicListener,
}

/// How often the host and the client asked their STUN servers.
#[derive(Default)]
struct Asked {
    host: Arc<AtomicU32>,
    client: Arc<AtomicU32>,
}

impl Machines {
    fn connected() -> Self {
        Self::connected_by(
            link(Duration::from_millis(30)),
            link(Duration::from_millis(3)),
        )
    }

    fn connected_by(first: Conditions, path: Conditions) -> Self {
        Self::connected_through(first, path, |host| host)
    }

    /// Those whose first link leads to where `to_the_host` says, which is given
    /// the address of the host.
    fn connected_through(
        first: Conditions,
        path: Conditions,
        to_the_host: impl FnOnce(SocketAddr) -> SocketAddr,
    ) -> Self {
        let port = port_of_its_own().unwrap();
        let between = UdpSocket::bind(LOCALHOST).unwrap();
        let beside_the_host = between.local_addr().unwrap();
        let path = Relay::start(LOCALHOST, beside_the_host, path).unwrap();
        let meddler = Meddler::at(between, [port, path.address_of_the_client().unwrap()]);
        let (SocketAddr::V4(to_host), SocketAddr::V4(to_client)) =
            (path.address(), beside_the_host)
        else {
            unreachable!("both are on IPv4");
        };
        // The link leads to the end that the host keeps, and to no other.
        let kept = port.port();
        let asked = Asked::default();
        let by_the_host = Arc::clone(&asked.host);
        let of_the_host = stun_server_that_says(move |end| {
            by_the_host.fetch_add(1, Ordering::Relaxed);
            if end.port() == kept { to_host } else { NOBODY }
        });
        let of_the_host = Direct::within_this_machine(vec![of_the_host], kept);
        let by_the_client = Arc::clone(&asked.client);
        let of_the_client = stun_server_that_says(move |_| {
            by_the_client.fetch_add(1, Ordering::Relaxed);
            to_client
        });
        let of_the_client = Direct::within_this_machine(vec![of_the_client], 0);

        let identity = Identity::generate().unwrap();
        let known = Arc::new(AtomicBool::new(true));
        let is_known = {
            let known = Arc::clone(&known);
            move |_| known.load(Ordering::Relaxed)
        };
        let mut listener = QuicListener::bind_with_direct_paths(
            LOCALHOST,
            &identity,
            LIMITS,
            of_the_host,
            is_known,
        )
        .unwrap();
        let host = to_the_host(listener.local_address());
        let first = Relay::start(LOCALHOST, host, first).unwrap();
        let client = connect_directly(
            [first.address()],
            identity.fingerprint(),
            &Identity::generate().unwrap(),
            LIMITS,
            &of_the_client,
        )
        .unwrap();
        let host = listener.accept(PATIENCE).expect("no client arrived");
        let machines = Self {
            host: host.connection,
            client,
            first,
            path,
            meddler,
            hang_up: host.hang_up,
            known,
            asked,
            listener,
        };
        assert!(machines.go_by_the_path(), "no direct path was found");
        machines
    }

    /// Whether the direct path carries anything within the time a search
    /// takes: once it was given up, only another one does.
    fn go_by_the_path(&self) -> bool {
        let carried = || self.path.totals().to_client.forwarded;
        let before = carried();
        // More than the checks and the handshake of a path take.
        eventually(|| carried() > before + 40)
    }
}

/// Waits for something that happens in the background, within reason.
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

/// Somebody who says a number every few milliseconds, each a reliable
/// message, until told to stop.
struct Counting {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<(Box<dyn MessageSender>, u32)>,
}

impl Counting {
    fn on(mut sender: Box<dyn MessageSender>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            let mut count: u32 = 0;
            while !stopped.load(Ordering::Relaxed) {
                let number = count.to_le_bytes().to_vec();
                sender.send(Delivery::Reliable, number).unwrap();
                count += 1;
                thread::sleep(Duration::from_millis(3));
            }
            (sender, count)
        });
        Self { stop, thread }
    }

    /// The sender, and how many numbers it was given.
    fn stopped(self) -> (Box<dyn MessageSender>, u32) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap()
    }
}

/// The next message that `receiver` gives, which must come.
fn next(receiver: &mut Box<dyn MessageReceiver>) -> Vec<u8> {
    match receiver.recv(PATIENCE) {
        Ok(Received::Message(message, _)) => message,
        other => panic!("instead of a message there was {other:?}"),
    }
}

/// Checks that `receiver` is given the numbers from 0 up to `count`, each once
/// and in order.
fn hears_all(receiver: &mut Box<dyn MessageReceiver>, count: u32) {
    for expected in 0..count {
        let heard = next(receiver);
        assert_eq!(heard, expected.to_le_bytes(), "after {expected} numbers");
    }
}

/// Has both ends count while `happens` happens to the ways between them, and
/// checks that each hears all the other said, once and in order. Returns the
/// machines, as they are afterwards.
fn count_while(machines: Machines, happens: impl FnOnce(&Machines)) -> Machines {
    let Machines {
        host,
        client,
        first,
        path,
        meddler,
        hang_up,
        known,
        asked,
        listener,
    } = machines;
    let (from_host, from_client) = (Counting::on(host.sender), Counting::on(client.sender));
    // Taken at once, so that nobody waits for whoever is to hear.
    let hear = |mut receiver: Box<dyn MessageReceiver>| {
        thread::spawn(move || {
            let mut heard = Vec::new();
            while let Received::Message(message, _) = receiver.recv(Duration::from_secs(3)).unwrap()
            {
                heard.push(u32::from_le_bytes(message.try_into().unwrap()));
            }
            (receiver, heard)
        })
    };
    let (at_host, at_client) = (hear(host.receiver), hear(client.receiver));

    // Whatever takes the halves is put back before the end.
    let idle = crate::backend::loopback::pair(std::num::NonZeroUsize::new(1).unwrap());
    let mut machines = Machines {
        host: idle.0,
        client: idle.1,
        first,
        path,
        meddler,
        hang_up,
        known,
        asked,
        listener,
    };
    thread::sleep(Duration::from_millis(100));
    happens(&machines);
    thread::sleep(Duration::from_millis(300));

    for (counting, hearing, connection) in [
        (from_host, at_client, &mut machines.host),
        (from_client, at_host, &mut machines.client),
    ] {
        let (sender, count) = counting.stopped();
        connection.sender = sender;
        let (receiver, heard) = hearing.join().unwrap();
        let expected: Vec<u32> = (0..count).collect();
        assert!(count > 50, "only {count} were said");
        assert_eq!(heard, expected);
        // It is the receiver of the other end, which is given back below.
        connection.receiver = receiver;
    }
    std::mem::swap(&mut machines.host.receiver, &mut machines.client.receiver);
    machines
}

/// Waits until the host is told that it was interrupted, and says how long
/// that took.
fn interrupted_after(host: &mut Connection) -> Option<Duration> {
    let started = Instant::now();
    while started.elapsed() < NOTICED {
        if host.sender.was_interrupted() {
            return Some(started.elapsed());
        }
        thread::sleep(Duration::from_millis(1));
    }
    None
}

#[test]
fn a_connection_whose_direct_path_dies_goes_on_by_the_first_and_loses_no_reliable_message() {
    let mut machines = count_while(Machines::connected(), |machines| {
        cut(&machines.path);
        thread::sleep(NOTICED / 2);
    });

    assert!(machines.host.sender.was_interrupted());
    assert!(!machines.host.sender.was_interrupted(), "it was told twice");
}

#[test]
fn a_path_that_dies_one_way_only_is_given_up_by_both_ends() {
    for way in BOTH {
        let mut machines = count_while(Machines::connected(), |machines| {
            machines.path.cut(way);
            thread::sleep(NOTICED / 2);
            // Nobody uses the way that still works.
            machines.path.cut(match way {
                Way::ToHost => Way::ToClient,
                Way::ToClient => Way::ToHost,
            });
        });

        assert!(machines.host.sender.was_interrupted(), "{way:?}");
    }
}

#[test]
fn a_direct_path_that_opens_again_is_taken_without_losing_a_reliable_message() {
    count_while(Machines::connected(), |machines| {
        cut(&machines.path);
        thread::sleep(NOTICED / 4);
        mend(&machines.path);

        assert!(machines.go_by_the_path(), "the path was not taken again");
    });
}

#[test]
fn a_connection_that_loses_one_path_after_another_loses_no_reliable_message() {
    let machines = count_while(Machines::connected(), |machines| {
        for _ in 0..3 {
            cut(&machines.path);
            thread::sleep(NOTICED / 4);
            mend(&machines.path);
            assert!(machines.go_by_the_path(), "the path was not taken again");
        }
    });

    // Closing delivers what is left, by whichever way is there.
    let Machines {
        mut host,
        mut client,
        first: _first,
        path: _path,
        ..
    } = machines;
    bounded(move || host.sender.close()).unwrap();
    assert_eq!(client.receiver.recv(PATIENCE).unwrap(), Received::Ended);
}

#[test]
fn a_connection_whose_every_way_stops_for_a_second_goes_on_as_before() {
    // Whether the path is given up depends on which of the two QUIC tries
    // first. Either way it is by a path that the messages go afterwards.
    count_while(Machines::connected(), |machines| {
        for relay in [&machines.first, &machines.path] {
            cut(relay);
        }
        thread::sleep(Duration::from_secs(1));
        for relay in [&machines.first, &machines.path] {
            mend(relay);
        }

        assert!(machines.go_by_the_path(), "no path was taken again");
    });
}

#[test]
fn a_path_that_loses_much_is_not_given_up() {
    let lossy = |count: u64| cast_impair::Loss {
        one_in: count.try_into().unwrap(),
        in_bursts_of: 1.try_into().unwrap(),
        scattered: true,
    };
    let path = cast_impair::Conditions {
        loss: Some(lossy(10)),
        ..link(Duration::from_millis(3))
    };
    let mut machines = count_while(
        Machines::connected_by(link(Duration::from_millis(30)), path),
        |_| {
            thread::sleep(NOTICED);
        },
    );

    assert!(!machines.host.sender.was_interrupted());
}

#[test]
fn a_path_that_brings_nothing_of_the_peers_is_given_up_although_others_send_by_it() {
    let mut machines = Machines::connected();

    machines.meddler.take_over();

    // Sooner than by the silence after which QUIC gives it up.
    assert!(interrupted_after(&mut machines.host).is_some());
}

#[test]
fn unreliable_and_prompt_messages_go_on_by_the_first_way() {
    let mut machines = Machines::connected();
    let mut prompt = machines.host.sender.prompt();
    cut(&machines.path);
    assert!(interrupted_after(&mut machines.host).is_some());

    let long = vec![7; 50_000];
    let host = &mut machines.host.sender;
    host.send(Delivery::Unreliable, long.clone()).unwrap();
    assert!(next(&mut machines.client.receiver) == long);
    prompt.send(vec![9; 100]).unwrap();
    assert_eq!(next(&mut machines.client.receiver), [9; 100]);
}

#[test]
fn a_sender_of_frames_is_never_told_of_an_error_while_the_connection_moves() {
    let Machines {
        mut host,
        client,
        first: _first,
        path,
        meddler: _meddler,
        ..
    } = Machines::connected();
    let Connection {
        mut receiver,
        sender: _sender,
        ..
    } = client;
    let taking = thread::spawn(move || {
        while let Ok(Received::Message(..)) = receiver.recv(Duration::from_secs(1)) {}
    });

    bounded(move || {
        let mut prompt = host.sender.prompt();
        let started = Instant::now();
        let mut interrupted = false;
        cut(&path);
        while started.elapsed() < NOTICED / 2 {
            if !host.sender.is_congested() {
                host.sender
                    .send(Delivery::Unreliable, vec![1; 20_000])
                    .unwrap();
            }
            prompt.send(vec![2; 100]).unwrap();
            interrupted |= host.sender.was_interrupted();
            thread::sleep(Duration::from_millis(16));
        }
        assert!(interrupted);
    });
    taking.join().unwrap();
}

#[test]
fn a_close_delivers_everything_although_the_path_dies_under_it() {
    let Machines {
        mut host,
        mut client,
        first: _first,
        path,
        meddler: _meddler,
        ..
    } = Machines::connected();
    cut(&path);
    for count in 0..20_u32 {
        let number = count.to_le_bytes().to_vec();
        host.sender.send(Delivery::Reliable, number).unwrap();
    }

    let closing = thread::spawn(move || host.sender.close());

    hears_all(&mut client.receiver, 20);
    assert_eq!(client.receiver.recv(PATIENCE).unwrap(), Received::Ended);
    closing.join().unwrap().unwrap();
}

#[test]
fn a_connection_without_any_way_left_is_lost_at_both_ends() {
    let mut machines = Machines::connected();
    for relay in [&machines.first, &machines.path] {
        cut(relay);
    }

    for end in [&mut machines.host, &mut machines.client] {
        let lost = end.receiver.recv(PATIENCE);
        assert!(
            matches!(&lost, Err(TransportError::Lost(reason)) if reason.contains("timed out")),
            "{lost:?}"
        );
        let sent = end.sender.send(Delivery::Reliable, vec![1]);
        assert!(matches!(sent, Err(TransportError::Lost(_))), "{sent:?}");
    }
}

#[test]
fn a_connection_goes_on_by_the_direct_path_when_the_first_way_dies() {
    count_while(Machines::connected(), |machines| {
        cut(&machines.first);
        // Until QUIC has given it up.
        thread::sleep(Duration::from_secs(6));
    });
}

#[test]
fn an_end_that_is_dropped_is_noticed_at_once_by_the_other() {
    let Machines {
        host,
        mut client,
        first: _first,
        path: _path,
        meddler: _meddler,
        ..
    } = Machines::connected();
    let started = Instant::now();

    drop(host);

    let lost = client.receiver.recv(PATIENCE);
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
    assert!(started.elapsed() < NOTICED, "{:?}", started.elapsed());
}

/// What has just happened to the path of a connection when it is hung up.
#[derive(Debug, Clone, Copy)]
enum Moment {
    /// Nothing: messages go by it.
    InUse,
    /// It died, and nobody has noticed.
    Dying,
    /// It was given up, and messages go by the first way.
    GivenUp,
    /// It works again, and both sides look for it.
    LookedFor,
}

#[test]
fn a_connection_that_is_hung_up_ends_by_every_way_whatever_becomes_of_its_path() {
    use Moment::{Dying, GivenUp, InUse, LookedFor};
    // At once, because most of it is waiting.
    thread::scope(|threads| {
        for moment in [InUse, Dying, GivenUp, LookedFor] {
            threads.spawn(move || hung_up_at(moment));
        }
    });
}

/// Hangs up a connection at `moment`, and checks that nobody goes on with it.
fn hung_up_at(moment: Moment) {
    use Moment::{GivenUp, InUse, LookedFor};
    let mut machines = Machines::connected();
    if !matches!(moment, InUse) {
        cut(&machines.path);
    }
    if matches!(moment, GivenUp | LookedFor) {
        assert!(interrupted_after(&mut machines.host).is_some());
    }
    if matches!(moment, LookedFor) {
        let asked = machines.asked.host.load(Ordering::Relaxed);
        mend(&machines.path);
        assert!(eventually(|| {
            machines.asked.host.load(Ordering::Relaxed) > asked
        }));
    }
    let Machines {
        host,
        client,
        hang_up,
        path,
        first: _first,
        ..
    } = machines;
    // They wait for their peer when it happens: one for a message, and
    // the other for room, since nobody takes what it sends.
    let Connection {
        mut sender,
        mut receiver,
        ..
    } = host;
    let receiving = thread::spawn(move || receiver.recv(PATIENCE));
    let sending = thread::spawn(move || {
        loop {
            if let Err(error) = sender.send(Delivery::Reliable, vec![0; 10_000]) {
                return error;
            }
        }
    });
    thread::sleep(Duration::from_millis(20));

    let hung_up = Instant::now();
    hang_up.hang_up();

    let received = bounded(move || receiving.join().unwrap());
    assert!(
        matches!(received, Err(TransportError::Lost(_))),
        "{moment:?}: {received:?}"
    );
    let sent = bounded(move || sending.join().unwrap());
    assert!(matches!(sent, TransportError::Lost(_)), "{moment:?}");
    let took = hung_up.elapsed();
    assert!(took < NOTICED / 2, "{moment:?}: it took {took:?}");
    let mut client = client;
    // What had arrived comes first. It may have to find out by itself: QUIC
    // does not say that it closes a connection while that has no room.
    let told = loop {
        match client.receiver.recv(PATIENCE) {
            Ok(Received::Message(..)) => {}
            end => break end,
        }
    };
    assert!(
        matches!(told, Err(TransportError::Lost(_))),
        "{moment:?}: {told:?}"
    );

    // Longer than the client waits before it looks for a path.
    mend(&path);
    thread::sleep(NOTICED / 8);
    let carried = || path.totals().to_client.forwarded;
    let before = carried();
    thread::sleep(NOTICED / 2);
    assert_eq!(carried(), before, "{moment:?}: the path is used");
}

#[test]
fn a_client_that_was_forgotten_is_helped_to_no_other_path() {
    count_while(Machines::connected(), |machines| {
        let asked = |by: &AtomicU32| by.load(Ordering::Relaxed);
        machines.known.store(false, Ordering::Relaxed);
        let by_the_host = asked(&machines.asked.host);
        let by_the_client = asked(&machines.asked.client);
        cut(&machines.path);
        thread::sleep(NOTICED / 4);
        mend(&machines.path);

        // Two questions for each search, one for either end of the client.
        let asks_again = eventually(|| asked(&machines.asked.client) >= by_the_client + 4);

        assert!(asks_again, "the client never looked for another path");
        thread::sleep(NOTICED / 8);
        assert_eq!(asked(&machines.asked.host), by_the_host, "the host helped");
    });
}

/// A client that speaks QUIC but none of this transport's rules, over two
/// ways to its host.
struct RawClient {
    first: quinn::Connection,
    path: Found,
    endpoint: Arc<Endpoint>,
    identity: Identity,
    /// Which host it has, and where that listens.
    host: Fingerprint,
    address: SocketAddr,
    listener: QuicListener,
    /// Whether the host knows it.
    known: Arc<AtomicBool>,
}

impl RawClient {
    /// The client, and what its host makes of it.
    fn connected() -> (Self, Connection) {
        let identity = Identity::generate().unwrap();
        let known = Arc::new(AtomicBool::new(true));
        let is_known = {
            let known = Arc::clone(&known);
            move |_| known.load(Ordering::Relaxed)
        };
        let mut listener =
            QuicListener::bind_with_direct_paths(LOCALHOST, &identity, LIMITS, honest(), is_known)
                .unwrap();
        let address = listener.local_address();
        let own = Identity::generate().unwrap();
        let config = |direct| {
            let config = tls::client(Some(identity.fingerprint()), &own, LIMITS, direct);
            config.unwrap().0
        };
        let endpoint = Endpoint::open(LOCALHOST, None).unwrap();
        let first = endpoint.runtime.block_on(async {
            let connecting = endpoint
                .quic
                .connect_with(config(true), address, SERVER_NAME);
            connecting.unwrap().await.unwrap()
        });
        let host = listener.accept(PATIENCE).expect("no client arrived");
        let path = direct::to_the_host(
            &Searched::from_the_start(first.clone()),
            Duration::ZERO,
            &honest(),
            config(false),
        )
        .expect("no path opened");
        let client = Self {
            first,
            path,
            endpoint,
            identity: own,
            host: identity.fingerprint(),
            address,
            listener,
            known,
        };
        (client, host.connection)
    }
}

#[test]
fn a_path_that_the_peer_says_it_gave_up_is_left_although_it_works() {
    let (client, _host) = RawClient::connected();
    let beat = Beat {
        number: 0,
        taken: 0,
        over: client.path.number,
    };

    client.first.send_datagram(beat.datagram().into()).unwrap();

    let closed = client.path.connection.closed();
    let closed = client
        .endpoint
        .runtime
        .block_on(async { tokio::time::timeout(PATIENCE, closed).await });
    assert!(
        matches!(&closed, Ok(quinn::ConnectionError::ApplicationClosed(close))
            if close.error_code == CLOSE_MOVED),
        "{closed:?}"
    );
    assert_eq!(client.first.close_reason(), None);
}

#[test]
fn a_peer_that_is_gone_by_the_path_is_gone_although_the_first_way_works() {
    let (client, mut host) = RawClient::connected();

    client.path.connection.close(CLOSE_ABORTED, b"dropped");

    let lost = host.receiver.recv(PATIENCE);
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
    assert!(!host.sender.was_interrupted());
}

#[test]
fn a_client_that_closes_its_path_and_leaves_is_gone() {
    // What went wrong depended on which of two threads was first.
    for _ in 0..10 {
        let (client, host) = RawClient::connected();
        client.path.connection.close(CLOSE_MOVED, b"");

        client.first.close(quinn::VarInt::from_u32(0), b"");

        let Connection {
            mut sender,
            mut receiver,
            ..
        } = host;
        let lost = receiver.recv(PATIENCE);
        assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
        let sent = bounded(move || sender.send(Delivery::Unreliable, vec![1]));
        assert!(matches!(sent, Err(TransportError::Lost(_))), "{sent:?}");
    }
}

#[test]
fn a_path_that_ended_before_it_was_taken_is_given_up() {
    let (client, _host) = RawClient::connected();
    let ended = client.path.connection.clone();
    ended.close(CLOSE_MOVED, b"");
    let (queue, _events) = Queue::within(LIMITS);
    let ways = Ways::beginning_with(
        client.first.clone(),
        By::Address,
        client.endpoint.runtime.handle(),
        queue,
        LIMITS,
        PATIENCE,
    );

    // Others that want the state have whoever takes the path wait for it at
    // times, and whoever reads it be first.
    let over = AtomicBool::new(false);
    thread::scope(|threads| {
        for _ in 0..2 {
            threads.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    let held = ways.state();
                    thread::sleep(Duration::from_micros(50));
                    drop(held);
                    thread::sleep(Duration::from_micros(100));
                }
            });
        }
        let kept = (1..=200).find(|&number| {
            let taken = ways.adopt(Found {
                number,
                connection: ended.clone(),
                endpoint: Aside::keeping(Arc::clone(&client.endpoint)),
            });
            !taken || !eventually(|| ways.state().direct.is_none())
        });
        over.store(true, Ordering::Relaxed);

        assert_eq!(kept, None, "a path is kept for ever");
    });
}

#[test]
fn a_path_that_nobody_waits_for_any_more_is_let_go_of_wherever_that_is() {
    let (client, _host) = RawClient::connected();
    let RawClient { path, endpoint, .. } = client;
    let connection = path.connection.clone();

    // As when a search is given up in the moment in which it finds a path.
    endpoint.runtime.block_on(async { drop(path) });

    let closed = eventually(|| connection.close_reason().is_some());
    assert!(closed, "the path stays open");
}

#[test]
fn a_farewell_that_the_peer_has_heard_is_not_said_again() {
    let mut farewell = Farewell::NotYet;
    farewell.say();
    assert_eq!(farewell, Farewell::Said);

    farewell = Farewell::Heard;
    farewell.say();

    assert_eq!(farewell, Farewell::Heard);
}

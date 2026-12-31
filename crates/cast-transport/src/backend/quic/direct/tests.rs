mod network;

use std::net::UdpSocket;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;

use cast_core::going::{By, Going};
use cast_identity::Identity;
use cast_impair::{Conditions, Relay};

use self::network::{Internet, Side};
use super::stun::{Message, is_stun};
use super::*;
use crate::backend::quic::{QuicListener, connect, connect_directly, tls};
use crate::testing::PATIENCE;
use crate::{Connection, Delivery, Listener, ReceiveLimits, Received};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Where nobody answers: the port that throws away what it is sent, which
/// nothing listens on here.
pub(in super::super) const NOBODY: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9);

const LIMITS: ReceiveLimits = ReceiveLimits {
    reliable: 256 * 1024,
    unreliable: 256 * 1024,
    tailroom: 0,
};

/// A message long enough to tell by the bytes which way it went.
const LONG: usize = 100_000;

/// A STUN server of this machine. It answers the first requests with the
/// addresses in `lies`, and the others with the truth.
fn stun_server(lies: Vec<SocketAddrV4>) -> String {
    let mut lies = lies.into_iter();
    stun_server_that_says(move |truth| lies.next().unwrap_or(truth))
}

/// A STUN server of this machine that answers each request with what `says`
/// makes of where it came from.
pub(in super::super) fn stun_server_that_says(
    mut says: impl FnMut(SocketAddrV4) -> SocketAddrV4 + Send + 'static,
) -> String {
    let socket = UdpSocket::bind(LOCALHOST).unwrap();
    let address = socket.local_addr().unwrap();
    // It ends with the tests: nothing waits for it.
    thread::spawn(move || {
        let mut buffer = [0; 512];
        loop {
            // On Windows an error says that an answer found nobody.
            let Ok((len, SocketAddr::V4(truth))) = socket.recv_from(&mut buffer) else {
                continue;
            };
            if let Some(Message::Request(transaction)) = Message::read(&buffer[..len]) {
                let answer = Message::Answer(transaction, says(truth)).write();
                let _ = socket.send_to(&answer, truth);
            }
        }
    });
    address.to_string()
}

/// A path of this machine to look for, and how many times anybody has asked
/// where it leads.
pub(in super::super) fn counted() -> (Direct, Arc<AtomicU32>) {
    let asked = Arc::new(AtomicU32::new(0));
    let counting = Arc::clone(&asked);
    let server = stun_server_that_says(move |truth| {
        counting.fetch_add(1, Ordering::Relaxed);
        truth
    });
    (Direct::within_this_machine(vec![server], 0), asked)
}

pub(in super::super) fn honest() -> Direct {
    Direct::within_this_machine(vec![stun_server(Vec::new())], 0)
}

fn send_a_long_message(from: &mut Connection, to: &mut Connection) {
    let sent = vec![7; LONG];
    from.sender.send(Delivery::Reliable, sent.clone()).unwrap();
    let Ok(Received::Message(received, _)) = to.receiver.recv(PATIENCE) else {
        panic!("the message did not arrive");
    };
    assert!(received == sent, "the message changed");
}

/// A host, and a client that reaches it by a slow way.
struct Pair {
    host: Connection,
    client: Connection,
    slow_way: Relay,
}

impl Pair {
    /// Connects a client that looks for a direct path as `client` says, or
    /// not at all, to a host that does as `host` says.
    fn connected(host: Option<Direct>, client: Option<&Direct>) -> Self {
        Self::connected_to_a_host_that(|| true, host, client)
    }

    /// Like [`connected`](Self::connected), to a host that `knows` the client
    /// or does not, whenever it wants to know.
    fn connected_to_a_host_that(
        knows: impl Fn() -> bool + Send + Sync + 'static,
        host: Option<Direct>,
        client: Option<&Direct>,
    ) -> Self {
        let identity = Identity::generate().unwrap();
        let mut listener = match host {
            Some(direct) => {
                let is_known = move |_| knows();
                QuicListener::bind_with_direct_paths(LOCALHOST, &identity, LIMITS, direct, is_known)
            }
            None => QuicListener::bind(LOCALHOST, &identity, LIMITS),
        }
        .unwrap();
        let conditions = Conditions {
            bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
            delay: Duration::from_millis(40),
            queue_bytes: 1024 * 1024,
            loss: None,
        };
        let slow_way = Relay::start(LOCALHOST, listener.local_address(), conditions).unwrap();

        let address = [slow_way.address()];
        let prover = Identity::generate().unwrap();
        let client = match client {
            Some(direct) => {
                connect_directly(address, identity.fingerprint(), &prover, LIMITS, direct)
            }
            None => connect(address, identity.fingerprint(), &prover, LIMITS),
        }
        .unwrap();
        let accepted = listener.accept(PATIENCE).expect("no client arrived");
        assert_eq!(accepted.client, prover.fingerprint());
        Self {
            host: accepted.connection,
            client,
            slow_way,
        }
    }

    /// Sends a long message each way, which must arrive, and says whether
    /// they went by the slow way.
    fn talks_by_the_slow_way(&mut self) -> bool {
        let before = self.slow_way.totals();
        send_a_long_message(&mut self.host, &mut self.client);
        send_a_long_message(&mut self.client, &mut self.host);
        let after = self.slow_way.totals();
        let carried = |totals: cast_impair::Totals| {
            totals.to_host.forwarded_bytes + totals.to_client.forwarded_bytes
        };
        carried(after) - carried(before) >= u64::try_from(LONG).unwrap()
    }

    /// Whether the two go over to a direct path, within reason.
    fn finds_a_path(&mut self) -> bool {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if !self.talks_by_the_slow_way() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Whether the two still go by the slow way once they had the time to find
    /// the paths there are on one machine.
    fn stays(&mut self) -> bool {
        thread::sleep(Duration::from_secs(1));
        self.talks_by_the_slow_way()
    }

    /// How the connection goes, as the client says and as the host does.
    fn going(&self) -> [Going; 2] {
        [&self.client, &self.host].map(|end| end.route.now())
    }
}

#[test]
fn both_ends_move_to_the_direct_path_they_find() {
    let mut pair = Pair::connected(Some(honest()), Some(&honest()));

    assert!(pair.finds_a_path());
    for going in pair.going() {
        assert_eq!(going.by, By::DirectPath);
        // The first way takes 80 ms.
        assert!(going.round_trip < Duration::from_millis(80), "{going:?}");
        assert!(!going.is_path_declined);
    }
}

#[test]
fn a_client_does_not_wait_for_a_path_and_says_how_long_the_first_way_is() {
    // It takes some seconds to find out that these servers say nothing.
    let nobody_says = Direct::within_this_machine(vec![NOBODY.to_string()], 0);
    let started = Instant::now();

    let mut pair = Pair::connected(Some(honest()), Some(&nobody_says));
    assert!(pair.talks_by_the_slow_way());

    let took = started.elapsed();
    assert!(took < WORD_TIMEOUT / 2, "it took {took:?}");
    for going in pair.going() {
        assert_eq!(going.by, By::Address);
        assert!(going.round_trip >= Duration::from_millis(80), "{going:?}");
    }
}

#[test]
fn how_long_the_way_is_is_measured_for_as_long_as_there_is_one() {
    let mut pair = Pair::connected(Some(honest()), Some(&honest()));
    assert!(pair.finds_a_path());

    let round_trips = || pair.going().map(|going| going.round_trip);
    let before = round_trips();
    let deadline = Instant::now() + PATIENCE;

    // No two packets take the same time to the microsecond.
    while round_trips()
        .iter()
        .zip(before)
        .any(|(&now, then)| now == then)
    {
        assert!(Instant::now() < deadline, "it is still {before:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// How many times a client asks where the internet sees it, by a way to its
/// host that is held up whenever `is_slow` says so at the time since the
/// client is connected, and that takes no time otherwise.
fn asked_by_a_way_that(is_slow: impl Fn(Duration) -> bool) -> u32 {
    let identity = Identity::generate().unwrap();
    let mut listener =
        QuicListener::bind_with_direct_paths(LOCALHOST, &identity, LIMITS, honest(), |_| true)
            .unwrap();
    let held_up = Arc::new(AtomicBool::new(true));
    let link = Conditions {
        bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
        delay: Duration::ZERO,
        queue_bytes: 1024 * 1024,
        loss: None,
    };
    let holds_up = Arc::clone(&held_up);
    let way = Relay::filtered(LOCALHOST, listener.local_address(), link, move |_, _| {
        if holds_up.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(20));
        }
        true
    })
    .unwrap();
    let (direct, asked) = counted();

    let own = Identity::generate().unwrap();
    let host = identity.fingerprint();
    let client = connect_directly([way.address()], host, &own, LIMITS, &direct).unwrap();
    let connected_at = Instant::now();
    assert!(client.route.now().round_trip >= Going::FAR);
    let _host = listener.accept(PATIENCE).expect("no client arrived");

    // The client looks at the way three times: at once, and again after a
    // second and after two more.
    while connected_at.elapsed() < Duration::from_secs(5) {
        held_up.store(is_slow(connected_at.elapsed()), Ordering::Relaxed);
        thread::sleep(Duration::from_millis(5));
    }
    asked.load(Ordering::Relaxed)
}

#[test]
fn a_short_way_that_is_held_up_now_and_then_is_no_reason_to_ask_anybody() {
    // First for as long as it takes a machine to begin a stream, and then
    // for a third of the time.
    let now_and_then = |since: Duration| match since.as_millis() {
        since @ ..600 => since < 400,
        later => later % 300 < 100,
    };

    assert_eq!(asked_by_a_way_that(now_and_then), 0);
    assert!(asked_by_a_way_that(|_| true) > 0, "a long one is one");
}

#[test]
fn a_connection_that_is_let_go_of_leaves_no_search_behind() {
    // The host helps to none, so that the client looks again and again: a
    // second after the first time, and after two more.
    let (direct, asked) = counted();
    let pair = Pair::connected_to_a_host_that(|| false, Some(honest()), Some(&direct));
    let asked = || asked.load(Ordering::Relaxed);
    let deadline = Instant::now() + PATIENCE;
    while asked() == 0 {
        assert!(Instant::now() < deadline, "the client did not look");
        thread::sleep(Duration::from_millis(10));
    }

    // The host stays, as it does for a client that is back a moment later.
    let Pair {
        client,
        host: _host,
        slow_way: _way,
    } = pair;
    drop(client);
    // One that has just begun may still ask.
    thread::sleep(Duration::from_millis(500));
    let before = asked();
    thread::sleep(Duration::from_secs(4));

    assert_eq!(asked(), before);
}

#[test]
fn a_path_that_opens_at_the_second_attempt_is_found() {
    // As in a network that takes the first session to an address one way
    // and those after it another: the host sends its first checks to where
    // the client is not, and does not hear those of the client.
    let mistaken = Direct::within_this_machine(vec![stun_server(vec![NOBODY; 2])], 0);

    let mut pair = Pair::connected(Some(honest()), Some(&mistaken));

    assert!(pair.finds_a_path());
}

#[test]
fn a_path_opens_whichever_side_has_a_network_that_learns() {
    let networks = [
        Internet::default(),
        Internet::learning_in_front_of(Side::Client, 1),
        Internet::learning_in_front_of(Side::Host, 1),
    ];
    for (internet, whose) in networks
        .iter()
        .zip(["nobody's", "the client's", "the host's"])
    {
        let direct = |side| Direct::within_this_machine(vec![internet.server_for(side)], 0);

        let mut pair = Pair::connected(Some(direct(Side::Host)), Some(&direct(Side::Client)));

        assert!(pair.finds_a_path(), "{whose} network learns");
    }
}

#[test]
fn a_network_sees_as_much_of_a_session_whose_attempt_is_over_as_it_did() {
    for side in [Side::Client, Side::Host] {
        // More than one hasty attempt sends, and fewer than those of a second.
        let internet = Internet::learning_in_front_of(side, 14);
        let direct = |side| Direct::within_this_machine(vec![internet.server_for(side)], 0);

        let mut pair = Pair::connected(Some(direct(Side::Host)), Some(&direct(Side::Client)));

        assert!(pair.finds_a_path(), "{side:?}");
        // The kept end, and a new one for each attempt: the first that is in no
        // haste is the first by which a session may have lasted so long.
        let ends = internet.sockets_of(Side::Client);
        assert!(ends <= 1 + HASTY_ATTEMPTS + 1, "{side:?}: {ends} ends");
    }
}

#[test]
fn the_first_attempts_are_hasty_and_the_last_have_time_for_a_distant_peer() {
    let ms = Duration::from_millis;
    let silences = |asked| (1..=ATTEMPTS).map(move |attempt| silence_of(attempt, asked));

    assert!(silences(None).eq([200, 200, 200, 1_000, 1_000].map(ms)));
    // Two that have nothing but a pipe.
    assert!(silences(Some(ms(300))).eq([300, 300, 300, 1_000, 1_000].map(ms)));
    assert!(silences(Some(ms(5))).eq([200, 200, 200, 1_000, 1_000].map(ms)));
    assert!(silences(Some(ms(4_000))).eq([ms(1_000); 5]));
}

#[test]
fn an_attempt_that_nobody_answers_is_over_in_a_moment_and_one_that_somebody_does_is_not() {
    let runtime = Endpoint::runtime().unwrap();
    let mut path = runtime.block_on(async { Path::from_port(0) }).unwrap();
    let started = Instant::now();
    let none = runtime.block_on(checked(&mut path, NOBODY, ATTEMPT_TIMEOUT, HASTE));
    let took = started.elapsed();
    assert_eq!(none, None);
    assert!(took >= HASTE && took < ATTEMPT_TIMEOUT, "it took {took:?}");

    // Every answer takes 100 ms, and one of them could have been late.
    let started = Instant::now();
    let least = checked_with_late_answers(usize::MAX, HASTE).unwrap();
    assert!(least >= Duration::from_millis(100), "{least:?}");
    assert!(started.elapsed() >= ATTEMPT_TIMEOUT);
}

#[test]
fn a_path_that_takes_longer_than_a_moment_is_found_by_an_attempt_in_no_haste() {
    let runtime = Endpoint::runtime().unwrap();
    let far = HASTE + Duration::from_millis(100);

    let hasty = checked_with_answers_after(far, HASTE, &runtime);
    let patient = checked_with_answers_after(far, ATTEMPT_TIMEOUT, &runtime);

    assert_eq!(hasty, None);
    assert!(patient.unwrap() >= far);
}

#[test]
fn an_end_whose_attempt_is_over_goes_on_for_a_second_and_no_longer() {
    let runtime = Endpoint::runtime().unwrap();
    let peer = UdpSocket::bind(LOCALHOST).unwrap();
    let SocketAddr::V4(at) = peer.local_addr().unwrap() else {
        unreachable!("the peer is on IPv4");
    };
    let checks = || {
        peer.set_nonblocking(true).unwrap();
        std::iter::from_fn(|| peer.recv_from(&mut [0; 512]).ok()).count()
    };
    let mut path = runtime.block_on(async { Path::from_port(0) }).unwrap();
    runtime.block_on(checked(&mut path, at, Duration::MAX, HASTE));
    let by_the_attempt = checks();

    runtime.block_on(async { timeout(PATIENCE, path.last_out(at)).await.unwrap() });

    // One every 50 ms, and fewer on a machine that has much else to do.
    let afterwards = checks();
    assert!(afterwards > 0);
    assert!(
        by_the_attempt + afterwards <= 21,
        "{by_the_attempt}, {afterwards}"
    );
}

#[test]
fn the_first_connection_goes_on_where_no_path_opens() {
    let mistaken = Direct::within_this_machine(vec![stun_server_that_says(|_| NOBODY)], 0);

    let mut pair = Pair::connected(Some(honest()), Some(&mistaken));

    assert!(pair.stays());
}

#[test]
fn the_first_connection_goes_on_if_either_end_does_not_know_its_address() {
    let nobody_says = || Direct::within_this_machine(vec![NOBODY.to_string()], 0);

    for (host, client) in [(nobody_says(), honest()), (honest(), nobody_says())] {
        let mut pair = Pair::connected(Some(host), Some(&client));

        assert!(pair.stays());
    }
}

#[test]
fn an_end_that_does_not_look_for_direct_paths_connects_as_ever_and_the_other_says_so() {
    for (host, client, told) in [
        (None, Some(honest()), [true, false]),
        (Some(honest()), None, [false, true]),
        (None, None, [false, false]),
    ] {
        let mut pair = Pair::connected(host, client.as_ref());

        assert!(pair.stays());
        assert_eq!(pair.going().map(|going| going.is_path_declined), told);
    }
}

#[test]
fn an_address_inside_a_network_is_not_taken_from_a_peer() {
    let careful = Direct {
        anywhere: false,
        ..honest()
    };

    let mut pair = Pair::connected(Some(careful), Some(&honest()));

    assert!(pair.stays());
}

#[test]
fn a_client_the_host_does_not_know_stays_where_it_is_and_costs_it_nothing() {
    let (host, asked) = counted();

    // Between two that know each other this finds a path.
    let mut pair = Pair::connected_to_a_host_that(|| false, Some(host), Some(&honest()));

    assert!(pair.stays());
    assert_eq!(asked.load(Ordering::Relaxed), 0, "the host helped");
}

#[test]
fn a_client_that_is_forgotten_while_a_path_is_looked_for_stays_where_it_is() {
    // Known when it asks for a path, and not once the path is there.
    let looked = AtomicU32::new(0);
    let knows = move || looked.fetch_add(1, Ordering::Relaxed) < 1;

    let mut pair = Pair::connected_to_a_host_that(knows, Some(honest()), Some(&honest()));

    assert!(pair.stays());
}

#[test]
fn the_socket_of_a_direct_path_is_for_one_client_only() {
    let identity = Identity::generate().unwrap();
    let config = tls::server(&identity, LIMITS, false).unwrap();
    let endpoint = Endpoint::open(LOCALHOST, Some(config)).unwrap();
    let address = endpoint.quic.local_addr().unwrap();
    let fingerprint = identity.fingerprint();

    let stranger = thread::spawn(move || {
        let own = Identity::generate().unwrap();
        connect([address], fingerprint, &own, LIMITS)
    });
    let accepted = endpoint.runtime.block_on(async {
        let waited = Duration::from_millis(500);
        timeout(waited, accept_only(&endpoint, NOBODY.into())).await
    });

    assert!(accepted.is_err(), "a stranger was let in");
    drop(endpoint);
    assert!(stranger.join().unwrap().is_err());
}

#[test]
fn a_path_over_which_another_identity_is_proved_is_not_taken() {
    let identity = Identity::generate().unwrap();
    let mut listener =
        QuicListener::bind_with_direct_paths(LOCALHOST, &identity, LIMITS, honest(), |_| true)
            .unwrap();
    let address = listener.local_address();
    let (asks, another) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let config = |who, direct| {
        let config = tls::client(Some(identity.fingerprint()), who, LIMITS, direct);
        config.unwrap().0
    };
    let endpoint = Endpoint::open(LOCALHOST, None).unwrap();
    let first = endpoint.runtime.block_on(async {
        let connecting = endpoint
            .quic
            .connect_with(config(&asks, true), address, SERVER_NAME);
        connecting.unwrap().await.unwrap()
    });

    let accepted = listener.accept(PATIENCE).expect("no client arrived");
    assert_eq!(accepted.client, asks.fingerprint());

    // The client has proved who it is before the host can refuse it.
    let found = to_the_host(
        &Searched::from_the_start(first.clone()),
        Duration::ZERO,
        &honest(),
        config(&another, false),
    )
    .expect("no path was found");

    let refused = endpoint
        .runtime
        .block_on(async { timeout(PATIENCE, found.connection.closed()).await });
    assert!(refused.is_ok(), "another client goes on with the stream");
    // The one that asked is served all the same.
    assert_eq!(accepted.connection.route.now().by, By::Address);
    assert_eq!(first.close_reason(), None);
}

#[test]
fn clients_that_would_go_over_to_a_path_and_leave_free_their_places() {
    let identity = Identity::generate().unwrap();
    let mut listener =
        QuicListener::bind_with_direct_paths(LOCALHOST, &identity, LIMITS, honest(), |_| true)
            .unwrap();
    let address = listener.local_address();
    let own = Identity::generate().unwrap();
    let (config, _) = tls::client(Some(identity.fingerprint()), &own, LIMITS, true).unwrap();

    // They connect, and are gone without a word about a path.
    for _ in 0..2 * super::super::config::WAITING_FROM_ONE_ADDRESS {
        let endpoint = Endpoint::open(LOCALHOST, None).unwrap();
        endpoint.runtime.block_on(async {
            let connecting = endpoint
                .quic
                .connect_with(config.clone(), address, SERVER_NAME);
            connecting.unwrap().await.unwrap();
        });
    }

    let _client = connect([address], identity.fingerprint(), &own, LIMITS).unwrap();
    assert!(listener.accept(PATIENCE).is_some());
}

#[test]
fn only_addresses_of_the_internet_are_public() {
    let is = |text: &str| is_public(text.parse().unwrap());

    for public in ["8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1"] {
        assert!(is(public), "{public}");
    }
    for inside in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "100.127.255.1",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.168.1.1",
        "224.0.0.1",
        "255.255.255.255",
    ] {
        assert!(!is(inside), "{inside}");
    }
}

/// The least that a path took there and back, checked against a first
/// connection of 60 ms, to a peer that answers the first `late` checks
/// 100 ms late and the others at once, by an attempt that ends after `silence`.
fn checked_with_late_answers(late: usize, silence: Duration) -> Option<Duration> {
    let runtime = Endpoint::runtime().unwrap();
    let wait = move |answered| Duration::from_millis(if answered < late { 100 } else { 0 });
    checked_with_answers(wait, silence, &runtime)
}

/// The same with a peer that waits `long` before each answer.
fn checked_with_answers_after(
    long: Duration,
    silence: Duration,
    runtime: &Runtime,
) -> Option<Duration> {
    checked_with_answers(move |_| long, silence, runtime)
}

/// The same with a peer that waits before each answer as `waits` says, which is
/// told how many there were before.
fn checked_with_answers(
    waits: impl Fn(usize) -> Duration + Send + 'static,
    silence: Duration,
    runtime: &Runtime,
) -> Option<Duration> {
    let mut path = runtime.block_on(async { Path::from_port(0) }).unwrap();
    let peer = UdpSocket::bind(LOCALHOST).unwrap();
    let SocketAddr::V4(at) = peer.local_addr().unwrap() else {
        unreachable!("the peer is on IPv4");
    };
    // It ends once nobody has checked for a while.
    peer.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let answering = thread::spawn(move || {
        let mut buffer = [0; 512];
        let mut answered = 0;
        while let Ok((len, from)) = peer.recv_from(&mut buffer) {
            let Some(Message::Request(transaction)) = Message::read(&buffer[..len]) else {
                continue;
            };
            let answer = Message::Answer(transaction, at).write();
            let peer = peer.try_clone().unwrap();
            let wait = waits(answered);
            answered += 1;
            thread::spawn(move || {
                thread::sleep(wait);
                let _ = peer.send_to(&answer, from);
            });
        }
    });

    let least = runtime.block_on(checked(&mut path, at, Duration::from_millis(60), silence));
    drop(path);
    answering.join().unwrap();
    least
}

#[test]
fn a_path_is_not_given_up_for_an_answer_that_was_late() {
    let least = checked_with_late_answers(4, ATTEMPT_TIMEOUT).unwrap();

    assert!(least < Duration::from_millis(60), "{least:?}");
}

#[test]
fn a_path_whose_every_answer_is_late_is_the_slower_one() {
    let least = checked_with_late_answers(usize::MAX, ATTEMPT_TIMEOUT).unwrap();

    assert!(least >= Duration::from_millis(100), "{least:?}");
}

#[test]
fn a_packet_of_quic_is_left_in_the_socket_and_a_check_is_not() {
    let runtime = Endpoint::runtime().unwrap();
    runtime.block_on(async {
        let mut path = Path::from_port(0).unwrap();
        let peer = UdpSocket::bind(LOCALHOST).unwrap();
        let SocketAddr::V4(from) = peer.local_addr().unwrap() else {
            unreachable!("the peer is on IPv4");
        };
        let port = path.port();
        let stranger = UdpSocket::bind(LOCALHOST).unwrap();
        stranger
            .send_to(&[0x55; 100], (Ipv4Addr::LOCALHOST, port))
            .unwrap();
        let check = Message::Request([1; 12]).write();
        peer.send_to(&check, (Ipv4Addr::LOCALHOST, port)).unwrap();
        peer.send_to(&[0xC0; 1_200], (Ipv4Addr::LOCALHOST, port))
            .unwrap();

        let heard = timeout(PATIENCE, path.hear(from)).await.unwrap();

        assert_eq!(heard, Heard::Quic);
        let socket = path.into_socket().unwrap().udp;
        let mut buffer = [0; 2_048];
        let (len, sender) = socket.recv_from(&mut buffer).unwrap();
        assert_eq!((len, sender), (1_200, from.into()));
        // The check was answered, among those of this side.
        peer.set_read_timeout(Some(PATIENCE)).unwrap();
        let answered = std::iter::from_fn(|| {
            peer.recv_from(&mut buffer).ok().map(|(len, _)| {
                assert!(is_stun(&buffer[..len]));
                Message::read(&buffer[..len])
            })
        })
        .any(|message| message == Some(Message::Answer([1; 12], from)));
        assert!(answered);
    });
}

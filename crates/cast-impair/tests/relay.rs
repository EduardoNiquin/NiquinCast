//! Checks of a relay over the loopback interface, between sockets that
//! stand for a client and a host.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use cast_impair::{Conditions, Jitter, Link, Loss, Relay, Way};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Longer than anything a test waits for: one that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(20);

/// A link that holds nothing back.
const FAST: Conditions = Conditions {
    bytes_per_second: NonZeroU32::new(1_000_000_000).unwrap(),
    delay: Duration::ZERO,
    queue_bytes: 1 << 20,
    loss: None,
};

/// One datagram lost in `one_in`, `in_bursts_of` in a row.
fn loss(one_in: u64, in_bursts_of: u64) -> Loss {
    Loss {
        one_in: NonZeroU64::new(one_in).unwrap(),
        in_bursts_of: NonZeroU64::new(in_bursts_of).unwrap(),
        scattered: false,
    }
}

/// A socket on the loopback interface whose receives give up in time.
fn socket() -> UdpSocket {
    let socket = UdpSocket::bind(LOCALHOST).unwrap();
    socket.set_read_timeout(Some(PATIENCE)).unwrap();
    socket
}

/// The next datagram `socket` receives, and who sent it.
fn receive(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buffer = [0; 2_048];
    let (len, sender) = socket.recv_from(&mut buffer).unwrap();
    (buffer[..len].to_vec(), sender)
}

/// The first byte of the next datagram `socket` receives through `relay`.
/// If none comes, the failure says what the relay did: whether the
/// datagram was lost before the relay, in it, or after it.
fn first_byte_through(relay: &Relay, socket: &UdpSocket) -> u8 {
    let mut buffer = [0; 2_048];
    match socket.recv_from(&mut buffer) {
        Ok(_) => buffer[0],
        Err(error) => panic!(
            "no datagram came: {error}; the relay did {:?}",
            relay.totals()
        ),
    }
}

/// Waits for something that happens in the background, within reason.
fn eventually(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Runs `wait` on another thread, and fails if it does not end in time.
fn bounded<T: Send + 'static>(wait: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = done.send(wait());
    });
    result
        .recv_timeout(PATIENCE)
        .expect("the wait did not end, or it panicked")
}

/// A host, a relay in front of it as `link`, and a client that has been
/// heard from. Returns them with the address at which the host sees the
/// relay.
fn connected(link: impl Into<Link>) -> (UdpSocket, Relay, UdpSocket, SocketAddr) {
    let host = socket();
    let relay = Relay::start(LOCALHOST, host.local_addr().unwrap(), link).unwrap();
    let client = socket();
    client.send_to(b"hello", relay.address()).unwrap();
    let (_, relay_seen_by_host) = receive(&host);
    (host, relay, client, relay_seen_by_host)
}

#[test]
fn datagrams_cross_the_relay_both_ways() {
    let host = socket();
    let relay = Relay::start(LOCALHOST, host.local_addr().unwrap(), FAST).unwrap();
    let client = socket();

    client.send_to(b"hello", relay.address()).unwrap();
    let (greeting, relay_seen_by_host) = receive(&host);
    assert_eq!(greeting, b"hello");
    assert_ne!(relay_seen_by_host, client.local_addr().unwrap());

    host.send_to(b"hi there", relay_seen_by_host).unwrap();
    let (answer, sender) = receive(&client);
    assert_eq!(answer, b"hi there");
    assert_eq!(sender, relay.address());

    // A datagram is counted once it was sent on: whoever it was sent to may
    // have it before the count does.
    assert!(eventually(|| {
        let to_host = relay.totals().to_host;
        (to_host.forwarded, to_host.forwarded_bytes) == (1, 5)
    }));
    assert!(eventually(|| relay.totals().to_client.forwarded_bytes == 8));
}

#[test]
fn a_way_that_is_cut_carries_nothing_until_it_is_mended_and_the_other_goes_on() {
    let (host, relay, client, relay_seen_by_host) = connected(FAST);
    assert_eq!(relay.address_of_the_client().unwrap(), relay_seen_by_host);

    relay.cut(Way::ToHost);
    client.send_to(&[1], relay.address()).unwrap();
    host.send_to(&[2], relay_seen_by_host).unwrap();
    assert_eq!(first_byte_through(&relay, &client), 2);
    // The relay has had its time to take the first, were it to.
    thread::sleep(Duration::from_millis(100));
    relay.mend(Way::ToHost);
    client.send_to(&[3], relay.address()).unwrap();

    assert_eq!(first_byte_through(&relay, &host), 3);
}

/// How many datagrams were seen at each hop of one way: sent, taken by the
/// relay, sent on by it, and received at the other end.
type Hops = [u64; 4];

/// Sends 40 datagrams each way through a relay of its own, each alone and
/// about 50 ms after the one before it, and returns where they were seen:
/// to the host, and to the client. `place` tells links that run side by
/// side apart.
fn hops_of_lone_datagrams(place: u64) -> (Hops, Hops) {
    const COUNT: u64 = 40;
    let (host, relay, client, relay_seen_by_host) = connected(FAST);
    // Without the greeting.
    assert!(eventually(|| relay.totals().to_host.forwarded == 1));

    for index in 0..COUNT {
        thread::sleep(Duration::from_millis(45 + (index * 7 + place) % 13));
        client.send_to(&[0], relay.address()).unwrap();
        host.send_to(&[0], relay_seen_by_host).unwrap();
    }
    eventually(|| {
        let totals = relay.totals();
        (totals.to_host.forwarded, totals.to_client.forwarded) == (COUNT + 1, COUNT)
    });

    let totals = relay.totals();
    let received = |socket: &UdpSocket| {
        socket
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut waiting = 0;
        while waiting < COUNT && socket.recv_from(&mut [0; 16]).is_ok() {
            waiting += 1;
        }
        waiting
    };
    let (to_host, to_client) = (totals.to_host, totals.to_client);
    (
        [
            COUNT,
            to_host.taken - 1,
            to_host.forwarded - 1,
            received(&host),
        ],
        [
            COUNT,
            to_client.taken,
            to_client.forwarded,
            received(&client),
        ],
    )
}

/// On a machine that loses one, the failure says at which hop.
#[test]
fn a_datagram_that_comes_alone_is_carried() {
    let hops: Vec<(Hops, Hops)> = thread::scope(|scope| {
        let links: Vec<_> = (0..32)
            .map(|place| scope.spawn(move || hops_of_lone_datagrams(place)))
            .collect();
        links.into_iter().map(|link| link.join().unwrap()).collect()
    });

    assert_eq!(hops, vec![([40; 4], [40; 4]); 32]);
}

#[test]
fn a_relay_that_waits_for_a_datagram_stops_at_once() {
    let host = socket();
    for listen in [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED] {
        let relay = Relay::start(
            SocketAddr::from((listen, 0)),
            host.local_addr().unwrap(),
            FAST,
        )
        .unwrap();
        // Long enough for its threads to wait.
        thread::sleep(Duration::from_millis(100));

        let started = Instant::now();
        drop(relay);

        // One whose threads are not woken leaves them behind after 2 s.
        let took = started.elapsed();
        assert!(took < Duration::from_secs(1), "it took {took:?}");
    }
}

#[test]
fn only_the_host_is_heard_from_the_host_s_side() {
    let (host, relay, client, relay_seen_by_host) = connected(FAST);

    let stranger = socket();
    stranger.send_to(b"stranger", relay_seen_by_host).unwrap();
    host.send_to(b"host", relay_seen_by_host).unwrap();

    assert_eq!(receive(&client).0, b"host");
    assert_eq!(relay.totals().to_client.taken, 1);
}

#[test]
fn a_datagram_arrives_its_delay_after_it_was_taken() {
    const DELAY: Duration = Duration::from_millis(200);
    let (host, relay, client, _) = connected(Conditions {
        delay: DELAY,
        ..FAST
    });

    let sent = Instant::now();
    client.send_to(b"late", relay.address()).unwrap();
    let (datagram, _) = receive(&host);

    assert_eq!(datagram, b"late");
    assert!(sent.elapsed() >= DELAY, "it took {:?}", sent.elapsed());
}

#[test]
fn the_link_carries_no_more_than_its_rate() {
    // Each datagram holds the link for 50 ms.
    const LEN: usize = 1_000;
    const COUNT: u8 = 11;
    let (host, relay, client, _) = connected(Conditions {
        bytes_per_second: NonZeroU32::new(20_000).unwrap(),
        ..FAST
    });

    let sent = Instant::now();
    for index in 0..COUNT {
        client.send_to(&[index; LEN], relay.address()).unwrap();
    }
    let received: Vec<u8> = (0..COUNT).map(|_| receive(&host).0[0]).collect();

    assert_eq!(received, (0..COUNT).collect::<Vec<_>>());
    // The first is taken at once, each of the others after the one before.
    let least = Duration::from_millis(50) * u32::from(COUNT - 1);
    assert!(sent.elapsed() >= least, "they took {:?}", sent.elapsed());
}

#[test]
fn a_link_carries_at_the_rate_it_is_set_to_while_it_runs() {
    // Each datagram holds this link for half a second.
    const LEN: usize = 1_000;
    const COUNT: u8 = 11;
    let (host, relay, client, _) = connected(Conditions {
        bytes_per_second: NonZeroU32::new(2_000).unwrap(),
        ..FAST
    });

    let sent = Instant::now();
    client.send_to(&[0; LEN], relay.address()).unwrap();
    // Taken at the first rate: it holds the link for half a second after it.
    assert_eq!(receive(&host).0[0], 0);
    relay.set_rate(FAST.bytes_per_second);
    for index in 1..COUNT {
        client.send_to(&[index; LEN], relay.address()).unwrap();
    }
    let received: Vec<u8> = bounded(move || (1..COUNT).map(|_| receive(&host).0[0]).collect());

    assert_eq!(received, (1..COUNT).collect::<Vec<_>>());
    // The first still held the link for its half second; at the first
    // rate the others would have taken five seconds more.
    let took = sent.elapsed();
    assert!(took >= Duration::from_millis(500), "they took {took:?}");
    assert!(took < Duration::from_secs(5), "they took {took:?}");
}

#[test]
fn a_full_queue_drops_what_arrives_and_counts_it() {
    // A datagram of 1000 bytes holds this link for four seconds, and three
    // of them fill its queue.
    let (host, relay, client, _) = connected(Conditions {
        bytes_per_second: NonZeroU32::new(250).unwrap(),
        queue_bytes: 3_000,
        ..FAST
    });
    // The greeting of five bytes is through. This one keeps the link busy.
    client.send_to(&[0; 1_000], relay.address()).unwrap();
    assert_eq!(receive(&host).0, [0; 1_000]);

    for index in 1..=10 {
        client.send_to(&[index; 1_000], relay.address()).unwrap();
    }

    assert!(
        eventually(|| relay.totals().to_host.overflowed >= 7),
        "{:?}",
        relay.totals()
    );
    // What fits waits its turn instead.
    thread::sleep(Duration::from_millis(200));
    assert_eq!(relay.totals().to_host.overflowed, 7);
}

#[test]
fn losses_fall_on_the_same_datagrams_every_time() {
    let lossy = Conditions {
        // Two in a row of every ten.
        loss: Some(loss(5, 2)),
        ..FAST
    };
    let (host, relay, client, relay_seen_by_host) = connected(lossy);

    for index in 1..=20_u8 {
        host.send_to(&[index], relay_seen_by_host).unwrap();
    }
    let received: Vec<u8> = (0..16).map(|_| receive(&client).0[0]).collect();

    let expected: Vec<u8> = (1..=8).chain(11..=18).collect();
    assert_eq!(received, expected);
    assert!(eventually(|| relay.totals().to_client.lost == 4));
    // What the client sends is lost only when the link is told to.
    assert_eq!(relay.totals().to_host.lost, 0);
}

#[test]
fn losses_on_the_way_to_the_host_fall_where_they_are_chosen() {
    let link = Link {
        // One in four of what the host sends.
        conditions: Conditions {
            loss: Some(loss(4, 1)),
            ..FAST
        },
        // Two in a row of every ten of what the client sends.
        loss_to_host: Some(loss(5, 2)),
        jitter: None,
    };
    // The client's greeting is the first datagram of its way.
    let (host, relay, client, relay_seen_by_host) = connected(link);

    for index in 1..=19_u8 {
        client.send_to(&[index], relay.address()).unwrap();
    }
    let to_host: Vec<u8> = (0..15).map(|_| receive(&host).0[0]).collect();
    for index in 1..=8_u8 {
        host.send_to(&[index], relay_seen_by_host).unwrap();
    }
    let to_client: Vec<u8> = (0..6).map(|_| receive(&client).0[0]).collect();

    let expected: Vec<u8> = (1..=7).chain(10..=17).collect();
    assert_eq!(to_host, expected);
    assert_eq!(to_client, [1, 2, 3, 5, 6, 7]);
    assert!(
        eventually(|| {
            let totals = relay.totals();
            (totals.to_host.lost, totals.to_client.lost) == (4, 2)
        }),
        "{:?}",
        relay.totals()
    );
}

/// A link that delays each datagram by 100 ms and by up to a second more,
/// letting one overtake another or not. The first datagram of each way
/// takes 883 ms more, the second 566 ms.
fn varying(reorders: bool) -> Link {
    Link {
        conditions: Conditions {
            delay: Duration::from_millis(100),
            ..FAST
        },
        loss_to_host: None,
        jitter: Some(Jitter {
            up_to: Duration::from_secs(1),
            reorders,
        }),
    }
}

/// Sends two datagrams each way through a relay as `link`, the client's
/// first, and returns them in the order each end received them. Each
/// arrives no sooner than the delay of the link after it was sent.
fn two_each_way(link: Link) -> (Vec<u8>, Vec<u8>) {
    let host = socket();
    let relay = Relay::start(LOCALHOST, host.local_addr().unwrap(), link).unwrap();
    let client = socket();
    let delay = link.conditions.delay;

    let sent = Instant::now();
    client.send_to(&[0], relay.address()).unwrap();
    client.send_to(&[1], relay.address()).unwrap();
    let (first, relay_seen_by_host) = receive(&host);
    assert!(sent.elapsed() >= delay, "it took {:?}", sent.elapsed());
    let to_host = vec![first[0], first_byte_through(&relay, &host)];

    let sent = Instant::now();
    host.send_to(&[0], relay_seen_by_host).unwrap();
    host.send_to(&[1], relay_seen_by_host).unwrap();
    let first = first_byte_through(&relay, &client);
    assert!(sent.elapsed() >= delay, "it took {:?}", sent.elapsed());
    let to_client = vec![first, first_byte_through(&relay, &client)];

    (to_host, to_client)
}

#[test]
fn a_datagram_delayed_less_overtakes_one_before_it_when_the_link_reorders() {
    // The second is due 317 ms before the first, far more than lies
    // between the moments the link takes them.
    assert_eq!(two_each_way(varying(true)), (vec![1, 0], vec![1, 0]));
}

#[test]
fn a_datagram_delayed_less_waits_for_those_before_it_on_a_link_that_keeps_order() {
    assert_eq!(two_each_way(varying(false)), (vec![0, 1], vec![0, 1]));
}

#[test]
fn a_filter_keeps_from_the_link_what_it_refuses() {
    let host = socket();
    let refuse_zeros = |way, datagram: &[u8]| way == Way::ToHost || datagram != [0];
    let relay = Relay::filtered(LOCALHOST, host.local_addr().unwrap(), FAST, refuse_zeros).unwrap();
    let client = socket();
    client.send_to(&[0], relay.address()).unwrap();
    let (_, relay_seen_by_host) = receive(&host);

    host.send_to(&[0], relay_seen_by_host).unwrap();
    host.send_to(&[1], relay_seen_by_host).unwrap();

    assert_eq!(receive(&client).0, [1]);
    // The count follows the datagram, which the client may have first.
    assert!(eventually(|| relay.totals().to_client.forwarded == 1));
    let to_client = relay.totals().to_client;
    assert_eq!((to_client.forwarded, to_client.lost), (1, 0));
}

#[test]
fn a_new_client_takes_over_from_one_that_left() {
    let (host, relay, first, relay_seen_by_host) = connected(FAST);
    host.send_to(b"to the first", relay_seen_by_host).unwrap();
    assert_eq!(receive(&first).0, b"to the first");

    // Sent to an address where nobody listens any more. On Windows the
    // system says so at the relay's next receive, as an error.
    drop(first);
    host.send_to(b"to nobody", relay_seen_by_host).unwrap();
    assert!(eventually(|| relay.totals().to_client.forwarded == 2));

    let second = socket();
    second.send_to(b"second", relay.address()).unwrap();
    assert_eq!(receive(&host).0, b"second");
    host.send_to(b"to the second", relay_seen_by_host).unwrap();
    assert_eq!(receive(&second).0, b"to the second");
}

#[test]
fn a_host_that_was_not_there_is_reached_once_it_is() {
    // An address where nobody listens, for now.
    let address = socket().local_addr().unwrap();
    let relay = Relay::start(LOCALHOST, address, FAST).unwrap();
    let client = socket();
    client
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();

    // The system answers that nobody is there, and the relay's socket
    // towards the host reports it, at a receive or at a send.
    client.send_to(b"too early", relay.address()).unwrap();
    assert!(eventually(|| relay.totals().to_host.forwarded == 1));
    thread::sleep(Duration::from_millis(100));

    let host = UdpSocket::bind(address).unwrap();
    host.set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    // As a client of QUIC does, it says it again until it is heard.
    let mut heard_from = None;
    eventually(|| {
        client.send_to(b"anybody?", relay.address()).unwrap();
        heard_from = host.recv_from(&mut [0; 64]).ok().map(|(_, sender)| sender);
        heard_from.is_some()
    });
    let relay_seen_by_host = heard_from.expect("the host never heard the client");

    host.send_to(b"here", relay_seen_by_host).unwrap();
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    assert_eq!(receive(&client).0, b"here");
}

#[test]
fn serving_stops_when_asked_and_says_what_it_did() {
    let (host, relay, client, _) = connected(FAST);
    client.send_to(b"once more", relay.address()).unwrap();
    assert_eq!(receive(&host).0, b"once more");
    let (stop, stopped) = mpsc::channel();

    stop.send(()).unwrap();
    let totals = bounded(move || relay.serve(&stopped));

    assert_eq!(totals.to_host.forwarded, 2);
    assert_eq!(totals.to_client.forwarded, 0);
}

#[test]
fn a_relay_that_is_dropped_lets_go_of_its_address() {
    let (_host, relay, _client, _) = connected(FAST);
    let address = relay.address();

    bounded(move || drop(relay));

    UdpSocket::bind(address).unwrap();
}

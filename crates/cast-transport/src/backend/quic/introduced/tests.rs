use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

use super::super::direct::tests::{NOBODY, honest, stun_server_that_says};
use super::*;
use crate::backend::quic::QuicListener;
use crate::testing::{PATIENCE, bounded};
use crate::{Accepted, Delivery, Listener, Received};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

const LIMITS: ReceiveLimits = ReceiveLimits {
    reliable: 1024,
    unreliable: 1024,
    tailroom: 0,
};

/// Long enough for somebody who is let in to be there.
const A_MOMENT: Duration = Duration::from_millis(300);

/// Room in a pipe for all that the two say.
const ROOM: usize = 64 * 1024;

/// A host, and a client that it may know.
struct Pair {
    listener: QuicListener,
    introducer: Introducer,
    host: Identity,
    client: Identity,
}

impl Pair {
    /// A host that `knows` whoever comes, or not, whenever it wants to know.
    fn of_a_host_that(knows: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let [host, client] = [(); 2].map(|()| Identity::generate().unwrap());
        let listener = QuicListener::bind(LOCALHOST, &host, LIMITS).unwrap();
        let introducer = listener.introducer(&host, honest(), move |_| knows());
        Self {
            introducer: introducer.unwrap(),
            listener,
            host,
            client,
        }
    }

    /// What becomes of the client, which looks for a path as `direct` says
    /// and has `pipe`.
    fn connect(&self, pipe: DuplexStream, direct: Direct) -> Result<Connection, TransportError> {
        let host = self.host.fingerprint();
        thread::scope(|threads| {
            let (done, outcome) = mpsc::channel();
            threads.spawn(move || {
                let connected = connect_introduced(pipe, host, &self.client, LIMITS, &direct);
                let _ = done.send(connected);
            });
            outcome.recv_timeout(PATIENCE).expect("the client hangs")
        })
    }

    /// Like [`connect`](Self::connect), by a pipe that leads to the host.
    fn introduced(&self, direct: Direct) -> Result<Connection, TransportError> {
        let (one, other) = duplex(ROOM);
        self.introducer.introduce(other);
        self.connect(one, direct)
    }

    fn accepted(&mut self, patience: Duration) -> Option<Accepted> {
        self.listener.accept(patience)
    }
}

fn says(from: &mut Connection, to: &mut Connection) {
    let sent = b"a word".to_vec();
    from.sender.send(Delivery::Reliable, sent.clone()).unwrap();
    let received = to.receiver.recv(PATIENCE);
    assert!(matches!(received, Ok(Received::Message(message, _)) if message == sent));
}

/// Carries what each of two ends says to the other, one read at a time, as
/// `carry` makes it of the number of the read and of what was read. Ends when
/// either is gone.
fn carried_by(
    mut carry: impl FnMut(usize, &mut Vec<u8>) + Send + 'static,
) -> (DuplexStream, DuplexStream) {
    let ((client, mut to_client), (host, mut to_host)) = (duplex(ROOM), duplex(ROOM));
    thread::spawn(move || {
        let runtime = Endpoint::runtime().unwrap();
        runtime.block_on(async {
            for number in 0.. {
                let [mut out, mut back] = [(); 2].map(|()| vec![0; ROOM]);
                let (read, mut passed, to) = tokio::select! {
                    read = to_client.read(&mut out) => (read, out, &mut to_host),
                    read = to_host.read(&mut back) => (read, back, &mut to_client),
                };
                let Ok(1..) = read else { return };
                passed.truncate(read.unwrap());
                carry(number, &mut passed);
                if to.write_all(&passed).await.is_err() {
                    return;
                }
            }
        });
    });
    (client, host)
}

#[test]
fn two_that_share_nothing_but_a_pipe_are_connected_and_do_without_it() {
    let mut pair = Pair::of_a_host_that(|| true);

    let mut client = pair.introduced(honest()).unwrap();
    let accepted = pair.accepted(PATIENCE).expect("no client arrived");

    assert_eq!(accepted.client, pair.client.fingerprint());
    let mut host = accepted.connection;
    // Longer than either would wait for the other to say more in the pipe.
    says(&mut client, &mut host);
    says(&mut host, &mut client);
    client.sender.close().unwrap();
    assert!(matches!(host.receiver.recv(PATIENCE), Ok(Received::Ended)));
}

#[test]
fn a_client_that_was_introduced_outlives_the_listener_and_can_be_hung_up_on() {
    let mut pair = Pair::of_a_host_that(|| true);
    let mut client = pair.introduced(honest()).unwrap();
    let mut accepted = pair.accepted(PATIENCE).expect("no client arrived");

    drop(pair);
    says(&mut client, &mut accepted.connection);
    accepted.hang_up.hang_up();

    let lost = bounded(move || client.receiver.recv(PATIENCE));
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
}

#[test]
fn whoever_answers_in_the_place_of_the_host_is_refused() {
    let pair = Pair::of_a_host_that(|| true);
    let another = Pair::of_a_host_that(|| true);
    let (one, other) = duplex(ROOM);
    another.introducer.introduce(other);

    let refused = pair.connect(one, honest()).unwrap_err();

    let proved = another.host.fingerprint().to_string();
    assert!(refused.to_string().contains(&proved), "{refused}");
}

#[test]
fn a_client_that_the_host_does_not_know_is_told_nothing_and_not_let_in() {
    let mut pair = Pair::of_a_host_that(|| false);

    let refused = pair.introduced(honest());

    assert!(matches!(refused, Err(TransportError::Connect(_))));
    assert!(pair.accepted(A_MOMENT).is_none());
}

#[test]
fn a_client_that_is_forgotten_while_its_path_opens_is_not_let_in() {
    // Known in the pipe, and no more once it comes by the path.
    let looked = AtomicU32::new(0);
    let mut pair = Pair::of_a_host_that(move || looked.fetch_add(1, Ordering::Relaxed) < 1);

    // It is done with the handshake before the host turns it away.
    let mut client = pair.introduced(honest()).unwrap();

    assert!(pair.accepted(A_MOMENT).is_none());
    let lost = bounded(move || client.receiver.recv(PATIENCE));
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
}

#[test]
fn a_client_hears_in_words_that_no_path_opened() {
    let mut pair = Pair::of_a_host_that(|| true);
    let mistaken = stun_server_that_says(|_| NOBODY);
    let unseen = NOBODY.to_string();

    for (server, why) in [
        (mistaken, "let nothing through"),
        (unseen, "no STUN server"),
    ] {
        let direct = Direct::within_this_machine(vec![server], 0);
        let failed = pair.introduced(direct).unwrap_err().to_string();
        assert!(failed.contains(why), "{failed}");
    }
    assert!(pair.accepted(A_MOMENT).is_none());
}

#[test]
fn whoever_carries_the_pipe_reads_no_address_in_it_and_can_change_none() {
    let mut pair = Pair::of_a_host_that(|| true);
    let (passes, passed) = mpsc::channel();
    let (one, other) = carried_by(move |_, bytes| {
        let _ = passes.send(bytes.clone());
    });
    pair.introducer.introduce(other);
    let _client = pair.connect(one, honest()).unwrap();
    assert!(pair.accepted(PATIENCE).is_some());

    // Every end is at this address.
    let everything: Vec<Vec<u8>> = passed.try_iter().collect();
    let address = Ipv4Addr::LOCALHOST.octets();
    let seen = |bytes: &Vec<u8>| bytes.windows(4).any(|part| part == address);
    assert!(!everything.iter().any(seen));
    assert!(everything.len() > 3, "the two said more than this");

    // Whichever of the things they say is changed, no connection comes of it.
    // How many that are is not the same each time.
    let mut changes = 0;
    for changed in 0..everything.len() {
        let (changes_it, was_changed) = mpsc::channel();
        let (one, other) = carried_by(move |number, bytes| {
            if number == changed {
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                let _ = changes_it.send(());
            }
        });
        pair.introducer.introduce(other);
        let outcome = pair.connect(one, honest());
        if was_changed.try_recv().is_ok() {
            changes += 1;
            assert!(outcome.is_err(), "{changed} was changed, and it connected");
        }
    }
    assert!(changes > 3, "only {changes} were changed");
}

#[test]
fn few_are_met_at_once_and_one_beyond_them_is_let_go_of() {
    let pair = Pair::of_a_host_that(|| true);
    // They say nothing, and are waited for.
    let silent: Vec<DuplexStream> = (0..INTRODUCED_CLIENTS)
        .map(|_| {
            let (one, other) = duplex(ROOM);
            pair.introducer.introduce(other);
            one
        })
        .collect();

    let started = std::time::Instant::now();
    let refused = pair.introduced(honest());

    assert!(refused.is_err());
    assert!(started.elapsed() < WORD_TIMEOUT / 2);
    drop(silent);
    // The places are free again once those have left.
    let deadline = std::time::Instant::now() + PATIENCE;
    while pair.introduced(honest()).is_err() {
        assert!(std::time::Instant::now() < deadline, "no place was freed");
        thread::sleep(Duration::from_millis(10));
    }
}

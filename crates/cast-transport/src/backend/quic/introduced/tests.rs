use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

use super::super::direct::tests::{NOBODY, counted, honest, stun_server_that_says};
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
        Self::looking(Some(honest()), knows)
    }

    /// The same, whose host looks for a path as `direct` says, or for none.
    fn looking(direct: Option<Direct>, knows: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let [host, client] = [(); 2].map(|()| Identity::generate().unwrap());
        let listener = QuicListener::bind(LOCALHOST, &host, LIMITS).unwrap();
        let introducer = listener.introducer(&host, direct, move |_| knows());
        Self {
            introducer: introducer.unwrap(),
            listener,
            host,
            client,
        }
    }

    /// What becomes of the client, which looks for a path as `direct` says
    /// and has `pipe`.
    fn connect(
        &self,
        pipe: DuplexStream,
        direct: Option<Direct>,
    ) -> Result<Connection, TransportError> {
        let host = self.host.fingerprint();
        thread::scope(|threads| {
            let (done, outcome) = mpsc::channel();
            threads.spawn(move || {
                let connected = connect_introduced(
                    Introduced::Pipe(pipe),
                    host,
                    &self.client,
                    LIMITS,
                    direct.as_ref(),
                );
                let _ = done.send(connected);
            });
            outcome.recv_timeout(PATIENCE).expect("the client hangs")
        })
    }

    /// Like [`connect`](Self::connect), by a pipe that leads to the host.
    fn introduced(&self, direct: Option<Direct>) -> Result<Connection, TransportError> {
        let (one, other) = duplex(ROOM);
        let client = self.client.fingerprint();
        self.introducer.introduce(client, Introduced::Pipe(other));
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

/// Proves `client` to the host of `pair` in a pipe, naming `protocols`, and
/// says nothing more in it.
async fn proves(
    pair: &Pair,
    client: &Identity,
    protocols: &[&[u8]],
) -> tokio_rustls::client::TlsStream<DuplexStream> {
    let (one, other) = duplex(ROOM);
    let who = client.fingerprint();
    pair.introducer.introduce(who, Introduced::Pipe(other));
    let host = Some(pair.host.fingerprint());
    let (config, _) = proofs::client(host, client, protocols).unwrap();
    let name = ServerName::try_from(SERVER_NAME).unwrap();
    let connecting = TlsConnector::from(Arc::new(config)).connect(name, one);
    connecting.await.unwrap()
}

/// Whether the host lets go of `pipe` within `patience`.
async fn is_let_go_of(pipe: &mut (impl AsyncRead + Unpin), patience: Duration) -> bool {
    let mut said = Vec::new();
    timeout(patience, pipe.read_to_end(&mut said)).await.is_ok()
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
fn where_one_of_the_two_looks_for_no_path_a_pipe_leads_nowhere_and_the_client_hears_whose_wish_it_is()
 {
    let (looks, asked) = counted();

    let refused = Pair::of_a_host_that(|| true).introduced(None);
    assert!(
        matches!(refused, Err(TransportError::PathOff { by_the_host: false })),
        "{refused:?}"
    );

    let mut pair = Pair::looking(None, || true);
    let refused = pair.introduced(Some(looks));
    assert!(
        matches!(refused, Err(TransportError::PathOff { by_the_host: true })),
        "{refused:?}"
    );
    assert!(pair.accepted(A_MOMENT).is_none());
    // The client did, whose user wants a path, once for each of its two ends.
    assert_eq!(asked.load(Ordering::Relaxed), 2);
}

#[test]
fn two_that_share_nothing_but_a_pipe_are_connected_and_do_without_it() {
    let mut pair = Pair::of_a_host_that(|| true);

    let mut client = pair.introduced(Some(honest())).unwrap();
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
    let mut client = pair.introduced(Some(honest())).unwrap();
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
    let client = pair.client.fingerprint();
    another
        .introducer
        .introduce(client, Introduced::Pipe(other));

    let refused = pair.connect(one, Some(honest())).unwrap_err();

    let proved = another.host.fingerprint().to_string();
    assert!(refused.to_string().contains(&proved), "{refused}");
}

#[test]
fn a_client_that_the_host_does_not_know_is_told_nothing_and_not_let_in() {
    let mut pair = Pair::of_a_host_that(|| false);

    let refused = pair.introduced(Some(honest()));

    assert!(matches!(refused, Err(TransportError::Connect(_))));
    assert!(pair.accepted(A_MOMENT).is_none());
}

#[test]
fn a_client_that_is_forgotten_while_its_path_opens_is_not_let_in() {
    // Known in the pipe, and no more once it comes by the path.
    let looked = AtomicU32::new(0);
    let mut pair = Pair::of_a_host_that(move || looked.fetch_add(1, Ordering::Relaxed) < 1);

    // It is done with the handshake before the host turns it away.
    let mut client = pair.introduced(Some(honest())).unwrap();

    assert!(pair.accepted(A_MOMENT).is_none());
    let lost = bounded(move || client.receiver.recv(PATIENCE));
    assert!(matches!(lost, Err(TransportError::Lost(_))), "{lost:?}");
}

#[test]
fn a_client_hears_in_words_that_no_path_opened() {
    let mistaken = stun_server_that_says(|_| NOBODY);
    let unseen = NOBODY.to_string();

    for (server, why) in [
        (mistaken, "let nothing through"),
        (unseen, "no STUN server"),
    ] {
        // Another host each time: this one may be busy yet with the client
        // that has just failed.
        let mut pair = Pair::of_a_host_that(|| true);
        let direct = Direct::within_this_machine(vec![server], 0);
        let failed = pair.introduced(Some(direct)).unwrap_err().to_string();
        assert!(failed.contains(why), "{failed}");
        assert!(pair.accepted(A_MOMENT).is_none());
    }
}

#[test]
fn whoever_carries_the_pipe_reads_no_address_in_it_and_can_change_none() {
    let mut pair = Pair::of_a_host_that(|| true);
    let (note, carried) = mpsc::channel();
    let (one, other) = carried_by(move |_, bytes| {
        let _ = note.send(bytes.clone());
    });
    let client = pair.client.fingerprint();
    pair.introducer.introduce(client, Introduced::Pipe(other));
    let _client = pair.connect(one, Some(honest())).unwrap();
    assert!(pair.accepted(PATIENCE).is_some());

    // Every end is at this address.
    let everything: Vec<Vec<u8>> = carried.try_iter().collect();
    let address = Ipv4Addr::LOCALHOST.octets();
    let seen = |bytes: &Vec<u8>| bytes.windows(4).any(|part| part == address);
    assert!(!everything.iter().any(seen));
    assert!(everything.len() > 3, "the two said more than this");

    // Whichever of the things they say is changed, no connection comes of it.
    // How many that are is not the same each time.
    let mut changes = 0;
    for changed in 0..everything.len() {
        let (note, noted) = mpsc::channel();
        let (one, other) = carried_by(move |number, bytes| {
            if number == changed {
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                let _ = note.send(());
            }
        });
        // Another host each time: this one may be busy yet with the client
        // whose words were changed before.
        let pair = Pair::of_a_host_that(|| true);
        let client = pair.client.fingerprint();
        pair.introducer.introduce(client, Introduced::Pipe(other));
        let outcome = pair.connect(one, Some(honest()));
        if noted.try_recv().is_ok() {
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
    let silent = [1, 2, 3, 4].map(|number| {
        let (one, other) = duplex(ROOM);
        let client = Fingerprint::from([number; 32]);
        pair.introducer.introduce(client, Introduced::Pipe(other));
        one
    });
    assert_eq!(silent.len(), INTRODUCED_CLIENTS);

    let started = std::time::Instant::now();
    let refused = pair.introduced(Some(honest()));

    assert!(refused.is_err());
    assert!(started.elapsed() < WORD_TIMEOUT / 2);
    drop(silent);
    // The places are free again once those have left.
    let deadline = std::time::Instant::now() + PATIENCE;
    while pair.introduced(Some(honest())).is_err() {
        assert!(std::time::Instant::now() < deadline, "no place was freed");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_client_that_is_being_met_takes_no_place_of_another() {
    let mut pair = Pair::of_a_host_that(|| true);
    let another = Identity::generate().unwrap();
    let runtime = Endpoint::runtime().unwrap();

    // As many as there are places, all of one client that says no more, or
    // nothing at all.
    let _held = runtime.block_on(async {
        let mut met = proves(&pair, &another, &[INTRODUCED_ALPN]).await;
        // Less for all of them than the host waits for a word.
        let patience = WORD_TIMEOUT / 5;
        for _ in 1..INTRODUCED_CLIENTS {
            let (mut one, other) = duplex(ROOM);
            let client = another.fingerprint();
            pair.introducer.introduce(client, Introduced::Pipe(other));
            assert!(is_let_go_of(&mut one, patience).await);
        }
        assert!(!is_let_go_of(&mut met, patience).await);
        met
    });

    // Whoever has been met can be met again.
    for _ in 0..2 {
        let _client = pair.introduced(Some(honest())).unwrap();
        let accepted = pair.accepted(PATIENCE).expect("no client arrived");
        assert_eq!(accepted.client, pair.client.fingerprint());
    }
}

#[test]
fn whoever_proves_another_identity_than_was_introduced_is_not_let_in() {
    let mut pair = Pair::of_a_host_that(|| true);
    let (one, other) = duplex(ROOM);
    let another = Identity::generate().unwrap().fingerprint();
    pair.introducer.introduce(another, Introduced::Pipe(other));

    let refused = pair.connect(one, Some(honest()));

    assert!(matches!(refused, Err(TransportError::Connect(_))));
    assert!(pair.accepted(A_MOMENT).is_none());
}

#[test]
fn whoever_does_not_name_the_protocol_is_let_go_of() {
    let pair = Pair::of_a_host_that(|| true);
    let runtime = Endpoint::runtime().unwrap();

    runtime.block_on(async {
        let mut silent = proves(&pair, &pair.client, &[]).await;
        assert!(is_let_go_of(&mut silent, WORD_TIMEOUT / 2).await);
    });
}

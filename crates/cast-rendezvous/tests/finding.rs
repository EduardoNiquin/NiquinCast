//! A host and a client that find each other through a server, all of them
//! real, on the loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use cast_identity::{Fingerprint, Identity, tls};
use cast_rendezvous::{
    FindError, Introduction, Met, Presence, ReachError, Server, ServerAddress, ShortName,
    Strangers, find, find_by_name,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpSocket, TcpStream};
use tokio::runtime::Runtime;
use tokio_rustls::TlsConnector;

/// Longer than anything a test waits for: one that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(20);

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;

/// Another address of this machine.
const ELSEWHERE: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

fn identity() -> Identity {
    Identity::generate().unwrap()
}

/// A server on `port`, or on any if that is 0, and where to find it.
fn server_on(port: u16, identity: &Identity, hosts: Vec<Fingerprint>) -> (Server, ServerAddress) {
    let server = Server::start((LOCALHOST, port).into(), identity, hosts, None).unwrap();
    let address = address_of(server.local_address(), identity.fingerprint());
    (server, address)
}

fn address_of(address: SocketAddr, fingerprint: Fingerprint) -> ServerAddress {
    format!("{address}/{fingerprint}").parse().unwrap()
}

/// A host that is found through a server by whoever it knows, and the ends
/// of the pipes to them.
struct Host {
    identity: Identity,
    presence: Presence,
    pipes: mpsc::Receiver<DuplexStream>,
}

impl Host {
    fn known_to(server: &ServerAddress, clients: &[&Identity]) -> Self {
        let identity = identity();
        let clients: Vec<_> = clients.iter().map(|client| client.fingerprint()).collect();
        let (came, pipes) = mpsc::channel();
        let is_known = move |client| clients.contains(&client);
        let meet = move |_, by| {
            let Met::Pipe(pipe) = by else {
                panic!("the server has no relay")
            };
            let _ = came.send(pipe);
        };
        let presence = Presence::begin(server.clone(), &identity, is_known, meet, None);
        Self {
            identity,
            presence: presence.unwrap(),
            pipes,
        }
    }

    /// Has `client` ask for this host until it is there.
    fn found_by(&self, client: &Identity, server: &ServerAddress) -> Introduction {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match find(server, self.identity.fingerprint(), client) {
                Ok(Met::Pipe(found)) => return found,
                Ok(Met::Relay(_)) => panic!("the server has no relay"),
                Err(error) => assert!(Instant::now() < deadline, "not found: {error}"),
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn pipe(&self) -> DuplexStream {
        self.pipes.recv_timeout(PATIENCE).expect("nobody came")
    }
}

/// Whether what is written into either end comes out of the other.
fn are_joined(client: &mut Introduction, host: &mut DuplexStream) -> bool {
    let long = vec![7; 5_000];
    Runtime::new().unwrap().block_on(async {
        let talking = async {
            client.write_all(&long).await?;
            let mut came = vec![0; long.len()];
            host.read_exact(&mut came).await?;
            host.write_all(b"and back").await?;
            let mut back = [0; 8];
            client.read_exact(&mut back).await?;
            Ok::<_, std::io::Error>(came == long && back == *b"and back")
        };
        let talked = tokio::time::timeout(PATIENCE, talking).await;
        matches!(talked, Ok(Ok(true)))
    })
}

#[test]
fn a_client_that_the_host_knows_is_given_a_pipe_to_it() {
    let (_server, address) = server_on(0, &identity(), Vec::new());
    let client = identity();
    let host = Host::known_to(&address, &[&client]);

    let mut found = host.found_by(&client, &address);
    let mut met = host.pipe();

    assert!(are_joined(&mut found, &mut met));
    // Either end hears that the other is gone.
    drop(found);
    let ended = Runtime::new().unwrap().block_on(async {
        let mut rest = Vec::new();
        tokio::time::timeout(PATIENCE, met.read_to_end(&mut rest)).await
    });
    assert!(matches!(ended, Ok(Ok(0))), "{ended:?}");
}

#[test]
fn a_stranger_cannot_tell_a_host_that_does_not_know_them_from_none() {
    let (_server, address) = server_on(0, &identity(), Vec::new());
    let [known, stranger] = [(); 2].map(|()| identity());
    let host = Host::known_to(&address, &[&known]);
    drop(host.found_by(&known, &address));

    let asked = |who: Fingerprint| {
        let started = Instant::now();
        let error = find(&address, who, &stranger).unwrap_err();
        assert!(matches!(error, FindError::NotThere), "{error}");
        started.elapsed()
    };
    let there = asked(host.identity.fingerprint());
    let not_there = asked(identity().fingerprint());

    let apart = there.abs_diff(not_there);
    assert!(
        apart < Duration::from_millis(200),
        "{there:?}, {not_there:?}"
    );
    // It was the host of the first one that kept silent.
    let _ = host.pipe();
    assert!(host.pipes.try_recv().is_err());
}

#[test]
fn a_server_that_proves_another_identity_is_told_nothing() {
    let real = identity();
    let (server, _) = server_on(0, &identity(), Vec::new());
    let address = address_of(server.local_address(), real.fingerprint());

    let refused = find(&address, identity().fingerprint(), &identity()).unwrap_err();

    assert!(
        matches!(&refused, FindError::Server(ReachError::AnotherServer { expected, .. })
            if *expected == real.fingerprint()),
        "{refused}"
    );
}

#[test]
fn a_host_is_found_again_after_the_server_was_started_anew() {
    let own = identity();
    let (server, address) = server_on(0, &own, Vec::new());
    let port = server.local_address().port();
    let client = identity();
    let host = Host::known_to(&address, &[&client]);
    drop(host.found_by(&client, &address));
    let _ = host.pipe();

    drop(server);
    let gone = find(&address, host.identity.fingerprint(), &client).unwrap_err();
    assert!(matches!(gone, FindError::Server(_)), "{gone}");
    let (_server, _) = server_on(port, &own, Vec::new());

    let mut found = host.found_by(&client, &address);
    assert!(are_joined(&mut found, &mut host.pipe()));
}

#[test]
fn a_host_that_has_stopped_is_not_found() {
    let (_server, address) = server_on(0, &identity(), Vec::new());
    let client = identity();
    let host = Host::known_to(&address, &[&client]);
    drop(host.found_by(&client, &address));

    drop(host.presence);

    let asked = find(&address, host.identity.fingerprint(), &client);
    assert!(matches!(asked, Err(FindError::NotThere)), "{asked:?}");
}

#[test]
fn a_server_that_is_told_its_hosts_lets_no_other_be_found() {
    let own = identity();
    let client = identity();
    let (server, address) = server_on(0, &own, vec![identity().fingerprint()]);
    let other = Host::known_to(&address, &[&client]);
    // Long enough for a host to be there.
    thread::sleep(Duration::from_millis(500));

    let asked = find(&address, other.identity.fingerprint(), &client);

    assert!(matches!(asked, Err(FindError::NotThere)), "{asked:?}");
    drop(server);
}

/// Connects to the server at `to` from `from`, without a word.
async fn silent(from: Ipv4Addr, to: SocketAddr) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind((from, 0).into()).unwrap();
    socket.connect(to).await.unwrap()
}

/// Whether the server lets go of `stream` within `patience`.
async fn is_let_go_of(stream: &mut TcpStream, patience: Duration) -> bool {
    let mut nothing = [0; 64];
    let read = tokio::time::timeout(patience, stream.read(&mut nothing)).await;
    matches!(read, Ok(Ok(0) | Err(_)))
}

#[test]
fn a_flood_from_one_address_is_let_go_of_and_keeps_nobody_else_out() {
    let (server, address) = server_on(0, &identity(), Vec::new());
    let client = identity();
    let host = Host::known_to(&address, &[&client]);
    drop(host.found_by(&client, &address));
    let _ = host.pipe();
    let runtime = Runtime::new().unwrap();

    let at = server.local_address();
    let (held, let_go) = runtime.block_on(async {
        let mut flood = Vec::new();
        for _ in 0..300 {
            flood.push(silent(ELSEWHERE, at).await);
        }
        let mut held = Vec::new();
        let mut let_go = 0;
        for mut stream in flood {
            if is_let_go_of(&mut stream, Duration::from_millis(200)).await {
                let_go += 1;
            } else {
                held.push(stream);
            }
        }
        (held, let_go)
    });

    assert!((1..=16).contains(&held.len()), "{} are held", held.len());
    assert_eq!(held.len() + let_go, 300);
    let mut found = host.found_by(&client, &address);
    assert!(are_joined(&mut found, &mut host.pipe()));

    // Those that say nothing are not waited for without end either.
    let all_gone = runtime.block_on(async {
        let mut held = held;
        for stream in &mut held {
            if !is_let_go_of(stream, PATIENCE).await {
                return false;
            }
        }
        true
    });
    assert!(all_gone);
}

#[test]
fn whoever_does_not_name_the_protocol_is_turned_away() {
    let own = identity();
    let (server, _) = server_on(0, &own, Vec::new());
    // What a host says first, and the server answers to its next word.
    let here_and_beat = [1, 0, 0x01, 1, 0, 0x02];

    let answered = |protocols: &[&[u8]]| {
        let (config, _) = tls::client(Some(own.fingerprint()), &identity(), protocols).unwrap();
        Runtime::new().unwrap().block_on(async {
            let stream = TcpStream::connect(server.local_address()).await.unwrap();
            let name = "signal.example".try_into().unwrap();
            let connecting = TlsConnector::from(Arc::new(config)).connect(name, stream);
            let mut line = connecting.await.unwrap();
            // It may be gone already.
            let _ = line.write_all(&here_and_beat).await;
            let mut answer = [0; 3];
            let read = tokio::time::timeout(PATIENCE, line.read_exact(&mut answer)).await;
            read.expect("the server neither answers nor hangs up")
                .is_ok()
        })
    };

    assert!(answered(&[b"niquincast-signal/3"]));
    assert!(!answered(&[]));
}

/// A host that knows nobody, and shows a code while `invitation` is not 0.
struct Inviting {
    presence: Presence,
    invitation: Arc<AtomicU64>,
    pipes: mpsc::Receiver<(Fingerprint, DuplexStream)>,
}

impl Inviting {
    fn at(server: &ServerAddress, identity: &Identity) -> Self {
        let invitation = Arc::new(AtomicU64::new(0));
        let open = Arc::clone(&invitation);
        let (came, pipes) = mpsc::channel();
        let strangers = Strangers {
            invitation: Box::new(move || Some(open.load(Ordering::Relaxed)).filter(|&it| it != 0)),
            meet: Box::new(move |client, pipe| {
                let _ = came.send((client, pipe));
            }),
        };
        let meet = |_, _| panic!("a client is met that the host does not know");
        let presence = Presence::begin(server.clone(), identity, |_| false, meet, Some(strangers));
        Self {
            presence: presence.unwrap(),
            invitation,
            pipes,
        }
    }

    /// Shows the code numbered `number`, or none if that is 0, and returns the
    /// name that the host then has, once that is another than `before`.
    fn shows(&self, number: u64, before: Option<ShortName>) -> Option<ShortName> {
        self.invitation.store(number, Ordering::Relaxed);
        let deadline = Instant::now() + PATIENCE;
        loop {
            let name = self.presence.name();
            if name != before && name.is_some() == (number != 0) {
                return name;
            }
            assert!(Instant::now() < deadline, "the name stays {name:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_client_finds_a_host_that_does_not_know_it_by_the_name_it_has_while_it_pairs() {
    let (_server, address) = server_on(0, &identity(), vec![]);
    let (own, client) = (identity(), identity());
    let host = Inviting::at(&address, &own);

    let name = host.shows(1, None).unwrap();
    let mut found = find_by_name(&address, name, &client).unwrap();
    let (who, mut pipe) = host.pipes.recv_timeout(PATIENCE).expect("nobody came");

    assert_eq!(who, client.fingerprint());
    assert!(are_joined(&mut found, &mut pipe));
    // Whoever asks by the fingerprint is a stranger still.
    let by_fingerprint = find(&address, own.fingerprint(), &client);
    assert!(matches!(by_fingerprint, Err(FindError::NotThere)));
}

#[test]
fn a_name_is_good_for_one_code_and_for_as_long_as_that_is() {
    let (_server, address) = server_on(0, &identity(), vec![]);
    let (own, client) = (identity(), identity());
    let host = Inviting::at(&address, &own);

    let first = host.shows(1, None);
    let second = host.shows(2, first);
    let is_found = |name: Option<ShortName>| match find_by_name(&address, name.unwrap(), &client) {
        Ok(_) => true,
        Err(FindError::NoSuchName) => false,
        Err(error) => panic!("{error}"),
    };
    assert!(!is_found(first));
    assert!(is_found(second));

    host.shows(0, second);
    assert!(!is_found(second));
}

#[test]
fn whoever_tries_many_names_learns_nothing_even_of_one_that_is_right() {
    let (_server, address) = server_on(0, &identity(), vec![]);
    let own = identity();
    let host = Inviting::at(&address, &own);
    let name = host.shows(1, None).unwrap();
    let guess = |name: ShortName| {
        let begun = Instant::now();
        let found = find_by_name(&address, name, &identity());
        (found.is_ok(), begun.elapsed())
    };
    let wrong: ShortName = if name.to_string().starts_with('0') {
        "100-000-000".parse().unwrap()
    } else {
        "000-000-000".parse().unwrap()
    };

    // At once, as somebody would who wants to be fast.
    let guesses = thread::scope(|scope| {
        let guessing: Vec<_> = (0..8).map(|_| scope.spawn(|| guess(wrong))).collect();
        let guessed = guessing.into_iter().map(|guess| guess.join().unwrap());
        guessed.collect::<Vec<_>>()
    });
    let (is_found, took) = guess(name);

    assert!(!is_found, "a name was looked up after too many");
    for (is_found, waited) in guesses {
        assert!(!is_found);
        // As long as for one that is not looked up at all.
        assert!(waited.abs_diff(took) < Duration::from_secs(1));
    }
}

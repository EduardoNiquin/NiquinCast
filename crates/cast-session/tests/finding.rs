//! A client that finds its host through a server and streams from it without
//! an address of it, over real connections on the loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::Codec;
use cast_identity::{Code, Fingerprint, Guests, Identity, KnownHost, KnownHosts, Rights, tls};
use cast_proto::{Message, PROTOCOL_VERSION, Refusal};
use cast_rendezvous::{FindError, Presence, Server, ServerAddress, ShortName};
use cast_session::{
    ClientPipeline, HostPipeline, PairError, SearchError, SessionError, be_found, find,
    pair_through,
};
use cast_transport::backend::pipe;
use cast_transport::backend::quic::{self, Direct, Introducer, QuicListener, connect_introduced};
use cast_transport::{Connection, Delivery, Introduced, Received, TransportError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio_rustls::TlsAcceptor;

use crate::common::links::stun_server;
use crate::common::serving::{Door, Factory, ServingHost};
use crate::common::{PATIENCE, RecordingRenderer, eventually, next_message, start_client};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Looks for paths inside this machine.
fn nearby() -> Direct {
    Direct::within_this_machine(vec![stun_server(|seen_at| seen_at)], 0)
}

fn server(identity: &Identity) -> (Server, ServerAddress) {
    let server = Server::start(LOCALHOST, identity, Vec::new(), None).unwrap();
    let at = address_of(server.local_address(), identity.fingerprint());
    (server, at)
}

fn address_of(address: SocketAddr, fingerprint: Fingerprint) -> ServerAddress {
    format!("{address}/{fingerprint}").parse().unwrap()
}

/// A host that serves those it knows, and is found through a server.
struct Host {
    identity: Identity,
    door: Door,
    serving: ServingHost,
    /// Where it listens too, for clients to pair with it.
    address: SocketAddr,
    presence: Presence,
}

impl Host {
    fn found_through(server: &ServerAddress) -> Self {
        let identity = Identity::generate().unwrap();
        let door = Door::of(identity.fingerprint(), Vec::new());
        let limits = HostPipeline::RECEIVE_LIMITS;
        let listener = QuicListener::bind(LOCALHOST, &identity, limits).unwrap();
        let introducer = introducer(&listener, &identity, &door.guests);
        let meet = move |client, met| introducer.introduce(client, met);
        let speak = {
            let identity = identity.clone();
            move |found| pipe::accept(found, &identity)
        };
        let presence = be_found(server.clone(), &identity, &door.guests, meet, speak).unwrap();
        Self {
            address: listener.local_address(),
            serving: ServingHost::behind(&door, listener, &Factory::of_a_test_pattern()),
            identity,
            door,
            presence,
        }
    }

    /// Pairs with a client over a code, as on a network that both are in.
    fn paired(&self) -> Identity {
        self.door.paired_at(self.address)
    }

    /// Has `client` look for this host through `server` until it is there.
    fn found_by(&self, client: &Identity, server: &ServerAddress) -> Connection {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match search(server, self.identity.fingerprint(), client) {
                Ok(connection) => return connection,
                Err(SearchError::NotFound(why)) if Instant::now() < deadline => {
                    assert!(matches!(why, FindError::NotThere), "{why}");
                }
                Err(error) => panic!("it was not connected to: {error:?}"),
            }
        }
    }
}

fn introducer(listener: &QuicListener, identity: &Identity, guests: &Arc<Guests>) -> Introducer {
    let guests = Arc::clone(guests);
    let is_known = move |client| guests.admits(client).is_some();
    listener
        .introducer(identity, Some(nearby()), is_known)
        .unwrap()
}

/// What becomes of `client`, which wants to see `host` through `server`.
fn search(
    server: &ServerAddress,
    host: Fingerprint,
    client: &Identity,
) -> Result<Connection, SearchError> {
    let limits = ClientPipeline::RECEIVE_LIMITS;
    find(server, host, client, |met| {
        connect_introduced(met, host, client, limits, Some(&nearby()))
    })
}

#[test]
fn a_paired_client_finds_its_host_and_the_stream_outlives_the_server() {
    let (server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = host.paired();

    let connection = host.found_by(&client, &at);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let shown = || presented.lock().unwrap().len();
    let watching = start_client(connection, renderer);
    assert!(eventually(|| shown() > 10), "nothing is shown");
    assert!(host.presence.is_connected());

    drop(server);
    assert!(eventually(|| !host.presence.is_connected()));
    // Longer than either side needs to find out that the server is gone.
    thread::sleep(Duration::from_millis(500));
    let before = shown();
    assert!(eventually(|| shown() > before + 100), "the stream stopped");

    host.serving.stopped();
    watching.finished().unwrap();
}

#[test]
fn a_client_that_is_forgotten_finds_the_host_no_more() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = host.paired();
    drop(host.found_by(&client, &at));

    let who = client.fingerprint().to_string();
    host.door.known().forget(&who).unwrap();

    let asked = search(&at, host.identity.fingerprint(), &client);
    assert!(
        matches!(asked, Err(SearchError::NotFound(FindError::NotThere))),
        "{asked:?}"
    );
    host.serving.stopped();
}

/// A server that has whoever asks for a host talk to `another` instead, and
/// says that this is the one. It has the identity that its user pinned: it is
/// the real one, taken over.
fn lying_server(identity: &Identity, another: Introducer) -> ServerAddress {
    let config = tls::server(identity, &[b"niquincast-signal/3"]).unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = std::net::TcpListener::bind(LOCALHOST).unwrap();
    let address = listener.local_addr().unwrap();
    // It ends with the tests: nothing waits for it.
    thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            listener.set_nonblocking(true).unwrap();
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = acceptor.accept(stream).await.unwrap();
            let shown = client.get_ref().1.peer_certificates().unwrap();
            let who = tls::proved_by(shown).unwrap();
            // The length, the kind and the host.
            let mut asked = [0; 2 + 1 + 32];
            client.read_exact(&mut asked).await.unwrap();
            assert_eq!(asked[..3], [33, 0, 0x03]);
            // An answer to the only visit.
            client.write_all(&[5, 0, 0x05, 0, 0, 0, 0]).await.unwrap();

            let (mut pipe, theirs) = duplex(64 * 1024);
            another.introduce(who, Introduced::Pipe(theirs));
            let mut words = Words::default();
            let _ = words.pass(&mut client, &mut pipe).await;
        });
    });
    address_of(address, identity.fingerprint())
}

/// Takes what a client says out of its messages, and puts what it is told
/// into some.
#[derive(Default)]
struct Words {
    arrived: Vec<u8>,
}

impl Words {
    async fn pass(
        &mut self,
        client: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
        pipe: &mut tokio::io::DuplexStream,
    ) -> std::io::Result<()> {
        let [mut out, mut back] = [[0; 1_024]; 2];
        loop {
            tokio::select! {
                read = client.read(&mut out) => {
                    let read = read?;
                    if read == 0 {
                        return Ok(());
                    }
                    self.arrived.extend(&out[..read]);
                    while let Some((len, rest)) = self.arrived.split_first_chunk() {
                        let len = usize::from(u16::from_le_bytes(*len));
                        let Some(message) = rest.get(..len) else { break };
                        // After the kind and the visit.
                        pipe.write_all(&message[5..]).await?;
                        self.arrived.drain(..2 + len);
                    }
                }
                read = pipe.read(&mut back) => {
                    let read = read?;
                    if read == 0 {
                        return Ok(());
                    }
                    let len = u16::try_from(5 + read).unwrap().to_le_bytes();
                    let message = [&len[..], &[0x06, 0, 0, 0, 0], &back[..read]].concat();
                    client.write_all(&message).await?;
                }
            }
        }
    }
}

#[test]
fn a_server_that_lies_about_who_is_there_does_not_pass_another_for_the_host() {
    let theirs = Identity::generate().unwrap();
    let limits = HostPipeline::RECEIVE_LIMITS;
    let mut listener = QuicListener::bind(LOCALHOST, &theirs, limits).unwrap();
    let anybody = |_| true;
    let another = listener
        .introducer(&theirs, Some(nearby()), anybody)
        .unwrap();
    let at = lying_server(&Identity::generate().unwrap(), another);
    let real = Identity::generate().unwrap().fingerprint();

    let refused = search(&at, real, &Identity::generate().unwrap()).unwrap_err();

    let SearchError::NotReached(TransportError::AnotherHost { proved, .. }) = refused else {
        panic!("it ended with {refused:?}");
    };
    assert_eq!(proved, theirs.fingerprint());
    let listener: &mut dyn cast_transport::Listener = &mut listener;
    assert!(listener.accept(Duration::from_millis(100)).is_none());
}

#[test]
fn a_server_that_lies_about_who_asks_does_not_get_anybody_in() {
    let host = Identity::generate().unwrap();
    let friend = Identity::generate().unwrap();
    let door = Door::of(host.fingerprint(), vec![friend.fingerprint()]);
    let limits = HostPipeline::RECEIVE_LIMITS;
    let mut listener = QuicListener::bind(LOCALHOST, &host, limits).unwrap();
    let introducer = introducer(&listener, &host, &door.guests);
    // What a host is given whose server says that its friend asks for it.
    let (theirs, pipe) = duplex(64 * 1024);
    introducer.introduce(friend.fingerprint(), Introduced::Pipe(pipe));

    let stranger = Identity::generate().unwrap();
    let limits = ClientPipeline::RECEIVE_LIMITS;
    let refused = connect_introduced(
        Introduced::Pipe(theirs),
        host.fingerprint(),
        &stranger,
        limits,
        Some(&nearby()),
    );

    assert!(matches!(refused, Err(TransportError::Connect(_))));
    let listener: &mut dyn cast_transport::Listener = &mut listener;
    assert!(listener.accept(Duration::from_millis(100)).is_none());
}

#[test]
fn a_client_that_comes_by_both_ways_is_one_and_the_same() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = host.paired();
    let greet = |connection: &mut Connection| {
        let hello = Message::Hello {
            version: PROTOCOL_VERSION,
            codecs: vec![Codec::Raw],
            window: None,
        };
        let sender = &mut connection.sender;
        sender.send(Delivery::Reliable, hello.encode()).unwrap();
        assert!(matches!(
            next_message(connection),
            Some(Message::Hello { .. })
        ));
        let frame = next_message(connection);
        assert!(matches!(frame, Some(Message::Video(_))), "got {frame:?}");
    };
    let mut by_address = quic::connect(
        [host.address],
        host.identity.fingerprint(),
        &client,
        ClientPipeline::RECEIVE_LIMITS,
    )
    .unwrap();
    greet(&mut by_address);

    // It takes over from its own older connection, as from another address.
    let mut found = host.found_by(&client, &at);
    greet(&mut found);

    drop((by_address, found));
    host.serving.stopped();
}

/// A client that knows no host yet.
struct NewClient {
    identity: Identity,
    known: KnownHosts,
    _directory: tempfile::TempDir,
}

impl NewClient {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        Self {
            identity: Identity::generate().unwrap(),
            known: KnownHosts::in_directory(directory.path()),
            _directory: directory,
        }
    }

    /// Pairs with the host that has `name` at `server`, over `code`.
    fn pairs(
        &self,
        server: &ServerAddress,
        name: ShortName,
        code: &Code,
    ) -> Result<KnownHost, PairError> {
        let speak = |found| pipe::connect(found, &self.identity);
        pair_through(server, name, code, &self.identity, &self.known, speak)
    }
}

impl Host {
    /// Shows a code and the name that goes with it.
    fn invites(&self) -> (Code, ShortName) {
        let lasting = Guests::CODE_LIFETIME;
        let code = self.door.guests.invite(Rights::Watch, None, lasting);
        let name = self.presence.name_within(PATIENCE).expect("it has no name");
        (code.unwrap(), name)
    }
}

/// Another code than `code`.
fn another(code: &Code) -> Code {
    let [zeros, ones]: [Code; 2] = ["00000000", "11111111"].map(|code| code.parse().unwrap());
    if *code == zeros { ones } else { zeros }
}

#[test]
fn two_that_share_no_network_pair_through_the_server_and_one_shows_the_other_from_then_on() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = NewClient::new();
    let (code, name) = host.invites();

    let paired = client.pairs(&at, name, &code).unwrap();

    assert_eq!(paired.fingerprint, host.identity.fingerprint());
    assert_eq!(paired.server, Some(at.to_string()));
    let admitted = host.door.guests.admits(client.identity.fingerprint());
    assert_eq!(admitted, Some(Rights::Watch));
    // The name is gone with the code.
    assert!(eventually(|| host.presence.name().is_none()));
    let connection = host.found_by(&client.identity, &at);
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let watching = start_client(connection, renderer);
    assert!(eventually(|| presented.lock().unwrap().len() > 10));
    host.serving.stopped();
    watching.finished().unwrap();
}

#[test]
fn whoever_guesses_codes_through_the_server_has_as_many_tries_as_anybody() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = NewClient::new();
    let (code, name) = host.invites();

    for guess in 0..3 {
        let paired = client.pairs(&at, name, &another(&code));
        let Err(PairError::Pair(SessionError::Refused(why))) = paired else {
            panic!("guess {guess}: {paired:?}");
        };
        assert_eq!(why, Refusal::WrongCode);
    }

    // The code is dead, and the name with it.
    let paired = client.pairs(&at, name, &code);
    assert!(
        matches!(
            paired,
            Err(PairError::Find(FindError::NoSuchName)
                | PairError::Pair(SessionError::Refused(Refusal::NotInviting)))
        ),
        "{paired:?}"
    );
    assert_eq!(client.known.all().unwrap(), []);
    assert!(
        host.door
            .guests
            .admits(client.identity.fingerprint())
            .is_none()
    );
}

#[test]
fn a_name_is_over_when_the_time_of_its_code_is() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = NewClient::new();
    assert!(eventually(|| host.presence.is_connected()));
    let lasting = Duration::from_secs(3);
    let code = host.door.guests.invite(Rights::Watch, None, lasting);
    let name = host.presence.name_within(PATIENCE).expect("it has no name");

    assert!(eventually(|| host.presence.name().is_none()));
    let paired = client.pairs(&at, name, &code.unwrap());

    // The server may hear of it a moment after the user of the host.
    assert!(
        matches!(
            paired,
            Err(PairError::Find(FindError::NoSuchName)
                | PairError::Pair(SessionError::Refused(Refusal::NotInviting)))
        ),
        "{paired:?}"
    );
}

#[test]
fn whoever_puts_themselves_between_the_two_is_not_paired_with_either() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let client = NewClient::new();
    let (code, name) = host.invites();
    // As a server could that is not to be trusted: it speaks with each of the
    // two as if it were the other, and passes on what they say.
    let middle = Identity::generate().unwrap();
    let (near, far) = duplex(32 * 1024);
    let (own, towards_the_host) = (middle.clone(), at.clone());
    let between = thread::spawn(move || {
        let (from_the_client, _) = pipe::accept(far, &own).unwrap();
        let found = cast_rendezvous::find_by_name(&towards_the_host, name, &own).unwrap();
        let (to_the_host, _) = pipe::connect(found, &own).unwrap();
        let (up, down) = (
            (from_the_client.receiver, to_the_host.sender),
            (to_the_host.receiver, from_the_client.sender),
        );
        thread::scope(|scope| {
            for (mut from, mut to) in [up, down] {
                scope.spawn(move || {
                    while let Ok(Received::Message(message, _)) = from.recv(PATIENCE) {
                        if to.send(Delivery::Reliable, message).is_err() {
                            break;
                        }
                    }
                });
            }
        });
    });

    let (own, known) = (&client.identity, &client.known);
    let paired = pair_through(&at, name, &code, own, known, |found| {
        // The server gives the client the pipe of the other instead.
        drop(found);
        let met = pipe::connect(near, own)?;
        assert_eq!(met.1, middle.fingerprint());
        Ok(met)
    });
    between.join().unwrap();

    // The right code, and it is of no use to whoever is between.
    let Err(PairError::Pair(SessionError::Refused(why))) = paired else {
        panic!("{paired:?}");
    };
    assert_eq!(why, Refusal::WrongCode);
    assert_eq!(client.known.all().unwrap(), []);
    for who in [&middle, &client.identity] {
        assert!(host.door.guests.admits(who.fingerprint()).is_none());
    }
}

#[test]
fn whoever_comes_by_the_name_and_wants_to_watch_is_refused() {
    let (_server, at) = server(&Identity::generate().unwrap());
    let host = Host::found_through(&at);
    let stranger = Identity::generate().unwrap();
    let (_code, name) = host.invites();

    let found = cast_rendezvous::find_by_name(&at, name, &stranger).unwrap();
    let (mut connection, _) = pipe::connect(found, &stranger).unwrap();
    let greeting = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    let said = greeting.encode();
    connection.sender.send(Delivery::Reliable, said).unwrap();

    let greeted = next_message(&mut connection);
    // It is not told which codecs the host has.
    assert!(
        matches!(&greeted, Some(Message::Hello { codecs, .. }) if codecs.is_empty()),
        "{greeted:?}"
    );
    let told = next_message(&mut connection);
    assert!(
        matches!(told, Some(Message::Refused(Refusal::Unpaired))),
        "{told:?}"
    );
}

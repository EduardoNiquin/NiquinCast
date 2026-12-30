//! A stream that a server passes on where the two find no way of their own,
//! over real connections on the loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cast_codec::backend::raw::RawDecoder;
use cast_core::going::By;
use cast_identity::{Fingerprint, Identity};
use cast_impair::{Conditions, Relay, Way, port_of_its_own};
use cast_proto::Refusal;
use cast_rendezvous::{FindError, Presence, Relaying, Server, ServerAddress};
use cast_session::{
    ClientPipeline, HostPipeline, NeitherWay, NoConnection, SearchError, SessionError, StopSignal,
    be_found, find,
};
use cast_transport::backend::quic::{Direct, QuicListener, connect_introduced};
use cast_transport::{Connection, Route, TransportError};
use cast_words::Language;

use crate::common::links::stun_server;
use crate::common::serving::{Door, Factory, ServingHost};
use crate::common::window::{Event, Watched};
use crate::common::{
    PATIENCE, Presented, RecordingRenderer, eventually, in_background, start_client,
};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// Longer than a client waits between two searches at first, and than one of
/// them takes.
const A_SEARCH_OR_TWO: Duration = Duration::from_secs(25);

/// How long the picture may stand still when the way it came by is gone,
/// on a machine of CI that is slow.
const A_MOMENT: Duration = Duration::from_secs(2);

/// A server with a relay, a host that is found through it, a client which that
/// host knows, and the one path that there may be between the two.
struct Setting {
    home: tempfile::TempDir,
    server: Identity,
    at: SocketAddr,
    serving: Option<Server>,
    /// Where the client finds the server.
    of_the_client_at: SocketAddr,
    host: Fingerprint,
    client: Identity,
    door: Door,
    host_serves: ServingHost,
    path: Relay,
    of_the_client: Direct,
    _presence: Presence,
}

impl Setting {
    /// With a path that is shut.
    fn new() -> Self {
        let [server, host] = [(); 2].map(|()| Identity::generate().unwrap());
        let home = tempfile::tempdir().unwrap();
        let serving = serve(&home, LOCALHOST, &server, host.fingerprint());
        let at = serving.local_address();

        // The port of the end that the host keeps.
        let kept = port_of_its_own().unwrap();
        let conditions = Conditions {
            bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
            delay: Duration::from_millis(1),
            queue_bytes: 1024 * 1024,
            loss: None,
        };
        let path = Relay::start(LOCALHOST, kept, conditions).unwrap();
        let (to_host, to_client) = (path.address(), path.address_of_the_client().unwrap());
        let of_the_host =
            Direct::within_this_machine(vec![stun_server(move |_| to_host)], kept.port());
        let of_the_client = Direct::within_this_machine(vec![stun_server(move |_| to_client)], 0);

        let door = Door::of(host.fingerprint(), Vec::new());
        let limits = HostPipeline::RECEIVE_LIMITS;
        let listener = QuicListener::bind(LOCALHOST, &host, limits).unwrap();
        let guests = Arc::clone(&door.guests);
        let is_known = move |client| guests.admits(client).is_some();
        let introducer = listener
            .introducer(&host, Some(of_the_host), is_known)
            .unwrap();
        let meet = move |client, met| introducer.introduce(client, met);
        let address = address_of(at, &server);
        let nobody = |_| panic!("nobody was invited");
        let presence = be_found(address, &host, &door.guests, meet, nobody).unwrap();
        let paired_at = listener.local_address();
        let host_serves = ServingHost::behind(&door, listener, &Factory::of_a_test_pattern());
        let setting = Self {
            home,
            server,
            at,
            serving: Some(serving),
            of_the_client_at: at,
            host: host.fingerprint(),
            client: door.paired_at(paired_at),
            host_serves,
            door,
            path,
            of_the_client,
            _presence: presence,
        };
        setting.shut_the_path();
        setting
    }

    fn shut_the_path(&self) {
        self.path.cut(Way::ToHost);
        self.path.cut(Way::ToClient);
    }

    fn open_the_path(&self) {
        self.path.mend(Way::ToHost);
        self.path.mend(Way::ToClient);
    }

    /// Has the server end and, half a second later, another one begin in its
    /// place.
    fn restart_the_server(&mut self) {
        self.serving = None;
        thread::sleep(Duration::from_millis(500));
        self.serving = Some(serve(&self.home, self.at, &self.server, self.host));
    }

    /// Finds the host as `client`.
    fn found_by(&self, client: &Identity) -> Result<Connection, SearchError> {
        self.search_of(client)()
    }

    /// How `client` finds the host.
    fn search_of(
        &self,
        client: &Identity,
    ) -> impl Fn() -> Result<Connection, SearchError> + Send + Sync + 'static {
        let server = address_of(self.of_the_client_at, &self.server);
        let (host, client) = (self.host, client.clone());
        let direct = self.of_the_client.clone();
        move || {
            let limits = ClientPipeline::RECEIVE_LIMITS;
            find(&server, host, &client, |met| {
                connect_introduced(met, host, &client, limits, Some(&direct))
            })
        }
    }

    /// Finds the host as its client, once the server knows it.
    fn connected(&self) -> Connection {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match self.found_by(&self.client) {
                Ok(connection) => return connection,
                Err(SearchError::NotFound(FindError::NotThere)) if Instant::now() < deadline => {}
                Err(error) => panic!("it was not connected to: {error:?}"),
            }
        }
    }

    /// Has the client watch the host.
    fn watched(&self) -> Watching {
        let connection = self.connected();
        let route = connection.route.clone();
        let renderer = RecordingRenderer::default();
        Watching {
            route,
            presented: Arc::clone(&renderer.presented),
            captions: Arc::clone(&renderer.captions),
            client: start_client(connection, renderer),
        }
    }
}

fn serve(home: &tempfile::TempDir, at: SocketAddr, server: &Identity, host: Fingerprint) -> Server {
    let relaying = Relaying {
        kilobits: 20_000,
        streams: 1,
        month: None,
        ledger: home.path().join("traffic"),
    };
    Server::start(at, server, vec![host], Some(relaying)).unwrap()
}

fn address_of(address: SocketAddr, server: &Identity) -> ServerAddress {
    format!("{address}/{}", server.fingerprint())
        .parse()
        .unwrap()
}

/// A way to the server at `to` by TCP alone: at the same port nothing answers
/// by UDP.
struct ByTcpAlone {
    address: SocketAddr,
    /// What goes by it, or none while it is cut.
    carried: Arc<Mutex<Option<Vec<TcpStream>>>>,
}

impl ByTcpAlone {
    fn to(server: SocketAddr) -> Self {
        let listener = TcpListener::bind(LOCALHOST).unwrap();
        let address = listener.local_addr().unwrap();
        let carried = Arc::new(Mutex::new(Some(Vec::new())));
        // It ends with the tests: nothing waits for it.
        thread::spawn({
            let carried = Arc::clone(&carried);
            move || carry(&listener, server, &carried)
        });
        Self { address, carried }
    }

    /// Ends all that goes by it, and lets nothing through.
    fn cut(&self) {
        for stream in self.carried.lock().unwrap().take().unwrap() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn mend(&self) {
        *self.carried.lock().unwrap() = Some(Vec::new());
    }
}

/// Carries what comes to `listener` to `server` and back, unless `carried` is
/// none.
fn carry(listener: &TcpListener, server: SocketAddr, carried: &Mutex<Option<Vec<TcpStream>>>) {
    for from in listener.incoming() {
        let from = from.unwrap();
        let Some(carried) = &mut *carried.lock().unwrap() else {
            continue;
        };
        let to = TcpStream::connect(server).unwrap();
        carried.push(from.try_clone().unwrap());
        for (mut from, mut to) in [
            (from.try_clone().unwrap(), to.try_clone().unwrap()),
            (to, from),
        ] {
            thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut to);
                let _ = to.shutdown(Shutdown::Both);
            });
        }
    }
}

/// A client that shows the stream.
struct Watching {
    route: Route,
    presented: Arc<Mutex<Vec<Presented>>>,
    captions: Arc<Mutex<Vec<String>>>,
    client: common::Background<Result<cast_session::ClientSummary, SessionError>>,
}

impl Watching {
    fn shown(&self) -> usize {
        self.presented.lock().unwrap().len()
    }

    /// Whether the picture changes a few times more, within `time`.
    fn goes_on_within(&self, time: Duration) -> bool {
        let (began_at, before) = (Instant::now(), self.shown());
        while began_at.elapsed() < time {
            if self.shown() > before + 20 {
                return true;
            }
            thread::sleep(Duration::from_millis(1));
        }
        false
    }

    /// Whether the stream comes to go by the server, or by a path of the two
    /// if `is_relayed` says no.
    fn goes_by_the_server(&self, is_relayed: bool) -> bool {
        let deadline = Instant::now() + A_SEARCH_OR_TWO;
        while self.route.is_relayed() != is_relayed {
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        true
    }
}

#[test]
fn where_no_path_opens_the_stream_goes_by_the_server_and_its_user_is_told() {
    let setting = Setting::new();

    let watching = setting.watched();

    assert!(watching.goes_on_within(PATIENCE), "nothing is shown");
    assert!(watching.route.is_relayed());
    assert!(
        setting
            .host_serves
            .place
            .going()
            .is_some_and(|going| going.by == By::Server)
    );
    let is_told = |caption: &String| caption.ends_with("through the server");
    assert!(eventually(|| {
        watching.captions.lock().unwrap().iter().any(is_told)
    }));
    setting.host_serves.stopped();
    watching.client.finished().unwrap();
}

#[test]
fn a_stream_goes_over_to_a_path_when_one_opens_and_back_when_it_dies() {
    let setting = Setting::new();
    let watching = setting.watched();
    assert!(watching.goes_on_within(PATIENCE) && watching.route.is_relayed());

    for _ in 0..2 {
        setting.open_the_path();
        assert!(watching.goes_by_the_server(false), "no path was taken");
        let place = &setting.host_serves.place;
        assert!(eventually(|| !place
            .going()
            .is_some_and(|going| going.by == By::Server)));
        let before = setting.path.totals().to_client.forwarded_bytes;
        assert!(watching.goes_on_within(A_MOMENT));
        let after = setting.path.totals().to_client.forwarded_bytes;
        assert!(after > before, "the path carries nothing");

        setting.shut_the_path();
        assert!(watching.goes_on_within(A_MOMENT), "it stood still");
        assert!(watching.goes_by_the_server(true));
        assert!(eventually(|| place
            .going()
            .is_some_and(|going| going.by == By::Server)));
    }

    setting.host_serves.stopped();
    watching.client.finished().unwrap();
}

#[test]
fn a_stream_outlives_a_restart_of_the_server_that_passes_it_on() {
    let mut setting = Setting::new();
    let watching = setting.watched();
    assert!(watching.goes_on_within(PATIENCE) && watching.route.is_relayed());

    setting.restart_the_server();

    assert!(watching.goes_on_within(PATIENCE), "the stream stopped");
    assert!(watching.route.is_relayed());
    setting.host_serves.stopped();
    watching.client.finished().unwrap();
}

#[test]
fn where_nothing_but_tcp_gets_out_the_stream_goes_by_that() {
    let mut setting = Setting::new();
    setting.of_the_client_at = ByTcpAlone::to(setting.at).address;

    let watching = setting.watched();

    assert!(watching.goes_on_within(PATIENCE), "nothing is shown");
    assert!(watching.route.is_relayed());
    setting.host_serves.stopped();
    watching.client.finished().unwrap();
}

#[test]
fn a_client_that_loses_the_server_too_finds_its_host_again_once_the_server_is_back() {
    let mut setting = Setting::new();
    let by_tcp = ByTcpAlone::to(setting.at);
    setting.of_the_client_at = by_tcp.address;
    let connection = setting.connected();
    let watched = Watched::default();
    let shown = || {
        let events = watched.events().into_iter();
        events.filter(|event| *event == Event::Presented).count()
    };
    let client = in_background({
        let search = setting.search_of(&setting.client);
        let window = Box::new(watched.window());
        move || {
            let way = move || {
                search().map_err(|error| {
                    NoConnection::NeitherWay(NeitherWay {
                        at_its_address: Box::new(TransportError::Connect("not at home".to_owned())),
                        through_the_server: error,
                    })
                })
            };
            ClientPipeline::new(connection, vec![Box::new(RawDecoder)], window)
                .coming_back_by(way)
                .run(&StopSignal::new())
        }
    });
    assert!(eventually(|| shown() > 20), "nothing is shown");

    by_tcp.cut();
    let again = Language::English.words().stream.again;
    assert!(eventually(|| watched.notices().contains(&again.to_owned())));
    by_tcp.mend();

    let before = shown();
    let deadline = Instant::now() + A_SEARCH_OR_TWO;
    while shown() < before + 20 {
        assert!(Instant::now() < deadline, "it did not come back");
        thread::sleep(Duration::from_millis(5));
    }
    watched.closed.store(true, Ordering::Relaxed);
    client.finished().unwrap();
}

#[test]
fn a_client_that_is_forgotten_while_it_is_relayed_is_sent_away_and_not_let_in_again() {
    let setting = Setting::new();
    let watching = setting.watched();
    assert!(watching.goes_on_within(PATIENCE) && watching.route.is_relayed());

    let who = setting.client.fingerprint().to_string();
    setting.door.known().forget(&who).unwrap();

    let ended = watching.client.finished();
    assert!(
        matches!(ended, Err(SessionError::Refused(Refusal::Unpaired))),
        "{ended:?}"
    );
    let again = setting.found_by(&setting.client);
    assert!(
        matches!(again, Err(SearchError::NotFound(FindError::NotThere))),
        "{again:?}"
    );
    setting.host_serves.stopped();
}

#[test]
fn nobody_that_the_host_does_not_know_is_passed_on_to_it() {
    let setting = Setting::new();
    let stranger = Identity::generate().unwrap();
    // The one place there is stays free for whoever it knows.
    let asked = setting.found_by(&stranger);
    assert!(
        matches!(asked, Err(SearchError::NotFound(FindError::NotThere))),
        "{asked:?}"
    );

    let watching = setting.watched();

    assert!(watching.goes_on_within(PATIENCE) && watching.route.is_relayed());
    setting.host_serves.stopped();
    watching.client.finished().unwrap();
}

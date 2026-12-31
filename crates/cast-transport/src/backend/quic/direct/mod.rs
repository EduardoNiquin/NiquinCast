//! A direct path between two machines that already have a slower one.
//!
//! A client reaches its host by the address its user gives, which may lead
//! through a private network that takes the long way. Over that first
//! connection, encrypted and with the host's identity proved, each side
//! tells the other the address the internet sees it at. Both then open a
//! [`path`] between those, and the client connects again over it. The
//! first connection is there if none of it works, and stays there for when
//! the path stops working (ADR 0065). See ADR 0043.
//!
//! Two that have no such connection say the same through a pipe that
//! somebody else carries between them ([`introduced`](super::introduced)),
//! and take any path that opens.

mod ends;
mod offer;
mod path;
mod stun;
mod talk;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use cast_identity::Fingerprint;
use futures_util::stream::{FuturesUnordered, StreamExt};
use quinn::{RecvStream, SendStream};
use tokio::runtime::Runtime;
use tokio::time::{Instant, timeout, timeout_at};

use self::ends::{Addresses, End, Ends};
pub(super) use self::offer::Offer;
use self::path::{Heard, Path};
pub(super) use self::talk::Talk;
use self::talk::Word;
use super::SERVER_NAME;
use super::line::CLOSE_MOVED;
use super::link::{Aside, Endpoint};
use super::tls::{self, DIRECT_ALPN};

/// Servers that say which address a request came from. Any of the many
/// public ones would do: they learn that somebody asked, and nothing else.
const SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];

/// Port of the end that a host keeps, always the same: a network in front of
/// its client that has learned of it in one search knows it in the next.
const HOST_PORT: u16 = 47_810;

/// How many times a client tries, each with a new end on both sides.
const ATTEMPTS: usize = 5;

/// How many of these are over as soon as nobody has answered for a moment, the
/// first ones. Towards a network that has to learn the first is lost whatever
/// it lasts, and each one more is a chance that it has learned meanwhile.
const HASTY_ATTEMPTS: usize = 3;

/// That moment. A path that takes longer there and back, or that was busy, is
/// found by the attempts after those.
const HASTE: Duration = Duration::from_millis(200);

/// How long a client waits for its checks to be answered, each time, if it is
/// in no haste or somebody has answered. Longer than any round trip worth
/// having.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long either side waits for what the other says, which may first have
/// to ask a server and send it by the slow way.
pub(super) const WORD_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the second handshake may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);

/// How a direct path to the peer is looked for.
#[derive(Debug, Clone)]
pub struct Direct {
    servers: Vec<String>,
    /// Port of the end that the host keeps, or 0 for any.
    host_port: u16,
    /// Whether an address that only means something inside a network is
    /// taken. A peer that names one could point this machine at its
    /// neighbours.
    anywhere: bool,
}

impl Default for Direct {
    fn default() -> Self {
        Self {
            servers: SERVERS.map(str::to_owned).to_vec(),
            host_port: HOST_PORT,
            anywhere: false,
        }
    }
}

impl Direct {
    /// Looks for a path inside one machine, as tests do, which reach no
    /// other: between the addresses that `servers` say, with the end that the
    /// host keeps on `host_port`, or on any port if that is 0.
    #[must_use]
    pub fn within_this_machine(servers: Vec<String>, host_port: u16) -> Self {
        Self {
            servers,
            host_port,
            anywhere: true,
        }
    }

    fn takes(&self, addresses: Addresses) -> bool {
        [addresses.kept, addresses.new]
            .iter()
            .all(|address| address.port() != 0 && (self.anywhere || is_public(*address.ip())))
    }
}

/// A direct path that was found, and the connection over it.
#[derive(Debug)]
pub(super) struct Found {
    /// Which search found it, from 1: both sides count alike, by the streams
    /// they talk on.
    pub(super) number: u32,
    pub(super) connection: quinn::Connection,
    /// What the connection runs on. Declared after it so that it outlives it
    /// on drop, which may be anywhere: a search ends when nobody waits for it
    /// any more.
    pub(super) endpoint: Aside,
}

/// A first connection that searches are made over, after those `before` it.
#[derive(Debug, Clone)]
pub(super) struct Searched {
    pub(super) connection: quinn::Connection,
    /// How many searches there were before the first on this one.
    pub(super) before: u32,
}

impl Searched {
    /// The connection that everything begins with.
    pub(super) fn from_the_start(connection: quinn::Connection) -> Self {
        Self {
            connection,
            before: 0,
        }
    }

    /// Which search the one on this stream of the connection is, from 1.
    pub(super) fn number_of(&self, stream: &SendStream) -> Option<u32> {
        let on_this_one = u32::try_from(stream.id().index()).ok()?.checked_add(1)?;
        self.before.checked_add(on_this_one)
    }
}

/// Whether both ends of `connection` look for a direct path: each says so
/// in the handshake.
pub(super) fn is_wanted_by_both(connection: &quinn::Connection) -> bool {
    tls::speaks(connection, DIRECT_ALPN)
}

/// The client's side: looks for a direct path to the host at the other end
/// of `first`, and connects over it with `config`.
///
/// Returns `None` when there is none, or none that takes less there and back
/// than `first` and `longer`; `first` is then as good as before. Blocks, and
/// must not be called inside an async runtime.
pub(super) fn to_the_host(
    first: &Searched,
    longer: Duration,
    direct: &Direct,
    config: quinn::ClientConfig,
) -> Option<Found> {
    let runtime = Endpoint::runtime().ok()?;
    let (send, receive) = runtime.block_on(async {
        timeout(WORD_TIMEOUT, first.connection.open_bi())
            .await
            .ok()?
            .ok()
    })?;
    let number = first.number_of(&send)?;
    let mut talk = Talk::over(send, receive);
    let given = || Some(first.connection.rtt() + longer);
    let (endpoint, connection) = connect(runtime, &mut talk, direct, given, config).ok()?;
    Some(Found {
        number,
        connection,
        endpoint: Aside::keeping(endpoint),
    })
}

/// Why a client goes on by no direct path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum NoPath {
    #[error("this machine could not open a socket")]
    NoSocket,
    #[error(
        "no STUN server said at which address the internet sees this machine, whose network may \
         let out no UDP"
    )]
    Unseen,
    #[error("the host was told to look for none")]
    Off,
    #[error("the host gave up, or does not know at which address the internet sees it")]
    Declined,
    #[error("the routers of the two let nothing through to each other")]
    Unanswered,
    #[error("the way there is no faster than the one there is already")]
    Slower,
}

/// Opens a path to the host that `talk` leads to and connects over it with
/// `config`, all on `runtime`. A path has to take less there and back than
/// `given` says, if there is a connection that it has to be worth leaving.
pub(super) fn connect(
    runtime: Runtime,
    talk: &mut Talk,
    direct: &Direct,
    given: impl Fn() -> Option<Duration>,
    config: quinn::ClientConfig,
) -> Result<(Arc<Endpoint>, quinn::Connection), NoPath> {
    let opened = runtime.block_on(open_to_the_host(given, direct, talk));
    let (path, host) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            // The host waits to hear which connection the client goes on with.
            runtime.block_on(talk.say(Word::Stay));
            give_back(runtime);
            return Err(why);
        }
    };
    let socket = path.into_socket().map_err(|_| NoPath::NoSocket)?;
    let endpoint = Endpoint::on(socket, runtime, None).map_err(|_| NoPath::NoSocket)?;
    let connected = endpoint.runtime.block_on(async {
        let connecting = endpoint
            .quic
            .connect_with(config, host.into(), SERVER_NAME)
            .ok()?;
        let connected = timeout(HANDSHAKE_TIMEOUT, connecting).await;
        let connection = connected.ok().and_then(Result::ok);
        if connection.is_none() {
            tracing::info!("the host did not answer on the direct path");
            // The host may have heard this side all the same, and must not
            // take the end of the endpoint for that of the client.
            endpoint.quic.close(CLOSE_MOVED, b"nobody answered");
            talk.say(Word::Stay).await;
        }
        connection
    });
    Ok((endpoint, connected.ok_or(NoPath::Unanswered)?))
}

async fn open_to_the_host(
    given: impl Fn() -> Option<Duration>,
    direct: &Direct,
    talk: &mut Talk,
) -> Result<(Path, SocketAddrV4), NoPath> {
    let mut ends = Ends::from_port(0).map_err(|_| NoPath::NoSocket)?;
    let mut before = None;
    for attempt in 1..=ATTEMPTS {
        if let Some(before) = before {
            ends.renew(before).map_err(|_| NoPath::NoSocket)?;
        }
        let here = ends.addresses(&direct.servers).await;
        let asked = Instant::now();
        talk.say(Word::At(here.ok_or(NoPath::Unseen)?))
            .await
            .ok_or(NoPath::Declined)?;
        let host = match timeout(WORD_TIMEOUT, talk.hear()).await.ok().flatten() {
            Some(Word::At(host)) => host,
            Some(Word::Off) => return Err(NoPath::Off),
            Some(Word::Stay) | None => return Err(NoPath::Declined),
        };
        if !direct.takes(host) {
            return Err(NoPath::Declined);
        }

        let given = given();
        let limit = given.unwrap_or(Duration::MAX);
        let silence = silence_of(attempt, given.is_none().then(|| asked.elapsed()));
        let Some(answered) = first_answer(&mut ends, host, limit, silence).await else {
            tracing::debug!(attempt, "nobody answered on the direct path");
            before = Some(host);
            continue;
        };
        let Answered {
            end,
            host,
            round_trip,
        } = answered;
        tracing::info!(
            attempt,
            ?end,
            round_trip_ms = round_trip.as_millis(),
            given_round_trip_ms = given.map(|given| given.as_millis()),
            "a direct path to the host is open"
        );
        if round_trip >= limit {
            return Err(NoPath::Slower);
        }
        return Ok((ends.into_path(end), host));
    }
    tracing::info!("no direct path to the host was found");
    Err(NoPath::Unanswered)
}

/// An end of the client that the host answered.
#[derive(Debug, Clone, Copy)]
struct Answered {
    end: End,
    /// The end of the host that did.
    host: SocketAddrV4,
    round_trip: Duration,
}

/// How long nobody may answer in `attempt`, counted from 1, before it is given
/// up. If the two have no connection yet, what they said to each other took
/// `asked` there and back.
fn silence_of(attempt: usize, asked: Option<Duration>) -> Duration {
    if attempt > HASTY_ATTEMPTS {
        return ATTEMPT_TIMEOUT;
    }
    // Without a connection there is nothing to go on by meanwhile. What was said
    // went by somebody else and back, which no path takes longer than.
    asked.map_or(HASTE, |asked| asked.clamp(HASTE, ATTEMPT_TIMEOUT))
}

/// Checks the paths from both of `ends` to those of `host` at once. Returns
/// the first that proves faster than `given`, or else the fastest that was
/// answered while the attempt lasted. One is given up after `silence`.
async fn first_answer(
    ends: &mut Ends,
    host: Addresses,
    given: Duration,
    silence: Duration,
) -> Option<Answered> {
    let mut checks: FuturesUnordered<_> = ends
        .towards(host)
        .into_iter()
        .map(|(end, path, host)| async move {
            let round_trip = checked(path, host, given, silence).await?;
            Some(Answered {
                end,
                host,
                round_trip,
            })
        })
        .collect();
    let mut fastest: Option<Answered> = None;
    while let Some(checked) = checks.next().await {
        let Some(answered) = checked else { continue };
        if fastest.is_none_or(|fastest| answered.round_trip < fastest.round_trip) {
            fastest = Some(answered);
        }
        if answered.round_trip < given {
            break;
        }
    }
    fastest
}

/// Checks `path` to `host` for as long as an attempt lasts, or until an
/// answer took less there and back than `given`. Returns the least that any
/// took, or `None` if nobody answered within `silence`.
///
/// One answer that is late says little of a path: either machine may have
/// been busy at that moment, and what is decided by it holds for the whole
/// connection.
async fn checked(
    path: &mut Path,
    host: SocketAddrV4,
    given: Duration,
    silence: Duration,
) -> Option<Duration> {
    let began = Instant::now();
    let mut least: Option<Duration> = None;
    while least.is_none_or(|least| least >= given) {
        let lasts = least.map_or(silence, |_| ATTEMPT_TIMEOUT);
        match timeout_at(began + lasts, path.hear(host)).await {
            Ok(Heard::Answer(round_trip)) => {
                least = Some(least.map_or(round_trip, |least| least.min(round_trip)));
            }
            Ok(Heard::Quic) => {}
            Err(_) => break,
        }
    }
    least
}

/// Helps the client at the other end of `first`, which asked on `streams`,
/// to open a direct path, if the `offer` is for it, and accepts its
/// connection over that if it proves the identity it proved on `first`.
///
/// Returns `None` when the client stays with `first`. Blocks, and must not
/// be called inside an async runtime.
pub(super) fn help_the_client(
    first: &Searched,
    (send, receive): (SendStream, RecvStream),
    offer: &Offer,
) -> Option<Found> {
    let runtime = Endpoint::runtime().ok()?;
    let number = first.number_of(&send)?;
    let first = &first.connection;
    let mut talk = Talk::over(send, receive);
    if !offer.is_for(first) {
        runtime.block_on(talk.say(Word::Stay));
        give_back(runtime);
        return None;
    }
    let (endpoint, connection) = accept(runtime, &mut talk, offer, tls::proved_by(first)?)?;
    Some(Found {
        number,
        connection,
        endpoint: Aside::keeping(endpoint),
    })
}

/// Opens a path to `client`, which `talk` leads to, and accepts its
/// connection over that, all on `runtime`, if it proves that it is the one,
/// and the `offer` is still for it by then.
pub(super) fn accept(
    runtime: Runtime,
    talk: &mut Talk,
    offer: &Offer,
    client: Fingerprint,
) -> Option<(Arc<Endpoint>, quinn::Connection)> {
    let opened = runtime.block_on(async {
        match &offer.direct {
            Some(direct) => open_to_the_client(direct, talk).await,
            None => turn_down(talk).await,
        }
    });
    let Some((path, address)) = opened else {
        give_back(runtime);
        return None;
    };
    let config = Some(offer.config.clone());
    let endpoint = Endpoint::on(path.into_socket().ok()?, runtime, config).ok()?;
    let connection = endpoint.runtime.block_on(async {
        timeout(HANDSHAKE_TIMEOUT, accept_only(&endpoint, address.into()))
            .await
            .ok()?
    });
    if let Some(connection) = connection {
        // This socket is for one client, and it is here.
        endpoint.quic.set_server_config(None);
        // What one client began no other goes on with, whoever knows how.
        if tls::proved_by(&connection) != Some(client) {
            tracing::warn!("another client than the one that asked came by the direct path");
            return None;
        }
        // Looking took a while, in which it may have been forgotten.
        if !offer.is_for(&connection) {
            connection.close(CLOSE_MOVED, b"not for this client");
            return None;
        }
        return Some((endpoint, connection));
    }
    // It says so when it could not connect either.
    let _ = endpoint
        .runtime
        .block_on(timeout(WORD_TIMEOUT, talk.hear()));
    None
}

/// Ends `runtime` without waiting for what it still does: the name of a
/// server may take the system long to look up, or for ever.
pub(super) fn give_back(runtime: Runtime) {
    runtime.shutdown_background();
}

/// Tells a client that asks for a path that this side was told to look for
/// none. No server is asked for it, and no address said. Opens none.
async fn turn_down(talk: &mut Talk) -> Option<(Path, SocketAddrV4)> {
    timeout(WORD_TIMEOUT, talk.hear()).await.ok()??;
    talk.say(Word::Off).await?;
    tracing::warn!(
        "a client was turned away: nothing but a direct path leads to it, and this host was told \
         to look for none"
    );
    None
}

/// Waits until the client begins to speak QUIC over a path to an address it
/// named last. Returns this end of the path, and that address.
async fn open_to_the_client(direct: &Direct, talk: &mut Talk) -> Option<(Path, SocketAddrV4)> {
    let mut ends = Ends::from_port(direct.host_port).ok()?;
    let mut client = None;
    for _ in 0..=ATTEMPTS {
        let word = tokio::select! {
            word = timeout(WORD_TIMEOUT, talk.hear()) => word.ok()??,
            Some((end, client)) = until_quic(&mut ends, client) => {
                return Some((ends.into_path(end), client));
            }
        };
        let Word::At(named) = word else {
            return None;
        };
        if !direct.takes(named) {
            tracing::debug!(?named, "a client named an address that is not public");
            return None;
        }
        if let Some(before) = client {
            ends.renew(before).ok()?;
        }
        let Some(here) = ends.addresses(&direct.servers).await else {
            talk.say(Word::Stay).await?;
            return None;
        };
        talk.say(Word::At(here)).await?;
        client = Some(named);
    }
    None
}

/// Checks the paths to `client`, if it has named its addresses, until it
/// speaks QUIC over one: which end of this side heard it, and from where.
/// The answers of the client do not matter to a host: it is the client that
/// decides.
async fn until_quic(ends: &mut Ends, client: Option<Addresses>) -> Option<(End, SocketAddrV4)> {
    let mut paths: FuturesUnordered<_> = ends
        .towards(client?)
        .into_iter()
        .map(|(end, path, client)| async move {
            while path.hear(client).await != Heard::Quic {}
            (end, client)
        })
        .collect();
    paths.next().await
}

/// Accepts a connection from `client` and from nobody else.
pub(super) async fn accept_only(
    endpoint: &Endpoint,
    client: SocketAddr,
) -> Option<quinn::Connection> {
    while let Some(incoming) = endpoint.quic.accept().await {
        if incoming.remote_address() == client {
            return incoming.await.ok();
        }
        incoming.ignore();
    }
    None
}

/// Whether `address` is one of the internet, and not of a private network,
/// of this machine, or of none or many.
fn is_public(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    // What a carrier uses inside its network, and Tailscale inside its own.
    let shared = first == 100 && (64..128).contains(&second);
    !(first == 0
        || first >= 224
        || shared
        || address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation())
}

#[cfg(test)]
pub(super) mod tests;

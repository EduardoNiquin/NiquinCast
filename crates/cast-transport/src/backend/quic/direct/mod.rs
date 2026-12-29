//! A direct path between two machines that already have a slower one.
//!
//! A client reaches its host by the address its user gives, which may lead
//! through a private network that takes the long way. Over that first
//! connection, encrypted and with the host's identity proved, each side
//! tells the other the address the internet sees it at. Both then open a
//! [`path`] between those, and the client connects again over it. The
//! first connection is there if none of it works, and stays there for when
//! the path stops working (ADR 0065). See ADR 0043.

mod ends;
mod offer;
mod path;
mod stun;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use quinn::crypto::rustls::HandshakeData;
use quinn::{RecvStream, SendStream, VarInt};
use tokio::runtime::Runtime;
use tokio::time::timeout;

use self::ends::{Addresses, End, Ends};
pub(super) use self::offer::Offer;
use self::path::{Heard, Path};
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
const ATTEMPTS: usize = 4;

/// How long a client waits for its checks to be answered, each time. Longer
/// than any round trip worth having.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long either side waits for what the other says, which may first have
/// to ask a server and send it by the slow way.
const WORD_TIMEOUT: Duration = Duration::from_secs(5);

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
    /// Which search over the first connection found it, from 1: both sides
    /// count alike, by the streams they talk on.
    pub(super) number: u32,
    pub(super) connection: quinn::Connection,
    /// What the connection runs on. Declared after it so that it outlives it
    /// on drop, which may be anywhere: a search ends when nobody waits for it
    /// any more.
    pub(super) endpoint: Aside,
}

/// Whether both ends of `connection` look for a direct path: each says so
/// in the handshake.
pub(super) fn is_wanted_by_both(connection: &quinn::Connection) -> bool {
    connection
        .handshake_data()
        .and_then(|data| data.downcast::<HandshakeData>().ok())
        .is_some_and(|data| data.protocol.as_deref() == Some(DIRECT_ALPN))
}

/// The client's side: looks for a direct path to the host at the other end
/// of `first`, and connects over it with `config`.
///
/// Returns `None` when there is none, or none that is faster than `first`,
/// which is then as good as before. Blocks, and must not be called inside
/// an async runtime.
pub(super) fn to_the_host(
    first: &quinn::Connection,
    direct: &Direct,
    config: quinn::ClientConfig,
) -> Option<Found> {
    let runtime = Endpoint::runtime().ok()?;
    let mut talk = runtime.block_on(async {
        let (send, receive) = timeout(WORD_TIMEOUT, first.open_bi()).await.ok()?.ok()?;
        Some(Talk::over(send, receive))
    })?;

    let number = talk.number()?;
    let found = runtime.block_on(open_to_the_host(first, direct, &mut talk));
    let Some((path, host)) = found else {
        // The host waits to hear which connection the client goes on with.
        runtime.block_on(talk.say(Word::Stay));
        give_back(runtime);
        return None;
    };
    let endpoint = Endpoint::on(path.into_socket().ok()?, runtime, None).ok()?;
    let connection = endpoint.runtime.block_on(async {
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
    })?;
    Some(Found {
        number,
        connection,
        endpoint: Aside::keeping(endpoint),
    })
}

async fn open_to_the_host(
    first: &quinn::Connection,
    direct: &Direct,
    talk: &mut Talk,
) -> Option<(Path, SocketAddrV4)> {
    let mut ends = Ends::from_port(0).ok()?;
    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            ends.renew().ok()?;
        }
        let here = ends.addresses(&direct.servers).await?;
        talk.say(Word::At(here)).await?;
        let Some(Word::At(host)) = timeout(WORD_TIMEOUT, talk.hear()).await.ok()? else {
            return None;
        };
        if !direct.takes(host) {
            return None;
        }

        let given = first.rtt();
        let Some(answered) = first_answer(&mut ends, host, given).await else {
            tracing::debug!(attempt, "nobody answered on the direct path");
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
            given_round_trip_ms = given.as_millis(),
            "a direct path to the host is open"
        );
        return (round_trip < given).then(|| (ends.into_path(end), host));
    }
    tracing::info!("no direct path to the host was found");
    None
}

/// An end of the client that the host answered.
#[derive(Debug, Clone, Copy)]
struct Answered {
    end: End,
    /// The end of the host that did.
    host: SocketAddrV4,
    round_trip: Duration,
}

/// Checks the paths from both of `ends` to those of `host` at once. Returns
/// the first that proves faster than `given`, or else the fastest that was
/// answered while the attempt lasted.
async fn first_answer(ends: &mut Ends, host: Addresses, given: Duration) -> Option<Answered> {
    let mut checks: FuturesUnordered<_> = ends
        .towards(host)
        .into_iter()
        .map(|(end, path, host)| async move {
            let round_trip = checked(path, host, given).await?;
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
/// took, or `None` if nobody answered.
///
/// One answer that is late says little of a path: either machine may have
/// been busy at that moment, and what is decided by it holds for the whole
/// connection.
async fn checked(path: &mut Path, host: SocketAddrV4, given: Duration) -> Option<Duration> {
    let mut least: Option<Duration> = None;
    let _ = timeout(ATTEMPT_TIMEOUT, async {
        while least.is_none_or(|least| least >= given) {
            if let Heard::Answer(round_trip) = path.hear(host).await {
                least = Some(least.map_or(round_trip, |least| least.min(round_trip)));
            }
        }
    })
    .await;
    least
}

/// The host's side of the first search, before anything else is said: waits
/// for the client at the other end of `first` to ask, and then does as
/// [`help_the_client`].
///
/// Returns `None` when the client stays with `first`. Blocks, and must not
/// be called inside an async runtime.
pub(super) fn to_the_client(first: &quinn::Connection, offer: &Offer) -> Option<Found> {
    // One search at a time, for as long as the connection lasts.
    first.set_max_concurrent_bi_streams(VarInt::from_u32(1));
    let runtime = Endpoint::runtime().ok()?;
    let asked = runtime.block_on(async { timeout(WORD_TIMEOUT, first.accept_bi()).await });
    give_back(runtime);
    help_the_client(first, asked.ok()?.ok()?, offer)
}

/// Helps the client at the other end of `first`, which asked on `streams`,
/// to open a direct path, if the `offer` is for it, and accepts its
/// connection over that if it proves the identity it proved on `first`.
///
/// Returns `None` when the client stays with `first`. Blocks, and must not
/// be called inside an async runtime.
pub(super) fn help_the_client(
    first: &quinn::Connection,
    (send, receive): (SendStream, RecvStream),
    offer: &Offer,
) -> Option<Found> {
    let runtime = Endpoint::runtime().ok()?;
    let mut talk = Talk::over(send, receive);
    let number = talk.number()?;
    if !offer.is_for(first) {
        runtime.block_on(talk.say(Word::Stay));
        give_back(runtime);
        return None;
    }

    let Some((path, client)) = runtime.block_on(open_to_the_client(&offer.direct, &mut talk))
    else {
        give_back(runtime);
        return None;
    };
    let endpoint = Endpoint::on(
        path.into_socket().ok()?,
        runtime,
        Some(offer.config.clone()),
    )
    .ok()?;
    let connection = endpoint.runtime.block_on(async {
        timeout(HANDSHAKE_TIMEOUT, accept_only(&endpoint, client.into()))
            .await
            .ok()?
    });
    if let Some(connection) = connection {
        // This socket is for one client, and it is here.
        endpoint.quic.set_server_config(None);
        // What one client began no other goes on with, whoever knows how.
        if tls::proved_by(&connection) != tls::proved_by(first) {
            tracing::warn!("another client than the one that asked came by the direct path");
            return None;
        }
        // Looking took a while, in which it may have been forgotten.
        if !offer.is_for(&connection) {
            connection.close(CLOSE_MOVED, b"not for this client");
            return None;
        }
        return Some(Found {
            number,
            connection,
            endpoint: Aside::keeping(endpoint),
        });
    }
    // It says so when it could not connect either.
    let _ = endpoint
        .runtime
        .block_on(timeout(WORD_TIMEOUT, talk.hear()));
    None
}

/// Tells the client at the other end of `first`, which looks for a direct
/// path, that this host does not help it to one.
pub(super) async fn decline(first: &quinn::Connection) {
    first.set_max_concurrent_bi_streams(VarInt::from_u32(1));
    let asked = timeout(WORD_TIMEOUT, first.accept_bi()).await;
    first.set_max_concurrent_bi_streams(VarInt::from_u32(0));
    if let Ok(Ok((send, receive))) = asked {
        Talk::over(send, receive).say(Word::Stay).await;
    }
}

/// Ends `runtime` without waiting for what it still does: the name of a
/// server may take the system long to look up, or for ever.
fn give_back(runtime: Runtime) {
    runtime.shutdown_background();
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
        if client.is_some() {
            ends.renew().ok()?;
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
async fn accept_only(endpoint: &Endpoint, client: SocketAddr) -> Option<quinn::Connection> {
    while let Some(incoming) = endpoint.quic.accept().await {
        if incoming.remote_address() == client {
            return incoming.await.ok();
        }
        incoming.ignore();
    }
    None
}

/// What the two sides tell each other over the first connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    /// There is no direct path: the first connection is the one.
    Stay,
    /// The internet sees the two ends of this side at these addresses.
    At(Addresses),
}

/// Bytes of an IPv4 address and a port.
const ADDRESS_LEN: usize = 4 + 2;
/// Bytes of a [`Word`]: which one, and two addresses.
const WORD_LEN: usize = 1 + 2 * ADDRESS_LEN;
const STAY: u8 = 0x00;
const AT: u8 = 0x01;

impl Word {
    fn write(self) -> [u8; WORD_LEN] {
        let mut bytes = [0; WORD_LEN];
        if let Self::At(Addresses { kept, new }) = self {
            bytes[0] = AT;
            let written = |address: SocketAddrV4| {
                let ([a, b, c, d], [p0, p1]) =
                    (address.ip().octets(), address.port().to_le_bytes());
                [a, b, c, d, p0, p1]
            };
            let (first, second) = bytes[1..].split_at_mut(ADDRESS_LEN);
            first.copy_from_slice(&written(kept));
            second.copy_from_slice(&written(new));
        } else {
            bytes[0] = STAY;
        }
        bytes
    }

    fn read(bytes: [u8; WORD_LEN]) -> Option<Self> {
        let address = |place: &[u8; ADDRESS_LEN]| {
            let [a, b, c, d, p0, p1] = *place;
            SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), u16::from_le_bytes([p0, p1]))
        };
        let (kind, addresses) = bytes.split_first()?;
        match *kind {
            STAY => Some(Self::Stay),
            AT => {
                let (kept, rest) = addresses.split_first_chunk()?;
                Some(Self::At(Addresses {
                    kept: address(kept),
                    new: address(rest.first_chunk()?),
                }))
            }
            _ => None,
        }
    }
}

/// The stream the two sides talk on.
#[derive(Debug)]
struct Talk {
    send: SendStream,
    receive: RecvStream,
    /// What has arrived of the next word.
    heard: [u8; WORD_LEN],
    len: usize,
}

impl Talk {
    fn over(send: SendStream, receive: RecvStream) -> Self {
        Self {
            send,
            receive,
            heard: [0; WORD_LEN],
            len: 0,
        }
    }

    /// Which search this is, from 1.
    fn number(&self) -> Option<u32> {
        let before = u32::try_from(self.send.id().index()).ok()?;
        before.checked_add(1)
    }

    async fn say(&mut self, word: Word) -> Option<()> {
        self.send.write_all(&word.write()).await.ok()
    }

    /// The next word, or `None` if the peer has no more to say or says
    /// what is none. May be dropped and called again: what had arrived is
    /// kept.
    async fn hear(&mut self) -> Option<Word> {
        while self.len < WORD_LEN {
            let read = self.receive.read(&mut self.heard[self.len..]).await;
            self.len += read.ok()??;
        }
        self.len = 0;
        Word::read(self.heard)
    }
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

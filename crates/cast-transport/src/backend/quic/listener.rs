//! The accepting end: a host waiting for clients.

use std::net::SocketAddr;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use cast_identity::{Fingerprint, Identity};

use super::config::{HANDSHAKE_TIMEOUT, STALL_TIMEOUT, WAITING_CLIENTS};
use super::direct::{self, Direct};
use super::link::{self, CLOSE_ABORTED, Endpoint, setup_error};
use super::tls;
use super::waiting_room::{Client, Place, WaitingRoom};
use crate::{Accepted, HangUp, Listener, ReceiveLimits, TransportError};

/// Accepts connections from clients.
///
/// Clients are admitted in the background as they arrive and wait to be taken
/// with [`accept`](Listener::accept). Some may wait at once, and few of them
/// from one address; beyond that, new clients are refused before anything is
/// spent on them.
///
/// Dropping the listener turns away the clients that wait and refuses those
/// that arrive later. Connections that were accepted live on.
#[derive(Debug)]
pub struct QuicListener {
    pub(super) endpoint: Arc<Endpoint>,
    local_address: SocketAddr,
    room: Arc<WaitingRoom>,
    limits: ReceiveLimits,
    stall_timeout: Duration,
}

impl QuicListener {
    /// Starts listening on the UDP `address` and proving `identity`. Its
    /// connections accept from their clients messages within `limits`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Setup`] when the identity is unusable or the
    /// address cannot be bound.
    pub fn bind(
        address: SocketAddr,
        identity: &Identity,
        limits: ReceiveLimits,
    ) -> Result<Self, TransportError> {
        Self::bind_with_stall_timeout(address, identity, limits, STALL_TIMEOUT)
    }

    /// Like [`bind`](Self::bind), for a host that helps those of its
    /// clients that ask for it to find a `direct` path, as
    /// [`connect_directly`](super::connect_directly) does.
    ///
    /// It takes some seconds, and packets sent to where the client says, so
    /// the host does it for those clients alone that `is_known` says yes to.
    /// Any other goes on with the connection it has.
    ///
    /// # Errors
    ///
    /// Those of [`bind`](Self::bind).
    pub fn bind_with_direct_paths(
        address: SocketAddr,
        identity: &Identity,
        limits: ReceiveLimits,
        direct: Direct,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
    ) -> Result<Self, TransportError> {
        let offer = Offer {
            direct,
            is_known: Arc::new(is_known),
            config: tls::server(identity, limits, false)?,
        };
        Self::start(address, identity, limits, STALL_TIMEOUT, Some(offer))
    }

    /// Like [`bind`](Self::bind), with another time after which a stalled
    /// client is given up on. Tests use it to see a stall without the wait.
    pub(super) fn bind_with_stall_timeout(
        address: SocketAddr,
        identity: &Identity,
        limits: ReceiveLimits,
        stall_timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::start(address, identity, limits, stall_timeout, None)
    }

    fn start(
        address: SocketAddr,
        identity: &Identity,
        limits: ReceiveLimits,
        stall_timeout: Duration,
        offer: Option<Offer>,
    ) -> Result<Self, TransportError> {
        let config = tls::server(identity, limits, offer.is_some())?;
        let endpoint = Endpoint::open(address, Some(config))?;
        let local_address = endpoint.quic.local_addr().map_err(setup_error)?;

        let room = WaitingRoom::with_places(WAITING_CLIENTS);
        endpoint.runtime.spawn(admit_clients(
            endpoint.quic.clone(),
            Arc::clone(&room),
            offer.map(Arc::new),
        ));
        Ok(Self {
            endpoint,
            local_address,
            room,
            limits,
            stall_timeout,
        })
    }

    /// The address the listener is bound to, with the port actually in use.
    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        self.local_address
    }
}

impl Listener for QuicListener {
    fn accept(&mut self, timeout: Duration) -> Option<Accepted> {
        let Self {
            endpoint,
            room,
            limits,
            stall_timeout,
            ..
        } = self;
        // The timer has to be created inside the runtime that drives it. A
        // client that already waits wins over a timeout that has run out.
        let waited = async { tokio::time::timeout(timeout, room.next()).await };
        let client = endpoint.runtime.block_on(waited).ok()?;
        // The handshake fails without one, so this lets nobody go.
        let fingerprint = tls::proved_by(&client.connection)?;
        let endpoint = client.endpoint.as_ref().unwrap_or(endpoint);
        let hang_up = Box::new(client.connection.clone());
        let connection = link::establish(endpoint, client.connection, *limits, *stall_timeout);
        Some(Accepted {
            connection,
            client: fingerprint,
            hang_up,
        })
    }
}

impl HangUp for quinn::Connection {
    fn hang_up(&self) {
        self.close(CLOSE_ABORTED, b"dropped");
    }
}

/// What a listener offers the clients that look for a direct path.
struct Offer {
    direct: Direct,
    /// Whether it is for the client with this fingerprint.
    is_known: Arc<dyn Fn(Fingerprint) -> bool + Send + Sync>,
    /// For the connection over that path.
    config: quinn::ServerConfig,
}

impl Offer {
    /// Whether the offer is for the client at the other end of `connection`.
    async fn is_for(&self, connection: &quinn::Connection) -> bool {
        let Some(client) = tls::proved_by(connection) else {
            return false;
        };
        // It may look into a file, which must not hold up the connections.
        let is_known = Arc::clone(&self.is_known);
        let asked = tokio::task::spawn_blocking(move || is_known(client));
        asked.await.unwrap_or(false)
    }
}

impl Drop for QuicListener {
    fn drop(&mut self) {
        self.room.close();
    }
}

/// Decides about every client that arrives: completes the handshake of those
/// that get a place in `room` and refuses the others.
///
/// Each handshake runs on its own, so a slow or failing client delays nobody.
/// Nothing a stranger can cause is logged above `debug`: the log is not
/// theirs to fill.
async fn admit_clients(quic: quinn::Endpoint, room: Arc<WaitingRoom>, offer: Option<Arc<Offer>>) {
    while let Some(incoming) = quic.accept().await {
        let remote = incoming.remote_address();

        // The address a first packet claims to come from may be forged. One
        // small packet asks the client to prove that it receives there,
        // before a handshake is started or a place is held for it.
        if !incoming.remote_address_validated() {
            if incoming.retry().is_err() {
                tracing::debug!(%remote, "a client could not be asked to prove its address");
            }
            continue;
        }

        let Some(place) = room.hold_a_place(remote.ip()) else {
            tracing::debug!(%remote, "refused a client: there is no place to wait");
            incoming.refuse();
            continue;
        };
        let offer = offer.clone();
        tokio::spawn(async move {
            // Connecting stops when it is given up on: what waits for it is
            // dropped.
            let connecting = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming.into_future());
            match connecting.await {
                Ok(Ok(client)) => {
                    tracing::debug!(%remote, "a client connected");
                    let offer = offer.filter(|_| direct::is_wanted_by_both(&client));
                    match offer {
                        Some(offer) if offer.is_for(&client).await => {
                            // It blocks, and the client holds its place
                            // while it lasts, so few of these run at once.
                            thread::spawn(move || seat_closer(client, &offer, place));
                        }
                        Some(_) => {
                            place.seat(client.clone().into());
                            direct::decline(&client).await;
                        }
                        None => place.seat(client.into()),
                    }
                }
                Ok(Err(error)) => tracing::debug!(%remote, %error, "a connection attempt failed"),
                Err(_) => tracing::debug!(%remote, "a client took too long to connect"),
            }
        });
    }
}

/// Seats the client at the other end of `first` in `place`, with the direct
/// connection to it if one is found.
fn seat_closer(first: quinn::Connection, offer: &Offer, place: Place) {
    let found = direct::to_the_client(&first, &offer.direct, offer.config.clone());
    let client = if let Some((endpoint, connection)) = found {
        tracing::info!(
            remote = %connection.remote_address(),
            round_trip_ms = connection.rtt().as_millis(),
            "the client moved to a direct path"
        );
        Client {
            connection,
            endpoint: Some(endpoint),
        }
    } else {
        first.into()
    };
    place.seat(client);
}

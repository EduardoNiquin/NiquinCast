//! The accepting end: a host waiting for clients.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use cast_identity::{Fingerprint, Identity};
use quinn::VarInt;

use super::config::{HANDSHAKE_TIMEOUT, STALL_TIMEOUT, WAITING_CLIENTS};
use super::direct::{self, Direct, Offer};
use super::introduced::Introducer;
use super::line::CLOSE_ABORTED;
use super::link::{self, Aside, Endpoint, setup_error};
use super::tls;
use super::waiting_room::{Client, Moves, WaitingRoom};
use super::ways::{self, First, Search, Streams};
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
    /// It takes packets sent to where the client says, so the host does it for
    /// those clients alone that `is_known` says yes to, and asks it again for
    /// every path. Any other goes on with the connection it has. Of a client
    /// that was told not to look for any, the [`Route`](crate::Route) says so.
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
        let over_it = tls::server(identity, limits, false)?;
        let offer = Offer::new(Some(direct), is_known, over_it);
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
        let config = match offer {
            Some(_) => tls::listener(identity, limits)?,
            None => tls::server(identity, limits, false)?,
        };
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

    /// What lets in clients that reach this host by nothing but somebody else
    /// who introduces them, over the `direct` path that the two open or the
    /// relay that they are given. It proves `identity` to them, which is that
    /// of the listener.
    ///
    /// Without `direct` no path is looked for: nobody is asked for the
    /// address of this host, and no client is told it. A client that is given
    /// a relay stays there, and another one is told why it is not let in.
    ///
    /// It meets those clients alone that `is_known` says yes to, and asks it
    /// again once their path is there.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Setup`] when the identity is unusable.
    pub fn introducer(
        &self,
        identity: &Identity,
        direct: Option<Direct>,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
    ) -> Result<Introducer, TransportError> {
        let over_it = tls::server(identity, self.limits, false)?;
        let offer = Offer::new(direct, is_known, over_it);
        Introducer::into_the(&self.room, offer, identity, self.limits)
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
        let own = client.endpoint.and_then(Aside::into_endpoint);
        let endpoint = own.as_ref().unwrap_or(endpoint);
        let (connection, hang_up) = if let Some(moves) = client.moves {
            let Moves { search, relayed } = moves;
            let first = if relayed {
                First::Relayed(client.connection)
            } else {
                First::Given(client.connection)
            };
            ways::establish(endpoint, first, search, *limits, *stall_timeout)
        } else {
            let hang_up: Box<dyn HangUp> = Box::new(client.connection.clone());
            let connection = link::establish(
                endpoint,
                client.connection,
                *limits,
                *stall_timeout,
                client.route,
            );
            (connection, hang_up)
        };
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
///
/// One that is back for a stream that goes on has a place until it is with
/// that, and is given to nobody.
async fn admit_clients(quic: quinn::Endpoint, room: Arc<WaitingRoom>, offer: Option<Arc<Offer>>) {
    let streams = Streams::default();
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
        let (offer, streams) = (offer.clone(), streams.clone());
        tokio::spawn(async move {
            // Connecting stops when it is given up on: what waits for it is
            // dropped.
            let connecting = tokio::time::timeout(HANDSHAKE_TIMEOUT, incoming.into_future());
            match connecting.await {
                Ok(Ok(client)) => {
                    tracing::debug!(%remote, "a client connected");
                    place.seat(match offer {
                        Some(offer) if tls::is_back(&client) => {
                            return streams.take_back(client, offer).await;
                        }
                        Some(offer) if direct::is_wanted_by_both(&client) => {
                            moving(client, offer, streams)
                        }
                        Some(_) => {
                            let client = Client::from(client);
                            client.route.is_declined();
                            client
                        }
                        None => client.into(),
                    });
                }
                Ok(Err(error)) => tracing::debug!(%remote, %error, "a connection attempt failed"),
                Err(_) => tracing::debug!(%remote, "a client took too long to connect"),
            }
        });
    }
}

/// A client at the other end of `first` that looks for direct paths. It is one
/// also if the `offer` is not for it: both ends said in the handshake how they
/// carry messages.
fn moving(first: quinn::Connection, offer: Arc<Offer>, streams: Streams) -> Client {
    // One search at a time, for as long as the connection lasts.
    first.set_max_concurrent_bi_streams(VarInt::from_u32(1));
    Client {
        moves: Some(Moves {
            search: Search::Host(offer, Some(streams)),
            relayed: false,
        }),
        ..first.into()
    }
}

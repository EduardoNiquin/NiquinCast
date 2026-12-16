//! The accepting end: a host waiting for clients.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use super::config::{STALL_TIMEOUT, WAITING_CLIENTS};
use super::identity::Identity;
use super::link::{self, Endpoint, setup_error};
use super::tls;
use super::waiting_room::WaitingRoom;
use crate::{Connection, ReceiveLimits, TransportError};

/// Accepts connections from clients.
///
/// Clients are admitted in the background as they arrive and wait to be taken
/// with [`accept`](Self::accept). A few may wait at once; beyond that, new
/// clients are refused before anything is spent on them.
///
/// Dropping the listener turns away the clients that wait and refuses those
/// that arrive later. Connections that were accepted live on.
#[derive(Debug)]
pub struct QuicListener {
    endpoint: Arc<Endpoint>,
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

    /// Like [`bind`](Self::bind), with another time after which a stalled
    /// client is given up on. Tests use it to see a stall without the wait.
    pub(super) fn bind_with_stall_timeout(
        address: SocketAddr,
        identity: &Identity,
        limits: ReceiveLimits,
        stall_timeout: Duration,
    ) -> Result<Self, TransportError> {
        let config = tls::server(identity, limits)?;
        let endpoint = Endpoint::open(|| quinn::Endpoint::server(config, address))?;
        let local_address = endpoint.quic.local_addr().map_err(setup_error)?;

        let room = WaitingRoom::with_places(WAITING_CLIENTS);
        endpoint
            .runtime
            .spawn(admit_clients(endpoint.quic.clone(), Arc::clone(&room)));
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

    /// Waits up to `timeout` for a client and returns the connection to it,
    /// or `None` when no client arrived in that time.
    pub fn accept(&mut self, timeout: Duration) -> Option<Connection> {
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
        Some(link::establish(endpoint, client, *limits, *stall_timeout))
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
async fn admit_clients(quic: quinn::Endpoint, room: Arc<WaitingRoom>) {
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

        let Some(place) = room.hold_a_place() else {
            tracing::debug!(%remote, "refused a client: there is no place to wait");
            incoming.refuse();
            continue;
        };
        tokio::spawn(async move {
            match incoming.await {
                Ok(client) => {
                    tracing::info!(%remote, "a client connected");
                    place.seat(client);
                }
                Err(error) => tracing::debug!(%remote, %error, "a connection attempt failed"),
            }
        });
    }
}

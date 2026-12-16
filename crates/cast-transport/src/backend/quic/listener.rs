//! The accepting end: a host waiting for clients.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::config::{STALL_TIMEOUT, WAITING_CLIENTS};
use super::identity::Identity;
use super::link::{self, CLOSE_BUSY, Endpoint, setup_error};
use super::tls;
use crate::{Connection, ReceiveLimits, TransportError};

/// Accepts connections from clients.
///
/// Clients are admitted in the background as they arrive and wait to be taken
/// with [`accept`](Self::accept). A few may wait at once; beyond that, new
/// clients are turned away.
#[derive(Debug)]
pub struct QuicListener {
    endpoint: Arc<Endpoint>,
    local_address: SocketAddr,
    admitted: mpsc::Receiver<quinn::Connection>,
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
        let config = tls::server(identity)?;
        let endpoint = Endpoint::open(|| quinn::Endpoint::server(config, address))?;
        let local_address = endpoint.quic.local_addr().map_err(setup_error)?;

        let (waiting, admitted) = mpsc::channel(WAITING_CLIENTS);
        endpoint
            .runtime
            .spawn(admit_clients(endpoint.quic.clone(), waiting));
        Ok(Self {
            endpoint,
            local_address,
            admitted,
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
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Closed`] when the listener can accept no more
    /// connections.
    pub fn accept(&mut self, timeout: Duration) -> Result<Option<Connection>, TransportError> {
        let Self {
            endpoint,
            admitted,
            limits,
            stall_timeout,
            ..
        } = self;
        let next_client = async {
            loop {
                let connection = admitted.recv().await?;
                // A client that left while it waited is not worth a session.
                if connection.close_reason().is_none() {
                    return Some(connection);
                }
            }
        };

        // The timer has to be created inside the runtime that drives it.
        let waited = async { tokio::time::timeout(timeout, next_client).await };
        match endpoint.runtime.block_on(waited) {
            Ok(Some(connection)) => Ok(Some(link::establish(
                endpoint,
                connection,
                *limits,
                *stall_timeout,
            ))),
            Ok(None) => Err(TransportError::Closed),
            Err(_) => Ok(None),
        }
    }
}

/// Completes the handshake of every client that arrives and hands the
/// connection to the listener through `waiting`.
///
/// Each handshake runs on its own, so a slow or failing client delays nobody.
async fn admit_clients(quic: quinn::Endpoint, waiting: mpsc::Sender<quinn::Connection>) {
    while let Some(incoming) = quic.accept().await {
        let waiting = waiting.clone();
        tokio::spawn(async move {
            let remote = incoming.remote_address();
            let connection = match incoming.await {
                Ok(connection) => connection,
                Err(error) => {
                    tracing::warn!(%remote, %error, "a connection attempt failed");
                    return;
                }
            };

            match waiting.try_send(connection) {
                Ok(()) => tracing::info!(%remote, "a client connected"),
                Err(mpsc::error::TrySendError::Full(connection)) => {
                    tracing::warn!(%remote, "turned a client away: too many are waiting");
                    connection.close(CLOSE_BUSY, b"too many clients are waiting");
                }
                // The listener is gone; dropping the connection closes it.
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        });
    }
}

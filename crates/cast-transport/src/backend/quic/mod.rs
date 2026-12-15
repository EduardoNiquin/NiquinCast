//! QUIC transport: UDP, encrypted and authenticated with TLS 1.3.
//!
//! The host listens with a [`QuicListener`] and proves an [`Identity`]; a
//! client calls [`connect`] with the [`Fingerprint`] of the host it expects
//! and refuses any other.
//!
//! # How messages travel
//!
//! Every message travels on a unidirectional QUIC stream opened by its
//! sender. The first byte of a stream says what it carries:
//!
//! | First byte | The stream carries |
//! |---|---|
//! | `0x00` | Every reliable message of one direction, each preceded by its length as a little-endian `u32` |
//! | `0x01` | One unreliable message: the rest of the stream |
//!
//! An unreliable message on its own stream is never held back by an earlier
//! one that lost a packet, which is the property that class exists for. A
//! lost packet still delays the message it belongs to until QUIC retransmits
//! it; carrying such messages on datagrams with error correction is future
//! work that this mapping does not preclude.
//!
//! # Blocking calls over an async runtime
//!
//! QUIC runs on an async runtime owned by this backend: one worker thread per
//! listener, or per outgoing connection. The traits of this crate are
//! synchronous, so sending blocks the caller until the message is handed to
//! QUIC, and incoming messages cross a bounded queue. The halves of a
//! connection must not be used or dropped from inside another async runtime.

mod identity;
mod receiver;
mod sender;
mod tls;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use quinn::{ConnectionError, VarInt};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

pub use self::identity::{Fingerprint, Identity, IdentityError, InvalidFingerprint};
use self::receiver::QuicReceiver;
use self::sender::QuicSender;
use self::tls::setup;
use crate::{Connection, TransportError};

/// Largest message this transport sends or accepts.
pub const MAX_MESSAGE_LEN: usize = 64 * 1024 * 1024;

const RELIABLE_STREAM: u8 = 0x00;
const SINGLE_MESSAGE_STREAM: u8 = 0x01;

/// The sender closed the connection after delivering its messages.
const CLOSE_DONE: VarInt = VarInt::from_u32(0);
/// The connection was dropped without being closed.
const CLOSE_ABORTED: VarInt = VarInt::from_u32(1);
/// The peer broke the rules of this transport.
const CLOSE_VIOLATION: VarInt = VarInt::from_u32(2);
/// The host has no room for another client.
const CLOSE_BUSY: VarInt = VarInt::from_u32(3);

/// Name sent in the TLS handshake. Hosts are recognized by fingerprint, so it
/// carries no meaning.
const SERVER_NAME: &str = "niquincast";

/// Connected clients that may wait for [`QuicListener::accept`] at once.
const WAITING_CLIENTS: usize = 4;
/// Messages that may wait for the receiver before the peer is slowed down.
const RECEIVE_QUEUE_CAPACITY: usize = 8;
/// How long an endpoint waits for its last packets to leave when it is dropped.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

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
    max_message_len: usize,
}

impl QuicListener {
    /// Starts listening on the UDP `address` and proving `identity`.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Setup`] when the identity is unusable or the
    /// address cannot be bound.
    pub fn bind(address: SocketAddr, identity: &Identity) -> Result<Self, TransportError> {
        Self::bind_with_limit(address, identity, MAX_MESSAGE_LEN)
    }

    fn bind_with_limit(
        address: SocketAddr,
        identity: &Identity,
        max_message_len: usize,
    ) -> Result<Self, TransportError> {
        let config = tls::server(identity)?;
        let endpoint = Endpoint::open(|| quinn::Endpoint::server(config, address))?;
        let local_address = endpoint.quic.local_addr().map_err(setup)?;

        let (waiting, admitted) = mpsc::channel(WAITING_CLIENTS);
        endpoint
            .runtime
            .spawn(admit_clients(endpoint.quic.clone(), waiting));
        Ok(Self {
            endpoint,
            local_address,
            admitted,
            max_message_len,
        })
    }

    /// The address the listener is bound to, with the port actually in use.
    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        self.local_address
    }

    /// Blocks until a client has connected and returns the connection.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Closed`] when the listener can accept no more
    /// connections.
    pub fn accept(&mut self) -> Result<Connection, TransportError> {
        let connection = self
            .admitted
            .blocking_recv()
            .ok_or(TransportError::Closed)?;
        Ok(establish(&self.endpoint, connection, self.max_message_len))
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

/// Connects to the host listening on `address`.
///
/// The connection is refused unless the host proves the identity whose
/// fingerprint is `host`.
///
/// # Errors
///
/// Returns [`TransportError::Connect`] when the host cannot be reached or is
/// not the expected one, and [`TransportError::Setup`] when no local socket
/// can be opened.
pub fn connect(address: SocketAddr, host: Fingerprint) -> Result<Connection, TransportError> {
    let (config, refused) = tls::client(host)?;
    let local_address: SocketAddr = match address {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let endpoint = Endpoint::open(|| quinn::Endpoint::client(local_address))?;

    let connect_error = |error: &dyn std::fmt::Display| {
        TransportError::Connect(match refused.get() {
            Some(proved) => format!("the host proved the identity {proved}, not {host}"),
            None => error.to_string(),
        })
    };
    let connection = endpoint.runtime.block_on(async {
        let connecting = endpoint
            .quic
            .connect_with(config, address, SERVER_NAME)
            .map_err(|error| connect_error(&error))?;
        connecting.await.map_err(|error| connect_error(&error))
    })?;
    Ok(establish(&endpoint, connection, MAX_MESSAGE_LEN))
}

/// A UDP socket speaking QUIC, with the runtime that drives it.
#[derive(Debug)]
struct Endpoint {
    quic: quinn::Endpoint,
    runtime: Runtime,
}

impl Endpoint {
    fn open(
        bind: impl FnOnce() -> std::io::Result<quinn::Endpoint>,
    ) -> Result<Arc<Self>, TransportError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-quic")
            .enable_all()
            .build()
            .map_err(setup)?;
        // The socket registers itself with the runtime it is created in.
        let quic = {
            let _context = runtime.enter();
            bind().map_err(setup)?
        };
        Ok(Arc::new(Self { quic, runtime }))
    }
}

impl Drop for Endpoint {
    /// Gives the packets that close its connections the time to leave before
    /// the runtime that sends them stops.
    fn drop(&mut self) {
        let quic = self.quic.clone();
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, quic.wait_idle()).await;
        });
    }
}

/// One established connection, shared by its two halves.
#[derive(Debug)]
struct Link {
    connection: quinn::Connection,
    /// Declared after the connection so that it outlives it on drop.
    endpoint: Arc<Endpoint>,
}

impl Drop for Link {
    /// Tells the peer right away that this side is gone. Does nothing if the
    /// connection was already closed in an orderly way.
    fn drop(&mut self) {
        self.connection.close(CLOSE_ABORTED, b"dropped");
    }
}

fn establish(
    endpoint: &Arc<Endpoint>,
    connection: quinn::Connection,
    max_message_len: usize,
) -> Connection {
    let (events, queue) = mpsc::channel(RECEIVE_QUEUE_CAPACITY);
    endpoint
        .runtime
        .spawn(receiver::run(connection.clone(), events, max_message_len));

    let link = Arc::new(Link {
        connection,
        endpoint: Arc::clone(endpoint),
    });
    Connection {
        sender: Box::new(QuicSender::new(Arc::clone(&link), max_message_len)),
        receiver: Box::new(QuicReceiver::new(link, queue)),
    }
}

/// Whether a connection ended the way [`MessageSender::close`] ends it.
///
/// [`MessageSender::close`]: crate::MessageSender::close
fn is_orderly(error: &ConnectionError) -> bool {
    match error {
        ConnectionError::LocallyClosed => true,
        ConnectionError::ApplicationClosed(close) => close.error_code == CLOSE_DONE,
        _ => false,
    }
}

fn transport_error(error: &ConnectionError) -> TransportError {
    if is_orderly(error) {
        TransportError::Closed
    } else {
        TransportError::Lost(error.to_string())
    }
}

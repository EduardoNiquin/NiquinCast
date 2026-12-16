//! One QUIC connection, the socket it runs on and the way it ends.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use quinn::{ConnectionError, VarInt};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use super::config::{DRAIN_TIMEOUT, RECEIVE_QUEUE_CAPACITY};
use super::receiver::{self, QuicReceiver};
use super::sender::QuicSender;
use crate::{Connection, ReceiveLimits, TransportError};

/// First byte of the stream that carries every reliable message.
pub(super) const RELIABLE_STREAM: u8 = 0x00;
/// First byte of a stream that carries one unreliable message.
pub(super) const SINGLE_MESSAGE_STREAM: u8 = 0x01;

// Codes sent when closing a connection. Zero is what QUIC itself sends for a
// connection that is dropped without a word, so it has no meaning here.

/// The sender closed the connection after delivering its messages.
pub(super) const CLOSE_DONE: VarInt = VarInt::from_u32(1);
/// The connection was dropped without being closed.
pub(super) const CLOSE_ABORTED: VarInt = VarInt::from_u32(2);
/// The peer broke the rules of this transport.
pub(super) const CLOSE_VIOLATION: VarInt = VarInt::from_u32(3);
/// The host has no room for another client.
pub(super) const CLOSE_BUSY: VarInt = VarInt::from_u32(4);

/// A way in which a peer broke the rules of this transport.
pub(super) type Violation = &'static str;

/// A UDP socket speaking QUIC, with the runtime that drives it.
#[derive(Debug)]
pub(super) struct Endpoint {
    pub(super) quic: quinn::Endpoint,
    pub(super) runtime: Runtime,
}

impl Endpoint {
    pub(super) fn open(
        bind: impl FnOnce() -> std::io::Result<quinn::Endpoint>,
    ) -> Result<Arc<Self>, TransportError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-quic")
            .enable_all()
            .build()
            .map_err(setup_error)?;
        // The socket registers itself with the runtime it is created in.
        let quic = {
            let _context = runtime.enter();
            bind().map_err(setup_error)?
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
pub(super) struct Link {
    pub(super) connection: quinn::Connection,
    /// Set when this side closes the connection because the peer broke the
    /// rules, so that both halves can say why it ended.
    violation: Arc<OnceLock<Violation>>,
    /// How long the peer may go without taking or acknowledging data that
    /// waits for it.
    pub(super) stall_timeout: Duration,
    /// Declared after the connection so that it outlives it on drop.
    pub(super) endpoint: Arc<Endpoint>,
}

impl Link {
    /// The error a caller gets for an operation the end of the connection
    /// prevented.
    pub(super) fn error(&self, end: &ConnectionError) -> TransportError {
        if let Some(violation) = self.violation.get() {
            TransportError::Lost((*violation).to_owned())
        } else if is_orderly(end) {
            TransportError::Closed
        } else {
            TransportError::Lost(end.to_string())
        }
    }

    /// How the connection failed, unless it is open or ended in an orderly
    /// way.
    pub(super) fn failure(&self) -> Option<TransportError> {
        let end = self.connection.close_reason()?;
        match self.error(&end) {
            TransportError::Closed => None,
            failure => Some(failure),
        }
    }

    /// Ends the connection because the peer broke the rules, and returns the
    /// error that says so.
    pub(super) fn give_up(&self, violation: Violation) -> TransportError {
        let violation = disconnect(&self.connection, &self.violation, violation);
        TransportError::Lost(violation.to_owned())
    }

    /// ACK frames received so far: a count that grows while the peer
    /// acknowledges what it is sent.
    pub(super) fn acknowledgements(&self) -> u64 {
        self.connection.stats().frame_rx.acks
    }
}

impl Drop for Link {
    /// Tells the peer right away that this side is gone. Does nothing if the
    /// connection was already closed in an orderly way.
    fn drop(&mut self) {
        self.connection.close(CLOSE_ABORTED, b"dropped");

        // What the path was like explains most of what a stream did on it.
        let path = self.connection.stats().path;
        tracing::debug!(
            round_trip_ms = path.rtt.as_millis(),
            congestion_window = path.cwnd,
            sent_packets = path.sent_packets,
            lost_packets = path.lost_packets,
            congestion_events = path.congestion_events,
            "the connection ended"
        );
    }
}

/// Closes `connection` because its peer broke the rules, and leaves why in
/// `cause` for both halves. Returns the violation that counts, which is the
/// first: it is the one that closed.
pub(super) fn disconnect(
    connection: &quinn::Connection,
    cause: &OnceLock<Violation>,
    violation: Violation,
) -> Violation {
    let first = *cause.get_or_init(|| violation);
    connection.close(CLOSE_VIOLATION, first.as_bytes());
    first
}

/// Wraps an established QUIC connection in the two halves of a
/// [`Connection`] that accepts messages within `limits` and gives up on a
/// peer that stalls for `stall_timeout`.
pub(super) fn establish(
    endpoint: &Arc<Endpoint>,
    connection: quinn::Connection,
    limits: ReceiveLimits,
    stall_timeout: Duration,
) -> Connection {
    let violation = Arc::new(OnceLock::new());
    let (events, queue) = mpsc::channel(RECEIVE_QUEUE_CAPACITY);
    endpoint.runtime.spawn(receiver::run(
        connection.clone(),
        events,
        limits,
        Arc::clone(&violation),
    ));

    let link = Arc::new(Link {
        connection,
        violation,
        stall_timeout,
        endpoint: Arc::clone(endpoint),
    });
    Connection {
        sender: Box::new(QuicSender::new(Arc::clone(&link))),
        receiver: Box::new(QuicReceiver::new(link, queue)),
    }
}

/// Whether a connection ended the way [`MessageSender::close`] ends it.
///
/// [`MessageSender::close`]: crate::MessageSender::close
pub(super) fn is_orderly(end: &ConnectionError) -> bool {
    match end {
        ConnectionError::LocallyClosed => true,
        ConnectionError::ApplicationClosed(close) => close.error_code == CLOSE_DONE,
        _ => false,
    }
}

pub(super) fn setup_error(error: impl std::error::Error + Send + Sync + 'static) -> TransportError {
    TransportError::Setup(Box::new(error))
}

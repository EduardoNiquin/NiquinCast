//! One QUIC connection, the socket it runs on and the way it ends.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use quinn::{ConnectionError, EndpointConfig, ServerConfig, TokioRuntime, VarInt};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use super::config::{DRAIN_TIMEOUT, RECEIVE_QUEUE_CAPACITY};
use super::outgoing::Outgoing;
use super::receiver::{self, QuicReceiver, Repairs};
use super::repair::Kept;
use super::sender::QuicSender;
use super::socket::{Buffers, Drops, Sizes, Socket};
use crate::{Connection, ReceiveLimits, TransportError};

/// First byte of the stream that carries every reliable message.
pub(super) const RELIABLE_STREAM: u8 = 0x00;

// Codes sent when closing a connection. Zero is what QUIC itself sends for a
// connection that is dropped without a word, so it has no meaning here.

/// The sender closed the connection after delivering its messages.
pub(super) const CLOSE_DONE: VarInt = VarInt::from_u32(1);
/// The connection was dropped without being closed.
pub(super) const CLOSE_ABORTED: VarInt = VarInt::from_u32(2);
/// The peer broke the rules of this transport.
pub(super) const CLOSE_VIOLATION: VarInt = VarInt::from_u32(3);

const NO_DATAGRAMS: Violation = "the peer takes no datagrams";

/// A way in which a peer broke the rules of this transport.
pub(super) type Violation = &'static str;

/// A UDP socket speaking QUIC, with the runtime that drives it.
#[derive(Debug)]
pub(super) struct Endpoint {
    pub(super) quic: quinn::Endpoint,
    pub(super) runtime: Runtime,
    /// The buffers of the socket, as the system granted them.
    pub(super) buffers: Buffers,
    drops: Drops,
}

impl Endpoint {
    /// Opens an endpoint on a socket bound to `address`, which accepts
    /// connections if it has a `server` configuration.
    pub(super) fn open(
        address: SocketAddr,
        server: Option<ServerConfig>,
    ) -> Result<Arc<Self>, TransportError> {
        let runtime = Self::runtime()?;
        let socket = Socket::bind(address, Sizes::WANTED).map_err(setup_error)?;
        Self::on(socket, runtime, server)
    }

    /// A runtime for one endpoint.
    pub(super) fn runtime() -> Result<Runtime, TransportError> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-quic")
            .enable_all()
            .build()
            .map_err(setup_error)
    }

    /// Like [`open`](Self::open), on a `socket` that is there already and
    /// driven by `runtime`.
    pub(super) fn on(
        socket: Socket,
        runtime: Runtime,
        server: Option<ServerConfig>,
    ) -> Result<Arc<Self>, TransportError> {
        let Socket {
            udp,
            buffers,
            drops,
        } = socket;
        // QUIC registers the socket with the runtime that is entered here.
        let quic = {
            let _context = runtime.enter();
            let config = EndpointConfig::default();
            quinn::Endpoint::new(config, server, udp, Arc::new(TokioRuntime))
                .map_err(setup_error)?
        };
        Ok(Arc::new(Self {
            quic,
            runtime,
            buffers,
            drops,
        }))
    }
}

impl Drop for Endpoint {
    /// Gives the packets that close its connections the time to leave before
    /// the runtime that sends them stops.
    fn drop(&mut self) {
        // Every connection that was handed out is closed by now. What is
        // still open belongs to a client that never got that far, and is
        // told at once instead of being left to wait in vain.
        self.quic.close(CLOSE_ABORTED, b"gone");
        let quic = self.quic.clone();
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, quic.wait_idle()).await;
        });

        // What arrived while the socket was full never reached QUIC, which
        // took it for a loss on the path.
        if let Some(dropped) = self.drops.count() {
            tracing::info!(
                dropped,
                receive_buffer = self.buffers.receive.granted,
                "datagrams the socket dropped for want of room"
            );
        }
    }
}

/// One established connection, shared by its two halves.
#[derive(Debug)]
pub(super) struct Link {
    pub(super) connection: quinn::Connection,
    fate: Arc<Fate>,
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
        match self.fate.of(end) {
            Ok(()) => TransportError::Closed,
            Err(reason) => TransportError::Lost(reason),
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

    /// The error of a connection on which no datagram can be sent: it has
    /// ended, or the peer broke the mapping, for which it ends.
    pub(super) fn takes_no_datagrams(&self) -> TransportError {
        match self.failure() {
            Some(failure) => failure,
            None if self.connection.close_reason().is_some() => TransportError::Closed,
            None => self.give_up(NO_DATAGRAMS),
        }
    }

    /// Ends the connection because the peer broke the rules, and returns the
    /// error that says so.
    pub(super) fn give_up(&self, violation: Violation) -> TransportError {
        let violation = self.fate.disconnect(&self.connection, violation);
        TransportError::Lost(violation.to_owned())
    }

    /// Ends the connection in an orderly way, which tells the peer that
    /// everything it was sent has arrived.
    pub(super) fn close_in_order(&self) {
        // Said before the connection closes, so that whoever sees it closed
        // already knows how.
        self.fate.closed_here.store(true, Ordering::Relaxed);
        self.connection.close(CLOSE_DONE, b"done");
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

/// What this side knows about how its connection ended, beyond what QUIC
/// says. Both halves and the task that reads share it, so they all tell
/// the same story.
#[derive(Debug, Default)]
pub(super) struct Fate {
    /// Set when this side closes the connection because the peer broke the
    /// rules.
    violation: OnceLock<Violation>,
    /// Set when this side closes the connection in an orderly way. QUIC
    /// only says that this side closed it, which is also what it says of a
    /// connection that was dropped.
    closed_here: AtomicBool,
}

impl Fate {
    /// Whether a connection that ended with `end` ended in an orderly way,
    /// and why it was lost if it did not.
    pub(super) fn of(&self, end: &ConnectionError) -> Result<(), String> {
        if let Some(violation) = self.violation.get() {
            return Err((*violation).to_owned());
        }
        match end {
            ConnectionError::ApplicationClosed(close) if close.error_code == CLOSE_DONE => Ok(()),
            ConnectionError::LocallyClosed if self.closed_here.load(Ordering::Relaxed) => Ok(()),
            ConnectionError::LocallyClosed => Err("this side dropped the connection".to_owned()),
            lost => Err(lost.to_string()),
        }
    }

    /// Whether this side closed the connection because the peer broke the
    /// rules.
    pub(super) fn is_a_violation(&self) -> bool {
        self.violation.get().is_some()
    }

    /// Closes `connection` because its peer broke the rules. Returns the
    /// violation that counts, which is the first: it is the one that closed.
    pub(super) fn disconnect(
        &self,
        connection: &quinn::Connection,
        violation: Violation,
    ) -> Violation {
        let first = *self.violation.get_or_init(|| violation);
        connection.close(CLOSE_VIOLATION, first.as_bytes());
        first
    }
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
    let fate = Arc::new(Fate::default());
    let (events, queue) = mpsc::channel(RECEIVE_QUEUE_CAPACITY);
    let kept = Arc::new(Mutex::new(Kept::default()));
    let outgoing = Outgoing::start(connection.clone(), Arc::clone(&kept), &endpoint.runtime);
    endpoint.runtime.spawn(receiver::run(
        connection.clone(),
        events,
        limits,
        Arc::clone(&fate),
        Repairs {
            kept: Arc::clone(&kept),
            outgoing: outgoing.clone(),
        },
    ));

    let link = Arc::new(Link {
        connection,
        fate,
        stall_timeout,
        endpoint: Arc::clone(endpoint),
    });
    Connection {
        sender: Box::new(QuicSender::new(Arc::clone(&link), outgoing, kept)),
        receiver: Box::new(QuicReceiver::new(link, queue)),
    }
}

pub(super) fn setup_error(error: impl std::error::Error + Send + Sync + 'static) -> TransportError {
    TransportError::Setup(Box::new(error))
}

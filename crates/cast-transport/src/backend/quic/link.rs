//! The socket a QUIC connection runs on, and the two halves of one.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cast_core::urgent;
use quinn::{EndpointConfig, ServerConfig, TokioRuntime};
use tokio::runtime::{Handle, Runtime};

use super::config::DRAIN_TIMEOUT;
use super::datagrams::Datagrams;
use super::inbox::Inbox;
use super::line::{CLOSE_ABORTED, Line};
use super::outgoing::Outgoing;
use super::queue::Queue;
use super::receiver::{self, QuicReceiver, Repairs};
use super::relayed;
use super::repair::Kept;
use super::sender::QuicSender;
use super::socket::{Buffers, Drops, Sizes, Socket};
use crate::{Connection, ReceiveLimits, Route, TransportError};

/// How often it is told what a connection takes there and back: for a person
/// to read.
const MEASURE_INTERVAL: Duration = Duration::from_millis(500);

/// A UDP socket speaking QUIC, with the runtime that drives it.
#[derive(Debug)]
pub(super) struct Endpoint {
    pub(super) quic: quinn::Endpoint,
    pub(super) runtime: Runtime,
    /// What the system says of the socket, if it is one of the system.
    pub(super) socket: Option<Granted>,
}

/// What the system gave a socket, and did with it.
#[derive(Debug)]
pub(super) struct Granted {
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

    /// A runtime for one endpoint. Its one thread sends every packet and takes
    /// what the peer acknowledges.
    pub(super) fn runtime() -> Result<Runtime, TransportError> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("cast-quic")
            .on_thread_start(urgent::this_thread_is)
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
            socket: Some(Granted { buffers, drops }),
        }))
    }

    /// Like [`on`](Self::on), where somebody else carries the datagrams.
    pub(super) fn relayed(
        socket: relayed::Socket,
        runtime: Runtime,
        server: Option<ServerConfig>,
    ) -> Result<Arc<Self>, TransportError> {
        let quic = {
            let _context = runtime.enter();
            let config = EndpointConfig::default();
            let tokio = Arc::new(TokioRuntime);
            quinn::Endpoint::new_with_abstract_socket(config, server, Arc::new(socket), tokio)
                .map_err(setup_error)?
        };
        Ok(Arc::new(Self {
            quic,
            runtime,
            socket: None,
        }))
    }

    /// Gives the packets that close its connections, which are closed, the
    /// time to leave.
    pub(super) fn drain(&self) {
        let quic = self.quic.clone();
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, quic.wait_idle()).await;
        });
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
        self.drain();

        // What arrived while the socket was full never reached QUIC, which
        // took it for a loss on the path.
        if let Some(Granted { buffers, drops }) = &self.socket
            && let Some(dropped) = drops.count()
        {
            tracing::info!(
                dropped,
                receive_buffer = buffers.receive.granted,
                "datagrams the socket dropped for want of room"
            );
        }
    }
}

/// An endpoint that is let go of on a thread of its own, because that waits
/// for its last packets, which nothing that runs on a runtime may do.
#[derive(Debug)]
pub(super) struct Aside {
    /// What drives the endpoint, for as long as this keeps it.
    pub(super) runtime: Handle,
    /// There until this is dropped.
    endpoint: Option<Arc<Endpoint>>,
}

impl Aside {
    pub(super) fn keeping(endpoint: Arc<Endpoint>) -> Self {
        Self {
            runtime: endpoint.runtime.handle().clone(),
            endpoint: Some(endpoint),
        }
    }

    /// The endpoint, for whoever lets go of it where that may take a while.
    pub(super) fn into_endpoint(mut self) -> Option<Arc<Endpoint>> {
        self.endpoint.take()
    }

    /// As [`Endpoint::drain`].
    pub(super) fn drain(&self) {
        if let Some(endpoint) = &self.endpoint {
            endpoint.drain();
        }
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            thread::spawn(move || drop(endpoint));
        }
    }
}

/// One established connection, shared by its two halves.
#[derive(Debug)]
pub(super) struct Link {
    pub(super) line: Line,
    /// Declared after the connection so that it outlives it on drop.
    pub(super) endpoint: Arc<Endpoint>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.line.let_go();
    }
}

/// Wraps an established QUIC connection in the two halves of a
/// [`Connection`] that accepts messages within `limits` and gives up on a
/// peer that stalls for `stall_timeout`. It goes by the way that `route` says,
/// for as long as it lasts.
pub(super) fn establish(
    endpoint: &Arc<Endpoint>,
    connection: quinn::Connection,
    limits: ReceiveLimits,
    stall_timeout: Duration,
    route: Route,
) -> Connection {
    let round_trips = measure(connection.clone(), route.clone());
    endpoint.runtime.spawn(round_trips);
    let line = Line::of(connection, stall_timeout);
    let (queue, events) = Queue::within(limits);
    let (datagrams, outgoing) = speak(
        &line,
        Inbox::Alone(queue),
        limits,
        endpoint.runtime.handle(),
    );

    let shared = Arc::new(Link {
        line,
        endpoint: Arc::clone(endpoint),
    });
    Connection {
        sender: Box::new(QuicSender::new(Arc::clone(&shared), datagrams, outgoing)),
        receiver: Box::new(QuicReceiver::new(shared, Arc::clone(endpoint), events)),
        route,
    }
}

/// Tells `route` what `connection` takes there and back, until it ends.
async fn measure(connection: quinn::Connection, route: Route) {
    let measuring = async {
        loop {
            route.takes(connection.rtt());
            tokio::time::sleep(MEASURE_INTERVAL).await;
        }
    };
    tokio::select! {
        () = measuring => {}
        _ = connection.closed() => {}
    }
}

/// Starts to read what comes by `line` into `inbox`, on `runtime`, and
/// returns what sends datagrams by it.
pub(super) fn speak(
    line: &Line,
    inbox: Inbox,
    limits: ReceiveLimits,
    runtime: &Handle,
) -> (Datagrams, Outgoing) {
    let kept = Arc::new(Mutex::new(Kept::default()));
    let outgoing = Outgoing::start(line.connection.clone(), Arc::clone(&kept), runtime);
    let repairs = Repairs {
        kept: Arc::clone(&kept),
        outgoing: outgoing.clone(),
    };
    runtime.spawn(receiver::run(line.clone(), inbox, limits, repairs));
    let datagrams = Datagrams::new(line.clone(), outgoing.clone(), kept);
    (datagrams, outgoing)
}

pub(super) fn setup_error(error: impl std::error::Error + Send + Sync + 'static) -> TransportError {
    TransportError::Setup(Box::new(error))
}

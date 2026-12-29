//! The server that machines find each other through.
//!
//! It is on the open internet, and most of what connects to it there is
//! nobody's machine. So every wait has an end, everything that is kept has a
//! limit, and few things are had by one address ([`limits`]). It knows who
//! asks for whom and from where while it lasts, and writes none of it down:
//! what it logs are counts.

mod census;
mod limits;
mod register;
mod visitor;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use cast_core::origin::Origin;
use cast_identity::{Fingerprint, Identity, tls};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsAcceptor;

use self::census::Census;
use self::limits::{Place, Places, Rates};
use self::register::Register;
use crate::line::Line;
use crate::message::{ALPN, Message};

/// How long somebody may take to prove who they are, and then to say what
/// they came for. A machine 300 ms away needs one second for each.
const FIRST_STEPS: Duration = Duration::from_secs(8);

/// How long to wait when the system hands out no connection, as when it has
/// no more files to give.
const BREATH: Duration = Duration::from_millis(200);

/// Reasons why a server cannot start.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// The address cannot be listened on.
    #[error("could not listen on {address}")]
    Listen {
        /// The address.
        address: SocketAddr,
        /// What the system says.
        #[source]
        source: io::Error,
    },
    /// The identity of the server cannot be used.
    #[error("the identity of this server cannot be used")]
    Identity(#[source] rustls::Error),
    /// What it runs on could not be set up.
    #[error("what the server runs on could not be set up")]
    Setup(#[source] io::Error),
}

/// A server that hosts are found through. It serves in the background until
/// it is dropped, which ends every connection to it.
#[derive(Debug)]
pub struct Server {
    address: SocketAddr,
    /// There until this is dropped.
    runtime: Option<Runtime>,
}

impl Server {
    /// Starts to serve on the TCP `address`, proving `identity`. If it is
    /// told `hosts`, it lets those alone be found; otherwise any may be. Any
    /// client may ask.
    ///
    /// # Errors
    ///
    /// Returns a [`ServerError`] when the address cannot be listened on, or
    /// the server cannot begin.
    pub fn start(
        address: SocketAddr,
        identity: &Identity,
        hosts: Vec<Fingerprint>,
    ) -> Result<Self, ServerError> {
        let config = tls::server(identity, &[ALPN]).map_err(ServerError::Identity)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cast-signal")
            .enable_all()
            .build()
            .map_err(ServerError::Setup)?;
        let listening = |source| ServerError::Listen { address, source };
        let listener = runtime
            .block_on(TcpListener::bind(address))
            .map_err(listening)?;
        let address = listener.local_addr().map_err(listening)?;

        let service = Arc::new(Service {
            tls: TlsAcceptor::from(Arc::new(config)),
            hosts,
            register: Register::default(),
            census: Census::default(),
        });
        runtime.spawn(census::report(Arc::clone(&service)));
        runtime.spawn(let_in(listener, service));
        Ok(Self {
            address,
            runtime: Some(runtime),
        })
    }

    /// The address it listens on, with the port actually in use.
    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// What every connection has to do with.
struct Service {
    tls: TlsAcceptor,
    /// The hosts that may be found, or none if any may.
    hosts: Vec<Fingerprint>,
    register: Register,
    census: Census,
}

impl Service {
    fn takes(&self, host: Fingerprint) -> bool {
        self.hosts.is_empty() || self.hosts.contains(&host)
    }
}

/// Takes the connections that come to `listener`, each on a task of its own.
/// One beyond the limits is let go of before it has cost anything.
async fn let_in(listener: TcpListener, service: Arc<Service>) {
    let places = Places::default();
    let rates = Rates::default();
    loop {
        let (stream, from) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::debug!(%error, "a connection could not be taken");
                sleep(BREATH).await;
                continue;
            }
        };
        let origin = Origin::of(from.ip());
        let place = rates
            .allow(origin, Instant::now())
            .then(|| places.take(origin))
            .flatten();
        let Some(place) = place else {
            service.census.turned_away();
            continue;
        };
        tokio::spawn(attend(stream, origin, place, Arc::clone(&service)));
    }
}

/// Attends to one connection until it ends, which gives its `_place` back.
async fn attend(stream: TcpStream, origin: Origin, _place: Place, service: Arc<Service>) {
    // What is said is short, and somebody waits for it.
    let _ = stream.set_nodelay(true);
    let Ok(Ok(stream)) = timeout(FIRST_STEPS, service.tls.accept(stream)).await else {
        service.census.turned_away();
        return;
    };
    let shown = stream.get_ref().1.peer_certificates().unwrap_or_default();
    let Some(who) = tls::proved_by(shown) else {
        return;
    };
    let mut line = Line::over(stream);
    match timeout(FIRST_STEPS, line.next()).await {
        Ok(Ok(Message::Here)) if service.takes(who) => {
            visitor::host(&mut line, who, &service).await;
        }
        Ok(Ok(Message::Ask(host))) => {
            visitor::client(&mut line, who, origin, host, &service).await;
        }
        _ => service.census.turned_away(),
    }
    line.end().await;
}

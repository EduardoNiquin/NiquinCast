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
mod relays;
mod visitor;

use std::fmt;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cast_core::origin::Origin;
use cast_identity::{Fingerprint, Identity, tls};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsAcceptor;

use self::census::Census;
use self::limits::{Place, Places, Rates};
use self::register::Register;
pub use self::relays::Relaying;
use self::relays::Relays;
use self::visitor::Whom;
use crate::line::Line;
use crate::message::{ALPN, Message};
use crate::relay::frames::OverTcp;

/// How long somebody may take to prove who they are, and then to say what
/// they came for. A machine 300 ms away needs one second for each.
const FIRST_STEPS: Duration = Duration::from_secs(8);

/// How long to wait when the system hands out no connection, as when it has
/// no more files to give.
const BREATH: Duration = Duration::from_millis(200);

/// How long the server may take to let go of what it has when it ends.
const LAST_BREATH: Duration = Duration::from_secs(1);

/// How many ports are tried when any will do.
const PORT_ATTEMPTS: u32 = 16;

/// How often is looked who is gone from the relay, and how often its traffic
/// is written down.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
const LOOKS_BEFORE_WRITING: u32 = 60;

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
    /// No keys for the relay could be worked out from the identity.
    #[error("the keys of the relay could not be worked out")]
    NoKeys,
    /// It was to pass on the streams of whoever comes.
    #[error(
        "a server passes on the streams of hosts that it is told, and it was told none: strangers \
         would use up its traffic"
    )]
    ForAnybody,
    /// What it runs on could not be set up.
    #[error("what the server runs on could not be set up")]
    Setup(#[source] io::Error),
}

/// A server that hosts are found through. It serves in the background until
/// it is dropped, which ends every connection to it.
pub struct Server {
    address: SocketAddr,
    service: Arc<Service>,
    /// What attends to the port of the relay, if there is one.
    relaying: Option<JoinHandle<()>>,
    /// There until this is dropped.
    runtime: Option<Runtime>,
}

impl Server {
    /// Starts to serve on the TCP `address`, proving `identity`. If it is
    /// told `hosts`, it lets those alone be found; otherwise any may be. Any
    /// client may ask.
    ///
    /// If it is `relaying`, it passes on the streams of those hosts and the
    /// clients they answer, at the UDP port of the same number, and by TCP for
    /// whoever does not get there. Otherwise it only introduces them, as it
    /// does when the traffic of that cannot be counted.
    ///
    /// # Errors
    ///
    /// Returns a [`ServerError`] when the address cannot be listened on, or
    /// the server cannot begin.
    pub fn start(
        address: SocketAddr,
        identity: &Identity,
        hosts: Vec<Fingerprint>,
        relaying: Option<Relaying>,
    ) -> Result<Self, ServerError> {
        let config = tls::server(identity, &[ALPN]).map_err(ServerError::Identity)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cast-signal")
            .enable_all()
            .build()
            .map_err(ServerError::Setup)?;
        let (listener, port) = runtime
            .block_on(listen(address, relaying.is_some()))
            .map_err(|source| ServerError::Listen { address, source })?;
        let address = listener.local_addr().map_err(ServerError::Setup)?;

        let relays = port
            .zip(relaying)
            .map(|(port, relaying)| Relays::open(port, identity, hosts.clone(), relaying))
            .transpose()?
            .flatten();
        let service = Arc::new(Service {
            tls: TlsAcceptor::from(Arc::new(config)),
            hosts,
            register: Register::default(),
            names: Rates::of_names(),
            relays,
            census: Census::default(),
        });
        // On a thread of its own, so that no handshake of a stranger holds a
        // stream up.
        let relaying = service.relays.as_ref().map(|_| {
            let service = Arc::clone(&service);
            let serve = move || service.relays.iter().for_each(Relays::serve);
            thread::Builder::new()
                .name("cast-relay".to_owned())
                .spawn(serve)
        });
        runtime.spawn(census::report(Arc::clone(&service)));
        runtime.spawn(look_after_the_relay(Arc::clone(&service)));
        runtime.spawn(let_in(listener, Arc::clone(&service)));
        Ok(Self {
            address,
            service,
            relaying: relaying.transpose().map_err(ServerError::Setup)?,
            runtime: Some(runtime),
        })
    }

    /// The address it listens on, with the port actually in use.
    #[must_use]
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    /// Whether it passes streams on.
    #[must_use]
    pub fn is_relaying(&self) -> bool {
        self.relaying.is_some()
    }
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Whoever starts another one next finds the ports free.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(LAST_BREATH);
        }
        if let Some(relays) = &self.service.relays {
            relays.end();
            if self
                .relaying
                .take()
                .is_some_and(|thread| thread.join().is_err())
            {
                tracing::error!("the thread of the relay ended badly");
            }
            relays.write_down();
        }
    }
}

/// Listens on the TCP `address`, and with `and_udp` on the UDP one with the same
/// number too. If any port will do, one is looked for that is free for both.
async fn listen(
    address: SocketAddr,
    and_udp: bool,
) -> io::Result<(TcpListener, Option<UdpSocket>)> {
    let mut attempts = 0;
    loop {
        attempts += 1;
        let listener = TcpListener::bind(address).await?;
        if !and_udp {
            return Ok((listener, None));
        }
        match UdpSocket::bind(listener.local_addr()?) {
            Ok(port) => return Ok((listener, Some(port))),
            Err(_) if address.port() == 0 && attempts < PORT_ATTEMPTS => {}
            Err(error) => return Err(error),
        }
    }
}

/// What every connection has to do with.
struct Service {
    tls: TlsAcceptor,
    /// The hosts that may be found, or none if any may.
    hosts: Vec<Fingerprint>,
    register: Register,
    /// How often each address asks for a host by a name.
    names: Rates,
    /// What passes streams on, if this server does.
    relays: Option<Relays>,
    census: Census,
}

impl Service {
    fn takes(&self, host: Fingerprint) -> bool {
        self.hosts.is_empty() || self.hosts.contains(&host)
    }

    /// Attends to whoever proved `who` over `line` and is from `origin`,
    /// until they are done.
    async fn attend_to<S>(&self, mut line: Line<S>, who: Fingerprint, origin: Origin)
    where
        S: AsyncRead + AsyncWrite + OverTcp + Unpin,
    {
        match timeout(FIRST_STEPS, line.next()).await {
            Ok(Ok(Message::Here)) if self.takes(who) => {
                visitor::host(&mut line, who, self).await;
            }
            Ok(Ok(Message::Ask(host))) => {
                visitor::client(&mut line, who, origin, Whom::Known(host), self).await;
            }
            Ok(Ok(Message::AskByName(name))) => {
                visitor::client(&mut line, who, origin, Whom::Named(name), self).await;
            }
            Ok(Ok(Message::Enter(sealed))) => match &self.relays {
                Some(relays) => return relays::by_tcp::attend(line, who, &sealed, relays).await,
                None => self.census.turned_away(),
            },
            _ => self.census.turned_away(),
        }
        line.end().await;
    }
}

/// Sees to it that the relay, if there is one, keeps nobody who is gone and
/// that its traffic is written down.
async fn look_after_the_relay(service: Arc<Service>) {
    for looks in 1_u32.. {
        sleep(LOOK_INTERVAL).await;
        let Some(relays) = &service.relays else {
            return;
        };
        relays.look_after();
        if looks % LOOKS_BEFORE_WRITING == 0 {
            let service = Arc::clone(&service);
            let write = move || service.relays.iter().for_each(Relays::write_down);
            let _ = tokio::task::spawn_blocking(write).await;
        }
    }
}

/// Takes the connections that come to `listener`, each on a task of its own.
/// One beyond the limits is let go of before it has cost anything.
async fn let_in(listener: TcpListener, service: Arc<Service>) {
    let places = Places::default();
    let rates = Rates::of_connections();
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
    let met = stream.get_ref().1;
    let shown = met.peer_certificates().unwrap_or_default();
    // Over TCP, rustls lets in whoever names no protocol at all.
    let speaks_this = met.alpn_protocol() == Some(ALPN);
    let Some(who) = tls::proved_by(shown).filter(|_| speaks_this) else {
        service.census.turned_away();
        return;
    };
    service.attend_to(Line::over(stream), who, origin).await;
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tokio::io::{DuplexStream, duplex};
    use tokio::task::JoinSet;

    use super::*;
    use crate::nonsense::{Numbers, PATIENCE};
    use crate::reach::runtime;

    pub(super) fn service_of(identity: &Identity) -> Service {
        Service {
            tls: TlsAcceptor::from(Arc::new(tls::server(identity, &[ALPN]).unwrap())),
            hosts: Vec::new(),
            register: Register::default(),
            names: Rates::of_names(),
            relays: None,
            census: Census::default(),
        }
    }

    /// Says anything over `line`, some of it no message, and leaves whenever.
    async fn talks_nonsense(mut line: Line<DuplexStream>, mut numbers: Numbers) {
        let is_host = numbers.below(3) == 0;
        let first = if is_host {
            Message::Here
        } else {
            Message::Ask(numbers.machine())
        };
        let mut said = line.say(&first).await;
        // A client that talks before it was answered is let go of.
        if !is_host && numbers.below(8) > 0 {
            let _ = timeout(Duration::from_millis(100), line.next()).await;
        }
        for _ in 0..numbers.below(100) {
            if said.is_err() {
                return;
            }
            said = match numbers.below(100) {
                0 => {
                    let mut bytes = numbers.message().written();
                    numbers.mangle(&mut bytes);
                    line.write(&bytes).await
                }
                1..5 => line.say(&numbers.message()).await,
                5..60 if is_host => {
                    let visit = u32::try_from(numbers.below(4)).unwrap();
                    line.say(&Message::Answer(visit)).await
                }
                5..60 => line.say(&Message::Words(0, vec![1; 1_000])).await,
                _ => {
                    let _ = timeout(Duration::from_millis(2), line.next()).await;
                    Ok(())
                }
            };
        }
    }

    #[test]
    fn a_server_that_is_told_nonsense_keeps_nothing_of_whoever_told_it() {
        let service = Arc::new(service_of(&Identity::generate().unwrap()));
        let mut numbers = Numbers(4);
        runtime().unwrap().block_on(async {
            for _ in 0..40 {
                let mut talks = JoinSet::new();
                for _ in 0..24 {
                    let service = Arc::clone(&service);
                    let who = numbers.machine();
                    let from = Ipv4Addr::new(192, 0, 2, numbers.machine().as_bytes()[0]);
                    let (one, other) = duplex(64 * 1024);
                    talks.spawn(talks_nonsense(Line::over(one), Numbers(numbers.next())));
                    talks.spawn(async move {
                        let origin = Origin::of(from.into());
                        service.attend_to(Line::over(other), who, origin).await;
                    });
                }
                let all = timeout(PATIENCE, talks.join_all()).await;
                assert!(all.is_ok(), "one is attended to without end");
            }
        });
        assert_eq!(service.register.hosts(), 0);
        // It was not all over before it began.
        assert!(service.census.has_seen_answers());
    }
}

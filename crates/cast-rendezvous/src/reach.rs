//! How a machine connects to the server, whether it is a host or a client.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use cast_identity::{Fingerprint, Identity, tls};
use rustls::pki_types::ServerName;
use tokio::net::{TcpStream, lookup_host};
use tokio::runtime::Runtime;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::address::ServerAddress;
use crate::line::Line;
use crate::message::ALPN;

/// How long each step of connecting may take: to look up the name, to
/// connect to one address, and to prove who is who. A server 300 ms away
/// takes less than one of them, also when a packet is lost.
const STEP: Duration = Duration::from_secs(5);

/// Reasons why the server cannot be reached.
#[derive(Debug, thiserror::Error)]
pub enum ReachError {
    /// The name of the server leads to no address.
    #[error("the name of the server leads to no address: {0}")]
    NoAddress(String),
    /// Nobody answered at any address of the server.
    #[error("the server does not answer: {0}")]
    NoAnswer(String),
    /// Whoever answered is not the server.
    #[error(
        "whoever answers there proved the identity {proved}, not {expected}: it is another \
         server, or somebody is between"
    )]
    AnotherServer {
        /// What it proved.
        proved: Fingerprint,
        /// What the server has to prove.
        expected: Fingerprint,
    },
    /// The server did not go on with the connection.
    #[error(
        "the server ended the connection as it began ({0}): it may be full, have heard too \
         often from this address, or be of another version"
    )]
    TurnedAway(String),
    /// This machine cannot prove who it is.
    #[error("the identity of this machine cannot be used")]
    Identity(#[source] rustls::Error),
}

/// What it takes to connect to one server.
pub(crate) struct Reaching {
    server: ServerAddress,
    identity: Identity,
}

impl Reaching {
    pub(crate) fn of(server: ServerAddress, identity: &Identity) -> Result<Self, ReachError> {
        let reaching = Self {
            server,
            identity: identity.clone(),
        };
        // An identity that cannot be used is no reason to try again and again.
        reaching.settings()?;
        Ok(reaching)
    }

    /// Settings for one connection. Who was refused is kept with them, and
    /// says nothing of the next one.
    fn settings(&self) -> Result<(rustls::ClientConfig, tls::RefusedIdentity), ReachError> {
        let server = Some(self.server.fingerprint);
        tls::client(server, &self.identity, &[ALPN]).map_err(ReachError::Identity)
    }

    /// Connects to the server.
    pub(crate) async fn connect(&self) -> Result<Line<TlsStream<TcpStream>>, ReachError> {
        let ServerAddress {
            name,
            port,
            fingerprint,
        } = &self.server;
        let looked_up = timeout(STEP, lookup_host((name.as_str(), *port))).await;
        let addresses: Vec<SocketAddr> = match looked_up {
            Ok(Ok(addresses)) => addresses.collect(),
            Ok(Err(error)) => return Err(ReachError::NoAddress(error.to_string())),
            Err(_) => return Err(ReachError::NoAddress("nobody answers for it".to_owned())),
        };
        let stream = first_that_answers(&addresses).await?;

        // An address in the place of a name is not sent to anybody. Whether
        // the certificate is for that name is not looked at.
        let name = ServerName::try_from(name.clone())
            .map_err(|_| ReachError::NoAddress("it is no name".to_owned()))?;
        let (config, refused) = self.settings()?;
        let connecting = TlsConnector::from(Arc::new(config)).connect(name, stream);
        let why = match timeout(STEP, connecting).await {
            Ok(Ok(stream)) => return Ok(Line::over(stream)),
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it said nothing".to_owned(),
        };
        Err(match refused.get() {
            Some(proved) => ReachError::AnotherServer {
                proved: *proved,
                expected: *fingerprint,
            },
            None => ReachError::TurnedAway(why),
        })
    }
}

async fn first_that_answers(addresses: &[SocketAddr]) -> Result<TcpStream, ReachError> {
    let mut failures = Vec::new();
    for address in addresses {
        let why = match timeout(STEP, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                // What is said is short, and somebody waits for it.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(error)) => error.to_string(),
            Err(_) => "no answer".to_owned(),
        };
        failures.push(format!("{address}: {why}"));
    }
    Err(ReachError::NoAnswer(failures.join("; ")))
}

/// A runtime for one end of a connection to the server.
pub(crate) fn runtime() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("cast-find")
        .enable_all()
        .build()
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    use super::*;

    #[test]
    fn whoever_was_refused_once_is_not_named_when_another_hangs_up() {
        let [own, expected, other] = [(); 3].map(|()| Identity::generate().unwrap());
        let proves_another = tls::server(&other, &[ALPN]).unwrap();
        runtime().unwrap().block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let server = format!("{at}/{}", expected.fingerprint()).parse();
            let reaching = Reaching::of(server.unwrap(), &own).unwrap();

            let answers = async {
                let (stream, _) = listener.accept().await.unwrap();
                let acceptor = TlsAcceptor::from(Arc::new(proves_another));
                let _ = acceptor.accept(stream).await;
            };
            let (first, ()) = tokio::join!(reaching.connect(), answers);
            let hangs_up = async { drop(listener.accept().await.unwrap()) };
            let (second, ()) = tokio::join!(reaching.connect(), hangs_up);

            let proved = other.fingerprint();
            let first = first.err().unwrap();
            assert!(
                matches!(first, ReachError::AnotherServer { proved: by, .. } if by == proved),
                "{first}"
            );
            let second = second.err().unwrap();
            assert!(matches!(second, ReachError::TurnedAway(_)), "{second}");
        });
    }
}
